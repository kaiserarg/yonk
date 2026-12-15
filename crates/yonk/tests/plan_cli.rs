//! `yonk plan`: run the built binary on a small repo and a task list.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A temp dir removed on drop.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-plan-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = Fixture(dir);
        f.write(
            "src/shapes.ts",
            "export function area(r: number) {\n  return r * r;\n}\n\nexport function perimeter(r: number) {\n  return 2 * r;\n}\n",
        );
        f.write("app/config.py", "def load_config(path):\n    return {}\n");
        f
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn yonk(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const TASKS: &str = r#"[
  {"id": "a", "title": "Speed up area", "symbols": ["area"]},
  {"id": "b", "title": "Add units to `area()`", "paths": ["src/shapes.ts"]},
  {"id": "c", "title": "Cache config", "symbols": ["load_config"]},
  {"id": "d", "title": "Something vague"}
]"#;

#[test]
fn plan_cli_json_shape() {
    let f = Fixture::new("json");
    f.write("tasks.json", TASKS);
    let repo = f.path().to_str().unwrap();
    let out = f.yonk(&["plan", "--tasks", "tasks.json", "--repo", repo, "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();

    assert_eq!(v["schema"], "yonk/plan");
    assert_eq!(v["schema_version"], 1);
    let tasks = v["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 4);
    for t in tasks {
        for key in ["id", "title", "entities", "paths", "unresolved"] {
            assert!(t.get(key).is_some(), "task missing {key}: {t}");
        }
    }
    assert_eq!(tasks[0]["entities"][0], "src/shapes.ts::area");
    assert_eq!(v["groups"], serde_json::json!([["a", "c", "d"], ["b"]]));
    let pairs = v["serialize"].as_array().unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0]["first"], "a");
    assert_eq!(pairs[0]["then"], "b");
    assert_eq!(pairs[0]["reasons"][0], "src/shapes.ts::area");
    assert_eq!(v["unmapped"], serde_json::json!(["d"]));
}

#[test]
fn plan_cli_text_from_markdown() {
    let f = Fixture::new("md");
    f.write(
        "tasks.md",
        "- Speed up area\n  - symbols: area\n- Fix perimeter\n  - symbols: perimeter\n",
    );
    let repo = f.path().to_str().unwrap();
    let out = f.yonk(&["plan", "--tasks", "tasks.md", "--repo", repo]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.starts_with("2 tasks in 1 group (0 pairs to serialise)"),
        "{text}"
    );
    assert!(text.contains("T1  Speed up area"), "{text}");
}

#[test]
fn plan_cli_bad_input_is_an_error() {
    let f = Fixture::new("bad");
    f.write("tasks.json", "[{\"title\": ");
    let out = f.yonk(&["plan", "--tasks", "tasks.json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("invalid task list JSON"));
    let out = f.yonk(&["plan", "--tasks", "missing.json"]);
    assert_eq!(out.status.code(), Some(2));
}
