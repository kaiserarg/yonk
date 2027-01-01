//! `yonk queue stats`: what the merge queue did over a period.
//!
//! Nothing is recorded for it. Each save of the queue is a commit with a time
//! on top of the state it replaced, so what a save did is the difference
//! between the two states, and the messages say which landings took a retry
//! and when main was found broken. The saves are read from the newest back to
//! the first one older than the period, and further only to find out when a
//! pull request that landed was queued.
//!
//! What the history doesn't say is reported as unknown, never guessed.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::now_secs;
use yonk_core::failure::{ReasonKind, Stage};
use yonk_core::queue::ci_files::CI_FILES;
use yonk_core::queue::engine::{Event, State, LOG_LIMIT, QUICK_FAILED};
use yonk_core::queue::git::Git;
use yonk_core::queue::policy::REFUSED;
use yonk_core::queue::state::{self, FlakyLanding, QUEUE_REF};
use yonk_core::queue::verify::NOT_CONFIRMED;

use crate::json_out;

/// Saves read at a time. `run_stdin` writes all its input before it reads any
/// output, so the ids of one call must fit in a pipe.
const PAGE: usize = 200;
/// `yonk ci` queues changes under ids above this one, and may use one again.
const CI_IDS: u64 = 1_000_000_000;
/// Flaky tests, and pull requests of each, that the text names.
const SHOWN_TESTS: usize = 10;
const SHOWN_PRS: usize = 5;
/// How [`state::main_message`] marks what a test of main found.
const MAIN: &str = "Yonk-Main: ";

#[derive(Args, Debug)]
pub struct StatsArgs {
    /// How far back to look: a number and `m`, `h`, `d` or `w`, such as `12h`.
    #[arg(long, value_name = "PERIOD", default_value = "7d", value_parser = parse_since)]
    pub since: Since,
    /// Print JSON.
    #[arg(long)]
    pub json: bool,
}

/// The period to report on.
#[derive(Debug, Clone)]
pub struct Since {
    text: String,
    secs: i64,
}

fn parse_since(text: &str) -> Result<Since, String> {
    let secs = || {
        let unit = text.chars().next_back()?;
        let number = text.strip_suffix(unit)?;
        let unit = match unit {
            'm' => 60,
            'h' => 3600,
            'd' => 86_400,
            'w' => 604_800,
            _ => return None,
        };
        // `parse` alone would take a sign.
        if !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let secs = number.parse::<i64>().ok()?.checked_mul(unit)?;
        (secs > 0).then_some(secs)
    };
    match secs() {
        Some(secs) => Ok(Since {
            text: text.to_string(),
            secs,
        }),
        None => Err("give a number above 0 and m, h, d or w, such as 90m, 12h or 7d".into()),
    }
}

/// `tip` finds the current tip of main; it is called only if main may still be
/// held.
pub fn run(
    git: &Git,
    remote: Option<&str>,
    args: &StatsArgs,
    tip: impl FnOnce() -> Result<String>,
) -> Result<ExitCode> {
    let stored = state::load(git, remote)?;
    let to = i64::try_from(now_secs()).unwrap_or(i64::MAX);
    let from = to.saturating_sub(args.since.secs);
    let report = match &stored.commit {
        Some(at) => collect(git, at, from, to, tip)?,
        None => Report {
            notes: vec![match remote {
                Some(remote) => format!("{remote} has no merge queue ({QUEUE_REF})"),
                None => format!(
                    "this repository has no merge queue ({QUEUE_REF}); \
                     `--remote origin` reads the one on origin"
                ),
            }],
            ..Report::default()
        },
    };
    if args.json {
        let doc = report.to_json(&args.since.text, from, to);
        json_out::print(&json_out::stamp("queue-stats", doc));
    } else {
        print!("{}", report.to_text(&args.since.text));
    }
    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// Reading the history.

/// One save of the queue, without its state.
#[derive(Debug, Clone)]
struct Save {
    id: String,
    time: i64,
    /// `None` for the first save, and where a shallow history was cut off.
    parent: Option<String>,
    message: String,
}

/// Walks the saves from the newest to the oldest.
struct Walk<'a> {
    git: &'a Git,
    /// The start of the period.
    from: i64,
    /// Whether the first save older than the period was returned. Until then
    /// no state behind it is read.
    past: bool,
    /// Where the next page starts.
    next: Option<String>,
    saves: VecDeque<Save>,
    /// The state files of the first of `saves`, not parsed yet.
    states: VecDeque<String>,
}

