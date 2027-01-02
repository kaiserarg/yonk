//! One side renames a C# type, and the other adds code that uses the old name
//! in another file (dotnet/efcore b6afc5172726, `TestEnvironment`). Where git
//! conflicts that file, its conflict stays instead of a clean entity merge that
//! doesn't compile. Real git runs with yonk as the driver.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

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
        .output()
        .expect("git runs")
}

fn ok(dir: &Path, args: &[&str]) {
    let out = git(dir, args);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?} failed:\n{err}");
}

/// Removes the temp repo even when an assertion fails.
struct TempRepo(PathBuf);

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const OLD_FILE: &str = "test/Env/TestEnvironment.cs";
const NEW_FILE: &str = "test/Env/SqlEnvironment.cs";
const USER: &str = "test/Query/JsonTest.cs";

const OLD: &str = "namespace Acme.Testing;

public static class TestEnvironment
{
    public static bool IsCI => true;

    public static bool IsAzure => false;
}
";

/// What the renaming side adds, where the other adds its use.
const COUNT: &str = "
    public int Count()
    {
        return 1;
    }
";
const USE: &str = "
    public void Json()
    {
        if (Acme.Testing.TestEnvironment.IsAzure)
        {
            Run();
        }
    }
";

fn renamed() -> String {
    OLD.replace("TestEnvironment", "SqlEnvironment")
}

/// The file with the use, with `method` at the end of its class.
fn user(method: &str) -> String {
    format!(
        "namespace Acme.Query;

public class JsonTest
{{
    public void Run()
    {{
    }}
{method}}}
"
    )
}

