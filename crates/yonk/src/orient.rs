//! `yonk orient`: the start-of-session brief in one call (bead yonk-5ns.4).
//!
//! An agent starting a session runs `git status`, `git log`, `git branch -vv`
//! and `git diff --stat` to learn where it is. `yonk orient` prints the same
//! picture in about 150 tokens:
//!
//! ```text
//! main 1a2b3c4, up: ahead 1, behind 1
//! M src/a.ts  ~foo +baz
//! U src/b.py  !hello
//! untracked: 1
//! claim: src/a.ts::foo  agent-2 replace
//! packet: src/b.py  (yonk conflicts src/b.py)
//! log:
//!   1a2b3c4 main: change hello
//! ```
//!
//! - The header: branch, short `HEAD`, and the upstream with how far this
//!   branch is ahead and behind it.
//! - One line per changed file with its changed entities (staged and
//!   unstaged together, conflicted files too), from the same entity diff as
//!   `yonk status`, capped per line the same way (`--json` lists them
//!   all); untracked files are only counted.
//! - Other agents' live claims on any file listed above (local board only:
//!   no network).
//! - Open conflict packets (`<git-dir>/yonk/conflicts/`).
//! - The last 5 commit subjects.
//!
//! A path with a control character, `"` or `\` in it is C-quoted as in
//! `git status`, and a line break anywhere else prints as a space, so no name
//! can break or forge a line. JSON keeps every name as it is.
//!
//! `--json` prints the same as a `yonk/orient` document; the global
//! `--budget` caps the text like any command's. Read-only: it writes
//! nothing. Meant as the command of a harness session-start hook (its
//! output becomes the agent's first context); nothing here installs one.
//!
//! `--from-hook gemini` and `--from-hook cursor` wrap the text brief in
//! the selected harness's session-start JSON response without reading stdin.
//! That response is one line, which `--budget` cannot trim, so the brief is
//! capped inside it: at `--budget` tokens, else at 300.

use std::borrow::Cow;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser};
use serde_json::{json, Value};
use yonk_core::claims::{self, Claim};

/// Commits listed under `log:`.
const LOG_COMMITS: usize = 5;

/// The cap on a `--from-hook` response without `--budget`, in tokens: what
/// the Claude Code and Codex hooks pass.
const HOOK_TOKENS: u64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Hook {
    Gemini,
    Cursor,
}

#[derive(Args, Debug)]
pub struct OrientArgs {
    /// Print the brief as a `yonk/orient` JSON document.
    #[arg(long)]
    pub json: bool,
    /// Print the brief as the JSON that this harness's session-start hook must
    /// return (for use as the hook's command).
    #[arg(long, value_enum, value_name = "HARNESS", conflicts_with = "json")]
    pub from_hook: Option<Hook>,
}

/// The upstream of the current branch and the distance to it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Upstream {
    name: String,
    ahead: u64,
    behind: u64,
}

/// Everything the brief shows.
#[derive(Debug)]
struct Brief {
    /// `yonk status --json` of the worktree (unstamped).
    status: Value,
    upstream: Option<Upstream>,
    /// Other agents' live claims on the changed files.
    claims: Vec<Claim>,
    /// Paths with an open conflict packet, repo-relative.
    packets: Vec<String>,
    /// `(short hash, subject)`, newest first.
    log: Vec<(String, String)>,
}

pub fn run(args: OrientArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top =
        git(&cwd, &["rev-parse", "--show-toplevel"]).context("not inside a git repository")?;
    let top = PathBuf::from(top);
    let brief = collect(&top)?;
    // The global `--budget`, which `OrientArgs` does not carry.
    let budget = args
        .from_hook
        .and_then(|_| crate::Cli::try_parse_from(std::env::args_os()).ok())
        .and_then(|cli| cli.out.budget);
    let out = output(&args, &brief, budget);
    let mut stdout = std::io::stdout().lock();
    // A closed pipe (`yonk orient | head -1`) is not an error.
    let _ = writeln!(stdout, "{out}");
    Ok(ExitCode::SUCCESS)
}

/// What the command prints, without the final line break.
fn output(args: &OrientArgs, brief: &Brief, budget: Option<u64>) -> String {
    // Only line breaks: a file name on the last line may end in a space.
    let text = || {
        let mut text = render(brief);
        text.truncate(text.trim_end_matches('\n').len());
        text
    };
    if let Some(hook) = args.from_hook {
        hook_response(hook, &text(), budget.unwrap_or(HOOK_TOKENS))
    } else if args.json {
        crate::json_out::stamp("orient", to_json(brief)).to_string()
    } else {
        text()
    }
}

/// The hook's response: one line, so `--budget`, which cuts between lines,
/// cannot split the JSON and so cannot trim it either. The cap is applied
/// here: trailing lines of the brief are left out, and counted, until the
/// response and its line break fit in `tokens` (about 4 bytes each). The
/// first line always stays.
fn hook_response(hook: Hook, brief: &str, tokens: u64) -> String {
    let max = usize::try_from(tokens.saturating_mul(4)).unwrap_or(usize::MAX);
    let full = hook_envelope(hook, brief).to_string();
    let lines: Vec<&str> = brief.split('\n').collect();
    if full.len() < max || lines.len() < 2 {
        return full;
    }
    // The bytes `s` takes inside a JSON string.
    let escaped = |s: &str| Value::from(s).to_string().len() - 2;
    let note = |n: usize| {
        let s = if n == 1 { "" } else { "s" };
        format!("... {n} more line{s}; run `yonk orient`")
    };
    // `used`: the envelope holding the first `keep` lines.
    let mut used = hook_envelope(hook, lines[0]).to_string().len();
    let mut keep = 1;
    while keep + 1 < lines.len() {
        let next = used + escaped("\n") + escaped(lines[keep]);
        let tail = escaped("\n") + escaped(&note(lines.len() - keep - 1));
        if next + tail >= max {
            break;
        }
        used = next;
        keep += 1;
    }
    let cut = format!("{}\n{}", lines[..keep].join("\n"), note(lines.len() - keep));
    hook_envelope(hook, &cut).to_string()
}

