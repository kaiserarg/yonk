//! Heads-up scan (bead yonk-dff.28.3): turn this worktree's contract changes
//! into notes for the agents whose code uses the changed entities.
//!
//! The CLI combines [`scan`] (steps 1–4) with [`scan_incoming`] (step 5).
//!
//! 1. **Changes.** This worktree's tip plus its uncommitted edits, against
//!    the merge base of `HEAD` with the default branch: one `git diff
//!    --name-only`, one `git cat-file --batch` for the base blobs, then
//!    [`contract_changes`] per changed TypeScript/JavaScript, Python or Go
//!    file. No contract change: nothing else runs.
//! 2. **Targets.** Every other local worktree and local branch, found by
//!    [`radar::discover`](crate::radar) (the same way `yonk radar` finds its
//!    sources). Each target runs on its own thread and only looks at the
//!    files it changed itself since its merge base with the default branch
//!    (committed, uncommitted and untracked for worktrees): code it did not
//!    touch is the default branch's code, covered by step 4.
//! 3. **Uses.** One `git grep -l -w` per target, for all changed names at
//!    once, keeps only the files that mention one. Each of those is parsed
//!    once, and a mention counts only when it really refers to the changed
//!    entity: through an import of the changed file's module (a named import,
//!    possibly aliased, or a namespace/package import and `ns.name`; for
//!    JavaScript also a CommonJS `require` or `await import(..)`, bound by
//!    name, destructured or as a namespace object), or from
//!    inside the same module (the same file; the same directory for Go). A
//!    file that defines its own top-level entity of that name and does not
//!    import it is never reported. A member (`Class.method`) counts as
//!    `x.method` in files that import its class or module, unless the type
//!    of `x` is known from the file alone (a typed declaration or
//!    parameter, `new T()`, a literal, `this`/`self`, `this.field` from field and
//!    parameter-property annotations (an unannotated field also reads every
//!    write to a same-named property in the file; placeholder initialisers
//!    like `null` or `{}` leave it unknown), see the `receiver` module) and
//!    is neither the class nor one of its subtypes or supertypes; those are
//!    read from the target's files that mention the class (bead
//!    yonk-vrhj). An unknown type still counts. A removed or retyped field
//!    counts where the entity names it outside comments or may depend on
//!    its position. An added or newly
//!    required field counts at every use, since builders that never name it
//!    may break too. A Go import must name the changed package exactly when
//!    its `go.mod` can be read at the sender's merge base. Only uses the
//!    target wrote (against its merge base) become notes: those inside
//!    entities it added or changed, and those in unchanged entities that did
//!    not use the changed entity before, since only the import was edited.
//! 4. **Self notes.** The default branch's tip is scanned the same way
//!    (every file): each use there whose entity this worktree has not changed
//!    is a caller the agent has not updated yet, and becomes a note for the
//!    agent itself. A fields change makes no self note: any use of the type
//!    counts as a use, so most are code the change does not touch, and the
//!    sender's own compiler and tests cover its own struct.
//!
//! 5. **Incoming notes.** Check this worktree’s changed callers against other
//!    worktrees’ changes, including callers added after the sender scanned.
//!
//! Each hit becomes one [`Note`] per (changed entity, using entity).
//! For senders and recipients, the first live branch claim wins unless it
//! names the worktree itself. Otherwise use the worktree's `yonk.agent`,
//! then its path. Branches without worktrees use the claim or branch name.
//!
//! # Failure
//!
//! A target that can't be checked (unrelated history, a git error) is a
//! warning; a file that can't be parsed is skipped. A missed heads-up is
//! acceptable, a note about code that does not use the change is noise.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use tree_sitter::{Node, Tree};

use super::contract::{contract_changes, ContractChange, ContractKind, MAX_FILE_BYTES};
use super::queue::{Change, Note, NoteTarget};
use crate::claims::Claim;
use crate::parse::{parse_entities, parse_with_tree};
use crate::radar::{self, RadarError, Source, SourceKind};
use crate::{Entity, EntityKind, Language};

mod receiver; // bead yonk-vrhj

/// Version of the scan report's JSON.
pub const SCHEMA_VERSION: u32 = 1;

/// Errors that stop a scan. Problems with one target are warnings instead.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error(transparent)]
    Git(#[from] RadarError),
    #[error("no default branch: none of {0} exists locally")]
    NoDefaultBranch(String),
}

/// What to scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Any directory inside the worktree whose changes are scanned.
    pub repo: PathBuf,
    /// This agent's id: the sender of every note and the receiver of the
    /// self notes.
    pub agent: String,
    /// Unix seconds: the notes' creation time; also filters expired claims.
    pub now: u64,
    /// The default branch; `None` = `origin/HEAD`'s branch, else `main`,
    /// else `master`. Local refs only: `refs/heads/<name>`, else
    /// `refs/remotes/origin/<name>` as last fetched.
    pub default_branch: Option<String>,
}

/// One contract change of this worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScannedChange {
    /// Repo-relative path of the changed file.
    pub path: String,
    #[serde(flatten)]
    pub change: ContractChange,
}

/// How many targets were looked at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Targets {
    pub worktrees: usize,
    pub branches: usize,
}

/// Result of [`scan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanReport {
    pub version: u32,
    /// This worktree's branch, or `(detached)`.
    pub branch: String,
    pub default_branch: String,
    /// This worktree's contract changes.
    pub changes: Vec<ScannedChange>,
    /// Notes for other agents, sorted by agent then id.
    pub notes: Vec<Note>,
    /// Notes for this agent: call sites on the default branch's tip that it
    /// has not updated. A fields change makes none: any use of the type
    /// counts as a use, so most are code the change does not touch.
    pub self_notes: Vec<Note>,
    pub targets: Targets,
    /// Targets that could not be checked.
    pub warnings: Vec<String>,
}

/// Scan the other worktrees and branches for uses of what this worktree
/// changed.
pub fn scan(opts: &ScanOptions) -> Result<ScanReport, ScanError> {
    let disc = radar::discover(&opts.repo)?;
    let top = disc.top.as_path();
    let (default_name, default_tip) = default_branch(top, opts.default_branch.as_deref())?;
    let my_branch = disc
        .my_branch
        .clone()
        .unwrap_or_else(|| "(detached)".to_string());
    let mut report = ScanReport {
        version: SCHEMA_VERSION,
        branch: my_branch.clone(),
        default_branch: default_name.clone(),
        changes: Vec::new(),
        notes: Vec::new(),
        self_notes: Vec::new(),
        targets: Targets::default(),
        warnings: Vec::new(),
    };

    // 1. My contract changes.
    let base = merge_base(top, &disc.head, &default_tip)?;
    report.changes = my_changes(top, &base)?;
    if report.changes.is_empty() {
        return Ok(report);
    }
    let wanted = Wanted::from_changes(&report.changes).with_go_modules(top, &base);

    // 2. Targets: other worktrees, and local branches with their own
    // commits (the default branch is the self scan).
    let targets: Vec<&Source> = disc
        .sources
        .iter()
        .filter(|s| {
            s.kind == SourceKind::Worktree || (s.branch != default_name && s.tip != default_tip)
        })
        .collect();
    report.targets = Targets {
        worktrees: targets
            .iter()
            .filter(|s| s.kind == SourceKind::Worktree)
            .count(),
        branches: targets
            .iter()
            .filter(|s| s.kind == SourceKind::Branch)
            .count(),
    };
    let claims = radar::live_claims(Path::new(&disc.common), opts.now, &mut report.warnings);
    let ctx = Ctx {
        top,
        default_tip: &default_tip,
        wanted: &wanted,
        changes: &report.changes,
        opts,
        from_branch: &my_branch,
    };

    // 3 and 4, one thread per target plus one for the self scan.
    let (results, mine) = std::thread::scope(|s| {
        let handles: Vec<_> = targets
            .iter()
            .map(|src| s.spawn(|| ctx.target(src, &agent_for(&claims, src))))
            .collect();
        let mine = s.spawn(|| ctx.self_notes());
        let results: Vec<Result<Vec<Note>, String>> = handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("heads-up thread panicked".to_string()))
            })
            .collect();
        let mine = mine
            .join()
            .unwrap_or_else(|_| Err("heads-up thread panicked".to_string()));
        (results, mine)
    });
    for r in results {
        match r {
            Ok(notes) => report.notes.extend(notes),
            Err(w) => report.warnings.push(w),
        }
    }
    match mine {
        Ok(notes) => report.self_notes = notes,
        Err(w) => report.warnings.push(w),
    }
    report
        .notes
        .sort_by(|a, b| (&a.to_agent, &a.id).cmp(&(&b.to_agent, &b.id)));
    report.self_notes.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(report)
}

/// Notes for callers written in this worktree and any sender failures.
#[derive(Debug, Default)]
pub struct IncomingReport {
    pub notes: Vec<Note>,
    pub warnings: Vec<String>,
}

/// Look for changes that other worktrees made before our callers existed.
pub fn scan_incoming(opts: &ScanOptions) -> Result<IncomingReport, ScanError> {
    let disc = radar::discover(&opts.repo)?;
    let (_, default_tip) = default_branch(&disc.top, opts.default_branch.as_deref())?;
    let target = Source {
        kind: SourceKind::Worktree,
        branch: disc.my_branch.unwrap_or_else(|| "(detached)".into()),
        worktree: Some(disc.top),
        tip: disc.head,
    };
    let mut report = IncomingReport::default();
    let claims = radar::live_claims(Path::new(&disc.common), opts.now, &mut report.warnings);
    let check = |src: &Source, top: &Path| {
        let warn = |e: RadarError| format!("worktree {}: {e}", src.branch);
        let base = merge_base(top, &src.tip, &default_tip).map_err(warn)?;
        let changes = my_changes(top, &base).map_err(warn)?;
        if changes.is_empty() {
            return Ok(Vec::new());
        }
        let sender = ScanOptions {
            repo: top.to_owned(),
            agent: agent_for(&claims, src),
            ..opts.clone()
        };
        Ctx {
            top,
            default_tip: &default_tip,
            wanted: &Wanted::from_changes(&changes).with_go_modules(top, &base),
            changes: &changes,
            opts: &sender,
            from_branch: &src.branch,
        }
        .target(&target, &opts.agent)
    };
    // Discovery already excludes our own canonical worktree path.
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for src in &disc.sources {
            if let Some(top) = &src.worktree {
                handles.push(scope.spawn(|| check(src, top)));
            }
        }
        for handle in handles {
            match handle.join() {
                Ok(Ok(notes)) => report.notes.extend(notes),
                Ok(Err(w)) => report.warnings.push(w),
                Err(_) => report.warnings.push("heads-up thread panicked".into()),
            }
        }
    });
    report.notes.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(report)
}

// ---------------------------------------------------------------------------
// Default branch, merge base, my changes.

