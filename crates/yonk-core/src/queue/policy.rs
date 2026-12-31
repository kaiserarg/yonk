//! The repository's policy ([`crate::policy`]) in the queue: [`PolicyBackend`]
//! wraps a Git backend and lets a pull request land only if the policy
//! committed on the target's current tip allows it.
//!
//! - Before a batch is built, each of its PRs is judged by what it changed
//!   since it forked from the target ([`crate::policy_git::branch_changes`]). A denied one is
//!   rejected, and so ejected, with the rule's name and message.
//! - The merge of the batch is judged again, PR by PR, by what each one adds
//!   to the target. That catches what a merge does that the PR's own diff does
//!   not show, such as an edit that follows a function moved into a protected
//!   file.
//! - Both run once more before the candidate lands. What fails then lands
//!   nothing.
//!
//! A `review` verdict lets the PR land if a person has approved its head.
//! With [`PolicyBackend::with_reviews`], a PR without that waits in its place
//! ([`Backend::waiting`]). Without, nothing can tell, and the PR is rejected.
//! Submodules count as changed paths. A policy that can't be read is an error,
//! so nothing lands. Without a policy file nothing changes.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::engine::{Backend, Blamed, Build, Ended, Entry, Ticket, Verdict, Waiting};
use super::error::{bail, Context};
use super::git::{GitBackend, QuickBackend};
use super::reviews::Reviews;
use super::Result;
use crate::failure::Report;
use crate::policy::{Action, ActorKind, Change, Effect, Policy, PolicyConfig, Request};
use crate::policy_git::{changes_between, committed_policy, POLICY_PATH};

/// How the reason of a PR that the policy sent back starts.
pub const REFUSED: &str = "policy: ";

/// A backend that works on a Git repository, which [`PolicyBackend`] reads.
pub trait GitQueue: Backend {
    fn git_backend(&self) -> &GitBackend<'_>;
}

impl GitQueue for GitBackend<'_> {
    fn git_backend(&self) -> &GitBackend<'_> {
        self
    }
}

impl GitQueue for QuickBackend<'_> {
    fn git_backend(&self) -> &GitBackend<'_> {
        &self.inner
    }
}

/// Who queued each PR, shared between the caller and a [`PolicyBackend`]. A PR
/// that is not named is an agent's.
#[derive(Debug, Clone, Default)]
pub struct Actors(Arc<Mutex<BTreeMap<u64, ActorKind>>>);

impl Actors {
    /// Replace what is known by `actors`, such as [`super::engine::State::actors`].
    /// Call it with the state each step runs on.
    pub fn set(&self, actors: &BTreeMap<u64, ActorKind>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = actors.clone();
    }

    fn of(&self, pr: u64) -> ActorKind {
        let actors = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        actors.get(&pr).copied().unwrap_or(ActorKind::Agent)
    }
}

/// The names of the rules that applied to each PR when it was judged last,
/// `allow` rules included, shared like [`Actors`] with whoever records them.
#[derive(Debug, Clone, Default)]
pub struct Applied(Arc<Mutex<BTreeMap<u64, Vec<String>>>>);

impl Applied {
    pub(super) fn of(&self, pr: u64) -> Vec<String> {
        let rules = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        rules.get(&pr).cloned().unwrap_or_default()
    }

    fn clear(&self, pr: u64) {
        let mut rules = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        rules.remove(&pr);
    }

    fn add(&self, pr: u64, rule: &str) {
        let mut rules = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let names = rules.entry(pr).or_default();
        if !names.iter().any(|n| n == rule) {
            names.push(rule.to_string());
        }
    }
}

/// The policy of one commit.
struct Rules {
    policy: Policy,
    /// The same rules with each `allow` turned into `review`, so that judging
    /// by it names those that applied too. Only for [`Applied`]: it decides
    /// nothing.
    named: Option<Policy>,
}

/// Why the policy refuses a PR.
struct Refusal {
    pr: u64,
    reason: String,
    /// Every finding, one per line.
    findings: String,
    /// The head that only needs an approval; `None` if the PR is sent back.
    waits: Option<String>,
}

