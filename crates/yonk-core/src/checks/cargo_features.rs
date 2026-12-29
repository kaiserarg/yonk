//! A new use of a Cargo feature that the other side renamed or removed: in the
//! `Cargo.toml` at the root (bead yonk-1lp83.227), or in the one of a `path`
//! dependency (bead yonk-1lp83.381).
//!
//! One side renames the feature `fast` to `speed`, the other adds the workflow
//! step `cargo build --features fast`. The files merge on their own, and the
//! step stops with "the package 'm' does not contain this feature: fast". Or
//! the other side adds `full = ["fast"]` to the same manifest, which cargo then
//! refuses to parse at all. Or it adds `liby = { path = "../y", features =
//! ["fast"] }` to another crate, and cargo finds no version of `liby` with that
//! feature.
//!
//! A feature is lost if base and the adding side have it, and the removing side
//! and the merge don't. Each finding is a [`FindingKind::BrokenReference`] that
//! blames the side that removed it:
//!
//! - in `Cargo.toml`, one per lost feature, for the first feature list that the
//!   adding side put exactly that name in;
//! - in a file in `.github/workflows/`, one per feature and workflow, for the
//!   first step of the merge with the feature in a `--features` or `-F` that
//!   the adding side added. The step counts if its `cargo` certainly runs at
//!   the root, on this commit's manifest (see [`cargo_uses`]);
//! - in any `Cargo.toml`, one per feature and manifest, for the first
//!   dependency that the adding side gave the feature, if its `path` is the
//!   directory of the manifest that lost it (see [`dependency_uses`]).
//!
//! For the first two, the root manifest is read only when both sides changed
//! it, or one did and a changed workflow has `cargo` with `--features` or `-F`
//! (see [`manifest`]). Only its changed versions are read, and `merged` only when a side lost a
//! feature the other kept. A workflow is read only when its adding side has
//! more lines with that feature than base.
//!
//! For dependencies, manifests are read only when one side changed a
//! `Cargo.toml` with features, and the other one with `path` and `features` in
//! it (see [`removers`]). The merge of the first, and the second, are read only
//! when a feature was lost.
//!
//! # What is missed
//!
//! Whatever can't be told with certainty gives no finding:
//!
//! - A `Cargo.toml` with a multi-line string or anything else the scanner
//!   doesn't read. For workflows and feature lists, one that isn't at the root.
//! - A dependency with `workspace = true`, `git` or `base`, or without a `path`;
//!   the ones in `[workspace.dependencies]`, `[dev_dependencies]` and
//!   `[build_dependencies]`; and a `path` out of the repository.
//! - A dependency on a crate that was moved or renamed.
//! - Manifests the merge didn't change: they are not read, so it isn't noticed
//!   either that one of them used the lost feature before the merge.
//! - In a workspace manifest: feature lists, and a command without a
//!   `-p` that is exactly the name of the root package.
//! - A name that is also an optional dependency, and `dep:x`, `x/y` and
//!   `x?/y`. The feature `default`.
//! - A feature that the removing side still has in a feature list, or in its
//!   version of a workflow or dependency in the merge: that side was broken
//!   already.
//! - `required-features` of a target, and `cfg(feature = "x")` in code.
//! - Workflows the merge didn't change: they are not read, so it isn't noticed
//!   either that one of them was broken before the merge.
//! - Features that aren't in a `run:`: the inputs of an action (`uses:`), or a
//!   matrix. Other commands, such as `cargo install`, `cargo nextest` and
//!   `cross`, and `cargo` behind another word (`time cargo`, `X=1 cargo`).
//! - `cargo` with an option before its subcommand, with `--workspace`,
//!   `--all-features`, `--config` and the like, another `--manifest-path`,
//!   more than one `-p`, or several short options in one word (`-rF`).
//! - The rest of a `run` from the first line with a `;`, `|`, `$`, `#` after a
//!   command or other special character, a `cd`, or control flow. A folded
//!   (`>`) `run`.
//! - A step, job or workflow with a `working-directory` or another shell than
//!   `bash` and `sh`, or that may fail; a job that checks out something else or
//!   may write the manifest; a reusable or templated workflow.
//!
//! Known limits: a removed feature reads as renamed if the same side added
//! exactly one with the same list. An `[alias]` in `.cargo/config.toml` may give
//! `cargo b` another meaning.

use super::{
    is_yaml_block_header, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
};
use crate::structured::{yaml, Structured};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

const MANIFEST: &str = "Cargo.toml";

/// Push a finding onto `out` for each feature that one side removed from a
/// manifest while the other side added a use of it.
pub(super) fn run(files: &[FileVersions], _repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    // `None`: nothing to look at, or a manifest can't be read with certainty.
    out.extend(check(files).unwrap_or_default());
    out.extend(dependency_uses(files));
}

fn changed(f: &FileVersions) -> bool {
    f.ours != f.base || f.theirs != f.base
}

/// The versions of a file, at the indices [`BASE`] to [`MERGED`].
fn texts<'a>(f: &FileVersions<'a>) -> [&'a str; 4] {
    [f.base, f.ours, f.theirs, f.merged]
}

fn text<'a>(f: &FileVersions<'a>, v: usize) -> &'a str {
    texts(f).get(v).copied().unwrap_or("")
}

/// The root manifest, if one side may have lost a feature that the other may
/// have added a use of. Nothing is parsed without it.
fn manifest<'f, 'a>(files: &'f [FileVersions<'a>]) -> Option<&'f FileVersions<'a>> {
    let f = files.iter().find(|f| f.path == MANIFEST)?;
    let complete = [f.base, f.ours, f.theirs, f.merged]
        .iter()
        .all(|t| !t.is_empty() && t.len() <= MAX_FILE_BYTES);
    if !complete || !changed(f) || f.ours == f.theirs || !f.base.contains("features") {
        return None;
    }
    let has_use = |w: &FileVersions| {
        is_workflow(w.path)
            && changed(w)
            && w.merged.contains("cargo")
            && (w.merged.contains("--features") || w.merged.contains("-F"))
    };
    let both = f.ours != f.base && f.theirs != f.base;
    (both || files.iter().any(has_use)).then_some(f)
}

/// A feature that exactly one side lost.
struct Lost<'m> {
    /// The side that lost it.
    side: MergeSide,
    /// The path of the manifest.
    manifest: &'m str,
    name: &'m str,
    removing: &'m Manifest,
    adding: &'m Manifest,
}

