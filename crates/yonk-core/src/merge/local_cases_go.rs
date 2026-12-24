//! The `switch` cases of Go for `local_cases`: a repeated constant or type
//! does not compile, and a repeated name can never match.
//!
//! A `switch` without a tag, or on `true` or `false`, is left alone, as is
//! `select`: their cases are conditions or channel operations, not values.
//! So is one outside a function, which is not Go though the grammar takes it.
//!
//! Values are compared as they are written, but for the quotes of a string,
//! parentheses, whitespace and comments. These equal cases are not seen as
//! such: `9` and `0x9`, `'a'` and `97`, an escape and what it stands for,
//! constant expressions (`1 + 1`), and the types `any` and `interface{}`.

use super::local_cases::Rules;
use crate::parse::named_children;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    keyword: "switch",
    wraps: &[
        ("", ""),
        // One spec of a `var ( ... )` group.
        ("var (\n", "\n)\n"),
    ],
    cases,
};

/// Only the direct cases: a nested `switch` is one of its own.
fn cases(node: Node, src: &str) -> Option<Vec<String>> {
    let of_kind = |kind: &'static str| {
        named_children(node)
            .into_iter()
            .filter(move |n| n.kind() == kind)
    };
    match node.kind() {
        "expression_switch_statement" => {
            let tag = unparenthesized(node.child_by_field_name("value")?)?;
            if matches!(tag.kind(), "true" | "false") || !in_function(node) {
                return None;
            }
            Some(
                of_kind("expression_case")
                    .filter_map(|case| case.child_by_field_name("value"))
                    .flat_map(named_children)
                    .filter_map(|value| key(value, src))
                    .collect(),
            )
        }
        "type_switch_statement" if in_function(node) => {
            let mut keys = Vec::new();
            for case in of_kind("type_case") {
                let mut cursor = case.walk();
                keys.extend(
                    // The commas have the field too.
                    case.children_by_field_name("type", &mut cursor)
                        .filter(|n| n.is_named() && !is_comment(*n))
                        .filter_map(|n| type_key(n, src)),
                );
            }
            Some(keys)
        }
        _ => None,
    }
}

fn in_function(node: Node) -> bool {
    std::iter::successors(node.parent(), |n| n.parent()).any(|n| {
        matches!(
            n.kind(),
            "function_declaration" | "method_declaration" | "func_literal"
        )
    })
}

fn is_comment(node: Node) -> bool {
    node.kind() == "comment"
}

/// `node` without the parentheses around it.
fn unparenthesized(mut node: Node) -> Option<Node> {
    while matches!(
        node.kind(),
        "parenthesized_expression" | "parenthesized_type"
    ) {
        node = named_children(node).into_iter().find(|n| !is_comment(*n))?;
    }
    Some(node)
}

/// A type, spelled so that it never equals the key of a value: the unit's
/// repeats are counted by key.
fn type_key(node: Node, src: &str) -> Option<String> {
    Some(format!("type {}", tokens(unparenthesized(node)?, src)?))
}

/// What a case compares with: `None` for anything but a literal or a dotted
/// name, as other expressions may give a new value each time.
fn key(value: Node, src: &str) -> Option<String> {
    let value = unparenthesized(value)?;
    let text = src.get(value.byte_range())?;
    match value.kind() {
        "interpreted_string_literal" if text.contains('\\') => Some(format!("escaped {text}")),
        // Either quote, but never equal to a number or a name.
        "raw_string_literal" | "interpreted_string_literal" => {
            let content = text.get(1..text.len().checked_sub(1)?)?;
            Some(format!("\"{content}"))
        }
        "int_literal" | "float_literal" | "imaginary_literal" | "rune_literal" | "true"
        | "false" | "nil" | "identifier" => Some(text.to_owned()),
        "unary_expression" => {
            let sign = value.child_by_field_name("operator")?.kind();
            let number = value.child_by_field_name("operand")?;
            if !matches!(sign, "-" | "+")
                || !matches!(number.kind(), "int_literal" | "float_literal")
            {
                return None;
            }
            Some(format!("{sign}{}", src.get(number.byte_range())?))
        }
        "selector_expression" => {
            let mut first = value;
            while first.kind() == "selector_expression" {
                first = first.child_by_field_name("operand")?;
            }
            (first.kind() == "identifier").then(|| tokens(value, src))?
        }
        _ => None,
    }
}

/// The tokens of `node` with a space between, without comments.
fn tokens(node: Node, src: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    let mut work = vec![node];
    while let Some(node) = work.pop() {
        if is_comment(node) {
            continue;
        }
        if node.child_count() == 0 {
            let text = src.get(node.byte_range())?;
            // What ends a field: a semicolon, or a line end that the tree may
            // not even have.
            if text != ";" && !text.trim().is_empty() {
                out.push(text);
            }
            continue;
        }
        // So a field is marked where it starts.
        if matches!(
            node.kind(),
            "field_declaration" | "method_elem" | "type_elem"
        ) {
            out.push(";");
        }
        let mut cursor = node.walk();
        let from = work.len();
        work.extend(node.children(&mut cursor));
        if let Some(children) = work.get_mut(from..) {
            children.reverse();
        }
    }
    Some(out.join(" "))
}

