//! Queue state on disk: JSON in a commit on the ref [`QUEUE_REF`], so the
//! queue needs no server. Each save is a new commit whose parent is the
//! state it replaces, and the ref moves by compare-and-swap (`git
//! update-ref <ref> <new> <old>` locally, a non-forced push remotely), so two
//! writers can never silently overwrite each other.
//!
//! Why the latest ejected PRs failed is in a second file of the same commit
//! ([`Failure`]), which older versions of yonk ignore. Whoever can read the
//! repository can read both.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

use super::engine::{BrokenMain, Entry, Event, State, Step, Touch};
use super::error::{bail, Context, Result};
use super::git::{one_line, Git};
use crate::failure::Report;
use crate::policy::ActorKind;

/// The ref that holds the queue.
pub const QUEUE_REF: &str = "refs/yonk/queue";
/// The file inside the state commit.
const FILE: &str = "queue.json";
const VERSION: u64 = 1;
/// Written only while a PR is urgent, so that an older yonk, which would let
/// split batches go first and forget the mark, stops with an error instead.
const URGENT_VERSION: u64 = 2;
/// The file next to it that says why PRs failed.
const FAILURES_FILE: &str = "failures.json";
const FAILURES_VERSION: u64 = 1;
/// The most failures the queue keeps, one per PR.
pub const FAILURE_LIMIT: usize = 50;

/// Why a PR was ejected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub pr: u64,
    pub report: Report,
}

/// The queue state plus the commit it was read from (for compare-and-swap).
pub struct Stored {
    pub state: State,
    pub commit: Option<String>,
}

/// The id of the ref called exactly `name` in `listed`, lines of
/// `<id>\t<ref>`. Git matches ref names loosely: `ls-remote` by suffix (so
/// `refs/yonk/queue` also lists the branch `refs/heads/refs/yonk/queue`),
/// `for-each-ref` by leading path components, and `rev-parse` falls back to
/// such a branch.
pub(super) fn exact_ref<'a>(listed: &'a str, name: &str) -> Option<&'a str> {
    listed
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find_map(|(id, found)| (found == name).then_some(id))
}

/// Read the queue, from `remote` if given (its ref wins over the local one).
pub fn load(git: &Git, remote: Option<&str>) -> Result<Stored> {
    let commit = match remote {
        Some(remote) => {
            let listed = git.run(&["ls-remote", "--", remote, QUEUE_REF])?;
            match exact_ref(&listed, QUEUE_REF) {
                // No fetch: it would copy a lookalike into our queue ref.
                None => None,
                Some(id) => {
                    let spec = format!("+{QUEUE_REF}:{QUEUE_REF}");
                    git.run(&["fetch", "--quiet", "--no-tags", remote, &spec])?;
                    Some(id.to_string())
                }
            }
        }
        None => {
            let format = "--format=%(objectname)%09%(refname)";
            let listed = git.run(&["for-each-ref", format, QUEUE_REF])?;
            exact_ref(&listed, QUEUE_REF).map(str::to_string)
        }
    };
    let state = match &commit {
        None => State::default(),
        Some(c) => {
            let text = git.run(&["cat-file", "blob", &format!("{c}:{FILE}")])?;
            from_json(&text).with_context(|| format!("reading the queue state in {QUEUE_REF}"))?
        }
    };
    Ok(Stored { state, commit })
}

/// Save `state` over `stored.commit`. Fails if the queue ref moved since it
/// was loaded (another queue process wrote it): reload and retry. The stored
/// failures stay as they are; [`save_step`] updates them.
pub fn save(
    git: &Git,
    remote: Option<&str>,
    old: Option<&str>,
    state: &State,
    why: &str,
) -> Result<String> {
    // Dropped if it can't be read, as in `save_step`. Reading it also fetches
    // it in a partial clone: `git mktree` refuses an object that is not there.
    let failures = old
        .and_then(|old| failures_blob(git, old).ok().flatten())
        .filter(|blob| git.run(&["cat-file", "-e", blob]).is_ok());
    save_with(git, remote, old, state, why, failures)
}

/// Like [`save`], for the state after `step`: an ejected PR's `report`
/// replaces what was stored about that PR, and landed PRs are forgotten. Only
/// the last [`FAILURE_LIMIT`] are kept. Failures that can't be read count as
/// none: they are only a note and must not block the queue.
pub fn save_step(
    git: &Git,
    remote: Option<&str>,
    old: Option<&str>,
    state: &State,
    why: &str,
    step: &Step,
    report: Option<&Report>,
) -> Result<String> {
    let gone: Vec<u64> = match step {
        Step::Ejected { pr, .. } => vec![*pr],
        Step::Landed { prs, .. } => prs.iter().map(|(pr, _)| *pr).collect(),
        Step::Idle | Step::Split { .. } | Step::MainMoved => {
            return save(git, remote, old, state, why);
        }
    };
    let mut failures = old
        .and_then(|old| load_failures(git, old).ok())
        .unwrap_or_default();
    failures.retain(|f| !gone.contains(&f.pr));
    if let (Step::Ejected { pr, .. }, Some(report)) = (step, report) {
        failures.push(Failure {
            pr: *pr,
            report: report.clone(),
        });
    }
    let extra = failures.len().saturating_sub(FAILURE_LIMIT);
    failures.drain(..extra);
    let blob = match failures.is_empty() {
        true => None,
        false => Some(write_blob(git, &failures_text(&failures)?)?),
    };
    save_with(git, remote, old, state, why, blob)
}

