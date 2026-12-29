//! Part of check 1, [`FindingKind::BrokenReference`]: one side drops the `mut`
//! of a Rust local, the other adds a write to it in the same function. Git
//! merges this cleanly, but the result does not compile (`E0384`, `E0594` or
//! `E0596`). Or one side changes a method from `&self` to `&mut self`, and the
//! other adds a call of it on a local without `mut` (`E0596`).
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
//! A method is followed when it is in a plain `impl K` beside a struct `K`
//! without type parameters, every version of the merge has one method of that
//! name for a `K`, and only one side made its `&self` a `&mut self`. A call
//! `k.inc()` counts when `k` is a local without `mut` whose value is a struct
//! literal of exactly that `K`, by its name, a full path or one plain `use`. It
//! may be in any Rust file of the merge, in a closure too. A file is reported
//! when its merged text has such a call and the other side has more of them there
//! than base. The side that changed the method must have none in any file.
//!
//! Rust tries a method that takes `K` or `&K` before one that takes `&mut K`, so
//! a trait's method may be the one that is called. There is no finding when a
//! trait or a trait's `impl` in the merge has a method of that name, when a
//! common trait of the standard library does (a derive may add it), or when `K`
//! has an `impl` of a trait whose methods are not known. Nor is there one when
//! the method, its type or the call is under `#[cfg]` or an attribute not known
//! to leave it alone, when a macro may define any of them, or when the merge has
//! a `#[path]` or an `include!`.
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
//! call after the other side dropped the `mut`, a write in a macro or in a destructuring
//! assignment, a function defined twice (`#[cfg]` twins) or inside another one,
//! and a drop hidden by a new `mut` of the same name elsewhere in the file.
//!
//! Not reported for a method that now takes `&mut self`: a call on a local with
//! any other value (`K::new()`, `Self { .. }`, a literal of an alias of `K`, or
//! of a `K` from a glob import, `use super::*` included), on a parameter or on a
//! field; a call by path (`K::inc(&mut k)`) or in a macro's arguments; a call
//! under `#[test]` or `#[cfg(test)]`; a method of a generic type or of an `impl`
//! in another file or module than its type; and one that takes `self: &Self`.
//!
//! A finding for a method may be wrong when a trait has a method of the same
//! name and neither it nor its `impl` is in the merge's files, or when the call
//! can never be reached (the compiler does not check it then).
//!
//! # Cost
//!
//! One text scan of base and of each side for `mut` and a name. Only when a
//! side has fewer of one name are the trees looked at: the item level of each
//! version, then the functions both sides changed that mention the name. The
//! merged Rust files are then also scanned, once, for a `vec!` of their own.
//!
//! For the methods, one text scan of the changed files for `&mut self`. Only
//! when a side has a new one in a method the base names, and the other side
//! changed a file with that name: one walk of each version of the files with the
//! name for the definitions, then of the merged files for the calls, and then,
//! only if there is one, of the other versions.

