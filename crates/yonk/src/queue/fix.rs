//! `yonk queue run --fix-command`: after a pull request is sent back for a
//! conflict, a semantic finding or failed tests, run the caller's command on
//! it, push what it committed to the pull request's branch and queue the new
//! head, which goes through every check like any other. One repair per pull
//! request until a person queues it again. What became of it is recorded in
//! the queue ref, where `status --pr` (and so the Action's comment) reads it.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::Result;
use yonk_core::queue::engine::{self, Entry};
use yonk_core::queue::git::{self, Git};
use yonk_core::queue::{fix, state};

use super::{short, status_value};

/// What `run` was told about repairs, and the queue it runs.
pub(super) struct Fix<'a> {
    pub git: &'a Git,
    pub remote: &'a str,
    pub main: &'a str,
    pub cmd: &'a str,
    pub limit: Duration,
    /// Set by Ctrl-C while a train runs: stop the command.
    pub stop: &'a AtomicBool,
}

/// A pull request that was just sent back.
pub(super) struct Ejected<'a> {
    pub pr: u64,
    pub head: &'a str,
    /// The state commit that saved it.
    pub at: &'a str,
    /// The queue as it was before, for its urgency and title.
    pub before: &'a engine::State,
}

impl Fix<'_> {
    /// Try to repair `ejected`, and say and record what became of it. Never
    /// fails the run: the pull request is sent back either way.
    pub fn run(&self, ejected: &Ejected, tip: impl FnOnce() -> Result<String>) {
        let pr = ejected.pr;
        if let Err(e) = self.try_repair(ejected, tip) {
            eprintln!("yonk: warning: repairing #{pr} failed: {e:#}");
            let note = "It could not be completed; the queue job's log says why.";
            if let Err(e) = self.record(pr, note) {
                eprintln!("yonk: warning: the repair of #{pr} could not be recorded: {e:#}");
            }
        }
    }

    fn try_repair(&self, ejected: &Ejected, tip: impl FnOnce() -> Result<String>) -> Result<()> {
        let &Ejected { pr, head, at, .. } = ejected;
        if state::last_repair(self.git, at, pr)?.is_some() {
            println!("repair #{pr}: one was already tried since it was last queued by a person");
            return Ok(());
        }
        // Before the command runs: it runs the pull request's code.
        let branch = match fix::pr_branch(self.git, self.remote, self.main, pr, head)? {
            Ok(branch) => branch,
            Err(why) => return self.record(pr, &format!("None was tried: {why}.")),
        };
        let tip = tip()?;
        let input = status_value(self.git, self.remote, pr, &tip)?;
        let input = serde_json::to_string_pretty(&input)? + "\n";
        let prs = pr.to_string();
        let env = [("YONK_QUEUE_BASE", tip.as_str()), ("YONK_QUEUE_PRS", &prs)];
        println!("repair #{pr}: running the fix command");
        let input = input.as_bytes();
        let repaired =
            fix::repair_until(self.git, self.cmd, self.limit, head, input, &env, self.stop)?;
        let new = match repaired {
            Ok(new) => new,
            Err(why) => return self.record(pr, &format!("Nothing was pushed: {why}.")),
        };
        // Nothing is pushed for a pull request that a person dealt with
        // meanwhile, such as by closing it.
        let stored = state::load(self.git, Some(self.remote))?;
        let now = stored.commit.as_deref().unwrap_or(at);
        let queued = stored.state.entries.iter().any(|e| e.pr == pr);
        if queued || state::requested_since(self.git, at, now, pr)? {
            let note = "It was dropped: the pull request was queued or dequeued meanwhile.";
            return self.record(pr, note);
        }
        if let Err(why) = fix::push(self.git, self.remote, &branch, head, &new)? {
            return self.record(pr, &format!("It was dropped: {why}."));
        }
        // In a code span, which a backtick in the name would end.
        let branch = branch.replace('`', "'");
        let pushed = format!("It pushed {} to `{branch}`", short(&new));
        match self.requeue(ejected, &tip, &new, &pushed) {
            Ok(()) => Ok(()),
            Err(e) => {
                eprintln!("yonk: warning: #{pr} could not be queued again: {e:#}");
                let note = format!("{pushed}, but could not queue it again.");
                self.record(pr, &note)
            }
        }
    }

    /// Queue the repaired head `new`, unless a person queued or dequeued the
    /// pull request since it was sent back.
    fn requeue(&self, ejected: &Ejected, tip: &str, new: &str, pushed: &str) -> Result<()> {
        let &Ejected { pr, at, before, .. } = ejected;
        let touches = git::touches(self.git, tip, new)?;
        let mut last = None;
        for _ in 0..5 {
            let stored = state::load(self.git, Some(self.remote))?;
            let old = stored.commit.as_deref();
            if state::requested_since(self.git, at, old.unwrap_or(at), pr)? {
                let note = format!(
                    "{pushed}, but did not queue it: the pull request was queued or dequeued meanwhile."
                );
                return self.record(pr, &note);
            }
            let mut queue = stored.state;
            let entry = Entry {
                pr,
                head: new.to_string(),
                touches: touches.clone(),
            };
            match before.urgent.contains(&pr) {
                true => queue.enqueue_front(entry),
                false => queue.enqueue(entry),
            }
            if let Some(title) = before.titles.get(&pr) {
                queue.titles.insert(pr, title.clone());
            }
            let note = format!("{pushed} and queued it again.");
            let why = state::repair_message(&format!("requeue #{pr}"), pr, &note);
            match state::save(self.git, Some(self.remote), old, &queue, &why) {
                Ok(_) => {
                    println!("repair #{pr}: {note}");
                    return Ok(());
                }
                Err(e) => last = Some(e.into()),
            }
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("saving the queue failed")))
    }

    /// Say and save what became of the repair of `pr`, with the queue as it is.
    fn record(&self, pr: u64, note: &str) -> Result<()> {
        println!("repair #{pr}: {note}");
        let why = state::repair_message(&format!("repair #{pr}"), pr, note);
        super::update(self.git, Some(self.remote), &why, |_| {})
    }
}
