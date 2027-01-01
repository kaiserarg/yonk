//! `yonk diff`: a diff by function. Bead yonk-5ns.2.
//!
//! `git diff` makes a reviewer read every hunk. `yonk diff` lists, per
//! file, the entities a change added, deleted, modified, renamed or moved,
//! with `+/-` line counts and flags for a changed signature, export or
//! visibility; `yonk diff --entity <path>::<name>` then opens one of them.
//!
//! ```text
//! M src/cart.ts +7 -4
//!   ~ fn total +2 -1
//!   ~ fn add +1 -1 signature
//!   > fn sumAll <- sum
//!   + fn clear +3
//!   - fn legacy -4
//! M README.md +2 -1 (unsupported language: git diff -- README.md)
//! ```
//!
//! Sides, as in `git diff`: no argument compares the index with the
//! worktree, `--staged` HEAD (or `<rev>`) with the index, `<rev>` that
//! commit with the worktree, `<a>..<b>` and `<a>...<b>` two commits.
//! One `git diff --raw`, one `git cat-file --batch`, and each version parsed
//! once ([`yonk_core::entity_diff::diff_file`]).

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::entity_diff::{
    diff_file, line_of, unified, DeltaKind, EntityDelta, Fallback, FileDiff,
};

use yonk_core::parse::{last_part, names_key, shown_member};

use crate::gitread;
use crate::outline::kind_label;
use crate::status::shown;

/// Entities at most this many lines long (old plus new) are shown whole by
/// `--entity`; longer ones as hunks.
const WHOLE_LINES: usize = 60;
/// Context lines around each hunk of a long entity.
const CONTEXT: usize = 3;

#[derive(Args, Debug)]
pub struct DiffArgs {
    /// What to compare: `<rev>` (with the worktree), `<a>..<b>` or `<a>...<b>`.
    /// Default: the index with the worktree, as `git diff`.
    pub range: Option<String>,
    /// Compare HEAD (or `<rev>`) with the index: what `git commit` would record.
    #[arg(long, visible_alias = "cached")]
    pub staged: bool,
    /// Open one changed entity: `<path>::<name>` (members as `Class.member`).
    /// Prints its old and new text, or tight hunks when it is long.
    #[arg(long, value_name = "PATH::NAME")]
    pub entity: Option<String>,
    /// With `--entity`: always print the whole old and new text.
    #[arg(long, requires = "entity")]
    pub full: bool,
    /// Print the diff as JSON.
    #[arg(long)]
    pub json: bool,
    /// Limit the diff to these paths (after `--`).
    #[arg(last = true, value_name = "PATH")]
    pub paths: Vec<String>,
}

pub fn run(args: DiffArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top = gitread::git(&cwd, &["rev-parse", "--show-toplevel"])
        .context("not inside a git repository")?;
    let top = PathBuf::from(top.trim());
    let entries = changed_files(&cwd, &args)?;
    if let Some(target) = &args.entity {
        let prefix = gitread::git(&cwd, &["rev-parse", "--show-prefix"]).unwrap_or_default();
        return open_entity(&cwd, &top, prefix.trim(), &entries, target, &args);
    }
    let files = load_diffs(&cwd, &top, &entries)?;
    let out = if args.json {
        format!("{}\n", list_json(&args, &files))
    } else {
        render_list(&files, crate::agent_out::hints())
    };
    print_out(&out);
    let git: u64 = files.iter().map(git_bytes).sum();
    crate::stats_cmd::record_view("diff", out.len(), git);
    Ok(ExitCode::SUCCESS)
}

fn print_out(s: &str) {
    use std::io::Write;
    // A closed pipe (`yonk diff | head`) is not an error.
    let _ = std::io::stdout().lock().write_all(s.as_bytes());
}

// ---------------------------------------------------------------------------
// Git.

/// Each changed file with its entity diff, as `yonk diff [--staged] [<rev>]`
/// reads them; for `yonk save` (bead yonk-5ns.6).
pub(crate) fn entity_diffs(
    cwd: &Path,
    top: &Path,
    range: Option<&str>,
    staged: bool,
) -> Result<Vec<(String, FileDiff)>> {
    let args = DiffArgs {
        range: range.map(str::to_owned),
        staged,
        entity: None,
        full: false,
        json: false,
        paths: Vec::new(),
    };
    let entries = changed_files(cwd, &args)?;
    Ok(load_diffs(cwd, top, &entries)?
        .into_iter()
        .map(|l| (l.entry.path, l.diff))
        .collect())
}

/// One changed file from `git diff --raw`.
#[derive(Debug, Clone)]
struct Entry {
    /// `A`, `D`, `M`, `R`, `T`, `C`, or `U` (unmerged: neither side is read).
    status: char,
    /// Root-relative path on the new side.
    path: String,
    /// The old path of a rename or copy.
    from: Option<String>,
    /// Old blob id (`None`: absent).
    old: Option<String>,
    /// New blob id (`None`: absent or, with `worktree`, read from disk).
    new: Option<String>,
    /// The new side lives in the worktree.
    worktree: bool,
}

/// `git diff --raw -z` for the sides `args` names.
fn changed_files(cwd: &Path, args: &DiffArgs) -> Result<Vec<Entry>> {
    let mut cmd: Vec<&str> = vec![
        "diff",
        "--raw",
        "-z",
        "--no-abbrev",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        "--ignore-submodules",
    ];
    if args.staged {
        cmd.push("--cached");
    }
    if let Some(r) = &args.range {
        if r.starts_with('-') {
            bail!("invalid revision `{r}`");
        }
        if args.staged && r.contains("..") {
            bail!("--staged takes one revision, not a range (`{r}`)");
        }
        cmd.push(r);
    }
    cmd.push("--");
    cmd.extend(args.paths.iter().map(String::as_str));
    let raw = gitread::git(cwd, &cmd)?;
    parse_raw(&raw)
}

/// Every record ends in NUL, so output cut inside a record is an error, never
/// a shorter list. Submodules are left out.
fn parse_raw(out: &str) -> Result<Vec<Entry>> {
    if out.is_empty() {
        return Ok(Vec::new());
    }
    let Some(body) = out.strip_suffix('\0') else {
        bail!("truncated `git diff --raw` output");
    };
    let mut fields = body.split('\0');
    let mut entries: Vec<Entry> = Vec::new();
    while let Some(meta) = fields.next() {
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old_id, new_id, status] = parts[..] else {
            bail!("unexpected `git diff --raw` line: {meta}");
        };
        let letter = status.chars().next().unwrap_or('M');
        let mut path = || match fields.next() {
            Some(p) if !p.is_empty() => Ok(p.to_string()),
            _ => bail!("truncated `git diff --raw` record: {meta}"),
        };
        let from = if matches!(letter, 'R' | 'C') {
            Some(path()?)
        } else {
            None
        };
        let path = path()?;
        if letter == 'U' {
            entries.push(Entry {
                status: letter,
                path,
                from: None,
                old: None,
                new: None,
                worktree: false,
            });
            continue;
        }
        // A submodule side has no text; a file replaced by one (or the
        // reverse) is still a change to the file.
        let present = |mode: &str| mode != "000000" && mode != "160000";
        if !present(old_mode) && !present(new_mode) {
            continue;
        }
        let zero = |id: &str| id.bytes().all(|b| b == b'0');
        entries.push(Entry {
            status: letter,
            path,
            from,
            old: (present(old_mode) && !zero(old_id)).then(|| old_id.to_string()),
            new: (present(new_mode) && !zero(new_id)).then(|| new_id.to_string()),
            worktree: present(new_mode) && zero(new_id),
        });
    }
    // Git lists a conflicted file as `U`, and with the worktree as `M` too:
    // keep the one that can be read.
    if entries.iter().any(|e| e.status == 'U') {
        let readable: HashSet<String> = entries
            .iter()
            .filter(|e| e.status != 'U')
            .map(|e| e.path.clone())
            .collect();
        entries.retain(|e| e.status != 'U' || !readable.contains(&e.path));
    }
    Ok(entries)
}

/// One file's versions and its entity diff.
struct Loaded {
    entry: Entry,
    old: Option<String>,
    new: Option<String>,
    diff: FileDiff,
}

/// Read every version (one `cat-file --batch`, plus worktree files) and
/// diff each file.
fn load_diffs(cwd: &Path, top: &Path, entries: &[Entry]) -> Result<Vec<Loaded>> {
    let ids: Vec<&str> = entries
        .iter()
        .flat_map(|e| [e.old.as_deref(), e.new.as_deref()])
        .flatten()
        .collect();
    let blobs = gitread::cat_blobs(cwd, &ids)?;
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        // `Err(())`: the version exists but is not text.
        let side = |id: &Option<String>| -> Result<Option<String>, ()> {
            match id {
                None => Ok(None),
                Some(id) => blobs
                    .get(id.as_str())
                    .cloned()
                    .flatten()
                    .map(Some)
                    .ok_or(()),
            }
        };
        let old = side(&e.old);
        let new = match side(&e.new) {
            _ if e.worktree => read_worktree(&top.join(&e.path)),
            Err(()) if matches!(e.status, 'A' | 'R' | 'C') && !stored(cwd, e.new.as_deref()) => {
                read_worktree(&top.join(&e.path))
            }
            new => new,
        };
        out.push(load_one(e, old, new));
    }
    Ok(out)
}

