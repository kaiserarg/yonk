//! Two numbered `.sql` migrations with the same number, one added by each
//! side in the same directory (bead yonk-1lp83.48). Not built yet: it reports
//! nothing.

use super::{FileVersions, Finding, RepoFiles};

pub(super) fn run(_files: &[FileVersions], _repo: Option<&dyn RepoFiles>, _out: &mut Vec<Finding>) {
}
