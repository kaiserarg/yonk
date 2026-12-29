//! Local receivers of a known class (beads yonk-88k3 and yonk-l55j).
//!
//! `inst.m` where `inst` is a `const` of the same lexical block holding a new
//! instance of a top-level class `C`, declared or value-imported by the file,
//! calls `C`'s `m` (or, as for `this.m`, one of its lineage's), not every
//! reached class's `m`:
//!
//! ```js
//! static fromObject(obj) {
//!   const inst = new DateTime(obj);    // or DateTime.make(obj)
//!   return inst.toISO();               // DateTime.toISO, never Duration.toISO
//! }
//! ```
//!
//! The value is `new C(...)`, or `C.m(...)` where `m` is a plain static
//! method of a class declared in this file whose every `return` is `new
//! C(...)` or `new this(...)`. A return may also call another such
//! factory via `C.other(...)`, transitively up to eight methods without cycles.
//! An imported factory keeps its plain mention:
//! only the class's own source can establish that factory's return value.
//! Anything that may bind `inst` or `C` to something else in the function
//! (a parameter, an inner declaration, a destructuring, any use this module
//! does not know) keeps the plain mention, which only widens. For an import,
//! every use in the program outside import statements must also be a plain
//! read, catching shadowing in top-level blocks and re-exports.
//!
//! The value may also be a call of a same-file helper (bead yonk-dywjv): a
//! top-level function, or `const` function, that is only ever called and
//! whose every `return` is one of the values above, all of one class. Its
//! calls are receivers themselves:
//!
//! ```js
//! const dtMaker = () => DateTime.fromMillis(0);
//! const dt = dtMaker(); dt.toISO();    // DateTime.toISO
//! dtMaker().toISO();                   // DateTime.toISO
//! ```
//!
//! A helper returning an *imported* class's static factory keeps the plain
//! mention, for the reason above; one returning `new C()` of an import
//! resolves.
//!
//! Residual risk, accepted, as for `this.m`: an instance property holding
//! a function of another class (`this.m = other.m` in the constructor), or
//! another file monkeypatching `C.prototype`.

use crate::parse::{named_children, text};
use std::collections::BTreeMap;
use tree_sitter::Node;

/// For each `const` declaration in `decls` of a local receiver of a class
/// in `classes` (top-level class declarations of the file) or named in
/// `imported` (local names of value imports), push `(class, start byte of
/// name)` for every `name` of an `inst.name` in its declaration's block to `out`.
/// So too for every `helper().name` of a same-file helper (see [`helpers`]).
pub(super) fn scan<'s>(
    root: Node,
    decls: &[Node],
    classes: &[Node],
    imported: &[&str],
    keys: &super::LiteralCalls,
    src: &'s str,
    out: &mut Vec<(&'s str, usize)>,
) {
    let mut checked = BTreeMap::new();
    let helpers = helpers(root, classes, imported, keys, src, &mut checked);
    for (name, (class_name, _)) in &helpers {
        for id in keys.uses.get(*name).into_iter().flatten() {
            let Some(call) = id.parent().filter(|p| p.kind() == "call_expression") else {
                continue;
            };
            let object = super::unwrapped(call);
            let property = object
                .parent()
                .filter(|p| {
                    p.kind() == "member_expression"
                        && p.child_by_field_name("object") == Some(object)
                })
                .and_then(|p| p.child_by_field_name("property"))
                .filter(|p| p.kind() == "property_identifier");
            if let Some(property) = property {
                out.push((class_name, property.start_byte()));
            }
        }
    }
    for decl in decls {
        if decl.child(0).map(|c| c.kind()) != Some("const") {
            continue;
        }
        let Some(function) = enclosing_function(*decl) else {
            continue;
        };
        // A `const` is visible only in its lexical block and its descendants.
        // Loop initializers, switch clauses and other declaration contexts
        // have different scoping rules: leave those mentions broad.
        let Some(scope) = decl.parent().filter(|p| p.kind() == "statement_block") else {
            continue;
        };
        for d in named_children(*decl) {
            if d.kind() != "variable_declarator" {
                continue;
            }
            let (Some(name), Some(value)) = (
                d.child_by_field_name("name"),
                d.child_by_field_name("value"),
            ) else {
                continue;
            };
            if name.kind() != "identifier" {
                continue;
            }
            let made = instance_of(value, classes, imported, src).or_else(|| {
                let callee = (value.kind() == "call_expression")
                    .then(|| value.child_by_field_name("function"))
                    .flatten()
                    .filter(|c| c.kind() == "identifier")?;
                helpers.get(text(callee, src)).copied()
            });
            let Some((class_name, is_imported)) = made else {
                continue;
            };
            // Imported constructors cannot be checked here. Retain the
            // function-wide shadowing guard for those receivers.
            let binding_scope = if is_imported { function } else { scope };
            let receiver = text(name, src);
            if !only_used(outermost_function(function), class_name, None, src)
                || !only_used(binding_scope, receiver, Some(name), src)
            {
                continue;
            }
            if !makes_instance(root, (class_name, is_imported), classes, src, &mut checked) {
                continue;
            }
            let mut stack = vec![scope];
            while let Some(n) = stack.pop() {
                if n.kind() == "member_expression" {
                    let object = n.child_by_field_name("object");
                    let property = n
                        .child_by_field_name("property")
                        .filter(|p| p.kind() == "property_identifier");
                    if let (Some(o), Some(p)) = (object, property) {
                        if o.kind() == "identifier" && text(o, src) == receiver {
                            out.push((class_name, p.start_byte()));
                        }
                    }
                }
                stack.extend(named_children(n));
            }
        }
    }
}

