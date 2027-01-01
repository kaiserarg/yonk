//! `GitBackend` running test commands side by side, on a real repository.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use yonk_core::queue::engine::{
    Backend, Entry, MainWatch, Options, Progress, State, Step, Ticket, Touch, Verdict,
};
use yonk_core::queue::git::{Git, GitBackend, Method, QuickBackend};
use yonk_core::queue::size::Sizes;
use yonk_core::queue::slots::Slots;
use yonk_core::queue::time_limit::TimeLimit;
use yonk_core::queue::train::{Train, Turn};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A repository, and a directory outside it for test commands to write to.
struct Fixture {
    dir: TempDir,
    out: TempDir,
    git: Git,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = TempDir::new(tag);
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        git(&dir, &["checkout", "-q", "-b", "scratch"]);
        let git = Git {
            repo: dir.path().to_path_buf(),
        };
        let out = TempDir::new(&format!("{tag}-out"));
        Fixture { dir, out, git }
    }

    fn main_tip(&self) -> String {
        git(&self.dir, &["rev-parse", "main"]).trim().to_string()
    }

    /// A commit on `base` that adds `file`.
    fn commit(&self, base: &str, file: &str) -> String {
        git(&self.dir, &["checkout", "-q", "--detach", base]);
        std::fs::write(self.dir.join(file), "x\n").unwrap();
        git(&self.dir, &["add", "-A"]);
        git(&self.dir, &["commit", "-q", "-m", file]);
        let head = git(&self.dir, &["rev-parse", "HEAD"]).trim().to_string();
        git(&self.dir, &["checkout", "-q", "scratch"]);
        head
    }

    /// `$OUT` in `test_cmd` is the directory for notes.
    fn backend(&self, test_cmd: &str, limit: usize) -> GitBackend<'_> {
        let out = self.out.path().display();
        GitBackend {
            git: &self.git,
            remote: None,
            main: "main".into(),
            test_cmd: format!("OUT='{out}'\n{test_cmd}"),
            yonk: PathBuf::from("/nonexistent/yonk"),
            strict_check: None,
            slots: Slots::new(limit),
        }
    }

    fn read(&self, name: &str) -> String {
        let path = self.out.join(name);
        wait_for(|| std::fs::read_to_string(&path).is_ok_and(|t| t.ends_with('\n')));
        std::fs::read_to_string(path).unwrap().trim().to_string()
    }

    fn worktrees(&self) -> usize {
        git(&self.dir, &["worktree", "list"]).lines().count() - 1
    }
}

fn wait_for(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(30), "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A zombie counts as gone: only its parent's `wait` is missing.
fn gone(pid: &str) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .expect("ps runs");
    let stat = String::from_utf8_lossy(&out.stdout);
    stat.trim().is_empty() || stat.trim().starts_with('Z')
}

fn entry(pr: u64, head: &str, file: &str) -> Entry {
    Entry {
        pr,
        head: head.to_string(),
        touches: vec![Touch {
            path: file.into(),
            entity: None,
        }],
    }
}

/// Start one run of a new commit, as PR `pr`.
fn start(
    f: &Fixture,
    backend: &mut GitBackend,
    pr: u64,
    timeout: Option<Duration>,
) -> yonk_core::queue::Result<Ticket> {
    let base = f.main_tip();
    let file = format!("{pr}.txt");
    let head = f.commit(&base, &file);
    backend.start_test(&base, &head, &[&entry(pr, &head, &file)], timeout)
}

/// Starts a process that would outlive the command, notes both and waits.
const HANGS: &str = r#"sleep 60 &
echo "$! $$" > "$OUT/pids-$YONK_QUEUE_PRS"
wait"#;

fn pids(f: &Fixture, pr: u64) -> Vec<String> {
    let line = f.read(&format!("pids-{pr}"));
    line.split(' ').map(str::to_string).collect()
}

