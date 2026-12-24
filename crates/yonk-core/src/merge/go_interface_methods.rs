//! A method that both sides added to one Go interface, at different places
//! (bead yonk-iwa9h).
//!
//! ```go
//! type S interface {
//!     New(id int) error // ours
//!     B() int
//!     New(name string) error // theirs
//! }
//! ```
//!
//! The line merge keeps both, and Go refuses the interface: `duplicate method
//! New`. Tree-sitter accepts it, and the semantic checks (`checks/dups_go`)
//! look at struct fields but not at interface methods. Like `local_cases`,
//! [`doubled`] matches no interface between versions: it looks at a clean
//! result and asks whether more of its interfaces repeat a method than the
//! inputs explain, so a repeat that base or a side already has is left alone.
//! The signatures don't matter: Go refuses the same one twice too.
//!
//! Only methods declared by name count. Embedded interfaces and type unions
//! never do: two embedded interfaces may share a method.
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.

use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Code to put before and after a unit so that it parses, tried in order: a
/// unit may be one spec of a `type (` or `var (` group.
const WRAPS: [(&str, &str); 3] = [("", ""), ("type (\n", "\n)\n"), ("var (\n", "\n)\n")];

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a method twice in an interface where no input
/// does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    if lang != Language::Go || !may_declare_methods(merged) {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(repeats) else {
        return false;
    };
    let count = |m: &HashMap<String, usize>, name: &str| m.get(name).copied().unwrap_or(0);
    found.iter().any(|(name, &n)| {
        n > (count(&ours, name) + count(&theirs, name)).saturating_sub(count(&base, name))
    })
}

/// Whether `text` has an `interface` other than the common `interface{}`: if
/// not, it is not parsed.
fn may_declare_methods(text: &str) -> bool {
    text.split("interface").skip(1).any(|rest| {
        !rest
            .trim_start()
            .strip_prefix('{')
            .is_some_and(|body| body.trim_start().starts_with('}'))
    })
}

/// For each method that an interface of `text` declares more than once, how
/// many interfaces do. `None` if `text` parses in none of the wraps.
fn repeats(text: &str) -> Option<HashMap<String, usize>> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    WRAPS.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(Language::Go, &wrapped).ok()?;
        let mut out = HashMap::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            let children = named_children(node);
            if node.kind() == "interface_type" {
                for name in repeated(&children, &wrapped) {
                    *out.entry(name.to_owned()).or_insert(0) += 1;
                }
            }
            work.extend(children);
        }
        Some(out)
    })
}

/// The methods that `members`, those of one interface, declare more than
/// once. A nested interface is one of its own.
fn repeated<'a>(members: &[Node], src: &'a str) -> HashSet<&'a str> {
    let mut seen = HashSet::new();
    members
        .iter()
        .filter(|m| matches!(m.kind(), "method_elem" | "method_spec"))
        .filter_map(|m| src.get(m.child_by_field_name("name")?.byte_range()))
        .filter(|&name| name != "_" && !seen.insert(name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GO: Language = Language::Go;

    /// Whether `text` is refused, with `$` replaced by the methods of base,
    /// ours, theirs and the merge of both.
    fn filled(text: &str) -> bool {
        let [b, o, t, m] = [
            "B()",
            "New(id int); B()",
            "B(); New(name string)",
            "New(id int); B(); New(name string)",
        ]
        .map(|methods| text.replace('$', methods));
        doubled(GO, [&b, &o, &t], &m)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "package p\n\ntype S interface { $ }\n",
            "type S interface { $ }\n",
            "}\n\ntype S interface { $ }\n",
            "type (\n\tS interface { $ }\n)\n",
            "\tS interface { $ }\n",
            "\tS[T any] interface { $ }\n",
            "\tv interface { $ } = nil\n",
            "func f() {\n\ttype s interface { $ }\n}\n",
            "func f(x interface { $ }) {}\n",
            "type S interface { ~int | ~string; $ }\n",
            "type S interface { io.Reader; $ }\n",
            "type S struct { a interface{}; b interface { $ } }\n",
        ] {
            assert!(filled(text), "{text}");
        }
    }

    #[test]
    fn comments_and_crlf_are_read() {
        let base = "type S interface {\n\tB()\n}\n";
        let ours = "type S interface {\n\tNew(id int)\n\tB()\n}\n";
        let theirs = "type S interface {\n\tB()\n\t// c\n\tNew(s string)\n}\n";
        let merged = "type S interface {\n\tNew(id int)\n\tB()\n\t// c\n\tNew(s string)\n}\n";
        assert!(doubled(GO, [base, ours, theirs], merged));
        let [b, o, t, m] = [base, ours, theirs, merged].map(|s| s.replace('\n', "\r\n"));
        assert!(doubled(GO, [&b, &o, &t], &m));
    }

    #[test]
    fn what_is_no_repeat_is_left_alone() {
        for merged in [
            "",
            "type S interface{}\n",
            "type S interface { New(",
            "type S interface { New(); Old() }\n",
            // Two interfaces, side by side and nested.
            "type S interface { New() }\ntype T interface { New() }\n",
            "type S interface { New() interface { New() } }\n",
            // Not methods of the interface.
            "type S interface { a.Reader; b.Reader }\n",
            "type S interface { ~int | ~string; ~int | ~string }\n",
        ] {
            assert!(!doubled(GO, ["", "", ""], merged), "{merged}");
        }
        let twice = "type S interface { New(); New() }\n";
        assert!(doubled(GO, ["", "", ""], twice));
        assert!(!doubled(Language::TypeScript, ["", "", ""], twice));
        // An input that can't be read explains nothing: no judgement.
        assert!(!doubled(GO, ["", "type S interface { New(", ""], twice));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let once = "type S interface { New() }\n";
        let twice = "type S interface { New(); New() }\n";
        let both = "type S interface { New(); New() }\ntype T interface { New(); New() }\n";
        for (texts, merged, want) in [
            ([twice, twice, twice], twice, false),
            ([once, twice, once], twice, false),
            ([once, once, twice], twice, false),
            ([once, twice, twice], twice, false),
            ([once, once, once], twice, true),
            ([twice, twice, twice], both, true),
            ([once, twice, once], both, true),
        ] {
            assert_eq!(doubled(GO, texts, merged), want, "{texts:?} {merged}");
        }
    }

    #[test]
    fn only_interfaces_with_a_body_are_parsed() {
        for (text, want) in [
            ("", false),
            ("var x map[string]interface{}\n", false),
            ("var x interface {\n}\n", false),
            ("func f(a interface{}, b interface{}) {}\n", false),
            ("func f(a interface{}, b interface{ M() }) {}\n", true),
            ("type S interface {\n\tM()\n}\n", true),
            ("interface", true),
        ] {
            assert_eq!(may_declare_methods(text), want, "{text}");
        }
    }
}
