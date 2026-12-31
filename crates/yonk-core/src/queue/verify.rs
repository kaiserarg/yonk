//! Asking about the queued pull requests before they land.
//!
//! The queue is a git ref, which everyone who can push can write, so an entry
//! proves nothing: it can name a commit that nobody labeled or reviewed.
//! [`VerifyBackend`] has a command of the caller's look at each entry, such as
//! one that asks GitHub, and lands only what that command confirms:
//!
//! - When a batch is built, before any code of it runs. An entry that is not
//!   confirmed is rejected, and so ejected. What was confirmed is not asked
//!   about again until something is about to land.
//! - Right before the push, about every pull request in the candidate. If one
//!   is not confirmed any more, nothing is pushed, and the batch is built again
//!   without it.
//!
//! The command gets `{"target": "main", "entries": [{"pr": 1, "head": "..."}]}`
//! on stdin. It exits with 0 and answers on stdout with the entries to drop:
//! `{"drop": [{"pr": 1, "head": "...", "reason": "..."}]}`. An empty list
//! confirms them all. Nothing else does: exit code 75 means that it could not
//! find out ([`Error::Untested`]), and any other exit code or answer stops the
//! run with an error. Neither lands anything or ejects anybody.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Seek, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::engine::{Backend, Blamed, Build, Ended, Entry, Ticket, Verdict, Waiting};
use super::error::{bail, Context};
use super::git::{is_commit_id, last_line, one_line, run_limited, temp_path, GitBackend, TestLog};
use super::git::{COULD_NOT_TEST, LOG_ECHO};
use super::policy::GitQueue;
use super::{Error, Result};
use crate::failure::Report;

/// How the reason of an entry that was not confirmed starts.
pub const NOT_CONFIRMED: &str = "not confirmed: ";

/// How long the command may take for one batch.
const LIMIT: Duration = Duration::from_secs(300);

/// The command to ask, and what it needs.
#[derive(Clone, Default)]
pub struct Verify {
    /// Run with `sh -c` in the repository.
    pub cmd: String,
    /// Set for this command only, such as a token that the tests must not get.
    pub env: Vec<(String, String)>,
    changed: Arc<AtomicBool>,
}

impl Verify {
    pub fn new(cmd: impl Into<String>, env: Vec<(String, String)>) -> Verify {
        Verify {
            cmd: cmd.into(),
            env,
            changed: Arc::default(),
        }
    }

    /// Whether a landing was called off since the last call, because an entry
    /// was no longer confirmed. The engine takes that for a moved main.
    pub fn called_off(&self) -> bool {
        self.changed.swap(false, Ordering::SeqCst)
    }
}

#[derive(Serialize)]
struct Question<'a> {
    target: &'a str,
    entries: Vec<Asked<'a>>,
}

#[derive(Serialize)]
struct Asked<'a> {
    pr: u64,
    head: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    drop: Vec<Dropped>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dropped {
    pr: u64,
    head: String,
    reason: String,
}

/// See the module docs. Without a [`Verify`] it changes nothing.
pub struct VerifyBackend<B> {
    inner: B,
    verify: Option<Verify>,
    /// Entries confirmed since the last landing was tried.
    confirmed: BTreeSet<(u64, String)>,
    /// The entries of each candidate built.
    built: BTreeMap<String, Vec<Entry>>,
}

/// The entries of `asked` that `answer` drops, with the reason.
fn read_answer(answer: &str, asked: &[&Entry]) -> Result<BTreeMap<(u64, String), String>> {
    // Or `[[]]` would do: serde reads a struct from a list too.
    if !answer.trim_start().starts_with('{') {
        bail!("the verify command's answer is not a JSON object");
    }
    let answer: Answer =
        serde_json::from_str(answer).context("the verify command's answer can't be read")?;
    let mut drop = BTreeMap::new();
    for Dropped { pr, head, reason } in answer.drop {
        if !asked.iter().any(|e| e.pr == pr && e.head == head) {
            bail!("the verify command's answer is about #{pr}, which it was not asked about");
        }
        let reason = match one_line(&reason) {
            blank if blank.is_empty() => "the verify command gave no reason".into(),
            reason => reason,
        };
        drop.insert((pr, head), format!("{NOT_CONFIRMED}{reason}"));
    }
    Ok(drop)
}

impl<B: GitQueue> VerifyBackend<B> {
    pub fn new(inner: B, verify: Option<Verify>) -> VerifyBackend<B> {
        VerifyBackend {
            inner,
            verify,
            confirmed: BTreeSet::new(),
            built: BTreeMap::new(),
        }
    }

