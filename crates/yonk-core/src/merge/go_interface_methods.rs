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
//! Methods declared by name count, and so do embedded interfaces of another
//! package written the same way (`b.Writer`). Other embedded interfaces and type
//! unions never do, and neither do the methods of an embedded interface: two of
//! them may share one.
//!
//! [`doubled`] can only refuse a clean result, never make one. Text that
//! doesn't parse is not judged.
//!
//! [`replaced_embeds_once`] is about embedded interfaces instead (bead
//! yonk-f3q74): one side replaces `b.Reader` with `b.Writer`, the other adds
//! `b.Writer` elsewhere. The matcher takes the first for a rename, so the
//! second looks like another member under the same name. Matching the two
//! `b.Writer` with each other instead keeps one.

use crate::matching::{Change, EntityChange, Side};
use crate::parse::{named_children, parse_with_tree};
use crate::{Entity, EntityKind, Language};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Code to put before and after a unit so that it parses, tried in order: a
/// unit may be one spec of a `type (` or `var (` group.
const WRAPS: [(&str, &str); 3] = [("", ""), ("type (\n", "\n)\n"), ("var (\n", "\n)\n")];

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a method, or an embedded interface of another
/// package, twice in an interface where no input does.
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

/// For each member of [`repeated`] in an interface of `text`, how many
/// interfaces repeat it. `None` if `text` parses in none of the wraps.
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

/// The methods, and the embedded interfaces of other packages (`b.Writer`),
/// that `members`, those of one interface, have more than once. A nested
/// interface is one of its own.
fn repeated<'a>(members: &[Node], src: &'a str) -> HashSet<&'a str> {
    let mut seen = HashSet::new();
    members
        .iter()
        .filter_map(|m| match m.kind() {
            "method_elem" | "method_spec" => src.get(m.child_by_field_name("name")?.byte_range()),
            _ => {
                let text = src.get(m.byte_range())?.trim();
                // `b.Writer` or `b.List[int]`, but no `~b.T` or union.
                let (package, _) = text.split_once('.')?;
                let plain = |c: char| c.is_alphanumeric() || c == '_';
                (m.kind() != "comment" && !package.is_empty() && package.chars().all(plain))
                    .then_some(text)
                    .filter(|text| !text.contains('|'))
            }
        })
        .filter(|&name| name != "_" && !seen.insert(name))
        .collect()
}

