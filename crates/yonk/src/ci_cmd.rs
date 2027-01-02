//! `yonk ci init|plan|run|savings` (the last in [`crate::ci_savings`] and `ci_per_landing`): run the pipeline of `.yonk/ci.toml` on a change
//! (bead yonk-mub.1.2).
//!
//! The pipeline and its runner live in [`yonk_core::ci`]; this module
//! resolves the change to commits and registers the steps, each a thin
//! adapter over another yonk command called as a library function:
//!
//! | kind     | does                                                          |
//! |----------|---------------------------------------------------------------|
//! | `claim`  | claims the touched entities; releases them after the run      |
//! | `env`    | `yonk env up` of a throwaway environment, torn down after     |
//! | `check`  | `yonk check` of the change merged onto main                   |
//! | `verify` | `yonk verify`: the affected tests, on the head commit         |
//! | `policy` | `.yonk/policy.json` of the base commit; fails if it is absent |
//! | `run`    | a shell command from the config                               |
//! | `queue`  | lands the change on main through the merge queue              |
//!
//! The queue step also builds and lands what others queued before the change.
//! Like `yonk queue run`, it judges every pull request by main's
//! `.yonk/policy.json`, with or without a `policy` step in the pipeline.
//!
//! `run` takes the steps from the config on main's tip, not the working
//! tree's, so a change cannot remove or loosen its own gates. The working
//! tree's config only says where main is; it runs as a whole when main has
//! none yet. `plan` prints the working tree's.
//!
//! The steps that look at files (`env`, `verify`, `run`) see the head
//! commit: in the repository when it is checked out and clean, else in a
//! temporary worktree of it.
//!
//! While the queue is paused, the queue step starts no batch. If the steps before
//! it passed, `run` then ends like `yonk queue run`: it says who paused the queue
//! and exits with 0. The change has not landed and is not left in the queue, and
//! the report's `passed` is false.
//!
//! Exit codes of `run`: 0 every required step passed or the queue is paused, 1
//! one did not pass, 2 error (no or bad config, bad revision).

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{bail, Context as _, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use yonk_core::ci::{
    self, Config, Outcome, Registry, RunReport, Status, Step, StepConfig, StepReport,
};
use yonk_core::ci::{config::CONFIG_PATH, StepKind};
use yonk_core::claims::{self, Board, Intent, Target};
use yonk_core::policy::{Action, ActorKind, Policy, Request};
use yonk_core::queue::engine::{self, Backend as _, Entry, Step as QueueStep};
use yonk_core::queue::git::{self as qgit, Git, GitBackend};
use yonk_core::queue::pause::{left_out, Pause};
use yonk_core::queue::policy::{Actors, PolicyBackend};
use yonk_core::queue::state;
use yonk_core::queue::Error as QueueError;

use crate::env_cmd::{Ctx as EnvCtx, DockerCli, DownArgs, UpArgs};
use crate::gitread::{commit, git};
use crate::policy_cmd::{Actor, POLICY_PATH};
use crate::queue::pause::describe as describe_pause;

/// Exit code when a required step did not pass.
const EXIT_FAILED: u8 = 1;

/// Most queue steps (builds) one run drives before giving up.
const MAX_QUEUE_STEPS: usize = 100;

/// Most PRs the queue step batches together, as `yonk queue run` does.
const MAX_BATCH: usize = 8;

/// Queue ids of CI changes start above this, out of the way of PR numbers.
const FIRST_CI_ID: u64 = 1_000_000_000;

/// Compose files looked up in the worktree root, in compose's own order.
const COMPOSE_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];

/// What `yonk ci init` writes.
pub(crate) const TEMPLATE: &str = r#"# The pipeline `yonk ci run` runs on a change, in order. A required step
# (the default) that does not pass stops the run; `required = false` doesn't.
main = "main"
# remote = "origin"   # read main from this remote

[[step]]
kind = "claim"        # claim the touched entities for the run

[[step]]
kind = "check"        # semantic check of the change merged onto main

[[step]]
kind = "env"          # start the compose environment, if there is one

[[step]]
kind = "verify"       # run the tests the change affects

# Enable once .yonk/policy.json is committed on main; without it this fails.
# [[step]]
# kind = "policy"

# Any shell command:
# [[step]]
# kind = "run"
# name = "lint"
# command = "make lint"

# Land through the merge queue; keep it last.
# [[step]]
# kind = "queue"
"#;

