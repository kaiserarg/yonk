//! YonkBench mock run in CI (bead yonk-16b): runs the YonkBench harness's
//! Python test suite against the built `yonk` binary, with no model API keys
//! and no network. The suite includes the full mock run of every shipped task
//! pair (20+) in both modes, checked against each pair's expected outcome, so
//! a merge regression shows up here as a changed YonkBench row.
//!
//! Needs `python3`, `git`, `node` and `go` on PATH (all on GitHub's Linux
//! runners); the pairs' checks use them.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

#[test]
fn yonkbench_suite_and_mock_run_pass_offline_without_api_keys() {
    let root = repo_root();
    let out = Command::new("python3")
        .args(["-m", "unittest", "discover", "-s", "bench/yonkbench", "-q"])
        .current_dir(&root)
        .env("YONK_BIN", env!("CARGO_BIN_EXE_yonk"))
        .env("YONKBENCH_REQUIRE_YONK", "1")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        // The mock agent must be chosen because no key is set, never because a
        // test forced it: drop any key the developer happens to have exported.
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("python3 is installed");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "YonkBench suite failed:\n{stderr}\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    // The yonk-mode tests and the mock run must have run, not been skipped.
    assert!(!stderr.contains("skipped"), "tests were skipped:\n{stderr}");
}