/// The answers of [`makes_instance`], each computed at most once.
type Checked<'s> = BTreeMap<(&'s str, bool), bool>;

/// Whether `new C()` makes a `C` as far as this file can tell: an imported
/// name is only read outside its import statements (the graph checks the
/// class itself), and a local class's constructors return no other object.
fn makes_instance<'s>(
    root: Node,
    class: (&'s str, bool),
    classes: &[Node],
    src: &'s str,
    checked: &mut Checked<'s>,
) -> bool {
    let (name, is_imported) = class;
    *checked.entry(class).or_insert_with(|| {
        if is_imported {
            only_used_outside_imports(root, name, src)
        } else {
            preserves_instance(name, classes, src)
        }
    })
}

/// The file's helpers that only ever return new instances of one class:
/// helper name -> (class, whether it is imported). A helper is a top-level
/// function declaration, or a function held by a top-level `const`.
fn helpers<'s>(
    root: Node,
    classes: &[Node],
    imported: &[&str],
    keys: &super::LiteralCalls,
    src: &'s str,
    checked: &mut Checked<'s>,
) -> BTreeMap<&'s str, (&'s str, bool)> {
    let mut out = BTreeMap::new();
    // An identifier that can't be decoded may shadow or reassign any helper.
    if !keys.identifiers_complete {
        return out;
    }
    for stmt in named_children(root) {
        let decl = match stmt.kind() {
            "export_statement" => stmt.child_by_field_name("declaration"),
            _ => Some(stmt),
        };
        let Some(decl) = decl else { continue };
        let functions = match decl.kind() {
            "function_declaration" => vec![(decl.child_by_field_name("name"), Some(decl))],
            "lexical_declaration" if decl.child(0).is_some_and(|c| c.kind() == "const") => {
                named_children(decl)
                    .into_iter()
                    .map(|d| {
                        let value = d.child_by_field_name("value").filter(|v| {
                            matches!(
                                v.kind(),
                                "arrow_function" | "function_expression" | "function"
                            )
                        });
                        (d.child_by_field_name("name"), value)
                    })
                    .collect()
            }
            _ => continue,
        };
        for (name, function) in functions {
            let (Some(name), Some(function)) = (name, function) else {
                continue;
            };
            if name.kind() != "identifier"
                || text(name, src).contains('\\')
                || super::has_child(function, "async")
                || !only_called(name, keys, src)
            {
                continue;
            }
            let Some(class) = returned_class(root, function, classes, imported, src) else {
                continue;
            };
            if makes_instance(root, class, classes, src, checked) {
                out.insert(text(name, src), class);
            }
        }
    }
    out
}

