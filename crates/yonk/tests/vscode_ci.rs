//! yonk-r3ot: CI must run the VS Code extension's tests. Guards
//! `.github/workflows/vscode.yml` so it keeps running `npm test` and
//! `vsce package` in `integrations/vscode`, and keeps triggering on changes
//! there and on swarm branches (which get no pull_request run).

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn vscode_workflow_runs_extension_tests() {
    let wf = read(".github/workflows/vscode.yml");
    for needle in [
        "working-directory: integrations/vscode",
        "- run: npm ci",
        "- run: npm test",
        "vsce package",
        "\"integrations/vscode/**\"",
        "branches: [main]",
        "cache-dependency-path: integrations/vscode/package-lock.json",
    ] {
        assert!(wf.contains(needle), "vscode.yml lacks `{needle}`");
    }
}

#[test]
fn vscode_npm_test_runs_the_unit_tests() {
    let pkg = read("integrations/vscode/package.json");
    assert!(
        pkg.contains("\"test\": \"tsc -p . && node --test out/test/"),
        "integrations/vscode/package.json `test` script must compile and run node --test"
    );
}