/// Whether git has the blob `id`. To detect renames, git hashes the worktree
/// version of each new path and prints that id instead of zeros (also when no
/// rename is found), but does not store the blob: such a side lives in the
/// worktree.
fn stored(cwd: &Path, id: Option<&str>) -> bool {
    id.is_some_and(|id| gitread::git(cwd, &["cat-file", "-e", id]).is_ok())
}

/// Diff one file. A side is `Ok(None)` when absent, `Err` when not text.
fn load_one(e: &Entry, old: Result<Option<String>, ()>, new: Result<Option<String>, ()>) -> Loaded {
    let mut diff = match (&old, &new) {
        (Ok(o), Ok(n)) => diff_file(
            &e.path,
            o.as_deref().map(str::as_bytes),
            n.as_deref().map(str::as_bytes),
        ),
        // A binary side: let the core classify it as such.
        _ => diff_file(&e.path, Some(&[0xff]), None),
    };
    if e.status == 'U' {
        diff.fallback = Some(Fallback::Unparsed("unmerged".into()));
    }
    Loaded {
        entry: e.clone(),
        old: old.ok().flatten(),
        new: new.ok().flatten(),
        diff,
    }
}

/// A worktree file as text: `Ok(None)` when missing, `Err` when not text.
fn read_worktree(path: &Path) -> Result<Option<String>, ()> {
    match std::fs::symlink_metadata(path) {
        Err(_) => Ok(None),
        Ok(m) if m.file_type().is_symlink() => std::fs::read_link(path)
            .map(|t| Some(t.to_string_lossy().into_owned()))
            .map_err(|_| ()),
        Ok(_) => match std::fs::read(path) {
            Ok(b) => String::from_utf8(b).map(Some).map_err(|_| ()),
            Err(_) => Ok(None),
        },
    }
}

// ---------------------------------------------------------------------------
// The list.

fn flags(d: &EntityDelta) -> Vec<&'static str> {
    let mut f = Vec::new();
    if d.signature {
        f.push("signature");
    }
    if d.export {
        f.push("export");
    }
    if d.visibility {
        f.push("visibility");
    }
    f
}

fn counts(added: usize, removed: usize) -> String {
    match (added, removed) {
        (0, 0) => String::new(),
        (a, 0) => format!(" +{a}"),
        (0, r) => format!(" -{r}"),
        (a, r) => format!(" +{a} -{r}"),
    }
}

/// `U` shows as `M`, like `status` in the JSON (whose schema has no name for
/// it); the fallback says "unmerged".
fn file_letter(e: &Entry) -> char {
    match e.status {
        'T' | 'U' => 'M',
        c => c,
    }
}

/// The entity name `key` as it is printed: a C# key and one of a TS/JS type's
/// member have their dots escaped. Any other language prints the key.
fn printed(f: &Loaded, key: &str) -> String {
    f.diff
        .language
        .and_then(|l| match l.name() {
            "csharp" => l.display_name("", key),
            _ => shown_member(l, key),
        })
        .unwrap_or_else(|| key.to_string())
}

/// Whether `--entity`'s `name` means the changed entity keyed `key`: the key,
/// in TS/JS in any spelling of a member's name (`C['k']` for `C.k`),
/// and in C# also the printed name, with or without its block namespaces.
fn means(f: &Loaded, key: &str, name: &str) -> bool {
    if names_key(&f.entry.path, key, name) {
        return true;
    }
    if !f.diff.language.is_some_and(|l| l.name() == "csharp") {
        return false;
    }
    let shown = printed(f, key);
    let mut plain = shown.as_str();
    while let Some((block, rest)) = plain.split_once('/') {
        if !block.starts_with("namespace ") {
            break;
        }
        plain = rest;
    }
    shown == name || plain == name
}

fn render_list(files: &[Loaded], hints: bool) -> String {
    if files.is_empty() {
        return "no changes\n".into();
    }
    let mut out = String::new();
    for f in files {
        let e = &f.entry;
        let path = shown(&e.path);
        let _ = write!(out, "{} {path}", file_letter(e));
        if let Some(from) = &e.from {
            let _ = write!(out, " <- {}", shown(from));
        }
        out.push_str(&counts(f.diff.added, f.diff.removed));
        if let Some(fb) = &f.diff.fallback {
            let _ = writeln!(out, " ({}: git diff -- {path})", fb.reason());
            continue;
        }
        out.push('\n');
        for d in &f.diff.entities {
            let _ = write!(
                out,
                "  {} {} {}",
                d.change.sign(),
                kind_label(d.kind),
                printed(f, &d.name)
            );
            if let Some(from) = &d.from {
                let _ = write!(out, " <- {}", printed(f, from));
            }
            out.push_str(&counts(d.added, d.removed));
            let fl = flags(d);
            if !fl.is_empty() {
                let _ = write!(out, " {}", fl.join(","));
            }
            out.push('\n');
        }
        if f.diff.other_added + f.diff.other_removed > 0 && !f.diff.entities.is_empty() {
            let _ = writeln!(
                out,
                "  * between entities{}",
                counts(f.diff.other_added, f.diff.other_removed)
            );
        }
    }
    if hints {
        out.push_str("hint: `yonk diff --entity <path>::<name>` opens one entity\n");
    }
    out
}

fn status_name(e: &Entry) -> &'static str {
    match e.status {
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        _ => "modified",
    }
}

fn delta_json(d: &EntityDelta, f: &Loaded) -> Value {
    let lines = |text: &Option<String>, span: &Option<std::ops::Range<usize>>| match (text, span) {
        (Some(t), Some(s)) => (
            json!(line_of(t, s.start)),
            json!(line_of(t, s.end.saturating_sub(1).max(s.start))),
        ),
        _ => (Value::Null, Value::Null),
    };
    let (old_start, old_end) = lines(&f.old, &d.old);
    let (new_start, new_end) = lines(&f.new, &d.new);
    let mut v = json!({
        "name": d.name,
        "from": d.from,
        "kind": kind_label(d.kind),
        "change": d.change.name(),
        "added": d.added,
        "removed": d.removed,
        "old_start": old_start,
        "old_end": old_end,
        "new_start": new_start,
        "new_end": new_end,
        "signature": d.signature,
        "export": d.export,
        "visibility": d.visibility,
    });
    let shown = printed(f, &d.name);
    if shown != d.name {
        v["display"] = json!(shown);
    }
    v
}

fn file_json(f: &Loaded, only: Option<&EntityDelta>) -> Value {
    let entities: Vec<Value> = match only {
        Some(d) => vec![delta_json(d, f)],
        None => f.diff.entities.iter().map(|d| delta_json(d, f)).collect(),
    };
    json!({
        "path": f.entry.path,
        "from": f.entry.from,
        "status": status_name(&f.entry),
        "language": f.diff.language.map(|l| l.name()),
        "added": f.diff.added,
        "removed": f.diff.removed,
        "other_added": f.diff.other_added,
        "other_removed": f.diff.other_removed,
        "fallback": f.diff.fallback.as_ref().map(|fb| fb.reason()),
        "entities": entities,
    })
}

/// `yonk/diff`, in the `json_out` envelope.
fn doc(args: &DiffArgs, files: Vec<Value>, entity: Value) -> Value {
    let mut v = json!({
        "schema": "yonk/diff",
        "schema_version": crate::json_out::SCHEMA_VERSION,
        "range": args.range,
        "staged": args.staged,
        "files": files,
        "entity": entity,
    });
    v.sort_all_objects();
    v
}

fn list_json(args: &DiffArgs, files: &[Loaded]) -> Value {
    doc(
        args,
        files.iter().map(|f| file_json(f, None)).collect(),
        Value::Null,
    )
}

// ---------------------------------------------------------------------------
// One entity.

