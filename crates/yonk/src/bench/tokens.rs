//! `yonk bench tokens [REPO...]`: what an agent pays, in tokens, to do the
//! same everyday job with git and with Yonk (bead yonk-5ns.5).
//!
//! Six fixed scenarios per repo, each run for real with both tools:
//!
//! 1. `status`: the worktree holds a recent commit's changes, uncommitted
//!    (`git status` against `yonk status`);
//! 2. `log -20`: the last 20 commits (`git log -20` against `yonk log -n 20`);
//! 3. `diff`: that recent commit (`git diff A B` against `yonk diff A..B`);
//! 4. `orient`: the start of a session in the dirty worktree (`git status`,
//!    `git log -5` and `git diff --stat` against `yonk orient`);
//! 5. `conflict read`: find and read a conflicted function after a merge
//!    (`git status` and `git diff` against `yonk conflicts` and
//!    `yonk conflicts <path>`);
//! 6. `conflict resolve`: fix it (the whole resolved file written back and
//!    `git add`, against `yonk resolve <path>::<fn> --with -` and the
//!    function's text on stdin).
//!
//! The recent commit is the newest non-merge commit (from `--commit`, default
//! `HEAD`) that changes a file in a language Yonk parses. Scenarios 1 to 4 run
//! in a temporary detached worktree of the repo at that commit's parent with
//! its diff applied; the repo's own checkout is never touched. The conflict
//! (5 and 6) is a fixed TypeScript file merged in two scratch repos, one with
//! git's own merge and one with Yonk as the merge driver; both sides end with
//! the same resolved file, which the run checks.
//!
//! Tokens are `ceil(bytes / 4)` of everything the agent sends and reads per
//! command: the command line, any payload (stdin or a written file) and the
//! output (stdout and stderr). No tokenizer is vendored, so the method is
//! stated with every result; ratios matter more than absolute counts.
//! Git runs with `--no-pager` and no color; yonk runs with
//! `--output-mode agent`, what an agent harness gets. No network.
//!
//! `--json` prints a `yonk/bench-tokens` document; `--markdown RUN.json`
//! renders `docs/AGENT_TOKENS.md` from one, so the published table always
//! comes from a run. The `agent_tokens_doc` test fails when the doc drifts
//! from `bench/tokens/agent-tokens.json`;
//! `UPDATE_AGENT_TOKENS=1 cargo test -p yonk --bin yonk agent_tokens_doc`
//! rewrites it.
//!
//! Ctrl-C: a handler raises a flag instead of killing the process. Every
//! command checks it before it starts and after it ends and fails with
//! [`Interrupted`] once it is up, so the run unwinds and the drop guards
//! remove the temporary worktree (and `git worktree prune` its admin entry)
//! and the conflict scratch repos. The run then exits with 130.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::Language;

/// `schema` of the `--json` document.
pub const SCHEMA: &str = "yonk/bench-tokens";
/// Version of the `--json` document.
pub const JSON_VERSION: u64 = 1;
/// How tokens are counted, stated in every result.
pub const METHOD: &str = "ceil(bytes / 4) per command: command line + payload + output";

#[derive(Args, Debug, Default)]
pub struct TokensArgs {
    /// Repositories to measure (default: the current directory).
    #[arg(value_name = "REPO")]
    pub repos: Vec<PathBuf>,
    /// Look for the recent commit from this revision (default `HEAD`).
    #[arg(long, value_name = "REV")]
    pub commit: Option<String>,
    /// Print one `yonk/bench-tokens` JSON document.
    #[arg(long)]
    pub json: bool,
    /// Render docs/AGENT_TOKENS.md from a `--json` document instead of running.
    #[arg(long, value_name = "RUN.json", conflicts_with_all = ["repos", "commit", "json"])]
    pub markdown: Option<PathBuf>,
}