/// The features of the manifest at `manifest` that one side lost and the other
/// kept.
fn lost_features<'m>(
    manifest: &'m str,
    base: &'m Manifest,
    ours: &'m Manifest,
    theirs: &'m Manifest,
) -> Vec<Lost<'m>> {
    let mut lost = Vec::new();
    for (side, removing, adding) in [
        (MergeSide::Ours, ours, theirs),
        (MergeSide::Theirs, theirs, ours),
    ] {
        let names = base.features.keys().map(String::as_str);
        lost.extend(
            names
                .filter(|n| {
                    *n != "default"
                        && adding.features.contains_key(*n)
                        && !removing.features.contains_key(*n)
                        && !removing.optional.contains(*n)
                        // That side was broken already.
                        && removing.list_with(n, |_| true).is_none()
                })
                .map(|name| Lost {
                    side,
                    manifest,
                    name,
                    removing,
                    adding,
                }),
        );
    }
    lost
}

fn check(files: &[FileVersions]) -> Option<Vec<Finding>> {
    let file = manifest(files)?;
    let base = &Manifest::parse(file.base)?;
    let read = |text: &str| match text == file.base {
        true => Some(None),
        false => Manifest::parse(text).map(Some),
    };
    let (ours, theirs) = (read(file.ours)?, read(file.theirs)?);
    let ours = ours.as_ref().unwrap_or(base);
    let theirs = theirs.as_ref().unwrap_or(base);
    let mut lost = lost_features(MANIFEST, base, ours, theirs);
    if lost.is_empty() {
        return None;
    }
    let merged = &Manifest::parse(file.merged)?;
    lost.retain(|l| !merged.features.contains_key(l.name) && !merged.optional.contains(l.name));

    let versions = [base, ours, theirs, merged];
    let package = Package {
        name: base.name.as_deref()?,
        workspace: versions.iter().any(|m| m.workspace),
    };
    if versions.iter().any(|m| m.name != base.name) {
        return None;
    }
    let mut found = Vec::new();
    if !package.workspace {
        found.extend(lost.iter().filter_map(|l| added_to_list(l, base, merged)));
    }
    let workflows: Vec<Workflow> = files
        .iter()
        .filter(|f| is_workflow(f.path))
        .map(|f| Workflow::new(f, package))
        .collect();
    if workflows.iter().all(Workflow::is_small) {
        for l in &lost {
            let uses = added_steps(&workflows, l.name, l.side.other());
            found.extend(uses.into_iter().map(|(path, step)| {
                let use_ = format!(
                    "`{}` to the job `{}` (line {})",
                    step.command, step.job, step.line
                );
                l.finding(path, &use_, base, merged)
            }));
        }
    }
    Some(found)
}

/// The finding for a feature list that the adding side put `lost` in.
fn added_to_list(lost: &Lost, base: &Manifest, merged: &Manifest) -> Option<Finding> {
    let list = merged.list_with(lost.name, |list| {
        lost.adding.lists(list, lost.name) && !base.lists(list, lost.name)
    })?;
    let use_ = format!("it to the feature `{list}`");
    Some(lost.finding(MANIFEST, &use_, base, merged))
}

impl Lost<'_> {
    /// `added` is what the other side added.
    fn finding(&self, path: &str, added: &str, base: &Manifest, merged: &Manifest) -> Finding {
        let (remover, adder, name) = (self.side.name(), self.side.other().name(), self.name);
        let manifest = self.manifest;
        let change = match self.new_name(base, merged) {
            Some(new) => format!("{remover} renamed the feature `{name}` to `{new}` in {manifest}"),
            None => format!("{remover} removed the feature `{name}` from {manifest}"),
        };
        Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(self.side),
            message: format!("{change}, but {adder} added {added}"),
        }
    }

    /// The one new feature of the removing side with the list of this one, if
    /// no other feature it lost has that list too.
    fn new_name(&self, base: &Manifest, merged: &Manifest) -> Option<&str> {
        let list = base.features.get(self.name)?;
        let only_in = |a: &Manifest, b: &Manifest| -> usize {
            let same = a.features.iter().filter(|(_, l)| *l == list);
            same.filter(|(n, _)| !b.features.contains_key(*n)).count()
        };
        if only_in(base, self.removing) != 1 || only_in(self.removing, base) != 1 {
            return None;
        }
        let mut new = self.removing.features.iter();
        let (name, _) = new.find(|(n, l)| *l == list && !base.features.contains_key(*n))?;
        merged.features.contains_key(name).then_some(name)
    }
}

// ---------------------------------------------------------------------------
// Dependencies with a `path`.

/// A manifest of the merge; each distinct version is read at most once.
struct ManifestFile<'f, 'a> {
    file: &'f FileVersions<'a>,
    parsed: [OnceCell<Option<Manifest>>; 4],
}

impl ManifestFile<'_, '_> {
    /// Version `v`, or `None` if it can't be read with certainty.
    fn get(&self, v: usize) -> Option<&Manifest> {
        let own = text(self.file, v);
        let same = texts(self.file).iter().position(|t| *t == own)?;
        let read = || Manifest::parse(own);
        self.parsed.get(same)?.get_or_init(read).as_ref()
    }

    /// Whether the removing side has the lost feature in a dependency already,
    /// or may have: its version can't be read.
    fn was_broken(&self, lost: &Lost, package: &str) -> bool {
        let v = lost.side.version();
        if !text(self.file, v).contains(lost.name) {
            return false;
        }
        let Some(manifest) = self.get(v) else {
            return true;
        };
        manifest.deps.iter().any(|(key, dep)| {
            let unclear = dep.unclear && dep.has(lost.name) && dep.package(key) == Some(package);
            unclear || dep.uses(key, self.file.path, lost, package)
        })
    }

