//! A statement one side added right beside one that the other side changed.
//! Not built yet: it declines every case.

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
