//! The tokens-saved meter for the other agent views (bead yonk-6osy):
//! agent-mode `yonk outline`, `show`, `context` and `log` each append a view
//! line to `stats.jsonl` with the bytes they printed and an estimate of
//! what the equivalent git command prints, checked here against the real
//! git output in a temp repo. Local git only.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

struct Repo(TempDir);

impl Repo {
    fn new(tag: &str) -> Self {
        let r = Repo(TempDir::new(tag));
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(self.0.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("YONK_AGENT")
            .env_remove("YONK_STATS")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self
            .cmd("git")
            .args(["-c", "commit.gpgsign=false", "-c", "color.ui=never"])
            .args(args)
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn run(&self, mode: &str, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(["--output-mode", mode])
            .args(args)
            .output()
            .unwrap()
    }

    fn yonk(&self, args: &[&str]) -> String {
        let out = self.run("agent", args);
        assert!(
            out.status.success(),
            "yonk {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn stats_file(&self) -> std::path::PathBuf {
        self.0.path().join(".git/yonk/stats.jsonl")
    }

    /// The view lines recorded so far.
    fn views(&self) -> Vec<Value> {
        std::fs::read_to_string(self.stats_file())
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// Run one agent-mode view and return its new view line, checking it
    /// counts exactly the bytes printed.
    fn view(&self, args: &[&str]) -> (String, Value) {
        let before = self.views().len();
        let out = self.yonk(args);
        let views = self.views();
        assert_eq!(views.len(), before + 1, "yonk {args:?} recorded {views:?}");
        let v = views.last().unwrap().clone();
        assert_eq!(v["bytes"].as_u64(), Some(out.len() as u64), "{v}");
        (out, v)
    }
}

/// `est` within `pct` percent of the real `git` output's size.
fn close(name: &str, v: &Value, real: &str, pct: f64) {
    let est = v["git_bytes"].as_u64().unwrap() as f64;
    let real = real.len() as f64;
    assert!(
        (est - real).abs() <= real * pct / 100.0,
        "{name}: estimated {est} bytes, git printed {real}"
    );
}

const APP: &str = "\
import os


def load(path):
    \"\"\"Read a config file and return its lines, stripped.\"\"\"
    with open(path) as fh:
        lines = [line.strip() for line in fh]
    return [line for line in lines if line and not line.startswith('#')]


def parse(lines):
    out = {}
    for line in lines:
        key, _, value = line.partition('=')
        out[key.strip()] = value.strip()
    return out


def config(path):
    return parse(load(path))


class Store:
    def __init__(self, root):
        self.root = root

    def get(self, name):
        return config(os.path.join(self.root, name))

    def names(self):
        return sorted(os.listdir(self.root))
";

const CLI: &str = "\
from app import parse, load


def main(argv):
    cfg = parse(load(argv[1]))
    for key in sorted(cfg):
        print(key, cfg[key])
";

const TEST: &str = "\
from app import parse


def test_parse():
    assert parse(['a = 1']) == {'a': '1'}
";

/// A repo with a few commits (bodies, a rename, a merge).
fn repo(tag: &str) -> Repo {
    let r = Repo::new(tag);
    r.write("app.py", APP);
    r.commit("feat: config loader\n\nReads key = value files and skips comments.\n\nBead: yonk-1");
    r.write("cli.py", CLI);
    r.write("tests/test_app.py", TEST);
    r.commit("feat: cli and a test\n\nAdds a tiny CLI that prints the parsed config.");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("cli.py", &CLI.replace("argv[1]", "argv[-1]"));
    r.commit("fix: take the last argument");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["mv", "tests/test_app.py", "tests/test_config.py"]);
    r.write(
        "app.py",
        &APP.replace("sorted(os.listdir", "list(os.listdir"),
    );
    r.commit("refactor: rename the test\n\nCo-Authored-By: Bot <bot@example.com>");
    r.git(&[
        "merge",
        "-q",
        "--no-ff",
        "side",
        "-m",
        "Merge branch 'side'",
    ]);
    r
}

#[test]
fn outline_and_show_count_the_whole_file() {
    let r = repo("view-tokens-file");
    let (_, v) = r.view(&["outline", "app.py"]);
    assert_eq!(v["view"], "outline");
    let head = APP.replace("sorted(os.listdir", "list(os.listdir");
    assert_eq!(v["git_bytes"].as_u64(), Some(head.len() as u64));
    close("outline", &v, &r.git(&["show", "HEAD:app.py"]), 0.0);

    // Several files, and a revision: every file read whole.
    let (_, v) = r.view(&["outline", "--rev", "HEAD~2", "app.py", "cli.py"]);
    assert_eq!(
        v["git_bytes"].as_u64(),
        Some((APP.len() + CLI.len()) as u64)
    );

    let (out, v) = r.view(&["show", "app.py::parse"]);
    assert_eq!(v["view"], "show");
    assert!(out.contains("def parse(lines):"), "{out}");
    close("show", &v, &r.git(&["show", "HEAD:app.py"]), 0.0);
    assert!(v["git_bytes"].as_u64() > v["bytes"].as_u64(), "{v}");

    // JSON output counts too; a failed lookup records nothing.
    let (_, v) = r.view(&["show", "--json", "app.py::Store.get"]);
    assert_eq!(v["view"], "show");
    let before = r.views().len();
    assert!(!r.run("agent", &["show", "app.py::nope"]).status.success());
    assert_eq!(r.views().len(), before);
}

#[test]
fn context_counts_the_file_and_a_grep_for_callers_and_tests() {
    let r = repo("view-tokens-context");
    let (out, v) = r.view(&["context", "app.py::parse"]);
    assert_eq!(v["view"], "context");
    assert!(out.contains("cli.py::main"), "{out}");
    assert!(out.contains("tests/test_config.py"), "{out}");
    // What an agent runs instead: read the file, grep for the callers,
    // list the test files that mention it.
    let mut real = r.git(&["show", "HEAD:app.py"]);
    real.push_str(&r.git(&["grep", "-n", "parse(", "--", ":!tests", ":!app.py"]));
    real.push_str(&r.git(&["grep", "-n", "return parse(", "--", "app.py"]));
    real.push_str(&r.git(&["grep", "-l", "parse", "--", "tests"]));
    close("context", &v, &real, 25.0);
}

#[test]
fn log_counts_git_log_and_name_status() {
    let r = repo("view-tokens-log");
    let (_, v) = r.view(&["log", "-n", "4"]);
    assert_eq!(v["view"], "log");
    close("log", &v, &r.git(&["log", "-n", "4"]), 10.0);
    assert!(
        v["git_bytes"].as_u64().unwrap() > 2 * v["bytes"].as_u64().unwrap(),
        "{v}"
    );

    let (_, v) = r.view(&["log", "-n", "5", "--entities"]);
    let real = r.git(&[
        "log",
        "-n",
        "5",
        "--name-status",
        "--find-renames",
        "--diff-merges=first-parent",
    ]);
    close("log --entities", &v, &real, 10.0);

    // JSON and entity history are views too.
    r.view(&["log", "--json"]);
    let (_, v) = r.view(&["log", "--", "app.py::Store.names"]);
    assert!(v["git_bytes"].as_u64().unwrap() > 0, "{v}");
}

#[test]
fn human_output_and_yonk_stats_off_record_nothing() {
    let r = repo("view-tokens-off");
    for args in [
        &["outline", "app.py"][..],
        &["show", "app.py::load"],
        &["context", "app.py::load"],
        &["log"],
    ] {
        assert!(r.run("human", args).status.success(), "{args:?}");
        let off = r
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .env("YONK_STATS", "0")
            .args(["--output-mode", "agent"])
            .args(args)
            .output()
            .unwrap();
        assert!(off.status.success(), "{args:?}");
    }
    assert!(!Path::new(&r.stats_file()).exists(), "{:?}", r.views());
    // With all four recorded, `yonk stats` reports tokens saved.
    for args in [
        &["outline", "app.py"][..],
        &["show", "app.py::load"],
        &["context", "app.py::load"],
        &["log"],
    ] {
        r.view(args);
    }
    let stats: Value = serde_json::from_str(r.yonk(&["stats", "--json"]).trim()).unwrap();
    assert_eq!(stats["views"], 4, "{stats}");
    assert!(stats["tokens_saved"].as_u64().unwrap() > 100, "{stats}");
}
