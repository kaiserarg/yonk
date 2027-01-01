//! `yonk blame <path>::<entity>`: the commits that changed one function.
//! Bead yonk-5ns.13.
//!
//! Before editing, agents ask who changed this and why. `git log -L` needs
//! a regex and prints full diffs; Yonk knows the entity's exact range:
//!
//! 1. A streaming `git log --follow --first-parent` for the file, newest
//!    first, with each commit's paths (so file renames are followed) and
//!    parents; a merge is diffed against its first parent.
//! 2. One long-lived `git cat-file --batch` serves the file at each commit
//!    and at its parents; versions are cached by blob id, so a version
//!    is parsed once even though it is both a commit's file and the next
//!    commit's parent file.
//! 3. [`match_entities_with`] pairs the entity across parent and commit, so
//!    a rename within the file is followed: from then on the old name is
//!    tracked. A commit counts when the entity's text (or name) changed.
//! 4. At a merge the walk goes where the entity came from: on along the first
//!    parent that has the same text, with a `git log` of its own when that is
//!    not the merge's first parent. An edit the merge discarded is thus never
//!    named. When the text matches no parent's, the merge (usually a conflict
//!    resolution) changed it: it is listed, and every parent that has the
//!    entity is followed, each under the entity's name there. A parent that
//!    has the file under another name (only one side renamed it) is found with
//!    a rename-detecting diff against that parent.
//! 5. The walk stops as soon as `--limit` commits are found, or when every
//!    branch it follows has reached the commit that added the entity.
//!
//! Output is one line per commit: `sha date author subject`, plus the
//! commit's `Bead:` line and a note for renames and the adding commit.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio};
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::Target;
use yonk_core::matching::{match_entities_with, Change, MatchOptions, Sources};
use yonk_core::parse::{names_key, parse_entities, shown_name};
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
    /// The commit that added the entity; its history ends here.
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

/// The commit a revision range starts after and the one it ends at: `A` and
/// `B` for `A..B` or `A...B` (`HEAD` when empty), else no start and the
/// revision itself. What `B` has and `A` lacks is the same for both.
fn split_range(rev: &str) -> (Option<&str>, &str) {
    fn or_head(r: &str) -> &str {
        if r.is_empty() {
            "HEAD"
        } else {
            r
        }
    }
    match rev.rfind("..") {
        Some(i) => (
            Some(or_head(rev[..i].trim_end_matches('.'))),
            or_head(&rev[i + 2..]),
        ),
        None => (None, or_head(rev)),
    }
}

/// One branch of history being followed: the commits of `log` not looked at
/// yet, the newest of them read already, and the entity's name there.
struct Track {
    log: LogStream,
    name: String,
    pending: Commit,
}

impl Track {
    /// Follows `name` in `path` from commit `tip` on; `None` when no commit
    /// touched the file.
    fn open(
        top: &Path,
        tip: &str,
        exclude: Option<&str>,
        path: &str,
        name: &str,
    ) -> Result<Option<Track>> {
        let mut log = LogStream::new(top, tip, exclude, path)?;
        Ok(log.next_commit()?.map(|pending| Track {
            log,
            name: name.to_string(),
            pending,
        }))
    }
}

/// The track with the newest commit. Commits made within the same second
/// (agents and scripts do that) are told apart by ancestry, so that no
/// commit is listed before its descendant.
fn newest(top: &Path, tracks: &[Track]) -> Result<Option<usize>> {
    let Some(time) = tracks.iter().map(|t| t.pending.time).max() else {
        return Ok(None);
    };
    let mut best: Option<usize> = None;
    for (i, t) in tracks.iter().enumerate() {
        if t.pending.time != time {
            continue;
        }
        best = match best {
            Some(b) if !is_ancestor(top, &tracks[b].pending.sha, &t.pending.sha)? => Some(b),
            _ => Some(i),
        };
    }
    Ok(best)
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
    let (start, tip) = split_range(rev);
    // Either would be an option to `git log`.
    if rev.starts_with('-') || tip.starts_with('-') {
        bail!("invalid revision `{rev}`");
    }
    let exclude = start.map(|s| format!("^{s}"));
    let exclude = exclude.as_deref();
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
    // A TS/JS member may be asked for as the source spells it: `C['k']`.
    let named = |e: &&Entity| e.kind == EntityKind::Method && names_key(path, &e.name, symbol);
    let key = match find(ents, symbol) {
        Some(_) => None,
        None => ents.iter().find(named).map(|e| e.name.clone()),
    };
    let symbol = key.as_deref().unwrap_or(symbol);
    if find(ents, symbol).is_none() {
        bail!("no entity {symbol:?} in {path} at {tip}");
    }

    let mut hits = Vec::new();
    if limit == 0 {
        store.stop();
        return Ok(hits);
    }
    let mut tracks = Vec::new();
    tracks.extend(Track::open(top, tip, exclude, path, symbol)?);
    let mut seen = HashSet::new();
    while hits.len() < limit {
        let Some(i) = newest(top, &tracks)? else {
            break;
        };
        let Track {
            mut log,
            name,
            pending: c,
        } = tracks.swap_remove(i);
        // From here on, `continue` ends this track only.
        if !seen.insert(c.sha.clone()) {
            continue; // another track came through here
        }
        let Some(cur) = store.get(&format!("{}:{}", c.sha, c.path))? else {
            continue; // the file is deleted here
        };
        // Where the entity's history goes on: (parent index, path, name).
        let mut next: Vec<(usize, String, String)> = Vec::new();
        if let Some(cur_ents) = cur.entities.as_ref() {
            let Some(idx) = find(cur_ents, &name) else {
                continue; // the entity is not in this version
            };
            let current = Current {
                idx,
                text: cur.src.get(cur_ents[idx].span.clone()).unwrap_or_default(),
                ents: cur_ents,
                src: &cur.src,
            };
            let mut touches = Vec::with_capacity(c.parents.len());
            for i in 0..c.parents.len() {
                let (parent_path, version) = parent_version(top, &mut store, &c, i)?;
                let Some(touch) = touch_since(version.as_deref(), &current, &opts) else {
                    // As in this parent: not this commit's change.
                    touches.clear();
                    next = vec![(i, parent_path, name.clone())];
                    break;
                };
                match &touch {
                    Touch::Added => {}
                    Touch::Renamed(from) => next.push((i, parent_path, from.clone())),
                    _ => next.push((i, parent_path, name.clone())),
                }
                touches.push(touch);
            }
            let touch = if next.is_empty() {
                Some(Touch::Added)
            } else if touches.len() > 1 {
                Some(Touch::Merge)
            } else {
                touches.pop()
            };
            if let Some(touch) = touch {
                let touch = match touch {
                    Touch::Renamed(from) => Touch::Renamed(shown_name(&c.path, &from).into_owned()),
                    other => other,
                };
                hits.push(Hit {
                    sha: c.sha.clone(),
                    date: c.date.clone(),
                    author: c.author.clone(),
                    subject: c.subject.clone(),
                    bead: c.bead.clone(),
                    path: c.path.clone(),
                    entity: shown_name(&c.path, &name).into_owned(),
                    touch,
                });
                if hits.len() >= limit {
                    break;
                }
            }
        } else {
            // Can't locate the entity here: keep the name, on every side.
            for i in 0..c.parents.len() {
                let (parent_path, _) = parent_version(top, &mut store, &c, i)?;
                next.push((i, parent_path, name.clone()));
            }
        }
        let mut first = None;
        for (i, path, name) in next {
            if i > 0 {
                tracks.extend(Track::open(top, &c.parents[i], exclude, &path, &name)?);
            } else if let Some(pending) = log.next_commit()? {
                first = Some((name, pending));
            }
        }
        if let Some((name, pending)) = first {
            tracks.push(Track { log, name, pending });
        }
    }
    store.stop();
    Ok(hits)
}

