//! `yonk status`: the entities changed in the worktree, one line per file.
//! Bead yonk-5ns.12.
//!
//! `git status` lists files and English hints; an agent wants to know which
//! functions it changed and whether anything is conflicted. This command:
//!
//! 1. Runs one `git status --porcelain=v1 -z` (staged and unstaged together).
//! 2. Reads every `HEAD` blob it needs with one `git cat-file --batch`.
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

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::parse::parse_entities;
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
            FileState::Untracked => "untracked",
            FileState::Conflicted => "conflicted",
        }
    }

    /// ANSI color of the state letter.
    fn color(self) -> &'static str {
        match self {
            FileState::Added => "32",
            FileState::Modified | FileState::Renamed => "33",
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
    /// The path in `HEAD`, for renames.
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
    let top =
        git_text(&cwd, &["rev-parse", "--show-toplevel"]).context("not inside a git repository")?;
    let status = collect(Path::new(top.trim()))?;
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

/// One raw `git status --porcelain=v1 -z` entry.
struct Entry {
    xy: [u8; 2],
    path: String,
    from: Option<String>,
}

fn parse_porcelain(raw: &[u8]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut fields = raw.split(|&b| b == 0).filter(|f| !f.is_empty());
    while let Some(f) = fields.next() {
        if f.len() < 4 || f[2] != b' ' {
            continue;
        }
        let xy = [f[0], f[1]];
        let path = String::from_utf8_lossy(&f[3..]).into_owned();
        let from = if matches!(xy[0], b'R' | b'C') {
            fields
                .next()
                .map(|o| String::from_utf8_lossy(o).into_owned())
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
    let wanted: Vec<&str> = if head.is_some() {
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
            path: e.path.clone(),
            from: e.from.clone(),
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
        let current = read_worktree(&top.join(&e.path));
        if is_unmerged(e.xy) {
            fs.state = FileState::Conflicted;
            if let Some(text) = current.as_deref().and_then(|b| std::str::from_utf8(b).ok()) {
                let (n, names) = conflicted_entities(&e.path, text);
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
            _ if e.from.is_some() => FileState::Renamed,
            _ => FileState::Modified,
        };
        if fs.state != FileState::Deleted {
            fs.entities = entity_changes(&e.path, base, current.as_deref(), None)
                .into_iter()
                .filter_map(|c| {
                    let name = c.name?;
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
        Ok(m) if m.file_type().is_symlink() => std::fs::read_link(path)
            .ok()
            .map(|t| t.to_string_lossy().into_owned().into_bytes()),
        Ok(m) if m.is_dir() => Some(b"\0(directory)".to_vec()),
        Ok(_) => std::fs::read(path).ok(),
    }
}

/// `HEAD:<path>` for every path, from one `git cat-file --batch`. Paths that
/// git can't name on one line, or that `HEAD` lacks, map to `None`.
fn head_blobs(
    top: &Path,
    paths: &[&str],
) -> Result<std::collections::HashMap<String, Option<Vec<u8>>>> {
    let mut map = std::collections::HashMap::new();
    let asked: Vec<&str> = paths
        .iter()
        .copied()
        .filter(|p| !p.contains('\n'))
        .collect();
    for p in paths {
        map.insert((*p).to_string(), None);
    }
    if asked.is_empty() {
        return Ok(map);
    }
    let mut input = Vec::new();
    for p in &asked {
        input.extend_from_slice(b"HEAD:");
        input.extend_from_slice(p.as_bytes());
        input.push(b'\n');
    }
    let out = git_bytes(top, &["cat-file", "--batch"], Some(input))?;
    let mut rest = &out[..];
    for p in &asked {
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
        // Submodules and trees are not text: mark them so they never compare
        // equal to the worktree and fall back to a file-level change.
        let blob = if header.contains(" blob ") {
            blob
        } else {
            b"\0(not a blob)".to_vec()
        };
        map.insert((*p).to_string(), Some(blob));
    }
    Ok(map)
}

// ---------------------------------------------------------------------------
// Conflicts.

/// A conflict-marker line of any marker size (at least 7 characters).
fn marker(line: &str, ch: char) -> bool {
    let n = line.chars().take_while(|&c| c == ch).count();
    n >= 7
        && line[n..]
            .chars()
            .next()
            .map_or(true, |c| c == ' ' || c == '\r' || c == '\n')
}

/// One side of a file with conflict markers: the text with only that
/// side's lines, and the byte range each conflict block occupies in it.
#[derive(Debug, Default)]
struct Projection {
    text: String,
    blocks: Vec<(usize, usize)>,
}

/// The ours and theirs projections of a file with conflict markers.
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
    for line in text.split_inclusive('\n') {
        match at {
            At::Out if marker(line, '<') => {
                at = At::Ours;
                os = ours.text.len();
                ts = theirs.text.len();
            }
            At::Ours if marker(line, '|') => at = At::Base,
            At::Ours | At::Base if marker(line, '=') => at = At::Theirs,
            At::Theirs if marker(line, '>') => {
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
                        .any(|o| o.name == ent.name && o.kind == Some(ent.kind))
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
                        name: ent.name.clone(),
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
        let mut line = format!(
            "{} {}",
            paint(f.state.color(), &f.state.letter().to_string()),
            f.path
        );
        if let Some(from) = &f.from {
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
            let used = 3
                + f.path.chars().count()
                + f.from.as_ref().map_or(0, |from| 4 + from.chars().count());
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
        assert_eq!(e[0].path, "new.ts");
        assert_eq!(e[0].from.as_deref(), Some("old.ts"));
        assert_eq!(&e[1].xy, b" M");
        assert_eq!(&e[2].xy, b"??");
        assert!(is_unmerged(e[3].xy));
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
        assert!(marker("<<<<<<< HEAD\n", '<'));
        assert!(marker("=======\n", '='));
        assert!(!marker("<<<<<< x\n", '<'));
        assert!(!marker("=======x\n", '='));
    }
}
