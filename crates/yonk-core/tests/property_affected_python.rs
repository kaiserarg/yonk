//! `TestMap::affected` never misses a test in a generated Python repo: a
//! pytest file whose calls and fixtures lead to the changed function is
//! always selected. The oracle is the generated graph; no Python runs. Extra
//! tests are allowed, except for a function in a file no test loads.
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

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(tree: &Tree) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-affected-py-{}-{n}", std::process::id());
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

    /// Keep the directory while using the map: a deletion re-reads the files.
    fn map(&self) -> TestMap {
        TestMap::build(self, None).unwrap()
    }

    /// In a dot-directory, which the map never walks.
    fn cache(&self) -> PathBuf {
        self.join(".cache/testmap.json")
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

/// How a function is declared.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Decl {
    Def,
    /// `@lru_cache(maxsize=None)`, known to run no code on import.
    Cached,
    /// `f = lambda: ...`; `Def` when the body needs statements.
    Lambda,
    /// `@deco`, a function of the same file: the file runs code on import.
    Deco,
}
const DECLS: [Decl; 4] = [Decl::Def, Decl::Cached, Decl::Lambda, Decl::Deco];

/// How a call reaches a function of another file. A form that can't be
/// written where the call is becomes the nearest one that can.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    /// `from pkg.m1 import f1`
    Name,
    /// `from pkg.m1 import f1 as l`
    Renamed,
    /// `import pkg.m1`, `pkg.m1.f1()`
    Dotted,
    /// `import pkg.m1 as l`, `l.f1()`
    ModuleAs,
    /// `from pkg import m1`, `m1.f1()`
    FromModule,
    /// `from ..m1 import f1`
    RelativeName,
    /// `from .. import m1`, `m1.f1()`
    RelativeModule,
    /// `from pkg.m1 import *`
    Star,
    /// `getattr(l, "f1")()`, next to `l.f4()` when the file has an `f4`.
    Getattr,
    /// `getattr(pkg.m1, "f1")()`, next to `pkg.m1.f4()` too.
    GetattrDotted,
    /// `getattr(l, "f" + "1")()`, next to `l.f4()` too.
    Computed,
    /// `getattr(pkg.m1, "f" + "1")()`, next to `pkg.m1.f4()` too.
    ComputedDotted,
}
const FORMS: [Form; 12] = [
    Form::Name,
    Form::Renamed,
    Form::Dotted,
    Form::ModuleAs,
    Form::FromModule,
    Form::RelativeName,
    Form::RelativeModule,
    Form::Star,
    Form::Getattr,
    Form::GetattrDotted,
    Form::Computed,
    Form::ComputedDotted,
];

/// The module a call names.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Route {
    Direct,
    /// The `__init__.py` of the file's own package.
    Init,
    /// `pkg/__init__.py`, which imports from `pkg/sub/__init__.py`.
    Chain,
    /// `api/__init__.py`, which names the functions of every file.
    Api,
    /// `star/__init__.py`: `import *` of every file.
    Star,
}
const ROUTES: [Route; 5] = [
    Route::Direct,
    Route::Init,
    Route::Chain,
    Route::Api,
    Route::Star,
];

#[derive(Debug, Clone)]
struct Link {
    callee: Index,
    form: Form,
    route: Route,
    /// Use the re-export `f1 as r1`, where the route has one.
    renamed: bool,
    /// Import inside the calling function, not at the top level.
    inner: bool,
}

#[derive(Debug, Clone)]
struct Func {
    file: Index,
    decl: Decl,
    calls: Vec<Link>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    /// `scope="module"`; may only request fixtures of that scope.
    Module,
    /// `autouse=True`: every test that sees it uses it, unnamed.
    Autouse,
    /// `name="fx1"` on `def _fx1`.
    Named,
}
const KINDS: [Kind; 4] = [Kind::Plain, Kind::Module, Kind::Autouse, Kind::Named];

/// How a test asks for a fixture. A fixture has no `usefixtures`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Request {
    Param,
    UseFixtures,
    GetValue,
}
const REQUESTS: [Request; 3] = [Request::Param, Request::UseFixtures, Request::GetValue];

#[derive(Debug, Clone)]
struct Fixture {
    /// In `tests/sub/conftest.py`, not `tests/conftest.py`.
    sub: bool,
    kind: Kind,
    requests: Vec<(Index, Request)>,
    calls: Vec<Link>,
}

#[derive(Debug, Clone)]
struct Test {
    /// `tests/sub/t1_test.py`, not `tests/test_t1.py`.
    sub: bool,
    /// Calls go through a function of the test file.
    helper: bool,
    requests: Vec<(Index, Request)>,
    calls: Vec<Link>,
}

/// What proptest generates and shrinks.
#[derive(Debug, Clone)]
struct Plan {
    /// Sources live under `src/`, not at the root.
    src: bool,
    files: usize,
    funcs: Vec<Func>,
    fixtures: Vec<Fixture>,
    tests: Vec<Test>,
    orphan: Decl,
}

fn link() -> impl Strategy<Value = Link> {
    (
        any::<Index>(),
        // Few calls can be relative, so ask for that more often.
        prop_oneof![
            2 => prop::sample::select(&FORMS[..]),
            1 => prop::sample::select(vec![Form::RelativeName, Form::RelativeModule]),
        ],
        prop_oneof![2 => Just(Route::Direct), 3 => prop::sample::select(&ROUTES[..])],
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(callee, form, route, renamed, inner)| Link {
            callee,
            form,
            route,
            renamed,
            inner,
        })
}

fn requests(max: usize) -> impl Strategy<Value = Vec<(Index, Request)>> {
    let request = (any::<Index>(), prop::sample::select(&REQUESTS[..]));
    prop::collection::vec(request, 0..=max)
}

