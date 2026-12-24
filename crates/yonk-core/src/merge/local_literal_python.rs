//! Python dict displays and the keyword arguments of a call (bead
//! yonk-kzrpo).
//!
//! Only a key that is certainly one constant counts: a name, an attribute or
//! an f-string may have another value each time, and a `**spread` has no key.

use super::{Entry, Key, Role, Rules};
use crate::parse::named_children;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    open: &['{', '('],
    // The grammar takes a method, a field or a lone class header as it is.
    wraps: &[("", "")],
    entries,
};

/// The entries of a dict, or the keyword arguments of a call, a decorator or
/// a class header. Not of a pattern, which only reads its keys.
fn entries<'a>(node: Node, src: &'a str) -> Option<Vec<Entry<'a>>> {
    let key: fn(Node, &'a str) -> Option<Key<'a>> = match node.kind() {
        "dictionary" => |entry, src| match entry.kind() {
            "pair" => constant(entry.child_by_field_name("key")?, src),
            _ => None,
        },
        "argument_list" => |entry, src| match entry.kind() {
            "keyword_argument" => {
                let name = entry.child_by_field_name("name")?;
                Some(("keyword", src.get(name.byte_range())?))
            }
            _ => None,
        },
        _ => return None,
    };
    Some(
        named_children(node)
            .into_iter()
            .filter_map(|e| Some((key(e, src)?, Role::Value)))
            .collect(),
    )
}

/// The constant a dict key is, or `None` if that isn't certain. Two results
/// are equal only for equal keys. The reverse doesn't hold for unusual
/// spellings (`"raw"`: `0x1` and `1`), whose repeats are missed.
fn constant<'a>(key: Node, src: &'a str) -> Option<Key<'a>> {
    let text = src.get(key.byte_range())?;
    match key.kind() {
        "string" => string(key, text, src),
        "integer" => {
            let plain =
                text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
            Some((if plain { "int" } else { "raw" }, text))
        }
        // `True == 1`: one key in a dict.
        "true" => Some(("int", "1")),
        "false" => Some(("int", "0")),
        "none" | "float" => Some(("raw", text)),
        "unary_operator" => {
            let number = key.child_by_field_name("argument")?;
            (text.starts_with('-') && matches!(number.kind(), "integer" | "float"))
                .then_some(("raw", text))
        }
        _ => None,
    }
}

/// A string without its quotes, so that `'n'` is `"n"`. One with a backslash
/// is compared as written. `None` for an f-string or a t-string.
fn string<'a>(key: Node, text: &'a str, src: &'a str) -> Option<Key<'a>> {
    let parts = named_children(key);
    let (start, end) = (parts.first()?, parts.last()?);
    if start.kind() != "string_start" || end.kind() != "string_end" {
        return None;
    }
    let opening = src.get(start.byte_range())?;
    let prefix = opening.trim_end_matches(['"', '\'']);
    if prefix.contains(['f', 'F', 't', 'T', '`']) {
        return None;
    }
    let content = src.get(start.end_byte()..end.start_byte())?;
    Some(if content.contains('\\') {
        ("raw", text)
    } else if prefix.contains(['b', 'B']) {
        ("bytes", content)
    } else {
        ("str", content)
    })
}

#[cfg(test)]
mod tests {
    use super::super::doubled;
    use crate::Language;

    /// Whether `text` is refused, with `$` replaced by the entries of base,
    /// ours, theirs and the merge of both.
    fn filled(text: &str, [b, o, t, m]: [&str; 4]) -> bool {
        let [b, o, t, m] = [b, o, t, m].map(|entries| text.replace('$', entries));
        doubled(Language::Python, [&b, &o, &t], &m)
    }

    const DICT: [&str; 4] = [
        "{'b': 2}",
        "{'n': 1, 'b': 2}",
        "{'b': 2, 'n': 9}",
        "{'n': 1, 'b': 2, 'n': 9}",
    ];
    const CALL: [&str; 4] = ["g(b=2)", "g(n=1, b=2)", "g(b=2, n=9)", "g(n=1, b=2, n=9)"];

