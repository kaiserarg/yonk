//! `yonk restack <branch>...`: rebase a stack of branches onto a moved base,
//! with the Yonk merge driver active. Bead yonk-dff.13.
//!
//! The branches are given bottom first (or found with `--stack` from their
//! upstream config). Each one is rebased onto the new tip of the one below it
//! (the first onto `--onto`, default `main`), so stacked agent PRs keep
//! working when main moves.
//!
//! Safety, in order of importance:
//! - Every rebase runs in a temporary, detached worktree. A branch ref only
//!   moves after its rebase finished cleanly, with a compare-and-swap on its
//!   old tip, so a branch is never left half rewritten and the user's own
//!   checkout never sees a rebase in progress.
//! - On the first real conflict the rebase is aborted, the temporary worktree
//!   removed, and the conflicting branch (and every branch above it) left at
//!   its old tip. Branches below it stay restacked: each was rewritten as a
//!   whole. Running the same command again after resolving resumes.
//! - Nothing is pushed, ever (so nothing is force-pushed).
//!
//! Squash-merged parents (bead yonk-6pc6, decided in
//! `docs/bench/STACKED_PR_RESTACK.md`): when a branch goes straight onto
//! `--onto` and its parent was squash-merged there, replaying the parent's own
//! commits conflicts against the squash. So before a branch is rebased onto
//! `--onto`, its commits are walked newest first for the first one `--onto`
//! *absorbs* (merging it into `--onto` changes nothing: the squash of the
//! parent). That commit is the parent's tip, and the branch is restacked as
//! one 3-way merge of `--onto` and the branch over it, committed on top of
//! `--onto`. If the target changed the parent's lines after the squash nothing
//! is absorbed, and the branch is rebased as before (and may conflict). A
//! branch whose own tip is absorbed is already merged and is left alone.
//!
//! That restacked commit is checked with `yonk check`'s three-way scan (base =
//! the parent's tip, ours = `--onto`, theirs = the old tip) before the branch
//! moves (bead yonk-nahh, decision 2 of the design note). A semantic break, or
//! a check that could not run, leaves the branch and every branch above it at
//! their old tips (`check-failed`); this fails closed, unlike the hooks.
//!
//! Exit codes: 0 done (or dry run), 1 stopped on a conflict or a semantic
//! break in a squash-restacked result, 2 on error.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::radar::{entity_changes, kind_name};

use crate::absorbed::absorbed_tip;

/// Exit code when a rebase stopped on a conflict.
const EXIT_CONFLICT: u8 = 1;
/// Upper bound on the length of a stack found with `--stack` (cycle guard).
const MAX_STACK: usize = 64;

/// Attribute lines that route the MVP languages to the driver. Same list as
/// `yonk setup` writes; given to git with the lowest priority, so a repo's own
/// `.gitattributes` still wins.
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
pub struct RestackArgs {
    /// Branches to restack, bottom of the stack first. With `--stack`: the
    /// top branch (default: the current branch).
    pub branches: Vec<String>,
    /// Find the stack by following each branch's upstream (`branch.<b>.merge`
    /// with `branch.<b>.remote = .`) down to `--onto` or a remote branch.
    #[arg(long)]
    pub stack: bool,
    /// New base of the bottom branch (default: `main`, or with `--stack` the
    /// bottom branch's remote upstream).
    #[arg(long, value_name = "REF")]
    pub onto: Option<String>,
    /// List the rebases without doing them: set by the global `--dry-run`
    /// (see `capabilities::apply_dry_run`).
    #[arg(skip)]
    pub dry_run: bool,
    /// Print the result as JSON.
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: RestackArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let git = Git::new(&cwd);
    let report = restack(&git, &args)?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&crate::json_out::stamp("restack", report.to_json()))
                .unwrap_or_default()
        );
    } else {
        print!("{}", report.to_text());
    }
    Ok(
        if report.conflict.is_some() || report.check_failure.is_some() {
            ExitCode::from(EXIT_CONFLICT)
        } else {
            ExitCode::SUCCESS
        },
    )
}

// ---------------------------------------------------------------------------
// Plan and report.

/// What happened (or would happen) to one branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Rebased,
    UpToDate,
    WouldRebase,
    /// Restacked as one 3-way merge over a squash-merged parent's tip.
    SquashRestacked,
    WouldSquashRestack,
    /// The branch's own tip is already in `--onto` (squash-merged); left as is.
    Absorbed,
    Conflict,
    /// A squash-restacked result failed `yonk check`; the branch did not move.
    CheckFailed,
    /// Not attempted: a branch below it stopped on a conflict.
    Pending,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Rebased => "rebased",
            Action::UpToDate => "up-to-date",
            Action::WouldRebase => "would-rebase",
            Action::SquashRestacked => "squash-restacked",
            Action::WouldSquashRestack => "would-squash-restack",
            Action::Absorbed => "absorbed",
            Action::Conflict => "conflict",
            Action::CheckFailed => "check-failed",
            Action::Pending => "pending",
        }
    }
}

