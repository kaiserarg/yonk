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
pub(super) enum Family {
    Ecma,
    Python,
    Go,
}

pub(super) fn family(lang: Language) -> Option<Family> {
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
    !scan(fam, tree, src, name, false).is_empty()
}

/// Where `src` reads the top-level name `name`, as [`reads`] sees it.
pub(super) fn top_level(lang: Language, src: &str, parsed: &Parsed, name: &str) -> Vec<usize> {
    match family(lang) {
        Some(fam) if !name.is_empty() && super::super::mentions(src, name) => {
            scan(fam, &parsed.tree, src, name, false)
        }
        _ => Vec::new(),
    }
}

/// Only an unambiguous top-level read on the removing side establishes
/// that the name was available without the deleted binding.
pub(super) fn definite(lang: Language, src: &str, parsed: &Parsed, name: &str) -> bool {
    !name.is_empty()
        && super::super::mentions(src, name)
        && family(lang).is_some_and(|fam| !scan(fam, &parsed.tree, src, name, true).is_empty())
}

/// Whether `src` binds `name` at its top level: a definition, an assignment or
/// an import, also one in a top-level `if` or `try`. A bare Python annotation
/// (`name: int`) binds nothing.
pub(super) fn binds_at_top(lang: Language, src: &str, parsed: &Parsed, name: &str) -> bool {
    let Some(fam) = family(lang) else {
        return false;
    };
    let bare = |node: Node| {
        fam == Family::Python
            && node.parent().is_some_and(|p| {
                p.kind() == "assignment" && p.child_by_field_name("right").is_none()
            })
    };
    super::any(parsed.tree.root_node(), |node| {
        is_name(fam, node.kind())
            && src.get(node.byte_range()) == Some(name)
            && matches!(position(fam, node), Position::Binding)
            && scope_of(fam, node).is_none()
            && !bare(node)
    })
}

/// A read of the name.
struct Use<'a> {
    at: usize,
    /// Python's nearest scope of the read.
    near: Option<Node<'a>>,
    space: Space,
}

#[derive(PartialEq)]
enum Space {
    Value,
    Type,
    Namespace,
}

// In a qualified type like N.A, a parameter or type alias named N
// cannot hide the namespace that supplies A.
fn space(node: Node) -> Space {
    if node.kind() == "type_identifier" {
        return Space::Type;
    }
    let mut parent = node.parent();
    while let Some(p) = parent {
        match p.kind() {
            "nested_type_identifier" => return Space::Namespace,
            "nested_identifier" => parent = p.parent(),
            _ => break,
        }
    }
    Space::Value
}

/// Where a local binding hides the top-level name.
struct Shadow {
    range: Range<usize>,
    /// Text inside `range` the binding doesn't reach (a comprehension's
    /// first iterable).
    except: Option<Range<usize>>,
    /// The Python class whose body binds the name: such a binding is not seen
    /// from the class's methods, so it shadows only reads directly in the
    /// class body.
    class: Option<usize>,
    /// The binding's scope, so a Python `global name` there can cancel it:
    /// a local-looking binding then rebinds the top-level name instead of
    /// hiding it (yonk-mbs3).
    scope: usize,
    /// A TypeScript type: it hides no value read.
    types_only: bool,
    /// A TypeScript value (a variable, parameter or function): it hides no
    /// type read (`function f(foo: foo)` reads the type `foo`).
    values_only: bool,
}

impl Shadow {
    fn hides(&self, u: &Use) -> bool {
        self.range.contains(&u.at)
            && !self.except.as_ref().is_some_and(|x| x.contains(&u.at))
            && (self.class.is_none() || self.class == u.near.map(|s| s.id()))
            && (!self.types_only || u.space == Space::Type)
            && (!self.values_only || u.space == Space::Value)
    }
}

