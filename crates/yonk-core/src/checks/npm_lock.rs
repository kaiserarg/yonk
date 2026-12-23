//! A merged `package-lock.json` that no longer matches the merged
//! `package.json` (bead yonk-g848, a follow-up of yonk-9m6a).
//!
//! git runs the merge driver once per file, so a lockfile can merge cleanly
//! key by key while the merged manifest next to it asks for other versions.
//! nestjs/nest 8f2d169be5ff: one side bumped vite in `package.json` and the
//! lockfile; the other bumped oxlint in `package.json` only and a nats
//! package in the lockfile. Both files merge cleanly, but the merged
//! lockfile's `packages[""]` still records `oxlint@1.77.0` while the merged
//! `package.json` asks for `1.78.0`, and `npm ci` refuses to install.
//!
//! The rule compares, for each modern npm lockfile (`package-lock.json` or
//! `npm-shrinkwrap.json`, lockfile version 2 or 3, which have `packages`):
//!
//! - the root entry `packages[""]` with the `package.json` beside the
//!   lockfile, and each workspace entry `packages["<dir>"]` whose
//!   `<dir>/package.json` the merge changed, field by field
//!   (`dependencies`, `devDependencies`, `optionalDependencies`,
//!   `peerDependencies`): a name whose spec differs, that the manifest asks
//!   for and the entry lacks, or that the entry still lists and the manifest
//!   dropped;
//! - for an npm semver range or pin, the version the
//!   lockfile installs (`node_modules/<name>`, the workspace's own
//!   `node_modules` first): an incompatible version is reported too, and so
//!   is a `dependencies` or `devDependencies` package with no install at all.
//!
//! For v1, only the sibling manifest's direct dependencies can be checked
//! against top-level installed versions. Extra entries may be hoisted
//! transitive dependencies. Missing optional and peer packages are allowed
//! in every version.
//!
//! It runs when the merge changed the lockfile, or changed a `package.json`;
//! in the latter case, the nearest unchanged lockfile in its directory or an
//! ancestor is checked (that lockfile and a manifest the merge did not change
//! come from the repository, when one is given).
//! A mismatch the base version of the same pair already had is not
//! reported: the merge did not cause it. A file that does not parse as JSON
//! (conflict markers) gives no findings, as the conflict already demands a
//! human. Findings are [`FindingKind::LockfileMismatch`], one per lockfile
//! entry and package name, with the lockfile as the path.

use super::{FileVersions, Finding, FindingKind, RepoFiles};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// Lockfiles (and manifests) larger than this are skipped.
const MAX_LOCK_BYTES: usize = 64 * 1024 * 1024;

/// The manifest fields whose specs a lockfile entry records.
const DEP_FIELDS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

/// The file name of an npm lockfile.
fn is_lockfile(path: &str) -> bool {
    matches!(file_name(path), "package-lock.json" | "npm-shrinkwrap.json")
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The directory of `path`, with its trailing slash (`""` at the root).
fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}

/// The directory of `path`, then each parent directory, ending at the root.
fn ancestor_dirs(path: &str) -> Vec<&str> {
    let mut dirs = Vec::new();
    let mut dir = dir_of(path);
    loop {
        dirs.push(dir);
        if dir.is_empty() {
            return dirs;
        }
        dir = dir_of(&dir[..dir.len() - 1]);
    }
}

/// One lockfile to check: its path and merged and base texts, the entries
/// to compare and, for each, the manifest's merged and base texts.
struct Pair<'a> {
    lock: &'a str,
    lock_merged: &'a str,
    lock_base: &'a str,
    /// `(lockfile entry key, manifest merged, manifest base)`.
    entries: Vec<(String, &'a str, &'a str)>,
}

/// Push a [`FindingKind::LockfileMismatch`] onto `out` for each npm
/// lockfile dependency the merge left out of step with its `package.json`.
/// `repo`, when given, supplies the sibling file the merge did not change,
/// in at most one [`RepoFiles::read`] call.
pub(super) fn lockfile_mismatches(
    files: &[FileVersions],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let by_path: HashMap<&str, &FileVersions> = files.iter().map(|f| (f.path, f)).collect();
    // Unchanged files to read: a lockfile's root manifest, or the possible
    // lockfiles beside a changed manifest and in its ancestor directories.
    let mut wanted: Vec<String> = Vec::new();
    for f in files {
        if f.merged.is_empty() {
            continue;
        }
        let dir = dir_of(f.path);
        if is_lockfile(f.path) {
            let manifest = format!("{dir}package.json");
            if !by_path.contains_key(manifest.as_str()) && !wanted.contains(&manifest) {
                wanted.push(manifest);
            }
        } else if file_name(f.path) == "package.json" {
            let in_node_modules = f.path.split('/').any(|s| s == "node_modules");
            for (depth, dir) in ancestor_dirs(f.path).into_iter().enumerate() {
                if depth > 0 && in_node_modules {
                    break;
                }
                let has_lock = ["package-lock.json", "npm-shrinkwrap.json"]
                    .iter()
                    .any(|n| by_path.contains_key(format!("{dir}{n}").as_str()));
                if has_lock {
                    break;
                }
                for name in ["npm-shrinkwrap.json", "package-lock.json"] {
                    let lock = format!("{dir}{name}");
                    if !wanted.contains(&lock) {
                        wanted.push(lock);
                    }
                }
            }
        }
    }
    let read: Vec<Option<String>> = match repo {
        Some(repo) if !wanted.is_empty() => repo.read(&wanted),
        _ => Vec::new(),
    };
    let unchanged: HashMap<&str, &str> = wanted
        .iter()
        .zip(&read)
        .filter_map(|(p, t)| Some((p.as_str(), t.as_deref()?)))
        .filter(|(_, t)| t.len() <= MAX_LOCK_BYTES)
        .collect();
    // (merged, base) of a path: the merge's versions, else the unchanged
    // repository text for both.
    let versions = |path: &str| -> Option<(&str, &str)> {
        match by_path.get(path) {
            Some(f) => Some((f.merged, f.base)),
            None => unchanged.get(path).map(|t| (*t, *t)),
        }
    };

    let mut pairs: Vec<Pair> = Vec::new();
    let mut pair_by_lock: HashMap<&str, usize> = HashMap::new();
    for f in files {
        if f.merged.is_empty() {
            continue;
        }
        let dir = dir_of(f.path);
        if is_lockfile(f.path) {
            let mut entries = Vec::new();
            if let Some((m, b)) = versions(&format!("{dir}package.json")) {
                entries.push((String::new(), m, b));
            }
            // Workspaces whose manifest the merge changed.
            for g in files {
                let Some(ws) = g
                    .path
                    .strip_prefix(dir)
                    .and_then(|p| p.strip_suffix("/package.json"))
                else {
                    continue;
                };
                if !ws.is_empty() && !ws.split('/').any(|s| s == "node_modules") {
                    entries.push((ws.to_owned(), g.merged, g.base));
                }
            }
            pairs.push(Pair {
                lock: f.path,
                lock_merged: f.merged,
                lock_base: f.base,
                entries,
            });
        } else if file_name(f.path) == "package.json" {
            let in_node_modules = f.path.split('/').any(|s| s == "node_modules");
            'dirs: for (depth, dir) in ancestor_dirs(f.path).into_iter().enumerate() {
                if depth > 0 && in_node_modules {
                    break;
                }
                let has_lock = ["package-lock.json", "npm-shrinkwrap.json"]
                    .iter()
                    .any(|n| by_path.contains_key(format!("{dir}{n}").as_str()));
                if has_lock {
                    break;
                }
                for name in ["npm-shrinkwrap.json", "package-lock.json"] {
                    let lock = format!("{dir}{name}");
                    if let Some((&lock, &text)) = unchanged.get_key_value(lock.as_str()) {
                        let Some(entry) = f
                            .path
                            .strip_prefix(dir)
                            .and_then(|p| p.strip_suffix("package.json"))
                            .map(|p| p.trim_end_matches('/'))
                        else {
                            break 'dirs;
                        };
                        if let Some(&i) = pair_by_lock.get(lock) {
                            pairs[i].entries.push((entry.to_owned(), f.merged, f.base));
                        } else {
                            pair_by_lock.insert(lock, pairs.len());
                            pairs.push(Pair {
                                lock,
                                lock_merged: text,
                                lock_base: text,
                                entries: vec![(entry.to_owned(), f.merged, f.base)],
                            });
                        }
                        break 'dirs;
                    }
                }
            }
        }
    }

    for pair in &pairs {
        check_pair(pair, out);
    }
}

