//! Reuse a command's last pass when nothing it read has changed
//! (`yonk reuse`).
//!
//! A CI job runs again on every push, although most pushes change nothing the
//! job looks at. This module decides, from what a command *actually* read the
//! last time it passed ([`trace`]), whether running it again could tell
//! anything new.
//!
//! - A **pass** ([`Pass`]) is a successful run: the state of every path the
//!   command read, listed or looked for in vain ([`State`]).
//! - Passes are kept per [`Key`]: the command line, its directory, its
//!   environment and the platform. Anything else a command depends on must
//!   show in the trace, or the pass is not kept ([`Pass::from_trace`]).
//! - A later run may be skipped when some pass still [holds](Pass::check).
//!
//! Skipping a command that would have failed is the worst bug here, so every
//! doubt means "run it": a trace that can't be followed, an input that changed
//! during the run, a command that reached another machine or left files behind.
//!
//! What can't be seen, and is documented instead: the clock, randomness, and
//! facts about the machine under `/proc` and `/sys`. A pass therefore expires.

pub mod trace;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use trace::Trace;

/// Part of every key: raise it when the meaning of a stored pass changes.
const FORMAT: &str = "yonk-reuse-1";

/// Passes kept per key, newest first.
const KEEP: usize = 16;

/// Most paths one pass may depend on.
const MAX_INPUTS: usize = 500_000;

/// Directories tools fill with what they derive from the sources: names
/// matched anywhere in the repository. See [`Scope::is_scratch`].
const SCRATCH_NAMES: [&str; 9] = [
    "target",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".hypothesis",
    ".gradle",
    ".nyc_output",
    ".vitest",
];

/// The same under `node_modules`.
const SCRATCH_IN_MODULES: [&str; 4] = [".cache", ".vite", ".vitest", ".vite-temp"];

/// Caches in the home directory that hold only downloads or derived files.
const SCRATCH_IN_HOME: [&str; 13] = [
    ".cache",
    ".npm",
    ".cargo/registry",
    ".cargo/git",
    ".cargo/.package-cache",
    ".cargo/.package-cache-mutate",
    ".cargo/.global-cache",
    "go/pkg",
    ".config/go/telemetry",
    ".gradle/caches",
    ".gradle/daemon",
    ".gradle/native",
    ".gradle/wrapper",
];

/// Parts of the system that are not files anyone edits.
const SYSTEM: [&str; 3] = ["/proc", "/sys", "/dev"];

/// Where a command runs, and what may be left out of its inputs.
#[derive(Clone, Debug)]
pub struct Scope {
    /// The repository's root, absolute, without symbolic links.
    pub root: PathBuf,
    /// The home directory.
    pub home: Option<PathBuf>,
    /// The temporary directory.
    pub temp: PathBuf,
    /// Directories with a cache's name that hold sources: see
    /// [`source_dirs`].
    pub sources: BTreeSet<PathBuf>,
    /// More scratch paths: absolute, or relative to the root.
    pub scratch: Vec<PathBuf>,
    /// Paths the user says don't matter: absolute, or relative to the root.
    pub ignore: Vec<PathBuf>,
}

impl Scope {
    fn covers(&self, list: &[PathBuf], path: &Path) -> bool {
        list.iter().any(|p| path.starts_with(self.root.join(p)))
    }

    /// Whether what lies here is derived from the command's other inputs: a
    /// tool's cache or build directory. Reading it is not a dependency and
    /// writing it is not a result, but *executing* a file from it is still one.
    pub fn is_scratch(&self, path: &Path) -> bool {
        if self.covers(&self.scratch, path) {
            return true;
        }
        if let Ok(rel) = path.strip_prefix(&self.root) {
            return cache_dirs(rel).any(|d| !self.sources.contains(&d));
        }
        self.home.as_ref().is_some_and(|home| {
            SCRATCH_IN_HOME
                .iter()
                .any(|s| path.starts_with(home.join(s)))
        })
    }

    fn is_ignored(&self, path: &Path) -> bool {
        let system = SYSTEM.iter().any(|s| path.starts_with(s))
            && !path.starts_with(&self.root)
            && !path.starts_with("/dev/shm");
        system || self.covers(&self.ignore, path)
    }

