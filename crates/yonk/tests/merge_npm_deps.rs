//! The cross-file npm dependency break at merge time (bead yonk-jmjg): one
//! side removes a package from `package.json`, the other adds an import of
//! it. `yonk check` reports it (bead yonk-o8vv); the merge driver, which
//! git runs one file at a time, must not report the script clean either.
//! Real `git merge`, `git cherry-pick` and `git rebase` runs with yonk
//! registered as the driver; picks are checked too (bead yonk-wvho), the
//! picked commit named by the driver's `--theirs-label=%Y`.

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
    repo_with(name, base, &[theirs], ours)
}

/// A repo like [`repo`], but whose `feature` branch has one commit per
/// entry of `theirs` (the last is the commit a pick replays), with yonk
/// as the driver for scripts. The test driver opts into receiving its label for the other side
/// (`--theirs-label=%Y`), which names the picked commit of a cherry-pick
/// or rebase, where git sets no `GITHEAD_<commit>`.
fn repo_with(
    name: &str,
    base: &[(&str, &str)],
    theirs: &[&[(&str, &str)]],
    ours: &[(&str, &str)],
) -> TempRepo {
    let dir = std::env::temp_dir().join(format!("yonk-npm-deps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = TempRepo(dir);
    ok(&dir, &["init", "-q", "-b", "main"]);
    let driver = format!(
        "{} merge --marker-size %L %O %A %B %P --theirs-label=%Y",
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
    for theirs in theirs {
        write(&dir, theirs);
        ok(&dir, &["commit", "-q", "--allow-empty", "-am", "theirs"]);
    }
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

fn pick(dir: &Path, args: &[&str]) -> (Output, String) {
    // Before Git 2.44 a standalone pick leaves no sequencer state and
    // passes literal %Y. Supply the equivalent fixture label on those
    // versions only. Rebases still exercise the sequencer fallback.
    if args.first() == Some(&"cherry-pick") {
        let version = String::from_utf8(git(dir, &["--version"]).stdout).unwrap();
        let mut parts = version.split_whitespace().nth(2).unwrap().split('.');
        let major: u32 = parts.next().unwrap().parse().unwrap();
        let minor: u32 = parts.next().unwrap().parse().unwrap();
        if (major, minor) < (2, 44) {
            let id =
                String::from_utf8(git(dir, &["rev-parse", "--short", "feature"]).stdout).unwrap();
            let suffix = if dir.join("lib/w.ts").exists()
                && git(dir, &["cat-file", "-e", "feature:lib/v.ts"])
                    .status
                    .success()
            {
                ":lib/v.ts"
            } else {
                ""
            };
            let driver = format!(
                "{} merge --marker-size %L %O %A %B %P --theirs-label='{} (theirs){}'",
                env!("CARGO_BIN_EXE_yonk"),
                id.trim(),
                suffix
            );
            ok(dir, &["config", "merge.yonk.driver", &driver]);
        }
    }
    let out = git(dir, args);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    (out, err)
}

/// The merged script after a pick that conflicted: an import-only
/// conflict block (the opening marker may carry the conflict packet's
/// annotation, as for any conflicted git merge), the rest of the clean
/// entity merge, and a `UU` index entry.
fn assert_pick_conflicted(dir: &Path, err: &str, import_section: &str) {
    let merged = read(dir, "lib/w.ts");
    assert!(
        merged.starts_with("<<<<<<< ours") && merged.contains(import_section),
        "stderr: {err}\nmerged: {merged}"
    );
    // The rest of the pick is the clean entity merge.
    assert!(
        merged.contains("return cloneDeep(a);") && merged.contains("return 2;"),
        "{merged}"
    );
    let status = String::from_utf8_lossy(&git(dir, &["status", "--porcelain"]).stdout).into_owned();
    assert!(status.contains("UU lib/w.ts"), "{status}");
}

/// The import block ours added, kept in a conflict with theirs' section
/// empty.
const OURS_IMPORT: &str = "\nimport { cloneDeep } from 'lodash';\n=======\n>>>>>>> theirs\n";
/// The import block theirs (the picked commit) added, with ours' section
/// empty.
const THEIRS_IMPORT: &str = "=======\nimport { cloneDeep } from 'lodash';\n>>>>>>> theirs\n";

#[test]
fn a_cherry_pick_that_removes_the_package_conflicts_an_import_added_here() {
    // The picked commit (theirs) drops lodash from package.json and
    // edits the script; main (ours, where the pick lands) adds the
    // import. A pick sets no GITHEAD_ variable, so the driver learns the
    // picked commit from the label git passes: `--theirs-label=%Y`.
    let dir = repo(
        "pick-remove",
        &[("package.json", PKG), ("lib/w.ts", SRC)],
        &[("lib/w.ts", SRC_LODASH)],
        &[("package.json", PKG_NO_LODASH), ("lib/w.ts", SRC_G2)],
    );
    let (out, err) = pick(&dir, &["cherry-pick", "feature"]);
    assert!(!out.status.success(), "must not pick clean: {err}");
    assert!(
        err.contains(
            "lib/w.ts: theirs removed `lodash` from package.json, but ours added an import \
             of it that the merge kept"
        ),
        "stderr: {err}"
    );
    assert_pick_conflicted(&dir, &err, OURS_IMPORT);
}

#[test]
fn a_rebase_that_replays_an_import_added_against_our_removal_conflicts() {
    // main (where the replay lands) drops lodash from package.json and
    // edits the script; the replayed commit (theirs) adds the import.
    // diff3 here, so the conflict the driver writes carries the empty
    // base section too.
    let dir = repo(
        "rebase-import",
        &[("package.json", PKG), ("lib/w.ts", SRC)],
        &[("package.json", PKG_NO_LODASH), ("lib/w.ts", SRC_G2)],
        &[("lib/w.ts", SRC_LODASH)],
    );
    ok(&dir, &["config", "merge.conflictStyle", "diff3"]);
    let (out, err) = pick(&dir, &["rebase", "--merge", "main", "feature"]);
    assert!(!out.status.success(), "must not rebase clean: {err}");
    assert!(
        err.contains(
            "lib/w.ts: ours removed `lodash` from package.json, but theirs added an import \
             of it that the merge kept"
        ),
        "stderr: {err}"
    );
    let merged = read(&dir, "lib/w.ts");
    assert!(
        merged.starts_with("<<<<<<< ours")
            && merged.contains("||||||| base\n")
            && merged.contains("=======\nimport { cloneDeep } from 'lodash';\n>>>>>>> theirs\n"),
        "stderr: {err}\nmerged: {merged}"
    );
    // The rest of the rebase is the clean entity merge.
    assert!(
        merged.contains("return cloneDeep(a);") && merged.contains("return 2;"),
        "{merged}"
    );
    let status =
        String::from_utf8_lossy(&git(&dir, &["status", "--porcelain"]).stdout).into_owned();
    assert!(status.contains("UU lib/w.ts"), "{status}");
}

/// A pick whose base is not the branches' merge base: the root declares
/// no lodash, the picked commit's parent introduces it and the picked
/// commit adds the import, while main never does. git merges the pick
/// against the parent, so the merged package.json loses lodash and the
/// import conflicts; against the merge base (the root) the import would
/// look declared and the pick would merge clean.
fn divergent_repo(name: &str) -> TempRepo {
    repo_with(
        name,
        &[("package.json", PKG_NO_LODASH), ("lib/w.ts", SRC)],
        &[
            &[("package.json", PKG)],    // the picked commit's parent
            &[("lib/w.ts", SRC_LODASH)], // the picked commit
        ],
        &[("lib/w.ts", SRC_G2)],
    )
}

#[test]
fn a_cherry_pick_reads_the_picked_parents_package_json_not_the_merge_base() {
    let dir = divergent_repo("pick-divergent");
    let (out, err) = pick(&dir, &["cherry-pick", "feature"]);
    assert!(!out.status.success(), "must not pick clean: {err}");
    assert!(
        err.contains(
            "lib/w.ts: ours removed `lodash` from package.json, but theirs added an import \
             of it that the merge kept"
        ),
        "stderr: {err}"
    );
    assert_pick_conflicted(&dir, &err, THEIRS_IMPORT);
}

#[test]
fn a_rebase_reads_the_replayed_parents_package_json_not_the_merge_base() {
    // `rebase --onto main feature^ feature` replays only the import
    // commit, whose parent (not the branches' merge base) is what git
    // merges against.
    let dir = divergent_repo("rebase-divergent");
    let (out, err) = pick(&dir, &["rebase", "--onto", "main", "feature^", "feature"]);
    assert!(!out.status.success(), "must not rebase clean: {err}");
    assert!(
        err.contains(
            "lib/w.ts: ours removed `lodash` from package.json, but theirs added an import \
             of it that the merge kept"
        ),
        "stderr: {err}"
    );
    assert_pick_conflicted(&dir, &err, THEIRS_IMPORT);
}

#[test]
fn a_clean_pick_whose_merged_package_json_still_declares_it_stays_clean() {
    // The picked commit's parent introduces lodash, the picked commit
    // imports it, and main declares it too (bumped): the merged
    // package.json still declares it, so the pick is clean.
    let dir = repo_with(
        "pick-clean",
        &[("package.json", PKG_NO_LODASH), ("lib/w.ts", SRC)],
        &[&[("package.json", PKG)], &[("lib/w.ts", SRC_LODASH)]],
        &[
            ("package.json", &PKG.replace("^4.17.21", "^4.17.25")),
            ("lib/w.ts", SRC_G2),
        ],
    );
    let (out, err) = pick(&dir, &["cherry-pick", "feature"]);
    assert!(out.status.success(), "clean pick expected: {err}");
    assert!(!err.contains("lodash"), "stderr: {err}");
    let merged = read(&dir, "lib/w.ts");
    assert!(
        !merged.contains("<<<<<<<")
            && merged.contains("from 'lodash'")
            && merged.contains("return 2;"),
        "{merged}"
    );
}

#[test]
fn a_clean_pick_with_an_unchanged_root_still_declaring_it_stays_clean() {
    // The mirror of the merge test: the pick removes lodash from the
    // workspace package, the import lands here, and the unchanged root
    // package.json still declares it.
    let root = r#"{ "private": true, "devDependencies": { "lodash": "^4.17.21" } }
"#;
    let path = "packages/a/src/w.ts";
    let dir = repo(
        "pick-workspace",
        &[
            ("package.json", root),
            ("packages/a/package.json", PKG),
            (path, SRC),
        ],
        &[(path, SRC_LODASH)],
        &[("packages/a/package.json", PKG_NO_LODASH), (path, SRC_G2)],
    );
    let (out, err) = pick(&dir, &["cherry-pick", "feature"]);
    assert!(out.status.success(), "clean pick expected: {err}");
    assert!(!err.contains("lodash"), "stderr: {err}");
    let merged = read(&dir, path);
    assert!(
        !merged.contains("<<<<<<<")
            && merged.contains("from 'lodash'")
            && merged.contains("return 2;"),
        "{merged}"
    );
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
    run_driver(dir, &[&format!("GITHEAD_{head}")], None, versions)
}

/// Runs the driver by hand in `dir`, as git would during a pick (no
/// `GITHEAD_`, git's label for the other side in `label`), on three
/// script versions.
fn pick_run(dir: &Path, label: &str, versions: [&str; 3]) -> (Output, String) {
    run_driver(dir, &[], Some(label), versions)
}

/// The driver run `driver_run` and `pick_run` build: three script
/// versions, merged in `dir` with the given `GITHEAD_<commit>` variables
/// and an optional theirs label.
fn run_driver(
    dir: &Path,
    heads: &[&str],
    label: Option<&str>,
    versions: [&str; 3],
) -> (Output, String) {
    let files = ["b.tmp", "o.tmp", "t.tmp"];
    for (f, text) in files.iter().zip(versions) {
        std::fs::write(dir.join(f), text).unwrap();
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    cmd.current_dir(dir)
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .args(["merge", "--conflict-style", "merge"]);
    for head in heads {
        cmd.env(head, "feature");
    }
    if let Some(label) = label {
        cmd.arg(format!("--theirs-label={label}"));
    }
    let out = cmd.args(files).arg("lib/w.ts").output().expect("yonk runs");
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

#[test]
fn a_fallback_conflict_is_written_in_gits_conflict_style() {
    // No `--conflict-style`, unlike `run_driver`: git's config decides.
    let dir = repo("fallback-style", &[("package.json", PKG)], &[], &[]);
    ok(&dir, &["config", "merge.conflictStyle", "diff3"]);
    let files = ["b.tmp", "o.tmp", "t.tmp"];
    for (f, text) in files.iter().zip(FALLBACK) {
        std::fs::write(dir.join(f), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(&*dir)
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GITHEAD_0123456789abcdef0123456789abcdef01234567", "feature")
        .arg("merge")
        .args(files)
        .arg("lib/w.ts")
        .output()
        .expect("yonk runs");
    let merged = read(&dir, "o.tmp");
    assert_eq!(out.status.code(), Some(1), "{merged}");
    assert!(merged.contains("|||||||"), "{merged}");
}

#[test]
fn an_unreadable_pick_context_keeps_gits_line_merge() {
    // A pick is known (git's label names one) but its manifests cannot
    // be read: the commit does not exist, or is this repo's root (a pick
    // of it has no base) — the clean entity merge gives way to git's
    // line merge with the warning, never silently unchecked.
    let dir = repo("pick-unreadable", &[("package.json", PKG)], &[], &[]);
    let root = String::from_utf8_lossy(&git(&dir, &["rev-list", "--max-parents=0", "HEAD"]).stdout)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    let labels = [
        "0123456789abcdef0123456789abcdef01234567 (no such commit)".to_owned(),
        format!("{root} (the root commit)"),
    ];
    for label in &labels {
        let (out, merged) = pick_run(&dir, label, FALLBACK);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("lib/w.ts: could not check its new imports against package.json"),
            "{label}: stderr: {err}"
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "{label}: git's line merge: {merged}"
        );
        assert!(merged.contains("<<<<<<< ours"), "{label}: {merged}");
    }
}

#[test]
fn a_pick_labeling_a_merge_commit_keeps_gits_line_merge() {
    // `git cherry-pick -m` merges against one parent of a merge commit;
    // the label names the merge itself, so which parent git used cannot
    // be said. The pick is not checked against a guess: git's line merge.
    let dir = repo(
        "pick-merge",
        &[("package.json", PKG), ("lib/w.ts", SRC)],
        &[],
        &[],
    );
    ok(&dir, &["checkout", "-q", "-b", "side"]);
    write(&dir, &[("side.txt", "side\n")]);
    ok(&dir, &["add", "-A"]);
    ok(&dir, &["commit", "-q", "-m", "side"]);
    ok(&dir, &["checkout", "-q", "main"]);
    write(&dir, &[("main.txt", "main\n")]);
    ok(&dir, &["add", "-A"]);
    ok(&dir, &["commit", "-q", "-m", "main"]);
    ok(&dir, &["merge", "--no-edit", "side"]);
    let merge = String::from_utf8_lossy(&git(&dir, &["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string();
    assert_eq!(merge.len(), 40, "a merge commit: {merge}");
    let (out, merged) = pick_run(&dir, &format!("{merge} (merge side)"), FALLBACK);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("lib/w.ts: could not check its new imports against package.json"),
        "stderr: {err}"
    );
    assert_eq!(out.status.code(), Some(1), "git's line merge: {merged}");
    assert!(merged.contains("<<<<<<< ours"), "{merged}");
}

#[test]
fn a_githead_names_the_merge_before_the_pick_label() {
    // An ordinary merge (one GITHEAD_): its manifests are read from the
    // merge base, and a label that names no commit here must not make
    // the merge unchecked, or crash it.
    let dir = repo("pick-precedence", &[("package.json", PKG)], &[], &[]);
    let head = String::from_utf8_lossy(&git(&dir, &["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string();
    let (out, merged) = run_driver(
        &dir,
        &[&format!("GITHEAD_{head}")],
        Some("0123456789abcdef0123456789abcdef01234567 (no such commit)"),
        FALLBACK,
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {err}\nmerged: {merged}"
    );
    assert!(!err.contains("could not check"), "stderr: {err}");
    // Two GITHEAD_ variables (an octopus merge): no single merged head,
    // so nothing is read and the clean entity merge stands, unchecked
    // but never warned about, as before.
    let other: String = head
        .chars()
        .map(|c| if c == '0' { '1' } else { '0' })
        .collect();
    let (out, merged) = run_driver(
        &dir,
        &[&format!("GITHEAD_{head}"), &format!("GITHEAD_{other}")],
        None,
        FALLBACK,
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {err}\nmerged: {merged}"
    );
    assert!(!err.contains("could not check"), "stderr: {err}");
    assert!(!merged.contains("<<<<<<<"), "{merged}");
}

#[test]
fn a_label_that_names_no_pick_leaves_the_entity_merge() {
    let dir = repo("pick-unknown", &[("package.json", PKG)], &[], &[]);
    let assert_clean = |label: &str| {
        let (out, merged) = pick_run(&dir, label, FALLBACK);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{label}: stderr: {err}");
        assert!(!merged.contains("<<<<<<<"), "{label}: {merged}");
        assert!(!err.contains("could not check"), "{label}: stderr: {err}");
    };
    assert_clean("%Y");
    // A stopped replay must not override an explicit non-pick label.
    std::fs::write(dir.join(".git/REBASE_HEAD"), "a".repeat(40)).unwrap();
    for label in ["feature", "parent of abc1234 (revert)", "Stashed changes"] {
        assert_clean(label);
    }
}

fn assert_removed_pick(dir: &Path, args: &[&str]) {
    let (out, err) = pick(dir, args);
    assert!(
        !out.status.success() && err.contains("ours removed `lodash`"),
        "{err}"
    );
    assert_pick_conflicted(dir, &err, THEIRS_IMPORT);
}

#[test]
fn pick_checks_a_renamed_script() {
    let dir = repo(
        "pick-rename",
        &[("package.json", PKG), ("lib/v.ts", SRC)],
        &[("package.json", PKG_NO_LODASH), ("lib/v.ts", SRC_G2)],
        &[("lib/v.ts", SRC_LODASH)],
    );
    ok(&dir, &["mv", "lib/v.ts", "lib/w.ts"]);
    ok(&dir, &["commit", "-qm", "rename script"]);
    assert_removed_pick(&dir, &["cherry-pick", "feature"]);
}

#[test]
fn no_commit_pick_checks_staged_removal() {
    let dir = repo(
        "pick-index",
        &[("package.json", PKG), ("lib/w.ts", SRC)],
        &[("lib/w.ts", SRC_G2)],
        &[("lib/w.ts", SRC_LODASH)],
    );
    write(&dir, &[("package.json", PKG_NO_LODASH)]);
    ok(&dir, &["add", "package.json"]);
    assert_removed_pick(&dir, &["cherry-pick", "-n", "feature"]);
}

#[test]
fn pick_ignores_refs_named_after_the_abbreviation() {
    for kind in ["tag", "branch"] {
        let dir = repo(
            &format!("pick-shadow-{kind}"),
            &[("package.json", PKG), ("lib/w.ts", SRC)],
            &[("package.json", PKG_NO_LODASH), ("lib/w.ts", SRC_G2)],
            &[("lib/w.ts", SRC_LODASH)],
        );
        ok(&dir, &["checkout", "-qb", "other"]);
        write(&dir, &[("package.json", PKG)]);
        ok(&dir, &["commit", "-qam", "restore lodash"]);
        ok(&dir, &["checkout", "-q", "main"]);
        let abbrev =
            String::from_utf8(git(&dir, &["rev-parse", "--short", "feature"]).stdout).unwrap();
        ok(&dir, &[kind, abbrev.trim(), "other"]);
        assert_removed_pick(&dir, &["cherry-pick", "feature"]);
    }
}

#[test]
fn pick_checks_workspace_members_from_the_index() {
    let local = r#"{"name":"lodash"}"#;
    let path = "app/main.ts";
    for name in ["local", "renamed", "staged"] {
        let member = if name == "local" {
            local
        } else {
            r#"{"name":"other"}"#
        };
        let dir = repo(
            &format!("pick-workspace-{name}"),
            &[
                ("package.json", r#"{"workspaces":["libs/*"]}"#),
                ("libs/util/package.json", local),
                ("app/package.json", PKG),
                (path, SRC),
            ],
            &[
                (path, SRC_G2),
                ("app/package.json", PKG_NO_LODASH),
                ("libs/util/package.json", member),
            ],
            &[(path, SRC_LODASH)],
        );
        let (out, err) = if name == "staged" {
            write(&dir, &[("libs/new/package.json", local)]);
            ok(&dir, &["add", "libs/new/package.json"]);
            pick(&dir, &["cherry-pick", "-n", "feature"])
        } else {
            pick(&dir, &["cherry-pick", "feature"])
        };
        assert!(!err.contains("could not check"), "{name}: {err}");
        assert_eq!(out.status.success(), name != "renamed", "{name}: {out:?}");
        if name == "renamed" {
            assert!(err.contains("ours removed `lodash`"), "{err}");
        }
        let merged = read(&dir, path);
        assert_eq!(
            merged.contains("<<<<<<<"),
            name == "renamed",
            "{name}: {merged}"
        );
        assert!(merged.contains("from 'lodash'"));
    }
}
