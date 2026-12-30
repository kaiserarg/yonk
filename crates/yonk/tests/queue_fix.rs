//! `yonk queue run --fix-command`, with shell scripts as the agent, against a
//! local bare remote. No network.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

/// Fails while the merge has a file named `broken`.
const TESTS: &str = "test ! -f broken";

/// An agent whose repair works.
const REPAIR: &str = "git rm -q broken && git commit -qm repair";

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
}

/// A clone of a bare `origin`, with a directory `out` for what agents note.
struct Repo {
    base: PathBuf,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Repo {
    fn new(name: &str) -> Repo {
        let base = std::env::temp_dir().join(format!("yonk-fix-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("out")).unwrap();
        let r = Repo { base };
        r.run_git(
            &r.base,
            &["init", "-q", "--bare", "-b", "main", "origin.git"],
        );
        r.run_git(&r.base, &["clone", "-q", "origin.git", "clone"]);
        r.git(&["checkout", "-q", "-b", "main"]);
        r.commit("greet.py", "def greet(name):\n    return name\n");
        r.git(&["push", "-q", "origin", "main"]);
        r
    }

    fn clone_dir(&self) -> PathBuf {
        self.base.join("clone")
    }

    fn run_git(&self, dir: &Path, args: &[&str]) -> String {
        let out = hermetic(Command::new("git").arg("-C").arg(dir).args(args))
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn git(&self, args: &[&str]) -> String {
        self.run_git(&self.clone_dir(), args)
    }

    fn commit(&self, file: &str, text: &str) -> String {
        std::fs::write(self.clone_dir().join(file), text).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", file]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// The commit at `name` on `origin`.
    fn remote(&self, name: &str) -> String {
        self.run_git(&self.base.join("origin.git"), &["rev-parse", name])
    }

    /// Pull request `pr` from branch `pr-<pr>`, which adds `file`.
    fn open_pr(&self, pr: u64, file: &str, text: &str) -> String {
        let branch = format!("pr-{pr}");
        self.git(&["checkout", "-q", "-b", &branch, "main"]);
        let head = self.commit(file, text);
        self.git(&["push", "-q", "origin", &branch]);
        self.git(&["checkout", "-q", "main"]);
        head
    }

    fn yonk(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(YONK);
        cmd.args(["queue", "--remote", "origin"])
            .args(args)
            .current_dir(self.clone_dir())
            .env("OUT", self.base.join("out"))
            .env("YONK", YONK)
            .env("CLONE", self.clone_dir());
        hermetic(&mut cmd).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.yonk(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn enqueue(&self, pr: u64, head: &str) {
        self.ok(&["enqueue", "--pr", &pr.to_string(), "--head", head]);
    }

    /// `run` with [`TESTS`] and `agent` as the fix command.
    fn repair(&self, agent: &str, more: &[&str]) -> String {
        let mut args = vec!["run", "--test-cmd", TESTS, "--fix-command", agent];
        args.extend(more);
        self.ok(&args)
    }

    fn status(&self, pr: u64) -> Value {
        let out = self.ok(&["status", "--pr", &pr.to_string(), "--json"]);
        serde_json::from_str(&out).unwrap()
    }

    /// What became of the repair, as `status` says it.
    fn note(&self, pr: u64) -> String {
        let status = self.status(pr);
        status["pr_status"]["repair"]
            .as_str()
            .unwrap_or_else(|| panic!("no repair: {status}"))
            .to_string()
    }

    /// What the agent wrote to `$OUT/name`.
    fn out(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.base.join("out").join(name)).ok()
    }
}

#[test]
fn a_repair_is_pushed_queued_again_and_lands() {
    let r = Repo::new("lands");
    let head = r.open_pr(1, "broken", "x\n");
    r.enqueue(1, &head);
    let agent = format!(
        "cat > \"$OUT/stdin\"; \"$YONK\" queue -C \"$CLONE\" --remote origin status --pr 1 --json \
         > \"$OUT/status\"; echo \"$YONK_QUEUE_BASE $YONK_QUEUE_PRS\" > \"$OUT/env\"; {REPAIR}"
    );
    let main = r.remote("main");
    let run = r.repair(&agent, &[]);
    assert!(run.contains("ejected #1: tests failed"), "{run}");
    assert!(run.contains("landed #1"), "{run}");

    assert_eq!(r.out("stdin"), r.out("status"));
    let input: Value = serde_json::from_str(&r.out("stdin").unwrap()).unwrap();
    assert_eq!(input["pr_status"]["queued"], false);
    assert_eq!(input["pr_status"]["event"]["event"], "ejected");
    assert!(input["pr_status"]["failure"].is_object(), "{input}");
    assert_eq!(r.out("env").unwrap(), format!("{main} 1\n"));

    // A fast-forward of the branch, which landed.
    let repaired = r.remote("pr-1");
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["merge-base", "--is-ancestor", &head, &repaired]);
    r.git(&["merge-base", "--is-ancestor", &repaired, "origin/main"]);
    let note = r.note(1);
    assert!(note.contains("to `pr-1` and queued it again"), "{note}");
    let text = r.ok(&["status", "--pr", "1"]);
    assert!(text.contains(&format!("\nRepair: {note}\n")), "{text}");
    // The worktree is gone.
    assert_eq!(r.git(&["worktree", "list"]).lines().count(), 1);
}

#[test]
fn one_repair_until_a_person_queues_it_again() {
    let r = Repo::new("once");
    let head = r.open_pr(1, "broken", "x\n");
    r.enqueue(1, &head);
    let agent = "echo >> \"$OUT/runs\"; echo >> more && git add more && git commit -qm try";
    // Each run takes one step, so the limit holds across runs.
    r.repair(agent, &["--once", "--retries", "0"]);
    let second = r.remote("pr-1");
    assert_ne!(second, head);
    assert_eq!(r.status(1)["pr_status"]["queued"], true);
    let run = r.repair(agent, &["--once", "--retries", "0"]);
    assert!(run.contains("already tried"), "{run}");
    assert_eq!(r.out("runs").unwrap().lines().count(), 1);
    assert_eq!(r.remote("pr-1"), second);
    assert_eq!(r.status(1)["pr_status"]["queued"], false);
    assert!(r.note(1).contains("queued it again"));

    r.enqueue(1, &second);
    assert!(r.status(1)["pr_status"]["repair"].is_null());
    r.repair(agent, &["--retries", "0"]);
    assert_eq!(r.out("runs").unwrap().lines().count(), 2);
}

#[test]
fn nothing_is_pushed_without_new_commits_that_keep_the_head() {
    for (name, agent, why) in [
        ("none", "true", "made no new commit"),
        ("dirty", "rm broken", "made no new commit"),
        (
            "failed",
            "git rm -q broken && git commit -qm r; exit 7",
            "exit status: 7",
        ),
        ("back", "git reset -q --hard HEAD~1", "made no new commit"),
        (
            "amended",
            "git rm -q broken && git commit -q --amend -m other --allow-empty",
            "never force-pushed",
        ),
    ] {
        let r = Repo::new(name);
        let head = r.open_pr(1, "broken", "x\n");
        r.enqueue(1, &head);
        r.repair(agent, &[]);
        assert_eq!(r.remote("pr-1"), head, "{name}");
        assert_eq!(r.status(1)["pr_status"]["queued"], false, "{name}");
        let note = r.note(1);
        assert!(note.starts_with("Nothing was pushed: "), "{name}: {note}");
        assert!(note.contains(why), "{name}: {note}");
    }
}

/// Whether the process `pid` still runs.
#[cfg(target_os = "linux")]
fn alive(pid: &str) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
    stat.is_ok_and(|s| {
        !s.rsplit(')')
            .next()
            .unwrap_or("")
            .trim_start()
            .starts_with('Z')
    })
}

#[cfg(target_os = "linux")]
#[test]
fn a_time_limit_kills_everything_the_command_started() {
    let r = Repo::new("timeout");
    let head = r.open_pr(1, "broken", "x\n");
    r.enqueue(1, &head);
    // One child in the group, one that left it for a session of its own.
    let agent = "sleep 60 & echo $! > \"$OUT/child\"; \
                 setsid sh -c 'echo $$ > \"$OUT/loose\"; exec sleep 60' & sleep 60";
    let start = std::time::Instant::now();
    r.repair(agent, &["--fix-timeout", "2"]);
    assert!(start.elapsed().as_secs() < 40);
    let note = r.note(1);
    assert!(note.contains("ran past its limit of 2 s"), "{note}");
    for name in ["child", "loose"] {
        let pid = r.out(name).unwrap();
        assert!(!alive(&pid), "{name} {pid} survived");
    }
    assert_eq!(r.remote("pr-1"), head);
    assert_eq!(r.git(&["worktree", "list"]).lines().count(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn nothing_is_left_running_after_a_repair() {
    let r = Repo::new("leftover");
    let head = r.open_pr(1, "broken", "x\n");
    r.enqueue(1, &head);
    let agent = format!("setsid sleep 60 & echo $! > \"$OUT/loose\"; sleep 0.2; {REPAIR}");
    assert!(r.repair(&agent, &[]).contains("landed #1"));
    assert!(!alive(&r.out("loose").unwrap()));
}

#[test]
fn a_repair_is_dropped_if_the_branch_moved() {
    for (name, meanwhile) in [
        // Someone pushed more.
        ("ahead", "git push -q origin \"$(git commit-tree HEAD^{tree} -p HEAD -m theirs):refs/heads/pr-1\""),
        // Someone took a commit back: a plain push would bring it back.
        ("behind", "git push -qf origin HEAD~1:refs/heads/pr-1"),
        ("deleted", "git push -q origin :refs/heads/pr-1"),
    ] {
        let r = Repo::new(name);
        let head = r.open_pr(1, "broken", "x\n");
        r.enqueue(1, &head);
        let agent = format!(
            "{meanwhile} && git ls-remote origin refs/heads/pr-1 > \"$OUT/theirs\" && {REPAIR}"
        );
        r.repair(&agent, &[]);
        let theirs = r.out("theirs").unwrap();
        let listed = r.git(&["ls-remote", "origin", "refs/heads/pr-1"]);
        assert_eq!(listed, theirs.trim(), "{name}");
        assert_eq!(r.note(1), "It was dropped: the branch moved meanwhile.", "{name}");
        assert_eq!(r.status(1)["pr_status"]["queued"], false, "{name}");
    }
}

#[test]
fn a_repair_is_dropped_if_the_pull_request_was_dequeued_meanwhile() {
    let r = Repo::new("dequeued");
    let head = r.open_pr(1, "broken", "x\n");
    r.enqueue(1, &head);
    // As when the pull request is closed.
    let agent = format!("\"$YONK\" queue -C \"$CLONE\" --remote origin dequeue --pr 1; {REPAIR}");
    r.repair(&agent, &[]);
    assert_eq!(r.remote("pr-1"), head);
    assert!(r.note(1).contains("dequeued meanwhile"));
}

#[test]
fn the_command_does_not_run_for_a_fork() {
    let r = Repo::new("fork");
    let head = r.open_pr(1, "broken", "x\n");
    // As GitHub shows a fork: its commits, on no branch here.
    r.git(&["push", "-q", "origin", "pr-1:refs/pull/1/head", ":pr-1"]);
    r.enqueue(1, &head);
    let main = r.remote("main");
    r.repair("touch \"$OUT/ran\"", &[]);
    assert_eq!(r.out("ran"), None);
    assert!(r.note(1).contains("from a fork"), "{}", r.note(1));
    assert_eq!(r.remote("main"), main);
}

#[test]
fn the_command_does_not_run_if_the_branch_is_not_clear() {
    let r = Repo::new("unclear");
    let head = r.open_pr(1, "broken", "x\n");
    r.git(&["push", "-q", "origin", "pr-1:copy"]);
    r.enqueue(1, &head);
    r.repair("touch \"$OUT/ran\"", &[]);
    assert_eq!(r.out("ran"), None);
    assert!(r.note(1).contains("several branches"), "{}", r.note(1));
}

#[test]
fn a_conflict_is_repaired_by_merging_main() {
    let r = Repo::new("conflict");
    let head = r.open_pr(1, "greet.py", "def greet(name):\n    return 'hi ' + name\n");
    r.commit("greet.py", "def greet(name):\n    return 'yo ' + name\n");
    r.git(&["push", "-q", "origin", "main"]);
    r.enqueue(1, &head);
    let agent = "cat > \"$OUT/stdin\"; git merge -q \"$YONK_QUEUE_BASE\"; \
                 printf \"def greet(name):\\n    return 'hi yo ' + name\\n\" > greet.py; \
                 git commit -qam merged";
    let run = r.repair(agent, &[]);
    assert!(run.contains("landed #1"), "{run}");
    let input: Value = serde_json::from_str(&r.out("stdin").unwrap()).unwrap();
    assert_eq!(
        input["pr_status"]["failure"]["stage"], "conflict",
        "{input}"
    );
}

#[test]
fn a_semantic_finding_is_repaired() {
    let r = Repo::new("finding");
    let head = r.open_pr(
        1,
        "use.py",
        "from greet import greet\n\n\ndef main():\n    return greet('a')\n",
    );
    r.commit("greet.py", "def hello(name):\n    return name\n");
    r.git(&["push", "-q", "origin", "main"]);
    r.enqueue(1, &head);
    let agent = "cat > \"$OUT/stdin\"; git merge -q \"$YONK_QUEUE_BASE\" && \
                 sed -i.bak 's/greet(/hello(/; s/import greet/import hello/' use.py && \
                 rm use.py.bak && git commit -qam renamed";
    let run = r.repair(agent, &["--strict-check"]);
    assert!(run.contains("landed #1"), "{run}");
    let input: Value = serde_json::from_str(&r.out("stdin").unwrap()).unwrap();
    let stage = &input["pr_status"]["failure"]["stage"];
    assert_eq!(stage, "semantic-check", "{input}");
}

#[test]
fn an_urgent_pull_request_stays_urgent_and_keeps_its_title() {
    let r = Repo::new("urgent");
    let head = r.open_pr(1, "broken", "x\n");
    let enqueue = ["enqueue", "--pr", "1", "--front", "--title", "Add it"];
    r.ok(&[&enqueue[..], &["--head", &head]].concat());
    r.repair(REPAIR, &["--once"]);
    let status = r.status(1);
    assert_eq!(status["urgent"], serde_json::json!([1]), "{status}");
    assert_eq!(status["titles"]["1"], "Add it", "{status}");
}

#[test]
fn the_flag_needs_a_remote_and_a_command() {
    let r = Repo::new("flags");
    let local = |args: &[&str]| {
        let mut cmd = Command::new(YONK);
        cmd.args(["queue", "run"])
            .args(args)
            .current_dir(r.clone_dir());
        hermetic(&mut cmd).output().unwrap()
    };
    for (args, why) in [
        (&["--fix-command", "true"][..], "needs `--remote`"),
        (&["--fix-command", " ", "--remote", "origin"], "is blank"),
        (&["--fix-command", "true", "--watch-only"], "cannot be used"),
        (&["--fix-timeout", "5"], "--fix-command"),
    ] {
        let out = local(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(why), "{args:?}: {err}");
    }
}
