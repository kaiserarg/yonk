//! Will check for a key one side removes from a TS/JS constant object while the
//! other adds a use of `K.key`. Empty for now: it reports nothing.

use super::{FileAnalysis, Finding};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