/// The failures stored in the state commit `commit`, newest last.
pub fn load_failures(git: &Git, commit: &str) -> Result<Vec<Failure>> {
    let Some(blob) = failures_blob(git, commit)? else {
        return Ok(Vec::new());
    };
    let text = git.run(&["cat-file", "blob", &blob])?;
    failures_from_text(&text).with_context(|| format!("reading {FAILURES_FILE} in {QUEUE_REF}"))
}

/// The id of the failures file in `commit`, if it has one.
fn failures_blob(git: &Git, commit: &str) -> Result<Option<String>> {
    // `--full-tree`: the repository path may be a subdirectory.
    let listed = git.run(&["ls-tree", "--full-tree", commit, "--", FAILURES_FILE])?;
    Ok(listed
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, name)| *name == FAILURES_FILE)
        .find_map(|(meta, _)| meta.strip_prefix("100644 blob "))
        .map(str::to_string))
}

fn failures_text(failures: &[Failure]) -> Result<String> {
    #[derive(Serialize)]
    struct File<'a> {
        version: u64,
        failures: &'a [Failure],
    }
    let file = File {
        version: FAILURES_VERSION,
        failures,
    };
    let text = serde_json::to_string_pretty(&file).context("writing the queue failures")?;
    Ok(text + "\n")
}

fn failures_from_text(text: &str) -> Result<Vec<Failure>> {
    #[derive(Deserialize)]
    struct File {
        version: u64,
        failures: Vec<Failure>,
    }
    let file: File = serde_json::from_str(text).context("not a list of failures")?;
    if file.version != FAILURES_VERSION {
        bail!("unsupported version {}", file.version);
    }
    Ok(file.failures)
}

pub(super) fn write_blob(git: &Git, text: &str) -> Result<String> {
    let id = git.run_stdin(&["hash-object", "-w", "--stdin"], text.as_bytes())?;
    Ok(id.trim().to_string())
}

/// Save `state`, with the blob `failures` as the failures file if given.
fn save_with(
    git: &Git,
    remote: Option<&str>,
    old: Option<&str>,
    state: &State,
    why: &str,
    failures: Option<String>,
) -> Result<String> {
    let mut files = format!(
        "100644 blob {}\t{FILE}\n",
        write_blob(git, &to_text(state)?)?
    );
    if let Some(blob) = failures {
        files.push_str(&format!("100644 blob {blob}\t{FAILURES_FILE}\n"));
    }
    let tree = git.run_stdin(&["mktree"], files.as_bytes())?;
    // The message goes through stdin: one that lists held PRs can be long.
    let mut args = vec!["commit-tree", tree.trim(), "-F", "-"];
    if let Some(old) = old {
        args.extend(["-p", old]);
    }
    let message = format!("{why}\n");
    let commit = git.run_stdin(&args, message.as_bytes())?;
    let commit = commit.trim().to_string();
    match remote {
        None => {
            let ok = git.update_ref(QUEUE_REF, &commit, old)?;
            if !ok {
                bail!("the queue changed while this command ran; run it again");
            }
        }
        Some(remote) => {
            // A non-forced push only succeeds as a fast-forward of the state
            // we read, so it is a compare-and-swap on the remote ref.
            let spec = format!("{commit}:{QUEUE_REF}");
            // But two savers can make the same commit (same state, parent and
            // second), and Git calls the later push "up to date": it lost too.
            // Match the whole status, as a pre-push hook may print here.
            let up_to_date = format!("=\t{spec}\t");
            let lost = match git.run(&["push", "--porcelain", remote, &spec]) {
                Ok(out) => out.lines().any(|line| line.starts_with(&up_to_date)),
                Err(_) => true,
            };
            if lost {
                bail!("the remote queue changed while this command ran; run it again");
            }
            git.run(&["update-ref", QUEUE_REF, &commit])?;
        }
    }
    Ok(commit)
}

/// Marks a flaky landing in the message of the commit that saved it. The
/// state file has no place for it: older versions of yonk must still read it.
const FLAKY: &str = "Yonk-Flaky: ";

/// The message to [`save`] a flaky landing with: `commit` became main after a
/// retry, and its first run failed with `reason`.
pub fn flaky_message(commit: &str, reason: &str) -> String {
    let reason = reason.replace(char::is_control, " ");
    format!("run\n\n{FLAKY}{commit} {reason}")
}

/// The latest flaky landings recorded up to the state commit `at`, newest
/// first: the commit that landed and why its first run failed.
pub fn flaky_landings(git: &Git, at: &str) -> Result<Vec<(String, String)>> {
    let grep = format!("--grep={FLAKY}");
    let messages = git.run(&[
        "log",
        "--fixed-strings",
        &grep,
        "-n",
        "100",
        "--format=%B",
        at,
        "--",
    ])?;
    Ok(messages
        .lines()
        .filter_map(|line| line.strip_prefix(FLAKY)?.split_once(' '))
        .map(|(commit, reason)| (commit.to_string(), reason.to_string()))
        .collect())
}

/// Marks, like [`FLAKY`], what a test of main itself found.
const MAIN: &str = "Yonk-Main: ";

/// The message to [`save`] the result of testing main at `commit` with:
/// `broken` is why its tests failed, or `None` if they passed.
pub fn main_message(commit: &str, broken: Option<&str>) -> String {
    let result = match broken {
        Some(reason) => format!("broken {}", reason.replace(char::is_control, " ")),
        None => "ok".into(),
    };
    format!("run\n\n{MAIN}{commit} {result}")
}

