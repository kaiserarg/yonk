//! `yonk policy check --history <N> --base <rev>`: what one policy would have
//! allowed, denied or sent to review among the last N changes that landed on
//! the base.
//!
//! A change is one first-parent commit: a merge, a squash or a direct commit.
//! It is judged on what it changed from its first parent, so exactly as
//! `yonk policy check --base <commit>^1 --head <commit>` does with the same
//! policy. The policy is one file for all of them: `--config`, or the one
//! committed on `--base` now, not the one of that time.
//!
//! As in [`crate::check_history`], whose reading of the past this shares, a
//! change that can't be judged never looks like an allowed one: it is skipped
//! or failed, with the reason, and both are always counted.
//!
//! An allow rule is never a finding, so it is counted by what the policy says
//! without it: the changes it let through, or let through in part.
//!
//! Nothing is written, no test runs and git is kept off the network. Exit
//! codes: 0 whatever it finds, 2 on an error that stops the whole run.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use yonk_core::policy::{
    Action, ActorKind, Decision, Effect, Policy, PolicyConfig, Request, Violation,
};
use yonk_core::policy_git::{changes_between, committed_policy};

use crate::check_cmd::one_line;
use crate::check_history::{
    changes, each, failure, fork_cut_off, is_shallow, list_changes, need_blobs, output, short,
    stay_offline, Change, NO_PARENT, SHALLOW_BASE, SHALLOW_PARENT,
};
use crate::gitread::{commit, to_anyhow};
use crate::policy_cmd::{read_config, CheckArgs, Source};

/// How many changes are shown for each rule, newest first.
const EXAMPLES: usize = 5;

pub fn run(n: u32, args: &CheckArgs) -> Result<ExitCode> {
    stay_offline();
    let repo = args.repo.as_path();
    let base = commit(repo, &args.base)?;
    let (source, text) = match &args.config {
        Some(file) => (Source::File(file.clone()), Some(read_config(file)?)),
        None => (
            Source::Rev(args.base.clone()),
            committed_policy(repo, &base).map_err(to_anyhow)?,
        ),
    };
    let (doc, text) = match text {
        None => {
            let note = format!("no policy found ({source}); nothing to judge the past with");
            let doc = json!({ "policy": null, "base": base, "note": note });
            (doc, format!("yonk policy: {note}\n"))
        }
        Some(text) => {
            let rules = Rules::parse(&text).with_context(|| format!("invalid policy {source}"))?;
            let past = judge_all(n, args, &base, rules)?;
            let policy = source.to_string();
            (past.json(&policy, &base), past.text(&policy)?)
        }
    };
    let out = if args.json {
        let doc = crate::json_out::stamp("policy-history", doc);
        serde_json::to_string_pretty(&doc)? + "\n"
    } else {
        text
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(out.as_bytes())?;
    stdout.flush()?;
    Ok(ExitCode::SUCCESS)
}

/// One rule, as the report shows it.
struct Rule {
    name: String,
    effect: Effect,
    message: Option<String>,
    /// For an allow rule: the policy without it.
    without: Option<Policy>,
}

struct Rules {
    policy: Policy,
    rules: Vec<Rule>,
}

impl Rules {
    fn parse(text: &str) -> Result<Self> {
        let policy = Policy::from_json(text)?;
        let mut config: PolicyConfig = serde_json::from_str(text)?;
        // Named before one is left out, which would renumber the others.
        for (i, rule) in config.rules.iter_mut().enumerate() {
            rule.name.get_or_insert_with(|| format!("rule-{}", i + 1));
        }
        let mut rules = Vec::with_capacity(config.rules.len());
        for (i, spec) in config.rules.iter().enumerate() {
            let without = if spec.effect == Effect::Allow {
                let mut rest = config.clone();
                rest.rules.remove(i);
                Some(Policy::from_config(&rest)?)
            } else {
                None
            };
            rules.push(Rule {
                name: spec.name.clone().unwrap_or_default(),
                effect: spec.effect,
                message: spec.message.clone(),
                without,
            });
        }
        Ok(Rules { policy, rules })
    }

    fn judge(&self, request: &Request) -> Judged {
        let Decision {
            verdict,
            violations,
        } = self.policy.evaluate(request);
        let hits = self
            .rules
            .iter()
            .enumerate()
            .filter_map(|(i, rule)| {
                let hit = match &rule.without {
                    None => Hit::new(i, violations.iter().filter(|v| v.rule == rule.name)),
                    // What it let through is what only shows up without it.
                    Some(without) => {
                        let then = without.evaluate(request).violations;
                        Hit::new(i, then.iter().filter(|v| !violations.contains(v)))
                    }
                };
                hit
            })
            .collect();
        Judged {
            actor: request.actor,
            verdict,
            hits,
        }
    }
}

/// A rule that decided about something in a change.
struct Hit {
    /// Its index in [`Rules::rules`].
    rule: usize,
    /// The first path it decided about, and the function in it if the rule
    /// was about that.
    path: String,
    entity: Option<String>,
    files: usize,
}

impl Hit {
    fn new<'a>(rule: usize, targets: impl Iterator<Item = &'a Violation>) -> Option<Self> {
        let targets: Vec<_> = targets.collect();
        let first = targets.first()?;
        let files: BTreeSet<&str> = targets.iter().map(|v| v.path.as_str()).collect();
        Some(Hit {
            rule,
            path: first.path.clone(),
            entity: first.entity.clone(),
            files: files.len(),
        })
    }

    fn line(&self) -> String {
        let mut line = one_line(&self.path);
        if let Some(entity) = &self.entity {
            line = format!("{line}::{}", one_line(entity));
        }
        match self.files - 1 {
            0 => line,
            1 => line + " and 1 more file",
            n => format!("{line} and {n} more files"),
        }
    }
}