use super::paths_rust::{
    children, name, scope, segments, text, At, Home, Names, Resolver, RustFile, Target as Strict,
    Versions,
};
use super::{imports, mentions, paths_rust, walk, FileAnalysis, Finding, FindingKind, MergeSide};
use super::{BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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

/// Attributes that change neither whether an item exists nor what it is.
const HARMLESS: &[&str] = &[
    "allow",
    "cold",
    "deny",
    "deprecated",
    "doc",
    "expect",
    "forbid",
    "inline",
    "must_use",
    "track_caller",
    "warn",
];

/// Attributes that add to a struct but leave its own methods alone.
const HARMLESS_ON_STRUCTS: &[&str] = &["derive", "non_exhaustive", "repr", "serde"];

/// Methods of common traits that take `self` or `&self`. A derive or a blanket
/// `impl` may give them to a type.
const TRAIT_METHODS: &[&str] = &[
    "as_ref",
    "borrow",
    "clamp",
    "clone",
    "clone_into",
    "cmp",
    "deref",
    "eq",
    "fmt",
    "ge",
    "gt",
    "hash",
    "into",
    "into_iter",
    "le",
    "lt",
    "max",
    "min",
    "ne",
    "partial_cmp",
    "serialize",
    "to_owned",
    "to_string",
    "try_into",
    "type_id",
];

/// Traits of the standard library with no method that takes `self` or `&self`
/// but the [`TRAIT_METHODS`].
const KNOWN_TRAITS: &[&str] = &[
    "AsMut",
    "AsRef",
    "Borrow",
    "BorrowMut",
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Deref",
    "DerefMut",
    "Display",
    "Drop",
    "Eq",
    "From",
    "FromStr",
    "Hash",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Send",
    "Sync",
    "TryFrom",
];

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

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
    receivers(files, opaque, out);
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

// ---------------------------------------------------------------- Methods

/// Report calls on a local without `mut` of a method that the other side
/// changed from `&self` to `&mut self`. The two may be in different files.
fn receivers(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let mut methods = BTreeSet::new();
    for f in rust() {
        methods.extend(made_mut(&f.src).into_iter().filter(|(method, side)| {
            let other = side.other().version();
            rust().any(|f| f.src[other] != f.src[BASE] && mentions(f.src[other], method))
        }));
    }
    let methods: BTreeSet<&str> = methods.into_iter().map(|(method, _)| method).collect();
    if methods.is_empty() {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    let mut texts = files.iter().flat_map(|f| &f.src).chain(opaque);
    if texts.any(|s| moves_modules(s)) {
        return;
    }
    // `None`: a file can't be parsed again, so its calls are unknown.
    out.extend(receiver_findings(&files, opaque, &methods).unwrap_or_default());
}

fn receiver_findings(
    files: &[RustFile],
    opaque: &[&str],
    methods: &BTreeSet<&str>,
) -> Option<Vec<Finding>> {
    let mut out = Vec::new();
    let targets = targets(files, opaque, methods)?;
    if targets.is_empty() {
        return Some(out);
    }
    let merged = calls(files, &targets, MERGED)?;
    if merged.is_empty() {
        return Some(out);
    }
    let base = calls(files, &targets, BASE)?;
    let ours = calls(files, &targets, OURS)?;
    let theirs = calls(files, &targets, THEIRS)?;
    for (target, t) in targets.iter().enumerate() {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if side.iter().any(|c| c.target == target) {
            continue; // Broken before the merge.
        }
        for (file, f) in files.iter().enumerate() {
            let here = |c: &&MethodCall| c.target == target && c.file == file;
            let Some(call) = merged.iter().find(here) else {
                continue;
            };
            if other.iter().filter(here).count() <= base.iter().filter(here).count() {
                continue;
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: t.method.to_string(),
                side: Some(t.side),
                message: format!(
                    "{} changed `{}::{}` from `&self` to `&mut self`, but {} added `{}` on a \
                     `{}` without `mut`.",
                    t.side.name(),
                    t.owner,
                    t.method,
                    t.side.other().name(),
                    snippet(&call.text),
                    call.local,
                ),
            });
        }
    }
    Some(out)
}

/// The methods that a side and the merged text have with `&mut self` more often
/// than base, by the texts alone, with that side.
fn made_mut<'a>(src: &[&'a str; 4]) -> Vec<(&'a str, MergeSide)> {
    let changed = SIDES.map(|side| src[side.version()] != src[BASE]);
    if changed == [false, false] {
        return Vec::new();
    }
    let merged = mut_selfs(src[MERGED]);
    if merged.is_empty() {
        return Vec::new();
    }
    let base = mut_selfs(src[BASE]);
    let old = |method: &str| base.get(method).copied().unwrap_or(0);
    let mut out = Vec::new();
    for (side, _) in SIDES.into_iter().zip(changed).filter(|(_, c)| *c) {
        for (method, count) in mut_selfs(src[side.version()]) {
            let kept = merged.get(method).is_some_and(|n| *n > old(method));
            if count > old(method) && kept && mentions(src[BASE], method) {
                out.push((method, side));
            }
        }
    }
    out
}

/// How often `src` writes `&mut self` as the first parameter after each
/// `fn NAME`, also with a lifetime.
fn mut_selfs(src: &str) -> HashMap<&str, usize> {
    let mut found = HashMap::new();
    for (i, word) in src.match_indices("mut") {
        let (Some(before), Some(after)) = (src.get(..i), src.get(i + word.len()..)) else {
            continue;
        };
        let rest = after.trim_start();
        let receiver = rest.len() < after.len()
            && rest
                .strip_prefix("self")
                .is_some_and(|r| r.trim_start().starts_with([',', ')']));
        if !receiver || before.ends_with(is_word) {
            continue;
        }
        let before = before.trim_end();
        let lifetime = before.trim_end_matches(is_word).strip_suffix('\'');
        let Some(head) = lifetime.unwrap_or(before).trim_end().strip_suffix('&') else {
            continue;
        };
        if !head.trim_end().ends_with('(') {
            continue; // Not the first parameter.
        }
        if let Some(method) = last_fn(head) {
            *found.entry(method).or_default() += 1;
        }
    }
    found
}

