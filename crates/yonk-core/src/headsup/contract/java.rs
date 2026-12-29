//! Java contracts (bead yonk-bro7).
//!
//! - A method or constructor: its parameters by type only, since Java
//!   callers pass arguments by position (`final` and annotations on a
//!   parameter dropped; varargs kept), its type parameters, and its return:
//!   the return type together with its `throws` clause (a new checked
//!   exception breaks callers like a new return type). Overloads are
//!   numbered by the tiler (`get`, `get#2`) and compared as a group.
//! - Classes, records and interfaces also track their type parameters.
//! - A class: its non-private fields, keyed by `static`, type and name. A
//!   field is never required: a constructor, not the caller, sets it.
//! - A record: its components, all required (the canonical constructor
//!   takes them all), and its non-private fields like a class.
//! - An interface: its methods, keyed by name, parameter types and return,
//!   required unless `default` or `static` (every implementation must
//!   provide them), and its constants. A changed abstract method is so
//!   reported on the interface (implementations break) and on the method
//!   itself (callers break).
//! - An enum: its constants, none required (adding one breaks no caller),
//!   and its non-private fields.
//! - An annotation type: its elements, required when they have no
//!   `default`.
//!
//! Visibility: `public` above `protected` above package-private above
//! `private`. Members of an interface or annotation type are public unless
//! `private`.

use tree_sitter::Node;

use super::{head, named_children, push, squash, text, tokens, Contract, Field, Shape};

const PUBLIC: u8 = 3;
const PROTECTED: u8 = 2;
const PACKAGE: u8 = 1;
const PRIVATE: u8 = 0;

/// What a declaration sits in: decides its default visibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    TopLevel,
    /// A class, enum or record body.
    Class,
    /// An interface or annotation type body: public by default.
    Interface,
}

/// One declaration of a file or of a type body.
pub(super) fn decl(node: Node, src: &str, scope: Scope, out: &mut Vec<Contract>) {
    let exposure = visibility(node, scope);
    let Some(name) = node.child_by_field_name("name") else {
        return;
    };
    let body = node.child_by_field_name("body");
    match node.kind() {
        "method_declaration" | "constructor_declaration" | "compact_constructor_declaration" => {
            let h = head(node, body, src);
            push(out, name, src, h, exposure, callable(node, src));
        }
        "class_declaration" | "record_declaration" | "enum_declaration" => {
            let h = head(node, body, src);
            let mut fields = Vec::new();
            if let Some(ps) = node.child_by_field_name("parameters") {
                // Record components.
                for p in named_children(ps) {
                    let Some(n) = p.child_by_field_name("name") else {
                        continue;
                    };
                    let n = text(n, src);
                    fields.push(Field {
                        name: n.to_string(),
                        key: format!("{} {n}", param_type(p, src)),
                        shown: squash(text(p, src)),
                        required: true,
                    });
                }
            }
            for m in body.map(named_children).unwrap_or_default() {
                member(m, src, Scope::Class, &mut fields, out);
            }
            push(out, name, src, h, exposure, Shape::Fields(fields));
            if let Some(c) = out.last_mut() {
                c.positional = node.kind() == "record_declaration";
                c.generics = node
                    .child_by_field_name("type_parameters")
                    .map(|tp| tokens(tp, src));
            }
        }
        "interface_declaration" | "annotation_type_declaration" => {
            let h = head(node, body, src);
            let mut fields = Vec::new();
            for m in body.map(named_children).unwrap_or_default() {
                member(m, src, Scope::Interface, &mut fields, out);
            }
            push(out, name, src, h, exposure, Shape::Fields(fields));
            if let Some(c) = out.last_mut() {
                c.generics = node
                    .child_by_field_name("type_parameters")
                    .map(|tp| tokens(tp, src));
            }
        }
        _ => {}
    }
}

