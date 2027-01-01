//! `yonk queue status --mine`: what became of the PRs this agent queued.
//!
//! `yonk queue enqueue` remembers each PR in `<common git dir>/yonk/queue-mine.json`,
//! which all worktrees share. `--mine` reads the queue once per remote, prints
//! where each of this agent's PRs is now, and forgets those that left the queue.
//!
//! - As in [`super::wait`], the outcome is what took the PR out of the queue
//!   last, read from the history of the queue ref: the newest event that names
//!   a PR can be about an earlier stay.
//! - A PR is forgotten only after all output was written, and by the id of its
//!   record: one queued again meanwhile has a new record, which stays.
//! - The file is changed under [`yonk_core::file_lock`] and replaced by a
//!   rename. A damaged file is an error and is never overwritten.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use yonk_core::failure::Report;
use yonk_core::file_lock::Lock;
use yonk_core::queue::engine::{Event, State};
use yonk_core::queue::git::Git;
use yonk_core::queue::state;

use crate::gitread;

const VERSION: u64 = 1;
/// The most PRs remembered, of all agents together; the oldest go first.
const LIMIT: usize = 1000;

/// One PR an agent queued.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    /// Different for every `enqueue`, also of the same PR.
    id: String,
    agent: String,
    pr: u64,
    head: String,
    /// `None`: the queue in the local refs.
    remote: Option<String>,
    main: String,
}

/// Where a remembered PR is now.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Queued,
    Landed {
        commit: String,
    },
    Ejected {
        reason: String,
        report: Option<Box<Report>>,
    },
    Dequeued,
}

/// Remember that this agent queued `pr`, in place of what it had about it.
pub fn remember(git: &Git, pr: u64, head: &str, remote: Option<&str>, main: &str) -> Result<()> {
    let common = common_dir(&git.repo)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let record = Record {
        id: format!("{nanos}-{}", std::process::id()),
        agent: agent(&git.repo, &common),
        pr,
        head: head.to_string(),
        remote: remote.map(str::to_string),
        main: main.to_string(),
    };
    update(&file_in(&common), |records| add(records, record))
}