#[derive(Args, Debug)]
pub struct CiArgs {
    #[command(subcommand)]
    pub cmd: CiCmd,
    /// The repository (default: the current directory).
    #[arg(long, value_name = "DIR", global = true)]
    pub repo: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
pub enum CiCmd {
    /// Write a starting pipeline to .yonk/ci.toml.
    Init {
        /// Overwrite an existing config; with --workflow, only the workflow.
        #[arg(long)]
        force: bool,
        /// Write .github/workflows/yonk-ci.yml, which runs `yonk ci run` on pull requests, and the config if it is missing.
        #[arg(long)]
        workflow: bool,
        /// Set by the global `--dry-run`, for `--workflow` only.
        #[arg(skip)]
        dry_run: bool,
    },
    /// Print the pipeline of .yonk/ci.toml.
    Plan {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run the pipeline on the change `--head` made since it forked from main. Exits 1 when a required step fails, and 0 without landing the change when the queue is paused.
    Run(RunArgs),
    /// From GitHub's run history: which workflows cost a lot and catch almost nothing by themselves, what running them less often saves, and how many runs and minutes each landed pull request took. Changes nothing; needs `gh`.
    Savings(crate::ci_savings::SavingsArgs),
}

#[derive(Args, Debug)]
pub struct RunArgs {
    /// The change's head commit or branch.
    #[arg(long, value_name = "REV", default_value = "HEAD")]
    pub head: String,
    /// The change's branch name (default: `--head` if it is a branch, else the current one).
    #[arg(long)]
    pub branch: Option<String>,
    /// Agent id for claims (default: $YONK_AGENT_ID, else $YONK_AGENT, else the worktree path and this clone's id).
    #[arg(long)]
    pub agent: Option<String>,
    /// Who made the change, for the policy and queue steps.
    #[arg(long, value_enum, default_value_t = Actor::Agent)]
    pub actor: Actor,
    /// Fail the check step on any finding, a function both sides edited included.
    #[arg(long)]
    pub strict: bool,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: CiArgs) -> Result<ExitCode> {
    // Every git command below, and every child, finds the repository from its
    // directory; a hook's GIT_DIR would point them all somewhere else.
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        std::env::remove_var(var);
    }
    let start = match &args.repo {
        Some(dir) => dir.clone(),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    if let CiCmd::Savings(a) = &args.cmd {
        // Its history can come from a file or a named repository, so it needs none here.
        return crate::ci_savings::run(&start, a);
    }
    let root = PathBuf::from(
        git(&start, &["rev-parse", "--show-toplevel"])
            .context("not inside a git repository")?
            .trim(),
    );
    match args.cmd {
        CiCmd::Init {
            force,
            workflow: true,
            dry_run,
        } => crate::ci_init::run(&root, force, dry_run),
        CiCmd::Init { force, .. } => init(&root, force),
        CiCmd::Plan { json } => plan(&root, json),
        CiCmd::Run(a) => run_pipeline(&root, &a),
        CiCmd::Savings(a) => crate::ci_savings::run(&root, &a),
    }
}

fn init(root: &Path, force: bool) -> Result<ExitCode> {
    let path = root.join(CONFIG_PATH);
    if path.exists() && !force {
        bail!("{} exists (pass --force to overwrite it)", path.display());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    fs::write(&path, TEMPLATE).with_context(|| format!("writing {}", path.display()))?;
    println!("wrote {}", path.display());
    Ok(ExitCode::SUCCESS)
}

/// The config. A missing one is an error, never a built-in pipeline.
fn load(root: &Path) -> Result<Config> {
    Config::load(root).with_context(|| {
        format!(
            "no usable pipeline at {} (`yonk ci init` writes one)",
            root.join(CONFIG_PATH).display()
        )
    })
}

fn plan(root: &Path, json: bool) -> Result<ExitCode> {
    let config = load(root)?;
    if json {
        let steps: Vec<Value> = config
            .steps
            .iter()
            .map(|s| {
                let mut v = json!({
                    "name": s.name,
                    "kind": s.kind.as_str(),
                    "required": s.required,
                    "command": s.command,
                });
                // Only on strict steps: other plans keep their published shape.
                if s.strict {
                    v["strict"] = json!(true);
                }
                v
            })
            .collect();
        let doc = json!({
            "config": CONFIG_PATH,
            "main": config.main,
            "remote": config.remote,
            "steps": steps,
        });
        let doc = crate::json_out::stamp("ci-plan", doc);
        println!("{}", serde_json::to_string_pretty(&doc)?);
        return Ok(ExitCode::SUCCESS);
    }
    let via = config
        .remote
        .as_ref()
        .map(|r| format!(" (from {r})"))
        .unwrap_or_default();
    println!("pipeline of {CONFIG_PATH}, onto {}{via}", config.main);
    for (i, s) in config.steps.iter().enumerate() {
        let command = s
            .command
            .as_ref()
            .map(|c| format!("  `{c}`"))
            .unwrap_or_default();
        println!(
            "  {}. {:<10} {:<7} {}{}{command}",
            i + 1,
            s.name,
            s.kind.as_str(),
            if s.required { "required" } else { "optional" },
            if s.strict { "  strict" } else { "" },
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// The change, resolved once so every step sees the same commits.
struct Change {
    /// The repository the run started in.
    root: PathBuf,
    /// Where the head commit is checked out.
    workdir: PathBuf,
    /// Main's tip.
    base: String,
    head: String,
    branch: String,
    agent: String,
    actor: ActorKind,
    strict: bool,
    /// The pause that kept the queue step from landing the change.
    paused: RefCell<Option<Pause>>,
}

fn run_pipeline(root: &Path, args: &RunArgs) -> Result<ExitCode> {
    let working = load(root)?;
    let head = commit(root, &args.head)?;
    let base = main_tip(root, &working)?;
    let config = base_pipeline(root, &base, working)?;
    let branch = match &args.branch {
        Some(b) => b.clone(),
        None => branch_of(root, &args.head),
    };
    // Resolved in the repository, before any temporary worktree, so the claims
    // this agent already holds there are its own.
    std::env::set_current_dir(root).with_context(|| format!("entering {}", root.display()))?;
    let agent = crate::claim_board::agent_id(args.agent.clone())
        .context("cannot determine agent id; pass --agent")?;

    let checkout = Checkout::at(root, &head)?;
    let change = Change {
        root: root.to_path_buf(),
        workdir: checkout.dir.clone(),
        base,
        head,
        branch,
        agent,
        actor: args.actor.into(),
        strict: args.strict,
        paused: RefCell::default(),
    };
    // Cleanup runs inside `ci::run`, while the checkout still exists.
    let report = ci::run(&config, &registry(&change), None);
    drop(checkout);
    let paused = change.paused.borrow();
    let paused = paused.as_ref();

    if args.json {
        let doc = crate::json_out::stamp("ci-run", report_json(&change, &report, paused));
        println!("{}", serde_json::to_string_pretty(&doc)?);
    } else {
        print_report(&report, paused);
    }
    Ok(
        if report.passed() || stopped_by(&report, paused).is_some() {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(EXIT_FAILED)
        },
    )
}

/// Main's tip, fetched from the configured remote when there is one.
fn main_tip(root: &Path, config: &Config) -> Result<String> {
    let git = Git {
        repo: root.to_path_buf(),
    };
    Ok(queue_backend(&git, config)?.tip()?)
}

/// The pipeline committed at `base`, main's tip. `working`, the working tree's,
/// is used only when `base` has none: the change that adopts `yonk ci`.
fn base_pipeline(root: &Path, base: &str, working: Config) -> Result<Config> {
    let short = base.get(..10).unwrap_or(base);
    let main = &working.main;
    let Some(text) = crate::policy_cmd::read_at(root, base, CONFIG_PATH)? else {
        // `read_at` also finds nothing when a tree object cannot be read;
        // `ls-tree` fails then, and prints nothing only for an absent file.
        let args = ["ls-tree", "--full-tree", "--name-only", base, "--"];
        let listed = git(root, &[&args[..], &[CONFIG_PATH]].concat())
            .with_context(|| format!("looking for {CONFIG_PATH} on {main} ({short})"))?;
        if !listed.trim().is_empty() {
            bail!("cannot read {CONFIG_PATH} on {main} ({short})");
        }
        eprintln!(
            "yonk ci: no {CONFIG_PATH} on {main} ({short}); running the working tree's pipeline"
        );
        return Ok(working);
    };
    let config = Config::parse(&text)
        .with_context(|| format!("invalid {CONFIG_PATH} on {main} (commit {base})"))?;
    let refuse = |key: &str, ours: &str, theirs: &str| {
        format!(
            "the working tree's {CONFIG_PATH} has {key} = {ours}, but the one on {main} \
             ({short}) has {key} = {theirs}: a change can't choose the branch it is gated by"
        )
    };
    if config.main != working.main {
        let (ours, theirs) = (&working.main, &config.main);
        bail!(refuse("main", &format!("{ours:?}"), &format!("{theirs:?}")));
    }
    if config.remote != working.remote {
        let show = |r: &Option<String>| match r {
            Some(r) => format!("{r:?}"),
            None => "(unset)".to_string(),
        };
        bail!(refuse(
            "remote",
            &show(&working.remote),
            &show(&config.remote)
        ));
    }
    Ok(config)
}

/// The merge queue's Git backend for the configured main.
fn queue_backend<'a>(git: &'a Git, config: &Config) -> Result<GitBackend<'a>> {
    let yonk = std::env::current_exe().context("locating the yonk binary")?;
    Ok(GitBackend {
        git,
        remote: config.remote.clone(),
        main: config.main.clone(),
        // Test output goes to stderr: stdout belongs to the report.
        test_cmd: format!("{} >&2", qgit::default_test_cmd(&yonk)),
        yonk,
        // Strict mode would eject other PRs in the queue too.
        strict_check: None,
        slots: Default::default(),
    })
}

/// The branch `rev` names, else the checked-out branch, else `detached`.
fn branch_of(root: &Path, rev: &str) -> String {
    if rev != "HEAD" {
        if let Ok(full) = git(root, &["rev-parse", "--symbolic-full-name", rev]) {
            if let Some(b) = full.trim().strip_prefix("refs/heads/") {
                return b.to_string();
            }
        }
    }
    match git(root, &["symbolic-ref", "--short", "-q", "HEAD"]) {
        Ok(b) if !b.trim().is_empty() => b.trim().to_string(),
        _ => "detached".into(),
    }
}

/// Where the head commit is checked out. The working directory is there while
/// this lives; dropping it restores the directory and removes the worktree.
struct Checkout {
    dir: PathBuf,
    root: PathBuf,
    temporary: bool,
}

impl Checkout {
    fn at(root: &Path, head: &str) -> Result<Self> {
        let checked_out = commit(root, "HEAD").ok();
        let dirty = !git(root, &["status", "--porcelain", "--untracked-files=normal"])?
            .trim()
            .is_empty();
        if checked_out.as_deref() == Some(head) && !dirty {
            return Ok(Checkout {
                dir: root.to_path_buf(),
                root: root.to_path_buf(),
                temporary: false,
            });
        }
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "yonk-ci-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            head.get(..12).unwrap_or(head)
        ));
        if dir.exists() {
            bail!("{} is in the way; remove it", dir.display());
        }
        let path = dir.to_string_lossy();
        git(
            root,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "add",
                "--quiet",
                "--detach",
                &path,
                head,
            ],
        )?;
        let checkout = Checkout {
            dir: dir.clone(),
            root: root.to_path_buf(),
            temporary: true,
        };
        std::env::set_current_dir(&dir).with_context(|| format!("entering {}", dir.display()))?;
        Ok(checkout)
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        if !self.temporary {
            return;
        }
        let _ = std::env::set_current_dir(&self.root);
        let path = self.dir.to_string_lossy();
        if let Err(e) = git(&self.root, &["worktree", "remove", "--force", &path]) {
            eprintln!("yonk ci: warning: removing the worktree {path}: {e:#}");
        }
    }
}

// ------------------------------------------------------------------- report

/// The first required step that did not pass.
fn first_failed(report: &RunReport) -> Option<&StepReport> {
    let mut steps = report.steps.iter();
    steps.find(|s| s.required && s.status != Status::Passed)
}

/// The pause, if nothing else kept the run from passing.
fn stopped_by<'a>(report: &RunReport, paused: Option<&'a Pause>) -> Option<&'a Pause> {
    paused.filter(|_| first_failed(report).is_some_and(|s| s.kind == StepKind::Queue))
}

