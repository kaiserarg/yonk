//! A new `$ref: '#/components/schemas/K'` in an OpenAPI file after the other
//! side renamed or removed `K`. Not built yet: it reports nothing.

use super::{FileVersions, Finding, RepoFiles};

pub(super) fn run(_files: &[FileVersions], _repo: Option<&dyn RepoFiles>, _out: &mut Vec<Finding>) {
}