    /// The first dependency of the merge that only the adding side gave the
    /// lost feature.
    fn added_use(&self, lost: &Lost, package: &str) -> Option<&str> {
        let adder = lost.side.other().version();
        if text(self.file, adder) == self.file.base || !self.file.merged.contains(lost.name) {
            return None;
        }
        let merged = self.get(MERGED)?;
        merged.name.as_ref()?;
        let (base, removing) = (self.get(BASE)?, self.get(lost.side.version())?);
        let adding = self.get(adder)?;
        let used = |m: &Manifest, key: &Vec<String>| {
            let dep = m.deps.get(key);
            dep.is_some_and(|d| d.uses(key, self.file.path, lost, package))
        };
        let mut keys = merged.deps.keys();
        let key = keys.find(|key| {
            used(merged, key) && used(adding, key) && !used(base, key) && !used(removing, key)
        })?;
        key.last().map(String::as_str)
    }
}

/// A `Cargo.toml` that the merge changed.
fn is_changed_manifest(f: &FileVersions) -> bool {
    let is_manifest = f
        .path
        .strip_suffix(MANIFEST)
        .is_some_and(|dir| dir.is_empty() || dir.ends_with('/'));
    is_manifest && changed(f) && texts(f).iter().all(|t| t.len() <= MAX_FILE_BYTES)
}

/// Whether the file is a manifest that may have lost a feature on `side` only.
fn may_lose(f: &FileVersions, side: MergeSide) -> bool {
    text(f, side.version()) != f.base
        && f.ours != f.theirs
        && f.base.contains("features")
        && texts(f).iter().all(|t| !t.is_empty())
        && is_changed_manifest(f)
}

/// The sides that may have lost a feature that the other side may have added
/// to a dependency. Nothing is parsed if there are none.
fn removers(files: &[FileVersions]) -> Vec<MergeSide> {
    let may_use = |text: &str| text.contains("path") && text.contains("features");
    let may_add = |f: &FileVersions, side: MergeSide| {
        let adding = text(f, side.version());
        adding != f.base && is_changed_manifest(f) && may_use(adding) && may_use(f.merged)
    };
    let mut sides = vec![MergeSide::Ours, MergeSide::Theirs];
    sides.retain(|side| {
        files.iter().any(|f| may_lose(f, *side)) && files.iter().any(|f| may_add(f, side.other()))
    });
    sides
}

/// The findings for dependencies with a `path` to a crate that lost a feature.
fn dependency_uses(files: &[FileVersions]) -> Vec<Finding> {
    let removers = removers(files);
    if removers.is_empty() {
        return Vec::new();
    }
    let manifests: Vec<ManifestFile> = files
        .iter()
        .filter(|f| is_changed_manifest(f))
        .map(|file| ManifestFile {
            file,
            parsed: Default::default(),
        })
        .collect();
    let targets = manifests
        .iter()
        .filter(|m| removers.iter().any(|side| may_lose(m.file, *side)));
    targets
        .filter_map(|target| uses_of(target, &manifests))
        .flatten()
        .collect()
}

/// The findings for the features that `target` lost. `None` if there are none,
/// or it can't be read with certainty.
fn uses_of(target: &ManifestFile, manifests: &[ManifestFile]) -> Option<Vec<Finding>> {
    let base = target.get(BASE)?;
    let ours = target.get(MergeSide::Ours.version())?;
    let theirs = target.get(MergeSide::Theirs.version())?;
    let mut lost = lost_features(target.file.path, base, ours, theirs);
    if lost.is_empty() {
        return None;
    }
    let merged = target.get(MERGED)?;
    let package = base.name.as_deref()?;
    if [ours, theirs, merged].iter().any(|m| m.name != base.name) {
        return None;
    }
    lost.retain(|l| {
        !merged.features.contains_key(l.name)
            && !merged.optional.contains(l.name)
            && !manifests.iter().any(|m| m.was_broken(l, package))
    });
    let mut found = Vec::new();
    for l in &lost {
        for user in manifests {
            if let Some(key) = user.added_use(l, package) {
                let path = user.file.path;
                let use_ = format!("it to the dependency `{key}` in {path}");
                found.push(l.finding(path, &use_, base, merged));
            }
        }
    }
    Some(found)
}

/// The manifest in the directory `dep_path`, as seen from the manifest `user`.
/// `None` for a path that is not certainly in the repository.
fn target_path(user: &str, dep_path: &str) -> Option<String> {
    if dep_path.is_empty() || dep_path.starts_with('/') || dep_path.contains(['\\', ':']) {
        return None;
    }
    let dir = user.strip_suffix(MANIFEST)?;
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in dep_path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    parts.push(MANIFEST);
    Some(parts.join("/"))
}

/// What a manifest says of one dependency.
#[derive(Default)]
struct Dep {
    path: Option<String>,
    package: Option<String>,
    features: Option<Vec<String>>,
    /// Which crate it is, or a field above, can't be told with certainty.
    unclear: bool,
}

impl Dep {
    /// Keeps one field, or a key `within` it.
    fn set(&mut self, field: &str, within: &[&str], value: &str) {
        let clear = match field {
            "path" => put(&mut self.path, string(value)),
            "package" => put(&mut self.package, string(value)),
            "features" => put(&mut self.features, strings(value)),
            "workspace" | "git" | "base" => false,
            _ => return,
        };
        self.unclear |= !clear || !within.is_empty();
    }

    fn has(&self, feature: &str) -> bool {
        let mut features = self.features.iter().flatten();
        features.any(|f| f == feature)
    }

    /// The name of the package; `key` is the one in [`Manifest::deps`].
    fn package<'d>(&'d self, key: &'d [String]) -> Option<&'d str> {
        self.package.as_ref().or(key.last()).map(String::as_str)
    }

    /// Whether the dependency, in the manifest `user`, certainly turns on the
    /// lost feature of `package`.
    fn uses(&self, key: &[String], user: &str, lost: &Lost, package: &str) -> bool {
        let target = || target_path(user, self.path.as_deref()?);
        !self.unclear
            && self.has(lost.name)
            && self.package(key) == Some(package)
            && target().as_deref() == Some(lost.manifest)
    }
}

/// Fills `slot`; `false` if there is no value, or there was one already.
fn put<T>(slot: &mut Option<T>, value: Option<T>) -> bool {
    value.is_some_and(|value| slot.replace(value).is_none())
}

// ---------------------------------------------------------------------------
// The manifest. The scanner is the one of `cargo_deps`.

