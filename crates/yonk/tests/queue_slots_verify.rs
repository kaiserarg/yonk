//! Two `yonk verify` runs at once, as a parallel merge queue starts them: in
//! two worktrees of one repository, which share the records under `.git`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use yonk_core::queue::engine::{Backend, Entry, Verdict};
use yonk_core::queue::git::{sh_quote, Git, GitBackend};
use yonk_core::queue::slots::Slots;

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn commit(dir: &Path, file: &str, text: &str) -> String {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

#[test]
fn two_verify_runs_at_once_pass_and_leave_whole_records() {
    let tmp = TempDir::new("queue-slots-verify");
    let dir: PathBuf = tmp.join("repo");
    for sub in ["app", "tests"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("app/__init__.py"), "").unwrap();
    for name in ["one", "two"] {
        std::fs::write(
            dir.join(format!("app/{name}.py")),
            "def f():\n    return 1\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(format!("tests/test_{name}.py")),
            format!("from app.{name} import f\n\n\ndef test_{name}():\n    assert f()\n"),
        )
        .unwrap();
    }
    let base = commit(&dir, ".gitignore", "__pycache__/\n");
    let one = commit(&dir, "app/one.py", "def f():\n    return 2\n");
    git(&dir, &["checkout", "-q", "--detach", &base]);
    let two = commit(&dir, "app/two.py", "def f():\n    return 3\n");

    // A fake pytest that waits until both runs are in it.
    let bin = tmp.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let shim = bin.join("pytest");
    let script = format!(
        r#"#!/bin/sh
out={}
echo "$*" > "$out/ran-$YONK_QUEUE_SLOT"
for i in $(seq 300); do
  [ -f "$out/ran-0" ] && [ -f "$out/ran-1" ] && exit 0
  sleep 0.1
done
exit 1
"#,
        sh_quote(&tmp.path().display().to_string())
    );
    std::fs::write(&shim, script).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();

    let yonk = PathBuf::from(env!("CARGO_BIN_EXE_yonk"));
    let repo = Git { repo: dir.clone() };
    let mut backend = GitBackend {
        git: &repo,
        remote: None,
        main: "main".into(),
        test_cmd: format!(
            "PATH={}:\"$PATH\" {} verify --base \"$YONK_QUEUE_BASE\"",
            sh_quote(&bin.display().to_string()),
            sh_quote(&yonk.display().to_string())
        ),
        yonk,
        strict_check: None,
        slots: Slots::new(2),
    };
    for (pr, head) in [(1, &one), (2, &two)] {
        let batch = Entry {
            pr,
            head: head.clone(),
            touches: Vec::new(),
        };
        backend.start_test(&base, head, &[&batch], None).unwrap();
    }
    for _ in 0..2 {
        let (_, tested) = backend.next_result().unwrap();
        let (verdict, report) = tested.unwrap();
        assert_eq!(verdict, Verdict::Pass, "{report:?}");
    }
    // Each run selected the test of its own change.
    let ran = |slot: u8| std::fs::read_to_string(tmp.join(format!("ran-{slot}"))).unwrap();
    assert_eq!(ran(0).trim(), "tests/test_one.py");
    assert_eq!(ran(1).trim(), "tests/test_two.py");
    // The records both wrote are whole.
    let records = dir.join(".git/yonk");
    for name in ["testmap-cache.json", "flaky-history.json"] {
        let text = std::fs::read_to_string(records.join(name)).unwrap();
        serde_json::from_str::<serde_json::Value>(&text).unwrap();
    }
    let left: Vec<_> = std::fs::read_dir(&records)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}
