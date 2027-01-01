//! Policy rules: declarative rules on paths, entities and actors that the
//! merge queue and `yonk ci` enforce (bead yonk-mub.3).
//!
//! A policy is an ordered list of rules. Each rule names an effect (`deny`,
//! `review` or `allow`) and the targets it applies to:
//!
//! ```json
//! { "rules": [
//!   { "name": "payments-docs-ok", "effect": "allow",
//!     "paths": ["payments/docs/**"] },
//!   { "name": "no-agent-payments", "effect": "deny",
//!     "actors": ["agent"], "actions": ["merge"],
//!     "paths": ["payments/"],
//!     "message": "agents can't merge into payments/" },
//!   { "name": "auth-review", "effect": "review",
//!     "paths": ["src/auth.ts"], "entities": ["verify*"] }
//! ] }
//! ```
//!
//! Evaluation ([`Policy::evaluate`]) takes an [`Request`]: who is acting
//! ([`ActorKind`]), what they are doing ([`Action`]), and the changed paths
//! with the entities changed in each. Every changed path, and every changed
//! entity in it, is a *target*. For each target the **first** matching rule in
//! file order decides (so put exceptions first, like a firewall); a target no
//! rule matches is allowed. The overall [`Verdict`] is the most severe one over
//! all targets: `Deny` > `Review` > `Allow`.
//!
//! Matching:
//! - `paths` are globs on repo-relative `/`-separated paths: `*` matches within
//!   one path segment, `**` across segments (`a/**/b` also matches `a/b`), `?`
//!   one character. A pattern ending in `/` matches everything under that
//!   directory (`payments/` is `payments/**`). No `paths` means every path.
//!   `**/` may match nothing only as a whole segment: `a**/b` matches `ax/b`
//!   and `a/b`, not `ab`. In patterns and changed paths `\` is read as `/`, and
//!   any leading `./` and `/` are dropped; `.`, `..` and `//` further in are
//!   compared as written.
//! - `entities` are globs on entity names (`*` matches anything, dots
//!   included, so `Billing.*` matches every method of `Billing`). A rule with
//!   `entities` only applies to entity targets. When a change lists no
//!   entities for a path (unknown, e.g. an unsupported language) an entity rule
//!   on that path still matches: a policy gate fails closed. Such a rule may
//!   or may not be the one that decides, so it doesn't end the search: the most
//!   severe rule up to and including the first one without `entities` wins.
//! - `actors` and `actions`: empty means any.
//!
//! The rules deserialize with serde, so `yonk ci` can embed [`PolicyConfig`]
//! in its own config file whatever its format; [`Policy::from_json`] reads a
//! standalone JSON policy.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::parse::{is_ecma, member_patterns, shown_member};
use crate::Language;

/// Errors from building a policy.
#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("policy is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("policy rule #{index}: {reason}")]
    InvalidRule { index: usize, reason: String },
}

/// Who performs an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActorKind {
    /// A person.
    Human,
    /// An AI coding agent.
    Agent,
    /// Automation that is not an agent (CI jobs, dependency bots).
    Bot,
}

/// What the actor is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Land a change on the target branch (the merge queue, `yonk ci`).
    Merge,
    /// Push or propose a change (a branch, a PR).
    Push,
    /// Claim a file or symbol on the claim board.
    Claim,
}

/// What a rule does to the targets it matches. Ordered by severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    /// Explicitly allowed (an exception to later rules).
    Allow,
    /// Allowed only after a human review.
    Review,
    /// Refused.
    Deny,
}

/// The overall outcome of an evaluation. Same scale as [`Effect`].
pub type Verdict = Effect;

/// One rule as written in the config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    /// Identifies the rule in reports. Defaults to `rule-<n>` (1-based).
    #[serde(default)]
    pub name: Option<String>,
    pub effect: Effect,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub entities: Vec<String>,
    #[serde(default)]
    pub actors: Vec<ActorKind>,
    #[serde(default)]
    pub actions: Vec<Action>,
    /// Shown to the actor when the rule fires.
    #[serde(default)]
    pub message: Option<String>,
}