fn status_of<'a>(step: &'a StepReport, paused: Option<&Pause>) -> (&'static str, Option<&'a str>) {
    match &step.status {
        // Nobody judged the change.
        Status::Failed(why) if step.kind == StepKind::Queue && paused.is_some() => {
            ("not-run", Some(why))
        }
        Status::Passed => ("passed", None),
        Status::Failed(why) => ("failed", Some(why)),
        Status::Errored(why) => ("errored", Some(why)),
        Status::NoRunner => ("no-runner", Some("no implementation")),
        Status::NotRun => ("not-run", None),
    }
}

fn report_json(change: &Change, report: &RunReport, paused: Option<&Pause>) -> Value {
    let steps: Vec<Value> = report
        .steps
        .iter()
        .map(|s| {
            let (status, detail) = status_of(s, paused);
            json!({
                "name": s.name,
                "kind": s.kind.as_str(),
                "required": s.required,
                "status": status,
                "detail": detail,
                "duration_ms": u64::try_from(s.duration.as_millis()).unwrap_or(u64::MAX),
                "cleanup_error": s.cleanup_error,
            })
        })
        .collect();
    json!({
        "base": change.base,
        "head": change.head,
        "branch": change.branch,
        "agent": change.agent,
        "passed": report.passed(),
        "steps": steps,
    })
}

