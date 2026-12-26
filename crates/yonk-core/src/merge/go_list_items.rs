//! Entries with their own `Name` that both sides add to a top-level Go list of
//! struct literals (`var rules = []Rule{{Name: "a"}, ...}`).
//!
//! Not built yet: `merge` declines every case (bead yonk-cw5k9.67 fills it in).

use crate::{EntityKind, Language};

/// Merge the unit `texts` (`[base, ours, theirs]`) of `files` (the three whole
/// files), whose line merge conflicts.
pub(super) fn merge(
    _texts: [&str; 3],
    _kind: EntityKind,
    _lang: Language,
    _files: [&str; 3],
) -> Option<String> {
    None
}
