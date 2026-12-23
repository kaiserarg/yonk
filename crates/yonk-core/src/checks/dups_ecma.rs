//! Will check for a TS/JS enum member with a value, or a `const` in one block,
//! both sides add. Empty for now: it reports nothing.

use super::{FileAnalysis, Finding};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
