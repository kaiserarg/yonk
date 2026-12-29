//! Real Compose smoke tests. Opt in with YONK_E2E_DOCKER=1.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use serde_json::Value;
use test_support::TempDir;

// Stateless by design: env down preserves persistent data (see env_postgres).
const COMPOSE: &str = r#"
services:
  web:
    image: busybox:1.37
    stop_grace_period: 1s
    command: ["sh", "-c", "echo web > /tmp/index.html && exec httpd -f -p 8080 -h /tmp"]
    ports: ["8080"]
  api:
    image: busybox:1.37
    stop_grace_period: 1s
    command: ["sh", "-c", "echo api > /tmp/index.html && exec httpd -f -p 8081 -h /tmp"]
    ports: ["8081"]
"#;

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
            dir: TempDir::new("env-e2e"),
        };
        let app = f.path().join("app");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("compose.yaml"), COMPOSE).unwrap();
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

fn with_stacks(check: impl FnOnce(&Fixture, [Value; 2])) {
    if std::env::var("YONK_E2E_DOCKER").as_deref() != Ok("1") {
        eprintln!("skipping: set YONK_E2E_DOCKER=1 to run real Compose tests");
        return;
    }
    if !docker_ready() {
        eprintln!("skipping: Docker Compose or Docker daemon unavailable");
        return;
    }
    // Independent registries can race to reserve the same host port.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let mut cleanup = Cleanup(Vec::new());
    let stacks = ["a", "b"].map(|branch| {
        let out = f.yonk(branch, &["env", "up", "--json"]);
        assert!(out.status.success(), "up in {branch}: {out:?}");
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        cleanup.0.push((
            doc["project"].as_str().unwrap().into(),
            doc["compose_file"].as_str().unwrap().into(),
        ));
        doc
    });
    assert_ne!(stacks[0]["project"], stacks[1]["project"]);
    check(&f, stacks);
}

fn fetch(port: u16) -> std::io::Result<String> {
    let timeout = Duration::from_secs(1);
    let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    Ok(response)
}

#[test]
fn env_up_two_worktrees_unique_ports() {
    with_stacks(|_, stacks| {
        let mut seen = HashSet::new();
        for stack in stacks {
            let ports = stack["ports"].as_array().unwrap();
            assert_eq!(ports.len(), 2);
            for service in ["web", "api"] {
                let binding = ports.iter().find(|p| p["service"] == service).unwrap();
                let port = u16::try_from(binding["published"].as_u64().unwrap()).unwrap();
                assert!(seen.insert(port), "duplicate host port {port}");
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                loop {
                    let result = fetch(port);
                    if result
                        .as_ref()
                        .is_ok_and(|s| s.ends_with(&format!("\r\n\r\n{service}\n")))
                    {
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "{service} on {port}: {result:?}"
                    );
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    });
}

fn resources(project: &str, args: &[&str]) -> String {
    let out = Command::new("docker")
        .args(args)
        .arg("--filter")
        .arg(format!("label=com.docker.compose.project={project}"))
        .output()
        .unwrap();
    assert!(out.status.success(), "docker {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn env_down_removes_containers() {
    with_stacks(|f, stacks| {
        for (branch, stack) in ["a", "b"].into_iter().zip(stacks) {
            let project = stack["project"].as_str().unwrap();
            let containers = || resources(project, &["ps", "-aq"]);
            assert_eq!(containers().lines().count(), 2, "{project}");
            let out = f.yonk(branch, &["env", "down"]);
            assert!(out.status.success(), "down in {branch}: {out:?}");
            assert_eq!(containers(), "", "containers for {project}");
            assert_eq!(
                resources(project, &["volume", "ls", "-q"]),
                "",
                "volumes for {project}"
            );
        }
    });
}
