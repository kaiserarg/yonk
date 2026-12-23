//! `TestMap::affected` never misses a test in a generated Rust repo: a test
//! whose calls lead to the changed function is always selected. The oracle
//! is the generated call graph; nothing is compiled or run. Extra tests are
//! allowed, except in a crate that nothing connects to the change.
//!
//! Not generated, because the map misses them (listed in the pull request):
//! a module reached through `pub use a::*` or `pub use b as z`, `pub use`
//! inside an inline module, and `extern crate x as y`.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::verify::{diff_entities, ChangedEntity, Framework, Selection, TestFile, TestMap};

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

/// Path -> text.
type Tree = BTreeMap<String, String>;

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    /// Write `files` in the order given.
    fn new<'a>(files: impl IntoIterator<Item = (&'a String, &'a String)>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-affected-rust-{}-{n}", std::process::id());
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
struct Counts(RefCell<BTreeMap<String, usize>>);

impl Counts {
    fn hit(&self, name: impl Into<String>) {
        *self.0.borrow_mut().entry(name.into()).or_default() += 1;
    }

    fn at_least<S: AsRef<str>>(&self, floor: usize, names: impl IntoIterator<Item = S>) {
        let counts = self.0.borrow();
        for name in names {
            let name = name.as_ref();
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:#?}");
        }
    }
}

/// How a call reaches a function of another module. `P` is `crate`, or
/// `my_app` in `tests/`; `f` is the function, or the type of a method.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    /// `use P::m::f; f()`
    Use,
    /// `use P::m::f as g; g()`
    UseAs,
    /// `use P::m::{self, f as g}; g()`
    UseSelf,
    /// `use P::m; m::f()`
    UseMod,
    /// `use P::m; use m::f as g; g()`
    UseThenUse,
    /// `use P::m as n; n::f()`
    UseModAs,
    /// `use P::a; a::m::f()`, for a nested `m`; else `UseMod`.
    UseParent,
    /// `use P::m::*; f()`
    Glob,
    /// `use P::*; m::f()`
    GlobRoot,
    /// `P::m::f()`
    Path,
    /// `use super::*; m::f()`, for what is below the parent module.
    SuperGlob,
    /// `super::m::f()`
    SuperPath,
    /// `m::f()`, for a module below the caller's.
    Child,
    /// `use m::f as g; g()`
    ChildUse,
    /// `pub use m::f as r;` in lib.rs, called as `P::r()`.
    RootReExport,
    /// The same, called after `use P::r as g;`.
    UseRootReExport,
    /// `pub use crate::m::f as q;` in a module `k`, called as `P::k::q()`.
    ReExport,
    /// The same, called after `use P::k::q as g;`.
    UseReExport,
}
const FORMS: [Form; 18] = [
    Form::Use,
    Form::UseAs,
    Form::UseSelf,
    Form::UseMod,
    Form::UseThenUse,
    Form::UseModAs,
    Form::UseParent,
    Form::Glob,
    Form::GlobRoot,
    Form::Path,
    Form::SuperGlob,
    Form::SuperPath,
    Form::Child,
    Form::ChildUse,
    Form::RootReExport,
    Form::UseRootReExport,
    Form::ReExport,
    Form::UseReExport,
];

#[derive(Debug, Clone)]
struct Link {
    callee: Index,
    form: Form,
    /// The module `k` of [`Form::ReExport`].
    via: Index,
}

#[derive(Debug, Clone)]
struct Module {
    /// lib.rs, or an earlier module.
    parent: Index,
    /// `m/mod.rs`, not `m.rs`.
    mod_rs: bool,
}

#[derive(Debug, Clone)]
struct Func {
    module: Index,
    /// `S::f()`, not `f()`.
    method: bool,
    calls: Vec<Link>,
}

#[derive(Debug, Clone)]
struct Test {
    /// In `mod tests` of a module, or in `tests/`.
    inline: Option<Index>,
    /// Calls are arguments of `assert_eq!`.
    in_macro: bool,
    calls: Vec<Link>,
}

/// What proptest generates and shrinks.
#[derive(Debug, Clone)]
struct Plan {
    /// The package is in `app/`, not at the root.
    nested: bool,
    modules: Vec<Module>,
    funcs: Vec<Func>,
    tests: Vec<Test>,
}