fn hook_envelope(hook: Hook, brief: &str) -> Value {
    match hook {
        Hook::Gemini => json!({"hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": brief,
        }}),
        Hook::Cursor => json!({"additional_context": brief}),
    }
}

fn collect(top: &Path) -> Result<Brief> {
    let status = crate::status::snapshot(top)?;
    let upstream = upstream(top);
    // Renamed files count under both paths: a claim on the old one still
    // covers the code.
    let changed: Vec<&str> = files(&status)
        .flat_map(|f| [f["path"].as_str(), f["from"].as_str()])
        .flatten()
        .collect();
    let claims = if changed.is_empty() {
        Vec::new()
    } else {
        other_claims(top, &changed)
    };
    let git_dir =
        git(top, &["rev-parse", "--path-format=absolute", "--git-dir"]).or_else(|_| {
            git(top, &["rev-parse", "--git-dir"]).map(|d| top.join(d).display().to_string())
        })?;
    // A packet whose file is no longer conflicted was resolved by hand;
    // `yonk conflicts` deletes it on its next run, so don't list it.
    let conflicted: Vec<&str> = files(&status)
        .filter(|f| f["status"] == "conflicted")
        .filter_map(|f| f["path"].as_str())
        .collect();
    let mut packets = packets(&PathBuf::from(git_dir).join("yonk").join("conflicts"));
    packets.retain(|p| conflicted.contains(&p.as_str()));
    let log = recent(top, status["head"].is_string());
    Ok(Brief {
        status,
        upstream,
        claims,
        packets,
        log,
    })
}

/// The status entries that are not untracked.
fn files(status: &Value) -> impl Iterator<Item = &Value> {
    status["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["status"] != "untracked")
}

fn untracked(status: &Value) -> usize {
    status["files"].as_array().map_or(0, |a| {
        a.iter().filter(|f| f["status"] == "untracked").count()
    })
}

/// `@{upstream}` and the ahead/behind counts; `None` without an upstream.
fn upstream(top: &Path) -> Option<Upstream> {
    let name = git(
        top,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .ok()
    .filter(|n| !n.is_empty())?;
    let counts = git(
        top,
        &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
    )
    .ok()?;
    let mut it = counts.split_whitespace().map(|n| n.parse::<u64>().ok());
    let (Some(Some(ahead)), Some(Some(behind))) = (it.next(), it.next()) else {
        return None;
    };
    Some(Upstream {
        name,
        ahead,
        behind,
    })
}

/// Live claims by other agents on any of `paths`. The board is optional:
/// an unreadable board means no claims, never a failed brief.
fn other_claims(top: &Path, paths: &[&str]) -> Vec<Claim> {
    let Ok(board) = crate::claim_board::board() else {
        return Vec::new();
    };
    let Ok(live) = board.who(None, claims::now_secs()) else {
        return Vec::new();
    };
    let me = crate::claim_board::env_agent()
        .unwrap_or_else(|| crate::claim_board::cwd_default_agent_id(&top.display().to_string()));
    let mut out: Vec<Claim> = live
        .into_iter()
        .filter(|c| c.agent != me && paths.contains(&c.path.as_str()))
        .collect();
    out.sort_by(|a, b| (&a.path, &a.symbol, &a.agent).cmp(&(&b.path, &b.symbol, &b.agent)));
    out
}

/// The paths of the open packets under `dir` (`<path>.json` each), sorted.
fn packets(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    walk(dir, &mut files);
    let mut out: Vec<String> = files
        .iter()
        .filter_map(|f| f.strip_prefix(dir).ok())
        .filter_map(|rel| {
            let rel = rel.to_str()?.replace('\\', "/");
            rel.strip_suffix(".json").map(str::to_string)
        })
        .collect();
    out.sort();
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, out),
            Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "json") => out.push(p),
            _ => {}
        }
    }
}

