//! `yonk check [<merge-commit>]`: look for semantic breaks across all the
//! files of a merge. Bead yonk-sk4; the checks themselves are
//! `yonk_core::checks::check_merge`.
//!
//! Git calls a merge driver once per file, so `yonk merge` never sees the
//! other files of the merge. A rename in one file plus a new caller of the
//! old name in another file therefore merges cleanly, file by file, and
//! breaks the build. This command runs after the merge, over every file
//! either side changed, so it sees both halves of such a break.
//!
//! Which merge is checked:
//! - With a revision: that merge commit (its first two parents are ours and
//!   theirs).
//! - Without one, during a merge (`MERGE_HEAD` exists, e.g. after
//!   `git merge --no-commit` or while resolving conflicts): `HEAD` against
//!   `MERGE_HEAD`, with the working tree as the merged result.
//! - Otherwise `HEAD`, which must be a merge commit.
//! - With `--base <ref> --head <ref>` (PR mode, `check_cmd.rs`): `head`
//!   merged onto `base` in memory, as the merge driver would.
//!
//! - With `--onto <rev>` (and `--from <old tip>`, default `ORIG_HEAD`): HEAD
//!   as a rebase or cherry-pick onto `rev`, with the working tree as the
//!   merged result.
//!
//! `--fix` (bead yonk-24fy.3) replays the refactors the other side recorded
//! (`Yonk-Refactor:` trailers, `refactor_replay`) onto the working-tree
//! files holding a broken reference or arity mismatch of that refactor's
//! symbol, then checks again: the merge driver's replay for what it can't
//! see (rebase, cherry-pick, forge merges). Each file is rewritten in full
//! or not at all; a refused replay leaves it as is; `--dry-run` writes
//! nothing. The post-rewrite hook suggests it when it applies. With
//! `--json`, the report gains `fixes` (bead yonk-tzkb): one entry per file
//! `--fix` rewrote (`rewritten`), would rewrite (`would-rewrite`, under
//! `--dry-run`) or left as is (`refused`, with the reason), and the
//! refactors replayed onto it.
//!
//! Exit codes: 0 no break found, 2 a broken reference or duplicate definition
//! was found (with `--strict`, any finding, including both-edited), 1 on error.
//!
//! `--hook <name>` is how the git hooks `yonk setup` installs call this
//! (bead yonk-slg.16; `setup::sync_merge_hooks`). It is silent unless it
//! finds a break, fails open on its own errors (a warning, exit 0), and checks
//! the index, which is what the commit will hold:
//! - `pre-merge-commit`, and `pre-commit` during a merge: a break stops the
//!   commit (exit 3) with the file, the symbol and what to do next; git keeps
//!   the merged result in the working tree and index.
//! - `post-merge`: a merge commit at `HEAD` that the pre-merge-commit hook did
//!   not already clear (a fast-forward to someone else's merge) is checked and
//!   a break reported; it cannot be undone from here, so it exits 0.
//! - `post-rewrite` (bead yonk-o1mg), after `git rebase` and
//!   `git pull --rebase` only: git picks each commit through the merge
//!   driver, one file at a time, and commits it without running the hooks
//!   above. Each picked commit is checked as the three-way merge git made
//!   (base: the old commit's parent, ours: the new parent, theirs: the old
//!   commit, merged: the new commit), and a break is reported. The rebase is
//!   already done, so it exits 0. The hook reads git's `<old> <new>` lines on
//!   stdin; the script copies them to a file first, so a chained user
//!   post-rewrite hook still reads them.
//! - `git cherry-pick` (bead yonk-1h13) merges the picked commit through the
//!   driver too, as base: the picked commit's parent, ours: `HEAD`, theirs:
//!   the picked commit. A pick with conflicts is finished by `git commit`
//!   (also `git cherry-pick --continue`), so `pre-commit` checks it while
//!   `CHERRY_PICK_HEAD` names the picked commit and a break stops the commit.
//!   A clean pick runs no pre-commit hook: `post-commit` checks it when the
//!   `HEAD` reflog says `cherry-pick`, reading the picked commit from
//!   `CHERRY_PICK_HEAD` (still set there) or else from the `-x` trailer
//!   `(cherry picked from commit <oid>)`, and reports a break (exit 0). A pick
//!   `pre-commit` already cleared is not checked again. Rebases also commit
//!   with `CHERRY_PICK_HEAD` set; both hooks leave them to `post-rewrite`.

use std::collections::{BTreeSet, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use crate::gitread::TreeFiles;
use anyhow::{bail, Context, Result};
use clap::{Args, ValueEnum};
use yonk_core::checks::crossfile_conflicts::{self, RunLog};
use yonk_core::checks::{check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles};

/// Exit code when the check found a break.
const EXIT_FOUND: u8 = 2;
/// Exit code on error (git missing, not a repository, not a merge).
const EXIT_ERROR: u8 = 1;

#[derive(Args, Debug)]
pub struct CheckArgs {
    /// Merge commit to check. Default: the merge in progress, else `HEAD`.
    pub rev: Option<String>,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
    /// Exit 2 on any finding, including functions both sides edited, and in PR
    /// mode on a conflict in a file that git merges cleanly.
    #[arg(long)]
    pub strict: bool,
    /// PR mode (`--base`, `--head`): see `check_cmd`.
    #[command(flatten)]
    pub pr: crate::check_cmd::PrArgs,
    /// Run as the named git hook (installed by `yonk setup` and `yonk init`).
    #[arg(
        long,
        value_enum,
        hide = true,
        conflicts_with_all = ["rev", "json", "strict", "base", "head", "fix", "onto", "from"]
    )]
    pub hook: Option<Hook>,
    /// Rewrite the working tree's broken callers with the refactors the other
    /// side recorded (`Yonk-Refactor:` trailers), then check again. For a
    /// merge (in progress or at HEAD), a rebase or cherry-pick (`--onto`), or
    /// a forge merge pulled in. A file whose rewrite is refused is left as is.
    #[arg(long, conflicts_with_all = ["base", "head"])]
    pub fix: bool,
    /// With `--fix`: print what would be rewritten; change nothing. Set by
    /// the global `--dry-run` (`capabilities::apply_dry_run`).
    #[arg(skip)]
    pub dry_run: bool,
    /// Check HEAD as a rebase (or cherry-pick) onto this commit: ours is
    /// where HEAD forked from it, theirs `--from`. Default with `--fix` when
    /// HEAD is not a merge: `@{upstream}`.
    #[arg(long, value_name = "REV", conflicts_with_all = ["rev", "base", "head"])]
    pub onto: Option<String>,
    /// With `--onto`: the branch tip before the rebase [default: ORIG_HEAD].
    #[arg(long, value_name = "REV", conflicts_with_all = ["rev", "base", "head"])]
    pub from: Option<String>,
}

/// The git hooks `yonk check --hook` runs as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Hook {
    PreMergeCommit,
    PreCommit,
    PostMerge,
    PostRewrite,
    PostCommit,
}

/// Exit code of `--hook` when the commit must stop.
const EXIT_HOOK_BREAK: u8 = crate::setup::HOOK_EXIT_BREAK;
/// File under the git dir naming the `MERGE_HEAD` the pre-merge-commit hook
/// cleared, so post-merge does not check the same merge again.
const CLEARED_FILE: &str = "yonk/merge-check-cleared";
/// File under the git dir naming the picked commit and the tree that
/// pre-commit cleared (`<picked> <tree>`), so post-commit does not check the
/// same cherry-pick again.
const PICK_CLEARED_FILE: &str = "yonk/pick-check-cleared";
/// The merge driver's cross-file conflict record under the git dir (bead
/// yonk-slg.60; `merge_cmd::merge_run`).
const MERGE_RUN_FILE: &str = "yonk/merge-run";
/// At most this many rebased commits are checked by `post-rewrite` (the
/// newest ones), so a long rebase onto a busy upstream stays quick.
const MAX_REWRITE_CHECKS: usize = 64;

/// What was checked and what was found.
struct Report {
    /// The merge commit, or `None` for a merge in progress.
    merge: Option<String>,
    ours: String,
    theirs: String,
    base: Option<String>,
    files: usize,
    findings: Vec<Finding>,
}

