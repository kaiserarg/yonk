//! This repository dogfoods the conflict forecast (bead yonk-jpwa): its own
//! `.github/workflows/yonk-check.yml` runs `./action` with the forecast on,
//! and grants `pull-requests: write` to that job only, so no other job (and
//! no future one added to the file) can write.

#[path = "../src/test_support.rs"]
mod test_support;

fn workflow() -> String {
    let path = test_support::manifest_dir().join("../../.github/workflows/yonk-check.yml");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// The lines of the block that starts with the line `header` (exactly,
/// indentation included), up to the next line indented no deeper than it.
/// Comment and blank lines are dropped.
fn block<'a>(text: &'a str, header: &str) -> Vec<&'a str> {
    let indent = header.len() - header.trim_start().len();
    let mut lines = text.lines();
    assert!(
        lines.by_ref().any(|l| l == header),
        "no `{header}` line in yonk-check.yml"
    );
    lines
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .take_while(|l| l.len() - l.trim_start().len() > indent)
        .collect()
}

fn trimmed(lines: Vec<&str>) -> Vec<&str> {
    lines.into_iter().map(str::trim).collect()
}

#[test]
fn only_the_check_job_may_write_and_only_pr_comments() {
    let wf = workflow();
    // The workflow default stays read-only.
    assert_eq!(trimmed(block(&wf, "permissions:")), ["contents: read"]);
    // The check job: exactly read contents, write PR comments.
    let job = block(&wf, "  check:");
    let job_text = job.join("\n");
    let perms = trimmed(block(&job_text, "    permissions:"));
    assert_eq!(perms, ["contents: read", "pull-requests: write"]);
    // No other `permissions:` block anywhere, and no write-all shortcut.
    assert_eq!(wf.matches("permissions:").count(), 2, "{wf}");
    assert!(!wf.contains("write-all"), "{wf}");
    assert_eq!(wf.matches(": write").count(), 1, "{wf}");
    // Plain `pull_request`, never `pull_request_target`: a fork's PR runs
    // with a read-only token, and the forecast then only logs.
    assert!(!wf.contains("pull_request_target"), "{wf}");
}

#[test]
fn check_job_runs_the_action_with_the_forecast_on() {
    let wf = workflow();
    let job = block(&wf, "  check:").join("\n");
    assert!(job.contains("- uses: ./action"), "{job}");
    let with = trimmed(block(&job, "        with:"));
    // The first `with:` belongs to checkout: the forecast needs history.
    assert_eq!(with, ["fetch-depth: 0"]);
    let action = &job[job.find("- uses: ./action").unwrap()..];
    assert!(
        action.contains("yonk-path: target/release/yonk"),
        "{action}"
    );
    assert!(action.contains("conflict-comment: true"), "{action}");
    // The action's default token is the job's, which the job grants above.
    let action_yml =
        std::fs::read_to_string(test_support::manifest_dir().join("../../action/action.yml"))
            .unwrap();
    assert!(
        action_yml.contains("default: ${{ github.token }}"),
        "action.yml's github-token input defaults to the job token"
    );
    assert!(
        action_yml.contains("name: Conflict forecast"),
        "{action_yml}"
    );
}

#[test]
fn block_reader_table() {
    let text = "a:\n  b: 1\n  # c\n\n  d: 2\ne:\n  f: 3\n";
    let cases: &[(&str, &[&str])] = &[("a:", &["  b: 1", "  d: 2"]), ("e:", &["  f: 3"])];
    for (header, want) in cases {
        assert_eq!(block(text, header), *want, "{header}");
    }
}
