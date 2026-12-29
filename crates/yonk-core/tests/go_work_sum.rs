//! `go.work.sum` merges by the rule for `go.sum`: both sides' lines are kept,
//! in Go's order, and one module version with two hashes stays a conflict.

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

const PATH: &str = "go.work.sum";

const BASE: &str = "\
example.com/ant v1.0.0 h1:ant100=
example.com/ant v1.0.0/go.mod h1:ant100mod=
example.com/yak v0.3.0 h1:yak030=
";
const OURS: &str = "\
example.com/ant v1.0.0 h1:ant100=
example.com/ant v1.0.0/go.mod h1:ant100mod=
example.com/bee v1.10.0 h1:bee1100=
example.com/bee v1.10.0/go.mod h1:bee1100mod=
example.com/yak v0.3.0 h1:yak030=
";
const THEIRS: &str = "\
example.com/ant v1.0.0 h1:ant100=
example.com/ant v1.0.0/go.mod h1:ant100mod=
example.com/bee v1.2.0/go.mod h1:bee120mod=
example.com/cat v0.1.0 h1:cat010=
example.com/yak v0.3.0 h1:yak030=
";
/// `v1.2.0` before `v1.10.0`: versions compare as numbers, not as text.
const BOTH: &str = "\
example.com/ant v1.0.0 h1:ant100=
example.com/ant v1.0.0/go.mod h1:ant100mod=
example.com/bee v1.2.0/go.mod h1:bee120mod=
example.com/bee v1.10.0 h1:bee1100=
example.com/bee v1.10.0/go.mod h1:bee1100mod=
example.com/cat v0.1.0 h1:cat010=
example.com/yak v0.3.0 h1:yak030=
";

fn run(path: &str, b: &str, o: &str, t: &str) -> MergeOutcome {
    merge_files_report(Path::new(path), b, o, t, &MergeOptions::default())
        .expect("merges")
        .outcome
}

fn git_conflicts(b: &str, o: &str, t: &str) -> bool {
    !merge_lines(b, o, t, &Labels::default()).is_clean()
}

/// Git conflicts and Yonk gives exactly `want`, in both side orders.
#[track_caller]
fn clean(path: &str, [b, o, t]: [&str; 3], want: &str) {
    for (x, y) in [(o, t), (t, o)] {
        assert!(git_conflicts(b, x, y), "git is clean:\n{x}\n{y}");
        assert_eq!(run(path, b, x, y), MergeOutcome::Clean(want.into()));
    }
}

/// Git conflicts, and so does Yonk, in both side orders.
#[track_caller]
fn conflict([b, o, t]: [&str; 3]) {
    for (x, y) in [(o, t), (t, o)] {
        assert!(git_conflicts(b, x, y), "git is clean:\n{x}\n{y}");
        let r = run(PATH, b, x, y);
        assert!(r.conflicts() > 0, "clean:\n{}", r.text());
    }
}

#[test]
fn modules_added_at_the_same_place() {
    clean(PATH, [BASE, OURS, THEIRS], BOTH);
}

#[test]
fn modules_added_in_a_nested_workspace() {
    clean("sub/go.work.sum", [BASE, OURS, THEIRS], BOTH);
}

#[test]
fn one_added_version_with_two_hashes() {
    let theirs = OURS.replace("h1:bee1100=", "h1:other=");
    conflict([BASE, OURS, &theirs]);
}

#[test]
fn one_hash_changed_two_ways() {
    let ours = BASE.replace("h1:yak030=", "h1:one=");
    let theirs = BASE.replace("h1:yak030=", "h1:two=");
    conflict([BASE, &ours, &theirs]);
}

#[test]
fn a_hash_changed_and_its_line_removed() {
    let ours = BASE.replace("h1:yak030=", "h1:one=");
    let theirs = BASE.replace("example.com/yak v0.3.0 h1:yak030=\n", "");
    conflict([BASE, &ours, &theirs]);
}

/// The additions around the clash would merge; the clash keeps the conflict.
#[test]
fn two_hashes_of_one_go_mod_beside_other_additions() {
    let line = "example.com/bee v1.10.0/go.mod h1:other=\n";
    let theirs = THEIRS.replace("example.com/cat", &format!("{line}example.com/cat"));
    conflict([BASE, OURS, &theirs]);
}

/// Lines out of Go's order are not understood, so git's line merge decides.
#[test]
fn an_unsorted_side_stays_gits_conflict() {
    let theirs = THEIRS.replace(
        "example.com/bee v1.2.0/go.mod h1:bee120mod=\nexample.com/cat v0.1.0 h1:cat010=\n",
        "example.com/cat v0.1.0 h1:cat010=\nexample.com/bee v1.2.0/go.mod h1:bee120mod=\n",
    );
    assert_ne!(theirs, THEIRS);
    conflict([BASE, OURS, &theirs]);
}
