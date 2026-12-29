//! A member that both sides added to one Go type, which a side also renamed,
//! in a file that conflicts elsewhere (bead yonk-9wcb3).
//!
//! ```go
//! type T interface { // ours renamed it from S
//!     New(id int) error // ours
//!     B() int
//!     New(name string) error // theirs
//! }
//! ```
//!
//! The units are `T.New` and `S.New`: two keys, so the entity merge sees no
//! clash and keeps both. `go_interface_methods` and `go_struct_fields` refuse
//! that in a clean result. In a conflicted one it would stand outside the
//! markers, where nobody resolving the conflict looks: [`doubled`] asks them
//! about both resolutions, and [`forced`] names the units to conflict instead.
//!
//! Nothing here makes a result clean: a conflict is only replaced by another.

use super::{family, go_interface_methods, go_struct_fields, line_picks, slice};
use crate::matching::{EntityChange, Sources};
use crate::{Entity, EntityKind, Language};
use std::collections::HashSet;

/// Whether taking one side in every block of the conflicted merge `merged` of
/// the files `texts` (`[base, ours, theirs]`) leaves a member twice in a Go
/// type where no input does. Only judged when a side renamed a type; text that
/// can't be read, or has lines that look like markers, is not.
pub(super) fn doubled(
    lang: Language,
    texts: [&str; 3],
    units: [&[Entity]; 3],
    merged: &str,
    marker_size: usize,
) -> bool {
    if lang != Language::Go || !renamed(units) {
        return false;
    }
    let Some(picks) = line_picks(merged, marker_size) else {
        return false;
    };
    let [_, ours, theirs] = texts;
    picks.iter().any(|pick| {
        [go_interface_methods::doubled, go_struct_fields::doubled]
            .iter()
            .any(|judge| {
                // A block can also keep one side's type whole, with a repeat
                // from base that the other side removed: that side has it.
                [texts, [ours; 3], [theirs; 3]]
                    .into_iter()
                    .all(|inputs| judge(lang, inputs, pick))
            })
    })
}

/// Whether a side may have renamed a type: it lacks one of base's and has one
/// that base lacks.
fn renamed(units: [&[Entity]; 3]) -> bool {
    let [base, ours, theirs] =
        units.map(|v| v.iter().filter_map(type_name).collect::<HashSet<_>>());
    [ours, theirs].iter().any(|side| {
        base.difference(side).next().is_some() && side.difference(&base).next().is_some()
    })
}

/// The name of the type that `e` declares or opens; `None` for its members
/// (`T.New`), its closer (`T }`) and the lines of a group (`type (`).
fn type_name(e: &Entity) -> Option<&str> {
    let name = family(&e.name);
    (e.kind == EntityKind::Type && !name.contains(['.', ' '])).then_some(name)
}

/// The changes to conflict so that no renamed type of an entity merge gets a
/// member twice, to try in order: those of the members both sides added under
/// one name, then all that differ in the types the sides name differently. The
/// first can miss: the matcher may have paired an added member with another
/// one, and a field can be declared beside others (`A, New int`).
pub(super) fn forced(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
) -> [HashSet<usize>; 2] {
    let [base, ours, theirs] = units;
    let mut members = HashSet::new();
    let mut whole = HashSet::new();
    for c in changes {
        let name = |v, i: Option<usize>| <[Entity]>::get(v, i?).and_then(type_name);
        let (Some(was), Some(o), Some(t)) = (
            name(base, c.base),
            name(ours, c.ours.index),
            name(theirs, c.theirs.index),
        ) else {
            continue;
        };
        if o == t {
            continue;
        }
        let had = members_of(base, was);
        let (ours_has, theirs_has) = (members_of(ours, o), members_of(theirs, t));
        let both: HashSet<&str> = ours_has
            .intersection(&theirs_has)
            .copied()
            .filter(|m| !had.contains(m))
            .collect();
        for (i, d) in changes.iter().enumerate() {
            let at = [
                (d.ours.index.and_then(|i| ours.get(i)), o),
                (d.theirs.index.and_then(|i| theirs.get(i)), t),
            ];
            let hit = |of: &dyn Fn(&Entity, &str) -> bool| {
                at.iter().any(|(e, name)| e.is_some_and(|e| of(e, name)))
            };
            if hit(&|e, name| member(e, name).is_some_and(|m| both.contains(m))) {
                members.insert(i);
            }
            let same =
                slice(src.ours, ours, d.ours.index) == slice(src.theirs, theirs, d.theirs.index);
            if !same && hit(&belongs) {
                whole.insert(i);
            }
        }
    }
    [members, whole]
}

