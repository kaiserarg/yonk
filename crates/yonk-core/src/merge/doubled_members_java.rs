//! A name that both sides added to one Java list, at different places (bead
//! yonk-vd101).
//!
//! ```java
//! class T { // ours renamed it from S
//!     int n; // ours
//!     int b;
//!     String n; // theirs
//! }
//! ```
//!
//! The fields of a class are units of their own, so the entity merge sees
//! both. When a side renames the class, the merge falls back to lines, which
//! keeps both. The components of a record, the elements of an annotation type
//! and the arguments of an annotation are always merged by lines. Java
//! compiles none of the results.
//!
//! Like `go_struct_fields`, [`doubled`] matches no lists between versions: it
//! asks whether more lists of a clean result repeat a name than the inputs
//! explain. It can only refuse a clean result, never make one, and text that
//! doesn't parse is not judged.
//!
//! Methods never count: overloads share a name on purpose, and so may a field
//! and a method. The constants of an `enum` are not checked yet.

use super::local_cases_java;
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// What a name is in its list (a field and an element may share one), and the
/// name.
type Key<'a> = (&'static str, &'a str);

/// How many lists hold each name more than once.
type Repeats = HashMap<(&'static str, String), usize>;

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a name twice in a list where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_members_java", merged) {
        return true;
    }
    if lang.name() != "java" || !may_repeat(merged) {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(lang, merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(|t| repeats(lang, t)) else {
        return false;
    };
    found.iter().any(|(key, &n)| {
        let count = |m: &Repeats| m.get(key).copied().unwrap_or(0);
        n > (count(&ours) + count(&theirs)).saturating_sub(count(&base))
    })
}

/// Whether one word of `text` stands twice where a list can declare it: if
/// not, `text` is not parsed. Comments and strings are read too: a word too
/// many costs a parse, one too few a wrong clean merge.
fn may_repeat(text: &str) -> bool {
    // No operator is outside ASCII, so what is there belongs to a name.
    let is_word = |c: char| match c {
        '_' | '$' => true,
        _ if c.is_ascii() => c.is_ascii_alphanumeric(),
        _ => !c.is_whitespace(),
    };
    let elements = text.contains("@interface");
    let mut seen = HashSet::new();
    let mut rest = text;
    // The word that ends where `rest` starts.
    let mut last_word = "";
    while let Some(start) = rest.find(is_word) {
        let (gap, from) = rest.split_at(start);
        let (word, after) = from.split_at(from.find(|c| !is_word(c)).unwrap_or(from.len()));
        rest = after;
        let before = gap.trim_end_matches([' ', '\t']);
        let previous = std::mem::replace(&mut last_word, word);
        if word.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let mut next = after.trim_start().chars();
        let next = (next.next(), next.next());
        let ends_name = match next.0 {
            Some(';' | ',' | ')' | '[' | '/') => true,
            Some('=') => next.1 != Some('='),
            Some('(') => elements,
            _ => false,
        };
        // On the line of the word only: a `//` comment may end above it.
        let is_value = if before.is_empty() {
            matches!(previous, "return" | "throw")
        } else {
            before.ends_with('=')
                || (before.ends_with('.') && !before.ends_with("..."))
                || (before.ends_with('(') && !matches!(next.0, Some('=' | '/')))
        };
        if ends_name && !is_value && !seen.insert(word) {
            return true;
        }
    }
    false
}

/// For each name that a list of `text` repeats, how many lists do. `None` if
/// `text` parses in none of the wraps.
fn repeats(lang: Language, text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    let wraps = local_cases_java::RULES.wraps;
    wraps.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = Repeats::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            let mut seen = HashSet::new();
            let again: HashSet<Key> = names(node, &wrapped)
                .into_iter()
                .filter(|&key| key.1 != "_" && !seen.insert(key))
                .collect();
            for (kind, name) in again {
                *out.entry((kind, name.to_owned())).or_insert(0) += 1;
            }
            work.extend(named_children(node));
        }
        Some(out)
    })
}