/// `changes` with each embedded interface that one side put in the place of
/// another, and the other side added elsewhere, as one member both sides
/// added; the one it replaced is deleted. `sides` are the units and sources
/// of `.ours` and `.theirs`, in the order given to the matcher.
///
/// Only where the other side left the replaced one alone and both wrote the
/// new one the same way: `b.List[int]` and `b.List[string]` share a key but
/// are two interfaces.
pub(super) fn replaced_embeds_once(
    lang: Language,
    changes: Vec<EntityChange>,
    sides: [(&[Entity], &str); 2],
) -> Vec<EntityChange> {
    if lang != Language::Go {
        return changes;
    }
    let embed = |side: usize, index: Option<usize>| -> Option<(&str, &str)> {
        let (units, src) = sides[side];
        let unit = units.get(index?).filter(|e| is_qualified_embed(e))?;
        Some((&unit.name, src.get(unit.span.clone())?.trim()))
    };
    // By the replacement's position: the addition's, and which side replaced.
    let mut pairs: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut used = HashSet::new();
    for (i, c) in changes.iter().enumerate() {
        let replacer = match (&c.ours.change, &c.theirs.change) {
            (Change::Renamed { .. }, Change::Unchanged) => 0,
            (Change::Unchanged, Change::Renamed { .. }) => 1,
            _ => continue,
        };
        let new = embed(replacer, side(c, replacer).index);
        if c.base.is_none() || new.is_none() {
            continue;
        }
        let added = changes.iter().enumerate().position(|(j, a)| {
            a.base.is_none()
                && side(a, replacer).index.is_none()
                && !used.contains(&j)
                && embed(1 - replacer, side(a, 1 - replacer).index) == new
        });
        if let Some(j) = added {
            used.insert(j);
            pairs.insert(i, (j, replacer));
        }
    }
    if pairs.is_empty() {
        return changes;
    }

    // What stands at a position instead of the change that was there. The
    // first side drives the layout, so the shared member goes where it has it.
    let mut instead: HashMap<usize, Vec<EntityChange>> = HashMap::new();
    for (&i, &(j, replacer)) in &pairs {
        let (Some(replaced), Some(added)) = (changes.get(i), changes.get(j)) else {
            continue;
        };
        let keeper = side(replaced, 1 - replacer);
        let old = keeper.index.and_then(|k| sides[1 - replacer].0.get(k));
        let deleted = Side {
            index: None,
            change: Change::Deleted,
        };
        let new = |from: &Side| Side {
            index: from.index,
            change: Change::Added,
        };
        let [gone_sides, both_sides] = if replacer == 0 {
            [
                [deleted, keeper.clone()],
                [new(&replaced.ours), new(&added.theirs)],
            ]
        } else {
            [
                [keeper.clone(), deleted],
                [new(&added.ours), new(&replaced.theirs)],
            ]
        };
        let change = |name: &str, base, [ours, theirs]: [Side; 2]| EntityChange {
            kind: EntityKind::Type,
            name: name.to_owned(),
            base,
            ours,
            theirs,
        };
        let gone = change(
            old.map_or(&replaced.name, |e| &e.name),
            replaced.base,
            gone_sides,
        );
        let both = change(&added.name, None, both_sides);
        if replacer == 0 {
            instead.insert(i, vec![gone, both]);
            instead.insert(j, Vec::new());
        } else {
            instead.insert(i, vec![gone]);
            instead.insert(j, vec![both]);
        }
    }
    let mut out = Vec::with_capacity(changes.len());
    for (at, change) in changes.into_iter().enumerate() {
        match instead.remove(&at) {
            Some(new) => out.extend(new),
            None => out.push(change),
        }
    }
    out
}

/// `.ours` (0) or `.theirs` (1) of a change.
fn side(change: &EntityChange, which: usize) -> &Side {
    if which == 0 {
        &change.ours
    } else {
        &change.theirs
    }
}

