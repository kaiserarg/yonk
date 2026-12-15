//! `yonk land`: ship a branch in one call. Bead yonk-5ns.7.
//!
//! Runs `yonk sync` (`sync_cmd.rs`), then, in order and stopping at the
//! first failure:
//!
//! 1. the project's check, if `yonk.toml` has one:
//!    ```toml
//!    [land]
//!    check = "cargo test"
//!    ```
//!    run with `sh -c` at the repository root;
//! 2. `git push -u <remote> <branch>`: never forced, so a remote branch with
//!    commits this one lacks stops the run with the next step;
//! 3. with `gh` on `PATH` (and no `--no-pr`): `gh pr view <branch>`, and if
//!    no PR is open, `gh pr create --base <onto> --head <branch>` with the
//!    last commit's subject as title and a `Bead: <id>` line taken from an
//!    `agent/<id>` branch name (or `--bead`); an open PR is already updated
//!    by the push;
//! 4. `git stash pop` when `--save` stashed changes.
//!
//! When the upstream holds a squash of this branch's stacked parent (bead
//! yonk-367i, [`crate::sync_pr::absorbed_parent_tip`]), sync's merge is made
//! over the parent's tip instead of the recorded merge base: `git merge-tree
//! --merge-base=<tip>`, committed with both heads as parents and taken with
//! `git merge --ff-only`. A conflict there changes nothing and stops with the
//! files, since the recorded-base merge would re-add lines this branch
//! deleted from its parent.
//!
//! A semantic break found by sync's check stops it before the push. It
//! refuses to land the branch it would merge into (`--onto`), on top of
//! sync's refusals. `--dry-run` prints every command and changes nothing.

use std::path::Path;
use std::process::ExitCode;

use anyhow::Result;
use clap::Args;

use crate::sync_cmd::{
    execute, git_out, preflight, refusal, restore_step, sync_steps, Action, Ctx, Outcome, Refusal,
    Report, Step, StepResult, SyncOpts,
};
use crate::sync_pr::{absorbed_parent_tip, merge_over, TipMerge};

#[derive(Args, Debug)]
pub struct LandArgs {
    #[command(flatten)]
    pub opts: SyncOpts,
    /// Push only: don't open or update a PR with `gh`.
    #[arg(long)]
    pub no_pr: bool,
    /// Bead id for the PR's `Bead:` line. Default: from an `agent/<id>` branch.
    #[arg(long, value_name = "ID")]
    pub bead: Option<String>,
}

pub fn run(args: LandArgs) -> Result<ExitCode> {
    let opts = &args.opts;
    let mut report = Report::new("land", opts);
    match plan(&args) {
        Err(r) => report.refuse(r),
        Ok((ctx, sync, rest)) => {
            report.set_ctx(&ctx);
            run_sync(&ctx, &sync, opts.dry_run, &mut report);
            if report.outcome == Outcome::Breaks && !report.stopped {
                let next = report.next_step.take().unwrap_or_default();
                report.stop(Outcome::Breaks, format!("{next}; nothing was pushed"));
            }
            if !report.stopped {
                execute(&ctx, &rest, opts.dry_run, &mut report);
                if !report.stopped && !opts.dry_run {
                    report.outcome = Outcome::Landed;
                }
            }
        }
    }
    Ok(report.finish(opts.json))
}

