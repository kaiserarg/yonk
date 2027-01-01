//! `merge.yonk.bumps` (bead yonk-slg.52): a dependency bumped on both sides
//! takes the higher version by default, the driver says so on stderr and in
//! the provenance note, and `git config merge.yonk.bumps conflict` keeps the
//! conflict instead. Each test runs a real `git merge` with yonk as the
//! merge driver.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BASE: &str = r#"{
  "name": "app",
  "version": "1.0.0",
  "dependencies": {
    "express": "^4.17.1",
    "lodash": "^4.17.20"
  }
}
"#;

/// Ours bumps express to ^4.18.2, theirs to ^4.21.0.
fn bumped(express: &str) -> String {
    BASE.replace("^4.17.1", express)
}

fn isolate(cmd: &mut Command, dir: &Path) {
    cmd.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("YONK_PROVENANCE")
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GIT_AUTHOR_NAME", "yonk-test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "yonk-test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
}

fn git(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new("git");
    isolate(&mut cmd, dir);
    cmd.args(args).output().expect("git runs")
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    isolate(&mut cmd, dir);
    cmd.args(args).output().expect("yonk runs")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = git(dir, args);
    assert!(out.status.success(), "git {args:?} failed:\n{}", text(&out));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

struct TempRepo(PathBuf);

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `main` (ours, express ^4.18.2) and `feature` (theirs, express ^4.21.0)
/// diverged from one base `package.json`; yonk is the driver, with its
/// provenance hooks installed, and `merge.yonk.bumps` set to `policy`.
fn repo(name: &str, policy: Option<&str>) -> TempRepo {
    let dir = std::env::temp_dir().join(format!("yonk-bumps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = TempRepo(dir);
    let d = dir.0.as_path();
    ok(d, &["init", "-q", "-b", "main"]);
    let bin = env!("CARGO_BIN_EXE_yonk").replace('\\', "/");
    ok(
        d,
        &[
            "config",
            "merge.yonk.driver",
            &format!("\"{bin}\" merge %O %A %B %P"),
        ],
    );
    if let Some(p) = policy {
        ok(d, &["config", "merge.yonk.bumps", p]);
    }
    std::fs::write(d.join(".gitattributes"), "package.json merge=yonk\n").unwrap();
    let out = yonk(d, &["explain", "--install-hooks"]);
    assert!(out.status.success(), "{}", text(&out));
    std::fs::write(d.join("package.json"), BASE).unwrap();
    ok(d, &["add", "-A"]);
    ok(d, &["commit", "-q", "-m", "base"]);
    ok(d, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(d.join("package.json"), bumped("^4.21.0")).unwrap();
    ok(d, &["commit", "-q", "-am", "theirs"]);
    ok(d, &["checkout", "-q", "main"]);
    std::fs::write(d.join("package.json"), bumped("^4.18.2")).unwrap();
    ok(d, &["commit", "-q", "-am", "ours"]);
    dir
}

const REPORT: &str = "yonk: package.json: took higher dependencies.express (^4.18.2 vs ^4.21.0)";

#[test]
fn policy_higher_resolves_and_reports() {
    // Unset and an explicit `higher` behave the same.
    for (name, policy) in [("default", None), ("higher", Some("higher"))] {
        let dir = repo(name, policy);
        let d = dir.0.as_path();
        let out = git(d, &["merge", "--no-edit", "feature"]);
        let shown = text(&out);
        assert!(out.status.success(), "{name}: merge failed:\n{shown}");
        assert!(shown.contains(REPORT), "{name}: no bump line:\n{shown}");
        assert_eq!(shown.matches("took higher").count(), 1, "{name}:\n{shown}");
        let merged = std::fs::read_to_string(d.join("package.json")).unwrap();
        assert_eq!(merged, bumped("^4.21.0"), "{name}");
    }
}

#[test]
fn policy_conflict_keeps_markers() {
    let dir = repo("conflict", Some("conflict"));
    let d = dir.0.as_path();
    let out = git(d, &["merge", "--no-edit", "feature"]);
    let shown = text(&out);
    assert!(!out.status.success(), "merged cleanly:\n{shown}");
    assert!(!shown.contains("took higher"), "reported a bump:\n{shown}");
    let merged = std::fs::read_to_string(d.join("package.json")).unwrap();
    for want in [
        "<<<<<<<",
        "\"express\": \"^4.18.2\"",
        "=======",
        "\"express\": \"^4.21.0\"",
        ">>>>>>>",
    ] {
        assert!(merged.contains(want), "missing {want:?}:\n{merged}");
    }
}

#[test]
fn unknown_policy_warns_and_takes_higher() {
    let dir = repo("unknown", Some("lowest"));
    let d = dir.0.as_path();
    let out = git(d, &["merge", "--no-edit", "feature"]);
    let shown = text(&out);
    assert!(out.status.success(), "merge failed:\n{shown}");
    assert!(shown.contains("unknown merge.yonk.bumps"), "{shown}");
    assert!(shown.contains(REPORT), "{shown}");
}

#[test]
fn explain_lists_bump() {
    let dir = repo("explain", None);
    let d = dir.0.as_path();
    ok(d, &["merge", "--no-edit", "feature"]);

    let out = yonk(d, &["explain", "HEAD"]);
    assert!(out.status.success(), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(shown.starts_with("package.json: combined"), "{shown}");
    assert!(
        shown.contains(
            "bump dependencies.express  (ours: ^4.18.2, theirs: ^4.21.0 (higher, taken))"
        ),
        "{shown}"
    );

    let out = yonk(d, &["explain", "--json"]);
    assert!(out.status.success(), "{}", text(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let file = &json["files"][0];
    assert_eq!(file["path"], "package.json");
    let bumps: Vec<&serde_json::Value> = file["entities"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "bump")
        .collect();
    assert_eq!(bumps.len(), 1, "{json}");
    assert_eq!(bumps[0]["name"], "dependencies.express");
    assert_eq!(bumps[0]["ours"], "^4.18.2");
    assert_eq!(bumps[0]["theirs"], "^4.21.0 (higher, taken)");
}

/// `yonk merge` of a `setup.py` both sides bumped: it says that it took a
/// version only when the file holds it (bug-setup-version-bump-conflicts).
#[test]
fn setup_py_says_what_it_took() {
    let setup = |v: &str| format!("setup(\n    name='F',\n    version='{v}',\n    url='x',\n)\n");
    let file = |v: &str, rest: &str| format!("{}\n\ndef f0():\n    g0()\n\n\n{rest}", setup(v));
    let report = "yonk: setup.py: took higher version (0.11 vs 0.10.1)";
    let rows = [
        ("clean", [setup("0.10"), setup("0.11"), setup("0.10.1")], 1),
        // Both sides rewrote `y0()`, so the line merge of the file stands.
        (
            "conflict",
            [
                file("0.10", "y0()\n"),
                file("0.11", "def f1():\n    g1()\n\n\ny0(1)\n"),
                file("0.10.1", "def f2():\n    g2()\n\n\ny0(2)\n"),
            ],
            0,
        ),
    ];
    for (name, versions, said) in rows {
        let dir = std::env::temp_dir().join(format!("yonk-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = TempRepo(dir);
        for (file, text) in ["base", "ours", "theirs"].iter().zip(&versions) {
            std::fs::write(dir.0.join(file), text).unwrap();
        }
        let out = yonk(&dir.0, &["merge", "base", "ours", "theirs", "setup.py"]);
        let all = text(&out);
        assert_eq!(out.status.success(), said == 1, "{name}: {all}");
        assert_eq!(all.matches(report).count(), said, "{name}: {all}");
        assert_eq!(all.matches("took higher").count(), said, "{name}: {all}");
        let merged = std::fs::read_to_string(dir.0.join("ours")).unwrap();
        assert_eq!(merged.contains("<<<<<<<"), said == 0, "{name}: {merged}");
    }
}