/// What one version of the `Cargo.toml` says.
#[derive(Default)]
struct Manifest {
    /// The name of the package.
    name: Option<String>,
    /// It is a workspace root, or names one.
    workspace: bool,
    /// The features with their lists.
    features: BTreeMap<String, Vec<String>>,
    /// The keys of the optional dependencies, each a feature of its own.
    optional: BTreeSet<String>,
    /// The dependencies with a field of [`Dep`], by the path of their table and
    /// their key.
    deps: BTreeMap<Vec<String>, Dep>,
}

impl Manifest {
    /// `None` for a text that cannot be read with certainty.
    fn parse(text: &str) -> Option<Self> {
        let mut out = Manifest::default();
        // The table the line is in; `None` in an array of tables.
        let mut table: Option<Vec<String>> = Some(Vec::new());
        for statement in statements(text)? {
            let statement = statement.trim();
            if let Some(header) = statement.strip_prefix("[[") {
                let path = key_path(header.strip_suffix("]]")?)?;
                match path.first().map(String::as_str) {
                    Some("workspace") => out.workspace = true,
                    Some("features") => return None,
                    _ => {}
                }
                table = None;
            } else if let Some(header) = statement.strip_prefix('[') {
                let path = key_path(header.strip_suffix(']')?)?;
                out.item(&path, "")?;
                table = Some(path);
            } else {
                let (key, value) = split_top(statement, '=')?;
                let key = key_path(key)?;
                if let Some(table) = &table {
                    out.value([table.as_slice(), &key].concat(), value.trim(), 0)?;
                }
            }
        }
        Some(out)
    }

    /// Reads `path = value`, inline tables entry by entry.
    fn value(&mut self, path: Vec<String>, value: &str, depth: usize) -> Option<()> {
        // Nothing read here is deeper; stops at pathological nesting.
        const MAX_DEPTH: usize = 8;
        if value.is_empty() || depth > MAX_DEPTH {
            return None;
        }
        self.item(&path, value)?;
        let Some(inner) = value.strip_prefix('{') else {
            return Some(());
        };
        let mut rest = inner.strip_suffix('}')?;
        while !rest.trim().is_empty() {
            let (entry, after) = split_top(rest, ',').unwrap_or((rest, ""));
            let (key, value) = split_top(entry, '=')?;
            let path = [path.as_slice(), &key_path(key)?].concat();
            self.value(path, value.trim(), depth + 1)?;
            rest = after;
        }
        Some(())
    }

    /// Keeps what the check needs of one key, or of one table header (an
    /// empty `value`).
    fn item(&mut self, path: &[String], value: &str) -> Option<()> {
        let keys: Vec<&str> = path.iter().map(String::as_str).collect();
        let dependency = match keys.as_slice() {
            ["target", _, rest @ ..] => rest,
            keys => keys,
        };
        if let ["dependencies" | "dev-dependencies" | "dev_dependencies" | "build-dependencies"
        | "build_dependencies", key, "optional"] = dependency
        {
            if value != "false" {
                self.optional.insert(key.to_string());
            }
        }
        // Cargo may ignore the spellings with `_`.
        if let ["dependencies" | "dev-dependencies" | "build-dependencies", _, field, within @ ..] =
            dependency
        {
            if matches!(
                *field,
                "path" | "package" | "features" | "workspace" | "git" | "base"
            ) {
                let key = path.get(..path.len() - within.len() - 1)?;
                let dep = self.deps.entry(key.to_vec()).or_default();
                dep.set(field, within, value);
            }
        }
        match keys.as_slice() {
            ["package", "name"] => self.name = Some(string(value)?),
            ["package", "workspace", ..] | ["workspace", ..] => self.workspace = true,
            ["features"] if !value.is_empty() && !value.starts_with('{') => return None,
            ["features", name] => {
                let list = strings(value)?;
                if self.features.insert(name.to_string(), list).is_some() {
                    return None;
                }
            }
            ["features", _, ..] => return None,
            _ => {}
        }
        Some(())
    }

    /// Whether the feature `list` turns on exactly `name`.
    fn lists(&self, list: &str, name: &str) -> bool {
        let list = self.features.get(list);
        list.is_some_and(|l| l.iter().any(|f| f == name))
    }

    /// The first feature that turns on exactly `name`, and that `keep` accepts.
    fn list_with(&self, name: &str, keep: impl Fn(&str) -> bool) -> Option<&str> {
        let mut lists = self.features.keys().map(String::as_str);
        lists.find(|list| self.lists(list, name) && keep(list))
    }
}

/// The statements of a TOML text without comments, each on one line. `None` for conflict markers, a multi-line
/// string, or a string or bracket that does not end.
fn statements(text: &str) -> Option<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let marker = |line: &str| {
        ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
            .iter()
            .any(|m| line.starts_with(m))
    };
    if text.contains("\"\"\"") || text.contains("'''") || text.lines().any(marker) {
        return None;
    }
    let mut out = Vec::new();
    let mut now = String::new();
    let mut quote: Option<char> = None;
    let mut open = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(_), '\n') => return None,
            (Some('"'), '\\') => {
                now.push(c);
                now.push(chars.next().filter(|c| *c != '\n')?);
                continue;
            }
            (Some(q), _) => {
                if c == q {
                    quote = None;
                }
            }
            (None, '#' | '\n') => {
                // The newline that ends a comment also ends the statement.
                if c == '#' && !chars.by_ref().any(|c| c == '\n') {
                    break;
                }
                end_line(&mut now, &open, &mut out);
                continue;
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '[') => open.push(']'),
            (None, '{') => open.push('}'),
            (None, ']' | '}') if open.pop() != Some(c) => return None,
            (None, _) => {}
        }
        now.push(c);
    }
    if quote.is_some() || !open.is_empty() {
        return None;
    }
    end_line(&mut now, &open, &mut out);
    Some(out)
}

/// Ends the statement `now` at a newline, unless a bracket is open.
fn end_line(now: &mut String, open: &[char], out: &mut Vec<String>) {
    if !open.is_empty() {
        now.push(' ');
    } else if now.trim().is_empty() {
        now.clear();
    } else {
        out.push(std::mem::take(now));
    }
}

/// `text` around its first `sep` outside strings and brackets.
fn split_top(text: &str, sep: char) -> Option<(&str, &str)> {
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (Some('"'), '\\') => {
                chars.next();
            }
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, _) if c == sep && depth == 0 => {
                return Some((text.get(..i)?, text.get(i + c.len_utf8()..)?));
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    None
}

