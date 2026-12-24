//! `*.proto` files: refuse a clean line merge that leaves a name twice in one
//! block.
//!
//! Empty for now: [`added_twice`] never refuses, so the result is always git's
//! line merge. yonk-h3a5g fills it in: message fields, enum values and service
//! methods that both sides added in different places of the same block. One
//! field number given to two names is yonk-ef9ju, not this check.

/// The first name, with its block (`T.n`), that `merged` repeats in one block
/// more often than each of `_sides` (base, ours, theirs) does. `None` when
/// there is none or a version can't be read with certainty.
///
/// Empty for now: always `None`.
pub(super) fn added_twice(_sides: [&str; 3], _merged: &str) -> Option<String> {
    None
}