pub fn run(args: TokensArgs) -> Result<ExitCode> {
    if let Some(path) = &args.markdown {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let doc: Value = serde_json::from_str(&text)
            .with_context(|| format!("parsing {} as JSON", path.display()))?;
        print!("{}", render_markdown(&doc)?);
        return Ok(ExitCode::SUCCESS);
    }
    let yonk = std::env::current_exe().context("locating the yonk binary")?;
    let repos = if args.repos.is_empty() {
        vec![PathBuf::from(".")]
    } else {
        args.repos.clone()
    };
    let rev = args.commit.as_deref().unwrap_or("HEAD");
    let cancel = super::pool::ctrl_c_flag()?;
    let results = match measure_all(&yonk, &repos, rev, &cancel) {
        // A Ctrl-C after the last measured step (say, during the best-effort
        // remote lookup) still cancels: no partial or mislabelled result.
        Ok(results) if !cancel.load(Ordering::SeqCst) => results,
        Ok(_) => {
            eprintln!("yonk bench tokens: interrupted; temp worktree removed");
            return Ok(ExitCode::from(130));
        }
        Err(e) if e.is::<Interrupted>() || cancel.load(Ordering::SeqCst) => {
            eprintln!("yonk bench tokens: interrupted; temp worktree removed");
            return Ok(ExitCode::from(130));
        }
        Err(e) => return Err(e),
    };
    let mut doc = to_json(&results);
    // Per-session cost (bench/footprint.rs): what each harness loads every session.
    match super::footprint::measure(&yonk, &cancel) {
        Ok(fps) if !cancel.load(Ordering::SeqCst) => {
            doc["per_session"] = super::footprint::to_json(&fps);
        }
        Err(e) if !e.is::<Interrupted>() && !cancel.load(Ordering::SeqCst) => return Err(e),
        _ => {
            eprintln!("yonk bench tokens: interrupted; temp worktree removed");
            return Ok(ExitCode::from(130));
        }
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&doc)?);
    } else {
        print!("{}", render_tables(&doc)?);
    }
    Ok(ExitCode::SUCCESS)
}

/// The conflict scenarios once, then scenarios 1 to 4 on every repo. Every
/// temporary worktree and scratch repo is gone when this returns, also when
/// it fails with [`Interrupted`].
fn measure_all(
    yonk: &Path,
    repos: &[PathBuf],
    rev: &str,
    cancel: &AtomicBool,
) -> Result<Vec<RepoResult>> {
    let conflict = conflict_scenarios(yonk, cancel)?;
    let mut results = Vec::new();
    for repo in repos {
        let mut r = measure_repo(yonk, repo, rev, cancel)
            .with_context(|| format!("measuring {}", repo.display()))?;
        r.scenarios.extend(conflict.iter().cloned());
        results.push(r);
    }
    Ok(results)
}

// ---------- measurement ----------

/// The run was cancelled (Ctrl-C) before or while a command ran.
#[derive(Debug)]
pub struct Interrupted;

impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("interrupted")
    }
}

impl std::error::Error for Interrupted {}

/// One command as the agent sees it.
#[derive(Debug, Clone)]
pub struct Step {
    /// The command line (or `write <path>` for a file the agent writes).
    pub cmd: String,
    /// What the agent sends besides the command line: stdin or file content.
    pub payload: String,
    /// stdout and stderr.
    pub output: String,
}

impl Step {
    pub fn bytes(&self) -> usize {
        self.cmd.len() + self.payload.len() + self.output.len()
    }
    pub fn tokens(&self) -> usize {
        self.bytes().div_ceil(4)
    }
}

/// One scenario: the same job done with git and with yonk.
#[derive(Debug, Clone)]
pub struct Scenario {
    pub name: &'static str,
    pub git: Vec<Step>,
    pub yonk: Vec<Step>,
}

fn sum_tokens(steps: &[Step]) -> usize {
    steps.iter().map(Step::tokens).sum()
}

fn sum_bytes(steps: &[Step]) -> usize {
    steps.iter().map(Step::bytes).sum()
}

/// Results for one repo.
#[derive(Debug)]
pub struct RepoResult {
    pub repo: String,
    pub commit: String,
    pub scenarios: Vec<Scenario>,
}

/// Runs commands in one directory with a clean, deterministic environment.
struct Runner<'a> {
    dir: &'a Path,
    yonk: &'a Path,
    /// Raised by Ctrl-C: no command starts, and none counts, once it is up.
    cancel: &'a AtomicBool,
}