/// Whether every use in the file of the function declared as `name`, other
/// than `name` itself, calls it. This rules out a reassignment, a second
/// declaration or a shadowing one, and handing the function to other code.
fn only_called(name: Node, keys: &super::LiteralCalls, src: &str) -> bool {
    keys.uses
        .get(text(name, src))
        .into_iter()
        .flatten()
        .all(|id| {
            *id == name
                || id.kind() == "identifier"
                    && id.parent().is_some_and(|p| {
                        p.kind() == "call_expression"
                            && p.child_by_field_name("function") == Some(*id)
                    })
        })
}

/// The one class (and whether it is imported) that every return of
/// `function` makes a new instance of. `None` if any return may be
/// something else, or there is none.
fn returned_class<'s>(
    root: Node,
    function: Node,
    classes: &[Node],
    imported: &[&str],
    src: &'s str,
) -> Option<(&'s str, bool)> {
    let body = function.child_by_field_name("body")?;
    let mut values = Vec::new();
    if body.kind() == "statement_block" {
        let mut stack = named_children(body);
        while let Some(n) = stack.pop() {
            if is_function(n) || n.kind().contains("class") {
                continue;
            }
            if n.kind() == "return_statement" {
                // A bare `return` gives `undefined`.
                values.push(
                    named_children(n)
                        .into_iter()
                        .find(|c| c.kind() != "comment")?,
                );
            }
            stack.extend(named_children(n));
        }
    } else {
        values.push(body);
    }
    let mut found = None;
    for value in values {
        let value = super::inner_expression(value);
        let class = instance_of(value, classes, imported, src)?;
        if found.is_some_and(|f| f != class) {
            return None;
        }
        found = Some(class);
        // `C.m()` calls the factory in the class body only while nothing
        // in the file can replace `C.m`.
        if value.kind() == "call_expression" {
            let method = value
                .child_by_field_name("function")?
                .child_by_field_name("property")?;
            super::static_method(root, class.0, text(method, src), src)?;
        }
    }
    // A parameter or local of the helper may shadow the class.
    found.filter(|(name, _)| only_used(function, name, None, src))
}

/// Both direct construction and factories can produce an unrelated object
/// through an explicit return in the constructor or a call to super().
pub(super) fn preserves_instance<'s>(mut name: &'s str, classes: &[Node], src: &'s str) -> bool {
    // Bound the walk even for cyclic heritage.
    for _ in 0..classes.len() {
        let Some(class) = classes.iter().find(|c| {
            c.child_by_field_name("name")
                .is_some_and(|n| text(n, src) == name)
        }) else {
            return false;
        };
        let Some(body) = class.child_by_field_name("body") else {
            return false;
        };
        for method in named_children(body) {
            if method.kind() != "method_definition" {
                continue;
            }
            let Some(key) = method.child_by_field_name("name") else {
                return false;
            };
            if key.kind() != "string" && text(key, src) != "constructor" {
                continue;
            }
            let Some(code) = method.child_by_field_name("body") else {
                return false;
            };
            let mut stack = named_children(code);
            while let Some(n) = stack.pop() {
                if is_function(n) || n.kind().contains("class") {
                    continue;
                }
                if n.kind() == "return_statement"
                    && named_children(n)
                        .iter()
                        .any(|v| !matches!(v.kind(), "comment" | "this"))
                {
                    return false;
                }
                stack.extend(named_children(n));
            }
        }
        match super::extends(*class).as_slice() {
            [] => return true,
            [base] if base.kind() == "identifier" => name = text(*base, src),
            _ => return false,
        }
    }
    false
}

