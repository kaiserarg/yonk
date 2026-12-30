//! The affected-tests guide (`docs/guides/affected-tests.md`) and its script
//! (`docs/guides/affected-tests.sh`) stay true:
//!
//! - `affected_tests_guide_script` runs the script against the built binary.
//! - `guide_commands_exist` checks every `yonk` command and `--flag` the guide
//!   or the script uses.
//! - `script_runs_the_guide_commands` checks the script runs every command the
//!   guide shows.
//! - `guide_numbers_have_links` checks numbers in the guide link to their file.
//! - `what_runs_everything` and `limits_are_as_documented` check the guide's
//!   claims on small repositories.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

const GUIDE: &str = "docs/guides/affected-tests.md";
const SCRIPT: &str = "docs/guides/affected-tests.sh";

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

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

#[cfg(unix)]
#[test]
fn affected_tests_guide_script() {
    // The script's runner is `go test`.
    let Ok(go) = Command::new("go").args(["env", "GOCACHE"]).output() else {
        eprintln!("skipped: go is not installed");
        return;
    };
    let tmp = TempDir::new("script");
    let work = tmp.0.join("work");
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_yonk"));
    let path = std::env::join_paths(std::iter::once(bin.parent().unwrap().to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();

    let mut cmd = Command::new("bash");
    cmd.arg(repo_root().join(SCRIPT))
        .arg(&work)
        .current_dir(&tmp.0)
        .env("PATH", path)
        .env_remove("YONK");
    isolate(&mut cmd, &tmp.home());
    // A fresh HOME would rebuild Go's standard library.
    cmd.env("GOCACHE", String::from_utf8_lossy(&go.stdout).trim());
    let text = run(&mut cmd);

    for want in [
        "Replayed 3 of 3 commits: 2 selected, 0 full, 1 none.",
        "No skipped test failed.",
        "The selection would have run 1 of 2 test files",
        "The selection would have missed no failure.",
        // The two `--why` outputs the guide shows.
        "tax/tax.go:WithTax -> cart/cart.go:Total -> cart/cart_test.go:TestTotal",
        "greet/greet_test.go: not selected",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    assert!(work.join("yonk-learn.json").is_file());

    let guide = read(GUIDE);
    for line in fenced(&guide, "text") {
        assert!(text.contains(line), "the script does not print {line:?}");
    }
}

/// The lines of the guide's fenced blocks in `lang`.
fn fenced<'a>(text: &'a str, lang: &str) -> Vec<&'a str> {
    let mut lines = Vec::new();
    let mut open: Option<&str> = None;
    for line in text.lines() {
        if let Some(info) = line.trim_start().strip_prefix("```") {
            open = match open {
                Some(_) => None,
                None => Some(info),
            };
        } else if open == Some(lang) {
            lines.push(line);
        }
    }
    lines
}

#[test]
fn script_runs_the_guide_commands() {
    let script = read(SCRIPT).replace("\"$YONK\"", "yonk");
    let script: BTreeSet<&str> = script.lines().map(str::trim).collect();
    let guide = read(GUIDE);
    let commands: Vec<&str> = fenced(&guide, "bash")
        .into_iter()
        .filter(|l| l.starts_with("yonk "))
        .collect();
    assert!(!commands.is_empty());
    for command in commands {
        // The script replays its whole history, which is shorter.
        let command = command.replace("--history 50", "--history 3");
        assert!(
            script.contains(command.as_str()),
            "the script does not run {command:?}"
        );
    }
}

fn help(sub: &str) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    if !sub.is_empty() {
        cmd.arg(sub);
    }
    run(cmd.arg("--help"))
}

/// `--base`, `--changed`) -> the bare flag.
fn flag_of(word: &str) -> Option<String> {
    let name: String = word
        .strip_prefix("--")?
        .chars()
        .take_while(|c| c.is_ascii_lowercase() || *c == '-')
        .collect();
    (!name.is_empty()).then(|| format!("--{name}"))
}

#[test]
fn guide_commands_exist() {
    let guide = read(GUIDE);
    let script = read(SCRIPT).replace("\"$YONK\"", "yonk");
    let top = help("");
    let mut flags: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    // Code: fenced lines and inline spans of the guide, lines of the script.
    let mut code: Vec<&str> = fenced(&guide, "bash");
    let mut in_fence = false;
    for line in guide.lines() {
        if line.starts_with("```") {
            in_fence = !in_fence;
        } else if !in_fence {
            code.extend(line.split('`').skip(1).step_by(2));
        }
    }
    code.extend(script.lines());

    // Flags of other tools, named in the comparison.
    let other_tools = [
        "--changed",
        "--findRelatedTests",
        "--changedSince",
        "--onlyChanged",
    ];
    let mut seen = BTreeSet::new();
    for span in code {
        let words: Vec<&str> = span.split_whitespace().collect();
        let sub = words
            .iter()
            .position(|w| *w == "yonk")
            .and_then(|i| words.get(i + 1))
            .filter(|w| w.starts_with(|c: char| c.is_ascii_lowercase()));
        // A bare flag in prose is one of `yonk verify`'s.
        let sub = match sub {
            Some(sub) => *sub,
            None if span.starts_with("--") => "verify",
            None => continue,
        };
        if other_tools.iter().any(|f| span.starts_with(f)) {
            continue;
        }
        assert!(
            top.lines()
                .any(|l| l.split_whitespace().next() == Some(sub)),
            "unknown command `yonk {sub}` in: {span}"
        );
        let accepted = flags
            .entry(sub.to_string())
            .or_insert_with(|| help(sub).split_whitespace().filter_map(flag_of).collect());
        for flag in words.iter().filter_map(|w| flag_of(w)) {
            assert!(
                accepted.contains(&flag),
                "`yonk {sub}` has no {flag}: {span}"
            );
            seen.insert(flag);
        }
    }
    for flag in ["--history", "--learn", "--why", "--junit", "--run-skipped"] {
        assert!(seen.contains(flag), "the guide no longer shows {flag}");
    }
}

