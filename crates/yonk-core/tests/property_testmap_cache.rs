//! A test map built from the scan cache answers like one built without it,
//! whatever happened to the repo or to the cache file in between.
//!
//! The oracle is `TestMap::build(root, None)` on the same tree, so this says
//! nothing about whether a selection is right, only that the cache never
//! changes it.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use serde_json::{json, Value};
use yonk_core::parse::parse_entities;
use yonk_core::verify::{cache_path, diff_entities, ChangedEntity, Selection, TestFile, TestMap};
use yonk_core::Language;

/// 64 cases unless `PROPTEST_CASES` asks for more: 256 take 20 to 42 seconds
/// per test in a debug build, over the 20 second limit for one test, as every
/// step builds the map with and without the cache.
fn config() -> Config {
    let env = Config::default();
    let cases = match std::env::var_os("PROPTEST_CASES") {
        Some(_) => env.cases.max(64),
        None => 64,
    };
    Config {
        cases,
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
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-testmap-cache-{}-{n}", std::process::id());
        let dir = Dir(std::env::temp_dir().join(name));
        fs::create_dir_all(&dir.0).unwrap();
        dir
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let full = self.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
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

// ---- The strategy. ----

/// Every path a repo may hold. The first six are in every initial repo: a
/// source file and its test per language.
const PATHS: &[&str] = &[
    "src/a.ts",
    "tests/a.test.ts",
    "py/a.py",
    "py/test_a.py",
    "go/a/a.go",
    "go/a/a_test.go",
    "src/a.tsx",
    "src/b.ts",
    "src/b.js",
    "tests/b.test.tsx",
    "tests/c.test.js",
    "py/__init__.py",
    "py/b.py",
    "py/test_b.py",
    "go/b/b.go",
    "go/b/b_test.go",
];
const PAIRS: usize = 6;

/// Small numbers that `render` turns into text, so equal bytes recur.
#[derive(Debug, Clone, Copy)]
struct Content {
    /// Write it in the language of another path.
    foreign: bool,
    shape: u8,
    func: u8,
    body: u8,
    target: bool,
}

#[derive(Debug, Clone)]
enum Damage {
    Truncate(Index),
    Insert(Index, &'static str),
    Replace(Vec<u8>),
}

/// Whether to prefer a target path with the same extension.
type Near = bool;

#[derive(Debug, Clone)]
enum Op {
    Edit(Index, Content),
    Add(Index, Content),
    Delete(Index),
    Rename(Index, Index, Near),
    Copy(Index, Index, Near),
    Revert(Index),
    Damage(Index, Damage),
    Runner,
}

fn content() -> impl Strategy<Value = Content> {
    (
        prop::bool::weighted(0.03),
        0u8..8,
        0u8..3,
        0u8..3,
        any::<bool>(),
    )
        .prop_map(|(foreign, shape, func, body, target)| Content {
            foreign,
            shape,
            func,
            body,
            target,
        })
}

fn op() -> impl Strategy<Value = Op> {
    let ix = any::<Index>;
    let junk = vec!["(", "}", "\"", "\0", "`", "'''", "é", "<<<<<<< ours\n"];
    let damage = prop_oneof![
        ix().prop_map(Damage::Truncate),
        (ix(), select(junk)).prop_map(|(at, junk)| Damage::Insert(at, junk)),
        prop::collection::vec(any::<u8>(), 0..40).prop_map(Damage::Replace),
    ];
    prop_oneof![
        3 => (ix(), content()).prop_map(|(i, c)| Op::Edit(i, c)),
        2 => (ix(), content()).prop_map(|(i, c)| Op::Add(i, c)),
        1 => ix().prop_map(Op::Delete),
        3 => (ix(), ix(), any::<Near>()).prop_map(|(i, j, near)| Op::Rename(i, j, near)),
        3 => (ix(), ix(), any::<Near>()).prop_map(|(i, j, near)| Op::Copy(i, j, near)),
        3 => ix().prop_map(Op::Revert),
        3 => (ix(), damage).prop_map(|(i, d)| Op::Damage(i, d)),
        1 => Just(Op::Runner),
    ]
}

/// The contents of the first six paths, and up to three more files.
type Start = (Vec<Content>, Vec<(Index, Content)>);

fn start() -> impl Strategy<Value = Start> {
    (
        prop::collection::vec(content(), PAIRS),
        prop::collection::vec((any::<Index>(), content()), 0..=3),
    )
}

fn ops(max: usize) -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(op(), 1..=max)
}

// ---- The model. ----

fn language(path: &str) -> Language {
    Language::from_path(Path::new(path)).unwrap()
}

fn is_test(path: &str) -> bool {
    path.contains("test")
}

fn render(path: &str, c: Content) -> String {
    let path = match (c.foreign, path.rsplit('.').next()) {
        (false, _) => path,
        (true, Some("py")) => "src/b.js",
        (true, Some("go")) => "py/b.py",
        (true, _) => "go/b/b.go",
    };
    let (n, b) = (c.func, c.body);
    let t = if c.target { "a" } else { "b" };
    match (path.rsplit('.').next(), is_test(path)) {
        (Some("py"), true) => format!(
            "from py.{t} import C, f{n}\n\n\ndef test_f():\n    assert f{n}() == {b}\n\n\n\
             def test_c():\n    assert C().run() == {b}\n"
        ),
        (Some("py"), false) => {
            let head = match c.shape {
                0 | 1 => format!("from py.{t} import f{n} as g\n\n\n"),
                2 => format!("from py.{t} import *\n\n\n"),
                _ => String::new(),
            };
            let tail = match c.shape {
                0 | 1 => "\n\ndef h():\n    return g()\n",
                3 => return format!("total = f{n}({b})\n"),
                4 => "\n\n@register\ndef hook():\n    return f0()\n",
                _ => "",
            };
            let funcs = (0..3)
                .map(|i| {
                    let value = if i == n { b } else { 9 };
                    format!("def f{i}():\n    return {value}\n\n\n")
                })
                .collect::<String>();
            format!(
                "{head}{funcs}class C:\n    def run(self):\n        return f{n}()\n\n    \
                 def stop(self):\n        return {b}\n{tail}"
            )
        }
        (Some("go"), true) => {
            let pkg = if path.starts_with("go/a") { "a" } else { "b" };
            let (import, call) = if pkg == t {
                (String::new(), format!("F{n}()"))
            } else {
                let import = format!("\t\"example.com/app/go/{t}\"\n");
                (import, format!("{t}.F{n}()"))
            };
            format!(
                "package {pkg}\n\nimport (\n\t\"testing\"\n{import})\n\n\
                 func TestF(t *testing.T) {{\n\tif {call} != {b} {{\n\t\tt.Fatal()\n\t}}\n}}\n"
            )
        }
        (Some("go"), false) => {
            let pkg = if path.starts_with("go/a") { "a" } else { "b" };
            let (import, call) = if pkg != t && c.shape < 3 {
                let import = format!("import \"example.com/app/go/{t}\"\n\n");
                (import, format!("{t}.F{n}()"))
            } else {
                (String::new(), b.to_string())
            };
            let funcs = (0..3)
                .map(|i| {
                    let value = if i == n { call.as_str() } else { "9" };
                    format!("func F{i}() int {{\n\treturn {value}\n}}\n\n")
                })
                .collect::<String>();
            format!(
                "package {pkg}\n\n{import}{funcs}type C struct{{}}\n\n\
                 func (c C) Run() int {{\n\treturn F{n}()\n}}\n"
            )
        }
        (_, true) => format!(
            "import {{ C, f{n} }} from '../src/{t}';\n\ntest('f', () => {{\n  \
             expect(f{n}()).toBe({b});\n  expect(new C().run()).toBe({b});\n}});\n"
        ),
        (_, false) => {
            let head = match c.shape {
                0 | 1 => format!("import {{ f{n} as g }} from './{t}';\n\n"),
                2 => format!("export * from './{t}';\n\n"),
                _ => String::new(),
            };
            let tail = match c.shape {
                0 | 1 => "\nexport function h() {\n  return g();\n}\n",
                3 => return format!("total = f{n}({b})\n"),
                // Not valid in `.tsx`, where `<number>` opens an element.
                4 => "\nexport const cast = <number>f0();\n",
                // Not valid in `.js`.
                5 => "\nexport function typed(x: number): number {\n  return f0() + x;\n}\n",
                _ => "",
            };
            let funcs = (0..3)
                .map(|i| {
                    let value = if i == n { b } else { 9 };
                    format!("export function f{i}() {{\n  return {value};\n}}\n\n")
                })
                .collect::<String>();
            format!(
                "{head}{funcs}export class C {{\n  run() {{\n    return f{n}();\n  }}\n\n  \
                 stop() {{\n    return {b};\n  }}\n}}\n{tail}"
            )
        }
    }
}

type Files = BTreeMap<&'static str, Vec<u8>>;

/// A working tree and what it held before.
struct Repo {
    dir: Dir,
    files: Files,
    /// The files before the last operation.
    before: Files,
    /// Every version each path has had, without repeats in a row.
    history: BTreeMap<&'static str, Vec<Vec<u8>>>,
    vitest: bool,
}

impl Repo {
    fn new((pairs, extra): &Start) -> Repo {
        let mut repo = Repo {
            dir: Dir::new(),
            files: Files::new(),
            before: Files::new(),
            history: BTreeMap::new(),
            vitest: false,
        };
        repo.dir
            .write("go.mod", "module example.com/app\n\ngo 1.22\n");
        repo.write_runner();
        for (path, c) in PATHS.iter().zip(pairs) {
            repo.put(path, render(path, *c).into_bytes());
        }
        for (at, c) in extra {
            let path = *at.get(&repo.free());
            repo.put(path, render(path, *c).into_bytes());
        }
        repo.before = repo.files.clone();
        repo
    }

    fn write_runner(&self) {
        let runner = if self.vitest { "vitest" } else { "jest" };
        let text = format!("{{\"devDependencies\": {{\"{runner}\": \"1.0.0\"}}}}\n");
        self.dir.write("package.json", text);
    }

    fn put(&mut self, path: &'static str, bytes: Vec<u8>) {
        self.dir.write(path, &bytes);
        let versions = self.history.entry(path).or_default();
        if versions.last() != Some(&bytes) {
            versions.push(bytes.clone());
        }
        self.files.insert(path, bytes);
    }

    fn remove(&mut self, path: &'static str) -> Vec<u8> {
        fs::remove_file(self.dir.join(path)).unwrap();
        self.files.remove(path).unwrap()
    }

    /// An existing path and a free one, if there are both.
    fn pick(&self, from: &Index, to: &Index, near: Near) -> Option<(&'static str, &'static str)> {
        if self.files.is_empty() {
            return None;
        }
        let from = self.existing(from);
        let mut free = self.free();
        let extension = |path: &str| path.rsplit('.').next().map(str::to_string);
        if near && free.iter().any(|p| extension(p) == extension(from)) {
            free.retain(|p| extension(p) == extension(from));
        }
        (!free.is_empty()).then(|| (from, *to.get(&free)))
    }

    fn free(&self) -> Vec<&'static str> {
        let all = PATHS.iter().copied();
        all.filter(|p| !self.files.contains_key(p)).collect()
    }

    /// Call only if the repo has a file.
    fn existing(&self, at: &Index) -> &'static str {
        let paths: Vec<_> = self.files.keys().copied().collect();
        at.get(&paths)
    }

    /// Apply `op`; one with nothing to work on does nothing.
    fn apply(&mut self, op: &Op, counts: &Counts) {
        self.before = self.files.clone();
        let empty = self.files.is_empty();
        match op {
            Op::Edit(at, c) if !empty => {
                let path = self.existing(at);
                let bytes = render(path, *c).into_bytes();
                counts.hit_if(self.files[path] != bytes, "edit");
                self.put(path, bytes);
            }
            Op::Add(at, c) => {
                let free = self.free();
                if !free.is_empty() {
                    let path = *at.get(&free);
                    self.put(path, render(path, *c).into_bytes());
                    counts.hit("add");
                }
            }
            Op::Delete(at) if !empty => {
                self.remove(self.existing(at));
                counts.hit("delete");
            }
            Op::Rename(from, to, near) => {
                if let Some((from, to)) = self.pick(from, to, *near) {
                    let bytes = self.remove(from);
                    self.put(to, bytes);
                    counts.hit("rename");
                    counts.hit_if(!is_test(from) && is_test(to), "rename source to test");
                    counts.hit_if(language(from) != language(to), "rename across languages");
                }
            }
            Op::Copy(from, to, near) => {
                if let Some((from, to)) = self.pick(from, to, *near) {
                    self.put(to, self.files[from].clone());
                    counts.hit("copy");
                }
            }
            Op::Revert(at) => {
                let old: Vec<(&'static str, Vec<u8>)> = (self.history.iter())
                    .flat_map(|(path, all)| all.iter().map(|v| (*path, v.clone())))
                    .filter(|(path, bytes)| self.files.get(path) != Some(bytes))
                    .collect();
                if !old.is_empty() {
                    let (path, bytes) = at.get(&old).clone();
                    self.put(path, bytes);
                    counts.hit("revert");
                }
            }
            Op::Damage(at, damage) if !empty => {
                let path = self.existing(at);
                let mut bytes = self.files[path].clone();
                match damage {
                    Damage::Truncate(at) => {
                        bytes.truncate(at.index(bytes.len() + 1));
                        counts.hit("truncate");
                    }
                    Damage::Insert(at, junk) => {
                        let at = at.index(bytes.len() + 1);
                        bytes.splice(at..at, junk.bytes());
                        counts.hit("insert junk");
                    }
                    Damage::Replace(with) => {
                        bytes.clone_from(with);
                        counts.hit("garbage");
                    }
                }
                self.put(path, bytes);
            }
            Op::Runner => {
                self.vitest = !self.vitest;
                self.write_runner();
                counts.hit("runner");
            }
            Op::Edit(..) | Op::Delete(_) | Op::Damage(..) => (),
        }
    }

    fn build(&self, cache: Option<&Path>) -> Result<TestMap, TestCaseError> {
        TestMap::build(&self.dir, cache)
            .map_err(|e| TestCaseError::fail(format!("build with {cache:?}: {e}")))
    }

    /// What the cache must hold an entry for.
    fn keys(&self) -> impl Iterator<Item = (Language, Vec<u8>)> + '_ {
        (self.files.iter()).map(|(path, bytes)| (language(path), bytes.clone()))
    }

    /// Count the shapes of the current tree.
    fn count(&self, counts: &Counts) {
        let (mut same, mut across, mut broken, mut binary) = (false, false, false, false);
        for (i, (path, bytes)) in self.files.iter().enumerate() {
            for (other, _) in self.files.iter().skip(i + 1).filter(|(_, b)| *b == bytes) {
                let one = language(path) == language(other);
                same |= one;
                across |= !one;
            }
            match std::str::from_utf8(bytes) {
                Ok(text) => broken |= parse_entities(language(path), text).is_err(),
                Err(_) => binary = true,
            }
        }
        counts.hit_if(same, "same bytes in one language");
        counts.hit_if(across, "same bytes in two languages");
        counts.hit_if(broken, "unparseable file");
        counts.hit_if(binary, "non-UTF-8 file");
    }

    /// Every change worth asking about: each current or just removed file,
    /// each entity it has or had, and what the last operation changed.
    fn changes(&self) -> Vec<ChangedEntity> {
        let mut seen = HashSet::new();
        let text = |files: &Files, path: &str| -> Option<String> {
            String::from_utf8(files.get(path)?.clone()).ok()
        };
        let names = |path: &str, text: &Option<String>| -> BTreeSet<String> {
            let entities = text.as_ref().map(|t| parse_entities(language(path), t));
            let entities = entities.and_then(Result::ok).unwrap_or_default();
            entities.into_iter().map(|e| e.name).collect()
        };
        let mut out = vec![ChangedEntity::file("no/such/file.ts")];
        let paths: BTreeSet<&str> = (self.files.keys().chain(self.before.keys()))
            .copied()
            .collect();
        for path in paths {
            out.push(ChangedEntity::file(path));
            let new = text(&self.files, path);
            let now = names(path, &new);
            out.extend(now.iter().map(|n| ChangedEntity::entity(path, n)));
            if self.files.get(path) == self.before.get(path) {
                continue;
            }
            let old = text(&self.before, path);
            for gone in names(path, &old).difference(&now) {
                out.push(ChangedEntity::entity(path, gone));
                out.push(ChangedEntity::removed_plain_def(path, gone));
            }
            if let (Some(old), Some(new)) = (&old, &new) {
                out.extend(diff_entities(path, old, new));
            }
        }
        out.retain(|c| seen.insert(c.clone()));
        out
    }
}