/// The `policy` section of a config: an ordered list of rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyConfig {
    #[serde(default)]
    pub rules: Vec<RuleSpec>,
}

/// A changed path and the entities changed in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// Repo-relative path. `\` is read as `/`; leading `./` and `/` are dropped.
    pub path: String,
    /// Names of changed entities (as `Entity::name`). Empty means unknown.
    #[serde(default)]
    pub entities: Vec<String>,
}

impl Change {
    pub fn path(path: impl Into<String>) -> Self {
        Change {
            path: path.into(),
            entities: Vec::new(),
        }
    }

    pub fn with_entities<I, S>(path: impl Into<String>, entities: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Change {
            path: path.into(),
            entities: entities.into_iter().map(Into::into).collect(),
        }
    }
}

/// What to evaluate: an actor doing an action to a set of changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request<'a> {
    pub actor: ActorKind,
    pub action: Action,
    pub changes: &'a [Change],
}

/// One rule firing on one target (allow rules are not reported).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Violation {
    pub rule: String,
    pub effect: Effect,
    pub path: String,
    /// The entity, for an entity target.
    pub entity: Option<String>,
    pub message: Option<String>,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.effect {
            Effect::Deny => "denied",
            Effect::Review => "needs review",
            Effect::Allow => "allowed",
        };
        write!(f, "{}", self.path)?;
        if let Some(e) = &self.entity {
            write!(f, "::{e}")?;
        }
        write!(f, ": {what} by rule {}", self.rule)?;
        if let Some(m) = &self.message {
            write!(f, " ({m})")?;
        }
        Ok(())
    }
}

/// The result of [`Policy::evaluate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub verdict: Verdict,
    /// Deny and review findings, in change order.
    pub violations: Vec<Violation>,
}

impl Decision {
    pub fn is_allowed(&self) -> bool {
        self.verdict == Effect::Allow
    }
    pub fn is_denied(&self) -> bool {
        self.verdict == Effect::Deny
    }
}

#[derive(Debug, Clone)]
struct Rule {
    name: String,
    effect: Effect,
    paths: Vec<Glob>,
    entities: Vec<EntityGlob>,
    actors: Vec<ActorKind>,
    actions: Vec<Action>,
    message: Option<String>,
}

impl Rule {
    fn applies_to(&self, actor: ActorKind, action: Action) -> bool {
        (self.actors.is_empty() || self.actors.contains(&actor))
            && (self.actions.is_empty() || self.actions.contains(&action))
    }

    fn matches_path(&self, path: &str) -> bool {
        self.paths.is_empty() || self.paths.iter().any(|g| g.matches(path))
    }

    /// `entity == None` is a path target: rules with entity patterns skip it.
    /// `Some(None)` is an unknown entity: entity rules match it (fail closed).
    fn matches(&self, path: &str, entity: Option<Option<&str>>) -> bool {
        if !self.matches_path(path) {
            return false;
        }
        match entity {
            None => self.entities.is_empty(),
            Some(None) => true,
            Some(Some(name)) => {
                self.entities.is_empty() || self.entities.iter().any(|g| g.matches(path, name))
            }
        }
    }
}

/// A validated, ready-to-evaluate policy.
#[derive(Debug, Clone, Default)]
pub struct Policy {
    rules: Vec<Rule>,
}

impl Policy {
    /// Parse a standalone JSON policy (`{"rules": [...]}`).
    pub fn from_json(text: &str) -> Result<Self, PolicyError> {
        let config: PolicyConfig = serde_json::from_str(text)?;
        Self::from_config(&config)
    }