/// Runs sync's steps, with the merge made over the absorbed parent tip when
/// the upstream holds a squash of this branch's stacked parent. Without one
/// (or with `--rebase`) this is sync's plan unchanged.
fn run_sync(ctx: &Ctx, sync: &[Step], dry_run: bool, report: &mut Report) {
    let Some(at) = sync.iter().position(|s| s.name == "merge") else {
        execute(ctx, sync, dry_run, report);
        return;
    };
    execute(ctx, &sync[..at], dry_run, report);
    if report.stopped {
        return;
    }
    let upstream = git_out(
        &ctx.top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{}^{{commit}}", ctx.upstream),
        ],
    )
    .ok();
    let tip = upstream
        .as_deref()
        .and_then(|u| absorbed_parent_tip(&ctx.top, u, &ctx.head).map(|t| (u, t)));
    let Some((upstream, tip)) = tip else {
        execute(ctx, &sync[at..], dry_run, report);
        return;
    };
    let short = &tip[..tip.len().min(12)];
    let why = format!(
        "{} holds a squash of this branch's parent: merged over its tip {short}, not the recorded merge base",
        ctx.upstream
    );
    let command = format!(
        "git merge-tree --write-tree --merge-base={tip} HEAD {}",
        ctx.upstream
    );
    if dry_run {
        report.steps.push(StepResult {
            name: "merge",
            command,
            status: "planned",
            detail: Some(format!("{why}; then `git merge --ff-only` to that merge")),
        });
        execute(ctx, &sync[at + 1..], dry_run, report);
        return;
    }
    let failed = |report: &mut Report, command: String, detail: String| {
        report.steps.push(StepResult {
            name: "merge",
            command,
            status: "failed",
            detail: Some(detail),
        });
    };
    match merge_over(&ctx.top, &[], &tip, &ctx.head, upstream) {
        Ok(TipMerge::Clean(tree)) => {
            let msg = format!(
                "Merge remote-tracking branch '{}' into {}",
                ctx.upstream, ctx.branch
            );
            let args = [
                "commit-tree",
                tree.as_str(),
                "-p",
                ctx.head.as_str(),
                "-p",
                upstream,
                "-m",
                msg.as_str(),
            ];
            let commit = match git_out(&ctx.top, &args) {
                Ok(c) => c,
                Err(e) => {
                    failed(report, format!("git {}", args[..2].join(" ")), e);
                    report.stop(
                        Outcome::Failed,
                        "git commit-tree failed (see above; a missing user.name/user.email is a common cause); nothing changed".into(),
                    );
                    return;
                }
            };
            let step = Step {
                name: "merge",
                action: Action::Git(vec!["merge".into(), "--ff-only".into(), commit]),
            };
            execute(ctx, std::slice::from_ref(&step), false, report);
            if let Some(last) = report.steps.last_mut().filter(|s| s.name == "merge") {
                last.detail = Some(match last.detail.take() {
                    Some(d) => format!("{why}; {d}"),
                    None => why,
                });
            }
            if !report.stopped {
                execute(ctx, &sync[at + 1..], false, report);
            }
        }
        Ok(TipMerge::Conflict { paths, .. }) => {
            failed(
                report,
                command,
                format!("{why}; {} file(s) conflict", paths.len()),
            );
            report.conflicts = paths;
            report.stop(
                Outcome::Conflict,
                format!(
                    "nothing changed. Replay only this branch's own commits onto the squash: `git rebase --onto {} {short}`, resolve, then `yonk land` again (a plain `git merge {}` would merge over the older base and can bring back lines this branch deleted from its parent)",
                    ctx.upstream, ctx.upstream
                ),
            );
        }
        Err(e) => {
            failed(report, command, e);
            report.stop(
                Outcome::Failed,
                "git merge-tree failed (see above); nothing changed".into(),
            );
        }
    }
}

/// Preflight plus the plan: sync's steps, then land's own.
fn plan(args: &LandArgs) -> Result<(Ctx, Vec<Step>, Vec<Step>), Refusal> {
    let opts = &args.opts;
    let ctx = preflight(opts)?;
    if ctx.branch == ctx.onto {
        return Err(refusal(
            "on-base-branch",
            format!("{} is the branch land merges into", ctx.branch),
            "land ships a feature branch: `git switch -c <branch>` (e.g. agent/<bead-id>), then `yonk land`; or pass --onto <base>".into(),
        ));
    }
    let check = land_check(&ctx.top)?;
    let sync = sync_steps(&ctx, opts, false);
    let mut rest = Vec::with_capacity(4);
    if let Some(cmd) = check {
        rest.push(Step {
            name: "land-check",
            action: Action::Shell(cmd),
        });
    }
    rest.push(Step {
        name: "push",
        action: Action::Git(vec![
            "push".into(),
            "-u".into(),
            ctx.remote.clone(),
            ctx.branch.clone(),
        ]),
    });
    if !args.no_pr {
        let title = git_out(&ctx.top, &["log", "-1", "--format=%s", &ctx.head])
            .ok()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| ctx.branch.clone());
        let bead = args.bead.clone().or_else(|| bead_from_branch(&ctx.branch));
        rest.push(Step {
            name: "pr",
            action: Action::Pr {
                base: ctx.onto.clone(),
                branch: ctx.branch.clone(),
                title,
                body: pr_body(bead.as_deref()),
            },
        });
    }
    if ctx.dirty {
        rest.push(restore_step());
    }
    Ok((ctx, sync, rest))
}

