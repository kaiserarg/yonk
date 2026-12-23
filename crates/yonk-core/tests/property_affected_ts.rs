//! `TestMap::affected` never misses a test in a generated TypeScript repo: a
//! test whose calls lead to the changed function is always selected. The
//! oracle is the generated call graph; nothing is compiled or run. Extra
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
        let name = format!("yonk-prop-affected-{}-{n}", std::process::id());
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

/// How a function is declared and exported.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Decl {
    Function,
    Const,
    /// `function f() {}` and `export { f as g }`.
    Alias,
    /// `export default function f() {}`; the first of a file only.
    Default,
}
const DECLS: [Decl; 4] = [Decl::Function, Decl::Const, Decl::Alias, Decl::Default];

/// How a call reaches a function of another file.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    Named,
    Renamed,
    /// `import l from`, for a default export; `Renamed` for another one.
    Default,
    Namespace,
    /// `ns["f"]()`, next to `ns.g()` when the file has a `g` to call.
    Subscript,
    /// `ns[key]()`, next to `ns.g()` too.
    Computed,
    RequireNamespace,
    RequirePattern,
    RequireDefault,
    RequireRest,
    RequireInline,
    DynamicImport,
}
const FORMS: [Form; 12] = [
    Form::Named,
    Form::Renamed,
    Form::Default,
    Form::Namespace,
    Form::Subscript,
    Form::Computed,
    Form::RequireNamespace,
    Form::RequirePattern,
    Form::RequireDefault,
    Form::RequireRest,
    Form::RequireInline,
    Form::DynamicImport,
];

/// The file a link names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Via {
    Direct,
    /// `export * from './file'`.
    Star,
    /// `export * from` a [`Via::Star`] barrel.
    StarStar,
    /// `export { f as r } from`, `export { default as r } from`.
    Rename,
    /// `src/lib/index.ts`: `export *` of every file, imported by directory.
    Index,
}
const VIAS: [Via; 5] = [
    Via::Direct,
    Via::Star,
    Via::StarStar,
    Via::Rename,
    Via::Index,
];

#[derive(Debug, Clone)]
struct Link {
    callee: Index,
    form: Form,
    via: Via,
    /// Added to the specifier: nothing, `.js` or `.ts`.
    ext: &'static str,
    /// A `require` inside the calling function, not at the top level.
    inner: bool,
}

#[derive(Debug, Clone)]
struct Func {
    file: Index,
    decl: Decl,
    calls: Vec<Link>,
}

#[derive(Debug, Clone)]
struct Test {
    pattern: usize,
    /// Calls go through a function of the test file.
    helper: bool,
    calls: Vec<Link>,
}

/// What proptest generates and shrinks.
#[derive(Debug, Clone)]
struct Plan {
    files: usize,
    funcs: Vec<Func>,
    tests: Vec<Test>,
}

fn link() -> impl Strategy<Value = Link> {
    (
        any::<Index>(),
        prop::sample::select(&FORMS[..]),
        prop_oneof![2 => Just(Via::Direct), 3 => prop::sample::select(&VIAS[..])],
        prop::sample::select(vec!["", ".js", ".ts"]),
        any::<bool>(),
    )
        .prop_map(|(callee, form, via, ext, inner)| Link {
            callee,
            form,
            via,
            ext,
            inner,
        })
}

fn plan() -> impl Strategy<Value = Plan> {
    let func = (
        any::<Index>(),
        prop::sample::select(&DECLS[..]),
        prop::collection::vec(link(), 0..3),
    )
        .prop_map(|(file, decl, calls)| Func { file, decl, calls });
    let test = (
        0..PATTERNS.len(),
        any::<bool>(),
        prop::collection::vec(link(), 1..3),
    )
        .prop_map(|(pattern, helper, calls)| Test {
            pattern,
            helper,
            calls,
        });
    (
        3usize..=8,
        prop::collection::vec(func, 4..14),
        prop::collection::vec(test, 2..=4),
    )
        .prop_map(|(files, funcs, tests)| Plan {
            files,
            funcs,
            tests,
        })
}

