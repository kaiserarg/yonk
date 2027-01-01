//! `yonk queue wait --pr N`: block until a queued PR has landed or left the
//! queue, and say what to fix if it did not land.
//!
//! The queue state keeps a log of recent events, but the last event that names
//! a PR can be stale: a PR may be ejected, queued again and then dequeued. So
//! the outcome is read from the history of the queue ref (each save is a commit
//! on top of the state it replaced): it is whatever took the PR out last. Only
//! a `landed` event found there is a success; a PR that is merely gone is not.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use clap::Args;
use serde_json::json;
use yonk_core::queue::ci_files::CI_FILES;
use yonk_core::queue::engine::{Event, State};
use yonk_core::queue::git::Git;
use yonk_core::queue::pause::Pause;
use yonk_core::queue::state;

use super::pause;
use crate::json_out;

const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// Give up after this many failed reads of the queue in a row.
const MAX_FAILURES: u32 = 5;

const LEFT_QUEUE: u8 = 1;
const TIMED_OUT: u8 = 3;

#[derive(Args, Debug)]
pub struct WaitArgs {
    /// PR number.
    #[arg(long)]
    pub pr: u64,
    /// Stop waiting after this many seconds [default: no limit].
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,
    /// If the PR isn't queued yet, wait up to this many seconds for it to
    /// join, then for its outcome. The two are told apart by the queue's
    /// history: only a stay in the queue at or after the first read of this
    /// wait counts, so an earlier result is ignored, also one that came just
    /// before the wait started. `--timeout` still limits the whole wait.
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    pub join_timeout: Option<u64>,
    /// Print JSON.
    #[arg(long)]
    pub json: bool,
}

/// How the wait ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Landed { commit: String },
    Ejected { reason: String },
    Dequeued,
    TimedOut,
}

enum Poll {
    /// Still in the queue, which holds this many PRs, and what is said about
    /// its pause, if it is in one.
    Queued(usize, Option<Paused>),
    Left(Outcome),
    /// Not queued, and nothing says it ever was.
    Unknown,
    /// With `--join-timeout`: not queued at any time since the first read.
    NotJoined,
}

/// The queue is paused.
struct Paused {
    pause: Pause,
    /// For a person: what it means for this PR.
    line: String,
}

pub fn run(git: &Git, remote: Option<&str>, args: &WaitArgs) -> Result<ExitCode> {
    let (outcome, paused) = wait(git, remote, args)?;
    if args.json {
        print_json(args.pr, &outcome, paused.as_ref());
    } else {
        print_text(args.pr, &outcome);
        if let Some(paused) = paused {
            println!("{}", paused.line);
        }
    }
    Ok(match outcome {
        Outcome::Landed { .. } => ExitCode::SUCCESS,
        Outcome::Ejected { .. } | Outcome::Dequeued => ExitCode::from(LEFT_QUEUE),
        Outcome::TimedOut => ExitCode::from(TIMED_OUT),
    })
}

/// The outcome and, if it is [`Outcome::TimedOut`], the pause the queue is in.
fn wait(git: &Git, remote: Option<&str>, args: &WaitArgs) -> Result<(Outcome, Option<Paused>)> {
    let pr = args.pr;
    let start = Instant::now();
    // `None` when there is no limit, or one too far away to represent.
    let after = |secs: u64| start.checked_add(Duration::from_secs(secs));
    let deadline = args.timeout.and_then(after);
    // The seconds a PR has to join: `--timeout` limits this part too.
    let join_secs = args
        .join_timeout
        .map(|join| args.timeout.map_or(join, |timeout| join.min(timeout)));
    let join_deadline = join_secs.and_then(after);
    // The queue commit up to which a joining PR was not queued. The outer
    // `None`: the queue has not been read yet.
    let mut not_queued_at: Option<Option<String>> = None;
    let mut pause = FIRST_PAUSE;
    let mut seen = false;
    let mut told_joining = false;
    // The last thing said about a pause.
    let mut told_pause: Option<String> = None;
    let mut read = false;
    let mut failures = 0;
    // What ends the current part of the wait: joining, then the outcome.
    let limit = |seen: bool| match seen {
        true => deadline,
        false => join_deadline.or(deadline),
    };
    loop {
        // Taken before the poll, so the queue is always read once more at or
        // after the deadline.
        let now = Instant::now();
        let expired = limit(seen).is_some_and(|d| now >= d);
        let joining = join_secs.map(|_| &mut not_queued_at);
        let polled = poll(git, remote, pr, seen, joining);
        if polled.is_ok() {
            read = true;
            failures = 0;
        }
        match polled {
            Ok(Poll::Left(outcome)) => return Ok((outcome, None)),
            Ok(Poll::Unknown) => bail!(
                "#{pr} is not queued, and no recent queue event names it; \
                 run `yonk queue enqueue --pr {pr}` first"
            ),
            Ok(Poll::NotJoined) => {
                if let Some(secs) = join_secs.filter(|_| expired) {
                    bail!(
                        "#{pr} wasn't queued within {secs} seconds; a result from \
                         before this wait is in `yonk queue status --pr {pr}`"
                    );
                }
                if !told_joining {
                    told_joining = true;
                    eprintln!("waiting for #{pr} to join the queue");
                }
            }
            Ok(Poll::Queued(_, paused)) if deadline.is_some_and(|d| now >= d) => {
                return Ok((Outcome::TimedOut, paused))
            }
            Ok(Poll::Queued(queued, paused)) => {
                if !seen {
                    seen = true;
                    eprintln!("waiting for #{pr} ({queued} queued)");
                }
                let line = paused.map(|paused| paused.line);
                if line != told_pause {
                    match &line {
                        Some(line) => eprintln!("{line}"),
                        None => eprintln!("the queue is no longer paused"),
                    }
                    told_pause = line;
                }
            }
            Err(e) => {
                failures += 1;
                if !read || expired || failures >= MAX_FAILURES {
                    return Err(e);
                }
                eprintln!("yonk: warning: reading the queue failed, trying again: {e:#}");
            }
        }
        let left = limit(seen).map(|d| d.saturating_duration_since(Instant::now()));
        std::thread::sleep(left.map_or(pause, |left| pause.min(left)));
        pause = next_pause(pause);
    }
}

