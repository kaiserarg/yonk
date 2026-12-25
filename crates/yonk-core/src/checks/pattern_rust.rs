//! A Rust tuple struct or tuple variant whose number of fields one side
//! changed, where the other side added a pattern with the old number.
//! Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
