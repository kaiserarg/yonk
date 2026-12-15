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
    let mut argv = vec!["log", "--no-color", "-z", FORMAT, &n];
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

/// Parse `git log -z` output in [`FORMAT`], with an optional `--raw` diff
/// after each commit's fields.
fn parse_log(out: &str) -> Result<Vec<Commit>> {
    let mut commits = Vec::new();
    for rec in out.split('\x1e').skip(1) {
        let mut f = rec.splitn(7, '\0');
        let mut next = || f.next().unwrap_or_default();
        let (sha, parents, author, email, subject, body) =
            (next(), next(), next(), next(), next(), next());
        let rest = next();
        if sha.is_empty() {
            continue;
        }
        let raw = match rest.trim_start_matches(['\n', '\0']) {
            "" => Vec::new(),
            r => gitread::parse_raw(r)?,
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
    let mut argv = vec!["log", "--no-color", "-z", "--no-walk=unsorted", FORMAT];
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
/// `+Cart.add`).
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
    out
}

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
                // or `-`, so the text names the file only (JSON lists them).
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
            ["~total", "+Cart", "+Repo", "-Old.m", "~Shop.pay"]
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
