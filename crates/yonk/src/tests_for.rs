//! `yonk tests-for <path>::<entity> [--json | --cmd]`: the tests that reach
//! one function, from the static entity-to-test map (`yonk_core::verify`),
//! so an agent can run them right after editing it. Bead yonk-85m.10.
//!
//! Test ids are the ones `yonk verify --list` prints: the test file path for
//! Vitest, Jest, Bun and pytest (a valid pytest node id), the package (`./dir`,
//! prefixed `module:` outside the repo root module) for `go test`. `--cmd`
//! prints the runner commands `yonk verify` would run, one per line.
//!
//! `<path>` is relative to the current directory or to the repo root; with
//! no `::<entity>` the whole file counts as changed. An entity the file
//! doesn't define widens to the whole file, as in `yonk verify`. Exit codes:
//! 0 listed (possibly nothing), 1 error (bad target, or a path the map has
//! no file for: its tests are unknown, so run them all).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{anyhow, bail, Context, Result};
use clap::Args;
use serde_json::json;
use yonk_core::parse::{canonical, member_keys, parse_entities};
use yonk_core::verify::{ChangedEntity, TestFile, TestMap, MAX_FILE_BYTES};
use yonk_core::{EntityKind, Language};

use crate::verify_cmd::{self, Mode, Plan};

#[derive(Args, Debug)]
pub struct TestsForArgs {
    /// `<path>::<entity>` (members as `Class.member`), or `<path>` for the whole file.
    pub target: String,
    /// Print `{target, tests: [{id, path, framework}]}` as JSON.
    #[arg(long, conflicts_with = "cmd")]
    pub json: bool,
    /// Print runnable commands (`cd <dir> && <runner> <tests>`) instead of ids.
    #[arg(long)]
    pub cmd: bool,
}

pub fn run(args: TestsForArgs) -> Result<ExitCode> {
    match tests_for(&args) {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(err) => {
            eprintln!("yonk tests-for: {err:#}");
            Ok(ExitCode::from(1))
        }
    }
}

fn tests_for(args: &TestsForArgs) -> Result<()> {
    let cwd = std::env::current_dir().context("reading current directory")?;
    let Found {
        root,
        rel,
        entity,
        tests,
    } = find(&cwd, &args.target)?;

    if args.json {
        let items: Vec<_> = tests
            .iter()
            .map(|t| {
                json!({
                    "id": verify_cmd::test_id(&root, t),
                    "path": t.path,
                    "framework": t.framework,
                })
            })
            .collect();
        let out = json!({
            "target": { "path": rel, "entity": entity },
            "tests": items,
        });
        crate::json_out::print(&crate::json_out::stamp("tests-for", out));
    } else if args.cmd {
        for line in command_lines(&root, tests) {
            println!("{line}");
        }
    } else {
        let ids: BTreeSet<String> = tests
            .iter()
            .map(|t| verify_cmd::test_id(&root, t))
            .collect();
        for id in ids {
            println!("{id}");
        }
    }
    Ok(())
}

/// What a target names, and the tests that reach it.
#[derive(Debug)]
struct Found {
    root: PathBuf,
    /// Repo-relative path of the target's file.
    rel: String,
    /// The entity as typed.
    entity: Option<String>,
    tests: Vec<TestFile>,
}

/// Resolve `target`, written in `cwd`, and select its tests.
fn find(cwd: &Path, target: &str) -> Result<Found> {
    let (path, entity) = parse_target(target)?;
    let root = repo_root(cwd);
    let rel = repo_relative(&root, cwd, path);
    // A TS/JS member may be spelled as in the source: `C['k']` is `C.k`.
    let key = entity.map(|e| match defines(&root, &rel, e) {
        true => e.into(),
        false => Language::from_path(Path::new(&rel))
            .and_then(|l| {
                let mut keys = member_keys(l, e).into_iter();
                keys.find(|k| defines(&root, &rel, k))
            })
            .map_or_else(|| canonical(&rel, e), Into::into),
    });
    let tests = select(&root, &rel, key.as_deref())?;
    Ok(Found {
        root,
        rel,
        entity: entity.map(str::to_string),
        tests,
    })
}

/// The tests that reach `entity` of the file at `rel`, or the whole file
/// when there is no entity or the file doesn't define it.
fn select(root: &Path, rel: &str, entity: Option<&str>) -> Result<Vec<TestFile>> {
    let change = match entity {
        Some(name) if defines(root, rel, name) => ChangedEntity::entity(rel, name),
        _ => ChangedEntity::file(rel),
    };
    let map = TestMap::build_cached(root)
        .with_context(|| format!("building the test map of {}", root.display()))?;
    let selection = map.affected(std::slice::from_ref(&change));
    if !selection.unmapped.is_empty() {
        bail!(
            "`{rel}` is not in the test map (missing, or a language it does not cover); \
             its tests are unknown, run them all"
        );
    }
    Ok(selection.tests)
}

