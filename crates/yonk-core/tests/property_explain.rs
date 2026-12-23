//! `TestMap::explain` gives a real, shortest chain for every test a change
//! selects and nothing for the others, in generated TypeScript, Python and Go
//! repos of plain functions and plain imports.
//!
//! The oracle is the generated graph (`Graph`), built from the plan and never
//! from the map under test. Every name in a repo is unique: the map matches
//! names, so a shared one would add edges the generated graph does not have.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
use yonk_core::verify::{ChangedEntity, TestMap};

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

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(tree: &Tree) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-explain-{}-{n}", std::process::id());
        let dir = Dir(std::env::temp_dir().join(name));
        for (path, text) in tree {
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
    fn hit_if(&self, cond: bool, name: &'static str) {
        if cond {
            *self.0.borrow_mut().entry(name).or_default() += 1;
        }
    }

    fn at_least(&self, floors: &[(&str, usize)]) {
        let counts = self.0.borrow();
        for (name, floor) in floors {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= *floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

// ---- What proptest generates and shrinks. ----

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lang {
    Ts,
    Py,
    Go,
}

/// How a call reaches a function of another file. Go has only `Namespace`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    Named,
    Renamed,
    Namespace,
}

type Calls = Vec<(Index, Form)>;

#[derive(Debug, Clone)]
struct Plan {
    files: usize,
    /// Go packages; the package of source file `i` is `file_pkgs[i]`.
    pkgs: usize,
    file_pkgs: Vec<Index>,
    /// Each function's file and calls.
    funcs: Vec<(Index, Calls)>,
    /// Each test file's package, its test's calls, and those of the helper
    /// function the test calls, if it has one.
    tests: Vec<(Index, Calls, Option<Calls>)>,
}

fn calls() -> impl Strategy<Value = Calls> {
    let form = select(&[Form::Named, Form::Renamed, Form::Namespace][..]);
    prop::collection::vec((any::<Index>(), form), 0..=3)
}

fn plan() -> impl Strategy<Value = Plan> {
    let test = (any::<Index>(), calls(), prop::option::of(calls()));
    (
        2usize..=5,
        1usize..=3,
        prop::collection::vec(any::<Index>(), 5),
        prop::collection::vec((any::<Index>(), calls()), 2..=10),
        prop::collection::vec(test, 1..=4),
    )
        .prop_map(|(files, pkgs, file_pkgs, funcs, tests)| Plan {
            files,
            pkgs,
            file_pkgs,
            funcs,
            tests,
        })
}

// ---- The repo a plan stands for. ----

/// Path -> text.
type Tree = BTreeMap<String, String>;

/// A hop: a path, and an entity or `None` for the file's top-level code.
type Node = (String, Option<String>);

struct File {
    path: String,
    test: bool,
    pkg: usize,
}

/// A function, a helper of a test file, or a test.
struct Decl {
    file: usize,
    /// The name calls use; a test's is never called.
    name: String,
    /// The name the map knows it by.
    entity: String,
    is_test: bool,
    /// Declarations called, without repeats or itself.
    calls: Vec<(usize, Form)>,
}

struct Repo {
    lang: Lang,
    files: Vec<File>,
    /// The functions of the source files (`funcs` of them), then the rest.
    decls: Vec<Decl>,
    funcs: usize,
}

impl Repo {
    fn new(lang: Lang, plan: &Plan) -> Repo {
        let mut files: Vec<File> = (0..plan.files)
            .map(|i| {
                let pkg = plan.file_pkgs[i].index(plan.pkgs);
                let path = match lang {
                    Lang::Ts => format!("src/m{i}.ts"),
                    Lang::Py => format!("pkg/m{i}.py"),
                    Lang::Go => format!("p{pkg}/s{i}.go"),
                };
                File {
                    path,
                    test: false,
                    pkg,
                }
            })
            .collect();
        let homes: Vec<usize> = (plan.funcs.iter())
            .map(|(f, _)| f.index(plan.files))
            .collect();
        let home_pkgs: Vec<usize> = homes.iter().map(|&f| files[f].pkg).collect();
        // Go packages import only lower-numbered ones, so imports are acyclic.
        let resolve = |calls: &Calls, pkg: usize, me: Option<usize>| {
            let callable: Vec<usize> = (0..homes.len())
                .filter(|&n| lang != Lang::Go || home_pkgs[n] <= pkg)
                .collect();
            let mut out: Vec<(usize, Form)> = Vec::new();
            for (pick, form) in calls.iter().filter(|_| !callable.is_empty()) {
                let callee = *pick.get(&callable);
                if Some(callee) != me && out.iter().all(|&(c, _)| c != callee) {
                    out.push((callee, *form));
                }
            }
            out
        };
        let f = if lang == Lang::Go { "F" } else { "f" };
        let mut decls: Vec<Decl> = (plan.funcs.iter().enumerate())
            .map(|(n, (_, calls))| Decl {
                file: homes[n],
                name: format!("{f}{n}"),
                entity: format!("{f}{n}"),
                is_test: false,
                calls: resolve(calls, home_pkgs[n], Some(n)),
            })
            .collect();
        for (i, (pkg, calls, helper)) in plan.tests.iter().enumerate() {
            let pkg = pkg.index(plan.pkgs);
            let file = files.len();
            let (path, name, entity) = match lang {
                Lang::Ts => (
                    format!("tests/t{i}.test.ts"),
                    format!("t{i}"),
                    format!("test('t{i}')"),
                ),
                Lang::Py => (
                    format!("tests/test_t{i}.py"),
                    format!("test_t{i}"),
                    format!("test_t{i}"),
                ),
                Lang::Go => (
                    format!("p{pkg}/t{i}_test.go"),
                    format!("TestX{i}"),
                    format!("TestX{i}"),
                ),
            };
            files.push(File {
                path,
                test: true,
                pkg,
            });
            let mut calls = resolve(calls, pkg, None);
            if let Some(helper) = helper {
                calls.push((decls.len(), Form::Named));
                decls.push(Decl {
                    file,
                    name: format!("h{i}"),
                    entity: format!("h{i}"),
                    is_test: false,
                    calls: resolve(helper, pkg, None),
                });
            }
            decls.push(Decl {
                file,
                name,
                entity,
                is_test: true,
                calls,
            });
        }
        Repo {
            lang,
            files,
            decls,
            funcs: plan.funcs.len(),
        }
    }

    /// Whether `from` sees the names of `to` without an import.
    fn same_unit(&self, from: usize, to: usize) -> bool {
        from == to || (self.lang == Lang::Go && self.files[from].pkg == self.files[to].pkg)
    }

    /// The declarations of `file` that are left without `gone`.
    fn decls_in(&self, file: usize, gone: Option<usize>) -> impl Iterator<Item = &Decl> {
        (self.decls.iter().enumerate())
            .filter(move |&(n, d)| d.file == file && Some(n) != gone)
            .map(|(_, d)| d)
    }

    /// The repo's text, without the definition of `gone` (its callers stay).
    fn render(&self, gone: Option<usize>) -> Tree {
        let mut tree: Tree = (0..self.files.len())
            .map(|i| (self.files[i].path.clone(), self.render_file(i, gone)))
            .collect();
        match self.lang {
            Lang::Ts => None,
            Lang::Py => tree.insert("pkg/__init__.py".into(), String::new()),
            Lang::Go => tree.insert(
                "go.mod".into(),
                "module example.com/app\n\ngo 1.22\n".into(),
            ),
        };
        tree
    }

    fn render_file(&self, file: usize, gone: Option<usize>) -> String {
        let mut imports: BTreeSet<String> = BTreeSet::new();
        let mut body = String::new();
        for d in self.decls_in(file, gone) {
            let mut sum = "0".to_string();
            for &(callee, form) in &d.calls {
                let called = self.call(file, callee, form, &mut imports);
                write!(sum, " + {called}()").unwrap();
            }
            let name = &d.name;
            let export = if self.files[file].test { "" } else { "export " };
            match (self.lang, d.is_test) {
                (Lang::Ts, false) => {
                    writeln!(body, "{export}function {name}() {{ return {sum}; }}")
                }
                (Lang::Ts, true) => writeln!(body, "test('{name}', () => {{ return {sum}; }});"),
                (Lang::Py, false) => writeln!(body, "\n\ndef {name}():\n    return {sum}"),
                (Lang::Py, true) => writeln!(body, "\n\ndef {name}():\n    assert 0 == {sum}"),
                (Lang::Go, false) => writeln!(body, "\nfunc {name}() int {{ return {sum} }}"),
                (Lang::Go, true) => {
                    imports.insert("import \"testing\"".into());
                    writeln!(body, "\nfunc {name}(t *testing.T) {{ _ = {sum} }}")
                }
            }
            .unwrap();
        }
        let mut out = String::new();
        if self.lang == Lang::Go {
            writeln!(out, "package p{}\n", self.files[file].pkg).unwrap();
        }
        for line in imports {
            out.push_str(&line);
            out.push('\n');
        }
        out + &body
    }

    /// The expression that names `callee` in `file`, adding its import.
    fn call(
        &self,
        file: usize,
        callee: usize,
        form: Form,
        imports: &mut BTreeSet<String>,
    ) -> String {
        let to = self.decls[callee].file;
        let name = &self.decls[callee].name;
        if self.same_unit(file, to) {
            return name.clone();
        }
        let renamed = format!("r{file}_{callee}");
        let ns = match self.lang {
            Lang::Go => format!("n{file}_{}", self.files[to].pkg),
            _ => format!("n{file}_{to}"),
        };
        let dir = if self.files[file].test { "../src" } else { "." };
        let (line, used) = match (self.lang, form) {
            (Lang::Ts, Form::Named) => (
                format!("import {{ {name} }} from '{dir}/m{to}';"),
                name.clone(),
            ),
            (Lang::Ts, Form::Renamed) => (
                format!("import {{ {name} as {renamed} }} from '{dir}/m{to}';"),
                renamed,
            ),
            (Lang::Ts, Form::Namespace) => (
                format!("import * as {ns} from '{dir}/m{to}';"),
                format!("{ns}.{name}"),
            ),
            (Lang::Py, Form::Named) => (format!("from pkg.m{to} import {name}"), name.clone()),
            (Lang::Py, Form::Renamed) => (
                format!("from pkg.m{to} import {name} as {renamed}"),
                renamed,
            ),
            (Lang::Py, Form::Namespace) => {
                (format!("import pkg.m{to} as {ns}"), format!("{ns}.{name}"))
            }
            (Lang::Go, _) => (
                format!("import {ns} \"example.com/app/p{}\"", self.files[to].pkg),
                format!("{ns}.{name}"),
            ),
        };
        imports.insert(line);
        used
    }

    fn module(&self, file: usize) -> Node {
        (self.files[file].path.clone(), None)
    }

    fn node(&self, d: &Decl) -> Node {
        (self.files[d.file].path.clone(), Some(d.entity.clone()))
    }

    /// The paths of the test files, or of the others, sorted.
    fn paths(&self, test: bool) -> BTreeSet<String> {
        (self.files.iter().filter(|f| f.test == test))
            .map(|f| f.path.clone())
            .collect()
    }

    /// Every declaration and every file, changed.
    fn changes(&self) -> Vec<(ChangedEntity, Node)> {
        let decls = self.decls.iter().map(|d| {
            let path = &self.files[d.file].path;
            (ChangedEntity::entity(path, &d.entity), self.node(d))
        });
        let files = (0..self.files.len())
            .map(|i| (ChangedEntity::file(&self.files[i].path), self.module(i)));
        decls.chain(files).collect()
    }

    /// The deletion of function `f`, as `diff_entities` reports it.
    fn deletion(&self, f: usize) -> ChangedEntity {
        let d = &self.decls[f];
        let path = &self.files[d.file].path;
        match self.lang {
            Lang::Go => ChangedEntity::entity(path, &d.entity),
            _ => ChangedEntity::removed_plain_def(path, &d.entity),
        }
    }

    /// The edges of the repo without the definition of `gone`.
    fn graph(&self, gone: Option<usize>) -> Graph {
        let mut g = Graph::default();
        for (i, file) in self.files.iter().enumerate() {
            for d in self.decls_in(i, gone) {
                // Running a declaration loads its file.
                g.edge(self.module(i), self.node(d));
                for &(callee, _) in &d.calls {
                    let callee = &self.decls[callee];
                    g.edge(self.node(callee), self.node(d));
                    if self.same_unit(i, callee.file) {
                        continue;
                    }
                    // Loading a file loads what it imports: a file, or every
                    // non-test file of a Go package.
                    for (t, target) in self.files.iter().enumerate() {
                        let imported = match self.lang {
                            Lang::Go => !target.test && target.pkg == self.files[callee.file].pkg,
                            _ => t == callee.file,
                        };
                        if imported {
                            g.edge(self.module(t), self.module(i));
                        }
                    }
                }
            }
            // The files of a Go package are compiled together, its tests
            // only into the test binary.
            for (t, other) in self.files.iter().enumerate() {
                if t != i && self.same_unit(i, t) && (file.test || !other.test) {
                    g.edge(self.module(t), self.module(i));
                }
            }
        }
        g
    }
}

/// The generated graph: each node's direct dependents, and the reverse.
#[derive(Default)]
struct Graph {
    users: BTreeMap<Node, BTreeSet<Node>>,
    deps: BTreeMap<Node, BTreeSet<Node>>,
}

impl Graph {
    fn edge(&mut self, dep: Node, user: Node) {
        self.deps
            .entry(user.clone())
            .or_default()
            .insert(dep.clone());
        self.users.entry(dep).or_default().insert(user);
    }

    fn has(&self, dep: &Node, user: &Node) -> bool {
        self.users.get(dep).is_some_and(|u| u.contains(user))
    }

    /// How many hops each node is from the closest node of file `test`.
    fn distances(&self, test: &str) -> BTreeMap<Node, usize> {
        let ends = self.deps.keys().chain(self.users.keys());
        let mut dist: BTreeMap<Node, usize> = ends
            .filter(|n| n.0 == test)
            .map(|n| (n.clone(), 0))
            .collect();
        let mut queue: VecDeque<Node> = dist.keys().cloned().collect();
        while let Some(n) = queue.pop_front() {
            let next = dist[&n] + 1;
            for dep in self.deps.get(&n).into_iter().flatten() {
                if !dist.contains_key(dep) {
                    dist.insert(dep.clone(), next);
                    queue.push_back(dep.clone());
                }
            }
        }
        dist
    }
}

/// The shortest chain from `start` to a node at distance 0, the smallest hop
/// by hop, and whether another one is as short.
fn expected(
    graph: &Graph,
    dist: &BTreeMap<Node, usize>,
    start: &Node,
) -> Option<(Vec<Node>, bool)> {
    let mut left = *dist.get(start)?;
    let mut chain = vec![start.clone()];
    let mut tied = false;
    while left > 0 {
        left -= 1;
        let mut closer = graph.users[chain.last()?]
            .iter()
            .filter(|n| dist.get(n) == Some(&left));
        chain.push(closer.next()?.clone());
        tied |= closer.next().is_some();
    }
    Some((chain, tied))
}

// ---- The checks. ----

/// Each explained test and its chain, in the order `explain_all` gives them.
type Chains = Vec<(String, Vec<Node>)>;

fn explain_all(map: &TestMap, change: &ChangedEntity) -> Chains {
    map.explain_all(change)
        .into_iter()
        .map(|e| {
            let hops = e.hops.iter().map(|h| (h.path.clone(), h.entity.clone()));
            (e.test.path, hops.collect())
        })
        .collect()
}

/// What holds for any input: the explained tests are the affected ones,
/// `explain` agrees with `explain_all` for every file, a repeated call gives
/// the same chains, and each chain leads from the change to its test.
fn consistent(
    map: &TestMap,
    change: &ChangedEntity,
    repo: &Repo,
    ctx: &str,
) -> Result<Chains, TestCaseError> {
    let all = explain_all(map, change);
    let affected = map.affected(std::slice::from_ref(change));
    prop_assert!(
        affected.unmapped.is_empty(),
        "{:?} unmapped\n{}",
        change,
        ctx
    );
    let selected: Vec<&String> = affected.tests.iter().map(|t| &t.path).collect();
    let explained: Vec<&String> = all.iter().map(|(t, _)| t).collect();
    prop_assert_eq!(explained, selected, "{:?}\n{}", change, ctx);
    prop_assert_eq!(&explain_all(map, change), &all, "{:?}\n{}", change, ctx);
    for file in &repo.files {
        let one = map.explain(change, &file.path).map(|hops| {
            let hops = hops.iter().map(|h| (h.path.clone(), h.entity.clone()));
            hops.collect::<Vec<Node>>()
        });
        let want = all.iter().find(|(t, _)| *t == file.path).map(|(_, c)| c);
        prop_assert_eq!(one.as_ref(), want, "{:?} {}\n{}", change, file.path, ctx);
    }
    for (test, chain) in &all {
        let ends = (chain.first().map(|n| &n.0), chain.last().map(|n| &n.0));
        let want = (Some(&change.path), Some(test));
        prop_assert_eq!(ends, want, "{:?}: {:?}\n{}", change, chain, ctx);
        let distinct: BTreeSet<&Node> = chain.iter().collect();
        prop_assert_eq!(distinct.len(), chain.len(), "{:?}\n{}", chain, ctx);
    }
    Ok(all)
}

/// Each adjacent pair of `chain` is an edge of the generated graph.
fn real_hops(graph: &Graph, chain: &[Node], ctx: &str) -> Result<(), TestCaseError> {
    for pair in chain.windows(2) {
        let real = graph.has(&pair[0], &pair[1]);
        prop_assert!(real, "no edge {:?} in {:?}\n{}", pair, chain, ctx);
    }
    Ok(())
}

fn show(tree: &Tree) -> String {
    tree.iter().fold(String::new(), |mut out, (path, text)| {
        let _ = write!(out, "--- {path}\n{text}");
        out
    })
}

fn check_edits(repo: &Repo, counts: &Counts) -> Result<(), TestCaseError> {
    let tree = repo.render(None);
    let ctx = show(&tree);
    let dir = Dir::new(&tree);
    let (map, again) = (dir.map(), dir.map());
    let graph = repo.graph(None);
    let tests = repo.paths(true);
    let found: BTreeSet<String> = map.tests().into_iter().map(|t| t.path).collect();
    prop_assert_eq!(&found, &tests, "{}", ctx);
    let dists: BTreeMap<&String, _> = tests.iter().map(|t| (t, graph.distances(t))).collect();
    for (change, start) in repo.changes() {
        let all = consistent(&map, &change, repo, &ctx)?;
        prop_assert_eq!(&explain_all(&again, &change), &all, "{:?}\n{}", change, ctx);
        let mut chains: BTreeMap<&String, &Vec<Node>> = all.iter().map(|(t, c)| (t, c)).collect();
        for (test, dist) in &dists {
            let want = expected(&graph, dist, &start);
            let got = chains.remove(test);
            let (Some(chain), Some((want, tied))) = (got, &want) else {
                prop_assert_eq!(
                    got,
                    want.as_ref().map(|w| &w.0),
                    "{:?} -> {}\n{}",
                    change,
                    test,
                    ctx
                );
                counts.hit_if(true, "test not selected");
                continue;
            };
            prop_assert_eq!(chain.first(), Some(&start), "{:?}\n{}", chain, ctx);
            real_hops(&graph, chain, &ctx)?;
            prop_assert_eq!(
                chain.len(),
                want.len(),
                "{:?}, not {:?}\n{}",
                chain,
                want,
                ctx
            );
            prop_assert_eq!(chain, want, "wrong tie-break\n{}", ctx);
            counts.hit_if(true, "chain");
            counts.hit_if(start.0 == **test, "change in the test file");
            counts.hit_if(chain.len() >= 3, "3 hops or more");
            counts.hit_if(*tied, "tie");
            counts.hit_if(chain[1..].iter().any(|n| n.1.is_none()), "through a module");
        }
    }
    Ok(())
}

fn check_deletion(repo: &Repo, f: usize, counts: &Counts) -> Result<(), TestCaseError> {
    let tree = repo.render(Some(f));
    let ctx = show(&tree);
    let dir = Dir::new(&tree);
    let map = dir.map();
    let graph = repo.graph(Some(f));
    let change = repo.deletion(f);
    let start = repo.node(&repo.decls[f]);
    let all = consistent(&map, &change, repo, &ctx)?;
    let chains: BTreeMap<&String, &Vec<Node>> = all.iter().map(|(t, c)| (t, c)).collect();
    let callers: BTreeSet<&String> = (graph.users.get(&start).into_iter().flatten())
        .map(|n| &n.0)
        .collect();
    for test in &repo.paths(true) {
        let dist = graph.distances(test);
        let want = expected(&graph, &dist, &start).map(|w| w.0);
        let Some(&chain) = chains.get(test) else {
            prop_assert_eq!(None, want, "{:?} -> {}\n{}", change, test, ctx);
            counts.hit_if(true, "test not selected");
            continue;
        };
        prop_assert_eq!(chain.first(), Some(&start), "{:?}\n{}", chain, ctx);
        counts.hit_if(true, "chain");
        counts.hit_if(chain.len() >= 3, "3 hops or more");
        if repo.lang == Lang::Go {
            prop_assert_eq!(Some(chain), want.as_ref(), "{:?}\n{}", change, ctx);
            continue;
        }
        // The walk may also start from other code of a file that calls `f`:
        // its import of `f` breaks too. From there it is the shortest chain.
        prop_assert!(chain.len() >= 2, "{:?}\n{}", chain, ctx);
        prop_assert!(callers.contains(&chain[1].0), "{:?}\n{}", chain, ctx);
        real_hops(&graph, &chain[1..], &ctx)?;
        let tail = expected(&graph, &dist, &chain[1]).map(|w| w.0);
        prop_assert_eq!(Some(&chain[1..]), tail.as_deref(), "{:?}\n{}", change, ctx);
        // A caller is at most one hop (its file's import) away.
        if let Some(want) = want {
            prop_assert!(
                chain.len() <= want.len() + 1,
                "{:?}, {:?}\n{}",
                chain,
                want,
                ctx
            );
        }
    }
    Ok(())
}

fn edits(lang: Lang, floors: &[(&str, usize)]) {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&plan(), |plan| {
            check_edits(&Repo::new(lang, &plan), &counts)
        })
        .unwrap_or_else(|e| panic!("{lang:?}: {e}"));
    counts.at_least(floors);
}

fn deletions(lang: Lang, floors: &[(&str, usize)]) {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&(plan(), any::<Index>()), |(plan, f)| {
            let repo = Repo::new(lang, &plan);
            check_deletion(&repo, f.index(repo.funcs), &counts)
        })
        .unwrap_or_else(|e| panic!("{lang:?}: {e}"));
    counts.at_least(floors);
}

