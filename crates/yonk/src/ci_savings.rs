//! `yonk ci savings`: which GitHub Actions workflows cost a lot and catch
//! almost nothing by themselves.
//!
//! Reads the repository's run history with the `gh` command line tool (or a
//! file from `--save`), prices a sample of runs by their jobs, and leaves the
//! judgement to [`yonk_core::ci::savings`]. It changes nothing: it prints what
//! to run less often, what that saves, and what it would have found later.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use yonk_core::ci::savings::landing::{self, Head, Landings};
use yonk_core::ci::savings::{self, Advice, End, Files, JobRow, Report, Row, RunRow};

use crate::ci_per_landing;
use crate::gitread::git;
use crate::json_out;

/// GitHub lists at most this many runs for one search.
const LISTED: u64 = 1000;
const PAGE: u64 = 100;
/// The days of history it can read: GitHub keeps no more by default.
const DAYS: std::ops::RangeInclusive<u64> = 1..=90;
/// Requests at a time.
const PARALLEL: usize = 8;
/// The waits before a request that GitHub's server failed is sent again.
const WAITS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

#[derive(Args, Debug)]
pub struct SavingsArgs {
    /// The repository on GitHub (default: the one `origin` points to).
    #[arg(long, value_name = "OWNER/NAME")]
    pub github: Option<String>,
    /// How many days of runs to read.
    #[arg(long, value_name = "N", default_value_t = 14, value_parser = clap::value_parser!(u64).range(DAYS))]
    pub days: u64,
    /// Hours between runs of the workflows that catch almost nothing: 1, 2, 3, 4, 6, 8, 12 or 24.
    #[arg(long, value_name = "HOURS", default_value = "6", value_parser = every)]
    pub every: u64,
    /// Runs per workflow whose jobs are read to work out its cost.
    #[arg(long, value_name = "N", default_value_t = 40, value_parser = clap::value_parser!(u64).range(1..=100))]
    pub sample: u64,
    /// Compare the pull requests that landed before this day (UTC) with those from it on.
    #[arg(long, value_name = "YYYY-MM-DD", value_parser = ci_per_landing::date)]
    pub before: Option<u64>,
    /// Read the history from a file written by --save instead of GitHub.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["github", "save"])]
    pub from: Option<PathBuf>,
    /// Also write the history to a file.
    #[arg(long, value_name = "FILE")]
    pub save: Option<PathBuf>,
    /// Print one `yonk/ci-savings` JSON document (see `schemas/ci-savings.schema.json`).
    #[arg(long)]
    pub json: bool,
}

/// The steps a daily cron schedule can keep evenly.
fn every(text: &str) -> Result<u64, String> {
    let hours = text.parse().ok();
    hours
        .filter(|h| [1, 2, 3, 4, 6, 8, 12, 24].contains(h))
        .ok_or_else(|| "expected 1, 2, 3, 4, 6, 8, 12 or 24".to_string())
}

/// What `--save` writes.
#[derive(Debug, Serialize, Deserialize)]
struct History {
    /// The days asked for.
    days: u64,
    /// Each workflow file's text on the default branch; none for one that is
    /// gone, disabled or can't be read.
    files: BTreeMap<String, Option<String>>,
    runs: Vec<RunRow>,
    jobs: Vec<JobRow>,
    /// The runs whose jobs were read.
    sampled: Vec<(u64, String)>,
    /// Missing from a history saved by an older version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    landings: Option<Landings>,
}