#[test]
fn runs_go_side_by_side_each_in_its_own_slot_and_worktree() {
    let f = Fixture::new("slots-side-by-side");
    // Passes only if the other run is going on at the same time.
    let cmd = r#"echo "$YONK_QUEUE_SLOT $PWD" > "$OUT/run-$YONK_QUEUE_PRS"
for i in $(seq 300); do
  [ -f "$OUT/run-1" ] && [ -f "$OUT/run-2" ] && exit 0
  sleep 0.1
done
exit 1"#;
    let mut backend = f.backend(cmd, 2);
    assert_eq!(backend.parallel_limit(), 2);
    let one = start(&f, &mut backend, 1, None).unwrap();
    let two = start(&f, &mut backend, 2, None).unwrap();
    assert_ne!(one, two);
    let full = start(&f, &mut backend, 3, None).unwrap_err();
    assert!(full.to_string().contains("busy"), "{full}");

    let mut ended = Vec::new();
    for _ in 0..2 {
        let (ticket, tested) = backend.next_result().unwrap();
        let (verdict, _) = tested.unwrap();
        assert_eq!(verdict, Verdict::Pass);
        ended.push(ticket);
    }
    ended.sort();
    assert_eq!(ended, [one, two]);
    let (a, b) = (f.read("run-1"), f.read("run-2"));
    let (slot_a, dir_a) = a.split_once(' ').unwrap();
    let (slot_b, dir_b) = b.split_once(' ').unwrap();
    assert_eq!((slot_a, slot_b), ("0", "1"));
    assert_ne!(dir_a, dir_b);
    assert!(!Path::new(dir_a).exists() && !Path::new(dir_b).exists());
    assert_eq!(f.worktrees(), 0);
    assert!(backend.next_result().is_err(), "nothing is running");
}

#[test]
fn cancel_kills_the_group_and_frees_the_slot() {
    let f = Fixture::new("slots-cancel");
    let cmd = format!("if [ \"$YONK_QUEUE_PRS\" = 1 ]; then {HANGS}\nfi");
    let mut backend = f.backend(&cmd, 2);
    let hung = start(&f, &mut backend, 1, None).unwrap();
    let pids = pids(&f, 1);
    backend.cancel(hung).unwrap();
    wait_for(|| pids.iter().all(|pid| gone(pid)));
    assert_eq!(f.worktrees(), 0);
    // The cancelled run is not reported, and its slot is free again.
    let next = start(&f, &mut backend, 2, None).unwrap();
    let again = start(&f, &mut backend, 3, None).unwrap();
    for _ in 0..2 {
        let (ticket, _) = backend.next_result().unwrap();
        assert!(ticket == next || ticket == again);
    }
    assert!(backend.next_result().is_err());
    backend.cancel(hung).unwrap();
}

#[test]
fn a_run_past_its_time_limit_is_killed_with_all_it_started() {
    let f = Fixture::new("slots-timeout");
    let mut backend = f.backend(&format!("echo started\n{HANGS}"), 2);
    let ticket = start(&f, &mut backend, 1, Some(Duration::from_secs(2))).unwrap();
    let (ended, tested) = backend.next_result().unwrap();
    let (verdict, report) = tested.unwrap();
    assert_eq!(ended, ticket);
    assert_eq!(verdict, Verdict::Fail("tests timed out after 2 s".into()));
    assert!(report.is_some());
    let pids = pids(&f, 1);
    wait_for(|| pids.iter().all(|pid| gone(pid)));
    assert_eq!(f.worktrees(), 0);
}