/// The scan behind [`reads`]: where each read is that no local binding hides.
fn scan(fam: Family, tree: &Tree, src: &str, name: &str, definite: bool) -> Vec<usize> {
    let mut uses: Vec<Use> = Vec::new();
    let mut shadows: Vec<Shadow> = Vec::new();
    // Python scopes that declare `global name`.
    let mut globals: Vec<usize> = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if is_name(fam, node.kind()) && src.get(node.byte_range()) == Some(name) {
            match position(fam, node) {
                Position::Read => {
                    let near = (fam == Family::Python).then(|| py_scope(node)).flatten();
                    uses.push(Use {
                        at: node.start_byte(),
                        near,
                        space: space(node),
                    });
                }
                Position::Binding => shadows.extend(shadow(fam, node, definite)),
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
                let top_level = |u: &&Use| {
                    if globals.is_empty() {
                        return !shadows.iter().any(|s| s.hides(u));
                    }
                    // A nested closure can bind the name before reaching
                    // an enclosing global declaration. Class namespaces
                    // are skipped when resolving free variables.
                    for scope in std::iter::successors(u.near, |s| py_scope(*s)) {
                        if scope.kind() == "class_definition" && Some(scope) != u.near {
                            continue;
                        }
                        if globals.contains(&scope.id())
                            && scope
                                .child_by_field_name("body")
                                .is_some_and(|body| body.byte_range().contains(&u.at))
                        {
                            return true;
                        }
                        if shadows.iter().any(|s| s.scope == scope.id() && s.hides(u)) {
                            return false;
                        }
                    }
                    true
                };
                return uses.iter().filter(top_level).map(|u| u.at).collect();
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// What the binding at `node` hides; `None` for a top-level one, or one
/// that binds nothing.
fn shadow(fam: Family, node: Node, definite: bool) -> Option<Shadow> {
    let scope = scope_of(fam, node)?;
    let class = (scope.kind() == "class_definition").then(|| scope.id());
    let range = if class.is_some() {
        py_class_range(node, scope, definite)?
    } else {
        let mut range = shadow_range(fam, node, scope);
        if let Some(from) = declared_after(fam, node, scope) {
            range.start = range.start.max(from);
        }
        range
    };
    let types_only = fam == Family::Ecma
        && node.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "type_alias_declaration" | "interface_declaration" | "type_parameter"
            )
        });
    // A class, enum, namespace or import binds a type as well as a value.
    let values_only = fam == Family::Ecma
        && !types_only
        && !in_import(fam, node)
        && node.parent().is_some_and(|p| {
            !matches!(
                p.kind(),
                "class_declaration"
                    | "abstract_class_declaration"
                    | "class"
                    | "enum_declaration"
                    | "internal_module"
                    | "module"
            )
        });
    Some(Shadow {
        range,
        except: outer_iterable(scope),
        class,
        scope: scope.id(),
        types_only,
        values_only,
    })
}

/// The first iterable of a Python comprehension, which is read in the scope
/// around the comprehension.
fn outer_iterable(scope: Node) -> Option<Range<usize>> {
    if !scope.kind().ends_with("_comprehension") && scope.kind() != "generator_expression" {
        return None;
    }
    let mut c = scope.walk();
    let clause = scope
        .named_children(&mut c)
        .find(|n| n.kind() == "for_in_clause")?;
    let mut c = clause.walk();
    let range = clause
        .children_by_field_name("right", &mut c)
        .map(|n| n.byte_range())
        .reduce(|a, b| a.start..b.end);
    range
}