impl Runner<'_> {
    fn command(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.current_dir(self.dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_AUTHOR_NAME", "Bench")
            .env("GIT_AUTHOR_EMAIL", "bench@example.com")
            .env("GIT_COMMITTER_NAME", "Bench")
            .env("GIT_COMMITTER_EMAIL", "bench@example.com")
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .env("NO_COLOR", "1")
            .env("GIT_PAGER", "cat")
            .env("PAGER", "cat");
        c
    }

    /// Runs and returns (exit code, stdout + stderr).
    /// Fails with [`Interrupted`] once the cancel flag is up.
    fn exec(&self, program: &Path, args: &[&str], stdin: &str) -> Result<(i32, String)> {
        self.check_cancel()?;
        let mut child = self
            .command(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("running {}", program.display()))?;
        if let Some(mut s) = child.stdin.take() {
            // A command that never reads stdin may close it early.
            let _ = s.write_all(stdin.as_bytes());
        }
        let out = child.wait_with_output()?;
        // A child that ran across Ctrl-C may have been killed by the same
        // signal; its output means nothing.
        self.check_cancel()?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        Ok((out.status.code().unwrap_or(-1), text))
    }

    fn check_cancel(&self) -> Result<()> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(Interrupted.into());
        }
        Ok(())
    }

    /// A git command that must succeed; returns stdout + stderr.
    fn git(&self, args: &[&str]) -> Result<String> {
        let mut full = vec![
            "--no-pager",
            "-c",
            "color.ui=never",
            "-c",
            "commit.gpgsign=false",
        ];
        full.extend_from_slice(args);
        let (code, out) = self.exec(Path::new("git"), &full, "")?;
        if code != 0 {
            bail!("git {} exited {code}: {}", args.join(" "), out.trim());
        }
        Ok(out)
    }

    /// A measured git step (`git <args>` as the agent types it).
    fn git_step(&self, args: &[&str]) -> Result<Step> {
        Ok(Step {
            cmd: format!("git {}", args.join(" ")),
            payload: String::new(),
            output: self.git(args)?,
        })
    }

    /// A measured yonk step; `ok` lists the exit codes that count as success.
    fn yonk_step(&self, args: &[&str], stdin: &str, ok: &[i32]) -> Result<Step> {
        let mut full = vec!["--output-mode", "agent"];
        full.extend_from_slice(args);
        let (code, out) = self.exec(self.yonk, &full, stdin)?;
        if !ok.contains(&code) {
            bail!("yonk {} exited {code}: {}", args.join(" "), out.trim());
        }
        Ok(Step {
            cmd: format!("yonk {}", args.join(" ")),
            payload: stdin.to_string(),
            output: out,
        })
    }
}

/// A temporary detached worktree, removed on drop.
struct Worktree<'a> {
    repo: &'a Path,
    path: PathBuf,
}

impl Drop for Worktree<'_> {
    fn drop(&mut self) {
        let _ = Command::new("git")
            .current_dir(self.repo)
            .args(["worktree", "remove", "--force"])
            .arg(&self.path)
            .output();
        let _ = std::fs::remove_dir_all(&self.path);
        let _ = Command::new("git")
            .current_dir(self.repo)
            .args(["worktree", "prune"])
            .output();
    }
}

fn scratch_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "yonk-bench-tokens-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// `owner/name` from the `origin` remote, else the directory's name.
fn repo_label(r: &Runner) -> String {
    if let Ok(url) = r.git(&["remote", "get-url", "origin"]) {
        if let Some(label) = remote_label(url.trim()) {
            return label;
        }
    }
    r.dir
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "repo".to_string())
}

/// `owner/name` of a hosted remote URL (`https://host/owner/name.git`,
/// `git@host:owner/name`); `None` for a local path.
fn remote_label(url: &str) -> Option<String> {
    let rest = if let Some((_, rest)) = url.split_once("://") {
        rest.split_once('/')?.1
    } else {
        let (host, rest) = url.split_once(':')?;
        if host.contains('/') {
            return None;
        }
        rest
    };
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.rsplit('/');
    let name = parts.next().filter(|s| !s.is_empty())?;
    let owner = parts.next().filter(|s| !s.is_empty() && *s != "..")?;
    Some(format!("{owner}/{name}"))
}

/// The newest non-merge commit from `rev` that has a parent and changes a
/// file in a language Yonk parses.
fn recent_commit(r: &Runner, rev: &str) -> Result<String> {
    let log = r.git(&[
        "log",
        "--no-merges",
        "--format=%x01%H %P",
        "--name-only",
        "-n",
        "500",
        "--end-of-options",
        rev,
        "--",
    ])?;
    let mut current: Option<(&str, bool)> = None;
    for line in log.lines() {
        if let Some(rest) = line.strip_prefix('\u{1}') {
            let mut it = rest.split(' ');
            let hash = it.next().unwrap_or_default();
            let has_parent = it.next().is_some_and(|p| !p.is_empty());
            current = Some((hash, has_parent));
        } else if let Some((hash, true)) = current {
            if !line.is_empty() && Language::from_path(Path::new(line)).is_some() {
                return Ok(hash.to_string());
            }
        }
    }
    bail!("no commit in the last 500 from {rev} changes a file Yonk parses")
}

