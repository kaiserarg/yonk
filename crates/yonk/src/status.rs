//! `yonk status`: the entities changed in the worktree, one line per file.
//! Bead yonk-5ns.12.
//!
//! `git status` lists files and English hints; an agent wants to know which
//! functions it changed and whether anything is conflicted. This command:
//!
//! 1. Runs one `git status --porcelain=v1 -z` (staged and unstaged together).
//! 2. Reads every `HEAD` blob it needs with one `git cat-file --batch`.
//!    That reads one name per line, so a path with a newline is asked for by
//!    object id, found with one `git ls-tree` (run only for such paths).
//! 3. Compares `HEAD` with the worktree file entity by entity
//!    ([`yonk_core::radar::entity_changes`]: one parse per version).
//! 4. For conflicted files, maps each conflict-marker block to the entities
//!    it falls in, on both the ours and the theirs projection of the file.
//!
//! Output, one line per file (`--json` for the same data as JSON):
//!
//! ```text
//! main 1a2b3c4: 2 changed, 1 untracked, 1 conflicted
//! M src/a.ts  ~foo +baz -bar
//! A src/new.py  +hello
//! ? scratch.txt
//! U src/c.ts  !foo
//! ```
//!
//! Test-chain entities (`describe('res').it('should ...')`) are grouped
//! under their shared suite prefix with change counts
//! (`describe('res').describe('%2Ejsonp(object)')[+4]`). A file's line lists
//! at most 8 entries and stops near 120 columns; the rest are counted
//! (`+foo  (+79 more)`). `--json` lists every entity by its full name.
//!
//! A clean worktree prints one line. Files that can't be split into entities
//! (unsupported language, syntax error, binary) show the file alone.
//!
//! A path is bytes to git and need not be UTF-8: every lookup uses the bytes,
//! and only what is printed is made text (U+FFFD for each bad sequence).
//! The text output C-quotes a path with a control character, `"` or `\`, as
//! git does, so one file is always one line; `--json` keeps the real path.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::parse::{parse_entities, shown_name};
use yonk_core::radar::{entity_changes, entity_label, ChangeKind};
use yonk_core::{EntityKind, Language};

#[derive(Args, Debug)]
pub struct StatusArgs {
    /// Print the status as JSON.
    #[arg(long)]
    pub json: bool,
}

/// How a file differs from `HEAD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileState {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    Conflicted,
}

impl FileState {
    fn letter(self) -> char {
        match self {
            FileState::Added => 'A',
            FileState::Modified => 'M',
            FileState::Deleted => 'D',
            FileState::Renamed => 'R',
            FileState::Copied => 'C',
            FileState::Untracked => '?',
            FileState::Conflicted => 'U',
        }
    }

    fn name(self) -> &'static str {
        match self {
            FileState::Added => "added",
            FileState::Modified => "modified",
            FileState::Deleted => "deleted",
            FileState::Renamed => "renamed",
            FileState::Copied => "copied",
            FileState::Untracked => "untracked",
            FileState::Conflicted => "conflicted",
        }
    }

    /// ANSI color of the state letter.
    fn color(self) -> &'static str {
        match self {
            FileState::Added => "32",
            FileState::Modified | FileState::Renamed | FileState::Copied => "33",
            FileState::Deleted | FileState::Conflicted => "31",
            FileState::Untracked => "90",
        }
    }
}

/// One entity change within a file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EntityLine {
    /// `+` added, `~` modified, `-` deleted, `!` conflicted.
    sign: char,
    kind: Option<EntityKind>,
    /// Display label (`yonk_core::radar::entity_label`): the kind's name,
    /// or a finer TypeScript `interface`/`enum` or member label.
    label: Option<&'static str>,
    name: String,
}

impl EntityLine {
    fn change(&self) -> &'static str {
        match self.sign {
            '+' => "added",
            '-' => "deleted",
            '!' => "conflicted",
            _ => "modified",
        }
    }
}

/// One line of output.
#[derive(Debug, Clone)]
struct FileStatus {
    state: FileState,
    path: String,
    /// The path in `HEAD`, for renames and copies.
    from: Option<String>,
    staged: bool,
    unstaged: bool,
    entities: Vec<EntityLine>,
    /// Conflict-marker blocks, for conflicted files.
    conflicts: usize,
}

#[derive(Debug)]
struct Status {
    branch: Option<String>,
    head: Option<String>,
    files: Vec<FileStatus>,
}

pub fn run(args: StatusArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top = git_bytes(&cwd, &["rev-parse", "--show-toplevel"], None)
        .context("not inside a git repository")?;
    // Only git's own newline goes: the name may itself end in whitespace.
    let status = collect(&os_path(top.strip_suffix(b"\n").unwrap_or(&top)))?;
    let out = if args.json {
        crate::json_out::stamp("status", to_json(&status)).to_string()
    } else {
        render(&status, crate::agent_out::color())
    };
    let mut stdout = std::io::stdout().lock();
    // A closed pipe (`yonk status | head -1`) is not an error.
    let _ = writeln!(stdout, "{}", out.trim_end());
    Ok(ExitCode::SUCCESS)
}

/// The worktree status as `yonk status --json` prints it (without the
/// schema stamp), for `yonk orient`.
pub(crate) fn snapshot(top: &Path) -> Result<Value> {
    Ok(to_json(&collect(top)?))
}

/// One raw `git status --porcelain=v1 -z` entry, its paths as git wrote them.
struct Entry {
    xy: [u8; 2],
    path: Vec<u8>,
    from: Option<Vec<u8>>,
}

/// The file system path of a path git printed.
fn os_path(path: &[u8]) -> PathBuf {
    #[cfg(unix)]
    let path = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(path);
    #[cfg(not(unix))]
    let path = display(path);
    path.into()
}

/// The bytes git stores for `path` (a symlink's target).
fn path_bytes(path: PathBuf) -> Vec<u8> {
    #[cfg(unix)]
    return std::os::unix::ffi::OsStringExt::into_vec(path.into_os_string());
    #[cfg(not(unix))]
    return path.to_string_lossy().into_owned().into_bytes();
}

/// `path` as text, for output only: two paths can print the same.
fn display(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

/// The entries of `raw`, in order. Every field ends in a NUL, so output cut
/// short gives the entries that are whole and nothing of the one it cuts.
fn parse_porcelain(raw: &[u8]) -> Vec<Entry> {
    let mut out = Vec::new();
    let whole = raw.iter().rposition(|&b| b == 0).unwrap_or(0);
    let mut fields = raw[..whole].split(|&b| b == 0).filter(|f| !f.is_empty());
    while let Some(f) = fields.next() {
        if f.len() < 4 || f[2] != b' ' {
            continue;
        }
        let xy = [f[0], f[1]];
        let path = f[3..].to_vec();
        // A source path follows a rename or copy in the index (X) and one in
        // the worktree (Y, after `git add -N`).
        let from = if xy.iter().any(|c| matches!(c, b'R' | b'C')) {
            let Some(source) = fields.next() else {
                break;
            };
            Some(source.to_vec())
        } else {
            None
        };
        out.push(Entry { xy, path, from });
    }
    out
}

fn is_unmerged(xy: [u8; 2]) -> bool {
    matches!(&xy, b"DD" | b"AA") || xy[0] == b'U' || xy[1] == b'U'
}

fn collect(top: &Path) -> Result<Status> {
    let head = git_text(top, &["rev-parse", "--verify", "-q", "HEAD"])
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    let branch = git_text(top, &["symbolic-ref", "-q", "--short", "HEAD"])
        .ok()
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());
    let raw = git_bytes(
        top,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        None,
    )?;
    let entries = parse_porcelain(&raw);

    // `HEAD` blobs of every tracked, non-conflicted file, in one git call.
    let wanted: Vec<&[u8]> = if head.is_some() {
        entries
            .iter()
            .filter(|e| &e.xy != b"??" && &e.xy != b"!!" && !is_unmerged(e.xy))
            .map(|e| e.from.as_deref().unwrap_or(&e.path))
            .collect()
    } else {
        Vec::new()
    };
    let blobs = head_blobs(top, &wanted)?;

    let mut files = Vec::new();
    for e in &entries {
        let (staged, unstaged) = (e.xy[0] != b' ', e.xy[1] != b' ');
        let mut fs = FileStatus {
            state: FileState::Modified,
            path: display(&e.path),
            from: e.from.as_deref().map(display),
            staged,
            unstaged,
            entities: Vec::new(),
            conflicts: 0,
        };
        if &e.xy == b"!!" {
            continue;
        }
        if &e.xy == b"??" {
            fs.state = FileState::Untracked;
            fs.staged = false;
            fs.unstaged = true;
            files.push(fs);
            continue;
        }
        let current = read_worktree(&top.join(os_path(&e.path)));
        if is_unmerged(e.xy) {
            fs.state = FileState::Conflicted;
            if let Some(text) = current.as_deref().and_then(|b| std::str::from_utf8(b).ok()) {
                let (n, names) = conflicted_entities(&fs.path, text);
                fs.conflicts = n;
                fs.entities = names;
            }
            files.push(fs);
            continue;
        }
        let base_path = e.from.as_deref().unwrap_or(&e.path);
        let base = blobs.get(base_path).and_then(|b| b.as_deref());
        if base.is_none() && current.is_none() {
            continue; // added to the index, then removed from disk
        }
        if base == current.as_deref() && e.from.is_none() {
            continue; // the worktree undoes the staged change
        }
        fs.state = match (base, &current) {
            (None, _) => FileState::Added,
            (_, None) => FileState::Deleted,
            // In the index (X) or, after `git add -N`, in the worktree (Y).
            _ if e.xy.contains(&b'C') => FileState::Copied,
            _ if e.from.is_some() => FileState::Renamed,
            _ => FileState::Modified,
        };
        if fs.state != FileState::Deleted {
            fs.entities = entity_changes(&fs.path, base, current.as_deref(), None)
                .into_iter()
                .filter_map(|c| {
                    let name = shown_name(&fs.path, &c.name?).into_owned();
                    let sign = match c.change {
                        ChangeKind::Added => '+',
                        ChangeKind::Deleted => '-',
                        _ => '~',
                    };
                    Some(EntityLine {
                        sign,
                        kind: c.kind,
                        label: c.label,
                        name,
                    })
                })
                .collect();
            fs.entities.sort_by_key(|l| match l.sign {
                '~' => 0,
                '+' => 1,
                _ => 2,
            });
        }
        files.push(fs);
    }
    files.sort_by(|a, b| {
        let rank = |s: FileState| match s {
            FileState::Conflicted => 0,
            FileState::Untracked => 2,
            _ => 1,
        };
        (rank(a.state), &a.path).cmp(&(rank(b.state), &b.path))
    });
    Ok(Status {
        branch,
        head,
        files,
    })
}

