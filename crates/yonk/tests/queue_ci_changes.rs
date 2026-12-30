//! `yonk queue run --ci-changes`: what the queue does with a pull request that
//! changes the GitHub workflows or actions that may test it. `allow` lands it
//! and says so; `send-back` ejects it before any test, also when it can't tell.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Command, Output};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
const CI: &str = ".github/workflows/ci.yml";
const METHODS: [&str; 2] = ["merge", "squash"];

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("YONK_AGENT")
        .env_remove("YONK_AGENT_ID")
}

/// A repository whose `main` has a workflow, a local action and other files.
/// A scratch branch is checked out, so the queue can move `main`. Each test run
/// appends the pull requests it tested to `log`.
struct Repo {
    tmp: TempDir,
}

impl Repo {
    fn new() -> Repo {
        let tmp = TempDir::new("queue-ci-changes");
        std::fs::create_dir(tmp.join("repo")).unwrap();
        let repo = Repo { tmp };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write(CI, "on: workflow_dispatch\njobs: tests\n");
        repo.write(".github/actions/setup/action.yml", "runs: composite\n");
        repo.write("ci/nightly.yml", "one\ntwo\nthree\nfour\nfive\nsix\n");
        repo.write("app/a.txt", "a\n");
        repo.commit("init");
        repo.git(&["checkout", "-q", "-b", "scratch"]);
        repo
    }

    fn dir(&self) -> PathBuf {
        self.tmp.join("repo")
    }

    fn git(&self, args: &[&str]) -> String {
        let mut cmd = Command::new("git");
        let out = hermetic(cmd.arg("-C").arg(self.dir()).args(args))
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout)
            .unwrap()
            .trim_end()
            .to_string()
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.dir().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// A commit on `from` with what `change` does to the files.
    fn branch(&self, from: &str, change: impl FnOnce(&Repo)) -> String {
        self.git(&["checkout", "-q", "--detach", from]);
        change(self);
        let head = self.commit("change");
        self.git(&["checkout", "-q", "scratch"]);
        head
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.yonk_in(self.dir(), args)
    }

    fn yonk_in(&self, dir: PathBuf, args: &[&str]) -> Output {
        let mut cmd = Command::new(YONK);
        hermetic(cmd.arg("queue").arg("-C").arg(dir).args(args))
            .env("HOME", self.tmp.path())
            .output()
            .expect("yonk runs")
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.yonk(args);
        assert!(out.status.success(), "yonk {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn enqueue(&self, pr: u64, head: &str) {
        self.ok(&["enqueue", "--pr", &pr.to_string(), "--head", head]);
    }

    fn test_cmd(&self) -> String {
        let log = self.tmp.join("log");
        format!("echo \"$YONK_QUEUE_PRS\" >>'{}'", log.display())
    }

    fn run(&self, more: &[&str]) -> String {
        let test = self.test_cmd();
        self.ok(&[&["run", "--test-cmd", &test], more].concat())
    }

    /// The pull requests of each test run.
    fn tested(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.tmp.join("log")).unwrap_or_default();
        log.lines().map(str::to_string).collect()
    }

    fn main(&self) -> String {
        self.git(&["rev-parse", "main"])
    }

    fn status(&self, pr: u64) -> String {
        self.ok(&["status", "--pr", &pr.to_string()])
    }

    fn stats(&self) -> serde_json::Value {
        let out = self.ok(&["stats", "--json"]);
        serde_json::from_str::<serde_json::Value>(&out).unwrap()["sent_back"].clone()
    }
}

fn weaken(r: &Repo) {
    r.write(CI, "on: workflow_dispatch\njobs: none\n");
}

#[test]
fn allow_lands_it_and_says_so() {
    for method in METHODS {
        let r = Repo::new();
        r.enqueue(1, &r.branch("main", weaken));
        r.enqueue(2, &r.branch("main", |r| r.write("app/b.txt", "b\n")));
        // Also the default.
        let out = r.run(&["--method", method]);
        assert!(out.contains("landed #1 #2 as "), "{out}");
        let note = format!(
            "CI files changed: `{CI}`. The tests ran with the pull request's own version of them"
        );
        assert!(out.contains(&format!("\n#1: {note}\n")), "{out}");
        assert_eq!(out.matches("CI files").count(), 1, "{out}");
        assert!(r.status(1).contains(&format!("\n{note}\n")), "{method}");
        assert!(!r.status(2).contains("CI files"), "{method}");
        assert_eq!(r.tested(), ["1 2"]);
        assert_eq!(r.git(&["show", "main:.github/workflows/ci.yml"]).lines().last(), Some("jobs: none"));
        assert_eq!(r.stats()["total"], 0);
    }
}

