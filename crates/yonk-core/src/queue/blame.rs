//! Who broke a failed batch: the place where a program that embeds the queue
//! gives an answer, so that the batch need not be split to find out.
//!
//! Give [`Slots::blame_with`](super::slots::Slots::blame_with) a [`Culprits`]
//! function. A [`GitBackend`] calls it with a [`FailedBatch`] when the full
//! tests of two or more PRs failed, and what it returns is the answer of
//! [`Backend::blame`](super::engine::Backend::blame). The engine checks that
//! answer, and tests main, before it sends anybody back.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::time::Duration;

use super::engine::{Blamed, Build, Entry};
use super::error::{Context, Result};
use super::git::{kill_group, run_limited, strip_colors, GitBackend, Method, Worktree, LOG_READ};
use super::slots::Slots;

/// Names the PRs that broke a batch; none if it can't tell. An error counts
/// as that too.
pub type Culprits = Box<dyn Fn(&FailedBatch<'_>) -> Result<Vec<Blamed>> + Send + Sync>;

/// A batch whose full tests failed, and the means to look into it.
pub struct FailedBatch<'a> {
    /// The tip of main it was built on.
    pub base: &'a str,
    /// The commit that was tested.
    pub candidate: &'a str,
    /// The PRs in it, two or more, in the order they were merged.
    pub batch: &'a [&'a Entry],
    /// The time limit of a test run, if there is one.
    pub timeout: Option<Duration>,
    /// Whether that limit stopped the tests: the log then ends anywhere.
    pub timed_out: bool,
    /// How long the tests ran.
    pub took: Duration,
    pub(super) log: Option<&'a File>,
    pub(super) backend: &'a GitBackend<'a>,
}

impl FailedBatch<'_> {
    /// All that the tests printed, from the start, without color codes. `None`
    /// if there is no log or it is over 64 MiB: never a part of it.
    pub fn log(&self) -> Option<String> {
        let mut log = self.log?;
        log.rewind().ok()?;
        let mut bytes = Vec::new();
        log.take(LOG_READ + 1).read_to_end(&mut bytes).ok()?;
        let whole = bytes.len() as u64 <= LOG_READ;
        whole.then(|| strip_colors(&String::from_utf8_lossy(&bytes)))
    }

    /// The repository, with the objects of main and of every PR in the batch.
    pub fn repo(&self) -> &Path {
        &self.backend.git.repo
    }

    /// Merge `prs`, in order, onto the commit `onto`, as the queue does. The
    /// result is on no branch, and is never what lands.
    pub fn merge(&self, onto: &str, prs: &[&Entry]) -> Result<Build> {
        let merged = self.backend.merge_batch(Method::Merge, onto, prs)?;
        Ok(match merged {
            (_, _, Some(clash)) => Build::Conflict(clash),
            (build, _, None) => build,
        })
    }

    /// Check out `commit` in a throwaway worktree.
    pub fn worktree(&self, commit: &str) -> Result<Worktree> {
        self.backend.slots.check_stop()?;
        Worktree::add(self.backend.git, commit)
    }

    /// Run `command` for at most `limit`; `None` if it took longer and was
    /// killed with all it started. An error if the queue was told to stop, or
    /// its time limit stopped the command.
    pub fn run(
        &self,
        command: &mut Command,
        limit: Option<Duration>,
    ) -> Result<Option<ExitStatus>> {
        let slots = &self.backend.slots;
        slots.check_stop()?;
        let mut decided = false;
        let status = run_limited(command, limit, slots.own_groups(), || {
            if slots.time_limit().is_some_and(|l| l.stops(&mut decided)) {
                return Err(std::io::Error::other("out of time"));
            }
            slots.check_stop().map_err(std::io::Error::other)
        });
        // Killed by that stop, or by itself?
        slots.check_stop()?;
        status.context("running a command on a failed batch")
    }
    /// How many commands may run at once: no test run is under way meanwhile.
    pub fn at_once(&self) -> usize {
        self.backend.slots.limit()
    }

    /// Start `command`, in a process group of its own, and don't wait for it:
    /// for up to [`FailedBatch::at_once`] side by side. Unlike
    /// [`FailedBatch::run`], a time limit is for the caller to keep. An error if
    /// the queue was told to stop.
    pub fn start(&self, command: &mut Command) -> Result<Started<'_>> {
        let slots = &self.backend.slots;
        slots.check_stop()?;
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        let child = command
            .spawn()
            .context("starting a command on a failed batch")?;
        Ok(Started {
            child,
            reaped: false,
            slots,
        })
    }
}

/// A command of [`FailedBatch::start`]. Dropping it kills it, with all it
/// started, if it still runs.
pub struct Started<'a> {
    child: Child,
    /// Set once the child is waited for: its process id may be reused then.
    reaped: bool,
    slots: &'a Slots,
}

impl Started<'_> {
    /// How it ended; `None` while it runs. An error if the queue was told to
    /// stop: drop it then.
    pub fn ended(&mut self) -> Result<Option<ExitStatus>> {
        // First: a stop may be what ended it.
        self.slots.check_stop()?;
        let status = self.child.try_wait();
        let status = status.context("waiting for a command on a failed batch")?;
        self.reaped |= status.is_some();
        Ok(status)
    }
}

impl Drop for Started<'_> {
    fn drop(&mut self) {
        if !self.reaped {
            kill_group(&mut self.child);
        }
    }
}
