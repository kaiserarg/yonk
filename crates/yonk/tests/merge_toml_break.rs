//! Bead yonk-q5gr: a TOML key git's clean line merge defines twice is kept as
//! a conflict and `yonk merge` names the key on stderr.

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
        "yonk-toml-break-{tag}-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn merge(dir: &Path, [b, o, t]: [&str; 3]) -> (i32, String, String) {
    for (name, text) in [("base", b), ("ours", o), ("theirs", t)] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let out_file = dir.join("out");
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(dir)
        .env("YONK_STATS", "0")
        .env_remove("YONK_PROVENANCE")
        .args(["merge", "base", "ours", "theirs", "Cargo.toml", "-o"])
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
fn toml_break_is_named_on_stderr() {
    let dir = temp_dir("break");
    let base = "[\"a b\"]\nx = 1\ny = 1\nw = 1\n";
    let ours = "[\"a b\"]\nz.\"q r\" = 1\nx = 1\ny = 1\nw = 1\n";
    let theirs = "[\"a b\"]\nx = 1\ny = 1\nw = 1\nz.\"q r\" = 2\n";
    let (code, text, stderr) = merge(&dir.0, [base, ours, theirs]);
    assert_eq!(code, 1, "{stderr}");
    assert!(text.contains("<<<<<<<"), "{text}");
    assert!(stderr.contains("\"a b\".z.\"q r\""), "{stderr}");
    assert!(stderr.contains("duplicate-definition"), "{stderr}");
}

#[test]
fn toml_merge_without_a_break_prints_no_yonk_line() {
    let dir = temp_dir("plain");
    let (code, _, stderr) = merge(&dir.0, ["[a]\nv = 1\n", "[a]\nv = 2\n", "[a]\nv = 3\n"]);
    assert_eq!(code, 1);
    assert!(!stderr.contains("yonk merge:"), "{stderr}");
}
