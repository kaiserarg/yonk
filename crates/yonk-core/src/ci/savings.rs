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
//! history is short, when it caught something by itself more than rarely, when
//! it does more than check (it deploys, publishes or writes), or when it reads
//! the pull request it runs for.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

pub mod landing;

/// Fewest commits with a finished run before a workflow's record says anything:
/// with fewer, "at most one in a hundred" can't be told.
pub const MIN_COMMITS: usize = 100;

/// A workflow is worth running every time if it alone caught a failure in more
/// than one of this many commits.
pub const RARELY: usize = 100;

/// How many finished runs before and after a failure tell whether the workflow
/// worked at the time.
const NEAR: usize = 5;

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
    /// Minutes billed for a run that wasn't cancelled, as scheduled ones are.
    pub full_billed: f64,
    pub full_dollars: f64,
}

/// The average cost per run of each workflow, from a sample of runs with
/// their jobs. `sampled` holds the runs that were looked at, with or without
/// jobs, and `runs` says which of them were cancelled.
pub fn costs(
    jobs: &[JobRow],
    sampled: &[(u64, String)],
    runs: &[RunRow],
) -> BTreeMap<String, Cost> {
    let cancelled: HashSet<u64> = runs
        .iter()
        .filter(|r| r.end == End::Cancelled)
        .map(|r| r.id)
        .collect();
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
        if !cancelled.contains(&j.run) {
            c.full_billed += billed;
            c.full_dollars += billed * j.rate;
        }
    }
    for (workflow, c) in &mut out {
        let ids = runs.get(workflow.as_str());
        let n = ids.map_or(1, HashSet::len).max(1) as f64;
        c.billed /= n;
        c.used /= n;
        c.dollars /= n;
        let full = ids.map_or(0, |ids| ids.difference(&cancelled).count());
        if full == 0 {
            // Only cancelled ones were seen: a full run costs no less.
            (c.full_billed, c.full_dollars) = (c.billed, c.dollars);
        } else {
            c.full_billed /= full as f64;
            c.full_dollars /= full as f64;
        }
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
    /// It reads the push or pull request that started it, which a scheduled run
    /// doesn't have.
    Event,
    /// Its file is gone, disabled or can't be read.
    Unread,
    /// GitHub bills nothing for it.
    Free,
    /// A schedule would hardly save, or cost more.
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

/// What the workflow files say. A workflow in none of the sets only checks and
/// runs on pushes or pull requests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Files {
    /// Does more than check, or might.
    pub acts: BTreeSet<String>,
    /// Reads the push or pull request that started it.
    pub event: BTreeSet<String>,
    /// Its file is gone, disabled or can't be read.
    pub unread: BTreeSet<String>,
    /// Its file no longer runs it on pushes or pull requests.
    pub moved: BTreeSet<String>,
}

impl Files {
    /// Read each workflow's file; `None` for one without a readable file.
    pub fn read(files: &BTreeMap<String, Option<String>>) -> Files {
        // The triggers of workflows that start when another one finishes.
        let followers: Vec<String> = files
            .values()
            .flatten()
            .map(|yaml| triggers(yaml))
            .filter(|on| on.contains("workflow_run"))
            .collect();
        let mut out = Files::default();
        for (path, yaml) in files {
            let Some(yaml) = yaml else {
                out.unread.insert(path.clone());
                continue;
            };
            let name = yaml.lines().find_map(|l| l.strip_prefix("name:"));
            let name = name.map_or("", |n| n.split(" #").next().unwrap_or(n).trim());
            let name = name.trim_matches(['"', '\'']);
            let name = if name.is_empty() { path } else { name };
            let stem = path.rsplit('/').next().unwrap_or(path);
            let stem = stem.split('.').next().unwrap_or(stem);
            let followed = followers
                .iter()
                .any(|on| on.contains(name) || on.contains(stem));
            if does_more_than_check(yaml) || followed {
                out.acts.insert(path.clone());
            }
            if reads_event(yaml) {
                out.event.insert(path.clone());
            }
            if !words(&triggers(yaml)).any(on_push) {
                out.moved.insert(path.clone());
            }
        }
        out
    }
}