/// Scenarios 1 to 4 on one repo.
pub fn measure_repo(
    yonk: &Path,
    repo: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<RepoResult> {
    let top = Runner {
        dir: repo,
        yonk,
        cancel,
    };
    let root = PathBuf::from(top.git(&["rev-parse", "--show-toplevel"])?.trim());
    let top = Runner {
        dir: &root,
        yonk,
        cancel,
    };
    let commit = recent_commit(&top, rev)?;
    let short = commit[..12.min(commit.len())].to_string();
    let parent = format!("{short}~1");

    let wt = Worktree {
        repo: &root,
        path: scratch_dir("wt"),
    };
    top.git(&[
        "worktree",
        "add",
        "--quiet",
        "--detach",
        &wt.path.to_string_lossy(),
        &parent,
    ])?;
    let w = Runner {
        dir: &wt.path,
        yonk,
        cancel,
    };
    let patch = w.git(&["diff", "--binary", &parent, &short])?;
    let (code, out) = w.exec(Path::new("git"), &["apply", "--whitespace=nowarn"], &patch)?;
    if code != 0 {
        bail!("applying {short}'s diff to its parent: {}", out.trim());
    }

    let mut scenarios = Vec::new();
    scenarios.push(Scenario {
        name: "status",
        git: vec![w.git_step(&["status"])?],
        yonk: vec![w.yonk_step(&["status"], "", &[0])?],
    });
    scenarios.push(Scenario {
        name: "log -20",
        git: vec![w.git_step(&["log", "-20"])?],
        yonk: vec![w.yonk_step(&["log", "-n", "20"], "", &[0])?],
    });
    let range = format!("{parent}..{short}");
    scenarios.push(Scenario {
        name: "diff of a recent commit",
        git: vec![w.git_step(&["diff", &parent, &short])?],
        yonk: vec![w.yonk_step(&["diff", &range], "", &[0])?],
    });
    scenarios.push(Scenario {
        name: "orient",
        git: vec![
            w.git_step(&["status"])?,
            w.git_step(&["log", "-5"])?,
            w.git_step(&["diff", "--stat"])?,
        ],
        yonk: vec![w.yonk_step(&["orient"], "", &[0])?],
    });
    Ok(RepoResult {
        repo: repo_label(&top),
        commit: short,
        scenarios,
    })
}

// ---------- the conflict scenarios ----------

const CART_PATH: &str = "src/cart.ts";
const CART_ENTITY: &str = "src/cart.ts::total";

const CART_BASE: &str = r#"// Cart totals and receipts.

export interface Item {
  sku: string;
  price: number;
  qty: number;
}

export function subtotal(items: Item[]): number {
  let sum = 0;
  for (const item of items) {
    sum += item.price * item.qty;
  }
  return sum;
}

export function tax(amount: number, rate: number): number {
  return Math.round(amount * rate * 100) / 100;
}

export function total(items: Item[], rate: number): number {
  const base = subtotal(items);
  return base + tax(base, rate);
}

export function receipt(items: Item[], rate: number): string {
  const lines = items.map((i) => `${i.sku} x${i.qty}  ${(i.price * i.qty).toFixed(2)}`);
  lines.push(`total  ${total(items, rate).toFixed(2)}`);
  return lines.join("\n");
}

export function isEmpty(items: Item[]): boolean {
  return items.length === 0;
}

export function countItems(items: Item[]): number {
  return items.reduce((n, i) => n + i.qty, 0);
}
"#;

/// Ours: a discount on `total`.
fn cart_ours() -> String {
    CART_BASE
        .replace(
            "total(items: Item[], rate: number): number",
            "total(items: Item[], rate: number, discount = 0): number",
        )
        .replace(
            "  return base + tax(base, rate);",
            "  return base + tax(base, rate) - discount;",
        )
}

/// Theirs: rounding on the same line of `total`, and an unrelated fix.
fn cart_theirs() -> String {
    CART_BASE
        .replace(
            "  return base + tax(base, rate);",
            "  return Math.round((base + tax(base, rate)) * 100) / 100;",
        )
        .replace(
            "return items.length === 0;",
            "return items.every((i) => i.qty === 0);",
        )
}

/// The whole file once fixed: theirs, with the resolved `total`.
fn cart_resolved() -> String {
    cart_theirs().replace(
        "export function total(items: Item[], rate: number): number {
  const base = subtotal(items);
  return Math.round((base + tax(base, rate)) * 100) / 100;
}
",
        TOTAL_RESOLVED,
    )
}

