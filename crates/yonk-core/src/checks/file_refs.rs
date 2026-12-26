//! A Dockerfile `COPY` or `ADD`, a workflow step, or an entry point in a
//! `package.json`, that one side added and that names a file the other side
//! moved or deleted (beads yonk-1lp83.50 and yonk-1lp83.191).
//!
//! One side moves `scripts/run.sh`, the other adds `COPY scripts/run.sh /`
//! to the Dockerfile. The two edits don't touch, so the merge is clean, but
//! the image no longer builds, and no unit test sees it. It is reported as a
//! [`FindingKind::BrokenReference`] on the file with the use, with the lost
//! path as the symbol.
//!
//! Uses are read from `Dockerfile` at the repository root (its build context
//! is taken to be the root) and from the files directly in
//! `.github/workflows/`: `uses: ./path`, and a `run:` that calls a script:
//! `./path`, or `bash`, `sh`, `python`, `python3` or `node` and a path, with
//! or without plain arguments after it. `python -m p.tool` (and `python3`)
//! runs `p/tool.py` or `p/tool/__main__.py`, and is reported if the other side
//! removed one of them and the other isn't there. A `run: |` block is read up
//! to the first line that may change the directory, create the file or skip
//! the call, which is any but a comment, `true`, `:`, `pwd`, `ls`, `mkdir`,
//! `chmod`, `set` with the options `euxo`, and an `echo` of plain or quoted
//! text. Line scanners read both kinds of file; a use they can't read with
//! certainty is [doubtful](Use::certain). A doubtful use is never reported,
//! but still shows that a version already had the use.
//!
//! Still missed in a `run:`:
//! - an option before the path (`python -u path`, `bash -x path`);
//! - a quoted or variable path or argument;
//! - `-m` with a single name (`python -m tool` may run an installed module),
//!   with an option before it or its name attached (`-mp.tool`), or in a
//!   workflow that mentions `PYTHONPATH` or `PYTHONSAFEPATH`;
//! - `-m` with a module that the merge also has below another directory
//!   (`src/p/tool.py`), or one deleted together with the `__init__.py` of its
//!   top package: it may be installed now;
//! - `node` with a path that doesn't end in `.js`, `.mjs` or `.cjs` (Node may
//!   add the extension), and other programs (`python3.12`, `ruby`);
//! - in a block, a call with a comment or a `\` after it, and one after any
//!   other command or after another script;
//! - a `>` block of more than one line;
//! - a JavaScript file when the merge changed a TypeScript or JSX file of the
//!   same name, as a build may create it.
//!
//! In any `package.json`, the paths in `bin`, `main`, `module`, `types` and
//! `exports` are uses too, relative to its directory: the merged package
//! installs a command that isn't there, or can't be loaded. A `main` is
//! reported only if nothing that Node would load for it is left, such as
//! `path.js` or the `index.js` of the package. Still missed there:
//! - a path in an array, with `..`, with `*` or another unusual character, or
//!   that the JSON writes with an escape;
//! - an `exports` target without `./`, which Node rejects anyway;
//! - `module` and `types` without an extension;
//! - `typings`, `browser`, `imports`, `files` and `directories`;
//! - a file that is likely build output: one deleted from `dist/` or the like,
//!   or one with a TypeScript or JSX file of the same name beside it or among
//!   the files the merge changed.
//!
//! An empty text stands for a missing file here, so a file that was emptied,
//! not deleted, looks deleted. Our own version is looked up in the
//! repository before anything is reported; an emptied file of theirs can't
//! be told from a deleted one, as [`RepoFiles`] reads our tree.

use super::{
    is_yaml_block_header, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
};
use crate::structured::{yaml, Structured};
use serde_json::Value;
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

/// The names of an action's metadata file.
const ACTION_FILES: [&str; 2] = ["action.yml", "action.yaml"];

/// The extensions of the files `node` runs, and of those a build may compile
/// to one.
const NODE_EXTENSIONS: [&str; 3] = ["js", "mjs", "cjs"];
const COMPILED_EXTENSIONS: [&str; 5] = ["ts", "tsx", "mts", "cts", "jsx"];

/// The extensions of TypeScript declarations, which a build may create.
const DECLARATION_SUFFIXES: [&str; 3] = [".d.ts", ".d.mts", ".d.cts"];

/// What Node adds to a `main` that is no file, in its order, and what it loads
/// from the package's directory if none of those is there either.
const MAIN_SUFFIXES: [&str; 7] = [
    "",
    ".js",
    ".json",
    ".node",
    "/index.js",
    "/index.json",
    "/index.node",
];
const INDEX_FILES: [&str; 3] = ["index.js", "index.json", "index.node"];

/// Directories that usually hold build output.
const OUTPUT_DIRS: [&str; 7] = ["dist", "build", "out", "esm", "cjs", "umd", "es"];

/// What a use names.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    File,
    /// The directory of an action, which holds one of [`ACTION_FILES`].
    Action,
    /// A dotted Python module, which is one of its [`module_files`].
    Module,
}

/// One place that names a path of the repository.
struct Use<'a> {
    kind: Kind,
    /// The path, or the dotted name of a [`Kind::Module`].
    path: &'a str,
    /// The line it is on, from 0.
    line: usize,
    /// That line, without what YAML or a line continuation puts around it.
    text: &'a str,
    /// Whether it surely reads the path from this repository.
    certain: bool,
}

/// A `package.json` that the merge has, and its uses in each version, read
/// when first needed.
struct Package<'f, 'a> {
    file: &'f FileVersions<'a>,
    /// Its directory: empty, or with a `/` at the end.
    dir: &'a str,
    uses: [OnceCell<Option<Vec<PackageUse>>>; 4],
}