    /// `path` as stored: relative to the root when inside it, so that a pass
    /// holds in another checkout.
    fn store(&self, path: &Path) -> Option<String> {
        let path = path.strip_prefix(&self.root).unwrap_or(path);
        path.to_str().map(str::to_string)
    }
}

/// The ancestors of a relative path, itself included, that have a cache's name.
fn cache_dirs(rel: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let mut at = PathBuf::new();
    let mut in_modules = false;
    rel.components().filter_map(move |c| {
        at.push(c);
        let Component::Normal(name) = c else {
            return None;
        };
        let hit = SCRATCH_NAMES.iter().any(|s| name == *s)
            || (in_modules && SCRATCH_IN_MODULES.iter().any(|s| name == *s));
        in_modules = name == "node_modules";
        hit.then(|| at.clone())
    })
}

/// Of the directories with a cache's name, those that hold tracked files
/// (relative to the root): a `src/target/` module is not a build directory.
pub fn source_dirs<'a>(tracked: impl Iterator<Item = &'a str>) -> BTreeSet<PathBuf> {
    tracked
        .flat_map(|f| {
            let dir = Path::new(f).parent().unwrap_or(Path::new(""));
            cache_dirs(dir).collect::<Vec<_>>()
        })
        .collect()
}

/// What identifies a command, before looking at any file.
#[derive(Clone, Debug)]
pub struct Key<'a> {
    pub command: &'a [String],
    /// Its directory, relative to the repository's root.
    pub dir: &'a Path,
    /// The root itself, unless passes are shared between checkouts.
    pub root: Option<&'a Path>,
    /// The environment the command gets.
    pub env: &'a BTreeMap<String, String>,
    pub scope: &'a Scope,
    /// Whether its use of the network is accepted.
    pub allow_network: bool,
}

impl Key<'_> {
    /// A hex digest. The environment goes in only as part of it: its values
    /// can be secrets.
    pub fn digest(&self) -> String {
        let mut h = Sha256::new();
        let mut feed = |tag: &str, value: &[u8]| {
            h.update(tag.as_bytes());
            h.update((value.len() as u64).to_le_bytes());
            h.update(value);
        };
        feed("format", FORMAT.as_bytes());
        feed("os", std::env::consts::OS.as_bytes());
        feed("arch", std::env::consts::ARCH.as_bytes());
        feed("network", &[u8::from(self.allow_network)]);
        for arg in self.command {
            feed("arg", arg.as_bytes());
        }
        feed("dir", self.dir.to_string_lossy().as_bytes());
        if let Some(root) = self.root {
            feed("root", root.to_string_lossy().as_bytes());
        }
        for (name, value) in self.env {
            if name == "PWD" {
                continue; // `dir` and `root` say it, or it was asked not to matter.
            }
            feed("name", name.as_bytes());
            feed("value", value.as_bytes());
        }
        for p in &self.scope.sources {
            feed("source", p.to_string_lossy().as_bytes());
        }
        for p in &self.scope.scratch {
            feed("scratch", p.to_string_lossy().as_bytes());
        }
        for p in &self.scope.ignore {
            feed("ignore", p.to_string_lossy().as_bytes());
        }
        hex(&h.finalize())
    }
}

/// What a path holds, as far as a command can tell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    #[serde(rename = "-")]
    Missing,
    /// SHA-256 of the content, and whether it is executable.
    #[serde(rename = "f")]
    File(String, bool),
    #[serde(rename = "d")]
    Dir,
    /// A symbolic link: its text, and what it leads to.
    #[serde(rename = "l")]
    Link(String, Box<State>),
    /// A socket, a device, or something that can't be read.
    #[serde(rename = "o")]
    Other,
}

/// One input of a pass.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    pub path: String,
    pub state: State,
    /// Digest of the names in the directory, when the command read them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<String>,
}

/// A successful run of a command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pass {
    /// When it ran, in seconds since 1970.
    pub at: u64,
    /// How long it took.
    pub seconds: f64,
    /// The commit that was checked out, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub inputs: Vec<Input>,
}

