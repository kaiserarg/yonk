//! `P(1, 2)` in Python after the other side added a field to
//! `namedtuple("P", ..)`, and `(x,) = load()` after `load`'s `NamedTuple`
//! gained one. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
