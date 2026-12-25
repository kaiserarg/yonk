//! A Python dataclass that one side made frozen, where the other side added an
//! assignment to one of its fields.
//! Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
