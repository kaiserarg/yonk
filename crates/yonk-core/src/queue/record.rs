//! `yonk queue run --record`: one entry in the audit log ([`crate::audit`])
//! for each pull request that lands or is sent back.
//!
//! [`RecordBackend`] wraps a Git backend. It notes each check it passes on,
//! and lands a candidate together with the entries of its pull requests: with
//! a remote, both are one atomic push, so there is no landing without its
//! record and no record without its landing. What is sent back moves no
//! branch; the caller records it with [`Record::rejected`] once the queue is
//! saved.
//!
//! An entry holds names, commit ids, paths, results and times: no code, diff
//! or test output.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::audit_ref::{lease, RefLog, AUDIT_REF};
use super::engine::{self, Backend, Blamed, Build, Ended, State, Ticket, Verdict, Waiting};
use super::error::{bail, Context};
use super::git::{head_name, Check, Git, GitBackend};
use super::pause::Gate;
use super::policy::{Applied, GitQueue, REFUSED};
use super::verify::NOT_CONFIRMED;
use super::{state, Error, Result};
use crate::audit::{AuditLog, CheckRun, CheckStatus, Entry, EventKind};
use crate::failure::Report;
use crate::policy::ActorKind;

/// The names of the checks in an entry.
const TESTS: &str = "tests";
const QUICK: &str = "quick check";
const STRICT: &str = "yonk check";

/// What a run of the queue knows for its entries, shared between the caller
/// and its [`RecordBackend`].
#[derive(Clone, Default)]
pub struct Record {
    notes: Arc<Mutex<Notes>>,
    applied: Applied,
}

#[derive(Default)]
struct Notes {
    /// Who queued each PR that was not an agent's, and the state commit to
    /// look up names in.
    actors: BTreeMap<u64, ActorKind>,
    at: Option<String>,
    /// The candidates built.
    built: BTreeMap<String, Vec<Queued>>,
    /// Where each PR was built last: the base, and the candidate if it merged.
    last: BTreeMap<u64, (String, Option<String>)>,
    /// The checks that ran on each candidate.
    runs: BTreeMap<String, Vec<CheckRun>>,
    /// The quick checks of one PR alone, by base and head.
    alone: BTreeMap<(String, String), Vec<CheckRun>>,
    /// The runs that go on: their candidates and starts.
    started: BTreeMap<Ticket, (String, Instant)>,
    /// How long `yonk check` took for each head.
    strict: BTreeMap<String, Duration>,
}

/// A PR as it was built.
#[derive(Clone)]
struct Queued {
    pr: u64,
    head: String,
    by: String,
}

fn check_run(name: &str, status: CheckStatus, took: Option<Duration>) -> CheckRun {
    CheckRun {
        name: name.to_string(),
        status,
        duration_ms: took.map(|t| u64::try_from(t.as_millis()).unwrap_or(u64::MAX)),
    }
}

