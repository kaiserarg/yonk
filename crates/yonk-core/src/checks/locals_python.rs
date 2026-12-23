//! Will check for a Python local one side removes or renames while the other
//! adds a use of it in the same function. Empty for now: it reports nothing.

use super::{FileAnalysis, Finding};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
