//! `load() + 1` in Rust after the other side made `load` return a `Result` or
//! `Option`, and `load()?` after it stopped doing so. Not built yet: it
//! reports nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