    /// Validate a deserialized config: patterns must be non-empty and
    /// well-formed, and rule names unique.
    pub fn from_config(config: &PolicyConfig) -> Result<Self, PolicyError> {
        let mut names = HashSet::new();
        let mut rules = Vec::with_capacity(config.rules.len());
        for (i, spec) in config.rules.iter().enumerate() {
            let index = i + 1;
            let bad = |reason: String| PolicyError::InvalidRule { index, reason };
            let name = match &spec.name {
                Some(n) if n.trim().is_empty() => return Err(bad("empty name".into())),
                Some(n) => n.clone(),
                None => format!("rule-{index}"),
            };
            if !names.insert(name.clone()) {
                return Err(bad(format!("duplicate rule name {name:?}")));
            }
            let paths = spec
                .paths
                .iter()
                .map(|p| Glob::path(p).map_err(bad))
                .collect::<Result<Vec<_>, _>>()?;
            let entities = spec
                .entities
                .iter()
                .map(|p| EntityGlob::new(p).map_err(bad))
                .collect::<Result<Vec<_>, _>>()?;
            rules.push(Rule {
                name,
                effect: spec.effect,
                paths,
                entities,
                actors: spec.actors.clone(),
                actions: spec.actions.clone(),
                message: spec.message.clone(),
            });
        }
        Ok(Policy { rules })
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Evaluate `req`: first matching rule per target (for an unknown entity,
    /// the most severe rule that may apply), most severe overall.
    pub fn evaluate(&self, req: &Request<'_>) -> Decision {
        let active: Vec<&Rule> = self
            .rules
            .iter()
            .filter(|r| r.applies_to(req.actor, req.action))
            .collect();
        let mut verdict = Effect::Allow;
        let mut violations = Vec::new();
        for change in req.changes {
            let path = normalize_path(&change.path);
            let mut targets: Vec<Option<Option<&str>>> = vec![None];
            if change.entities.is_empty() {
                targets.push(Some(None));
            } else {
                targets.extend(change.entities.iter().map(|e| Some(Some(e.as_str()))));
            }
            for target in targets {
                let mut matching = active.iter().filter(|r| r.matches(&path, target));
                let Some(mut rule) = matching.next() else {
                    continue;
                };
                if target == Some(None) {
                    // An entity rule may not match the real entity, so it can't
                    // hide a stricter rule after it. A path-wide rule does.
                    let mut last = rule;
                    while !last.entities.is_empty() {
                        let Some(next) = matching.next() else { break };
                        if next.effect > rule.effect {
                            rule = next;
                        }
                        last = next;
                    }
                }
                if rule.effect == Effect::Allow {
                    continue;
                }
                verdict = verdict.max(rule.effect);
                let v = Violation {
                    rule: rule.name.clone(),
                    effect: rule.effect,
                    path: path.clone(),
                    entity: target.flatten().map(str::to_owned),
                    message: rule.message.clone(),
                };
                // An unknown-entity target firing the same rule as the path
                // target would only repeat it.
                if !violations.contains(&v) {
                    violations.push(v);
                }
            }
        }
        Decision {
            verdict,
            violations,
        }
    }
}

/// Read `\` as `/` and drop every leading `./` and `/`, in any order.
fn normalize_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut p = path.trim_start_matches('/');
    while let Some(rest) = p.strip_prefix("./") {
        p = rest.trim_start_matches('/');
    }
    p.to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Lit(char),
    /// `?`: one character (not the separator).
    One,
    /// `*`: any run of characters without the separator.
    Star,
    /// `**`: any run of characters.
    DoubleStar,
    /// `**/` at the start of a segment: empty, or any run ending in the separator.
    DoubleStarSlash,
}

/// A glob on entity names.
#[derive(Debug, Clone)]
struct EntityGlob {
    glob: Glob,
    /// The same with a TS/JS member spelled as its key: `C."k"` is `C.k`.
    keyed: Vec<Glob>,
}

impl EntityGlob {
    fn new(pattern: &str) -> Result<Self, String> {
        Ok(EntityGlob {
            glob: Glob::entity(pattern)?,
            keyed: member_patterns(pattern)
                .iter()
                .map(|p| Glob::entity(p))
                .collect::<Result<_, _>>()?,
        })
    }

    fn matches(&self, path: &str, name: &str) -> bool {
        let lang = || Language::from_path(Path::new(path));
        let ecma = || lang().is_some_and(is_ecma);
        self.glob.matches(name)
            || (name.contains("%2E")
                && lang()
                    .and_then(|l| shown_member(l, name))
                    .is_some_and(|shown| self.glob.matches(&shown)))
            || (!self.keyed.is_empty() && ecma() && self.keyed.iter().any(|g| g.matches(name)))
    }
}

/// A compiled glob, matched in O(pattern * text) with no backtracking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Glob {
    toks: Vec<Tok>,
    /// `Some('/')` for paths; `None` for entity names (`*` matches anything).
    sep: Option<char>,
}

