//! `yonk blame <path>::<entity>`: the commits that changed one function.
//! Bead yonk-5ns.13.
//!
//! Before editing, agents ask who changed this and why. `git log -L` needs
//! a regex and prints full diffs; Yonk knows the entity's exact range:
//!
//! 1. One streaming `git log --follow` for the file, newest first, with
//!    each commit's paths (so file renames are followed) and parents; a
//!    merge is diffed against its first parent.
//! 2. One long-lived `git cat-file --batch` serves the file at each commit
//!    and at its first parent; versions are cached by blob id, so a version
//!    is parsed once even though it is both a commit's file and the next
//!    commit's parent file.
//! 3. [`match_entities_with`] pairs the entity across parent and commit, so
//!    a rename within the file is followed: from then on the old name is
//!    tracked. A commit counts when the entity's text (or name) changed.
//! 4. The walk stops as soon as `--limit` commits are found, or at the commit
//!    that added the entity.
//!
//! Output is one line per commit: `sha date author subject`, plus the
//! commit's `Bead:` line and a note for renames and the adding commit.
//! A merge commit counts only when the entity at the merge differs from its
//! version in every parent, that is, when the merge (usually a conflict
//! resolution) changed it beyond what either side brought in; otherwise the
//! commits it brings in are listed instead.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio};
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::Target;
use yonk_core::matching::{match_entities_with, Change, MatchOptions, Sources};
use yonk_core::parse::parse_entities;
use yonk_core::{Entity, EntityKind, Language};

#[derive(Args, Debug)]
pub struct BlameArgs {
    /// `<path>::<entity>`, e.g. `src/a.ts::foo` or `app.py::Cart.total`.
    pub target: String,
    /// Show at most this many commits.
    #[arg(long, default_value_t = 5)]
    pub limit: usize,
    /// Print the result as JSON.
    #[arg(long)]
    pub json: bool,
}

/// How a commit touched the entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Touch {
    Modified,
    /// Renamed from this name (the body may have changed too).
    Renamed(String),
    /// The commit that added the entity; the walk stops here.
    Added,
    /// The parent version could not be parsed and does not contain the
    /// entity's text verbatim, so the commit probably changed it.
    Unparsed,
    /// A merge whose version of the entity matches none of its parents':
    /// changed while resolving the merge.
    Merge,
}

