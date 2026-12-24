//! A `case` that both sides added to one `switch`, at different places (bead
//! yonk-dmeoz).
//!
//! ```ts
//! switch (x) {
//!   case 'n': return 10; // ours
//!   case 'b': return 1;
//!   case 'n': return 90; // theirs
//! }
//! ```
//!
//! The line merge keeps both, and only the first can ever match: the other
//! side's branch is silently dead. Like `local_literal`, [`doubled`] matches
//! no `switch` between versions: it looks at a clean result and asks whether
//! more of its switches repeat a case than the inputs explain, so two switches
//! in one function are never mixed up, and a repeat that base or a side
//! already has is left alone. The bodies don't matter: the same case is
//! refused with the same body too.
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.
//!
//! A language needs [`Rules`]: a module like [`ecma`] and an arm in [`rules`].

use super::{local_cases_go, local_cases_java, local_cases_python, local_cases_rust};
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// How to read the switches of one language.
pub(super) struct Rules {
    /// The word every switch has: text without it is not parsed.
    pub(super) keyword: &'static str,
    /// Code to put before and after a unit so that it parses, tried in order:
    /// a unit may be a class member or only the opening of a block. Empty if
    /// the language is not checked yet.
    pub(super) wraps: &'static [(&'static str, &'static str)],
    /// The cases of one switch whose value is certain, spelled so that equal
    /// values are equal text, or `None` for a node that is no switch.
    pub(super) cases: fn(Node, &str) -> Option<Vec<String>>,
}

/// The rules for `lang`, if it has switches.
fn rules(lang: Language) -> Option<&'static Rules> {
    match lang {
        Language::TypeScript | Language::Tsx | Language::JavaScript => Some(&ecma::RULES),
        Language::Python => Some(&local_cases_python::RULES),
        Language::Go => Some(&local_cases_go::RULES),
        // These have no constant.
        _ => match lang.name() {
            "rust" => Some(&local_cases_rust::RULES),
            "java" => Some(&local_cases_java::RULES),
            _ => None,
        },
    }
}

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a case twice in a switch where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    let Some(rules) = rules(lang) else {
        return false;
    };
    if rules.wraps.is_empty() || !merged.contains(rules.keyword) {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(rules, lang, merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(|t| repeats(rules, lang, t)) else {
        return false;
    };
    let count = |m: &HashMap<String, usize>, key: &str| m.get(key).copied().unwrap_or(0);
    found.iter().any(|(key, &n)| {
        n > (count(&ours, key) + count(&theirs, key)).saturating_sub(count(&base, key))
    })
}

/// For each case that a switch of `text` repeats, how many switches do.
/// `None` if `text` parses in none of the wraps.
fn repeats(rules: &Rules, lang: Language, text: &str) -> Option<HashMap<String, usize>> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    rules.wraps.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = HashMap::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            for key in (rules.cases)(node, &wrapped).map_or_else(HashSet::new, repeated) {
                *out.entry(key).or_insert(0) += 1;
            }
            work.extend(named_children(node));
        }
        Some(out)
    })
}

/// The cases that `cases`, those of one switch, has more than once.
fn repeated(cases: Vec<String>) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut twice = HashSet::new();
    for case in cases {
        if seen.contains(&case) {
            twice.insert(case);
        } else {
            seen.insert(case);
        }
    }
    twice
}

/// TypeScript and JavaScript.
mod ecma {
    use super::Rules;
    use crate::parse::named_children;
    use tree_sitter::Node;

    pub(super) const RULES: Rules = Rules {
        keyword: "switch",
        // Those of `local_literal`.
        wraps: &[
            ("", ""),
            // A method or a field.
            ("class Y {\n", "\n}\n"),
            // A class header or an open block.
            ("", "\n}\n"),
            // The opening of a test suite.
            ("", "\n})\n"),
        ],
        cases,
    };

    /// Only the direct cases: a nested `switch` is one of its own.
    fn cases(node: Node, src: &str) -> Option<Vec<String>> {
        (node.kind() == "switch_body").then(|| {
            named_children(node)
                .into_iter()
                .filter(|n| n.kind() == "switch_case")
                .filter_map(|n| key(n, src))
                .collect()
        })
    }

    fn is_comment(node: Node) -> bool {
        matches!(node.kind(), "comment" | "html_comment")
    }

    /// What a case compares with, close to `case_key` in
    /// `checks/cases_ecma.rs`: `None` for anything but a literal or a dotted
    /// name, as other expressions may give a new value each time.
    fn key(case: Node, src: &str) -> Option<String> {
        let mut cursor = case.walk();
        let mut value = case
            .children(&mut cursor)
            .take_while(|n| n.kind() != ":")
            .find(|n| n.is_named() && !is_comment(*n))?;
        while value.kind() == "parenthesized_expression" {
            value = named_children(value)
                .into_iter()
                .find(|n| !is_comment(*n))?;
        }
        let text = src.get(value.byte_range())?;
        match value.kind() {
            // Either quote, but never equal to a number or a name.
            "string" if !text.contains('\\') => {
                let content = text.get(1..text.len().checked_sub(1)?)?;
                Some(format!("\"{content}"))
            }
            "string" | "number" | "true" | "false" | "null" | "undefined" => Some(text.to_owned()),
            // `NaN` equals nothing, itself included.
            "identifier" => (text != "NaN").then(|| text.to_owned()),
            "unary_expression" => {
                let argument = value.child_by_field_name("argument")?;
                let negative = value.child_by_field_name("operator")?.kind() == "-"
                    && argument.kind() == "number";
                let number = src.get(argument.byte_range())?;
                negative.then(|| format!("-{number}"))
            }
            "member_expression" => dotted_name(value, src),
            _ => None,
        }
    }

