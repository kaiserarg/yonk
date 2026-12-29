//! yonk-5i3c: the agent-PR benchmark corpus tooling's unit tests
//! (bench/agent-prs/test_collect.py) must run in CI and in swarm/verify.sh.
//! Guards `.github/workflows/agent-prs.yml` so it keeps running them and keeps
//! triggering on changes there and on swarm branches (which get no
//! pull_request run), and guards the verify.sh line.

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn agent_prs_workflow_runs_the_unit_tests() {
    let wf = read(".github/workflows/agent-prs.yml");
    for needle in [
        "name: agent-prs",
        "branches: [main, \"agent/**\"]",
        "\"bench/agent-prs/**\"",
        "\".github/workflows/agent-prs.yml\"",
        "uses: actions/setup-python@",
        "python-version: \"3.12\"",
        "python3 -m unittest discover -s bench/agent-prs",
    ] {
        assert!(wf.contains(needle), "agent-prs.yml lacks `{needle}`");
    }
    assert!(!wf.contains('\t'), "agent-prs.yml must not contain tabs");
}

#[test]
fn verify_sh_runs_the_agent_prs_unit_tests() {
    if !test_support::manifest_dir().join("../../swarm").exists() {
        return; // the public export has no swarm/ (swarm/export/exclude.txt)
    }
    let v = read("swarm/verify.sh");
    let unit = v
        .find("python3 -m unittest discover -s bench/agent-prs")
        .expect("verify.sh must run the agent-prs unit tests");
    assert!(
        unit < v.find("verify: OK").expect("verify: OK line"),
        "agent-prs tests must run before `verify: OK`"
    );
}

#[test]
fn agent_prs_tests_are_discoverable() {
    // `unittest discover` only picks up files named test*.py.
    let dir = test_support::manifest_dir().join("../../bench/agent-prs");
    let found = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("test") && n.ends_with(".py")
        });
    assert!(
        found,
        "bench/agent-prs has no test*.py for unittest discover"
    );
}
