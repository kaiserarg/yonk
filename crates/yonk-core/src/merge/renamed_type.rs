//! The code of a definition whose name has neither `(` nor `=` after it.
//!
//! ```js
//! class Kind {        // ours: class KindB {
//!   // one           //         // two
//! }                   //       }
//! ```
//!
//! To tell a renamed definition from a new one, [`super::renamed_in_place`]
//! looks for the line that defines the name. [`super::defines`] knows it by what
//! follows the name, so it finds a function or an assignment, but no class,
//! interface, struct or enum, no generic function and no constant with a type.

use super::{code_line, mentions, replace_word};
use crate::EntityKind;

/// The code lines of `src`, a unit of `kind` named `name`, from its first line
/// on that names it and is no comment, decorator or attribute, with the name
/// replaced by a placeholder. `None` for a unit that is no definition.
pub(super) fn nameless_code(kind: EntityKind, src: &str, name: &str) -> Option<Vec<String>> {
    if name.is_empty()
        || matches!(
            kind,
            EntityKind::Interstitial | EntityKind::Statement | EntityKind::Import
        )
    {
        return None;
    }
    let code: Vec<&str> = src.lines().filter_map(code_line).collect();
    let start = code
        .iter()
        .position(|l| mentions(l, name) && !l.starts_with(['/', '*', '#', '@']))?;
    let code = code[start..].iter();
    Some(code.map(|l| replace_word(l, name)).collect())
}
