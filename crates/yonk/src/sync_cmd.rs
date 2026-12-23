//! `yonk sync`: catch up with the upstream in one call. Bead yonk-5ns.7.
//!
//! An agent that wants the latest main runs `git status`, `git fetch`,
//! `git merge` (or `git rebase`), then `yonk check`, and reads English hints
//! from each. `yonk sync` runs the same git commands itself, stops at the
//! first one that fails, and prints one short report: clean, conflict (with
//! the files), or semantic breaks (with the symbols), plus the next step.
//!
//! Steps, in order (`--dry-run` prints exactly these and changes nothing):
//!
//! 1. `git stash push -m ...` (only with `--save` on a dirty tree).
//! 2. `git fetch <remote> <onto>`.
//! 3. `git merge --no-edit <remote>/<onto>` (or `git rebase <remote>/<onto>`
//!    with `--rebase`). Git runs the yonk merge driver and the merge check
//!    hooks when `yonk setup` installed them; the report says whether it is.
//! 4. `yonk check HEAD` on the merge commit (or `yonk check --base --head`
//!    after a rebase): cross-file semantic breaks the per-file driver can't
//!    see. Skipped after a fast-forward or when already up to date.
//! 5. `git stash pop` (only with `--save`; with `--index` when a file has
//!    both staged and unstaged changes, so the staged version survives).
//!
//! Exit 0 from git is not taken as proof: a save must have made a stash, the
//! fetch must have reached `<remote>/<onto>`, and the merge must have reached
//! `HEAD`. Otherwise the step is reported as failed.
//!
//! It refuses, before running anything, on a detached HEAD, a merge or
//! rebase already in progress, a missing remote, or uncommitted changes to
//! tracked files (unless `--save`). It never runs a destructive git command
//! (no reset, no force, no abort); on a stop it says what to run.
//!
//! The engine here (preflight, plan, runner, report) is shared with
//! `yonk land` (`land.rs`), which adds a check, a push and a PR.
//!
//! Exit codes: 0 clean (or, with `--dry-run`, the plan would run);
//! 1 the merge or rebase stopped on conflicts, `yonk check` found a break,
//! or `land`'s check failed; 2 refused before changing anything, or a step
//! failed (fetch, push, stash, ...).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::Result;
use clap::Args;
use serde_json::{json, Value};

/// Exit code: the result needs the agent (conflict, break, failed check).
pub(crate) const EXIT_ATTENTION: u8 = 1;
/// Exit code: refused before changing anything, or a step failed.
pub(crate) const EXIT_STOPPED: u8 = 2;

/// The flags `yonk sync` and `yonk land` share.
#[derive(Args, Debug, Clone)]
pub struct SyncOpts {
    /// Remote to fetch from (and, for `land`, push to).
    #[arg(long, default_value = "origin", value_name = "NAME")]
    pub remote: String,
    /// Branch to catch up with. Default: the remote's default branch
    /// (`<remote>/HEAD`), else `main`.
    #[arg(long, value_name = "BRANCH")]
    pub onto: Option<String>,
    /// Rebase onto the upstream instead of merging it.
    #[arg(long)]
    pub rebase: bool,
    /// On a dirty tree: stash the changes first and restore them at the end
    /// (without it, a dirty tree is refused).
    #[arg(long)]
    pub save: bool,
    /// Print the exact steps (git commands) and change nothing: set by the
    /// global `--dry-run` (see `capabilities::apply_dry_run`).
    #[arg(skip)]
    pub dry_run: bool,
    /// Print the report as one JSON document.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct SyncArgs {
    #[command(flatten)]
    pub opts: SyncOpts,
}

pub fn run(args: SyncArgs) -> Result<ExitCode> {
    let opts = &args.opts;
    Ok(sync(preflight(opts), opts).finish(opts.json))
}

/// Plan and run (or, with `--dry-run`, list) the steps after preflight.
fn sync(preflight: Result<Ctx, Refusal>, opts: &SyncOpts) -> Report {
    let mut report = Report::new("sync", opts);
    match preflight {
        Err(refusal) => report.refuse(refusal),
        Ok(ctx) => {
            report.set_ctx(&ctx);
            let steps = sync_steps(&ctx, opts, true);
            execute(&ctx, &steps, opts.dry_run, &mut report);
        }
    }
    report
}

// ---------------------------------------------------------------------------
// Preflight.

/// Why a command refused to start: a stable code, a message, the next step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub next_step: String,
}

pub(crate) fn refusal(code: &'static str, message: String, next_step: String) -> Refusal {
    Refusal {
        code,
        message,
        next_step,
    }
}

/// What preflight learned about the repository.
#[derive(Debug, Clone)]
pub(crate) struct Ctx {
    pub top: PathBuf,
    pub branch: String,
    /// `HEAD` before anything ran.
    pub head: String,
    pub remote: String,
    pub onto: String,
    /// `<remote>/<onto>`.
    pub upstream: String,
    /// Whether the yonk merge driver is configured (`merge.yonk.driver`).
    pub driver: bool,
    /// Whether tracked files have uncommitted changes (only with `--save`).
    pub dirty: bool,
    /// Whether some file has both staged and unstaged changes: a plain
    /// `git stash pop` would drop its staged version.
    pub partly_staged: bool,
}

