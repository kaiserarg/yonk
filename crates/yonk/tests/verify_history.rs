//! `yonk verify --history N` end to end (bead `yonk-z9wn5.1`): the built
//! binary against a git history made from the TypeScript test map fixture.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use test_support::TempDir;

const GIT_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ATTR_SOURCE",
];

struct Repo {
    base: TempDir,
    dir: PathBuf,
    /// The temp dir of every `yonk` run, so leftovers are visible.
    tmp: PathBuf,
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir);
    for var in GIT_VARS {
        cmd.env_remove(var);
    }
    let out = cmd.output().expect("git is installed");
    assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    String::from_utf8(out.stdout)
        .unwrap()
        .trim_end()
        .to_string()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

impl Repo {
    /// The `ts` fixture (6 test files) committed on `main`.
    fn new(name: &str) -> Repo {
        Repo::of(name, "ts")
    }

    /// The `yonk-core` test map fixture `lang`, committed on `main`.
    fn of(name: &str, lang: &str) -> Repo {
        let base = TempDir::new(&format!("verify-history-{name}"));
        let dir = base.join("repo");
        let tmp = base.join("tmp");
        std::fs::create_dir(&tmp).unwrap();
        let fixture = test_support::manifest_dir().join("../yonk-core/src/verify/fixtures");
        copy_dir(&fixture.join(lang), &dir);
        git(&dir, &["init", "-q", "-b", "main"]);
        let repo = Repo { base, dir, tmp };
        repo.commit("init");
        repo
    }

    /// Root commit, then a narrow change, a config change and a docs change.
    /// Returns the three, oldest first.
    fn with_history(name: &str) -> (Repo, [String; 3]) {
        let repo = Repo::new(name);
        repo.edit("src/math.ts", "let r = 0;", "let r = 0 * 1;");
        let narrow = repo.commit("narrow");
        repo.edit("package.json", "^1.0.0", "^1.1.0");
        let config = repo.commit("config");
        std::fs::write(repo.dir.join("README.md"), "# Docs\n").unwrap();
        let docs = repo.commit("docs");
        (repo, [narrow, config, docs])
    }

    fn edit(&self, path: &str, from: &str, to: &str) {
        let full = self.dir.join(path);
        let text = std::fs::read_to_string(&full).unwrap();
        assert!(text.contains(from), "{path} lacks {from:?}");
        std::fs::write(full, text.replacen(from, to, 1)).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        git(&self.dir, &["add", "-A"]);
        git(&self.dir, &["commit", "-q", "-m", message]);
        git(&self.dir, &["rev-parse", "HEAD"])
    }

    /// Delete the blob of `path` in `commit`, so neither it nor a commit based
    /// on it can be replayed.
    fn lose(&self, commit: &str, path: &str) {
        let blob = git(&self.dir, &["rev-parse", &format!("{commit}:{path}")]);
        let (dir, file) = blob.split_at(2);
        std::fs::remove_file(self.dir.join(".git/objects").join(dir).join(file)).unwrap();
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
        cmd.arg("verify").args(args).current_dir(dir);
        for var in ["TMPDIR", "TMP", "TEMP"] {
            cmd.env(var, &self.tmp);
        }
        for var in GIT_VARS {
            cmd.env_remove(var);
        }
        cmd
    }

    /// A successful run. It must leave no worktree behind.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.command(&self.dir, args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        self.assert_no_worktree();
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let args = [args, &["--json"]].concat();
        serde_json::from_str(&self.ok(&args)).unwrap()
    }

    fn assert_no_worktree(&self) {
        let left: Vec<_> = std::fs::read_dir(&self.tmp).unwrap().collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        let admin = self.dir.join(".git/worktrees");
        assert!(!admin.exists() || std::fs::read_dir(admin).unwrap().count() == 0);
    }

    /// All a run must not change: index bytes, files, HEAD, refs, worktrees.
    fn state(&self) -> (Vec<u8>, BTreeMap<PathBuf, Vec<u8>>, [String; 4]) {
        // First: another git command could refresh the index.
        let index = std::fs::read(self.dir.join(".git/index")).unwrap();
        let mut files = BTreeMap::new();
        read_files(&self.dir, &mut files);
        let head = std::fs::read_to_string(self.dir.join(".git/HEAD")).unwrap();
        let git = |args: &[&str]| git(&self.dir, args);
        let refs = git(&["for-each-ref"]);
        let worktrees = git(&["worktree", "list", "--porcelain"]);
        let commit = git(&["rev-parse", "HEAD"]);
        (index, files, [head, commit, refs, worktrees])
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.base.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    }
}