/// The parts of a dotted key, unquoted.
fn key_path(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    loop {
        let (part, after) = match rest.chars().next()? {
            q @ ('"' | '\'') => {
                let (part, after) = rest.get(1..)?.split_once(q)?;
                (Some(part).filter(|p| !p.contains('\\'))?, after)
            }
            _ => {
                let bare = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
                let end = rest.find(|c| !bare(c)).unwrap_or(rest.len());
                rest.split_at_checked(end)
                    .filter(|(part, _)| !part.is_empty())?
            }
        };
        out.push(part.to_string());
        let after = after.trim_start();
        if after.is_empty() {
            return Some(out);
        }
        rest = after.strip_prefix('.')?.trim_start();
    }
}

/// The content of a string value without escapes.
fn string(value: &str) -> Option<String> {
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = value.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains([quote, '\\'])).then(|| inner.to_string())
}

/// The entries of an array of strings.
fn strings(value: &str) -> Option<Vec<String>> {
    let mut rest = value.strip_prefix('[')?.strip_suffix(']')?;
    let mut out = Vec::new();
    while !rest.trim().is_empty() {
        let (entry, after) = split_top(rest, ',').unwrap_or((rest, ""));
        out.push(string(entry.trim())?);
        rest = after;
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Workflows. The scanner is the one of `make_targets`.

/// The package at the root.
#[derive(Clone, Copy)]
struct Package<'a> {
    name: &'a str,
    /// Its manifest is one of a workspace, so a command must name it.
    workspace: bool,
}

/// One `cargo` with features in a workflow.
struct Use {
    job: String,
    /// The line of the command, from 1.
    line: usize,
    command: String,
    features: Vec<String>,
}

impl Use {
    fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

/// A workflow of the merge; each version is read at most once.
struct Workflow<'a> {
    file: &'a FileVersions<'a>,
    package: Package<'a>,
    uses: [OnceCell<Option<Vec<Use>>>; 4],
    readable: OnceCell<bool>,
}

impl<'a> Workflow<'a> {
    fn new(file: &'a FileVersions<'a>, package: Package<'a>) -> Self {
        Workflow {
            file,
            package,
            uses: Default::default(),
            readable: OnceCell::new(),
        }
    }

    fn versions(&self) -> [&'a str; 4] {
        texts(self.file)
    }

    fn version(&self, v: usize) -> &'a str {
        text(self.file, v)
    }

    fn is_small(&self) -> bool {
        self.versions().iter().all(|t| t.len() <= MAX_FILE_BYTES)
    }

    /// How many lines of version `v` may use the feature `name`.
    fn mentions(&self, name: &str, v: usize) -> usize {
        let text = self.version(v);
        if !text.contains(name) {
            return 0;
        }
        logical_lines(text)
            .filter(|l| !is_comment(l) && may_use(&l.1, name))
            .count()
    }

    /// See [`cargo_uses`].
    fn uses(&self, v: usize) -> Option<&[Use]> {
        let read = || cargo_uses(self.version(v), self.package);
        self.uses.get(v)?.get_or_init(read).as_deref()
    }

    /// Whether each version is in the subset of YAML that the structural merge
    /// reads: no anchors, duplicate keys, tabs or conflict markers.
    fn is_readable(&self) -> bool {
        let readable = |text: &str| {
            let text = match text.ends_with('\n') {
                true => Cow::Borrowed(text),
                false => Cow::Owned(format!("{text}\n")),
            };
            matches!(yaml::merge(&text, &text, &text), Structured::Clean(_))
        };
        *self.readable.get_or_init(|| {
            let mut versions = self.versions().into_iter();
            versions.all(|t| t.is_empty() || readable(t))
        })
    }
}

/// The workflows in which only the side `adder` added a `cargo` with the
/// feature `name`, each with its first such step in the merge.
fn added_steps<'w>(
    workflows: &'w [Workflow],
    name: &str,
    adder: MergeSide,
) -> Vec<(&'w str, &'w Use)> {
    let count = |v: usize| -> usize { workflows.iter().map(|w| w.mentions(name, v)).sum() };
    // A step that moved to another workflow is not new.
    if count(adder.other().version()) > 0 || count(adder.version()) <= count(BASE) {
        return Vec::new();
    }
    let added = |w: &'w Workflow| {
        if w.mentions(name, adder.version()) <= w.mentions(name, BASE) {
            return None;
        }
        let uses = |v| Some(w.uses(v)?.iter().filter(|u| u.has(name)));
        if uses(adder.version())?.count() <= uses(BASE)?.count() {
            return None;
        }
        let mut merged = uses(MERGED)?;
        let step = merged.find(|u| {
            let mut adding = uses(adder.version()).into_iter().flatten();
            adding.any(|a| a.job == u.job)
        })?;
        // Last, as it parses each version.
        w.is_readable().then_some((w.file.path, step))
    };
    workflows.iter().filter_map(added).collect()
}

/// Whether a line of a workflow may turn on the feature `name`: it is about
/// cargo or features, or is an item of a list, perhaps of a matrix.
fn may_use(line: &str, name: &str) -> bool {
    let is_name = |piece: &str| {
        let short = piece.starts_with('-') && !piece.starts_with("--");
        piece.rsplit('/').next() == Some(name)
            || (short && piece.strip_suffix(name).is_some_and(|o| o.ends_with('F')))
    };
    let mut pieces = line.split(|c| !is_name_char(c));
    if !pieces.any(is_name) {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    let item = line.trim().strip_prefix("- ").map(str::trim);
    lower.contains("cargo")
        || lower.contains("feature")
        || item.is_some_and(|i| i.trim_matches(['"', '\'']) == name)
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '+' | '@')
}

/// The lines of `text` with their numbers, each joined with the next ones
/// while it ends in a backslash.
fn logical_lines(text: &str) -> impl Iterator<Item = (usize, Cow<'_, str>)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().zip(1..);
    std::iter::from_fn(move || {
        let (first, number) = lines.next()?;
        let Some(start) = continued(first) else {
            return Some((number, Cow::Borrowed(first)));
        };
        let mut joined = start.to_string();
        for (next, _) in lines.by_ref() {
            joined.push(' ');
            let Some(part) = continued(next) else {
                joined.push_str(next);
                break;
            };
            joined.push_str(part);
        }
        Some((number, Cow::Owned(joined)))
    })
}