fn status(verdict: &Verdict) -> CheckStatus {
    match verdict {
        Verdict::Pass => CheckStatus::Pass,
        Verdict::Fail(_) => CheckStatus::Fail,
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

impl Record {
    pub fn new() -> Record {
        Record::default()
    }

    /// Where a [`super::policy::PolicyBackend`] around the [`RecordBackend`]
    /// must note its rules.
    pub fn applied(&self) -> Applied {
        self.applied.clone()
    }

    /// Call it with the queue each step runs on, and the commit it is from.
    pub fn set(&self, state: &State, at: Option<&str>) {
        let mut notes = self.notes();
        notes.actors = state.actors.clone();
        notes.at = at.map(str::to_string);
    }

    /// `check`, noting how long it takes.
    pub fn timed(&self, check: Check) -> Check {
        let record = self.clone();
        Box::new(move |repo, main, head| {
            let started = Instant::now();
            let found = check(repo, main, head);
            let mut notes = record.notes();
            *notes.strict.entry(head.to_string()).or_default() += started.elapsed();
            found
        })
    }

    fn notes(&self) -> MutexGuard<'_, Notes> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Who queued `pr`: their name if they gave one, else what they are.
    fn queued_by(&self, git: &Git, pr: u64) -> Result<String> {
        let (at, kind) = {
            let notes = self.notes();
            (notes.at.clone(), notes.actors.get(&pr).copied())
        };
        let name = match at {
            Some(at) => state::queued_by(git, &at, pr)?,
            None => None,
        };
        Ok(name.unwrap_or_else(|| {
            match kind {
                Some(ActorKind::Human) => "human",
                Some(ActorKind::Bot) => "bot",
                Some(ActorKind::Agent) | None => "agent",
            }
            .to_string()
        }))
    }

    /// The checks of the PR with `head`, built on `base` as (part of)
    /// `candidate`. `strict` is how `yonk check` ended, if it ran.
    fn checks(
        &self,
        base: &str,
        head: &str,
        candidate: Option<&str>,
        strict: Option<CheckStatus>,
    ) -> Vec<CheckRun> {
        let notes = self.notes();
        let mut checks = Vec::new();
        if let Some(status) = strict {
            checks.push(check_run(STRICT, status, notes.strict.get(head).copied()));
        }
        let alone = notes.alone.get(&(base.to_string(), head.to_string()));
        let runs = candidate.and_then(|c| notes.runs.get(c));
        checks.extend(alone.into_iter().chain(runs).flatten().cloned());
        checks
    }

    /// Record that `entry` was sent back from the queue `backend` works on,
    /// for `reason`, which must hold no code. `strict` says that `yonk check`
    /// refused it. The queue must be saved without the PR first.
    pub fn rejected(
        &self,
        backend: &GitBackend<'_>,
        entry: &engine::Entry,
        reason: &str,
        strict: bool,
    ) -> Result<()> {
        let last = self.notes().last.get(&entry.pr).cloned();
        // The policy and the verify command refuse before anything runs on a
        // candidate, and maybe before it is built: what is noted is from an
        // earlier one.
        let refused = [REFUSED, NOT_CONFIRMED]
            .iter()
            .any(|r| reason.starts_with(r));
        let checks = match last.filter(|_| !refused) {
            Some((base, candidate)) => {
                let ran = backend.strict_check.is_some() && candidate.is_some();
                let strict = match strict {
                    true => Some(CheckStatus::Fail),
                    false => ran.then_some(CheckStatus::Pass),
                };
                self.checks(&base, &entry.head, candidate.as_deref(), strict)
            }
            None => Vec::new(),
        };
        let mut files: Vec<String> = entry.touches.iter().map(|t| t.path.clone()).collect();
        files.sort();
        files.dedup();
        let heads = branch_heads(backend);
        let record = Entry {
            pr: Some(entry.pr),
            branch: branch_of(&heads, backend, entry.pr, &entry.head),
            target: backend.main.clone(),
            // The log takes no blank one, and that must not stop the run.
            commit: head_name(&entry.head),
            files,
            checks,
            policies: self.applied.of(entry.pr),
            outcome: "rejected".into(),
            note: reason.replace(char::is_control, " "),
            yonk_version: Some(super::VERSION.to_string()),
            ..Entry::new(
                EventKind::Landing,
                &self.queued_by(backend.git, entry.pr)?,
                now(),
            )
        };
        match &backend.remote {
            Some(remote) => RefLog::new(backend.git, remote).append(&[record]),
            None => {
                let written = local_log(backend.git)?.append(record);
                written.map(|_| ()).map_err(Error::other)
            }
        }
        .with_context(|| format!("#{} was sent back, but that is not recorded", entry.pr))
    }
}

/// The log of the repository itself.
fn local_log(git: &Git) -> Result<AuditLog> {
    let dir = git.run(&["rev-parse", "--git-common-dir"])?;
    let dir: PathBuf = git.repo.join(dir.trim_end_matches(['\n', '\r']));
    Ok(AuditLog::for_git_dir(&dir))
}

/// The branches, as lines of `<id>\t<ref>`. They only give a PR a better name,
/// so an error counts as none.
fn branch_heads(backend: &GitBackend<'_>) -> String {
    let git = backend.git;
    let listed = match &backend.remote {
        Some(remote) => git.run(&["ls-remote", "--", remote, "refs/heads/*"]),
        None => {
            let format = "--format=%(objectname)%09%(refname)";
            git.run(&["for-each-ref", format, "refs/heads"])
        }
    };
    listed.unwrap_or_default()
}

/// The branch of `pr`: the only one at `head` that is not the target. One from
/// a fork, or that moved on, gets the name GitHub gives its head.
fn branch_of(heads: &str, backend: &GitBackend<'_>, pr: u64, head: &str) -> String {
    let main = backend.main_ref();
    let mut found = heads
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(id, name)| *id == head && *name != main)
        .filter_map(|(_, name)| name.strip_prefix("refs/heads/"));
    match (found.next(), found.next()) {
        (Some(branch), None) => branch.to_string(),
        _ => format!("refs/pull/{pr}/head"),
    }
}

/// The paths that differ between two commits, renames as two.
fn changed_files(git: &Git, from: &str, to: &str) -> Result<Vec<String>> {
    let args = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
    let more = ["--no-relative", "--ignore-submodules=none", from, to, "--"];
    let out = git
        .command(&[&args[..], &more].concat())
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        bail!("git diff-tree failed: {}", why.trim());
    }
    // A path need not be UTF-8, and that must not stop a landing.
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect())
}

