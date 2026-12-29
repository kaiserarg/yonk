//! `yonk check` flags Python pins the merged files no longer agree on (bead
//! yonk-q1v1), end to end with real git merges. Local git only.
//!
//! home-assistant/core #191783 in miniature: both sides bump zeroconf in
//! `requirements.txt` and `pyproject.toml`; the resolution takes theirs in
//! one file and ours in the other.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

/// A temp git repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-check-pins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn git_out(&self, args: &[&str]) -> Output {
        Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn check(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .arg("check")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("run yonk check")
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn reqs(v: &str) -> String {
    format!("aiohttp==3.9.0\nzeroconf=={v}\n")
}

fn pyproject(v: &str) -> String {
    format!("[project]\nname = \"x\"\ndependencies = [\n    \"zeroconf=={v}\",\n]\n")
}

/// Merges `deps` (theirs, 0.153.0) into `main` (ours, 0.152.0) with plain
/// git, then resolves the two files as given.
fn merged(name: &str, req_theirs: bool, py_theirs: bool) -> Repo {
    let r = Repo::new(name);
    r.write("requirements.txt", &reqs("0.150.0"));
    r.write("pyproject.toml", &pyproject("0.150.0"));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "deps"]);
    r.write("requirements.txt", &reqs("0.153.0"));
    r.write("pyproject.toml", &pyproject("0.153.0"));
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write("requirements.txt", &reqs("0.152.0"));
    r.write("pyproject.toml", &pyproject("0.152.0"));
    r.commit("ours");
    let _ = r.git_out(&["merge", "-q", "--no-commit", "deps"]);
    let pick = |theirs: bool| if theirs { "0.153.0" } else { "0.152.0" };
    r.write("requirements.txt", &reqs(pick(req_theirs)));
    r.write("pyproject.toml", &pyproject(pick(py_theirs)));
    r.git(&["add", "-A"]);
    r.git(&["commit", "-q", "--no-edit"]);
    r
}

#[test]
fn check_flags_split_resolution() {
    let r = merged("split", true, false);
    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let findings = doc["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), 2, "{doc:#}");
    for f in findings {
        assert_eq!(f["kind"], "pin-mismatch");
        assert_eq!(f["symbol"], "zeroconf");
    }
    let side = |path: &str| {
        findings
            .iter()
            .find(|f| f["path"] == path)
            .map(|f| f["side"].clone())
    };
    assert_eq!(side("requirements.txt"), Some("theirs".into()));
    assert_eq!(side("pyproject.toml"), Some("ours".into()));
}

#[test]
fn check_is_silent_when_both_take_theirs() {
    let r = merged("same", true, true);
    let out = r.check(&["--json"]);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert!(doc["findings"].as_array().unwrap().is_empty(), "{doc:#}");
}