fn next_pause(pause: Duration) -> Duration {
    (pause * 3 / 2).min(LONGEST_PAUSE)
}

/// Read the queue once. `seen`: an earlier poll found the PR queued.
/// `joining`: with `--join-timeout`, the last queue commit read without the PR.
fn poll(
    git: &Git,
    remote: Option<&str>,
    pr: u64,
    seen: bool,
    joining: Option<&mut Option<Option<String>>>,
) -> Result<Poll> {
    let stored = state::load(git, remote)?;
    // Queued wins over the log: a landing of the PR's old head may be logged
    // while its new head waits.
    if let Some(entry) = stored.state.entries.iter().find(|e| e.pr == pr) {
        let paused = stored.pause.map(|pause| Paused {
            line: pause::describe_for(&pause, pr, &entry.head),
            pause,
        });
        return Ok(Poll::Queued(stored.state.entries.len(), paused));
    }
    if !seen {
        match joining {
            // What the first read finds is from before this wait. Later, the
            // PR may have joined and left again between two reads.
            Some(not_queued_at) => {
                let joined = match (&*not_queued_at, &stored.commit) {
                    (Some(old), Some(new)) => queued_since(git, old.as_deref(), new, pr)?,
                    _ => false,
                };
                if !joined {
                    *not_queued_at = Some(stored.commit);
                    return Ok(Poll::NotJoined);
                }
            }
            None if last_event(&stored.state, pr).is_none() => return Ok(Poll::Unknown),
            None => {}
        }
    }
    Ok(Poll::Left(match stored.commit {
        Some(commit) => how_it_left(git, &commit, stored.state, pr)?,
        None => Outcome::Dequeued,
    }))
}

