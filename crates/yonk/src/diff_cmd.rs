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

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::entity_diff::{diff_file, line_of, unified, DeltaKind, EntityDelta, FileDiff};

use crate::gitread;
use crate::outline::kind_label;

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
    /// `A`, `D`, `M`, `R`, `T`, `C`.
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

fn parse_raw(out: &str) -> Result<Vec<Entry>> {
    let mut fields = out.split('\0');
    let mut entries = Vec::new();
    while let Some(meta) = fields.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = fields.next() else { break };
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old_id, new_id, status] = parts[..] else {
            bail!("unexpected `git diff --raw` line: {meta}");
        };
        let letter = status.chars().next().unwrap_or('M');
        let (from, path) = if matches!(letter, 'R' | 'C') {
            let Some(to) = fields.next().filter(|to| !to.is_empty()) else {
                bail!("truncated `git diff --raw` rename: {meta}");
            };
            (Some(path.to_string()), to)
        } else {
            (None, path)
        };
        if old_mode == "160000" || new_mode == "160000" || letter == 'U' {
            continue;
        }
        let zero = |id: &str| id.bytes().all(|b| b == b'0');
        let present = |mode: &str| mode != "000000";
        entries.push(Entry {
            status: letter,
            path: path.to_string(),
            from,
            old: (present(old_mode) && !zero(old_id)).then(|| old_id.to_string()),
            new: (present(new_mode) && !zero(new_id)).then(|| new_id.to_string()),
            worktree: present(new_mode) && zero(new_id),
        });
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
        let new = if e.worktree {
            read_worktree(&top.join(&e.path))
        } else {
            side(&e.new)
        };
        let diff = match (&old, &new) {
            (Ok(o), Ok(n)) => diff_file(
                &e.path,
                o.as_deref().map(str::as_bytes),
                n.as_deref().map(str::as_bytes),
            ),
            // A binary side: let the core classify it as such.
            _ => diff_file(&e.path, Some(&[0xff]), None),
        };
        out.push(Loaded {
            entry: e.clone(),
            old: old.ok().flatten(),
            new: new.ok().flatten(),
            diff,
        });
    }
    Ok(out)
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

fn file_letter(e: &Entry) -> char {
    match e.status {
        'T' => 'M',
        c => c,
    }
}

fn render_list(files: &[Loaded], hints: bool) -> String {
    if files.is_empty() {
        return "no changes\n".into();
    }
    let mut out = String::new();
    for f in files {
        let e = &f.entry;
        let _ = write!(out, "{} {}", file_letter(e), e.path);
        if let Some(from) = &e.from {
            let _ = write!(out, " <- {from}");
        }
        out.push_str(&counts(f.diff.added, f.diff.removed));
        if let Some(fb) = &f.diff.fallback {
            let _ = writeln!(out, " ({}: git diff -- {})", fb.reason(), e.path);
            continue;
        }
        out.push('\n');
        for d in &f.diff.entities {
            let _ = write!(
                out,
                "  {} {} {}",
                d.change.sign(),
                kind_label(d.kind),
                d.name
            );
            if let Some(from) = &d.from {
                let _ = write!(out, " <- {from}");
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
    json!({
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
    })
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
    let short = |n: &str| n.rsplit('.').next().unwrap_or(n).to_string();
    let exact: Vec<&EntityDelta> = f
        .diff
        .entities
        .iter()
        .filter(|d| d.name == name || d.from.as_deref() == Some(name))
        .collect();
    let found = if exact.is_empty() {
        f.diff
            .entities
            .iter()
            .filter(|d| short(&d.name) == name)
            .collect()
    } else {
        exact
    };
    let d = match found[..] {
        [d] => d,
        [] | [_, _, ..] => {
            let names: Vec<&str> = f.diff.entities.iter().map(|d| d.name.as_str()).collect();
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
        f.entry.path,
        d.name,
        d.change.name(),
        kind_label(d.kind)
    );
    if let Some(from) = &d.from {
        let _ = write!(out, " <- {from}");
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