impl<'a> Walk<'a> {
    fn new(git: &'a Git, at: &str, from: i64) -> Walk<'a> {
        Walk {
            git,
            from,
            past: false,
            next: Some(at.to_string()),
            saves: VecDeque::new(),
            states: VecDeque::new(),
        }
    }

    fn next(&mut self) -> Result<Option<(Save, State)>> {
        if self.saves.is_empty() {
            let Some(start) = self.next.take() else {
                return Ok(None);
            };
            self.saves = read_saves(self.git, &start)?.into();
            self.next = self.saves.back().and_then(|s| s.parent.clone());
        }
        if self.states.is_empty() {
            let older = self.saves.iter().position(|s| s.time < self.from);
            let wanted = match older {
                Some(at) if !self.past => at + 1,
                _ => self.saves.len(),
            };
            self.states = read_states(self.git, self.saves.iter().take(wanted))?;
        }
        let (Some(save), Some(text)) = (self.saves.pop_front(), self.states.pop_front()) else {
            bail!("git listed no saves of the queue");
        };
        let state = state::from_json(&text).with_context(|| unreadable(&save.id))?;
        self.past |= save.time < self.from;
        Ok(Some((save, state)))
    }
}

fn unreadable(id: &str) -> String {
    format!("reading the queue state saved in {id}")
}

/// Up to [`PAGE`] saves, from `start` back.
fn read_saves(git: &Git, start: &str) -> Result<Vec<Save>> {
    let count = PAGE.to_string();
    let out = git.run(&[
        "log",
        "-z",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--first-parent",
        "-n",
        &count,
        "--format=%H%n%ct%n%P%n%B",
        start,
        "--",
    ])?;
    let save = |text: &str| {
        let mut parts = text.splitn(4, '\n');
        Some(Save {
            id: parts.next()?.to_string(),
            time: parts.next()?.parse().ok()?,
            parent: parts.next()?.split(' ').next().and_then(|p| {
                let known = !p.is_empty();
                known.then(|| p.to_string())
            }),
            message: parts.next()?.to_string(),
        })
    };
    out.split('\0')
        .filter(|text| !text.is_empty())
        .map(|text| save(text).with_context(|| format!("unexpected `git log` output: {text:?}")))
        .collect()
}

/// The state files of `saves`, at most [`PAGE`] of them.
fn read_states<'s>(
    git: &Git,
    saves: impl Iterator<Item = &'s Save> + Clone,
) -> Result<VecDeque<String>> {
    let input: String = saves
        .clone()
        .map(|s| format!("{}:queue.json\n", s.id))
        .collect();
    let out = git.run_stdin(&["cat-file", "--batch"], input.as_bytes())?;
    let mut rest = out.as_str();
    saves
        .map(|save| {
            // "<id> blob <size>\n<text>\n", or "<name> missing\n".
            let one = || {
                let (header, body) = rest.split_once('\n')?;
                let (kind, size) = header.split_once(' ')?.1.split_once(' ')?;
                let size: usize = size.parse().ok()?;
                let text = body.get(..size).filter(|_| kind == "blob")?;
                Some((text.to_string(), body.get(size + 1..)?))
            };
            let (text, after) = one().with_context(|| unreadable(&save.id))?;
            rest = after;
            Ok(text)
        })
        .collect()
}

/// Whether `id`, which Git shows without a parent, has one: the history is
/// shallow and was cut off there.
fn is_cut(git: &Git, id: &str) -> Result<bool> {
    let raw = git.run(&["cat-file", "commit", id])?;
    let mut headers = raw.lines().take_while(|line| !line.is_empty());
    Ok(headers.any(|line| line.starts_with("parent ")))
}

/// The events in `newer` that a save added to `older`, oldest first. A full
/// log drops its oldest events, so lengths alone don't tell. `None` if one log
/// can't have become the other.
fn new_events<'e>(newer: &'e [Event], older: &[Event]) -> Option<&'e [Event]> {
    (0..=newer.len()).find_map(|added| {
        let (kept, new) = newer.split_at(newer.len() - added);
        let fits = newer.len() == (older.len() + added).min(LOG_LIMIT);
        // With nothing in common, any number of events may be missing.
        let linked = !kept.is_empty() || older.is_empty();
        let same = |older: &[Event]| Event::same_log(older, kept);
        let ends = older.len().checked_sub(kept.len());
        (fits && linked && ends.is_some_and(|at| same(&older[at..]))).then_some(new)
    })
}

// ---------------------------------------------------------------------------
// Counting.

/// Why the queue sent a pull request back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cause {
    Conflict,
    Check,
    Quick,
    Tests,
    /// It changes the files that say how it is tested (`--ci-changes`).
    CiFiles,
    /// It could not be tried: already on main, its head is missing, or the
    /// verify command did not confirm it.
    Other,
    Unknown,
    /// Refused by the repository's policy.
    Policy,
}

impl Cause {
    /// Every cause, with its JSON key and its row.
    const ALL: [(Cause, &'static str, &'static str); 8] = [
        (Cause::Conflict, "conflict", "merge conflict"),
        (Cause::Check, "check", "yonk check"),
        (Cause::Quick, "quick", "quick check"),
        (Cause::Tests, "tests", "tests"),
        (Cause::CiFiles, "ci_files", "changed CI files"),
        (Cause::Other, "other", "could not be tried"),
        (Cause::Unknown, "unknown", "cause not stored"),
        (Cause::Policy, "policy", "policy"),
    ];

    /// The cause the queue's own reasons name; `None` for any other text.
    fn of_reason(reason: &str) -> Option<Cause> {
        let conflict = || {
            let (pr, rest) = reason.strip_prefix("PR #")?.split_once(' ')?;
            let number = !pr.is_empty() && pr.bytes().all(|b| b.is_ascii_digit());
            (number && rest.starts_with("conflicts with ")).then_some(())
        };
        let missing = reason.starts_with("head ") && reason.ends_with(" not found");
        let untried = ["already on main", "no common history with main"];
        if reason.starts_with(QUICK_FAILED) {
            Some(Cause::Quick)
        } else if reason.starts_with("tests failed (")
            || reason.starts_with("tests timed out after")
        {
            Some(Cause::Tests)
        } else if reason.starts_with(REFUSED) {
            Some(Cause::Policy)
        } else if reason.starts_with("yonk check: ") {
            Some(Cause::Check)
        } else if reason.starts_with(CI_FILES) {
            Some(Cause::CiFiles)
        } else if conflict().is_some() {
            Some(Cause::Conflict)
        } else if missing || untried.contains(&reason) || reason.starts_with(NOT_CONFIRMED) {
            Some(Cause::Other)
        } else {
            None
        }
    }

