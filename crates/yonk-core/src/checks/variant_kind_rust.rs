//! A Rust enum variant used in its old form after the other side gave it data
//! or took it away. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
