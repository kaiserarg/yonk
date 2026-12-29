//! `yonk verify` never misses an affected Go test: in a generated repo with a
//! known call graph, every test that reaches a changed function is selected.
//!
//! The oracle is the generated graph, never the map under test. What runs for
//! a test is what its `Test` function calls, plus what runs unnamed in its
//! test binary: `init`, `var _ = f()` and `var X = f()` of every package it
//! loads, and the directory's `TestMain`. A variable whose initializer calls
//! nothing counts only for the tests that reach it.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::verify::{cache_path, diff_entities, go, ChangedEntity, Selection, TestMap};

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

/// 64 cases unless `PROPTEST_CASES` asks for more: 256 take 17 seconds in a
/// debug build, near the 20 second limit for one test, as every deletion
/// builds a map.
fn config_for_deletions() -> Config {
    let cases = match std::env::var_os("PROPTEST_CASES") {
        Some(_) => Config::default().cases.max(64),
        None => 64,
    };
    Config { cases, ..config() }
}

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(files: &BTreeMap<String, String>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-affected-go-{}-{n}", std::process::id());
        let dir = Dir(std::env::temp_dir().join(name));
        for (path, text) in files {
            dir.write(path, text);
        }
        dir
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let full = self.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn map(&self) -> TestMap {
        TestMap::build(self, None).unwrap()
    }
}

impl Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, usize>>);

impl Counts {
    fn hit(&self, name: &'static str) {
        *self.0.borrow_mut().entry(name).or_default() += 1;
    }

    fn hit_if(&self, cond: bool, name: &'static str) {
        if cond {
            self.hit(name);
        }
    }