/// The file's bytes, or `None` when it is missing. A symlink reads as its
/// target (as git stores it); a directory (a submodule) reads as a marker
/// that is never valid source, so it shows as a file-level change.
fn read_worktree(path: &Path) -> Option<Vec<u8>> {
    match std::fs::symlink_metadata(path) {
        Err(_) => None,
        Ok(m) if m.file_type().is_symlink() => std::fs::read_link(path).ok().map(path_bytes),
        Ok(m) if m.is_dir() => Some(b"\0(directory)".to_vec()),
        Ok(_) => std::fs::read(path).ok(),
    }
}

/// Stands in for a `HEAD` entry that is not a file (a submodule or a tree): it
/// never compares equal to the worktree and falls back to a file-level change.
const NOT_A_BLOB: &[u8] = b"\0(not a blob)";

/// Whether `git cat-file --batch` reads `HEAD:<path>` as that one name: it
/// takes one name per line and strips a carriage return from the line's end.
fn one_line(path: &[u8]) -> bool {
    !path.contains(&b'\n') && !path.ends_with(b"\r")
}

/// The object id of each `wanted` path in `git ls-tree -r -z` output, or
/// `None` for one that is not a blob (a submodule). Paths match exactly, never
/// by a lossy form; a cut or malformed record is skipped.
fn tree_ids<'a>(raw: &[u8], wanted: &[&'a [u8]]) -> Vec<(&'a [u8], Option<String>)> {
    let wanted: HashSet<&'a [u8]> = wanted.iter().copied().collect();
    let whole = raw.iter().rposition(|&b| b == 0).unwrap_or(0);
    raw[..whole]
        .split(|&b| b == 0)
        .filter_map(|record| {
            // `<mode> <type> <oid>\t<path>`; the path may contain tabs.
            let tab = record.iter().position(|&b| b == b'\t')?;
            let path = *wanted.get(&record[tab + 1..])?;
            let meta = std::str::from_utf8(&record[..tab]).ok()?;
            let mut meta = meta.splitn(3, ' ').skip(1);
            let (kind, oid) = (meta.next()?, meta.next()?);
            if oid.is_empty() || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            Some((path, (kind == "blob").then(|| oid.to_string())))
        })
        .collect()
}

/// `HEAD:<path>` for every path, from one `git cat-file --batch`. Paths that
/// are not in `HEAD` map to `None`. A path that doesn't fit on one line of its
/// input ([`one_line`]) is asked for by object id, from one `git ls-tree`.
fn head_blobs(top: &Path, paths: &[&[u8]]) -> Result<HashMap<Vec<u8>, Option<Vec<u8>>>> {
    let mut map = HashMap::new();
    for p in paths {
        map.insert(p.to_vec(), None);
    }
    let (plain, odd): (Vec<&[u8]>, Vec<&[u8]>) = paths.iter().partition(|p| one_line(p));
    // Each path with the name to send for it, in the order sent.
    let mut asked: Vec<(&[u8], Vec<u8>)> = plain
        .into_iter()
        .map(|p| (p, [&b"HEAD:"[..], p].concat()))
        .collect();
    if !odd.is_empty() {
        let tree = git_bytes(top, &["ls-tree", "-r", "-z", "--full-tree", "HEAD"], None)?;
        for (p, oid) in tree_ids(&tree, &odd) {
            match oid {
                Some(oid) => asked.push((p, oid.into_bytes())),
                None => {
                    map.insert(p.to_vec(), Some(NOT_A_BLOB.to_vec()));
                }
            }
        }
    }
    if asked.is_empty() {
        return Ok(map);
    }
    let mut input = Vec::new();
    for (_, name) in &asked {
        input.extend_from_slice(name);
        input.push(b'\n');
    }
    let out = git_bytes(top, &["cat-file", "--batch"], Some(input))?;
    let mut rest = &out[..];
    for (p, _) in &asked {
        let Some(nl) = rest.iter().position(|&b| b == b'\n') else {
            bail!("unexpected output from git cat-file");
        };
        let header = String::from_utf8_lossy(&rest[..nl]).into_owned();
        rest = &rest[nl + 1..];
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            continue;
        }
        let size: usize = header
            .rsplit(' ')
            .next()
            .and_then(|s| s.parse().ok())
            .context("unexpected output from git cat-file")?;
        if rest.len() < size + 1 {
            bail!("short output from git cat-file");
        }
        let blob = rest[..size].to_vec();
        rest = &rest[size + 1..];
        let blob = if header.contains(" blob ") {
            blob
        } else {
            NOT_A_BLOB.to_vec()
        };
        map.insert(p.to_vec(), Some(blob));
    }
    Ok(map)
}

// ---------------------------------------------------------------------------
// Conflicts.

/// The size of a conflict-marker line of `ch` (at least 7 characters), or
/// `None` when the line is no marker. Only `=` never carries a label.
fn marker(line: &str, ch: char) -> Option<usize> {
    let n = line.chars().take_while(|&c| c == ch).count();
    let ends = match line[n..].chars().next() {
        None | Some('\r' | '\n') => true,
        Some(c) => c == ' ' && ch != '=',
    };
    (n >= 7 && ends).then_some(n)
}

/// One side of a file with conflict markers: the text with only that
/// side's lines, and the byte range each conflict block occupies in it.
#[derive(Debug, Default)]
struct Projection {
    text: String,
    blocks: Vec<(usize, usize)>,
}

/// The ours and theirs projections of a file with conflict markers. A
/// block's markers all have the size of its `<` line: git nests a conflict
/// between merge bases inside the `|` part, with longer markers.
fn project(text: &str) -> (Projection, Projection) {
    #[derive(PartialEq)]
    enum At {
        Out,
        Ours,
        Base,
        Theirs,
    }
    let (mut ours, mut theirs) = (Projection::default(), Projection::default());
    let (mut os, mut ts) = (0, 0);
    let mut at = At::Out;
    let mut size = 0;
    for line in text.split_inclusive('\n') {
        let is = |ch| marker(line, ch) == Some(size);
        match at {
            At::Out if marker(line, '<').is_some() => {
                size = marker(line, '<').unwrap_or(size);
                at = At::Ours;
                os = ours.text.len();
                ts = theirs.text.len();
            }
            At::Ours if is('|') => at = At::Base,
            At::Ours | At::Base if is('=') => at = At::Theirs,
            At::Theirs if is('>') => {
                at = At::Out;
                ours.blocks.push((os, ours.text.len()));
                theirs.blocks.push((ts, theirs.text.len()));
            }
            At::Out => {
                ours.text.push_str(line);
                theirs.text.push_str(line);
            }
            At::Ours => ours.text.push_str(line),
            At::Base => {}
            At::Theirs => theirs.text.push_str(line),
        }
    }
    (ours, theirs)
}

/// Number of conflict blocks in `text` and the entities they fall in, on
/// either side. Empty when the language is unsupported or a side does not
/// parse; the caller then shows the block count instead.
fn conflicted_entities(path: &str, text: &str) -> (usize, Vec<EntityLine>) {
    let (ours, theirs) = project(text);
    let n = ours.blocks.len();
    let Some(lang) = Language::from_path(Path::new(path)) else {
        return (n, Vec::new());
    };
    let mut out: Vec<EntityLine> = Vec::new();
    for side in [&ours, &theirs] {
        let Ok(ents) = parse_entities(lang, &side.text) else {
            continue;
        };
        for &(s, e) in &side.blocks {
            for ent in ents.iter().filter(|x| x.kind != EntityKind::Interstitial) {
                let hit = if s == e {
                    ent.span.start < s && s < ent.span.end
                } else {
                    ent.span.start < e && s < ent.span.end
                };
                if hit
                    && !out
                        .iter()
                        .any(|o| o.name == shown_name(path, &ent.name) && o.kind == Some(ent.kind))
                {
                    let text = side.text.get(ent.span.clone()).unwrap_or_default();
                    let container = |outer: &str| {
                        ents.iter()
                            .find(|c| c.name == outer && c.kind != EntityKind::Method)
                            .and_then(|c| Some((c.kind, side.text.get(c.span.clone())?)))
                    };
                    let label = entity_label(lang, ent.kind, &ent.name, text, container);
                    out.push(EntityLine {
                        sign: '!',
                        kind: Some(ent.kind),
                        label: Some(label),
                        name: shown_name(path, &ent.name).into_owned(),
                    });
                }
            }
        }
    }
    (n, out)
}

