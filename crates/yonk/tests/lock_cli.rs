//! `yonk lock fix`: run the built binary on a small repo with lockfiles in
//! several directories (one ignored, one conflicted). Local git only, no
//! network; the printed commands are never run.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn yonk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("yonk runs")
}

fn stdout_ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "yonk failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn write_lockfiles(dir: &Temp) {
    dir.write("Cargo.lock", "version = 3\n");
    dir.write("web/package-lock.json", "{}\n");
    dir.write("web/package.json", "{}\n");
    dir.write("ui/yarn.lock", "__metadata:\n  version: 8\n");
    dir.write("go/svc/go.sum", "a v1 h1:x=\n");
    dir.write(
        "py/uv.lock",
        "version = 1\n<<<<<<< ours\na = 1\n=======\na = 2\n>>>>>>> theirs\n",
    );
    dir.write("node_modules/dep/package-lock.json", "{}\n");
}

fn git_repo(name: &str) -> Temp {
    let dir = Temp::new(name);
    write_lockfiles(&dir);
    dir.write(".gitignore", "node_modules/\n");
    let st = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir.0)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .expect("git runs");
    assert!(st.success());
    dir
}

const ALL: &str = "Cargo.lock  cargo update --workspace\n\
go/svc/go.sum  cd go/svc && go mod tidy\n\
py/uv.lock  cd py && git checkout --ours -- uv.lock && uv lock\n\
ui/yarn.lock  cd ui && yarn install --mode=update-lockfile\n\
web/package-lock.json  cd web && npm install --package-lock-only\n";

#[test]
fn lock_fix_prints_one_regenerate_command_per_lockfile() {
    let dir = git_repo("all");
    let out = yonk(&dir.0, &["lock", "fix"]);
    // Ignored node_modules lockfile is skipped; package.json is not a lockfile.
    assert_eq!(stdout_ok(&out), ALL);
}

#[test]
fn lock_fix_limits_to_paths_and_is_relative_to_cwd() {
    let dir = git_repo("paths");
    let cases: &[(&str, &[&str], &str)] = &[
        (
            ".",
            &["web"],
            "web/package-lock.json  cd web && npm install --package-lock-only\n",
        ),
        (
            ".",
            &["Cargo.lock"],
            "Cargo.lock  cargo update --workspace\n",
        ),
        (
            "web",
            &[],
            "package-lock.json  npm install --package-lock-only\n",
        ),
        ("go", &[], "svc/go.sum  cd svc && go mod tidy\n"),
    ];
    for (cwd, paths, want) in cases {
        let out = yonk(&dir.0.join(cwd), &[&["lock", "fix"], *paths].concat());
        assert_eq!(stdout_ok(&out), *want, "in {cwd}: yonk lock fix {paths:?}");
    }
}

#[test]
fn lock_fix_without_lockfiles_exits_1() {
    let dir = git_repo("none");
    let out = yonk(&dir.0, &["lock", "fix", "web/package.json"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no lockfile found"));
}

#[test]
fn lock_fix_json_matches_the_text_output() {
    let dir = git_repo("json");
    let out = yonk(&dir.0, &["lock", "fix", "--json"]);
    let text = stdout_ok(&out);
    assert_eq!(text.lines().count(), 1, "one line of JSON: {text}");
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["schema"], "yonk/lock-fix");
    assert_eq!(doc["schema_version"], 1);
    let entries = doc["lockfiles"].as_array().unwrap();
    // The same lockfiles and commands as the text output, in the same order.
    let lines: Vec<String> = entries
        .iter()
        .map(|e| {
            format!(
                "{}  {}\n",
                e["path"].as_str().unwrap(),
                e["command"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(lines.concat(), ALL);
    let summary: Vec<(&str, &str, bool)> = entries
        .iter()
        .map(|e| {
            (
                e["path"].as_str().unwrap(),
                e["manager"].as_str().unwrap(),
                e["conflicted"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("Cargo.lock", "cargo", false),
            ("go/svc/go.sum", "go", false),
            ("py/uv.lock", "uv", true),
            ("ui/yarn.lock", "yarn", false),
            ("web/package-lock.json", "npm", false),
        ]
    );
}

#[test]
fn lock_fix_json_without_lockfiles_prints_an_empty_list_and_exits_1() {
    let dir = git_repo("json-none");
    let out = yonk(&dir.0, &["lock", "fix", "--json", "web/package.json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["schema"], "yonk/lock-fix");
    assert_eq!(doc["lockfiles"], serde_json::json!([]));
}

#[test]
fn lock_fix_outside_git_walks_the_directory() {
    let dir = Temp::new("nogit");
    write_lockfiles(&dir);
    // Make sure no enclosing repository is picked up.
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["lock", "fix"])
        .current_dir(&dir.0)
        .env("GIT_CEILING_DIRECTORIES", dir.0.parent().unwrap())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    // The walk skips node_modules as `yonk find` does.
    assert_eq!(stdout_ok(&out), ALL);
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-lock-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