fn read_files(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path.file_name().unwrap() != ".git" {
                read_files(&path, out);
            }
        } else {
            out.insert(path.clone(), std::fs::read(&path).unwrap());
        }
    }
}

fn close(value: &Value, want: f64) {
    let got = value.as_f64().unwrap_or(f64::NAN);
    assert!((got - want).abs() < 1e-9, "{value} is not {want}");
}

#[test]
fn each_commit_gets_the_selection_verify_makes_for_it() {
    let (repo, [narrow, config, docs]) = Repo::with_history("modes");
    let doc = repo.json(&["--history", "3"]);
    assert_eq!(doc["schema"], "yonk/verify-history");
    let commits = doc["commits"].as_array().unwrap();
    let got: Vec<_> = commits
        .iter()
        .map(|c| (c["commit"].as_str().unwrap(), c["mode"].as_str().unwrap()))
        .collect();
    // Newest first.
    assert_eq!(
        got,
        [
            (docs.as_str(), "none"),
            (config.as_str(), "full"),
            (narrow.as_str(), "selected"),
        ]
    );
    assert_eq!(commits[2]["selected"], 1);
    assert_eq!(commits[2]["total_tests"], 6);

    // By hand: check out each commit in a clone and run verify on it.
    let clone = repo.base.join("clone");
    git(&repo.base, &["clone", "-q", "repo", "clone"]);
    for c in commits {
        let base = c["base"].as_str().unwrap();
        git(&clone, &["checkout", "-q", c["commit"].as_str().unwrap()]);
        let args = ["--json", "--base", base];
        let out = repo.command(&clone, &args).output().unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        let hand: Value = serde_json::from_slice(&out.stdout).unwrap();
        for key in ["base", "mode", "reason", "selected", "total_tests"] {
            assert_eq!(c[key], hand[key], "{key} of {}", c["commit"]);
        }
    }

    let summary = &doc["summary"];
    close(&summary["median_share"], 1.0 / 6.0);
    close(&summary["mean_share"], 7.0 / 18.0);
    assert_eq!(summary["full_runs"], 1);
    assert_eq!(
        summary["top_full_run_reasons"],
        json!([{ "reason": "changed path outside the test map: package.json", "commits": 1 }])
    );
    // Without durations there are no seconds, not zero seconds.
    assert_eq!(summary["median_skipped_seconds"], Value::Null);
    assert_eq!(commits[0]["skipped_seconds"], Value::Null);
    assert_eq!(commits[0]["skipped_unknown"], Value::Null);
    assert_eq!(commits[0]["timed_share"], Value::Null);
}