/// See the module docs. A policy goes around it, not inside.
pub struct RecordBackend<B> {
    inner: B,
    record: Record,
}

impl<B: GitQueue> GitQueue for RecordBackend<B> {
    fn git_backend(&self) -> &GitBackend<'_> {
        self.inner.git_backend()
    }
}

impl<B: GitQueue> RecordBackend<B> {
    pub fn new(inner: B, record: Record) -> RecordBackend<B> {
        RecordBackend { inner, record }
    }

    /// `run` the build of `batch` on `base`, and note what came of it.
    fn build_noted(
        &mut self,
        base: &str,
        batch: &[&engine::Entry],
        run: impl FnOnce(&mut B) -> Result<(Build, usize)>,
    ) -> Result<(Build, usize)> {
        let mut queued = Vec::with_capacity(batch.len());
        for e in batch {
            queued.push(Queued {
                pr: e.pr,
                head: e.head.clone(),
                by: self.record.queued_by(self.git_backend().git, e.pr)?,
            });
        }
        {
            let mut notes = self.record.notes();
            for e in batch {
                notes.last.insert(e.pr, (base.to_string(), None));
                notes.strict.remove(&e.head);
            }
        }
        let (build, built) = run(&mut self.inner)?;
        if let Build::Merged(candidate) = &build {
            queued.truncate(built);
            let mut notes = self.record.notes();
            for e in &queued {
                let at = (base.to_string(), Some(candidate.clone()));
                notes.last.insert(e.pr, at);
            }
            notes.built.insert(candidate.clone(), queued);
        }
        Ok((build, built))
    }

    /// `run` the full tests of `candidate`, and note how they ended.
    fn test_noted<T>(
        &mut self,
        candidate: &str,
        run: impl FnOnce(&mut B) -> Result<T>,
        verdict: impl FnOnce(&T) -> &Verdict,
    ) -> Result<T> {
        let started = Instant::now();
        let result = run(&mut self.inner)?;
        let run = check_run(TESTS, status(verdict(&result)), Some(started.elapsed()));
        let mut notes = self.record.notes();
        notes
            .runs
            .entry(candidate.to_string())
            .or_default()
            .push(run);
        drop(notes);
        Ok(result)
    }

