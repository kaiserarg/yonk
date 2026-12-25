//! Plain YAML (`*.yml`, `*.yaml` that is no workflow, Compose, pre-commit or
//! lock file): entries both sides added next to each other.
//!
//! Empty for now: every input is [`Structured::Unsupported`]. The caller asks
//! it only where git's line merge conflicts, and uses its result only when that
//! is clean, so a clean result must be right: no later check looks at it.

use super::Structured;

/// Merge three versions; always [`Structured::Unsupported`] for now, which
/// keeps git's conflict.
pub(super) fn merge(_base: &str, _ours: &str, _theirs: &str) -> Structured {
    Structured::Unsupported
}
