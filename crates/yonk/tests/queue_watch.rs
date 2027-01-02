//! `yonk queue run --watch-only`: it says what a real run would do, and every
//! ref of the remote stays as it was. Each case runs the trial and then a real
//! run on a copy of the same remote. No network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        // Fixed, so that the trial and the real run make the same commits.
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = hermetic(Command::new("git").arg("-C").arg(dir).args(args))
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A repository and the bare remote that holds main and the queue.
struct Queue {
    base: PathBuf,
    repo: PathBuf,
}

impl Drop for Queue {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Queue {
    /// Main holds `notes.txt` and `files`.
    fn new(name: &str, files: &[&str]) -> Queue {
        let dir = format!("yonk-queue-watch-{name}-{}", std::process::id());
        let base = std::env::temp_dir().join(dir);
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        for dir in ["repo", "tmp", "home"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("notes.txt"), "one\ntwo\nthree\n").unwrap();
        for file in files {
            std::fs::write(repo.join(file), "x\n").unwrap();
        }
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        git(&repo, &["checkout", "-q", "-b", "scratch"]);
        git(&base, &["clone", "-q", "--bare", "repo", "remote.git"]);
        let q = Queue { base, repo };
        q.add_remote("origin", "remote.git");
        q
    }

    fn add_remote(&self, name: &str, dir: &str) {
        let url = self.base.join(dir);
        git(
            &self.repo,
            &["remote", "add", name, url.to_str().unwrap()],
        );
    }

    /// Queue PR `n`, which `change`s a checkout of main.
    fn queued(&self, n: u64, change: impl FnOnce(&Path)) {
        let repo = &self.repo;
        git(repo, &["checkout", "-q", "-b", &format!("pr{n}"), "main"]);
        change(repo);
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "-m", &format!("pr {n}")]);
        let head = git(repo, &["rev-parse", "HEAD"]);
        git(repo, &["checkout", "-q", "scratch"]);
        let spec = format!("{head}:refs/pull/{n}/head");
        git(repo, &["push", "-q", "origin", &spec]);
        let out = self.yonk(&[
            "enqueue",
            "--remote",
            "origin",
            "--pr",
            &n.to_string(),
            "--head",
            &head,
        ]);
        assert!(out.status.success(), "enqueue: {out:?}");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(YONK);
        cmd.arg("queue").arg("-C").arg(&self.repo).args(args);
        hermetic(&mut cmd)
            .env("HOME", self.base.join("home"))
            .env("TMPDIR", self.base.join("tmp"));
        cmd
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("yonk runs")
    }

    fn refs(&self, dir: &str) -> String {
        git(&self.base.join(dir), &["for-each-ref"])
    }

    fn worktrees(&self) -> usize {
        git(&self.repo, &["worktree", "list"]).lines().count()
    }

    /// The test command `check`, which first logs its batch.
    fn logging(&self, check: &str) -> String {
        let log = self.base.join("tests.log");
        format!("echo \"$YONK_QUEUE_PRS\" >> '{}'; {check}", log.display())
    }

    /// What the test commands were run on, forgetting it and `flag`.
    fn take_log(&self) -> String {
        let log = self.base.join("tests.log");
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(log);
        let _ = std::fs::remove_file(self.base.join("flag"));
        text
    }

    /// Run a trial of `run args` and then the real thing on a copy of the
    /// remote, check that they agree, and return the real output and code.
    fn compare(&self, args: &[&str]) -> (String, i32) {
        let copy = self.base.join("copy.git");
        let status = Command::new("cp")
            .arg("-R")
            .args([self.base.join("remote.git"), copy])
            .status()
            .unwrap();
        assert!(status.success());
        self.add_remote("copy", "copy.git");
        let before = self.refs("remote.git");
        let local_main = git(&self.repo, &["rev-parse", "main"]);

        let mut trial_args = vec!["run", "--watch-only", "--remote", "origin"];
        trial_args.extend(args);
        let trial = self.yonk(&trial_args);
        let tested = self.take_log();
        assert_eq!(self.refs("remote.git"), before, "the trial changed a ref");
        assert_eq!(git(&self.repo, &["rev-parse", "main"]), local_main);
        assert_eq!(self.worktrees(), 1);

        let mut real_args = vec!["run", "--remote", "copy"];
        real_args.extend(args);
        let real = self.yonk(&real_args);
        assert_eq!(self.take_log(), tested, "other batches were tested");
        assert_eq!(real.status.code(), trial.status.code(), "{trial:?}");

        let trial = String::from_utf8(trial.stdout).unwrap();
        let unmarked: String = trial
            .lines()
            .map(|line| {
                let line = line.strip_prefix("trial: ").expect(line);
                assert!(!line.starts_with("landed"), "{line}");
                let line = line
                    .replace("would land ", "landed ")
                    .replace("would send back ", "ejected ")
                    .replace("would hold ", "held ")
                    .replace("would be held", "is held");
                format!("{line}\n")
            })
            .collect();
        let code = real.status.code().unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        assert_eq!(unmarked, real);
        (real, code)
    }
}

