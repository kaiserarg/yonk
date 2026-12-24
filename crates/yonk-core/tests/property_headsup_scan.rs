//! The heads-up scan notifies every worktree whose code uses a changed
//! contract, and no other: generated repos with 2 to 4 agent worktrees in
//! TypeScript, Python or Go, scanned through the public API.
//!
//! The oracle is the generated model (which import each worktree writes),
//! never the scan. Shapes whose resolution is a heuristic by design are not
//! generated: names shadowed by parameters or locals, re-exports, TypeScript
//! specifiers that are not relative, and Python modules whose dotted path is
//! a suffix of another module's.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::headsup::queue::Note;
use yonk_core::headsup::scan::{scan, scan_incoming, ScanOptions, ScanReport};

const NOW: u64 = 1_000;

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

/// 64 cases unless `PROPTEST_CASES` asks for more: 256 take about 45 seconds
/// (the exact targets) and 20 seconds (damaged input) in a debug build, as
/// every case runs git a hundred times.
fn config_for_repos() -> Config {
    let cases = match std::env::var_os("PROPTEST_CASES") {
        Some(_) => Config::default().cases.max(64),
        None => 64,
    };
    Config { cases, ..config() }
}

// ---- A scratch repo. ----

/// A repo on `main` and one worktree per agent, removed on drop.
struct Repo {
    root: PathBuf,
    /// Worktree 0 is the sender.
    wts: Vec<PathBuf>,
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false", "-c", "gc.auto=0"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
}

fn write(dir: &Path, path: &str, text: impl AsRef<[u8]>) {
    let full = dir.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
}

fn commit(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "c"]);
}

impl Repo {
    fn new<T: AsRef<[u8]>>(base: &[(String, T)], agents: usize) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-headsup-scan-{}-{n}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(&root).unwrap();
        let mut repo = Repo {
            root: root.canonicalize().unwrap(),
            wts: Vec::new(),
        };
        let main = repo.root.join("main");
        fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        for (path, text) in base {
            write(&main, path, text);
        }
        commit(&main);
        for i in 0..agents {
            let wt = repo.root.join(format!("w{i}"));
            let branch = format!("agent/w{i}");
            let at = wt.to_str().unwrap();
            git(&main, &["worktree", "add", "-q", "-b", &branch, at]);
            repo.wts.push(wt);
        }
        repo
    }

    /// A worktree's agent id when it has no other name: its path.
    fn agent(&self, i: usize) -> String {
        self.wts[i].display().to_string()
    }

    fn opts(&self, i: usize) -> ScanOptions {
        ScanOptions {
            repo: self.wts[i].clone(),
            agent: self.agent(i),
            now: NOW,
            default_branch: None,
        }
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, usize>>);

impl Counts {
    fn hit_if(&self, cond: bool, name: &'static str) {
        *self.0.borrow_mut().entry(name).or_default() += usize::from(cond);
    }

    /// Every count reaches its floor.
    fn at_least(&self, floors: &[(&str, usize)]) {
        let counts = self.0.borrow();
        for (name, floor) in floors {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= *floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

// ---- The model. ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Ts,
    Py,
    Go,
}
use Lang::{Go, Py, Ts};

/// What the sender does to the changed function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    None,
    AddParam,
    DropParam,
    Retype,
    Returns,
    Body,
    Comment,
    Layout,
}

impl Edit {
    /// The change kind of a contract edit; `None` for a quiet one.
    fn kind(self) -> Option<&'static str> {
        match self {
            Edit::AddParam | Edit::DropParam | Edit::Retype => Some("params"),
            Edit::Returns => Some("return_type"),
            Edit::None | Edit::Body | Edit::Comment | Edit::Layout => None,
        }
    }
}

/// A module holding a function of the changed function's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Module {
    Changed,
    Other,
    /// Go only: a package of another module, in a directory of the same name.
    Foreign,
}

/// What a worktree other than the sender writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// A new file that imports the module and calls the function.
    Import(Module),
    /// A caller appended to the module's own file.
    SameFile(Module),
    /// A caller in a new file of the changed file's Go package (elsewhere,
    /// in the same file).
    SamePackage,
    /// `main`'s caller of the other module now imports the changed one; only
    /// its import differs.
    Retarget,
    /// `main`'s caller of the changed function, itself edited.
    EditInherited,
    /// The same file, but the caller is left alone.
    TouchInherited,
    /// Its own function of that name.
    Own,
    /// Imports the changed function under an alias, calls the other one.
    AliasUnused,
    /// Imports the changed function, names it in a comment and a string.
    Mention,
    Unrelated,
}

