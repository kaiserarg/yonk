//! A new workflow step `cargo build --features fast` after the other side
//! renamed or removed that feature in `Cargo.toml`. Not built yet: it reports
//! nothing.

use super::{FileVersions, Finding, RepoFiles};

pub(super) fn run(_files: &[FileVersions], _repo: Option<&dyn RepoFiles>, _out: &mut Vec<Finding>) {
}
