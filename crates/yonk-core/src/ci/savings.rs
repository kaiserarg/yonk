//! Which CI workflows cost a lot and tell little (`yonk ci savings`).
//!
//! A test run is worth its price when it finds something. This module takes
//! the history of a repository's workflow runs and asks, for each workflow,
//! how often it failed on a commit where nothing else did. A workflow that
//! almost never does can run every few hours instead of on every push: its
//! cost then stops growing with the number of pull requests, and the little it
//! finds is found a few hours later.
//!
//! The advice is careful in one direction: a workflow stays as it is when the
//! history is short, when it caught something by itself more than rarely, or
//! when it does more than check (it deploys, publishes or writes).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// Fewest finished runs before a workflow's record says anything.
pub const MIN_RUNS: usize = 30;

/// A workflow is worth running every time if it alone caught a failure in more
/// than one of this many runs.
pub const RARELY: usize = 100;

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Passed,
    Failed,
    Cancelled,
    /// No job ran, so nothing was billed.
    Skipped,
    /// Still running, or ended in a way that says nothing about the code.
    Other,
}

/// One workflow run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRow {
    pub id: u64,
    /// The workflow's file, e.g. `.github/workflows/ci.yml`.
    pub workflow: String,
    pub event: String,
    pub commit: String,
    /// The commit's tree: equal trees hold the same files.
    #[serde(default)]
    pub tree: Option<String>,
    pub end: End,
    /// Seconds since 1970.
    pub started: u64,
    pub ended: u64,
}

/// One job of a sampled run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobRow {
    pub run: u64,
    pub workflow: String,
    pub seconds: u64,
    /// List price of a minute, in dollars; 0 on the owner's own machines.
    pub rate: f64,
}

/// What a workflow costs, on average, each time it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost {
    /// Minutes billed: each job rounds up to a whole one.
    pub billed: f64,
    /// Minutes used.
    pub used: f64,
    pub dollars: f64,
}

/// The average cost per run of each workflow, from a sample of runs with
/// their jobs. `sampled` holds the runs that were looked at, with or without
/// jobs.
pub fn costs(jobs: &[JobRow], sampled: &[(u64, String)]) -> BTreeMap<String, Cost> {
    let mut runs: BTreeMap<&str, HashSet<u64>> = BTreeMap::new();
    for (id, workflow) in sampled {
        runs.entry(workflow).or_default().insert(*id);
    }
    let mut out: BTreeMap<String, Cost> = BTreeMap::new();
    for j in jobs {
        if j.rate == 0.0 {
            continue; // On the owner's own machine: nobody bills it.
        }
        let c = out.entry(j.workflow.clone()).or_default();
        let billed = j.seconds.div_ceil(60).max(1) as f64;
        c.billed += billed;
        c.used += j.seconds as f64 / 60.0;
        c.dollars += billed * j.rate;
    }
    for (workflow, c) in &mut out {
        let n = runs.get(workflow.as_str()).map_or(1, HashSet::len).max(1) as f64;
        c.billed /= n;
        c.used /= n;
        c.dollars /= n;
    }
    out
}

/// What to do with a workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Advice {
    /// Run it every few hours.
    Less,
    /// It earns its place.
    Keep,
    /// Too few runs to tell.
    TooFew,
    /// It does something besides checking, or might.
    Acts,
    /// It runs so rarely that a schedule would hardly save, or cost more.
    Rare,
    /// It isn't started by pushes or pull requests.
    NotPerPush,
}

/// One workflow's record.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub workflow: String,
    /// Runs that were billed: all but the skipped ones.
    pub runs: usize,
    pub cancelled: usize,
    /// Failed runs, without those that passed on the same commit.
    pub failures: usize,
    /// Failed, and passed on the same commit in another run.
    pub flaky: usize,
    /// Failures on a commit where no workflow that keeps running on every
    /// push failed: found hours later if this one runs less.
    pub alone: usize,
    pub minutes: f64,
    pub dollars: f64,
    pub advice: Advice,
    /// Runs left with the advice followed.
    pub runs_after: usize,
    pub minutes_saved: f64,
    pub dollars_saved: f64,
}

/// The whole answer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    /// The days the history covers.
    pub days: u64,
    /// Hours between runs that the advice assumes.
    pub every_hours: u64,
    pub workflows: Vec<Row>,
    pub minutes: f64,
    pub dollars: f64,
    pub minutes_saved: f64,
    pub dollars_saved: f64,
    /// Of the workflows that stay: minutes spent on files that the same
    /// workflow had already passed on.
    pub repeated_minutes: f64,
    /// Of the workflows that stay: minutes billed but not used, because every
    /// job rounds up.
    pub rounding_minutes: f64,
}