// ---------------------------------------------------------------------------
// Output.

fn header(status: &Status) -> String {
    let short = |h: &str| h.chars().take(7).collect::<String>();
    let mut s = status.branch.clone().unwrap_or_else(|| "(detached)".into());
    match &status.head {
        Some(h) => s.push_str(&format!(" {}", short(h))),
        None => s.push_str(" (no commits)"),
    }
    s
}

/// A path for text output: C-quoted as git does when it holds a control
/// character, `"` or `\`, so that no name can break or forge a line.
/// Shared with `yonk diff`.
pub(crate) fn shown(path: &str) -> Cow<'_, str> {
    if !path.contains(|c: char| c.is_control() || matches!(c, '"' | '\\')) {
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
            c if c.is_control() => {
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

fn render(status: &Status, color: bool) -> String {
    let paint = |code: &str, s: &str| {
        if color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    };
    if status.files.is_empty() {
        return format!("{}: clean", header(status));
    }
    let count = |f: &dyn Fn(FileState) -> bool| status.files.iter().filter(|x| f(x.state)).count();
    let changed = count(&|s| !matches!(s, FileState::Untracked | FileState::Conflicted));
    let untracked = count(&|s| s == FileState::Untracked);
    let conflicted = count(&|s| s == FileState::Conflicted);
    let mut parts = Vec::new();
    if changed > 0 {
        parts.push(format!("{changed} changed"));
    }
    if untracked > 0 {
        parts.push(format!("{untracked} untracked"));
    }
    if conflicted > 0 {
        parts.push(paint("31", &format!("{conflicted} conflicted")));
    }
    let mut out = format!("{}: {}\n", header(status), parts.join(", "));
    for f in &status.files {
        let path = shown(&f.path);
        let from = f.from.as_deref().map(shown);
        let mut line = format!(
            "{} {path}",
            paint(f.state.color(), &f.state.letter().to_string())
        );
        if let Some(from) = &from {
            line.push_str(&format!(" <- {from}"));
        }
        if !f.entities.is_empty() {
            line.push(' ');
            let names: Vec<(char, &str)> = f
                .entities
                .iter()
                .map(|e| (e.sign, e.name.as_str()))
                .collect();
            let items = entity_items(&names);
            // The line's width without color codes.
            let used =
                3 + path.chars().count() + from.as_ref().map_or(0, |from| 4 + from.chars().count());
            let shown = shown_entities(used, &items);
            for item in &items[..shown] {
                let code = match item.sign {
                    '+' => "32",
                    '-' | '!' => "31",
                    _ => "33",
                };
                line.push(' ');
                line.push_str(&paint(code, &item.text));
            }
            line.push_str(&more(items.len() - shown));
        } else if f.state == FileState::Conflicted && f.conflicts > 0 {
            let s = if f.conflicts == 1 { "" } else { "s" };
            line.push_str(&format!("  ({} conflict{s})", f.conflicts));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// Most entities listed on one file's line in the text output.
pub(crate) const MAX_LINE_ENTITIES: usize = 8;

/// Width a file's line stops growing at: once the next entity would cross
/// it, the rest are counted instead of listed. Long generated names (mocha
/// `describe(...).it(...)` chains) otherwise make one file's line longer
/// than the whole `git status`.
pub(crate) const LINE_WIDTH: usize = 120;

/// One entry of a file's entity list in the text output: one entity
/// (`+foo`), or a group of test-chain entities under their shared prefix
/// (`describe('res')[+4 -1]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntityItem {
    /// The entity's sign; for a group, the sign all its members share, or
    /// `~` when they differ (it only picks the color).
    pub(crate) sign: char,
    /// The text as printed, without the separating space.
    pub(crate) text: String,
}

/// Most segments a group's shared prefix keeps: `describe('res')`
/// `.describe('%2Ejsonp(object)')` says where the change is; deeper
/// `describe('when ...')` levels cost more than they tell.
const GROUP_PREFIX_SEGMENTS: usize = 2;

/// The text-output entries for a file's `entities` (sign, name), in order.
///
/// Mocha, Jest and similar test files name their entities as call chains,
/// `describe('res').describe('%2Eappend(field, val)').it('should ...')`:
/// one such name is longer than a whole `git status` line. Entities whose
/// name is such a chain are grouped by their first call
/// (`describe('res')`) and listed once per group as the group's shared
/// prefix (at most [`GROUP_PREFIX_SEGMENTS`] calls, and short of the
/// longest member's last call, so a single test still shows as its suite)
/// and the count of each change:
/// `describe('res').describe('%2Eappend(field, val)')[+1]`.
/// A group sits where its first member was. Other names are listed as
/// they are; JSON output always lists every entity by its full name.
pub(crate) fn entity_items(entities: &[(char, &str)]) -> Vec<EntityItem> {
    // (first call, members' indices) per group, in first-seen order.
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    // Each entity's group, or `None` when it is listed as it is.
    let mut group_of: Vec<Option<usize>> = Vec::with_capacity(entities.len());
    let segs: Vec<Vec<&str>> = entities.iter().map(|(_, n)| chain_segments(n)).collect();
    for (i, sg) in segs.iter().enumerate() {
        let first = sg[0];
        if !is_test_call(first) {
            group_of.push(None);
            continue;
        }
        let g = match groups.iter().position(|(k, _)| *k == first) {
            Some(g) => g,
            None => {
                groups.push((first, Vec::new()));
                groups.len() - 1
            }
        };
        groups[g].1.push(i);
        group_of.push(Some(g));
    }
    // A group of bare top-level calls (no chain below them) lists its
    // members as they are: `+describe('x')` beats `describe('x')[+1]`.
    let chained: Vec<bool> = groups
        .iter()
        .map(|(_, members)| members.iter().any(|&i| segs[i].len() > 1))
        .collect();
    let mut out = Vec::new();
    let mut emitted = vec![false; groups.len()];
    for (i, &(sign, name)) in entities.iter().enumerate() {
        match group_of[i] {
            Some(g) if chained[g] => {
                if emitted[g] {
                    continue;
                }
                emitted[g] = true;
                out.push(group_item(&groups[g].1, entities, &segs));
            }
            _ => out.push(EntityItem {
                sign,
                text: format!("{sign}{name}"),
            }),
        }
    }
    out
}

/// One group's entry: the members' shared prefix and their change counts.
fn group_item(members: &[usize], entities: &[(char, &str)], segs: &[Vec<&str>]) -> EntityItem {
    let first = &segs[members[0]];
    let mut common = first.len();
    let mut longest = first.len();
    for &i in &members[1..] {
        let sg = &segs[i];
        common = common.min(first.iter().zip(sg).take_while(|(a, b)| a == b).count());
        longest = longest.max(sg.len());
    }
    // The prefix stops short of the longest member's last call, so one
    // test alone still shows as its suite.
    let keep = common.min(GROUP_PREFIX_SEGMENTS).min(longest - 1).max(1);
    let mut text = first[..keep].join(".");
    let mut counts = [0usize; 4];
    const ORDER: [char; 4] = ['~', '+', '-', '!'];
    for &i in members {
        let sign = entities[i].0;
        let slot = ORDER.iter().position(|&c| c == sign).unwrap_or(0);
        counts[slot] += 1;
    }
    text.push('[');
    let mut sep = "";
    for (c, n) in ORDER.iter().zip(counts) {
        if n > 0 {
            text.push_str(&format!("{sep}{c}{n}"));
            sep = " ";
        }
    }
    text.push(']');
    let sign = entities[members[0]].0;
    let sign = if members.iter().all(|&i| entities[i].0 == sign) {
        sign
    } else {
        '~'
    };
    EntityItem { sign, text }
}

/// `name` split at the dots that join its calls, outside quotes and
/// brackets: `describe('a.b').it('c')` is `describe('a.b')`, `it('c')`.
/// Never empty.
fn chain_segments(name: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut quote, mut escaped, mut start) = (0usize, None, false, 0);
    for (i, c) in name.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            '.' if depth == 0 => {
                out.push(&name[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&name[start..]);
    out
}

/// A call with a string first argument, `describe('...')` or `it("...")`:
/// how test frameworks name their suites and cases.
fn is_test_call(seg: &str) -> bool {
    let Some(open) = seg.find('(') else {
        return false;
    };
    let ident = &seg[..open];
    let mut chars = ident.chars();
    let ok_start = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$');
    ok_start
        // `%` for an escaped dot: `describe.only('x')` is `describe%2Eonly('x')`.
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '%'))
        && seg[open + 1..].starts_with(['\'', '"', '`'])
        && seg.ends_with(')')
}

/// How many of `items` a text line that is already `used` characters wide
/// lists. The first is always listed, so a file never shows a bare count;
/// the rest stop at [`MAX_LINE_ENTITIES`] or [`LINE_WIDTH`]. JSON output
/// is never capped.
pub(crate) fn shown_entities(used: usize, items: &[EntityItem]) -> usize {
    let mut width = used + 1;
    let mut n = 0;
    for item in items.iter().take(MAX_LINE_ENTITIES) {
        let w = 1 + item.text.chars().count();
        if n > 0 && width + w > LINE_WIDTH {
            break;
        }
        width += w;
        n += 1;
    }
    n
}

/// The suffix for `hidden` entities left off a line: `  (+3 more)`.
pub(crate) fn more(hidden: usize) -> String {
    if hidden == 0 {
        String::new()
    } else {
        format!("  (+{hidden} more)")
    }
}

fn to_json(status: &Status) -> Value {
    let files: Vec<Value> = status
        .files
        .iter()
        .map(|f| {
            let entities: Vec<Value> = f
                .entities
                .iter()
                .map(|e| {
                    json!({
                        "name": e.name,
                        "kind": e.label,
                        "change": e.change(),
                    })
                })
                .collect();
            let mut v = json!({
                "path": f.path,
                "status": f.state.name(),
                "staged": f.staged,
                "unstaged": f.unstaged,
                "entities": entities,
            });
            if let Some(from) = &f.from {
                v["from"] = json!(from);
            }
            if f.state == FileState::Conflicted {
                v["conflicts"] = json!(f.conflicts);
            }
            v
        })
        .collect();
    json!({
        "version": 1,
        "branch": status.branch,
        "head": status.head,
        "clean": status.files.is_empty(),
        "files": files,
    })
}

// ---------------------------------------------------------------------------
// Git plumbing.

fn git_bytes(dir: &Path, args: &[&str], stdin: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("LC_ALL", "C")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git")?;
    // Feed stdin on its own thread: git answers while we still write.
    let writer = match (stdin, child.stdin.take()) {
        (Some(input), Some(mut pipe)) => Some(std::thread::spawn(move || {
            let _ = pipe.write_all(&input);
        })),
        _ => None,
    };
    let mut stdout = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        out.read_to_end(&mut stdout).context("reading git output")?;
    }
    let mut stderr = Vec::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_end(&mut stderr);
    }
    if let Some(w) = writer {
        let _ = w.join();
    }
    let st = child.wait().context("waiting for git")?;
    if !st.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&stderr).trim()
        );
    }
    Ok(stdout)
}

