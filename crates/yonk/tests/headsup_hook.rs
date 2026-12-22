//! `yonk headsup`: run the built binary against a repo with two worktrees.
//! Agent A changes `charge`'s parameters; agent B's new code calls it.
//! Local git only, no network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::Command;

const BILLING: &str = "export function charge(amount: number): number {\n  return amount;\n}\n\nexport function refund(amount: number): number {\n  return -amount;\n}\n";
const BILLING_A: &str = "export function charge(amount: number, currency: string): number {\n  return amount;\n}\n\nexport function refund(amount: number): number {\n  return -amount;\n}\n";
const CART_MAIN: &str = "export function total(): number {\n  return 0;\n}\n";
const CART_B: &str = "import { charge } from \"./billing\";\n\nexport function total(): number {\n  return 0;\n}\n\nexport function checkout(): number {\n  return charge(total());\n}\n";

/// A temp dir holding the main repo (`main/`) and its worktrees, removed on drop.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-hook-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("main")).unwrap();
        let f = Fixture(dir);
        f.git("main", &["init", "-q", "-b", "main"]);
        f.write("main", "src/billing.ts", BILLING);
        f.write("main", "src/cart.ts", CART_MAIN);
        f.commit("main", "base");
        f
    }

    fn dir(&self, wt: &str) -> PathBuf {
        self.0.join(wt)
    }

    fn git(&self, wt: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.dir(wt))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, wt: &str, rel: &str, text: &str) {
        let p = self.dir(wt).join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, wt: &str, msg: &str) {
        self.git(wt, &["add", "-A"]);
        self.git(wt, &["commit", "-q", "-m", msg]);
    }

    /// `git worktree add ../<name> -b agent/<name>`, with `yonk.agent` set to
    /// `<name>` in the worktree's own config.
    fn worktree(&self, name: &str) {
        let path = self.dir(name);
        self.git(
            "main",
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &format!("agent/{name}"),
                path.to_str().unwrap(),
            ],
        );
        self.git(name, &["config", "extensions.worktreeConfig", "true"]);
        self.git(name, &["config", "--worktree", "yonk.agent", name]);
    }

    /// Two worktrees: A changed `charge`'s parameters (uncommitted), B added
    /// a caller of it (committed).
    fn two_agents(name: &str) -> Self {
        let f = Fixture::new(name);
        f.worktree("a");
        f.worktree("b");
        f.write("a", "src/billing.ts", BILLING_A);
        f.write("b", "src/cart.ts", CART_B);
        f.commit("b", "checkout");
        f
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

use std::io::Write;
use std::process::Stdio;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_yonk");
impl Fixture {
    fn hook(&self, wt: &str, name: &str, bin: &str, mode: &str) -> String {
        self.hook_path(wt, name, bin, mode, "src/billing.ts")
    }
    fn hook_path(&self, wt: &str, name: &str, bin: &str, mode: &str, path: &str) -> String {
        let root = test_support::manifest_dir();
        let input = if name == "garbage" {
            name.to_string()
        } else {
            std::fs::read_to_string(root.join(format!(
                "../../integrations/hooks/fixtures/headsup/{name}.json"
            )))
            .unwrap()
            .replace("src/billing.ts", path)
            .replace("$CWD", &self.dir(wt).to_string_lossy().replace('\\', "/"))
        };
        let mut child = Command::new("python3")
            .arg(root.join("assets/yonk-headsup.py"))
            .current_dir(self.dir("main"))
            .env("YONK_BIN", bin)
            .env("YONK_HEADSUP_HOOK", mode)
            .env(
                "YONK_HEADSUP_HOOK_SYNC",
                if mode == "async" { "0" } else { "1" },
            )
            .env_remove("YONK_AGENT")
            .env_remove("YONK_AGENT_ID")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
    fn empty(&self) {
        let best = (0..3)
            .map(|_| {
                let start = Instant::now();
                assert_eq!(self.hook("b", "claude-pre-tool", BIN, ""), "");
                start.elapsed()
            })
            .min()
            .unwrap();
        assert!(
            best < Duration::from_millis(if cfg!(debug_assertions) { 1500 } else { 50 }),
            "{best:?}"
        );
    }
}

fn round_trip(send: &str, receive: &str) {
    let f = Fixture::two_agents(send);
    f.empty();
    assert_eq!(f.hook("a", send, BIN, ""), "");
    assert!(f.dir("main/.git/yonk/headsup/b.jsonl").is_file());
    assert_eq!(f.hook("b", receive, "/nonexistent", ""), "");
    assert_eq!(f.hook("b", receive, BIN, "off"), "");
    let out = f.hook("b", receive, BIN, "");
    let response: serde_json::Value = serde_json::from_str(&out).unwrap();
    let context = if receive == "cursor-pre" {
        assert_eq!(response["permission"], "allow");
        &response["agent_message"]
    } else {
        assert!(response.get("permission").is_none());
        let hook = &response["hookSpecificOutput"];
        assert_eq!(hook["hookEventName"], "PreToolUse");
        &hook["additionalContext"]
    };
    assert!(context.as_str().unwrap().contains("charge"), "{out}");
    assert_eq!(f.hook("b", receive, BIN, ""), "");
    f.empty();
}

#[test]
fn claude() {
    round_trip("claude-post-edit", "claude-pre-tool");
}

#[test]
fn codex() {
    round_trip("codex-post-apply-patch", "codex-pre-tool");
}

#[test]
fn cursor() {
    round_trip("cursor-post", "cursor-pre");
}

#[test]
fn grok() {
    round_trip("grok-post", "grok-pre");
}

#[test]
fn malformed() {
    assert_eq!(Fixture::new("bad").hook("main", "garbage", BIN, ""), "");
}

#[cfg(unix)]
#[test]
fn detached_scan() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("async");
    f.write("main", "stub", "#!/bin/sh\ntouch started\nsleep 2\n");
    let stub = f.dir("main/stub");
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let start = Instant::now();
    assert_eq!(
        f.hook("main", "claude-post-edit", stub.to_str().unwrap(), "async"),
        ""
    );
    while !f.dir("main/started").exists() && start.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(f.dir("main/started").exists() && start.elapsed() < Duration::from_millis(1500));
}

#[test]
fn claude_late_caller() {
    let f = Fixture::new("late");
    f.worktree("a");
    f.worktree("b");
    f.write("a", "src/billing.ts", BILLING_A);
    assert_eq!(f.hook("a", "claude-post-edit", BIN, ""), "");
    f.empty();
    f.write("b", "src/cart.ts", CART_B);
    assert_eq!(
        f.hook_path("b", "claude-post-edit", BIN, "", "src/cart.ts"),
        ""
    );
    let out = f.hook("b", "claude-pre-tool", BIN, "");
    let response: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(response["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("charge"));
    assert_eq!(f.hook("b", "claude-pre-tool", BIN, ""), "");
}