/// The texts of the files that one commit writes; `None` deletes one.
type Files = Vec<(&'static str, Option<String>)>;

struct Case {
    name: &'static str,
    base: Files,
    renames: Files,
    uses: Files,
    /// Whether git's conflict stays.
    kept: bool,
}

/// The type renamed by one side, used by the other at a place where git
/// conflicts.
fn case(name: &'static str, kept: bool) -> Case {
    Case {
        name,
        base: vec![(OLD_FILE, Some(OLD.into())), (USER, Some(user("")))],
        renames: vec![
            (OLD_FILE, None),
            (NEW_FILE, Some(renamed())),
            (USER, Some(user(COUNT))),
        ],
        uses: vec![(USER, Some(user(USE)))],
        kept,
    }
}

fn commit(dir: &Path, files: &Files, message: &str) {
    for (path, text) in files {
        let path = dir.join(path);
        match text {
            Some(text) => {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            None => std::fs::remove_file(path).unwrap(),
        }
    }
    ok(dir, &["add", "-A"]);
    ok(dir, &["commit", "-q", "-m", message]);
}

/// Runs `command` on the branch `main`, with `ours` and `theirs` (the branch
/// `feature`) each one commit after the case's base: the repository, the merged
/// [`USER`], and what git said.
fn run(case: &Case, renamer_is_ours: bool, command: &[&str]) -> (TempRepo, String, String) {
    let dir = std::env::temp_dir().join(format!(
        "yonk-renamed-type-{}-{renamer_is_ours}-{}-{}",
        case.name,
        command[0],
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let repo = TempRepo(dir);
    let dir = repo.0.as_path();
    ok(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join(".gitattributes"), "*.cs merge=yonk\n").unwrap();
    commit(dir, &case.base, "base");
    let (ours, theirs) = if renamer_is_ours {
        (&case.renames, &case.uses)
    } else {
        (&case.uses, &case.renames)
    };
    ok(dir, &["checkout", "-q", "-b", "feature"]);
    commit(dir, theirs, "theirs");
    ok(dir, &["checkout", "-q", "main"]);
    commit(dir, ours, "ours");
    // The label git 2.44 gives a pick; an older git leaves `%Y` as it is.
    let id = String::from_utf8(git(dir, &["rev-parse", "--short", "feature"]).stdout).unwrap();
    let label = if command == MERGE {
        "%Y".to_owned()
    } else {
        format!("'{} (theirs)'", id.trim())
    };
    let driver = format!(
        "{} merge --marker-size %L --theirs-label={label} %O %A %B %P",
        env!("CARGO_BIN_EXE_yonk")
    );
    ok(dir, &["config", "merge.yonk.driver", &driver]);
    let out = git(dir, command);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!err.contains("panicked"), "{err}");
    let text = std::fs::read_to_string(dir.join(USER)).unwrap();
    (repo, text, err)
}

const MERGE: [&str; 3] = ["merge", "--no-edit", "feature"];

fn check(case: &Case, renamer_is_ours: bool, command: &[&str]) {
    let (_repo, text, err) = run(case, renamer_is_ours, command);
    let what = format!("{} {renamer_is_ours} {command:?}:\n{text}\n{err}", case.name);
    assert_eq!(text.contains("<<<<<<<"), case.kept, "{what}");
    let side = if renamer_is_ours { "ours" } else { "theirs" };
    let said = format!(
        "{USER}: kept git's conflict: its new code uses the type \
         `Acme.Testing.TestEnvironment`, which {side} renamed to `SqlEnvironment`"
    );
    assert_eq!(err.contains(&said), case.kept, "{what}");
    // Nothing is lost either way.
    assert!(text.contains("Count()") && text.contains("Json()"), "{what}");
}

#[test]
fn new_code_with_the_old_name_keeps_gits_conflict() {
    for renamer_is_ours in [false, true] {
        check(&case("renamed", true), renamer_is_ours, &MERGE);
    }
}

#[test]
fn so_does_a_picked_commit() {
    for renamer_is_ours in [false, true] {
        check(
            &case("picked", true),
            renamer_is_ours,
            &["cherry-pick", "feature"],
        );
    }
}

/// The file of the type conflicts, as the other side edits what this one
/// deletes: the new code still has a name that the renaming side gave up.
#[test]
fn a_conflict_over_the_type_itself_does_not_hide_it() {
    let mut c = case("edited", true);
    let edited = OLD.replace("IsCI => true", "IsCI => 1 + 1 == 3");
    c.uses.push((OLD_FILE, Some(edited)));
    // The renaming side changed the same line, and its name, in place.
    let mut in_place = case("in-place", true);
    let new = renamed().replace("IsCI => true", "IsCI => false");
    in_place.renames.retain(|(path, _)| *path == USER);
    in_place.renames.push((OLD_FILE, Some(new)));
    in_place.uses = c.uses.clone();
    for renamer_is_ours in [false, true] {
        check(&c, renamer_is_ours, &MERGE);
        check(&in_place, renamer_is_ours, &MERGE);
    }
}

/// The name may still mean a type, or the type wasn't renamed: the clean merge
/// that git doesn't make stays.
#[test]
fn a_name_that_may_be_there_merges_clean() {
    // The type is gone, and nothing like it is new.
    let mut gone = case("gone", false);
    gone.renames.retain(|(path, _)| *path != NEW_FILE);
    // A file that neither side changed declares it too, for another project.
    let mut twice = case("twice", false);
    twice
        .base
        .push(("other/Env/TestEnvironment.cs", Some(OLD.into())));
    // The new code uses the new name.
    let mut new_name = case("new-name", false);
    let text = user(USE).replace("TestEnvironment", "SqlEnvironment");
    new_name.uses = vec![(USER, Some(text))];
    // The type stays, and a copy of it is new.
    let mut copied = case("copied", false);
    copied.renames.retain(|(path, _)| *path != OLD_FILE);
    // Another namespace lost a type of the name, which the new code doesn't see.
    let mut elsewhere = case("elsewhere", false);
    for (_, text) in elsewhere.base.iter_mut().chain(&mut elsewhere.renames) {
        *text = text
            .take()
            .map(|t| t.replace("Acme.Testing;", "Acme.Other;"));
    }
    for c in [gone, twice, new_name, copied, elsewhere] {
        for renamer_is_ours in [false, true] {
            check(&c, renamer_is_ours, &MERGE);
        }
    }
}

/// Where git merges clean, yonk adds no conflict: `yonk check` reports it.
#[test]
fn a_file_git_merges_clean_stays_clean() {
    let mut c = case("git-clean", false);
    let text = user(COUNT).replace("    public void Run()", "    public void Run() // now");
    c.base[1].1 = Some(user(COUNT));
    c.renames[2].1 = Some(text);
    c.uses[0].1 = Some(user(&format!("{COUNT}{USE}")));
    for renamer_is_ours in [false, true] {
        check(&c, renamer_is_ours, &MERGE);
    }
}

/// `yonk merge --json -o` of the case's three versions of [`USER`], run in
/// `dir`: the report and the merged text.
fn merge_to_output(dir: &Path, case: &Case, renamer_is_ours: bool) -> (Value, String) {
    let text = |files: &Files| {
        let file = files.iter().find(|(path, _)| *path == USER);
        file.and_then(|(_, text)| text.clone()).unwrap()
    };
    let (renames, uses) = (text(&case.renames), text(&case.uses));
    let (ours, theirs) = if renamer_is_ours {
        (renames, uses)
    } else {
        (uses, renames)
    };
    let versions = dir.join(".git").join("versions");
    std::fs::create_dir_all(&versions).unwrap();
    let names = ["b.cs", "o.cs", "t.cs", "out.cs"].map(|name| versions.join(name));
    for (name, text) in names.iter().zip([text(&case.base), ours, theirs]) {
        std::fs::write(name, text).unwrap();
    }
    let [b, o, t, out] = names.each_ref().map(|name| name.to_str().unwrap());
    let mut yonk = Command::new(env!("CARGO_BIN_EXE_yonk"));
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(|name| name.starts_with("GIT")) {
            yonk.env_remove(name);
        }
    }
    let run = yonk
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("HOME", dir)
        .env("YONK_STATS", "0")
        .args(["merge", "--json", "-o", out, b, o, t, USER])
        .output()
        .unwrap();
    let report = serde_json::from_slice(&run.stdout).unwrap();
    (report, std::fs::read_to_string(out).unwrap())
}

/// The merge git stopped in, made again with `--output`, keeps the conflict too.
/// Once git is in no merge, the report says that the check didn't run.
#[test]
fn a_merge_to_an_output_file_reads_the_rename_too() {
    for (name, command, abort) in [
        ("output", &MERGE[..], ["merge", "--abort"]),
        (
            "output-pick",
            &["cherry-pick", "feature"],
            ["cherry-pick", "--abort"],
        ),
    ] {
        for renamer_is_ours in [false, true] {
            let c = case(name, true);
            let (repo, _, _) = run(&c, renamer_is_ours, command);
            let (report, text) = merge_to_output(&repo.0, &c, renamer_is_ours);
            assert_eq!(report["clean"], false, "{name}: {report}");
            assert_eq!(report["fallback_reason"], "cross-file-conflict", "{name}");
            assert!(text.contains("<<<<<<<"), "{name}: {text}");

            ok(&repo.0, &abort);
            let (report, _) = merge_to_output(&repo.0, &c, renamer_is_ours);
            assert_eq!(report["clean"], true, "{name}: {report}");
            let not_run = report["checks_not_run"].as_array().unwrap();
            assert!(not_run.contains(&json!("renamed-type")), "{name}: {report}");
        }
    }
    // The check ran and found nothing: no name in the report.
    let mut c = case("output-new-name", false);
    c.uses[0].1 = Some(user(USE).replace("TestEnvironment", "SqlEnvironment"));
    // Another file keeps git in the merge.
    for (files, text) in [(&mut c.base, "a\n"), (&mut c.renames, "b\n"), (&mut c.uses, "c\n")] {
        files.push(("notes.txt", Some(text.into())));
    }
    let (repo, _, _) = run(&c, false, &MERGE);
    let (report, _) = merge_to_output(&repo.0, &c, false);
    assert_eq!(report["clean"], true, "{report}");
    let not_run = report["checks_not_run"].as_array().unwrap();
    assert!(!not_run.contains(&json!("renamed-type")), "{report}");
}
