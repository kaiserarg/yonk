//! yonk-gsw: the YonkBench harness self-tests (bench/yonkbench) must run in
//! swarm/verify.sh and in CI. Guards `.github/workflows/yonkbench.yml` so it
//! keeps building yonk, installing the task toolchains, running the tests,
//! failing on skips and triggering on swarm branches (which get no
//! pull_request run), and guards the verify.sh line.

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn yonkbench_workflow_runs_the_self_tests() {
    let wf = read(".github/workflows/yonkbench.yml");
    for needle in [
        "name: yonkbench",
        "branches: [main, \"agent/**\"]",
        "\"bench/yonkbench/**\"",
        "\"crates/**\"",
        "\".github/workflows/yonkbench.yml\"",
        "cargo build --locked -p yonk",
        "YONK_BIN: ${{ github.workspace }}/target/debug/yonk",
        "uses: actions/setup-go@",
        "uses: actions/setup-node@",
        "node-version: \"22\"",
        "python3 -m unittest discover -s bench/yonkbench",
        "grep -q \"skipped\"",
    ] {
        assert!(wf.contains(needle), "yonkbench.yml lacks `{needle}`");
    }
    assert!(
        !wf.contains('\t'),
        "yonkbench.yml must not contain tabs (invalid YAML indentation)"
    );
}

#[test]
fn verify_sh_runs_the_yonkbench_self_tests_after_cargo_test() {
    if !test_support::manifest_dir().join("../../swarm").exists() {
        return; // the public export has no swarm/ (swarm/export/exclude.txt)
    }
    let v = read("swarm/verify.sh");
    let test = v
        .find("cargo test --workspace")
        .expect("verify.sh runs cargo test");
    let bench = v
        .find("python3 -m unittest discover -s bench/yonkbench")
        .expect("verify.sh must run the yonkbench self-tests");
    // The yonk-mode tests use the debug binary cargo test builds.
    assert!(bench > test, "yonkbench must run after cargo test");
    assert!(
        bench < v.find("verify: OK").expect("verify: OK line"),
        "yonkbench must run before `verify: OK`"
    );
}

#[test]
fn verify_sh_runs_the_bench_smoke_self_tests() {
    if !test_support::manifest_dir().join("../../swarm").exists() {
        return; // the public export has no swarm/ (swarm/export/exclude.txt)
    }
    let v = read("swarm/verify.sh");
    let smoke = v
        .find("python3 -m unittest discover -s bench/smoke")
        .expect("verify.sh must run the bench/smoke self-tests");
    assert!(
        smoke < v.find("verify: OK").expect("verify: OK line"),
        "bench/smoke must run before `verify: OK`"
    );
}

#[test]
fn ci_swarm_job_runs_the_swarm_self_tests() {
    if !test_support::manifest_dir().join("../../swarm").exists() {
        return; // the public export has no swarm/ (swarm/export/exclude.txt)
    }
    let ci = read(".github/workflows/ci.yml");
    let job = ci.find("  swarm:\n").expect("ci.yml has a swarm job");
    let next = ci[job + 1..]
        .find("\n  opencode-plugin:")
        .map_or(ci.len(), |i| job + 1 + i);
    assert!(
        ci[job..next].contains("python -m unittest discover -s swarm/tests"),
        "ci.yml's swarm job must run swarm/tests"
    );
}