/// Follows the [`MAIN`] line of a broken main: the PRs held for it.
const HELD: &str = "Yonk-Held: ";

/// PRs held because main fails its own tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    pub main: BrokenMain,
    /// Names the test command that main failed, as one word: the hold means
    /// nothing to another command.
    pub tests: String,
    /// The held PRs, at these heads.
    pub held: Vec<(u64, String)>,
}

/// The message to [`save`] a hold with.
pub fn hold_message(hold: &Hold) -> String {
    let mut message = main_message(&hold.main.commit, Some(&hold.main.reason));
    message.push_str(&format!("\n{HELD}{}", hold.tests));
    for (pr, head) in &hold.held {
        message.push_str(&format!(" {pr}:{head}"));
    }
    message
}

/// The hold recorded last, up to the state commit `at`; `None` if main was
/// never found broken, or passed since. Main may have moved meanwhile: compare
/// the commit with its tip.
pub fn last_hold(git: &Git, at: &str) -> Result<Option<Hold>> {
    let grep = format!("--grep={MAIN}");
    let messages = git.run(&[
        "log",
        "--fixed-strings",
        &grep,
        "-n",
        "100",
        "--format=%B",
        at,
        "--",
    ])?;
    let mut lines = messages.lines();
    let Some(Some(main)) = lines.find_map(parse_main) else {
        return Ok(None);
    };
    let mut words = lines
        .next()
        .and_then(|line| line.strip_prefix(HELD))
        .unwrap_or_default()
        .split(' ');
    Ok(Some(Hold {
        main,
        tests: words.next().unwrap_or_default().to_string(),
        held: words
            .filter_map(|word| word.split_once(':'))
            .filter_map(|(pr, head)| Some((pr.parse().ok()?, head.to_string())))
            .collect(),
    }))
}

/// The result in one line of a [`main_message`]; `None` for any other line.
fn parse_main(line: &str) -> Option<Option<BrokenMain>> {
    let (commit, result) = line.strip_prefix(MAIN)?.split_once(' ')?;
    if result == "ok" {
        return Some(None);
    }
    let reason = result.strip_prefix("broken ")?;
    Some(Some(BrokenMain {
        commit: commit.to_string(),
        reason: reason.to_string(),
    }))
}

/// Marks, like [`FLAKY`], that a landed PR changed CI files:
/// `#<pr> <commit it landed as> <note>`.
const CI: &str = "Yonk-Ci: ";

/// `why`, a message to [`save`] a landing as `commit` with, plus the notes of
/// [`super::git::GitBackend::ci_notes`] about its PRs.
pub fn with_ci_notes(mut why: String, commit: &str, notes: &[(u64, String)]) -> String {
    for (pr, note) in notes {
        // A message of one line has no body yet.
        why.push_str(if why.contains('\n') { "\n" } else { "\n\n" });
        let note = note.replace(char::is_control, " ");
        why.push_str(&format!("{CI}#{pr} {commit} {note}"));
    }
    why
}

/// The note recorded, up to the state commit `at`, about `pr` landing as
/// `commit`; `None` if there is none.
pub fn ci_note(git: &Git, at: &str, pr: u64, commit: &str) -> Result<Option<String>> {
    let trailer = format!("{CI}#{pr} {commit} ");
    let grep = format!("--grep={trailer}");
    let messages = git.run(&[
        "log",
        "--fixed-strings",
        &grep,
        "-n",
        "100",
        "--format=%B",
        at,
        "--",
    ])?;
    let note = messages.lines().find_map(|l| l.strip_prefix(&trailer));
    Ok(note.map(str::to_string))
}

/// Marks, like [`FLAKY`], what became of a repair of an ejected PR
/// (`yonk queue run --fix-command`): `#<pr> <what became of it>`.
const REPAIR: &str = "Yonk-Repair: ";

/// The message to [`save`] what became of a repair of `pr` with. `subject`
/// must not be `enqueue #<pr>`: that means a person queued the PR.
pub fn repair_message(subject: &str, pr: u64, note: &str) -> String {
    let note = note.replace(char::is_control, " ");
    format!("{subject}\n\n{REPAIR}#{pr} {note}")
}

/// What became of the repair of `pr`, up to the state commit `at`; `None` if
/// none was tried since a person queued it last.
pub fn last_repair(git: &Git, at: &str, pr: u64) -> Result<Option<String>> {
    let trailer = format!("{REPAIR}#{pr} ");
    let enqueued = format!("enqueue #{pr}");
    let messages = git.run(&[
        "log",
        "--first-parent",
        "--fixed-strings",
        &format!("--grep={trailer}"),
        &format!("--grep={enqueued}"),
        "-z",
        "--format=%B",
        at,
        "--",
    ])?;
    for message in messages.split('\0') {
        // A person's enqueue: the subject alone, not `enqueue #<pr>0`.
        if message.lines().next() == Some(enqueued.as_str()) {
            break;
        }
        if let Some(note) = message.lines().find_map(|l| l.strip_prefix(&trailer)) {
            return Ok(Some(note.to_string()));
        }
    }
    Ok(None)
}

/// Names who queued a PR, in the message of the commit that queued it. The
/// state file has no place for it: older versions of yonk must still read it.
const BY: &str = "Yonk-By: ";

/// The message to [`save`] a PR queued by a person or program with. `by` names
/// them, if that is known.
pub fn enqueue_message(pr: u64, by: Option<&str>) -> String {
    let subject = format!("enqueue #{pr}");
    match by.map(one_line).filter(|by| !by.is_empty()) {
        Some(by) => format!("{subject}\n\n{BY}{by}"),
        None => subject,
    }
}