#[cfg(test)]
mod tests {
    use super::super::local_cases::doubled;
    use crate::Language;

    /// Whether `shell` with `$` replaced by `cases` repeats one of them.
    fn repeats(shell: &str, cases: &str) -> bool {
        let none = shell.replace('$', "");
        doubled(Language::Go, [&none; 3], &shell.replace('$', cases))
    }

    #[test]
    fn values() {
        let cases = [
            (r#""n""#, r#""n""#, true),
            (r#""n""#, "`n`", true),
            (r#""""#, "``", true),
            (r#""\n""#, r#""\n""#, true),
            ("9", "(9)", true),
            ("9", "((/* a */ 9))", true),
            ("9", "/* a */ 9", true),
            ("1.5", "1.5", true),
            ("2i", "2i", true),
            ("'k'", "'k'", true),
            ("-1", "- 1", true),
            ("+1", "+1", true),
            ("true", "true", true),
            ("nil", "nil", true),
            ("A", "A", true),
            ("p.A", "p . /* c */ A", true),
            ("a.b.c", "a.b.c", true),
            ("1, 2", "2, 3", true),
            ("1, 2", "3, 1", true),
            ("1", r#""1""#, false),
            ("1", "-1", false),
            ("+1", "-1", false),
            ("n", r#""n""#, false),
            ("'n'", r#""n""#, false),
            ("p.A", r#""p.A""#, false),
            ("p.A", "p.B", false),
            (r#""\n""#, r"`\n`", false),
            (r#""a b""#, r#""ab""#, false),
            ("1, 2", "3, 4", false),
            ("f()", "f()", false),
            ("f().a", "f().a", false),
            ("a[0]", "a[0]", false),
            ("-a", "-a", false),
            ("!a", "!a", false),
            ("a + 1", "a + 1", false),
            ("<-c", "<-c", false),
            // Not seen, as the module says.
            ("9", "0x9", false),
            ("'a'", "97", false),
        ];
        for (one, two, want) in cases {
            let got = repeats(
                "func f() { switch x { $ } }\n",
                &format!("case {one}: a()\ncase {two}: b()\n"),
            );
            assert_eq!(got, want, "{one} and {two}");
        }
    }

    #[test]
    fn types() {
        let cases = [
            ("T", "T", true),
            ("T", "(T)", true),
            ("*T", "* /* c */ T", true),
            ("p.T", "p.T", true),
            ("nil", "nil", true),
            ("[]int", "[]int", true),
            ("map[string]int", "map[string] int", true),
            ("func(int) error", "func(int) error", true),
            ("G[int]", "G[int]", true),
            ("error, *T", "*T", true),
            ("struct{ a int; b int }", "struct{ a int\nb int }", true),
            ("interface{ A(); B() }", "interface{\nA()\nB()\n}", true),
            ("struct{ A\nB int }", "struct{ A B\nint }", false),
            ("T", "*T", false),
            ("[2]int", "[3]int", false),
            ("G[int]", "G[string]", false),
            ("chan int", "<-chan int", false),
            ("error, *T", "T, *U", false),
        ];
        for (one, two, want) in cases {
            let got = repeats(
                "func f() { switch v := x.(type) { $ } }\n",
                &format!("case {one}: a()\ncase {two}: b()\n"),
            );
            assert_eq!(got, want, "{one} and {two}");
        }
    }

    #[test]
    fn units() {
        let cases = [
            ("func f() { switch x { $ } }\n", true),
            ("}\n\nfunc f() { switch x { $ } }\n", true),
            ("func (t *T) f() { switch x { $ } }\n", true),
            ("var f = func() { switch x { $ } }\n", true),
            ("\tf func() = func() { switch x { $ } }\n", true),
            ("func f() { switch y := g(); y { $ } }\n", true),
            ("func f() { switch (x) { $ } }\n", true),
            ("func f() { switch { $ } }\n", false),
            ("func f() { switch y := g(); { $ } }\n", false),
            ("func f() { switch true { $ } }\n", false),
            ("func f() { switch (false) { $ } }\n", false),
            // Not Go, and broken.
            ("switch x { $ }\n", false),
            ("func f( { switch x { $ }\n", false),
        ];
        for (shell, want) in cases {
            assert_eq!(
                repeats(shell, "case A: a()\ncase A: b()\n"),
                want,
                "{shell}"
            );
        }
    }

    #[test]
    fn a_value_does_not_explain_a_type() {
        let value = "func f() { switch x { case T: a()\ncase T: b() } }\n";
        let types = "func f() { switch x.(type) { case T: a()\ncase T: b() } }\n";
        assert!(doubled(Language::Go, [value; 3], types));
        assert!(doubled(Language::Go, [types; 3], value));
    }

    #[test]
    fn a_nested_switch_counts_by_itself() {
        let nested = "case A: switch y { case A: a() }\n";
        assert!(!repeats("func f() { switch x { $ } }\n", nested));
    }
}
