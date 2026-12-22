//! Plain value reads of a top-level name (bead yonk-7l79): `[foo]`,
//! `f(foo)`, `x = foo`, `{ foo }`, `` `${foo}` ``, `x: Foo`, read off the
//! syntax tree so comments, strings, object keys, keyword arguments and
//! members named `foo` never count.
//!
//! A deleted definition the other side still reads as a value is as lost as
//! one it still calls (yonk-pxp6) or reads through a member (yonk-1a81):
//! the merged code reads a name nothing defines. A false clean merge is the
//! worst bug, so such a read makes [`definitions`](super::definitions)
//! conflict too. What keeps this from adding false conflicts is that only
//! identifier nodes in a read position count, and a read inside a scope
//! that binds the name itself (a parameter, a local, a nested function or
//! import, a comprehension variable) refers to that local, not the deleted
//! top-level definition. Bindings at the top level are the definition (or a
//! redefinition the checks already see), so they shadow nothing here. Nor
//! does a binding in a Python scope that declares the name `global`: it
//! rebinds the top-level name, so reads there are of it (yonk-mbs3).

use crate::parse::Parsed;
use crate::Language;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The grammar family `lang` belongs to, for the node kinds below. `None`
/// for a language without rules here: no value read is ever found there,
/// which leaves the callers' text rules (calls, member reads) alone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Ecma,
    Python,
    Go,
}

fn family(lang: Language) -> Option<Family> {
    if lang == Language::TypeScript || lang == Language::Tsx || lang == Language::JavaScript {
        Some(Family::Ecma)
    } else if lang == Language::Python {
        Some(Family::Python)
    } else if lang == Language::Go {
        Some(Family::Go)
    } else {
        None
    }
}

/// Whether `src` reads the top-level name `name` as a value anywhere
/// outside a scope that binds it locally. `parsed` is `src`'s parse when the
/// caller has one; otherwise `src` is parsed here. A text that does not
/// parse, or a language without rules, reads nothing.
pub(super) fn reads(lang: Language, src: &str, parsed: Option<&Parsed>, name: &str) -> bool {
    let Some(fam) = family(lang) else {
        return false;
    };
    if name.is_empty() || !super::super::mentions(src, name) {
        return false;
    }
    let own;
    let tree = match parsed {
        Some(p) => &p.tree,
        None => match crate::parse::parse_with_tree(lang, src) {
            Ok(p) => {
                own = p;
                &own.tree
            }
            Err(_) => return false,
        },
    };
    scan(fam, tree, src, name)
}