#[test]
fn a_short_history_says_how_many_commits_it_has() {
    let (repo, _) = Repo::with_history("short");
    let doc = repo.json(&["--history", "50"]);
    let summary = &doc["summary"];
    assert_eq!(summary["requested"], 50);
    assert_eq!(summary["found"], 4);
    assert_eq!(summary["replayed"], 3);
    let root = &doc["commits"][3];
    assert_eq!(root["mode"], Value::Null);
    assert!(root["error"].as_str().unwrap().contains("root commit"));
    // The root commit is not in the averages.
    close(&summary["median_share"], 1.0 / 6.0);

    let text = repo.ok(&["--history", "50"]);
    let first = text.lines().nth(2).unwrap();
    assert!(first.starts_with("**Median: 16.7%"), "{text}");
    for want in [
        "(mean 38.9%)",
        "Replayed 3 of 4 commits: 1 selected, 1 full, 1 none.",
        "50 commits asked for, 4 found.",
        "Test counts are not minutes.",
        "| selected | 1 of 6 | 16.7% |",
        "| not replayed | - | - | `root commit",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
}

/// Staged, unstaged and untracked edits, and a hook that must not run.
fn make_dirty(repo: &Repo) -> PathBuf {
    repo.edit("src/format.ts", "toUpperCase", "toLowerCase");
    git(&repo.dir, &["add", "src/format.ts"]);
    repo.edit("src/format.ts", "toLowerCase", "trim");
    std::fs::write(repo.dir.join("untracked.ts"), "export {};\n").unwrap();
    let marker = repo.base.join("hook-ran");
    let hooks = repo.dir.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\necho ran > '{}'\n", marker.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    marker
}

#[test]
fn the_users_worktree_index_and_refs_are_not_touched() {
    let (repo, _) = Repo::with_history("dirty");
    let marker = make_dirty(&repo);
    let before = repo.state();
    let doc = repo.json(&["--history", "3"]);
    assert_eq!(doc["summary"]["replayed"], 3);
    // The dirty files are no part of any commit's diff.
    assert_eq!(doc["commits"][0]["mode"], "none");
    assert!(before == repo.state(), "the run changed the repo");
    assert!(!marker.exists(), "a hook ran");
}

#[test]
fn a_commit_that_cannot_be_replayed_is_listed_and_left_out() {
    let repo = Repo::new("broken");
    repo.edit("src/math.ts", "let r = 0;", "let r = 0 * 1;");
    repo.commit("oldest");
    repo.edit("src/greet.ts", "hi", "hello");
    let broken = repo.commit("broken");
    repo.edit("src/greet.ts", "hello", "hey");
    repo.commit("needs the broken version as its base");
    repo.edit("src/math.ts", "let r = 0 * 1;", "let r = 0 * 2;");
    repo.commit("newest");

    repo.lose(&broken, "src/greet.ts");

    let marker = make_dirty(&repo);
    let before = repo.state();
    let doc = repo.json(&["--history", "4"]);
    let failed: Vec<bool> = doc["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["error"].is_string())
        .collect();
    assert_eq!(failed, [false, true, true, false], "{doc:#}");
    assert_eq!(doc["commits"][2]["commit"], broken.as_str());
    assert_eq!(doc["commits"][2]["share"], Value::Null);
    assert_eq!(doc["summary"]["replayed"], 2);
    close(&doc["summary"]["mean_share"], 1.0 / 6.0);
    assert!(before == repo.state(), "the run changed the repo");
    assert!(!marker.exists(), "a hook ran");
}

/// What Ctrl-C, CI or `timeout`, and a closed terminal send.
#[cfg(unix)]
const SIGNALS: [&str; 3] = ["INT", "TERM", "HUP"];

/// A signal part way: a `git` first on PATH sends it at the first checkout.
#[cfg(unix)]
#[test]
fn an_interrupted_run_cleans_up() {
    for signal in SIGNALS {
        interrupt_at_checkout(signal);
    }
}

#[cfg(unix)]
fn interrupt_at_checkout(signal: &str) {
    use std::os::unix::fs::PermissionsExt;
    let (repo, _) = Repo::with_history(&format!("interrupt-{signal}"));
    make_dirty(&repo);
    let before = repo.state();
    let path = std::env::var("PATH").unwrap();
    let bin = repo.base.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let shim = bin.join("git");
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *' checkout '*) kill -{signal} $PPID ;; esac\n\
         PATH='{path}'\nexec git \"$@\"\n"
    );
    std::fs::write(&shim, script).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = repo
        .command(&repo.dir, &["--history", "3"])
        .env("PATH", format!("{}:{path}", bin.display()))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{signal}: {}", stderr(&out));
    assert!(stderr(&out).contains("interrupted"), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
    repo.assert_no_worktree();
    assert!(before == repo.state(), "{signal}: the run changed the repo");
}

#[test]
fn junit_seconds_are_summed_and_missing_ones_are_unknown() {
    let (repo, _) = Repo::with_history("junit");
    // `greet.ts` has a case without a time, so all of it is unknown; `cjs.test.js` is in no report.
    let report = repo.write(
        "report.xml",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="vitest tests">
  <testsuite name="tests/add.test.ts" tests="2" time="99">
    <testcase classname="tests/add.test.ts" name="add" time="1"/>
    <testcase classname="tests/add.test.ts" name="add &gt; zero" time="0.5"/>
  </testsuite>
  <testsuite name="tests/fmt.spec.ts">
    <testcase classname="tests/fmt.spec.ts" name="fmt" time="4"/>
  </testsuite>
  <testsuite name="tests/shout.test.ts">
    <testcase classname="tests/shout.test.ts" name="shout" time="2.25"/>
  </testsuite>
  <testsuite name="src/__tests__/greet.ts">
    <testcase classname="src/__tests__/greet.ts" name="greet"/>
    <testcase classname="src/__tests__/greet.ts" name="greet twice" time="3"/>
  </testsuite>
</testsuites>"#,
    );
    let more = repo.write(
        "more.xml",
        r#"<testsuite name="tests/calc.test.ts">
  <testcase name="calc" time="0.5"/>
  <testcase classname="elsewhere" file="gone.test.ts" name="old" time="1.75"/>
</testsuite>"#,
    );
    // `report.xml` twice counts once.
    let args = [
        "--history",
        "3",
        "--junit",
        &report,
        "--junit",
        &more,
        "--junit",
        &report,
    ];
    let doc = repo.json(&args);
    let got: Vec<_> = (0..3)
        .map(|i| {
            let c = &doc["commits"][i];
            (
                c["mode"].as_str().unwrap(),
                c["skipped_seconds"].as_f64().unwrap(),
                c["skipped_unknown"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [("none", 8.25, 2), ("full", 0.0, 0), ("selected", 4.25, 2)]
    );
    close(&doc["summary"]["median_skipped_seconds"], 4.25);
    // 8.25 s of 13: `greet.ts` and `gone.test.ts` only add to the total.
    close(&doc["summary"]["timed_share"], 8.25 / 13.0);
    assert_eq!(doc["summary"]["unknown_seconds_commits"], 0);
    for c in doc["commits"].as_array().unwrap() {
        close(&c["timed_share"], 8.25 / 13.0);
        assert_eq!(c["timed_tests"], 4);
    }

    let text = repo.ok(&args);
    for want in [
        "Median at least 4.2 s of tests skipped per commit",
        "63.5% of the time in the JUnit reports is matched to a known test file",
        "| 1 of 6 | 16.7% | at least 4.2 s | 2 |",
        "| 100.0% | 0.0 s | 0 |",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
    assert!(!text.contains("not minutes"), "{text}");
}

#[test]
fn durations_that_match_nothing_are_unknown_not_zero() {
    let (repo, _) = Repo::with_history("unmatched");
    let report = repo.write(
        "report.xml",
        r#"<testsuite><testcase file="gone.test.ts" name="old" time="2"/></testsuite>"#,
    );
    let args = ["--history", "3", "--junit", &report];
    let doc = repo.json(&args);
    let commits = doc["commits"].as_array().unwrap();
    let got: Vec<_> = commits
        .iter()
        .map(|c| (&c["mode"], &c["skipped_seconds"], &c["skipped_unknown"]))
        .collect();
    assert_eq!(
        got,
        [
            (&json!("none"), &Value::Null, &json!(6)),
            (&json!("full"), &json!(0.0), &json!(0)),
            (&json!("selected"), &Value::Null, &json!(5)),
        ]
    );
    assert_eq!(doc["summary"]["unknown_seconds_commits"], 2);
    close(&doc["summary"]["timed_share"], 0.0);

    let out = repo.command(&repo.dir, &args).output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let warning = "no test case in the JUnit reports matches";
    assert!(stderr(&out).contains(warning), "{}", stderr(&out));
    let text = String::from_utf8(out.stdout).unwrap();
    for want in [
        "2 commits left out of the seconds",
        "| 0 of 6 | 0.0% | unknown | 6 |",
        "| 1 of 6 | 16.7% | unknown | 5 |",
        "| 100.0% | 0.0 s | 0 |",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
}

#[test]
fn bad_input_is_refused_before_a_worktree_exists() {
    let (repo, _) = Repo::with_history("refused");
    let bad = repo.write("bad.xml", "<testsuites><testcase");
    let run = |args: &[&str], env: Option<(&str, &Path)>| {
        let mut cmd = repo.command(&repo.dir, args);
        cmd.envs(env);
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
        repo.assert_no_worktree();
        stderr(&out)
    };
    let err = run(&["--history", "3", "--junit", &bad], None);
    assert!(err.contains("bad.xml"), "{err}");
    let git_dir = repo.dir.join(".git");
    let err = run(&["--history", "3"], Some(("GIT_DIR", &git_dir)));
    assert!(err.contains("GIT_DIR"), "{err}");
    run(&["--history", "0"], None);
    run(&["--history", "3", "--base", "main"], None);
    run(&["--junit", &bad], None);
}

#[test]
fn a_shallow_clone_replays_what_it_has() {
    let (repo, _) = Repo::with_history("shallow");
    let url = format!("file://{}", repo.dir.display());
    let clone = repo.base.join("clone");
    git(&repo.base, &["clone", "-q", "--depth", "2", &url, "clone"]);
    let args = ["--history", "5", "--json"];
    let out = repo.command(&clone, &args).output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["summary"]["shallow"], true);
    assert_eq!(doc["summary"]["found"], 2);
    assert_eq!(doc["summary"]["replayed"], 1);
    assert_eq!(doc["commits"][0]["mode"], "none");
    let error = doc["commits"][1]["error"].as_str().unwrap();
    assert!(error.contains("shallow"), "{error}");
}

#[test]
fn a_merge_commit_is_compared_with_its_first_parent() {
    let repo = Repo::new("merge");
    git(&repo.dir, &["checkout", "-q", "-b", "side"]);
    repo.edit("src/math.ts", "let r = 0;", "let r = 0 * 1;");
    let side = repo.commit("side");
    git(&repo.dir, &["checkout", "-q", "main"]);
    repo.edit("package.json", "^1.0.0", "^1.1.0");
    let main = repo.commit("config on main");
    git(&repo.dir, &["merge", "-q", "--no-ff", "--no-edit", "side"]);

    let doc = repo.json(&["--history", "2"]);
    let commits = &doc["commits"];
    assert_eq!(commits[0]["base"], main.as_str());
    assert_eq!(commits[0]["mode"], "selected");
    assert_eq!(commits[0]["selected"], 1);
    // The side branch's own commit is not on the first-parent line.
    assert_eq!(commits[1]["commit"], main.as_str());
    assert_ne!(commits[1]["commit"], side.as_str());
}

/// `--run-skipped`, with a `pytest` shim on `PATH` or the real `cargo`.
#[cfg(unix)]
mod run_skipped {
    use super::*;

    const RING: &str = "tests/test_ring.py";
    const CLEAN: &str = "No skipped test failed";

    /// The `py` fixture with one more commit, which selects only
    /// `tests/test_area.py`, and a [`shim`] with `body`. Returns the commit.
    fn python(name: &str, body: &str) -> (Repo, String) {
        let repo = Repo::of(name, "py");
        repo.edit("app/core.py", "return PI * r * r", "return PI * r ** 2");
        let commit = repo.commit("square");
        shim(&repo, body);
        (repo, commit)
    }

    /// A `pytest` that logs its arguments, runs `body`, then reports the
    /// `ok`, `bad` and `skip` cases that `cases <file>` names for each of its
    /// `$n` files, and exits as pytest does. `body` can redefine `cases`.
    fn shim(repo: &Repo, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let bin = repo.base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = repo.base.join("runner.log");
        let script = r#"#!/bin/sh
echo "$*" >> 'LOG'
n=0; code=5; files=; report=
for arg in "$@"; do
  case $arg in --junitxml=*) report=${arg#*=};; *.py) n=$((n+1)); files="$files $arg";; esac
done
put() { echo "<testcase classname='m' name='$1' file='$file'>$2</testcase>" >> "$report"; }
ok() { put "$1"; [ $code = 1 ] || code=0; }
bad() { put "$1" '<failure/>'; code=1; }
skip() { put "$1" '<skipped/>'; }
cases() { ok other; }
BODY
echo '<testsuite>' > "$report"
for file in $files; do cases "$file"; done
echo '</testsuite>' >> "$report"
exit $code
"#;
        let script = script
            .replace("LOG", log.to_str().unwrap())
            .replace("BODY", body);
        let path = bin.join("pytest");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn log(repo: &Repo) -> Vec<String> {
        let text = std::fs::read_to_string(repo.base.join("runner.log")).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    /// Run it. Whatever happens, no worktree is left and the repo is as before.
    fn run_on(repo: &Repo, path: &str, args: &[&str]) -> Output {
        let before = repo.state();
        let mut cmd = repo.command(&repo.dir, args);
        let out = cmd.env("PATH", path).output().unwrap();
        repo.assert_no_worktree();
        assert!(before == repo.state(), "the run changed the repo");
        out
    }

    fn run(repo: &Repo, args: &[&str]) -> Output {
        let path = std::env::var("PATH").unwrap();
        let path = format!("{}:{path}", repo.base.join("bin").display());
        run_on(repo, &path, args)
    }

    /// The JSON and Markdown of `--history n --run-skipped`; both exit `code`.
    fn reports(repo: &Repo, n: &str, code: i32) -> (Value, String) {
        let args = ["--history", n, "--run-skipped"];
        let json = run(repo, &[&args[..], &["--json"]].concat());
        assert_eq!(json.status.code(), Some(code), "{}", stderr(&json));
        let text = run(repo, &args);
        assert_eq!(text.status.code(), Some(code), "{}", stderr(&text));
        (
            serde_json::from_slice(&json.stdout).unwrap(),
            String::from_utf8(text.stdout).unwrap(),
        )
    }

    #[test]
    fn a_skipped_test_that_the_change_breaks_is_missed() {
        let body = "cases() {
  case $1 in *test_ring.py) grep -qF 'r ** 2' app/core.py && bad ring && return;; esac
  ok other
}";
        let (repo, commit) = python("missed", body);
        let (doc, text) = reports(&repo, "1", 1);
        assert_eq!(doc["commits"][0]["commit"], commit.as_str());
        assert_eq!(doc["commits"][0]["mode"], "selected");
        assert_eq!(
            doc["commits"][0]["skipped_tests"],
            json!({
                "ran": 3, "missed": [{ "test": RING, "cases": ["m::ring"] }], "failed_before": [], "not_run": [], "error": null
            })
        );
        assert_eq!(
            doc["summary"]["skipped_tests"],
            json!({ "ran": 3, "missed": 1, "failed_before": 0, "not_run": 0, "errors": 0 })
        );
        let line = format!("#### Missed\n\n- `{}`: `{RING}`: `m::ring`\n", &commit[..10]);
        assert!(text.contains(&line), "{text}");
        assert!(!text.contains(CLEAN), "{text}");
        // The selected test is not run.
        assert!(!log(&repo).iter().any(|l| l.contains("test_area")));
    }

    #[test]
    fn a_test_that_fails_on_the_parent_too_is_not_missed() {
        let body = "cases() { case $1 in *test_ring.py) bad ring;; *) ok other;; esac; }";
        let (repo, commit) = python("before", body);
        let (doc, text) = reports(&repo, "1", 0);
        assert_eq!(
            doc["commits"][0]["skipped_tests"],
            json!({
                "ran": 3, "missed": [], "failed_before": [{ "test": RING, "cases": ["m::ring"] }], "not_run": [], "error": null
            })
        );
        let title = "#### Already failing on the parent";
        let line = format!("{title}\n\n- `{}`: `{RING}`: `m::ring`\n", &commit[..10]);
        assert!(text.contains(&line), "{text}");
        assert!(!text.contains("#### Missed"), "{text}");
        assert!(text.contains("No skipped test failed that passes on the parent."));
    }

    #[test]
    fn tests_that_cannot_run_are_errors_and_never_a_pass() {
        for (name, body, want) in [
            ("exit4", "echo 'usage: bad option'; exit 4", "usage: bad option"),
            ("exit5", "exit 5", "no test is known to have run"),
        ] {
            let (repo, commit) = python(name, body);
            let (doc, text) = reports(&repo, "1", 1);
            all_not_run(&doc, want);
            assert!(text.contains("#### Could not run"), "{text}");
            assert!(text.contains(&format!("- `{}`: `{RING}`: ", &commit[..10])));
            assert!(!text.contains(CLEAN), "{text}");
        }
    }

    fn all_not_run(doc: &Value, want: &str) {
        let tests = &doc["commits"][0]["skipped_tests"];
        assert_eq!(tests["ran"], 0, "{tests:#}");
        assert_eq!(tests["missed"], json!([]));
        let not_run = tests["not_run"].as_array().unwrap();
        assert_eq!(not_run.len(), 3, "{tests:#}");
        for entry in not_run {
            let reason = entry["reason"].as_str().unwrap();
            assert!(reason.contains(want), "{reason}");
        }
    }

    #[test]
    fn a_missing_runner_is_an_error() {
        let (repo, _) = python("no-runner", "exit 0");
        // Only git, wherever it is installed.
        let only = repo.base.join("only-git");
        std::fs::create_dir(&only).unwrap();
        let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("git"))
            .find(|git| git.is_file())
            .unwrap();
        std::os::unix::fs::symlink(git, only.join("git")).unwrap();
        let args = ["--history", "1", "--run-skipped", "--json"];
        let out = run_on(&repo, only.to_str().unwrap(), &args);
        assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
        let doc = serde_json::from_slice(&out.stdout).unwrap();
        all_not_run(&doc, "starting pytest (is it installed?)");
    }

    #[test]
    fn a_failure_of_the_batch_only_is_not_a_pass() {
        let (repo, _) = python("batch", "[ $n -lt 2 ] || exit 1");
        let (doc, text) = reports(&repo, "1", 1);
        let tests = &doc["commits"][0]["skipped_tests"];
        assert_eq!(tests["ran"], 0, "{tests:#}");
        let not_run = tests["not_run"].as_array().unwrap();
        assert_eq!(not_run.len(), 1, "{tests:#}");
        assert!(not_run[0]["test"].as_str().unwrap().contains(RING));
        assert_eq!(not_run[0]["reason"], "fails only together with others");
        assert!(!text.contains(CLEAN), "{text}");
    }

    /// `test_ring.py` fails in the batch and passes alone, beside a real miss.
    #[test]
    fn a_miss_does_not_hide_another_files_failure_in_the_batch() {
        let body = "cases() {
  case $1 in
    *test_ring.py) if [ $n -gt 1 ]; then bad ring; else ok ring; fi;;
    *) if grep -qF 'r ** 2' app/core.py; then bad other; else ok other; fi;;
  esac
}";
        let (repo, _) = python("batch-and-miss", body);
        let (doc, _) = reports(&repo, "1", 1);
        let tests = &doc["commits"][0]["skipped_tests"];
        assert_eq!(tests["missed"].as_array().unwrap().len(), 2, "{tests:#}");
        let why = "fails only together with others";
        let not_run = json!([{ "test": RING, "reason": why }]);
        assert_eq!(tests["not_run"], not_run, "{tests:#}");
        assert_eq!(tests["ran"], 2);
    }

    /// The batch exits 0 because the other files pass.
    #[test]
    fn a_file_that_skips_itself_is_not_a_pass_beside_one_that_passes() {
        let body = "cases() { case $1 in *test_ring.py) skip ring;; *) ok other;; esac; }";
        let (repo, commit) = python("module-skip", body);
        let (doc, text) = reports(&repo, "1", 1);
        let why = "no test is known to have run";
        assert_eq!(
            doc["commits"][0]["skipped_tests"],
            json!({
                "ran": 2, "missed": [], "failed_before": [],
                "not_run": [{ "test": RING, "reason": why }], "error": null
            })
        );
        let line = format!("#### Could not run\n\n- `{}`: `{RING}`: `{why}`\n", &commit[..10]);
        assert!(text.contains(&line), "{text}");
        assert!(!text.contains(CLEAN), "{text}");
        // It was one batch, in each of the two runs.
        assert_eq!(log(&repo).len(), 2);
    }

    #[test]
    fn an_old_failure_does_not_hide_a_new_one_in_the_same_file() {
        let body = "cases() {
  case $1 in *test_ring.py) ;; *) ok other; return;; esac
  bad old
  if grep -qF 'r ** 2' app/core.py; then bad new; else ok new; fi
}";
        let (repo, commit) = python("old-and-new", body);
        let (doc, text) = reports(&repo, "1", 1);
        assert_eq!(
            doc["commits"][0]["skipped_tests"],
            json!({
                "ran": 3,
                "missed": [{ "test": RING, "cases": ["m::new"] }],
                "failed_before": [{ "test": RING, "cases": ["m::old"] }],
                "not_run": [], "error": null
            })
        );
        for (title, case) in [("Missed", "new"), ("Already failing on the parent", "old")] {
            let short = &commit[..10];
            let line = format!("#### {title}\n\n- `{short}`: `{RING}`: `m::{case}`\n");
            assert!(text.contains(&line), "{text}");
        }
        assert!(!text.contains(CLEAN), "{text}");
    }

    #[test]
    fn a_full_run_skips_nothing_and_a_docs_change_everything() {
        let (repo, _) = python("all-pass", "");
        std::fs::write(repo.dir.join("setup.cfg"), "[x]\n").unwrap();
        repo.commit("config");
        std::fs::write(repo.dir.join("README.md"), "# Docs\n").unwrap();
        repo.commit("docs");
        let (doc, text) = reports(&repo, "3", 0);
        let got: Vec<_> = doc["commits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["mode"].as_str().unwrap(), c["skipped_tests"]["ran"].as_u64()))
            .collect();
        assert_eq!(got, [("none", Some(4)), ("full", Some(0)), ("selected", Some(3))]);
        assert!(text.contains("7 skipped tests ran, counted once per commit. No skipped test failed."));
        // One batch per commit that skips any, in each of the two runs.
        assert_eq!(log(&repo).len(), 4);
    }

    #[test]
    fn nothing_runs_without_the_flag_or_with_dry_run() {
        let (repo, _) = python("no-flag", "exit 1");
        let plain = run(&repo, &["--history", "1", "--json"]);
        let dry = run(&repo, &["--history", "1", "--json", "--run-skipped", "--dry-run"]);
        for out in [&plain, &dry] {
            assert!(out.status.success(), "{}", stderr(out));
            assert!(!String::from_utf8_lossy(&out.stdout).contains("skipped_tests"));
        }
        assert_eq!(plain.stdout, dry.stdout);
        let text = run(&repo, &["--history", "1"]);
        assert!(!String::from_utf8_lossy(&text.stdout).contains("Skipped tests"));
        assert_eq!(log(&repo), [""; 0]);
        let alone = run(&repo, &["--run-skipped"]);
        assert_eq!(alone.status.code(), Some(2), "{}", stderr(&alone));
    }

    #[test]
    fn an_interrupt_while_tests_run_cleans_up() {
        for signal in SIGNALS {
            let name = format!("interrupt-tests-{signal}");
            let body = format!("kill -{signal} $PPID\nexec sleep 60");
            let (repo, _) = python(&name, &body);
            let started = std::time::Instant::now();
            let out = run(&repo, &["--history", "1", "--run-skipped"]);
            assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
            assert!(stderr(&out).contains("interrupted"), "{}", stderr(&out));
            assert!(out.stdout.is_empty());
            assert!(started.elapsed().as_secs() < 50, "waited for the runner");
            assert_eq!(log(&repo).len(), 1);
            repo.assert_no_worktree();
        }
    }

    #[test]
    fn a_commit_that_cannot_be_replayed_is_an_error() {
        let (repo, square) = python("unreplayable", "");
        repo.edit("app/core.py", "r ** 2", "r ** 3");
        let cube = repo.commit("cube");
        std::fs::write(repo.dir.join("README.md"), "# Docs\n").unwrap();
        repo.commit("docs");
        repo.lose(&square, "app/core.py");

        let (doc, text) = reports(&repo, "3", 1);
        let sum = &doc["summary"]["skipped_tests"];
        assert_eq!(sum["errors"], 2, "{doc:#}");
        // Those of the docs change.
        assert_eq!(sum["ran"], 4, "{doc:#}");
        let (_, listed) = text.split_once("#### Could not run").unwrap();
        for (i, commit) in [(1, cube), (2, square)] {
            let tests = &doc["commits"][i]["skipped_tests"];
            assert!(tests["error"].is_string(), "{doc:#}");
            let line = format!("- `{}`: commit not replayed: ", &commit[..10]);
            assert!(listed.contains(&line), "{text}");
        }
        assert!(!text.contains(CLEAN), "{text}");
    }

    #[test]
    fn the_root_commit_skips_nothing_and_is_no_error() {
        let (repo, _) = python("root", "");
        let (doc, text) = reports(&repo, "5", 0);
        assert_eq!(doc["commits"][1]["base"], Value::Null);
        assert_eq!(doc["commits"][1].get("skipped_tests"), Some(&Value::Null));
        assert_eq!(doc["summary"]["skipped_tests"]["errors"], 0);
        assert!(text.contains("The root commit has no parent"), "{text}");
        assert!(text.contains(CLEAN), "{text}");
    }

    /// A crate whose integration test uses `shape::area`, and whose unit test
    /// `names::tests::radius` reads `src/shape.rs` as text and wants `want` in
    /// it, which the test map can't see. Then a commit that edits `shape.rs`.
    fn cargo(name: &str, want: &str, from: &str, to: &str) -> (Repo, String) {
        let base = TempDir::new(&format!("verify-history-{name}"));
        let (dir, tmp) = (base.join("repo"), base.join("tmp"));
        std::fs::create_dir(&tmp).unwrap();
        let names = r#"#[cfg(test)]
mod tests {
    #[test]
    fn radius() {
        let text = std::fs::read_to_string("src/shape.rs").unwrap();
        assert!(text.contains("WANT"));
    }
}
"#;
        let names = names.replace("WANT", want);
        for (path, text) in [
            // Its own workspace: none above the temp dir may be picked up.
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
            ),
            (".gitignore", "target\nCargo.lock\n"),
            ("src/lib.rs", "pub mod names;\npub mod shape;\n"),
            (
                "src/shape.rs",
                "pub fn area(r: f64) -> f64 {\n    3.0 * r * r\n}\n",
            ),
            ("src/names.rs", names.as_str()),
            (
                "tests/it.rs",
                "#[test]\nfn area() {\n    assert!(demo::shape::area(2.0_f64) > 11.0);\n}\n",
            ),
        ] {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        git(&dir, &["init", "-q", "-b", "main"]);
        let repo = Repo { base, dir, tmp };
        repo.commit("init");
        repo.edit("src/shape.rs", from, to);
        let commit = repo.commit("area");
        (repo, commit)
    }

    /// `cargo test` runs the selected `tests/it.rs` too.
    #[test]
    fn a_skipped_unit_test_beside_a_selected_integration_test_is_compared() {
        const UNIT: &str = ". (cargo test)";
        let case = "unittests src/lib.rs: names::tests::radius";
        let failure = json!([{ "test": UNIT, "cases": [case] }]);
        let unclear = json!([{
            "test": UNIT, "reason": "fails, but can't tell it from the selected tests"
        }]);
        let none = json!([]);
        for (name, want, from, to, code, missed, failed_before, not_run) in [
            ("cargo-missed", "r * r", "r * r", "r.powi(2)", 1, &failure, &none, &none),
            ("cargo-before", "nowhere", "r * r", "r.powi(2)", 0, &none, &failure, &none),
            // `tests/it.rs` no longer compiles, so nothing runs.
            ("cargo-build", "3.0", "r: f64) -> f64", "r: f32) -> f32", 1, &none, &none, &unclear),
        ] {
            let (repo, commit) = cargo(name, want, from, to);
            let (doc, text) = reports(&repo, "1", code);
            let row = &doc["commits"][0];
            assert_eq!(row["mode"], "selected", "{name}: {doc:#}");
            assert_eq!(row["selected"], 1, "{name}: {doc:#}");
            let tests = &row["skipped_tests"];
            assert_eq!(&tests["missed"], missed, "{name}: {doc:#}");
            assert_eq!(&tests["failed_before"], failed_before, "{name}: {doc:#}");
            assert_eq!(&tests["not_run"], not_run, "{name}: {doc:#}");
            let line = format!("- `{}`: `{UNIT}`: `", &commit[..10]);
            assert!(text.contains(&line), "{name}: {text}");
        }
    }
}
