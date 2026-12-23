//! `yonk log`: history an agent can afford. Bead yonk-5ns.3.
//!
//! `git log -20` in this repo is about 12K tokens of merge bodies. `yonk log`
//! prints one line per commit: short hash, author kind (`agent` or
//! `person`), subject, the `Bead:` trailer, `[merge]` for merge commits and,
//! with `--entities`, the entities the commit changed:
//!
//! ```text
//! 1a2b3c4 agent feat: greet (Bead: yonk-1) | src/app.py: ~greet +wave
//! ```
//!
//! - `yonk log [-n N] [RANGE] [-- PATH...]`: one `git log` call (with
//!   `--raw` diffs against the first parent when `--entities` is given), one
//!   `git cat-file --batch` for every blob involved, and each blob is parsed
//!   once even when it is both one commit's new file and the next one's old.
//! - `yonk log -- path::entity`: the history of one entity, across file and
//!   entity renames, from the same walk as `yonk blame`.
//!
//! Author kind: `agent` when the author name or email ends in a bot suffix
//! (`[bot]`, `-bot`, `_bot`), or the message has an agent trailer
//! (`Agent:`, `Agent-Id:`, `Yonk-Agent:`, `Generated-By:`,
//! `Claude-Session:`, or a `Co-Authored-By:` naming a known coding agent);
//! `person` otherwise. Read-only and offline: it only runs local `git`.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::Target;
use yonk_core::matching::{match_entities_with, Change, MatchOptions, Sources};
use yonk_core::parse::parse_entities;
use yonk_core::radar::kind_name;
use yonk_core::{Entity, EntityKind, Language};

use crate::blame::{self, Touch};
use crate::gitread::{self, RawEntry};
use crate::json_out;

#[derive(Args, Debug)]
pub struct LogArgs {
    /// Revision or range, as `git log` takes it (default `HEAD`), e.g.
    /// `main..feature`.
    #[arg(value_name = "RANGE")]
    pub range: Option<String>,
    /// Show at most this many commits.
    #[arg(
        short = 'n',
        long = "max-count",
        value_name = "N",
        default_value_t = 20
    )]
    pub max_count: usize,
    /// List the entities each commit changed, per file (`~` modified,
    /// `+` added, `-` deleted, `old->new` renamed); a merge against its first
    /// parent.
    #[arg(long)]
    pub entities: bool,
    /// Print the result as JSON (`yonk/log`).
    #[arg(long)]
    pub json: bool,
    /// After `--`: limit to these paths, or give one `path::entity` for the
    /// history of that entity (follows renames).
    #[arg(last = true, value_name = "PATH|PATH::ENTITY")]
    pub paths: Vec<String>,
}

pub fn run(args: LogArgs) -> Result<ExitCode> {
    let (out, git_bytes) = output(&args)?;
    // A closed pipe (`yonk log | head -1`) is not an error.
    let _ = writeln!(std::io::stdout().lock(), "{out}");
    crate::stats_cmd::record_view("log", out.len() + 1, git_bytes);
    Ok(ExitCode::SUCCESS)
}

/// One commit as `yonk log` reports it.
struct Commit {
    sha: String,
    parents: Vec<String>,
    author: String,
    email: String,
    subject: String,
    body: String,
    /// The `--raw` diff against the first parent (only with `--entities`).
    raw: Vec<RawEntry>,
}

impl Commit {
    fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }
}

/// What one commit did to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileChange {
    path: String,
    from: Option<String>,
    status: &'static str,
    entities: Vec<EntChange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EntChange {
    name: String,
    kind: Option<&'static str>,
    /// `modified`, `added`, `deleted`, `renamed`, or for entity history
    /// also `changed` (unparsed parent) and `merge` (changed in a merge).
    change: &'static str,
    from: Option<String>,
}

/// A commit plus what it changed: `files` with `--entities`, or the one
/// entity of `-- path::entity`.
struct Row {
    commit: Commit,
    files: Option<Vec<FileChange>>,
    entity: Option<(String, EntChange)>,
}

/// What `yonk log` prints (without its final newline), and what `git log`
/// (`--name-status` with `--entities`) would have printed for the same
/// commits, for the tokens-saved meter.
fn output(args: &LogArgs) -> Result<(String, u64)> {
    let range = args.range.as_deref().unwrap_or("HEAD");
    if range.starts_with('-') || range.is_empty() {
        bail!("invalid revision `{range}`");
    }
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top = gitread::git(&cwd, &["rev-parse", "--show-toplevel"])
        .context("not inside a git repository")?;
    let top = Path::new(top.trim());

    let entity_target = args.paths.iter().find(|p| p.contains("::"));
    let (rows, entity_label) = match entity_target {
        Some(t) => {
            if args.paths.len() > 1 {
                bail!("give one `path::entity` after `--`, without other paths");
            }
            let target = Target::parse(t)?;
            let symbol = target.symbol.clone().unwrap_or_default();
            let path = blame::repo_relative(&cwd, top, &target.path);
            let rows = entity_rows(top, range, &path, &symbol, args.max_count)?;
            (rows, Some(format!("{path}::{symbol}")))
        }
        None => (
            list_rows(&cwd, range, &args.paths, args.max_count, args.entities)?,
            None,
        ),
    };

    let git = git_bytes(&rows);
    if args.json {
        let out = to_json(range, &args.paths, entity_label.as_deref(), &rows).to_string();
        return Ok((out, git));
    }
    if rows.is_empty() {
        return Ok(("no commits".to_string(), git));
    }
    let lines: Vec<String> = rows.iter().map(render).collect();
    Ok((lines.join("\n"), git))
}