/// A change, what it selects, and what depends on it directly.
type Answer = (ChangedEntity, Selection, Vec<(String, String)>);

/// Everything a map says about some changes.
#[derive(Debug, PartialEq)]
struct Answers {
    tests: Vec<TestFile>,
    all: Selection,
    each: Vec<Answer>,
}

fn answers(map: &TestMap, changes: &[ChangedEntity]) -> Answers {
    let each = changes.iter().map(|change| {
        let name = change.entity.as_deref().unwrap_or("<module>");
        let selection = map.affected(std::slice::from_ref(change));
        let dependents = map.dependents(&change.path, name);
        (change.clone(), selection, dependents)
    });
    Answers {
        tests: map.tests(),
        all: map.affected(changes),
        each: each.collect(),
    }
}

/// The map built with `cache` gives the answers in `want`.
fn check(
    repo: &Repo,
    cache: &Path,
    changes: &[ChangedEntity],
    want: &Answers,
) -> Result<(), TestCaseError> {
    let got = answers(&repo.build(Some(cache))?, changes);
    prop_assert_eq!(&got.tests, &want.tests);
    prop_assert_eq!(&got.all, &want.all);
    for (got, want) in got.each.iter().zip(&want.each) {
        prop_assert_eq!(got, want);
    }
    Ok(())
}

