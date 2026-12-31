//! What `yonk queue run` does when the tests can't run, because CI is down:
//! say so, note it in the queue's history for `status` and `stats`, wait and
//! try again. Nothing about the pull requests changes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use yonk_core::claims::now_secs;
use yonk_core::queue::git::Git;
use yonk_core::queue::outage::{Outages, FIRST_WAIT, TRIES};
use yonk_core::queue::state;

use super::watch::say;

/// Seconds of the first wait, instead of 30.
const WAIT: &str = "YONK_QUEUE_OUTAGE_WAIT";

pub struct Waiter<'a> {
    pub git: &'a Git,
    pub remote: Option<&'a str>,
    /// A trial: nothing is written.
    pub trial: bool,
    /// Ends a wait early.
    pub stop: &'a AtomicBool,
    outages: Outages,
    since: Option<u64>,
}

impl<'a> Waiter<'a> {
    pub fn new(
        git: &'a Git,
        remote: Option<&'a str>,
        trial: bool,
        stop: &'a AtomicBool,
    ) -> Result<Waiter<'a>> {
        let first = match std::env::var(WAIT) {
            Ok(secs) => {
                let secs = secs.parse().ok();
                Duration::from_secs(secs.with_context(|| format!("{WAIT} is not whole seconds"))?)
            }
            Err(_) => FIRST_WAIT,
        };
        Ok(Waiter {
            git,
            remote,
            trial,
            stop,
            outages: Outages::new(first),
            since: None,
        })
    }

    /// Whether the last try could not test.
    pub fn going_on(&self) -> bool {
        self.outages.going_on()
    }

    /// A step had an outcome.
    pub fn over(&mut self) {
        self.outages.over();
        self.since = None;
    }

    /// `prs` could not be tested, for `reason`. Waits and returns true to try
    /// again, or returns false to end the run.
    pub fn again(&mut self, reason: &str, prs: &[u64]) -> bool {
        // Only a note, and the queue may be on the server that is down.
        if !self.trial {
            if let Err(e) = self.note(reason, prs) {
                eprintln!("yonk: warning: `yonk queue status` won't show this: {e:#}");
            }
        }
        let Some(wait) = self.outages.failed() else {
            let line = format!(
                "stopped after {TRIES} tries: {reason}; \
                 nobody was sent back, and the next run starts the same batch again"
            );
            say(self.trial, &line);
            return false;
        };
        let secs = wait.as_secs();
        say(self.trial, &format!("{reason}; trying again in {secs} s"));
        let start = Instant::now();
        while start.elapsed() < wait && !self.stop.load(Ordering::SeqCst) {
            let left = wait.saturating_sub(start.elapsed());
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
        true
    }

    fn note(&mut self, reason: &str, prs: &[u64]) -> Result<()> {
        let mut since = self.since;
        if since.is_none() {
            // An earlier run may have found the same outage.
            let at = state::load(self.git, self.remote)?.commit;
            let known = at.map(|at| state::last_outage(self.git, &at)).transpose()?;
            since = known.flatten().map(|outage| outage.since);
        }
        let outage = state::Outage {
            since: *self.since.insert(since.unwrap_or_else(now_secs)),
            prs: prs.to_vec(),
            reason: reason.to_string(),
        };
        let why = state::outage_message(&outage);
        super::update(self.git, self.remote, &why, |_| {})
    }
}

/// What `status` says about an outage that goes on.
pub fn describe(outage: &state::Outage) -> String {
    let since = utc(outage.since);
    let reason = &outage.reason;
    format!("waiting: CI could not be reached since {since}\n{reason}")
}

/// `secs` since 1970 as `2026-01-31 23:59 UTC`.
pub fn utc(secs: u64) -> String {
    let (days, secs) = (secs / 86_400, secs % 86_400);
    // Days since 1 March of the year 0, in eras of 400 years: the leap day is
    // the last day of such a year.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = match month {
        0..=9 => (month + 3, 0),
        _ => (month - 9, 1),
    };
    let year = era * 400 + year + next;
    let (hour, minute) = (secs / 3600, secs / 60 % 60);
    format!("{year}-{month:02}-{date:02} {hour:02}:{minute:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_utc_dates() {
        for (secs, want) in [
            (0, "1970-01-01 00:00 UTC"),
            (951_782_399, "2000-02-28 23:59 UTC"),
            (951_782_400, "2000-02-29 00:00 UTC"),
            (951_868_800, "2000-03-01 00:00 UTC"),
            (1_767_225_599, "2025-12-31 23:59 UTC"),
            (1_767_225_600, "2026-01-01 00:00 UTC"),
            (4_107_542_400, "2100-03-01 00:00 UTC"),
        ] {
            assert_eq!(utc(secs), want);
        }
    }
}