fn print_report(report: &RunReport, paused: Option<&Pause>) {
    for s in &report.steps {
        let (status, detail) = status_of(s, paused);
        let optional = if s.required { "" } else { " (optional)" };
        let detail = detail.map(|d| format!("  {d}")).unwrap_or_default();
        println!("{status:<9} {}{optional}{detail}", s.name);
        if let Some(e) = &s.cleanup_error {
            println!("warning: cleanup of {} failed: {e}", s.name);
        }
    }
    match (stopped_by(report, paused), first_failed(report)) {
        (Some(pause), _) => println!("yonk ci: not landed: {}", describe_pause(pause)),
        (None, Some(s)) => println!("yonk ci: failed at {}", s.name),
        (None, None) => println!("yonk ci: passed"),
    }
}

// -------------------------------------------------------------------- steps

/// The real steps.
fn registry(change: &Change) -> Registry<'_> {
    let mut r = Registry::new();
    r.register(StepKind::Claim, move |_| {
        Box::new(ClaimStep {
            change,
            added: Vec::new(),
        })
    });
    r.register(StepKind::Env, move |_| {
        Box::new(EnvStep { change, env: None })
    });
    r.register(StepKind::Check, move |_| Box::new(CheckStep(change)));
    r.register(StepKind::Verify, move |_| Box::new(VerifyStep(change)));
    r.register(StepKind::Policy, move |_| Box::new(PolicyStep(change)));
    r.register(StepKind::Run, move |_| Box::new(RunStep(change)));
    r.register(StepKind::Queue, move |_| Box::new(QueueStepImpl(change)));
    r
}

fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// A command run for a step: no stdin, and its output on stderr, so it can't
/// corrupt the report on stdout.
fn child(program: &str, dir: &Path) -> Command {
    let mut c = Command::new(program);
    c.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(io::stderr()));
    c
}

/// Claims what the change touches, and releases at cleanup only the claims
/// it added.
struct ClaimStep<'a> {
    change: &'a Change,
    added: Vec<Target>,
}

impl ClaimStep<'_> {
    fn board(&self) -> Result<Board> {
        let dir = git(
            &self.change.root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        Ok(Board::for_git_dir(Path::new(dir.trim())))
    }

    fn claim(&mut self) -> Result<Outcome> {
        let c = self.change;
        let repo = Git {
            repo: c.root.clone(),
        };
        let targets: Vec<Target> = qgit::touches(&repo, &c.base, &c.head)?
            .into_iter()
            .map(|t| Target {
                path: t.path,
                symbol: t.entity,
            })
            .collect();
        let board = self.board()?;
        let now = claims::now_secs();
        let mut clashes = Vec::new();
        for target in &targets {
            for held in board.clashes(&c.agent, target, Intent::Replace, now)? {
                clashes.push(format!("{target} (held by {})", held.agent));
            }
        }
        let refused = |clashes: &[String]| {
            Outcome::Failed(format!(
                "another agent holds overlapping claims: {}",
                clashes.join(", ")
            ))
        };
        if !clashes.is_empty() {
            return Ok(refused(&clashes));
        }
        // Re-claiming would refresh a claim the agent holds, and cleanup would
        // then release it.
        let held: Vec<Target> = board
            .who(None, now)?
            .into_iter()
            .filter(|claim| claim.agent == c.agent)
            .map(|claim| claim.target())
            .collect();
        let new: Vec<Target> = targets
            .into_iter()
            .filter(|t| !held.iter().any(|h| h.overlaps(t)))
            .collect();
        if new.is_empty() {
            return Ok(Outcome::Passed);
        }
        let report = board.claim(
            &c.agent,
            &c.branch,
            &new,
            claims::DEFAULT_TTL_SECS,
            false,
            now,
        )?;
        if !report.written {
            let raced: Vec<String> = report
                .conflicts
                .iter()
                .map(|x| format!("{} (held by {})", x.target(), x.agent))
                .collect();
            return Ok(refused(&raced));
        }
        self.added = new;
        Ok(Outcome::Passed)
    }
}

impl Step for ClaimStep<'_> {
    fn run(&mut self, _: &Config, _: &StepConfig) -> Result<Outcome, String> {
        self.claim().map_err(text)
    }

    fn cleanup(&mut self) -> Result<(), String> {
        // Releasing an empty list would drop every claim of the agent.
        if self.added.is_empty() {
            return Ok(());
        }
        let board = self.board().map_err(text)?;
        board
            .release(&self.change.agent, &self.added, claims::now_secs())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// `yonk env up` of an environment of this run's own; `down --release` after.
struct EnvStep<'a> {
    change: &'a Change,
    env: Option<EnvCtx>,
}

fn docker() -> DockerCli {
    let mut docker = DockerCli::from_env();
    docker.quiet = true; // stdout belongs to the report
    docker
}

impl EnvStep<'_> {
    fn up(&mut self) -> Result<()> {
        if !COMPOSE_FILES
            .iter()
            .any(|f| self.change.workdir.join(f).is_file())
        {
            eprintln!("yonk ci: env: no compose file; nothing to start");
            return Ok(());
        }
        // Its own name and generated files, so a developer's environment of
        // the branch is left alone.
        let id = std::process::id();
        let mut ctx = EnvCtx::detect(Some(format!("ci-{id}-{}", self.change.branch)))?;
        ctx.git_dir = ctx.git_dir.join("yonk").join(format!("ci-{id}"));
        // Kept before `up`, so a half-started environment is torn down too.
        let ctx = self.env.insert(ctx);
        // A failure is an `Err`; the exit code is always success.
        let _ = crate::env_cmd::up_with(
            &docker(),
            ctx,
            &UpArgs::default(),
            &mut crate::env_cmd::host_port_free,
            &mut io::stderr(),
        )?;
        Ok(())
    }
}