/// One path in a `package.json`.
struct PackageUse {
    /// The keys down to it, joined with `/`.
    field: String,
    /// The last of them.
    key: String,
    /// The path as written.
    raw: String,
    /// The path from the root of the repository.
    path: String,
    /// As in [`Use::certain`].
    certain: bool,
}

/// The removed files by path, and the side that removed each.
type Gone<'f, 'a> = HashMap<&'a str, (&'f FileVersions<'a>, MergeSide)>;

/// A finding that only the repository's unchanged files can still refute.
struct Pending {
    finding: Finding,
    /// Paths that must not exist.
    absent: Vec<String>,
}

/// Push a finding onto `out` for each use one side added of a file the other
/// side moved or deleted.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let gone: Gone = files
        .iter()
        .filter_map(|f| Some((f.path, (f, remover(f)?))))
        .collect();
    if gone.is_empty() {
        return;
    }
    let users: Vec<&FileVersions> = files
        .iter()
        .filter(|f| f.path == "Dockerfile" || is_workflow(f.path))
        .filter(|f| versions(f).iter().all(|t| t.len() <= MAX_FILE_BYTES))
        .collect();
    let mut pending = Vec::new();
    for f in &users {
        if !f.merged.is_empty() && (f.ours != f.base || f.theirs != f.base) {
            check_file(f, &users, &gone, files, &mut pending);
        }
    }
    let packages: Vec<Package> = files.iter().filter_map(Package::new).collect();
    for p in packages.iter().filter(|p| p.may_break(&gone)) {
        check_package(p, &packages, &gone, files, &mut pending);
    }
    if let Some(repo) = repo.filter(|_| pending.iter().any(|p| !p.absent.is_empty())) {
        let wanted: Vec<String> = pending.iter().flat_map(|p| p.absent.clone()).collect();
        let mut read = repo.read(&wanted).into_iter();
        pending.retain(|p| {
            let found = read.by_ref().take(p.absent.len());
            found.filter(Option::is_some).count() == 0
        });
    }
    out.extend(pending.into_iter().map(|p| p.finding));
}

fn check_file(
    f: &FileVersions,
    users: &[&FileVersions],
    gone: &Gone,
    files: &[FileVersions],
    pending: &mut Vec<Pending>,
) {
    let Some(mut uses) = uses(f.path, f.merged) else {
        return;
    };
    // Modules last: a module use is skipped if a path use names the same file,
    // but one that turns out to be no break must not hide the path use.
    uses.sort_by_key(|u| u.kind == Kind::Module);
    let mut readable = None;
    let mut seen = HashSet::new();
    for u in uses.iter().filter(|u| u.certain) {
        let lost = match u.kind {
            Kind::File => gone.get(u.path),
            Kind::Action => ACTION_FILES
                .iter()
                .find_map(|name| gone.get(format!("{}/{name}", u.path).as_str())),
            Kind::Module => module_files(u.path)
                .iter()
                .find_map(|file| gone.get(file.as_str())),
        };
        let Some(&(lost, side)) = lost else { continue };
        let path = match u.kind {
            Kind::Module => lost.path,
            Kind::File | Kind::Action => u.path,
        };
        if u.kind == Kind::Module
            && (seen.contains(&(Kind::File, path)) || may_be_module(files, u.path))
        {
            continue;
        }
        if !seen.insert((u.kind, u.path))
            || !is_new(f, users, u, lost.path, side)
            || is_left(files, path)
        {
            continue;
        }
        let new = moved_to(files, lost, side).and_then(|new| match u.kind {
            Kind::File | Kind::Module => Some(new),
            Kind::Action => {
                let (dir, name) = new.rsplit_once('/')?;
                ACTION_FILES.contains(&name).then_some(dir)
            }
        });
        if new.is_none()
            && (is_ignored(files, lost.path, side)
                || (u.kind == Kind::Module && is_package_gone(files, u.path)))
        {
            continue;
        }
        if is_workflow(f.path) && may_be_compiled(files, path) {
            continue;
        }
        // The strict readers cost more, so they run only for a file with
        // something to report.
        if !*readable.get_or_insert_with(|| versions(f).iter().all(|t| is_readable(f.path, t))) {
            return;
        }
        let change = match new {
            Some(new) => format!("moved `{path}` to `{new}`"),
            None => format!("deleted `{path}`"),
        };
        let mut absent = Vec::new();
        if side == MergeSide::Ours {
            absent.push(lost.path.to_string());
        }
        if u.kind == Kind::Action {
            absent.extend(
                (ACTION_FILES.iter().chain(&["Dockerfile"]))
                    .map(|name| format!("{}/{name}", u.path))
                    .filter(|p| !files.iter().any(|f| f.path == p)),
            );
        }
        if u.kind == Kind::Module {
            // The repository is our tree, which still has what theirs deleted.
            let in_ours = |c: &str| files.iter().any(|f| f.path == c && !f.ours.is_empty());
            let others = module_files(u.path).into_iter();
            absent.extend(others.filter(|c| c != lost.path && !in_ours(c)));
        }
        pending.push(Pending {
            finding: Finding {
                path: Some(f.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: path.to_string(),
                side: Some(side),
                message: format!(
                    "{} {change}, but {} added `{}` (line {})",
                    side.name(),
                    side.other().name(),
                    u.text,
                    u.line + 1
                ),
            },
            absent,
        });
    }
}

impl<'f, 'a> Package<'f, 'a> {
    fn new(file: &'f FileVersions<'a>) -> Option<Self> {
        let dir = file.path.strip_suffix("package.json")?;
        let is_read = (dir.is_empty() || dir.ends_with('/'))
            && !file.merged.is_empty()
            && versions(file).iter().all(|t| t.len() <= MAX_FILE_BYTES);
        is_read.then(|| Package {
            file,
            dir,
            uses: Default::default(),
        })
    }

    /// Whether one side changed it and the other removed a file below its
    /// directory: without that nothing needs to be parsed.
    fn may_break(&self, gone: &Gone) -> bool {
        let texts = versions(self.file);
        gone.iter().any(|(path, (_, side))| {
            path.starts_with(self.dir)
                && texts[side.other().version()] != self.file.base
                && (self.file.base.is_empty() || !texts[side.version()].is_empty())
        })
    }

    /// The uses in version `v`, or `None` if it is no JSON object.
    fn uses(&self, v: usize) -> Option<&[PackageUse]> {
        let texts = versions(self.file);
        // Versions with one text share its uses.
        let v = texts.iter().position(|t| *t == texts[v]).unwrap_or(v);
        self.uses[v]
            .get_or_init(|| package_uses(self.dir, texts[v]))
            .as_deref()
    }

    /// The number of uses in version `v` that may mean the file `path`.
    fn count(&self, v: usize, path: &str) -> Option<usize> {
        let uses = self.uses(v)?.iter();
        Some(uses.filter(|u| u.candidates().any(|c| c == path)).count())
    }

    /// Whether the other side than `remover` added the use `u` of `path`, and
    /// the remover has no use of it left. Like [`is_new`], it keeps quiet
    /// about a use that only moved. `None` if a version can't be read.
    fn is_new(
        &self,
        packages: &[Package],
        u: &PackageUse,
        path: &str,
        remover: MergeSide,
    ) -> Option<bool> {
        let added = remover.other().version();
        let mut old = self.uses(BASE)?.iter();
        if old.any(|o| (&o.field, &o.path) == (&u.field, &u.path))
            || self.count(added, path)? <= self.count(BASE, path)?
        {
            return Some(false);
        }
        let (mut before, mut after) = (0, 0);
        for p in packages {
            if p.count(remover.version(), path)? > 0 {
                return Some(false);
            }
            before += p.count(BASE, path)?;
            after += p.count(added, path)?;
        }
        Some(after > before)
    }
}

impl PackageUse {
    /// The files it may mean, the first that exists being the one. A doubtful
    /// use may mean as much as a `main`.
    fn candidates(&self) -> impl Iterator<Item = String> + '_ {
        let suffixes = match self.field == "main" || !self.certain {
            true => &MAIN_SUFFIXES[..],
            false => &[""],
        };
        suffixes.iter().map(|s| format!("{}{s}", self.path))
    }
}