/// Who queued `pr` last, up to the state commit `at`; `None` if they gave no
/// name or the queue itself put it back after a repair.
pub fn queued_by(git: &Git, at: &str, pr: u64) -> Result<Option<String>> {
    let enqueued = format!("enqueue #{pr}");
    // A repair's subject (`yonk queue run --fix-command`).
    let requeued = format!("requeue #{pr}");
    // Matches `enqueue #<pr>0` too.
    let messages = git.run(&[
        "log",
        "--first-parent",
        "--fixed-strings",
        &format!("--grep={enqueued}"),
        &format!("--grep={requeued}"),
        "-z",
        "--format=%B",
        at,
        "--",
    ])?;
    for message in messages.split('\0') {
        let subject = message.lines().next().unwrap_or_default();
        if subject == enqueued {
            let by = message.lines().find_map(|l| l.strip_prefix(BY));
            return Ok(by.map(str::to_string));
        }
        if subject == requeued {
            return Ok(None);
        }
    }
    Ok(None)
}

/// Whether `pr` was queued or taken out after the state commit `from`, up to
/// `to`, whether or not that changed the queue.
pub fn requested_since(git: &Git, from: &str, to: &str, pr: u64) -> Result<bool> {
    let range = format!("{from}..{to}");
    let subjects = git.run(&["log", "--format=%s", &range, "--"])?;
    let (enqueued, dequeued) = (format!("enqueue #{pr}"), format!("dequeue #{pr}"));
    Ok(subjects.lines().any(|l| l == enqueued || l == dequeued))
}

/// The exact text of the state file. Other clones read this file, so its bytes
/// must not depend on the build: a [`Value`] orders its keys by whether some
/// crate enables serde_json's `preserve_order`, while these structs always
/// write their fields in declaration order.
pub fn to_text(state: &State) -> Result<String> {
    #[derive(Serialize)]
    struct File<'a> {
        version: u64,
        entries: Vec<FileEntry<'a>>,
        splits: &'a [Vec<u64>],
        log: Vec<FileEvent<'a>>,
        #[serde(skip_serializing_if = "<[u64]>::is_empty")]
        urgent: &'a [u64],
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        titles: &'a BTreeMap<u64, String>,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        actors: &'a BTreeMap<u64, ActorKind>,
    }
    #[derive(Serialize)]
    struct FileEntry<'a> {
        pr: u64,
        head: &'a str,
        touches: Vec<FileTouch<'a>>,
    }
    #[derive(Serialize)]
    struct FileTouch<'a> {
        path: &'a str,
        entity: Option<&'a str>,
    }
    #[derive(Serialize)]
    #[serde(tag = "event", rename_all = "lowercase")]
    enum FileEvent<'a> {
        Landed {
            prs: &'a [u64],
            commit: &'a str,
            base: &'a str,
        },
        Ejected {
            pr: u64,
            reason: &'a str,
        },
    }

    let entries = state.entries.iter().map(|e| FileEntry {
        pr: e.pr,
        head: &e.head,
        touches: e
            .touches
            .iter()
            .map(|t| FileTouch {
                path: &t.path,
                entity: t.entity.as_deref(),
            })
            .collect(),
    });
    let log = state.log.iter().map(|ev| match ev {
        Event::Landed { prs, commit, base } => FileEvent::Landed { prs, commit, base },
        Event::Ejected { pr, reason } => FileEvent::Ejected { pr: *pr, reason },
    });
    let file = File {
        version: version_of(state),
        entries: entries.collect(),
        splits: &state.splits,
        log: log.collect(),
        urgent: &state.urgent,
        titles: &state.titles,
        actors: &state.actors,
    };
    let text = serde_json::to_string_pretty(&file).context("writing the queue state")?;
    Ok(text + "\n")
}

fn version_of(state: &State) -> u64 {
    match state.urgent.is_empty() {
        true => VERSION,
        false => URGENT_VERSION,
    }
}

/// The state as a JSON value, to build other documents from. The state file
/// itself is written by [`to_text`].
pub fn to_json(state: &State) -> Value {
    let entries: Vec<Value> = state
        .entries
        .iter()
        .map(|e| {
            let touches: Vec<Value> = e
                .touches
                .iter()
                .map(|t| json!({"path": t.path, "entity": t.entity}))
                .collect();
            json!({"pr": e.pr, "head": e.head, "touches": touches})
        })
        .collect();
    let log: Vec<Value> = state
        .log
        .iter()
        .map(|ev| match ev {
            Event::Landed { prs, commit, base } => {
                json!({"event": "landed", "prs": prs, "commit": commit, "base": base})
            }
            Event::Ejected { pr, reason } => {
                json!({"event": "ejected", "pr": pr, "reason": reason})
            }
        })
        .collect();
    let mut value = json!({
        "version": version_of(state),
        "entries": entries,
        "splits": state.splits,
        "log": log,
    });
    if !state.urgent.is_empty() {
        value["urgent"] = json!(state.urgent);
    }
    if !state.titles.is_empty() {
        value["titles"] = json!(state.titles);
    }
    if !state.actors.is_empty() {
        value["actors"] = json!(state.actors);
    }
    value
}

