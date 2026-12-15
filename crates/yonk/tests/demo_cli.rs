//! `yonk demo` end to end: the real binary, real git merges in a temp repo.

use std::path::PathBuf;
use std::process::Command;

/// A fresh directory used as TMPDIR, so the test can check the demo cleans up.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let p = std::env::temp_dir().join(format!("yonk-demo-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Scratch(p)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn demo(tmp: &Scratch, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("demo")
        .args(args)
        .env("TMPDIR", &tmp.0)
        .env("TMP", &tmp.0)
        .env("TEMP", &tmp.0)
        .output()
        .expect("run yonk demo")
}

#[test]
fn demo_reports_git_conflicts_and_a_clean_yonk_run() {
    let tmp = Scratch::new("counts");
    let out = demo(&tmp, &["--no-color"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "yonk demo failed:\n{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !stdout.contains('\x1b'),
        "--no-color printed escapes:\n{stdout}"
    );
    let lines: Vec<&str> = stdout.lines().collect();
    let tail = &lines[lines.len() - 3..];
    assert_eq!(
        tail,
        [
            "Result",
            "  git:  3 conflicts (3 of 8 merges stopped), 1 semantic break merged silently",
            "  yonk: 0 conflicts (0 of 8 merges stopped), 1 semantic break flagged",
        ],
        "{stdout}"
    );
    // One row per agent, and the flagged break names the renamed function.
    for i in 1..=8 {
        assert!(stdout.contains(&format!("  agent-{i} ")), "{stdout}");
    }
    assert!(
        stdout.contains("broken-reference") && stdout.contains("formatPrice"),
        "{stdout}"
    );
    // The throwaway repositories are gone.
    let left: Vec<_> = std::fs::read_dir(&tmp.0).unwrap().flatten().collect();
    assert!(left.is_empty(), "demo left files behind: {left:?}");
}

#[test]
fn demo_rejects_a_bad_speed_without_panicking() {
    let tmp = Scratch::new("speed");
    for bad in ["0", "-1", "fast"] {
        let out = demo(&tmp, &["--no-color", &format!("--speed={bad}")]);
        assert_eq!(out.status.code(), Some(2), "--speed {bad}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("--speed"), "{err}");
        assert!(!err.contains("panicked"), "{err}");
    }
}
