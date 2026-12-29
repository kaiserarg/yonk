//! The conflict-forecast GitHub Action (`integrations/github-action/`).
//!
//! Runs the Python test suite next to `forecast.py` with the `yonk` binary
//! built by this crate. It builds fixture repositories with conflicted pull
//! requests and posts the forecast comment to a fake GitHub API on 127.0.0.1
//! (never the real one): one comment, updated in place, an opt-out, and never
//! a claim that Yonk resolves a real conflict.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::Command;

fn action_dir() -> PathBuf {
    test_support::manifest_dir().join("../../integrations/github-action")
}

#[test]
fn forecast_python_suite_passes() {
    let out = Command::new("python3")
        .current_dir(action_dir())
        .args(["-m", "unittest", "-v", "test_forecast"])
        .env("YONK_BIN", env!("CARGO_BIN_EXE_yonk"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env_remove("GITHUB_TOKEN")
        .output()
        .expect("python3 is needed to test the GitHub Action");
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "forecast tests failed:\n{log}");
    // The fixture tests must really run, not be skipped for want of a binary.
    for name in [
        "test_yonk_resolves_false_conflict",
        "test_real_conflict_is_not_claimed",
        "test_posts_once_then_updates_in_place",
        "test_opt_out_makes_no_calls",
        "test_no_comment_when_yonk_cannot_help",
        // The yonk check Action (action/action.yml) runs the forecast too.
        "test_check_action_comments_on_a_conflicted_pr",
        "test_conflict_comment_false_opts_out",
        "test_never_fails_the_job",
    ] {
        let line = log
            .lines()
            .find(|l| l.starts_with(&format!("{name} ")))
            .unwrap_or_else(|| panic!("{name} did not run:\n{log}"));
        assert!(!line.contains("skipped"), "{name} was skipped:\n{log}");
    }
}

#[test]
fn action_runs_the_forecast_with_an_opt_out() {
    let action = std::fs::read_to_string(action_dir().join("action.yml")).unwrap();
    assert!(action.contains("  conflict-comment:"), "opt-out input");
    assert!(action.contains("CONFLICT_COMMENT: ${{ inputs.conflict-comment }}"));
    assert!(action.contains("--no-comment"));
    assert!(action.contains("${{ github.action_path }}/forecast.py"));
    assert!(action_dir().join("forecast.py").is_file());
}
