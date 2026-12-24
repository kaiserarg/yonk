//! Go locals left unused: base used a local at least twice, and each side
//! removed a different one of its last uses. The edits don't touch, so the
//! merge is clean, but Go rejects a local that is "declared and not used". It
//! is reported as a [`FindingKind::BrokenReference`] with no side, as neither
//! change is wrong alone.
//!
//! # What counts
//!
//! A local is what `:=`, `var` or the alias of a type switch declares inside a
//! function. Go's block scopes are followed, so a use counts for the innermost
//! declaration above it, from inside a closure too. Assigning to a local
//! (`v = 1`) is no use of it.
//!
//! A finding needs a local of the merged function that nothing uses, while
//! every local of that name in base and in both sides is used, and both sides
//! use the name less often than base. The sides must explain every lost use:
//! when a resolution by hand removed more, nothing is reported. Nothing is
//! reported either for:
//!
//! - `_`, constants, types, parameters and named results, which may be unused;
//! - a name with a use that is not certain to be one: `v++`, `v += 1`, a bare
//!   key of a composite literal (`T{v: 1}`), or a name parsed as a type;
//! - a file of which some version has a syntax error;
//! - a file the `go` command ignores ([`ignored`]), as nothing compiles it.
//!
//! # Cost
//!
//! The words of the functions both sides edited are counted first, without the
//! lines that are only a `//` comment, so that commenting a use out drops it. No
//! tree is read unless each side has fewer of some word than base. Then only those
//! functions are walked, first in the merged file, and in the other versions
//! only if a local is unused there.

use super::locals_go::edited_by_both;
use super::{FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::{Entity, Language};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Go's keywords, which are never locals. Sorted, for a binary search.
const KEYWORDS: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        if f.path.is_some_and(ignored) {
            continue;
        }
        // `None` means some version is unknown: report nothing.
        out.extend(unused_locals(f).unwrap_or_default());
    }
}

/// Whether the `go` command skips the file at `path`: its name or a directory's
/// starts with `_` or `.`, or a directory is called `testdata`.
fn ignored(path: &str) -> bool {
    let hidden = |part: &str| part.starts_with(['_', '.']) && !matches!(part, "." | "..");
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    hidden(file) || dirs.split('/').any(|dir| dir == "testdata" || hidden(dir))
}

/// A name, and the uses of all locals called so in each version.
type NameUses<'a> = (&'a str, [usize; 4]);

/// A function both sides edited, and the names that may be unused in it.
struct Suspect<'f> {
    versions: [&'f Entity; 4],
    names: HashSet<&'f str>,
}

fn unused_locals(f: &FileAnalysis) -> Option<Vec<Finding>> {
    if f.src[MERGED] == f.src[OURS]
        || f.src[MERGED] == f.src[THEIRS]
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return None;
    }
    let mut suspects = Vec::new();
    for entity in f.entities[MERGED].iter() {
        let Some(versions) = edited_by_both(f, entity) else {
            continue;
        };
        let text = |v: usize| f.src[v].get(versions[v].span.clone());
        let names = dropped_by_both(text(BASE)?, text(OURS)?, text(THEIRS)?, text(MERGED)?);
        if !names.is_empty() {
            suspects.push(Suspect { versions, names });
        }
    }
    if suspects.is_empty() {
        return None;
    }

    // The names of a local nothing uses in the merged function, in the order
    // declared, each with the uses of all locals of that name per version.
    let mut unused: Vec<(Suspect, Vec<NameUses>)> = Vec::new();
    {
        let tree = f.tree(MERGED)?;
        for suspect in suspects {
            let locals = locals_of(&tree, f.src[MERGED], &suspect, MERGED)?;
            let mut names: Vec<NameUses> = Vec::new();
            for b in locals.iter().filter(|b| b.reads == 0 && b.odd == 0) {
                if names.iter().all(|(name, _)| *name != b.name) {
                    let of_name = locals.iter().filter(|l| l.name == b.name);
                    let mut uses = [0; 4];
                    uses[MERGED] = of_name.map(|l| l.reads + l.odd).sum();
                    names.push((b.name, uses));
                }
            }
            if !names.is_empty() {
                unused.push((suspect, names));
            }
        }
    }

    for v in [BASE, OURS, THEIRS] {
        if unused.is_empty() {
            return None;
        }
        let tree = f.tree(v)?;
        for (suspect, names) in &mut unused {
            let locals = locals_of(&tree, f.src[v], suspect, v)?;
            names.retain_mut(|(name, uses)| {
                let mut declared = false;
                for b in locals.iter().filter(|b| b.name == *name) {
                    if b.reads == 0 {
                        return false; // Already unused.
                    }
                    declared = true;
                    uses[v] += b.reads + b.odd;
                }
                declared
            });
        }
        unused.retain(|(_, names)| !names.is_empty());
    }
    for (_, names) in &mut unused {
        // Uses left in the merge are of another local of the name. The sides
        // can't have removed more than base had beyond those.
        names.retain(|(_, n)| {
            n[OURS] < n[BASE] && n[THEIRS] < n[BASE] && n[OURS] + n[THEIRS] <= n[BASE] + n[MERGED]
        });
    }

    let mut out = Vec::new();
    for (suspect, names) in unused {
        let function = &suspect.versions[MERGED].name;
        out.extend(names.into_iter().map(|(name, _)| Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: None,
            message: format!(
                "each side removed a use of `{name}` in `{function}`; it is declared and not \
                 used, which Go rejects"
            ),
        }));
    }
    Some(out)
}