fn git_text(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(dir, args, None)?).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_parses_renames_and_untracked() {
        let raw = b"R  new.ts\0old.ts\0 M a.py\0?? n.go\0UU c.ts\0";
        let e = parse_porcelain(raw);
        assert_eq!(e.len(), 4);
        assert_eq!(e[0].path, b"new.ts");
        assert_eq!(e[0].from.as_deref(), Some(&b"old.ts"[..]));
        assert_eq!(&e[1].xy, b" M");
        assert_eq!(&e[2].xy, b"??");
        assert!(is_unmerged(e[3].xy));
    }

    #[test]
    fn one_line_rejects_names_cat_file_would_misread() {
        for (path, want) in [
            ("a", true),
            ("a b", true),
            ("a\rb", true),
            ("a\nb", false),
            ("a\n", false),
            ("a\r", false),
        ] {
            assert_eq!(one_line(path.as_bytes()), want, "{path:?}");
        }
        assert!(one_line(b"\xe9"));
        assert!(!one_line(b"\xe9\n"));
        assert!(!one_line(b"\xe9\r"));
    }

    #[test]
    fn tree_ids_finds_the_wanted_paths_only() {
        type Ids<'a> = &'a [(&'a [u8], Option<&'a str>)];
        let wanted: [&[u8]; 5] = [
            b"x\ny",
            b"t\ta\nb",
            b"sub\n",
            "\u{fffd}\n".as_bytes(),
            b"\xe9\n",
        ];
        let cases: &[(&str, &[u8], Ids)] = &[
            (
                "newline path, unwanted path skipped",
                b"100644 blob aa11\tother\x00100644 blob bb22\tx\ny\0",
                &[(b"x\ny", Some("bb22"))],
            ),
            (
                "tab in the path",
                b"100755 blob cc33\tt\ta\nb\0",
                &[(b"t\ta\nb", Some("cc33"))],
            ),
            (
                "submodule",
                b"160000 commit dd44\tsub\n\0",
                &[(b"sub\n", None)],
            ),
            (
                "non-UTF-8 path is not its lossy form",
                b"100644 blob aa\t\xff\n\0",
                &[],
            ),
            (
                "non-UTF-8 path by its bytes",
                b"100644 blob ee55\t\xe9\n\0",
                &[(b"\xe9\n", Some("ee55"))],
            ),
            ("empty", b"", &[]),
            ("cut before the NUL", b"100644 blob aa11\tx\ny", &[]),
            (
                "cut second record",
                b"100644 blob aa11\tx\ny\x00100644 bl",
                &[(b"x\ny", Some("aa11"))],
            ),
            ("no id", b"100644 blob\tx\ny\0", &[]),
            ("empty id", b"100644 blob \tx\ny\0", &[]),
            ("bad id", b"100644 blob a\nb\tx\ny\0", &[]),
            ("no header", b"\tx\ny\0", &[]),
            ("garbage", b"\0\0\t\0 \0\xff\xfe\t\0x\ny\0", &[]),
        ];
        for (name, raw, want) in cases {
            let got = tree_ids(raw, &wanted);
            let got: Vec<_> = got.iter().map(|(p, id)| (*p, id.as_deref())).collect();
            assert_eq!(&got, want, "{name}");
        }
    }

    #[test]
    fn projection_splits_sides_and_counts_blocks() {
        let text = "a\n<<<<<<< ours\nb\n||||||| base\nx\n=======\nc\n>>>>>>> theirs\nd\n";
        let (o, t) = project(text);
        assert_eq!(o.blocks.len(), 1);
        assert_eq!(o.text, "a\nb\nd\n");
        assert_eq!(t.text, "a\nc\nd\n");
        assert_eq!(&o.text[o.blocks[0].0..o.blocks[0].1], "b\n");
        assert_eq!(&t.text[t.blocks[0].0..t.blocks[0].1], "c\n");
    }

    fn file(path: &str, entities: Vec<EntityLine>) -> FileStatus {
        FileStatus {
            state: FileState::Modified,
            path: path.into(),
            from: None,
            staged: false,
            unstaged: true,
            entities,
            conflicts: 0,
        }
    }

    fn added(name: &str) -> EntityLine {
        EntityLine {
            sign: '+',
            kind: None,
            label: None,
            name: name.into(),
        }
    }

    fn plain(names: &[&str]) -> Vec<EntityItem> {
        names
            .iter()
            .map(|n| EntityItem {
                sign: '+',
                text: format!("+{n}"),
            })
            .collect()
    }

    #[test]
    fn shown_entities_caps_count_and_width() {
        assert_eq!(
            shown_entities(10, &plain(&["f"; 3])),
            3,
            "few short all fit"
        );
        assert_eq!(shown_entities(10, &[]), 0);
        assert_eq!(shown_entities(10, &plain(&["f"; 20])), MAX_LINE_ENTITIES);
        let long = "x".repeat(70);
        assert_eq!(
            shown_entities(10, &plain(&[long.as_str(); 4])),
            1,
            "the second would cross the width"
        );
        let huge = "y".repeat(500);
        assert_eq!(
            shown_entities(200, &plain(&[huge.as_str(), "g"])),
            1,
            "the first is listed even when it alone is too wide"
        );
        assert_eq!(more(0), "");
        assert_eq!(more(3), "  (+3 more)");
    }

    fn texts(entities: &[(char, &str)]) -> Vec<String> {
        entity_items(entities).into_iter().map(|i| i.text).collect()
    }

    #[test]
    fn chain_segments_split_outside_quotes_and_brackets() {
        let cases: &[(&str, &[&str])] = &[
            ("foo", &["foo"]),
            ("Cart.total", &["Cart", "total"]),
            (
                "describe('a.b').it(\"c.d\")",
                &["describe('a.b')", "it(\"c.d\")"],
            ),
            (
                "describe('it\\'s.x').it(`y`)",
                &["describe('it\\'s.x')", "it(`y`)"],
            ),
            ("f(a.b).g", &["f(a.b)", "g"]),
            ("describe('unclosed.x", &["describe('unclosed.x"]),
        ];
        for (name, want) in cases {
            assert_eq!(chain_segments(name), *want, "{name}");
        }
    }

    #[test]
    fn test_calls_need_a_string_first_argument() {
        for (seg, want) in [
            ("describe('x')", true),
            ("it(\"x\")", true),
            ("test(`x`)", true),
            ("$t('x')", true),
            ("describe%2Eonly('x')", true),
            ("describe(x)", false),
            ("(*T)", false),
            ("Cart", false),
            ("describe('x'", false),
            ("1x('a')", false),
        ] {
            assert_eq!(is_test_call(seg), want, "{seg}");
        }
    }

    #[test]
    fn entity_items_group_test_chains_under_a_shared_prefix() {
        type Case<'a> = (&'a [(char, &'a str)], &'a [&'a str]);
        let cases: &[Case] = &[
            // Ordinary names are listed as they are.
            (
                &[('~', "foo"), ('+', "Cart.total"), ('-', "bar")],
                &["~foo", "+Cart.total", "-bar"],
            ),
            // One test shows as its suite, not its long name.
            (
                &[(
                    '+',
                    "describe('app%2Elisten()').it('should not invoke the callback twice')",
                )],
                &["describe('app%2Elisten()')[+1]"],
            ),
            // The prefix keeps at most two calls and never a member's last.
            (
                &[(
                    '+',
                    "describe('res').describe('%2Eappend(f)').it('should append')",
                )],
                &["describe('res').describe('%2Eappend(f)')[+1]"],
            ),
            (
                &[
                    (
                        '+',
                        "describe('res').describe('%2Ejsonp(o)').describe('when x')",
                    ),
                    (
                        '+',
                        "describe('res').describe('%2Ejsonp(o)').describe('when x').it('a')",
                    ),
                    (
                        '+',
                        "describe('res').describe('%2Ejsonp(o)').describe('when x').it('b')",
                    ),
                ],
                &["describe('res').describe('%2Ejsonp(o)')[+3]"],
            ),
            // Mixed changes are counted per sign, in ~ + - ! order; the
            // group sits where its first member was.
            (
                &[
                    ('~', "describe('req').describe('a').it('x')"),
                    ('~', "describe('req').describe('b').it('y')"),
                    ('+', "after"),
                    ('+', "describe('req').it('z')"),
                    ('-', "describe('req').describe('a').it('w')"),
                    ('!', "describe('req').it('v')"),
                ],
                &["describe('req')[~2 +1 -1 !1]", "+after"],
            ),
            // The suite itself is a member: the prefix is the suite.
            (
                &[
                    ('+', "describe('res')"),
                    ('-', "describe('res')"),
                    ('-', "describe('res').describe('%2EsendFile(p)')"),
                    ('-', "describe('res').describe('%2EsendFile(p)').it('a')"),
                ],
                &["describe('res')[+1 -3]"],
            ),
            // A new suite with its cases: the prefix is that suite.
            (
                &[
                    ('+', "describe('res').describe('%2Esend()')"),
                    ('+', "describe('res').describe('%2Esend()').it('a')"),
                    ('+', "describe('res').describe('%2Esend()').it('b')"),
                ],
                &["describe('res').describe('%2Esend()')[+3]"],
            ),
            // A test two calls deep shows as its suite.
            (&[('-', "describe('x').it('y')")], &["describe('x')[-1]"]),
            // Separate suites are separate groups.
            (
                &[
                    ('+', "describe('a').it('x')"),
                    ('+', "describe('b').it('y')"),
                ],
                &["describe('a')[+1]", "describe('b')[+1]"],
            ),
            // A bare suite call with nothing below it stays as it is.
            (
                &[('+', "describe('x')"), ('-', "describe('y')")],
                &["+describe('x')", "-describe('y')"],
            ),
        ];
        for (entities, want) in cases {
            assert_eq!(texts(entities), *want, "{entities:?}");
        }
    }

    #[test]
    fn group_color_is_the_shared_sign_or_modified() {
        let same = entity_items(&[
            ('-', "describe('a').it('x')"),
            ('-', "describe('a').it('y')"),
        ]);
        assert_eq!(same[0].sign, '-');
        let mixed = entity_items(&[
            ('+', "describe('a').it('x')"),
            ('-', "describe('a').it('y')"),
        ]);
        assert_eq!(mixed[0].sign, '~');
    }

    #[test]
    fn render_groups_test_chains_but_json_keeps_full_names() {
        let ents = vec![
            added("describe('res').describe('%2Eappend(field, val)').it('should append an array to an existing single value')"),
            added("describe('res').describe('%2Eappend(field, val)').it('should append a second value')"),
        ];
        let status = Status {
            branch: Some("main".into()),
            head: Some("1234567890".into()),
            files: vec![file("test/res.append.js", ents)],
        };
        assert_eq!(
            render(&status, false),
            "main 1234567: 1 changed\n\
             M test/res.append.js  describe('res').describe('%2Eappend(field, val)')[+2]\n"
        );
        let json = to_json(&status);
        let names: Vec<&str> = json["files"][0]["entities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 2);
        assert!(names[0].ends_with(".it('should append an array to an existing single value')"));
    }

    #[test]
    fn render_caps_entities_and_counts_the_rest() {
        let ents: Vec<EntityLine> = (0..12).map(|i| added(&format!("f{i}"))).collect();
        let status = Status {
            branch: Some("main".into()),
            head: Some("1234567890".into()),
            files: vec![file("a.ts", ents), file("b.ts", vec![added("only")])],
        };
        let out = render(&status, false);
        assert_eq!(
            out,
            "main 1234567: 2 changed\n\
             M a.ts  +f0 +f1 +f2 +f3 +f4 +f5 +f6 +f7  (+4 more)\n\
             M b.ts  +only\n"
        );
        // JSON is not capped.
        assert_eq!(
            to_json(&status)["files"][0]["entities"]
                .as_array()
                .unwrap()
                .len(),
            12
        );
    }

    #[test]
    fn shown_quotes_only_names_that_need_it() {
        for path in ["src/a.ts", "a b.ts", "é日本.ts", "a -> b", "caf\u{fffd}.ts"] {
            assert_eq!(shown(path), path);
        }
        for (path, want) in [
            ("a\nb", r#""a\nb""#),
            ("a\rb", r#""a\rb""#),
            ("a\tb", r#""a\tb""#),
            ("\x07\x08\x0b\x0c", r#""\a\b\v\f""#),
            ("a\x1bb", r#""a\033b""#),
            ("a\x7fb", r#""a\177b""#),
            ("é\u{85}b", r#""é\302\205b""#),
            ("a\"b", r#""a\"b""#),
            ("a\\b", r#""a\\b""#),
            ("a\\nb", r#""a\\nb""#),
        ] {
            assert_eq!(shown(path), want, "{path:?}");
        }
    }

    #[test]
    fn render_quotes_paths_but_json_keeps_them() {
        let mut renamed = file("x\ny.ts", vec![added("foo")]);
        renamed.state = FileState::Renamed;
        renamed.from = Some("old\nname.ts".into());
        let status = Status {
            branch: Some("main".into()),
            head: Some("1234567890".into()),
            files: vec![renamed],
        };
        let out = render(&status, false);
        assert_eq!(
            out,
            "main 1234567: 1 changed\nR \"x\\ny.ts\" <- \"old\\nname.ts\"  +foo\n"
        );
        assert_eq!(render(&status, true).lines().count(), out.lines().count());
        let json = to_json(&status);
        assert_eq!(json["files"][0]["path"], "x\ny.ts");
        assert_eq!(json["files"][0]["from"], "old\nname.ts");
    }

    /// A conflict inside a TypeScript interface or enum labels the member
    /// `field`/`member` (not `method`); a function keeps its kind's name.
    #[test]
    fn conflicted_entities_use_the_container_label() {
        let text = "interface Tag {\n<<<<<<< ours\n  id: string;\n=======\n  id: number;\n>>>>>>> theirs\n}\n\n\
                    enum Color {\n<<<<<<< ours\n  Red = 1,\n=======\n  Red = 2,\n>>>>>>> theirs\n}\n\n\
                    function f() {\n<<<<<<< ours\n  return 1;\n=======\n  return 2;\n>>>>>>> theirs\n}\n";
        let (n, ents) = conflicted_entities("a.ts", text);
        assert_eq!(n, 3);
        let got: Vec<_> = ents.iter().map(|e| (e.name.as_str(), e.label)).collect();
        for want in [
            ("Tag.id", Some("field")),
            ("Color.Red", Some("member")),
            ("f", Some("function")),
        ] {
            assert!(got.contains(&want), "{want:?} in {got:?}");
        }
        let status = Status {
            branch: None,
            head: None,
            files: vec![file("a.ts", ents)],
        };
        let kinds: Vec<_> = to_json(&status)["files"][0]["entities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["kind"].as_str().unwrap_or_default().to_string())
            .collect();
        assert!(kinds.iter().any(|k| k == "field"), "{kinds:?}");
        assert!(kinds.iter().any(|k| k == "member"), "{kinds:?}");
        assert!(!kinds.iter().any(|k| k == "method"), "{kinds:?}");
    }

    #[test]
    fn marker_needs_seven_chars() {
        for (line, ch, want) in [
            ("<<<<<<< HEAD\n", '<', Some(7)),
            ("=======\n", '=', Some(7)),
            ("<<<<<< x\n", '<', None),
            ("=======x\n", '=', None),
            ("======= x\n", '=', None),
            ("=========\r\n", '=', Some(9)),
            (">>>>>>>", '>', Some(7)),
        ] {
            assert_eq!(marker(line, ch), want, "{line:?}");
        }
    }

    /// `mv` and `git add -N` put the rename letter in the second column.
    #[test]
    fn porcelain_reads_the_source_of_a_worktree_rename() {
        let e = parse_porcelain(b" R new\0ab old\0 M z\0");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].path, b"new");
        assert_eq!(e[0].from.as_deref(), Some(&b"ab old"[..]));
        assert_eq!((&e[1].xy, &e[1].path[..]), (b" M", &b"z"[..]));
    }

    #[test]
    fn porcelain_keeps_non_utf8_bytes() {
        let e = parse_porcelain(b" M caf\xe9.ts\0R  d\xff/new.ts\0old\xea.ts\0");
        assert_eq!(e.len(), 2);
        assert_eq!((&e[0].path[..], &e[0].from), (&b"caf\xe9.ts"[..], &None));
        assert_eq!(e[1].path, b"d\xff/new.ts");
        assert_eq!(e[1].from.as_deref(), Some(&b"old\xea.ts"[..]));
    }

    #[test]
    fn porcelain_drops_a_cut_entry() {
        for raw in [&b"R  new\0ol"[..], b"R  new\0", b" M a.t", b""] {
            assert_eq!(parse_porcelain(raw).len(), 0, "{raw:?}");
        }
    }

    /// A criss-cross merge nests a conflict between the merge bases inside
    /// the base part, with longer markers.
    #[test]
    fn projection_skips_a_nested_base_conflict() {
        let text = "a\n<<<<<<< ours\nb\n||||||| merged common ancestors\n\
                    <<<<<<<<< Temporary merge branch 1\nx\n||||||||| 1a2b3c4\nw\n=========\ny\n\
                    >>>>>>>>> Temporary merge branch 2\n=======\nc\n>>>>>>> theirs\nd\n";
        let (o, t) = project(text);
        assert_eq!((o.blocks.len(), t.blocks.len()), (1, 1));
        assert_eq!(o.text, "a\nb\nd\n");
        assert_eq!(t.text, "a\nc\nd\n");
    }
}

/// Property tests: every path git reports is read once, every conflict block
/// is counted and mapped to its entity, and every changed entity is listed
/// or counted in a group. Expected values are recorded while the input is
/// written, never read back from the code under test.
#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;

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
    struct Seen(RefCell<BTreeMap<String, usize>>);

    impl Seen {
        fn hit(&self, what: impl Into<String>, reached: bool) {
            *self.0.borrow_mut().entry(what.into()).or_default() += usize::from(reached);
        }

        fn at_least(&self, min: usize, what: &[&str]) {
            let seen = self.0.borrow();
            for w in what {
                let n = seen.get(*w).copied().unwrap_or(0);
                assert!(n >= min, "{w}: {n} of at least {min}; all: {seen:?}");
            }
        }
    }

    // -----------------------------------------------------------------------
    // `git status --porcelain=v1 -z`.

    const UNMERGED: [&str; 7] = ["DD", "AU", "UD", "UA", "DU", "AA", "UU"];
    const WITH_SOURCE: [&str; 8] = ["R ", "RM", "RD", "C ", "CM", "CD", " R", " C"];
    const OTHER: [&str; 15] = [
        " M", " T", " D", " A", "M ", "MM", "MD", "T ", "A ", "AM", "AD", "D ", "??", "??", "!!",
    ];

    #[derive(Debug, Clone)]
    struct Want {
        xy: &'static str,
        path: Vec<u8>,
        from: Option<Vec<u8>>,
    }

    fn path() -> impl Strategy<Value = Vec<u8>> {
        let text = [
            "a", "ab c", " ", "\"", "'", "\n", " -> ", "é", "日本", "/", "R  x", "?? y", ".ts",
        ];
        let mut parts = text.map(str::as_bytes).to_vec();
        parts.extend([&b"\xe9"[..], b"\xff"]);
        let part = select(parts);
        prop::collection::vec(part, 1..=5).prop_map(|p| p.concat())
    }

    fn entry() -> impl Strategy<Value = Want> {
        // `ab old` reads as an entry of its own if it is not taken as a source.
        let source = prop_oneof![Just(b"ab old".to_vec()), path()];
        prop_oneof![
            2 => (select(&OTHER[..]), path()).prop_map(|(xy, path)| Want { xy, path, from: None }),
            1 => (select(&UNMERGED[..]), path())
                .prop_map(|(xy, path)| Want { xy, path, from: None }),
            2 => (select(&WITH_SOURCE[..]), path(), source)
                .prop_map(|(xy, path, from)| Want { xy, path, from: Some(from) }),
        ]
    }

    /// The entries as git writes them, and for each entry the offsets where
    /// it starts, where its path's field ends and where it ends.
    fn encode(entries: &[Want]) -> (Vec<u8>, Vec<[usize; 3]>) {
        let (mut raw, mut at) = (Vec::new(), Vec::new());
        for e in entries {
            let start = raw.len();
            raw.extend_from_slice(e.xy.as_bytes());
            raw.push(b' ');
            raw.extend_from_slice(&e.path);
            raw.push(0);
            let path_end = raw.len();
            if let Some(from) = &e.from {
                raw.extend_from_slice(from);
                raw.push(0);
            }
            at.push([start, path_end, raw.len()]);
        }
        (raw, at)
    }

    fn same_entries(got: &[Entry], want: &[Want]) -> Result<(), TestCaseError> {
        let got: Vec<_> = got
            .iter()
            .map(|e| (&e.xy[..], &e.path[..], e.from.as_deref()))
            .collect();
        let want: Vec<_> = want
            .iter()
            .map(|e| (e.xy.as_bytes(), &e.path[..], e.from.as_deref()))
            .collect();
        prop_assert_eq!(got, want);
        Ok(())
    }

    #[test]
    fn porcelain_gives_back_every_entry_and_cut_output_only_whole_ones() {
        let seen = Seen::default();
        let input = (prop::collection::vec(entry(), 0..8), any::<Index>());
        check(input, |(want, cut)| {
            let (raw, at) = encode(&want);
            let got = parse_porcelain(&raw);
            same_entries(&got, &want)?;
            for (g, w) in got.iter().zip(&want) {
                prop_assert_eq!(is_unmerged(g.xy), UNMERGED.contains(&w.xy), "{}", w.xy);
            }

            let cut = cut.index(raw.len() + 1);
            let whole = at.iter().filter(|[_, _, end]| *end <= cut).count();
            same_entries(&parse_porcelain(&raw[..cut]), &want[..whole])?;

            let has = |f: &dyn Fn(&Want) -> bool| want.iter().any(f);
            let xy = |set: &'static [&str]| has(&|e| set.contains(&e.xy));
            seen.hit("index rename", xy(&["R ", "RM", "RD"]));
            seen.hit("worktree rename", xy(&[" R"]));
            seen.hit("copy", xy(&["C ", "CM", "CD", " C"]));
            seen.hit("unmerged", xy(&UNMERGED));
            seen.hit("untracked", xy(&["??"]));
            seen.hit("newline path", has(&|e| e.path.contains(&b'\n')));
            seen.hit(
                "arrow path",
                has(&|e| e.path.windows(4).any(|w| w == b" -> ")),
            );
            seen.hit(
                "quote path",
                has(&|e| e.path.iter().any(|b| b"\"'".contains(b))),
            );
            let utf8 = |p: &[u8]| std::str::from_utf8(p).is_ok();
            seen.hit(
                "non-ASCII path",
                has(&|e| utf8(&e.path) && !e.path.is_ascii()),
            );
            seen.hit("non-UTF-8 path", has(&|e| !utf8(&e.path)));
            let source = |e: &Want| e.from.as_deref().is_some_and(|f| !utf8(f));
            seen.hit("non-UTF-8 source", has(&source));
            let inside = |[start, _, end]: &[usize; 3]| *start < cut && cut < *end;
            seen.hit("cut inside an entry", at.iter().any(inside));
            let before_source = |[_, path, end]: &[usize; 3]| path < end && cut == *path;
            // A random cut seldom lands here, so every such cut is tried too.
            for (i, [_, path_end, end]) in at.iter().enumerate() {
                if path_end < end {
                    same_entries(&parse_porcelain(&raw[..*path_end]), &want[..i])?;
                    seen.hit("cut before a source", true);
                }
            }
            seen.hit("random cut before a source", at.iter().any(before_source));
            Ok(())
        });
        seen.at_least(
            10,
            &[
                "index rename",
                "worktree rename",
                "copy",
                "unmerged",
                "untracked",
                "newline path",
                "arrow path",
                "quote path",
                "non-ASCII path",
                "non-UTF-8 path",
                "non-UTF-8 source",
                "cut inside an entry",
                "cut before a source",
            ],
        );
    }

    // -----------------------------------------------------------------------
    // Files with conflict blocks.

    const STYLES: [&str; 3] = ["merge", "diff3", "zdiff3"];
    const FILES: [&str; 3] = ["a.ts", "a.py", "a.go"];

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Shape {
        Clean,
        /// The block stands between two statements of `f{i}`.
        Body,
        /// The block holds whole functions: `f{i}` in ours, `g{i}` in theirs.
        Whole,
    }

    /// How the markers of a file are written.
    #[derive(Debug, Clone)]
    struct Format {
        style: usize,
        size: usize,
        label: bool,
        crlf: bool,
        /// Conflicts nested in the base part, each 2 characters longer.
        nested: usize,
    }

    fn format() -> impl Strategy<Value = Format> {
        (
            0usize..3,
            7usize..=12,
            any::<bool>(),
            any::<bool>(),
            0usize..3,
        )
            .prop_map(|(style, size, label, crlf, nested)| Format {
                style,
                size,
                label,
                crlf,
                nested: if style == 0 { 0 } else { nested },
            })
    }

    /// A file written line by line, with both sides' texts beside it.
    #[derive(Debug, Clone)]
    struct Model {
        format: Format,
        text: String,
        ours: String,
        theirs: String,
        /// The lines of each block: ours, theirs.
        blocks: Vec<(String, String)>,
    }

    impl Model {
        fn new(format: Format) -> Self {
            Model {
                format,
                text: String::new(),
                ours: String::new(),
                theirs: String::new(),
                blocks: Vec::new(),
            }
        }

        fn lines(&self, lines: &[String]) -> String {
            let eol = if self.format.crlf { "\r\n" } else { "\n" };
            lines.iter().map(|l| format!("{l}{eol}")).collect()
        }

        /// Lines outside every block.
        fn both(&mut self, lines: &[String]) {
            let s = self.lines(lines);
            self.text += &s;
            self.ours += &s;
            self.theirs += &s;
        }

        fn mark(&mut self, ch: char, depth: usize, label: &str) {
            let mut line = ch.to_string().repeat(self.format.size + 2 * depth);
            if self.format.label && ch != '=' {
                line = format!("{line} {label}");
            }
            self.text += &self.lines(&[line]);
        }

        fn base(&mut self, lines: &[String], depth: usize) {
            self.mark('|', depth, "base");
            if depth < self.format.nested {
                self.mark('<', depth + 1, "Temporary merge branch 1");
                self.text += &self.lines(lines);
                self.base(lines, depth + 1);
                self.mark('=', depth + 1, "");
                self.mark('>', depth + 1, "Temporary merge branch 2");
            } else {
                self.text += &self.lines(lines);
            }
        }

        fn block(&mut self, ours: &[String], base: &[String], theirs: &[String]) {
            let (o, t) = (self.lines(ours), self.lines(theirs));
            self.mark('<', 0, "HEAD");
            self.text += &o;
            if self.format.style > 0 {
                self.base(base, 0);
            }
            self.mark('=', 0, "");
            self.text += &t;
            self.mark('>', 0, "feature/x");
            self.ours += &o;
            self.theirs += &t;
            self.blocks.push((o, t));
        }

        /// Both projections are the generated sides, block by block.
        fn check_projection(&self) -> Result<(), TestCaseError> {
            let (ours, theirs) = project(&self.text);
            prop_assert_eq!(&ours.text, &self.ours);
            prop_assert_eq!(&theirs.text, &self.theirs);
            let cut = |p: &Projection| -> Vec<String> {
                let slice = |&(s, e): &(usize, usize)| p.text[s..e].to_owned();
                p.blocks.iter().map(slice).collect()
            };
            let (o, t): (Vec<_>, Vec<_>) = self.blocks.iter().cloned().unzip();
            prop_assert_eq!(cut(&ours), o);
            prop_assert_eq!(cut(&theirs), t);
            // Blocks are counted in a file no language claims, too.
            let (n, names) = conflicted_entities("a.txt", &self.text);
            prop_assert_eq!((n, names.len()), (self.blocks.len(), 0));
            Ok(())
        }

        fn note(&self, seen: &Seen) {
            let any = !self.blocks.is_empty();
            seen.hit(STYLES[self.format.style], any);
            seen.hit("nested base", any && self.format.nested > 0);
            seen.hit("CRLF", any && self.format.crlf);
            seen.hit("long markers", any && self.format.size > 7);
            seen.hit("2+ blocks", self.blocks.len() > 1);
            let empty = |(o, t): &(String, String)| o.is_empty() || t.is_empty();
            seen.hit("empty side", self.blocks.iter().any(empty));
        }
    }

    const SHAPES: [&str; 8] = [
        "merge",
        "diff3",
        "zdiff3",
        "nested base",
        "CRLF",
        "long markers",
        "2+ blocks",
        "empty side",
    ];

    fn statement(lang: usize, call: &str) -> String {
        ["  CALL();", "    CALL()", "\tCALL()"][lang].replace("CALL", call)
    }

    fn open(lang: usize, name: &str) -> String {
        ["function NAME() {", "def NAME():", "func NAME() {"][lang].replace("NAME", name)
    }

    /// The function's last line; Python has none.
    fn close(lang: usize) -> Vec<String> {
        [vec!["}".to_owned()], vec![], vec!["}".to_owned()]][lang].clone()
    }

    #[derive(Debug, Clone)]
    struct Code {
        lang: usize,
        shapes: Vec<Shape>,
        model: Model,
        /// The names of the functions in conflict, sorted.
        names: Vec<String>,
    }

    fn code() -> impl Strategy<Value = Code> {
        let shape = prop_oneof![
            2 => Just(Shape::Clean),
            3 => Just(Shape::Body),
            2 => Just(Shape::Whole),
        ];
        // Statements on each side; an empty side has none, never both.
        let sizes = select(vec![(1, 1), (2, 1), (1, 2), (0, 1), (2, 0)]);
        let funcs = prop::collection::vec((shape, sizes, 0usize..3), 1..=5);
        (0usize..3, format(), funcs).prop_map(|(lang, format, funcs)| {
            let mut m = Model::new(format);
            let mut names = Vec::new();
            if lang == 2 {
                m.both(&["package p".to_owned(), String::new()]);
            }
            for (i, &(shape, (o, t), b)) in funcs.iter().enumerate() {
                let calls = |side: &str, n: usize| -> Vec<String> {
                    let call = |k| statement(lang, &format!("{side}{i}_{k}"));
                    (0..n).map(call).collect()
                };
                let whole = |name: &str, body: Vec<String>| -> Vec<String> {
                    if body.is_empty() {
                        return body;
                    }
                    [vec![open(lang, name)], body, close(lang)].concat()
                };
                let (f, g) = (format!("f{i}"), format!("g{i}"));
                let (ours, base, theirs) = (calls("ours", o), calls("base", b), calls("theirs", t));
                match shape {
                    Shape::Clean => m.both(&whole(&f, calls("keep", 2))),
                    Shape::Body => {
                        // zdiff3 moves what both sides added out of the block.
                        let shared = usize::from(m.format.style == 2);
                        m.both(&[open(lang, &f)]);
                        m.both(&calls("before", 1 + shared));
                        m.block(&ours, &base, &theirs);
                        m.both(&calls("after", 1 + shared));
                        m.both(&close(lang));
                        names.push(f);
                    }
                    Shape::Whole => {
                        m.block(&whole(&f, ours), &whole("b", base), &whole(&g, theirs));
                        names.extend((o > 0).then_some(f));
                        names.extend((t > 0).then_some(g));
                    }
                }
                m.both(&[String::new()]);
            }
            names.sort();
            Code {
                lang,
                shapes: funcs.iter().map(|f| f.0).collect(),
                model: m,
                names,
            }
        })
    }

    #[test]
    fn conflicts_map_to_the_functions_they_stand_in() {
        let seen = Seen::default();
        check(code(), |c| {
            c.model.check_projection()?;
            let (n, ents) = conflicted_entities(FILES[c.lang], &c.model.text);
            prop_assert_eq!(n, c.model.blocks.len());
            prop_assert!(ents.iter().all(|e| e.sign == '!'));
            let mut names: Vec<String> = ents.into_iter().map(|e| e.name).collect();
            names.sort();
            prop_assert_eq!(names, c.names);

            c.model.note(&seen);
            seen.hit(FILES[c.lang], n > 0);
            seen.hit("whole function", c.shapes.contains(&Shape::Whole));
            seen.hit("in a body", c.shapes.contains(&Shape::Body));
            seen.hit("clean function", n > 0 && c.shapes.contains(&Shape::Clean));
            Ok(())
        });
        seen.at_least(10, &SHAPES);
        seen.at_least(10, &FILES);
        seen.at_least(10, &["whole function", "in a body", "clean function"]);
    }

    /// Lines that look like markers but are text. A marker of the block's own
    /// size is not made: git's format is ambiguous there. `outside` a block
    /// any longer `<` run opens one.
    fn near(ch: char, shape: usize, size: usize, outside: bool) -> String {
        let run = |n: usize| ch.to_string().repeat(n);
        match shape {
            0 => run(6),
            1 => run(7) + "x",
            2 => run(size) + "x",
            3 => format!(" {}", run(size)),
            4 => "=".repeat(size) + " x",
            _ if outside && ch == '<' => run(6) + " x",
            5 => run(size + 1),
            6 => run(size + 2) + " x",
            _ => run(size - 1),
        }
    }

    #[test]
    fn near_markers_are_text() {
        let seen = Seen::default();
        let line = prop_oneof![
            1 => Just(None),
            2 => (select(vec!['<', '|', '=', '>']), 0usize..8).prop_map(Some),
        ];
        let lines = || prop::collection::vec(line.clone(), 0..4);
        let part = (lines(), lines(), lines(), lines());
        let input = (format(), prop::collection::vec(part, 1..4));
        check(input, |(format, parts)| {
            let size = format.size;
            let mut m = Model::new(format);
            let text = |lines: &[Option<(char, usize)>], outside: bool| -> Vec<String> {
                let one = |l: &Option<(char, usize)>| match *l {
                    None => "é text".to_owned(),
                    Some((ch, shape)) => near(ch, shape, size, outside),
                };
                lines.iter().map(one).collect()
            };
            for (out, ours, base, theirs) in &parts {
                m.both(&text(out, true));
                m.block(&text(ours, false), &text(base, false), &text(theirs, false));
                let has = |l: &[Option<_>]| l.iter().any(Option::is_some);
                seen.hit("near outside", has(out));
                seen.hit("near in ours", has(ours));
                seen.hit("near in base", m.format.style > 0 && has(base));
                seen.hit("near in theirs", has(theirs));
            }
            m.note(&seen);
            m.check_projection()
        });
        seen.at_least(10, &SHAPES);
        seen.at_least(
            10,
            &[
                "near outside",
                "near in ours",
                "near in base",
                "near in theirs",
            ],
        );
    }

    // -----------------------------------------------------------------------
    // The entity list of a file's line.

    const FIRST_CALLS: [&str; 5] = [
        "describe('res')",
        "describe('a.b')",
        r"it('it\'s')",
        "describe%2Eonly('x')",
        "test(`q.r [(`)",
    ];
    const LATER_CALLS: [&str; 5] = [
        "it('a')",
        "describe('%2Esend(b)')",
        r"it('isn\'t. b')",
        "describe(\"([\")",
        "it('é [+1]')",
    ];
    const PLAIN: [&str; 5] = ["foo", "Cart.total", "(*T).m", "f[0]", "describe(x)"];

    /// A changed entity: its sign and its name's calls. Plain names are one
    /// piece and in no group.
    type Named = (char, bool, Vec<&'static str>);

    fn named() -> impl Strategy<Value = Named> {
        let sign = || select(vec!['~', '+', '-', '!']);
        let chain = (
            sign(),
            select(&FIRST_CALLS[..]),
            prop::collection::vec(select(&LATER_CALLS[..]), 0..4),
        );
        prop_oneof![
            1 => (sign(), select(&PLAIN[..])).prop_map(|(s, n)| (s, false, vec![n])),
            2 => chain.prop_map(|(s, first, mut calls)| {
                calls.insert(0, first);
                (s, true, calls)
            }),
        ]
    }

    #[test]
    fn entity_items_account_for_every_entity() {
        let seen = Seen::default();
        let input = (prop::collection::vec(named(), 0..12), 0usize..200);
        check(input, |(ents, used)| {
            let names: Vec<(char, String)> = ents.iter().map(|e| (e.0, e.2.join("."))).collect();
            let refs: Vec<(char, &str)> = names.iter().map(|(s, n)| (*s, n.as_str())).collect();
            let items = entity_items(&refs);
            let mut left = items.iter();
            let mut accounted = 0;
            for (i, (sign, test, calls)) in ents.iter().enumerate() {
                let members: Vec<usize> = (0..ents.len())
                    .filter(|&j| *test && ents[j].1 && ents[j].2[0] == calls[0])
                    .collect();
                let longest = members.iter().map(|&j| ents[j].2.len()).max().unwrap_or(0);
                if longest <= 1 {
                    let item = left.next();
                    prop_assert!(item.is_some(), "{} is missing", names[i].1);
                    let item = item.unwrap();
                    prop_assert_eq!(&item.text, &format!("{sign}{}", names[i].1));
                    prop_assert_eq!(item.sign, *sign);
                    accounted += 1;
                    seen.hit("ungrouped", true);
                    continue;
                }
                if members[0] != i {
                    continue; // listed with the group's first member
                }
                let item = left.next();
                prop_assert!(item.is_some(), "the group of {} is missing", names[i].1);
                let item = item.unwrap();
                let split = item.text.rsplit_once('[');
                prop_assert!(split.is_some(), "no counts in {}", item.text);
                let (prefix, counts) = split.unwrap();
                // The prefix is the first calls of every member, and short
                // of the longest member's last call.
                let keep = (1..=GROUP_PREFIX_SEGMENTS.min(longest - 1))
                    .find(|&k| calls.get(..k).is_some_and(|c| c.join(".") == prefix));
                prop_assert!(keep.is_some(), "prefix of {}", item.text);
                for &j in &members {
                    prop_assert_eq!(ents[j].2.get(..keep.unwrap()), calls.get(..keep.unwrap()));
                }
                let mut want = Vec::new();
                for c in ['~', '+', '-', '!'] {
                    let n = members.iter().filter(|&&j| ents[j].0 == c).count();
                    if n > 0 {
                        want.push(format!("{c}{n}"));
                        accounted += n;
                    }
                }
                prop_assert_eq!(counts, format!("{}]", want.join(" ")));
                let mixed = want.len() > 1;
                prop_assert_eq!(item.sign, if mixed { '~' } else { *sign });
                seen.hit("grouped", true);
                seen.hit("mixed-sign group", mixed);
                seen.hit("two-call prefix", keep == Some(2));
            }
            prop_assert_eq!(left.next(), None);
            prop_assert_eq!(accounted, ents.len());

            let shown = shown_entities(used, &items);
            prop_assert!(shown <= items.len());
            prop_assert_eq!(shown == 0, items.is_empty());
            Ok(())
        });
        seen.at_least(
            10,
            &[
                "grouped",
                "ungrouped",
                "mixed-sign group",
                "two-call prefix",
            ],
        );
    }

    // -----------------------------------------------------------------------
    // Cut and garbage input never panics.

    #[test]
    fn damaged_porcelain_never_panics() {
        let seen = Seen::default();
        let garbage = prop::collection::vec(
            prop_oneof![select(b"\0\0 RCUM?\n".to_vec()), any::<u8>()],
            0..60,
        );
        let edits = prop::collection::vec((any::<Index>(), any::<u8>(), 0u8..3), 1..6);
        let input = (garbage, prop::collection::vec(entry(), 1..6), edits);
        check(input, |(garbage, entries, edits)| {
            seen.hit("garbage entry", !parse_porcelain(&garbage).is_empty());
            let (mut raw, _) = encode(&entries);
            for (at, byte, edit) in edits {
                let at = at.index(raw.len());
                match edit {
                    0 => raw[at] = byte,
                    1 => raw.insert(at, byte),
                    _ if raw.len() > 1 => drop(raw.remove(at)),
                    _ => {}
                }
            }
            seen.hit("mutated entry", !parse_porcelain(&raw).is_empty());
            Ok(())
        });
        seen.at_least(10, &["garbage entry", "mutated entry"]);
    }

    #[test]
    fn damaged_conflict_files_never_panic() {
        let seen = Seen::default();
        let marker_line = (
            select(vec!['<', '|', '=', '>']),
            6usize..10,
            select(vec!["", " é", "x", "\r"]),
        )
            .prop_map(|(c, n, end)| c.to_string().repeat(n) + end);
        let code_line = select(vec![
            "function f() {",
            "def g():",
            "\treturn 1",
            "}",
            "func h() {",
            "class A {",
            "日本",
            "'",
            "",
        ]);
        // Markers in order, so that some of the soup closes a block.
        let block = select(vec![
            "<<<<<<< a\nx\n=======\n>>>>>>> b",
            "<<<<<<<<\ndef g():\n||||||||\n=======\n========\n\t'\n>>>>>>>>",
        ]);
        let line = prop_oneof![
            8 => marker_line,
            4 => code_line.prop_map(str::to_owned),
            1 => block.prop_map(str::to_owned),
        ];
        let soup = prop::collection::vec(line, 0..24).prop_map(|l| l.join("\n"));
        check((code(), any::<Index>(), soup), |(c, cut, soup)| {
            let text = &c.model.text;
            let mut cut = cut.index(text.len() + 1);
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            let run = |text: &str| -> Result<usize, TestCaseError> {
                let (ours, theirs) = project(text);
                prop_assert_eq!(ours.blocks.len(), theirs.blocks.len());
                for file in FILES {
                    let (n, _) = conflicted_entities(file, text);
                    prop_assert_eq!(n, ours.blocks.len());
                }
                Ok(ours.blocks.len())
            };
            let n = run(&text[..cut])?;
            prop_assert!(n <= c.model.blocks.len());
            seen.hit("cut in or before a block", n < c.model.blocks.len());
            seen.hit("cut after a block", n > 0 && cut < text.len());
            seen.hit("soup block", run(&soup)? > 0);
            Ok(())
        });
        seen.at_least(
            10,
            &[
                "cut in or before a block",
                "cut after a block",
                "soup block",
            ],
        );
    }

    #[test]
    fn garbage_names_never_panic() {
        let seen = Seen::default();
        let part = select(vec![
            "'", "\"", "`", "(", ")", "[", "]", "{", "}", ".", "\\", "é", "日", " ", "it", "it('",
            "')", "%", "$",
        ]);
        let start = select(vec!["", "", "it('é')", "it('a').", "it(`"]);
        let name = (start, prop::collection::vec(part, 0..10))
            .prop_map(|(start, p)| start.to_owned() + &p.concat());
        let sign = select(vec!['~', '+', '-', '!', '?']);
        let input = prop::collection::vec((sign, name), 0..8);
        check(input, |names| {
            let refs: Vec<(char, &str)> = names.iter().map(|(s, n)| (*s, n.as_str())).collect();
            let items = entity_items(&refs);
            prop_assert!(items.len() <= names.len());
            prop_assert_eq!(items.is_empty(), names.is_empty());
            prop_assert!(shown_entities(0, &items) <= items.len());
            let test_call = |(_, n): &(char, &str)| is_test_call(chain_segments(n)[0]);
            seen.hit("test call", refs.iter().any(test_call));
            Ok(())
        });
        seen.at_least(10, &["test call"]);
    }
}