/// The fix the agent writes: both changes kept.
const TOTAL_RESOLVED: &str =
    "export function total(items: Item[], rate: number, discount = 0): number {
  const base = subtotal(items);
  return Math.round((base + tax(base, rate) - discount) * 100) / 100;
}
";

/// A scratch repo with `main` (ours) and `other` (theirs) merged into a
/// conflict; with `driver`, Yonk is the merge driver for `*.ts`.
fn conflicted_repo(yonk: &Path, dir: &Path, driver: bool, cancel: &AtomicBool) -> Result<()> {
    std::fs::create_dir_all(dir.join("src"))?;
    let r = Runner { dir, yonk, cancel };
    r.git(&["init", "-q", "-b", "main"])?;
    if driver {
        let cmd = format!(
            "'{}' merge --marker-size %L %O %A %B %P",
            yonk.display().to_string().replace('\'', "'\\''")
        );
        r.git(&["config", "merge.yonk.driver", &cmd])?;
        std::fs::write(dir.join(".git/info/attributes"), "*.ts merge=yonk\n")?;
    }
    let write = |text: &str| std::fs::write(dir.join(CART_PATH), text);
    write(CART_BASE)?;
    r.git(&["add", "-A"])?;
    r.git(&["commit", "-q", "-m", "cart: totals and receipts"])?;
    r.git(&["checkout", "-q", "-b", "other"])?;
    write(&cart_theirs())?;
    r.git(&["commit", "-q", "-am", "cart: round totals to cents"])?;
    r.git(&["checkout", "-q", "main"])?;
    write(&cart_ours())?;
    r.git(&["commit", "-q", "-am", "cart: discounts"])?;
    let (code, out) = r.exec(Path::new("git"), &["merge", "-q", "other"], "")?;
    if code == 0 {
        bail!("the fixture merge did not conflict: {}", out.trim());
    }
    Ok(())
}

/// Files git still lists as unmerged.
fn unmerged(r: &Runner) -> Result<String> {
    r.git(&["diff", "--name-only", "--diff-filter=U"])
}

/// Scenarios 5 and 6, the same for every repo.
pub fn conflict_scenarios(yonk: &Path, cancel: &AtomicBool) -> Result<Vec<Scenario>> {
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let base = Cleanup(scratch_dir("conflict"));
    let ydir = base.0.join("yonk");
    let gdir = base.0.join("git");

    // Yonk first: its resolved file is what the git side writes back.
    conflicted_repo(yonk, &ydir, true, cancel).context("building the Yonk conflict")?;
    let y = Runner {
        dir: &ydir,
        yonk,
        cancel,
    };
    let y_read = vec![
        y.yonk_step(&["conflicts"], "", &[0])?,
        y.yonk_step(&["conflicts", CART_PATH], "", &[0])?,
    ];
    let y_fix = vec![y.yonk_step(
        &["resolve", CART_ENTITY, "--with", "-"],
        TOTAL_RESOLVED,
        &[0],
    )?];
    let resolved = std::fs::read_to_string(ydir.join(CART_PATH))?;
    let want = cart_resolved();
    if resolved != want {
        bail!("yonk resolve left\n{resolved}\ninstead of\n{want}");
    }
    if !unmerged(&y)?.trim().is_empty() {
        bail!("yonk resolve left {CART_PATH} unmerged");
    }

    conflicted_repo(yonk, &gdir, false, cancel).context("building the git conflict")?;
    let g = Runner {
        dir: &gdir,
        yonk,
        cancel,
    };
    let g_read = vec![g.git_step(&["status"])?, g.git_step(&["diff"])?];
    std::fs::write(gdir.join(CART_PATH), &resolved)?;
    let write = Step {
        cmd: format!("write {CART_PATH}"),
        payload: resolved.clone(),
        output: String::new(),
    };
    let g_fix = vec![write, g.git_step(&["add", CART_PATH])?];
    if !unmerged(&g)?.trim().is_empty() {
        bail!("git add left {CART_PATH} unmerged");
    }

    Ok(vec![
        Scenario {
            name: "conflict read",
            git: g_read,
            yonk: y_read,
        },
        Scenario {
            name: "conflict resolve",
            git: g_fix,
            yonk: y_fix,
        },
    ])
}