impl Touch {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Touch::Modified => "modified",
            Touch::Renamed(_) => "renamed",
            Touch::Added => "added",
            Touch::Unparsed => "changed",
            Touch::Merge => "merge",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Hit {
    pub(crate) sha: String,
    date: String,
    author: String,
    subject: String,
    bead: Option<String>,
    /// File path at this commit.
    pub(crate) path: String,
    /// Entity name at this commit.
    pub(crate) entity: String,
    pub(crate) touch: Touch,
}

pub fn run(args: BlameArgs) -> Result<ExitCode> {
    let out = output(&args)?;
    // A closed pipe (`yonk blame ... | head -1`) is not an error.
    let _ = writeln!(std::io::stdout().lock(), "{out}");
    Ok(ExitCode::SUCCESS)
}

/// What `yonk blame` prints, without the final newline (shared with the
/// MCP `yonk_blame` tool).
pub(crate) fn output(args: &BlameArgs) -> Result<String> {
    let target = Target::parse(&args.target)?;
    let Some(symbol) = target.symbol.clone() else {
        bail!("expected <path>::<entity>, got {:?}", args.target);
    };
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top =
        git_text(&cwd, &["rev-parse", "--show-toplevel"]).context("not inside a git repository")?;
    let top = Path::new(top.trim());
    let path = repo_relative(&cwd, top, &target.path);
    let hits = walk(top, "HEAD", &path, &symbol, args.limit)?;

    let mut out = String::new();
    if args.json {
        out = crate::json_out::stamp("blame", to_json(&path, &symbol, &hits)).to_string();
    } else if hits.is_empty() {
        out = format!("no commits found for {path}::{symbol}");
    } else {
        for h in &hits {
            out.push_str(&render(h, &symbol));
            out.push('\n');
        }
    }
    Ok(out.trim_end().to_string())
}

fn render(h: &Hit, asked: &str) -> String {
    let mut line = format!(
        "{} {} {} {}",
        h.sha.get(..7).unwrap_or(&h.sha),
        h.date,
        h.author,
        h.subject
    );
    if let Some(b) = &h.bead {
        line.push_str(&format!(" (Bead: {b})"));
    }
    match &h.touch {
        Touch::Renamed(from) => line.push_str(&format!(" [renamed {from} -> {}]", h.entity)),
        Touch::Added => line.push_str(&format!(" [added {}]", h.entity)),
        Touch::Unparsed => line.push_str(" [unparsed parent]"),
        Touch::Merge => line.push_str(" [changed in merge]"),
        Touch::Modified if h.entity != asked => line.push_str(&format!(" [as {}]", h.entity)),
        Touch::Modified => {}
    }
    line
}

fn to_json(path: &str, symbol: &str, hits: &[Hit]) -> Value {
    let commits: Vec<Value> = hits
        .iter()
        .map(|h| {
            let mut v = json!({
                "sha": h.sha,
                "date": h.date,
                "author": h.author,
                "subject": h.subject,
                "bead": h.bead,
                "change": h.touch.name(),
                "entity": h.entity,
                "path": h.path,
            });
            if let Touch::Renamed(from) = &h.touch {
                v["from"] = json!(from);
            }
            v
        })
        .collect();
    json!({
        "version": 1,
        "path": path,
        "entity": symbol,
        "commits": commits,
    })
}

/// A path that exists relative to the current directory is made relative to
/// the repo root; anything else is taken as repo-relative already.
pub(crate) fn repo_relative(cwd: &Path, top: &Path, path: &str) -> String {
    let abs = cwd.join(path);
    if let (Ok(abs), Ok(top)) = (abs.canonicalize(), top.canonicalize()) {
        if let Ok(rel) = abs.strip_prefix(&top) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            if !rel.is_empty() {
                return rel;
            }
        }
    }
    path.to_string()
}

// ---------------------------------------------------------------------------
// The walk.

/// One version of the file, parsed once. `entities` is `None` when it does
/// not parse.
struct Version {
    src: String,
    entities: Option<Vec<Entity>>,
}

/// Index of the entity called `name` (not interstitial).
fn find(ents: &[Entity], name: &str) -> Option<usize> {
    ents.iter()
        .position(|e| e.kind != EntityKind::Interstitial && e.name == name)
}

/// The commit a revision range ends at: `B` for `A..B` or `A...B` (`HEAD`
/// when empty), else the revision itself.
fn range_tip(rev: &str) -> &str {
    let tip = match rev.rfind("..") {
        Some(i) => rev[i + 2..].trim_start_matches('.'),
        None => rev,
    };
    if tip.is_empty() {
        "HEAD"
    } else {
        tip
    }
}

