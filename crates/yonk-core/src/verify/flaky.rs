//! Flaky-test tracking for `yonk verify`. Owned by bead `yonk-85m.4`.
//!
//! Every run of a test is recorded locally with its outcome and a
//! *fingerprint*: a hash of the inputs relevant to that test (for example the
//! test file plus the entities [`super::TestMap`] says it reaches). A test
//! that **flips** (pass to fail or fail to pass) between two consecutive runs
//! with the same fingerprint changed its result without a relevant change:
//! that is noise, not a regression, and agents should not chase it.
//!
//! # Score
//!
//! Over the last [`WINDOW`] runs of a test, a *rerun* is a run whose
//! fingerprint equals the previous run's. The flakiness score is
//! `flips / reruns`, in `0.0..=1.0` (`0.0` with no reruns). A test is flaky
//! when it has at least [`FlakyPolicy::min_flips`] flips and its score is at
//! least [`FlakyPolicy::min_score`]. Flips across a fingerprint change never
//! count: a test that fails after a relevant edit is a real failure. Old runs
//! roll out of the window, so a fixed test stops being reported.
//!
//! # Never skipped
//!
//! Flakiness is information, never a filter. [`History::flaky_among`] reads
//! the selection and returns the flaky subset next to it; nothing here removes
//! a test from what runs, and a failure of a flaky test is still a failure.
//!
//! # Storage
//!
//! The history lives in `<git-common-dir>/yonk/flaky-history.json`
//! ([`history_path`]), shared by every worktree of the repo, and is replaced
//! atomically (write to a temp file, rename). A missing, corrupt or
//! other-version file loads as empty history: flaky tracking can only ever
//! lose hints, never break `verify`. Two processes that record at the same
//! time can lose each other's runs (last writer wins); that only delays
//! detection.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

/// Runs kept per test; older runs roll out of the score.
pub const WINDOW: usize = 50;

/// Tests kept in the history; the least recently run are dropped first.
pub const MAX_TESTS: usize = 20_000;

/// Bump when the file format changes, so old files load as empty.
const VERSION: u32 = 1;

/// The outcome of one run of one test. Skipped or errored-before-running
/// tests are not recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Pass,
    Fail,
}

/// One recorded run of a test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub outcome: Outcome,
    /// Hash of the inputs relevant to the test (see [`fingerprint`]).
    pub fingerprint: String,
}

/// When a test counts as flaky.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlakyPolicy {
    /// Flips without a relevant change needed before a test is flaky. The
    /// default (2) means one fail-then-pass on a rerun is not enough on its
    /// own; it has to happen again.
    pub min_flips: usize,
    /// Minimum `flips / reruns`.
    pub min_score: f64,
}

impl Default for FlakyPolicy {
    fn default() -> Self {
        FlakyPolicy {
            min_flips: 2,
            min_score: 0.05,
        }
    }
}

/// The flakiness numbers of one test's history.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Score {
    /// Consecutive run pairs with the same fingerprint.
    pub reruns: usize,
    /// Of those, the pairs whose outcomes differ.
    pub flips: usize,
}

impl Score {
    /// `flips / reruns`, or `0.0` with no reruns.
    pub fn value(self) -> f64 {
        if self.reruns == 0 {
            0.0
        } else {
            self.flips as f64 / self.reruns as f64
        }
    }

    /// Whether these numbers make a test flaky under `policy`.
    pub fn is_flaky(self, policy: &FlakyPolicy) -> bool {
        self.flips > 0 && self.flips >= policy.min_flips && self.value() >= policy.min_score
    }
}

/// Score a run history, oldest first.
pub fn score(runs: &[Run]) -> Score {
    let mut s = Score::default();
    for pair in runs.windows(2) {
        if pair[0].fingerprint == pair[1].fingerprint {
            s.reruns += 1;
            if pair[0].outcome != pair[1].outcome {
                s.flips += 1;
            }
        }
    }
    s
}

/// A selected test whose history says it is flaky. It is still run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FlakyTest {
    pub id: String,
    pub score: f64,
    pub flips: usize,
    pub reruns: usize,
}

