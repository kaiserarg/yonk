//! A new `$(BIN)` in a Makefile after the other side renamed or removed the
//! variable `BIN`. Not built yet: it reports nothing.

use super::{FileVersions, Finding, RepoFiles};

pub(super) fn run(_files: &[FileVersions], _repo: Option<&dyn RepoFiles>, _out: &mut Vec<Finding>) {
}