// ---------- output ----------

fn side_json(steps: &[Step]) -> Value {
    json!({
        "commands": steps.iter().map(|s| s.cmd.clone()).collect::<Vec<_>>(),
        "bytes": sum_bytes(steps),
        "tokens": sum_tokens(steps),
    })
}

pub fn to_json(results: &[RepoResult]) -> Value {
    json!({
        "schema": SCHEMA,
        "schema_version": JSON_VERSION,
        "yonk_version": env!("CARGO_PKG_VERSION"),
        "method": METHOD,
        "repos": results.iter().map(|r| json!({
            "repo": r.repo,
            "commit": r.commit,
            "scenarios": r.scenarios.iter().map(|s| json!({
                "name": s.name,
                "git": side_json(&s.git),
                "yonk": side_json(&s.yonk),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// One table row read back from JSON.
struct Row {
    name: String,
    git_cmds: Vec<String>,
    git: u64,
    yonk_cmds: Vec<String>,
    yonk: u64,
}

fn rows(repo: &Value) -> Result<Vec<Row>> {
    let list = repo["scenarios"]
        .as_array()
        .context("`scenarios` is not a list")?;
    list.iter()
        .map(|s| {
            let cmds = |side: &str| -> Vec<String> {
                s[side]["commands"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| c.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let toks = |side: &str| s[side]["tokens"].as_u64();
            Ok(Row {
                name: s["name"]
                    .as_str()
                    .context("scenario without a name")?
                    .to_string(),
                git_cmds: cmds("git"),
                git: toks("git").context("scenario without git tokens")?,
                yonk_cmds: cmds("yonk"),
                yonk: toks("yonk").context("scenario without yonk tokens")?,
            })
        })
        .collect()
}

fn saved(git: u64, yonk: u64) -> String {
    if git == 0 {
        return "n/a".to_string();
    }
    let pct = (git as f64 - yonk as f64) * 100.0 / git as f64;
    format!("{pct:.0}%")
}

fn check_schema(doc: &Value) -> Result<&Vec<Value>> {
    if doc["schema"].as_str() != Some(SCHEMA) {
        bail!("not a {SCHEMA} document");
    }
    doc["repos"].as_array().context("`repos` is not a list")
}

fn code_list(cmds: &[String]) -> String {
    cmds.iter()
        .map(|c| format!("`{}`", c.replace('|', "\\|")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The plain report: one table per repo.
fn render_tables(doc: &Value) -> Result<String> {
    let mut out = String::new();
    for repo in check_schema(doc)? {
        writeln!(
            out,
            "{} at {}  (tokens: {METHOD})",
            repo["repo"].as_str().unwrap_or("?"),
            repo["commit"].as_str().unwrap_or("?")
        )?;
        writeln!(
            out,
            "  {:<24} {:>8} {:>8} {:>6}",
            "scenario", "git", "yonk", "saved"
        )?;
        let (mut tg, mut ty) = (0, 0);
        for r in rows(repo)? {
            tg += r.git;
            ty += r.yonk;
            writeln!(
                out,
                "  {:<24} {:>8} {:>8} {:>6}",
                r.name,
                r.git,
                r.yonk,
                saved(r.git, r.yonk)
            )?;
        }
        writeln!(
            out,
            "  {:<24} {:>8} {:>8} {:>6}",
            "total",
            tg,
            ty,
            saved(tg, ty)
        )?;
    }
    if !doc["per_session"].is_null() {
        out.push_str(&super::footprint::render_text(&doc["per_session"])?);
    }
    Ok(out)
}

/// docs/AGENT_TOKENS.md.
pub fn render_markdown(doc: &Value) -> Result<String> {
    let repos = check_schema(doc)?;
    let mut out = String::new();
    out.push_str(
        "<!-- Generated by `yonk bench tokens --markdown bench/tokens/agent-tokens.json`. Do not edit: \
         rerun bench/tokens/agent.sh, or `UPDATE_AGENT_TOKENS=1 cargo test -p yonk --bin yonk agent_tokens_doc`. -->\n\n",
    );
    out.push_str("# Agent tokens: git against Yonk\n\n");
    out.push_str(
        "What an AI coding agent pays, in tokens, to do the same everyday job with git \
         and with Yonk, measured by `yonk bench tokens` on real repositories. \
         Anyone can rerun it: `bash bench/tokens/agent.sh` (clones the repos at the \
         commits pinned in that script, then runs offline; each section below names the \
         recent commit measured).\n\n",
    );
    out.push_str(
        "A negative saving is a real result, not noise: it marks a view of Yonk's that \
         costs more than git's and is a bug to fix.\n\n",
    );
    out.push_str("## Method\n\n");
    writeln!(
        out,
        "- Tokens: {METHOD}. No tokenizer is vendored, so treat the ratios, not the \
         absolute counts, as the result."
    )?;
    out.push_str(
        "- Git runs with `--no-pager` and no color; Yonk runs with `--output-mode agent`, \
         the output an agent harness gets.\n\
         - `status`, `log -20`, `diff` and `orient` run in a temporary worktree at the \
         parent of the repo's newest non-merge commit that changes TypeScript, \
         JavaScript, Python, Go or another language Yonk parses, with that commit's \
         changes applied and uncommitted. `diff` compares that commit with its parent.\n\
         - `orient`, the start of a session, is `git status`, `git log -5` and \
         `git diff --stat` for git (no full diff, which favours git) against `yonk orient`.\n\
         - `yonk diff` lists the changed entities with their +/- line counts; reading one \
         entity's text is a further `yonk diff --entity`, not counted here.\n\
         - The conflict is a fixed TypeScript file (`src/cart.ts`, 7 top-level entities) where both \
         branches change the same line of `total`, merged with git and with Yonk as the \
         merge driver. Reading it is `git status` and `git diff` against `yonk conflicts` \
         and `yonk conflicts src/cart.ts`. Resolving it is writing the whole resolved \
         file and `git add` against `yonk resolve src/cart.ts::total --with -` with the \
         function on stdin. Both must end with the same expected file, both branches' changes kept; the run checks it.\n\n",
    );
    writeln!(
        out,
        "Yonk version: {}.\n",
        doc["yonk_version"].as_str().unwrap_or("?")
    )?;
    let (mut all_g, mut all_y) = (0, 0);
    for repo in repos {
        writeln!(
            out,
            "## {} (commit `{}`)\n",
            repo["repo"].as_str().unwrap_or("?"),
            repo["commit"].as_str().unwrap_or("?")
        )?;
        out.push_str("| Scenario | git | git tokens | Yonk | Yonk tokens | Saved |\n");
        out.push_str("|---|---|---:|---|---:|---:|\n");
        let (mut tg, mut ty) = (0, 0);
        for r in rows(repo)? {
            tg += r.git;
            ty += r.yonk;
            writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} |",
                r.name,
                code_list(&r.git_cmds),
                r.git,
                code_list(&r.yonk_cmds),
                r.yonk,
                saved(r.git, r.yonk)
            )?;
        }
        writeln!(
            out,
            "| **total** | | **{tg}** | | **{ty}** | **{}** |\n",
            saved(tg, ty)
        )?;
        all_g += tg;
        all_y += ty;
    }
    if repos.len() > 1 {
        writeln!(
            out,
            "## All repositories\n\nGit: {all_g} tokens. Yonk: {all_y} tokens. Saved: {}.",
            saved(all_g, all_y)
        )?;
    }
    if !doc["per_session"].is_null() {
        while out.ends_with('\n') {
            out.pop();
        }
        out.push_str("\n\n");
        out.push_str(&super::footprint::render_markdown(&doc["per_session"])?);
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(cmd: &str, payload: &str, output: &str) -> Step {
        Step {
            cmd: cmd.into(),
            payload: payload.into(),
            output: output.into(),
        }
    }

    #[test]
    fn a_raised_cancel_flag_stops_commands_and_cleans_the_scratch_repos() {
        let cancel = AtomicBool::new(true);
        let yonk = Path::new("yonk");
        let r = Runner {
            dir: Path::new("."),
            yonk,
            cancel: &cancel,
        };
        let err = r.git(&["--version"]).unwrap_err();
        assert!(err.is::<Interrupted>(), "{err:#}");

        // Through `.context(...)` too, which is how `run` sees it.
        let err = conflict_scenarios(yonk, &cancel).unwrap_err();
        assert!(err.is::<Interrupted>(), "{err:#}");
        let left: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| {
                n.starts_with(&format!(
                    "yonk-bench-tokens-conflict-{}-",
                    std::process::id()
                ))
            })
            .collect();
        assert!(left.is_empty(), "scratch repos left behind: {left:?}");
    }

    #[test]
    fn tokens_are_bytes_over_four_rounded_up() {
        for (cmd, payload, output, tokens) in [
            ("", "", "", 0),
            ("git", "", "", 1),
            ("git status", "", "", 3),
            ("ab", "cd", "efgh", 2),
            ("ab", "cd", "efghi", 3),
        ] {
            assert_eq!(step(cmd, payload, output).tokens(), tokens, "{cmd:?}");
        }
    }

    #[test]
    fn remote_labels_are_owner_and_name() {
        for (url, want) in [
            ("https://github.com/pallets/flask", Some("pallets/flask")),
            (
                "https://github.com/pallets/flask.git/",
                Some("pallets/flask"),
            ),
            ("git@github.com:nestjs/nest.git", Some("nestjs/nest")),
            ("ssh://git@host/a/b/c.git", Some("b/c")),
            ("../local-remote", None),
            ("/srv/repos/app.git", None),
            ("https://example.com", None),
        ] {
            assert_eq!(remote_label(url).as_deref(), want, "{url}");
        }
    }

    #[test]
    fn the_resolved_cart_keeps_both_branches() {
        let want = cart_resolved();
        assert!(want.contains(TOTAL_RESOLVED));
        assert!(want.contains("items.every((i) => i.qty === 0)"));
        assert_ne!(want, cart_theirs());
    }

    #[test]
    fn saved_is_a_rounded_percentage() {
        assert_eq!(saved(100, 25), "75%");
        assert_eq!(saved(3, 2), "33%");
        assert_eq!(saved(10, 20), "-100%");
        assert_eq!(saved(0, 5), "n/a");
    }

    #[test]
    fn markdown_refuses_other_documents() {
        assert!(render_markdown(&json!({"schema": "yonk/bench"})).is_err());
    }

    #[test]
    fn json_round_trips_into_the_tables() {
        let doc = to_json(&[RepoResult {
            repo: "acme/app".into(),
            commit: "abc123".into(),
            scenarios: vec![Scenario {
                name: "status",
                git: vec![step("git status", "", &"x".repeat(396))],
                yonk: vec![step("yonk status", "", &"y".repeat(89))],
            }],
        }]);
        assert_eq!(doc["repos"][0]["scenarios"][0]["git"]["tokens"], 102);
        assert_eq!(doc["repos"][0]["scenarios"][0]["yonk"]["tokens"], 25);
        let md = render_markdown(&doc).unwrap();
        assert!(
            md.contains("| status | `git status` | 102 | `yonk status` | 25 | 75% |"),
            "{md}"
        );
        assert!(md.contains("## acme/app (commit `abc123`)"), "{md}");
        let txt = render_tables(&doc).unwrap();
        assert!(txt.contains("total"), "{txt}");
    }

    /// docs/AGENT_TOKENS.md is generated from bench/tokens/agent-tokens.json,
    /// never hand-edited. `UPDATE_AGENT_TOKENS=1` rewrites it.
    #[test]
    fn agent_tokens_doc_matches_its_run() {
        let root = crate::test_support::manifest_dir().join("../..");
        let run = std::fs::read_to_string(root.join("bench/tokens/agent-tokens.json")).unwrap();
        let doc: Value = serde_json::from_str(&run).unwrap();
        let want = render_markdown(&doc).unwrap();
        let path = root.join("docs/AGENT_TOKENS.md");
        if std::env::var_os("UPDATE_AGENT_TOKENS").is_some() {
            std::fs::write(&path, &want).unwrap();
        }
        let have = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            have == want,
            "docs/AGENT_TOKENS.md drifted from bench/tokens/agent-tokens.json; run \
             `UPDATE_AGENT_TOKENS=1 cargo test -p yonk --bin yonk agent_tokens_doc`"
        );
    }
}