#[derive(Debug, Clone)]
struct User {
    shape: Shape,
    style: usize,
    /// The new file is one directory further down (TypeScript, Python).
    deep: bool,
    /// Also call it from a top-level value.
    value: bool,
    committed: bool,
}

#[derive(Debug, Clone)]
struct Case {
    lang: Lang,
    lower: &'static str,
    /// The other module's file (Go: package) is named like the changed one.
    nested: bool,
    /// Go: the changed package is the module's root directory.
    root: bool,
    /// Go: the module is in a subdirectory of the repo.
    sub: bool,
    /// How `main`'s callers import.
    style: usize,
    edit: Edit,
    committed: bool,
    users: Vec<User>,
}

impl Case {
    fn name(&self) -> String {
        match self.lang {
            Go => self.lower[..1].to_uppercase() + &self.lower[1..],
            _ => self.lower.to_string(),
        }
    }

    fn ext(&self) -> &'static str {
        match self.lang {
            Ts => "ts",
            Py => "py",
            Go => "go",
        }
    }

    /// The directory every source file is in.
    fn dir(&self) -> &'static str {
        match self.lang {
            Ts => "src/",
            Py => "app/",
            Go if self.sub => "svc/",
            Go => "",
        }
    }

    /// The path components of a module below [`Case::dir`].
    fn parts(&self, m: Module) -> &'static [&'static str] {
        match m {
            Module::Changed if self.lang == Go && self.root => &[],
            Module::Changed | Module::Foreign => &["billing"],
            Module::Other if self.nested => &["other", "billing"],
            Module::Other => &["legacy"],
        }
    }

    fn path(&self, m: Module) -> String {
        let parts = self.parts(m);
        let file = parts.last().unwrap_or(&"billing");
        let path = match self.lang {
            Go => [parts, &[file]].concat().join("/"),
            _ => parts.join("/"),
        };
        format!("{}{path}.{}", self.dir(), self.ext())
    }

    /// A file of its own (Go: in its own package) for callers.
    fn caller_path(&self, stem: &str, deep: bool) -> String {
        let (dir, ext) = (self.dir(), self.ext());
        match self.lang {
            Go => format!("{dir}{stem}/{stem}.go"),
            _ if deep => format!("{dir}deep/{stem}.{ext}"),
            _ => format!("{dir}{stem}.{ext}"),
        }
    }

    /// The import statement of `m`, and how the function is then called.
    fn import(&self, m: Module, style: usize, deep: bool) -> (String, String) {
        let f = self.name();
        let parts = self.parts(m);
        match self.lang {
            Ts => {
                let from = format!("{}{}", if deep { "../" } else { "./" }, parts.join("/"));
                match style % 6 {
                    0 => (format!("import {{ {f} }} from '{from}';"), f),
                    1 => (
                        format!("import {{ {f} as pay }} from '{from}';"),
                        "pay".into(),
                    ),
                    2 => (format!("import * as ns from '{from}';"), format!("ns.{f}")),
                    3 => (format!("import {{ {f} }} from '{from}.js';"), f),
                    4 => (format!("const {{ {f} }} = require('{from}');"), f),
                    _ => (
                        format!("const lib = require('{from}');"),
                        format!("lib.{f}"),
                    ),
                }
            }
            Py => {
                let (last, up) = parts.split_last().unwrap();
                let module = format!("app.{}", parts.join("."));
                let pkg = [&["app"], up].concat().join(".");
                let dots = if deep { ".." } else { "." };
                match style % 6 {
                    0 => (format!("from {module} import {f}"), f),
                    1 => (format!("from {module} import {f} as pay"), "pay".into()),
                    2 => (format!("from {dots}{} import {f}", parts.join(".")), f),
                    3 => (format!("from {pkg} import {last}"), format!("{last}.{f}")),
                    4 => (format!("import {module}"), format!("{module}.{f}")),
                    _ => (format!("import {module} as lib"), format!("lib.{f}")),
                }
            }
            Go => {
                let host = match m {
                    Module::Foreign => "example.org/x",
                    _ => "example.com/m",
                };
                let spec = [&[host], parts].concat().join("/");
                let package = parts.last().unwrap_or(&"m");
                match style % 2 {
                    0 => (format!("import \"{spec}\""), format!("{package}.{f}")),
                    _ => (format!("import lib \"{spec}\""), format!("lib.{f}")),
                }
            }
        }
    }

    /// The function's definition, as `edit` leaves it.
    fn define(&self, edit: Edit) -> String {
        let f = self.name();
        let params: &[&str] = match (self.lang, edit) {
            (Ts, Edit::AddParam) => &["a: number", "b: string", "c: boolean"],
            (Ts, Edit::DropParam) => &["a: number"],
            (Ts, Edit::Retype) => &["a: number", "b: boolean"],
            (Ts, _) => &["a: number", "b: string"],
            (Py, Edit::AddParam) => &["a: int", "b: str", "c: bool"],
            (Py, Edit::DropParam) => &["a: int"],
            (Py, Edit::Retype) => &["a: int", "b: bool"],
            (Py, _) => &["a: int", "b: str"],
            (Go, Edit::AddParam) => &["a int", "b string", "c bool"],
            (Go, Edit::DropParam) => &["a int"],
            (Go, Edit::Retype) => &["a int", "b bool"],
            (Go, _) => &["a int", "b string"],
        };
        let params = match edit {
            Edit::Layout => format!("\n    {},\n", params.join(",\n    ")),
            _ => params.join(", "),
        };
        let ret = match (self.lang, edit == Edit::Returns) {
            (Ts, false) => "number",
            (Ts, true) => "bigint",
            (Py, false) | (Go, false) => "int",
            (Py, true) => "float",
            (Go, true) => "int64",
        };
        let value = if edit == Edit::Body { "a + 1" } else { "a" };
        let (above, inside) = match (self.lang, edit == Edit::Comment) {
            (_, false) => ("", ""),
            (Py, true) => ("# About it.\n", "    # Why.\n"),
            (_, true) => ("// About it.\n", "    // Why.\n"),
        };
        match self.lang {
            Ts => format!(
                "{above}export function {f}({params}): {ret} {{\n{inside}    return {value};\n}}\n"
            ),
            Py => format!("{above}def {f}({params}) -> {ret}:\n{inside}    return {value}\n"),
            Go => format!("{above}func {f}({params}) {ret} {{\n{inside}    return {value}\n}}\n"),
        }
    }

    /// A function `name` that evaluates `expr`.
    fn function(&self, name: &str, expr: &str) -> String {
        match self.lang {
            Ts => format!("export function {name}(n: number) {{\n    return {expr};\n}}\n"),
            Py => format!("def {name}(n):\n    return {expr}\n"),
            Go => format!("func {name}(n int) any {{\n    return {expr}\n}}\n"),
        }
    }

    /// A top-level value `name`.
    fn value(&self, name: &str, expr: &str) -> String {
        match self.lang {
            Ts => format!("export const {name} = {expr};\n"),
            Py => format!("{name} = {expr}\n"),
            Go => format!("var {name} = {expr}\n"),
        }
    }

    /// A source file: Go's package clause, the imports, then `items`.
    fn file(&self, path: &str, imports: &[String], items: &[String]) -> String {
        let mut out = String::new();
        if self.lang == Go {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            let package = match dir.rsplit('/').next() {
                Some("" | "svc") | None => "m",
                Some(d) => d,
            };
            out = format!("package {package}\n\n");
        }
        for i in imports {
            out += &format!("{i}\n");
        }
        out + "\n" + &items.join("\n")
    }

    fn module(&self, m: Module, edit: Edit, extra: &[String]) -> String {
        let mut items = vec![self.function("keep", "1"), self.define(edit)];
        items.extend_from_slice(extra);
        self.file(&self.path(m), &[], &items)
    }

    /// `main`'s caller `stem`: its import of `m`, and a call by a function
    /// and by a top-level value.
    fn caller(&self, stem: &str, m: Module) -> (String, String) {
        let (import, callee) = self.import(m, self.style, false);
        let path = self.caller_path(stem, false);
        let call = format!("{callee}(1, 'x')");
        let items = [self.function(stem, &call), self.value("total", &call)];
        let text = self.file(&path, &[import], &items);
        (path, text)
    }

    fn base(&self) -> Vec<(String, String)> {
        let mut files = vec![
            (
                self.path(Module::Changed),
                self.module(Module::Changed, Edit::None, &[]),
            ),
            (
                self.path(Module::Other),
                self.module(Module::Other, Edit::None, &[]),
            ),
            self.caller("inherited", Module::Changed),
            self.caller("relay", Module::Other),
        ];
        if self.lang == Go {
            files.push((
                format!("{}go.mod", self.dir()),
                "module example.com/m // ours\n\ngo 1.22\n".into(),
            ));
        }
        files
    }

    /// The file `user` writes, and its entities that use the changed
    /// function.
    fn write(&self, user: &User) -> (String, String, Vec<&'static str>) {
        let new = self.caller_path("fresh", user.deep);
        let f = self.name();
        let site = |callee: &str| {
            let call = format!("{callee}(1, 'x')");
            let mut items = vec![self.function("run", &call)];
            if user.value {
                items.push(self.value("total", &call));
            }
            items
        };
        let uses = match user.value {
            true => vec!["run", "total"],
            false => vec!["run"],
        };
        match user.shape {
            Shape::Import(m) => {
                let (import, callee) = self.import(m, user.style, user.deep);
                let text = self.file(&new, &[import], &site(&callee));
                (new, text, if m == Module::Changed { uses } else { vec![] })
            }
            Shape::SamePackage if self.lang == Go => {
                let changed = self.path(Module::Changed);
                let path = changed.replace("billing.go", "extra.go");
                let text = self.file(&path, &[], &site(&f));
                (path, text, uses)
            }
            Shape::SamePackage | Shape::SameFile(Module::Changed) => {
                let text = self.module(Module::Changed, Edit::None, &site(&f));
                (self.path(Module::Changed), text, uses)
            }
            Shape::SameFile(m) => (self.path(m), self.module(m, Edit::None, &site(&f)), vec![]),
            Shape::Retarget => {
                let (path, text) = self.caller("relay", Module::Changed);
                (path, text, vec!["relay", "total"])
            }
            Shape::EditInherited => {
                let (path, text) = self.caller("inherited", Module::Changed);
                (path, text.replace("(1, 'x')", "(2, 'x')"), {
                    vec!["inherited", "total"]
                })
            }
            Shape::TouchInherited => {
                let (path, text) = self.caller("inherited", Module::Changed);
                (path, text + "\n" + &self.function("run", "2"), vec![])
            }
            Shape::Own => {
                let mut items = site(&f);
                items.push(self.define(Edit::None));
                let text = self.file(&new, &[], &items);
                (new, text, vec![])
            }
            Shape::AliasUnused => {
                // Style 1 is the alias in every language, 0 the plain import.
                let (alias, _) = self.import(Module::Changed, 1, user.deep);
                let (plain, callee) = self.import(Module::Other, 0, user.deep);
                let text = self.file(&new, &[alias, plain], &site(&callee));
                (new, text, vec![])
            }
            Shape::Mention => {
                let (import, callee) = self.import(Module::Changed, user.style, user.deep);
                let mark = if self.lang == Py { "#" } else { "//" };
                let note = format!("{mark} See {callee}(1).\n");
                let item = note + &self.function("run", &format!("\"{callee}(1)\""));
                let text = self.file(&new, &[import], &[item]);
                (new, text, vec![])
            }
            Shape::Unrelated => {
                let text = self.file(&new, &[], &[self.function("run", "3")]);
                (new, text, vec![])
            }
        }
    }
}

