//! `yonk sync-pr <branch>`: re-merge the base into a PR branch with the Yonk
//! driver and push only a clean, checked merge. Bead yonk-dff.9.1.
//!
//! Built for a CI job (the Action in `integrations/github-action/sync/`) that
//! keeps open agent PRs conflict-free as `main` moves. Steps, stopping at the
//! first one that doesn't succeed:
//!
//! 1. `git fetch <remote> <base> <branch>` into the remote-tracking refs.
//! 2. Nothing to do when `<remote>/<base>` is already in the branch.
//! 3. In a temporary detached worktree at `<remote>/<branch>` (the caller's
//!    checkout is never touched): `git merge --no-ff <remote>/<base>` with
//!    this binary as the merge driver for the MVP languages (the repo's own
//!    `.gitattributes` still wins). When the base holds a squash of the PR's
//!    stacked parent (bead yonk-367i, see [`absorbed_parent_tip`]), the merge
//!    is made over the parent's tip instead of the recorded merge base:
//!    `git merge-tree --merge-base=<tip>`, committed with both heads as
//!    parents, so lines the PR deleted from its parent stay deleted.
//! 4. A conflict: the conflicted paths are listed with each file's conflict
//!    packet summary (the conflicted entities, kind and how each side changed
//!    them, and both sides' intents; bead yonk-dff.9.2, read with
//!    `yonk conflicts --json`), the merge is aborted and nothing is pushed
//!    (exit 1). A summary that can't be read leaves just the paths.
//! 5. `yonk check HEAD` on the merge commit; a semantic break, or a check
//!    that could not run, pushes nothing.
//! 6. `git push <remote> HEAD:refs/heads/<branch>`: never forced, so a branch
//!    that moved meanwhile rejects the push (exit 2) instead of losing work.
//!
//! `--no-push` (or the global `--dry-run`) stops after the check.
//!
//! Exit codes: 0 merged and pushed (or up to date, or clean with `--no-push`);
//! 1 conflict or semantic break, nothing pushed; 2 refused or a step failed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::Result;
use clap::Args;
use serde_json::{json, Value};

use crate::merge_cmd::in_memory::KEEP_PACKETS_ENV;

/// Attribute lines that route the MVP languages to the driver, given to git
/// with the lowest priority (the repo's `.gitattributes` still wins). Same
/// list as `yonk setup` writes.
const ATTR_LINES: &[&str] = &[
    "*.ts merge=yonk",
    "*.tsx merge=yonk",
    "*.js merge=yonk",
    "*.jsx merge=yonk",
    "*.mjs merge=yonk",
    "*.cjs merge=yonk",
    "*.py merge=yonk",
    "*.go merge=yonk",
];

#[derive(Args, Debug)]
pub struct SyncPrArgs {
    /// The PR's head branch (a branch on `--remote`).
    #[arg(value_name = "BRANCH")]
    pub branch: String,
    /// Branch to merge in. Default: the remote's default branch
    /// (`<remote>/HEAD`), else `main`.
    #[arg(long, value_name = "BRANCH")]
    pub base: Option<String>,
    /// Remote to fetch from and push to.
    #[arg(long, default_value = "origin", value_name = "NAME")]
    pub remote: String,
    /// Merge and check, but don't push.
    #[arg(long)]
    pub no_push: bool,
    /// Set by the global `--dry-run`: same as `--no-push`.
    #[arg(skip)]
    pub dry_run: bool,
    /// Print the result as a `yonk/sync-pr` JSON document.
    #[arg(long)]
    pub json: bool,
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The base is already in the branch: nothing merged, nothing pushed.
    UpToDate,
    /// Merged cleanly and the check passed (pushed unless `--no-push`).
    Merged,
    /// The merge conflicted: aborted, nothing pushed.
    Conflict,
    /// `yonk check` found a semantic break: nothing pushed.
    Breaks,
    /// Refused, or a step failed (fetch, merge, check, push).
    Error,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Outcome::UpToDate => "up-to-date",
            Outcome::Merged => "merged",
            Outcome::Conflict => "conflict",
            Outcome::Breaks => "breaks",
            Outcome::Error => "error",
        }
    }

    fn exit(self) -> u8 {
        match self {
            Outcome::UpToDate | Outcome::Merged => 0,
            Outcome::Conflict | Outcome::Breaks => 1,
            Outcome::Error => 2,
        }
    }
}

#[derive(Debug)]
struct Report {
    branch: String,
    base: String,
    remote: String,
    outcome: Outcome,
    /// `<remote>/<branch>` before the merge.
    head: Option<String>,
    /// `<remote>/<base>`.
    base_head: Option<String>,
    /// The merge commit, when one was made.
    merge: Option<String>,
    /// The absorbed parent tip the merge was made over, when the base holds
    /// a squash of the PR's parent; `None` for the recorded merge base.
    parent_tip: Option<String>,
    pushed: bool,
    conflicts: Vec<String>,
    /// Per conflicted file, its conflict packet summary: `path`, `intent`
    /// (`ours`, `theirs`) and `entities` (`kind`, `name`, `ours`, `theirs`).
    packets: Vec<Value>,
    findings: Vec<Value>,
    message: String,
    next_step: Option<String>,
}

impl Report {
    fn to_json(&self) -> Value {
        crate::json_out::stamp(
            "sync-pr",
            json!({
                "branch": self.branch,
                "base": self.base,
                "remote": self.remote,
                "outcome": self.outcome.name(),
                "head": self.head,
                "base_head": self.base_head,
                "merge": self.merge,
                "parent_tip": self.parent_tip,
                "pushed": self.pushed,
                "conflicts": self.conflicts,
                "packets": self.packets,
                "findings": self.findings,
                "message": self.message,
                "next_step": self.next_step,
            }),
        )
    }

