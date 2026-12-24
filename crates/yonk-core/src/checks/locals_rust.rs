//! Part of check 1, [`FindingKind::BrokenReference`]: one side renames or
//! removes a local of a Rust function (or a loop label), the other adds a use
//! of the old name in the same function. Git merges this cleanly, but the
//! result does not compile (`E0425`, or `E0426` for a label).
//!
//! # What counts
//!
//! Only a function both sides changed is looked at. A name is a candidate when
//! exactly one side's version of the function binds it less often than base
//! does: with a `let`, a parameter, a closure parameter, a `match`, `if let`,
//! `while let` or `for` pattern, or a label. It is reported when the merged
//! function has a use of it that nothing binds, and no other version of the
//! file has such a use.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out. A name counts as bound when an item, a glob import, a prelude function
//! or a macro that mentions it may bind it in an enclosing scope. The
//! arguments of a macro are tokens, so in the merged text only those of the
//! standard macros that take plain values (`println!`, `assert!`, `vec!`) and
//! of the logging macros of `tracing` and `log` (`info!`, `info_span!`) count,
//! and not when the tokens may bind names of their own. In the other versions
//! any macro's tokens count, which can only prevent a finding. The name of a
//! logging field (`x` in `info!(x = 1)`) or of a format argument
//! (`println!("{x}", x = 1)`) is a use in no version.
//!
//! An inline format argument (`"{x}"`, `"{:x$}"`) is a use too, unless the macro
//! has an argument of that name (`x = 1`). In the merged text the string must be
//! the format string of one of those macros, by its position among the
//! arguments. `panic!`, `assert!`, `debug_assert!` and `unreachable!` count even
//! with only a literal message, which editions before 2021 print verbatim: the
//! edition isn't visible here.
//!
//! # Known gaps
//!
//! Not reported: a use in `log`'s `x:?` shorthand, in a width after the `0`
//! flag (`"{:0x$}"`) or in the arguments of any other macro, format strings
//! included; a use next to a statement macro outside those lists which mentions
//! the name; a function that a side renamed or moved to another `impl`, or that
//! is defined twice (`#[cfg]` twins); a function inside a function, unless both
//! sides changed the outer one.
//!
//! # Cost
//!
//! One walk of the item level of each version, then one of each function both
//! sides changed. Uses are only looked for when a side dropped a binding, and
//! in the merged function first.

use super::{imports, imports::Space, mentions, FileAnalysis, Finding, FindingKind, MergeSide};
use super::{BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, HashMap};
use tree_sitter::Node;

/// The standard macros whose arguments are plain values.
const VALUE_MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "eprint",
    "eprintln",
    "format",
    "format_args",
    "panic",
    "print",
    "println",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

/// The macros of `tracing` and `log` whose arguments are values and fields: in
/// `x = y`, `x` only names a field. Most other crates' macros of these names
/// take plain values too.
const LOG_MACROS: &[&str] = &[
    "debug",
    "debug_span",
    "error",
    "error_span",
    "info",
    "info_span",
    "trace",
    "trace_span",
    "warn",
    "warn_span",
];

/// Like [`LOG_MACROS`], but with names so generic that they only count with a
/// `Level` among the arguments.
const LEVEL_MACROS: &[&str] = &["event", "log", "span"];

/// The macros of [`VALUE_MACROS`] that format a string, with the number of
/// arguments before it.
const FORMAT_MACROS: &[(&str, usize)] = &[
    ("assert", 1),
    ("assert_eq", 2),
    ("assert_ne", 2),
    ("debug_assert", 1),
    ("debug_assert_eq", 2),
    ("debug_assert_ne", 2),
    ("eprint", 0),
    ("eprintln", 0),
    ("format", 0),
    ("format_args", 0),
    ("panic", 0),
    ("print", 0),
    ("println", 0),
    ("todo", 0),
    ("unimplemented", 0),
    ("unreachable", 0),
    ("write", 1),
    ("writeln", 1),
];