impl Glob {
    pub(crate) fn path(pattern: &str) -> Result<Self, String> {
        let mut p = normalize_path(pattern);
        if p.is_empty() {
            return Err(format!("empty path pattern {pattern:?}"));
        }
        if p.ends_with('/') {
            p.push_str("**");
        }
        Self::compile(&p, Some('/'))
    }

    fn entity(pattern: &str) -> Result<Self, String> {
        if pattern.trim().is_empty() {
            return Err(format!("empty entity pattern {pattern:?}"));
        }
        Self::compile(pattern, None)
    }

    fn compile(pattern: &str, sep: Option<char>) -> Result<Self, String> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut toks = Vec::with_capacity(chars.len());
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '*' if chars.get(i + 1) == Some(&'*') => {
                    if chars.get(i + 2) == Some(&'*') {
                        return Err(format!("invalid pattern {pattern:?}: `***`"));
                    }
                    // Elsewhere (`a**/b`) the `/` is a literal.
                    let segment_start = i == 0 || chars[i - 1] == '/';
                    if sep.is_some() && segment_start && chars.get(i + 2) == Some(&'/') {
                        toks.push(Tok::DoubleStarSlash);
                        i += 3;
                    } else {
                        toks.push(Tok::DoubleStar);
                        i += 2;
                    }
                }
                '*' => {
                    toks.push(Tok::Star);
                    i += 1;
                }
                '?' => {
                    toks.push(Tok::One);
                    i += 1;
                }
                c => {
                    toks.push(Tok::Lit(c));
                    i += 1;
                }
            }
        }
        Ok(Glob { toks, sep })
    }

    pub(crate) fn matches(&self, text: &str) -> bool {
        let text: Vec<char> = text.chars().collect();
        let n = text.len();
        let is_sep = |c: char| self.sep == Some(c);
        // cur[j]: tokens[..t] match text[..j].
        let mut cur = vec![false; n + 1];
        cur[0] = true;
        for tok in &self.toks {
            let mut next = vec![false; n + 1];
            match *tok {
                Tok::Lit(c) => {
                    for j in 0..n {
                        next[j + 1] = cur[j] && text[j] == c;
                    }
                }
                Tok::One => {
                    for j in 0..n {
                        next[j + 1] = cur[j] && !is_sep(text[j]);
                    }
                }
                Tok::Star => {
                    next[0] = cur[0];
                    for j in 0..n {
                        next[j + 1] = cur[j + 1] || (next[j] && !is_sep(text[j]));
                    }
                }
                Tok::DoubleStar => {
                    next[0] = cur[0];
                    for j in 0..n {
                        next[j + 1] = cur[j + 1] || next[j];
                    }
                }
                Tok::DoubleStarSlash => {
                    // Empty, or any run whose last char is the separator.
                    let mut any = cur[0];
                    next[0] = cur[0];
                    for j in 0..n {
                        next[j + 1] = cur[j + 1] || (any && is_sep(text[j]));
                        any = any || cur[j + 1];
                    }
                }
            }
            if !next.iter().any(|&b| b) {
                return false;
            }
            cur = next;
        }
        cur[n]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ActorKind::*;
    use Effect::*;

    #[test]
    fn path_globs() {
        let cases: &[(&str, &str, bool)] = &[
            ("payments/", "payments/charge.ts", true),
            ("payments/", "payments/deep/x/y.go", true),
            ("payments/", "payments", false),
            ("payments/", "payments2/a.ts", false),
            ("payments/", "src/payments/a.ts", false),
            ("payments/**", "payments/a.ts", true),
            ("**/payments/**", "src/payments/a.ts", true),
            ("**/payments/**", "payments/a.ts", true),
            ("src/*.ts", "src/a.ts", true),
            ("src/*.ts", "src/sub/a.ts", false),
            ("src/**/*.ts", "src/a.ts", true),
            ("src/**/*.ts", "src/x/y/a.ts", true),
            ("src/**/*.ts", "src/x/y/a.go", false),
            ("a/**/b", "a/b", true),
            ("a/**/b", "a/x/b", true),
            ("a/**/b", "a/xb", false),
            ("file?.py", "file1.py", true),
            ("file?.py", "file12.py", false),
            ("file?.py", "file/.py", false),
            ("**", "anything/at/all", true),
            ("*", "top.txt", true),
            ("*", "dir/file", false),
            ("./README.md", "README.md", true),
            ("docs/*.md", "docs/a.md", true),
            ("x/**", "x/", true),
            ("ünï/*", "ünï/cødé.rs", true),
            ("pay/", "/./pay/x", true),
            ("pay/", ".//./pay/x", true),
            ("/./pay/", "pay/x", true),
            ("a**/b", "ab", false),
            ("a**/b", "ax/b", true),
            ("a**/b", "a/b", true),
        ];
        for &(pat, path, want) in cases {
            let g = Glob::path(pat).unwrap();
            assert_eq!(
                g.matches(&normalize_path(path)),
                want,
                "{pat:?} vs {path:?}"
            );
        }
    }

    #[test]
    fn entity_globs() {
        let cases: &[(&str, &str, bool)] = &[
            ("charge", "charge", true),
            ("charge", "chargeCard", false),
            ("charge*", "chargeCard", true),
            ("Billing.*", "Billing.refund", true),
            ("Billing.*", "Billing", false),
            ("*.refund", "Billing.refund", true),
            ("*", "a.b/c", true),
            ("get?", "getX", true),
        ];
        for &(pat, name, want) in cases {
            assert_eq!(
                Glob::entity(pat).unwrap().matches(name),
                want,
                "{pat:?} vs {name:?}"
            );
        }
    }

    /// A rule holds for a TS/JS member in any spelling of its name.
    #[test]
    fn entity_globs_on_quoted_members() {
        for (pat, path, name, want) in [
            ("C.'k'", "a.ts", "C.k", true),
            ("C.\"k\"", "a.ts", "C.k", true),
            ("*['k']", "a.js", "C.k", true),
            ("C.\"a-*\"", "a.tsx", "C.'a-b'", true),
            ("C.'k*'", "a.ts", "C.k1", true),
            ("C.'k*'", "a.ts", "C.'k-1'", true),
            ("C.'k'", "a.ts", "C.key", false),
            ("C.'k'", "a.py", "C.k", false),
        ] {
            let json = format!(
                r#"{{ "rules": [{{ "name": "r", "effect": "deny", "entities": [{}] }}] }}"#,
                serde_json::to_string(pat).unwrap()
            );
            let policy = Policy::from_json(&json).unwrap();
            let got = policy.rules[0].matches(path, Some(Some(name)));
            assert_eq!(got, want, "{pat} vs {path}::{name}");
        }
    }

    #[test]
    fn glob_has_no_exponential_blowup() {
        let g = Glob::path("**a**a**a**a**a**a**a**a**b").unwrap();
        let text = "a".repeat(5_000);
        assert!(!g.matches(&text));
    }

    fn example_policy() -> Policy {
        Policy::from_json(
            r#"{ "rules": [
              { "name": "payments-docs-ok", "effect": "allow",
                "paths": ["payments/docs/**"] },
              { "name": "no-agent-payments", "effect": "deny",
                "actors": ["agent"], "actions": ["merge"],
                "paths": ["payments/"],
                "message": "agents can't merge into payments/" },
              { "name": "auth-review", "effect": "review",
                "paths": ["src/auth.ts"], "entities": ["verify*"] },
              { "name": "bots-no-migrations", "effect": "deny",
                "actors": ["bot"], "paths": ["**/migrations/**"] }
            ] }"#,
        )
        .unwrap()
    }

    #[test]
    fn enforcement_table() {
        let policy = example_policy();
        struct Case {
            name: &'static str,
            actor: ActorKind,
            action: Action,
            changes: Vec<Change>,
            verdict: Effect,
            fired: &'static [&'static str],
        }
        let cases = vec![
            Case {
                name: "agent merging into payments is denied",
                actor: Agent,
                action: Action::Merge,
                changes: vec![Change::path("payments/charge.ts")],
                verdict: Deny,
                fired: &["no-agent-payments"],
            },
            Case {
                name: "human merging into payments is allowed",
                actor: Human,
                action: Action::Merge,
                changes: vec![Change::path("payments/charge.ts")],
                verdict: Allow,
                fired: &[],
            },
            Case {
                name: "agent pushing (not merging) to payments is allowed",
                actor: Agent,
                action: Action::Push,
                changes: vec![Change::path("payments/charge.ts")],
                verdict: Allow,
                fired: &[],
            },
            Case {
                name: "earlier allow rule is an exception",
                actor: Agent,
                action: Action::Merge,
                changes: vec![Change::path("payments/docs/README.md")],
                verdict: Allow,
                fired: &[],
            },
            Case {
                name: "one denied path denies the whole change set",
                actor: Agent,
                action: Action::Merge,
                changes: vec![
                    Change::path("src/app.ts"),
                    Change::path("./payments/refund.ts"),
                ],
                verdict: Deny,
                fired: &["no-agent-payments"],
            },
            Case {
                name: "entity rule fires on a matching entity",
                actor: Human,
                action: Action::Merge,
                changes: vec![Change::with_entities(
                    "src/auth.ts",
                    ["login", "verifyToken"],
                )],
                verdict: Review,
                fired: &["auth-review"],
            },
            Case {
                name: "entity rule ignores other entities",
                actor: Agent,
                action: Action::Merge,
                changes: vec![Change::with_entities("src/auth.ts", ["login"])],
                verdict: Allow,
                fired: &[],
            },
            Case {
                name: "unknown entities fail closed",
                actor: Agent,
                action: Action::Merge,
                changes: vec![Change::path("src/auth.ts")],
                verdict: Review,
                fired: &["auth-review"],
            },
            Case {
                name: "deny outranks review",
                actor: Agent,
                action: Action::Merge,
                changes: vec![
                    Change::with_entities("src/auth.ts", ["verify"]),
                    Change::path("payments/x.go"),
                ],
                verdict: Deny,
                fired: &["auth-review", "no-agent-payments"],
            },
            Case {
                name: "rule without actions applies to every action",
                actor: Bot,
                action: Action::Claim,
                changes: vec![Change::path("db/migrations/001.sql")],
                verdict: Deny,
                fired: &["bots-no-migrations"],
            },
            Case {
                name: "no changes is allowed",
                actor: Agent,
                action: Action::Merge,
                changes: vec![],
                verdict: Allow,
                fired: &[],
            },
        ];
        for c in cases {
            let d = policy.evaluate(&Request {
                actor: c.actor,
                action: c.action,
                changes: &c.changes,
            });
            assert_eq!(d.verdict, c.verdict, "{}", c.name);
            let fired: Vec<&str> = d.violations.iter().map(|v| v.rule.as_str()).collect();
            assert_eq!(fired, c.fired, "{}", c.name);
        }
    }

    #[test]
    fn violations_carry_target_and_message() {
        let d = example_policy().evaluate(&Request {
            actor: Agent,
            action: Action::Merge,
            changes: &[
                Change::path("payments\\charge.ts"),
                Change::with_entities("src/auth.ts", ["verifyToken"]),
            ],
        });
        assert!(d.is_denied() && !d.is_allowed());
        assert_eq!(
            d.violations[0].to_string(),
            "payments/charge.ts: denied by rule no-agent-payments \
             (agents can't merge into payments/)"
        );
        assert_eq!(d.violations[1].entity.as_deref(), Some("verifyToken"));
        assert_eq!(
            d.violations[1].to_string(),
            "src/auth.ts::verifyToken: needs review by rule auth-review"
        );
    }

    #[test]
    fn first_match_wins_in_file_order() {
        let p = Policy::from_json(
            r#"{"rules":[
              {"effect":"review","paths":["lib/"]},
              {"effect":"deny","paths":["lib/core.rs"]}
            ]}"#,
        )
        .unwrap();
        let d = p.evaluate(&Request {
            actor: Human,
            action: Action::Merge,
            changes: &[Change::path("lib/core.rs")],
        });
        assert_eq!(d.verdict, Review);
        assert_eq!(d.violations[0].rule, "rule-1");
    }

    #[test]
    fn unknown_entity_takes_the_most_severe_reachable_rule() {
        let allow = r#"{"effect":"allow","paths":["pay/"],"entities":["docs*"]}"#;
        let review = r#"{"effect":"review","paths":["pay/"],"entities":["get*"]}"#;
        let deny = r#"{"effect":"deny","paths":["pay/"],"entities":["verify*"]}"#;
        let allow_path = r#"{"effect":"allow","paths":["pay/"]}"#;
        let cases: &[(&[&str], Effect, &[&str])] = &[
            (&[allow, deny], Deny, &["rule-2"]),
            (&[review, deny], Deny, &["rule-2"]),
            (&[allow, review, deny], Deny, &["rule-3"]),
            (&[deny, allow, deny], Deny, &["rule-1"]),
            (&[allow, allow_path, deny], Allow, &[]),
            (&[allow_path, deny], Allow, &[]),
            (&[review, allow_path, deny], Review, &["rule-1"]),
        ];
        for &(rules, verdict, fired) in cases {
            let json = format!(r#"{{"rules":[{}]}}"#, rules.join(","));
            let d = Policy::from_json(&json).unwrap().evaluate(&Request {
                actor: Agent,
                action: Action::Merge,
                changes: &[Change::path("pay/a.ts")],
            });
            assert_eq!(d.verdict, verdict, "{json}");
            let names: Vec<&str> = d.violations.iter().map(|v| v.rule.as_str()).collect();
            assert_eq!(names, fired, "{json}");
        }
    }

    #[test]
    fn empty_policy_allows_everything() {
        let p = Policy::from_json("{}").unwrap();
        assert!(p.is_empty());
        let d = p.evaluate(&Request {
            actor: Agent,
            action: Action::Merge,
            changes: &[Change::path("anything")],
        });
        assert!(d.is_allowed() && d.violations.is_empty());
    }

    #[test]
    fn invalid_configs_are_errors_not_panics() {
        let cases: &[(&str, &str)] = &[
            ("not json", "valid JSON"),
            (r#"{"rules":[{"effect":"block"}]}"#, "valid JSON"),
            (
                r#"{"rules":[{"effect":"deny","actors":["robot"]}]}"#,
                "valid JSON",
            ),
            (
                r#"{"rules":[{"effect":"deny","path":["a"]}]}"#,
                "valid JSON",
            ),
            (r#"{"rules":[{"effect":"deny","paths":[""]}]}"#, "#1"),
            (r#"{"rules":[{"effect":"deny","paths":["a/***"]}]}"#, "***"),
            (
                r#"{"rules":[{"effect":"deny","entities":[" "]}]}"#,
                "empty entity",
            ),
            (
                r#"{"rules":[{"name":"x","effect":"deny"},{"name":"x","effect":"allow"}]}"#,
                "#2: duplicate",
            ),
            (r#"{"rules":[{"name":"","effect":"deny"}]}"#, "empty name"),
        ];
        for &(json, want) in cases {
            let err = Policy::from_json(json).unwrap_err().to_string();
            assert!(err.contains(want), "{json}: {err}");
        }
    }

    #[test]
    fn config_embeds_in_other_formats() {
        // `yonk ci` can nest PolicyConfig in its own config struct.
        #[derive(Deserialize)]
        struct CiConfig {
            policy: PolicyConfig,
        }
        let ci: CiConfig = serde_json::from_str(
            r#"{"policy":{"rules":[{"effect":"deny","actors":["agent"],"paths":["payments/"]}]}}"#,
        )
        .unwrap();
        let p = Policy::from_config(&ci.policy).unwrap();
        let d = p.evaluate(&Request {
            actor: Agent,
            action: Action::Merge,
            changes: &[Change::path("payments/a.ts")],
        });
        assert!(d.is_denied());
    }
}
