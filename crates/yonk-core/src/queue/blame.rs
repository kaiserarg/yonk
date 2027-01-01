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
use std::process::{Command, ExitStatus};
use std::time::Duration;

use super::engine::{Blamed, Build, Entry};
use super::error::{Context, Result};
use super::git::{run_limited, strip_colors, GitBackend, Method, Worktree, LOG_READ};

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
}