// About half of what 256 cases give, for the language with the fewest.
const EDITS: &[(&str, usize)] = &[
    ("chain", 2600),
    ("test not selected", 2400),
    ("change in the test file", 800),
    ("3 hops or more", 480),
    ("tie", 150),
    ("through a module", 650),
];
const DELETIONS: &[(&str, usize)] = &[
    ("chain", 140),
    ("test not selected", 110),
    ("3 hops or more", 55),
];

#[test]
fn typescript_chains_are_real_and_shortest() {
    edits(Lang::Ts, EDITS);
}

#[test]
fn python_chains_are_real_and_shortest() {
    edits(Lang::Py, EDITS);
}

#[test]
fn go_chains_are_real_and_shortest() {
    edits(Lang::Go, EDITS);
}

#[test]
fn typescript_deletions_are_explained() {
    deletions(Lang::Ts, DELETIONS);
}

#[test]
fn python_deletions_are_explained() {
    deletions(Lang::Py, DELETIONS);
}

#[test]
fn go_deletions_are_explained() {
    deletions(Lang::Go, DELETIONS);
}

// ---- Broken input. ----

#[derive(Debug, Clone)]
enum Damage {
    Truncate,
    Splice(Vec<&'static str>),
    NotUtf8,
}

/// Joined with spaces and put anywhere in a file.
const JUNK: &[&str] = &[
    "é", "\0", "\"", "'", "`", "{", "}", "(", ")", "\n", "=>", ":=", ":", "f0", "F0", "import",
    "from", "export", "def", "func", "function", "return", "*", "//", "/*", "#",
];

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        Just(Damage::Truncate),
        prop::collection::vec(select(JUNK), 1..6).prop_map(Damage::Splice),
        Just(Damage::NotUtf8),
    ]
}