/// Where a Python class body's binding at `node` holds. The body runs top
/// to bottom, so a name not yet bound is read from outside: `run = run(1)`
/// reads the top-level `run`.
fn py_class_range(node: Node, class: Node, definite: bool) -> Option<Range<usize>> {
    let mut statement = node.parent()?;
    loop {
        match statement.kind() {
            "for_statement" => {
                return Some(statement.child_by_field_name("body")?.byte_range());
            }
            // A bare annotation (`run: int`) binds nothing.
            "assignment" => {
                statement.child_by_field_name("right")?;
                break;
            }
            "as_pattern"
            | "import_statement"
            | "import_from_statement"
            | "future_import_statement"
            | "function_definition"
            | "class_definition"
            | "named_expression" => break,
            _ => statement = statement.parent()?,
        }
    }
    let mut at = statement.parent()?;
    loop {
        // `except E as run:` unbinds the name when the clause ends.
        // A conditional assignment may survive its block. Outside that
        // block it proves neither a local read nor an ambient global.
        if (!definite && at.kind() == "block") || at == class || at.kind() == "except_clause" {
            return Some(statement.end_byte()..at.end_byte());
        }
        at = at.parent()?;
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
        Family::Go => matches!(
            kind,
            "identifier" | "type_identifier" | "package_identifier"
        ),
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

/// Whether the name at `node`, inside a Python import statement, is one the
/// statement binds: an alias, the first part of `import a.b`, or the name of
/// `from m import a`. A module path (`from a.b import c`) or the original
/// name of `a as b` binds nothing.
fn py_import_binds(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    if parent.kind() == "aliased_import" {
        return is_field(parent, "alias", node);
    }
    if parent.kind() != "dotted_name" {
        return false;
    }
    parent.parent().is_some_and(|statement| {
        if statement.kind() == "import_statement" {
            is_first(parent, node)
        } else {
            matches!(
                statement.kind(),
                "import_from_statement" | "future_import_statement"
            ) && is_field(statement, "name", parent)
        }
    })
}

/// Whether the Go key `parent` (a `keyed_element` or the `literal_element`
/// wrapping it) belongs to a map, slice or array literal, where a name as a
/// key is read. Elsewhere it may be a struct's field name.
fn go_indexed_key(parent: Node) -> bool {
    let mut at = parent;
    while at.kind() != "literal_value" {
        let Some(up) = at.parent() else {
            return false;
        };
        at = up;
    }
    at.parent()
        .filter(|g| g.kind() == "composite_literal")
        .and_then(|g| g.child_by_field_name("type"))
        .is_some_and(|t| {
            matches!(
                t.kind(),
                "map_type" | "slice_type" | "array_type" | "implicit_length_array_type"
            )
        })
}

/// Whether the JavaScript pattern holding `node` assigns to names bound
/// elsewhere (`[a] = xs`, `({ a } = o)`, `for (a of xs)`) rather than
/// declaring them.
fn assigns(node: Node) -> bool {
    let mut child = node;
    while let Some(parent) = child.parent() {
        match parent.kind() {
            "array_pattern"
            | "object_pattern"
            | "rest_pattern"
            | "assignment_pattern"
            | "object_assignment_pattern"
            | "pair_pattern" => child = parent,
            "assignment_expression" | "augmented_assignment_expression" => {
                return is_field(parent, "left", child);
            }
            "for_in_statement" => {
                return is_field(parent, "left", child)
                    && parent.child_by_field_name("kind").is_none();
            }
            _ => return false,
        }
    }
    false
}

/// Whether the Go `range` clause or `case` receive declares its names with
/// `:=` rather than assigning to them with `=`.
fn declares(node: Node) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == ":=");
    found
}

