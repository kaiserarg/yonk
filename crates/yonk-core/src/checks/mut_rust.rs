//! Part of check 1, [`FindingKind::BrokenReference`]: one side drops the `mut`
//! of a Rust local, the other adds a write to it in the same function. Git
//! merges this cleanly, but the result does not compile (`E0384`, `E0594` or
//! `E0596`).
//!
//! # What counts
//!
//! The local is a `let` with a value or a parameter, `mut` in base and in the
//! side that writes. A `let` may also bind it in a tuple pattern, nested or not
//! (`let (mut a, b) = ..`). The write is an assignment to its plain name
//! (`total = 1`, `total += 1`) or a `&mut total`, in a closure too, that is in
//! the merged function where the local is in scope and that the other side has
//! more often than base. When the local's value is a struct literal
//! (`let p = P { .. }`), it can't be a reference, so a write to one of its own
//! fields counts too: `p.x = 1`, `p.x += 1` or `&mut p.x`. In the same way, a
//! write to an element counts when the value is an array literal or a `vec![..]`:
//! `p[0] = 1`, `p[0] += 1` or `&mut p[0]`. Neither ever holds for a local from a
//! tuple pattern.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out. Each version of the function must bind the name exactly once: a second
//! binding of any kind, or a statement macro that mentions the name and may
//! bind it, means no finding. So does a write the side without the `mut` has
//! itself, which is broken before the merge.
//!
//! # Known gaps
//!
//! Not reported: a local bound in a tuple pattern of a parameter or in any
//! other pattern (a struct, tuple struct or slice, `ref mut a`, `a @ ..`, a
//! `match` arm, an `if let`), a deferred first assignment (`let x; x = 1;`), a
//! write to a field of a local from a tuple pattern or of one whose value is
//! anything but a plain struct literal, such as a call, a parameter or a
//! literal in parentheses (it may be a `&mut T`, which needs no `mut`), a write
//! to an element of a local whose value is anything but a plain array literal or
//! `vec![..]`, or whose type annotation is a reference, a write to anything
//! deeper (`p.a.b = 1`, `p[0][1] = 1` or `p[0].x = 1`, where `p.a` or `p[0]` may
//! be a `&mut T`), an element of any `vec![..]` when a Rust file of the merge
//! defines or imports a `vec!` of its own (it may return a `&mut [T]`), a method
//! call (its receiver type is unknown), a write in a macro or in a destructuring
//! assignment, a function defined twice (`#[cfg]` twins) or inside another one,
//! and a drop hidden by a new `mut` of the same name elsewhere in the file.
//!
//! # Cost
//!
//! One text scan of base and of each side for `mut` and a name. Only when a
//! side has fewer of one name are the trees looked at: the item level of each
//! version, then the functions both sides changed that mention the name. The
//! merged Rust files are then also scanned, once, for a `vec!` of their own.

use super::{imports, mentions, paths_rust, FileAnalysis, Finding, FindingKind, MergeSide};
use super::{BASE, MERGED, OURS, THEIRS};
use std::collections::HashMap;
use tree_sitter::Node;

/// Statement macros of the standard library, `log` and `tracing` that bind
/// nothing in the scope around them.
const PLAIN_MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "dbg",
    "debug",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "eprint",
    "eprintln",
    "error",
    "info",
    "panic",
    "print",
    "println",
    "trace",
    "warn",
    "write",
    "writeln",
];

/// The most characters of a write that a message quotes.
const MAX_SNIPPET: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let mut std_vec = None;
    for f in files.iter().filter(|f| f.lang.name() == "rust") {
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let names = candidates(f.src[BASE], f.src[OURS], f.src[THEIRS]);
        if names.is_empty() || ![BASE, OURS, THEIRS, MERGED].iter().all(|v| f.tree_ok(*v)) {
            continue;
        }
        let trees = [BASE, OURS, THEIRS, MERGED].map(|v| f.tree(v));
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = &trees else {
            continue;
        };
        let roots = [base, ours, theirs, merged].map(|t| t.root_node());
        let std_vec = *std_vec.get_or_insert_with(|| {
            let mut rust = files.iter().filter(|f| f.lang.name() == "rust");
            !paths_rust::may_define(opaque, "macro_rules!", "vec")
                && !rust.any(|f| own_vec(f.src[MERGED]))
        });
        for (name, side, write) in broken_writes(f.src, roots, &names, std_vec) {
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} dropped `mut` from `{name}`, but {} added `{}`.",
                    side.name(),
                    side.other().name(),
                    snippet(&write),
                ),
            });
        }
    }
}

