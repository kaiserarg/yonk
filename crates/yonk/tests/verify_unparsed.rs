//! `yonk verify` never leaves out a test because a file on the way to it can't
//! be parsed.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::Command;

/// A temp directory, removed even when an assertion fails.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-guide-at-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        TempDir(dir)
    }

    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Keep the user's and system git config, any outer repository and the CI
/// job's summary out of the commands the test runs.
fn isolate(cmd: &mut Command, home: &Path) {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join(".no-global-config"))
        .env("XDG_CONFIG_HOME", home.join(".config"));
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GITHUB_STEP_SUMMARY",
        "YONK_AGENT",
        "YONK_AGENT_ID",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("YONK_AGENT", "0");
}

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().expect("command runs");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{cmd:?} failed:\n{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

/// A repository holding `files`, committed, with `edits` made afterwards
/// (`None` deletes a file). Returns `yonk verify`'s JSON selection.
fn select(name: &str, files: &[(&str, &str)], edits: &[(&str, Option<&str>)]) -> serde_json::Value {
    let tmp = TempDir::new(name);
    let repo = tmp.0.join("repo");
    let write = |rel: &str, text: &str| {
        let path = repo.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    for (rel, text) in files {
        write(rel, text);
    }
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &["commit", "-qm", "init"],
    ] {
        let mut git = Command::new("git");
        git.current_dir(&repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args);
        isolate(&mut git, &tmp.home());
        run(&mut git);
    }
    for (rel, text) in edits {
        match text {
            Some(text) => write(rel, text),
            None => std::fs::remove_file(repo.join(rel)).unwrap(),
        }
    }
    let mut yonk = Command::new(env!("CARGO_BIN_EXE_yonk"));
    yonk.current_dir(&repo).args(["verify", "--json"]);
    isolate(&mut yonk, &tmp.home());
    serde_json::from_str(&run(&mut yonk)).unwrap()
}

fn selected(report: &serde_json::Value) -> Vec<&str> {
    report["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["path"].as_str().unwrap())
        .collect()
}

type Files<'a> = &'a [(&'a str, &'a str)];

const PACKAGE: (&str, &str) = ("package.json", "{\"devDependencies\":{\"vitest\":\"*\"}}\n");
const DEP_TS: (&str, &str) = ("src/dep.ts", "export function f() { return 1 }\n");
const DEP_TS_TEST: (&str, &str) = (
    "src/dep.test.ts",
    "import { f } from './dep'\ntest('f', () => f())\n",
);
const TS_EDIT: (&str, Option<&str>) = ("src/dep.ts", Some("export function f() { return 2 }\n"));
const INDEX_TS: (&str, &str) = ("src/index.ts", "export { S } from './server'\n");
const S_TEST: (&str, &str) = (
    "src/s.test.ts",
    "import { S } from './index'\ntest('s', () => new S().run())\n",
);

fn case(name: &str, files: Files, edit: (&str, Option<&str>), expected: &[&str]) {
    let report = select(name, files, &[edit]);
    assert_eq!(report["mode"], "selected", "{name}: {report}");
    assert_eq!(selected(&report), expected, "{name}: {report}");
}

#[test]
fn variance_annotations_parse() {
    for (name, class) in [
        (
            "in-out",
            "export class S<in out T> { run() { return f() } }\n",
        ),
        ("in", "export class S<in T> { run() { return f() } }\n"),
        (
            "out-default",
            "export class S<out T extends object = {}, in U = 1> { run() { return f() } }\n",
        ),
        (
            "multiline",
            "export class S<\n  in out T,\n> { run() { return f() } }\n",
        ),
    ] {
        let server = format!("import {{ f }} from './dep'\n{class}");
        // `unrelated.test.ts` shows the file was parsed, not merely distrusted:
        // it reaches `S`'s file but not the change.
        case(
            name,
            &[
                PACKAGE,
                DEP_TS,
                DEP_TS_TEST,
                ("src/server.ts", &server),
                INDEX_TS,
                S_TEST,
                ("src/g.ts", "export function g() { return 1 }\n"),
                (
                    "src/g.test.ts",
                    "import { g } from './g'\ntest('g', () => g())\n",
                ),
            ],
            TS_EDIT,
            &["src/dep.test.ts", "src/s.test.ts"],
        );
    }
}

#[test]
fn a_syntax_error_on_the_path_selects_the_test_behind_it() {
    case(
        "broken-ts",
        &[
            PACKAGE,
            DEP_TS,
            DEP_TS_TEST,
            ("src/server.ts", "import { f } from './dep'\nexport class S { run() { return f() } }\nfunction (((\n"),
            INDEX_TS,
            S_TEST,
        ],
        TS_EDIT,
        &["src/dep.test.ts", "src/s.test.ts"],
    );
    // The import's closing quote is the error.
    case(
        "unterminated-import",
        &[
            PACKAGE,
            DEP_TS,
            DEP_TS_TEST,
            ("src/server.ts", "// the server's file\nimport { f } from './dep\nexport class S { run() { return f() } }\n"),
            INDEX_TS,
            S_TEST,
        ],
        TS_EDIT,
        &["src/dep.test.ts", "src/s.test.ts"],
    );
    let dep_py = ("app/dep.py", "def f():\n    return 1\n");
    let direct_py = (
        "tests/test_dep.py",
        "from app.dep import f\n\ndef test_f():\n    f()\n",
    );
    let via_py = (
        "tests/test_server.py",
        "from app.server import s\n\ndef test_s():\n    s()\n",
    );
    let edit_py = ("app/dep.py", Some("def f():\n    return 2\n"));
    for (name, server) in [
        (
            "broken-py",
            "from app.dep import f\n\ndef s():\n    return f()\n\ndef broken(:\n",
        ),
        (
            "broken-py-renamed",
            "from app.api import g\n\ndef s():\n    return g()\n\ndef broken(:\n",
        ),
    ] {
        case(
            name,
            &[
                dep_py,
                direct_py,
                ("app/api.py", "from app.dep import f as g\n"),
                ("app/server.py", server),
                via_py,
            ],
            edit_py,
            &["tests/test_dep.py", "tests/test_server.py"],
        );
    }
    case(
        "broken-go",
        &[
            ("go.mod", "module x\n"),
            ("dep/dep.go", "package dep\n\nfunc F() int { return 1 }\n"),
            ("dep/dep_test.go", "package dep\n\nimport \"testing\"\n\nfunc TestF(t *testing.T) { F() }\n"),
            ("srv/srv.go", "package srv\n\nimport \"x/dep\"\n\nfunc S() int { return dep.F() }\n\nfunc broken( {\n"),
            ("srv/srv_test.go", "package srv\n\nimport \"testing\"\n\nfunc TestS(t *testing.T) { S() }\n"),
        ],
        ("dep/dep.go", Some("package dep\n\nfunc F() int { return 2 }\n")),
        &["dep/dep_test.go", "srv/srv_test.go"],
    );
    // No import: a name of the same package.
    full(
        "broken-go-same-package",
        &[
            ("go.mod", "module x\n"),
            ("p/dep.go", "package p\n\nfunc F() int { return 1 }\n"),
            ("p/srv.go", "package p\n\nfunc S() int { return F() }\n\nfunc broken( {\n"),
            ("q/q_test.go", "package q\n\nimport (\n\t\"testing\"\n\t\"x/p\"\n)\n\nfunc TestQ(t *testing.T) { p.S() }\n"),
            ("r/r_test.go", "package r\n\nimport \"testing\"\n\nfunc TestR(t *testing.T) {}\n"),
        ],
        ("p/dep.go", Some("package p\n\nfunc F() int { return 2 }\n")),
        2,
        "changed code reaches tests only through p/srv.go, which could not be parsed",
    );
    let java_test = |name: &str, call: &str| {
        format!("package a;\nimport org.junit.jupiter.api.Test;\nclass {name} {{\n  @Test void t() {{ {call} }}\n}}\n")
    };
    case(
        "broken-java",
        &[
            ("pom.xml", "<project/>\n"),
            ("src/main/java/a/Dep.java", "package a;\nclass Dep {\n  static int f() { return 1; }\n}\n"),
            ("src/main/java/a/Server.java", "package a;\nclass Server {\n  static int s() { return Dep.f(); }\n  void broken( {\n}\n"),
            ("src/test/java/a/DepTest.java", &java_test("DepTest", "Dep.f();")),
            ("src/test/java/a/ServerTest.java", &java_test("ServerTest", "Server.s();")),
        ],
        ("src/main/java/a/Dep.java", Some("package a;\nclass Dep {\n  static int f() { return 2; }\n}\n")),
        &["src/test/java/a/DepTest.java", "src/test/java/a/ServerTest.java"],
    );
    case(
        "broken-rust",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"fx\"\nversion = \"0.1.0\"\n",
            ),
            ("src/lib.rs", "pub mod dep;\npub mod server;\n"),
            ("src/dep.rs", "pub fn f() -> i32 {\n    1\n}\n"),
            (
                "src/server.rs",
                "use crate::dep::f;\n\npub fn s() -> i32 {\n    f()\n}\n\nfn broken( {\n",
            ),
            (
                "tests/dep.rs",
                "use fx::dep::f;\n\n#[test]\nfn t() {\n    f();\n}\n",
            ),
            (
                "tests/server.rs",
                "use fx::server::s;\n\n#[test]\nfn t() {\n    s();\n}\n",
            ),
        ],
        ("src/dep.rs", Some("pub fn f() -> i32 {\n    2\n}\n")),
        // server.rs could not be read, so it may hold tests of its own.
        &["src/server.rs", "tests/dep.rs", "tests/server.rs"],
    );
}

