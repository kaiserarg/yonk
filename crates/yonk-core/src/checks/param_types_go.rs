//! `a.F(1)` and `a.F(a.T{})` in Go after the other side changed the parameter
//! from `int` to `string`, or from `T` to `*T`. Not built yet: it reports
//! nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