pub fn run(dir: &Path, args: &SavingsArgs) -> Result<ExitCode> {
    let mut history: History = match &args.from {
        Some(file) => {
            let text = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
            serde_json::from_slice(&text)
                .with_context(|| format!("{} is not a history from --save", file.display()))?
        }
        None => fetch(dir, args)?,
    };
    if let Some(file) = &args.save {
        fs::write(file, serde_json::to_vec(&history)?)
            .with_context(|| format!("writing {}", file.display()))?;
    }
    if !DAYS.contains(&history.days) {
        bail!("{} days of history: expected 1 to 90", history.days);
    }
    if history.runs.is_empty() {
        bail!("no workflow runs in the last {} days", history.days);
    }
    for r in &history.runs {
        history.files.entry(r.workflow.clone()).or_default();
    }
    if args.before.is_some() && history.landings.is_none() {
        bail!("this history has no pull requests, which --before needs: save it again");
    }
    let costs = savings::costs(&history.jobs, &history.sampled, &history.runs);
    let files = Files::read(&history.files);
    let report = savings::analyze(&history.runs, &costs, &files, history.days, args.every);
    let per_landing = history
        .landings
        .as_ref()
        .map(|l| landing::per_landing(&history.runs, &costs, l, history.days, args.before));
    if args.json {
        let mut doc = serde_json::to_value(&report)?;
        if let (Some(part), Some(doc)) = (&per_landing, doc.as_object_mut()) {
            doc.insert("per_landing".into(), serde_json::to_value(part)?);
        }
        json_out::print(&json_out::stamp("ci-savings", doc));
    } else {
        print!("{}", text(&report));
        if let Some(part) = &per_landing {
            // The most runs of one workflow that the history has jobs of.
            let mut read: BTreeMap<&str, u64> = BTreeMap::new();
            for (_, workflow) in &history.sampled {
                *read.entry(workflow).or_default() += 1;
            }
            let sample = read.into_values().max().unwrap_or(0);
            print!("{}", ci_per_landing::text(part, args.before, sample));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn fetch(dir: &Path, args: &SavingsArgs) -> Result<History> {
    let repo = match &args.github {
        Some(r) => r.clone(),
        None => {
            let url = git(dir, &["remote", "get-url", "origin"])
                .context("no `origin` remote: name the repository with --github owner/name")?;
            slug(url.trim()).context(
                "`origin` is not on GitHub: name the repository with --github owner/name",
            )?
        }
    };
    if !is_slug(&repo) {
        bail!("`{repo}` is not a repository: expected owner/name");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("the clock is set before 1970")?
        .as_secs();
    eprintln!("reading {} days of workflow runs of {repo}", args.days);
    // Days first; a day with too many runs is split until all are listed.
    let mut spans: Vec<(u64, u64)> = (0..args.days)
        .map(|d| (now - (d + 1) * 86_400 + 1, now - d * 86_400))
        .collect();
    let mut runs: BTreeMap<u64, RunRow> = BTreeMap::new();
    let mut heads: BTreeMap<u64, Head> = BTreeMap::new();
    while !spans.is_empty() {
        let firsts = parallel(&spans, |s| page(&repo, *s, 1))?;
        let mut rest = Vec::new();
        let mut split = Vec::new();
        for (span, (total, rows)) in spans.iter().zip(firsts) {
            let (from, to) = *span;
            if total > LISTED && to > from {
                let mid = from + (to - from) / 2;
                split.extend([(from, mid), (mid + 1, to)]);
                continue;
            }
            for (run, head) in rows {
                heads.insert(run.id, head);
                runs.insert(run.id, run);
            }
            rest.extend((2..=total.min(LISTED).div_ceil(PAGE)).map(|p| (*span, p)));
        }
        for (_, rows) in parallel(&rest, |(span, p)| page(&repo, *span, *p))? {
            for (run, head) in rows {
                heads.insert(run.id, head);
                runs.insert(run.id, run);
            }
        }
        spans = split;
    }
    let runs: Vec<RunRow> = runs.into_values().collect();
    let sampled = sample(&runs, args.sample as usize);
    eprintln!("{} runs; reading the jobs of {}", runs.len(), sampled.len());
    let jobs = parallel(&sampled, |(id, w)| jobs(&repo, *id, w))?.concat();
    let names: BTreeSet<String> = runs.iter().map(|r| r.workflow.clone()).collect();
    let names: Vec<String> = names.into_iter().collect();
    let off = disabled(&repo)?;
    let texts = parallel(&names, |w| {
        Ok((!off.contains(w)).then(|| file(&repo, w)).flatten())
    })?;
    let since = now.saturating_sub(args.days * 86_400);
    let (main, pulls) = ci_per_landing::pulls(&repo, since)?;
    Ok(History {
        landings: Some(Landings {
            repo,
            main,
            until: now,
            heads,
            pulls,
        }),
        days: args.days,
        files: names.into_iter().zip(texts).collect(),
        runs,
        jobs,
        sampled,
    })
}

/// Up to `n` billed runs of each workflow, spread evenly over its history.
fn sample(runs: &[RunRow], n: usize) -> Vec<(u64, String)> {
    let mut by: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
    for r in runs {
        if !matches!(r.end, End::Skipped | End::Other) {
            by.entry(&r.workflow).or_default().push(r.id);
        }
    }
    by.into_iter()
        .flat_map(|(w, ids)| {
            let take = n.min(ids.len());
            (0..take)
                .map(|i| (ids[i * ids.len() / take], w.to_string()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `f` of each item, several at a time, in order.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Result<R> + Sync) -> Result<Vec<R>> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|s| {
        for _ in 0..PARALLEL.min(items.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                let r = f(item);
                if r.is_err() {
                    next.store(items.len(), Ordering::Relaxed);
                }
                done.lock().unwrap_or_else(|e| e.into_inner()).push((i, r));
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

pub(crate) fn api(path: &str) -> Result<Value> {
    serde_json::from_slice(&gh(&[path])?).with_context(|| format!("gh api {path}: not JSON"))
}

/// The workflows that are turned off on GitHub.
fn disabled(repo: &str) -> Result<HashSet<String>> {
    let mut out = HashSet::new();
    for page in 1.. {
        let doc = api(&format!(
            "repos/{repo}/actions/workflows?per_page={PAGE}&page={page}"
        ))?;
        let rows = doc["workflows"].as_array().into_iter().flatten();
        out.extend(
            rows.filter(|w| w["state"] != "active")
                .filter_map(|w| w["path"].as_str().map(str::to_string)),
        );
        if doc["total_count"].as_u64().unwrap_or(0) <= page * PAGE {
            break;
        }
    }
    Ok(out)
}

/// A file on the repository's default branch.
fn file(repo: &str, path: &str) -> Option<String> {
    // `dynamic/...` names GitHub's own workflows, which have no file.
    if !path.starts_with(".github/workflows/") {
        return None;
    }
    let raw = "Accept: application/vnd.github.raw+json";
    let text = gh(&["-H", raw, &format!("repos/{repo}/contents/{path}")]).ok()?;
    String::from_utf8(text).ok()
}

/// The output of `gh api <args>`, which only reads. An error of GitHub's server
/// passes most of the time, so that request is sent again a few times.
fn gh(args: &[&str]) -> Result<Vec<u8>> {
    let mut waits = WAITS.iter();
    loop {
        let out = Command::new("gh")
            .arg("api")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .context("running `gh` (https://cli.github.com; sign in with `gh auth login`)")?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        let err = String::from_utf8_lossy(&out.stderr);
        match waits.next() {
            Some(wait) if server_error(&err) => std::thread::sleep(*wait),
            _ => bail!("gh api {}: {}", args.join(" "), err.trim()),
        }
    }
}

/// Whether `gh` says that GitHub answered with a 5xx status: it writes
/// `gh: Server Error (HTTP 502)`, or `gh: HTTP 502` without a message.
fn server_error(err: &str) -> bool {
    err.split("HTTP ").skip(1).any(|rest| {
        let status: String = rest.chars().take_while(char::is_ascii_digit).collect();
        status.len() == 3 && status.starts_with('5')
    })
}

/// One page of the runs created in a span: how many there are, and these.
fn page(repo: &str, (from, to): (u64, u64), page: u64) -> Result<(u64, Vec<(RunRow, Head)>)> {
    let doc = api(&format!(
        "repos/{repo}/actions/runs?per_page={PAGE}&page={page}&created={}..{}",
        rfc3339(from),
        rfc3339(to)
    ))?;
    let rows = doc["workflow_runs"].as_array().into_iter().flatten();
    Ok((
        doc["total_count"].as_u64().unwrap_or(0),
        rows.filter_map(|r| Some((run_row(r)?, run_head(r))))
            .collect(),
    ))
}

fn run_row(r: &Value) -> Option<RunRow> {
    let text = |k: &str| r[k].as_str().map(str::to_string);
    Some(RunRow {
        id: r["id"].as_u64()?,
        // `path@ref` for a workflow that another repository requires.
        workflow: text("path")?.split('@').next()?.to_string(),
        event: text("event")?,
        commit: text("head_sha")?,
        tree: r["head_commit"]["tree_id"].as_str().map(str::to_string),
        end: match r["conclusion"].as_str() {
            Some("success") => End::Passed,
            Some("failure" | "timed_out") => End::Failed,
            Some("cancelled") => End::Cancelled,
            Some("skipped") => End::Skipped,
            _ => End::Other,
        },
        started: from_rfc3339(r["run_started_at"].as_str()?)?,
        ended: from_rfc3339(r["updated_at"].as_str()?)?,
    })
}

fn run_head(r: &Value) -> Head {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    Head {
        branch: text(&r["head_branch"]),
        repo: text(&r["head_repository"]["full_name"]),
        attempt: r["run_attempt"].as_u64().unwrap_or(1),
        created: r["created_at"]
            .as_str()
            .or_else(|| r["run_started_at"].as_str())
            .and_then(from_rfc3339)
            .unwrap_or(0),
    }
}

fn jobs(repo: &str, run: u64, workflow: &str) -> Result<Vec<JobRow>> {
    let mut out = Vec::new();
    // A job that a later attempt didn't run again may be listed under both.
    let mut seen = HashSet::new();
    for page in 1.. {
        // `filter=all`: also those of earlier attempts, which were billed too.
        let doc = api(&format!(
            "repos/{repo}/actions/runs/{run}/jobs?filter=all&per_page={PAGE}&page={page}"
        ))?;
        let jobs = doc["jobs"].as_array().into_iter().flatten();
        out.extend(
            jobs.filter(|j| seen.insert((j["name"].to_string(), j["started_at"].to_string())))
                .filter_map(|j| job_row(j, run, workflow)),
        );
        if doc["total_count"].as_u64().unwrap_or(0) <= page * PAGE {
            break;
        }
    }
    Ok(out)
}

/// A job that a machine worked on; `None` for one that was skipped, or
/// cancelled while it waited.
fn job_row(j: &Value, run: u64, workflow: &str) -> Option<JobRow> {
    let machine = j["runner_name"].as_str().filter(|n| !n.is_empty());
    if machine.is_none() || j["conclusion"] == "skipped" {
        return None;
    }
    let started = from_rfc3339(j["started_at"].as_str()?)?;
    let ended = from_rfc3339(j["completed_at"].as_str()?)?;
    let labels: Vec<&str> = j["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    Some(JobRow {
        run,
        workflow: workflow.to_string(),
        seconds: ended.saturating_sub(started),
        rate: savings::rate(&labels).unwrap_or(0.0),
    })
}

/// `owner/name` of a GitHub remote.
fn slug(url: &str) -> Option<String> {
    let rest = [
        "https://github.com/",
        "ssh://git@github.com/",
        "git@github.com:",
    ]
    .iter()
    .find_map(|p| url.strip_prefix(p))?;
    let rest = rest.trim_end_matches('/');
    let slug = rest.strip_suffix(".git").unwrap_or(rest);
    is_slug(slug).then(|| slug.to_string())
}

fn is_slug(s: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            && !p.chars().all(|c| c == '.')
    };
    s.split_once('/').is_some_and(|(o, n)| ok(o) && ok(n))
}

/// `2026-12-25T06:00:00Z`.
pub(crate) fn rfc3339(secs: u64) -> String {
    let (days, s) = (secs / 86_400, secs % 86_400);
    // Days since 0000-03-01, in 400-year eras (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

pub(crate) fn from_rfc3339(text: &str) -> Option<u64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let nums = |s: &str, sep: char| -> Option<Vec<u64>> {
        s.split(sep)
            .map(|p| p.split('.').next().unwrap_or(p).parse().ok())
            .collect()
    };
    let (date, time) = (nums(date, '-')?, nums(time, ':')?);
    let (&[y, m, d], &[h, min, s]) = (date.as_slice(), time.as_slice()) else {
        return None;
    };
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || h > 24
        || min > 59
        || s > 60
    {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = y % 400 * 365 + y % 400 / 4 - y % 400 / 100 + doy;
    let days = (y / 400 * 146_097 + doe).checked_sub(719_468)?;
    Some(days * 86_400 + h * 3600 + min * 60 + s)
}

fn text(r: &Report) -> String {
    let short = |w: &str| {
        let name = w.rsplit('/').next().unwrap_or(w);
        name.replace(char::is_control, "?")
    };
    let percent = |part: f64| 100.0 * part / r.minutes.max(f64::MIN_POSITIVE);
    let month = |x: f64| x * 30.0 / r.days.max(1) as f64;
    let mut out = format!(
        "{:.0} billed minutes in {} days, ${:.0} at GitHub's list price (${:.0} a month)\n\n",
        r.minutes,
        r.days,
        r.dollars,
        month(r.dollars)
    );
    out.push_str(&format!(
        "{:<28}{:>7}{:>9}{:>7}{:>10}{:>7}  {}\n",
        "workflow", "runs", "minutes", "share", "failures", "alone", "advice"
    ));
    for w in &r.workflows {
        out.push_str(&format!(
            "{:<28}{:>7}{:>9.0}{:>6.0}%{:>10}{:>7}  {}\n",
            short(&w.workflow),
            w.runs,
            w.minutes,
            percent(w.minutes),
            w.failures,
            w.alone,
            advice(w, r.every_hours)
        ));
    }
    out.push_str("\nalone: failures on commits where no workflow that runs every time failed\n");
    out.push_str("a public repository pays nothing for GitHub's standard runners\n");
    let less: Vec<&Row> = r
        .workflows
        .iter()
        .filter(|w| w.advice == Advice::Less)
        .collect();
    if less.is_empty() {
        out.push_str("\nNo workflow is worth running less often, going by this history.\n");
    } else {
        let late: usize = less.iter().map(|w| w.alone).sum();
        out.push_str(&format!(
            "\nRunning {} of them every {} hours instead of on every push saves {:.0} minutes ({:.0}%), \
             ${:.0} a month.\nOf the failures in these {} days, {late} would have been found up to {} \
             hours later; for the rest, a workflow that stays failed on the same commit.\n\n",
            less.len(),
            r.every_hours,
            r.minutes_saved,
            percent(r.minutes_saved),
            month(r.dollars_saved),
            r.days,
            r.every_hours
        ));
        out.push_str(&format!(
            "In each of those files, replace the `push` and `pull_request` triggers:\n\n\
             on:\n  schedule:\n    - cron: \"{}\"\n  workflow_dispatch:\n\n\
             First look at what each one checks. One that looks at the pull request (its title,\n\
             its changes) finds nothing on a schedule: leave it.\n\
             A workflow that is a required check must stop being one first, or pull requests wait\n\
             for it forever. Keep a full run before each release.\n",
            cron(r.every_hours)
        ));
    }
    if percent(r.repeated_minutes) >= 1.0 {
        out.push_str(&format!(
            "\nOf the workflows that stay, {:.0} minutes ({:.0}%) went to files they had already passed on.\n",
            r.repeated_minutes,
            percent(r.repeated_minutes)
        ));
    }
    if percent(r.rounding_minutes) >= 1.0 {
        out.push_str(&format!(
            "\n{:.0} minutes ({:.0}%) of those that stay are rounding: each job is billed a whole last minute. \
             Joining short jobs saves most of it.\n",
            r.rounding_minutes,
            percent(r.rounding_minutes)
        ));
    }
    out
}

fn advice(w: &Row, every: u64) -> String {
    match w.advice {
        Advice::Less => format!("every {every} h: saves {:.0} min", w.minutes_saved),
        Advice::Keep => "keep".into(),
        Advice::TooFew => "keep (few runs)".into(),
        Advice::Unread => "keep (gone, off or can't be read)".into(),
        Advice::Event => "keep (reads its pull request)".into(),
        Advice::Free => "keep (GitHub bills nothing)".into(),
        Advice::Acts => "keep (may do more than check)".into(),
        Advice::Rare => "keep (a schedule saves little)".into(),
        Advice::NotPerPush => "keep (not run by pushes)".into(),
    }
}

/// Every `hours`, off the full hour, when GitHub is busiest.
fn cron(hours: u64) -> String {
    match hours {
        1 => "17 * * * *".into(),
        2..=23 => format!("17 */{hours} * * *"),
        _ => "17 3 * * *".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn times_go_both_ways() {
        for (secs, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_798_180_199, "2026-12-25T06:29:59Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(rfc3339(secs), text);
            assert_eq!(from_rfc3339(text), Some(secs));
        }
        for bad in [
            "",
            "2026-12-25",
            "2026-13-01T00:00:00Z",
            "x-y-zT0:0:0Z",
            "0001-01-01T00:00:00Z",
            "99999999999999999-01-01T00:00:00Z",
            "2026-01-01T9999999999999999999:00:00Z",
        ] {
            assert_eq!(from_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn remotes_name_their_repository() {
        for url in [
            "https://github.com/a/b.git",
            "https://github.com/a/b/",
            "git@github.com:a/b.git",
            "ssh://git@github.com/a/b",
        ] {
            assert_eq!(slug(url).as_deref(), Some("a/b"), "{url}");
        }
        assert_eq!(slug("https://gitlab.com/a/b"), None);
        assert!(!is_slug("a/../b") && !is_slug("a/b?x=1") && !is_slug("a/.."));
    }

    #[test]
    fn only_errors_of_the_server_are_worth_another_try() {
        for (err, again) in [
            ("gh: Server Error (HTTP 502)", true),
            ("gh: HTTP 503\n", true),
            ("gh: Not Found (HTTP 404)", false),
            ("gh: API rate limit exceeded (HTTP 403)", false),
            ("gh: HTTP 50", false),
            (
                "To get started with GitHub CLI, please run:  gh auth login",
                false,
            ),
            ("", false),
        ] {
            assert_eq!(server_error(err), again, "{err}");
        }
    }

    #[test]
    fn jobs_without_a_machine_cost_nothing() {
        let job = |runner: &str, conclusion: &str| {
            json!({"runner_name": runner, "conclusion": conclusion, "labels": ["macos-latest"],
                   "started_at": "2026-12-25T06:00:00Z", "completed_at": "2026-12-25T06:01:30Z"})
        };
        let j = job_row(&job("GitHub Actions 1", "success"), 1, "ci").unwrap();
        assert_eq!((j.seconds, j.rate), (90, 0.062));
        assert!(job_row(&job("", "cancelled"), 1, "ci").is_none());
        assert!(job_row(&job("x", "skipped"), 1, "ci").is_none());
    }

    #[test]
    fn samples_are_spread_over_the_history() {
        let runs: Vec<RunRow> = (0..100)
            .map(|id| RunRow {
                id,
                workflow: "ci".into(),
                event: "push".into(),
                commit: String::new(),
                tree: None,
                end: if id == 0 { End::Skipped } else { End::Passed },
                started: 0,
                ended: 0,
            })
            .collect();
        let ids: Vec<u64> = sample(&runs, 3).into_iter().map(|s| s.0).collect();
        assert_eq!(ids, [1, 34, 67]);
        assert_eq!(sample(&runs[..3], 15).len(), 2);
    }
}