#[test]
fn an_unparsed_file_that_links_nothing_changes_nothing() {
    let used = (
        "src/u.test.ts",
        "import { g } from './odd'\ntest('g', () => g())\n",
    );
    case(
        "links-nothing",
        &[
            PACKAGE,
            DEP_TS,
            DEP_TS_TEST,
            (
                "src/odd.ts",
                "export function g() { return 'f dep' }\nfunction (((\n",
            ),
            used,
        ],
        TS_EDIT,
        &["src/dep.test.ts"],
    );
    case(
        "links-nothing-py",
        &[
            ("app/dep.py", "def f():\n    return 1\n"),
            ("app/odd.py", "def g():\n    return 1\n\ndef broken(:\n"),
            (
                "tests/test_dep.py",
                "from app.dep import f\n\ndef test_f():\n    f()\n",
            ),
            (
                "tests/test_odd.py",
                "from app.odd import g\n\ndef test_g():\n    g()\n",
            ),
        ],
        ("app/dep.py", Some("def f():\n    return 2\n")),
        &["tests/test_dep.py"],
    );
}

#[test]
fn a_changed_unparsed_file_selects_what_uses_it() {
    case(
        "changed-ts",
        &[
            PACKAGE,
            DEP_TS,
            DEP_TS_TEST,
            (
                "src/server.ts",
                "export class S { run() { return 1 } }\nfunction (((\n",
            ),
            INDEX_TS,
            S_TEST,
        ],
        (
            "src/server.ts",
            Some("export class S { run() { return 2 } }\nfunction (((\n"),
        ),
        &["src/s.test.ts"],
    );
    case(
        "changed-py",
        &[
            ("app/odd.py", "def g():\n    return 1\n\ndef broken(:\n"),
            (
                "app/use.py",
                "from app.odd import g\n\ndef u():\n    return g()\n",
            ),
            (
                "tests/test_use.py",
                "from app.use import u\n\ndef test_u():\n    u()\n",
            ),
            ("tests/test_other.py", "def test_o():\n    pass\n"),
        ],
        (
            "app/odd.py",
            Some("def g():\n    return 2\n\ndef broken(:\n"),
        ),
        &["tests/test_use.py"],
    );
}

