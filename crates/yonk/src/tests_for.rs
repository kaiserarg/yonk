//! `yonk tests-for <path>::<entity> [--json | --cmd]`: the tests that reach
//! one function, from the static entity-to-test map (`yonk_core::verify`),
//! so an agent can run them right after editing it. Bead yonk-85m.10.
//!
//! Test ids are the ones `yonk verify --list` prints: the test file path for
//! Vitest, Jest and pytest (a valid pytest node id), the package (`./dir`,
//! prefixed `module:` outside the repo root module) for `go test`. `--cmd`
//! prints the runner commands `yonk verify` would run, one per line.
//!
//! `<path>` is relative to the current directory or to the repo root; with
//! no `::<entity>` the whole file counts as changed. An entity the file
//! doesn't define widens to the whole file, as in `yonk verify`. Exit codes:
//! 0 listed (possibly nothing), 1 error (bad target, or a path the map has
//! no file for: its tests are unknown, so run them all).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{anyhow, bail, Context, Result};
use clap::Args;
use serde_json::json;
use yonk_core::verify::{ChangedEntity, TestFile, TestMap};

use crate::verify_cmd::{self, Mode, Plan};

#[derive(Args, Debug)]
pub struct TestsForArgs {
    /// `<path>::<entity>` (members as `Class.member`), or `<path>` for the whole file.
    pub target: String,
    /// Print `{target, tests: [{id, path, framework}]}` as JSON.
    #[arg(long, conflicts_with = "cmd")]
    pub json: bool,
    /// Print runnable commands (`cd <dir> && <runner> <tests>`) instead of ids.
    #[arg(long)]
    pub cmd: bool,
}

pub fn run(args: TestsForArgs) -> Result<ExitCode> {
    match tests_for(&args) {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(err) => {
            eprintln!("yonk tests-for: {err:#}");
            Ok(ExitCode::from(1))
        }
    }
}

fn tests_for(args: &TestsForArgs) -> Result<()> {
    let (path, entity) = parse_target(&args.target)?;
    let cwd = std::env::current_dir().context("reading current directory")?;
    let root = repo_root(&cwd);
    let rel = repo_relative(&root, &cwd, path);
    let change = match entity {
        Some(name) => ChangedEntity::entity(rel.clone(), name),
        None => ChangedEntity::file(rel.clone()),
    };
    let map = TestMap::build_cached(&root)
        .with_context(|| format!("building the test map of {}", root.display()))?;
    let selection = map.affected(std::slice::from_ref(&change));
    if !selection.unmapped.is_empty() {
        bail!(
            "`{rel}` is not in the test map (missing, or a language it does not cover); \
             its tests are unknown, run them all"
        );
    }
    let tests = selection.tests;

    if args.json {
        let items: Vec<_> = tests
            .iter()
            .map(|t| {
                json!({
                    "id": verify_cmd::test_id(&root, t),
                    "path": t.path,
                    "framework": t.framework,
                })
            })
            .collect();
        let out = json!({
            "target": { "path": rel, "entity": entity },
            "tests": items,
        });
        crate::json_out::print(&crate::json_out::stamp("tests-for", out));
    } else if args.cmd {
        for line in command_lines(&root, tests) {
            println!("{line}");
        }
    } else {
        let ids: BTreeSet<String> = tests
            .iter()
            .map(|t| verify_cmd::test_id(&root, t))
            .collect();
        for id in ids {
            println!("{id}");
        }
    }
    Ok(())
}

/// Split `path::entity` (the entity may itself hold `::`).
fn parse_target(target: &str) -> Result<(&str, Option<&str>)> {
    let (path, entity) = match target.split_once("::") {
        Some((p, e)) => (p, Some(e)),
        None => (target, None),
    };
    if path.is_empty() || entity.is_some_and(str::is_empty) {
        return Err(anyhow!(
            "expected <path>::<entity> or <path>, got `{target}`"
        ));
    }
    Ok((path, entity))
}

/// The repo's top level, or `cwd` outside a git repo.
fn repo_root(cwd: &Path) -> PathBuf {
    Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| PathBuf::from(s.trim_end_matches(['\n', '\r'])))
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| cwd.to_path_buf())
}

/// `path` relative to `root`, with `/` separators: taken relative to `cwd`
/// when that names a file inside the repo, else as already repo-relative.
fn repo_relative(root: &Path, cwd: &Path, path: &str) -> String {
    let from_cwd = std::fs::canonicalize(cwd.join(path)).ok();
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let rel = from_cwd
        .as_deref()
        .and_then(|p| p.strip_prefix(&root).ok())
        .map(|p| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        });
    rel.unwrap_or_else(|| {
        let mut p = path.replace('\\', "/");
        while let Some(rest) = p.strip_prefix("./") {
            p = rest.to_string();
        }
        p
    })
}

/// One shell line per runner invocation, as `yonk verify` would run them.
fn command_lines(root: &Path, tests: Vec<TestFile>) -> Vec<String> {
    if tests.is_empty() {
        return Vec::new();
    }
    let plan = Plan {
        base: String::new(),
        mode: Mode::Selected,
        reason: None,
        changed: Vec::new(),
        unmapped: Vec::new(),
        total_tests: tests.len(),
        tests,
    };
    verify_cmd::commands(root, &plan)
        .into_iter()
        .map(|c| {
            let run = std::iter::once(c.program.as_str())
                .chain(c.args.iter().map(String::as_str))
                .map(shell_quote)
                .collect::<Vec<_>>()
                .join(" ");
            if c.dir.is_empty() {
                run
            } else {
                format!("cd {} && {run}", shell_quote(&c.dir))
            }
        })
        .collect()
}

/// `s` as one POSIX shell word.
fn shell_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=,:@+%".contains(c));
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_parse() {
        assert_eq!(parse_target("a.ts::f").unwrap(), ("a.ts", Some("f")));
        assert_eq!(parse_target("a.rs::m::f").unwrap(), ("a.rs", Some("m::f")));
        assert_eq!(parse_target("a.ts").unwrap(), ("a.ts", None));
        for bad in ["", "::f", "a.ts::"] {
            assert!(parse_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn shell_words() {
        let cases = [
            ("tests/a.test.ts", "tests/a.test.ts"),
            ("-Dtest=a.B,c.D", "-Dtest=a.B,c.D"),
            ("a b", "'a b'"),
            ("it's", r"'it'\''s'"),
            ("$HOME", "'$HOME'"),
            ("", "''"),
        ];
        for (input, want) in cases {
            assert_eq!(shell_quote(input), want, "{input}");
        }
    }
}