/// The words each side has fewer of than base, and that the merge still has.
/// Only text is read, so this can run before any tree is.
fn dropped_by_both<'a>(
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
    merged: &'a str,
) -> HashSet<&'a str> {
    let mut counts: HashMap<&str, [usize; 4]> = HashMap::new();
    for (v, text) in [(BASE, base), (OURS, ours), (THEIRS, theirs)] {
        for word in words(text) {
            counts.entry(word).or_default()[v] += 1;
        }
    }
    counts.retain(|_, n| n[OURS] < n[BASE] && n[THEIRS] < n[BASE]);
    if counts.is_empty() {
        return HashSet::new();
    }
    words(merged)
        .filter(|w| counts.contains_key(w) && KEYWORDS.binary_search(w).is_err())
        .collect()
}

/// The words of `text` that may be names, `_` left out, and those of lines that
/// are only a `//` comment.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.split(|c: char| !c.is_alphanumeric() && c != '_'))
        .filter(|w| !w.is_empty() && *w != "_" && !w.starts_with(|c: char| c.is_ascii_digit()))
}

/// The locals of `suspect` in version `v`, whose tree is `tree`.
fn locals_of<'a>(
    tree: &Tree,
    src: &'a str,
    suspect: &Suspect,
    v: usize,
) -> Option<Vec<Binding<'a>>> {
    let span = &suspect.versions[v].span;
    let root = tree.root_node();
    let mut cursor = tree.walk();
    let func = root.named_children(&mut cursor).find(|n| {
        matches!(n.kind(), "function_declaration" | "method_declaration")
            && span.contains(&n.start_byte())
    })?;
    let mut all = bindings(func, src, &suspect.names)?;
    all.retain(|b| b.var);
    Some(all)
}

/// One declaration of a name in a function.
#[derive(Debug)]
struct Binding<'a> {
    name: &'a str,
    /// Go wants it used: not a parameter, a result, a constant or a type.
    var: bool,
    reads: usize,
    /// Mentions that may or may not be uses.
    odd: usize,
}

#[derive(Debug, Clone, Copy)]
enum Declares {
    /// `:=`, which only assigns to a name its scope already has.
    Short,
    /// `var`, which can't declare a name twice in a scope.
    Var,
    /// Anything that may be unused, and only shadows.
    Other,
}

