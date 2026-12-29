//! `yonk preview <rev>`: run the built binary against a temp repo. Local git
//! only, no network.

use std::path::{Path, PathBuf};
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
        let dir = std::env::temp_dir().join(format!("yonk-preview-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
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

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn yonk(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("run yonk")
    }
}

const CLEAN_BASE: &str =
    "export function foo() {\n  return 1;\n}\n\nexport function bar() {\n  return 2;\n}\n";
// Both sides add a function at the same spot: git conflicts, Yonk does not.
const CLEAN_OURS: &str = "export function foo() {\n  return 1;\n}\n\nexport function ours() {\n  return 3;\n}\n\nexport function bar() {\n  return 2;\n}\n";
const CLEAN_THEIRS: &str = "export function foo() {\n  return 1;\n}\n\nexport function theirs() {\n  return 4;\n}\n\nexport function bar() {\n  return 2;\n}\n";

const CONF_BASE: &str =
    "export function alpha() {\n  return 1;\n}\n\nexport function beta() {\n  return 2;\n}\n";
// Both sides change the same line of `alpha`: a real conflict.
const CONF_OURS: &str =
    "export function alpha() {\n  return 10;\n}\n\nexport function beta() {\n  return 2;\n}\n";
const CONF_THEIRS: &str =
    "export function alpha() {\n  return 11;\n}\n\nexport function beta() {\n  return 2;\n}\n";

/// `main` and `feature`, diverged from one base: `clean.ts` merges cleanly
/// under Yonk (git conflicts), `conflict.ts` conflicts for both, `one.ts`
/// changed on `feature` only.
fn diverged(name: &str) -> Repo {
    let r = Repo::new(name);
    r.write("src/clean.ts", CLEAN_BASE);
    r.write("src/conflict.ts", CONF_BASE);
    r.write("src/one.ts", "export const x = 1;\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("src/clean.ts", CLEAN_THEIRS);
    r.write("src/conflict.ts", CONF_THEIRS);
    r.write("src/one.ts", "export const x = 2;\n");
    r.commit("feature");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/clean.ts", CLEAN_OURS);
    r.write("src/conflict.ts", CONF_OURS);
    r.commit("main");
    r
}

#[test]
fn preview_reports_clean_and_conflict() {
    let r = diverged("report");
    let out = r.yonk(&["preview", "feature", "--json"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON report");
    let files = doc["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "only files changed on both sides: {doc:#}");

    let clean = &files[0];
    assert_eq!(clean["path"], "src/clean.ts");
    assert_eq!(clean["outcome"], "clean");
    assert_eq!(clean["strategy"], "entity");
    assert_eq!(clean["conflicts"], 0);
    assert_eq!(clean["git_would_conflict"], true);

    let conflict = &files[1];
    assert_eq!(conflict["path"], "src/conflict.ts");
    assert_eq!(conflict["outcome"], "conflict");
    assert_eq!(conflict["entities"], serde_json::json!(["alpha"]));
    assert_eq!(conflict["git_would_conflict"], true);

    assert_eq!(doc["clean"], false);
    assert_eq!(doc["total"]["changed"], 3);
    assert_eq!(doc["total"]["both"], 2);
    assert_eq!(doc["total"]["clean"], 1);
    assert_eq!(doc["total"]["conflicted"], 1);
    assert_eq!(doc["total"]["git_would_conflict"], 2);
    assert_eq!(doc["into"], "HEAD");

    // Text output: one line per file and a total line.
    let out = r.yonk(&["preview", "feature"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert_eq!(
        lines[0],
        "src/clean.ts: clean (entity); git: would conflict"
    );
    assert!(
        lines[1].starts_with("src/conflict.ts: conflict (") && lines[1].contains("in alpha"),
        "{text}"
    );
    assert!(
        lines[2].starts_with(
            "yonk preview: feature into HEAD: 2 files changed on both sides, 1 clean, 1 conflicted"
        ),
        "{text}"
    );
}

#[test]
fn preview_exits_zero_when_all_clean() {
    let r = Repo::new("allclean");
    r.write("src/clean.ts", CLEAN_BASE);
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("src/clean.ts", CLEAN_THEIRS);
    r.commit("feature");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/clean.ts", CLEAN_OURS);
    r.commit("main");
    // From another branch, naming the target with --into.
    r.git(&["checkout", "-q", "-b", "elsewhere", "feature"]);
    let out = r.yonk(&["preview", "feature", "--into", "main", "--json"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["clean"], true);
    assert_eq!(doc["total"]["clean"], 1);
}

#[test]
fn preview_reports_modify_delete_and_bad_revision() {
    let r = Repo::new("delete");
    r.write("a.py", "def f():\n    return 1\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.git(&["rm", "-q", "a.py"]);
    r.commit("delete");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.py", "def f():\n    return 2\n");
    r.commit("modify");
    let out = r.yonk(&["preview", "feature", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["files"][0]["outcome"], "conflict");
    assert_eq!(doc["files"][0]["strategy"], "delete");
    assert_eq!(doc["files"][0]["git_would_conflict"], true);

    let out = r.yonk(&["preview", "no-such-branch"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown revision"));
}

/// Everything `git status --porcelain` can see, plus HEAD, every ref and the
/// index file's bytes.
fn snapshot(r: &Repo) -> (String, String, String, Vec<u8>) {
    (
        r.git(&["status", "--porcelain", "--untracked-files=all"]),
        r.git(&["rev-parse", "HEAD"]),
        r.git(&["for-each-ref"]),
        std::fs::read(r.path().join(".git/index")).unwrap(),
    )
}

#[test]
fn preview_leaves_worktree_untouched() {
    let r = diverged("untouched");
    // A dirty worktree: an unstaged edit, a staged edit and an untracked file.
    r.write("src/one.ts", "export const x = 9;\n");
    r.write("src/conflict.ts", "// staged\n");
    r.git(&["add", "src/conflict.ts"]);
    r.write("scratch.txt", "notes\n");
    let before = snapshot(&r);
    let files_before = std::fs::read_to_string(r.path().join("src/one.ts")).unwrap();

    for args in [
        &["preview", "feature"][..],
        &["preview", "feature", "--json"],
    ] {
        let out = r.yonk(args);
        assert_eq!(out.status.code(), Some(1));
    }

    assert_eq!(snapshot(&r), before);
    assert_eq!(
        std::fs::read_to_string(r.path().join("src/one.ts")).unwrap(),
        files_before
    );
    assert!(!r.path().join(".git/MERGE_HEAD").exists());
}

// ---------------------------------------------------------------- renames

/// Four functions, so a rename plus a one-function edit stays well above
/// git's 50% rename similarity.
fn four(a: u32, d: u32) -> String {
    format!(
        "export function a() {{\n  return {a};\n}}\n\nexport function b() {{\n  return 2;\n}}\n\nexport function c() {{\n  return 3;\n}}\n\nexport function d() {{\n  return {d};\n}}\n"
    )
}

fn json(r: &Repo, args: &[&str]) -> (Option<i32>, serde_json::Value) {
    let out = r.yonk(args);
    let doc = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: stdout {} stderr {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.code(), doc)
}

/// Base has `src/old.ts`; `feature` and `main` are built by the closures.
fn renamed(name: &str, feature: impl Fn(&Repo), main: impl Fn(&Repo)) -> Repo {
    let r = Repo::new(name);
    r.write("src/old.ts", &four(1, 4));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    feature(&r);
    r.commit("feature");
    r.git(&["checkout", "-q", "main"]);
    main(&r);
    r.commit("main");
    r
}

fn mv(r: &Repo, from: &str, to: &str) {
    r.git(&["mv", from, to]);
}

#[test]
fn preview_follows_a_rename_on_one_side() {
    // feature renames the file and edits `d`; main edits `a` in place.
    let r = renamed(
        "rename-one",
        |r| {
            mv(r, "src/old.ts", "src/new.ts");
            r.write("src/new.ts", &four(1, 40));
        },
        |r| r.write("src/old.ts", &four(10, 4)),
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    let files = doc["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{doc:#}");
    assert_eq!(files[0]["path"], "src/new.ts");
    assert_eq!(files[0]["renamed_from"], "src/old.ts");
    assert_eq!(files[0]["outcome"], "clean");
    assert_eq!(files[0]["strategy"], "entity");
    assert_eq!(files[0]["git_would_conflict"], false);
    assert_eq!(doc["total"]["changed"], 1);

    // The other direction: the rename on the side merged into.
    let (code, doc) = json(&r, &["preview", "main", "--into", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    assert_eq!(doc["files"][0]["path"], "src/new.ts");
    assert_eq!(doc["files"][0]["renamed_from"], "src/old.ts");

    let out = r.yonk(&["preview", "feature"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        text.lines().next(),
        Some("src/new.ts (renamed from src/old.ts): clean (entity); git: clean"),
        "{text}"
    );
}

#[test]
fn preview_reports_a_conflict_inside_a_renamed_file() {
    // Both sides edit `a` differently; feature also renames the file.
    let r = renamed(
        "rename-conflict",
        |r| {
            mv(r, "src/old.ts", "src/new.ts");
            r.write("src/new.ts", &four(11, 4));
        },
        |r| r.write("src/old.ts", &four(10, 4)),
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    let f = &doc["files"][0];
    assert_eq!(f["path"], "src/new.ts");
    assert_eq!(f["renamed_from"], "src/old.ts");
    assert_eq!(f["outcome"], "conflict");
    assert_eq!(f["entities"], serde_json::json!(["a"]));
    assert_eq!(f["git_would_conflict"], true);
}

#[test]
fn preview_merges_the_same_rename_on_both_sides() {
    let r = renamed(
        "rename-same",
        |r| {
            mv(r, "src/old.ts", "src/new.ts");
            r.write("src/new.ts", &four(1, 40));
        },
        |r| {
            mv(r, "src/old.ts", "src/new.ts");
            r.write("src/new.ts", &four(10, 4));
        },
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    let files = doc["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{doc:#}");
    assert_eq!(files[0]["path"], "src/new.ts");
    assert_eq!(files[0]["renamed_from"], "src/old.ts");
    assert_eq!(files[0]["outcome"], "clean");
}

#[test]
fn preview_flags_rename_rename_and_rename_add() {
    // rename/rename: the sides move one file to different paths.
    let r = renamed(
        "rename-rename",
        |r| mv(r, "src/old.ts", "src/theirs.ts"),
        |r| mv(r, "src/old.ts", "src/ours.ts"),
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    let f = &doc["files"][0];
    assert_eq!(f["path"], "src/old.ts");
    assert_eq!(f["outcome"], "conflict");
    assert_eq!(f["strategy"], "rename");
    assert_eq!(f["git_would_conflict"], true);

    // rename/add: feature renames onto a path main adds, with another version
    // of the same function.
    let r = renamed(
        "rename-add",
        |r| mv(r, "src/old.ts", "src/new.ts"),
        |r| r.write("src/new.ts", "export function a() {\n  return 9;\n}\n"),
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    let files = doc["files"].as_array().unwrap();
    assert!(!files.is_empty(), "{doc:#}");
    for f in files {
        assert_eq!(f["path"], "src/new.ts", "{doc:#}");
        assert_eq!(f["outcome"], "conflict");
        assert_eq!(f["strategy"], "rename");
    }
    assert_eq!(doc["clean"], false);
}

#[test]
fn preview_flags_rename_delete() {
    let r = renamed(
        "rename-delete",
        |r| mv(r, "src/old.ts", "src/new.ts"),
        |r| {
            r.git(&["rm", "-q", "src/old.ts"]);
        },
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    let f = &doc["files"][0];
    assert_eq!(f["path"], "src/new.ts");
    assert_eq!(f["strategy"], "delete");
    assert_eq!(f["outcome"], "conflict");
}

// ------------------------------------------------------- directory renames

/// Base has `src/old/{a,b,c}.ts` and `top.ts`. `main` moves `src/old` with
/// `main_moves`; `feature` adds `src/old/extra.ts` and moves `top.ts` into
/// `src/old`.
fn dir_renamed(name: &str, main_moves: impl Fn(&Repo)) -> Repo {
    let r = Repo::new(name);
    for f in ["a", "b", "c"] {
        r.write(&format!("src/old/{f}.ts"), &dir_file(f));
    }
    r.write("top.ts", &four(1, 4));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("src/old/extra.ts", "export const extra = 9;\n");
    mv(&r, "top.ts", "src/old/top.ts");
    r.commit("feature");
    r.git(&["checkout", "-q", "main"]);
    main_moves(&r);
    r.commit("main");
    r
}

fn dir_file(name: &str) -> String {
    format!(
        "// file {name}\nexport function {name}One() {{\n  return '{name}1';\n}}\n\nexport function {name}Two() {{\n  return '{name}2';\n}}\n"
    )
}

/// Whether `git merge feature` into `main` is clean, and the paths in the
/// index afterwards. Leaves `main` as it was. `git merge` needs a committer
/// identity even with `--no-commit`, so it gets the same one as `Repo::git`
/// (CI runners have no global git identity).
fn git_merge(r: &Repo) -> (bool, Vec<String>) {
    let out = Command::new("git")
        .args(["merge", "--no-commit", "--no-ff", "-q", "feature"])
        .current_dir(r.path())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    // Clean or conflicted, a `--no-commit` merge leaves MERGE_HEAD; without
    // it git refused to merge at all, which must not pass as "unclean".
    assert!(
        r.path().join(".git/MERGE_HEAD").exists(),
        "git merge did not run: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let files = r.git(&["ls-files"]);
    let files = files.lines().map(str::to_string).collect();
    r.git(&["merge", "--abort"]);
    r.git(&["reset", "-q", "--hard", "main"]);
    (out.status.success(), files)
}

fn by_path<'a>(doc: &'a serde_json::Value, path: &str) -> &'a serde_json::Value {
    doc["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
        .unwrap_or_else(|| panic!("no {path} in {doc:#}"))
}

fn rename_dir(r: &Repo) {
    std::fs::create_dir_all(r.path().join("lib")).unwrap();
    mv(r, "src/old", "lib/new");
}

#[test]
fn preview_infers_a_directory_rename_as_a_location_conflict_by_default() {
    let r = dir_renamed("dir-default", |r| {
        rename_dir(r);
        r.write("top.ts", &four(10, 4));
    });
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    let extra = by_path(&doc, "lib/new/extra.ts");
    assert_eq!(extra["renamed_from"], "src/old/extra.ts");
    assert_eq!(extra["outcome"], "conflict");
    assert_eq!(extra["strategy"], "location");
    assert_eq!(extra["git_would_conflict"], true);
    // Renamed into the old directory and edited on the other side.
    let top = by_path(&doc, "lib/new/top.ts");
    assert_eq!(top["renamed_from"], "top.ts");
    assert_eq!(top["outcome"], "conflict");
    assert_eq!(top["strategy"], "location");
    assert_eq!(doc["files"].as_array().unwrap().len(), 2, "{doc:#}");

    let out = r.yonk(&["preview", "feature"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("lib/new/extra.ts (renamed from src/old/extra.ts): conflict (location, 1 block); git: would conflict"),
        "{text}"
    );

    // git agrees: unclean, and the files sit at the new paths.
    let (clean, files) = git_merge(&r);
    assert!(!clean);
    assert!(files.contains(&"lib/new/extra.ts".to_string()), "{files:?}");
    assert!(files.contains(&"lib/new/top.ts".to_string()), "{files:?}");
}

#[test]
fn preview_follows_merge_directory_renames_config() {
    let r = dir_renamed("dir-config", |r| {
        rename_dir(r);
        r.write("top.ts", &four(10, 4));
    });

    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    let extra = by_path(&doc, "lib/new/extra.ts");
    assert_eq!(extra["outcome"], "clean");
    assert_eq!(extra["strategy"], "location");
    assert_eq!(extra["git_would_conflict"], false);
    let top = by_path(&doc, "lib/new/top.ts");
    assert_eq!(top["outcome"], "clean");
    assert_eq!(top["renamed_from"], "top.ts");
    let (clean, files) = git_merge(&r);
    assert!(clean);
    assert!(files.contains(&"lib/new/extra.ts".to_string()), "{files:?}");

    r.git(&["config", "merge.directoryRenames", "false"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    // No inference: extra.ts stays put (one side only, so not listed), and
    // top.ts is merged at the path feature gave it.
    assert_eq!(doc["files"].as_array().unwrap().len(), 1, "{doc:#}");
    let top = by_path(&doc, "src/old/top.ts");
    assert_eq!(top["outcome"], "clean");
    let (clean, files) = git_merge(&r);
    assert!(clean);
    assert!(files.contains(&"src/old/extra.ts".to_string()), "{files:?}");
}

#[test]
fn preview_flags_a_path_a_directory_rename_moves_onto() {
    // main renames the directory and adds its own lib/new/extra.ts, with
    // another value for the same constant.
    let r = dir_renamed("dir-collide", |r| {
        rename_dir(r);
        r.write("lib/new/extra.ts", "export const extra = 1;\n");
    });
    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    let hits: Vec<&serde_json::Value> = doc["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["path"] == "lib/new/extra.ts")
        .collect();
    assert!(!hits.is_empty(), "{doc:#}");
    for f in hits {
        assert_eq!(f["outcome"], "conflict", "{doc:#}");
        assert_eq!(f["strategy"], "rename", "{doc:#}");
    }
    assert!(!git_merge(&r).0);
}

#[test]
fn preview_flags_a_split_directory() {
    // main splits src/old evenly between two directories: git can't tell
    // where extra.ts belongs and reports a conflict; the file stays put.
    let r = dir_renamed("dir-split", |r| {
        std::fs::create_dir_all(r.path().join("x")).unwrap();
        std::fs::create_dir_all(r.path().join("y")).unwrap();
        mv(r, "src/old/a.ts", "x/a.ts");
        mv(r, "src/old/b.ts", "y/b.ts");
        r.git(&["rm", "-q", "src/old/c.ts"]);
    });
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    let extra = by_path(&doc, "src/old/extra.ts");
    assert_eq!(extra["outcome"], "conflict");
    assert_eq!(extra["strategy"], "location");
    assert_eq!(extra["renamed_from"], serde_json::Value::Null);
    assert!(!git_merge(&r).0);
}

#[test]
fn preview_ignores_a_directory_the_side_still_has() {
    // main moves two of three files out of src/old, so the directory stays.
    let r = dir_renamed("dir-kept", |r| {
        std::fs::create_dir_all(r.path().join("lib/new")).unwrap();
        mv(r, "src/old/a.ts", "lib/new/a.ts");
        mv(r, "src/old/b.ts", "lib/new/b.ts");
    });
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    assert_eq!(doc["files"].as_array().unwrap().len(), 0, "{doc:#}");
    assert!(git_merge(&r).0);
}

/// Base has `files` (path, text); `feature` and `main` are built by the
/// closures.
fn branched(
    name: &str,
    files: &[(&str, &str)],
    feature: impl Fn(&Repo),
    main: impl Fn(&Repo),
) -> Repo {
    let r = Repo::new(name);
    for (path, text) in files {
        r.write(path, text);
    }
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    feature(&r);
    r.commit("feature");
    r.git(&["checkout", "-q", "main"]);
    main(&r);
    r.commit("main");
    r
}

/// `git mv`, creating the destination's directory first.
fn mvp(r: &Repo, from: &str, to: &str) {
    if let Some(dir) = Path::new(to).parent() {
        std::fs::create_dir_all(r.path().join(dir)).unwrap();
    }
    mv(r, from, to);
}

fn paths(doc: &serde_json::Value) -> Vec<String> {
    doc["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_string())
        .collect()
}

fn has(files: &[String], path: &str) -> bool {
    files.iter().any(|f| f == path)
}

#[test]
fn preview_infers_a_directory_renamed_to_the_top_level() {
    // main moves everything in src/old up to the top level; feature adds
    // src/old/extra.ts. merge-ort renames src/old to the root.
    let base = [
        ("src/old/a.ts", "a\n"),
        ("src/old/b.ts", "b\n"),
        ("src/old/c.ts", "c\n"),
    ];
    let r = branched(
        "dir-top",
        &base,
        |r| r.write("src/old/extra.ts", "export const extra = 9;\n"),
        |r| {
            for f in ["a", "b", "c"] {
                mvp(r, &format!("src/old/{f}.ts"), &format!("{f}.ts"));
            }
        },
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    assert_eq!(paths(&doc), vec!["extra.ts"], "{doc:#}");
    let extra = by_path(&doc, "extra.ts");
    assert_eq!(extra["renamed_from"], "src/old/extra.ts");
    assert_eq!(extra["outcome"], "conflict");
    assert_eq!(extra["strategy"], "location");
    assert_eq!(extra["git_would_conflict"], true);
    let (clean, files) = git_merge(&r);
    assert!(!clean);
    assert!(has(&files, "extra.ts"), "{files:?}");

    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    assert_eq!(by_path(&doc, "extra.ts")["outcome"], "clean");
    let (clean, files) = git_merge(&r);
    assert!(clean);
    assert!(has(&files, "extra.ts"), "{files:?}");
}

#[test]
fn preview_infers_a_subdirectory_merged_into_the_top_level() {
    // main moves x/y/sub/* to sub/* and deletes x/y/keep.ts: `x/y/sub ->
    // sub` and, one level up, `x/y -> ""`. feature adds a file to each.
    let base = [
        ("x/y/sub/a.ts", "a\n"),
        ("x/y/sub/b.ts", "b\n"),
        ("x/y/sub/c.ts", "c\n"),
        ("x/y/keep.ts", "k\n"),
    ];
    let r = branched(
        "dir-top-sub",
        &base,
        |r| {
            r.write("x/y/sub/extra.ts", "export const extra = 9;\n");
            r.write("x/y/new.ts", "export const n = 1;\n");
        },
        |r| {
            for f in ["a", "b", "c"] {
                mvp(r, &format!("x/y/sub/{f}.ts"), &format!("sub/{f}.ts"));
            }
            r.git(&["rm", "-q", "x/y/keep.ts"]);
        },
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    assert_eq!(paths(&doc), vec!["new.ts", "sub/extra.ts"], "{doc:#}");
    assert_eq!(by_path(&doc, "new.ts")["renamed_from"], "x/y/new.ts");
    assert_eq!(by_path(&doc, "new.ts")["strategy"], "location");
    assert_eq!(
        by_path(&doc, "sub/extra.ts")["renamed_from"],
        "x/y/sub/extra.ts"
    );
    let (clean, files) = git_merge(&r);
    assert!(!clean);
    assert!(
        has(&files, "new.ts") && has(&files, "sub/extra.ts"),
        "{files:?}"
    );

    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    let (clean, files) = git_merge(&r);
    assert!(clean);
    assert!(
        has(&files, "new.ts") && has(&files, "sub/extra.ts"),
        "{files:?}"
    );
}

#[test]
fn preview_never_renames_the_top_level() {
    // main moves every top-level file into lib/; the top level still exists,
    // so feature's new top-level file stays put.
    let base = [("a.ts", "a\n"), ("b.ts", "b\n"), ("c.ts", "c\n")];
    let r = branched(
        "dir-top-kept",
        &base,
        |r| r.write("new.ts", "export const n = 1;\n"),
        |r| {
            for f in ["a", "b", "c"] {
                mvp(r, &format!("{f}.ts"), &format!("lib/{f}.ts"));
            }
        },
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    assert!(paths(&doc).is_empty(), "{doc:#}");
    let (clean, files) = git_merge(&r);
    assert!(clean);
    assert!(has(&files, "new.ts"), "{files:?}");
}

#[test]
fn preview_ignores_a_directory_moved_into_its_own_subdirectory() {
    // main moves src/old/* into src/old/sub/*: src/old still exists, so it
    // is not renamed and feature's src/old/extra.ts stays.
    let base = [
        ("src/old/a.ts", "a\n"),
        ("src/old/b.ts", "b\n"),
        ("src/old/c.ts", "c\n"),
    ];
    let r = branched(
        "dir-into-sub",
        &base,
        |r| r.write("src/old/extra.ts", "export const extra = 9;\n"),
        |r| {
            for f in ["a", "b", "c"] {
                mvp(
                    r,
                    &format!("src/old/{f}.ts"),
                    &format!("src/old/sub/{f}.ts"),
                );
            }
        },
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    assert!(paths(&doc).is_empty(), "{doc:#}");
    let (clean, files) = git_merge(&r);
    assert!(clean);
    assert!(has(&files, "src/old/extra.ts"), "{files:?}");
}

#[test]
fn preview_moves_a_file_back_when_its_new_directory_is_merged_into_the_old() {
    // main merges src/old/sub into src/old; feature moves src/old/x.ts into
    // src/old/sub. The directory rename takes it back to src/old/x.ts (git's
    // rename-to-self), a location conflict by default.
    let base = [
        ("src/old/sub/a.ts", "a\n"),
        ("src/old/sub/b.ts", "b\n"),
        ("src/old/sub/c.ts", "c\n"),
        ("src/old/x.ts", "export const x = 1;\n"),
    ];
    let r = branched(
        "dir-self",
        &base,
        |r| mvp(r, "src/old/x.ts", "src/old/sub/x.ts"),
        |r| {
            for f in ["a", "b", "c"] {
                mvp(
                    r,
                    &format!("src/old/sub/{f}.ts"),
                    &format!("src/old/{f}.ts"),
                );
            }
        },
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    assert_eq!(paths(&doc), vec!["src/old/x.ts"], "{doc:#}");
    let x = by_path(&doc, "src/old/x.ts");
    assert_eq!(x["outcome"], "conflict");
    assert_eq!(x["strategy"], "location");
    assert_eq!(x["git_would_conflict"], true);
    // Where real git leaves x.ts on a rename-to-self depends on its version:
    // git 2.43 applies the directory rename (src/old/x.ts), newer merge-ort
    // releases may keep the file where feature put it. Either way git must
    // stop on a conflict, and the file must end up in exactly one place.
    let (clean, files) = git_merge(&r);
    assert!(!clean, "{files:?}");
    assert_one_of(&files, &["src/old/x.ts", "src/old/sub/x.ts"]);

    // With `merge.directoryRenames=true`, git 2.43 merges the rename to
    // self cleanly but newer merge-ort releases still conflict. The preview
    // must never promise a clean merge git may refuse, so it stays a
    // location conflict; git, whichever version, still places the file once.
    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    assert_eq!(paths(&doc), vec!["src/old/x.ts"], "{doc:#}");
    let x = by_path(&doc, "src/old/x.ts");
    assert_eq!(x["outcome"], "conflict");
    assert_eq!(x["strategy"], "location");
    assert_eq!(x["git_would_conflict"], true);
    let (_, files) = git_merge(&r);
    assert_one_of(&files, &["src/old/x.ts", "src/old/sub/x.ts"]);
}

/// Asserts exactly one of `paths` is in the index after a merge, naming the
/// git version on failure, for cases whose placement differs across gits.
fn assert_one_of(files: &[String], paths: &[&str]) {
    let found: Vec<&&str> = paths.iter().filter(|p| has(files, p)).collect();
    let version = Command::new("git")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    assert_eq!(
        found.len(),
        1,
        "{version}: want one of {paths:?} in {files:?}"
    );
}

#[test]
fn preview_follows_a_transitive_rename_but_never_chains_them() {
    // t6423 9c: feature renames z -> y and w -> x (w/f -> x/f); main renames
    // x -> z (x/{d,e} -> z/{d,e}). main's z/d and z/e follow z -> y, but
    // feature's x/f does not follow x -> z, because z itself was renamed.
    let base = [
        ("z/b", "b\n"),
        ("z/c", "c\n"),
        ("x/d", "d\n"),
        ("x/e", "e\n"),
        ("w/f", "f\n"),
    ];
    let r = branched(
        "dir-chain",
        &base,
        |r| {
            mvp(r, "z/b", "y/b");
            mvp(r, "z/c", "y/c");
            mvp(r, "w/f", "x/f");
        },
        |r| {
            mvp(r, "x/d", "z/d");
            mvp(r, "x/e", "z/e");
        },
    );
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    assert_eq!(paths(&doc), vec!["y/d", "y/e"], "{doc:#}");
    let d = by_path(&doc, "y/d");
    assert_eq!(d["renamed_from"], "x/d");
    assert_eq!(d["outcome"], "conflict");
    assert_eq!(d["strategy"], "location");
    let (clean, files) = git_merge(&r);
    assert!(!clean);
    for p in ["x/f", "y/b", "y/c", "y/d", "y/e"] {
        assert!(has(&files, p), "{p}: {files:?}");
    }
    assert!(!has(&files, "z/f"), "{files:?}");

    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(0), "{doc:#}");
    assert_eq!(paths(&doc), vec!["y/d", "y/e"], "{doc:#}");
    assert!(git_merge(&r).0);
}

#[test]
fn preview_keeps_a_file_whose_new_path_is_in_the_way() {
    // main moves src/old up to the top level, where index.ts and a docs/
    // directory already exist. feature's src/old/index.ts and src/old/docs
    // can't move there: git leaves them put and conflicts, even with
    // merge.directoryRenames=true. src/old/ok.ts moves cleanly.
    let base = [
        ("src/old/a.ts", "a\n"),
        ("src/old/b.ts", "b\n"),
        ("src/old/c.ts", "c\n"),
        ("index.ts", "export const top = 1;\n"),
        ("docs/readme.md", "docs\n"),
    ];
    let r = branched(
        "dir-in-the-way",
        &base,
        |r| {
            r.write("src/old/index.ts", "export const inner = 1;\n");
            r.write("src/old/docs", "a file named docs\n");
            r.write("src/old/ok.ts", "export const ok = 1;\n");
        },
        |r| {
            for f in ["a", "b", "c"] {
                mvp(r, &format!("src/old/{f}.ts"), &format!("{f}.ts"));
            }
        },
    );
    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    assert_eq!(
        paths(&doc),
        vec!["ok.ts", "src/old/docs", "src/old/index.ts"],
        "{doc:#}"
    );
    for p in ["src/old/docs", "src/old/index.ts"] {
        let f = by_path(&doc, p);
        assert_eq!(f["outcome"], "conflict", "{doc:#}");
        assert_eq!(f["strategy"], "location", "{doc:#}");
        assert_eq!(f["renamed_from"], serde_json::Value::Null, "{doc:#}");
        assert_eq!(f["git_would_conflict"], true, "{doc:#}");
    }
    assert_eq!(by_path(&doc, "ok.ts")["outcome"], "clean");
    let (clean, files) = git_merge(&r);
    assert!(!clean);
    for p in ["ok.ts", "index.ts", "src/old/index.ts", "src/old/docs"] {
        assert!(has(&files, p), "{p}: {files:?}");
    }
}

#[test]
fn preview_keeps_a_file_blocked_by_a_deleted_or_own_side_path() {
    // main moves src/old up to the top level and deletes the base's
    // index.ts; feature adds src/old/index.ts, src/old/docs and its own
    // top-level docs/readme.md. merge-ort's path_in_way also counts a path
    // the renaming side deleted, and a file or directory on the adding side,
    // so both stay put and conflict even with merge.directoryRenames=true.
    let base = [
        ("src/old/a.ts", "a\n"),
        ("src/old/b.ts", "b\n"),
        ("src/old/c.ts", "c\n"),
        ("index.ts", "export const top = 1;\n"),
    ];
    let r = branched(
        "dir-in-the-way-deleted",
        &base,
        |r| {
            r.write("src/old/index.ts", "export const inner = 1;\n");
            r.write("src/old/docs", "a file named docs\n");
            r.write("docs/readme.md", "docs\n");
            r.write("src/old/ok.ts", "export const ok = 1;\n");
        },
        |r| {
            for f in ["a", "b", "c"] {
                mvp(r, &format!("src/old/{f}.ts"), &format!("{f}.ts"));
            }
            r.git(&["rm", "-q", "index.ts"]);
        },
    );
    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    for p in ["src/old/docs", "src/old/index.ts"] {
        let f = by_path(&doc, p);
        assert_eq!(f["outcome"], "conflict", "{doc:#}");
        assert_eq!(f["strategy"], "location", "{doc:#}");
        assert_eq!(f["git_would_conflict"], true, "{doc:#}");
    }
    assert_eq!(by_path(&doc, "ok.ts")["outcome"], "clean");
    let (clean, files) = git_merge(&r);
    assert!(!clean, "{files:?}");
    for p in ["ok.ts", "src/old/index.ts", "src/old/docs"] {
        assert!(has(&files, p), "{p}: {files:?}");
    }
}

// ------------------------------------------------------- cross-file links

/// Use the built binary as the merge driver for `*.ts`.
fn install_driver(r: &Repo) {
    let driver = format!(
        "\"{}\" merge --marker-size %L %O %A %B %P",
        env!("CARGO_BIN_EXE_yonk")
    );
    r.git(&["config", "merge.yonk.driver", &driver]);
    let info = r.path().join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "*.ts merge=yonk\n").unwrap();
}

/// The unmerged paths of a real `git merge feature`, which it then aborts.
fn unmerged(r: &Repo) -> Vec<String> {
    let out = Command::new("git")
        .args(["merge", "--no-commit", "--no-ff", "-q", "feature"])
        .current_dir(r.path())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(r.path().join(".git/MERGE_HEAD").exists(), "{stderr}");
    let files = r.git(&["diff", "--name-only", "--diff-filter=U"]);
    let files: Vec<String> = files.lines().map(str::to_string).collect();
    assert_eq!(out.status.success(), files.is_empty(), "{stderr}");
    r.git(&["merge", "--abort"]);
    files
}

/// A file with `foo` returning `value` and enough other code for git to follow
/// a rename.
fn lib(value: &str) -> String {
    format!(
        "export function foo() {{\n  return {value};\n}}\n\n\
         export function stays() {{\n  const a = 1;\n  const b = 2;\n  const c = 3;\n  \
         return a + b + c;\n}}\n"
    )
}

/// A file whose last function, `name`, calls `callee`; without a name, the
/// file before it was added.
fn user(name: &str, callee: &str) -> String {
    let base = "export function first() {\n  const x = 1;\n  const y = 2;\n  \
                return x + y;\n}\n";
    if name.is_empty() {
        return base.to_string();
    }
    format!("{base}\nexport function {name}() {{\n  return {callee}();\n}}\n")
}

/// Bead yonk-ttoqt: a file whose new code uses an entity that an earlier file
/// of the merge left in conflict keeps git's conflict in the driver, so the
/// preview must say so. Each case is checked against a real merge.
#[test]
fn preview_keeps_gits_conflict_for_a_cross_file_link() {
    // `bar` and `foo` on one line each, and a broken last function.
    let two = |f: u32, b: u32, end: &str| {
        format!(
            "export function bar() {{ return {b}; }}\nexport function foo() {{ return {f}; }}\n\n\
             export function stays() {{\n  return 1;\n}}\n\nexport function last() {{\n  return {end};\n}}\n"
        )
    };
    let broken = "((1";
    // A path and its text; `""` for no file.
    type Files = Vec<(&'static str, String)>;
    struct Case {
        name: &'static str,
        style: &'static str,
        base: Files,
        ours: Files,
        theirs: Files,
        /// The unmerged paths of the merge.
        unmerged: &'static [&'static str],
        /// The file that uses the entity, and whether it stays clean.
        user: (&'static str, bool),
    }
    // `foo` conflicts in `conflict`, and both sides add a caller of `callee`
    // to `user`.
    let plain = |conflict: &'static str, user_path: &'static str, callee: &str| {
        [
            vec![(conflict, lib("1")), (user_path, user("", ""))],
            vec![(conflict, lib("2")), (user_path, user("ours", callee))],
            vec![(conflict, lib("3")), (user_path, user("theirs", callee))],
        ]
    };
    let case = |name, style, [base, ours, theirs]: [Files; 3], unmerged, user| Case {
        name,
        style,
        base,
        ours,
        theirs,
        unmerged,
        user,
    };
    let styled = |callee: &str| {
        [
            vec![("z.ts", two(1, 1, "1")), ("b.ts", user("", ""))],
            vec![("z.ts", two(2, 9, broken)), ("b.ts", user("ours", callee))],
            vec![("z.ts", two(3, 9, "1")), ("b.ts", user("theirs", callee))],
        ]
    };
    let cases = [
        case(
            "bead",
            "merge",
            plain("z.ts", "b.ts", "foo"),
            &["b.ts", "z.ts"],
            ("b.ts", false),
        ),
        case(
            "user-merged-first",
            "merge",
            plain("a.ts", "z.ts", "foo"),
            &["a.ts"],
            ("z.ts", true),
        ),
        case(
            "other-callee",
            "merge",
            plain("z.ts", "b.ts", "stays"),
            &["z.ts"],
            ("b.ts", true),
        ),
        case(
            "path-prefix",
            "merge",
            plain("a.ts", "a.ts.ts", "foo"),
            &["a.ts", "a.ts.ts"],
            ("a.ts.ts", false),
        ),
        case(
            "path-prefix-reversed",
            "merge",
            plain("a.ts.ts", "a.ts", "foo"),
            &["a.ts.ts"],
            ("a.ts", true),
        ),
        case(
            "unparsable",
            "merge",
            [
                vec![("z.ts", lib("1")), ("b.ts", user("", ""))],
                vec![("z.ts", lib(broken)), ("b.ts", user("ours", "foo"))],
                vec![("z.ts", lib("3")), ("b.ts", user("theirs", "foo"))],
            ],
            &["b.ts", "z.ts"],
            ("b.ts", false),
        ),
        case(
            "renamed-apart",
            "merge",
            [
                vec![("a.ts", lib("1")), ("b.ts", user("", ""))],
                vec![
                    ("a.ts", String::new()),
                    ("a1.ts", lib("2")),
                    ("b.ts", user("ours", "foo")),
                ],
                vec![
                    ("a.ts", String::new()),
                    ("a2.ts", lib("3")),
                    ("b.ts", user("theirs", "foo")),
                ],
            ],
            &["a.ts", "a1.ts", "a2.ts", "b.ts"],
            ("b.ts", false),
        ),
        // Merged after `m.ts` at its new path; before it at its old one.
        case(
            "renamed-user",
            "merge",
            [
                vec![("m.ts", lib("1")), ("z.ts", user("", ""))],
                vec![("m.ts", lib("2")), ("z.ts", user("ours", "foo"))],
                vec![
                    ("m.ts", lib("3")),
                    ("z.ts", String::new()),
                    ("b.ts", user("theirs", "foo")),
                ],
            ],
            &["b.ts", "m.ts"],
            ("b.ts", false),
        ),
        // Both sides change `bar` alike, just before the conflict in `foo`:
        // only a diff3 block starts at `bar`, and is named after it.
        case(
            "style-merge",
            "merge",
            styled("bar"),
            &["z.ts"],
            ("b.ts", true),
        ),
        case(
            "style-diff3",
            "diff3",
            styled("bar"),
            &["b.ts", "z.ts"],
            ("b.ts", false),
        ),
    ];
    for c in cases {
        let r = Repo::new(&format!("link-{}", c.name));
        let put = |files: &Files, message: &str| {
            for (path, text) in files {
                if text.is_empty() {
                    std::fs::remove_file(r.path().join(path)).unwrap();
                } else {
                    r.write(path, text);
                }
            }
            r.commit(message);
        };
        put(&c.base, "base");
        r.git(&["checkout", "-q", "-b", "feature"]);
        put(&c.theirs, "feature");
        r.git(&["checkout", "-q", "main"]);
        put(&c.ours, "main");
        r.git(&["config", "merge.conflictStyle", c.style]);
        install_driver(&r);

        let (code, doc) = json(&r, &["preview", "feature", "--json"]);
        assert_eq!(unmerged(&r), c.unmerged, "{}: git", c.name);
        assert_eq!(code, Some(1), "{}: {doc:#}", c.name);
        let (path, clean) = c.user;
        let f = by_path(&doc, path);
        let want = if clean {
            ("clean", "entity")
        } else {
            ("conflict", "line")
        };
        let got = (f["outcome"].as_str(), f["strategy"].as_str());
        assert_eq!(got, (Some(want.0), Some(want.1)), "{}: {doc:#}", c.name);
        assert_eq!(f["conflicts"], u32::from(!clean), "{}: {doc:#}", c.name);
        assert_eq!(f["git_would_conflict"], true, "{}: {doc:#}", c.name);
        // A file renamed apart is listed once, at its old path.
        let conflicted: Vec<&str> = doc["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["outcome"] == "conflict")
            .filter_map(|f| f["path"].as_str())
            .collect();
        let listed: Vec<&str> = c
            .unmerged
            .iter()
            .copied()
            .filter(|p| !["a1.ts", "a2.ts"].contains(p))
            .collect();
        assert_eq!(conflicted, listed, "{}: {doc:#}", c.name);
    }
}

// ------------------------------------------------- a file against a directory

type Step = fn(&Repo);
/// The base's files: (path, text).
type Base<'a> = &'a [(&'a str, &'a str)];

#[test]
fn preview_flags_a_file_where_the_merge_needs_a_directory() {
    let keep = ("keep.ts", "export const keep = 1;\n");
    let a = four(1, 4);
    // (name, base, ours, theirs, the path in conflict)
    let cases: [(&str, Base, Step, Step, &str); 5] = [
        (
            "file-dir",
            &[keep],
            |r| r.write("x", "file\n"),
            |r| r.write("x/y.ts", "export const y = 1;\n"),
            "x",
        ),
        (
            "dir-file",
            &[keep],
            |r| r.write("x/y.ts", "export const y = 1;\n"),
            |r| r.write("x", "file\n"),
            "x",
        ),
        (
            "file-dir-nested",
            &[keep],
            |r| r.write("x/d", "file\n"),
            |r| r.write("x/d/y.ts", "export const y = 1;\n"),
            "x/d",
        ),
        (
            "file-dir-rename",
            &[keep, ("a", &a)],
            |r| r.write("x", "file\n"),
            |r| mvp(r, "a", "x/a"),
            "x",
        ),
        (
            "file-dir-replaced",
            &[keep, ("x/y.ts", "export const y = 1;\n")],
            |r| {
                r.git(&["rm", "-q", "-r", "x"]);
                r.write("x", "file\n");
            },
            |r| r.write("x/z", "z\n"),
            "x",
        ),
    ];
    for (name, base, ours, theirs, path) in cases {
        let r = branched(name, base, theirs, ours);
        let (code, doc) = json(&r, &["preview", "feature", "--json"]);
        assert_eq!(code, Some(1), "{name}: {doc:#}");
        assert_eq!(paths(&doc), [path], "{name}: {doc:#}");
        let f = by_path(&doc, path);
        assert_eq!(f["outcome"], "conflict", "{name}: {doc:#}");
        assert_eq!(f["strategy"], "location", "{name}: {doc:#}");
        assert_eq!(f["conflicts"], 1, "{name}: {doc:#}");
        assert_eq!(f["renamed_from"], serde_json::Value::Null, "{name}");
        assert_eq!(f["git_would_conflict"], true, "{name}: {doc:#}");
        assert_eq!(doc["total"]["both"], 1, "{name}: {doc:#}");
        assert_eq!(doc["total"]["conflicted"], 1, "{name}: {doc:#}");
        let (clean, files) = git_merge(&r);
        assert!(!clean, "{name}: {files:?}");
        let aside = [format!("{path}~HEAD"), format!("{path}~feature")];
        assert!(
            aside.iter().any(|p| has(&files, p)),
            "{name}: git moves the file aside: {files:?}"
        );
    }
}

#[test]
fn preview_keeps_a_file_and_directory_that_never_meet_clean() {
    let keep = ("keep.ts", "export const keep = 1;\n");
    let y = four(1, 4);
    let cases: [(&str, Base, Step, Step); 4] = [
        (
            "untouched-file-replaced",
            &[keep, ("x", "file\n")],
            |r| r.write("keep.ts", "export const keep = 2;\n"),
            |r| {
                r.git(&["rm", "-q", "x"]);
                r.write("x/y.ts", "export const y = 1;\n");
            },
        ),
        (
            "untouched-dir-replaced",
            &[keep, ("x/y.ts", "export const y = 1;\n")],
            |r| {
                r.git(&["rm", "-q", "-r", "x"]);
                r.write("x", "file\n");
            },
            |r| r.write("keep.ts", "export const keep = 2;\n"),
        ),
        (
            "file-renamed-to-its-dir",
            &[keep, ("x/y", &y)],
            |r| {
                mv(r, "x/y", "y.tmp");
                let _ = std::fs::remove_dir(r.path().join("x"));
                mv(r, "y.tmp", "x");
            },
            |r| r.write("x/y", &four(1, 5)),
        ),
        (
            "name-sorted-between",
            &[keep],
            |r| r.write("x", "file\n"),
            |r| r.write("x-1", "other\n"),
        ),
    ];
    for (name, base, ours, theirs) in cases {
        let r = branched(name, base, theirs, ours);
        let (code, doc) = json(&r, &["preview", "feature", "--json"]);
        assert_eq!(code, Some(0), "{name}: {doc:#}");
        assert_eq!(doc["clean"], true, "{name}: {doc:#}");
        let (clean, files) = git_merge(&r);
        assert!(clean, "{name}: {files:?}");
    }
}

#[test]
fn preview_flags_an_unchanged_file_a_directory_rename_moves_below() {
    // feature renames old/ to nu/, so main's new old/x/y follows to nu/x/y,
    // but nu/x is a file neither side changed. Not compared with `git merge`:
    // git 2.43 exits 0 here and silently loses nu/x.
    let r = branched(
        "moved-below-a-file",
        &[("old/a", &four(1, 4)), ("nu/x", "file\n")],
        |r| mvp(r, "old/a", "nu/a"),
        |r| {
            r.write("old/x/y", "y\n");
            r.write("old/z", "z\n");
        },
    );
    r.git(&["config", "merge.directoryRenames", "true"]);
    let (code, doc) = json(&r, &["preview", "feature", "--json"]);
    assert_eq!(code, Some(1), "{doc:#}");
    let f = by_path(&doc, "nu/x");
    assert_eq!(f["outcome"], "conflict", "{doc:#}");
    assert_eq!(f["strategy"], "location", "{doc:#}");
    assert_eq!(f["git_would_conflict"], true, "{doc:#}");
    assert_eq!(by_path(&doc, "nu/z")["outcome"], "clean", "{doc:#}");
}

// ------------------------------------------------------------- submodules

/// One entry of a commit's tree: its path, and what is there.
type Entry<'a> = (&'a str, Item);

#[derive(Clone, Debug)]
enum Item {
    Text(String),
    Exec(String),
    Link(String),
    /// A submodule at this commit, which need not exist.
    Sub(String),
}

/// A made-up commit id.
fn made_up(n: usize) -> String {
    format!("{:040x}", 0xabc_0000 + n)
}

fn sub(n: usize) -> Item {
    Item::Sub(made_up(n))
}

fn text(s: &str) -> Item {
    Item::Text(s.to_string())
}

/// Commit the trees `base`, `ours` (on `main`) and `theirs` (on `feature`)
/// with `git fast-import`, which needs neither files nor real submodules.
fn import(r: &Repo, base: &[Entry], ours: &[Entry], theirs: &[Entry]) {
    use std::io::Write;
    let mut stream = String::new();
    for (n, (branch, tree)) in [("base", base), ("main", ours), ("feature", theirs)]
        .into_iter()
        .enumerate()
    {
        stream += &format!("commit refs/heads/{branch}\nmark :{}\n", n + 1);
        stream += "committer Tester <t@example.com> 0 +0000\ndata 1\nc\n";
        if n > 0 {
            stream += "from :1\ndeleteall\n";
        }
        for (path, item) in tree {
            let (mode, data) = match item {
                Item::Sub(id) => {
                    stream += &format!("M 160000 {id} {path}\n");
                    continue;
                }
                Item::Text(data) => ("100644", data),
                Item::Exec(data) => ("100755", data),
                Item::Link(data) => ("120000", data),
            };
            stream += &format!("M {mode} inline {path}\ndata {}\n{data}\n", data.len());
        }
    }
    let mut child = Command::new("git")
        .args(["fast-import", "--quiet", "--force"])
        .current_dir(r.path())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(stream.as_bytes()).unwrap();
    drop(stdin);
    assert!(child.wait().unwrap().success(), "{stream}");
}

/// Whether `git merge-tree` merges `feature` into `main` cleanly, and the
/// paths it leaves in conflict, sorted, each as it was before git moved it out
/// of the way. Git names no path for a file it kept out of a renamed directory
/// ("Existing file/dir ... in the way"), though that merge is not clean.
fn merge_tree(r: &Repo) -> (bool, Vec<String>) {
    let out = Command::new("git")
        .args(["merge-tree", "--write-tree", "--name-only", "--no-messages"])
        .args(["main", "feature"])
        .current_dir(r.path())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    let code = out.status.code();
    assert!(matches!(code, Some(0 | 1)), "git merge-tree: {out:?}");
    let listed = String::from_utf8(out.stdout).unwrap();
    // The first line is the merged tree.
    let mut paths: Vec<String> = listed
        .lines()
        .skip(1)
        .map(|p| p.trim_end_matches("~main").trim_end_matches("~feature"))
        .map(str::to_string)
        .collect();
    paths.sort();
    paths.dedup();
    (code == Some(0), paths)
}

/// Preview `feature` into `main`: the report and its conflicted paths.
fn previewed(r: &Repo) -> (serde_json::Value, Vec<String>) {
    let (code, doc) = json(r, &["preview", "feature", "--into", "main", "--json"]);
    let mut paths: Vec<String> = doc["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["outcome"] == "conflict")
        .map(|f| {
            assert_eq!(f["git_would_conflict"], true, "{f:#}");
            f["path"].as_str().unwrap().to_string()
        })
        .collect();
    paths.sort();
    paths.dedup();
    assert_eq!(code, Some(i32::from(!paths.is_empty())), "{doc:#}");
    (doc, paths)
}

#[test]
fn preview_merges_every_mix_of_submodules_and_files_like_git() {
    const KINDS: [&str; 7] = ["none", "text1", "text2", "exec1", "link", "sub1", "sub2"];
    // Everything is unique to its path, so that no renames pair up.
    let item = |kind: usize, path: &str, n: usize| match KINDS[kind] {
        "text1" => Some(Item::Text(format!("one of {path}\n"))),
        "text2" => Some(Item::Text(format!("two of {path}\n"))),
        "exec1" => Some(Item::Exec(format!("one of {path}\n"))),
        "link" => Some(Item::Link(format!("to-{path}"))),
        "sub1" => Some(sub(2 * n)),
        "sub2" => Some(sub(2 * n + 1)),
        _ => None,
    };
    let count = KINDS.len();
    let all: Vec<(String, [usize; 3])> = (0..count.pow(3))
        .map(|n| [n / count / count, n / count % count, n % count])
        .map(|v| (v.map(|k| KINDS[k]).join("-") + ".txt", v))
        .collect();
    let tree = |side: usize| -> Vec<Entry> {
        let entry = |(n, (path, v)): (usize, &'_ (String, [usize; 3]))| {
            item(v[side], path, n).map(|item| (n, item))
        };
        all.iter()
            .enumerate()
            .filter_map(entry)
            .map(|(n, item)| (all[n].0.as_str(), item))
            .collect()
    };
    let r = Repo::new("sub-matrix");
    import(&r, &tree(0), &tree(1), &tree(2));
    let (_, conflicts) = previewed(&r);
    assert_eq!((false, conflicts.clone()), merge_tree(&r));
    // The two reported false cleans, in both side orders.
    for path in [
        "text1-sub1-none.txt",
        "text1-none-sub1.txt",
        "text1-sub1-sub2.txt",
        "text1-sub2-sub1.txt",
        "none-sub1-sub2.txt",
        "none-sub2-sub1.txt",
    ] {
        assert!(has(&conflicts, path), "{path}: {conflicts:#?}");
    }
}

#[test]
fn preview_follows_submodules_like_git() {
    let modules = "[submodule \"x\"]\n\tpath = x\n\turl = ./x\n\tignore = all\n";
    let old = || ("old/a", text("moved\n"));
    let new = || ("nu/a", text("moved\n"));
    let keep = || ("keep", text("keep\n"));
    /// (name, base, ours, theirs, merge.directoryRenames, conflicted paths)
    type Case<'a> = (
        &'a str,
        Vec<Entry<'a>>,
        Vec<Entry<'a>>,
        Vec<Entry<'a>>,
        &'a str,
        Vec<&'a str>,
    );
    let cases: Vec<Case> = vec![
        (
            "against-a-directory",
            vec![keep()],
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("x/y.ts", text("y\n"))],
            "conflict",
            vec!["x"],
        ),
        (
            "renamed-and-deleted",
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("y", sub(1))],
            vec![keep()],
            "conflict",
            vec!["y"],
        ),
        (
            "renamed-and-replaced-by-a-file",
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("y", sub(1))],
            vec![keep(), ("x", text("file\n"))],
            "conflict",
            vec!["y"],
        ),
        (
            "renamed-apart",
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("y", sub(1))],
            vec![keep(), ("z", sub(1))],
            "conflict",
            vec!["x"],
        ),
        (
            "bumped-apart-under-ignore-all",
            vec![(".gitmodules", text(modules)), ("x", sub(1))],
            vec![(".gitmodules", text(modules)), ("x", sub(2))],
            vec![(".gitmodules", text(modules)), ("x", sub(3))],
            "conflict",
            vec!["x"],
        ),
        (
            "directory-rename-onto-a-submodule",
            vec![old(), ("nu/s", sub(1))],
            vec![new(), ("nu/s", sub(1))],
            vec![old(), ("nu/s", sub(1)), ("old/s", sub(2))],
            "true",
            vec!["old/s"],
        ),
        (
            "added-in-a-renamed-directory-by-default",
            vec![old()],
            vec![new()],
            vec![old(), ("old/s", sub(1))],
            "conflict",
            vec!["nu/s"],
        ),
        (
            "added-in-a-renamed-directory",
            vec![old()],
            vec![new()],
            vec![old(), ("old/s", sub(1))],
            "true",
            vec![],
        ),
        (
            "renamed-and-bumped",
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("y", sub(1))],
            vec![keep(), ("x", sub(2))],
            "conflict",
            vec![],
        ),
        (
            "same-bump",
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("x", sub(2))],
            vec![keep(), ("x", sub(2))],
            "conflict",
            vec![],
        ),
        (
            "one-sided-bump",
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("x", sub(2))],
            "conflict",
            vec![],
        ),
        (
            "directory-replaced-and-edited",
            vec![keep(), ("x/a.ts", text("one\n"))],
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("x/a.ts", text("two\n"))],
            "conflict",
            vec!["x", "x/a.ts"],
        ),
        (
            "directory-replaced-and-added-to",
            vec![keep(), ("x/a.ts", text("one\n"))],
            vec![keep(), ("x", sub(1))],
            vec![keep(), ("x/a.ts", text("one\n")), ("x/b.ts", text("b\n"))],
            "conflict",
            vec!["x"],
        ),
        (
            "directory-renamed-and-replaced-by-default",
            vec![("x/a.ts", text("moved\n"))],
            vec![("nu/a.ts", text("moved\n")), ("x", sub(1))],
            vec![("x/a.ts", text("moved\n")), ("x/b.ts", text("b\n"))],
            "conflict",
            vec!["nu/b.ts"],
        ),
        (
            "directory-renamed-and-replaced",
            vec![("x/a.ts", text("moved\n"))],
            vec![("nu/a.ts", text("moved\n")), ("x", sub(1))],
            vec![("x/a.ts", text("moved\n")), ("x/b.ts", text("b\n"))],
            "true",
            vec![],
        ),
        (
            "code-path-bumped-both",
            vec![keep(), ("x.ts", sub(1))],
            vec![keep(), ("x.ts", sub(2))],
            vec![keep(), ("x.ts", sub(3))],
            "conflict",
            vec!["x.ts"],
        ),
        (
            // Git pairs up only equal commits: a delete and two new submodules.
            "code-path-bumped-and-moved-apart",
            vec![keep(), ("x.ts", sub(1))],
            vec![keep(), ("y.ts", sub(2))],
            vec![keep(), ("z.ts", sub(3))],
            "conflict",
            vec![],
        ),
        (
            "code-path-renamed-apart",
            vec![keep(), ("x.ts", sub(1))],
            vec![keep(), ("y.ts", sub(1))],
            vec![keep(), ("z.ts", sub(1))],
            "conflict",
            vec!["x.ts"],
        ),
    ];
    for (name, base, ours, theirs, renames, want) in cases {
        for (side, a, b) in [("as-is", &ours, &theirs), ("swapped", &theirs, &ours)] {
            let name = format!("{name}-{side}");
            let r = Repo::new(&format!("sub-{name}"));
            import(&r, &base, a, b);
            // Git reads `ignore` from the checked-out .gitmodules.
            r.git(&["reset", "-q", "--hard", "main"]);
            r.git(&["config", "merge.directoryRenames", renames]);
            let (doc, conflicts) = previewed(&r);
            assert_eq!(conflicts, want, "{name}: {doc:#}");
            let git = merge_tree(&r);
            assert_eq!(git.0, want.is_empty(), "{name}: {git:?}");
            if name.contains("renamed-apart") {
                // Git lists the new paths too.
                assert!(has(&git.1, want[0]), "{name}: {git:?}");
            } else if !git.1.is_empty() {
                // It names no path for a file it kept out of a directory.
                assert_eq!(conflicts, git.1, "{name}: {doc:#}");
            }
        }
    }
}

#[test]
fn preview_fast_forwards_a_submodule_like_git() {
    let r = Repo::new("sub-fast-forward");
    r.git(&["init", "-q", "-b", "main", "sub"]);
    let commit = |msg: &str| {
        r.git(&["-C", "sub", "commit", "-q", "--allow-empty", "-m", msg]);
        r.git(&["-C", "sub", "rev-parse", "HEAD"])
    };
    let older = commit("older");
    let base = commit("base");
    let ahead = commit("ahead");
    let further = commit("further");
    r.git(&["-C", "sub", "checkout", "-q", "--detach", &base]);
    let aside = commit("aside");
    let set = |b: &str, o: &str, t: &str| {
        let tree = |id: &str| [("sub", Item::Sub(id.to_string()))];
        import(&r, &tree(b), &tree(o), &tree(t));
    };
    let missing = made_up(1);
    for (name, o, t, clean) in [
        ("theirs contains ours", &ahead, &further, true),
        ("ours contains theirs", &further, &ahead, true),
        ("diverged", &ahead, &aside, false),
        ("theirs went back", &ahead, &older, false),
        ("ours went back", &older, &ahead, false),
        ("not fetched", &ahead, &missing, false),
    ] {
        set(&base, o, t);
        let (doc, conflicts) = previewed(&r);
        let f = by_path(&doc, "sub");
        let want = if clean {
            ("clean", "trivial", 0, false)
        } else {
            ("conflict", "line", 1, true)
        };
        assert_eq!(f["outcome"], want.0, "{name}: {doc:#}");
        assert_eq!(f["strategy"], want.1, "{name}: {doc:#}");
        assert_eq!(f["conflicts"], want.2, "{name}: {doc:#}");
        assert_eq!(f["git_would_conflict"], want.3, "{name}: {doc:#}");
        assert_eq!((clean, conflicts), merge_tree(&r), "{name}: {doc:#}");
    }

    // A hook's environment must not send the question to the superproject.
    set(&base, &ahead, &further);
    assert_eq!(merge_tree(&r), (true, vec![]));
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["preview", "feature", "--into", "main"])
        .current_dir(r.path())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_OBJECT_DIRECTORY", r.path().join(".git/objects"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");

    // From a subdirectory too.
    std::fs::create_dir(r.path().join("dir")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["preview", "feature", "--into", "main"])
        .current_dir(r.path().join("dir"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");

    // With the repository elsewhere and a `.git` file, as `git submodule` makes.
    r.git(&["init", "-q", "--separate-git-dir", "elsewhere.git", "sub"]);
    assert!(r.path().join("sub/.git").is_file());
    for (theirs, want) in [(&aside, false), (&further, true)] {
        set(&base, &ahead, theirs);
        let (doc, conflicts) = previewed(&r);
        assert_eq!(conflicts.is_empty(), want, "{doc:#}");
        assert_eq!((want, conflicts), merge_tree(&r), "{doc:#}");
    }

    // Without the submodule's repository nobody knows, so it conflicts, even
    // when the commits are in the superproject.
    r.git(&["fetch", "-q", "./sub", &further]);
    std::fs::rename(r.path().join("sub/.git"), r.path().join("aside.git")).unwrap();
    assert_eq!(previewed(&r).1, ["sub"]);
    // An empty `.git` is no repository either.
    std::fs::create_dir(r.path().join("sub/.git")).unwrap();
    assert_eq!(previewed(&r).1, ["sub"]);
}
