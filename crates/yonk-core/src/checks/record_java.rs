//! A Java record component that one side renamed or removed, where the other
//! side added a call of its accessor. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
