//! `yonk bench --jobs`: parallel replay on synthetic temp git repos (no
//! network). Same records as a serial run, no temp worktree left behind after
//! a run with failing merges, and Ctrl-C exits 130 with everything cleaned up.
//!
//! Every sandbox runs a private snapshot of the yonk binary (see
//! `tests/support/yonk_snapshot.rs`), never cargo's `target/debug/yonk` itself: another
//! `cargo build` or `cargo test` relinking that file mid-test (a target dir
//! shared by parallel worktrees, as on the swarm machine) made some merge
//! driver runs fail to exec. Git counts a failed driver as a conflict, so
//! the serial and parallel runs disagreed (bead yonk-6qk9).
//!
//! A full disk (ENOSPC) is reported as an environment error, not as a
//! mismatch in records or a bare `unwrap` (bead yonk-eiqw): these tests make
//! many temp worktrees, and on a tight swarm disk a failed `git worktree add`
//! used to surface as "errors is not empty" or as different records. See
//! [`enospc`] (now `tests/support/enospc.rs`, shared with the other bench
//! tests through `yonk_snapshot`, bead yonk-6tbj). Every assertion still
//! runs once the disk is ruled out.

#[path = "../src/test_support.rs"]
mod test_support;
#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, snapshot_exe, YonkSnapshot};

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::AtomicBool;

use pool::*;
use replay::*;

// The `yonk` crate is a binary, not a library: compile the pool and the
// modules it uses here.
#[allow(dead_code)]
#[path = "../src/bench/attrs.rs"]
mod attrs;
#[allow(dead_code)]
#[path = "../src/bench/checked.rs"]
mod checked;
/// `checked.rs` reaches it as `crate::gitread`.
#[allow(dead_code)]
#[path = "../src/gitread.rs"]
mod gitread;
#[allow(dead_code)]
#[path = "../src/bench/kinds.rs"]
mod kinds;
#[allow(dead_code)]
#[path = "../src/bench/pool.rs"]
mod pool;
#[allow(dead_code)]
#[path = "../src/bench/replay.rs"]
mod replay;

/// `--merges FILE` (`replay.rs` reaches it as `super::merge_list`).
#[allow(dead_code)]
#[path = "../src/bench/merge_list.rs"]
mod merge_list;
#[allow(dead_code)]
#[path = "../src/bench/report.rs"]
mod report;

/// `report.rs`'s unit tests name `crate::bench::replay`.
mod bench {
    pub(crate) use super::replay;
}

