//! Per-session cost (bead yonk-dff.29.1): what Yonk adds to every agent
//! session, per harness, measured by `yonk bench tokens` (`bench/footprint.rs`)
//! and capped at 4,000 bytes of always-loaded text. Local git only.

#[path = "../src/test_support.rs"]
mod test_support;
#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;

use std::path::Path;
use std::process::Command;

use serde_json::Value;
use test_support::TempDir;

/// The cap on what any harness loads every session, in bytes.
const CAP_BYTES: u64 = 4000;
const HARNESSES: [&str; 5] = ["claude-code", "codex", "cursor", "opencode", "grok-build"];

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git is installed");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `yonk bench tokens --json` on a two-commit TypeScript repo; returns its
/// `per_session` member.
fn per_session() -> Value {
    let dir = TempDir::new("footprint");
    git(&dir, &["init", "-q", "-b", "main"]);
    for body in ["1", "2"] {
        std::fs::write(
            dir.join("app.ts"),
            format!("export function one(): number {{\n  return {body};\n}}\n"),
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", body]);
    }
    let bin = TempDir::new("footprint-bin");
    let snap = yonk_snapshot::YonkSnapshot::new(&bin);
    let out = Command::new(snap.path())
        .current_dir(&dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .args(["bench", "tokens", "--json"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    doc["per_session"].clone()
}

/// (harness, always-loaded bytes) for every harness, in `yonk init`'s order.
fn always(per_session: &Value) -> Vec<(String, u64)> {
    per_session["harnesses"]
        .as_array()
        .expect("per_session.harnesses")
        .iter()
        .map(|h| {
            (
                h["harness"].as_str().unwrap().to_string(),
                h["always"]["bytes"].as_u64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn the_bench_reports_a_per_session_cost_for_every_harness() {
    let ps = per_session();
    assert_eq!(ps["cap_bytes"], CAP_BYTES, "the bench and this test agree");
    let rows = always(&ps);
    let names: Vec<&str> = rows.iter().map(|(h, _)| h.as_str()).collect();
    assert_eq!(names, HARNESSES);
    for h in ps["harnesses"].as_array().unwrap() {
        let name = h["harness"].as_str().unwrap();
        for side in ["always", "on_trigger"] {
            let b = h[side]["bytes"].as_u64().unwrap();
            let parts: u64 = h[side]["parts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["bytes"].as_u64().unwrap())
                .sum();
            assert_eq!(b, parts, "{name} {side}: total is the sum of its parts");
            assert_eq!(h[side]["tokens"].as_u64().unwrap(), b.div_ceil(4));
        }
        // Every harness but Grok Build (hooks only) loads some Yonk text.
        if name != "grok-build" {
            assert!(h["always"]["bytes"].as_u64().unwrap() > 0, "{name}: {h:#}");
        }
    }
    // Claude Code's skill body loads only when the skill triggers.
    let cc = &ps["harnesses"][0];
    assert!(cc["on_trigger"]["bytes"].as_u64().unwrap() > 0, "{cc:#}");
    let whats: Vec<&str> = cc["always"]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["what"].as_str().unwrap())
        .collect();
    assert!(whats.contains(&"skill frontmatter"), "{whats:?}");
    assert!(
        whats.iter().any(|w| w.starts_with("MCP tools/list")),
        "{whats:?}"
    );
}

/// The 4,000-byte cap on always-loaded text, for every harness. The
/// footprint epic yonk-dff.29 brought every harness under it, so it runs in
/// CI (yonk-1frb removed the `#[ignore]`).
#[test]
fn every_harness_loads_at_most_4000_bytes_per_session() {
    let over: Vec<(String, u64)> = always(&per_session())
        .into_iter()
        .filter(|(_, b)| *b > CAP_BYTES)
        .collect();
    assert!(
        over.is_empty(),
        "over the {CAP_BYTES}-byte per-session cap (harness, bytes): {over:?}; \
         see the Per-session cost section of docs/AGENT_TOKENS.md"
    );
}

/// The harnesses whose whole instruction file loads every session (yonk-8y2d)
/// are under the cap now, so this part of the cap is on in CI already.
#[test]
fn codex_cursor_and_opencode_load_at_most_4000_bytes_per_session() {
    let rows = always(&per_session());
    for h in ["codex", "cursor", "opencode"] {
        let (_, bytes) = rows
            .iter()
            .find(|(name, _)| name == h)
            .unwrap_or_else(|| panic!("{h} missing from {rows:?}"));
        assert!(
            *bytes <= CAP_BYTES,
            "{h} loads {bytes} bytes per session, over the {CAP_BYTES}-byte cap; \
             see the Per-session cost section of docs/AGENT_TOKENS.md"
        );
    }
}
