//! Local receivers of a known class (bead yonk-88k3).
//!
//! `inst.m` where `inst` is a `const` of the same function holding a new
//! instance of a top-level class `C` of the file calls `C`'s `m` (or, as
//! for `this.m`, one of its lineage's), not every reached class's `m`:
//!
//! ```js
//! static fromObject(obj) {
//!   const inst = new DateTime(obj);    // or DateTime.make(obj)
//!   return inst.toISO();               // DateTime.toISO, never Duration.toISO
//! }
//! ```
//!
//! The value is `new C(...)`, or `C.m(...)` where `m` is a plain static
//! method of `C` whose every `return` is `new C(...)` or `new this(...)`.
//! Anything that may bind `inst` or `C` to something else in the function
//! (a parameter, an inner declaration, a destructuring, any use this module
//! does not know) keeps the plain mention, which only widens.
//!
//! Residual risk, accepted, as for `this.m`: an instance property holding
//! a function of another class (`this.m = other.m` in the constructor).

use crate::parse::{named_children, text};
use tree_sitter::Node;

/// For each `const` declaration in `decls` of a local receiver of a class
/// in `classes` (top-level class declarations of the file), push `(class,
/// start byte of name)` for every `name` of an `inst.name` in its function
/// to `out`.
pub(super) fn scan<'s>(
    decls: &[Node],
    classes: &[Node],
    src: &'s str,
    out: &mut Vec<(&'s str, usize)>,
) {
    for decl in decls {
        if decl.child(0).map(|c| c.kind()) != Some("const") {
            continue;
        }
        let Some(scope) = enclosing_function(*decl) else {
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
            let Some(class) = instance_of(value, classes, src) else {
                continue;
            };
            let class_name = text(class, src);
            let receiver = text(name, src);
            if !only_used(outermost_function(scope), class_name, None, src)
                || !only_used(scope, receiver, Some(name), src)
            {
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

/// The name node of the class in `classes` that `value` makes a new
/// instance of: `new C(...)`, or `C.m(...)` with `m` a factory of `C`.
fn instance_of<'t>(value: Node<'t>, classes: &[Node<'t>], src: &str) -> Option<Node<'t>> {
    let class_named = |id: Node| -> Option<Node<'t>> {
        if id.kind() != "identifier" {
            return None;
        }
        classes.iter().find_map(|c| {
            c.child_by_field_name("name")
                .filter(|n| text(*n, src) == text(id, src))
        })
    };
    match value.kind() {
        "new_expression" => class_named(value.child_by_field_name("constructor")?),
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
            factory(*class, text(method, src), src).then_some(name)
        }
        _ => None,
    }
}

/// Whether `class` has a plain static method `method` whose every `return`
/// (at least one) is `new C(...)` or `new this(...)`, `C` being `class`.
fn factory(class: Node, method: &str, src: &str) -> bool {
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
            let made = named_children(n).first().is_some_and(|v| {
                v.kind() == "new_expression"
                    && v.child_by_field_name("constructor").is_some_and(|c| {
                        c.kind() == "this" || (c.kind() == "identifier" && text(c, src) == name)
                    })
            });
            if !made {
                return false;
            }
            returns += 1;
        }
        stack.extend(named_children(n));
    }
    returns > 0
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

/// Whether every identifier `name` in `scope` other than `decl` is a plain
/// read of the variable: no parameter, declaration or destructuring that
/// could bind the name to something else.
fn only_used(scope: Node, name: &str, decl: Option<Node>, src: &str) -> bool {
    let mut stack = vec![scope];
    while let Some(n) = stack.pop() {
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