    /// The cause of `pr` being sent back for `reason` in the save `id`. The
    /// stored failure is only read if the reason doesn't say.
    fn find(git: &Git, id: &str, pr: u64, reason: &str) -> Cause {
        if let Some(cause) = Cause::of_reason(reason) {
            return cause;
        }
        let failures = state::load_failures(git, id).unwrap_or_default();
        match failures.iter().rfind(|f| f.pr == pr) {
            Some(failure) if failure.report.kind() == Some(ReasonKind::Policy) => Cause::Policy,
            Some(failure) => match failure.report.stage() {
                Stage::Conflict => Cause::Conflict,
                Stage::SemanticCheck => Cause::Check,
                Stage::Quick => Cause::Quick,
                Stage::Tests | Stage::Timeout => Cause::Tests,
            },
            None => Cause::Unknown,
        }
    }
}

/// A pull request, however often it landed. An id of `yonk ci` can stand for
/// another change later, so there the commit it landed as is part of the key.
type Key = (u64, Option<String>);

fn key(pr: u64, commit: &str) -> Key {
    (pr, (pr > CI_IDS).then(|| commit.to_string()))
}

/// Something that says whether main is held.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Mark {
    /// This commit of main failed its own tests.
    Broken(String),
    /// This commit of main passed them.
    Passed(String),
    /// A batch built on this commit of main landed.
    Landed(String),
}

/// What a save's message says about main.
fn main_mark(message: &str) -> Option<Mark> {
    message.lines().find_map(|line| {
        let (commit, result) = line.strip_prefix(MAIN)?.split_once(' ')?;
        match result {
            "ok" => Some(Mark::Passed(commit.to_string())),
            _ if result.starts_with("broken ") => Some(Mark::Broken(commit.to_string())),
            _ => None,
        }
    })
}

struct Landing {
    /// The save before the one that recorded it.
    before: Option<String>,
    prs: Vec<Key>,
}

/// What was found so far, going back in time.
#[derive(Default)]
struct Tally {
    batches: u64,
    /// The batches that each version of Yonk built, the latest version first;
    /// `None` if the one that did doesn't say.
    versions: Vec<(Option<String>, u64)>,
    /// By the commit that became main.
    landings: BTreeMap<String, Landing>,
    sent_back: BTreeMap<Cause, u64>,
    /// Newest first, with the time of the save.
    marks: Vec<(i64, Mark)>,
    /// When the pull requests whose queue time isn't known yet landed.
    open: BTreeMap<Key, i64>,
    /// Seconds from queued to landed, `None` if the history doesn't say.
    waits: BTreeMap<Key, Option<i64>>,
    /// Saves in the period whose events are unknown.
    unmatched: u64,
    /// Tries in the period that could not test, through no fault of a PR.
    untested: u64,
}

impl Tally {
    /// Count what `save` changed: `older` became `newer`. A save from before
    /// the period only tells when a pull request was queued.
    fn add(&mut self, git: &Git, save: &Save, newer: &State, older: &State, in_period: bool) {
        let Some(events) = new_events(&newer.log, &older.log) else {
            self.unmatched += u64::from(in_period);
            self.give_up(|_| true);
            return;
        };
        let mut landed_now = BTreeSet::new();
        for event in events.iter().rev() {
            match event {
                Event::Landed {
                    prs,
                    commit,
                    base,
                    yonk_version,
                } => {
                    // What landed later was queued again since, unseen.
                    self.give_up(|(pr, _)| prs.contains(pr));
                    if !in_period {
                        continue;
                    }
                    self.batches += 1;
                    match self.versions.iter_mut().find(|(v, _)| v == yonk_version) {
                        Some((_, n)) => *n += 1,
                        None => self.versions.push((yonk_version.clone(), 1)),
                    }
                    self.marks.push((save.time, Mark::Landed(base.clone())));
                    let keys: Vec<Key> = prs.iter().map(|&pr| key(pr, commit)).collect();
                    for key in &keys {
                        // Only the first landing counts, and this is earlier.
                        self.waits.remove(key);
                        self.open.insert(key.clone(), save.time);
                        landed_now.insert(key.clone());
                    }
                    let landing = Landing {
                        before: save.parent.clone(),
                        prs: keys,
                    };
                    self.landings.insert(commit.clone(), landing);
                }
                Event::Ejected { pr, reason } if in_period => {
                    let cause = Cause::find(git, &save.id, *pr, reason);
                    *self.sent_back.entry(cause).or_default() += 1;
                }
                Event::Ejected { .. } => {}
            }
        }
        if self.open.is_empty() {
            return;
        }
        let queued: HashSet<u64> = older.entries.iter().map(|e| e.pr).collect();
        let waits = &mut self.waits;
        self.open.retain(|key, landed| {
            if queued.contains(&key.0) {
                return true;
            }
            // Taken out of the queue while it landed: when it was put in is
            // not known. Clocks of two machines may also disagree.
            let wait = Some(*landed - save.time).filter(|&w| w >= 0);
            waits.insert(key.clone(), wait.filter(|_| !landed_now.contains(key)));
            false
        });
    }

