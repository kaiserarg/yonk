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
/// a basic (`"..."`) or literal (`'...'`) string on one line.
///
/// A misread file would land a change without its check, so it reads every
/// statement to the end of the file, and refuses text it can't follow and
/// every other way to spell the key (`land.check`, `land = {..}`, `[[land]]`).
fn parse_land_check(text: &str) -> Result<Option<String>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // `at` is always a suffix of `text`.
    let fail = |at: &str, msg: &str| {
        let before = &text[..text.len() - at.len()];
        format!("line {}: {msg}", before.matches('\n').count() + 1)
    };
    const INVALID: &str = "not valid TOML";
    let bytes = text.as_bytes();
    let control = bytes.iter().enumerate().position(|(i, b)| match b {
        b'\t' | b'\n' => false,
        b'\r' => bytes.get(i + 1) != Some(&b'\n'),
        b => b.is_ascii_control(),
    });
    if let Some(i) = control {
        return Err(fail(&text[i..], "control character, not valid TOML"));
    }

    let (mut in_root, mut in_land, mut seen_land) = (true, false, false);
    let mut check = None;
    let mut rest = text;
    loop {
        // Every `\r` left is part of a `\r\n`.
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
        if rest.is_empty() {
            return Ok(check);
        }
        if rest.starts_with('#') {
            rest = skip_comment(rest);
            continue;
        }
        let at = rest;
        let after = if at.starts_with('[') {
            let (path, array, after) = table_header(at).ok_or_else(|| fail(at, INVALID))?;
            let is_land = path.len() == 1 && path[0] == "land";
            if is_land && array {
                return Err(fail(at, "write `[land]`, not `[[land]]`"));
            }
            if is_land && seen_land {
                return Err(fail(at, "second [land] table"));
            }
            if path.len() > 1 && path[0] == "land" && path[1] == "check" {
                return Err(fail(at, "[land] check must be a quoted string"));
            }
            in_root = false;
            in_land = is_land;
            seen_land |= is_land;
            after
        } else {
            let (path, value) = key_path(at)
                .and_then(|(path, r)| Some((path, skip_blanks(r.strip_prefix('=')?))))
                .ok_or_else(|| fail(at, INVALID))?;
            if in_root && path[0] == "land" {
                return Err(fail(at, "`land` must be a `[land]` table"));
            }
            if in_land && path[0] == "check" {
                if check.is_some() {
                    return Err(fail(at, "second [land] check"));
                }
                let (cmd, after) = one_line_string(value)
                    .filter(|_| path.len() == 1)
                    .ok_or_else(|| fail(at, "[land] check must be a quoted string"))?;
                if cmd.trim().is_empty() {
                    return Err(fail(at, "[land] check is empty"));
                }
                check = Some(cmd);
                after
            } else {
                skip_value(value).ok_or_else(|| fail(at, INVALID))?
            }
        };
        // Only a comment may follow a statement on its line.
        rest = skip_comment(skip_blanks(after));
        if !(rest.is_empty() || rest.starts_with('\n') || rest.starts_with("\r\n")) {
            return Err(fail(at, INVALID));
        }
    }
}

/// TOML's only blanks are space and tab, unlike `str::trim`'s.
fn skip_blanks(s: &str) -> &str {
    s.trim_start_matches([' ', '\t'])
}

/// `s` from the end of its line if it starts with a comment, else `s`.
fn skip_comment(s: &str) -> &str {
    if s.starts_with('#') {
        &s[s.find('\n').unwrap_or(s.len())..]
    } else {
        s
    }
}

/// `[path]` or `[[path]]` (`true`), and the text after it.
fn table_header(s: &str) -> Option<(Vec<String>, bool, &str)> {
    let (s, close) = match s.strip_prefix("[[") {
        Some(s) => (s, "]]"),
        None => (s.strip_prefix('[')?, "]"),
    };
    let (path, rest) = key_path(s)?;
    Some((path, close == "]]", rest.strip_prefix(close)?))
}

