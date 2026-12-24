//! A Docker Compose `depends_on`, network or volume the other side removed. Not
//! built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