// ---- The strategy. ----

fn user() -> impl Strategy<Value = User> {
    let shape = prop_oneof![
        5 => Just(Shape::Import(Module::Changed)),
        5 => Just(Shape::Import(Module::Other)),
        1 => Just(Shape::Import(Module::Foreign)),
        1 => Just(Shape::SameFile(Module::Changed)),
        1 => Just(Shape::SameFile(Module::Other)),
        1 => Just(Shape::SamePackage),
        3 => Just(Shape::Retarget),
        1 => Just(Shape::EditInherited),
        2 => Just(Shape::TouchInherited),
        1 => Just(Shape::Own),
        1 => Just(Shape::AliasUnused),
        1 => Just(Shape::Mention),
        1 => Just(Shape::Unrelated),
    ];
    (shape, 0usize..6, any::<[bool; 3]>()).prop_map(|(shape, style, [deep, value, committed])| {
        User {
            shape,
            style,
            deep,
            value,
            committed,
        }
    })
}

fn case() -> impl Strategy<Value = Case> {
    let edit = prop_oneof![
        3 => select(vec![Edit::AddParam, Edit::DropParam, Edit::Retype, Edit::Returns]),
        1 => select(vec![Edit::Body, Edit::Comment, Edit::Layout]),
    ];
    (
        select(vec![Ts, Py, Go, Go]),
        select(vec!["charge", "quote"]),
        any::<[bool; 2]>(),
        prop::bool::weighted(0.25),
        prop::bool::weighted(0.25),
        0usize..6,
        edit,
        prop::collection::vec(user(), 1..=3),
    )
        .prop_map(
            |(lang, lower, [nested, committed], root, sub, style, edit, mut users)| {
                for u in &mut users {
                    // Only Go spells another module's package like ours.
                    if lang != Go && u.shape == Shape::Import(Module::Foreign) {
                        u.shape = Shape::Import(Module::Other);
                    }
                }
                Case {
                    lang,
                    lower,
                    nested,
                    root: root && lang == Go,
                    sub: sub && lang == Go,
                    style,
                    edit,
                    committed,
                    users,
                }
            },
        )
}

