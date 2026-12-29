//! A version split over several constants, each part bumped by a different
//! side (bead yonk-d95h): home-assistant/core #191783, `homeassistant/const.py`.
//!
//! ```python
//! MAJOR_VERSION: Final = 2026
//! MINOR_VERSION: Final = 11      # theirs (dev):    12      -> 2026.12.0.dev0
//! PATCH_VERSION: Final = "0.dev0" # ours (release): "1"     -> 2026.11.1
//! ```
//!
//! Each constant changed on one side only, so the entity merge took theirs'
//! `MINOR_VERSION` and ours' `PATCH_VERSION` and returned a clean
//! `2026.12.1`: a version neither side has, which no release ever had. Git
//! conflicts there (the lines are adjacent), and that conflict was right.
//!
//! The parts of one version are one value spelled over several units. So
//! when one side changed some parts and the other side changed other parts,
//! every part either side changed conflicts. Any other change (one side
//! bumps all the parts it bumps alone, or both sides make the same change)
//! merges as before.
//!
//! The rule is deliberately narrow: only top-level constants and keyed
//! statements that exist in base and that a side modified, named like a
//! version part: after lowercasing and dropping `_`, the name's last word is
//! `major`, `minor`, `patch`, `micro` or `build` followed or preceded by
//! `version` (`MINOR_VERSION`, `VERSION_PATCH`, `versionMajor`,
//! `exports.MAJOR_VERSION`). Two distinct bare parts also qualify in code
//! (except `build`), covering Go const groups and Python assignments.
//! JSON and TOML accept bare parts under a version key and fall back to
//! line merge when opposite sides change different parts in one object.
//!
//! Even when git merges separated lines cleanly, edits to the code of
//! different parts must conflict to avoid inventing a version.

use super::short_name;
use crate::matching::{Change, EntityChange};
use crate::EntityKind;
use std::collections::HashSet;

/// Indices into `changes` of the version parts to conflict: empty unless
/// ours modified one part and theirs another.
pub(super) fn split(changes: &[EntityChange]) -> HashSet<usize> {
    split_where(changes, |_, _| true)
}

pub(super) fn split_where(
    changes: &[EntityChange],
    edited: impl Fn(&EntityChange, bool) -> bool,
) -> HashSet<usize> {
    let eligible = |c: &EntityChange| {
        matches!(c.kind, EntityKind::Constant | EntityKind::Statement) && c.base.is_some()
    };
    let bare = |name: &str| {
        PARTS
            .iter()
            .copied()
            .find(|p| *p != "build" && name.eq_ignore_ascii_case(p))
    };
    let names: HashSet<_> = changes
        .iter()
        .filter(|c| eligible(c))
        .filter_map(|c| bare(short_name(&c.name)))
        .collect();
    let (mut ours, mut theirs) = (Vec::new(), Vec::new());
    for (i, c) in changes.iter().enumerate() {
        let name = short_name(&c.name);
        if !eligible(c) || !(is_part(name) || (names.len() >= 2 && bare(name).is_some())) {
            continue;
        }
        match (
            c.ours.change == Change::Modified && edited(c, true),
            c.theirs.change == Change::Modified && edited(c, false),
        ) {
            (true, false) => ours.push(i),
            (false, true) => theirs.push(i),
            _ => {}
        }
    }
    if ours.is_empty() || theirs.is_empty() {
        return HashSet::new();
    }
    ours.into_iter().chain(theirs).collect()
}

pub(crate) const PARTS: [&str; 5] = ["major", "minor", "patch", "micro", "build"];

pub(crate) fn is_part_in(name: &str, parent: Option<&str>) -> bool {
    is_part(name)
        || (PARTS.iter().any(|p| name.eq_ignore_ascii_case(p))
            && parent.is_some_and(|p| {
                let key = p.replace(['_', '-'], "").to_ascii_lowercase();
                key.ends_with("version") || key == "versioninfo"
            }))
}

/// Whether `name` names one part of a version (`MINOR_VERSION`).
fn is_part(name: &str) -> bool {
    let n: String = name
        .chars()
        .filter(|&c| c != '_')
        .flat_map(char::to_lowercase)
        .collect();
    PARTS
        .iter()
        .any(|p| n.strip_suffix("version") == Some(p) || n.strip_prefix("version") == Some(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_objects() {
        for (name, parent, want) in [
            ("minor", Some("version"), true),
            ("Patch", Some("appVersion"), true),
            ("versionMajor", None, true),
            ("build", Some("__version_info__"), true),
            ("minor", None, false),
            ("minor", Some("deps"), false),
            ("build", Some("scripts"), false),
        ] {
            assert_eq!(is_part_in(name, parent), want, "{name} {parent:?}");
        }
    }

    #[test]
    fn lone_patch() {
        use crate::matching::Side;
        let mut changes = ["Patch", "Timeout"].map(|name| EntityChange {
            name: name.into(),
            kind: EntityKind::Constant,
            base: Some(0),
            ours: Side {
                index: Some(0),
                change: if name == "Patch" {
                    Change::Modified
                } else {
                    Change::Unchanged
                },
            },
            theirs: Side {
                index: Some(0),
                change: if name == "Timeout" {
                    Change::Modified
                } else {
                    Change::Unchanged
                },
            },
        });
        assert!(split(&changes).is_empty());
        changes[1].name = "VersionMinor".into();
        assert!(split(&changes).is_empty());
        changes[0].name = "VersionPatch".into();
        assert_eq!(split(&changes).len(), 2);
        for keep_ours in [true, false] {
            assert!(split_where(&changes, |_, ours| ours == keep_ours).is_empty());
        }
    }

    #[test]
    fn version_part_names() {
        for (name, want) in [
            ("MINOR_VERSION", true),
            ("PATCH_VERSION", true),
            ("MAJOR_VERSION", true),
            ("VERSION_MICRO", true),
            ("versionMajor", true),
            ("BuildVersion", true),
            ("__version__", false),
            ("VERSION", false),
            ("API_VERSION", false),
            ("MIN_VERSION", false),
            ("MINOR", false),
            ("PATCH_VERSION_URL", false),
        ] {
            assert_eq!(is_part(name), want, "{name}");
        }
    }
}