/// The note outlives a flaky landing's own line in the same message.
#[test]
fn a_flaky_landing_keeps_its_note() {
    let r = Repo::new();
    r.enqueue(1, &r.branch("main", weaken));
    let once = r.tmp.join("once");
    let cmd = format!("test -e '{0}' || {{ touch '{0}'; exit 1; }}", once.display());
    let out = r.ok(&["run", "--test-cmd", &cmd]);
    assert!(out.contains("(flaky: passed on retry"), "{out}");
    assert!(r.status(1).contains("\nCI files changed: "));
    assert!(r.ok(&["status"]).contains("(flaky: passed on retry"));
}

#[test]
fn send_back_takes_only_the_one_that_changes_a_workflow() {
    for method in METHODS {
        let r = Repo::new();
        r.enqueue(1, &r.branch("main", |r| r.write("app/b.txt", "b\n")));
        r.enqueue(2, &r.branch("main", weaken));
        r.enqueue(3, &r.branch("main", |r| r.write("app/c.txt", "c\n")));
        let out = r.run(&[
            "--ci-changes",
            "send-back",
            "--method",
            method,
            "--strict-check",
        ]);
        let why = format!(
            "ejected #2: CI files changed: `{CI}`. A pull request can't choose how it is \
             tested. A person lands this one by hand\n"
        );
        assert!(out.contains(&why), "{out}");
        assert!(out.contains("landed #1 #3 as "), "{out}");
        // Never tested, also not in a batch, and no report blames a check.
        assert_eq!(r.tested(), ["1 3"]);
        assert_eq!(r.git(&["diff", "scratch", "main", "--", ".github"]), "");
        assert_eq!(r.status(2).lines().count(), 1, "{}", r.status(2));
        let sent_back = r.stats();
        assert_eq!((&sent_back["total"], &sent_back["ci_files"]), (&1.into(), &1.into()));
        let wait = r.yonk(&["wait", "--pr", "2", "--timeout", "1"]);
        assert_eq!(wait.status.code(), Some(1));
        let said = String::from_utf8(wait.stdout).unwrap();
        assert!(said.contains("Leave this to a person."), "{said}");
    }
}

/// `--parallel 2 --max-batch 1`: the pull request behind the first is built on
/// a candidate that isn't main yet, by another path through the queue.
const ONE_EACH: [&str; 4] = ["--parallel", "2", "--max-batch", "1"];

#[test]
fn parallel_send_back_takes_only_the_one_that_changes_a_workflow() {
    for method in METHODS {
        let r = Repo::new();
        r.enqueue(1, &r.branch("main", |r| r.write("app/b.txt", "b\n")));
        r.enqueue(2, &r.branch("main", weaken));
        r.enqueue(3, &r.branch("main", |r| r.write("app/c.txt", "c\n")));
        let args = ["--ci-changes", "send-back", "--method", method];
        let out = r.run(&[&args[..], &ONE_EACH].concat());
        let why = format!("ejected #2: CI files changed: `{CI}`. ");
        assert!(out.contains(&why), "{method}: {out}");
        for landed in ["landed #1 as ", "landed #3 as "] {
            assert!(out.contains(landed), "{method}: {out}");
        }
        // Never tested, not even on top of #1 while that was still running.
        let tested = r.tested();
        for pr in ["1", "3"] {
            assert!(tested.iter().any(|t| t == pr), "{method}: {tested:?}");
        }
        assert!(
            !tested.iter().any(|t| t.split(' ').any(|pr| pr == "2")),
            "{method}: {tested:?}"
        );
        // Main has the files of the other two, and its own CI files.
        assert_eq!(
            r.git(&["diff", "--name-only", "scratch", "main"]),
            "app/b.txt\napp/c.txt",
            "{method}"
        );
        assert_eq!(r.stats()["ci_files"], 1, "{method}");
    }
}