/// The logging macros that format a message. The name of a span is no format
/// string.
const MESSAGE_MACROS: &[&str] = &["debug", "error", "event", "info", "log", "trace", "warn"];

/// The functions the prelude binds in every file.
const PRELUDE: &[&str] = &["align_of", "align_of_val", "drop", "size_of", "size_of_val"];

/// Tokens after which a macro's arguments may bind names of their own.
const BINDING_TOKENS: &[&str] = &[
    "=>", "=", "|", "let", "for", "match", "fn", "const", "static", "use",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    let known = out.len();
    for f in files.iter().filter(|f| f.lang.name() == "rust") {
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let trees = [BASE, OURS, THEIRS, MERGED].map(|v| f.tree(v));
        let version = |v: usize| {
            let root = trees[v].as_ref()?.root_node();
            (!root.has_error()).then_some(Version {
                lang: f.lang,
                src: f.src[v],
                root,
            })
        };
        let (Some(base), Some(ours), Some(theirs), Some(merged)) = (
            version(BASE),
            version(OURS),
            version(THEIRS),
            version(MERGED),
        ) else {
            continue;
        };
        for (name, side, func, uses) in unbound(&base, &ours, &theirs, &merged) {
            let reported = out.iter().take(known).any(|o| {
                o.kind == FindingKind::BrokenReference
                    && o.path.as_deref() == f.path
                    && o.symbol == name
            });
            if reported {
                continue;
            }
            let uses = match uses {
                1 => "1 use".to_string(),
                n => format!("{n} uses"),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "local `{name}` of function `{func}` was renamed or removed in {}, but the merged function still has {uses} of it, added in {}",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
    }
}

/// The names the merge left unbound: each with the side that dropped the
/// binding, the function, and the number of uses there.
fn unbound<'a>(
    base: &Version<'_, 'a>,
    ours: &Version<'_, 'a>,
    theirs: &Version<'_, 'a>,
    merged: &Version<'_, 'a>,
) -> Vec<(&'a str, MergeSide, &'a str, usize)> {
    let mut out = Vec::new();
    let functions = [base, ours, theirs].map(Version::functions);
    let mut merged_functions: Vec<_> = merged.functions().into_iter().collect();
    merged_functions.sort_by_key(|(_, func)| func.map(|n| n.start_byte()));
    for (key, func) in merged_functions {
        let [b, o, t] = [0, 1, 2].map(|v| functions[v].get(&key).copied().flatten());
        let (Some(func), Some(b), Some(o), Some(t)) = (func, b, o, t) else {
            continue;
        };
        let before = base.text(b);
        if ours.text(o) == before || theirs.text(t) == before {
            continue;
        }
        let Some(func_name) = func
            .child_by_field_name("name")
            .and_then(|n| merged.text(n))
        else {
            continue;
        };
        let (in_ours, in_theirs) = (ours.binders(o), theirs.binders(t));
        for (name, count) in base.binders(b) {
            let fewer = |side: &BTreeMap<&str, usize>| side.get(name).copied().unwrap_or(0) < count;
            let side = match (fewer(&in_ours), fewer(&in_theirs)) {
                (true, false) => MergeSide::Ours,
                (false, true) => MergeSide::Theirs,
                _ => continue,
            };
            let uses = merged.free_uses(func, name, true).count();
            if uses > 0
                && [base, ours, theirs]
                    .iter()
                    .all(|v| v.free_uses(v.root, name, false).next().is_none())
            {
                out.push((name, side, func_name, uses));
            }
        }
    }
    out
}

/// One version of a file.
struct Version<'t, 'a> {
    lang: Language,
    src: &'a str,
    root: Node<'t>,
}

impl<'t, 'a> Version<'t, 'a> {
    fn text(&self, n: Node) -> Option<&'a str> {
        self.src.get(n.byte_range())
    }

    fn is(&self, n: Node, name: &str) -> bool {
        self.text(n) == Some(name)
    }

    /// The functions outside other functions, by the modules and the `impl` or
    /// `trait` header around them and their name; `None` for a repeated key.
    fn functions(&self) -> HashMap<String, Option<Node<'t>>> {
        let mut found = HashMap::new();
        let mut stack = vec![(self.root, String::new())];
        while let Some((parent, prefix)) = stack.pop() {
            let mut c = parent.walk();
            for n in parent.named_children(&mut c) {
                let name = n.child_by_field_name("name").and_then(|id| self.text(id));
                let body = n.child_by_field_name("body");
                match (n.kind(), body) {
                    ("function_item", _) => {
                        let key = format!("{prefix}{}", name.unwrap_or(""));
                        found
                            .entry(key)
                            .and_modify(|f| *f = None)
                            .or_insert(Some(n));
                    }
                    ("mod_item", Some(body)) => {
                        stack.push((body, format!("{prefix}{}\n", name.unwrap_or(""))));
                    }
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

    /// How often `func` binds each name: a local by its name, a label with its
    /// quote (`'a`).
    fn binders(&self, func: Node) -> BTreeMap<&'a str, usize> {
        let mut found = BTreeMap::new();
        let mut stack = vec![func];
        while let Some(n) = stack.pop() {
            let pattern = match n.kind() {
                "let_declaration" | "let_condition" | "parameter" | "for_expression" => {
                    n.child_by_field_name("pattern")
                }
                "match_pattern" => Some(n),
                // Its typed parameters are `parameter` nodes of their own.
                "closure_parameters" => {
                    let mut c = n.walk();
                    for p in n.named_children(&mut c) {
                        if p.kind() != "parameter" {
                            self.count_pattern(p, &mut found);
                        }
                    }
                    None
                }
                _ => None,
            };
            if let Some(pattern) = pattern {
                self.count_pattern(pattern, &mut found);
            }
            if let Some(label) = own_label(n).and_then(|l| self.text(l)) {
                *found.entry(label).or_default() += 1;
            }
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
        found
    }

    fn count_pattern(&self, pattern: Node, found: &mut BTreeMap<&'a str, usize>) {
        imports::any_binder(pattern, |n| {
            if let Some(name) = self.text(n).filter(|t| is_local(t)) {
                if n.kind() != "macro_invocation" {
                    *found.entry(name).or_default() += 1;
                }
            }
            false
        });
    }

    /// The uses of `name` under `root` that nothing binds. `strict` counts the
    /// tokens of a macro only when they are plainly values.
    fn free_uses<'s>(
        &'s self,
        root: Node<'t>,
        name: &'s str,
        strict: bool,
    ) -> impl Iterator<Item = Node<'t>> + 's {
        let start = root.start_byte();
        let text = self.text(root).unwrap_or("");
        let word = |c: Option<char>| c.is_some_and(|c| c == '_' || c.is_alphanumeric());
        text.match_indices(name)
            .filter(move |(i, _)| {
                let before = text.get(..*i).and_then(|t| t.chars().next_back());
                let after = text.get(i + name.len()..).and_then(|t| t.chars().next());
                !word(before) && !word(after)
            })
            .filter_map(move |(i, _)| {
                let at = start + i;
                let node = root.descendant_for_byte_range(at, at + name.len())?;
                Some((at, node))
            })
            .filter(move |(at, n)| match n.kind() {
                "label" => self.is(*n, name) && self.unbound_label(*n, name),
                "identifier" => {
                    self.is(*n, name) && self.is_use(*n, strict) && !self.hidden(*n, name)
                }
                "string_content" => {
                    self.is_format_use(*n, *at, name, strict) && !self.hidden(*n, name)
                }
                _ => false,
            })
            .map(|(_, n)| n)
    }

    /// Whether `label` is the target of a `break` or `continue` that no loop or
    /// block around it has.
    fn unbound_label(&self, label: Node, name: &str) -> bool {
        let jump = label.parent();
        if !jump.is_some_and(|p| matches!(p.kind(), "break_expression" | "continue_expression")) {
            return false;
        }
        let mut scope = jump;
        while let Some(n) = scope {
            match n.kind() {
                "function_item" | "closure_expression" | "async_block" => return true,
                _ if own_label(n).is_some_and(|l| self.is(l, name)) => return false,
                _ => scope = n.parent(),
            }
        }
        true
    }

    /// Whether the identifier `n` reads or writes a value by its plain name.
    fn is_use(&self, n: Node, strict: bool) -> bool {
        let Some(parent) = n.parent() else {
            return false;
        };
        let is = |field| parent.child_by_field_name(field) == Some(n);
        match parent.kind() {
            "token_tree" => self.is_token_use(n, parent, strict),
            "label"
            | "lifetime"
            | "attribute"
            | "visibility_modifier"
            | "scoped_identifier"
            | "scoped_type_identifier"
            | "use_declaration"
            | "use_list"
            | "use_as_clause"
            | "scoped_use_list"
            | "use_wildcard"
            | "extern_crate_declaration"
            | "closure_parameters"
            | "token_tree_pattern"
            | "token_repetition_pattern"
            | "token_repetition" => false,
            "generic_function" => !is("function"),
            "macro_invocation" => !is("macro"),
            "match_pattern" => is("condition"),
            "parameter" | "variadic_parameter" | "let_declaration" | "let_condition"
            | "for_expression" => !is("pattern"),
            kind if kind.ends_with("_pattern") => false,
            _ => !is("name"),
        }
    }

    /// [`is_use`](Self::is_use) for a token of a macro's arguments. The name of
    /// a logging field or a format argument is no use, `strict` or not: counted
    /// in an old version, it would hide a finding.
    fn is_token_use(&self, n: Node, tree: Node, strict: bool) -> bool {
        let before = beside(n, Node::prev_sibling).map_or("", |t| t.kind());
        let after = beside(n, Node::next_sibling);
        let after_kind = after.map_or("", |t| t.kind());
        if matches!(before, "." | "::" | "'") || matches!(after_kind, ":" | "::") {
            return false;
        }
        let called = after
            .filter(|t| t.kind() == "token_tree")
            .and_then(|t| self.text(t))
            .is_some_and(|t| t.starts_with('('));
        if strict && (after_kind == "!" || called) {
            return false;
        }
        let Some((invocation, args)) = self.macro_around(tree, strict) else {
            return false;
        };
        let log = self.is_log_macro(invocation);
        if log && names_field(n) {
            return false;
        }
        // `x = 1` after a format string names an argument.
        if before == "," && after_kind == "=" {
            let formats = self
                .macro_name(tree, invocation, args)
                .filter(|m| FORMAT_MACROS.iter().any(|(f, _)| f == m));
            if formats.is_some_and(|m| !self.defines_macro(invocation, m)) {
                return false;
            }
        }
        !strict || ((log || self.is_value_macro(invocation)) && !binds_tokens(args, log))
    }

    /// The `macro_invocation` around the token group `tree`, and its arguments.
    /// `None` outside of one and, if `strict`, when a group on the way there may
    /// hold something other than values.
    fn macro_around(&self, tree: Node<'t>, strict: bool) -> Option<(Node<'t>, Node<'t>)> {
        let mut group = tree;
        loop {
            let up = group.parent()?;
            if up.kind() != "token_tree" {
                return (up.kind() == "macro_invocation").then_some((up, group));
            }
            if strict && !self.is_value_group(group) {
                return None;
            }
            group = up;
        }
    }

    /// The name of the macro whose arguments are `group`, a token group in the
    /// `args` of `invocation`; `None` for plain parentheses.
    fn macro_name(&self, group: Node, invocation: Node, args: Node) -> Option<&'a str> {
        if group == args {
            let path = self.text(invocation.child_by_field_name("macro")?)?;
            return path.rsplit("::").next().map(str::trim);
        }
        let bang = beside(group, Node::prev_sibling).filter(|t| t.kind() == "!")?;
        let name = beside(bang, Node::prev_sibling).filter(|m| m.kind() == "identifier")?;
        self.text(name)
    }

    /// Whether the `name` at byte `at`, in the `content` of a string, is an
    /// inline format argument. Without `strict`, a string in any macro may be a
    /// format string.
    fn is_format_use(&self, content: Node<'t>, at: usize, name: &str, strict: bool) -> bool {
        let Some(literal) = content.parent() else {
            return false;
        };
        let Some(group) = literal.parent().filter(|g| g.kind() == "token_tree") else {
            return false;
        };
        let text = self.text(literal).unwrap_or("");
        let raw = literal.kind() == "raw_string_literal";
        // No byte or C string.
        if !is_string(literal) || !text.starts_with(if raw { 'r' } else { '"' }) {
            return false;
        }
        if !captures(text, raw, at - literal.start_byte(), name.len())
            || self.has_named_argument(literal, name)
        {
            return false;
        }
        let Some((invocation, args)) = self.macro_around(group, strict) else {
            return false;
        };
        if !strict {
            return true;
        }
        let log = self.is_log_macro(invocation);
        if !log && !self.is_value_macro(invocation) {
            return false;
        }
        // Around a nested macro, a closure may bind the name. The arguments next
        // to a format string can't bind anything for it.
        if group != args && binds_tokens(args, log) {
            return false;
        }
        self.macro_name(group, invocation, args)
            .is_some_and(|m| is_format_arg(literal, group, m) && !self.defines_macro(invocation, m))
    }

    /// Whether an argument after the format string `literal` is `name = ..`.
    fn has_named_argument(&self, literal: Node, name: &str) -> bool {
        let mut next = literal.next_sibling();
        while let Some(n) = next {
            if n.kind() == "identifier"
                && self.is(n, name)
                && beside(n, Node::prev_sibling).is_some_and(|t| t.kind() == ",")
                && beside(n, Node::next_sibling).is_some_and(|t| t.kind() == "=")
            {
                return true;
            }
            next = n.next_sibling();
        }
        false
    }

    /// Whether the nested token group is no attribute (`#[..]`) and no
    /// arguments of a macro that may bind names (`matches!(..)`).
    fn is_value_group(&self, group: Node) -> bool {
        let Some(before) = beside(group, Node::prev_sibling) else {
            return true;
        };
        match before.kind() {
            "#" => false,
            "!" => match beside(before, Node::prev_sibling) {
                Some(m) if m.kind() == "identifier" => {
                    self.text(m).is_some_and(|m| VALUE_MACROS.contains(&m))
                }
                // `!(a && b)`, or an inner attribute's `#!`.
                m => !m.is_some_and(|m| m.kind() == "#"),
            },
            _ => true,
        }
    }

    /// Whether the `macro_invocation` `n` is of one of [`VALUE_MACROS`].
    fn is_value_macro(&self, n: Node) -> bool {
        n.child_by_field_name("macro")
            .and_then(|m| self.text(m))
            .and_then(|m| m.rsplit("::").next())
            .is_some_and(|m| VALUE_MACROS.contains(&m.trim()))
    }

    /// Whether the `macro_invocation` `n` is of one of [`LOG_MACROS`] or
    /// [`LEVEL_MACROS`], and no `macro_rules!` in scope has that name.
    fn is_log_macro(&self, n: Node) -> bool {
        let Some(name) = n
            .child_by_field_name("macro")
            .and_then(|m| self.text(m))
            .and_then(|m| m.rsplit("::").next())
            .map(str::trim)
        else {
            return false;
        };
        let known = LOG_MACROS.contains(&name)
            || (LEVEL_MACROS.contains(&name) && self.text(n).is_some_and(|t| mentions(t, "Level")));
        known && !self.defines_macro(n, name)
    }

    /// Whether a scope around `n` has a `macro_rules!` called `name`.
    fn defines_macro(&self, n: Node, name: &str) -> bool {
        let mut scope = n.parent();
        while let Some(s) = scope {
            let mut c = s.walk();
            let found = s.named_children(&mut c).any(|m| {
                m.kind() == "macro_definition"
                    && m.child_by_field_name("name")
                        .is_some_and(|id| self.is(id, name))
            });
            if found {
                return true;
            }
            scope = s.parent();
        }
        false
    }

    /// Whether something in scope at the use `node` binds, or may bind, `name`.
    fn hidden(&self, node: Node, name: &str) -> bool {
        if PRELUDE.contains(&name) {
            return true;
        }
        let local = imports::RustName {
            src: self.src,
            name,
            pattern_macros: true,
        };
        local.bound(node, Space::Value, |scope, _| {
            // A const generic counts even for an item nested in its function,
            // which can't use it: when unsure, the name is bound.
            let generics = scope.child_by_field_name("type_parameters");
            (matches!(scope.kind(), "block" | "declaration_list" | "source_file")
                && self.items_bind(scope, name))
                || imports::generic_binds(generics, Space::Value, self.src, name)
        })
    }

    /// Whether an item, an import or a macro directly in `scope` (a block, the
    /// body of a `mod`, `impl` or `trait`, or the file) may bind `name`.
    fn items_bind(&self, scope: Node, name: &str) -> bool {
        // Associated items need a path (`Self::x`).
        let associated = scope
            .parent()
            .is_some_and(|p| matches!(p.kind(), "impl_item" | "trait_item"));
        if associated {
            return false;
        }
        let in_mod = scope.kind() == "declaration_list";
        let named = |n: Node| {
            n.child_by_field_name("name")
                .is_some_and(|id| self.is(id, name))
        };
        let mut c = scope.walk();
        let found = scope.named_children(&mut c).any(|n| match n.kind() {
            "function_item" | "const_item" | "static_item" | "struct_item" => named(n),
            "foreign_mod_item" => n.child_by_field_name("body").is_some_and(|body| {
                let mut c = body.walk();
                let found = body.named_children(&mut c).any(named);
                found
            }),
            "use_declaration" => {
                let mut names = Vec::new();
                imports::bindings(self.lang, n, self.src, &mut names);
                names.contains(&name) || imports::has_glob(n, self.src, in_mod)
            }
            // What it expands to may be an item.
            "macro_definition" => self.text(n).is_some_and(|t| mentions(t, name)),
            "macro_invocation" => self.macro_binds(n, name),
            "expression_statement" => n
                .named_child(0)
                .is_some_and(|m| m.kind() == "macro_invocation" && self.macro_binds(m, name)),
            _ => false,
        });
        found
    }

    /// Whether the statement or item macro `n` may bind `name`. One that only
    /// takes values or logs them binds nothing.
    fn macro_binds(&self, n: Node, name: &str) -> bool {
        let text = self.text(n).unwrap_or("");
        (mentions(text, name) || mentions(text, "include"))
            && !self.is_value_macro(n)
            && !self.is_log_macro(n)
    }
}

/// Whether a name in a pattern is a new local: one that starts uppercase is a
/// constant or a variant.
fn is_local(name: &str) -> bool {
    name != "_" && !name.starts_with(char::is_uppercase)
}

/// The label the loop or block `n` declares.
fn own_label(n: Node) -> Option<Node> {
    if !matches!(
        n.kind(),
        "loop_expression" | "while_expression" | "for_expression" | "block"
    ) {
        return None;
    }
    let mut c = n.walk();
    let label = n.named_children(&mut c).find(|l| l.kind() == "label");
    label
}

/// The next token on one side of `n`, comments skipped.
fn beside<'t>(n: Node<'t>, step: fn(&Node<'t>) -> Option<Node<'t>>) -> Option<Node<'t>> {
    let mut next = step(&n);
    while let Some(t) = next.filter(Node::is_extra) {
        next = step(&t);
    }
    next
}

