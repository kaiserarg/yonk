//! yonk-ds05: CI must run the yonk-py pytest suite. Guards
//! `.github/workflows/python.yml` so it keeps building the extension with
//! `maturin develop`, running `pytest` in crates/yonk-py against the CLI it
//! builds, and triggering on the bindings, core and swarm branches (which get
//! no pull_request run).
//!
//! yonk-jxsw: its `wheel` job runs the full crates/yonk-py pytest suite
//! against the wheel maturin builds. Guards the trigger, that the wheel (not
//! the source tree) is what pytest imports, that the whole tests directory
//! runs (not only the release smoke test), least privilege and the pinned
//! actions.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

fn root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn python_workflow_runs_pytest_after_maturin_develop() {
    let wf = read(".github/workflows/python.yml");
    for needle in [
        "working-directory: crates/yonk-py",
        "maturin develop",
        "python -m pytest",
        "cargo build -p yonk --locked",
        "YONK_BIN: ${{ github.workspace }}/target/debug/yonk",
        "\"crates/yonk-py/**\"",
        "\"crates/yonk-core/**\"",
        "branches: [main, \"agent/**\"]",
        // The oldest Python setup-python offers on ubuntu-latest (Ubuntu
        // 26.04 has no 3.9). Quoted, so YAML doesn't read it as 3.1.
        "python: [\"3.10\",",
    ] {
        assert!(wf.contains(needle), "python.yml lacks `{needle}`");
    }
    // Python 3.9 has no build for ubuntu-latest (26.04): a 3.9 leg fails at setup.
    assert!(
        !wf.contains("\"3.9\""),
        "python.yml must not ask setup-python for 3.9 on ubuntu-latest"
    );
    // maturin develop must come before pytest.
    let build = wf.find("maturin develop").unwrap();
    let test = wf.find("python -m pytest").unwrap();
    assert!(
        build < test,
        "python.yml must run maturin develop before pytest"
    );
}

#[test]
fn python_tests_exist_for_the_workflow_to_run() {
    let tests = read("crates/yonk-py/tests/test_merge.py");
    assert!(
        tests.contains("def test_"),
        "crates/yonk-py/tests has no pytest tests"
    );
    let pyproject = read("crates/yonk-py/pyproject.toml");
    assert!(
        pyproject.contains("build-backend = \"maturin\""),
        "crates/yonk-py must stay a maturin project"
    );
}

const WF: &str = ".github/workflows/python.yml";

/// The part of the workflow before `jobs:`.
fn header(wf: &str) -> &str {
    &wf[..wf.find("\njobs:\n").expect("jobs:")]
}

/// The `paths:` list right after `trigger:` (e.g. `  pull_request:`).
fn paths<'a>(head: &'a str, trigger: &str) -> Vec<&'a str> {
    let at = head
        .find(&format!("\n{trigger}\n"))
        .unwrap_or_else(|| panic!("no {trigger:?} trigger:\n{head}"));
    let block = &head[at + trigger.len() + 2..];
    let list = &block[block.find("    paths:\n").expect("paths:") + 11..];
    list.lines()
        .take_while(|l| l.starts_with("      - "))
        .map(|l| l.trim_start_matches("      - ").trim_matches('"'))
        .collect()
}

#[test]
fn runs_on_prs_and_agent_branches_that_touch_the_bindings() {
    let wf = read(WF);
    let head = header(&wf);
    for trigger in ["  pull_request:", "  push:"] {
        let p = paths(head, trigger);
        assert!(
            p.contains(&"crates/yonk-py/**"),
            "{trigger} must fire on crates/yonk-py changes: {p:?}"
        );
        assert!(
            p.contains(&".github/workflows/python.yml"),
            "{trigger} must fire when the workflow itself changes: {p:?}"
        );
    }
    // Swarm PRs are opened with GITHUB_TOKEN and start no pull_request run.
    assert!(
        head.contains("    branches: [main, \"agent/**\"]\n"),
        "push must cover agent/** branches:\n{head}"
    );
    assert!(head.contains("\n  workflow_dispatch:\n"));
}

#[test]
fn least_privilege_and_pinned_actions() {
    let wf = read(WF);
    assert!(
        header(&wf).contains("\npermissions:\n  contents: read\n"),
        "python.yml must be read-only"
    );
    assert!(
        !wf.contains("id-token"),
        "no OIDC token: nothing is published"
    );
    assert!(!wf.contains("secrets."), "the tests need no secret");
    for action in [
        "actions/checkout@11bd71901bbe5b1630ceea73d27597364c9af683",
        "actions/setup-python@a26af69be951a213d495a4c3e4e4022e16d87065",
    ] {
        assert!(wf.contains(&format!("uses: {action}\n")), "pin {action}");
    }
}

#[test]
fn full_suite_runs_against_the_installed_wheel() {
    let wf = read(WF);
    // The wheel is built from the bindings crate, as pypi.yml does.
    assert!(
        wf.contains("maturin build --locked --out dist -m crates/yonk-py/Cargo.toml\n"),
        "python.yml must build the yonk-py wheel with maturin"
    );
    // Installed from dist only (never from PyPI or the source tree) into a
    // clean venv, under the name pyproject.toml publishes.
    let pyproject = read("crates/yonk-py/pyproject.toml");
    let name = pyproject
        .lines()
        .find_map(|l| l.strip_prefix("name = "))
        .expect("pyproject name")
        .trim_matches('"');
    assert!(
        wf.contains(&format!(
            "\"$RUNNER_TEMP/venv/bin/python\" -m pip install --no-index --find-links dist {name}\n"
        )),
        "python.yml must install the built {name} wheel into the venv"
    );
    // pytest runs from outside the checkout, so `import yonk` is the wheel,
    // and a step checks it.
    assert!(wf.contains("working-directory: ${{ runner.temp }}\n"));
    assert!(wf.contains("\"site-packages\" not in f"));
    // The whole tests directory, so every test_*.py is collected, not only
    // the smoke test pypi.yml runs.
    assert!(
        wf.contains(
            "\"$py\" -m pytest -v -p no:cacheprovider --rootdir \"$RUNNER_TEMP\" \"$GITHUB_WORKSPACE/crates/yonk-py/tests\"\n"
        ),
        "python.yml must run pytest on all of crates/yonk-py/tests"
    );
    // The suite compares against the CLI; the job builds it and points
    // YONK_BIN at it instead of letting the tests build it themselves.
    assert!(wf.contains("run: cargo build --locked -p yonk\n"));
    assert!(wf.contains("YONK_BIN: ${{ github.workspace }}/target/debug/yonk\n"));
}

/// The directory pytest is pointed at really holds the suite.
#[test]
fn bindings_tests_directory_holds_pytest_files() {
    let dir = root().join("crates/yonk-py/tests");
    let tests: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("test_") && n.ends_with(".py"))
        .collect();
    assert!(
        tests.iter().any(|n| n == "test_merge.py"),
        "no test_merge.py in {}: {tests:?}",
        dir.display()
    );
}
