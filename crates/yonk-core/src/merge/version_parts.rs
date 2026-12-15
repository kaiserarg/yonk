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
//! `exports.MAJOR_VERSION`).
//!
//! The caller forces these units into conflict. Like every other forced
//! conflict, it never adds a conflict git's line merge would not have: when
//! git merges the file cleanly (the parts far apart), git's result stands.

use super::short_name;
use crate::matching::{Change, EntityChange};
use crate::EntityKind;
use std::collections::HashSet;

/// Indices into `changes` of the version parts to conflict: empty unless
/// ours modified one part and theirs another.
pub(super) fn split(changes: &[EntityChange]) -> HashSet<usize> {
    let (mut ours, mut theirs) = (Vec::new(), Vec::new());
    for (i, c) in changes.iter().enumerate() {
        if !matches!(c.kind, EntityKind::Constant | EntityKind::Statement)
            || c.base.is_none()
            || !is_part(short_name(&c.name))
        {
            continue;
        }
        match (
            c.ours.change == Change::Modified,
            c.theirs.change == Change::Modified,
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

/// Whether `name` names one part of a version (`MINOR_VERSION`).
fn is_part(name: &str) -> bool {
    let n: String = name
        .chars()
        .filter(|&c| c != '_')
        .flat_map(char::to_lowercase)
        .collect();
    ["major", "minor", "patch", "micro", "build"]
        .iter()
        .any(|p| n.strip_suffix("version") == Some(p) || n.strip_prefix("version") == Some(p))
}

#[cfg(test)]
mod tests {
    use super::is_part;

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