// ---- The properties. ----

/// `(to_agent, changed entity, kind, using entity)`.
type Key = (String, String, String, String);

fn keys(notes: &[Note]) -> Vec<Key> {
    let mut out: Vec<Key> = notes
        .iter()
        .map(|n| {
            (
                n.to_agent.clone(),
                n.change.entity.clone(),
                n.change.kind.clone(),
                n.target.entity.clone(),
            )
        })
        .collect();
    out.sort();
    out
}

fn scan_ok(repo: &Repo, i: usize) -> Result<ScanReport, TestCaseError> {
    let report = scan(&repo.opts(i)).map_err(|e| TestCaseError::fail(e.to_string()))?;
    prop_assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    Ok(report)
}

fn incoming_ok(repo: &Repo, i: usize) -> Result<Vec<Note>, TestCaseError> {
    let report = scan_incoming(&repo.opts(i)).map_err(|e| TestCaseError::fail(e.to_string()))?;
    prop_assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    Ok(report.notes)
}

fn check(case: &Case, counts: &Counts) -> Result<(), TestCaseError> {
    let repo = Repo::new(&case.base(), 1 + case.users.len());
    let changed = case.path(Module::Changed);
    write(
        &repo.wts[0],
        &changed,
        case.module(Module::Changed, case.edit, &[]),
    );
    if case.committed {
        commit(&repo.wts[0]);
    }
    let kind = case.edit.kind();
    let entity = format!("{changed}::{}", case.name());
    let key = |to: usize, kind: &str, using: String| -> Key {
        (repo.agent(to), entity.clone(), kind.into(), using)
    };
    let mut want: BTreeSet<Key> = BTreeSet::new();
    let mut any_use = false;
    for (i, user) in case.users.iter().enumerate() {
        let (path, text, uses) = case.write(user);
        write(&repo.wts[i + 1], &path, text);
        if user.committed {
            commit(&repo.wts[i + 1]);
        }
        any_use |= !uses.is_empty();
        if let Some(kind) = kind {
            want.extend(
                uses.iter()
                    .map(|u| key(i + 1, kind, format!("{path}::{u}"))),
            );
        }
        let loud = kind.is_some();
        let used = loud && !uses.is_empty();
        let shape = user.shape;
        let other = matches!(
            shape,
            Shape::Import(Module::Other | Module::Foreign)
                | Shape::SameFile(Module::Other)
                | Shape::AliasUnused
        );
        let go_nested = case.lang == Go && case.nested && shape == Shape::Import(Module::Other);
        counts.hit_if(used && user.committed, "committed user");
        counts.hit_if(used && !user.committed, "uncommitted user");
        counts.hit_if(loud && other, "same name, other module");
        counts.hit_if(loud && go_nested, "Go package other/billing");
        counts.hit_if(loud && shape == Shape::Retarget, "import retargeted");
        counts.hit_if(loud && shape == Shape::TouchInherited, "inherited caller");
        counts.hit_if(
            loud && matches!(shape, Shape::SamePackage | Shape::SameFile(Module::Changed)),
            "same file or package",
        );
    }
    counts.hit_if(case.lang == Ts && !want.is_empty(), "TypeScript target");
    counts.hit_if(case.lang == Py && !want.is_empty(), "Python target");
    counts.hit_if(case.lang == Go && !want.is_empty(), "Go target");
    counts.hit_if(kind.is_none() && any_use, "quiet edit with a user");

    let report = scan_ok(&repo, 0)?;
    let got = keys(&report.notes);
    let want: Vec<Key> = want.into_iter().collect();
    prop_assert_eq!(&got, &want, "notes");
    // `main`'s own callers are the sender's to update, nobody else's.
    let inherited = case.caller_path("inherited", false);
    let mine: Vec<Key> = kind.map_or_else(Vec::new, |kind| {
        ["inherited", "total"]
            .map(|u| key(0, kind, format!("{inherited}::{u}")))
            .to_vec()
    });
    prop_assert_eq!(keys(&report.self_notes), mine, "self notes");
    prop_assert_eq!(report.changes.len(), usize::from(kind.is_some()));

    prop_assert_eq!(&scan_ok(&repo, 0)?, &report, "a second scan");

    prop_assert_eq!(incoming_ok(&repo, 0)?, vec![], "incoming at the sender");
    for i in 1..repo.wts.len() {
        let to = repo.agent(i);
        let pushed: Vec<Note> = report
            .notes
            .iter()
            .filter(|n| n.to_agent == to)
            .cloned()
            .collect();
        counts.hit_if(!pushed.is_empty(), "incoming notes");
        prop_assert_eq!(incoming_ok(&repo, i)?, pushed, "incoming at {}", i);
    }
    Ok(())
}