/// `yonk queue status --mine`.
pub fn run(git: &Git, remote: Option<&str>, json: bool) -> Result<ExitCode> {
    let common = common_dir(&git.repo)?;
    let file = file_in(&common);
    let mut records = load(&file)?;
    if !records.is_empty() {
        let agent = agent(&git.repo, &common);
        records.retain(|r| r.agent == agent && (remote.is_none() || r.remote.as_deref() == remote));
    }
    if records.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    let mut by_remote: BTreeMap<Option<String>, Vec<Record>> = BTreeMap::new();
    for record in records {
        by_remote
            .entry(record.remote.clone())
            .or_default()
            .push(record);
    }
    // Everything is worked out before anything is printed or forgotten.
    let mut found: Vec<(Record, Outcome)> = Vec::new();
    for (remote, records) in by_remote {
        let prs: Vec<u64> = records.iter().map(|r| r.pr).collect();
        let mut outcomes = outcomes(git, remote.as_deref(), &prs).with_context(|| {
            let queue = match &remote {
                Some(remote) => format!("the queue of remote `{remote}`"),
                None => "the local queue".to_string(),
            };
            format!(
                "reading {queue}; the PRs remembered in {} are kept",
                file.display()
            )
        })?;
        for record in records {
            let outcome = outcomes.remove(&record.pr).unwrap_or(Outcome::Dequeued);
            found.push((record, outcome));
        }
    }
    let text = match json {
        true => json_text(&found)?,
        false => found.iter().map(|(r, o)| describe(r.pr, o)).collect(),
    };
    // Not `println!`: a closed pipe must be an error, so that nothing is
    // forgotten that nobody read.
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .context("writing the output")?;
    let left: Vec<&str> = found
        .iter()
        .filter(|(_, outcome)| *outcome != Outcome::Queued)
        .map(|(record, _)| record.id.as_str())
        .collect();
    if !left.is_empty() && !only_looking() {
        update(&file, |records| forget(records, &left))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Whether to forget nothing: under `--dry-run`, and under `--budget` or
/// `--cursor`, which run the command again for every page.
fn only_looking() -> bool {
    std::env::args_os().any(|arg| arg == "--dry-run")
        || std::env::var_os("YONK_PAGE_CHILD").is_some_and(|v| v == "1")
}

// ---------------------------------------------------------------------------
// The outcomes

/// Read the queue once and say where each of `prs` is.
fn outcomes(git: &Git, remote: Option<&str>, prs: &[u64]) -> Result<HashMap<u64, Outcome>> {
    let stored = state::load(git, remote)?;
    // Queued wins over the log: a landing of the PR's old head may be logged
    // while its new head waits.
    let (queued, mut open): (Vec<u64>, Vec<u64>) =
        prs.iter().partition(|pr| is_queued(&stored.state, **pr));
    let mut found: HashMap<u64, Outcome> =
        queued.into_iter().map(|pr| (pr, Outcome::Queued)).collect();
    let Some(tip) = stored.commit.filter(|_| !open.is_empty()) else {
        found.extend(open.into_iter().map(|pr| (pr, Outcome::Dequeued)));
        return Ok(found);
    };
    // The same walk as in `wait`, for all PRs at once: back through the saved
    // states to the change that took each PR out.
    let commits = git.run(&["rev-list", "--first-parent", &tip, "--"])?;
    let (mut newer_at, mut newer) = (tip.as_str(), stored.state);
    for commit in commits.lines().skip(1) {
        let text = git.run(&["cat-file", "blob", &format!("{commit}:queue.json")])?;
        let older = state::from_json(&text)?;
        // Whole logs, not lengths: a full log drops its oldest event.
        let changed = !Event::same_log(&newer.log, &older.log);
        let event = newer.log.last().filter(|_| changed);
        open.retain(|&pr| {
            let outcome = match event.and_then(|ev| outcome_of(git, newer_at, ev, pr)) {
                Some(outcome) => outcome,
                None if is_queued(&older, pr) => Outcome::Dequeued,
                None => return true,
            };
            found.insert(pr, outcome);
            false
        });
        if open.is_empty() {
            return Ok(found);
        }
        (newer_at, newer) = (commit, older);
    }
    for pr in open {
        let mut events = newer.log.iter().rev();
        let outcome = events.find_map(|ev| outcome_of(git, newer_at, ev, pr));
        found.insert(pr, outcome.unwrap_or(Outcome::Dequeued));
    }
    Ok(found)
}

fn is_queued(state: &State, pr: u64) -> bool {
    state.entries.iter().any(|e| e.pr == pr)
}

/// What `event`, saved in the state commit `at`, means for `pr`; `None` if it
/// is about other PRs.
fn outcome_of(git: &Git, at: &str, event: &Event, pr: u64) -> Option<Outcome> {
    match event {
        Event::Landed { prs, commit, .. } if prs.contains(&pr) => Some(Outcome::Landed {
            commit: commit.clone(),
        }),
        Event::Ejected {
            pr: ejected,
            reason,
        } if *ejected == pr => Some(Outcome::Ejected {
            reason: reason.clone(),
            report: report(git, at, pr),
        }),
        _ => None,
    }
}

/// The failure report of `pr` in the state commit `at`. The reason is known
/// without it, so a report that can't be read is only worth a warning.
fn report(git: &Git, at: &str, pr: u64) -> Option<Box<Report>> {
    match state::load_failures(git, at) {
        Ok(failures) => failures
            .into_iter()
            .rfind(|f| f.pr == pr)
            .map(|f| Box::new(f.report)),
        Err(e) => {
            let e = anyhow::Error::from(e);
            eprintln!("yonk: warning: the failure report of #{pr} can't be read: {e:#}");
            None
        }
    }
}

// ---------------------------------------------------------------------------
// The output

fn describe(pr: u64, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Queued => format!("#{pr} is still queued\n"),
        Outcome::Landed { commit } => format!("landed #{pr} as {commit}\n"),
        Outcome::Dequeued => format!("#{pr} was taken out of the queue without landing\n"),
        Outcome::Ejected { reason, report } => {
            // It can hold text from the PR's own tests.
            let reason = reason.replace(char::is_control, " ");
            let mut text = format!("ejected #{pr}: {}\n", reason.trim_end());
            if let Some(report) = report {
                let _ = write!(text, "\n{}\n", report.to_markdown().trim_end());
            }
            text
        }
    }
}

fn json_text(found: &[(Record, Outcome)]) -> Result<String> {
    let mine: Vec<Value> = found
        .iter()
        .map(|(record, outcome)| {
            let (name, commit, reason, failure) = match outcome {
                Outcome::Queued => ("queued", None, None, None),
                Outcome::Landed { commit } => ("landed", Some(commit), None, None),
                Outcome::Ejected { reason, report } => {
                    ("ejected", None, Some(reason), report.as_deref())
                }
                Outcome::Dequeued => ("dequeued", None, None, None),
            };
            json!({
                "pr": record.pr,
                "head": record.head,
                "remote": record.remote,
                "main": record.main,
                "outcome": name,
                "commit": commit,
                "reason": reason,
                "failure": failure,
            })
        })
        .collect();
    let doc = crate::json_out::stamp("queue-status", json!({ "mine": mine }));
    Ok(serde_json::to_string_pretty(&doc)? + "\n")
}

// ---------------------------------------------------------------------------
// Who is asking

/// The common git dir, shared by every worktree.
fn common_dir(repo: &Path) -> Result<PathBuf> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let dir = gitread::git(repo, &args)?;
    Ok(PathBuf::from(dir.trim()))
}

