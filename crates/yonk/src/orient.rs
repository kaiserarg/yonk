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
//! `--json` prints the same as a `yonk/orient` document; the global
//! `--budget` caps the text like any command's. Read-only: it writes
//! nothing. `--from-hook` wraps about 300 tokens of context in one JSON line
//! for Gemini CLI and Cursor, returning `{}` on failure. Meant as the command of a harness session-start hook (its
//! output becomes the agent's first context); nothing here installs one.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::{self, Claim};

/// Commits listed under `log:`.
const LOG_COMMITS: usize = 5;

#[derive(Args, Debug)]
pub struct OrientArgs {
    /// Print the brief as a `yonk/orient` JSON document.
    #[arg(long)]
    pub json: bool,
    /// Emit session-start hook JSON for Gemini CLI and Cursor.
    #[arg(long, conflicts_with = "json")]
    pub from_hook: bool,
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

fn current_brief() -> Result<Brief> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top =
        git(&cwd, &["rev-parse", "--show-toplevel"]).context("not inside a git repository")?;
    let top = PathBuf::from(top);
    collect(&top)
}

const HOOK_TOKENS: u64 = 300;

fn envelope(text: &str) -> Value {
    json!({
        "hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text},
        "additional_context": text,
    })
}

fn hook_text(brief: &Brief) -> String {
    // Resume with plain `yonk orient --cursor ...`.
    crate::agent_out::page(
        &render(brief),
        0,
        HOOK_TOKENS * 4,
        crate::agent_out::args_key(&["orient".into()]),
    )
}

fn hook_run() -> ExitCode {
    let line = current_brief()
        .ok()
        .and_then(|brief| serde_json::to_string(&envelope(&hook_text(&brief))).ok());
    let _ = writeln!(
        std::io::stdout().lock(),
        "{}",
        line.as_deref().unwrap_or("{}")
    );
    ExitCode::SUCCESS
}

pub fn run(args: OrientArgs) -> Result<ExitCode> {
    if args.from_hook {
        return Ok(hook_run());
    }
    let brief = current_brief()?;
    let out = if args.json {
        crate::json_out::stamp("orient", to_json(&brief)).to_string()
    } else {
        render(&brief)
    };
    let mut stdout = std::io::stdout().lock();
    // A closed pipe (`yonk orient | head -1`) is not an error.
    let _ = writeln!(stdout, "{}", out.trim_end());
    Ok(ExitCode::SUCCESS)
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
    let me = crate::claim_board::env_agent().unwrap_or_else(|| top.display().to_string());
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

fn render(b: &Brief) -> String {
    let s = &b.status;
    let mut out = s["branch"].as_str().unwrap_or("(detached)").to_string();
    match s["head"].as_str() {
        Some(h) => {
            out.push(' ');
            out.extend(h.chars().take(7));
        }
        None => out.push_str(" (no commits)"),
    }
    match &b.upstream {
        Some(u) => out.push_str(&format!(
            ", {}: ahead {}, behind {}",
            u.name, u.ahead, u.behind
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
        out.push_str(path);
        if let Some(from) = f["from"].as_str() {
            out.push_str(" <- ");
            out.push_str(from);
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
        let shown = crate::status::shown_entities(out[line_start..].chars().count(), &items);
        for item in &items[..shown] {
            out.push(' ');
            out.push_str(&item.text);
        }
        out.push_str(&crate::status::more(items.len() - shown));
        out.push('\n');
    }
    let n = untracked(s);
    if n > 0 {
        out.push_str(&format!("untracked: {n}\n"));
    } else if !dirty {
        out.push_str("clean\n");
    }
    for c in &b.claims {
        out.push_str(&format!(
            "claim: {}  {} {}\n",
            c.target(),
            c.agent,
            c.intent
        ));
    }
    for p in &b.packets {
        out.push_str(&format!("packet: {p}  (yonk conflicts {p})\n"));
    }
    if !b.log.is_empty() {
        out.push_str("log:\n");
        for (h, subject) in &b.log {
            out.push_str(&format!("  {h} {subject}\n"));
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
    fn hook_envelope_round_trips_on_one_line() {
        let text = "main\nM \"quoted\"\n";
        let line = serde_json::to_string(&envelope(text)).unwrap();
        assert!(!line.contains('\n'));
        let parsed: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            parsed,
            json!({
                "hookSpecificOutput": {"hookEventName":"SessionStart","additionalContext":text},
                "additional_context":text
            })
        );
    }

    #[test]
    fn hook_caps_large_briefs_with_a_plain_orient_cursor() {
        let files: Vec<_> = (0..100)
            .map(|i| {
                json!({
                    "path":format!("test/a_rather_long_generated_name_number_{i}.js"),
                    "status":"modified","entities":[]
                })
            })
            .collect();
        let b = brief(json!({"branch":"main","head":"1234567890","clean":false,"files":files}));
        let text = hook_text(&b);
        assert!(text.len() <= 1300);
        let last = text.lines().last().unwrap();
        assert!(last.starts_with("... truncated, "));
        let key = crate::agent_out::args_key(&["orient".into()]);
        assert!(last.contains("next: --cursor ") && last.ends_with(&format!(".{key:08x}")));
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
}