/// One mismatch: the lockfile entry and package name, and what is wrong.
#[derive(PartialEq, Eq)]
struct Mismatch {
    entry: String,
    name: String,
    detail: String,
    /// The lockfile installs no such package.
    missing: bool,
}

fn check_pair(pair: &Pair, out: &mut Vec<Finding>) {
    if pair.entries.is_empty() || pair.lock_merged.len() > MAX_LOCK_BYTES {
        return;
    }
    let Some(lock) = parse_lock(pair.lock_merged) else {
        return;
    };
    // The base pair, parsed only when the merged one has a mismatch.
    let base_lock = std::cell::OnceCell::new();
    for (entry, manifest, manifest_base) in &pair.entries {
        let found = mismatches(&lock, entry, manifest);
        if found.is_empty() {
            continue;
        }
        let base_found = base_lock
            .get_or_init(|| parse_lock(pair.lock_base))
            .as_ref()
            .map(|base| mismatches(base, entry, manifest_base))
            .unwrap_or_default();
        for m in found {
            if base_found.contains(&m) {
                continue;
            }
            let manifest_path = if entry.is_empty() {
                "package.json".to_owned()
            } else {
                format!("{entry}/package.json")
            };
            let key = match &lock {
                Lock::Modern(_) if m.missing => {
                    format!("packages[{:?}]", format!("node_modules/{}", m.name))
                }
                Lock::Modern(_) => format!("packages[{:?}]", m.entry),
                Lock::Legacy(_) => format!("dependencies[{:?}]", m.name),
            };
            let manifest_path = format!("{}{manifest_path}", dir_of(pair.lock));
            out.push(Finding {
                path: Some(pair.lock.to_owned()),
                kind: FindingKind::LockfileMismatch,
                symbol: m.name.clone(),
                side: None,
                message: format!(
                    "{key} {} {manifest_path}; `npm ci` rejects this lockfile: regenerate it from the merged {manifest_path} (`yonk lock fix {}` prints the command)",
                    m.detail, pair.lock
                ),
            });
        }
    }
}

enum Lock {
    Modern(Map<String, Value>),
    Legacy(Map<String, Value>),
}

fn parse_lock(text: &str) -> Option<Lock> {
    if text.len() > MAX_LOCK_BYTES {
        return None;
    }
    let mut doc = serde_json::from_str::<Map<String, Value>>(text).ok()?;
    match doc.remove("packages") {
        Some(Value::Object(packages)) => Some(Lock::Modern(packages)),
        // A v1 lockfile with nothing installed omits `dependencies`.
        None if doc.get("lockfileVersion")?.as_u64()? == 1 => match doc.remove("dependencies") {
            None => Some(Lock::Legacy(Map::new())),
            Some(Value::Object(deps)) => Some(Lock::Legacy(deps)),
            _ => None,
        },
        _ => None,
    }
}

fn mismatches(lock: &Lock, entry: &str, manifest: &str) -> Vec<Mismatch> {
    let mut out = Vec::new();
    if manifest.len() > MAX_LOCK_BYTES {
        return out;
    }
    let Ok(Value::Object(manifest)) = serde_json::from_str::<Value>(manifest) else {
        return out;
    };
    let (locked, packages) = match lock {
        Lock::Modern(packages) => {
            let Some(Value::Object(locked)) = packages.get(entry) else {
                return out;
            };
            (Some(locked), packages)
        }
        Lock::Legacy(deps) if entry.is_empty() => (None, deps),
        _ => return out,
    };
    let empty = Map::new();
    let mut add = |name: &str, detail: String, missing: bool| {
        out.push(Mismatch {
            entry: entry.to_owned(),
            name: name.to_owned(),
            detail,
            missing,
        });
    };
    let optional = deps(&manifest, "optionalDependencies", &empty);
    for field in DEP_FIELDS {
        if manifest.get(field).is_some_and(|v| !v.is_object()) {
            continue;
        }
        let wants = deps(&manifest, field, &empty);
        if locked
            .and_then(|l| l.get(field))
            .is_some_and(|v| !v.is_object())
        {
            continue;
        }
        let recorded = locked.map(|l| deps(l, field, &empty));
        for (name, spec) in wants {
            let Some(spec) = spec.as_str() else { continue };
            let pkg = if let Some(has) = recorded {
                match has.get(name) {
                    None => {
                        add(
                            name,
                            format!("lacks {field} `{name}`, which `{spec}` asks for in"),
                            false,
                        );
                        continue;
                    }
                    Some(Value::String(l)) if l != spec => {
                        add(
                            name,
                            format!("records {field} `{name}` as `{l}`, but it is `{spec}` in"),
                            false,
                        );
                        continue;
                    }
                    Some(Value::String(_)) => package(packages, entry, name),
                    _ => continue,
                }
            } else {
                packages.get(name)
            };
            let Some(pkg) = pkg else {
                // npm reads a name that is also optional as optional.
                if matches!(field, "dependencies" | "devDependencies")
                    && !optional.contains_key(name)
                    && parse_range(spec).is_some()
                {
                    add(
                        name,
                        format!("is missing, but {field} asks for `{spec}` in"),
                        true,
                    );
                }
                continue;
            };
            // A link (a workspace package) has no version to compare.
            if recorded.is_some() && pkg.get("link").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            if let Some(v) = pkg.get("version").and_then(Value::as_str) {
                if satisfies(spec, v) == Some(false) {
                    add(
                        name,
                        format!("installs `{name}` {v}, but {field} asks for `{spec}` in"),
                        false,
                    );
                }
            }
        }
        if let Some(has) = recorded {
            for (name, l) in has {
                let Some(l) = l.as_str() else { continue };
                if !wants.contains_key(name) {
                    add(
                        name,
                        format!("still records {field} `{name}` (`{l}`), which is gone from"),
                        false,
                    );
                }
            }
        }
    }
    out
}