    fn to_text(&self) -> String {
        let mut out = format!(
            "yonk sync-pr {}: {} ({})\n",
            self.branch,
            self.outcome.name(),
            self.message
        );
        for path in &self.conflicts {
            out.push_str(&format!("  conflict  {path}\n"));
            let packet = self.packets.iter().find(|p| p["path"] == path.as_str());
            for e in packet
                .and_then(|p| p["entities"].as_array())
                .into_iter()
                .flatten()
            {
                out.push_str(&format!(
                    "            {} {}  ours: {}, theirs: {}\n",
                    e["kind"].as_str().unwrap_or(""),
                    e["name"].as_str().unwrap_or(""),
                    e["ours"].as_str().unwrap_or(""),
                    e["theirs"].as_str().unwrap_or("")
                ));
            }
        }
        for f in &self.findings {
            out.push_str(&format!(
                "  break     {}  {}\n",
                f["path"].as_str().unwrap_or(""),
                f["message"].as_str().unwrap_or("")
            ));
        }
        if let Some(next) = &self.next_step {
            out.push_str(&format!("next: {next}\n"));
        }
        out
    }
}

pub fn run(args: SyncPrArgs) -> Result<ExitCode> {
    let report = sync_pr(&args);
    if args.json {
        println!("{}", report.to_json());
    } else if report.outcome == Outcome::Error {
        eprint!("{}", report.to_text());
    } else {
        print!("{}", report.to_text());
    }
    Ok(ExitCode::from(report.outcome.exit()))
}

fn sync_pr(args: &SyncPrArgs) -> Report {
    let mut report = Report {
        branch: args.branch.clone(),
        base: args.base.clone().unwrap_or_default(),
        remote: args.remote.clone(),
        outcome: Outcome::Error,
        head: None,
        base_head: None,
        merge: None,
        parent_tip: None,
        pushed: false,
        conflicts: Vec::new(),
        packets: Vec::new(),
        findings: Vec::new(),
        message: String::new(),
        next_step: None,
    };
    if let Err((message, next)) = attempt(args, &mut report) {
        report.outcome = Outcome::Error;
        report.message = message;
        report.next_step = Some(next);
    }
    report
}

/// A failure: what went wrong and the next step.
type Stop = (String, String);

fn attempt(args: &SyncPrArgs, report: &mut Report) -> Result<(), Stop> {
    let cwd = std::env::current_dir().map_err(|e| {
        (
            format!("reading the current directory: {e}"),
            "run yonk from inside the repository".into(),
        )
    })?;
    let top = PathBuf::from(git(&cwd, &["rev-parse", "--show-toplevel"]).map_err(|e| {
        (
            format!("not inside a git repository ({e})"),
            "cd into a clone of the repository".into(),
        )
    })?);
    let remote = args.remote.as_str();
    if !is_name(remote) || git(&top, &["remote", "get-url", remote]).is_err() {
        return Err((
            format!("no remote named {remote:?}"),
            "pass the remote the PR branches live on with --remote".into(),
        ));
    }
    let base = match &args.base {
        Some(b) => b.clone(),
        None => default_base(&top, remote),
    };
    report.base = base.clone();
    for (flag, name) in [("<BRANCH>", &args.branch), ("--base", &base)] {
        if !is_name(name) || git(&top, &["check-ref-format", "--branch", name]).is_err() {
            return Err((
                format!("{flag} {name:?} is not a branch name"),
                format!("pass a branch name as {flag}"),
            ));
        }
    }
    if args.branch == base {
        return Err((
            format!("{} is the base branch", args.branch),
            "pass the PR's head branch, not the branch it merges into".into(),
        ));
    }

    // 1. Fetch both branches into the remote-tracking refs.
    let (branch_ref, base_ref) = (
        format!("refs/remotes/{remote}/{}", args.branch),
        format!("refs/remotes/{remote}/{base}"),
    );
    let specs = [
        format!("+refs/heads/{}:{branch_ref}", args.branch),
        format!("+refs/heads/{base}:{base_ref}"),
    ];
    git(
        &top,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            remote,
            &specs[0],
            &specs[1],
        ],
    )
    .map_err(|e| {
        (
            format!("git fetch {remote} failed: {e}"),
            format!(
                "check that {remote} has branches {} and {base}",
                args.branch
            ),
        )
    })?;
    let head = git(
        &top,
        &["rev-parse", "--verify", &format!("{branch_ref}^{{commit}}")],
    )
    .map_err(|e| (format!("reading {branch_ref}: {e}"), "re-run".into()))?;
    let base_head = git(
        &top,
        &["rev-parse", "--verify", &format!("{base_ref}^{{commit}}")],
    )
    .map_err(|e| (format!("reading {base_ref}: {e}"), "re-run".into()))?;
    report.head = Some(head.clone());
    report.base_head = Some(base_head.clone());

    // 2. Already contains the base.
    if git(&top, &["merge-base", "--is-ancestor", &base_head, &head]).is_ok() {
        report.outcome = Outcome::UpToDate;
        report.message = format!("{} already contains {remote}/{base}", args.branch);
        return Ok(());
    }

    // 3. Merge in a temporary worktree: over the absorbed parent tip when
    // the base holds a squash of the PR's parent, else over the merge base.
    let tip = absorbed_parent_tip(&top, &base_head, &head);
    report.parent_tip = tip.clone();
    let wt = TempWorktree::create(&top, &head)?;
    let msg = format!("Merge {remote}/{base} into {} (yonk sync-pr)", args.branch);
    let merged = match &tip {
        Some(tip) => merge_over_tip(&wt, tip, &head, &base_head, &msg, report)?,
        None => merge_recorded(&wt, &base_head, &msg, report)?,
    };
    if !merged {
        report.outcome = Outcome::Conflict;
        report.message = match &tip {
            Some(tip) => format!(
                "merging {remote}/{base} over the parent tip {} (squashed into {base}) conflicts in {} file(s) even with yonk; nothing pushed",
                short(tip),
                report.conflicts.len()
            ),
            None => format!(
                "merging {remote}/{base} conflicts in {} file(s) even with yonk; nothing pushed",
                report.conflicts.len()
            ),
        };
        report.next_step = Some(match &tip {
            Some(tip) => format!(
                "on {}: `git rebase --onto {remote}/{base} {}` replays only the branch's own commits onto the squash; then `yonk conflicts` and `yonk resolve`",
                args.branch,
                short(tip)
            ),
            None => format!(
                "on {}: `yonk sync --onto {base}`, then `yonk conflicts` and `yonk resolve`",
                args.branch
            ),
        });
        return Ok(());
    }
    let merge_commit = git(&wt.path, &["rev-parse", "HEAD"])
        .map_err(|e| (format!("reading the merge commit: {e}"), "re-run".into()))?;
    report.merge = Some(merge_commit.clone());

    // 5. Semantic check on the merge commit.
    check(&wt.path, report)?;
    if report.outcome == Outcome::Breaks {
        return Ok(());
    }

    // 6. Push, never forced.
    if args.no_push || args.dry_run {
        report.outcome = Outcome::Merged;
        report.message = format!(
            "merged {remote}/{base}{} cleanly; not pushed (--no-push)",
            over(report)
        );
        return Ok(());
    }
    let dest = format!("{merge_commit}:refs/heads/{}", args.branch);
    git(&wt.path, &["push", "--quiet", remote, &dest]).map_err(|e| {
        (
            format!("git push failed (never forced): {e}"),
            format!(
                "{} probably moved while merging: re-run `yonk sync-pr {}`",
                args.branch, args.branch
            ),
        )
    })?;
    report.pushed = true;
    report.outcome = Outcome::Merged;
    report.message = format!("merged {remote}/{base}{} cleanly and pushed", over(report));
    Ok(())
}

