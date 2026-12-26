//! Will report `x == y` and `map[a.K]bool` in Go after the other side added a
//! slice, map or function field to the struct `K`. Not built yet: it reports
//! nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
