//! `Pick<K, "a">` in TypeScript after the other side renamed or removed the
//! property `a` of `K`. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