/// `line` without the backslash that continues it; `None` if none does.
fn continued(line: &str) -> Option<&str> {
    let slashes = line.len() - line.trim_end_matches('\\').len();
    (slashes % 2 == 1).then(|| line.strip_suffix('\\'))?
}

/// Whether a line of [`logical_lines`] is only a comment. In a shell a
/// backslash doesn't continue one, so a joined line is more than that.
fn is_comment((_, line): &(usize, Cow<str>)) -> bool {
    matches!(line, Cow::Borrowed(l) if l.trim_start().starts_with('#'))
}

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

/// The `cargo` commands with features that certainly run on the manifest at
/// the root. `None` if the workflow can't be read with certainty.
fn cargo_uses(text: &str, package: Package) -> Option<Vec<Use>> {
    const UNCLEAR: [&str; 2] = ["{%", "workflow_call"];
    if UNCLEAR.iter().any(|w| text.contains(w)) {
        return None;
    }
    let mut out = Vec::new();
    for job in parse_jobs(text)? {
        if job.skipped || job.steps.iter().any(Step::replaces_files) {
            continue;
        }
        for step in job.steps.iter().filter(|s| !s.skipped) {
            let lines = logical_lines(step.run.as_deref().unwrap_or(""));
            'run: for (number, line) in lines.filter(|l| !is_comment(l)) {
                let Some(commands) = commands(&line) else {
                    break;
                };
                for words in commands {
                    if changes_context(&words) {
                        break 'run;
                    }
                    let features = features(&words, package).unwrap_or_default();
                    if !features.is_empty() {
                        out.push(Use {
                            job: job.id.clone(),
                            line: step.above + number,
                            command: written(&words),
                            features: features.into_iter().map(String::from).collect(),
                        });
                    }
                }
            }
        }
    }
    Some(out)
}

/// The words of each command of a shell line that has nothing but plain words,
/// quotes around plain characters, and `&&`.
fn commands(line: &str) -> Option<Vec<Vec<String>>> {
    let plain = |c: char| is_name_char(c) || matches!(c, '=' | ':' | ',');
    let mut out = Vec::new();
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_with(String::new);
            }
            (Some(_), ' ' | '\t') => word.get_or_insert_with(String::new).push(c),
            (None, ' ' | '\t') => words.extend(word.take()),
            (None, '&') => {
                chars.next().filter(|c| *c == '&')?;
                words.extend(word.take());
                out.push(std::mem::take(&mut words));
            }
            _ if plain(c) => word.get_or_insert_with(String::new).push(c),
            _ => return None,
        }
    }
    if quote.is_some() {
        return None;
    }
    words.extend(word);
    out.push(words);
    Some(out)
}

/// A command as one could write it, for a message.
fn written(words: &[String]) -> String {
    let quoted = words.iter().map(|w| match w.contains([' ', '\t']) {
        true => format!("\"{w}\""),
        false => w.clone(),
    });
    quoted.collect::<Vec<_>>().join(" ")
}

/// Whether a command may change the directory, what `cargo` means, or whether
/// the later ones run.
fn changes_context(words: &[String]) -> bool {
    let mut words = words.iter().map(String::as_str);
    match words.next().unwrap_or("") {
        "cd" | "pushd" | "popd" | "test" | "exit" | "return" | "if" | "for" | "while" | "until"
        | "case" | "function" | "source" | "." | "exec" | "eval" | "trap" | "alias" | "export" => {
            true
        }
        "set" => words.any(|w| w.starts_with('+')),
        _ => false,
    }
}

/// The features that a `cargo` command turns on in `package`. `None` if it is
/// another command, or it isn't certain that it is about that package.
fn features<'w>(words: &'w [String], package: Package) -> Option<Vec<&'w str>> {
    /// The long options whose value may be the next word.
    const VALUED: [&str; 15] = [
        "features",
        "package",
        "manifest-path",
        "jobs",
        "bin",
        "example",
        "test",
        "bench",
        "profile",
        "target",
        "target-dir",
        "artifact-dir",
        "lockfile-path",
        "message-format",
        "color",
    ];
    let mut words = words.iter().map(String::as_str).peekable();
    words.next_if_eq(&"cargo")?;
    words.next_if(|w| w.starts_with('+'));
    // Whether the rest is for the program from the first plain word on.
    let passes_on = match words.next()? {
        "run" | "r" | "rustc" | "rustdoc" => true,
        "build" | "b" | "check" | "c" | "test" | "t" | "bench" | "doc" | "d" | "clippy" => false,
        _ => return None,
    };
    let mut features = Vec::new();
    let mut named = None;
    while let Some(word) = words.next() {
        if word == "--" {
            break;
        }
        let (option, value) = if let Some(long) = word.strip_prefix("--") {
            match long.split_once('=') {
                Some((option, value)) => (option, Some(value)),
                None => (long, None),
            }
        } else if let Some(short) = word.strip_prefix('-') {
            short_option(short)?
        } else if passes_on {
            break;
        } else {
            continue;
        };
        let value = match value {
            None if VALUED.contains(&option) => words.next_if(|w| !w.starts_with('-')),
            value => value,
        };
        match option {
            "features" => {
                let names = value?.split([',', ' ', '\t']);
                features.extend(names.filter(|n| !n.is_empty()));
            }
            "package" => {
                if value? != package.name || named.replace(()).is_some() {
                    return None;
                }
            }
            "manifest-path" if !matches!(value?, "Cargo.toml" | "./Cargo.toml") => return None,
            "workspace" | "all" | "exclude" | "all-features" | "config" | "help" => return None,
            _ => {}
        }
    }
    (!package.workspace || named.is_some()).then_some(features)
}

/// The long name of a short option without its `-`, and the value in the same
/// word. `None` for one that isn't known, or several in one word.
fn short_option(short: &str) -> Option<(&str, Option<&str>)> {
    let (option, rest) = if let Some(rest) = short.strip_prefix('F') {
        ("features", rest)
    } else if let Some(rest) = short.strip_prefix('p') {
        ("package", rest)
    } else if let Some(rest) = short.strip_prefix('j') {
        let number = rest.strip_prefix('=').unwrap_or(rest);
        if !number.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        ("jobs", rest)
    } else if matches!(short, "q" | "r") || short.trim_start_matches('v').is_empty() {
        return (!short.is_empty()).then_some((short, None));
    } else {
        return None;
    };
    let value = rest.strip_prefix('=').unwrap_or(rest);
    Some((option, (!rest.is_empty()).then_some(value)))
}

