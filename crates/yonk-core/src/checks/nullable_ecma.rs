//! `load().length` and `k.s.length` in TypeScript after the other side let the
//! value be `undefined` or `null`. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