/// A candidate this backend built.
struct Built {
    /// The commit whose policy judged it, which in a train is older than the
    /// commit it was built on.
    policy_at: String,
    entries: Vec<Entry>,
    /// Who had queued each entry when it was judged.
    actors: Vec<ActorKind>,
}

/// See the module docs.
pub struct PolicyBackend<B> {
    inner: B,
    actors: Actors,
    applied: Option<Applied>,
    /// The target's tip as last asked for.
    tip: Option<String>,
    built: BTreeMap<String, Built>,
    /// The findings behind each reason, for the report.
    refused: BTreeMap<String, String>,
    /// What is known of the PRs' approvals; `None` if nothing can be.
    reviews: Option<Reviews>,
    waiting: Vec<Waiting>,
}

impl<B: GitQueue> PolicyBackend<B> {
    pub fn new(inner: B, actors: Actors) -> PolicyBackend<B> {
        PolicyBackend {
            inner,
            actors,
            applied: None,
            tip: None,
            built: BTreeMap::new(),
            refused: BTreeMap::new(),
            reviews: None,
            waiting: Vec::new(),
        }
    }

    /// Note in `applied` which rules applied to each PR.
    pub fn note_rules(mut self, applied: Applied) -> PolicyBackend<B> {
        self.applied = Some(applied);
        self
    }

    /// Let a PR that a `review` rule matches land once `reviews` has a
    /// person's approval of its head, and wait until then.
    pub fn with_reviews(mut self, reviews: Reviews) -> PolicyBackend<B> {
        self.reviews = Some(reviews);
        self
    }

    /// The top of the work tree, so that no setting (`diff.relative`) can hide
    /// the changes outside a subdirectory.
    fn root(&self) -> Result<PathBuf> {
        let git = self.inner.git_backend().git;
        let up = git.run(&["rev-parse", "--show-cdup"])?;
        Ok(git.repo.join(up.trim_end_matches(['\n', '\r'])))
    }

    /// The policy committed on `at`.
    fn policy(&self, at: &str) -> Result<Option<Rules>> {
        let what = || format!("reading the policy {at}:{POLICY_PATH}");
        let text = committed_policy(&self.root()?, at).with_context(what)?;
        let Some(text) = text else {
            return Ok(None);
        };
        let invalid = || format!("invalid policy {at}:{POLICY_PATH}");
        let policy = Policy::from_json(&text).with_context(invalid)?;
        let mut named = None;
        if self.applied.is_some() {
            let mut config: PolicyConfig = serde_json::from_str(&text).with_context(invalid)?;
            for rule in &mut config.rules {
                rule.effect = rule.effect.max(Effect::Review);
            }
            named = Some(Policy::from_config(&config).with_context(invalid)?);
        }
        Ok(Some(Rules { policy, named }))
    }

    /// The changes from `from` to `to`.
    fn changes(&self, from: &str, to: &str) -> Result<Vec<Change>> {
        let root = self.root()?;
        let what = || format!("reading what changed from {from} to {to}");
        changes_between(&root, from, to).with_context(what)
    }

    /// What `entry` changed since it forked from the target; `None` if it
    /// can't be told, which the inner backend rejects it for.
    fn own_changes(&self, base: &str, entry: &Entry) -> Result<Option<Vec<Change>>> {
        let backend = self.inner.git_backend();
        if !backend.have_head(entry)? {
            return Ok(None);
        }
        // As the merge sees it: with what the target holds as squash commits.
        let Some(history) = backend.history(base, &entry.head) else {
            return Ok(None);
        };
        let Ok(fork) = backend.git.run(&["merge-base", &history, &entry.head]) else {
            return Ok(None);
        };
        self.changes(fork.trim(), &entry.head).map(Some)
    }