/// The agent id, as `yonk headsup` takes it: `$YONK_AGENT_ID`, `$YONK_AGENT`,
/// the worktree's `yonk.agent`, else the worktree's path. A bare repository
/// has no worktree: its own path.
fn agent(repo: &Path, common: &Path) -> String {
    crate::claim_board::env_agent()
        .or_else(|| worktree_agent(repo))
        .or_else(|| {
            let top = gitread::git(repo, &["rev-parse", "--show-toplevel"]).ok()?;
            Some(top.trim().to_string()).filter(|top| !top.is_empty())
        })
        .unwrap_or_else(|| common.to_string_lossy().into_owned())
}

/// `yonk.agent` from the worktree's own `config.worktree`, if set.
fn worktree_agent(repo: &Path) -> Option<String> {
    let path = ["--path-format=absolute", "--git-path", "config.worktree"];
    let file = gitread::git(repo, &[&["rev-parse"], &path[..]].concat()).ok()?;
    let file = file.trim();
    if !Path::new(file).is_file() {
        return None;
    }
    let agent = gitread::git(repo, &["config", "--file", file, "--get", "yonk.agent"]).ok()?;
    Some(agent.trim().to_string()).filter(|agent| !agent.is_empty())
}

// ---------------------------------------------------------------------------
// The file

fn file_in(common: &Path) -> PathBuf {
    common.join("yonk").join("queue-mine.json")
}

fn add(records: &mut Vec<Record>, new: Record) {
    records.retain(|r| (&r.agent, r.pr, &r.remote) != (&new.agent, new.pr, &new.remote));
    records.push(new);
    let extra = records.len().saturating_sub(LIMIT);
    records.drain(..extra);
}

fn forget(records: &mut Vec<Record>, ids: &[&str]) {
    records.retain(|r| !ids.contains(&r.id.as_str()));
}

/// The remembered PRs, oldest first. No file: none.
fn load(path: &Path) -> Result<Vec<Record>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    parse(&text).with_context(|| {
        format!(
            "{} is damaged; delete it to forget the PRs queued so far",
            path.display()
        )
    })
}

/// Change the file under its lock. If it can't be read, it stays as it is.
fn update(path: &Path, change: impl FnOnce(&mut Vec<Record>)) -> Result<()> {
    let dir = path.parent().context("the file has no directory")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let _lock = Lock::acquire(path)?;
    let mut records = load(path)?;
    change(&mut records);
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let written = File::create(&tmp).and_then(|mut file| {
        file.write_all(to_text(&records).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

fn to_text(records: &[Record]) -> String {
    let prs: Vec<Value> = records
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "agent": r.agent,
                "pr": r.pr,
                "head": r.head,
                "remote": r.remote,
                "main": r.main,
            })
        })
        .collect();
    format!("{}\n", json!({"version": VERSION, "prs": prs}))
}

fn parse(text: &str) -> Result<Vec<Record>> {
    let doc: Value = serde_json::from_str(text).context("not JSON")?;
    match doc.get("version").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(other) => bail!("unsupported version {other} (this yonk reads {VERSION})"),
        None => bail!("`version` is missing or not a number"),
    }
    let prs = doc.get("prs").and_then(Value::as_array);
    prs.context("`prs` is missing or not an array")?
        .iter()
        .map(|record| {
            let record = record.as_object().context("a PR is not an object")?;
            let pr = record.get("pr").and_then(Value::as_u64);
            Ok(Record {
                id: string(record, "id")?,
                agent: string(record, "agent")?,
                pr: pr.context("`pr` is missing or not a number")?,
                head: string(record, "head")?,
                remote: match record.get("remote") {
                    Some(Value::Null) => None,
                    _ => Some(string(record, "remote")?),
                },
                main: string(record, "main")?,
            })
        })
        .collect()
}

