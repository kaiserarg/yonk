//! What each pull request that landed cost in CI: its runs before landing, on
//! merge queue branches and on the main branch after it.
//!
//! A run belongs to a landed pull request when
//!
//! - it ran on a queue branch named after it (`gh-readonly-queue/…/pr-N-…`),
//!   or on a queue branch at the commit it landed as;
//! - it was a push to the main branch of the commit it landed as;
//! - it ran on the pull request's last commit, or on its branch, up to the
//!   landing.
//!
//! Every other run is counted as matching none.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{on_push, Cost, End, RunRow};

/// Fewest landed pull requests on each side of a date to compare the sides.
pub const ENOUGH: usize = 20;

const QUEUE: [&str; 2] = ["gh-readonly-queue/", "yonk-queue/"];

/// Where a run ran.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub branch: String,
    /// `owner/name` of the repository the branch is in.
    pub repo: String,
    /// 1 for a run that was never started again.
    pub attempt: u64,
    /// Seconds since 1970 when the first attempt was made.
    pub created: u64,
}

/// A merged pull request into the main branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pull {
    pub number: u64,
    pub branch: String,
    /// `owner/name` of the branch's repository; empty when it is gone.
    pub repo: String,
    /// Its last commit.
    pub head: String,
    /// The commit it landed as on the main branch.
    pub landed: Option<String>,
    pub created: u64,
    pub merged: u64,
}

/// What the history needs beside its runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landings {
    pub repo: String,
    pub main: String,
    /// When the history was read, in seconds since 1970.
    pub until: u64,
    /// By run id.
    pub heads: BTreeMap<u64, Head>,
    pub pulls: Vec<Pull>,
}

/// Over the landed pull requests. `slowest_tenth` is the value that the
/// highest tenth starts at: 9 in 10 are at or under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Spread {
    pub median: f64,
    pub mean: f64,
    pub slowest_tenth: f64,
}

/// Runs and billed minutes for each landed pull request at one stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Stage {
    pub runs: Spread,
    pub minutes: Spread,
}

/// Seconds from a pull request's last push to its landing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Wait {
    /// Pull requests it could be told for.
    pub pulls: usize,
    pub median: f64,
    pub slowest_tenth: f64,
}

/// Runs that belong to no landed pull request of the period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Unmatched {
    /// On the main branch: direct pushes, schedules and the like.
    pub main: usize,
    pub queue: usize,
    /// Pull requests that are open, closed or landed elsewhere, and other branches.
    pub other: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Period {
    /// Seconds since 1970: from here up to, not with, `until`.
    pub from: u64,
    pub until: u64,
    pub landed: usize,
    /// Landed ones opened before the history begins: earlier runs are missing.
    pub opened_earlier: usize,
    pub before_landing: Stage,
    pub on_queue: Stage,
    pub on_main: Stage,
    pub push_to_landing: Wait,
    /// Times a run was started again on the same commit.
    pub started_again: usize,
    /// Runs of pushes to the main branch that finished, and those that failed.
    pub main_runs: usize,
    pub main_failed: usize,
    pub unmatched: Unmatched,
}

/// The part of the report about landed pull requests.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PerLanding {
    /// One period, or two: before the date and from it on.
    pub periods: Vec<Period>,
    /// A side of the date has fewer than [`ENOUGH`] landed pull requests.
    pub too_few_to_compare: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    Before,
    Queue,
    Main,
}

enum Of {
    Pull(u64, At),
    NoMain,
    NoQueue,
    NoOther,
}

/// Look up the pull request of each run.
struct Pulls<'a> {
    by_number: HashMap<u64, &'a Pull>,
    by_landed: HashMap<&'a str, &'a Pull>,
    by_head: HashMap<&'a str, Vec<&'a Pull>>,
    by_branch: HashMap<(String, &'a str), Vec<&'a Pull>>,
}

