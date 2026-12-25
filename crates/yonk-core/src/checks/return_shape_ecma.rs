//! `const { x } = load()` and `const [n, set] = useK()` in TypeScript after
//! the other side changed what the function returns. Not built yet: it reports
//! nothing.

use super::{FileAnalysis, Finding, RepoFiles};

pub(super) fn run(
    _files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    _out: &mut Vec<Finding>,
) {
}