struct Sandbox {
    root: PathBuf,
    date: u64,
    /// This sandbox's snapshot of the yonk binary under test.
    yonk: YonkSnapshot,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-bench-pool-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "tmp", "repo", "bin"] {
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
        enospc::output_ok(c.output(), &format!("running git {args:?}"))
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

    /// `n` rounds of three merges each: a false conflict Yonk resolves (both
    /// sides append a function), a real conflict, and a clean merge.
    fn build_history(&mut self, n: usize) {
        self.write("base.txt", "base\n");
        self.commit("base");
        for k in 0..n {
            let a = format!("def a{k}():\n    return {k}\n");
            self.write(&format!("m{k}.py"), &a);
            self.write(&format!("r{k}.py"), "def f():\n    return 1\n");
            self.commit(&format!("round {k}"));

            // False conflict.
            self.git(&["checkout", "-q", "-b", &format!("c{k}")]);
            self.write(
                &format!("m{k}.py"),
                &format!("{a}\n\ndef c():\n    return 3\n"),
            );
            self.commit("add c");
            self.git(&["checkout", "-q", "main"]);
            self.write(
                &format!("m{k}.py"),
                &format!("{a}\n\ndef b():\n    return 2\n"),
            );
            self.commit("add b");
            let both = format!("{a}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n");
            self.merge_resolving(&format!("c{k}"), &format!("m{k}.py"), &both);

            // Real conflict.
            self.git(&["checkout", "-q", "-b", &format!("r{k}")]);
            self.write(&format!("r{k}.py"), "def f():\n    return 3\n");
            self.commit("f returns 3");
            self.git(&["checkout", "-q", "main"]);
            self.write(&format!("r{k}.py"), "def f():\n    return 2\n");
            self.commit("f returns 2");
            self.merge_resolving(
                &format!("r{k}"),
                &format!("r{k}.py"),
                "def f():\n    return 5\n",
            );

            // Clean merge.
            self.git(&["checkout", "-q", "-b", &format!("d{k}")]);
            self.write(&format!("d{k}.txt"), "doc\n");
            self.commit("doc");
            self.git(&["checkout", "-q", "main"]);
            self.write("base.txt", &format!("base {k}\n"));
            self.commit("base");
            self.date += 60;
            self.git(&["merge", "-q", "--no-ff", "--no-edit", &format!("d{k}")]);
        }
    }

    fn merge_resolving(&mut self, branch: &str, file: &str, text: &str) {
        self.date += 60;
        let out = self.git_out(&["merge", "-q", "--no-ff", "--no-edit", branch]);
        assert!(
            !out.status.success(),
            "expected git to conflict on {branch}"
        );
        self.write(file, text);
        self.commit(&format!("merge {branch}"));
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

    fn worktrees(&self) -> String {
        self.git(&["worktree", "list", "--porcelain"])
    }

    fn tmp_entries(&self) -> Vec<String> {
        std::fs::read_dir(self.tmp())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn done(o: Outcome) -> (Vec<MergeRecord>, BenchSummary) {
    match o {
        Outcome::Done(r, s) => (r, s),
        Outcome::Cancelled => panic!("unexpectedly cancelled"),
    }
}

#[test]
fn jobs_4_gives_the_same_records_as_jobs_1() {
    let mut sb = Sandbox::new("same");
    sb.build_history(4);
    let opts = sb.options();
    let cancel = AtomicBool::new(false);
    let mut errors = Vec::new();
    let serial = done(enospc::run_ok(
        replay_parallel(
            &opts,
            1,
            &cancel,
            |c, e| errors.push(format!("{c}: {e:#}")),
            &mut |_| {},
        ),
        "replaying with --jobs 1",
    ));
    let parallel = done(enospc::run_ok(
        replay_parallel(
            &opts,
            4,
            &cancel,
            |c, e| errors.push(format!("{c}: {e:#}")),
            &mut |_| {},
        ),
        "replaying with --jobs 4",
    ));
    enospc::check_texts(&errors, "replaying merges");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(serial.0.len(), 12);
    assert_eq!(parallel, serial);
    // And both agree with the sequential engine. Its per-merge diagnostics
    // are classified before the records too; a full disk is not a mismatch.
    let mut sequential_errors = Vec::new();
    let (records, summary) = enospc::run_ok(
        replay(&opts, |c, e| sequential_errors.push(format!("{c}: {e:#}"))),
        "replaying serially",
    );
    enospc::check_texts(&sequential_errors, "replaying serially");
    assert!(sequential_errors.is_empty(), "{sequential_errors:?}");
    assert_eq!((records, summary), serial);
    assert_eq!(serial.1.conflicts_removed, 4);
    assert_eq!(serial.1.git_conflicts, 8);

    // The CLI flag: same one-line summary with --jobs 1 and --jobs 4.
    let run = |jobs: &str, extra: &[&str]| {
        let mut c = sb.yonk.command();
        c.current_dir(sb.repo())
            .args(["bench", "--jobs", jobs])
            .args(extra);
        sb.env(&mut c);
        let out = enospc::output_ok(c.output(), "running yonk bench");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let one = run("1", &[]);
    assert_eq!(run("4", &[]), one);
    // The inspectors (--why, hunks, checks) see every merge with --jobs too.
    let json = run("1", &["--json", "--why"]);
    assert_eq!(run("4", &["--json", "--why"]), json);
    assert!(json.contains("\"why\""), "{json}");
    assert!(
        one.starts_with("Yonk would have removed 4 of 8 merge conflicts"),
        "{one}"
    );
    // --jobs 0 is a usage error, not a hang. (The check runs after the
    // disk is ruled out, so a full disk cannot pass for the usage error.)
    let mut c = sb.yonk.command();
    c.current_dir(sb.repo()).args(["bench", "--jobs", "0"]);
    sb.env(&mut c);
    let out = enospc::output_ok(c.output(), "running yonk bench");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn no_temp_worktree_left_after_a_run_that_errors_part_way() {
    let mut sb = Sandbox::new("errors");
    sb.build_history(2);
    let worktrees_before = sb.worktrees();
    let opts = sb.options();
    let mut merges = enospc::run_ok(list_merges(&opts), "listing merges");
    // Unmergeable "merges" in the middle: the temp worktree is created (the
    // first parent is real), then the merge itself fails.
    let bogus = MergeCommit {
        commit: "bogus".into(),
        parent1: merges[0].parent1.clone(),
        parent2: "0123456789012345678901234567890123456789".into(),
    };
    merges.insert(2, bogus.clone());
    merges.insert(4, bogus);
    let cancel = AtomicBool::new(false);
    for jobs in [1, 3] {
        let mut errors = Vec::new();
        let mut messages = Vec::new();
        let (records, summary) = done(enospc::run_ok(
            replay_merges(&opts, &merges, jobs, &cancel, |c, e| {
                errors.push(c.to_owned());
                messages.push(format!("{c}: {e:#}"));
            }),
            "replaying merges",
        ));
        enospc::check_texts(&messages, "replaying merges");
        assert_eq!(errors, ["bogus", "bogus"], "jobs={jobs}: {messages:#?}");
        assert_eq!(records.len(), 6);
        assert_eq!(summary.skipped, 2);
        assert_eq!(sb.worktrees(), worktrees_before, "jobs={jobs}");
        assert_eq!(sb.tmp_entries(), Vec::<String>::new(), "jobs={jobs}");
    }
}

#[test]
fn cancel_flag_stops_the_run_and_cleans_up() {
    let mut sb = Sandbox::new("cancel");
    sb.build_history(1);
    let before = sb.worktrees();
    let cancel = AtomicBool::new(true);
    let out = enospc::run_ok(
        replay_parallel(&sb.options(), 2, &cancel, |_, _| {}, &mut |_| {}),
        "replaying merges",
    );
    assert!(matches!(out, Outcome::Cancelled));
    assert_eq!(sb.worktrees(), before);
    assert_eq!(sb.tmp_entries(), Vec::<String>::new());
}

/// Real Ctrl-C: SIGINT to `yonk bench` while merges are being replayed.
#[cfg(unix)]
#[test]
fn ctrl_c_exits_130_and_removes_every_temp_worktree() {
    let mut sb = Sandbox::new("sigint");
    sb.build_history(15);
    let before = sb.worktrees();
    let mut c = sb.yonk.command();
    c.current_dir(sb.repo())
        .args(["bench", "--jobs", "2"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    sb.env(&mut c);
    let child = enospc::io_ok(c.spawn(), "starting yonk bench");
    // Wait until a temp worktree exists, so the signal lands mid-run.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let busy = sb.tmp_entries().iter().any(|e| {
            std::fs::read_dir(sb.tmp().join(e))
                .map(|d| {
                    d.flatten()
                        .any(|f| f.file_name().to_string_lossy().starts_with("wt-"))
                })
                .unwrap_or(false)
        });
        if busy || std::time::Instant::now() > deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // SIGINT to the yonk bench child. (rustix's own Result type: signalling
    // cannot fail from a full disk, so it stays a plain unwrap.)
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&child),
        rustix::process::Signal::INT,
    )
    .unwrap();
    let out = enospc::output_ok(child.wait_with_output(), "waiting for yonk bench");
    assert_eq!(out.status.code(), Some(130));
    assert_eq!(sb.worktrees(), before);
    assert_eq!(sb.tmp_entries(), Vec::<String>::new());
}

/// Stress for the `--jobs` worktree race (helm: "failed to read
/// .git/worktrees/wt-86/commondir"): many short jobs on many threads create
/// and remove temp worktrees in the same repo at once. No merge may be
/// skipped, the records must match a serial run, and nothing may be left
/// behind.
#[test]
fn many_jobs_adding_and_removing_worktrees_never_race() {
    let mut sb = Sandbox::new("stress");
    sb.build_history(4);
    let before = sb.worktrees();
    let opts = sb.options();
    let once = enospc::run_ok(list_merges(&opts), "listing merges");
    // The same merges several times over: more worktree churn per run.
    let merges: Vec<MergeCommit> = (0..8).flat_map(|_| once.iter().cloned()).collect();
    let cancel = AtomicBool::new(false);
    let mut serial_errors = Vec::new();
    let (serial, _) = done(enospc::run_ok(
        replay_merges(&opts, &once, 1, &cancel, |c, e| {
            serial_errors.push(format!("{c}: {e:#}"))
        }),
        "replaying merges serially",
    ));
    enospc::check_texts(&serial_errors, "replaying merges serially");
    for round in 0..3 {
        let mut errors = Vec::new();
        let (records, summary) = done(enospc::run_ok(
            replay_merges(&opts, &merges, 16, &cancel, |c, e| {
                errors.push(format!("{c}: {e:#}"))
            }),
            "replaying merges with 16 jobs",
        ));
        enospc::check_texts(&errors, &format!("replaying merges (round {round})"));
        assert!(errors.is_empty(), "round {round}: {errors:#?}");
        assert_eq!(summary.skipped, 0);
        let want: Vec<MergeRecord> = (0..8).flat_map(|_| serial.iter().cloned()).collect();
        assert_eq!(records, want, "round {round}");
        assert_eq!(sb.worktrees(), before, "round {round}");
        assert_eq!(sb.tmp_entries(), Vec::<String>::new(), "round {round}");
    }
}

/// The flake behind bead yonk-6qk9: the binary a sandbox runs must not
/// change when cargo replaces the built one mid-test. A snapshot keeps the
/// old program, runs, and is never busy (ETXTBSY), even after the source is
/// removed and rewritten in place of it.
#[cfg(unix)]
#[test]
fn snapshot_survives_the_built_binary_being_replaced() {
    let sb = Sandbox::new("snapshot");
    // Write each script from a short-lived `sh`, to a temp name renamed into
    // place, never with `std::fs::write` here: a writable fd held by this
    // multi-threaded test process leaks into any child a sibling test forks
    // meanwhile (until that child's exec), and running the file, or the
    // snapshot hard-linked to it, then fails with ETXTBSY (bead yonk-zmny).
    let write_exe = |p: &Path, text: &str| {
        let tmp = p.with_extension("tmp");
        let out = enospc::output_ok(
            Command::new("sh")
                .arg("-c")
                .arg(
                    r#"printf '#!/bin/sh\necho %s\n' "$1" > "$2" && chmod 755 "$2" && mv -f "$2" "$3""#,
                )
                .arg("sh")
                .arg(text)
                .arg(&tmp)
                .arg(p)
                .output(),
            "writing a test executable",
        );
        assert!(out.status.success(), "write {}: {out:?}", p.display());
    };
    let src = sb.root.join("bin").join("built");
    let snap = sb.root.join("bin").join("snap");
    write_exe(&src, "old");
    snapshot_exe(&src, &snap);
    // What cargo does when it relinks: remove, then put a new file there.
    std::fs::remove_file(&src).unwrap();
    let out = enospc::output_ok(Command::new(&snap).output(), "running the snapshot");
    assert_eq!(out.stdout, b"old\n", "the snapshot must outlive its source");
    write_exe(&src, "new");
    let out = enospc::output_ok(Command::new(&snap).output(), "running the snapshot");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"old\n");
    // And the sandbox's own yonk is such a snapshot, not cargo's file.
    assert!(sb.yonk.path().starts_with(&sb.root));
    assert_eq!(sb.options().yonk_bin, sb.yonk.path());
    let v = enospc::output_ok(
        sb.yonk.command().arg("--version").output(),
        "running the snapshot",
    );
    assert!(v.status.success(), "{v:?}");
}

/// Bead yonk-ofn4: the bench tests that run yonk (as git's merge driver or
/// as the CLI) run a snapshot from `support/yonk_snapshot.rs`, never cargo's
/// binary directly, so a relink mid-test cannot flake them.
#[test]
fn bench_tests_run_a_snapshot_not_cargos_binary() {
    let dir = test_support::manifest_dir().join("tests");
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bench = name.starts_with("bench_") || name == "same_entity_fixtures.rs";
        if !bench || !name.ends_with(".rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains(concat!("env!(\"CARGO_BIN_EXE_", "yonk\")")),
            "{name} runs cargo's yonk directly; use support/yonk_snapshot.rs"
        );
        checked += 1;
    }
    assert!(checked >= 9, "found only {checked} bench test files");
}

