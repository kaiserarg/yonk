//! `yonk headsup`: send and receive heads-up notes between the agents
//! working in a repo's worktrees and branches (bead yonk-dff.28.4, epic
//! yonk-dff.28). The work is in `yonk_core::headsup`; this module is the
//! command line around it.
//!
//! - `yonk headsup scan [paths...]` runs the heads-up scan for this worktree
//!   ([`scan::scan`]) and queues its notes ([`Queue::enqueue`]), then prints
//!   one `N note(s) for <agent>` line per agent that got new notes.
//! - `yonk headsup` prints this agent's pending notes, one line per change
//!   with its first call site, then its other call sites, and marks them
//!   delivered. `--peek` leaves them pending; `--json` prints a
//!   `yonk/headsup` document. Nothing pending: no output, exit 0. Under the
//!   global `--budget`, only whole changes that fit are printed and marked;
//!   the rest stay pending for the next call (the generic pager would mark
//!   every note delivered and print only a page of them).
//! - `yonk headsup --impact <path>::<entity>`: before changing a contract,
//!   the other worktrees and branches whose own code (what they added or
//!   changed since the default branch) uses it. The reverse of the scan:
//!   each target's changed files are probed with the same reference rules
//!   `yonk refactor rename` uses ([`refactor::apply_to_file`]), so only
//!   real references count (imports followed, local shadows ignored).
//!   Top-level functions only.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use yonk_core::claims::{self, Board};
use yonk_core::headsup::queue::{Note, Queue};
use yonk_core::headsup::scan::{self, ScanOptions};
use yonk_core::parse::parse_entities;
use yonk_core::refactor::{self, Op};
use yonk_core::{EntityKind, Language};

use crate::gitread;

