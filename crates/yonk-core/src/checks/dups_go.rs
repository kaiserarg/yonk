//! A Go map key, struct field or import name that the merged file has twice
//! in one place while base and both sides have it once: each side added it,
//! or one moved it, on different lines. The texts merge clean and the result
//! doesn't compile (bead yonk-1wc7u).
//!
//! Only the merged text says where the duplicate is; literals and structs
//! are never matched between versions. A name that base or a side already
//! repeats anywhere in the file is left alone.
//!
//! The same goes for a name declared again in its scope: a `:=` whose every
//! name is already declared there, as when each side added `err := ...` to one
//! block (bead yonk-z9wn5.14), or a `var`, `const` or `type`, grouped or not,
//! of a name that any of the four or a parameter already declares (bead
//! yonk-1lp83.170). Only declarations in the same statement list and the
//! function's own parameters count, so a name declared elsewhere (an `if`
//! header, an outer block) is never a reason to report.
//!
//! Still missed: a type parameter declared again in the body, the alias of a
//! type switch or the variable of a `case v := <-ch` declared again in the
//! case's body, `x, h := ...` where `h` is a constant or a type, and any
//! declaration in a file with a syntax error in one of its versions.

use super::fields::go_struct_members;
use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, HashMap};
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
}

/// A declaration of a name its scope already has. Lines are 1-based.
struct Redeclared {
    line: usize,
    /// The line of the first declaration in that scope.
    earlier: usize,
    /// `:=`, `var`, `const` or `type`.
    word: &'static str,
}

/// What one version of a file repeats.
#[derive(Default)]
struct Repeated<'a> {
    /// The names one container (a literal, a struct, the file's imports) has
    /// more than once, with their highest count.
    counted: BTreeMap<(What, &'a str), usize>,
    /// The names declared again in one scope, with the first place. A `:=`
    /// goes by its first name.
    locals: BTreeMap<&'a str, Redeclared>,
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
            found.locals.clear();
        }
        for v in [BASE, OURS, THEIRS] {
            if found.counted.is_empty() && found.locals.is_empty() {
                break;
            }
            match repeats(v) {
                Some(before) => {
                    found.counted.retain(|k, _| !before.counted.contains_key(k));
                    found.locals.retain(|k, _| !before.locals.contains_key(k));
                }
                None => found = Repeated::default(),
            }
        }
        let counted = found.counted.into_iter().map(|((what, name), n)| {
            let (label, place) = match what {
                What::MapKey => ("map key", "literal"),
                What::Field => ("field", "struct"),
                What::Import => ("import name", "file"),
            };
            let message = format!(
                "the merged file has the {label} `{name}` {n} times in one {place}, which doesn't compile"
            );
            (name, message)
        });
        let locals = found.locals.into_iter().map(|(name, again)| {
            let Redeclared {
                line,
                earlier,
                word,
            } = again;
            let message = if word == ":=" {
                format!(
                    "line {line} of the merged file declares `{name}` with `:=`, but nothing on its left is new in that scope, which doesn't compile"
                )
            } else {
                format!(
                    "line {line} of the merged file declares `{name}` with `{word}`, but line {earlier} already declares it in that scope, which doesn't compile"
                )
            };
            (name, message)
        });
        for (name, message) in counted.chain(locals) {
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

/// What `tree` repeats, in one walk.
fn repeated<'a>(tree: &Tree, src: &'a str) -> Repeated<'a> {
    let mut out = Repeated::default();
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
            keep_repeated(What::MapKey, keys, &mut out.counted);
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
            keep_repeated(What::Field, fields, &mut out.counted);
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
        "statement_list" => redeclared(node, HashMap::new(), src, &mut out.locals),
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
                    redeclared(list, known.clone(), src, &mut out.locals);
                }
            }
        }
        _ => {}
    });
    keep_repeated(What::Import, imports, &mut out.counted);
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

/// Add each declaration directly in `list` of a name the scope already has to
/// `out`. A `:=` counts when it declares no new name, by its first one.
/// `known` has the names the scope starts with and their lines.
fn redeclared<'a>(
    list: Node,
    mut known: HashMap<&'a str, usize>,
    src: &'a str,
    out: &mut BTreeMap<&'a str, Redeclared>,
) {
    let mut c = list.walk();
    for statement in list.named_children(&mut c) {
        let Some(statement) = unlabeled(statement) else {
            continue;
        };
        let word = match statement.kind() {
            "var_declaration" => "var",
            "const_declaration" => "const",
            "type_declaration" => "type",
            "short_var_declaration" => {
                let Some(names) = short_var_names(statement, src) else {
                    continue;
                };
                let line = statement.start_position().row + 1;
                if let Some(&first) = names.first() {
                    if names.iter().all(|n| known.contains_key(n)) {
                        if let Some(&earlier) = known.get(first) {
                            keep_first(first, line, earlier, ":=", out);
                        }
                    }
                }
                for name in names {
                    known.entry(name).or_insert(line);
                }
                continue;
            }
            _ => continue,
        };
        let mut declare = |spec: Node| {
            for (name, line) in declared_names(spec, src) {
                match known.get(name) {
                    Some(&earlier) => keep_first(name, line, earlier, word, out),
                    None => {
                        known.insert(name, line);
                    }
                }
            }
        };
        let mut c = statement.walk();
        for spec in statement.named_children(&mut c) {
            // Only a group of `var` has a node of its own.
            if spec.kind() == "var_spec_list" {
                let mut c = spec.walk();
                spec.named_children(&mut c).for_each(&mut declare);
            } else {
                declare(spec);
            }
        }
    }
}

/// Keep the first place in the file that declares `name` again: a function's
/// body is looked at both with and without its parameters.
fn keep_first<'a>(
    name: &'a str,
    line: usize,
    earlier: usize,
    word: &'static str,
    out: &mut BTreeMap<&'a str, Redeclared>,
) {
    if !out.get(name).is_some_and(|old| old.line <= line) {
        out.insert(
            name,
            Redeclared {
                line,
                earlier,
                word,
            },
        );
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

/// The names of the receiver, parameters and results of `function`, with their
/// lines.
fn parameters<'a>(function: Node, src: &'a str) -> HashMap<&'a str, usize> {
    let mut names = HashMap::new();
    for list in ["receiver", "parameters", "result"]
        .into_iter()
        .filter_map(|field| function.child_by_field_name(field))
        .filter(|n| n.kind() == "parameter_list")
    {
        let mut c = list.walk();
        for declaration in list.named_children(&mut c) {
            for (name, line) in declared_names(declaration, src) {
                names.entry(name).or_insert(line);
            }
        }
    }
    names
}

/// The names a variable, constant, type or parameter `declaration` declares,
/// without `_`, each with its 1-based line.
fn declared_names<'a>(declaration: Node, src: &'a str) -> Vec<(&'a str, usize)> {
    if !matches!(
        declaration.kind(),
        "var_spec"
            | "const_spec"
            | "type_spec"
            | "type_alias"
            | "parameter_declaration"
            | "variadic_parameter_declaration"
    ) {
        return Vec::new();
    }
    let mut c = declaration.walk();
    // The commas between the names can carry the field too.
    declaration
        .children_by_field_name("name", &mut c)
        .filter(|n| matches!(n.kind(), "identifier" | "type_identifier"))
        .filter_map(|n| Some((src.get(n.byte_range())?, n.start_position().row + 1)))
        .filter(|&(name, _)| name != "_")
        .collect()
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