fn string(record: &Map<String, Value>, key: &str) -> Result<String> {
    let value = record.get(key).and_then(Value::as_str);
    Ok(value
        .with_context(|| format!("`{key}` is missing or not a string"))?
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, agent: &str, pr: u64, remote: Option<&str>) -> Record {
        Record {
            id: id.into(),
            agent: agent.into(),
            pr,
            head: "abc".into(),
            remote: remote.map(str::to_string),
            main: "main".into(),
        }
    }

    #[test]
    fn what_is_written_reads_back() {
        let records = [
            record("1", "/work/a \"b\"", 7, None),
            record("2", "b", 7, Some("origin")),
        ];
        assert_eq!(parse(&to_text(&records)).unwrap(), records);
        assert_eq!(parse(&to_text(&[])).unwrap(), []);
    }

    #[test]
    fn a_damaged_file_is_an_error() {
        let whole = to_text(&[record("1", "a", 7, Some("origin"))]);
        let swap = |from: &str, to: &str| {
            assert!(whole.contains(from), "{from} in {whole}");
            whole.replace(from, to)
        };
        for (text, want) in [
            (String::new(), "not JSON"),
            (whole[..whole.len() / 2].to_string(), "not JSON"),
            ("[]".into(), "`version`"),
            ("{}".into(), "`version`"),
            (swap("\"version\":1", "\"version\":2"), "version 2"),
            (swap("\"version\":1", "\"version\":\"1\""), "`version`"),
            ("{\"version\":1}".into(), "`prs`"),
            ("{\"version\":1,\"prs\":{}}".into(), "`prs`"),
            ("{\"version\":1,\"prs\":[7]}".into(), "not an object"),
            (swap("\"id\":\"1\"", "\"id\":1"), "`id`"),
            (swap("\"agent\":\"a\"", "\"agent\":null"), "`agent`"),
            (swap("\"pr\":7", "\"pr\":\"7\""), "`pr`"),
            (swap("\"pr\":7", "\"pr\":-7"), "`pr`"),
            (swap("\"head\"", "\"hat\""), "`head`"),
            (swap("\"remote\":\"origin\"", "\"remote\":1"), "`remote`"),
            (swap("\"remote\"", "\"remotes\""), "`remote`"),
            (swap("\"main\":\"main\"", "\"main\":[]"), "`main`"),
        ] {
            let err = format!("{:#}", parse(&text).expect_err(&text));
            assert!(err.contains(want), "{text}: {err}");
        }
    }

    #[test]
    fn a_pr_queued_again_is_not_forgotten_with_its_old_record() {
        let mut records = Vec::new();
        add(&mut records, record("1", "a", 7, None));
        add(&mut records, record("2", "a", 7, None));
        assert_eq!(records, [record("2", "a", 7, None)], "one record per PR");
        forget(&mut records, &["1"]);
        assert_eq!(records, [record("2", "a", 7, None)]);
        // Another agent, PR or remote is another record.
        add(&mut records, record("3", "b", 7, None));
        add(&mut records, record("4", "a", 8, None));
        add(&mut records, record("5", "a", 7, Some("origin")));
        assert_eq!(records.len(), 4);
        forget(&mut records, &["2", "4"]);
        let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["3", "5"]);
    }

    #[test]
    fn only_the_newest_records_are_kept() {
        let mut records = Vec::new();
        for pr in 0..=LIMIT as u64 {
            add(&mut records, record(&pr.to_string(), "a", pr, None));
        }
        assert_eq!(records.len(), LIMIT);
        assert_eq!(records[0].pr, 1);
    }

    #[test]
    fn a_reason_stays_on_its_line() {
        let outcome = Outcome::Ejected {
            reason: "tests failed\n\u{1b}[31mred\n".into(),
            report: None,
        };
        let text = describe(7, &outcome);
        assert_eq!(text, "ejected #7: tests failed  [31mred\n");
    }
}
