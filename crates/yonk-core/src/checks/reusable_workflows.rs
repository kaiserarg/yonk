//! A reusable GitHub workflow whose inputs, secrets or outputs one side changed,
//! where the other side added a call of it as it was.
//! Not built yet: it reports nothing.

use super::{FileVersions, Finding};

pub(super) fn run(_files: &[FileVersions], _out: &mut Vec<Finding>) {}