#[derive(Default)]
struct Step {
    /// The script, and the number of the line above its first one.
    run: Option<String>,
    above: usize,
    /// Its `run` is not read: elsewhere, never run, or allowed to fail.
    skipped: bool,
    checkout: bool,
    /// Its `with:` sets `path`, `repository` or `ref`.
    placed: bool,
}

impl Step {
    /// Whether later steps may see another manifest than this commit's.
    fn replaces_files(&self) -> bool {
        let run = self.run.as_deref().unwrap_or("");
        (self.checkout && self.placed)
            || logical_lines(run).any(|l| !is_comment(&l) && replaces_files(&l.1))
    }
}

/// Whether a shell line may write files of the repository, or the manifest.
fn replaces_files(line: &str) -> bool {
    const GIT: [&str; 13] = [
        "checkout",
        "switch",
        "clone",
        "apply",
        "am",
        "pull",
        "merge",
        "rebase",
        "reset",
        "restore",
        "revert",
        "cherry-pick",
        "stash",
    ];
    let words: Vec<&str> = line
        .split_whitespace()
        .map(|w| w.trim_matches(|c| !is_name_char(c)))
        .collect();
    let has = |names: &[&str]| words.iter().any(|w| names.contains(w));
    let mut before = "";
    let names_manifest = words.iter().any(|w| {
        let is_option = before == "--manifest-path" || w.starts_with("--manifest-path=");
        before = w;
        w.contains(MANIFEST) && !is_option
    });
    names_manifest
        || (has(&["git", "gh"]) && has(&GIT))
        || (has(&["cargo"]) && has(&["add", "remove", "rm", "init", "new"]))
        || has(&["patch"])
}

#[derive(Default)]
struct Job {
    id: String,
    /// Its steps are not read, as in [`Step::skipped`].
    skipped: bool,
    steps: Vec<Step>,
}

/// The value of a key.
struct Value {
    text: String,
    /// The number of the line above its first one.
    above: usize,
    /// It has escapes, or is folded, which is not read.
    unclear: bool,
}

/// An open key or list item (`-`) around the current line.
struct Open<'a> {
    /// Twice the column, plus one for an item: the items of a list may be at
    /// the column of its key.
    rank: usize,
    key: &'a str,
    /// It has a value on its own line, so nothing may be nested in it.
    valued: bool,
}

fn open<'a>(stack: &mut Vec<Open<'a>>, rank: usize, key: &'a str) -> Option<()> {
    while stack.last().is_some_and(|o| o.rank >= rank) {
        stack.pop();
    }
    if stack.last().is_some_and(|o| o.valued) {
        return None;
    }
    stack.push(Open {
        rank,
        key,
        valued: false,
    });
    Some(())
}

fn path<'a>(stack: &[Open<'a>]) -> Vec<&'a str> {
    stack.iter().map(|o| o.key).collect()
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The jobs of a workflow. `None` if it can't be read with certainty, or its
/// steps run elsewhere by default. The same line scanner as in `make_targets`.
fn parse_jobs(text: &str) -> Option<Vec<Job>> {
    let mut jobs: Vec<Job> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = (1..).zip(text.lines()).peekable();
    while let Some((number, line)) = lines.next() {
        let line = line.trim_end();
        let mut column = indent(line);
        let mut rest = line.trim_start_matches(' ');
        if rest.is_empty() || rest.starts_with('#') || (line == "---" && stack.is_empty()) {
            continue;
        }
        // The column that a block scalar's lines are deeper than.
        let mut owner = column;
        let mut is_item = false;
        while let Some(item) = rest
            .strip_prefix('-')
            .filter(|item| item.is_empty() || item.starts_with(' '))
        {
            open(&mut stack, 2 * column + 1, "-")?;
            if let ["jobs", _, "steps", "-"] = path(&stack).as_slice() {
                jobs.last_mut()?.steps.push(Step::default());
            }
            owner = column;
            is_item = true;
            let item = item.trim_start();
            column += rest.len() - item.len();
            rest = item;
        }
        if rest.is_empty() || rest.starts_with('#') {
            continue;
        }
        let is_flow = rest.starts_with(['{', '[']);
        let (key, value) = match is_flow {
            true => (None, rest),
            false => yaml_split_key(rest),
        };
        if let Some(key) = key {
            open(&mut stack, 2 * column, key.trim_end())?;
            owner = column;
        } else if !is_item || (is_flow && path(&stack).ends_with(&["steps", "-"])) {
            return None;
        }
        let value = if is_yaml_block_header(value) {
            let mut body = Vec::new();
            while let Some((_, line)) =
                lines.next_if(|(_, l)| l.trim().is_empty() || indent(l) > owner)
            {
                body.push(line.trim_end());
            }
            Value {
                text: body.join("\n"),
                above: number,
                unclear: value.starts_with('>'),
            }
        } else {
            let (text, unclear) = scalar(value)?;
            Value {
                text,
                above: number - 1,
                unclear,
            }
        };
        let valued = !value.text.is_empty();
        if key.is_some() {
            set(&mut jobs, &path(&stack), value)?;
        }
        stack.last_mut()?.valued = valued;
    }
    Some(jobs)
}

/// The value of a one-line scalar, and whether it has escapes that are not
/// read. `None` for an unclosed quote, or text after the closing one.
fn scalar(value: &str) -> Option<(String, bool)> {
    let Some((content, after)) = yaml_quoted(value) else {
        return Some((yaml_uncommented(value).to_string(), false));
    };
    // Without a closing quote the content is the rest of the line.
    if content.len() + 1 == value.len() || !yaml_uncommented(after).is_empty() {
        return None;
    }
    Some(match value.starts_with('\'') {
        true => (content.replace("''", "'"), false),
        false => (content.to_string(), content.contains('\\')),
    })
}

/// Whether a setting of `defaults: run:`, or of a step, has its commands run in
/// another directory or by another shell.
fn is_elsewhere(key: &str, value: &str) -> bool {
    match key {
        "working-directory" => true,
        "shell" => !matches!(value, "bash" | "sh"),
        _ => false,
    }
}

