//! A TypeScript or JavaScript call through an instance of a method the other
//! side made static, or the reverse. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