/// Reads path states, each one once.
#[derive(Debug)]
pub struct Files<'a> {
    scope: &'a Scope,
    states: HashMap<PathBuf, State>,
    names: HashMap<PathBuf, Option<String>>,
}

impl<'a> Files<'a> {
    pub fn new(scope: &'a Scope) -> Self {
        Files {
            scope,
            states: HashMap::new(),
            names: HashMap::new(),
        }
    }

    fn state(&mut self, path: &Path) -> State {
        if let Some(s) = self.states.get(path) {
            return s.clone();
        }
        let s = state_of(path, 0);
        self.states.insert(path.to_path_buf(), s.clone());
        s
    }

    fn names(&mut self, path: &Path) -> Option<String> {
        if let Some(n) = self.names.get(path) {
            return n.clone();
        }
        let n = names_of(path, self.scope, |_| false);
        self.names.insert(path.to_path_buf(), n.clone());
        n
    }
}

/// Follow at most this many links in a row, like the kernel.
const MAX_LINKS: usize = 40;

fn state_of(path: &Path, depth: usize) -> State {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if is_missing(&e) => return State::Missing,
        Err(_) => return State::Other,
    };
    if meta.file_type().is_symlink() {
        let Ok(target) = fs::read_link(path) else {
            return State::Other;
        };
        let text = target.to_string_lossy().into_owned();
        if depth >= MAX_LINKS {
            return State::Link(text, Box::new(State::Other));
        }
        let next = path.parent().unwrap_or(Path::new("/")).join(target);
        return State::Link(text, Box::new(state_of(&next, depth + 1)));
    }
    if meta.is_dir() {
        return State::Dir;
    }
    if !meta.is_file() {
        return State::Other;
    }
    match hash_file(path) {
        Ok(hash) => State::File(hash, is_executable(&meta)),
        Err(e) if is_missing(&e) => State::Missing,
        Err(_) => State::Other,
    }
}

/// Nothing there: also when a parent is a file.
fn is_missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(20)
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(&h.finalize()));
        }
        h.update(&buf[..n]);
    }
}

/// A digest of a directory's names and kinds, without scratch and ignored
/// ones and those `skip` names. `None` when it can't be read.
fn names_of(dir: &Path, scope: &Scope, skip: impl Fn(&Path) -> bool) -> Option<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        if scope.is_scratch(&path) || scope.is_ignored(&path) || skip(&path) {
            continue;
        }
        let kind = entry.file_type().ok()?;
        let kind = if kind.is_dir() {
            b'd'
        } else if kind.is_symlink() {
            b'l'
        } else {
            b'f'
        };
        names.push((entry.file_name().to_string_lossy().into_owned(), kind));
    }
    names.sort();
    let mut h = Sha256::new();
    for (name, kind) in names {
        h.update((name.len() as u64).to_le_bytes());
        h.update(name.as_bytes());
        h.update([kind]);
    }
    Some(hex(&h.finalize()))
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
    false
}

/// When a file's content, name or permissions last changed.
#[cfg(unix)]
fn changed_at(meta: &fs::Metadata) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let secs = u64::try_from(meta.ctime()).ok()?;
    let nanos = u32::try_from(meta.ctime_nsec()).ok()?;
    UNIX_EPOCH.checked_add(Duration::new(secs, nanos))
}

#[cfg(not(unix))]
fn changed_at(meta: &fs::Metadata) -> Option<SystemTime> {
    meta.modified().ok()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Why a successful run was not kept as a pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The trace is not complete.
    Untraceable(String),
    /// It reached something outside its own processes.
    Network(String),
    /// It left files that a skipped run would not make.
    LeftFiles(Vec<String>),
    /// It removed files that were there before.
    Removed(Vec<String>),
    /// Inputs changed while it ran, by its own hand or another's.
    Changed(Vec<String>),
    /// More inputs than a pass may have.
    TooMany(usize),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Untraceable(why) => write!(f, "{why}"),
            Refusal::Network(to) => write!(
                f,
                "it connected to {to}, whose answers can change (--allow-network if they don't matter)"
            ),
            Refusal::LeftFiles(p) => write!(
                f,
                "it leaves files a skipped run would not make: {} (--scratch <DIR> if nothing needs them)",
                some(p)
            ),
            Refusal::Removed(p) => write!(f, "it removes files: {}", some(p)),
            Refusal::Changed(p) => write!(f, "files it reads changed during the run: {}", some(p)),
            Refusal::TooMany(n) => write!(f, "it reads {n} paths, more than {MAX_INPUTS}"),
        }
    }
}