/// The `field` object of `obj` (a manifest or lockfile entry), `empty`
/// when it has none.
fn deps<'a>(
    obj: &'a Map<String, Value>,
    field: &str,
    empty: &'a Map<String, Value>,
) -> &'a Map<String, Value> {
    obj.get(field).and_then(Value::as_object).unwrap_or(empty)
}

/// The package the lockfile installs for `name` as seen from `entry`: in
/// the workspace's own `node_modules` first, then in that of each parent
/// directory (a workspace can sit inside another), ending at the root's.
fn package<'p>(packages: &'p Map<String, Value>, entry: &str, name: &str) -> Option<&'p Value> {
    let mut dir = entry;
    while !dir.is_empty() {
        if let Some(pkg) = packages.get(&format!("{dir}/node_modules/{name}")) {
            return Some(pkg);
        }
        dir = dir.rfind('/').map_or("", |i| &dir[..i]);
    }
    packages.get(&format!("node_modules/{name}"))
}

/// Longest range spec the parser accepts.
const MAX_SPEC: usize = 4096;
/// `Number.MAX_SAFE_INTEGER`, the largest version part npm accepts.
const MAX_SAFE: u64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    Num(u64),
    Alpha(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Ver {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<Ident>,
}

impl Ver {
    fn triple(&self) -> (u64, u64, u64) {
        (self.major, self.minor, self.patch)
    }
}

impl Ord for Ver {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.triple().cmp(&other.triple()).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for Ver {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Tilde,
    Caret,
}

/// A version with parts that may be missing or `x`.
struct Partial {
    major: Option<u64>,
    minor: Option<u64>,
    patch: Option<u64>,
    pre: Vec<Ident>,
}

type Comparators = Vec<(Op, Ver)>;

fn ver(major: u64, minor: u64, patch: u64) -> Ver {
    Ver {
        major,
        minor,
        patch,
        pre: Vec::new(),
    }
}

/// `major.minor.patch-0`, the lowest prerelease: an exclusive upper bound
/// that also excludes prereleases of the bound.
fn ver0(major: u64, minor: u64, patch: u64) -> Ver {
    Ver {
        pre: vec![Ident::Num(0)],
        ..ver(major, minor, patch)
    }
}

fn is_ident_text(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn parse_idents(s: &str, numeric_rules: bool) -> Option<Vec<Ident>> {
    s.split('.')
        .map(|id| {
            if !is_ident_text(id) {
                return None;
            }
            if id.bytes().all(|b| b.is_ascii_digit()) {
                if numeric_rules && id.len() > 1 && id.starts_with('0') {
                    return None;
                }
                return id.parse().ok().map(Ident::Num);
            }
            Some(Ident::Alpha(id.to_owned()))
        })
        .collect()
}

fn parse_part(s: &str) -> Option<Option<u64>> {
    if matches!(s, "x" | "X" | "*") {
        return Some(None);
    }
    let digits = s.bytes().all(|b| b.is_ascii_digit());
    if s.is_empty() || !digits || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    let n: u64 = s.parse().ok()?;
    (n <= MAX_SAFE).then_some(Some(n))
}

fn parse_partial(s: &str) -> Option<Partial> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let (rest, build) = match s.split_once('+') {
        Some((r, b)) => (r, Some(b)),
        None => (s, None),
    };
    if let Some(b) = build {
        // Build metadata is never compared: validate the text only, since
        // numeric identifiers may exceed u64.
        if !b.split('.').all(is_ident_text) {
            return None;
        }
    }
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(parse_idents(p, true)?)),
        None => (rest, None),
    };
    let mut parts = core.split('.');
    let major = parse_part(parts.next()?)?;
    let minor = parts.next().map_or(Some(None), parse_part)?;
    let patch = parts.next().map_or(Some(None), parse_part)?;
    if parts.next().is_some() {
        return None;
    }
    // npm ignores whatever follows a wildcard (`1.x.3` is `1.x.x`).
    let (minor, patch) = if major.is_none() {
        (None, None)
    } else {
        (minor, patch)
    };
    let patch = if minor.is_none() { None } else { patch };
    let full = major.is_some() && minor.is_some() && patch.is_some();
    if (pre.is_some() || build.is_some()) && !full {
        return None;
    }
    Some(Partial {
        major,
        minor,
        patch,
        pre: pre.unwrap_or_default(),
    })
}

/// The comparators a `[op] partial` term stands for, as npm reads them.
/// An empty list matches everything; `None` is overflow or nothing usable.
fn desugar(op: Option<Op>, p: &Partial) -> Option<Comparators> {
    let nothing = || vec![(Op::Lt, ver0(0, 0, 0))];
    let Some(maj) = p.major else {
        return Some(match op {
            Some(Op::Gt | Op::Lt) => nothing(),
            _ => Vec::new(),
        });
    };
    let next = |n: u64| n.checked_add(1);
    let op = op.unwrap_or(Op::Eq);
    if let (Some(min), Some(pat)) = (p.minor, p.patch) {
        let full = Ver {
            pre: p.pre.clone(),
            ..ver(maj, min, pat)
        };
        let upper = match op {
            Op::Tilde => Some(ver0(maj, next(min)?, 0)),
            Op::Caret if maj > 0 => Some(ver0(next(maj)?, 0, 0)),
            Op::Caret if min > 0 => Some(ver0(0, next(min)?, 0)),
            Op::Caret => Some(ver0(0, 0, next(pat)?)),
            _ => None,
        };
        return Some(match upper {
            Some(u) => vec![(Op::Ge, full), (Op::Lt, u)],
            None => vec![(op, full)],
        });
    }
    // Partial: `maj` or `maj.min`.
    let (low, high) = match p.minor {
        None => (ver(maj, 0, 0), ver0(next(maj)?, 0, 0)),
        Some(min) => (ver(maj, min, 0), ver0(maj, next(min)?, 0)),
    };
    Some(match op {
        Op::Gt => vec![(Op::Ge, ver(high.major, high.minor, 0))],
        Op::Ge => vec![(Op::Ge, low)],
        Op::Lt => vec![(
            Op::Lt,
            Ver {
                pre: vec![Ident::Num(0)],
                ..low
            },
        )],
        Op::Le => vec![(Op::Lt, high)],
        Op::Caret if maj == 0 && p.minor.is_some() => vec![(Op::Ge, low), (Op::Lt, high)],
        Op::Caret if p.minor.is_some() => vec![(Op::Ge, low), (Op::Lt, ver0(next(maj)?, 0, 0))],
        _ => vec![(Op::Ge, low), (Op::Lt, high)],
    })
}

const OPS: [(&str, Op); 8] = [
    ("<=", Op::Le),
    (">=", Op::Ge),
    ("~>", Op::Tilde),
    ("<", Op::Lt),
    (">", Op::Gt),
    ("=", Op::Eq),
    ("~", Op::Tilde),
    ("^", Op::Caret),
];

fn split_op(token: &str) -> (Option<Op>, &str) {
    for (text, op) in OPS {
        if let Some(rest) = token.strip_prefix(text) {
            return (Some(op), rest);
        }
    }
    (None, token)
}

