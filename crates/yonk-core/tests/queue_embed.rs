//! The merge queue as an embedder uses it: only `yonk-core` and git, no
//! `yonk` binary. Also pins the bytes of the state file other clones read.

use std::path::{Path, PathBuf};
use std::process::Command;

use yonk_core::queue::engine::{step, Entry, Event, State, Step, Touch};
use yonk_core::queue::git::{touches, Check, Git, GitBackend};
use yonk_core::queue::{state, Error};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

/// Written by `yonk queue` before the queue moved into yonk-core.
const STATE_V1: &str = include_str!("../src/queue/testdata/state_v1.json");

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

/// A repo with `a.txt` and `b.txt` on `main`, checked out on a scratch
/// branch so the queue can move `main` freely.
fn repo(tag: &str) -> (TempDir, Git) {
    let dir = TempDir::new(tag);
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("b.txt"), "b\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    git(&dir, &["checkout", "-q", "-b", "scratch"]);
    let repo = Git {
        repo: dir.path().to_path_buf(),
    };
    (dir, repo)
}

/// A branch off main that sets `file` to `text`; returns its head.
fn branch(dir: &Path, name: &str, file: &str, text: &str) -> String {
    git(dir, &["checkout", "-q", "-b", name, "main"]);
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", name]);
    let head = git(dir, &["rev-parse", "HEAD"]).trim().to_string();
    git(dir, &["checkout", "-q", "scratch"]);
    head
}

/// A local backend whose merge driver does not exist.
fn backend<'a>(git: &'a Git, test_cmd: &str, strict_check: Option<Check>) -> GitBackend<'a> {
    GitBackend {
        git,
        remote: None,
        main: "main".into(),
        test_cmd: test_cmd.into(),
        yonk: PathBuf::from("/nonexistent/yonk"),
        strict_check,
        slots: Default::default(),
    }
}

fn main_tip(dir: &Path) -> String {
    git(dir, &["rev-parse", "main"]).trim().to_string()
}

#[test]
fn lands_a_two_branch_batch() {
    let (dir, git_) = repo("queue-embed-land");
    let base = main_tip(&dir);
    let heads = [
        branch(&dir, "one", "a.txt", "a\none\n"),
        branch(&dir, "two", "b.txt", "b\ntwo\n"),
    ];
    let mut queue = State::default();
    for (pr, head) in (1..).zip(&heads) {
        queue.enqueue(Entry {
            pr,
            head: head.clone(),
            touches: touches(&git_, &base, head).unwrap(),
        });
    }
    state::save(&git_, None, None, &queue, "enqueue").unwrap();

    let stored = state::load(&git_, None).unwrap();
    assert_eq!(stored.state, queue);
    let mut queue = stored.state;
    // Passes only on a candidate that holds both changes.
    let mut backend = backend(&git_, "grep -q one a.txt && grep -q two b.txt", None);
    let outcome = step(&mut queue, &mut backend, 8).unwrap();
    let Step::Landed {
        prs,
        commit,
        base: on,
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    let [one, two] = heads;
    assert_eq!(prs, [(1, one), (2, two)]);
    assert_eq!(on, base);
    assert_eq!(main_tip(&dir), commit);
    assert_eq!(git(&dir, &["show", "main:a.txt"]), "a\none\n");
    assert_eq!(git(&dir, &["show", "main:b.txt"]), "b\ntwo\n");

    state::save(&git_, None, stored.commit.as_deref(), &queue, "run").unwrap();
    let after = state::load(&git_, None).unwrap().state;
    assert!(after.entries.is_empty() && after.splits.is_empty());
    let prs = vec![1, 2];
    let yonk_version = Some(yonk_core::queue::VERSION.to_string());
    let landed = Event::Landed {
        prs,
        commit,
        base,
        yonk_version,
    };
    assert_eq!(after.log, [landed]);
}

#[test]
fn state_v1_is_byte_identical() {
    let entry = |pr, head: &str, path: &str, entity: Option<&str>| Entry {
        pr,
        head: head.into(),
        touches: vec![Touch {
            path: path.into(),
            entity: entity.map(str::to_string),
        }],
    };
    let want = State {
        urgent: Vec::new(),
        titles: Default::default(),
        actors: Default::default(),
        entries: vec![
            entry(
                3,
                "9ee6e94aea13288d0bfd67c5e01a496500f50acb",
                "app.ts",
                Some("f"),
            ),
            entry(
                4,
                "ee3bf40a7ce61415de5f4303bdf70701e864f884",
                "four.txt",
                None,
            ),
        ],
        splits: vec![vec![3], vec![4]],
        log: vec![
            Event::Landed {
                prs: vec![1],
                commit: "399ad07a2be256f105d333f963426912ba28a329".into(),
                base: "807cacc1a21730345e0bb1445c56eb709f4ca98b".into(),
                yonk_version: None,
            },
            Event::Ejected {
                pr: 2,
                reason: "tests failed (exit status: 1)".into(),
            },
        ],
    };
    let read = state::from_json(STATE_V1).unwrap();
    assert_eq!(read, want);
    let text = state::to_text(&read).unwrap();
    assert_eq!(text, STATE_V1);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value, state::to_json(&read));

    let (dir, git_) = repo("queue-embed-state");
    state::save(&git_, None, None, &read, "save").unwrap();
    let blob = git(&dir, &["cat-file", "blob", "refs/yonk/queue:queue.json"]);
    assert_eq!(blob, STATE_V1);
}