/// One member of a type body: fields go to `fields`, every declaration
/// with a name to `out`.
fn member(m: Node, src: &str, scope: Scope, fields: &mut Vec<Field>, out: &mut Vec<Contract>) {
    match m.kind() {
        // An enum's `; members` part: a class body of its own.
        "enum_body_declarations" => {
            for d in named_children(m) {
                member(d, src, scope, fields, out);
            }
        }
        "enum_constant" => {
            if let Some(n) = m.child_by_field_name("name") {
                let n = text(n, src);
                fields.push(Field {
                    name: n.to_string(),
                    key: n.to_string(),
                    shown: n.to_string(),
                    required: false,
                });
            }
        }
        "field_declaration" | "constant_declaration" => {
            if visibility(m, scope) == PRIVATE {
                return;
            }
            let ty = m
                .child_by_field_name("type")
                .map_or_else(String::new, |t| tokens(t, src));
            let fixed = if modifier(m, "static") { "static " } else { "" };
            let mut c = m.walk();
            let declarators: Vec<Node> = m.children_by_field_name("declarator", &mut c).collect();
            for d in declarators {
                let Some(n) = d.child_by_field_name("name") else {
                    continue;
                };
                let n = text(n, src);
                let dims = d
                    .child_by_field_name("dimensions")
                    .map_or_else(String::new, |x| format!(" {}", tokens(x, src)));
                fields.push(Field {
                    name: n.to_string(),
                    key: format!("{fixed}{ty}{dims} {n}"),
                    shown: format!("{fixed}{} {n}{dims}", squash(&ty)),
                    required: false,
                });
            }
        }
        "annotation_type_element_declaration" => {
            let Some(n) = m.child_by_field_name("name") else {
                return;
            };
            let n = text(n, src);
            let ty = m
                .child_by_field_name("type")
                .map_or_else(String::new, |t| tokens(t, src));
            fields.push(Field {
                name: n.to_string(),
                key: format!("{ty} {n}"),
                shown: head(m, m.child_by_field_name("value"), src),
                required: m.child_by_field_name("value").is_none(),
            });
        }
        "method_declaration" if scope == Scope::Interface => {
            if visibility(m, scope) != PRIVATE {
                if let (Some(n), Shape::Callable { params, ret }) =
                    (m.child_by_field_name("name"), callable(m, src))
                {
                    // Named with its parameter types, so overloads differ.
                    let name = format!("{}({})", text(n, src), params.join(", "));
                    fields.push(Field {
                        key: format!("{name} {}", ret.unwrap_or_default()),
                        name,
                        shown: head(m, m.child_by_field_name("body"), src),
                        required: m.child_by_field_name("body").is_none() && !modifier(m, "static"),
                    });
                }
            }
            decl(m, src, scope, out);
        }
        _ => decl(m, src, scope, out),
    }
}

/// The node's `modifiers` child, if any.
fn modifiers(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let m = node.children(&mut c).find(|ch| ch.kind() == "modifiers");
    m
}

/// Whether the declaration has the keyword modifier `word` (`static`).
fn modifier(node: Node, word: &str) -> bool {
    modifiers(node).is_some_and(|m| {
        let mut c = m.walk();
        let found = m.children(&mut c).any(|ch| ch.kind() == word);
        found
    })
}

fn visibility(node: Node, scope: Scope) -> u8 {
    if modifier(node, "public") {
        PUBLIC
    } else if modifier(node, "protected") {
        PROTECTED
    } else if modifier(node, "private") {
        PRIVATE
    } else if scope == Scope::Interface {
        PUBLIC
    } else {
        PACKAGE
    }
}

/// A parameter's type: everything but its modifiers, annotations and name.
fn param_type(p: Node, src: &str) -> String {
    let name = p.child_by_field_name("name");
    let mut parts = Vec::new();
    let mut c = p.walk();
    for ch in p.children(&mut c) {
        if Some(ch) == name
            || matches!(
                ch.kind(),
                "modifiers" | "annotation" | "marker_annotation" | "line_comment" | "block_comment"
            )
        {
            continue;
        }
        if ch.kind() == "variable_declarator" {
            // `String... names`: keep the declarator's dimensions only.
            if let Some(d) = ch.child_by_field_name("dimensions") {
                parts.push(tokens(d, src));
            }
            continue;
        }
        parts.push(tokens(ch, src));
    }
    parts.join(" ")
}