#[test]
fn an_unparsed_test_file_is_selected_by_what_it_names() {
    case(
        "broken-test",
        &[
            PACKAGE,
            DEP_TS,
            DEP_TS_TEST,
            (
                "src/b.test.ts",
                "import { f } from './dep'\ntest('b', () => f()\n",
            ),
        ],
        TS_EDIT,
        &["src/b.test.ts", "src/dep.test.ts"],
    );
}

/// Go reaches a package's symbols by name, so importing it is not using all.
#[test]
fn an_unparsed_go_file_uses_what_it_names_of_a_package() {
    case(
        "go-names",
        &[
            ("go.mod", "module x\n"),
            (
                "dep/dep.go",
                "package dep\n\nfunc F() int { return 1 }\n\nfunc G() int { return 1 }\n",
            ),
            (
                "dep/dep_test.go",
                "package dep\n\nimport \"testing\"\n\nfunc TestG(t *testing.T) { G() }\n",
            ),
            (
                "srv/srv.go",
                "package srv\n\nimport \"x/dep\"\n\nfunc S() int { return dep.F() }\n\nfunc broken( {\n",
            ),
            (
                "srv/srv_test.go",
                "package srv\n\nimport \"testing\"\n\nfunc TestS(t *testing.T) { S() }\n",
            ),
        ],
        (
            "dep/dep.go",
            Some("package dep\n\nfunc F() int { return 1 }\n\nfunc G() int { return 2 }\n"),
        ),
        &["dep/dep_test.go"],
    );
}

/// An import nobody can resolve, in a file that can't be parsed, is as unknown
/// as in one that can.
#[test]
fn an_unknown_import_in_an_unparsed_file_still_counts() {
    case(
        "unknown-import",
        &[
            PACKAGE,
            DEP_TS,
            DEP_TS_TEST,
            (
                "src/odd.ts",
                "import { h } from '#gone/h'\nexport const g = () => h()\nfunction (((\n",
            ),
            (
                "src/u.test.ts",
                "import { g } from './odd'\ntest('g', () => g())\n",
            ),
        ],
        TS_EDIT,
        &["src/dep.test.ts", "src/u.test.ts"],
    );
}

