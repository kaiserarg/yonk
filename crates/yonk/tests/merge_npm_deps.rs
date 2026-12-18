//! The cross-file npm dependency break at merge time (bead yonk-jmjg): one
//! side removes a package from `package.json`, the other adds an import of
//! it. `yonk check` reports it (bead yonk-o8vv); the merge driver, which
//! git runs one file at a time, must not report the script clean either.
//! Real `git merge` runs with yonk registered as the driver.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        // Keep the user's and system git config out of the test.
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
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
        .env("YONK_STATS", "0")
        .output()
        .expect("git runs")
}

fn ok(dir: &Path, args: &[&str]) {
    let out = git(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Removes the temp repo even when an assertion fails.
struct TempRepo(PathBuf);

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for TempRepo {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

fn write(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// A repo whose `main` (ours) and `feature` (theirs) each changed `base`'s
/// files as given, with yonk as the driver for scripts.
fn repo(
    name: &str,
    base: &[(&str, &str)],
    ours: &[(&str, &str)],
    theirs: &[(&str, &str)],
) -> TempRepo {
    let dir = std::env::temp_dir().join(format!("yonk-npm-deps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = TempRepo(dir);
    ok(&dir, &["init", "-q", "-b", "main"]);
    let driver = format!(
        "{} merge --marker-size %L %O %A %B %P",
        env!("CARGO_BIN_EXE_yonk")
    );
    ok(&dir, &["config", "merge.yonk.driver", &driver]);
    write(
        &dir,
        &[(".gitattributes", "*.ts merge=yonk\n*.js merge=yonk\n")],
    );
    write(&dir, base);
    ok(&dir, &["add", "-A"]);
    ok(&dir, &["commit", "-q", "-m", "base"]);
    ok(&dir, &["checkout", "-q", "-b", "feature"]);
    write(&dir, theirs);
    ok(&dir, &["commit", "-q", "--allow-empty", "-am", "theirs"]);
    ok(&dir, &["checkout", "-q", "main"]);
    write(&dir, ours);
    ok(&dir, &["commit", "-q", "--allow-empty", "-am", "ours"]);
    dir
}

const PKG: &str = r#"{
  "name": "x",
  "dependencies": {
    "lodash": "^4.17.21",
    "rxjs": "^7.8.0"
  }
}
"#;
/// nestjs/swagger v12: lodash replaced with es-toolkit.
const PKG_NO_LODASH: &str = r#"{
  "name": "x",
  "dependencies": {
    "es-toolkit": "^1.39.0",
    "rxjs": "^7.8.0"
  }
}
"#;
const SRC: &str = "import { a } from './a';

export function f() {
  return a;
}

export function g() {
  return 1;
}
";
const SRC_LODASH: &str = "import { cloneDeep } from 'lodash';
import { a } from './a';

export function f() {
  return cloneDeep(a);
}

export function g() {
  return 1;
}
";
/// The same import with its quoted specifier on a line of its own.
const SRC_SPLIT_LODASH: &str = "import {
  cloneDeep,
} from
  'lodash';
import { a } from './a';

export function f() {
  return cloneDeep(a);
}

export function g() {
  return 1;
}
";
/// The other side's unrelated edit, so both sides change the script.
const SRC_G2: &str = "import { a } from './a';

export function f() {
  return a;
}

export function g() {
  return 2;
}
";

fn read(dir: &Path, path: &str) -> String {
    std::fs::read_to_string(dir.join(path)).unwrap()
}

fn merge(dir: &Path) -> (Output, String) {
    let out = git(dir, &["merge", "--no-edit", "feature"]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    (out, err)
}

#[test]
fn lodash_removed_on_one_side_and_imported_on_the_other_conflicts() {
    let dir = repo(
        "lodash",
        &[("package.json", PKG), ("lib/w.ts", SRC)],
        &[("lib/w.ts", SRC_LODASH)],
        &[("package.json", PKG_NO_LODASH), ("lib/w.ts", SRC_G2)],
    );
    let (out, err) = merge(&dir);
    assert!(!out.status.success(), "must not merge clean: {err}");
    assert!(
        err.contains(
            "lib/w.ts: theirs removed `lodash` from package.json, but ours added an import \
             of it that the merge kept"
        ),
        "stderr: {err}"
    );
    let merged = read(&dir, "lib/w.ts");
    assert!(
        merged.starts_with("<<<<<<< ours")
            && merged.contains("\nimport { cloneDeep } from 'lodash';\n=======\n>>>>>>> theirs\n"),
        "{merged}"
    );
    // The rest of the merge is the clean entity merge.
    assert!(merged.contains("return cloneDeep(a);") && merged.contains("return 2;"));
    let status =
        String::from_utf8_lossy(&git(&dir, &["status", "--porcelain"]).stdout).into_owned();
    assert!(status.contains("UU lib/w.ts"), "{status}");
}

#[test]
fn split_lodash_import_conflicts_against_the_dependency_removal() {
    let dir = repo(
        "split-lodash",
        &[("package.json", PKG), ("lib/w.ts", SRC)],
        &[("lib/w.ts", SRC_SPLIT_LODASH)],
        &[("package.json", PKG_NO_LODASH), ("lib/w.ts", SRC_G2)],
    );
    let (out, err) = merge(&dir);
    assert!(!out.status.success(), "must not merge clean: {err}");
    assert!(
        err.contains(
            "lib/w.ts: theirs removed `lodash` from package.json, but ours added an import \
             of it that the merge kept"
        ),
        "stderr: {err}"
    );
    let merged = read(&dir, "lib/w.ts");
    assert!(
        merged.starts_with("<<<<<<< ours")
            && merged.contains(
                "\nimport {\n  cloneDeep,\n} from\n  'lodash';\n=======\n>>>>>>> theirs\n"
            ),
        "the conflict must enclose the whole multiline import: {merged}"
    );
    assert!(
        merged.contains("return cloneDeep(a);") && merged.contains("return 2;"),
        "{merged}"
    );
}

#[test]
fn split_lodash_import_with_a_retained_dependency_merges_cleanly() {
    let dir = repo(
        "split-kept",
        &[("package.json", PKG), ("lib/w.ts", SRC)],
        &[("lib/w.ts", SRC_SPLIT_LODASH)],
        &[
            ("package.json", &PKG.replace("^7.8.0", "^7.8.2")),
            ("lib/w.ts", SRC_G2),
        ],
    );
    let (out, err) = merge(&dir);
    assert!(out.status.success(), "clean merge expected: {err}");
    assert!(!err.contains("lodash"), "stderr: {err}");
    let merged = read(&dir, "lib/w.ts");
    assert!(!merged.contains("<<<<<<<"), "{merged}");
    assert!(
        merged.contains("import {\n  cloneDeep,\n} from\n  'lodash';")
            && merged.contains("return cloneDeep(a);")
            && merged.contains("return 2;"),
        "{merged}"
    );
}

#[test]
fn nestjs_swagger_0b244611a479_conflicts_in_diff3_style() {
    // The swagger merge: one side (here theirs) adds `import { cloneDeep }
    // from 'lodash'` to a service, the other moves package.json from
    // lodash to es-toolkit.
    let path = "lib/services/schema-object-factory.ts";
    let dir = repo(
        "swagger",
        &[("package.json", PKG), (path, SRC)],
        &[("package.json", PKG_NO_LODASH), (path, SRC_G2)],
        &[(path, SRC_LODASH)],
    );
    ok(&dir, &["config", "merge.conflictStyle", "diff3"]);
    let (out, err) = merge(&dir);
    assert!(!out.status.success(), "must not merge clean: {err}");
    assert!(
        err.contains(&format!(
            "{path}: ours removed `lodash` from package.json, but theirs added an import of it"
        )),
        "stderr: {err}"
    );
    let merged = read(&dir, path);
    assert!(
        merged.contains(
            "=======\nimport { cloneDeep } from 'lodash';\n>>>>>>> theirs\nimport { a } from './a';\n"
        ) && merged.contains("||||||| base\n"),
        "{merged}"
    );
}

#[test]
fn unchanged_workspace_root_that_declares_the_package_keeps_the_merge_clean() {
    let root = r#"{ "private": true, "devDependencies": { "lodash": "^4.17.21" } }
"#;
    let path = "packages/a/src/w.ts";
    let dir = repo(
        "workspace",
        &[
            ("package.json", root),
            ("packages/a/package.json", PKG),
            (path, SRC),
        ],
        &[(path, SRC_LODASH)],
        &[("packages/a/package.json", PKG_NO_LODASH), (path, SRC_G2)],
    );
    let (out, err) = merge(&dir);
    assert!(out.status.success(), "clean merge expected: {err}");
    assert!(!err.contains("lodash"), "stderr: {err}");
    let merged = read(&dir, path);
    assert!(!merged.contains("<<<<<<<"), "{merged}");
    assert!(merged.contains("from 'lodash'") && merged.contains("return 2;"));
}

#[test]
fn a_package_both_still_declare_keeps_the_merge_clean() {
    let dir = repo(
        "kept",
        &[("package.json", PKG), ("lib/w.ts", SRC)],
        &[("lib/w.ts", SRC_LODASH)],
        &[
            ("package.json", &PKG.replace("^7.8.0", "^7.8.2")),
            ("lib/w.ts", SRC_G2),
        ],
    );
    let (out, err) = merge(&dir);
    assert!(out.status.success(), "clean merge expected: {err}");
    assert!(!read(&dir, "lib/w.ts").contains("<<<<<<<"));
}

/// Runs the driver by hand in `dir`, as git would during a merge of
/// `head` (`GITHEAD_<head>`), on three script versions.
fn driver_run(dir: &Path, head: &str, versions: [&str; 3]) -> (Output, String) {
    let files = ["b.tmp", "o.tmp", "t.tmp"];
    for (f, text) in files.iter().zip(versions) {
        std::fs::write(dir.join(f), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(dir)
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .env(format!("GITHEAD_{head}"), "feature")
        .args(["merge", "--conflict-style", "merge"])
        .args(files)
        .arg("lib/w.ts")
        .output()
        .expect("yonk runs");
    let merged = std::fs::read_to_string(dir.join("o.tmp")).unwrap();
    (out, merged)
}

/// Ours adds the lodash import and a function at the end, theirs another
/// function at the end: the entity merge is clean, git's line merge is not.
const FALLBACK: [&str; 3] = [
    "import { a } from './a';\n\nexport function f() {\n  return a;\n}\n",
    "import { cloneDeep } from 'lodash';\nimport { a } from './a';\n\nexport function f() {\n  return a;\n}\n\nexport function g() {\n  return cloneDeep(a);\n}\n",
    "import { a } from './a';\n\nexport function f() {\n  return a;\n}\n\nexport function h() {\n  return 2;\n}\n",
];

#[test]
fn unreadable_manifests_fall_back_to_gits_line_merge() {
    // A repo where the merged head does not exist (merge-base fails), and
    // a directory that is no repository at all (git fails): the driver
    // must not crash, nor keep its clean entity merge unchecked.
    let dir = repo("fallback", &[("package.json", PKG)], &[], &[]);
    let no_repo =
        TempRepo(std::env::temp_dir().join(format!("yonk-npm-deps-norepo-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&*no_repo);
    std::fs::create_dir_all(&*no_repo).unwrap();
    let bogus = "0123456789abcdef0123456789abcdef01234567";
    for d in [&*dir, &*no_repo] {
        let (out, merged) = driver_run(d, bogus, FALLBACK);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("lib/w.ts: could not check its new imports against package.json"),
            "{}: stderr: {err}",
            d.display()
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "git's line merge conflicts: {merged}"
        );
        assert!(merged.contains("<<<<<<< ours"), "{merged}");
    }
    // Without a git merge (no GITHEAD_ variable), nothing is read and the
    // entity merge stands as before. o.tmp holds the previous run's
    // result: restore the inputs first.
    for (f, text) in ["b.tmp", "o.tmp", "t.tmp"].iter().zip(FALLBACK) {
        std::fs::write(no_repo.join(f), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(&*no_repo)
        .env("YONK_STATS", "0")
        .args(["merge", "b.tmp", "o.tmp", "t.tmp", "lib/w.ts"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn check_and_driver_agree_on_local_and_type_providers() {
    let typed = format!("import type {{ X }} from 'lodash';\n{SRC}");
    let inline = format!("import {{ type X }} from 'lodash';\n{SRC}");
    let types = r#"{"devDependencies":{"@types/lodash":"1"}}"#;
    let ws = r#"{"workspaces":["libs/*"]}"#;
    let local = r#"{"name":"lodash"}"#;
    for (name, root, before, after, member, src, clean) in [
        ("local", ws, PKG, PKG_NO_LODASH, local, SRC_LODASH, true),
        (
            "renamed",
            ws,
            "{}",
            "{}",
            r#"{"name":"other"}"#,
            SRC_LODASH,
            false,
        ),
        ("types", "{}", PKG, types, local, typed.as_str(), true),
        ("inline", "{}", PKG, types, local, inline.as_str(), false),
        ("runtime", "{}", PKG, types, local, SRC_LODASH, false),
    ] {
        let path = "app/main.ts";
        let dir = repo(
            name,
            &[
                ("package.json", root),
                ("libs/util/package.json", local),
                ("app/package.json", before),
                (path, SRC),
            ],
            &[(path, src)],
            &[
                (path, SRC_G2),
                ("app/package.json", after),
                ("libs/util/package.json", member),
            ],
        );
        let check = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .current_dir(dir.as_os_str())
            .args(["check", "--base", "main", "--head", "feature"])
            .output()
            .unwrap();
        assert_eq!(
            check.status.code(),
            Some(if clean { 0 } else { 2 }),
            "{name}: {check:?}"
        );
        let (out, err) = merge(&dir);
        assert_eq!(out.status.success(), clean, "{name}: {err}");
        let merged = read(&dir, path);
        assert_eq!(merged.contains("<<<<<<<"), !clean, "{name}: {merged}");
        assert!(merged.contains("from 'lodash'"));
    }
}
