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
//! logging field (`x` in `info!(x = 1)`) is a use in no version.
//!
//! # Known gaps
//!
//! Not reported: a use inside a format string (`"{x}"`), in `log`'s `x:?`
//! shorthand or in the arguments of any other macro; a use next to a statement
//! macro outside those lists which mentions the name; a function that a side
//! renamed or moved to another `impl`, or that is defined twice (`#[cfg]`
//! twins); a function inside a function, unless both sides changed the outer
//! one.
//!
//! # Cost
//!
//! One walk of the item level of each version, then one of each function both
//! sides changed. Uses are only looked for when a side dropped a binding, and
//! in the merged function first.

use super::{imports, mentions, FileAnalysis, Finding, FindingKind, MergeSide};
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
        any_binder(pattern, |n| {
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
                root.descendant_for_byte_range(at, at + name.len())
            })
            .filter(move |n| match n.kind() {
                "label" => self.is(*n, name) && self.unbound_label(*n, name),
                "identifier" => {
                    self.is(*n, name) && self.is_use(*n, strict) && !self.hidden(*n, name)
                }
                _ => false,
            })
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
    /// a logging field is no use, `strict` or not: counted in an old version, it
    /// would hide a finding.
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
        // Up to the macro, through the groups around the token.
        let mut group = tree;
        while let Some(up) = group.parent() {
            if up.kind() != "token_tree" {
                if up.kind() != "macro_invocation" {
                    return false;
                }
                let log = self.is_log_macro(up);
                if log && names_field(n) {
                    return false;
                }
                return !strict || ((log || self.is_value_macro(up)) && !binds_tokens(group, log));
            }
            if strict && !self.is_value_group(group) {
                return false;
            }
            group = up;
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
        let at = node.start_byte();
        let mut child = node;
        // An item inside a function does not see the function's locals.
        let mut inside = true;
        while let Some(scope) = child.parent() {
            let field = |f| scope.child_by_field_name(f);
            let from = |f| field(f) == Some(child);
            let binds = |p: Option<Node>| p.is_some_and(|p| self.pattern_binds(p, name));
            let lets = |c: Option<Node>| c.is_some_and(|c| self.condition_binds(c, at, name));
            let local = match scope.kind() {
                "function_item" | "closure_expression" => {
                    from("body") && binds(field("parameters"))
                }
                "for_expression" => from("body") && binds(field("pattern")),
                "if_expression" => from("consequence") && lets(field("condition")),
                "while_expression" => from("body") && lets(field("condition")),
                "let_chain" => lets(Some(scope)),
                "match_pattern" => from("condition") && binds(Some(scope)),
                "match_arm" => {
                    let pattern = field("pattern");
                    let guard = pattern.and_then(|p| p.child_by_field_name("condition"));
                    from("value") && (binds(pattern) || lets(guard))
                }
                "block" => {
                    inside &= !is_item(child);
                    self.block_lets(scope, at, name)
                }
                _ => false,
            };
            let items = matches!(scope.kind(), "block" | "declaration_list" | "source_file")
                && self.items_bind(scope, name);
            if (inside && local) || items || self.const_generic(field("type_parameters"), name) {
                return true;
            }
            child = scope;
        }
        false
    }

    fn pattern_binds(&self, pattern: Node, name: &str) -> bool {
        any_binder(pattern, |n| match n.kind() {
            "macro_invocation" => self.text(n).is_some_and(|t| mentions(t, name)),
            _ => self.is(n, name),
        })
    }

    /// Whether a `let` of `condition` that ends before byte `at` binds `name`.
    fn condition_binds(&self, condition: Node, at: usize, name: &str) -> bool {
        let binds = |n: Node| {
            n.kind() == "let_condition"
                && n.end_byte() <= at
                && n.child_by_field_name("pattern")
                    .is_some_and(|p| self.pattern_binds(p, name))
        };
        let mut c = condition.walk();
        let chained =
            condition.kind() == "let_chain" && condition.named_children(&mut c).any(binds);
        chained || binds(condition)
    }

    /// Whether a `let` of `block` that ends before byte `at` binds `name`.
    fn block_lets(&self, block: Node, at: usize, name: &str) -> bool {
        let mut c = block.walk();
        let found = block
            .named_children(&mut c)
            .take_while(|n| n.end_byte() <= at)
            .any(|n| {
                n.kind() == "let_declaration"
                    && n.child_by_field_name("pattern")
                        .is_some_and(|p| self.pattern_binds(p, name))
            });
        found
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
                names.contains(&name) || self.has_glob(n, in_mod)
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

    /// Whether the import `decl` has a glob, which may bind any name. Directly
    /// in an inline `mod`, `use super::*` only passes on what the scopes around
    /// it bind, so it doesn't count there.
    fn has_glob(&self, decl: Node, in_mod: bool) -> bool {
        let mut stack = vec![decl];
        while let Some(n) = stack.pop() {
            if n.kind() == "use_wildcard" {
                let of_super = n.named_child(0).is_some_and(|p| self.is(p, "super"));
                if !(in_mod && of_super && n.parent() == Some(decl)) {
                    return true;
                }
            }
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
        false
    }

    fn const_generic(&self, list: Option<Node>, name: &str) -> bool {
        let Some(list) = list else {
            return false;
        };
        let mut c = list.walk();
        let found = list.named_children(&mut c).any(|p| {
            p.kind() == "const_parameter"
                && p.child_by_field_name("name")
                    .is_some_and(|id| self.is(id, name))
        });
        found
    }
}

/// Whether `visit` accepts an identifier that `pattern` (or a parameter list)
/// may bind, or a macro in it, which may bind anything it mentions.
fn any_binder(pattern: Node, mut visit: impl FnMut(Node) -> bool) -> bool {
    let mut stack = vec![pattern];
    while let Some(n) = stack.pop() {
        let skip = match n.kind() {
            "identifier" | "shorthand_field_identifier" | "macro_invocation" => {
                if visit(n) {
                    return true;
                }
                continue;
            }
            "tuple_struct_pattern" | "struct_pattern" | "parameter" | "variadic_parameter" => {
                n.child_by_field_name("type")
            }
            "match_pattern" => n.child_by_field_name("condition"),
            "tuple_pattern" | "slice_pattern" | "ref_pattern" | "mut_pattern"
            | "captured_pattern" | "reference_pattern" | "or_pattern" | "field_pattern"
            | "parameters" | "closure_parameters" => None,
            _ => continue,
        };
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c).filter(|n| Some(*n) != skip));
    }
    false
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

/// Whether `n`, a statement of a block, is an item with a scope of its own.
fn is_item(n: Node) -> bool {
    n.kind().ends_with("_item") && !n.kind().contains("attribute")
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
