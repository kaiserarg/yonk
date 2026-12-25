//! A literal whose entries one side only realigned, where the other side
//! changed or added an entry. Not built yet: it declines every case.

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
