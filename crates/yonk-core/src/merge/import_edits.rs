//! Imports that both sides edited and that do not merge as a set of
//! statements. `_files` is the whole of each version, to tell whether the rest
//! of a file uses a name that an edit binds anew. Not built yet: it declines
//! every case.

use super::line;
use crate::{EntityKind, Language};

pub(super) fn merge(
    _texts: [&str; 3],
    _kind: EntityKind,
    _opts: &line::MergeOptions,
    _lang: Language,
    _files: [&str; 3],
) -> Option<String> {
    None
}