/// No oracle here: what damaged text means is up to the map, but `explain`
/// must not panic and must still agree with `affected`.
#[test]
fn broken_files_are_explained_like_affected() {
    let counts = Counts::default();
    let lang = select(&[Lang::Ts, Lang::Py, Lang::Go][..]);
    let input = (lang, plan(), any::<[Index; 3]>(), damage());
    TestRunner::new(config())
        .run(&input, |(lang, plan, [file, at, gone], damage)| {
            let repo = Repo::new(lang, &plan);
            let gone = gone.index(repo.funcs);
            let path = &repo.files[file.index(repo.files.len())].path;
            for removed in [None, Some(gone)] {
                let mut tree = repo.render(removed);
                let text = tree[path].clone();
                let mut at = at.index(text.len() + 1);
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                let (head, tail) = text.split_at(at);
                let bytes = match &damage {
                    Damage::Truncate => head.as_bytes().to_vec(),
                    Damage::Splice(junk) => [head, &junk.join(" "), tail].concat().into_bytes(),
                    Damage::NotUtf8 => [head.as_bytes(), b"\xff\xfe", tail.as_bytes()].concat(),
                };
                tree.insert(path.clone(), String::from_utf8_lossy(&bytes).into_owned());
                let ctx = format!("{damage:?} in {path}\n{}", show(&tree));
                let dir = Dir::new(&tree);
                dir.write(path, &bytes);
                let map = dir.map();
                let changes = match removed {
                    None => repo.changes().into_iter().map(|c| c.0).collect(),
                    Some(f) => vec![repo.deletion(f)],
                };
                for change in changes {
                    let all = consistent(&map, &change, &repo, &ctx)?;
                    let chain = !all.is_empty();
                    counts.hit_if(chain && removed.is_some(), "deletion with a chain");
                    let kind = match damage {
                        Damage::Truncate => "truncated",
                        Damage::Splice(_) => "spliced",
                        Damage::NotUtf8 => "not UTF-8",
                    };
                    counts.hit_if(chain, kind);
                    let lang = match lang {
                        Lang::Ts => "TypeScript",
                        Lang::Py => "Python",
                        Lang::Go => "Go",
                    };
                    counts.hit_if(chain, lang);
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(&[
        ("truncated", 500),
        ("spliced", 600),
        ("not UTF-8", 550),
        ("TypeScript", 550),
        ("Python", 550),
        ("Go", 550),
        ("deletion with a chain", 110),
    ]);
}