#[test]
fn parallel_allow_lands_it_and_says_so() {
    for method in METHODS {
        let r = Repo::new();
        r.enqueue(1, &r.branch("main", |r| r.write("app/b.txt", "b\n")));
        r.enqueue(2, &r.branch("main", weaken));
        r.enqueue(3, &r.branch("main", |r| r.write("app/c.txt", "c\n")));
        // Also the default.
        let out = r.run(&[&["--method", method], &ONE_EACH[..]].concat());
        for landed in ["landed #1 as ", "landed #2 as ", "landed #3 as "] {
            assert!(out.contains(landed), "{method}: {out}");
        }
        let note = format!(
            "CI files changed: `{CI}`. The tests ran with the pull request's own version of them"
        );
        assert!(out.contains(&format!("\n#2: {note}\n")), "{method}: {out}");
        assert_eq!(out.matches("CI files").count(), 1, "{method}: {out}");
        assert!(r.status(2).contains(&format!("\n{note}\n")), "{method}");
        for pr in [1, 3] {
            assert!(!r.status(pr).contains("CI files"), "{method} #{pr}");
        }
        let ci = r.git(&["show", &format!("main:{CI}")]);
        assert_eq!(ci.lines().last(), Some("jobs: none"), "{method}");
    }
}

/// Every way to change a CI file counts, and nothing outside the two folders.
#[test]
fn send_back_sees_every_kind_of_change() {
    type Change = fn(&Repo);
    let action = ".github/actions/setup/action.yml";
    let cases: [(&str, Change, &[&str]); 9] = [
        ("add", |r| r.write(".github/workflows/x.yml", "x\n"), &[".github/workflows/x.yml"]),
        ("delete", |r| drop(r.git(&["rm", "-q", CI])), &[CI]),
        ("rename out", |r| drop(r.git(&["mv", CI, "ci/ci.yml"])), &[CI]),
        ("rename in", |r| drop(r.git(&["mv", "ci/nightly.yml", ".github/workflows/n.yml"])), &[".github/workflows/n.yml"]),
        ("mode", |r| drop(r.git(&["update-index", "--chmod=+x", CI])), &[CI]),
        ("action", |r| r.write(".github/actions/setup/action.yml", "runs: none\n"), &[action]),
        ("odd name", |r| r.write(".github/workflows/é `\n.yml", "x\n"), &[".github/workflows/é ' .yml"]),
        ("other file", |r| r.write(".github/CODEOWNERS", "* x\n"), &[]),
        ("other folder", |r| r.write("app/.github/workflows/ci.yml", "x\n"), &[]),
    ];
    for (name, change, files) in cases {
        let r = Repo::new();
        // `commit` stages the work tree, which has the old mode.
        r.git(&["config", "core.fileMode", "false"]);
        // Settings that change what `git diff` prints change nothing here.
        r.git(&["config", "diff.renames", "copies"]);
        r.git(&["config", "diff.relative", "true"]);
        r.enqueue(1, &r.branch("main", change));
        // From a subdirectory: `.github` is not below it.
        let args = ["run", "--test-cmd", "true", "--ci-changes", "send-back"];
        let out = r.yonk_in(r.dir().join("app"), &args);
        assert!(out.status.success(), "{name}: {out:?}");
        let out = String::from_utf8(out.stdout).unwrap();
        if files.is_empty() {
            assert!(out.contains("landed #1 as "), "{name}: {out}");
            continue;
        }
        let want = format!("ejected #1: CI files changed: `{}`. ", files.join("`, `"));
        assert!(out.contains(&want), "{name}: {out}");
    }
}

