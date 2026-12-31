//! The keys of a C# initializer for [`local_literal`](super): `{ A = 1 }` of an
//! object, `{ ["a"] = 1 }` and `{ { "a", 1 } }` of a collection, and the
//! members of a `with { A = 1 }` and a `new { A = 1 }`.
//!
//! C# doesn't compile a member twice. A `{ "a", 1 }` twice throws when it runs,
//! and of two `["a"] = 1` the last silently wins.
//!
//! Only constants and dotted names count as keys, as a call may give a new
//! value each time. They are compared by value, as in `local_cases_csharp`.
//!
//! Which `Add` a `{ "a", 1 }` calls can't be seen, so it counts as a key but
//! for the types in [`NO_KEYS`].

use super::super::doubled_members_csharp::{is_name, together, Tokens, WRAPS};
use super::super::local_cases_csharp::tokens;
use super::{value, Entry, Rules};
use crate::parse::named_children;
use std::collections::HashMap;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    open: &['{'],
    wraps: WRAPS,
    entries,
};

/// Collections whose `Add` takes a row, or many values for one key.
const NO_KEYS: [&str; 2] = ["TheoryData", "NameValueCollection"];

/// Whether a `{` of `text` holds two entries of an initializer, as far as its
/// tokens tell: if not, `text` is not parsed.
pub(super) fn may_repeat(text: &str) -> bool {
    // How many entries each open bracket holds. A unit can close brackets it
    // didn't open.
    let mut open = vec![0];
    let mut tokens = Tokens(text);
    let mut previous = "";
    let Some(mut token) = tokens.next() else {
        return true;
    };
    while !token.is_empty() {
        let Some(next) = tokens.next() else {
            return true;
        };
        let entry = matches!(previous, "{" | ",")
            && (matches!(token, "[" | "{")
                || (is_name(token) && matches!(next, "=" | "," | "}" | ".")));
        if entry {
            if let Some(count) = open.last_mut() {
                *count += 1;
                if *count > 1 {
                    return true;
                }
            }
        }
        match token {
            "(" | "[" | "{" => open.push(0),
            ")" | "]" | "}" if open.len() > 1 => {
                open.pop();
            }
            _ => {}
        }
        previous = token;
        token = next;
    }
    false
}

fn entries<'a>(node: Node, src: &'a str) -> Option<Vec<Entry<'a>>> {
    // What each entry sets, spelled the same for equal keys, and its node.
    let mut found: Vec<((&'static str, String), Node)> = Vec::new();
    match node.kind() {
        "initializer_expression" if is_keyed(node) => {
            let rows_have_keys = !has_rows(node, src);
            for entry in parts(node) {
                let key = match entry.kind() {
                    "assignment_expression" => entry.child_by_field_name("left"),
                    "initializer_expression" if rows_have_keys => {
                        let values = parts(entry);
                        values.first().copied().filter(|_| values.len() > 1)
                    }
                    _ => None,
                };
                let Some(key) = key else { continue };
                let sort = match (entry.kind(), key.kind()) {
                    ("assignment_expression", "identifier") => "member",
                    _ => "key",
                };
                found.extend(constant(key, src).map(|text| ((sort, text), key)));
            }
        }
        "with_expression" => {
            let set = parts(node)
                .into_iter()
                .filter(|n| n.kind() == "with_initializer");
            for name in set.filter_map(|n| parts(n).into_iter().next()) {
                found.extend(constant(name, src).map(|text| (("member", text), name)));
            }
        }
        "anonymous_object_creation_expression" => {
            for name in anonymous_members(node) {
                found.extend(constant(name, src).map(|text| (("member", text), name)));
            }
        }
        _ => return None,
    }
    // A key is named as the first of its spellings in the list.
    let mut spelled: HashMap<(&'static str, String), &'a str> = HashMap::new();
    let mut items = Vec::new();
    for (key, at) in found {
        let text = src.get(at.byte_range())?;
        let text = *spelled.entry(key.clone()).or_insert(text);
        items.push(((key.0, text), at.start_byte()));
    }
    let keys = together(node, src, items);
    Some(keys.into_iter().map(value).collect())
}

/// The names that a `new { A = 1, B, c.D }` gives its members.
fn anonymous_members(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let children: Vec<_> = node
        .children(&mut cursor)
        .filter(|n| !n.is_extra())
        .collect();
    let starts = children
        .windows(2)
        .filter(|pair| matches!(pair[0].kind(), "{" | ","))
        .map(|pair| pair[1]);
    starts
        .filter_map(|n| match n.kind() {
            "identifier" => Some(n),
            "member_access_expression" => n.child_by_field_name("name"),
            _ => None,
        })
        .collect()
}

fn parts(node: Node) -> Vec<Node> {
    let mut parts = named_children(node);
    parts.retain(|n| !n.is_extra());
    parts
}

/// Whether an initializer is that of an object or a collection, not of an
/// array, whose rows may start with equal values.
fn is_keyed(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        matches!(
            p.kind(),
            "object_creation_expression"
                | "implicit_object_creation_expression"
                | "assignment_expression"
        )
    })
}

/// Whether the collection that `initializer` fills is one of [`NO_KEYS`], as
/// far as the text names its type.
fn has_rows(initializer: Node, src: &str) -> bool {
    let mut around = initializer.parent();
    while let Some(node) = around {
        match node.kind() {
            "object_creation_expression" | "variable_declaration" | "property_declaration" => {
                let ty = node.child_by_field_name("type");
                let ty = ty.and_then(|n| src.get(n.byte_range())).unwrap_or_default();
                let name = ty.split('<').next().unwrap_or_default();
                let name = name.rsplit(['.', ':']).next().unwrap_or_default();
                return NO_KEYS.contains(&name.trim_end_matches('?').trim());
            }
            "implicit_object_creation_expression"
            | "variable_declarator"
            | "arrow_expression_clause" => around = node.parent(),
            _ => return false,
        }
    }
    false
}

