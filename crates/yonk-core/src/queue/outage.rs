//! What to do when the tests can't run
//! ([`Error::Untested`](super::Error::Untested)): wait and run the same step
//! again, a few times.

use std::time::Duration;

/// How often in a row a step is tried before the run gives up.
pub const TRIES: u32 = 3;
/// The first wait, unless [`Outages::new`] is given another.
pub const FIRST_WAIT: Duration = Duration::from_secs(30);
/// The longest wait.
pub const LONGEST_WAIT: Duration = Duration::from_secs(600);

/// Counts the tries in a row that could not test. Keep one per run of the
/// queue.
#[derive(Debug, Clone)]
pub struct Outages {
    first_wait: Duration,
    row: u32,
}

impl Default for Outages {
    fn default() -> Outages {
        Outages::new(FIRST_WAIT)
    }
}

impl Outages {
    pub fn new(first_wait: Duration) -> Outages {
        Outages { first_wait, row: 0 }
    }

    /// Another try could not test: how long to wait before the next one, twice
    /// as long each time, or `None` to give up.
    pub fn failed(&mut self) -> Option<Duration> {
        self.row += 1;
        if self.row >= TRIES {
            return None;
        }
        let wait = self.first_wait.saturating_mul(1 << (self.row - 1));
        Some(wait.min(LONGEST_WAIT))
    }

    /// A step had an outcome: the next outage starts from the beginning.
    pub fn over(&mut self) {
        self.row = 0;
    }

    /// Whether the last try could not test.
    pub fn going_on(&self) -> bool {
        self.row > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_up_to_the_longest_and_start_over() {
        let secs = Duration::from_secs;
        let mut outages = Outages::default();
        for _ in 0..2 {
            assert!(!outages.going_on());
            assert_eq!(outages.failed(), Some(secs(30)));
            assert_eq!(outages.failed(), Some(secs(60)));
            assert!(outages.going_on());
            assert_eq!(outages.failed(), None);
            outages.over();
        }
        let mut slow = Outages::new(secs(400));
        assert_eq!(slow.failed(), Some(secs(400)));
        assert_eq!(slow.failed(), Some(LONGEST_WAIT));
    }
}
