//! A member that one side renamed wherever a file uses it, while the other side
//! added a use of the old name, too far away for git to conflict:
//!
//! ```go
//! func (t *Target) Scrape(app storage.Appender) error     // ours: was SampleAppender
//! func (t *Target) offset(app storage.SampleAppender)     // theirs adds it
//! ```
//!
//! The member is declared in a file that the merge may not have, or under a
//! receiver whose type nothing here tells, so the other checks can't say that
//! it is gone. Where git conflicts too, the merge itself does
//! ([`crate::merge::renamed_member`], which has the rule); this is the rest.
//!
//! It asks for a review ([`FindingKind::BothEdited`]), and fails nothing unless
//! asked: a side may also move to another member while the old one still works
//! (`getRequest` to `getRequest2`). In 21,894 files that both sides changed,
//! from the merges of six public projects, git was clean in 19 such merges, and
//! people had kept the old name in 13 of them.
//! This check spoke in 8 of 10,431 clean merges of a file from five public
//! projects (January 2027), and people had taken the old name out in 4.

use super::{FileAnalysis, Finding, FindingKind, MergeSide};
use crate::merge::renamed_member::outdated_uses;

/// Run this check over the analyzed files, after all others: what one of them
/// said of the name in the same file is more certain.
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for f in files {
        for found in outdated_uses(f.src, |v| f.tree(v)) {
            let (old, new, uses) = (found.old, found.new, found.uses);
            let reported = out.iter().any(|o| {
                o.path.as_deref() == f.path
                    && o.kind != FindingKind::BothEdited
                    && o.symbol.rsplit('.').next() == Some(old)
            });
            if reported {
                continue;
            }
            let side = match found.by_ours {
                true => MergeSide::Ours,
                false => MergeSide::Theirs,
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BothEdited,
                symbol: old.to_string(),
                side: Some(side),
                message: format!(
                    "{} changed the member `{old}` to `{new}` all over this file, but {} added \
                     {uses} use{} of `{old}` that the merge kept; review whether it still exists",
                    side.name(),
                    side.other().name(),
                    if uses == 1 { "" } else { "s" },
                ),
            });
        }
    }
}