/// Analyze a history of the last `days`. `acts` names workflows that do more
/// than check, or might.
pub fn analyze(
    runs: &[RunRow],
    costs: &BTreeMap<String, Cost>,
    acts: &BTreeSet<String>,
    days: u64,
    every_hours: u64,
) -> Report {
    // A schedule fires whether or not anybody pushed.
    let scheduled = (days * 24).div_ceil(every_hours.max(1)) as usize;
    let mut by: BTreeMap<&str, Vec<&RunRow>> = BTreeMap::new();
    for r in runs {
        if !matches!(r.end, End::Skipped | End::Other) {
            by.entry(&r.workflow).or_default().push(r);
        }
    }
    // By event too: a pull request's run tests the merge with its base, a push
    // the commit itself.
    let passed: HashSet<(&str, &str, &str)> = runs
        .iter()
        .filter(|r| r.end == End::Passed)
        .map(|r| (r.workflow.as_str(), r.commit.as_str(), r.event.as_str()))
        .collect();
    // Commits each workflow failed on, for good.
    let failed: BTreeMap<&str, Vec<&str>> = by
        .iter()
        .map(|(w, rs)| {
            let commits = rs
                .iter()
                .filter(|r| {
                    r.end == End::Failed
                        && !passed.contains(&(w, r.commit.as_str(), r.event.as_str()))
                })
                .map(|r| r.commit.as_str())
                .collect();
            (*w, commits)
        })
        .collect();

    let mut advice: BTreeMap<&str, Advice> = by
        .iter()
        .map(|(w, rs)| (*w, first_advice(w, rs, acts, scheduled)))
        .collect();
    // Who catches what depends on which others still run every time, so go
    // on until nobody else has to stay. Each round only adds to `Keep`.
    // Only one that runs on every push finds a failure as early.
    let prompt: HashSet<&str> = by
        .iter()
        .filter(|(_, rs)| per_push(rs))
        .map(|(w, _)| *w)
        .collect();
    let alone = loop {
        let caught: HashSet<&str> = advice
            .iter()
            .filter(|(w, a)| **a != Advice::Less && prompt.contains(*w))
            .flat_map(|(w, _)| failed[w].iter().copied())
            .collect();
        let alone: BTreeMap<&str, usize> = failed
            .iter()
            .map(|(w, commits)| {
                let mine = commits.iter().filter(|c| match advice[w] {
                    Advice::Less => !caught.contains(*c),
                    _ => !failed
                        .iter()
                        .any(|(o, cs)| o != w && prompt.contains(o) && cs.contains(c)),
                });
                (*w, mine.collect::<HashSet<_>>().len())
            })
            .collect();
        // One at a time: of two that catch the same, only one has to stay, the
        // one that catches more or else costs less.
        let price = |w: &str| costs.get(w).map_or(0.0, |c| c.billed) * by[w].len() as f64;
        let back = advice
            .iter()
            .filter(|(w, a)| **a == Advice::Less && alone[*w] * RARELY > finished(&by[*w]))
            .map(|(w, _)| *w)
            .max_by(|a, b| {
                alone[a]
                    .cmp(&alone[b])
                    .then_with(|| price(b).total_cmp(&price(a)))
            });
        match back {
            Some(w) => advice.insert(w, Advice::Keep),
            None => break alone,
        };
    };

    let mut rows = Vec::new();
    let (mut repeated, mut rounding) = (0.0, 0.0);
    for (w, rs) in &by {
        let cost = costs.get(*w).copied().unwrap_or_default();
        let n = rs.len();
        let advice = advice[w];
        let runs_after = if advice == Advice::Less {
            scheduled
        } else {
            repeated += repeats(rs) as f64 * cost.billed;
            rounding += n as f64 * (cost.billed - cost.used);
            n
        };
        let fewer = (n - runs_after) as f64;
        rows.push(Row {
            workflow: w.to_string(),
            runs: n,
            cancelled: rs.iter().filter(|r| r.end == End::Cancelled).count(),
            failures: failed[w].len(),
            flaky: rs.iter().filter(|r| r.end == End::Failed).count() - failed[w].len(),
            alone: alone[w],
            minutes: n as f64 * cost.billed,
            dollars: n as f64 * cost.dollars,
            advice,
            runs_after,
            minutes_saved: fewer * cost.billed,
            dollars_saved: fewer * cost.dollars,
        });
    }
    rows.sort_by(|a, b| {
        b.minutes
            .total_cmp(&a.minutes)
            .then_with(|| a.workflow.cmp(&b.workflow))
    });
    let sum = |f: fn(&Row) -> f64| rows.iter().map(f).sum::<f64>();
    Report {
        days,
        every_hours,
        minutes: sum(|r| r.minutes),
        dollars: sum(|r| r.dollars),
        minutes_saved: sum(|r| r.minutes_saved),
        dollars_saved: sum(|r| r.dollars_saved),
        repeated_minutes: repeated,
        rounding_minutes: rounding,
        workflows: rows,
    }
}