/// Whether a state saved after `old` (`None`: ever), up to `new`, has `pr`.
fn queued_since(git: &Git, old: Option<&str>, new: &str, pr: u64) -> Result<bool> {
    let range = old.map_or_else(|| new.to_string(), |old| format!("{old}..{new}"));
    for commit in git.run(&["rev-list", &range, "--"])?.lines() {
        let text = git.run(&["cat-file", "blob", &format!("{commit}:queue.json")])?;
        if is_queued(&state::from_json(&text)?, pr) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How `pr`, absent from `newer` (the state in commit `at`), last left the
/// queue: walk back through the saved states to the change that did it.
fn how_it_left(git: &Git, at: &str, mut newer: State, pr: u64) -> Result<Outcome> {
    let commits = git.run(&["rev-list", "--first-parent", at, "--"])?;
    for commit in commits.lines().skip(1) {
        let text = git.run(&["cat-file", "blob", &format!("{commit}:queue.json")])?;
        let older = state::from_json(&text)?;
        // Whole logs, not lengths: a full log drops its oldest event.
        if !Event::same_log(&newer.log, &older.log) {
            if let Some(outcome) = newer.log.last().and_then(|ev| outcome_of(ev, pr)) {
                return Ok(outcome);
            }
        }
        if is_queued(&older, pr) {
            return Ok(Outcome::Dequeued);
        }
        newer = older;
    }
    Ok(last_event(&newer, pr).unwrap_or(Outcome::Dequeued))
}

fn is_queued(state: &State, pr: u64) -> bool {
    state.entries.iter().any(|e| e.pr == pr)
}

fn last_event(state: &State, pr: u64) -> Option<Outcome> {
    state.log.iter().rev().find_map(|ev| outcome_of(ev, pr))
}

/// What `event` means for `pr`, or `None` if it is about other PRs.
fn outcome_of(event: &Event, pr: u64) -> Option<Outcome> {
    match event {
        Event::Landed { prs, commit, .. } if prs.contains(&pr) => Some(Outcome::Landed {
            commit: commit.clone(),
        }),
        Event::Ejected {
            pr: ejected,
            reason,
        } if *ejected == pr => Some(Outcome::Ejected {
            reason: reason.clone(),
        }),
        _ => None,
    }
}

fn print_text(pr: u64, outcome: &Outcome) {
    match outcome {
        Outcome::Landed { commit } => println!("landed #{pr} as {commit}"),
        Outcome::Ejected { reason } => print!("{}", failure_markdown(pr, reason)),
        Outcome::Dequeued => println!("#{pr} was taken out of the queue without landing"),
        Outcome::TimedOut => println!("timed out: #{pr} is still queued"),
    }
}

fn print_json(pr: u64, outcome: &Outcome, paused: Option<&Paused>) {
    let (name, commit, reason) = match outcome {
        Outcome::Landed { commit } => ("landed", Some(commit), None),
        Outcome::Ejected { reason } => ("ejected", None, Some(reason)),
        Outcome::Dequeued => ("dequeued", None, None),
        Outcome::TimedOut => ("timeout", None, None),
    };
    let mut doc = json!({"pr": pr, "outcome": name, "commit": commit, "reason": reason});
    if let Some(paused) = paused {
        doc["pause"] = pause::to_json(&paused.pause);
    }
    json_out::print(&json_out::stamp("queue-wait", doc));
}

/// Why `pr` was ejected and what to do next, as Markdown. The reason can hold
/// text from the PR's own tests, so it can neither end the code block nor send
/// control sequences to a terminal.
fn failure_markdown(pr: u64, reason: &str) -> String {
    let reason = reason.replace(|c: char| c.is_control() && c != '\n', " ");
    let longest_run = reason
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat((longest_run + 1).max(3));
    // An agent must not look for a way around this one.
    let next = match reason.starts_with(CI_FILES) {
        true => "Leave this to a person. Or take the changes to those files out, push, then run",
        false => "Fix this, push, then run",
    };
    format!(
        "## #{pr} was ejected from the merge queue\n\n\
         {fence}text\n{}\n{fence}\n\n\
         {next} `yonk queue enqueue --pr {pr}` and \
         `yonk queue wait --pr {pr}` again.\n",
        reason.trim_end()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_grow_from_5_to_60_seconds_and_stay_there() {
        let mut pause = FIRST_PAUSE;
        let mut pauses = vec![pause];
        for _ in 0..10 {
            pause = next_pause(pause);
            pauses.push(pause);
        }
        assert_eq!(pauses[0], Duration::from_secs(5));
        assert_eq!(pauses[1], Duration::from_millis(7500));
        assert!(pauses.windows(2).all(|w| w[0] <= w[1]), "{pauses:?}");
        assert_eq!(pauses[9..], [Duration::from_secs(60); 2]);
    }

    #[test]
    fn a_reason_cannot_leave_its_code_block() {
        for (reason, fence, body) in [
            ("tests failed", "```", "tests failed"),
            ("a\nb\n", "```", "a\nb"),
            ("x\n```\n# hi", "````", "x\n```\n# hi"),
            ("`````", "``````", "`````"),
            ("\u{1b}[31mred\r\u{7}", "```", " [31mred"),
            ("", "```", ""),
        ] {
            let text = failure_markdown(7, reason);
            assert!(
                text.starts_with("## #7 was ejected from the merge queue\n"),
                "{text}"
            );
            let block = format!("\n\n{fence}text\n{body}\n{fence}\n\nFix this");
            assert!(text.contains(&block), "{reason:?}: {text}");
            assert!(text.contains("`yonk queue wait --pr 7`"), "{text}");
        }
    }

    #[test]
    fn changed_ci_files_are_left_to_a_person() {
        let text = failure_markdown(7, &format!("{CI_FILES}changed: `x`"));
        assert!(
            text.contains("\n\nLeave this to a person. Or take"),
            "{text}"
        );
        assert!(!text.contains("Fix this"), "{text}");
    }
}
