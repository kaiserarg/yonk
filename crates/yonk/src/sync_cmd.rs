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
//! 5. `git stash pop` (only with `--save`).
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
    let mut report = Report::new("sync", opts);
    match preflight(opts) {
        Err(refusal) => report.refuse(refusal),
        Ok(ctx) => {
            report.set_ctx(&ctx);
            let steps = sync_steps(&ctx, opts, true);
            execute(&ctx, &steps, opts.dry_run, &mut report);
        }
    }
    Ok(report.finish(opts.json))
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
    let top = git_out(&cwd, &["rev-parse", "--show-toplevel"]).map_err(|e| {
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
        steps.push(restore_step());
    }
    steps
}

pub(crate) fn restore_step() -> Step {
    git_step("restore", &["stash", "pop"])
}

/// `s` quoted for a POSIX shell when it needs it.
pub(crate) fn shell_quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./:@%+=,^~".contains(&b));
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
        let short = &ctx.head[..ctx.head.len().min(12)];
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
    /// when the run saved changes it has not restored yet.
    pub(crate) fn stop(&mut self, outcome: Outcome, next: String) {
        self.outcome = outcome;
        self.stopped = true;
        let stashed = self
            .steps
            .iter()
            .any(|s| s.name == "save" && s.status == "ok")
            && !self
                .steps
                .iter()
                .any(|s| s.name == "restore" && s.status == "ok");
        self.next_step = Some(if stashed {
            format!(
                "{next}. Your uncommitted changes are saved in the stash: `git stash pop` restores them once done"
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

fn short(id: &str) -> &str {
    &id[..id.len().min(7)]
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
            let rejected = both.contains("rejected") || both.contains("non-fast-forward") || both.contains("fetch first");
            let next = if rejected {
                format!(
                    "{remote}/{branch} has commits this branch lacks (yonk never force-pushes): `git pull --no-rebase {remote} {branch}`, then `yonk land` again",
                    remote = ctx.remote,
                    branch = ctx.branch
                )
            } else {
                "git push failed (see above); fix that and rerun `yonk land`; nothing was forced".to_string()
            };
            report.stop(Outcome::Failed, next);
        }
        "save" => report.stop(
            Outcome::Failed,
            "git stash failed (see above); commit your changes instead and rerun without --save".into(),
        ),
        "restore" => report.stop(
            Outcome::Failed,
            "`git stash pop` could not restore your changes cleanly; they are still in the stash (`git stash list`): resolve the files, then `git stash drop`".into(),
        ),
        _ => report.stop(Outcome::Failed, format!("git {name} failed (see above)")),
    }
    false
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