impl Report {
    fn breaks(&self, strict: bool) -> bool {
        self.findings
            .iter()
            .any(|f| strict || f.kind != FindingKind::BothEdited)
    }
}

/// Checks one merge commit given its three sides, in process (`yonk restack`
/// over a squash-merged parent: base = the parent's tip, ours = `--onto`,
/// theirs = the old branch tip). Returns only the breaking findings (not
/// `both-edited`, as `yonk check` without `--strict`).
pub(crate) fn check_three_way(
    top: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    merged: &str,
) -> Result<Vec<yonk_core::checks::Finding>> {
    let report = scan_three(
        top,
        Some(base.to_string()),
        ours.to_string(),
        theirs.to_string(),
        Merged::Commit(merged.to_string()),
    )?;
    Ok(report
        .findings
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .collect())
}

pub fn run(args: CheckArgs) -> Result<ExitCode> {
    if let Some(hook) = args.hook {
        return Ok(match run_hook(hook) {
            Ok(code) => code,
            Err(err) => {
                // Fail open: a bug or an odd repository must never block a commit.
                eprintln!("yonk check ({}): skipped: {err:#}", hook_name(hook));
                ExitCode::SUCCESS
            }
        });
    }
    if args.pr.active() {
        return crate::check_cmd::run(&args.pr, args.strict, args.json);
    }
    if args.fix {
        return Ok(match run_fix(&args) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("yonk check --fix: {err:#}");
                ExitCode::from(EXIT_ERROR)
            }
        });
    }
    // Errors exit 1 here (main maps errors to 2, which this command reserves
    // for findings).
    match scan(&args) {
        Ok(report) => {
            print(&report, &args);
            let code = if report.breaks(args.strict) {
                EXIT_FOUND
            } else {
                0
            };
            Ok(ExitCode::from(code))
        }
        Err(err) => Ok(crate::capabilities::report_error(
            "yonk check",
            &err,
            args.json,
            EXIT_ERROR,
        )),
    }
}

fn hook_name(hook: Hook) -> &'static str {
    match hook {
        Hook::PreMergeCommit => "pre-merge-commit",
        Hook::PreCommit => "pre-commit",
        Hook::PostMerge => "post-merge",
        Hook::PostRewrite => "post-rewrite",
        Hook::PostCommit => "post-commit",
    }
}