/// Bead yonk-eiqw: ENOSPC is recognised in every form the pool tests see it
/// (an I/O error, an anyhow chain from the pool, git's stderr), and nothing
/// else is: a real failure must keep its own message.
#[test]
fn enospc_is_recognised_and_nothing_else_is() {
    use std::io::{Error, ErrorKind};
    let full = || Error::from_raw_os_error(28);
    assert!(enospc::io(&full()));
    assert!(enospc::io(&Error::other("write: No space left on device")));
    assert!(!enospc::io(&Error::new(ErrorKind::NotFound, "gone")));
    assert!(!enospc::io(&Error::from_raw_os_error(13)));

    let wrapped = anyhow::Error::from(full()).context("creating the scratch dir");
    assert!(enospc::anyhow(&wrapped));
    let git = anyhow::anyhow!(
        "git worktree add failed: fatal: could not create work tree dir 'wt-3': No space left on device"
    )
    .context("merge abc123");
    assert!(enospc::anyhow(&git));
    assert!(!enospc::anyhow(
        &anyhow::anyhow!("fatal: bad object 0123").context("merge bogus")
    ));

    for (text, want) in [
        (
            "error: unable to write file m0.py: No space left on device",
            true,
        ),
        ("fatal: write error: ENOSPC", true),
        ("fatal: bad object 0123456789", false),
        ("CONFLICT (content): Merge conflict in r0.py", false),
        ("", false),
    ] {
        assert_eq!(enospc::in_text(text), want, "{text:?}");
    }
    // Messages without ENOSPC pass through to the real assertion.
    enospc::check_texts(&["bogus: fatal: bad object"], "replaying merges");
    enospc::check_texts::<&str>(&[], "replaying merges");
    assert_eq!(enospc::io_ok(Ok::<_, Error>(7), "x"), 7);
    assert_eq!(enospc::run_ok(Ok(7), "x"), 7);
    // An expected failure is only accepted once the disk is ruled out:
    // `run_err` hands the ordinary error back for the test to read, and
    // panics with the environment error on ENOSPC.
    let err = enospc::run_err(
        Err::<Vec<u8>, _>(anyhow::anyhow!("fatal: bad object 0123")),
        "listing merges",
    );
    assert!(err.to_string().contains("bad object"), "{err}");
}