/// What a workflow's own record says, before looking at the others.
fn first_advice(
    workflow: &str,
    runs: &[&RunRow],
    acts: &BTreeSet<String>,
    scheduled: usize,
) -> Advice {
    if acts.contains(workflow) {
        Advice::Acts
    } else if !per_push(runs) {
        Advice::NotPerPush
    } else if finished(runs) < MIN_RUNS {
        Advice::TooFew
    } else if scheduled * 4 > runs.len() * 3 {
        Advice::Rare
    } else {
        Advice::Less
    }
}

/// Runs that could find something: a cancelled one could not.
fn finished(runs: &[&RunRow]) -> usize {
    runs.iter().filter(|r| r.end != End::Cancelled).count()
}

/// Whether pushes and pull requests start most of its runs.
fn per_push(runs: &[&RunRow]) -> bool {
    let pushed = runs.iter().filter(|r| {
        matches!(
            r.event.as_str(),
            "push" | "pull_request" | "pull_request_target" | "merge_group"
        )
    });
    pushed.count() * 2 >= runs.len()
}

/// Runs on files the workflow had already passed on when they started.
fn repeats(runs: &[&RunRow]) -> usize {
    let mut passed: HashMap<&str, u64> = HashMap::new();
    for r in runs.iter().filter(|r| r.end == End::Passed) {
        if let Some(t) = &r.tree {
            let at = passed.entry(t).or_insert(r.ended);
            *at = r.ended.min(*at);
        }
    }
    runs.iter()
        .filter(|r| {
            let tree = r.tree.as_deref();
            tree.and_then(|t| passed.get(t))
                .is_some_and(|at| *at <= r.started)
        })
        .count()
}

/// Whether a workflow file does more than check, or might: it can write
/// somewhere, sign in elsewhere, use a secret, or name a deployment
/// environment. One without a `permissions` block has whatever the repository
/// gives, so it might. Reads words, not YAML: a mention too many only keeps a
/// workflow as it is.
pub fn does_more_than_check(yaml: &str) -> bool {
    let mut limited = false;
    for line in yaml.lines() {
        // For the whole file: a block in one job leaves the others open.
        limited |= line.starts_with("permissions:");
        let line = line.split(" #").next().unwrap_or(line).trim();
        if line.starts_with('#') {
            continue;
        }
        let words = line.replace("secrets.GITHUB_TOKEN", "");
        let mut words = words.split(|c: char| !(c.is_ascii_alphanumeric() || "-_".contains(c)));
        if words.any(|w| matches!(w, "write" | "write-all" | "secrets" | "environment")) {
            return true;
        }
    }
    !limited
}

