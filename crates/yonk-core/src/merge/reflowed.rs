//! Code or text that one side only broke into lines differently, where the
//! other side edited it. Not built yet: it declines every case.

use super::line;
use crate::{EntityKind, Language};

pub(super) fn merge(
    _texts: [&str; 3],
    _kind: EntityKind,
    _opts: &line::MergeOptions,
    _lang: Language,
) -> Option<String> {
    None
}
