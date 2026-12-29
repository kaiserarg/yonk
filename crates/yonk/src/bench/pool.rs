//! Parallel replay for `yonk bench --jobs N`: runs the per-merge replay from
//! [`super::replay`] on a bounded pool of std threads, one temp worktree per
//! job, and hands the results back in commit order (the order
//! [`replay::list_merges`] returns), so `--jobs 4` and `--jobs 1` produce the
//! same records.
//!
//! Temp worktrees: each job's is named after the run and the merge index, so
//! no two share a `.git/worktrees/` entry, and `git worktree add`/`remove`
//! are serialized by a lock in [`super::replay`] (both walk every admin
//! entry, and one half-created by another job made them fail). The merges
//! themselves run in parallel.
//!
//! Memory: the steps that load every changed file of a merge share one byte
//! budget ([`replay::ByteGate`]), so `jobs` very wide merges don't hold all
//! their files at once; narrow merges still overlap. Each such step runs on
//! a thread of its own ([`replay::on_fresh_thread`]), so the memory it frees
//! doesn't pile up once per job.
//!
//! Cancellation (Ctrl-C): a shared flag stops the pool from handing out more
//! work. Jobs already running finish or fail on their own (git children get
//! the same SIGINT from the terminal), and each one's temp worktree is removed
//! by its drop guard. Once every worker has joined, the run's scratch dir is
//! deleted and `git worktree prune` clears any admin entry a killed `git
//! worktree remove` may have left. The caller then exits with 130.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{anyhow, Context, Result};

use super::replay::{
    self, BenchSummary, GateStats, MergeCommit, MergeRecord, MergeView, ReplayOptions, Scratch,
};
use super::report;

/// How a parallel replay ended.
#[derive(Debug)]
pub enum Outcome {
    /// Every selected merge was attempted.
    Done(Vec<MergeRecord>, BenchSummary),
    /// The cancel flag was raised (Ctrl-C) before the run finished.
    Cancelled,
}

/// The default `--jobs`: the machine's available parallelism, at least 1.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Install a Ctrl-C handler that raises the returned flag. The handler only
/// sets the flag; the pool notices it and cleans up on the main thread.
pub fn ctrl_c_flag() -> Result<Arc<AtomicBool>> {
    let flag = Arc::new(AtomicBool::new(false));
    let f = Arc::clone(&flag);
    ctrlc::set_handler(move || f.store(true, Ordering::SeqCst))
        .context("installing the Ctrl-C handler")?;
    Ok(flag)
}

