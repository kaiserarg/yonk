//! The part of `yonk ci savings` about each pull request that landed: reading
//! the merged pull requests with `gh`, and the text. The counting is
//! [`yonk_core::ci::savings::landing`].

use anyhow::{Context, Result};
use serde_json::Value;
use yonk_core::ci::savings::landing::{PerLanding, Period, Pull, Spread, Stage, ENOUGH};

use crate::ci_savings::{api, from_rfc3339, rfc3339};

/// The value of `--before`, as seconds since 1970 at the start of that day.
pub fn date(text: &str) -> Result<u64, String> {
    let secs = from_rfc3339(&format!("{text}T00:00:00Z"));
    secs.filter(|s| rfc3339(*s).starts_with(&format!("{text}T")))
        .ok_or_else(|| "expected a day as YYYY-MM-DD".to_string())
}

/// The main branch, and the pull requests merged into it since then.
pub fn pulls(repo: &str, since: u64) -> Result<(String, Vec<Pull>)> {
    let main = api(&format!("repos/{repo}"))?["default_branch"]
        .as_str()
        .context("GitHub names no default branch")?
        .to_string();
    let mut out = Vec::new();
    // The API takes the branch as a query value.
    let base = encode(&main);
    for page in 1.. {
        let doc = api(&format!(
            "repos/{repo}/pulls?state=closed&base={base}&sort=updated&direction=desc&per_page=100&page={page}"
        ))?;
        let rows = doc.as_array().map(Vec::as_slice).unwrap_or_default();
        out.extend(rows.iter().filter_map(pull).filter(|p| p.merged >= since));
        // Newest change first, and a merge is a change: none older is left.
        let older = rows
            .last()
            .and_then(|r| r["updated_at"].as_str())
            .and_then(from_rfc3339)
            .map_or(true, |t| t < since);
        if rows.len() < 100 || older {
            break;
        }
    }
    Ok((main, out))
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_./".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// `None` for one that was closed without merging.
fn pull(p: &Value) -> Option<Pull> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let time = |k: &str| p[k].as_str().and_then(from_rfc3339);
    Some(Pull {
        number: p["number"].as_u64()?,
        branch: text(&p["head"]["ref"]),
        repo: text(&p["head"]["repo"]["full_name"]),
        head: text(&p["head"]["sha"]),
        landed: p["merge_commit_sha"].as_str().map(str::to_string),
        created: time("created_at")?,
        merged: time("merged_at")?,
    })
}

fn day(secs: u64) -> String {
    let mut text = rfc3339(secs);
    text.truncate(10);
    text
}

/// A length of time, in the unit that reads best.
fn long(secs: f64) -> String {
    if secs < 3600.0 {
        format!("{:.0} min", secs / 60.0)
    } else if secs < 48.0 * 3600.0 {
        format!("{:.1} h", secs / 3600.0)
    } else {
        format!("{:.1} days", secs / 86_400.0)
    }
}

pub fn text(part: &PerLanding, before: Option<u64>, sample: u64) -> String {
    let periods = &part.periods;
    let mut out = String::from("\nfor each pull request that landed\n");
    let split = periods.len() > 1;
    let names = match before {
        Some(date) if split => vec![
            format!("before {}", day(date)),
            format!("from {} on", day(date)),
        ],
        _ => periods.iter().map(|_| String::new()).collect(),
    };
    for (p, name) in periods.iter().zip(&names) {
        let prefix = if split {
            format!("{name}: ")
        } else {
            String::new()
        };
        // `until` is not part of the period.
        let span = if p.from < p.until {
            format!("{} to {}", day(p.from), day(p.until - 1))
        } else {
            "no days of the history".into()
        };
        out.push_str(&format!(
            "{prefix}{} pull requests landed, {span}\n",
            p.landed
        ));
    }
    out.push('\n');
    if split {
        out.push_str(&format!("{:<26}{:^24}   {:^24}\n", "", names[0], names[1]));
    }
    let head = format!("{:>7}{:>8}{:>9}", "median", "mean", "slow 10%");
    out.push_str(&format!(
        "{:<26}{}\n",
        "",
        vec![head; periods.len()].join("   ")
    ));
    type Get = fn(&Period) -> Stage;
    let stages: [(&str, Get); 3] = [
        ("before landing", |p| p.before_landing),
        ("on queue branches", |p| p.on_queue),
        ("on main after it", |p| p.on_main),
    ];
    for (name, stage) in stages {
        for (unit, minutes) in [("runs", false), ("minutes", true)] {
            let cells: Vec<String> = periods
                .iter()
                .map(|p| {
                    let s = stage(p);
                    cell(if minutes { s.minutes } else { s.runs })
                })
                .collect();
            out.push_str(&format!(
                "{:<26}{}\n",
                format!("{unit} {name}"),
                cells.join("   ")
            ));
        }
    }
    out.push('\n');
    for (p, name) in periods.iter().zip(&names) {
        if split {
            out.push_str(&format!("{name}\n"));
        }
        let w = p.push_to_landing;
        if w.pulls == 0 {
            out.push_str("last push to landing: no runs tell when the last push was\n");
        } else {
            out.push_str(&format!(
                "last push to landing: median {}, slow 10% {} ({} of {} pull requests)\n",
                long(w.median),
                long(w.slowest_tenth),
                w.pulls,
                p.landed
            ));
        }
        out.push_str(&format!(
            "runs started again on the same commit: {}\n\
             runs of pushes to main that failed: {} of {}\n\
             runs that match no landed pull request: {} on main, {} on queue branches, {} elsewhere\n",
            p.started_again,
            p.main_failed,
            p.main_runs,
            p.unmatched.main,
            p.unmatched.queue,
            p.unmatched.other
        ));
        if p.opened_earlier > 0 {
            out.push_str(&format!(
                "{} of the pull requests were opened before the history begins: their earlier runs are missing\n",
                p.opened_earlier
            ));
        }
    }
    if part.too_few_to_compare {
        out.push_str(&format!(
            "too few to compare: a side has fewer than {ENOUGH} landed pull requests\n"
        ));
    }
    out.push_str(&format!(
        "slow 10%: 9 in 10 are at or under it. Minutes are estimated from a sample of each workflow's runs (up to {sample} of one).\n"
    ));
    out
}

fn cell(s: Spread) -> String {
    format!("{:>7.1}{:>8.1}{:>9.1}", s.median, s.mean, s.slowest_tenth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn days_are_read() {
        assert_eq!(date("2000-02-29"), Ok(951_782_400));
        for bad in ["2001-02-29", "2026-1-05", "2026-12-25T00", "today", ""] {
            assert!(date(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_merged_pull_requests_are_read() {
        let p = json!({"number": 3, "merged_at": "2026-12-25T06:00:00Z",
            "created_at": "2026-12-24T06:00:00Z", "merge_commit_sha": "m",
            "head": {"ref": "fix", "sha": "h", "repo": null}});
        let got = pull(&p).unwrap();
        assert_eq!((got.repo.as_str(), got.merged - got.created), ("", 86_400));
        let mut closed = p;
        closed["merged_at"] = Value::Null;
        assert!(pull(&closed).is_none());
        assert_eq!(encode("a b/c&d"), "a%20b/c%26d");
    }
}