impl<'a> Pulls<'a> {
    fn new(pulls: &'a [Pull]) -> Self {
        let mut out = Pulls {
            by_number: HashMap::new(),
            by_landed: HashMap::new(),
            by_head: HashMap::new(),
            by_branch: HashMap::new(),
        };
        let mut sorted: Vec<&Pull> = pulls.iter().collect();
        sorted.sort_by_key(|p| (p.merged, p.number));
        for p in sorted {
            out.by_number.insert(p.number, p);
            if let Some(sha) = &p.landed {
                out.by_landed.insert(sha, p);
            }
            out.by_head.entry(&p.head).or_default().push(p);
            if !p.repo.is_empty() {
                let key = (p.repo.to_ascii_lowercase(), p.branch.as_str());
                out.by_branch.entry(key).or_default().push(p);
            }
        }
        out
    }

    fn of(&self, run: &RunRow, head: &Head, to: &Landings) -> Of {
        let ours = head.repo.eq_ignore_ascii_case(&to.repo);
        if ours && QUEUE.iter().any(|q| head.branch.starts_with(q)) {
            let named = queued_number(&head.branch).and_then(|n| self.by_number.get(&n));
            let found = named.or_else(|| self.by_landed.get(run.commit.as_str()));
            return found.map_or(Of::NoQueue, |p| Of::Pull(p.number, At::Queue));
        }
        if ours && head.branch == to.main {
            let found = (run.event == "push")
                .then(|| self.by_landed.get(run.commit.as_str()))
                .flatten();
            return found.map_or(Of::NoMain, |p| Of::Pull(p.number, At::Main));
        }
        // Sorted by landing: the first that had not landed when the run began.
        fn open<'a>(list: Option<&Vec<&'a Pull>>, at: u64) -> Option<&'a Pull> {
            list.and_then(|l| l.iter().find(|p| at <= p.merged).copied())
        }
        let found = open(self.by_head.get(run.commit.as_str()), head.created).or_else(|| {
            let key = (head.repo.to_ascii_lowercase(), head.branch.as_str());
            open(self.by_branch.get(&key), head.created)
        });
        found.map_or(Of::NoOther, |p| Of::Pull(p.number, At::Before))
    }
}

/// `pr-12` of `gh-readonly-queue/main/pr-12-<base commit>`.
fn queued_number(branch: &str) -> Option<u64> {
    let last = branch.strip_prefix("gh-readonly-queue/")?;
    let last = last.rsplit('/').next()?;
    last.strip_prefix("pr-")?.split('-').next()?.parse().ok()
}