fn add(file: &'static str) -> impl FnOnce(&Path) {
    move |repo| std::fs::write(repo.join(file), "x\n").unwrap()
}

fn notes(text: &'static str) -> impl FnOnce(&Path) {
    move |repo| std::fs::write(repo.join("notes.txt"), text).unwrap()
}

#[test]
fn two_prs_that_break_each_other() {
    let q = Queue::new("break", &[]);
    q.queued(1, add("A"));
    q.queued(2, add("B"));
    let cmd = q.logging("! { test -e A && test -e B; }");
    let (out, code) = q.compare(&["--test-cmd", &cmd]);
    assert!(out.contains("landed #1 as "), "{out}");
    // It fails only on a main that holds #1.
    assert!(out.contains("ejected #2: tests failed"), "{out}");
    assert_eq!(code, 0);
}

#[test]
fn a_pr_that_conflicts() {
    let q = Queue::new("conflict", &[]);
    q.queued(1, notes("uno\ntwo\nthree\n"));
    q.queued(2, notes("eins\ntwo\nthree\n"));
    let cmd = q.logging("true");
    let (out, _) = q.compare(&["--test-cmd", &cmd]);
    assert!(out.contains("landed #1 as "), "{out}");
    assert!(out.contains("ejected #2: PR #2 conflicts with main"), "{out}");
}

#[test]
fn a_flaky_pr() {
    let q = Queue::new("flaky", &[]);
    q.queued(1, add("A"));
    let flag = q.base.join("flag");
    let flag = flag.display();
    let cmd = q.logging(&format!("test -e '{flag}' || {{ touch '{flag}'; false; }}"));
    let (out, _) = q.compare(&["--test-cmd", &cmd]);
    assert!(out.contains("(flaky: passed on retry after"), "{out}");
}

#[test]
fn a_broken_main_and_a_quick_check() {
    let q = Queue::new("broken", &["BROKEN"]);
    q.queued(1, add("A"));
    q.queued(2, add("BAD"));
    let cmd = q.logging("test ! -e BROKEN");
    let args = ["--test-cmd", &cmd, "--quick-cmd", "test ! -e BAD"];
    let (out, code) = q.compare(&args);
    assert!(out.contains("held #1: main is broken at "), "{out}");
    assert!(out.contains("ejected #2: quick check failed"), "{out}");
    assert!(out.contains("every queued PR is held"), "{out}");
    assert_eq!(code, 3);
}

#[test]
fn a_pr_that_repairs_main_and_a_limit_of_steps() {
    let q = Queue::new("repair", &["BROKEN"]);
    q.queued(1, add("A"));
    q.queued(2, |repo| std::fs::remove_file(repo.join("BROKEN")).unwrap());
    q.queued(3, notes("one\ntwo\ntres\n"));
    let cmd = q.logging("test ! -e BROKEN");
    let args = ["--test-cmd", &cmd, "--max-batch", "1", "--max-steps", "3"];
    let (out, code) = q.compare(&args);
    assert!(out.contains("landed #2 as "), "{out}");
    assert!(out.contains("stopped after 3 steps; "), "{out}");
    assert_eq!(code, 0);
}