/// The name after the last `fn` in `src` that has one.
fn last_fn(src: &str) -> Option<&str> {
    src.rmatch_indices("fn").find_map(|(i, word)| {
        let after = src.get(i + word.len()..)?;
        let rest = after.trim_start();
        if rest.len() == after.len() || src.get(..i)?.ends_with(is_word) {
            return None;
        }
        let rest = rest.strip_prefix("r#").unwrap_or(rest);
        rest.split(|c| !is_word(c)).next().filter(|n| !n.is_empty())
    })
}

/// Whether a module may not be where its file's path says, or hold more than
/// its file shows.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path")
        || (src.contains("cfg_attr") && src.contains("path ="))
        || src.contains("include!")
}

/// A method that one side changed from `&self` to `&mut self`.
struct Target<'a> {
    method: &'a str,
    /// The struct it belongs to.
    owner: &'a str,
    /// The file of both, and the inline modules around them there.
    file: usize,
    scope: Vec<&'a str>,
    side: MergeSide,
}

/// A struct's place, the same in every version, for [`Resolver`].
struct Place<'a>(Home<'a>);

impl<'a> Versions<'a> for Place<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.0
    }
}

/// A method of an `impl` without a trait.
struct Method<'a> {
    name: &'a str,
    /// The last name in the path of the type.
    owner: &'a str,
    /// Its file, the inline modules around it, and whether it takes
    /// `&mut self` rather than `&self`. `None` when it can't be followed.
    usable: Option<(usize, Vec<&'a str>, bool)>,
}

/// A type that a module declares.
struct Declared<'a> {
    name: &'a str,
    file: usize,
    scope: Vec<&'a str>,
    /// Whether it is a struct without type parameters that is always there.
    plain: bool,
}

