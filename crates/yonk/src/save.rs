//! `yonk save "why"`: an intent commit. Bead yonk-5ns.6.
//!
//! Stages the tracked changes (`git add -u`; with `--staged`, the index as
//! it is), then commits with machine-readable trailers
//! ([`yonk_core::trailers`]):
//!
//! ```text
//! fix: cap the cart total
//!
//! Yonk-Entities: src/cart.ts::total, src/cart.ts::Cart.add
//! Yonk-Intent: fix: cap the cart total
//! Bead: yonk-42
//! ```
//!
//! `Yonk-Entities` lists what `yonk diff --staged` lists (each changed
//! entity as `path::name`); `Yonk-Intent` is the message's first line, or
//! `--intent`; `Bead` is `--bead`. Conflict packets show each side's
//! `Yonk-Intent` instead of its subject. `--dry-run` prints the message
//! without staging or committing. Exit 1 when there is nothing to save.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::entity_diff::FileDiff;
use yonk_core::trailers::{self, Trailers};

use crate::gitread;

#[derive(Args, Debug)]
pub struct SaveArgs {
    /// The commit message; its first line is the subject and, without
    /// `--intent`, the `Yonk-Intent:` trailer.
    pub message: String,
    /// The bead this commit belongs to (`Bead:` trailer).
    #[arg(long, value_name = "ID")]
    pub bead: Option<String>,
    /// The `Yonk-Intent:` line, when it should differ from the subject.
    #[arg(long, value_name = "LINE")]
    pub intent: Option<String>,
    /// Commit the index as it is instead of staging every tracked change.
    #[arg(long)]
    pub staged: bool,
    /// Print the result as JSON.
    #[arg(long)]
    pub json: bool,
    /// Set by the global `--dry-run`: print the message, stage and commit nothing.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

pub fn run(args: SaveArgs) -> Result<ExitCode> {
    let subject = args.message.lines().map(str::trim).find(|l| !l.is_empty());
    let Some(subject) = subject.map(str::to_owned) else {
        bail!("the commit message is empty");
    };
    if let Some(b) = &args.bead {
        if b.trim().is_empty() || b.chars().any(char::is_whitespace) {
            bail!("invalid bead id `{b}`");
        }
    }
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top = gitread::git(&cwd, &["rev-parse", "--show-toplevel"])
        .context("not inside a git repository")?;
    let top = PathBuf::from(top.trim());

    // What the commit will record: the index after `git add -u` (or as it
    // is), i.e. HEAD against the worktree's tracked files for a dry run.
    let diffs = if args.staged {
        crate::diff_cmd::entity_diffs(&top, &top, None, true)?
    } else if args.dry_run {
        // On an unborn branch, compare the worktree with the empty tree.
        let base = match gitread::git(&top, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
            Ok(_) => "HEAD".to_owned(),
            Err(_) => gitread::git(&top, &["hash-object", "-t", "tree", "--stdin"])?
                .trim()
                .to_owned(),
        };
        crate::diff_cmd::entity_diffs(&top, &top, Some(&base), false)?
    } else {
        gitread::git(&top, &["add", "-u", "--", "."]).context("staging tracked changes")?;
        crate::diff_cmd::entity_diffs(&top, &top, None, true)?
    };
    let t = Trailers {
        entities: entity_names(&diffs),
        intent: Some(args.intent.clone().unwrap_or_else(|| subject.clone())),
        bead: args.bead.clone(),
    };
    let message = trailers::append(&args.message, &t);

    if diffs.is_empty() {
        let doc = document(&args, None, &subject, &t, &message);
        if args.json {
            crate::json_out::print(&doc);
        } else {
            eprintln!(
                "yonk save: nothing to save ({})",
                if args.staged {
                    "nothing staged"
                } else {
                    "no tracked changes"
                }
            );
        }
        return Ok(ExitCode::from(1));
    }

    let commit = if args.dry_run {
        None
    } else {
        Some(commit(&top, &message)?)
    };
    if args.json {
        crate::json_out::print(&document(&args, commit.as_deref(), &subject, &t, &message));
    } else {
        let mut out = String::new();
        match &commit {
            Some(c) => out.push_str(&format!("saved {}: {subject}\n", short(c))),
            None => out.push_str("would commit (dry run):\n"),
        }
        for line in trailers::format(&t).lines() {
            out.push_str(&format!("  {line}\n"));
        }
        let _ = std::io::stdout().lock().write_all(out.as_bytes());
    }
    Ok(ExitCode::SUCCESS)
}

/// Each changed entity as `path::name`, in diff order, without duplicates.
fn entity_names(diffs: &[(String, FileDiff)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (path, diff) in diffs {
        for d in &diff.entities {
            let name = format!("{path}::{}", d.name);
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// `git commit` with `message` (hooks run); the new commit's id.
fn commit(top: &Path, message: &str) -> Result<String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(top)
        .args(["commit", "-q", "--cleanup=whitespace", "-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git (is it installed?)")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(message.as_bytes())
            .context("writing the commit message to git")?;
    }
    let out = child.wait_with_output().context("waiting for git commit")?;
    if !out.status.success() {
        bail!(
            "git commit failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(gitread::git(top, &["rev-parse", "HEAD"])?.trim().to_owned())
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn document(
    args: &SaveArgs,
    commit: Option<&str>,
    subject: &str,
    t: &Trailers,
    message: &str,
) -> Value {
    let mut v = json!({
        "schema": "yonk/save",
        "schema_version": crate::json_out::SCHEMA_VERSION,
        "saved": commit.is_some(),
        "dry_run": args.dry_run,
        "commit": commit,
        "subject": subject,
        "intent": t.intent,
        "bead": t.bead,
        "entities": t.entities,
        "message": message,
    });
    v.sort_all_objects();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::entity_diff::diff_file;

    #[test]
    fn entity_names_are_path_qualified_and_deduplicated() {
        let old = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
        let new = "def a():\n    return 10\n\n\ndef c():\n    return 3\n";
        let d = diff_file("src/m.py", Some(old.as_bytes()), Some(new.as_bytes()));
        let diffs = vec![
            ("src/m.py".to_string(), d.clone()),
            ("src/m.py".to_string(), d),
        ];
        let names = entity_names(&diffs);
        assert!(names.contains(&"src/m.py::a".to_string()), "{names:?}");
        assert!(names.contains(&"src/m.py::b".to_string()), "{names:?}");
        assert!(names.contains(&"src/m.py::c".to_string()), "{names:?}");
        assert_eq!(names.len(), 3, "{names:?}");
    }

    #[test]
    fn short_never_panics() {
        assert_eq!(short("abcdef0123"), "abcdef0");
        assert_eq!(short("ab"), "ab");
    }
}