/// The names a side has fewer `mut` bindings of than base, by the text alone.
fn candidates<'a>(base: &'a str, ours: &str, theirs: &str) -> Vec<&'a str> {
    let before = muts(base);
    if before.is_empty() {
        return Vec::new();
    }
    let sides = [muts(ours), muts(theirs)];
    let fewer = |name: &str, count: usize| {
        sides
            .iter()
            .any(|side| side.get(name).copied().unwrap_or(0) < count)
    };
    let mut names: Vec<&str> = before
        .into_iter()
        .filter(|(name, count)| fewer(name, *count))
        .map(|(name, _)| name)
        .collect();
    names.sort_unstable();
    names
}

/// How often each name follows a `mut` in `src`, except in `&mut x` and
/// `*mut T`.
fn muts(src: &str) -> HashMap<&str, usize> {
    let mut found = HashMap::new();
    for (i, word) in src.match_indices("mut") {
        let (Some(before), Some(after)) = (src.get(..i), src.get(i + word.len()..)) else {
            continue;
        };
        if before.ends_with(is_word) || before.trim_end().ends_with(['&', '*']) {
            continue;
        }
        let rest = after.trim_start();
        if rest.len() == after.len() {
            continue;
        }
        let name = rest.split(|c| !is_word(c)).next().unwrap_or("");
        if !name.is_empty() {
            *found.entry(name).or_default() += 1;
        }
    }
    found
}

fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Whether `src` may define or import a `vec!` of its own, by the text alone. A
/// false hit only loses a finding.
fn own_vec(src: &str) -> bool {
    src.match_indices("vec").any(|(i, word)| {
        let (Some(before), Some(after)) = (src.get(..i), src.get(i + word.len()..)) else {
            return false;
        };
        if before.ends_with(is_word) || after.starts_with(is_word) {
            return false;
        }
        let head = before.strip_suffix("r#").unwrap_or(before).trim_end();
        let defined = head
            .strip_suffix('!')
            .is_some_and(|h| h.trim_end().ends_with("macro_rules"));
        // The end of a `use`, or of an item in its list.
        let imported = || {
            after.trim_start().starts_with([',', ';', '}'])
                && before
                    .rsplit(';')
                    .next()
                    .is_some_and(|item| mentions(item, "use"))
        };
        defined || imported()
    })
}

/// The first broken write of each function and name, with the side that
/// dropped the `mut`. `std_vec` is [`Version::std_vec`].
fn broken_writes<'n>(
    src: [&str; 4],
    roots: [Node; 4],
    names: &[&'n str],
    std_vec: bool,
) -> Vec<(&'n str, MergeSide, String)> {
    let mut out = Vec::new();
    let [base, ours, theirs, merged] = [BASE, OURS, THEIRS, MERGED].map(|v| Version {
        src: src[v],
        root: roots[v],
        std_vec,
    });
    let [in_base, in_ours, in_theirs] = [&base, &ours, &theirs].map(Version::functions);
    for (key, func) in merged.functions() {
        let get = |side: &HashMap<_, Option<_>>| side.get(&key).copied().flatten();
        let (Some(m), Some(b), Some(o), Some(t)) =
            (func, get(&in_base), get(&in_ours), get(&in_theirs))
        else {
            continue;
        };
        let before = base.text(b);
        if ours.text(o) == before || theirs.text(t) == before {
            continue;
        }
        for name in names.iter().filter(|name| mentions(before, name)) {
            let facts = [
                base.facts(b, name),
                ours.facts(o, name),
                theirs.facts(t, name),
                merged.facts(m, name),
            ];
            if let Some((side, write)) = broken_write(&facts) {
                out.push((*name, side, write.to_string()));
            }
        }
    }
    out
}

