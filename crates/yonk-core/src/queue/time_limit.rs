//! A time limit for a run of the queue, such as one whose key to push with
//! lasts an hour: see [`Slots::stop_after`](super::slots::Slots::stop_after).
//!
//! Once it has passed, the caller starts no new batch. A test command that is
//! running then, or that the same batch still needs, goes on only if the last
//! full test fits in what is left. What is left is a fifth of the limit more:
//! 10 minutes after a limit of 50. Without an earlier full test it goes on.
//!
//! One that may not go on is stopped with [`Error::Untested`]: no verdict, so
//! nobody is sent back, and every PR keeps its place.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::Error;

/// The reason of the [`Error::Untested`] of a stopped test.
const OUT_OF_TIME: &str = "the tests were stopped for the time limit of the run";

/// Counts from when it is made. Keep one per run of the queue.
#[derive(Debug)]
pub struct TimeLimit {
    start: Instant,
    limit: Duration,
    /// How long the last full test took that came to a verdict.
    last: Mutex<Option<Duration>>,
}

impl TimeLimit {
    pub fn new(limit: Duration) -> TimeLimit {
        TimeLimit {
            start: Instant::now(),
            limit,
            last: Mutex::default(),
        }
    }

    pub fn limit(&self) -> Duration {
        self.limit
    }

    /// Whether it is too late to start a batch.
    pub fn passed(&self) -> bool {
        self.start.elapsed() >= self.limit
    }

    /// Whether `error` says that a test was stopped for a time limit, not that
    /// it could not run.
    pub fn stopped(error: &Error) -> bool {
        matches!(error, Error::Untested { reason, .. } if reason == OUT_OF_TIME)
    }

    pub(super) fn error(prs: &[u64]) -> Error {
        Error::untested(OUT_OF_TIME, prs)
    }

    /// A full test came to a verdict after `took`.
    pub(super) fn note(&self, took: Duration) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(took);
    }

    /// Whether to stop a running test. Decided once per test, at the first look
    /// after the limit, and kept in `decided`: one that may go on is never
    /// stopped later.
    pub(super) fn stops(&self, decided: &mut bool) -> bool {
        let now = self.start.elapsed();
        if *decided || now < self.limit {
            return false;
        }
        *decided = true;
        let last = *self.last.lock().unwrap_or_else(PoisonError::into_inner);
        !fits(self.limit, now, last)
    }
}

/// Whether a test that runs at `now`, after `limit`, may go on: the time left
/// is at least what the `last` one took.
fn fits(limit: Duration, now: Duration, last: Option<Duration>) -> bool {
    let end = limit.saturating_add(limit / 5);
    last.map_or(true, |last| end.saturating_sub(now) >= last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_goes_on_if_the_last_one_fits_in_what_is_left() {
        let min = |n: u64| Duration::from_secs(60 * n);
        // The limit, now, the last full test, whether it goes on.
        for (limit, now, last, goes_on) in [
            (50, 50, None, true),
            (50, 59, None, true),
            (50, 50, Some(9), true),
            (50, 50, Some(10), true),
            (50, 50, Some(11), false),
            // A retry that starts later has less left.
            (50, 55, Some(5), true),
            (50, 55, Some(6), false),
            (50, 60, Some(1), false),
            (50, 90, Some(1), false),
        ] {
            let last = last.map(min);
            assert_eq!(
                fits(min(limit), min(now), last),
                goes_on,
                "{limit} {now} {last:?}"
            );
        }
        assert!(!fits(Duration::MAX, Duration::MAX, Some(min(1))));
    }

    #[test]
    fn it_is_decided_once_and_not_before_the_limit() {
        let hour = Duration::from_secs(3600);
        let early = TimeLimit::new(hour);
        early.note(hour);
        let mut decided = false;
        assert!(!early.passed() && !early.stops(&mut decided) && !decided);

        let late = TimeLimit::new(Duration::ZERO);
        assert!(late.passed() && !late.stops(&mut decided) && decided);
        // Another test was slow meanwhile.
        late.note(hour);
        assert!(!late.stops(&mut decided));
        assert!(late.stops(&mut false));
    }

    #[test]
    fn a_stopped_test_is_no_outage() {
        let error = TimeLimit::error(&[7]);
        assert!(error.is_untested() && TimeLimit::stopped(&error));
        assert!(!TimeLimit::stopped(&Error::untested("CI is down", &[7])));
    }
}