/// The first few of a list, and how many more.
pub fn some(items: &[String]) -> String {
    const SHOW: usize = 3;
    let shown = items
        .iter()
        .take(SHOW)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    match items.len().checked_sub(SHOW) {
        Some(more) if more > 0 => format!("{shown} and {more} more"),
        _ => shown,
    }
}

/// Facts about a finished run that are not in its trace.
#[derive(Clone, Debug)]
pub struct Run {
    /// Just before it started, by the file system's clock.
    pub started: SystemTime,
    pub seconds: f64,
    pub commit: Option<String>,
    /// Keep the pass although it used the network.
    pub allow_network: bool,
}

impl Pass {
    /// A pass from the trace of a run that just succeeded, or why not.
    pub fn from_trace(trace: &Trace, scope: &Scope, run: &Run) -> Result<Pass, Refusal> {
        if let Some(why) = trace.problems.first() {
            return Err(Refusal::Untraceable(why.clone()));
        }
        if let (false, Some(to)) = (run.allow_network, trace.network.first()) {
            return Err(Refusal::Network(to.clone()));
        }
        let own = |p: &Path| scope.is_scratch(p) || scope.is_ignored(p);
        let show = |p: &Path| match scope.store(p) {
            Some(s) if s.is_empty() => ".".to_string(),
            Some(s) => s,
            None => p.display().to_string(),
        };
        let removed: Vec<String> = trace
            .removed
            .iter()
            .filter(|p| !own(p))
            .map(|p| show(p))
            .collect();
        if !removed.is_empty() {
            return Err(Refusal::Removed(removed));
        }
        let left: Vec<String> = trace
            .written
            .iter()
            .filter(|p| !own(p) && fs::symlink_metadata(p).is_ok())
            .map(|p| show(p))
            .collect();
        if !left.is_empty() {
            return Err(Refusal::LeftFiles(left));
        }

        let mut wanted: BTreeMap<PathBuf, trace::Access> = BTreeMap::new();
        for (path, access) in &trace.inputs {
            if scope.is_ignored(path) || (scope.is_scratch(path) && !access.executed) {
                continue;
            }
            wanted.insert(path.clone(), *access);
        }
        // The kernel opens a script's interpreter without a call.
        for path in &trace.executed {
            if fs::metadata(path).is_err() && trace.own_scripts.contains(path) {
                return Err(Refusal::Untraceable(
                    "it runs a script that it made and removed".into(),
                ));
            }
            for p in interpreters(path) {
                if !p.is_absolute() {
                    return Err(Refusal::Untraceable(format!(
                        "the first line of {} names a program by a relative path",
                        show(path)
                    )));
                }
                wanted.entry(p).or_default().executed = true;
            }
        }
        if wanted.len() > MAX_INPUTS {
            return Err(Refusal::TooMany(wanted.len()));
        }

        let mut inputs = Vec::with_capacity(wanted.len());
        let mut changed = Vec::new();
        let dirs = Dirs::new(trace, scope, run.started);
        let mut seen: HashSet<PathBuf> = HashSet::new();
        for (path, access) in wanted {
            let Some(name) = scope.store(&path) else {
                return Err(Refusal::Untraceable("a file name is not UTF-8".into()));
            };
            let state = if access.missing {
                // It may exist by now: made by the command, or behind its back.
                if !own(&path) && fs::symlink_metadata(&path).is_ok() {
                    changed.push(show(&path));
                }
                State::Missing
            } else {
                state_of(&path, 0)
            };
            if !access.missing && (state == State::Missing || replaced(&path, run.started)) {
                changed.push(show(&path));
            }
            // Someone may have swapped a directory above it.
            for dir in path.ancestors().skip(1) {
                if !dir.starts_with(&scope.root) || !seen.insert(dir.to_path_buf()) {
                    break;
                }
                if dirs.disturbed(dir) {
                    changed.push(show(dir));
                }
            }
            if access.listed && path != scope.temp && !own(&path) && dirs.disturbed(&path) {
                changed.push(show(&path));
            }
            // The temporary directory's own listing is everybody's noise.
            let names = if access.listed && !access.missing && path != scope.temp {
                match names_of(&path, scope, |p| trace.written.contains(p)) {
                    Some(n) => Some(n),
                    None => {
                        changed.push(show(&path));
                        None
                    }
                }
            } else {
                None
            };
            inputs.push(Input {
                path: name,
                state,
                names,
            });
        }
        if !changed.is_empty() {
            return Err(Refusal::Changed(changed));
        }
        // The repository's own files are the likeliest to change and the
        // cheapest to read: checking them first makes a miss fast.
        inputs.sort_by_key(|i| Path::new(&i.path).is_absolute());
        Ok(Pass {
            at: seconds(SystemTime::now()),
            seconds: run.seconds,
            commit: run.commit.clone(),
            inputs,
        })
    }