/// Version of the `yonk/headsup` documents' own fields.
const DOC_VERSION: u32 = 1;
/// Placeholder name the impact probe renames the entity to.
const PROBE: &str = "__yonk_headsup_probe__";
/// Name of code outside any entity.
const TOP_LEVEL: &str = "(top level)";
/// Bytes kept free under `--budget` for the "more pending" line.
const MORE_LINE_RESERVE: u64 = 80;

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct HeadsupArgs {
    #[command(subcommand)]
    pub cmd: Option<HeadsupCmd>,
    /// Print the pending notes without marking them delivered.
    #[arg(long, conflicts_with = "impact")]
    pub peek: bool,
    /// Before changing a contract: list the other worktrees and branches
    /// whose own code uses `<path>::<function>`.
    #[arg(long, value_name = "PATH::ENTITY")]
    pub impact: Option<String>,
    /// Print a `yonk/headsup` JSON document (with --impact, its impact shape).
    #[arg(long)]
    pub json: bool,
    /// Agent id whose notes to print (default: $YONK_AGENT_ID, else
    /// $YONK_AGENT, else the worktree's `yonk.agent` setting, else the
    /// worktree path).
    #[arg(long)]
    pub agent: Option<String>,
    /// Set by the global `--dry-run`: print like `--peek`.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

#[derive(Subcommand, Debug)]
pub enum HeadsupCmd {
    /// Find the other worktrees and branches whose code uses a function this
    /// worktree changed the contract of, and queue a note for each of their
    /// agents; prints how many notes went to which agent.
    Scan(ScanArgs),
}

#[derive(Args, Debug)]
pub struct ScanArgs {
    /// Only report changes in these files (default: every changed file).
    pub paths: Vec<String>,
    /// Print a `yonk/headsup-scan` JSON document.
    #[arg(long)]
    pub json: bool,
    /// This agent's id, the sender of the notes (default as for `yonk
    /// headsup`).
    #[arg(long)]
    pub agent: Option<String>,
    /// The default branch (default: origin/HEAD's branch, else main, else
    /// master).
    #[arg(long, value_name = "BRANCH")]
    pub default_branch: Option<String>,
    /// Set by the global `--dry-run`: report, queue nothing.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

pub fn run(args: HeadsupArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let repo = Repo::open(&cwd)?;
    match args.cmd {
        Some(HeadsupCmd::Scan(s)) => run_scan(&repo, &cwd, s),
        None => match &args.impact {
            Some(target) => run_impact(&repo, &cwd, target, args.json),
            None => run_receive(&repo, &args),
        },
    }
}

/// The worktree the command runs in.
struct Repo {
    /// Absolute top-level directory.
    top: PathBuf,
    /// Absolute common git dir (shared by every worktree).
    common: PathBuf,
}

impl Repo {
    fn open(cwd: &Path) -> Result<Self> {
        let top = gitread::git(cwd, &["rev-parse", "--show-toplevel"])
            .context("not inside a git repository")?;
        let top = PathBuf::from(top.trim());
        let common = gitread::git(
            &top,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .or_else(|_| gitread::git(&top, &["rev-parse", "--git-common-dir"]))?;
        let common = top.join(common.trim());
        Ok(Repo { top, common })
    }

    fn queue(&self) -> Queue {
        Queue::for_git_dir(&self.common)
    }

    /// The agent id: `flag`, `$YONK_AGENT_ID`, `$YONK_AGENT` (each if
    /// non-empty), this worktree's `yonk.agent` (as the scan reads it for
    /// other worktrees), else the worktree path.
    fn agent(&self, flag: Option<String>) -> String {
        flag.filter(|a| !a.is_empty())
            .or_else(crate::claim_board::env_agent)
            .or_else(|| worktree_agent(&self.top))
            .unwrap_or_else(|| self.top.to_string_lossy().into_owned())
    }
}

/// `yonk.agent` from the worktree's own `config.worktree`, if set.
fn worktree_agent(top: &Path) -> Option<String> {
    let file = gitread::git(
        top,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "config.worktree",
        ],
    )
    .ok()?;
    let file = top.join(file.trim());
    if !file.is_file() {
        return None;
    }
    let file = file.to_str()?;
    let agent = gitread::git(top, &["config", "--file", file, "--get", "yonk.agent"]).ok()?;
    let agent = agent.trim();
    (!agent.is_empty()).then(|| agent.to_string())
}

fn now() -> u64 {
    claims::now_secs()
}

// ---------------------------------------------------------------------------
// `yonk headsup scan`

fn run_scan(repo: &Repo, cwd: &Path, args: ScanArgs) -> Result<ExitCode> {
    let agent = repo.agent(args.agent.clone());
    let opts = ScanOptions {
        repo: repo.top.clone(),
        agent: agent.clone(),
        now: now(),
        default_branch: args.default_branch.clone(),
    };
    let mut report = scan::scan(&opts)?;
    let incoming = match scan::scan_incoming(&opts) {
        Ok(r) => {
            report.warnings.extend(r.warnings);
            r.notes
        }
        Err(e) => {
            report.warnings.push(format!("incoming scan: {e}"));
            Vec::new()
        }
    };
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }
    let only: Vec<String> = args
        .paths
        .iter()
        .map(|p| repo_relative(cwd, &repo.top, p))
        .collect();
    let keep = |n: &Note| only.is_empty() || only.iter().any(|p| in_path(&n.change.entity, p));
    let mut by_agent: BTreeMap<&str, Vec<Note>> = BTreeMap::new();
    for n in report
        .notes
        .iter()
        .chain(&report.self_notes)
        .filter(|n| keep(n))
    {
        by_agent.entry(&n.to_agent).or_default().push(n.clone());
    }
    let outgoing = by_agent.get(agent.as_str()).map_or(0, Vec::len);
    for note in incoming {
        if only.is_empty() || only.iter().any(|p| in_path(&note.target.entity, p)) {
            by_agent.entry(&agent).or_default().push(note);
        }
    }
    let mut incoming_added = 0;
    let queue = repo.queue();
    let mut sent: Vec<(String, usize, usize)> = Vec::new(); // (agent, added, found)
    for (to, notes) in &by_agent {
        // Keep the queue's atomic added count for each direction, even
        // when a concurrent sender queues the same note.
        let (push, pull) = notes.split_at(if *to == agent { outgoing } else { notes.len() });
        let (pushed, pulled) = if args.dry_run {
            let mut known: HashSet<String> = queue.notes(to)?.into_iter().map(|n| n.id).collect();
            let mut fresh =
                |batch: &[Note]| batch.iter().filter(|n| known.insert(n.id.clone())).count();
            (fresh(push), fresh(pull))
        } else {
            (queue.enqueue(push)?, queue.enqueue(pull)?)
        };
        incoming_added += pulled;
        let added = pushed + pulled;
        sent.push((to.to_string(), added, notes.len()));
    }
    if args.json {
        let doc = json!({
            "version": DOC_VERSION,
            "agent": agent,
            "branch": report.branch,
            "default_branch": report.default_branch,
            "dry_run": args.dry_run,
            "changes": report.changes.iter()
                .filter(|c| only.is_empty() || only.iter().any(|p| path_matches(&c.path, p)))
                .map(|c| serde_json::to_value(c).unwrap_or(Value::Null))
                .collect::<Vec<_>>(),
            "incoming": incoming_added,
            "sent": sent.iter().map(|(a, added, found)| json!({
                "agent": a, "added": added, "found": found, "you": *a == agent,
            })).collect::<Vec<_>>(),
            "warnings": report.warnings,
        });
        crate::json_out::print(&crate::json_out::stamp("headsup-scan", doc));
        return Ok(ExitCode::SUCCESS);
    }
    let verb = if args.dry_run { "would queue" } else { "" };
    for (to, added, _) in sent.iter().filter(|(_, added, _)| *added > 0) {
        let you = if *to == agent { " (you)" } else { "" };
        let s = if *added == 1 { "" } else { "s" };
        if verb.is_empty() {
            println!("{added} note{s} for {to}{you}");
        } else {
            println!("{verb} {added} note{s} for {to}{you}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Whether the `path::entity` string `entity` is in the file or directory `p`.
fn in_path(entity: &str, p: &str) -> bool {
    entity
        .split_once("::")
        .is_some_and(|(path, _)| path_matches(path, p))
}

fn path_matches(path: &str, p: &str) -> bool {
    let p = p.trim_end_matches('/');
    p.is_empty()
        || p == "."
        || path == p
        || path.strip_prefix(p).is_some_and(|r| r.starts_with('/'))
}

/// A path that exists relative to the current directory is made relative to
/// the repo root; anything else is taken as repo-relative already.
fn repo_relative(cwd: &Path, top: &Path, path: &str) -> String {
    let abs = cwd.join(path);
    if let (Ok(abs), Ok(top)) = (abs.canonicalize(), top.canonicalize()) {
        if let Ok(rel) = abs.strip_prefix(&top) {
            return rel.to_string_lossy().replace('\\', "/");
        }
    }
    path.trim_start_matches("./").to_string()
}

// ---------------------------------------------------------------------------
// `yonk headsup`: print (and deliver) my notes

/// Notes about one change, in queue order. [`render`] states the change once,
/// from the first note, so notes that differ in anything it prints (the
/// sender, the entity, the kind, the contract before or after) are apart.
struct Group<'a> {
    notes: Vec<&'a Note>,
}

fn group(pending: &[Note]) -> Vec<Group<'_>> {
    let mut index: HashMap<_, usize> = HashMap::new();
    let mut groups: Vec<Group> = Vec::new();
    for n in pending {
        let c = &n.change;
        let key = (
            sender(n),
            c.entity.as_str(),
            c.kind.as_str(),
            c.before.as_deref(),
            c.after.as_deref(),
        );
        match index.get(&key) {
            Some(&i) => groups[i].notes.push(n),
            None => {
                index.insert(key, groups.len());
                groups.push(Group { notes: vec![n] });
            }
        }
    }
    groups
}

/// Who made the change, as printed: the branch, else the agent.
fn sender(n: &Note) -> &str {
    if n.from_branch.is_empty() {
        &n.from_agent
    } else {
        &n.from_branch
    }
}

/// The lines for one change: what changed and where, then the call sites.
fn render(g: &Group) -> String {
    let Some(first) = g.notes.first() else {
        return String::new();
    };
    let c = &first.change;
    let (path, name) = c.entity.split_once("::").unwrap_or(("", c.entity.as_str()));
    let before = c.before.as_deref().unwrap_or(name);
    let what = match c.kind.as_str() {
        "removed" => format!("removed {before}"),
        "renamed" => format!(
            "renamed {before} -> {}",
            c.after.as_deref().unwrap_or("a new name")
        ),
        _ => format!("changed {before} -> {}", c.after.as_deref().unwrap_or("?")),
    };
    let from = sender(first);
    let at = |n: &Note| match n.target.line {
        Some(l) => format!("{}:{l}", n.target.entity),
        None => n.target.entity.clone(),
    };
    let mut out = format!("{from} {what}");
    if !path.is_empty() {
        out.push_str(&format!(" in {path}"));
    }
    out.push_str(&format!("; you call it at {}\n", at(first)));
    for n in &g.notes[1..] {
        out.push_str(&format!("  also at {}\n", at(n)));
    }
    out
}

/// What one call shows: whole changes, as many as the budget allows.
struct Page<'a> {
    /// One block of output per change shown.
    blocks: Vec<String>,
    /// The notes in `blocks`, the only ones to mark delivered.
    delivered: Vec<&'a Note>,
    /// How many pending notes are left for the next call.
    more: usize,
}

/// The leading changes of `pending` that fit in `budget` bytes, as text or
/// as comma-separated JSON notes.
fn page(pending: &[Note], json: bool, budget: Option<u64>) -> Page<'_> {
    let groups = group(pending);
    let mut blocks: Vec<String> = if json {
        groups
            .iter()
            .map(|g| {
                g.notes
                    .iter()
                    .map(|n| serde_json::to_string(n).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect()
    } else {
        groups.iter().map(render).collect()
    };
    let shown = fit(&blocks, budget);
    blocks.truncate(shown);
    let delivered: Vec<&Note> = groups[..shown]
        .iter()
        .flat_map(|g| g.notes.iter().copied())
        .collect();
    let more = pending.len() - delivered.len();
    Page {
        blocks,
        delivered,
        more,
    }
}

fn run_receive(repo: &Repo, args: &HeadsupArgs) -> Result<ExitCode> {
    let agent = repo.agent(args.agent.clone());
    let queue = repo.queue();
    let pending = queue.pending(&agent)?;
    let budget = budget_from_args(std::env::args_os()).map(|t| t.saturating_mul(4));
    let Page {
        blocks,
        delivered,
        more,
    } = page(&pending, args.json, budget);
    if !(args.peek || args.dry_run) && !delivered.is_empty() {
        let ids: Vec<&str> = delivered.iter().map(|n| n.id.as_str()).collect();
        queue.mark_delivered(&agent, &ids, now())?;
    }
    if args.json {
        let doc = json!({
            "version": DOC_VERSION,
            "agent": agent,
            "delivered": !(args.peek || args.dry_run),
            "notes": delivered.iter()
                .map(|n| serde_json::to_value(n).unwrap_or(Value::Null))
                .collect::<Vec<_>>(),
            "more": more,
        });
        crate::json_out::print(&crate::json_out::stamp("headsup", doc));
        return Ok(ExitCode::SUCCESS);
    }
    for b in &blocks {
        print!("{b}");
    }
    if more > 0 {
        let s = if more == 1 { "" } else { "s" };
        println!("... {more} more note{s} pending; run `yonk headsup` again");
    }
    Ok(ExitCode::SUCCESS)
}

/// How many leading blocks fit in `budget` bytes (all without a budget).
/// At least one block is always shown, so a small budget still makes
/// progress.
fn fit(blocks: &[String], budget: Option<u64>) -> usize {
    let Some(budget) = budget else {
        return blocks.len();
    };
    let room = budget.saturating_sub(MORE_LINE_RESERVE);
    let mut used = 0u64;
    let mut n = 0;
    for b in blocks {
        let len = b.len() as u64 + 1;
        if n > 0 && used.saturating_add(len) > room {
            break;
        }
        used = used.saturating_add(len);
        n += 1;
    }
    n
}

/// The global `--budget <tokens>` from the raw command line. The paging
/// parent hides it from the command, but passes the arguments through.
fn budget_from_args(args: impl IntoIterator<Item = OsString>) -> Option<u64> {
    let mut it = args.into_iter().skip(1);
    let mut budget = None;
    while let Some(a) = it.next() {
        let Some(a) = a.to_str() else { continue };
        if a == "--" {
            break;
        }
        let v = match a.strip_prefix("--budget") {
            Some("") => it.next().and_then(|v| v.into_string().ok()),
            Some(rest) => rest.strip_prefix('=').map(str::to_string),
            None => continue,
        };
        budget = v.and_then(|v| v.parse::<u64>().ok()).filter(|&t| t > 0);
    }
    budget
}

// ---------------------------------------------------------------------------
// `yonk headsup --impact <path>::<entity>`

/// One worktree or branch to look at.
#[derive(Debug, Clone)]
struct Target {
    worktree: Option<PathBuf>,
    /// Short branch name, or `(detached)`.
    branch: String,
    tip: String,
}

/// One use of the entity in a target.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Use {
    path: String,
    entity: String,
    line: u32,
}

fn run_impact(repo: &Repo, cwd: &Path, target: &str, json: bool) -> Result<ExitCode> {
    let Some((path, entity)) = target.rsplit_once("::") else {
        bail!("--impact takes <path>::<entity>, got `{target}`");
    };
    let path = repo_relative(cwd, &repo.top, path);
    if path.is_empty() || entity.is_empty() {
        bail!("--impact takes <path>::<entity>, got `{target}`");
    }
    if Language::from_path(Path::new(&path)).is_none() || !refactor::is_supported_path(&path) {
        bail!("--impact: `{path}` is not in a language heads-ups follow");
    }
    let op = Op::Rename {
        file: path.clone(),
        symbol: entity.to_string(),
        to: PROBE.to_string(),
        via: Vec::new(),
    };
    op.validate()
        .map_err(|e| anyhow::anyhow!("--impact follows top-level functions; `{entity}`: {e}"))?;

    let (targets, default_tip) = targets(repo)?;
    let board_claims = Board::for_git_dir(&repo.common)
        .who(None, now())
        .unwrap_or_default();
    let results: Vec<(Target, Result<Vec<Use>>)> = std::thread::scope(|s| {
        let handles: Vec<_> = targets
            .iter()
            .map(|t| {
                let op = &op;
                let base_ref = default_tip.as_str();
                let path = path.as_str();
                s.spawn(move || target_uses(repo, t, base_ref, op, path, entity))
            })
            .collect();
        targets
            .iter()
            .zip(handles)
            .map(|(t, h)| {
                let r = h
                    .join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("impact thread panicked")));
                (t.clone(), r)
            })
            .collect()
    });
    let mut found: Vec<(Target, String, Vec<Use>)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for (t, r) in results {
        match r {
            Ok(uses) if uses.is_empty() => {}
            Ok(uses) => {
                let agent = board_claims
                    .iter()
                    .find(|c| c.branch == t.branch)
                    .map(|c| c.agent.clone())
                    .or_else(|| t.worktree.as_deref().and_then(worktree_agent))
                    .unwrap_or_else(|| match &t.worktree {
                        Some(w) => w.display().to_string(),
                        None => t.branch.clone(),
                    });
                found.push((t, agent, uses));
            }
            Err(e) => warnings.push(format!("{}: {e:#}", t.branch)),
        }
    }
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    if json {
        let doc = json!({
            "version": DOC_VERSION,
            "entity": format!("{path}::{entity}"),
            "targets": found.iter().map(|(t, agent, uses)| json!({
                "kind": if t.worktree.is_some() { "worktree" } else { "branch" },
                "branch": t.branch,
                "worktree": t.worktree.as_ref().map(|w| w.display().to_string()),
                "agent": agent,
                "uses": uses.iter().map(|u| json!({
                    "entity": format!("{}::{}", u.path, u.entity),
                    "line": u.line,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "warnings": warnings,
        });
        crate::json_out::print(&crate::json_out::stamp("headsup", doc));
        return Ok(ExitCode::SUCCESS);
    }
    for (t, agent, uses) in &found {
        let place = match &t.worktree {
            Some(w) => format!("worktree {}", w.display()),
            None => "branch".to_string(),
        };
        let at: Vec<String> = uses
            .iter()
            .map(|u| format!("{}::{}:{}", u.path, u.entity, u.line))
            .collect();
        println!(
            "{} ({place}, agent {agent}) uses it at {}",
            t.branch,
            at.join(", ")
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// The other worktrees and the local branches with their own commits, and
/// the commit their changes are measured from (the default branch's tip,
/// else this worktree's `HEAD`).
fn targets(repo: &Repo) -> Result<(Vec<Target>, String)> {
    let head = gitread::git(&repo.top, &["rev-parse", "HEAD"])?
        .trim()
        .to_string();
    let (default_name, default_tip) = default_branch(&repo.top).unwrap_or_default();
    let me = repo.top.canonicalize().unwrap_or_else(|_| repo.top.clone());
    let list = gitread::git(&repo.top, &["worktree", "list", "--porcelain"])?;
    let mut out = Vec::new();
    let mut checked_out: HashSet<String> = HashSet::new();
    for block in list.split("\n\n") {
        let mut path = None;
        let mut tip = None;
        let mut branch = None;
        let mut skip = false;
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                tip = Some(h.to_string());
            } else if let Some(b) = line.strip_prefix("branch ") {
                branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            } else if line == "bare" || line.starts_with("prunable") {
                skip = true;
            }
        }
        if let Some(b) = &branch {
            checked_out.insert(b.clone());
        }
        let (Some(path), Some(tip)) = (path, tip) else {
            continue;
        };
        if skip || !path.is_dir() || path.canonicalize().unwrap_or_else(|_| path.clone()) == me {
            continue;
        }
        out.push(Target {
            worktree: Some(path),
            branch: branch.unwrap_or_else(|| "(detached)".to_string()),
            tip,
        });
    }
    let refs = gitread::git(
        &repo.top,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname:short)",
            "refs/heads",
        ],
    )?;
    for line in refs.lines() {
        let Some((tip, name)) = line.split_once(' ') else {
            continue;
        };
        if checked_out.contains(name) || name == default_name || tip == default_tip || tip == head {
            continue;
        }
        out.push(Target {
            worktree: None,
            branch: name.to_string(),
            tip: tip.to_string(),
        });
    }
    let base = if default_tip.is_empty() {
        head
    } else {
        default_tip
    };
    Ok((out, base))
}

/// The default branch's name and tip: origin/HEAD's branch, else `main`,
/// else `master`; a local branch first, else its remote-tracking ref.
fn default_branch(top: &Path) -> Option<(String, String)> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(r) = gitread::git(top, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]) {
        if let Some(n) = r.trim().strip_prefix("refs/remotes/origin/") {
            names.push(n.to_string());
        }
    }
    names.extend(["main".to_string(), "master".to_string()]);
    for n in names {
        for r in [
            format!("refs/heads/{n}"),
            format!("refs/remotes/origin/{n}"),
        ] {
            let spec = format!("{r}^{{commit}}");
            if let Ok(tip) = gitread::git(top, &["rev-parse", "--verify", "--quiet", &spec]) {
                return Some((n, tip.trim().to_string()));
            }
        }
    }
    None
}

/// The uses of the probed entity in the code `t` added or changed since its
/// merge base with `base_ref`.
fn target_uses(
    repo: &Repo,
    t: &Target,
    base_ref: &str,
    op: &Op,
    def_path: &str,
    entity: &str,
) -> Result<Vec<Use>> {
    let base = gitread::git(&repo.top, &["merge-base", &t.tip, base_ref])?
        .trim()
        .to_string();
    let changed = match &t.worktree {
        Some(wt) => {
            let mut s = gitread::git(
                wt,
                &["diff", "--name-only", "-z", "--no-renames", &base, "--"],
            )?;
            s.push('\0');
            s.push_str(&gitread::git(
                wt,
                &["ls-files", "-z", "-o", "--exclude-standard"],
            )?);
            s
        }
        None if base == t.tip => String::new(),
        None => gitread::git(
            &repo.top,
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                &base,
                &t.tip,
                "--",
            ],
        )?,
    };
    let mut paths: Vec<&str> = changed
        .split('\0')
        .filter(|p| !p.is_empty() && !p.contains(['\n', '\r']))
        .filter(|p| refactor::is_supported_path(p))
        .collect();
    paths.sort_unstable();
    paths.dedup();
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    // Tip versions (from disk for a worktree), then base versions.
    let tip_names: Vec<String> = paths.iter().map(|p| format!("{}:{p}", t.tip)).collect();
    let base_names: Vec<String> = paths.iter().map(|p| format!("{base}:{p}")).collect();
    let mut wanted: Vec<&str> = base_names.iter().map(String::as_str).collect();
    if t.worktree.is_none() {
        wanted.extend(tip_names.iter().map(String::as_str));
    }
    let blobs = gitread::cat_blobs(&repo.top, &wanted)?;
    let mut uses = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let tip_src = match &t.worktree {
            Some(wt) => std::fs::read(wt.join(path))
                .ok()
                .and_then(|b| String::from_utf8(b).ok()),
            None => blobs.get(tip_names[i].as_str()).cloned().flatten(),
        };
        let Some(tip_src) = tip_src else { continue };
        if !tip_src.contains(op.symbol()) {
            continue;
        }
        let base_src = blobs.get(base_names[i].as_str()).cloned().flatten();
        uses.extend(file_uses(
            path,
            &tip_src,
            base_src.as_deref(),
            op,
            def_path,
            entity,
        ));
    }
    uses.sort();
    Ok(uses)
}

/// Uses of the probed entity in `src` (the file at `path`), one per using
/// entity at its first line, skipping entities unchanged since `base_src`
/// and the definition itself.
fn file_uses(
    path: &str,
    src: &str,
    base_src: Option<&str>,
    op: &Op,
    def_path: &str,
    entity: &str,
) -> Vec<Use> {
    let Ok(Some(probed)) = refactor::apply_to_file(op, path, src) else {
        return Vec::new();
    };
    let Some(lang) = Language::from_path(Path::new(path)) else {
        return Vec::new();
    };
    let Ok(entities) = parse_entities(lang, src) else {
        return Vec::new();
    };
    let old = base_src.and_then(|b| Some((b, parse_entities(lang, b).ok()?)));
    let old_texts: HashMap<&str, &str> = old
        .as_ref()
        .map(|(b, es)| {
            es.iter()
                .filter(|e| e.kind != EntityKind::Interstitial)
                .filter_map(|e| Some((e.name.as_str(), b.get(e.span.clone())?)))
                .collect()
        })
        .unwrap_or_default();
    let old_lines: HashSet<&str> = base_src
        .map(|b| b.lines().map(str::trim).collect())
        .unwrap_or_default();
    let mut seen: BTreeMap<String, u32> = BTreeMap::new();
    let mut offset = 0usize;
    let mut new_lines = probed.split_inclusive('\n');
    for (i, line) in src.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += line.len();
        let Some(new_line) = new_lines.next() else {
            break;
        };
        if line == new_line {
            continue;
        }
        let col = line
            .bytes()
            .zip(new_line.bytes())
            .position(|(a, b)| a != b)
            .unwrap_or(0);
        let at = start + col;
        let ent = entities
            .iter()
            .filter(|e| e.kind != EntityKind::Interstitial && e.span.contains(&at))
            .min_by_key(|e| e.span.len());
        let (name, text) = match ent {
            Some(e) if e.kind == EntityKind::Import => continue,
            Some(e) => (e.name.clone(), src.get(e.span.clone()).unwrap_or_default()),
            None => {
                if is_import_line(line) {
                    continue;
                }
                (TOP_LEVEL.to_string(), line)
            }
        };
        if path == def_path && covers(&name, entity) {
            continue; // the definition itself
        }
        // Only code the target wrote: new or changed since its base.
        let unchanged = if name == TOP_LEVEL {
            old_lines.contains(text.trim())
        } else {
            old_texts.get(name.as_str()) == Some(&text)
        };
        if unchanged {
            continue;
        }
        let line_no = u32::try_from(i + 1).unwrap_or(u32::MAX);
        seen.entry(name).or_insert(line_no);
    }
    seen.into_iter()
        .map(|(entity, line)| Use {
            path: path.to_string(),
            entity,
            line,
        })
        .collect()
}

/// Whether entity `outer` is `inner` or holds it.
fn covers(outer: &str, inner: &str) -> bool {
    outer == inner
        || inner
            .strip_prefix(outer)
            .is_some_and(|r| r.starts_with('.'))
}

/// An import or re-export line outside any entity (the probe renames the
/// imported name there too; that is not a use).
fn is_import_line(line: &str) -> bool {
    let l = line.trim_start();
    [
        "import ", "import{", "from ", "export {", "export{", "export *",
    ]
    .iter()
    .any(|p| l.starts_with(p))
        || (l.starts_with("const ") && l.contains("require("))
        || l.starts_with('"') // Go import block entry
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn budget_is_read_from_the_raw_command_line() {
        let cases: &[(&[&str], Option<u64>)] = &[
            (&["yonk", "headsup"], None),
            (&["yonk", "headsup", "--budget", "50"], Some(50)),
            (&["yonk", "--budget=9", "headsup"], Some(9)),
            (&["yonk", "headsup", "--budget", "x"], None),
            (&["yonk", "headsup", "--", "--budget", "5"], None),
        ];
        for (args, want) in cases {
            assert_eq!(budget_from_args(os(args)), *want, "{args:?}");
        }
    }

    #[test]
    fn fit_keeps_whole_blocks_and_at_least_one() {
        let blocks: Vec<String> = vec!["a".repeat(100), "b".repeat(100), "c".repeat(100)];
        assert_eq!(fit(&blocks, None), 3);
        assert_eq!(fit(&blocks, Some(1)), 1);
        assert_eq!(fit(&blocks, Some(MORE_LINE_RESERVE + 202)), 2);
        assert_eq!(fit(&blocks, Some(10_000)), 3);
    }

    #[test]
    fn path_filters() {
        let cases = [
            ("src/a.ts::f", "src/a.ts", true),
            ("src/a.ts::f", "src", true),
            ("src/a.ts::f", "src/", true),
            ("src/ab.ts::f", "src/a", false),
            ("lib/a.ts::f", "src", false),
            ("src/a.ts::f", ".", true),
        ];
        for (entity, p, want) in cases {
            assert_eq!(in_path(entity, p), want, "{entity} in {p}");
        }
    }

    #[test]
    fn covers_members() {
        assert!(covers("Cart", "Cart.add"));
        assert!(covers("f", "f"));
        assert!(!covers("Car", "Cart.add"));
    }
}

/// Generated notes, budgets, queue files and path filters against models.
#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };
    use std::cell::Cell;
    use yonk_core::headsup::queue::{Change, NoteTarget};

    type Check = Result<(), TestCaseError>;

    /// 256 cases unless `PROPTEST_CASES` is set, which may also lower it.
    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: if std::env::var_os("PROPTEST_CASES").is_some() {
                env.cases
            } else {
                256
            },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// Runs the property, then checks that each counter reached its minimum.
    /// Minimums are for 256 cases and scale with the case count; a run of
    /// fewer than 128 is too small to judge.
    fn check<S: Strategy>(
        strategy: S,
        reach: &[(&str, &Cell<u32>, u32)],
        test: impl Fn(S::Value) -> Check,
    ) {
        let config = config();
        let cases = config.cases;
        if let Err(e) = TestRunner::new(config).run(&strategy, test) {
            panic!("{e}");
        }
        for (what, seen, min) in reach {
            let seen = seen.get();
            println!("{what}: {seen} in {cases} cases");
            assert!(
                cases < 128 || u64::from(seen) * 256 >= u64::from(*min) * u64::from(cases),
                "{what}: only {seen} in {cases} cases, want {min} per 256"
            );
        }
    }

    fn hit(counter: &Cell<u32>, when: bool) {
        counter.set(counter.get() + u32::from(when));
    }

    const ME: &str = "me";
    const BRANCHES: [&str; 3] = ["feat/a", "größe", ""];
    const AGENTS: [&str; 3] = ["agent-1", "agent-12", "ägent"];
    const ENTITIES: [&str; 4] = [
        "src/a.ts::total",
        "src/ab.ts::total",
        "src/é.ts::größe",
        "bare",
    ];
    const KINDS: [&str; 4] = ["signature", "removed", "renamed", "behavior"];
    const CONTRACTS: [&str; 3] = ["total(a)", "total(a, b)", "größe(数: ü)"];
    const TARGETS: [&str; 6] = [
        "src/x.ts::f",
        "src/x.ts::f1",
        "src/x.ts::é",
        "lib/日本.py::g",
        "x::g",
        "main",
    ];

    /// A branch, its agent and what they changed.
    fn change() -> impl Strategy<Value = (&'static str, &'static str, Change)> {
        let contract = || prop::option::weighted(0.8, prop::sample::select(&CONTRACTS[..]));
        (
            prop::sample::select(&BRANCHES[..]),
            prop::sample::select(&AGENTS[..]),
            prop::sample::select(&ENTITIES[..]),
            prop::sample::select(&KINDS[..]),
            contract(),
            contract(),
        )
            .prop_map(|(branch, agent, entity, kind, before, after)| {
                let change = Change {
                    entity: entity.into(),
                    kind: kind.into(),
                    before: before.map(str::to_string),
                    after: after.map(str::to_string),
                };
                (branch, agent, change)
            })
    }

    /// Pending notes: a few changes, each with several call sites, some of
    /// them with another contract or agent than the change's other notes. A
    /// queue never holds an id twice, so neither do these.
    fn notes() -> impl Strategy<Value = Vec<Note>> {
        let call = (
            any::<prop::sample::Index>(),
            prop::sample::select(&TARGETS[..]),
            prop::option::of(1u32..130),
            prop::option::weighted(0.15, prop::sample::select(&CONTRACTS[..])),
            prop::option::weighted(0.15, prop::sample::select(&AGENTS[..])),
        );
        (
            prop::collection::vec(change(), 1..5),
            prop::collection::vec(call, 0..16),
        )
            .prop_map(|(changes, calls)| {
                let note = |(i, at, line, again, other): (
                    prop::sample::Index,
                    &str,
                    _,
                    Option<&str>,
                    Option<&str>,
                )| {
                    let (branch, agent, change) = i.get(&changes);
                    let mut change = change.clone();
                    if let Some(after) = again {
                        change.after = Some(after.into());
                    }
                    let target = NoteTarget {
                        entity: at.into(),
                        line,
                    };
                    Note::new(ME, other.unwrap_or(agent), branch, change, target, 1)
                };
                unique(calls.into_iter().map(note).collect())
            })
    }

    fn unique(mut notes: Vec<Note>) -> Vec<Note> {
        let mut seen = HashSet::new();
        notes.retain(|n| seen.insert(n.id.clone()));
        notes
    }

    /// Bytes, as [`fit`] takes them.
    fn budget() -> impl Strategy<Value = Option<u64>> {
        prop_oneof![
            1 => Just(None),
            1 => Just(Some(0)),
            1 => Just(Some(1)),
            1 => (79u64..=82).prop_map(Some),
            1 => Just(Some(u64::MAX)),
            6 => (0u64..2000).prop_map(Some),
        ]
    }

    fn ids<'a>(notes: impl IntoIterator<Item = &'a Note>) -> Vec<&'a str> {
        notes.into_iter().map(|n| n.id.as_str()).collect()
    }

    fn sorted(mut ids: Vec<&str>) -> Vec<&str> {
        ids.sort_unstable();
        ids
    }

    fn site(n: &Note) -> String {
        match n.target.line {
            Some(l) => format!("{}:{l}", n.target.entity),
            None => n.target.entity.clone(),
        }
    }

    /// What the reader must learn from `n`, whatever it is grouped with.
    fn headline(n: &Note) -> String {
        let c = &n.change;
        let from = match n.from_branch.as_str() {
            "" => &n.from_agent,
            branch => branch,
        };
        let (place, name) = match c.entity.split_once("::") {
            Some((path, name)) => (format!(" in {path}"), name),
            None => (String::new(), c.entity.as_str()),
        };
        let before = c.before.as_deref().unwrap_or(name);
        let after = c.after.as_deref();
        let what = match c.kind.as_str() {
            "removed" => format!("removed {before}"),
            "renamed" => format!("renamed {before} -> {}", after.unwrap_or("a new name")),
            _ => format!("changed {before} -> {}", after.unwrap_or("?")),
        };
        format!("{from} {what}{place}")
    }

    /// The text has exactly one line per note, in order, with its call site,
    /// and each note's own change is the one its headline states.
    fn check_text(text: &str, notes: &[&Note]) -> Check {
        let lines: Vec<&str> = text.lines().collect();
        prop_assert_eq!(lines.len(), notes.len(), "{}", text);
        let mut current = "";
        for (line, n) in lines.into_iter().zip(notes) {
            let own = headline(n);
            if let Some(at) = line.strip_prefix("  also at ") {
                prop_assert_eq!(at, site(n));
                prop_assert_eq!(current, own, "printed under another change");
            } else {
                prop_assert_eq!(line, format!("{own}; you call it at {}", site(n)));
                current = &line[..own.len()];
            }
        }
        Ok(())
    }

    fn check_json(blocks: &[String], notes: &[&Note]) -> Check {
        let parsed: Vec<Note> = serde_json::from_str(&format!("[{}]", blocks.join(",")))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(parsed.iter().collect::<Vec<_>>(), notes);
        Ok(())
    }

    fn check_fit(blocks: &[String], budget: Option<u64>) -> Result<usize, TestCaseError> {
        let n = fit(blocks, budget);
        prop_assert!(n <= blocks.len());
        let Some(budget) = budget else {
            prop_assert_eq!(n, blocks.len());
            return Ok(n);
        };
        // The first block may break the budget by design: else a small budget
        // would never make progress.
        prop_assert!(n >= 1 || blocks.is_empty());
        let room = budget.saturating_sub(MORE_LINE_RESERVE);
        let size = |n: usize| blocks[..n].iter().map(|b| b.len() as u64 + 1).sum::<u64>();
        prop_assert!(n <= 1 || size(n) <= room, "{} bytes in {}", size(n), room);
        prop_assert!(n == blocks.len() || size(n + 1) > room, "stopped early");
        Ok(n)
    }

    fn check_page(p: &Page, pending: &[Note], json: bool) -> Check {
        prop_assert_eq!(p.more + p.delivered.len(), pending.len());
        prop_assert!(!p.delivered.is_empty() || pending.is_empty(), "no progress");
        if json {
            check_json(&p.blocks, &p.delivered)
        } else {
            check_text(&p.blocks.concat(), &p.delivered)
        }
    }

    #[test]
    fn fit_keeps_leading_blocks_within_the_budget() {
        let (partial, several, over) = (Cell::new(0), Cell::new(0), Cell::new(0));
        let blocks = prop_oneof![
            prop::collection::vec("[aé数\n]{0,120}", 0..10),
            notes().prop_map(|n| group(&n).iter().map(render).collect()),
        ];
        check(
            (blocks, budget()),
            &[
                ("budget leaves blocks", &partial, 35),
                ("budget keeps several, not all", &several, 7),
                ("first block over budget", &over, 27),
            ],
            |(blocks, budget)| {
                let n = check_fit(&blocks, budget)?;
                hit(&partial, n < blocks.len());
                hit(&several, n > 1 && n < blocks.len());
                hit(
                    &over,
                    budget.is_some_and(|b| blocks.first().is_some_and(|f| f.len() as u64 > b)),
                );
                Ok(())
            },
        );
    }

    #[test]
    fn groups_keep_each_note_once_and_render_every_call_site() {
        let (multi, recontracted) = (Cell::new(0), Cell::new(0));
        check(
            notes(),
            &[
                ("groups of several notes", &multi, 170),
                ("one entity changed two ways", &recontracted, 45),
            ],
            |pending| {
                let groups = group(&pending);
                let flat = groups.iter().flat_map(|g| g.notes.iter().copied());
                prop_assert_eq!(sorted(ids(flat)), sorted(ids(&pending)));
                let at = |n: &Note| pending.iter().position(|p| p.id == n.id);
                prop_assert!(groups.iter().all(|g| !g.notes.is_empty()));
                prop_assert!(groups.iter().map(|g| at(g.notes[0])).is_sorted());
                for g in &groups {
                    prop_assert!(g.notes.iter().map(|n| at(n)).is_sorted());
                    check_text(&render(g), &g.notes)?;
                    let first = g.notes[0];
                    for n in &g.notes {
                        prop_assert_eq!(&n.change, &first.change);
                        prop_assert_eq!(sender(n), sender(first));
                    }
                    hit(&multi, g.notes.len() > 1);
                }
                let two_ways = pending.iter().enumerate().any(|(i, a)| {
                    pending[..i].iter().any(|b| {
                        a.from_branch == b.from_branch
                            && a.change.entity == b.change.entity
                            && a.change.kind == b.change.kind
                            && a.change != b.change
                    })
                });
                hit(&recontracted, two_ways);
                Ok(())
            },
        );
    }

    #[test]
    fn only_printed_notes_are_delivered_and_none_is_lost() {
        let (left, rounds_seen) = (Cell::new(0), Cell::new(0));
        check(
            (notes(), any::<bool>(), budget()),
            &[
                ("budget leaves notes pending", &left, 50),
                ("three rounds or more", &rounds_seen, 35),
            ],
            |(all, json, budget)| {
                let mut pending = all.clone();
                let mut printed: Vec<String> = Vec::new();
                let mut rounds = 0;
                while !pending.is_empty() {
                    let p = page(&pending, json, budget);
                    check_page(&p, &pending, json)?;
                    hit(&left, rounds == 0 && p.more > 0);
                    let done: HashSet<String> = p.delivered.iter().map(|n| n.id.clone()).collect();
                    printed.extend(p.delivered.iter().map(|n| n.id.clone()));
                    pending.retain(|n| !done.contains(&n.id));
                    rounds += 1;
                }
                hit(&rounds_seen, rounds > 2);
                let printed = printed.iter().map(String::as_str).collect();
                prop_assert_eq!(sorted(printed), sorted(ids(&all)));
                Ok(())
            },
        );
    }

    /// Shrunk by the properties above: the second note was printed as another
    /// call site of the first one's change, then marked delivered.
    #[test]
    fn notes_that_state_different_changes_are_not_grouped() {
        let note = |agent: &str, branch: &str, after: Option<&str>, at: &str| {
            let change = Change {
                entity: "src/a.ts::total".into(),
                kind: "signature".into(),
                before: Some("total(a)".into()),
                after: after.map(str::to_string),
            };
            let target = NoteTarget {
                entity: at.into(),
                line: None,
            };
            Note::new(ME, agent, branch, change, target, 1)
        };
        // The contract changed again before the first note was delivered.
        let pending = [
            note("a", "feat", Some("total(a, b)"), "x::f"),
            note("a", "feat", Some("total(a, c)"), "x::g"),
            note("a", "feat", Some("total(a, b)"), "x::h"),
        ];
        assert_eq!(
            page(&pending, false, None).blocks,
            [
                "feat changed total(a) -> total(a, b) in src/a.ts; you call it at x::f\n  also at x::h\n",
                "feat changed total(a) -> total(a, c) in src/a.ts; you call it at x::g\n",
            ]
        );
        // Without a branch the agent is the sender.
        let pending = [note("a", "", None, "x::f"), note("b", "", None, "x::g")];
        assert_eq!(
            page(&pending, false, None).blocks,
            [
                "a changed total(a) -> ? in src/a.ts; you call it at x::f\n",
                "b changed total(a) -> ? in src/a.ts; you call it at x::g\n",
            ]
        );
    }

    /// Damage to a queue file: cut it, or insert bytes.
    #[derive(Debug, Clone)]
    enum Damage {
        None,
        Cut(prop::sample::Index),
        Insert(prop::sample::Index, Vec<u8>),
    }

    #[test]
    fn a_damaged_queue_file_loses_no_readable_note() {
        let (damaged, left) = (Cell::new(0), Cell::new(0));
        let garbage = prop_oneof![
            prop::collection::vec(any::<u8>(), 1..12),
            Just(b"\n\xff\xfe{\n".to_vec()),
        ];
        let damage = prop_oneof![
            1 => Just(Damage::None),
            3 => any::<prop::sample::Index>().prop_map(Damage::Cut),
            3 => (any::<prop::sample::Index>(), garbage).prop_map(|(i, g)| Damage::Insert(i, g)),
        ];
        check(
            (notes(), any::<bool>(), budget(), damage),
            &[
                ("damaged file with pending notes", &damaged, 85),
                ("notes left after delivery", &left, 38),
            ],
            |(all, json, budget, damage)| {
                let dir = TempDir::new("headsup-property");
                let queue = Queue::at(dir.path().join("headsup"));
                let fail = |e: &dyn std::fmt::Display| TestCaseError::fail(e.to_string());
                prop_assert_eq!(queue.enqueue(&all).map_err(|e| fail(&e))?, all.len());
                let file = queue.file_for(ME);
                let hurt = !all.is_empty() && !matches!(damage, Damage::None);
                if hurt {
                    let mut bytes = std::fs::read(&file).map_err(|e| fail(&e))?;
                    match damage {
                        Damage::None => {}
                        Damage::Cut(i) => bytes.truncate(i.index(bytes.len())),
                        Damage::Insert(i, g) => {
                            let i = i.index(bytes.len() + 1);
                            bytes.splice(i..i, g);
                        }
                    }
                    std::fs::write(&file, bytes).map_err(|e| fail(&e))?;
                }
                let mut pending = queue.pending(ME).map_err(|e| fail(&e))?;
                if !hurt {
                    prop_assert_eq!(&pending, &all);
                }
                let p = page(&pending, json, budget);
                check_page(&p, &pending, json)?;
                hit(&damaged, hurt && !pending.is_empty());
                hit(&left, p.more > 0);
                let done = ids(p.delivered.iter().copied());
                let marked = queue.mark_delivered(ME, &done, 2).map_err(|e| fail(&e))?;
                prop_assert_eq!(marked, done.len());
                let done: HashSet<String> = done.into_iter().map(str::to_string).collect();
                pending.retain(|n| !done.contains(&n.id));
                prop_assert_eq!(queue.pending(ME).map_err(|e| fail(&e))?, pending);
                Ok(())
            },
        );
    }

    /// `p` names the file `path`, a directory above it, or everything. `..`
    /// is a component like any other, which no path has.
    fn matches_model(path: &str, p: &str) -> bool {
        let mut want: Vec<&str> = p.split('/').collect();
        while want.last() == Some(&"") {
            want.pop();
        }
        let have: Vec<&str> = path.split('/').collect();
        want.is_empty() || want == ["."] || have.starts_with(&want)
    }

    #[test]
    fn path_filters_match_whole_components() {
        const PARTS: [&str; 5] = ["src", "a", "ab", "a.ts", "é"];
        let (yes, no, sibling) = (Cell::new(0), Cell::new(0), Cell::new(0));
        let part = || prop::sample::select(&PARTS[..]);
        let filter_part = prop_oneof![
            8 => part(),
            1 => Just(".."),
            1 => Just("."),
        ];
        let slashes = || prop::sample::select(&["", "/", "//"][..]);
        let case = prop::collection::vec(part(), 1..5).prop_flat_map(move |path| {
            let n = path.len();
            let own = path.clone();
            let p = prop_oneof![
                3 => (prop::collection::vec(filter_part.clone(), 1..4), slashes())
                    .prop_map(|(p, s)| p.join("/") + s),
                // A leading part of the path, maybe cut inside a name.
                4 => (1..=n, 0usize..3, slashes()).prop_map(move |(k, cut, s)| {
                    let mut p = own[..k].join("/");
                    for _ in 0..cut {
                        p.pop();
                    }
                    p + s
                }),
                1 => prop::sample::select(&["", ".", "/", "./"][..]).prop_map(str::to_string),
            ];
            (Just(path.join("/")), p)
        });
        check(
            case,
            &[
                ("filters that match", &yes, 65),
                ("filters that do not", &no, 60),
                ("filters that end inside a name", &sibling, 24),
            ],
            |(path, p)| {
                let want = matches_model(&path, &p);
                prop_assert_eq!(path_matches(&path, &p), want, "{} in {}", path, p);
                prop_assert_eq!(in_path(&format!("{path}::f"), &p), want);
                prop_assert!(!in_path(&path, &p), "no `::`, so no path");
                hit(&yes, want);
                hit(&no, !want);
                hit(&sibling, !want && path.starts_with(p.trim_end_matches('/')));
                Ok(())
            },
        );
        for (path, p, want) in [
            ("src/a", "src/a", true),
            ("src/a/x.ts", "src/a/", true),
            ("src/ab", "src/a", false),
            ("src/ab/x.ts", "src/a", false),
            ("src/ab/x.ts", "src/a/", false),
            ("src/a", "src/ab", false),
            ("src/a", "src/../src/a", false),
        ] {
            assert_eq!(path_matches(path, p), want, "{path} in {p}");
            assert_eq!(matches_model(path, p), want, "model: {path} in {p}");
        }
    }

    /// Any text, newlines included, or a valid one cut at a char boundary.
    fn garbage() -> impl Strategy<Value = String> {
        let valid = prop_oneof![
            prop::sample::select(&ENTITIES[..]),
            prop::sample::select(&CONTRACTS[..]),
            prop::sample::select(&KINDS[..]),
            prop::sample::select(&["--budget=12", "--budget", "--", "99", "src/a/"][..]),
        ];
        prop_oneof![
            "(?s).{0,12}",
            (valid, any::<prop::sample::Index>())
                .prop_map(|(s, i)| { s.chars().take(i.index(s.chars().count() + 1)).collect() }),
        ]
    }

    #[test]
    fn garbage_text_never_panics_or_loses_a_note() {
        let some = Cell::new(0);
        let note = (
            (garbage(), garbage(), garbage(), garbage(), garbage()),
            prop::option::of(garbage()),
            prop::option::of(garbage()),
            prop::option::of(any::<u32>()),
        )
            .prop_map(|((agent, branch, entity, kind, at), before, after, line)| {
                let change = Change {
                    entity,
                    kind,
                    before,
                    after,
                };
                let target = NoteTarget { entity: at, line };
                Note::new(ME, &agent, &branch, change, target, 1)
            });
        check(
            (
                prop::collection::vec(note, 0..6).prop_map(unique),
                budget(),
                prop::collection::vec(garbage(), 0..6),
            ),
            &[("cases with notes", &some, 100)],
            |(pending, budget, words)| {
                hit(&some, !pending.is_empty());
                for json in [false, true] {
                    let p = page(&pending, json, budget);
                    prop_assert_eq!(p.more + p.delivered.len(), pending.len());
                    prop_assert!(!p.delivered.is_empty() || pending.is_empty());
                    if json {
                        check_json(&p.blocks, &p.delivered)?;
                    }
                }
                for g in group(&pending) {
                    let text = render(&g);
                    for n in &g.notes {
                        let at = format!(" at {}\n", site(n));
                        prop_assert!(text.contains(&at), "{} lacks{}", text, at);
                    }
                }
                for w in &words {
                    for path in &words {
                        prop_assert_eq!(path_matches(path, w), matches_model(path, w));
                        in_path(path, w);
                    }
                }
                budget_from_args(words.iter().map(OsString::from));
                Ok(())
            },
        );
    }
}