#[test]
fn scan_targets_exactly_the_users() {
    let counts = Counts::default();
    TestRunner::new(config_for_repos())
        .run(&case(), |case| check(&case, &counts))
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(&[
        ("TypeScript target", 5),
        ("Python target", 4),
        ("Go target", 8),
        ("committed user", 14),
        ("uncommitted user", 11),
        ("incoming notes", 25),
        ("quiet edit with a user", 6),
        ("same name, other module", 12),
        ("Go package other/billing", 2),
        ("import retargeted", 7),
        ("inherited caller", 6),
        ("same file or package", 6),
    ]);
}

/// Damage to one file.
#[derive(Debug, Clone)]
enum Damage {
    Truncate(Index),
    Insert(Index, String),
    /// Junk in a comment line of its own, which the scan must read past.
    Comment(Index, String),
    NotUtf8(Index),
}

impl Damage {
    fn apply(&self, lang: Lang, text: &str) -> Vec<u8> {
        let cut = |at: &Index| {
            let mut at = at.index(text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            text.split_at(at)
        };
        match self {
            Damage::Truncate(at) => cut(at).0.into(),
            Damage::Insert(at, junk) => {
                let (a, b) = cut(at);
                format!("{a}{junk}{b}").into()
            }
            Damage::Comment(at, junk) => {
                let (a, _) = cut(at);
                let (a, b) = text.split_at(a.rfind('\n').map_or(0, |i| i + 1));
                let mark = if lang == Py { "#" } else { "//" };
                let junk = junk.replace(char::is_control, "").replace('\u{2028}', "");
                format!("{a}{mark} {junk}\n{b}").into()
            }
            Damage::NotUtf8(at) => {
                let (a, b) = cut(at);
                [a.as_bytes(), b"\xff\xfe", b.as_bytes()].concat()
            }
        }
    }
}

fn damage() -> impl Strategy<Value = Damage> {
    let junk = || {
        prop_oneof![
            select(vec![
                "π",
                "é.",
                "\0",
                "\r\n",
                "'",
                "\"",
                "`",
                "{",
                "}",
                "(",
                ")",
                "/*",
                "'''",
                "import ",
                "from . import",
                "require('",
                "module",
                "\n",
                " ",
                "x",
                ";",
                "\n\n",
                "// π\n",
                "# π\n",
                "<<<<<<< a\n",
                "\u{2028}",
                "#",
                ".",
            ])
            .prop_map(str::to_string),
            ".{0,12}",
        ]
    };
    prop_oneof![
        3 => any::<Index>().prop_map(Damage::Truncate),
        3 => (any::<Index>(), junk()).prop_map(|(at, junk)| Damage::Insert(at, junk)),
        3 => (any::<Index>(), junk()).prop_map(|(at, junk)| Damage::Comment(at, junk)),
        1 => any::<Index>().prop_map(Damage::NotUtf8),
    ]
}

fn damaged(lang: Lang, text: &str, damage: &Option<Damage>) -> Vec<u8> {
    match damage {
        Some(d) => d.apply(lang, text),
        None => text.into(),
    }
}

/// Both scans of damaged files return `Ok`, and no scan thread panicked (a
/// panic there is caught and becomes a warning).
#[test]
fn damaged_input_never_panics() {
    let counts = Counts::default();
    // Building a repo is the slow part: keep one per undamaged base and
    // overwrite its worktrees' files.
    let kept: RefCell<BTreeMap<String, Repo>> = RefCell::default();
    let some = |p| prop::option::weighted(p, damage());
    let input = (
        case(),
        some(0.5),
        some(0.7),
        prop::option::weighted(0.12, (any::<Index>(), damage())),
        prop::bool::weighted(0.7),
    );
    TestRunner::new(config_for_repos())
        .run(&input, |(mut case, mine, theirs, base_damage, plain)| {
            // Few distinct bases, so that the kept repos are reused.
            (case.lower, case.nested, case.style) = ("charge", true, 0);
            if plain {
                // Would be a note, were nothing damaged.
                case.users[0].shape = Shape::Import(Module::Changed);
                if case.edit.kind().is_none() {
                    case.edit = Edit::AddParam;
                }
            }
            let mut base: Vec<(String, Vec<u8>)> = case
                .base()
                .into_iter()
                .map(|(p, t)| (p, t.into_bytes()))
                .collect();
            if let Some((at, d)) = &base_damage {
                let (_, text) = at.get_mut(&mut base);
                *text = d.apply(case.lang, &String::from_utf8(text.clone()).unwrap());
            }
            let mut kept = kept.borrow_mut();
            let fresh;
            let repo = if base_damage.is_some() {
                fresh = Repo::new(&base, 2);
                &fresh
            } else {
                let key = format!("{:?}{}{}", case.lang, case.root, case.sub);
                kept.entry(key).or_insert_with(|| Repo::new(&base, 2))
            };
            let changed = case.path(Module::Changed);
            let text = case.module(Module::Changed, case.edit, &[]);
            write(&repo.wts[0], &changed, damaged(case.lang, &text, &mine));
            let (path, text, _) = case.write(&case.users[0]);
            write(&repo.wts[1], &path, damaged(case.lang, &text, &theirs));

            let mut warnings = Vec::new();
            for i in 0..2 {
                let out = scan(&repo.opts(i)).map_err(|e| TestCaseError::fail(e.to_string()))?;
                let hit = i == 0 && !out.notes.is_empty();
                counts.hit_if(
                    hit && mine.is_none() && theirs.is_none(),
                    "note, nothing damaged",
                );
                counts.hit_if(hit && mine.is_some(), "note, sender damaged");
                counts.hit_if(hit && theirs.is_some(), "note, user damaged");
                counts.hit_if(hit && base_damage.is_some(), "note, base damaged");
                warnings.extend(out.warnings);
                let inc =
                    scan_incoming(&repo.opts(i)).map_err(|e| TestCaseError::fail(e.to_string()))?;
                warnings.extend(inc.warnings);
            }
            prop_assert!(
                !warnings.iter().any(|w| w.contains("panicked")),
                "{:?}",
                warnings
            );
            // Leave the worktrees as they were for the next case.
            for (p, text) in &base {
                write(&repo.wts[0], p, text);
                write(&repo.wts[1], p, text);
            }
            if !base.iter().any(|(p, _)| *p == path) {
                fs::remove_file(repo.wts[1].join(&path)).unwrap();
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(&[
        ("note, nothing damaged", 3),
        ("note, sender damaged", 2),
        ("note, user damaged", 4),
        ("note, base damaged", 1),
    ]);
}
