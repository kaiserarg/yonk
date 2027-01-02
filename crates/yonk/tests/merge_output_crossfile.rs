//! `yonk merge -o` during a git merge reads the other files of that merge, as
//! the driver does: a call to a method the other side deleted in another file,
//! an import of a package it removed from package.json, a use of something
//! that conflicts elsewhere. Where git's merge can't be read, the JSON report
//! names the checks that did not run.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

/// Removes the temp dir even when an assertion fails.
struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

fn tmpdir(name: &str) -> Dir {
    let dir = format!("yonk-output-crossfile-{name}-{}", std::process::id());
    let dir = std::env::temp_dir().join(dir);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Dir(dir.canonicalize().unwrap())
}

/// `program` in `dir`, without the user's git config or the git variables of
/// a hook that runs the tests.
fn run(program: &str, dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(program);
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| k.starts_with("GIT")) {
            cmd.env_remove(k);
        }
    }
    cmd.current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("HOME", dir)
        .env("GIT_EDITOR", "true")
        .env("YONK_STATS", "0");
    for who in ["AUTHOR", "COMMITTER"] {
        cmd.env(format!("GIT_{who}_NAME"), "yonk-test")
            .env(format!("GIT_{who}_EMAIL"), "test@example.invalid");
    }
    cmd.output().expect("the program runs")
}

fn git(dir: &Path, args: &[&str]) -> Output {
    run("git", dir, args)
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = git(dir, args);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?} failed: {err}");
    String::from_utf8(out.stdout).unwrap()
}

type Files<'a> = [(&'a str, &'a str)];

fn commit(dir: &Path, files: &Files, message: &str) {
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    ok(dir, &["add", "-A"]);
    ok(dir, &["commit", "-q", "-m", message]);
}

/// The driver's arguments as `yonk setup` registers them, without the label.
const IN_PLACE: &str = "--marker-size %L %O %A %B %P";
/// A driver that names its output.
const WITH_OUTPUT: &str = "--marker-size %L -o %A %O %A %B %P";

/// A repository on `main` (ours), with `feature` (theirs) still to merge.
fn repo(name: &str, driver: &str, base: &Files, ours: &Files, theirs: &Files) -> Dir {
    let dir = tmpdir(name);
    ok(&dir, &["init", "-q", "-b", "main"]);
    let attributes = [(".gitattributes", "*.ts merge=yonk\n")];
    commit(&dir, &[&attributes, base].concat(), "base");
    ok(&dir, &["checkout", "-q", "-b", "feature"]);
    commit(&dir, theirs, "theirs");
    ok(&dir, &["checkout", "-q", "main"]);
    commit(&dir, ours, "ours");
    // Git's label for a pick, `%Y`, which git before 2.44 does not fill in.
    let picked = ok(&dir, &["rev-parse", "--short", "feature"]);
    let label = format!("--theirs-label=\"{} (theirs)\"", picked.trim());
    let driver = format!("{YONK} merge {label} {driver}");
    ok(&dir, &["config", "merge.yonk.driver", &driver]);
    dir
}

const STORE: &str = "export class Store {
  private readonly ids = new Set<string>();

  all() {
    return [...this.ids];
  }

  purge(id: string) {
    this.ids.delete(id);
  }
}
";
const STORE_WITHOUT: &str = "export class Store {
  private readonly ids = new Set<string>();

  all() {
    return [...this.ids];
  }
}
";
const APP: &str = "import { Store } from './store';

export function first(store: Store) {
  return store.all()[0];
}
";
const CLOSE: &str = "
export function close(store: Store, id: string) {
  store.purge(id);
}
";
const LAST: &str = "
export function last(store: Store) {
  return store.all().pop();
}
";

/// Ours adds a call to `purge`, which theirs deletes in store.ts.
fn purge_repo(name: &str, driver: &str) -> Dir {
    repo(
        name,
        driver,
        &[("src/store.ts", STORE), ("src/app.ts", APP)],
        &[("src/app.ts", &format!("{APP}{CLOSE}"))],
        &[
            ("src/store.ts", STORE_WITHOUT),
            ("src/app.ts", &format!("{APP}{LAST}")),
        ],
    )
}