struct Judged {
    actor: ActorKind,
    verdict: Effect,
    hits: Vec<Hit>,
}

enum Outcome {
    Judged(Judged),
    Skipped(&'static str),
    Failed(String),
}

struct Past {
    requested: u32,
    shallow: bool,
    action: Action,
    actor: ActorKind,
    agent_authors: Vec<String>,
    rules: Vec<Rule>,
    /// Newest first.
    rows: Vec<(Change, Outcome)>,
}

fn judge_all(n: u32, args: &CheckArgs, base: &str, rules: Rules) -> Result<Past> {
    let repo = args.repo.as_path();
    let shallow = is_shallow(repo)?;
    let list = list_changes(repo, base, n)?;
    let judge = |change: &Change| {
        let judged = || judge_change(repo, shallow, args, &rules, change);
        // A panic fails its change, not the whole run.
        match catch_unwind(AssertUnwindSafe(judged)) {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(err)) => Outcome::Failed(one_line(&format!("{err:#}"))),
            Err(_) => Outcome::Failed("internal error: judging it panicked".to_string()),
        }
    };
    let outcomes = each(&list, judge)?;
    Ok(Past {
        requested: n,
        shallow,
        action: args.action.into(),
        actor: args.actor.into(),
        agent_authors: args.agent_authors.clone(),
        rules: rules.rules,
        rows: list.into_iter().zip(outcomes).collect(),
    })
}