#[test]
fn check_hook() {
    let (dir, git_) = repo("queue-embed-check");
    let base = main_tip(&dir);
    let head = branch(&dir, "one", "a.txt", "a\none\n");
    let mut queue = State::default();
    queue.enqueue(Entry {
        pr: 1,
        head: head.clone(),
        touches: vec![Touch::file("a.txt")],
    });

    let before = queue.clone();
    let broken: Check = Box::new(|_, _, _| Err(Error::other("check crashed")));
    let err = step(&mut queue, &mut backend(&git_, "true", Some(broken)), 8).unwrap_err();
    assert_eq!(err.to_string(), "check crashed");
    assert_eq!(queue, before);
    assert_eq!(main_tip(&dir), base);

    let args = (dir.path().to_path_buf(), base.clone(), head.clone());
    let reject: Check = Box::new(move |repo, tip, head| {
        assert_eq!((repo, tip, head), (&*args.0, &*args.1, &*args.2));
        Ok(Some("x".into()))
    });
    let outcome = step(&mut queue, &mut backend(&git_, "true", Some(reject)), 8).unwrap();
    let reason = "x".to_string();
    assert_eq!(
        outcome,
        Step::Ejected {
            pr: 1,
            head,
            reason
        }
    );
    assert!(queue.entries.is_empty());
    assert_eq!(main_tip(&dir), base);

    // No reason against it: it lands.
    let mut queue = before;
    let pass: Check = Box::new(|_, _, _| Ok(None));
    let outcome = step(&mut queue, &mut backend(&git_, "true", Some(pass)), 8).unwrap();
    assert!(matches!(outcome, Step::Landed { .. }), "{outcome:?}");
}

/// Both branches change one file, so the merge needs the driver. Without one
/// the batch must fail, never land.
#[test]
fn missing_driver_never_lands() {
    let (dir, git_) = repo("queue-embed-driver");
    let base = main_tip(&dir);
    let mut queue = State::default();
    for (pr, name) in [(1, "one"), (2, "two")] {
        queue.enqueue(Entry {
            pr,
            head: branch(&dir, name, "a.txt", &format!("a\n{name}\n")),
            touches: vec![Touch {
                path: "a.txt".into(),
                entity: Some(name.into()),
            }],
        });
    }
    let outcome = step(&mut queue, &mut backend(&git_, "true", None), 8).unwrap();
    let Step::Split { left, right, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!((left, right), (vec![1], vec![2]));
    assert_eq!(main_tip(&dir), base);
}