    fn at_least(&self, floor: usize, names: &[&str]) {
        let counts = self.0.borrow();
        for name in names {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

// ---- The strategy: small integers, mapped to a repo by `Repo::new`. ----

/// `(callee, style)` picks, taken modulo what is callable.
type RawCalls = Vec<(u8, u8)>;

#[derive(Debug, Clone)]
struct RawFile {
    pkg: u8,
    /// How each package is imported, two bits per package.
    imports: u8,
    init: Option<RawCalls>,
    blank: Option<RawCalls>,
}

#[derive(Debug, Clone)]
struct RawNode {
    file: u8,
    kind: u8,
    form: u8,
    calls: RawCalls,
}

#[derive(Debug, Clone)]
struct RawTest {
    file: RawFile,
    external: bool,
    calls: RawCalls,
    helper: Option<RawCalls>,
    main: Option<RawCalls>,
}

#[derive(Debug, Clone)]
struct Raw {
    pkgs: usize,
    /// Bit `k`: package `k`'s directory is not named like the package.
    /// Bit 7: package 0 is the module's root directory.
    dirs: u8,
    files: Vec<RawFile>,
    nodes: Vec<RawNode>,
    tests: Vec<RawTest>,
}

fn calls(min: usize) -> impl Strategy<Value = RawCalls> {
    prop::collection::vec(any::<(u8, u8)>(), min..4)
}

fn raw_file() -> impl Strategy<Value = RawFile> {
    let rare = || prop::option::weighted(0.12, calls(1));
    (any::<u8>(), any::<u8>(), rare(), rare()).prop_map(|(pkg, imports, init, blank)| RawFile {
        pkg,
        imports,
        init,
        blank,
    })
}

fn raw() -> impl Strategy<Value = Raw> {
    let node =
        (any::<u8>(), any::<u8>(), any::<u8>(), calls(0)).prop_map(|(file, kind, form, calls)| {
            RawNode {
                file,
                kind,
                form,
                calls,
            }
        });
    let test = (
        raw_file(),
        any::<bool>(),
        calls(0),
        prop::option::weighted(0.4, calls(1)),
        prop::option::weighted(0.15, calls(1)),
    )
        .prop_map(|(file, external, calls, helper, main)| RawTest {
            file,
            external,
            calls,
            helper,
            main,
        });
    (
        2usize..=4,
        any::<u8>(),
        prop::collection::vec(raw_file(), 3..=8),
        prop::collection::vec(node, 3..=12),
        prop::collection::vec(test, 2..=4),
    )
        .prop_map(|(pkgs, dirs, files, nodes, tests)| Raw {
            pkgs,
            dirs,
            files,
            nodes,
            tests,
        })
}

// ---- The model. ----

const MODULE: &str = "example.com/app";

struct Pkg {
    dir: String,
    name: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Func,
    /// A method of the type declared in source file `ty`.
    Method {
        ty: usize,
    },
    /// A variable whose initializer makes the calls.
    Var(VarForm),
    /// The constructor of the type declared in source file `ty`.
    Ctor {
        ty: usize,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum VarForm {
    Single,
    /// `var u, V = 0, f()`: the declaration goes by its first name.
    Multi,
    Group,
    /// Both specs of a group on one row: one entity, named by the first.
    OneRow,
}

struct Call {
    node: usize,
    /// A method's receiver comes from the constructor, not a literal.
    ctor: bool,
}

struct Node {
    kind: Kind,
    file: usize,
    calls: Vec<Call>,
}

/// A function of a test file.
struct TestFunc {
    name: String,
    /// The testing parameter's type: `T`, `M`, or none for a helper.
    param: Option<char>,
    calls: Vec<Call>,
    helper: Option<String>,
}

struct File {
    path: String,
    pkg: usize,
    test: bool,
    external: bool,
    imports: u8,
    init: Option<Vec<Call>>,
    blank: Option<Vec<Call>>,
    funcs: Vec<TestFunc>,
}

/// Source files first (their index is their type's number), then tests.
struct Repo {
    pkgs: Vec<Pkg>,
    files: Vec<File>,
    nodes: Vec<Node>,
}

/// How the repo differs from its base version.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    None,
    Edit(usize),
    Delete(usize),
}

impl Repo {
    fn new(raw: &Raw) -> Repo {
        let sources = raw.files.len();
        // The last package is `lonely`: no tests, and nobody imports it.
        let count = raw.pkgs.min(sources);
        let pkgs: Vec<Pkg> = (0..count)
            .map(|k| {
                let name = if k + 1 == count {
                    "lonely".to_string()
                } else {
                    format!("p{k}")
                };
                let dir = match k {
                    0 if raw.dirs & 0x80 != 0 => String::new(),
                    _ if raw.dirs >> k & 1 != 0 => format!("lib/go-{name}"),
                    _ => name.clone(),
                };
                Pkg { dir, name }
            })
            .collect();
        let path = |pkg: usize, name: String| match pkgs[pkg].dir.as_str() {
            "" => name,
            dir => format!("{dir}/{name}"),
        };
        // Every package has a file.
        let file_pkg: Vec<usize> = (raw.files.iter().enumerate())
            .map(|(i, f)| if i < count { i } else { f.pkg as usize % count })
            .collect();

        // Calls go to lower-numbered nodes and packages only grow with the
        // number, so calls and imports are acyclic. Constructors call nothing.
        let mut order: Vec<&RawNode> = raw.nodes.iter().collect();
        order.sort_by_key(|n| file_pkg[n.file as usize % sources]);
        let mut nodes: Vec<Node> = Vec::new();
        for n in &order {
            let file = n.file as usize % sources;
            let types: Vec<usize> = (0..sources)
                .filter(|&f| file_pkg[f] == file_pkg[file])
                .collect();
            let kind = match n.kind % 6 {
                0..=2 => Kind::Func,
                3 | 4 => Kind::Method {
                    ty: types[n.form as usize % types.len()],
                },
                _ => Kind::Var(match n.form % 4 {
                    0 => VarForm::Single,
                    1 => VarForm::Multi,
                    2 => VarForm::Group,
                    _ => VarForm::OneRow,
                }),
            };
            nodes.push(Node {
                kind,
                file,
                calls: Vec::new(),
            });
        }
        nodes.extend((0..sources).map(|ty| Node {
            kind: Kind::Ctor { ty },
            file: ty,
            calls: Vec::new(),
        }));
        let pick = |raw: &RawCalls, from: &[usize]| -> Vec<Call> {
            let mut out: Vec<Call> = Vec::new();
            for &(node, style) in raw {
                if from.is_empty() {
                    break;
                }
                let node = from[node as usize % from.len()];
                if out.iter().all(|c| c.node != node) {
                    let ctor = style % 2 == 1 && matches!(nodes[node].kind, Kind::Method { .. });
                    out.push(Call { node, ctor });
                }
            }
            out
        };
        let up_to = |pkg: usize| -> Vec<usize> {
            (0..nodes.len())
                .filter(|&n| file_pkg[nodes[n].file] <= pkg)
                .collect()
        };
        let picked: Vec<Vec<Call>> = (order.iter().enumerate())
            .map(|(i, n)| pick(&n.calls, &(0..i).collect::<Vec<_>>()))
            .collect();

        let file = |raw: &RawFile, name: String, pkg: usize, test: bool, external: bool| {
            // An external test may import any tested package.
            let from = up_to(if external { count - 2 } else { pkg });
            File {
                path: path(pkg, name),
                pkg,
                test,
                external,
                imports: raw.imports,
                init: raw.init.as_ref().map(|c| pick(c, &from)),
                blank: raw.blank.as_ref().map(|c| pick(c, &from)),
                funcs: Vec::new(),
            }
        };
        let mut files: Vec<File> = (raw.files.iter().enumerate())
            .map(|(i, f)| file(f, format!("s{i}.go"), file_pkg[i], false, false))
            .collect();
        let tested = count - 1;
        for (i, t) in raw.tests.iter().enumerate() {
            let pkg = t.file.pkg as usize % tested;
            files.push(file(
                &t.file,
                format!("t{i}_test.go"),
                pkg,
                true,
                t.external,
            ));
        }
        let mut mains = BTreeSet::new();
        for (i, t) in raw.tests.iter().enumerate() {
            let me = sources + i;
            let (pkg, external) = (files[me].pkg, files[me].external);
            let from = up_to(if external { count - 2 } else { pkg });
            let helper = t.helper.as_ref().map(|calls| {
                // In a sibling test file of the same package, if any.
                let home = (sources..files.len())
                    .find(|&f| f != me && files[f].pkg == pkg && files[f].external == external)
                    .unwrap_or(me);
                let name = format!("helper{i}");
                files[home].funcs.push(TestFunc {
                    name: name.clone(),
                    param: None,
                    calls: pick(calls, &from),
                    helper: None,
                });
                name
            });
            files[me].funcs.push(TestFunc {
                name: format!("TestX{i}"),
                param: Some('T'),
                calls: pick(&t.calls, &from),
                helper,
            });
            // At most one per test binary.
            if let Some(calls) = t.main.as_ref().filter(|_| mains.insert(pkg)) {
                files[me].funcs.push(TestFunc {
                    name: "TestMain".to_string(),
                    param: Some('M'),
                    calls: pick(calls, &from),
                    helper: None,
                });
            }
        }
        for (node, calls) in nodes.iter_mut().zip(picked) {
            node.calls = calls;
        }
        Repo { pkgs, files, nodes }
    }

    fn lonely(&self) -> usize {
        self.pkgs.len() - 1
    }

    fn pkg_of(&self, node: usize) -> usize {
        self.files[self.nodes[node].file].pkg
    }

    /// The node's entity name.
    fn name(&self, node: usize) -> String {
        match self.nodes[node].kind {
            Kind::Func => format!("F{node}"),
            Kind::Method { ty } => format!("T{ty}.M{node}"),
            Kind::Var(_) => format!("V{node}"),
            Kind::Ctor { ty } => format!("NewT{ty}"),
        }
    }

    /// The functions and methods.
    fn functions(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.nodes.len()).filter(|&n| !matches!(self.nodes[n].kind, Kind::Var(_)))
    }

    fn sources(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.files.len()).filter(|&f| !self.files[f].test)
    }

    // ---- Rendering. ----

    fn render_all(&self) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = (0..self.files.len())
            .map(|f| (self.files[f].path.clone(), self.render(f, Change::None)))
            .collect();
        out.insert("go.mod".into(), format!("module {MODULE}\n\ngo 1.21\n"));
        out
    }

    fn render(&self, file: usize, change: Change) -> String {
        let f = &self.files[file];
        let mut r = Renderer {
            repo: self,
            file: f,
            used: BTreeSet::new(),
        };
        let mut body = String::new();
        if !f.test {
            let _ = write!(body, "\ntype T{file} struct{{ N int }}\n");
        }
        for (i, node) in self.nodes.iter().enumerate() {
            if node.file != file || change == Change::Delete(i) {
                continue;
            }
            let base = i + if change == Change::Edit(i) { 1000 } else { 0 };
            body.push('\n');
            let _ = match node.kind {
                Kind::Func => {
                    let code = r.block("return", base, &node.calls, None);
                    writeln!(body, "func F{i}() int {{\n{code}}}")
                }
                Kind::Method { ty } => {
                    let code = r.block("return", base, &node.calls, None);
                    let star = if i % 2 == 0 { "*" } else { "" };
                    writeln!(body, "func (t {star}T{ty}) M{i}() int {{\n{code}}}")
                }
                Kind::Ctor { ty } => {
                    writeln!(body, "func NewT{ty}() *T{ty} {{ return &T{ty}{{{base}}} }}")
                }
                Kind::Var(form) => {
                    let value = r.value(base, &node.calls);
                    match form {
                        VarForm::Single => writeln!(body, "var V{i} = {value}"),
                        VarForm::Multi => writeln!(body, "var u{i}, V{i} = 0, {value}"),
                        VarForm::Group => {
                            writeln!(body, "var (\n\tg{i} = 0\n\tV{i} = {value}\n)")
                        }
                        VarForm::OneRow => writeln!(body, "var (\n\tw{i} = 0; V{i} = {value}\n)"),
                    }
                }
            };
        }
        if let Some(calls) = &f.init {
            let code = r.block("_ =", 0, calls, None);
            let _ = write!(body, "\nfunc init() {{\n{code}}}\n");
        }
        if let Some(calls) = &f.blank {
            let _ = write!(body, "\nvar _ = {}\n", r.value(0, calls));
        }
        for func in &f.funcs {
            let mut code = r.block("_ =", 0, &func.calls, func.helper.as_deref());
            let param = match func.param {
                Some(c) => format!("t *testing.{c}"),
                None => String::new(),
            };
            if func.param == Some('M') {
                code.push_str("\tt.Run()\n");
            }
            let _ = write!(body, "\nfunc {}({param}) {{\n{code}}}\n", func.name);
        }

        let suffix = if f.external { "_test" } else { "" };
        let mut out = format!("package {}{suffix}\n", self.pkgs[f.pkg].name);
        let mut specs: Vec<String> = Vec::new();
        if f.test {
            specs.push("\"testing\"".into());
        }
        for &p in &r.used {
            let path = match self.pkgs[p].dir.as_str() {
                "" => MODULE.to_string(),
                dir => format!("{MODULE}/{dir}"),
            };
            specs.push(match f.style(p) {
                Style::Plain => format!("\"{path}\""),
                Style::Alias => format!("al{p} \"{path}\""),
                Style::Dot => format!(". \"{path}\""),
            });
        }
        if f.imports & 0x80 != 0 && !specs.is_empty() {
            let _ = write!(out, "\nimport (\n\t{}\n)\n", specs.join("\n\t"));
        } else {
            for spec in specs {
                let _ = write!(out, "\nimport {spec}\n");
            }
        }
        out + &body
    }

    // ---- The oracle. ----

    /// The nodes `calls` name directly.
    fn targets(&self, calls: &[Call]) -> Vec<usize> {
        let mut out = Vec::new();
        for c in calls {
            out.push(c.node);
            if let (true, Kind::Method { ty }) = (c.ctor, self.nodes[c.node].kind) {
                let ctor = Kind::Ctor { ty };
                out.extend(self.nodes.iter().position(|n| n.kind == ctor));
            }
        }
        out
    }

    /// Whether an initializer calls something, rather than only naming other
    /// variables or a literal.
    fn runs_code(&self, value: &[Call]) -> bool {
        let is_var = |c: &Call| matches!(self.nodes[c.node].kind, Kind::Var(_));
        !value.iter().all(is_var)
    }

    /// The variables of `file` with a call in their initializer.
    fn running_vars(&self, file: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.nodes.len()).filter(move |&n| {
            let node = &self.nodes[n];
            node.file == file && matches!(node.kind, Kind::Var(_)) && self.runs_code(&node.calls)
        })
    }