fn plan() -> impl Strategy<Value = Plan> {
    let link = || {
        let form = prop::sample::select(&FORMS[..]);
        (any::<Index>(), form, any::<Index>()).prop_map(|(callee, form, via)| Link {
            callee,
            form,
            via,
        })
    };
    let module = (any::<Index>(), any::<bool>());
    let func = (
        any::<Index>(),
        prop::bool::weighted(0.3),
        prop::collection::vec(link(), 0..3),
    );
    let test = (
        prop::option::of(any::<Index>()),
        any::<bool>(),
        prop::collection::vec(link(), 1..3),
    );
    (
        any::<bool>(),
        prop::collection::vec(
            module.prop_map(|(parent, mod_rs)| Module { parent, mod_rs }),
            3..=8,
        ),
        prop::collection::vec(
            func.prop_map(|(module, method, calls)| Func {
                module,
                method,
                calls,
            }),
            4..14,
        ),
        prop::collection::vec(
            test.prop_map(|(inline, in_macro, calls)| Test {
                inline,
                in_macro,
                calls,
            }),
            2..=5,
        ),
    )
        .prop_map(|(nested, modules, funcs, tests)| Plan {
            nested,
            modules,
            funcs,
            tests,
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Caller {
    Func(usize),
    Test(usize),
}

/// One call. `form` is `None` inside a file.
#[derive(Debug, Clone)]
struct Edge {
    from: Caller,
    to: usize,
    form: Option<Form>,
}

/// How to render one function.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    None,
    Edit,
    /// Only the function goes; callers and `use`s keep the name.
    Delete,
}

/// The `use` lines of one scope: a file, or a `mod tests`.
#[derive(Default)]
struct Scope {
    uses: Vec<String>,
    bound: BTreeSet<String>,
}

impl Scope {
    /// Add `line`, which binds `name`, unless the scope binds it already.
    /// A name always stands for one item, so that is the same binding.
    fn bind(&mut self, name: &str, line: String) {
        if self.bound.insert(name.to_string()) {
            self.uses.push(line);
        }
    }

    fn glob(&mut self, path: &str) {
        self.bind(&format!("{path}::*"), format!("use {path}::*;"));
    }
}

/// Where a call is written.
struct Site<'a> {
    from: Caller,
    /// The module path of the file; `None` in `tests/`.
    module: Option<&'a [String]>,
    /// Inside `mod tests { .. }`.
    in_tests: bool,
    /// Its functions number below this.
    limit: usize,
}

#[derive(Debug)]
struct Generated {
    plan: Plan,
    /// Per module: `["m0", "m3"]` for `crate::m0::m3`, and its file.
    paths: Vec<Vec<String>>,
    files: Vec<String>,
    /// Per function: its module.
    home: Vec<usize>,
    /// Per test: its file.
    tests: Vec<String>,
    edges: Vec<Edge>,
}

/// The file of the crate that is not connected to `my_app`.
const OTHER: &str = "other/src/m0.rs";
const OTHER_TESTS: [&str; 2] = [OTHER, "other/tests/o.rs"];

impl Generated {
    fn new(plan: Plan) -> Self {
        let root = if plan.nested { "app/" } else { "" };
        let mut paths: Vec<Vec<String>> = Vec::new();
        let mut files = Vec::new();
        // Per module: the directory of its children.
        let mut dirs: Vec<String> = Vec::new();
        for (i, m) in plan.modules.iter().enumerate() {
            let (mut path, dir) = match m.parent.index(i + 1) {
                0 => (Vec::new(), format!("{root}src")),
                p => (paths[p - 1].clone(), dirs[p - 1].clone()),
            };
            path.push(format!("m{i}"));
            paths.push(path);
            dirs.push(format!("{dir}/m{i}"));
            files.push(match m.mod_rs {
                true => format!("{dir}/m{i}/mod.rs"),
                false => format!("{dir}/m{i}.rs"),
            });
        }
        let home = plan
            .funcs
            .iter()
            .map(|f| f.module.index(plan.modules.len()))
            .collect();
        let tests = plan
            .tests
            .iter()
            .enumerate()
            .map(|(i, t)| match t.inline {
                Some(m) => files[m.index(files.len())].clone(),
                None => format!("{root}tests/t{i}.rs"),
            })
            .collect();
        let mut repo = Generated {
            plan,
            paths,
            files,
            home,
            tests,
            edges: Vec::new(),
        };
        repo.edges = repo.render(0, Change::None).1;
        repo
    }

    fn root(&self) -> &str {
        if self.plan.nested {
            "app/"
        } else {
            ""
        }
    }

    fn path(&self, func: usize) -> &str {
        &self.files[self.home[func]]
    }

    /// The name the map knows `func` by.
    fn entity(&self, func: usize) -> String {
        match self.plan.funcs[func].method {
            true => format!("S{func}.f{func}"),
            false => format!("f{func}"),
        }
    }

    /// What a `use` of `func` names: the function, or its type.
    fn item(&self, func: usize) -> String {
        match self.plan.funcs[func].method {
            true => format!("S{func}"),
            false => format!("f{func}"),
        }
    }

    /// Another name for `item(func)`.
    fn alias(&self, func: usize, prefix: &str) -> String {
        match self.plan.funcs[func].method {
            true => format!("{}{func}", prefix.to_uppercase()),
            false => format!("{prefix}{func}"),
        }
    }

    /// A call of `func`, whose item `name` stands for.
    fn call_of(&self, func: usize, name: &str) -> String {
        match self.plan.funcs[func].method {
            true => format!("{name}::f{func}()"),
            false => format!("{name}()"),
        }
    }

    /// Write one call, adding what it needs to `scope`. `re_exports` maps
    /// a file to its `pub use` lines.
    fn call(
        &self,
        site: &Site,
        link: &Link,
        scope: &mut Scope,
        re_exports: &mut BTreeMap<String, BTreeSet<String>>,
        edges: &mut Vec<Edge>,
    ) -> String {
        let to = link.callee.index(site.limit);
        let home = self.home[to];
        let target = &self.paths[home];
        let module = target.last().unwrap();
        let item = self.item(to);
        let mut edge = |form| {
            edges.push(Edge {
                from: site.from,
                to,
                form,
            });
        };
        if site.module == Some(target) {
            edge(None);
            return self.call_of(to, &item);
        }
        let p = if site.module.is_some() {
            "crate"
        } else {
            "my_app"
        };
        let full = format!("{p}::{}", target.join("::"));
        let in_child = site.module.and_then(|m| target.strip_prefix(m));
        let in_parent = site
            .module
            .and_then(|m| target.strip_prefix(&m[..m.len() - 1]));
        // `mod m;` binds `m` in the file, so `use crate::m;` can't.
        let declared = |name: &String| {
            !site.in_tests && in_child.is_some_and(|rest| rest.first() == Some(name))
        };
        let form = match link.form {
            Form::UseParent if target.len() < 2 => Form::UseMod,
            form => form,
        };
        let form = match form {
            Form::Child | Form::ChildUse if in_child.is_none() => Form::Path,
            Form::SuperGlob | Form::SuperPath if in_parent.is_none() => Form::Path,
            Form::UseMod if declared(module) => Form::Child,
            Form::UseParent if declared(&target[0]) => Form::Child,
            Form::UseThenUse if declared(module) => Form::ChildUse,
            Form::UseSelf if declared(module) || scope.bound.contains(module) => Form::UseAs,
            form => form,
        };
        edge(Some(form));
        // `m::f`, below the module `rest` starts from.
        let below = |rest: &[String]| {
            let mut segs = rest.to_vec();
            segs.push(item.clone());
            segs.join("::")
        };
        let supers = if site.in_tests {
            "super::super"
        } else {
            "super"
        };
        let g = self.alias(to, "g");
        let name = match form {
            Form::Use => {
                scope.bind(&item, format!("use {full}::{item};"));
                item
            }
            Form::UseAs => {
                scope.bind(&g, format!("use {full}::{item} as {g};"));
                g
            }
            Form::UseSelf => {
                // `g` may be bound already; `m` is not.
                let h = self.alias(to, "h");
                scope.bound.insert(module.clone());
                scope.bind(&h, format!("use {full}::{{self, {item} as {h}}};"));
                h
            }
            Form::UseMod => {
                scope.bind(module, format!("use {full};"));
                format!("{module}::{item}")
            }
            Form::UseThenUse => {
                let u = self.alias(to, "u");
                scope.bind(module, format!("use {full};"));
                scope.bind(&u, format!("use {module}::{item} as {u};"));
                u
            }
            Form::UseModAs => {
                scope.bind(&format!("n{home}"), format!("use {full} as n{home};"));
                format!("n{home}::{item}")
            }
            Form::UseParent => {
                scope.bind(&target[0], format!("use {p}::{};", target[0]));
                below(target)
            }
            Form::Glob => {
                scope.glob(&full);
                item
            }
            Form::GlobRoot => {
                scope.glob(p);
                below(target)
            }
            Form::Path => format!("{full}::{item}"),
            Form::SuperGlob => {
                scope.glob(supers);
                below(in_parent.unwrap())
            }
            Form::SuperPath => format!("{supers}::{}", below(in_parent.unwrap())),
            Form::Child => below(in_child.unwrap()),
            Form::ChildUse => {
                let c = self.alias(to, "c");
                let path = below(in_child.unwrap());
                scope.bind(&c, format!("use {path} as {c};"));
                c
            }
            Form::RootReExport | Form::UseRootReExport => {
                let r = self.alias(to, "r");
                re_exports
                    .entry(format!("{}src/lib.rs", self.root()))
                    .or_default()
                    .insert(format!("pub use {} as {r};", below(target)));
                if form == Form::RootReExport {
                    format!("{p}::{r}")
                } else {
                    let v = self.alias(to, "v");
                    scope.bind(&v, format!("use {p}::{r} as {v};"));
                    v
                }
            }
            Form::ReExport | Form::UseReExport => {
                let q = self.alias(to, "q");
                let k = link.via.index(self.files.len());
                re_exports
                    .entry(self.files[k].clone())
                    .or_default()
                    .insert(format!("pub use crate::{} as {q};", below(target)));
                let path = format!("{p}::{}::{q}", self.paths[k].join("::"));
                if form == Form::ReExport {
                    path
                } else {
                    let w = self.alias(to, "w");
                    scope.bind(&w, format!("use {path} as {w};"));
                    w
                }
            }
        };
        self.call_of(to, &name)
    }

    fn declare(&self, func: usize, change: Change, calls: &[String]) -> String {
        let literal = match change {
            Change::Edit => func + 1000,
            _ => func,
        };
        let body = sum(&literal.to_string(), calls);
        let def = match change {
            Change::Delete => String::new(),
            _ => format!("pub fn f{func}() -> usize {{\n    {body}\n}}\n"),
        };
        match self.plan.funcs[func].method {
            true => format!("pub struct S{func};\nimpl S{func} {{\n{def}}}\n"),
            false => def,
        }
    }

    /// The whole repo with `change` applied to function `changed`, and its
    /// calls.
    fn render(&self, changed: usize, change: Change) -> (Tree, Vec<Edge>) {
        let mut edges = Vec::new();
        let mut re_exports = BTreeMap::new();
        let all = self.plan.funcs.len();
        let root = self.root();
        let mut tree = Tree::new();
        let children = |parent: &[String]| -> String {
            self.paths
                .iter()
                .filter(|p| p[..p.len() - 1] == *parent)
                .map(|p| format!("pub mod {};\n", p.last().unwrap()))
                .collect()
        };
        // One `#[test]` function.
        let test = |i: usize, site: &Site, scope: &mut Scope, re: &mut _, edges: &mut _| {
            let t = &self.plan.tests[i];
            let calls: Vec<String> = t
                .calls
                .iter()
                .map(|l| self.call(site, l, scope, re, edges))
                .collect();
            let body = match t.in_macro {
                true => format!("assert_eq!({}, 1);", sum("0", &calls)),
                false => format!("let é = {};\n    assert!(é > 0);", sum("0", &calls)),
            };
            format!("#[test]\nfn t{i}() {{\n    {body}\n}}\n")
        };

        for (m, file) in self.files.iter().enumerate() {
            let mut scope = Scope::default();
            let mut body = String::new();
            for i in (0..all).filter(|&i| self.home[i] == m) {
                let site = Site {
                    from: Caller::Func(i),
                    module: Some(&self.paths[m]),
                    in_tests: false,
                    limit: i,
                };
                let calls: Vec<String> = self.plan.funcs[i]
                    .calls
                    .iter()
                    .filter(|_| i > 0)
                    .map(|l| self.call(&site, l, &mut scope, &mut re_exports, &mut edges))
                    .collect();
                let change = if i == changed { change } else { Change::None };
                body += &self.declare(i, change, &calls);
            }
            let mut inner = Scope::default();
            inner.glob("super");
            let mut tests = String::new();
            for i in (0..self.tests.len()).filter(|&i| self.tests[i] == *file) {
                let site = Site {
                    from: Caller::Test(i),
                    module: Some(&self.paths[m]),
                    in_tests: true,
                    limit: all,
                };
                tests += &test(i, &site, &mut inner, &mut re_exports, &mut edges);
            }
            if !tests.is_empty() {
                let uses = inner.uses.join("\n");
                body += &format!("\n#[cfg(test)]\nmod tests {{\n{uses}\n\n{tests}}}\n");
            }
            let uses = lines(&scope.uses);
            tree.insert(
                file.clone(),
                format!("{uses}{}\n{body}", children(&self.paths[m])),
            );
        }
        for (i, file) in self.tests.iter().enumerate() {
            if self.plan.tests[i].inline.is_some() {
                continue;
            }
            let site = Site {
                from: Caller::Test(i),
                module: None,
                in_tests: false,
                limit: all,
            };
            let mut scope = Scope::default();
            let body = test(i, &site, &mut scope, &mut re_exports, &mut edges);
            tree.insert(file.clone(), format!("{}\n{body}", lines(&scope.uses)));
        }
        tree.insert(format!("{root}src/lib.rs"), children(&[]));
        for (file, uses) in &re_exports {
            let text = tree.get_mut(file).unwrap();
            text.insert_str(0, &lines(uses));
        }
        let package = |name| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
        tree.insert(format!("{root}Cargo.toml"), package("my-app"));
        self.other(&mut tree);
        tree.insert("other/Cargo.toml".into(), package("other"));
        (tree, edges)
    }

    /// The crate `other`: the same module, function and type names.
    fn other(&self, tree: &mut Tree) {
        let mut text: String = (0..self.plan.funcs.len())
            .map(|i| self.declare(i, Change::None, &[]))
            .collect();
        let call = self.call_of(0, &self.item(0));
        let test = format!("#[test]\nfn t0() {{\n    assert_eq!({call}, 0);\n}}\n");
        text += &format!("\n#[cfg(test)]\nmod tests {{\nuse super::*;\n\n{test}}}\n");
        tree.insert("other/src/lib.rs".into(), "pub mod m0;\n".into());
        tree.insert(OTHER.into(), text);
        tree.insert(
            OTHER_TESTS[1].into(),
            format!("use other::m0::{};\n\n{test}", self.item(0)),
        );
    }

    /// The callers whose calls lead to one of `funcs`, those included.
    fn reaching(&self, funcs: &[usize]) -> BTreeSet<Caller> {
        let mut seen: BTreeSet<Caller> = funcs.iter().map(|&f| Caller::Func(f)).collect();
        loop {
            let more: Vec<Caller> = self
                .edges
                .iter()
                .filter(|e| seen.contains(&Caller::Func(e.to)) && !seen.contains(&e.from))
                .map(|e| e.from)
                .collect();
            if more.is_empty() {
                return seen;
            }
            seen.extend(more);
        }
    }

    /// The test files that reach one of `funcs`.
    fn expected(&self, funcs: &[usize]) -> BTreeSet<&str> {
        self.reaching(funcs)
            .iter()
            .filter_map(|c| match c {
                Caller::Test(i) => Some(self.tests[*i].as_str()),
                Caller::Func(_) => None,
            })
            .collect()
    }

    /// Count the links on a path from `func` to a test in another file:
    /// the file of the change is always selected.
    fn count(&self, func: usize, counts: &Counts) {
        let users = self.reaching(&[func]);
        let elsewhere = |c: &Caller| match c {
            Caller::Func(f) => self.expected(&[*f]).iter().any(|t| *t != self.path(func)),
            Caller::Test(i) => self.tests[*i] != self.path(func),
        };
        for e in &self.edges {
            if !users.contains(&Caller::Func(e.to)) || !elsewhere(&e.from) {
                continue;
            }
            match e.form {
                Some(form) => counts.hit(format!("{form:?}")),
                None => counts.hit("same file"),
            }
            if self.plan.funcs[e.to].method {
                counts.hit("method");
            }
            if self.paths[self.home[e.to]].len() > 1 {
                counts.hit("nested module");
            }
            if let Caller::Test(i) = e.from {
                let t = &self.plan.tests[i];
                counts.hit(match t.inline {
                    Some(_) => "inline test",
                    None => "integration test",
                });
                counts.hit(if t.in_macro { "in a macro" } else { "bare" });
            }
        }
    }

    /// Every single-entity and whole-file change to `my_app`'s modules.
    fn changes(&self) -> Vec<ChangedEntity> {
        (0..self.plan.funcs.len())
            .map(|f| ChangedEntity::entity(self.path(f), self.entity(f)))
            .chain(self.files.iter().map(ChangedEntity::file))
            .collect()
    }
}

fn sum(first: &str, calls: &[String]) -> String {
    let mut terms = vec![first];
    terms.extend(calls.iter().map(String::as_str));
    terms.join(" + ")
}

fn lines<'a>(lines: impl IntoIterator<Item = &'a String>) -> String {
    lines.into_iter().map(|l| format!("{l}\n")).collect()
}

