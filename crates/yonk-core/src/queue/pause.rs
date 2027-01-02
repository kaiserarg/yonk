//! Pausing the queue: PRs join, leave and keep their order, but nothing lands.
//!
//! The [`Pause`] is stored with the queue ([`super::state`]), and whoever steps
//! the queue starts no batch while there is one. That alone is not enough: a
//! pause can come between the last look at the queue and the push of main. So
//! [`GitBackend`] checks it again when it lands, and the check and the landing
//! are one step for everybody else:
//!
//! - On local refs, one `git update-ref` transaction moves main and verifies
//!   that the queue ref is still the one that was checked.
//! - On a remote, a push can't verify a ref it doesn't move. So each landing
//!   also moves [`LANDING_REF`], in the same atomic push, from where it was
//!   *before* the queue was read. A pause is saved first and then moves that ref
//!   too. A landing that read the queue before the pause thus loses its lease.
//!
//! Who steps the queue asks [`left_out`] before each batch, so that none is tested
//! that could not land.
//!
//! An embedder whose queue isn't in the ref has nothing to pause there, and
//! lands as it always did.

use serde::{Deserialize, Serialize};
use std::process::Stdio;

use super::engine::{Entry, State};
use super::error::{bail, Context, Error, Result};
use super::git::{one_line, Git, GitBackend};
use super::state::{self, exact_ref, Stored, QUEUE_REF};

/// Moved by every landing on a remote and by every pause, to order the two. It
/// points at whatever moved it last, and only its moving means anything.
pub const LANDING_REF: &str = "refs/yonk/landing";

/// How often a landing or a pause is tried while others move the same refs.
pub(super) const TRIES: u32 = 5;

/// Why nothing lands, who said so, and since when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    pub by: String,
    /// In Unix seconds.
    pub since: u64,
    pub reason: String,
    /// Set if the queue is drained: these PRs still land.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drain: Option<Vec<Draining>>,
}

/// A PR that was queued, at this head, when the queue began to drain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draining {
    pub pr: u64,
    pub head: String,
}

impl Pause {
    /// Pause everything. `by` and `reason` are cut to one line each.
    pub fn new(by: &str, since: u64, reason: &str) -> Pause {
        Pause {
            by: one_line(by),
            since,
            reason: one_line(reason),
            drain: None,
        }
    }

    /// Let the PRs that are queued in `state` still land.
    pub fn draining(mut self, state: &State) -> Pause {
        let queued = state.entries.iter().map(|e| Draining {
            pr: e.pr,
            head: e.head.clone(),
        });
        self.drain = Some(queued.collect());
        self
    }

    /// Whether `pr` at `head` still lands.
    pub fn lets_land(&self, pr: u64, head: &str) -> bool {
        let mut drain = self.drain.iter().flatten();
        drain.any(|d| d.pr == pr && d.head == head)
    }

    /// The PRs of `state` that wait until the queue is resumed, for
    /// [`MainWatch::leave_out`](super::engine::MainWatch::leave_out).
    pub fn waiting(&self, state: &State) -> Vec<(u64, String)> {
        let waits = |e: &&Entry| !self.lets_land(e.pr, &e.head);
        let waiting = state.entries.iter().filter(waits);
        waiting.map(|e| (e.pr, e.head.clone())).collect()
    }
}

/// The PRs of `stored`, at these heads, that no batch may hold now: none without
/// a pause, and those that joined later while the queue drains. An error if no
/// batch may start at all. Ask it again before every batch.
pub fn left_out(stored: &Stored) -> std::result::Result<Vec<(u64, String)>, &Pause> {
    match &stored.pause {
        None => Ok(Vec::new()),
        Some(pause) if pause.drain.is_some() => Ok(pause.waiting(&stored.state)),
        Some(pause) => Err(pause),
    }
}

/// An error if `pause` forbids to land `candidate`, built on `tip`.
fn check(backend: &GitBackend<'_>, pause: Option<Pause>, tip: &str, candidate: &str) -> Result<()> {
    let Some(pause) = pause else {
        return Ok(());
    };
    if pause.drain.is_some() {
        let prs = backend.prs_in(tip, candidate)?;
        if prs.is_some_and(|prs| prs.iter().all(|(pr, head)| pause.lets_land(*pr, head))) {
            return Ok(());
        }
    }
    Err(Error::Paused(Box::new(pause)))
}

/// [`Backend::land`](super::engine::Backend::land) on the local refs.
pub(super) fn land_local(backend: &GitBackend<'_>, tip: &str, candidate: &str) -> Result<bool> {
    let (git, main) = (backend.git, backend.main_ref());
    for _ in 0..TRIES {
        let stored = state::load(git, None)?;
        check(backend, stored.pause, tip, candidate)?;
        // Without an id, the ref must not exist.
        let queue = stored.commit.map(|at| format!(" {at}")).unwrap_or_default();
        let refs = format!("verify {QUEUE_REF}{queue}\nupdate {main} {candidate} {tip}\n");
        if git
            .run_stdin(&["update-ref", "--stdin"], refs.as_bytes())
            .is_ok()
        {
            return Ok(true);
        }
        if git.commit(&main)? != tip {
            return Ok(false);
        }
        // Somebody saved the queue: maybe a pause.
    }
    Ok(false)
}