    /// The packages `file` imports: those of every name it uses, except
    /// its own (which an external test has to import too).
    fn imports(&self, file: usize) -> BTreeSet<usize> {
        let f = &self.files[file];
        let own = self.nodes.iter().filter(|n| n.file == file);
        own.map(|n| &n.calls)
            .chain(&f.init)
            .chain(&f.blank)
            .chain(f.funcs.iter().map(|t| &t.calls))
            .flatten()
            .map(|c| self.pkg_of(c.node))
            .filter(|&p| f.external || p != f.pkg)
            .collect()
    }

    /// The files in the test binary of package `pkg`'s directory: all of the
    /// directory, and the source files of what they import, transitively.
    fn binary(&self, pkg: usize) -> Vec<usize> {
        let mut files: Vec<usize> = (0..self.files.len())
            .filter(|&f| self.files[f].pkg == pkg)
            .collect();
        let mut seen = BTreeSet::from([pkg]);
        let mut next = 0;
        while let Some(&f) = files.get(next) {
            next += 1;
            for p in self.imports(f) {
                if seen.insert(p) {
                    files.extend(self.sources().filter(|&s| self.files[s].pkg == p));
                }
            }
        }
        files
    }

    fn reach(&self, mut stack: Vec<usize>) -> Vec<bool> {
        let mut seen = vec![false; self.nodes.len()];
        while let Some(n) = stack.pop() {
            if !std::mem::replace(&mut seen[n], true) {
                stack.extend(self.targets(&self.nodes[n].calls));
            }
        }
        seen
    }

