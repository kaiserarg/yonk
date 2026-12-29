//! `yonk policy check --base <rev> --head <rev>`: run the policy rules of
//! [`yonk_core::policy`] on a branch's changes (bead yonk-mub.8).
//!
//! The changes are what `head` did since it forked from `base` (the diff
//! from `merge-base(base, head)` to `head`, renames as delete plus add, so
//! moving a file out of a protected directory still touches it). Each
//! changed path carries the entities changed in it
//! ([`yonk_core::verify::diff_entities`]); when they can't be told (an
//! unsupported language, a parse error, a binary) the list is empty and
//! entity rules on that path still match, so the gate fails closed.
//!
//! The policy is read from `.yonk/policy.json` **as committed on `base`**,
//! so a branch cannot loosen the rules it is checked against; `--config`
//! reads a file from disk instead (missing is an error). No policy committed
//! on `base`: exit 0 with a note.
//!
//! Exit codes: 0 allowed (review findings are printed but do not fail),
//! 1 denied, 2 error (bad refs, invalid policy).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use yonk_core::policy::{Action, ActorKind, Change, Decision, Effect, Policy, Request};

use crate::gitread::{cat_blobs, commit, diff_raw, git, Renames};

/// Where the policy lives in the repo (read from the base revision).
pub const POLICY_PATH: &str = ".yonk/policy.json";

#[derive(Args, Debug)]
pub struct PolicyArgs {
    #[command(subcommand)]
    pub command: PolicyCmd,
}

#[derive(Subcommand, Debug)]
pub enum PolicyCmd {
    /// Evaluate the policy on the changes `--head` made since it forked from `--base`. Exits 1 on deny.
    Check(CheckArgs),
}

#[derive(Args, Debug)]
pub struct CheckArgs {
    /// The branch the change lands on (e.g. `origin/main`). The policy is read from here.
    #[arg(long, value_name = "REV")]
    pub base: String,
    /// The branch or commit to check.
    #[arg(long, value_name = "REV", default_value = "HEAD")]
    pub head: String,
    /// Who made the change.
    #[arg(long, value_enum, default_value_t = Actor::Agent)]
    pub actor: Actor,
    /// What the actor is doing.
    #[arg(long, value_enum, default_value_t = ActionArg::Merge)]
    pub action: ActionArg,
    /// Read the policy from this file instead of `.yonk/policy.json` on `--base`.
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,
    /// Print the decision as JSON.
    #[arg(long)]
    pub json: bool,
    /// Repository to check (default: the current directory).
    #[arg(long, value_name = "DIR", default_value = ".")]
    pub repo: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Actor {
    Agent,
    Human,
    Bot,
}

impl From<Actor> for ActorKind {
    fn from(a: Actor) -> Self {
        match a {
            Actor::Agent => ActorKind::Agent,
            Actor::Human => ActorKind::Human,
            Actor::Bot => ActorKind::Bot,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ActionArg {
    Merge,
    Push,
}

impl From<ActionArg> for Action {
    fn from(a: ActionArg) -> Self {
        match a {
            ActionArg::Merge => Action::Merge,
            ActionArg::Push => Action::Push,
        }
    }
}

pub fn run(args: PolicyArgs) -> Result<ExitCode> {
    match args.command {
        PolicyCmd::Check(c) => check(c),
    }
}

/// Where the policy text came from, for messages.
enum Source {
    File(PathBuf),
    Rev(String),
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::File(p) => write!(f, "{}", p.display()),
            Source::Rev(r) => write!(f, "{r}:{POLICY_PATH}"),
        }
    }
}

fn check(args: CheckArgs) -> Result<ExitCode> {
    let repo = args.repo.as_path();
    let base_c = commit(repo, &args.base)?;
    let head_c = commit(repo, &args.head)?;

    let (source, text) = match &args.config {
        Some(file) => {
            // An explicit file that is missing is an error, not "no policy":
            // a typo must not switch the gate off.
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("reading policy {}", file.display()))?;
            (Source::File(file.clone()), Some(text))
        }
        None => (
            Source::Rev(args.base.clone()),
            read_at(repo, &base_c, POLICY_PATH)?,
        ),
    };
    let Some(text) = text else {
        let note = format!("no policy found ({source}); nothing to enforce");
        if args.json {
            let v = serde_json::json!({
                "policy": null,
                "note": note,
                "verdict": "allow",
                "violations": [],
            });
            let v = crate::json_out::stamp("policy-check", v);
            println!("{}", serde_json::to_string_pretty(&v)?);
        } else {
            println!("yonk policy: {note}");
        }
        return Ok(ExitCode::SUCCESS);
    };
    let policy = Policy::from_json(&text).with_context(|| format!("invalid policy {source}"))?;