/// The pull requests landed in the last `days` of the history, in one period
/// or in the two that `before` (seconds since 1970) splits it into.
pub fn per_landing(
    runs: &[RunRow],
    costs: &BTreeMap<String, Cost>,
    to: &Landings,
    days: u64,
    before: Option<u64>,
) -> PerLanding {
    let start = to.until.saturating_sub(days.saturating_mul(86_400));
    let end = to.until.saturating_add(1);
    let bounds = match before {
        Some(date) => {
            let cut = date.clamp(start, end);
            vec![(start, cut), (cut, end)]
        }
        None => vec![(start, end)],
    };
    let pulls: Vec<Pull> = to
        .pulls
        .iter()
        .filter(|p| p.merged >= start && p.merged < end)
        .cloned()
        .collect();
    let index = Pulls::new(&pulls);

    let billed = |r: &&RunRow| !matches!(r.end, End::Skipped | End::Other);
    // The earliest run on each pull request's last commit: when it was pushed.
    let mut pushed: HashMap<u64, u64> = HashMap::new();
    // Runs and minutes of each pull request at each stage.
    let mut stages: HashMap<(u64, usize), (f64, f64)> = HashMap::new();
    let mut periods: Vec<Period> = bounds
        .iter()
        .map(|&(from, until)| Period {
            from,
            until,
            ..Period::default()
        })
        .collect();
    let side = |time: u64| bounds.iter().position(|&(f, u)| time >= f && time < u);
    let mut seen: HashSet<(&str, &str, &str, &str, &str)> = HashSet::new();
    let mut ordered: Vec<(&RunRow, &Head)> = runs
        .iter()
        .filter_map(|r| Some((r, to.heads.get(&r.id)?)))
        .collect();
    ordered.sort_by_key(|(r, h)| (h.created, r.id));
    for (r, head) in ordered {
        let of = index.of(r, head, to);
        if let Of::Pull(n, At::Before) = of {
            if index.by_number.get(&n).is_some_and(|p| p.head == r.commit) {
                pushed.entry(n).or_insert(head.created);
            }
        }
        if !billed(&r) {
            continue;
        }
        let minutes = costs.get(&r.workflow).map_or(0.0, |c| c.billed);
        if let Of::Pull(n, at) = of {
            let s = stages.entry((n, at as usize)).or_default();
            s.0 += 1.0;
            s.1 += minutes;
        }
        // By the day the run was made.
        let Some(period) = side(head.created).and_then(|i| periods.get_mut(i)) else {
            continue;
        };
        if on_push(&r.event) || r.event == "workflow_dispatch" {
            let key = (
                r.workflow.as_str(),
                r.commit.as_str(),
                r.event.as_str(),
                head.repo.as_str(),
                head.branch.as_str(),
            );
            let again = usize::from(!seen.insert(key));
            period.started_again += again + head.attempt.saturating_sub(1) as usize;
        }
        let main = head.branch == to.main && head.repo.eq_ignore_ascii_case(&to.repo);
        if main && r.event == "push" && matches!(r.end, End::Passed | End::Failed) {
            period.main_runs += 1;
            period.main_failed += usize::from(r.end == End::Failed);
        }
        match of {
            Of::NoMain => period.unmatched.main += 1,
            Of::NoQueue => period.unmatched.queue += 1,
            Of::NoOther => period.unmatched.other += 1,
            Of::Pull(..) => {}
        }
    }

    for period in &mut periods {
        let landed: Vec<&Pull> = index
            .by_number
            .values()
            .copied()
            .filter(|p| p.merged >= period.from && p.merged < period.until)
            .collect();
        period.landed = landed.len();
        period.opened_earlier = landed.iter().filter(|p| p.created < start).count();
        let stage = |at: At| {
            let each: Vec<(f64, f64)> = landed
                .iter()
                .map(|p| {
                    let found = stages.get(&(p.number, at as usize));
                    found.copied().unwrap_or_default()
                })
                .collect();
            Stage {
                runs: spread(each.iter().map(|e| e.0).collect()),
                minutes: spread(each.iter().map(|e| e.1).collect()),
            }
        };
        period.before_landing = stage(At::Before);
        period.on_queue = stage(At::Queue);
        period.on_main = stage(At::Main);
        let waits: Vec<f64> = landed
            .iter()
            .filter_map(|p| Some(p.merged.saturating_sub(*pushed.get(&p.number)?) as f64))
            .collect();
        let pulls = waits.len();
        let waits = spread(waits);
        period.push_to_landing = Wait {
            pulls,
            median: waits.median,
            slowest_tenth: waits.slowest_tenth,
        };
    }
    PerLanding {
        too_few_to_compare: before.is_some() && periods.iter().any(|p| p.landed < ENOUGH),
        periods,
    }
}

/// All zero for no values.
fn spread(mut values: Vec<f64>) -> Spread {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        return Spread::default();
    }
    let at = |i: usize| values.get(i).copied().unwrap_or_default();
    Spread {
        median: (at((n - 1) / 2) + at(n / 2)) / 2.0,
        mean: values.iter().sum::<f64>() / n as f64,
        slowest_tenth: at((n * 9).div_ceil(10) - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreads() {
        assert_eq!(spread(vec![]), Spread::default());
        let s = spread((1..=20).rev().map(f64::from).collect());
        assert_eq!((s.median, s.mean, s.slowest_tenth), (10.5, 10.5, 18.0));
        assert_eq!(spread(vec![3.0]).slowest_tenth, 3.0);
    }

    #[test]
    fn queue_branches_name_their_pull_request() {
        for (branch, number) in [
            ("gh-readonly-queue/main/pr-12-abc", Some(12)),
            ("gh-readonly-queue/release/1.x/pr-7-abc", Some(7)),
            ("gh-readonly-queue/main/other", None),
            ("yonk-queue/0123abc", None),
        ] {
            assert_eq!(queued_number(branch), number, "{branch}");
        }
    }
}