/// Whether the token `n` starts the name of a logging field: `x = ..` or
/// `x.y.z = ..`.
fn names_field(n: Node) -> bool {
    let mut next = beside(n, Node::next_sibling);
    while let Some(dot) = next.filter(|t| t.kind() == ".") {
        next = beside(dot, Node::next_sibling).and_then(|t| beside(t, Node::next_sibling));
    }
    next.is_some_and(|t| t.kind() == "=")
}

fn is_string(n: Node) -> bool {
    matches!(n.kind(), "string_literal" | "raw_string_literal")
}

/// Whether the string `literal`, directly in the arguments `group` of the macro
/// `name`, is what that macro formats.
fn is_format_arg(literal: Node, group: Node, name: &str) -> bool {
    let message = MESSAGE_MACROS.contains(&name);
    // The fields before a message of `log` end in `;`.
    let whole = |n: Node| {
        let before = beside(n, Node::prev_sibling).map_or("", |t| t.kind());
        let after = beside(n, Node::next_sibling).map_or("", |t| t.kind());
        (matches!(before, "(" | "[" | "{" | ",") || (message && before == ";"))
            && matches!(after, ")" | "]" | "}" | ",")
    };
    if !whole(literal) {
        return false;
    }
    let mut c = group.walk();
    let mut before = group.children(&mut c).take_while(|n| *n != literal);
    if message {
        return !before.any(|n| is_string(n) && whole(n));
    }
    let Some((_, position)) = FORMAT_MACROS.iter().find(|(m, _)| *m == name) else {
        return false;
    };
    let mut commas = 0;
    for n in before {
        // The comma in `f::<A, B>()` separates no arguments.
        if *position == 2 && n.kind().starts_with('<') {
            return false;
        }
        commas += usize::from(n.kind() == ",");
    }
    commas == *position
}