impl Step for EnvStep<'_> {
    fn run(&mut self, _: &Config, _: &StepConfig) -> Result<Outcome, String> {
        self.up().map(|()| Outcome::Passed).map_err(text)
    }

    fn cleanup(&mut self) -> Result<(), String> {
        let Some(ctx) = self.env.take() else {
            return Ok(());
        };
        let args = DownArgs {
            release: true,
            ..DownArgs::default()
        };
        crate::env_cmd::down_with(&docker(), &ctx, &args, &mut io::stderr())
            .map(|_| ())
            .map_err(text)
    }
}

/// `yonk check` of the head merged onto main.
struct CheckStep<'a>(&'a Change);

impl Step for CheckStep<'_> {
    fn run(&mut self, _: &Config, step: &StepConfig) -> Result<Outcome, String> {
        let c = self.0;
        let report = crate::check_cmd::check_refs(&c.root, &c.base, &c.head).map_err(text)?;
        for l in &report.findings {
            eprintln!("yonk ci: check: {}", l.finding.message);
        }
        if !report.conflicts.is_empty() {
            return Ok(Outcome::Failed(format!(
                "the change conflicts with main: {}",
                report.conflicts.join(", ")
            )));
        }
        Ok(match report.findings.first() {
            Some(first) if report.breaks(c.strict || step.strict) => Outcome::Failed(format!(
                "{} finding(s), first: {}",
                report.findings.len(),
                first.finding.message
            )),
            _ => Outcome::Passed,
        })
    }
}

/// The tests the change since its merge base with main affects, run on head.
struct VerifyStep<'a>(&'a Change);

impl VerifyStep<'_> {
    fn verify(&self) -> Result<Outcome> {
        let c = self.0;
        let fork = git(&c.root, &["merge-base", &c.base, &c.head])
            .context("the change and main have no common history")?;
        let plan = crate::verify_cmd::plan(&c.workdir, fork.trim())?;
        eprintln!("{}", crate::verify_cmd::summary(&plan));
        let cmds = crate::verify_cmd::commands(&c.workdir, &plan);
        if cmds.is_empty() {
            if !plan.tests.is_empty() {
                return Ok(Outcome::Failed(format!(
                    "no runner for the {} selected test file(s)",
                    plan.tests.len()
                )));
            }
            eprintln!("yonk ci: verify: no tests to run");
        }
        let mut failed = Vec::new();
        for cmd in &cmds {
            let line = format!("{} {}", cmd.program, cmd.args.join(" "));
            eprintln!("yonk ci: verify: running `{line}`");
            let status = child(&cmd.program, &c.workdir.join(&cmd.dir))
                .args(&cmd.args)
                .status()
                .with_context(|| format!("starting {} (is it installed?)", cmd.program))?;
            if !status.success() {
                failed.push(format!("`{line}` ({status})"));
            }
        }
        Ok(if failed.is_empty() {
            Outcome::Passed
        } else {
            Outcome::Failed(format!("tests failed: {}", failed.join(", ")))
        })
    }
}

impl Step for VerifyStep<'_> {
    fn run(&mut self, _: &Config, _: &StepConfig) -> Result<Outcome, String> {
        self.verify().map_err(text)
    }
}

/// The base commit's policy on the change: a change can't loosen its own.
struct PolicyStep<'a>(&'a Change);

impl PolicyStep<'_> {
    fn evaluate(&self) -> Result<Outcome> {
        let c = self.0;
        // Unlike `yonk policy check`, a missing file is not "allowed": the
        // config asked for this gate.
        let Some(rules) = crate::policy_cmd::read_at(&c.root, &c.base, POLICY_PATH)? else {
            return Ok(Outcome::Failed(format!(
                "no {POLICY_PATH} on the base commit"
            )));
        };
        let policy = Policy::from_json(&rules)
            .with_context(|| format!("invalid {POLICY_PATH} on the base commit"))?;
        let changes = crate::policy_cmd::branch_changes(&c.root, &c.base, &c.head)?;
        let decision = policy.evaluate(&Request {
            actor: c.actor,
            action: Action::Merge,
            changes: &changes,
        });
        for v in &decision.violations {
            eprintln!("yonk ci: policy: {v}");
        }
        Ok(if decision.is_denied() {
            let found: Vec<String> = decision.violations.iter().map(|v| v.to_string()).collect();
            Outcome::Failed(found.join("; "))
        } else {
            Outcome::Passed
        })
    }
}