/// ` over the parent tip <short>` when the merge was made over one.
fn over(report: &Report) -> String {
    report
        .parent_tip
        .as_deref()
        .map(|t| format!(" over the parent tip {}", short(t)))
        .unwrap_or_default()
}

fn short(id: &str) -> &str {
    &id[..id.len().min(12)]
}

/// `git merge --no-ff <base_head>` in the worktree (git picks the merge
/// base). `Ok(false)` on a conflict, with the conflicted paths and their
/// packets in `report`; the merge is aborted.
fn merge_recorded(
    wt: &TempWorktree,
    base_head: &str,
    msg: &str,
    report: &mut Report,
) -> Result<bool, Stop> {
    let mut merge = vec![];
    for c in &wt.config {
        merge.push("-c");
        merge.push(c.as_str());
    }
    merge.extend(["merge", "--no-ff", "--no-edit", "-m", msg, base_head]);
    let Err(err) = git(&wt.path, &merge) else {
        return Ok(true);
    };
    // 4. A conflict leaves MERGE_HEAD; anything else is a failed step.
    if git(&wt.path, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_err() {
        return Err((
            format!("git merge failed: {err}"),
            "see the error above (a missing user.name/user.email is a common cause)".into(),
        ));
    }
    report.conflicts = git(&wt.path, &["diff", "--name-only", "--diff-filter=U"])
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default();
    // Read the packets the driver wrote before the abort removes the
    // markers they describe.
    report.packets = packet_summaries(&wt.path, &report.conflicts);
    let _ = git(&wt.path, &["merge", "--abort"]);
    Ok(false)
}

/// The merge over the absorbed parent `tip`: `git merge-tree` with the
/// driver, then a merge commit of `head` and `base_head` with that tree,
/// checked out in the worktree. `Ok(false)` on a conflict: the conflicted
/// paths (and, best effort, their packets) are in `report`, nothing is
/// committed.
fn merge_over_tip(
    wt: &TempWorktree,
    tip: &str,
    head: &str,
    base_head: &str,
    msg: &str,
    report: &mut Report,
) -> Result<bool, Stop> {
    let failed = |e: String| {
        (
            format!("merging over the parent tip {} failed: {e}", short(tip)),
            "nothing was pushed; re-run, or merge by hand".to_string(),
        )
    };
    match merge_over(&wt.path, &wt.config, tip, head, base_head).map_err(failed)? {
        TipMerge::Clean(tree) => {
            let mut args: Vec<&str> = Vec::new();
            for c in &wt.config {
                args.extend(["-c", c.as_str()]);
            }
            args.extend(["commit-tree", &tree, "-p", head, "-p", base_head, "-m", msg]);
            let commit = git(&wt.path, &args).map_err(|e| {
                (
                    format!("git commit-tree failed: {e}"),
                    "see the error above (a missing user.name/user.email is a common cause)".into(),
                )
            })?;
            git(&wt.path, &["checkout", "-q", "--detach", &commit]).map_err(failed)?;
            Ok(true)
        }
        TipMerge::Conflict { tree, paths } => {
            // Put the conflicted result in the worktree so the packets the
            // driver wrote still describe files with markers.
            if git(&wt.path, &["read-tree", "--reset", "-u", &tree]).is_ok() {
                report.packets = packet_summaries(&wt.path, &paths);
            }
            report.conflicts = paths;
            Ok(false)
        }
    }
}

/// Most commits of the PR branch [`absorbed_parent_tip`] tests. A stacked
/// parent's tip sits right below the PR's own commits, so a longer walk
/// only costs time.
const ABSORB_WALK_LIMIT: usize = 200;

/// The tip of a stacked parent that `target` holds a squash of, if any.
///
/// Bead yonk-367i, from the design in `docs/bench/STACKED_PR_RESTACK.md`
/// (yonk-8d1p). A commit `P` of `head` is *absorbed* by `target` when
/// merging it into `target` over their recorded merge base changes nothing:
/// `git merge-tree --write-tree --merge-base=<base> <target> <P>` is clean
/// and gives exactly `target`'s tree, so every change `P` made is already
/// in `target` (what a squash merge of `P` leaves). The walk takes the
/// newest absorbed commit of `<base>..<head>` (`--topo-order`). Merging
/// over it, instead of over the recorded base, keeps the parent's lines out
/// of both sides' changes: a line the PR deleted from its parent is a
/// deletion, not a nested insertion that conflicts or, worse, merges back.
///
/// `None`, and so the recorded merge base, when `target` changed any of the
/// parent's lines after the squash (nothing is absorbed), when the two have
/// no single merge base, when either already holds the other, or when git
/// can't tell (an old git without `merge-tree --merge-base`). Uses the
/// repository's own merge configuration in `dir`. Read-only apart from the
/// merged blobs `merge-tree` writes to the object store.
pub(crate) fn absorbed_parent_tip(dir: &Path, target: &str, head: &str) -> Option<String> {
    let bases = git(dir, &["merge-base", "--all", target, head]).ok()?;
    let mut bases = bases.lines();
    let base = bases.next()?.trim().to_string();
    if base.is_empty() || bases.next().is_some() {
        return None;
    }
    let target_commit = git(
        dir,
        &["rev-parse", "--verify", &format!("{target}^{{commit}}")],
    )
    .ok()?;
    if base == target_commit {
        // `head` already holds `target`: nothing to merge over.
        return None;
    }
    let target_tree = git(
        dir,
        &["rev-parse", "--verify", &format!("{target}^{{tree}}")],
    )
    .ok()?;
    let limit = format!("--max-count={ABSORB_WALK_LIMIT}");
    let range = format!("{base}..{head}");
    let commits = git(dir, &["rev-list", "--topo-order", &limit, &range]).ok()?;
    let merge_base = format!("--merge-base={base}");
    commits.lines().map(str::trim).find_map(|c| {
        let tree = git(dir, &["merge-tree", "--write-tree", &merge_base, target, c]).ok()?;
        (tree.lines().next() == Some(target_tree.as_str())).then(|| c.to_string())
    })
}

/// What [`merge_over`] produced.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TipMerge {
    /// Clean: the merged tree.
    Clean(String),
    /// Conflicts: the tree with conflict markers and the conflicted paths.
    Conflict { tree: String, paths: Vec<String> },
}