#[test]
fn a_trial_with_a_time_limit() {
    let q = Queue::new("time-limit", &[]);
    q.queued(1, add("A"));
    let cmd = q.logging("true");
    let (out, code) = q.compare(&["--test-cmd", &cmd, "--stop-after", "600"]);
    assert!(out.contains("landed #1 as "), "{out}");
    assert_eq!(code, 0);

    // The first test outlasts the limit, so no second batch starts.
    let q = Queue::new("time-limit-passes", &[]);
    q.queued(1, add("A"));
    q.queued(2, add("B"));
    let cmd = q.logging("sleep 5");
    let args = ["--test-cmd", &cmd, "--max-batch", "1", "--stop-after", "4"];
    let (out, code) = q.compare(&args);
    assert!(out.contains("landed #1 as "), "{out}");
    assert!(out.contains("time limit of 4 s; 1 still queued: #2"), "{out}");
    assert_eq!(code, 0);
}

#[test]
fn without_a_remote_no_ref_changes() {
    let q = Queue::new("local", &[]);
    let head = git(&q.repo, &["commit-tree", "main^{tree}", "-p", "main", "-m", "pr"]);
    let out = q.yonk(&["enqueue", "--pr", "1", "--head", &head]);
    assert!(out.status.success(), "{out:?}");
    let before = q.refs("repo");
    let out = q.yonk(&["run", "--watch-only", "--test-cmd", "true"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("trial: would land #1 as "), "{out:?}");
    assert!(text.ends_with("trial: queue empty\n"), "{out:?}");
    assert_eq!(q.refs("repo"), before);
}

#[test]
fn dry_run_names_the_flag() {
    let q = Queue::new("dry-run", &[]);
    let out = q.yonk(&["run", "--dry-run"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("yonk queue run --watch-only"), "{err}");
}

/// Ctrl-C reaches the whole process group. A test command with a time limit is
/// in a group of its own and goes on, as does one if only `yonk` is signalled.
#[cfg(unix)]
#[test]
fn an_interrupted_trial_leaves_no_worktree() {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    let cases: [(&str, bool, &[&str]); 4] = [
        ("group", true, &[]),
        ("alone", false, &[]),
        ("limit", true, &["--test-timeout", "60"]),
        ("stop-after", true, &["--stop-after", "600"]),
    ];
    for (name, group, extra) in cases {
        let q = Queue::new(&format!("int-{name}"), &[]);
        q.queued(1, add("A"));
        let before = q.refs("remote.git");
        let started = q.base.join("started");
        let cmd = format!("touch '{}'; exec sleep 8", started.display());
        let mut args = vec!["run", "--watch-only", "--remote", "origin"];
        args.extend(["--test-cmd", &cmd]);
        args.extend(extra);
        let child = q
            .command(&args)
            .process_group(0)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        while !started.exists() {
            assert!(start.elapsed() < Duration::from_secs(60), "{name}");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(q.worktrees(), 2, "{name}");
        let target = match group {
            true => format!("-{}", child.id()),
            false => child.id().to_string(),
        };
        let kill = Command::new("sh")
            .args(["-c", r#"kill -s INT -- "$1""#, "sh", &target])
            .status()
            .unwrap();
        assert!(kill.success(), "{name}");
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(130), "{name}: {out:?}");
        assert_eq!(out.stdout, b"", "{name}");
        assert_eq!(q.worktrees(), 1, "{name}");
        let left: Vec<_> = std::fs::read_dir(q.base.join("tmp"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n.to_string_lossy().starts_with("yonk-queue-worktree-"))
            .collect();
        assert!(left.is_empty(), "{name}: {left:?}");
        assert_eq!(q.refs("remote.git"), before, "{name}");
    }
}
