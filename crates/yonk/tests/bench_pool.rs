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
//! [`enospc`]. Every assertion still runs once the disk is ruled out.

#[path = "../src/test_support.rs"]
mod test_support;
#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{snapshot_exe, YonkSnapshot};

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

/// Bead yonk-eiqw: tell "the disk is full" apart from a real failure.
///
/// Each check panics with a message that starts with [`enospc::PREFIX`] when
/// the error (an I/O error, an anyhow chain, or a child's stderr) says no
/// space is left on the device, and otherwise does nothing, so the real
/// assertion that follows still decides the test. Nothing is skipped: a full
/// disk still fails the run, just with a cause a person can act on.
mod enospc {
    use std::fmt::Display;

    /// The start of every environment-error panic.
    pub const PREFIX: &str = "environment error (not a yonk bug): no space left on device";

    /// `ENOSPC` on Linux and macOS. (`ErrorKind::StorageFull` needs Rust
    /// 1.83; the workspace's MSRV is 1.80.)
    const ENOSPC: i32 = 28;

    /// Whether `text` (a child's stderr, a formatted error) reports ENOSPC.
    pub fn in_text(text: &str) -> bool {
        text.contains("No space left on device") || text.contains("ENOSPC")
    }

    pub fn io(e: &std::io::Error) -> bool {
        e.raw_os_error() == Some(ENOSPC) || in_text(&e.to_string())
    }

    pub fn anyhow(e: &anyhow::Error) -> bool {
        e.chain()
            .any(|c| c.downcast_ref::<std::io::Error>().is_some_and(io))
            || in_text(&format!("{e:#}"))
    }

    #[track_caller]
    pub fn fail(what: &str, detail: &dyn Display) -> ! {
        panic!(
            "{PREFIX} while {what} (temp dir {}); free some disk space and re-run.\n{detail}",
            std::env::temp_dir().display()
        )
    }

    /// `r`'s value; panics with the environment error on ENOSPC, and with
    /// the plain error otherwise.
    #[track_caller]
    pub fn io_ok<T>(r: std::io::Result<T>, what: &str) -> T {
        match r {
            Ok(v) => v,
            Err(e) if io(&e) => fail(what, &e),
            Err(e) => panic!("{what}: {e}"),
        }
    }

    /// Like [`io_ok`], for a whole-run error from the pool.
    #[track_caller]
    pub fn run_ok<T>(r: anyhow::Result<T>, what: &str) -> T {
        match r {
            Ok(v) => v,
            Err(e) if anyhow(&e) => fail(what, &format!("{e:#}")),
            Err(e) => panic!("{what}: {e:#}"),
        }
    }

    /// Panics with the environment error if any message reports ENOSPC.
    #[track_caller]
    pub fn check_texts<S: AsRef<str>>(texts: &[S], what: &str) {
        if let Some(t) = texts.iter().find(|t| in_text(t.as_ref())) {
            fail(what, &t.as_ref());
        }
    }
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
        let out = enospc::io_ok(c.output(), "running git");
        enospc::check_texts(
            &[String::from_utf8_lossy(&out.stderr)],
            &format!("running git {args:?}"),
        );
        out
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
    // And both agree with the sequential engine.
    let (records, summary) = enospc::run_ok(replay(&opts, |_, _| {}), "replaying serially");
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
        let out = enospc::io_ok(c.output(), "running yonk bench");
        let stderr = String::from_utf8_lossy(&out.stderr);
        enospc::check_texts(&[&stderr], "running yonk bench");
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
    // --jobs 0 is a usage error, not a hang.
    let mut c = sb.yonk.command();
    c.current_dir(sb.repo()).args(["bench", "--jobs", "0"]);
    sb.env(&mut c);
    assert_eq!(c.output().unwrap().status.code(), Some(2));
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
    c.current_dir(sb.repo()).args(["bench", "--jobs", "2"]);
    sb.env(&mut c);
    let mut child = c.spawn().unwrap();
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
    let killed = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130));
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
        let out = Command::new("sh")
            .arg("-c")
            .arg(
                r#"printf '#!/bin/sh\necho %s\n' "$1" > "$2" && chmod 755 "$2" && mv -f "$2" "$3""#,
            )
            .arg("sh")
            .arg(text)
            .arg(&tmp)
            .arg(p)
            .output()
            .unwrap();
        assert!(out.status.success(), "write {}: {out:?}", p.display());
    };
    let src = sb.root.join("bin").join("built");
    let snap = sb.root.join("bin").join("snap");
    write_exe(&src, "old");
    snapshot_exe(&src, &snap);
    // What cargo does when it relinks: remove, then put a new file there.
    std::fs::remove_file(&src).unwrap();
    assert_eq!(
        Command::new(&snap).output().unwrap().stdout,
        b"old\n",
        "the snapshot must outlive its source"
    );
    write_exe(&src, "new");
    let out = Command::new(&snap).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"old\n");
    // And the sandbox's own yonk is such a snapshot, not cargo's file.
    assert!(sb.yonk.path().starts_with(&sb.root));
    assert_eq!(sb.options().yonk_bin, sb.yonk.path());
    let v = sb.yonk.command().arg("--version").output().unwrap();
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
}

/// Each check names the environment, the step, and the original error.
#[test]
fn enospc_failures_say_environment_error() {
    let msg = |f: fn()| -> String {
        let p = std::panic::catch_unwind(f).expect_err("must panic");
        p.downcast_ref::<String>().cloned().unwrap_or_default()
    };
    let cases: [(fn(), &str); 3] = [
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
}