/// What is left to do, in source order except that a name is declared after
/// its value is read.
enum Step<'t> {
    Visit(Node<'t>),
    /// Every name below is a mention that may be a use.
    Odd(Node<'t>),
    Bind(Node<'t>, Declares),
    /// The innermost declaration of this name is in the current scope too.
    Rebind(Node<'t>),
    Open,
    Close,
}

/// The declarations of `names` in `func` with their uses; `None` if they can't
/// be known. Not recursive, so deeply nested code can't overflow the stack.
fn bindings<'a>(func: Node, src: &'a str, names: &HashSet<&str>) -> Option<Vec<Binding<'a>>> {
    let mut all: Vec<Binding> = Vec::new();
    // Indices into `all` of what is in scope, innermost last, and where each
    // open scope starts in it.
    let mut visible: Vec<usize> = Vec::new();
    let mut scopes: Vec<usize> = Vec::new();
    let mut cursor = func.walk();
    let mut kids: Vec<(Option<&'static str>, Node)> = Vec::new();
    let mut stack = vec![Step::Visit(func)];
    while let Some(step) = stack.pop() {
        let (node, odd) = match step {
            Step::Open => {
                scopes.push(visible.len());
                continue;
            }
            Step::Close => {
                visible.truncate(scopes.pop()?);
                continue;
            }
            Step::Bind(node, declares) => {
                let name = src.get(node.byte_range())?;
                if !names.contains(name) {
                    continue;
                }
                let scope = visible.get(*scopes.last()?..)?;
                let known = scope.iter().any(|&i| all[i].name == name);
                match declares {
                    Declares::Short if known => continue,
                    Declares::Var if known => return None,
                    _ => {}
                }
                visible.push(all.len());
                all.push(Binding {
                    name,
                    var: !matches!(declares, Declares::Other),
                    reads: 0,
                    odd: 0,
                });
                continue;
            }
            Step::Rebind(node) => {
                let name = src.get(node.byte_range())?;
                if let Some(&i) = visible.iter().rev().find(|&&i| all[i].name == name) {
                    visible.push(i);
                }
                continue;
            }
            Step::Visit(node) => (node, false),
            Step::Odd(node) => (node, true),
        };
        let kind = node.kind();
        if matches!(
            kind,
            "identifier" | "type_identifier" | "package_identifier"
        ) {
            let name = src.get(node.byte_range())?;
            if let Some(&i) = visible.iter().rev().find(|&&i| all[i].name == name) {
                if odd || kind != "identifier" {
                    all[i].odd += 1;
                } else {
                    all[i].reads += 1;
                }
            }
            continue;
        }

        kids.clear();
        let mut defines = false; // has a `:=`
        cursor.reset(node);
        if cursor.goto_first_child() {
            loop {
                let kid = cursor.node();
                if kid.is_named() {
                    kids.push((cursor.field_name(), kid));
                } else if kid.kind() == ":=" {
                    defines = true;
                }
                if !cursor.goto_next_sibling() {
                    break;
                }
            }
        }
        // Pushed in order, then reversed, as the last one pushed runs first.
        let start = stack.len();
        if odd || matches!(kind, "function_type" | "interface_type") {
            stack.extend(kids.iter().map(|&(_, k)| Step::Odd(k)));
            continue;
        }
        match kind {
            "function_declaration" | "method_declaration" | "func_literal" => {
                stack.push(Step::Open);
                for &(field, k) in &kids {
                    match field {
                        Some("name") => {}
                        // The body shares the scope of the parameters.
                        Some("body") => {
                            let mut inner = k.walk();
                            stack.extend(k.named_children(&mut inner).map(Step::Visit));
                        }
                        _ => stack.push(Step::Visit(k)),
                    }
                }
                stack.push(Step::Close);
            }
            "short_var_declaration" | "range_clause" | "receive_statement" => {
                let is_left = |field: Option<&str>| field == Some("left");
                let right = kids.iter().filter(|(field, _)| !is_left(*field));
                stack.extend(right.map(|&(_, k)| Step::Visit(k)));
                for &(_, list) in kids.iter().filter(|(field, _)| is_left(*field)) {
                    let mut inner = list.walk();
                    for k in list.named_children(&mut inner) {
                        stack.push(match (k.kind(), defines) {
                            ("identifier", true) => Step::Bind(k, Declares::Short),
                            ("identifier", false) => Step::Odd(k),
                            _ => Step::Visit(k),
                        });
                    }
                }
            }
            // Go declares the alias in the scope of each clause, so a `:=` of
            // its name directly in one assigns to it. It is one binding here,
            // as Go wants it used in any one clause, not in all.
            "type_switch_statement" => {
                stack.push(Step::Open);
                let mut names: Vec<Node> = Vec::new();
                for &(field, k) in &kids {
                    if field == Some("alias") {
                        let mut inner = k.walk();
                        names.extend(k.named_children(&mut inner));
                    } else if matches!(k.kind(), "type_case" | "default_case") {
                        stack.push(Step::Open);
                        stack.extend(names.iter().map(|&n| Step::Rebind(n)));
                        let mut inner = k.walk();
                        stack.extend(k.named_children(&mut inner).map(Step::Visit));
                        stack.push(Step::Close);
                    } else {
                        stack.push(Step::Visit(k));
                    }
                    if field == Some("value") {
                        // Not the scope of the initializer, which may declare
                        // the same name.
                        stack.push(Step::Open);
                        stack.extend(names.iter().map(|&n| Step::Bind(n, Declares::Short)));
                    }
                }
                stack.push(Step::Close);
                stack.push(Step::Close);
            }
            "var_spec"
            | "const_spec"
            | "parameter_declaration"
            | "variadic_parameter_declaration"
            | "type_parameter_declaration" => {
                let declares = match kind {
                    "var_spec" => Declares::Var,
                    _ => Declares::Other,
                };
                let is_name = |field: Option<&str>| field == Some("name");
                let rest = kids.iter().filter(|(field, _)| !is_name(*field));
                stack.extend(rest.map(|&(_, k)| Step::Visit(k)));
                let names = kids.iter().filter(|(field, _)| is_name(*field));
                stack.extend(names.map(|&(_, k)| Step::Bind(k, declares)));
            }
            // A type is in scope in its own definition.
            "type_spec" | "type_alias" => stack.extend(kids.iter().map(|&(field, k)| {
                if field == Some("name") {
                    Step::Bind(k, Declares::Other)
                } else {
                    Step::Odd(k)
                }
            })),
            "assignment_statement" => {
                let plain = node.child_by_field_name("operator")?.kind() == "=";
                for &(field, k) in &kids {
                    if field != Some("left") {
                        stack.push(Step::Visit(k));
                        continue;
                    }
                    if !plain {
                        stack.push(Step::Odd(k));
                        continue;
                    }
                    let mut inner = k.walk();
                    for target in k.named_children(&mut inner) {
                        match target.kind() {
                            // Only assigned to: no use.
                            "identifier" => {}
                            "parenthesized_expression" => stack.push(Step::Odd(target)),
                            _ => stack.push(Step::Visit(target)),
                        }
                    }
                }
            }
            "inc_statement" | "dec_statement" => {
                stack.extend(kids.iter().map(|&(_, k)| Step::Odd(k)));
            }
            // A bare key may name a field.
            "keyed_element" => stack.extend(kids.iter().map(|&(field, k)| {
                let bare = k.named_child(0).is_some_and(|n| n.kind() == "identifier");
                if field == Some("key") && bare {
                    Step::Odd(k)
                } else {
                    Step::Visit(k)
                }
            })),
            _ => {
                let scope = opens_scope(kind);
                if scope {
                    stack.push(Step::Open);
                }
                stack.extend(kids.iter().map(|&(_, k)| Step::Visit(k)));
                if scope {
                    stack.push(Step::Close);
                }
            }
        }
        stack[start..].reverse();
    }
    Some(all)
}

/// Whether a node of this kind is a scope and needs nothing else.
fn opens_scope(kind: &str) -> bool {
    matches!(
        kind,
        "block"
            | "if_statement"
            | "for_statement"
            | "expression_switch_statement"
            | "expression_case"
            | "default_case"
            | "communication_case"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_are_sorted() {
        assert!(KEYWORDS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn paths_the_go_command_skips_are_ignored() {
        for path in ["a/testdata/a.go", "_old/a.go", "a/.x/a.go", "a/_a.go"] {
            assert!(ignored(path), "{path}");
        }
        for path in ["a.go", "a/a_test.go", "../a/a.go", "a/testdata.go"] {
            assert!(!ignored(path), "{path}");
        }
    }

    /// The gate in front of every tree: empty unless both sides dropped a use.
    #[test]
    fn only_names_both_sides_use_less_pass_the_gate() {
        let base = "v := 1; a(v); b(v); return 10";
        for (name, ours, theirs, merged, want) in [
            (
                "both drop a use",
                "v := 1; a(2); b(v); return 10",
                "v := 1; a(v); b(3); return 10",
                "v := 1; a(2); b(3); return 10",
                &["v"][..],
            ),
            (
                "one side comments its use out",
                "v := 1;\n\t// a(v);\nb(v); return 10",
                "v := 1; a(v); b(3); return 10",
                "v := 1;\n\t// a(v);\nb(3); return 10",
                &["v"],
            ),
            (
                "one side drops both uses",
                "v := 1; a(2); b(2); return 10",
                "v := 1; a(v); b(v); return 11",
                "v := 1; a(2); b(2); return 11",
                &[],
            ),
            (
                "neither side drops a use",
                "v := 1; c(); a(v); b(v); return 10",
                "v := 1; a(v); b(v); return 11",
                "v := 1; c(); a(v); b(v); return 11",
                &[],
            ),
            (
                "the merge has none left",
                "a(v); b(v); return 10",
                "v := 1; a(v); b(1); return 10",
                "",
                &[],
            ),
            (
                "only a keyword and a number",
                "v := 1; a(v); b(v)",
                "v := 1; a(v); b(v);",
                "return 10",
                &[],
            ),
        ] {
            let got = dropped_by_both(base, ours, theirs, merged);
            assert_eq!(got, want.iter().copied().collect(), "{name}");
        }
        assert!(dropped_by_both("_ = _", "_", "_", "_").is_empty());
    }
}