fn plan() -> impl Strategy<Value = Plan> {
    let decl = || prop::sample::select(&DECLS[..]);
    let func = (any::<Index>(), decl(), prop::collection::vec(link(), 0..3))
        .prop_map(|(file, decl, calls)| Func { file, decl, calls });
    let fixture = (
        any::<bool>(),
        prop::sample::select(&KINDS[..]),
        requests(1),
        prop::collection::vec(link(), 0..2),
    )
        .prop_map(|(sub, kind, requests, calls)| Fixture {
            sub,
            kind,
            requests,
            calls,
        });
    let test = (
        any::<bool>(),
        any::<bool>(),
        requests(2),
        prop::collection::vec(link(), 1..3),
    )
        .prop_map(|(sub, helper, requests, calls)| Test {
            sub,
            helper,
            requests,
            calls,
        });
    (
        any::<bool>(),
        3usize..=8,
        prop::collection::vec(func, 4..14),
        prop::collection::vec(fixture, 0..5),
        prop::collection::vec(test, 2..=4),
        decl(),
    )
        .prop_map(|(src, files, funcs, fixtures, tests, orphan)| Plan {
            src,
            files,
            funcs,
            fixtures,
            tests,
            orphan,
        })
}

/// Path -> text.
type Tree = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Func(usize),
    Fixture(usize),
    Test(usize),
    /// The function of the file nothing imports.
    Orphan,
}

/// `from` calls or requests `to`.
#[derive(Debug, Clone)]
struct Edge {
    from: Node,
    to: Node,
    /// What to count when a test takes this edge.
    labels: Vec<String>,
    /// The `__init__.py` files the call goes through or loads.
    inits: Vec<String>,
}

/// How to render one node.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    None,
    Edit,
    /// Only the definition goes; everything that names it stays.
    Delete,
}

#[derive(Debug)]
struct Generated {
    plan: Plan,
    /// Per function: its file and declaration.
    file_of: Vec<usize>,
    decls: Vec<Decl>,
    edges: Vec<Edge>,
}

/// One file being rendered.
#[derive(Default)]
struct Out {
    /// Imports, at the top of the file.
    top: BTreeSet<String>,
    body: String,
    deco: bool,
}

/// A caller's body: imports, and called expressions.
#[derive(Default)]
struct Body {
    lines: Vec<String>,
    calls: Vec<String>,
}

/// The packages of file `file`, and of everything else, outermost first.
fn package(file: usize) -> &'static [&'static str] {
    [&[][..], &["pkg"], &["pkg", "sub"]][file % 3]
}

/// Module `to` as a relative import in a file of package `from` names it.
fn relative(from: &[&str], to: &[&str]) -> String {
    let common = from.iter().zip(to).take_while(|(a, b)| a == b).count();
    let dots = ".".repeat(from.len() - common + 1);
    dots + &to[common..].join(".")
}

impl Generated {
    fn new(plan: Plan) -> Self {
        let files = plan.funcs.iter().map(|f| f.file.index(plan.files));
        let mut repo = Generated {
            file_of: files.collect(),
            decls: plan.funcs.iter().map(|f| f.decl).collect(),
            plan,
            edges: Vec::new(),
        };
        let (_, edges, decls) = repo.render(Node::Orphan, Change::None);
        repo.edges = edges;
        repo.decls = decls;
        repo
    }

    /// `path` under the source root.
    fn source(&self, path: &str) -> String {
        format!("{}{path}", if self.plan.src { "src/" } else { "" })
    }

    fn file_path(&self, file: usize) -> String {
        let dirs: String = package(file).iter().map(|p| format!("{p}/")).collect();
        self.source(&format!("{dirs}m{file}.py"))
    }

    fn init_path(&self, package: &[&str]) -> String {
        self.source(&format!("{}/__init__.py", package.join("/")))
    }