/// Run `git <args>` in `dir`; `Ok(stdout)` on success, else `Err(stderr)`.
pub(crate) fn git_out(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_cmd(dir)
        .args(args)
        .output()
        .map_err(|e| format!("running git: {e} (is it installed?)"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// A `git` command for `dir` that never prompts and never opens an editor.
fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .env("GIT_EDITOR", ":");
    // Unit tests run on temporary repos: keep the machine's git config and a
    // surrounding hook's repository out of them.
    #[cfg(test)]
    c.env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    c
}

/// Checks everything that would make the steps fail or do harm, before any
/// of them runs. Read-only.
pub(crate) fn preflight(opts: &SyncOpts) -> Result<Ctx, Refusal> {
    let cwd = std::env::current_dir().map_err(|e| {
        refusal(
            "io",
            format!("reading the current directory: {e}"),
            "run yonk from inside the repository".into(),
        )
    })?;
    preflight_in(&cwd, opts)
}

/// [`preflight`] for the repository that holds `cwd`.
fn preflight_in(cwd: &Path, opts: &SyncOpts) -> Result<Ctx, Refusal> {
    let top = git_out(cwd, &["rev-parse", "--show-toplevel"]).map_err(|e| {
        refusal(
            "not-a-repo",
            format!("not inside a git repository ({e})"),
            "cd into the repository (or the worktree) you want to sync".into(),
        )
    })?;
    let top = PathBuf::from(top);
    for (flag, value) in [
        ("--remote", Some(opts.remote.as_str())),
        ("--onto", opts.onto.as_deref()),
    ] {
        if value.is_some_and(|v| v.is_empty() || v.starts_with('-')) {
            return Err(refusal(
                "invalid-argument",
                format!("{flag} {:?} is not a name", value.unwrap_or("")),
                format!("pass a remote or branch name to {flag}"),
            ));
        }
    }
    let git_dir = PathBuf::from(git_out(&top, &["rev-parse", "--absolute-git-dir"]).map_err(
        |e| {
            refusal(
                "not-a-repo",
                format!("no git directory ({e})"),
                "cd into a git repository".into(),
            )
        },
    )?);
    for (marker, what, next) in [
        (
            "MERGE_HEAD",
            "a merge",
            "finish it (`git commit`) or cancel it (`git merge --abort`)",
        ),
        (
            "rebase-merge",
            "a rebase",
            "finish it (`git rebase --continue`) or cancel it (`git rebase --abort`)",
        ),
        (
            "rebase-apply",
            "a rebase",
            "finish it (`git rebase --continue`) or cancel it (`git rebase --abort`)",
        ),
        (
            "CHERRY_PICK_HEAD",
            "a cherry-pick",
            "finish it (`git cherry-pick --continue`) or cancel it (`git cherry-pick --abort`)",
        ),
        (
            "REVERT_HEAD",
            "a revert",
            "finish it (`git revert --continue`) or cancel it (`git revert --abort`)",
        ),
    ] {
        if git_dir.join(marker).exists() {
            return Err(refusal(
                "operation-in-progress",
                format!("{what} is in progress"),
                format!("{next}, then rerun"),
            ));
        }
    }
    let branch = git_out(&top, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(|_| {
        refusal(
            "detached-head",
            "HEAD is detached (not on a branch)".into(),
            "switch to a branch first: `git switch -c <branch>` keeps this commit".into(),
        )
    })?;
    let head =
        git_out(&top, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).map_err(|_| {
            refusal(
                "no-commits",
                format!("branch {branch} has no commits yet"),
                "commit something first".into(),
            )
        })?;
    let remote = opts.remote.clone();
    if git_out(&top, &["remote", "get-url", "--", &remote]).is_err() {
        return Err(refusal(
            "no-remote",
            format!("no remote named {remote}"),
            format!(
                "add it (`git remote add {remote} <url>`) or pass --remote <name> (`git remote -v` lists them)"
            ),
        ));
    }
    let onto = match &opts.onto {
        Some(o) => o.clone(),
        None => default_onto(&top, &remote),
    };
    if git_out(&top, &["check-ref-format", "--branch", &onto]).is_err() {
        return Err(refusal(
            "invalid-argument",
            format!("--onto {onto:?} is not a valid branch name"),
            "pass the branch to catch up with, e.g. --onto main".into(),
        ));
    }
    let status =
        git_out(&top, &["status", "--porcelain", "--untracked-files=no"]).map_err(|e| {
            refusal(
                "failed",
                format!("git status failed: {e}"),
                "run `git status` to see what is wrong".into(),
            )
        })?;
    let dirty = !status.trim().is_empty();
    let partly_staged = status
        .lines()
        .any(|l| matches!(l.as_bytes(), [x, y, ..] if *x != b' ' && *y != b' '));
    if dirty && !opts.save {
        let n = status.lines().count();
        return Err(refusal(
            "dirty-tree",
            format!(
                "{n} tracked file{} with uncommitted changes",
                if n == 1 { " has" } else { "s have" }
            ),
            "commit them, or rerun with --save to stash them and restore them afterwards".into(),
        ));
    }
    let driver =
        git_out(&top, &["config", "--get", "merge.yonk.driver"]).is_ok_and(|d| !d.is_empty());
    let upstream = format!("{remote}/{onto}");
    Ok(Ctx {
        top,
        branch,
        head,
        remote,
        onto,
        upstream,
        driver,
        dirty,
        partly_staged,
    })
}

/// The remote's default branch (`<remote>/HEAD`), else `main` or `master`
/// if the remote has one, else `main`.
fn default_onto(top: &Path, remote: &str) -> String {
    let head_ref = format!("refs/remotes/{remote}/HEAD");
    if let Ok(target) = git_out(top, &["symbolic-ref", "--quiet", &head_ref]) {
        let prefix = format!("refs/remotes/{remote}/");
        if let Some(b) = target.strip_prefix(&prefix) {
            if !b.is_empty() {
                return b.to_string();
            }
        }
    }
    for b in ["main", "master"] {
        let r = format!("refs/remotes/{remote}/{b}");
        if git_out(top, &["rev-parse", "--verify", "--quiet", &r]).is_ok() {
            return b.to_string();
        }
    }
    "main".to_string()
}

// ---------------------------------------------------------------------------
// The plan.

/// What one step runs.
#[derive(Debug, Clone)]
pub(crate) enum Action {
    /// `git <args>`.
    Git(Vec<String>),
    /// `yonk check` on what the merge or rebase produced.
    Check,
    /// A shell command (`[land] check` in yonk.toml), run with `sh -c`.
    Shell(String),
    /// Open or update the PR with `gh`.
    Pr {
        base: String,
        branch: String,
        title: String,
        body: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub name: &'static str,
    pub action: Action,
}

fn git_step(name: &'static str, args: &[&str]) -> Step {
    Step {
        name,
        action: Action::Git(args.iter().map(|s| s.to_string()).collect()),
    }
}

const STASH_MESSAGE: &str = "yonk sync: saved changes";

/// The steps of `yonk sync`. With `restore` false the `git stash pop` is
/// left out (land adds it at its very end).
pub(crate) fn sync_steps(ctx: &Ctx, opts: &SyncOpts, restore: bool) -> Vec<Step> {
    let mut steps = Vec::with_capacity(5);
    if ctx.dirty {
        steps.push(git_step("save", &["stash", "push", "-m", STASH_MESSAGE]));
    }
    steps.push(git_step("fetch", &["fetch", &ctx.remote, &ctx.onto]));
    if opts.rebase {
        steps.push(git_step("rebase", &["rebase", &ctx.upstream]));
    } else {
        steps.push(git_step("merge", &["merge", "--no-edit", &ctx.upstream]));
    }
    steps.push(Step {
        name: "check",
        action: Action::Check,
    });
    if ctx.dirty && restore {
        steps.push(if ctx.partly_staged {
            git_step("restore", &["stash", "pop", "--index"])
        } else {
            restore_step()
        });
    }
    steps
}

pub(crate) fn restore_step() -> Step {
    git_step("restore", &["stash", "pop"])
}

/// `s` quoted for a POSIX shell when it needs it. `~` does: a leading one
/// expands to a home directory.
pub(crate) fn shell_quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./:@%+=,^".contains(&b));
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn join_argv(prefix: &str, args: &[String]) -> String {
    let mut out = prefix.to_string();
    for a in args {
        out.push(' ');
        out.push_str(&shell_quote(a));
    }
    out
}

/// The command line a step runs, as the report shows it.
fn display(ctx: &Ctx, rebase: bool, step: &Step) -> String {
    match &step.action {
        Action::Git(args) => join_argv("git", args),
        Action::Check => check_argv(ctx, rebase)
            .iter()
            .fold("yonk".to_string(), |acc, a| acc + " " + &shell_quote(a)),
        Action::Shell(cmd) => format!("sh -c {}", shell_quote(cmd)),
        Action::Pr {
            base,
            branch,
            title,
            body,
        } => join_argv("gh", &pr_create_argv(base, branch, title, body)),
    }
}

/// `yonk check` arguments: the merge commit at `HEAD`, or after a rebase,
/// the old `HEAD` merged onto the upstream in memory.
fn check_argv(ctx: &Ctx, rebase: bool) -> Vec<String> {
    if rebase {
        let short = ctx.head.get(..12).unwrap_or(&ctx.head);
        vec![
            "check".into(),
            "--base".into(),
            ctx.upstream.clone(),
            "--head".into(),
            short.to_string(),
        ]
    } else {
        vec!["check".into(), "HEAD".into()]
    }
}

pub(crate) fn pr_create_argv(base: &str, branch: &str, title: &str, body: &str) -> Vec<String> {
    [
        "pr", "create", "--base", base, "--head", branch, "--title", title, "--body", body,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

// ---------------------------------------------------------------------------
// The report.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// `--dry-run`: the plan was printed.
    Planned,
    /// Synced, nothing to do for the agent.
    Clean,
    /// `land`: synced, checked, pushed (and the PR opened or updated).
    Landed,
    /// The merge or rebase stopped on conflicts.
    Conflict,
    /// `yonk check` (or the merge check hook) found a semantic break.
    Breaks,
    /// `land`'s `[land] check` command failed.
    CheckFailed,
    /// Refused before running anything.
    Refused,
    /// A step failed.
    Failed,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Outcome::Planned => "planned",
            Outcome::Clean => "clean",
            Outcome::Landed => "landed",
            Outcome::Conflict => "conflict",
            Outcome::Breaks => "breaks",
            Outcome::CheckFailed => "check-failed",
            Outcome::Refused => "refused",
            Outcome::Failed => "failed",
        }
    }

    fn exit(self) -> u8 {
        match self {
            Outcome::Planned | Outcome::Clean | Outcome::Landed => 0,
            Outcome::Conflict | Outcome::Breaks | Outcome::CheckFailed => EXIT_ATTENTION,
            Outcome::Refused | Outcome::Failed => EXIT_STOPPED,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StepResult {
    pub name: &'static str,
    pub command: String,
    /// `planned`, `ok`, `skipped` or `failed`.
    pub status: &'static str,
    pub detail: Option<String>,
}

#[derive(Debug)]
pub(crate) struct Report {
    pub command: &'static str,
    pub dry_run: bool,
    pub rebase: bool,
    pub ctx: Option<Ctx>,
    pub steps: Vec<StepResult>,
    pub outcome: Outcome,
    pub conflicts: Vec<String>,
    pub findings: Vec<Value>,
    pub pr: Option<String>,
    pub error: Option<Refusal>,
    pub next_step: Option<String>,
    /// Whether the run stopped at a step (later steps did not run).
    pub stopped: bool,
}

impl Report {
    pub(crate) fn new(command: &'static str, opts: &SyncOpts) -> Report {
        Report {
            command,
            dry_run: opts.dry_run,
            rebase: opts.rebase,
            ctx: None,
            steps: Vec::new(),
            outcome: if opts.dry_run {
                Outcome::Planned
            } else {
                Outcome::Clean
            },
            conflicts: Vec::new(),
            findings: Vec::new(),
            pr: None,
            error: None,
            next_step: None,
            stopped: false,
        }
    }

    pub(crate) fn set_ctx(&mut self, ctx: &Ctx) {
        self.ctx = Some(ctx.clone());
    }

    pub(crate) fn refuse(&mut self, r: Refusal) {
        self.outcome = Outcome::Refused;
        self.next_step = Some(r.next_step.clone());
        self.error = Some(r);
        self.stopped = true;
    }

    fn push(
        &mut self,
        name: &'static str,
        command: String,
        status: &'static str,
        detail: Option<String>,
    ) {
        self.steps.push(StepResult {
            name,
            command,
            status,
            detail,
        });
    }

    /// Stop at the last step with `outcome` and `next`. Mentions the stash
    /// when the run saved changes it has not tried to restore yet (a failed
    /// restore says itself what to do with it).
    pub(crate) fn stop(&mut self, outcome: Outcome, next: String) {
        self.outcome = outcome;
        self.stopped = true;
        let stashed = self
            .steps
            .iter()
            .any(|s| s.name == "save" && s.status == "ok")
            && !self.steps.iter().any(|s| s.name == "restore");
        self.next_step = Some(if stashed {
            let index = if self.ctx.as_ref().is_some_and(|c| c.partly_staged) {
                " --index"
            } else {
                ""
            };
            format!(
                "{next}. Your uncommitted changes are saved in the stash: `git stash pop{index}` restores them once done"
            )
        } else {
            next
        });
    }

    pub(crate) fn json(&self) -> Value {
        let ctx = self.ctx.as_ref();
        let mut doc = json!({
            "schema": format!("yonk/{}", self.command),
            "schema_version": crate::json_out::SCHEMA_VERSION,
            "dry_run": self.dry_run,
            "outcome": self.outcome.name(),
            "mode": if self.rebase { "rebase" } else { "merge" },
            "branch": ctx.map(|c| c.branch.clone()),
            "remote": ctx.map(|c| c.remote.clone()),
            "onto": ctx.map(|c| c.onto.clone()),
            "upstream": ctx.map(|c| c.upstream.clone()),
            "driver": ctx.is_some_and(|c| c.driver),
            "saved": ctx.is_some_and(|c| c.dirty),
            "steps": self.steps.iter().map(|s| json!({
                "name": s.name,
                "command": s.command,
                "status": s.status,
                "detail": s.detail,
            })).collect::<Vec<_>>(),
            "conflicts": self.conflicts,
            "findings": self.findings,
            "pr": self.pr,
            "error": self.error.as_ref().map(|e| json!({
                "code": e.code,
                "message": e.message,
                "next_step": e.next_step,
            })),
            "next_step": self.next_step,
        });
        doc.sort_all_objects();
        doc
    }

    pub(crate) fn text(&self, out: &mut dyn Write) -> std::io::Result<()> {
        let cmd = self.command;
        if let Some(e) = &self.error {
            writeln!(out, "yonk {cmd}: refused ({}): {}", e.code, e.message)?;
            writeln!(out, "next: {}", e.next_step)?;
            return Ok(());
        }
        if let Some(c) = &self.ctx {
            let how = if self.rebase { "rebase" } else { "merge" };
            let driver = if c.driver {
                "yonk merge driver"
            } else {
                "git's merge (yonk driver not installed: `yonk setup`)"
            };
            let dry = if self.dry_run {
                " (dry run, nothing changed)"
            } else {
                ""
            };
            writeln!(
                out,
                "yonk {cmd}{dry}: {} <- {} ({how}, {driver})",
                c.branch, c.upstream
            )?;
        }
        for (i, s) in self.steps.iter().enumerate() {
            let detail = s
                .detail
                .as_deref()
                .map(|d| format!("  ({d})"))
                .unwrap_or_default();
            if self.dry_run {
                writeln!(out, "  {}. {}{detail}", i + 1, s.command)?;
            } else {
                writeln!(out, "  {:<7} {}{detail}", s.status, s.command)?;
            }
        }
        for path in &self.conflicts {
            writeln!(out, "  U {path}")?;
        }
        for f in &self.findings {
            writeln!(
                out,
                "  ! {}: `{}` ({}): {}",
                f["path"].as_str().unwrap_or("?"),
                f["symbol"].as_str().unwrap_or("?"),
                f["kind"].as_str().unwrap_or("?"),
                f["message"].as_str().unwrap_or("")
            )?;
        }
        let summary = match self.outcome {
            Outcome::Conflict => format!(
                "{}: {} file{}",
                self.outcome.name(),
                self.conflicts.len(),
                if self.conflicts.len() == 1 { "" } else { "s" }
            ),
            Outcome::Landed => match &self.pr {
                Some(pr) => format!("landed: {pr}"),
                None => "landed".to_string(),
            },
            o => o.name().to_string(),
        };
        writeln!(out, "{summary}")?;
        if let Some(n) = &self.next_step {
            writeln!(out, "next: {n}")?;
        }
        Ok(())
    }

    /// Print the report (JSON or text) and return the exit code.
    pub(crate) fn finish(&self, json: bool) -> ExitCode {
        if json {
            crate::json_out::print(&self.json());
        } else if self.error.is_some() {
            let _ = self.text(&mut std::io::stderr().lock());
        } else {
            let _ = self.text(&mut std::io::stdout().lock());
        }
        ExitCode::from(self.outcome.exit())
    }
}

// ---------------------------------------------------------------------------
// The runner.

/// The last few lines of a command's output, for a step's detail.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(4);
    lines[start..].join(" | ")
}

fn rev(top: &Path, r: &str) -> Option<String> {
    git_out(top, &["rev-parse", "--verify", "--quiet", r]).ok()
}

/// Whether commit `a` is in the history of `b` (false if either is missing).
fn is_ancestor(top: &Path, a: &str, b: &str) -> bool {
    git_out(top, &["merge-base", "--is-ancestor", a, b]).is_ok()
}

fn short(id: &str) -> &str {
    id.get(..7).unwrap_or(id)
}

/// Run (or, with `dry_run`, list) `steps` in order, stopping at the first
/// that fails. Records everything in `report`.
pub(crate) fn execute(ctx: &Ctx, steps: &[Step], dry_run: bool, report: &mut Report) {
    let rebase = report.rebase;
    for step in steps {
        let command = display(ctx, rebase, step);
        if dry_run {
            let note = plan_note(ctx, step);
            report.push(step.name, command, "planned", note);
            continue;
        }
        let ok = match &step.action {
            Action::Git(args) => run_git_step(ctx, step.name, args, command, report),
            Action::Check => run_check_step(ctx, rebase, command, report),
            Action::Shell(cmd) => run_shell_step(ctx, cmd, command, report),
            Action::Pr {
                base,
                branch,
                title,
                body,
            } => run_pr_step(ctx, base, branch, title, body, command, report),
        };
        if !ok {
            return;
        }
    }
}

/// What a dry run says next to a step.
fn plan_note(ctx: &Ctx, step: &Step) -> Option<String> {
    match (&step.action, step.name) {
        (Action::Check, _) => Some("only after a merge commit or a rebase that moved HEAD".into()),
        (Action::Shell(_), _) => Some("[land] check in yonk.toml".into()),
        (Action::Pr { branch, .. }, _) => Some(match find_on_path("gh") {
            Some(_) => format!("only when no PR for {branch} is open (`gh pr view {branch}`); an open PR is updated by the push"),
            None => "skipped: gh is not installed".into(),
        }),
        (_, "save") => Some("tracked files have uncommitted changes".into()),
        (_, "restore") => Some("restores the stashed changes".into()),
        (_, "push") => Some(format!("never forced; creates or updates {}/{}", ctx.remote, ctx.branch)),
        _ => None,
    }
}

fn run_git_step(
    ctx: &Ctx,
    name: &'static str,
    args: &[String],
    command: String,
    report: &mut Report,
) -> bool {
    // What exit 0 is checked against: the newest stash before a save, the
    // commit a merge or rebase has to bring in.
    let before = match name {
        "save" => rev(&ctx.top, "refs/stash"),
        "merge" | "rebase" => args.last().and_then(|a| rev(&ctx.top, a)),
        _ => None,
    };
    let out = match git_cmd(&ctx.top).args(args).output() {
        Ok(o) => o,
        Err(e) => {
            report.push(name, command, "failed", Some(format!("running git: {e}")));
            report.stop(Outcome::Failed, "install git and rerun".into());
            return false;
        }
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.success() {
        if let Some((detail, next)) = unfinished(ctx, name, before.as_deref()) {
            report.push(name, command, "failed", Some(detail));
            report.stop(Outcome::Failed, next);
            return false;
        }
        let detail = match name {
            "merge" | "rebase" => {
                let now = rev(&ctx.top, "HEAD").unwrap_or_default();
                if now == ctx.head {
                    Some("already up to date".to_string())
                } else {
                    Some(format!("HEAD {} -> {}", short(&ctx.head), short(&now)))
                }
            }
            _ => None,
        };
        report.push(name, command, "ok", detail);
        return true;
    }
    let both = format!("{stdout}\n{stderr}");
    report.push(name, command, "failed", Some(tail(&both)));
    match name {
        "merge" | "rebase" => {
            let conflicts = git_out(&ctx.top, &["diff", "--name-only", "--diff-filter=U"])
                .map(|s| s.lines().map(str::to_string).collect::<Vec<_>>())
                .unwrap_or_default();
            if !conflicts.is_empty() {
                report.conflicts = conflicts;
                let next = if name == "merge" {
                    "resolve the conflicted files, `git add` them and `git commit` (`yonk status` shows the conflicted functions); or `git merge --abort` to undo the merge"
                } else {
                    "resolve the conflicted files, `git add` them and `git rebase --continue` (`yonk status` shows the conflicted functions); or `git rebase --abort` to undo the rebase"
                };
                report.stop(Outcome::Conflict, next.into());
            } else if name == "merge" && rev(&ctx.top, "MERGE_HEAD").is_some() {
                // The merge check hook (`yonk setup`) stopped the commit.
                report.stop(
                    Outcome::Breaks,
                    "the merge check hook found a semantic break (above); the merged result is in the working tree: fix it, `git add` and `git commit`, or `git merge --abort`".into(),
                );
            } else {
                report.stop(
                    Outcome::Failed,
                    format!("git {name} failed (see above); fix that and rerun"),
                );
            }
        }
        "fetch" => report.stop(
            Outcome::Failed,
            format!(
                "check that {} has a branch {} and that you can reach it (`git fetch {} {}`)",
                ctx.remote, ctx.onto, ctx.remote, ctx.onto
            ),
        ),
        "push" => {
            let rejected = both.contains("rejected")
                || both.contains("non-fast-forward")
                || both.contains("fetch first");
            let next = if rejected {
                format!(
                    "{remote}/{branch} has commits this branch lacks (yonk never force-pushes): `git pull --no-rebase {remote} {branch}`, then `yonk land` again",
                    remote = ctx.remote,
                    branch = ctx.branch
                )
            } else {
                "git push failed (see above); fix that and rerun `yonk land`; nothing was forced"
                    .to_string()
            };
            report.stop(Outcome::Failed, next);
        }
        "save" => report.stop(
            Outcome::Failed,
            "git stash failed (see above); commit your changes instead and rerun without --save"
                .into(),
        ),
        "restore" => {
            // Without unmerged files git applied nothing, so dropping the
            // stash would lose the changes.
            let applied = git_out(&ctx.top, &["ls-files", "-u"]).is_ok_and(|s| !s.is_empty());
            let index = args.iter().any(|a| a == "--index");
            let next = match (applied, index) {
                (true, false) => "`git stash pop` could not restore your changes cleanly; they are still in the stash (`git stash list`): resolve the files, then `git stash drop`",
                (true, true) => "`git stash pop --index` could not restore your changes cleanly; they are still in the stash (`git stash list`): resolve the files, stage again what you had staged (`git show 'stash@{0}^2:<file>'` prints it), then `git stash drop`",
                (false, true) => "`git stash pop --index` restored nothing; your changes are still in the stash; `git stash pop` restores them without the staged version (`git show 'stash@{0}^2:<file>'` prints it: save it first)",
                (false, false) => "`git stash pop` restored nothing; your changes are still in the stash (`git stash list`): fix what git reports above, then `git stash pop`",
            };
            report.stop(Outcome::Failed, next.into());
        }
        _ => report.stop(Outcome::Failed, format!("git {name} failed (see above)")),
    }
    false
}

/// Why a git step that exited 0 did not do its job after all, as (detail,
/// next step); `None` when it did. `before` is what `run_git_step` noted.
fn unfinished(ctx: &Ctx, name: &str, before: Option<&str>) -> Option<(String, String)> {
    let top = &ctx.top;
    match name {
        // `git stash push` exits 0 when only a submodule's files changed. A
        // later pop would then take an older stash.
        "save" if rev(top, "refs/stash").as_deref() == before => Some((
            "git saved nothing: the changes are inside a submodule".into(),
            "commit the changes inside the submodule first, then rerun".into(),
        )),
        // A narrow fetch refspec (`git clone --single-branch`) only updates
        // FETCH_HEAD. Not an equality test: another worktree may have fetched
        // newer commits since.
        "fetch" if !is_ancestor(top, "FETCH_HEAD", &ctx.upstream) => {
            let (r, b) = (&ctx.remote, &ctx.onto);
            Some((
                format!("{} was not updated to the fetched commit", ctx.upstream),
                format!(
                    "the fetch refspec of {r} leaves out {b}: `git config --add {} {}`, then rerun",
                    shell_quote(&format!("remote.{r}.fetch")),
                    shell_quote(&format!("+refs/heads/{b}:refs/remotes/{r}/{b}")),
                ),
            ))
        }
        // `--no-commit` or `--squash` in the branch's mergeOptions.
        "merge" | "rebase" if !before.is_some_and(|id| is_ancestor(top, id, "HEAD")) => Some((
            format!("git exited 0, but {} is not in HEAD", ctx.upstream),
            format!(
                "git did not finish the {name} (check `branch.{}.mergeOptions`): see `git status`, then commit it or undo it",
                ctx.branch
            ),
        )),
        _ => None,
    }
}

/// Runs `yonk check` when the merge or rebase produced something to check.
/// A finding is reported (outcome `breaks`) but does not stop sync; `land`
/// stops on it. An error in the check itself fails open, like the hook.
fn run_check_step(ctx: &Ctx, rebase: bool, command: String, report: &mut Report) -> bool {
    let now = rev(&ctx.top, "HEAD").unwrap_or_default();
    if now == ctx.head {
        report.push("check", command, "skipped", Some("nothing merged".into()));
        return true;
    }
    if !rebase {
        let parents =
            git_out(&ctx.top, &["rev-list", "--parents", "-n", "1", "HEAD"]).unwrap_or_default();
        if parents.split_whitespace().count() < 3 {
            report.push(
                "check",
                command,
                "skipped",
                Some("fast-forward: no merge to check".into()),
            );
            return true;
        }
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            report.push(
                "check",
                command,
                "skipped",
                Some(format!("could not find yonk: {e}")),
            );
            return true;
        }
    };
    let mut argv = check_argv(ctx, rebase);
    if rebase {
        // The full id: a short one could become ambiguous.
        if let Some(last) = argv.last_mut() {
            *last = ctx.head.clone();
        }
    }
    argv.push("--json".into());
    let out = Command::new(exe)
        .args(&argv)
        .current_dir(&ctx.top)
        .stdin(Stdio::null())
        .output();
    let out = match out {
        Ok(o) => o,
        Err(e) => {
            report.push(
                "check",
                command,
                "skipped",
                Some(format!("could not run yonk check: {e}")),
            );
            return true;
        }
    };
    let doc: Option<Value> = serde_json::from_slice(&out.stdout).ok();
    let code = out.status.code();
    match (code, doc) {
        (Some(0) | Some(2), Some(doc)) => {
            let clear = doc["clear"].as_bool().unwrap_or(code == Some(0));
            let findings: Vec<Value> = doc["findings"]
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
            if clear {
                let detail = if findings.is_empty() {
                    "no breaks".to_string()
                } else {
                    format!(
                        "no breaks; {} function(s) both sides edited",
                        findings.len()
                    )
                };
                report.push("check", command, "ok", Some(detail));
            } else {
                report.push(
                    "check",
                    command,
                    "failed",
                    Some(format!("{} finding(s)", findings.len())),
                );
                report.findings = findings;
                report.outcome = Outcome::Breaks;
                report.next_step = Some(if rebase {
                    "fix the code listed above in a new commit (`yonk check --base <upstream> --head HEAD` shows the findings again)".into()
                } else {
                    "fix the code listed above in a new commit (`yonk check HEAD` shows the findings again), or undo the merge with `git reset --merge ORIG_HEAD`".into()
                });
            }
        }
        _ => {
            let err = String::from_utf8_lossy(&out.stderr);
            report.push(
                "check",
                command,
                "skipped",
                Some(format!("yonk check failed: {}", tail(&err))),
            );
        }
    }
    true
}

fn run_shell_step(ctx: &Ctx, cmd: &str, command: String, report: &mut Report) -> bool {
    let out = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(&ctx.top)
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => {
            report.push("land-check", command, "ok", None);
            true
        }
        Ok(o) => {
            let both = format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            let code = o
                .status
                .code()
                .map_or("a signal".to_string(), |c| format!("exit {c}"));
            report.push(
                "land-check",
                command,
                "failed",
                Some(format!("{code}: {}", tail(&both))),
            );
            report.stop(
                Outcome::CheckFailed,
                "the [land] check in yonk.toml failed: fix it, commit, and run `yonk land` again (nothing was pushed)".into(),
            );
            false
        }
        Err(e) => {
            report.push(
                "land-check",
                command,
                "failed",
                Some(format!("running sh: {e}")),
            );
            report.stop(
                Outcome::Failed,
                "could not run the [land] check (is `sh` installed?)".into(),
            );
            false
        }
    }
}

/// The first executable named `name` on `PATH`.
pub(crate) fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn run_pr_step(
    ctx: &Ctx,
    base: &str,
    branch: &str,
    title: &str,
    body: &str,
    command: String,
    report: &mut Report,
) -> bool {
    let Some(gh) = find_on_path("gh") else {
        report.push(
            "pr",
            command,
            "skipped",
            Some(format!(
                "gh is not installed: open a PR for {branch} into {base} by hand"
            )),
        );
        return true;
    };
    let gh_cmd = |args: &[String]| {
        Command::new(&gh)
            .args(args)
            .current_dir(&ctx.top)
            .stdin(Stdio::null())
            .env("GH_PROMPT_DISABLED", "1")
            .output()
    };
    let view: Vec<String> = ["pr", "view", branch, "--json", "url", "--jq", ".url"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if let Ok(o) = gh_cmd(&view) {
        let url = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if o.status.success() && !url.is_empty() {
            report.push(
                "pr",
                join_argv("gh", &view),
                "ok",
                Some("already open; the push updated it".into()),
            );
            report.pr = Some(url);
            return true;
        }
    }
    match gh_cmd(&pr_create_argv(base, branch, title, body)) {
        Ok(o) if o.status.success() => {
            let url = String::from_utf8_lossy(&o.stdout)
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_string());
            report.push("pr", command, "ok", Some("opened".into()));
            report.pr = url;
            true
        }
        Ok(o) => {
            report.push(
                "pr",
                command,
                "failed",
                Some(tail(&String::from_utf8_lossy(&o.stderr))),
            );
            report.stop(
                Outcome::Failed,
                format!("{branch} is pushed but gh could not open the PR: run the gh command above by hand (`gh auth status` checks the login)"),
            );
            false
        }
        Err(e) => {
            report.push("pr", command, "failed", Some(format!("running gh: {e}")));
            report.stop(
                Outcome::Failed,
                format!("{branch} is pushed; open the PR by hand"),
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_what_needs_it() {
        for (raw, quoted) in [
            ("origin/main", "origin/main"),
            ("--no-edit", "--no-edit"),
            ("agent/yonk-5ns.7", "agent/yonk-5ns.7"),
            ("Bead: x", "'Bead: x'"),
            ("it's", "'it'\\''s'"),
            ("", "''"),
            ("a;b", "'a;b'"),
        ] {
            assert_eq!(shell_quote(raw), quoted, "{raw}");
        }
    }

    #[test]
    fn outcomes_map_to_exit_codes() {
        for (o, code) in [
            (Outcome::Planned, 0),
            (Outcome::Clean, 0),
            (Outcome::Landed, 0),
            (Outcome::Conflict, 1),
            (Outcome::Breaks, 1),
            (Outcome::CheckFailed, 1),
            (Outcome::Refused, 2),
            (Outcome::Failed, 2),
        ] {
            assert_eq!(o.exit(), code, "{}", o.name());
        }
    }

    #[test]
    fn tail_keeps_the_last_lines() {
        assert_eq!(tail("a\n\nb\nc\nd\ne\n"), "b | c | d | e");
        assert_eq!(tail(""), "");
    }
}

/// Property and regression tests on generated inputs and on real temporary
/// repositories with a bare remote beside them (no network).
///
/// `current_exe()` is the test binary here, which rejects `--json`, so the
/// `yonk check` step always reports `skipped`; `tests/sync_land.rs` covers the
/// outcome `breaks`.
#[cfg(test)]
mod property {
    use std::cell::Cell;
    use std::collections::{BTreeMap, BTreeSet};

    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };

    use super::*;
    use crate::test_support::TempDir;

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

    /// Far fewer cases for real repositories: each case spawns about a
    /// hundred git processes. `PROPTEST_CASES` raises the count; it never
    /// goes below 32, which the coverage minimums need.
    fn repo_config() -> Config {
        let set = std::env::var_os("PROPTEST_CASES").is_some();
        Config {
            cases: if set {
                Config::default().cases.max(32)
            } else {
                32
            },
            max_shrink_iters: 200,
            ..config()
        }
    }

    fn add(counter: &Cell<u32>, yes: bool) {
        counter.set(counter.get() + u32::from(yes));
    }

    fn opts(rebase: bool, save: bool, dry_run: bool) -> SyncOpts {
        SyncOpts {
            remote: "origin".into(),
            onto: None,
            rebase,
            save,
            dry_run,
            json: false,
        }
    }

    // -----------------------------------------------------------------------
    // Pure functions.

    /// An argument: arbitrary characters mixed with those a shell reads.
    fn arg() -> impl Strategy<Value = String> {
        let special = prop::sample::select(
            "'\"~$\\\n\t *?[]{}();&|<>#!`=%é漢a/-"
                .chars()
                .collect::<Vec<_>>(),
        );
        let c = prop_oneof![
            4 => special,
            1 => any::<char>().prop_filter("no argument holds a NUL", |c| *c != '\0'),
        ];
        prop::collection::vec(c, 0..8).prop_map(String::from_iter)
    }

    /// Splits a command line the way a POSIX shell does, for what
    /// `shell_quote` may emit: plain words, `'...'` and `\'`. Any other
    /// character a shell could read as syntax is an error.
    fn split(line: &str) -> Result<Vec<String>, String> {
        let mut words = Vec::new();
        let mut word: Option<String> = None;
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                ' ' => words.extend(word.take()),
                '\'' => {
                    let w = word.get_or_insert_with(String::new);
                    loop {
                        match chars.next() {
                            Some('\'') => break,
                            Some(c) => w.push(c),
                            None => return Err(format!("open quote: {line}")),
                        }
                    }
                }
                '\\' if chars.next() == Some('\'') => {
                    word.get_or_insert_with(String::new).push('\'');
                }
                c if c.is_ascii_alphanumeric() || "_-./:@%+=,^".contains(c) => {
                    word.get_or_insert_with(String::new).push(c);
                }
                c => return Err(format!("unquoted {c:?}: {line}")),
            }
        }
        words.extend(word);
        Ok(words)
    }

    #[test]
    fn quoted_args_split_back() {
        let [quoted, plain, tilde, quote] = <[Cell<u32>; 4]>::default();
        TestRunner::new(config())
            .run(&prop::collection::vec(arg(), 1..7), |args| {
                let line = join_argv("git", &args);
                let words = split(&line).map_err(TestCaseError::fail)?;
                prop_assert_eq!(&words[0], "git");
                prop_assert_eq!(&words[1..], &args[..], "{}", line);
                #[cfg(unix)]
                {
                    let out = Command::new("sh")
                        .arg("-c")
                        .arg(join_argv("printf '%s\\0'", &args))
                        .output()
                        .unwrap();
                    let want: String = args.iter().flat_map(|a| [a, "\0"]).collect();
                    prop_assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{}", line);
                }
                for a in &args {
                    add(&plain, shell_quote(a) == *a);
                    add(&quoted, shell_quote(a) != *a);
                    add(&tilde, a.starts_with('~'));
                    add(&quote, a.contains('\''));
                }
                Ok(())
            })
            .unwrap();
        for (what, n) in [
            ("quoted", &quoted),
            ("plain", &plain),
            ("leading ~", &tilde),
            ("single quote", &quote),
        ] {
            assert!(n.get() >= 20, "{what}: {} arguments", n.get());
        }
    }

    /// A value of `Ctx`: a real-looking one, cut anywhere, or garbage.
    fn field() -> impl Strategy<Value = String> {
        prop_oneof![
            (0usize..=40).prop_map(|n| "0123456789abcdef0123456789abcdef01234567"[..n].to_string()),
            (0usize..=11).prop_map(|n| "origin/main"[..n].to_string()),
            arg(),
        ]
    }

    #[test]
    fn builders_never_panic() {
        let [saved, partly, odd_head] = <[Cell<u32>; 3]>::default();
        let input = (
            prop::collection::vec(field(), 6),
            prop::collection::vec(any::<bool>(), 6),
        );
        TestRunner::new(config())
            .run(&input, |(s, b)| {
                let ctx = Ctx {
                    top: PathBuf::from(&s[0]),
                    branch: s[1].clone(),
                    head: s[2].clone(),
                    remote: s[3].clone(),
                    onto: s[4].clone(),
                    upstream: format!("{}/{}", s[3], s[4]),
                    driver: b[0],
                    dirty: b[1],
                    partly_staged: b[1] && b[2],
                };
                let (restore, rebase) = (b[3], b[4]);
                let steps = sync_steps(&ctx, &opts(rebase, true, true), restore);
                let mut want = vec!["fetch", if rebase { "rebase" } else { "merge" }, "check"];
                if ctx.dirty {
                    want.insert(0, "save");
                }
                if ctx.dirty && restore {
                    want.push("restore");
                }
                let names: Vec<_> = steps.iter().map(|s| s.name).collect();
                prop_assert_eq!(names, want);

                // A dry run of these steps starts no process.
                let mut report = Report::new("sync", &opts(rebase, true, true));
                report.set_ctx(&ctx);
                execute(&ctx, &steps, true, &mut report);
                for (step, shown) in steps.iter().zip(&report.steps) {
                    prop_assert_eq!(&display(&ctx, rebase, step), &shown.command);
                    let words = split(&shown.command).map_err(TestCaseError::fail)?;
                    if let Action::Git(args) = &step.action {
                        prop_assert_eq!(&words[1..], &args[..]);
                    }
                }
                prop_assert_eq!(report.steps.len(), steps.len());
                prop_assert!(tail(&s[5]).lines().count() <= 1 || s[5].contains('\r'));
                report.conflicts = vec![s[5].clone()];
                report.findings = vec![json!({"path": s[5]}), json!(s[5])];
                if b[5] {
                    report.stop(Outcome::Failed, s[5].clone());
                }
                let doc = report.json();
                prop_assert_eq!(doc["steps"].as_array().map(Vec::len), Some(steps.len()));
                let mut text = Vec::new();
                report.text(&mut text).unwrap();
                prop_assert!(!text.is_empty());
                report.refuse(refusal("io", s[5].clone(), s[4].clone()));
                report.text(&mut text).unwrap();
                prop_assert_eq!(&report.json()["outcome"], "refused");

                add(&saved, ctx.dirty && restore);
                add(&partly, ctx.partly_staged && restore);
                add(
                    &odd_head,
                    !ctx.head.is_char_boundary(ctx.head.len().min(12)) || ctx.head.len() < 12,
                );
                Ok(())
            })
            .unwrap();
        for (what, n) in [
            ("saved", &saved),
            ("partly staged", &partly),
            ("odd head", &odd_head),
        ] {
            assert!(n.get() >= 20, "{what}: {} cases", n.get());
        }
    }

    // -----------------------------------------------------------------------
    // Real repositories.

    const BRANCH: &str = "agent/x";
    const FILES: [&str; 2] = ["a.txt", "b.txt"];

    fn base_text() -> String {
        (0..12).map(|i| format!("line {i}\n")).collect()
    }

    /// `text` with line `at` replaced (or added at the end when missing).
    fn with_line(text: &str, at: usize, new: &str) -> String {
        let mut lines: Vec<&str> = text.lines().collect();
        match lines.get_mut(at) {
            Some(l) => *l = new,
            None => lines.push(new),
        }
        lines.join("\n") + "\n"
    }

    /// A bare `remote.git`, `seed` (pushes main) and `work` (the agent's
    /// clone, on [`BRANCH`]) whose stash holds an older entry of the user's.
    /// Removed on drop.
    struct Repo {
        root: TempDir,
        user_stash: String,
    }

    /// Everything a dry run or a refusal must leave alone. Not the raw index:
    /// `git status` may refresh its timestamps.
    type Snapshot = (Vec<String>, BTreeMap<PathBuf, Vec<u8>>);

    impl Repo {
        fn new() -> Repo {
            let root = TempDir::new("sync-prop");
            let mut r = Repo {
                root,
                user_stash: String::new(),
            };
            r.git(".", &["init", "-q", "--template=", "--bare", "remote.git"]);
            r.git("remote.git", &["symbolic-ref", "HEAD", "refs/heads/main"]);
            r.git(".", &["init", "-q", "--template=", "seed"]);
            r.git("seed", &["symbolic-ref", "HEAD", "refs/heads/main"]);
            r.identity("seed");
            for f in FILES {
                r.write("seed", f, &base_text());
            }
            r.commit("seed", "base");
            r.git("seed", &["remote", "add", "origin", "../remote.git"]);
            r.git("seed", &["push", "-q", "origin", "main"]);
            r.git(".", &["clone", "-q", "--template=", "remote.git", "work"]);
            r.identity("work");
            r.git("work", &["switch", "-q", "-c", BRANCH]);
            r.write("work", FILES[0], "the user's older work\n");
            r.git("work", &["stash", "push", "-q", "-m", "user"]);
            r.user_stash = r.git("work", &["rev-parse", "refs/stash"]);
            r
        }

        fn identity(&self, dir: &str) {
            // Written directly: a process per key adds up over the cases.
            let config = self.dir(dir).join(".git/config");
            let mut text = std::fs::read_to_string(&config).unwrap();
            text.push_str(
                "[user]\n\tname = Test\n\temail = test@example.com\n[commit]\n\tgpgsign = false\n",
            );
            std::fs::write(config, text).unwrap();
        }

        fn dir(&self, rel: &str) -> PathBuf {
            self.root.path().join(rel)
        }

        #[track_caller]
        fn git(&self, dir: &str, args: &[&str]) -> String {
            git_out(&self.dir(dir), args).unwrap_or_else(|e| panic!("git {args:?} in {dir}: {e}"))
        }

        fn write(&self, dir: &str, name: &str, text: &str) {
            std::fs::write(self.dir(dir).join(name), text).unwrap();
        }

        /// The file's text, or the base text when it is gone.
        fn read(&self, dir: &str, name: &str) -> String {
            std::fs::read_to_string(self.dir(dir).join(name)).unwrap_or_else(|_| base_text())
        }

        fn edit(&self, dir: &str, name: &str, at: usize, new: &str) {
            self.write(dir, name, &with_line(&self.read(dir, name), at, new));
        }

        fn commit(&self, dir: &str, msg: &str) {
            self.git(dir, &["add", "-A"]);
            self.git(dir, &["commit", "-q", "-m", msg]);
        }

        /// Upstream main changes one line.
        fn upstream_edits(&self, name: &str, at: usize) {
            self.edit("seed", name, at, "theirs");
            self.commit("seed", "theirs");
            self.git("seed", &["push", "-q", "origin", "main"]);
        }

        fn sync(&self, opts: &SyncOpts) -> Report {
            let pre = preflight_in(&self.dir("work"), opts);
            if let Ok(ctx) = &pre {
                // Never run a step in the checkout these tests live in.
                let (top, root) = (ctx.top.canonicalize(), self.root.path().canonicalize());
                assert!(top.unwrap().starts_with(root.unwrap()));
            }
            super::sync(pre, opts)
        }

        fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
            let mut found = BTreeMap::new();
            let mut dirs = vec![self.dir("work")];
            while let Some(d) = dirs.pop() {
                for e in std::fs::read_dir(d).unwrap().map(Result::unwrap) {
                    if e.file_name() == ".git" {
                    } else if e.path().is_dir() {
                        dirs.push(e.path());
                    } else {
                        found.insert(e.path(), std::fs::read(e.path()).unwrap());
                    }
                }
            }
            found
        }

        fn snapshot(&self) -> Snapshot {
            let git = vec![
                self.git("work", &["rev-parse", "HEAD"]),
                self.git("work", &["for-each-ref"]),
                self.git("remote.git", &["for-each-ref"]),
                self.git("work", &["status", "--porcelain"]),
                self.git("work", &["ls-files", "-s"]),
                self.git("work", &["stash", "list", "--format=%H"]),
            ];
            (git, self.files())
        }

        /// The `LOCAL-<n>.` tokens in the worktree and the index, and with
        /// `stash` in both halves of the newest stash.
        fn tokens(&self, stash: bool) -> BTreeSet<String> {
            let mut text: String = self
                .files()
                .values()
                .map(|b| String::from_utf8_lossy(b))
                .collect();
            let mut trees = vec!["--cached"];
            if stash {
                trees.extend(["refs/stash", "refs/stash^2"]);
            }
            for tree in trees {
                // Exit 1 with no message means no match.
                match git_out(&self.dir("work"), &["grep", "-h", "-e", "LOCAL-", tree]) {
                    Ok(found) => text.push_str(&found),
                    Err(e) => assert_eq!(e, "", "git grep {tree}"),
                }
            }
            text.split("LOCAL-")
                .skip(1)
                .filter_map(|t| t.split_once('.'))
                .map(|(n, _)| n.to_string())
                .collect()
        }

        fn stashes(&self) -> Vec<String> {
            let list = self.git("work", &["stash", "list", "--format=%H"]);
            list.lines().map(str::to_string).collect()
        }

        /// The merge, rebase, cherry-pick or revert left in progress.
        fn in_progress(&self) -> Vec<&'static str> {
            [
                "MERGE_HEAD",
                "rebase-merge",
                "rebase-apply",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
            ]
            .into_iter()
            .filter(|m| self.dir("work/.git").join(m).exists())
            .collect()
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum Local {
        Edit,
        Stage,
        StageThenEdit,
        StageThenRevert,
        Delete,
        NewStaged,
        IntentToAdd,
        Untracked,
    }

    #[derive(Debug)]
    struct Case {
        ours: Vec<(usize, usize)>,
        theirs: Vec<(usize, usize)>,
        /// Upstream adds `n.txt`, which may be untracked here.
        upstream_adds: bool,
        local: Vec<(Local, usize, usize)>,
        rebase: bool,
        save: bool,
        merge_options: Option<&'static str>,
        narrow_refspec: bool,
    }

    fn case() -> impl Strategy<Value = Case> {
        let edits = || {
            let edit = (0..FILES.len(), 0usize..12);
            prop_oneof![
                1 => Just(Vec::new()),
                6 => prop::collection::vec(edit.clone(), 1..3),
                1 => prop::collection::vec(edit, 3),
            ]
        };
        let local = prop_oneof![
            9 => Just(Local::Edit),
            2 => Just(Local::Stage),
            2 => Just(Local::StageThenEdit),
            2 => Just(Local::StageThenRevert),
            1 => Just(Local::Delete),
            1 => Just(Local::NewStaged),
            1 => Just(Local::IntentToAdd),
            1 => Just(Local::Untracked),
        ];
        let local = (local, 0..FILES.len(), 0usize..12);
        let locals = prop_oneof![
            3 => prop::collection::vec(local.clone(), 0..2),
            1 => prop::collection::vec(local, 2..4),
        ];
        let merge_options = prop_oneof![
            21 => Just(None),
            1 => Just(Some("--no-commit")),
            1 => Just(Some("--squash")),
            1 => Just(Some("--no-ff")),
        ];
        (
            edits(),
            edits(),
            prop::bool::weighted(0.25),
            locals,
            prop::bool::weighted(0.35),
            prop::bool::weighted(0.75),
            merge_options,
            prop::bool::weighted(0.08),
            prop::bool::weighted(0.1),
        )
            .prop_map(
                |(
                    ours,
                    mut theirs,
                    upstream_adds,
                    local,
                    rebase,
                    save,
                    merge_options,
                    narrow_refspec,
                    clash,
                )| {
                    if clash {
                        theirs.extend(ours.first());
                    }
                    Case {
                        ours,
                        theirs,
                        upstream_adds,
                        local,
                        rebase,
                        save,
                        merge_options,
                        narrow_refspec,
                    }
                },
            )
    }

    fn build(case: &Case) -> Repo {
        let r = Repo::new();
        for (dir, edits) in [("seed", &case.theirs), ("work", &case.ours)] {
            for (i, (file, at)) in edits.iter().enumerate() {
                r.edit(dir, FILES[*file], *at, &format!("{dir} {i}"));
            }
        }
        if case.upstream_adds {
            r.write("seed", "n.txt", "upstream\n");
        }
        if !case.theirs.is_empty() || case.upstream_adds {
            r.commit("seed", "theirs");
            r.git("seed", &["push", "-q", "origin", "main"]);
        }
        if !case.ours.is_empty() {
            r.commit("work", "ours");
        }
        if let Some(o) = case.merge_options {
            r.git(
                "work",
                &["config", &format!("branch.{BRANCH}.mergeOptions"), o],
            );
        }
        if case.narrow_refspec {
            let spec = "+refs/heads/other:refs/remotes/origin/other";
            r.git("work", &["config", "remote.origin.fetch", spec]);
        }
        for (i, (kind, file, at)) in case.local.iter().enumerate() {
            let f = FILES[*file];
            let token = |half: usize| format!("LOCAL-{}.", 2 * i + half);
            let stage = || {
                let before = r.read("work", f);
                r.edit("work", f, *at, &token(0));
                r.git("work", &["add", f]);
                before
            };
            match kind {
                Local::Edit => r.edit("work", f, *at, &token(0)),
                Local::Stage => {
                    stage();
                }
                Local::StageThenEdit => {
                    stage();
                    r.edit("work", f, *at, &token(1));
                }
                Local::StageThenRevert => {
                    let before = stage();
                    r.write("work", f, &before);
                }
                Local::Delete => {
                    let _ = std::fs::remove_file(r.dir("work").join(f));
                }
                Local::NewStaged => {
                    r.write("work", "s.txt", &token(0));
                    r.git("work", &["add", "s.txt"]);
                }
                Local::IntentToAdd => {
                    r.write("work", "i.txt", &token(0));
                    r.git("work", &["add", "-N", "i.txt"]);
                }
                Local::Untracked => r.write("work", "n.txt", &token(0)),
            }
        }
        r
    }

    fn commands(report: &Report) -> Vec<(&'static str, String)> {
        report
            .steps
            .iter()
            .map(|s| (s.name, s.command.clone()))
            .collect()
    }

    fn status_of(report: &Report, name: &str) -> Option<&'static str> {
        report
            .steps
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.status)
    }

    /// Everything the report claims, checked against git. `tokens` are the
    /// local changes before the run.
    fn agrees_with_git(
        r: &Repo,
        report: &Report,
        tokens: &BTreeSet<String>,
    ) -> Result<(), TestCaseError> {
        let unmerged: BTreeSet<String> = r
            .git("work", &["ls-files", "-u"])
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(_, path)| path.to_string())
            .collect();
        match report.outcome {
            Outcome::Clean => {
                prop_assert!(!report.stopped);
                prop_assert!(unmerged.is_empty(), "clean, but unmerged: {:?}", unmerged);
                prop_assert_eq!(r.in_progress(), Vec::<&str>::new());
                prop_assert_eq!(r.git("work", &["symbolic-ref", "--short", "HEAD"]), BRANCH);
                // Ask the remote itself: `origin/main` may be stale.
                let main = r.git("remote.git", &["rev-parse", "refs/heads/main"]);
                prop_assert!(
                    is_ancestor(&r.dir("work"), &main, "HEAD"),
                    "clean, but upstream main is not in HEAD"
                );
                if status_of(report, "save").is_some() {
                    prop_assert_eq!(status_of(report, "restore"), Some("ok"));
                }
            }
            Outcome::Conflict => {
                prop_assert!(!unmerged.is_empty());
                let listed: BTreeSet<String> = report.conflicts.iter().cloned().collect();
                prop_assert_eq!(listed, unmerged);
            }
            Outcome::Refused | Outcome::Failed => (),
            o => prop_assert!(false, "unexpected outcome {}", o.name()),
        }
        let stashes = r.stashes();
        prop_assert!(
            stashes.contains(&r.user_stash),
            "the user's older stash is gone"
        );
        // A stash the report does not name counts as lost.
        let named = report
            .next_step
            .as_deref()
            .is_some_and(|n| n.contains("stash"));
        let after = r.tokens(named && stashes[0] != r.user_stash);
        prop_assert!(
            tokens.is_subset(&after),
            "lost: {:?} not all in {:?}",
            tokens,
            after
        );
        Ok(())
    }

    #[test]
    fn outcome_agrees_with_git_and_keeps_local_changes() {
        let [merged, conflict, rebase, rebased, restored, refused, kept] =
            <[Cell<u32>; 7]>::default();
        TestRunner::new(repo_config())
            .run(&case(), |case| {
                let r = build(&case);
                let before = r.snapshot();
                let tokens = r.tokens(false);

                let plan = r.sync(&opts(case.rebase, case.save, true));
                prop_assert_eq!(&r.snapshot(), &before, "the dry run changed something");
                let run = r.sync(&opts(case.rebase, case.save, false));

                let (planned, ran) = (commands(&plan), commands(&run));
                prop_assert!(
                    planned.starts_with(&ran),
                    "planned {:?}, ran {:?}",
                    planned,
                    ran
                );
                prop_assert!(run.stopped || planned.len() == ran.len());
                if run.outcome == Outcome::Refused {
                    prop_assert_eq!(plan.outcome, Outcome::Refused);
                    prop_assert_eq!(&r.snapshot(), &before, "refused after a change");
                } else {
                    prop_assert_eq!(plan.outcome, Outcome::Planned);
                }
                agrees_with_git(&r, &run, &tokens)?;

                let clean = run.outcome == Outcome::Clean;
                let parents = r.git("work", &["log", "-1", "--format=%P"]);
                let moved = r.git("work", &["rev-parse", "HEAD"]) != before.0[0];
                add(
                    &merged,
                    clean && !case.rebase && moved && parents.contains(' '),
                );
                add(&conflict, run.outcome == Outcome::Conflict);
                add(&rebase, status_of(&run, "rebase").is_some());
                add(&rebased, clean && case.rebase && moved);
                add(&restored, clean && status_of(&run, "restore") == Some("ok"));
                add(&refused, run.outcome == Outcome::Refused);
                add(&kept, run.stopped && r.stashes().len() > 1);
                Ok(())
            })
            .unwrap();
        for (what, n, min) in [
            ("clean with a merge commit", &merged, 3),
            ("conflict", &conflict, 3),
            ("rebase", &rebase, 3),
            ("clean rebase that moved HEAD", &rebased, 1),
            ("saved and restored", &restored, 3),
            ("refused", &refused, 1),
            ("stopped with the stash kept", &kept, 1),
        ] {
            assert!(n.get() >= min, "{what}: {} of at least {min}", n.get());
        }
    }

    // -----------------------------------------------------------------------
    // The bugs the properties found, shrunk.

    #[test]
    fn a_leading_tilde_is_quoted() {
        assert_eq!(shell_quote("~"), "'~'");
        assert_eq!(shell_quote("~root/x"), "'~root/x'");
    }

    /// `--no-commit` and `--squash` make `git merge` exit 0 before the merge
    /// is committed.
    #[test]
    fn merge_options_that_do_not_commit_are_not_clean() {
        for option in ["--no-commit", "--squash"] {
            let r = Repo::new();
            r.edit("work", FILES[1], 0, "ours");
            r.commit("work", "ours");
            r.upstream_edits(FILES[0], 0);
            let key = format!("branch.{BRANCH}.mergeOptions");
            r.git("work", &["config", &key, option]);
            r.edit("work", FILES[1], 11, "LOCAL-0.");
            let run = r.sync(&opts(false, true, false));
            assert_eq!(run.outcome, Outcome::Failed, "{option}");
            assert_eq!(status_of(&run, "merge"), Some("failed"), "{option}");
            let next = run.next_step.as_deref().unwrap();
            assert!(next.contains("mergeOptions"), "{next}");
            assert!(next.contains("`git stash pop` restores"), "{next}");
            agrees_with_git(&r, &run, &BTreeSet::from(["0".to_string()])).unwrap();
        }
    }

    /// With a narrow refspec the fetch leaves `origin/main` as it was.
    #[test]
    fn a_stale_upstream_ref_is_not_clean() {
        let r = Repo::new();
        let spec = "+refs/heads/other:refs/remotes/origin/other";
        r.git("work", &["config", "remote.origin.fetch", spec]);
        r.upstream_edits(FILES[0], 0);
        let run = r.sync(&opts(false, false, false));
        assert_eq!(run.outcome, Outcome::Failed);
        assert_eq!(status_of(&run, "fetch"), Some("failed"));
        let next = run.next_step.as_deref().unwrap();
        let add = "git config --add remote.origin.fetch +refs/heads/main:refs/remotes/origin/main";
        assert!(next.contains(add), "{next}");

        // The suggested command repairs it.
        r.git("work", &add.split(' ').skip(1).collect::<Vec<_>>());
        let run = r.sync(&opts(false, false, false));
        assert_eq!(run.outcome, Outcome::Clean);
        agrees_with_git(&r, &run, &BTreeSet::new()).unwrap();
    }

    /// `git stash push` saves nothing for a submodule's changes and exits 0;
    /// the pop at the end then took the user's older stash.
    #[test]
    fn a_dirty_submodule_does_not_pop_an_older_stash() {
        let r = Repo::new();
        r.git(".", &["clone", "-q", "remote.git", "sub"]);
        let sub = r.dir("sub");
        let allow = "protocol.file.allow=always";
        let sub = sub.to_str().unwrap();
        r.git(
            "work",
            &["-c", allow, "submodule", "--quiet", "add", sub, "sub"],
        );
        r.commit("work", "submodule");
        r.edit("work/sub", FILES[0], 0, "LOCAL-0.");
        let run = r.sync(&opts(false, true, false));
        assert_eq!(run.outcome, Outcome::Failed);
        assert_eq!(status_of(&run, "save"), Some("failed"));
        let next = run.next_step.as_deref().unwrap();
        assert!(next.contains("inside the submodule"), "{next}");
        assert!(!next.contains("stash"), "nothing is in the stash: {next}");
        agrees_with_git(&r, &run, &BTreeSet::from(["0".to_string()])).unwrap();
    }

    /// A staged edit whose worktree copy was reverted lives only in the
    /// index; a plain `git stash pop` dropped it.
    #[test]
    fn staged_then_reverted_content_survives() {
        for clash in [false, true] {
            let r = Repo::new();
            r.edit("work", FILES[0], 0, "LOCAL-0.");
            r.git("work", &["add", FILES[0]]);
            r.write("work", FILES[0], &base_text());
            r.upstream_edits(FILES[usize::from(!clash)], 0);
            let run = r.sync(&opts(false, true, false));
            assert_eq!(run.steps.last().unwrap().command, "git stash pop --index");
            let next = run.next_step.as_deref().unwrap_or_default();
            if clash {
                assert_eq!(run.outcome, Outcome::Failed);
                assert_eq!(r.stashes().len(), 2, "the stash is kept");
                assert!(next.contains("still in the stash"), "{next}");
                assert!(!next.contains("stash drop"), "{next}");
            } else {
                assert_eq!(run.outcome, Outcome::Clean, "{:?}", run.steps);
                assert_eq!(r.stashes(), std::slice::from_ref(&r.user_stash));
                let staged = r.git("work", &["show", ":a.txt"]);
                assert!(staged.starts_with("LOCAL-0."), "{staged}");
            }
            agrees_with_git(&r, &run, &BTreeSet::from(["0".to_string()])).unwrap();
        }
    }
}
