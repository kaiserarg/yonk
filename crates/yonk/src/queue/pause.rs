//! `yonk queue pause` and `yonk queue resume`, and how the other commands speak
//! of a pause. What a pause stops is in [`yonk_core::queue::pause`].

use std::process::ExitCode;

use anyhow::{bail, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::now_secs;
use yonk_core::queue::engine::Entry;
use yonk_core::queue::git::Git;
use yonk_core::queue::pause::Pause;
use yonk_core::queue::state::{self, Stored};

use super::outage::utc;

#[derive(Args, Debug)]
pub struct PauseArgs {
    /// Why, in one line. `status`, `wait`, `run` and the comments on the pull
    /// requests say it.
    #[arg(long, value_name = "TEXT")]
    reason: String,
    /// Still land the PRs that are queued now, at their heads of now; only those
    /// that join later wait. Pausing a draining queue with `--drain` again adds
    /// none.
    #[arg(long)]
    drain: bool,
    /// Who pauses it [default: Git's user.name].
    #[arg(long, value_name = "NAME")]
    by: Option<String>,
}

/// Often enough for a queue that many agents join at once.
const TRIES: u32 = 10;

pub fn pause(git: &Git, remote: Option<&str>, args: &PauseArgs) -> Result<ExitCode> {
    let new = Pause::new(&who(git, args.by.as_deref()), now_secs(), &args.reason);
    if new.reason.is_empty() {
        bail!("`--reason` is blank: say why, for those who wait");
    }
    let why = format!("pause\n\nYonk-Pause: {}: {}", new.by, new.reason);
    let pause = change(git, remote, &why, |stored| {
        let mut pause = new.clone();
        if args.drain {
            let earlier = stored.pause.as_ref().and_then(|p| p.drain.clone());
            pause = pause.draining(&stored.state);
            pause.drain = earlier.or(pause.drain);
        }
        Some(Some(pause))
    })?;
    if let Some(pause) = pause {
        println!("{}", describe(&pause));
    }
    Ok(ExitCode::SUCCESS)
}

pub fn resume(git: &Git, remote: Option<&str>, by: Option<&str>) -> Result<ExitCode> {
    // On one line, as in a pause.
    let by = Pause::new(&who(git, by), 0, "").by;
    let mut queued = 0;
    let mut was_paused = false;
    change(
        git,
        remote,
        &format!("resume\n\nYonk-Resume: {by}"),
        |stored| {
            queued = stored.state.entries.len();
            was_paused = stored.pause.is_some();
            was_paused.then_some(None)
        },
    )?;
    match was_paused {
        true => println!("the queue is resumed, with {queued} queued: `yonk queue run` lands them"),
        false => println!("the queue is not paused"),
    }
    Ok(ExitCode::SUCCESS)
}

fn who(git: &Git, by: Option<&str>) -> String {
    let given = by.map(str::to_string);
    let name = given.or_else(|| git.run(&["config", "--get", "user.name"]).ok());
    let name = name.map(|name| name.trim().to_string());
    name.filter(|name| !name.is_empty())
        .unwrap_or_else(|| "somebody".into())
}

/// Save the pause that `new` makes of the queue, again if someone else saved
/// meanwhile. `new` returns `None` to leave the queue as it is.
fn change(
    git: &Git,
    remote: Option<&str>,
    why: &str,
    mut new: impl FnMut(&Stored) -> Option<Option<Pause>>,
) -> Result<Option<Pause>> {
    let mut tries = 1;
    loop {
        let stored = state::load(git, remote)?;
        let Some(pause) = new(&stored) else {
            return Ok(stored.pause);
        };
        let old = stored.commit.as_deref();
        match state::set_pause(git, remote, old, &stored.state, why, pause.as_ref()) {
            Ok(_) => return Ok(pause),
            Err(e) if tries == TRIES => return Err(e.into()),
            Err(_) => tries += 1,
        }
    }
}

/// `by alice since 2026-01-31 23:59 UTC: release freeze`.
fn origin(pause: &Pause) -> String {
    let since = utc(pause.since);
    format!("by {} since {since}: {}", pause.by, pause.reason)
}

pub fn describe(pause: &Pause) -> String {
    let what = match pause.drain {
        Some(_) => "the queue is paused for new pull requests",
        None => "the queue is paused",
    };
    format!("{what} {}", origin(pause))
}

/// [`describe`], and what that means for `pr` at `head`.
pub fn describe_for(pause: &Pause, pr: u64, head: &str) -> String {
    let what = match pause.lets_land(pr, head) {
        true => "was queued before and still lands",
        false => "keeps its place and waits until `yonk queue resume`",
    };
    format!("{}\n#{pr} {what}", describe(pause))
}

/// The line of `status --pr N`. The Action's comment reads it.
pub fn pr_line(pause: &Pause, entry: &Entry) -> String {
    match pause.lets_land(entry.pr, &entry.head) {
        true => format!("Draining: paused for new pull requests {}", origin(pause)),
        false => format!("Paused: {}", origin(pause)),
    }
}

pub fn to_json(pause: &Pause) -> Value {
    let drain = pause.drain.as_ref();
    json!({
        "by": pause.by,
        "since": pause.since,
        "reason": pause.reason,
        "drain": drain.map(|prs| prs.iter().map(|d| d.pr).collect::<Vec<_>>()),
    })
}

/// The PRs that the next run would take first: none that wait for the resume.
pub fn next_batch(stored: &Stored) -> Vec<u64> {
    let Some(pause) = &stored.pause else {
        return stored.state.next_batch(8);
    };
    let mut state = stored.state.clone();
    for (pr, _) in pause.waiting(&stored.state) {
        state.remove(pr);
    }
    state.next_batch(8)
}