/// What the files say about the methods with some names.
#[derive(Default)]
struct Definitions<'a> {
    /// By version.
    methods: [Vec<Method<'a>>; 4],
    types: [Vec<Declared<'a>>; 4],
    /// The names of those that a trait or a trait's `impl` has.
    in_traits: HashSet<&'a str>,
    /// The traits that are declared, so that their methods are known.
    traits: HashSet<&'a str>,
    /// Each `impl` of a trait: the last name of the trait, and the type.
    impls: Vec<(&'a str, &'a str)>,
    /// Macro definitions, and calls that may stand for items.
    macros: Vec<&'a str>,
}

impl<'a> Definitions<'a> {
    fn add(&mut self, node: Node, src: &'a str, methods: &BTreeSet<&str>, v: usize, file: usize) {
        match node.kind() {
            "function_item" | "function_signature_item" => {
                let Some(name) = name(node, "name", src).filter(|n| methods.contains(n)) else {
                    return;
                };
                let block = node
                    .parent()
                    .filter(|p| p.kind() == "declaration_list")
                    .and_then(|p| p.parent());
                match block {
                    Some(b) if b.kind() == "trait_item" || has(b, "trait") => {
                        self.in_traits.insert(name);
                    }
                    Some(b) if b.kind() == "impl_item" => {
                        let ty = b.child_by_field_name("type");
                        self.methods[v].push(Method {
                            name,
                            owner: ty.and_then(|t| text(t, src)).map_or("", last_name),
                            usable: usable(node, b, src).map(|(scope, m)| (file, scope, m)),
                        });
                    }
                    _ => {}
                }
            }
            "struct_item" | "enum_item" | "union_item" | "type_item" => {
                if let (Some(name), Some((scope, false))) =
                    (name(node, "name", src), scope(node, src))
                {
                    let plain = node.kind() == "struct_item"
                        && !has(node, "type_parameters")
                        && always_there(node, src, HARMLESS_ON_STRUCTS);
                    self.types[v].push(Declared {
                        name,
                        file,
                        scope,
                        plain,
                    });
                }
            }
            "trait_item" => self.traits.extend(name(node, "name", src)),
            "impl_item" => {
                let part = |field| text(node.child_by_field_name(field)?, src);
                if let (Some(of), Some(ty)) = (part("trait"), part("type")) {
                    self.impls.push((last_name(of), ty));
                }
            }
            "macro_definition" => self.macros.extend(text(node, src)),
            "macro_invocation" if may_be_items(node, src) => self.macros.extend(text(node, src)),
            _ => {}
        }
    }

    /// Whether a call of `method` on an `owner` may be of something else.
    fn unclear(&self, method: &str, owner: &str) -> bool {
        TRAIT_METHODS.contains(&method)
            || self.in_traits.contains(method)
            || self.impls.iter().any(|(of, ty)| {
                mentions(ty, owner) && !KNOWN_TRAITS.contains(of) && !self.traits.contains(of)
            })
            || self
                .macros
                .iter()
                .any(|m| mentions(m, method) || mentions(m, owner))
    }

    /// Where the only `owner::method` of version `v` is, and whether it takes
    /// `&mut self`; `None` unless its type is a plain struct beside it.
    fn only(&self, method: &str, owner: &str, v: usize) -> Option<&(usize, Vec<&'a str>, bool)> {
        let mut same = self.methods[v]
            .iter()
            .filter(|m| m.name == method && m.owner == owner);
        let (Some(only), None) = (same.next(), same.next()) else {
            return None;
        };
        let found = only.usable.as_ref()?;
        let mut types = self.types[v]
            .iter()
            .filter(|t| t.name == owner && t.file == found.0 && t.scope == found.1);
        (types.next()?.plain && types.next().is_none()).then_some(found)
    }
}

/// The methods that only one side changed from `&self` to `&mut self`, out of
/// those named in `methods`; `None` when a file can't be parsed again.
fn targets<'a>(
    files: &[RustFile<'_, 'a>],
    opaque: &[&str],
    methods: &BTreeSet<&str>,
) -> Option<Vec<Target<'a>>> {
    let mut found = Definitions::default();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if methods.iter().any(|m| mentions(src, m)) {
                walk(&*f.trees[v].get()?, |node| {
                    found.add(node, src, methods, v, file);
                });
            }
        }
    }
    let mut out = Vec::new();
    for m in &found.methods[BASE] {
        let (method, owner) = (m.name, m.owner);
        let [Some(base), Some(ours), Some(theirs), Some(merged)] =
            [BASE, OURS, THEIRS, MERGED].map(|v| found.only(method, owner, v))
        else {
            continue;
        };
        let side = match [base, ours, theirs, merged].map(|d| d.2) {
            [false, true, false, true] => MergeSide::Ours,
            [false, false, true, true] => MergeSide::Theirs,
            _ => continue,
        };
        let moved = |d: &(usize, Vec<&str>, bool)| d.0 != base.0 || d.1 != base.1;
        if [ours, theirs, merged].into_iter().any(moved)
            || found.unclear(method, owner)
            || paths_rust::may_define(opaque, "fn", method)
            || paths_rust::may_define(opaque, "struct", owner)
        {
            continue;
        }
        out.push(Target {
            method,
            owner,
            file: base.0,
            scope: base.1.clone(),
            side,
        });
    }
    Some(out)
}

/// The inline modules around the method `item` of `block`, a plain `impl K`,
/// and whether it takes `&mut self` rather than `&self`. `None` for any other
/// method, or one that may be compiled out or rewritten.
fn usable<'a>(item: Node, block: Node, src: &'a str) -> Option<(Vec<&'a str>, bool)> {
    let ty = block.child_by_field_name("type")?;
    if ty.kind() != "type_identifier"
        || has(block, "type_parameters")
        || !always_there(item, src, &[])
    {
        return None;
    }
    let (scope, false) = scope(block, src)? else {
        return None;
    };
    let params = children(item.child_by_field_name("parameters")?);
    let this = params.into_iter().find(|p| p.kind() == "self_parameter")?;
    let by_ref = children(this).iter().any(|p| p.kind() == "&");
    by_ref.then(|| (scope, has_mut(this)))
}

fn has(n: Node, field: &str) -> bool {
    n.child_by_field_name(field).is_some()
}

/// The last name of the path `path`, without type arguments.
fn last_name(path: &str) -> &str {
    let path = path.split('<').next().unwrap_or(path);
    segments(path).pop().unwrap_or(path)
}