fn judge_change(
    repo: &Path,
    shallow: bool,
    args: &CheckArgs,
    rules: &Rules,
    change: &Change,
) -> Result<Outcome> {
    let Some(parent) = change.parents.first() else {
        return Ok(Outcome::Skipped(if shallow {
            SHALLOW_PARENT
        } else {
            NO_PARENT
        }));
    };
    let actor = if args.agent_authors.is_empty() {
        args.actor.into()
    } else {
        // Who wrote a merge is told by the commits it brought.
        if shallow {
            for head in &change.parents[1..] {
                if fork_cut_off(repo, parent, head)? {
                    return Ok(Outcome::Skipped(SHALLOW_BASE));
                }
            }
        }
        let authors = authors(repo, change, parent)?;
        let is_agent = |who: &String| args.agent_authors.iter().any(|glob| matches(glob, who));
        if authors.iter().any(is_agent) {
            ActorKind::Agent
        } else {
            ActorKind::Human
        }
    };
    // A blob that is missing (a partial clone) would read as a file whose
    // functions can't be told, and match rules it shouldn't.
    need_blobs(repo, parent, &[&change.commit])?;
    let changed = changes_between(repo, parent, &change.commit).map_err(to_anyhow)?;
    Ok(Outcome::Judged(rules.judge(&Request {
        actor,
        action: args.action.into(),
        changes: &changed,
    })))
}

/// Everyone who wrote `change`, each as `Name <email>`: the authors of the
/// commits it brought to its first parent, and their `Co-authored-by` lines.
/// The author of a merge commit itself only pressed the button, so they count
/// only when nobody else is found.
fn authors(repo: &Path, change: &Change, parent: &str) -> Result<Vec<String>> {
    let not_parent = format!("^{parent}");
    let args = [
        "log",
        "-z",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%H%x00%an <%ae>%x00%B",
        &change.commit,
        &not_parent,
        "--",
    ];
    let out = output(repo, &args)?;
    if !out.status.success() {
        return Err(failure(&args, &out));
    }
    // A name or a message may hold any bytes.
    let text = String::from_utf8_lossy(&out.stdout);
    let fields: Vec<&str> = text.split_terminator('\0').collect();
    let mut authors = Vec::new();
    let mut merged_by = None;
    for commit in fields.chunks(3) {
        let [id, author, message] = commit else {
            bail!("unexpected `git log` output");
        };
        if *id == change.commit && change.parents.len() > 1 {
            merged_by = Some(author.to_string());
        } else {
            authors.push(author.to_string());
        }
        authors.extend(message.lines().filter_map(co_author));
    }
    if authors.is_empty() {
        authors.extend(merged_by);
    }
    Ok(authors)
}

/// The value of a `Co-authored-by:` line. Any line of the message, not only
/// its last paragraph: a squash keeps the messages it joined.
fn co_author(line: &str) -> Option<String> {
    let (key, who) = line.split_once(':')?;
    key.trim()
        .eq_ignore_ascii_case("co-authored-by")
        .then(|| who.trim().to_string())
}

/// Whether `glob` matches the name, the email or all of a `Name <email>`.
fn matches(glob: &str, who: &str) -> bool {
    let (name, email) = who.rsplit_once('<').unwrap_or((who, ""));
    let email = email.trim_end().trim_end_matches('>');
    [who, name.trim(), email]
        .iter()
        .any(|text| !text.is_empty() && glob_matches(glob, text))
}

/// `*` is any run of characters, `?` one, and case doesn't count.
fn glob_matches(glob: &str, text: &str) -> bool {
    let glob: Vec<char> = glob.to_lowercase().chars().collect();
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let (mut g, mut t) = (0, 0);
    // The last `*`, and where the text it takes ends.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match glob.get(g) {
            Some('*') => {
                star = Some((g, t));
                g += 1;
            }
            Some(&c) if c == '?' || c == text[t] => {
                g += 1;
                t += 1;
            }
            _ => {
                let Some((at, end)) = star else { return false };
                star = Some((at, end + 1));
                g = at + 1;
                t = end + 1;
            }
        }
    }
    glob[g..].iter().all(|&c| c == '*')
}

/// How many changes got each verdict.
#[derive(Default)]
struct Counts {
    allowed: usize,
    review: usize,
    denied: usize,
}

impl Counts {
    fn judged(&self) -> usize {
        self.allowed + self.review + self.denied
    }

    fn line(&self) -> String {
        format!(
            "{} allowed, {} sent to review, {} denied",
            self.allowed, self.review, self.denied
        )
    }