/// `key` spelled by its value, or `None` if it may differ each time.
fn constant(key: Node, src: &str) -> Option<String> {
    let mut work = vec![key];
    while let Some(node) = work.pop() {
        match node.kind() {
            // Constants, whatever is in them.
            "typeof_expression" | "sizeof_expression" => {}
            "invocation_expression" => {
                let function = node.child_by_field_name("function")?;
                if src.get(function.byte_range())? != "nameof" {
                    return None;
                }
            }
            "interpolation"
            | "object_creation_expression"
            | "implicit_object_creation_expression"
            | "anonymous_object_creation_expression"
            | "array_creation_expression"
            | "implicit_array_creation_expression"
            | "assignment_expression"
            | "await_expression"
            | "postfix_unary_expression"
            | "lambda_expression"
            | "element_access_expression" => return None,
            "prefix_unary_expression" => {
                let operator = src.get(node.byte_range())?;
                if operator.starts_with("++") || operator.starts_with("--") {
                    return None;
                }
                work.extend(named_children(node));
            }
            _ => work.extend(named_children(node)),
        }
    }
    tokens(key, src, &[])
}

#[cfg(test)]
mod tests {
    use super::super::doubled;
    use crate::Language;

    fn refused(merged: &str) -> bool {
        let csharp = Language::from_name("csharp").expect("csharp");
        doubled(csharp, [""; 3], merged)
    }

    #[test]
    fn entries() {
        for (value, want) in [
            ("new D { [\"n\"] = 1, [\"n\"] = 2 }", true),
            ("new D { [\"n\"] = 1, [@\"n\"] = 2 }", true),
            ("new D { [\"n\"] = 1, [\"m\"] = 2 }", false),
            ("new() { [1] = 1, [0x1] = 2 }", true),
            ("new D { [1, 2] = 1, [1,2] = 2 }", true),
            ("new D { [1, 2] = 1, [1, 3] = 2 }", false),
            ("new D { [K.A] = 1, [K.A] = 2 }", true),
            ("new D { [typeof(A)] = 1, [typeof(A)] = 2 }", true),
            ("new D { [nameof(A)] = 1, [nameof(A)] = 2 }", true),
            ("new D { [(1, \"a\")] = 1, [(1, \"a\")] = 2 }", true),
            ("new D { [f()] = 1, [f()] = 2 }", false),
            ("new D { [i++] = 1, [i++] = 2 }", false),
            ("new D { [$\"{f()}\"] = 1, [$\"{f()}\"] = 2 }", false),
            ("new D { [new A()] = 1, [new A()] = 2 }", false),
            ("new D { { \"n\", 1 }, { \"n\", 2 } }", true),
            ("new D(c) { { \"n\", 1 }, { \"m\", 1 } }", false),
            ("new L { { 1 }, { 1 } }", false),
            ("new L { 1, 1, a, a }", false),
            ("new A { n = 1, n = 2 }", true),
            ("new A { n = 1, m = { n = 1 } }", false),
            ("new A { m = { n = 1, n = 2 } }", true),
            ("new A { m = { { 1, 1 }, { 1, 2 } } }", true),
            ("new { n = 1, n = 2 }", true),
            ("new { n, a.n }", true),
            ("new { n = m, m = n }", false),
            ("r with { n = 1, n = 2 }", true),
            ("r with { n = 1, m = 2 }", false),
            ("new[] { new[] { 1, 2 }, new[] { 1, 3 } }", false),
            ("new int[,] { { 1, 2 }, { 1, 3 } }", false),
            ("new TheoryData<int, int> { { 1, 2 }, { 1, 3 } }", false),
            (
                "new D {\n#if A\n[1] = 1,\n#else\n[1] = 2,\n#endif\n}",
                false,
            ),
            (
                "new D {\n#if A\n[1] = 1,\n#endif\n#if B\n[1] = 2,\n#endif\n}",
                false,
            ),
            ("new D {\n#if A\n[1] = 1,\n#endif\n[1] = 2,\n}", true),
        ] {
            for text in [
                format!("var v = {value};\n"),
                format!("  static object V = {value};\n"),
                format!("  public A() {{ v = {value}; }}\n"),
                format!("  }}\n  public object P => {value};\n"),
            ] {
                assert_eq!(refused(&text), want, "{text}");
            }
        }
        assert!(!refused(
            "TheoryData<int, int> v = new() { { 1, 2 }, { 1, 3 } };\n"
        ));
        assert!(!refused("int[,] v = { { 1, 2 }, { 1, 3 } };\n"));
        assert!(!refused("var v = new D { [1] = 1, [1] = ( };\n"));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let csharp = Language::from_name("csharp").expect("csharp");
        let none = "var v = new D { };\n";
        let one = "var v = new D { [0xA] = 1, [10] = 2 };\n";
        assert!(!doubled(csharp, [one, one, one], one));
        assert!(!doubled(csharp, [none, one, none], one));
        assert!(doubled(csharp, [none, none, none], one));
    }

    #[test]
    fn only_a_text_with_two_entries_is_parsed() {
        for text in [
            "void F() { A(new B { C = 1 }); D(new[] { 1, 2 }); }",
            "class A : B, C { int a; int b; }",
            "int F(int a, int b) { if (a == b) { return a; } return G(a, b); }",
        ] {
            assert!(!super::may_repeat(text), "{text}");
        }
    }
}