/// Push a finding for each file that the other side removed and that a new
/// use in the `package.json` names.
fn check_package(
    p: &Package,
    packages: &[Package],
    gone: &Gone,
    files: &[FileVersions],
    pending: &mut Vec<Pending>,
) {
    let mut seen = HashSet::new();
    for u in p.uses(MERGED).unwrap_or_default() {
        if !u.certain {
            continue;
        }
        let lost = u.candidates().find_map(|c| gone.get(c.as_str()));
        let Some(&(lost, side)) = lost else { continue };
        if seen.contains(lost.path)
            || p.is_new(packages, u, lost.path, side) != Some(true)
            || is_left(files, lost.path)
        {
            continue;
        }
        let new = moved_to(files, lost, side);
        if may_be_compiled(files, lost.path)
            || may_be_declared(files, lost.path, new.is_none())
            || (new.is_none() && (is_ignored(files, lost.path, side) || is_output(lost.path)))
        {
            continue;
        }
        let Some(absent) = must_be_absent(p, u, lost.path, files) else {
            continue;
        };
        let Some(line) = line_of(p.file, u) else {
            continue;
        };
        seen.insert(lost.path);
        let change = match new {
            Some(new) => format!("moved `{}` to `{new}`", lost.path),
            None => format!("deleted `{}`", lost.path),
        };
        pending.push(Pending {
            finding: Finding {
                path: Some(p.file.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: lost.path.to_string(),
                side: Some(side),
                message: format!(
                    "{} {change}, but {} added `{}: {}` (line {})",
                    side.name(),
                    side.other().name(),
                    quoted(&u.key),
                    quoted(&u.raw),
                    line + 1
                ),
            },
            absent,
        });
    }
}

/// `text` as a JSON string.
fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// The files that must not be in the repository for the use `u` of `lost` to
/// be broken, or `None` if the merge has one of them.
fn must_be_absent(
    p: &Package,
    u: &PackageUse,
    lost: &str,
    files: &[FileVersions],
) -> Option<Vec<String>> {
    let compiled = |stem: &str| COMPILED_EXTENSIONS.map(|e| format!("{stem}.{e}"));
    let mut absent = vec![lost.to_string()];
    // A source beside it, which a build may turn into it.
    absent.extend(build_stem(lost).map(compiled).into_iter().flatten());
    match u.field.as_str() {
        "main" => {
            absent.extend(u.candidates());
            absent.extend(INDEX_FILES.map(|name| format!("{}{name}", p.dir)));
            if build_stem(&u.path).is_none() {
                absent.extend(compiled(&u.path));
                absent.extend(["mjs", "cjs"].map(|e| format!("{}.{e}", u.path)));
            }
        }
        "types" => absent.push(format!("{}index.d.ts", p.dir)),
        _ => {}
    }
    absent.sort_unstable();
    absent.dedup();
    let changed = |path: &str| files.iter().find(|f| f.path == path);
    if (absent.iter()).any(|c| changed(c).is_some_and(|f| !f.merged.is_empty())) {
        return None;
    }
    // The repository is our tree, which still has what theirs deleted.
    absent.retain(|c| !changed(c).is_some_and(|f| !f.ours.is_empty()));
    Some(absent)
}

/// The number, from 0, of the line in the merge that has the use `u`: best one
/// that is not in base.
fn line_of(f: &FileVersions, u: &PackageUse) -> Option<usize> {
    let (key, raw) = (quoted(&u.key), quoted(&u.raw));
    let find = |wanted: &dyn Fn(&str) -> bool| {
        f.merged.lines().position(|l| l.contains(&raw) && wanted(l))
    };
    find(&|l| l.contains(&key) && !f.base.lines().any(|old| old == l))
        .or_else(|| find(&|l| l.contains(&key)))
        .or_else(|| find(&|_| true))
}

/// The paths in the `package.json` in `dir`, or `None` if it is no JSON
/// object. `main` and `types` come last: for them another file may do, so
/// another use of the same file is the better one to report.
fn package_uses(dir: &str, text: &str) -> Option<Vec<PackageUse>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Ok(Value::Object(package)) = serde_json::from_str(text) else {
        return None;
    };
    let mut uses = Vec::new();
    for field in [
        "bin", "exports", "module", "imports", "typings", "browser", "types", "main",
    ] {
        let Some(value) = package.get(field) else {
            continue;
        };
        let certain = !matches!(field, "imports" | "typings" | "browser");
        let nested = matches!(field, "bin" | "exports" | "imports");
        if nested || value.is_string() {
            collect_uses(dir, field, field, value, certain, &mut uses);
        }
    }
    Some(uses)
}