fn run_hook(hook: Hook) -> Result<ExitCode> {
    let top = toplevel()?;
    let git_dir = PathBuf::from(git_text(&top, &["rev-parse", "--absolute-git-dir"])?);
    let cleared = git_dir.join(CLEARED_FILE);
    match hook {
        Hook::PreMergeCommit | Hook::PreCommit => {
            // git writes `MERGE_HEAD` only after pre-merge-commit; there the
            // merged commit is in a `GITHEAD_<oid>` variable instead.
            let theirs = match hook {
                Hook::PreMergeCommit => merging_from_env(),
                _ => git_text(
                    &top,
                    &["rev-parse", "-q", "--verify", "MERGE_HEAD^{commit}"],
                )
                .ok(),
            };
            // An ordinary commit (or an octopus merge): nothing to check, and
            // nothing to print. A cherry-pick finished after conflicts is
            // checked as the pick it is.
            let Some(theirs) = theirs else {
                if hook == Hook::PreCommit {
                    return pre_commit_pick(&top, &git_dir);
                }
                return Ok(ExitCode::SUCCESS);
            };
            let report = scan_at(&top, None, Some(&theirs))?;
            if report.breaks(false) {
                let mut err = std::io::stderr().lock();
                let _ = write_hook_report(&mut err, &report, Shown::MergeStopped);
                return Ok(ExitCode::from(EXIT_HOOK_BREAK));
            }
            if hook == Hook::PreMergeCommit {
                // Best effort: without it post-merge only checks again.
                if let Some(dir) = cleared.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&cleared, &theirs);
            }
            Ok(ExitCode::SUCCESS)
        }
        Hook::PostMerge => {
            let line = git_text(&top, &["rev-list", "--parents", "-n", "1", "HEAD"])?;
            let parents: Vec<&str> = line.split_whitespace().skip(1).collect();
            let [_, theirs] = parents.as_slice() else {
                // A fast-forward to a non-merge, or a squash: no merge to check.
                return Ok(ExitCode::SUCCESS);
            };
            let was_cleared =
                std::fs::read_to_string(&cleared).is_ok_and(|oid| oid.trim() == *theirs);
            let _ = std::fs::remove_file(&cleared);
            if was_cleared {
                return Ok(ExitCode::SUCCESS);
            }
            let report = scan_at(&top, Some("HEAD"), None)?;
            if report.breaks(false) {
                let mut err = std::io::stderr().lock();
                let _ = write_hook_report(&mut err, &report, Shown::PostMerge);
            }
            Ok(ExitCode::SUCCESS)
        }
        Hook::PostRewrite => {
            let mut input = String::new();
            std::io::stdin()
                .read_to_string(&mut input)
                .context("reading the rewritten commits")?;
            let mut err = std::io::stderr().lock();
            let picks = rebased_picks(&input);
            let mut fixable_break = false;
            for &(old, new) in &picks {
                // One odd commit (a root, a merge, a pruned object) must not
                // hide the others: skip it.
                let Ok(Some(report)) = scan_rebased(&top, old, new) else {
                    continue;
                };
                if report.breaks(false) {
                    let _ = write_hook_report(&mut err, &report, Shown::Rebased);
                    fixable_break = fixable_break || has_recorded_fix(&top, &report);
                }
            }
            if fixable_break {
                if let (Some(&(_, first)), Some(&(tip, _))) = (picks.first(), picks.last()) {
                    let onto = git_text(&top, &["rev-parse", "--short", &format!("{first}^")]);
                    let tip = git_text(&top, &["rev-parse", "--short", tip]);
                    if let (Ok(onto), Ok(tip)) = (onto, tip) {
                        let _ = writeln!(
                            err,
                            "Suggestion: the other side recorded these refactors (Yonk-Refactor \
                             trailers). `yonk check --fix --onto {onto} --from {tip}` rewrites the \
                             callers above to match (`--dry-run` to preview)."
                        );
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Hook::PostCommit => post_commit_pick(&top, &git_dir),
    }
}

/// `pre-commit` with no merge in progress: a cherry-pick finished by
/// `git commit` or `git cherry-pick --continue` after conflicts is checked
/// as the merge git made, with the result read from the index. A break stops
/// the commit; a cleared pick is remembered for `post-commit`.
fn pre_commit_pick(top: &Path, git_dir: &Path) -> Result<ExitCode> {
    let Ok(picked) = git_text(
        top,
        &["rev-parse", "-q", "--verify", "CHERRY_PICK_HEAD^{commit}"],
    ) else {
        return Ok(ExitCode::SUCCESS);
    };
    if rebasing(git_dir) {
        return Ok(ExitCode::SUCCESS);
    }
    let Some(report) = scan_pick(top, &picked, Merged::Index)? else {
        return Ok(ExitCode::SUCCESS);
    };
    if report.breaks(false) {
        let mut err = std::io::stderr().lock();
        let _ = write_hook_report(&mut err, &report, Shown::PickStopped);
        return Ok(ExitCode::from(EXIT_HOOK_BREAK));
    }
    // Best effort: without it post-commit only checks again (when it can
    // find the picked commit).
    if let Ok(tree) = git_text(top, &["write-tree"]) {
        let marker = git_dir.join(PICK_CLEARED_FILE);
        if let Some(dir) = marker.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&marker, format!("{picked} {tree}"));
    }
    Ok(ExitCode::SUCCESS)
}

/// `post-commit`: a commit `git cherry-pick` made (the `HEAD` reflog says
/// so) is checked as the merge git made, and a break reported. Ordinary
/// commits and rebases stop after reading the reflog and print nothing.
fn post_commit_pick(top: &Path, git_dir: &Path) -> Result<ExitCode> {
    // No reflog (or no HEAD) is not an error here: post-commit runs on every
    // commit and must stay quiet.
    let subject = git_text(top, &["log", "-g", "-1", "--format=%gs", "HEAD"]).unwrap_or_default();
    if !is_cherry_pick(&subject) {
        return Ok(ExitCode::SUCCESS);
    }
    let marker = git_dir.join(PICK_CLEARED_FILE);
    let cleared = std::fs::read_to_string(&marker).unwrap_or_default();
    let _ = std::fs::remove_file(&marker);
    let picked = match git_text(
        top,
        &["rev-parse", "-q", "--verify", "CHERRY_PICK_HEAD^{commit}"],
    ) {
        Ok(oid) => oid,
        Err(_) => {
            // After conflicts git has already removed CHERRY_PICK_HEAD; a
            // `-x` trailer still names the picked commit. Without one there
            // is nothing to check against, nor when the trailer names a
            // commit this repository does not have (picked from a fork).
            let message = git_text(top, &["log", "-1", "--format=%B", "HEAD"])?;
            let Some(oid) = picked_from(&message) else {
                return Ok(ExitCode::SUCCESS);
            };
            let Ok(oid) = git_text(
                top,
                &["rev-parse", "-q", "--verify", &format!("{oid}^{{commit}}")],
            ) else {
                return Ok(ExitCode::SUCCESS);
            };
            oid
        }
    };
    if !cleared.is_empty() {
        let tree = git_text(top, &["rev-parse", "--verify", "HEAD^{tree}"])?;
        if cleared.trim() == format!("{picked} {tree}") {
            return Ok(ExitCode::SUCCESS);
        }
    }
    let new = git_text(top, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    if let Some(report) = scan_pick(top, &picked, Merged::Commit(new))? {
        if report.breaks(false) {
            let mut err = std::io::stderr().lock();
            let _ = write_hook_report(&mut err, &report, Shown::Picked);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Whether a `HEAD` reflog subject is a commit `git cherry-pick` made: a
/// clean pick (`cherry-pick: <subject>`) or one finished after conflicts
/// (`commit (cherry-pick): <subject>`). Rebase picks say `rebase (pick)`.
fn is_cherry_pick(subject: &str) -> bool {
    subject.starts_with("cherry-pick:") || subject.starts_with("commit (cherry-pick):")
}

/// The commit a `git cherry-pick -x` trailer names: the last
/// `(cherry picked from commit <oid>)` line of `message`.
fn picked_from(message: &str) -> Option<&str> {
    message.lines().rev().find_map(|line| {
        let oid = line
            .trim()
            .strip_prefix("(cherry picked from commit ")?
            .strip_suffix(')')?;
        (oid.len() >= 7 && oid.bytes().all(|b| b.is_ascii_hexdigit())).then_some(oid)
    })
}

/// Whether a rebase is in progress (its picks are `post-rewrite`'s job).
fn rebasing(git_dir: &Path) -> bool {
    git_dir.join("rebase-merge").is_dir() || git_dir.join("rebase-apply").is_dir()
}

/// The `<old> <new>` pairs of git's post-rewrite input worth checking: each
/// new commit made from exactly one old one (a squash or fixup folds several
/// commits into one, which is no longer a single three-way merge), newest
/// last, at most [`MAX_REWRITE_CHECKS`] of them.
fn rebased_picks(input: &str) -> Vec<(&str, &str)> {
    let is_oid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit());
    let pairs: Vec<(&str, &str)> = input
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (old, new) = (words.next()?, words.next()?);
            (is_oid(old) && is_oid(new) && old != new).then_some((old, new))
        })
        .collect();
    let mut picks: Vec<(&str, &str)> = pairs
        .iter()
        .filter(|(_, new)| pairs.iter().filter(|(_, n)| n == new).count() == 1)
        .copied()
        .collect();
    let skip = picks.len().saturating_sub(MAX_REWRITE_CHECKS);
    picks.drain(..skip);
    picks
}

/// Checks rebased commit `new`, picked from `old`, as the three-way merge
/// git made: base `old^`, ours `new^`, theirs `old`, merged `new`. `None`
/// when there is no such merge: a root or merge commit, or a commit that
/// kept its parent (a reword or an amend).
fn scan_rebased(top: &Path, old: &str, new: &str) -> Result<Option<Report>> {
    let new = git_text(
        top,
        &["rev-parse", "--verify", &format!("{new}^{{commit}}")],
    )?;
    scan_pick(top, old, Merged::Commit(new))
}

/// Checks a cherry-pick of `picked` as the three-way merge git made: base
/// `picked^`, theirs `picked`, merged `merged`, and ours the merged commit's
/// parent (or `HEAD`, when the result is still in the index). `None` when
/// there is no such merge: a root or merge commit picked, a merged commit
/// that is not a single-parent commit, or a pick onto its own parent.
fn scan_pick(top: &Path, picked: &str, merged: Merged) -> Result<Option<Report>> {
    let parent = |c: &str| -> Result<Option<String>> {
        let line = git_text(top, &["rev-list", "--parents", "-n", "1", c])?;
        let parents: Vec<&str> = line.split_whitespace().skip(1).collect();
        Ok(match parents.as_slice() {
            [p] => Some((*p).to_string()),
            _ => None,
        })
    };
    let ours = match &merged {
        Merged::MergeCommit(new) | Merged::Commit(new) => parent(new)?,
        Merged::Index | Merged::WorkTree => {
            Some(git_text(top, &["rev-parse", "--verify", "HEAD^{commit}"])?)
        }
    };
    let (Some(base), Some(ours)) = (parent(picked)?, ours) else {
        return Ok(None);
    };
    if base == ours {
        return Ok(None);
    }
    scan_three(top, Some(base), ours, picked.to_string(), merged).map(Some)
}

/// Which break a hook reports, for its wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// pre-merge-commit or pre-commit stopped a merge commit.
    MergeStopped,
    /// post-merge: a merge commit at `HEAD`.
    PostMerge,
    /// post-rewrite: a commit a rebase replayed.
    Rebased,
    /// pre-commit stopped a cherry-pick finished after conflicts.
    PickStopped,
    /// post-commit: a commit `git cherry-pick` made.
    Picked,
}

/// What the hook prints on a break: each finding (file, symbol) and the next
/// step.
fn write_hook_report(out: &mut dyn Write, report: &Report, shown: Shown) -> std::io::Result<()> {
    let breaks: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .collect();
    let short = |oid: &str| oid.chars().take(12).collect::<String>();
    let commit = short(report.merge.as_deref().unwrap_or("?"));
    match shown {
        Shown::PostMerge => writeln!(
            out,
            "yonk check: the merge commit HEAD may break the code across files:"
        )?,
        Shown::Rebased => writeln!(
            out,
            "yonk check: rebased commit {commit} may break the code across files:"
        )?,
        Shown::PickStopped => writeln!(
            out,
            "yonk check: cherry-pick of {} stopped: the picked commit breaks the code across files:",
            short(&report.theirs)
        )?,
        Shown::Picked => writeln!(
            out,
            "yonk check: cherry-picked commit {commit} (from {}) may break the code across files:",
            short(&report.theirs)
        )?,
        Shown::MergeStopped => writeln!(
            out,
            "yonk check: merge commit stopped: the merge breaks the code across files:"
        )?,
    }
    for f in breaks {
        let path = f.path.as_deref().unwrap_or("?");
        writeln!(
            out,
            "  {path}: `{}` ({}): {}",
            f.symbol,
            f.kind.label(),
            f.message
        )?;
    }
    match shown {
        Shown::PostMerge => writeln!(
            out,
            "Fix it in a new commit; `yonk check HEAD` shows the findings again."
        ),
        Shown::Rebased => writeln!(
            out,
            "The rebase replayed this commit file by file and no hook could stop it. Fix the \
             code listed above in a new commit (or amend that commit with `git rebase -i`) \
             before pushing."
        ),
        Shown::PickStopped => writeln!(
            out,
            "Next step: the picked result is kept in the working tree and index. Fix the code \
             listed above, `git add` it, then run `git cherry-pick --continue` (yonk checks it \
             again), or `git cherry-pick --abort` to cancel. `git commit --no-verify` commits \
             as is."
        ),
        Shown::Picked => writeln!(
            out,
            "git cherry-pick merged this commit file by file and no hook could stop it. Fix the \
             code listed above in a new commit (or `git commit --amend`) before pushing."
        ),
        Shown::MergeStopped => writeln!(
            out,
            "Next step: the merged result is kept in the working tree and index. Fix the code \
             listed above, `git add` it, then run `git commit` to finish the merge (yonk checks \
             it again), or `git merge --abort` to cancel. `git commit --no-verify` commits as is."
        ),
    }
}

/// Where the merged version of each file comes from.
enum Merged {
    /// The merge commit checked: its tree also says which files the merge
    /// kept ([`CheckedFiles`]).
    MergeCommit(String),
    /// Another commit's tree (a pick, a rebase, a restack).
    Commit(String),
    /// The working tree (a merge in progress).
    WorkTree,
    /// The index (a merge in progress, from a hook: what the commit will hold).
    Index,
}

impl Merged {
    /// The `cat-file` name of `path`'s merged blob, when it comes from git.
    fn spec(&self, path: &str) -> Option<String> {
        match self {
            Merged::MergeCommit(m) | Merged::Commit(m) => Some(format!("{m}:{path}")),
            Merged::Index => Some(format!(":{path}")),
            Merged::WorkTree => None,
        }
    }
}

fn toplevel() -> Result<PathBuf> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    Ok(PathBuf::from(
        git_text(&cwd, &["rev-parse", "--show-toplevel"]).context("not inside a git repository")?,
    ))
}

fn scan(args: &CheckArgs) -> Result<Report> {
    let top = toplevel()?;
    if args.onto.is_some() || args.from.is_some() {
        let (base, ours, theirs) = rebase_sides(&top, args)?;
        return scan_three(&top, base, ours, theirs, Merged::WorkTree);
    }
    scan_at(&top, args.rev.as_deref(), None)
}

/// The three-way merge a rebase (or cherry-pick) of `--from` onto `--onto`
/// made: ours is where HEAD forked from `--onto` (the commit rebased onto),
/// theirs the old tip, base their merge base.
fn rebase_sides(top: &Path, args: &CheckArgs) -> Result<(Option<String>, String, String)> {
    let onto = args.onto.as_deref().unwrap_or("@{upstream}");
    let onto = git_text(
        top,
        &["rev-parse", "--verify", &format!("{onto}^{{commit}}")],
    )
    .with_context(|| format!("`{onto}` is not a commit; pass `--onto <rev>`"))?;
    let ours = git_text(top, &["merge-base", "HEAD", &onto])
        .context("HEAD and `--onto` share no history")?;
    let from = args.from.as_deref().unwrap_or("ORIG_HEAD");
    let theirs = git_text(
        top,
        &["rev-parse", "--verify", &format!("{from}^{{commit}}")],
    )
    .with_context(|| format!("`{from}` is not a commit; pass `--from <old tip>`"))?;
    let base = git_text(top, &["merge-base", &ours, &theirs]).ok();
    Ok((base, ours, theirs))
}

/// The sides `--fix` repairs: the merge in progress, the merge commit at
/// HEAD, or a rebase (`--onto`, the default when HEAD is not a merge). The
/// merged result is always the working tree, which is what gets rewritten.
fn fix_sides(top: &Path, args: &CheckArgs) -> Result<(Option<String>, String, String)> {
    if args.onto.is_some() || args.from.is_some() {
        return rebase_sides(top, args);
    }
    if let Some(rev) = &args.rev {
        let want = git_text(
            top,
            &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
        )?;
        let head = git_text(top, &["rev-parse", "--verify", "HEAD^{commit}"])?;
        if want != head {
            bail!("--fix rewrites the working tree, so it repairs the merge at HEAD only; check out `{rev}` first");
        }
    }
    if let Ok(theirs) = git_text(top, &["rev-parse", "-q", "--verify", "MERGE_HEAD^{commit}"]) {
        let ours = git_text(top, &["rev-parse", "--verify", "HEAD^{commit}"])?;
        let base = git_text(top, &["merge-base", &ours, &theirs]).ok();
        return Ok((base, ours, theirs));
    }
    match merge_commit(top, "HEAD") {
        Ok((ours, theirs, _)) => {
            let base = git_text(top, &["merge-base", &ours, &theirs]).ok();
            Ok((base, ours, theirs))
        }
        Err(_) if args.rev.is_none() => rebase_sides(top, args),
        Err(e) => Err(e),
    }
}

/// Whether a recorded refactor of the side that broke it matches one of
/// `report`'s findings, so `--fix` may repair it.
fn has_recorded_fix(top: &Path, report: &Report) -> bool {
    let Some(base) = report.base.as_deref() else {
        return false;
    };
    report.findings.iter().any(|f| {
        let Some((_, side)) = fixable(f) else {
            return false;
        };
        let rev = match side {
            MergeSide::Ours => &report.ours,
            MergeSide::Theirs => &report.theirs,
        };
        crate::refactor_replay::recorded(top, base, rev)
            .is_some_and(|ops| !crate::refactor_replay::chain(&ops, &f.symbol).is_empty())
    })
}

/// A file `--fix` leaves as is, and why.
type Refused = (String, String);

/// One file `--fix` rewrites.
struct Fix {
    path: String,
    text: String,
    ops: Vec<String>,
}

/// `yonk check --fix`: for each broken reference (or arity mismatch) whose
/// symbol a recorded refactor of the side that caused it renamed or
/// re-signatured, replay that refactor onto the working-tree file, then
/// check again. Every file is rewritten in full or not at all.
fn run_fix(args: &CheckArgs) -> Result<ExitCode> {
    let top = toplevel()?;
    let (base, ours, theirs) = fix_sides(&top, args)?;
    let report = scan_three(
        &top,
        base.clone(),
        ours.clone(),
        theirs.clone(),
        Merged::WorkTree,
    )?;
    let (fixes, refused) = plan_fixes(&top, &report)?;
    let verb = if args.dry_run {
        "would rewrite"
    } else {
        "rewrote"
    };
    for f in &fixes {
        eprintln!("yonk check --fix: {verb} {} ({})", f.path, f.ops.join("; "));
    }
    for (path, why) in &refused {
        eprintln!("yonk check --fix: left {path} as is: {why}");
    }
    if fixes.is_empty() && refused.is_empty() && report.breaks(false) {
        eprintln!(
            "yonk check --fix: no recorded refactor (Yonk-Refactor trailer) matches these findings"
        );
    }
    let report = if args.dry_run || fixes.is_empty() {
        report
    } else {
        write_fixes(&top, &fixes)?;
        scan_three(&top, base, ours, theirs, Merged::WorkTree)?
    };
    let status = if args.dry_run {
        "would-rewrite"
    } else {
        "rewritten"
    };
    let mut entries: Vec<serde_json::Value> = fixes
        .iter()
        .map(|f| {
            serde_json::json!({
                "path": f.path,
                "status": status,
                "ops": f.ops,
                "reason": null,
            })
        })
        .collect();
    entries.extend(refused.iter().map(|(path, why)| {
        serde_json::json!({
            "path": path,
            "status": "refused",
            "ops": [],
            "reason": why,
        })
    }));
    print_with(&report, args, Some(entries));
    Ok(ExitCode::from(if report.breaks(args.strict) {
        EXIT_FOUND
    } else {
        0
    }))
}

/// A finding `--fix` can act on: a use the other side's refactor broke.
fn fixable(f: &Finding) -> Option<(&str, MergeSide)> {
    match f.kind {
        FindingKind::BrokenReference | FindingKind::ArityMismatch => {
            Some((f.path.as_deref()?, f.side?))
        }
        _ => None,
    }
}

/// The rewrites for `report`'s fixable findings, and the files whose
/// rewrite was refused (with why).
fn plan_fixes(top: &Path, report: &Report) -> Result<(Vec<Fix>, Vec<Refused>)> {
    let Some(base) = report.base.as_deref() else {
        return Ok((Vec::new(), Vec::new()));
    };
    let side_rev = |s: MergeSide| match s {
        MergeSide::Ours => report.ours.as_str(),
        MergeSide::Theirs => report.theirs.as_str(),
    };
    let mut ops_of = std::collections::HashMap::new();
    // (path, side) -> symbols, in a stable order.
    let mut wanted: std::collections::BTreeMap<(String, MergeSide), Vec<String>> =
        Default::default();
    for f in &report.findings {
        let Some((path, side)) = fixable(f) else {
            continue;
        };
        if let std::collections::hash_map::Entry::Vacant(slot) = ops_of.entry(side) {
            slot.insert(
                crate::refactor_replay::recorded(top, base, side_rev(side))
                    .context("reading the recorded refactors")?,
            );
        }
        let syms = wanted.entry((path.to_string(), side)).or_default();
        if !syms.contains(&f.symbol) {
            syms.push(f.symbol.clone());
        }
    }
    // Per file: its ops from each side, oldest first, without repeats.
    let mut per_file: std::collections::BTreeMap<
        String,
        Vec<(MergeSide, Vec<&yonk_core::refactor::Op>)>,
    > = Default::default();
    for ((path, side), syms) in &wanted {
        let ops = &ops_of[side];
        let mut chosen: Vec<&yonk_core::refactor::Op> = Vec::new();
        for op in ops {
            let needed = syms.iter().any(|s| {
                crate::refactor_replay::chain(ops, s)
                    .iter()
                    .any(|c| std::ptr::eq(*c, op))
            });
            if needed {
                chosen.push(op);
            }
        }
        if !chosen.is_empty() {
            per_file
                .entry(path.clone())
                .or_default()
                .push((*side, chosen));
        }
    }
    let mut specs = Vec::new();
    for (path, sides) in &per_file {
        for (side, _) in sides {
            specs.push(Some(format!("{}:{path}", side_rev(*side))));
        }
    }
    let mut recorders = cat_blobs(top, &specs)?.into_iter();
    let mut fixes = Vec::new();
    let mut refused = Vec::new();
    for (path, sides) in &per_file {
        let regular = std::fs::symlink_metadata(top.join(path)).is_ok_and(|m| m.is_file());
        if !regular {
            refused.push((path.clone(), "not a regular file".to_string()));
            continue;
        }
        let current = match std::fs::read(top.join(path)) {
            Ok(b) => match String::from_utf8(b) {
                Ok(t) => t,
                Err(_) => {
                    refused.push((path.clone(), "not UTF-8".to_string()));
                    continue;
                }
            },
            Err(e) => {
                refused.push((path.clone(), format!("cannot read it: {e}")));
                continue;
            }
        };
        let mut text = current.clone();
        let mut done = Vec::new();
        let mut why = None;
        for (_, ops) in sides {
            let recorder = recorders.next().unwrap_or_default();
            match crate::refactor_replay::fix_text(path, &text, &recorder, ops) {
                Ok(Some((t, d))) => {
                    text = t;
                    done.extend(d);
                }
                Ok(None) => {}
                Err(e) => {
                    why = Some(e);
                    break;
                }
            }
        }
        match why {
            Some(e) => refused.push((path.clone(), e)),
            None if text != current => fixes.push(Fix {
                path: path.clone(),
                text,
                ops: done,
            }),
            None => {}
        }
    }
    Ok((fixes, refused))
}

/// Write every fix: each file in full, through a temporary file renamed over
/// it, and only once all the temporary files are written.
fn write_fixes(top: &Path, fixes: &[Fix]) -> Result<()> {
    let mut staged = Vec::with_capacity(fixes.len());
    for f in fixes {
        let dest = top.join(&f.path);
        let tmp = dest.with_file_name(format!(
            ".{}.yonk-fix.tmp",
            dest.file_name().and_then(|n| n.to_str()).unwrap_or("file")
        ));
        let written = std::fs::write(&tmp, &f.text).and_then(|()| {
            // Keep the file's permissions (an executable script stays so).
            if let Ok(meta) = std::fs::metadata(&dest) {
                std::fs::set_permissions(&tmp, meta.permissions())?;
            }
            Ok(())
        });
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            for (t, _) in &staged {
                let _ = std::fs::remove_file(t);
            }
            return Err(e).with_context(|| format!("writing {}", f.path));
        }
        staged.push((tmp, dest));
    }
    for (i, (tmp, dest)) in staged.iter().enumerate() {
        if let Err(e) = std::fs::rename(tmp, dest) {
            for (t, _) in &staged[i..] {
                let _ = std::fs::remove_file(t);
            }
            return Err(e).with_context(|| format!("replacing {}", dest.display()));
        }
    }
    Ok(())
}