/// A dotted key (never empty), and the text after it and its blanks.
fn key_path(mut s: &str) -> Option<(Vec<String>, &str)> {
    let mut path = Vec::with_capacity(2);
    loop {
        s = skip_blanks(s);
        let (segment, rest) = if s.starts_with(['"', '\'']) {
            one_line_string(s)?
        } else {
            let bare = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
            let end = s.find(|c| !bare(c)).unwrap_or(s.len());
            if end == 0 {
                return None;
            }
            (s[..end].to_string(), &s[end..])
        };
        path.push(segment);
        s = skip_blanks(rest);
        match s.strip_prefix('.') {
            Some(rest) => s = rest,
            None => return Some((path, s)),
        }
    }
}

/// A `"..."` or `'...'` string closed on its line, and the text after it.
/// `None` for a multi-line (`"""` or `'''`) one.
fn one_line_string(s: &str) -> Option<(String, &str)> {
    if s.starts_with("\"\"\"") || s.starts_with("'''") {
        return None;
    }
    if let Some(body) = s.strip_prefix('"') {
        return basic_string(body);
    }
    let (body, rest) = s.strip_prefix('\'')?.split_once('\'')?;
    (!body.contains('\n')).then(|| (body.to_string(), rest))
}

/// The body of a TOML basic string after its opening quote, up to the
/// closing one, and the text after that; `None` if it is not closed on this
/// line.
fn basic_string(v: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some((out, chars.as_str())),
            '\n' => return None,
            '\\' => out.push(match chars.next()? {
                'b' => '\u{8}',
                't' => '\t',
                'n' => '\n',
                'f' => '\u{c}',
                'r' => '\r',
                c @ ('"' | '\\') => c,
                'u' => hex_char(&mut chars, 4)?,
                'U' => hex_char(&mut chars, 8)?,
                _ => return None,
            }),
            c => out.push(c),
        }
    }
    None
}

/// The character whose code is the next `digits` (at most 8) hex digits.
fn hex_char(chars: &mut std::str::Chars, digits: u32) -> Option<char> {
    let mut code = 0u32;
    for _ in 0..digits {
        code = (code << 4) | chars.next()?.to_digit(16)?;
    }
    char::from_u32(code)
}

/// The text after a string of any of TOML's four kinds.
fn skip_string(s: &str) -> Option<&str> {
    let (quote, mut rest) = if let Some(rest) = s.strip_prefix("\"\"\"") {
        ('"', rest)
    } else if let Some(rest) = s.strip_prefix("'''") {
        ('\'', rest)
    } else {
        return one_line_string(s).map(|(_, rest)| rest);
    };
    let close = if quote == '"' { "\"\"\"" } else { "'''" };
    loop {
        if let Some(mut after) = rest.strip_prefix(close) {
            // The body may end in one or two quotes of its own.
            for _ in 0..2 {
                after = after.strip_prefix(quote).unwrap_or(after);
            }
            return Some(after);
        }
        let mut chars = rest.chars();
        if chars.next()? == '\\' && quote == '"' {
            chars.next()?;
        }
        rest = chars.as_str();
    }
}