impl FlakyTest {
    /// One line for humans, e.g.
    /// `flaky: tests/a.test.ts (flipped 3 of 12 unchanged reruns, score 0.25)`.
    pub fn message(&self) -> String {
        format!(
            "flaky: {} (flipped {} of {} unchanged reruns, score {:.2})",
            self.id, self.flips, self.reruns, self.score
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct TestHistory {
    /// Value of [`History::clock`] at this test's last record.
    last_seen: u64,
    runs: Vec<Run>,
}

impl TestHistory {
    /// Keep only the last [`WINDOW`] runs.
    fn trim(&mut self) {
        let extra = self.runs.len().saturating_sub(WINDOW);
        self.runs.drain(..extra);
    }
}

/// Pass/fail history of every tracked test.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct History {
    version: u32,
    /// Bumped on every record; orders tests by recency for eviction.
    clock: u64,
    tests: BTreeMap<String, TestHistory>,
}

/// Same as [`History::new`]: a derived default would have version 0, which
/// [`History::load`] rejects.
impl Default for History {
    fn default() -> Self {
        History::new()
    }
}

impl History {
    /// An empty history.
    pub fn new() -> Self {
        History {
            version: VERSION,
            clock: 0,
            tests: BTreeMap::new(),
        }
    }

    /// Record one run of test `id`. Keeps the last [`WINDOW`] runs of the
    /// test and at most [`MAX_TESTS`] tests.
    pub fn record(&mut self, id: &str, outcome: Outcome, fingerprint: &str) {
        // Saturating: the clock comes from a file that may have been edited.
        self.clock = self.clock.saturating_add(1);
        let clock = self.clock;
        let entry = match self.tests.get_mut(id) {
            Some(e) => e,
            None => self.tests.entry(id.to_string()).or_default(),
        };
        entry.last_seen = clock;
        entry.runs.push(Run {
            outcome,
            fingerprint: fingerprint.to_string(),
        });
        entry.trim();
        self.evict();
    }

    fn evict(&mut self) {
        let excess = self.tests.len().saturating_sub(MAX_TESTS);
        if excess == 0 {
            return;
        }
        let mut by_age: Vec<(u64, String)> = self
            .tests
            .iter()
            .map(|(id, h)| (h.last_seen, id.clone()))
            .collect();
        by_age.sort_unstable();
        for (_, id) in by_age.into_iter().take(excess) {
            self.tests.remove(&id);
        }
    }

    /// The recorded runs of test `id`, oldest first.
    pub fn runs(&self, id: &str) -> &[Run] {
        self.tests.get(id).map_or(&[], |h| h.runs.as_slice())
    }

    /// The flakiness score of test `id` (zero if never recorded).
    pub fn score(&self, id: &str) -> Score {
        score(self.runs(id))
    }

    /// Number of tracked tests.
    pub fn len(&self) -> usize {
        self.tests.len()
    }

    /// Whether no test is tracked.
    pub fn is_empty(&self) -> bool {
        self.tests.is_empty()
    }

    /// The flaky tests among `selected`, in selection order (duplicates
    /// reported once). This only reports: the caller still runs every test
    /// in `selected`, and a flaky test's failure still fails the run.
    pub fn flaky_among<S: AsRef<str>>(
        &self,
        selected: &[S],
        policy: &FlakyPolicy,
    ) -> Vec<FlakyTest> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for id in selected {
            let id = id.as_ref();
            if !seen.insert(id) {
                continue;
            }
            let s = self.score(id);
            if s.is_flaky(policy) {
                out.push(FlakyTest {
                    id: id.to_string(),
                    score: s.value(),
                    flips: s.flips,
                    reruns: s.reruns,
                });
            }
        }
        out
    }

    /// Load the history at `path`. Missing, unreadable, corrupt or
    /// other-version files give an empty history. Runs beyond the last
    /// [`WINDOW`] of a test are dropped, as [`History::record`] does.
    pub fn load(path: &Path) -> History {
        let Ok(text) = std::fs::read_to_string(path) else {
            return History::new();
        };
        match serde_json::from_str::<History>(&text) {
            Ok(mut h) if h.version == VERSION => {
                for test in h.tests.values_mut() {
                    test.trim();
                }
                h
            }
            _ => History::new(),
        }
    }

    /// Write the history to `path` atomically (temp file, then rename).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = serde_json::to_string(self).map_err(io::Error::other)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let tmp = dir.join(format!(".flaky-history.{}.{nanos}.tmp", std::process::id()));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

/// Where the flaky history lives for a repo whose common git dir is
/// `git_common_dir`.
pub fn history_path(git_common_dir: &Path) -> PathBuf {
    git_common_dir.join("yonk").join("flaky-history.json")
}

/// A fingerprint of the inputs relevant to a test: FNV-1a over each part,
/// length-prefixed so `["ab", "c"]` and `["a", "bc"]` differ. Pass, for
/// example, the test file's bytes and the source of every entity it reaches.
pub fn fingerprint<P: AsRef<[u8]>>(parts: &[P]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for p in parts {
        let p = p.as_ref();
        feed(&(p.len() as u64).to_le_bytes());
        feed(p);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use Outcome::{Fail as F, Pass as P};

    /// Runs from a compact spec: each item is (outcome, fingerprint).
    fn runs(spec: &[(Outcome, &str)]) -> Vec<Run> {
        spec.iter()
            .map(|(o, fp)| Run {
                outcome: *o,
                fingerprint: fp.to_string(),
            })
            .collect()
    }

    /// (name, history, reruns, flips, score, flaky under default policy)
    type ScoreCase<'a> = (&'a str, &'a [(Outcome, &'a str)], usize, usize, f64, bool);

