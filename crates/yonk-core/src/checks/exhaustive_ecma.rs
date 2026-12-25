//! A TypeScript `switch` that one side added with a `never` check in its
//! `default`, where the other side added a member to the union or enum it
//! switches on. Not built yet: it reports nothing.

use super::{FileAnalysis, Finding};

pub(super) fn run(_files: &[FileAnalysis], _opaque: &[&str], _out: &mut Vec<Finding>) {}