/// The scan behind [`reads`].
fn scan(fam: Family, tree: &Tree, src: &str, name: &str) -> bool {
    // A read: its start, and (Python) the id of its nearest scope.
    let mut uses: Vec<(usize, Option<usize>)> = Vec::new();
    // A shadowing scope: the range it covers, and (Python) the id of the
    // class whose body binds the name: such a binding is not seen from the
    // class's methods, so it shadows only reads directly in the class body.
    // The scope's id rides along so a Python `global name` in that scope
    // can cancel it: there a local-looking binding rebinds the top-level
    // name instead of hiding it (yonk-mbs3).
    let mut shadows: Vec<(Range<usize>, Option<usize>, usize)> = Vec::new();
    // Python scopes that declare `global name`.
    let mut globals: Vec<usize> = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if is_name(fam, node.kind()) && src.get(node.byte_range()) == Some(name) {
            match position(fam, node) {
                Position::Read => {
                    let near = (fam == Family::Python)
                        .then(|| py_scope(node).map(|s| s.id()))
                        .flatten();
                    uses.push((node.start_byte(), near));
                }
                Position::Binding => {
                    if let Some(scope) = scope_of(fam, node) {
                        let class = (scope.kind() == "class_definition").then(|| scope.id());
                        let mut range = shadow_range(fam, scope);
                        if let Some(from) = declared_after(fam, node, scope) {
                            range.start = range.start.max(from);
                        }
                        shadows.push((range, class, scope.id()));
                    }
                }
                Position::Other => {
                    if fam == Family::Python
                        && node
                            .parent()
                            .is_some_and(|p| p.kind() == "global_statement")
                    {
                        if let Some(scope) = py_scope(node) {
                            globals.push(scope.id());
                        }
                    }
                }
            }
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return uses.iter().any(|(at, near)| {
                    !shadows.iter().any(|(range, class, scope)| {
                        range.contains(at)
                            && (class.is_none() || class == near)
                            && !globals.contains(scope)
                    })
                });
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// Node kinds that name a variable, function or type of the file's own
/// scopes (not a member, key or label: those have kinds of their own,
/// except in Python, where [`position`] tells them apart).
fn is_name(fam: Family, kind: &str) -> bool {
    match fam {
        Family::Ecma => matches!(
            kind,
            "identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        ),
        Family::Python => kind == "identifier",
        Family::Go => matches!(kind, "identifier" | "type_identifier"),
    }
}

enum Position {
    /// A use of the name's value or type.
    Read,
    /// A local definition of the name.
    Binding,
    /// Neither (a keyword argument, an attribute, a `global` line: [`scan`]
    /// notes the scope a `global` declares the name in).
    Other,
}

/// Whether `node` is the child of `parent` in `field`.
fn is_field(parent: Node, field: &str, node: Node) -> bool {
    let mut c = parent.walk();
    let found = parent
        .children_by_field_name(field, &mut c)
        .any(|n| n.id() == node.id());
    found
}

/// Whether `node` sits inside an import statement.
fn in_import(fam: Family, node: Node) -> bool {
    let kinds: &[&str] = match fam {
        Family::Ecma => &["import_statement"],
        Family::Python => &[
            "import_statement",
            "import_from_statement",
            "future_import_statement",
        ],
        Family::Go => &["import_declaration"],
    };
    let mut at = node.parent();
    while let Some(n) = at {
        if kinds.contains(&n.kind()) {
            return true;
        }
        at = n.parent();
    }
    false
}

/// What the name at `node` does there.
fn position(fam: Family, node: Node) -> Position {
    if node.kind() == "shorthand_property_identifier_pattern" || in_import(fam, node) {
        return Position::Binding;
    }
    let Some(parent) = node.parent() else {
        return Position::Read;
    };
    let field = |f: &str| is_field(parent, f, node);
    let binding = match fam {
        Family::Ecma => match parent.kind() {
            "variable_declarator" => field("name"),
            "required_parameter" | "optional_parameter" => field("pattern"),
            "formal_parameters" | "array_pattern" | "rest_pattern" | "object_pattern" => true,
            "arrow_function" => field("parameter"),
            "assignment_pattern" => field("left"),
            "pair_pattern" => field("value"),
            "catch_clause" => field("parameter"),
            "for_in_statement" => field("left"),
            "function_declaration"
            | "function_expression"
            | "function"
            | "generator_function_declaration"
            | "generator_function"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration"
            | "internal_module"
            | "module"
            | "type_parameter" => field("name"),
            "export_specifier" if field("alias") => return Position::Other,
            _ => false,
        },
        Family::Python => match parent.kind() {
            "function_definition" | "class_definition" | "named_expression" => field("name"),
            "parameters"
            | "lambda_parameters"
            | "typed_parameter"
            | "list_splat_pattern"
            | "dictionary_splat_pattern"
            | "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "as_pattern_target" => true,
            "default_parameter" | "typed_default_parameter" => field("name"),
            "assignment" | "for_statement" | "for_in_clause" => field("left"),
            "keyword_argument" if field("name") => return Position::Other,
            "attribute" if field("attribute") => return Position::Other,
            // A `match` pattern reads the name it qualifies (`case a.B:`)
            // or constructs (`case A():`); a bare `case a:` binds instead.
            "dotted_name"
                if is_first(parent, node)
                    && (parent.named_child_count() > 1
                        || parent.parent().is_some_and(|g| g.kind() == "class_pattern")) =>
            {
                false
            }
            "global_statement" | "nonlocal_statement" | "dotted_name" => return Position::Other,
            _ => false,
        },
        Family::Go => match parent.kind() {
            "parameter_declaration"
            | "variadic_parameter_declaration"
            | "var_spec"
            | "const_spec"
            | "function_declaration"
            | "type_parameter_declaration"
            | "type_spec"
            | "type_alias" => field("name"),
            "expression_list" => parent.parent().is_some_and(|g| {
                matches!(
                    g.kind(),
                    "short_var_declaration"
                        | "range_clause"
                        | "receive_statement"
                        | "type_switch_statement"
                ) && (is_field(g, "left", parent) || is_field(g, "alias", parent))
            }),
            // A key in a composite literal (`T{registry: x}`): a field
            // name or a map key, not a read of the top-level name.
            "keyed_element" if is_first(parent, node) => return Position::Other,
            "literal_element"
                if parent
                    .parent()
                    .is_some_and(|g| g.kind() == "keyed_element" && is_first(g, parent)) =>
            {
                return Position::Other
            }
            _ => false,
        },
    };
    if binding {
        Position::Binding
    } else {
        Position::Read
    }
}

/// The nearest enclosing Python scope of `node`: a function, lambda,
/// class or comprehension; `None` at module level.
fn py_scope(node: Node<'_>) -> Option<Node<'_>> {
    let mut at = node.parent()?;
    loop {
        if PY_SCOPES.contains(&at.kind()) {
            return Some(at);
        }
        at = at.parent()?;
    }
}

const PY_SCOPES: &[&str] = &[
    "function_definition",
    "lambda",
    "class_definition",
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];

/// The text a binding in `scope` hides the top-level name in. A Python
/// function's or lambda's parameter defaults and annotations are read in
/// the enclosing scope (`def f(foo=foo)` reads the top-level `foo`), so
/// there only the body is covered.
fn shadow_range(fam: Family, scope: Node) -> Range<usize> {
    let body = match (fam, scope.kind()) {
        (Family::Python, "function_definition" | "lambda" | "class_definition") => {
            scope.child_by_field_name("body")
        }
        _ => None,
    };
    body.unwrap_or(scope).byte_range()
}

/// Where a Go local's scope starts: the end of its declaration, so the
/// `run(1)` of `run := run(1)` reads the outer `run`. `None` for a binding
/// that covers its whole scope.
fn declared_after(fam: Family, node: Node, scope: Node) -> Option<usize> {
    if fam != Family::Go {
        return None;
    }
    let mut at = node.parent();
    while let Some(n) = at.filter(|n| n.id() != scope.id()) {
        if matches!(
            n.kind(),
            "short_var_declaration"
                | "var_spec"
                | "const_spec"
                | "range_clause"
                | "receive_statement"
        ) {
            return Some(n.end_byte());
        }
        at = n.parent();
    }
    None
}

/// Whether `node` is the first named child of `parent`.
fn is_first(parent: Node, node: Node) -> bool {
    parent.named_child(0).is_some_and(|n| n.id() == node.id())
}

/// The scope a binding at `node` defines its name in: the nearest
/// enclosing function, block or comprehension (for a definition's own
/// name, the one around the definition). `None` at the top level, where
/// the binding is the definition itself.
fn scope_of(fam: Family, node: Node<'_>) -> Option<Node<'_>> {
    let (scopes, root): (&[&str], &str) = match fam {
        Family::Ecma => (
            &[
                "statement_block",
                "function_declaration",
                "function_expression",
                "function",
                "generator_function_declaration",
                "generator_function",
                "arrow_function",
                "method_definition",
                "class_declaration",
                "abstract_class_declaration",
                "class",
                "interface_declaration",
                "type_alias_declaration",
                "function_signature",
                "method_signature",
                "for_statement",
                "for_in_statement",
                "catch_clause",
                "internal_module",
                "module",
            ],
            "program",
        ),
        Family::Python => (PY_SCOPES, "module"),
        Family::Go => (
            &[
                "function_declaration",
                "method_declaration",
                "func_literal",
                "block",
                "for_statement",
                "if_statement",
                "expression_switch_statement",
                "type_switch_statement",
                "select_statement",
                "expression_case",
                "type_case",
                "communication_case",
                "default_case",
            ],
            "source_file",
        ),
    };
    let mut at = node.parent()?;
    // A definition's name belongs to the scope around the definition.
    if scopes.contains(&at.kind()) && is_field(at, "name", node) {
        at = at.parent()?;
    }
    loop {
        let kind = at.kind();
        if kind == root {
            return None;
        }
        if scopes.contains(&kind) {
            return Some(at);
        }
        at = at.parent()?;
    }
}

#[cfg(test)]
mod tests {
    use super::reads;
    use crate::Language;

    /// Each line: whether the file reads `foo` as a value outside a scope
    /// that binds it.
    #[test]
    fn value_reads_table() {
        let ts = Language::TypeScript;
        let py = Language::Python;
        let go = Language::Go;
        let cases: &[(Language, &str, bool)] = &[
            // TypeScript / JavaScript: reads.
            (ts, "export const xs = [foo];\n", true),
            (ts, "export function f() {\n  return g(foo);\n}\n", true),
            (ts, "export const x = { a: foo };\n", true),
            (ts, "export const x = { foo };\n", true),
            (ts, "export const s = `${foo}`;\n", true),
            (ts, "export { foo };\n", true),
            (ts, "export default foo;\n", true),
            (ts, "export let x: foo;\n", true),
            (ts, "export const y = ok ? foo : 1;\n", true),
            (ts, "export const y = foo();\n", true),
            (ts, "export const y = foo.bar;\n", true),
            // A parameter or local of the same name shadows it.
            (
                ts,
                "export function f(foo: number) {\n  return [foo];\n}\n",
                false,
            ),
            (ts, "export const f = (foo) => [foo];\n", false),
            (ts, "export const f = foo => [foo];\n", false),
            (
                ts,
                "export function f() {\n  const foo = 1;\n  return [foo];\n}\n",
                false,
            ),
            (
                ts,
                "export function f() {\n  const { foo } = g();\n  return [foo];\n}\n",
                false,
            ),
            (
                ts,
                "export function f() {\n  for (const foo of xs) g(foo);\n}\n",
                false,
            ),
            (
                ts,
                "export function f<foo>(x: foo): foo {\n  return x;\n}\n",
                false,
            ),
            // ... only inside that scope.
            (
                ts,
                "export function f(foo: number) {\n  return foo;\n}\nexport const y = [foo];\n",
                true,
            ),
            // Not a read: members, keys, comments, strings.
            (ts, "export const x = { foo: 1 };\n", false),
            (ts, "export const y = a.foo;\n", false),
            (ts, "// [foo]\nexport const y = 1;\n", false),
            (ts, "export const y = 'foo';\n", false),
            (ts, "export class A {\n  foo = 1;\n  foo2() {}\n}\n", false),
            // Python: reads.
            (py, "xs = [foo]\n", true),
            (py, "def f():\n    return g(foo)\n", true),
            (py, "x = {foo: 1}\n", true),
            (py, "def f(x: foo):\n    return x\n", true),
            (py, "x = g(a=foo)\n", true),
            (py, "x = 1\nx += foo\n", true),
            (py, "@foo\ndef f():\n    pass\n", true),
            (py, "match v:\n    case foo.BAR:\n        pass\n", true),
            (py, "match v:\n    case foo():\n        pass\n", true),
            (py, "match v:\n    case foo:\n        pass\n", false),
            (py, "match v:\n    case a.foo:\n        pass\n", false),
            // Not a read: keyword names, attributes, bindings.
            (py, "x = g(foo=1)\n", false),
            (py, "x = a.foo\n", false),
            (py, "def f(foo):\n    return [foo]\n", false),
            (py, "def f(foo=1):\n    return [foo]\n", false),
            (py, "def f():\n    foo = 1\n    return [foo]\n", false),
            (py, "xs = [foo for foo in ys]\n", false),
            (py, "f = lambda foo: [foo]\n", false),
            (py, "def f():\n    for foo in ys:\n        g(foo)\n", false),
            (
                py,
                "def f():\n    with g() as foo:\n        return [foo]\n",
                false,
            ),
            (
                py,
                "def f():\n    from m import foo\n    return [foo]\n",
                false,
            ),
            (py, "# [foo]\nx = 'foo'\n", false),
            // A class body's binding is not seen from its methods, and a
            // parameter's default is read outside the function.
            (
                py,
                "class A:\n    foo = 1\n\n    def m(self):\n        return [foo]\n",
                true,
            ),
            (py, "class A:\n    foo = 1\n    xs = [foo]\n", false),
            (py, "def f(foo=foo):\n    return foo\n", true),
            (py, "def f(foo: int = 1):\n    return foo\n", false),
            (py, "f = lambda foo=foo: foo\n", true),
            // `global foo` makes the function's bindings rebind the
            // top-level name, so its reads are of that name (yonk-mbs3),
            // wherever the declaration sits in the function.
            (
                py,
                "def f():\n    global foo\n    foo = 1\n    return [foo]\n",
                true,
            ),
            (
                py,
                "def f():\n    global bar, foo\n    foo += 1\n",
                true,
            ),
            (
                py,
                "def f():\n    global foo\n    for foo in ys:\n        g(foo)\n",
                true,
            ),
            (
                py,
                "class A:\n    global foo\n    foo = 1\n    xs = [foo]\n",
                true,
            ),
            // Only a pure rebinding is no read.
            (py, "def f():\n    global foo\n    foo = 1\n", false),
            // `global` reaches only its own scope: a nested function's local
            // or comprehension variable still shadows, and a `global` in
            // another function or of another name changes nothing.
            (
                py,
                "def f():\n    global foo\n\n    def g():\n        foo = 1\n        return [foo]\n",
                false,
            ),
            (
                py,
                "def f():\n    global foo\n    return [foo for foo in ys]\n",
                false,
            ),
            (
                py,
                "def f():\n    global foo\n\n\ndef g():\n    foo = 1\n    return [foo]\n",
                false,
            ),
            (
                py,
                "def f():\n    global bar\n    foo = 1\n    return [foo]\n",
                false,
            ),
            // `nonlocal` refers to the enclosing function's local.
            (
                py,
                "def f():\n    foo = 1\n\n    def g():\n        nonlocal foo\n        foo = 2\n        return [foo]\n",
                false,
            ),
            // Go: reads.
            (go, "package p\n\nvar xs = []int{foo}\n", true),
            (
                go,
                "package p\n\nfunc F() int {\n\treturn g(foo)\n}\n",
                true,
            ),
            (
                go,
                "package p\n\nfunc F() int {\n\tx := foo\n\treturn x\n}\n",
                true,
            ),
            (go, "package p\n\nvar m = map[int]int{1: foo}\n", true),
            // Not a read: keys, fields, shadowing locals and parameters.
            (go, "package p\n\nvar t = T{foo: 1}\n", false),
            (go, "package p\n\nvar y = a.foo\n", false),
            (
                go,
                "package p\n\nfunc F(foo int) int {\n\treturn foo\n}\n",
                false,
            ),
            (
                go,
                "package p\n\nfunc F() int {\n\tfoo := 1\n\treturn foo\n}\n",
                false,
            ),
            (
                go,
                "package p\n\nfunc F() {\n\tfor _, foo := range xs {\n\t\tg(foo)\n\t}\n}\n",
                false,
            ),
            (go, "package p\n\n// foo\nvar y = \"foo\"\n", false),
            // Text that does not parse reads nothing.
            (ts, "export const = [foo;\n", false),
        ];
        for (lang, src, want) in cases {
            assert_eq!(reads(*lang, src, None, "foo"), *want, "{lang:?}: {src}");
        }
        // No rules for other languages: nothing found.
        let rust = Language::from_path(std::path::Path::new("f.rs")).unwrap();
        assert!(!reads(rust, "fn f() -> i32 { foo }\n", None, "foo"));
    }
}