/// Parse the text of a state file. [`to_text`] writes every field, so a
/// missing one is an error: an entry whose touches got lost must not read as
/// one that touches nothing.
pub fn from_json(text: &str) -> Result<State> {
    let v: Value = serde_json::from_str(text).context("queue state is not JSON")?;
    let obj = v.as_object().context("queue state is not an object")?;
    let version = obj.get("version").and_then(Value::as_u64).unwrap_or(0);
    if version != VERSION && version != URGENT_VERSION {
        bail!(
            "unsupported queue state version {version} \
             (this yonk reads {VERSION} and {URGENT_VERSION})"
        );
    }
    let mut state = State::default();
    if version == URGENT_VERSION {
        state.urgent = array(obj, "urgent")?
            .iter()
            .map(|p| p.as_u64().context("urgent PR is not a number"))
            .collect::<Result<_>>()?;
    }
    // Only a note for squash commits: missing or odd ones are left out.
    if let Some(titles) = obj.get("titles").and_then(Value::as_object) {
        state.titles = titles
            .iter()
            .filter_map(|(pr, t)| Some((pr.parse().ok()?, t.as_str()?.to_string())))
            .collect();
    }
    // A mark that is missing or odd reads as an agent's, the stricter one.
    if let Some(actors) = obj.get("actors").and_then(Value::as_object) {
        state.actors = actors
            .iter()
            .filter_map(|(pr, a)| Some((pr.parse().ok()?, ActorKind::deserialize(a).ok()?)))
            .collect();
    }
    for e in array(obj, "entries")? {
        let e = e.as_object().context("queue entry is not an object")?;
        let mut touches = Vec::new();
        for t in array(e, "touches")? {
            let t = t.as_object().context("touch is not an object")?;
            touches.push(Touch {
                path: string(t, "path")?,
                entity: match t.get("entity") {
                    Some(Value::Null) => None,
                    _ => Some(string(t, "entity")?),
                },
            });
        }
        state.entries.push(Entry {
            pr: number(e, "pr")?,
            head: string(e, "head")?,
            touches,
        });
    }
    for s in array(obj, "splits")? {
        let s = s.as_array().context("split is not an array")?;
        let prs = s
            .iter()
            .map(|p| p.as_u64().context("split holds a non-number"))
            .collect::<Result<Vec<u64>>>()?;
        state.splits.push(prs);
    }
    for ev in array(obj, "log")? {
        let ev = ev.as_object().context("log event is not an object")?;
        state
            .log
            .push(match ev.get("event").and_then(Value::as_str) {
                Some("landed") => Event::Landed {
                    prs: array(ev, "prs")?
                        .iter()
                        .map(|p| p.as_u64().context("landed PR is not a number"))
                        .collect::<Result<_>>()?,
                    commit: string(ev, "commit")?,
                    base: string(ev, "base")?,
                },
                Some("ejected") => Event::Ejected {
                    pr: number(ev, "pr")?,
                    reason: string(ev, "reason")?,
                },
                other => bail!("unknown queue event {other:?}"),
            });
    }
    Ok(state)
}

fn array<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a [Value]> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .with_context(|| format!("`{key}` is missing or not an array"))
}

fn string(obj: &Map<String, Value>, key: &str) -> Result<String> {
    Ok(obj
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("`{key}` is missing or not a string"))?
        .to_string())
}