/// The commits in `rev` (a revision or a range, as `git log` takes it) that
/// changed entity `symbol` of `path`, newest first, at most `limit`;
/// follows file and entity renames. Shared with `yonk log -- path::entity`.
pub(crate) fn walk(
    top: &Path,
    rev: &str,
    path: &str,
    symbol: &str,
    limit: usize,
) -> Result<Vec<Hit>> {
    if rev.starts_with('-') {
        bail!("invalid revision `{rev}`");
    }
    let tip = range_tip(rev);
    let lang = Language::from_path(Path::new(path)).with_context(|| {
        format!("{path}: not a language yonk parses into entities, try `git log -L`")
    })?;
    let opts = MatchOptions::for_language(lang);
    let mut store = BlobStore::new(top, lang)?;

    let head = store
        .get(&format!("{tip}:{path}"))?
        .with_context(|| format!("{path} is not in {tip}"))?;
    let Some(ents) = head.entities.as_ref() else {
        bail!("{path} does not parse at {tip}");
    };
    if find(ents, symbol).is_none() {
        bail!("no entity {symbol:?} in {path} at {tip}");
    }

    let mut log = LogStream::new(top, rev, path)?;
    let mut name = symbol.to_string();
    let mut hits = Vec::new();
    while hits.len() < limit {
        let Some(c) = log.next_commit()? else { break };
        let Some(cur) = store.get(&format!("{}:{}", c.sha, c.path))? else {
            break; // the file is deleted here: the entity's history ends
        };
        let Some(cur_ents) = cur.entities.as_ref() else {
            continue; // can't locate the entity here; keep the name
        };
        let Some(idx) = find(cur_ents, &name) else {
            break; // the entity is not in this version: history ends
        };
        let span = cur_ents[idx].span.clone();
        let text = cur.src.get(span).unwrap_or_default();
        let current = Current {
            idx,
            text,
            ents: cur_ents,
            src: &cur.src,
        };
        let (touch, renamed_from) = if c.parents.len() > 1 {
            merge_touch(&mut store, &c, &current, &opts)?
        } else {
            let parent = store.get(&format!("{}^:{}", c.sha, c.old_path))?;
            let t = touch_since(parent.as_deref(), &current, &opts);
            let from = match &t {
                Some(Touch::Renamed(from)) => Some(from.clone()),
                _ => None,
            };
            (t, from)
        };
        let Some(touch) = touch else { continue };
        let stop = touch == Touch::Added;
        let next_name = renamed_from;
        hits.push(Hit {
            sha: c.sha,
            date: c.date,
            author: c.author,
            subject: c.subject,
            bead: c.bead,
            path: c.path,
            entity: name.clone(),
            touch,
        });
        if let Some(n) = next_name {
            name = n;
        }
        if stop {
            break;
        }
    }
    log.stop();
    store.stop();
    Ok(hits)
}

/// The entity in the version being looked at.
struct Current<'a> {
    idx: usize,
    text: &'a str,
    ents: &'a [Entity],
    src: &'a str,
}

/// How a commit changed the entity, compared with one parent version
/// (`None`: the file is absent there). `None` when unchanged.
fn touch_since(parent: Option<&Version>, cur: &Current, opts: &MatchOptions) -> Option<Touch> {
    match parent {
        None => Some(Touch::Added),
        Some(Version {
            src,
            entities: None,
        }) => (!src.contains(cur.text)).then_some(Touch::Unparsed),
        Some(Version {
            src,
            entities: Some(pents),
        }) => {
            let sources = Sources {
                base: src,
                ours: cur.src,
                theirs: cur.src,
            };
            let changes = match_entities_with(pents, cur.ents, cur.ents, sources, opts);
            let m = changes.iter().find(|m| m.ours.index == Some(cur.idx))?;
            match &m.ours.change {
                Change::Unchanged | Change::Moved | Change::Absent => None,
                Change::Modified => Some(Touch::Modified),
                Change::Renamed { from } => Some(Touch::Renamed(from.clone())),
                Change::Added | Change::Deleted => Some(Touch::Added),
            }
        }
    }
}

/// A merge touched the entity only when it differs from every parent's
/// version: then the merge itself (a conflict resolution, or a combination
/// of both sides' edits) made the change. Added when no parent has it.
/// Also returns the entity's name in the first parent, when renamed there,
/// so the walk keeps following it.
fn merge_touch(
    store: &mut BlobStore,
    c: &Commit,
    cur: &Current,
    opts: &MatchOptions,
) -> Result<(Option<Touch>, Option<String>)> {
    let mut touches = Vec::with_capacity(c.parents.len());
    for (i, parent) in c.parents.iter().enumerate() {
        // `old_path` is the file's path in the first parent (the merge is
        // diffed against it); other parents are tried at the merge's path,
        // then at the first parent's.
        let paths = if i == 0 {
            vec![&c.old_path]
        } else {
            vec![&c.path, &c.old_path]
        };
        let mut version = None;
        for path in paths {
            version = store.get(&format!("{parent}:{path}"))?;
            if version.is_some() {
                break;
            }
        }
        match touch_since(version.as_deref(), cur, opts) {
            None => return Ok((None, None)), // as in this parent: not the merge's change
            Some(t) => touches.push(t),
        }
    }
    let renamed_from = match touches.first() {
        Some(Touch::Renamed(from)) => Some(from.clone()),
        _ => None,
    };
    let touch = if touches.iter().all(|t| *t == Touch::Added) {
        Touch::Added
    } else {
        Touch::Merge
    };
    Ok((Some(touch), renamed_from))
}

