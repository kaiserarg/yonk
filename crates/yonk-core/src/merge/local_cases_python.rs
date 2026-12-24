//! The `case` arms of a Python `match` for `local_cases`.
//!
//! Two arms are the same when their patterns match the same values and their
//! guards are the same text, whatever the layout, the comments, the quotes of a
//! plain string, needless parentheses, the kind of brackets around a sequence
//! and a comma after the last item of a class or mapping pattern. Names that a
//! pattern binds don't count (`case x` is `case _`) unless there is a guard,
//! which can read them.
//!
//! Not seen: arms that only overlap (`1 | 2` and `1`), and two spellings of one
//! number (`1` and `0x1`).

use super::local_cases::Rules;
use crate::parse::named_children;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    keyword: "match",
    wraps: &[
        // Functions and members: the indent of the first line is cut off.
        ("", ""),
        // An indented unit up to a dedented `else:`.
        ("if 1:\n ", ""),
        // A unit that starts with `else:` or `elif`.
        ("if 1:\n    pass\n", ""),
        // A unit that starts with `except` or `finally`.
        ("try:\n    pass\n", ""),
    ],
    cases,
};

/// Only the direct arms: a nested `match` is one of its own.
fn cases(node: Node, src: &str) -> Option<Vec<String>> {
    if node.kind() != "match_statement" {
        return None;
    }
    let arms = named_children(node.child_by_field_name("body")?);
    Some(
        arms.into_iter()
            .filter(|n| n.kind() == "case_clause")
            .filter_map(|n| key(n, src))
            .collect(),
    )
}

/// What is left to spell of an arm.
enum Part<'t> {
    /// A node, and the kind of its parent.
    Node(Node<'t>, &'static str),
    Text(&'static str),
}

/// The pattern and the guard of `case`, as tokens with a space between them.
/// It uses a stack of its own: a deeply nested pattern can't overflow.
fn key(case: Node, src: &str) -> Option<String> {
    let guard = case.child_by_field_name("guard");
    let mut out = String::new();
    let mut work = Vec::new();
    work.extend(guard.map(|g| Part::Node(g, "case_clause")));
    work.push(Part::Node(case, ""));
    while let Some(part) = work.pop() {
        let (node, parent) = match part {
            Part::Node(node, parent) => (node, parent),
            Part::Text(text) => {
                push(&mut out, text);
                continue;
            }
        };
        let kind = node.kind();
        match kind {
            _ if is_trivia(node) => {}
            "case_clause" | "tuple_pattern" | "list_pattern" => push_sequence(node, &mut work),
            "if_clause" => {
                let mut test = first_named(node)?;
                while test.kind() == "parenthesized_expression" {
                    test = first_named(test)?;
                }
                push(&mut out, "if");
                work.push(Part::Node(test, kind));
            }
            "string" => push(&mut out, &string(node, src)?),
            "as_pattern" if guard.is_none() => work.push(Part::Node(first_named(node)?, kind)),
            // A name alone binds; in front of `(` it is a class.
            "dotted_name"
                if guard.is_none() && parent != "class_pattern" && node.child_count() == 1 =>
            {
                push(&mut out, "_");
            }
            "identifier" if guard.is_none() && parent == "splat_pattern" => push(&mut out, "_"),
            _ if node.child_count() == 0 => push(&mut out, src.get(node.byte_range())?),
            _ => {
                let mut cursor = node.walk();
                let mut children: Vec<_> = node
                    .children(&mut cursor)
                    .filter(|n| !is_trivia(*n))
                    .collect();
                if matches!(kind, "class_pattern" | "dict_pattern") {
                    drop_last_comma(&mut children);
                }
                work.extend(children.into_iter().rev().map(|n| Part::Node(n, kind)));
            }
        }
    }
    Some(out)
}

fn push(out: &mut String, token: &str) {
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(token);
}

/// Drop the comma just before the closing bracket: `P(1,)` is `P(1)`. Only for
/// class and mapping patterns, as `(1,)` is not `(1)`.
fn drop_last_comma(children: &mut Vec<Node>) {
    if let Some(at) = children.len().checked_sub(2) {
        if children.get(at).is_some_and(|n| n.kind() == ",") {
            children.remove(at);
        }
    }
}

/// Put the items of a sequence pattern on `work`: `1, 2`, `(1, 2)` and `[1, 2]`
/// are one pattern, and `(1)` is `1`, but `(1,)` and `[1]` are not.
fn push_sequence<'t>(node: Node<'t>, work: &mut Vec<Part<'t>>) {
    let mut cursor = node.walk();
    let mut comma = false;
    let mut items = Vec::new();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "," => comma = true,
            "case_pattern" => items.push(Part::Node(child, node.kind())),
            _ => {}
        }
    }
    if items.len() == 1 && !comma && node.kind() != "list_pattern" {
        work.append(&mut items);
        return;
    }
    // The last part is taken first.
    work.push(Part::Text("]"));
    for (i, item) in items.into_iter().rev().enumerate() {
        if i > 0 {
            work.push(Part::Text(","));
        }
        work.push(item);
    }
    work.push(Part::Text("["));
}