/// Whether the key means that a step or job never runs, or may fail.
fn is_optional(key: &str, value: &str) -> bool {
    match key {
        "continue-on-error" => value != "false",
        "if" => matches!(value, "false" | "${{ false }}"),
        _ => false,
    }
}

/// Keep what the check needs of one key. `None` for an inline value where a
/// block is expected, and for a default that has all steps run elsewhere.
fn set(jobs: &mut Vec<Job>, path: &[&str], value: Value) -> Option<()> {
    let text = value.text.as_str();
    match path {
        ["jobs" | "defaults"]
        | ["defaults", "run"]
        | ["jobs", _]
        | ["jobs", _, "steps" | "defaults"]
        | ["jobs", _, "defaults", "run"]
        | ["jobs", _, "steps", "-", "with"]
            if !text.is_empty() =>
        {
            return None
        }
        ["defaults", "run", key] if is_elsewhere(key, text) => return None,
        ["jobs", id] => {
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
            if id.is_empty() || !id.chars().all(plain) {
                return None; // templated
            }
            jobs.push(Job {
                id: id.to_string(),
                ..Job::default()
            });
        }
        ["jobs", _, "defaults", "run", key] => {
            jobs.last_mut()?.skipped |= is_elsewhere(key, text);
        }
        ["jobs", _, "steps", "-", rest @ ..] => {
            let step = jobs.last_mut()?.steps.last_mut()?;
            match rest {
                // An inline value, or a second `run`.
                ["run"] if text.starts_with(['{', '[']) || step.run.is_some() => return None,
                ["run"] => {
                    step.skipped |= value.unclear;
                    step.above = value.above;
                    step.run = Some(value.text);
                }
                ["uses"] => step.checkout = text.contains("checkout"),
                ["with", key] => {
                    step.placed |= matches!(*key, "path" | "repository" | "ref");
                }
                [key] => step.skipped |= is_elsewhere(key, text) || is_optional(key, text),
                _ => {}
            }
        }
        ["jobs", _, key] => jobs.last_mut()?.skipped |= is_optional(key, text),
        _ => {}
    }
    Some(())
}
#[cfg(test)]
mod tests {
    use super::*;

    const BASE_TOML: &str = "[package]\nname = \"m\"\n[features]\nfast = []\n";
    const LOST_TOML: &str = "[package]\nname = \"m\"\n[features]\nspeed = []\n";

    fn file<'a>(path: &'a str, [base, ours, theirs, merged]: [&'a str; 4]) -> FileVersions<'a> {
        FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        }
    }

    #[test]
    fn nothing_is_parsed_unless_both_kinds_of_change_are_there() {
        let lost = file(MANIFEST, [BASE_TOML, LOST_TOML, BASE_TOML, LOST_TOML]);
        let same = file(MANIFEST, [BASE_TOML; 4]);
        let both = file(MANIFEST, [BASE_TOML, LOST_TOML, "x", LOST_TOML]);
        let agreed = file(MANIFEST, [BASE_TOML, LOST_TOML, LOST_TOML, LOST_TOML]);
        let none = file(MANIFEST, ["[package]\n", "a", "[package]\n", "a"]);
        let flow = |merged| file(".github/workflows/w.yml", ["", "", merged, merged]);
        let step = flow("run: cargo build --features fast");
        let kept = file(".github/workflows/w.yml", [step.merged; 4]);
        for (name, files, want) in [
            ("both kinds", [lost, step], true),
            ("short option", [lost, flow("cargo b -Ffast")], true),
            ("both changed the manifest", [both, kept], true),
            ("manifest alone", [lost, kept], false),
            (
                "no features option",
                [lost, flow("run: cargo build")],
                false,
            ),
            ("no cargo", [lost, flow("run: x --features fast")], false),
            ("workflow alone", [same, step], false),
            ("both sides agree", [agreed, step], false),
            ("no features", [none, step], false),
        ] {
            assert_eq!(manifest(&files).is_some(), want, "{name}");
        }
    }

    const USED: &str = "liby = { path = \"../y\", features = [\"fast\"] }";

    #[test]
    fn manifests_are_read_only_for_a_loss_and_a_use() {
        let (fast, quick) = ("[features]\nfast = []", "[features]\nquick = []");
        let target = file("y/Cargo.toml", [fast, quick, fast, quick]);
        let user = |text| file("a/Cargo.toml", ["x", "x", text, text]);
        assert_eq!(removers(&[target, user(USED)]), [MergeSide::Ours]);
        for (name, files) in [
            ("target alone", vec![target]),
            ("user alone", vec![user(USED)]),
            (
                "both sides agree",
                vec![
                    file("y/Cargo.toml", [fast, quick, quick, quick]),
                    user(USED),
                ],
            ),
            (
                "one side does both",
                vec![target, file("a/Cargo.toml", ["x", USED, "x", USED])],
            ),
            ("no path", vec![target, user("liby = { features = [] }")]),
            ("no features", vec![target, user("liby = { path = \"y\" }")]),
            (
                "another file",
                vec![target, file("a/xCargo.toml", ["x", "x", USED, USED])],
            ),
        ] {
            assert_eq!(removers(&files), [], "{name}");
        }
    }

    #[test]
    fn a_path_is_joined_to_the_directory_of_the_manifest() {
        for (user, path, want) in [
            ("a/Cargo.toml", "../y", Some("y/Cargo.toml")),
            ("a/Cargo.toml", "./../y/", Some("y/Cargo.toml")),
            ("a/b/Cargo.toml", "../../y", Some("y/Cargo.toml")),
            ("a/Cargo.toml", "y", Some("a/y/Cargo.toml")),
            ("a/Cargo.toml", "..", Some("Cargo.toml")),
            ("a/Cargo.toml", ".", Some("a/Cargo.toml")),
            ("Cargo.toml", "y//z", Some("y/z/Cargo.toml")),
            ("Cargo.toml", ".", Some("Cargo.toml")),
            ("Cargo.toml", "../y", None),
            ("a/Cargo.toml", "../../a/y", None),
            ("a/Cargo.toml", "", None),
            ("a/Cargo.toml", "/y", None),
            ("a/Cargo.toml", "..\\y", None),
            ("a/Cargo.toml", "C:/y", None),
        ] {
            assert_eq!(target_path(user, path).as_deref(), want, "{user} {path}");
        }
    }
}