// ---------------------------------------------------------------------------
// Git plumbing.

/// One commit of `git log --follow` for the file.
struct Commit {
    sha: String,
    date: String,
    author: String,
    subject: String,
    bead: Option<String>,
    /// Parent commit ids; more than one for a merge.
    parents: Vec<String>,
    /// The file's path at this commit.
    path: String,
    /// The file's path at the (first) parent (differs when this commit
    /// renamed it).
    old_path: String,
}

/// A streaming `git log`, read one commit at a time so the walk can stop
/// early without waiting for the whole history.
struct LogStream {
    child: Child,
    out: BufReader<ChildStdout>,
}

impl LogStream {
    fn new(top: &Path, rev: &str, path: &str) -> Result<Self> {
        let mut child = git_cmd(top)
            .args([
                "log",
                "--follow",
                // Merges too, diffed against their first parent: without a
                // diff `--follow` drops them.
                "--diff-merges=first-parent",
                "-z",
                "--name-status",
                "--format=%x1e%H%x00%P%x00%as%x00%an%x00%s%x00%b",
                rev,
                "--",
                path,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("running git log")?;
        let out = child.stdout.take().context("git log has no stdout")?;
        let mut out = BufReader::new(out);
        // Skip everything before the first record separator.
        let mut skip = Vec::new();
        out.read_until(0x1e, &mut skip).context("reading git log")?;
        Ok(LogStream { child, out })
    }

    fn next_commit(&mut self) -> Result<Option<Commit>> {
        loop {
            let mut rec = Vec::new();
            let n = self
                .out
                .read_until(0x1e, &mut rec)
                .context("reading git log")?;
            if n == 0 {
                return Ok(None);
            }
            if rec.last() == Some(&0x1e) {
                rec.pop();
            }
            if let Some(c) = parse_record(&rec) {
                return Ok(Some(c));
            }
        }
    }

    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `H\0parents\0date\0author\0subject\0body\0\nSTATUS\0path\0[path\0]`.
fn parse_record(rec: &[u8]) -> Option<Commit> {
    let fields: Vec<String> = rec
        .split(|&b| b == 0)
        .map(|f| String::from_utf8_lossy(f).into_owned())
        .collect();
    if fields.len() < 8 {
        return None;
    }
    let status = fields[6].trim();
    let (old_path, path) = if status.starts_with('R') || status.starts_with('C') {
        (fields[7].clone(), fields.get(8)?.clone())
    } else {
        (fields[7].clone(), fields[7].clone())
    };
    if path.is_empty() {
        return None;
    }
    Some(Commit {
        sha: fields[0].clone(),
        parents: fields[1].split_whitespace().map(str::to_string).collect(),
        date: fields[2].clone(),
        author: fields[3].clone(),
        subject: fields[4].clone(),
        bead: bead_line(&fields[5]),
        path,
        old_path,
    })
}

/// The value of the commit body's first `Bead:` line.
pub(crate) fn bead_line(body: &str) -> Option<String> {
    body.lines()
        .filter_map(|l| l.trim().strip_prefix("Bead:"))
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty())
}

/// File versions from one long-lived `git cat-file --batch`, parsed once
/// per blob id.
struct BlobStore {
    child: Child,
    input: ChildStdin,
    out: BufReader<ChildStdout>,
    lang: Language,
    parsed: HashMap<String, Rc<Version>>,
}

impl BlobStore {
    fn new(top: &Path, lang: Language) -> Result<Self> {
        let mut child = git_cmd(top)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("running git cat-file")?;
        let input = child.stdin.take().context("git cat-file has no stdin")?;
        let out = BufReader::new(child.stdout.take().context("git cat-file has no stdout")?);
        Ok(BlobStore {
            child,
            input,
            out,
            lang,
            parsed: HashMap::new(),
        })
    }

    /// The parsed file named by `rev:path`, or `None` when it doesn't exist
    /// (or is not a blob).
    fn get(&mut self, spec: &str) -> Result<Option<Rc<Version>>> {
        if spec.contains('\n') {
            return Ok(None);
        }
        writeln!(self.input, "{spec}").context("writing to git cat-file")?;
        self.input.flush().context("writing to git cat-file")?;
        let mut header = String::new();
        self.out
            .read_line(&mut header)
            .context("reading git cat-file")?;
        let parts: Vec<&str> = header.split_whitespace().collect();
        if parts.len() != 3 {
            return Ok(None); // `<spec> missing` / `ambiguous`
        }
        let size: usize = parts[2]
            .parse()
            .context("unexpected output from git cat-file")?;
        let mut body = vec![0; size + 1];
        self.out
            .read_exact(&mut body)
            .context("reading git cat-file")?;
        body.pop();
        if parts[1] != "blob" {
            return Ok(None);
        }
        let oid = parts[0].to_string();
        if let Some(v) = self.parsed.get(&oid) {
            return Ok(Some(Rc::clone(v)));
        }
        let src = String::from_utf8_lossy(&body).into_owned();
        let entities = parse_entities(self.lang, &src).ok();
        let v = Rc::new(Version { src, entities });
        self.parsed.insert(oid, Rc::clone(&v));
        Ok(Some(v))
    }

    fn stop(mut self) {
        drop(self.input);
        let _ = self.child.wait();
    }
}

fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(dir)
        .env("LC_ALL", "C")
        .env("GIT_OPTIONAL_LOCKS", "0");
    c
}

fn git_text(dir: &Path, args: &[&str]) -> Result<String> {
    let out = git_cmd(dir).args(args).output().context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_parses_plain_and_renamed_commits() {
        let rec = b"abc\x00p1\x002026-12-12\x00Ann\x00fix foo\x00body\nBead: yonk-1\n\x00\nM\x00src/a.ts\x00";
        let c = parse_record(rec).unwrap();
        assert_eq!(c.sha, "abc");
        assert_eq!(c.bead.as_deref(), Some("yonk-1"));
        assert_eq!(c.parents, ["p1"]);
        assert_eq!(
            (c.old_path.as_str(), c.path.as_str()),
            ("src/a.ts", "src/a.ts")
        );

        let rec = b"def\x00p1 p2\x002026-12-12\x00Bo\x00move\x00\x00\nR090\x00old.ts\x00new.ts\x00";
        let c = parse_record(rec).unwrap();
        assert_eq!(c.parents, ["p1", "p2"]);
        assert_eq!(c.bead, None);
        assert_eq!((c.old_path.as_str(), c.path.as_str()), ("old.ts", "new.ts"));
    }

    #[test]
    fn range_tip_is_the_end_of_the_range() {
        for (rev, tip) in [
            ("HEAD", "HEAD"),
            ("main", "main"),
            ("main..feature", "feature"),
            ("main...feature", "feature"),
            ("main..", "HEAD"),
            ("main...", "HEAD"),
        ] {
            assert_eq!(range_tip(rev), tip, "{rev}");
        }
    }

    #[test]
    fn bead_line_skips_empty_values() {
        assert_eq!(
            bead_line("x\nBead:\nBead: yonk-2\n").as_deref(),
            Some("yonk-2")
        );
        assert_eq!(bead_line("no trailer"), None);
    }
}
