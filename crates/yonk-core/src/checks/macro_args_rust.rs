//! `println!("{}", crate::a::f(1))` and `vec![crate::a::E::A]` in Rust after
//! the other side changed `f`'s parameters or renamed the variant. Not built
//! yet: it reports nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
