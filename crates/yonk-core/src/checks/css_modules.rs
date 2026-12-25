//! A new `s.btn` in TypeScript or JavaScript after the other side renamed or
//! removed `.btn` in the CSS module. Not built yet: it reports nothing.

use super::{FileAnalysis, FileVersions, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileVersions],
    _analyses: &[FileAnalysis],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