fn number(obj: &Map<String, Value>, key: &str) -> Result<u64> {
    obj.get(key)
        .and_then(Value::as_u64)
        .with_context(|| format!("`{key}` is missing or not a number"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    /// The branch `git push <remote> <id>:refs/heads/refs/yonk/queue` makes.
    const DECOY_REF: &str = "refs/heads/refs/yonk/queue";

    fn init(tag: &str, bare: bool) -> (TempDir, Git) {
        let dir = TempDir::new(tag);
        let git = Git {
            repo: dir.path().to_path_buf(),
        };
        let mut args = vec!["init", "-q"];
        if bare {
            args.push("--bare");
        }
        git.run(&args).unwrap();
        (dir, git)
    }

    #[test]
    fn who_queued_is_kept_and_an_odd_mark_reads_as_an_agents() {
        let mut state = state_with(1);
        state.actors.insert(1, ActorKind::Human);
        let text = to_text(&state).unwrap();
        assert_eq!(from_json(&text).unwrap(), state);
        for odd in [r#""root""#, "7", "null"] {
            let text = text.replace(r#""human""#, odd);
            assert!(from_json(&text).unwrap().actors.is_empty(), "{odd}");
        }
        state.remove(1);
        assert!(state.actors.is_empty());
    }

    fn state_with(pr: u64) -> State {
        State {
            entries: vec![Entry {
                pr,
                head: "abc".into(),
                touches: vec![],
            }],
            ..State::default()
        }
    }

    #[test]
    fn exact_ref_ignores_other_refs() {
        for (listed, want) in [
            ("", None),
            ("d\trefs/heads/refs/yonk/queue\n", None),
            ("d\trefs/yonk/queue/x\n", None),
            ("d\trefs/yonk/queue2\n", None),
            ("refs/yonk/queue\n", None),
            ("a\trefs/yonk/queue\n", Some("a")),
            (
                "a\trefs/yonk/queue\nd\trefs/heads/refs/yonk/queue\n",
                Some("a"),
            ),
            (
                "d\trefs/heads/refs/yonk/queue\na\trefs/yonk/queue\n",
                Some("a"),
            ),
        ] {
            assert_eq!(exact_ref(listed, QUEUE_REF), want, "{listed:?}");
        }
    }

    #[test]
    fn load_remote_ignores_a_branch_named_like_the_queue() {
        let (_writer_dir, writer) = init("queue-decoy-writer", false);
        let decoy = save(&writer, None, None, &state_with(666), "decoy").unwrap();
        let push_decoy = format!("{decoy}:{DECOY_REF}");

        // Only the decoy: the queue is empty, and nothing is fetched.
        let (remote_dir, _remote) = init("queue-decoy-only", true);
        let remote = remote_dir.path().to_str().unwrap();
        writer.run(&["push", "-q", remote, &push_decoy]).unwrap();
        let (_reader_dir, reader) = init("queue-decoy-reader", false);
        let stored = load(&reader, Some(remote)).unwrap();
        assert_eq!(stored.state, State::default());
        assert_eq!(stored.commit, None);
        assert_eq!(reader.run(&["for-each-ref", QUEUE_REF]).unwrap(), "");

        // Both: the queue wins. It is saved first, as git refuses to push the
        // queue ref while only the decoy exists.
        let (remote_dir, _remote) = init("queue-decoy-both", true);
        let remote = remote_dir.path().to_str().unwrap();
        let real = save(&writer, Some(remote), None, &state_with(7), "real").unwrap();
        writer.run(&["push", "-q", remote, &push_decoy]).unwrap();
        let stored = load(&reader, Some(remote)).unwrap();
        assert_eq!(stored.state, state_with(7));
        assert_eq!(stored.commit, Some(real));
    }

    #[test]
    fn load_local_ignores_a_branch_named_like_the_queue() {
        let (_dir, git) = init("queue-decoy-local", false);
        let decoy = save(&git, None, None, &state_with(666), "decoy").unwrap();
        git.run(&["update-ref", DECOY_REF, &decoy]).unwrap();
        git.run(&["update-ref", "-d", QUEUE_REF]).unwrap();
        let stored = load(&git, None).unwrap();
        assert_eq!(stored.state, State::default());
        assert_eq!(stored.commit, None);

        let real = save(&git, None, None, &state_with(7), "real").unwrap();
        let stored = load(&git, None).unwrap();
        assert_eq!(stored.state, state_with(7));
        assert_eq!(stored.commit, Some(real));
    }

    #[test]
    fn load_reports_a_failed_git_command() {
        let (_dir, git) = init("queue-load-fails", false);
        assert!(load(&git, Some("/nonexistent/yonk-remote")).is_err());
        let gone = Git {
            repo: "/nonexistent/yonk-repo".into(),
        };
        assert!(load(&gone, None).is_err());
    }

    #[test]
    fn broken_main_is_the_newest_marker() {
        let (_dir, git) = init("queue-broken-main", false);
        let mut at: Option<String> = None;
        let broken = |commit: &str, reason: &str| {
            Some(BrokenMain {
                commit: commit.into(),
                reason: reason.into(),
            })
        };
        let marker_inside = format!("run\n\nsee {MAIN}c9 broken no");
        for (why, want) in [
            ("run".to_string(), None),
            (
                main_message("c1", Some("exit\nYonk-Main: c1 ok\r\t1")),
                broken("c1", "exit Yonk-Main: c1 ok  1"),
            ),
            // Other saves, even ones that mention the marker, change nothing.
            (
                "enqueue #2".to_string(),
                broken("c1", "exit Yonk-Main: c1 ok  1"),
            ),
            (marker_inside, broken("c1", "exit Yonk-Main: c1 ok  1")),
            (main_message("c1", None), None),
            (
                main_message("c2", Some("timed out")),
                broken("c2", "timed out"),
            ),
        ] {
            let commit = save(&git, None, at.as_deref(), &state_with(1), &why).unwrap();
            let hold = last_hold(&git, &commit).unwrap();
            assert_eq!(hold.map(|h| h.main), want, "{why:?}");
            at = Some(commit);
        }
        assert!(last_hold(&git, "no-such-commit").is_err());
    }

    /// As written before holds existed: the same file format, and a message
    /// with no marker.
    #[test]
    fn a_state_saved_before_holds_loads_with_none() {
        let (_dir, git) = init("queue-old-state", false);
        let old = r#"{
  "version": 1,
  "entries": [{"pr": 7, "head": "abc", "touches": []}],
  "splits": [[7]],
  "log": [{"event": "ejected", "pr": 3, "reason": "tests failed"}]
}"#;
        let blob = git
            .run_stdin(&["hash-object", "-w", "--stdin"], old.as_bytes())
            .unwrap();
        let listing = format!("100644 blob {}\t{FILE}\n", blob.trim());
        let tree = git.run_stdin(&["mktree"], listing.as_bytes()).unwrap();
        let commit = git.run(&["commit-tree", tree.trim(), "-m", "run"]).unwrap();
        let commit = commit.trim();
        git.run(&["update-ref", QUEUE_REF, commit]).unwrap();

        let stored = load(&git, None).unwrap();
        assert_eq!(stored.commit.as_deref(), Some(commit));
        assert_eq!(stored.state.entries, state_with(7).entries);
        assert_eq!(stored.state.splits, [[7]]);
        assert_eq!(stored.state.log.len(), 1);
        assert_eq!(last_hold(&git, commit).unwrap(), None);
    }

    #[test]
    fn a_hold_round_trips_whatever_its_size() {
        let (_dir, git) = init("queue-hold", false);
        let mut at: Option<String> = None;
        // The last one is more than one command-line argument can hold.
        for n in [1, 2, 5000] {
            let hold = Hold {
                main: BrokenMain {
                    commit: format!("c{n}"),
                    reason: "tests failed (exit status: 1)".into(),
                },
                tests: "abc".into(),
                held: (1..=n).map(|pr| (pr, format!("{pr:040x}"))).collect(),
            };
            let why = hold_message(&hold);
            let commit = save(&git, None, at.as_deref(), &state_with(1), &why).unwrap();
            assert_eq!(last_hold(&git, &commit).unwrap(), Some(hold), "{n}");
            at = Some(commit);
        }
    }

    #[test]
    fn urgent_prs_are_kept_in_a_version_older_yonks_refuse() {
        let mut state = state_with(7);
        let plain = to_text(&state).unwrap();
        assert!(plain.contains("\"version\": 1,"), "{plain}");
        assert!(!plain.contains("urgent"), "{plain}");
        assert_eq!(from_json(&plain).unwrap(), state);

        state.urgent = vec![7];
        let text = to_text(&state).unwrap();
        assert!(text.contains("\"version\": 2,"), "{text}");
        assert_eq!(from_json(&text).unwrap(), state);
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            to_json(&state)
        );
        // The list must not get lost.
        let lost = r#"{"version": 2, "entries": [], "splits": [], "log": []}"#;
        assert!(from_json(lost).is_err());
    }

    #[test]
    fn json_round_trip() {
        let state = State {
            urgent: vec![],
            actors: BTreeMap::new(),
            titles: BTreeMap::from([(7, "Fix \"it\"".to_string())]),
            entries: vec![
                Entry {
                    pr: 7,
                    head: "abc".into(),
                    touches: vec![Touch::entity("a.ts", "f"), Touch::file("b.txt")],
                },
                Entry {
                    pr: 9,
                    head: "def".into(),
                    touches: vec![],
                },
            ],
            splits: vec![vec![7], vec![9]],
            log: vec![
                Event::Landed {
                    prs: vec![1, 2],
                    commit: "c".into(),
                    base: "b".into(),
                },
                Event::Ejected {
                    pr: 3,
                    reason: "tests failed".into(),
                },
            ],
        };
        let text = serde_json::to_string(&to_json(&state)).unwrap();
        assert_eq!(from_json(&text).unwrap(), state);
    }

    #[test]
    fn bad_state_is_an_error_not_a_panic() {
        for text in [
            "",
            "[]",
            "{}",
            r#"{"version": 1}"#,
            r#"{"version": 2, "entries": [], "splits": [], "log": []}"#,
            r#"{"version": 1, "entries": 3, "splits": [], "log": []}"#,
            r#"{"version": 1, "entries": [{"pr": "x", "head": "h", "touches": []}], "splits": [], "log": []}"#,
            r#"{"version": 1, "entries": [], "splits": [["a"]], "log": []}"#,
            r#"{"version": 1, "entries": [], "splits": [], "log": [{"event": "exploded"}]}"#,
            // One field is missing.
            r#"{"version": 1, "splits": [], "log": []}"#,
            r#"{"version": 1, "entries": [], "log": []}"#,
            r#"{"version": 1, "entries": [], "splits": []}"#,
            r#"{"version": 1, "entries": [{"pr": 1, "head": "h"}], "splits": [], "log": []}"#,
            r#"{"version": 1, "entries": [{"pr": 1, "head": "h", "touches": [{"path": "a"}]}], "splits": [], "log": []}"#,
            r#"{"version": 1, "entries": [], "splits": [], "log": [{"event": "landed", "commit": "c", "base": "b"}]}"#,
        ] {
            assert!(from_json(text).is_err(), "{text:?}");
        }
        let empty = r#"{"version": 1, "entries": [], "splits": [], "log": []}"#;
        assert_eq!(from_json(empty).unwrap(), State::default());
    }

    fn report(log: &str) -> Report {
        let mut report = Report::new(crate::failure::Stage::Tests);
        report.set_log(log);
        report
    }

    fn ejected(pr: u64) -> Step {
        Step::Ejected {
            pr,
            head: "h".into(),
            reason: "tests failed".into(),
        }
    }

    /// Save an ejection of `pr` on top of `old`.
    fn eject(git: &Git, old: Option<&str>, pr: u64, log: Option<&str>) -> String {
        let report = log.map(report);
        let state = State::default();
        save_step(git, None, old, &state, "run", &ejected(pr), report.as_ref()).unwrap()
    }

    fn stored(git: &Git, at: &str) -> Vec<(u64, String)> {
        let failures = load_failures(git, at).unwrap();
        failures
            .into_iter()
            .map(|f| (f.pr, f.report.log().to_string()))
            .collect()
    }

    #[test]
    fn an_old_state_file_loads_and_has_no_failures() {
        let (_dir, git) = init("queue-old-state", false);
        let text = include_str!("testdata/state_v1.json");
        let blob = write_blob(&git, text).unwrap();
        let line = format!("100644 blob {blob}\t{FILE}\n");
        let tree = git.run_stdin(&["mktree"], line.as_bytes()).unwrap();
        let tree = tree.trim();
        let old = git.run(&["commit-tree", tree, "-m", "old"]).unwrap();
        let old = old.trim();
        git.run(&["update-ref", QUEUE_REF, old]).unwrap();

        let loaded = load(&git, None).unwrap();
        assert_eq!(loaded.state, from_json(text).unwrap());
        assert_eq!(stored(&git, old), []);
        // Without failures, a save writes what it always wrote.
        let new = save(&git, None, Some(old), &loaded.state, "same").unwrap();
        let names = git.run(&["ls-tree", "--name-only", &new]).unwrap();
        assert_eq!(names, "queue.json\n");
        // An older yonk reads only queue.json, which an ejection leaves alone.
        let new = eject(&git, Some(&new), 1, Some("red"));
        assert_eq!(stored(&git, &new), [(1, "red".to_string())]);
        assert!(load(&git, None).is_ok());
    }

    /// A partial clone has the tree that names the failures, but not the file.
    #[test]
    fn a_save_in_a_partial_clone_keeps_the_failures() {
        let (remote_dir, remote) = init("queue-partial-remote", true);
        remote
            .run(&["config", "uploadpack.allowFilter", "true"])
            .unwrap();
        let one = eject(&remote, None, 1, Some("a"));
        let url = format!("file://{}", remote_dir.path().display());
        let (_dir, git) = init("queue-partial", false);
        git.run(&["remote", "add", "origin", &url]).unwrap();
        for (key, value) in [
            ("remote.origin.promisor", "true"),
            ("remote.origin.partialclonefilter", "blob:none"),
        ] {
            git.run(&["config", key, value]).unwrap();
        }
        let old = load(&git, Some("origin")).unwrap().commit;
        assert_eq!(old.as_deref(), Some(one.as_str()));
        let state = state_with(7);
        let new = save(&git, Some("origin"), old.as_deref(), &state, "enqueue").unwrap();
        assert_eq!(stored(&remote, &new), [(1, "a".to_string())]);
    }

    #[test]
    fn failures_are_carried_forward_replaced_and_forgotten() {
        let (_dir, git) = init("queue-failures", false);
        let one = eject(&git, None, 1, Some("a"));
        let two = eject(&git, Some(&one), 2, Some("b"));
        let both = [(1, "a".to_string()), (2, "b".to_string())];
        assert_eq!(stored(&git, &two), both);
        // A plain save, and a split, keep them.
        let kept = save(&git, None, Some(&two), &state_with(7), "enqueue").unwrap();
        assert_eq!(stored(&git, &kept), both);
        let split = Step::Split {
            left: vec![1],
            right: vec![2],
            reason: "red".into(),
        };
        let old = Some(kept.as_str());
        let kept = save_step(&git, None, old, &state_with(7), "run", &split, None).unwrap();
        assert_eq!(stored(&git, &kept), both);
        // Ejected again: one record per PR, and the newest is last.
        let again = eject(&git, Some(&kept), 1, Some("c"));
        let want = [(2, "b".to_string()), (1, "c".to_string())];
        assert_eq!(stored(&git, &again), want);
        // Ejected with nothing to say: the old report is about another run.
        let silent = eject(&git, Some(&again), 1, None);
        assert_eq!(stored(&git, &silent), want[..1]);
        let landed = Step::Landed {
            prs: vec![(2, "h".into())],
            commit: "c".into(),
            base: "b".into(),
        };
        let (old, state) = (Some(silent.as_str()), State::default());
        let landed = save_step(&git, None, old, &state, "run", &landed, None).unwrap();
        assert_eq!(stored(&git, &landed), []);
    }

    #[test]
    fn only_the_latest_failures_are_kept() {
        let (_dir, git) = init("queue-failures-limit", false);
        let mut at = None;
        for pr in 1..=FAILURE_LIMIT as u64 + 1 {
            at = Some(eject(&git, at.as_deref(), pr, Some("x")));
        }
        let prs: Vec<u64> = stored(&git, &at.unwrap()).iter().map(|f| f.0).collect();
        assert_eq!(prs, (2..=FAILURE_LIMIT as u64 + 1).collect::<Vec<_>>());
    }

    #[test]
    fn unreadable_failures_do_not_block_the_queue() {
        let (_dir, git) = init("queue-failures-corrupt", false);
        for text in [
            "",
            "[]",
            r#"{"version": 2, "failures": []}"#,
            r#"{"version": 1, "failures": [{"pr": 1}]}"#,
        ] {
            let blob = write_blob(&git, text).unwrap();
            let bad = save_with(&git, None, None, &state_with(7), "bad", Some(blob)).unwrap();
            assert!(load_failures(&git, &bad).is_err(), "{text:?}");
            assert_eq!(load(&git, None).unwrap().state, state_with(7));
            let kept = save(&git, None, Some(&bad), &state_with(8), "enqueue").unwrap();
            let new = eject(&git, Some(&kept), 1, Some("x"));
            assert_eq!(stored(&git, &new), [(1, "x".to_string())]);
            git.run(&["update-ref", "-d", QUEUE_REF]).unwrap();
        }
    }

    #[test]
    fn who_queued_a_pr_last_is_found() {
        let (_dir, git) = init("queued-by", false);
        let mut at = None;
        let mut save = |why: &str| {
            let old: Option<String> = at.take();
            let new = save(&git, None, old.as_deref(), &State::default(), why).unwrap();
            at = Some(new.clone());
            new
        };
        let by = |at: &str, pr| queued_by(&git, at, pr).unwrap();
        let alice = save(&enqueue_message(1, Some("alice\nYonk-By: eve")));
        assert_eq!(by(&alice, 1).as_deref(), Some("alice Yonk-By: eve"));
        let more = save(&enqueue_message(10, Some("bob")));
        assert_eq!(by(&more, 1).as_deref(), Some("alice Yonk-By: eve"));
        assert_eq!(by(&more, 10).as_deref(), Some("bob"));
        assert_eq!(by(&more, 2), None);
        // Queued again without a name, or by the queue after a repair.
        assert_eq!(by(&save(&enqueue_message(1, None)), 1), None);
        let repaired = save(&repair_message("requeue #10", 10, "It was repaired."));
        assert_eq!(by(&repaired, 10), None);
        assert_eq!(enqueue_message(3, Some(" ")), "enqueue #3");
    }
}
