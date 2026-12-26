//! Will report `&dyn T` and `Box<dyn T>` in Rust after the other side added a
//! generic or `self`-less method to the trait `T`. Not built yet: it reports
//! nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