/// The names that `node` declares, if it is a list whose names must differ. A
/// nested type is a list of its own.
fn names<'a>(node: Node, src: &'a str) -> Vec<Key<'a>> {
    let is_list = match node.kind() {
        "class_body"
        | "interface_body"
        | "annotation_type_body"
        | "enum_body_declarations"
        | "annotation_argument_list" => true,
        // Those of a method are left to the compiler.
        "formal_parameters" => node
            .parent()
            .is_some_and(|p| p.kind() == "record_declaration"),
        _ => false,
    };
    let mut out = Vec::new();
    if !is_list {
        return out;
    }
    let mut add = |kind, name: Option<Node>| {
        out.extend(name.and_then(|n| Some((kind, src.get(n.byte_range())?))));
    };
    for item in named_children(node) {
        match item.kind() {
            "field_declaration" | "constant_declaration" => {
                // `int a, n;` has two.
                for d in item.children_by_field_name("declarator", &mut item.walk()) {
                    add("field", d.child_by_field_name("name"));
                }
            }
            "annotation_type_element_declaration" => {
                add("element", item.child_by_field_name("name"));
            }
            "formal_parameter" => add("component", item.child_by_field_name("name")),
            "spread_parameter" => {
                let declarator = named_children(item)
                    .into_iter()
                    .find(|n| n.kind() == "variable_declarator");
                add(
                    "component",
                    declarator.and_then(|d| d.child_by_field_name("name")),
                );
            }
            "element_value_pair" => add("key", item.child_by_field_name("key")),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::assert_asked;
    use super::*;

    fn java() -> Language {
        Language::from_name("java").unwrap()
    }

    /// Whether `text` is refused, with `$` replaced by the entries of base,
    /// ours, theirs and the merge of both.
    fn filled(text: &str, [first, b, last]: [&str; 3]) -> bool {
        let [b, o, t, m] = [
            b.to_owned(),
            [first, b].concat(),
            [b, last].concat(),
            [first, b, last].concat(),
        ]
        .map(|entries| text.replace('$', &entries));
        doubled(java(), [&b, &o, &t], &m)
    }

    const FIELDS: [&str; 3] = ["int n;\n", "int b;\n", "String n;\n"];
    const KEYS: [&str; 3] = ["n = 1,\n", "b = 2,\n", "n = 3,\n"];
    const PARTS: [&str; 3] = ["int n,\n", "int b,\n", "String n,\n"];

    #[test]
    fn a_name_twice_in_each_list() {
        for (text, entries) in [
            // Whole files, and units that parse in each wrap.
            ("package p;\n\nclass S {\n$}\n", FIELDS),
            ("class S {\n$", FIELDS),
            ("}\n\nclass S {\n$}\n", FIELDS),
            ("class O {\n  static class S {\n$  }\n}\n", FIELDS),
            ("class O {\n  Object o = new Object() {\n$  };\n}\n", FIELDS),
            (
                "class O {\n  void f() {\n  class S {\n$  }\n  }\n}\n",
                FIELDS,
            ),
            ("void f() {\n  class S {\n$  }\n}\n", FIELDS),
            ("enum S {\n  A, B;\n$}\n", FIELDS),
            (
                "interface S {\n$}\n",
                ["int n = 1;", "int b = 2;", "long n = 3;"],
            ),
            (
                "@interface S {\n$}\n",
                ["int n = 1;", "int b = 2;", "long n = 3;"],
            ),
            (
                "@interface S {\n$}\n",
                ["int n();", "int b();", "long n() default 3;"],
            ),
            ("record S(\n$int z) {}\n", PARTS),
            ("record S(\n$int z) {\n", PARTS),
            ("record S($) {}\n", ["int n, ", "int b", ", int... n"]),
            (
                "record S(int b$) {}\n",
                [", int n", ", int c", ", @A(1) int n"],
            ),
            ("@A(\n$z = 1)\nclass S {}\n", KEYS),
            ("@A(\n$z = 1)\nclass S {\n", KEYS),
            ("@A(\n$z = 1)\nvoid f() {}\n", KEYS),
            ("@A(\n$z = 1)\nS(int a) {\n  this.a = a;\n}\n", KEYS),
            ("@A(\n$z = 1)\nRED(1) {\n  void f() {}\n},\n", KEYS),
            ("@A($)\nclass S {}\n", ["n = 1, ", "b = 2", ", n = 3"]),
            ("@A(@B(\n$z = 1))\nclass S {}\n", KEYS),
            // How a field can be written.
            (
                "class S {\n$}\n",
                ["int a, n;\n", "int b;\n", "int n = 2, c;\n"],
            ),
            ("class S {\n$}\n", ["int n[];\n", "", "final int n = 2;\n"]),
            (
                "class S {\n$}\n",
                ["int /* c */ n /* c */;\n", "", "int // c\n n // c\n;\n"],
            ),
            (
                "class S {\n$}\n",
                ["int \u{fc}\u{304};\n", "", "long \u{fc}\u{304};\n"],
            ),
        ] {
            assert!(filled(text, entries), "{text} {entries:?}");
            let crlf = entries.map(|e| e.replace('\n', "\r\n"));
            let crlf = crlf.each_ref().map(String::as_str);
            assert!(filled(&text.replace('\n', "\r\n"), crlf), "CRLF: {text}");
        }
    }

    #[test]
    fn what_is_no_repeat_is_left_alone() {
        for merged in [
            "",
            "class S { int n; int m; }",
            "class S { int n; int N; }",
            "class S { void n(int a) {} void n(long a) {} }",
            "class S { int n; int n() { return n; } }",
            "class S { S(int n) { this.n = n; } S(long n) { this.n = n; } int n; }",
            "class S { void f(int n) {} void g(int n) { int m = n; } }",
            "class S { int n; } class T { int n; }",
            "class S { int n; class T { int n; } }",
            "class S { int n; Object o = new Object() { int n; }; }",
            "@A(n = 1) class S { @A(n = 1) int b; }",
            "@A(n = 1, b = @B(n = 1)) class S {}",
            "record S(int n) { static int m; S(int n, int m) { this(n); } }",
            "@interface S { int n = 1; int n(); }",
            // Not checked yet.
            "enum S { N, N; }",
            // What can't be read.
            "class S { int n; int n; ) }",
        ] {
            assert!(!doubled(java(), ["", "", ""], merged), "{merged}");
        }
        let twice = "class S { int n; int n; }";
        assert!(doubled(java(), ["", "", ""], twice));
        assert!(!doubled(Language::TypeScript, ["", "", ""], twice));
        // An input that can't be read explains nothing: no judgement.
        for i in 0..3 {
            let mut texts = [""; 3];
            texts[i] = "class S { int n; ) }";
            assert!(!doubled(java(), texts, twice), "{i}");
        }
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let once = "class S { int n; }";
        let twice = "class S { int n; int n; }";
        let both = "class S { int n; int n; } class T { int n; int n; }";
        for (texts, merged, want) in [
            ([twice, twice, twice], twice, false),
            ([once, twice, once], twice, false),
            ([once, once, twice], twice, false),
            ([once, twice, twice], twice, false),
            ([once, once, once], twice, true),
            // Both sides removed it.
            ([twice, once, once], twice, true),
            ([twice, twice, twice], both, true),
            ([once, twice, once], both, true),
        ] {
            assert_eq!(doubled(java(), texts, merged), want, "{texts:?} {merged}");
        }
    }

    #[test]
    fn the_sign_of_a_repeat() {
        for (text, want) in [
            ("", false),
            ("int n; int m;", false),
            ("int n; long n;", true),
            ("int n = 1; int n;", true),
            ("int n[]; int a, n;", true),
            ("(int n, int... n)", true),
            ("(int n, int ... n)", true),
            ("@A(n = 1, n = 2)", true),
            ("@A(n /* c */ = 1, n = 2)", true),
            ("int n // c\n; int n;", true),
            // The line above may end in a comment.
            ("int // a =\n n; int // return\n n;", true),
            ("int // a.\n n; int // (\n n;", true),
            // Values and calls.
            ("n == 1; n == 2;", false),
            ("a = n; b = n;", false),
            ("return n; return n; throw n; throw n;", false),
            ("a.n; b.n; a. n;", false),
            ("f(n); g(n, 1);", false),
            ("return 1; return 1; f(1, 1);", false),
            ("n(); n();", false),
            ("@interface A { int n(); long n(); }", true),
        ] {
            assert_eq!(may_repeat(text), want, "{text}");
        }
    }

    #[test]
    fn only_a_text_with_the_sign_is_parsed() {
        let parses = |merged: &str| {
            let count = || crate::parse::CACHED_PARSES.with(|n| n.get());
            let before = count();
            assert!(!doubled(java(), [merged; 3], merged), "{merged}");
            count() - before
        };
        let methods = "class S {\n  int a() { return 1; }\n  int b() { return 1; }\n}\n";
        assert_eq!(parses(methods), 0);
        assert_eq!(parses("class S { int a; int b; }"), 0);
        // `n` is a field and a parameter: the inputs are still not parsed.
        assert_eq!(parses("class S { int n; void f(int n) {} }"), 1);
    }

    #[test]
    fn renamed_container() {
        let base = "\
enum Kind {
    ALPHA,
    BRAVO,
    DELTA,
    GAMMA,
    KAPPA,
    OMEGA,
    SIGMA,
    THETA,
}
";
        let ours = base
            .replace("ALPHA,\n", "ALPHA,\n    TWICE,\n")
            .replace("Kind", "Renamed");
        let theirs = base.replace("THETA,\n", "THETA,\n    TWICE(2),\n");
        assert_asked(
            "doubled_members_java",
            "TWICE",
            "F.java",
            [base, &ours, &theirs],
        );
    }

    #[test]
    fn list_in_function() {
        let base = "\
class F {
    void f() {
        enum Kind {
            ALPHA,
            BRAVO,
            DELTA,
            GAMMA,
            KAPPA,
            OMEGA,
            SIGMA,
            THETA,
        }
    }
}
";
        let ours = base.replace("ALPHA,\n", "ALPHA,\n            TWICE,\n");
        let theirs = base.replace("THETA,\n", "THETA,\n            TWICE(2),\n");
        assert_asked(
            "doubled_members_java",
            "TWICE",
            "F.java",
            [base, &ours, &theirs],
        );
    }
}
