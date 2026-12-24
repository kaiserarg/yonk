//! A relative TypeScript or JavaScript import, re-export or `require` that
//! one side added, of a file the other side deleted (bead yonk-1lp83.47). Not
//! built yet: it reports nothing.

use super::{FileAnalysis, FileVersions, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileVersions],
    _analyses: &[FileAnalysis],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