fn parse_hyphen(lo: &str, hi: &str) -> Option<Comparators> {
    let (lo, hi) = (parse_partial(lo.trim())?, parse_partial(hi.trim())?);
    let mut out = Vec::new();
    if let Some(maj) = lo.major {
        let low = Ver {
            major: maj,
            minor: lo.minor.unwrap_or(0),
            patch: lo.patch.unwrap_or(0),
            pre: lo.pre,
        };
        out.push((Op::Ge, low));
    }
    if let Some(maj) = hi.major {
        out.push(match (hi.minor, hi.patch) {
            (Some(min), Some(pat)) => (
                Op::Le,
                Ver {
                    pre: hi.pre,
                    ..ver(maj, min, pat)
                },
            ),
            (Some(min), None) => (Op::Lt, ver0(maj, min.checked_add(1)?, 0)),
            _ => (Op::Lt, ver0(maj.checked_add(1)?, 0, 0)),
        });
    }
    Some(out)
}

fn parse_set(alt: &str) -> Option<Comparators> {
    let alt = alt.trim();
    let words: Vec<&str> = alt.split_whitespace().collect();
    if words.contains(&"-") {
        return match words[..] {
            [lo, "-", hi] => parse_hyphen(lo, hi),
            _ => None,
        };
    }
    let mut out = Vec::new();
    let mut pending: Option<Op> = None;
    let mut dangling = false;
    for token in alt.split_whitespace() {
        let (op, rest) = split_op(token);
        let op = match (pending.take(), op) {
            (Some(prev), None) => Some(prev),
            (Some(_), Some(_)) => return None,
            (None, op) => op,
        };
        if rest.is_empty() {
            op?;
            pending = op;
            dangling = true;
            continue;
        }
        dangling = false;
        out.extend(desugar(op, &parse_partial(rest)?)?);
    }
    (!dangling).then_some(out)
}

/// Parses an npm range into alternatives of comparator sets. `None` means
/// the spec is not a range this parser understands (a tag, a URL, bad
/// syntax, an out-of-range number): inconclusive, never a finding.
fn parse_range(spec: &str) -> Option<Vec<Comparators>> {
    if spec.len() > MAX_SPEC || !spec.is_ascii() {
        return None;
    }
    spec.split("||").map(parse_set).collect()
}

fn parse_installed(installed: &str) -> Option<Ver> {
    if !installed.is_ascii() {
        return None;
    }
    let p = parse_partial(installed)?;
    Some(Ver {
        major: p.major?,
        minor: p.minor?,
        patch: p.patch?,
        pre: p.pre,
    })
}

fn set_matches(set: &Comparators, v: &Ver) -> bool {
    let pass = set.iter().all(|(op, c)| match op {
        Op::Lt => v < c,
        Op::Le => v <= c,
        Op::Gt => v > c,
        Op::Ge => v >= c,
        _ => v == c,
    });
    // A prerelease only satisfies a set that names a prerelease of the
    // same major.minor.patch.
    pass && (v.pre.is_empty()
        || set
            .iter()
            .any(|(_, c)| !c.pre.is_empty() && c.triple() == v.triple()))
}

