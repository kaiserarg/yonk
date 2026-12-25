//! A list that one side removed items from, where the other side changed other
//! items. It declines every case, on purpose: this place sees one unit, and
//! whether such a merge is right depends on the rest of the file.
//!
//! - A name one side removes from a parameter list can be one that the other
//!   side starts to pass in another unit.
//! - New lines can use a component or a function of the same file whose props
//!   or parameters the other side removed, renamed or made required. Even
//!   `<Undo />` and `isOff()`, which pass nothing, can break that way.
//!
//! A rule here needs the three whole files, as `import_edits` gets them. The
//! cases it must keep as conflicts are in `tests/list_removals.rs`.

use super::line;
use crate::{EntityKind, Language};

pub(super) fn merge(
    _texts: [&str; 3],
    _kind: EntityKind,
    _opts: &line::MergeOptions,
    _lang: Language,
) -> Option<String> {
    None
}
