//! A name that both sides added to one TypeScript or JavaScript list of
//! bindings, at different places: the parameters of a function, a
//! destructuring pattern or an import (bead yonk-0ot91).
//!
//! ```ts
//! const {
//!   n, // ours
//!   b,
//!   n = 2, // theirs
//! } = o;
//! ```
//!
//! The line merge keeps both, and the language refuses the list (or, for the
//! parameters of a sloppy function, only the last one counts). Tree-sitter
//! accepts it. Like `local_cases`, [`doubled`] matches no list between
//! versions: it looks at a clean result and asks whether more of its lists
//! bind a name twice than the inputs explain, so a repeat that base or a side
//! already has is left alone.
//!
//! What counts is the name that is bound, not the one that is read: `a: n`
//! binds `n`, and `n as k` binds `k`. Types and defaults don't matter: the
//! same line twice is refused too. A pattern inside a list counts for that
//! list, and as a list of its own.
//!
//! An import is only seen in a whole file: `doubled_key` skips import units.
//! Two import statements are two lists, and are not compared here
//! (`git_text::imports_clash` does).
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.

use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Code to put before and after a unit so that it parses, tried in order:
/// those of `local_cases`.
pub(super) const WRAPS: [(&str, &str); 4] = [
    ("", ""),
    // A method or a field.
    ("class Y {\n", "\n}\n"),
    // A class header or an open block.
    ("", "\n}\n"),
    // The opening of a test suite.
    ("", "\n})\n"),
];

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a name twice in a list where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_bindings_ecma", merged) {
        return true;
    }
    if !matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    ) || texts[1..].contains(&merged)
        || !may_bind_twice(merged)
    {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(lang, merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(|t| repeats(lang, t)) else {
        return false;
    };
    let count = |m: &HashMap<String, usize>, name: &str| m.get(name).copied().unwrap_or(0);
    found.iter().any(|(name, &n)| {
        n > (count(&ours, name) + count(&theirs, name)).saturating_sub(count(&base, name))
    })
}

/// Whether `text` has a sign of a list that binds two names: if not, it is not
/// parsed. In doubt yes: a wrong no is a wrong clean merge.
fn may_bind_twice(text: &str) -> bool {
    /// Words that come with a list which the punctuation below can miss, such
    /// as an overload without a return type.
    const WORDS: [&str; 7] = [
        "import",
        "function",
        "constructor",
        "interface",
        "type",
        "abstract",
        "declare",
    ];
    if !text.contains(',') {
        return false;
    }
    let closes = |(at, close): (usize, &str)| {
        let rest = text.get(at + close.len()..).unwrap_or("").trim_start();
        // A comment may hide what follows.
        if rest.starts_with([':', '/']) {
            return true;
        }
        match close {
            ")" => rest.starts_with('{'),
            _ => {
                rest.starts_with("of")
                    || rest.starts_with("in")
                    || rest
                        .strip_prefix('=')
                        .is_some_and(|r| !r.starts_with(['=', '>']))
            }
        }
    };
    text.contains("=>")
        || text.match_indices([')', '}', ']']).any(closes)
        || text
            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .any(|word| WORDS.contains(&word))
}

/// For each name that a list of `text` binds more than once, how many lists
/// do. `None` if `text` parses in none of the wraps.
fn repeats(lang: Language, text: &str) -> Option<HashMap<String, usize>> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    WRAPS.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = HashMap::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            if matches!(
                node.kind(),
                "formal_parameters" | "object_pattern" | "array_pattern" | "import_clause"
            ) {
                for name in repeated(bound(node, &wrapped)) {
                    *out.entry(name.to_owned()).or_insert(0) += 1;
                }
            }
            work.extend(named_children(node));
        }
        Some(out)
    })
}

/// The names that `names` has more than once.
fn repeated(names: Vec<&str>) -> HashSet<&str> {
    let mut seen = HashSet::new();
    names.into_iter().filter(|&n| !seen.insert(n)).collect()
}

