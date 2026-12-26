//! Providers that both sides add to a Go `wire.NewSet(...)`.
//!
//! Not built yet: `merge` declines every case (bead yonk-cw5k9.68 fills it in).

use crate::{EntityKind, Language};

/// Merge the unit `texts` (`[base, ours, theirs]`) of `files` (the three whole
/// files), whose line merge conflicts. The imports, which say what `wire` and
/// a provider's package are, can be read from `files`.
pub(super) fn merge(
    _texts: [&str; 3],
    _kind: EntityKind,
    _lang: Language,
    _files: [&str; 3],
) -> Option<String> {
    None
}
