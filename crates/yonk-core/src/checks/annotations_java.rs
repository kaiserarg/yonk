//! A Java annotation whose elements one side renamed, removed or added without
//! a default, where the other side added a use of it as it was.
//! Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
