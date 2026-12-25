//! `super(1)` in a TypeScript subclass after the other side added a required
//! parameter to the base constructor. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