/// What the name at `node` does there.
fn position(fam: Family, node: Node) -> Position {
    if fam == Family::Ecma && assigns(node) {
        return Position::Read;
    }
    if node.kind() == "shorthand_property_identifier_pattern" {
        return Position::Binding;
    }
    if in_import(fam, node) {
        return if fam != Family::Python || py_import_binds(node) {
            Position::Binding
        } else {
            Position::Other
        };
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
            "index_signature" | "mapped_type_clause" if field("name") => return Position::Other,
            "export_specifier"
                if field("alias")
                    || parent
                        .parent()
                        .and_then(|p| p.parent())
                        .and_then(|p| p.child_by_field_name("source"))
                        .is_some() =>
            {
                return Position::Other
            }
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
            "dotted_name"
                if parent.named_child_count() == 1
                    && parent.parent().is_some_and(|p| p.kind() == "case_pattern") =>
            {
                true
            }
            "global_statement" | "nonlocal_statement" | "dotted_name" => return Position::Other,
            _ => false,
        },
        Family::Go => match parent.kind() {
            "package_clause" => return Position::Other,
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
                    && (!matches!(g.kind(), "range_clause" | "receive_statement") || declares(g))
            }),
            // A key in a composite literal (`T{registry: x}`): a field
            // name, not a read of the top-level name. A map's, slice's or
            // array's key is one.
            "keyed_element" if is_first(parent, node) && !go_indexed_key(parent) => {
                return Position::Other
            }
            "literal_element"
                if parent
                    .parent()
                    .is_some_and(|g| g.kind() == "keyed_element" && is_first(g, parent))
                    && !go_indexed_key(parent) =>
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
        if PY_SCOPES.contains(&at.kind())
            && !outer_iterable(at).is_some_and(|x| x.contains(&node.start_byte()))
        {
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
/// there only the body is covered. So are a Go function's parameters,
/// results and receiver (`func f(run run)` reads the type `run`); a function
/// type has no body, so its parameter names hide nothing.
fn shadow_range(fam: Family, node: Node, scope: Node) -> Range<usize> {
    if fam == Family::Go
        && node.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "parameter_declaration" | "variadic_parameter_declaration"
            )
        })
    {
        return scope
            .child_by_field_name("body")
            .map_or(0..0, |b| b.byte_range());
    }
    let body = match (fam, scope.kind()) {
        (Family::Python, "function_definition" | "lambda" | "class_definition") => {
            scope.child_by_field_name("body")
        }
        _ => None,
    };
    // A JavaScript parameter doesn't reach what is written before the list:
    // a method's decorators and computed name.
    if fam == Family::Ecma {
        if let Some(params) = scope
            .child_by_field_name("parameters")
            .filter(|p| p.byte_range().contains(&node.start_byte()))
        {
            return params.start_byte()..scope.end_byte();
        }
    }
    body.unwrap_or(scope).byte_range()
}

