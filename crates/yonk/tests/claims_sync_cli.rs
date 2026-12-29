//! `yonk claim --sync` / `yonk who --sync`: two clones of one bare remote
//! (each its own "machine" with its own local board) see each other's claims
//! through `refs/yonk/claims`. No network: the remote is a local bare repo.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use test_support::TempDir;

/// Exit code `yonk claim` uses when another agent holds an overlapping claim.
const EXIT_CONFLICT: i32 = 4;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git is installed");
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// A bare remote plus clones under one temp dir, removed on drop.
struct World(TempDir);

impl World {
    fn new(name: &str) -> Self {
        let root = TempDir::new(&format!("claims-sync-cli-{name}"));
        git(&root, &["init", "--quiet", "--bare", "remote.git"]);
        World(root)
    }

    /// A new clone (`git init` + `origin` pointing at the bare remote).
    fn clone(&self, name: &str) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "--quiet"]);
        let url = self.0.join("remote.git");
        git(&dir, &["remote", "add", "origin", url.to_str().unwrap()]);
        dir
    }
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .output()
        .expect("run yonk")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("yonk exited normally")
}

fn ok(o: &Output) {
    assert_eq!(code(o), 0, "stdout: {}\nstderr: {}", stdout(o), stderr(o));
}

#[test]
fn a_synced_claim_is_visible_from_another_clone() {
    let w = World::new("visible");
    let a = w.clone("a");
    let b = w.clone("b");

    let o = yonk(
        &a,
        &["claim", "--sync", "--agent", "alice", "src/a.ts::foo"],
    );
    ok(&o);
    assert!(
        stdout(&o).contains("synced claims with origin"),
        "{}",
        stdout(&o)
    );

    // Without --sync, b only sees its own (empty) board.
    let o = yonk(&b, &["who"]);
    ok(&o);
    assert!(stdout(&o).contains("no live claims"), "{}", stdout(&o));

    let o = yonk(&b, &["who", "--sync"]);
    ok(&o);
    assert!(
        stdout(&o).contains("src/a.ts::foo  alice"),
        "{}",
        stdout(&o)
    );
    assert!(!stderr(&o).contains("warning"), "{}", stderr(&o));

    // JSON output and a target filter work with --sync too.
    let o = yonk(&b, &["who", "--sync", "--json", "src/a.ts"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("valid JSON");
    let s = v.to_string();
    assert!(s.contains("alice") && s.contains("src/a.ts"), "{s}");
    let o = yonk(&b, &["who", "--sync", "--json", "src/other.ts"]);
    ok(&o);
    assert!(!stdout(&o).contains("alice"), "{}", stdout(&o));
}

#[test]
fn remote_implies_sync_and_picks_the_remote() {
    let w = World::new("remote");
    let a = w.clone("a");
    let b = w.clone("b");
    let url = w.0.join("remote.git");
    git(&a, &["remote", "add", "team", url.to_str().unwrap()]);
    // b's origin is unreachable; only `team` works.
    git(
        &b,
        &[
            "remote",
            "set-url",
            "origin",
            "/nonexistent/yonk-remote.git",
        ],
    );
    git(&b, &["remote", "add", "team", url.to_str().unwrap()]);

    let o = yonk(
        &a,
        &["claim", "--remote", "team", "--agent", "alice", "src/a.py"],
    );
    ok(&o);
    assert!(
        stdout(&o).contains("synced claims with team"),
        "{}",
        stdout(&o)
    );

    let o = yonk(&b, &["who", "--remote", "team"]);
    ok(&o);
    assert!(stdout(&o).contains("src/a.py  alice"), "{}", stdout(&o));
}

#[test]
fn an_overlapping_remote_claim_blocks_unless_forced() {
    let w = World::new("conflict");
    let a = w.clone("a");
    let b = w.clone("b");
    ok(&yonk(
        &a,
        &["claim", "--sync", "--agent", "alice", "src/a.go::Run"],
    ));

    // Whole-file claim overlaps alice's symbol claim on another machine.
    let o = yonk(&b, &["claim", "--sync", "--agent", "bob", "src/a.go"]);
    assert_eq!(code(&o), EXIT_CONFLICT, "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).contains("overlap: src/a.go::Run  alice"),
        "{}",
        stderr(&o)
    );
    assert!(!stdout(&o).contains("claimed"), "{}", stdout(&o));
    // Nothing was written locally or pushed.
    let o = yonk(&a, &["who", "--sync"]);
    assert!(!stdout(&o).contains("bob"), "{}", stdout(&o));

    // A non-overlapping claim goes through.
    ok(&yonk(
        &b,
        &["claim", "--sync", "--agent", "bob", "src/b.go"],
    ));

    // --force claims anyway and still reports the overlap.
    let o = yonk(
        &b,
        &["claim", "--sync", "--force", "--agent", "bob", "src/a.go"],
    );
    ok(&o);
    assert!(
        stderr(&o).contains("overlap: src/a.go::Run  alice"),
        "{}",
        stderr(&o)
    );
    let o = yonk(&a, &["who", "--sync", "src/a.go"]);
    ok(&o);
    assert!(stdout(&o).contains("src/a.go  bob"), "{}", stdout(&o));
    assert!(
        stdout(&o).contains("src/a.go::Run  alice"),
        "{}",
        stdout(&o)
    );

    // Now bob's whole-file claim blocks alice too.
    let o = yonk(
        &a,
        &["claim", "--sync", "--agent", "alice", "src/a.go::Stop"],
    );
    assert_eq!(code(&o), EXIT_CONFLICT, "stderr: {}", stderr(&o));

    // The same agent re-claiming its own synced target is not a conflict.
    ok(&yonk(
        &a,
        &["claim", "--sync", "--agent", "alice", "src/c.go"],
    ));
    ok(&yonk(
        &a,
        &["claim", "--sync", "--agent", "alice", "src/c.go"],
    ));
}

#[test]
fn a_synced_release_leaves_the_remote() {
    let w = World::new("release");
    let a = w.clone("a");
    let b = w.clone("b");
    ok(&yonk(
        &a,
        &["claim", "--sync", "--agent", "alice", "src/a.ts"],
    ));
    assert!(stdout(&yonk(&b, &["who", "--sync"])).contains("alice"));

    let o = yonk(&a, &["claim", "--sync", "--release", "--agent", "alice"]);
    ok(&o);
    assert!(stdout(&o).contains("released 1 claim(s)"), "{}", stdout(&o));

    let o = yonk(&b, &["who", "--sync"]);
    ok(&o);
    assert!(stdout(&o).contains("no live claims"), "{}", stdout(&o));
    ok(&yonk(
        &b,
        &["claim", "--sync", "--agent", "bob", "src/a.ts"],
    ));
}

#[test]
fn offline_sync_warns_and_falls_back_to_local_and_cached_claims() {
    let w = World::new("offline");
    let a = w.clone("a");
    let b = w.clone("b");
    ok(&yonk(
        &a,
        &["claim", "--sync", "--agent", "alice", "src/a.ts"],
    ));
    ok(&yonk(&b, &["who", "--sync"])); // caches alice's claim in b

    // The remote goes away.
    git(
        &b,
        &[
            "remote",
            "set-url",
            "origin",
            "/nonexistent/yonk-remote.git",
        ],
    );

    // Claiming still works locally, with a warning, exit 0.
    let o = yonk(&b, &["claim", "--sync", "--agent", "bob", "src/b.ts"]);
    ok(&o);
    assert!(
        stdout(&o).contains("claimed src/b.ts as bob"),
        "{}",
        stdout(&o)
    );
    assert!(
        stderr(&o).contains("warning: claims sync with origin failed"),
        "{}",
        stderr(&o)
    );

    // The cached remote claim still blocks an overlapping claim offline.
    let o = yonk(&b, &["claim", "--sync", "--agent", "bob", "src/a.ts"]);
    assert_eq!(code(&o), EXIT_CONFLICT, "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).contains("overlap: src/a.ts  alice"),
        "{}",
        stderr(&o)
    );

    // `who --sync` shows local plus cached claims with a warning.
    let o = yonk(&b, &["who", "--sync"]);
    ok(&o);
    assert!(stdout(&o).contains("src/b.ts  bob"), "{}", stdout(&o));
    assert!(stdout(&o).contains("src/a.ts  alice"), "{}", stdout(&o));
    assert!(stderr(&o).contains("warning:"), "{}", stderr(&o));

    // A release offline is kept locally with a warning.
    let o = yonk(&b, &["claim", "--sync", "--release", "--agent", "bob"]);
    ok(&o);
    assert!(stderr(&o).contains("kept locally only"), "{}", stderr(&o));
}

#[test]
fn json_claims_with_sync_keep_stdout_one_document() {
    let w = World::new("json");
    let a = w.clone("a");
    let b = w.clone("b");

    let o = yonk(
        &a,
        &["claim", "--sync", "--json", "--agent", "alice", "src/a.ts"],
    );
    ok(&o);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("one JSON document");
    assert_eq!(v["schema"], "yonk/claim");
    assert_eq!(v["claimed"], true);
    assert!(
        stderr(&o).contains("synced claims with origin"),
        "{}",
        stderr(&o)
    );

    // A teammate's overlapping claim, seen only through the remote: JSON, exit 4.
    let o = yonk(
        &b,
        &[
            "claim",
            "--sync",
            "--json",
            "--agent",
            "bob",
            "src/a.ts::foo",
        ],
    );
    assert_eq!(code(&o), EXIT_CONFLICT, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("one JSON document");
    assert_eq!(v["schema"], "yonk/claim");
    assert_eq!(v["claimed"], false);
    assert!(v["conflicts"].to_string().contains("alice"), "{v}");

    let o = yonk(
        &a,
        &["claim", "--sync", "--json", "--agent", "alice", "--release"],
    );
    ok(&o);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("one JSON document");
    assert_eq!(v["action"], "release");
}