/// Whether `unit` is an interface of another package embedded in a type
/// (`S.b.Writer`), and the only one of that name in it. Methods and struct
/// fields have two parts (`S.New`).
fn is_qualified_embed(unit: &Entity) -> bool {
    unit.kind == EntityKind::Type
        && !unit.name.contains('#')
        && unit.name.split('.').count() == 3
        && unit.name.split('.').all(|part| !part.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matching::{match_entities, Sources};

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

    #[test]
    fn a_doubled_embed_of_another_package_is_refused() {
        let s = |members: &str| format!("type S interface {{\n{members}}}\n");
        for (merged, inputs, want) in [
            (
                "b.W\nA()\nb.W\n",
                ["b.R\nA()\n", "b.W\nA()\n", "A()\nb.W\n"],
                true,
            ),
            (
                "b.L[int]\nb.L[int]\n",
                ["", "b.L[int]\n", "b.L[int]\n"],
                true,
            ),
            // An input has it twice already.
            (
                "b.W\nA()\nb.W\n",
                ["b.W\nb.W\n", "b.W\nb.W\n", "b.W\nb.W\n"],
                false,
            ),
            (
                "b.L[int]\nb.L[string]\n",
                ["", "b.L[int]\n", "b.L[string]\n"],
                false,
            ),
            ("~b.T\n~b.T\n", ["", "~b.T\n", "~b.T\n"], false),
            (
                "b.T | c.T\nb.T | c.T\n",
                ["", "b.T | c.T\n", "b.T | c.T\n"],
                false,
            ),
        ] {
            let inputs = inputs.map(s);
            let got = doubled(GO, inputs.each_ref().map(String::as_str), &s(merged));
            assert_eq!(got, want, "{merged}");
        }
    }

    /// The units of `src`, one a line: `S.` and the line up to its `[`.
    fn units(src: &str) -> Vec<Entity> {
        let mut at = 0;
        src.split_inclusive('\n')
            .map(|line| {
                let span = at..at + line.len();
                at = span.end;
                let name = line.trim().split('[').next().unwrap_or_default();
                Entity {
                    kind: EntityKind::Type,
                    name: format!("S.{name}"),
                    span,
                }
            })
            .collect()
    }

    /// The changes of `texts` before and after [`replaced_embeds_once`].
    fn before_and_after(lang: Language, [base, ours, theirs]: [&str; 3]) -> [Vec<EntityChange>; 2] {
        let [b, o, t] = [base, ours, theirs].map(units);
        let src = Sources { base, ours, theirs };
        let changes = match_entities(&b, &o, &t, src);
        let after = replaced_embeds_once(lang, changes.clone(), [(&o, ours), (&t, theirs)]);
        [changes, after]
    }

    type Row<'a> = (&'a str, [Option<usize>; 3]);

    fn rows(changes: &[EntityChange]) -> Vec<Row<'_>> {
        changes
            .iter()
            .map(|c| (c.name.as_str(), [c.base, c.ours.index, c.theirs.index]))
            .collect()
    }

    const BASE: &str = "b.Reader\nb.X\n";
    const REPLACED: &str = "b.Writer\nb.X\n";
    const ADDED: &str = "b.Reader\nb.X\nb.Writer\n";

    #[test]
    fn a_replaced_embed_is_matched_with_the_added_one() {
        for (texts, want) in [
            (
                [BASE, REPLACED, ADDED],
                [
                    ("S.b.Reader", [Some(0), None, Some(0)]),
                    ("S.b.Writer", [None, Some(0), Some(2)]),
                    ("S.b.X", [Some(1), Some(1), Some(1)]),
                ],
            ),
            (
                [BASE, ADDED, REPLACED],
                [
                    ("S.b.Reader", [Some(0), Some(0), None]),
                    ("S.b.X", [Some(1), Some(1), Some(1)]),
                    ("S.b.Writer", [None, Some(2), Some(0)]),
                ],
            ),
        ] {
            let [_, after] = before_and_after(GO, texts);
            assert_eq!(rows(&after), want, "{texts:?}");
            for c in &after {
                let changes = [&c.ours.change, &c.theirs.change];
                match c.name.as_str() {
                    "S.b.Writer" => assert_eq!(changes, [&Change::Added; 2]),
                    "S.b.Reader" => {
                        assert!(changes.contains(&&Change::Deleted), "{changes:?}");
                        assert!(changes.contains(&&Change::Unchanged), "{changes:?}");
                    }
                    _ => assert_eq!(changes, [&Change::Unchanged; 2]),
                }
            }
        }
    }

    #[test]
    fn other_changes_are_left_alone() {
        for (lang, texts) in [
            (Language::TypeScript, [BASE, REPLACED, ADDED]),
            // The other side edited the replaced one too.
            (
                GO,
                [
                    "b.Set[int]\nb.X\n",
                    "b.List[int]\nb.X\n",
                    "b.Set[any]\nb.X\nb.List[int]\n",
                ],
            ),
            // Two interfaces under one key.
            (
                GO,
                [
                    "b.Set[int]\nb.X\n",
                    "b.List[int]\nb.X\n",
                    "b.Set[int]\nb.X\nb.List[string]\n",
                ],
            ),
            // Another one was added.
            (GO, [BASE, REPLACED, "b.Reader\nb.X\nb.Closer\n"]),
        ] {
            for [b, o, t] in [texts, [texts[0], texts[2], texts[1]]] {
                let [before, after] = before_and_after(lang, [b, o, t]);
                let renamed = |c: &EntityChange| {
                    [&c.ours, &c.theirs]
                        .iter()
                        .any(|s| matches!(s.change, Change::Renamed { .. }))
                };
                assert!(before.iter().any(renamed), "no rename: {texts:?}");
                assert_eq!(before, after, "{texts:?}");
            }
        }
    }
}