    /// What each test file runs, sorted by path.
    fn oracle(&self) -> Vec<Reached<'_>> {
        let mut out = Vec::new();
        for f in self.files.iter().filter(|f| f.test) {
            let func = |name: &str| {
                let all = self.files.iter().flat_map(|f| &f.funcs);
                all.into_iter().find(|t| t.name == name)
            };
            let mut named = Vec::new();
            for test in f.funcs.iter().filter(|t| t.param == Some('T')) {
                named.extend(self.targets(&test.calls));
                if let Some(helper) = test.helper.as_deref().and_then(func) {
                    named.extend(self.targets(&helper.calls));
                }
            }
            let (mut init, mut blank, mut main) = (Vec::new(), Vec::new(), Vec::new());
            let mut vars = Vec::new();
            let binary = self.binary(f.pkg);
            for &b in &binary {
                vars.extend(self.running_vars(b));
                let b = &self.files[b];
                init.extend(b.init.iter().flat_map(|c| self.targets(c)));
                let blanks = b.blank.iter().filter(|c| self.runs_code(c));
                blank.extend(blanks.flat_map(|c| self.targets(c)));
                let mains = b.funcs.iter().filter(|t| t.param == Some('M'));
                main.extend(mains.flat_map(|t| self.targets(&t.calls)));
            }
            let (named, init, blank, vars, main) = (
                self.reach(named),
                self.reach(init),
                self.reach(blank),
                self.reach(vars),
                self.reach(main),
            );
            out.push(Reached {
                file: f,
                all: (0..self.nodes.len())
                    .map(|n| named[n] || init[n] || blank[n] || vars[n] || main[n])
                    .collect(),
                binary,
                named,
                init,
                blank,
                vars,
                main,
            });
        }
        out.sort_by(|a, b| a.file.path.cmp(&b.file.path));
        out
    }
}

struct Reached<'a> {
    file: &'a File,
    /// The files in its test binary.
    binary: Vec<usize>,
    /// The nodes reached at all, and those reached from each kind of root.
    all: Vec<bool>,
    named: Vec<bool>,
    init: Vec<bool>,
    blank: Vec<bool>,
    vars: Vec<bool>,
    main: Vec<bool>,
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Plain,
    Alias,
    Dot,
}

impl File {
    fn style(&self, pkg: usize) -> Style {
        match self.imports >> (2 * pkg) & 3 {
            0 | 3 => Style::Plain,
            1 => Style::Alias,
            _ => Style::Dot,
        }
    }
}

struct Renderer<'a> {
    repo: &'a Repo,
    file: &'a File,
    /// Packages to import.
    used: BTreeSet<usize>,
}