fn satisfies(spec: &str, installed: &str) -> Option<bool> {
    // npm's `depValid` accepts any installed version for `*` and "".
    if matches!(spec.trim(), "*" | "") {
        return Some(true);
    }
    let range = parse_range(spec)?;
    let version = parse_installed(installed)?;
    Some(range.iter().any(|set| set_matches(set, &version)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn manifest(oxlint: &str, vite: &str) -> String {
        format!(
            "{{\n  \"name\": \"app\",\n  \"devDependencies\": {{\n    \"oxlint\": \"{oxlint}\",\n    \"vite\": \"{vite}\"\n  }}\n}}\n"
        )
    }

    fn lockfile(oxlint: &str, nats: &str, vite: &str) -> String {
        lockfile_installing(oxlint, nats, vite, oxlint)
    }

    fn lockfile_installing(oxlint: &str, nats: &str, vite: &str, oxlint_v: &str) -> String {
        let pkg = |name: &str, v: &str| {
            format!("\"node_modules/{name}\": {{ \"version\": \"{v}\", \"dev\": true }}")
        };
        format!(
            "{{\n  \"name\": \"app\",\n  \"lockfileVersion\": 3,\n  \"packages\": {{\n    \"\": {{\n      \"name\": \"app\",\n      \"devDependencies\": {{ \"oxlint\": \"{oxlint}\", \"vite\": \"{vite}\" }}\n    }},\n    {},\n    {},\n    {}\n  }}\n}}\n",
            pkg("nats", nats),
            pkg("oxlint", oxlint_v),
            pkg("vite", vite.trim_start_matches('^')),
        )
    }

    fn ws_lock(a_spec: &str) -> String {
        format!(
            "{{\"lockfileVersion\":3,\"packages\":{{\"\":{{\"workspaces\":[\"packages/*\"]}},\
             \"packages/a\":{{\"name\":\"a\",\"dependencies\":{{\"left-pad\":\"{a_spec}\"}}}},\
             \"node_modules/a\":{{\"resolved\":\"packages/a\",\"link\":true}},\
             \"node_modules/left-pad\":{{\"version\":\"1.4.0\"}}}}}}"
        )
    }

    fn a_manifest(spec: &str) -> String {
        format!("{{\"name\":\"a\",\"dependencies\":{{\"left-pad\":\"{spec}\"}}}}")
    }

    fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>) -> Vec<Finding> {
        let mut out = Vec::new();
        lockfile_mismatches(files, repo, &mut out);
        out
    }

    struct Repo(Vec<(&'static str, String)>);
    impl RepoFiles for Repo {
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            paths
                .iter()
                .map(|p| self.0.iter().find(|(q, _)| q == p).map(|(_, t)| t.clone()))
                .collect()
        }
    }

    struct RecordingRepo<'a> {
        inner: &'a Repo,
        calls: Cell<usize>,
        paths: RefCell<Vec<String>>,
    }

    impl<'a> RecordingRepo<'a> {
        fn new(inner: &'a Repo) -> Self {
            Self {
                inner,
                calls: Cell::new(0),
                paths: RefCell::new(Vec::new()),
            }
        }
    }

    impl RepoFiles for RecordingRepo<'_> {
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            self.calls.set(self.calls.get() + 1);
            self.paths.borrow_mut().extend(paths.iter().cloned());
            self.inner.read(paths)
        }
    }

    /// nest 8f2d169be5ff in miniature: both files merge cleanly, and the
    /// merged lockfile still locks oxlint 1.77.0 where package.json asks
    /// for 1.78.0.
    #[test]
    fn nest_merge_is_flagged() {
        let (mb, mo, mt, mm) = (
            manifest("1.77.0", "8.0.16"),
            manifest("1.77.0", "8.2.1"),
            manifest("1.78.0", "8.0.16"),
            manifest("1.78.0", "8.2.1"),
        );
        let (lb, lo, lt, lm) = (
            lockfile("1.77.0", "3.3.1", "8.0.16"),
            lockfile("1.77.0", "3.3.1", "8.2.1"),
            lockfile("1.77.0", "3.4.0", "8.0.16"),
            lockfile("1.77.0", "3.4.0", "8.2.1"),
        );
        let files = [
            FileVersions {
                path: "package-lock.json",
                base: &lb,
                ours: &lo,
                theirs: &lt,
                merged: &lm,
            },
            FileVersions {
                path: "package.json",
                base: &mb,
                ours: &mo,
                theirs: &mt,
                merged: &mm,
            },
        ];
        let found = run(&files, None);
        assert_eq!(found.len(), 1, "{found:#?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::LockfileMismatch);
        assert_eq!(f.path.as_deref(), Some("package-lock.json"));
        assert_eq!(f.symbol, "oxlint");
        assert!(f.message.contains("`1.77.0`"), "{}", f.message);
        assert!(f.message.contains("`1.78.0`"), "{}", f.message);
        assert!(f.message.contains("npm ci"), "{}", f.message);
        // The kind is a break, labelled for JSON.
        assert_eq!(f.kind.label(), "lockfile-mismatch");
    }

    /// `(path, base text, merged text)` of one file of a table case.
    type Version = (&'static str, String, String);

    /// Each case is (name, the files of the merge, the expected symbols).
    /// Ours is base and theirs is merged.
    #[test]
    fn table() {
        let root = "{\"workspaces\":[\"packages/*\"]}".to_owned();
        let cases: Vec<(&str, Vec<Version>, Vec<&str>)> = vec![
            (
                "in sync after the merge",
                vec![
                    ("package.json", manifest("1.77.0", "8.0.16"), manifest("1.78.0", "8.2.1")),
                    ("package-lock.json", lockfile("1.77.0", "1", "8.0.16"), lockfile("1.78.0", "1", "8.2.1")),
                ],
                vec![],
            ),
            (
                "range spec in sync, compatible installed version",
                vec![
                    ("package.json", manifest("1.77.0", "8.0.16"), manifest("1.77.0", "^8.2.1")),
                    ("package-lock.json", lockfile("1.77.0", "1", "8.0.16"), lockfile("1.77.0", "1", "^8.2.1")),
                ],
                vec![],
            ),
            (
                "mismatch the base already had is not the merge's",
                vec![
                    ("package.json", manifest("1.78.0", "8.0.16"), manifest("1.78.0", "8.2.1")),
                    ("package-lock.json", lockfile("1.77.0", "1", "8.0.16"), lockfile("1.77.0", "1", "8.2.1")),
                ],
                vec![],
            ),
            (
                "dependency dropped from package.json but still locked",
                vec![
                    ("package.json", manifest("1.77.0", "8.0.16"),
                     "{\"devDependencies\":{\"vite\":\"8.0.16\"}}".to_owned()),
                    ("package-lock.json", lockfile("1.77.0", "1", "8.0.16"), lockfile("1.77.0", "2", "8.0.16")),
                ],
                vec!["oxlint"],
            ),
            (
                "dependency added to package.json but not locked",
                vec![
                    ("package.json", manifest("1.77.0", "8.0.16"),
                     "{\"dependencies\":{\"nats\":\"^3.4.0\"},\"devDependencies\":{\"oxlint\":\"1.77.0\",\"vite\":\"8.0.16\"}}".to_owned()),
                    ("package-lock.json", lockfile("1.77.0", "1", "8.0.16"), lockfile("1.77.0", "2", "8.0.16")),
                ],
                vec!["nats"],
            ),
            (
                "exact spec agrees in packages[\"\"] but another version is installed",
                vec![
                    ("package.json", manifest("1.77.0", "8.0.16"), manifest("1.78.0", "8.0.16")),
                    ("package-lock.json", lockfile("1.77.0", "1", "8.0.16"),
                     lockfile_installing("1.78.0", "1", "8.0.16", "1.77.0")),
                ],
                vec!["oxlint"],
            ),
            (
                "merged lockfile with conflict markers is left to the conflict",
                vec![
                    ("package.json", manifest("1.77.0", "8.0.16"), manifest("1.78.0", "8.0.16")),
                    ("package-lock.json", lockfile("1.77.0", "1", "8.0.16"),
                     format!("<<<<<<< ours\n{}=======\n{}>>>>>>> theirs\n", lockfile("1.77.0", "1", "8.0.16"), lockfile("1.77.0", "2", "8.0.16"))),
                ],
                vec![],
            ),
            (
                "v1 missing direct dependency with a changed pin",
                vec![
                    ("package.json", manifest("1.77.0", "8.0.16"), manifest("1.78.0", "8.0.16")),
                    ("package-lock.json", "{\"lockfileVersion\":1,\"dependencies\":{}}".to_owned(),
                     "{\"lockfileVersion\":1,\"dependencies\":{\"x\":{}}}".to_owned()),
                ],
                vec!["oxlint"],
            ),
            (
                "workspace manifest the merge changed",
                vec![
                    ("package.json", root.clone(), root.clone()),
                    ("packages/a/package.json", a_manifest("^1.3.0"), a_manifest("^1.4.0")),
                    ("package-lock.json", ws_lock("^1.3.0"), ws_lock("^1.3.0") + "\n"),
                ],
                vec!["left-pad"],
            ),
            (
                "workspace in sync",
                vec![
                    ("packages/a/package.json", a_manifest("^1.3.0"), a_manifest("^1.4.0")),
                    ("package-lock.json", ws_lock("^1.3.0"), ws_lock("^1.4.0")),
                ],
                vec![],
            ),
            (
                "lockfile in a subdirectory pairs with its own manifest",
                vec![
                    ("web/package.json", manifest("1.77.0", "8.0.16"), manifest("1.78.0", "8.2.1")),
                    ("web/package-lock.json", lockfile("1.77.0", "1", "8.0.16"), lockfile("1.77.0", "1", "8.2.1")),
                    ("package.json", manifest("1.77.0", "8.0.16"), manifest("1.77.0", "8.0.16")),
                ],
                vec!["oxlint"],
            ),
        ];
        for (name, versions, expect) in cases {
            let files: Vec<FileVersions> = versions
                .iter()
                .map(|(p, b, m)| FileVersions {
                    path: p,
                    base: b,
                    ours: b,
                    theirs: m,
                    merged: m,
                })
                .collect();
            let found = run(&files, None);
            let mut got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
            got.dedup();
            assert_eq!(got, expect, "{name}: {found:#?}");
            assert!(found
                .iter()
                .all(|f| f.kind == FindingKind::LockfileMismatch));
        }
    }

    /// A merge that changed only `package.json` is checked against the
    /// repository's lockfile, and one that changed only the lockfile
    /// against the repository's `package.json`; without a repository
    /// neither is.
    #[test]
    fn unchanged_sibling_comes_from_the_repository() {
        let (mb, mm) = (manifest("1.77.0", "8.0.16"), manifest("1.78.0", "8.0.16"));
        let lock = lockfile("1.77.0", "1", "8.0.16");
        let only_manifest = [FileVersions {
            path: "package.json",
            base: &mb,
            ours: &mb,
            theirs: &mm,
            merged: &mm,
        }];
        let repo = Repo(vec![("package-lock.json", lock.clone())]);
        let found = run(&only_manifest, Some(&repo));
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].path.as_deref(), Some("package-lock.json"));
        assert!(run(&only_manifest, None).is_empty());

        let (lb, lm) = (
            lockfile("1.78.0", "1", "8.0.16"),
            lockfile("1.77.0", "2", "8.0.16"),
        );
        let only_lock = [FileVersions {
            path: "package-lock.json",
            base: &lb,
            ours: &lb,
            theirs: &lm,
            merged: &lm,
        }];
        let repo = Repo(vec![("package.json", mm.clone())]);
        let found = run(&only_lock, Some(&repo));
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].symbol, "oxlint");
        assert!(run(&only_lock, None).is_empty());
    }

    #[test]
    fn workspace_manifest_checked_against_repository_root_lockfile() {
        let base = a_manifest("^1.3.0");
        let merged = a_manifest("^1.4.0");
        let files = [FileVersions {
            path: "packages/a/package.json",
            base: &base,
            ours: &base,
            theirs: &merged,
            merged: &merged,
        }];
        let repo = Repo(vec![("package-lock.json", ws_lock("^1.3.0"))]);
        let found = run(&files, Some(&repo));
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].symbol, "left-pad");
        assert_eq!(found[0].path.as_deref(), Some("package-lock.json"));
        assert!(found[0].message.contains("packages[\"packages/a\"]"));
        assert!(found[0].message.contains("packages/a/package.json"));
        assert!(run(&files, None).is_empty());
    }

    #[test]
    fn repository_root_lockfile_ignores_mismatch_already_in_base() {
        let manifest = a_manifest("^1.4.0");
        let files = [FileVersions {
            path: "packages/a/package.json",
            base: &manifest,
            ours: &manifest,
            theirs: &manifest,
            merged: &manifest,
        }];
        let repo = Repo(vec![("package-lock.json", ws_lock("^1.3.0"))]);
        assert!(run(&files, Some(&repo)).is_empty());
    }

    #[test]
    fn workspace_manifest_in_sync_with_repository_root_lockfile() {
        let base = a_manifest("^1.3.0");
        let merged = a_manifest("^1.4.0");
        let files = [FileVersions {
            path: "packages/a/package.json",
            base: &base,
            ours: &base,
            theirs: &merged,
            merged: &merged,
        }];
        let repo = Repo(vec![("package-lock.json", ws_lock("^1.4.0"))]);
        assert!(run(&files, Some(&repo)).is_empty());
    }

    #[test]
    fn repository_root_lockfile_without_workspace_entry_is_ignored() {
        let base = a_manifest("^1.3.0");
        let merged = a_manifest("^1.4.0");
        let files = [FileVersions {
            path: "tools/x/package.json",
            base: &base,
            ours: &base,
            theirs: &merged,
            merged: &merged,
        }];
        let repo = Repo(vec![("package-lock.json", ws_lock("^1.3.0"))]);
        assert!(run(&files, Some(&repo)).is_empty());
    }

    #[test]
    fn changed_root_lockfile_is_not_read_from_repository() {
        let base = a_manifest("^1.3.0");
        let merged = a_manifest("^1.4.0");
        let lock_base = ws_lock("^1.3.0");
        let lock_merged = lock_base.clone() + "\n";
        let root = "{\"workspaces\":[\"packages/*\"]}".to_owned();
        let files = [
            FileVersions {
                path: "package-lock.json",
                base: &lock_base,
                ours: &lock_base,
                theirs: &lock_merged,
                merged: &lock_merged,
            },
            FileVersions {
                path: "packages/a/package.json",
                base: &base,
                ours: &base,
                theirs: &merged,
                merged: &merged,
            },
        ];
        let repo = Repo(vec![
            ("package.json", root),
            ("package-lock.json", ws_lock("^1.4.0")),
        ]);
        let recording = RecordingRepo::new(&repo);
        let found = run(&files, Some(&recording));
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(recording
            .paths
            .borrow()
            .iter()
            .all(|path| path != "package-lock.json"));
    }

    #[test]
    fn changed_manifests_share_one_root_lockfile_read() {
        let root_base = "{\"workspaces\":[\"packages/*\"]}".to_owned();
        let root_merged =
            "{\"workspaces\":[\"packages/*\"],\"dependencies\":{\"left-pad\":\"^1.4.0\"}}"
                .to_owned();
        let a_base = a_manifest("^1.3.0");
        let a_merged = a_manifest("^1.4.0");
        let files = [
            FileVersions {
                path: "package.json",
                base: &root_base,
                ours: &root_base,
                theirs: &root_merged,
                merged: &root_merged,
            },
            FileVersions {
                path: "packages/a/package.json",
                base: &a_base,
                ours: &a_base,
                theirs: &a_merged,
                merged: &a_merged,
            },
        ];
        let repo = Repo(vec![("package-lock.json", ws_lock("^1.3.0"))]);
        let recording = RecordingRepo::new(&repo);
        let found = run(&files, Some(&recording));
        assert_eq!(found.len(), 2, "{found:#?}");
        assert!(found.iter().any(|f| f.message.contains("packages[\"\"]")));
        assert!(found
            .iter()
            .any(|f| f.message.contains("packages[\"packages/a\"]")));
        assert_eq!(recording.calls.get(), 1);
        assert_eq!(
            recording
                .paths
                .borrow()
                .iter()
                .filter(|path| path.as_str() == "package-lock.json")
                .count(),
            1
        );
    }

    #[test]
    fn node_modules_manifest_does_not_request_ancestor_lockfiles() {
        let base = a_manifest("^1.3.0");
        let merged = a_manifest("^1.4.0");
        let files = [FileVersions {
            path: "node_modules/foo/package.json",
            base: &base,
            ours: &base,
            theirs: &merged,
            merged: &merged,
        }];
        let repo = Repo(vec![("package-lock.json", ws_lock("^1.3.0"))]);
        let recording = RecordingRepo::new(&repo);
        assert!(run(&files, Some(&recording)).is_empty());
        assert_eq!(
            recording.paths.borrow().as_slice(),
            [
                "node_modules/foo/npm-shrinkwrap.json",
                "node_modules/foo/package-lock.json"
            ]
        );
    }

    #[test]
    fn invalid_and_deleted_workspace_manifests_are_ignored() {
        let base = a_manifest("^1.3.0");
        let invalid = "<<<<<<< ours\n{\"dependencies\":{}}".to_owned();
        let files = [
            FileVersions {
                path: "packages/a/package.json",
                base: &base,
                ours: &base,
                theirs: &invalid,
                merged: &invalid,
            },
            FileVersions {
                path: "packages/b/package.json",
                base: &base,
                ours: &base,
                theirs: "",
                merged: "",
            },
        ];
        let repo = Repo(vec![("package-lock.json", ws_lock("^1.3.0"))]);
        assert!(run(&files, Some(&repo)).is_empty());
    }

    /// Files that are not npm manifests or lockfiles, and garbage in them,
    /// give no findings and no panic.
    #[test]
    fn other_files_and_garbage_are_ignored() {
        let files = [
            FileVersions {
                path: "src/package.json.ts",
                base: "",
                ours: "x",
                theirs: "y",
                merged: "z",
            },
            FileVersions {
                path: "package.json",
                base: "{",
                ours: "[1]",
                theirs: "null",
                merged: "\"str\"",
            },
            FileVersions {
                path: "package-lock.json",
                base: "",
                ours: "{\"packages\":[]}",
                theirs: "{\"packages\":{\"\":7}}",
                merged: "{\"packages\":{\"\":{\"dependencies\":{\"a\":1}}}}",
            },
        ];
        assert!(run(&files, None).is_empty());
    }

    #[test]
    fn manifest_ancestor_dirs() {
        assert_eq!(ancestor_dirs("package.json"), [""]);
        assert_eq!(ancestor_dirs("a/package.json"), ["a/", ""]);
        assert_eq!(ancestor_dirs("a/b/package.json"), ["a/b/", "a/", ""]);
    }

    #[test]
    fn npm_ranges() {
        for (spec, yes, no) in [
            ("1.2.3", "1.2.3+build", "1.2.4"),
            ("=1.2.3", "1.2.3", "1.2.2"),
            ("v1.2.3", "1.2.3", "1.3.0"),
            ("^1.2.3", "1.9.0", "2.0.0"),
            ("^0.2.3", "0.2.9", "0.3.0"),
            ("^0.0.3", "0.0.3", "0.0.4"),
            ("~1.2.3", "1.2.9", "1.3.0"),
            ("1.2", "1.2.9", "1.3.0"),
            ("1.x", "1.2.3", "2.0.0"),
            (">=1.2.3 <2", "1.2.3", "2.0.0"),
            ("1 || 3", "3.4.5", "2.0.0"),
            ("1.2 - 2.3", "2.3.9", "2.4.0"),
            (">=1.2.3-beta.1 <2", "1.2.3-beta.2", "1.2.4-beta.1"),
            ("<=1.2.3", "1.2.3", "1.2.4"),
            ("^1 || <=0.1.0", "0.1.0", "0.2.0"),
            ("<=1.2", "1.2.9", "1.3.0"),
            ("<=1", "1.9.9", "2.0.0"),
            ("<=1.x", "1.9.9", "2.0.0"),
            ("<=0", "0.9.9", "1.0.0"),
            ("^1 || <=0", "0.5.0", "2.0.0"),
            (">1.2", "1.3.0", "1.2.9"),
            ("<1.2", "1.1.9", "1.2.0"),
            (">1", "2.0.0", "1.9.9"),
            ("~1", "1.9.9", "2.0.0"),
            ("~1.2", "1.2.9", "1.3.0"),
            ("^1.2", "1.9.0", "2.0.0"),
            ("^0.0", "0.0.9", "0.1.0"),
            ("^0", "0.9.0", "1.0.0"),
            ("1.2 - 2", "2.9.9", "3.0.0"),
            ("1.2.3 - 2.3.4", "2.3.4", "2.3.5"),
            (">= 1.2.3", "1.2.3", "1.2.2"),
            (">=1.2.3 <1.5", "1.4.9", "1.5.0"),
            ("^1.2.3-beta.1", "1.2.3-beta.2", "1.3.0-beta"),
        ] {
            assert_eq!(satisfies(spec, yes), Some(true), "{spec}");
            assert_eq!(satisfies(spec, no), Some(false), "{spec}");
        }
    }

    #[test]
    fn npm_accepts_any_version_for_star() {
        for spec in ["*", " * ", ""] {
            for v in ["1.2.3", "1.2.3-beta", "0.0.0"] {
                assert_eq!(satisfies(spec, v), Some(true), "{spec:?} {v}");
            }
        }
    }

    #[test]
    fn unsupported_input_is_inconclusive() {
        for spec in [
            "latest",
            "git+https://example.org/a",
            "file:../x",
            "workspace:*",
            "npm:x@1",
            "1 || bad",
            "1.2.3 garbage",
            "^18446744073709551615.0.0",
            "1.999999999999999999999999.x",
            "01.2.3",
            "1.2-beta",
        ] {
            assert_eq!(satisfies(spec, "3.0.0"), None, "{spec}");
        }
        for version in ["bad", "1.2", "1.2.🚀", "18446744073709551615.0.0"] {
            assert_eq!(satisfies("^2", version), None);
        }
        for lock in [
            r#"{"dependencies":{}}"#,
            r#"{"lockfileVersion":2,"dependencies":{}}"#,
            "{",
        ] {
            assert!(parse_lock(lock).is_none());
        }
        for lock in [
            r#"{"lockfileVersion":1,"dependencies":{"a":{"version":7}}}"#,
            r#"{"packages":{"":{"dependencies":{"a":false}}}}"#,
        ] {
            assert!(mismatches(
                &parse_lock(lock).unwrap(),
                "",
                r#"{"dependencies":{"a":"^1"}}"#
            )
            .is_empty());
        }
    }

    #[test]
    fn review_regressions() {
        // Anything after a wildcard is ignored.
        assert_eq!(satisfies("1.x.3", "2.0.0"), Some(false));
        assert_eq!(satisfies("1.x.3", "1.9.0"), Some(true));
        assert_eq!(satisfies("1.x.3", "3.0.0-rc"), Some(false));
        // Huge numeric build metadata is not a number.
        assert_eq!(
            satisfies("1.2.3+202612181531123456789", "2.0.0"),
            Some(false)
        );
        assert_eq!(
            satisfies("1.2.3+202612181531123456789", "1.2.3"),
            Some(true)
        );
        assert_eq!(
            satisfies("^1.2.3+99999999999999999999999", "1.5.0"),
            Some(true)
        );
        assert_eq!(
            satisfies("1.2.3", "1.2.3+99999999999999999999999"),
            Some(true)
        );
        // Hyphen ranges split on any whitespace.
        assert_eq!(satisfies("1.2.3\t-\t1.3.0", "2.0.0"), Some(false));
        assert_eq!(satisfies("1.2.3\t-\t1.3.0", "1.2.5"), Some(true));
        assert_eq!(satisfies("1.2.3  -  1.3.0", "2.0.0"), Some(false));
        assert_eq!(satisfies("1.2.3 - 1.3.0 - 2", "2.0.0"), None);
    }

    #[test]
    fn incompatible_upper_bound_is_a_mismatch() {
        assert_eq!(satisfies("<=1.2", "2.0.0"), Some(false));
        let lock = parse_lock(
            r#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"a":"<=1.2"}},"node_modules/a":{"version":"2.0.0"}}}"#,
        )
        .unwrap();
        let found = mismatches(&lock, "", r#"{"dependencies":{"a":"<=1.2"}}"#);
        assert_eq!(found.len(), 1);
        assert!(found[0].detail.contains("installs `a` 2.0.0"));
    }

    #[test]
    fn odd_ranges_never_panic() {
        let long = "^1".repeat(5000);
        for (spec, release) in [
            ("~*", Some(true)),
            ("=*", Some(true)),
            ("^*", Some(true)),
            ("~x", Some(true)),
            (">=*", Some(true)),
            ("<=*", Some(true)),
            ("<*", Some(false)),
            (">*", Some(false)),
            ("~", None),
            ("^", None),
            (">=", None),
            ("- 1", None),
            ("1 -", None),
            ("||", Some(true)),
            ("9007199254740991.x", Some(false)),
            (long.as_str(), None),
        ] {
            assert_eq!(satisfies(spec, "3.0.0"), release, "{spec}");
            let _ = satisfies(spec, "3.0.0-rc");
        }
    }

    #[test]
    fn legacy_lock_without_dependencies() {
        let lock = r#"{"lockfileVersion":1}"#;
        let parsed = parse_lock(lock).unwrap();
        assert_eq!(
            mismatches(&parsed, "", r#"{"dependencies":{"a":"^1"}}"#).len(),
            1
        );
        assert!(mismatches(&parsed, "", r#"{"name":"x"}"#).is_empty());
        assert!(parse_lock(r#"{"lockfileVersion":1,"dependencies":5}"#).is_none());
        let repo = Repo(vec![("package-lock.json", lock.into())]);
        let pkg = |base, merged| {
            run(
                &[FileVersions {
                    path: "package.json",
                    base,
                    merged,
                    ours: base,
                    theirs: merged,
                }],
                Some(&repo),
            )
        };
        let found = pkg(r#"{"name":"x"}"#, r#"{"dependencies":{"a":"^1"}}"#);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("is missing"));
        assert!(found[0].message.contains(r#"dependencies["a"]"#));
        assert!(pkg(r#"{"name":"x"}"#, r#"{"name":"y"}"#).is_empty());
    }

    #[test]
    fn legacy_root_only_and_format_migration() {
        let manifest = r#"{"dependencies":{"@org/a":"^1","alias":"npm:a@2"},"devDependencies":{"b":"2"},"optionalDependencies":{"c":"1"},"peerDependencies":{"d":"1"}}"#;
        let legacy = r#"{"lockfileVersion":1,"dependencies":{"@org/a":{"version":"1.2.3"},"extra":{"version":"1.0.0","dependencies":{"b":{"version":"2.0.0"}}}}}"#;
        let lock = parse_lock(legacy).unwrap();
        assert!(mismatches(&lock, "workspace", manifest).is_empty());
        let missing = mismatches(&lock, "", manifest);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].name, "b");
        let good = legacy.replace("extra", "b").replace("1.0.0", "2.0.0");
        let bad = good.replace("1.2.3", "2.1.0");
        let repo = Repo(vec![("web/package.json", manifest.into())]);
        let check = |base: &str, merged: &str| {
            run(
                &[FileVersions {
                    path: "web/npm-shrinkwrap.json",
                    base,
                    merged,
                    ours: base,
                    theirs: merged,
                }],
                Some(&repo),
            )
        };
        assert!(check("", &good).is_empty());
        let found = check(&good, &bad);
        assert_eq!(found.len(), 1);
        for detail in [
            r#"dependencies["@org/a"]"#,
            "^1",
            "2.1.0",
            "web/package.json",
            "yonk lock fix web/npm-shrinkwrap.json",
        ] {
            assert!(found[0].message.contains(detail), "{found:?}");
        }
        assert!(check(&bad, &bad).is_empty());
        let modern = serde_json::json!({"lockfileVersion":2,"packages":{
            "":serde_json::from_str::<Value>(manifest).unwrap(),
            "node_modules/@org/a":{"version":"2.1.0"},
            "node_modules/b":{"version":"2.0.0"}
        },"dependencies":{"@org/a":{"version":"1.2.3"}}})
        .to_string();
        assert_eq!(check(&good, &modern).len(), 1);
        assert!(check(&bad, &modern).is_empty());
        assert!(check(&modern, &bad).is_empty());
    }

    /// Shrunk from `property_npm_lock.rs`: the root entry's spec came from one
    /// side and the package's removal from the other. `npm ci` (10.9.9) says
    /// `Missing: left-pad@1.3.0 from lock file`.
    #[test]
    fn recorded_but_not_installed() {
        let pair = |fields: Value, version: u8, installed: Value| {
            let mut packages = serde_json::json!({ "": fields });
            if !installed.is_null() {
                packages["node_modules/left-pad"] = installed;
            }
            let lock = serde_json::json!({"lockfileVersion": version, "packages": packages});
            (fields.to_string(), lock.to_string())
        };
        let check = |base: &(String, String), merged: &(String, String)| {
            let file = |path, base, merged| FileVersions {
                path,
                base,
                ours: base,
                theirs: merged,
                merged,
            };
            run(
                &[
                    file("package.json", &base.0, &merged.0),
                    file("package-lock.json", &base.1, &merged.1),
                ],
                None,
            )
        };
        let none = Value::Null;
        for version in [2, 3] {
            let empty = pair(serde_json::json!({}), version, none.clone());
            for field in ["dependencies", "devDependencies"] {
                let fields = serde_json::json!({ field: {"left-pad": "^1.0.0"} });
                let bad = pair(fields.clone(), version, none.clone());
                let found = check(&empty, &bad);
                assert_eq!(found.len(), 1, "{found:?}");
                assert_eq!(found[0].symbol, "left-pad");
                let start = format!(
                    "packages[\"node_modules/left-pad\"] is missing, but {field} asks for `^1.0.0` in package.json;"
                );
                assert!(found[0].message.starts_with(&start), "{found:?}");
                assert!(check(&bad, &bad).is_empty());
                for present in [
                    serde_json::json!({"version": "1.3.0"}),
                    serde_json::json!({"resolved": "left-pad", "link": true}),
                    serde_json::json!({}),
                ] {
                    let good = pair(fields.clone(), version, present);
                    assert!(check(&empty, &good).is_empty());
                }
            }
            for silent in [
                serde_json::json!({"optionalDependencies": {"left-pad": "^1.0.0"}}),
                serde_json::json!({"peerDependencies": {"left-pad": "^1.0.0"}}),
                serde_json::json!({
                    "dependencies": {"left-pad": "^1.0.0"},
                    "optionalDependencies": {"left-pad": "^1.0.0"},
                }),
                serde_json::json!({"dependencies": {"left-pad": "latest"}}),
                serde_json::json!({"dependencies": {"left-pad": "file:../left-pad"}}),
            ] {
                let bare = pair(silent, version, none.clone());
                assert!(check(&empty, &bare).is_empty(), "{bare:?}");
            }
        }
    }

    /// A workspace inside another sees the outer one's `node_modules`.
    #[test]
    fn workspace_install_is_found_in_parent_directories() {
        let mut doc: Value = serde_json::from_str(&ws_lock("^1")).unwrap();
        let packages = doc["packages"].as_object_mut().unwrap();
        packages.remove("node_modules/left-pad");
        packages.insert("packages/a/sub".into(), packages["packages/a"].clone());
        let names = |doc: &Value, entry: &str| -> Vec<String> {
            let lock = parse_lock(&doc.to_string()).unwrap();
            let found = mismatches(&lock, entry, &a_manifest("^1"));
            found.into_iter().map(|m| m.name).collect()
        };
        for entry in ["packages/a", "packages/a/sub"] {
            assert_eq!(names(&doc, entry), ["left-pad"]);
        }
        doc["packages"]["packages/a/node_modules/left-pad"] =
            serde_json::json!({"version": "1.4.0"});
        for entry in ["packages/a", "packages/a/sub"] {
            assert!(names(&doc, entry).is_empty());
        }
    }

    #[test]
    fn workspace_local_version_or_link_shadows_root() {
        let mut doc: Value = serde_json::from_str(&ws_lock("^1")).unwrap();
        let check = |doc: &Value| {
            mismatches(
                &parse_lock(&doc.to_string()).unwrap(),
                "packages/a",
                &a_manifest("^1"),
            )
            .len()
        };
        let local = "packages/a/node_modules/left-pad";
        doc["packages"][local] = serde_json::json!({"version":"2.0.0"});
        assert_eq!(check(&doc), 1);
        doc["packages"]["node_modules/left-pad"]["version"] = "2.0.0".into();
        doc["packages"][local]["version"] = "1.0.0".into();
        assert_eq!(check(&doc), 0);
        doc["packages"][local] = serde_json::json!({"version":"2.0.0","link":true});
        assert_eq!(check(&doc), 0);
    }
}
