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
//! The rule compares, for each npm lockfile (`package-lock.json` or
//! `npm-shrinkwrap.json`, lockfile version 2 or 3, which have `packages`):
//!
//! - the root entry `packages[""]` with the `package.json` beside the
//!   lockfile, and each workspace entry `packages["<dir>"]` whose
//!   `<dir>/package.json` the merge changed, field by field
//!   (`dependencies`, `devDependencies`, `optionalDependencies`,
//!   `peerDependencies`): a name whose spec differs, that the manifest asks
//!   for and the entry lacks, or that the entry still lists and the manifest
//!   dropped;
//! - for a spec that is an exact version (`1.78.0`), the version the
//!   lockfile installs (`node_modules/<name>`, the workspace's own
//!   `node_modules` first): a different version is reported too.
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
}

fn check_pair(pair: &Pair, out: &mut Vec<Finding>) {
    if pair.entries.is_empty() || pair.lock_merged.len() > MAX_LOCK_BYTES {
        return;
    }
    let Some(lock) = parse_packages(pair.lock_merged) else {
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
            .get_or_init(|| parse_packages(pair.lock_base))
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
            let key = format!("packages[\"{}\"]", m.entry);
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

/// The `packages` object of a lockfile, `None` when the text is not JSON
/// or has no `packages` (lockfile version 1, or not a lockfile).
fn parse_packages(text: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(text).ok()? {
        Value::Object(mut doc) => match doc.remove("packages")? {
            Value::Object(p) => Some(p),
            _ => None,
        },
        _ => None,
    }
}

/// The mismatches of lockfile entry `entry` (in `packages`) against the
/// manifest text `manifest`. None when the manifest does not parse or the
/// lockfile has no such entry (npm then reports it itself; nothing here can
/// say which dependency is off).
fn mismatches(packages: &Map<String, Value>, entry: &str, manifest: &str) -> Vec<Mismatch> {
    let mut out = Vec::new();
    if manifest.len() > MAX_LOCK_BYTES {
        return out;
    }
    let Ok(Value::Object(manifest)) = serde_json::from_str::<Value>(manifest) else {
        return out;
    };
    let Some(Value::Object(locked)) = packages.get(entry) else {
        return out;
    };
    let empty = Map::new();
    let mut push = |name: &str, detail: String| {
        out.push(Mismatch {
            entry: entry.to_owned(),
            name: name.to_owned(),
            detail,
        });
    };
    for field in DEP_FIELDS {
        let wants = deps(&manifest, field, &empty);
        let has = deps(locked, field, &empty);
        for (name, spec) in wants {
            let Some(spec) = spec.as_str() else { continue };
            match has.get(name).and_then(Value::as_str) {
                None => push(
                    name,
                    format!("lacks {field} `{name}`, which `{spec}` asks for in"),
                ),
                Some(l) if l != spec => push(
                    name,
                    format!("records {field} `{name}` as `{l}`, but it is `{spec}` in"),
                ),
                Some(_) => {
                    if let Some(v) = installed(packages, entry, name) {
                        if exact_version(spec).is_some_and(|want| want != v) {
                            push(
                                name,
                                format!(
                                    "installs `{name}` {v}, but {field} asks for exactly `{spec}` in"
                                ),
                            );
                        }
                    }
                }
            }
        }
        for (name, l) in has {
            if !wants.contains_key(name) {
                let l = l.as_str().unwrap_or("?");
                push(
                    name,
                    format!("still records {field} `{name}` (`{l}`), which is gone from"),
                );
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

/// The version the lockfile installs for `name` as seen from `entry`: the
/// workspace's own `node_modules` first, then the root's. `None` for a
/// link (a workspace package) or an entry without a version.
fn installed<'p>(packages: &'p Map<String, Value>, entry: &str, name: &str) -> Option<&'p str> {
    let mut keys = Vec::with_capacity(2);
    if !entry.is_empty() {
        keys.push(format!("{entry}/node_modules/{name}"));
    }
    keys.push(format!("node_modules/{name}"));
    let pkg = keys.iter().find_map(|k| packages.get(k))?;
    if pkg.get("link").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    pkg.get("version")?.as_str()
}

/// The version an exact spec pins (`1.2.3`, `=1.2.3`, `v1.2.3-rc.1`), or
/// `None` for a range, tag, URL or alias.
fn exact_version(spec: &str) -> Option<&str> {
    let v = spec.trim();
    let v = v.strip_prefix('=').unwrap_or(v).trim_start();
    let v = v.strip_prefix('v').unwrap_or(v);
    let core = v.split(['-', '+']).next()?;
    let parts: Vec<&str> = core.split('.').collect();
    let numeric = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let rest_ok = v
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'));
    (numeric && rest_ok).then_some(v)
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
             \"node_modules/left-pad\":{{\"version\":\"1.3.0\"}}}}}}"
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
                "range spec in sync, any installed version",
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
                "lockfile version 1 has no packages and is skipped",
                vec![
                    ("package.json", manifest("1.77.0", "8.0.16"), manifest("1.78.0", "8.0.16")),
                    ("package-lock.json", "{\"lockfileVersion\":1,\"dependencies\":{}}".to_owned(),
                     "{\"lockfileVersion\":1,\"dependencies\":{\"x\":{}}}".to_owned()),
                ],
                vec![],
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
    fn exact_versions() {
        for (spec, want) in [
            ("1.2.3", Some("1.2.3")),
            ("=1.2.3", Some("1.2.3")),
            ("v1.2.3-rc.1", Some("1.2.3-rc.1")),
            ("^1.2.3", None),
            ("~1.2.3", None),
            ("1.2", None),
            ("1.2.x", None),
            ("latest", None),
            ("npm:foo@1.2.3", None),
            (">=1.2.3 <2", None),
            ("", None),
        ] {
            assert_eq!(exact_version(spec), want, "{spec}");
        }
    }
}
