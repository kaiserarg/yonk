//! `yonk restack`: rebase a stack of branches onto a moved main, with the
//! Yonk driver active. Real git, temp repos, no network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BASE: &str = "export function add(a: number, b: number): number {
  return a + b;
}
";
const MUL: &str = "
export function mul(a: number, b: number): number {
  return a * b;
}
";
const SUB: &str = "
export function sub(a: number, b: number): number {
  return a - b;
}
";
const NEG: &str = "
export function neg(a: number): number {
  return -a;
}
";
const DIV: &str = "
export function div(a: number, b: number): number {
  return a / b;
}
";

/// A temp repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn isolate(cmd: &mut Command, dir: &Path) {
    cmd.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join(".no-xdg"))
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GIT_AUTHOR_NAME", "yonk-test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "yonk-test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("GIT_EDITOR", "true");
}

impl Repo {
    fn new(name: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("yonk-restack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo")).unwrap();
        let r = Repo(dir);
        r.ok(&["init", "-q", "-b", "main"]);
        r
    }

    fn path(&self) -> PathBuf {
        self.0.join("repo")
    }

    fn git(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new("git");
        cmd.args(args);
        isolate(&mut cmd, &self.path());
        cmd.output().expect("git runs")
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.git(args);
        assert!(
            out.status.success(),
            "git {args:?} failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn yonk(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
        cmd.args(args);
        isolate(&mut cmd, &self.path());
        cmd.output().expect("yonk runs")
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.path().join(rel), text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path().join(rel)).unwrap()
    }

    fn commit(&self, rel: &str, text: &str, msg: &str) {
        self.write(rel, text);
        self.ok(&["add", "-A"]);
        self.ok(&["commit", "-q", "-m", msg]);
    }

    fn tip(&self, rev: &str) -> String {
        self.ok(&["rev-parse", rev])
    }

    fn show(&self, rev: &str, rel: &str) -> String {
        let out = self.git(&["show", &format!("{rev}:{rel}")]);
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// No rebase in progress, nothing modified, one worktree, no temp dirs left.
    fn assert_clean(&self) {
        assert_eq!(self.ok(&["status", "--porcelain"]), "");
        let git_dir = self.path().join(".git");
        assert!(!git_dir.join("rebase-merge").exists());
        assert!(!git_dir.join("rebase-apply").exists());
        let wts = self.ok(&["worktree", "list", "--porcelain"]);
        assert_eq!(wts.matches("worktree ").count(), 1, "{wts}");
        assert!(
            !git_dir.join("worktrees").exists() || {
                std::fs::read_dir(git_dir.join("worktrees"))
                    .unwrap()
                    .next()
                    .is_none()
            }
        );
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn both(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// main: add. Stack b1 (+mul) <- b2 (+sub) <- b3 (+neg), all appending at the
/// end of math.ts. Then main appends div, so every rebase collides at EOF
/// for git's line merge but not for Yonk.
fn stack_repo(name: &str) -> Repo {
    let r = Repo::new(name);
    r.commit("math.ts", BASE, "base");
    r.ok(&["checkout", "-q", "-b", "b1"]);
    r.commit("math.ts", &format!("{BASE}{MUL}"), "b1: mul");
    r.ok(&["checkout", "-q", "-b", "b2"]);
    r.commit("math.ts", &format!("{BASE}{MUL}{SUB}"), "b2: sub");
    r.ok(&["checkout", "-q", "-b", "b3"]);
    r.commit("math.ts", &format!("{BASE}{MUL}{SUB}{NEG}"), "b3: neg");
    r.ok(&["checkout", "-q", "main"]);
    r.commit("math.ts", &format!("{BASE}{DIV}"), "main: div");
    r
}

#[test]
fn restack_three_branch_stack_clean() {
    let r = stack_repo("clean");
    let main = r.tip("main");
    let old: Vec<String> = ["b1", "b2", "b3"].iter().map(|b| r.tip(b)).collect();

    // Plain git conflicts on this stack.
    r.ok(&["checkout", "-q", "b1"]);
    let plain = r.git(&["rebase", "main"]);
    assert!(!plain.status.success(), "plain git rebase should conflict");
    r.ok(&["rebase", "--abort"]);
    assert_eq!(r.tip("b1"), old[0]);

    // Run from the top branch, checked out here: it moves with the work tree.
    r.ok(&["checkout", "-q", "b3"]);
    let out = r.yonk(&["restack", "b1", "b2", "b3"]);
    assert!(out.status.success(), "{}", both(&out));
    let text = stdout(&out);
    assert!(text.contains("rebased"), "{text}");
    assert!(text.contains("nothing was pushed"), "{text}");

    assert_eq!(r.tip("main"), main, "main is never moved");
    assert_eq!(r.tip("b1^"), main);
    assert_eq!(r.tip("b2^"), r.tip("b1"));
    assert_eq!(r.tip("b3^"), r.tip("b2"));
    assert_eq!(r.show("b1", "math.ts"), format!("{BASE}{DIV}{MUL}"));
    assert_eq!(r.show("b2", "math.ts"), format!("{BASE}{DIV}{MUL}{SUB}"));
    assert_eq!(
        r.show("b3", "math.ts"),
        format!("{BASE}{DIV}{MUL}{SUB}{NEG}")
    );
    assert_eq!(r.ok(&["rev-list", "--count", "main..b3"]), "3");
    // Each branch keeps its commit message.
    assert_eq!(r.ok(&["log", "-1", "--format=%s", "b2"]), "b2: sub");
    // The checked-out branch's work tree follows.
    assert_eq!(r.read("math.ts"), format!("{BASE}{DIV}{MUL}{SUB}{NEG}"));
    assert_eq!(r.ok(&["symbolic-ref", "--short", "HEAD"]), "b3");
    r.assert_clean();
    // The old tips are still in the reflog: nothing is lost.
    let reflog = r.ok(&["reflog", "--format=%H", "b1"]);
    assert!(reflog.contains(&old[0]), "{reflog}");

    // Running it again is a no-op.
    let again = r.yonk(&["restack", "--json", "b1", "b2", "b3"]);
    assert!(again.status.success(), "{}", both(&again));
    let v: serde_json::Value = serde_json::from_slice(&again.stdout).unwrap();
    for b in v["branches"].as_array().unwrap() {
        assert_eq!(b["action"], "up-to-date", "{v}");
    }
}

#[test]
fn restack_dry_run_and_stack_discovery_change_nothing() {
    let r = stack_repo("dry");
    r.ok(&["branch", "-q", "--set-upstream-to=main", "b1"]);
    r.ok(&["branch", "-q", "--set-upstream-to=b1", "b2"]);
    r.ok(&["branch", "-q", "--set-upstream-to=b2", "b3"]);
    let before: Vec<String> = ["b1", "b2", "b3"].iter().map(|b| r.tip(b)).collect();

    let out = r.yonk(&["restack", "--stack", "b3", "--dry-run", "--json"]);
    assert!(out.status.success(), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["onto"]["ref"], "main");
    assert_eq!(v["pushed"], false);
    let branches = v["branches"].as_array().unwrap();
    let names: Vec<&str> = branches
        .iter()
        .map(|b| b["branch"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["b1", "b2", "b3"]);
    for b in branches {
        assert_eq!(b["action"], "would-rebase", "{v}");
        assert_eq!(b["commits"], 1, "{v}");
    }

    let text = r.yonk(&["restack", "--dry-run", "b1", "b2", "b3"]);
    assert!(text.status.success(), "{}", both(&text));
    let t = stdout(&text);
    assert!(t.contains("would restack onto main"), "{t}");
    assert_eq!(t.matches("would-rebase").count(), 3, "{t}");

    let after: Vec<String> = ["b1", "b2", "b3"].iter().map(|b| r.tip(b)).collect();
    assert_eq!(before, after);
    r.assert_clean();
}

#[test]
fn restack_stops_on_real_conflict() {
    // b2 and main both rewrite add(): a real conflict.
    let r = Repo::new("conflict");
    r.commit("math.ts", BASE, "base");
    r.ok(&["checkout", "-q", "-b", "b1"]);
    r.commit("math.ts", &format!("{BASE}{MUL}"), "b1: mul");
    r.ok(&["checkout", "-q", "-b", "b2"]);
    let b2_add = BASE.replace("a + b", "a + b + 0");
    r.commit("math.ts", &format!("{b2_add}{MUL}"), "b2: tweak add");
    r.ok(&["checkout", "-q", "-b", "b3"]);
    r.commit("math.ts", &format!("{b2_add}{MUL}{NEG}"), "b3: neg");
    r.ok(&["checkout", "-q", "main"]);
    let main_add = BASE.replace("a + b", "b + a");
    r.commit("math.ts", &format!("{main_add}{DIV}"), "main: swap add");
    let main = r.tip("main");
    let (old_b2, old_b3) = (r.tip("b2"), r.tip("b3"));

    let out = r.yonk(&["restack", "--json", "b1", "b2", "b3"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "conflict");
    let c = &v["conflict"];
    assert_eq!(c["branch"], "b2");
    assert_eq!(c["subject"], "b2: tweak add");
    assert_eq!(c["files"][0]["path"], "math.ts");
    assert_eq!(c["files"][0]["entities"][0]["name"], "add", "{v}");
    assert_eq!(c["files"][0]["entities"][0]["kind"], "function", "{v}");
    let actions: Vec<&str> = v["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["rebased", "conflict", "pending"]);

    // Clean and resumable: b1 restacked whole, b2 and b3 untouched, no
    // rebase or temp worktree left behind, our checkout unchanged.
    assert_eq!(r.tip("b1^"), main);
    assert_eq!(r.tip("b2"), old_b2);
    assert_eq!(r.tip("b3"), old_b3);
    assert_eq!(r.ok(&["symbolic-ref", "--short", "HEAD"]), "main");
    r.assert_clean();

    // The text report names the file and entity.
    let text = r.yonk(&["restack", "b1", "b2", "b3"]);
    assert_eq!(text.status.code(), Some(1));
    let t = stdout(&text);
    assert!(t.contains("math.ts: function add"), "{t}");
    assert!(t.contains("git rebase --onto b1"), "{t}");
    r.assert_clean();

    // Resume: resolve b2 by hand with the printed command, then run again.
    let resume = c["resume"][1].as_str().unwrap();
    let args: Vec<&str> = resume.split_whitespace().skip(1).collect();
    let manual = r.git(&args);
    assert!(
        !manual.status.success(),
        "the manual rebase stops on the conflict"
    );
    let resolved_add = BASE.replace("a + b", "b + a + 0");
    r.write("math.ts", &format!("{resolved_add}{DIV}{MUL}"));
    r.ok(&["add", "math.ts"]);
    r.ok(&["rebase", "--continue"]);
    r.ok(&["checkout", "-q", "main"]);

    let out = r.yonk(&["restack", "--json", "b1", "b2", "b3"]);
    assert!(out.status.success(), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let b3 = &v["branches"][2];
    assert_eq!(b3["action"], "rebased", "{v}");
    assert_eq!(
        b3["upstream"],
        old_b2.as_str(),
        "found via b2's reflog: {v}"
    );
    assert_eq!(r.tip("b3^"), r.tip("b2"));
    assert_eq!(r.ok(&["rev-list", "--count", "b2..b3"]), "1");
    assert_eq!(
        r.show("b3", "math.ts"),
        format!("{resolved_add}{DIV}{MUL}{NEG}")
    );
    r.assert_clean();
}

#[test]
fn restack_refuses_unsafe_states_without_changing_anything() {
    let r = stack_repo("refuse");
    let before: Vec<String> = ["b1", "b2", "b3"].iter().map(|b| r.tip(b)).collect();
    let unchanged = |r: &Repo| {
        let now: Vec<String> = ["b1", "b2", "b3"].iter().map(|b| r.tip(b)).collect();
        assert_eq!(now, before);
    };

    // A branch checked out in another worktree.
    let other = r.0.join("other");
    r.ok(&["worktree", "add", "-q", other.to_str().unwrap(), "b2"]);
    let out = r.yonk(&["restack", "b1", "b2", "b3"]);
    assert_eq!(out.status.code(), Some(2), "{}", both(&out));
    assert!(both(&out).contains("another worktree"), "{}", both(&out));
    unchanged(&r);
    r.ok(&["worktree", "remove", other.to_str().unwrap()]);

    // The current branch with uncommitted changes.
    r.ok(&["checkout", "-q", "b3"]);
    r.write("math.ts", "dirty\n");
    let out = r.yonk(&["restack", "b1", "b2", "b3"]);
    assert_eq!(out.status.code(), Some(2), "{}", both(&out));
    assert!(both(&out).contains("uncommitted"), "{}", both(&out));
    assert_eq!(r.read("math.ts"), "dirty\n");
    unchanged(&r);
    r.ok(&["checkout", "-q", "--", "math.ts"]);
    r.ok(&["checkout", "-q", "main"]);

    // Bad input: unknown branch, duplicate, not a stack base.
    for args in [
        vec!["restack", "b1", "nope"],
        vec!["restack", "b1", "b1"],
        vec!["restack", "--onto", "nope", "b1"],
        vec!["restack"],
    ] {
        let out = r.yonk(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", both(&out));
        unchanged(&r);
    }

    // A rebase that fails for another reason (a pre-rebase hook) aborts
    // cleanly: nothing moved, no temp worktree left.
    let hook = r.path().join(".git/hooks/pre-rebase");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = r.yonk(&["restack", "b1", "b2", "b3"]);
    assert_eq!(out.status.code(), Some(2), "{}", both(&out));
    unchanged(&r);
    r.assert_clean();
}

// ---------------------------------------------------------------------------
// Squash-merged parents (bead yonk-6pc6, docs/bench/STACKED_PR_RESTACK.md).

const CONFIG_A1: &str = "export default {
  // Workaround until the server compresses responses itself.
  compress: false,
  port: 1,
};
";
const CONFIG_A2: &str = "export default {
  // Workaround until the server compresses responses itself.
  compress: false,
  port: 2,
};
";
/// Theirs: the stacked branch removed the workaround on purpose.
const CONFIG_B: &str = "export default {
  port: 2,
};
";

/// main: add. Parent `a`: a1 (+mul, +config.ts), then a2 (port 2). Stacked
/// `b`: b1 (+sub) on a1, a "Merge previous slice" merge of a2, then b2,
/// which deletes the `compress: false` workaround. Then `a` is squash-merged
/// into main, and main adds an unrelated file.
fn squashed_parent_repo(name: &str) -> Repo {
    let r = Repo::new(name);
    r.commit("math.ts", BASE, "base");
    r.ok(&["checkout", "-q", "-b", "a"]);
    r.write("config.ts", CONFIG_A1);
    r.commit("math.ts", &format!("{BASE}{MUL}"), "a1: mul");
    r.ok(&["checkout", "-q", "-b", "b"]);
    r.commit("math.ts", &format!("{BASE}{MUL}{SUB}"), "b1: sub");
    r.ok(&["checkout", "-q", "a"]);
    r.commit("config.ts", CONFIG_A2, "a2: port 2");
    r.ok(&["checkout", "-q", "b"]);
    r.ok(&[
        "merge",
        "-q",
        "--no-edit",
        "-m",
        "Merge previous slice",
        "a",
    ]);
    r.commit("config.ts", CONFIG_B, "b2: compress responses");
    r.ok(&["checkout", "-q", "main"]);
    r.ok(&["merge", "-q", "--squash", "a"]);
    r.ok(&["commit", "-q", "-m", "a (#1)"]);
    r.commit("notes.txt", "release notes\n", "main: notes");
    r
}

#[test]
fn restack_over_a_squash_merged_parent_is_one_merge_over_its_tip() {
    let r = squashed_parent_repo("squash");
    let main = r.tip("main");
    let (old_a, old_b) = (r.tip("a"), r.tip("b"));

    // Dry run: `a` is already in main; `b` would merge over a's tip (a2,
    // found past the merge commit), with its 3 commits after it.
    let out = r.yonk(&["restack", "--dry-run", "--json", "a", "b"]);
    assert!(out.status.success(), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["branches"][0]["action"], "absorbed", "{v}");
    assert_eq!(v["branches"][1]["action"], "would-squash-restack", "{v}");
    assert_eq!(v["branches"][1]["squash_parent"], old_a.as_str(), "{v}");
    assert_eq!(v["branches"][1]["commits"], 3, "{v}");
    assert_eq!((r.tip("a"), r.tip("b")), (old_a.clone(), old_b.clone()));

    // Only the stacked branch, straight onto main (the common case once the
    // parent's branch is deleted).
    let out = r.yonk(&["restack", "--json", "b"]);
    assert!(out.status.success(), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["check"].is_null(), "{v}");
    let b = &v["branches"][0];
    assert_eq!(b["action"], "squash-restacked", "{v}");
    assert_eq!(b["squash_parent"], old_a.as_str(), "{v}");
    assert_eq!(b["old_tip"], old_b.as_str());

    // One commit on top of main, never moving main or the parent.
    assert_eq!(r.tip("main"), main);
    assert_eq!(r.tip("a"), old_a);
    assert_eq!(r.tip("b^"), main);
    assert_eq!(r.ok(&["rev-list", "--count", "main..b"]), "1");
    assert_eq!(r.show("b", "math.ts"), format!("{BASE}{MUL}{SUB}"));
    assert_eq!(r.show("b", "notes.txt"), "release notes\n");
    // The workaround the stacked branch removed stays removed: a one-sided
    // deletion over the parent's tip, not a nested insertion to keep.
    assert_eq!(r.show("b", "config.ts"), CONFIG_B);
    assert!(!r.show("b", "config.ts").contains("compress"));
    let msg = r.ok(&["log", "-1", "--format=%B", "b"]);
    assert!(msg.contains(&old_a), "{msg}");
    assert!(
        msg.contains("b1: sub") && msg.contains("b2: compress responses"),
        "{msg}"
    );
    assert!(
        !msg.contains("a1: mul"),
        "the parent's commits are not b's: {msg}"
    );
    r.assert_clean();

    // The same with the parent listed: it is reported and left alone.
    let out = r.yonk(&["restack", "a", "b"]);
    assert!(out.status.success(), "{}", both(&out));
    let t = stdout(&out);
    assert!(t.contains("absorbed"), "{t}");
    assert!(t.contains("up-to-date"), "{t}");
    assert_eq!(r.tip("a"), old_a);
    r.assert_clean();
}

#[test]
fn restack_with_the_parent_listed_restacks_the_child_over_its_tip() {
    let r = squashed_parent_repo("squash-both");
    let (main, old_a) = (r.tip("main"), r.tip("a"));
    r.ok(&["checkout", "-q", "b"]);
    let out = r.yonk(&["restack", "--json", "a", "b"]);
    assert!(out.status.success(), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let actions: Vec<&str> = v["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["absorbed", "squash-restacked"], "{v}");
    assert_eq!(r.tip("a"), old_a);
    assert_eq!(r.tip("b^"), main);
    // Checked out here: the work tree follows.
    assert_eq!(r.read("config.ts"), CONFIG_B);
    assert_eq!(r.ok(&["symbolic-ref", "--short", "HEAD"]), "b");
    r.assert_clean();
}

/// `b` gains a caller of `add`; main then renames `add` to `plus` (a BASE
/// function, away from the parent's lines).
fn broken_caller_repo(name: &str) -> Repo {
    let r = squashed_parent_repo(name);
    r.ok(&["checkout", "-q", "b"]);
    r.commit(
        "use.ts",
        "import { add } from \"./math\";\nexport const three = add(1, 2);\n",
        "b3: use add",
    );
    r.ok(&["checkout", "-q", "main"]);
    let renamed = BASE.replace("function add", "function plus");
    r.commit("math.ts", &format!("{renamed}{MUL}"), "main: rename add");
    r
}

fn restack_check_failed_json(r: &Repo, args: &[&str]) -> serde_json::Value {
    let out = r.yonk(args);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn restack_over_a_squash_merged_parent_stops_on_a_semantic_break() {
    let r = broken_caller_repo("squash-break");
    let (main, old_a, old_b) = (r.tip("main"), r.tip("a"), r.tip("b"));

    let dry = r.yonk(&["restack", "--dry-run", "--json", "b"]);
    let v: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(v["branches"][0]["action"], "would-squash-restack", "{v}");

    let v = restack_check_failed_json(&r, &["restack", "--json", "b"]);
    assert_eq!(v["status"], "check-failed", "{v}");
    assert_eq!(v["branches"][0]["action"], "check-failed", "{v}");
    assert!(v["branches"][0]["new_tip"].is_null(), "{v}");
    let findings = v["check"]["findings"].as_array().unwrap();
    assert!(!findings.is_empty(), "{v}");
    assert!(
        findings
            .iter()
            .any(|f| f["symbol"] == "add"
                || f["message"].as_str().is_some_and(|m| m.contains("add"))),
        "{v}"
    );
    assert_eq!(v["check"]["branch"], "b");
    assert!(v["check"]["commit"].is_string());
    assert_eq!(
        (r.tip("b"), r.tip("main"), r.tip("a")),
        (old_b, main, old_a)
    );
    r.assert_clean();

    let out = r.yonk(&["restack", "b"]);
    assert_eq!(out.status.code(), Some(1));
    let text = both(&out);
    assert!(
        text.contains("check failed") && text.contains("left unchanged"),
        "{text}"
    );
    r.assert_clean();
}

#[test]
fn restack_check_failure_leaves_the_branches_above_pending() {
    let r = broken_caller_repo("squash-break-above");
    r.ok(&["checkout", "-q", "-b", "c", "b"]);
    r.commit("c.txt", "c\n", "c1");
    r.ok(&["checkout", "-q", "main"]);
    let (old_b, old_c) = (r.tip("b"), r.tip("c"));

    let v = restack_check_failed_json(&r, &["restack", "--json", "b", "c"]);
    assert_eq!(v["branches"][0]["action"], "check-failed", "{v}");
    assert_eq!(v["branches"][1]["action"], "pending", "{v}");
    assert_eq!((r.tip("b"), r.tip("c")), (old_b, old_c));
    r.assert_clean();
}

#[test]
fn restack_falls_back_when_main_changed_the_parents_lines_after_the_squash() {
    // After the squash, main changes the parent's config: no commit of `b`
    // is absorbed any more, so nothing is merged over a guessed base. The
    // restack replays commits as before and stops on the conflict.
    let r = squashed_parent_repo("squash-changed");
    r.commit(
        "config.ts",
        &CONFIG_A2.replace("port: 2", "port: 3"),
        "main: port 3",
    );
    let old_b = r.tip("b");

    let dry = r.yonk(&["restack", "--dry-run", "--json", "b"]);
    assert!(dry.status.success(), "{}", both(&dry));
    let v: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(v["branches"][0]["action"], "would-rebase", "{v}");
    assert_eq!(v["branches"][0]["squash_parent"], serde_json::Value::Null);

    let out = r.yonk(&["restack", "--json", "b"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "conflict", "{v}");
    assert_eq!(v["branches"][0]["squash_parent"], serde_json::Value::Null);
    assert_eq!(r.tip("b"), old_b, "left untouched");
    r.assert_clean();
}

#[test]
fn restack_over_a_squash_merged_parent_stops_on_a_real_conflict() {
    // main absorbs a's tip but then rewrites add(), which b also rewrites:
    // the one merge over a's tip conflicts in add, and b is left as it was.
    let r = squashed_parent_repo("squash-conflict");
    // (The signature line, not the body: a body edit next to the appended
    // mul lets git's own line merge misalign the closing braces, and then
    // nothing is absorbed at all.)
    let main_add = BASE.replace("number {", "number /* main */ {");
    r.commit("math.ts", &format!("{main_add}{MUL}"), "main: tag add");
    r.ok(&["checkout", "-q", "b"]);
    let b_add = BASE.replace("number {", "number /* b */ {");
    r.commit("math.ts", &format!("{b_add}{MUL}{SUB}"), "b3: tweak add");
    r.ok(&["checkout", "-q", "main"]);
    let (old_a, old_b) = (r.tip("a"), r.tip("b"));

    let out = r.yonk(&["restack", "--json", "b"]);
    assert_eq!(out.status.code(), Some(1), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["branches"][0]["action"], "conflict", "{v}");
    assert_eq!(v["branches"][0]["squash_parent"], old_a.as_str(), "{v}");
    let c = &v["conflict"];
    assert_eq!(c["branch"], "b");
    assert_eq!(c["commit"], old_b.as_str());
    assert_eq!(c["files"][0]["path"], "math.ts", "{v}");
    assert_eq!(c["files"][0]["entities"][0]["name"], "add", "{v}");
    assert_eq!(
        c["resume"][1],
        format!("git rebase --onto main {old_a} b").as_str(),
        "{v}"
    );
    assert_eq!(r.tip("b"), old_b);
    r.assert_clean();
}

#[test]
fn restack_keeps_rebasing_when_main_cherry_picked_a_commit() {
    // main cherry-picked b's first commit: that commit is absorbed, but as
    // the same patch, so the rebase skips it and b keeps its own commits
    // instead of being squashed into one merge.
    let r = Repo::new("cherry");
    r.commit("math.ts", BASE, "base");
    r.ok(&["checkout", "-q", "-b", "b"]);
    r.commit("mul.ts", MUL, "b1: mul");
    let b1 = r.tip("b");
    r.commit("sub.ts", SUB, "b2: sub");
    r.ok(&["checkout", "-q", "main"]);
    r.commit("notes.txt", "notes\n", "main: notes");
    r.ok(&["cherry-pick", &b1]);
    let main = r.tip("main");

    let out = r.yonk(&["restack", "--json", "b"]);
    assert!(out.status.success(), "{}", both(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["branches"][0]["action"], "rebased", "{v}");
    assert_eq!(v["branches"][0]["squash_parent"], serde_json::Value::Null);
    assert_eq!(r.tip("b^"), main);
    assert_eq!(r.ok(&["log", "-1", "--format=%s", "b"]), "b2: sub");
    assert_eq!(r.show("b", "sub.ts"), SUB);
    r.assert_clean();
}
