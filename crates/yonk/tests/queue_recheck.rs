//! `yonk queue recheck` on histories made by `yonk queue run`: same, changed by
//! hand, squashed, a head that is gone, and a shallow clone.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const APP: &str =
    "export function f() {\n  return 1;\n}\n\nexport function g() {\n  return 2;\n}\n";

fn hermetic(cmd: &mut Command) -> &mut Command {
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        cmd.env_remove(var);
    }
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
}

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    /// `main` holds `app.ts`; the work tree is on `scratch`.
    fn new(name: &str) -> Repo {
        let base = std::env::temp_dir().join(format!(
            "yonk-queue-recheck-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo")).unwrap();
        let repo = Repo(base);
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write("app.ts", APP);
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "init"]);
        repo.git(&["checkout", "-q", "-b", "scratch"]);
        repo
    }

    fn dir(&self) -> PathBuf {
        self.0.join("repo")
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.dir().join(file), text).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.dir(), args)
    }

    /// Queue a branch off main with `app.ts` changed by `edit`, and land it.
    fn land(&self, pr: u64, edit: impl Fn(&str) -> String, method: &str) -> String {
        self.git(&["checkout", "-q", "-B", &format!("pr{pr}"), "main"]);
        let text = std::fs::read_to_string(self.dir().join("app.ts")).unwrap();
        self.write("app.ts", &edit(&text));
        self.git(&["commit", "-q", "-am", &format!("pr {pr}")]);
        let head = self.git(&["rev-parse", "HEAD"]).trim().to_string();
        self.git(&["checkout", "-q", "scratch"]);
        let n = pr.to_string();
        ok(&yonk(&self.dir(), &["queue", "enqueue", "--pr", &n, "--head", &head]));
        ok(&yonk(
            &self.dir(),
            &["queue", "run", "--method", method, "--test-cmd", "true"],
        ));
        head
    }

    /// Replace the tip of main with its tree changed by `edit`, message and
    /// parents kept: a landing changed by hand after the merge.
    fn change_by_hand(&self, edit: impl Fn(&str) -> String) {
        self.git(&["checkout", "-q", "main"]);
        let text = std::fs::read_to_string(self.dir().join("app.ts")).unwrap();
        self.write("app.ts", &edit(&text));
        self.git(&["add", "-A"]);
        let tree = self.git(&["write-tree"]);
        let parents = self.git(&["log", "-1", "--format=%P"]);
        let message = self.git(&["log", "-1", "--format=%B"]);
        let mut args = vec!["commit-tree", tree.trim(), "-m", message.trim_end()];
        for parent in parents.split_whitespace() {
            args.extend(["-p", parent]);
        }
        let commit = self.git(&args);
        self.git(&["update-ref", "refs/heads/main", commit.trim()]);
        self.git(&["checkout", "-q", "-f", "scratch"]);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    let out = hermetic(cmd.args(args).current_dir(dir)).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    hermetic(cmd.args(args).current_dir(dir)).output().unwrap()
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// `queue recheck --json`: the exit code and the document.
fn recheck(dir: &Path, extra: &[&str]) -> (i32, Value) {
    let out = yonk(dir, &[&["queue", "recheck", "--json"], extra].concat());
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let doc = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("{e}: {text}{}", String::from_utf8_lossy(&out.stderr)));
    (out.status.code().unwrap(), doc)
}

fn add(name: &str) -> impl Fn(&str) -> String + '_ {
    move |text| format!("{text}\nexport function {name}() {{\n  return 3;\n}}\n")
}