/// A string: the same for any quotes if it has no prefix and no escapes, and
/// else its text.
fn string(node: Node, src: &str) -> Option<String> {
    let text = src.get(node.byte_range())?;
    let mut cursor = node.walk();
    let mut parts = node.children(&mut cursor);
    let start = parts.find(|n| n.kind() == "string_start")?;
    let end = parts.find(|n| n.kind() == "string_end")?;
    let quotes = src.get(start.byte_range())?;
    if text.contains('\\') || quotes.contains(|c| c != '\'' && c != '"') {
        return Some(text.to_owned());
    }
    let content = src.get(start.end_byte()..end.start_byte())?;
    Some(format!("{content:?}"))
}

fn first_named(node: Node) -> Option<Node> {
    named_children(node).into_iter().find(|n| !is_trivia(*n))
}

fn is_trivia(node: Node) -> bool {
    matches!(node.kind(), "comment" | "line_continuation")
}

#[cfg(test)]
mod tests {
    use crate::merge::local_cases::doubled;
    use crate::Language;

    const PY: Language = Language::Python;

    /// Whether `case one` and `case two` in one `match` are a repeat.
    fn same(one: &str, two: &str) -> bool {
        let merged =
            format!("match v:\n    case {one}:\n        a()\n    case {two}:\n        b()\n");
        doubled(PY, ["match v:\n    case 0:\n        a()\n"; 3], &merged)
    }

    #[test]
    fn keys() {
        let cases = [
            // Strings.
            ("'n'", "'n'", true),
            ("'n'", "\"n\"", true),
            ("'n'", "'''n'''", true),
            ("''", "\"\"", true),
            ("'\\n'", "'\\n'", true),
            ("b'n'", "b'n'", true),
            ("'n'", "b'n'", false),
            ("'n'", "'p'", false),
            ("'a b'", "'ab'", false),
            ("'a' 'b'", "\"a\" \"b\"", true),
            ("n.a", "'n.a'", false),
            ("n", "'n'", false),
            ("'_'", "_", false),
            // Numbers and constants.
            ("1", "1", true),
            ("-1", "- 1", true),
            ("1", "-1", false),
            ("1", "'1'", false),
            ("1 + 2j", "1+2j", true),
            ("1 + 2j", "1 - 2j", false),
            ("None", "None", true),
            ("True", "False", false),
            ("A.B", "A . B", true),
            ("A.B", "A.C", false),
            // Sequences and parentheses.
            ("1", "(1)", true),
            ("1", "((1))", true),
            ("(1)", "(1,)", false),
            ("(1)", "[1]", false),
            ("[1]", "(1,)", true),
            ("1,", "(1,)", true),
            ("1, 2", "(1, 2)", true),
            ("1, 2", "[1, 2]", true),
            ("[1, 2]", "[1, 2,]", true),
            ("[]", "()", true),
            ("[1, 2]", "[2, 1]", false),
            ("[1, [2, 3]]", "[1, 2, 3]", false),
            ("[1, (\n  # c\n  2)]", "[1, 2]", true),
            ("[1, \\\n  2]", "[1, 2]", true),
            ("[1, *rest]", "[1, *_]", true),
            ("[1, *rest]", "[1, rest]", false),
            // Alternatives.
            ("1 | 2", "1|2", true),
            ("1 | 2", "1 | 3", false),
            ("1 | 2", "1", false),
            // Classes and mappings.
            ("Circle(r)", "Circle(radius)", true),
            ("Circle(r)", "Square(r)", false),
            ("Circle()", "Circle(r)", false),
            ("Circle()", "c", false),
            ("P(x=1)", "P(x = 1)", true),
            ("P(x=1)", "P(y=1)", false),
            ("P(x=a)", "P(x=b)", true),
            ("{'a': x}", "{\"a\": y}", true),
            ("{'a': x}", "{'b': x}", false),
            ("{'a': 1, **rest}", "{'a': 1, **more}", true),
            // A comma after the last item of a class or a mapping.
            ("P(1,)", "P(1)", true),
            ("P(x=1,)", "P(x=1)", true),
            ("P(1, x=2,)", "P(1, x=2)", true),
            ("P(a,)", "P(b)", true),
            ("A.B(1,)", "A.B(1)", true),
            ("P(1,  # c\n  )", "P(1)", true),
            ("P(1  # c\n  ,)", "P(1)", true),
            ("{'a': 1,}", "{'a': 1}", true),
            ("{'a': 1, **r,}", "{'a': 1, **s}", true),
            ("[P(1,), 2]", "[P(1), 2]", true),
            ("P({'a': 1,},)", "P({'a': 1})", true),
            ("P(1,) | 2", "P(1) | 2", true),
            ("P(1,) if y", "P(1) if y", true),
            ("P(1,)", "P(2)", false),
            ("P(1,)", "P()", false),
            ("P(1,)", "P(1, 2)", false),
            ("P((1,),)", "P(1,)", false),
            ("P((1,))", "P((1))", false),
            ("P(1,)", "P(1),", false),
            ("{'a': 1,}", "{'a': 2}", false),
            ("{'a': 1,}", "{'a': 1, 'b': 2}", false),
            ("1 if f(y,)", "1 if f(y)", false),
            // Names.
            ("x", "_", true),
            ("1 as y", "1", true),
            ("(1 | 2) as y", "1 | 2", true),
            ("1 as y", "2 as y", false),
            // Guards.
            ("'n' if y", "'n' if y", true),
            ("'n' if y", "\"n\" if (y)", true),
            ("'n' if ((y))", "'n' if y", true),
            ("'n' if f(y)", "'n' if f( y )", true),
            ("'n' if y", "'n'", false),
            ("'n' if y", "'n' if z", false),
            ("'n' if y", "'n' if not y", false),
            ("'n' if y == 'a'", "'n' if y == 'b'", false),
            ("x if x > 1", "x if x > 1", true),
            ("x if x > 1", "y if y > 1", false),
            ("1 as x if x", "1 as y if x", false),
            ("[*x] if x", "[*y] if x", false),
        ];
        for (one, two, want) in cases {
            assert_eq!(same(one, two), want, "{one} and {two}");
            assert_eq!(same(two, one), want, "{two} and {one}");
        }
    }

