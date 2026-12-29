//! A field that both sides added to one Go struct, at different places (bead
//! yonk-jdlih).
//!
//! ```go
//! type T struct { // ours renamed it from S
//!     New int // ours
//!     B   int
//!     New string // theirs
//! }
//! ```
//!
//! The fields of a top-level struct are units of their own, so the entity
//! merge sees both. When a side renames the struct, the merge falls back to
//! lines, which keeps both fields; a struct inside a function is always merged
//! by lines. Go doesn't compile the result.
//!
//! Like `local_literal`, [`doubled`] matches no structs between versions: it
//! asks whether more structs of a clean result repeat a field than the inputs
//! explain. It can only refuse a clean result, never make one, and text that
//! doesn't parse is not judged.

use crate::checks::fields::go_struct_members;
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};

/// How many structs declare each field more than once.
type Repeats = HashMap<String, usize>;

/// Code to put before and after a unit so that it parses, tried in order: a
/// unit may be a spec of a `type (...)` or `var (...)` group.
const WRAPS: [(&str, &str); 3] = [("", ""), ("type (\n", "\n)\n"), ("var (\n", "\n)\n")];

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a field twice in a Go struct where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    if lang != Language::Go || !has_struct(merged) {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(repeats) else {
        return false;
    };
    let count = |m: &Repeats, name| m.get(name).copied().unwrap_or(0);
    found.iter().any(|(name, &n)| {
        n > (count(&ours, name) + count(&theirs, name)).saturating_sub(count(&base, name))
    })
}

/// Whether `text` may have a struct with fields: most units have none, and
/// `struct{}` is common in the others.
fn has_struct(text: &str) -> bool {
    text.split("struct")
        .skip(1)
        .any(|rest| !rest.starts_with("{}"))
}

/// For each field that a struct of `text` repeats, how many structs do.
/// `None` if `text` parses in none of the wraps.
fn repeats(text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    WRAPS.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(Language::Go, &wrapped).ok()?;
        let mut out = Repeats::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            if node.kind() == "field_declaration_list" {
                let mut seen = HashSet::new();
                let again: HashSet<&str> = go_struct_members(node, &wrapped)
                    .into_iter()
                    .filter_map(|field| field.name)
                    .filter(|&name| name != "_" && !seen.insert(name))
                    .collect();
                for name in again {
                    *out.entry(name.to_owned()).or_insert(0) += 1;
                }
            }
            work.extend(named_children(node));
        }
        Some(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` with `$` replaced by the fields of base, ours, theirs and the
    /// merge of both.
    fn filled(lang: Language, text: &str) -> bool {
        let [b, o, t, m] = [
            "B int",
            "N int\nB int",
            "B int\nN string",
            "N int\nB int\nN string",
        ]
        .map(|fields| text.replace('$', fields));
        doubled(lang, [&b, &o, &t], &m)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "package a\n\ntype S struct {\n$\n}\n",
            "type S struct {\n$\n}\n",
            "}\n\ntype S[K any] struct {\n$\n}\n",
            "func f() {\n\tvar x struct {\n$\n}\n\tg(x)\n}\n",
            // Specs of a group.
            "\tS struct {\n$\n}\n",
            "\tx = struct {\n$\n}{}\n",
        ] {
            assert!(filled(Language::Go, text), "{text}");
            let crlf = text.replace('$', "$\n").replace('\n', "\r\n");
            assert!(filled(Language::Go, &crlf), "CRLF: {text}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        assert!(!filled(Language::Go, "type S struct {{\n$\n}\n"));
        assert!(!filled(Language::Go, "type S struct {\n$\n"));
        let [one, two] = ["N int", "N int; N string"].map(|f| format!("type S struct {{ {f} }}"));
        assert!(!doubled(Language::Go, ["type S (", &one, &one], &two));
        assert!(!doubled(Language::Go, ["", "", ""], ""));
        for lang in [Language::TypeScript, Language::Python] {
            assert!(!filled(lang, "type S struct {\n$\n}\n"), "{lang:?}");
        }
    }

    #[test]
    fn names_of_fields() {
        let cases = [
            ("N int; N int", true),
            ("A, N int; N string", true),
            ("N, N int", true),
            ("*pkg.N; N int", true),
            ("pkg.N[int]; N", true),
            ("In struct { N int; N int }", true),
            ("_ int; _ int", false),
            ("N int; n int", false),
            ("N int; In struct { N int }", false),
            ("N int; M pkg.N", false),
        ];
        for (fields, want) in cases {
            let merged = format!("type S struct {{ {fields} }}");
            let base = "type S struct{}";
            assert_eq!(doubled(Language::Go, [base; 3], &merged), want, "{fields}");
        }
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let none = "type S struct { N int }\ntype T struct { N int }";
        let one = "type S struct { N int; N int }\ntype T struct { N int }";
        let two = "type S struct { N int; N int }\ntype T struct { N int; N int }";
        for (texts, merged, want) in [
            ([none, none, none], none, false),
            ([none, none, none], one, true),
            ([one, one, one], one, false),
            ([none, one, none], one, false),
            ([none, none, one], one, false),
            ([none, one, one], two, false),
            ([one, one, one], two, true),
            // Both sides removed it.
            ([one, none, none], one, true),
        ] {
            assert_eq!(
                doubled(Language::Go, texts, merged),
                want,
                "{texts:?} -> {merged}"
            );
        }
    }

    #[test]
    fn only_a_struct_with_fields_is_parsed() {
        assert!(!has_struct("func f(c chan struct{}) { c <- struct{}{} }"));
        assert!(has_struct(
            "var c chan struct{}\ntype S struct {\n\tN int\n}"
        ));
    }
}