/// The commit `git merge` is merging, from the `GITHEAD_<oid>` variable git
/// sets for its hooks; `None` unless there is exactly one.
fn merging_from_env() -> Option<String> {
    let mut oids = std::env::vars_os().filter_map(|(k, _)| {
        let k = k.into_string().ok()?;
        let oid = k.strip_prefix("GITHEAD_")?;
        (!oid.is_empty() && oid.bytes().all(|b| b.is_ascii_hexdigit())).then(|| oid.to_owned())
    });
    let first = oids.next()?;
    oids.next().is_none().then_some(first)
}

/// Checks merge commit `rev`; or `HEAD` merging `index_theirs`, with the
/// merged result read from the index (a hook); or the merge in progress, with
/// the merged result read from the working tree; else `HEAD`.
fn scan_at(top: &Path, rev: Option<&str>, index_theirs: Option<&str>) -> Result<Report> {
    let top = top.to_path_buf();
    let (ours, theirs, merged) = match (rev, index_theirs) {
        (Some(rev), _) => merge_commit(&top, rev)?,
        (None, Some(theirs)) => {
            let ours = git_text(&top, &["rev-parse", "--verify", "HEAD^{commit}"])
                .context("a merge is in progress but HEAD has no commit")?;
            let theirs = git_text(
                &top,
                &["rev-parse", "--verify", &format!("{theirs}^{{commit}}")],
            )?;
            (ours, theirs, Merged::Index)
        }
        (None, None) => match git_text(
            &top,
            &["rev-parse", "-q", "--verify", "MERGE_HEAD^{commit}"],
        ) {
            Ok(theirs) => {
                let ours = git_text(&top, &["rev-parse", "--verify", "HEAD^{commit}"])
                    .context("a merge is in progress but HEAD has no commit")?;
                (ours, theirs, Merged::WorkTree)
            }
            Err(_) => merge_commit(&top, "HEAD")?,
        },
    };
    // No common ancestor (unrelated histories): every file is new on both sides.
    let base = git_text(&top, &["merge-base", &ours, &theirs]).ok();
    scan_three(&top, base, ours, theirs, merged)
}