/// After the time limit of the run: the first test goes on, since there was none
/// before it; the others don't fit any more. Both ways of testing.
#[test]
fn a_test_that_does_not_fit_in_the_time_left_has_no_verdict() {
    for limit in [1, 2] {
        let f = Fixture::new("slots-time-left");
        let cmd = format!("if [ \"$YONK_QUEUE_PRS\" = 1 ]; then sleep 1; exit 0; fi\n{HANGS}");
        let mut backend = f.backend(&cmd, limit);
        // 0.2 s are left after it.
        let time = Arc::new(TimeLimit::new(Duration::from_secs(1)));
        backend.slots = Slots::new(limit).stop_after(Arc::clone(&time));
        wait_for(|| time.passed());
        let base = f.main_tip();
        let mut test = |pr: u64| {
            let file = format!("{pr}.txt");
            let head = f.commit(&base, &file);
            let batch = entry(pr, &head, &file);
            if limit == 1 {
                return backend.test_report(&base, &head, &[&batch], None);
            }
            let ticket = backend.start_test(&base, &head, &[&batch], None).unwrap();
            let (ended, tested) = backend.next_result().unwrap();
            assert_eq!(ended, ticket);
            tested
        };
        assert_eq!(test(1).unwrap().0, Verdict::Pass);
        let stopped = test(2).unwrap_err();
        assert!(TimeLimit::stopped(&stopped), "{stopped}");
        // It was stopped before or after it wrote its notes.
        if let Ok(pids) = std::fs::read_to_string(f.out.join("pids-2")) {
            wait_for(|| pids.split_whitespace().all(gone));
        }
        assert_eq!(f.worktrees(), 0);
    }
}

#[test]
fn dropping_the_backend_leaves_no_process_or_worktree() {
    let f = Fixture::new("slots-drop");
    let mut backend = f.backend(HANGS, 2);
    start(&f, &mut backend, 1, None).unwrap();
    start(&f, &mut backend, 2, None).unwrap();
    let mut all = pids(&f, 1);
    all.extend(pids(&f, 2));
    assert_eq!(f.worktrees(), 2);
    drop(backend);
    wait_for(|| all.iter().all(|pid| gone(pid)));
    assert_eq!(f.worktrees(), 0);
}

#[test]
fn an_error_while_starting_leaves_no_worktree() {
    let f = Fixture::new("slots-hook");
    let hook = f.dir.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let base = f.main_tip();
    let head = f.commit(&base, "1.txt");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    let mode = <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755);
    std::fs::set_permissions(&hook, mode).unwrap();
    let mut backend = f.backend("true", 2);
    let batch = entry(1, &head, "1.txt");
    assert!(backend.start_test(&base, &head, &[&batch], None).is_err());
    assert!(backend.test(&base, &head, &[&batch]).is_err());
    assert_eq!(f.worktrees(), 0);
}

#[test]
fn a_blocking_run_takes_a_free_slot_and_time_limits_still_hold() {
    let f = Fixture::new("slots-blocking");
    let cmd = format!("if [ \"$YONK_QUEUE_PRS\" = 1 ]; then {HANGS}\nfi");
    // The quick check waits until the other run's processes are gone.
    let quick = format!(
        r#"OUT='{}'
echo "$YONK_QUEUE_SLOT" > "$OUT/quick-slot"
read a b < "$OUT/pids-1"
for i in $(seq 300); do
  case "$(ps -o stat= -p "$a")" in ''|Z*) exit 0;; esac
  sleep 0.1
done
exit 1"#,
        f.out.path().display()
    );
    let mut backend = QuickBackend {
        inner: f.backend(&cmd, 2),
        quick_cmd: Some(quick),
        method: Method::Merge,
        ci_changes: Default::default(),
    };
    let base = f.main_tip();
    let one = f.commit(&base, "1.txt");
    let two = f.commit(&base, "2.txt");
    let limit = Some(Duration::from_secs(3));
    let hung = backend
        .start_test(&base, &one, &[&entry(1, &one, "1.txt")], limit)
        .unwrap();
    pids(&f, 1);
    let (verdict, _) = backend
        .quick_test(&base, &two, &[&entry(2, &two, "2.txt")], None)
        .unwrap();
    assert_eq!(verdict, Verdict::Pass);
    assert_eq!(f.read("quick-slot"), "1");
    let (ticket, tested) = backend.next_result().unwrap();
        let (verdict, _) = tested.unwrap();
    assert_eq!(ticket, hung);
    assert_eq!(verdict, Verdict::Fail("tests timed out after 3 s".into()));
}