/// `git merge-tree --write-tree --merge-base=<tip> <ours> <theirs>` in
/// `dir`, with `config` as `-c` settings (the driver, for sync-pr). Writes
/// no ref, index or file. `Err` when git could not merge at all.
pub(crate) fn merge_over(
    dir: &Path,
    config: &[String],
    tip: &str,
    ours: &str,
    theirs: &str,
) -> Result<TipMerge, String> {
    let merge_base = format!("--merge-base={tip}");
    let mut args: Vec<&str> = Vec::new();
    for c in config {
        args.extend(["-c", c.as_str()]);
    }
    args.extend([
        "merge-tree",
        "--write-tree",
        "--name-only",
        &merge_base,
        ours,
        theirs,
    ]);
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(&args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    if !config.is_empty() {
        // sync-pr checks a conflicted tree out and reports its packets.
        cmd.env(KEEP_PACKETS_ENV, "1");
    }
    let out = cmd.output().map_err(|e| format!("running git: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_merge_tree(out.status.code(), &stdout).ok_or_else(|| {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if err.is_empty() {
            format!("git merge-tree exited with {:?}", out.status.code())
        } else {
            err
        }
    })
}

/// Reads `git merge-tree --write-tree --name-only` output, strictly, since a
/// clean answer gets pushed. Exit 0 is clean and prints the whole tree id on
/// one line, nothing else. Exit 1 prints the tree, one conflicted path per
/// line (git C-quotes control characters), a blank line that is always there,
/// then messages; each path is listed once. `None` for anything else, such as
/// cut output or another format.
fn parse_merge_tree(code: Option<i32>, stdout: &str) -> Option<TipMerge> {
    let (tree, rest) = stdout.split_once('\n')?;
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    if !matches!(tree.len(), 40 | 64) || !tree.bytes().all(hex) {
        return None;
    }
    match code {
        Some(0) => rest.is_empty().then(|| TipMerge::Clean(tree.to_string())),
        Some(1) => {
            let mut seen = HashSet::new();
            let mut paths: Vec<String> = Vec::new();
            for line in rest.split_inclusive('\n') {
                let path = line.strip_suffix('\n')?;
                if path.is_empty() {
                    return Some(TipMerge::Conflict {
                        tree: tree.to_string(),
                        paths,
                    });
                }
                if path.bytes().any(|b| b.is_ascii_control()) {
                    return None;
                }
                if seen.insert(path) {
                    paths.push(path.to_string());
                }
            }
            None // cut before the blank line
        }
        _ => None,
    }
}