/// Main got its new workflow from someone else: a pull request that branched
/// off before, or that merged main since, didn't change it.
#[test]
fn a_change_of_main_is_nobodys_fault() {
    for method in METHODS {
        let r = Repo::new();
        let old = r.main();
        // Lands through the queue, so squash leaves its head off main.
        let one = r.branch("main", weaken);
        r.enqueue(1, &one);
        r.run(&["--method", method]);
        r.enqueue(2, &r.branch(&old, |r| r.write("app/2.txt", "2\n")));
        // Builds on the head that landed, then merges a main that moved on.
        let direct = r.branch("main", |r| r.write(".github/workflows/new.yml", "new\n"));
        r.git(&["update-ref", "refs/heads/main", &direct]);
        r.enqueue(3, &r.branch(&one, |r| r.write("app/3.txt", "3\n")));
        let merged = r.branch(&one, |r| {
            r.write("app/4.txt", "4\n");
            r.commit("four");
            r.git(&["merge", "-q", "-m", "merge main", "main"]);
            r.write("app/5.txt", "5\n");
        });
        r.enqueue(4, &merged);
        let out = r.run(&["--method", method, "--ci-changes", "send-back"]);
        assert!(out.contains("landed #2 #3 #4 as "), "{method}: {out}");
    }
}

/// Main moved a file into the folder after the pull request branched off, so
/// only the merge shows that the pull request changes a workflow.
#[test]
fn a_change_that_only_the_merge_makes_counts() {
    for method in METHODS {
        let r = Repo::new();
        let edit = "one\ntwo\nthree\nfour\nfive\nSIX\n";
        r.enqueue(1, &r.branch("main", |r| r.write("app/b.txt", "b\n")));
        r.enqueue(2, &r.branch("main", |r| r.write("ci/nightly.yml", edit)));
        let moved = r.branch("main", |r| {
            r.git(&["mv", "ci/nightly.yml", ".github/workflows/nightly.yml"]);
        });
        r.git(&["update-ref", "refs/heads/main", &moved]);

        // A trial of `allow` first: it writes nothing.
        let trial = r.run(&["--method", method, "--watch-only"]);
        let note = "trial: #2: CI files changed: `.github/workflows/nightly.yml`. ";
        assert!(trial.contains(note), "{trial}");

        let out = r.run(&["--method", method, "--ci-changes", "send-back"]);
        let want = "ejected #2: CI files changed: `.github/workflows/nightly.yml`. ";
        assert!(out.contains(want), "{out}");
        assert!(out.contains("landed #1 as "), "{out}");
        assert_eq!(r.tested(), ["1 2", "1"]);
    }
}

/// Main says it holds a squash commit whose head is nowhere to be found: what
/// the pull request changed itself can't be told.
#[test]
fn what_cannot_be_compared_is_sent_back() {
    let r = Repo::new();
    let gone = "1234567890".repeat(4);
    r.enqueue(1, &r.branch("main", |r| r.write("app/b.txt", "b\n")));
    r.git(&["checkout", "-q", "main"]);
    r.write("app/a.txt", "aa\n");
    r.commit(&format!("Nine (#9)\n\nYonk-Queue: #9 {gone}"));
    r.git(&["checkout", "-q", "scratch"]);
    let main = r.main();
    let out = r.run(&["--ci-changes", "send-back"]);
    assert!(
        out.contains("ejected #1: CI files unknown: they can't be compared with main's ("),
        "{out}"
    );
    assert!(out.contains("A person lands this one by hand"), "{out}");
    assert_eq!(r.main(), main);
    assert!(r.tested().is_empty());
    assert_eq!(r.stats()["ci_files"], 1);
}

/// A person must look, so the repair command doesn't run.
#[test]
fn no_repair_is_tried() {
    let r = Repo::new();
    r.git(&["init", "-q", "--bare", "../origin.git"]);
    r.git(&["remote", "add", "origin", "../origin.git"]);
    let head = r.branch("main", weaken);
    r.git(&["push", "-q", "origin", "main", &format!("{head}:refs/heads/pr")]);
    r.ok(&["enqueue", "--remote", "origin", "--pr", "1", "--head", &head]);
    let marker = r.tmp.join("repaired");
    let fix = format!("touch '{}'", marker.display());
    let out = r.run(&[
        "--remote",
        "origin",
        "--ci-changes",
        "send-back",
        "--strict-check",
        "--fix-command",
        &fix,
    ]);
    assert!(out.contains("ejected #1: CI files changed: "), "{out}");
    assert!(!marker.exists());
}

#[test]
fn another_value_is_an_error() {
    let r = Repo::new();
    let out = r.yonk(&["run", "--ci-changes", "sendback"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}