/// Checks every file `ours` or `theirs` changed since `base` (the empty tree
/// when `None`), with the merged version from `merged`.
fn scan_three(
    top: &Path,
    base: Option<String>,
    ours: String,
    theirs: String,
    merged: Merged,
) -> Result<Report> {
    let top = top.to_path_buf();
    let mut paths = BTreeSet::new();
    for side in [&ours, &theirs] {
        paths.extend(changed_paths(&top, base.as_deref(), side)?);
    }
    let paths: Vec<String> = paths.into_iter().collect();

    // One `git cat-file --batch` for every blob: base, ours, theirs (and the
    // merge commit's tree), in that order per path.
    let mut specs = Vec::with_capacity(paths.len() * 4);
    for p in &paths {
        for rev in [base.as_deref(), Some(ours.as_str()), Some(theirs.as_str())] {
            specs.push(rev.map(|r| format!("{r}:{p}")));
        }
        if let Some(spec) = merged.spec(p) {
            specs.push(Some(spec));
        }
    }
    let mut blobs = cat_blobs(&top, &specs)?.into_iter();
    let mut texts = Vec::with_capacity(paths.len());
    for p in &paths {
        let mut next = || blobs.next().unwrap_or_default();
        let (b, o, t) = (next(), next(), next());
        let m = match &merged {
            Merged::MergeCommit(_) | Merged::Commit(_) | Merged::Index => next(),
            // A file missing from the working tree was deleted by the merge.
            Merged::WorkTree => std::fs::read(top.join(p))
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default(),
        };
        texts.push([b, o, t, m]);
    }
    let files: Vec<FileVersions> = paths
        .iter()
        .zip(&texts)
        .map(|(path, [b, o, t, m])| FileVersions {
            path,
            base: b,
            ours: o,
            theirs: t,
            merged: m,
        })
        .collect();
    // Files neither side changed (a `go.mod`) come from ours' tree.
    let repo = CheckedFiles {
        ours: TreeFiles {
            repo: &top,
            rev: &ours,
            skip: &|_| false,
        },
        merge_commit: match &merged {
            Merged::MergeCommit(m) => Some(m),
            Merged::Commit(_) | Merged::Index | Merged::WorkTree => None,
        },
    };
    let mut findings = check_merge_in(&files, &repo);
    if let Some(log) = merge_run_log(&top, &ours, &theirs) {
        for f in crossfile_dropped(&log, &files) {
            // A break another check already found gains the link instead.
            match findings
                .iter_mut()
                .find(|g| g.path == f.path && g.symbol == f.symbol && g.kind == f.kind)
            {
                Some(g) => g.message = format!("{}; {}", g.message, f.message),
                None => findings.push(f),
            }
        }
    }
    Ok(Report {
        merge: match merged {
            Merged::MergeCommit(m) | Merged::Commit(m) => Some(m),
            Merged::WorkTree | Merged::Index => None,
        },
        ours,
        theirs,
        base,
        files: paths.len(),
        findings,
    })
}