#[derive(Debug, Clone)]
struct Step {
    branch: String,
    old_tip: String,
    /// The commit the branch's own commits start after (exclusive).
    upstream: String,
    /// How `upstream` was found: `onto`, `previous-tip`, `fork-point` or `merge-base`.
    upstream_source: &'static str,
    /// Commits in `upstream..old_tip` (`squash_parent..old_tip` once a
    /// squash-merged parent was found).
    commits: usize,
    /// The squash-merged parent's tip that `--onto` absorbs, if one was found:
    /// the merge base of the one 3-way merge that restacks this branch.
    squash_parent: Option<String>,
    /// The commit it was (or would be) rebased onto, once known.
    base: Option<String>,
    new_tip: Option<String>,
    action: Action,
}

#[derive(Debug, Clone)]
struct ConflictFile {
    path: String,
    /// `(kind, name)` of entities both sides changed; empty when the
    /// conflict is not inside a named entity.
    entities: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
struct Conflict {
    branch: String,
    commit: String,
    subject: String,
    files: Vec<ConflictFile>,
    /// Commands that resolve it by hand.
    resume: Vec<String>,
}

/// A squash-restacked commit that `yonk check` rejected (or could not check).
#[derive(Debug, Clone)]
struct CheckFailure {
    branch: String,
    /// The restacked commit that was not adopted, so it can be inspected.
    commit: String,
    /// `(path, kind, symbol, message)`.
    findings: Vec<(String, String, Option<String>, String)>,
    error: Option<String>,
}

#[derive(Debug)]
struct Report {
    onto_ref: String,
    onto: String,
    dry_run: bool,
    steps: Vec<Step>,
    conflict: Option<Conflict>,
    check_failure: Option<CheckFailure>,
}

impl Report {
    fn to_json(&self) -> Value {
        let steps: Vec<Value> = self
            .steps
            .iter()
            .map(|s| {
                json!({
                    "branch": s.branch,
                    "action": s.action.name(),
                    "old_tip": s.old_tip,
                    "new_tip": s.new_tip,
                    "base": s.base,
                    "upstream": s.upstream,
                    "upstream_source": s.upstream_source,
                    "commits": s.commits,
                    "squash_parent": s.squash_parent,
                })
            })
            .collect();
        let conflict = self.conflict.as_ref().map(|c| {
            json!({
                "branch": c.branch,
                "commit": c.commit,
                "subject": c.subject,
                "files": c.files.iter().map(|f| json!({
                    "path": f.path,
                    "entities": f.entities.iter().map(|(k, n)| json!({"kind": k, "name": n})).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "resume": c.resume,
            })
        });
        let check = self.check_failure.as_ref().map(|c| {
            json!({
                "branch": c.branch,
                "commit": c.commit,
                "findings": c.findings.iter().map(|(path, kind, symbol, message)| json!({
                    "path": path,
                    "kind": kind,
                    "symbol": symbol,
                    "message": message,
                })).collect::<Vec<_>>(),
                "error": c.error,
            })
        });
        let status = if self.conflict.is_some() {
            "conflict"
        } else if self.check_failure.is_some() {
            "check-failed"
        } else {
            "ok"
        };
        json!({
            "version": 1,
            "status": status,
            "dry_run": self.dry_run,
            "onto": { "ref": self.onto_ref, "commit": self.onto },
            "branches": steps,
            "conflict": conflict,
            "check": check,
            "pushed": false,
        })
    }

    fn to_text(&self) -> String {
        let mut s = String::new();
        let verb = if self.dry_run {
            "would restack"
        } else {
            "restack"
        };
        let _ = writeln!(
            s,
            "yonk {verb} onto {} ({})",
            self.onto_ref,
            short(&self.onto)
        );
        for step in &self.steps {
            let detail = match step.action {
                Action::Rebased => format!(
                    "{} -> {} ({} commit{})",
                    short(&step.old_tip),
                    short(step.new_tip.as_deref().unwrap_or("")),
                    step.commits,
                    plural(step.commits)
                ),
                Action::WouldRebase => format!(
                    "{} commit{} after {} ({})",
                    step.commits,
                    plural(step.commits),
                    short(&step.upstream),
                    step.upstream_source
                ),
                Action::SquashRestacked => format!(
                    "{} -> {} (one merge over squash-merged parent {})",
                    short(&step.old_tip),
                    short(step.new_tip.as_deref().unwrap_or("")),
                    short(step.squash_parent.as_deref().unwrap_or(""))
                ),
                Action::WouldSquashRestack => format!(
                    "{} commit{} after squash-merged parent {}, as one merge",
                    step.commits,
                    plural(step.commits),
                    short(step.squash_parent.as_deref().unwrap_or(""))
                ),
                Action::Absorbed => format!(
                    "{} already in {} (squash-merged); left unchanged",
                    short(&step.old_tip),
                    self.onto_ref
                ),
                _ => short(&step.old_tip).to_string(),
            };
            let _ = writeln!(s, "  {:<12} {}  {detail}", step.action.name(), step.branch);
        }
        if let Some(c) = &self.conflict {
            let _ = writeln!(
                s,
                "conflict: {} at {} {:?}; {} left unchanged",
                c.branch,
                short(&c.commit),
                c.subject,
                c.branch
            );
            for f in &c.files {
                if f.entities.is_empty() {
                    let _ = writeln!(s, "  {}", f.path);
                } else {
                    let names: Vec<String> =
                        f.entities.iter().map(|(k, n)| format!("{k} {n}")).collect();
                    let _ = writeln!(s, "  {}: {}", f.path, names.join(", "));
                }
            }
            let _ = writeln!(s, "resolve by hand, then run the same yonk restack again:");
            for cmd in &c.resume {
                let _ = writeln!(s, "  {cmd}");
            }
        }
        if let Some(c) = &self.check_failure {
            let n = c.findings.len();
            let _ = writeln!(
                s,
                "check failed: {}: yonk check found {n} break{} in the restacked commit {}; {} left unchanged",
                c.branch,
                plural(n),
                short(&c.commit),
                c.branch
            );
            for (path, kind, _, message) in &c.findings {
                let _ = writeln!(s, "  {path}: {kind}: {message}");
            }
            if let Some(e) = &c.error {
                let _ = writeln!(s, "  the check could not run: {e}");
            }
            let _ = writeln!(s, "inspect with: git show {}", short(&c.commit));
            let _ = writeln!(
                s,
                "fix it on {}, then run the same yonk restack again",
                c.branch
            );
        }
        if !self.dry_run {
            let _ = writeln!(s, "nothing was pushed");
        }
        s
    }
}

fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

// ---------------------------------------------------------------------------
// The restack itself.

fn restack(git: &Git, args: &RestackArgs) -> Result<Report> {
    let top = git
        .ok(&["rev-parse", "--show-toplevel"])
        .context("not inside a git work tree")?;
    let git = Git::new(Path::new(&top));

    let (branches, onto_ref) = branch_list(&git, args)?;
    if branches.is_empty() {
        bail!("no branches given (pass them bottom first, or use --stack)");
    }
    let mut seen = BTreeSet::new();
    for b in &branches {
        if !seen.insert(b.as_str()) {
            bail!("branch {b} is listed twice");
        }
        if b == &onto_ref {
            bail!("branch {b} is also the --onto base");
        }
    }
    let onto = git
        .ok(&[
            "rev-parse",
            "--verify",
            "-q",
            "--end-of-options",
            &format!("{onto_ref}^{{commit}}"),
        ])
        .with_context(|| format!("--onto {onto_ref} is not a commit"))?;

    let checkouts = Checkouts::read(&git, Path::new(&top))?;
    let mut steps: Vec<Step> = Vec::with_capacity(branches.len());
    for (i, branch) in branches.iter().enumerate() {
        let tip = git
            .ok(&[
                "rev-parse",
                "--verify",
                "-q",
                &format!("refs/heads/{branch}^{{commit}}"),
            ])
            .with_context(|| format!("{branch} is not a local branch"))?;
        checkouts.check(branch)?;
        let (upstream, upstream_source) = if i == 0 {
            (onto.clone(), "onto")
        } else {
            find_upstream(&git, &steps[i - 1], &tip)?
        };
        let commits = git
            .ok(&["rev-list", "--count", &format!("{upstream}..{tip}")])?
            .parse()
            .unwrap_or(0);
        steps.push(Step {
            branch: branch.clone(),
            old_tip: tip,
            upstream,
            upstream_source,
            commits,
            squash_parent: None,
            base: None,
            new_tip: None,
            action: Action::Pending,
        });
    }

    let mut report = Report {
        onto_ref,
        onto: onto.clone(),
        dry_run: args.dry_run,
        steps,
        conflict: None,
        check_failure: None,
    };
    if args.dry_run {
        plan_dry_run(&git, &mut report)?;
    } else {
        execute(&git, Path::new(&top), &checkouts, &mut report)?;
    }
    Ok(report)
}

/// The branches bottom first, and the ref the bottom one goes onto.
fn branch_list(git: &Git, args: &RestackArgs) -> Result<(Vec<String>, String)> {
    for b in &args.branches {
        if b.starts_with('-') || b.is_empty() {
            bail!("invalid branch name {b:?}");
        }
    }
    if !args.stack {
        let onto = args.onto.clone().unwrap_or_else(|| "main".to_string());
        return Ok((args.branches.clone(), onto));
    }
    if args.branches.len() > 1 {
        bail!("--stack takes one branch (the top of the stack)");
    }
    let top = match args.branches.first() {
        Some(b) => b.clone(),
        None => git
            .ok(&["symbolic-ref", "--short", "-q", "HEAD"])
            .context("--stack needs a branch name when HEAD is detached")?,
    };
    let stop_at = args.onto.clone().unwrap_or_else(|| "main".to_string());
    let mut stack = vec![top];
    let mut onto = None;
    while let Some(current) = stack.last().cloned() {
        let remote = git
            .run(&["config", "--get", &format!("branch.{current}.remote")])?
            .text();
        let merge = git
            .run(&["config", "--get", &format!("branch.{current}.merge")])?
            .text();
        let parent = merge.strip_prefix("refs/heads/").filter(|_| remote == ".");
        match parent {
            Some(p) if p == stop_at => {
                onto = Some(p.to_string());
                break;
            }
            Some(p) => {
                if stack.iter().any(|b| b == p) {
                    bail!("branch upstreams form a cycle at {p}");
                }
                if stack.len() >= MAX_STACK {
                    bail!("stack deeper than {MAX_STACK} branches");
                }
                stack.push(p.to_string());
            }
            None => {
                if args.onto.is_none() && !merge.is_empty() {
                    let up = git.run(&[
                        "rev-parse",
                        "--abbrev-ref",
                        "--end-of-options",
                        &format!("{current}@{{upstream}}"),
                    ])?;
                    if up.code == 0 && !up.text().is_empty() {
                        onto = Some(up.text());
                    }
                }
                break;
            }
        }
    }
    stack.reverse();
    Ok((stack, args.onto.clone().or(onto).unwrap_or(stop_at)))
}

/// Where branch `tip`'s own commits start, given the branch `prev` below it.
fn find_upstream(git: &Git, prev: &Step, tip: &str) -> Result<(String, &'static str)> {
    if git.is_ancestor(&prev.old_tip, tip)? {
        return Ok((prev.old_tip.clone(), "previous-tip"));
    }
    // The branch below was rewritten earlier (a resumed restack, or a manual
    // rebase): its reflog still knows the commit this branch was built on.
    let fork = git.run(&[
        "merge-base",
        "--fork-point",
        &format!("refs/heads/{}", prev.branch),
        tip,
    ])?;
    if fork.code == 0 && !fork.text().is_empty() {
        return Ok((fork.text(), "fork-point"));
    }
    let base = git
        .ok(&["merge-base", &prev.old_tip, tip])
        .with_context(|| format!("{} and the branch above it share no history", prev.branch))?;
    Ok((base, "merge-base"))
}

fn plan_dry_run(git: &Git, report: &mut Report) -> Result<()> {
    // Known new base of the next step; `None` once a branch below would move.
    let mut base = Some(report.onto.clone());
    for step in &mut report.steps {
        match &base {
            Some(b) if git.is_ancestor(b, &step.old_tip)? => {
                step.action = Action::UpToDate;
                step.base = Some(b.clone());
                step.new_tip = Some(step.old_tip.clone());
                base = Some(step.old_tip.clone());
            }
            Some(b) if *b == report.onto => {
                step.base = Some(b.clone());
                match absorbed_tip(&git.dir, b, &step.old_tip)? {
                    Some(p) if p == step.old_tip => {
                        step.action = Action::Absorbed;
                        step.squash_parent = Some(p);
                        step.new_tip = Some(step.old_tip.clone());
                        // The next branch still goes onto `--onto`.
                    }
                    Some(p) => {
                        step.action = Action::WouldSquashRestack;
                        step.commits = count(git, &p, &step.old_tip)?;
                        step.squash_parent = Some(p);
                        base = None;
                    }
                    None => {
                        step.action = Action::WouldRebase;
                        base = None;
                    }
                }
            }
            known => {
                step.action = Action::WouldRebase;
                step.base = known.clone();
                base = None;
            }
        }
    }
    Ok(())
}

fn count(git: &Git, from: &str, to: &str) -> Result<usize> {
    Ok(git
        .ok(&["rev-list", "--count", &format!("{from}..{to}")])?
        .parse()
        .unwrap_or(0))
}

fn execute(git: &Git, top: &Path, checkouts: &Checkouts, report: &mut Report) -> Result<()> {
    let mut wt: Option<TempWorktree> = None;
    let mut base = report.onto.clone();
    let onto_ref = report.onto_ref.clone();
    for i in 0..report.steps.len() {
        let step = &report.steps[i];
        if git.is_ancestor(&base, &step.old_tip)? {
            let step = &mut report.steps[i];
            step.action = Action::UpToDate;
            step.base = Some(base.clone());
            step.new_tip = Some(step.old_tip.clone());
            base = step.old_tip.clone();
            continue;
        }
        // Straight onto `--onto`: look for a squash-merged parent first.
        let squash_parent = if base == report.onto {
            absorbed_tip(&git.dir, &base, &step.old_tip)?
        } else {
            None
        };
        if squash_parent.as_deref() == Some(step.old_tip.as_str()) {
            let step = &mut report.steps[i];
            step.action = Action::Absorbed;
            step.base = Some(base.clone());
            step.squash_parent = Some(step.old_tip.clone());
            step.new_tip = Some(step.old_tip.clone());
            continue;
        }
        if wt.is_none() {
            wt = Some(TempWorktree::create(git, top, &step.old_tip)?);
        }
        let Some(tmp) = wt.as_ref() else {
            bail!("internal error: no temporary worktree");
        };
        let result = match &squash_parent {
            Some(p) => {
                let step = &mut report.steps[i];
                step.squash_parent = Some(p.clone());
                step.commits = count(git, p, &step.old_tip)?;
                tmp.merge_over(&step.branch, &base, p, &step.old_tip)?
            }
            None => tmp.rebase(&step.old_tip, &base, &step.upstream)?,
        };
        match result {
            RebaseResult::Done(new_tip) => {
                if let Some(p) = &squash_parent {
                    // Fail closed: a break, or a check that could not run,
                    // keeps the branch (and everything above) where it was.
                    let (findings, error) = match crate::check::check_three_way(
                        &git.dir,
                        p,
                        &base,
                        &report.steps[i].old_tip,
                        &new_tip,
                    ) {
                        Ok(f) => (f, None),
                        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
                    };
                    if !findings.is_empty() || error.is_some() {
                        let step = &mut report.steps[i];
                        step.action = Action::CheckFailed;
                        step.base = Some(base.clone());
                        report.check_failure = Some(CheckFailure {
                            branch: step.branch.clone(),
                            commit: new_tip,
                            findings: findings
                                .iter()
                                .map(|f| {
                                    (
                                        f.path.clone().unwrap_or_default(),
                                        f.kind.label().to_string(),
                                        Some(f.symbol.clone()).filter(|s| !s.is_empty()),
                                        f.message.clone(),
                                    )
                                })
                                .collect(),
                            error,
                        });
                        break;
                    }
                }
                let step = &report.steps[i];
                move_branch(git, checkouts, &step.branch, &step.old_tip, &new_tip, &base)?;
                let step = &mut report.steps[i];
                step.action = if squash_parent.is_some() {
                    Action::SquashRestacked
                } else {
                    Action::Rebased
                };
                step.base = Some(base.clone());
                step.new_tip = Some(new_tip.clone());
                base = new_tip;
            }
            RebaseResult::Conflict {
                commit,
                subject,
                files,
            } => {
                let base_name = if i == 0 || base == report.onto {
                    onto_ref.clone()
                } else {
                    report.steps[i - 1].branch.clone()
                };
                let step = &mut report.steps[i];
                step.action = Action::Conflict;
                step.base = Some(base.clone());
                // Over a squash-merged parent, replaying only the branch's own
                // commits is the manual equivalent of the one merge.
                let upstream = squash_parent.as_deref().unwrap_or(&step.upstream);
                report.conflict = Some(Conflict {
                    branch: step.branch.clone(),
                    commit,
                    subject,
                    files,
                    resume: vec![
                        "yonk setup   # once, so git's own rebase uses the Yonk driver".into(),
                        format!("git rebase --onto {base_name} {upstream} {}", step.branch),
                    ],
                });
                break;
            }
        }
    }
    Ok(())
}

/// Moves `refs/heads/<branch>` from `old` to `new`, refusing if it moved meanwhile.
fn move_branch(
    git: &Git,
    checkouts: &Checkouts,
    branch: &str,
    old: &str,
    new: &str,
    base: &str,
) -> Result<()> {
    let refname = format!("refs/heads/{branch}");
    let msg = format!("yonk restack: {branch} onto {}", short(base));
    if checkouts.current_branch.as_deref() == Some(branch) {
        // Checked out here: move it with the work tree. `reset --keep` refuses
        // to touch local changes, and we required a clean tree up front.
        let now = git.ok(&["rev-parse", "--verify", "-q", &refname])?;
        if now != old {
            bail!("{branch} moved during the restack; left it at {now}");
        }
        if !git
            .ok(&["status", "--porcelain", "--untracked-files=no"])?
            .is_empty()
        {
            bail!("{branch} is checked out here and has uncommitted changes");
        }
        let out = git.run_env(
            &["reset", "-q", "--keep", new],
            &[("GIT_REFLOG_ACTION", &msg)],
        )?;
        if out.code != 0 {
            bail!("git reset --keep failed: {}", out.stderr.trim());
        }
        return Ok(());
    }
    let out = git.run(&["update-ref", "-m", &msg, &refname, new, old])?;
    if out.code != 0 {
        bail!("could not move {branch}: {}", out.stderr.trim());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Worktrees.

/// Which branches are checked out where.
struct Checkouts {
    /// Branch checked out in the current worktree (if any), with a clean tree.
    current_branch: Option<String>,
    current_dirty: bool,
    /// Branch -> worktree path, for every other worktree (including branches
    /// being rebased or bisected there).
    elsewhere: HashMap<String, String>,
}

impl Checkouts {
    fn read(git: &Git, top: &Path) -> Result<Self> {
        let list = git.ok(&["worktree", "list", "--porcelain"])?;
        let top_c = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
        let mut elsewhere = HashMap::new();
        let mut current_branch = None;
        for block in list.split("\n\n") {
            let mut path = None;
            let mut branch = None;
            for line in block.lines() {
                if let Some(p) = line.strip_prefix("worktree ") {
                    path = Some(p.to_string());
                } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
                    branch = Some(b.to_string());
                }
            }
            let Some(path) = path else { continue };
            let p = Path::new(&path);
            let is_current = p.canonicalize().map(|c| c == top_c).unwrap_or(false);
            // A branch in the middle of a rebase shows as detached.
            let in_rebase = rebasing_branch(p);
            if is_current {
                current_branch = branch;
                if let Some(b) = in_rebase {
                    elsewhere.insert(b, format!("{path} (rebase in progress)"));
                }
            } else {
                for b in branch.into_iter().chain(in_rebase) {
                    elsewhere.insert(b, path.clone());
                }
            }
        }
        let current_dirty = !git
            .ok(&["status", "--porcelain", "--untracked-files=no"])?
            .is_empty();
        Ok(Checkouts {
            current_branch,
            current_dirty,
            elsewhere,
        })
    }

    fn check(&self, branch: &str) -> Result<()> {
        if let Some(path) = self.elsewhere.get(branch) {
            bail!("{branch} is checked out in another worktree ({path}); switch it away first");
        }
        if self.current_branch.as_deref() == Some(branch) && self.current_dirty {
            bail!("{branch} is checked out here with uncommitted changes; commit or stash them");
        }
        Ok(())
    }
}

/// The branch a rebase in worktree `path` is rewriting, if any.
fn rebasing_branch(path: &Path) -> Option<String> {
    let git_dir = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--absolute-git-dir"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let git_dir = PathBuf::from(String::from_utf8_lossy(&git_dir.stdout).trim());
    ["rebase-merge/head-name", "rebase-apply/head-name"]
        .iter()
        .find_map(|f| std::fs::read_to_string(git_dir.join(f)).ok())
        .and_then(|s| s.trim().strip_prefix("refs/heads/").map(str::to_string))
}

enum RebaseResult {
    Done(String),
    Conflict {
        commit: String,
        subject: String,
        files: Vec<ConflictFile>,
    },
}

/// A detached worktree in a temp dir, removed (with any rebase in it) on drop.
struct TempWorktree {
    repo: Git,
    root: PathBuf,
    wt: Git,
    /// `-c` settings that turn the Yonk driver on.
    config: Vec<String>,
}

impl TempWorktree {
    fn create(repo: &Git, top: &Path, start: &str) -> Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("yonk-restack-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        let path = root.join("wt");
        let mut me = TempWorktree {
            repo: Git::new(top),
            root,
            wt: Git::new(&path),
            config: Vec::new(),
        };
        let path_s = path.to_string_lossy().into_owned();
        let out = repo.run(&["worktree", "add", "-q", "--detach", &path_s, start])?;
        if out.code != 0 {
            bail!("git worktree add failed: {}", out.stderr.trim());
        }
        me.config = driver_config(repo, &me.root)?;
        Ok(me)
    }

    fn rebase(&self, tip: &str, onto: &str, upstream: &str) -> Result<RebaseResult> {
        let out = self.wt.run(&["checkout", "-q", "--detach", tip])?;
        if out.code != 0 {
            bail!(
                "git checkout in the temporary worktree failed: {}",
                out.stderr.trim()
            );
        }
        let mut args: Vec<&str> = Vec::new();
        for c in &self.config {
            args.push("-c");
            args.push(c);
        }
        args.extend(["rebase", "-q", "--merge", "--onto", onto, upstream]);
        let out = self.wt.run(&args)?;
        let in_progress = self.wt.rebase_in_progress()?;
        if out.code == 0 && !in_progress {
            return Ok(RebaseResult::Done(self.wt.ok(&["rev-parse", "HEAD"])?));
        }
        if !in_progress {
            bail!(
                "git rebase failed: {}{}",
                out.stdout.trim(),
                out.stderr.trim()
            );
        }
        let commit = self
            .wt
            .ok(&["rev-parse", "-q", "--verify", "REBASE_HEAD"])
            .unwrap_or_default();
        let subject = if commit.is_empty() {
            String::new()
        } else {
            self.wt
                .ok(&["log", "-1", "--format=%s", &commit])
                .unwrap_or_default()
        };
        let files = self.conflict_files();
        let abort = self.wt.run(&["rebase", "--abort"])?;
        if abort.code != 0 {
            bail!("git rebase --abort failed: {}", abort.stderr.trim());
        }
        Ok(RebaseResult::Conflict {
            commit,
            subject,
            files,
        })
    }

    /// Restacks `tip` onto `onto` as one 3-way merge over `parent` (a
    /// squash-merged parent's tip that `onto` absorbs), with the Yonk driver,
    /// committed on top of `onto`. A conflict leaves nothing behind.
    fn merge_over(
        &self,
        branch: &str,
        onto: &str,
        parent: &str,
        tip: &str,
    ) -> Result<RebaseResult> {
        let merge_base = format!("--merge-base={parent}");
        let mut args: Vec<&str> = Vec::new();
        for c in &self.config {
            args.push("-c");
            args.push(c);
        }
        args.extend([
            "merge-tree",
            "--write-tree",
            "--no-messages",
            &merge_base,
            onto,
            tip,
        ]);
        let out = self.wt.run(&args)?;
        let mut lines = out.stdout.lines();
        let tree = lines.next().unwrap_or("").trim().to_string();
        match out.code {
            0 if !tree.is_empty() => {}
            1 => {
                let subject = self
                    .wt
                    .ok(&["log", "-1", "--format=%s", tip])
                    .unwrap_or_default();
                return Ok(RebaseResult::Conflict {
                    commit: tip.to_string(),
                    subject,
                    files: self.merge_tree_conflicts(lines),
                });
            }
            _ => bail!(
                "git merge-tree failed: {}{}",
                out.stdout.trim(),
                out.stderr.trim()
            ),
        }
        // One commit, like the forge's squash merge: the tip's author, and
        // the subjects of the branch's own commits.
        let own = self.wt.ok(&[
            "log",
            "--reverse",
            "--no-merges",
            "--format=%s",
            &format!("{parent}..{tip}"),
        ])?;
        let own: Vec<&str> = own.lines().filter(|l| !l.trim().is_empty()).collect();
        let subject = match own.as_slice() {
            [one] => (*one).to_string(),
            _ => format!("{branch}: restacked over its squash-merged parent"),
        };
        let mut msg = format!(
            "{subject}\n\nRestacked by yonk restack as one 3-way merge over {parent},\n\
             the tip of a parent branch that is squash-merged into {}.\n\
             Previous tip: {tip}\n",
            short(onto)
        );
        if own.len() > 1 {
            msg.push_str("\nCommits:\n");
            for s in &own {
                let _ = writeln!(msg, "- {s}");
            }
        }
        let who = self
            .wt
            .ok(&["log", "-1", "--format=%an%x00%ae%x00%ad", "--date=raw", tip])?;
        let mut who = who.split('\0');
        let (name, email, date) = (
            who.next().unwrap_or(""),
            who.next().unwrap_or(""),
            who.next().unwrap_or(""),
        );
        let mut env = Vec::new();
        if !name.is_empty() && !email.is_empty() {
            env.extend([
                ("GIT_AUTHOR_NAME", name),
                ("GIT_AUTHOR_EMAIL", email),
                ("GIT_AUTHOR_DATE", date),
            ]);
        }
        let out = self
            .wt
            .run_env(&["commit-tree", &tree, "-p", onto, "-m", &msg], &env)?;
        if out.code != 0 {
            bail!("git commit-tree failed: {}", out.stderr.trim());
        }
        Ok(RebaseResult::Done(out.text()))
    }

    /// Conflicted paths from `git merge-tree --write-tree`'s "conflicted file
    /// info" lines (`<mode> <oid> <stage>\t<path>`), with the entities both
    /// sides changed.
    fn merge_tree_conflicts<'a>(&self, lines: impl Iterator<Item = &'a str>) -> Vec<ConflictFile> {
        let mut stages: Vec<(String, [Option<String>; 3])> = Vec::new();
        for line in lines.take_while(|l| !l.trim().is_empty()) {
            let Some((meta, path)) = line.split_once('\t') else {
                continue;
            };
            let mut meta = meta.split_whitespace().skip(1);
            let (Some(oid), Some(stage)) = (meta.next(), meta.next()) else {
                continue;
            };
            let Some(idx) = stage.parse::<usize>().ok().and_then(|n| n.checked_sub(1)) else {
                continue;
            };
            if stages.last().map(|(p, _)| p.as_str()) != Some(path) {
                stages.push((path.to_string(), Default::default()));
            }
            if let (Some((_, slots)), true) = (stages.last_mut(), idx < 3) {
                slots[idx] = Some(oid.to_string());
            }
        }
        let blob = |oid: &Option<String>| -> Option<Vec<u8>> {
            let out = self.wt.run(&["cat-file", "blob", oid.as_deref()?]).ok()?;
            (out.code == 0).then_some(out.stdout_raw)
        };
        stages
            .into_iter()
            .map(|(path, [b, o, t])| {
                let (base, ours, theirs) = (blob(&b), blob(&o), blob(&t));
                let entities =
                    both_changed(&path, base.as_deref(), ours.as_deref(), theirs.as_deref());
                ConflictFile { path, entities }
            })
            .collect()
    }

    /// Unmerged paths, with the entities both sides changed.
    fn conflict_files(&self) -> Vec<ConflictFile> {
        let Ok(out) = self
            .wt
            .run(&["diff", "--name-only", "--diff-filter=U", "-z"])
        else {
            return Vec::new();
        };
        let mut paths: Vec<String> = out
            .stdout_raw
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect();
        paths.dedup();
        paths
            .into_iter()
            .map(|path| {
                let stage = |n: u8| -> Option<Vec<u8>> {
                    let out = self.wt.run(&["show", &format!(":{n}:{path}")]).ok()?;
                    (out.code == 0).then_some(out.stdout_raw)
                };
                let (base, ours, theirs) = (stage(1), stage(2), stage(3));
                let entities =
                    both_changed(&path, base.as_deref(), ours.as_deref(), theirs.as_deref());
                ConflictFile { path, entities }
            })
            .collect()
    }
}

impl Drop for TempWorktree {
    fn drop(&mut self) {
        let path = self.wt.dir.to_string_lossy().into_owned();
        if self.wt.rebase_in_progress().unwrap_or(false) {
            let _ = self.wt.run(&["rebase", "--abort"]);
        }
        let _ = self
            .repo
            .run(&["worktree", "remove", "--force", "--force", &path]);
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = self.repo.run(&["worktree", "prune"]);
    }
}

/// Named entities of `path` changed on both sides since base.
fn both_changed(
    path: &str,
    base: Option<&[u8]>,
    ours: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> Vec<(String, String)> {
    let names = |side: Option<&[u8]>| -> BTreeSet<(String, String)> {
        entity_changes(path, base, side, None)
            .into_iter()
            .filter_map(|c| {
                Some((
                    c.kind.map(kind_name).unwrap_or("entity").to_string(),
                    c.name?,
                ))
            })
            .collect()
    };
    let ours = names(ours);
    names(theirs).intersection(&ours).cloned().collect()
}

/// `-c` settings that make a rebase use this binary as the merge driver.
fn driver_config(git: &Git, dir: &Path) -> Result<Vec<String>> {
    let exe = std::env::current_exe().context("locating the yonk binary")?;
    let exe = exe.to_string_lossy().replace('\\', "/");
    let driver = format!("{} merge --marker-size %L %O %A %B %P", shell_quote(&exe));
    // Keep the user's own global attributes, then add ours (lowest priority:
    // the repo's .gitattributes and info/attributes still win).
    let mut attrs = String::new();
    let user_file = git.run(&["config", "--path", "--get", "core.attributesFile"])?;
    let user_file = if user_file.code == 0 && !user_file.text().is_empty() {
        Some(PathBuf::from(user_file.text()))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("git").join("attributes"))
    };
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
    std::fs::write(&attr_path, attrs)
        .with_context(|| format!("writing {}", attr_path.display()))?;
    Ok(vec![
        "merge.yonk.name=Yonk semantic merge".to_string(),
        format!("merge.yonk.driver={driver}"),
        format!(
            "core.attributesFile={}",
            attr_path.to_string_lossy().replace('\\', "/")
        ),
        // Never touch other branches, never stash, never sign interactively.
        "rebase.updateRefs=false".to_string(),
        "rebase.autoStash=false".to_string(),
        "rebase.autoSquash=false".to_string(),
    ])
}

/// Single-quotes `s` for the POSIX shell git runs the driver with.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

// ---------------------------------------------------------------------------
// Git plumbing.

struct Git {
    dir: PathBuf,
}

struct Out {
    code: i32,
    stdout_raw: Vec<u8>,
    stdout: String,
    stderr: String,
}

impl Out {
    fn text(&self) -> String {
        self.stdout.trim().to_string()
    }
}

impl Git {
    fn new(dir: &Path) -> Self {
        Git {
            dir: dir.to_path_buf(),
        }
    }

    fn run(&self, args: &[&str]) -> Result<Out> {
        self.run_env(args, &[])
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Result<Out> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            .envs(env.iter().copied())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            .env("GIT_SEQUENCE_EDITOR", "true")
            .stdin(Stdio::null())
            .output()
            .context("running git (is it installed?)")?;
        Ok(Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stdout_raw: out.stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    fn ok(&self, args: &[&str]) -> Result<String> {
        let out = self.run(args)?;
        if out.code != 0 {
            bail!("`git {}` failed: {}", args.join(" "), out.stderr.trim());
        }
        Ok(out.text())
    }

    fn is_ancestor(&self, a: &str, b: &str) -> Result<bool> {
        let out = self.run(&["merge-base", "--is-ancestor", a, b])?;
        match out.code {
            0 => Ok(true),
            1 => Ok(false),
            _ => bail!("git merge-base --is-ancestor failed: {}", out.stderr.trim()),
        }
    }

    fn rebase_in_progress(&self) -> Result<bool> {
        for name in ["rebase-merge", "rebase-apply"] {
            let p = self.ok(&["rev-parse", "--git-path", name])?;
            let p = PathBuf::from(p);
            let p = if p.is_absolute() { p } else { self.dir.join(p) };
            if p.exists() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_escapes_single_quotes() {
        for (input, want) in [
            ("/usr/bin/yonk", "'/usr/bin/yonk'"),
            ("/a b/yonk", "'/a b/yonk'"),
            ("/it's/yonk", r"'/it'\''s/yonk'"),
        ] {
            assert_eq!(shell_quote(input), want);
        }
    }

    #[test]
    fn both_changed_lists_only_shared_entities() {
        let base = b"def a():\n    return 1\n\n\ndef b():\n    return 2\n";
        let ours = b"def a():\n    return 10\n\n\ndef b():\n    return 2\n";
        let theirs = b"def a():\n    return 11\n\n\ndef b():\n    return 22\n";
        let got = both_changed("m.py", Some(base), Some(ours), Some(theirs));
        assert_eq!(got, vec![("function".to_string(), "a".to_string())]);
    }
}