    /// Ask `verify` about `entries`: those to drop, with the reason.
    fn ask(&self, verify: &Verify, entries: &[&Entry]) -> Result<BTreeMap<(u64, String), String>> {
        if entries.is_empty() {
            return Ok(BTreeMap::new());
        }
        let backend = self.inner.git_backend();
        backend.slots.check_stop()?;
        let question = Question {
            target: &backend.main,
            entries: entries
                .iter()
                .map(|e| Asked {
                    pr: e.pr,
                    head: &e.head,
                })
                .collect(),
        };
        let question = serde_json::to_vec(&question).context("writing the question")?;
        let files = || -> std::io::Result<_> {
            // Files, not pipes: nothing the command leaves behind can hang us.
            let path = temp_path("verify");
            let mut options = std::fs::File::options();
            let mut stdin = options
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)?;
            let written = stdin.write_all(&question).and_then(|()| stdin.rewind());
            let _ = std::fs::remove_file(&path);
            written?;
            Ok((stdin, TestLog::create()?, TestLog::create()?))
        };
        let (stdin, (answer, out, _), (mut log, err, _)) =
            files().context("writing the verify command's input")?;
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(&verify.cmd)
            .current_dir(&backend.git.repo)
            .envs(verify.env.iter().map(|(name, value)| (name, value)))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::from(stdin))
            .stdout(out)
            .stderr(err);
        let status = run_limited(&mut cmd, Some(LIMIT), true, || {
            log.echo(LOG_ECHO);
            // As in the test runs: other runs may be going on.
            let _ = backend.slots.poll();
            backend.slots.check_stop().map_err(std::io::Error::other)
        });
        log.finish();
        backend.slots.check_stop()?;
        let prs: Vec<u64> = entries.iter().map(|e| e.pr).collect();
        let Some(status) = status.context("running the verify command")? else {
            let limit = LIMIT.as_secs();
            let reason = format!("the verify command gave no answer within {limit} s");
            return Err(Error::untested(reason, &prs));
        };
        if !status.success() {
            let said = last_line(&log).unwrap_or_else(|| "it printed nothing".into());
            if status.code() == Some(COULD_NOT_TEST) {
                let reason = format!(
                    "the queued pull requests could not be verified \
                     (exit code {COULD_NOT_TEST}): {said}"
                );
                return Err(Error::untested(reason, &prs));
            }
            bail!("the verify command failed ({status}), so nothing lands and nobody is sent back: {said}");
        }
        read_answer(&answer.text().unwrap_or_default(), entries)
            .context("nothing lands and nobody is sent back")
    }

    /// The first entry of `batch` that must not be built on `base`.
    fn refused(&mut self, base: &str, batch: &[&Entry]) -> Result<Option<Build>> {
        let Some(verify) = self.verify.clone() else {
            return Ok(None);
        };
        let reject = |pr, reason| Ok(Some(Build::Reject { pr, reason }));
        if let Some(bad) = batch.iter().find(|e| !is_commit_id(&e.head)) {
            let reason = format!("{NOT_CONFIRMED}its head is not a full commit id");
            return reject(bad.pr, reason);
        }
        let git = self.inner.git_backend().git;
        let mut unknown = Vec::new();
        for &entry in batch {
            if self.confirmed.contains(&(entry.pr, entry.head.clone())) {
                continue;
            }
            // One that is on main already adds nothing, and the build says so
            // in its own words. Its pull request may be closed by now.
            let known = git.rev_parse(&entry.head)?.is_some();
            if !known || !git.is_ancestor(&entry.head, base)? {
                unknown.push(entry);
            }
        }
        let dropped = self.ask(&verify, &unknown)?;
        let mut first = None;
        for entry in unknown {
            let key = (entry.pr, entry.head.clone());
            match dropped.get(&key) {
                Some(reason) if first.is_none() => first = Some((entry.pr, reason.clone())),
                Some(_) => {}
                None => {
                    self.confirmed.insert(key);
                }
            }
        }
        match first {
            Some((pr, reason)) => reject(pr, reason),
            None => Ok(None),
        }
    }

    /// `run` the inner build of `batch` on `base`, if all of it is confirmed.
    fn build_verified(
        &mut self,
        base: &str,
        batch: &[&Entry],
        run: impl FnOnce(&mut B) -> Result<(Build, usize)>,
    ) -> Result<(Build, usize)> {
        if let Some(reject) = self.refused(base, batch)? {
            return Ok((reject, batch.len()));
        }
        let (build, built) = run(&mut self.inner)?;
        if let (Build::Merged(candidate), Some(_)) = (&build, &self.verify) {
            let Some(entries) = batch.get(..built) else {
                bail!("the queue backend built {built} PRs of {}", batch.len());
            };
            let entries = entries.iter().map(|&e| e.clone()).collect();
            self.built.insert(candidate.clone(), entries);
        }
        Ok((build, built))
    }
}

impl<B: GitQueue> GitQueue for VerifyBackend<B> {
    fn git_backend(&self) -> &GitBackend<'_> {
        self.inner.git_backend()
    }
}