/// Each check names the environment, the step, and the original error.
#[test]
fn enospc_failures_say_environment_error() {
    let msg = |f: fn()| -> String {
        let p = std::panic::catch_unwind(f).expect_err("must panic");
        p.downcast_ref::<String>().cloned().unwrap_or_default()
    };
    let cases: [(fn(), &str); 5] = [
        (
            || {
                enospc::io_ok(
                    Err::<(), _>(std::io::Error::from_raw_os_error(28)),
                    "writing",
                )
            },
            "while writing",
        ),
        (
            || {
                enospc::run_ok(
                    Err::<(), _>(anyhow::Error::from(std::io::Error::from_raw_os_error(28))),
                    "replaying",
                )
            },
            "while replaying",
        ),
        (
            || enospc::check_texts(&["c1: x", "c2: No space left on device"], "merging"),
            "c2: No space left on device",
        ),
        // The replay callbacks format an anyhow chain; that text is
        // classified too, so a full disk never reaches the records.
        (
            || {
                let e = anyhow::Error::from(std::io::Error::from_raw_os_error(28))
                    .context("git worktree add failed");
                enospc::check_texts(&[format!("c1: {e:#}")], "replaying merges")
            },
            "c1: git worktree add failed",
        ),
        // And an expected failure is refused when it is the disk.
        (
            || {
                enospc::run_err(
                    Err::<(), _>(anyhow::Error::from(std::io::Error::from_raw_os_error(28))),
                    "listing merges",
                );
            },
            "while listing merges",
        ),
    ];
    for (f, want) in cases {
        let m = msg(f);
        assert!(m.starts_with(enospc::PREFIX), "{m}");
        assert!(m.contains(want), "{m}");
    }
    // A different error is not dressed up as an environment error.
    let m = msg(|| {
        enospc::io_ok(
            Err::<(), _>(std::io::Error::from_raw_os_error(13)),
            "writing",
        )
    });
    assert!(!m.starts_with(enospc::PREFIX), "{m}");
    assert!(m.starts_with("writing: "), "{m}");
    // An expected failure that is not the disk is handed back for the test
    // to read, not panicked away.
    let m = enospc::run_err(
        Err::<(), _>(anyhow::anyhow!("merges.txt:2: no commit 0123")),
        "listing merges",
    )
    .to_string();
    assert!(!m.starts_with(enospc::PREFIX), "{m}");
    assert!(m.contains("no commit"), "{m}");
}