/// The run is the whole suite of `total` test files, and says `reason`.
fn full(name: &str, files: Files, edit: (&str, Option<&str>), total: usize, reason: &str) {
    let report = select(name, files, &[edit]);
    assert_eq!(report["mode"], "full", "{name}: {report}");
    assert_eq!(selected(&report).len(), total, "{name}: {report}");
    assert_eq!(report["reason"], reason, "{name}: {report}");
}

/// A guess may add tests to a selection, never replace the whole suite.
#[test]
fn a_test_reached_only_by_a_guess_runs_everything() {
    let only = |file: &str| {
        format!("changed code reaches tests only through {file}, which could not be parsed")
    };
    let server = (
        "src/server.ts",
        "import { f } from './dep'\nexport class S { run() { return f() } }\nfunction (((\n",
    );
    let g = ("src/g.ts", "export function g() { return 1 }\n");
    let g_test = (
        "src/g.test.ts",
        "import { g } from './g'\ntest('g', () => g())\n",
    );
    let ts = [PACKAGE, DEP_TS, server, INDEX_TS, S_TEST, g, g_test];
    full("guess-only-ts", &ts, TS_EDIT, 2, &only("src/server.ts"));
    let mut both = ts.to_vec();
    both.push(DEP_TS_TEST);
    case(
        "guess-and-real-ts",
        &both,
        TS_EDIT,
        &["src/dep.test.ts", "src/s.test.ts"],
    );

    let dep = ("app/dep.py", "def f():\n    return 1\n");
    let direct = (
        "tests/test_dep.py",
        "from app.dep import f\n\ndef test_f():\n    f()\n",
    );
    let server = (
        "app/server.py",
        "from app.dep import f\n\ndef s():\n    return f()\n\ndef broken(:\n",
    );
    let via = (
        "tests/test_server.py",
        "from app.server import s\n\ndef test_s():\n    s()\n",
    );
    let other = ("tests/test_other.py", "def test_o():\n    pass\n");
    let edit = ("app/dep.py", Some("def f():\n    return 2\n"));
    full(
        "guess-only-py",
        &[dep, server, via, other],
        edit,
        2,
        &only("app/server.py"),
    );
    case(
        "guess-and-real-py",
        &[dep, direct, server, via, other],
        edit,
        &["tests/test_dep.py", "tests/test_server.py"],
    );
    // An unparsed test file is a guess about what it runs, too.
    full(
        "guess-only-test-file",
        &[
            PACKAGE,
            DEP_TS,
            (
                "src/b.test.ts",
                "import { f } from './dep'\ntest('b', () => f()\n",
            ),
            g,
            g_test,
        ],
        TS_EDIT,
        2,
        &only("src/b.test.ts"),
    );
}

/// The unknown-import net links all that tests reach, guesses included: that
/// does not make a guess into a real link.
#[test]
fn the_unknown_import_net_does_not_vouch_for_a_guess() {
    full(
        "guess-behind-net",
        &[
            PACKAGE,
            DEP_TS,
            (
                "src/server.ts",
                "import { f } from './dep'\nexport class S { run() { return f() } }\nfunction (((\n",
            ),
            INDEX_TS,
            S_TEST,
            (
                "src/u.test.ts",
                "import { h } from '#gone/h'\ntest('h', () => h())\n",
            ),
        ],
        TS_EDIT,
        2,
        "changed code reaches tests only through src/server.ts, which could not be parsed",
    );
}

/// `const.py` is in every package: an unparsed file that names `const` means
/// the one its import can reach, not every one.
#[test]
fn an_unparsed_python_file_names_the_near_module() {
    let files: Files = &[
        ("a/const.py", "LIMIT = 1\n"),
        ("b/const.py", "OTHER = 1\n"),
        (
            "a/odd.py",
            "from .const import LIMIT\n\ndef g():\n    return LIMIT\n\ndef broken(:\n",
        ),
        (
            "tests/test_odd.py",
            "from a.odd import g\n\ndef test_g():\n    g()\n",
        ),
        (
            "tests/test_b.py",
            "from b.const import OTHER\n\ndef test_b():\n    assert OTHER\n",
        ),
    ];
    full(
        "near-module",
        files,
        ("a/const.py", Some("LIMIT = 2\n")),
        2,
        "changed code reaches tests only through a/odd.py, which could not be parsed",
    );
    case(
        "far-module",
        files,
        ("b/const.py", Some("OTHER = 2\n")),
        &["tests/test_b.py"],
    );
}