    /// The queue time of these pull requests can't be found.
    fn give_up(&mut self, which: impl Fn(&Key) -> bool) {
        let waits = &mut self.waits;
        self.open.retain(|key, _| {
            let found = which(key);
            if found {
                waits.insert(key.clone(), None);
            }
            !found
        });
    }

    /// The pull requests that landed only after a retry, and their failures.
    /// `at` is the latest save.
    fn after_retry(&self, git: &Git, at: &str) -> Result<(u64, Flakes)> {
        let mut found = BTreeSet::new();
        let mut records = BTreeMap::new();
        let mut at = (!self.landings.is_empty()).then(|| at.to_string());
        while let Some(start) = at.take() {
            // This returns the latest ones only: go on before the oldest, as
            // long as that is in the period.
            for record in state::flaky_records(git, &start)? {
                let landing = self.landings.get(&record.commit);
                found.extend(landing.iter().flat_map(|l| &l.prs));
                at = landing.and_then(|l| l.before.clone());
                if let Some(landing) = landing {
                    records.insert(record.commit.clone(), (&landing.prs, record));
                }
            }
        }
        Ok((found.len() as u64, Flakes::of(records.into_values())))
    }
}

/// A test that failed, and passed on the same commit.
#[derive(Debug, Default, PartialEq, Eq)]
struct FlakyTest {
    name: String,
    failures: u64,
    prs: BTreeSet<u64>,
    last: i64,
}

/// The failures that passed on a retry.
#[derive(Debug, Default)]
struct Flakes {
    failures: u64,
    /// Most failures first, then the latest.
    tests: Vec<FlakyTest>,
    /// Failures whose report names no test.
    names_unknown: u64,
    /// Failing tests that reports counted but did not name.
    omitted: u64,
    /// The test time of the first runs that say it; `None` if none does.
    secs: Option<u64>,
    time_unknown: u64,
}

impl Flakes {
    fn of<'a>(records: impl Iterator<Item = (&'a Vec<Key>, FlakyLanding)>) -> Flakes {
        let mut out = Flakes::default();
        let mut tests: BTreeMap<String, FlakyTest> = BTreeMap::new();
        for (prs, record) in records {
            out.failures += 1;
            match record.secs {
                Some(secs) => out.secs = Some(out.secs.unwrap_or(0).saturating_add(secs)),
                None => out.time_unknown += 1,
            }
            out.omitted = out.omitted.saturating_add(record.tests_omitted);
            out.names_unknown += u64::from(record.tests.is_empty());
            // A report may name a test twice: it failed once.
            for name in record.tests.iter().collect::<BTreeSet<_>>() {
                let test = tests.entry(name.clone()).or_default();
                test.failures += 1;
                test.prs.extend(prs.iter().map(|key| key.0));
                test.last = test.last.max(record.time);
            }
        }
        out.tests = tests
            .into_iter()
            .map(|(name, test)| FlakyTest { name, ..test })
            .collect();
        // Stable: equal ones stay in the order of their names.
        out.tests
            .sort_by_key(|t| std::cmp::Reverse((t.failures, t.last)));
        out
    }

    fn to_json(&self) -> Value {
        let tests: Vec<Value> = self
            .tests
            .iter()
            .map(|t| {
                json!({"name": t.name, "failures": t.failures,
                       "pull_requests": t.prs, "last": t.last})
            })
            .collect();
        json!({
            "failures": self.failures,
            "tests": tests,
            "names_unknown": self.names_unknown,
            "tests_omitted": self.omitted,
            "first_runs": {"seconds": self.secs, "unknown": self.time_unknown},
        })
    }

    /// Empty if nothing was flaky. `now` is the end of the period.
    fn to_text(&self, now: i64) -> String {
        if self.failures == 0 {
            return String::new();
        }
        let took = match (self.secs, self.time_unknown) {
            (None, _) => "unknown".to_string(),
            (Some(secs), 0) => duration(secs.try_into().unwrap_or(i64::MAX)),
            (Some(secs), n) => format!(
                "at least {} (unknown for {n})",
                duration(secs.try_into().unwrap_or(i64::MAX))
            ),
        };
        let mut out = format!(
            "flaky tests: {} passed on a retry; test time of the first runs: {took}\n",
            count(self.failures, "failure", "failures")
        );
        for test in self.tests.iter().take(SHOWN_TESTS) {
            let mut prs: Vec<String> = test.prs.iter().map(|pr| format!("#{pr}")).collect();
            if prs.len() > SHOWN_PRS {
                let more = prs.len() - SHOWN_PRS;
                prs.truncate(SHOWN_PRS);
                prs.push(format!("{more} more"));
            }
            out.push_str(&format!(
                "  {:>3}x  {}  ({}; last {} ago)\n",
                test.failures,
                test.name.replace(char::is_control, "?"),
                prs.join(", "),
                duration(now.saturating_sub(test.last))
            ));
        }
        if self.tests.len() > SHOWN_TESTS {
            let more = self.tests.len() - SHOWN_TESTS;
            out.push_str(&format!("  {more} more tests: see --json\n"));
        }
        if self.names_unknown > 0 {
            out.push_str(&format!(
                "  {:>3}x  test names unknown\n",
                self.names_unknown
            ));
        }
        if self.omitted > 0 {
            out.push_str(&format!(
                "  {} failing tests were not named in their reports\n",
                self.omitted
            ));
        }
        out
    }
}