/// Whether the `len` bytes at `at` in the source of a string `literal` name an
/// inline argument, if it is a format string: `{x}`, `{x:?}`, `{:x$}` or
/// `{:.x$}`. In `{:x}` and `{:x<5}`, `x` is a type or a fill character.
fn captures(literal: &str, raw: bool, at: usize, len: usize) -> bool {
    let bytes = literal.as_bytes();
    let end = at + len;
    // Most mentions end here, without a scan of the literal.
    let opened = at > 0 && bytes.get(at - 1) == Some(&b'{');
    if !opened && bytes.get(end) != Some(&b'$') {
        return false;
    }
    let mut open = None;
    let mut i = 0;
    while let Some(byte) = bytes.get(i) {
        match byte {
            b'\\' if !raw => match escape_len(literal, i) {
                Some(n) => {
                    i += n;
                    continue;
                }
                None => return false,
            },
            b'{' if open.is_some() => return false,
            b'{' if bytes.get(i + 1) == Some(&b'{') => i += 1,
            b'{' => open = Some(i + 1),
            b'}' => {
                if let Some(start) = open.take().filter(|_| i > at) {
                    let (Some(before), Some(after)) = (literal.get(start..at), literal.get(end..i))
                    else {
                        return false;
                    };
                    let after = after.trim_end();
                    return if before.is_empty() {
                        after.is_empty() || after.starts_with(':')
                    } else {
                        before.contains(':') && after.starts_with('$')
                    };
                }
            }
            _ => {}
        }
        i += 1;
        if open.is_none() && i > at {
            return false;
        }
    }
    false
}

