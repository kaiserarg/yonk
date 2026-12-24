//! A Java `extends`, `new` or override that a new `final` or `abstract` of the
//! other side forbids. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
