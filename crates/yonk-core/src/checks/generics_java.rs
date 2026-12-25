//! A Java class or interface whose type parameters one side changed, where the
//! other side added a use with the old type arguments. Not built yet: it
//! reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
