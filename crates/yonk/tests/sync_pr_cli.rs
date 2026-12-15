//! `yonk sync-pr` (bead yonk-dff.9.1): a bare "origin" with `main` and PR
//! branches, a clone, and the built binary. Local git only.
//!
//! - a PR branch that appends a function where `main` appends another (a
//!   line-level conflict) re-merges cleanly with the driver and is pushed (a fast-forward on the remote);
//! - a PR branch that edits the same function differently conflicts: the
//!   file is listed with its conflict packet summary (the conflicted
//!   function and both intents, bead yonk-dff.9.2) and the remote branch is
//!   not moved;
//! - an up-to-date branch and `--no-push` push nothing;
//! - a PR stacked on a parent that `main` squash-merged is merged over the
//!   parent's tip (bead yonk-367i): a line it deleted from its parent stays
//!   deleted, where the recorded base would merge it back; once `main`
//!   changed the parent's lines after the squash, the recorded base is used
//!   and the conflict is reported as before.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const BASE: &str = "def greet(name):\n    return \"hi \" + name\n\n\ndef total(xs):\n    return sum(xs)\n\n\ndef count(xs):\n    return len(xs)\n";

fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com");
    c
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd(dir).args(args).output().expect("git is installed");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit_file(dir: &Path, text: &str, msg: &str) {
    std::fs::write(dir.join("app.py"), text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_yonk"));
    c.current_dir(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("YONK_AGENT")
        .env_remove("YONK_AGENT_ID")
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com");
    c.output().expect("run yonk")
}

fn doc(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "not JSON ({e}): {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// `origin.git` (bare) and a clone `work`. On origin: `main` moved past the
/// fork point (edits `greet`, appends `last`), `clean` appends `first`, `clash` edits `greet`
/// differently, `current` already contains main.
fn fixture(tmp: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let origin = tmp.join("origin.git");
    let seed = tmp.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(tmp, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(&seed, &["init", "-q", "-b", "main"]);
    commit_file(&seed, BASE, "base");
    for (branch, from, to) in [
        // Appends a function where main appends another: a line-level
        // conflict at the end of the file that the yonk driver merges.
        (
            "clean",
            "return len(xs)\n",
            "return len(xs)\n\n\ndef first(xs):\n    return xs[0]\n",
        ),
        ("clash", "\"hi \" + name", "\"hey \" + name"),
    ] {
        git(&seed, &["switch", "-q", "-c", branch, "main"]);
        commit_file(&seed, &BASE.replace(from, to), branch);
    }
    git(&seed, &["switch", "-q", "main"]);
    commit_file(
        &seed,
        &BASE.replace("\"hi \" + name", "\"hello \" + name").replace(
            "return len(xs)\n",
            "return len(xs)\n\n\ndef last(xs):\n    return xs[-1]\n",
        ),
        "main: greet",
    );
    git(&seed, &["switch", "-q", "-c", "current", "main"]);
    git(&seed, &["switch", "-q", "main"]);
    let url = origin.to_string_lossy().into_owned();
    git(
        &seed,
        &["push", "-q", &url, "main", "clean", "clash", "current"],
    );
    git(tmp, &["clone", "-q", &url, "work"]);
    (origin, tmp.join("work"))
}

#[test]
fn clean_remerge_is_pushed() {
    let tmp = TempDir::new("sync-pr-clean");
    let (origin, work) = fixture(&tmp);
    let before = git(&origin, &["rev-parse", "clean"]);
    let main = git(&origin, &["rev-parse", "main"]);

    let out = yonk(&work, &["sync-pr", "clean", "--json"]);
    let d = doc(&out);
    assert_eq!(out.status.code(), Some(0), "{d}");
    assert_eq!(d["schema"], "yonk/sync-pr");
    assert_eq!(d["outcome"], "merged");
    assert_eq!(d["base"], "main");
    assert_eq!(d["pushed"], true);
    assert_eq!(d["conflicts"], serde_json::json!([]));
    assert_eq!(d["parent_tip"], Value::Null, "not a stacked PR: {d}");

    // The remote branch moved forward to a merge of both, never forced.
    let after = git(&origin, &["rev-parse", "clean"]);
    assert_eq!(d["merge"], after.as_str());
    assert_ne!(after, before);
    let parents = git(&origin, &["rev-list", "--parents", "-n", "1", "clean"]);
    assert_eq!(parents, format!("{after} {before} {main}"));
    let merged = git(&origin, &["show", "clean:app.py"]);
    assert!(merged.contains("\"hello \" + name"), "{merged}");
    assert!(merged.contains("def first(xs)"), "{merged}");
    assert!(merged.contains("def last(xs)"), "{merged}");
    // Git alone would have stopped on this one.
    let tree = git_cmd(&origin)
        .args(["merge-tree", "--write-tree", "main", &before])
        .output()
        .unwrap();
    assert_eq!(tree.status.code(), Some(1), "git merges it without yonk");

    // The caller's checkout is untouched and no worktree is left behind.
    assert_eq!(git(&work, &["branch", "--show-current"]), "main");
    assert_eq!(git(&work, &["status", "--porcelain"]), "");
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // A second run has nothing to do.
    let again = yonk(&work, &["sync-pr", "clean", "--json"]);
    assert_eq!(again.status.code(), Some(0));
    assert_eq!(doc(&again)["outcome"], "up-to-date");
    assert_eq!(git(&origin, &["rev-parse", "clean"]), after);
}

#[test]
fn conflicted_remerge_is_not_pushed_and_lists_files() {
    let tmp = TempDir::new("sync-pr-clash");
    let (origin, work) = fixture(&tmp);
    let before = git(&origin, &["rev-parse", "clash"]);

    let out = yonk(&work, &["sync-pr", "clash", "--base", "main", "--json"]);
    let d = doc(&out);
    assert_eq!(out.status.code(), Some(1), "{d}");
    assert_eq!(d["outcome"], "conflict");
    assert_eq!(d["pushed"], false);
    assert_eq!(d["merge"], Value::Null);
    assert_eq!(d["conflicts"], serde_json::json!(["app.py"]));
    // The packet summary names the conflicted function and both intents
    // (ours is the PR branch, theirs the base).
    assert_eq!(
        d["packets"],
        serde_json::json!([{
            "path": "app.py",
            "intent": { "ours": "clash", "theirs": "main: greet" },
            "entities": [
                { "kind": "function", "name": "greet", "ours": "modified", "theirs": "modified" }
            ],
        }]),
        "{d}"
    );
    assert_eq!(git(&origin, &["rev-parse", "clash"]), before);
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // Text mode lists the file too.
    let out = yonk(&work, &["sync-pr", "clash"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("conflict  app.py"), "{text}");
    assert!(
        text.contains("function greet  ours: modified, theirs: modified"),
        "{text}"
    );
}

#[test]
fn up_to_date_and_no_push_change_nothing() {
    let tmp = TempDir::new("sync-pr-noop");
    let (origin, work) = fixture(&tmp);

    let out = yonk(&work, &["sync-pr", "current", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let d = doc(&out);
    assert_eq!(d["outcome"], "up-to-date");
    assert_eq!(d["pushed"], false);

    let before = git(&origin, &["rev-parse", "clean"]);
    for args in [
        &["sync-pr", "clean", "--no-push", "--json"][..],
        &["--dry-run", "sync-pr", "clean", "--json"],
    ] {
        let out = yonk(&work, args);
        let d = doc(&out);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {d}");
        assert_eq!(d["outcome"], "merged", "{args:?}");
        assert_eq!(d["pushed"], false, "{args:?}");
        assert_eq!(git(&origin, &["rev-parse", "clean"]), before, "{args:?}");
    }
}

#[test]
fn refuses_bad_input() {
    let tmp = TempDir::new("sync-pr-refuse");
    let (_origin, work) = fixture(&tmp);
    for args in [
        &["sync-pr", "main", "--json"][..],
        &["sync-pr", "--json", "--", "-x"],
        &["sync-pr", "clean", "--remote", "nope", "--json"],
        &["sync-pr", "no-such-branch", "--json"],
    ] {
        let out = yonk(&work, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let d = doc(&out);
        assert_eq!(d["outcome"], "error", "{args:?}");
        assert_eq!(d["pushed"], false, "{args:?}");
        assert!(d["next_step"].is_string(), "{args:?}");
    }
}

/// The Action's loop (`integrations/github-action/sync/sync.sh`) with a fake
/// `gh`: the clean PR is pushed, the conflicted one gets a comment listing
/// its file, the conflicted function and both intents, and is not pushed;
/// the fork PR is skipped.
#[cfg(unix)]
#[test]
fn action_script_syncs_labelled_prs() {
    use std::os::unix::fs::PermissionsExt;
    if Command::new("jq").arg("--version").output().is_err() {
        eprintln!("skipping: jq is not installed");
        return;
    }
    let tmp = TempDir::new("sync-pr-action");
    let (origin, work) = fixture(&tmp);
    let clean = git(&origin, &["rev-parse", "clean"]);
    let clash = git(&origin, &["rev-parse", "clash"]);
    let fake = tmp.join("fake");
    std::fs::create_dir_all(&fake).unwrap();
    std::fs::write(
        fake.join("prs.json"),
        r#"[{"number":1,"headRefName":"clean","baseRefName":"main","isCrossRepository":false},
           {"number":2,"headRefName":"clash","baseRefName":"main","isCrossRepository":false},
           {"number":3,"headRefName":"clash","baseRefName":"main","isCrossRepository":true}]"#,
    )
    .unwrap();
    let gh = fake.join("gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"$*\" >> \"$d/calls\"\n\
         case \"$1 $2\" in\n\
         'pr list') cat \"$d/prs.json\" ;;\n\
         'pr comment') cp \"$5\" \"$d/comment-$3.md\" ;;\n\
         esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = test_support::manifest_dir().join("../../integrations/github-action/sync/sync.sh");

    let out = Command::new("bash")
        .arg(&script)
        .current_dir(&work)
        .env("YONK", env!("CARGO_BIN_EXE_yonk"))
        .env("GH", &gh)
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("bash is installed");
    let log = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{log}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(log.contains("#1 (clean): merged"), "{log}");
    assert!(log.contains("#2 (clash): conflict"), "{log}");
    assert!(log.contains("#3 (clash): skipped, a fork PR"), "{log}");

    assert_ne!(git(&origin, &["rev-parse", "clean"]), clean);
    assert_eq!(git(&origin, &["rev-parse", "clash"]), clash);
    let comment = std::fs::read_to_string(fake.join("comment-2.md")).expect("a comment on #2");
    assert!(comment.contains("<!-- yonk-sync -->"), "{comment}");
    assert!(comment.contains("- `app.py`"), "{comment}");
    assert!(
        comment.contains("  - function `greet`: this branch modified it, `main` modified it"),
        "{comment}"
    );
    assert!(
        comment.contains("  - Intent: this branch \"clash\"; `main` \"main: greet\""),
        "{comment}"
    );
    assert!(!fake.join("comment-1.md").exists());
    assert!(!fake.join("comment-3.md").exists());
    let calls = std::fs::read_to_string(fake.join("calls")).unwrap();
    assert!(
        calls.contains("pr list --label yonk-sync --state open"),
        "{calls}"
    );
    assert!(!calls.contains("--force"), "{calls}");
}

/// A clean merge that `yonk check` flags (main renames `foo`, the PR adds a
/// new caller of the old name in another file) is not pushed.
#[test]
fn semantic_break_is_not_pushed() {
    let tmp = TempDir::new("sync-pr-break");
    let origin = tmp.join("origin.git");
    let seed = tmp.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&tmp, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(&seed, &["init", "-q", "-b", "main"]);
    let write = |rel: &str, text: &str| std::fs::write(seed.join(rel), text).unwrap();
    let commit = |msg: &str| {
        git(&seed, &["add", "-A"]);
        git(&seed, &["commit", "-q", "-m", msg]);
    };
    write(
        "lib.ts",
        "export function foo(n: number): number {\n  return n + 1;\n}\n",
    );
    write(
        "app.ts",
        "import { foo } from './lib';\n\nexport function main() {\n  return foo(1);\n}\n",
    );
    commit("base");
    git(&seed, &["switch", "-q", "-c", "feature"]);
    write(
        "extra.ts",
        "import { foo } from './lib';\n\nexport function extra() {\n  return foo(2);\n}\n",
    );
    commit("feature: a new caller of foo");
    git(&seed, &["switch", "-q", "main"]);
    write(
        "lib.ts",
        "export function bar(n: number): number {\n  return n + 1;\n}\n",
    );
    write(
        "app.ts",
        "import { bar } from './lib';\n\nexport function main() {\n  return bar(1);\n}\n",
    );
    commit("main: rename foo to bar");
    let url = origin.to_string_lossy().into_owned();
    git(&seed, &["push", "-q", &url, "main", "feature"]);
    git(&tmp, &["clone", "-q", &url, "work"]);
    let before = git(&origin, &["rev-parse", "feature"]);

    let out = yonk(&tmp.join("work"), &["sync-pr", "feature", "--json"]);
    let d = doc(&out);
    assert_eq!(out.status.code(), Some(1), "{d}");
    assert_eq!(d["outcome"], "breaks", "{d}");
    assert_eq!(d["pushed"], false);
    assert!(!d["findings"].as_array().unwrap().is_empty(), "{d}");
    assert_eq!(git(&origin, &["rev-parse", "feature"]), before);
}

/// Bead yonk-gu7f: once a later run merges a PR cleanly (merged and pushed,
/// or already up to date), the Action deletes its stale yonk-sync conflict
/// comment. Other comments, even ones that quote the marker, stay; a PR
/// that still conflicts keeps its comment (updated in place, not deleted).
#[cfg(unix)]
#[test]
fn action_script_deletes_stale_conflict_comment_once_clean() {
    use std::os::unix::fs::PermissionsExt;
    if Command::new("jq").arg("--version").output().is_err() {
        eprintln!("skipping: jq is not installed");
        return;
    }
    let tmp = TempDir::new("sync-pr-uncomment");
    let (origin, work) = fixture(&tmp);
    let clash = git(&origin, &["rev-parse", "clash"]);
    let fake = tmp.join("fake");
    std::fs::create_dir_all(&fake).unwrap();
    std::fs::write(
        fake.join("prs.json"),
        r#"[{"number":1,"headRefName":"clean","baseRefName":"main","isCrossRepository":false},
           {"number":2,"headRefName":"clash","baseRefName":"main","isCrossRepository":false},
           {"number":4,"headRefName":"current","baseRefName":"main","isCrossRepository":false},
           {"number":5,"headRefName":"current","baseRefName":"main","isCrossRepository":false}]"#,
    )
    .unwrap();
    let stale = "<!-- yonk-sync -->\n**Yonk sync:** `main` no longer merges cleanly";
    let comments = |items: &[(u64, &str)]| {
        Value::Array(
            items
                .iter()
                .map(|(id, body)| serde_json::json!({"id": id, "body": body}))
                .collect(),
        )
        .to_string()
    };
    // #1 (clean, will merge): a stale yonk-sync comment and a human reply
    // that quotes the marker. #2 (clash, still conflicts): a yonk-sync
    // comment. #4 (already up to date): a stale one. #5: no comments.
    for (pr, body) in [
        (
            1,
            comments(&[
                (11, stale),
                (12, "LGTM, though see the <!-- yonk-sync --> note"),
            ]),
        ),
        (2, comments(&[(21, stale)])),
        (4, comments(&[(41, stale)])),
        (5, comments(&[])),
    ] {
        std::fs::write(fake.join(format!("comments-{pr}.json")), body).unwrap();
    }
    // The fake `gh` applies the script's real `--jq` filter to the PR's
    // comments file, so the marker match itself is under test.
    let gh = fake.join("gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"$*\" >> \"$d/calls\"\n\
         case \"$1 $2\" in\n\
         'pr list') cat \"$d/prs.json\" ;;\n\
         'pr comment') cp \"$5\" \"$d/comment-$3.md\" ;;\n\
         'api --paginate') pr=$(echo \"$3\" | sed 's,.*/issues/\\([0-9]*\\)/comments.*,\\1,')\n\
           jq -r \"$5\" \"$d/comments-$pr.json\" ;;\n\
         esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = test_support::manifest_dir().join("../../integrations/github-action/sync/sync.sh");

    let out = Command::new("bash")
        .arg(&script)
        .current_dir(&work)
        .env("YONK", env!("CARGO_BIN_EXE_yonk"))
        .env("GH", &gh)
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("bash is installed");
    let log = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{log}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(log.contains("#1 (clean): merged"), "{log}");
    assert!(log.contains("#2 (clash): conflict"), "{log}");
    assert!(log.contains("#4 (current): up-to-date"), "{log}");
    assert!(
        log.contains("#1: deleted the stale yonk-sync conflict comment"),
        "{log}"
    );
    assert!(
        log.contains("#4: deleted the stale yonk-sync conflict comment"),
        "{log}"
    );
    assert!(!log.contains("#5: deleted"), "{log}");
    // Still conflicted: not pushed, comment updated in place.
    assert_eq!(git(&origin, &["rev-parse", "clash"]), clash);

    let calls = std::fs::read_to_string(fake.join("calls")).unwrap();
    let deletes: Vec<&str> = calls.lines().filter(|l| l.contains("DELETE")).collect();
    assert_eq!(
        deletes,
        [
            "api -X DELETE repos/{owner}/{repo}/issues/comments/11",
            "api -X DELETE repos/{owner}/{repo}/issues/comments/41",
        ],
        "{calls}"
    );
    assert!(
        calls.contains("api -X PATCH repos/{owner}/{repo}/issues/comments/21"),
        "{calls}"
    );
    assert!(!calls.contains("--force"), "{calls}");
}

const HELPER: &str = "\n\ndef helper(xs):\n    debug = True\n    return xs\n";
const NOTES: &str = "a\nb\nc\n";

fn write_commit(dir: &Path, files: &[(&str, &str)], msg: &str) {
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
}

/// A stacked PR: `parent` adds `helper` (with a `debug` line) and a line `X`
/// in notes.txt, in two commits; `child`, branched from `parent`, deletes
/// both and appends `child_fn` and `Z`. `main` then squash-merges `parent`
/// and edits `greet`; with `main_fixes_helper`, a follow-up on `main` also
/// changes the parent's `helper`; with `child_edits_greet`, `child` edits
/// `greet` differently from `main`. Returns (origin, work, parent tip).
fn stacked(
    tmp: &Path,
    main_fixes_helper: bool,
    child_edits_greet: bool,
) -> (std::path::PathBuf, std::path::PathBuf, String) {
    let origin = tmp.join("origin.git");
    let seed = tmp.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(tmp, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(&seed, &["init", "-q", "-b", "main"]);
    write_commit(&seed, &[("app.py", BASE), ("notes.txt", NOTES)], "base");
    let app_parent = format!("{BASE}{HELPER}");
    let notes_parent = "a\nX\nb\nc\n";
    git(&seed, &["switch", "-q", "-c", "parent"]);
    write_commit(&seed, &[("app.py", &app_parent)], "parent: helper");
    write_commit(&seed, &[("notes.txt", notes_parent)], "parent: notes");
    let tip = git(&seed, &["rev-parse", "HEAD"]);
    git(&seed, &["switch", "-q", "-c", "child"]);
    write_commit(
        &seed,
        &[
            (
                "app.py",
                &format!(
                    "{}\n\ndef child_fn():\n    return 1\n",
                    app_parent.replace("    debug = True\n", "").replace(
                        "\"hi \"",
                        if child_edits_greet {
                            "\"hey \""
                        } else {
                            "\"hi \""
                        }
                    )
                ),
            ),
            ("notes.txt", "a\nb\nc\nZ\n"),
        ],
        "child: drop debug and X",
    );
    git(&seed, &["switch", "-q", "main"]);
    write_commit(
        &seed,
        &[("app.py", &app_parent), ("notes.txt", notes_parent)],
        "parent (#1)",
    );
    write_commit(
        &seed,
        &[("app.py", &app_parent.replace("\"hi \"", "\"hello \""))],
        "main: greet",
    );
    if main_fixes_helper {
        write_commit(
            &seed,
            &[(
                "app.py",
                &app_parent
                    .replace("\"hi \"", "\"hello \"")
                    .replace("return xs\n", "return list(xs)\n"),
            )],
            "main: fix helper",
        );
    }
    let url = origin.to_string_lossy().into_owned();
    git(&seed, &["push", "-q", &url, "main", "parent", "child"]);
    git(tmp, &["clone", "-q", &url, "work"]);
    (origin, tmp.join("work"), tip)
}

#[test]
fn stacked_pr_merges_over_the_squashed_parent_tip() {
    let tmp = TempDir::new("sync-pr-stacked");
    let (origin, work, tip) = stacked(&tmp, false, false);
    let before = git(&origin, &["rev-parse", "child"]);
    let main = git(&origin, &["rev-parse", "main"]);

    // Over the recorded base, git keeps the `X` the PR deleted: a silent
    // re-add that the parent tip avoids.
    let recorded = git_cmd(&origin)
        .args(["merge-tree", "--write-tree", "main", "child"])
        .output()
        .unwrap();
    let recorded_tree = String::from_utf8_lossy(&recorded.stdout)
        .lines()
        .next()
        .unwrap()
        .to_string();
    let notes = git(&origin, &["show", &format!("{recorded_tree}:notes.txt")]);
    assert!(notes.contains('X'), "{notes}");

    let out = yonk(&work, &["sync-pr", "child", "--json"]);
    let d = doc(&out);
    assert_eq!(out.status.code(), Some(0), "{d}");
    assert_eq!(d["outcome"], "merged", "{d}");
    assert_eq!(d["parent_tip"], tip.as_str(), "{d}");
    assert_eq!(d["pushed"], true);
    assert!(
        d["message"]
            .as_str()
            .unwrap()
            .contains("over the parent tip"),
        "{d}"
    );

    // A merge commit of both heads, pushed as a fast-forward.
    let after = git(&origin, &["rev-parse", "child"]);
    assert_eq!(d["merge"], after.as_str());
    let parents = git(&origin, &["rev-list", "--parents", "-n", "1", "child"]);
    assert_eq!(parents, format!("{after} {before} {main}"));
    // The PR's deletions stay deleted; both sides' own changes are in.
    assert_eq!(git(&origin, &["show", "child:notes.txt"]), "a\nb\nc\nZ");
    let app = git(&origin, &["show", "child:app.py"]);
    assert!(!app.contains("debug"), "{app}");
    assert!(app.contains("\"hello \" + name"), "{app}");
    assert!(app.contains("def helper(xs)"), "{app}");
    assert!(app.contains("def child_fn()"), "{app}");
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // Text mode names the tip too.
    let tmp2 = TempDir::new("sync-pr-stacked-text");
    let (_origin, work, tip) = stacked(&tmp2, false, false);
    let out = yonk(&work, &["sync-pr", "child", "--no-push"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!("over the parent tip {}", &tip[..12])),
        "{text}"
    );
}

#[test]
fn stacked_pr_falls_back_to_the_recorded_base_once_main_changed_the_parent() {
    let tmp = TempDir::new("sync-pr-stacked-moved");
    let (origin, work, _tip) = stacked(&tmp, true, false);
    let before = git(&origin, &["rev-parse", "child"]);

    let out = yonk(&work, &["sync-pr", "child", "--json"]);
    let d = doc(&out);
    assert_eq!(d["parent_tip"], Value::Null, "nothing is absorbed: {d}");
    assert_eq!(out.status.code(), Some(1), "{d}");
    assert_eq!(d["outcome"], "conflict", "{d}");
    assert_eq!(d["pushed"], false);
    assert!(
        d["conflicts"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("app.py")),
        "{d}"
    );
    assert_eq!(git(&origin, &["rev-parse", "child"]), before);
}

#[test]
fn stacked_pr_conflict_over_the_parent_tip_is_not_pushed() {
    let tmp = TempDir::new("sync-pr-stacked-clash");
    let (origin, work, tip) = stacked(&tmp, false, true);
    let before = git(&origin, &["rev-parse", "child"]);

    let out = yonk(&work, &["sync-pr", "child", "--json"]);
    let d = doc(&out);
    assert_eq!(out.status.code(), Some(1), "{d}");
    assert_eq!(d["outcome"], "conflict", "{d}");
    assert_eq!(d["parent_tip"], tip.as_str(), "{d}");
    assert_eq!(d["merge"], Value::Null);
    assert_eq!(d["pushed"], false);
    // Only the real conflict (both edited greet); not helper or notes.txt.
    assert_eq!(d["conflicts"], serde_json::json!(["app.py"]), "{d}");
    let names: Vec<&str> = d["packets"][0]["entities"]
        .as_array()
        .map(|es| es.iter().filter_map(|e| e["name"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(names, ["greet"], "{d}");
    let next = d["next_step"].as_str().unwrap();
    assert!(
        next.contains(&format!("git rebase --onto origin/main {}", &tip[..12])),
        "{next}"
    );
    assert_eq!(git(&origin, &["rev-parse", "child"]), before);
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);
}