/// Paragraphs, list items and table rows outside fenced blocks.
fn chunks(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut in_fence = false;
    for line in text.lines() {
        if line.starts_with("```") {
            in_fence = !in_fence;
            out.push(String::new());
        } else if !in_fence {
            let item = line.starts_with("- ") || line.starts_with('|') || line.starts_with('#');
            if line.is_empty() || item {
                out.push(String::new());
            }
            let last = out.last_mut().unwrap();
            last.push_str(line);
            last.push(' ');
        }
    }
    out
}

/// Whether the prose of a chunk has a number: not one in code, in a link's
/// target or numbering a list.
fn has_number(chunk: &str) -> bool {
    let prose: String = chunk.split('`').step_by(2).collect();
    let mut words = prose.split("](");
    let mut prose = words.next().unwrap_or_default().to_string();
    for rest in words {
        prose.push_str(rest.split_once(')').map_or("", |(_, after)| after));
    }
    prose
        .split_whitespace()
        .filter(|w| !w.strip_suffix('.').is_some_and(|n| n.parse::<u8>().is_ok()))
        .any(|w| w.chars().any(|c| c.is_ascii_digit()))
}

#[test]
fn guide_numbers_have_links() {
    assert!(has_number("saves 40% of the time"));
    assert!(!has_number("1. [Replay](#replay-2) `--history 50`"));
    for chunk in chunks(&read(GUIDE)) {
        assert!(
            !has_number(&chunk) || chunk.contains("bench/verify/"),
            "a number without a link to its file: {chunk}"
        );
    }
    // Relative links resolve.
    let guide = read(GUIDE);
    for target in guide.split("](").skip(1) {
        let target = target.split([')', '#']).next().unwrap();
        if !target.is_empty() && !target.starts_with("https:") {
            let path = repo_root().join("docs/guides").join(target);
            assert!(path.exists(), "broken link {target}");
        }
    }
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

const RATE: (&str, &str) = ("app/rate.py", "def rate():\n    return 2\n");
const RATE_EDIT: (&str, Option<&str>) = ("app/rate.py", Some("def rate():\n    return 3\n"));
const DIRECT: (&str, &str) = (
    "tests/test_direct.py",
    "from app.rate import rate\n\ndef test_rate():\n    assert rate()\n",
);

#[test]
fn what_runs_everything() {
    let base = [
        RATE,
        DIRECT,
        ("data.json", "{}\n"),
        ("app/spare.py", "X = 1\n"),
    ];
    let cases = [
        ("data", ("data.json", Some("[]\n")), "full"),
        ("lockfile", ("poetry.lock", Some("x\n")), "full"),
        ("deleted", ("app/spare.py", None), "full"),
        ("unreached", ("app/spare.py", Some("X = 2\n")), "full"),
        ("docs", ("notes.md", Some("x\n")), "none"),
        ("tooling", ("benchmarks/run.py", Some("print()\n")), "none"),
    ];
    for (name, edit, mode) in cases {
        let report = select(name, &base, &[edit]);
        assert_eq!(report["mode"], mode, "{name}: {report}");
    }
}

/// The guide's limits: in each, a test that depends on the change is left out.
/// When one of these starts to be selected, drop it from the guide.
#[test]
fn limits_are_as_documented() {
    struct Case<'a> {
        name: &'a str,
        files: &'a [(&'a str, &'a str)],
        edit: (&'a str, Option<&'a str>),
        missed: &'a str,
    }
    let cases = [
        Case {
            name: "computed-python",
            files: &[
                RATE,
                DIRECT,
                (
                    "tests/test_name.py",
                    "import importlib\n\ndef test_name():\n    name = \"rate\"\n    assert importlib.import_module(\"app.\" + name).rate() == 2\n",
                ),
            ],
            edit: RATE_EDIT,
            missed: "tests/test_name.py",
        },
        Case {
            name: "computed-typescript",
            files: &[
                ("package.json", "{\"devDependencies\":{\"vitest\":\"*\"}}\n"),
                ("src/eu.ts", "export function rate() {\n  return 2;\n}\n"),
                ("src/load.ts", "export async function load(n: string) {\n  return import(`./${n}`);\n}\n"),
                ("src/load.test.ts", "import { load } from \"./load\";\ntest(\"l\", () => load(\"eu\"));\n"),
                ("src/eu.test.ts", "import { rate } from \"./eu\";\ntest(\"r\", () => rate());\n"),
            ],
            edit: ("src/eu.ts", Some("export function rate() {\n  return 3;\n}\n")),
            missed: "src/load.test.ts",
        },
        Case {
            name: "subprocess-python",
            files: &[
                RATE,
                DIRECT,
                ("app/tool.py", "from app.rate import rate\nprint(rate())\n"),
                (
                    "tests/test_tool.py",
                    "import subprocess, sys\n\ndef test_tool():\n    assert subprocess.check_output([sys.executable, \"-m\", \"app.tool\"])\n",
                ),
            ],
            edit: RATE_EDIT,
            missed: "tests/test_tool.py",
        },
        Case {
            name: "subprocess-go",
            files: &[
                ("go.mod", "module x\n"),
                ("eu/eu.go", "package eu\n\nfunc Rate() int { return 2 }\n"),
                ("eu/eu_test.go", "package eu\n\nimport \"testing\"\n\nfunc TestRate(t *testing.T) { Rate() }\n"),
                ("cmd/main.go", "package main\n\nimport \"x/eu\"\n\nfunc main() { println(eu.Rate()) }\n"),
                (
                    "run/run_test.go",
                    "package run\n\nimport (\n\t\"os/exec\"\n\t\"testing\"\n)\n\nfunc TestRun(t *testing.T) { exec.Command(\"go\", \"run\", \"../cmd\").Run() }\n",
                ),
            ],
            edit: ("eu/eu.go", Some("package eu\n\nfunc Rate() int { return 3 }\n")),
            missed: "run/run_test.go",
        },
        Case {
            name: "service",
            files: &[
                RATE,
                DIRECT,
                (
                    "tests/test_http.py",
                    "from urllib.request import urlopen\n\ndef test_http():\n    assert urlopen(\"http://localhost:8000/rate\").read() == b\"2\"\n",
                ),
            ],
            edit: RATE_EDIT,
            missed: "tests/test_http.py",
        },
        Case {
            name: "pytest-plugins",
            files: &[
                (
                    "app/fx.py",
                    "import pytest\n\n@pytest.fixture\ndef two():\n    return 2\n",
                ),
                ("conftest.py", "pytest_plugins = [\"app.\" + n for n in [\"fx\"]]\n"),
                ("tests/test_fx.py", "def test_fx(two):\n    assert two == 2\n"),
                ("tests/test_direct.py", "from app.fx import two\n\ndef test_two():\n    assert two\n"),
            ],
            edit: (
                "app/fx.py",
                Some("import pytest\n\n@pytest.fixture\ndef two():\n    return 3\n"),
            ),
            missed: "tests/test_fx.py",
        },
        Case {
            name: "parse-error",
            files: &[
                ("package.json", "{\"devDependencies\":{\"vitest\":\"*\"}}\n"),
                ("src/dep.ts", "export function f() { return 1 }\n"),
                ("src/server.ts", "import { f } from './dep'\nexport class S<in out T> { run() { return f() } }\n"),
                ("src/s.test.ts", "import { S } from './server'\ntest('s', () => new S().run())\n"),
                ("src/dep.test.ts", "import { f } from './dep'\ntest('f', () => f())\n"),
            ],
            edit: ("src/dep.ts", Some("export function f() { return 2 }\n")),
            missed: "src/s.test.ts",
        },
        Case {
            name: "java-deleted-class",
            files: &[
                ("pom.xml", "<project/>\n"),
                ("src/main/java/a/Gone.java", "package a;\nclass Gone {\n  static int r() { return 2; }\n}\nclass Other {}\n"),
                ("src/main/java/a/User.java", "package a;\npublic class User {\n  static int r() { return Gone.r(); }\n}\n"),
                ("src/test/java/a/UserTest.java", "package a;\nimport org.junit.jupiter.api.Test;\nclass UserTest {\n  @Test void t() { User.r(); }\n}\n"),
                ("src/test/java/a/OtherTest.java", "package a;\nimport org.junit.jupiter.api.Test;\nclass OtherTest {\n  @Test void t() { new Other(); }\n}\n"),
            ],
            edit: ("src/main/java/a/Gone.java", Some("package a;\nclass Other {}\n")),
            missed: "src/test/java/a/UserTest.java",
        },
    ];
    for case in cases {
        let report = select(case.name, case.files, &[case.edit]);
        let tests = selected(&report);
        assert_eq!(report["mode"], "selected", "{}: {report}", case.name);
        assert!(
            !tests.is_empty() && !tests.contains(&case.missed),
            "{}: {tests:?}",
            case.name
        );
    }
}
