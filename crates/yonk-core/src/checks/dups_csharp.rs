//! A local variable or parameter of a C# method that the merged file declares
//! while another of the same name is in scope, though base and both sides do
//! that nowhere: each side added one, on different lines. The texts merge
//! clean and the result doesn't compile (CS0128, CS0136). `dups_java` is the
//! same check for Java.
//!
//! The scope of a C# local is its whole block, also the part before the
//! declaration, so a block inside it can't declare the name on either side of
//! it. Parameters, the variables of `for`, `foreach`, `using`, `fixed` and
//! `catch`, and those of patterns, `out` arguments and deconstructions count
//! too. One of an `if` condition or an expression statement belongs to the
//! block around the statement. The sections of a `switch` share one block, but
//! a variable of `case T n` is its section's own.
//!
//! Left alone: sibling blocks; a lambda, an anonymous method or a local
//! function, which may reuse a name of the code around it (since C# 8); the
//! members of a type and its primary constructor's parameters; code under
//! different `#if` conditions; and a name that base or a side already declares
//! twice in one scope.
//!
//! Still missed: the names of local functions and of query expressions
//! (`from n in ..`); a local named `value` in a `set`; a lambda that shadows a
//! local before C# 8; a declaration after `#elif` or `#else`, which the grammar
//! doesn't read; any file with a syntax error in one of its versions; and
//! further clashes of a name already reported in that file.

use super::{FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::merge::doubled_members_csharp::{plain, together};
use crate::parse::named_children;
use std::collections::{BTreeMap, HashMap};
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang.name() == "csharp") {
        let [base, ours, theirs, merged] = [BASE, OURS, THEIRS, MERGED].map(|v| f.src[v]);
        // The merge took one side whole: it added nothing of its own.
        if merged == ours || merged == theirs || ours == base || theirs == base {
            continue;
        }
        // A recovered syntax error can move the end of a block.
        if !(0..4).all(|v| f.tree_ok(v)) {
            continue;
        }
        let clashing = |v: usize| f.tree(v).map(|t| clashes(&t, f.src[v]));
        let Some(mut found) = clashing(MERGED) else {
            continue;
        };
        for v in [BASE, OURS, THEIRS] {
            if found.is_empty() {
                break;
            }
            match clashing(v) {
                Some(before) => found.retain(|name, _| !before.contains_key(name)),
                None => found.clear(),
            }
        }
        for (name, [first, second]) in found {
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: name.to_string(),
                side: None,
                message: format!(
                    "lines {first} and {second} of the merged file both declare `{name}`, and one is in the scope of the other: together the two sides' changes declare it twice, which doesn't compile"
                ),
            });
        }
    }
}

/// A part of the file that names are declared in.
struct Scope {
    /// The scope around it, unless its names may be reused here.
    parent: Option<usize>,
    /// The scope that gets the names declared directly in this one.
    declares: usize,
}

/// A name that is declared.
struct Declared<'a> {
    name: &'a str,
    at: usize,
    line: usize,
    /// The scope it is written in.
    scope: usize,
}

/// The names that `tree` declares while they are in scope, each with the lines
/// (1-based) of its first two such declarations.
fn clashes<'a>(tree: &Tree, src: &'a str) -> BTreeMap<&'a str, [usize; 2]> {
    let (scopes, declared) = declarations(tree, src);
    // Of each scope and name, the declarations.
    let mut of: HashMap<(usize, &str), Vec<&Declared>> = HashMap::new();
    for d in &declared {
        if let Some(scope) = scopes.get(d.scope) {
            of.entry((scope.declares, d.name)).or_default().push(d);
        }
    }
    let mut found: BTreeMap<&str, [usize; 2]> = BTreeMap::new();
    for d in &declared {
        let mut around = Some(d.scope);
        while let Some(scope) = around.and_then(|i| scopes.get(i)) {
            let here = around.and_then(|i| of.get(&(i, d.name)));
            for other in here.into_iter().flatten().filter(|o| o.at != d.at) {
                // Only one of them may be compiled: `#if`.
                let places = vec![(d.name, d.at), (d.name, other.at)];
                if together(tree.root_node(), src, places).len() < 2 {
                    continue;
                }
                let lines = [d.line.min(other.line), d.line.max(other.line)];
                let first = found.entry(d.name).or_insert(lines);
                *first = lines.min(*first);
            }
            around = scope.parent;
        }
    }
    found
}