/// Analyze a history of the last `days`.
pub fn analyze(
    runs: &[RunRow],
    costs: &BTreeMap<String, Cost>,
    files: &Files,
    days: u64,
    every_hours: u64,
) -> Report {
    // A schedule fires whether or not anybody pushed.
    let scheduled = days.saturating_mul(24).div_ceil(every_hours.max(1)) as usize;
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

    let cost = |w: &str| costs.get(w).copied().unwrap_or_default();
    let mut advice: BTreeMap<&str, Advice> = by
        .iter()
        .map(|(w, rs)| (*w, first_advice(w, rs, files, &cost(w), scheduled)))
        .collect();
    // Who catches what depends on which others still run every time, so go
    // on until nobody else has to stay. Each round only adds to `Keep`.
    // Only one that still runs on every push finds a failure as early, and only
    // if it worked at the time: one that is red anyway tells nobody anything.
    let covers: BTreeMap<&str, HashSet<&str>> = by
        .iter()
        .filter(|(w, rs)| per_push(rs) && !files.unread.contains(**w) && !files.moved.contains(**w))
        .map(|(w, rs)| {
            let working = failed_while_working(rs);
            let commits = failed[w].iter().copied().filter(|c| working.contains(c));
            (*w, commits.collect())
        })
        .collect();
    let alone = loop {
        let alone: BTreeMap<&str, usize> = failed
            .iter()
            .map(|(w, commits)| {
                let mine = commits.iter().filter(|c| {
                    !covers
                        .iter()
                        .any(|(o, cs)| o != w && advice[o] != Advice::Less && cs.contains(*c))
                });
                (*w, mine.collect::<HashSet<_>>().len())
            })
            .collect();
        // One at a time: of two that catch the same, only one has to stay, the
        // one that catches more or else costs less.
        let price = |w: &str| cost(w).billed * by[w].len() as f64;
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
        let cost = cost(w);
        let n = rs.len();
        let advice = advice[w];
        let pushed = rs.iter().filter(|r| on_push(&r.event)).count();
        let runs_after = if advice == Advice::Less {
            scheduled + n - pushed // Those started by hand go on.
        } else {
            repeated += repeats(rs) as f64 * cost.billed;
            rounding += n as f64 * (cost.billed - cost.used);
            n
        };
        let saved = |all: f64, full: f64| match advice {
            Advice::Less => pushed as f64 * all - scheduled as f64 * full,
            _ => 0.0,
        };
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
            minutes_saved: saved(cost.billed, cost.full_billed),
            dollars_saved: saved(cost.dollars, cost.full_dollars),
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
    files: &Files,
    cost: &Cost,
    scheduled: usize,
) -> Advice {
    let pushed = runs.iter().filter(|r| on_push(&r.event)).count() as f64;
    // In minutes and in dollars: a cancelled run may never reach its macOS jobs.
    let hardly = |all: f64, full: f64| scheduled as f64 * full > pushed * all * 0.75;
    if files.unread.contains(workflow) {
        Advice::Unread
    } else if files.acts.contains(workflow) {
        Advice::Acts
    } else if !per_push(runs) || files.moved.contains(workflow) {
        Advice::NotPerPush
    } else if files.event.contains(workflow) {
        Advice::Event
    } else if cost.billed <= 0.0 {
        Advice::Free
    } else if finished(runs) < MIN_COMMITS {
        Advice::TooFew
    } else if hardly(cost.billed, cost.full_billed) || hardly(cost.dollars, cost.full_dollars) {
        Advice::Rare
    } else {
        Advice::Less
    }
}

/// Commits with a run that could find something: a cancelled one could not.
fn finished(runs: &[&RunRow]) -> usize {
    let finished = runs.iter().filter(|r| r.end != End::Cancelled);
    finished
        .map(|r| r.commit.as_str())
        .collect::<HashSet<_>>()
        .len()
}

/// Whether pushes and pull requests start most of its runs.
fn per_push(runs: &[&RunRow]) -> bool {
    runs.iter().filter(|r| on_push(&r.event)).count() * 2 >= runs.len()
}

fn on_push(event: &str) -> bool {
    matches!(
        event,
        "push" | "pull_request" | "pull_request_target" | "merge_group"
    )
}

/// Commits a workflow failed on while it worked: at least half of the runs just
/// before and after that one passed.
fn failed_while_working<'a>(runs: &[&'a RunRow]) -> HashSet<&'a str> {
    let mut runs: Vec<&RunRow> = runs
        .iter()
        .copied()
        .filter(|r| r.end != End::Cancelled)
        .collect();
    runs.sort_by_key(|r| (r.started, r.id));
    let mut out = HashSet::new();
    for (i, r) in runs.iter().enumerate() {
        let near = &runs[i.saturating_sub(NEAR)..runs.len().min(i + NEAR + 1)];
        let passed = near.iter().filter(|r| r.end == End::Passed).count();
        if r.end == End::Failed && passed * 2 >= near.len() - 1 && passed > 0 {
            out.insert(r.commit.as_str());
        }
    }
    out
}