/// Forwards every method: one left out would silently get its default.
impl<B: GitQueue> Backend for VerifyBackend<B> {
    fn tip(&mut self) -> Result<String> {
        self.inner.tip()
    }

    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        let all = batch.len();
        let run = |inner: &mut B| Ok((inner.build(tip, batch)?, all));
        Ok(self.build_verified(tip, batch, run)?.0)
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        self.build_verified(tip, batch, |inner| inner.build_prefix(tip, batch))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.inner.test(tip, candidate, batch)
    }

    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        self.inner.test_within(tip, candidate, batch, timeout)
    }

    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.test_main(tip, timeout)
    }

    fn test_report(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.inner.test_report(tip, candidate, batch, timeout)
    }

    fn quick_enabled(&self) -> bool {
        self.inner.quick_enabled()
    }

    fn quick_test(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.inner.quick_test(tip, candidate, batch, timeout)
    }

    fn quick_test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.quick_test_main(tip, timeout)
    }

    /// Nothing about an entry that was not confirmed: the reason says it all,
    /// and only a pull request with a report is given to a repair command,
    /// which would run its code.
    fn explain_build(&mut self, tip: &str, entry: &Entry, build: &Build) -> Option<Report> {
        match build {
            Build::Reject { reason, .. } if reason.starts_with(NOT_CONFIRMED) => None,
            _ => self.inner.explain_build(tip, entry, build),
        }
    }

    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Vec<Blamed>> {
        self.inner.blame(tip, candidate, batch, timeout)
    }

    fn waiting(&self) -> Vec<Waiting> {
        self.inner.waiting()
    }

    fn parallel_limit(&self) -> usize {
        self.inner.parallel_limit()
    }

    fn start_test(
        &mut self,
        base: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Ticket> {
        self.inner.start_test(base, candidate, batch, timeout)
    }

    fn next_result(&mut self) -> Result<Ended> {
        self.inner.next_result()
    }

    fn cancel(&mut self, ticket: Ticket) -> Result<()> {
        self.inner.cancel(ticket)
    }

    /// Asked once more: the tests took a while. If an entry is not confirmed
    /// now, nothing is pushed, and the next build ejects it.
    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        if let Some(verify) = self.verify.clone() {
            self.confirmed.clear();
            let Some(entries) = self.built.get(candidate) else {
                bail!("can't tell which pull requests {candidate} holds, so it can't be verified");
            };
            let entries: Vec<&Entry> = entries.iter().collect();
            let dropped = self.ask(&verify, &entries)?;
            if !dropped.is_empty() {
                for ((pr, _), reason) in &dropped {
                    eprintln!("yonk: nothing was pushed: #{pr}: {reason}");
                }
                verify.changed.store(true, Ordering::SeqCst);
                return Ok(false);
            }
        }
        self.inner.land(tip, candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_answer_about_what_was_asked_counts() {
        let entry = |pr| Entry {
            pr,
            head: "a".repeat(40),
            touches: Vec::new(),
        };
        let (one, two) = (entry(1), entry(2));
        let asked = [&one, &two];
        let head = &one.head;
        let drop = |pr: u64, head: &str, reason: &str| {
            format!(r#"{{"drop":[{{"pr":{pr},"head":"{head}","reason":"{reason}"}}]}}"#)
        };
        assert!(read_answer("{\"drop\": []}\n", &asked).unwrap().is_empty());
        for (reason, want) in [
            ("closed", "not confirmed: closed"),
            ("a\\nb", "not confirmed: a b"),
            (" ", "not confirmed: the verify command gave no reason"),
        ] {
            let got = read_answer(&drop(2, head, reason), &asked).unwrap();
            assert_eq!(got.get(&(2, head.clone())).map(String::as_str), Some(want));
            assert_eq!(got.len(), 1);
        }
        let whole = drop(1, head, "x");
        for rubbish in [
            "",
            "ok",
            "[]",
            "[[]]",
            "null",
            "{}",
            r#"{"drop":null}"#,
            r#"{"drop":[],"error":"no answer"}"#,
            r#"{"drop":[]} {"drop":[]}"#,
            r#"{"drop":[{"pr":1}]}"#,
            &whole[..whole.len() - 1],
            &drop(3, head, "x"),
            &drop(1, &"b".repeat(40), "x"),
        ] {
            assert!(read_answer(rubbish, &asked).is_err(), "{rubbish}");
        }
    }

    #[test]
    fn a_commit_id_is_whole_and_nothing_else() {
        for good in ["a".repeat(40), "0F".repeat(32)] {
            assert!(is_commit_id(&good), "{good}");
        }
        let long = "g".repeat(40);
        for bad in ["", "main", "abc123", "+a:b", long.as_str()] {
            assert!(!is_commit_id(bad), "{bad}");
        }
    }
}