/// The text after a value yonk doesn't need. Loose about what the value
/// says, strict about where it ends: an unclosed bracket must not swallow the
/// `check` below it.
fn skip_value(s: &str) -> Option<&str> {
    // Numbers, booleans and dates (`1979-05-27 07:32:00`).
    let scalar = |c: char| c.is_ascii_alphanumeric() || "+-._: ".contains(c);
    if s.starts_with(['"', '\'']) {
        return skip_string(s);
    }
    if !s.starts_with(['[', '{']) {
        let end = s.find(['#', '\n']).unwrap_or(s.len());
        let value = s[..end].trim_end_matches([' ', '\t', '\r']);
        return (!value.is_empty() && value.chars().all(scalar)).then(|| &s[end..]);
    }
    let mut closers = Vec::new();
    let mut rest = s;
    loop {
        let c = rest.chars().next()?;
        let in_table = closers.last() == Some(&'}');
        match c {
            '"' | '\'' => {
                rest = skip_string(rest)?;
                continue;
            }
            '#' => {
                rest = skip_comment(rest);
                continue;
            }
            '[' => closers.push(']'),
            '{' => closers.push('}'),
            ']' | '}' => {
                if closers.pop() != Some(c) {
                    return None;
                }
            }
            '=' if in_table => {}
            '\n' if !in_table => {}
            ',' | '\t' | '\r' => {}
            c if scalar(c) => {}
            _ => return None,
        }
        rest = &rest[c.len_utf8()..];
        if closers.is_empty() {
            return Some(rest);
        }
    }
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

/// Checks [`parse_land_check`] against the model that wrote each text: no TOML
/// parser is in the dependency tree to compare with.
#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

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

    const LAND: [&str; 5] = [
        "[land]",
        "[ land\t] # the [land] table",
        "[\"land\"]",
        "['land']",
        r#"["l\u0061nd"]"#,
    ];
    const CHECK: [&str; 4] = ["check", "\"check\"", "'check'", r#""\U00000063heck""#];
    const EQUALS: [&str; 4] = [" = ", "=", "\t=\t", "  =  "];
    const DECOY: &str = "check = \"decoy\"\n";

    #[derive(Clone, Debug)]
    struct Check {
        cmd: String,
        key: usize,
        equals: usize,
        /// Write a literal string, if `cmd` can be one.
        literal: bool,
        /// How to write each character of a basic string, cycled.
        escapes: Vec<u8>,
        note: bool,
    }

    #[derive(Clone, Debug)]
    struct Land {
        name: usize,
        before: Vec<u8>,
        check: Option<Check>,
        after: Vec<u8>,
    }

    /// A table that is not `[land]`.
    #[derive(Clone, Debug)]
    struct Other {
        kind: u8,
        decoy: bool,
        body: Vec<u8>,
    }

    /// A valid `yonk.toml`. Filler kinds are numbers; see [`filler`].
    #[derive(Clone, Debug)]
    struct Model {
        bom: bool,
        crlf: bool,
        final_newline: bool,
        root: Vec<u8>,
        root_decoy: bool,
        before: Vec<Other>,
        land: Option<Land>,
        after: Vec<Other>,
    }

    struct Rendered {
        text: String,
        /// Where the `check` statement starts, if there is one.
        check_at: Option<usize>,
        want: Option<String>,
    }

    const FILLERS: u8 = 14;
    const MULTI_LINE: std::ops::Range<u8> = 4..7;

    /// One statement that sets nothing yonk reads; `n` makes its key unique.
    fn filler(kind: u8, n: usize) -> String {
        match kind {
            0 => format!("k{n} = {n}"),
            1 => format!("k{n} = 1979-05-27 07:32:00 # \"note\" [x]"),
            2 => format!(r#"k{n} = "a \"b\" # no \\""#),
            3 => format!(r#"'k{n}' = 'C:\dir # "x\'"#),
            // Lines that start with `[`, and strings that hold brackets.
            4 => format!("k{n} = [\n[\"a\"], # ] \"\n  [\n'b]'],\n]"),
            5 => format!(
                "k{n} = \"\"\"\n[land]\ncheck = \"decoy\"\n\\\"\"\" x \"\"\n[y\n\"\"\"\"\" # end"
            ),
            6 => format!("k{n} = '''\n[land]\ncheck = 'decoy'\n[x\\'''''"),
            7 => format!("k{n} = {{ check = \"decoy\", 'b' = [1, {{}}] }}"),
            8 => "# check = \"it's [land".into(),
            9 => String::new(),
            10 => format!("check{n} = \"decoy\""),
            11 => format!("\"{n}.check\" = \"decoy\""),
            12 => format!("k{n} . check = \"decoy\""),
            _ => format!("\tk{n} = true \t"),
        }
    }

    fn other_table(kind: u8, n: usize) -> String {
        match kind {
            0 => format!("[t{n}]"),
            1 => format!("[[t{n}]] # [land]"),
            2 => format!("[land.sub{n}]"),
            3 => format!("[\"land.{n}\"]"),
            4 => format!("[ t{n} . land ]"),
            _ => format!("[Land.x{n}]"),
        }
    }

    fn can_be_literal(cmd: &str) -> bool {
        !cmd.chars()
            .any(|c| c == '\'' || (c.is_ascii_control() && c != '\t'))
    }

    fn basic(cmd: &str, escapes: &[u8]) -> String {
        let mut out = String::from("\"");
        for (c, &e) in cmd.chars().zip(escapes.iter().cycle()) {
            let must = matches!(c, '"' | '\\') || (c.is_ascii_control() && c != '\t');
            if !must && e % 4 != 0 {
                out.push(c);
                continue;
            }
            let short = match c {
                '\u{8}' => Some('b'),
                '\t' => Some('t'),
                '\n' => Some('n'),
                '\u{c}' => Some('f'),
                '\r' => Some('r'),
                '"' | '\\' => Some(c),
                _ => None,
            };
            let code = u32::from(c);
            out.push_str(&match (short, e / 4) {
                (Some(s), 0 | 1) => format!("\\{s}"),
                (_, 0 | 2) if code <= 0xffff => format!("\\u{code:04x}"),
                (_, 1) if code <= 0xffff => format!("\\u{code:04X}"),
                _ => format!("\\U{code:08X}"),
            });
        }
        out.push('"');
        out
    }

    impl Check {
        fn is_literal(&self) -> bool {
            self.literal && can_be_literal(&self.cmd)
        }

        fn statement(&self) -> String {
            let value = if self.is_literal() {
                format!("'{}'", self.cmd)
            } else {
                basic(&self.cmd, &self.escapes)
            };
            let note = if self.note { " # it's \"[x]\"" } else { "" };
            format!("{}{}{value}{note}\n", CHECK[self.key], EQUALS[self.equals])
        }
    }

    impl Model {
        fn check(&self) -> Option<&Check> {
            self.land.as_ref()?.check.as_ref()
        }

        fn render(&self) -> Rendered {
            self.render_with(None)
        }

        /// `bad` is written into the text at its place.
        fn render_with(&self, bad: Option<&Bad>) -> Rendered {
            let mut n = 0;
            let mut fill = |kinds: &[u8]| -> String {
                let lines = kinds.iter().map(|&k| {
                    n += 1;
                    filler(k, n) + "\n"
                });
                lines.collect()
            };
            let at = |place: Place| match bad {
                Some(b) if b.0 == place => format!("{}\n", b.1),
                _ => String::new(),
            };
            let mut head = fill(&self.root);
            head += &at(Place::Root);
            if self.root_decoy {
                head += DECOY;
            }
            let mut id = 0;
            let mut tables = |tables: &[Other], fill: &mut dyn FnMut(&[u8]) -> String| {
                let mut out = String::new();
                for t in tables {
                    id += 1;
                    out += &format!("{}\n", other_table(t.kind, id));
                    out += &fill(&t.body);
                    if t.decoy {
                        out += DECOY;
                    }
                }
                out
            };
            head += &tables(&self.before, &mut fill);
            let mut tail = String::new();
            if let Some(land) = &self.land {
                head += &format!("{}\n", LAND[land.name]);
                head += &fill(&land.before);
                if let Some(check) = &land.check {
                    tail += &check.statement();
                }
                tail += &at(Place::InLand);
                tail += &fill(&land.after);
            }
            tail += &tables(&self.after, &mut fill);
            tail += &at(Place::End);
            if !self.final_newline {
                let last = if tail.is_empty() {
                    &mut head
                } else {
                    &mut tail
                };
                last.pop();
            }
            if self.crlf {
                head = head.replace('\n', "\r\n");
                tail = tail.replace('\n', "\r\n");
            }
            if self.bom {
                head.insert(0, '\u{feff}');
            }
            Rendered {
                check_at: self.check().map(|_| head.len()),
                want: self.check().map(|c| c.cmd.clone()),
                text: head + &tail,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Place {
        /// A root statement, in a file without `[land]`.
        Root,
        /// In `[land]`, in place of a good `check`.
        InLand,
        /// The last lines, in a file without another `[land]`.
        End,
    }

    #[derive(Debug)]
    struct Bad(Place, &'static str);

    /// Ways to set the key that yonk can't read, and text that isn't TOML.
    const BAD: &[Bad] = &[
        Bad(Place::Root, "land.check = \"a\""),
        Bad(Place::Root, "\"land\" . 'check' = \"a\""),
        Bad(Place::Root, "land = { check = \"a\" }"),
        Bad(Place::Root, "land = [{ check = \"a\" }]"),
        Bad(Place::InLand, "check.x = \"a\""),
        Bad(Place::InLand, "check \"a\""),
        Bad(Place::InLand, "check"),
        Bad(Place::InLand, "check ="),
        Bad(Place::InLand, "check: \"a\""),
        Bad(Place::InLand, "check = \"a\" junk"),
        Bad(Place::InLand, "check = 'a' 'b'"),
        Bad(Place::InLand, "check = make test"),
        Bad(Place::InLand, "check = \"open"),
        Bad(Place::InLand, "check = 'open"),
        Bad(Place::InLand, "check = \"\"\"a\"\"\""),
        Bad(Place::InLand, "check = '''a'''"),
        Bad(Place::InLand, "check = '''\na\n'''"),
        Bad(Place::InLand, r#"check = "\q""#),
        Bad(Place::InLand, r#"check = "\ud800""#),
        Bad(Place::InLand, r#"check = "\u12""#),
        Bad(Place::InLand, r#"check = "\u+123""#),
        Bad(Place::InLand, r#"check = "\U00110000""#),
        Bad(Place::InLand, "check = 7"),
        Bad(Place::InLand, "check = true"),
        Bad(Place::InLand, "check = [\"a\"]"),
        Bad(Place::InLand, "check = { a = \"b\" }"),
        Bad(Place::InLand, "check = \"\""),
        Bad(Place::InLand, "check = ' \t'"),
        Bad(Place::InLand, r#"check = "\n""#),
        Bad(Place::InLand, "check = \"a\"\ncheck = \"a\""),
        Bad(Place::InLand, "'check' = \"a\"\ncheck = 'b'"),
        Bad(Place::InLand, "check = \"a\u{1}\""),
        Bad(Place::InLand, "check = 'a\u{7f}'"),
        Bad(Place::InLand, "check = 'a' # \u{0}"),
        Bad(Place::InLand, "check\u{a0}= \"a\""),
        Bad(Place::InLand, "check =\u{a0}\"a\""),
        Bad(Place::InLand, "\u{a0}check = \"a\""),
        Bad(Place::InLand, "open = [\ncheck = \"a\"\n]"),
        Bad(Place::InLand, "open = { y = 1,\ncheck = \"a\" }"),
        Bad(Place::InLand, "open = [1}\ncheck = \"a\""),
        Bad(Place::InLand, "open = \"\ncheck = \"a\""),
        Bad(Place::End, "[[land]]\ncheck = \"a\""),
        Bad(Place::End, "[land.check]\nx = \"a\""),
        Bad(Place::End, "[land.check.x]"),
        Bad(Place::End, "[[land.'check']]"),
        Bad(Place::End, "[land\ncheck = \"a\""),
        Bad(Place::End, "[land] junk\ncheck = \"a\""),
        Bad(Place::End, "[land]]\ncheck = \"a\""),
        Bad(Place::End, "[ [land] ]\ncheck = \"a\""),
        Bad(Place::End, "[land.]\ncheck = \"a\""),
        Bad(Place::End, "[\u{a0}land]\ncheck = \"a\""),
        Bad(Place::End, "[land]\ncheck = \"a\"\n[land]"),
        Bad(Place::End, "[land]\n[\"land\"]\ncheck = \"a\""),
        Bad(Place::End, "open = \"\"\"\n[land]\ncheck = \"a\""),
    ];

    /// `model`, changed so that `bad` is the only reason to refuse it.
    fn around(model: &Model, bad: &Bad) -> Model {
        let mut model = model.clone();
        if bad.0 == Place::InLand {
            let land = model.land.get_or_insert(Land {
                name: 0,
                before: vec![],
                check: None,
                after: vec![],
            });
            land.check = None;
        } else {
            model.land = None;
        }
        model
    }

    fn command() -> impl Strategy<Value = String> {
        let piece = || {
            prop_oneof![
                4 => select(vec!["cargo test", "a", "é", "日本", "🦀", "$X", "\\n", "\\"]).prop_map(String::from),
                3 => select(vec![" ", "#", " = ", "]", "[land]", "\"", "\t", "\u{a0}", "\u{85}"]).prop_map(String::from),
                1 => select(vec!["'", "\n", "\r\n", "\u{8}", "\u{c}", "\u{1}", "\u{7f}"]).prop_map(String::from),
                1 => any::<char>().prop_map(String::from),
            ]
        };
        let pieces = || prop::collection::vec(piece(), 0..5).prop_map(|p| p.concat());
        // The middle keeps it from being blank.
        (
            pieces(),
            select(vec!["make", "\"", "\\", "#", "é"]),
            pieces(),
        )
            .prop_map(|(a, b, c)| format!("{a}{b}{c}"))
    }

    fn check() -> impl Strategy<Value = Check> {
        (
            command(),
            0..CHECK.len(),
            0..EQUALS.len(),
            any::<bool>(),
            prop::collection::vec(0u8..16, 1..8),
            any::<bool>(),
        )
            .prop_map(|(cmd, key, equals, literal, escapes, note)| Check {
                cmd,
                key,
                equals,
                literal,
                escapes,
                note,
            })
    }

    fn model() -> impl Strategy<Value = Model> {
        let fillers = || prop::collection::vec(0..FILLERS, 0..4);
        let others =
            move || {
                let other = (0u8..6, any::<bool>(), fillers())
                    .prop_map(|(kind, decoy, body)| Other { kind, decoy, body });
                prop::collection::vec(other, 0..3)
            };
        let land = (
            0..LAND.len(),
            fillers(),
            prop::option::weighted(0.85, check()),
            fillers(),
        )
            .prop_map(|(name, before, check, after)| Land {
                name,
                before,
                check,
                after,
            });
        (
            any::<[bool; 4]>(),
            fillers(),
            others(),
            prop::option::weighted(0.85, land),
            others(),
        )
            .prop_map(
                |([bom, crlf, final_newline, root_decoy], root, before, land, after)| Model {
                    bom,
                    crlf,
                    final_newline,
                    root,
                    root_decoy,
                    before,
                    land,
                    after,
                },
            )
    }

    /// `at` as a character boundary of `text`, its end included.
    fn boundary(text: &str, at: Index) -> usize {
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let i = at.index(ends.len() + 1);
        ends.get(i).copied().unwrap_or(text.len())
    }

    fn garbage() -> impl Strategy<Value = String> {
        let soup = prop_oneof![
            3 => select("\"'[]{}=#\\.,\r\n\0\t \u{a0}\u{feff}".chars().collect::<Vec<_>>())
                .prop_map(String::from),
            2 => select(vec!["[land]\n", "check", "check = ", "\"a\"", "\"\"\"", "'''", "\\u", "land"])
                .prop_map(String::from),
            1 => any::<char>().prop_map(String::from),
        ];
        let lines = model().prop_flat_map(|m| {
            let text = m.render().text;
            let lines: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
            Just(lines).prop_shuffle().prop_map(|l| l.concat())
        });
        let spliced = (
            model(),
            any::<Index>(),
            select("\"'[]{}=#\\.\r\n\0\u{a0}".chars().collect::<Vec<_>>()),
        )
            .prop_map(|(m, at, c)| {
                let mut text = m.render().text;
                text.insert(boundary(&text, at), c);
                text
            });
        let removed = (model(), any::<Index>(), any::<Index>()).prop_map(|(m, a, b)| {
            let mut text = m.render().text;
            let (a, b) = (boundary(&text, a), boundary(&text, b));
            text.replace_range(a.min(b)..a.max(b), "");
            text
        });
        prop_oneof![
            any::<String>(),
            prop::collection::vec(soup, 0..24).prop_map(|s| s.concat()),
            lines,
            spliced,
            removed,
        ]
    }

    fn valid_id() -> impl Strategy<Value = String> {
        "[A-Za-z0-9]{1,6}-[A-Za-z0-9.-]{1,10}"
    }

    fn branch() -> impl Strategy<Value = String> {
        prop_oneof![
            any::<String>(),
            any::<String>().prop_map(|s| format!("agent/{s}")),
            "agent/[a-z0-9./ _é-]{0,8}",
            "(agent|agent/agent|Agent|feature)/[a-z]{1,3}-[a-z0-9]{1,3}",
            valid_id(),
            valid_id().prop_map(|id| format!("agent/{id}")),
        ]
    }

    proptest! {
        #![proptest_config(config())]

        /// `Ok` is required, so refusing everything doesn't pass.
        #[test]
        fn reads_what_was_written(model in model()) {
            let r = model.render();
            prop_assert_eq!(parse_land_check(&r.text), Ok(r.want), "{:?}", r.text);
        }

        #[test]
        fn unreadable_forms_are_errors(model in model()) {
            for bad in BAD {
                let model = around(&model, bad);
                let good = model.render().text;
                prop_assert_eq!(parse_land_check(&good), Ok(None), "{:?}", good);
                let text = model.render_with(Some(bad)).text;
                let got = parse_land_check(&text);
                prop_assert!(got.is_err(), "{:?} gave {:?} in {:?}", bad, got, text);
            }
        }

        /// Old Mac line endings: `str::lines` sees one line, TOML no newline.
        #[test]
        fn cr_only_files_are_errors(model in model(), check in check()) {
            let mut model = around(&model, &Bad(Place::InLand, ""));
            model.crlf = false;
            if let Some(land) = &mut model.land {
                land.check = Some(check);
            }
            let text = model.render().text.replace('\n', "\r");
            prop_assert!(parse_land_check(&text).is_err(), "{:?}", text);
        }

        #[test]
        fn truncated_files_never_lose_or_shorten_the_check(model in model(), at in any::<Index>()) {
            let r = model.render();
            let cut = boundary(&r.text, at);
            let text = &r.text[..cut];
            match parse_land_check(text) {
                Ok(Some(cmd)) => prop_assert_eq!(Some(cmd), r.want, "{:?}", text),
                Ok(None) => prop_assert!(!r.check_at.is_some_and(|at| cut > at), "{:?}", text),
                Err(_) => {}
            }
        }

        #[test]
        fn garbage_never_panics(text in garbage()) {
            if let Ok(Some(cmd)) = parse_land_check(&text) {
                prop_assert!(!cmd.trim().is_empty(), "{:?}", text);
            }
        }

        #[test]
        fn bead_ids_are_never_made_up(branch in branch(), id in valid_id()) {
            if let Some(id) = bead_from_branch(&branch) {
                prop_assert_eq!(&branch, &format!("agent/{id}"));
                let (prefix, rest) = id.split_once('-').expect("an id has a dash");
                prop_assert!(!prefix.is_empty() && !rest.is_empty(), "{:?}", id);
                prop_assert!(prefix.chars().all(|c| c.is_ascii_alphanumeric()), "{:?}", id);
                prop_assert!(
                    rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'),
                    "{:?}", id
                );
            }
            prop_assert_eq!(bead_from_branch(&format!("agent/{id}")), Some(id));
        }
    }

    /// The properties above can't pass on inputs that miss the reader.
    #[test]
    fn generator_reaches_the_code() {
        const MIN: u32 = 10;
        const NAMES: [&str; 16] = [
            "command read",
            "no command",
            "basic string with an escape",
            "literal string",
            "CRLF with a command",
            "BOM with a command",
            "quoted land",
            "quoted check",
            "multi-line value before check",
            "decoy with a command",
            "truncated, command read",
            "truncated, refused",
            "garbage, accepted",
            "garbage, refused",
            "bead id",
            "no bead id",
        ];
        let counts: [Cell<u32>; NAMES.len()] = Default::default();
        let bad: Vec<Cell<u32>> = BAD.iter().map(|_| Cell::new(0)).collect();
        let add = |c: &Cell<u32>, hit: bool| c.set(c.get() + u32::from(hit));
        TestRunner::new(config())
            .run(
                &(model(), any::<Index>(), garbage(), branch()),
                |(model, at, garbage, branch)| {
                    let r = model.render();
                    let got = parse_land_check(&r.text);
                    let read = matches!(got, Ok(Some(_)));
                    let cut = parse_land_check(&r.text[..boundary(&r.text, at)]);
                    let garbage = parse_land_check(&garbage);
                    let bead = bead_from_branch(&branch).is_some();
                    let land = model.land.as_ref();
                    let written = model.check();
                    let is_multi_line = |k: &u8| MULTI_LINE.contains(k);
                    let hits: [bool; NAMES.len()] = [
                        read,
                        got == Ok(None),
                        read && written
                            .is_some_and(|c| !c.is_literal() && c.statement().contains('\\')),
                        read && written.is_some_and(Check::is_literal),
                        read && model.crlf,
                        read && model.bom,
                        read && land.is_some_and(|l| l.name >= 2),
                        read && written.is_some_and(|c| c.key >= 1),
                        read && land.is_some_and(|l| l.before.iter().any(is_multi_line)),
                        read && (model.root_decoy || model.before.iter().any(|t| t.decoy)),
                        matches!(cut, Ok(Some(_))),
                        cut.is_err(),
                        garbage.is_ok(),
                        garbage.is_err(),
                        bead,
                        !bead,
                    ];
                    for (count, hit) in counts.iter().zip(hits) {
                        add(count, hit);
                    }
                    for (count, form) in bad.iter().zip(BAD) {
                        let text = around(&model, form).render_with(Some(form)).text;
                        add(count, parse_land_check(&text).is_err());
                    }
                    Ok(())
                },
            )
            .unwrap();
        for (name, count) in NAMES.iter().zip(&counts) {
            assert!(count.get() >= MIN, "{name}: only {}", count.get());
        }
        for (form, count) in BAD.iter().zip(&bad) {
            assert!(count.get() >= MIN, "{form:?}: only {}", count.get());
        }
    }

    /// Texts the line-by-line reader this replaced got wrong. `Err(())` rows
    /// were `Ok(None)` (a skipped check) or a command from a broken file.
    #[test]
    fn regression_table() {
        let cases: &[(&str, Result<Option<&str>, ()>)] = &[
            // The check was silently skipped.
            ("[\"land\"]\ncheck = \"a\"\n", Ok(Some("a"))),
            ("[land]\n\"check\" = \"a\"\n", Ok(Some("a"))),
            ("\u{feff}[land]\ncheck = \"a\"\n", Ok(Some("a"))),
            ("[land]\nx = [\n[1],\n]\ncheck = \"a\"\n", Ok(Some("a"))),
            ("[land]\nx = '''\n[y]\n'''\ncheck = \"a\"\n", Ok(Some("a"))),
            ("land.check = \"a\"\n", Err(())),
            ("land = { check = \"a\" }\n", Err(())),
            ("[[land]]\ncheck = \"a\"\n", Err(())),
            ("[land.check]\nx = \"a\"\n", Err(())),
            ("[land]\ncheck.x = \"a\"\n", Err(())),
            ("[land]\ncheck \"a\"\n", Err(())),
            ("[land]\rcheck = \"a\"\r", Err(())),
            // A valid escape was refused.
            (
                "[land]\ncheck = \"\\u0061\\b\\f\\r\\U0001F980\"\n",
                Ok(Some("a\u{8}\u{c}\r🦀")),
            ),
            // A command was read from text that isn't TOML, or isn't a check.
            ("[land]\nx = '''\ncheck = \"a\"\n'''\n", Ok(None)),
            ("[land]\ncheck = \"a\" junk\n", Err(())),
            ("[land] junk\ncheck = \"a\"\n", Err(())),
            ("[land\ncheck = \"a\"\n", Err(())),
            ("[land]\ncheck = \"a\"\ncheck = \"b\"\n", Err(())),
            ("[land]\ncheck = \"a\"\n[land]\n", Err(())),
            ("[land]\ncheck = \"a\u{1}\"\n", Err(())),
            ("[land]\ncheck\u{a0}= \"a\"\n", Err(())),
        ];
        for (text, want) in cases {
            let got = parse_land_check(text).map_err(|_| ());
            assert_eq!(got, want.map(|o| o.map(str::to_string)), "{text:?}");
        }
    }

    #[test]
    fn errors_name_the_line() {
        for (text, want) in [
            (
                "[land]\n\ncheck = 1\n",
                "line 3: [land] check must be a quoted string",
            ),
            (
                "\u{feff}[land]\r\ncheck = ''\r\n",
                "line 2: [land] check is empty",
            ),
            ("x = [\n1,\n]\ny\n", "line 4: not valid TOML"),
        ] {
            assert_eq!(parse_land_check(text), Err(want.to_string()), "{text:?}");
        }
    }
}