/// Directory and suffix of the test files, all named by `VITEST_CONFIG`.
const PATTERNS: [(&str, &str); 4] = [
    ("src", ".test.ts"),
    ("src/lib", ".spec.tsx"),
    ("src/__tests__", ".ts"),
    ("checks", ".ts"),
];
const VITEST_CONFIG: &str = "import { defineConfig } from 'vitest/config';
export default defineConfig({
  test: { include: ['src/**/*.test.ts', 'src/**/*.spec.tsx', 'src/__tests__/*.ts', 'checks/*.ts'] },
});
";
const PACKAGE: &str = "{ \"name\": \"app\", \"devDependencies\": { \"vitest\": \"^3.0.0\" } }\n";
const ORPHAN: &str = "src/orphan.ts";

/// Path -> text.
type Tree = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Caller {
    Func(usize),
    Test(usize),
}

/// One call. `link` is `None` inside a file.
#[derive(Debug, Clone)]
struct Edge {
    from: Caller,
    to: usize,
    link: Option<(Form, Via)>,
    /// The barrel the call goes through.
    barrel: Option<String>,
}

/// How to render one function.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    None,
    Edit,
    /// Only the declaration goes; callers and export lists keep the name.
    Delete,
}

/// The function `Generated::render` changes; `ORPHAN_ID` is the orphan's.
const ORPHAN_ID: usize = usize::MAX;

#[derive(Debug)]
struct Generated {
    plan: Plan,
    /// Per function: its file and declaration.
    file_of: Vec<usize>,
    decls: Vec<Decl>,
    edges: Vec<Edge>,
    tests: Vec<String>,
}

/// One file being rendered.
#[derive(Default)]
struct Out {
    /// Imports, at the top of the file.
    top: Vec<String>,
    body: String,
    noop: bool,
}

/// A caller's body: statements, called expressions, whether it awaits.
#[derive(Default)]
struct Body {
    lines: Vec<String>,
    calls: Vec<String>,
    is_async: bool,
}

fn source_path(file: usize) -> String {
    match file % 2 {
        0 => format!("src/m{file}.ts"),
        _ => format!("src/lib/m{file}.ts"),
    }
}

/// `to` (without its extension) as a specifier written in `from`.
fn specifier(from: &str, to: &str, ext: &str) -> String {
    let dir: Vec<&str> = from.split('/').rev().skip(1).collect();
    let dir: Vec<&str> = dir.into_iter().rev().collect();
    let to: Vec<&str> = to.split('/').collect();
    let common = dir.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts = vec![".."; dir.len() - common];
    if parts.is_empty() {
        parts.push(".");
    }
    parts.extend(&to[common..]);
    format!("{}{ext}", parts.join("/"))
}