    fn conftest(sub: bool) -> &'static str {
        if sub {
            "tests/sub/conftest.py"
        } else {
            "tests/conftest.py"
        }
    }

    fn path(&self, node: Node) -> String {
        match node {
            Node::Func(f) => self.file_path(self.file_of[f]),
            Node::Fixture(x) => Self::conftest(self.plan.fixtures[x].sub).into(),
            Node::Test(t) if self.plan.tests[t].sub => format!("tests/sub/t{t}_test.py"),
            Node::Test(t) => format!("tests/test_t{t}.py"),
            Node::Orphan => self.source("orphan.py"),
        }
    }

    /// The name `node` is defined under.
    fn entity(&self, node: Node) -> String {
        match node {
            Node::Func(f) => format!("f{f}"),
            Node::Fixture(x) if self.plan.fixtures[x].kind == Kind::Named => format!("_fx{x}"),
            Node::Fixture(x) => format!("fx{x}"),
            Node::Test(t) => format!("test_case{t}"),
            Node::Orphan => "orphan".into(),
        }
    }

    fn funcs(&self) -> impl Iterator<Item = Node> {
        (0..self.plan.funcs.len()).map(Node::Func)
    }

    /// Everything that can change: the functions, then the fixtures.
    fn nodes(&self) -> Vec<Node> {
        let fixtures = (0..self.plan.fixtures.len()).map(Node::Fixture);
        self.funcs().chain(fixtures).collect()
    }

    fn defined_in(&self, path: &str) -> Vec<Node> {
        let mut nodes = self.nodes();
        nodes.retain(|&n| self.path(n) == path);
        nodes
    }

    /// Whether a source file may import `target` at its top level without
    /// an import cycle: a lower file, in a package that is already loading.
    fn may_load(&self, from: Node, target: usize) -> bool {
        match from {
            Node::Func(f) => {
                let own = self.file_of[f];
                target < own && target % 3 <= own % 3
            }
            Node::Orphan => target % 3 == 0,
            _ => true,
        }
    }

    /// Render one call from `from` to a function below `limit`.
    fn call(
        &self,
        from: Node,
        limit: usize,
        link: &Link,
        out: &mut Out,
        body: &mut Body,
        edges: &mut Vec<Edge>,
    ) {
        let to = link.callee.index(limit);
        let file = self.file_of[to];
        if self.path(from) == self.file_path(file) {
            body.calls.push(format!("f{to}()"));
            edges.push(Edge {
                from,
                to: Node::Func(to),
                labels: vec!["same file".into()],
                inits: Vec::new(),
            });
            return;
        }
        let route = match (link.route, file % 3) {
            (Route::Init | Route::Chain, 0) => Route::Api,
            (Route::Chain, 1) => Route::Init,
            (route, _) => route,
        };
        let own = format!("m{file}");
        let mut target: Vec<&str> = match route {
            Route::Direct | Route::Init => package(file).to_vec(),
            Route::Chain => vec!["pkg"],
            Route::Api => vec!["api"],
            Route::Star => vec!["star"],
        };
        let mut inits: Vec<String> = Vec::new();
        if route == Route::Direct {
            target.push(&own);
        } else {
            inits.push(self.init_path(&target));
        }
        if matches!(route, Route::Chain | Route::Api | Route::Star) {
            // That `__init__.py` imports from the file's own package.
            for end in 1..=package(file).len() {
                inits.push(self.init_path(&package(file)[..end]));
            }
        }
        let renamed = link.renamed && !matches!(route, Route::Direct | Route::Star);
        let exported = |f: usize| format!("{}{f}", if renamed { "r" } else { "f" });
        let name = exported(to);

        let top = !link.inner
            && match from {
                Node::Func(_) | Node::Orphan => route == Route::Direct && self.may_load(from, file),
                _ => true,
            };
        let package_of_caller = match from {
            Node::Func(f) => package(self.file_of[f]),
            _ => &[],
        };
        let near = !package_of_caller.is_empty() && target[0] == "pkg";
        let form = match link.form {
            Form::RelativeModule if near && target.len() == 1 => Form::RelativeName,
            Form::RelativeModule if !near => Form::FromModule,
            Form::RelativeName if !near => Form::Name,
            Form::Star if !top => Form::Name,
            form => form,
        };
        let form = match form {
            Form::FromModule if target.len() == 1 => Form::ModuleAs,
            form => form,
        };
        let relative_form = matches!(form, Form::RelativeName | Form::RelativeModule);
        if !relative_form {
            // Loading `pkg.sub.m2` runs both `__init__.py` files.
            for end in 1..target.len() {
                inits.push(self.init_path(&target[..end]));
            }
        }

        let id = match from {
            Node::Func(i) => format!("f{i}"),
            Node::Fixture(i) => format!("x{i}"),
            Node::Test(i) => format!("t{i}"),
            Node::Orphan => "o".into(),
        };
        let local = format!("l_{id}_{to}_{}", body.calls.len());
        let module = target.join(".");
        let (last, parents) = target.split_last().unwrap();
        let import = match form {
            Form::Name => format!("from {module} import {name}"),
            Form::Renamed => format!("from {module} import {name} as {local}"),
            Form::Dotted | Form::GetattrDotted | Form::ComputedDotted => format!("import {module}"),
            Form::ModuleAs | Form::Getattr | Form::Computed => {
                format!("import {module} as {local}")
            }
            Form::FromModule => format!("from {} import {last}", parents.join(".")),
            Form::RelativeName => {
                format!(
                    "from {} import {name}",
                    relative(package_of_caller, &target)
                )
            }
            Form::RelativeModule => {
                format!(
                    "from {} import {last}",
                    relative(package_of_caller, parents)
                )
            }
            Form::Star => format!("from {module} import *"),
        };
        if top {
            out.top.insert(import);
        } else {
            body.lines.push(import);
        }
        // The expression for the module, and the call.
        let object = match form {
            Form::Dotted | Form::GetattrDotted | Form::ComputedDotted => module.clone(),
            Form::FromModule | Form::RelativeModule => last.to_string(),
            _ => local.clone(),
        };
        body.calls.push(match form {
            Form::Name | Form::RelativeName | Form::Star => format!("{name}()"),
            Form::Renamed => format!("{local}()"),
            Form::Getattr | Form::GetattrDotted => format!("getattr({object}, \"{name}\")()"),
            Form::Computed | Form::ComputedDotted => {
                format!("getattr({object}, \"{}\" + \"{to}\")()", &name[..1])
            }
            _ => format!("{object}.{name}()"),
        });
        let mut labels = vec![format!("{form:?}"), format!("{route:?}")];
        if route != Route::Direct && matches!(form, Form::Computed | Form::ComputedDotted) {
            labels.push(format!("computed through {route:?}"));
        }
        if renamed {
            labels.push("re-exported under another name".into());
        }
        labels.push(
            if top {
                "import at the top"
            } else {
                "import inside"
            }
            .into(),
        );
        edges.push(Edge {
            from,
            to: Node::Func(to),
            labels,
            inits: inits.clone(),
        });
        if matches!(
            form,
            Form::Getattr | Form::GetattrDotted | Form::Computed | Form::ComputedDotted
        ) {
            if let Some(g) = (0..limit).find(|&g| g != to && self.file_of[g] == file) {
                body.calls.push(format!("{object}.{}()", exported(g)));
                edges.push(Edge {
                    from,
                    to: Node::Func(g),
                    labels: vec!["next to a getattr".into()],
                    inits,
                });
            }
        }
    }

    /// The fixtures `from` requests, of those in `visible`. Returns its
    /// parameters and its `usefixtures` names.
    fn request(
        &self,
        from: Node,
        visible: &[usize],
        requests: &[(Index, Request)],
        body: &mut Body,
        edges: &mut Vec<Edge>,
    ) -> (String, Vec<String>) {
        let mut params: BTreeSet<String> = BTreeSet::new();
        let mut used = Vec::new();
        for (index, request) in requests.iter().filter(|_| !visible.is_empty()) {
            let x = visible[index.index(visible.len())];
            let request = match (from, request) {
                (Node::Fixture(_), Request::UseFixtures) => Request::Param,
                _ => *request,
            };
            match request {
                Request::Param => {
                    params.insert(format!("fx{x}"));
                    body.calls.push(format!("fx{x}"));
                }
                Request::UseFixtures => used.push(format!("\"fx{x}\"")),
                Request::GetValue => {
                    params.insert("request".into());
                    body.calls
                        .push(format!("request.getfixturevalue(\"fx{x}\")"));
                }
            }
            let kind = self.plan.fixtures[x].kind;
            edges.push(Edge {
                from,
                to: Node::Fixture(x),
                labels: vec![format!("{request:?}"), format!("{kind:?} fixture")],
                inits: Vec::new(),
            });
        }
        let params: Vec<String> = params.into_iter().collect();
        (params.join(", "), used)
    }

    /// The whole repo with `change` applied to `changed`, its edges, and how
    /// each function ended up declared.
    fn render(&self, changed: Node, change: Change) -> (Tree, Vec<Edge>, Vec<Decl>) {
        let mut edges = Vec::new();
        let mut decls = Vec::new();
        let mut files: BTreeMap<String, Out> = (0..self.plan.files)
            .map(|f| (self.file_path(f), Out::default()))
            .collect();
        let change_of = |node| {
            if node == changed {
                change
            } else {
                Change::None
            }
        };
        for (i, f) in self.plan.funcs.iter().enumerate() {
            let node = Node::Func(i);
            let out = files.get_mut(&self.path(node)).unwrap();
            let mut body = Body::default();
            for link in f.calls.iter().filter(|_| i > 0) {
                self.call(node, i, link, out, &mut body, &mut edges);
            }
            decls.push(declare(
                &format!("f{i}"),
                f.decl,
                i,
                change_of(node),
                &body,
                out,
            ));
        }

        // The orphan's calls are no edges: no test reaches them through it.
        let mut out = Out::default();
        let mut body = Body::default();
        let all = self.plan.funcs.len();
        let link = &self.plan.tests[0].calls[0];
        self.call(
            Node::Orphan,
            all,
            link,
            &mut out,
            &mut body,
            &mut Vec::new(),
        );
        let decl = self.plan.orphan;
        declare("orphan", decl, 0, change_of(Node::Orphan), &body, &mut out);
        files.insert(self.path(Node::Orphan), out);

        for (i, x) in self.plan.fixtures.iter().enumerate() {
            let node = Node::Fixture(i);
            let out = files.entry(self.path(node)).or_default();
            out.top.insert("import pytest".into());
            let mut body = Body::default();
            for link in &x.calls {
                self.call(node, all, link, out, &mut body, &mut edges);
            }
            let visible: Vec<usize> = (0..i)
                .filter(|&y| {
                    let other = &self.plan.fixtures[y];
                    (x.sub || !other.sub) && (x.kind != Kind::Module || other.kind == Kind::Module)
                })
                .collect();
            let (params, _) = self.request(node, &visible, &x.requests, &mut body, &mut edges);
            let literal = match change_of(node) {
                Change::None => i,
                Change::Edit => i + 1000,
                Change::Delete => continue,
            };
            let decorator = match x.kind {
                Kind::Plain => "@pytest.fixture".into(),
                Kind::Module => "@pytest.fixture(scope=\"module\")".into(),
                Kind::Autouse => "@pytest.fixture(autouse=True)".into(),
                Kind::Named => format!("@pytest.fixture(name=\"fx{i}\")"),
            };
            out.body += &format!(
                "\n\n{decorator}\ndef {}({params}):\n{}    return {}\n",
                self.entity(node),
                body.text(),
                body.expr(literal)
            );
        }

        for (i, t) in self.plan.tests.iter().enumerate() {
            let node = Node::Test(i);
            let mut out = Out::default();
            out.top.insert("import pytest".into());
            let mut body = Body::default();
            for link in &t.calls {
                self.call(node, all, link, &mut out, &mut body, &mut edges);
            }
            if t.helper {
                declare("helper", Decl::Def, 0, Change::None, &body, &mut out);
                body = Body {
                    lines: Vec::new(),
                    calls: vec!["helper()".into()],
                };
            }
            let visible: Vec<usize> = (0..self.plan.fixtures.len())
                .filter(|&x| t.sub || !self.plan.fixtures[x].sub)
                .collect();
            for &x in &visible {
                if self.plan.fixtures[x].kind == Kind::Autouse {
                    edges.push(Edge {
                        from: node,
                        to: Node::Fixture(x),
                        labels: vec!["Autouse fixture".into()],
                        inits: Vec::new(),
                    });
                }
            }
            let (params, used) = self.request(node, &visible, &t.requests, &mut body, &mut edges);
            if !used.is_empty() {
                let used = used.join(", ");
                out.body += &format!("\n\n@pytest.mark.usefixtures({used})");
            } else {
                out.body += "\n";
            }
            out.body += &format!(
                "\ndef test_case{i}({params}):\n    \"\"\"é\"\"\"\n{}    assert {} is not None\n",
                body.text(),
                body.expr(0)
            );
            files.insert(self.path(node), out);
        }

        let mut tree: Tree = files
            .into_iter()
            .map(|(path, out)| {
                let top: String = out.top.iter().map(|l| format!("{l}\n")).collect();
                let deco = if out.deco {
                    "\n\ndef deco(fn):\n    return fn\n"
                } else {
                    ""
                };
                (path, format!("{top}{deco}{}", out.body))
            })
            .collect();
        self.inits(&mut tree);
        (tree, edges, decls)
    }

    fn inits(&self, tree: &mut Tree) {
        let names = |spec: &str, f: usize, name: &str| {
            format!("from {spec} import {name}{f}\nfrom {spec} import {name}{f} as r{f}\n")
        };
        for package in [&["api"][..], &["star"], &["pkg"], &["pkg", "sub"]] {
            tree.insert(self.init_path(package), String::new());
        }
        let mut add = |package: &[&str], text: &str| {
            *tree.get_mut(&self.init_path(package)).unwrap() += text;
        };
        for file in 0..self.plan.files {
            let own = package(file);
            let module = [own, &[format!("m{file}").as_str()]].concat().join(".");
            add(&["star"], &format!("from {module} import *\n"));
            for f in (0..self.file_of.len()).filter(|&f| self.file_of[f] == file) {
                add(&["api"], &names(&module, f, "f"));
                if !own.is_empty() {
                    add(own, &names(&format!(".m{file}"), f, "f"));
                }
            }
        }
        for f in (0..self.file_of.len()).filter(|&f| self.file_of[f] % 3 == 2) {
            add(&["pkg"], &format!("from .sub import f{f}, r{f}\n"));
        }
    }

    /// Everything whose calls lead to one of `nodes`, those included.
    fn reaching(&self, nodes: &[Node]) -> BTreeSet<Node> {
        let mut seen: BTreeSet<Node> = nodes.iter().copied().collect();
        loop {
            let more: Vec<Node> = self
                .edges
                .iter()
                .filter(|e| seen.contains(&e.to) && !seen.contains(&e.from))
                .map(|e| e.from)
                .collect();
            if more.is_empty() {
                return seen;
            }
            seen.extend(more);
        }
    }

    /// The test files that reach one of `nodes`.
    fn expected(&self, nodes: &[Node]) -> BTreeSet<String> {
        self.reaching(nodes)
            .into_iter()
            .filter(|n| matches!(n, Node::Test(_)))
            .map(|n| self.path(n))
            .collect()
    }

    /// Count the edges on a path from `node` to a test.
    fn count(&self, node: Node, counts: &Counts) {
        let users = self.reaching(&[node]);
        for e in &self.edges {
            if users.contains(&e.to) && !self.expected(&[e.from]).is_empty() {
                for label in &e.labels {
                    counts.hit(label);
                }
            }
        }
    }
}