/// [`yonk_core::stats::git_log_bytes`] for these rows, from the fields
/// already read. Entity history (`-- path::entity`) is counted as a plain
/// `git log` too, though its real equivalent (`git log -L`) also prints
/// diffs: the meter understates, never overstates.
fn git_bytes(rows: &[Row]) -> u64 {
    let files: Vec<Vec<(&str, Option<&str>)>> = rows
        .iter()
        .map(|r| {
            r.files
                .iter()
                .flatten()
                .map(|f| (f.path.as_str(), f.from.as_deref()))
                .collect()
        })
        .collect();
    yonk_core::stats::git_log_bytes(rows.iter().zip(&files).map(|(r, files)| {
        let c = &r.commit;
        yonk_core::stats::LogCommit {
            parents: c.parents.len(),
            author: &c.author,
            email: &c.email,
            subject: &c.subject,
            body: &c.body,
            files,
        }
    }))
}

// ---------------------------------------------------------------------------
// Listing commits.

/// `git log` format: a record separator, then NUL-separated fields.
const FORMAT: &str = "--format=%x1e%H%x00%P%x00%an%x00%ae%x00%s%x00%b";

fn list_rows(
    cwd: &Path,
    range: &str,
    paths: &[String],
    max: usize,
    entities: bool,
) -> Result<Vec<Row>> {
    if max == 0 {
        return Ok(Vec::new());
    }
    let n = format!("--max-count={max}");
    let mut argv = vec!["log", "--no-color", "--no-show-signature", "-z", FORMAT, &n];
    if entities {
        argv.extend([
            "--raw",
            "--no-abbrev",
            "--find-renames",
            "--diff-merges=first-parent",
        ]);
    }
    argv.push(range);
    argv.push("--");
    argv.extend(paths.iter().map(String::as_str));
    let out = gitread::git(cwd, &argv)?;
    let commits = parse_log(&out)?;
    if !entities {
        return Ok(commits
            .into_iter()
            .map(|commit| Row {
                commit,
                files: None,
                entity: None,
            })
            .collect());
    }

    // Every blob of a file yonk can parse, fetched in one git call.
    let mut ids: Vec<String> = Vec::new();
    for c in &commits {
        for e in &c.raw {
            if Language::from_path(Path::new(&e.path)).is_some() {
                ids.extend(e.old.iter().cloned());
                ids.extend(e.new.iter().cloned());
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let blobs = gitread::cat_blobs(cwd, &id_refs)?;
    let mut parsed = ParseCache::default();
    let mut rows = Vec::with_capacity(commits.len());
    for mut commit in commits {
        let raw = std::mem::take(&mut commit.raw);
        let files = raw
            .iter()
            .map(|e| file_change(e, &blobs, &mut parsed))
            .collect();
        rows.push(Row {
            commit,
            files: Some(files),
            entity: None,
        });
    }
    Ok(rows)
}

/// Take the text up to the next NUL off the front of `rest`.
fn field<'a>(rest: &mut &'a str) -> Result<&'a str> {
    let (head, tail) = rest
        .split_once('\0')
        .context("truncated `git log` output")?;
    *rest = tail;
    Ok(head)
}

/// Parse `git log -z` output in [`FORMAT`], with an optional `--raw` diff
/// after each commit's fields. Records are read by NUL position only: git
/// allows any other byte, the record separator included, in messages, author
/// names and paths.
fn parse_log(out: &str) -> Result<Vec<Commit>> {
    let mut commits = Vec::new();
    let mut rest = out;
    while !rest.is_empty() {
        rest = rest
            .strip_prefix('\x1e')
            .context("unexpected `git log` output between commits")?;
        let sha = field(&mut rest)?;
        if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("unexpected commit id in `git log` output: {sha:?}");
        }
        let parents = field(&mut rest)?;
        let author = field(&mut rest)?;
        let email = field(&mut rest)?;
        let subject = field(&mut rest)?;
        let body = field(&mut rest)?;
        // A diff, when there is one: a newline, then `:<meta>` and one path,
        // or two for a rename or copy.
        let raw = match rest.strip_prefix('\n') {
            None => Vec::new(),
            Some(diff) => {
                rest = diff;
                while rest.starts_with(':') {
                    let meta = field(&mut rest)?;
                    let status = meta.rsplit(' ').next().unwrap_or_default();
                    let paths = if status.starts_with(['R', 'C']) { 2 } else { 1 };
                    for _ in 0..paths {
                        if field(&mut rest)?.is_empty() {
                            bail!("empty path in `git log` output: {meta}");
                        }
                    }
                }
                let (entries, _) = diff.split_at(diff.len() - rest.len());
                if entries.is_empty() {
                    bail!("truncated `git log` output");
                }
                gitread::parse_raw(entries)?
            }
        };
        commits.push(Commit {
            sha: sha.to_string(),
            parents: parents.split_whitespace().map(str::to_string).collect(),
            author: author.to_string(),
            email: email.to_string(),
            subject: subject.to_string(),
            body: body.to_string(),
            raw,
        });
    }
    Ok(commits)
}

/// Parsed entities by blob id: each version is parsed once, even when it is
/// one commit's new file and the next one's old file. `None`: no parse.
#[derive(Default)]
struct ParseCache(HashMap<String, Option<Rc<Vec<Entity>>>>);