    #[test]
    fn units_parse_as_they_are() {
        for text in [
            "def f():\n    return $\n",
            "\n\n\ndef f():\n    return $\n",
            "async def f():\n    return await h($)\n",
            "    def m(self):\n        x = 1\n        return $\n",
            "\n    @dec\n    def m(self):\n        x = 1\n        return $\n",
            "    @dec($)\n    @dec2\n    async def m(self):\n        return 1\n",
            "    # About m.\n    @dec\n    def m(self):\n        return $\n",
            "    m = $\n",
            "    m: T = $\n    k = 1\n\n    def z(self):\n        return 1\n",
            "@dec($)\nclass C:\n",
            "class C(B, k=$):\n",
            "class C:\n    \"\"\"Doc.\"\"\"\n\n    m = $\n",
            "x = [h(1, $)]\n",
            "x = f\"{ $ }\"\n",
        ] {
            assert!(filled(text, DICT), "dict: {text}");
            assert!(filled(text, CALL), "call: {text}");
        }
        assert!(filled(
            "class C(B, $):\n",
            ["b=2", "n=1, b=2", "b=2, n=9", "n=1, b=2, n=9"]
        ));
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        for text in ["def f(:\n    return $\n", "x = ($\n", "except $:\n"] {
            assert!(!filled(text, DICT), "dict: {text}");
            assert!(!filled(text, CALL), "call: {text}");
        }
        // An input that doesn't parse explains nothing.
        let twice = "x = {'n': 1, 'n': 9}\n";
        let texts = ["x = {(\n", "x = {'n': 1}\n", "x = {'n': 9}\n"];
        assert!(!doubled(Language::Python, texts, twice));
        assert!(!doubled(Language::Python, [""; 3], ""));
    }

    #[test]
    fn keys() {
        let cases = [
            // Strings.
            (r#"{"n": 1, "n": 2}"#, true),
            (r#"{"n": 1, 'n': 2}"#, true),
            (r#"{"n": 1, """n""": 2}"#, true),
            (r#"{"n": 1, u'n': 2}"#, true),
            (r#"{"n": 1, r'n': 2}"#, true),
            (r#"{"": 1, '': 2}"#, true),
            (r#"{b"n": 1, B'n': 2}"#, true),
            (r#"{"\n": 1, "\n": 2}"#, true),
            (r#"{"\n": 1, r"\n": 2}"#, false),
            (r#"{"n": 1, b"n": 2}"#, false),
            (r#"{"n": 1, "N": 2}"#, false),
            (r#"{f"n": 1, f"n": 2}"#, false),
            (r#"{f"{x}": 1, f"{x}": 2}"#, false),
            (r#"{rF"{x}": 1, rF"{x}": 2}"#, false),
            (r#"{"a" "b": 1, "a" "b": 2}"#, false),
            // Other constants.
            ("{1: 1, 1: 2}", true),
            ("{0: 1, 0: 2}", true),
            ("{0x1: 1, 0x1: 2}", true),
            ("{-1: 1, -1: 2}", true),
            ("{1.5: 1, 1.5: 2}", true),
            ("{None: 1, None: 2}", true),
            ("{True: 1, 1: 2}", true),
            ("{False: 1, 0: 2}", true),
            ("{True: 1, False: 2}", false),
            ("{1: 1, -1: 2}", false),
            ("{'1': 1, 1: 2}", false),
            ("{'None': 1, None: 2}", false),
            // Not constants.
            ("{n: 1, n: 2}", false),
            ("{C.n: 1, C.n: 2}", false),
            ("{n(): 1, n(): 2}", false),
            ("{(1, 2): 1, (1, 2): 2}", false),
            ("{-n: 1, -n: 2}", false),
            ("{~1: 1, ~1: 2}", false),
            ("{**n, **n}", false),
            // No dict entries.
            ("{'n', 'n'}", false),
            ("{'n': 1 for n in x}", false),
            // Each literal on its own.
            ("{'n': 1, 'm': {'n': 2}}", false),
            ("[{'n': 1}, {'n': 2}]", false),
            // Calls.
            ("g(n=1, n=2)", true),
            ("g(1, *a, n=1, **k, n=2)", true),
            ("g(n=1, N=2)", false),
            ("g(n, n)", false),
            ("g(**n, **n)", false),
            ("g(*n, *n)", false),
            ("g(n=1, m=h(n=2))", false),
            ("g(n=1)(n=2)", false),
            ("g({'n': 1}, n=2)", false),
            ("g(n == 1, n == 1)", false),
            ("lambda n=1: g(n=n)", false),
        ];
        for (value, want) in cases {
            let merged = format!("x = {value}\n");
            let got = doubled(Language::Python, ["x = g()\n"; 3], &merged);
            assert_eq!(got, want, "{value}");
        }
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let none = "x = {}\ny = {}\n";
        let one = "x = {'n': 1, 'n': 2}\ny = {}\n";
        let two = "x = {'n': 1, 'n': 2}\ny = {'n': 1, 'n': 2}\n";
        let py = |texts, merged| doubled(Language::Python, texts, merged);
        assert!(!py([one, one, one], one));
        assert!(!py([none, one, none], one));
        assert!(py([one, one, one], two));
    }

    #[test]
    fn a_pattern_is_not_a_literal() {
        let text = "match x:\n    case {'n': 1, 'n': 2}:\n        g()\n";
        assert!(!doubled(Language::Python, ["x = g()\n"; 3], text));
    }
}