/// Whether main was held at the end of the save `at`, whose log is `log`.
enum HeldBefore {
    No,
    /// This commit of main, and nothing landed since it was found broken.
    Yes(String),
    /// The history is cut off before it says.
    Unknown,
}

fn held_before(git: &Git, at: &str, log: &[Event]) -> Result<HeldBefore> {
    let grep = format!("--grep=^{MAIN}");
    let args = ["log", "--basic-regexp", &grep, "-n", "1", "--format=%H"];
    let found = git.run(&[&args[..], &[at, "--"]].concat())?;
    let found = found.trim();
    if found.is_empty() {
        let args = ["rev-list", "--first-parent", "--max-parents=0", at, "--"];
        let first = git.run(&args)?;
        return Ok(match is_cut(git, first.trim())? {
            true => HeldBefore::Unknown,
            false => HeldBefore::No,
        });
    }
    let Some(hold) = state::last_hold(git, at)? else {
        return Ok(HeldBefore::No);
    };
    if found != at {
        // A landing since then moved main.
        let text = git.run(&["cat-file", "blob", &format!("{found}:queue.json")])?;
        let then = state::from_json(&text).with_context(|| unreadable(found))?;
        let Some(events) = new_events(log, &then.log) else {
            return Ok(HeldBefore::Unknown);
        };
        if events.iter().any(|ev| matches!(ev, Event::Landed { .. })) {
            return Ok(HeldBefore::No);
        }
    }
    Ok(HeldBefore::Yes(hold.main.commit))
}

/// How long main was held as broken.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Held {
    secs: i64,
    /// The end of a hold isn't stored: it was longer than this.
    at_least: bool,
}

/// Replay `marks`, oldest first. `before` is the commit that was held when the
/// period began, at `from`.
fn held(
    marks: impl Iterator<Item = (i64, Mark)>,
    before: Option<String>,
    from: i64,
    to: i64,
    tip: impl FnOnce() -> Result<String>,
) -> Held {
    struct Hold {
        commit: String,
        from: i64,
        /// When main was last found broken.
        seen: i64,
    }
    let mut total = Held::default();
    let mut end = |hold: Hold, at: Option<i64>| {
        total.secs += (at.unwrap_or(hold.seen) - hold.from).max(0);
        total.at_least |= at.is_none();
    };
    let mut open = before.map(|commit| Hold {
        commit,
        from,
        seen: from,
    });
    for (time, mark) in marks {
        let (Mark::Broken(commit) | Mark::Passed(commit) | Mark::Landed(commit)) = &mark;
        let broken = matches!(mark, Mark::Broken(_));
        match &mut open {
            Some(hold) if hold.commit == *commit && broken => {
                hold.seen = time;
                continue;
            }
            _ => {}
        }
        if let Some(hold) = open.take() {
            // For another commit, main moved outside the queue at some point.
            let same = hold.commit == *commit;
            end(hold, same.then_some(time));
        }
        if broken {
            open = Some(Hold {
                commit: commit.clone(),
                from: time,
                seen: time,
            });
        }
    }
    if let Some(hold) = open {
        let now = tip().is_ok_and(|tip| tip == hold.commit);
        end(hold, now.then_some(to));
    }
    total
}

/// The middle of `sorted`; the mean of the middle two if their number is even.
fn median(sorted: &[i64]) -> Option<i64> {
    let upper = *sorted.get(sorted.len() / 2)?;
    if sorted.len() % 2 == 1 {
        return Some(upper);
    }
    let lower = sorted[sorted.len() / 2 - 1];
    Some(lower + (upper - lower) / 2)
}