impl ParseCache {
    fn get(&mut self, lang: Language, id: &str, src: &str) -> Option<Rc<Vec<Entity>>> {
        self.0
            .entry(id.to_string())
            .or_insert_with(|| parse_entities(lang, src).ok().map(Rc::new))
            .clone()
    }
}

/// The entities one file change touched. A file yonk can't parse (on
/// either side) is listed without entities.
fn file_change(
    e: &RawEntry,
    blobs: &HashMap<&str, Option<String>>,
    parsed: &mut ParseCache,
) -> FileChange {
    let status = match (&e.old, &e.new) {
        (None, _) => "added",
        (_, None) => "deleted",
        _ if e.from.is_some() => "renamed",
        _ => "modified",
    };
    let mut fc = FileChange {
        path: e.path.clone(),
        from: e.from.clone(),
        status,
        entities: Vec::new(),
    };
    let Some(lang) = Language::from_path(Path::new(&e.path)) else {
        return fc;
    };
    // An absent side is an empty file with no entities; a missing,
    // non-UTF-8 or unparsable blob means no entity list.
    let mut side = |id: &Option<String>| -> Option<(Rc<Vec<Entity>>, &str)> {
        match id {
            None => Some((Rc::new(Vec::new()), "")),
            Some(id) => {
                let src = blobs.get(id.as_str())?.as_deref()?;
                Some((parsed.get(lang, id, src)?, src))
            }
        }
    };
    let Some((old_ents, old_src)) = side(&e.old) else {
        return fc;
    };
    let Some((new_ents, new_src)) = side(&e.new) else {
        return fc;
    };
    fc.entities = entity_changes(lang, (&old_ents, old_src), (&new_ents, new_src));
    fc
}

/// Named entities that differ between two parsed versions of a file.
fn entity_changes(
    lang: Language,
    old: (&[Entity], &str),
    new: (&[Entity], &str),
) -> Vec<EntChange> {
    let sources = Sources {
        base: old.1,
        ours: new.1,
        theirs: new.1,
    };
    let opts = MatchOptions::for_language(lang);
    let mut out: Vec<EntChange> = match_entities_with(old.0, new.0, new.0, sources, &opts)
        .into_iter()
        .filter(|m| m.kind != EntityKind::Interstitial)
        .filter_map(|m| {
            let (change, from) = match m.ours.change {
                Change::Modified => ("modified", None),
                Change::Added => ("added", None),
                Change::Deleted => ("deleted", None),
                Change::Renamed { from } => ("renamed", Some(from)),
                Change::Unchanged | Change::Moved | Change::Absent => return None,
            };
            Some(EntChange {
                name: m.name,
                kind: Some(kind_name(m.kind)),
                change,
                from,
            })
        })
        .collect();
    let rank = |c: &str| match c {
        "modified" => 0,
        "renamed" => 1,
        "added" => 2,
        _ => 3,
    };
    out.sort_by_key(|c| rank(c.change));
    out
}

// ---------------------------------------------------------------------------
// One entity's history.

fn entity_rows(top: &Path, range: &str, path: &str, symbol: &str, max: usize) -> Result<Vec<Row>> {
    if max == 0 {
        return Ok(Vec::new());
    }
    let hits = blame::walk(top, range, path, symbol, max)?;
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    // The walk knows subjects and beads; author email, body and parents
    // (for the author kind and the merge flag) come from one more git call.
    let mut argv = vec![
        "log",
        "--no-color",
        "--no-show-signature",
        "-z",
        "--no-walk=unsorted",
        FORMAT,
    ];
    argv.extend(hits.iter().map(|h| h.sha.as_str()));
    argv.push("--");
    let meta = parse_log(&gitread::git(top, &argv)?)?;
    let mut by_sha: HashMap<String, Commit> =
        meta.into_iter().map(|c| (c.sha.clone(), c)).collect();
    let mut rows = Vec::with_capacity(hits.len());
    for h in hits {
        let commit = by_sha
            .remove(&h.sha)
            .with_context(|| format!("git log has no commit {}", h.sha))?;
        let from = match &h.touch {
            Touch::Renamed(from) => Some(from.clone()),
            _ => None,
        };
        let change = EntChange {
            name: h.entity.clone(),
            kind: None,
            change: h.touch.name(),
            from,
        };
        rows.push(Row {
            commit,
            files: None,
            entity: Some((h.path.clone(), change)),
        });
    }
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Author kind.

/// Co-author names (lower case) that mark a coding agent.
const AGENT_NAMES: &[&str] = &[
    "claude",
    "anthropic",
    "codex",
    "openai",
    "copilot",
    "cursor",
    "gemini",
    "aider",
    "devin",
    "openhands",
    "[bot]",
];

/// Trailer keys (lower case) whose presence marks an agent commit.
const AGENT_TRAILERS: &[&str] = &[
    "agent",
    "agent-id",
    "yonk-agent",
    "generated-by",
    "claude-session",
];

fn bot_suffix(s: &str) -> bool {
    let s = s.trim().to_ascii_lowercase();
    ["[bot]", "-bot", "_bot"].iter().any(|b| s.ends_with(b))
}

/// `agent` or `person`; see the module docs.
fn author_kind(name: &str, email: &str, body: &str) -> &'static str {
    let local = email.split('@').next().unwrap_or_default();
    let trailer = body.lines().any(|line| {
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        let key = key.trim().to_ascii_lowercase();
        if key.contains(' ') || value.trim().is_empty() {
            return false;
        }
        if key == "co-authored-by" {
            let v = value.to_ascii_lowercase();
            return AGENT_NAMES.iter().any(|a| v.contains(a));
        }
        AGENT_TRAILERS.contains(&key.as_str())
    });
    if bot_suffix(name) || bot_suffix(local) || trailer {
        "agent"
    } else {
        "person"
    }
}