/// Push the paths in `value`, the value of `key`, which is at `field`. The
/// JSON parser limits the depth.
fn collect_uses(
    dir: &str,
    field: &str,
    key: &str,
    value: &Value,
    certain: bool,
    uses: &mut Vec<PackageUse>,
) {
    match value {
        Value::String(raw) => uses.extend(package_use(dir, field, key, raw, certain)),
        Value::Array(items) => {
            for item in items {
                collect_uses(dir, field, key, item, false, uses);
            }
        }
        Value::Object(items) => {
            // `bin` has one level of names.
            let certain = certain && !field.starts_with("bin/");
            for (key, item) in items {
                collect_uses(dir, &format!("{field}/{key}"), key, item, certain, uses);
            }
        }
        _ => {}
    }
}

/// The use `raw`, or `None` if it isn't a plain path inside the repository.
fn package_use(
    dir: &str,
    field: &str,
    key: &str,
    raw: &str,
    mut certain: bool,
) -> Option<PackageUse> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/+@".contains(c);
    if !raw.chars().all(plain) {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    let above = parts.len();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
                certain = false;
            }
            _ => parts.push(part),
        }
    }
    if parts.len() <= above && certain {
        return None; // the directory itself
    }
    let in_exports = field == "exports" || field.starts_with("exports/");
    certain &= !raw.starts_with('/')
        && !raw.ends_with('/')
        && (!in_exports || raw.starts_with("./"))
        && (!matches!(field, "module" | "types") || stem_and_extension(raw).is_some());
    Some(PackageUse {
        field: field.to_string(),
        key: key.to_string(),
        raw: raw.to_string(),
        path: parts.join("/"),
        certain,
    })
}

/// `path` without its extension, if a build may create such a file.
fn build_stem(path: &str) -> Option<&str> {
    let declaration = DECLARATION_SUFFIXES
        .iter()
        .find_map(|s| path.strip_suffix(s));
    declaration.or_else(|| {
        let (stem, extension) = path.rsplit_once('.')?;
        NODE_EXTENSIONS.contains(&extension).then_some(stem)
    })
}

/// Whether `path` is a TypeScript declaration that a build may create from one
/// of the merge's `files`: one with the same name, in any directory. Only one
/// that was `deleted` may come from JavaScript.
fn may_be_declared(files: &[FileVersions], path: &str, deleted: bool) -> bool {
    let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
    let Some(stem) = (DECLARATION_SUFFIXES.iter()).find_map(|s| name.strip_suffix(s)) else {
        return false;
    };
    files.iter().any(|f| {
        !f.merged.is_empty()
            && stem_and_extension(f.path).is_some_and(|(s, e)| {
                s == stem
                    && (COMPILED_EXTENSIONS.contains(&e)
                        || (deleted && NODE_EXTENSIONS.contains(&e)))
            })
    })
}

/// Whether `path` is below a directory that usually holds build output: a
/// side that deleted it may have stopped tracking what a build creates.
fn is_output(path: &str) -> bool {
    let dirs = path.rsplit_once('/').map_or("", |(dirs, _)| dirs);
    dirs.split('/').any(|dir| OUTPUT_DIRS.contains(&dir))
}

/// The side that deleted `f`, if exactly one did and the merge followed it.
fn remover(f: &FileVersions) -> Option<MergeSide> {
    if f.base.is_empty() || !f.merged.is_empty() {
        return None;
    }
    match (f.ours.is_empty(), f.theirs.is_empty()) {
        (true, false) => Some(MergeSide::Ours),
        (false, true) => Some(MergeSide::Theirs),
        _ => None,
    }
}

fn versions<'a>(f: &FileVersions<'a>) -> [&'a str; 4] {
    [f.base, f.ours, f.theirs, f.merged]
}

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

/// The files that `python -m module` may run.
fn module_files(module: &str) -> [String; 2] {
    let path = module.replace('.', "/");
    [format!("{path}.py"), format!("{path}/__main__.py")]
}

/// The name that `python -m` has for the file `path`.
fn module_name(path: &str) -> Option<String> {
    let stem = path.strip_suffix(".py")?;
    let stem = stem.strip_suffix("/__main__").unwrap_or(stem);
    Some(stem.replace('/', "."))
}

/// Whether `module` may still run in the merge: one of its files is there, or
/// is below another directory, from which a step may install it.
fn may_be_module(files: &[FileVersions], module: &str) -> bool {
    module_files(module).iter().any(|c| {
        let is_it = |path: &str| {
            path.strip_suffix(c.as_str())
                .is_some_and(|dir| dir.is_empty() || dir.ends_with('/'))
        };
        is_left(files, c) || files.iter().any(|f| !f.merged.is_empty() && is_it(f.path))
    })
}