/// Bead yonk-6tbj: a snapshot's own failure is classified like every
/// other environment error. The classification is a pure function of the
/// hard link's error and what `cp` then did, so the disk being full is
/// checked here by injection, not by filling one.
#[test]
fn snapshot_failures_are_classified_for_injection() {
    use std::io::Error;
    use yonk_snapshot::{classify, Cp};
    let full = || Error::from_raw_os_error(28);
    let denied = || Error::from_raw_os_error(13);

    // The link says the disk is full.
    let f = classify(full(), Cp::Failed("cp: exit 1".into()));
    assert!(f.full, "{f:?}");
    // So does `cp`'s stderr...
    let f = classify(
        denied(),
        Cp::Failed("cp: cannot create regular file 'yonk': No space left on device".into()),
    );
    assert!(f.full, "{f:?}");
    // ... and a spawn error (the fork itself failed).
    let f = classify(denied(), Cp::NotRun(full()));
    assert!(f.full, "{f:?}");

    // An ordinary failure (permissions, say) is not dressed up, and the
    // panic keeps both original messages.
    let f = classify(
        denied(),
        Cp::Failed("cp: cannot create regular file 'yonk': Permission denied".into()),
    );
    assert!(!f.full, "{f:?}");
    assert_eq!(
        f.detail,
        "hard link: Permission denied (os error 13); \
         cp: cp: cannot create regular file 'yonk': Permission denied",
        "{f:?}"
    );
}