/// The scopes of the code in `tree`, and what it declares.
fn declarations<'a>(tree: &Tree, src: &'a str) -> (Vec<Scope>, Vec<Declared<'a>>) {
    // The top level: statements outside any type.
    let mut scopes = vec![Scope {
        parent: None,
        declares: 0,
    }];
    let mut declared = Vec::new();
    // The nodes to visit, each with the scope around it. Not a recursion: code
    // can nest deeper than the stack.
    let mut work = vec![(tree.root_node(), 0)];
    while let Some((node, around)) = work.pop() {
        let mut scope = around;
        let mut open = |parent, declares: Option<usize>| {
            let new = scopes.len();
            scopes.push(Scope {
                parent,
                declares: declares.unwrap_or(new),
            });
            new
        };
        if starts_anew(node) {
            scope = open(None, None);
        } else if is_scope(node) {
            scope = open(Some(around), None);
        }
        let children = named_children(node);
        if node.kind() == "switch_section" {
            // Its statements see the variables of its `case`, but declare in
            // the block of the whole `switch`.
            let statements = open(Some(scope), Some(around));
            work.extend(children.into_iter().map(|child| {
                let is_statement = child.kind() == "block" || child.kind().ends_with("_statement");
                (child, if is_statement { statements } else { scope })
            }));
        } else {
            work.extend(children.into_iter().map(|child| (child, scope)));
        }
        for name in declared_by(node) {
            // `_` declares nothing where it is a pattern or an argument.
            if let Some(text) = src.get(name.byte_range()).filter(|t| *t != "_") {
                declared.push(Declared {
                    name: plain(text),
                    at: name.start_byte(),
                    line: name.start_position().row + 1,
                    scope,
                });
            }
        }
    }
    declared.sort_unstable_by_key(|d| d.at);
    (scopes, declared)
}

/// Whether the code of `node` may reuse the names around it.
fn starts_anew(node: Node) -> bool {
    match node.kind() {
        "class_declaration"
        | "struct_declaration"
        | "record_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "property_declaration"
        | "event_declaration"
        | "query_expression" => true,
        // Each value of `int a = f(out var n), b = f(out var n);`.
        "variable_declarator" => is_field(node),
        _ => has_parameters(node),
    }
}

/// Whether `node` is code with parameters of its own. Its accessors, if any,
/// see them.
fn has_parameters(node: Node) -> bool {
    matches!(
        node.kind(),
        "method_declaration"
            | "constructor_declaration"
            | "destructor_declaration"
            | "operator_declaration"
            | "conversion_operator_declaration"
            | "indexer_declaration"
            | "local_function_statement"
            | "lambda_expression"
            | "anonymous_method_expression"
    )
}

/// Whether the names declared directly in `node` end with it.
fn is_scope(node: Node) -> bool {
    match node.kind() {
        "block"
        | "accessor_declaration"
        | "switch_body"
        | "switch_section"
        | "switch_expression_arm"
        | "switch_statement"
        | "for_statement"
        | "foreach_statement"
        | "while_statement"
        | "do_statement"
        | "using_statement"
        | "fixed_statement"
        | "lock_statement"
        | "catch_clause" => true,
        // `if (a) f(out var n);` is as good as `if (a) { f(out var n); }`.
        kind => {
            kind.ends_with("_statement")
                && node.parent().is_some_and(|p| {
                    matches!(
                        p.kind(),
                        "if_statement"
                            | "for_statement"
                            | "foreach_statement"
                            | "while_statement"
                            | "do_statement"
                            | "using_statement"
                            | "fixed_statement"
                            | "lock_statement"
                    )
                })
        }
    }
}

/// Whether a `variable_declarator` is one of a field or an event.
fn is_field(declarator: Node) -> bool {
    let list = declarator.parent().and_then(|list| list.parent());
    list.is_some_and(|p| matches!(p.kind(), "field_declaration" | "event_field_declaration"))
}

/// The names that `node` itself declares, not those of the nodes in it.
fn declared_by(node: Node) -> Vec<Node> {
    let declares = match node.kind() {
        // `h => 1`
        "implicit_parameter" => return vec![node],
        // Those of a type or a delegate are no locals.
        "parameter" => node
            .parent()
            .and_then(|list| list.parent())
            .is_some_and(has_parameters),
        // `params int[] n` is not a node of its own.
        "parameter_list" | "bracketed_parameter_list" => node.parent().is_some_and(has_parameters),
        "variable_declarator" => !is_field(node),
        // `foreach (int n in ns)`, but `var (a, b)` is an expression.
        "foreach_statement" => {
            let left = node.child_by_field_name("left");
            return left
                .filter(|n| n.kind() == "identifier")
                .into_iter()
                .collect();
        }
        "catch_declaration"
        | "declaration_expression"
        | "declaration_pattern"
        | "var_pattern"
        | "recursive_pattern"
        | "list_pattern"
        | "parenthesized_variable_designation" => true,
        _ => false,
    };
    if !declares {
        return Vec::new();
    }
    let mut cursor = node.walk();
    let names = node.children_by_field_name("name", &mut cursor);
    names.filter(|n| n.kind() == "identifier").collect()
}
