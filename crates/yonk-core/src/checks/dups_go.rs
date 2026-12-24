//! A Go map key, struct field or import name that the merged file has twice
//! in one place while base and both sides have it once: each side added it,
//! or one moved it, on different lines. The texts merge clean and the result
//! doesn't compile (bead yonk-1wc7u).
//!
//! Only the merged text says where the duplicate is; literals and structs
//! are never matched between versions. A name that base or a side already
//! repeats anywhere in the file is left alone.
//!
//! The same goes for a `:=` whose every name is already declared in its
//! scope: each side added `err := ...` to one block (bead yonk-z9wn5.14).
//! Only declarations in the same statement list and the function's own
//! parameters count, so a name declared elsewhere (an `if` header, an outer
//! block) is never a reason to report.

use super::fields::go_struct_members;
use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// What is repeated.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    /// A constant key, in one composite literal.
    MapKey,
    /// A named or embedded field, in one struct type.
    Field,
    /// An explicit import alias, in one file.
    Import,
    /// The first name of a `:=` that declares nothing new, in one scope. Its
    /// number is the 1-based line of the `:=`, not a count.
    ShortVar,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let repeats = |v: usize| f.tree(v).map(|t| repeated(&t, f.src[v]));
        let Some(mut found) = repeats(MERGED) else {
            continue;
        };
        // A recovered syntax error can move the end of a block.
        if !(0..4).all(|v| f.tree_ok(v)) {
            found.retain(|&(what, _), _| what != What::ShortVar);
        }
        for v in [BASE, OURS, THEIRS] {
            if found.is_empty() {
                break;
            }
            match repeats(v) {
                Some(before) => found.retain(|k, _| !before.contains_key(k)),
                None => found.clear(),
            }
        }
        for ((what, name), n) in found {
            let times = |label: &str, place: &str| {
                format!(
                    "the merged file has the {label} `{name}` {n} times in one {place}, which doesn't compile"
                )
            };
            let message = match what {
                What::MapKey => times("map key", "literal"),
                What::Field => times("field", "struct"),
                What::Import => times("import name", "file"),
                What::ShortVar => format!(
                    "line {n} of the merged file declares `{name}` with `:=`, but nothing on its left is new in that scope, which doesn't compile"
                ),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: name.to_string(),
                side: None,
                message,
            });
        }
    }
}

/// The names `tree` has more than once in one container (a literal, a
/// struct, the file's imports), with their highest count, and the names a `:=`
/// declares again, with the line of the first such `:=`.
fn repeated<'a>(tree: &Tree, src: &'a str) -> BTreeMap<(What, &'a str), usize> {
    let mut out = BTreeMap::new();
    let mut imports = HashMap::new();
    walk(tree, |node| match node.kind() {
        "literal_value" if !is_list(node) => {
            let mut keys = HashMap::new();
            let mut c = node.walk();
            for key in node
                .named_children(&mut c)
                .filter_map(|e| constant_key(e, src))
            {
                *keys.entry(key).or_insert(0) += 1;
            }
            keep_repeated(What::MapKey, keys, &mut out);
        }
        "field_declaration_list" => {
            let mut fields = HashMap::new();
            for name in go_struct_members(node, src)
                .into_iter()
                .filter_map(|m| m.name)
                .filter(|&n| n != "_")
            {
                *fields.entry(name).or_insert(0) += 1;
            }
            keep_repeated(What::Field, fields, &mut out);
        }
        "import_spec" => {
            // `_` and `.` are nodes of other kinds.
            if let Some(name) = node
                .child_by_field_name("name")
                .filter(|n| n.kind() == "package_identifier")
                .and_then(|n| src.get(n.byte_range()))
            {
                *imports.entry(name).or_insert(0) += 1;
            }
        }
        // One list is one scope: a block or the body of a case.
        "statement_list" => short_vars(node, HashSet::new(), src, &mut out),
        "function_declaration" | "method_declaration" | "func_literal" => {
            // Go declares the parameters in the scope of the body.
            let known = parameters(node, src);
            if known.is_empty() {
                return;
            }
            if let Some(body) = node.child_by_field_name("body") {
                let mut c = body.walk();
                for list in body
                    .named_children(&mut c)
                    .filter(|n| n.kind() == "statement_list")
                {
                    short_vars(list, known.clone(), src, &mut out);
                }
            }
        }
        _ => {}
    });
    keep_repeated(What::Import, imports, &mut out);
    out
}

fn keep_repeated<'a>(
    what: What,
    counts: HashMap<&'a str, usize>,
    out: &mut BTreeMap<(What, &'a str), usize>,
) {
    for (name, n) in counts.into_iter().filter(|&(_, n)| n > 1) {
        let most = out.entry((what, name)).or_insert(n);
        *most = n.max(*most);
    }
}

