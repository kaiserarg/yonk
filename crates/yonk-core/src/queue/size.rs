//! How many PRs to put in a batch, and how many batches to test at once,
//! from how often PRs lately failed their tests.
//!
//! Both come from [`State::log`](super::engine::State::log) alone, so nothing
//! new is stored: when good PRs push the failures out of the window, the sizes
//! grow back by themselves. A flaky batch that is split and then passes leaves
//! no event, so it is not counted.

use super::engine::Event;

/// The most recent PRs that are looked at. A starting value, not a measurement.
const WINDOW: usize = 20;

/// The sizes to run the queue with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sizes {
    /// The most PRs in one batch.
    pub batch: usize,
    /// The most batches under test at once.
    pub train: usize,
}

/// The sizes for the events in `log` (newest last), at most `max_batch` PRs
/// in each of at most `limit` batches. A 0 counts as 1.
///
/// Of the last 20 PRs that landed or failed their tests (`n`), `k` failed. With
/// none, both ceilings are used. Otherwise the batch is the largest `s` with
/// `s*s*k <= n`, and the train the longest `d` whose last batch is at least as
/// likely as not to be usable: `(1 - k/n)^(s*(d-1)) >= 0.5`.
pub fn sizes(log: &[Event], max_batch: usize, limit: usize) -> Sizes {
    let (max_batch, limit) = (max_batch.max(1), limit.max(1));
    let (n, k) = recent(log);
    if k == 0 {
        return Sizes {
            batch: max_batch,
            train: limit,
        };
    }
    let batch = (2..=max_batch.min(n))
        .take_while(|s| s * s * k <= n)
        .last()
        .unwrap_or(1);
    let passes = (n - k) as f64 / n as f64;
    // Ends long before a huge `limit`: `passes` is below 1.
    let train = (2..=limit)
        .take_while(|d| passes.powf((batch * (d - 1)) as f64) >= 0.5)
        .last()
        .unwrap_or(1);
    Sizes { batch, train }
}

/// Of the last [`WINDOW`] PRs that landed or failed their tests: how many
/// there are, and how many failed.
fn recent(log: &[Event]) -> (usize, usize) {
    log.iter()
        .rev()
        .flat_map(|event| {
            // One item per PR: whether it failed.
            let (prs, failed) = match event {
                Event::Landed { prs, .. } => (prs.len(), false),
                Event::Ejected { reason, .. } => (usize::from(failed_tests(reason)), true),
            };
            (0..prs).map(move |_| failed)
        })
        .take(WINDOW)
        .fold((0, 0), |(n, k), failed| (n + 1, k + usize::from(failed)))
}

