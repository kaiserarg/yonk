//! End-to-end benchmark smoke run in CI (bead yonk-slg.68): runs
//! `bench/e2e`'s Python tests against the built `yonk` binary. They include
//! an offline run of the whole benchmark (merge, resolve, build, fix) on a
//! small local repository with one merge git conflicts on and one git merges
//! cleanly into a broken build that Yonk catches, so a regression in either
//! shows up here. Needs `python3` and `git` on PATH.

#[path = "../src/test_support.rs"]
mod test_support;
#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::enospc;

use std::process::Command;

#[test]
fn e2e_bench_suite_and_smoke_run_pass_offline() {
    let root = test_support::manifest_dir().join("../..");
    // A snapshot, not cargo's binary: a relink mid-run would flake the
    // merge driver (support/yonk_snapshot.rs).
    let bin = std::env::temp_dir().join(format!("yonk-bench-e2e-smoke-{}", std::process::id()));
    let yonk = yonk_snapshot::YonkSnapshot::new(&bin);
    let out = enospc::output_ok(
        Command::new("python3")
            .args(["-m", "unittest", "discover", "-s", "bench/e2e", "-q"])
            .current_dir(&root)
            .env("YONK_BIN", yonk.path())
            .env("YONK_E2E_REQUIRE_YONK", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output(),
        "running the bench/e2e suite",
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "bench/e2e suite failed:\n{stderr}\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(!stderr.contains("skipped"), "tests were skipped:\n{stderr}");
}