    /// Why `rules` refuse `changes` of `entry`, if they do.
    fn refusal(&self, rules: &Rules, entry: &Entry, changes: &[Change]) -> Option<Refusal> {
        let pr = entry.pr;
        let request = Request {
            actor: self.actors.of(pr),
            action: Action::Merge,
            changes,
        };
        let decision = rules.policy.evaluate(&request);
        if let (Some(applied), Some(named)) = (&self.applied, &rules.named) {
            let named = named.evaluate(&request).violations;
            for violation in decision.violations.iter().chain(&named) {
                applied.add(pr, &violation.rule);
            }
        }
        let worst = decision
            .violations
            .iter()
            .find(|v| v.effect == decision.verdict)?;
        let line = |text: String| text.replace(char::is_control, " ");
        let mut reason = line(worst.to_string());
        let more = decision.violations.len() - 1;
        if more > 0 {
            reason.push_str(&format!(" and {more} more"));
        }
        let mut waits = None;
        if decision.verdict == Effect::Review {
            if let Some(reviews) = &self.reviews {
                reason.push_str(&format!(": {}", reviews.missing(entry)?));
                waits = Some(entry.head.clone());
            } else {
                reason.push_str(
                    ": a person has to approve it, and only the queue's GitHub Action can read \
                     an approval",
                );
            }
        }
        if waits.is_none() {
            reason.insert_str(0, REFUSED);
        }
        let findings: Vec<String> = decision
            .violations
            .iter()
            .map(|v| line(v.to_string()))
            .collect();
        Some(Refusal {
            pr,
            reason,
            findings: findings.join("\n"),
            waits,
        })
    }

    /// Judge each PR of `entries` on its own, as built on `base`: those that
    /// have to wait, up to the first one that is refused, which comes last.
    fn judge_own(
        &self,
        policy: &Rules,
        base: &str,
        entries: &[&Entry],
    ) -> Result<(Vec<Refusal>, Vec<u64>)> {
        let mut refusals = Vec::new();
        let mut unknown = Vec::new();
        for entry in entries {
            match self.own_changes(base, entry)? {
                Some(changes) => {
                    if let Some(refusal) = self.refusal(policy, entry, &changes) {
                        let refused = refusal.waits.is_none();
                        refusals.push(refusal);
                        if refused {
                            break;
                        }
                    }
                }
                None => unknown.push(entry.pr),
            }
        }
        Ok((refusals, unknown))
    }

    /// Judge what each PR adds in `candidate`, the merge of `entries` onto
    /// `base`: its first-parent chain ends with one commit per PR.
    fn judge_merge(
        &self,
        policy: &Rules,
        base: &str,
        candidate: &str,
        entries: &[&Entry],
    ) -> Result<Option<Refusal>> {
        let range = format!("{base}..{candidate}");
        let git = self.inner.git_backend().git;
        let chain = git.run(&["rev-list", "--first-parent", "--reverse", &range, "--"])?;
        let chain: Vec<&str> = chain.lines().collect();
        let Some(before) = chain.len().checked_sub(entries.len()) else {
            bail!("can't tell which commit of {candidate} is which pull request");
        };
        let mut previous = base;
        for (i, commit) in chain.into_iter().enumerate() {
            let changes = self.changes(previous, commit)?;
            previous = commit;
            match i.checked_sub(before).map(|at| entries[at]) {
                Some(entry) => {
                    if let Some(refusal) = self.refusal(policy, entry, &changes) {
                        return Ok(Some(refusal));
                    }
                }
                // Only the history commit of squashed heads may come first.
                None if changes.is_empty() => {}
                None => bail!("{candidate} holds changes of no pull request in its batch"),
            }
        }
        Ok(None)
    }

    /// [`Build::Reject`] also for a PR that has to wait: see
    /// [`Backend::waiting`].
    fn reject(&mut self, refusal: Refusal) -> Build {
        match refusal.waits {
            Some(head) => {
                self.waiting.retain(|w| w.pr != refusal.pr);
                self.waiting.push(Waiting {
                    pr: refusal.pr,
                    head,
                    reason: refusal.reason.clone(),
                });
            }
            None => {
                self.refused
                    .insert(refusal.reason.clone(), refusal.findings);
            }
        }
        Build::Reject {
            pr: refusal.pr,
            reason: refusal.reason,
        }
    }

