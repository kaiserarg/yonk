//! yonk-gsw: the YonkBench harness self-tests (bench/yonkbench) must run in
//! scripts/verify.sh and in CI. Guards `.github/workflows/yonkbench.yml` so it
//! keeps building yonk, installing the task toolchains, running the tests,
//! failing on skips and triggering on main, and guards that scripts/verify.sh runs them.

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
        "branches: [main]",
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
fn verify_sh_runs_the_yonkbench_self_tests_inside_cargo_test() {
    // They take minutes, so the gate runs them once: yonkbench_mock.rs, part
    // of `cargo test --workspace`, runs the whole suite on the built binary.
    assert!(
        read("crates/yonk/tests/yonkbench_mock.rs")
            .contains(r#""unittest", "discover", "-s", "bench/yonkbench""#),
        "yonkbench_mock.rs must run the bench/yonkbench suite"
    );
    let v = read("scripts/verify.sh");
    let test = v
        .find("cargo test --workspace")
        .expect("verify.sh runs cargo test on every crate");
    assert!(
        test < v.find("verify: OK").expect("verify: OK line"),
        "cargo test must run before `verify: OK`"
    );
}

#[test]
fn verify_sh_runs_the_bench_smoke_self_tests() {
    let v = read("scripts/verify.sh");
    let smoke = v
        .find("python3 -m unittest discover -s bench/smoke")
        .expect("verify.sh must run the bench/smoke self-tests");
    assert!(
        smoke < v.find("verify: OK").expect("verify: OK line"),
        "bench/smoke must run before `verify: OK`"
    );
}