/// The cache file, which must be whole and hold a version and entries.
fn read_cache(path: &Path) -> Result<Value, TestCaseError> {
    let text = fs::read(path).map_err(|e| TestCaseError::fail(format!("no cache: {e}")))?;
    let cache: Value = serde_json::from_slice(&text)
        .map_err(|e| TestCaseError::fail(format!("corrupt cache: {e}")))?;
    prop_assert!(cache["version"].is_string() && cache["entries"].is_object());
    Ok(cache)
}

fn entry_count(cache: &Value) -> usize {
    cache["entries"].as_object().map_or(0, |e| e.len())
}

/// The same cache with nothing known about any file.
fn emptied(cache: &Value) -> Value {
    let entries = cache["entries"].as_object().into_iter().flatten();
    let entries = entries.map(|(k, _)| (k.clone(), Value::Null));
    json!({
        "version": cache["version"],
        "entries": entries.collect::<serde_json::Map<_, _>>(),
    })
}

// ---- The properties. ----

#[test]
fn cached_build_matches_fresh_after_every_step() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&(start(), ops(5)), |(start, ops)| {
            let mut repo = Repo::new(&start);
            let common = Dir::new();
            let cache = cache_path(&common);
            let mut seen = HashSet::new();
            for op in std::iter::once(None).chain(ops.iter().map(Some)) {
                if let Some(op) = op {
                    repo.apply(op, &counts);
                }
                repo.count(&counts);
                let known = seen.len();
                seen.extend(repo.keys());
                if matches!(op, Some(Op::Revert(_))) && repo.files != repo.before {
                    // Always so: the cache has an entry for every version.
                    prop_assert_eq!(seen.len(), known);
                    counts.hit("revert served by the cache");
                }

                let changes = repo.changes();
                let want = answers(&repo.build(None)?, &changes);
                check(&repo, &cache, &changes, &want)?;
                // One entry per language and content: fewer means two
                // files share a scan they shouldn't.
                prop_assert_eq!(entry_count(&read_cache(&cache)?), seen.len());

                for (prefix, name) in [
                    ("src/", "TypeScript selection"),
                    ("py/", "Python selection"),
                    ("go/", "Go selection"),
                ] {
                    let hit = (want.each.iter())
                        .filter(|(c, ..)| c.path.starts_with(prefix) && c.entity.is_some())
                        .any(|(c, got, _)| got.tests.iter().any(|t| t.path != c.path));
                    counts.hit_if(hit, name);
                }
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(
        3,
        &[
            "delete",
            "garbage",
            "runner",
            "truncate",
            "rename source to test",
        ],
    );
    counts.at_least(
        5,
        &[
            "add",
            "copy",
            "edit",
            "insert junk",
            "rename",
            "rename across languages",
            "revert",
            "revert served by the cache",
            "non-UTF-8 file",
        ],
    );
    counts.at_least(
        15,
        &[
            "same bytes in one language",
            "same bytes in two languages",
            "unparseable file",
        ],
    );
    counts.at_least(
        70,
        &["Go selection", "Python selection", "TypeScript selection"],
    );
}

/// What `damaged_cache_gives_the_same_answers` leaves at the cache path.
enum Bad {
    Bytes(Vec<u8>),
    Directory,
}

#[test]
fn damaged_cache_gives_the_same_answers() {
    let counts = Counts::default();
    let garbage = prop::collection::vec(any::<u8>(), 1..60);
    let strategy = (start(), ops(3), any::<Index>(), garbage);
    TestRunner::new(config())
        .run(&strategy, |(start, ops, cut, garbage)| {
            let mut repo = Repo::new(&start);
            let common = Dir::new();
            let cache = cache_path(&common);
            repo.build(Some(&cache))?;
            for op in &ops {
                repo.apply(op, &counts);
            }
            let changes = repo.changes();
            let want = answers(&repo.build(None)?, &changes);
            check(&repo, &cache, &changes, &want)?;

            let good = fs::read(&cache).unwrap();
            let warm = read_cache(&cache)?;
            let version = &warm["version"];
            let prefix = good[..cut.index(good.len())].to_vec();
            let not_utf8 = [&prefix[..], b"\xff"].concat();
            let nulls = emptied(&warm);
            let older = |version: Value| {
                let mut old = nulls.clone();
                old["version"] = version;
                Bad::Bytes(old.to_string().into_bytes())
            };
            let typed = |entries: Value| {
                let file = json!({ "version": version, "entries": entries });
                Bad::Bytes(file.to_string().into_bytes())
            };
            let wrong: serde_json::Map<_, _> = (warm["entries"].as_object().into_iter().flatten())
                .map(|(k, _)| (k.clone(), json!(5)))
                .collect();
            for (name, bad) in [
                ("truncated cache", Bad::Bytes(prefix)),
                ("garbage cache", Bad::Bytes(garbage)),
                ("non-UTF-8 cache", Bad::Bytes(not_utf8)),
                ("empty cache", Bad::Bytes(Vec::new())),
                ("empty object", Bad::Bytes(b"{}".to_vec())),
                ("wrong entry type", typed(Value::Object(wrong))),
                ("wrong entries type", typed(json!([1]))),
                ("deeply nested", Bad::Bytes(vec![b'['; 20_000])),
                ("older version", older(json!("0123456789abcdef"))),
                ("older version number", older(json!(1))),
                ("directory", Bad::Directory),
            ] {
                fs::remove_file(&cache).unwrap();
                match &bad {
                    Bad::Bytes(bytes) => fs::write(&cache, bytes).unwrap(),
                    Bad::Directory => fs::create_dir(&cache).unwrap(),
                }
                let context = |e: TestCaseError| TestCaseError::fail(format!("{name}: {e}"));
                check(&repo, &cache, &changes, &want).map_err(context)?;
                if matches!(bad, Bad::Bytes(_)) {
                    // The bad file is replaced by a good one.
                    let now = read_cache(&cache).map_err(context)?;
                    prop_assert_eq!(&now["version"], version, "{}", name);
                }
                check(&repo, &cache, &changes, &want).map_err(context)?;
                let left = fs::read_dir(cache.parent().unwrap()).unwrap().count();
                prop_assert_eq!(left, 1, "{}: a temporary file is left", name);
                counts.hit(name);
            }

            // The control: the same entries under the current version are
            // trusted, so the cache is read and the answers show a bad entry.
            let control = common.join("control.json");
            fs::write(&control, nulls.to_string()).unwrap();
            let differs = answers(&repo.build(Some(&control))?, &changes) != want;
            counts.hit_if(differs, "control differs");
            Ok(())
        })
        .unwrap();
    counts.at_least(32, &["control differs"]);
    counts.at_least(
        64,
        &[
            "truncated cache",
            "garbage cache",
            "non-UTF-8 cache",
            "empty cache",
            "empty object",
            "wrong entry type",
            "wrong entries type",
            "deeply nested",
            "older version",
            "older version number",
            "directory",
        ],
    );
}

#[test]
fn roots_sharing_a_cache_do_not_affect_each_other() {
    let counts = Counts::default();
    let steps = prop::collection::vec((any::<bool>(), op()), 1..=4);
    TestRunner::new(config())
        .run(&(start(), start(), steps), |(one, two, steps)| {
            let mut repos = [Repo::new(&one), Repo::new(&two)];
            let common = Dir::new();
            let cache = cache_path(&common);
            let mut seen = HashSet::new();
            for step in std::iter::once(None).chain(steps.iter().map(Some)) {
                if let Some((second, op)) = step {
                    repos[usize::from(*second)].apply(op, &counts);
                }
                for repo in &repos {
                    seen.extend(repo.keys());
                    let changes = repo.changes();
                    let want = answers(&repo.build(None)?, &changes);
                    check(repo, &cache, &changes, &want)?;
                }
                prop_assert_eq!(entry_count(&read_cache(&cache)?), seen.len());
                let [a, b] = &repos;
                let differ = (a.files.iter()).any(|(p, x)| b.files.get(p).is_some_and(|y| x != y));
                counts.hit_if(differ, "same path, other bytes");
                let keys: HashSet<_> = a.keys().collect();
                counts.hit_if(b.keys().any(|k| keys.contains(&k)), "entry used by both");
            }

            // Both at once, each also writing the cache.
            let [a, b] = &repos;
            let (x, y) = std::thread::scope(|s| {
                let x = s.spawn(|| a.build(Some(&cache)));
                let y = b.build(Some(&cache));
                (x.join().unwrap(), y)
            });
            for (repo, map) in [(a, x?), (b, y?)] {
                let changes = repo.changes();
                let want = answers(&repo.build(None)?, &changes);
                prop_assert_eq!(answers(&map, &changes), want);
            }
            prop_assert_eq!(entry_count(&read_cache(&cache)?), seen.len());
            Ok(())
        })
        .unwrap();
    counts.at_least(5, &["add", "copy", "edit", "rename"]);
    counts.at_least(20, &["entry used by both"]);
    counts.at_least(100, &["same path, other bytes"]);
}