    let changes = branch_changes(repo, &base_c, &head_c)?;
    let decision = policy.evaluate(&Request {
        actor: args.actor.into(),
        action: args.action.into(),
        changes: &changes,
    });

    if args.json {
        let v = serde_json::json!({
            "policy": source.to_string(),
            "base": base_c,
            "head": head_c,
            "actor": ActorKind::from(args.actor),
            "action": Action::from(args.action),
            "changes": changes.len(),
            "verdict": decision.verdict,
            "violations": decision.violations,
        });
        let v = crate::json_out::stamp("policy-check", v);
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else {
        print!("{}", render(&decision, changes.len(), &source));
    }
    Ok(if decision.is_denied() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn render(d: &Decision, changes: usize, source: &Source) -> String {
    let mut s = String::new();
    for v in &d.violations {
        let tag = match v.effect {
            Effect::Deny => "deny",
            Effect::Review => "review",
            Effect::Allow => "allow",
        };
        s.push_str(&format!("{tag:<7}{v}\n"));
    }
    let verdict = match d.verdict {
        Effect::Deny => "DENIED",
        Effect::Review => "allowed, needs review",
        Effect::Allow => "allowed",
    };
    s.push_str(&format!(
        "yonk policy: {verdict} ({changes} changed file{}, {} finding{}; policy {source})\n",
        if changes == 1 { "" } else { "s" },
        d.violations.len(),
        if d.violations.len() == 1 { "" } else { "s" },
    ));
    s
}

/// `path` as committed in `rev`, or `None` when it is not there.
pub(crate) fn read_at(repo: &Path, rev: &str, path: &str) -> Result<Option<String>> {
    let spec = format!("{rev}:{path}");
    let Ok(id) = git(repo, &["rev-parse", "--verify", "--quiet", &spec]) else {
        return Ok(None);
    };
    let id = id.trim();
    let blobs = cat_blobs(repo, &[id])?;
    match blobs.get(id) {
        Some(Some(text)) => Ok(Some(text.clone())),
        _ => bail!("{spec} is not a UTF-8 file"),
    }
}

/// The changes `head` made since it forked from `base`: one [`Change`] per
/// path, with its changed entities (empty when unknown).
pub(crate) fn branch_changes(repo: &Path, base: &str, head: &str) -> Result<Vec<Change>> {
    let fork = git(repo, &["merge-base", base, head])
        .with_context(|| format!("`{base}` and `{head}` have no common ancestor"))?;
    let fork = fork.trim();
    let entries = diff_raw(repo, fork, head, Renames::Off)?;
    let mut ids: Vec<&str> = entries
        .iter()
        .flat_map(|e| [e.old.as_deref(), e.new.as_deref()])
        .flatten()
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let blobs = cat_blobs(repo, &ids)?;
    let text = |id: &Option<String>| -> Option<&str> {
        match id {
            None => Some(""),
            Some(id) => blobs.get(id.as_str()).and_then(|b| b.as_deref()),
        }
    };
    let mut by_path: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in &entries {
        let entities = match (text(&e.old), text(&e.new)) {
            (Some(old), Some(new)) => yonk_core::verify::diff_entities(&e.path, old, new)
                .into_iter()
                .map(|c| c.entity)
                .collect::<Option<Vec<String>>>()
                .unwrap_or_default(),
            _ => Vec::new(), // Binary or not UTF-8: entities unknown.
        };
        by_path.entry(e.path.clone()).or_default().extend(entities);
    }
    Ok(by_path
        .into_iter()
        .map(|(path, entities)| Change { path, entities })
        .collect())
}