/// The files the checks may consult: ours' tree, and the merge commit's, when
/// there is one, for which files the merge kept.
struct CheckedFiles<'a> {
    ours: TreeFiles<'a>,
    merge_commit: Option<&'a str>,
}

impl RepoFiles for CheckedFiles<'_> {
    fn package_manifests(&self) -> Vec<String> {
        self.ours.package_manifests()
    }

    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        self.ours.files_named(names)
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.ours.files_in(dir)
    }

    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        self.ours.files_under(dir)
    }

    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        files_of_commit(self.ours.repo, self.merge_commit?, paths)
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.ours.read(paths)
    }
}

/// Those of `paths` that are files in `commit`'s tree. `None` if that is
/// unknown: git fails, a path is a submodule or lies in one, or a path holds
/// U+FFFD, as [`changed_paths`] spells a name that is not UTF-8.
fn files_of_commit(top: &Path, commit: &str, paths: &[String]) -> Option<Vec<String>> {
    if paths
        .iter()
        .any(|p| p.contains(char::REPLACEMENT_CHARACTER))
    {
        return None;
    }
    // The whole tree: asked for a path in a submodule, `ls-tree` says nothing.
    let tree = git_bytes(top, &["ls-tree", "-r", "-z", "--full-tree", commit]).ok()?;
    let tree = String::from_utf8_lossy(&tree);
    let mut files = HashSet::new();
    for entry in tree.split_terminator('\0') {
        // `<mode> <type> <oid>\t<path>`
        let (meta, path) = entry.split_once('\t')?;
        if meta.split(' ').nth(1)? == "blob" {
            files.insert(path);
        } else if paths.iter().any(|p| {
            p.strip_prefix(path)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        }) {
            return None;
        }
    }
    let kept = paths.iter().filter(|p| files.contains(p.as_str()));
    Some(kept.cloned().collect())
}

/// The cross-file conflict record the merge driver kept for the merge of
/// `theirs` into `ours` (bead yonk-slg.60, `.git/yonk/merge-run`), if that
/// merge ran with Yonk as the driver. A record of another merge (its key
/// names another `HEAD` or merged commit) is `None`, as is any read error.
fn merge_run_log(top: &Path, ours: &str, theirs: &str) -> Option<RunLog> {
    let git_dir = PathBuf::from(git_text(top, &["rev-parse", "--absolute-git-dir"]).ok()?);
    let text = std::fs::read_to_string(git_dir.join(MERGE_RUN_FILE)).ok()?;
    let log = RunLog::parse(&text)?;
    let mut words = log.key.split(' ');
    let head_matches = words.next() == Some(ours);
    let merged = format!("GITHEAD_{theirs}=");
    (head_matches && words.any(|w| w.starts_with(&merged))).then_some(log)
}

