//! `yonk check` flags a merged npm lockfile out of step with the merged
//! `package.json` (bead yonk-g848, a follow-up of yonk-9m6a), end to end
//! with real git merges and the built binary. Local git only, no network.
//!
//! nestjs/nest 8f2d169be5ff in miniature: one side bumps vite in
//! `package.json` and the lockfile, the other bumps oxlint in `package.json`
//! only and a nats package in the lockfile. git's line merge (and Yonk's
//! key-wise lockfile merge) is clean, and `npm ci` rejects the result.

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
            std::env::temp_dir().join(format!("yonk-check-npm-{name}-{}", std::process::id()));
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

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("bad JSON ({e}): {}", stdout(o)))
}

fn manifest(oxlint: &str, vite: &str) -> String {
    format!(
        "{{\n  \"name\": \"app\",\n  \"version\": \"1.0.0\",\n  \"devDependencies\": {{\n    \
         \"oxlint\": \"{oxlint}\",\n    \"vite\": \"{vite}\"\n  }}\n}}\n"
    )
}

fn package(name: &str, version: &str) -> String {
    format!(
        "    \"node_modules/{name}\": {{\n      \"version\": \"{version}\",\n      \
         \"resolved\": \"https://registry.npmjs.org/{name}/-/{name}-{version}.tgz\",\n      \
         \"dev\": true\n    }}"
    )
}

fn lockfile(oxlint: &str, nats: &str, vite: &str) -> String {
    format!(
        "{{\n  \"name\": \"app\",\n  \"version\": \"1.0.0\",\n  \"lockfileVersion\": 3,\n  \
         \"requires\": true,\n  \"packages\": {{\n    \"\": {{\n      \"name\": \"app\",\n      \
         \"version\": \"1.0.0\",\n      \"devDependencies\": {{\n        \
         \"oxlint\": \"{oxlint}\",\n        \"vite\": \"{vite}\"\n      }}\n    }},\n{},\n{},\n{}\n  }}\n}}\n",
        package("nats", nats),
        package("oxlint", oxlint),
        package("vite", vite),
    )
}

/// The nest pair. `deps_lock_oxlint` is the oxlint version the `deps`
/// branch locks: `1.77.0` as in nest (its lockfile was not updated),
/// `1.78.0` for a branch that kept its lockfile in step. Leaves `main`
/// checked out with `deps` unmerged.
fn nest(name: &str, deps_lock_oxlint: &str) -> Repo {
    let r = Repo::new(name);
    r.write("package.json", &manifest("1.77.0", "8.0.16"));
    r.write("package-lock.json", &lockfile("1.77.0", "3.3.1", "8.0.16"));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "deps"]);
    r.write("package.json", &manifest("1.78.0", "8.0.16"));
    r.write(
        "package-lock.json",
        &lockfile(deps_lock_oxlint, "3.4.0", "8.0.16"),
    );
    r.commit("bump oxlint and nats");
    r.git(&["checkout", "-q", "main"]);
    r.write("package.json", &manifest("1.77.0", "8.2.1"));
    r.write("package-lock.json", &lockfile("1.77.0", "3.3.1", "8.2.1"));
    r.commit("upgrade vite");
    r
}

/// Merges `deps` into `main` with the result Yonk's driver gives (both
/// bumps in `package.json`, the lockfile merged key by key, so it locks
/// oxlint `lock_oxlint`), whatever git's line merge made of the files.
fn merge_as_yonk(r: &Repo, lock_oxlint: &str) {
    let _ = r.git_out(&["merge", "-q", "--no-commit", "deps"]);
    r.write("package.json", &manifest("1.78.0", "8.2.1"));
    r.write(
        "package-lock.json",
        &lockfile(lock_oxlint, "3.4.0", "8.2.1"),
    );
    r.git(&["add", "-A"]);
    r.git(&["commit", "-q", "--no-edit"]);
    assert!(
        !r.git(&["rev-parse", "HEAD^2"]).is_empty(),
        "HEAD is a merge commit"
    );
}

/// `yonk check` on the merge commit reports the
/// lockfile's stale oxlint and exits 2 (a break).
#[test]
fn check_flags_the_nest_lockfile() {
    let r = nest("flag", "1.77.0");
    merge_as_yonk(&r, "1.77.0");
    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let doc = json(&out);
    assert_eq!(doc["clear"], false);
    let findings = doc["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), 1, "{doc:#}");
    let f = &findings[0];
    assert_eq!(f["kind"], "lockfile-mismatch");
    assert_eq!(f["path"], "package-lock.json");
    assert_eq!(f["symbol"], "oxlint");
    let message = f["message"].as_str().unwrap_or_default();
    assert!(message.contains("`1.78.0`"), "{message}");
    assert!(
        message.contains("yonk lock fix package-lock.json"),
        "{message}"
    );

    // The text output names it too.
    let out = r.check(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stdout(&out).contains("lockfile-mismatch"),
        "{}",
        stdout(&out)
    );
}

/// PR mode (`--base --head`) merges in memory and finds the same break.
#[test]
fn pr_mode_flags_the_nest_lockfile() {
    let r = nest("pr", "1.77.0");
    let out = r.check(&["--base", "main", "--head", "deps", "--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let doc = json(&out);
    assert!(
        doc["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|f| f["kind"] == "lockfile-mismatch" && f["symbol"] == "oxlint"),
        "{doc:#}"
    );
}

/// When the deps branch kept its lockfile in step, the merged pair agrees
/// and `yonk check` is clear.
#[test]
fn check_is_clear_when_the_lockfile_agrees() {
    let r = nest("clear", "1.78.0");
    merge_as_yonk(&r, "1.78.0");
    let out = r.check(&["--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert_eq!(json(&out)["findings"], serde_json::json!([]));
}

#[test]
fn pr_checks_installed_ranges_in_legacy_and_modern_locks() {
    for version in [1, 2, 3] {
        let r = Repo::new(&format!("ranges-{version}"));
        let lock = |installed: &str| {
            if version == 1 {
                serde_json::json!({"lockfileVersion":1,"dependencies":{"foo":{"version":installed}}})
            } else {
                serde_json::json!({"lockfileVersion":version,"packages":{
                    "":{"dependencies":{"foo":"^1.2.0"}},
                    "node_modules/foo":{"version":installed}
                }})
            }.to_string()
        };
        r.write("package.json", r#"{"dependencies":{"foo":"^1.2.0"}}"#);
        r.write("package-lock.json", &lock("1.2.0"));
        r.commit("base");
        r.git(&["checkout", "-qb", "deps"]);
        for (installed, code) in [("2.0.0", 2), ("1.9.0", 0)] {
            r.write("package-lock.json", &lock(installed));
            r.commit(installed);
            let out = r.check(&["--base", "main", "--head", "deps", "--json"]);
            assert_eq!(out.status.code(), Some(code), "{}", stdout(&out));
            let doc = json(&out);
            if code == 2 {
                let f = &doc["findings"][0];
                assert_eq!(f["kind"], "lockfile-mismatch");
                assert_eq!(f["path"], "package-lock.json");
                assert_eq!(f["symbol"], "foo");
            } else {
                assert_eq!(doc["findings"], serde_json::json!([]));
            }
        }
    }
}
