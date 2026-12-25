//! A Dockerfile build stage that one side renamed or removed, where the other
//! side added a use of it (`FROM build`, `COPY --from=build`).
//! Not built yet: it reports nothing.

use super::{FileVersions, Finding};

pub(super) fn run(_files: &[FileVersions], _out: &mut Vec<Finding>) {}