/// The first write in the merged function that the other side added and that
/// needs the `mut` a side dropped. `facts` are those of the four versions.
fn broken_write<'f>(facts: &'f [Facts; 4]) -> Option<(MergeSide, &'f str)> {
    let [Some(base), Some(ours), Some(theirs), Some(merged)] = facts.each_ref().map(Facts::local)
    else {
        return None;
    };
    let (side, dropped) = match (ours.mutable, theirs.mutable) {
        (false, true) => (MergeSide::Ours, ours),
        (true, false) => (MergeSide::Theirs, theirs),
        _ => return None,
    };
    if !base.mutable || merged.mutable || !dropped.set || !merged.set {
        return None;
    }
    // Broken before the merge.
    if facts[side.version()]
        .all_writes(dropped.value)
        .next()
        .is_some()
    {
        return None;
    }
    let scope = merged.scope?;
    let start = merged.node.end_byte();
    let count = |v: usize, text: &str| {
        let f = &facts[v];
        let writes = [&f.writes, &f.field_writes, &f.element_writes];
        writes.into_iter().flatten().filter(|w| w.1 == text).count()
    };
    let value = if merged.value == dropped.value {
        merged.value
    } else {
        Value::Unclear
    };
    facts[MERGED]
        .all_writes(value)
        .filter(|(n, _)| n.start_byte() >= start && n.end_byte() <= scope.end_byte())
        .filter(|(_, text)| count(side.other().version(), text) > count(BASE, text))
        .min_by_key(|(n, _)| n.start_byte())
        .map(|(_, text)| (side, text.as_str()))
}

/// What the value of a local is, as far as it says which writes need a `mut`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    /// A struct literal: a write to a field needs it.
    Struct,
    /// An array literal or a `vec![..]`: a write to an element needs it.
    Elements,
    /// Anything else. It may be a reference, so only a write to the local
    /// itself surely needs it.
    Unclear,
}

/// A `let` or parameter that binds a plain name, or a `let` that binds it in a
/// tuple pattern.
struct Local<'t> {
    node: Node<'t>,
    /// The block the name is visible in, after `node`.
    scope: Option<Node<'t>>,
    mutable: bool,
    /// Whether it has a value from the start, so that every assignment to it
    /// is a second one.
    set: bool,
    /// Whether a write to its field or element needs the `mut` as well.
    value: Value,
}

