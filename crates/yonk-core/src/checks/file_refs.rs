//! A Dockerfile `COPY` or `ADD`, or a workflow step, that one side added and
//! that names a file the other side moved or deleted (bead yonk-1lp83.50).
//! Not built yet: it reports nothing.

use super::{FileVersions, Finding, RepoFiles};

pub(super) fn run(_files: &[FileVersions], _repo: Option<&dyn RepoFiles>, _out: &mut Vec<Finding>) {
}