    /// The inputs that are no longer what they were, at most `limit`; none
    /// when the pass still holds.
    pub fn check(&self, files: &mut Files, limit: usize) -> Vec<String> {
        let root = files.scope.root.clone();
        let mut changed = Vec::new();
        for input in &self.inputs {
            let path = root.join(&input.path);
            let same = files.state(&path) == input.state
                && (input.names.is_none() || files.names(&path) == input.names);
            if !same {
                changed.push(if input.path.is_empty() {
                    ".".into()
                } else {
                    input.path.clone()
                });
                if changed.len() >= limit {
                    break;
                }
            }
        }
        changed
    }
}

/// Whether the file at `path`, or a link on the way to it, changed at or after
/// `start`.
fn replaced(path: &Path, start: SystemTime) -> bool {
    let mut at = path.to_path_buf();
    for _ in 0..=MAX_LINKS {
        let Ok(meta) = fs::symlink_metadata(&at) else {
            return false;
        };
        if !meta.is_dir() && changed_at(&meta).is_some_and(|t| t >= start) {
            return true;
        }
        if !meta.file_type().is_symlink() {
            return false;
        }
        let Ok(to) = fs::read_link(&at) else {
            return true;
        };
        at = at.parent().unwrap_or(Path::new("/")).join(to);
    }
    // A loop, and none of its links is new.
    false
}

/// Tells changes the command made in a directory from everybody else's.
struct Dirs<'a> {
    trace: &'a Trace,
    scope: &'a Scope,
    start: SystemTime,
    /// Directories the command changed something in.
    own: HashSet<&'a Path>,
}

impl<'a> Dirs<'a> {
    fn new(trace: &'a Trace, scope: &'a Scope, start: SystemTime) -> Self {
        let own = trace.written.iter().filter_map(|p| p.parent()).collect();
        Dirs {
            trace,
            scope,
            start,
            own,
        }
    }

    /// Whether somebody else added, removed or swapped names here during the
    /// run. A directory's time changes with its names; when the command itself
    /// or a cache explains that, only new entries can still show it.
    fn disturbed(&self, dir: &Path) -> bool {
        let late = |m: &fs::Metadata| changed_at(m).is_some_and(|t| t >= self.start);
        if !fs::symlink_metadata(dir).is_ok_and(|m| late(&m)) {
            return false;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return true;
        };
        let mut explained = self.own.contains(dir);
        for entry in entries.flatten() {
            let path = entry.path();
            // Not followed: the entry itself.
            if !entry.metadata().is_ok_and(|m| late(&m)) {
                continue;
            }
            if self.scope.is_scratch(&path) || self.scope.is_ignored(&path) {
                explained = true;
            } else if !self.trace.written.contains(&path) {
                // A new file; or a directory, which is late because it is new
                // or because of what the command did inside.
                let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                if !is_dir || self.disturbed(&path) {
                    return true;
                }
            }
        }
        !explained
    }
}

