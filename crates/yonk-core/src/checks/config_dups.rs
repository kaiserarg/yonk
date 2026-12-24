//! `yonk check`: a key both sides add to one JSON or YAML mapping. Not built
//! yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
