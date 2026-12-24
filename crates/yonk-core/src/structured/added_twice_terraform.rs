//! Terraform `*.tf` files: refuse a clean line merge that leaves an argument
//! twice in one block.
//!
//! Empty for now: [`added_twice`] never refuses, so the result is always git's
//! line merge. yonk-xh99a fills it in: arguments that both sides added in
//! different places of the same block. Nested blocks may repeat, and text in
//! heredocs and comments doesn't count.

/// The first name, with its block (`T.n`), that `merged` repeats in one block
/// more often than each of `_sides` (base, ours, theirs) does. `None` when
/// there is none or a version can't be read with certainty.
///
/// Empty for now: always `None`.
pub(super) fn added_twice(_sides: [&str; 3], _merged: &str) -> Option<String> {
    None
}