/// Runs on files the workflow had already passed on when they started. Pushes
/// only: a pull request's run tests the merge with a base that may have moved.
fn repeats(runs: &[&RunRow]) -> usize {
    let mut passed: HashMap<&str, u64> = HashMap::new();
    for r in runs
        .iter()
        .filter(|r| r.end == End::Passed && r.event == "push")
    {
        if let Some(t) = &r.tree {
            let at = passed.entry(t).or_insert(r.ended);
            *at = r.ended.min(*at);
        }
    }
    runs.iter()
        .filter(|r| {
            let tree = r.tree.as_deref().filter(|_| r.event == "push");
            tree.and_then(|t| passed.get(t))
                .is_some_and(|at| *at <= r.started)
        })
        .count()
}

/// Whether a workflow file does more than check, or might: it can write
/// somewhere, sign in elsewhere, use a secret, name a deployment environment,
/// keep what it built, or call another workflow file. One without a `permissions` block has whatever the repository
/// gives, so it might. Reads words, not YAML: a mention too many only keeps a
/// workflow as it is.
pub fn does_more_than_check(yaml: &str) -> bool {
    let mut limited = false;
    for line in yaml.lines() {
        // For the whole file: a block in one job leaves the others open.
        limited |= line.starts_with("permissions:");
        // Not a comment after something else: in a script, `#` may be in quotes.
        if line.trim_start().starts_with('#') {
            continue;
        }
        let calls = line.contains("uses:") && line.contains(".github/workflows/");
        if calls || line.contains("upload-artifact") {
            return true;
        }
        let line = line.replace("secrets.GITHUB_TOKEN", "");
        if words(&line).any(|w| matches!(w, "write" | "write-all" | "secrets" | "environment")) {
            return true;
        }
    }
    !limited
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || "-_".contains(c)))
}