/// The same classification drives the end of the retries: the disk being
/// full is an environment error naming the source, the destination and the
/// original failures; an ordinary failure keeps the snapshot's own panic;
/// a success at any point still ends the retries.
#[test]
fn snapshot_retry_outcome_is_classified() {
    use yonk_snapshot::{finish, Attempt, Failure};
    fn msg(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
        let p = std::panic::catch_unwind(f).expect_err("must panic");
        p.downcast_ref::<String>().cloned().unwrap_or_default()
    }
    let src = Path::new("/tmp/yonk-src/built");
    let dst = Path::new("/tmp/yonk-src/snap");
    let failure = |full: bool, detail: &str| Failure {
        detail: detail.into(),
        full,
    };
    let ordinary = || {
        failure(
            false,
            "hard link: No such file or directory (os error 2); cp: cp: exit 1",
        )
    };

    // A success at any point ends the retries, however they failed before.
    finish(
        src,
        dst,
        vec![
            Attempt::Failed(ordinary()),
            Attempt::Failed(ordinary()),
            Attempt::Done,
        ],
    );

    // Retries exhausted with the disk full: the environment error.
    let m = msg(|| {
        finish(
            src,
            dst,
            vec![Attempt::Failed(failure(
                true,
                "hard link: No space left on device (os error 28); cp: cp: exit 28",
            ))],
        )
    });
    assert!(m.starts_with(enospc::PREFIX), "{m}");
    assert!(
        m.contains("while snapshotting /tmp/yonk-src/built to /tmp/yonk-src/snap"),
        "{m}"
    );
    assert!(
        m.contains("hard link: No space left on device (os error 28); cp: cp: exit 28"),
        "{m}"
    );

    // An ordinary failure keeps the snapshot's own panic.
    let m = msg(|| finish(src, dst, vec![Attempt::Failed(ordinary())]));
    assert!(!m.starts_with(enospc::PREFIX), "{m}");
    assert!(
        m.starts_with("snapshot /tmp/yonk-src/built to /tmp/yonk-src/snap: hard link:"),
        "{m}"
    );
}