/// What a function does with one name.
#[derive(Default)]
struct Facts<'t> {
    locals: Vec<Local<'t>>,
    /// Whether something else binds the name, or may.
    others: bool,
    /// The writes to the name itself, which always need a `mut`, with their
    /// text on one line.
    writes: Vec<(Node<'t>, String)>,
    /// The same for writes to a field of the name, which need a `mut` only if
    /// the local is a [`Value::Struct`].
    field_writes: Vec<(Node<'t>, String)>,
    /// The same for writes to an element of the name and [`Value::Elements`].
    element_writes: Vec<(Node<'t>, String)>,
}

impl<'t> Facts<'t> {
    /// The only binding of the name.
    fn local(&self) -> Option<&Local<'t>> {
        match self.locals.as_slice() {
            [local] if !self.others => Some(local),
            _ => None,
        }
    }

    /// The writes that need a `mut` if the local has this `value`: those to the
    /// name, and those to a field or an element if the value can't be a
    /// reference; not in source order.
    fn all_writes(&self, value: Value) -> impl Iterator<Item = &(Node<'t>, String)> {
        let parts = match value {
            Value::Struct => &self.field_writes[..],
            Value::Elements => &self.element_writes[..],
            Value::Unclear => &[],
        };
        self.writes.iter().chain(parts)
    }
}

/// One version of a file.
struct Version<'t, 'a> {
    src: &'a str,
    root: Node<'t>,
    /// Whether `vec!` is surely the one of the standard library.
    std_vec: bool,
}

impl<'t, 'a> Version<'t, 'a> {
    fn text(&self, n: Node) -> &'a str {
        self.src.get(n.byte_range()).unwrap_or("")
    }

    /// Whether `n` is the plain name `name`.
    fn is(&self, n: Option<Node>, name: &str) -> bool {
        n.is_some_and(|n| n.kind() == "identifier" && self.text(n) == name)
    }

    /// The functions outside other functions, by the modules and the `impl` or
    /// `trait` header around them and their name; `None` for a repeated key.
    fn functions(&self) -> HashMap<String, Option<Node<'t>>> {
        let mut found = HashMap::new();
        let mut stack = vec![(self.root, String::new())];
        while let Some((parent, prefix)) = stack.pop() {
            let mut c = parent.walk();
            for n in parent.named_children(&mut c) {
                let name = n.child_by_field_name("name").map_or("", |id| self.text(id));
                match (n.kind(), n.child_by_field_name("body")) {
                    ("function_item", _) => {
                        found
                            .entry(format!("{prefix}{name}"))
                            .and_modify(|f| *f = None)
                            .or_insert(Some(n));
                    }
                    ("mod_item", Some(body)) => stack.push((body, format!("{prefix}{name}\n"))),
                    ("impl_item" | "trait_item", Some(body)) => {
                        let header = self.src.get(n.start_byte()..body.start_byte());
                        let header = header.unwrap_or("").trim_end();
                        stack.push((body, format!("{prefix}{header}\n")));
                    }
                    _ => {}
                }
            }
        }
        found
    }

    /// What `func` does with `name`. A function inside it can't write to its
    /// locals, but a binding there counts, which only prevents a finding.
    fn facts(&self, func: Node<'t>, name: &str) -> Facts<'t> {
        let mut facts = Facts::default();
        let mut stack = vec![(func, false)];
        while let Some((n, nested)) = stack.pop() {
            match n.kind() {
                "let_declaration" | "parameter" => match self.local(n, name) {
                    Some(local) => facts.locals.push(local),
                    None => facts.others |= self.binds(n.child_by_field_name("pattern"), name),
                },
                "let_condition" | "for_expression" => {
                    facts.others |= self.binds(n.child_by_field_name("pattern"), name);
                }
                "match_pattern" | "closure_parameters" => {
                    facts.others |= self.binds(Some(n), name);
                }
                "const_item" | "static_item" => {
                    facts.others |= self.is(n.child_by_field_name("name"), name);
                }
                "use_declaration" => facts.others |= mentions(self.text(n), name),
                "macro_invocation" => {
                    facts.others |= self.may_bind(n, name);
                    // Its arguments are tokens: no writes to be sure of.
                    continue;
                }
                _ if !nested => {
                    let target = written(n);
                    let writes = if self.is(target, name) {
                        Some(&mut facts.writes)
                    } else if self.is(target.and_then(field_owner), name) {
                        Some(&mut facts.field_writes)
                    } else if self.is(target.and_then(element_owner), name) {
                        Some(&mut facts.element_writes)
                    } else {
                        None
                    };
                    if let Some(writes) = writes {
                        let words: Vec<&str> = self.text(n).split_whitespace().collect();
                        writes.push((n, words.join(" ")));
                    }
                }
                _ => {}
            }
            let nested = nested || (n.kind() == "function_item" && n != func);
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c).map(|n| (n, nested)));
        }
        facts
    }

    /// The local that the `let` or parameter `n` binds, if its whole pattern
    /// is `name`, or if `n` is a `let` with `name` in a tuple pattern.
    fn local(&self, n: Node<'t>, name: &str) -> Option<Local<'t>> {
        let pattern = n.child_by_field_name("pattern")?;
        if n.kind() == "let_declaration" && pattern.kind() == "tuple_pattern" {
            // `let mut (a, b)` is not valid Rust.
            if has_mut(n) {
                return None;
            }
            return Some(Local {
                node: n,
                scope: n.parent(),
                mutable: self.in_tuple(pattern, name)?,
                set: n.child_by_field_name("value").is_some(),
                // Its part of the value may be a `&mut T`.
                value: Value::Unclear,
            });
        }
        let wrapped = pattern.kind() == "mut_pattern";
        let id = if wrapped {
            mut_target(pattern)
        } else {
            Some(pattern)
        };
        if !self.is(id, name) {
            return None;
        }
        let parameter = n.kind() == "parameter";
        let scope = if parameter {
            // Its list, then the function.
            n.parent()
                .and_then(|list| list.parent())
                .and_then(|func| func.child_by_field_name("body"))
        } else {
            n.parent()
        };
        let value = n.child_by_field_name("value");
        Some(Local {
            node: n,
            scope,
            mutable: wrapped || has_mut(n),
            set: parameter || value.is_some(),
            value: value.map_or(Value::Unclear, |v| {
                self.value(v, n.child_by_field_name("type"))
            }),
        })
    }

    /// What the value `v` of a `let` with the type annotation `ty` is. Only the
    /// node itself counts: a literal in parentheses, a block or a cast is
    /// unclear.
    fn value(&self, v: Node, ty: Option<Node>) -> Value {
        let elements = match v.kind() {
            "struct_expression" => return Value::Struct,
            "array_expression" => true,
            "macro_invocation" => {
                let path = v.child_by_field_name("macro");
                let path = path.map_or("", |id| self.text(id));
                self.std_vec && matches!(path, "vec" | "std::vec" | "alloc::vec")
            }
            _ => false,
        };
        if elements && !ty.is_some_and(|ty| ty.kind() == "reference_type") {
            Value::Elements
        } else {
            Value::Unclear
        }
    }

    /// Whether `tuple` binds `name` as `mut`; `None` unless it binds it exactly
    /// once, directly in the tuple or in one nested in it.
    fn in_tuple(&self, tuple: Node, name: &str) -> Option<bool> {
        let mut count = 0;
        imports::any_binder(tuple, |n| {
            count += usize::from(self.binder(n, name));
            count > 1
        });
        if count != 1 {
            return None;
        }
        let mut stack = vec![tuple];
        while let Some(n) = stack.pop() {
            let mut c = n.walk();
            for part in n.named_children(&mut c) {
                match part.kind() {
                    "tuple_pattern" => stack.push(part),
                    "mut_pattern" if self.is(mut_target(part), name) => return Some(true),
                    "identifier" if self.is(Some(part), name) => return Some(false),
                    // Not into other patterns: `ref mut a` has a `mut_pattern` too.
                    _ => {}
                }
            }
        }
        None
    }

    /// Whether `pattern` binds `name`, or has a macro that may.
    fn binds(&self, pattern: Option<Node>, name: &str) -> bool {
        pattern.is_some_and(|p| imports::any_binder(p, |n| self.binder(n, name)))
    }

    /// Whether `n`, from [`imports::any_binder`], is `name` or a macro that may
    /// bind it.
    fn binder(&self, n: Node, name: &str) -> bool {
        match n.kind() {
            "macro_invocation" => mentions(self.text(n), name),
            _ => self.text(n) == name,
        }
    }

    /// Whether `n` is a statement macro that may bind `name` for the
    /// statements after it.
    fn may_bind(&self, n: Node, name: &str) -> bool {
        let statement = n
            .parent()
            .is_some_and(|p| matches!(p.kind(), "block" | "expression_statement"));
        let path = n
            .child_by_field_name("macro")
            .map_or("", |id| self.text(id));
        let last = path.rsplit("::").next().unwrap_or("").trim();
        statement && !PLAIN_MACROS.contains(&last) && mentions(self.text(n), name)
    }
}