/// Cross-file links the resolution broke (bead yonk-slg.61). For each file
/// whose new code (lines a side added that the merged file still has) uses
/// an entity the merge left in conflict in another file (`log`, the rule of
/// `yonk_core::checks::crossfile_conflicts`), the names that new code uses
/// which that other file had on a side but its resolution no longer has:
/// prometheus f6beddd492fd, where ours' new test reads
/// `parserOpts.EnableUnquotedUTF8Names` and the resolution of `main.go`
/// took theirs, which no longer sets it. One `broken-reference` finding per
/// pair of files, in the file that relies on the dropped names. Only code
/// files are checked, and only conflicts in code files link them.
fn crossfile_dropped(log: &RunLog, files: &[FileVersions]) -> Vec<Finding> {
    let ids = |text: &str| crossfile_conflicts::added_identifiers("", text);
    let mut out = Vec::new();
    for c in files {
        // Only code relies on names: a changelog's prose does not (bead
        // yonk-d6fw).
        if c.merged.is_empty()
            || !crossfile_conflicts::is_code_path(c.path)
            || log.conflicts.iter().all(|(p, _)| p == c.path)
        {
            continue;
        }
        // Identifiers of the lines a side added that the merged file still
        // has (compared trimmed).
        let merged_lines: HashSet<&str> = c.merged.lines().map(str::trim).collect();
        let still = |side: &str| -> String {
            side.lines()
                .filter(|l| merged_lines.contains(l.trim()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let mut used = crossfile_conflicts::added_identifiers(c.base, &still(c.ours));
        used.extend(crossfile_conflicts::added_identifiers(
            c.base,
            &still(c.theirs),
        ));
        if used.is_empty() {
            continue;
        }
        // The conflicted files this one's new code links to, each with the
        // first entity that links them.
        let mut linked: Vec<(&str, &str)> = Vec::new();
        for (p, name) in &log.conflicts {
            if !crossfile_conflicts::is_code_path(p) {
                continue;
            }
            let uses = crossfile_conflicts::short_name(name).is_some_and(|s| used.contains(s));
            if p != c.path && uses && !linked.iter().any(|(q, _)| q == p) {
                linked.push((p, name));
            }
        }
        for (other, entity) in linked {
            let Some(f) = files.iter().find(|f| f.path == other) else {
                continue;
            };
            // Names a side added to the other file (not keywords or locals
            // it always had) that its resolution no longer has.
            let sides = crossfile_conflicts::added_by_either(f.base, f.ours, f.theirs);
            let resolved = ids(f.merged);
            let dropped: Vec<&String> = used
                .iter()
                .filter(|n| n.chars().count() >= 3 && sides.contains(*n) && !resolved.contains(*n))
                .collect();
            let Some(first) = dropped.first() else {
                continue;
            };
            let names = dropped
                .iter()
                .map(|n| format!("`{n}`"))
                .collect::<Vec<_>>()
                .join(", ");
            out.push(Finding {
                path: Some(c.path.to_owned()),
                kind: FindingKind::BrokenReference,
                symbol: (*first).clone(),
                side: None,
                message: format!(
                    "new code here uses `{entity}`, which conflicted in {other}, and relies on {names}, which the resolution of {other} dropped; resolve {other} again or update this file"
                ),
            });
        }
    }
    out
}

/// The first two parents of merge commit `rev`, and the commit itself.
fn merge_commit(top: &Path, rev: &str) -> Result<(String, String, Merged)> {
    let commit = git_text(
        top,
        &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
    )
    .with_context(|| format!("`{rev}` is not a commit"))?;
    let line = git_text(top, &["rev-list", "--parents", "-n", "1", &commit])?;
    let parents: Vec<&str> = line.split_whitespace().skip(1).collect();
    match parents.as_slice() {
        [ours, theirs] => Ok((
            ours.to_string(),
            theirs.to_string(),
            Merged::MergeCommit(commit),
        )),
        [_, _, ..] => bail!("`{rev}` is an octopus merge; only two-parent merges are checked"),
        _ => {
            bail!("`{rev}` is not a merge commit; pass a merge commit, or run this during a merge")
        }
    }
}

/// Paths that differ between `base` (the empty tree when `None`) and `side`.
fn changed_paths(top: &Path, base: Option<&str>, side: &str) -> Result<Vec<String>> {
    let out = match base {
        Some(b) => git_bytes(
            top,
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                b,
                side,
            ],
        )?,
        None => git_bytes(
            top,
            &["ls-tree", "-r", "-z", "--name-only", "--full-tree", side],
        )?,
    };
    Ok(out
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        // `cat-file --batch` reads one object name per line.
        .filter(|p| !p.contains('\n'))
        .collect())
}

/// The text of each `rev:path` blob, in order; `""` for `None`, a missing
/// path or a non-blob. Bytes that are not UTF-8 are replaced.
fn cat_blobs(top: &Path, specs: &[Option<String>]) -> Result<Vec<String>> {
    let wanted: Vec<&str> = specs.iter().flatten().map(String::as_str).collect();
    let mut child = Command::new("git")
        .arg("-C")
        .arg(top)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("running git cat-file")?;
    let mut stdin = child.stdin.take().context("git cat-file stdin")?;
    let input: String = wanted.iter().map(|s| format!("{s}\n")).collect();
    // Write from another thread: git blocks on a full stdout pipe otherwise.
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let mut out = BufReader::new(child.stdout.take().context("git cat-file stdout")?);
    let mut found = Vec::with_capacity(wanted.len());
    let mut header = String::new();
    for _ in &wanted {
        header.clear();
        if out.read_line(&mut header)? == 0 {
            bail!("git cat-file ended early");
        }
        // `<oid> <type> <size>`, or `<name> missing` / `<name> ambiguous`
        // (the name may contain spaces, so look at the end first).
        let line = header.trim_end();
        let fields: Vec<&str> = line.split(' ').collect();
        let absent = line.ends_with(" missing") || line.ends_with(" ambiguous");
        let text = match fields.as_slice() {
            [_, kind, size] if !absent => {
                let size: usize = size.parse().context("git cat-file size")?;
                let mut buf = vec![0; size + 1]; // content plus a newline
                out.read_exact(&mut buf)?;
                buf.pop();
                if *kind == "blob" {
                    String::from_utf8_lossy(&buf).into_owned()
                } else {
                    String::new()
                }
            }
            _ => String::new(),
        };
        found.push(text);
    }
    let _ = writer.join();
    let _ = child.wait();
    let mut found = found.into_iter();
    Ok(specs
        .iter()
        .map(|s| match s {
            Some(_) => found.next().unwrap_or_default(),
            None => String::new(),
        })
        .collect())
}

/// The `yonk check [REV] --json` document (`merge_report` in
/// `schemas/check.schema.json`). This shape is an agent contract: fields may
/// be added, never renamed or removed (bead yonk-et26: one shape, the one
/// agents already parse; its verdict stays `clear`, not `clean`). The
/// printed document adds the `schema` / `schema_version` envelope in front
/// ([`crate::json_out::stamp`], bead yonk-4x6b).
fn json_doc(report: &Report, strict: bool) -> serde_json::Value {
    serde_json::json!({
        "merge": report.merge,
        "ours": report.ours,
        "theirs": report.theirs,
        "base": report.base,
        "files": report.files,
        "clear": !report.breaks(strict),
        "findings": report.findings,
    })
}

fn print(report: &Report, args: &CheckArgs) {
    print_with(report, args, None);
}

/// [`print`], with `--fix`'s `fixes` entries added to the JSON document.
fn print_with(report: &Report, args: &CheckArgs, fixes: Option<Vec<serde_json::Value>>) {
    if args.json {
        let mut doc = json_doc(report, args.strict);
        if let Some(fixes) = fixes {
            doc["fixes"] = serde_json::Value::Array(fixes);
        }
        println!("{}", crate::json_out::stamp("check", doc));
        return;
    }
    let breaks = report.breaks(args.strict);
    for f in &report.findings {
        println!("{f}");
    }
    let n = report.files;
    let files = if n == 1 { "file" } else { "files" };
    if breaks {
        println!(
            "yonk check: the merge may be broken ({} finding(s) in {n} changed {files}); review before pushing",
            report.findings.len()
        );
    } else if report.findings.is_empty() {
        println!("yonk check: clear, no semantic break found in {n} changed {files}");
    } else {
        println!(
            "yonk check: clear, no break found in {n} changed {files}; review the definitions both sides edited"
        );
    }
}

fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

fn git_text(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(dir, args)?)
        .trim()
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// prometheus f6beddd492fd in small (bead yonk-slg.61): ours adds a
    /// test that calls `setFeatureListOptions` and reads the field its case
    /// sets; theirs turns the case into a no-op; `main.go` conflicts inside
    /// `setFeatureListOptions`.
    #[test]
    fn crossfile_dropped_flags_a_resolution_that_drops_what_new_code_uses() {
        let main_base = "func (c *flagConfig) setFeatureListOptions() {\n\tswitch o {\n\t}\n}\n";
        let main_ours = "func (c *flagConfig) setFeatureListOptions() {\n\tswitch o {\n\tcase \"x\":\n\t\tc.parserOpts.EnableUnquotedUTF8Names = true\n\t}\n}\n";
        let main_theirs = "func (c *flagConfig) setFeatureListOptions() {\n\tswitch o {\n\tcase \"x\":\n\t\t// no-op\n\t}\n}\n";
        let test_base = "package main\n";
        let test_ours = "package main\n\nfunc TestX(t *testing.T) {\n\tc.setFeatureListOptions()\n\trequire.True(t, c.parserOpts.EnableUnquotedUTF8Names)\n}\n";
        let log = RunLog {
            key: "k".into(),
            conflicts: vec![(
                "cmd/main.go".into(),
                "flagConfig.setFeatureListOptions".into(),
            )],
            ..RunLog::default()
        };
        let files = |test_merged: &'static str, main_merged: &'static str| {
            vec![
                FileVersions {
                    path: "cmd/main.go",
                    base: main_base,
                    ours: main_ours,
                    theirs: main_theirs,
                    merged: main_merged,
                },
                FileVersions {
                    path: "cmd/features_test.go",
                    base: test_base,
                    ours: test_ours,
                    theirs: test_base,
                    merged: test_merged,
                },
            ]
        };
        // The resolution took theirs for main.go and kept ours' test.
        let found = crossfile_dropped(&log, &files(test_ours, main_theirs));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("cmd/features_test.go"));
        assert_eq!(found[0].symbol, "EnableUnquotedUTF8Names");
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert!(
            found[0].message.contains("cmd/main.go"),
            "{}",
            found[0].message
        );
        assert!(found[0].message.contains("setFeatureListOptions"));

        // The human's resolution: the test dropped too. Nothing to flag.
        assert!(crossfile_dropped(&log, &files(test_base, main_theirs)).is_empty());
        // main.go resolved to ours: the field is still set.
        assert!(crossfile_dropped(&log, &files(test_ours, main_ours)).is_empty());
        // No conflict recorded: no link, nothing to flag.
        let empty = RunLog::default();
        assert!(crossfile_dropped(&empty, &files(test_ours, main_theirs)).is_empty());
        // A conflict in an entity the new code does not use: no link.
        let other = RunLog {
            conflicts: vec![("cmd/main.go".into(), "flagConfig.other".into())],
            ..RunLog::default()
        };
        assert!(crossfile_dropped(&other, &files(test_ours, main_theirs)).is_empty());

        // A changelog whose new prose names the conflicted function and the
        // dropped field is not code: nothing to flag (bead yonk-d6fw).
        let notes = "* setFeatureListOptions sets EnableUnquotedUTF8Names\n";
        let mut with_notes = files(test_base, main_theirs);
        with_notes.push(FileVersions {
            path: "History.md",
            base: "",
            ours: notes,
            theirs: "",
            merged: notes,
        });
        assert!(crossfile_dropped(&log, &with_notes).is_empty());
    }

    #[test]
    fn rebased_picks_keeps_one_to_one_pairs_only() {
        // (git's post-rewrite input, the pairs to check)
        let cases: &[(&str, &[(&str, &str)])] = &[
            ("", &[]),
            ("a1 b1\n", &[("a1", "b1")]),
            // Extra fields after the pair are ignored.
            ("a1 b1 extra\na2 b2\n", &[("a1", "b1"), ("a2", "b2")]),
            // A squash or fixup folds a2 and a3 into b2: not one merge.
            ("a1 b1\na2 b2\na3 b2\n", &[("a1", "b1")]),
            // Junk, half lines and unchanged commits are skipped.
            ("not an oid\na1\na1 a1\nzz b1\n", &[]),
        ];
        for (input, want) in cases {
            assert_eq!(rebased_picks(input), *want, "{input:?}");
        }
    }

    #[test]
    fn is_cherry_pick_reads_the_reflog_subject() {
        // (HEAD reflog subject, made by git cherry-pick?)
        let cases = [
            ("cherry-pick: add caller", true),
            ("commit (cherry-pick): add caller", true),
            ("rebase (pick): add caller", false),
            ("commit: cherry-pick: in the subject", false),
            ("commit (amend): x", false),
            ("revert: x", false),
            ("", false),
        ];
        for (subject, want) in cases {
            assert_eq!(is_cherry_pick(subject), want, "{subject:?}");
        }
    }

    #[test]
    fn picked_from_reads_the_last_x_trailer() {
        // (commit message, the picked commit named)
        let cases: &[(&str, Option<&str>)] = &[
            ("add caller\n", None),
            (
                "add caller\n\n(cherry picked from commit 0123456789abcdef)\n",
                Some("0123456789abcdef"),
            ),
            // A pick of a pick carries two trailers: the last is the source.
            (
                "x\n\n(cherry picked from commit aaaaaaa)\n(cherry picked from commit bbbbbbb)\n",
                Some("bbbbbbb"),
            ),
            (
                "x\n\n  (cherry picked from commit abcdef0)  \n",
                Some("abcdef0"),
            ),
            // Not an object name, too short, or not the trailer's shape.
            ("x\n\n(cherry picked from commit HEAD~1)\n", None),
            ("x\n\n(cherry picked from commit abc)\n", None),
            ("x\n\ncherry picked from commit abcdef0\n", None),
        ];
        for (message, want) in cases {
            assert_eq!(picked_from(message), *want, "{message:?}");
        }
    }

    #[test]
    fn rebased_picks_keeps_the_newest_when_the_rebase_is_long() {
        let input: String = (0..MAX_REWRITE_CHECKS + 5)
            .map(|i| format!("a{i:x} b{i:x}\n"))
            .collect();
        let picks = rebased_picks(&input);
        assert_eq!(picks.len(), MAX_REWRITE_CHECKS);
        assert_eq!(picks[0], ("a5", "b5"));
        let last = MAX_REWRITE_CHECKS + 4;
        assert_eq!(
            *picks.last().unwrap(),
            (format!("a{last:x}").as_str(), format!("b{last:x}").as_str())
        );
    }

    fn sample_report(kind: FindingKind) -> Report {
        Report {
            merge: Some("m1".into()),
            ours: "o1".into(),
            theirs: "t1".into(),
            base: None,
            files: 2,
            findings: vec![Finding {
                path: Some("src/a.ts".into()),
                kind,
                symbol: "foo".into(),
                side: Some(MergeSide::Ours),
                message: "msg".into(),
            }],
        }
    }

    /// `yonk check --json` keeps the shape agents already parse (bead
    /// yonk-et26): `clear` (not `clean`), exact keys; the envelope is added
    /// only when printing (bead yonk-4x6b).
    #[test]
    fn json_doc_keeps_the_existing_shape() {
        let v = json_doc(&sample_report(FindingKind::BrokenReference), false);
        assert_eq!(
            v,
            serde_json::json!({
                "base": null,
                "clear": false,
                "files": 2,
                "findings": [{
                    "kind": "broken-reference",
                    "message": "msg",
                    "path": "src/a.ts",
                    "side": "ours",
                    "symbol": "foo"
                }],
                "merge": "m1",
                "ours": "o1",
                "theirs": "t1"
            })
        );
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["base", "clear", "files", "findings", "merge", "ours", "theirs"]
        );
        assert!(v.get("schema").is_none() && v.get("clean").is_none());
    }

    #[test]
    fn json_doc_clear_follows_strict() {
        // (kind, strict, clear)
        let table = [
            (FindingKind::BothEdited, false, true),
            (FindingKind::BothEdited, true, false),
            (FindingKind::BrokenReference, false, false),
            (FindingKind::BrokenReference, true, false),
        ];
        for (kind, strict, clear) in table {
            let v = json_doc(&sample_report(kind), strict);
            assert_eq!(
                v["clear"],
                serde_json::json!(clear),
                "{kind:?} strict={strict}"
            );
        }
        let mut empty = sample_report(FindingKind::BothEdited);
        empty.findings.clear();
        assert_eq!(json_doc(&empty, true)["clear"], serde_json::json!(true));
    }

    /// A temp git repo, removed on drop.
    struct Repo(PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Repo {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("yonk-check-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let r = Repo(dir);
            r.git(&["init", "-q", "-b", "main"]);
            r
        }

        fn git(&self, args: &[&str]) -> String {
            let user = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
            git_text(&self.0, &[&user[..], args].concat()).unwrap()
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn commit(&self, message: &str) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", message]);
        }
    }

    /// Ours embeds `a/page.txt`, theirs empties or deletes it, and git merges
    /// the two. Only the merge commit's tree tells the two apart.
    #[test]
    fn a_merge_commit_says_which_files_the_merge_kept() {
        let embed = "package a\n\nimport _ \"embed\"\n\n//go:embed page.txt\nvar Page string\n";
        for delete in [false, true] {
            let r = Repo::new(&format!("merge-kept-{delete}"));
            r.write("go.mod", "module example.com/m\n\ngo 1.22\n");
            r.write("a/a.go", "package a\n");
            r.write("a/page.txt", "page\n");
            r.commit("base");
            r.git(&["checkout", "-q", "-b", "theirs"]);
            if delete {
                std::fs::remove_file(r.0.join("a/page.txt")).unwrap();
            } else {
                r.write("a/page.txt", "");
            }
            r.commit("theirs");
            r.git(&["checkout", "-q", "main"]);
            r.write("a/embed.go", embed);
            r.commit("ours");
            r.git(&["merge", "-q", "--no-ff", "-m", "merge", "theirs"]);

            let report = scan_at(&r.0, Some("HEAD"), None).unwrap();
            let found: Vec<&str> = report.findings.iter().map(|f| f.symbol.as_str()).collect();
            let want: &[&str] = if delete { &["a/page.txt"] } else { &[] };
            assert_eq!(found, want, "delete: {delete}");

            let ours = r.git(&["rev-parse", "HEAD^1"]);
            let merge = r.git(&["rev-parse", "HEAD"]);
            let paths = ["a/page.txt", "a/a.go", "a", "nope"].map(str::to_string);
            let kept = |merge_commit| {
                let files = CheckedFiles {
                    ours: TreeFiles {
                        repo: &r.0,
                        rev: &ours,
                        skip: &|_| false,
                    },
                    merge_commit,
                };
                files.in_merged_tree(&paths)
            };
            let in_merge: &[&str] = if delete {
                &["a/a.go"]
            } else {
                &["a/page.txt", "a/a.go"]
            };
            let in_merge: Vec<String> = in_merge.iter().map(|p| p.to_string()).collect();
            assert_eq!(
                kept(Some(merge.as_str())),
                Some(in_merge),
                "delete: {delete}"
            );
            // Without a merge commit, and on an error, nothing is known.
            assert_eq!(kept(None), None);
            assert_eq!(kept(Some("no-such-commit")), None);
        }
    }

    #[test]
    fn files_of_a_commit_are_unknown_in_a_submodule_or_by_a_lossy_name() {
        let r = Repo::new("files-of-commit");
        r.write("d/a", "a\n");
        r.commit("files");
        let head = r.git(&["rev-parse", "HEAD"]);
        let info = format!("160000,{head},d/sub");
        r.git(&["update-index", "--add", "--cacheinfo", &info]);
        r.git(&["commit", "-q", "-m", "submodule"]);
        let kept = |paths: &[&str]| {
            let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
            files_of_commit(&r.0, "HEAD", &paths)
        };
        let listed = vec!["d/a".to_string()];
        assert_eq!(kept(&["d/a", "d/sub-x", "d/su"]), Some(listed));
        for path in ["d/sub", "d/sub/x/y", "d/\u{fffd}"] {
            assert_eq!(kept(&["d/a", path]), None, "{path}");
        }
    }
}
