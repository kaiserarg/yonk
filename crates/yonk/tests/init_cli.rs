//! `yonk init --agent` end to end through the binary: the receipt is JSON on
//! stdout, a second run changes nothing, and the printed undo command works.

use std::path::{Path, PathBuf};
use std::process::Command;

fn yonk(dir: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("../gitconfig"))
        .output()
        .expect("run yonk");
    assert!(
        out.status.success(),
        "yonk {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("receipt is JSON")
}

#[test]
fn init_agent_receipt_rerun_and_undo() {
    let base: PathBuf = std::env::temp_dir().join(format!("yonk-init-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let repo = base.join("repo");
    std::fs::create_dir_all(repo.join(".claude")).unwrap();
    let ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(ok.success());

    let dry = yonk(&repo, &["init", "--agent", "--dry-run"]);
    assert_eq!(dry["dry_run"], true);
    assert!(!repo.join(".mcp.json").exists(), "dry run wrote a file");

    let first = yonk(&repo, &["init", "--agent"]);
    assert_eq!(first["changed"], true);
    assert_eq!(first["harnesses"][0]["name"], "claude-code");
    assert!(repo.join(".claude/hooks/yonk-radar.py").is_file());
    let second = yonk(&repo, &["init", "--agent"]);
    assert_eq!(second["changed"], false, "{second:#}");

    let undo = first["undo"].as_str().unwrap().to_owned();
    let args: Vec<&str> = undo.split_whitespace().skip(1).collect();
    assert_eq!(args[..3], ["init", "--agent", "--undo"]);
    let undone = yonk(&repo, &args);
    assert_eq!(undone["changed"], true);
    assert!(!repo.join(".mcp.json").exists());
    assert!(!repo.join(".claude/settings.json").exists());
    let _ = std::fs::remove_dir_all(&base);
}
