//! `E["A"]` and `E("a")` in Python after the other side removed the member from
//! the enum. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