    #[test]
    fn score_table() {
        let cases: &[ScoreCase] = &[
            ("no runs", &[], 0, 0, 0.0, false),
            ("one run", &[(F, "a")], 0, 0, 0.0, false),
            (
                "stable pass",
                &[(P, "a"), (P, "a"), (P, "a")],
                2,
                0,
                0.0,
                false,
            ),
            (
                "stable fail",
                &[(F, "a"), (F, "a"), (F, "a")],
                2,
                0,
                0.0,
                false,
            ),
            (
                "fails after relevant change: not flaky",
                &[(P, "a"), (P, "a"), (F, "b"), (F, "b")],
                2,
                0,
                0.0,
                false,
            ),
            (
                "flips only across changes: not flaky",
                &[(P, "a"), (F, "b"), (P, "c"), (F, "d")],
                0,
                0,
                0.0,
                false,
            ),
            (
                "one flip on rerun: below min_flips",
                &[(F, "a"), (P, "a"), (P, "a")],
                2,
                1,
                0.5,
                false,
            ),
            (
                "fail-pass twice unchanged: flaky",
                &[(F, "a"), (P, "a"), (F, "a")],
                2,
                2,
                1.0,
                true,
            ),
            (
                "flips on reruns of two versions",
                &[(P, "a"), (F, "a"), (F, "b"), (P, "b"), (P, "b")],
                3,
                2,
                2.0 / 3.0,
                true,
            ),
            (
                "alternating unchanged",
                &[(P, "a"), (F, "a"), (P, "a"), (F, "a"), (P, "a")],
                4,
                4,
                1.0,
                true,
            ),
        ];
        let policy = FlakyPolicy::default();
        for (name, spec, reruns, flips, value, flaky) in cases {
            let s = score(&runs(spec));
            assert_eq!(s.reruns, *reruns, "{name}: reruns");
            assert_eq!(s.flips, *flips, "{name}: flips");
            assert!(
                (s.value() - value).abs() < 1e-9,
                "{name}: score {}",
                s.value()
            );
            assert_eq!(s.is_flaky(&policy), *flaky, "{name}: flaky");
        }
    }

    #[test]
    fn policy_table() {
        // 2 flips in 40 reruns: score 0.05.
        let s = Score {
            reruns: 40,
            flips: 2,
        };
        let cases = [
            (2, 0.05, true),
            (3, 0.05, false),
            (2, 0.06, false),
            (1, 0.0, true),
            // A zero policy still needs at least one flip.
            (0, 0.0, true),
        ];
        for (min_flips, min_score, flaky) in cases {
            let p = FlakyPolicy {
                min_flips,
                min_score,
            };
            assert_eq!(s.is_flaky(&p), flaky, "{p:?}");
        }
        let zero = FlakyPolicy {
            min_flips: 0,
            min_score: 0.0,
        };
        assert!(!Score {
            reruns: 9,
            flips: 0
        }
        .is_flaky(&zero));
    }

    #[test]
    fn window_rolls_old_flips_out() {
        let mut h = History::new();
        for o in [F, P, F, P] {
            h.record("t", o, "a");
        }
        assert!(h.score("t").is_flaky(&FlakyPolicy::default()));
        for _ in 0..WINDOW {
            h.record("t", P, "a");
        }
        assert_eq!(h.runs("t").len(), WINDOW);
        assert_eq!(h.score("t").flips, 0);
        assert!(h.flaky_among(&["t"], &FlakyPolicy::default()).is_empty());
    }