/// Where a Go local's scope starts: the end of its declaration, so the
/// `run(1)` of `run := run(1)` reads the outer `run`. `None` for a binding
/// that covers its whole scope.
fn declared_after(fam: Family, node: Node, scope: Node) -> Option<usize> {
    if fam != Family::Go {
        return None;
    }
    if let Some(parent) = node.parent() {
        // A local type's scope starts at its name.
        if matches!(parent.kind(), "type_spec" | "type_alias") {
            return Some(node.start_byte());
        }
        // A type switch's alias starts after the switched value.
        if let Some(switch) = parent
            .parent()
            .filter(|g| g.kind() == "type_switch_statement" && is_field(*g, "alias", parent))
        {
            return switch.child_by_field_name("value").map(|v| v.end_byte());
        }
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
                "abstract_method_signature",
                "call_signature",
                "construct_signature",
                "function_type",
                "constructor_type",
                "switch_body",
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
                "function_type",
                "method_elem",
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
    // A var declaration escapes intermediate blocks, unlike let and const.
    if fam == Family::Ecma
        && at.kind() == "variable_declarator"
        && at.parent()?.kind() == "variable_declaration"
    {
        while !matches!(
            at.kind(),
            "function_declaration"
                | "function_expression"
                | "function"
                | "generator_function_declaration"
                | "generator_function"
                | "arrow_function"
                | "method_definition"
                | "class_static_block"
                | "internal_module"
                | "module"
        ) {
            at = at.parent()?;
        }
        // Body locals do not reach parameter defaults.
        return at.child_by_field_name("body").or(Some(at));
    }
    // A definition's name belongs to the scope around the definition. A
    // function or class expression's name is bound only inside itself.
    let expression = matches!(
        at.kind(),
        "function_expression" | "function" | "generator_function" | "class"
    );
    if !expression && scopes.contains(&at.kind()) && is_field(at, "name", node) {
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
            (ts,"function h(foo: foo.A) {}",true),
            (ts,"function h<foo>(x: foo.A.B) {}",true),
            (ts,"export { foo } from './foo';",false),
            (ts,"type M = { [foo: string]: number };",false),
            (ts,"function v(c) { if (c) { var foo = 1 } return foo }",false),
            (py,"def m(v):\n    match v:\n        case foo: return foo\n",false),
            (go,"package p\nfunc f() { var x foo.T }\n",true),
            (go,"package foo\n",false),
            (ts,"function v(x = foo()) { if (x) { var foo = 1 } }",true),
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
            // A function or class expression's name hides only itself.
            (ts, "const h = function foo() {};\nfoo(1);\n", true),
            (ts, "const h = function foo() { return foo(); };\n", false),
            (ts, "const h = function* foo() {};\nfoo(1);\n", true),
            (ts, "function g() {\n  const h = class foo {};\n  foo(1);\n}\n", true),
            (ts, "const h = class foo { m() { return foo; } };\n", false),
            // A comprehension's first iterable is read outside it.
            (py, "xs = [foo for foo in foo(1)]\n", true),
            (py, "xs = {foo: 1 for foo in foo}\n", true),
            (py, "xs = (x for foo in ys for x in foo)\n", false),
            // A class body binds from each statement on.
            (py, "class A:\n    foo = foo(1)\n", true),
            (py, "def f():\n    class A:\n        g(foo)\n        foo = 1\n", true),
            (py, "def f():\n    class A:\n        foo = 1\n        g(foo)\n", false),
            (py, "class A:\n    foo: int\n    g(foo)\n", true),
            (py, "class A:\n    foo: int = 1\n    g(foo)\n", false),
            (py, "class A:\n    for foo in foo(1):\n        pass\n", true),
            (py, "class A:\n    for foo in ys:\n        g(foo)\n", false),
            (py, "class A:\n    with foo() as foo:\n        pass\n", true),
            (py, "class A:\n    with h() as foo:\n        g(foo)\n", false),
            (py, "class A:\n    try:\n        pass\n    except E as foo:\n        g(foo)\n", false),
            (py, "class A:\n    def foo(self):\n        pass\n    g(foo)\n", false),
            (py, "class A:\n    g(foo)\n    from m import foo\n", true),
            (py, "class A:\n    foo = 1\n    xs = [x for x in foo]\n", false),
            // A Go type switch's alias starts after the switched value.
            (go, "package p\n\nfunc F() {\n\tswitch foo := foo(1).(type) {\n\tdefault:\n\t\tg(foo)\n\t}\n}\n", true),
            (go, "package p\n\nfunc F() {\n\tswitch foo := x.(type) {\n\tdefault:\n\t\tg(foo)\n\t}\n}\n", false),
            // `=` assigns to the outer name, `:=` declares a local.
            (go, "package p\n\nfunc F() {\n\tfor foo = range xs {\n\t}\n}\n", true),
            (go, "package p\n\nfunc F() {\n\tfor foo := range xs {\n\t\tg(foo)\n\t}\n}\n", false),
            (go, "package p\n\nfunc F() {\n\tselect {\n\tcase foo = <-ch:\n\t}\n}\n", true),
            (go, "package p\n\nfunc F() {\n\tselect {\n\tcase foo := <-ch:\n\t\tg(foo)\n\t}\n}\n", false),
            // A local type starts at its name.
            (go, "package p\n\nfunc F() {\n\tfoo(1)\n\ttype foo int\n}\n", true),
            (go, "package p\n\nfunc F() {\n\ttype foo int\n\tg(foo(1))\n}\n", false),
            // Go parameters, results and receivers cover only the body.
            (go, "package p\n\nfunc F(foo foo) {}\n", true),
            (go, "package p\n\nfunc F() (foo int) {\n\treturn foo\n}\n", false),
            (go, "package p\n\nfunc (foo T) F() {\n\tg(foo)\n}\n", false),
            (go, "package p\n\nfunc F[foo any](x foo) {}\n", false),
            // A function type's parameter names hide nothing outside it.
            (ts, "function f(cb: (foo: number) => void) {\n  foo(1);\n}\n", true),
            (ts, "function f() {\n  let c: new (foo: number) => T;\n  foo(1);\n}\n", true),
            (ts, "function f(x: { (foo: number): void; new (foo: number): T }) {\n  foo(1);\n}\n", true),
            (ts, "function f(foo: number, cb: (x: number) => void) {\n  foo(1);\n}\n", false),
            (ts, "function f() {\n  abstract class A {\n    abstract m(foo: number): void;\n  }\n  foo(1);\n}\n", true),
            (go, "package p\n\nfunc F(cb func(foo int)) {\n\tfoo(1)\n}\n", true),
            (go, "package p\n\nfunc F() {\n\ttype I interface{ M(foo int) }\n\tfoo(1)\n}\n", true),
            (go, "package p\n\nfunc F(foo func(x int)) {\n\tfoo(1)\n}\n", false),
            // A `let` in a switch case stays in the switch.
            (ts, "function f() {\n  switch (x) {\n    case 1:\n      let foo = 1;\n  }\n  foo(1);\n}\n", true),
            (ts, "function f() {\n  switch (x) {\n    case 1:\n      let foo = 1;\n      foo;\n  }\n}\n", false),
            // Assigning through a pattern declares nothing.
            (ts, "function f() {\n  [foo] = xs;\n}\n", true),
            (ts, "function f() {\n  ({ foo } = o);\n  g(foo);\n}\n", true),
            (ts, "function f() {\n  ({ a: foo } = o);\n}\n", true),
            (ts, "function f() {\n  for (foo of xs) g();\n}\n", true),
            (ts, "function f() {\n  const [foo] = xs;\n  g(foo);\n}\n", false),
            (ts, "function f() {\n  for (const [foo] of xs) g(foo);\n}\n", false),
            // A type of the name hides no value.
            (ts, "function f() {\n  type foo = number;\n  foo(1);\n}\n", true),
            (ts, "function f() {\n  interface foo {}\n  foo(1);\n}\n", true),
            (ts, "function f<foo>() {\n  foo(1);\n}\n", true),
            (ts, "function f() {\n  type foo = number;\n  let x: foo;\n}\n", false),
            // Only what a Python import statement binds shadows.
            (py, "def f():\n    from foo import h\n    foo(1)\n", true),
            (py, "def f():\n    from m.foo import h\n    foo(1)\n", true),
            (py, "def f():\n    import m.foo\n    foo(1)\n", true),
            (py, "def f():\n    from m import foo as h\n    foo(1)\n", true),
            (py, "def f():\n    import foo.x\n    foo.x()\n", false),
            (py, "def f():\n    from m import foo\n    foo(1)\n", false),
            (py, "def f():\n    import m as foo\n    foo(1)\n", false),
            (py, "class A:\n    if c:\n        foo = 1\n    g(foo)\n", true),
            (py, "def a():\n    foo = 1\n    def b():\n        global foo\n        return lambda: foo(1)\n", true),
            (py, "def a():\n    foo = 1\n    def b():\n        global foo\n        return [foo(1) for z in y]\n", true),
            (py, "def a():\n    global foo\n    return lambda foo: foo(1)\n", false),
            // A nested function's `global` reaches past an enclosing local.
            (py, "def a():\n    foo = 1\n\n    def b():\n        global foo\n        return foo(1)\n", true),
            // A method's parameters don't cover its name or decorators.
            (ts, "class C {\n  [foo(1)](foo) {}\n}\n", true),
            (Language::JavaScript, "class C {\n  @foo(1) m(foo) {}\n}\n", true),
            (ts, "class C {\n  m(foo) { foo(1); }\n}\n", false),
            // A value binding hides no type.
            (ts, "function f(foo: foo) {}\n", true),
            (ts, "function f() {\n  const foo = 1;\n  let x: foo;\n}\n", true),
            (ts, "function f() {\n  class foo {}\n  let x: foo;\n}\n", false),
            // A Go slice, array or map literal's key is a read.
            (go, "package p\n\nvar a = []int{foo: 1}\n", true),
            (go, "package p\n\nvar a = [4]int{foo: 1}\n", true),
            (go, "package p\n\nvar a = [...]int{foo: 1}\n", true),
            (go, "package p\n\nvar m = map[int]int{foo: 1}\n", true),
            (go, "package p\n\nvar m = []T{{foo: 1}}\n", false),
            // Text that does not parse reads nothing.
            (ts, "export const = [foo;\n", false),
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter(|(lang, src, want)| reads(*lang, src, None, "foo") != *want)
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
        // No rules for other languages: nothing found.
        let rust = Language::from_path(std::path::Path::new("f.rs")).unwrap();
        assert!(!reads(rust, "fn f() -> i32 { foo }\n", None, "foo"));
    }
}
