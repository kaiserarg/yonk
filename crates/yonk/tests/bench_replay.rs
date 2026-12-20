//! `yonk bench` replay engine, end to end on synthetic temp git repos (no
//! network): per-merge records and totals, and that the user's HEAD, index,
//! refs and worktree list are left exactly as they were.

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, YonkSnapshot};

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use replay::*;

/// The replay engine, compiled from the CLI crate's source so the test can
/// call it directly (the `yonk` crate is a binary, not a library).
#[allow(dead_code)]
#[path = "../src/bench/replay.rs"]
mod replay;

/// `--merges FILE` (`replay.rs` reaches it as `super::merge_list`).
#[allow(dead_code)]
#[path = "../src/bench/merge_list.rs"]
mod merge_list;

/// The semantic checks the replay runs on git's result to find caught
/// breaks (`replay.rs` reaches them as `super::checked`).
#[allow(dead_code)]
#[path = "../src/bench/checked.rs"]
mod checked;

/// How the repo's own `merge` attributes and Yonk's lines combine
/// (`replay.rs` reaches it as `super::attrs`).
#[allow(dead_code)]
#[path = "../src/bench/attrs.rs"]
mod attrs;

struct Sandbox {
    root: PathBuf,
    date: u64,
    /// This sandbox's snapshot of the yonk binary under test.
    yonk: YonkSnapshot,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-bench-replay-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "tmp", "repo"] {
            enospc::io_ok(
                std::fs::create_dir_all(root.join(d)),
                "creating the test sandbox",
            );
        }
        let yonk = YonkSnapshot::new(&root.join("bin"));
        let sb = Sandbox {
            root,
            date: 1_700_000_000,
            yonk,
        };
        sb.git(&["init", "-q", "-b", "main"]);
        sb
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    fn env(&self, c: &mut Command) {
        let home = self.root.join("home");
        c.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Yonk Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Yonk Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env("TMPDIR", self.tmp())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("YONK_STATS");
    }

    fn git_out(&self, args: &[&str]) -> Output {
        let mut c = Command::new("git");
        c.current_dir(self.repo()).args(args);
        self.env(&mut c);
        let date = format!("@{} +0000", self.date);
        c.env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date);
        enospc::output_ok(c.output(), "running git")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn write(&self, name: &str, text: &str) {
        enospc::io_ok(
            std::fs::write(self.repo().join(name), text),
            "writing a test file",
        );
    }

    fn commit(&mut self, msg: &str) {
        self.date += 60;
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Merge `branch` into the current branch; if git conflicts, commit
    /// `resolution` (file, text) as the human resolution.
    fn merge(&mut self, branch: &str, resolution: &[(&str, &str)]) {
        self.date += 60;
        let out = self.git_out(&["merge", "-q", "--no-ff", "--no-edit", branch]);
        if !resolution.is_empty() {
            assert!(
                !out.status.success(),
                "expected git to conflict on {branch}"
            );
            for (f, text) in resolution {
                self.write(f, text);
            }
            self.commit(&format!("merge {branch}"));
        } else {
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    fn yonk_bench(&self, args: &[&str]) -> Output {
        let mut c = self.yonk.command();
        c.current_dir(self.repo()).arg("bench").args(args);
        self.env(&mut c);
        enospc::output_ok(c.output(), "running yonk bench")
    }

    /// Three merges, oldest first: a false conflict Yonk resolves, a real
    /// conflict, a clean merge. Returns their commit ids, newest first.
    fn build_history(&mut self) -> [String; 3] {
        let a = "def a():\n    return 1\n";
        self.write("m.py", a);
        self.write("r.py", "def f():\n    return 1\n");
        self.write("notes.txt", "one\n");
        self.commit("base");

        // 1. False conflict: both sides append a different function.
        self.git(&["checkout", "-q", "-b", "add-c"]);
        self.write("m.py", &format!("{a}\n\ndef c():\n    return 3\n"));
        self.commit("add c");
        self.git(&["checkout", "-q", "main"]);
        self.write("m.py", &format!("{a}\n\ndef b():\n    return 2\n"));
        self.commit("add b");
        let both = format!("{a}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n");
        self.merge("add-c", &[("m.py", &both)]);
        let false_conflict = self.git(&["rev-parse", "HEAD"]);

        // 2. Real conflict: both sides change the same line differently.
        self.git(&["checkout", "-q", "-b", "three"]);
        self.write("r.py", "def f():\n    return 3\n");
        self.commit("f returns 3");
        self.git(&["checkout", "-q", "main"]);
        self.write("r.py", "def f():\n    return 2\n");
        self.commit("f returns 2");
        self.merge("three", &[("r.py", "def f():\n    return 5\n")]);
        let real_conflict = self.git(&["rev-parse", "HEAD"]);

        // 3. Clean merge: different files.
        self.git(&["checkout", "-q", "-b", "docs"]);
        self.write("more.txt", "two\n");
        self.commit("more docs");
        self.git(&["checkout", "-q", "main"]);
        self.write("notes.txt", "one\nand a half\n");
        self.commit("notes");
        self.merge("docs", &[]);
        let clean = self.git(&["rev-parse", "HEAD"]);

        [clean, real_conflict, false_conflict]
    }

    fn options(&self) -> ReplayOptions {
        ReplayOptions {
            repo: self.repo(),
            yonk_bin: self.yonk.path().to_path_buf(),
            limit: None,
            since: None,
            merges: None,
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn files(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

/// `replay` in-process, asserting that no merge was skipped. The run's own
/// error and the callbacks' messages are classified first, so a full disk
/// never reaches the records (bead yonk-6tbj).
fn replay_ok(opts: &ReplayOptions) -> (Vec<MergeRecord>, BenchSummary) {
    let mut errors = Vec::new();
    let out = enospc::run_ok(
        replay(opts, |c, e| errors.push(format!("{c}: {e:#}"))),
        "replaying",
    );
    enospc::check_texts(&errors, "replaying merges");
    assert!(errors.is_empty(), "{errors:?}");
    out
}

#[test]
fn replays_three_merges_and_counts_conflicts() {
    let mut sb = Sandbox::new("records");
    let [clean, real, false_conflict] = sb.build_history();

    let (records, summary) = replay_ok(&sb.options());
    assert_eq!(
        records,
        vec![
            MergeRecord {
                commit: clean,
                clean_diffs: vec![],
                git_conflicted_files: vec![],
                yonk_conflicted_files: vec![],
                yonk_matches_human: None,
                validation_rejections: Vec::new(),
                removed_vs_human: vec![],
                caught_break_files: vec![],
                refused_clean_files: vec![],
            },
            MergeRecord {
                commit: real,
                clean_diffs: vec![],
                git_conflicted_files: files(&["r.py"]),
                yonk_conflicted_files: files(&["r.py"]),
                yonk_matches_human: None,
                validation_rejections: Vec::new(),
                removed_vs_human: vec![],
                caught_break_files: vec![],
                refused_clean_files: vec![],
            },
            MergeRecord {
                commit: false_conflict.clone(),
                clean_diffs: vec![],
                git_conflicted_files: files(&["m.py"]),
                yonk_conflicted_files: vec![],
                yonk_matches_human: Some(true),
                validation_rejections: Vec::new(),
                removed_vs_human: vec![("m.py".into(), true)],
                caught_break_files: vec![],
                refused_clean_files: vec![],
            },
        ]
    );
    assert_eq!(
        summary,
        BenchSummary {
            merges: 3,
            skipped: 0,
            clean_diffs: 0,
            clean_diffs_git_matches_human: 0,
            clean_diffs_yonk_matches_human: 0,
            git_conflicted_merges: 2,
            yonk_conflicted_merges: 1,
            git_conflicts: 2,
            yonk_conflicts: 1,
            conflicts_removed: 1,
            conflicts_added: 0,
            caught_breaks: 0,
            clean_merges_refused: 0,
            matches_human: 1,
            differs_from_human: 0,
            validation_rejected: 0,
            validation_rejections: Vec::new(),
            removed_match_human: 1,
            removed_differ_human: 0,
        }
    );

    // --limit takes the newest merges; --since filters by date.
    let mut opts = sb.options();
    opts.limit = Some(1);
    let (limited, _) = replay_ok(&opts);
    assert_eq!(limited.len(), 1);
    let mut opts = sb.options();
    opts.since = Some("@4000000000".into());
    assert!(replay_ok(&opts).0.is_empty());

    // The CLI prints the one-line summary.
    let out = sb.yonk_bench(&[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("Yonk would have removed 1 of 2 merge conflicts"),
        "{stdout}"
    );
    let out = sb.yonk_bench(&["--limit", "1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("Yonk would have removed 0 of 0 merge conflicts (1 merges"),
        "{stdout}"
    );
}

#[test]
fn human_resolution_that_differs_is_reported() {
    let mut sb = Sandbox::new("differs");
    let a = "def a():\n    return 1\n";
    sb.write("m.py", a);
    sb.commit("base");
    sb.git(&["checkout", "-q", "-b", "side"]);
    sb.write("m.py", &format!("{a}\n\ndef c():\n    return 3\n"));
    sb.commit("add c");
    sb.git(&["checkout", "-q", "main"]);
    sb.write("m.py", &format!("{a}\n\ndef b():\n    return 2\n"));
    sb.commit("add b");
    // The human kept only b.
    sb.merge(
        "side",
        &[("m.py", &format!("{a}\n\ndef b():\n    return 2\n"))],
    );

    let (records, summary) = replay_ok(&sb.options());
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].yonk_matches_human, Some(false));
    assert_eq!(summary.differs_from_human, 1);
    assert_eq!(summary.conflicts_removed, 1);
    assert_eq!(records[0].removed_vs_human, vec![("m.py".into(), false)]);
    assert_eq!(summary.removed_differ_human, 1);
}

/// One merge where Yonk removes the conflicts on two files but another file
/// still conflicts: each removed file is still compared with the human
/// resolution (one matches, one differs), though the merge as a whole is not.
#[test]
fn removed_conflicts_are_compared_when_other_files_still_conflict() {
    let mut sb = Sandbox::new("partial");
    let a = "def a():\n    return 1\n";
    sb.write("m.py", a);
    sb.write("n.py", a);
    sb.write("r.py", "def f():\n    return 1\n");
    sb.commit("base");
    sb.git(&["checkout", "-q", "-b", "side"]);
    let with_c = format!("{a}\n\ndef c():\n    return 3\n");
    sb.write("m.py", &with_c);
    sb.write("n.py", &with_c);
    sb.write("r.py", "def f():\n    return 3\n");
    sb.commit("side");
    sb.git(&["checkout", "-q", "main"]);
    let with_b = format!("{a}\n\ndef b():\n    return 2\n");
    sb.write("m.py", &with_b);
    sb.write("n.py", &with_b);
    sb.write("r.py", "def f():\n    return 2\n");
    sb.commit("main");
    let both = format!("{a}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n");
    // The human kept both functions in m.py but only b in n.py.
    sb.merge(
        "side",
        &[
            ("m.py", &both),
            ("n.py", &with_b),
            ("r.py", "def f():\n    return 5\n"),
        ],
    );

    let (records, summary) = replay_ok(&sb.options());
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!(r.git_conflicted_files, files(&["m.py", "n.py", "r.py"]));
    assert_eq!(r.yonk_conflicted_files, files(&["r.py"]));
    assert_eq!(r.yonk_matches_human, None);
    assert_eq!(
        r.removed_vs_human,
        vec![("m.py".into(), true), ("n.py".into(), false)]
    );
    assert_eq!(
        (summary.removed_match_human, summary.removed_differ_human),
        (1, 1)
    );
    assert_eq!((summary.matches_human, summary.differs_from_human), (0, 0));

    let out = sb.yonk_bench(&[]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(
            "1 of 2 conflicts Yonk removed match the human resolution, file by file; these differ:\n"
        ),
        "{stdout}"
    );
    let differ = format!("  {}  n.py\n", &r.commit[..12]);
    assert!(stdout.contains(&differ), "{stdout}");
    assert!(!stdout.contains("  m.py\n"), "{stdout}");

    let out = sb.yonk_bench(&["--json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(v["summary"]["removed_match_human"], 1);
    assert_eq!(v["summary"]["removed_differ_human"], 1);
    assert_eq!(
        v["merges"][0]["removed_vs_human"],
        serde_json::json!([
            {"path": "m.py", "matches_human": true},
            {"path": "n.py", "matches_human": false},
        ])
    );
}

#[test]
fn counts_merges_validation_rejected() {
    let mut sb = Sandbox::new("rejected");
    let base = "def foo():\n    return 1\n\n\ndef main():\n    return 0\n";
    sb.write("m.py", base);
    sb.commit("base");
    // Theirs adds a use of `foo`; ours renames `foo`. Entity by entity this
    // merges cleanly into a use of a function that no longer exists, so
    // validation rejects it and the driver returns git's line merge. (The
    // use is an attribute name, which the name-only check still counts: a
    // new call or read of a renamed function conflicts on the definition
    // instead, beads yonk-pxp6, yonk-1a81 and yonk-7l79.)
    sb.git(&["checkout", "-q", "-b", "call"]);
    sb.write(
        "m.py",
        "def foo():\n    return 1\n\n\ndef main(h):\n    return [h.foo]\n",
    );
    sb.commit("call foo");
    sb.git(&["checkout", "-q", "main"]);
    sb.write(
        "m.py",
        "def bar():\n    return 1\n\n\ndef main():\n    return 0\n",
    );
    sb.commit("rename foo");
    sb.merge("call", &[]);

    let (records, summary) = replay_ok(&sb.options());
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].validation_rejected(), 1);
    assert_eq!(records[0].validation_rejections[0].path, "m.py");
    assert_eq!(
        records[0].validation_rejections[0].reason,
        "unresolved-name"
    );
    assert_eq!(summary.validation_rejected, 1);

    let out = sb.yonk_bench(&[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("; 1 file merges rejected by validation"),
        "{stdout}"
    );
    // The log lives in the temp dir and is gone after the run.
    assert_eq!(list_dir(&sb.tmp()), Vec::<String>::new());
}

/// Everything about the user's repo a replay must not change.
fn snapshot(sb: &Sandbox) -> Vec<String> {
    let git_dir = PathBuf::from(sb.git(&["rev-parse", "--absolute-git-dir"]));
    let index = std::fs::read(git_dir.join("index")).unwrap();
    vec![
        sb.git(&["rev-parse", "HEAD"]),
        sb.git(&["symbolic-ref", "HEAD"]),
        format!("{index:?}"),
        sb.git(&["worktree", "list", "--porcelain"]),
        sb.git(&["for-each-ref"]),
        sb.git(&["config", "--list", "--local"]),
        format!("{:?}", list_dir(&git_dir)),
        format!("{:?}", std::fs::read_to_string(sb.repo().join("m.py"))),
    ]
}

fn list_dir(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn user_head_index_and_worktrees_are_unchanged() {
    let mut sb = Sandbox::new("untouched");
    sb.build_history();
    // Uncommitted work in the user's tree and index must survive.
    sb.write("m.py", "def staged():\n    pass\n");
    sb.git(&["add", "m.py"]);
    sb.write("m.py", "def unstaged():\n    pass\n");

    let before = snapshot(&sb);
    let out = sb.yonk_bench(&[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(snapshot(&sb), before);
    // No leftover temp worktrees, and no stats written for replayed merges.
    assert_eq!(list_dir(&sb.tmp()), Vec::<String>::new());
    let git_dir = PathBuf::from(sb.git(&["rev-parse", "--absolute-git-dir"]));
    assert!(!git_dir.join("yonk").exists());
}

#[test]
fn outside_a_repo_is_an_error_not_a_panic() {
    let sb = Sandbox::new("norepo");
    std::fs::remove_dir_all(sb.repo().join(".git")).unwrap();
    let mut opts = sb.options();
    opts.repo = sb.tmp();
    // The expected error is only accepted once the disk is ruled out.
    let err = enospc::run_err(replay(&opts, |_, _| {}), "replaying");
    assert!(err.to_string().contains("not a git repository"), "{err}");
    let out = sb.yonk_bench(&[]);
    assert_eq!(out.status.code(), Some(2));
}

/// The Yonk run resolves the repo's own `.gitattributes` as a repo after
/// `yonk setup` does (bead yonk-m7lb): the root file's `merge=text` cannot
/// keep Yonk out (`m.py`), the root file's explicit custom driver stays the
/// repo's (`lib.py`; undefined here, so git's text merge conflicts in both
/// runs), so does its `-merge` (`k.py`, yonk-9m6a: always a conflict), and
/// a deeper `.gitattributes` wins as it does over setup's root block
/// (`sub/n.py`, unmergeable in both runs). Plain git keeps the repo's
/// attributes throughout.
#[test]
fn repo_gitattributes_resolve_like_yonk_setup() {
    assert!(
        git_supports_attr_source(),
        "these tests need git 2.42+ (--attr-source)"
    );
    let mut sb = Sandbox::new("attrs");
    enospc::io_ok(
        std::fs::create_dir_all(sb.repo().join("sub")),
        "creating the test sandbox",
    );
    sb.write(
        ".gitattributes",
        "*.py merge=text\nk.py -merge\nlib.py merge=other\n*.txt -diff",
    );
    sb.write("sub/.gitattributes", "*.py -merge\n");
    let a = "def a():\n    return 1\n";
    for f in ["m.py", "k.py", "lib.py", "sub/n.py"] {
        sb.write(f, a);
    }
    sb.commit("base");
    sb.git(&["checkout", "-q", "-b", "side"]);
    let with_c = format!("{a}\n\ndef c():\n    return 3\n");
    for f in ["m.py", "k.py", "lib.py", "sub/n.py"] {
        sb.write(f, &with_c);
    }
    sb.commit("add c");
    sb.git(&["checkout", "-q", "main"]);
    let with_b = format!("{a}\n\ndef b():\n    return 2\n");
    for f in ["m.py", "k.py", "lib.py", "sub/n.py"] {
        sb.write(f, &with_b);
    }
    sb.commit("add b");
    let both = format!("{a}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n");
    sb.merge(
        "side",
        &[
            ("m.py", &both),
            ("k.py", &both),
            ("lib.py", &both),
            ("sub/n.py", &both),
        ],
    );

    let before = snapshot(&sb);
    let (records, summary) = replay_ok(&sb.options());
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!(
        r.git_conflicted_files,
        files(&["k.py", "lib.py", "m.py", "sub/n.py"])
    );
    assert_eq!(
        r.yonk_conflicted_files,
        files(&["k.py", "lib.py", "sub/n.py"])
    );
    assert_eq!(r.removed_vs_human, vec![("m.py".into(), true)]);
    assert_eq!(summary.conflicts_removed, 1);
    assert_eq!(summary.conflicts_added, 0);
    assert_eq!(snapshot(&sb), before);
    assert_eq!(list_dir(&sb.tmp()), Vec::<String>::new());
}

/// A merge both git and the driver merge cleanly but to different contents is
/// reported per file, with which result matches the human one. The "Yonk"
/// here is a stand-in driver script that does git's text merge and then
/// appends a line, so the difference is deterministic.
#[cfg(unix)]
#[test]
fn files_both_merge_cleanly_but_differently_are_reported() {
    use std::os::unix::fs::PermissionsExt;
    let mut sb = Sandbox::new("cleandiff");
    let driver = sb.root.join("fake-yonk");
    // Called as: fake-yonk merge %O %A %B %P
    enospc::io_ok(
        std::fs::write(
            &driver,
            "#!/bin/sh\ngit merge-file \"$3\" \"$2\" \"$4\" || exit 1\necho '# yonk' >> \"$3\"\n",
        ),
        "writing the driver script",
    );
    enospc::io_ok(
        std::fs::set_permissions(&driver, std::fs::Permissions::from_mode(0o755)),
        "making the driver script executable",
    );

    let a = "def a():\n    return 1\n\n\ndef z():\n    return 26\n";
    sb.write("m.py", a);
    sb.write("same.py", "x = 1\n");
    sb.commit("base");
    sb.git(&["checkout", "-q", "-b", "side"]);
    sb.write("m.py", &a.replace("26", "27"));
    sb.commit("z returns 27");
    sb.git(&["checkout", "-q", "main"]);
    sb.write("m.py", &a.replace("return 1", "return 2"));
    sb.commit("a returns 2");
    // Git merges this cleanly; the human commit is git's result.
    sb.merge("side", &[]);

    let mut opts = sb.options();
    opts.yonk_bin = driver;
    let (records, summary) = replay_ok(&opts);
    assert_eq!(records.len(), 1);
    assert!(records[0].git_conflicted_files.is_empty());
    assert!(records[0].yonk_conflicted_files.is_empty());
    assert_eq!(
        records[0].clean_diffs,
        vec![CleanDiff {
            path: "m.py".into(),
            git_matches_human: true,
            yonk_matches_human: false,
        }]
    );
    assert_eq!(
        (
            summary.clean_diffs,
            summary.clean_diffs_git_matches_human,
            summary.clean_diffs_yonk_matches_human
        ),
        (1, 1, 0)
    );

    // The real Yonk merges it exactly like git: nothing to report.
    let (records, _) = replay_ok(&sb.options());
    assert!(records[0].clean_diffs.is_empty(), "{records:?}");
}

/// Lockfiles and changelogs are routed to Yonk in the replay, as `yonk setup`
/// routes them: both sides adding different `go.sum` lines (at the root and
/// nested) is a git conflict that Yonk's structured merge resolves.
#[test]
fn structured_files_are_routed_to_yonk() {
    let mut sb = Sandbox::new("structured");
    enospc::io_ok(
        std::fs::create_dir_all(sb.repo().join("sub")),
        "creating the test sandbox",
    );
    let line = |m: &str| format!("example.com/{m} v1.0.0 h1:{m}=\n");
    let base = line("a");
    sb.write("go.sum", &base);
    sb.write("sub/go.sum", &base);
    sb.write("notes.txt", "one\n");
    sb.commit("base");
    sb.git(&["checkout", "-q", "-b", "side"]);
    let with_c = format!("{base}{}", line("c"));
    sb.write("go.sum", &with_c);
    sb.write("sub/go.sum", &with_c);
    sb.write("notes.txt", "one\nthree\n");
    sb.commit("add c");
    sb.git(&["checkout", "-q", "main"]);
    let with_b = format!("{base}{}", line("b"));
    sb.write("go.sum", &with_b);
    sb.write("sub/go.sum", &with_b);
    sb.write("notes.txt", "one\ntwo\n");
    sb.commit("add b");
    let all = format!("{base}{}{}", line("b"), line("c"));
    sb.merge(
        "side",
        &[
            ("go.sum", &all),
            ("sub/go.sum", &all),
            ("notes.txt", "one\ntwo\nthree\n"),
        ],
    );

    let (records, summary) = replay_ok(&sb.options());
    assert_eq!(
        records,
        vec![MergeRecord {
            commit: sb.git(&["rev-parse", "HEAD"]),
            clean_diffs: vec![],
            git_conflicted_files: files(&["go.sum", "notes.txt", "sub/go.sum"]),
            // A text file is still merged by git's text merge.
            yonk_conflicted_files: files(&["notes.txt"]),
            yonk_matches_human: None,
            validation_rejections: Vec::new(),
            removed_vs_human: vec![("go.sum".into(), true), ("sub/go.sum".into(), true)],
            caught_break_files: vec![],
            refused_clean_files: vec![],
        }]
    );
    assert_eq!(summary.conflicts_removed, 2);
    assert_eq!(summary.removed_match_human, 2);
}

/// `--merges FILE` (bead yonk-m0fk): the listed merges, in file order.
fn merge_list(sb: &Sandbox, text: &str) -> ReplayOptions {
    let file = sb.tmp().join("merges.txt");
    enospc::io_ok(std::fs::write(&file, text), "writing the merges list");
    let mut opts = sb.options();
    opts.merges = Some(file);
    opts
}

#[test]
fn merge_list_replays_listed_merges_in_file_order() {
    let mut sb = Sandbox::new("list-order");
    let [clean, real, false_conflict] = sb.build_history();
    // Short names and refs resolve to full ids; comments and blanks are skipped.
    let text = format!(
        "# oldest first\n{}\n\n{real}  # real conflict\n",
        &false_conflict[..10]
    );
    let (records, summary) = replay_ok(&merge_list(&sb, &text));
    let commits: Vec<&str> = records.iter().map(|r| r.commit.as_str()).collect();
    assert_eq!(commits, [false_conflict.as_str(), real.as_str()]);
    assert_eq!(records[0].git_conflicted_files, files(&["m.py"]));
    assert!(records[0].yonk_conflicted_files.is_empty());
    assert_eq!(records[0].yonk_matches_human, Some(true));
    assert_eq!(summary.merges, 2);
    assert_eq!(summary.conflicts_removed, 1);
    assert!(!commits.contains(&clean.as_str()));

    // --limit keeps the first lines of the file.
    let mut opts = merge_list(&sb, &format!("{real}\n{clean}\n"));
    opts.limit = Some(1);
    let (limited, _) = replay_ok(&opts);
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].commit, real);
}

/// A squash merge has one parent; the list names the two sides, and the
/// squash commit's tree is the expected result, as in the agent-PR corpus.
#[test]
fn merge_list_replays_a_squash_merge_from_its_named_sides() {
    let mut sb = Sandbox::new("list-squash");
    let a = "def a():\n    return 1\n";
    sb.write("m.py", a);
    sb.commit("base");
    sb.git(&["checkout", "-q", "-b", "pr"]);
    sb.write("m.py", &format!("{a}\n\ndef c():\n    return 3\n"));
    sb.commit("add c");
    let pr = sb.git(&["rev-parse", "HEAD"]);
    sb.git(&["checkout", "-q", "main"]);
    sb.write("m.py", &format!("{a}\n\ndef b():\n    return 2\n"));
    sb.commit("add b");
    let target = sb.git(&["rev-parse", "HEAD"]);
    let both = format!("{a}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n");
    let _ = sb.git_out(&["merge", "-q", "--squash", "pr"]);
    sb.write("m.py", &both);
    sb.commit("add c (#1)");
    let squash = sb.git(&["rev-parse", "HEAD"]);
    // HEAD's history has no merge commit at all.
    assert!(replay_ok(&sb.options()).0.is_empty());

    let (records, summary) = replay_ok(&merge_list(&sb, &format!("{squash} {target} {pr}\n")));
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].commit, squash);
    assert_eq!(records[0].git_conflicted_files, files(&["m.py"]));
    assert!(records[0].yonk_conflicted_files.is_empty());
    assert_eq!(records[0].yonk_matches_human, Some(true));
    assert_eq!(summary.conflicts_removed, 1);

    // Bare, it is not a two-parent merge: the run fails with the line.
    let err = enospc::run_err(
        list_merges(&merge_list(&sb, &format!("\n{squash}\n"))),
        "listing merges",
    )
    .to_string();
    assert!(err.contains("merges.txt:2:"), "{err}");
    assert!(err.contains("has 1 parents, not 2"), "{err}");
}

#[test]
fn merge_list_errors_and_skips() {
    let mut sb = Sandbox::new("list-errors");
    let [clean, real, _] = sb.build_history();
    let missing = "0123456789abcdef0123456789abcdef01234567";

    // A bare name git can't resolve fails the run, naming the line.
    let err = enospc::run_err(
        list_merges(&merge_list(&sb, &format!("{clean}\n{missing}\n"))),
        "listing merges",
    )
    .to_string();
    assert!(err.contains("merges.txt:2: no commit"), "{err}");

    // The same merge twice is a mistake in the list.
    let err = enospc::run_err(
        list_merges(&merge_list(&sb, &format!("{real}\n{}\n", &real[..12]))),
        "listing merges",
    )
    .to_string();
    assert!(err.contains("already listed on line 1"), "{err}");

    // A malformed line too.
    let err = enospc::run_err(list_merges(&merge_list(&sb, "a b\n")), "listing merges").to_string();
    assert!(err.contains("merges.txt:1: expected"), "{err}");

    // A missing file.
    let mut opts = sb.options();
    opts.merges = Some(sb.tmp().join("nope.txt"));
    enospc::run_err(list_merges(&opts), "listing merges");

    // Named sides that are not in the repo (an unfetched PR head): that
    // merge is skipped, the others still run. The callbacks' messages are
    // classified first, so a full disk cannot pass for the expected skip.
    let parents = sb.git(&["rev-list", "--parents", "-n", "1", &real]);
    let p: Vec<&str> = parents.split_whitespace().collect();
    let opts = merge_list(&sb, &format!("{real} {} {missing}\n{clean}\n", p[1]));
    let mut errors = Vec::new();
    let (records, summary) = enospc::run_ok(
        replay(&opts, |c, e| errors.push(format!("{c}: {e:#}"))),
        "replaying merges",
    );
    enospc::check_texts(&errors, "replaying merges");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with(&real), "{errors:?}");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].commit, clean);
    assert_eq!(summary.skipped, 1);
}

#[test]
fn merge_list_from_the_cli() {
    let mut sb = Sandbox::new("list-cli");
    let [_, real, false_conflict] = sb.build_history();
    let file = sb.tmp().join("list.txt");
    enospc::io_ok(
        std::fs::write(&file, format!("{false_conflict}\n{real}\n")),
        "writing the merges list",
    );
    let file = file.to_str().unwrap();

    let out = sb.yonk_bench(&["--json", "--merges", file]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["summary"]["merges"], 2, "{doc}");
    assert_eq!(doc["summary"]["conflicts_removed"], 1, "{doc}");

    let out = sb.yonk_bench(&["--merges", file, "--limit", "1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("Yonk would have removed 1 of 1 merge conflicts")
            && stdout.contains("\n1 merges replayed"),
        "{stdout}"
    );

    // --since filters HEAD's history; it means nothing for a list.
    let out = sb.yonk_bench(&["--merges", file, "--since", "@0"]);
    assert!(!out.status.success());

    // A bad list is an error, not a panic.
    enospc::io_ok(
        std::fs::write(sb.tmp().join("bad.txt"), "--all\n"),
        "writing the merges list",
    );
    let out = sb.yonk_bench(&["--merges", sb.tmp().join("bad.txt").to_str().unwrap()]);
    assert!(!out.status.success());
    assert_ne!(out.status.code(), Some(101), "panicked");
    assert!(String::from_utf8_lossy(&out.stderr).contains("bad.txt:1:"));
}
