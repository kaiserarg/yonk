//! What a [`Culprits`] function gets from a `GitBackend` to find out who broke
//! a batch, on a real repository, with one test at a time and with several.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use yonk_core::failure::{Report, Stage};
use yonk_core::queue::blame::{Culprits, FailedBatch};
use yonk_core::queue::engine::{
    Blamed, Build, Entry, MainWatch, Options, Progress, State, Step, Touch,
};
use yonk_core::queue::git::{Git, GitBackend};
use yonk_core::queue::size::Sizes;
use yonk_core::queue::slots::Slots;
use yonk_core::queue::train::{Train, Turn};
use yonk_core::queue::{Error, Result};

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

/// A repository whose queue holds PRs 1 to 3, each adding `<pr>.txt`.
fn repo(tag: &str) -> (TempDir, State) {
    let dir = TempDir::new(tag);
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let mut state = State::default();
    for pr in 1..=3 {
        git(&dir, &["checkout", "-q", "--detach", "main"]);
        let path = format!("{pr}.txt");
        std::fs::write(dir.join(&path), "x\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", &path]);
        state.enqueue(Entry {
            pr,
            head: git(&dir, &["rev-parse", "HEAD"]).trim().to_string(),
            touches: vec![Touch { path, entity: None }],
        });
    }
    (dir, state)
}

/// Everything the queue did, with at most `parallel` tests at once.
fn run(
    dir: &Path,
    state: &mut State,
    test_cmd: &str,
    parallel: usize,
    timeout: Option<Duration>,
    culprits: Culprits,
) -> Vec<String> {
    let repo = Git {
        repo: dir.to_path_buf(),
    };
    let mut backend = GitBackend {
        git: &repo,
        remote: None,
        main: "main".into(),
        test_cmd: test_cmd.into(),
        yonk: PathBuf::from("/nonexistent/yonk"),
        strict_check: None,
        slots: Slots::new(parallel).blame_with(culprits),
    };
    let (mut train, mut watch) = (Train::new(), MainWatch::default());
    let sizes = Sizes {
        batch: 3,
        train: parallel,
    };
    let options = Options {
        retries: 0,
        test_timeout: timeout,
    };
    let mut seen = Vec::new();
    for _ in 0..50 {
        let turn = train.advance(state, &mut backend, sizes, &options, &mut watch);
        let Turn::Progress(Progress::Done(outcome), report) = turn.unwrap() else {
            continue;
        };
        seen.push(match outcome.step {
            Step::Idle => return seen,
            Step::Landed { prs, .. } => {
                format!("land {:?}", prs.iter().map(|p| p.0).collect::<Vec<_>>())
            }
            Step::Ejected { pr, reason, .. } => {
                let tests = report.as_ref().map_or(&[][..], Report::tests);
                let tests: Vec<&str> = tests.iter().map(|t| t.name()).collect();
                format!("eject {pr}: {reason} {tests:?}")
            }
            Step::Split { left, right, .. } => format!("split {left:?} {right:?}"),
            Step::MainMoved => "moved".into(),
        });
    }
    panic!("never idle: {seen:?}");
}

/// Merges each PR alone, and looks for `2.txt` in a worktree of that.
fn look(failed: &FailedBatch<'_>) -> Result<Vec<Blamed>> {
    let log = failed.log().ok_or_else(|| Error::other("no log"))?;
    assert_eq!(log, "first line\nred\nlast line\n");
    assert!(!failed.timed_out);
    assert!(failed.took > Duration::ZERO && failed.took < Duration::from_secs(60));
    assert_eq!(failed.batch.len(), 3);
    assert!(failed.repo().join(".git").is_dir());
    let mut blamed = Vec::new();
    for &entry in failed.batch {
        let Build::Merged(alone) = failed.merge(failed.base, &[entry])? else {
            panic!("#{} conflicts", entry.pr);
        };
        assert_ne!(alone, failed.candidate);
        let tree = failed.worktree(&alone)?;
        let mut command = Command::new("test");
        command.args(["!", "-e", "2.txt"]).current_dir(tree.dir());
        let status = failed.run(&mut command, failed.timeout)?;
        if !status.expect("no time limit").success() {
            let mut report = Report::new(Stage::Tests);
            report.add_test("no_two", "2.txt is there");
            blamed.push(Blamed {
                pr: entry.pr,
                reason: "no_two failed".into(),
                report,
            });
        }
    }
    Ok(blamed)
}

