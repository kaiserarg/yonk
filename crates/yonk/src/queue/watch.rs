//! `yonk queue run --watch-only`: the queue as usual, except that nothing is
//! written. Batches are built and tested by the real backend, but landing only
//! moves a tip that exists in this run, so later batches are built on it, as
//! they would be if it had landed. The caller keeps the queue's state in
//! memory.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use yonk_core::failure::Report;
use yonk_core::queue::engine::{Backend, Blamed, Build, Entry, Step, Verdict, Waiting};
use yonk_core::queue::git::{Git, GitBackend};
use yonk_core::queue::policy::GitQueue;
use yonk_core::queue::Result as QueueResult;

/// How every line of a trial starts, so nobody reads "land" as real.
const TRIAL: &str = "trial: ";

/// The exit code after Ctrl-C, as a shell reports a process it ended.
const INTERRUPTED: i32 = 130;

/// How long Ctrl-C waits for the step to clean up after itself.
const GRACE: Duration = Duration::from_secs(1);

/// Print `text`, marking each line as part of a trial if `trial`.
pub fn say(trial: bool, text: &str) {
    if !trial {
        println!("{text}");
        return;
    }
    for line in text.lines() {
        println!("{TRIAL}{line}");
    }
}

/// What a trial says instead of claiming that a PR landed or left the queue;
/// `None` for a step that claims neither.
pub fn would(step: &Step) -> Option<String> {
    match step {
        Step::Landed { prs, commit, .. } => {
            let prs: Vec<String> = prs.iter().map(|(p, _)| format!("#{p}")).collect();
            let commit = super::short(commit);
            Some(format!("would land {} as {commit}", prs.join(" ")))
        }
        Step::Ejected { pr, reason, .. } => Some(format!("would send back #{pr}: {reason}")),
        Step::Idle | Step::Split { .. } | Step::MainMoved => None,
    }
}

/// At Ctrl-C, set `interrupted`, and end the run if that doesn't: then clean up
/// `git`'s worktrees for it.
pub fn on_stop_signal(git: &Git, interrupted: &Arc<AtomicBool>) -> Result<()> {
    let flag = Arc::clone(interrupted);
    let repo = git.repo.clone();
    super::on_stop_signal(move || {
        flag.store(true, Ordering::SeqCst);
        // The step usually ends by itself, such as when the test command
        // got the signal too. If it doesn't, clean up for it.
        std::thread::sleep(GRACE);
        remove_leftovers(&repo);
        std::process::exit(INTERRUPTED);
    })
}

/// A backend that lands nothing.
pub struct WatchBackend<B> {
    inner: B,
    /// Main as this run has moved it; `None` until it would have landed.
    tip: Option<String>,
    interrupted: Arc<AtomicBool>,
}

impl<B: Backend> WatchBackend<B> {
    /// Wrap `inner`. `interrupted` is the flag of [`on_stop_signal`].
    pub fn new(inner: B, interrupted: &Arc<AtomicBool>) -> WatchBackend<B> {
        WatchBackend {
            inner,
            tip: None,
            interrupted: Arc::clone(interrupted),
        }
    }

    /// Run one call of the inner backend, and end the run here if Ctrl-C was
    /// pressed before or during it: the call has removed what it created, and
    /// its result may be an effect of the signal, not of the PRs.
    fn call<T>(&mut self, call: impl FnOnce(&mut B) -> T) -> T {
        self.stop_if_interrupted();
        let result = call(&mut self.inner);
        self.stop_if_interrupted();
        result
    }

    fn stop_if_interrupted(&self) {
        if self.interrupted.load(Ordering::SeqCst) {
            eprintln!("{TRIAL}interrupted");
            std::process::exit(INTERRUPTED);
        }
    }
}

/// Remove the worktrees and other temporary files of this process's queue (see
/// `temp_path` in `yonk_core::queue::git`). Errors don't matter: it is exiting.
fn remove_leftovers(repo: &Path) {
    let ours = format!("-{}-", std::process::id());
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("yonk-queue-") && name.contains(&ours) {
                let path = entry.path();
                let _ = std::fs::remove_file(&path);
                // Again if a test that still runs added a file meanwhile.
                for _ in 0..3 {
                    if std::fs::remove_dir_all(&path).is_ok() {
                        break;
                    }
                }
            }
        }
    }
    let git = Git {
        repo: repo.to_path_buf(),
    };
    let _ = git.run(&["worktree", "prune"]);
}

impl<B: GitQueue> GitQueue for WatchBackend<B> {
    fn git_backend(&self) -> &GitBackend<'_> {
        self.inner.git_backend()
    }
}

/// Passes on every method: one left out would silently get its default. The
/// parallel ones are left at theirs on purpose: a trial is serial.
impl<B: Backend> Backend for WatchBackend<B> {
    fn tip(&mut self) -> QueueResult<String> {
        match &self.tip {
            Some(tip) => Ok(tip.clone()),
            None => self.call(|b| b.tip()),
        }
    }

    fn build(&mut self, tip: &str, batch: &[&Entry]) -> QueueResult<Build> {
        self.call(|b| b.build(tip, batch))
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> QueueResult<(Build, usize)> {
        self.call(|b| b.build_prefix(tip, batch))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> QueueResult<Verdict> {
        self.call(|b| b.test(tip, candidate, batch))
    }

    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> QueueResult<Verdict> {
        self.call(|b| b.test_within(tip, candidate, batch, timeout))
    }

    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> QueueResult<Option<Verdict>> {
        self.call(|b| b.test_main(tip, timeout))
    }

    fn test_report(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> QueueResult<(Verdict, Option<Report>)> {
        self.call(|b| b.test_report(tip, candidate, batch, timeout))
    }

    fn quick_enabled(&self) -> bool {
        self.inner.quick_enabled()
    }

    fn quick_test(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> QueueResult<(Verdict, Option<Report>)> {
        self.call(|b| b.quick_test(tip, candidate, batch, timeout))
    }

    fn quick_test_main(
        &mut self,
        tip: &str,
        timeout: Option<Duration>,
    ) -> QueueResult<Option<Verdict>> {
        self.call(|b| b.quick_test_main(tip, timeout))
    }

    fn explain_build(&mut self, tip: &str, entry: &Entry, build: &Build) -> Option<Report> {
        self.call(|b| b.explain_build(tip, entry, build))
    }

    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> QueueResult<Vec<Blamed>> {
        self.call(|b| b.blame(tip, candidate, batch, timeout))
    }

    fn waiting(&self) -> Vec<Waiting> {
        self.inner.waiting()
    }

    /// Never the inner `land`: only this run's tip moves.
    fn land(&mut self, _tip: &str, candidate: &str) -> QueueResult<bool> {
        self.stop_if_interrupted();
        self.tip = Some(candidate.to_string());
        Ok(true)
    }
}