/// `yonk merge --json -o` of `path`'s three texts, run in `cwd`: the report,
/// the exit code and the merged text.
fn merge_to_output(cwd: &Path, texts: [&str; 3], path: &str) -> (Value, i32, String) {
    let files = tmpdir(&format!(
        "files-{:?}-{}",
        std::thread::current().id(),
        cwd.file_name().unwrap().to_string_lossy()
    ));
    let names = ["base.ts", "ours.ts", "theirs.ts", "out.ts"].map(|n| files.join(n));
    for (name, text) in names.iter().zip(texts) {
        std::fs::write(name, text).unwrap();
    }
    let [b, o, t, out] = names.each_ref().map(|n| n.to_str().unwrap());
    let run = run(YONK, cwd, &["merge", "--json", "-o", out, b, o, t, path]);
    let report = serde_json::from_slice(&run.stdout).unwrap();
    let merged = std::fs::read_to_string(out).unwrap();
    (report, run.status.code().unwrap(), merged)
}

/// Base, ours and theirs of `path`, which git left in conflict.
fn stages(dir: &Path, path: &str) -> [String; 3] {
    [1, 2, 3].map(|n| ok(dir, &["show", &format!(":{n}:{path}")]))
}

fn assert_kept(report: &Value, code: i32, merged: &str, name: &str) {
    assert_eq!(code, 1, "{name}: {report}");
    assert_eq!(report["clean"], false, "{name}");
    assert_eq!(report["fallback_reason"], "cross-file-conflict", "{name}");
    assert_eq!(report["checks_not_run"], json!([]), "{name}");
    assert!(merged.contains("<<<<<<<"), "{name}: {merged}");
    // jj's parser needs the base section.
    assert!(merged.contains("|||||||"), "{name}: {merged}");
}

/// Git stops at the conflict the driver keeps; the same merge with `-o`,
/// from the top of the work tree and below it, keeps it too.
#[test]
fn a_call_to_a_method_the_other_side_deleted_conflicts_with_output_too() {
    let operations: [(&str, &[&str]); 4] = [
        ("merge", &["merge", "feature"]),
        ("cherry-pick", &["cherry-pick", "feature"]),
        ("rebase", &["rebase", "main", "feature"]),
        ("rebase-apply", &["rebase", "--apply", "main", "feature"]),
    ];
    for (name, args) in operations {
        let dir = purge_repo(name, IN_PLACE);
        let out = git(&dir, args);
        assert!(!out.status.success(), "{name}: git must stop");
        let texts = stages(&dir, "src/app.ts");
        let texts = texts.each_ref().map(String::as_str);
        for cwd in [dir.to_path_buf(), dir.join("src")] {
            let (report, code, merged) = merge_to_output(&cwd, texts, "src/app.ts");
            assert_kept(&report, code, &merged, name);
        }
    }
}

/// Ours also renamed the file: git merges it under its new name, which theirs
/// does not have.
#[test]
fn a_renamed_file_is_still_the_merge_git_is_doing() {
    let dir = purge_repo("renamed", IN_PLACE);
    ok(&dir, &["mv", "src/app.ts", "src/main.ts"]);
    ok(&dir, &["commit", "-q", "-m", "rename"]);
    assert!(!git(&dir, &["merge", "feature"]).status.success());
    let texts = stages(&dir, "src/main.ts");
    let texts = texts.each_ref().map(String::as_str);
    let (report, code, merged) = merge_to_output(&dir, texts, "src/main.ts");
    assert_kept(&report, code, &merged, "renamed");
}

/// The checks can't know the other files: no merge, no repository, or a merge
/// git is not doing. The report says so, and the answer is what it was.
#[test]
fn the_report_names_the_checks_that_could_not_run() {
    let ours = format!("{APP}{CLOSE}");
    let theirs = format!("{APP}{LAST}");
    let texts = [APP, &ours, &theirs];
    let not_run = json!(["deleted-method", "cross-file-conflict"]);

    let idle = purge_repo("idle", IN_PLACE);
    let outside = tmpdir("outside");
    for cwd in [&idle, &outside] {
        let (report, code, _) = merge_to_output(cwd, texts, "src/app.ts");
        assert_eq!((code, &report["clean"]), (0, &json!(true)), "{report}");
        assert_eq!(report["checks_not_run"], not_run);
    }

    let busy = purge_repo("busy", IN_PLACE);
    assert!(!git(&busy, &["merge", "feature"]).status.success());
    let other = theirs.replace("last", "latest");
    let (report, code, _) = merge_to_output(&busy, [APP, &ours, &other], "src/app.ts");
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["checks_not_run"], not_run);
    // The right texts under a path that the merge does not have.
    let (report, _, _) = merge_to_output(&busy, texts, "src/none.ts");
    assert_eq!(report["checks_not_run"], not_run);

    // One side changed nothing, so git has no conflict to keep.
    let edited = APP.replace("()[0]", "().at(0)");
    let (report, _, _) = merge_to_output(&outside, [APP, APP, &edited], "src/app.ts");
    assert_eq!(report["clean"], true);
    assert_eq!(report["checks_not_run"], json!([]));
}