fn collect(
    git: &Git,
    at: &str,
    from: i64,
    to: i64,
    tip: impl FnOnce() -> Result<String>,
) -> Result<Report> {
    let mut walk = Walk::new(git, at, from);
    let mut tally = Tally::default();
    // The first save older than the period, and its log.
    let mut before: Option<(String, Vec<Event>)> = None;
    let mut newer: Option<(Save, State, bool)> = None;
    let mut done = false;
    while let Some((save, state)) = walk.next()? {
        if let Some((save, newer, in_period)) = &newer {
            tally.add(git, save, newer, &state, *in_period);
        }
        let in_period = !walk.past;
        if in_period {
            let mark = main_mark(&save.message);
            tally.marks.extend(mark.map(|mark| (save.time, mark)));
            tally.untested += u64::from(state::outage_in(&save.message).is_some());
        } else if before.is_none() {
            before = Some((save.id.clone(), state.log.clone()));
        }
        newer = Some((save, state, in_period));
        if before.is_some() && tally.open.is_empty() {
            done = true;
            break;
        }
    }

    let mut notes = Vec::new();
    let mut history = History::default();
    if let (false, Some((first, state, in_period))) = (done, &newer) {
        history.shallow = is_cut(git, &first.id)?;
        // Whatever happened before the first save is not stored.
        let whole = !history.shallow && state.log.is_empty();
        if whole {
            tally.add(git, first, state, &State::default(), *in_period);
        } else {
            tally.give_up(|_| true);
        }
        if *in_period {
            history.starts = Some(first.time);
            let ago = duration(to - first.time);
            notes.push(format!(
                "the queue's history starts {ago} ago, inside the period: \
                 nothing is known about the time before"
            ));
        }
        if history.shallow {
            notes.push(
                "the history is shallow; `git fetch --unshallow` gets the rest of it".to_string(),
            );
        }
    }
    if tally.unmatched > 0 {
        let n = tally.unmatched;
        notes.push(format!(
            "{} can't be compared with the one before, so what happened there is not counted",
            count(n, "save", "saves")
        ));
    }

    let (mut held_at_start, mut unknown_at_start) = (None, false);
    if let Some((id, log)) = &before {
        match held_before(git, id, log)? {
            HeldBefore::No => {}
            HeldBefore::Yes(commit) => held_at_start = Some(commit),
            HeldBefore::Unknown => unknown_at_start = true,
        }
    }
    let marks = std::mem::take(&mut tally.marks);
    let mut main_held = held(marks.into_iter().rev(), held_at_start, from, to, tip);
    if main_held.at_least {
        notes.push(
            "main moved outside the queue during a hold, or can't be read, so the end of the \
             hold isn't known: it is counted up to when main was last found broken"
                .to_string(),
        );
    }
    if unknown_at_start {
        main_held.at_least = true;
        notes.push("whether main was already held when the period began isn't stored".to_string());
    }

    let mut waits: Vec<i64> = tally.waits.values().flatten().copied().collect();
    waits.sort_unstable();
    let unknown_waits = (tally.waits.len() - waits.len()) as u64;
    if unknown_waits > 0 {
        notes.push(format!(
            "when {} that landed joined the queue isn't stored; the times leave that out",
            count(unknown_waits, "pull request", "pull requests")
        ));
    }
    let unknown_causes = tally.sent_back.get(&Cause::Unknown).copied();
    if let Some(n) = unknown_causes {
        notes.push(format!(
            "why the queue sent back {} isn't stored",
            count(n, "pull request", "pull requests")
        ));
    }
    let prs: BTreeSet<&Key> = tally.landings.values().flat_map(|l| &l.prs).collect();
    let (after_retry, flaky) = match tally.batches {
        0 => (None, Flakes::default()),
        _ => {
            let (n, flaky) = tally.after_retry(git, at)?;
            (Some(n), flaky)
        }
    };
    Ok(Report {
        history: Some(history),
        landed: prs.len() as u64,
        batches: tally.batches,
        versions: tally.versions,
        after_retry,
        flaky,
        to,
        median: median(&waits),
        longest: waits.last().copied(),
        unknown_waits,
        sent_back: tally.sent_back,
        untested: tally.untested,
        main_held,
        notes,
    })
}

// ---------------------------------------------------------------------------
// Printing.

/// How far back the history was found to go.
#[derive(Debug, Default)]
struct History {
    /// When it starts, if that is inside the period.
    starts: Option<i64>,
    /// It was read to where a shallow clone cut it off.
    shallow: bool,
}

#[derive(Debug, Default)]
struct Report {
    /// `None` if there is no queue.
    history: Option<History>,
    landed: u64,
    batches: u64,
    /// See [`Tally::versions`].
    versions: Vec<(Option<String>, u64)>,
    /// `None` if nothing landed, like the two times.
    after_retry: Option<u64>,
    median: Option<i64>,
    longest: Option<i64>,
    unknown_waits: u64,
    flaky: Flakes,
    /// The end of the period.
    to: i64,
    sent_back: BTreeMap<Cause, u64>,
    untested: u64,
    main_held: Held,
    notes: Vec<String>,
}

impl Report {
    fn sent_back(&self, cause: Cause) -> u64 {
        self.sent_back.get(&cause).copied().unwrap_or(0)
    }

    fn to_json(&self, since: &str, from: i64, to: i64) -> Value {
        let mut sent_back = json!({"total": self.sent_back.values().sum::<u64>()});
        for (cause, name, _) in Cause::ALL {
            sent_back[name] = json!(self.sent_back(cause));
        }
        let history = self.history.as_ref().map(|h| {
            json!({
                "covers_period": h.starts.is_none(),
                "starts": h.starts,
                "shallow": h.shallow,
            })
        });
        let mut doc = json!({
            "since": since,
            "from": from,
            "to": to,
            "history": history,
            "landed": {
                "pull_requests": self.landed,
                "batches": self.batches,
                "after_retry": self.after_retry,
            },
            "flaky": self.flaky.to_json(),
            "sent_back": sent_back,
            "could_not_test": self.untested,
            "main_held": {
                "seconds": self.main_held.secs,
                "at_least": self.main_held.at_least,
            },
            "queued_to_landed": {
                "median_seconds": self.median,
                "longest_seconds": self.longest,
                "unknown": self.unknown_waits,
            },
            "notes": self.notes,
        });
        if self.versions.len() > 1 {
            let versions = self.versions.iter();
            doc["versions"] = versions
                .map(|(version, n)| json!({"version": version, "batches": n}))
                .collect();
        }
        doc
    }

