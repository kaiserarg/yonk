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
//! A `default:` that both sides add is refused the same way (bead yonk-abn6q):
//! two in one `switch` are a syntax error, but tree-sitter accepts them.
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.
//!
//! A language needs [`Rules`]: a module like [`ecma`] and an arm in [`rules`].

use super::{
    doubled_csharp::{self, Rule},
    local_cases_csharp, local_cases_go, local_cases_java, local_cases_python, local_cases_rust,
};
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
    /// values are equal text, and its `default` if the language's rules read
    /// it. `None` for a node that is no switch.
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
            "csharp" => Some(&local_cases_csharp::RULES),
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
    if lang.name() == "csharp" {
        return doubled_csharp::doubled(lang, &[Rule::Case], texts, merged);
    }
    unexplained(rules, lang, texts, merged)
}

/// Whether the C# code `text` may hold a switch.
pub(super) fn csharp_may_repeat(text: &str) -> bool {
    text.contains(local_cases_csharp::RULES.keyword)
}

/// The cases that `node` has more than once, if it is a switch of `src`, which
/// is C#.
pub(super) fn csharp_repeated(node: Node, src: &str) -> Vec<(&'static str, String)> {
    let cases = (local_cases_csharp::RULES.cases)(node, src);
    let cases = cases.map_or_else(HashSet::new, repeated);
    cases.into_iter().map(|case| ("case", case)).collect()
}

