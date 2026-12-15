//! Fuzz delete-versus-change merges for false clean merges (the worst bug).
//!
//! The input bytes drive the generator in
//! `crates/yonk-core/src/merge/delete_vs_change.rs` (shared with the property
//! test `merge::delete_vs_change_tests`): one side deletes a function or
//! method, the other edits, moves, renames, wraps or unwraps it, in
//! TypeScript, JavaScript, Python or Go. The merge must conflict, or be
//! clean only where git's line merge is clean and byte-identical to it.
//! When the changing side left the target alone, it must be the one right
//! clean merge.

#![no_main]

use libfuzzer_sys::fuzz_target;
use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files_report, MergeOptions, MergeOutcome};

#[path = "../../crates/yonk-core/src/merge/delete_vs_change.rs"]
mod generator;

fuzz_target!(|data: &[u8]| {
    let c = generator::case(data);
    let r = merge_files_report(
        Path::new(c.path),
        &c.base,
        &c.ours,
        &c.theirs,
        &MergeOptions::default(),
    )
    .expect("merge_files_report returns Ok for every input");
    let show = |merged: &str| {
        format!(
            "{}\n--- base\n{}--- ours\n{}--- theirs\n{}--- merged\n{merged}",
            c.label, c.base, c.ours, c.theirs
        )
    };
    match (&r.outcome, c.changed) {
        (MergeOutcome::Clean(text), true) => {
            let git = merge_lines(&c.base, &c.ours, &c.theirs, &Labels::default());
            assert!(
                git.is_clean() && git.text == *text,
                "FALSE CLEAN MERGE: {}",
                show(text)
            );
        }
        (MergeOutcome::Clean(text), false) => {
            if let Some(want) = &c.want {
                assert_eq!(text, want, "wrong clean merge: {}", show(text));
            }
        }
        (MergeOutcome::Conflict { merged, .. }, false) => {
            assert!(c.want.is_none(), "false conflict: {}", show(merged));
        }
        (MergeOutcome::Conflict { .. }, true) => {}
    }
});
