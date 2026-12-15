//! yonk-9dc4: CI must run the npm wrapper's tests on Node 18 (the minimum
//! npm/README.md promises) and on Windows and macOS, not only on Linux with
//! the newest Node. Guards the matrix in `.github/workflows/npm.yml`.

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn npm_workflow_runs_on_node_18_windows_and_macos() {
    let wf = read(".github/workflows/npm.yml");
    for needle in [
        "- { os: ubuntu-latest, node: \"18\" }",
        "- { os: ubuntu-latest, node: \"22\" }",
        "- { os: windows-latest, node: \"22\" }",
        "- { os: macos-latest, node: \"22\" }",
        "runs-on: ${{ matrix.os }}",
        "node-version: ${{ matrix.node }}",
        "fail-fast: false",
        // bash expands the glob on Windows too; Node 18's --test can't.
        "shell: bash",
        "run: node --test npm/test/*.test.mjs",
        "branches: [main]",
    ] {
        assert!(wf.contains(needle), "npm.yml lacks `{needle}`");
    }
}

#[test]
fn npm_readme_minimum_matches_the_ci_matrix() {
    let readme = read("npm/README.md");
    assert!(
        readme.contains("(Node 18+)"),
        "npm/README.md no longer says Node 18+; update the npm.yml matrix to the new minimum"
    );
}