/// Every test in `expected` is selected and no path is unmapped.
fn covers(
    what: &str,
    selection: &Selection,
    expected: &BTreeSet<&str>,
    tree: &Tree,
) -> Result<(), TestCaseError> {
    let got: BTreeSet<&str> = selection.tests.iter().map(|t| t.path.as_str()).collect();
    prop_assert!(selection.unmapped.is_empty(), "{what}: {selection:?}");
    prop_assert!(
        expected.is_subset(&got),
        "{what}: missed {:?}\n{}",
        expected.difference(&got).collect::<Vec<_>>(),
        show(tree)
    );
    Ok(())
}

fn show(tree: &Tree) -> String {
    tree.iter()
        .filter(|(path, _)| !path.starts_with("other/"))
        .map(|(path, text)| format!("--- {path}\n{text}"))
        .collect()
}

#[test]
fn every_test_that_reaches_a_change_is_selected() {
    let counts = Counts::default();
    let strategy = (plan(), any::<Index>());
    TestRunner::new(config())
        .run(&strategy, |(plan, pick)| {
            let repo = Generated::new(plan);
            let changed = pick.index(repo.plan.funcs.len());
            let path = repo.path(changed);
            let expected = repo.expected(&[changed]);
            let (old, _) = repo.render(changed, Change::None);

            for change in [Change::Edit, Change::Delete] {
                let (new, _) = repo.render(changed, change);
                let map = Dir::new(&new).map();
                let changes = diff_entities(path, &old[path], &new[path]);
                let named = changes
                    .iter()
                    .any(|c| c.entity == Some(repo.entity(changed)));
                let whole = change == Change::Delete && changes == [ChangedEntity::file(path)];
                prop_assert!(named || whole, "{changes:?}");
                let what = format!("{change:?} {}", repo.entity(changed));
                covers(&what, &map.affected(&changes), &expected, &new)?;
                if expected.iter().any(|t| *t != path) {
                    let method = repo.plan.funcs[changed].method;
                    counts.hit(format!("{change:?} method: {method}"));
                }
                if change == Change::Delete {
                    continue;
                }

                let tests: BTreeSet<TestFile> = repo
                    .tests
                    .iter()
                    .map(String::as_str)
                    .chain(OTHER_TESTS)
                    .map(|path| TestFile {
                        path: path.to_string(),
                        framework: Framework::CargoTest,
                    })
                    .collect();
                prop_assert_eq!(map.tests(), tests.into_iter().collect::<Vec<_>>());

                let files: BTreeSet<&String> = repo.tests.iter().collect();
                for f in 0..repo.plan.funcs.len() {
                    let name = repo.entity(f);
                    let selection = map.affected(&[ChangedEntity::entity(repo.path(f), &name)]);
                    covers(&name, &selection, &repo.expected(&[f]), &new)?;
                    repo.count(f, &counts);
                    if !selection.tests.is_empty() && selection.tests.len() < files.len() {
                        counts.hit("some tests only");
                    }
                }
                for (m, file) in repo.files.iter().enumerate() {
                    let funcs: Vec<usize> = (0..repo.plan.funcs.len())
                        .filter(|&f| repo.home[f] == m)
                        .collect();
                    let expected = repo.expected(&funcs);
                    let selection = map.affected(&[ChangedEntity::file(file)]);
                    covers(file, &selection, &expected, &new)?;
                    if expected.iter().any(|t| t != file) {
                        counts.hit("whole file");
                    }
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(25, FORMS.map(|f| format!("{f:?}")));
    for change in [Change::Edit, Change::Delete] {
        counts.at_least(25, [true, false].map(|m| format!("{change:?} method: {m}")));
    }
    counts.at_least(
        250,
        [
            "same file",
            "method",
            "nested module",
            "inline test",
            "integration test",
            "bare",
            "in a macro",
            "whole file",
            "some tests only",
        ],
    );
}

#[test]
fn an_unconnected_crate_is_not_selected() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&plan(), |plan| {
            let repo = Generated::new(plan);
            let (tree, _) = repo.render(0, Change::None);
            let map = Dir::new(&tree).map();
            let in_other = |t: &TestFile| t.path.starts_with("other/");
            for change in repo.changes() {
                let selection = map.affected(std::slice::from_ref(&change));
                prop_assert!(
                    !selection.tests.iter().any(in_other),
                    "{change:?}: {selection:?}\n{}",
                    show(&tree)
                );
                if !selection.tests.is_empty() {
                    counts.hit("from my_app");
                }
            }
            for change in [
                ChangedEntity::entity(OTHER, repo.entity(0)),
                ChangedEntity::file(OTHER),
            ] {
                let selection = map.affected(std::slice::from_ref(&change));
                let got: Vec<&str> = selection.tests.iter().map(|t| t.path.as_str()).collect();
                prop_assert_eq!(got, OTHER_TESTS, "{:?}\n{}", change, show(&tree));
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(500, ["from my_app"]);
}

#[test]
fn write_order_does_not_matter() {
    let counts = Counts::default();
    let strategy = (plan(), prop::collection::vec(any::<u32>(), 32));
    TestRunner::new(config())
        .run(&strategy, |(plan, keys)| {
            let repo = Generated::new(plan);
            let (tree, _) = repo.render(0, Change::None);
            let mut order: Vec<_> = tree.iter().zip(&keys).collect();
            prop_assert_eq!(order.len(), tree.len());
            order.sort_by_key(|(_, key)| **key);
            if !order.windows(2).all(|w| w[0].0 < w[1].0) {
                counts.hit("another order");
            }
            let sorted = Dir::new(&tree).map();
            let shuffled = Dir::new(order.into_iter().map(|(file, _)| file)).map();
            prop_assert_eq!(sorted.tests(), shuffled.tests());
            for change in repo.changes() {
                let change = [change];
                prop_assert_eq!(sorted.affected(&change), shuffled.affected(&change));
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(200, ["another order"]);
}

#[derive(Debug, Clone)]
enum Damage {
    Truncate,
    Splice(Vec<&'static str>),
    NotUtf8,
}

const SOUP: [&str; 24] = [
    "use",
    "::",
    "{",
    "}",
    "(",
    ")",
    "*",
    "as",
    "self",
    "super",
    "crate",
    "mod",
    "pub",
    "impl",
    "m0",
    "S0",
    "#[path = \"",
    "#[cfg(test)]",
    "<",
    "r#",
    "/*",
    "é",
    "\0",
    ";\n",
];

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        Just(Damage::Truncate),
        prop::collection::vec(prop::sample::select(&SOUP[..]), 1..12).prop_map(Damage::Splice),
        Just(Damage::NotUtf8),
    ]
}

#[test]
fn broken_files_never_panic() {
    let counts = Counts::default();
    let strategy = (plan(), any::<Index>(), any::<Index>(), damage());
    TestRunner::new(config())
        .run(&strategy, |(plan, file, at, damage)| {
            let repo = Generated::new(plan);
            let (tree, _) = repo.render(0, Change::None);
            let path = file.get(&tree.keys().collect::<Vec<_>>()).to_string();
            let old = &tree[&path];
            let cuts: Vec<usize> = (0..=old.len())
                .filter(|&i| old.is_char_boundary(i))
                .collect();
            let (head, tail) = old.split_at(*at.get(&cuts));
            let new = match &damage {
                Damage::Truncate => head.as_bytes().to_vec(),
                Damage::Splice(soup) => [head, &soup.join(" "), tail].concat().into_bytes(),
                Damage::NotUtf8 => [head.as_bytes(), b"\xff\xfe", tail.as_bytes()].concat(),
            };
            let dir = Dir::new(&tree);
            dir.write(&path, &new);
            let map = dir.map();
            let new = String::from_utf8_lossy(&new);
            let mut changes = diff_entities(&path, old, &new);
            changes.extend(diff_entities(&path, &new, old));
            map.affected(&changes);
            for change in repo.changes() {
                map.affected(&[change]);
            }
            counts.hit(match damage {
                Damage::Truncate => "truncated",
                Damage::Splice(_) => "spliced",
                Damage::NotUtf8 => "not UTF-8",
            });
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(40, ["truncated", "spliced", "not UTF-8"]);
}

/// The tests a change to `entity` of the file at `path` selects.
fn select(files: &[(&str, &str)], path: &str, entity: &str) -> Vec<String> {
    let mut tree: Tree = files
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect();
    tree.insert("Cargo.toml".into(), "[package]\nname = \"my-app\"\n".into());
    let map = Dir::new(&tree).map();
    let selection = map.affected(&[ChangedEntity::entity(path, entity)]);
    selection.tests.into_iter().map(|t| t.path).collect()
}

/// `f` and `S` are used below; `b` never is.
const M: &str =
    "pub mod c;\npub fn f() {}\npub fn b() {}\npub struct S;\nimpl S {\n    pub fn new() {}\n}\n";
const C: &str = "pub fn f() {}\npub fn b() {}\n";

/// Bugs the property found: each test reaches the entity named first, and
/// not `b` of the same file.
#[test]
fn paths_through_types_globs_and_use_names_are_linked() {
    let (m, c) = ("src/m.rs", "src/m/c.rs");
    let cases = [
        // A path through a type, with no `use`.
        (m, "S.new", "fn t() { my_app::m::S::new(); }"),
        (
            m,
            "S.new",
            "fn t() { assert_eq!(my_app::m::S::new(), ()); }",
        ),
        (m, "S", "fn t() { <my_app::m::S as Default>::default(); }"),
        (m, "S", "fn t() { let v: Vec<my_app::m::S> = Vec::new(); }"),
        // A module a glob brings in.
        (m, "f", "use my_app::*;\nfn t() { m::f(); }"),
        (m, "f", "use my_app::*;\nuse m::f as g;\nfn t() { g(); }"),
        (c, "f", "use my_app::*;\nfn t() { m::c::f(); }"),
        // A path that starts at a name bound by `use`.
        (m, "f", "use my_app::m;\nuse m::f as g;\nfn t() { g(); }"),
        (
            m,
            "f",
            "use my_app::m as n;\nuse n::f as g;\nfn t() { g(); }",
        ),
        (c, "f", "use my_app::m;\nfn t() { m::c::f(); }"),
        (
            c,
            "f",
            "use my_app::m;\nuse m::c;\nuse c::f as g;\nfn t() { g(); }",
        ),
        (m, "f", "use my_app::m;\nuse m::*;\nfn t() { f(); }"),
        (c, "f", "use my_app::*;\nuse m::*;\nfn t() { c::f(); }"),
    ];
    for (path, entity, test) in cases {
        let test = test.replace("fn t()", "#[test]\nfn t()");
        let files = [
            ("src/lib.rs", "pub mod m;\n"),
            (m, M),
            (c, C),
            ("tests/t.rs", test.as_str()),
        ];
        assert_eq!(select(&files, path, entity), ["tests/t.rs"], "{test}");
        assert!(select(&files, path, "b").is_empty(), "b: {test}");
    }
}

/// A path that only might start at a glob's name selects nothing.
#[test]
fn paths_out_of_the_repo_do_not_widen_to_a_glob() {
    let lib = "pub mod m;\npub fn f() {}\n";
    for test in [
        "use my_app::*;\nuse std::mem;\n#[test]\nfn t() { mem::swap(); f(); }",
        "use my_app::*;\nuse serde::de;\n#[test]\nfn t() { de::from(); f(); }",
        "use my_app::*;\n#[test]\nfn t() { serde::Value::new(); f(); }",
    ] {
        let files = [("src/lib.rs", lib), ("src/m.rs", C), ("tests/t.rs", test)];
        assert_eq!(select(&files, "src/lib.rs", "f"), ["tests/t.rs"], "{test}");
        assert!(select(&files, "src/m.rs", "b").is_empty(), "{test}");
    }
}

/// Names bound to each other (no valid program) don't loop.
#[test]
fn cycles_of_use_names_end() {
    let test = "use my_app::m;\nuse m::m;\nuse x::y;\nuse y::x;\nuse x::*;\nuse y::*;
#[test]\nfn t() { m::f(); x::y::f(); }";
    let files = [
        ("src/lib.rs", "pub mod m;\n"),
        ("src/m.rs", C),
        ("tests/t.rs", test),
    ];
    assert_eq!(select(&files, "src/m.rs", "f"), ["tests/t.rs"]);
}
