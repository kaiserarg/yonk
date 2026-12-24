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
        let base = TempDir::new(&format!("verify-history-{name}"));
        let dir = base.join("repo");
        let tmp = base.join("tmp");
        std::fs::create_dir(&tmp).unwrap();
        let fixture = test_support::manifest_dir().join("../yonk-core/src/verify/fixtures/ts");
        copy_dir(&fixture, &dir);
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

    let blob = git(&repo.dir, &["rev-parse", &format!("{broken}:src/greet.ts")]);
    let (dir, file) = blob.split_at(2);
    std::fs::remove_file(repo.dir.join(".git/objects").join(dir).join(file)).unwrap();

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

/// Ctrl-C part way: a `git` first on PATH sends it at the first checkout.
#[cfg(unix)]
#[test]
fn an_interrupted_run_cleans_up() {
    use std::os::unix::fs::PermissionsExt;
    let (repo, _) = Repo::with_history("interrupt");
    make_dirty(&repo);
    let before = repo.state();
    let path = std::env::var("PATH").unwrap();
    let bin = repo.base.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let shim = bin.join("git");
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *' checkout '*) kill -INT $PPID ;; esac\n\
         PATH='{path}'\nexec git \"$@\"\n"
    );
    std::fs::write(&shim, script).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = repo
        .command(&repo.dir, &["--history", "3"])
        .env("PATH", format!("{}:{path}", bin.display()))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("interrupted"), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
    repo.assert_no_worktree();
    assert!(before == repo.state(), "the run changed the repo");
}

#[test]
fn junit_seconds_are_summed_and_missing_ones_are_unknown() {
    let (repo, _) = Repo::with_history("junit");
    // `greet.ts` has a case without a time; `cjs.test.js` is in no report.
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
    close(&doc["summary"]["timed_share"], 0.825);
    assert_eq!(doc["summary"]["timed_commits"], 3);
    assert_eq!(doc["summary"]["tests_with_duration"], 4);
    assert_eq!(doc["summary"]["tests"], 6);

    let text = repo.ok(&args);
    for want in [
        "Median 4.2 s of tests skipped per commit",
        "4 of 6 tests (files, or Go packages) have a duration.",
        "82.5% of the time in the JUnit reports",
        "| 1 of 6 | 16.7% | 4.2 s | 2 |",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
    assert!(!text.contains("not minutes"), "{text}");
    assert!(!text.contains("not in an average"), "{text}");
}

#[test]
fn a_commit_with_only_unknown_durations_has_no_seconds() {
    let (repo, _) = Repo::with_history("unknown");
    // The narrow change selects this one test, so all it skips is unknown.
    let report = repo.write(
        "report.xml",
        r#"<testsuite name="tests/fmt.spec.ts"><testcase name="fmt" time="4"/></testsuite>"#,
    );
    let args = ["--history", "3", "--junit", &report];
    let doc = repo.json(&args);
    let got: Vec<_> = (0..3)
        .map(|i| {
            let c = &doc["commits"][i];
            (c["skipped_seconds"].clone(), c["skipped_unknown"].clone())
        })
        .collect();
    let want = [
        (json!(4.0), json!(5)),
        (json!(0.0), json!(0)),
        (Value::Null, json!(5)),
    ];
    assert_eq!(got, want);
    close(&doc["summary"]["median_skipped_seconds"], 2.0);
    close(&doc["summary"]["mean_skipped_seconds"], 2.0);
    assert_eq!(doc["summary"]["timed_commits"], 2);

    let text = repo.ok(&args);
    for want in [
        "| 1 of 6 | 16.7% | - | 5 |",
        "1 of 3 commits skipped only tests without a duration",
        "1 of 6 tests (files, or Go packages) have a duration.",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
}

#[test]
fn a_worktree_that_cannot_be_created_fails_the_run() {
    let (repo, _) = Repo::with_history("no-tmp");
    make_dirty(&repo);
    let before = repo.state();
    let missing = repo.base.join("missing-tmp");
    let mut cmd = repo.command(&repo.dir, &["--history", "3"]);
    for var in ["TMPDIR", "TMP", "TEMP"] {
        cmd.env(var, &missing);
    }
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
    assert!(stderr(&out).contains("missing-tmp"), "{}", stderr(&out));
    repo.assert_no_worktree();
    assert!(before == repo.state(), "the run changed the repo");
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
