//! `yonk merge` on a lockfile that is left with conflict markers suggests
//! `yonk lock fix` on stderr (bead yonk-1wbu); clean lockfile merges and
//! conflicts in other files print no such hint.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "yonk-merge-lock-hint-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn lock(version: &str, extra: &str) -> String {
    format!(
        "version = 3\n\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n\n\
         [[package]]\nname = \"serde\"\nversion = \"{version}\"\n{extra}"
    )
}

/// Runs the driver as git does (`%O %A %B %P`) inside a non-git temp dir.
fn merge(name: &str, path: &str, base: &str, ours: &str, theirs: &str) -> (Output, String) {
    let dir = tmpdir(name);
    let write = |f: &str, text: &str| {
        let p = dir.join(f);
        std::fs::write(&p, text).unwrap();
        p
    };
    let (b, o, t) = (
        write("base", base),
        write("ours", ours),
        write("theirs", theirs),
    );
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .env("YONK_STATS", "0")
        .current_dir(&dir)
        .args(["merge", "--conflict-style", "merge"])
        .args([&b, &o, &t])
        .arg(path)
        .output()
        .expect("yonk runs");
    let merged = std::fs::read_to_string(Path::new(&o)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (out, merged)
}

#[test]
fn conflicted_lockfile_suggests_yonk_lock_fix() {
    let (out, merged) = merge(
        "conflict",
        "app/Cargo.lock",
        &lock("1.0.0", ""),
        &lock("1.0.1", ""),
        &lock("1.0.2", ""),
    );
    assert_eq!(out.status.code(), Some(1), "a conflict exits 1");
    assert!(merged.contains("<<<<<<<"), "markers kept: {merged}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("app/Cargo.lock: lockfile conflict")
            && err.contains("`yonk lock fix app/Cargo.lock`"),
        "stderr: {err}"
    );
}

#[test]
fn clean_lockfile_merge_prints_no_hint() {
    let base = lock("1.0.0", "");
    let theirs = lock(
        "1.0.0",
        "\n[[package]]\nname = \"zz\"\nversion = \"2.0.0\"\n",
    );
    let (out, _) = merge(
        "clean",
        "Cargo.lock",
        &base,
        &base.replace("0.1.0", "0.2.0"),
        &theirs,
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("yonk lock fix"), "stderr: {err}");
}

#[test]
fn conflict_in_other_file_prints_no_hint() {
    let (out, _) = merge("other", "notes.txt", "a\nb\nc\n", "a\nx\nc\n", "a\ny\nc\n");
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("yonk lock fix"), "stderr: {err}");
}
