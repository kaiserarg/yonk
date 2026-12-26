//! Will report `const p: P = [1, 2]` and `f([1, 2])` in TypeScript after the
//! other side added an element to the tuple type `P`. Not built yet: it reports
//! nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
