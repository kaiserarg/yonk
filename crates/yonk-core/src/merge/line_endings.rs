//! A file whose line endings one side changed (CRLF to LF or back), where the
//! other side edited it. Asked about the whole file, before it is split. Not
//! built yet: it declines every case.

use super::line;
use crate::Language;

pub(super) fn merge(
    _texts: [&str; 3],
    _opts: &line::MergeOptions,
    _lang: Language,
) -> Option<String> {
    None
}