/// The file at the commit's parent `i`, with its path there. The commit is
/// diffed against its first parent, which gives the path in that one; other
/// parents are tried at the commit's path, then at the first parent's, then
/// (it takes a process) at the path git says the commit's file was renamed from.
fn parent_version(
    top: &Path,
    store: &mut BlobStore,
    c: &Commit,
    i: usize,
) -> Result<(String, Option<Rc<Version>>)> {
    let parent = &c.parents[i];
    if i > 0 && c.path != c.old_path {
        if let Some(v) = store.get(&format!("{parent}:{}", c.path))? {
            return Ok((c.path.clone(), Some(v)));
        }
    }
    let version = store.get(&format!("{parent}:{}", c.old_path))?;
    if i > 0 && version.is_none() {
        if let Some(path) = renamed_from(top, parent, &c.sha, &c.path) {
            if let Some(v) = store.get(&format!("{parent}:{path}"))? {
                return Ok((path, Some(v)));
            }
        }
    }
    Ok((c.old_path.clone(), version))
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

// ---------------------------------------------------------------------------
// Git plumbing.

/// One commit of `git log --follow` for the file.
struct Commit {
    sha: String,
    /// Commit time, in seconds.
    time: i64,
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
    /// The commits of `tip` that touched `path`, along first parents, without
    /// those of `exclude` (`^<rev>`).
    fn new(top: &Path, tip: &str, exclude: Option<&str>, path: &str) -> Result<Self> {
        let mut child = git_cmd(top)
            .args([
                "log",
                "--follow",
                "--first-parent",
                // Prints text before signed commits.
                "--no-show-signature",
                // Merges too, diffed against their first parent: without a
                // diff `--follow` drops them.
                "--diff-merges=first-parent",
                "-z",
                "--name-status",
                "--format=%x1e%H%x00%P%x00%ct%x00%as%x00%an%x00%s%x00%b",
                tip,
            ])
            .args(exclude)
            .args(["--", path])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("running git log")?;
        let out = child.stdout.take().context("git log has no stdout")?;
        Ok(LogStream {
            child,
            out: BufReader::new(out),
        })
    }

    fn next_commit(&mut self) -> Result<Option<Commit>> {
        read_commit(&mut self.out).context("reading git log")
    }
}

/// The walk usually stops before the end of the log.
impl Drop for LogStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The bytes up to the next NUL, which is dropped; `None` when the input
/// ends before one.
fn read_field(input: &mut impl BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let mut field = Vec::new();
    input.read_until(0, &mut field)?;
    Ok((field.pop() == Some(0)).then_some(field))
}

/// Whether the input is at the start of a record, or at its end.
fn at_record_end(input: &mut impl BufRead) -> std::io::Result<bool> {
    Ok(matches!(input.fill_buf()?.first(), None | Some(0x1e)))
}

/// The next commit that has a path: `\x1eH\0parents\0time\0date\0author\0`
/// `subject\0body\0\nSTATUS\0path\0[path\0]`. Fields are read by NUL, which
/// none can contain; a message or a path may well contain `\x1e`. `None` at
/// the end of the input, also when that cuts a record.
fn read_commit(input: &mut impl BufRead) -> std::io::Result<Option<Commit>> {
    loop {
        let mut fields: [String; 7] = Default::default();
        for f in &mut fields {
            let Some(bytes) = read_field(input)? else {
                return Ok(None);
            };
            *f = String::from_utf8_lossy(&bytes).into_owned();
        }
        // One path per commit is what `--follow` prints; the first counts.
        let mut paths: Option<(String, String)> = None;
        while !at_record_end(input)? {
            let (Some(status), Some(old)) = (read_field(input)?, read_field(input)?) else {
                return Ok(None);
            };
            let old = String::from_utf8_lossy(&old).into_owned();
            let new = if matches!(status.trim_ascii().first(), Some(b'R' | b'C')) {
                let Some(new) = read_field(input)? else {
                    return Ok(None);
                };
                String::from_utf8_lossy(&new).into_owned()
            } else {
                old.clone()
            };
            paths.get_or_insert((old, new));
        }
        let Some((old_path, path)) = paths.filter(|(_, new)| !new.is_empty()) else {
            continue;
        };
        let [sha, parents, time, date, author, subject, body] = fields;
        return Ok(Some(Commit {
            sha: sha.strip_prefix('\x1e').unwrap_or(&sha).to_string(),
            time: time.parse().unwrap_or(0),
            parents: parents.split_whitespace().map(str::to_string).collect(),
            date,
            author,
            subject,
            bead: bead_line(&body),
            path,
            old_path,
        }));
    }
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
        // `<oid> <type> <size>`, else `<spec> missing` or `ambiguous`, which
        // has three words too when the path has a space. A spec's first word
        // is no object id: the revision in it ends in a `:`.
        if parts.len() != 3 || !parts[0].bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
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

fn is_ancestor(top: &Path, a: &str, b: &str) -> Result<bool> {
    let status = git_cmd(top)
        .args(["merge-base", "--is-ancestor", a, b])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("running git merge-base")?;
    Ok(status.success())
}

/// The path in `parent` of the file that is `path` in `commit`, when git sees
/// a rename between the two; `None` also when git fails. The whole trees are
/// compared: a pathspec would hide the rename's source. Copies don't count,
/// since the file they were made from is still there.
fn renamed_from(top: &Path, parent: &str, commit: &str, path: &str) -> Option<String> {
    let args = [
        "diff-tree",
        "-r",
        "-z",
        "-M",
        "--diff-filter=R",
        "--name-status",
        parent,
        commit,
    ];
    let out = git_text(top, &args).ok()?;
    // `R<score>\0old\0new\0`, repeated.
    let mut fields = out.split('\0');
    loop {
        let (_status, old, new) = (fields.next()?, fields.next()?, fields.next()?);
        if new == path {
            return Some(old.to_string());
        }
    }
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
        let log = b"\x1eabc\x00p1\x001700000000\x002026-12-12\x00Ann\x00fix foo\x00body\nBead: yonk-1\n\x00\nM\x00src/a.ts\x00\
            \x1eno-paths\x00abc\x001\x002026-12-12\x00Ann\x00empty\x00\x00\
            \x1edef\x00p1 p2\x00x\x002026-12-12\x00Bo\x00a\x1emove\x00\x00\nR090\x00old.ts\x00\x1enew.ts\x00M\x00other.ts\x00\
            \x1ecut\x00p1\x001\x002026-12-12\x00Bo\x00cut\x00\x00\nM\x00src/a";
        let mut input = &log[..];
        let c = read_commit(&mut input).unwrap().unwrap();
        assert_eq!(c.sha, "abc");
        assert_eq!(c.time, 1_700_000_000);
        assert_eq!(c.bead.as_deref(), Some("yonk-1"));
        assert_eq!(c.parents, ["p1"]);
        assert_eq!(
            (c.old_path.as_str(), c.path.as_str()),
            ("src/a.ts", "src/a.ts")
        );

        let c = read_commit(&mut input).unwrap().unwrap();
        assert_eq!((c.sha.as_str(), c.time), ("def", 0));
        assert_eq!(c.subject, "a\x1emove");
        assert_eq!(c.parents, ["p1", "p2"]);
        assert_eq!(c.bead, None);
        assert_eq!(
            (c.old_path.as_str(), c.path.as_str()),
            ("old.ts", "\x1enew.ts")
        );
        assert!(read_commit(&mut input).unwrap().is_none(), "a cut record");
    }

    #[test]
    fn a_range_splits_into_start_and_tip() {
        for (rev, start, tip) in [
            ("HEAD", None, "HEAD"),
            ("main", None, "main"),
            ("main..feature", Some("main"), "feature"),
            ("main...feature", Some("main"), "feature"),
            ("main..", Some("main"), "HEAD"),
            ("main...", Some("main"), "HEAD"),
            ("..feature", Some("HEAD"), "feature"),
        ] {
            assert_eq!(split_range(rev), (start, tip), "{rev}");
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

/// Generated histories against a model that knows which commit changed what.
#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// `cases` unless `PROPTEST_CASES` is set, which may also lower it.
    fn config(cases: u32) -> Config {
        let env = Config::default();
        Config {
            cases: if from_env() { env.cases } else { cases },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            max_shrink_iters: 300,
            ..env
        }
    }

    fn from_env() -> bool {
        std::env::var_os("PROPTEST_CASES").is_some()
    }

    /// Runs the property over `config.cases` cases (rounded up) in four
    /// threads, each with its own seed: nearly all the time goes to git.
    fn run_sharded<S: Strategy>(
        config: &Config,
        strategy: impl Fn() -> S + Sync,
        check: impl Fn(S::Value) + Sync,
    ) {
        const SHARDS: u32 = 4;
        std::thread::scope(|scope| {
            for i in 0..SHARDS {
                let (strategy, check) = (&strategy, &check);
                let config = Config {
                    cases: config.cases.div_ceil(SHARDS),
                    rng_seed: match config.rng_seed {
                        RngSeed::Fixed(seed) => RngSeed::Fixed(seed.wrapping_add(u64::from(i))),
                        random => random,
                    },
                    ..config.clone()
                };
                scope.spawn(move || {
                    TestRunner::new(config)
                        .run(&strategy(), |case| {
                            check(case);
                            Ok(())
                        })
                        .unwrap_or_else(|e| panic!("{e}"));
                });
            }
        });
    }

    /// How often the generator reached each shape.
    struct Reach<const N: usize>([(&'static str, AtomicU32); N]);

    impl<const N: usize> Reach<N> {
        fn new(names: [&'static str; N]) -> Self {
            Reach(names.map(|n| (n, AtomicU32::new(0))))
        }
        fn bump(&self, name: &str, when: bool) {
            let (_, n) = self.0.iter().find(|(n, _)| *n == name).expect(name);
            n.fetch_add(u32::from(when), Ordering::Relaxed);
        }
        /// Fails when a shape came up less often than its minimum. Fewer
        /// cases than the default can't be held to it.
        fn check(&self, cases: u32, default: u32, min: [u32; N]) {
            let got: Vec<(&str, u32)> = self
                .0
                .iter()
                .map(|(n, c)| (*n, c.load(Ordering::Relaxed)))
                .collect();
            println!("reached in {cases} cases: {got:?}");
            if cases >= default {
                for ((name, n), min) in got.into_iter().zip(min) {
                    assert!(n >= min, "{name}: reached {n} times, expected {min}");
                }
            }
        }
    }

    // --- the model --------------------------------------------------------

    /// One function. `id` never changes; the rest is its text.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Func {
        id: usize,
        name: String,
        token: usize,
        indent: usize,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct File {
        funcs: Vec<Func>,
        /// Blank lines between functions.
        gap: usize,
    }

    impl File {
        fn get(&self, id: usize) -> Option<&Func> {
            self.funcs.iter().find(|f| f.id == id)
        }
        fn position(&self, id: usize) -> Option<usize> {
            self.funcs.iter().position(|f| f.id == id)
        }
        /// The bodies share almost no line, so only a function's own versions
        /// are similar enough to count as a rename.
        fn render(&self, ts: bool) -> String {
            let mut out = String::new();
            for (i, f) in self.funcs.iter().enumerate() {
                if i > 0 {
                    out.push_str(&"\n".repeat(self.gap));
                }
                let (ind, id) = (" ".repeat(f.indent), f.id);
                let (open, decl, end) = if ts {
                    ("export function ", "let ", ";")
                } else {
                    ("def ", "", "")
                };
                let brace = if ts { " {" } else { ":" };
                out.push_str(&format!("{open}{}(x){brace}\n", f.name));
                for n in 0..9 {
                    out.push_str(&format!("{ind}{decl}v{id}_{n} = x + {id}{n}{end}\n"));
                }
                out.push_str(&format!("{ind}return v{id}_0 + {}{end}\n", f.token));
                if ts {
                    out.push_str("}\n");
                }
            }
            out
        }
    }

    /// What one commit does; the number picks a function.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Op {
        Edit(usize),
        /// To this position.
        Move(usize, usize),
        Rename(usize),
        Reformat(usize),
        BlankLines,
        Add,
    }

    /// How the merge settles a function both sides changed.
    #[derive(Debug, Clone, Copy)]
    enum Pick {
        Ours,
        Theirs,
        /// This side's version with a new token.
        FreshOurs,
        FreshTheirs,
    }

    #[derive(Debug, Clone, Copy)]
    enum Merge {
        ThreeWay(Pick),
        /// `-s ours`: the whole file of main, or of the side branch.
        AllOurs,
        AllTheirs,
    }

    #[derive(Debug, Clone)]
    struct Case {
        ts: bool,
        /// The file name has a space.
        space: bool,
        /// All commits have the same time.
        tied: bool,
        /// Commits (by bit) with a record separator in subject and body.
        separators: u16,
        funcs: usize,
        before: Vec<Op>,
        /// In time order; `true` is on the side branch.
        mid: Vec<(bool, Op)>,
        merge: Merge,
        after: Vec<Op>,
    }

    /// One commit; the index in the history is its time.
    #[derive(Debug, Clone)]
    struct Node {
        parents: Vec<usize>,
        file: File,
        side: bool,
        /// The op and the function it picked.
        did: Option<(Op, usize)>,
    }

    fn ops() -> impl Strategy<Value = Op> + Clone {
        prop_oneof![
            4 => (0usize..4).prop_map(Op::Edit),
            2 => (0usize..4, 0usize..4).prop_map(|(f, to)| Op::Move(f, to)),
            3 => (0usize..4).prop_map(Op::Rename),
            2 => (0usize..4).prop_map(Op::Reformat),
            1 => Just(Op::BlankLines),
            1 => Just(Op::Add),
        ]
    }

    /// 3 to 10 commits: the first, up to two, one to four on two branches,
    /// the merge, up to two.
    fn cases() -> impl Strategy<Value = Case> {
        let merge = prop_oneof![
            2 => Just(Merge::ThreeWay(Pick::Ours)),
            2 => Just(Merge::ThreeWay(Pick::Theirs)),
            2 => Just(Merge::ThreeWay(Pick::FreshOurs)),
            2 => Just(Merge::ThreeWay(Pick::FreshTheirs)),
            1 => Just(Merge::AllOurs),
            1 => Just(Merge::AllTheirs),
        ];
        (
            (any::<bool>(), any::<bool>(), prop::bool::weighted(0.2)),
            prop_oneof![Just(0u16), any::<u16>()],
            1usize..=3,
            prop::collection::vec(ops(), 0..=2),
            prop::collection::vec((any::<bool>(), ops()), 1..=4),
            merge,
            prop::collection::vec(ops(), 0..=2),
        )
            .prop_map(
                |((ts, space, tied), separators, funcs, before, mut mid, merge, after)| {
                    if mid.iter().all(|(side, _)| !side) {
                        mid[0].0 = true;
                    }
                    Case {
                        ts,
                        space,
                        tied,
                        separators,
                        funcs,
                        before,
                        mid,
                        merge,
                        after,
                    }
                },
            )
    }

    /// Applies `op`, with `fresh` for whatever it makes up.
    fn apply(file: &mut File, op: Op, fresh: usize) -> usize {
        let n = file.funcs.len();
        match op {
            Op::Edit(f) => file.funcs[f % n].token = fresh,
            Op::Move(f, to) => {
                let func = file.funcs.remove(f % n);
                let id = func.id;
                file.funcs.insert(to % n, func);
                return id;
            }
            Op::Rename(f) => file.funcs[f % n].name = format!("name{fresh}"),
            Op::Reformat(f) => {
                let indent = &mut file.funcs[f % n].indent;
                *indent = if *indent == 8 { 2 } else { *indent * 2 };
            }
            Op::BlankLines => file.gap = file.gap % 3 + 1,
            Op::Add => {
                file.funcs.push(func(fresh));
                return fresh;
            }
        }
        match op {
            Op::Edit(f) | Op::Rename(f) | Op::Reformat(f) => file.funcs[f % n].id,
            _ => usize::MAX,
        }
    }

    fn func(id: usize) -> Func {
        Func {
            id,
            name: format!("name{id}"),
            token: id,
            indent: 4,
        }
    }

    fn merged(base: &File, ours: &File, theirs: &File, merge: Merge, fresh: usize) -> File {
        let pick = match merge {
            Merge::AllOurs => return ours.clone(),
            Merge::AllTheirs => return theirs.clone(),
            Merge::ThreeWay(pick) => pick,
        };
        let mut out = ours.clone();
        for t in &theirs.funcs {
            let Some(o) = out.funcs.iter_mut().find(|f| f.id == t.id) else {
                out.funcs.push(t.clone());
                continue;
            };
            let b = base.get(t.id);
            if o == t || b == Some(t) {
                continue;
            }
            if b == Some(o) {
                *o = t.clone();
                continue;
            }
            if matches!(pick, Pick::Theirs | Pick::FreshTheirs) {
                *o = t.clone();
            }
            if matches!(pick, Pick::FreshOurs | Pick::FreshTheirs) {
                o.token = fresh;
            }
        }
        out
    }

    /// Runs `git fast-import` on `input` in a new repository; returns the ids
    /// of the commits marked 1 to `n`.
    fn fast_import(dir: &Path, input: &[u8], n: usize) -> Vec<String> {
        git_text(dir, &["init", "-q", "-b", "main"]).expect("git init");
        let marks = dir.join(".git/marks");
        let mut child = git_cmd(dir)
            .args(["fast-import", "--quiet", "--force"])
            .arg(format!("--export-marks={}", marks.display()))
            .stdin(Stdio::piped())
            .spawn()
            .expect("git fast-import");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(input).expect("write to fast-import");
        drop(stdin);
        assert!(child.wait().expect("fast-import").success());

        let marks = std::fs::read_to_string(marks).expect("marks");
        let ids: HashMap<usize, &str> = marks
            .lines()
            .filter_map(|l| l.strip_prefix(':')?.split_once(' '))
            .map(|(m, id)| (m.parse().expect("mark"), id))
            .collect();
        (1..=n).map(|m| ids[&m].to_string()).collect()
    }

    impl Case {
        fn path(&self) -> &'static str {
            match (self.ts, self.space) {
                (true, true) => "my mod.ts",
                (true, false) => "mod.ts",
                (false, true) => "my mod.py",
                (false, false) => "mod.py",
            }
        }

        /// The commits, the last being the tip.
        fn history(&self) -> Vec<Node> {
            let mut nodes = vec![Node {
                parents: vec![],
                file: File {
                    funcs: (1..=self.funcs).map(func).collect(),
                    gap: 2,
                },
                side: false,
                did: None,
            }];
            // Ids, tokens and names made up later are unique: 100 and up.
            let commit = |nodes: &mut Vec<Node>, parent: usize, side: bool, op: Op| {
                let mut file = nodes[parent].file.clone();
                let id = apply(&mut file, op, 100 + nodes.len());
                nodes.push(Node {
                    parents: vec![parent],
                    file,
                    side,
                    did: Some((op, id)),
                });
                nodes.len() - 1
            };
            let mut fork = 0;
            for &op in &self.before {
                fork = commit(&mut nodes, fork, false, op);
            }
            let (mut main, mut side) = (fork, fork);
            for &(on_side, op) in &self.mid {
                let tip = if on_side { &mut side } else { &mut main };
                *tip = commit(&mut nodes, *tip, on_side, op);
            }
            let file = merged(
                &nodes[fork].file,
                &nodes[main].file,
                &nodes[side].file,
                self.merge,
                100 + nodes.len(),
            );
            nodes.push(Node {
                parents: vec![main, side],
                file,
                side: false,
                did: None,
            });
            let mut tip = nodes.len() - 1;
            for &op in &self.after {
                tip = commit(&mut nodes, tip, false, op);
            }
            nodes
        }

        /// Builds the repository with one `git fast-import`; `contents[i]` is
        /// the file at commit i. Returns the commit ids.
        fn build(&self, dir: &Path, nodes: &[Node], contents: &[Vec<u8>]) -> Vec<String> {
            let mut input = Vec::new();
            for (i, node) in nodes.iter().enumerate() {
                let msg = if self.separators >> i & 1 == 1 {
                    format!("commit\x1e {i}\n\nbody\x1e\nBead: b-{i}\n")
                } else {
                    format!("commit {i}\n\nBead: b-{i}\n")
                };
                let time = 1_700_000_000 + if self.tied { 0 } else { i };
                input.extend_from_slice(
                    format!(
                        "commit refs/heads/main\nmark :{}\ncommitter t <t@example.com> {time} +0000\ndata {}\n{msg}\n",
                        i + 1,
                        msg.len()
                    )
                    .as_bytes(),
                );
                for (n, p) in node.parents.iter().enumerate() {
                    let word = if n == 0 { "from" } else { "merge" };
                    input.extend_from_slice(format!("{word} :{}\n", p + 1).as_bytes());
                }
                input.extend_from_slice(
                    format!(
                        "M 100644 inline {}\ndata {}\n",
                        self.path(),
                        contents[i].len()
                    )
                    .as_bytes(),
                );
                input.extend_from_slice(&contents[i]);
                input.extend_from_slice(b"\n\n");
            }

            fast_import(dir, &input, nodes.len())
        }

        fn rendered(&self, nodes: &[Node]) -> Vec<Vec<u8>> {
            nodes
                .iter()
                .map(|n| n.file.render(self.ts).into_bytes())
                .collect()
        }
    }

    /// A commit's index, the function's name there and what happened to it.
    type Seen = (usize, String, Touch);

    /// The commits that changed function `id`, newest first, and which
    /// commits its text at the tip descends from. A commit with the text of a
    /// parent changed nothing, and its text came from that parent (the first
    /// such one); any other changed it, starting from every parent's version.
    fn oracle(nodes: &[Node], id: usize) -> (Vec<Seen>, Vec<bool>) {
        let mut live = vec![false; nodes.len()];
        live[nodes.len() - 1] = true;
        let mut hits = Vec::new();
        for i in (0..nodes.len()).rev() {
            let (Some(f), true) = (nodes[i].file.get(id), live[i]) else {
                continue;
            };
            let parents = &nodes[i].parents;
            if let Some(&p) = parents.iter().find(|&&p| nodes[p].file.get(id) == Some(f)) {
                live[p] = true;
                continue;
            }
            let from: Vec<&Func> = parents
                .iter()
                .filter_map(|&p| nodes[p].file.get(id))
                .collect();
            for &p in parents {
                live[p] = true;
            }
            let touch = match from.first() {
                None => Touch::Added,
                Some(_) if parents.len() > 1 => Touch::Merge,
                Some(old) if old.name != f.name => Touch::Renamed(old.name.clone()),
                Some(_) => Touch::Modified,
            };
            hits.push((i, f.name.clone(), touch));
        }
        (hits, live)
    }

    /// Whether `a` is an ancestor of `b`.
    fn ancestor(nodes: &[Node], a: usize, b: usize) -> bool {
        nodes[b]
            .parents
            .iter()
            .any(|&p| p == a || ancestor(nodes, a, p))
    }

    fn named(ids: &[String], hits: &[Hit]) -> Vec<Seen> {
        hits.iter()
            .map(|h| {
                let i = ids.iter().position(|s| *s == h.sha).expect("a commit");
                assert_eq!(h.bead, Some(format!("b-{i}")));
                assert!(h.subject.ends_with(&format!(" {i}")), "{:?}", h.subject);
                (i, h.entity.clone(), h.touch.clone())
            })
            .collect()
    }

    /// Checks every function at the tip and returns the hits of each.
    fn check(case: &Case, seen: &Reach<8>) -> Vec<Vec<Seen>> {
        let nodes = case.history();
        assert!((3..=10).contains(&nodes.len()));
        let dir = TempDir::new("blame-prop");
        let ids = case.build(&dir, &nodes, &case.rendered(&nodes));
        let tip = &nodes[nodes.len() - 1].file;
        let mut all = Vec::new();
        for f in &tip.funcs {
            let (want, live) = oracle(&nodes, f.id);
            let blame = |limit| {
                let hits = walk(&dir, "HEAD", case.path(), &f.name, limit).expect("walk");
                named(&ids, &hits)
            };
            let got = blame(100);
            let first = blame(1);
            assert_eq!(first[..], got[..1], "limit 1 of {}", f.name);
            if case.tied {
                // Any order that puts no commit after its ancestor.
                let (mut a, mut b) = (got.clone(), want.clone());
                a.sort_by_key(|h| h.0);
                b.sort_by_key(|h| h.0);
                assert_eq!(a, b, "commits of {}", f.name);
                for (n, newer) in got.iter().enumerate() {
                    for older in &got[n + 1..] {
                        assert!(!ancestor(&nodes, newer.0, older.0), "order: {got:?}");
                    }
                }
            } else {
                assert_eq!(got, want, "commits of {}", f.name);
            }
            count(&nodes, f.id, &want, &live, seen);
            all.push(got);
        }
        all
    }

    fn count(nodes: &[Node], id: usize, hits: &[Seen], live: &[bool], seen: &Reach<8>) {
        for (i, node) in nodes.iter().enumerate() {
            let Some(&parent) = node.parents.first() else {
                continue;
            };
            let old = &nodes[parent].file;
            let same = old.get(id) == node.file.get(id);
            let position = old.position(id) != node.file.position(id);
            let did = |op: fn(&Op) -> bool| node.did.as_ref().is_some_and(|(o, _)| op(o));
            let own = node.did.is_some_and(|(_, picked)| picked == id);
            let hit = hits.iter().find(|h| h.0 == i);
            seen.bump(
                "move only",
                live[i] && own && position && did(|o| matches!(o, Op::Move(..))),
            );
            seen.bump(
                "other function",
                live[i] && same && !own && did(|o| !matches!(o, Op::Move(..) | Op::BlankLines)),
            );
            seen.bump(
                "reformat",
                hit.is_some() && did(|o| matches!(o, Op::Reformat(_))),
            );
            let renamed = hit.is_some_and(|h| matches!(h.2, Touch::Renamed(_)));
            seen.bump(
                "rename followed",
                renamed && hits.last().is_some_and(|h| h.0 < i),
            );
            seen.bump(
                "side rename, newer main commit",
                renamed
                    && node.side
                    && nodes[i..].iter().any(|n| {
                        n.did.is_some() && !n.side && !ancestor(nodes, i, position_of(nodes, n))
                    }),
            );
            seen.bump(
                "merge takes the side",
                live[i] && node.parents.len() > 1 && !same && hit.is_none(),
            );
            seen.bump("merge changes it", hit.is_some_and(|h| h.2 == Touch::Merge));
            seen.bump(
                "discarded side edit",
                node.side && !live[i] && !same && old.get(id).is_some(),
            );
        }
    }

    fn position_of(nodes: &[Node], node: &Node) -> usize {
        nodes
            .iter()
            .position(|n| std::ptr::eq(n, node))
            .expect("in the history")
    }

    fn reach() -> Reach<8> {
        Reach::new([
            "move only",
            "other function",
            "reformat",
            "rename followed",
            "side rename, newer main commit",
            "merge takes the side",
            "merge changes it",
            "discarded side edit",
        ])
    }

    /// 256 generated repositories (about 5 s in a debug build). For every function at the tip, `walk`
    /// names exactly the commits that changed its text in the model.
    #[test]
    fn names_the_last_commit_that_changed_the_function() {
        const CASES: u32 = 256;
        let config = config(CASES);
        let seen = reach();
        run_sharded(&config, cases, |case| {
            check(&case, &seen);
        });
        seen.check(config.cases, CASES, [25, 400, 75, 130, 17, 95, 11, 23]);
    }

    // --- shrunk cases -------------------------------------------------------

    /// Two functions; `mid` and `merge` as given.
    fn small(mid: Vec<(bool, Op)>, merge: Merge) -> Case {
        Case {
            ts: false,
            space: false,
            tied: false,
            separators: 0,
            funcs: 2,
            before: vec![],
            mid,
            merge,
            after: vec![],
        }
    }

    fn hit(i: usize, name: &str, touch: Touch) -> Seen {
        (i, name.to_string(), touch)
    }

    /// The side renames, then main changes another function: the newer main
    /// commit has no function of the new name, which ended the walk.
    #[test]
    fn a_rename_on_one_side_of_a_merge_is_followed() {
        let case = small(
            vec![(true, Op::Rename(0)), (false, Op::Edit(1))],
            Merge::ThreeWay(Pick::Ours),
        );
        assert_eq!(
            check(&case, &reach())[0],
            [
                hit(1, "name101", Touch::Renamed("name1".into())),
                hit(0, "name1", Touch::Added)
            ]
        );
    }

    /// The merge keeps main's version, so the side's newer edit is not in it.
    #[test]
    fn an_edit_the_merge_discarded_is_not_named() {
        let mid = vec![(false, Op::Edit(0)), (true, Op::Edit(0))];
        for merge in [Merge::ThreeWay(Pick::Ours), Merge::AllOurs] {
            assert_eq!(
                check(&small(mid.clone(), merge), &reach())[0],
                [
                    hit(1, "name1", Touch::Modified),
                    hit(0, "name1", Touch::Added)
                ]
            );
        }
        // The other way round, main's edit is the discarded one, and its
        // file is the merge's first parent.
        let mid = vec![(true, Op::Edit(0)), (false, Op::Edit(0))];
        for merge in [Merge::ThreeWay(Pick::Theirs), Merge::AllTheirs] {
            assert_eq!(
                check(&small(mid.clone(), merge), &reach())[0],
                [
                    hit(1, "name1", Touch::Modified),
                    hit(0, "name1", Touch::Added)
                ]
            );
        }
    }

    /// A record separator in the subject and body split the commit's record,
    /// and the commit was skipped.
    #[test]
    fn a_separator_in_the_message_does_not_hide_the_commit() {
        let case = Case {
            separators: u16::MAX,
            after: vec![Op::Edit(0)],
            ..small(vec![(true, Op::Edit(1))], Merge::AllTheirs)
        };
        assert_eq!(
            check(&case, &reach())[0],
            [
                hit(3, "name1", Touch::Modified),
                hit(0, "name1", Touch::Added)
            ]
        );
    }

    /// `<sha>:my mod.py missing` has three words, like a blob's header.
    #[test]
    fn a_space_in_the_path_is_not_an_error_at_the_adding_commit() {
        let case = Case {
            space: true,
            ..small(vec![(true, Op::Edit(1))], Merge::AllTheirs)
        };
        assert_eq!(check(&case, &reach())[0], [hit(0, "name1", Touch::Added)]);
    }

    /// Commits made within one second: main's first edit is older than the
    /// side's, and the first commit must still come last.
    #[test]
    fn commits_of_the_same_second_keep_history_order() {
        let case = Case {
            tied: true,
            ..small(
                vec![
                    (false, Op::Edit(0)),
                    (true, Op::Edit(0)),
                    (true, Op::Edit(0)),
                ],
                Merge::ThreeWay(Pick::FreshOurs),
            )
        };
        let hits = &check(&case, &reach())[0];
        assert_eq!(hits.len(), 5);
        assert_eq!((hits[0].0, hits[4].0), (4, 0));
    }

    /// A range leaves out what its start reaches, on every side of a merge.
    #[test]
    fn a_range_bounds_every_branch() {
        // 0 root, 1 main edit, 2 side edit, 3 side edit, 4 merge.
        let case = small(
            vec![
                (false, Op::Edit(0)),
                (true, Op::Edit(0)),
                (true, Op::Edit(0)),
            ],
            Merge::ThreeWay(Pick::FreshOurs),
        );
        let nodes = case.history();
        let dir = TempDir::new("blame-range");
        let ids = case.build(&dir, &nodes, &case.rendered(&nodes));
        let blame = |rev: &str| -> Vec<usize> {
            let hits = walk(&dir, rev, case.path(), "name1", 100).expect(rev);
            named(&ids, &hits).into_iter().map(|h| h.0).collect()
        };
        assert_eq!(blame("HEAD"), [4, 3, 2, 1, 0]);
        assert_eq!(blame(&format!("{}..HEAD", ids[2])), [4, 3, 1]);
        assert_eq!(blame(&format!("{}...", ids[1])), [4, 3, 2]);
        assert_eq!(blame(&format!("{}..{}", ids[0], ids[3])), [3, 2]);
        assert_eq!(blame(".."), [] as [usize; 0]);

        let out = dir.join("out");
        for rev in [
            "--output=out".to_string(),
            format!("{}..--output={}", ids[0], out.display()),
        ] {
            assert!(walk(&dir, &rev, case.path(), "name1", 5).is_err());
        }
        assert!(!out.exists());
    }

    // --- file renames on one side of a merge ---------------------------------

    /// A commit's parents and its whole tree.
    type Tree<'a> = (&'a [usize], &'a [(&'a str, &'a File)]);

    /// Builds the commits, one second apart; returns their ids.
    fn build_trees(dir: &Path, commits: &[Tree]) -> Vec<String> {
        let mut input = String::new();
        for (i, (parents, files)) in commits.iter().enumerate() {
            let msg = format!("commit {i}\n\nBead: b-{i}\n");
            input.push_str(&format!(
                "commit refs/heads/main\nmark :{}\ncommitter t <t@example.com> {} +0000\ndata {}\n{msg}\n",
                i + 1,
                1_700_000_000 + i,
                msg.len()
            ));
            for (n, p) in parents.iter().enumerate() {
                let word = if n == 0 { "from" } else { "merge" };
                input.push_str(&format!("{word} :{}\n", p + 1));
            }
            input.push_str("deleteall\n");
            for (path, file) in *files {
                let text = file.render(false);
                input.push_str(&format!(
                    "M 100644 inline {path}\ndata {}\n{text}\n",
                    text.len()
                ));
            }
            input.push('\n');
        }
        fast_import(dir, input.as_bytes(), commits.len())
    }

    /// Three functions, with this token in `name1`.
    fn with_token(token: usize) -> File {
        let mut funcs: Vec<Func> = (1..=3).map(func).collect();
        funcs[0].token = token;
        File { funcs, gap: 2 }
    }

    /// What `walk` says about `name1` of `path`, and the path at each commit.
    fn blame_trees(commits: &[Tree], path: &str, limit: usize) -> (Vec<Seen>, Vec<String>) {
        let dir = TempDir::new("blame-file-rename");
        let ids = build_trees(&dir, commits);
        let hits = walk(&dir, "HEAD", path, "name1", limit).expect("walk");
        let paths = hits.iter().map(|h| h.path.clone()).collect();
        (named(&ids, &hits), paths)
    }

    /// Only main renamed the file: the side's edit was not found, and the
    /// merge was named instead.
    #[test]
    fn a_file_only_the_first_parent_renamed_is_found_in_the_second() {
        let (base, edited) = (with_token(1), with_token(200));
        for (old, new) in [("old.py", "new.py"), ("my old.py", "my new.py")] {
            let commits: [Tree; 4] = [
                (&[], &[(old, &base)]),
                (&[0], &[(new, &base)]),
                (&[0], &[(old, &edited)]),
                (&[1, 2], &[(new, &edited)]),
            ];
            let want = [
                hit(2, "name1", Touch::Modified),
                hit(0, "name1", Touch::Added),
            ];
            let (hits, paths) = blame_trees(&commits, new, 100);
            assert_eq!(hits, want, "{new}");
            assert_eq!(paths, [old, old]);
            assert_eq!(blame_trees(&commits, new, 1).0, want[..1], "{new}");
        }
    }

    #[test]
    fn a_file_both_sides_renamed_differently_is_found_in_the_second() {
        let (base, edited) = (with_token(1), with_token(200));
        let (hits, paths) = blame_trees(
            &[
                (&[], &[("old.py", &base)]),
                (&[0], &[("new.py", &base)]),
                (&[0], &[("side.py", &edited)]),
                (&[1, 2], &[("new.py", &edited)]),
            ],
            "new.py",
            100,
        );
        assert_eq!(
            hits,
            [
                hit(2, "name1", Touch::Modified),
                hit(0, "name1", Touch::Added)
            ]
        );
        assert_eq!(paths, ["side.py", "old.py"]);
    }

    /// The merge did change the function, and both sides are followed.
    #[test]
    fn a_merge_that_edits_a_renamed_file_follows_both_sides() {
        let (base, ours, theirs, both) = (
            with_token(1),
            with_token(100),
            with_token(200),
            with_token(300),
        );
        let (hits, paths) = blame_trees(
            &[
                (&[], &[("old.py", &base)]),
                (&[0], &[("new.py", &ours)]),
                (&[0], &[("old.py", &theirs)]),
                (&[1, 2], &[("new.py", &both)]),
            ],
            "new.py",
            100,
        );
        assert_eq!(
            hits,
            [
                hit(3, "name1", Touch::Merge),
                hit(2, "name1", Touch::Modified),
                hit(1, "name1", Touch::Modified),
                hit(0, "name1", Touch::Added)
            ]
        );
        assert_eq!(paths, ["new.py", "old.py", "new.py", "old.py"]);
    }

    /// The side never had the file; its near-copy is another file.
    #[test]
    fn a_similar_file_in_the_second_parent_is_not_followed() {
        let unrelated = File {
            funcs: (7..=9).map(func).collect(),
            gap: 1,
        };
        let (new, copy, edited) = (with_token(1), with_token(200), with_token(300));
        let (hits, _) = blame_trees(
            &[
                (&[], &[("x.py", &unrelated)]),
                (&[0], &[("x.py", &unrelated), ("new.py", &new)]),
                (&[0], &[("x.py", &unrelated), ("other.py", &copy)]),
                (
                    &[1, 2],
                    &[
                        ("x.py", &unrelated),
                        ("new.py", &edited),
                        ("other.py", &copy),
                    ],
                ),
            ],
            "new.py",
            100,
        );
        assert_eq!(
            hits,
            [hit(3, "name1", Touch::Merge), hit(1, "name1", Touch::Added)]
        );
    }

    #[test]
    fn renamed_from_reads_renames_and_survives_a_missing_parent() {
        let base = with_token(1);
        let dir = TempDir::new("blame-renamed-from");
        let ids = build_trees(
            &dir,
            &[(&[], &[("old.py", &base)]), (&[0], &[("new.py", &base)])],
        );
        let from = |parent: &str, path: &str| renamed_from(&dir, parent, &ids[1], path);
        assert_eq!(from(&ids[0], "new.py").as_deref(), Some("old.py"));
        assert_eq!(from(&ids[0], "old.py"), None);
        assert_eq!(from(&"1".repeat(40), "new.py"), None);
    }

    // --- garbage ------------------------------------------------------------

    /// What happens to one version of the file.
    #[derive(Debug, Clone)]
    enum Damage {
        None,
        /// Cut at this many thousandths.
        Cut(usize),
        Bytes(Vec<u8>),
        Crlf,
    }

    impl Damage {
        fn apply(&self, text: Vec<u8>) -> Vec<u8> {
            match self {
                Damage::None => text,
                Damage::Cut(n) => text[..text.len() * n / 1000].to_vec(),
                Damage::Bytes(b) => b.clone(),
                Damage::Crlf => String::from_utf8_lossy(&text)
                    .replace('\n', "\r\n")
                    .into_bytes(),
            }
        }
    }

    fn damage() -> impl Strategy<Value = Damage> {
        prop_oneof![
            3 => Just(Damage::None),
            3 => (0usize..1000).prop_map(Damage::Cut),
            1 => prop::collection::vec(any::<u8>(), 0..60).prop_map(Damage::Bytes),
            1 => Just(Damage::Crlf),
        ]
    }

    /// 256 generated repositories with damaged versions. The walk may fail
    /// (the tip does not parse), but it never panics or makes up a commit.
    #[test]
    fn garbage_never_panics() {
        const CASES: u32 = 256;
        let config = config(CASES);
        let seen = Reach::new(["walked", "failed", "unparsed parent"]);
        let strategy = || {
            let tip = prop_oneof![3 => Just(Damage::None), 1 => damage()];
            (cases(), prop::collection::vec(damage(), 10), tip, 0usize..8)
        };
        run_sharded(&config, strategy, |(case, damage, tip, limit)| {
            let nodes = case.history();
            let mut contents = case.rendered(&nodes);
            let last = contents.len() - 1;
            for (i, text) in contents.iter_mut().enumerate() {
                let d = if i == last { &tip } else { &damage[i] };
                *text = d.apply(std::mem::take(text));
            }
            let dir = TempDir::new("blame-garbage");
            let ids = case.build(&dir, &nodes, &contents);
            for f in &nodes[last].file.funcs {
                let hits = match walk(&dir, "HEAD", case.path(), &f.name, limit) {
                    Ok(hits) => hits,
                    Err(_) => {
                        seen.bump("failed", true);
                        continue;
                    }
                };
                seen.bump("walked", !hits.is_empty());
                seen.bump(
                    "unparsed parent",
                    hits.iter().any(|h| h.touch == Touch::Unparsed),
                );
                assert!(hits.len() <= limit);
                let shas: BTreeSet<&str> = hits.iter().map(|h| h.sha.as_str()).collect();
                assert_eq!(shas.len(), hits.len(), "a commit is named twice");
                named(&ids, &hits);
                for h in &hits {
                    assert!(render(h, &f.name).starts_with(&h.sha[..7]));
                }
                let v = to_json(case.path(), &f.name, &hits);
                assert_eq!(v["commits"].as_array().map(Vec::len), Some(hits.len()));
            }
        });
        seen.check(config.cases, CASES, [220, 25, 100]);
    }

    /// Fields that a reader splitting at the wrong byte would get wrong.
    fn field() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop::sample::select(vec!["\x1e", "\n", "R", "M", " ", "a", "é"]),
            0..5,
        )
        .prop_map(|v| v.concat())
    }

    /// Generated `git log` output reads back as written, and cut or
    /// overwritten output, or random bytes, never panics or loops.
    #[test]
    fn garbage_records_never_panic() {
        const CASES: u32 = 256;
        let config = config(CASES);
        let seen = Reach::new(["read back", "rename", "read from damaged"]);
        let record = (field(), field(), field(), any::<bool>(), field(), field());
        let bytes = prop::collection::vec(
            prop_oneof![3 => prop::sample::select(b"\0\x1e\nRMa1".to_vec()), 1 => any::<u8>()],
            0..80,
        );
        let strategy = (
            prop::collection::vec(record, 0..5),
            any::<prop::sample::Index>(),
            bytes,
        );
        let cases = config.cases;
        TestRunner::new(config)
            .run(&strategy, |(records, at, noise)| {
                let mut log = Vec::new();
                for (i, (author, subject, body, rename, old, new)) in records.iter().enumerate() {
                    log.extend_from_slice(
                        format!("\x1e{i}\0p q\0{i}\0day\0{author}\0{subject}\0{body}\0\n")
                            .as_bytes(),
                    );
                    log.extend_from_slice(
                        if *rename {
                            format!("R100\0{old}\0{new}x\0").into_bytes()
                        } else {
                            format!("M\0{new}x\0").into_bytes()
                        }
                        .as_slice(),
                    );
                }
                let mut input = &log[..];
                for (i, (author, subject, _, rename, old, new)) in records.iter().enumerate() {
                    let c = read_commit(&mut input).unwrap().expect("a commit");
                    let path = format!("{new}x");
                    prop_assert_eq!((c.sha, c.time), (i.to_string(), i as i64));
                    prop_assert_eq!((&c.author, &c.subject), (author, subject));
                    prop_assert_eq!(&c.old_path, if *rename { old } else { &path });
                    prop_assert_eq!(&c.path, &path);
                    seen.bump("read back", true);
                    seen.bump("rename", *rename);
                }
                prop_assert!(read_commit(&mut input).unwrap().is_none());

                let at = at.index(log.len() + 1);
                let mut overwritten = log.clone();
                let end = (at + noise.len()).min(log.len());
                overwritten.splice(at..end, noise.iter().copied());
                for damaged in [&log[..at], &overwritten, &noise] {
                    let mut input = damaged;
                    while let Some(c) = read_commit(&mut input).unwrap() {
                        prop_assert!(!c.path.is_empty());
                        seen.bump("read from damaged", true);
                    }
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        seen.check(cases, CASES, [240, 105, 200]);
    }
}