impl Renderer<'_> {
    /// `p1.` for a name of another package, and records the import.
    fn qualifier(&mut self, node: usize) -> String {
        let pkg = self.repo.pkg_of(node);
        if pkg == self.file.pkg && !self.file.external {
            return String::new();
        }
        self.used.insert(pkg);
        match self.file.style(pkg) {
            Style::Plain => format!("{}.", self.repo.pkgs[pkg].name),
            Style::Alias => format!("al{pkg}."),
            Style::Dot => String::new(),
        }
    }

    fn call(&mut self, call: &Call) -> String {
        let (n, q) = (call.node, self.qualifier(call.node));
        match self.repo.nodes[n].kind {
            Kind::Func => format!("{q}F{n}()"),
            Kind::Method { ty } if call.ctor => format!("{q}NewT{ty}().M{n}()"),
            Kind::Method { ty } => format!("(&{q}T{ty}{{}}).M{n}()"),
            Kind::Var(_) => format!("{q}V{n}"),
            Kind::Ctor { ty } => format!("{q}NewT{ty}().N"),
        }
    }

    /// `base + call + call` as one expression.
    fn value(&mut self, base: usize, calls: &[Call]) -> String {
        let mut out = base.to_string();
        for c in calls {
            let _ = write!(out, " + {}", self.call(c));
        }
        out
    }

    /// Function body lines ending in `<lead> base + call + call`, with
    /// constructed receivers in local variables.
    fn block(&mut self, lead: &str, base: usize, calls: &[Call], helper: Option<&str>) -> String {
        let (mut out, mut sum) = (String::new(), base.to_string());
        for c in calls {
            match self.repo.nodes[c.node].kind {
                Kind::Method { ty } if c.ctor => {
                    let (n, q) = (c.node, self.qualifier(c.node));
                    let _ = writeln!(out, "\tx{n} := {q}NewT{ty}()");
                    let _ = write!(sum, " + x{n}.M{n}()");
                }
                _ => {
                    let _ = write!(sum, " + {}", self.call(c));
                }
            }
        }
        if let Some(helper) = helper {
            let _ = writeln!(out, "\t{helper}()");
        }
        let _ = writeln!(out, "\t{lead} {sum}");
        out
    }
}

// ---- The properties. ----

fn paths(selection: &Selection) -> Vec<&str> {
    selection.tests.iter().map(|t| t.path.as_str()).collect()
}

fn dump(repo: &Repo) -> String {
    let mut out = String::new();
    for (path, text) in repo.render_all() {
        let _ = write!(out, "\n--- {path}\n{text}");
    }
    out
}

/// Every test in `want` is selected, and every path is known.
fn assert_selects(
    repo: &Repo,
    map: &TestMap,
    changes: &[ChangedEntity],
    want: &[&str],
) -> Result<Selection, TestCaseError> {
    let got = map.affected(changes);
    let missed: Vec<_> = want.iter().filter(|w| !paths(&got).contains(w)).collect();
    prop_assert!(
        missed.is_empty(),
        "{changes:?} misses {missed:?}, selected {:?}{}",
        paths(&got),
        dump(repo)
    );
    prop_assert!(got.unmapped.is_empty(), "{changes:?}: {:?}", got.unmapped);
    Ok(got)
}

/// The tests for which `hit` holds.
fn tests_where<'a>(oracle: &[Reached<'a>], hit: impl Fn(&Reached) -> bool) -> Vec<&'a str> {
    let hits = oracle.iter().filter(|r| hit(r));
    hits.map(|r| r.file.path.as_str()).collect()
}

/// A file that doesn't parse is reached by everything near it, which would
/// hide a miss.
fn assert_parses(files: &BTreeMap<String, String>) {
    for (path, text) in files.iter().filter(|(path, _)| path.ends_with(".go")) {
        assert!(go::test_functions(text).is_some(), "{path}:\n{text}");
    }
}

fn count_shapes(repo: &Repo, oracle: &[Reached], counts: &Counts) {
    for r in oracle {
        for &file in &r.binary {
            let own = (0..repo.nodes.len()).filter(|&n| repo.nodes[n].file == file);
            for n in own.filter(|&n| !r.all[n]) {
                let node = &repo.nodes[n];
                let literal = matches!(node.kind, Kind::Var(_)) && node.calls.is_empty();
                counts.hit_if(literal, "loaded literal var, not reached");
            }
        }
        for n in (0..repo.nodes.len()).filter(|&n| r.all[n]) {
            // Reached this way and no other.
            let ways = [&r.named, &r.init, &r.blank, &r.vars, &r.main].map(|w| w[n]);
            counts.hit_if(ways == [false, true, false, false, false], "only init");
            counts.hit_if(ways == [false, false, true, false, false], "only blank var");
            counts.hit_if(ways == [false, false, false, false, true], "only TestMain");
            let only_var = ways == [false, false, false, true, false];
            counts.hit_if(r.file.external, "external test");
            let node = &repo.nodes[n];
            match node.kind {
                Kind::Func => counts.hit_if(only_var, "function only a var runs"),
                Kind::Method { ty } => {
                    counts.hit("method");
                    counts.hit_if(ty != node.file, "method away from its type");
                }
                Kind::Var(form) if !node.calls.is_empty() => {
                    counts.hit("variable");
                    counts.hit_if(only_var, "unnamed var with a call");
                    let grouped = matches!(form, VarForm::Group | VarForm::OneRow);
                    counts.hit_if(only_var && grouped, "unnamed var with a call in a group");
                    counts.hit_if(form == VarForm::Multi, "multi-name var");
                    counts.hit_if(form == VarForm::Group, "grouped var");
                    counts.hit_if(form == VarForm::OneRow, "one-row var group");
                }
                _ => {}
            }
            let from = &repo.files[node.file];
            for c in &node.calls {
                let pkg = repo.pkg_of(c.node);
                if pkg == from.pkg {
                    continue;
                }
                counts.hit("cross-package call");
                counts.hit_if(from.style(pkg) == Style::Dot, "dot import");
                counts.hit_if(from.style(pkg) == Style::Alias, "alias");
                let p = &repo.pkgs[pkg];
                counts.hit_if(
                    !p.dir.ends_with(&p.name),
                    "package not named like its directory",
                );
            }
        }
        for t in &r.file.funcs {
            let Some(helper) = &t.helper else { continue };
            let here = r.file.funcs.iter().any(|f| &f.name == helper);
            counts.hit_if(!here, "helper in a sibling file");
        }
    }
}