impl Body {
    fn text(&self) -> String {
        self.lines.iter().map(|l| format!("    {l}\n")).collect()
    }

    fn expr(&self, literal: usize) -> String {
        let mut terms = vec![literal.to_string()];
        terms.extend(self.calls.iter().cloned());
        terms.join(" + ")
    }
}

/// Add function `name` to `out`. Returns how it is declared.
fn declare(
    name: &str,
    decl: Decl,
    literal: usize,
    change: Change,
    body: &Body,
    out: &mut Out,
) -> Decl {
    let decl = match decl {
        Decl::Lambda if !body.lines.is_empty() => Decl::Def,
        decl => decl,
    };
    if decl == Decl::Cached {
        out.top.insert("from functools import lru_cache".into());
    }
    out.deco |= decl == Decl::Deco;
    let literal = match change {
        Change::None => literal,
        Change::Edit => literal + 1000,
        Change::Delete => return decl,
    };
    let expr = body.expr(literal);
    let def = format!("def {name}():\n{}    return {expr}\n", body.text());
    out.body += "\n\n";
    out.body += &match decl {
        Decl::Def => def,
        Decl::Cached => format!("@lru_cache(maxsize=None)\n{def}"),
        Decl::Lambda => format!("{name} = lambda: {expr}\n"),
        Decl::Deco => format!("@deco\n{def}"),
    };
    decl
}