/// Whether `item` and all around it have only [`HARMLESS`] attributes, or ones
/// in `more`: no `#[cfg]`, and no macro that may rewrite it.
fn always_there(item: Node, src: &str, more: &[&str]) -> bool {
    let path = |a: Node| text(a.named_child(0)?.named_child(0)?, src);
    let harmless = |a: Node| path(a).is_some_and(|p| HARMLESS.contains(&p) || more.contains(&p));
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item" && !harmless(a) {
                return false;
            }
            above = a.prev_sibling();
        }
        let inside = match n.kind() {
            // `#![cfg(..)]`; most others only set lints or features.
            "source_file" | "declaration_list" | "block" => children(n).into_iter().any(|c| {
                c.kind() == "inner_attribute_item"
                    && path(c).map_or(true, |p| matches!(p, "cfg" | "cfg_attr"))
            }),
            // These hold the attributes above them.
            "match_arm" | "field_initializer" => children(n)
                .into_iter()
                .any(|c| c.kind() == "attribute_item" && !harmless(c)),
            _ => false,
        };
        if inside {
            return false;
        }
        next = n.parent();
    }
    true
}

/// Whether the macro call `node` may stand for items: it is among those of a
/// module, an `impl` or a trait, or it is a statement.
fn may_be_items(node: Node, src: &str) -> bool {
    let around = match node.parent() {
        Some(p) if p.kind() == "expression_statement" => p.parent(),
        p => p,
    };
    around.is_some_and(|p| match p.kind() {
        "source_file" | "declaration_list" => true,
        "block" => !name(node, "macro", src).is_some_and(|m| PLAIN_MACROS.contains(&m)),
        _ => false,
    })
}

/// Whether a macro call in a block around `node` may define an item there,
/// which would hide what the module binds.
fn macro_may_define(node: Node, src: &str) -> bool {
    let mut parent = node.parent();
    while let Some(n) = parent {
        let may = |c: Node| {
            let call = match c.kind() {
                "expression_statement" => c.named_child(0),
                _ => Some(c),
            };
            call.is_some_and(|c| c.kind() == "macro_invocation" && may_be_items(c, src))
        };
        if n.kind() == "block" && children(n).into_iter().any(may) {
            return true;
        }
        parent = n.parent();
    }
    false
}

/// A call of a target on a local that needs a `mut` for it and has none.
struct MethodCall<'a> {
    /// Its index.
    target: usize,
    file: usize,
    local: &'a str,
    /// The call on one line.
    text: String,
}

/// A call `k.inc()` of a method with a target's name, on a local without `mut`
/// that holds a struct literal.
struct Found<'t, 'a> {
    call: Node<'t>,
    method: &'a str,
    local: &'a str,
    /// The path of the literal.
    ty: Node<'t>,
}

/// The calls of `targets` in version `v`, by file in source order; `None` when
/// a file can't be parsed again.
fn calls<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &[Target<'a>],
    v: usize,
) -> Option<Vec<MethodCall<'a>>> {
    let mut out = Vec::new();
    let homes: Vec<BTreeMap<&str, Place>> = targets
        .iter()
        .map(|t| {
            let home = Home {
                file: t.file,
                scope: t.scope.clone(),
            };
            BTreeMap::from([(t.owner, Place(home))])
        })
        .collect();
    let resolvers: Vec<_> = homes.iter().map(|h| Resolver::new(files, h)).collect();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !targets.iter().any(|t| mentions(src, t.method)) {
            continue;
        }
        let tree = f.trees[v].get()?;
        let mut found = on_literals(tree.root_node(), src, targets);
        if found.is_empty() {
            continue;
        }
        found.sort_by_key(|c| c.call.start_byte());
        for (target, (t, resolver)) in targets.iter().zip(&resolvers).enumerate() {
            if !found.iter().any(|c| c.method == t.method) {
                continue;
            }
            let mut bound = Bound::new();
            walk(&tree, |node| bound.add(node, src, t, file));
            for c in found.iter().filter(|c| c.method == t.method) {
                let leads = bound
                    .at(c.ty, src, v, file)
                    .is_some_and(|(path, at)| resolver.resolve(&path, &at).is_some());
                if leads {
                    let words = text(c.call, src).unwrap_or("").split_whitespace();
                    out.push(MethodCall {
                        target,
                        file,
                        local: c.local,
                        text: words.collect::<Vec<_>>().join(" "),
                    });
                }
            }
        }
    }
    Some(out)
}