/// The `a` of the `mut_pattern` `mut a`.
fn mut_target(n: Node) -> Option<Node> {
    let mut c = n.walk();
    let last = n.named_children(&mut c).last();
    last
}

/// What `n` assigns to or borrows mutably.
fn written(n: Node) -> Option<Node> {
    match n.kind() {
        "assignment_expression" | "compound_assignment_expr" => n.child_by_field_name("left"),
        "reference_expression" if has_mut(n) => n.child_by_field_name("value"),
        _ => None,
    }
}

/// The `p` of `p.x`. One level only: in `p.a.b`, `p.a` may be a `&mut T`.
fn field_owner(n: Node) -> Option<Node> {
    if n.kind() != "field_expression" {
        return None;
    }
    n.child_by_field_name("value")
}

/// The `p` of `p[0]`. One level only, as for a field.
fn element_owner(n: Node) -> Option<Node> {
    if n.kind() != "index_expression" {
        return None;
    }
    // The grammar has no field name for it.
    n.named_child(0)
}

/// Whether `n` itself has a `mut`: not one in its type or its value.
fn has_mut(n: Node) -> bool {
    let mut c = n.walk();
    let found = n
        .named_children(&mut c)
        .any(|n| n.kind() == "mutable_specifier");
    found
}

/// `write`, cut to [`MAX_SNIPPET`] characters.
fn snippet(write: &str) -> String {
    let mut chars = write.chars();
    let mut out: String = chars.by_ref().take(MAX_SNIPPET).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muts_counts_bindings_by_name() {
        let cases: &[(&str, &[(&str, usize)])] = &[
            ("let mut x = 1; let mut x = 2;", &[("x", 2)]),
            ("fn f(mut a: u8, b: &mut T) {}", &[("a", 1)]),
            ("g(&mut x, & mut y); let p: *mut T;", &[]),
            ("mutable x; let commut y; mut_z w", &[]),
            ("let mut\n    total = 1;", &[("total", 1)]),
            ("é mut é = \"é\"; émut x", &[("é", 1)]),
            ("let mut", &[]),
            ("let mut ", &[]),
            ("mut (a, b)", &[]),
            ("", &[]),
        ];
        for (src, want) in cases {
            let want: HashMap<&str, usize> = want.iter().copied().collect();
            assert_eq!(muts(src), want, "{src}");
        }
    }

    /// No candidates means that no tree is looked at.
    #[test]
    fn only_a_dropped_mut_gives_candidates() {
        let base = "fn f(n: i32) -> i32 {\n    let mut total = n * 2;\n    g(n);\n    total\n}\n";
        let adds = base.replace("    total\n", "    total += 1;\n    total\n");
        let drops = base.replace("mut ", "");
        assert!(candidates(base, &adds, base).is_empty());
        assert!(candidates(base, &adds, &adds).is_empty());
        assert!(candidates(&drops, &drops, &adds).is_empty());
        assert_eq!(candidates(base, &drops, &adds), ["total"]);
        assert_eq!(candidates(base, &adds, &drops), ["total"]);

        let base = "fn f() -> i32 {\n    let mut p = P { x: 1 };\n    g();\n    p.x\n}\n";
        let adds = base.replace("    p.x\n", "    p.x = 5;\n    p.x\n");
        let drops = base.replace("mut ", "");
        assert!(candidates(base, &adds, base).is_empty());
        assert!(candidates(base, &adds, &adds).is_empty());
        assert_eq!(candidates(base, &drops, &adds), ["p"]);
        assert_eq!(candidates(base, &adds, &drops), ["p"]);

        let base = "fn f() -> i32 {\n    let (mut a, b) = (1, 2);\n    g();\n    a + b\n}\n";
        let adds = base.replace("    a + b\n", "    a += 1;\n    a + b\n");
        let drops = base.replace("mut ", "");
        assert!(candidates(base, &adds, base).is_empty());
        assert!(candidates(base, &adds, &adds).is_empty());
        assert_eq!(candidates(base, &drops, &adds), ["a"]);
        assert_eq!(candidates(base, &adds, &drops), ["a"]);

        let base = "fn f() -> i32 {\n    let mut p = [1, 2];\n    g();\n    p[1]\n}\n";
        let adds = base.replace("    p[1]\n", "    p[0] = 7;\n    p[1]\n");
        let drops = base.replace("mut ", "");
        assert!(candidates(base, &adds, base).is_empty());
        assert!(candidates(base, &adds, &adds).is_empty());
        assert_eq!(candidates(base, &drops, &adds), ["p"]);
        assert_eq!(candidates(base, &adds, &drops), ["p"]);
    }

    #[test]
    fn own_vec_finds_a_definition_or_an_import() {
        let cases = [
            ("macro_rules! vec {", true),
            ("macro_rules ! r#vec", true),
            ("macro_rules!vec{", true),
            ("use a::vec;", true),
            ("use a::{vec, b};", true),
            ("use a::{b, vec};", true),
            ("use a::{b, vec };", true),
            ("use a::b as vec;", true),
            ("vec![1]", false),
            ("use std::vec::Vec;", false),
            ("let vec = 1;", false),
            ("use a::b; g(vec, 1);", false),
            ("macro_rules! my_vec", false),
            ("é vec é", false),
            ("vec", false),
            ("", false),
        ];
        for (src, want) in cases {
            assert_eq!(own_vec(src), want, "{src}");
        }
    }

    #[test]
    fn a_long_write_is_cut_between_characters() {
        assert_eq!(snippet("total += 1"), "total += 1");
        let long = "é".repeat(MAX_SNIPPET + 1);
        assert_eq!(snippet(&long), format!("{}…", "é".repeat(MAX_SNIPPET)));
        let exact = "é".repeat(MAX_SNIPPET);
        assert_eq!(snippet(&exact), exact);
    }
}