/// Whether the file at `rel` parses and defines `entity`. The map can't tell:
/// for Go it takes an unknown name for a deleted one and selects only the code
/// that still mentions it, which is none for a typo.
fn defines(root: &Path, rel: &str, entity: &str) -> bool {
    let path = root.join(rel);
    let Some(lang) = Language::from_path(&path) else {
        return false;
    };
    // The map doesn't scan a larger file, so it knows none of its entities.
    if !std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_FILE_BYTES) {
        return false;
    }
    let Ok(src) = std::fs::read_to_string(&path) else {
        return false;
    };
    parse_entities(lang, &src).is_ok_and(|entities| {
        entities.iter().any(|e| {
            e.name == entity && !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import)
        })
    })
}

/// Split `path::entity` (the entity may itself hold `::`).
fn parse_target(target: &str) -> Result<(&str, Option<&str>)> {
    let (path, entity) = match target.split_once("::") {
        Some((p, e)) => (p, Some(e)),
        None => (target, None),
    };
    if path.is_empty() || entity.is_some_and(str::is_empty) {
        return Err(anyhow!(
            "expected <path>::<entity> or <path>, got `{target}`"
        ));
    }
    Ok((path, entity))
}

/// The repo's top level, or `cwd` outside a git repo.
fn repo_root(cwd: &Path) -> PathBuf {
    Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| PathBuf::from(s.trim_end_matches(['\n', '\r'])))
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| cwd.to_path_buf())
}