    #[test]
    fn a_deep_pattern_is_read() {
        let deep = |n: &str| format!("{}{n}{}", "[".repeat(3000), "]".repeat(3000));
        assert!(same(&deep("1"), &deep("1")));
        assert!(!same(&deep("1"), &deep("2")));
    }

    /// `text` with `$` replaced by the arms of base, ours, theirs and the merge
    /// of both, each at the indent of the `$`.
    fn filled(text: &str) -> bool {
        let line = text.lines().find(|l| l.trim() == "$").expect("a $ line");
        let indent = line.trim_end_matches('$');
        let [b, o, t, m] = [&["2"][..], &["1", "2"], &["2", "1"], &["1", "2", "1"]].map(|arms| {
            let arms: Vec<_> = arms
                .iter()
                .map(|a| format!("{indent}case {a}: f()"))
                .collect();
            text.replace(line, &arms.join("\n"))
        });
        doubled(PY, [&b, &o, &t], &m)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "def f(x):\n    match x:\n        $\n",
            "match x:\n    $\n",
            "  def m(self, x):\n    match x:\n      $\n",
            "    def m(self, x):\n        match x:\n            $\n",
            "\tdef m(self, x):\n\t\tmatch x:\n\t\t\t$\n",
            "    @a\n    @b(1)\n    async def m(self, x):\n        match x:\n            $\n",
            "    # About m.\n    def m(self, x):\n        match x:\n            $\n",
            "else:\n    def f(x):\n        match x:\n            $\n",
            "elif y:\n    def f(x):\n        match x:\n            $\n",
            "except E:\n    def f(x):\n        match x:\n            $\n",
            "finally:\n    def f(x):\n        match x:\n            $\n",
            "    def f(x):\n        match x:\n            $\nelse:\n    pass\n",
        ] {
            assert!(filled(text), "{text}");
        }
    }

    #[test]
    fn a_nested_match_counts_by_itself() {
        let nested =
            "match x:\n    case 1:\n        match y:\n            case 1:\n                a()\n";
        assert!(!doubled(PY, ["pass\n"; 3], nested));
        assert!(filled(
            "match y:\n    case 1:\n        match x:\n            $\n"
        ));
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        assert!(!filled("def f(:\n    match x:\n        $\n"));
        let one = "match x:\n    case 1: a()\n";
        let twice = "match x:\n    case 1: a()\n    case 1: b()\n";
        assert!(doubled(PY, [one; 3], twice));
        assert!(!doubled(PY, ["match x:\n    case (:\n", one, one], twice));
        assert!(!doubled(PY, [twice; 3], twice));
        // `match` is a name too.
        assert!(!doubled(PY, [""; 3], "match = re.match(a, b)\n"));
    }
}