/// The real attempt, on a real disk that has space: a hard link when one
/// can be made, `cp` when one cannot, and both failures reported when
/// neither works, without inventing ENOSPC.
#[cfg(unix)]
#[test]
fn snapshot_attempt_links_else_copies_else_reports() {
    use yonk_snapshot::{try_once, Attempt};
    let dir = enospc::io_ok(
        test_support::TempDir::try_new("snap-attempt"),
        "creating a scratch dir",
    );
    let src = dir.join("src");
    enospc::io_ok(std::fs::write(&src, b"#!/bin/sh\n"), "writing a test file");
    assert!(matches!(try_once(&src, &dir.join("linked")), Attempt::Done));
    assert!(dir.join("linked").exists());

    // A hard link to a directory cannot be made; `cp` then copies into it.
    let dstdir = dir.join("d");
    enospc::io_ok(std::fs::create_dir(&dstdir), "creating a scratch dir");
    assert!(matches!(try_once(&src, &dstdir), Attempt::Done));
    assert!(dstdir.join("src").exists());

    // Both failing reports the two errors, without inventing ENOSPC.
    match try_once(&dir.join("no-such-file"), &dir.join("dst")) {
        Attempt::Done => panic!("the source is missing"),
        Attempt::Failed(f) => {
            assert!(!f.full, "{}", f.detail);
            assert!(f.detail.contains("hard link: No such file"), "{}", f.detail);
            assert!(f.detail.contains("cp:"), "{}", f.detail);
        }
    }
}

/// `output_ok` reads a child's stderr whatever its exit status: a full disk
/// is an environment error even on a "successful" run or a run the test
/// expects to fail; an ordinary conflict is the caller's to judge.
#[cfg(unix)]
#[test]
fn output_ok_classifies_child_stderr() {
    fn msg(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
        let p = std::panic::catch_unwind(f).expect_err("must panic");
        p.downcast_ref::<String>().cloned().unwrap_or_default()
    }
    let sh = |script: &str| Command::new("sh").arg("-c").arg(script).output();

    // ENOSPC on a successful exit is still the error.
    let m = msg(|| {
        enospc::output_ok(
            sh("echo 'cp: write: No space left on device' >&2"),
            "copying the fixture",
        );
    });
    assert!(m.starts_with(enospc::PREFIX), "{m}");
    assert!(m.contains("while copying the fixture"), "{m}");
    assert!(m.contains("cp: write: No space left on device"), "{m}");

    // And on an expected failure it must not pass for the real cause.
    let m = msg(|| {
        enospc::output_ok(
            sh("echo 'fatal: write error: ENOSPC' >&2; exit 2"),
            "running yonk bench",
        );
    });
    assert!(m.starts_with(enospc::PREFIX), "{m}");

    // An ordinary conflict is returned untouched for the caller to read.
    let out = enospc::output_ok(
        sh("echo 'CONFLICT (content): Merge conflict in r0.py' >&2; exit 1"),
        "running git",
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("CONFLICT (content)"),
        "{out:?}"
    );

    // A child that never ran is a plain error, not the environment's.
    let m = msg(|| {
        enospc::output_ok(
            Command::new("yonk-no-such-command-xyz").output(),
            "running the driver",
        );
    });
    assert!(!m.starts_with(enospc::PREFIX), "{m}");
    assert!(m.starts_with("running the driver: "), "{m}");
}