/// The class name that `value` makes a new instance of, and whether it was
/// imported: `new C(...)`, or `C.m(...)` with `m` a factory of a class `C`
/// declared in this file. A local class wins over an import of the same name.
pub(super) fn instance_of<'s>(
    value: Node,
    classes: &[Node],
    imported: &[&str],
    src: &'s str,
) -> Option<(&'s str, bool)> {
    let class_named = |id: Node| {
        if id.kind() != "identifier" {
            return None;
        }
        classes.iter().find_map(|c| {
            c.child_by_field_name("name")
                .filter(|n| text(*n, src) == text(id, src))
        })
    };
    match value.kind() {
        "new_expression" => {
            let id = value.child_by_field_name("constructor")?;
            if let Some(name) = class_named(id) {
                return Some((text(name, src), false));
            }
            if id.kind() != "identifier" {
                return None;
            }
            let name = text(id, src);
            imported.contains(&name).then_some((name, true))
        }
        "call_expression" => {
            let callee = value.child_by_field_name("function")?;
            if callee.kind() != "member_expression" {
                return None;
            }
            let name = class_named(callee.child_by_field_name("object")?)?;
            let method = callee
                .child_by_field_name("property")
                .filter(|p| p.kind() == "property_identifier")?;
            let class = classes
                .iter()
                .find(|c| c.child_by_field_name("name") == Some(name))?;
            factory(*class, text(method, src), src).then(|| (text(name, src), false))
        }
        _ => None,
    }
}

const MAX_FACTORY_DEPTH: usize = 8;

/// Whether every explicit return of this static method constructs a class instance.
fn factory(class: Node, method: &str, src: &str) -> bool {
    factory_in(class, method, src, &mut vec![method], &mut BTreeMap::new())
}

fn factory_in<'s>(
    class: Node,
    method: &'s str,
    src: &'s str,
    path: &mut Vec<&'s str>,
    memo: &mut BTreeMap<(&'s str, usize), bool>,
) -> bool {
    let Some(name) = class.child_by_field_name("name").map(|n| text(n, src)) else {
        return false;
    };
    let Some(body) = class.child_by_field_name("body") else {
        return false;
    };
    let mut defs = named_children(body).into_iter().filter(|m| {
        m.kind() == "method_definition"
            && m.child_by_field_name("name")
                .is_some_and(|n| n.kind() == "property_identifier" && text(n, src) == method)
    });
    let (Some(def), None) = (defs.next(), defs.next()) else {
        return false;
    };
    let mut cursor = def.walk();
    let tokens: Vec<&str> = def.children(&mut cursor).map(|c| c.kind()).collect();
    // `async` returns a promise, `*` an iterator, `get` a property's value.
    if !tokens.contains(&"static")
        || tokens
            .iter()
            .any(|k| matches!(*k, "async" | "*" | "get" | "set"))
    {
        return false;
    }
    let Some(code) = def.child_by_field_name("body") else {
        return false;
    };
    if !only_used(def, name, None, src) {
        return false;
    }
    let mut returns = 0;
    let mut stack = named_children(code);
    while let Some(n) = stack.pop() {
        if is_function(n) || n.kind().contains("class") {
            continue;
        }
        if n.kind() == "return_statement" {
            let Some(value) = n.named_child(0) else {
                return false;
            };
            match value.kind() {
                "new_expression"
                    if value.child_by_field_name("constructor").is_some_and(|c| {
                        c.kind() == "this" || (c.kind() == "identifier" && text(c, src) == name)
                    }) => {}
                "call_expression" => {
                    let Some(other) = static_call(value, name, src) else {
                        return false;
                    };
                    if path.len() >= MAX_FACTORY_DEPTH || path.contains(&other) {
                        return false;
                    }
                    // A shared suffix may fit the depth limit on only one branch.
                    let key = (other, path.len());
                    let valid = if let Some(&cached) = memo.get(&key) {
                        cached
                    } else {
                        path.push(other);
                        let result = factory_in(class, other, src, path, memo);
                        path.pop();
                        memo.insert(key, result);
                        result
                    };
                    if !valid {
                        return false;
                    }
                }
                _ => return false,
            }
            returns += 1;
        }
        stack.extend(named_children(n));
    }
    returns > 0
}

