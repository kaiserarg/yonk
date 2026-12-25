//! A workflow step that passes an input the other side renamed in the local
//! action it uses. Not built yet: it reports nothing.

use super::{FileVersions, Finding, RepoFiles};

pub(super) fn run(_files: &[FileVersions], _repo: Option<&dyn RepoFiles>, _out: &mut Vec<Finding>) {
}