/// Whether a PR ejected for `reason` cost a full test run that failed. Merge
/// conflicts, `yonk check` and the quick check cost none. The texts are those
/// [`GitBackend`](super::git::GitBackend) writes.
fn failed_tests(reason: &str) -> bool {
    reason.starts_with("tests failed (") || reason.starts_with("tests timed out after")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAILED: &str = "tests failed (exit status: 1)";

    fn landed(prs: usize) -> Event {
        Event::Landed {
            prs: (1..=prs as u64).collect(),
            commit: "c".into(),
            base: "b".into(),
            yonk_version: None,
        }
    }

    fn ejected(reason: &str) -> Event {
        Event::Ejected {
            pr: 1,
            reason: reason.into(),
        }
    }

    /// `good` landed PRs, then `bad` that failed their tests.
    fn log(good: usize, bad: usize) -> Vec<Event> {
        let mut log = vec![landed(good)];
        log.extend((0..bad).map(|_| ejected(FAILED)));
        log
    }

    fn check(name: &str, log: &[Event], max_batch: usize, limit: usize, want: (usize, usize)) {
        let got = sizes(log, max_batch, limit);
        assert_eq!((got.batch, got.train), want, "{name}");
    }

    #[test]
    fn sizes_follow_the_failure_rate() {
        // (failed of 20, batch, train), with ceilings high enough not to bind.
        for (bad, batch, train) in [
            (0, 8, 10),
            (1, 4, 4),
            (2, 3, 3),
            (4, 2, 2),
            (5, 2, 2),
            (6, 1, 2),
            // Exactly as likely as not is enough.
            (10, 1, 2),
            (11, 1, 1),
            (20, 1, 1),
        ] {
            check(
                &format!("{bad} failed"),
                &log(20 - bad, bad),
                8,
                10,
                (batch, train),
            );
        }
    }

    #[test]
    fn the_ceilings_hold() {
        check("batch ceiling", &log(19, 1), 3, 10, (3, 5));
        check("train ceiling", &log(19, 1), 8, 2, (4, 2));
        check("serial", &log(19, 1), 8, 1, (4, 1));
        check("zeros, no failures", &[], 0, 0, (1, 1));
        check("zeros, failures", &log(19, 1), 0, 0, (1, 1));
        check(
            "huge, no failures",
            &[],
            usize::MAX,
            usize::MAX,
            (usize::MAX, usize::MAX),
        );
        check(
            "huge, failures",
            &log(19, 1),
            usize::MAX,
            usize::MAX,
            (4, 4),
        );
    }

    #[test]
    fn a_short_log_counts_what_it_has() {
        check("empty", &[], 5, 4, (5, 4));
        // n = 4, k = 1: 2*2*1 <= 4, and 0.75^2 >= 0.5 > 0.75^4.
        check("3 landed, 1 failed", &log(3, 1), 5, 4, (2, 2));
        // n = 9, k = 1: batch 3, and (8/9)^3 >= 0.5, (8/9)^6 < 0.5.
        check("8 landed, 1 failed", &log(8, 1), 5, 4, (3, 2));
        check("one failure only", &log(0, 1), 5, 4, (1, 1));
    }

    #[test]
    fn only_the_last_twenty_prs_count() {
        let mut old = log(0, 5);
        old.push(landed(20));
        check("pushed out", &old, 8, 4, (8, 4));
        // The oldest batch is only partly inside: 15 of its 30 PRs count.
        check(
            "part of a batch",
            &[landed(30), ejected(FAILED)],
            8,
            4,
            (4, 4),
        );
        let mut split = vec![ejected(FAILED), ejected(FAILED), landed(19)];
        check("one of two inside", &split, 8, 4, (4, 4));
        split.push(landed(1));
        check("both outside", &split, 8, 4, (8, 4));
    }

    #[test]
    fn ejections_without_a_full_run_are_not_counted() {
        let others = [
            "PR #2 conflicts with main in src/a.rs",
            "yonk check: a call to a removed function",
            "quick check failed (exit status: 1)",
            "quick check failed: timed out after 5 s",
            "already on main",
            "no common history with main",
            "head abc not found",
        ];
        for reason in others {
            let mut entries = log(19, 1);
            entries.extend((0..30).map(|_| ejected(reason)));
            // They neither count as failures nor push anything out.
            check(reason, &entries, 8, 4, (4, 4));
        }
        check(
            "timeout",
            &[landed(19), ejected("tests timed out after 5 s")],
            8,
            4,
            (4, 4),
        );
    }

    /// The texts matched above are the ones a real failing run gets.
    #[cfg(unix)]
    #[test]
    fn the_git_backend_writes_the_counted_reasons() {
        use super::super::engine::{Backend, Verdict};
        use super::super::git::{Git, GitBackend};
        use std::time::Duration;

        let repo = std::env::temp_dir().join(format!("yonk-queue-size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        let git = Git { repo: repo.clone() };
        git.run(&["init", "-q", "-b", "main"]).unwrap();
        git.run(&["commit", "-q", "--allow-empty", "-m", "init"])
            .unwrap();
        let tip = git.commit("HEAD").unwrap();
        for (cmd, timeout) in [
            ("exit 1", None),
            ("sleep 30", Some(Duration::from_millis(200))),
        ] {
            let mut backend = GitBackend {
                git: &git,
                remote: None,
                main: "main".into(),
                test_cmd: cmd.into(),
                yonk: "false".into(),
                strict_check: None,
                slots: Default::default(),
            };
            let (verdict, _) = backend.test_report(&tip, &tip, &[], timeout).unwrap();
            let Verdict::Fail(reason) = verdict else {
                panic!("{cmd} passed");
            };
            assert!(failed_tests(&reason), "{cmd}: {reason}");
        }
        let _ = std::fs::remove_dir_all(&repo);
    }
}
