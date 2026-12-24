//! An `npm run <name>` that one side added to a workflow or a `package.json`
//! script, where the other side renamed or removed the script `<name>` (bead
//! yonk-1lp83.49). Not built yet: it reports nothing.

use super::{FileVersions, Finding, RepoFiles};

pub(super) fn run(_files: &[FileVersions], _repo: Option<&dyn RepoFiles>, _out: &mut Vec<Finding>) {
}