    /// An entry for each PR of `candidate`, built on `tip`.
    fn landings(&self, tip: &str, candidate: &str) -> Result<Vec<Entry>> {
        let queued = self.record.notes().built.get(candidate).cloned();
        let queued = queued.with_context(|| {
            format!("can't tell which pull requests {candidate} holds, so it can't be recorded")
        })?;
        let backend = self.git_backend();
        let range = format!("{tip}..{candidate}");
        let args = ["rev-list", "--first-parent", "--reverse", &range, "--"];
        let chain = backend.git.run(&args)?;
        let chain: Vec<&str> = chain.lines().collect();
        // It ends with one commit per PR.
        let Some(before) = chain.len().checked_sub(queued.len()) else {
            bail!("can't tell which commit of {candidate} is which pull request");
        };
        let mut previous = match before.checked_sub(1) {
            Some(at) => chain[at],
            None => tip,
        };
        let heads = branch_heads(backend);
        let strict = backend.strict_check.as_ref().map(|_| CheckStatus::Pass);
        let mut entries = Vec::with_capacity(queued.len());
        for (q, commit) in queued.iter().zip(&chain[before..]) {
            let mut checks = self.record.checks(tip, &q.head, Some(candidate), strict);
            // Nothing gets this far without the quick check. An earlier run of
            // the queue did it, on this main, and kept no time.
            if self.inner.quick_enabled() && checks.iter().all(|c| c.name != QUICK) {
                checks.insert(0, check_run(QUICK, CheckStatus::Pass, None));
            }
            let branch = branch_of(&heads, backend, q.pr, &q.head);
            entries.push(Entry {
                pr: Some(q.pr),
                files: changed_files(backend.git, previous, commit)?,
                checks,
                policies: self.record.applied.of(q.pr),
                yonk_version: Some(super::VERSION.to_string()),
                ..Entry::landing(&q.by, &branch, &backend.main, commit, now())
            });
            previous = commit;
        }
        Ok(entries)
    }

    /// Move the remote's main and its log in one push, or neither.
    fn land_remote(
        &mut self,
        remote: &str,
        tip: &str,
        candidate: &str,
        entries: Vec<Entry>,
    ) -> Result<bool> {
        let backend = self.git_backend();
        let (git, main) = (backend.git, backend.main_ref());
        let log = RefLog::new(git, remote);
        let loaded = log.load()?;
        // Git calls a push of the commit that is main already a success. If
        // another run of the queue landed this very candidate, its record is
        // in the log: don't write a second one.
        let landed = entries.last().map(|e| e.commit.as_str());
        let mut known = loaded.records.iter().map(|r| &r.entry);
        if known.any(|e| e.outcome == "landed" && Some(e.commit.as_str()) == landed) {
            return Ok(false);
        }
        let commit = log.extend(&loaded, entries)?;
        let gate = Gate::open(backend, remote, tip, candidate)?;
        let main_lease = format!("--force-with-lease={main}:{tip}");
        let main_spec = format!("{candidate}:{main}");
        let log_lease = lease(&loaded);
        let log_spec = format!("{commit}:{AUDIT_REF}");
        let mut args = vec!["push", "--quiet", "--atomic", &main_lease, &log_lease];
        args.extend(gate.lease());
        args.extend([remote, &main_spec, &log_spec]);
        args.extend(gate.spec());
        let pushed = git.run(&args);
        match pushed {
            Ok(_) => {
                log.saw(&commit);
                git.run(&["update-ref", GitBackend::TRACK, candidate])?;
                Ok(true)
            }
            // Refused because one of them moved, or a real failure? After a
            // pause that came meanwhile, the caller reads the queue again.
            Err(e) => {
                let moved = log.current()? != loaded.commit || gate.moved(git, remote)?;
                if moved || self.inner.tip()? != tip {
                    return Ok(false);
                }
                Err(e).with_context(|| {
                    format!("pushing {candidate} to {remote} {main} with its record failed")
                })
            }
        }
    }
}