/// The calls under `root` of methods with a target's name on a local without
/// `mut` that holds a struct literal.
fn on_literals<'t, 'a>(root: Node<'t>, src: &'a str, targets: &[Target]) -> Vec<Found<'t, 'a>> {
    let version = Version {
        src,
        root,
        std_vec: false,
    };
    // By function and name.
    let mut locals: HashMap<(usize, &str), Option<Literal>> = HashMap::new();
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(call) = stack.pop() {
        let mut c = call.walk();
        stack.extend(call.named_children(&mut c));
        let Some((value, method)) = method_call(call, src) else {
            continue;
        };
        if !targets.iter().any(|t| t.method == method) {
            continue;
        }
        let (Some(func), Some(local)) = (function_around(call), text(value, src)) else {
            continue;
        };
        let known = locals
            .entry((func.id(), local))
            .or_insert_with(|| literal(&version, func, local));
        let Some(Literal { item, scope, ty }) = *known else {
            continue;
        };
        if call.start_byte() >= item.end_byte()
            && call.end_byte() <= scope.end_byte()
            && always_there(call, src, &[])
        {
            out.push(Found {
                call,
                method,
                local,
                ty,
            });
        }
    }
    out
}

/// The `k` and `inc` of the call `k.inc(..)`.
fn method_call<'t, 'a>(call: Node<'t>, src: &'a str) -> Option<(Node<'t>, &'a str)> {
    if call.kind() != "call_expression" {
        return None;
    }
    let mut callee = call.child_by_field_name("function")?;
    if callee.kind() == "generic_function" {
        callee = callee.child_by_field_name("function")?;
    }
    if callee.kind() != "field_expression" {
        return None;
    }
    let value = callee.child_by_field_name("value")?;
    (value.kind() == "identifier").then_some((value, name(callee, "field", src)?))
}

/// The function whose locals the code at `node` can use.
fn function_around(node: Node) -> Option<Node> {
    let mut n = node.parent()?;
    while n.kind() != "function_item" {
        if matches!(n.kind(), "const_item" | "static_item" | "mod_item") {
            return None;
        }
        n = n.parent()?;
    }
    Some(n)
}

/// A `let` without `mut` that gives its local a struct literal.
#[derive(Clone, Copy)]
struct Literal<'t> {
    item: Node<'t>,
    /// The block the local is visible in.
    scope: Node<'t>,
    /// The path of the literal.
    ty: Node<'t>,
}

/// The [`Literal`] that alone binds `local` in `func`.
fn literal<'t>(version: &Version<'t, '_>, func: Node<'t>, local: &str) -> Option<Literal<'t>> {
    // `k` and `r#k` are one name, which `facts` does not know.
    let plain = local.strip_prefix("r#").unwrap_or(local);
    if version.text(func).contains(&format!("r#{plain}")) {
        return None;
    }
    let facts = version.facts(func, local);
    let l = facts.local()?;
    if l.mutable || !l.set || l.value != Value::Struct || !always_there(l.node, version.src, &[]) {
        return None;
    }
    let ty = l.node.child_by_field_name("value")?;
    let ty = ty.child_by_field_name("name")?;
    let (item, scope) = (l.node, l.scope?);
    matches!(ty.kind(), "type_identifier" | "scoped_type_identifier").then_some(Literal {
        item,
        scope,
        ty,
    })
}

/// What a file binds, as far as the path of a literal of a target needs it.
struct Bound<'a> {
    names: Names<'a>,
    /// `Names` leaves enums out, but one may hide an import's `as` name.
    enums: HashSet<&'a str>,
    /// The `use` declarations inside functions.
    local_uses: Vec<&'a str>,
    /// Those that may be compiled out.
    unsure_uses: Vec<&'a str>,
}

impl<'a> Bound<'a> {
    fn new() -> Self {
        Bound {
            names: Names::new(Strict::Enum),
            enums: HashSet::new(),
            local_uses: Vec::new(),
            unsure_uses: Vec::new(),
        }
    }