    /// `a.b.c` or `this.a.b`, without whitespace and comments.
    fn dotted_name(mut node: Node, src: &str) -> Option<String> {
        let mut names = Vec::new();
        while node.kind() == "member_expression" {
            let mut cursor = node.walk();
            if node
                .children(&mut cursor)
                .any(|c| matches!(c.kind(), "optional_chain" | "?."))
            {
                return None;
            }
            names.push(src.get(node.child_by_field_name("property")?.byte_range())?);
            node = node.child_by_field_name("object")?;
        }
        if !matches!(node.kind(), "identifier" | "this") {
            return None;
        }
        names.push(src.get(node.byte_range())?);
        names.reverse();
        Some(names.join("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TS: Language = Language::TypeScript;

    /// `text` with `$` replaced by the cases of base, ours, theirs and the
    /// merge of both.
    fn filled(lang: Language, text: &str) -> bool {
        let [b, o, t, m] = [
            "case 2: b();",
            "case 1: a(); case 2: b();",
            "case 2: b(); case 1: c();",
            "case 1: a(); case 2: b(); case 1: c();",
        ]
        .map(|cases| text.replace('$', cases));
        doubled(lang, [&b, &o, &t], &m)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "function f() { switch (x) { $ } }\n",
            "}\n\nfunction f() { switch (x) { $ } }\n",
            "  m() { switch (x) { $ } }\n",
            "  private readonly m = () => { switch (x) { $ } };\n",
            "  }\n\n  async m() { switch (x) { $ } }\n",
            "@Component(() => { switch (x) { $ } })\nclass C {\n",
            "describe('x', () => {\n  switch (x) { $ }\n",
        ] {
            assert!(filled(TS, text), "{text}");
        }
        for lang in [Language::Tsx, Language::JavaScript] {
            assert!(filled(lang, "switch (x) { $ }\n"), "{lang:?}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        assert!(!filled(TS, "function f( { switch (x) { $ }"));
        let one = "switch (x) { case 1: }";
        let twice = "switch (x) { case 1: case 1: }";
        assert!(doubled(TS, [one, one, one], twice));
        assert!(!doubled(TS, ["switch (x) { (", one, one], twice));
        assert!(!doubled(TS, ["", "", ""], ""));
        for name in ["python", "rust", "go", "java"] {
            let lang = Language::from_name(name).expect(name);
            assert!(!filled(lang, "switch (x) { $ }\n"), "{name}");
        }
    }

    #[test]
    fn keys() {
        let cases = [
            ("'n'", "'n'", true),
            ("'n'", "\"n\"", true),
            ("''", "\"\"", true),
            ("'\\n'", "'\\n'", true),
            ("9", "(9)", true),
            ("9", "((/* a */ 9))", true),
            ("9", "/* a */ 9", true),
            ("9", "9 /* a */", true),
            ("-1", "- 1", true),
            ("true", "true", true),
            ("null", "null", true),
            ("undefined", "undefined", true),
            ("A", "A", true),
            ("A.B", "A . /* c */ B", true),
            ("this.a.b", "this.a.b", true),
            ("1", "'1'", false),
            ("1", "-1", false),
            ("n", "'n'", false),
            ("A.B", "'A.B'", false),
            ("A.B", "A.C", false),
            ("'a b'", "'ab'", false),
            ("NaN", "NaN", false),
            ("+1", "+1", false),
            ("!a", "!a", false),
            ("-a", "-a", false),
            ("f()", "f()", false),
            ("f().a", "f().a", false),
            ("a?.b", "a?.b", false),
            ("a?.b.c", "a?.b.c", false),
            ("a[0]", "a[0]", false),
            ("`n`", "`n`", false),
            ("(a, b)", "(a, b)", false),
        ];
        for (one, two, want) in cases {
            let merged = format!("switch (x) {{ case {one}: a(); case {two}: b(); }}");
            let got = doubled(TS, ["switch (x) {}"; 3], &merged);
            assert_eq!(got, want, "{one} and {two}");
        }
    }

    #[test]
    fn a_nested_switch_counts_by_itself() {
        let merged = "switch (x) { case 1: switch (y) { case 1: } }";
        assert!(!doubled(TS, [""; 3], merged));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let none = "switch (x) {} switch (y) {}";
        let one = "switch (x) { case 1: case 1: } switch (y) {}";
        let two = "switch (x) { case 1: case 1: } switch (y) { case 1: case 1: }";
        assert!(!doubled(TS, [one, one, one], one));
        assert!(!doubled(TS, [none, one, none], one));
        assert!(doubled(TS, [one, one, one], two));
    }
}