/// Forwards every method: one left out would silently get its default.
impl<B: GitQueue> Backend for RecordBackend<B> {
    fn tip(&mut self) -> Result<String> {
        self.inner.tip()
    }

    fn build(&mut self, tip: &str, batch: &[&engine::Entry]) -> Result<Build> {
        let all = batch.len();
        let run = |inner: &mut B| Ok((inner.build(tip, batch)?, all));
        Ok(self.build_noted(tip, batch, run)?.0)
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&engine::Entry]) -> Result<(Build, usize)> {
        self.build_noted(tip, batch, |inner| inner.build_prefix(tip, batch))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&engine::Entry]) -> Result<Verdict> {
        self.test_noted(candidate, |inner| inner.test(tip, candidate, batch), |v| v)
    }

    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&engine::Entry],
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        let run = |inner: &mut B| inner.test_within(tip, candidate, batch, timeout);
        self.test_noted(candidate, run, |v| v)
    }

    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.test_main(tip, timeout)
    }

    fn test_report(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&engine::Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        let run = |inner: &mut B| inner.test_report(tip, candidate, batch, timeout);
        self.test_noted(candidate, run, |(v, _)| v)
    }

    fn quick_enabled(&self) -> bool {
        self.inner.quick_enabled()
    }

    fn quick_test(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&engine::Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        let started = Instant::now();
        let result = self.inner.quick_test(tip, candidate, batch, timeout)?;
        let run = check_run(QUICK, status(&result.0), Some(started.elapsed()));
        let mut notes = self.record.notes();
        // Alone, it also counts for a later batch on the same main.
        match batch {
            [one] => notes
                .alone
                .entry((tip.to_string(), one.head.clone()))
                .or_default(),
            _ => notes.runs.entry(candidate.to_string()).or_default(),
        }
        .push(run);
        drop(notes);
        Ok(result)
    }

    fn quick_test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.quick_test_main(tip, timeout)
    }

    fn explain_build(&mut self, tip: &str, entry: &engine::Entry, build: &Build) -> Option<Report> {
        self.inner.explain_build(tip, entry, build)
    }

    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&engine::Entry],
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
        batch: &[&engine::Entry],
        timeout: Option<Duration>,
    ) -> Result<Ticket> {
        let started = Instant::now();
        let ticket = self.inner.start_test(base, candidate, batch, timeout)?;
        let run = (candidate.to_string(), started);
        self.record.notes().started.insert(ticket, run);
        Ok(ticket)
    }

    fn next_result(&mut self) -> Result<Ended> {
        let (ticket, tested) = self.inner.next_result()?;
        let took = self.git_backend().slots.took(ticket);
        let mut notes = self.record.notes();
        let started = notes.started.remove(&ticket);
        // A run that could not test has no result to note.
        if let (Some((candidate, started)), Ok((verdict, _))) = (started, &tested) {
            // It may have ended a while ago.
            let took = took.unwrap_or_else(|| started.elapsed());
            let run = check_run(TESTS, status(verdict), Some(took));
            notes.runs.entry(candidate).or_default().push(run);
        }
        drop(notes);
        Ok((ticket, tested))
    }

    fn cancel(&mut self, ticket: Ticket) -> Result<()> {
        self.record.notes().started.remove(&ticket);
        self.inner.cancel(ticket)
    }

    /// Lands nothing that can't be recorded, and records nothing that doesn't
    /// land. If the log moved, that counts as a moved main.
    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        let entries = self.landings(tip, candidate)?;
        let backend = self.git_backend();
        match backend.remote.clone() {
            Some(remote) => self.land_remote(&remote, tip, candidate, entries),
            None => {
                let log = local_log(backend.git)?;
                let mut landed = Ok(false);
                let land = || {
                    landed = self.inner.land(tip, candidate);
                    matches!(landed, Ok(true))
                };
                log.append_if(entries, land).map_err(Error::other)?;
                landed
            }
        }
    }
}