/// The last [`LOG_COMMITS`] commits as `(short hash, subject)`.
fn recent(top: &Path, has_head: bool) -> Vec<(String, String)> {
    if !has_head {
        return Vec::new();
    }
    let n = format!("-{LOG_COMMITS}");
    let Ok(text) = git(
        top,
        &[
            "-c",
            "log.showSignature=false",
            "log",
            &n,
            "--no-color",
            "--abbrev=7",
            "--format=%h %s",
        ],
    ) else {
        return Vec::new();
    };
    text.lines()
        .map(|l| match l.split_once(' ') {
            Some((h, s)) => (h.to_string(), s.to_string()),
            None => (l.to_string(), String::new()),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Output.

fn letter(status: &str) -> char {
    match status {
        "added" => 'A',
        "deleted" => 'D',
        "renamed" => 'R',
        "conflicted" => 'U',
        _ => 'M',
    }
}

fn sign(change: &str) -> char {
    match change {
        "added" => '+',
        "deleted" => '-',
        "conflicted" => '!',
        _ => '~',
    }
}

/// Whether `c` can end a line or otherwise disturb one.
fn breaks(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// `s` with a space for each character that could break the line.
fn one_line(s: &str) -> Cow<'_, str> {
    if s.contains(breaks) {
        Cow::Owned(s.replace(breaks, " "))
    } else {
        Cow::Borrowed(s)
    }
}

/// A path for text output: C-quoted as git does when it holds a control
/// character, a Unicode line separator, `"` or `\`, so that no name can
/// break or forge a line.
fn shown(path: &str) -> Cow<'_, str> {
    if !path.contains(|c: char| breaks(c) || matches!(c, '"' | '\\')) {
        return Cow::Borrowed(path);
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if breaks(c) => {
                for b in c.encode_utf8(&mut [0; 4]).bytes() {
                    out.push_str(&format!("\\{b:03o}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    Cow::Owned(out)
}

/// The command that opens the packet of `path`: without the path when even
/// its shell-quoted form would break the line.
fn packet_hint(path: &str) -> String {
    let arg = crate::lock_cmd::shell_quote(path);
    if arg.contains(breaks) {
        "yonk conflicts".to_string()
    } else {
        format!("yonk conflicts {arg}")
    }
}

fn render(b: &Brief) -> String {
    let s = &b.status;
    let mut out = one_line(s["branch"].as_str().unwrap_or("(detached)")).into_owned();
    match s["head"].as_str() {
        Some(h) => {
            out.push(' ');
            out.extend(h.chars().take(7).map(|c| if breaks(c) { ' ' } else { c }));
        }
        None => out.push_str(" (no commits)"),
    }
    match &b.upstream {
        Some(u) => out.push_str(&format!(
            ", {}: ahead {}, behind {}",
            one_line(&u.name),
            u.ahead,
            u.behind
        )),
        None => out.push_str(", no upstream"),
    }
    out.push('\n');
    let mut dirty = false;
    for f in files(s) {
        dirty = true;
        let path = f["path"].as_str().unwrap_or("?");
        out.push(letter(f["status"].as_str().unwrap_or("")));
        out.push(' ');
        out.push_str(&shown(path));
        if let Some(from) = f["from"].as_str() {
            out.push_str(" <- ");
            out.push_str(&shown(from));
        }
        let ents = f["entities"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if !ents.is_empty() {
            out.push(' ');
        }
        let names: Vec<(char, &str)> = ents
            .iter()
            .map(|e| {
                (
                    sign(e["change"].as_str().unwrap_or("")),
                    e["name"].as_str().unwrap_or("?"),
                )
            })
            .collect();
        let items = crate::status::entity_items(&names);
        let line_start = out.rfind('\n').map_or(0, |i| i + 1);
        let listed = crate::status::shown_entities(out[line_start..].chars().count(), &items);
        for item in &items[..listed] {
            out.push(' ');
            out.push_str(&one_line(&item.text));
        }
        out.push_str(&crate::status::more(items.len() - listed));
        out.push('\n');
    }
    let n = untracked(s);
    if n > 0 {
        out.push_str(&format!("untracked: {n}\n"));
    } else if !dirty {
        out.push_str("clean\n");
    }
    for c in &b.claims {
        out.push_str(&format!("claim: {}", shown(&c.path)));
        if let Some(symbol) = &c.symbol {
            out.push_str(&format!("::{}", one_line(symbol)));
        }
        out.push_str(&format!("  {} {}\n", one_line(&c.agent), c.intent));
    }
    for p in &b.packets {
        out.push_str(&format!("packet: {}  ({})\n", shown(p), packet_hint(p)));
    }
    if !b.log.is_empty() {
        out.push_str("log:\n");
        for (h, subject) in &b.log {
            out.push_str(&format!("  {}", one_line(h)));
            if !subject.is_empty() {
                out.push_str(&format!(" {}", one_line(subject)));
            }
            out.push('\n');
        }
    }
    out
}

fn to_json(b: &Brief) -> Value {
    let s = &b.status;
    let changed: Vec<Value> = files(s).cloned().collect();
    let claims: Vec<Value> = b
        .claims
        .iter()
        .map(|c| {
            json!({
                "agent": c.agent,
                "branch": c.branch,
                "path": c.path,
                "symbol": c.symbol,
                "intent": c.intent.as_str(),
                "expires_at": c.expires_at(),
            })
        })
        .collect();
    let log: Vec<Value> = b
        .log
        .iter()
        .map(|(h, subject)| json!({"hash": h, "subject": subject}))
        .collect();
    json!({
        "version": 1,
        "branch": s["branch"],
        "head": s["head"],
        "upstream": b.upstream.as_ref().map(|u| json!({
            "name": u.name,
            "ahead": u.ahead,
            "behind": u.behind,
        })),
        "clean": s["clean"],
        "files": changed,
        "untracked": untracked(s),
        "claims": claims,
        "packets": b.packets,
        "log": log,
    })
}

// ---------------------------------------------------------------------------
// Git plumbing.

/// Run git in `dir`; the trimmed stdout, or an error with git's stderr.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("LC_ALL", "C")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief(status: Value) -> Brief {
        Brief {
            status,
            upstream: None,
            claims: Vec::new(),
            packets: Vec::new(),
            log: Vec::new(),
        }
    }

    #[test]
    fn session_start_responses() {
        use clap::Parser;

        let b = brief(json!({
            "branch": "main", "head": "1234567890", "clean": false,
            "files": [{"path": "a\"b\\c\nd.js", "status": "modified",
                "entities": [{"name": "helper", "change": "modified"}]}],
        }));
        let plain = render(&b);
        let context = plain.trim_end_matches('\n');
        for (name, hook, expected) in [
            (
                "gemini",
                Hook::Gemini,
                json!({"hookSpecificOutput": {
                    "hookEventName": "SessionStart", "additionalContext": context,
                }}),
            ),
            (
                "cursor",
                Hook::Cursor,
                json!({"additional_context": context}),
            ),
        ] {
            let cli = crate::Cli::try_parse_from(["yonk", "orient", "--from-hook", name]).unwrap();
            let crate::Cmd::Orient(args) = cli.command else {
                panic!("expected orient")
            };
            assert_eq!(args.from_hook, Some(hook));
            let line = output(&args, &b, None);
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), expected);
        }
    }

    #[test]
    fn hook_response_is_capped_at_a_line() {
        // Quotes and backslashes take more bytes in JSON than in the brief.
        let lines: Vec<String> = (0..200).map(|i| format!("M \"a\\{i}é.js\"")).collect();
        let text = lines.join("\n");
        for hook in [Hook::Gemini, Hook::Cursor] {
            let full = hook_envelope(hook, &text).to_string();
            for tokens in [1, 40, 100, 300, 1000, full.len() as u64 / 4, u64::MAX] {
                let line = hook_response(hook, &text, tokens);
                let fits = (full.len() as u64) < tokens.saturating_mul(4);
                assert_eq!(line == full, fits, "{tokens}");
                if fits {
                    continue;
                }
                let v: Value = serde_json::from_str(&line).unwrap();
                let got = match hook {
                    Hook::Gemini => &v["hookSpecificOutput"]["additionalContext"],
                    Hook::Cursor => &v["additional_context"],
                };
                let (kept, note) = got.as_str().unwrap().rsplit_once('\n').unwrap();
                let keep = kept.split('\n').count();
                assert_eq!(kept, lines[..keep].join("\n"), "whole leading lines");
                let left = lines.len() - keep;
                assert_eq!(note, format!("... {left} more lines; run `yonk orient`"));
                // Within the cap, unless not even the first line is.
                assert!(keep == 1 || (line.len() as u64) < tokens * 4, "{tokens}");
                // And no further line would have fit.
                let more = format!(
                    "{}\n... {} more lines; run `yonk orient`",
                    lines[..=keep].join("\n"),
                    left - 1
                );
                let longer = hook_envelope(hook, &more).to_string();
                assert!(left < 3 || longer.len() as u64 >= tokens * 4, "{tokens}");
            }
        }
        // A lone line is never cut.
        let one = "x".repeat(5000);
        assert_eq!(
            hook_response(Hook::Cursor, &one, 1),
            hook_envelope(Hook::Cursor, &one).to_string()
        );
    }

    #[test]
    fn from_hook_is_in_help() {
        let mut cli = <crate::Cli as clap::CommandFactory>::command();
        let orient = cli.find_subcommand_mut("orient").unwrap();
        let help = orient.render_help().to_string();
        for text in ["--from-hook <HARNESS>", "gemini", "cursor"] {
            assert!(help.contains(text), "{text}: {help}");
        }
    }

    #[test]
    fn rejects_invalid_hook_arguments() {
        use clap::{error::ErrorKind, Parser};

        let parse = |tail: &[&str]| {
            crate::Cli::try_parse_from(
                ["yonk", "orient", "--from-hook"]
                    .into_iter()
                    .chain(tail.iter().copied()),
            )
        };
        let err = parse(&["vim"]).err().unwrap();
        assert_eq!(err.kind(), ErrorKind::InvalidValue);
        for name in ["gemini", "cursor"] {
            assert!(err.to_string().contains(name), "{err}");
        }
        assert!(parse(&[]).is_err());
        assert_eq!(
            parse(&["gemini", "--json"]).err().unwrap().kind(),
            ErrorKind::ArgumentConflict
        );
    }

    #[test]
    fn clean_tree_says_clean() {
        let b = brief(json!({"branch": "main", "head": "1234567890", "clean": true, "files": []}));
        assert_eq!(render(&b), "main 1234567, no upstream\nclean\n");
    }

    #[test]
    fn long_entity_lists_are_capped_in_text_only() {
        let ents: Vec<Value> = (0..30)
            .map(|i| json!({"name": format!("a_rather_long_generated_name_number_{i}"), "change": "added"}))
            .collect();
        let b = brief(json!({
            "branch": "main", "head": "1234567890", "clean": false,
            "files": [{"path": "test/a.js", "status": "modified", "entities": ents}],
        }));
        let out = render(&b);
        let line = out.lines().nth(1).unwrap();
        assert!(
            line.starts_with("M test/a.js  +a_rather_long_generated_name_number_0"),
            "{out}"
        );
        let listed = line.matches("+a_rather").count();
        assert!((1..30).contains(&listed), "{out}");
        assert!(
            line.ends_with(&format!("  (+{} more)", 30 - listed)),
            "{out}"
        );
        assert!(
            line.rsplit_once("  (+").unwrap().0.chars().count() <= 120,
            "{out}"
        );
        assert_eq!(
            to_json(&b)["files"][0]["entities"]
                .as_array()
                .unwrap()
                .len(),
            30
        );
    }

    #[test]
    fn test_chains_are_grouped_in_text_only() {
        let ents: Vec<Value> = (0..30)
            .map(|i| json!({"name": format!("describe('suite').it('case number {i}')"), "change": "added"}))
            .chain([json!({"name": "helper", "change": "modified"})])
            .collect();
        let b = brief(json!({
            "branch": "main", "head": "1234567890", "clean": false,
            "files": [{"path": "test/a.js", "status": "modified", "entities": ents}],
        }));
        let out = render(&b);
        assert_eq!(
            out.lines().nth(1).unwrap(),
            "M test/a.js  describe('suite')[+30] ~helper"
        );
        assert_eq!(
            to_json(&b)["files"][0]["entities"][0]["name"],
            "describe('suite').it('case number 0')"
        );
    }

    #[test]
    fn unborn_and_detached_heads_render() {
        let b = brief(json!({"branch": null, "head": null, "clean": true, "files": []}));
        assert_eq!(render(&b), "(detached) (no commits), no upstream\nclean\n");
    }

    #[test]
    fn packets_are_listed_by_repo_path() {
        let dir = crate::test_support::TempDir::new("orient-packets");
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::fs::write(dir.join("src/deep/a.ts.json"), "{}").unwrap();
        std::fs::write(dir.join("b.py.json"), "{}").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert_eq!(packets(&dir), vec!["b.py", "src/deep/a.ts"]);
        assert!(packets(&dir.join("missing")).is_empty());
    }

    /// A line break in any field stays inside its own line.
    #[test]
    fn a_line_break_in_any_field_cannot_add_a_line() {
        // One value per field, with `bad` in the field at index `at`.
        let build = |at: usize, bad: &str| {
            let v = |i: usize, plain: &str| {
                if i == at {
                    format!("{plain}{bad}")
                } else {
                    plain.to_string()
                }
            };
            Brief {
                status: json!({
                    "branch": v(0, "main"), "head": v(1, "123"), "clean": false,
                    "files": [{"path": v(2, "b.ts"), "from": v(3, "a.ts"), "status": "renamed",
                        "entities": [{"name": v(4, "foo"), "change": "modified"}]}],
                }),
                upstream: Some(Upstream {
                    name: v(5, "up"),
                    ahead: 1,
                    behind: 2,
                }),
                claims: vec![Claim {
                    agent: v(6, "agent-2"),
                    branch: "main".into(),
                    path: v(7, "a.ts"),
                    symbol: Some(v(8, "foo")),
                    intent: claims::Intent::Replace,
                    created_at: 0,
                    ttl_secs: 1,
                }],
                packets: vec![v(9, "b.ts")],
                log: vec![(v(10, "1a2b3c4"), v(11, "subject"))],
            }
        };
        assert_eq!(
            render(&build(usize::MAX, "")),
            "main 123, up: ahead 1, behind 2\n\
             R b.ts <- a.ts  ~foo\n\
             claim: a.ts::foo  agent-2 replace\n\
             packet: b.ts  (yonk conflicts b.ts)\n\
             log:\n  1a2b3c4 subject\n"
        );
        for at in 0..12 {
            for bad in ["\nM x", "\r\nM x", "\u{85}M x", "\u{2028}M x", "\n"] {
                let out = render(&build(at, bad));
                assert_eq!(out.matches('\n').count(), 6, "field {at}, {bad:?}: {out}");
                let line = out.replace('\n', "");
                assert!(!line.contains(breaks), "field {at}, {bad:?}: {out:?}");
            }
        }
    }

    #[test]
    fn a_trailing_space_in_the_last_name_is_kept() {
        for name in ["a ", "a\u{3000}"] {
            let b = brief(json!({
                "branch": "main", "head": "1234567890", "clean": false,
                "files": [{"path": name, "status": "added", "entities": []}],
            }));
            let want = format!("main 1234567, no upstream\nA {name}");
            let out = |from_hook| {
                output(
                    &OrientArgs {
                        json: false,
                        from_hook,
                    },
                    &b,
                    None,
                )
            };
            assert_eq!(out(None), want);
            for hook in [Hook::Gemini, Hook::Cursor] {
                let v: Value = serde_json::from_str(&out(Some(hook))).unwrap();
                assert_eq!(v, hook_envelope(hook, &want));
            }
        }
    }

    #[test]
    fn packet_hints_are_one_shell_word() {
        for (path, line) in [
            ("src/b.py", "packet: src/b.py  (yonk conflicts src/b.py)"),
            (
                "my file.ts",
                "packet: my file.ts  (yonk conflicts 'my file.ts')",
            ),
            ("it's", r"packet: it's  (yonk conflicts 'it'\''s')"),
            (
                "a\nb",
                r#"packet: "a\nb"  (yonk conflicts "$(printf %b 'a\0012b')")"#,
            ),
            // No quoted form of these stays on one line.
            ("a\n", r#"packet: "a\n"  (yonk conflicts)"#),
            (
                "a\u{2028}b",
                r#"packet: "a\342\200\250b"  (yonk conflicts)"#,
            ),
        ] {
            let mut b = brief(json!({"branch": "main", "head": "1", "files": []}));
            b.packets.push(path.to_string());
            assert_eq!(render(&b).lines().nth(2), Some(line), "{path:?}");
        }
    }
}

/// Property tests: every changed file is in the text and in the JSON, both
/// say the same, and no name can forge a line. Expected values come from the
/// generated input, never from the code under test.
#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::{
        collection::vec,
        prelude::*,
        sample::select,
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use yonk_core::claims::Intent;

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

    fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>) {
        if let Err(e) = TestRunner::new(config()).run(&strategy, test) {
            panic!("{e}");
        }
    }

    /// How many cases reached each shape, so no property passes vacuously.
    #[derive(Default)]
    struct Seen(RefCell<BTreeMap<&'static str, usize>>);

    impl Seen {
        fn hit(&self, what: &'static str, reached: bool) {
            *self.0.borrow_mut().entry(what).or_default() += usize::from(reached);
        }

        /// Every shape passed to `hit` was reached in at least 16 cases.
        fn check(&self) {
            let seen = self.0.borrow();
            assert!(
                !seen.is_empty() && seen.values().all(|&n| n >= 16),
                "{seen:?}"
            );
        }
    }

    // -----------------------------------------------------------------------
    // Generators.

    /// Status name and the letter its line starts with.
    const TRACKED: [(&str, char); 5] = [
        ("modified", 'M'),
        ("added", 'A'),
        ("deleted", 'D'),
        ("renamed", 'R'),
        ("conflicted", 'U'),
    ];
    const CHANGES: [(&str, char); 4] = [
        ("modified", '~'),
        ("added", '+'),
        ("deleted", '-'),
        ("conflicted", '!'),
    ];

    fn name() -> impl Strategy<Value = String> {
        let part = prop_oneof![
            3 => select(vec!["src/a", "b", ".ts", "é", "日本"]).prop_map(String::from),
            2 => select(vec![
                " ", "\"", "'", "\\", " <- ", "\u{3000}", "\n", "\r\n", "\t", "\u{85}",
                "\u{2028}", "\x1b[2K", "\nM forged.ts", "\nuntracked: 9", "\nclaim: x",
            ]).prop_map(String::from),
            1 => any::<char>().prop_map(String::from),
        ];
        vec(part, 1..5).prop_map(|parts| parts.concat())
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Names {
        Simple,
        Chains,
        Any,
    }

    #[derive(Debug, Clone)]
    struct File {
        /// `None` for an untracked file.
        state: Option<(&'static str, char)>,
        path: String,
        from: Option<String>,
        names: Names,
        /// Name, change and its sign.
        entities: Vec<(String, &'static str, char)>,
    }

    impl File {
        fn json(&self) -> Value {
            let entities: Vec<Value> = self
                .entities
                .iter()
                .map(|(n, change, _)| json!({"name": n, "kind": "function", "change": change}))
                .collect();
            let status = self.state.map_or("untracked", |(s, _)| s);
            let mut v = json!({
                "path": self.path, "status": status, "staged": false, "unstaged": true,
                "entities": entities,
            });
            if let Some(from) = &self.from {
                v["from"] = json!(from);
            }
            if status == "conflicted" {
                v["conflicts"] = json!(1);
            }
            v
        }
    }

    fn file() -> impl Strategy<Value = File> {
        let state = prop_oneof![
            5 => select(&TRACKED[..]).prop_map(Some),
            1 => Just(None),
        ];
        let entities = prop_oneof![
            1 => Just((Names::Simple, Vec::new())),
            2 => vec(Just(String::new()), 1..31).prop_map(|v| {
                (Names::Simple, (0..v.len()).map(|i| format!("e{i}")).collect())
            }),
            1 => vec(0..99u8, 1..12).prop_map(|v| {
                let chain = |i| format!("describe('s').it('case {i}')");
                (Names::Chains, v.into_iter().map(chain).collect())
            }),
            2 => vec(name(), 1..5).prop_map(|v| (Names::Any, v)),
        ];
        let changes = vec(select(&CHANGES[..]), 31);
        (state, name(), name(), entities, changes).prop_map(
            |(state, path, from, (names, entities), changes)| File {
                state,
                path,
                from: (state.map(|s| s.0) == Some("renamed")).then_some(from),
                names,
                entities: if state.is_none() {
                    Vec::new()
                } else {
                    let with = entities.into_iter().zip(changes);
                    with.map(|(n, (change, sign))| (n, change, sign)).collect()
                },
            },
        )
    }

    /// The parts of a brief that don't come from the status document.
    #[derive(Debug, Clone)]
    struct Extras {
        upstream: Option<Upstream>,
        claims: Vec<Claim>,
        packets: Vec<String>,
        log: Vec<(String, String)>,
    }

    fn extras() -> impl Strategy<Value = Extras> {
        let count = || prop_oneof![0..20u64, any::<u64>()];
        let upstream = (name(), count(), count()).prop_map(|(name, ahead, behind)| Upstream {
            name,
            ahead,
            behind,
        });
        let symbol = prop::option::of(name());
        let intent = select(&Intent::ALL[..]);
        let claim = (name(), name(), name(), symbol, intent, count(), count()).prop_map(
            |(agent, branch, path, symbol, intent, created_at, ttl_secs)| Claim {
                agent,
                branch,
                path,
                symbol,
                intent,
                created_at,
                ttl_secs,
            },
        );
        let subject = prop_oneof![1 => Just(String::new()), 3 => name()];
        let hash = prop_oneof![3 => Just("1a2b3c4".to_string()), 1 => name()];
        (
            prop::option::of(upstream),
            vec(claim, 0..4),
            vec(name(), 0..4),
            vec((hash, subject), 0..6),
        )
            .prop_map(|(upstream, claims, packets, log)| Extras {
                upstream,
                claims,
                packets,
                log,
            })
    }

    impl Extras {
        fn brief(self, status: Value) -> Brief {
            Brief {
                status,
                upstream: self.upstream,
                claims: self.claims,
                packets: self.packets,
                log: self.log,
            }
        }

        /// Lines the text spends on these.
        fn lines(&self) -> usize {
            let log = self.log.len() + usize::from(!self.log.is_empty());
            self.claims.len() + self.packets.len() + log
        }
    }

    // -----------------------------------------------------------------------
    // Reading the text back.

    fn is_break(c: char) -> bool {
        c.is_control() || c == '\u{2028}' || c == '\u{2029}'
    }

    /// Free text as it must print: a space for every line-breaking character.
    fn flat(s: &str) -> String {
        s.chars()
            .map(|c| if is_break(c) { ' ' } else { c })
            .collect()
    }

    /// What follows the path `want` at the start of `text`; `None` when
    /// another path is there, or when it is quoted without need.
    fn read_name<'a>(text: &'a str, want: &str) -> Option<&'a str> {
        if !want.contains(|c: char| is_break(c) || c == '"' || c == '\\') {
            return text.strip_prefix(want);
        }
        let mut rest = text.strip_prefix('"')?;
        let mut bytes = Vec::new();
        loop {
            let c = rest.chars().next()?;
            rest = &rest[c.len_utf8()..];
            if c == '"' {
                break;
            }
            if c != '\\' {
                bytes.extend(c.encode_utf8(&mut [0; 4]).bytes());
                continue;
            }
            let e = rest.chars().next()?;
            let mut used = 1;
            bytes.push(match e {
                '"' | '\\' => e as u8,
                'a' => 7,
                'b' => 8,
                't' => 9,
                'n' => 10,
                'v' => 11,
                'f' => 12,
                'r' => 13,
                _ => {
                    used = 3;
                    u8::from_str_radix(rest.get(..3)?, 8).ok()?
                }
            });
            rest = &rest[used..];
        }
        (bytes == want.as_bytes()).then_some(rest)
    }

    /// Checks what follows the names on a file's line: its entities, or how
    /// many were left out. Returns whether some were.
    fn check_entities(rest: &str, f: &File) -> Result<bool, TestCaseError> {
        if f.entities.is_empty() {
            prop_assert_eq!(rest, "");
            return Ok(false);
        }
        let list = rest.strip_prefix("  ");
        prop_assert!(list.is_some(), "{:?}", rest);
        let list = list.unwrap_or_default();
        match f.names {
            Names::Simple => {
                let (list, hidden) = match list.split_once("  (+") {
                    Some((list, n)) => {
                        let n = n.strip_suffix(" more)").and_then(|n| n.parse().ok());
                        prop_assert!(n.is_some_and(|n: usize| n > 0), "{:?}", rest);
                        (list, n.unwrap_or(0))
                    }
                    None => (list, 0),
                };
                let listed: Vec<&str> = list.split(' ').collect();
                let want: Vec<String> = f
                    .entities
                    .iter()
                    .map(|(n, _, sign)| format!("{sign}{n}"))
                    .collect();
                prop_assert_eq!(listed.len() + hidden, want.len(), "{:?}", rest);
                prop_assert_eq!(&listed[..], &want[..listed.len()]);
                Ok(hidden > 0)
            }
            Names::Chains => {
                prop_assert!(list.starts_with("describe('s')["), "{:?}", rest);
                let counts = list["describe('s')[".len()..].trim_end_matches(']');
                let total: usize = counts
                    .split(' ')
                    .map(|c| c[1..].parse::<usize>().unwrap_or(0))
                    .sum();
                prop_assert_eq!(total, f.entities.len(), "{:?}", rest);
                Ok(false)
            }
            // The generated parts hold no `(`: only `any::<char>()` could add
            // one, and a group also needs a call around a quoted string.
            Names::Any => {
                let (n, _, sign) = &f.entities[0];
                let first = format!("{sign}{}", flat(n));
                prop_assert!(list.starts_with(&first), "{:?} in {:?}", first, rest);
                Ok(false)
            }
        }
    }

    /// Whether `hint` is the right end of the packet line for `path`.
    fn hint_ok(hint: &str, path: &str) -> bool {
        let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
        if path.ends_with('\n') || path.contains(|c| is_break(c) && !c.is_ascii()) {
            hint == "  (yonk conflicts)"
        } else if path.contains(is_break) {
            hint.starts_with("  (yonk conflicts \"$(printf %b '") && hint.ends_with("')\")")
        } else if path.chars().all(plain) {
            hint == format!("  (yonk conflicts {path})")
        } else {
            let quoted = format!("  (yonk conflicts '{}')", path.replace('\'', r"'\''"));
            // Some more characters are safe to leave bare.
            let bare = path.is_ascii() && !path.contains([' ', '\'', '"', '\\', '$', '`', '!']);
            hint == quoted || (bare && hint == format!("  (yonk conflicts {path})"))
        }
    }

    fn args(json: bool, from_hook: Option<Hook>) -> OrientArgs {
        OrientArgs { json, from_hook }
    }

    /// Both hook responses are one line of JSON with `text` in it unchanged.
    fn check_hooks(b: &Brief, text: &str) -> Result<(), TestCaseError> {
        for (hook, want) in [
            (
                Hook::Gemini,
                json!({"hookSpecificOutput": {
                    "hookEventName": "SessionStart", "additionalContext": text,
                }}),
            ),
            (Hook::Cursor, json!({"additional_context": text})),
        ] {
            let line = output(&args(false, Some(hook)), b, Some(u64::MAX));
            prop_assert!(!line.contains('\n'), "{:?}", line);
            let got: Value =
                serde_json::from_str(&line).map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(got, want);
        }
        Ok(())
    }

    #[test]
    fn text_and_json_name_every_changed_file() {
        let seen = Seen::default();
        let head = prop_oneof![
            3 => Just("1a2b3c4d5e6f".to_string()),
            1 => name(),
        ];
        let input = (
            prop_oneof![1 => Just(Vec::new()), 6 => vec(file(), 1..9)],
            prop::option::weighted(0.8, name()),
            prop::option::weighted(0.8, head),
            extras(),
        );
        check(input, |(files, branch, head, extras)| {
            let tracked: Vec<(&File, char)> = files
                .iter()
                .filter_map(|f| f.state.map(|(_, letter)| (f, letter)))
                .collect();
            let untracked = files.len() - tracked.len();
            let b = extras.clone().brief(json!({
                "version": 1, "branch": branch, "head": head, "clean": files.is_empty(),
                "files": files.iter().map(File::json).collect::<Vec<_>>(),
            }));

            // The text, line by line.
            let text = output(&args(false, None), &b, None);
            prop_assert_eq!(render(&b), format!("{text}\n"));
            let lines: Vec<&str> = text.split('\n').collect();
            let summary = usize::from(untracked > 0 || files.is_empty());
            let want = 1 + tracked.len() + summary + extras.lines();
            prop_assert_eq!(lines.len(), want, "{}", text);
            prop_assert!(!lines.iter().any(|l| l.contains(is_break)), "{:?}", text);
            let mut lines = lines.into_iter();
            let mut next = || lines.next().unwrap_or_default();

            let at = match &head {
                Some(h) => flat(&h.chars().take(7).collect::<String>()),
                None => "(no commits)".into(),
            };
            let up = match &extras.upstream {
                Some(u) => format!("{}: ahead {}, behind {}", flat(&u.name), u.ahead, u.behind),
                None => "no upstream".into(),
            };
            let on = branch.as_deref().map_or("(detached)".into(), flat);
            prop_assert_eq!(next(), format!("{on} {at}, {up}"));

            let mut capped = false;
            for (f, letter) in &tracked {
                let line = next();
                let mut rest = line
                    .strip_prefix(*letter)
                    .and_then(|l| l.strip_prefix(' '))
                    .and_then(|l| read_name(l, &f.path));
                if let Some(from) = &f.from {
                    rest = rest
                        .and_then(|l| l.strip_prefix(" <- "))
                        .and_then(|l| read_name(l, from));
                }
                prop_assert!(rest.is_some(), "{:?} is not the line of {:?}", line, f);
                capped |= check_entities(rest.unwrap_or_default(), f)?;
            }
            if untracked > 0 {
                prop_assert_eq!(next(), format!("untracked: {untracked}"));
            } else if files.is_empty() {
                prop_assert_eq!(next(), "clean");
            }
            for c in &extras.claims {
                let line = next();
                let rest = line
                    .strip_prefix("claim: ")
                    .and_then(|l| read_name(l, &c.path));
                let symbol = c.symbol.as_ref().map(|s| format!("::{}", flat(s)));
                let tail = format!("  {} {}", flat(&c.agent), c.intent.as_str());
                let want = symbol.unwrap_or_default() + &tail;
                prop_assert_eq!(rest, Some(want.as_str()), "{:?}", line);
            }
            for p in &extras.packets {
                let line = next();
                let rest = line.strip_prefix("packet: ").and_then(|l| read_name(l, p));
                prop_assert!(
                    rest.is_some_and(|h| hint_ok(h, p)),
                    "{:?} for {:?}",
                    line,
                    p
                );
            }
            if !extras.log.is_empty() {
                prop_assert_eq!(next(), "log:");
            }
            for (hash, subject) in &extras.log {
                let mut want = format!("  {}", flat(hash));
                if !subject.is_empty() {
                    want += &format!(" {}", flat(subject));
                }
                prop_assert_eq!(next(), want);
            }

            // The JSON: the same facts, every name as it is.
            let doc: Value = serde_json::from_str(&output(&args(true, None), &b, None))
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            let claims: Vec<Value> = extras
                .claims
                .iter()
                .map(|c| {
                    let end = c.created_at.saturating_add(c.ttl_secs);
                    json!({
                        "agent": c.agent, "branch": c.branch, "path": c.path,
                        "symbol": c.symbol, "intent": c.intent.as_str(), "expires_at": end,
                    })
                })
                .collect();
            let log: Vec<Value> = extras
                .log
                .iter()
                .map(|(h, s)| json!({"hash": h, "subject": s}))
                .collect();
            let upstream = extras
                .upstream
                .as_ref()
                .map(|u| json!({"name": u.name, "ahead": u.ahead, "behind": u.behind}));
            for (key, want) in [
                ("schema", json!("yonk/orient")),
                ("branch", json!(branch)),
                ("head", json!(head)),
                ("upstream", json!(upstream)),
                ("clean", json!(files.is_empty())),
                (
                    "files",
                    tracked.iter().map(|(f, _)| f.json()).collect::<Value>(),
                ),
                ("untracked", json!(untracked)),
                ("claims", json!(claims)),
                ("packets", json!(extras.packets)),
                ("log", json!(log)),
            ] {
                prop_assert_eq!(&doc[key], &want, "{}", key);
            }

            check_hooks(&b, &text)?;

            for (status, letter) in TRACKED {
                seen.hit(status, tracked.iter().any(|(_, l)| *l == letter));
            }
            let path = |test: &dyn Fn(&str) -> bool| tracked.iter().any(|(f, _)| test(&f.path));
            seen.hit("line break in a path", path(&|p| p.contains('\n')));
            seen.hit("quote in a path", path(&|p| p.contains('"')));
            seen.hit("space in a path", path(&|p| p.contains(' ')));
            seen.hit("non-ASCII path", path(&|p| !p.is_ascii()));
            seen.hit("capped entities", capped);
            seen.hit(
                "chains",
                tracked.iter().any(|(f, _)| f.names == Names::Chains),
            );
            seen.hit("untracked", untracked > 0);
            seen.hit("clean", files.is_empty());
            seen.hit("upstream", extras.upstream.is_some());
            seen.hit("claims", !extras.claims.is_empty());
            seen.hit("packets", !extras.packets.is_empty());
            seen.hit("log", !extras.log.is_empty());
            Ok(())
        });
        seen.check();
    }

    /// Any JSON, with the keys the brief reads more often than others.
    fn garbage() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            any::<i64>().prop_map(Value::from),
            any::<f64>().prop_map(Value::from),
            select(vec![
                "untracked",
                "renamed",
                "conflicted",
                "added",
                "",
                "main"
            ])
            .prop_map(Value::from),
            name().prop_map(Value::from),
        ];
        leaf.prop_recursive(4, 40, 5, |inner| {
            let key = prop_oneof![
                6 => select(vec![
                    "files", "path", "status", "entities", "name", "change", "from", "head",
                    "branch",
                ]).prop_map(String::from),
                1 => name(),
            ];
            prop_oneof![
                vec(inner.clone(), 0..5).prop_map(Value::from),
                vec((key, inner), 0..6).prop_map(|kv| Value::Object(kv.into_iter().collect())),
            ]
        })
    }

    #[test]
    fn garbage_status_never_panics() {
        let seen = Seen::default();
        // Mostly an object whose `files` is an array, so that `render` gets
        // past the header; the values in it are of any type.
        let entry_status = prop_oneof![2 => garbage(), 1 => Just(json!("untracked"))];
        let entry = prop_oneof![
            1 => garbage(),
            3 => (garbage(), entry_status, garbage(), garbage()).prop_map(
                |(path, status, from, entities)| {
                    json!({"path": path, "status": status, "from": from, "entities": entities})
                }
            ),
        ];
        let status = prop_oneof![
            1 => garbage(),
            3 => (garbage(), garbage(), vec(entry, 0..5)).prop_map(|(branch, head, files)| {
                json!({"branch": branch, "head": head, "files": files})
            }),
        ];
        check((status, extras()), |(status, extras)| {
            let files = status
                .get("files")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let is_untracked =
                |f: &&Value| f.get("status").and_then(Value::as_str) == Some("untracked");
            let untracked = files.iter().filter(is_untracked).count();
            let tracked = files.len() - untracked;
            let summary = usize::from(untracked > 0 || tracked == 0);
            let want = 1 + tracked + summary + extras.lines();
            let b = extras.brief(status);

            let text = output(&args(false, None), &b, None);
            prop_assert_eq!(text.split('\n').count(), want, "{}", text);
            prop_assert!(
                !text.split('\n').any(|l| l.contains(is_break)),
                "{:?}",
                text
            );
            let doc: Value = serde_json::from_str(&output(&args(true, None), &b, None))
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(doc["files"].as_array().map(Vec::len), Some(tracked));
            prop_assert_eq!(&doc["untracked"], &json!(untracked));
            check_hooks(&b, &text)?;

            seen.hit("files", !files.is_empty());
            seen.hit("untracked", untracked > 0);
            let odd = |f: &Value| !f.get("path").is_some_and(Value::is_string);
            seen.hit("a path that is not a string", files.iter().any(odd));
            Ok(())
        });
        seen.check();
    }
}
