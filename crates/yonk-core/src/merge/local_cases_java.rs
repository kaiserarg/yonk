//! The `switch` cases of Java for `local_cases`, in both forms: `case X:` and
//! `case X ->`.
//!
//! Java rejects a `switch` with the same label twice. Labels are constants,
//! so equal tokens are equal values. Not seen as equal: `RED` and `Color.RED`,
//! a constant and its value, `'a'` and `97`, a text block and a string.
//!
//! One pattern may stand under several guards, so a guarded label is the same
//! only with the same guard. Guards are compared as text: `Circle c when
//! c.big()` and `Circle d when d.big()` are not seen as equal.

use super::local_cases::Rules;
use crate::parse::named_children;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    keyword: "switch",
    wraps: &[
        // A file, a method or a field.
        ("", ""),
        // A constructor or an initializer.
        ("class Y {\n", "\n}\n"),
        // A type header.
        ("", "\n}\n"),
        // Enum constants with a body.
        ("enum Y {\n", "\n}\n"),
        // An initializer and the end of its class.
        ("class Y {\n", ""),
    ],
    cases,
};

/// Only the direct cases: a nested `switch` is one of its own.
fn cases(node: Node, src: &str) -> Option<Vec<String>> {
    // The grammar takes statements outside a type, which Java doesn't.
    if node.kind() != "switch_block" || node.parent()?.parent()?.kind() == "program" {
        return None;
    }
    let arms = named_children(node).into_iter().flat_map(named_children);
    let labels = arms.filter(|n| n.kind() == "switch_label");
    Some(labels.flat_map(|label| keys(label, src)).collect())
}

/// The named children of `node` but for comments.
fn parts(node: Node) -> Vec<Node> {
    let mut parts = named_children(node);
    parts.retain(|n| !is_comment(*n));
    parts
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "line_comment" | "block_comment")
}

/// What one label matches: `case 1, 2` has two keys.
fn keys(label: Node, src: &str) -> Vec<String> {
    if label.child(0).is_some_and(|n| n.kind() == "default") {
        return vec!["default".to_owned()];
    }
    let (guards, values): (Vec<_>, Vec<_>) =
        parts(label).into_iter().partition(|n| n.kind() == "guard");
    let Some(guard) = guards.first() else {
        return values.into_iter().filter_map(|n| key(n, src)).collect();
    };
    // The guard uses the names that the pattern binds, so they stay.
    let Some(guard) = tokens(*guard, src, true) else {
        return Vec::new();
    };
    let patterns = values.into_iter().filter_map(|n| tokens(n, src, true));
    patterns.map(|p| format!("pattern {p} {guard}")).collect()
}

fn key(mut value: Node, src: &str) -> Option<String> {
    while value.kind() == "parenthesized_expression" {
        value = parts(value).into_iter().next()?;
    }
    if value.kind() == "pattern" {
        return Some(format!("pattern {}", tokens(value, src, false)?));
    }
    match integer(value, src) {
        Some(n) => Some(format!("#{n}")),
        None => tokens(value, src, false),
    }
}

/// The value of an integer literal, which may have a sign.
fn integer(node: Node, src: &str) -> Option<i64> {
    if node.kind() == "unary_expression" {
        let n = literal(node.child_by_field_name("operand")?, src)?;
        return match node.child_by_field_name("operator")?.kind() {
            "-" => n.checked_neg(),
            "+" => Some(n),
            _ => None,
        };
    }
    literal(node, src)
}

fn literal(node: Node, src: &str) -> Option<i64> {
    if !node.kind().ends_with("_integer_literal") {
        return None;
    }
    let text = src.get(node.byte_range())?.replace('_', "").to_lowercase();
    let (digits, long) = match text.strip_suffix('l') {
        Some(digits) => (digits, true),
        None => (text.as_str(), false),
    };
    let (digits, radix) = if let Some(hex) = digits.strip_prefix("0x") {
        (hex, 16)
    } else if let Some(binary) = digits.strip_prefix("0b") {
        (binary, 2)
    } else {
        match digits.strip_prefix('0') {
            Some(octal) if !octal.is_empty() => (octal, 8),
            _ => (digits, 10),
        }
    };
    let n = i64::from_str_radix(digits, radix).ok()?;
    if radix == 10 || long {
        return Some(n);
    }
    // `0xFFFFFFFF` is the int -1.
    let bits = u32::try_from(n).ok()?;
    Some(i64::from(i32::from_ne_bytes(bits.to_ne_bytes())))
}

/// The tokens of `node` with a space between them, without comments and,
/// unless `bound`, without the names that a pattern binds.
fn tokens(node: Node, src: &str, bound: bool) -> Option<String> {
    let mut out = String::new();
    let mut work = vec![node];
    while let Some(node) = work.pop() {
        if is_comment(node) {
            continue;
        }
        if node.child_count() == 0 || node.kind() == "string_literal" {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(src.get(node.byte_range())?);
            continue;
        }
        let skip = if bound { None } else { binding(node) };
        let mut cursor = node.walk();
        let from = work.len();
        work.extend(node.children(&mut cursor).filter(|n| Some(*n) != skip));
        if let Some(added) = work.get_mut(from..) {
            added.reverse();
        }
    }
    Some(out)
}

/// The name in `Circle c`, which doesn't change what the pattern matches.
fn binding<'t>(node: Node<'t>) -> Option<Node<'t>> {
    if !matches!(node.kind(), "type_pattern" | "record_pattern_component") {
        return None;
    }
    let parts = parts(node);
    let last = parts.last().filter(|n| n.kind() == "identifier")?;
    (parts.len() > 1).then_some(*last)
}