/// Replay every selected merge on up to `jobs` threads, with a progress
/// line on stderr (TTY only, see [`report::Progress`]). Like
/// [`replay::replay`], a merge that fails is reported through `on_error` (in
/// commit order, after the run) and counted as skipped; whole-run errors are
/// returned. Each merge's [`MergeView`]s go to `inspect`, as in
/// [`replay::replay_merge_inspect`]; calls are serialized (one at a time, from
/// the worker threads) but come in no fixed merge order.
pub fn replay_parallel(
    opts: &ReplayOptions,
    jobs: usize,
    cancel: &AtomicBool,
    mut on_error: impl FnMut(&str, &anyhow::Error),
    inspect: &mut (dyn FnMut(&MergeView<'_>) + Send),
) -> Result<Outcome> {
    let merges = replay::list_merges(opts)?;
    let progress = Mutex::new(report::Progress::stderr(merges.len()));
    let out = replay_merges_inspect(
        opts,
        &merges,
        jobs,
        replay::DEFAULT_BUDGET,
        cancel,
        &|done| relock(&progress).tick(done),
        |commit, err| {
            relock(&progress).clear();
            on_error(commit, err);
        },
        inspect,
    );
    relock(&progress).clear();
    Ok(out?.0)
}

/// [`replay_parallel`] over an explicit list of merges, without progress or
/// inspection.
#[allow(dead_code)] // used by tests/bench_pool.rs
pub fn replay_merges(
    opts: &ReplayOptions,
    merges: &[MergeCommit],
    jobs: usize,
    cancel: &AtomicBool,
    on_error: impl FnMut(&str, &anyhow::Error),
) -> Result<Outcome> {
    let budget = replay::DEFAULT_BUDGET;
    Ok(replay_merges_budget(opts, merges, jobs, budget, cancel, on_error, &mut |_| {})?.0)
}

/// [`replay_merges`] with another byte budget and an inspector; also returns
/// what the gate admitted.
#[allow(dead_code)] // used by tests/bench_memory.rs
pub fn replay_merges_budget(
    opts: &ReplayOptions,
    merges: &[MergeCommit],
    jobs: usize,
    budget: u64,
    cancel: &AtomicBool,
    on_error: impl FnMut(&str, &anyhow::Error),
    inspect: &mut (dyn FnMut(&MergeView<'_>) + Send),
) -> Result<(Outcome, GateStats)> {
    replay_merges_inspect(
        opts,
        merges,
        jobs,
        budget,
        cancel,
        &|_| {},
        on_error,
        inspect,
    )
}

/// The pool behind [`replay_parallel`] and [`replay_merges`]: `on_progress`
/// gets the number of merges finished so far (from a worker thread), and
/// `budget` bounds the source bytes held at once.
#[allow(clippy::too_many_arguments)]
fn replay_merges_inspect(
    opts: &ReplayOptions,
    merges: &[MergeCommit],
    jobs: usize,
    budget: u64,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(usize) + Sync),
    mut on_error: impl FnMut(&str, &anyhow::Error),
    inspect: &mut (dyn FnMut(&MergeView<'_>) + Send),
) -> Result<(Outcome, GateStats)> {
    let finished = AtomicUsize::new(0);
    let inspect = Mutex::new(inspect);
    let (results, stats) = {
        // Dropped (temp dir removed) before the prune below.
        let scratch = Scratch::with_budget(budget)?;
        let results = run_ordered(merges, jobs, cancel, |i, m| {
            let r = replay::replay_merge_inspect(
                &opts.repo,
                &scratch,
                &opts.yonk_bin,
                m,
                i,
                &mut |view| replay::on_fresh_thread(|| (*relock(&inspect))(view)),
            );
            on_progress(finished.fetch_add(1, Ordering::SeqCst) + 1);
            r
        });
        (results, scratch.gate_stats())
    };
    let Some(results) = results else {
        prune_worktrees(&opts.repo);
        return Ok((Outcome::Cancelled, stats));
    };
    let mut records = Vec::with_capacity(results.len());
    let mut skipped = 0;
    for (m, r) in merges.iter().zip(results) {
        match r {
            Ok(rec) => records.push(rec),
            Err(e) => {
                skipped += 1;
                on_error(&m.commit, &e);
            }
        }
    }
    let summary = BenchSummary::from_records(&records, skipped);
    Ok((Outcome::Done(records, summary), stats))
}

/// Lock `m`, also after a panic in another holder: progress and inspector
/// state stay usable (a panicking job is already an error for its merge).
fn relock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Run `f` on every item with at most `jobs` threads; results come back in
/// item order. Returns `None` if `cancel` was raised before every item ran
/// (items not yet started are never started). A panicking job becomes an
/// error for that item, not a crash of the run.
pub fn run_ordered<T, R, F>(
    items: &[T],
    jobs: usize,
    cancel: &AtomicBool,
    f: F,
) -> Option<Vec<Result<R>>>
where
    T: Sync,
    R: Send,
    F: Fn(usize, &T) -> Result<R> + Sync,
{
    let slots: Vec<Mutex<Option<Result<R>>>> = items.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let workers = jobs.clamp(1, items.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(item) = items.get(i) else { break };
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(i, item)))
                    .unwrap_or_else(|_| Err(anyhow!("internal error: replay job panicked")));
                if let Ok(mut slot) = slots[i].lock() {
                    *slot = Some(r);
                }
            });
        }
    });
    if cancel.load(Ordering::SeqCst) {
        return None;
    }
    slots
        .into_iter()
        .map(|m| match m.into_inner() {
            Ok(Some(r)) => Some(r),
            // Unreachable without a cancel, but never treat a lost slot as
            // a clean result.
            Ok(None) | Err(_) => Some(Err(anyhow!("internal error: replay job lost"))),
        })
        .collect()
}