/// Add each `:=` directly in `list` that declares no new name to `out`, by its
/// first name. `known` has the names the scope starts with.
fn short_vars<'a>(
    list: Node,
    mut known: HashSet<&'a str>,
    src: &'a str,
    out: &mut BTreeMap<(What, &'a str), usize>,
) {
    let mut c = list.walk();
    for statement in list.named_children(&mut c) {
        let Some(statement) = unlabeled(statement) else {
            continue;
        };
        match statement.kind() {
            "var_declaration" | "const_declaration" => {
                let mut c = statement.walk();
                for spec in statement.named_children(&mut c) {
                    if spec.kind() == "var_spec_list" {
                        let mut c = spec.walk();
                        for spec in spec.named_children(&mut c) {
                            add_names(spec, src, &mut known);
                        }
                    } else {
                        add_names(spec, src, &mut known);
                    }
                }
            }
            "short_var_declaration" => {
                let Some(names) = short_var_names(statement, src) else {
                    continue;
                };
                if let Some(&first) = names.first() {
                    if names.iter().all(|n| known.contains(n)) {
                        let line = statement.start_position().row + 1;
                        let least = out.entry((What::ShortVar, first)).or_insert(line);
                        *least = line.min(*least);
                    }
                }
                known.extend(names);
            }
            _ => {}
        }
    }
}

/// The statement behind any labels, which open no scope. `None` for a label
/// at the end of a block.
fn unlabeled(mut statement: Node) -> Option<Node> {
    while statement.kind() == "labeled_statement" {
        let mut c = statement.walk();
        let inner = statement
            .named_children(&mut c)
            .filter(|n| !matches!(n.kind(), "label_name" | "comment"))
            .last()?;
        statement = inner;
    }
    Some(statement)
}

/// The names on the left of a `:=` without `_`. `None` if something there is
/// not a plain name.
fn short_var_names<'a>(statement: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let left = statement.child_by_field_name("left")?;
    let mut names = Vec::new();
    let mut c = left.walk();
    for n in left.named_children(&mut c).filter(|n| !n.is_extra()) {
        if n.kind() != "identifier" {
            return None;
        }
        match src.get(n.byte_range())? {
            "_" => {}
            name => names.push(name),
        }
    }
    Some(names)
}

/// The names of the receiver, parameters and results of `function`.
fn parameters<'a>(function: Node, src: &'a str) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    for list in ["receiver", "parameters", "result"]
        .into_iter()
        .filter_map(|field| function.child_by_field_name(field))
        .filter(|n| n.kind() == "parameter_list")
    {
        let mut c = list.walk();
        for declaration in list.named_children(&mut c) {
            add_names(declaration, src, &mut names);
        }
    }
    names
}

/// Add the names a variable, constant or parameter `declaration` declares,
/// without `_`.
fn add_names<'a>(declaration: Node, src: &'a str, names: &mut HashSet<&'a str>) {
    if !matches!(
        declaration.kind(),
        "var_spec" | "const_spec" | "parameter_declaration" | "variadic_parameter_declaration"
    ) {
        return;
    }
    let mut c = declaration.walk();
    // The commas between the names can carry the field too.
    names.extend(
        declaration
            .children_by_field_name("name", &mut c)
            .filter(|n| n.kind() == "identifier")
            .filter_map(|n| src.get(n.byte_range()))
            .filter(|&n| n != "_"),
    );
}

/// `literal` is the body of a slice or array literal: its keys are indexes.
fn is_list(literal: Node) -> bool {
    literal
        .parent()
        .filter(|p| p.kind() == "composite_literal")
        .and_then(|p| p.child_by_field_name("type"))
        .is_some_and(|t| {
            matches!(
                t.kind(),
                "slice_type" | "array_type" | "implicit_length_array_type"
            )
        })
}

/// The text of the key of `element` when it is a literal. A name may be a
/// struct's field or a variable, so it doesn't count.
fn constant_key<'a>(element: Node, src: &'a str) -> Option<&'a str> {
    if element.kind() != "keyed_element" {
        return None;
    }
    let key = element.child_by_field_name("key")?;
    let mut c = key.walk();
    let value = key.named_children(&mut c).find(|n| n.kind() != "comment")?;
    matches!(
        value.kind(),
        "interpreted_string_literal"
            | "raw_string_literal"
            | "int_literal"
            | "float_literal"
            | "rune_literal"
    )
    .then(|| src.get(value.byte_range()))
    .flatten()
}