/// [`doubled`] for a text that may hold a switch.
fn unexplained(rules: &Rules, lang: Language, texts: [&str; 3], merged: &str) -> bool {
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

    /// Only the direct cases and `default`s: a nested `switch` is one of its
    /// own.
    fn cases(node: Node, src: &str) -> Option<Vec<String>> {
        (node.kind() == "switch_body").then(|| {
            named_children(node)
                .into_iter()
                .filter_map(|n| match n.kind() {
                    "switch_case" => key(n, src),
                    // The colon keeps it apart from every key of a case: names
                    // and numbers have none, and strings start with a quote.
                    "switch_default" => Some("default:".to_owned()),
                    _ => None,
                })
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
    use crate::line::DiffAlgorithm;
    use crate::merge::{merge_files, MergeOptions, MergeOutcome};
    use std::path::Path;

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

    #[test]
    fn keys_of_default() {
        for (cases, want) in [
            ("default: a(); default: b();", true),
            ("default: a(); default: a();", true),
            ("default: default:", true),
            ("default /* c */ : a(); case 1: default: b();", true),
            ("default: a(); case 'default:': b();", false),
            ("default: a(); case A.default: b();", false),
            ("case 1: a(); default: b();", false),
        ] {
            let merged = format!("switch (x) {{ {cases} }}");
            for lang in [TS, Language::Tsx, Language::JavaScript] {
                let got = doubled(lang, ["switch (x) {}"; 3], &merged);
                assert_eq!(got, want, "{cases} ({lang:?})");
            }
        }
    }

    #[test]
    fn a_nested_default_counts_by_itself() {
        let merged = "switch (x) { default: switch (y) { default: } }";
        assert!(!doubled(TS, [""; 3], merged));
    }

    #[test]
    fn repeated_defaults_of_the_inputs_are_explained() {
        let none = "switch (x) {} switch (y) {}";
        let one = "switch (x) { default: default: } switch (y) {}";
        let two = "switch (x) { default: default: } switch (y) { default: default: }";
        assert!(!doubled(TS, [one, one, one], one));
        assert!(!doubled(TS, [none, one, none], one));
        assert!(doubled(TS, [one, one, one], two));
    }

    const D1: &str = "default: return 10;";
    const D9: &str = "default: return 90;";
    const FUNCTION: &str = "export function f(x) {\n  switch (x) {\n$  }\n}\n";
    const SHELLS: [(&str, &str); 3] = [
        ("function", FUNCTION),
        (
            "method",
            "class C {\n  m(x) {\n    switch (x) {\n$    }\n  }\n}\n",
        ),
        (
            "nested switch",
            "function f(x, y) {\n  switch (y) {\n    case 'z':\n      switch (x) {\n$      }\n    default: return 0;\n  }\n}\n",
        ),
    ];

    /// `shell` with `$` replaced by four cases, `first` before and `last`
    /// after them.
    fn fill(shell: &str, first: &str, last: &str) -> String {
        let cases: String = [
            first,
            "case 'b': return 1;",
            "case 'c': return 2;",
            "case 'd': return 3;",
            "case 'e': return 4;",
            last,
        ]
        .iter()
        .filter(|case| !case.is_empty())
        .map(|case| format!("    {case}\n"))
        .collect();
        shell.replace('$', &cases)
    }

    /// Merge as TypeScript and JavaScript, in both side orders, with the
    /// default diff and with the merge driver's (histogram).
    fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
        for path in ["a.ts", "a.js"] {
            for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                for (order, a, b) in [("as is", ours, theirs), ("swapped", theirs, ours)] {
                    let mut opts = MergeOptions::default();
                    opts.line.diff_algorithm = diff;
                    let got = merge_files(Path::new(path), base, a, b, &opts)
                        .expect("merge never errors");
                    check(&format!("{path}, {order}, {diff:?}"), got);
                }
            }
        }
    }

    fn assert_clean(name: &str, texts: [&str; 3], want: &str) {
        each_way(texts, |how, got| match got {
            MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
            MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
        });
    }

    fn assert_conflict(name: &str, texts: [&str; 3], holds: [&str; 2]) {
        each_way(texts, |how, got| match got {
            MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
            MergeOutcome::Conflict { merged, conflicts } => {
                assert!(conflicts > 0, "{name} ({how})");
                for part in holds {
                    assert!(merged.contains(part), "{name} ({how}): no {part}\n{merged}");
                }
            }
        });
    }

    #[test]
    fn a_default_of_both_sides_conflicts() {
        for (name, shell) in SHELLS {
            let base = fill(shell, "", "");
            let first = fill(shell, D1, "");
            assert_conflict(name, [&base, &first, &fill(shell, "", D9)], [D1, D9]);
            // At one place.
            assert_conflict(name, [&base, &first, &fill(shell, D9, "")], [D1, D9]);
        }
    }

    #[test]
    fn a_default_with_one_body_is_never_there_twice() {
        for (name, shell) in SHELLS {
            let base = fill(shell, "", "");
            let texts = [&base, &fill(shell, D1, ""), &fill(shell, "", D1)];
            each_way(texts.map(String::as_str), |how, got| {
                if let MergeOutcome::Clean(text) = got {
                    assert_eq!(text.matches(D1).count(), 1, "{name} ({how})\n{text}");
                }
            });
        }
    }

    #[test]
    fn a_default_of_one_side_merges_clean() {
        let new = "case 'n': return 90;";
        for (name, shell) in SHELLS {
            let base = fill(shell, "", "");
            let texts = [&base, &fill(shell, D1, ""), &fill(shell, "", new)];
            assert_clean(name, texts.map(String::as_str), &fill(shell, D1, new));
        }
    }

    #[test]
    fn a_default_in_each_of_two_switches_merges_clean() {
        let text = |first: &str, last: &str| {
            let one = fill("  switch (x) {\n$  }\n", first, "");
            let two = fill("  switch (y) {\n$  }\n", "", last);
            format!("function f(x, y) {{\n{one}  g();\n{two}}}\n")
        };
        assert_clean(
            "two switches",
            [&text("", ""), &text(D1, ""), &text("", D9)],
            &text(D1, D9),
        );
    }

    #[test]
    fn two_defaults_of_base_are_left_alone() {
        let base = fill(FUNCTION, D1, D9);
        let ours = base.replace("return 1;", "return 11;");
        let theirs = base.replace("return 4;", "return 44;");
        let want = ours.replace("return 4;", "return 44;");
        assert_clean("base has two", [&base, &ours, &theirs], &want);
    }
}
