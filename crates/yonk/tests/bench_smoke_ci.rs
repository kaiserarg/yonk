//! yonk-mau7: the bench smoke (bench/smoke/run.sh) must run in CI, nightly
//! and on merge-engine changes. It clones pinned repos, so it lives in its own
//! scheduled, path-filtered workflow instead of the per-PR ci.yml. Guards
//! `.github/workflows/bench-smoke.yml` so it keeps that schedule and those
//! triggers (main only since the runner-budget change), runs
//! check.py's unit tests and run.sh against a release build, and caches the
//! clones.

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn bench_smoke_workflow_runs_run_sh() {
    let wf = read(".github/workflows/bench-smoke.yml");
    for needle in [
        "schedule:",
        "- cron: ",
        "workflow_dispatch:",
        "branches: [main]",
        "\"crates/yonk-core/**\"",
        "\"crates/yonk/src/bench/**\"",
        "\"bench/smoke/**\"",
        "\".github/workflows/bench-smoke.yml\"",
        "python3 -m unittest discover -s bench/smoke",
        "cargo build --release --locked -p yonk",
        "YONK: ${{ github.workspace }}/target/release/yonk",
        "YONK_SMOKE_CACHE: ${{ runner.temp }}/yonk-bench-smoke",
        "uses: actions/cache@",
        "hashFiles('bench/smoke/thresholds.toml')",
        "run: bash bench/smoke/run.sh",
    ] {
        assert!(wf.contains(needle), "bench-smoke.yml lacks `{needle}`");
    }
    assert!(!wf.contains('\t'), "bench-smoke.yml must not contain tabs");
}

#[test]
fn per_pr_ci_does_not_clone_the_smoke_repos() {
    // The smoke needs network clones; it must stay out of ci.yml, which gates
    // every PR.
    let ci = read(".github/workflows/ci.yml");
    assert!(
        !ci.contains("bench/smoke/run.sh"),
        "bench/smoke/run.sh belongs in bench-smoke.yml, not ci.yml"
    );
}

#[test]
fn run_sh_honours_the_env_the_workflow_sets() {
    let run = read("bench/smoke/run.sh");
    for var in ["${YONK:-}", "YONK_SMOKE_CACHE"] {
        assert!(
            run.contains(var),
            "bench/smoke/run.sh no longer reads {var}"
        );
    }
}