    #[test]
    fn flaky_tests_are_reported_never_dropped() {
        let mut h = History::new();
        for o in [P, F, P, F] {
            h.record("flaky.test.ts", o, "fp");
        }
        for _ in 0..4 {
            h.record("steady.test.ts", P, "fp");
        }
        let selected = vec![
            "steady.test.ts".to_string(),
            "flaky.test.ts".to_string(),
            "new.test.ts".to_string(),
            "flaky.test.ts".to_string(),
        ];
        let before = selected.clone();
        let flaky = h.flaky_among(&selected, &FlakyPolicy::default());
        // The selection is untouched: every test still runs.
        assert_eq!(selected, before);
        assert_eq!(flaky.len(), 1, "duplicates are reported once");
        assert_eq!(flaky[0].id, "flaky.test.ts");
        assert_eq!((flaky[0].flips, flaky[0].reruns), (3, 3));
        assert_eq!(
            flaky[0].message(),
            "flaky: flaky.test.ts (flipped 3 of 3 unchanged reruns, score 1.00)"
        );
        // A test outside the selection is never reported.
        assert!(h
            .flaky_among(&["steady.test.ts"], &FlakyPolicy::default())
            .is_empty());
    }

    #[test]
    fn evicts_least_recently_run() {
        let mut h = History::new();
        for i in 0..MAX_TESTS {
            h.record(&format!("t{i}"), P, "a");
        }
        h.record("t0", P, "a"); // t0 is now the most recent
        h.record("extra", P, "a");
        assert_eq!(h.len(), MAX_TESTS);
        assert!(!h.runs("t0").is_empty());
        assert!(h.runs("t1").is_empty(), "oldest test evicted");
        assert!(!h.runs("extra").is_empty());
    }

    #[test]
    fn save_load_round_trip_and_bad_files() {
        let dir = std::env::temp_dir().join(format!(
            "yonk-flaky-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let path = history_path(&dir);
        assert_eq!(path, dir.join("yonk").join("flaky-history.json"));
        assert!(History::load(&path).is_empty(), "missing file");

        let mut h = History::new();
        h.record("a", F, "x");
        h.record("a", P, "x");
        h.save(&path).unwrap();
        let back = History::load(&path);
        assert_eq!(back, h);
        assert_eq!(back.score("a").flips, 1);

        for bad in ["not json", "{\"version\":999,\"clock\":0,\"tests\":{}}", ""] {
            std::fs::write(&path, bad).unwrap();
            assert!(History::load(&path).is_empty(), "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_history_survives_a_save() {
        let dir = std::env::temp_dir().join(format!("yonk-flaky-default-{}", std::process::id()));
        let path = history_path(&dir);
        let mut h = History::default();
        assert_eq!(h, History::new());
        h.record("a", F, "x");
        h.save(&path).unwrap();
        assert_eq!(History::load(&path), h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edited_file_with_a_full_clock_or_too_many_runs() {
        let dir = std::env::temp_dir().join(format!("yonk-flaky-edited-{}", std::process::id()));
        let path = history_path(&dir);
        // One flip, then WINDOW passes: the flip is outside the window.
        let mut all = runs(&[(F, "a")]);
        all.extend(runs(&[(P, "a"); WINDOW]));
        let json = serde_json::json!({
            "version": VERSION,
            "clock": u64::MAX,
            "tests": { "t": { "last_seen": 1, "runs": all } },
        });
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, json.to_string()).unwrap();

        let mut h = History::load(&path);
        assert_eq!(h.runs("t").len(), WINDOW);
        let steady = Score {
            reruns: WINDOW - 1,
            flips: 0,
        };
        assert_eq!(h.score("t"), steady);
        h.record("t", P, "a"); // must not overflow the clock
        assert_eq!(h.score("t"), steady);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fingerprint_table() {
        let cases: &[(&[&str], &[&str], bool)] = &[
            (&["ab", "c"], &["ab", "c"], true),
            (&["ab", "c"], &["a", "bc"], false),
            (&["x"], &["y"], false),
            (&[], &[""], false),
        ];
        for (a, b, same) in cases {
            assert_eq!(fingerprint(a) == fingerprint(b), *same, "{a:?} vs {b:?}");
        }
        assert_eq!(fingerprint::<&str>(&[]).len(), 16);
    }
}