#[test]
fn selects_every_reached_test() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&raw(), |raw| {
            let repo = Repo::new(&raw);
            let oracle = repo.oracle();
            count_shapes(&repo, &oracle, &counts);
            let files = repo.render_all();
            assert_parses(&files);
            let dir = Dir::new(&files);
            let map = dir.map();

            // Edits. Only a body changes, so the map is the same before and
            // after.
            for n in 0..repo.nodes.len() {
                let file = repo.nodes[n].file;
                let path = &repo.files[file].path;
                let want = tests_where(&oracle, |r| r.all[n]);
                let old = repo.render(file, Change::None);
                let diff = diff_entities(path, &old, &repo.render(file, Change::Edit(n)));
                prop_assert!(!diff.is_empty(), "{path}: no change seen");
                prop_assert!(diff.iter().all(|c| c.entity.is_some()), "{diff:?}");
                let got = assert_selects(&repo, &map, &diff, &want)?;
                counts.hit_if(!want.is_empty(), "some test reached");
                counts.hit_if(got.tests.len() < oracle.len(), "some test not selected");
            }
            for n in repo.functions() {
                let file = repo.nodes[n].file;
                let path = &repo.files[file].path;
                let want = tests_where(&oracle, |r| r.all[n]);
                let entity = [ChangedEntity::entity(path, repo.name(n))];
                assert_selects(&repo, &map, &entity, &want)?;
            }
            for file in repo.sources() {
                let path = &repo.files[file].path;
                let own: Vec<usize> = (0..repo.nodes.len())
                    .filter(|&n| repo.nodes[n].file == file)
                    .collect();
                let want = tests_where(&oracle, |r| own.iter().any(|&n| r.all[n]));
                let whole = [ChangedEntity::file(path)];
                assert_selects(&repo, &map, &whole, &want)?;
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(
        10,
        &[
            "only init",
            "only blank var",
            "only TestMain",
            "function only a var runs",
            "unnamed var with a call",
            "unnamed var with a call in a group",
            "loaded literal var, not reached",
            "external test",
            "method",
            "method away from its type",
            "variable",
            "multi-name var",
            "grouped var",
            "one-row var group",
            "cross-package call",
            "dot import",
            "alias",
            "package not named like its directory",
            "helper in a sibling file",
            "some test reached",
            "some test not selected",
        ],
    );
}

/// Deletions: the callers stay, and the map is of the tree without the
/// function. A test of its own because each one builds a map, so it runs
/// beside the others.
#[test]
fn deletion_selects_every_reached_test() {
    let counts = Counts::default();
    TestRunner::new(config_for_deletions())
        .run(&raw(), |raw| {
            let repo = Repo::new(&raw);
            let oracle = repo.oracle();
            let dir = Dir::new(&repo.render_all());
            for n in repo.functions() {
                let file = repo.nodes[n].file;
                let path = &repo.files[file].path;
                let want = tests_where(&oracle, |r| r.all[n]);
                counts.hit_if(!want.is_empty(), "some test reached");
                let entity = [ChangedEntity::entity(path, repo.name(n))];
                let old = repo.render(file, Change::None);
                let new = repo.render(file, Change::Delete(n));
                dir.write(path, &new);
                let after = dir.map();
                let got = assert_selects(&repo, &after, &entity, &want)?;
                counts.hit_if(got.tests.len() < oracle.len(), "some test not selected");
                assert_selects(&repo, &after, &diff_entities(path, &old, &new), &want)?;
                dir.write(path, &old);
            }
            for file in repo.sources() {
                let path = &repo.files[file].path;
                let whole = [ChangedEntity::file(path)];
                // A deleted file is unknown to the map: callers run it all.
                fs::remove_file(dir.join(path)).unwrap();
                prop_assert_eq!(
                    &dir.map().affected(&whole).unmapped,
                    std::slice::from_ref(path)
                );
                dir.write(path, repo.render(file, Change::None));
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(20, &["some test reached", "some test not selected"]);
}

#[test]
fn unreached_function_selects_nothing() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&raw(), |raw| {
            let repo = Repo::new(&raw);
            let dir = Dir::new(&repo.render_all());
            let map = dir.map();
            let nothing = Selection::default();
            for n in repo
                .functions()
                .filter(|&n| repo.pkg_of(n) == repo.lonely())
            {
                counts.hit("lonely");
                let calls = &repo.nodes[n].calls;
                let out = calls.iter().any(|c| repo.pkg_of(c.node) != repo.lonely());
                counts.hit_if(out, "lonely calls a tested package");
                let file = repo.nodes[n].file;
                let path = &repo.files[file].path;
                let old = repo.render(file, Change::None);
                let edit = diff_entities(path, &old, &repo.render(file, Change::Edit(n)));
                let entity = [ChangedEntity::entity(path, repo.name(n))];
                for change in [&edit[..], &entity[..]] {
                    let got = map.affected(change);
                    prop_assert_eq!(&got, &nothing, "{:?}{}", change, dump(&repo));
                }
                let new = repo.render(file, Change::Delete(n));
                dir.write(path, &new);
                let after = dir.map();
                for change in [&entity[..], &diff_entities(path, &old, &new)] {
                    let got = after.affected(change);
                    prop_assert_eq!(&got, &nothing, "deleted {:?}{}", change, dump(&repo));
                }
                dir.write(path, &old);
            }
            for file in repo.sources() {
                let f = &repo.files[file];
                if f.pkg == repo.lonely() {
                    let got = map.affected(&[ChangedEntity::file(&f.path)]);
                    prop_assert_eq!(&got, &nothing, "{}{}", f.path, dump(&repo));
                }
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(20, &["lonely", "lonely calls a tested package"]);
}

/// Every entity, a deleted name and the whole of every file, one by one,
/// and a file the map doesn't have.
fn all_changes(repo: &Repo) -> Vec<ChangedEntity> {
    let mut out = vec![ChangedEntity::file("gone.go")];
    for f in &repo.files {
        out.push(ChangedEntity::file(&f.path));
        for name in ["init", "_", "TestMain", "Gone"] {
            out.push(ChangedEntity::entity(&f.path, name));
        }
    }
    for (n, node) in repo.nodes.iter().enumerate() {
        let path = &repo.files[node.file].path;
        out.push(ChangedEntity::entity(path, repo.name(n)));
    }
    out
}

#[test]
fn cache_gives_the_same_selection() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&raw(), |raw| {
            let repo = Repo::new(&raw);
            let dir = Dir::new(&repo.render_all());
            let cache = cache_path(&dir.join(".git"));
            let plain = dir.map();
            prop_assert!(!cache.exists());
            let first = TestMap::build(&dir, Some(&cache)).unwrap();
            prop_assert!(cache.exists());
            let second = TestMap::build(&dir, Some(&cache)).unwrap();
            for change in all_changes(&repo) {
                let change = [change];
                let want = plain.affected(&change);
                counts.hit_if(!want.tests.is_empty(), "tests");
                counts.hit_if(!want.unmapped.is_empty(), "unmapped");
                prop_assert_eq!(&first.affected(&change), &want, "first {:?}", change);
                prop_assert_eq!(&second.affected(&change), &want, "second {:?}", change);
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(20, &["tests", "unmapped"]);
}

#[derive(Debug, Clone)]
enum Damage {
    Truncate(Index),
    Insert(Index, Vec<&'static str>),
    Bytes(Vec<u8>),
}

fn damage() -> impl Strategy<Value = Damage> {
    let junk = select(vec![
        "(",
        ")",
        "{",
        "}",
        "\"",
        "`",
        "/*",
        "var",
        "var (",
        "_",
        "=",
        ",",
        ";",
        "\n",
        "func",
        "init",
        "import",
        "import . ",
        "package",
        ".",
        "é",
        "\0",
        "_ = f()",
        "a, b",
    ]);
    prop_oneof![
        any::<Index>().prop_map(Damage::Truncate),
        (any::<Index>(), prop::collection::vec(junk, 1..6))
            .prop_map(|(at, junk)| Damage::Insert(at, junk)),
        prop::collection::vec(any::<u8>(), 0..64).prop_map(Damage::Bytes),
    ]
}

#[test]
fn never_panics_on_damaged_files() {
    let counts = Counts::default();
    let damages = prop::collection::vec((any::<Index>(), damage()), 1..4);
    TestRunner::new(config())
        .run(&(raw(), damages), |(raw, damages)| {
            let repo = Repo::new(&raw);
            let files = repo.render_all();
            let dir = Dir::new(&files);
            let names: Vec<&String> = files.keys().collect();
            for (which, damage) in &damages {
                let path = *which.get(&names);
                let old = &files[path];
                let bytes = match damage {
                    Damage::Truncate(at) => {
                        counts.hit("truncated");
                        old.as_bytes()[..at.index(old.len() + 1)].to_vec()
                    }
                    Damage::Insert(at, junk) => {
                        counts.hit("junk");
                        let mut bytes = old.clone().into_bytes();
                        let at = at.index(old.len() + 1);
                        bytes.splice(at..at, junk.join(" ").into_bytes());
                        bytes
                    }
                    Damage::Bytes(bytes) => {
                        counts.hit_if(std::str::from_utf8(bytes).is_err(), "not UTF-8");
                        bytes.clone()
                    }
                };
                dir.write(path, &bytes);
                let text = String::from_utf8_lossy(&bytes);
                let parsed = go::test_functions(&text).is_some();
                counts.hit(if parsed { "parses" } else { "does not parse" });
                diff_entities(path, old, &text);
                diff_entities(path, &text, old);
            }
            // No oracle: a broken file has no readable imports.
            let map = TestMap::build(&dir, None);
            prop_assert!(map.is_ok(), "{:?}", map.err());
            let changes = all_changes(&repo);
            let map = map.unwrap();
            for change in &changes {
                map.affected(std::slice::from_ref(change));
            }
            map.affected(&changes);
            Ok(())
        })
        .unwrap();
    counts.at_least(
        10,
        &["truncated", "junk", "not UTF-8", "parses", "does not parse"],
    );
}

/// Shrunk cases the properties found, with the exact selection for a change
/// to `F` in `f.go`. `a_test.go` reaches `F` only as each case says, and
/// `other/o_test.go` never does.
#[test]
fn code_that_runs_unnamed_is_reached() {
    const A: &str = "a/a_test.go";
    const B: &str = "a/b_test.go";
    // (case, a/s.go, a/a_test.go after its imports, expected tests)
    let cases: &[(&str, &str, &str, &[&str])] = &[
        ("init", "func init() { F() }\n", "", &[A, B]),
        ("init in a test file", "", "func init() { F() }\n", &[A, B]),
        (
            "TestMain",
            "",
            "func TestMain(m *testing.M) {\n\tF()\n\tm.Run()\n}\n",
            &[A, B],
        ),
        ("blank var", "var _ = F()\n", "", &[A, B]),
        ("nested call", "var _ = []int{1 + F()}\n", "", &[A, B]),
        ("parenthesized callee", "var _ = (F)()\n", "", &[A, B]),
        ("generic call, type argument, one argument", "func G[T any](x T) int { return F() }\n\nvar _ = G[int](1)\n", "", &[A, B]),
        ("generic call, two type arguments", "func H[T, U any](x T) int { return F() }\n\nvar _ = H[int, string](1)\n", "", &[A, B]),
        ("parenthesized generic callee", "func G[T any](x T) int { return F() }\n\nvar _ = (G[int])(1)\n", "", &[A, B]),
        ("generic call in a literal", "func G[T any](x T) int { return F() }\n\nvar _ = []int{G[int](1)}\n", "", &[A, B]),
        ("generic call, no argument", "func K[T any]() int { return F() }\n\nvar _ = K[int]()\n", "", &[A, B]),
        ("call through a pointer in an array", "const i = 0\n\nfunc g(int) int { return F() }\n\nvar p = g\n\nvar fs = []*func(int) int{&p}\n\nvar _ = (*fs[i])(1)\n", "", &[A, B]),
        (
            "blank var in a group",
            "var (\n\tx = 1\n\t_ = F()\n)\n",
            "",
            &[A, B],
        ),
        (
            "multi-name var",
            "var a, X = 0, F()\n",
            "func TestA(t *testing.T) { _ = X }\n",
            &[A, B],
        ),
        (
            "multi-name var in a group",
            "var (\n\ta, X = 0, F()\n)\n",
            "func TestA(t *testing.T) { _ = X }\n",
            &[A, B],
        ),
        (
            "group on one row",
            "var (\n\ta = 0; X = F()\n)\n",
            "func TestA(t *testing.T) { _ = X }\n",
            &[A, B],
        ),
        (
            "group opened on its first row",
            "var ( a = 0\n\tX = F()\n)\n",
            "func TestA(t *testing.T) { _ = X }\n",
            &[A, B],
        ),
        (
            "plain var",
            "var X = F()\n",
            "func TestA(t *testing.T) { _ = X }\n",
            &[A, B],
        ),
        (
            "plain group",
            "var (\n\ta = 0\n\tX = F()\n)\n",
            "func TestA(t *testing.T) { _ = X }\n",
            &[A, B],
        ),
        // Not widened: only the test that names it.
        (
            "var without a call",
            "var X = F\n",
            "func TestA(t *testing.T) { _ = X }\n",
            &[A],
        ),
        (
            "interface assertion",
            "type Impl struct{}\n\nfunc (*Impl) M() { F() }\n\ntype I interface{ M() }\n\n\
             var _ I = &Impl{}\n\nvar _ I = (*Impl)(nil)\n\nvar _ I = new(Impl)\n",
            "",
            &[],
        ),
        (
            "generic interface assertion",
            "type Impl[T any] struct{}\n\nfunc (*Impl[T]) M() { F() }\n\ntype I interface{ M() }\n\n\
             var _ I = &Impl[int]{}\n\nvar _ I = (*Impl[int])(nil)\n",
            "",
            &[],
        ),
    ];
    for (case, source, test, want) in cases {
        let files = [
            ("go.mod", format!("module {MODULE}\n")),
            ("a/f.go", "package a\n\nfunc F() int { return 1 }\n".into()),
            ("a/s.go", format!("package a\n\n{source}")),
            (A, format!("package a\n\nimport \"testing\"\n\n{test}")),
            (
                B,
                "package a\n\nimport \"testing\"\n\nfunc TestB(t *testing.T) {}\n".into(),
            ),
            (
                "other/o_test.go",
                "package other\n\nimport \"testing\"\n\nfunc TestO(t *testing.T) {}\n".into(),
            ),
        ];
        let files = files.map(|(path, text)| (path.to_string(), text)).into();
        assert_parses(&files);
        let dir = Dir::new(&files);
        let got = dir.map().affected(&[ChangedEntity::entity("a/f.go", "F")]);
        assert_eq!(paths(&got), *want, "{case}");
    }
}