// ---------------------------------------------------------------------------
// Output.

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn ent_text(e: &EntChange) -> String {
    match (e.change, &e.from) {
        ("renamed", Some(from)) => format!("{from}->{}", e.name),
        ("added", _) => format!("+{}", e.name),
        ("deleted", _) => format!("-{}", e.name),
        _ => format!("~{}", e.name),
    }
}

/// The text form of a file's entity changes: duplicates dropped, and a
/// member left out when its class has the same change (`+Cart` covers
/// `+Cart.add`). A last item `(+N more)` counts what was left out.
fn compact(ents: &[EntChange]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in ents {
        let covered = matches!(e.change, "added" | "deleted")
            && ents.iter().any(|p| {
                p.change == e.change
                    && e.name
                        .strip_prefix(p.name.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
            });
        let text = ent_text(e);
        if !covered && !out.contains(&text) {
            out.push(text);
        }
    }
    let left_out = ents.len() - out.len();
    if left_out > 0 {
        out.push(format!("(+{left_out} more)"));
    }
    out
}

/// One commit as one line: control characters (a newline in a path, an escape
/// in a subject) are printed escaped, so no commit can look like two.
fn render(r: &Row) -> String {
    let c = &r.commit;
    let mut line = format!(
        "{} {} {}",
        short(&c.sha),
        author_kind(&c.author, &c.email, &c.body),
        c.subject
    );
    if let Some(b) = blame::bead_line(&c.body) {
        line.push_str(&format!(" (Bead: {b})"));
    }
    if c.is_merge() {
        line.push_str(" [merge]");
    }
    if let Some((path, e)) = &r.entity {
        let note = match (e.change, &e.from) {
            ("renamed", Some(from)) => format!("renamed {from} -> {}", e.name),
            ("added", _) => format!("added {}", e.name),
            ("changed", _) => format!("~{} (unparsed parent)", e.name),
            ("merge", _) => format!("~{} (in merge)", e.name),
            _ => format!("~{}", e.name),
        };
        line.push_str(&format!(" | {path}: {note}"));
    }
    if let Some(files) = &r.files {
        let parts: Vec<String> = files
            .iter()
            .map(|f| {
                let mut p = f.path.clone();
                if let Some(from) = &f.from {
                    p.push_str(&format!("<-{from}"));
                }
                // A whole file added or deleted: its entities are all `+`
                // or `-`, so the marker stands for all of them, without a
                // count (JSON lists them).
                match f.status {
                    "added" | "deleted" => p.push_str(&format!(" ({})", f.status)),
                    _ => {
                        let names = compact(&f.entities);
                        if !names.is_empty() {
                            p.push_str(&format!(": {}", names.join(" ")));
                        }
                    }
                }
                p
            })
            .collect();
        if !parts.is_empty() {
            line.push_str(&format!(" | {}", parts.join("; ")));
        }
    }
    if line.contains(char::is_control) {
        line = line.chars().fold(String::new(), |mut out, c| {
            if c.is_control() {
                out.extend(c.escape_default());
            } else {
                out.push(c);
            }
            out
        });
    }
    line
}

fn ent_json(e: &EntChange) -> Value {
    json!({
        "name": e.name,
        "kind": e.kind,
        "change": e.change,
        "from": e.from,
    })
}

fn to_json(range: &str, paths: &[String], entity: Option<&str>, rows: &[Row]) -> Value {
    let commits: Vec<Value> = rows
        .iter()
        .map(|r| {
            let c = &r.commit;
            let files = r.files.as_ref().map(|files| {
                files
                    .iter()
                    .map(|f| {
                        json!({
                            "path": f.path,
                            "from": f.from,
                            "status": f.status,
                            "entities": f.entities.iter().map(ent_json).collect::<Vec<_>>(),
                        })
                    })
                    .collect::<Vec<_>>()
            });
            let entity = r.entity.as_ref().map(|(path, e)| {
                let mut v = ent_json(e);
                v["path"] = json!(path);
                v
            });
            json!({
                "sha": c.sha,
                "short": short(&c.sha),
                "parents": c.parents,
                "merge": c.is_merge(),
                "author": c.author,
                "author_kind": author_kind(&c.author, &c.email, &c.body),
                "subject": c.subject,
                "bead": blame::bead_line(&c.body),
                "files": files,
                "entity": entity,
            })
        })
        .collect();
    json_out::log(json!({
        "range": range,
        "paths": paths,
        "entity": entity,
        "commits": commits,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author_kind_from_suffix_and_trailers() {
        let cases = [
            ("Ann", "ann@example.com", "", "person"),
            (
                "dependabot[bot]",
                "49699333+dependabot[bot]@users.noreply.github.com",
                "",
                "agent",
            ),
            ("ci-bot", "ci@example.com", "", "agent"),
            ("Ann", "release_bot@example.com", "", "agent"),
            ("Talbot", "talbot@example.com", "", "person"),
            (
                "Ann",
                "a@x",
                "Co-Authored-By: Claude Opus <noreply@anthropic.com>",
                "agent",
            ),
            (
                "Ann",
                "a@x",
                "Co-authored-by: Bob <bob@example.com>",
                "person",
            ),
            ("Ann", "a@x", "body\n\nAgent: worker-3", "agent"),
            (
                "Ann",
                "a@x",
                "Claude-Session: https://example.com/s",
                "agent",
            ),
            ("Ann", "a@x", "The agent: was here", "person"),
            ("Ann", "a@x", "Agent:", "person"),
        ];
        for (name, email, body, want) in cases {
            assert_eq!(
                author_kind(name, email, body),
                want,
                "{name} {email} {body:?}"
            );
        }
    }

    #[test]
    fn compact_drops_duplicates_and_covered_members() {
        let e = |name: &str, change: &'static str| EntChange {
            name: name.to_string(),
            kind: None,
            change,
            from: None,
        };
        let ents = [
            e("total", "modified"),
            e("Cart", "added"),
            e("Cart.add", "added"),
            e("Repo", "added"),
            e("Repo", "added"),
            e("Old.m", "deleted"),
            e("Shop.pay", "modified"),
        ];
        assert_eq!(
            compact(&ents),
            [
                "~total",
                "+Cart",
                "+Repo",
                "-Old.m",
                "~Shop.pay",
                "(+2 more)"
            ]
        );
    }

    #[test]
    fn parses_log_records_with_and_without_raw() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let out = format!(
            "\x1e{a}\0p1 p2\0Ann\0a@x\0Merge x\0Bead: y-1\n\0\n:100644 100644 {a} {b} M\0src/a.ts\0\
             \x1e{b}\0p1\0Bo\0b@x\0fix\0\0"
        );
        let c = parse_log(&out).unwrap();
        assert_eq!(c.len(), 2);
        assert!(c[0].is_merge());
        assert_eq!(c[0].raw.len(), 1);
        assert_eq!(c[0].raw[0].path, "src/a.ts");
        assert_eq!(blame::bead_line(&c[0].body).as_deref(), Some("y-1"));
        assert!(!c[1].is_merge());
        assert!(c[1].raw.is_empty());
        assert_eq!(c[1].subject, "fix");
    }

    #[test]
    fn a_record_separator_in_a_field_does_not_split_the_commit() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let out = format!(
            "\x1e{a}\0{b}\0A\x1enn\0a@x\0a\x1eb\0one\x1e{b}\n\0\n\
             :100644 100644 {a} {b} M\0\x1ex.ts\0\
             \x1e{b}\0\0Bo\0b@x\0fix\0\0"
        );
        let c = parse_log(&out).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].author.as_str(), c[0].subject.as_str()),
            ("A\x1enn", "a\x1eb")
        );
        assert_eq!(c[0].body, format!("one\x1e{b}\n"));
        assert_eq!(c[0].raw.len(), 1);
        assert_eq!(c[0].raw[0].path, "\x1ex.ts");
        assert_eq!((c[1].sha.as_str(), c[1].subject.as_str()), (&b[..], "fix"));
    }

    #[test]
    fn cut_log_output_is_an_error() {
        let a = "a".repeat(40);
        let commit = format!("\x1e{a}\0\0Ann\0a@x\0fix\0\0");
        let meta = format!(":100644 100644 {a} {a} M\0");
        for cut in [
            "\x1e".to_string(),
            format!("\x1e{a}\0\0Ann\0a@"),
            format!("\x1e{a}\0\0Ann\0a@x\0fix\0"),
            format!("{commit}\n"),
            format!("{commit}\n{meta}"),
            format!("{commit}\n{meta}a.ts"),
            format!("{commit}\n{meta}\0"),
        ] {
            assert!(parse_log(&cut).is_err(), "{cut:?}");
        }
        assert_eq!(parse_log(&commit).unwrap().len(), 1);
    }

    #[test]
    fn a_newline_in_a_path_stays_on_the_commits_line() {
        let a = "a".repeat(40);
        let out = format!(
            "\x1e{a}\0\0Ann\0a@x\0f\x1b[31mix é\0\0\n:100644 100644 {a} {a} M\0a\nbbbbbbb person x\0"
        );
        let mut commit = parse_log(&out).unwrap().remove(0);
        let raw = std::mem::take(&mut commit.raw);
        let files = raw
            .iter()
            .map(|e| file_change(e, &HashMap::new(), &mut ParseCache::default()))
            .collect();
        let row = Row {
            commit,
            files: Some(files),
            entity: None,
        };
        assert_eq!(
            render(&row),
            "aaaaaaa person f\\u{1b}[31mix é | a\\nbbbbbbb person x"
        );
    }

    /// Real git output, with a record separator in the message and
    /// `log.showSignature` on, which prints text before a signed commit.
    #[test]
    fn list_rows_reads_separators_and_signed_commits_from_git() {
        let dir = std::env::temp_dir().join(format!("yonk-log-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env("GIT_AUTHOR_NAME", "T")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "T")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "log.showSignature", "true"]);
        std::fs::write(dir.join("a.py"), "def f():\n    return 1\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "base"]);
        std::fs::write(dir.join("a.py"), "def f():\n    return 2\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "a\x1eb\n\nwhy\x1enot"]);
        // The same commit with a signature nobody can verify.
        let object = run(&["cat-file", "commit", "HEAD"]);
        let (head, message) = object.split_once("\n\n").unwrap();
        let file = dir.join("signed");
        std::fs::write(
            &file,
            format!(
                "{head}\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n eA==\n -----END PGP SIGNATURE-----\n\n{message}\n"
            ),
        )
        .unwrap();
        let signed = run(&["hash-object", "-t", "commit", "-w", "signed"]);

        for entities in [false, true] {
            let rows = list_rows(&dir, &signed, &[], 20, entities).unwrap();
            assert_eq!(rows.len(), 2);
            let c = &rows[0].commit;
            assert_eq!((&c.sha, c.subject.as_str()), (&signed, "a\x1eb"));
            assert_eq!(c.body, "why\x1enot\n");
            assert_eq!(rows[1].commit.subject, "base");
            let changes = if entities { " | a.py: ~f" } else { "" };
            assert!(
                render(&rows[0]).ends_with(&format!(" person a\\u{{1e}}b{changes}")),
                "{}",
                render(&rows[0])
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn entity_changes_name_renames_adds_and_deletes() {
        let old = "def keep():\n    return 1\n\n\ndef gone():\n    return 2\n\n\ndef old_name(a, b):\n    x = a + b\n    y = x * 2\n    return y\n";
        let new = "def keep():\n    return 10\n\n\ndef new_name(a, b):\n    x = a + b\n    y = x * 2\n    return y\n\n\ndef fresh():\n    return 3\n";
        let lang = Language::Python;
        let oe = parse_entities(lang, old).unwrap();
        let ne = parse_entities(lang, new).unwrap();
        let got: Vec<String> = entity_changes(lang, (&oe, old), (&ne, new))
            .iter()
            .map(ent_text)
            .collect();
        assert_eq!(got, ["~keep", "old_name->new_name", "+fresh", "-gone"]);
    }
}

/// Any commit message, author name and path is read back as it was written,
/// and nothing is left out of the text without a count.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// At least 256 cases; a larger `PROPTEST_CASES` raises it.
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

    /// Never NUL: git can't store it in any of these fields.
    const PIECES: &[&str] = &[
        "\x1e",
        "\x1f",
        "\x1b[31m",
        "\t",
        "\r",
        "\r\n",
        "\n",
        "\n\n",
        "é",
        "日本",
        "🦀",
        "\u{2028}",
        "fix",
        "a b",
        "Bead: y-1",
        "Co-Authored-By: Claude <a@x>",
        ":100644 100644 a b M",
        " | ",
        " [merge]",
        "\x1eaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ];

    /// Text for a body or a path.
    fn text() -> impl Strategy<Value = String> {
        prop::collection::vec(select(PIECES), 0..6).prop_map(|p| p.concat())
    }

    /// Text for a subject, author or email, where git folds newlines.
    fn line() -> impl Strategy<Value = String> {
        text().prop_map(|t| t.replace('\n', ""))
    }

    fn path() -> impl Strategy<Value = String> {
        (text(), select(&["a.ts", "b.py", "notes.txt"][..])).prop_map(|(t, end)| t + end)
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Kind {
        Modified,
        Added,
        Deleted,
        Renamed,
        Copied,
        Submodule,
    }
    use Kind::*;

    #[derive(Debug, Clone)]
    struct Entry {
        kind: Kind,
        path: String,
        /// The second path of a rename or copy.
        to: String,
    }

    /// `path`, `from`, `old` and `new` of a [`RawEntry`].
    type Raw = (String, Option<String>, Option<String>, Option<String>);

    fn raw(e: &RawEntry) -> Raw {
        (e.path.clone(), e.from.clone(), e.old.clone(), e.new.clone())
    }

    impl Entry {
        fn render(&self) -> String {
            let (a, b, z) = ("a".repeat(40), "b".repeat(40), "0".repeat(40));
            let Entry { kind, path, to } = self;
            match kind {
                Modified => format!(":100644 100755 {a} {b} M\0{path}\0"),
                Added => format!(":000000 100644 {z} {b} A\0{path}\0"),
                Deleted => format!(":100644 000000 {a} {z} D\0{path}\0"),
                Renamed => format!(":100644 100644 {a} {b} R087\0{path}\0{to}\0"),
                Copied => format!(":100644 100644 {a} {b} C100\0{path}\0{to}\0"),
                Submodule => format!(":160000 160000 {a} {b} M\0{path}\0"),
            }
        }

        /// What is read back; submodules are skipped.
        fn expected(&self) -> Option<Raw> {
            let (a, b) = (Some("a".repeat(40)), Some("b".repeat(40)));
            let (path, to) = (self.path.clone(), self.to.clone());
            Some(match self.kind {
                Modified => (path, None, a, b),
                Added => (path, None, None, b),
                Deleted => (path, None, a, None),
                Renamed => (to, Some(path), a, b),
                Copied => (to, None, a, b),
                Submodule => return None,
            })
        }
    }

    #[derive(Debug, Clone)]
    struct Spec {
        parents: usize,
        author: String,
        email: String,
        subject: String,
        body: String,
        entries: Vec<Entry>,
    }

    /// Every field of a commit, comparable.
    type Fields = (String, Vec<String>, [String; 4], Vec<Raw>);

    fn fields(c: &Commit) -> Fields {
        (
            c.sha.clone(),
            c.parents.clone(),
            [&c.author, &c.email, &c.subject, &c.body].map(String::clone),
            c.raw.iter().map(raw).collect(),
        )
    }

    fn sha(i: usize) -> String {
        format!("{:040x}", i + 1)
    }

    impl Spec {
        fn parents(&self) -> Vec<String> {
            (0..self.parents).map(|p| sha(p + 100)).collect()
        }

        /// The `i`th commit with its first `entries` diff entries.
        fn expected(&self, i: usize, entries: usize) -> Fields {
            (
                sha(i),
                self.parents(),
                [&self.author, &self.email, &self.subject, &self.body].map(String::clone),
                self.entries[..entries]
                    .iter()
                    .filter_map(Entry::expected)
                    .collect(),
            )
        }
    }

    fn specs() -> impl Strategy<Value = Vec<Spec>> {
        let kind = select(&[Modified, Added, Deleted, Renamed, Copied, Submodule][..]);
        let entry = (kind, path(), path()).prop_map(|(kind, path, to)| Entry { kind, path, to });
        let spec = (
            0usize..4,
            line(),
            line(),
            line(),
            text(),
            prop::collection::vec(entry, 0..4),
        )
            .prop_map(|(parents, author, email, subject, body, entries)| Spec {
                parents,
                author,
                email,
                subject,
                body,
                entries,
            });
        prop::collection::vec(spec, 1..6)
    }

    /// An offset where cut output still parses: how many commits it holds,
    /// and how many diff entries of the last one.
    #[derive(Debug, Clone, Copy)]
    struct Cut {
        at: usize,
        commits: usize,
        entries: usize,
    }

    /// `git log` output for the commits, and every offset where it may be cut.
    ///
    /// The format has one limit: a cut exactly between a commit's message and
    /// its diff, or between two diff entries, looks complete. `gitread::git`
    /// fails when git exits non-zero, so such output is not parsed.
    fn log_text(specs: &[Spec]) -> (String, Vec<Cut>) {
        let mut out = String::new();
        let mut cuts = vec![Cut {
            at: 0,
            commits: 0,
            entries: 0,
        }];
        for (i, s) in specs.iter().enumerate() {
            out.push_str(&format!(
                "\x1e{}\0{}\0{}\0{}\0{}\0{}\0",
                sha(i),
                s.parents().join(" "),
                s.author,
                s.email,
                s.subject,
                s.body
            ));
            let mut cut = |at, entries| {
                cuts.push(Cut {
                    at,
                    commits: i + 1,
                    entries,
                });
            };
            cut(out.len(), 0);
            for (n, e) in s.entries.iter().enumerate() {
                if n == 0 {
                    out.push('\n');
                }
                out.push_str(&e.render());
                cut(out.len(), n + 1);
            }
        }
        (out, cuts)
    }

    fn expected(specs: &[Spec], cut: Cut) -> Vec<Fields> {
        let commits = specs[..cut.commits].iter().enumerate();
        commits
            .map(|(i, s)| {
                let last = i + 1 == cut.commits;
                s.expected(i, if last { cut.entries } else { s.entries.len() })
            })
            .collect()
    }

    /// The offsets to cut at: some at random, the legal ones and their
    /// neighbours.
    fn offsets(text: &str, cuts: &[Cut], random: &[Index]) -> Vec<usize> {
        let near = cuts
            .iter()
            .flat_map(|c| [c.at.saturating_sub(1), c.at, c.at + 1]);
        random
            .iter()
            .map(|i| i.index(text.len() + 1))
            .chain(near)
            .filter(|&at| text.is_char_boundary(at))
            .collect()
    }

    /// A row as `--entities` builds it, with `ents` in every file.
    fn row(mut commit: Commit, ents: &[EntChange]) -> Row {
        let files = std::mem::take(&mut commit.raw)
            .iter()
            .map(|e| FileChange {
                entities: ents.to_vec(),
                ..file_change(e, &HashMap::new(), &mut ParseCache::default())
            })
            .collect();
        Row {
            commit,
            files: Some(files),
            entity: None,
        }
    }

    fn ents() -> impl Strategy<Value = Vec<EntChange>> {
        let names = &["Cart", "Cart.add", "Cart.add.x", "Cartoon", "Repo", "é.m"][..];
        let changes = &["modified", "added", "deleted", "renamed"][..];
        let ent =
            (select(names), select(changes), select(names)).prop_map(|(name, change, from)| {
                EntChange {
                    name: name.to_string(),
                    kind: None,
                    change,
                    from: (change == "renamed").then(|| from.to_string()),
                }
            });
        prop::collection::vec(ent, 0..9)
    }

    /// The items of [`compact`] and the count in its `(+N more)`, 0 if absent.
    fn shown(ents: &[EntChange]) -> (Vec<String>, usize) {
        let mut items = compact(ents);
        let more = items.last().and_then(|l| {
            let n = l.strip_prefix("(+")?.strip_suffix(" more)")?;
            n.parse().ok()
        });
        if more.is_some() {
            items.pop();
        }
        (items, more.unwrap_or(0))
    }

    #[derive(Debug, Clone, Copy)]
    enum Edit {
        Delete,
        Duplicate,
        Insert(char),
    }

    fn edits() -> impl Strategy<Value = Vec<(Index, Edit)>> {
        let edit = prop_oneof![
            Just(Edit::Delete),
            Just(Edit::Duplicate),
            select(&['\0', '\x1e', '\n', ':', ' ', 'R', 'é'][..]).prop_map(Edit::Insert),
        ];
        prop::collection::vec((any::<Index>(), edit), 1..5)
    }

    fn garble(text: &str, edits: &[(Index, Edit)]) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        for (at, edit) in edits {
            if chars.is_empty() {
                break;
            }
            let at = at.index(chars.len());
            match edit {
                Edit::Delete => {
                    chars.remove(at);
                }
                Edit::Duplicate => chars.insert(at, chars[at]),
                Edit::Insert(c) => chars.insert(at, *c),
            }
        }
        chars.into_iter().collect()
    }

    /// Parse any text and, if that works, print it in every form.
    fn read_and_print(text: &str) {
        if let Ok(commits) = parse_log(text) {
            let rows: Vec<Row> = commits.into_iter().map(|c| row(c, &[])).collect();
            for r in &rows {
                render(r);
            }
            to_json("HEAD", &[], None, &rows);
            git_bytes(&rows);
        }
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn every_commit_once_in_order(specs in specs()) {
            let (text, cuts) = log_text(&specs);
            let got: Vec<Fields> = parse_log(&text).unwrap().iter().map(fields).collect();
            prop_assert_eq!(got, expected(&specs, cuts[cuts.len() - 1]));
        }

        #[test]
        fn cut_output_is_an_error_or_whole_commits(
            specs in specs(),
            random in prop::collection::vec(any::<Index>(), 8),
        ) {
            let (text, cuts) = log_text(&specs);
            for at in offsets(&text, &cuts, &random) {
                let got = parse_log(&text[..at])
                    .ok()
                    .map(|c| c.iter().map(fields).collect::<Vec<_>>());
                let want = cuts.iter().find(|c| c.at == at).map(|c| expected(&specs, *c));
                prop_assert_eq!(got, want, "cut at {} of {:?}", at, text);
            }
        }

        #[test]
        fn garbage_never_panics(any in any::<String>(), specs in specs(), edits in edits()) {
            read_and_print(&any);
            read_and_print(&garble(&log_text(&specs).0, &edits));
        }

        #[test]
        fn one_row_is_one_line(specs in specs(), ents in ents()) {
            for c in parse_log(&log_text(&specs).0).unwrap() {
                let mut subject = String::new();
                for ch in c.subject.chars() {
                    if ch.is_control() {
                        subject.extend(ch.escape_default());
                    } else {
                        subject.push(ch);
                    }
                }
                let start = short(&c.sha).to_string();
                let line = render(&row(c, &ents));
                prop_assert!(!line.contains(char::is_control), "{:?}", line);
                prop_assert!(line.starts_with(&start), "{:?}", line);
                prop_assert!(line.contains(&subject), "{:?} not in {:?}", subject, line);
            }
        }

        #[test]
        fn no_entity_is_dropped_silently(ents in ents(), specs in specs()) {
            let (items, more) = shown(&ents);
            prop_assert_eq!(items.len() + more, ents.len());
            for e in &ents {
                let covers = |p: &EntChange| {
                    p.change == e.change
                        && matches!(e.change, "added" | "deleted")
                        && e.name.starts_with(&format!("{}.", p.name))
                };
                let named = items.contains(&ent_text(e))
                    || ents.iter().any(|p| covers(p) && items.contains(&ent_text(p)));
                prop_assert!(named, "{:?} missing from {:?}", e, items);
            }
            for status in ["modified", "renamed", "added", "deleted"] {
                let file = FileChange {
                    path: "a.ts".to_string(),
                    from: None,
                    status,
                    entities: ents.clone(),
                };
                let (text, _) = log_text(&specs[..1]);
                let commit = parse_log(&text).unwrap().remove(0);
                let line = render(&Row { commit, files: Some(vec![file]), entity: None });
                // The marker of a whole added or deleted file stands for all
                // of its entities.
                let end = match status {
                    "added" | "deleted" => format!(" | a.ts ({status})"),
                    _ if ents.is_empty() => " | a.ts".to_string(),
                    _ => format!(" | a.ts: {}", compact(&ents).join(" ")),
                };
                prop_assert!(line.ends_with(&end), "{:?} does not end with {:?}", line, end);
            }
        }
    }

    /// The generator must produce what the properties are about.
    #[test]
    fn the_generator_reaches_the_parser() {
        let counts = RefCell::new(BTreeMap::<&str, usize>::new());
        let input = (specs(), prop::collection::vec(any::<Index>(), 8), ents());
        TestRunner::new(config())
            .run(&input, |(specs, random, ents)| {
                let mut counts = counts.borrow_mut();
                let mut count =
                    |what, hit: bool| *counts.entry(what).or_default() += usize::from(hit);
                let (text, cuts) = log_text(&specs);
                for c in parse_log(&text).unwrap() {
                    count("separator in subject", c.subject.contains('\x1e'));
                    count("separator in body", c.body.contains('\x1e'));
                    count("separator in author", c.author.contains('\x1e'));
                    count(
                        "separator in path",
                        c.raw.iter().any(|e| e.path.contains('\x1e')),
                    );
                    count("merge", c.is_merge());
                    count("rename", c.raw.iter().any(|e| e.from.is_some()));
                    count("non-ASCII", !c.subject.is_ascii());
                }
                for at in offsets(&text, &cuts, &random) {
                    let got = parse_log(&text[..at]);
                    count(
                        "cut accepted",
                        at < text.len() && got.as_ref().is_ok_and(|c| !c.is_empty()),
                    );
                    count("cut rejected", got.is_err());
                }
                count("entities left out", shown(&ents).1 > 0);
                Ok(())
            })
            .unwrap();
        let counts = counts.into_inner();
        assert_eq!(counts.len(), 10, "{counts:?}");
        for (what, n) in &counts {
            assert!(*n >= 20, "only {n} of {what}: {counts:?}");
        }
    }
}