/// Runs `yonk check HEAD --json` in `dir`. A break sets `Outcome::Breaks`; a
/// check that could not run is an error, since only a passed check pushes.
fn check(dir: &Path, report: &mut Report) -> Result<(), Stop> {
    let exe =
        std::env::current_exe().map_err(|e| (format!("locating yonk: {e}"), "re-run".into()))?;
    let out = Command::new(exe)
        .args(["check", "HEAD", "--json"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| (format!("running yonk check: {e}"), "re-run".into()))?;
    let doc: Option<Value> = serde_json::from_slice(&out.stdout).ok();
    match (out.status.code(), doc) {
        (Some(code @ (0 | 2)), Some(doc)) if doc.get("clear").is_some() => {
            if doc["clear"].as_bool().unwrap_or(code == 0) {
                return Ok(());
            }
            report.findings = doc["findings"]
                .as_array()
                .map(|fs| {
                    fs.iter()
                        .map(|f| {
                            json!({
                                "path": f["path"],
                                "kind": f["kind"],
                                "symbol": f["symbol"],
                                "message": f["message"],
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            report.outcome = Outcome::Breaks;
            report.message = format!(
                "merged cleanly but `yonk check` found {} break(s); nothing pushed",
                report.findings.len()
            );
            report.next_step = Some(format!(
                "on {}: `yonk sync --onto {}` and fix the code listed",
                report.branch, report.base
            ));
            Ok(())
        }
        _ => Err((
            format!(
                "yonk check did not run: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "nothing was pushed; run `yonk check HEAD` after merging by hand".into(),
        )),
    }
}

/// The conflict packet summaries of `conflicted` paths, from
/// `yonk conflicts --json` run in the merge's worktree `dir`: per file its
/// `path`, both sides' `intent` and the conflicted `entities`. Best effort:
/// any failure, or a file without a packet, just leaves it out, so the
/// caller still lists the path.
fn packet_summaries(dir: &Path, conflicted: &[String]) -> Vec<Value> {
    let Ok(exe) = std::env::current_exe() else {
        return Vec::new();
    };
    let Ok(out) = Command::new(exe)
        .args(["conflicts", "--json"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    summaries(&doc, conflicted)
}

/// The summaries in a `yonk/conflicts` document, in `conflicted` order.
fn summaries(doc: &Value, conflicted: &[String]) -> Vec<Value> {
    let packets = doc["packets"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let text = |v: &Value| v.as_str().map_or(Value::Null, |s| json!(s));
    conflicted
        .iter()
        .filter_map(|path| {
            let p = packets.iter().find(|p| p["path"] == path.as_str())?;
            let entities: Vec<Value> = p["entities"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter(|e| e["name"].is_string())
                .map(|e| {
                    json!({
                        "kind": text(&e["kind"]),
                        "name": text(&e["name"]),
                        "ours": text(&e["ours"]),
                        "theirs": text(&e["theirs"]),
                    })
                })
                .collect();
            Some(json!({
                "path": path,
                "intent": {
                    "ours": text(&p["intent"]["ours"]),
                    "theirs": text(&p["intent"]["theirs"]),
                },
                "entities": entities,
            }))
        })
        .collect()
}

/// A detached worktree in a temp dir, removed (with any merge in it) on drop.
struct TempWorktree {
    top: PathBuf,
    root: PathBuf,
    path: PathBuf,
    /// `-c` settings that turn the Yonk driver on.
    config: Vec<String>,
}

impl TempWorktree {
    fn create(top: &Path, start: &str) -> Result<Self, Stop> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("yonk-sync-pr-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root)
            .map_err(|e| (format!("creating {}: {e}", root.display()), "re-run".into()))?;
        let mut wt = TempWorktree {
            top: top.to_path_buf(),
            path: root.join("wt"),
            root,
            config: Vec::new(),
        };
        let path = wt.path.to_string_lossy().into_owned();
        git(top, &["worktree", "add", "-q", "--detach", &path, start]).map_err(|e| {
            (
                format!("git worktree add failed: {e}"),
                "check free disk space and re-run".into(),
            )
        })?;
        wt.config = driver_config(top, &wt.root)?;
        Ok(wt)
    }
}

impl Drop for TempWorktree {
    fn drop(&mut self) {
        let _ = git(&self.path, &["merge", "--abort"]);
        let path = self.path.to_string_lossy().into_owned();
        let _ = git(
            &self.top,
            &["worktree", "remove", "--force", "--force", &path],
        );
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = git(&self.top, &["worktree", "prune"]);
    }
}

/// `-c` settings that make git use this binary as the merge driver. The
/// user's global attributes come first, then ours, all below the repo's own.
fn driver_config(top: &Path, dir: &Path) -> Result<Vec<String>, Stop> {
    let exe =
        std::env::current_exe().map_err(|e| (format!("locating yonk: {e}"), "re-run".into()))?;
    let exe = exe.to_string_lossy().replace('\\', "/");
    let driver = format!("{} merge --marker-size %L %O %A %B %P", shell_quote(&exe));
    let mut attrs = String::new();
    let user_file = git(top, &["config", "--path", "--get", "core.attributesFile"])
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    if let Some(text) = user_file.and_then(|f| std::fs::read_to_string(f).ok()) {
        attrs.push_str(&text);
        if !attrs.ends_with('\n') {
            attrs.push('\n');
        }
    }
    for line in ATTR_LINES {
        attrs.push_str(line);
        attrs.push('\n');
    }
    let attr_path = dir.join("attributes");
    std::fs::write(&attr_path, attrs).map_err(|e| {
        (
            format!("writing {}: {e}", attr_path.display()),
            "re-run".into(),
        )
    })?;
    Ok(vec![
        "merge.yonk.name=Yonk semantic merge".to_string(),
        format!("merge.yonk.driver={driver}"),
        format!(
            "core.attributesFile={}",
            attr_path.to_string_lossy().replace('\\', "/")
        ),
        // A merge commit, never a rebase, and never an interactive signer.
        "pull.rebase=false".to_string(),
        "commit.gpgSign=false".to_string(),
    ])
}

/// `<remote>/HEAD`'s branch, else `main`.
fn default_base(top: &Path, remote: &str) -> String {
    git(
        top,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            &format!("refs/remotes/{remote}/HEAD"),
        ],
    )
    .ok()
    .and_then(|s| s.strip_prefix(&format!("{remote}/")).map(str::to_string))
    .unwrap_or_else(|| "main".to_string())
}

/// A branch or remote name that git reads as neither an option nor a revision
/// expression: the rules of `git check-ref-format --branch`.
fn is_name(s: &str) -> bool {
    let bad = |b: u8| b <= b' ' || b == 0x7f || b"~^:?*[\\".contains(&b);
    s != "HEAD"
        && !s.starts_with('-')
        && !s.ends_with('.')
        && !s.contains("..")
        && !s.contains("@{")
        && !s.bytes().any(bad)
        && s.split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

/// Single-quotes `s` for the POSIX shell git runs the driver with.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Runs `git <args>` in `dir`, never prompting: `Ok(stdout)` or `Err(stderr)`.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .env("GIT_EDITOR", ":")
        .output()
        .map_err(|e| format!("running git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if err.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            err
        };
        Err(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_map_to_exit_codes() {
        for (o, code) in [
            (Outcome::UpToDate, 0),
            (Outcome::Merged, 0),
            (Outcome::Conflict, 1),
            (Outcome::Breaks, 1),
            (Outcome::Error, 2),
        ] {
            assert_eq!(o.exit(), code, "{}", o.name());
        }
    }

    #[test]
    fn rejects_option_like_names() {
        for good in ["agent/yonk-1", "@", "a/-x", "a./b", "é", "refs/heads/x"] {
            assert!(is_name(good), "{good:?}");
        }
        for bad in [
            "", "HEAD", "-", "--force", "a.", "a..b", "@{-1}", "a b", "a\tb", "a\nb", "a\0b",
            "a\x7fb", "a~1", "a^", "a:b", "a?", "a*", "a[b", "a\\b", "/a", "a/", "a//b", ".a",
            "a/.b", "a.lock", "a.lock/b",
        ] {
            assert!(!is_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn summaries_follow_the_conflicted_paths() {
        let doc = json!({ "packets": [
            { "path": "b.py", "intent": { "ours": "x", "theirs": null },
              "entities": [{ "kind": "function", "name": "f", "ours": "modified", "theirs": "deleted" },
                           { "kind": "function" }] },
            { "path": "a.go", "intent": { "ours": null, "theirs": null }, "entities": [] },
            { "path": "gone.py", "intent": {}, "entities": [] },
        ]});
        let conflicted = ["a.go".to_string(), "b.py".to_string(), "c.ts".to_string()];
        let got = summaries(&doc, &conflicted);
        assert_eq!(
            got,
            vec![
                json!({ "path": "a.go", "intent": { "ours": null, "theirs": null }, "entities": [] }),
                json!({ "path": "b.py", "intent": { "ours": "x", "theirs": null },
                        "entities": [{ "kind": "function", "name": "f", "ours": "modified", "theirs": "deleted" }] }),
            ]
        );
        // Not a conflicts document (yonk conflicts failed): no summaries.
        assert!(summaries(&Value::Null, &conflicted).is_empty());
        assert!(summaries(&json!({ "packets": 3 }), &conflicted).is_empty());
    }

    #[test]
    fn reads_merge_tree_output() {
        let tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        let clean = format!("{tree}\n");
        let conflict =
            format!("{tree}\na.py\na.py\nb/c.go\n\nAuto-merging a.py\nCONFLICT (content): x\n");
        let apart = format!("{tree}\na\nb\na\n\n");
        let no_paths = format!("{tree}\n\nmsg\n");
        let clean_and_more = format!("{tree}\na.py\n");
        let no_blank_line = format!("{tree}\na.py\nb/c.go\n");
        let stages = format!("{tree}\n100644 {tree} 1\ta.py\n\n");
        let conflicted = |paths: &[&str]| {
            Some(TipMerge::Conflict {
                tree: tree.into(),
                paths: paths.iter().map(|p| p.to_string()).collect(),
            })
        };
        let cases: &[(Option<i32>, &str, Option<TipMerge>)] = &[
            (Some(0), &clean, Some(TipMerge::Clean(tree.into()))),
            (Some(1), &conflict, conflicted(&["a.py", "b/c.go"])),
            (Some(1), &apart, conflicted(&["a", "b"])),
            // git can conflict without a conflicted file.
            (Some(1), &no_paths, conflicted(&[])),
            // Cut output, or not the format asked for.
            (Some(0), "4b825dc\n", None),
            (Some(0), tree, None),
            (Some(0), &clean_and_more, None),
            (Some(1), &clean, None),
            (Some(1), &no_blank_line, None),
            (Some(1), &stages, None),
            // An old git without --merge-base, a crash, or no output.
            (Some(129), "usage: git merge-tree\n", None),
            (Some(128), &clean, None),
            (None, &clean, None),
            (Some(0), "", None),
            (Some(0), "fatal: bad revision\n", None),
        ];
        for (code, out, want) in cases {
            assert_eq!(&parse_merge_tree(*code, out), want, "{code:?} {out:?}");
        }
    }

    #[test]
    fn quotes_for_the_shell() {
        assert_eq!(shell_quote("/a b/yonk"), "'/a b/yonk'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }
}

/// Property tests: `git merge-tree` output is rendered from a model, then read
/// whole, cut and damaged; names are checked against the real git.
#[cfg(test)]
mod properties {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// How often each interesting case came up, so no test passes vacuously.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, usize>>);

    impl Counts {
        fn hit_if(&self, cond: bool, name: &str) {
            if cond {
                *self.0.borrow_mut().entry(name.to_string()).or_default() += 1;
            }
        }

        fn at_least(&self, floor: usize, names: &[&str]) {
            let counts = self.0.borrow();
            for name in names {
                let n = counts.get(*name).copied().unwrap_or(0);
                assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
            }
        }
    }

    // --- merge-tree output ---

    /// What git printed: the tree, and for a conflict its path lines and
    /// messages.
    #[derive(Debug, Clone)]
    struct Output {
        tree: String,
        conflict: Option<(Vec<String>, Vec<String>)>,
    }

    impl Output {
        /// The text up to and including the blank line (or the clean tree).
        fn head(&self) -> String {
            let mut s = format!("{}\n", self.tree);
            if let Some((rows, _)) = &self.conflict {
                rows.iter().for_each(|r| s.push_str(&format!("{r}\n")));
                s.push('\n');
            }
            s
        }

        fn render(&self) -> String {
            let mut s = self.head();
            for m in self.conflict.iter().flat_map(|c| &c.1) {
                s.push_str(&format!("{m}\n"));
            }
            s
        }

        /// The right answer for a conflict: each path once, first come first.
        fn conflict(&self) -> Option<TipMerge> {
            let (rows, _) = self.conflict.as_ref()?;
            let mut paths: Vec<String> = Vec::new();
            for r in rows {
                if !paths.contains(r) {
                    paths.push(r.clone());
                }
            }
            Some(TipMerge::Conflict {
                tree: self.tree.clone(),
                paths,
            })
        }
    }

    fn tree() -> impl Strategy<Value = String> {
        prop_oneof![3 => "[0-9a-f]{40}", 1 => "[0-9a-f]{64}"]
    }

    /// Paths as git prints them: C-quoted when they hold a control character,
    /// a quote or a backslash.
    fn path() -> impl Strategy<Value = String> {
        let odd = select(vec![
            "a.py",
            "b/c d.go",
            " lead",
            "trail ",
            "-rf",
            "é.ts",
            r#""\303\251.ts""#,
            r#""q\tz""#,
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
            "CONFLICT (content): x",
        ]);
        let quoted = select(vec![r#""\303\251.ts""#, r#""q\tz""#]);
        prop_oneof![3 => odd.prop_map(String::from), 1 => quoted.prop_map(String::from), 1 => "[a-z]{1,5}(/[a-z.]{1,5}){0,2}"]
    }

    fn output() -> impl Strategy<Value = Output> {
        let rows = || {
            prop::collection::vec((path(), 1usize..=3), 0..=5).prop_map(|ps| {
                ps.into_iter()
                    .flat_map(|(p, n)| vec![p; n])
                    .collect::<Vec<_>>()
            })
        };
        let rows = prop_oneof![1 => Just(vec![]), 3 => rows(), 6 => rows().prop_shuffle()];
        let message = select(vec![
            "Auto-merging a.py",
            "CONFLICT (content): Merge conflict in a.py",
            "CONFLICT (modify/delete): b/c d.go deleted in x",
            "warning: Cannot merge binary files: é.ts",
        ]);
        let messages = prop::collection::vec(message.prop_map(String::from), 0..=4);
        let conflict = prop_oneof![
            1 => Just(None),
            2 => (rows, messages).prop_map(Some),
        ];
        (tree(), conflict).prop_map(|(tree, conflict)| Output { tree, conflict })
    }

    fn code() -> impl Strategy<Value = Option<i32>> {
        prop_oneof![
            4 => Just(Some(0)),
            4 => Just(Some(1)),
            1 => select(vec![Some(2), Some(128), Some(129)]),
            1 => any::<i32>().prop_map(Some),
            1 => Just(None),
        ]
    }

    #[test]
    fn whole_output_is_read_right() {
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&(output(), code()), |(out, code)| {
                let want = match (code, &out.conflict) {
                    (Some(0), None) => Some(TipMerge::Clean(out.tree.clone())),
                    (Some(1), Some(_)) => out.conflict(),
                    // A conflict never comes with exit 0, nor clean with 1.
                    _ => None,
                };
                counts.hit_if(code.is_none(), "no exit code");
                counts.hit_if(!matches!(code, None | Some(0 | 1)), "other exit code");
                match &want {
                    Some(TipMerge::Clean(_)) => counts.hit_if(true, "clean"),
                    Some(TipMerge::Conflict { paths, .. }) => {
                        let rows = &out.conflict.as_ref().unwrap().0;
                        counts.hit_if(true, "conflict");
                        counts.hit_if(paths.is_empty(), "no paths");
                        counts.hit_if(paths.len() < rows.len(), "repeated path");
                        let mut runs = rows.clone();
                        runs.dedup();
                        counts.hit_if(paths.len() < runs.len(), "path repeated apart");
                        counts.hit_if(paths.iter().any(|p| p.starts_with('"')), "quoted path");
                    }
                    None => counts.hit_if(matches!(code, Some(0 | 1)), "code mismatch"),
                }
                prop_assert_eq!(parse_merge_tree(code, &out.render()), want);
                Ok(())
            })
            .unwrap();
        counts.at_least(10, &["clean", "conflict", "repeated path", "quoted path"]);
        counts.at_least(10, &["code mismatch"]);
        counts.at_least(5, &["path repeated apart"]);
        counts.at_least(5, &["no paths", "no exit code", "other exit code"]);
    }

    #[test]
    fn cut_output_is_never_clean() {
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&output(), |out| {
                let (text, head) = (out.render(), out.head().len());
                let whole_tree = format!("{}\n", out.tree);
                for (at, _) in text.char_indices() {
                    let cut = &text[..at];
                    // A conflict cut right after the tree reads like a clean
                    // merge; only the exit code tells them apart.
                    let clean = cut == whole_tree;
                    let want = clean.then(|| TipMerge::Clean(out.tree.clone()));
                    prop_assert_eq!(parse_merge_tree(Some(0), cut), want, "{:?}", cut);
                    // Every path or an error, never part of the list.
                    let want = (at >= head).then(|| out.conflict()).flatten();
                    counts.hit_if(want.is_some(), "after the blank line");
                    counts.hit_if(at > whole_tree.len() && at < head, "in the paths");
                    counts.hit_if(at < whole_tree.len(), "in the tree");
                    prop_assert_eq!(parse_merge_tree(Some(1), cut), want, "{:?}", cut);
                }
                Ok(())
            })
            .unwrap();
        counts.at_least(
            1000,
            &["after the blank line", "in the paths", "in the tree"],
        );
    }

    #[derive(Debug, Clone, Copy)]
    enum Garbage {
        TreeLength,
        TreeLetter,
        LeadingSpace,
        Crlf,
        WarningFirst,
        NulSeparated,
        StageLines,
        RawControl,
        JunkAfterClean,
    }

    impl Garbage {
        const ALL: [Garbage; 9] = [
            Garbage::TreeLength,
            Garbage::TreeLetter,
            Garbage::LeadingSpace,
            Garbage::Crlf,
            Garbage::WarningFirst,
            Garbage::NulSeparated,
            Garbage::StageLines,
            Garbage::RawControl,
            Garbage::JunkAfterClean,
        ];

        /// `out` damaged this way; `i` and `j` choose where and with what.
        fn apply(self, mut out: Output, i: Index, j: Index) -> String {
            match self {
                Garbage::TreeLength => {
                    let lengths: Vec<usize> = (0..80).filter(|n| ![40, 64].contains(n)).collect();
                    out.tree = out.tree.chars().cycle().take(*i.get(&lengths)).collect();
                }
                Garbage::TreeLetter => {
                    let at = i.index(out.tree.len());
                    let letter = *j.get(&["g", "A", "F", " ", "-", "\0", "é"]);
                    out.tree.replace_range(at..=at, letter);
                }
                Garbage::LeadingSpace => out.tree.insert(0, ' '),
                Garbage::Crlf => return out.render().replace('\n', "\r\n"),
                Garbage::WarningFirst => return format!("warning: x\n{}", out.render()),
                Garbage::NulSeparated => return out.render().replace('\n', "\0"),
                Garbage::StageLines => {
                    let stage = 1 + i.index(3);
                    let line = |p: &String| format!("100644 {} {stage}\t{p}", out.tree);
                    let (rows, messages) = out.conflict.unwrap_or_default();
                    let mut rows: Vec<String> = rows.iter().map(line).collect();
                    rows.push(line(&"z.py".to_string()));
                    out.conflict = Some((rows, messages));
                }
                Garbage::RawControl => {
                    let (rows, _) = out.conflict.get_or_insert_with(Default::default);
                    let control = j.get(&["\0", "\t", "\r", "\x1b", "\x7f"]);
                    rows.insert(i.index(rows.len() + 1), format!("a{control}b"));
                }
                Garbage::JunkAfterClean => {
                    out.conflict = None;
                    return out.render() + i.get(&["\n", " ", "x", "a.py\n", "\0", "\r\n"]);
                }
            }
            out.render()
        }
    }

    #[test]
    fn garbage_is_an_error() {
        let counts = Counts::default();
        let input = (
            output(),
            select(Garbage::ALL.to_vec()),
            any::<Index>(),
            any::<Index>(),
        );
        TestRunner::new(config())
            .run(&input, |(out, kind, i, j)| {
                counts.hit_if(true, &format!("{kind:?}"));
                let text = kind.apply(out, i, j);
                for code in [Some(0), Some(1)] {
                    // After exit 1 such junk can be the path list.
                    if code == Some(1) && matches!(kind, Garbage::JunkAfterClean) {
                        continue;
                    }
                    prop_assert_eq!(parse_merge_tree(code, &text), None, "{:?}", text);
                }
                Ok(())
            })
            .unwrap();
        for kind in Garbage::ALL {
            counts.at_least(10, &[&format!("{kind:?}")]);
        }
    }

    /// Text joined from fragments, often starting like real output.
    fn fragments() -> impl Strategy<Value = String> {
        let piece = prop_oneof![
            1 => tree(),
            1 => "[0-9a-f]{1,70}",
            4 => Just("\n".to_string()),
            3 => select(vec!["\0", "\t", "\r", " ", "a.py", "fatal: x", "é"])
                .prop_map(String::from),
        ];
        let start = prop_oneof![
            1 => Just(String::new()),
            2 => tree().prop_map(|t| t + "\n"),
        ];
        let joined = (start, prop::collection::vec(piece, 0..6));
        prop_oneof![
            1 => tree().prop_map(|t| t + "\n"),
            5 => joined.prop_map(|(s, ps)| s + &ps.concat()),
        ]
    }

    #[test]
    fn random_text_is_accepted_only_in_the_exact_format() {
        let counts = Counts::default();
        let whole = |t: &str| t.len() == 40 || t.len() == 64;
        TestRunner::new(config())
            .run(&(fragments(), code()), |(text, code)| {
                match parse_merge_tree(code, &text) {
                    Some(TipMerge::Clean(t)) => {
                        counts.hit_if(true, "clean");
                        prop_assert_eq!(code, Some(0));
                        prop_assert!(whole(&t), "{:?}", t);
                        prop_assert_eq!(text, t + "\n");
                    }
                    Some(TipMerge::Conflict { tree: t, paths }) => {
                        counts.hit_if(true, "conflict");
                        prop_assert_eq!(code, Some(1));
                        prop_assert!(whole(&t), "{:?}", t);
                        let end = text.find("\n\n").expect("a blank line");
                        let listed: Vec<&str> = text[..end].split('\n').skip(1).collect();
                        prop_assert!(paths.iter().all(|p| listed.contains(&p.as_str())));
                        prop_assert!(listed.iter().all(|l| paths.iter().any(|p| p == l)));
                        let unique: HashSet<&String> = paths.iter().collect();
                        prop_assert_eq!(unique.len(), paths.len());
                    }
                    None => counts.hit_if(true, "refused"),
                }
                Ok(())
            })
            .unwrap();
        counts.at_least(5, &["clean", "conflict", "refused"]);
    }

    // --- Names ---

    const PIECES: &[&str] = &[
        "-", "--force", "..", ".", "/", " ", "\t", "\n", "\0", "\x7f", "~", "^", ":", "?", "*",
        "[", "\\", "@", "@{-1}", "HEAD", ".lock", "é",
    ];

    fn name() -> impl Strategy<Value = String> {
        let good = || "[a-z]{1,6}(/[a-z0-9]{1,6}){0,2}";
        let damaged = (good(), select(PIECES), any::<Index>()).prop_map(|(mut s, piece, at)| {
            s.insert_str(at.index(s.len() + 1), piece); // ASCII: any index will do
            s
        });
        let joined = prop::collection::vec(select(PIECES), 0..=5).prop_map(|ps| ps.concat());
        let option = good().prop_map(|s| format!("-{s}"));
        prop_oneof![2 => good(), 8 => damaged, 4 => joined, 1 => option]
    }

    /// The branch name git reads `name` as, `None` when it refuses it.
    fn git_branch(name: &str) -> Option<String> {
        if name.contains('\0') {
            return None; // can't even be passed to git
        }
        let out = Command::new("git")
            .current_dir(std::env::temp_dir())
            .args(["check-ref-format", "--branch", name])
            .stdin(Stdio::null())
            .output()
            .expect("git runs");
        let text = String::from_utf8(out.stdout).expect("UTF-8");
        out.status
            .success()
            .then(|| text.strip_suffix('\n').expect("a line").to_string())
    }

    #[test]
    fn names_agree_with_git() {
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&name(), |name| {
                let git = git_branch(&name);
                counts.hit_if(name.starts_with('-'), "leading dash");
                counts.hit_if(name.contains(".."), "dots");
                counts.hit_if(name.contains(' '), "space");
                counts.hit_if(name.contains(|c: char| c.is_ascii_control()), "control");
                if git.is_none() || name.starts_with('-') {
                    counts.hit_if(true, "refused");
                    prop_assert!(!is_name(&name), "git refuses {:?}", name);
                } else if git.as_deref() == Some(name.as_str()) {
                    counts.hit_if(true, "accepted");
                    prop_assert!(is_name(&name), "git accepts {:?}", name);
                }
                Ok(())
            })
            .unwrap();
        counts.at_least(20, &["accepted", "refused"]);
        counts.at_least(5, &["leading dash", "dots", "space", "control"]);
    }
}