const TEST: &str = r#"echo first line; [ ! -e 2.txt ] && exit 0
printf '\033[31mred\033[0m\n'; echo last line >&2; exit 1"#;

#[test]
fn the_culprit_is_found_in_worktrees_and_the_rest_lands() {
    for parallel in [1, 2] {
        let (dir, mut state) = repo("queue-blame");
        let seen = run(&dir, &mut state, TEST, parallel, None, Box::new(look));
        assert_eq!(
            seen,
            [
                "split [1, 3] [2]",
                r#"eject 2: no_two failed ["no_two"]"#,
                "land [1, 3]"
            ]
        );
        let files = git(&dir, &["ls-tree", "--name-only", "main"]);
        assert_eq!(files, "1.txt\n3.txt\n");
        assert_eq!(git(&dir, &["worktree", "list"]).lines().count(), 1);
    }
}

#[test]
fn a_time_limit_is_told_and_holds_for_what_is_run() {
    for parallel in [1, 2] {
        let (dir, mut state) = repo("queue-blame-timeout");
        let hangs = |failed: &FailedBatch<'_>| {
            assert!(failed.timed_out);
            assert!(failed.took >= Duration::from_secs(2));
            assert_eq!(failed.log().as_deref(), Some("started\n"));
            let mut command = Command::new("sleep");
            let status = failed.run(command.arg("60"), failed.timeout)?;
            assert_eq!(status, None);
            Err(Error::other("can't tell"))
        };
        let test = "echo started; [ ! -e 2.txt ] || sleep 60";
        let limit = Some(Duration::from_secs(2));
        let seen = run(&dir, &mut state, test, parallel, limit, Box::new(hangs));
        assert_eq!(seen[0], "split [1] [2, 3]");
        assert!(
            seen.contains(&"land [1]".to_string()) && seen.contains(&"land [3]".to_string()),
            "{seen:?}"
        );
    }
}

/// The commands of a [`FailedBatch`] side by side: each waits for the other,
/// and the one that is dropped dies with all it started.
#[test]
fn what_is_started_runs_side_by_side_until_it_is_dropped() {
    let (dir, mut state) = repo("queue-blame-start");
    let notes = TempDir::new("queue-blame-start-notes");
    let at = notes.to_path_buf();
    let side_by_side = move |failed: &FailedBatch<'_>| {
        assert_eq!(failed.at_once(), 2);
        let sh = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]).current_dir(&at);
            failed.start(&mut command)
        };
        let wait = |file: &str| {
            let start = std::time::Instant::now();
            while !at.join(file).exists() {
                assert!(start.elapsed() < Duration::from_secs(30), "no {file}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let mut both = [
            sh("touch a; while [ ! -e b ]; do sleep 0.01; done")?,
            sh("touch b; while [ ! -e a ]; do sleep 0.01; done; exit 3")?,
        ];
        let codes = both.each_mut().map(|command| loop {
            if let Some(status) = command.ended().unwrap() {
                break status.code();
            }
            std::thread::sleep(Duration::from_millis(10));
        });
        assert_eq!(codes, [Some(0), Some(3)]);

        let mut hangs = sh("sleep 60 & echo $$ > pid; mv pid group; wait")?;
        wait("group");
        assert_eq!(hangs.ended()?, None);
        drop(hangs);
        let group = std::fs::read_to_string(at.join("group")).unwrap();
        let alive = || {
            let mut kill = Command::new("sh");
            kill.args(["-c", r#"kill -s 0 -- "-$1" 2>/dev/null"#, "sh"]);
            kill.arg(group.trim()).status().unwrap().success()
        };
        // Killed already, but its `sleep` counts until init has waited for it.
        let start = std::time::Instant::now();
        while alive() {
            assert!(start.elapsed() < Duration::from_secs(30), "{group} runs");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::write(at.join("done"), "").unwrap();
        Ok(Vec::new())
    };
    let seen = run(&dir, &mut state, TEST, 2, None, Box::new(side_by_side));
    assert!(seen[0].starts_with("split"), "{seen:?}");
    // No assertion above failed unseen: an error only splits the batch.
    assert!(notes.join("done").exists());
}