/// The name of member `e` of the type `of`, if it is one.
fn member<'a>(e: &'a Entity, of: &str) -> Option<&'a str> {
    let name = family(&e.name).strip_prefix(of)?.strip_prefix('.')?;
    (e.kind == EntityKind::Type).then_some(name)
}

fn members_of<'a>(units: &'a [Entity], of: &str) -> HashSet<&'a str> {
    units.iter().filter_map(|e| member(e, of)).collect()
}

/// Whether `e` is a unit of the type `of`: its header, a member or its closer.
fn belongs(e: &Entity, of: &str) -> bool {
    e.kind == EntityKind::Type
        && family(&e.name)
            .strip_prefix(of)
            .is_some_and(|rest| rest.is_empty() || rest == " }" || rest.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_with_tree;

    fn judged(lang: Language, texts: [&str; 3], merged: &str) -> bool {
        let units = texts.map(|t| {
            parse_with_tree(Language::Go, t)
                .map(|p| p.entities)
                .unwrap_or_default()
        });
        doubled(lang, texts, units.each_ref().map(Vec::as_slice), merged, 7)
    }

    /// A file with the type `name` that has the methods `body`, before a
    /// conflict in another definition.
    fn conflicted(name: &str, body: &str) -> String {
        format!("type {name} interface {{ {body} }}\n<<<<<<< ours\nvar x = 1\n=======\nvar x = 2\n>>>>>>> theirs\n")
    }

    #[test]
    fn repeats_are_judged_against_the_inputs() {
        let file =
            |name: &str, body: &str| format!("package p\n\ntype {name} interface {{ {body} }}\n");
        let (once, twice) = ("New(); B()", "New(); B(); New()");
        for (bodies, name, merged, want) in [
            (["B()", once, once], "T", twice, true),
            (["B()", once, once], "T", once, false),
            // Base or a side has the repeat already.
            ([twice, twice, twice], "T", twice, false),
            (["B()", twice, "B()"], "T", twice, false),
            (["B()", "B()", twice], "T", twice, false),
            // The other side removed base's.
            ([twice, twice, "B()"], "T", twice, false),
            // No side renamed the type.
            (["B()", once, once], "S", twice, false),
            // Embedded interfaces may share a name.
            (
                ["B()", "a.Reader", "b.Reader"],
                "T",
                "a.Reader; b.Reader",
                false,
            ),
        ] {
            let [b, o, t] = [("S", bodies[0]), (name, bodies[1]), ("S", bodies[2])]
                .map(|(name, body)| file(name, body));
            let merged = conflicted(name, merged);
            for texts in [[&b, &o, &t], [&b, &t, &o]] {
                let texts = texts.map(String::as_str);
                assert_eq!(
                    judged(Language::Go, texts, &merged),
                    want,
                    "{texts:?} {merged}"
                );
                assert!(!judged(Language::TypeScript, texts, &merged));
            }
        }
    }

    #[test]
    fn both_resolutions_are_read() {
        let texts = [
            "package p\n\ntype S struct {\n\tB int\n}\n",
            "package p\n\ntype T struct {\n\tNew int\n\tB int\n}\n",
            "package p\n\ntype S struct {\n\tB int\n\tNew string\n}\n",
        ];
        let block = |ours: &str, theirs: &str| {
            format!("<<<<<<< ours\n{ours}||||||| base\n=======\n{theirs}>>>>>>> theirs\n")
        };
        let file = |fields: &str| format!("package p\n\ntype T struct {{\n{fields}}}\n");
        for (fields, want) in [
            (block("\tNew int\n", "\tNew string\n"), false),
            (
                block("\tNew int\n", "") + &block("", "\tNew string\n"),
                false,
            ),
            (
                "\tNew int\n".to_owned() + &block("\tNew string\n", ""),
                true,
            ),
            (
                "\tNew int\n".to_owned() + &block("", "\tNew string\n"),
                true,
            ),
        ] {
            assert_eq!(
                judged(Language::Go, texts, &file(&fields)),
                want,
                "{fields}"
            );
        }
        // Markers that don't pair up are not read.
        for broken in ["<<<<<<< ours\n", "=======\n", ">>>>>>> theirs\n"] {
            let fields = format!("\tNew int\n\tNew string\n{broken}");
            assert!(!judged(Language::Go, texts, &file(&fields)), "{broken}");
        }
    }
}