/// Whether the merge has no `__init__.py` left of the top package of `module`,
/// though a side changed it. An empty one that was deleted has no text in any
/// version.
fn is_package_gone(files: &[FileVersions], module: &str) -> bool {
    let package = module.split('.').next().unwrap_or(module);
    let init = format!("{package}/__init__.py");
    files.iter().any(|f| f.path == init && f.merged.is_empty())
}

/// Whether the other side than `remover` added the use `u` of the file `lost`
/// to `f`, and the remover's version has no such use left. The counts over all
/// `users` keep quiet about a use that only moved to another file, and those
/// of the lines with the path about one that was there in another form.
///
/// A change between `python p/tool.py` and `python -m p.tool` is no new use.
/// For a module, a call by path counts as the same use. For a path, only a
/// certain call of the module that the remover left broken matters: a module's
/// name is too short to look for in lines that say nothing about the file.
fn is_new(
    f: &FileVersions,
    users: &[&FileVersions],
    u: &Use,
    lost: &str,
    remover: MergeSide,
) -> bool {
    let (removed, added) = (remover.version(), remover.other().version());
    let grew = |count: &dyn Fn(&FileVersions, usize) -> usize| {
        let total = |v| users.iter().map(|f| count(f, v)).sum::<usize>();
        count(f, added) > count(f, BASE) && total(added) > total(BASE)
    };
    // A single name is never a module use, and may be in any line.
    let module = module_name(lost).filter(|m| m.contains('.'));
    let is_module = u.kind == Kind::Module;
    let runs_lost =
        |o: &Use| o.kind == Kind::Module && module_files(o.path).iter().any(|file| file == lost);
    let names = [
        u.path,
        lost,
        module.as_deref().filter(|_| is_module).unwrap_or(lost),
    ];
    let lines = |f: &FileVersions, v: usize| mentions(versions(f)[v], &names).count();
    let is_same = |o: &Use| {
        (o.kind, o.path) == (u.kind, u.path)
            || is_module && (runs_lost(o) || o.kind == Kind::File && o.path == lost)
    };
    let same = |f: &FileVersions, v: usize| {
        if lines(f, v) == 0 {
            return 0;
        }
        match uses(f.path, versions(f)[v]) {
            Some(uses) => uses.iter().filter(|o| is_same(o)).count(),
            None => lines(f, v),
        }
    };
    let left_module = |f: &FileVersions| {
        let text = versions(f)[removed];
        module.as_deref().is_some_and(|m| text.contains(m))
            && uses(f.path, text).is_some_and(|uses| uses.iter().any(|o| o.certain && runs_lost(o)))
    };
    grew(&lines)
        && grew(&same)
        && users.iter().all(|f| same(f, removed) == 0)
        && (is_module || !users.iter().any(|f| left_module(f)))
}

/// The numbers and texts of the lines of `text` that hold one of `names`,
/// without comments.
fn mentions<'t>(text: &'t str, names: &'t [&str]) -> impl Iterator<Item = (usize, &'t str)> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| names.iter().any(|n| l.contains(n)) && !l.trim_start().starts_with('#'))
}

/// Whether the merge has something at `path` after all: files below it, or a
/// link in place of a directory above it.
fn is_left(files: &[FileVersions], path: &str) -> bool {
    let below = |path: &str, dir: &str| {
        path.strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    files
        .iter()
        .any(|f| !f.merged.is_empty() && (below(f.path, path) || below(path, f.path)))
}

/// Whether `side` also changed a `.gitignore` that applies to `path`: it may
/// have stopped tracking a file that a build creates.
fn is_ignored(files: &[FileVersions], path: &str, side: MergeSide) -> bool {
    files.iter().any(|f| {
        f.path
            .strip_suffix(".gitignore")
            .is_some_and(|dir| (dir.is_empty() || dir.ends_with('/')) && path.starts_with(dir))
            && versions(f)[side.version()] != f.base
    })
}

/// The file name of `path` without its extension, and the extension.
fn stem_and_extension(path: &str) -> Option<(&str, &str)> {
    let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
    name.rsplit_once('.')
}

/// Whether `path` is a JavaScript file that a build may create from one of
/// the merge's `files`: one with the same name, in any directory.
fn may_be_compiled(files: &[FileVersions], path: &str) -> bool {
    let Some((stem, _)) = stem_and_extension(path).filter(|(_, e)| NODE_EXTENSIONS.contains(e))
    else {
        return false;
    };
    files.iter().any(|f| {
        !f.merged.is_empty()
            && stem_and_extension(f.path)
                .is_some_and(|(s, e)| s == stem && COMPILED_EXTENSIONS.contains(&e))
    })
}

/// Where `side` moved `lost`: its new file with the same text, or else the
/// one that shares the most lines, at least half of the larger file (Git's
/// own threshold). Between equals the one with the same file name.
fn moved_to<'a>(
    files: &[FileVersions<'a>],
    lost: &FileVersions,
    side: MergeSide,
) -> Option<&'a str> {
    let old = lost.base;
    let mut lines: HashMap<&str, usize> = HashMap::new();
    if old.len() <= MAX_FILE_BYTES {
        for line in old.split_inclusive('\n') {
            *lines.entry(line).or_default() += 1;
        }
    }
    let score = |new: &str| {
        if new == old {
            return Some(usize::MAX);
        }
        let larger = new.len().max(old.len());
        if larger > MAX_FILE_BYTES {
            return None;
        }
        let mut left = lines.clone();
        let mut shared = 0;
        for line in new.split_inclusive('\n') {
            if let Some(n) = left.get_mut(line).filter(|n| **n > 0) {
                *n -= 1;
                shared += line.len();
            }
        }
        (shared * 2 >= larger).then(|| shared * 1000 / larger)
    };
    let name = |path: &str| path.rsplit('/').next().map(str::to_string);
    let mut scored: Vec<_> = files
        .iter()
        .filter(|f| f.base.is_empty() && !f.merged.is_empty())
        .filter_map(|f| {
            let new = Some(versions(f)[side.version()]).filter(|t| !t.is_empty())?;
            Some(((score(new)?, name(f.path) == name(lost.path)), f.path))
        })
        .collect();
    scored.sort_unstable();
    let (best, path) = scored.pop()?;
    let tied = scored.last().is_some_and(|(next, _)| *next == best);
    (!tied).then_some(path)
}

