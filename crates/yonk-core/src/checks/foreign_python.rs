//! The uses of a deleted top-level name in a Python file that are proven to be of
//! something else, which [`super::MemberFilter`] takes off its counts. None
//! yet: every use counts.

use super::FileAnalysis;

/// How many uses of `name` in version `v` of `f` are proven not to be of a
/// top-level definition; `None` if that can't be known.
pub(super) fn foreign_uses(
    _files: &[FileAnalysis],
    _f: &FileAnalysis,
    _v: usize,
    _name: &str,
) -> Option<usize> {
    Some(0)
}