    /// `run` the inner build of `batch` on `base`, with the policy around it.
    fn build_judged(
        &mut self,
        base: &str,
        batch: &[&Entry],
        run: impl FnOnce(&mut B) -> Result<(Build, usize)>,
    ) -> Result<(Build, usize)> {
        if let Some(applied) = &self.applied {
            batch.iter().for_each(|e| applied.clear(e.pr));
        }
        let policy_at = self.tip.clone().unwrap_or_else(|| base.to_string());
        let policy = self.policy(&policy_at)?;
        let mut unknown = Vec::new();
        if let Some(policy) = &policy {
            let (refusals, not_judged) = self.judge_own(policy, base, batch)?;
            // All that wait are noted at once; a refused one is the last.
            let mut rejected = None;
            for refusal in refusals {
                rejected = Some(self.reject(refusal));
            }
            if let Some(reject) = rejected {
                return Ok((reject, batch.len()));
            }
            unknown = not_judged;
        }
        let (build, built) = run(&mut self.inner)?;
        if let Build::Merged(candidate) = &build {
            let Some(entries) = batch.get(..built) else {
                bail!("the queue backend built {built} PRs of {}", batch.len());
            };
            if let Some(policy) = &policy {
                if let Some(entry) = entries.iter().find(|e| unknown.contains(&e.pr)) {
                    bail!(
                        "can't tell what #{} changes, so the policy can't be checked",
                        entry.pr
                    );
                }
                if let Some(refusal) = self.judge_merge(policy, base, candidate, entries)? {
                    return Ok((self.reject(refusal), batch.len()));
                }
            }
            let record = Built {
                policy_at,
                entries: entries.iter().map(|&e| e.clone()).collect(),
                actors: entries.iter().map(|e| self.actors.of(e.pr)).collect(),
            };
            self.built.insert(candidate.clone(), record);
        }
        Ok((build, built))
    }
}

/// Forwards every method: one left out would silently get its default.
impl<B: GitQueue> Backend for PolicyBackend<B> {
    fn tip(&mut self) -> Result<String> {
        let tip = self.inner.tip()?;
        // New rules may need no approval: judge those that wait again.
        if let Some(old) = self.tip.as_ref().filter(|old| **old != tip) {
            if !self.waiting.is_empty() {
                let root = self.root()?;
                let rules = |at: &str| committed_policy(&root, at).ok();
                if rules(old) != rules(&tip) {
                    self.waiting.clear();
                }
            }
        }
        self.tip = Some(tip.clone());
        Ok(tip)
    }

    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        let all = batch.len();
        let run = |inner: &mut B| Ok((inner.build(tip, batch)?, all));
        Ok(self.build_judged(tip, batch, run)?.0)
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        self.build_judged(tip, batch, |inner| inner.build_prefix(tip, batch))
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

    fn explain_build(&mut self, tip: &str, entry: &Entry, build: &Build) -> Option<Report> {
        if let Build::Reject { reason, .. } = build {
            if let Some(findings) = self.refused.get(reason) {
                let mut report = Report::policy();
                report.set_log(findings);
                return Some(report);
            }
        }
        self.inner.explain_build(tip, entry, build)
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
        self.waiting.clone()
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

    /// Judged once more, with the policy on `tip`, which may be newer than the
    /// one the candidate was built under.
    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        if let (Some(applied), Some(built)) = (&self.applied, self.built.get(candidate)) {
            built.entries.iter().for_each(|e| applied.clear(e.pr));
        }
        if let Some(policy) = self.policy(tip)? {
            let Some(built) = self.built.get(candidate) else {
                bail!("can't tell which pull requests {candidate} holds, so it can't be checked");
            };
            let entries: Vec<&Entry> = built.entries.iter().collect();
            let (own, unknown) = self.judge_own(&policy, tip, &entries)?;
            let refusal = match own.into_iter().next_back() {
                Some(refusal) => Some(refusal),
                None if !unknown.is_empty() => {
                    bail!("can't tell what #{} changes, so nothing lands", unknown[0])
                }
                None => self.judge_merge(&policy, tip, candidate, &entries)?,
            };
            if let Some(refusal) = refusal {
                // Judged by an older policy (in a train, even though `tip` is
                // what it was built on) or as another kind of actor: build it
                // again, and the build, judging as here, says who is to blame.
                let mut actors = built.entries.iter().zip(&built.actors);
                if built.policy_at != tip || actors.any(|(e, &was)| self.actors.of(e.pr) != was) {
                    return Ok(false);
                }
                bail!(
                    "nothing landed: at landing, the policy refused #{}: {}",
                    refusal.pr,
                    refusal.reason
                );
            }
        }
        self.inner.land(tip, candidate)
    }
}