/// Whether a workflow is in the subset of YAML that the structural merge
/// reads: no anchors, duplicate keys, tabs or conflict markers. The scanner
/// of a Dockerfile is strict already.
fn is_readable(path: &str, text: &str) -> bool {
    if text.is_empty() || !is_workflow(path) {
        return uses(path, text).is_some();
    }
    let text = match text.ends_with('\n') {
        true => Cow::Borrowed(text),
        false => Cow::Owned(format!("{text}\n")),
    };
    uses(path, &text).is_some() && matches!(yaml::merge(&text, &text, &text), Structured::Clean(_))
}

/// The uses in the Dockerfile or workflow `path`, or `None` if it can't be
/// read with certainty.
fn uses<'a>(path: &str, text: &'a str) -> Option<Vec<Use<'a>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if is_workflow(path) {
        workflow_uses(text)
    } else {
        dockerfile_uses(text)
    }
}

/// `text` as the path of a file in the repository, or `None` if a shell,
/// Docker or GitHub could read it as anything but a plain path. What is left
/// is only compared with the paths of real files, so `/a`, `a/` and `../a`
/// need no care.
fn plain_path(text: &str) -> Option<&str> {
    let path = text.strip_prefix("./").unwrap_or(text);
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/+".contains(c);
    (!path.is_empty() && path.chars().all(plain)).then_some(path)
}

/// The sources of each `COPY` and `ADD` from the build context.
fn dockerfile_uses(text: &str) -> Option<Vec<Use<'_>>> {
    let mut uses = Vec::new();
    // The lines of the instruction so far, without their `\`.
    let mut parts: Vec<(usize, &str)> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if let Some(comment) = line.strip_prefix('#') {
            let directive = comment.trim_start().get(.."escape".len());
            if directive.is_some_and(|d| d.eq_ignore_ascii_case("escape")) {
                return None; // another continuation character
            }
            continue;
        }
        if line.contains("<<") {
            return None; // a heredoc, or a conflict marker
        }
        if line.is_empty() {
            continue; // Docker skips these inside an instruction too
        }
        let continued = line.strip_suffix('\\');
        parts.push((number, continued.unwrap_or(line).trim()));
        if continued.is_none() {
            instruction_uses(&parts, &mut uses);
            parts.clear();
        }
    }
    instruction_uses(&parts, &mut uses);
    Some(uses)
}

fn instruction_uses<'a>(parts: &[(usize, &'a str)], uses: &mut Vec<Use<'a>>) {
    let text = parts.iter().map(|p| p.1).collect::<Vec<_>>().join(" ");
    let Some((name, mut rest)) = text.split_once(char::is_whitespace) else {
        return;
    };
    if !["COPY", "ADD"].iter().any(|i| name.eq_ignore_ascii_case(i)) {
        return;
    }
    rest = rest.trim_start();
    while rest.starts_with("--") {
        let (flag, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if flag.starts_with("--from") {
            return; // another stage or image
        }
        rest = after.trim_start();
    }
    let args: Vec<String> = if rest.starts_with('[') {
        serde_json::from_str(rest).unwrap_or_default()
    } else {
        rest.split_whitespace().map(str::to_string).collect()
    };
    let Some((_, sources)) = args.split_last() else {
        return;
    };
    for source in sources {
        // The line that has the source as a word of its own.
        let found = parts.iter().find_map(|&(line, text)| {
            let word = text
                .split(|c: char| c.is_whitespace() || "[],\"".contains(c))
                .find(|w| w == source)?;
            Some((line, text, plain_path(word)?))
        });
        if let Some((line, text, path)) = found {
            uses.push(Use {
                kind: Kind::File,
                path,
                line,
                text,
                certain: true,
            });
        }
    }
}

/// A line of a workflow that is not blank, a comment or in a block scalar.
struct Entry<'a> {
    line: usize,
    /// The column of the `-`, if it starts a list item.
    dash: Option<usize>,
    /// The column of what follows the `-`.
    column: usize,
    /// The line from `column`.
    text: &'a str,
    key: Option<&'a str>,
    value: &'a str,
    /// The lines of the block scalar it starts that are not blank.
    block: Option<Vec<(usize, &'a str)>>,
    /// Whether its value goes on, on the next line.
    continued: bool,
}

impl<'a> Entry<'a> {
    /// The column its line starts at.
    fn start(&self) -> usize {
        self.dash.unwrap_or(self.column)
    }

    /// Whether it is a key with nothing but nested lines as its value.
    fn is_parent(&self) -> bool {
        self.block.is_none() && yaml_uncommented(self.value).is_empty()
    }

    /// Its value, if that is on one line, with the number and text of the
    /// line.
    fn scalar(&self) -> Option<(&'a str, usize, &'a str)> {
        if let Some(block) = &self.block {
            let [(line, text)] = block[..] else {
                return None;
            };
            return Some((text, line, text));
        }
        let value = match yaml_quoted(self.value) {
            Some((value, after)) if yaml_uncommented(after).is_empty() => value,
            Some(_) => return None,
            None => yaml_uncommented(self.value),
        };
        (!self.continued).then_some((value, self.line, self.text))
    }

    fn is(&self, key: &str) -> bool {
        self.key == Some(key)
    }
}