impl Step for PolicyStep<'_> {
    fn run(&mut self, _: &Config, _: &StepConfig) -> Result<Outcome, String> {
        self.evaluate().map_err(text)
    }
}

/// A shell command from the config, run on the head commit.
struct RunStep<'a>(&'a Change);

impl Step for RunStep<'_> {
    fn run(&mut self, _: &Config, step: &StepConfig) -> Result<Outcome, String> {
        let c = self.0;
        let Some(command) = &step.command else {
            return Err("missing command".into());
        };
        let status = child("sh", &c.workdir)
            .arg("-c")
            .arg(command)
            .env("YONK_CI_BASE", &c.base)
            .env("YONK_CI_HEAD", &c.head)
            .env("YONK_CI_BRANCH", &c.branch)
            .status()
            .map_err(|e| format!("running `{command}`: {e}"))?;
        Ok(if status.success() {
            Outcome::Passed
        } else {
            Outcome::Failed(format!("`{command}` failed ({status})"))
        })
    }
}

/// Enqueues the change and runs the merge queue until it lands. Passes only
/// if the head commit is on main.
struct QueueStepImpl<'a>(&'a Change);

impl QueueStepImpl<'_> {
    fn land(&self, config: &Config, step: &StepConfig) -> Result<Outcome> {
        let c = self.0;
        // A later gate would run only after the change had landed.
        if let Some(later) = config
            .steps
            .iter()
            .find(|s| s.required && s.line > step.line)
        {
            return Ok(Outcome::Failed(format!(
                "required step `{}` comes after the queue step; move it before the queue",
                later.name
            )));
        }
        let git = Git {
            repo: c.root.clone(),
        };
        let remote = config.remote.as_deref();
        // No reviews: nothing here can read an approval, so a change that a
        // `review` rule matches is sent back, as in a plain `yonk queue run`.
        let actors = Actors::default();
        let mut backend = PolicyBackend::new(queue_backend(&git, config)?, actors.clone());
        let tip = backend.tip()?;
        if is_on(&git, &c.head, &tip) {
            return Ok(Outcome::Passed);
        }
        // Before the change joins: it could only leave again.
        if let Err(pause) = left_out(&state::load(&git, remote)?) {
            return Ok(self.paused(pause.clone()));
        }
        let touches = qgit::touches(&git, &tip, &c.head)?;
        let mut id = 0;
        update(&git, remote, "enqueue (yonk ci)", |s| {
            // Unused in this state: enqueuing replaces an entry with the
            // same id, which must never be someone's PR.
            id = next_id(s);
            s.enqueue(Entry {
                pr: id,
                head: c.head.clone(),
                touches: touches.clone(),
            });
            if c.actor != ActorKind::Agent {
                s.actors.insert(id, c.actor);
            }
        })?;
        eprintln!("yonk ci: queue: queued #{id}");

        // No early return: whatever happened, only main's history says
        // whether the change landed.
        let driven = drive(&git, remote, &mut backend, &actors, id, &c.head);
        let landed = backend.tip().map(|tip| is_on(&git, &c.head, &tip));
        if matches!(landed, Ok(true)) {
            warn_if_checked_out(&git, config);
            return Ok(Outcome::Passed);
        }

        // A later `yonk queue run` must not land a change reported as failed.
        let ours = |e: &Entry| e.pr == id && e.head == c.head;
        let stored = state::load(&git, remote).map(|s| s.state);
        let queued = stored.as_ref().map_or(true, |s| s.entries.iter().any(ours));
        if queued {
            let removed = update(&git, remote, "dequeue (yonk ci)", |s| {
                if s.entries.iter().any(ours) {
                    s.remove(id);
                }
            });
            if let Err(e) = removed {
                eprintln!("yonk ci: warning: #{id} may still be queued: {e:#}");
            }
        }
        let paused = driven?;
        landed?;
        if let Some(pause) = paused {
            return Ok(self.paused(pause));
        }
        let stored = stored?;
        let ejected = stored.log.iter().rev().find_map(|ev| match ev {
            engine::Event::Ejected { pr, reason } if *pr == id => Some(reason.clone()),
            _ => None,
        });
        Ok(Outcome::Failed(match ejected {
            Some(reason) => format!("the change did not land: {reason}"),
            None if queued => {
                format!("the change is still queued after {MAX_QUEUE_STEPS} queue steps")
            }
            None => "the change left the queue without landing".into(),
        }))
    }

    /// The change neither landed nor failed: see the module docs.
    fn paused(&self, pause: Pause) -> Outcome {
        let why = format!(
            "{}; the change is not queued: run this again after `yonk queue resume`",
            describe_pause(&pause)
        );
        *self.0.paused.borrow_mut() = Some(pause);
        Outcome::Failed(why)
    }
}