fn open_entity(
    cwd: &Path,
    top: &Path,
    prefix: &str,
    entries: &[Entry],
    target: &str,
    args: &DiffArgs,
) -> Result<ExitCode> {
    let Some((path, name)) = target
        .split_once("::")
        .filter(|(p, n)| !p.is_empty() && !n.is_empty())
    else {
        bail!("expected --entity <path>::<name>, got `{target}`");
    };
    let path = path.trim_start_matches("./");
    let in_cwd = format!("{prefix}{path}");
    let hit = |p: &str| {
        entries
            .iter()
            .find(|e| e.path == p || e.from.as_deref() == Some(p))
    };
    let Some(entry) = hit(path).or_else(|| hit(&in_cwd)) else {
        eprintln!("yonk diff: {path} has no changes in this diff");
        return Ok(ExitCode::from(1));
    };
    let mut loaded = load_diffs(cwd, top, std::slice::from_ref(entry))?;
    let Some(f) = loaded.pop() else {
        bail!("{path}: could not read its versions");
    };
    if let Some(fb) = &f.diff.fallback {
        eprintln!(
            "yonk diff: {}: no entities ({}); use git diff -- {}",
            f.entry.path,
            fb.reason(),
            f.entry.path
        );
        return Ok(ExitCode::from(1));
    }
    // `k`, and `'k'` for a member.
    let short = |key: &str| {
        let last = last_part(key);
        last == name
            || key.rsplit('.').next() == Some(name)
            || (last != key && names_key(&f.entry.path, last, name))
    };
    let exact: Vec<&EntityDelta> = f
        .diff
        .entities
        .iter()
        .filter(|d| {
            means(&f, &d.name, name) || d.from.as_deref().is_some_and(|k| means(&f, k, name))
        })
        .collect();
    let found = if exact.is_empty() {
        f.diff.entities.iter().filter(|d| short(&d.name)).collect()
    } else {
        exact
    };
    let d = match found[..] {
        [d] => d,
        [] | [_, _, ..] => {
            let names: Vec<String> = f
                .diff
                .entities
                .iter()
                .map(|d| printed(&f, &d.name))
                .collect();
            let what = if found.is_empty() {
                "no changed entity"
            } else {
                "more than one changed entity named"
            };
            eprintln!(
                "yonk diff: {what} `{name}` in {}; changed: {}",
                f.entry.path,
                if names.is_empty() {
                    "none".to_string()
                } else {
                    names.join(", ")
                }
            );
            return Ok(ExitCode::from(1));
        }
    };
    let old_text = f
        .old
        .as_deref()
        .zip(d.old.clone())
        .and_then(|(t, s)| t.get(s));
    let new_text = f
        .new
        .as_deref()
        .zip(d.new.clone())
        .and_then(|(t, s)| t.get(s));
    let old_line = f
        .old
        .as_deref()
        .zip(d.old.as_ref())
        .map(|(t, s)| line_of(t, s.start));
    let new_line = f
        .new
        .as_deref()
        .zip(d.new.as_ref())
        .map(|(t, s)| line_of(t, s.start));
    let total =
        old_text.map_or(0, |t| t.lines().count()) + new_text.map_or(0, |t| t.lines().count());
    let whole = args.full || total <= WHOLE_LINES || old_text.is_none() || new_text.is_none();
    let hunks = (!whole).then(|| {
        unified(
            old_text.unwrap_or(""),
            new_text.unwrap_or(""),
            old_line.unwrap_or(1),
            new_line.unwrap_or(1),
            CONTEXT,
        )
    });
    let out = if args.json {
        let mut v = json!({
            "path": f.entry.path,
            "name": d.name,
            "old_text": if whole { json!(old_text) } else { Value::Null },
            "new_text": if whole { json!(new_text) } else { Value::Null },
            "hunks": hunks,
        });
        v.sort_all_objects();
        format!("{}\n", doc(args, vec![file_json(&f, Some(d))], v))
    } else {
        render_entity(
            &f,
            d,
            old_text,
            new_text,
            old_line,
            new_line,
            hunks.as_deref(),
        )
    };
    print_out(&out);
    crate::stats_cmd::record_view("diff:entity", out.len(), git_bytes(&f));
    Ok(ExitCode::SUCCESS)
}

/// What `git diff` would have printed for this file (tokens-saved meter).
fn git_bytes(f: &Loaded) -> u64 {
    yonk_core::stats::git_diff_bytes(&f.entry.path, f.old.as_deref(), f.new.as_deref(), &f.diff)
}