/// The `on:` block of a workflow file, without comments.
fn triggers(yaml: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in yaml.lines() {
        let line = line.split(" #").next().unwrap_or(line);
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        // A list may stand as far left as its key.
        if !line.starts_with([' ', '\t', '-', ']', '}']) {
            inside = ["on:", "\"on\":", "'on':"]
                .iter()
                .any(|k| line.starts_with(k));
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Whether a workflow uses the push or pull request that started it, other than
/// to name its `concurrency` group: a scheduled run has none, so it would skip
/// jobs or find nothing. Also one that starts when a title or label changes:
/// it looks at those, and passes on the same commit once they are right.
fn reads_event(yaml: &str) -> bool {
    let on = triggers(yaml);
    let about = ["pull_request_target", "edited", "labeled", "unlabeled"];
    if words(&on).any(|w| about.contains(&w)) {
        return true;
    }
    yaml.lines().any(|line| {
        let line = line.trim_start();
        let group = ["#", "group:", "cancel-in-progress:", "concurrency:"];
        !group.iter().any(|k| line.starts_with(k))
            && [
                "github.event", // and `github.event_name`
                "github.base_ref",
                "github.head_ref",
                "GITHUB_BASE_REF",
                "GITHUB_HEAD_REF",
                "GITHUB_EVENT_",
                "context.payload",
                "context.issue",
                "context.eventName",
                "...HEAD",
                // Actions and permissions that are about the pull request.
                "pull-request",
                "dependency-review",
                "paths-filter",
                "changed-files",
                "commitlint",
            ]
            .iter()
            .any(|k| line.contains(k))
    })
}

/// List price of a runner's minute, in dollars, from the job's labels: GitHub's
/// prices for its hosted runners as of December 2026
/// (<https://docs.github.com/en/billing/reference/actions-runner-pricing>).
/// Larger machines count as the standard one. `None` for self-hosted runners and
/// for labels that don't begin like GitHub's own, which are another company's or
/// self-hosted: a total can be too low but not too high.
pub fn rate(labels: &[&str]) -> Option<f64> {
    let labels: Vec<String> = labels.iter().map(|l| l.to_lowercase()).collect();
    let has = |s: &str| labels.iter().any(|l| l.contains(s));
    let is = |s: &str| labels.iter().any(|l| l.starts_with(s));
    if has("self-hosted") {
        return None;
    }
    Some(if is("macos-") {
        0.062
    } else if is("windows-") {
        0.010
    } else if is("ubuntu-slim") {
        0.002
    } else if is("ubuntu-") && has("-arm") {
        0.005
    } else if is("ubuntu-") {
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
            full_billed: 10.0,
            full_dollars: 0.06,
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
        let r = analyze(&runs, &cost(&["ci", "slow"]), &Files::default(), 10, 6);
        let ci = row(&r, "ci");
        assert_eq!((ci.advice, ci.failures, ci.alone), (Advice::Keep, 4, 4));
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
        fail(&mut a, &[1, 20, 40, 60, 80]);
        fail(&mut b, &[1, 20, 40, 60, 80]);
        let mut costs = cost(&["a", "b"]);
        let c = costs.get_mut("b").unwrap();
        (c.billed, c.full_billed) = (2.0, 2.0);
        let r = analyze(&[a, b].concat(), &costs, &Files::default(), 10, 6);
        assert_eq!(row(&r, "a").advice, Advice::Less);
        assert_eq!(row(&r, "a").alone, 0, "b stays and catches them all");
        assert_eq!(row(&r, "b").advice, Advice::Keep, "the cheaper one");
    }

    #[test]
    fn advice_needs_evidence() {
        let mut nightly = hourly("nightly", 100);
        nightly.iter_mut().for_each(|r| r.event = "schedule".into());
        let runs = [hourly("new", 10), hourly("deploy", 100), nightly].concat();
        let files = Files {
            acts: BTreeSet::from(["deploy".to_string()]),
            ..Files::default()
        };
        let r = analyze(&runs, &cost(&["new", "deploy", "nightly"]), &files, 10, 6);
        assert_eq!(row(&r, "new").advice, Advice::TooFew);
        assert_eq!(row(&r, "deploy").advice, Advice::Acts);
        assert_eq!(row(&r, "nightly").advice, Advice::NotPerPush);
        assert_eq!(r.minutes_saved, 0.0);
    }

    #[test]
    fn a_schedule_has_a_price_too() {
        // 120 runs in 30 days are as many as a run every 6 hours.
        let runs = hourly("ci", 120);
        let at = |every| analyze(&runs, &cost(&["ci"]), &Files::default(), 30, every);
        assert_eq!(row(&at(6), "ci").advice, Advice::Rare);
        assert_eq!(at(6).minutes_saved, 0.0);
        let daily = at(24);
        assert_eq!(row(&daily, "ci").runs_after, 30);
        assert_eq!(daily.minutes_saved, 900.0);
    }

    #[test]
    fn a_nightly_run_does_not_cover_for_one_on_every_push() {
        let mut ci = hourly("ci", 240);
        fail(&mut ci, &[1, 2, 3, 4, 5]);
        let mut nightly = hourly("nightly", 240);
        fail(&mut nightly, &[1, 2, 3, 4, 5]);
        nightly.iter_mut().for_each(|r| r.event = "schedule".into());
        let runs = [ci, nightly].concat();
        let r = analyze(&runs, &cost(&["ci", "nightly"]), &Files::default(), 10, 6);
        assert_eq!(row(&r, "ci").advice, Advice::Keep);
        assert_eq!(row(&r, "ci").alone, 5);
    }

    #[test]
    fn cancelled_runs_are_no_evidence() {
        let mut runs = hourly("ci", 500);
        fail(&mut runs, &[1, 2, 3, 4, 5]);
        runs[100..].iter_mut().for_each(|r| r.end = End::Cancelled);
        let r = analyze(&runs, &cost(&["ci"]), &Files::default(), 10, 6);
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
            &Files::default(),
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
        let r = analyze(&runs, &cost(&["ci"]), &Files::default(), 10, 6);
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
        let mut runs = hourly("ci", 3);
        runs[2].end = End::Cancelled;
        let c = costs(
            &[job(1, 61, 0.006), job(1, 0, 0.0), job(2, 60, 0.01)],
            &sampled,
            &runs,
        )["ci"];
        assert_eq!(c.billed, 1.5, "the job at no price isn't billed");
        assert!((c.used - 121.0 / 120.0).abs() < 1e-9);
        assert!((c.dollars - 0.011).abs() < 1e-9);
        assert_eq!(c.full_billed, 2.0, "run 2 was cancelled");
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
            ("  - uses: actions/upload-artifact@v4\n", true),
            ("    uses: ./.github/workflows/deploy.yml\n", true),
            ("    paths: [.github/workflows/ci.yml]\n", false),
            ("  post \"build #1\" ${{ secrets.KEY }}\n", true),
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
        for other in [
            "arc-runner-set",
            "blacksmith-4vcpu-ubuntu-2204",
            "depot-ubuntu-22.04",
        ] {
            assert_eq!(rate(&[other]), None, "{other}");
        }
    }

    /// `ci` fails on every tenth commit, and so does what covers for it.
    fn covered_by(other: &str, fails: impl Fn(usize) -> bool) -> Vec<RunRow> {
        let mut ci = hourly("ci", 300);
        let tenth: Vec<usize> = (0..300).step_by(10).collect();
        fail(&mut ci, &tenth);
        let mut cover = hourly(other, 300);
        let at: Vec<usize> = (0..300).filter(|i| fails(*i)).collect();
        fail(&mut cover, &at);
        [ci, cover].concat()
    }

    #[test]
    fn a_workflow_that_is_red_anyway_covers_for_nobody() {
        let costs = cost(&["ci", "x"]);
        let files = |set: &[&str]| Files {
            acts: set.iter().map(|s| s.to_string()).collect(),
            ..Files::default()
        };
        let ci = |fails: fn(usize) -> bool| {
            let r = analyze(&covered_by("x", fails), &costs, &files(&["x"]), 14, 6);
            (row(&r, "ci").advice, row(&r, "ci").alone)
        };
        assert_eq!(ci(|i| i % 10 == 0), (Advice::Less, 0), "a working one does");
        assert_eq!(ci(|_| true), (Advice::Keep, 30), "always red");
        // Red for the first half: it covers only the failures after that.
        assert_eq!(ci(|i| i < 150 || i % 10 == 0), (Advice::Keep, 15));
    }

    #[test]
    fn a_workflow_that_left_covers_for_nobody() {
        let runs = covered_by("old", |i| i % 10 == 0);
        let old = BTreeSet::from(["old".to_string()]);
        let unread = Files {
            unread: old.clone(),
            ..Files::default()
        };
        let moved = Files {
            moved: old,
            ..Files::default()
        };
        for (files, advice) in [(unread, Advice::Unread), (moved, Advice::NotPerPush)] {
            let r = analyze(&runs, &cost(&["ci", "old"]), &files, 14, 6);
            assert_eq!(row(&r, "old").advice, advice);
            assert_eq!(row(&r, "ci").advice, Advice::Keep, "{advice:?}");
        }
    }

    #[test]
    fn a_scheduled_run_costs_as_much_as_a_finished_one() {
        let mut runs = hourly("ci", 200);
        runs[100..].iter_mut().for_each(|r| r.end = End::Cancelled);
        let mut costs = cost(&["ci"]);
        let c = costs.get_mut("ci").unwrap();
        (c.billed, c.full_billed) = (15.5, 30.0);
        // 120 runs of 30 minutes would cost more than these 200 did.
        let r = analyze(&runs, &costs, &Files::default(), 30, 6);
        assert_eq!(row(&r, "ci").advice, Advice::Rare);
        let r = analyze(&runs, &costs, &Files::default(), 30, 24);
        assert_eq!(r.minutes_saved, 200.0 * 15.5 - 30.0 * 30.0);
        // Fewer minutes, but dearer ones.
        costs.get_mut("ci").unwrap().full_dollars = 1.0;
        let r = analyze(&runs, &costs, &Files::default(), 30, 24);
        assert_eq!(row(&r, "ci").advice, Advice::Rare);
    }

    #[test]
    fn a_push_and_a_pull_request_on_one_commit_count_once() {
        let mut push = hourly("ci", 200);
        fail(&mut push, &[20, 60, 100, 140]);
        let mut pr = push.clone();
        pr.iter_mut().for_each(|r| r.event = "pull_request".into());
        let runs = [push, pr].concat();
        let r = analyze(&runs, &cost(&["ci"]), &Files::default(), 10, 6);
        let ci = row(&r, "ci");
        assert_eq!((ci.alone, ci.advice), (4, Advice::Keep), "2 in 100 commits");
    }

    #[test]
    fn runs_started_by_hand_go_on() {
        let mut runs = hourly("ci", 200);
        runs[150..]
            .iter_mut()
            .for_each(|r| r.event = "workflow_dispatch".into());
        let r = analyze(&runs, &cost(&["ci"]), &Files::default(), 10, 6);
        assert_eq!(row(&r, "ci").runs_after, 40 + 50);
        assert_eq!(r.minutes_saved, 1100.0);
    }

    #[test]
    fn checks_about_the_pull_request_are_recognized() {
        let on = "on: [push, pull_request]\n";
        for line in [
            "    if: github.event_name == 'pull_request'",
            "  - uses: dorny/paths-filter@v3",
            "  - uses: tj-actions/changed-files@v45",
            "  - uses: amannn/action-semantic-pull-request@v5",
            "  - run: echo ${{ toJSON(github.event) }}",
            "  - run: git diff origin/main...HEAD",
            "      script: core.info(context.payload.pull_request.title)",
        ] {
            assert!(reads_event(&format!("{on}{line}\n")), "{line}");
        }
        for on in [
            "on: pull_request_target\n",
            "on:\n  pull_request:\n    types: [opened, edited]\n",
        ] {
            assert!(reads_event(on), "{on}");
        }
        for line in [
            "  cancel-in-progress: ${{ github.event_name == 'pull_request' }}",
            "  - run: cargo test # edited",
        ] {
            assert!(!reads_event(&format!("{on}{line}\n")), "{line}");
        }
    }

    #[test]
    fn what_costs_nothing_stays() {
        let r = analyze(
            &hourly("ci", 300),
            &BTreeMap::new(),
            &Files::default(),
            10,
            6,
        );
        assert_eq!(row(&r, "ci").advice, Advice::Free);
    }

    #[test]
    fn files_say_what_a_schedule_would_break() {
        let read = "permissions:\n  contents: read\n";
        let file = |rest: &str| Some(format!("{read}{rest}"));
        let on = "on: [push, pull_request]\n";
        let files = BTreeMap::from([
            ("gone".to_string(), None),
            ("plain".into(), file("on:\n- push\njobs: {}\n")),
            ("group".into(), file(&format!("{on}concurrency:\n  group: ${{{{ github.event.pull_request.number }}}}\n"))),
            ("review".into(), file(&format!("{on}jobs:\n  a: git diff ${{{{ github.base_ref }}}}\n"))),
            ("build".into(), file(&format!("name: \"Build it\" # all\n{on}"))),
            ("ship".into(), file("on:\n  workflow_run:\n    workflows: [Build it, other]\n")),
            ("nightly".into(), file("\"on\":\n  schedule: # not on push\n    - cron: x\n  # push:\njobs:\n  push: {}\n")),
        ]);
        let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            Files::read(&files),
            Files {
                acts: set(&["build"]),
                event: set(&["review"]),
                unread: set(&["gone"]),
                moved: set(&["nightly", "ship"]),
            }
        );
    }
}