/// The proof that a landing on a remote was allowed: see the module docs.
pub(super) struct Gate {
    /// Where [`LANDING_REF`] was before the queue was read.
    seen: Option<String>,
    /// How to move it; `None` if the remote has no queue.
    moves: Option<(String, String)>,
}

impl Gate {
    /// An error if the queue on `remote` is paused for `candidate`.
    pub(super) fn open(
        backend: &GitBackend<'_>,
        remote: &str,
        tip: &str,
        candidate: &str,
    ) -> Result<Gate> {
        // In this order: a pause is saved before it moves the ref.
        let seen = landing(backend.git, remote)?;
        let stored = state::load(backend.git, Some(remote))?;
        check(backend, stored.pause, tip, candidate)?;
        let moves = stored.commit.map(|_| {
            let old = seen.as_deref().unwrap_or_default();
            (
                format!("--force-with-lease={LANDING_REF}:{old}"),
                format!("{candidate}:{LANDING_REF}"),
            )
        });
        Ok(Gate { seen, moves })
    }

    /// The option of `git push` that the landing must have.
    pub(super) fn lease(&self) -> Option<&str> {
        self.moves.as_ref().map(|(lease, _)| lease.as_str())
    }

    /// The refspec of `git push` that the landing must have.
    pub(super) fn spec(&self) -> Option<&str> {
        self.moves.as_ref().map(|(_, spec)| spec.as_str())
    }

    /// Whether a pause or another landing came after [`Gate::open`].
    pub(super) fn moved(&self, git: &Git, remote: &str) -> Result<bool> {
        Ok(self.moves.is_some() && landing(git, remote)? != self.seen)
    }

    /// Push `candidate` to `main` if that is still at `tip`. Returns whether it
    /// was pushed.
    pub(super) fn push(
        &self,
        git: &Git,
        remote: &str,
        main: &str,
        tip: &str,
        candidate: &str,
    ) -> Result<bool> {
        let main_lease = format!("--force-with-lease={main}:{tip}");
        let main_spec = format!("{candidate}:{main}");
        let push = |args: &[&str]| -> Result<(bool, String)> {
            let out = git
                .command(&[&["push", "--quiet"], args].concat())
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .output()
                .context("running git (is it installed?)")?;
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            Ok((out.status.success(), said))
        };
        let main_only = [main_lease.as_str(), remote, &main_spec];
        let (Some(lease), Some(spec)) = (self.lease(), self.spec()) else {
            return Ok(push(&main_only)?.0);
        };
        let (pushed, said) = push(&["--atomic", &main_lease, lease, remote, &main_spec, spec])?;
        if pushed || !said.contains("does not support --atomic") {
            return Ok(pushed);
        }
        // Such a server can't do better than one after the other. Only a pause
        // set between these two pushes comes too late.
        Ok(push(&[lease, remote, spec])?.0 && push(&main_only)?.0)
    }
}

/// Where [`LANDING_REF`] is on `remote`.
fn landing(git: &Git, remote: &str) -> Result<Option<String>> {
    let listed = git.run(&["ls-remote", "--", remote, LANDING_REF])?;
    Ok(exact_ref(&listed, LANDING_REF).map(str::to_string))
}

/// Make every landing fail that read the queue on `remote` before the pause in
/// the state commit `at` was saved.
pub(super) fn stop_landings(git: &Git, remote: &str, at: &str) -> Result<()> {
    let spec = format!("+{at}:{LANDING_REF}");
    let mut last = None;
    for _ in 0..TRIES {
        // It fails while a landing has the ref locked.
        match git.run(&["push", "--quiet", remote, &spec]) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    let why = "the pause is saved, but a landing that is being pushed may still go through";
    match last {
        Some(e) => Err(e).context(why),
        None => bail!("{why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_says_who_may_be_built() {
        let entry = |pr: u64, head: &str| Entry {
            pr,
            head: head.into(),
            touches: Vec::new(),
        };
        let mut stored = Stored {
            state: State::default(),
            commit: None,
            pause: None,
        };
        stored.state.enqueue(entry(1, "a"));
        stored.state.enqueue(entry(2, "b"));
        assert_eq!(left_out(&stored), Ok(Vec::new()));

        let pause = Pause::new("alice", 1, "freeze");
        let draining = pause.clone().draining(&stored.state);
        stored.pause = Some(pause.clone());
        assert_eq!(left_out(&stored), Err(&pause));

        // A new head and a new pull request both came later.
        stored.pause = Some(draining);
        stored.state.enqueue(entry(2, "c"));
        stored.state.enqueue(entry(3, "d"));
        let later = vec![(2, "c".to_string()), (3, "d".to_string())];
        assert_eq!(left_out(&stored), Ok(later));
    }
}