    fn json(&self) -> Value {
        json!({
            "judged": self.judged(),
            "allowed": self.allowed,
            "review": self.review,
            "denied": self.denied,
        })
    }
}

impl Past {
    fn judged(&self) -> impl Iterator<Item = (&Change, &Judged)> {
        self.rows.iter().filter_map(|(change, outcome)| {
            if let Outcome::Judged(j) = outcome {
                Some((change, j))
            } else {
                None
            }
        })
    }

    /// The verdicts on the changes of `actor`, or on all.
    fn counts(&self, actor: Option<ActorKind>) -> Counts {
        let mut counts = Counts::default();
        for (_, j) in self.judged() {
            if actor.map_or(true, |a| a == j.actor) {
                match j.verdict {
                    Effect::Allow => counts.allowed += 1,
                    Effect::Review => counts.review += 1,
                    Effect::Deny => counts.denied += 1,
                }
            }
        }
        counts
    }

    /// The kinds of actors the changes were given.
    fn actors(&self) -> Vec<ActorKind> {
        if self.agent_authors.is_empty() {
            vec![self.actor]
        } else {
            vec![ActorKind::Agent, ActorKind::Human]
        }
    }

    fn failed(&self) -> usize {
        let failed = |(_, o): &&(Change, Outcome)| matches!(o, Outcome::Failed(_));
        self.rows.iter().filter(failed).count()
    }

    /// The changes the rule at `index` decided about, newest first.
    fn hits(&self, index: usize) -> Vec<(&Change, &Judged, &Hit)> {
        self.judged()
            .filter_map(|(change, j)| {
                let hit = j.hits.iter().find(|h| h.rule == index)?;
                Some((change, j, hit))
            })
            .collect()
    }