impl Step for QueueStepImpl<'_> {
    fn run(&mut self, config: &Config, step: &StepConfig) -> Result<Outcome, String> {
        self.land(config, step).map_err(text)
    }
}

/// Run the queue until the entry `id` at `head` has left it. `actors` are
/// those that `backend` judges by. Returns the pause that the entry has to wait
/// for, if the run ended for one.
fn drive(
    git: &Git,
    remote: Option<&str>,
    backend: &mut PolicyBackend<GitBackend<'_>>,
    actors: &Actors,
    id: u64,
    head: &str,
) -> Result<Option<Pause>> {
    for _ in 0..MAX_QUEUE_STEPS {
        let stored = state::load(git, remote)?;
        let mut st = stored.state.clone();
        if !st.entries.iter().any(|e| e.pr == id && e.head == head) {
            break; // ours landed or left; don't drain the rest of the queue
        }
        let left_out = match left_out(&stored) {
            Ok(left_out) => left_out,
            Err(pause) => return Ok(Some(pause.clone())),
        };
        actors.set(&st.actors);
        let mut view = st.clone();
        for (pr, _) in left_out {
            view.remove(pr);
        }
        let outcome = match engine::step(&mut view, backend, MAX_BATCH) {
            Ok(outcome) => outcome,
            // Set during the test: the next round looks at it.
            Err(QueueError::Paused(pause)) => {
                eprintln!("yonk ci: queue: not landed: {}", describe_pause(&pause));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        eprintln!("yonk ci: queue: {}", describe(&outcome));
        // Those left out keep their places.
        engine::apply(&mut st, &outcome);
        match outcome {
            // While the queue drains, ours is one of those left out.
            QueueStep::Idle => return Ok(stored.pause),
            QueueStep::MainMoved => continue,
            _ => {}
        }
        let why = "run (yonk ci)";
        if state::save(git, remote, stored.commit.as_deref(), &st, why).is_err() {
            update(git, remote, why, |s| engine::apply(s, &outcome))?;
        }
    }
    Ok(None)
}

/// Load, change and save the queue, retrying when another process saved in
/// between.
fn update(
    git: &Git,
    remote: Option<&str>,
    why: &str,
    mut change: impl FnMut(&mut engine::State),
) -> Result<()> {
    let mut last = None;
    for _ in 0..5 {
        let stored = state::load(git, remote)?;
        let mut st = stored.state;
        change(&mut st);
        match state::save(git, remote, stored.commit.as_deref(), &st, why) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e.into()),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("saving the queue failed")))
}

/// An id no entry, split or logged event of the queue uses.
fn next_id(state: &engine::State) -> u64 {
    let queued = state.entries.iter().map(|e| e.pr);
    let split = state.splits.iter().flatten().copied();
    let logged = state.log.iter().flat_map(|ev| match ev {
        engine::Event::Landed { prs, .. } => prs.clone(),
        engine::Event::Ejected { pr, .. } => vec![*pr],
    });
    queued
        .chain(split)
        .chain(logged)
        .fold(FIRST_CI_ID, u64::max)
        .saturating_add(1)
}

/// Whether `commit` is `tip` or one of its ancestors.
fn is_on(git: &Git, commit: &str, tip: &str) -> bool {
    git.run(&["merge-base", "--is-ancestor", commit, tip])
        .is_ok()
}

/// Landing moves only the ref: warn when a worktree has main checked out.
fn warn_if_checked_out(git: &Git, config: &Config) {
    if config.remote.is_some() {
        return;
    }
    let branch = format!("branch refs/heads/{}", config.main);
    if git
        .run(&["worktree", "list", "--porcelain"])
        .is_ok_and(|list| list.lines().any(|l| l == branch))
    {
        eprintln!(
            "yonk ci: warning: {} is checked out; that checkout is now behind the branch",
            config.main
        );
    }
}

fn describe(step: &QueueStep) -> String {
    let short = |id: &str| id.get(..10).unwrap_or(id).to_string();
    match step {
        QueueStep::Idle => "queue empty".into(),
        QueueStep::Landed { prs, commit, .. } => {
            let prs: Vec<String> = prs.iter().map(|(p, _)| format!("#{p}")).collect();
            format!("landed {} as {}", prs.join(" "), short(commit))
        }
        QueueStep::Ejected { pr, reason, .. } => format!("ejected #{pr}: {reason}"),
        QueueStep::Split { reason, .. } => format!("batch failed ({reason}); bisecting"),
        QueueStep::MainMoved => "main moved; rebuilding".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_init_template_parses_and_leaves_out_the_fail_closed_steps() {
        let config = Config::parse(TEMPLATE).unwrap();
        let kinds: Vec<&str> = config.steps.iter().map(|s| s.kind.as_str()).collect();
        assert_eq!(kinds, ["claim", "check", "env", "verify"]);
    }
}
