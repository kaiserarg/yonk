//! Bead yonk-xb7k: a JSON config key both sides changed differently, where
//! git's line merge is clean, merges as git does (exit 0, git's text) and
//! the driver names the key on stderr; a merge without a clash says nothing.
//! Where git's text would hold the key twice it is a conflict (yonk-b5aq3).

use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(tag: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!(
        "yonk-config-clash-{tag}-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// Runs `yonk merge` on the three versions of `tsconfig.json`: its exit
/// code, merged text and stderr.
fn merge(dir: &Path, [b, o, t]: [&str; 3]) -> (i32, String, String) {
    for (name, text) in [("base", b), ("ours", o), ("theirs", t)] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let out_file = dir.join("out");
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(dir)
        .env("YONK_STATS", "0")
        .env_remove("YONK_PROVENANCE")
        .args(["merge", "base", "ours", "theirs", "tsconfig.json", "-o"])
        .arg(&out_file)
        .output()
        .expect("yonk runs");
    (
        out.status.code().unwrap_or(-1),
        std::fs::read_to_string(&out_file).unwrap(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn json_config_clash_git_merges_cleanly_is_warned() {
    let dir = temp_dir("warn");
    // Ours moves and edits `x`, theirs deletes it.
    let base = "{\n  \"x\": 1,\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n";
    let ours = "{\n  \"a\": 1,\n  \"m\": 1,\n  \"x\": 2,\n  \"z\": 1\n}\n";
    let theirs = "{\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n";
    let (code, text, stderr) = merge(&dir.0, [base, ours, theirs]);
    assert_eq!(code, 0, "{stderr}");
    // Git's line merge: ours' one copy.
    assert_eq!(text, ours);
    assert!(
        stderr.contains("tsconfig.json: merged cleanly, as git does, but both sides changed `x`"),
        "{stderr}"
    );

    // Both sides add `x`, and git's line merge holds it twice: a conflict.
    let base = "{\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n";
    let ours = "{\n  \"x\": 1,\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n";
    let theirs = "{\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1,\n  \"x\": 2\n}\n";
    let (code, text, stderr) = merge(&dir.0, [base, ours, theirs]);
    assert_eq!(code, 1, "{stderr}");
    assert!(text.contains("holds JSON key `x` twice"), "{text}");
    assert!(!stderr.contains("merged cleanly"), "{stderr}");

    // Parallel additions of different keys: clean, no warning.
    let theirs = theirs.replace("\"x\": 2", "\"y\": 2");
    let (code, _, stderr) = merge(&dir.0, [base, ours, &theirs]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("both sides changed"), "{stderr}");
}