impl Generated {
    fn new(plan: Plan) -> Self {
        let file_of: Vec<usize> = plan
            .funcs
            .iter()
            .map(|f| f.file.index(plan.files))
            .collect();
        let mut with_default = BTreeSet::new();
        let decls = plan
            .funcs
            .iter()
            .zip(&file_of)
            .map(|(f, file)| match f.decl {
                Decl::Default if !with_default.insert(*file) => Decl::Function,
                decl => decl,
            })
            .collect();
        let tests = plan
            .tests
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let (dir, suffix) = PATTERNS[t.pattern];
                format!("{dir}/t{i}{suffix}")
            })
            .collect();
        let mut repo = Generated {
            plan,
            file_of,
            decls,
            edges: Vec::new(),
            tests,
        };
        repo.edges = repo.render(0, Change::None).1;
        repo
    }

    fn path(&self, func: usize) -> String {
        source_path(self.file_of[func])
    }

    /// The name `func` has in its own file, or as exported by `via`.
    /// `None` when a star export leaves it out.
    fn exported(&self, func: usize, via: Via) -> Option<String> {
        match (via, self.decls[func]) {
            (Via::Rename, _) => Some(format!("r{func}")),
            (Via::Direct, Decl::Default) => Some("default".into()),
            (_, Decl::Default) => None,
            (_, Decl::Alias) => Some(format!("g{func}")),
            _ => Some(format!("f{func}")),
        }
    }

    /// The path of `via` for file `file`, without its extension.
    fn target(&self, file: usize, via: Via) -> String {
        match via {
            Via::Direct => source_path(file).trim_end_matches(".ts").into(),
            Via::Star => format!("src/star{file}"),
            Via::StarStar => format!("src/lib/starstar{file}"),
            Via::Rename => format!("src/rename{file}"),
            Via::Index => "src/lib".into(),
        }
    }

    fn barrel(&self, file: usize, via: Via) -> String {
        match via {
            Via::Index => "src/lib/index.ts".into(),
            _ => format!("{}.ts", self.target(file, via)),
        }
    }

    /// Render one call from `from` (in the file at `path`) to a function
    /// below `limit`.
    #[allow(clippy::too_many_arguments)]
    fn call(
        &self,
        from: Caller,
        path: &str,
        limit: usize,
        link: &Link,
        out: &mut Out,
        body: &mut Body,
        edges: &mut Vec<Edge>,
    ) {
        let to = link.callee.index(limit);
        let file = self.file_of[to];
        if source_path(file) == path {
            body.calls.push(format!("f{to}()"));
            edges.push(Edge {
                from,
                to,
                link: None,
                barrel: None,
            });
            return;
        }
        let mut via = link.via;
        if self.exported(to, via).is_none() {
            via = Via::Rename;
        }
        let name = self.exported(to, via).unwrap();
        let ext = if via == Via::Index { "" } else { link.ext };
        let spec = specifier(path, &self.target(file, via), ext);
        let id = match from {
            Caller::Func(i) if i == ORPHAN_ID => "o".to_string(),
            Caller::Func(i) => format!("f{i}"),
            Caller::Test(i) => format!("t{i}"),
        };
        let local = format!("l_{id}_{to}_{}", body.calls.len());
        // One binding of a name per file: another import of it is renamed.
        let bound = format!("import {{ {name} }} ");
        let bound = out.top.iter().any(|l| l.starts_with(&bound));
        let form = match link.form {
            Form::Default if name != "default" => Form::Renamed,
            Form::Named if name == "default" => Form::Default,
            Form::Named if bound => Form::Renamed,
            form => form,
        };
        let call = match form {
            Form::Named => name.clone(),
            Form::Renamed | Form::Default | Form::RequirePattern | Form::RequireDefault => {
                local.clone()
            }
            Form::Namespace | Form::RequireNamespace | Form::RequireRest => {
                format!("{local}.{name}")
            }
            Form::Subscript => format!("{local}[\"{name}\"]"),
            Form::Computed => format!("{local}[(\"{name}\" as string)]"),
            Form::RequireInline => format!("require('{spec}').{name}"),
            Form::DynamicImport => format!("(await import('{spec}')).{name}"),
        };
        let binding = match form {
            Form::Named => Some(format!("import {{ {name} }} from '{spec}';")),
            Form::Renamed => Some(format!("import {{ {name} as {local} }} from '{spec}';")),
            Form::Default => Some(format!("import {local} from '{spec}';")),
            Form::Namespace | Form::Subscript | Form::Computed => {
                Some(format!("import * as {local} from '{spec}';"))
            }
            Form::RequireNamespace => Some(format!("const {local} = require('{spec}');")),
            Form::RequirePattern => {
                Some(format!("const {{ {name}: {local} }} = require('{spec}');"))
            }
            Form::RequireDefault => {
                out.noop = true;
                Some(format!(
                    "const {{ {name}: {local} = noop }} = require('{spec}');"
                ))
            }
            Form::RequireRest => Some(format!(
                "const {{ version: v_{local}, ...{local} }} = require('{spec}');"
            )),
            Form::RequireInline | Form::DynamicImport => None,
        };
        if let Some(line) = binding {
            if link.inner && line.starts_with("const") {
                body.lines.push(line);
            } else {
                out.top.push(line);
            }
        }
        body.is_async |= form == Form::DynamicImport;
        body.calls.push(format!("{call}()"));
        let mut edge = |to| {
            edges.push(Edge {
                from,
                to,
                link: Some((form, via)),
                barrel: (via != Via::Direct).then(|| self.barrel(file, via)),
            });
        };
        edge(to);
        if matches!(form, Form::Subscript | Form::Computed) {
            let other = (0..limit)
                .filter(|&g| g != to && self.file_of[g] == file)
                .find_map(|g| Some((g, self.exported(g, via)?)));
            if let Some((g, name)) = other {
                body.calls.push(format!("{local}.{name}()"));
                edge(g);
            }
        }
    }

    /// The whole repo with `change` applied to function `changed`, and its
    /// calls.
    fn render(&self, changed: usize, change: Change) -> (Tree, Vec<Edge>) {
        let mut edges = Vec::new();
        let mut files: BTreeMap<String, Out> = (0..self.plan.files)
            .map(|f| (source_path(f), Out::default()))
            .collect();
        for (i, f) in self.plan.funcs.iter().enumerate() {
            let path = self.path(i);
            let out = files.get_mut(&path).unwrap();
            let mut body = Body::default();
            for link in f.calls.iter().filter(|_| i > 0) {
                self.call(Caller::Func(i), &path, i, link, out, &mut body, &mut edges);
            }
            let change = if i == changed { change } else { Change::None };
            out.body += &declare(&format!("f{i}"), self.decls[i], i, change, &body);
            if self.decls[i] == Decl::Alias {
                out.body += &format!("export {{ f{i} as g{i} }};\n");
            }
        }
        // The orphan's calls are no edges: no test reaches them through it.
        let mut out = Out::default();
        let mut body = Body::default();
        let all = self.plan.funcs.len();
        let link = &self.plan.tests[0].calls[0];
        let from = Caller::Func(ORPHAN_ID);
        self.call(
            from,
            ORPHAN,
            all,
            link,
            &mut out,
            &mut body,
            &mut Vec::new(),
        );
        let change_orphan = if changed == ORPHAN_ID {
            change
        } else {
            Change::None
        };
        out.body = declare("orphan", Decl::Function, 0, change_orphan, &body);
        files.insert(ORPHAN.into(), out);

        for (i, t) in self.plan.tests.iter().enumerate() {
            let path = &self.tests[i];
            let mut out = Out::default();
            let mut body = Body::default();
            for link in &t.calls {
                self.call(
                    Caller::Test(i),
                    path,
                    all,
                    link,
                    &mut out,
                    &mut body,
                    &mut edges,
                );
            }
            let (call, is_async) = if t.helper {
                out.body = declare("helper", Decl::Const, 0, Change::None, &body);
                let wait = if body.is_async { "await " } else { "" };
                (format!("{wait}helper()"), body.is_async)
            } else {
                (body.expr(0), body.is_async)
            };
            let lines = if t.helper { String::new() } else { body.text() };
            let is_async = if is_async { "async " } else { "" };
            out.top
                .insert(0, "import { expect, test } from 'vitest';".into());
            out.body += &format!(
                "test('case {i} é', {is_async}() => {{\n{lines}  expect({call}).toBeDefined();\n}});\n"
            );
            files.insert(path.clone(), out);
        }

        let mut tree: Tree = files
            .into_iter()
            .map(|(path, out)| {
                let noop = if out.noop {
                    "const noop = () => 0;\n"
                } else {
                    ""
                };
                let top: String = out.top.iter().map(|l| format!("{l}\n")).collect();
                (path, format!("{top}{noop}\n{}", out.body))
            })
            .collect();
        for file in 0..self.plan.files {
            self.barrels(file, &mut tree);
        }
        tree.insert("package.json".into(), PACKAGE.into());
        tree.insert("vitest.config.ts".into(), VITEST_CONFIG.into());
        (tree, edges)
    }

    fn barrels(&self, file: usize, tree: &mut Tree) {
        let source = self.target(file, Via::Direct);
        let star = |from: &str, to: &str| format!("export * from '{}';\n", specifier(from, to, ""));
        for via in [Via::Star, Via::StarStar, Via::Rename, Via::Index] {
            let path = self.barrel(file, via);
            let text = match via {
                Via::StarStar => star(&path, &self.target(file, Via::Star)),
                Via::Rename => (0..self.plan.funcs.len())
                    .filter(|&f| self.file_of[f] == file)
                    .map(|f| {
                        let name = self.exported(f, Via::Direct).unwrap();
                        let spec = specifier(&path, &source, ".js");
                        format!("export {{ {name} as r{f} }} from '{spec}';\n")
                    })
                    .collect(),
                _ => star(&path, &source),
            };
            tree.entry(path).or_default().push_str(&text);
        }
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

    fn tests_of(&self, callers: &BTreeSet<Caller>) -> BTreeSet<&str> {
        callers
            .iter()
            .filter_map(|c| match c {
                Caller::Test(i) => Some(self.tests[*i].as_str()),
                Caller::Func(_) => None,
            })
            .collect()
    }

    /// The test files that reach one of `funcs`.
    fn expected(&self, funcs: &[usize]) -> BTreeSet<&str> {
        self.tests_of(&self.reaching(funcs))
    }

    /// Count the links on a path from `func` to a test.
    fn count(&self, func: usize, counts: &Counts) {
        let users = self.reaching(&[func]);
        for e in &self.edges {
            let live = match e.from {
                Caller::Func(f) => !self.expected(&[f]).is_empty(),
                Caller::Test(_) => true,
            };
            if !live || !users.contains(&Caller::Func(e.to)) {
                continue;
            }
            match e.link {
                Some((form, via)) => {
                    counts.hit(format!("{form:?}"));
                    counts.hit(format!("{via:?}"));
                }
                None => counts.hit("same file"),
            }
        }
    }
}