/// `path` relative to `root`, with `/` separators: taken relative to `cwd`
/// when that names a file inside the repo, else relative to `root` when that
/// does, else as already repo-relative.
fn repo_relative(root: &Path, cwd: &Path, path: &str) -> String {
    let real_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let rel = [cwd, root].into_iter().find_map(|dir| {
        let file = std::fs::canonicalize(dir.join(path)).ok()?;
        let rel = file.strip_prefix(&real_root).ok()?;
        file.is_file().then(|| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
    });
    rel.unwrap_or_else(|| {
        let mut p = path.replace('\\', "/");
        while let Some(rest) = p.strip_prefix("./") {
            p = rest.to_string();
        }
        p
    })
}

/// One shell line per runner invocation, as `yonk verify` would run them.
fn command_lines(root: &Path, tests: Vec<TestFile>) -> Vec<String> {
    if tests.is_empty() {
        return Vec::new();
    }
    let plan = Plan {
        base: String::new(),
        mode: Mode::Selected,
        reason: None,
        changed: Vec::new(),
        unmapped: Vec::new(),
        total_tests: tests.len(),
        tests,
    };
    verify_cmd::commands(root, &plan)
        .into_iter()
        .map(|c| {
            let run = std::iter::once(c.program.as_str())
                .chain(c.args.iter().map(String::as_str))
                .map(shell_quote)
                .collect::<Vec<_>>()
                .join(" ");
            if c.dir.is_empty() {
                run
            } else {
                format!("cd {} && {run}", shell_quote(&c.dir))
            }
        })
        .collect()
}

/// `s` as one POSIX shell word.
fn shell_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=,:@+%".contains(c));
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn targets_parse() {
        assert_eq!(parse_target("a.ts::f").unwrap(), ("a.ts", Some("f")));
        assert_eq!(parse_target("a.rs::m::f").unwrap(), ("a.rs", Some("m::f")));
        assert_eq!(parse_target("a.ts").unwrap(), ("a.ts", None));
        for bad in ["", "::f", "a.ts::"] {
            assert!(parse_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn shell_words() {
        let cases = [
            ("tests/a.test.ts", "tests/a.test.ts"),
            ("-Dtest=a.B,c.D", "-Dtest=a.B,c.D"),
            ("a b", "'a b'"),
            ("it's", r"'it'\''s'"),
            ("$HOME", "'$HOME'"),
            ("", "''"),
        ];
        for (input, want) in cases {
            assert_eq!(shell_quote(input), want, "{input}");
        }
    }

    #[test]
    fn an_unknown_go_entity_widens_to_the_whole_file() {
        let dir = TempDir::new("tests-for-go-unknown");
        let files = [
            ("go.mod", "module example.com/app\n"),
            ("p/a.go", "package p\n\nfunc F() int { return 1 }\n"),
            (
                "p/a_test.go",
                "package p\n\nimport \"testing\"\n\nfunc TestF(t *testing.T) { F() }\n",
            ),
        ];
        std::fs::create_dir(dir.join("p")).unwrap();
        for (path, text) in files {
            std::fs::write(dir.join(path), text).unwrap();
        }
        let whole = select(&dir, "p/a.go", None).unwrap();
        assert_eq!(whole.len(), 1);
        for unknown in ["Nope", "F.Nope", "F#2"] {
            let got = select(&dir, "p/a.go", Some(unknown)).unwrap();
            assert_eq!(got, whole, "{unknown}");
        }
    }

    #[test]
    fn a_root_relative_path_with_dots_works_from_a_subdirectory() {
        let dir = TempDir::new("tests-for-dots");
        for sub in ["src", "lib", "tests"] {
            std::fs::create_dir(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("lib/a.ts"), "").unwrap();
        let rel = |path| repo_relative(&dir, &dir.join("tests"), path);
        assert_eq!(rel("src/../lib/a.ts"), "lib/a.ts");
        assert_eq!(rel("../lib/a.ts"), "lib/a.ts");
        // The current directory wins over the root.
        std::fs::create_dir(dir.join("tests/lib")).unwrap();
        std::fs::write(dir.join("tests/lib/a.ts"), "").unwrap();
        assert_eq!(rel("lib/a.ts"), "tests/lib/a.ts");
    }
}

/// `tests-for` against `yonk verify`, on generated repos (bead yonk-vm8pi).
/// The generated model's own call graph is the oracle, never `TestMap`.
#[cfg(all(test, unix))]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::process::Stdio;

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

    /// Each of these cases writes a real git repo and runs git and the test
    /// map on it many times, so they default to 32 cases, not 256; a higher
    /// `PROPTEST_CASES` raises that.
    fn repo_config() -> Config {
        let asked = std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|v| v.parse().ok());
        Config {
            cases: asked.unwrap_or(0).max(32),
            ..config()
        }
    }

    const CHILD: &str = "YONK_TESTS_FOR_PROPERTY";

    /// Run `body` in a child process without the caller's git environment
    /// and config, which the code under test hands on to git. `name` is the
    /// calling test's.
    fn isolated(name: &str, body: impl FnOnce()) {
        if std::env::var_os(CHILD).is_some() {
            return body();
        }
        let dir = TempDir::new("tests-for-property");
        std::fs::write(dir.join("empty-config"), "").unwrap();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        for (key, _) in std::env::vars_os() {
            let k = key.to_string_lossy();
            if k.starts_with("GIT") || k.starts_with("YONK") {
                cmd.env_remove(&key);
            }
        }
        let out = cmd
            .args(["--exact", &format!("tests_for::property::{name}")])
            .arg("--nocapture")
            .current_dir(&dir)
            .stdin(Stdio::null())
            .env("GIT_CONFIG_GLOBAL", dir.join("empty-config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("YONK_STATS", "0")
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// How often the cases reached each shape, so no test passes vacuously.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, usize>>);

    impl Counts {
        fn add(&self, key: impl Into<String>) {
            *self.0.borrow_mut().entry(key.into()).or_default() += 1;
        }

        fn floor(&self, key: &str, min: usize) {
            let counts = self.0.borrow();
            let got = counts.get(key).copied().unwrap_or(0);
            assert!(got >= min, "`{key}` {got} times, want {min}: {counts:?}");
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Lang {
        Ts,
        Py,
        Go,
    }

    #[derive(Debug, Clone)]
    struct Func {
        module: usize,
        method: bool,
        /// Later functions only, so there are no call or import cycles.
        calls: BTreeSet<usize>,
    }

    #[derive(Debug, Clone)]
    struct TestSpec {
        /// The module whose package a Go test file is in.
        home: usize,
        calls: BTreeSet<usize>,
    }

    #[derive(Debug, Clone)]
    struct Model {
        lang: Lang,
        jest: bool,
        /// The TS package or Go module is in a subdirectory with a space.
        nested: bool,
        dirs: Vec<usize>,
        funcs: Vec<Func>,
        tests: Vec<TestSpec>,
    }

    fn picks(of: usize) -> impl Strategy<Value = Vec<bool>> {
        prop::collection::vec(prop::bool::weighted(0.3), of)
    }

    fn model() -> impl Strategy<Value = Model> {
        let lang = prop_oneof![Just(Lang::Ts), Just(Lang::Py), Just(Lang::Go)];
        (lang, 2usize..5, 3usize..9, 1usize..4)
            .prop_flat_map(|(lang, modules, funcs, tests)| {
                (
                    Just((lang, modules.min(funcs))),
                    any::<(bool, bool)>(),
                    prop::collection::vec(0usize..3, 4),
                    prop::collection::vec((prop::bool::weighted(0.3), picks(funcs)), funcs),
                    // Often the first package, so that Go packages get several
                    // test files and `-run` lines.
                    prop::collection::vec(
                        (prop_oneof![Just(0usize), 0usize..4], picks(funcs)),
                        tests,
                    ),
                )
            })
            .prop_map(|((lang, modules), (jest, nested), dirs, funcs, tests)| {
                let n = funcs.len();
                let funcs: Vec<Func> = funcs
                    .into_iter()
                    .enumerate()
                    .map(|(i, (method, calls))| Func {
                        module: i * modules / n,
                        method,
                        calls: (i + 1..n).filter(|&j| calls[j]).collect(),
                    })
                    .collect();
                let tests = tests
                    .into_iter()
                    .map(|(home, calls)| {
                        let home = home % modules;
                        // A Go test that called an earlier package from inside
                        // a later one would be an import cycle.
                        let ok = |f: &usize| lang != Lang::Go || funcs[*f].module >= home;
                        let mut calls: BTreeSet<usize> =
                            (0..n).filter(|&f| calls[f]).filter(ok).collect();
                        if calls.is_empty() {
                            calls.extend((0..n).find(ok));
                        }
                        TestSpec { home, calls }
                    })
                    .collect();
                Model {
                    lang,
                    jest,
                    nested,
                    dirs,
                    funcs,
                    tests,
                }
            })
    }

    impl Model {
        fn base(&self) -> &'static str {
            match self.lang {
                Lang::Ts if self.nested => "web app/",
                Lang::Go if self.nested => "my svc/",
                _ => "",
            }
        }

        fn modules(&self) -> usize {
            self.funcs.last().unwrap().module + 1
        }

        /// Module `m`'s directory (ending in `/`) under [`Model::base`].
        fn module_dir(&self, m: usize) -> String {
            match self.lang {
                Lang::Ts => ["src/", "src/deep er/", "it's/"][self.dirs[m]].into(),
                Lang::Py => ["pkg/", "pkg/sub/", "pkg/"][self.dirs[m]].into(),
                Lang::Go => format!("p{m}/"),
            }
        }

        fn module_path(&self, m: usize) -> String {
            let ext = ["ts", "py", "go"][self.lang as usize];
            format!("{}{}mod{m}.{ext}", self.base(), self.module_dir(m))
        }

        fn test_path(&self, t: usize) -> String {
            let base = self.base();
            match self.lang {
                Lang::Ts => format!("{base}tests/it's {t}.test.ts"),
                Lang::Py => format!("tests dir/test_{t}.py"),
                Lang::Go => format!("{base}p{}/t{t}_test.go", self.tests[t].home),
            }
        }

        fn entity(&self, f: usize) -> String {
            let name = if self.lang == Lang::Go { "F" } else { "f" };
            match self.funcs[f].method {
                true => format!("C{f}.{name}{f}"),
                false => format!("{name}{f}"),
            }
        }

        /// Calls to `calls`, written in module `from` (`None`: a TS or
        /// Python test).
        fn calls(&self, calls: &BTreeSet<usize>, from: Option<usize>) -> Vec<String> {
            calls
                .iter()
                .map(|&f| {
                    let func = &self.funcs[f];
                    let pkg = match self.lang {
                        Lang::Go if from != Some(func.module) => format!("p{}.", func.module),
                        _ => String::new(),
                    };
                    match (self.lang, func.method) {
                        (Lang::Go, true) => format!("{pkg}C{f}{{}}.F{f}()"),
                        (Lang::Go, false) => format!("{pkg}F{f}()"),
                        (Lang::Ts, true) => format!("new C{f}().f{f}()"),
                        (Lang::Py, true) => format!("C{f}().f{f}()"),
                        (_, false) => format!("f{f}()"),
                    }
                })
                .collect()
        }

        /// Import lines for `calls` in a file of directory `dir` (under the
        /// base), leaving out module `own`.
        fn imports(&self, calls: &BTreeSet<usize>, dir: &str, own: Option<usize>) -> String {
            let mut by_module: BTreeMap<usize, Vec<String>> = BTreeMap::new();
            for &f in calls {
                let func = &self.funcs[f];
                if Some(func.module) != own {
                    let kind = if func.method { "C" } else { "f" };
                    let names = by_module.entry(func.module).or_default();
                    names.push(format!("{kind}{f}"));
                }
            }
            let mut out = String::new();
            for (m, names) in by_module {
                let names = names.join(", ");
                let target = self.module_dir(m);
                out.push_str(&match self.lang {
                    Lang::Ts => {
                        let up = "../".repeat(dir.matches('/').count());
                        format!("import {{ {names} }} from \"{up}{target}mod{m}\";\n")
                    }
                    Lang::Py => {
                        let package = target.replace('/', ".");
                        format!("from {package}mod{m} import {names}\n")
                    }
                    Lang::Go => format!("import \"example.com/app/p{m}\"\n"),
                });
            }
            out
        }

        /// Module `m`'s source, with the body of `changed` edited.
        fn module_text(&self, m: usize, changed: Option<usize>) -> String {
            let own = || (0..self.funcs.len()).filter(|&f| self.funcs[f].module == m);
            let used: BTreeSet<usize> = own().flat_map(|f| self.funcs[f].calls.clone()).collect();
            let mut out = match self.lang {
                Lang::Go => format!("package p{m}\n\n"),
                _ => String::new(),
            };
            out.push_str(&self.imports(&used, &self.module_dir(m), Some(m)));
            for f in own() {
                let func = &self.funcs[f];
                let mut terms = vec![if changed == Some(f) { "2" } else { "1" }.to_string()];
                terms.extend(self.calls(&func.calls, Some(m)));
                let body = terms.join(" + ");
                out.push_str(&match (self.lang, func.method) {
                    (Lang::Ts, false) => {
                        format!("\nexport function f{f}(): number {{\n  return {body};\n}}\n")
                    }
                    (Lang::Ts, true) => format!(
                        "\nexport class C{f} {{\n  f{f}(): number {{\n    return {body};\n  }}\n}}\n"
                    ),
                    (Lang::Py, false) => format!("\n\ndef f{f}():\n    return {body}\n"),
                    (Lang::Py, true) => {
                        format!("\n\nclass C{f}:\n    def f{f}(self):\n        return {body}\n")
                    }
                    (Lang::Go, false) => format!("\nfunc F{f}() int {{\n\treturn {body}\n}}\n"),
                    (Lang::Go, true) => format!(
                        "\ntype C{f} struct{{}}\n\nfunc (C{f}) F{f}() int {{\n\treturn {body}\n}}\n"
                    ),
                });
            }
            out
        }

        fn test_text(&self, t: usize) -> String {
            let TestSpec { home, calls } = &self.tests[t];
            let from = (self.lang == Lang::Go).then_some(*home);
            let body = self.calls(calls, from).join(" + ");
            let imports = self.imports(calls, "tests/", from);
            match self.lang {
                Lang::Ts => {
                    let globals = if self.jest { "@jest/globals" } else { "vitest" };
                    format!(
                        "import {{ expect, test }} from \"{globals}\";\n{imports}\n\
                         test(\"t{t}\", () => {{\n  expect({body}).toBeGreaterThan(0);\n}});\n"
                    )
                }
                Lang::Py => format!("{imports}\n\ndef test_t{t}():\n    assert {body} > 0\n"),
                Lang::Go => format!(
                    "package p{home}\n\nimport \"testing\"\n{imports}\n\
                     func TestT{t}(t *testing.T) {{\n\tn := {body}\n\tif n < 1 {{\n\t\tt.Fatal()\n\t}}\n}}\n"
                ),
            }
        }

        /// Every file of the repo, in a stable order: modules, then tests.
        fn files(&self) -> Vec<(String, String)> {
            let mut out: Vec<_> = (0..self.modules())
                .map(|m| (self.module_path(m), self.module_text(m, None)))
                .chain((0..self.tests.len()).map(|t| (self.test_path(t), self.test_text(t))))
                .collect();
            let base = self.base();
            match self.lang {
                Lang::Ts => {
                    let runner = if self.jest { "jest" } else { "vitest" };
                    let json = json!({ "devDependencies": { runner: "1.0.0" } });
                    out.push((format!("{base}package.json"), json.to_string()));
                }
                Lang::Py => {
                    out.push(("pkg/__init__.py".into(), String::new()));
                    out.push(("pkg/sub/__init__.py".into(), String::new()));
                }
                Lang::Go => out.push((
                    format!("{base}go.mod"),
                    "module example.com/app\n\ngo 1.21\n".into(),
                )),
            }
            out
        }

        /// The test files whose calls lead to function `f`.
        fn affected(&self, f: usize) -> BTreeSet<String> {
            let mut reaching = BTreeSet::from([f]);
            for i in (0..f).rev() {
                if !self.funcs[i].calls.is_disjoint(&reaching) {
                    reaching.insert(i);
                }
            }
            (0..self.tests.len())
                .filter(|&t| !self.tests[t].calls.is_disjoint(&reaching))
                .map(|t| self.test_path(t))
                .collect()
        }

        fn target(&self, f: usize) -> String {
            let path = self.module_path(self.funcs[f].module);
            format!("{path}::{}", self.entity(f))
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {err}");
    }

    fn write(root: &Path, path: &str, bytes: impl AsRef<[u8]>) {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, bytes).unwrap();
    }

    /// The model's repo on disk, with every file committed.
    fn repo(model: &Model) -> TempDir {
        let dir = TempDir::new("tests-for-repo");
        for (path, text) in model.files() {
            write(&dir, &path, text);
        }
        git(&dir, &["init", "-q"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", "base"]);
        dir
    }

    fn ids(root: &Path, tests: &[TestFile]) -> BTreeSet<String> {
        tests.iter().map(|t| verify_cmd::test_id(root, t)).collect()
    }

    fn paths(tests: &[TestFile]) -> BTreeSet<String> {
        tests.iter().map(|t| t.path.clone()).collect()
    }

    fn found(cwd: &Path, target: &str) -> Vec<TestFile> {
        find(cwd, target)
            .unwrap_or_else(|e| panic!("{target}: {e:#}"))
            .tests
    }

    const NO_TEST: &str = "changed code reaches no test";

    #[test]
    fn a_changed_body_lists_every_test_verify_selects() {
        isolated("a_changed_body_lists_every_test_verify_selects", || {
            let counts = Counts::default();
            TestRunner::new(repo_config())
                .run(&model(), |m| {
                    let dir = repo(&m);
                    for f in 0..m.funcs.len() {
                        let module = m.funcs[f].module;
                        let path = m.module_path(module);
                        write(&dir, &path, m.module_text(module, Some(f)));
                        let target = m.target(f);
                        let listed = found(&dir, &target);
                        let plan = verify_cmd::plan(&dir, "HEAD").unwrap();
                        write(&dir, &path, m.module_text(module, None));

                        let want = m.affected(f);
                        match plan.mode {
                            Mode::Selected => {
                                let verify = ids(&dir, &plan.tests);
                                let got = ids(&dir, &listed);
                                prop_assert!(
                                    verify.is_subset(&got),
                                    "{target}: verify {verify:?}, tests-for {got:?}"
                                );
                                let got = paths(&listed);
                                prop_assert!(
                                    want.is_subset(&got),
                                    "{target}: calls {want:?}, tests-for {got:?}"
                                );
                                counts.add(format!("{:?} selected", m.lang));
                                if m.funcs[f].method {
                                    counts.add(format!("{:?} method", m.lang));
                                }
                            }
                            // No test reaches the change. verify then runs
                            // everything in case the map missed an edge; that
                            // is a fallback, not a selection, and `tests-for`
                            // documents an empty list for it
                            // (`tests/tests_for_cli.rs`).
                            Mode::Full => {
                                prop_assert_eq!(plan.reason.as_deref(), Some(NO_TEST));
                                prop_assert_eq!(&want, &BTreeSet::new(), "{}", target);
                                prop_assert_eq!(&listed, &Vec::new(), "{}", target);
                                counts.add("empty");
                            }
                            Mode::None => prop_assert!(false, "{target}: {plan:?}"),
                        }
                    }
                    Ok(())
                })
                .unwrap();
            for lang in ["Ts", "Py", "Go"] {
                counts.floor(&format!("{lang} selected"), 12);
                counts.floor(&format!("{lang} method"), 3);
            }
            counts.floor("empty", 10);
        });
    }

    /// What replaces a file: its first part, or garbage.
    #[derive(Debug, Clone)]
    enum Damage {
        Cut(prop::sample::Index),
        Garbage(Vec<u8>),
    }

    #[test]
    fn a_damaged_file_lists_every_test_verify_selects() {
        isolated("a_damaged_file_lists_every_test_verify_selects", || {
            let counts = Counts::default();
            let damage = prop_oneof![
                2 => any::<prop::sample::Index>().prop_map(Damage::Cut),
                1 => prop::collection::vec(any::<u8>(), 1..60).prop_map(Damage::Garbage),
            ];
            let cases = (
                model(),
                prop::collection::vec((any::<prop::sample::Index>(), damage), 4),
            );
            TestRunner::new(repo_config())
                .run(&cases, |(m, damages)| {
                    let dir = repo(&m);
                    let files = m.files();
                    let sources = &files[..m.modules() + m.tests.len()];
                    for (which, damage) in damages {
                        let (path, text) = which.get(sources);
                        let bytes = match &damage {
                            Damage::Cut(at) => {
                                let mut at = at.index(text.len());
                                while !text.is_char_boundary(at) {
                                    at -= 1;
                                }
                                text.as_bytes()[..at].to_vec()
                            }
                            Damage::Garbage(bytes) => bytes.clone(),
                        };
                        write(&dir, path, &bytes);
                        let whole = found(&dir, path);
                        let unknown = found(&dir, &format!("{path}::nope"));
                        // Any entity must still resolve without a panic.
                        for f in 0..m.funcs.len() {
                            found(&dir, &format!("{path}::{}", m.entity(f)));
                        }
                        let plan = verify_cmd::plan(&dir, "HEAD").unwrap();
                        write(&dir, path, text);

                        prop_assert_eq!(&unknown, &whole, "{}", path);
                        match plan.mode {
                            Mode::Selected => {
                                let (verify, got) = (ids(&dir, &plan.tests), ids(&dir, &whole));
                                prop_assert!(
                                    verify.is_subset(&got),
                                    "{path} {damage:?}: verify {verify:?}, tests-for {got:?}"
                                );
                                counts.add(match damage {
                                    Damage::Cut(_) => "cut",
                                    Damage::Garbage(_) => "garbage",
                                });
                            }
                            Mode::Full => {
                                prop_assert_eq!(plan.reason.as_deref(), Some(NO_TEST));
                            }
                            // Only the last newline was cut.
                            Mode::None => {
                                prop_assert_eq!(&bytes, text.trim_end().as_bytes());
                            }
                        }
                    }
                    Ok(())
                })
                .unwrap();
            counts.floor("cut", 20);
            counts.floor("garbage", 10);
        });
    }

    #[test]
    fn unknown_entities_widen_and_unknown_files_fail() {
        isolated("unknown_entities_widen_and_unknown_files_fail", || {
            let counts = Counts::default();
            TestRunner::new(repo_config())
                .run(&model(), |m| {
                    let dir = repo(&m);
                    for module in 0..m.modules() {
                        let path = m.module_path(module);
                        let whole = found(&dir, &path);
                        let f = m.funcs.iter().position(|f| f.module == module).unwrap();
                        for f in (0..m.funcs.len()).filter(|&f| m.funcs[f].module == module) {
                            prop_assert!(m.affected(f).is_subset(&paths(&whole)), "{path} {f}");
                        }
                        let numbered = format!("{}#2", m.entity(f));
                        let member = format!("C{f}.nope");
                        for unknown in ["nope", "^", " ", "a::b", &member, &numbered] {
                            let target = format!("{path}::{unknown}");
                            prop_assert_eq!(&found(&dir, &target), &whole, "{}", target);
                            if !whole.is_empty() {
                                counts.add(format!("{:?} widened", m.lang));
                            }
                        }
                    }
                    let real = m.module_path(0);
                    let folder = real.rsplit_once('/').unwrap().0;
                    let missing = format!("{folder}/missing.{}", real.rsplit_once('.').unwrap().1);
                    let config = format!("{}package.json", m.base());
                    for path in [&missing, folder, &config, "go.mod", ".", "..", "/", "a\0b"] {
                        for target in [path.to_string(), format!("{path}::f0")] {
                            prop_assert!(find(&dir, &target).is_err(), "{target:?}");
                            counts.add("unknown file");
                        }
                    }
                    Ok(())
                })
                .unwrap();
            for lang in ["Ts", "Py", "Go"] {
                counts.floor(&format!("{lang} widened"), 30);
            }
            counts.floor("unknown file", 200);
        });
    }

    #[test]
    fn a_target_means_the_same_from_every_directory() {
        isolated("a_target_means_the_same_from_every_directory", || {
            let counts = Counts::default();
            let cases = (model(), any::<prop::sample::Index>());
            TestRunner::new(repo_config())
                .run(&cases, |(m, pick)| {
                    let dir = repo(&m);
                    let f = pick.index(m.funcs.len());
                    let path = m.module_path(m.funcs[f].module);
                    let entity = m.entity(f);
                    let want = found(&dir, &m.target(f));
                    prop_assert!(m.affected(f).is_subset(&paths(&want)));

                    let parent = |p: &str| p.rsplit_once('/').map_or("", |(d, _)| d).to_string();
                    let folders = BTreeSet::from([
                        String::new(),
                        parent(&path),
                        parent(&m.module_path(0)),
                        parent(&m.test_path(0)),
                    ]);
                    for from in &folders {
                        let cwd = dir.join(from);
                        let depth = from.split('/').filter(|p| !p.is_empty()).count();
                        let up = format!("{}{path}", "../".repeat(depth));
                        let mut forms = vec![
                            up.clone(),
                            format!("./{up}"),
                            path.clone(),
                            format!("./{path}"),
                            dir.join(&path).to_str().unwrap().to_string(),
                        ];
                        // Out of the current directory and back in.
                        if let Some(name) = from.rsplit('/').next().filter(|n| !n.is_empty()) {
                            forms.push(format!("../{name}/{up}"));
                        }
                        // Root-relative, through some other directory.
                        for other in folders.iter().filter(|d| !d.is_empty()) {
                            let depth = other.split('/').count();
                            forms.push(format!("{other}/{}{path}", "../".repeat(depth)));
                        }
                        for form in forms {
                            let got = find(&cwd, &format!("{form}::{entity}"));
                            let got = got.map_err(|e| {
                                TestCaseError::fail(format!("{form} in {from:?}: {e:#}"))
                            })?;
                            prop_assert_eq!(&got.rel, &path, "{} in {:?}", form, from);
                            prop_assert_eq!(&got.tests, &want, "{} in {:?}", form, from);
                            if !want.is_empty() {
                                counts.add("listed");
                                if form.contains("..") {
                                    counts.add("dots");
                                }
                                if form.contains(' ') {
                                    counts.add("spaces");
                                }
                            }
                        }
                    }
                    Ok(())
                })
                .unwrap();
            counts.floor("listed", 150);
            counts.floor("dots", 80);
            counts.floor("spaces", 40);
        });
    }

    /// Run `line` in a POSIX shell in `root` with the test runners replaced
    /// by functions that print the directory and arguments they get.
    fn shell(root: &Path, line: &str) -> Vec<String> {
        let script = format!(
            "show() {{ printf '%s\\0' \"$(pwd -P)\" \"$@\"; }}\n\
             npx() {{ show npx \"$@\"; }}\n\
             pytest() {{ show pytest \"$@\"; }}\n\
             go() {{ show go \"$@\"; }}\n{line}\n"
        );
        let out = Command::new("sh")
            .args(["-c", &script])
            .current_dir(root)
            .env_remove("CDPATH")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{line}: {err}");
        let text = String::from_utf8(out.stdout).unwrap();
        let text = text.strip_suffix('\0').expect("a runner ran");
        text.split('\0').map(str::to_string).collect()
    }

    #[test]
    fn cmd_lines_split_back_to_the_test_paths() {
        isolated("cmd_lines_split_back_to_the_test_paths", || {
            let counts = Counts::default();
            TestRunner::new(repo_config())
                .run(&model(), |m| {
                    let dir = repo(&m);
                    let real_root = std::fs::canonicalize(&dir).unwrap();
                    for f in 0..m.funcs.len() {
                        let tests = found(&dir, &m.target(f));
                        let selected = paths(&tests);
                        prop_assert!(m.affected(f).is_subset(&selected));
                        // The selected Go test functions, per package id.
                        let mut funcs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
                        for t in (0..m.tests.len()).filter(|_| m.lang == Lang::Go) {
                            for file in tests.iter().filter(|x| x.path == m.test_path(t)) {
                                let id = verify_cmd::test_id(&dir, file);
                                funcs.entry(id).or_default().insert(format!("TestT{t}"));
                            }
                        }
                        let mut got = BTreeSet::new();
                        // One shell per line: each `cd` starts from the root.
                        for line in command_lines(&dir, tests.clone()) {
                            let words = shell(&dir, &line);
                            let cwd = Path::new(&words[0]).strip_prefix(&real_root).unwrap();
                            let cwd = cwd.to_str().unwrap();
                            let words: Vec<&str> = words[1..].iter().map(String::as_str).collect();
                            if line.contains('\'') && m.lang != Lang::Go {
                                counts.add("quoted");
                            }
                            let args = match (m.lang, words.as_slice()) {
                                (Lang::Ts, ["npx", "--no-install", "vitest", "run", rest @ ..])
                                    if !m.jest =>
                                {
                                    rest
                                }
                                (
                                    Lang::Ts,
                                    ["npx", "--no-install", "jest", "--runTestsByPath", rest @ ..],
                                ) if m.jest => rest,
                                (Lang::Py, ["pytest", rest @ ..]) => rest,
                                (Lang::Go, ["go", "test", rest @ ..]) => rest,
                                _ => return Err(TestCaseError::fail(format!("runner: {words:?}"))),
                            };
                            if m.lang != Lang::Go {
                                for arg in args {
                                    let path = Path::new(cwd).join(arg);
                                    got.insert(path.to_str().unwrap().to_string());
                                }
                                continue;
                            }
                            let (pkgs, run) = match args {
                                [pkgs @ .., "-run", run] => (pkgs, Some(*run)),
                                pkgs => (pkgs, None),
                            };
                            let mut named = BTreeSet::new();
                            for pkg in pkgs {
                                let id = match cwd {
                                    "" => pkg.to_string(),
                                    module => format!("{module}:{pkg}"),
                                };
                                named.extend(funcs.get(&id).cloned().unwrap_or_default());
                                got.insert(id);
                            }
                            if let Some(run) = run {
                                let names = run
                                    .strip_prefix("^(")
                                    .and_then(|r| r.strip_suffix(")$"))
                                    .expect("an anchored list");
                                let names: BTreeSet<String> =
                                    names.split('|').map(str::to_string).collect();
                                prop_assert_eq!(&names, &named, "{}", line);
                                counts.add("go -run");
                            }
                        }
                        let want = match m.lang {
                            Lang::Go => ids(&dir, &tests),
                            _ => selected,
                        };
                        prop_assert_eq!(&got, &want, "{}", m.target(f));
                        if !want.is_empty() {
                            counts.add(format!("{:?} commands", m.lang));
                        }
                    }
                    Ok(())
                })
                .unwrap();
            for lang in ["Ts", "Py", "Go"] {
                counts.floor(&format!("{lang} commands"), 12);
            }
            counts.floor("quoted", 25);
            counts.floor("go -run", 3);
        });
    }

    /// Any text, or text dense in the characters the parsers look at.
    fn text() -> impl Strategy<Value = String> {
        let pieces = prop::sample::select(vec![
            ":", "::", "/", "..", ".", "./", "\\", "'", "\"", " ", "\0", "\n", "$", "#", "-", "é",
            "a", "lib", "a.ts",
        ]);
        let dense = prop::collection::vec(pieces, 0..12).prop_map(|p| p.concat());
        prop_oneof![
            any::<String>(),
            dense.clone(),
            (dense, any::<String>()).prop_map(|(path, entity)| format!("{path}::{entity}")),
        ]
    }

    #[test]
    fn targets_paths_and_words_never_panic() {
        let dir = TempDir::new("tests-for-pure");
        write(&dir, "lib/a.ts", "");
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&text(), |s| {
                match parse_target(&s) {
                    Ok((path, entity)) => {
                        prop_assert!(!path.is_empty() && entity != Some(""));
                        let back = entity.map_or(path.to_string(), |e| format!("{path}::{e}"));
                        prop_assert_eq!(&back, &s);
                        counts.add(if entity.is_some() { "entity" } else { "path" });
                    }
                    Err(_) => {
                        prop_assert!(s.is_empty() || s.starts_with("::") || s.ends_with("::"));
                        counts.add("bad target");
                    }
                }
                for cwd in [dir.to_path_buf(), dir.join("lib"), dir.join("missing")] {
                    repo_relative(&dir, &cwd, &s);
                }
                shell_quote(&s);
                Ok(())
            })
            .unwrap();
        counts.floor("entity", 20);
        counts.floor("path", 60);
        counts.floor("bad target", 5);
    }

    #[test]
    fn quoted_words_survive_a_shell() {
        let word = text().prop_map(|s| s.replace('\0', ""));
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&prop::collection::vec(word, 1..6), |words| {
                let quoted: Vec<String> = words.iter().map(|w| shell_quote(w)).collect();
                let out = Command::new("sh")
                    .args(["-c", &format!("printf '%s\\0' {}", quoted.join(" "))])
                    .output()
                    .unwrap();
                let want: String = words.iter().map(|w| format!("{w}\0")).collect();
                prop_assert_eq!(String::from_utf8(out.stdout).unwrap(), want);
                if words.iter().any(|w| w.contains('\'')) {
                    counts.add("quote");
                }
                Ok(())
            })
            .unwrap();
        counts.floor("quote", 40);
    }
}