#[test]
fn a_serial_backend_sets_no_slot() {
    let f = Fixture::new("slots-serial");
    let mut backend = f.backend(r#"[ -z "${YONK_QUEUE_SLOT+set}" ]"#, 1);
    assert_eq!(backend.parallel_limit(), 1);
    let base = f.main_tip();
    let head = f.commit(&base, "1.txt");
    let verdict = backend.test(&base, &head, &[&entry(1, &head, "1.txt")]);
    assert_eq!(verdict.unwrap(), Verdict::Pass);
}

#[test]
fn a_train_tests_two_batches_at_once_and_lands_both() {
    let f = Fixture::new("slots-train");
    let base = f.main_tip();
    let mut state = State::default();
    for pr in [1, 2] {
        let file = format!("{pr}.txt");
        let head = f.commit(&base, &file);
        state.enqueue(entry(pr, &head, &file));
    }
    let cmd = r#"echo >> "$OUT/run-$YONK_QUEUE_PRS"
for i in $(seq 300); do
  [ -f "$OUT/run-1" ] && [ -f "$OUT/run-2" ] && exit 0
  sleep 0.1
done
exit 1"#;
    let mut backend = f.backend(cmd, 2);
    let (mut train, mut watch) = (Train::new(), MainWatch::default());
    let sizes = Sizes { batch: 1, train: 2 };
    let options = Options {
        retries: 0,
        test_timeout: None,
    };
    let mut landed = Vec::new();
    for _ in 0..20 {
        let turn = train.advance(&mut state, &mut backend, sizes, &options, &mut watch);
        if let Turn::Progress(Progress::Done(outcome), _) = turn.unwrap() {
            match outcome.step {
                Step::Landed { prs, .. } => landed.extend(prs.into_iter().map(|p| p.0)),
                Step::Idle => break,
                other => panic!("unexpected step {other:?}"),
            }
        }
    }
    assert_eq!(landed, [1, 2]);
    // Each was tested once: the second landed without a rebuild.
    assert_eq!(f.read("run-1"), "");
    assert_eq!(f.read("run-2"), "");
    assert_eq!(f.worktrees(), 0);
}

/// Set in the child process of the test below.
const CHILD: &str = "YONK_TEST_LOG_ORDER";

#[test]
fn the_heads_log_is_streamed_and_the_next_shown_once_it_is_the_head() {
    if std::env::var_os(CHILD).is_some() {
        return log_order_scenario();
    }
    // The logs go to the process's stderr, which only a child can capture.
    let name = std::thread::current().name().unwrap().to_string();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([name.as_str(), "--exact", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    let at = |mark: &str| {
        assert_eq!(text.matches(mark).count(), 1, "{mark} in {text}");
        text.find(mark).unwrap()
    };
    assert!(at("LOG-HEAD") < at("MARK-NEXT-ENDED"), "{text}");
    assert!(at("MARK-NEXT-ENDED") < at("MARK-LANDED"), "{text}");
    assert!(at("MARK-LANDED") < at("LOG-NEXT"), "{text}");
}

fn log_order_scenario() {
    let f = Fixture::new("slots-logs");
    let cmd = r#"if [ "$YONK_QUEUE_PRS" = 1 ]; then
  echo LOG-"HEAD"
  touch "$OUT/said"
  while [ ! -f "$OUT/go" ]; do sleep 0.05; done
else
  while [ ! -f "$OUT/said" ]; do sleep 0.05; done
  echo LOG-"NEXT"
fi"#;
    let mut backend = f.backend(cmd, 2);
    let base = f.main_tip();
    assert_eq!(backend.tip().unwrap(), base);
    let one = f.commit(&base, "1.txt");
    let two = f.commit(&one, "2.txt");
    let head = backend
        .start_test(&base, &one, &[&entry(1, &one, "1.txt")], None)
        .unwrap();
    let next = backend
        .start_test(&one, &two, &[&entry(2, &two, "2.txt")], None)
        .unwrap();
    assert_eq!(backend.next_result().unwrap().0, next);
    eprintln!("MARK-NEXT-ENDED");
    std::fs::write(f.out.join("go"), "").unwrap();
    assert_eq!(backend.next_result().unwrap().0, head);
    assert!(backend.land(&base, &one).unwrap());
    eprintln!("MARK-LANDED");
    backend.tip().unwrap();
}
