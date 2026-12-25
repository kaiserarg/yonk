//! `crate::a::f(1)` in Rust after the other side changed the type of the
//! parameter from `u32` to `&str`, `&T` or `Option<u32>`. Not built yet: it
//! reports nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
