//! yonk-dff.21, yonk-6942: runs the OpenCode radar plugins' Node tests
//! (`integrations/opencode/plugin/yonk-radar.test.mjs` for OpenCode 1.x and
//! `integrations/opencode/plugin-v2/yonk-radar.test.mjs` for OpenCode 2) as part of
//! `cargo test`, with `YONK_TEST_BIN` set to the built `yonk` so the
//! end-to-end case runs against the real `yonk radar`. Needs Node 22.6+ (it
//! runs the `.ts` plugin through Node's type stripping); with no such `node`
//! on PATH the test prints why and passes, unless `YONK_REQUIRE_NODE_TESTS`
//! is set (CI sets it, with Node 22 installed), which makes the skip a failure.

#[path = "../src/test_support.rs"]
mod test_support;

use std::process::Command;

/// `(major, minor)` of `node --version`, or None when node is missing.
fn node_version() -> Option<(u32, u32)> {
    let out = Command::new("node").arg("--version").output().ok()?;
    let v = String::from_utf8_lossy(&out.stdout);
    let mut parts = v.trim().trim_start_matches('v').split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// CI sets `YONK_REQUIRE_NODE_TESTS` (to anything but empty or `0`) so a
/// missing or old node fails the test instead of skipping it.
fn node_tests_required() -> bool {
    std::env::var("YONK_REQUIRE_NODE_TESTS").is_ok_and(|v| !v.is_empty() && v != "0")
}

#[test]
fn opencode_plugin_node_tests() {
    match node_version() {
        Some(v) if v >= (22, 6) => {}
        other => {
            assert!(
                !node_tests_required(),
                "YONK_REQUIRE_NODE_TESTS is set but node 22.6+ is missing, found {other:?}"
            );
            eprintln!("skipping: needs node 22.6+ for type stripping, found {other:?}");
            return;
        }
    }
    let root = test_support::manifest_dir().join("../..");
    let out = Command::new("node")
        .args([
            "--experimental-strip-types",
            "--no-warnings",
            "--test",
            // Node 23+ defaults to the `spec` reporter even off a TTY; pin TAP
            // so the check below reads the same output on every Node.
            "--test-reporter=tap",
            "integrations/opencode/plugin/yonk-radar.test.mjs",
            "integrations/opencode/plugin-v2/yonk-radar.test.mjs",
        ])
        .current_dir(&root)
        .env("YONK_TEST_BIN", env!("CARGO_BIN_EXE_yonk"))
        .env_remove("YONK_BIN")
        .env_remove("YONK_RADAR_HOOK")
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("run node");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "OpenCode plugin tests failed\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Both end-to-end cases (V1 and V2) must have run, not been skipped.
    let e2e_ran = stdout
        .lines()
        .filter(|l| {
            let l = l.trim_start();
            l.starts_with("ok ") && l.contains("- real yonk radar") && !l.contains("# SKIP")
        })
        .count();
    assert!(
        e2e_ran == 2,
        "end-to-end cases did not both run ({e2e_ran} of 2):\n{stdout}"
    );
}