/// Parameters (by type) and return (with `throws`) of a method or
/// constructor.
fn callable(f: Node, src: &str) -> Shape {
    let mut params = Vec::new();
    if let Some(tp) = f.child_by_field_name("type_parameters") {
        params.push(tokens(tp, src));
    }
    if let Some(ps) = f.child_by_field_name("parameters") {
        for p in named_children(ps) {
            params.push(param_type(p, src));
        }
    }
    let ty = f.child_by_field_name("type").map(|t| {
        let dims = f
            .child_by_field_name("dimensions")
            .map_or_else(String::new, |d| format!(" {}", tokens(d, src)));
        format!("{}{dims}", tokens(t, src))
    });
    let mut c = f.walk();
    let throws = f
        .children(&mut c)
        .find(|ch| ch.kind() == "throws")
        .map(|t| tokens(t, src));
    let ret = match (ty, throws) {
        (None, None) => None,
        (Some(t), None) => Some(t),
        (None, Some(th)) => Some(th),
        (Some(t), Some(th)) => Some(format!("{t} {th}")),
    };
    Shape::Callable { params, ret }
}

#[cfg(test)]
mod tests {
    use crate::headsup::contract::{contract_changes, ContractKind, ContractKind::*};

    type Case = (
        &'static str,
        &'static str,
        &'static str,
        &'static [(&'static str, ContractKind)],
    );

    fn class(body: &str) -> String {
        format!("package p;\n\npublic class A {{\n{body}}}\n")
    }

    /// (case, class body in base, class body in tip, expected changes)
    const CLASS_CASES: &[Case] = &[
        (
            "param added",
            "    public int f(int a) {\n        return a;\n    }\n",
            "    public int f(int a, int b) {\n        return a;\n    }\n",
            &[("A.f", Params)],
        ),
        (
            "param retyped",
            "    public void f(int a) {}\n",
            "    public void f(long a) {}\n",
            &[("A.f", Params)],
        ),
        (
            "param renamed or made final is no change",
            "    public int f(int a) {\n        return a;\n    }\n",
            "    public int f(final int b) {\n        return b;\n    }\n",
            &[],
        ),
        (
            "varargs",
            "    public void f(String a) {}\n",
            "    public void f(String... a) {}\n",
            &[("A.f", Params)],
        ),
        (
            "return type",
            "    public int f() {\n        return 1;\n    }\n",
            "    public long f() {\n        return 1;\n    }\n",
            &[("A.f", ReturnType)],
        ),
        (
            "throws added",
            "    public void f() {}\n",
            "    public void f() throws IOException {}\n",
            &[("A.f", ReturnType)],
        ),
        (
            "constructor param added",
            "    public A(int x) {}\n",
            "    public A(int x, int y) {}\n",
            &[("A.A", Params)],
        ),
        (
            "overload changed",
            "    public void f(int a) {}\n    public void f(String a) {}\n",
            "    public void f(int a) {}\n    public void f(String a, int b) {}\n",
            &[("A.f", Params)],
        ),
        (
            "public field retyped",
            "    public int x;\n",
            "    public long x;\n",
            &[("A", Fields)],
        ),
        (
            "public field removed",
            "    public int x;\n    public int y;\n",
            "    public int x;\n",
            &[("A", Fields)],
        ),
        (
            "field added is no change",
            "    public int x;\n",
            "    public int x;\n    public int y;\n",
            &[],
        ),
        (
            "private field is not seen",
            "    private int x;\n",
            "    private long x;\n",
            &[],
        ),
        (
            "method made private",
            "    public void f() {}\n",
            "    private void f() {}\n",
            &[("A.f", Visibility)],
        ),
        (
            "public to package-private",
            "    public void f() {}\n",
            "    void f() {}\n",
            &[("A.f", Visibility)],
        ),
        (
            "removed",
            "    public int a() {\n        return 1;\n    }\n\n    public String gone() {\n        return \"unique body\";\n    }\n",
            "    public int a() {\n        return 1;\n    }\n",
            &[("A.gone", Removed)],
        ),
        (
            "body only",
            "    public int f(int a) {\n        return a;\n    }\n",
            "    public int f(int a) {\n        int b = a * 2;\n        return b;\n    }\n",
            &[],
        ),
        (
            "comments and formatting only",
            "    public int f(int a, String b) {\n        return a;\n    }\n",
            "    /** Docs. */\n    public int f(\n        int a, // the a\n        String b) {\n        return a;\n    }\n",
            &[],
        ),
    ];

    /// (case, whole base file, whole tip file, expected changes)
    const FILE_CASES: &[Case] = &[
        (
            "class parameter",
            "class Box<T> {}\n",
            "class Box<T, U> {}\n",
            &[("Box", Params)],
        ),
        (
            "interface bound",
            "interface I<T> {}\n",
            "interface I<T extends Number> {}\n",
            &[("I", Params)],
        ),
        (
            "record parameter",
            "record P<T>(T x) {}\n",
            "record P<T, U>(T x) {}\n",
            &[("P", Params)],
        ),
        (
            "generic formatting",
            "class Box<T,U> {}\n",
            "class Box< T /*x*/, U > {}\n",
            &[],
        ),
        (
            "interface abstract method added",
            "interface I {\n    int f(int a);\n}\n",
            "interface I {\n    int f(int a);\n    void g();\n}\n",
            &[("I", Fields)],
        ),
        (
            "interface default method added",
            "interface I {\n    int f(int a);\n}\n",
            "interface I {\n    int f(int a);\n    default void g() {}\n}\n",
            &[],
        ),
        (
            "interface method retyped",
            "interface I {\n    int f(int a);\n}\n",
            "interface I {\n    int f(long a);\n}\n",
            &[("I", Fields), ("I.f", Params)],
        ),
        (
            "record component added",
            "public record R(int a) {\n}\n",
            "public record R(int a, String b) {\n}\n",
            &[("R", Fields)],
        ),
        (
            "enum constant removed",
            "public enum E {\n    ONE,\n    TWO,\n}\n",
            "public enum E {\n    ONE,\n}\n",
            &[("E", Fields)],
        ),
        (
            "enum constant added is no change",
            "public enum E {\n    ONE,\n}\n",
            "public enum E {\n    ONE,\n    TWO,\n}\n",
            &[],
        ),
        (
            "annotation element without default added",
            "public @interface Tag {\n    String value();\n}\n",
            "public @interface Tag {\n    String value();\n    int level();\n}\n",
            &[("Tag", Fields)],
        ),
        (
            "class made package-private",
            "public class A {\n}\n",
            "class A {\n}\n",
            &[("A", Visibility)],
        ),
        (
            "nested class method",
            "public class A {\n    public static class B {\n        public void m(int a) {}\n    }\n}\n",
            "public class A {\n    public static class B {\n        public void m() {}\n    }\n}\n",
            &[("A.B.m", Params)],
        ),
    ];

    fn kinds(base: &str, tip: &str) -> Vec<(String, ContractKind)> {
        contract_changes("A.java", base, tip, None)
            .unwrap_or_else(|e| match e {})
            .into_iter()
            .map(|c| (c.entity, c.kind))
            .collect()
    }

    #[test]
    fn java() {
        let mut failed = Vec::new();
        let all = CLASS_CASES
            .iter()
            .map(|(n, b, t, e)| (*n, class(b), class(t), *e))
            .chain(
                FILE_CASES
                    .iter()
                    .map(|(n, b, t, e)| (*n, b.to_string(), t.to_string(), *e)),
            );
        for (name, base, tip, expected) in all {
            let got = kinds(&base, &tip);
            let want: Vec<(String, ContractKind)> =
                expected.iter().map(|(n, k)| (n.to_string(), *k)).collect();
            if got != want {
                failed.push(format!("{name}: got {got:?}, want {want:?}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn signatures() {
        let got = contract_changes(
            "A.java",
            &class("    public int x;\n\n    public int f(\n        int a) {\n        return a;\n    }\n"),
            &class("    public long x;\n\n    public int f(\n        int a, int b) {\n        return a;\n    }\n"),
            None,
        )
        .unwrap_or_else(|e| match e {});
        let sigs: Vec<(Option<&str>, Option<&str>)> = got
            .iter()
            .map(|c| (c.before.as_deref(), c.after.as_deref()))
            .collect();
        assert_eq!(
            sigs,
            [
                (
                    Some("public class A { int x }"),
                    Some("public class A { long x }")
                ),
                (
                    Some("public int f( int a)"),
                    Some("public int f( int a, int b)")
                ),
            ]
        );
    }

    #[test]
    fn syntax_error_gives_nothing() {
        for (base, tip) in [
            (
                "class A { void f(int a) {} }\n",
                "class A { void f(int a {} }\n",
            ),
            ("class A { void f(int a {} }\n", "class A { void f() {} }\n"),
            ("\u{0}\u{ffff}(((", "]]]"),
        ] {
            assert_eq!(contract_changes("A.java", base, tip, None), Ok(vec![]));
        }
    }
}