fn entries(text: &str) -> Vec<Entry<'_>> {
    let mut entries: Vec<Entry> = Vec::new();
    for (line, full) in text.lines().enumerate() {
        let mut text = full.trim_start_matches(' ').trim_end();
        let mut column = full.len() - full.trim_start_matches(' ').len();
        if text.is_empty() {
            continue;
        }
        if let Some(last) = entries.last_mut() {
            let owner = if last.key.is_some() {
                last.column
            } else {
                last.start()
            };
            match &mut last.block {
                Some(block) if column > owner => {
                    block.push((line, text));
                    continue;
                }
                Some(_) => {}
                None if text.starts_with('#') => {}
                None => last.continued = column > owner && !yaml_uncommented(last.value).is_empty(),
            }
        }
        if text.starts_with('#') {
            continue;
        }
        let mut dash = None;
        if let Some(item) = text.strip_prefix('-') {
            if item.is_empty() || item.starts_with(' ') {
                let item = item.trim_start_matches(' ');
                dash = Some(column);
                column += text.len() - item.len();
                text = item;
            }
        }
        let (key, value) = yaml_split_key(text);
        entries.push(Entry {
            line,
            dash,
            column,
            text,
            key,
            value,
            block: is_yaml_block_header(value).then(Vec::new),
            continued: false,
        });
    }
    entries
}

/// The `uses: ./path` and the script calls of each job.
fn workflow_uses(text: &str) -> Option<Vec<Use<'_>>> {
    if text.contains("{%") {
        return None; // a template: a step may be conditional
    }
    let entries = entries(text);
    let mut uses = Vec::new();
    let start = entries
        .iter()
        .position(|e| e.start() == 0 && e.is("jobs") && e.is_parent());
    let Some((head, jobs)) = start.and_then(|i| entries.split_at_checked(i + 1)) else {
        return Some(uses);
    };
    let end = jobs.iter().position(|e| e.start() == 0);
    let (jobs, tail) = jobs.split_at(end.unwrap_or(jobs.len()));
    let level = jobs.first().map_or(0, Entry::start);
    if jobs.iter().any(|e| e.start() < level) {
        return None;
    }
    let mut runs_elsewhere = head.iter().chain(tail).any(sets_run_defaults);
    let mut runs = Vec::new();
    let mut jobs = jobs.chunk_by(|_, next| next.start() > level).peekable();
    while let Some(job) = jobs.next() {
        let end = jobs.peek().and_then(|next| next.first()).map(|e| e.line);
        let (outside, steps) = split_job(job);
        runs_elsewhere |= outside.iter().any(|e| sets_run_defaults(e));
        let column = outside.get(1).map(|e| e.column);
        for e in outside.iter().skip(1) {
            if e.is("uses") && Some(e.column) == column && e.dash.is_none() {
                uses.extend(local_use(e, Kind::File));
            }
        }
        let (mut step_uses, mut step_runs) = (Vec::new(), Vec::new());
        let mut own_lines: HashSet<(usize, &str)> = HashSet::new();
        let mut certain = true;
        for step in &steps {
            certain &= !checks_out_elsewhere(step);
            step_uses.extend(own(step, "uses").and_then(|e| local_use(e, Kind::Action)));
            let runs_here = runs_here(step);
            for mut u in script_calls(step) {
                // A doubtful call says nothing about the lines before it, so
                // it casts doubt on other steps, like any line with the path.
                if u.certain {
                    own_lines.insert((u.line, u.path));
                }
                u.certain &= runs_here;
                step_runs.push(u);
            }
        }
        own_lines.extend(step_uses.iter().map(|u| (u.line, u.path)));
        let first = job.first().map_or(0, |e| e.line);
        for u in step_uses.iter_mut().chain(&mut step_runs) {
            // Another line with the path may create the file, or test for it.
            let is_safe = |name: &str, own: bool| {
                mentions(text, &[name])
                    .skip_while(|(n, _)| *n < first)
                    .take_while(|(n, _)| !end.is_some_and(|end| *n >= end))
                    .all(|(n, line)| own && own_lines.contains(&(n, u.path)) || is_chmod(line))
            };
            u.certain = u.certain
                && certain
                && is_safe(u.path, true)
                && (u.kind != Kind::Module || is_safe(&u.path.replace('.', "/"), false));
        }
        uses.append(&mut step_uses);
        runs.append(&mut step_runs);
    }
    // Python may look for modules elsewhere, or not in the current directory.
    let modules_elsewhere = runs.iter().any(|u| u.kind == Kind::Module)
        && mentions(text, &["PYTHONPATH", "PYTHONSAFEPATH"])
            .next()
            .is_some();
    for u in &mut runs {
        u.certain &= !runs_elsewhere && !(modules_elsewhere && u.kind == Kind::Module);
    }
    uses.append(&mut runs);
    uses.sort_by_key(|u| u.line);
    Some(uses)
}

/// The entries of a job that are not in its steps, and each step's.
fn split_job<'j, 'a>(job: &'j [Entry<'a>]) -> (Vec<&'j Entry<'a>>, Vec<&'j [Entry<'a>]>) {
    let column = job.get(1).map_or(0, |e| e.column);
    let steps = job
        .iter()
        .skip(1)
        .position(|e| e.dash.is_none() && e.column == column && e.is("steps") && e.is_parent());
    let Some((before, rest)) = steps.and_then(|i| job.split_at_checked(i + 2)) else {
        return (job.iter().collect(), Vec::new());
    };
    let end = rest
        .iter()
        .position(|e| e.start() < column || (e.dash.is_none() && e.column == column));
    let (steps, after) = rest.split_at(end.unwrap_or(rest.len()));
    let outside = before.iter().chain(after).collect();
    let Some(dash) = steps.first().and_then(|e| e.dash) else {
        return (outside, Vec::new());
    };
    let steps = steps.chunk_by(|_, next| next.dash != Some(dash)).collect();
    (outside, steps)
}