fn span_lines(text: Option<&str>, start: Option<usize>) -> String {
    match (text, start) {
        (Some(t), Some(s)) => {
            let n = t.lines().count().max(1);
            format!("{s}-{}", s + n - 1)
        }
        _ => "-".into(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_entity(
    f: &Loaded,
    d: &EntityDelta,
    old_text: Option<&str>,
    new_text: Option<&str>,
    old_line: Option<usize>,
    new_line: Option<usize>,
    hunks: Option<&str>,
) -> String {
    let mut out = format!(
        "# {}::{} {} {}",
        shown(&f.entry.path),
        printed(f, &d.name),
        d.change.name(),
        kind_label(d.kind)
    );
    if let Some(from) = &d.from {
        let _ = write!(out, " <- {}", printed(f, from));
    }
    out.push_str(&counts(d.added, d.removed));
    let fl = flags(d);
    if !fl.is_empty() {
        let _ = write!(out, " {}", fl.join(","));
    }
    out.push('\n');
    let mut section = |label: &str, text: Option<&str>, line: Option<usize>| {
        if let Some(t) = text {
            let _ = writeln!(out, "## {label} {}", span_lines(text, line));
            out.push_str(t);
            if !t.ends_with('\n') {
                out.push('\n');
            }
        }
    };
    match hunks {
        Some(h) => {
            let _ = writeln!(
                out,
                "## old {} new {} (hunks; --full for the whole text)",
                span_lines(old_text, old_line),
                span_lines(new_text, new_line)
            );
            out.push_str(h);
        }
        None if d.change == DeltaKind::Moved => {
            section("text", new_text, new_line);
        }
        None => {
            section("old", old_text, old_line);
            section("new", new_text, new_line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_parse_keeps_worktree_and_renames() {
        let z = "0".repeat(40);
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let raw = format!(
            ":100644 100644 {a} {z} M\0m.ts\0:100644 100644 {a} {b} R090\0old.py\0new.py\0\
             :000000 100644 {z} {b} A\0n.go\0:100644 000000 {a} {z} D\0gone.go\0\
             :160000 160000 {a} {b} M\0sub\0"
        );
        let e = parse_raw(&raw).unwrap();
        assert_eq!(e.len(), 4);
        assert!(e[0].worktree && e[0].new.is_none() && e[0].old.is_some());
        assert_eq!((e[1].status, e[1].from.as_deref()), ('R', Some("old.py")));
        assert_eq!(e[1].path, "new.py");
        assert!(e[2].old.is_none() && !e[2].worktree);
        assert!(
            e[3].new.is_none() && !e[3].worktree,
            "a deletion is not a worktree read"
        );
        assert!(parse_raw(":100644 100644 x y R100\0old\0").is_err());
    }

    #[test]
    fn counts_format() {
        assert_eq!(counts(0, 0), "");
        assert_eq!(counts(2, 0), " +2");
        assert_eq!(counts(0, 3), " -3");
        assert_eq!(counts(1, 1), " +1 -1");
    }
}

/// Bead yonk-5n1x1: every changed file, entity and line is listed, with the
/// right counts, and the text says what the JSON says.
#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};
    use std::process::{Command, Stdio};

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

    /// Each case builds a real repo and runs git some 20 times, so the
    /// default is 24 cases; `PROPTEST_CASES` sets another number.
    fn repo_config() -> Config {
        let cases = match std::env::var_os("PROPTEST_CASES") {
            Some(_) => Config::default().cases,
            None => 24,
        };
        Config { cases, ..config() }
    }

    // -----------------------------------------------------------------------
    // The source model: functions and comments whose every line is unique,
    // except blank lines, `}` and Go's package clause.

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Lang {
        Ts,
        Py,
        Go,
    }

    impl Lang {
        fn ext(self) -> &'static str {
            match self {
                Lang::Ts => "ts",
                Lang::Py => "py",
                Lang::Go => "go",
            }
        }
    }

    /// A function, or (without a name) a comment standing on its own.
    #[derive(Clone, Debug)]
    struct Item {
        id: u32,
        name: Option<String>,
        param: u32,
        body: Vec<u32>,
    }

    impl Item {
        fn lines(&self, lang: Lang) -> Vec<String> {
            let Some(name) = &self.name else {
                let mark = if lang == Lang::Py { "#" } else { "//" };
                return vec![format!("{mark} note {}", self.param)];
            };
            let p = self.param;
            let mut out = vec![match lang {
                Lang::Ts => format!("function {name}(p{p}) {{"),
                Lang::Py => format!("def {name}(p{p}):"),
                Lang::Go => format!("func {name}(p{p} int) {{"),
            }];
            out.extend(self.body.iter().map(|t| match lang {
                Lang::Ts => format!("  use{t}({t});"),
                Lang::Py => format!("    use{t}({t})"),
                Lang::Go => format!("\tuse{t}({t})"),
            }));
            if lang != Lang::Py {
                out.push("}".into());
            }
            out
        }
    }

    fn render(lang: Lang, items: &[Item]) -> String {
        let mut blocks: Vec<String> = Vec::new();
        if lang == Lang::Go {
            blocks.push("package p\n".into());
        }
        blocks.extend(items.iter().map(|i| i.lines(lang).join("\n") + "\n"));
        blocks.join("\n")
    }

    /// The lines of `text` that can stand only once in a version.
    fn unique_lines(text: &str) -> BTreeSet<&str> {
        text.lines()
            .filter(|l| !matches!(*l, "" | "}" | "package p"))
            .collect()
    }

    #[derive(Clone, Debug)]
    enum Edit {
        Line(Index, Index),
        InsertLine(Index, Index),
        DropLine(Index, Index),
        Header(Index),
        Comment(Index),
        AddComment(Index),
        DropComment(Index),
        AddFn(Index, usize),
        DropFn(Index),
        Rename(Index),
        Swap(Index, Index),
    }

    fn inside_edit() -> impl Strategy<Value = Edit> {
        let i = any::<Index>;
        prop_oneof![
            3 => (i(), i()).prop_map(|(a, b)| Edit::Line(a, b)),
            2 => (i(), i()).prop_map(|(a, b)| Edit::InsertLine(a, b)),
            2 => (i(), i()).prop_map(|(a, b)| Edit::DropLine(a, b)),
            1 => i().prop_map(Edit::Header),
        ]
    }

    fn edit() -> impl Strategy<Value = Edit> {
        let i = any::<Index>;
        prop_oneof![
            4 => inside_edit(),
            1 => i().prop_map(Edit::Comment),
            1 => i().prop_map(Edit::AddComment),
            1 => i().prop_map(Edit::DropComment),
            1 => (i(), 3usize..7).prop_map(|(a, n)| Edit::AddFn(a, n)),
            1 => i().prop_map(Edit::DropFn),
            1 => i().prop_map(Edit::Rename),
            2 => (i(), i()).prop_map(|(a, b)| Edit::Swap(a, b)),
        ]
    }

    fn edits() -> impl Strategy<Value = Vec<Edit>> {
        prop_oneof![
            1 => prop::collection::vec(inside_edit(), 1..4),
            2 => prop::collection::vec(edit(), 0..6),
        ]
    }

    /// `None`: a comment; `Some(n)`: a function of `n` body lines.
    fn shapes() -> impl Strategy<Value = Vec<Option<usize>>> {
        prop::collection::vec(
            prop_oneof![1 => Just(None), 3 => (3usize..7).prop_map(Some)],
            1..7,
        )
    }

    fn fresh(next: &mut u32) -> u32 {
        *next += 1;
        *next
    }

    fn new_item(shape: Option<usize>, next: &mut u32) -> Item {
        let id = fresh(next);
        Item {
            id,
            name: shape.map(|_| format!("work{id}")),
            param: fresh(next),
            body: (0..shape.unwrap_or(0)).map(|_| fresh(next)).collect(),
        }
    }

    fn apply(items: &mut Vec<Item>, edits: &[Edit], next: &mut u32) {
        for e in edits {
            let place = |f: bool, i: &Index, items: &[Item]| {
                let all: Vec<usize> = (0..items.len())
                    .filter(|&k| items[k].name.is_some() == f)
                    .collect();
                (!all.is_empty()).then(|| *i.get(&all))
            };
            match e {
                Edit::Line(f, l) => {
                    if let Some(k) = place(true, f, items) {
                        let n = items[k].body.len();
                        items[k].body[l.index(n)] = fresh(next);
                    }
                }
                Edit::InsertLine(f, l) => {
                    if let Some(k) = place(true, f, items) {
                        let n = items[k].body.len();
                        items[k].body.insert(l.index(n + 1), fresh(next));
                    }
                }
                Edit::DropLine(f, l) => {
                    if let Some(k) = place(true, f, items) {
                        let n = items[k].body.len();
                        // An empty Python body is a syntax error.
                        if n > 1 {
                            items[k].body.remove(l.index(n));
                        }
                    }
                }
                Edit::Header(f) => {
                    if let Some(k) = place(true, f, items) {
                        items[k].param = fresh(next);
                    }
                }
                Edit::Comment(c) => {
                    if let Some(k) = place(false, c, items) {
                        items[k].param = fresh(next);
                    }
                }
                Edit::AddComment(at) => {
                    items.insert(at.index(items.len() + 1), new_item(None, next));
                }
                Edit::DropComment(c) => {
                    if let Some(k) = place(false, c, items) {
                        items.remove(k);
                    }
                }
                Edit::AddFn(at, n) => {
                    items.insert(at.index(items.len() + 1), new_item(Some(*n), next));
                }
                Edit::DropFn(f) => {
                    if let Some(k) = place(true, f, items) {
                        items.remove(k);
                    }
                }
                Edit::Rename(f) => {
                    if let Some(k) = place(true, f, items) {
                        items[k].name = Some(format!("work{}", fresh(next)));
                    }
                }
                Edit::Swap(a, b) => {
                    if let (Some(a), Some(b)) = (place(true, a, items), place(true, b, items)) {
                        items.swap(a, b);
                    }
                }
            }
        }
    }

    /// Two versions of one source file (`None`: absent on that side).
    #[derive(Clone, Debug)]
    struct Source {
        lang: Lang,
        old: Option<Vec<Item>>,
        new: Option<Vec<Item>>,
    }

    impl Source {
        fn texts(&self) -> [Option<String>; 2] {
            [&self.old, &self.new].map(|v| v.as_ref().map(|i| render(self.lang, i)))
        }

        fn status(&self) -> char {
            match (&self.old, &self.new) {
                (None, _) => 'A',
                (_, None) => 'D',
                _ => 'M',
            }
        }
    }

    fn lang() -> impl Strategy<Value = Lang> {
        select(vec![Lang::Ts, Lang::Py, Lang::Go])
    }

    fn source() -> impl Strategy<Value = Source> {
        let sides = prop_oneof![1 => Just('A'), 1 => Just('D'), 8 => Just('M')];
        (lang(), shapes(), edits(), sides).prop_map(|(lang, shapes, edits, side)| {
            let mut next = 0;
            let old: Vec<Item> = shapes.iter().map(|s| new_item(*s, &mut next)).collect();
            let mut new = old.clone();
            apply(&mut new, &edits, &mut next);
            Source {
                lang,
                old: (side != 'A').then_some(old),
                new: (side != 'D').then_some(new),
            }
        })
    }

    fn entry(status: char, path: &str, from: Option<&str>) -> Entry {
        Entry {
            status,
            path: path.into(),
            from: from.map(str::to_owned),
            old: None,
            new: None,
            worktree: false,
        }
    }

    fn load_source(s: &Source) -> Loaded {
        let [old, new] = s.texts();
        let path = format!("a.{}", s.lang.ext());
        load_one(&entry(s.status(), &path, None), Ok(old), Ok(new))
    }

    /// Compare the diff with the model, not with the code's own line counts.
    fn check_source(s: &Source, f: &Loaded) -> Result<(), TestCaseError> {
        prop_assert_eq!(&f.diff.fallback, &None);
        let [old_text, new_text] = s.texts().map(Option::unwrap_or_default);
        let funcs = |v: &Option<Vec<Item>>| -> Vec<Item> {
            let all = v.iter().flatten();
            all.filter(|i| i.name.is_some()).cloned().collect()
        };
        let (old, new) = (funcs(&s.old), funcs(&s.new));
        let by_name = |v: &[Item]| -> BTreeMap<String, Vec<String>> {
            v.iter()
                .map(|i| (i.name.clone().unwrap(), i.lines(s.lang)))
                .collect()
        };
        let (old_fns, new_fns) = (by_name(&old), by_name(&new));
        let only = |a: &[String], b: &[String]| a.iter().filter(|l| !b.contains(l)).count();

        // No unchanged entity is listed, and each listed one has the right
        // change and counts.
        let (mut old_listed, mut new_listed) = (Vec::new(), Vec::new());
        let mut moved = BTreeSet::new();
        for d in &f.diff.entities {
            prop_assert_eq!(kind_label(d.kind), "fn");
            let (o, n) = (old_fns.get(&d.name), new_fns.get(&d.name));
            match (d.change, o, n) {
                (DeltaKind::Added, None, Some(n)) => {
                    prop_assert_eq!((d.added, d.removed), (n.len(), 0), "{:?}", d);
                    new_listed.push(d.name.clone());
                }
                (DeltaKind::Deleted, Some(o), None) => {
                    prop_assert_eq!((d.added, d.removed), (0, o.len()), "{:?}", d);
                    old_listed.push(d.name.clone());
                }
                (DeltaKind::Modified, Some(o), Some(n)) => {
                    prop_assert!(o != n, "unchanged but listed: {:?}", d);
                    prop_assert_eq!((d.added, d.removed), (only(n, o), only(o, n)), "{:?}", d);
                    prop_assert_eq!(d.signature, o[0] != n[0], "{:?}", d);
                    old_listed.push(d.name.clone());
                    new_listed.push(d.name.clone());
                }
                (DeltaKind::Renamed, None, Some(_)) => {
                    let from = d.from.clone().unwrap_or_default();
                    prop_assert!(old_fns.contains_key(&from), "{:?}", d);
                    prop_assert!(!new_fns.contains_key(&from), "{:?}", d);
                    old_listed.push(from);
                    new_listed.push(d.name.clone());
                }
                (DeltaKind::Moved, Some(o), Some(n)) => {
                    prop_assert_eq!(o, n);
                    prop_assert_eq!((d.added, d.removed), (0, 0));
                    moved.insert(d.name.clone());
                }
                _ => prop_assert!(false, "wrong change: {:?}", d),
            }
        }

        // Every changed function is listed, once.
        let changed = |a: &BTreeMap<String, Vec<String>>, b: &BTreeMap<String, Vec<String>>| {
            a.iter()
                .filter(|(k, v)| b.get(*k) != Some(*v))
                .map(|(k, _)| k.clone())
                .collect::<Vec<_>>()
        };
        old_listed.sort();
        new_listed.sort();
        prop_assert_eq!(&old_listed, &changed(&old_fns, &new_fns));
        prop_assert_eq!(&new_listed, &changed(&new_fns, &old_fns));
        // A new order is listed too: without the listed functions, both
        // versions hold the same ones in the same order. And nothing is
        // `Moved` when the order is the same.
        let order = |v: &[Item], skip: &dyn Fn(&Item) -> bool| -> Vec<u32> {
            v.iter().filter(|i| !skip(i)).map(|i| i.id).collect()
        };
        let gone = |i: &Item| {
            let n = i.name.as_ref().unwrap();
            moved.contains(n) || old_listed.contains(n) || new_listed.contains(n)
        };
        prop_assert_eq!(order(&old, &gone), order(&new, &gone));
        let has = |v: &[Item], i: &Item| v.iter().any(|x| x.id == i.id);
        let same_order = order(&old, &|i| !has(&new, i)) == order(&new, &|i| !has(&old, i));
        prop_assert!(moved.is_empty() || !same_order, "moved: {:?}", moved);

        // Every changed line is in a listed entity or in the file's rest.
        let (ol, nl) = (unique_lines(&old_text), unique_lines(&new_text));
        let gained: Vec<&str> = nl.difference(&ol).copied().collect();
        let lost: Vec<&str> = ol.difference(&nl).copied().collect();
        let outside = |lines: &[&str], text: &str, new_side: bool| {
            let spans: Vec<&str> = f
                .diff
                .entities
                .iter()
                .filter_map(|d| {
                    if new_side {
                        d.new.clone()
                    } else {
                        d.old.clone()
                    }
                })
                .map(|r| &text[r])
                .collect();
            lines
                .iter()
                .filter(|l| !spans.iter().any(|s| s.lines().any(|x| x == **l)))
                .count()
        };
        prop_assert!(outside(&gained, &new_text, true) <= f.diff.other_added);
        prop_assert!(outside(&lost, &old_text, false) <= f.diff.other_removed);

        // The file's own counts.
        let (added, removed) = (f.diff.added, f.diff.removed);
        prop_assert!(added >= gained.len() && removed >= lost.len());
        prop_assert_eq!(
            added as i64 - removed as i64,
            new_text.lines().count() as i64 - old_text.lines().count() as i64
        );
        if edits_inside_only(s) {
            prop_assert_eq!((added, removed), (gained.len(), lost.len()));
            prop_assert_eq!((f.diff.other_added, f.diff.other_removed), (0, 0));
        }
        Ok(())
    }

    /// Same functions and comments in the same order; only lines inside
    /// functions differ.
    fn edits_inside_only(s: &Source) -> bool {
        let key = |v: &Vec<Item>| -> Vec<(u32, Option<String>, u32)> {
            v.iter()
                .map(|i| {
                    let comment = if i.name.is_none() { i.param } else { 0 };
                    (i.id, i.name.clone(), comment)
                })
                .collect()
        };
        matches!((&s.old, &s.new), (Some(o), Some(n)) if key(o) == key(n))
    }

    // -----------------------------------------------------------------------
    // The file model.

    const PLAIN: [&str; 5] = ["a", "with space", "世界", "-dash", " +3 -1"];
    /// Names a Windows file system refuses.
    const ODD: [&str; 8] = [
        "new <- old",
        "x::y",
        "tab\t",
        "new\nline",
        "forged\nM other.ts +1",
        "q\"uote",
        "back\\slash",
        "\u{1}ctl\u{7f}",
    ];

    fn stem(any_os: bool) -> impl Strategy<Value = &'static str> {
        let mut all = PLAIN.to_vec();
        if any_os || cfg!(unix) {
            all.extend(ODD);
        }
        select(all)
    }

    #[derive(Clone, Debug)]
    enum Body {
        Source(Source),
        /// The same texts, in a language without entities.
        Unsupported(Source),
        /// Not UTF-8 on the old (`false`) or new side, or a NUL.
        Binary(Source, bool, bool),
        Unmerged(Lang),
    }

    #[derive(Clone, Debug)]
    struct FileCase {
        path: String,
        from: Option<String>,
        status: char,
        body: Body,
    }

    fn file_case() -> impl Strategy<Value = FileCase> {
        let body = prop_oneof![
            5 => source().prop_map(Body::Source),
            1 => source().prop_map(Body::Unsupported),
            1 => (source(), any::<bool>(), any::<bool>()).prop_map(|(s, a, b)| Body::Binary(s, a, b)),
            1 => lang().prop_map(Body::Unmerged),
        ];
        let status = select(vec!['M', 'M', 'T', 'R', 'C']);
        (stem(true), stem(true), body, status).prop_map(|(to, from, body, status)| {
            let (ext, status) = match &body {
                Body::Unmerged(l) => (l.ext(), 'U'),
                Body::Source(s) | Body::Unsupported(s) | Body::Binary(s, ..) => {
                    let ext = match body {
                        Body::Unsupported(_) => "txt",
                        _ => s.lang.ext(),
                    };
                    (
                        ext,
                        if s.status() == 'M' {
                            status
                        } else {
                            s.status()
                        },
                    )
                }
            };
            FileCase {
                path: format!("{to}.{ext}"),
                from: matches!(status, 'R' | 'C').then(|| format!("{from}-old.{ext}")),
                status,
                body,
            }
        })
    }

    fn load_case(c: &FileCase) -> Loaded {
        let e = entry(c.status, &c.path, c.from.as_deref());
        match &c.body {
            Body::Source(s) | Body::Unsupported(s) => {
                let [old, new] = s.texts();
                load_one(&e, Ok(old), Ok(new))
            }
            Body::Binary(s, new_side, nul) => {
                let mut sides = s.texts().map(Ok);
                sides[usize::from(*new_side)] = if *nul {
                    Ok(Some("a\0b\n".into()))
                } else {
                    Err(())
                };
                let [old, new] = sides;
                load_one(&e, old, new)
            }
            Body::Unmerged(_) => load_one(&e, Ok(None), Ok(None)),
        }
    }

    fn args(range: Option<&str>, staged: bool) -> DiffArgs {
        DiffArgs {
            range: range.map(str::to_owned),
            staged,
            entity: None,
            full: false,
            json: false,
            paths: Vec::new(),
        }
    }

    /// The text `yonk diff` must print for the JSON it prints.
    fn text_of(doc: &Value) -> String {
        let str_of = |v: &Value| v.as_str().map(str::to_owned);
        let nums = |v: &Value, a: &str, r: &str| {
            let mut s = String::new();
            for (sign, key) in [('+', a), ('-', r)] {
                match v[key].as_u64().expect(key) {
                    0 => {}
                    n => s += &format!(" {sign}{n}"),
                }
            }
            s
        };
        let files = doc["files"].as_array().unwrap();
        if files.is_empty() {
            return "no changes\n".into();
        }
        let mut out = String::new();
        for f in files {
            let letter = match f["status"].as_str().unwrap() {
                "added" => 'A',
                "deleted" => 'D',
                "modified" => 'M',
                "renamed" => 'R',
                "copied" => 'C',
                s => panic!("status {s} is not in schemas/diff.schema.json"),
            };
            let path = str_of(&f["path"]).unwrap();
            let path = shown(&path);
            out += &format!("{letter} {path}");
            if let Some(from) = str_of(&f["from"]) {
                out += &format!(" <- {}", shown(&from));
            }
            out += &nums(f, "added", "removed");
            let entities = f["entities"].as_array().unwrap();
            if let Some(why) = str_of(&f["fallback"]) {
                assert!(entities.is_empty());
                out += &format!(" ({why}: git diff -- {path})\n");
                continue;
            }
            out.push('\n');
            for e in entities {
                let sign = match e["change"].as_str().unwrap() {
                    "added" => '+',
                    "deleted" => '-',
                    "modified" => '~',
                    "renamed" => '>',
                    "moved" => '^',
                    c => panic!("change {c}"),
                };
                let (kind, name) = (e["kind"].as_str().unwrap(), e["name"].as_str().unwrap());
                out += &format!("  {sign} {kind} {name}");
                if let Some(from) = str_of(&e["from"]) {
                    out += &format!(" <- {from}");
                }
                out += &nums(e, "added", "removed");
                let flags: Vec<&str> = ["signature", "export", "visibility"]
                    .into_iter()
                    .filter(|k| e[*k] == true)
                    .collect();
                if !flags.is_empty() {
                    out += &format!(" {}", flags.join(","));
                }
                out.push('\n');
            }
            let other = nums(f, "other_added", "other_removed");
            if !entities.is_empty() && !other.is_empty() {
                out += &format!("  * between entities{other}\n");
            }
        }
        out
    }

    /// Git's C-style quoting, undone.
    fn unquote(s: &str) -> String {
        let Some(s) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
            return s.into();
        };
        let mut out = Vec::new();
        let mut b = s.bytes();
        while let Some(c) = b.next() {
            if c != b'\\' {
                out.push(c);
                continue;
            }
            out.push(match b.next().unwrap() {
                b'a' => 7,
                b'b' => 8,
                b't' => b'\t',
                b'n' => b'\n',
                b'v' => 11,
                b'f' => 12,
                b'r' => b'\r',
                d @ b'0'..=b'7' => {
                    let mut next = || u32::from(b.next().unwrap() - b'0');
                    let (hi, lo) = (next(), next());
                    u8::try_from(u32::from(d - b'0') * 64 + hi * 8 + lo).unwrap()
                }
                c => c,
            });
        }
        String::from_utf8(out).unwrap()
    }

    // -----------------------------------------------------------------------
    // `git diff --raw` records.

    #[derive(Clone, Debug)]
    struct Record {
        kind: usize,
        from: &'static str,
        path: &'static str,
        ids: (u8, u8),
    }

    /// Old mode, new mode, whether each id is known, status.
    const KINDS: [(&str, &str, bool, bool, &str); 16] = [
        ("100644", "100755", true, true, "M"),
        ("100644", "100644", true, false, "M"),
        ("000000", "100644", false, true, "A"),
        ("000000", "100644", false, false, "A"),
        ("100644", "000000", true, false, "D"),
        ("100644", "100644", true, true, "R090"),
        ("100644", "100644", true, false, "R100"),
        ("100644", "100644", true, true, "C075"),
        ("100644", "120000", true, true, "T"),
        ("000000", "000000", false, false, "U"),
        ("000000", "100644", false, false, "U"),
        ("160000", "160000", true, true, "M"),
        ("000000", "160000", false, true, "A"),
        ("100644", "160000", true, true, "T"),
        ("100644", "160000", true, false, "T"),
        ("160000", "100644", true, false, "T"),
    ];

    fn records() -> impl Strategy<Value = Vec<Record>> {
        let digit = || prop_oneof![1u8..10, 1u8..10];
        let one = (0..KINDS.len(), stem(true), stem(true), (digit(), digit())).prop_map(
            |(kind, from, path, ids)| Record {
                kind,
                from,
                path,
                ids,
            },
        );
        prop::collection::vec(one, 0..6)
    }

    impl Record {
        fn ids(&self) -> [Option<String>; 2] {
            let (_, _, old, new, _) = KINDS[self.kind];
            [(old, self.ids.0), (new, self.ids.1)]
                .map(|(known, d)| known.then(|| d.to_string().repeat(40)))
        }

        fn raw(&self) -> String {
            let (om, nm, _, _, status) = KINDS[self.kind];
            let [o, n] = self.ids().map(|i| i.unwrap_or_else(|| "0".repeat(40)));
            let from = match status.as_bytes()[0] {
                b'R' | b'C' => format!("{}\0", self.from),
                _ => String::new(),
            };
            format!(":{om} {nm} {o} {n} {status}\0{from}{}\0", self.path)
        }
    }

    type Fields = (
        char,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
    );

    fn fields(e: Entry) -> Fields {
        (e.status, e.path, e.from, e.old, e.new, e.worktree)
    }

    fn expected_entries(records: &[Record]) -> Vec<Fields> {
        let one = |r: &Record| -> Option<Fields> {
            let (om, nm, _, _, status) = KINDS[r.kind];
            let letter = status.chars().next()?;
            let path = r.path.to_string();
            if letter == 'U' {
                return Some((letter, path, None, None, None, false));
            }
            let (old_file, new_file) = (om.starts_with('1'), nm.starts_with('1'));
            let (old_file, new_file) = (old_file && om != "160000", new_file && nm != "160000");
            let [old, new] = r.ids();
            let from = matches!(letter, 'R' | 'C').then(|| r.from.to_string());
            (old_file || new_file).then(|| {
                let worktree = new_file && new.is_none();
                let (old, new) = (old.filter(|_| old_file), new.filter(|_| new_file));
                (letter, path, from, old, new, worktree)
            })
        };
        let all: Vec<Fields> = records.iter().filter_map(one).collect();
        let readable: BTreeSet<&String> = all.iter().filter(|e| e.0 != 'U').map(|e| &e.1).collect();
        all.iter()
            .filter(|e| e.0 != 'U' || !readable.contains(&e.1))
            .cloned()
            .collect()
    }

    /// Returns how many cuts were rejected.
    fn check_raw(records: &[Record]) -> Result<usize, TestCaseError> {
        let mut raw = String::new();
        let mut ends = vec![0];
        for r in records {
            raw += &r.raw();
            ends.push(raw.len());
        }
        let mut rejected = 0;
        for cut in (0..=raw.len()).filter(|&i| raw.is_char_boundary(i)) {
            let got = parse_raw(&raw[..cut]);
            // A cut between two records leaves shorter, valid output.
            if let Some(n) = ends.iter().position(|&e| e == cut) {
                let got: Vec<Fields> = got.unwrap().into_iter().map(fields).collect();
                prop_assert_eq!(got, expected_entries(&records[..n]));
            } else {
                prop_assert!(got.is_err(), "cut at {}: {:?}", cut, &raw[..cut]);
                rejected += 1;
            }
        }
        Ok(rejected)
    }

    // -----------------------------------------------------------------------
    // Garbage.

    const SNIPPETS: [&str; 32] = [
        "function f(",
        "class A {",
        "}",
        "{",
        ")",
        "(",
        "def g(x):",
        "\n",
        "\n    ",
        "\r\n",
        "\r",
        "`",
        "\"",
        "'",
        "${",
        "/*",
        "*/",
        "//",
        "#",
        "\0",
        "é",
        "package p\n",
        "func (r *T) M() {",
        "=>",
        "export default ",
        "import x from 'y'",
        "@dec\n",
        "const a = 1;",
        "...",
        "\u{feff}",
        "type T struct {",
        ";",
    ];

    fn chars() -> impl Strategy<Value = String> {
        prop::collection::vec(any::<char>(), 0..40).prop_map(|v| v.into_iter().collect())
    }

    fn garbage() -> impl Strategy<Value = String> {
        fn cut(s: &str, at: &Index) -> usize {
            let ends: Vec<usize> = (0..=s.len()).filter(|&i| s.is_char_boundary(i)).collect();
            *at.get(&ends)
        }
        let text = || source().prop_map(|s| s.texts().into_iter().flatten().last().unwrap());
        prop_oneof![
            3 => (text(), any::<Index>()).prop_map(|(t, i)| t[..cut(&t, &i)].to_string()),
            2 => (text(), any::<Index>(), chars(), any::<Index>()).prop_map(|(t, i, mid, j)| {
                format!("{}{mid}{}", &t[..cut(&t, &i)], &t[cut(&t, &j)..])
            }),
            3 => prop::collection::vec(select(SNIPPETS.to_vec()), 0..25).prop_map(|v| v.concat()),
            1 => chars(),
        ]
    }

    /// `--entity` for `d`, whole and as hunks.
    fn open(f: &Loaded, d: &EntityDelta) -> [String; 2] {
        let side = |t: &Option<String>, r: &Option<std::ops::Range<usize>>| {
            let (t, r) = (t.as_deref()?, r.clone()?);
            Some((t[r.clone()].to_string(), line_of(t, r.start)))
        };
        let (old, new) = (side(&f.old, &d.old), side(&f.new, &d.new));
        let text = |s: &Option<(String, usize)>| s.as_ref().map(|s| s.0.clone());
        let (ot, nt) = (text(&old), text(&new));
        let (ol, nl) = (old.map(|s| s.1), new.map(|s| s.1));
        let hunks = unified(
            ot.as_deref().unwrap_or(""),
            nt.as_deref().unwrap_or(""),
            ol.unwrap_or(1),
            nl.unwrap_or(1),
            CONTEXT,
        );
        [None, Some(hunks.as_str())]
            .map(|h| render_entity(f, d, ot.as_deref(), nt.as_deref(), ol, nl, h))
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn raw_round_trips_and_rejects_cuts(records in records(), junk in chars(), at in any::<Index>()) {
            check_raw(&records)?;
            let _ = parse_raw(&junk);
            let raw: String = records.iter().map(Record::raw).collect();
            let at = (0..=at.index(raw.len() + 1)).rev().find(|&i| raw.is_char_boundary(i)).unwrap();
            let _ = parse_raw(&format!("{}{junk}{}", &raw[..at], &raw[at..]));
        }

        #[test]
        fn lists_every_changed_line_and_entity(s in source()) {
            check_source(&s, &load_source(&s))?;
        }

        #[test]
        fn text_and_json_agree(cases in prop::collection::vec(file_case(), 0..5)) {
            let files: Vec<Loaded> = cases.iter().map(load_case).collect();
            let doc = list_json(&args(None, false), &files);
            prop_assert_eq!(render_list(&files, false), text_of(&doc));
            // The JSON itself says what the model holds.
            let listed = doc["files"].as_array().unwrap();
            prop_assert_eq!(listed.len(), cases.len());
            for ((c, j), f) in cases.iter().zip(listed).zip(&files) {
                prop_assert_eq!(j["path"].as_str(), Some(c.path.as_str()));
                prop_assert_eq!(j["from"].as_str(), c.from.as_deref());
                let status = match c.status {
                    'A' => "added",
                    'D' => "deleted",
                    'R' => "renamed",
                    'C' => "copied",
                    _ => "modified",
                };
                prop_assert_eq!(&j["status"], status);
                let why = match &c.body {
                    Body::Source(s) => {
                        check_source(s, f)?;
                        None
                    }
                    Body::Unsupported(_) => Some("unsupported language"),
                    Body::Binary(..) => Some("binary"),
                    Body::Unmerged(_) => Some("unmerged"),
                };
                prop_assert_eq!(j["fallback"].as_str(), why);
                for path in c.from.iter().chain([&c.path]) {
                    let s = shown(path);
                    prop_assert!(!s.contains(char::is_control), "{:?}", s);
                    prop_assert_eq!(&unquote(&s), path);
                }
            }
        }

        #[test]
        fn garbage_never_panics(
            old in prop::option::weighted(0.9, garbage()),
            new in prop::option::weighted(0.9, garbage()),
            ext in select(vec!["ts", "tsx", "js", "py", "go", "rs", "java", "txt"]),
        ) {
            let files = [load_one(&entry('M', &format!("a.{ext}"), None), Ok(old), Ok(new))];
            let doc = list_json(&args(None, false), &files);
            prop_assert_eq!(render_list(&files, false), text_of(&doc));
            git_bytes(&files[0]);
            for d in &files[0].diff.entities {
                for text in open(&files[0], d) {
                    let head = format!("# a.{ext}::{} ", d.name);
                    prop_assert!(text.starts_with(&head));
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Real repos.

    struct Repo(TempDir);

    impl Repo {
        fn new() -> Repo {
            let r = Repo(TempDir::new("diff-property"));
            r.git(&["init", "-q"], "");
            for (key, value) in [
                ("user.name", "T"),
                ("user.email", "t@example.com"),
                ("commit.gpgsign", "false"),
                ("core.autocrlf", "false"),
            ] {
                r.git(&["config", key, value], "");
            }
            r
        }

        fn git(&self, args: &[&str], stdin: &str) -> String {
            let mut child = Command::new("git")
                .arg("-C")
                .arg(self.0.path())
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            {
                use std::io::Write;
                let mut pipe = child.stdin.take().unwrap();
                pipe.write_all(stdin.as_bytes()).unwrap();
            }
            let out = child.wait_with_output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "git {args:?}: {err}");
            String::from_utf8(out.stdout).unwrap()
        }

        fn commit(&self) {
            self.git(&["add", "-A"], "");
            self.git(
                &["commit", "-q", "--allow-empty", "--no-verify", "-m", "c"],
                "",
            );
        }

        fn blob(&self, text: &str) -> String {
            let id = self.git(&["hash-object", "-w", "--stdin"], text);
            id.trim().to_owned()
        }

        /// What `yonk diff` lists, and its two outputs checked.
        fn diff(&self, range: Option<&str>, staged: bool) -> Vec<Loaded> {
            let dir = self.0.path();
            let args = args(range, staged);
            let entries = changed_files(dir, &args).unwrap();
            let files = load_diffs(dir, dir, &entries).unwrap();
            assert_eq!(files.len(), entries.len());
            let doc = list_json(&args, &files);
            assert_eq!(render_list(&files, false), text_of(&doc));
            let paths = doc["files"].as_array().unwrap().iter();
            assert!(paths
                .map(|f| f["path"].as_str().unwrap())
                .eq(entries.iter().map(|e| e.path.as_str())));
            files
        }

        /// `git diff --name-status` for the same sides: letter, from, path.
        fn name_status(&self, range: Option<&str>, staged: bool) -> Vec<Listed> {
            let mut cmd = vec!["diff", "--name-status", "-z", "--find-renames"];
            if staged {
                cmd.push("--cached");
            }
            cmd.extend(range);
            let out = self.git(&cmd, "");
            let mut fields = out.split_terminator('\0').map(str::to_owned);
            let mut all = Vec::new();
            while let Some(status) = fields.next() {
                let letter = match status.chars().next().unwrap() {
                    'T' => 'M',
                    c => c,
                };
                let from = matches!(letter, 'R' | 'C').then(|| fields.next().unwrap());
                all.push((letter, from, fields.next().unwrap()));
            }
            all
        }
    }

    type Listed = (char, Option<String>, String);

    fn listed(files: &[Loaded]) -> Vec<Listed> {
        let one = |f: &Loaded| {
            (
                file_letter(&f.entry),
                f.entry.from.clone(),
                f.entry.path.clone(),
            )
        };
        files.iter().map(one).collect()
    }

    /// One file in one of the four states of a repo: the commit before
    /// HEAD, HEAD, the index, the worktree.
    #[derive(Clone, Debug)]
    struct State {
        path: String,
        items: Vec<Item>,
        /// A byte that makes the file binary.
        tail: Option<u8>,
        /// A symlink (unix only).
        link: bool,
    }

    #[derive(Clone, Debug)]
    enum Step {
        Keep,
        Edit(Vec<Edit>),
        Delete,
        Rename(&'static str),
        Binary(bool),
        Link,
    }

    #[derive(Clone, Debug)]
    struct RepoFile {
        lang: Lang,
        states: [Option<State>; 4],
    }

    impl RepoFile {
        fn bytes(&self, state: usize) -> Option<(&str, (bool, Vec<u8>))> {
            let s = self.states[state].as_ref()?;
            let mut bytes = render(self.lang, &s.items).into_bytes();
            if s.link {
                bytes = format!("target-{}", s.items.len()).into_bytes();
            } else {
                bytes.extend(s.tail);
            }
            Some((&s.path, (s.link, bytes)))
        }
    }

    fn repo_file() -> impl Strategy<Value = RepoFile> {
        let step = || {
            prop_oneof![
                2 => Just(Step::Keep),
                5 => edits().prop_map(Step::Edit),
                1 => Just(Step::Delete),
                2 => stem(false).prop_map(Step::Rename),
                1 => any::<bool>().prop_map(Step::Binary),
                1 => Just(Step::Link),
            ]
        };
        let ext = prop_oneof![4 => Just(None), 1 => Just(Some("txt")), 1 => Just(Some("bin"))];
        let start = prop::bool::weighted(0.8);
        (
            lang(),
            ext,
            stem(false),
            shapes(),
            start,
            [step(), step(), step()],
        )
            .prop_map(|(lang, ext, name, shapes, start, steps)| {
                let mut next = 0;
                let mut names = 0;
                let ext = ext.unwrap_or(lang.ext());
                let mut path = |stem: &str| {
                    names += 1;
                    format!("{stem}{names}.{ext}")
                };
                let first = State {
                    path: path(name),
                    items: shapes.iter().map(|s| new_item(*s, &mut next)).collect(),
                    tail: (ext == "bin").then_some(0xff),
                    link: false,
                };
                let mut states = [start.then(|| first.clone()), None, None, None];
                for (i, step) in steps.iter().enumerate() {
                    let mut now = states[i].clone();
                    // A new name in the worktree is untracked: not in the diff.
                    let worktree = i == 2;
                    if let Some(s) = &mut now {
                        match step {
                            Step::Keep => {}
                            Step::Edit(e) => apply(&mut s.items, e, &mut next),
                            Step::Delete => now = None,
                            Step::Rename(_) if worktree => {}
                            Step::Rename(to) => s.path = path(to),
                            Step::Binary(nul) => s.tail = Some(if *nul { 0 } else { 0xff }),
                            Step::Link => s.link = cfg!(unix) && !s.link,
                        }
                    } else if !worktree && !matches!(step, Step::Keep) {
                        now = Some(State {
                            path: path(name),
                            ..first.clone()
                        });
                    }
                    states[i + 1] = now;
                }
                RepoFile { lang, states }
            })
    }

    fn repo_files() -> impl Strategy<Value = Vec<RepoFile>> {
        prop::collection::vec(repo_file(), 1..7).prop_map(|mut files| {
            // One directory per file, so that no two paths clash.
            for (i, f) in files.iter_mut().enumerate() {
                for s in f.states.iter_mut().flatten() {
                    s.path = format!("d{i}/{}", s.path);
                }
            }
            files
        })
    }

    fn write_state(repo: &Repo, files: &[RepoFile], state: usize) {
        for f in files {
            if let Some((old, _)) = state.checked_sub(1).and_then(|s| f.bytes(s)) {
                std::fs::remove_file(repo.0.join(old)).unwrap();
            }
            let Some((path, (link, bytes))) = f.bytes(state) else {
                continue;
            };
            let path = repo.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            #[cfg(unix)]
            if link {
                std::os::unix::fs::symlink(String::from_utf8(bytes).unwrap(), &path).unwrap();
                continue;
            }
            assert!(!link, "symlinks are generated on unix only");
            std::fs::write(path, bytes).unwrap();
        }
    }

    /// Every path git lists for the four sides is listed, with git's status
    /// and the model's text. Returns the letters seen.
    fn check_repo(files: &[RepoFile]) -> Result<String, TestCaseError> {
        let repo = Repo::new();
        write_state(&repo, files, 0);
        repo.commit();
        write_state(&repo, files, 1);
        repo.commit();
        write_state(&repo, files, 2);
        repo.git(&["add", "-A"], "");
        write_state(&repo, files, 3);
        let mut letters = String::new();
        for (range, staged, old, new) in [
            (None, false, 2, 3),
            (None, true, 1, 2),
            (Some("HEAD"), false, 1, 3),
            (Some("HEAD~1..HEAD"), false, 0, 1),
        ] {
            let got = repo.diff(range, staged);
            prop_assert_eq!(listed(&got), repo.name_status(range, staged), "{:?}", range);
            let at = |s: usize| -> BTreeMap<&str, (bool, Vec<u8>)> {
                files.iter().filter_map(|f| f.bytes(s)).collect()
            };
            let (old, new) = (at(old), at(new));
            let changed: BTreeSet<&str> = old
                .keys()
                .chain(new.keys())
                .filter(|p| old.get(*p) != new.get(*p))
                .copied()
                .collect();
            let mut seen = BTreeSet::new();
            for f in &got {
                let e = &f.entry;
                letters.push(e.status);
                seen.insert(e.path.as_str());
                seen.extend(e.from.as_deref());
                let from = e.from.as_ref().unwrap_or(&e.path);
                let text = |side: &BTreeMap<&str, (bool, Vec<u8>)>, p: &str| {
                    side.get(p)
                        .and_then(|b| String::from_utf8(b.1.clone()).ok())
                };
                prop_assert_eq!(&f.old, &text(&old, from));
                prop_assert_eq!(&f.new, &text(&new, &e.path));
                let binary = [old.get(from.as_str()), new.get(e.path.as_str())]
                    .into_iter()
                    .flatten()
                    .any(|b| b.1.contains(&0) || b.1.contains(&0xff));
                prop_assert_eq!(f.diff.fallback == Some(Fallback::Binary), binary);
            }
            prop_assert_eq!(seen, changed);
        }
        Ok(letters)
    }

    /// Also counts what the repos hold, so that the check can't pass on
    /// empty diffs.
    #[test]
    fn every_git_path_is_listed() {
        let letters = RefCell::new(String::new());
        let config = repo_config();
        let cases = config.cases as usize;
        TestRunner::new(config)
            .run(&repo_files(), |files| {
                *letters.borrow_mut() += &check_repo(&files)?;
                Ok(())
            })
            .unwrap();
        let letters = letters.into_inner();
        // About a tenth of what a run gives; too few cases prove nothing.
        for letter in "MADRT"
            .chars()
            .filter(|c| cases >= 24 && (*c != 'T' || cfg!(unix)))
        {
            let n = letters.matches(letter).count();
            println!("{letter}: {n}");
            assert!(n * 10 >= cases, "{letter}: {n} in {cases} repos");
        }
    }

    // -----------------------------------------------------------------------
    // Regressions.

    /// `parse_raw` dropped or misnamed a record cut at its end.
    #[test]
    fn raw_output_cut_inside_a_record_is_an_error() {
        let meta = format!(":100644 100644 {} {} M", "a".repeat(40), "b".repeat(40));
        assert_eq!(parse_raw("").unwrap().len(), 0);
        assert_eq!(parse_raw(&format!("{meta}\0a.ts\0")).unwrap().len(), 1);
        for cut in ["", "\0", "\0\0", "\0a.t", "\0a.ts\0\0"] {
            assert!(parse_raw(&format!("{meta}{cut}")).is_err(), "{cut:?}");
        }
    }

    /// A conflicted file was listed by no `yonk diff --staged`, and by
    /// `yonk diff` only when "ours" exists.
    #[test]
    fn a_conflicted_file_is_listed() {
        let repo = Repo::new();
        let texts = ["base", "ours", "theirs"].map(|t| format!("function f() {{\n  {t}();\n}}\n"));
        std::fs::write(repo.0.join("both.ts"), &texts[0]).unwrap();
        std::fs::write(repo.0.join("gone.ts"), &texts[0]).unwrap();
        repo.commit();
        let ids = texts.each_ref().map(|t| repo.blob(t));
        let mut index = String::new();
        for (path, stages) in [("both.ts", &[1, 2, 3][..]), ("gone.ts", &[1, 3])] {
            index += &format!("0 {}\t{path}\n", "0".repeat(40));
            for s in stages {
                index += &format!("100644 {} {s}\t{path}\n", ids[s - 1]);
            }
        }
        repo.git(&["update-index", "--index-info"], &index);
        std::fs::write(repo.0.join("both.ts"), &texts[2]).unwrap();
        for (range, staged) in [(None, false), (None, true), (Some("HEAD"), false)] {
            let files = repo.diff(range, staged);
            let paths: Vec<&str> = files.iter().map(|f| f.entry.path.as_str()).collect();
            let git: BTreeSet<String> = repo
                .name_status(range, staged)
                .into_iter()
                .map(|l| l.2)
                .collect();
            assert!(
                git.iter().eq(&paths),
                "{range:?} {staged}: {git:?} {paths:?}"
            );
            assert!(paths.contains(&"both.ts"), "{range:?} {staged}: {paths:?}");
        }
        assert_eq!(
            render_list(&repo.diff(None, true), false),
            "M both.ts (unmerged: git diff -- both.ts)\nM gone.ts (unmerged: git diff -- gone.ts)\n"
        );
        assert_eq!(
            render_list(&repo.diff(None, false), false),
            "M both.ts +1 -1\n  ~ fn f +1 -1\nM gone.ts (unmerged: git diff -- gone.ts)\n"
        );
    }

    /// Renamed in the index, then edited: git prints an id for the worktree
    /// side that it never stored, and the file was listed as binary.
    #[test]
    fn a_renamed_file_edited_in_the_worktree_is_read() {
        let repo = Repo::new();
        let text = "function f() {\n  one();\n  two();\n  three();\n}\n";
        std::fs::write(repo.0.join("a.ts"), text).unwrap();
        repo.commit();
        repo.git(&["mv", "a.ts", "b.ts"], "");
        std::fs::write(repo.0.join("b.ts"), text.replace("two", "deux")).unwrap();
        assert_eq!(
            render_list(&repo.diff(Some("HEAD"), false), false),
            "R b.ts <- a.ts +1 -1\n  ~ fn f +1 -1\n"
        );
        // Too different for a rename: git prints such an id all the same.
        std::fs::write(repo.0.join("b.ts"), "function g() {\n  other();\n}\n").unwrap();
        assert_eq!(
            render_list(&repo.diff(Some("HEAD"), false), false),
            "D a.ts -5\n  - fn f -5\nA b.ts +3\n  + fn g +3\n"
        );
    }

    /// A file replaced by a submodule was left out.
    #[test]
    fn a_file_replaced_by_a_submodule_is_listed() {
        let repo = Repo::new();
        std::fs::write(repo.0.join("a.ts"), "function f() {\n  one();\n}\n").unwrap();
        repo.commit();
        let link = format!("160000,{},a.ts", "1".repeat(40));
        repo.git(&["update-index", "--cacheinfo", &link], "");
        let files = repo.diff(None, true);
        assert_eq!(listed(&files), repo.name_status(None, true));
        assert_eq!(render_list(&files, false), "M a.ts -3\n  - fn f -3\n");
    }

    /// A newline in a name printed a second, forged line.
    #[test]
    fn a_path_cannot_forge_a_line() {
        let f = load_one(
            &entry('R', "a\nM b.txt", Some("tab\t\"q\"\\\u{1}é")),
            Ok(Some("x\n".into())),
            Ok(Some("y\n".into())),
        );
        assert_eq!(
            render_list(&[f], false),
            "R \"a\\nM b.txt\" <- \"tab\\t\\\"q\\\"\\\\\\001é\" +1 -1 \
             (unsupported language: git diff -- \"a\\nM b.txt\")\n"
        );
        assert_eq!(shown("sp ace é.ts"), "sp ace é.ts");
    }

    /// The properties above must not hold only because nothing changes.
    #[test]
    fn generators_reach_every_kind_of_change() {
        let seen: RefCell<BTreeMap<String, usize>> = RefCell::default();
        let add = |what: &str, n: usize| *seen.borrow_mut().entry(what.into()).or_default() += n;
        TestRunner::new(config())
            .run(
                &(source(), file_case(), records(), garbage()),
                |(s, c, r, g)| {
                    let f = load_source(&s);
                    for d in &f.diff.entities {
                        add(d.change.name(), 1);
                        add("signature", usize::from(d.signature));
                    }
                    add(
                        "between",
                        usize::from(f.diff.other_added + f.diff.other_removed > 0),
                    );
                    let inside = edits_inside_only(&s) && f.diff.added + f.diff.removed > 0;
                    add("inside only", usize::from(inside));
                    let f = load_case(&c);
                    add(&format!("status {}", c.status), 1);
                    add("quoted", usize::from(shown(&c.path) != c.path));
                    if let Some(why) = &f.diff.fallback {
                        add(&why.reason(), 1);
                    }
                    add("cuts", check_raw(&r)?);
                    for path in ["g.ts", "g.py", "g.go"] {
                        let g = load_one(&entry('A', path, None), Ok(None), Ok(Some(g.clone())));
                        let unparsed = matches!(g.diff.fallback, Some(Fallback::Unparsed(_)));
                        add("garbage unparsed", usize::from(unparsed));
                        add("garbage parsed", usize::from(!g.diff.entities.is_empty()));
                    }
                    Ok(())
                },
            )
            .unwrap();
        let seen = seen.into_inner();
        println!("{seen:?}");
        for (what, min) in [
            ("added", 50),
            ("deleted", 50),
            ("modified", 100),
            ("renamed", 10),
            ("moved", 5),
            ("signature", 20),
            ("between", 50),
            ("inside only", 30),
            ("status M", 20),
            ("status A", 5),
            ("status D", 5),
            ("status R", 10),
            ("status C", 10),
            ("status T", 10),
            ("status U", 10),
            ("quoted", 50),
            ("binary", 10),
            ("unsupported language", 10),
            ("unmerged", 10),
            ("cuts", 10_000),
            ("garbage unparsed", 20),
            ("garbage parsed", 10),
        ] {
            let n = seen.get(what).copied().unwrap_or(0);
            assert!(n >= min, "{what}: {n} of at least {min}");
        }
    }
}
