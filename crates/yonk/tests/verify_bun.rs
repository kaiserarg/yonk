//! `yonk verify` and `yonk tests-for` on a repo that tests with Bun, end to
//! end: with a shim for `bun` that records its arguments, without any `bun`,
//! and with the real one when it is installed.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const FILES: &[(&str, &str)] = &[
    ("package.json", r#"{"scripts":{"test":"bun test"}}"#),
    ("bunfig.toml", "[test]\npreload = [\"./setup.ts\"]\n"),
    ("setup.ts", "globalThis.ready = true;\n"),
    (
        "src/math.ts",
        "export function add(a: number, b: number) {\n  return a + b;\n}\n",
    ),
    (
        "src/math.test.ts",
        "import { expect, test } from \"bun:test\";\nimport { add } from \"./math\";\n\
         test(\"add\", () => {\n  expect(globalThis.ready).toBe(true);\n  expect(add(1, 2)).toBe(3);\n});\n",
    ),
    (
        "src/with space_test.ts",
        "import { add } from \"./math\";\ntest(\"add\", () => expect(add(2, 2)).toBe(4));\n",
    ),
    (
        "src/other.spec.ts",
        "import { expect, test } from \"bun:test\";\ntest(\"other\", () => expect(1).toBe(1));\n",
    ),
];

const ALL: [&str; 3] = [
    "src/math.test.ts",
    "src/other.spec.ts",
    "src/with space_test.ts",
];

struct Repo {
    base: TempDir,
    dir: PathBuf,
    bin: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c"])
        .arg("commit.gpgsign=false")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .expect("git is installed");
    assert!(st.success(), "git {args:?} failed");
}

impl Repo {
    fn new() -> Repo {
        let base = TempDir::new("verify-bun-cli");
        let (dir, bin) = (base.join("repo"), base.join("bin"));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        for (path, text) in FILES {
            std::fs::write(dir.join(path), text).unwrap();
        }
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        Repo { base, dir, bin }
    }

    /// A fake `bun` first on PATH: it logs its directory and each argument
    /// in brackets, and exits with `$FAKE_EXIT` (default 0).
    fn shim(&self) {
        let path = self.bin.join("bun");
        let script = format!(
            "#!/bin/sh\n{{ printf 'bun %s' \"$(pwd)\"; printf ' [%s]' \"$@\"; echo; }} >> '{}'\nexit ${{FAKE_EXIT:-0}}\n",
            self.base.join("log").display()
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the shim logged since the last call.
    fn log(&self) -> String {
        let log = self.base.join("log");
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        let dir = self.dir.canonicalize().unwrap();
        text.replace(&dir.display().to_string(), "<repo>")
    }

    fn yonk(&self, args: &[&str], path: &str, fake_exit: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(&self.dir)
            .env("PATH", path)
            .env("FAKE_EXIT", fake_exit)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap()
    }

    /// Run `yonk args` with the shims first on PATH; stdout of a success.
    fn ok(&self, args: &[&str]) -> String {
        let path = std::env::var("PATH").unwrap_or_default();
        let out = self.yonk(args, &format!("{}:{path}", self.bin.display()), "0");
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.ok(&["verify", "--json"])).unwrap()
    }

    fn edit(&self, path: &str, from: &str, to: &str) {
        let full = self.dir.join(path);
        let text = std::fs::read_to_string(&full).unwrap();
        assert!(text.contains(from), "{path} lacks {from:?}");
        std::fs::write(full, text.replacen(from, to, 1)).unwrap();
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn lists_runs_and_reports_bun_tests() {
    let repo = Repo::new();
    repo.shim();
    repo.edit("src/math.ts", "a + b", "b + a");
    let listed = repo.ok(&["verify", "--list"]);
    assert_eq!(
        listed.lines().collect::<Vec<_>>(),
        ["src/math.test.ts", "src/with space_test.ts"]
    );
    let json = repo.json();
    assert_eq!(json["mode"], "selected");
    assert_eq!(json["total_tests"], 3);
    assert_eq!(json["tests"][1]["id"], "src/with space_test.ts");
    for test in json["tests"].as_array().unwrap() {
        assert_eq!(test["framework"], "bun");
    }
    assert_eq!(repo.log(), "", "listing runs nothing");

    repo.ok(&["verify"]);
    let run = "bun <repo> [test] [./src/math.test.ts] [./src/with space_test.ts]\n";
    assert_eq!(repo.log(), run);
    let path = format!(
        "{}:{}",
        repo.bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = repo.yonk(&["verify"], &path, "3");
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));

    let cmd = repo.ok(&["tests-for", "src/math.ts::add", "--cmd"]);
    assert_eq!(
        cmd,
        "bun test ./src/math.test.ts './src/with space_test.ts'\n"
    );
}

#[test]
fn bunfig_and_preload_changes_run_everything() {
    for (path, from, to, reason) in [
        (
            "bunfig.toml",
            "[test]",
            "[test]\ntimeout = 9",
            "changed paths outside the test map: bunfig.toml",
        ),
        (
            "setup.ts",
            "true",
            "!false",
            "changes reach the Bun preload setup.ts",
        ),
    ] {
        let repo = Repo::new();
        repo.shim();
        repo.edit(path, from, to);
        let json = repo.json();
        assert_eq!(json["mode"], "full", "{path}");
        assert_eq!(json["reason"], reason);
        assert_eq!(json["selected"], 3, "{path}");
        repo.ok(&["verify"]);
        assert_eq!(repo.log(), "bun <repo> [test]\n", "{path}");
        if path == "setup.ts" {
            let tests = repo.ok(&["tests-for", path]);
            assert_eq!(tests.lines().collect::<Vec<_>>(), ALL);
        }
    }
}

#[test]
fn a_missing_bun_is_reported() {
    let repo = Repo::new();
    repo.edit("src/math.ts", "a + b", "b + a");
    // A PATH with nothing but git.
    let real = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    symlink(real.trim(), repo.bin.join("git")).unwrap();
    let out = repo.yonk(&["verify"], &repo.bin.display().to_string(), "0");
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("bun is not installed or not on PATH; install it from https://bun.sh"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn real_bun_passes_and_fails() {
    let has_bun = Command::new("bun")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_bun {
        eprintln!("skipping: bun is not installed");
        return;
    }
    let repo = Repo::new();
    repo.edit("src/math.ts", "a + b", "b + a");
    repo.ok(&["verify"]);
    repo.edit("src/math.ts", "b + a", "a - b");
    let path = std::env::var("PATH").unwrap_or_default();
    let out = repo.yonk(&["verify"], &path, "0");
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("bun test ./src/math.test.ts"),
        "{}",
        stderr(&out)
    );
}