/// The entry of the step's own key `key`, not one nested in `with:`.
fn own<'s, 'a>(step: &'s [Entry<'a>], key: &str) -> Option<&'s Entry<'a>> {
    let column = step.iter().find(|e| e.key.is_some())?.column;
    step.iter().find(|e| e.column == column && e.is(key))
}

/// Whether an entry outside the steps may change where or how a `run:` runs.
fn sets_run_defaults(e: &Entry) -> bool {
    e.text.contains("working-directory") || (e.is("shell") && !is_posix_shell(e))
}

fn is_posix_shell(e: &Entry) -> bool {
    e.scalar().is_some_and(|(v, ..)| matches!(v, "bash" | "sh"))
}

/// Whether the step checks out another repository or commit, or into another
/// directory.
fn checks_out_elsewhere(step: &[Entry]) -> bool {
    own(step, "uses").is_some_and(|e| e.value.contains("checkout"))
        && (own(step, "with").is_some_and(|e| !e.is_parent())
            || step
                .iter()
                .any(|e| matches!(e.key, Some("repository" | "path" | "ref"))))
}

/// Whether the line only makes a file executable.
fn is_chmod(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_prefix("- ").unwrap_or(line).trim_start();
    let line = line.strip_prefix("run:").unwrap_or(line).trim_start();
    line.starts_with("chmod ") && !line.contains(['&', ';', '|', '>'])
}

/// The `uses: ./path` in `e`.
fn local_use<'a>(e: &Entry<'a>, kind: Kind) -> Option<Use<'a>> {
    let (value, line, text) = e.scalar()?;
    Some(Use {
        kind,
        path: plain_path(value.strip_prefix("./")?)?,
        line,
        text,
        certain: true,
    })
}

/// Whether a shell passes `word` on as it is.
fn is_plain_argument(word: &str) -> bool {
    word.chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-/+=,".contains(c))
}

/// `text` as the name of a Python module in a package.
fn dotted_module(text: &str) -> Option<&str> {
    let is_name = |part: &str| {
        !part.is_empty()
            && !part.starts_with(|c: char| c.is_ascii_digit())
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    (text.contains('.') && text.split('.').all(is_name)).then_some(text)
}

/// The script or module that the command `line` runs with plain arguments, if
/// that is all it does.
fn called_script(line: &str) -> Option<(Kind, &str)> {
    let mut words = line.split_ascii_whitespace();
    let program = words.next()?;
    let script = match program {
        "bash" | "sh" | "python" | "python3" => words.next()?,
        // Node looks for `path.js` too, so a path without it is unclear.
        "node" => words.next().filter(|script| {
            stem_and_extension(script).is_some_and(|(_, e)| NODE_EXTENSIONS.contains(&e))
        })?,
        _ => program.strip_prefix("./").map(|_| program)?,
    };
    if script == "-m" && program.starts_with("python") {
        let module = dotted_module(words.next()?)?;
        return words
            .all(is_plain_argument)
            .then_some((Kind::Module, module));
    }
    let is_option = script.starts_with(['-', '+']);
    if is_option || !words.all(is_plain_argument) {
        return None;
    }
    Some((Kind::File, plain_path(script)?))
}

/// Whether the step sets no directory or unknown shell for its `run:`.
fn runs_here(step: &[Entry]) -> bool {
    own(step, "working-directory").is_none()
        && !own(step, "shell").is_some_and(|e| !is_posix_shell(e))
}

/// The scripts the step runs. One in a block is certain if no line before it
/// may change the directory, create the file or skip the call.
fn script_calls<'a>(step: &[Entry<'a>]) -> Vec<Use<'a>> {
    let call = |(kind, path), line, text, certain| Use {
        kind,
        path,
        line,
        text,
        certain,
    };
    let Some(e) = own(step, "run") else {
        return Vec::new();
    };
    if let Some((value, line, text)) = e.scalar() {
        let script = called_script(value);
        return script
            .map(|s| call(s, line, text, true))
            .into_iter()
            .collect();
    }
    let mut calls: Vec<Use> = Vec::new();
    // A `>` block joins its lines.
    let is_literal = yaml_uncommented(e.value).starts_with('|');
    let Some(block) = e.block.as_ref().filter(|_| is_literal) else {
        return calls;
    };
    let mut safe = true;
    for &(line, text) in block {
        if text.starts_with('#') {
            continue;
        }
        if let Some(script) = called_script(text) {
            // The step already fails at an earlier call of the same script.
            let certain = safe
                || calls
                    .iter()
                    .any(|c| c.certain && (c.kind, c.path) == script);
            calls.push(call(script, line, text, certain));
            safe = false; // the script may create files
        } else {
            safe &= is_harmless(text);
        }
    }
    calls
}

/// Whether the line of a shell script is surely a whole command that changes
/// no directory, creates no file and lets the script go on as before.
fn is_harmless(line: &str) -> bool {
    let mut words = line.split_ascii_whitespace();
    match words.next() {
        Some("true" | ":" | "pwd" | "ls" | "mkdir" | "chmod") => words.all(is_plain_argument),
        // Not `+e`, which goes on after an error, or `-n`, which runs nothing.
        Some("set") => words.all(|word| {
            let options = word.strip_prefix('-');
            word == "pipefail"
                || options.is_some_and(|o| !o.is_empty() && o.chars().all(|c| "euxo".contains(c)))
        }),
        Some("echo") => {
            let count = |quote| line.chars().filter(|c| *c == quote).count();
            let (single, double) = (count('\''), count('"'));
            (single == 0 || double == 0)
                && (single + double) % 2 == 0
                && line
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " ._-/+=,:!%@'\"".contains(c))
        }
        _ => false,
    }
}