/// The default branch's name and tip commit.
fn default_branch(top: &Path, name: Option<&str>) -> Result<(String, String), ScanError> {
    let mut candidates: Vec<String> = Vec::new();
    match name {
        Some(n) => candidates.push(n.to_string()),
        None => {
            // `origin/HEAD` names the remote's default branch when cloned.
            if let Ok(out) = radar::git(
                top,
                &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"],
                None,
            ) {
                let r = String::from_utf8_lossy(&out);
                if let Some(n) = r.trim().strip_prefix("refs/remotes/origin/") {
                    candidates.push(n.to_string());
                }
            }
            for n in ["main", "master"] {
                if !candidates.iter().any(|c| c == n) {
                    candidates.push(n.to_string());
                }
            }
        }
    }
    let mut args = vec![
        "for-each-ref".to_string(),
        "--format=%(objectname) %(refname)".to_string(),
    ];
    for c in &candidates {
        args.push(format!("refs/heads/{c}"));
        args.push(format!("refs/remotes/origin/{c}"));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let refs: HashMap<String, String> = radar::git_lines(top, &args)?
        .into_iter()
        .filter_map(|l| {
            l.split_once(' ')
                .map(|(o, r)| (r.to_string(), o.to_string()))
        })
        .collect();
    for c in &candidates {
        for r in [
            format!("refs/heads/{c}"),
            format!("refs/remotes/origin/{c}"),
        ] {
            if let Some(tip) = refs.get(&r) {
                return Ok((c.clone(), tip.clone()));
            }
        }
    }
    Err(ScanError::NoDefaultBranch(candidates.join(", ")))
}

fn merge_base(dir: &Path, a: &str, b: &str) -> Result<String, RadarError> {
    let out = radar::git(dir, &["merge-base", a, b], None)?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// The language family a file is read in, when heads-ups support it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Fam {
    Ts,
    Py,
    Go,
}

fn fam_of(path: &str) -> Option<(Language, Fam)> {
    let lang = Language::from_path(Path::new(path))?;
    let fam =
        if lang == Language::TypeScript || lang == Language::Tsx || lang == Language::JavaScript {
            Fam::Ts
        } else if lang == Language::Python {
            Fam::Py
        } else if lang == Language::Go {
            Fam::Go
        } else {
            return None;
        };
    Some((lang, fam))
}

/// Paths from NUL-separated git output, keeping only supported files that
/// are safe to put on a `cat-file --batch` line.
fn supported_paths(out: &[u8]) -> Vec<String> {
    out.split(|&b| b == 0)
        .filter_map(|p| std::str::from_utf8(p).ok())
        .filter(|p| !p.is_empty() && !p.contains(['\n', '\r']) && fam_of(p).is_some())
        .map(str::to_string)
        .collect()
}

/// Contract changes of this worktree (tip plus uncommitted edits) against
/// `base`. New files are skipped: they break nobody.
fn my_changes(top: &Path, base: &str) -> Result<Vec<ScannedChange>, RadarError> {
    let out = radar::git(
        top,
        &["diff", "--name-only", "-z", "--no-renames", base, "--"],
        None,
    )?;
    let paths = supported_paths(&out);
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let blobs = cat_blobs(top, paths.iter().map(|p| format!("{base}:{p}")))?;
    let mut changes = Vec::new();
    for (path, base_blob) in paths.iter().zip(blobs) {
        let Some(base_src) = base_blob.and_then(|b| String::from_utf8(b).ok()) else {
            continue;
        };
        let tip_src = match read_file(&top.join(path)) {
            Ok(Some(s)) => s,
            Ok(None) => String::new(), // deleted: every entity is removed
            Err(()) => continue,
        };
        let found = contract_changes(path, &base_src, &tip_src, None).unwrap_or_default();
        changes.extend(found.into_iter().map(|change| ScannedChange {
            path: path.clone(),
            change,
        }));
    }
    Ok(changes)
}

/// A file from disk: `Ok(None)` when missing, `Err` when unreadable, not
/// UTF-8 or too big.
fn read_file(path: &Path) -> Result<Option<String>, ()> {
    match std::fs::read(path) {
        Ok(b) if b.len() <= MAX_FILE_BYTES => String::from_utf8(b).map(Some).map_err(|_| ()),
        Ok(_) => Err(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Blobs named `rev:path`, in order, from one `git cat-file --batch`.
fn cat_blobs(
    dir: &Path,
    names: impl Iterator<Item = String>,
) -> Result<Vec<Option<Vec<u8>>>, RadarError> {
    let mut input = String::new();
    let mut count = 0;
    for n in names {
        input.push_str(&n);
        input.push('\n');
        count += 1;
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let out = cat_batch(dir, input.as_bytes())?;
    radar::parse_batch(&out, count)
}

/// `git cat-file --batch`, with its input written on a helper thread: many
/// names may not fit in the pipe buffer before git starts answering.
fn cat_batch(dir: &Path, input: &[u8]) -> Result<Vec<u8>, RadarError> {
    use std::io::Write;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["cat-file", "--batch"])
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RadarError::Spawn)?;
    let pipe = child.stdin.take();
    let out = std::thread::scope(|s| {
        s.spawn(move || {
            if let Some(mut pipe) = pipe {
                let _ = pipe.write_all(input);
            }
        });
        child.wait_with_output()
    })
    .map_err(RadarError::Spawn)?;
    if !out.status.success() {
        return Err(RadarError::Git {
            args: "cat-file --batch".to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out.stdout)
}

/// `git grep -l -z -w -F -I` for `names` in `dir` (the worktree, with
/// untracked files, when `rev` is `None`; else the tree of `rev`), limited
/// to `paths` when given. Returns the matching paths. Exit status 1 (no
/// match) is an empty list.
fn grep(
    dir: &Path,
    rev: Option<&str>,
    names: &BTreeSet<&str>,
    paths: Option<&[String]>,
) -> Result<Vec<String>, RadarError> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["--literal-pathspecs", "grep", "-l", "-z", "-w", "-F", "-I"])
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    if rev.is_none() {
        cmd.arg("--untracked");
    }
    for n in names {
        cmd.arg("-e").arg(n);
    }
    if let Some(rev) = rev {
        cmd.arg(rev);
    }
    cmd.arg("--");
    if let Some(paths) = paths {
        cmd.args(paths);
    }
    let out = cmd.output().map_err(RadarError::Spawn)?;
    match out.status.code() {
        Some(0) => {}
        Some(1) if out.stderr.is_empty() => return Ok(Vec::new()),
        _ => {
            return Err(RadarError::Git {
                args: "grep".to_string(),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            })
        }
    }
    let prefix = rev.map(|r| format!("{r}:"));
    Ok(out
        .stdout
        .split(|&b| b == 0)
        .filter_map(|p| std::str::from_utf8(p).ok())
        .filter_map(|p| match &prefix {
            Some(pre) => p.strip_prefix(pre.as_str()),
            None => Some(p),
        })
        .filter(|p| !p.is_empty() && !p.contains(['\n', '\r']))
        .map(str::to_string)
        .collect())
}

// ---------------------------------------------------------------------------
// What to look for.

/// One changed entity, as searched for in other files.
#[derive(Debug, Clone)]
struct Want {
    /// Index into the report's changes.
    change: usize,
    /// Path of the changed file.
    path: String,
    fam: Fam,
    /// Full entity name (`Class.method`).
    entity: String,
    /// The identifier used at call sites (`method`).
    simple: String,
    /// The owning class or type of a member, by its simple name.
    owner: Option<String>,
    /// Removed or retyped fields to check alongside positional uses.
    fields: Option<Vec<String>>,
    /// Go: the import path of the changed package, when its `go.mod` could
    /// be read (see [`Wanted::with_go_modules`]).
    go_import: Option<String>,
}

impl Want {
    /// Whether the module specifier `spec`, written in the file at
    /// `importer`, names the changed file's module.
    fn imported_by(&self, importer: &str, spec: &str) -> bool {
        match &self.go_import {
            Some(import) => spec == import,
            None => module_matches(self.fam, importer, spec, &self.path),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Wanted {
    wants: Vec<Want>,
    /// Every simple name, for `git grep`.
    names: BTreeSet<String>,
}

impl Wanted {
    fn from_changes(changes: &[ScannedChange]) -> Self {
        let mut w = Wanted::default();
        for (i, c) in changes.iter().enumerate() {
            let Some((_, fam)) = fam_of(&c.path) else {
                continue;
            };
            let name = strip_dup_suffix(&c.change.entity);
            let (owner, simple) = match name.rsplit_once('.') {
                Some((o, s)) => (Some(o.rsplit(['.', '/']).next().unwrap_or(o)), s),
                None => (None, name.rsplit('/').next().unwrap_or(name)),
            };
            if !is_ident(simple) || owner.is_some_and(|o| !is_ident(o)) {
                continue;
            }
            w.names.insert(simple.to_string());
            w.wants.push(Want {
                change: i,
                path: c.path.clone(),
                fam,
                entity: c.change.entity.clone(),
                simple: simple.to_string(),
                owner: owner.map(str::to_string),
                fields: c.change.fields.clone(),
                go_import: None,
            });
        }
        w
    }

    /// Read the import path of each changed Go package from the nearest
    /// `go.mod` above it in `rev`: other packages, here or in another
    /// module, may be in a directory of the same name. Without a readable
    /// `go.mod` an import still matches by its trailing path.
    fn with_go_modules(mut self, dir: &Path, rev: &str) -> Self {
        let mut roots: BTreeSet<&str> = BTreeSet::new();
        for w in self.wants.iter().filter(|w| w.fam == Fam::Go) {
            roots.extend(ancestors(parent_dir(&w.path)));
        }
        let names = roots.iter().map(|d| match *d {
            "" => format!("{rev}:go.mod"),
            d => format!("{rev}:{d}/go.mod"),
        });
        let Ok(blobs) = cat_blobs(dir, names) else {
            return self;
        };
        // A `go.mod` that names no module still ends the search.
        let modules: HashMap<String, Option<String>> = roots
            .iter()
            .zip(blobs)
            .filter_map(|(d, b)| {
                let text = String::from_utf8(b?).ok();
                Some((d.to_string(), text.as_deref().and_then(go_module)))
            })
            .collect();
        for w in self.wants.iter_mut().filter(|w| w.fam == Fam::Go) {
            let pkg = parent_dir(&w.path);
            let found = ancestors(pkg).find_map(|d| Some((d, modules.get(d)?)));
            let Some((root, Some(module))) = found else {
                continue;
            };
            let below = pkg.strip_prefix(root).unwrap_or(pkg);
            w.go_import = Some(match below.trim_start_matches('/') {
                "" => module.clone(),
                below => format!("{module}/{below}"),
            });
        }
        self
    }

    fn names(&self) -> BTreeSet<&str> {
        self.names.iter().map(String::as_str).collect()
    }

    fn any_in(&self, fam: Fam) -> bool {
        self.wants.iter().any(|w| w.fam == fam)
    }
}

/// `foo#2` -> `foo` (the parser's suffix for repeated keys).
fn strip_dup_suffix(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    }
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

// ---------------------------------------------------------------------------
// Per target.

struct Ctx<'a> {
    top: &'a Path,
    default_tip: &'a str,
    wanted: &'a Wanted,
    changes: &'a [ScannedChange],
    opts: &'a ScanOptions,
    from_branch: &'a str,
}

/// A use of a changed entity in one file version.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Use {
    /// Index into the report's changes.
    change: usize,
    /// The using entity's name, or `(top level)`.
    entity: String,
    /// The using entity's text (for unchanged checks).
    text: String,
    /// 1-based line of the first use.
    line: u32,
}

impl Use {
    /// Whether `old`, from another version of the file, is this use.
    /// Top-level uses share one name, so there the line's text tells.
    fn same_use(&self, old: &Use) -> bool {
        self.change == old.change
            && self.entity == old.entity
            && (self.entity != TOP_LEVEL || self.text.trim() == old.text.trim())
    }
}

const TOP_LEVEL: &str = "(top level)";

impl Ctx<'_> {
    fn target(&self, src: &Source, agent: &str) -> Result<Vec<Note>, String> {
        let label = match src.kind {
            SourceKind::Worktree => "worktree",
            _ => "branch",
        };
        let warn = |e: RadarError| format!("{label} {}: {e}", src.branch);
        let base = merge_base(self.top, &src.tip, self.default_tip).map_err(warn)?;
        // Files the target changed itself.
        let paths = match &src.worktree {
            Some(wt) => {
                let mut out = radar::git(
                    wt,
                    &["diff", "--name-only", "-z", "--no-renames", &base, "--"],
                    None,
                )
                .map_err(warn)?;
                out.push(0);
                out.extend(
                    radar::git(wt, &["ls-files", "-z", "-o", "--exclude-standard"], None)
                        .map_err(warn)?,
                );
                supported_paths(&out)
            }
            None if base == src.tip => Vec::new(),
            None => supported_paths(
                &radar::git(
                    self.top,
                    &[
                        "diff",
                        "--name-only",
                        "-z",
                        "--no-renames",
                        &base,
                        &src.tip,
                        "--",
                    ],
                    None,
                )
                .map_err(warn)?,
            ),
        };
        let paths: Vec<String> = paths
            .into_iter()
            .filter(|p| fam_of(p).is_some_and(|(_, f)| self.wanted.any_in(f)))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let names = self.wanted.names();
        let hits = match &src.worktree {
            Some(wt) => grep(wt, None, &names, Some(&paths)),
            None => grep(self.top, Some(&src.tip), &names, Some(&paths)),
        }
        .map_err(warn)?;
        if hits.is_empty() {
            return Ok(Vec::new());
        }
        // Tip versions (from disk for a worktree) and base versions.
        let mut names_in = Vec::new();
        if src.worktree.is_none() {
            names_in.extend(hits.iter().map(|p| format!("{}:{p}", src.tip)));
        }
        names_in.extend(hits.iter().map(|p| format!("{base}:{p}")));
        let mut blobs = cat_blobs(self.top, names_in.into_iter()).map_err(warn)?;
        let base_blobs = blobs.split_off(blobs.len() - hits.len());

        let hier = match &src.worktree {
            Some(wt) => Hierarchy::new(self.wanted, wt, None),
            None => Hierarchy::new(self.wanted, self.top, Some(&src.tip)),
        };
        let mut notes = Vec::new();
        for (i, path) in hits.iter().enumerate() {
            let tip_src = match &src.worktree {
                Some(wt) => read_file(&wt.join(path)).ok().flatten(),
                None => blobs[i].take().and_then(|b| String::from_utf8(b).ok()),
            };
            let Some(tip_src) = tip_src else { continue };
            let uses = file_uses(path, &tip_src, self.wanted, &hier);
            if uses.is_empty() {
                continue;
            }
            let base_src = base_blobs[i]
                .as_ref()
                .and_then(|b| std::str::from_utf8(b).ok());
            let old = EntityTexts::new(path, base_src);
            let old_uses = OnceCell::new();
            for u in uses {
                // Only uses the target wrote: in code new or changed since
                // its base, or in old code that an edited import now points
                // at the changed module.
                if old.unchanged(&u)
                    && old_uses
                        .get_or_init(|| {
                            file_uses(path, base_src.unwrap_or_default(), self.wanted, &hier)
                        })
                        .iter()
                        .any(|o| u.same_use(o))
                {
                    continue;
                }
                notes.push(self.note(agent, path, &u));
            }
        }
        Ok(notes)
    }

    /// Uses on the default branch's tip in entities this worktree left as
    /// they are there: callers it has not updated, except for a fields
    /// change, where any use of the type counts and most use nothing the
    /// change touched.
    fn self_notes(&self) -> Result<Vec<Note>, String> {
        let warn = |e: RadarError| format!("default branch: {e}");
        let names = self.wanted.names();
        let hits: Vec<String> = grep(self.top, Some(self.default_tip), &names, None)
            .map_err(warn)?
            .into_iter()
            .filter(|p| fam_of(p).is_some_and(|(_, f)| self.wanted.any_in(f)))
            .collect();
        let blobs = cat_blobs(
            self.top,
            hits.iter().map(|p| format!("{}:{p}", self.default_tip)),
        )
        .map_err(warn)?;
        let hier = Hierarchy::new(self.wanted, self.top, Some(self.default_tip));
        let mut notes = Vec::new();
        for (path, blob) in hits.iter().zip(blobs) {
            let Some(src) = blob.and_then(|b| String::from_utf8(b).ok()) else {
                continue;
            };
            let uses = file_uses(path, &src, self.wanted, &hier);
            if uses.is_empty() {
                continue;
            }
            let mine = match read_file(&self.top.join(path)) {
                Ok(Some(s)) => s,
                Ok(None) => continue, // I deleted the file
                Err(()) => String::new(),
            };
            let now = EntityTexts::new(path, Some(&mine));
            for u in uses {
                // A fields change makes no self note: any use of the type
                // counts as a use, so most are code the change does not
                // touch, and this worktree's own compiler and tests cover
                // its own struct. Other kinds still do.
                if self.changes[u.change].change.kind == ContractKind::Fields {
                    continue;
                }
                // A caller I changed is one I updated (or removed).
                if !now.parsed || now.unchanged(&u) {
                    notes.push(self.note(&self.opts.agent, path, &u));
                }
            }
        }
        Ok(notes)
    }

    fn note(&self, to: &str, path: &str, u: &Use) -> Note {
        let c = &self.changes[u.change];
        let after = match (&c.change.after, c.change.kind) {
            (None, ContractKind::Renamed) => c.change.new_name.clone(),
            (a, _) => a.clone(),
        };
        Note::new(
            to,
            &self.opts.agent,
            self.from_branch,
            Change {
                entity: format!("{}::{}", c.path, c.change.entity),
                kind: c.change.kind.name().to_string(),
                before: c.change.before.clone(),
                after,
            },
            NoteTarget {
                entity: format!("{path}::{}", u.entity),
                line: Some(u.line),
            },
            self.opts.now,
        )
    }
}

/// Auto-claims can spell the same worktree path through a symlink. An unnamed
/// agent's claim has its clone's random id after the path (`<path>#<12 hex>`).
fn is_path_id(agent: &str, wt: &Path) -> bool {
    let agent = match agent.rsplit_once('#') {
        Some((path, id)) if id.len() == 12 && id.bytes().all(|b| b.is_ascii_hexdigit()) => path,
        _ => agent,
    };
    if agent.is_empty() {
        return false;
    }
    let path = Path::new(agent);
    path == wt || matches!((path.canonicalize(), wt.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Prefer the first live claim unless it identifies the worktree by path.
/// Fall back to `yonk.agent`, then the path, or the branch name without a worktree.
fn agent_for(claims: &[Claim], src: &Source) -> String {
    let claim = claims.iter().find(|c| c.branch == src.branch);
    let Some(wt) = &src.worktree else {
        return claim.map_or_else(|| src.branch.clone(), |c| c.agent.clone());
    };
    if let Some(c) = claim.filter(|c| !is_path_id(&c.agent, wt)) {
        return c.agent.clone();
    }
    worktree_agent(wt).unwrap_or_else(|| wt.display().to_string())
}

/// `yonk.agent` from a worktree's own `config.worktree`, if set.
fn worktree_agent(wt: &Path) -> Option<String> {
    let dot_git = wt.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let dir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
        if dir.is_absolute() {
            dir
        } else {
            wt.join(dir)
        }
    };
    let file = git_dir.join("config.worktree");
    if !file.is_file() {
        return None;
    }
    let file = file.to_str()?;
    let out = radar::git(wt, &["config", "--file", file, "--get", "yonk.agent"], None).ok()?;
    let agent = String::from_utf8_lossy(&out).trim().to_string();
    (!agent.is_empty()).then_some(agent)
}

/// Entity texts of one file version, to tell whether a use's entity changed.
struct EntityTexts {
    /// False when the version is missing or does not parse.
    parsed: bool,
    texts: HashMap<String, String>,
    /// Lines outside named entities, trimmed.
    loose: HashSet<String>,
}

impl EntityTexts {
    fn new(path: &str, src: Option<&str>) -> Self {
        let mut out = EntityTexts {
            parsed: false,
            texts: HashMap::new(),
            loose: HashSet::new(),
        };
        let (Some(src), Some((lang, _))) = (src, fam_of(path)) else {
            return out;
        };
        let Ok(entities) = parse_entities(lang, src) else {
            return out;
        };
        out.parsed = true;
        for e in &entities {
            let text = src.get(e.span.clone()).unwrap_or_default();
            if e.kind == EntityKind::Interstitial {
                out.loose.extend(text.lines().map(|l| l.trim().to_string()));
            } else {
                out.texts.insert(e.name.clone(), text.to_string());
            }
        }
        out
    }

    /// Whether `u`'s entity is in this version with the same text.
    fn unchanged(&self, u: &Use) -> bool {
        if !self.parsed {
            return false;
        }
        if u.entity == TOP_LEVEL {
            return self.loose.contains(u.text.trim());
        }
        self.texts.get(&u.entity) == Some(&u.text)
    }
}

// ---------------------------------------------------------------------------
// Type relations.

/// Tells whether a type name may be a member owner, or a subtype or
/// supertype of it.
trait Related {
    fn related(&self, fam: Fam, owner: &str, name: &str) -> bool;
}

/// Name -> related names, per (family, owner); `None` when the relations
/// could not all be read (then every type is related).
type Relations = Option<HashMap<(Fam, String), HashSet<String>>>;

/// The type relations of one tree (a worktree on disk, or a commit), read
/// the first time a use needs them: the files that mention a member owner
/// (one `git grep`) declare its subtypes and supertypes; the names found
/// are searched in turn, a few rounds deep.
struct Hierarchy<'a> {
    owners: Vec<(Fam, &'a str)>,
    dir: &'a Path,
    rev: Option<&'a str>,
    built: OnceCell<Relations>,
}

/// Search rounds for subtypes of subtypes; deeper hierarchies make every
/// type related.
const HIERARCHY_ROUNDS: usize = 4;

impl<'a> Hierarchy<'a> {
    fn new(wanted: &'a Wanted, dir: &'a Path, rev: Option<&'a str>) -> Self {
        let mut owners: Vec<(Fam, &str)> = wanted
            .wants
            .iter()
            .filter_map(|w| w.owner.as_deref().map(|o| (w.fam, o)))
            .collect();
        owners.sort_unstable_by_key(|&(f, o)| (f as u8, o));
        owners.dedup();
        Hierarchy {
            owners,
            dir,
            rev,
            built: OnceCell::new(),
        }
    }

    fn build(&self) -> Relations {
        let fams: HashSet<Fam> = self.owners.iter().map(|&(f, _)| f).collect();
        let mut decls: HashMap<Fam, Vec<(String, Vec<String>)>> = HashMap::new();
        let mut parsed: HashSet<String> = HashSet::new();
        let mut searched: BTreeSet<String> = BTreeSet::new();
        let mut frontier: BTreeSet<String> =
            self.owners.iter().map(|&(_, o)| o.to_string()).collect();
        let mut rel: HashMap<(Fam, String), HashSet<String>> = HashMap::new();
        for _ in 0..HIERARCHY_ROUNDS {
            if frontier.is_empty() {
                break;
            }
            let names: BTreeSet<&str> = frontier.iter().map(String::as_str).collect();
            let files = load_mentions(self.dir, self.rev, &names, &fams).ok()?;
            searched.append(&mut frontier);
            for (path, src) in files {
                if !parsed.insert(path.clone()) {
                    continue;
                }
                let (lang, fam) = fam_of(&path)?;
                // A file we can't read could declare a subtype.
                let tree = parse_with_tree(lang, &src).ok()?;
                decls.entry(fam).or_default().extend(receiver::type_decls(
                    fam,
                    tree.tree.root_node(),
                    &src,
                ));
            }
            rel = self
                .owners
                .iter()
                .map(|&(f, o)| {
                    let d = decls.get(&f).map_or(&[][..], Vec::as_slice);
                    ((f, o.to_string()), receiver::related_names(o, d))
                })
                .collect();
            frontier = rel
                .values()
                .flatten()
                .filter(|n| is_ident(n) && !searched.contains(*n))
                .cloned()
                .collect();
        }
        frontier.is_empty().then_some(rel)
    }
}

impl Related for Hierarchy<'_> {
    fn related(&self, fam: Fam, owner: &str, name: &str) -> bool {
        match self.built.get_or_init(|| self.build()) {
            Some(rel) => rel
                .get(&(fam, owner.to_string()))
                .map_or(true, |r| r.contains(name)),
            None => true,
        }
    }
}

/// The supported files of `fams` in a tree that mention one of `names`, with
/// their text. `Err` when one can't be read.
fn load_mentions(
    dir: &Path,
    rev: Option<&str>,
    names: &BTreeSet<&str>,
    fams: &HashSet<Fam>,
) -> Result<Vec<(String, String)>, ()> {
    let paths: Vec<String> = grep(dir, rev, names, None)
        .map_err(|_| ())?
        .into_iter()
        .filter(|p| fam_of(p).is_some_and(|(_, f)| fams.contains(&f)))
        .collect();
    let mut out = Vec::with_capacity(paths.len());
    match rev {
        None => {
            for p in paths {
                if let Some(text) = read_file(&dir.join(&p))? {
                    out.push((p, text));
                }
            }
        }
        Some(rev) => {
            let blobs =
                cat_blobs(dir, paths.iter().map(|p| format!("{rev}:{p}"))).map_err(|_| ())?;
            for (p, b) in paths.into_iter().zip(blobs) {
                if let Some(b) = b {
                    if b.len() > MAX_FILE_BYTES {
                        return Err(());
                    }
                    out.push((p, String::from_utf8(b).map_err(|_| ())?));
                }
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Uses in one file.

/// Names an import binds in a file.
#[derive(Debug)]
struct Binding<'a> {
    /// The local name, or the access path of a module (`a.b` for Python's
    /// `import a.b`).
    local: &'a str,
    /// The imported name; `None` when the binding is the module itself.
    imported: Option<&'a str>,
    /// The module specifier, as written (quotes removed).
    module: &'a str,
}

/// `obj.prop`: a member access, a qualified type or a package selector.
#[derive(Debug)]
struct Qualified<'a> {
    object: &'a str,
    /// The `obj` node.
    node: Node<'a>,
    prop: &'a str,
    offset: usize,
}

/// Uses of the changed entities in `src` (the file at `path`): one per
/// (change, using entity), at its first line. Parses `src` once.
fn file_uses(path: &str, src: &str, wanted: &Wanted, hier: &dyn Related) -> Vec<Use> {
    let Some((lang, fam)) = fam_of(path) else {
        return Vec::new();
    };
    let wants: Vec<&Want> = wanted.wants.iter().filter(|w| w.fam == fam).collect();
    if wants.is_empty() || src.len() > MAX_FILE_BYTES {
        return Vec::new();
    }
    let Ok(parsed) = parse_with_tree(lang, src) else {
        return Vec::new();
    };
    let simple: HashSet<&str> = wants.iter().map(|w| w.simple.as_str()).collect();
    let scan = walk_file(
        fam,
        &parsed.tree,
        src,
        &simple,
        wants.iter().any(|w| w.fields.is_some()),
    );
    let defined: HashSet<&str> = parsed
        .entities
        .iter()
        .filter(|e| {
            !matches!(
                e.kind,
                EntityKind::Interstitial | EntityKind::Import | EntityKind::Statement
            )
        })
        // `const pay = require('./billing').charge` is an import, not a
        // local definition of `pay`.
        .filter(|e| {
            !(e.kind == EntityKind::Constant
                && scan
                    .requires
                    .iter()
                    .any(|r| e.span.start <= r.start && r.end <= e.span.end))
        })
        .map(|e| strip_dup_suffix(&e.name))
        .filter(|n| !n.contains(['.', '/']))
        .collect();
    let in_import = |o: usize| scan.imports.iter().any(|r| r.contains(&o));

    // For each want: the bare local names and the namespace objects that
    // reach it, and whether its members are visible.
    let mut offsets: Vec<(usize, usize)> = Vec::new(); // (want index, offset)
    let mut bare_names: Vec<&str> = Vec::new();
    let mut bare_for: Vec<(usize, &str)> = Vec::new();
    // Member uses to check by receiver type: (want index, qualified index).
    let mut members: Vec<(usize, usize)> = Vec::new();
    for (wi, w) in wants.iter().enumerate() {
        let same = same_module(fam, path, &w.path);
        let module_of = |b: &Binding| -> bool {
            match b.imported {
                None => w.imported_by(path, b.module),
                // Python's `from pkg import billing` binds a module too.
                Some(x) => fam == Fam::Py && w.imported_by(path, &py_join(b.module, x)),
            }
        };
        let namespaces: Vec<&str> = scan
            .bindings
            .iter()
            .filter(|b| module_of(b))
            .map(|b| b.local)
            .collect();
        match &w.owner {
            None => {
                let mut locals: Vec<&str> = scan
                    .bindings
                    .iter()
                    .filter(|b| {
                        b.imported == Some(w.simple.as_str()) && w.imported_by(path, b.module)
                    })
                    .map(|b| b.local)
                    .collect();
                if same {
                    locals.push(&w.simple);
                } else {
                    // A local definition of that name shadows nothing
                    // imported: then the file does not import it.
                    locals.retain(|l| !defined.contains(l));
                }
                for l in locals {
                    bare_names.push(l);
                    bare_for.push((wi, l));
                }
                for q in &scan.qualified {
                    if q.prop == w.simple && namespaces.contains(&q.object) {
                        offsets.push((wi, q.offset));
                    }
                }
            }
            Some(owner) => {
                let visible = same
                    || !namespaces.is_empty()
                    || scan.bindings.iter().any(|b| {
                        b.imported == Some(owner.as_str()) && w.imported_by(path, b.module)
                    });
                if visible {
                    for (qi, q) in scan.qualified.iter().enumerate() {
                        if q.prop == w.simple {
                            members.push((wi, qi));
                        }
                    }
                }
            }
        }
    }
    if !members.is_empty() {
        // `x.method` counts unless `x`'s type is known and unrelated to
        // the member's owner.
        let mut objs: Vec<usize> = members.iter().map(|&(_, qi)| qi).collect();
        objs.sort_unstable();
        objs.dedup();
        let nodes: Vec<Node> = objs.iter().map(|&qi| scan.qualified[qi].node).collect();
        let modules: HashSet<&str> = scan
            .bindings
            .iter()
            .filter(|b| b.imported.is_none())
            .map(|b| b.local)
            .collect();
        let tys = receiver::receiver_types(fam, parsed.tree.root_node(), src, &nodes, &modules);
        for (wi, qi) in members {
            let w = wants[wi];
            let Some(owner) = w.owner.as_deref() else {
                continue;
            };
            let Some(t) = objs.binary_search(&qi).ok().and_then(|i| tys.get(i)) else {
                continue;
            };
            if receiver::keep(fam, t, owner, |n| hier.related(fam, owner, n)) {
                offsets.push((wi, scan.qualified[qi].offset));
            }
        }
    }
    if !bare_names.is_empty() {
        bare_names.sort_unstable();
        bare_names.dedup();
        if let Some(found) = crate::checks::bare_uses(lang, &parsed.tree, src, &bare_names) {
            for (name, off) in found {
                for (wi, l) in &bare_for {
                    if *l == name {
                        offsets.push((*wi, off));
                    }
                }
            }
        }
    }

    // Group by (want, using entity); skip imports and the definition itself.
    offsets.sort_unstable_by_key(|&(wi, o)| (o, wi));
    let mut seen: BTreeMap<(usize, String), Use> = BTreeMap::new();
    for (wi, off) in offsets {
        if in_import(off) {
            continue;
        }
        let w = wants[wi];
        let ent = enclosing(&parsed.entities, off);
        let (name, range) = match ent {
            Some(e) => (e.name.clone(), e.span.clone()),
            None => (TOP_LEVEL.to_string(), line_range(src, off)),
        };
        if path == w.path && (name == w.entity || ent.is_some_and(|e| covers(&e.name, &w.entity))) {
            continue; // inside the changed entity itself
        }
        if w.fields.as_ref().is_some_and(|fs| {
            !fs.is_empty()
                && !fs
                    .iter()
                    .any(|f| mentions_field(src, range.clone(), &scan.comments, f))
                && !positional_site(fam, &parsed.tree, src, off)
        }) {
            // A top-level use checks only its one line, so a field named on
            // another line of the same statement is a known, acceptable miss.
            continue;
        }
        seen.entry((w.change, name.clone())).or_insert_with(|| Use {
            change: w.change,
            entity: name,
            text: src.get(range).unwrap_or_default().to_string(),
            line: line_of(src, off),
        });
    }
    seen.into_values().collect()
}

fn mentions_field(
    src: &str,
    mut range: std::ops::Range<usize>,
    comments: &[std::ops::Range<usize>],
    field: &str,
) -> bool {
    let first = comments.partition_point(|c| c.end <= range.start);
    for c in comments.iter().skip(first) {
        if c.start >= range.end {
            break;
        }
        if src
            .get(range.start..c.start)
            .is_some_and(|s| mentions_word(s, field))
        {
            return true;
        }
        range.start = c.end;
    }
    src.get(range).is_some_and(|s| mentions_word(s, field))
}

/// A positional constructor or escaped Python class can depend on field order.
fn positional_site(fam: Fam, tree: &Tree, src: &str, off: usize) -> bool {
    let Some(mut n) = tree.root_node().descendant_for_byte_range(off, off) else {
        return true;
    };
    while let Some(p) = n.parent() {
        match (fam, p.kind()) {
            (Fam::Ts, "member_expression") if p.child_by_field_name("property") == Some(n) => {}
            (Fam::Ts, "parenthesized_expression") => {}
            (Fam::Ts, "new_expression") => {
                return p.child_by_field_name("constructor") == Some(n)
                    && p.child_by_field_name("arguments").is_some_and(|args| {
                        args.named_children(&mut args.walk()).any(|a| !a.is_extra())
                    });
            }
            // A subclass may call `super(...)` positionally.
            (Fam::Ts, "extends_clause" | "class_heritage") => return true,
            (Fam::Ts, _) => return false,
            (
                Fam::Go,
                "qualified_type"
                | "generic_type"
                | "selector_expression"
                | "slice_type"
                | "array_type"
                | "implicit_length_array_type"
                | "map_type",
            ) => {}
            (Fam::Go, "composite_literal") => {
                if matches!(
                    n.kind(),
                    "slice_type" | "array_type" | "implicit_length_array_type" | "map_type"
                ) {
                    return true;
                }
                return p.child_by_field_name("body").map_or(true, |body| {
                    body.named_children(&mut body.walk())
                        .any(|e| e.kind() == "literal_element")
                });
            }
            (Fam::Go, "call_expression") => return p.child_by_field_name("function") == Some(n),
            (Fam::Go, _) => return false,
            (Fam::Py, "attribute") => {
                if p.child_by_field_name("object") == Some(n) {
                    return false;
                }
            }
            (Fam::Py, "type" | "except_clause") => return false,
            // Follow nested annotations to their enclosing type. In value
            // expressions the enclosing call or statement still decides.
            (
                Fam::Py,
                "parenthesized_expression"
                | "tuple"
                | "subscript"
                | "generic_type"
                | "type_parameter"
                | "binary_operator"
                | "union_type",
            ) => {}
            (Fam::Py, "argument_list") => {
                return !p
                    .parent()
                    .and_then(|call| call.child_by_field_name("function"))
                    .and_then(|f| src.get(f.byte_range()))
                    .is_some_and(|f| matches!(f, "isinstance" | "issubclass"))
            }
            (Fam::Py, "call") => {
                return p.child_by_field_name("arguments").map_or(true, |args| {
                    args.named_children(&mut args.walk())
                        .any(|a| !matches!(a.kind(), "keyword_argument" | "comment"))
                })
            }
            _ => return true,
        }
        n = p;
    }
    true
}

/// Whether `text` mentions `word` with non-identifier bytes on both sides.
fn mentions_word(text: &str, word: &str) -> bool {
    fn word_byte(b: u8) -> bool {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$')
    }

    !word.is_empty()
        && text.match_indices(word).any(|(start, _)| {
            let end = start + word.len();
            let before = text.get(..start).and_then(|s| s.as_bytes().last());
            let after = text.get(end..).and_then(|s| s.as_bytes().first());
            !before.is_some_and(|&b| word_byte(b)) && !after.is_some_and(|&b| word_byte(b))
        })
}

/// Whether entity `outer` is `inner` or holds it (`Class` holds
/// `Class.method`).
fn covers(outer: &str, inner: &str) -> bool {
    inner == outer
        || inner
            .strip_prefix(outer)
            .is_some_and(|r| r.starts_with('.'))
}

/// The smallest named entity whose span holds `off`.
fn enclosing(entities: &[Entity], off: usize) -> Option<&Entity> {
    entities
        .iter()
        .filter(|e| {
            !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import)
                && e.span.contains(&off)
        })
        .min_by_key(|e| e.span.len())
}

fn line_of(src: &str, off: usize) -> u32 {
    let n = src
        .as_bytes()
        .get(..off)
        .map_or(0, |b| b.iter().filter(|&&c| c == b'\n').count());
    u32::try_from(n + 1).unwrap_or(u32::MAX)
}

fn line_range(src: &str, off: usize) -> std::ops::Range<usize> {
    let start = src
        .get(..off)
        .and_then(|s| s.rfind('\n'))
        .map_or(0, |i| i + 1);
    let end = src
        .get(off..)
        .and_then(|s| s.find('\n'))
        .map_or(src.len(), |i| off + i);
    start..end
}

/// What one walk of a file collects.
struct FileScan<'a> {
    comments: Vec<std::ops::Range<usize>>,
    bindings: Vec<Binding<'a>>,
    qualified: Vec<Qualified<'a>>,
    /// Byte ranges of import statements (and CommonJS `require`
    /// declarators).
    imports: Vec<std::ops::Range<usize>>,
    /// Byte ranges of CommonJS `require` declarators: the names they bind
    /// are imports, not local definitions.
    requires: Vec<std::ops::Range<usize>>,
}

/// One depth-first walk: imports and `obj.prop` accesses whose `prop` is in
/// `props`. Iterative, so deep trees don't overflow the stack.
fn walk_file<'a>(
    fam: Fam,
    tree: &'a Tree,
    src: &'a str,
    props: &HashSet<&str>,
    collect_comments: bool,
) -> FileScan<'a> {
    let mut out = FileScan {
        comments: Vec::new(),
        bindings: Vec::new(),
        qualified: Vec::new(),
        imports: Vec::new(),
        requires: Vec::new(),
    };
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let mut descend = true;
        if collect_comments
            && (node.kind().contains("comment")
                || (fam == Fam::Py
                    && node.kind() == "expression_statement"
                    && node.named_child_count() == 1
                    && node
                        .named_child(0)
                        .is_some_and(|n| matches!(n.kind(), "string" | "concatenated_string"))))
        {
            out.comments.push(node.byte_range());
            descend = false;
        }
        match (fam, node.kind()) {
            (Fam::Ts, "import_statement") => {
                ts_import(node, src, &mut out.bindings);
                out.imports.push(node.byte_range());
                descend = false;
            }
            (Fam::Py, "import_statement" | "import_from_statement") => {
                py_import(node, src, &mut out.bindings);
                out.imports.push(node.byte_range());
                descend = false;
            }
            (Fam::Go, "import_declaration") => {
                go_imports(node, src, &mut out.bindings);
                out.imports.push(node.byte_range());
                descend = false;
            }
            (Fam::Ts, "variable_declarator") if cjs_declarator(node, src, &mut out.bindings) => {
                out.imports.push(node.byte_range());
                out.requires.push(node.byte_range());
                descend = false;
            }
            _ => {
                if fam == Fam::Ts && node.kind() == "call_expression" {
                    // `require('./billing').charge(1)`: the call text is
                    // the namespace object of the member access around it.
                    if let Some(module) = require_source(node, src) {
                        out.bindings.push(Binding {
                            local: text(node),
                            imported: None,
                            module,
                        });
                    }
                }
                let pair = match (fam, node.kind()) {
                    (Fam::Ts, "member_expression") => Some(("object", "property")),
                    (Fam::Ts, "nested_type_identifier") => Some(("module", "name")),
                    (Fam::Py, "attribute") => Some(("object", "attribute")),
                    (Fam::Go, "selector_expression") => Some(("operand", "field")),
                    (Fam::Go, "qualified_type") => Some(("package", "name")),
                    _ => None,
                };
                if let Some((o, p)) = pair {
                    if let (Some(obj), Some(prop)) =
                        (node.child_by_field_name(o), node.child_by_field_name(p))
                    {
                        let name = text(prop);
                        if props.contains(name) {
                            out.qualified.push(Qualified {
                                object: text(obj),
                                node: obj,
                                prop: name,
                                offset: prop.start_byte(),
                            });
                        }
                    }
                }
            }
        }
        if descend && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2 {
        s.get(1..s.len() - 1).unwrap_or_default()
    } else {
        ""
    }
}

fn ts_import<'a>(node: Node, src: &'a str, out: &mut Vec<Binding<'a>>) {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
    let mut c = node.walk();
    // TypeScript's `import billing = require('./billing')`: the module.
    let require = node
        .named_children(&mut c)
        .find(|n| n.kind() == "import_require_clause");
    if let Some(clause) = require {
        let mut cc = clause.walk();
        let id = clause
            .named_children(&mut cc)
            .find(|n| n.kind() == "identifier");
        if let (Some(id), Some(source)) = (id, clause.child_by_field_name("source")) {
            out.push(Binding {
                local: text(id),
                imported: None,
                module: unquote(text(source)),
            });
        }
        return;
    }
    let Some(module) = node.child_by_field_name("source").map(|s| unquote(text(s))) else {
        return;
    };
    for clause in node.named_children(&mut c) {
        if clause.kind() != "import_clause" {
            continue;
        }
        let mut cc = clause.walk();
        for child in clause.named_children(&mut cc) {
            match child.kind() {
                "identifier" => out.push(Binding {
                    local: text(child),
                    imported: Some("default"),
                    module,
                }),
                "namespace_import" => {
                    let mut c2 = child.walk();
                    let id = child
                        .named_children(&mut c2)
                        .find(|n| n.kind() == "identifier");
                    if let Some(id) = id {
                        out.push(Binding {
                            local: text(id),
                            imported: None,
                            module,
                        });
                    }
                }
                "named_imports" => {
                    let mut c2 = child.walk();
                    for spec in child.named_children(&mut c2) {
                        if spec.kind() != "import_specifier" {
                            continue;
                        }
                        let Some(name) = spec.child_by_field_name("name") else {
                            continue;
                        };
                        let local = spec.child_by_field_name("alias").unwrap_or(name);
                        out.push(Binding {
                            local: text(local),
                            imported: Some(unquote_ident(text(name))),
                            module,
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

/// The module of a CommonJS `require('m')` call or a dynamic
/// `import('m')` (one plain string argument); `None` for anything else.
fn require_source<'a>(call: Node, src: &'a str) -> Option<&'a str> {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
    let callee = call.child_by_field_name("function")?;
    let is_require = match callee.kind() {
        "identifier" => text(callee) == "require",
        "import" => true,
        _ => false,
    };
    if !is_require {
        return None;
    }
    let args = call.child_by_field_name("arguments")?;
    let mut c = args.walk();
    let mut named = args
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment");
    let arg = named.next()?;
    if named.next().is_some() || arg.kind() != "string" {
        return None;
    }
    Some(unquote(text(arg)))
}

/// A declarator that binds a CommonJS import: `const billing =
/// require('./billing')` (the module), `const { charge, refund: r } =
/// require('./billing')` (named, possibly renamed or defaulted) or `const
/// pay = require('./billing').charge`. `await import(..)` counts as
/// `require(..)`. Pushes its bindings and returns true; false (nothing
/// pushed) for any other declarator.
fn cjs_declarator<'a>(node: Node, src: &'a str, out: &mut Vec<Binding<'a>>) -> bool {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
    let (Some(name), Some(mut value)) = (
        node.child_by_field_name("name"),
        node.child_by_field_name("value"),
    ) else {
        return false;
    };
    while matches!(
        value.kind(),
        "await_expression" | "parenthesized_expression"
    ) {
        let mut c = value.walk();
        let Some(inner) = value.named_children(&mut c).find(|n| n.kind() != "comment") else {
            return false;
        };
        value = inner;
    }
    match value.kind() {
        "call_expression" => {
            let Some(module) = require_source(value, src) else {
                return false;
            };
            match name.kind() {
                "identifier" => out.push(Binding {
                    local: text(name),
                    imported: None,
                    module,
                }),
                "object_pattern" => {
                    let mut c = name.walk();
                    for prop in name.named_children(&mut c) {
                        let (imported, local) = match prop.kind() {
                            "shorthand_property_identifier_pattern" => (prop, Some(prop)),
                            "object_assignment_pattern" => {
                                let Some(left) = prop.child_by_field_name("left") else {
                                    continue;
                                };
                                (left, Some(left))
                            }
                            "pair_pattern" => {
                                let Some(key) = prop.child_by_field_name("key") else {
                                    continue;
                                };
                                let mut local = prop.child_by_field_name("value");
                                if let Some(v) = local.filter(|v| v.kind() == "assignment_pattern")
                                {
                                    local = v.child_by_field_name("left");
                                }
                                (key, local.filter(|l| l.kind() == "identifier"))
                            }
                            _ => continue,
                        };
                        let Some(local) = local else {
                            continue;
                        };
                        out.push(Binding {
                            local: text(local),
                            imported: Some(unquote_ident(text(imported))),
                            module,
                        });
                    }
                }
                // An array pattern or anything else binds nothing we can
                // name, but the declarator is still an import.
                _ => {}
            }
            true
        }
        "member_expression" => {
            let (Some(obj), Some(prop)) = (
                value.child_by_field_name("object"),
                value.child_by_field_name("property"),
            ) else {
                return false;
            };
            let Some(module) = (obj.kind() == "call_expression")
                .then(|| require_source(obj, src))
                .flatten()
            else {
                return false;
            };
            if name.kind() == "identifier" && prop.kind() == "property_identifier" {
                out.push(Binding {
                    local: text(name),
                    imported: Some(text(prop)),
                    module,
                });
            }
            true
        }
        _ => false,
    }
}

/// `"x"` (a string import name) -> `x`; an identifier as it is.
fn unquote_ident(s: &str) -> &str {
    if s.starts_with(['"', '\'']) {
        unquote(s)
    } else {
        s
    }
}

fn py_import<'a>(node: Node, src: &'a str, out: &mut Vec<Binding<'a>>) {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
    let mut c = node.walk();
    if node.kind() == "import_statement" {
        for name in node.children_by_field_name("name", &mut c) {
            match name.kind() {
                "dotted_name" => out.push(Binding {
                    local: text(name),
                    imported: None,
                    module: text(name),
                }),
                "aliased_import" => {
                    if let (Some(n), Some(a)) = (
                        name.child_by_field_name("name"),
                        name.child_by_field_name("alias"),
                    ) {
                        out.push(Binding {
                            local: text(a),
                            imported: None,
                            module: text(n),
                        });
                    }
                }
                _ => {}
            }
        }
        return;
    }
    let Some(module) = node.child_by_field_name("module_name").map(text) else {
        return;
    };
    for name in node.children_by_field_name("name", &mut c) {
        match name.kind() {
            "dotted_name" => out.push(Binding {
                local: text(name),
                imported: Some(text(name)),
                module,
            }),
            "aliased_import" => {
                if let (Some(n), Some(a)) = (
                    name.child_by_field_name("name"),
                    name.child_by_field_name("alias"),
                ) {
                    out.push(Binding {
                        local: text(a),
                        imported: Some(text(n)),
                        module,
                    });
                }
            }
            _ => {}
        }
    }
}

fn go_imports<'a>(node: Node, src: &'a str, out: &mut Vec<Binding<'a>>) {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
    // Depth-first over the declaration for every `import_spec`.
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.kind() == "import_spec" {
            let Some(path) = n.child_by_field_name("path").map(|p| unquote(text(p))) else {
                continue;
            };
            let local = match n.child_by_field_name("name").map(text) {
                Some("." | "_") => continue,
                Some(name) => name,
                None => match go_package(path) {
                    Some(p) => p,
                    None => continue,
                },
            };
            out.push(Binding {
                local,
                imported: None,
                module: path,
            });
            continue;
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
}

/// The package name an import path binds by default: its last element,
/// skipping a `vN` major-version element and a `.vN` suffix.
fn go_package(path: &str) -> Option<&str> {
    let mut parts = path.rsplit('/');
    let mut last = parts.next()?;
    let is_version = |s: &str| {
        s.strip_prefix('v')
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    };
    if is_version(last) {
        last = parts.next()?;
    }
    if let Some((head, v)) = last.rsplit_once('.') {
        if is_version(v) {
            last = head;
        }
    }
    let last = last.strip_prefix("go-").unwrap_or(last);
    (!last.is_empty()).then_some(last)
}

// ---------------------------------------------------------------------------
// Module resolution.

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// `dir` and every directory above it, up to the root (`""`).
fn ancestors(dir: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(dir), |d| (!d.is_empty()).then(|| parent_dir(d)))
}

/// The module path a `go.mod` declares.
fn go_module(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let rest = line.split("//").next()?.trim().strip_prefix("module")?;
        let path = rest.trim().trim_matches(['"', '`']);
        let ok = rest.starts_with([' ', '\t', '"', '`'])
            && !path.is_empty()
            && !path.contains([' ', '\t', '(']);
        ok.then(|| path.to_string())
    })
}

/// Whether a file at `importer` sees the entities of the file at `target`
/// without an import: the same file, or the same Go package directory.
fn same_module(fam: Fam, importer: &str, target: &str) -> bool {
    importer == target || (fam == Fam::Go && parent_dir(importer) == parent_dir(target))
}

/// `a/./b/../c` -> `a/c`; `None` if it climbs above the root.
fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

const TS_EXTS: [&str; 8] = [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"];

fn strip_ts_ext(p: &str) -> &str {
    let p = p.strip_suffix(".d.ts").unwrap_or(p);
    TS_EXTS.iter().find_map(|e| p.strip_suffix(e)).unwrap_or(p)
}

/// Whether `a` ends with the path components of `b` (or is `b`).
fn ends_with_path(a: &str, b: &str) -> bool {
    !b.is_empty() && (a == b || a.strip_suffix(b).is_some_and(|r| r.ends_with('/')))
}

fn py_join(module: &str, name: &str) -> String {
    if module.ends_with('.') {
        format!("{module}{name}")
    } else {
        format!("{module}.{name}")
    }
}

/// Whether the module specifier `spec`, written in the file at `importer`,
/// names the file at `target`.
fn module_matches(fam: Fam, importer: &str, spec: &str, target: &str) -> bool {
    match fam {
        Fam::Ts => {
            let target = strip_ts_ext(target);
            if spec.starts_with('.') {
                let joined = format!("{}/{spec}", parent_dir(importer));
                let Some(resolved) = normalize(&joined) else {
                    return false;
                };
                let resolved = strip_ts_ext(&resolved);
                return resolved == target || format!("{resolved}/index") == target;
            }
            // A package or path alias (`@app/billing`, `~/billing`): match
            // by trailing path, dropping alias prefixes.
            let spec = strip_ts_ext(spec);
            let mut parts: Vec<&str> = spec.split('/').collect();
            while parts
                .first()
                .is_some_and(|p| p.starts_with(['@', '~', '#']) || p.is_empty())
            {
                parts.remove(0);
            }
            let tail = parts.join("/");
            ends_with_path(target, &tail) || ends_with_path(target, &format!("{tail}/index"))
        }
        Fam::Py => {
            let target = target.strip_suffix(".py").unwrap_or(target);
            let target_init = target.strip_suffix("/__init__");
            let dots = spec.bytes().take_while(|&b| b == b'.').count();
            let rest = spec[dots..].replace('.', "/");
            let candidate = if dots > 0 {
                let mut dir = parent_dir(importer).to_string();
                for _ in 1..dots {
                    if dir.is_empty() {
                        return false;
                    }
                    dir = parent_dir(&dir).to_string();
                }
                match (dir.is_empty(), rest.is_empty()) {
                    (_, true) => dir,
                    (true, false) => rest,
                    (false, false) => format!("{dir}/{rest}"),
                }
            } else {
                rest
            };
            if dots > 0 {
                candidate == target || target_init == Some(candidate.as_str())
            } else {
                // Absolute: from the repo root or a source root (`src/`).
                ends_with_path(target, &candidate)
                    || target_init.is_some_and(|t| ends_with_path(t, &candidate))
            }
        }
        Fam::Go => {
            let dir = parent_dir(target);
            ends_with_path(spec, dir)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::time::Instant;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(dir: &Path, files: &[(&str, &str)]) {
        for (p, text) in files {
            let path = dir.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn commit(dir: &Path, msg: &str) {
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", msg]);
    }

    /// A repo with `main` holding `base`, plus one linked worktree per
    /// `(name, files)` on branch `agent/<name>` with `files` committed.
    /// Returns the repo dir and each worktree's path.
    fn fixture(
        tmp: &TempDir,
        base: &[(&str, &str)],
        wts: &[(&str, &[(&str, &str)])],
    ) -> (PathBuf, Vec<PathBuf>) {
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        write(&repo, base);
        commit(&repo, "base");
        let mut paths = Vec::new();
        for (name, files) in wts {
            let wt = tmp.join(name);
            let wt_s = wt.to_str().unwrap();
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    &format!("agent/{name}"),
                    wt_s,
                ],
            );
            if !files.is_empty() {
                write(&wt, files);
                commit(&wt, name);
            }
            paths.push(wt.canonicalize().unwrap());
        }
        (repo, paths)
    }

    fn opts(repo: &Path) -> ScanOptions {
        ScanOptions {
            repo: repo.to_path_buf(),
            agent: "agent-a".to_string(),
            now: 1_000,
            default_branch: None,
        }
    }

    #[test]
    fn path_ids_match_only_the_same_worktree() {
        let tmp = TempDir::new("path-id");
        let wt = tmp.join("wt");
        let other = tmp.join("other");
        std::fs::create_dir(&wt).unwrap();
        std::fs::create_dir(&other).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&wt, tmp.join("alias")).unwrap();
        for (agent, expected) in [
            (wt.display().to_string(), true),
            (format!("{}/", wt.display()), true),
            #[cfg(unix)]
            (tmp.join("alias").display().to_string(), true),
            ("agent-a".into(), false),
            (format!("{}#0123456789ab", wt.display()), true),
            (format!("{}#notanid", wt.display()), false),
            ("agent-a#0123456789ab".into(), false),
            (String::new(), false),
            (other.display().to_string(), false),
        ] {
            assert_eq!(is_path_id(&agent, &wt), expected, "{agent:?}");
        }
    }

    #[test]
    fn incoming_sender_claim_by_path_resolves_to_yonk_agent() {
        use crate::claims::{Board, Target};

        let tmp = TempDir::new("claim-agent");
        let (repo, paths) = fixture(
            &tmp,
            &[("text.py", "def slug(s):\n    return s.lower()\n")],
            &[("a", &[]), ("b", &[])],
        );
        let (a, b) = (&paths[0], &paths[1]);
        git(a, &["config", "extensions.worktreeConfig", "true"]);
        git(a, &["config", "--worktree", "yonk.agent", "agent-a"]);
        git(b, &["config", "--worktree", "yonk.agent", "agent-b"]);
        write(a, &[("text.py", "def slugify(s):\n    return s.lower()\n")]);
        write(
            b,
            &[(
                "urls.py",
                "from text import slug\ndef post_url(s):\n    return slug(s)\n",
            )],
        );
        let receiver = ScanOptions {
            agent: "agent-b".into(),
            ..opts(b)
        };
        let board = Board::for_git_dir(&repo.join(".git"));
        let claim = |agent: &str, branch: &str, path: &str| {
            board
                .claim(
                    agent,
                    branch,
                    &[Target {
                        path: path.into(),
                        symbol: None,
                    }],
                    3600,
                    false,
                    receiver.now,
                )
                .unwrap();
        };
        let sender = a.to_str().unwrap();
        claim(sender, "agent/a", "text.py");
        claim(b.to_str().unwrap(), "agent/b", "urls.py");
        let incoming = scan_incoming(&receiver).unwrap();
        assert_eq!(incoming.notes[0].from_agent, "agent-a");
        let outgoing = scan(&opts(a)).unwrap();
        assert_eq!(outgoing.notes[0].to_agent, "agent-b");
        assert_eq!(incoming.notes[0].id, outgoing.notes[0].id);

        assert_eq!(board.release(sender, &[], receiver.now).unwrap(), 1);
        claim("named", "agent/a", "text.py");
        assert_eq!(
            scan_incoming(&receiver).unwrap().notes[0].from_agent,
            "named"
        );
    }

    #[test]
    fn incoming_late_caller_matches_push() {
        let tmp = TempDir::new("incoming");
        let caller = "from text import slug\ndef post_url(s):\n    return slug(s)\n";
        let (repo, paths) = fixture(
            &tmp,
            &[
                ("text.py", "def slug(s):\n    return s.lower()\n"),
                ("old.py", caller),
            ],
            &[("a", &[]), ("b", &[])],
        );
        let (a, b) = (&paths[0], &paths[1]);
        let receiver = ScanOptions {
            agent: "b".into(),
            ..opts(b)
        };
        let empty = || {
            let r = scan_incoming(&receiver).unwrap();
            assert!(r.warnings.is_empty() && r.notes.is_empty(), "{r:?}");
        };
        empty();
        git(a, &["config", "extensions.worktreeConfig", "true"]);
        git(a, &["config", "--worktree", "yonk.agent", "agent-a"]);
        write(a, &[("text.py", "def slugify(s):\n    return s.lower()\n")]);
        empty(); // Only the inherited caller exists.
        write(b, &[("urls.py", caller)]);
        let r = scan_incoming(&receiver).unwrap();
        assert!(r.warnings.is_empty());
        assert_eq!(r.notes.len(), 1);
        let note = &r.notes[0];
        assert_eq!(note.from_agent, "agent-a");
        assert_eq!(note.to_agent, "b");
        assert_eq!(note.target.entity, "urls.py::post_url");
        let push = scan(&opts(a)).unwrap();
        assert_eq!(push.self_notes.len(), 1);
        assert_eq!(note.id, push.notes[0].id);
        commit(a, "rename");
        git(&repo, &["worktree", "remove", a.to_str().unwrap()]);
        empty(); // The branch still exists without a worktree.
    }

    /// Shrunk from `property_headsup_scan`: only the import line changes, so
    /// the caller's own text is what it was when it used the other module.
    #[test]
    fn retargeted_import_is_a_new_use() {
        let caller = |module: &str| {
            format!("import {{ charge }} from './{module}';\n\nexport function relay(n: number) {{\n  return charge(n);\n}}\n\ncharge(1);\n")
        };
        let (old, new) = (caller("legacy"), caller("billing"));
        let tmp = TempDir::new("headsup-retarget");
        let (_repo, wts) = fixture(
            &tmp,
            &[
                ("src/billing.ts", BILLING_TS),
                ("src/legacy.ts", BILLING_TS),
                ("src/relay.ts", &old),
                ("src/kept.ts", &new),
            ],
            &[
                ("a", &[]),
                ("b", &[("src/relay.ts", &new)]),
                // An inherited use stays quiet in a file edited elsewhere.
                (
                    "c",
                    &[("src/kept.ts", &format!("{new}\nexport const x = 1;\n"))],
                ),
            ],
        );
        let edited = BILLING_TS.replace("amount: number)", "amount: number, currency: string)");
        write(&wts[0], &[("src/billing.ts", &edited)]);
        let report = scan(&opts(&wts[0])).unwrap();
        let b = wts[1].display().to_string();
        let mut got: Vec<(&str, &str)> = report
            .notes
            .iter()
            .map(|n| (n.to_agent.as_str(), n.target.entity.as_str()))
            .collect();
        got.sort_unstable();
        assert_eq!(
            got,
            [
                (b.as_str(), "src/relay.ts::(top level)"),
                (b.as_str(), "src/relay.ts::relay"),
            ],
            "{report:#?}"
        );
    }

    /// Shrunk from `property_headsup_scan`: a Go package in a directory of
    /// the same name, in this module or another, is not the changed one.
    #[test]
    fn go_import_names_the_changed_package_exactly() {
        let lib = "package billing\n\nfunc Charge(a int) int {\n\treturn a\n}\n";
        let edited = lib.replace("a int)", "a int, b string)");
        let caller = |spec: &str| {
            format!("package cmd\n\nimport \"{spec}\"\n\nfunc run() int {{\n\treturn billing.Charge(1)\n}}\n")
        };
        // (the go.mod's directory, its text, [(import, noted)])
        type Row = (&'static str, &'static str, [(&'static str, bool); 3]);
        let rows: &[Row] = &[
            (
                "",
                "module example.com/m\n",
                [
                    ("example.com/m/billing", true),
                    ("example.com/m/other/billing", false),
                    ("example.org/x/billing", false),
                ],
            ),
            // The module's directory is not part of the import path.
            (
                "svc/",
                "module \"example.com/svc\" // quoted\n",
                [
                    ("example.com/svc/billing", true),
                    ("example.com/m/svc/billing", false),
                    ("example.com/m/billing", false),
                ],
            ),
            // No module path to compare with: by trailing path, as before.
            (
                "",
                "go 1.22\n",
                [
                    ("example.com/m/billing", true),
                    ("example.com/m/other/billing", true),
                    ("example.com/m/legacy", false),
                ],
            ),
        ];
        for (dir, go_mod, imports) in rows {
            let tmp = TempDir::new("headsup-go-import");
            let changed = format!("{dir}billing/billing.go");
            let texts = imports.map(|(spec, _)| caller(spec));
            let files = [0, 1, 2].map(|i| [("cmd/run.go", texts[i].as_str())]);
            let (_repo, wts) = fixture(
                &tmp,
                &[(&format!("{dir}go.mod"), go_mod), (&changed, lib)],
                &[
                    ("a", &[]),
                    ("b", &files[0]),
                    ("c", &files[1]),
                    ("d", &files[2]),
                ],
            );
            write(&wts[0], &[(&changed, &edited)]);
            let report = scan(&opts(&wts[0])).unwrap();
            for (wt, (spec, noted)) in wts[1..].iter().zip(imports) {
                let to = wt.display().to_string();
                let got = report.notes.iter().any(|n| n.to_agent == to);
                assert_eq!(got, *noted, "{go_mod}{spec}: {report:#?}");
                let incoming = scan_incoming(&opts(wt)).unwrap();
                assert_eq!(!incoming.notes.is_empty(), *noted, "incoming {spec}");
            }
        }
    }

    #[test]
    fn go_mod_module_line() {
        for (text, want) in [
            ("module example.com/m\n\ngo 1.22\n", Some("example.com/m")),
            (
                "// x\nmodule\t`example.com/m` // y\r\n",
                Some("example.com/m"),
            ),
            ("module\"example.com/m\"\n", Some("example.com/m")),
            ("modules example.com/m\n", None),
            ("module\n", None),
            ("module (\n\texample.com/m\n)\n", None),
            ("", None),
        ] {
            assert_eq!(go_module(text).as_deref(), want, "{text:?}");
        }
        assert_eq!(ancestors("a/b").collect::<Vec<_>>(), ["a/b", "a", ""]);
        assert_eq!(ancestors("").collect::<Vec<_>>(), [""]);
    }

    fn summary(notes: &[Note]) -> Vec<(String, String, String, String)> {
        notes
            .iter()
            .map(|n| {
                (
                    n.to_agent.clone(),
                    n.change.entity.clone(),
                    n.change.kind.clone(),
                    format!("{}:{}", n.target.entity, n.target.line.unwrap_or(0)),
                )
            })
            .collect()
    }

    const BILLING_TS: &str =
        "export function charge(amount: number): number {\n  return amount;\n}\n";

    /// Acceptance: A changes `charge(amount)` to `charge(amount, currency)`;
    /// B calls it, C has its own `charge` and doesn't: one note, for B at
    /// its call site; none for C. A branch without a worktree that calls it
    /// gets a note too, addressed by branch name.
    #[test]
    fn notes_the_caller_not_the_same_named_local() {
        let tmp = TempDir::new("headsup-scan");
        let (repo, wts) = fixture(
            &tmp,
            &[("src/billing.ts", BILLING_TS), ("README.md", "charge\n")],
            &[
                ("a", &[]),
                (
                    "b",
                    &[(
                        "src/checkout.ts",
                        "import { charge } from './billing';\n\nexport function checkout(n: number) {\n  return charge(n);\n}\n",
                    )],
                ),
                (
                    "c",
                    &[(
                        "src/local.ts",
                        "function charge(x: number) {\n  return x * 2;\n}\n\nexport function run() {\n  return charge(3);\n}\n",
                    )],
                ),
            ],
        );
        // B names its agent in its worktree config.
        git(&repo, &["config", "extensions.worktreeConfig", "true"]);
        git(&wts[1], &["config", "--worktree", "yonk.agent", "agent-b"]);
        // D: a branch with no worktree, calling through a namespace import.
        git(&repo, &["checkout", "-q", "-b", "agent/d"]);
        write(
            &repo,
            &[(
                "src/d.ts",
                "import * as billing from './billing';\nexport const total = () => billing.charge(1);\n",
            )],
        );
        commit(&repo, "d");
        git(&repo, &["checkout", "-q", "main"]);
        // A's change: a committed signature change.
        write(
            &wts[0],
            &[(
                "src/billing.ts",
                "export function charge(amount: number, currency: string): number {\n  return amount;\n}\n",
            )],
        );
        commit(&wts[0], "a");

        let report = scan(&opts(&wts[0])).unwrap();
        assert_eq!(report.changes.len(), 1, "{report:#?}");
        assert_eq!(report.changes[0].change.kind, ContractKind::Params);
        assert_eq!(
            summary(&report.notes),
            vec![
                (
                    "agent-b".to_string(),
                    "src/billing.ts::charge".to_string(),
                    "params".to_string(),
                    "src/checkout.ts::checkout:4".to_string()
                ),
                (
                    "agent/d".to_string(),
                    "src/billing.ts::charge".to_string(),
                    "params".to_string(),
                    "src/d.ts::total:2".to_string()
                ),
            ],
            "{report:#?}"
        );
        assert!(report.notes.iter().all(|n| n.from_agent == "agent-a"
            && n.from_branch == "agent/a"
            && n.change
                .after
                .as_deref()
                .is_some_and(|a| a.contains("currency"))));
        // B, C and the main worktree (on `main`); D.
        assert_eq!(
            report.targets,
            Targets {
                worktrees: 3,
                branches: 1
            }
        );
        assert!(report.self_notes.is_empty(), "{report:#?}");
        assert!(report.warnings.is_empty(), "{report:#?}");
    }

    /// Acceptance: a same-named local function in C is not reported, even
    /// when C also imports another module, and an aliased import is.
    #[test]
    fn same_named_local_is_not_a_use_but_an_alias_is() {
        let base = "export function charge(amount: number) {\n  return amount;\n}\n";
        let wants = Wanted::from_changes(&[ScannedChange {
            path: "src/billing.ts".to_string(),
            change: ContractChange {
                entity: "charge".to_string(),
                kind: ContractKind::Params,
                before: None,
                after: None,
                new_name: None,
                fields: None,
            },
        }]);
        type Case<'a> = (&'a str, &'a str, Vec<(&'a str, u32)>);
        let cases: &[Case] = &[
            (
                "src/c.ts",
                "import { other } from './util';\nfunction charge(x: number) { return x; }\nexport function run() { return charge(other); }\n",
                vec![],
            ),
            (
                "src/c.ts",
                "import { charge as pay } from './billing';\nexport function run() { return pay(1); }\n",
                vec![("run", 2)],
            ),
            // Imported from another module of the same name elsewhere.
            (
                "src/c.ts",
                "import { charge } from './legacy/billing';\nexport function run() { return charge(1); }\n",
                vec![],
            ),
            // A property of something else.
            (
                "src/c.ts",
                "import { card } from './card';\nexport function run() { return card.charge(1); }\n",
                vec![],
            ),
            // The defining file: calls in other entities count, the
            // definition does not.
            ("src/billing.ts", &format!("{base}export function twice() {{ return charge(2); }}\n"), vec![("twice", 4)]),
        ];
        for (path, src, want) in cases {
            let got: Vec<(String, u32)> = file_uses(path, src, &wants, &Unrelated)
                .into_iter()
                .map(|u| (u.entity, u.line))
                .collect();
            let want: Vec<(String, u32)> = want.iter().map(|(e, l)| (e.to_string(), *l)).collect();
            assert_eq!(got, want, "{path}: {src}");
        }
    }

    fn check_field_use(
        path: &str,
        entity: &str,
        field: &str,
        use_path: &str,
        src: &str,
        expected: bool,
    ) {
        let wants = Wanted::from_changes(&[ScannedChange {
            path: path.into(),
            change: ContractChange {
                entity: entity.into(),
                kind: ContractKind::Fields,
                before: None,
                after: None,
                new_name: None,
                fields: Some(vec![field.into()]),
            },
        }]);
        let got = file_uses(use_path, src, &wants, &Unrelated);
        assert_eq!(got.len(), usize::from(expected), "{src}");
    }

    #[test]
    fn only_constructor_arguments_make_ts_new_positional() {
        for (expr, expected) in [
            ("new m.User(1)", true),
            ("new m.User(/* empty */)", false),
            ("new m.User.Factory(1)", false),
            ("new Wrapper(m.User)", false),
        ] {
            check_field_use(
                "user.ts",
                "User",
                "email",
                "use.ts",
                &format!(
                    "import * as m from './user';\nexport function mk() {{ return {expr}; }}\n"
                ),
                expected,
            );
        }
    }

    #[test]
    fn field_change_skips_unaffected_uses_py_go() {
        for (expr, expected) in [
            ("o.ID", false),
            ("Order{ID: 1}", false),
            ("new(Order)", false),
            ("o.Note", true),
            ("Order{1, \"x\"}", true),
            ("[]Order{{7,\"x\"}}", true),
            ("Order(x)", true),
        ] {
            check_field_use(
                "o.go",
                "Order",
                "Note",
                "use.go",
                &format!("package o\nfunc ID(o Order) int {{ return {expr} }}\n"),
                expected,
            );
        }
        for (expr, expected) in [
            ("u.name", false),
            ("User(name='a')", false),
            ("User.from_row(row)", false),
            ("isinstance(u, User)", false),
            ("u.nickname", true),
            ("User('a','b')", true),
            ("map(User, rows)", true),
            ("User(*args)", true),
            ("User(**kw)", true),
        ] {
            check_field_use(
                "m.py",
                "User",
                "nickname",
                "u.py",
                &format!("from m import User\ndef show(u: User): return {expr}\n"),
                expected,
            );
        }
        for (args, expected) in [("1, \"x\"", true), ("ID: 1", false)] {
            let src=format!("package app\nimport \"example.org/pkg\"\nfunc Make() any {{ return pkg.Order{{{args}}} }}\n");
            check_field_use("pkg/o.go", "Order", "Note", "use.go", &src, expected);
        }
        for (args, expected) in [("'a','b'", true), ("name='a'", false)] {
            check_field_use(
                "m.py",
                "User",
                "nickname",
                "u.py",
                &format!("import m\ndef show(): return m.User({args})\n"),
                expected,
            );
        }
    }

    #[test]
    fn nested_python_annotations_do_not_imply_construction() {
        for (body, expected) in [
            (
                "def show(us: list[User]): return [u.name for u in us]",
                false,
            ),
            ("def show(u: Optional[User]): return u is None", false),
            ("def show(u: User | None): return u is None", false),
            ("class Admin(User): pass", true),
        ] {
            check_field_use(
                "m.py",
                "User",
                "nickname",
                "u.py",
                &format!("from m import User\n{body}\n"),
                expected,
            );
        }
    }

    #[test]
    fn subclass_and_tuple_docstring_are_still_noted() {
        check_field_use(
            "user.ts",
            "User",
            "email",
            "adm.ts",
            "import { User } from './user';\nexport class Admin extends User { constructor() { super(1, 'x'); } }\n",
            true,
        );
        check_field_use(
            "m.py",
            "User",
            "email",
            "u.py",
            "import m\ndef mk():\n    'x', m.User('a', 'b')\n",
            true,
        );
    }

    #[test]
    fn comment_mention_does_not_note() {
        for comment in ["// email is gone", "/* email */"] {
            let src=format!("import {{ User }} from './user';\nfunction show(u: User) {{ {comment}\n return u.id; }}\n");
            check_field_use("user.ts", "User", "email", "mail.ts", &src, false);
        }
        for (body, expected) in [
            ("# email\n    return u.id", false),
            ("'email'\n    return u.id", false),
            ("return getattr(u, 'email')", true),
            ("return u['email']", true),
        ] {
            check_field_use(
                "m.py",
                "User",
                "email",
                "u.py",
                &format!("from m import User\ndef show(u: User):\n    {body}\n"),
                expected,
            );
        }
        check_field_use(
            "o.go",
            "Order",
            "Note",
            "use.go",
            "package o\nfunc ID(o Order) int { // Note\n return o.ID }\n",
            false,
        );
    }

    /// Positional construction never names the removed field.
    #[test]
    fn positional_construction_is_noted_when_a_field_is_removed() {
        use crate::headsup::contract::contract_changes;
        let cases = [
            (
                "user.ts",
                "export class User { id: number; email: string; constructor(id: number, email: string) { this.id = id; this.email = email; } }\n",
                "export class User { id: number; constructor(id: number) { this.id = id; } }\n",
                "use.ts",
                "import { User } from './user';\n\
                 export function mk() { return new User(1, 'x'); }\n\
                 export function show(u: User) { return u.id; }\n",
                "mk",
            ),
            (
                "m.py",
                "@dataclass\nclass User:\n    name: str\n    nickname: str = ''\n",
                "@dataclass\nclass User:\n    name: str\n",
                "u.py",
                "from m import User\n\ndef make():\n    return User('Ada', 'nick')\n",
                "make",
            ),
            (
                "o.go",
                "package o\ntype Order struct {\n\tID int\n\tNote string\n}\n",
                "package o\ntype Order struct {\n\tID int\n}\n",
                "use.go",
                "package o\n\nfunc Make() Order {\n\treturn Order{7, \"rush\"}\n}\n",
                "Make",
            ),
        ];
        for (path, base, tip, use_path, src, want) in cases {
            let changes = contract_changes(path, base, tip, None).unwrap_or_else(|e| match e {});
            let scanned: Vec<ScannedChange> = changes
                .into_iter()
                .map(|change| ScannedChange {
                    path: path.to_string(),
                    change,
                })
                .collect();
            let wants = Wanted::from_changes(&scanned);
            let got: Vec<String> = file_uses(use_path, src, &wants, &Unrelated)
                .into_iter()
                .map(|u| u.entity)
                .collect();
            assert_eq!(got, vec![want.to_string()], "{path}");
        }
    }

    #[test]
    fn field_change_notes_only_entities_that_name_the_field() {
        let src = "import { User } from './user';\n\
                   export function sendMail(u: User) { return u.email; }\n\
                   export function showId(u: User) { return u.id; }\n\
                   export function rename(u: User) { return u.emailAddress; }\n";
        for (fields, want) in [
            (Some(vec!["email".to_string()]), vec!["sendMail"]),
            (None, vec!["rename", "sendMail", "showId"]),
        ] {
            let wants = Wanted::from_changes(&[ScannedChange {
                path: "src/user.ts".to_string(),
                change: ContractChange {
                    entity: "User".to_string(),
                    kind: ContractKind::Fields,
                    before: None,
                    after: None,
                    new_name: None,
                    fields: fields.clone(),
                },
            }]);
            let mut got: Vec<String> = file_uses("src/mail.ts", src, &wants, &Unrelated)
                .into_iter()
                .map(|u| u.entity)
                .collect();
            got.sort();
            assert_eq!(got, want, "fields: {fields:?}");
        }

        assert!(mentions_word("π.sendMail(u.email)", "email"));
        assert!(!mentions_word("u.emailAddress", "email"));
        assert!(!mentions_word("u.my_email", "email"));
        assert!(!mentions_word("u.$email", "email"));
        assert!(!mentions_word("u.email$", "email"));
    }

    #[test]
    fn removed_field_narrows_notes_but_required_addition_widens_them() {
        let tmp = TempDir::new("headsup-scan-fields");
        let base_user = "export interface User { id: number; email: string }\n";
        let mail = "import { User } from './user';\n\
                    export function sendMail(u: User) { return u.email; }\n\
                    export function showId(u: User) { return u.id; }\n";
        let (_repo, wts) = fixture(
            &tmp,
            &[("src/user.ts", base_user)],
            &[("a", &[]), ("b", &[("src/mail.ts", mail)])],
        );

        write(
            &wts[0],
            &[("src/user.ts", "export interface User { id: number }\n")],
        );
        let removed = scan(&opts(&wts[0])).unwrap();
        assert_eq!(removed.changes.len(), 1, "{removed:#?}");
        assert_eq!(
            removed.changes[0].change.fields,
            Some(vec!["email".to_string()])
        );
        let targets: Vec<&str> = removed
            .notes
            .iter()
            .map(|n| n.target.entity.as_str())
            .collect();
        assert_eq!(targets, ["src/mail.ts::sendMail"], "{removed:#?}");
        assert!(removed.self_notes.is_empty(), "{removed:#?}");

        write(
            &wts[0],
            &[(
                "src/user.ts",
                "export interface User { id: number; email: string; age: number }\n",
            )],
        );
        let required = scan(&opts(&wts[0])).unwrap();
        assert_eq!(required.changes.len(), 1, "{required:#?}");
        assert_eq!(required.changes[0].change.fields, None);
        let mut targets: Vec<&str> = required
            .notes
            .iter()
            .map(|n| n.target.entity.as_str())
            .collect();
        targets.sort_unstable();
        assert_eq!(
            targets,
            ["src/mail.ts::sendMail", "src/mail.ts::showId"],
            "{required:#?}"
        );
    }

    /// CommonJS `require` (and TypeScript's `import x = require(..)`)
    /// imports count like ES imports: destructured, renamed, a namespace
    /// object, a member of the call, or the call itself; another module's
    /// `require` and a same-named local don't.
    #[test]
    fn commonjs_require_counts_like_an_import() {
        let wants = Wanted::from_changes(&[ScannedChange {
            path: "src/billing.js".to_string(),
            change: ContractChange {
                entity: "charge".to_string(),
                kind: ContractKind::Params,
                before: None,
                after: None,
                new_name: None,
                fields: None,
            },
        }]);
        type Case<'a> = (&'a str, &'a str, &'a str, Vec<(&'a str, u32)>);
        let cases: &[Case] = &[
            (
                "destructured",
                "src/c.js",
                "const { charge } = require('./billing');\n\nfunction run() {\n  return charge(1);\n}\n",
                vec![("run", 4)],
            ),
            (
                "namespace object",
                "src/c.js",
                "const billing = require('./billing');\nfunction run() {\n  return billing.charge(1);\n}\n",
                vec![("run", 3)],
            ),
            (
                "renamed, var, double quotes, extension",
                "src/c.js",
                "var { refund, charge: pay } = require(\"./billing.js\"), n = 1;\nfunction run() { return pay(n); }\n",
                vec![("run", 2)],
            ),
            (
                "defaulted",
                "src/c.js",
                "const { charge = () => 0 } = require('./billing');\nfunction run() { return charge(1); }\n",
                vec![("run", 2)],
            ),
            (
                "renamed and defaulted",
                "src/c.js",
                "const { charge: pay = () => 0 } = require('./billing');\nfunction run() { return pay(1); }\n",
                vec![("run", 2)],
            ),
            (
                "member of the require call",
                "src/c.js",
                "const pay = require('./billing').charge;\nfunction run() { return pay(1); }\n",
                vec![("run", 2)],
            ),
            (
                "member of the require call, let",
                "src/c.js",
                "let pay = require('./billing').charge;\nfunction run() { return pay(1); }\n",
                vec![("run", 2)],
            ),
            (
                "call on the require call",
                "src/c.js",
                "function run() {\n  return require('./billing').charge(1);\n}\n",
                vec![("run", 2)],
            ),
            (
                "require inside a function",
                "src/c.js",
                "function run() {\n  const { charge } = require('./billing');\n  return charge(1);\n}\n",
                vec![("run", 3)],
            ),
            (
                "dynamic import",
                "src/c.mjs",
                "export async function run() {\n  const { charge } = await import('./billing.js');\n  return charge(1);\n}\n",
                vec![("run", 3)],
            ),
            (
                "TypeScript import-equals",
                "src/c.ts",
                "import billing = require('./billing');\nexport function run() { return billing.charge(1); }\n",
                vec![("run", 2)],
            ),
            (
                "from a parent directory",
                "src/sub/c.js",
                "const { charge } = require('../billing');\nmodule.exports = function run() { return charge(1); };\n",
                vec![("module.exports =", 2)],
            ),
            // Not uses.
            (
                "another module of the same name",
                "src/c.js",
                "const { charge } = require('./legacy/billing');\nfunction run() { return charge(1); }\n",
                vec![],
            ),
            (
                "a property of another module",
                "src/c.js",
                "const card = require('./card');\nfunction run() { return card.charge(1); }\n",
                vec![],
            ),
            (
                "require of another module, called directly",
                "src/c.js",
                "function run() { return require('./card').charge(1); }\n",
                vec![],
            ),
            (
                "same-named local next to a require",
                "src/c.js",
                "const util = require('./util');\nfunction charge(x) { return x; }\nfunction run() { return charge(util); }\n",
                vec![],
            ),
            (
                "namespace binding never called",
                "src/c.js",
                "const billing = require('./billing');\nfunction run() { return charge(1); }\n",
                vec![],
            ),
            (
                "not require",
                "src/c.js",
                "const { charge } = load('./billing');\nfunction run() { return charge(1); }\n",
                vec![],
            ),
            (
                "computed require",
                "src/c.js",
                "const { charge } = require(dir + '/billing');\nfunction run() { return charge(1); }\n",
                vec![],
            ),
        ];
        for (what, path, src, want) in cases {
            let got: Vec<(String, u32)> = file_uses(path, src, &wants, &Unrelated)
                .into_iter()
                .map(|u| (u.entity, u.line))
                .collect();
            let want: Vec<(String, u32)> = want.iter().map(|(e, l)| (e.to_string(), *l)).collect();
            assert_eq!(got, want, "{what}: {src}");
        }
    }

    /// End to end: a worktree that `require`s the changed module, by name
    /// or as a namespace object, gets its notes.
    #[test]
    fn require_caller_gets_a_note() {
        let tmp = TempDir::new("headsup-scan");
        let (_repo, wts) = fixture(
            &tmp,
            &[(
                "lib/billing.js",
                "function charge(amount) {\n  return amount;\n}\nmodule.exports = { charge };\n",
            )],
            &[
                ("a", &[]),
                (
                    "b",
                    &[
                        (
                            "lib/checkout.js",
                            "const { charge } = require('./billing');\n\nfunction checkout(n) {\n  return charge(n);\n}\n",
                        ),
                        (
                            "lib/cart.js",
                            "const billing = require('./billing');\nfunction total() {\n  return billing.charge(2);\n}\n",
                        ),
                    ],
                ),
            ],
        );
        write(
            &wts[0],
            &[(
                "lib/billing.js",
                "function charge(amount, currency) {\n  return amount;\n}\nmodule.exports = { charge };\n",
            )],
        );
        commit(&wts[0], "a");
        let report = scan(&opts(&wts[0])).unwrap();
        let b = wts[1].display().to_string();
        let mut got = summary(&report.notes);
        got.sort();
        assert_eq!(
            got,
            vec![
                (
                    b.clone(),
                    "lib/billing.js::charge".to_string(),
                    "params".to_string(),
                    "lib/cart.js::total:3".to_string()
                ),
                (
                    b,
                    "lib/billing.js::charge".to_string(),
                    "params".to_string(),
                    "lib/checkout.js::checkout:4".to_string()
                ),
            ],
            "{report:#?}"
        );
    }

    /// Acceptance: a rename reports the old name's call sites (Python, the
    /// caller without agent config is addressed by its worktree path).
    #[test]
    fn rename_reports_old_name_call_sites() {
        let tmp = TempDir::new("headsup-scan");
        let base = "def charge(amount):\n    total = amount * 100\n    return total + 1\n";
        let (_repo, wts) = fixture(
            &tmp,
            &[("app/billing.py", base)],
            &[
                ("a", &[]),
                (
                    "b",
                    &[(
                        "app/shop.py",
                        "from app.billing import charge\n\n\ndef buy():\n    return charge(5)\n",
                    )],
                ),
            ],
        );
        write(
            &wts[0],
            &[("app/billing.py", &base.replace("charge", "bill"))],
        );
        // Uncommitted: the scan reads A's worktree.
        let report = scan(&opts(&wts[0])).unwrap();
        let kinds: Vec<_> = report.changes.iter().map(|c| c.change.kind).collect();
        assert!(
            kinds == [ContractKind::Renamed] || kinds == [ContractKind::Removed],
            "{report:#?}"
        );
        let got = summary(&report.notes);
        assert_eq!(got.len(), 1, "{report:#?}");
        assert_eq!(got[0].0, wts[1].display().to_string());
        assert_eq!(got[0].1, "app/billing.py::charge");
        assert_eq!(got[0].3, "app/shop.py::buy:5");
        if kinds == [ContractKind::Renamed] {
            let after = report.notes[0].change.after.as_deref().unwrap_or_default();
            assert!(after.contains("bill"), "{after}");
        }
    }

    /// Acceptance: a delete reports the old name's call sites (Go, through
    /// a package import), and the default branch's own unchanged caller is
    /// a self note, while a caller A updated is not.
    #[test]
    fn delete_reports_call_sites_and_self_notes() {
        let tmp = TempDir::new("headsup-scan");
        let lib = "package billing\n\nfunc Charge(amount int) int {\n\treturn amount\n}\n\nfunc Refund(amount int) int {\n\treturn -amount\n}\n";
        let (_repo, wts) = fixture(
            &tmp,
            &[
                ("go.mod", "module example.com/m\n"),
                ("billing/billing.go", lib),
                (
                    "orders/orders.go",
                    "package orders\n\nimport \"example.com/m/billing\"\n\nfunc Place() int {\n\treturn billing.Charge(1)\n}\n\nfunc Undo() int {\n\treturn billing.Charge(-1)\n}\n",
                ),
            ],
            &[
                ("a", &[]),
                (
                    "b",
                    &[(
                        "cmd/main.go",
                        "package main\n\nimport (\n\t\"fmt\"\n\tbill \"example.com/m/billing\"\n)\n\nfunc main() {\n\tfmt.Println(bill.Charge(2))\n}\n",
                    )],
                ),
                (
                    "c",
                    &[(
                        "cmd/other.go",
                        "package main\n\nfunc Charge() int { return 1 }\n\nfunc use() int { return Charge() }\n",
                    )],
                ),
            ],
        );
        write(
            &wts[0],
            &[
                (
                    "billing/billing.go",
                    "package billing\n\nfunc Refund(amount int) int {\n\treturn -amount\n}\n",
                ),
                (
                    "orders/orders.go",
                    "package orders\n\nimport \"example.com/m/billing\"\n\nfunc Place() int {\n\treturn billing.Charge(1)\n}\n\nfunc Undo() int {\n\treturn billing.Refund(1)\n}\n",
                ),
            ],
        );
        commit(&wts[0], "a");
        let report = scan(&opts(&wts[0])).unwrap();
        assert_eq!(report.changes.len(), 1, "{report:#?}");
        assert_eq!(report.changes[0].change.kind, ContractKind::Removed);
        let got = summary(&report.notes);
        assert_eq!(got.len(), 1, "{report:#?}");
        assert_eq!(got[0].0, wts[1].display().to_string());
        assert_eq!(got[0].1, "billing/billing.go::Charge");
        assert_eq!(got[0].2, "removed");
        assert_eq!(got[0].3, "cmd/main.go::main:9");
        assert_eq!(
            summary(&report.self_notes),
            vec![(
                "agent-a".to_string(),
                "billing/billing.go::Charge".to_string(),
                "removed".to_string(),
                "orders/orders.go::Place:6".to_string()
            )]
        );
    }

    /// Acceptance: a fields change makes no self note (bead yonk-my0l). Any
    /// use of the type counts as a use, so main's untouched callers — a
    /// method receiver, a test building the value — are code the change does
    /// not touch, and this worktree's own compiler and tests cover its own
    /// struct. Notes to other agents are not affected.
    #[test]
    fn fields_change_makes_no_self_notes() {
        // (label, main's files, a's edits after the base)
        type Case = (
            &'static str,
            &'static [(&'static str, &'static str)],
            &'static [(&'static str, &'static str)],
        );
        let cases: &[Case] = &[
            (
                "go",
                &[
                    (
                        "order.go",
                        "package bench\n\ntype Order struct {\n\tID   int\n\tNote string\n}\n\nfunc (o Order) Summary() string {\n\treturn \"#\"\n}\n",
                    ),
                    (
                        "order_test.go",
                        "package bench\n\nimport \"testing\"\n\nfunc TestSummary(t *testing.T) {\n\tif got := (Order{ID: 7}).Summary(); got != \"#\" {\n\t\tt.Fatalf(\"Summary() = %q\", got)\n\t}\n}\n",
                    ),
                ],
                &[(
                    "order.go",
                    "package bench\n\ntype Order struct {\n\tID int\n}\n\nfunc (o Order) Summary() string {\n\treturn \"#\"\n}\n",
                )],
            ),
            (
                "python",
                &[
                    (
                        "model.py",
                        "from dataclasses import dataclass\n\n\n@dataclass\nclass User:\n    name: str\n    email: str\n    nickname: str = \"\"\n",
                    ),
                    (
                        "test_model.py",
                        "import unittest\n\nfrom model import User\n\n\nclass Model(unittest.TestCase):\n    def test_user(self):\n        self.assertEqual(User(\"Ada\", \"ada@example.com\").email, \"ada@example.com\")\n",
                    ),
                ],
                &[(
                    "model.py",
                    "from dataclasses import dataclass\n\n\n@dataclass\nclass User:\n    name: str\n    email: str\n",
                )],
            ),
        ];
        for (label, base, mine) in cases {
            let tmp = TempDir::new("headsup-scan");
            let (_repo, wts) = fixture(&tmp, base, &[("a", &[])]);
            write(&wts[0], mine);
            commit(&wts[0], label);
            let report = scan(&opts(&wts[0])).unwrap();
            assert_eq!(report.changes.len(), 1, "{label}: {report:#?}");
            assert_eq!(
                report.changes[0].change.kind,
                ContractKind::Fields,
                "{label}: {report:#?}"
            );
            // Main's `Summary`/`TestSummary` and `test_user` use the type
            // without touching the removed field: no self note.
            assert!(report.self_notes.is_empty(), "{label}: {report:#?}");
            assert!(report.warnings.is_empty(), "{label}: {report:#?}");
        }
    }

    /// A fields change and a params change in one file: only the params
    /// change makes a self note, for main's unchanged caller of it.
    #[test]
    fn params_change_keeps_self_note_beside_fields_change() {
        let tmp = TempDir::new("headsup-scan");
        let (_repo, wts) = fixture(
            &tmp,
            &[
                (
                    "shop.go",
                    "package bench\n\ntype Cart struct {\n\tID    int\n\tLabel string\n}\n\nfunc Fee(amount int) int {\n\treturn amount\n}\n",
                ),
                (
                    "use.go",
                    "package bench\n\nfunc Use() (int, string) {\n\treturn Fee(1), (Cart{ID: 2}).Label\n}\n",
                ),
            ],
            &[("a", &[])],
        );
        write(
            &wts[0],
            &[(
                "shop.go",
                "package bench\n\ntype Cart struct {\n\tID int\n}\n\nfunc Fee(amount int, currency string) int {\n\treturn amount\n}\n",
            )],
        );
        commit(&wts[0], "a");
        let report = scan(&opts(&wts[0])).unwrap();
        let kinds: Vec<ContractKind> = report.changes.iter().map(|c| c.change.kind).collect();
        assert_eq!(report.changes.len(), 2, "{report:#?}");
        assert!(
            kinds.contains(&ContractKind::Fields) && kinds.contains(&ContractKind::Params),
            "{report:#?}"
        );
        // `Use` calls `Fee` (params: kept) and builds a `Cart` (fields: no
        // self note), so exactly one self note remains, for the params one.
        assert_eq!(
            summary(&report.self_notes),
            vec![(
                "agent-a".to_string(),
                "shop.go::Fee".to_string(),
                "params".to_string(),
                "use.go::Use:4".to_string()
            )],
            "{report:#?}"
        );
        assert!(report.warnings.is_empty(), "{report:#?}");
    }

    /// No contract change: no notes, and targets are not even listed.
    #[test]
    fn body_only_change_is_quiet() {
        let tmp = TempDir::new("headsup-scan");
        let (_repo, wts) = fixture(
            &tmp,
            &[("src/billing.ts", BILLING_TS)],
            &[
                ("a", &[]),
                (
                    "b",
                    &[(
                        "src/checkout.ts",
                        "import { charge } from './billing';\nexport const x = charge(1);\n",
                    )],
                ),
            ],
        );
        write(
            &wts[0],
            &[(
                "src/billing.ts",
                &BILLING_TS.replace("return amount", "return amount + 1"),
            )],
        );
        let report = scan(&opts(&wts[0])).unwrap();
        assert!(
            report.changes.is_empty() && report.notes.is_empty(),
            "{report:#?}"
        );
    }

    /// No type is related to any owner (beyond the owner itself).
    struct Unrelated;

    impl Related for Unrelated {
        fn related(&self, _: Fam, _: &str, _: &str) -> bool {
            false
        }
    }

    /// Relations read from in-memory files, like [`Hierarchy`] does from a tree.
    struct FilesRel(Vec<(Fam, String, Vec<String>)>);

    impl FilesRel {
        fn new(files: &[(&str, &str)]) -> Self {
            let mut out = Vec::new();
            for (path, src) in files {
                let (lang, fam) = fam_of(path).unwrap();
                let parsed = parse_with_tree(lang, src).unwrap();
                for (n, b) in receiver::type_decls(fam, parsed.tree.root_node(), src) {
                    out.push((fam, n, b));
                }
            }
            FilesRel(out)
        }
    }

    impl Related for FilesRel {
        fn related(&self, fam: Fam, owner: &str, name: &str) -> bool {
            let decls: Vec<(String, Vec<String>)> = self
                .0
                .iter()
                .filter(|(f, _, _)| *f == fam)
                .map(|(_, n, b)| (n.clone(), b.clone()))
                .collect();
            receiver::related_names(owner, &decls).contains(name)
        }
    }

    fn member_want(path: &str, entity: &str) -> Wanted {
        Wanted::from_changes(&[ScannedChange {
            path: path.to_string(),
            change: ContractChange {
                entity: entity.to_string(),
                kind: ContractKind::Params,
                before: None,
                after: None,
                new_name: None,
                fields: None,
            },
        }])
    }

    /// (path, source, the using entities with a note, or none).
    type MemberCase<'a> = (&'a str, &'a str, &'a [&'a str]);

    /// Runs `cases` against the member want `entity` of `path`; each case
    /// sees the relations declared in `others` and in its own file.
    fn check_members(want_path: &str, entity: &str, others: &[(&str, &str)], cases: &[MemberCase]) {
        let wants = member_want(want_path, entity);
        for (path, src, want) in cases {
            let mut files = others.to_vec();
            files.push((path, src));
            let rel = FilesRel::new(&files);
            let got: Vec<String> = file_uses(path, src, &wants, &rel)
                .into_iter()
                .map(|u| u.entity)
                .collect();
            assert_eq!(got, *want, "{path}:\n{src}");
        }
    }

    /// Acceptance: TS/JS member uses match by the receiver's type when it is
    /// known, and by name when it is not.
    #[test]
    fn ts_member_uses_match_the_receiver_type() {
        const IMP: &str = "import { Cart } from './cart';\nimport { Card } from './card';\nimport { Premium } from './premium';\n";
        let others = [(
            "src/premium.ts",
            "import { Cart } from './cart';\nexport class Premium extends Cart {}\n",
        )];
        let cases: Vec<(String, &[&str])> = vec![
            // Known, unrelated types: no note.
            (format!("{IMP}export function f() {{ const c = new Card(); return c.charge(1); }}\n"), &[]),
            (format!("{IMP}export function f(c: Card) {{ return c.charge(1); }}\n"), &[]),
            (format!("{IMP}export function f(c: string[]) {{ return c.charge(1); }}\n"), &[]),
            (format!("{IMP}export function f() {{ const c = {{ charge: () => 1 }}; return c.charge(); }}\n"), &[]),
            (format!("{IMP}export class Mine {{\n  charge() {{ return 1; }}\n  go() {{ return this.charge(); }}\n}}\n"), &[]),
            (format!("{IMP}export function f(c: Card | null) {{ return c!.charge(1); }}\n"), &[]),
            (format!("{IMP}export function f() {{ return new Card().charge(1); }}\n"), &[]),
            // The owner, a subclass (here or in another file): a note.
            (format!("{IMP}export function f() {{ const c = new Cart(); return c.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f(c: Cart) {{ return c.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f(c: Card | Cart) {{ return c.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f(p: Premium) {{ return p.charge(1); }}\n"), &["f"]),
            (format!("{IMP}class Gold extends Cart {{\n  go() {{ return this.charge(1); }}\n}}\n"), &["Gold.go"]),
            (format!("{IMP}export function f() {{ return new Cart().charge(1); }}\n"), &["f"]),
            // Unknown: a note, as before.
            (format!("{IMP}export function f(c) {{ return c.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f(c: any) {{ return c.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f() {{ const c = make(); return c.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f(x) {{ const {{ c }} = x; return c.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f(cs: Card[]) {{ for (const c of cs) {{ c.charge(1); }} }}\n"), &["f"]),
            (format!("{IMP}export function f<T>(c: T) {{ return c.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f() {{ return Cart.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export function f() {{ return w.cart.charge(1); }}\n"), &["f"]),
            (format!("{IMP}export const f = function () {{ return this.charge(1); }};\n"), &["f"]),
            // Scopes are merged: one unknown binding of the name keeps it.
            (format!("{IMP}export function f(c: Card) {{ return c.charge(1); }}\nexport function g(c) {{ return c.charge(2); }}\n"), &["f", "g"]),
        ];
        let cases: Vec<MemberCase> = cases
            .iter()
            .map(|(s, w)| ("src/use.ts", s.as_str(), *w))
            .collect();
        check_members("src/cart.ts", "Cart.charge", &others, &cases);
        // JavaScript: no annotations, constructors still tell.
        check_members(
            "src/cart.js",
            "Cart.charge",
            &[],
            &[
                ("src/use.js", "import { Cart } from './cart';\nexport function f() { const c = new Card(); return c.charge(1); }\n", &[]),
                ("src/use.js", "import { Cart } from './cart';\nexport function f() { const c = new Cart(); return c.charge(1); }\n", &["f"]),
                ("src/use.js", "import { Cart } from './cart';\nexport function f(c, d = 1) { return c.charge(d); }\n", &["f"]),
            ],
        );
    }

    /// Acceptance: `this.field.method` is typed from the class's field and
    /// constructor parameter-property declarations (bead yonk-r7cd).
    #[test]
    fn ts_this_field_receivers_match_the_receiver_type() {
        const IMP: &str = "import { Cart } from './cart';\nimport { Card } from './card';\nimport { Premium } from './premium';\n";
        let others = [(
            "src/premium.ts",
            "import { Cart } from './cart';\nexport class Premium extends Cart {}\n",
        )];
        const GO: &str = "go() { return this.cart.charge(1); }";
        // (class header, class members, expected notes)
        let table: &[(&str, &str, bool)] = &[
            ("class A", "cart: Card; GO", false),
            ("class A", "cart: Card = new Card(); GO", false),
            (
                "class A",
                "constructor(private readonly cart: Card) {} GO",
                false,
            ),
            ("class A", "constructor(public cart?: Card) {} GO", false),
            (
                "class A",
                "#cart: Card; go() { return this.#cart.charge(1); }",
                false,
            ),
            (
                "class A",
                "cart: Card; go() { return this.cart!.charge(1); }",
                false,
            ),
            ("class A", "cart: string[]; GO", false),
            ("class A", "cart: Cart; GO", true),
            ("class A", "cart: Premium; GO", true),
            ("class A", "cart: Card | Cart; GO", true),
            ("class A", "constructor(private cart: Cart) {} GO", true),
            ("class A", "cart = new Cart(); GO", true),
            ("class A", "GO", true),
            ("class A extends B", "GO", true),
            ("class A", "cart: any; GO", true),
            ("class A<T>", "cart: T; GO", true),
            (
                "class A",
                "constructor(cart: Card) { this.cart = cart; } GO",
                true,
            ),
            (
                "class A",
                "cart: Card; reset() { this.cart = make(); } GO",
                true,
            ),
            (
                "class A",
                "cart: Card; get cart() { return make(); } GO",
                true,
            ),
            (
                "class A",
                "cart: Card; go() { return function () { return this.cart.charge(1); }; }",
                true,
            ),
            (
                "class A",
                "cart: Card; go() { return this.a.cart.charge(1); }",
                true,
            ),
            (
                "class A",
                "cart: Card; reset() { this.cart ??= make(); } GO",
                true,
            ),
            (
                "class A",
                "cart: Card; set(c) { (this.cart) = c; } GO",
                true,
            ),
            ("class A", "cart: Card; set(c) { this.cart! = c; } GO", true),
            ("class A", "cart = null; GO", true),
            ("class A", "cart = undefined; GO", true),
            ("class A", "cart = {}; GO", true),
        ];
        let srcs: Vec<String> = table
            .iter()
            .map(|(h, b, _)| format!("{IMP}{h} {{ {} }}\n", b.replace("GO", GO)))
            .collect();
        let cases: Vec<MemberCase> = srcs
            .iter()
            .zip(table)
            .map(|(s, (_, _, note))| {
                let want: &[&str] = if *note { &["A.go"] } else { &[] };
                ("src/use.ts", s.as_str(), want)
            })
            .collect();
        check_members("src/cart.ts", "Cart.charge", &others, &cases);
        let js = "import { Cart } from './cart';\n";
        check_members(
            "src/cart.js",
            "Cart.charge",
            &[],
            &[
                ("src/use.js", &format!("{js}class A {{ cart = new Card(); go() {{ return this.cart.charge(1); }} }}\n"), &[]),
                ("src/use.js", &format!("{js}class A {{ cart = new Cart(); go() {{ return this.cart.charge(1); }} }}\n"), &["A.go"]),
                ("src/use.js", &format!("{js}class A {{ constructor() {{ this.cart = new Cart(); }} go() {{ return this.cart.charge(1); }} }}\n"), &["A.go"]),
                ("src/use.js", &format!("{js}class A {{ cart = null; go() {{ return this.cart.charge(1); }} }}\nconst a = new A();\na.cart = new Cart();\n"), &["A.go"]),
                ("src/use.js", &format!("{js}class A {{ cart = null; go() {{ return this.cart.charge(1); }} }}\n"), &["A.go"]),
                ("src/use.js", &format!("{js}class A {{ cart = {{}}; go() {{ return this.cart.charge(1); }} }}\n"), &["A.go"]),
                ("src/use.js", &format!("{js}class A {{ cart = new Card(); go() {{ return this.cart.charge(1); }} }}\nclass B extends A {{ constructor() {{ super(); this.cart = new Cart(); }} }}\n"), &["A.go"]),
                ("src/use.js", &format!("{js}class A {{ cart = new Card(); set(c) {{ (this.cart) = c; }} go() {{ return this.cart.charge(1); }} }}\n"), &["A.go"]),
            ],
        );
    }

    /// Acceptance: Python member uses match by the receiver's type.
    #[test]
    fn py_member_uses_match_the_receiver_type() {
        const IMP: &str = "from app.cart import Cart\nfrom app.card import Card\nfrom app.premium import Premium\nfrom typing import Optional\n\n\n";
        let others = [(
            "app/premium.py",
            "from app.cart import Cart\n\n\nclass Premium(Cart):\n    pass\n",
        )];
        let cases: Vec<(String, &[&str])> = vec![
            (format!("{IMP}def f():\n    c = Card()\n    return c.charge(1)\n"), &[]),
            (format!("{IMP}def f(c: Card):\n    return c.charge(1)\n"), &[]),
            (format!("{IMP}def f(c: Card = None):\n    return c.charge(1)\n"), &[]),
            (format!("{IMP}def f():\n    c = 'x'\n    return c.charge(1)\n"), &[]),
            (format!("{IMP}class Mine:\n    def charge(self):\n        return 1\n\n    def go(self):\n        return self.charge()\n"), &[]),
            (format!("{IMP}def f():\n    return Card().charge(1)\n"), &[]),
            (format!("{IMP}def f():\n    c = Cart()\n    return c.charge(1)\n"), &["f"]),
            (format!("{IMP}def f(c: Cart):\n    return c.charge(1)\n"), &["f"]),
            (format!("{IMP}def f(c: Card | Cart):\n    return c.charge(1)\n"), &["f"]),
            (format!("{IMP}def f(p: Premium):\n    return p.charge(1)\n"), &["f"]),
            (format!("{IMP}class Gold(Cart):\n    def go(self):\n        return self.charge(1)\n"), &["Gold.go"]),
            (format!("{IMP}def f(c):\n    return c.charge(1)\n"), &["f"]),
            (format!("{IMP}def f(c=None):\n    return c.charge(1)\n"), &["f"]),
            (format!("{IMP}def f(c: Optional[Card]):\n    return c.charge(1)\n"), &["f"]),
            (format!("{IMP}def f(cs):\n    for c in cs:\n        c.charge(1)\n"), &["f"]),
            (format!("{IMP}def f():\n    c = make()\n    return c.charge(1)\n"), &["f"]),
            (format!("{IMP}def f():\n    return Cart.charge(1)\n"), &["f"]),
            (format!("{IMP}def f(c: Card):\n    def g(self):\n        return self.charge(1)\n    return g\n"), &["f"]),
        ];
        let cases: Vec<MemberCase> = cases
            .iter()
            .map(|(s, w)| ("app/use.py", s.as_str(), *w))
            .collect();
        check_members("app/cart.py", "Cart.charge", &others, &cases);
    }

    /// Acceptance: Go member uses match by the receiver's type (embedding
    /// promotes methods, so an embedding struct is related).
    #[test]
    fn go_member_uses_match_the_receiver_type() {
        const IMP: &str = "package use\n\nimport \"example.com/m/billing\"\n\n";
        let cases: Vec<(String, &[&str])> = vec![
            (format!("{IMP}type Card struct{{}}\n\nfunc (c *Card) Charge() int {{ return 1 }}\n\nfunc F() int {{\n\tc := &Card{{}}\n\treturn c.Charge()\n}}\n"), &[]),
            (format!("{IMP}func F(c *billing.Card) int {{\n\treturn c.Charge()\n}}\n"), &[]),
            (format!("{IMP}func F() int {{\n\tvar s string\n\treturn s.Charge()\n}}\n"), &[]),
            (format!("{IMP}func F() int {{\n\treturn billing.Charge(1)\n}}\n"), &[]),
            // A local that shadows the package name.
            (format!("{IMP}func F() int {{\n\tbilling := billing.NewCart()\n\treturn billing.Charge(1)\n}}\n"), &["F"]),
            (format!("{IMP}func F() int {{\n\tc := billing.Cart{{}}\n\treturn c.Charge()\n}}\n"), &["F"]),
            (format!("{IMP}func F(c *billing.Cart) int {{\n\treturn c.Charge()\n}}\n"), &["F"]),
            (format!("{IMP}func F() int {{\n\tc := new(billing.Cart)\n\treturn c.Charge()\n}}\n"), &["F"]),
            (format!("{IMP}type Premium struct {{\n\t*billing.Cart\n}}\n\nfunc (p *Premium) Go() int {{\n\treturn p.Charge()\n}}\n"), &["Premium.Go"]),
            (format!("{IMP}func F() int {{\n\tc := billing.NewCart()\n\treturn c.Charge()\n}}\n"), &["F"]),
            (format!("{IMP}func F(cs []billing.Cart) {{\n\tfor _, c := range cs {{\n\t\tc.Charge()\n\t}}\n}}\n"), &["F"]),
            (format!("{IMP}func F[T any](c T) int {{\n\treturn c.Charge()\n}}\n"), &["F"]),
        ];
        let cases: Vec<MemberCase> = cases
            .iter()
            .map(|(s, w)| ("use/use.go", s.as_str(), *w))
            .collect();
        check_members("billing/cart.go", "Cart.Charge", &[], &cases);
    }

    /// Acceptance, end to end: A changes `Cart.charge`; B calls `charge` on
    /// a `Card` (no note), C on a `Cart` (a note), D on a `Premium` whose
    /// class, declared on the default branch, extends `Cart` (a note: the
    /// hierarchy is read from D's tree).
    #[test]
    fn member_notes_follow_the_receiver_type() {
        let tmp = TempDir::new("headsup-scan");
        let cart =
            "export class Cart {\n  charge(amount: number): number {\n    return amount;\n  }\n}\n";
        let use_with = |ty: &str| {
            format!("import {{ Cart }} from './cart';\nimport {{ {ty} }} from './{}';\n\nexport function pay(c: {ty}): number {{\n  return c.charge(1);\n}}\n", ty.to_lowercase())
        };
        let (b, c, d) = (use_with("Card"), use_with("Cart"), use_with("Premium"));
        let (_repo, wts) = fixture(
            &tmp,
            &[
                ("src/cart.ts", cart),
                (
                    "src/card.ts",
                    "export class Card {\n  charge(n: number) { return n; }\n}\n",
                ),
                (
                    "src/premium.ts",
                    "import { Cart } from './cart';\nexport class Premium extends Cart {}\n",
                ),
            ],
            &[
                ("a", &[]),
                ("b", &[("src/b.ts", &b)]),
                ("c", &[("src/c.ts", &c)]),
                ("d", &[("src/d.ts", &d)]),
            ],
        );
        write(
            &wts[0],
            &[(
                "src/cart.ts",
                &cart.replace("amount: number)", "amount: number, currency: string)"),
            )],
        );
        let report = scan(&opts(&wts[0])).unwrap();
        assert_eq!(report.changes.len(), 1, "{report:#?}");
        let mut got: Vec<String> = report
            .notes
            .iter()
            .map(|n| n.target.entity.clone())
            .collect();
        got.sort();
        assert_eq!(got, ["src/c.ts::pay", "src/d.ts::pay"], "{report:#?}");
        assert!(report.warnings.is_empty(), "{report:#?}");
    }

    #[test]
    fn module_specifiers_resolve() {
        let cases: &[(Fam, &str, &str, &str, bool)] = &[
            (Fam::Ts, "src/a.ts", "./billing", "src/billing.ts", true),
            (
                Fam::Ts,
                "src/x/a.ts",
                "../billing.js",
                "src/billing.ts",
                true,
            ),
            (Fam::Ts, "src/a.ts", "./lib", "src/lib/index.ts", true),
            (
                Fam::Ts,
                "src/a.ts",
                "./other/billing",
                "src/billing.ts",
                false,
            ),
            (Fam::Ts, "a.ts", "../../billing", "billing.ts", false),
            (Fam::Ts, "src/a.ts", "@app/billing", "src/billing.ts", true),
            (Fam::Ts, "src/a.ts", "billing-lib", "src/billing.ts", false),
            (
                Fam::Py,
                "app/shop.py",
                "app.billing",
                "app/billing.py",
                true,
            ),
            (
                Fam::Py,
                "src/app/shop.py",
                "app.billing",
                "src/app/billing.py",
                true,
            ),
            (Fam::Py, "app/shop.py", ".billing", "app/billing.py", true),
            (
                Fam::Py,
                "app/x/shop.py",
                "..billing",
                "app/billing.py",
                true,
            ),
            (Fam::Py, "app/shop.py", "app", "app/__init__.py", true),
            (Fam::Py, "app/shop.py", "billing", "app/xbilling.py", false),
            (
                Fam::Go,
                "cmd/main.go",
                "example.com/m/billing",
                "billing/billing.go",
                true,
            ),
            (
                Fam::Go,
                "cmd/main.go",
                "example.com/m/xbilling",
                "billing/billing.go",
                false,
            ),
            (Fam::Go, "cmd/main.go", "example.com/m", "main.go", false),
        ];
        for (fam, importer, spec, target, want) in cases {
            assert_eq!(
                module_matches(*fam, importer, spec, target),
                *want,
                "{importer} {spec} {target}"
            );
        }
        assert_eq!(go_package("gopkg.in/yaml.v3"), Some("yaml"));
        assert_eq!(go_package("example.com/x/v2"), Some("x"));
    }

    /// Budget: 8 worktrees, 20 changed files. 300 ms is the release target;
    /// a debug build must stay under 2 s.
    #[test]
    fn eight_worktrees_twenty_files_is_fast() {
        let tmp = TempDir::new("headsup-scan");
        let mut base: Vec<(String, String)> = Vec::new();
        for i in 0..20 {
            base.push((
                format!("src/m{i}.ts"),
                format!("export function f{i}(a: number): number {{\n  return a;\n}}\n\nexport function g{i}() {{\n  return {i};\n}}\n"),
            ));
        }
        let base_ref: Vec<(&str, &str)> =
            base.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        let mut wt_files: Vec<(String, Vec<(String, String)>)> = Vec::new();
        for w in 0..8 {
            let mut files = Vec::new();
            for i in 0..20 {
                files.push((
                    format!("src/use{w}_{i}.ts"),
                    format!("import {{ f{i} }} from './m{i}';\nexport function u() {{\n  return f{i}(1);\n}}\n"),
                ));
            }
            wt_files.push((format!("w{w}"), files));
        }
        let wt_refs: Vec<(String, Vec<(&str, &str)>)> = wt_files
            .iter()
            .map(|(n, fs)| {
                (
                    n.clone(),
                    fs.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect(),
                )
            })
            .collect();
        let mut spec: Vec<(&str, &[(&str, &str)])> = vec![("a", &[])];
        spec.extend(wt_refs.iter().map(|(n, fs)| (n.as_str(), fs.as_slice())));
        let (_repo, wts) = fixture(&tmp, &base_ref, &spec);
        for (p, t) in &base {
            write(
                &wts[0],
                &[(
                    p.as_str(),
                    &t.replace("(a: number)", "(a: number, b: number)"),
                )],
            );
        }
        let start = Instant::now();
        let report = scan(&opts(&wts[0])).unwrap();
        let took = start.elapsed();
        assert_eq!(report.changes.len(), 20);
        assert_eq!(report.notes.len(), 8 * 20, "{:?}", report.warnings);
        assert!(took.as_secs_f64() < 2.0, "scan took {took:?}");
    }
}
