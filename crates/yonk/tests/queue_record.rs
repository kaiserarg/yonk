//! `yonk queue run --record`: one audit entry for each pull request that lands
//! or is sent back, and with a remote no landing without its entry.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use test_support::TempDir;
use yonk_core::audit::{Entry, EventKind};
use yonk_core::queue::audit_ref::{RefLog, AUDIT_REF};
use yonk_core::queue::git::Git;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
/// Says more than an entry may hold, and fails on a file `BROKEN`.
const TEST_CMD: &str = "echo test-output-xyz; [ ! -e BROKEN ]";

fn hermetic(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env("HOME", dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    cmd
}

fn ok(out: Output) -> String {
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{out:?}\n{err}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn git(dir: &Path, args: &[&str]) -> String {
    ok(hermetic("git", dir).args(args).output().unwrap())
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    hermetic(YONK, dir).args(args).output().unwrap()
}

/// A bare repository `origin.git` and a clone `a`, on a scratch branch.
struct World {
    root: TempDir,
    remote: bool,
}

impl World {
    fn new(name: &str, remote: bool, policy: Option<&str>) -> World {
        let root = TempDir::new(&format!("queue-record-{name}"));
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["clone", "-q", "origin.git", "a"]);
        let w = World { root, remote };
        let a = w.a();
        git(&a, &["checkout", "-q", "-B", "main"]);
        if let Some(policy) = policy {
            fs::create_dir_all(a.join(".yonk")).unwrap();
            fs::write(a.join(".yonk/policy.json"), policy).unwrap();
        }
        fs::write(a.join("README.md"), "hi\n").unwrap();
        fs::write(a.join("lib.py"), "def used(a):\n    return a\n").unwrap();
        git(&a, &["add", "-A"]);
        git(&a, &["commit", "-q", "-m", "base"]);
        git(&a, &["push", "-q", "origin", "main"]);
        git(&a, &["checkout", "-q", "-b", "scratch"]);
        w
    }

    fn a(&self) -> PathBuf {
        self.root.join("a")
    }

    fn bare(&self) -> PathBuf {
        self.root.join("origin.git")
    }

    /// A fresh clone, as a new CI runner has.
    fn runner(&self, name: &str) -> PathBuf {
        git(&self.root, &["clone", "-q", "origin.git", name]);
        self.root.join(name)
    }

    /// Queue PR `n`, which writes `files` on the branch `topic-<n>`.
    fn pr(&self, n: u64, files: &[(&str, &str)], extra: &[&str]) -> String {
        let (a, branch) = (self.a(), format!("topic-{n}"));
        git(&a, &["checkout", "-q", "-B", &branch, "main"]);
        for (path, text) in files {
            let path = a.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        git(&a, &["add", "-A"]);
        git(&a, &["commit", "-q", "-m", &format!("pr {n}")]);
        let head = git(&a, &["rev-parse", "HEAD"]);
        git(&a, &["push", "-q", "origin", &branch]);
        git(&a, &["checkout", "-q", "scratch"]);
        let pr = n.to_string();
        let mut args = vec!["queue", "enqueue", "--pr", &pr, "--head", &branch];
        args.extend(extra);
        if self.remote {
            args.extend(["--remote", "origin"]);
        }
        ok(yonk(&a, &args));
        head
    }

    fn run(&self, dir: &Path, extra: &[&str]) -> Output {
        let mut args = vec!["queue", "run", "--test-cmd", TEST_CMD, "--retries", "0"];
        args.extend(extra);
        if self.remote {
            args.extend(["--remote", "origin"]);
        }
        yonk(dir, &args)
    }

    fn records(&self, dir: &Path) -> Vec<Value> {
        let mut args = vec!["audit", "--json"];
        if self.remote {
            args.extend(["--remote", "origin"]);
        }
        let doc: Value = serde_json::from_str(&ok(yonk(dir, &args))).unwrap();
        doc["records"].as_array().unwrap().clone()
    }

    fn verify(&self, dir: &Path) -> (Option<i32>, Value) {
        let mut args = vec!["audit", "verify", "--json"];
        if self.remote {
            args.extend(["--remote", "origin"]);
        }
        let out = yonk(dir, &args);
        let doc = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"));
        (out.status.code(), doc)
    }

    fn main(&self) -> String {
        let dir = if self.remote { self.bare() } else { self.a() };
        git(&dir, &["rev-parse", "main"])
    }

    /// The commit of the log on the remote, if there is one.
    fn log(&self) -> String {
        let format = "--format=%(objectname)";
        git(&self.bare(), &["for-each-ref", format, AUDIT_REF])
    }

    /// Put a commit with `text` as the log on the remote, after `parent`.
    fn write_log(&self, text: &str, message: &str, parent: Option<&str>) {
        let a = self.a();
        fs::write(a.join("log.tmp"), text).unwrap();
        let blob = git(&a, &["hash-object", "-w", "log.tmp"]);
        fs::remove_file(a.join("log.tmp")).unwrap();
        let index = a.join("index.tmp");
        let entry = format!("100644,{blob},audit.jsonl");
        let staged = |args: &[&str]| {
            let mut cmd = hermetic("git", &a);
            ok(cmd
                .env("GIT_INDEX_FILE", &index)
                .args(args)
                .output()
                .unwrap())
        };
        staged(&["update-index", "--add", "--cacheinfo", &entry]);
        let tree = staged(&["write-tree"]);
        fs::remove_file(&index).unwrap();
        let mut args = vec!["commit-tree", &tree, "-m", message];
        if let Some(parent) = parent {
            git(&a, &["fetch", "-q", "origin", AUDIT_REF]);
            args.extend(["-p", parent]);
        }
        let commit = git(&a, &args);
        let spec = format!("+{commit}:{AUDIT_REF}");
        git(&a, &["push", "-q", "origin", &spec]);
    }

    fn log_text(&self) -> String {
        let spec = format!("{AUDIT_REF}:audit.jsonl");
        git(&self.bare(), &["cat-file", "blob", &spec]) + "\n"
    }
}

fn hook(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn names(record: &Value) -> Vec<(&str, &str)> {
    let checks = record["checks"].as_array().map_or(&[][..], |c| c);
    checks
        .iter()
        .map(|c| (c["name"].as_str().unwrap(), c["status"].as_str().unwrap()))
        .collect()
}

#[test]
fn a_batch_of_three_gives_three_entries() {
    for method in ["merge", "squash"] {
        let w = World::new(&format!("three-{method}"), false, None);
        w.pr(1, &[("a.txt", "code-one\n")], &["--by", "alice"]);
        w.pr(
            2,
            &[("b/b.txt", "code-two\n"), ("b/c.txt", "x\n")],
            &["--actor", "human"],
        );
        w.pr(3, &[("d.txt", "code-three\n")], &[]);
        let out = ok(w.run(&w.a(), &["--record", "--method", method]));
        assert!(out.contains("landed #1 #2 #3"), "{out}");

        let records = w.records(&w.a());
        assert_eq!(records.len(), 3, "{records:?}");
        let want = [
            ("alice", json!(["a.txt"])),
            ("human", json!(["b/b.txt", "b/c.txt"])),
            ("agent", json!(["d.txt"])),
        ];
        let commits = git(&w.a(), &["rev-list", "--first-parent", "-3", "main"]);
        let commits: Vec<&str> = commits.lines().rev().collect();
        for (i, (by, files)) in want.into_iter().enumerate() {
            let r = &records[i];
            assert_eq!(r["agent"], by);
            assert_eq!(r["pr"], i as u64 + 1);
            assert_eq!(r["files"], files);
            assert_eq!(r["branch"], format!("topic-{}", i + 1));
            assert_eq!(r["target"], "main");
            assert_eq!(r["commit"], commits[i]);
            assert_eq!(r["outcome"], "landed");
            assert_eq!(r["yonk_version"], env!("CARGO_PKG_VERSION"));
            assert_eq!(names(r), [("tests", "pass")]);
            assert!(r["checks"][0]["duration_ms"].is_u64(), "{r}");
        }
        let (code, verified) = w.verify(&w.a());
        assert_eq!(code, Some(0), "{verified}");
        assert_eq!(verified["anchor"]["ref"], "refs/yonk/audit-head");
        assert_eq!(verified["anchor"]["seq"], 2);
        let text = fs::read_to_string(w.a().join(".git/yonk/audit.jsonl")).unwrap();
        assert!(!text.contains("code-") && !text.contains("xyz"), "{text}");
        assert_eq!(w.log(), "", "nothing goes to a remote");
    }
}

#[test]
fn what_is_sent_back_is_recorded_with_its_reason() {
    let w = World::new("rejected", true, None);
    w.pr(1, &[("a.txt", "a\n")], &[]);
    let bad = w.pr(2, &[("BROKEN", "code-two\n")], &["--by", "bob"]);
    let clash = w.pr(3, &[("README.md", "code-three\n")], &[]);
    // Main gets another change of the same line.
    let a = w.a();
    git(&a, &["checkout", "-q", "main"]);
    fs::write(a.join("README.md"), "code-main\n").unwrap();
    git(&a, &["commit", "-qam", "direct"]);
    git(&a, &["push", "-q", "origin", "main"]);
    git(&a, &["checkout", "-q", "scratch"]);

    let runner = w.runner("ci");
    ok(w.run(&runner, &["--record", "--quick-cmd", "echo quick-output-xyz"]));
    let records = w.records(&runner);
    let of = |pr: u64| -> &Value {
        let mut found = records.iter().filter(|r| r["pr"] == pr);
        let one = found.next().unwrap();
        assert!(found.next().is_none(), "one entry for #{pr}: {records:?}");
        one
    };
    assert_eq!(records.len(), 3);
    assert_eq!(of(1)["outcome"], "landed");
    assert_eq!(names(of(1)).last(), Some(&("tests", "pass")));
    assert!(names(of(1)).contains(&("quick check", "pass")));

    let r = of(2);
    assert_eq!(r["outcome"], "rejected");
    assert_eq!(r["agent"], "bob");
    assert_eq!(r["yonk_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(r["commit"], bad);
    assert_eq!(r["branch"], "topic-2");
    assert_eq!(r["files"], json!(["BROKEN"]));
    assert_eq!(r["note"], "tests failed (exit status: 1)");
    assert_eq!(names(r), [("quick check", "pass"), ("tests", "fail")]);

    let r = of(3);
    assert_eq!(r["outcome"], "rejected");
    assert_eq!(r["commit"], clash);
    assert_eq!(r["note"], "PR #3 conflicts with main: README.md");
    assert_eq!(names(r), []);

    let text = w.log_text();
    assert!(!text.contains("code-") && !text.contains("xyz"), "{text}");
    assert_eq!(w.verify(&runner).0, Some(0));
}

#[test]
fn a_finding_is_counted_but_not_quoted() {
    let w = World::new("finding", false, None);
    w.pr(
        1,
        &[("lib.py", "def renamed(a):\n    return a\n")],
        &["--by", "x"],
    );
    ok(w.run(&w.a(), &["--record"]));
    w.pr(
        2,
        &[("use.py", "from lib import used\n\nprint(used(1))\n")],
        &[],
    );
    // `main` moved on: the branch of #2 has to come from the old one.
    let a = w.a();
    git(&a, &["checkout", "-q", "-B", "topic-2", "main~1"]);
    fs::write(a.join("use.py"), "from lib import used\n\nprint(used(1))\n").unwrap();
    git(&a, &["add", "-A"]);
    git(&a, &["commit", "-q", "-m", "pr 2"]);
    git(&a, &["checkout", "-q", "scratch"]);
    ok(yonk(
        &a,
        &["queue", "enqueue", "--pr", "2", "--head", "topic-2"],
    ));
    let out = ok(w.run(&a, &["--record", "--strict-check"]));
    assert!(out.contains("first: "), "{out}");
    let records = w.records(&a);
    let r = records.last().unwrap();
    assert_eq!(r["outcome"], "rejected");
    assert_eq!(r["note"], "yonk check: 1 finding(s)");
    assert_eq!(names(r), [("yonk check", "fail")]);
    assert!(r["checks"][0]["duration_ms"].is_u64(), "{r}");

    w.pr(3, &[("c.txt", "c\n")], &[]);
    ok(w.run(&a, &["--record", "--strict-check"]));
    let records = w.records(&a);
    let r = records.last().unwrap();
    assert_eq!(names(r), [("yonk check", "pass"), ("tests", "pass")]);
}

#[test]
fn the_rules_that_applied_are_named() {
    const POLICY: &str = r#"{ "rules": [
      { "name": "docs-ok", "effect": "allow", "paths": ["pay/docs/"] },
      { "name": "no-pay", "effect": "deny", "actors": ["agent"], "paths": ["pay/"] },
      { "effect": "allow", "paths": ["free/"] },
      { "name": "other", "effect": "review", "paths": ["other/"] }
    ] }"#;
    let w = World::new("rules", false, Some(POLICY));
    w.pr(1, &[("pay/docs/x.md", "x\n"), ("free/y", "y\n")], &[]);
    w.pr(2, &[("pay/charge.py", "z\n")], &[]);
    w.pr(3, &[("plain.txt", "p\n")], &[]);
    w.pr(4, &[("pay/fee.py", "f\n")], &["--actor", "human"]);
    ok(w.run(&w.a(), &["--record"]));
    let records = w.records(&w.a());
    let of = |pr: u64| records.iter().find(|r| r["pr"] == pr).unwrap();
    assert_eq!(of(1)["outcome"], "landed");
    let mut rules: Vec<&str> = of(1)["policies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    rules.sort_unstable();
    assert_eq!(rules, ["docs-ok", "rule-3"]);
    assert_eq!(of(2)["outcome"], "rejected");
    assert_eq!(of(2)["policies"], json!(["no-pay"]));
    let note = of(2)["note"].as_str().unwrap();
    assert!(note.starts_with("policy: pay/charge.py"), "{note}");
    assert_eq!(names(of(2)), []);
    assert_eq!(of(3)["policies"], Value::Null);
    assert_eq!(of(4)["outcome"], "landed");
    assert_eq!(of(4)["policies"], Value::Null, "the rule is for agents");
}

#[test]
fn two_runners_one_after_the_other_keep_one_chain() {
    let w = World::new("chain", true, None);
    w.pr(1, &[("a.txt", "a\n")], &[]);
    let first = w.runner("one");
    ok(w.run(&first, &["--record"]));
    let log = w.log();
    assert_ne!(log, "");
    fs::remove_dir_all(&first).unwrap();

    w.pr(2, &[("b.txt", "b\n")], &[]);
    w.pr(3, &[("c.txt", "c\n")], &[]);
    let second = w.runner("two");
    ok(w.run(&second, &["--record", "--parallel", "2", "--max-batch", "1"]));
    let records = w.records(&second);
    let prs: Vec<u64> = records.iter().map(|r| r["pr"].as_u64().unwrap()).collect();
    assert_eq!(prs, [1, 2, 3]);
    for pair in records.windows(2) {
        assert_eq!(pair[1]["prev"], pair[0]["hash"]);
    }
    for r in &records {
        assert_eq!(names(r), [("tests", "pass")]);
        assert!(r["checks"][0]["duration_ms"].is_u64(), "{r}");
    }
    assert_eq!(records[2]["commit"], w.main());
    // One commit per landing, each on the one before.
    let history = git(&w.bare(), &["rev-list", AUDIT_REF]);
    assert_eq!(history.lines().count(), 3);
    assert_eq!(history.lines().last(), Some(log.as_str()));

    let third = w.runner("three");
    let (code, verified) = w.verify(&third);
    assert_eq!(code, Some(0), "{verified}");
    assert_eq!(verified["records"], 3);
    assert_eq!(verified["anchor"]["ref"], AUDIT_REF);
    assert!(!third.join(".git/yonk/audit.jsonl").exists());
}

/// A runner whose first push of the log finds that `moves` just ran.
fn with_race(w: &World, moves: &str) -> PathBuf {
    let runner = w.runner("racer");
    let (bare, once) = (w.bare(), w.root.join("raced"));
    let script = format!(
        "#!/bin/sh\nunset GIT_DIR\nwhile read -r _ _ ref _; do\n\
         [ \"$ref\" = {AUDIT_REF} ] && [ ! -e '{once}' ] || continue\n\
         : > '{once}'\ncd '{bare}' && {moves}\ndone\nexit 0\n",
        once = once.display(),
        bare = bare.display(),
    );
    hook(&runner.join(".git/hooks/pre-push"), &script);
    runner
}

#[test]
fn a_push_refused_because_the_log_moved_is_tried_again() {
    let w = World::new("log-moved", true, None);
    w.pr(1, &[("a.txt", "a\n")], &[]);
    ok(w.run(&w.runner("one"), &["--record"]));
    let before = w.log();
    // Another queue records something; the remote forgets it until the race.
    let other = Git {
        repo: w.runner("other"),
    };
    let mut entry = Entry::new(EventKind::Merge, "other-queue", 1);
    entry.note = "meanwhile".into();
    RefLog::new(&other, "origin").append(&[entry]).unwrap();
    let after = w.log();
    git(&w.bare(), &["update-ref", AUDIT_REF, &before]);

    w.pr(2, &[("b.txt", "b\n")], &[]);
    let runner = with_race(&w, &format!("git update-ref {AUDIT_REF} {after}"));
    let out = ok(w.run(&runner, &["--record"]));
    assert!(out.contains("main moved before landing"), "{out}");
    assert!(out.contains("landed #2"), "{out}");
    let records = w.records(&runner);
    let who: Vec<&str> = records
        .iter()
        .map(|r| r["agent"].as_str().unwrap())
        .collect();
    assert_eq!(who, ["agent", "other-queue", "agent"]);
    assert_eq!(records[2]["commit"], w.main());
    assert_eq!(w.verify(&runner).0, Some(0));
}

#[test]
fn a_push_refused_because_main_moved_records_nothing() {
    let w = World::new("main-moved", true, None);
    w.pr(1, &[("a.txt", "a\n")], &[]);
    let moves = "git update-ref refs/heads/main $(git commit-tree -p main -m direct main^{tree})";
    let runner = with_race(&w, moves);
    let out = ok(w.run(&runner, &["--record"]));
    assert!(out.contains("main moved before landing"), "{out}");
    let records = w.records(&runner);
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["commit"], w.main());
    let subjects = git(&w.bare(), &["log", "--format=%s", "main"]);
    assert!(subjects.contains("direct"), "{subjects}");
}

#[test]
fn a_remote_that_takes_no_log_gets_no_landing() {
    let w = World::new("no-log", true, None);
    w.pr(1, &[("a.txt", "a\n")], &[]);
    let refuse = format!("#!/bin/sh\n[ \"$1\" != {AUDIT_REF} ]\n");
    hook(&w.bare().join("hooks/update"), &refuse);
    let main = w.main();
    let runner = w.runner("ci");
    let out = w.run(&runner, &["--record"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("with its record failed"), "{err}");
    assert_eq!((w.main(), w.log()), (main, String::new()));
    // Still queued, and it lands once the remote takes the log.
    fs::remove_file(w.bare().join("hooks/update")).unwrap();
    ok(w.run(&runner, &["--record"]));
    assert_eq!(w.records(&runner).len(), 1);
}

/// A log of two landings on the remote, and a clone that saw it.
fn two_landed(name: &str) -> (World, PathBuf) {
    let w = World::new(name, true, None);
    w.pr(1, &[("a.txt", "a\n")], &["--by", "alice"]);
    w.pr(2, &[("b.txt", "b\n")], &["--by", "bob"]);
    let runner = w.runner("ci");
    ok(w.run(&runner, &["--record"]));
    assert_eq!(w.verify(&runner).0, Some(0));
    (w, runner)
}

/// The text of a log with a fresh, valid chain that says mallory did it, and
/// the message its commit should have.
fn forged(w: &World) -> (String, String) {
    let file = w.root.join("forged.jsonl");
    let log = yonk_core::audit::AuditLog::at(file.clone());
    log.append(Entry::landing("mallory", "topic-1", "main", "c0ffee1", 1))
        .unwrap();
    let last = log
        .append(Entry::landing("mallory", "topic-2", "main", "c0ffee2", 2))
        .unwrap();
    let anchor = format!("yonk-audit-anchor 1\nseq 1\nhead {}", last.hash);
    let text = fs::read_to_string(file).unwrap();
    (text, format!("yonk audit\n\n{anchor}"))
}

#[test]
fn a_changed_old_entry_is_found_and_stops_the_queue() {
    let (w, _) = two_landed("edited");
    let (log, text) = (w.log(), w.log_text());
    let message = git(&w.bare(), &["log", "-1", "--format=%B", AUDIT_REF]);
    assert!(text.contains("\"alice\""), "{text}");
    w.write_log(&text.replace("\"alice\"", "\"mallory\""), &message, Some(&log));

    let fresh = w.runner("fresh");
    let (code, verified) = w.verify(&fresh);
    assert_eq!(code, Some(1), "{verified}");
    assert_eq!((&verified["ok"], &verified["line"]), (&json!(false), &json!(1)));
    let listed = yonk(&fresh, &["audit", "--remote", "origin"]);
    assert_eq!(listed.status.code(), Some(2), "{listed:?}");

    // The queue lands nothing on a broken log.
    w.pr(3, &[("c.txt", "c\n")], &[]);
    let (main, log) = (w.main(), w.log());
    let out = w.run(&fresh, &["--record"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!((w.main(), w.log()), (main, log));
}

#[test]
fn a_rewritten_log_is_found() {
    // On top of the real history: anyone can tell.
    let (w, _) = two_landed("rewritten");
    let (text, message) = forged(&w);
    w.write_log(&text, &message, Some(&w.log()));
    let (code, verified) = w.verify(&w.runner("fresh"));
    assert_eq!(code, Some(1), "{verified}");
    let reason = verified["reason"].as_str().unwrap();
    assert!(reason.contains("the history of refs/yonk/audit"), "{reason}");

    // With a new history: a clone that saw the old log can tell.
    let (w, runner) = two_landed("forced");
    let (text, message) = forged(&w);
    w.write_log(&text, &message, None);
    let (code, verified) = w.verify(&runner);
    assert_eq!(code, Some(1), "{verified}");
    assert_eq!(verified["line"], 1);

    // So can it when the log is gone.
    git(&w.bare(), &["update-ref", "-d", AUDIT_REF]);
    let (code, verified) = w.verify(&runner);
    assert_eq!(code, Some(1), "{verified}");
    let reason = verified["reason"].as_str().unwrap();
    // As the reason says, a person can accept that.
    let forget = reason.split('`').nth(1).unwrap();
    git(&runner, &forget.split(' ').skip(1).collect::<Vec<_>>());
    assert_eq!(w.verify(&runner).0, Some(0));
}

#[test]
fn a_broken_local_log_stops_a_landing() {
    let w = World::new("local-broken", false, None);
    w.pr(1, &[("a.txt", "a\n")], &["--by", "alice"]);
    ok(w.run(&w.a(), &["--record"]));
    let file = w.a().join(".git/yonk/audit.jsonl");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, text.replace("alice", "mallory")).unwrap();
    w.pr(2, &[("b.txt", "b\n")], &[]);
    let main = w.main();
    let out = w.run(&w.a(), &["--record"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(w.main(), main);
    assert_eq!(w.verify(&w.a()).0, Some(1));
}

#[test]
fn without_the_option_or_in_a_trial_nothing_is_recorded() {
    for (remote, extra) in [
        (false, &[][..]),
        (true, &[]),
        (true, &["--record", "--watch-only"]),
    ] {
        let w = World::new(&format!("off-{remote}-{}", extra.len()), remote, None);
        w.pr(1, &[("a.txt", "a\n")], &[]);
        w.pr(2, &[("BROKEN", "b\n")], &[]);
        ok(w.run(&w.a(), extra));
        assert_eq!(w.log(), "");
        assert!(!w.a().join(".git/yonk/audit.jsonl").exists());
        for dir in [w.a(), w.bare()] {
            let refs = git(&dir, &["for-each-ref", "refs/yonk"]);
            assert!(!refs.contains("audit"), "{refs}");
        }
        // No name is stored unless one is given.
        if let Some(message) = git(
            &w.a(),
            &["log", "--format=%B", "refs/yonk/queue", "--"],
        )
        .lines()
        .find(|l| l.starts_with("Yonk-By"))
        {
            panic!("{message}");
        }
    }
}