fn static_call<'s>(call: Node, name: &str, src: &'s str) -> Option<&'s str> {
    let member = call.child_by_field_name("function")?;
    if member.kind() != "member_expression" {
        return None;
    }
    let object = member.child_by_field_name("object")?;
    if object.kind() != "identifier" || text(object, src) != name {
        return None;
    }
    let property = member.child_by_field_name("property")?;
    (property.kind() == "property_identifier").then(|| text(property, src))
}

fn is_function(n: Node) -> bool {
    matches!(
        n.kind(),
        "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
    )
}

/// The innermost function holding `n`.
fn enclosing_function(n: Node) -> Option<Node> {
    let mut p = n.parent();
    while let Some(f) = p {
        if is_function(f) {
            return Some(f);
        }
        p = f.parent();
    }
    None
}

/// The outermost function holding `f` (itself a function) below the
/// program or a class body: where a name binding `C` could hide the
/// top-level class.
fn outermost_function(f: Node) -> Node {
    let mut top = f;
    let mut p = f.parent();
    while let Some(n) = p {
        if matches!(n.kind(), "program" | "class_body") {
            break;
        }
        if is_function(n) {
            top = n;
        }
        p = n.parent();
    }
    top
}

/// Whether every use of an imported `name` in the program is a plain read.
/// The import statements themselves bind it and do not count as uses.
pub(super) fn only_used_outside_imports(root: Node, name: &str, src: &str) -> bool {
    only_used_impl(root, name, None, src, true)
}

/// Whether every identifier `name` in `scope` other than `decl` is a plain
/// read of the variable: no parameter, declaration or destructuring that
/// could bind the name to something else.
pub(super) fn only_used(scope: Node, name: &str, decl: Option<Node>, src: &str) -> bool {
    only_used_impl(scope, name, decl, src, false)
}

fn only_used_impl(
    scope: Node,
    name: &str,
    decl: Option<Node>,
    src: &str,
    skip_imports: bool,
) -> bool {
    let mut stack = vec![scope];
    while let Some(n) = stack.pop() {
        if skip_imports && n.kind() == "import_statement" {
            continue;
        }
        match n.kind() {
            "identifier" if Some(n) != decl && text(n, src) == name => {
                if !read(n) {
                    return false;
                }
            }
            "shorthand_property_identifier_pattern" if text(n, src) == name => return false,
            // TypeScript names a class with a type identifier.
            "type_identifier"
                if text(n, src) == name
                    && n.parent()
                        .is_some_and(|p| p.child_by_field_name("name") == Some(n)) =>
            {
                return false
            }
            _ => stack.extend(named_children(n)),
        }
    }
    true
}

/// Whether identifier `id` sits where only an expression goes.
fn read(id: Node) -> bool {
    let Some(p) = id.parent() else {
        return false;
    };
    let is = |field: &str| p.child_by_field_name(field) == Some(id);
    match p.kind() {
        "member_expression" | "subscript_expression" => is("object"),
        "new_expression" => is("constructor"),
        "call_expression" => is("function"),
        "variable_declarator" => is("value"),
        "assignment_expression" | "augmented_assignment_expression" => is("right"),
        "pair" => is("value"),
        "arguments"
        | "binary_expression"
        | "unary_expression"
        | "template_substitution"
        | "return_statement"
        | "expression_statement"
        | "parenthesized_expression"
        | "ternary_expression"
        | "array"
        | "spread_element"
        | "await_expression"
        | "as_expression"
        | "satisfies_expression"
        | "non_null_expression"
        | "sequence_expression" => true,
        _ => false,
    }
}