impl Body {
    fn text(&self) -> String {
        self.lines.iter().map(|l| format!("  {l}\n")).collect()
    }

    fn expr(&self, literal: usize) -> String {
        let mut terms = vec![literal.to_string()];
        terms.extend(self.calls.iter().cloned());
        terms.join(" + ")
    }
}

fn declare(name: &str, decl: Decl, literal: usize, change: Change, body: &Body) -> String {
    let literal = match change {
        Change::None => literal,
        Change::Edit => literal + 1000,
        Change::Delete => return String::new(),
    };
    let is_async = if body.is_async { "async " } else { "" };
    let block = format!("{{\n{}  return {};\n}}", body.text(), body.expr(literal));
    match decl {
        Decl::Function => format!("export {is_async}function {name}() {block}\n"),
        Decl::Const => format!("export const {name} = {is_async}() => {block};\n"),
        Decl::Alias => format!("{is_async}function {name}() {block}\n"),
        Decl::Default => format!("export default {is_async}function {name}() {block}\n"),
    }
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
                let dir = Dir::new(&new);
                let map = dir.map();
                let changes = diff_entities(&path, &old[&path], &new[&path]);
                let named = changes
                    .iter()
                    .any(|c| c.entity == Some(format!("f{changed}")));
                // Deleting what stands between two export lists joins them,
                // which is a change to the whole file.
                let joined = change == Change::Delete && changes == [ChangedEntity::file(&path)];
                prop_assert!(named || joined, "{changes:?}");
                let what = format!("{change:?} f{changed}");
                covers(&what, &map.affected(&changes), &expected, &new)?;
                if named && !expected.is_empty() {
                    counts.hit(format!("{change:?} {:?}", repo.decls[changed]));
                }
                if change == Change::Delete {
                    continue;
                }

                let mut tests: Vec<TestFile> = repo
                    .tests
                    .iter()
                    .map(|path| TestFile {
                        path: path.clone(),
                        framework: Framework::Vitest,
                    })
                    .collect();
                tests.sort();
                prop_assert_eq!(map.tests(), tests);

                for f in 0..repo.plan.funcs.len() {
                    let change = ChangedEntity::entity(repo.path(f), format!("f{f}"));
                    let selection = map.affected(&[change]);
                    let expected = repo.expected(&[f]);
                    covers(&format!("f{f}"), &selection, &expected, &new)?;
                    repo.count(f, &counts);
                    if !selection.tests.is_empty() && selection.tests.len() < repo.tests.len() {
                        counts.hit("some tests only");
                    }
                }
                for file in 0..repo.plan.files {
                    let path = source_path(file);
                    let funcs: Vec<usize> = (0..repo.plan.funcs.len())
                        .filter(|&f| repo.file_of[f] == file)
                        .collect();
                    let expected = repo.expected(&funcs);
                    let selection = map.affected(&[ChangedEntity::file(&path)]);
                    covers(&path, &selection, &expected, &new)?;
                    if !expected.is_empty() {
                        counts.hit("whole file");
                    }
                }
                // A barrel: the tests of every caller that goes through it.
                for e in &repo.edges {
                    let Some(barrel) = &e.barrel else { continue };
                    let callers = match e.from {
                        Caller::Func(f) => repo.reaching(&[f]),
                        test => BTreeSet::from([test]),
                    };
                    let selection = map.affected(&[ChangedEntity::file(barrel)]);
                    covers(barrel, &selection, &repo.tests_of(&callers), &new)?;
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(25, FORMS.map(|f| format!("{f:?}")));
    counts.at_least(100, VIAS.map(|v| format!("{v:?}")));
    counts.at_least(100, ["same file", "whole file", "some tests only"]);
    for change in [Change::Edit, Change::Delete] {
        counts.at_least(10, DECLS.map(|d| format!("{change:?} {d:?}")));
    }
}

#[test]
fn a_change_no_test_loads_selects_nothing() {
    TestRunner::new(config())
        .run(&plan(), |plan| {
            let repo = Generated::new(plan);
            let (old, _) = repo.render(ORPHAN_ID, Change::None);
            let (new, _) = repo.render(ORPHAN_ID, Change::Edit);
            let map = Dir::new(&new).map();
            let edit = diff_entities(ORPHAN, &old[ORPHAN], &new[ORPHAN]);
            prop_assert_eq!(&edit, &[ChangedEntity::entity(ORPHAN, "orphan")]);
            for changes in [edit, vec![ChangedEntity::file(ORPHAN)]] {
                let selection = map.affected(&changes);
                prop_assert_eq!(selection, Selection::default(), "{}", show(&new));
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
}

/// What `map` selects for each function, each file and `extra`.
fn selections(
    map: &TestMap,
    repo: &Generated,
    tree: &Tree,
    extra: &[ChangedEntity],
) -> Vec<Selection> {
    let funcs =
        (0..repo.plan.funcs.len()).map(|f| ChangedEntity::entity(repo.path(f), format!("f{f}")));
    let mut all: Vec<Selection> = funcs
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
            let changed = pick.index(repo.plan.funcs.len());
            let path = repo.path(changed);
            let (old, _) = repo.render(changed, Change::None);
            let dir = Dir::new(&old);
            cache_agrees(&dir, &repo, &old, &[])?;
            // The cache now holds the old scans of a repo that moved on.
            let (new, _) = repo.render(changed, Change::Delete);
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

const SOUP: [&str; 24] = [
    "import", "export", "* as", "{", "}", "(", ")", "[", "]", "...", "=", "=>", "default", "from",
    "'./m0'", "require(", "`${", "const", "function", "/*", "\"", "é", "\0", ";\n",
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
    let tree: Tree = files
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect();
    let map = Dir::new(&tree).map();
    let selection = map.affected(&[ChangedEntity::entity(path, entity)]);
    selection.tests.into_iter().map(|t| t.path).collect()
}

const AB: &str = "export function a() { return 1; }\nexport function b() { return 2; }\n";

/// Bugs the property found: each body reaches both `a` and `b` of `m.ts`.
#[test]
fn members_reached_without_a_plain_reference_are_linked() {
    let cases = [
        // A string or computed subscript next to a plain member.
        "import * as ns from 'M';\ntest('x', () => ns[\"a\"]() + ns.b());",
        "import * as ns from 'M';\ntest('x', () => ns?.['a']() + ns.b());",
        "const ns = require('M');\ntest('x', () => ns['a']() + ns.b());",
        // `require` patterns.
        "const { a = noop, b } = require('M');\ntest('x', () => a() + b());",
        "const { a: x = noop, b } = require('M');\ntest('x', () => x() + b());",
        "const { b, ...rest } = require('M');\ntest('x', () => rest.a() + b());",
        "const { b, /* c */ ...rest } = require('M');\ntest('x', () => rest['a']() + b());",
    ];
    for case in cases {
        for (module, barrel) in [("./m", false), ("./barrel", true)] {
            let test = format!("const noop = () => 0;\n{}\n", case.replace('M', module));
            let files = [
                ("m.ts", AB),
                ("barrel.ts", "export * from './m';\n"),
                ("x.test.ts", test.as_str()),
            ];
            for f in ["a", "b"] {
                assert_eq!(
                    select(&files, "m.ts", f),
                    ["x.test.ts"],
                    "{f} {barrel}: {case}"
                );
            }
        }
    }
    // Used as a whole: any function of the declaring file may be meant.
    for case in [
        "import * as ns from './m';\ntest('x', () => ns[key()]() + ns.b());",
        "const { a: { name }, b } = require('./m');\ntest('x', () => name + b());",
        "const { [key()]: x, b } = require('./m');\ntest('x', () => x() + b());",
    ] {
        let files = [("m.ts", AB), ("x.test.ts", case)];
        for f in ["a", "b"] {
            assert_eq!(select(&files, "m.ts", f), ["x.test.ts"], "{f}: {case}");
        }
    }
}

/// A default value in a `require` pattern is code that runs.
#[test]
fn a_default_in_a_require_pattern_is_a_use() {
    let test = "import { b } from './n';
const { a = b } = require('./m');
test('x', () => a());
";
    let files = [("m.ts", AB), ("n.ts", AB), ("x.test.ts", test)];
    assert_eq!(select(&files, "n.ts", "b"), ["x.test.ts"]);
}

/// The links stay narrow: a function the test doesn't name selects nothing.
#[test]
fn literal_members_do_not_widen_to_the_module() {
    for case in [
        "import * as ns from './m';\ntest('x', () => ns['a']() + ns.a());",
        "const { a = 0 } = require('./m');\ntest('x', () => a());",
        "const { z, ...rest } = require('./m');\ntest('x', () => rest.a());",
    ] {
        let files = [("m.ts", AB), ("x.test.ts", case)];
        assert_eq!(select(&files, "m.ts", "a"), ["x.test.ts"], "{case}");
        assert!(select(&files, "m.ts", "b").is_empty(), "{case}");
    }
}

const N: &str = "export function n() { return 3; }\n";
/// Uses `n.ts` only: a change to `m.ts` never selects it.
const Y_TEST: &str = "import { n } from './n';\ntest('y', () => n());\n";

/// Bodies that use the module `B` as a whole.
const WHOLE_USES: [&str; 3] = [
    "test('x', async () => { const m = await import('B'); return m['a' + '']() });",
    "test('x', () => require('B')['a' + '']());",
    "import * as ns from 'B';\ntest('x', () => ns[key()]() + ns.b());",
];

/// What a change to `entity` of `path` selects in a repo of `m.ts`, `n.ts`,
/// `y.test.ts`, `barrels` and `x.test.ts`, which holds `test`.
fn select_behind(barrels: &[(&str, &str)], test: &str, path: &str, entity: &str) -> Vec<String> {
    let mut files = vec![
        ("m.ts", AB),
        ("n.ts", N),
        ("y.test.ts", Y_TEST),
        ("x.test.ts", test),
    ];
    files.extend(barrels);
    select(&files, path, entity)
}

/// A barrel used as a whole stands for what it re-exports (yonk-hwz5c).
#[test]
fn a_barrel_used_as_a_whole_reaches_what_it_re_exports() {
    let named = |from: &str| format!("export {{ a, b }} from '{from}';\n");
    let star = |from: &str| format!("export * from '{from}';\n");
    for case in WHOLE_USES {
        for inner in [named("./m"), star("./m")] {
            for outer in [named("./one"), star("./one")] {
                let barrels = [("one.ts", inner.as_str()), ("two.ts", outer.as_str())];
                for module in ["./one", "./two"] {
                    let test = case.replace('B', module);
                    let at = format!("{module} {barrels:?}: {test}");
                    let got = select_behind(&barrels, &test, "m.ts", "a");
                    assert_eq!(got, ["x.test.ts"], "{at}");
                    let got = select_behind(&barrels, &test, "n.ts", "n");
                    assert_eq!(got, ["y.test.ts"], "{at}");
                }
            }
        }
    }
}

#[test]
fn a_barrel_used_as_a_whole_reaches_only_what_it_re_exports() {
    // No `ns.b()` here: `b` must come from nowhere else.
    let computed = "import * as ns from './barrel';\ntest('x', () => ns[key()]());";
    let barrels = [("barrel.ts", "export { a } from './m';\n")];
    for case in [WHOLE_USES[0], WHOLE_USES[1], computed] {
        let test = case.replace('B', "./barrel");
        assert_eq!(select_behind(&barrels, &test, "m.ts", "a"), ["x.test.ts"]);
        assert!(
            select_behind(&barrels, &test, "m.ts", "b").is_empty(),
            "{test}"
        );
    }
    // A named import that leaves the repo is no use of the whole barrel.
    let barrels = [(
        "barrel.ts",
        "export * from './m';\nexport { z } from 'zod';\n",
    )];
    let test = "import { z } from './barrel';\ntest('x', () => z());";
    assert!(select_behind(&barrels, test, "m.ts", "a").is_empty());
}

#[test]
fn a_barrel_used_as_a_whole_reaches_every_shape_of_re_export() {
    for barrel in [
        "import { a } from './m';\nexport { a };\n",
        "import { a as c } from './m';\nexport { c as a };\n",
        "export * as ns from './m';\n",
        "import * as ns from './m';\nexport { ns };\n",
    ] {
        for case in WHOLE_USES {
            let test = case.replace('B', "./barrel");
            let got = select_behind(&[("barrel.ts", barrel)], &test, "m.ts", "a");
            assert_eq!(got, ["x.test.ts"], "{barrel}{test}");
        }
    }
}

#[test]
fn cyclic_and_long_barrel_chains_are_followed_to_the_end() {
    let chain: Vec<(String, String)> = (0..40)
        .map(|i| {
            let next = match i {
                39 => "./m".to_string(),
                _ => format!("./b{}", i + 1),
            };
            (
                format!("b{i}.ts"),
                format!("export {{ a }} from '{next}';\n"),
            )
        })
        .collect();
    let chain: Vec<(&str, &str)> = chain
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let stars = [
        ("b0.ts", "export * from './b1';\n"),
        ("b1.ts", "export * from './b0';\nexport * from './m';\n"),
    ];
    let namespaces = [
        (
            "b0.ts",
            "export * as p from './b1';\nexport { x } from './b1';\n",
        ),
        (
            "b1.ts",
            "export * as q from './b0';\nexport { x } from './b0';\nexport { a } from './m';\n",
        ),
    ];
    for barrels in [&chain[..], &stars[..], &namespaces[..]] {
        for case in WHOLE_USES {
            let test = case.replace('B', "./b0");
            let got = select_behind(barrels, &test, "m.ts", "a");
            assert_eq!(got, ["x.test.ts"], "{barrels:?}: {test}");
        }
    }
}

/// An unparseable module may export any name, but hides no other module.
#[test]
fn a_broken_module_behind_a_barrel_does_not_hide_the_others() {
    let barrels = [
        ("broken.ts", "function ("),
        (
            "barrel.ts",
            "export * from './broken';\nexport * from './m';\n",
        ),
    ];
    for case in WHOLE_USES {
        let test = case.replace('B', "./barrel");
        let got = select_behind(&barrels, &test, "m.ts", "a");
        assert_eq!(got, ["x.test.ts"], "{test}");
    }
}