#[test]
fn a_landing_built_right_is_the_same_and_one_changed_by_hand_is_not() {
    let repo = Repo::new("hand");
    repo.land(1, add("one"), "merge");
    repo.land(2, add("two"), "merge");
    let refs = repo.git(&["for-each-ref"]);
    let (code, doc) = recheck(&repo.dir(), &[]);
    assert_eq!(code, 0, "{doc}");
    assert_eq!((doc["same"].as_u64(), doc["differs"].as_bool()), (Some(2), Some(false)));
    assert_eq!(repo.git(&["for-each-ref"]), refs);
    assert_eq!(repo.git(&["status", "--porcelain"]), "");

    repo.change_by_hand(|t| t.replace("return 2;", "return 20;"));
    let (code, doc) = recheck(&repo.dir(), &[]);
    assert_eq!(code, 1, "{doc}");
    let newest = &doc["landings"][0];
    assert_eq!((newest["pr"].as_u64(), newest["status"].as_str()), (Some(2), Some("other_text")));
    assert_eq!(newest["files"][0]["path"], "app.ts");
    assert_eq!(newest["files"][0]["entities"][0], "g");
    // Git's line merge is clean too, and main holds something else.
    assert_eq!(newest["line_merge"][0]["path"], "app.ts");
    assert_eq!(doc["landings"][1]["status"], "same");

    // The command it names shows the change.
    let command = newest["files"][0]["command"].as_str().unwrap();
    let args: Vec<&str> = command.split(' ').map(|a| a.trim_matches('\'')).collect();
    let shown = repo.git(&args[1..]);
    assert!(shown.contains("+  return 20;"), "{shown}");

    let out = yonk(&repo.dir(), &["queue", "recheck"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("DIFFERS #2 "), "{text}");
    assert!(text.contains("app.ts: g\n") && text.contains("git diff "), "{text}");
    assert!(text.contains("2 landings: 1 same, 0 now a conflict, 1 another text, 0 can't say"));

    // Only what is after a commit.
    let first = doc["landings"][1]["commit"].as_str().unwrap();
    let (_, later) = recheck(&repo.dir(), &["--since", first]);
    assert_eq!(later["landings"].as_array().unwrap().len(), 1, "{later}");
    let (code, _) = recheck(&repo.dir(), &["--since", "2001-01-01"]);
    assert_eq!(code, 1);
    // Not a date and no commit: an error, not "nothing differs".
    let out = yonk(&repo.dir(), &["queue", "recheck", "--since", "0123abc"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");

    // Each landing says which yonk built it.
    let (_, none) = recheck(&repo.dir(), &["--only-version", "no-such-version"]);
    assert_eq!(none["landings"].as_array().unwrap().len(), 0);
    let (_, all) = recheck(&repo.dir(), &["--only-version", env!("CARGO_PKG_VERSION")]);
    assert_eq!(all["landings"].as_array().unwrap().len(), 2, "{all}");
}

#[test]
fn a_landing_that_would_conflict_now_says_so() {
    let repo = Repo::new("conflict");
    for (branch, number) in [("a", "10"), ("b", "11")] {
        repo.git(&["checkout", "-q", "-B", branch, "main"]);
        repo.write("app.ts", &APP.replace("return 1;", &format!("return {number};")));
        repo.git(&["commit", "-q", "-am", branch]);
    }
    let (a, b) = (repo.git(&["rev-parse", "a"]), repo.git(&["rev-parse", "b"]));
    let tree = repo.git(&["rev-parse", "a^{tree}"]);
    // As if an older version had merged it.
    let merge = repo.git(&[
        "commit-tree",
        tree.trim(),
        "-p",
        a.trim(),
        "-p",
        b.trim(),
        "-m",
        "Merge PR #9 (yonk queue)",
    ]);
    repo.git(&["checkout", "-q", "scratch"]);
    repo.git(&["update-ref", "refs/heads/main", merge.trim()]);
    let (code, doc) = recheck(&repo.dir(), &[]);
    assert_eq!(code, 1, "{doc}");
    assert_eq!(doc["landings"][0]["status"], "now_conflict");
    assert_eq!(doc["landings"][0]["files"][0]["entities"][0], "f");
}

#[test]
fn a_squash_landing_is_rechecked_until_its_head_is_gone() {
    let repo = Repo::new("squash");
    let head = repo.land(1, add("one"), "squash");
    // Built on the first head: merged as if that had been merged.
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["checkout", "-q", "scratch"]);
    repo.land(2, add("two"), "squash");
    let (code, doc) = recheck(&repo.dir(), &[]);
    assert_eq!((code, doc["same"].as_u64()), (0, Some(2)), "{doc}");
    assert_eq!(doc["landings"][0]["method"], "squash");

    repo.git(&["branch", "-q", "-D", "pr1"]);
    repo.git(&["update-ref", "-d", "ORIG_HEAD"]);
    repo.git(&["reflog", "expire", "--expire=now", "--all"]);
    // The queue's own refs may hold it still.
    for name in repo.git(&["for-each-ref", "--format=%(refname)", "refs/yonk"]).lines() {
        repo.git(&["update-ref", "-d", name]);
    }
    repo.git(&["gc", "-q", "--prune=now"]);
    let (code, doc) = recheck(&repo.dir(), &[]);
    assert_eq!(code, 0, "{doc}");
    let oldest = &doc["landings"][1];
    assert_eq!(oldest["status"], "cant_say", "{doc}");
    let reason = oldest["reason"].as_str().unwrap();
    assert!(reason.contains("head is gone") && reason.contains(&head), "{reason}");
    assert_eq!(doc["cant_say"].as_u64().unwrap() + doc["same"].as_u64().unwrap(), 2);
    let text = ok(&yonk(&repo.dir(), &["queue", "recheck"]));
    assert!(text.contains("CAN'T SAY #1 "), "{text}");
}

#[test]
fn a_shallow_clone_never_says_same_without_the_history() {
    let repo = Repo::new("shallow");
    repo.land(1, add("one"), "merge");
    repo.land(2, add("two"), "merge");
    let url = format!("file://{}", repo.dir().display());
    let clone = repo.0.join("shallow");
    git(
        &repo.0,
        &["clone", "-q", "--depth", "1", &url, clone.to_str().unwrap()],
    );
    git(&clone, &["fetch", "-q", "--depth", "1", "origin", "main:refs/heads/main", "--update-head-ok"]);
    let (code, doc) = recheck(&clone, &[]);
    assert_eq!(code, 0, "{doc}");
    assert_eq!(doc["history_cut"], true);
    assert_eq!((doc["same"].as_u64(), doc["cant_say"].as_u64()), (Some(0), Some(1)), "{doc}");
    let reason = doc["landings"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("shallow clone"), "{reason}");
}
