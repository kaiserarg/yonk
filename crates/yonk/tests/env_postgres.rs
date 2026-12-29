//! `yonk env up` / `down` against a real Postgres container (bead
//! yonk-a80.3.2): two worktrees get two databases cloned from the template
//! with its seed rows, writes in one are invisible in the other, and `down`
//! drops the database.
//!
//! Needs Docker with the compose plugin and pulls `postgres:16-alpine`, so it
//! runs only when `YONK_DOCKER_TESTS=1` is set and Docker answers; otherwise
//! it prints why and passes. The same flow without Docker is covered by the
//! unit tests in `src/env_cmd.rs` and by `tests/env_cli.rs`.

#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use serde_json::Value;
use test_support::TempDir;

const COMPOSE: &str = "\
services:
  db:
    image: postgres:16-alpine
    environment:
      POSTGRES_DB: app
      POSTGRES_HOST_AUTH_METHOD: trust
    ports:
      - \"5432\"
    volumes:
      - pgdata:/var/lib/postgresql/data
      - ./seed:/docker-entrypoint-initdb.d:ro
volumes:
  pgdata: {}
";

const SEED: &str = "\
CREATE TABLE items (name text NOT NULL);
INSERT INTO items VALUES ('seed-1'), ('seed-2');
";

fn docker_ready() -> bool {
    let ok = |args: &[&str]| {
        Command::new("docker")
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    ok(&["compose", "version"]) && ok(&["info"])
}

/// Brings every started project down with its volumes, also on panic.
struct Cleanup(Vec<(String, PathBuf)>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for (project, file) in &self.0 {
            let _ = Command::new("docker")
                .args(["compose", "-p", project, "-f"])
                .arg(file)
                .args(["down", "-v", "--remove-orphans"])
                .output();
        }
    }
}

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let f = Fixture {
            dir: TempDir::new("env-pg"),
        };
        let app = f.path().join("app");
        fs::create_dir_all(app.join("seed")).unwrap();
        fs::write(app.join("compose.yaml"), COMPOSE).unwrap();
        fs::write(app.join("seed/01-seed.sql"), SEED).unwrap();
        f.git(&app, &["init", "-q", "-b", "main"]);
        f.git(&app, &["add", "."]);
        f.git(&app, &["commit", "-q", "-m", "base"]);
        for b in ["a", "b"] {
            let wt = f.worktree(b);
            f.git(
                &app,
                &["worktree", "add", "-q", "-b", b, wt.to_str().unwrap()],
            );
        }
        f
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn worktree(&self, branch: &str) -> PathBuf {
        self.path().join(format!("wt-{branch}"))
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

    fn yonk(&self, branch: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .current_dir(self.worktree(branch))
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("YONK_DOCKER")
            .env(
                "YONK_ENV_REGISTRY",
                self.path().join("state/env-ports.json"),
            )
            .output()
            .unwrap()
    }
}

/// One started environment, from `env up --json`.
struct Env {
    root: PathBuf,
    project: String,
    file: PathBuf,
    database: String,
}

impl Env {
    fn from_doc(root: PathBuf, doc: &Value) -> Self {
        Env {
            root,
            project: doc["project"].as_str().unwrap().to_string(),
            file: PathBuf::from(doc["compose_file"].as_str().unwrap()),
            database: doc["databases"][0]["database"]
                .as_str()
                .unwrap()
                .to_string(),
        }
    }

    /// Run `sql` with psql in the db container against `db`; stdout, trimmed.
    fn psql(&self, db: &str, sql: &str) -> Result<String, String> {
        let out = Command::new("docker")
            .args(["compose", "-p", &self.project, "--project-directory"])
            .arg(&self.root)
            .arg("-f")
            .arg(&self.file)
            .args(["exec", "-T", "db", "psql", "-X", "-q", "-t", "-A"])
            .args([
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "postgres",
                "-d",
                db,
                "-c",
                sql,
            ])
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    fn count(&self, db: &str) -> String {
        self.psql(db, "SELECT count(*) FROM items;")
            .unwrap_or_else(|e| panic!("{db}: {e}"))
    }
}

fn up(f: &Fixture, branch: &str, extra: &[&str]) -> Value {
    let mut args = vec!["env", "up", "--json"];
    args.extend_from_slice(extra);
    let out = f.yonk(branch, &args);
    assert!(out.status.success(), "env up in {branch}: {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn worktrees_get_their_own_database_cloned_from_the_template() {
    if std::env::var("YONK_DOCKER_TESTS").ok().as_deref() != Some("1") {
        eprintln!("skipping: set YONK_DOCKER_TESTS=1 to run against a Postgres container");
        return;
    }
    if !docker_ready() {
        eprintln!("skipping: docker (with compose) is not available");
        return;
    }
    let f = Fixture::new();
    let mut cleanup = Cleanup(Vec::new());

    let mut envs = Vec::new();
    for b in ["a", "b"] {
        let doc = up(&f, b, &[]);
        let env = Env::from_doc(f.worktree(b), &doc);
        cleanup.0.push((env.project.clone(), env.file.clone()));
        assert_eq!(doc["databases"][0]["status"], "created", "{doc}");
        assert_eq!(doc["databases"][0]["template"], "app", "{doc}");
        let url = doc["database_url"].as_str().unwrap();
        assert!(url.ends_with(&format!("/{}", env.database)), "{url}");
        envs.push(env);
    }
    let (a, b) = (&envs[0], &envs[1]);
    assert_ne!(a.database, b.database);

    // Both clones carry the template's seed rows.
    assert_eq!(a.count(&a.database), "2");
    assert_eq!(b.count(&b.database), "2");

    // A write in one worktree's database shows up nowhere else.
    a.psql(&a.database, "INSERT INTO items VALUES ('only-a');")
        .unwrap();
    assert_eq!(a.count(&a.database), "3");
    assert_eq!(a.count("app"), "2", "the template is untouched");
    assert_eq!(b.count(&b.database), "2");

    // A second `up` keeps the database and its rows.
    let again = up(&f, "a", &[]);
    assert_eq!(again["databases"][0]["status"], "exists", "{again}");
    assert_eq!(a.count(&a.database), "3");

    // `down` drops it. The data volume is named, so it survives `down`:
    // start the services again without a database and look.
    let down = f.yonk("a", &["env", "down"]);
    assert!(down.status.success(), "{down:?}");
    up(&f, "a", &["--no-db"]);
    let sql = format!(
        "SELECT count(*) FROM pg_database WHERE datname = '{}';",
        a.database
    );
    let mut last = Err(String::from("never asked"));
    for _ in 0..60 {
        last = a.psql("app", &sql);
        if last.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    assert_eq!(last.as_deref(), Ok("0"), "database dropped by down");
    assert_eq!(a.count("app"), "2", "the template survives down");

    let down = f.yonk("a", &["env", "down", "--release"]);
    assert!(down.status.success(), "{down:?}");
}