/// The length of the escape at byte `at` of `literal`; `None` if it is cut off
/// or stands for a brace.
fn escape_len(literal: &str, at: usize) -> Option<usize> {
    let (digits, len) = match literal.as_bytes().get(at + 1)? {
        b'x' => (literal.get(at + 2..at + 4)?, 4),
        b'u' => {
            let digits = literal.get(at + 2..)?.strip_prefix('{')?;
            let digits = digits.get(..digits.find('}')?)?;
            (digits, digits.len() + 4)
        }
        _ => return Some(2),
    };
    let code = u32::from_str_radix(&digits.replace('_', ""), 16).ok()?;
    (code != u32::from(b'{') && code != u32::from(b'}')).then_some(len)
}

/// Whether the token tree `args` has a token that may start a binding. With
/// `fields`, the arguments are those of a logging macro, where `=` gives a
/// field its value.
fn binds_tokens(args: Node, fields: bool) -> bool {
    let mut stack = vec![args];
    while let Some(n) = stack.pop() {
        let kind = n.kind();
        if BINDING_TOKENS.contains(&kind) && !(fields && kind == "=") {
            return true;
        }
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_with_tree;

    /// How many uses of `now` nothing binds. When unsure whether something
    /// binds the name, it is bound here; `imports` takes the first four sources
    /// as free.
    #[test]
    fn uses_that_nothing_may_bind() {
        let lang = Language::from_name("rust").expect("the rust pack is registered");
        let cases: &[(&str, usize)] = &[
            ("fn f() { let p!(now) = g(); four(now) }", 0),
            ("fn f<const now: usize>() { fn i() { four(now) } }", 0),
            ("extern \"C\" { static now: u8; } fn f() { four(now) }", 0),
            ("use a::now; fn f() { four(now) }", 0),
            ("fn f() { four(now) }", 1),
            ("fn f() { let now = now; }", 1),
        ];
        for (src, want) in cases {
            let tree = parse_with_tree(lang, src).unwrap().tree;
            let root = tree.root_node();
            let version = Version { lang, src, root };
            let got = version.free_uses(root, "now", true).count();
            assert_eq!(got, *want, "{src}");
        }
    }

    /// Each `x` in the literals below that names an inline argument.
    #[test]
    fn captures_in_a_format_string() {
        let count = |literal: &str| {
            let raw = literal.starts_with('r');
            let found = literal.match_indices('x');
            found.filter(|(i, _)| captures(literal, raw, *i, 1)).count()
        };
        let cases: &[(&str, usize)] = &[
            (r#""{x}""#, 1),
            (r#""{x }""#, 1),
            (r#""{x:?} {x:>5}""#, 2),
            (r#""{:x$} {:.x$} {0:>x$.x$}""#, 4),
            (r#""{x:x$}""#, 2),
            (r#""{{{x}}}""#, 1),
            (r#""}} {x}""#, 1),
            (r#""\n\\\"\u{2713}\x1b[1m é{x}é""#, 1),
            (r#""{:\u{2713}<x$}""#, 1),
            (r##"r#"\{x}"#"##, 1),
            // Text, a type or a fill character.
            (r#""x x$ {{x}} {{:x$}}""#, 0),
            (r#""{:x} {0:x?} {:x<5} {:x>5}""#, 0),
            (r#""{x$} {x.y} {x y}""#, 0),
            // An escaped brace.
            (r#""\u{7b}{x}}""#, 0),
            (r#""\u{00_7B}{x}}""#, 0),
            (r#""\u{7D}{x}""#, 0),
            (r#""\x7b{x}}""#, 0),
            (r#""\x7D{x}""#, 0),
            // Cut off or malformed.
            ("", 0),
            ("x", 0),
            ("x$", 0),
            ("\"{\"", 0),
            ("\"{x\"", 0),
            ("{x", 0),
            ("\"\\u{\"{x}", 0),
            ("\"\\u{x$", 0),
            ("\"\\", 0),
            ("\"\\xé{x}", 0),
            ("\"\\é{x}", 1),
            ("\"}\"", 0),
            ("\"{é{x}é}\"", 0),
            ("\"é{é}é{x}é\"", 1),
        ];
        for (literal, want) in cases {
            assert_eq!(count(literal), *want, "{literal}");
            // Never a panic, wherever the name is said to be.
            for at in 0..literal.len() + 2 {
                for raw in [false, true] {
                    captures(literal, raw, at, 1);
                }
            }
        }
    }
}
