//! yonk-uo6y: CI must build the napi-rs addon (crates/yonk-node) and run its
//! Node tests, which the default workspace build never does (the `napi`
//! feature is off there). Guards `.github/workflows/node-binding.yml` so it
//! keeps installing Node, building the addon and the CLI, running both node
//! test files against them, failing on skips, and triggering on changes there
//! and on swarm branches (which get no pull_request run).

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn node_binding_workflow_runs_the_addon_tests() {
    let wf = read(".github/workflows/node-binding.yml");
    for needle in [
        "branches: [main, \"agent/**\"]",
        "\"crates/yonk-node/**\"",
        "\"crates/yonk-core/**\"",
        "\".github/workflows/node-binding.yml\"",
        "uses: actions/setup-node@",
        "node-version: \"22\"",
        "cargo build --locked -p yonk-node --features napi",
        "cargo build --locked -p yonk",
        "YONK_NODE_ADDON: ${{ github.workspace }}/target/debug/libyonk_node.so",
        "YONK_BIN: ${{ github.workspace }}/target/debug/yonk",
        "crates/yonk-node/test/merge.test.mjs",
        "npm/test/yonk-node.test.mjs",
        "--test-reporter=tap",
        "grep -q '^# skipped 0$'",
    ] {
        assert!(wf.contains(needle), "node-binding.yml lacks `{needle}`");
    }
    assert!(!wf.contains('\t'), "node-binding.yml must not contain tabs");
}

#[test]
fn node_tests_still_honour_the_env_the_workflow_sets() {
    let merge = read("crates/yonk-node/test/merge.test.mjs");
    for var in ["YONK_NODE_ADDON", "YONK_BIN"] {
        assert!(merge.contains(var), "merge.test.mjs no longer reads {var}");
    }
    let npm = read("npm/test/yonk-node.test.mjs");
    assert!(
        npm.contains("process.env.YONK_NODE_ADDON"),
        "npm/test/yonk-node.test.mjs no longer reads YONK_NODE_ADDON"
    );
}

#[test]
fn napi_feature_still_exists() {
    let cargo = read("crates/yonk-node/Cargo.toml");
    assert!(
        cargo.contains("napi = [\"dep:napi\""),
        "crates/yonk-node lost its `napi` feature the workflow builds with"
    );
}