/// List price of a runner's minute, in dollars, from the job's labels: GitHub's
/// prices for its hosted runners as of December 2026
/// (<https://docs.github.com/en/billing/reference/actions-runner-pricing>).
/// Larger machines count as the standard one. `None` for self-hosted runners and
/// for labels that name none of GitHub's systems, which are mostly self-hosted
/// too: a total can be too low but not too high.
pub fn rate(labels: &[&str]) -> Option<f64> {
    let labels: Vec<String> = labels.iter().map(|l| l.to_lowercase()).collect();
    let has = |s: &str| labels.iter().any(|l| l.contains(s));
    if has("self-hosted") {
        return None;
    }
    Some(if has("macos") {
        0.062
    } else if has("windows") {
        0.010
    } else if has("ubuntu-slim") {
        0.002
    } else if has("-arm") {
        0.005
    } else if has("ubuntu") {
        0.006
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3600;

    /// `n` passing runs, one an hour, each on its own commit `c<i>`.
    fn hourly(workflow: &str, n: u64) -> Vec<RunRow> {
        (0..n)
            .map(|i| RunRow {
                id: i,
                workflow: workflow.into(),
                event: "push".into(),
                commit: format!("c{i}"),
                tree: Some(format!("t{i}")),
                end: End::Passed,
                started: i * HOUR,
                ended: i * HOUR + 60,
            })
            .collect()
    }

    fn fail(runs: &mut [RunRow], at: &[usize]) {
        for i in at {
            runs[*i].end = End::Failed;
        }
    }

    fn cost(names: &[&str]) -> BTreeMap<String, Cost> {
        let c = Cost {
            billed: 10.0,
            used: 9.0,
            dollars: 0.06,
        };
        names.iter().map(|n| (n.to_string(), c)).collect()
    }

    fn row<'a>(r: &'a Report, w: &str) -> &'a Row {
        r.workflows.iter().find(|x| x.workflow == w).unwrap()
    }

    #[test]
    fn a_workflow_that_finds_nothing_new_runs_less() {
        let mut ci = hourly("ci", 240);
        fail(&mut ci, &[5, 50, 100, 150]);
        let mut slow = hourly("slow", 240);
        fail(&mut slow, &[50, 200]);
        let runs = [ci, slow].concat();
        let r = analyze(&runs, &cost(&["ci", "slow"]), &BTreeSet::new(), 10, 6);
        let ci = row(&r, "ci");
        assert_eq!((ci.advice, ci.failures, ci.alone), (Advice::Keep, 4, 3));
        assert_eq!(ci.minutes_saved, 0.0);
        let slow = row(&r, "slow");
        assert_eq!(
            (slow.advice, slow.failures, slow.alone),
            (Advice::Less, 2, 1)
        );
        assert_eq!(slow.runs_after, 40);
        assert_eq!(slow.minutes_saved, 2000.0);
        assert_eq!((r.minutes, r.minutes_saved), (4800.0, 2000.0));
        assert_eq!(r.rounding_minutes, 240.0);
    }

    #[test]
    fn of_two_that_catch_the_same_one_stays() {
        // Each fails only where the other does, so each alone looks useless.
        let mut a = hourly("a", 200);
        let mut b = hourly("b", 200);
        fail(&mut a, &[1, 2, 3, 4, 5]);
        fail(&mut b, &[1, 2, 3, 4, 5]);
        let mut costs = cost(&["a", "b"]);
        costs.get_mut("b").unwrap().billed = 2.0;
        let r = analyze(&[a, b].concat(), &costs, &BTreeSet::new(), 10, 6);
        assert_eq!(row(&r, "a").advice, Advice::Less);
        assert_eq!(row(&r, "a").alone, 0, "b stays and catches them all");
        assert_eq!(row(&r, "b").advice, Advice::Keep, "the cheaper one");
    }

    #[test]
    fn advice_needs_evidence() {
        let mut nightly = hourly("nightly", 100);
        nightly.iter_mut().for_each(|r| r.event = "schedule".into());
        let runs = [hourly("new", 10), hourly("deploy", 100), nightly].concat();
        let acts = BTreeSet::from(["deploy".to_string()]);
        let r = analyze(&runs, &cost(&["new", "deploy", "nightly"]), &acts, 10, 6);
        assert_eq!(row(&r, "new").advice, Advice::TooFew);
        assert_eq!(row(&r, "deploy").advice, Advice::Acts);
        assert_eq!(row(&r, "nightly").advice, Advice::NotPerPush);
        assert_eq!(r.minutes_saved, 0.0);
    }

    #[test]
    fn a_schedule_has_a_price_too() {
        // 40 runs in 10 days are as many as a run every 6 hours.
        let runs = hourly("ci", 40);
        let at = |every| analyze(&runs, &cost(&["ci"]), &BTreeSet::new(), 10, every);
        assert_eq!(row(&at(6), "ci").advice, Advice::Rare);
        assert_eq!(at(6).minutes_saved, 0.0);
        let daily = at(24);
        assert_eq!(row(&daily, "ci").runs_after, 10);
        assert_eq!(daily.minutes_saved, 300.0);
    }

    #[test]
    fn a_nightly_run_does_not_cover_for_one_on_every_push() {
        let mut ci = hourly("ci", 240);
        fail(&mut ci, &[1, 2, 3, 4, 5]);
        let mut nightly = hourly("nightly", 240);
        fail(&mut nightly, &[1, 2, 3, 4, 5]);
        nightly.iter_mut().for_each(|r| r.event = "schedule".into());
        let runs = [ci, nightly].concat();
        let r = analyze(&runs, &cost(&["ci", "nightly"]), &BTreeSet::new(), 10, 6);
        assert_eq!(row(&r, "ci").advice, Advice::Keep);
        assert_eq!(row(&r, "ci").alone, 5);
    }

    #[test]
    fn cancelled_runs_are_no_evidence() {
        let mut runs = hourly("ci", 500);
        fail(&mut runs, &[1, 2, 3, 4, 5]);
        runs[100..].iter_mut().for_each(|r| r.end = End::Cancelled);
        let r = analyze(&runs, &cost(&["ci"]), &BTreeSet::new(), 10, 6);
        assert_eq!(row(&r, "ci").advice, Advice::Keep, "5 of 100 finished runs");
    }

    #[test]
    fn a_push_that_passed_does_not_excuse_the_pull_request() {
        let push = hourly("ci", 100);
        let mut pr = hourly("ci", 100);
        pr.iter_mut().for_each(|r| r.event = "pull_request".into());
        fail(&mut pr, &[1, 2, 3, 4, 5]);
        let r = analyze(
            &[push, pr].concat(),
            &cost(&["ci"]),
            &BTreeSet::new(),
            10,
            6,
        );
        let ci = row(&r, "ci");
        assert_eq!((ci.failures, ci.flaky, ci.advice), (5, 0, Advice::Keep));
    }

    #[test]
    fn flaky_failures_cancelled_and_repeated_runs() {
        let mut runs = hourly("ci", 100);
        fail(&mut runs, &[1, 2, 3, 4, 5]);
        // Commit c1 failed once and passed in another run.
        runs[10].commit = "c1".into();
        // The same files as run 11, later; and run 13 began before 12 ended.
        runs[20].tree = Some("t11".into());
        runs[12].ended = runs[13].started + 1;
        runs[13].tree = Some("t12".into());
        runs[30].end = End::Cancelled;
        runs[31].end = End::Skipped;
        let r = analyze(&runs, &cost(&["ci"]), &BTreeSet::new(), 10, 6);
        let ci = row(&r, "ci");
        assert_eq!((ci.runs, ci.cancelled), (99, 1));
        assert_eq!((ci.failures, ci.flaky), (4, 1));
        assert_eq!(r.repeated_minutes, 10.0);
    }

    #[test]
    fn costs_round_each_job_up_and_average_over_runs() {
        let job = |run, seconds, rate| JobRow {
            run,
            workflow: "ci".into(),
            seconds,
            rate,
        };
        let sampled = [(1, "ci".to_string()), (2, "ci".to_string())];
        let c = costs(
            &[job(1, 61, 0.006), job(1, 0, 0.0), job(2, 60, 0.01)],
            &sampled,
        )["ci"];
        assert_eq!(c.billed, 1.5, "the job at no price isn't billed");
        assert!((c.used - 121.0 / 120.0).abs() < 1e-9);
        assert!((c.dollars - 0.011).abs() < 1e-9);
    }

    #[test]
    fn workflows_that_write_are_recognized() {
        let read = "permissions:\n  contents: read\n";
        assert!(!does_more_than_check(read));
        assert!(
            does_more_than_check("jobs: {}\n"),
            "whatever the repository gives"
        );
        assert!(does_more_than_check("permissions: write-all\n"));
        assert!(does_more_than_check(
            "jobs:\n  a:\n    permissions:\n      contents: read\n  b: {}\n"
        ));
        for (more, acts) in [
            ("permissions: {contents: write, id-token: write}\n", true),
            ("  checks: \"write\" # why\n", true),
            ("  id-token: write\n", true),
            ("    environment: production\n", true),
            ("  T: ${{ secrets.NPM_TOKEN }}\n", true),
            ("  T: ${{ secrets['NPM_TOKEN'] }}\n", true),
            ("    secrets: inherit\n", true),
            ("  T: ${{ secrets.GITHUB_TOKEN }}\n", false),
            ("  # uses secrets.NPM_TOKEN\n", false),
        ] {
            let yaml = &format!("{read}{more}");
            assert_eq!(does_more_than_check(yaml), acts, "{yaml}");
        }
    }

    #[test]
    fn rates_follow_the_labels() {
        assert_eq!(rate(&["ubuntu-latest"]), Some(0.006));
        assert_eq!(rate(&["macos-15"]), Some(0.062));
        assert_eq!(rate(&["windows-latest"]), Some(0.010));
        assert_eq!(rate(&["ubuntu-24.04-arm"]), Some(0.005));
        assert_eq!(rate(&["self-hosted", "Linux"]), None);
        assert_eq!(rate(&["arc-runner-set"]), None);
    }
}