    fn add(&mut self, node: Node, src: &'a str, t: &Target, file: usize) {
        match node.kind() {
            // The target itself; any other struct of that name may hide it.
            "struct_item"
                if file == t.file
                    && name(node, "name", src) == Some(t.owner)
                    && matches!(scope(node, src), Some((at, false)) if at == t.scope) =>
            {
                return;
            }
            "enum_item" => self.enums.extend(name(node, "name", src)),
            "use_declaration" => {
                let written = text(node, src).unwrap_or("");
                if !matches!(scope(node, src), Some((_, false))) {
                    self.local_uses.push(written);
                } else if !always_there(node, src, &[]) {
                    self.unsure_uses.push(written);
                }
                // `Names` would follow `use super::*`.
                if written.contains('*') && mentions(written, "super") {
                    return;
                }
            }
            _ => {}
        }
        self.names.add(node, src);
    }

    /// The path `ty` of a literal and where it is written; `None` when its
    /// first name may mean something that [`Resolver`] does not know.
    fn at(
        &self,
        ty: Node,
        src: &'a str,
        v: usize,
        file: usize,
    ) -> Option<(Vec<&'a str>, At<'_, 'a>)> {
        let path = segments(text(ty, src)?);
        let (scope, nested) = scope(ty, src)?;
        let (first, rest) = path.split_first()?;
        let rooted = !rest.is_empty() && matches!(*first, "crate" | "self" | "super");
        let hidden = || {
            self.enums.contains(first)
                || self
                    .local_uses
                    .iter()
                    .any(|u| u.contains('*') || mentions(u, first))
                || self.unsure_uses.iter().any(|u| mentions(u, first))
                || macro_may_define(ty, src)
        };
        if !rooted && hidden() {
            return None;
        }
        let at = At {
            v,
            file,
            names: &self.names,
            scope,
            nested,
        };
        Some((path, at))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn mut_selfs_counts_methods_by_name() {
        let cases: &[(&str, &[(&str, usize)])] = &[
            (
                "fn inc(&mut self) {} fn inc(&mut self, n: u8);",
                &[("inc", 2)],
            ),
            ("fn r#a<'a>(&'a mut self) {}", &[("a", 1)]),
            ("fn a(\n    & mut\n    self,\n) {}", &[("a", 1)]),
            ("fn a<T: Into<fn(u8)>, F: Fn()>(&mut self) {}", &[("a", 1)]),
            ("fn a(&self) {} fn b(mut self) {} fn c(self) {}", &[]),
            (
                "fn a(x: &mut selfish, y: &mut self::T) { g(&mut self.x) }",
                &[],
            ),
            ("fn a(x: u8, &mut self) {}", &[]),
            ("defn a(&mut self)", &[]),
            ("é fn é(&'é mut self) {} é", &[("é", 1)]),
            ("(&mut self)", &[]),
            ("fn (&mut self)", &[]),
            ("fn a(&mut self", &[]),
            ("fn a(&mut", &[]),
            ("mut self)", &[]),
            ("", &[]),
        ];
        for (src, want) in cases {
            let want: HashMap<&str, usize> = want.iter().copied().collect();
            assert_eq!(mut_selfs(src), want, "{src}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["src/a.rs", "src/b.rs"])
            .map(|(&[base, ours, theirs, merged], path)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).unwrap()
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_receiver_changed() {
        const REF: &str = "pub struct K;\nimpl K {\n    pub fn inc(&self) {}\n}\n";
        const MUT: &str = "pub struct K;\nimpl K {\n    pub fn inc(&mut self) {}\n}\n";
        const BODY: &str = "pub struct K;\nimpl K {\n    pub fn inc(&self) { g() }\n}\n";
        const MORE: &str =
            "pub struct K;\nimpl K {\n    pub fn inc(&self) {}\n    fn dec(&mut self) {}\n}\n";
        const USE: &str = "pub fn f() { let k = crate::a::K {}; k.inc() }\n";
        const OTHER: &str = "pub fn f() { g() }\n";
        let changed = [REF, MUT, REF, MUT];
        let used = ["", "", USE, USE];
        assert_eq!(cost(&[changed, used]), (1, true));
        for (name, files) in [
            ("a changed body", [[REF, BODY, REF, BODY], used]),
            ("a new method", [[REF, MORE, REF, MORE], used]),
            ("back to `&self`", [[MUT, REF, MUT, REF], used]),
            ("nothing changed", [[MUT; 4], used]),
            ("not kept", [[REF, MUT, REF, REF], used]),
            ("no use of the name", [changed, ["", "", OTHER, OTHER]]),
            ("a use on the same side", [changed, ["", USE, "", USE]]),
            ("an old use", [changed, [USE; 4]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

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