#[cfg(test)]
mod tests {
    use super::super::local_cases::doubled;
    use crate::Language;

    fn java() -> Language {
        Language::from_name("java").expect("java")
    }

    /// Whether `shell` with `$` replaced by the arms of a merge is refused.
    fn filled(shell: &str) -> bool {
        let forms = [
            ["case 2: b();", "case 1: a();", "case 1: c();"],
            ["case 2 -> b();", "case 1 -> a();", "case 1 -> c();"],
        ];
        let [colon, arrow] = forms.map(|[two, one, other]| {
            let [b, o, t, m] = [
                two.to_owned(),
                format!("{one} {two}"),
                format!("{two} {other}"),
                format!("{one} {two} {other}"),
            ]
            .map(|arms| shell.replace('$', &arms));
            doubled(java(), [&b, &o, &t], &m)
        });
        assert_eq!(colon, arrow, "{shell}");
        colon
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "class A { void m() { switch (x) { $ } } }\n",
            "  @Override\n  public void m() { switch (x) { $ } }\n",
            "  }\n\n  void m() { switch (x) { $ } }\n",
            "  private final Runnable r = () -> { switch (x) { $ } };\n",
            "  public A(int x) { switch (x) { $ } }\n",
            "  public A { switch (x) { $ } }\n",
            "  static { switch (x) { $ } }\n",
            "  { switch (x) { $ } }\n",
            "  static { switch (x) { $ } }\n}\n",
            "class A {\n  static { switch (x) { $ } }\n",
            "  RED { void m() { switch (x) { $ } } },\n",
            "  RED { void m() { switch (x) { $ } } },\n  BLUE;\n",
        ] {
            assert!(filled(text), "{text}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        assert!(!filled("void m( { switch (x) { $ }"));
        // Not Java: a statement needs a method around it.
        assert!(!filled("switch (x) { $ }\n"));
    }

    #[test]
    fn keys() {
        let cases = [
            ("10", "0xA", true),
            ("10", "1_0", true),
            ("10", "0b1010", true),
            ("8", "010", true),
            ("0", "0x0", true),
            ("-1", "0xFFFFFFFF", true),
            ("(9)", "9", true),
            ("((/* a */ 9))", "9 /* b */", true),
            ("-1", "- 1", true),
            ("+1", "1", true),
            ("99999999999999999999", "99999999999999999999", true),
            ("\"n\"", "\"n\"", true),
            ("'n'", "'n'", true),
            ("n", "n", true),
            ("A.B", "A . /* c */ B", true),
            ("A + 1", "A+1", true),
            ("null", "null", true),
            ("1, 2", "3, 2", true),
            ("Circle c", "Circle d", true),
            ("P(int a, Q(var b))", "P(int c, Q(var d))", true),
            ("1", "-1", false),
            ("10", "010", false),
            ("1", "\"1\"", false),
            ("n", "\"n\"", false),
            ("'n'", "\"n\"", false),
            ("\"a b\"", "\"ab\"", false),
            ("\"a b\"", "\"a  b\"", false),
            ("A.X", "B.X", false),
            ("1, 2", "3, 4", false),
            ("Circle c", "Square c", false),
            ("Circle c when p", "Circle c when p", true),
            (
                "Circle c when c.r() > 1",
                "Circle  c when c.r()>/* a */1",
                true,
            ),
            ("P(int a) when a > 1", "P(int a) when a > 1", true),
            (
                "P(int a, int b) when a > 1",
                "P(int b, int a) when a > 1",
                false,
            ),
            ("Circle c when c.r() > 1", "Circle c when c.r() > 2", false),
            (
                "Circle c when s == \"a b\"",
                "Circle c when s == \"ab\"",
                false,
            ),
            ("Circle c when p", "Square c when p", false),
            ("Circle c when p", "Circle c", false),
            ("Circle c when p", "Circle c when q", false),
            ("P(int a)", "P(long a)", false),
        ];
        for (one, two, want) in cases {
            for arrow in [":", " ->"] {
                let text = |arms: &str| format!("void m() {{ switch (x) {{ {arms} }} }}");
                let merged = text(&format!("case {one}{arrow} a(); case {two}{arrow} b();"));
                let base = text("");
                // Else the pair below would pass for the wrong reason.
                let parsed = crate::parse::parse_with_tree(java(), &merged);
                assert!(parsed.is_ok(), "{merged}");
                let got = doubled(java(), [&base; 3], &merged);
                assert_eq!(got, want, "{one} and {two} with {arrow}");
            }
        }
    }

    #[test]
    fn two_defaults_are_one_case() {
        let base = "void m() { switch (x) {} }";
        for merged in [
            "void m() { switch (x) { default: a(); case 1: default: b(); } }",
            "void m() { switch (x) { default -> a(); default -> b(); } }",
        ] {
            assert!(doubled(java(), [base; 3], merged), "{merged}");
        }
    }

    #[test]
    fn a_nested_switch_counts_by_itself() {
        let base = "void m() {}";
        for merged in [
            "void m() { switch (x) { case 1: switch (y) { case 1: } } }",
            "void m() { switch (x) { case 1 -> { switch (y) { case 1 -> a(); } } } }",
        ] {
            assert!(!doubled(java(), [base; 3], merged), "{merged}");
        }
    }
}
