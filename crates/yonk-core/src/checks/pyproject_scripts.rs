//! A new `[project.scripts]` entry `p = "p.cli:main"` after the other side
//! renamed or removed `main`. Not built yet: it reports nothing.

use super::{FileAnalysis, FileVersions, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileVersions],
    _analyses: &[FileAnalysis],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
