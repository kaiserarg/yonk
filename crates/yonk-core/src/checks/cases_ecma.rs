//! Will check for a `case` both sides add to one TS/JS `switch` with different
//! bodies, so one branch never runs. Empty for now: it reports nothing.

use super::{FileAnalysis, Finding};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
