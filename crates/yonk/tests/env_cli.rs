//! `yonk env up` / `yonk env down` (bead yonk-a80.1.2) without Docker: the
//! built binary runs in a temp repo with a worktree, and `$YONK_DOCKER`
//! points at a stand-in script that logs its arguments and prints a compose
//! model for `config`. Local git only.

#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const MODEL: &str = r#"{"name":"x","services":{"web":{"image":"web","ports":[{"target":80,"published":"8080","protocol":"tcp"}]},"db":{"image":"postgres","ports":[{"target":5432,"protocol":"tcp"}]}}}"#;

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    /// `app/` on `main`, plus a worktree `feat-x/` on branch `feat/x`, both
    /// with a `compose.yaml`, and a fake `docker` in `bin/`.
    fn new() -> Self {
        let f = Fixture {
            dir: TempDir::new("env-cli"),
        };
        fs::create_dir_all(f.app()).unwrap();
        f.git(&f.app(), &["init", "-q", "-b", "main"]);
        fs::write(f.app().join("compose.yaml"), "services: {}\n").unwrap();
        f.git(&f.app(), &["add", "."]);
        f.git(&f.app(), &["commit", "-q", "-m", "base"]);
        let wt = f.worktree();
        f.git(
            &f.app(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat/x",
                wt.to_str().unwrap(),
            ],
        );
        fs::create_dir_all(f.path().join("bin")).unwrap();
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\ncase \"$*\" in\n  *' config --format json') printf '%s' '{MODEL}' ;;\nesac\n",
            log = f.log().display()
        );
        fs::write(f.docker(), script).unwrap();
        fs::set_permissions(f.docker(), fs::Permissions::from_mode(0o755)).unwrap();
        f
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
    fn app(&self) -> PathBuf {
        self.path().join("app")
    }
    fn worktree(&self) -> PathBuf {
        self.path().join("feat-x")
    }
    fn docker(&self) -> PathBuf {
        self.path().join("bin/docker")
    }
    fn log(&self) -> PathBuf {
        self.path().join("docker.log")
    }

    fn git(&self, dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    fn yonk(&self, docker: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .current_dir(self.worktree())
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("YONK_DOCKER", docker)
            .env(
                "YONK_ENV_REGISTRY",
                self.path().join("state/env-ports.json"),
            )
            .output()
            .unwrap()
    }

    fn docker_calls(&self) -> Vec<String> {
        fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

#[test]
fn up_writes_the_override_and_starts_the_worktrees_project() {
    let f = Fixture::new();
    let out = f.yonk(&f.docker(), &["env", "up", "--json"]);
    assert!(out.status.success(), "{out:?}");
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let project = doc["project"].as_str().unwrap().to_string();
    assert!(project.starts_with("yonk-app-feat-x-"), "{project}");
    assert_eq!(doc["branch"], "feat/x");
    assert_eq!(doc["dry_run"], false);

    // The override sits under the worktree's own git dir, not the main one.
    let compose_file = PathBuf::from(doc["compose_file"].as_str().unwrap());
    let expected = f.app().join(".git/worktrees/feat-x/yonk/env/compose.json");
    assert_eq!(
        fs::canonicalize(&compose_file).unwrap(),
        fs::canonicalize(&expected).unwrap()
    );
    let written: Value = serde_json::from_str(&fs::read_to_string(&compose_file).unwrap()).unwrap();
    assert_eq!(written["name"], Value::from(project.clone()));

    // Every published port in the override is the one reported, with a URL.
    let ports = doc["ports"].as_array().unwrap();
    assert_eq!(ports.len(), 2, "{doc}");
    for p in ports {
        let svc = p["service"].as_str().unwrap();
        let published = p["published"].as_u64().unwrap();
        let in_file = written["services"][svc]["ports"][0]["published"].clone();
        let in_file = in_file
            .as_u64()
            .or_else(|| in_file.as_str().and_then(|s| s.parse().ok()))
            .unwrap();
        assert_eq!(in_file, published, "{svc}");
        assert_ne!(published, 8080, "the compose file's own port is replaced");
        assert_eq!(
            p["url"],
            Value::from(format!("http://localhost:{published}"))
        );
    }
    let env = fs::read_to_string(compose_file.with_file_name("ports.env")).unwrap();
    assert!(env.contains("YONK_PORT_"), "{env}");

    // `exec` calls set up the worktree's Postgres database (bead
    // yonk-a80.3.2; covered in env_cmd.rs and env_postgres.rs).
    let (execs, calls): (Vec<String>, Vec<String>) = f
        .docker_calls()
        .into_iter()
        .partition(|c| c.contains(" exec -T "));
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        execs.iter().all(|c| c.contains(" exec -T db ")),
        "{execs:?}"
    );
    assert!(!execs.is_empty(), "{execs:?}");
    assert!(
        calls[0].starts_with(&format!("compose -p {project} --project-directory ")),
        "{calls:?}"
    );
    assert!(calls[0].ends_with("config --format json"), "{calls:?}");
    assert!(
        calls[1].starts_with(&format!("compose -p {project} ")),
        "{calls:?}"
    );
    assert!(
        calls[1].contains("compose.json up -d --remove-orphans"),
        "{calls:?}"
    );

    // Same worktree again: same project, same ports.
    let again = f.yonk(&f.docker(), &["env", "up", "--json"]);
    let again: Value = serde_json::from_slice(&again.stdout).unwrap();
    assert_eq!(again["project"], doc["project"]);
    assert_eq!(again["ports"], doc["ports"]);

    let down = f.yonk(&f.docker(), &["env", "down"]);
    assert!(down.status.success(), "{down:?}");
    let last = f.docker_calls().pop().unwrap();
    assert!(
        last.starts_with(&format!("compose -p {project} ")),
        "{last}"
    );
    assert!(last.ends_with("down --remove-orphans"), "{last}");
}

#[test]
fn dry_run_writes_nothing_and_starts_nothing() {
    let f = Fixture::new();
    let out = f.yonk(&f.docker(), &["env", "up", "--dry-run", "--json"]);
    assert!(out.status.success(), "{out:?}");
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["dry_run"], true);
    assert!(!Path::new(doc["compose_file"].as_str().unwrap()).exists());
    let calls = f.docker_calls();
    assert_eq!(calls.len(), 1, "only `config`: {calls:?}");
}

#[test]
fn missing_docker_is_a_clear_error() {
    let f = Fixture::new();
    let missing = f.path().join("bin/no-such-docker");
    for args in [&["env", "up"][..], &["env", "down"][..]] {
        let out = f.yonk(&missing, args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("docker not found"), "{args:?}: {err}");
        assert!(err.contains("YONK_DOCKER"), "{args:?}: {err}");
    }
    assert!(!f
        .app()
        .join(".git/worktrees/feat-x/yonk/env/compose.json")
        .exists());
}
