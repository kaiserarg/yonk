//! Will check for a Python `self.x` one side removes while the other adds a
//! read of it in the same class. Empty for now: it reports nothing.

use super::{FileAnalysis, Finding};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