/// A driver command that names its output is the same driver.
#[test]
fn a_driver_with_output_keeps_the_conflict() {
    for (name, args) in [
        ("driver-merge", ["merge", "feature"]),
        ("driver-pick", ["cherry-pick", "feature"]),
    ] {
        let dir = purge_repo(name, WITH_OUTPUT);
        let out = git(&dir, &args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{name}: {err}");
        assert!(err.contains("its new code calls `purge`"), "{name}: {err}");
    }
}

#[test]
fn an_import_of_a_removed_package_conflicts_with_output_too() {
    let base = "export const a = 1;\n\nexport const b = 2;\n";
    let ours = format!("import {{ pad }} from 'left-pad';\n\n{base}");
    let theirs = base.replace("b = 2", "b = 3");
    let package = "{\n  \"dependencies\": {\n    \"left-pad\": \"1.0.0\"\n  }\n}\n";
    let dir = repo(
        "npm",
        IN_PLACE,
        &[("package.json", package), ("a.ts", base)],
        &[("a.ts", &ours)],
        &[("package.json", "{}\n"), ("a.ts", &theirs)],
    );
    let texts = [base, &ours, &theirs];
    let (report, code, _) = merge_to_output(&dir, texts, "a.ts");
    assert_eq!(code, 0, "{report}");
    assert!(
        report["checks_not_run"]
            .as_array()
            .unwrap()
            .contains(&json!("npm-dependency")),
        "{report}"
    );
    assert!(!git(&dir, &["merge", "feature"]).status.success());
    let (report, code, merged) = merge_to_output(&dir, texts, "a.ts");
    assert_eq!(code, 1, "{report}");
    for marker in ["<<<<<<<", "|||||||"] {
        assert!(merged.contains(marker), "{merged}");
    }
}

/// a.ts conflicts on `total`, which ours' new code in z.ts uses. For an
/// annotated tag, git keeps the tag's own id in MERGE_HEAD, not the commit's.
#[test]
fn a_use_of_what_conflicts_elsewhere_conflicts_with_output_too() {
    let total = "export function total(n: number) {\n  return n;\n}\n";
    let user = "export function one() {\n  return 1;\n}\n";
    let uses = format!("{user}\nexport function two() {{\n  return total(2);\n}}\n");
    let three = format!("{user}\nexport function three() {{\n  return 3;\n}}\n");
    for (name, driver, merged) in [
        ("link", IN_PLACE, "feature"),
        ("link-output", WITH_OUTPUT, "feature"),
        ("link-tag", IN_PLACE, "v1"),
        ("link-tag-of-tag", IN_PLACE, "v1-signed-off"),
    ] {
        let dir = repo(
            name,
            driver,
            &[("a.ts", total), ("z.ts", user)],
            &[("a.ts", &total.replace("n;", "n + 1;")), ("z.ts", &uses)],
            &[("a.ts", &total.replace("n;", "n * 2;")), ("z.ts", &three)],
        );
        ok(&dir, &["tag", "-a", "-m", "v1", "v1", "feature"]);
        ok(&dir, &["tag", "-a", "-m", "again", "v1-signed-off", "v1"]);
        let out = git(&dir, &["merge", "--no-edit", merged]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("its new code uses `total`"), "{name}: {err}");
        let record = dir.join(".git/yonk/merge-run");
        let before = std::fs::read(&record).unwrap();
        let (report, code, merged) = merge_to_output(&dir, [user, &uses, &three], "z.ts");
        assert_kept(&report, code, &merged, name);
        // Only git's own run writes the record `yonk conflicts` reads.
        assert_eq!(std::fs::read(&record).unwrap(), before, "{name}");
        // Without the driver's record nobody knows what conflicts elsewhere.
        std::fs::remove_file(&record).unwrap();
        let (report, _, _) = merge_to_output(&dir, [user, &uses, &three], "z.ts");
        assert_eq!(report["checks_not_run"], json!(["cross-file-conflict"]));
    }
}