    fn to_text(&self, since: &str) -> String {
        let time = |secs: Option<i64>| secs.map_or("n/a".to_string(), duration);
        let landed = match self.landed {
            0 => "0".to_string(),
            n => format!("{n} in {}", count(self.batches, "batch", "batches")),
        };
        let retried = self
            .after_retry
            .map_or("n/a".to_string(), |n| n.to_string());
        let sent_back = self.sent_back.values().sum::<u64>().to_string();
        let mut rows = vec![
            ("pull requests landed", landed),
            ("  only after a retry", retried),
            ("sent back", sent_back),
        ];
        let causes: Vec<_> = Cause::ALL
            .iter()
            .map(|(cause, _, label)| (*cause, format!("  {label}"), self.sent_back(*cause)))
            // The last four show only when there are any.
            .filter(|(cause, _, n)| *cause < Cause::CiFiles || *n > 0)
            .collect();
        rows.extend(causes.iter().map(|(_, row, n)| (&**row, n.to_string())));
        // Rare, and nobody's failure.
        if self.untested > 0 {
            rows.push(("tries without CI", self.untested.to_string()));
        }
        let held = duration(self.main_held.secs);
        let held = match self.main_held.at_least {
            true => format!("at least {held}"),
            false => held,
        };
        rows.push(("main held as broken", held));
        rows.push(("queued to landed, median", time(self.median)));
        rows.push(("queued to landed, longest", time(self.longest)));

        let mut out = format!("merge queue, last {since}\n");
        for (name, value) in rows {
            out.push_str(&format!("  {name:<27}{value}\n"));
        }
        if self.versions.len() > 1 {
            let built = |(version, n): &(Option<String>, u64)| {
                let version = version.as_deref().unwrap_or("not stored");
                let version = version.replace(char::is_control, "?");
                format!("{version} ({})", count(*n, "batch", "batches"))
            };
            let versions: Vec<String> = self.versions.iter().map(built).collect();
            out.push_str(&format!("built by yonk: {}\n", versions.join(", ")));
        }
        out.push_str(&self.flaky.to_text(self.to));
        for note in &self.notes {
            out.push_str(&format!("note: {note}\n"));
        }
        out
    }
}

fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `secs` in its two largest units, such as `2h 5m`.
fn duration(secs: i64) -> String {
    let secs = secs.max(0);
    let parts = [
        (secs / 86_400, "d"),
        (secs / 3600 % 24, "h"),
        (secs / 60 % 60, "m"),
        (secs % 60, "s"),
    ];
    let first = parts.iter().position(|(n, _)| *n > 0).unwrap_or(3);
    let shown: Vec<String> = parts[first..]
        .iter()
        .take(2)
        .filter(|(n, _)| *n > 0 || secs == 0)
        .map(|(n, unit)| format!("{n}{unit}"))
        .collect();
    shown.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::queue::engine::{BrokenMain, Flaky};

    fn flaky(reason: &str, tests: &[&str]) -> Flaky {
        Flaky {
            pr: 1,
            reason: reason.into(),
            tests: tests.iter().map(|t| t.to_string()).collect(),
            tests_omitted: 0,
            secs: Some(1),
        }
    }

    fn sent_back(n: usize) -> Event {
        Event::Ejected {
            pr: n as u64,
            reason: "tests failed (exit status: 1)".into(),
        }
    }

    #[test]
    fn a_message_keeps_the_first_run_and_at_most_twenty_names() {
        let names: Vec<String> = (0..25).map(|i| format!("t{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut first = flaky("tests\nfailed", &names);
        first.tests_omitted = 2;
        let message = state::flaky_message("abc", &first);
        // The first line an older yonk reads is as it was.
        let old = message.lines().find(|l| l.starts_with("Yonk-Flaky: "));
        assert_eq!(old, Some("Yonk-Flaky: abc tests failed"));
        let kept = message.matches("\"t").count() - message.matches("\"tests\"").count();
        assert_eq!(kept, state::FLAKY_TEST_LIMIT, "{message}");
        assert!(message.contains("\"omitted\":7"), "{message}");
    }

    #[test]
    fn flaky_tests_are_sorted_and_the_text_names_ten() {
        let prs = vec![key(3, "c")];
        let record = |i: u64, tests: &[String]| FlakyLanding {
            commit: format!("c{i}"),
            time: i64::try_from(i).unwrap(),
            tests: tests.to_vec(),
            ..FlakyLanding::default()
        };
        let many: Vec<String> = (0..12).map(|i| format!("t{i:02}")).collect();
        let records = [record(1, &many), record(2, &many[11..])];
        let flakes = Flakes::of(records.into_iter().map(|r| (&prs, r)));
        assert_eq!(flakes.tests[0].name, "t11");
        assert_eq!(flakes.tests[0].failures, 2);
        assert_eq!(flakes.to_json()["tests"].as_array().unwrap().len(), 12);
        let text = flakes.to_text(100);
        assert!(text.contains("  2 more tests: see --json\n"), "{text}");
        assert!(!text.contains("t10"), "{text}");
        assert!(text.contains("of the first runs: unknown"), "{text}");
    }

    #[test]
    fn events_are_found_when_the_log_is_full() {
        let all: Vec<Event> = (0..LOG_LIMIT + 50).map(sent_back).collect();
        // (older log, newer log, new events)
        let cases = [
            (0..0, 0..0, Some(0)),
            (0..0, 0..2, Some(2)),
            (0..3, 0..3, Some(0)),
            (0..3, 0..4, Some(1)),
            (0..99, 0..100, Some(1)),
            (0..99, 1..101, Some(2)),
            (0..100, 0..100, Some(0)),
            (0..100, 1..101, Some(1)),
            (0..100, 3..103, Some(3)),
            // Shorter than before, a gap, and nothing in common.
            (0..3, 0..2, None),
            (0..3, 1..4, None),
            (0..3, 0..0, None),
            (0..20, 30..130, None),
        ];
        for (older, newer, want) in cases {
            let got = new_events(&all[newer.clone()], &all[older.clone()]);
            assert_eq!(got.map(<[_]>::len), want, "{older:?} -> {newer:?}");
            let new = want.map(|n| &all[newer.end - n..newer.end]);
            assert_eq!(got, new, "{older:?} -> {newer:?}");
        }
    }

    #[test]
    fn the_reasons_the_queue_writes_name_the_cause() {
        let quick = format!("{QUICK_FAILED} (exit status: 1)");
        let quick_slow = format!("{QUICK_FAILED}: timed out after 5 s");
        for (reason, want) in [
            (&*quick, Some(Cause::Quick)),
            (&*quick_slow, Some(Cause::Quick)),
            ("tests failed (exit status: 1)", Some(Cause::Tests)),
            ("tests timed out after 5 s", Some(Cause::Tests)),
            ("PR #5 conflicts with main: a.py", Some(Cause::Conflict)),
            (
                "PR #5 conflicts with main + #1: a.py",
                Some(Cause::Conflict),
            ),
            (
                "yonk check: 1 finding(s), first: PR #5 conflicts with x",
                Some(Cause::Check),
            ),
            (
                "CI files changed: `.github/workflows/ci.yml`. A person",
                Some(Cause::CiFiles),
            ),
            ("already on main", Some(Cause::Other)),
            ("no common history with main", Some(Cause::Other)),
            ("head 0123abcd not found", Some(Cause::Other)),
            (
                "not confirmed: the pull request is not open",
                Some(Cause::Other),
            ),
            ("PR # conflicts with main", None),
            ("policy: a.py: denied by rule r", Some(Cause::Policy)),
            ("flaked", None),
            ("", None),
        ] {
            assert_eq!(Cause::of_reason(reason), want, "{reason}");
        }
    }

    #[test]
    fn the_messages_of_the_queue_say_whether_main_is_broken() {
        let hold = state::Hold {
            main: BrokenMain {
                commit: "abc".into(),
                reason: "tests failed".into(),
            },
            tests: "t".into(),
            held: vec![(1, "def".into())],
        };
        let broken = main_mark(&state::hold_message(&hold));
        assert_eq!(broken, Some(Mark::Broken("abc".into())));
        let passed = main_mark(&state::main_message("abc", None));
        assert_eq!(passed, Some(Mark::Passed("abc".into())));
        for other in [
            "run",
            "enqueue #1",
            &state::flaky_message("abc", &flaky("ok", &[])),
        ] {
            assert_eq!(main_mark(other), None, "{other}");
        }
    }

    #[test]
    fn holds_are_added_up() {
        let broken = |c: &str| Mark::Broken(c.into());
        let passed = |c: &str| Mark::Passed(c.into());
        let landed = |c: &str| Mark::Landed(c.into());
        // The period is 100 to 200, and main is at `z` now.
        let cases = [
            ("nothing", None, vec![], 0, false),
            (
                "a landing ends it",
                None,
                vec![(110, broken("a")), (120, broken("a")), (150, landed("a"))],
                40,
                false,
            ),
            (
                "main passes after all",
                None,
                vec![(110, broken("a")), (115, passed("a"))],
                5,
                false,
            ),
            ("still held", None, vec![(180, broken("z"))], 20, false),
            (
                "two holds",
                None,
                vec![
                    (110, broken("a")),
                    (120, landed("a")),
                    (150, broken("b")),
                    (155, landed("b")),
                ],
                15,
                false,
            ),
            (
                "main moved to a commit that is broken too",
                None,
                vec![
                    (110, broken("a")),
                    (130, broken("a")),
                    (150, broken("b")),
                    (160, landed("b")),
                ],
                30,
                true,
            ),
            (
                "main moved, and nothing says when",
                None,
                vec![(110, broken("a")), (130, broken("a"))],
                20,
                true,
            ),
            (
                "held before",
                Some("a"),
                vec![(130, landed("a"))],
                30,
                false,
            ),
            ("held all the time", Some("z"), vec![], 100, false),
            (
                "times that go back",
                None,
                vec![(130, broken("a")), (120, landed("a"))],
                0,
                false,
            ),
        ];
        for (name, before, marks, secs, at_least) in cases {
            let before = before.map(str::to_string);
            let got = held(marks.into_iter(), before, 100, 200, || Ok("z".into()));
            assert_eq!(got, Held { secs, at_least }, "{name}");
        }
        let marks = [(110, broken("a"))].into_iter();
        let got = held(marks, None, 100, 200, || bail!("no main"));
        let unknown = Held {
            secs: 0,
            at_least: true,
        };
        assert_eq!(got, unknown);
    }

    #[test]
    fn medians_and_durations() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[7]), Some(7));
        assert_eq!(median(&[1, 2, 9]), Some(2));
        assert_eq!(median(&[1, 2, 4, 9]), Some(3));
        for (secs, want) in [
            (-5, "0s"),
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (750, "12m 30s"),
            (3605, "1h"),
            (90_000, "1d 1h"),
        ] {
            assert_eq!(duration(secs), want);
        }
    }

    #[test]
    fn a_period_is_a_number_and_a_unit() {
        for (text, want) in [
            ("90m", 5400),
            ("12h", 43_200),
            ("7d", 604_800),
            ("2w", 1_209_600),
        ] {
            assert_eq!(parse_since(text).unwrap().secs, want, "{text}");
        }
        for bad in ["", "7", "d", "0d", "+7d", "-7d", "7x", "7 d", "é", "7é"] {
            assert!(parse_since(bad).is_err(), "{bad}");
        }
        for huge in ["99999999999999999999d", "9223372036854775807w"] {
            assert!(parse_since(huge).is_err(), "{huge}");
        }
    }
}