/// The PR description `yonk land` opens a PR with.
fn pr_body(bead: Option<&str>) -> String {
    match bead {
        Some(id) => format!("Bead: {id}"),
        None => "Opened by `yonk land`.".to_string(),
    }
}

/// The bead id of an `agent/<id>` branch (`agent/yonk-5ns.7` -> `yonk-5ns.7`).
fn bead_from_branch(branch: &str) -> Option<String> {
    let id = branch.strip_prefix("agent/")?;
    let (prefix, rest) = id.split_once('-')?;
    let ok = !prefix.is_empty()
        && prefix.bytes().all(|b| b.is_ascii_alphanumeric())
        && !rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    ok.then(|| id.to_string())
}

/// The `[land] check` command from `<top>/yonk.toml`, if any.
fn land_check(top: &Path) -> Result<Option<String>, Refusal> {
    let path = top.join("yonk.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(refusal(
                "io",
                format!("reading {}: {e}", path.display()),
                "fix the file's permissions, or remove it".into(),
            ))
        }
    };
    parse_land_check(&text).map_err(|msg| {
        refusal(
            "invalid-config",
            format!("yonk.toml: {msg}"),
            "write it as `[land]` then `check = \"<shell command>\"`".into(),
        )
    })
}

/// A small reader for the one key yonk needs: `check` in the `[land]` table,
/// a basic (`"..."`) or literal (`'...'`) string.
fn parse_land_check(text: &str) -> Result<Option<String>, String> {
    let mut section = String::new();
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(rest) = t.strip_prefix('[') {
            let name = rest.split(']').next().unwrap_or("");
            section = name.trim().to_string();
            continue;
        }
        if section != "land" {
            continue;
        }
        let Some((key, value)) = t.split_once('=') else {
            continue;
        };
        if key.trim() != "check" {
            continue;
        }
        let value = value.trim();
        let parsed = if let Some(v) = value.strip_prefix('\'') {
            v.split_once('\'').map(|(s, _)| s.to_string())
        } else if let Some(v) = value.strip_prefix('"') {
            basic_string(v)
        } else {
            None
        };
        return match parsed {
            Some(cmd) if !cmd.trim().is_empty() => Ok(Some(cmd)),
            Some(_) => Err(format!("line {}: [land] check is empty", n + 1)),
            None => Err(format!(
                "line {}: [land] check must be a quoted string",
                n + 1
            )),
        };
    }
    Ok(None)
}

/// The body of a TOML basic string after its opening quote, up to the
/// closing one; `None` if it is not closed on this line.
fn basic_string(v: &str) -> Option<String> {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_land_check() {
        let cases: &[(&str, Result<Option<&str>, ()>)] = &[
            ("", Ok(None)),
            ("[land]\n", Ok(None)),
            ("[other]\ncheck = \"x\"\n", Ok(None)),
            ("[land]\ncheck = \"cargo test\"\n", Ok(Some("cargo test"))),
            (
                "# c\n[land]\n  check=\"a \\\"b\\\"\" # note\n",
                Ok(Some("a \"b\"")),
            ),
            ("[land]\ncheck = 'make test' # x\n", Ok(Some("make test"))),
            (
                "[a]\nx = 1\n[ land ]\nother = 2\ncheck = 'go test ./...'\n",
                Ok(Some("go test ./...")),
            ),
            ("[land]\ncheck = cargo test\n", Err(())),
            ("[land]\ncheck = \"open\n", Err(())),
            ("[land]\ncheck = \"\"\n", Err(())),
        ];
        for (text, want) in cases {
            let got = parse_land_check(text).map_err(|_| ());
            assert_eq!(got, want.map(|o| o.map(str::to_string)), "{text:?}");
        }
    }

    #[test]
    fn bead_comes_from_agent_branches_only() {
        for (branch, want) in [
            ("agent/yonk-5ns.7", Some("yonk-5ns.7")),
            ("agent/yonk-abc", Some("yonk-abc")),
            ("agent/fix", None),
            ("feature/yonk-abc", None),
            ("agent/yonk-a b", None),
            ("main", None),
        ] {
            assert_eq!(bead_from_branch(branch).as_deref(), want, "{branch}");
        }
        assert_eq!(pr_body(Some("yonk-x")), "Bead: yonk-x");
        assert!(!pr_body(None).contains("Bead:"));
    }
}