/// Every test in `expected` is selected and no path is unmapped.
fn covers(
    what: &str,
    selection: &Selection,
    expected: &BTreeSet<String>,
    tree: &Tree,
) -> Result<(), TestCaseError> {
    let got: BTreeSet<String> = selection.tests.iter().map(|t| t.path.clone()).collect();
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
        .map(|(path, text)| format!("--- {path}\n{text}"))
        .collect()
}

#[test]
fn every_test_that_reaches_a_change_is_selected() {
    let counts = Counts::default();
    let strategy = (plan(), any::<Index>(), any::<bool>());
    TestRunner::new(config())
        .run(&strategy, |(plan, pick, fixture)| {
            let repo = Generated::new(plan);
            let nodes = repo.nodes();
            let fixtures = &nodes[repo.plan.funcs.len()..];
            let changed = *pick.get(if fixture && !fixtures.is_empty() {
                fixtures
            } else {
                &nodes
            });
            let path = repo.path(changed);
            let entity = repo.entity(changed);
            let declared = match changed {
                Node::Func(f) => format!("{:?}", repo.decls[f]),
                Node::Fixture(x) => format!("{:?} fixture", repo.plan.fixtures[x].kind),
                _ => unreachable!(),
            };
            let expected = repo.expected(&[changed]);
            let (old, ..) = repo.render(changed, Change::None);

            for change in [Change::Edit, Change::Delete] {
                let (new, ..) = repo.render(changed, change);
                let dir = Dir::new(&new);
                let map = dir.map();
                let changes = diff_entities(&path, &old[&path], &new[&path]);
                let named = changes.iter().any(|c| c.entity.as_ref() == Some(&entity));
                prop_assert!(named, "{changes:?}\n{}", show(&new));
                let what = format!("{change:?} {entity}");
                covers(&what, &map.affected(&changes), &expected, &new)?;
                if !expected.is_empty() {
                    counts.hit(format!("{change:?} {declared}"));
                }
            }

            let dir = Dir::new(&old);
            let map = dir.map();
            let mut tests: Vec<TestFile> = (0..repo.plan.tests.len())
                .map(|t| TestFile {
                    path: repo.path(Node::Test(t)),
                    framework: Framework::Pytest,
                })
                .collect();
            tests.sort();
            prop_assert_eq!(map.tests(), tests);

            for &node in &nodes {
                let entity = repo.entity(node);
                let change = ChangedEntity::entity(repo.path(node), &entity);
                let selection = map.affected(&[change]);
                covers(&entity, &selection, &repo.expected(&[node]), &old)?;
                repo.count(node, &counts);
                if !selection.tests.is_empty() && selection.tests.len() < repo.plan.tests.len() {
                    counts.hit("some tests only");
                }
            }
            for path in old.keys() {
                // An `__init__.py`: the tests of every caller through it.
                let through = repo.edges.iter().filter(|e| e.inits.contains(path));
                let mut users: Vec<Node> = through.map(|e| e.from).collect();
                let init = !users.is_empty();
                users.extend(repo.defined_in(path));
                let expected = repo.expected(&users);
                let selection = map.affected(&[ChangedEntity::file(path)]);
                covers(path, &selection, &expected, &old)?;
                if !expected.is_empty() {
                    counts.hit(match init {
                        true => "whole __init__.py",
                        false if path.ends_with("conftest.py") => "whole conftest.py",
                        false => "whole file",
                    });
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(30, FORMS.map(|f| format!("{f:?}")));
    counts.at_least(50, ROUTES.map(|r| format!("{r:?}")));
    counts.at_least(
        20,
        ["Init", "Api", "Star"].map(|r| format!("computed through {r}")),
    );
    counts.at_least(4, ["computed through Chain"]);
    counts.at_least(100, REQUESTS.map(|r| format!("{r:?}")));
    counts.at_least(100, KINDS.map(|k| format!("{k:?} fixture")));
    for change in [Change::Edit, Change::Delete] {
        counts.at_least(10, DECLS.map(|d| format!("{change:?} {d:?}")));
        counts.at_least(8, KINDS.map(|k| format!("{change:?} {k:?} fixture")));
    }
    counts.at_least(
        100,
        [
            "same file",
            "next to a getattr",
            "re-exported under another name",
            "import at the top",
            "import inside",
            "whole file",
            "whole conftest.py",
            "whole __init__.py",
            "some tests only",
        ],
    );
}

#[test]
fn a_change_no_test_loads_selects_nothing() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&plan(), |plan| {
            let repo = Generated::new(plan);
            let path = repo.path(Node::Orphan);
            let (old, ..) = repo.render(Node::Orphan, Change::None);
            for change in [Change::Edit, Change::Delete] {
                let (new, ..) = repo.render(Node::Orphan, change);
                let dir = Dir::new(&new);
                let map = dir.map();
                let changes = diff_entities(&path, &old[&path], &new[&path]);
                let named = |c: &ChangedEntity| c.entity.as_deref() == Some("orphan");
                prop_assert!(changes.iter().any(named), "{changes:?}");
                for changes in [changes, vec![ChangedEntity::file(&path)]] {
                    let selection = map.affected(&changes);
                    prop_assert_eq!(selection, Selection::default(), "{}", show(&new));
                }
            }
            counts.hit(format!("{:?}", repo.plan.orphan));
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(25, DECLS.map(|d| format!("{d:?}")));
}

/// What `map` selects for each function and fixture, each file and `extra`.
fn selections(
    map: &TestMap,
    repo: &Generated,
    tree: &Tree,
    extra: &[ChangedEntity],
) -> Vec<Selection> {
    let nodes = repo.nodes().into_iter();
    let mut all: Vec<Selection> = nodes
        .map(|n| ChangedEntity::entity(repo.path(n), repo.entity(n)))
        .chain(tree.keys().map(ChangedEntity::file))
        .map(|change| map.affected(&[change]))
        .collect();
    all.push(map.affected(extra));
    all
}

/// Uncached, cold and warm builds of `dir` agree.
fn cache_agrees(
    dir: &Dir,
    repo: &Generated,
    tree: &Tree,
    extra: &[ChangedEntity],
) -> Result<Vec<Selection>, TestCaseError> {
    let plain = selections(&dir.map(), repo, tree, extra);
    for build in ["first", "second"] {
        let map = TestMap::build(dir, Some(&dir.cache())).unwrap();
        prop_assert!(dir.cache().is_file(), "no cache after the {build} build");
        prop_assert_eq!(
            &selections(&map, repo, tree, extra),
            &plain,
            "{} build",
            build
        );
    }
    Ok(plain)
}

#[test]
fn a_build_through_the_cache_selects_the_same_tests() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&(plan(), any::<Index>()), |(plan, pick)| {
            let repo = Generated::new(plan);
            let changed = *pick.get(&repo.nodes());
            let path = repo.path(changed);
            let (old, ..) = repo.render(changed, Change::None);
            let dir = Dir::new(&old);
            cache_agrees(&dir, &repo, &old, &[])?;
            // The cache now holds the old scans of a repo that moved on.
            let (new, ..) = repo.render(changed, Change::Delete);
            dir.write(&path, &new[&path]);
            let changes = diff_entities(&path, &old[&path], &new[&path]);
            let after = cache_agrees(&dir, &repo, &new, &changes)?;
            if !after.last().unwrap().tests.is_empty() {
                counts.hit("tests after a deletion");
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(50, ["tests after a deletion"]);
}

#[derive(Debug, Clone)]
enum Damage {
    Truncate,
    Splice(Vec<&'static str>),
    NotUtf8,
}

const SOUP: [&str; 28] = [
    "def",
    "class",
    "import",
    "from",
    ".",
    "..",
    "*",
    "as",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    ":",
    "=",
    "@",
    ",",
    "lambda",
    "getattr(",
    "usefixtures(",
    "\"\"\"",
    "'",
    "f\"{",
    "\\",
    "\n\t",
    "é",
    "\0",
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
            let (tree, ..) = repo.render(Node::Orphan, Change::None);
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
            let new = String::from_utf8_lossy(&new);
            let mut changes = diff_entities(&path, old, &new);
            changes.extend(diff_entities(&path, &new, old));
            cache_agrees(&dir, &repo, &tree, &changes)?;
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
    select_change(files, ChangedEntity::entity(path, entity))
}

/// The tests `change` selects.
fn select_change(files: &[(&str, &str)], change: ChangedEntity) -> Vec<String> {
    let tree: Tree = files
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect();
    let dir = Dir::new(&tree);
    let map = dir.map();
    let selection = map.affected(&[change]);
    selection.tests.into_iter().map(|t| t.path).collect()
}

const PKG: [(&str, &str); 2] = [
    ("pkg/__init__.py", ""),
    (
        "pkg/m.py",
        "def a():\n    return 1\n\n\ndef b():\n    return 2\n",
    ),
];

/// A bug the property found: a member looked up by a string on a dotted
/// module, next to a plain member of the same module, was dropped.
#[test]
fn a_getattr_on_a_dotted_module_is_a_use() {
    let test = |expr: &str| format!("import pkg.m\n\n\ndef test_x():\n    assert {expr}\n");
    let selected = |expr: &str, entity: &str| {
        let test = test(expr);
        let files = [PKG[0], PKG[1], ("test_x.py", &test)];
        !select(&files, "pkg/m.py", entity).is_empty()
    };
    // (expression, does it reach `a`); every one reaches `b`.
    for (expr, a) in [
        ("getattr(pkg.m, \"a\")() + pkg.m.b()", true),
        ("getattr(pkg.m, 'a', None)() + pkg.m.b()", true),
        ("hasattr(pkg.m, \"a\") and pkg.m.b()", true),
        // Computed: any function of the module.
        ("getattr(pkg.m, \"a\" + \"\")() + pkg.m.b()", true),
        ("getattr(pkg.m, NAME)() + pkg.m.b()", true),
        // A function the test doesn't name still selects nothing.
        ("pkg.m.b()", false),
        ("print(pkg.m.b)", false),
        ("getattr(pkg.m.b, \"c\")", false),
    ] {
        assert_eq!(selected(expr, "a"), a, "a: {expr}");
        assert!(selected(expr, "b"), "b: {expr}");
    }
}

/// The same through other bindings of the package or module.
#[test]
fn a_getattr_on_a_dotted_module_follows_the_import() {
    for (import, object) in [
        ("import pkg as p, pkg.sub.m", "p.sub.m"),
        ("import pkg.sub as s, pkg.sub.m", "s.m"),
        ("import pkg.sub as pkg, pkg.sub.m", "pkg.m"),
        ("from pkg import sub\nimport pkg.sub.m", "sub.m"),
        ("from pkg import sub as s\nimport pkg.sub.m", "s.m"),
    ] {
        for name in ["\"a\"", "NAME"] {
            let test = format!(
                "{import}\n\n\ndef test_x():\n    assert getattr({object}, {name})() + {object}.b()\n"
            );
            let files = [
                PKG[0],
                ("pkg/sub/__init__.py", ""),
                ("pkg/sub/m.py", PKG[1].1),
                ("test_x.py", &test),
            ];
            let got = select(&files, "pkg/sub/m.py", "a");
            assert_eq!(got, ["test_x.py"], "{test}");
        }
    }
}

/// A lookup on a dotted name only adds dependencies: the members named next
/// to it, or passed to it, are still followed through a re-export of a
/// module that runs code on import.
#[test]
fn a_getattr_on_a_dotted_name_keeps_the_named_members() {
    const CORE: &str = "def deco(fn):\n    return fn\n\n\ndef f1():\n    return 1\n\n\n\
                        @deco\ndef other():\n    return 2\n";
    let reexport = "from .core import f1\n";
    for (imports, expr) in [
        ("import pkg", "getattr(pkg.f1, NAME)"),
        ("import pkg", "getattr(pkg.f1, \"name\")"),
        ("import pkg", "process(pkg.f1, 1)"),
        ("import pkg", "compute(pkg.f1, 1)"),
        ("import pkg", "handler(pkg.f1, 1)"),
        ("import pkg", "handle(pkg.f1, 1)"),
        (
            "import pkg.a\nimport pkg.sub",
            "getattr(pkg.a, NAME)() + pkg.sub.f1()",
        ),
        (
            "import pkg.a\nimport pkg.sub",
            "getattr(pkg.a, \"g\")() + pkg.sub.f1()",
        ),
        // The property's shrunk case.
        (
            "import pkg.a\nimport pkg.sub",
            "getattr(pkg.a, \"g\" + \"\")() + getattr(pkg.sub, \"f1\")() + pkg.sub.f3()",
        ),
    ] {
        let test = format!("{imports}\n\n\ndef test_x():\n    assert {expr}\n");
        let sub = expr.contains("pkg.sub");
        let files = [
            ("pkg/__init__.py", if sub { "" } else { reexport }),
            ("pkg/core.py", CORE),
            ("pkg/a.py", "def g():\n    return 1\n"),
            (
                "pkg/sub/__init__.py",
                "from ..core import f1\nfrom .m import f3\n",
            ),
            ("pkg/sub/m.py", "def f3():\n    return 3\n"),
            ("test_x.py", &test),
        ];
        let got = select(&files, "pkg/core.py", "f1");
        assert_eq!(got, ["test_x.py"], "{imports}: {expr}");
    }
}

/// A bug the property found: a fixture requested by a string had no link to
/// the test.
#[test]
fn a_fixture_requested_by_a_string_is_a_use() {
    const FIXTURE: &str = "import pytest\n\n\n@pytest.fixture\ndef fx():\n    return 1\n";
    let plain = "def test_y():\n    pass\n";
    for body in [
        "@pytest.mark.usefixtures(\"fx\")\ndef test_x():\n    pass\n",
        "@pytest.mark.usefixtures(\"other\", \"fx\")\ndef test_x():\n    pass\n",
        "pytestmark = pytest.mark.usefixtures(\"fx\")\n\n\ndef test_x():\n    pass\n",
        "def test_x(request):\n    request.getfixturevalue(\"fx\")\n",
        "def test_x(request):\n    request.getfixturevalue(\"f\" + \"x\")\n",
    ] {
        let test = format!("import pytest\n\n\n{body}");
        for conftest in ["conftest.py", "t/conftest.py", "t/sub/conftest.py"] {
            let files = [
                (conftest, FIXTURE),
                ("t/sub/test_x.py", &test),
                ("t/sub/test_y.py", plain),
            ];
            let got = select(&files, conftest, "fx");
            assert_eq!(got, ["t/sub/test_x.py"], "{conftest}: {body}");
        }
        // A conftest the test doesn't see.
        let files = [("u/conftest.py", FIXTURE), ("t/sub/test_x.py", &test)];
        assert!(select(&files, "u/conftest.py", "fx").is_empty(), "{body}");
    }
}

/// Runs code on import: loading it is a dependency of the package.
const RUNS: &str = "def deco(fn):\n    return fn\n\n\ndef f1():\n    return 1\n\n\n\
                    def g():\n    return 2\n\n\n@deco\ndef other():\n    return 3\n";

/// A computed lookup on a package reaches what its `__init__.py` imports,
/// also from a module that runs code on import.
#[test]
fn a_computed_getattr_on_a_package_reaches_its_reexports() {
    const NAMED: (&str, &str) = ("pkg/__init__.py", "from .core import f1, g\n");
    const CORE: (&str, &str) = ("pkg/core.py", RUNS);
    const IMPL: &str = "def f1():\n    return 1\n";
    // `core.py` re-exports `f1` from `impl.py`.
    let relay = RUNS.replace("def f1():\n    return 1\n", "from .impl import f1\n");
    let relay = ("pkg/core.py", relay.as_str());
    type Sources<'a> = &'a [(&'a str, &'a str)];
    // (sources, the package looked up in, the file of `f1`)
    let layouts: [(Sources, &str, &str); 6] = [
        (&[NAMED, CORE], "pkg", "pkg/core.py"),
        (
            &[("pkg/__init__.py", "from .core import *\n"), CORE],
            "pkg",
            "pkg/core.py",
        ),
        (&[NAMED, relay, ("pkg/impl.py", IMPL)], "pkg", "pkg/impl.py"),
        (
            &[
                ("pkg/__init__.py", "from .core import *\n"),
                relay,
                ("pkg/impl.py", IMPL),
            ],
            "pkg",
            "pkg/impl.py",
        ),
        (
            &[
                ("pkg/__init__.py", ""),
                CORE,
                ("api/__init__.py", "from pkg.core import f1, g\n"),
            ],
            "api",
            "pkg/core.py",
        ),
        // Two packages that star-import each other.
        (
            &[
                (
                    "pkg/__init__.py",
                    "from api import *\nfrom .core import *\n",
                ),
                CORE,
                ("api/__init__.py", "from pkg import *\n"),
            ],
            "api",
            "pkg/core.py",
        ),
    ];
    for (sources, package, home) in layouts {
        for (import, object) in [
            (format!("import {package}"), package),
            (format!("import {package} as p"), "p"),
        ] {
            for key in ["\"f\" + \"1\"", "NAME"] {
                let x =
                    format!("{import}\n\n\ndef test_x():\n    assert getattr({object}, {key})()\n");
                let y = format!("from {package} import g\n\n\ndef test_y():\n    assert g()\n");
                let mut files = sources.to_vec();
                files.extend([("test_x.py", x.as_str()), ("test_y.py", y.as_str())]);
                assert_eq!(select(&files, home, "f1"), ["test_x.py"], "{files:#?}");
            }
        }
    }
}

/// A name imported through nested packages depends on each `__init__.py`
/// that passes it on.
#[test]
fn a_reexport_chain_reaches_every_init_on_the_way() {
    const F1: &str = "def f1():\n    return 1\n";
    const TOP: (&str, &str) = (
        "pkg/__init__.py",
        "from .other import g\nfrom .sub import f1\n",
    );
    const OTHER: (&str, &str) = ("pkg/other.py", "def g():\n    return 2\n");
    let two = [
        TOP,
        OTHER,
        ("pkg/sub/__init__.py", "from .m import f1\n"),
        ("pkg/sub/m.py", F1),
    ];
    let three = [
        TOP,
        OTHER,
        ("pkg/sub/__init__.py", "from .deep import f1\n"),
        ("pkg/sub/deep/__init__.py", "from .m import f1\n"),
        ("pkg/sub/deep/m.py", F1),
    ];
    let y = "from pkg import g\n\n\ndef test_y():\n    assert g()\n";
    for (import, expr) in [
        ("from pkg import f1", "f1()"),
        ("from pkg import f1 as l", "l()"),
        ("import pkg", "pkg.f1()"),
        ("import pkg", "getattr(pkg, \"f1\")()"),
        ("from pkg import *", "f1()"),
    ] {
        let x = format!("{import}\n\n\ndef test_x():\n    assert {expr}\n");
        for (sources, init) in [
            (&two[..], "pkg/sub/__init__.py"),
            (&three, "pkg/sub/__init__.py"),
            (&three, "pkg/sub/deep/__init__.py"),
        ] {
            let mut files = sources.to_vec();
            files.extend([("test_x.py", x.as_str()), ("test_y.py", y)]);
            let got = select_change(&files, ChangedEntity::file(init));
            assert_eq!(got, ["test_x.py"], "{init}: {files:#?}");
        }
    }
}