/// The names that `list` binds, in no particular order.
pub(super) fn bound<'a>(list: Node, src: &'a str) -> Vec<&'a str> {
    let mut names = Vec::new();
    let mut work = vec![list];
    while let Some(node) = work.pop() {
        let field = |name: &str| node.child_by_field_name(name);
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                names.extend(src.get(node.byte_range()));
            }
            "formal_parameters" | "object_pattern" | "array_pattern" | "rest_pattern"
            | "import_clause" | "named_imports" | "namespace_import" => {
                work.extend(named_children(node));
            }
            // Not the decorators, the type or the default.
            "required_parameter" | "optional_parameter" => work.extend(field("pattern")),
            "assignment_pattern" | "object_assignment_pattern" => work.extend(field("left")),
            "pair_pattern" => work.extend(field("value")),
            "import_specifier" => work.extend(field("alias").or_else(|| field("name"))),
            // `this`, a comment, or a target such as `a.b`, which binds nothing.
            _ => {}
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::{merge_files, MergeOptions, MergeOutcome};
    use std::path::Path;

    const TS: Language = Language::TypeScript;
    const JS: Language = Language::JavaScript;
    const ALL: [Language; 3] = [TS, Language::Tsx, JS];

    /// Whether `merged` is refused when no input has any list.
    fn new_repeat(lang: Language, merged: &str) -> bool {
        doubled(lang, [""; 3], merged)
    }

    fn assert_refused(base: &str, ours: &str, theirs: &str) {
        for (a, b) in [(ours, theirs), (theirs, ours)] {
            let got = merge_files(Path::new("f.ts"), base, a, b, &MergeOptions::default());
            assert!(matches!(got, Ok(MergeOutcome::Conflict { .. })), "{got:?}");
        }
    }

    #[test]
    fn renamed_container() {
        let base = "\
class Kind {
  m(
    alpha: string,
    bravo: string,
    delta: string,
    gamma: string,
    kappa: string,
    omega: string,
    sigma: string,
    theta: string,
  ) {
    return 1;
  }
}
";
        let ours = base
            .replace("alpha: string,\n", "alpha: string,\n    twice: string,\n")
            .replace("Kind", "Renamed");
        let theirs = base.replace("theta: string,\n", "theta: string,\n    twice: number,\n");
        assert_refused(base, &ours, &theirs);
    }

    #[test]
    fn list_in_function() {
        let base = "\
function f(x) {
  const {
    alpha,
    bravo,
    delta,
    gamma,
    kappa,
    omega,
    sigma,
    theta,
  } = x;
  return 1;
}
";
        let ours = base.replace("alpha,\n", "alpha,\n    twice,\n");
        let theirs = base.replace("theta,\n", "theta,\n    other: twice,\n");
        assert_refused(base, &ours, &theirs);
    }

    #[test]
    fn names_bound_twice() {
        for text in [
            "const {a: n, n} = o;",
            "const {n, n = 2} = o;",
            "const {n, a: n = 2} = o;",
            "const {n, ...n} = o;",
            "const {n, a: {n}} = o;",
            "const {a: {n, n}} = o;",
            "const {n, /* c */ n} = o;",
            "const [n, n] = o;",
            "const [n, , [n] = []] = o;",
            "for (const {n, n} of o) {}",
            "for (const [n, n] in o) {}",
            "try {} catch ({n, n}) {}",
            "function f({n}, n) {}",
            "function f(n, n = 1) {}",
            "function f(n, ...n) {}",
            "const f = (n, n) => 1;",
            "import n, {n} from 'x';",
            "import n, * as n from 'x';",
            "import {n, m as n} from 'x';",
        ] {
            for lang in ALL {
                assert!(new_repeat(lang, text), "{text} ({lang:?})");
            }
        }
        for text in [
            "function f(n: A, n?: B) {}",
            "class C { constructor(private n: A, n?: B) {} }",
            "class C { m(@D() n: A, n: B): void {} }",
            "interface I { m(n: A, n: B) }",
            "type F = (n: A, n: B) => C;",
            "declare function f(n: A, n: B);",
            "import {type n, n} from 'x';",
            "import type {n, m as n} from 'x';",
        ] {
            for lang in [TS, Language::Tsx] {
                assert!(new_repeat(lang, text), "{text} ({lang:?})");
            }
        }
    }

    #[test]
    fn names_bound_once() {
        for text in [
            "",
            "const {n: a, n: b} = o;",
            "const {n = 1, m = n} = o;",
            "const {[n]: a, n} = o;",
            "[a.n, b.n, n] = o;",
            "function f(a = n, n) {}",
            "function f(n) {} function g(n, a) {}",
            "function f(a, n) { const {n: b, c} = a; }",
            "function f(a = (n, b) => n, n) {}",
            "import {n as k, n} from 'x';",
            "import {n, a} from 'x'; import {m as n, b} from 'y';",
            "function f() { const {n, a} = o; } function g() { const {n, a} = o; }",
            "const a = {n, n};",
            "f(n, n); const g = (a, b) => 1;",
        ] {
            for lang in ALL {
                assert!(!new_repeat(lang, text), "{text} ({lang:?})");
            }
        }
        for text in [
            "function f(a: (n: X) => Y, n: Z) {}",
            "function f(this: n, n: Z) {}",
            "function f(@D(n) a: n, n: Z) {}",
            "function f(n: A, b: B); function f(n: B, b: A) {}",
        ] {
            assert!(!new_repeat(TS, text), "{text}");
        }
        let python = Language::Python;
        assert!(!new_repeat(python, "const {n, n} = o;"));
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "function f($) {}\n",
            "}\n\nfunction f($) {}\n",
            "  m($) {}\n",
            "  }\n\n  async m($) {}\n",
            "  m($): void;\n",
            "  constructor($);\n",
            "  private readonly m = ($) => 1;\n",
            "class C {\n  m($) {}\n",
            "describe('x', () => {\n  function f($) {}\n",
        ] {
            let fill = |list: &str| text.replace('$', list);
            let texts = ["b: B", "n: X, b: B", "b: B, n: Y"].map(fill);
            let texts = texts.each_ref().map(String::as_str);
            assert!(doubled(TS, texts, &fill("n: X, b: B, n: Y")), "{text}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        let once = "function f(n, a) {}";
        let twice = "function f(n, a, n) {}";
        assert!(doubled(TS, [once; 3], twice));
        assert!(!doubled(TS, [once; 3], "function f(n, a, n) { ("));
        for broken in 0..3 {
            let mut texts = [once; 3];
            texts[broken] = "function f(n, (";
            assert!(!doubled(TS, texts, twice), "{broken}");
        }
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let once = "function f(n, a) {}\n";
        let twice = "function f(n, n) {}\n";
        // Another edit, so that the result is not one of the sides.
        let edited = "function f(n, n) { g(); }\n";
        let two = "function f(n, n) {}\nconst {n, m: n} = o;\n";
        for (texts, merged, want) in [
            ([twice; 3], edited, false),
            ([once, twice, once], edited, false),
            ([once, once, twice], edited, false),
            ([once, twice, twice], edited, false),
            ([once; 3], edited, true),
            ([twice; 3], two, true),
            ([once, twice, once], two, true),
            ([once, twice, once], twice, false),
        ] {
            for lang in ALL {
                assert_eq!(doubled(lang, texts, merged), want, "{texts:?} {merged}");
            }
        }
    }

    #[test]
    fn only_text_that_may_have_a_list_is_parsed() {
        for (text, want) in [
            ("", false),
            ("const a = 1;", false),
            ("f(a, b);", false),
            ("const a = {b, c};", false),
            ("const a = [b, c];", false),
            ("if (a[0] == b) f(a, b);", false),
            ("function f(a) {}", false),
            ("const prototype = f(a, b);", false),
            ("function f(a, b)", true),
            ("m(a, b) {", true),
            ("m(a, b)\n  : void;", true),
            ("m(a, b) /* c */ {", true),
            ("constructor(a, b);", true),
            ("(a, b) => 1", true),
            ("const {a, b} = o;", true),
            ("const {a, b}={}", true),
            ("const {a, b}: T = o;", true),
            ("const {a, b} // c\n = o;", true),
            ("const [a, b] = o;", true),
            ("for (const [a, b] of o)", true),
            ("for (const [a, b] in o)", true),
            ("import {a, b} from 'x';", true),
            ("interface I { m(a, b) }", true),
            ("type T = { m(a, b) }", true),
            ("abstract m(a, b);", true),
            ("declare class C { m(a, b) }", true),
        ] {
            assert_eq!(may_bind_twice(text), want, "{text}");
        }
    }
}