    fn text(&self, policy: &str) -> Result<String> {
        let mut out = String::new();
        for (i, rule) in self.rules.iter().enumerate() {
            let hits = self.hits(i);
            let what = match rule.effect {
                Effect::Deny => "denied",
                Effect::Review => "sent to review",
                Effect::Allow => "let through what another rule stops in",
            };
            let name = one_line(&rule.name);
            write!(out, "{name}: {what} {}", changes(hits.len()))?;
            if let Some(message) = &rule.message {
                write!(out, " ({})", one_line(message))?;
            }
            out.push('\n');
            for (change, _, hit) in hits.iter().take(EXAMPLES) {
                let title = one_line(&change.title);
                writeln!(out, "  {} {title}", short(&change.commit))?;
                writeln!(out, "    {}", hit.line())?;
            }
            if hits.len() > EXAMPLES {
                writeln!(out, "  and {} older", hits.len() - EXAMPLES)?;
            }
        }
        if !self.rules.is_empty() {
            out.push('\n');
        }

        let all = self.counts(None);
        let (found, judged, failed) = (self.rows.len(), all.judged(), self.failed());
        if judged == 0 {
            writeln!(out, "Nothing was judged (policy {policy})")?;
        } else {
            let line = all.line();
            writeln!(out, "{} judged: {line} (policy {policy})", changes(judged))?;
            if !self.agent_authors.is_empty() {
                for actor in self.actors() {
                    let c = self.counts(Some(actor));
                    let who = if actor == ActorKind::Agent {
                        "agents"
                    } else {
                        "humans"
                    };
                    writeln!(out, "  by {who}, {}: {}", changes(c.judged()), c.line())?;
                }
            }
        }
        writeln!(
            out,
            "{} looked at: {judged} judged, {} skipped, {failed} failed to read",
            changes(found),
            found - judged - failed,
        )?;
        let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, outcome) in &self.rows {
            if let Outcome::Skipped(reason) = outcome {
                *reasons.entry(reason).or_default() += 1;
            }
        }
        for (reason, n) in reasons {
            writeln!(out, "  skipped {n}: {reason}")?;
        }
        for (change, outcome) in &self.rows {
            if let Outcome::Failed(err) = outcome {
                let (id, title) = (short(&change.commit), one_line(&change.title));
                writeln!(out, "  failed {id} {title}: {err}")?;
            }
        }
        if self.shallow && found < self.requested as usize {
            writeln!(
                out,
                "This clone is shallow: `git fetch --unshallow` gets the older changes"
            )?;
        }
        Ok(out)
    }

    fn json(&self, policy: &str, base: &str) -> Value {
        let rules: Vec<Value> = self
            .rules
            .iter()
            .enumerate()
            .map(|(i, rule)| {
                let hits = self.hits(i);
                let examples: Vec<Value> = hits
                    .iter()
                    .take(EXAMPLES)
                    .map(|(change, j, hit)| {
                        json!({
                            "commit": change.commit,
                            "title": change.title,
                            "actor": j.actor,
                            "path": hit.path,
                            "entity": hit.entity,
                            "files": hit.files,
                        })
                    })
                    .collect();
                json!({
                    "rule": rule.name,
                    "effect": rule.effect,
                    "message": rule.message,
                    "changes": hits.len(),
                    "examples": examples,
                })
            })
            .collect();
        let rows: Vec<Value> = self
            .rows
            .iter()
            .map(|(change, outcome)| {
                let (status, reason, judged) = match outcome {
                    Outcome::Judged(j) => ("judged", None, Some(j)),
                    Outcome::Skipped(why) => ("skipped", Some(*why), None),
                    Outcome::Failed(err) => ("failed", Some(err.as_str()), None),
                };
                // `null`, not empty or allowed, for what was never judged.
                let names = judged.map(|j| {
                    let name = |h: &Hit| self.rules[h.rule].name.as_str();
                    j.hits.iter().map(name).collect::<Vec<_>>()
                });
                json!({
                    "commit": change.commit,
                    "title": change.title,
                    "status": status,
                    "reason": reason,
                    "actor": judged.map(|j| j.actor),
                    "verdict": judged.map(|j| j.verdict),
                    "rules": names,
                })
            })
            .collect();
        let actors: Vec<Value> = self
            .actors()
            .into_iter()
            .map(|actor| {
                let mut counts = self.counts(Some(actor)).json();
                counts["actor"] = json!(actor);
                counts
            })
            .collect();
        let mut summary = self.counts(None).json();
        let judged = self.judged().count();
        summary["requested"] = json!(self.requested);
        summary["found"] = json!(self.rows.len());
        summary["skipped"] = json!(self.rows.len() - judged - self.failed());
        summary["failed"] = json!(self.failed());
        summary["shallow"] = json!(self.shallow);
        json!({
            "policy": policy,
            "base": base,
            "action": self.action,
            "agent_authors": self.agent_authors,
            "summary": summary,
            "actors": actors,
            "rules": rules,
            "changes": rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_the_name_the_email_or_both() {
        let claude = "Claude Opus <noreply@anthropic.com>";
        for (glob, who, want) in [
            ("*claude*", claude, true),
            ("Claude Opus", claude, true),
            ("claude", claude, false),
            ("*@anthropic.com", claude, true),
            ("noreply@anthropic.co?", claude, true),
            ("claude*<*@anthropic.com>", claude, true),
            ("*@example.com", claude, false),
            ("*[bot]", "dependabot[bot] <1+dependabot[bot]@x>", true),
            ("*a*a*b", "aaaaaaaa <>", false),
            ("**", "x", true),
            ("É*", "élan <e@x>", true),
            // An empty name or email is nobody.
            ("*", "", false),
        ] {
            assert_eq!(matches(glob, who), want, "{glob:?} on {who:?}");
        }
    }

    #[test]
    fn co_author_lines_in_any_case() {
        for (line, want) in [
            ("Co-authored-by: A <a@x>", Some("A <a@x>")),
            ("Co-Authored-By:B", Some("B")),
            ("Signed-off-by: A <a@x>", None),
            ("Not Co-authored-by: A", None),
            ("", None),
        ] {
            assert_eq!(co_author(line).as_deref(), want, "{line:?}");
        }
    }
}
