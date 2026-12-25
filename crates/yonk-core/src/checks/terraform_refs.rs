//! A new `var.region` or `local.x` in Terraform after the other side renamed
//! or removed it. Not built yet: it reports nothing.

use super::{FileVersions, Finding, RepoFiles};

pub(super) fn run(_files: &[FileVersions], _repo: Option<&dyn RepoFiles>, _out: &mut Vec<Finding>) {
}
