//! End to end: a real `git merge` with yonk as the merge driver and the
//! provenance hooks installed writes a git note on the merge commit, and
//! `yonk explain` prints it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BASE: &str = "def f():\n    return 1\n\n\ndef g():\n    return 2\n";

fn isolate(cmd: &mut Command, dir: &Path) {
    cmd.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("YONK_PROVENANCE")
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GIT_AUTHOR_NAME", "yonk-test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "yonk-test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
}

fn git(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new("git");
    isolate(&mut cmd, dir);
    cmd.args(args).output().expect("git runs")
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    isolate(&mut cmd, dir);
    cmd.args(args).output().expect("yonk runs")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = git(dir, args);
    assert!(out.status.success(), "git {args:?} failed:\n{}", text(&out));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

struct TempRepo(PathBuf);

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `main` (ours) and `feature` (theirs) diverged from one base `m.py`;
/// yonk is the driver and, when `hooks`, its provenance hooks are installed.
fn repo(name: &str, hooks: bool, ours: &str, theirs: &str) -> TempRepo {
    let dir = std::env::temp_dir().join(format!("yonk-explain-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = TempRepo(dir);
    let d = dir.0.as_path();
    ok(d, &["init", "-q", "-b", "main"]);
    let bin = env!("CARGO_BIN_EXE_yonk").replace('\\', "/");
    ok(
        d,
        &[
            "config",
            "merge.yonk.driver",
            &format!("\"{bin}\" merge %O %A %B %P"),
        ],
    );
    std::fs::write(d.join(".gitattributes"), "*.py merge=yonk\n").unwrap();
    if hooks {
        let out = yonk(d, &["explain", "--install-hooks"]);
        assert!(out.status.success(), "{}", text(&out));
    }
    std::fs::write(d.join("m.py"), BASE).unwrap();
    ok(d, &["add", "-A"]);
    ok(d, &["commit", "-q", "-m", "base"]);
    ok(d, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(d.join("m.py"), theirs).unwrap();
    ok(d, &["commit", "-q", "-am", "theirs"]);
    ok(d, &["checkout", "-q", "main"]);
    std::fs::write(d.join("m.py"), ours).unwrap();
    ok(d, &["commit", "-q", "-am", "ours"]);
    dir
}

const OURS_ADD: &str = "\n\ndef mul(a, b):\n    return a * b\n";
const THEIRS_ADD: &str = "\n\ndef div(a, b):\n    return a / b\n";

#[test]
fn clean_merge_writes_a_note_and_explain_prints_it() {
    let ours = format!("{}{OURS_ADD}", BASE.replace("return 1", "return 10"));
    let theirs = format!("{BASE}{THEIRS_ADD}");
    let dir = repo("clean", true, &ours, &theirs);
    let d = dir.0.as_path();
    ok(d, &["merge", "--no-edit", "feature"]);

    let note = ok(d, &["notes", "--ref=refs/notes/yonk", "show", "HEAD"]);
    assert!(note.contains("\"m.py\""), "{note}");

    let out = yonk(d, &["explain", "HEAD"]);
    assert!(out.status.success(), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(shown.starts_with("m.py: combined (entity)"), "{shown}");
    for want in [
        "kept ours       function f",
        "kept ours       function mul",
        "kept theirs     function div",
    ] {
        assert!(shown.contains(want), "missing {want:?}:\n{shown}");
    }
    assert!(
        !shown.contains("function g"),
        "untouched g listed:\n{shown}"
    );

    // Default commit is HEAD; --json is the note.
    let out = yonk(d, &["explain", "--json"]);
    assert!(out.status.success(), "{}", text(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let file = &json["files"][0];
    assert_eq!(file["path"], "m.py");
    assert_eq!(file["decision"], "combined");
    let names: Vec<(&str, &str)> = file["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["name"].as_str().unwrap(), e["decision"].as_str().unwrap()))
        .collect();
    for want in [("f", "ours"), ("mul", "ours"), ("div", "theirs")] {
        assert!(names.contains(&want), "{names:?}");
    }
    // The pending file was consumed.
    let common = ok(
        d,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    assert!(!Path::new(common.trim())
        .join("yonk/provenance-pending.jsonl")
        .exists());
}

#[test]
fn conflicted_merge_gets_its_note_on_the_resolving_commit() {
    let ours = BASE.replace("return 2", "return 20");
    let theirs = BASE.replace("return 2", "return 21");
    let dir = repo("conflict", true, &ours, &theirs);
    let d = dir.0.as_path();
    let out = git(d, &["merge", "--no-edit", "feature"]);
    assert!(!out.status.success(), "should conflict:\n{}", text(&out));
    std::fs::write(d.join("m.py"), &ours).unwrap();
    ok(d, &["commit", "-qam", "resolve"]);

    let out = yonk(d, &["explain"]);
    assert!(out.status.success(), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(
        shown.starts_with("m.py: conflict (entity, 1 conflict)"),
        "{shown}"
    );
    assert!(shown.contains("conflict        function g"), "{shown}");
}

#[test]
fn no_note_without_hooks_or_on_plain_commits() {
    let dir = repo(
        "nohooks",
        false,
        &format!("{BASE}{OURS_ADD}"),
        &format!("{BASE}{THEIRS_ADD}"),
    );
    let d = dir.0.as_path();
    ok(d, &["merge", "--no-edit", "feature"]);
    let out = yonk(d, &["explain", "HEAD"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("no yonk provenance"), "{}", text(&out));
    // Not opted in: the driver wrote no pending file.
    let common = ok(
        d,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    // Only the merge's cross-file conflict record (`merge-run`, bead
    // yonk-slg.60) may be there: no provenance file of any kind.
    let yonk_dir = Path::new(common.trim()).join("yonk");
    let extra: Vec<_> = std::fs::read_dir(&yonk_dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "merge-run")
        .collect();
    assert!(extra.is_empty(), "{extra:?}");

    let out = yonk(d, &["explain", "no-such-commit"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}

#[test]
fn no_commit_merge_keeps_pending_until_the_commit() {
    let dir = repo(
        "nocommit",
        true,
        &format!("{BASE}{OURS_ADD}"),
        &format!("{BASE}{THEIRS_ADD}"),
    );
    let d = dir.0.as_path();
    ok(d, &["merge", "--no-commit", "--no-ff", "feature"]);
    ok(d, &["commit", "-q", "--no-edit"]);
    let out = yonk(d, &["explain"]);
    assert!(out.status.success(), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(shown.contains("kept theirs     function div"), "{shown}");
}

/// A branch `other` of the base that adds only `g.txt`, which no driver
/// merges.
fn other_branch(d: &Path) {
    ok(d, &["checkout", "-q", "-b", "other", "main~1"]);
    std::fs::write(d.join("g.txt"), "g\n").unwrap();
    ok(d, &["add", "g.txt"]);
    ok(d, &["commit", "-q", "-m", "other"]);
    ok(d, &["checkout", "-q", "main"]);
}

/// A driver run that belongs to no commit (a merge aborted or undone, a
/// stash applied) leaves nothing in the note of the next merge commit.
#[test]
fn a_merge_commit_lists_only_the_files_it_merged() {
    type Steps = &'static [&'static [&'static str]];
    let cases: [(&str, Steps); 5] = [
        // Git logs nothing for an undo on no branch, or by `checkout -f`, so
        // HEAD's reflog can't tell these runs.
        (
            "abort-detached",
            &[
                &["checkout", "-q", "--detach"],
                &["merge", "--no-commit", "feature"],
                &["merge", "--abort"],
                &["merge", "--no-edit", "other"],
            ],
        ),
        (
            "checkout",
            &[
                &["merge", "--no-commit", "feature"],
                &["checkout", "-q", "-f"],
                &["merge", "--no-edit", "other"],
            ],
        ),
        (
            "stash",
            &[
                &["stash", "pop", "-q"],
                &["checkout", "-q", "-f"],
                &["merge", "--no-edit", "other"],
            ],
        ),
        (
            "stash-in-merge",
            &[
                &["merge", "--no-commit", "other"],
                &["stash", "pop", "-q"],
                &["commit", "-q", "-m", "merge"],
            ],
        ),
        (
            "pick",
            &[
                &["cherry-pick", "--no-commit", "feature"],
                &["checkout", "-q", "-f"],
                &["merge", "--no-edit", "other"],
            ],
        ),
    ];
    for (name, steps) in cases {
        let ours = format!("{}{OURS_ADD}", BASE.replace("return 1", "return 10"));
        let dir = repo(name, true, &ours, &format!("{BASE}{THEIRS_ADD}"));
        let d = dir.0.as_path();
        other_branch(d);
        if name.starts_with("stash") {
            // A change to the base's m.py, popped onto main's.
            ok(d, &["checkout", "-q", "main~1"]);
            std::fs::write(d.join("m.py"), format!("{BASE}{THEIRS_ADD}")).unwrap();
            ok(d, &["stash", "-q"]);
            ok(d, &["checkout", "-q", "main"]);
        }
        for step in steps {
            ok(d, step);
        }
        let parents = ok(d, &["rev-list", "--parents", "-n", "1", "HEAD"]);
        assert_eq!(parents.split_whitespace().count(), 3, "{name}: no merge");
        let out = yonk(d, &["explain", "HEAD"]);
        assert!(!text(&out).contains("m.py"), "{name}:\n{}", text(&out));
        assert_eq!(out.status.code(), Some(1), "{name}:\n{}", text(&out));
    }
}

/// `git merge -s ours` merges no file. A run of the same merge that was undone
/// before has the same two parents, and is not in the note either.
#[test]
fn a_merge_that_keeps_ours_has_no_note_from_an_undone_run() {
    type Steps = &'static [&'static [&'static str]];
    const OURS: &[&str] = &["merge", "--no-edit", "-s", "ours", "feature"];
    const OURS_STOPPED: &[&str] = &["merge", "--no-commit", "-s", "ours", "feature"];
    const COMMIT: &[&str] = &["commit", "-q", "-m", "merge"];
    const DETACH: &[&str] = &["checkout", "-q", "--detach"];
    const MERGE: &[&str] = &["merge", "--no-commit", "feature"];
    const ABORT: &[&str] = &["merge", "--abort"];
    let cases: [(&str, Steps); 6] = [
        ("ours-abort", &[MERGE, ABORT, OURS]),
        ("ours-reset", &[MERGE, &["reset", "-q", "--hard"], OURS]),
        ("ours-twice", &[MERGE, ABORT, MERGE, ABORT, OURS]),
        ("ours-stopped", &[MERGE, ABORT, OURS_STOPPED, COMMIT]),
        // Git logs nothing for an undo by `checkout -f`, or on no branch.
        ("ours-checkout", &[MERGE, &["checkout", "-q", "-f"], OURS]),
        ("ours-detached", &[DETACH, MERGE, ABORT, OURS]),
    ];
    for (name, steps) in cases {
        // One of each: a clean run and one with a conflict.
        for theirs in [
            format!("{BASE}{THEIRS_ADD}"),
            BASE.replace("return 1", "return 11"),
        ] {
            let ours = BASE.replace("return 1", "return 10");
            let dir = repo(name, true, &ours, &theirs);
            let d = dir.0.as_path();
            for &step in steps {
                if step == MERGE {
                    git(d, step); // May stop at the conflict.
                    ok(d, &["rev-parse", "--verify", "MERGE_HEAD"]);
                } else {
                    ok(d, step);
                }
            }
            ok(d, &["rev-parse", "--verify", "HEAD^2"]);
            let out = yonk(d, &["explain", "HEAD"]);
            assert_eq!(out.status.code(), Some(1), "{name}: {}", text(&out));
            assert!(text(&out).contains("no yonk provenance"), "{}", text(&out));
        }
    }
}

/// The run that the merge commit concludes keeps its note, whatever was undone
/// before it.
#[test]
fn a_merge_made_again_after_an_abort_gets_its_note() {
    for (name, detach, concluded_by_commit) in [
        ("again", false, false),
        ("again-stopped", false, true),
        ("again-detached", true, true),
    ] {
        let dir = repo(
            name,
            true,
            &format!("{BASE}{OURS_ADD}"),
            &format!("{BASE}{THEIRS_ADD}"),
        );
        let d = dir.0.as_path();
        if detach {
            ok(d, &["checkout", "-q", "--detach"]);
        }
        ok(d, &["merge", "--no-commit", "feature"]);
        ok(d, &["merge", "--abort"]);
        if concluded_by_commit {
            ok(d, &["merge", "--no-commit", "feature"]);
            ok(d, &["commit", "-q", "-m", "merge"]);
        } else {
            ok(d, &["merge", "--no-edit", "feature"]);
        }
        let out = yonk(d, &["explain"]);
        assert!(out.status.success(), "{name}: {}", text(&out));
        let shown = String::from_utf8_lossy(&out.stdout);
        assert!(shown.contains("kept theirs     function div"), "{shown}");
    }
}

/// `git merge-tree` runs the driver too, but changes no branch: the next
/// merge commit's note must not name its files.
#[test]
fn a_merge_in_memory_is_not_in_the_next_merge_commits_note() {
    for (name, theirs) in [
        ("memory-clean", format!("{BASE}{THEIRS_ADD}")),
        ("memory-conflict", BASE.replace("return 1", "return 11")),
    ] {
        let ours = BASE.replace("return 1", "return 10");
        let dir = repo(name, true, &ours, &theirs);
        let d = dir.0.as_path();
        other_branch(d);
        let out = git(d, &["merge-tree", "--write-tree", "main", "feature"]);
        // 129: a git before 2.38, which has no `--write-tree`.
        if out.status.code() == Some(129) {
            return;
        }
        assert_eq!(
            out.status.code(),
            Some(i32::from(name == "memory-conflict")),
            "{}",
            text(&out)
        );
        ok(d, &["merge", "--no-edit", "other"]);
        let out = yonk(d, &["explain", "HEAD"]);
        assert_eq!(out.status.code(), Some(1), "{name}: {}", text(&out));
        assert!(text(&out).contains("no yonk provenance"), "{}", text(&out));
    }
}

/// While a rebase is stopped at a merge, `MERGE_HEAD` names that merge for
/// every driver run, also for one in memory.
#[test]
fn a_merge_in_memory_is_not_in_the_note_of_a_stopped_rebase() {
    let ours = BASE.replace("return 1", "return 10");
    let theirs = BASE.replace("return 1", "return 11");
    let dir = repo("memory-rebase", true, &ours, &theirs);
    let d = dir.0.as_path();
    // `left` and `right` both change h.py, which the rebased merge lacks.
    ok(d, &["checkout", "-q", "-b", "left", "main~1"]);
    std::fs::write(d.join("h.py"), BASE).unwrap();
    ok(d, &["add", "h.py"]);
    ok(d, &["commit", "-q", "-m", "h"]);
    ok(d, &["checkout", "-q", "-b", "right"]);
    std::fs::write(d.join("h.py"), &theirs).unwrap();
    ok(d, &["commit", "-q", "-am", "right"]);
    ok(d, &["checkout", "-q", "left"]);
    std::fs::write(d.join("h.py"), format!("{BASE}{OURS_ADD}")).unwrap();
    ok(d, &["commit", "-q", "-am", "left"]);
    other_branch(d);

    let resolve = || {
        std::fs::write(d.join("m.py"), BASE.replace("return 1", "return 12")).unwrap();
        ok(d, &["add", "m.py"]);
    };
    assert!(!git(d, &["merge", "feature"]).status.success());
    resolve();
    ok(d, &["commit", "-q", "-m", "merge"]);
    let out = git(d, &["rebase", "-q", "--rebase-merges", "other"]);
    assert!(!out.status.success(), "{}", text(&out));
    ok(d, &["rev-parse", "--verify", "MERGE_HEAD"]);
    let out = git(d, &["merge-tree", "--write-tree", "left", "right"]);
    // 129: a git before 2.38, which has no `--write-tree`.
    if out.status.code() == Some(129) {
        return;
    }
    assert!(out.status.success(), "{}", text(&out));
    resolve();
    ok(d, &["-c", "core.editor=true", "rebase", "--continue"]);
    ok(d, &["rev-parse", "--verify", "HEAD^2"]);
    let out = yonk(d, &["explain"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("m.py"), "{}", text(&out));
    assert!(!text(&out).contains("h.py"), "{}", text(&out));
}

/// A stash popped while a rebase is stopped with a `MERGE_HEAD` is not in the
/// note of the merge commit, whatever git stopped for.
#[test]
fn a_stash_popped_in_a_stopped_rebase_is_not_in_the_merge_commits_note() {
    // How the rebase gets to the stop: its todo list edited with `sed`.
    // A backslash before a real newline adds a line in GNU's and macOS's sed.
    for (name, edit) in [
        ("stash-rebase", ""),
        // A merge line that names no commit to take the message from.
        ("stash-rebase-new", "s/^merge -C [0-9a-f]* /merge /"),
        ("stash-rebase-short", "s/^merge -C/m -C/"),
        // `git merge` by hand at a stop that is no merge.
        ("stash-rebase-break", "s/^merge/break\\\n&/"),
        // u.txt is in the way: git keeps the merge for the next try.
        (
            "stash-rebase-again",
            "s/^merge/exec echo x > u.txt\\\n&/",
        ),
    ] {
        let by_hand = name.ends_with("break");
        let again = name.ends_with("again");
        let ours = BASE.replace("return 1", "return 10");
        let theirs = BASE.replace("return 1", "return 11");
        let dir = repo(name, true, &ours, &theirs);
        let d = dir.0.as_path();
        // main and the stash change h.py in two functions.
        ok(d, &["checkout", "-q", "feature"]);
        std::fs::write(d.join("u.txt"), "u\n").unwrap();
        ok(d, &["add", "u.txt"]);
        ok(d, &["commit", "-q", "-m", "u"]);
        ok(d, &["checkout", "-q", "main"]);
        std::fs::write(d.join("h.py"), BASE).unwrap();
        ok(d, &["add", "h.py"]);
        ok(d, &["commit", "-q", "-m", "h"]);
        std::fs::write(d.join("h.py"), format!("{BASE}{THEIRS_ADD}")).unwrap();
        ok(d, &["stash", "-q"]);
        std::fs::write(d.join("h.py"), &ours).unwrap();
        ok(d, &["commit", "-q", "-am", "h2"]);
        ok(d, &["checkout", "-q", "-b", "other", "main~3"]);
        std::fs::write(d.join("g.txt"), "g\n").unwrap();
        ok(d, &["add", "g.txt"]);
        ok(d, &["commit", "-q", "-m", "other"]);
        ok(d, &["checkout", "-q", "main"]);

        let resolve = || {
            std::fs::write(d.join("m.py"), BASE.replace("return 1", "return 12")).unwrap();
            ok(d, &["add", "m.py"]);
        };
        assert!(!git(d, &["merge", "feature"]).status.success());
        resolve();
        ok(d, &["commit", "-q", "-m", "merge"]);

        let editor = format!("sequence.editor=sed -i.bak -e '{edit}'");
        let rebase = ["rebase", "-q", "-i", "--rebase-merges", "other"];
        let out = git(d, &[&["-c", &editor][..], &rebase].concat());
        if by_hand {
            assert!(!git(d, &["merge", "feature"]).status.success());
        } else {
            assert!(!out.status.success(), "{name}: {}", text(&out));
        }
        ok(d, &["rev-parse", "--verify", "MERGE_HEAD"]);
        if !again {
            resolve();
        }
        ok(d, &["stash", "pop", "-q"]);
        // The merge commit gets the stash's h.py: a file that is ours' there
        // would be left out of the note anyway.
        let popped = std::fs::read(d.join("h.py")).unwrap();
        if again {
            ok(d, &["checkout", "-q", "HEAD", "--", "h.py"]);
            std::fs::remove_file(d.join("u.txt")).unwrap();
            let out = git(d, &["rebase", "--continue"]);
            assert!(!out.status.success(), "{name}: {}", text(&out));
            resolve();
        }
        std::fs::write(d.join("h.py"), popped).unwrap();
        ok(d, &["add", "h.py"]);
        if by_hand {
            ok(d, &["commit", "-q", "-m", "merge"]);
        } else {
            ok(d, &["-c", "core.editor=true", "rebase", "--continue"]);
        }
        ok(d, &["rev-parse", "--verify", "HEAD^2"]);
        assert!(!git(d, &["diff", "--quiet", "HEAD^1", "HEAD", "--", "h.py"]).status.success());
        let out = yonk(d, &["explain"]);
        assert!(out.status.success(), "{name}: {}", text(&out));
        assert!(text(&out).contains("m.py"), "{name}: {}", text(&out));
        assert!(!text(&out).contains("h.py"), "{name}: {}", text(&out));
    }
}

/// A conflict in an earlier commit of the rebase leaves nothing behind that
/// costs the merge commit its note.
#[test]
fn a_rebase_that_stopped_before_the_merge_still_writes_its_note() {
    let dir = repo(
        "rebase-earlier-stop",
        true,
        &BASE.replace("return 1", "return 10"),
        &format!("{BASE}{THEIRS_ADD}"),
    );
    let d = dir.0.as_path();
    ok(d, &["merge", "--no-edit", "feature"]);
    ok(d, &["checkout", "-q", "-b", "other", "main~1^"]);
    std::fs::write(d.join("m.py"), BASE.replace("return 1", "return 13")).unwrap();
    ok(d, &["commit", "-q", "-am", "other"]);
    ok(d, &["checkout", "-q", "main"]);
    let out = git(d, &["rebase", "-q", "--rebase-merges", "other"]);
    assert!(!out.status.success(), "{}", text(&out));
    std::fs::write(d.join("m.py"), BASE.replace("return 1", "return 14")).unwrap();
    ok(d, &["add", "m.py"]);
    ok(d, &["-c", "core.editor=true", "rebase", "--continue"]);
    ok(d, &["rev-parse", "--verify", "HEAD^2"]);
    let out = yonk(d, &["explain"]);
    assert!(out.status.success(), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(shown.contains("kept theirs     function div"), "{shown}");
}

/// A rebase makes its merge commits without `git merge`; they keep their
/// notes.
#[test]
fn a_merge_commit_that_a_rebase_makes_again_gets_its_note() {
    let dir = repo(
        "rebase-merges",
        true,
        &format!("{BASE}{OURS_ADD}"),
        &format!("{BASE}{THEIRS_ADD}"),
    );
    let d = dir.0.as_path();
    other_branch(d);
    ok(d, &["merge", "--no-edit", "feature"]);
    // Git then locks the file that the link names.
    #[cfg(unix)]
    {
        std::fs::rename(d.join(".git/index"), d.join(".git/real-index")).unwrap();
        std::os::unix::fs::symlink("real-index", d.join(".git/index")).unwrap();
    }
    ok(d, &["rebase", "-q", "--rebase-merges", "other"]);
    ok(d, &["rev-parse", "--verify", "HEAD^2"]);
    let out = yonk(d, &["explain"]);
    assert!(out.status.success(), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(shown.contains("kept theirs     function div"), "{shown}");
}

/// A merge of feature that was undone is not in the note of `git merge -s
/// ours feature`, which merges no file: same parents, and no hook runs at the
/// undo. Git logs none of these undos.
#[test]
fn an_undone_merge_is_not_in_the_note_of_a_merge_that_keeps_ours() {
    let ours = BASE.replace("return 1", "return 10");
    let clean = format!("{BASE}{THEIRS_ADD}");
    let conflict = BASE.replace("return 1", "return 11");
    for (name, theirs, resolve, undo) in [
        ("undone-abort", &clean, false, &["merge", "--abort"][..]),
        ("undone-checkout", &clean, false, &["checkout", "-q", "-f"]),
        (
            "undone-conflict",
            &conflict,
            false,
            &["checkout", "-q", "-f"],
        ),
        // What was resolved in the merge that was undone doesn't count.
        ("undone-resolved", &conflict, true, &["merge", "--abort"]),
    ] {
        let dir = repo(name, true, &ours, theirs);
        let d = dir.0.as_path();
        if undo[0] == "merge" {
            ok(d, &["checkout", "-q", "--detach"]);
        }
        let out = git(d, &["merge", "--no-commit", "feature"]);
        assert_eq!(out.status.success(), *theirs == clean, "{}", text(&out));
        if resolve {
            std::fs::write(d.join("m.py"), BASE.replace("return 1", "return 12")).unwrap();
            ok(d, &["add", "m.py"]);
        }
        ok(d, undo);
        ok(d, &["merge", "--no-commit", "-s", "ours", "feature"]);
        ok(d, &["commit", "-q", "-m", "merge"]);
        ok(d, &["rev-parse", "--verify", "HEAD^2"]);
        let out = yonk(d, &["explain", "HEAD"]);
        assert_eq!(out.status.code(), Some(1), "{name}: {}", text(&out));
        assert!(text(&out).contains("no yonk provenance"), "{}", text(&out));
    }
}

/// A merge commit that has our version of a file keeps the file in its note
/// when yonk's merge, or the person who resolved it, came to that version.
#[test]
fn a_merge_that_ends_in_our_version_still_has_its_note() {
    let ours = BASE
        .replace("return 1", "return 10")
        .replace("return 2", "return 20");
    // ours has all of theirs, and more.
    let subset = BASE.replace("return 1", "return 10");
    let conflict = BASE.replace("return 1", "return 11");
    for (name, theirs, resolve) in [
        ("ours-subset", &subset, None),
        ("ours-checkout", &conflict, Some("--ours")),
        ("ours-head", &conflict, Some("HEAD")),
    ] {
        let dir = repo(name, true, &ours, theirs);
        let d = dir.0.as_path();
        let out = git(d, &["merge", "--no-commit", "feature"]);
        assert_eq!(out.status.success(), resolve.is_none(), "{}", text(&out));
        if let Some(from) = resolve {
            ok(d, &["checkout", "-q", from, "--", "m.py"]);
            ok(d, &["add", "m.py"]);
        }
        ok(d, &["commit", "-q", "-m", "merge"]);
        ok(d, &["rev-parse", "--verify", "HEAD^2"]);
        ok(d, &["diff", "--exit-code", "HEAD^1", "HEAD"]);
        let out = yonk(d, &["explain"]);
        assert!(out.status.success(), "{name}: {}", text(&out));
        assert!(text(&out).contains("m.py"), "{name}: {}", text(&out));
        let note = ok(d, &["notes", "--ref=refs/notes/yonk", "show", "HEAD"]);
        assert!(!note.contains("kept_ours"), "{note}");
    }
}

/// Git leaves the id of an annotated tag in `MERGE_HEAD`, and the commit it
/// names becomes the parent. The merge gets its note all the same, and one
/// still in progress keeps its records for the commit that concludes it.
#[test]
fn a_merge_of_an_annotated_tag_gets_its_note() {
    for (name, nested, stopped) in [
        ("tag", false, false),
        ("tag-of-tag", true, false),
        ("tag-no-commit", false, true),
    ] {
        let dir = repo(
            name,
            true,
            &format!("{BASE}{OURS_ADD}"),
            &format!("{BASE}{THEIRS_ADD}"),
        );
        let d = dir.0.as_path();
        ok(d, &["tag", "-a", "-m", "v1", "v1", "feature"]);
        if nested {
            ok(d, &["tag", "-a", "-m", "v2", "v2", "v1"]);
        }
        let tag = if nested { "v2" } else { "v1" };
        if stopped {
            ok(d, &["merge", "--no-commit", "--no-ff", tag]);
            // The hook may run while the merge is in progress.
            let out = yonk(d, &["explain", "--record"]);
            assert!(out.status.success(), "{name}: {}", text(&out));
            ok(d, &["commit", "-q", "--no-edit"]);
        } else {
            ok(d, &["merge", "--no-edit", tag]);
        }
        let out = yonk(d, &["explain", "HEAD"]);
        assert!(out.status.success(), "{name}: {}", text(&out));
        let shown = String::from_utf8_lossy(&out.stdout);
        assert!(
            shown.contains("kept theirs     function div"),
            "{name}: {shown}"
        );
    }
}

/// Worktrees share the hooks and the common git dir, but each has a merge of
/// its own in progress: a commit in one leaves the other's records alone, and
/// takes none of them.
#[test]
fn a_commit_in_another_worktree_keeps_the_note_of_a_waiting_merge() {
    for (name, merge_in_linked) in [("worktree-main", false), ("worktree-linked", true)] {
        let dir = repo(
            name,
            true,
            &format!("{BASE}{OURS_ADD}"),
            &format!("{BASE}{THEIRS_ADD}"),
        );
        let d = dir.0.as_path();
        other_branch(d);
        // Both at the same commit, so only the worktree tells them apart.
        ok(d, &["worktree", "add", "-q", "-b", "w", "linked", "main"]);
        let linked = d.join("linked");
        let (waiting, busy) = if merge_in_linked {
            (linked.as_path(), d)
        } else {
            (d, linked.as_path())
        };
        ok(waiting, &["merge", "--no-commit", "--no-ff", "feature"]);

        // A merge commit that no driver took part in, then a plain commit.
        ok(busy, &["merge", "--no-edit", "other"]);
        let out = yonk(busy, &["explain"]);
        assert_eq!(out.status.code(), Some(1), "{name}: {}", text(&out));
        ok(busy, &["commit", "-q", "--allow-empty", "-m", "plain"]);

        ok(waiting, &["commit", "-q", "--no-edit"]);
        let out = yonk(waiting, &["explain"]);
        assert!(out.status.success(), "{name}: {}", text(&out));
        let shown = String::from_utf8_lossy(&out.stdout);
        assert!(shown.starts_with("m.py: combined"), "{name}: {shown}");
    }
}