/// `git worktree prune`, best effort: drops admin entries of temp worktrees
/// whose directory is gone (a `git worktree remove` killed by Ctrl-C).
pub fn prune_worktrees(repo: &Path) {
    let _ = Command::new("git")
        .current_dir(repo)
        .args(["worktree", "prune"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_come_back_in_item_order() {
        let items: Vec<usize> = (0..50).collect();
        let cancel = AtomicBool::new(false);
        for jobs in [1, 3, 8, 100] {
            let out = run_ordered(&items, jobs, &cancel, |i, &x| {
                // Make later items finish first.
                std::thread::sleep(std::time::Duration::from_micros((50 - x as u64) * 20));
                if x % 7 == 3 {
                    anyhow::bail!("boom {i}")
                }
                Ok(x * 2)
            })
            .expect("not cancelled");
            let got: Vec<_> = out.iter().map(|r| r.as_ref().ok().copied()).collect();
            let want: Vec<_> = items
                .iter()
                .map(|&x| (x % 7 != 3).then_some(x * 2))
                .collect();
            assert_eq!(got, want, "jobs={jobs}");
        }
    }

    #[test]
    fn cancel_stops_handing_out_work() {
        // The pool's guarantee: once a worker observes the flag it hands out
        // no more items. A worker that checked the flag just before it went
        // up may still start one item, so at most `jobs - 1` items (one per
        // other worker) can start after the flag is raised. Counting the
        // items that *see* the flag on entry makes the bound independent of
        // scheduling. (Counting all starts was flaky: the job that raises
        // the flag can be preempted between bumping its counter and storing
        // the flag, while the other workers keep running items.)
        let items: Vec<usize> = (0..200).collect();
        for jobs in [1, 2, 4, 8] {
            let cancel = AtomicBool::new(false);
            let started = AtomicUsize::new(0);
            let after_cancel = AtomicUsize::new(0);
            let out = run_ordered(&items, jobs, &cancel, |_, _| {
                if cancel.load(Ordering::SeqCst) {
                    after_cancel.fetch_add(1, Ordering::SeqCst);
                }
                if started.fetch_add(1, Ordering::SeqCst) == 4 {
                    cancel.store(true, Ordering::SeqCst);
                }
                Ok(())
            });
            assert!(out.is_none(), "jobs={jobs}");
            let late = after_cancel.load(Ordering::SeqCst);
            assert!(
                late < jobs,
                "jobs={jobs}: {late} items started after cancel"
            );
        }
    }

    #[test]
    fn cancel_before_start_runs_nothing() {
        let items: Vec<usize> = (0..10).collect();
        let cancel = AtomicBool::new(true);
        let started = AtomicUsize::new(0);
        let out = run_ordered(&items, 4, &cancel, |_, _| {
            started.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        assert!(out.is_none());
        assert_eq!(started.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn panicking_job_is_an_error_and_empty_input_is_fine() {
        let cancel = AtomicBool::new(false);
        let out = run_ordered(&[1, 2], 2, &cancel, |_, &x: &i32| {
            if x == 2 {
                panic!("job panic");
            }
            Ok(x)
        })
        .unwrap();
        assert_eq!(out[0].as_ref().ok(), Some(&1));
        assert!(out[1].is_err());
        let empty: [u8; 0] = [];
        assert!(run_ordered(&empty, 0, &cancel, |_, _| Ok(()))
            .unwrap()
            .is_empty());
    }
}
