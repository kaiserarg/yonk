//! A new Go file whose `package` clause is the directory's old name after the
//! other side renamed the package. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