/// The interpreters a script's first line leads to, as written there.
fn interpreters(script: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut at = script.to_path_buf();
    // The kernel gives up after a few levels too.
    for _ in 0..5 {
        let Ok(mut file) = fs::File::open(&at) else {
            break;
        };
        let mut head = [0u8; 256];
        let n = file.read(&mut head).unwrap_or(0);
        let Some(line) = head[..n].strip_prefix(b"#!") else {
            break;
        };
        let line = line.split(|b| *b == b'\n').next().unwrap_or(b"");
        let line = String::from_utf8_lossy(line);
        let Some(path) = line.split_whitespace().next() else {
            break;
        };
        at = PathBuf::from(path);
        out.push(at.clone());
        if !at.is_absolute() {
            break;
        }
    }
    out
}

/// Whole seconds since 1970.
pub fn seconds(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Passes on disk: `<dir>/<key>/<id>.json`, one file each, so that jobs that
/// share a directory never overwrite each other's.
#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

/// What the store says about a command.
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    /// This pass still holds.
    Holds(Box<Pass>, PathBuf),
    /// Passes exist, and none holds; what changed since the closest one.
    Changed(Vec<String>),
    /// Only passes older than the limit.
    Expired,
    /// No pass of this command in this environment.
    Unknown,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Store { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The readable passes of a key, newest first. A damaged file is skipped:
    /// it only costs a run.
    fn passes(&self, key: &str) -> Vec<(PathBuf, Pass)> {
        let Ok(entries) = fs::read_dir(self.dir.join(key)) else {
            return Vec::new();
        };
        let mut out: Vec<(PathBuf, Pass)> = entries
            .filter_map(|e| {
                let path = e.ok()?.path();
                if path.extension()? != "json" {
                    return None;
                }
                let pass = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
                Some((path, pass))
            })
            .collect();
        out.sort_by(|a, b| b.1.at.cmp(&a.1.at).then_with(|| a.0.cmp(&b.0)));
        out
    }

    pub fn find(&self, key: &str, files: &mut Files, now: u64, max_age: u64) -> Lookup {
        let passes = self.passes(key);
        let any = !passes.is_empty();
        let mut changed: Option<Vec<String>> = None;
        for (path, pass) in passes {
            // One from the future comes from a wrong clock; don't trust it.
            if pass.at > now + 300 || now.saturating_sub(pass.at) > max_age {
                continue;
            }
            // Another pass is a better explanation only if it is closer.
            let diff = pass.check(files, changed.as_ref().map_or(50, Vec::len));
            if diff.is_empty() {
                return Lookup::Holds(Box::new(pass), path);
            }
            if changed.as_ref().map_or(true, |c| diff.len() < c.len()) {
                changed = Some(diff);
            }
        }
        match changed {
            Some(diff) => Lookup::Changed(diff),
            None if any => Lookup::Expired,
            None => Lookup::Unknown,
        }
    }

    /// Keep a pass, and drop the oldest ones beyond [`KEEP`].
    pub fn add(&self, key: &str, pass: &Pass) -> io::Result<()> {
        let dir = self.dir.join(key);
        fs::create_dir_all(&dir)?;
        let body = serde_json::to_vec(pass)?;
        let id = &hex(&Sha256::digest(&body))[..16];
        let tmp = dir.join(format!("{id}.{}.tmp", std::process::id()));
        fs::write(&tmp, &body)?;
        fs::rename(&tmp, dir.join(format!("{id}.json")))?;
        for (old, _) in self.passes(key).into_iter().skip(KEEP) {
            let _ = fs::remove_file(old);
        }
        Ok(())
    }

    /// Forget every pass of a command, after one of them proved wrong.
    pub fn forget(&self, key: &str) -> io::Result<()> {
        match fs::remove_dir_all(self.dir.join(key)) {
            Err(e) if !is_missing(&e) => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
