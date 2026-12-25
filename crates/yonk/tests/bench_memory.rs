//! `yonk bench` memory (bead yonk-ccmsd.12): with very wide merges and
//! `--jobs 4`, the source text the merges load at once stays within the
//! byte budget, and the budget never changes a result. The bound is counted
//! by the replay's gate (`replay::ByteGate`), not read from process memory.
//!
//! Synthetic temp git repos, no network; a private snapshot of the yonk
//! binary, as in `tests/bench_pool.rs`.

#[path = "../src/test_support.rs"]
mod test_support;
#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, YonkSnapshot};

use std::path::PathBuf;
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
            std::env::temp_dir().join(format!("yonk-bench-memory-{name}-{}", std::process::id()));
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

    /// `n` merges, each with [`WIDE`] files changed (half on each side), a
    /// false conflict Yonk removes (`app.py`), and a clean git merge that
    /// calls a deleted function (`brk.py`), which Yonk catches. So both
    /// steps that load every changed file run. Returns each merge's weight:
    /// base + ours + theirs + the larger side, over every changed file.
    fn build_wide(&mut self, n: usize) -> Vec<u64> {
        let pad: String = (0..12).map(|i| format!("X{i} = {i}\n")).collect();
        let gone = format!("def gone():\n    return 1\n\n\n{pad}");
        let a = "def a():\n    return 1\n";
        let def = |f: &str| format!("\n\ndef {f}():\n    return 2\n");
        let mut weights = Vec::new();
        for k in 0..n {
            // Name -> base, ours, theirs.
            let mut files: Vec<(String, [String; 3])> = (0..WIDE)
                .map(|i| {
                    let base = format!("def f{k}_{i}():\n    return {i}\n");
                    let edit = format!("{base}\n\ndef g{k}_{i}():\n    return {i}\n");
                    let three = if i % 2 == 0 {
                        [base.clone(), edit, base]
                    } else {
                        [base.clone(), base, edit]
                    };
                    (format!("m{k}_{i}.py"), three)
                })
                .collect();
            files.push((
                format!("app{k}.py"),
                [
                    a.to_owned(),
                    a.to_owned() + &def("b"),
                    a.to_owned() + &def("c"),
                ],
            ));
            let calls = format!("{gone}\n\ndef user():\n    return gone()\n");
            files.push((format!("brk{k}.py"), [gone.clone(), pad.clone(), calls]));

            let put = |sb: &Sandbox, v: usize| {
                for (name, three) in &files {
                    sb.write(name, &three[v]);
                }
            };
            put(self, 0);
            self.commit("base");
            self.git(&["checkout", "-q", "-b", &format!("side{k}")]);
            put(self, 2);
            self.commit("theirs");
            self.git(&["checkout", "-q", "main"]);
            put(self, 1);
            self.commit("ours");
            self.date += 60;
            let out = self.git_out(&["merge", "-q", "--no-edit", &format!("side{k}")]);
            assert!(!out.status.success(), "expected a conflict in app{k}.py");
            self.write(
                &format!("app{k}.py"),
                &(a.to_owned() + &def("b") + &def("c")),
            );
            self.commit("merge");

            weights.push(
                files
                    .iter()
                    .map(|(_, [b, o, t])| {
                        (b.len() + o.len() + t.len() + o.len().max(t.len())) as u64
                    })
                    .sum(),
            );
        }
        weights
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

fn done(o: Outcome) -> (Vec<MergeRecord>, BenchSummary) {
    match o {
        Outcome::Done(r, s) => (r, s),
        Outcome::Cancelled => panic!("unexpectedly cancelled"),
    }
}

/// Changed files per merge, besides the two special ones.
const WIDE: usize = 300;

/// Replay with 4 jobs under `budget`, with the checks as the CLI runs them.
fn replay_with(sb: &Sandbox, budget: u64) -> (Vec<MergeRecord>, BenchSummary, GateStats) {
    let opts = sb.options();
    let merges = enospc::run_ok(list_merges(&opts), "listing merges");
    let mut errors = Vec::new();
    let mut checks = checked::Checked::default();
    let (out, stats) = enospc::run_ok(
        replay_merges_budget(
            &opts,
            &merges,
            4,
            budget,
            &AtomicBool::new(false),
            |c, e| errors.push(format!("{c}: {e:#}")),
            &mut |view| checks.inspect(view),
        ),
        "replaying",
    );
    enospc::check_texts(&errors, "replaying merges");
    assert!(errors.is_empty(), "{errors:?}");
    assert!(checks.errors.is_empty(), "{:?}", checks.errors);
    let (records, summary) = done(out);
    (records, summary, stats)
}

#[test]
fn wide_merges_stay_within_the_byte_budget_with_the_same_results() {
    let mut sb = Sandbox::new("wide");
    let weights = sb.build_wide(4);
    let widest = *weights.iter().max().unwrap();

    // Room for one merge at a time, not two.
    let budget = widest + widest / 2;
    let (records, summary, stats) = replay_with(&sb, budget);
    assert!(stats.peak <= u128::from(budget), "{stats:?} over {budget}");
    assert_eq!(stats.max_running, 1);
    // Every version of every changed file is counted.
    assert_eq!(stats.widest, widest);
    // Both loading steps had work: a removed conflict and a caught break
    // in every merge.
    assert_eq!(summary.merges, 4);
    assert_eq!(summary.conflicts_removed, 4);
    assert_eq!(summary.caught_breaks, 4);

    // Smaller than any merge: each still runs, alone.
    let tiny = replay_with(&sb, 1);
    assert_eq!(tiny.2.peak, u128::from(widest));
    assert_eq!(tiny.2.max_running, 1);
    assert_eq!((&tiny.0, &tiny.1), (&records, &summary));

    // No bound at all, as before the gate: the same records in the same order.
    let unbounded = replay_with(&sb, u64::MAX);
    assert_eq!((&unbounded.0, &unbounded.1), (&records, &summary));
}

#[test]
fn json_is_the_same_with_one_job_and_four() {
    let mut sb = Sandbox::new("json");
    sb.build_wide(2);
    let run = |jobs: &str| {
        let mut c = sb.yonk.command();
        c.current_dir(sb.repo())
            .args(["bench", "--json", "--jobs", jobs]);
        sb.env(&mut c);
        let out = enospc::output_ok(c.output(), "running yonk bench");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let one = run("1");
    assert!(one.contains("\"caught_breaks\": 2"), "{one}");
    assert_eq!(run("4"), one);
}
