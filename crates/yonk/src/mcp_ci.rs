//! MCP tool `can_i_land`: one question, one verdict (bead yonk-mub.2).
//!
//! An agent asks "can I land this change?" and gets a verdict plus the
//! reasons behind it, built from the pieces `yonk ci run` uses:
//!
//! - **conflicts**: files the merge of head onto the base leaves in conflict
//!   (`yonk check` and `yonk preview`, in memory), cross-checked against
//!   `git merge-tree` for what neither models (file/directory, file modes);
//! - **findings**: `yonk check`'s silent breaks. A both-edited one warns,
//!   unless a required `check` step is `strict`; any other blocks, unless the
//!   pipeline's `check` step is optional;
//! - **claims**: other agents' live claims that clash with the change. They
//!   block when the `claim` step is required, else warn. Only the local
//!   board is read: no network;
//! - **tests**: the affected tests, run on the head commit;
//! - **policy**: `.yonk/policy.json`, for an agent merging the change. A
//!   review hit blocks too (`yonk ci` lets it pass): an agent can't give the
//!   human review the rule asks for;
//! - **pipeline**: required `.yonk/ci.toml` steps this tool does not run.
//!
//! Both config files are read from the base commit, so a change cannot
//! loosen the gates that judge it. With no `.yonk/ci.toml` there, every gate
//! is required. A remote base is judged as last fetched.
//!
//! [`gather`] collects [`Facts`] from git and [`decide`] is a pure function
//! from facts to a [`Decision`], so every verdict is testable on fixtures.
//!
//! Verdicts, strongest first: `blocked`, `unknown` (something that matters
//! could not be evaluated), `ready_with_warnings`, `ready`. Only the last two
//! set `can_land`: a check that could not run never reads as a pass.
//!
//! Test runners' output is captured: stdout is the MCP protocol stream. The
//! process's working directory never changes, as the server has other threads.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{bail, Context as _, Result};
use serde_json::{json, Value};
use yonk_core::checks::{FindingKind, MAX_FILE_BYTES};
use yonk_core::ci::config::{ConfigError, CONFIG_PATH};
use yonk_core::ci::{Config, StepKind};
use yonk_core::claims::{self, Board, Intent, Target};
use yonk_core::policy::{Action, ActorKind, Change, Effect, Policy, Request as PolicyRequest};
use yonk_core::queue::engine::Touch;
use yonk_core::queue::git::{self as qgit, Git};
use yonk_core::{Language, MergeOptions, MergeOutcome};

use crate::gitread::{cat_blobs, commit, diff_raw, git, Renames};
use crate::mcp::Tool;
use crate::policy_cmd::{branch_changes, read_at, POLICY_PATH};
use crate::verify_cmd::{self, Mode, RunCmd};

/// Bytes of a failing runner's output kept in the report.
const OUTPUT_TAIL: usize = 2000;

/// Most affected test files listed in the report (`affected_count` has all).
const MAX_LISTED_TESTS: usize = 50;

/// The compose files `yonk ci`'s `env` step starts (`ci_cmd.rs`).
const COMPOSE_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];

/// The tool, appended to the MCP registry. It is callable but not listed
/// (`mcp::UNLISTED`) until `tools/list` has room for it.
pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "can_i_land",
        description: DESCRIPTION,
        input_schema: schema,
        handler: handle,
    }]
}

const DESCRIPTION: &str = "Call it before landing: can `head` merge into `base`? Returns a \
verdict (ready, ready_with_warnings, blocked, unknown) with reasons: conflicts, semantic breaks, \
claims, affected tests, policy. run_tests=false skips running them.";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "head": { "type": "string" },
            "base": { "type": "string" },
            "run_tests": { "type": "boolean" },
            "agent": { "type": "string" }
        }
    })
}

fn handle(args: &Value) -> std::result::Result<String, String> {
    let req = Request::from_args(args)?;
    let cwd = std::env::current_dir().map_err(|e| format!("reading the current directory: {e}"))?;
    let facts = gather(&cwd, &req).map_err(|e| format!("{e:#}"))?;
    Ok(report(&facts, &decide(&facts)).to_string())
}

// ------------------------------------------------------------------ request

/// The tool's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub head: String,
    /// Default: main as the working tree's `.yonk/ci.toml` names it.
    pub base: Option<String>,
    pub run_tests: bool,
    /// Default: as `yonk claim` resolves it.
    pub agent: Option<String>,
}

impl Default for Request {
    fn default() -> Self {
        Request {
            head: "HEAD".into(),
            base: None,
            run_tests: true,
            agent: None,
        }
    }
}

impl Request {
    fn from_args(args: &Value) -> std::result::Result<Request, String> {
        if !(args.is_object() || args.is_null()) {
            return Err("arguments must be an object".into());
        }
        let s = |key: &str| match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
            Some(_) => Err(format!("`{key}` must be a string")),
        };
        let run_tests = match args.get("run_tests") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("`run_tests` must be a boolean".into()),
        };
        Ok(Request {
            head: s("head")?.unwrap_or_else(|| "HEAD".into()),
            base: s("base")?,
            run_tests,
            agent: s("agent")?,
        })
    }
}

// -------------------------------------------------------------------- facts

/// Everything the verdict is decided from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The base ref as asked, and its commit.
    pub base: String,
    pub base_commit: String,
    pub head_commit: String,
    /// Head is checked out here with uncommitted work, which isn't judged.
    pub dirty: bool,
    pub gates: Gates,
    pub merge: MergeFacts,
    pub claims: ClaimFacts,
    pub policy: PolicyFacts,
    pub tests: TestFacts,
}

/// How the base commit's pipeline weighs the facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gates {
    /// Where the gates came from.
    pub source: String,
    /// The pipeline can't be told; the strict defaults below apply.
    pub error: Option<String>,
    /// Other agents' claims block (else warn).
    pub claims_block: bool,
    /// Semantic breaks only warn.
    pub check_optional: bool,
    /// Both-edited findings block too.
    pub check_strict: bool,
    /// The `policy` step, if any: whether it is required.
    pub policy_required: Option<bool>,
    /// Steps this tool can't run.
    pub not_run: Vec<StepNotRun>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepNotRun {
    pub name: String,
    pub kind: StepKind,
    pub required: bool,
}

impl Default for Gates {
    fn default() -> Self {
        Gates {
            source: "the built-in default".into(),
            error: None,
            claims_block: true,
            check_optional: false,
            check_strict: false,
            policy_required: None,
            not_run: Vec::new(),
        }
    }
}

impl Gates {
    /// The gates `config` sets. Of two steps of one kind, a required one wins.
    fn from_config(config: &Config, has_compose: bool) -> Gates {
        let need = |kind: StepKind| {
            let mut of_kind = config.steps.iter().filter(|s| s.kind == kind).peekable();
            of_kind
                .peek()
                .is_some()
                .then(|| of_kind.any(|s| s.required))
        };
        Gates {
            source: CONFIG_PATH.into(),
            error: None,
            claims_block: need(StepKind::Claim) == Some(true),
            check_optional: need(StepKind::Check) == Some(false),
            // An optional strict step can't fail the pipeline, so it can't block.
            check_strict: config
                .steps
                .iter()
                .any(|s| s.kind == StepKind::Check && s.required && s.strict),
            policy_required: need(StepKind::Policy),
            not_run: config
                .steps
                .iter()
                .filter(|s| s.kind == StepKind::Run || (s.kind == StepKind::Env && has_compose))
                .map(|s| StepNotRun {
                    name: s.name.clone(),
                    kind: s.kind,
                    required: s.required,
                })
                .collect(),
        }
    }
}

/// What merging head onto the base does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeFacts {
    /// What could not be evaluated.
    pub errors: Vec<String>,
    pub conflicts: BTreeSet<String>,
    /// Files Yonk merges cleanly where plain git conflicts.
    pub needs_driver: Vec<String>,
    pub findings: Vec<FindingFact>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindingFact {
    pub path: Option<String>,
    pub line: Option<usize>,
    pub kind: FindingKind,
    pub symbol: String,
    pub message: String,
}

/// Other agents' live claims that clash with the change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaimFacts {
    pub error: Option<String>,
    pub held: BTreeSet<HeldClaim>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct HeldClaim {
    pub target: String,
    pub agent: String,
    pub branch: String,
}

/// What the base commit's policy says about the change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyFacts {
    pub error: Option<String>,
    pub hits: Vec<PolicyHit>,
}

/// A deny or review rule firing on one target of the change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyHit {
    pub rule: String,
    pub review: bool,
    /// `<path>` or `<path>::<entity>`.
    pub target: String,
    pub message: Option<String>,
}

/// The affected tests and, if they ran, their results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestFacts {
    /// The affected tests could not be selected.
    pub error: Option<String>,
    pub mode: Mode,
    pub mode_reason: Option<String>,
    pub selected: Vec<String>,
    pub total: usize,
    /// Why the tests were not run, when that was asked.
    pub skipped: Option<String>,
    /// They ran in a temporary worktree, without untracked dependencies.
    pub temporary: bool,
    pub runs: Vec<TestRun>,
}

impl TestFacts {
    fn failed(error: String) -> TestFacts {
        TestFacts {
            error: Some(error),
            mode: Mode::None,
            mode_reason: None,
            selected: Vec::new(),
            total: 0,
            skipped: None,
            temporary: false,
            runs: Vec::new(),
        }
    }
}

/// One runner command and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestRun {
    pub command: String,
    pub result: RunResult,
    /// The tail of its output, unless it passed.
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunResult {
    Passed,
    Failed,
    /// It never started, or was killed: no result either way.
    Unknown(String),
}

// ----------------------------------------------------------------- decision

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Ready,
    ReadyWithWarnings,
    Unknown,
    Blocked,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Ready => "ready",
            Verdict::ReadyWithWarnings => "ready_with_warnings",
            Verdict::Unknown => "unknown",
            Verdict::Blocked => "blocked",
        }
    }

    pub fn can_land(self) -> bool {
        matches!(self, Verdict::Ready | Verdict::ReadyWithWarnings)
    }
}

/// How much a reason weighs. Ordered: a verdict is its heaviest reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warn,
    Unknown,
    Block,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warn => "warn",
            Severity::Unknown => "unknown",
            Severity::Block => "block",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Conflict,
    Finding,
    Claim,
    Policy,
    Tests,
    Pipeline,
    Worktree,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Conflict => "conflict",
            Category::Finding => "finding",
            Category::Claim => "claim",
            Category::Policy => "policy",
            Category::Tests => "tests",
            Category::Pipeline => "pipeline",
            Category::Worktree => "worktree",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    pub category: Category,
    pub severity: Severity,
    pub message: String,
}

fn reason(category: Category, severity: Severity, message: impl Into<String>) -> Reason {
    Reason {
        category,
        severity,
        message: message.into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub verdict: Verdict,
    /// Heaviest first.
    pub reasons: Vec<Reason>,
    pub summary: String,
}

/// The verdict for `facts`: that of the heaviest reason.
pub fn decide(facts: &Facts) -> Decision {
    let mut reasons = merge_reasons(facts);
    reasons.extend(claim_reasons(facts));
    reasons.extend(policy_reasons(facts));
    reasons.extend(test_reasons(&facts.tests));
    reasons.extend(pipeline_reasons(&facts.gates));
    if facts.dirty {
        reasons.push(reason(
            Category::Worktree,
            Severity::Warn,
            "uncommitted work here is not included: commit it, then ask again",
        ));
    }
    // Stable: gather order within a weight.
    reasons.sort_by_key(|r| std::cmp::Reverse(r.severity));
    let verdict = match reasons.first().map(|r| r.severity) {
        Some(Severity::Block) => Verdict::Blocked,
        Some(Severity::Unknown) => Verdict::Unknown,
        Some(Severity::Warn) => Verdict::ReadyWithWarnings,
        Some(Severity::Info) | None => Verdict::Ready,
    };
    let summary = summary(verdict, &reasons);
    Decision {
        verdict,
        reasons,
        summary,
    }
}

fn merge_reasons(facts: &Facts) -> Vec<Reason> {
    let merge = &facts.merge;
    let mut out = Vec::new();
    for path in &merge.conflicts {
        out.push(reason(
            Category::Conflict,
            Severity::Block,
            format!(
                "{path} conflicts with {}: rebase or merge it and resolve",
                facts.base
            ),
        ));
    }
    for e in &merge.errors {
        out.push(reason(Category::Conflict, Severity::Unknown, e.as_str()));
    }
    for path in &merge.needs_driver {
        out.push(reason(
            Category::Conflict,
            Severity::Info,
            format!("{path} merges cleanly with Yonk but conflicts in plain git"),
        ));
    }
    for f in &merge.findings {
        let at = match (&f.path, f.line) {
            (Some(p), Some(l)) => format!("{p}:{l}: "),
            (Some(p), None) => format!("{p}: "),
            _ => String::new(),
        };
        let warns = if f.kind == FindingKind::BothEdited {
            !facts.gates.check_strict
        } else {
            facts.gates.check_optional
        };
        out.push(reason(
            Category::Finding,
            if warns {
                Severity::Warn
            } else {
                Severity::Block
            },
            format!("{at}{}: {}", f.kind.label(), f.message),
        ));
    }
    out
}

fn claim_reasons(facts: &Facts) -> Vec<Reason> {
    let severity = if facts.gates.claims_block {
        Severity::Block
    } else {
        Severity::Warn
    };
    let mut out: Vec<Reason> = facts
        .claims
        .held
        .iter()
        .map(|c| {
            reason(
                Category::Claim,
                severity,
                format!(
                    "{} is claimed by {} (branch {})",
                    c.target, c.agent, c.branch
                ),
            )
        })
        .collect();
    if let Some(e) = &facts.claims.error {
        out.push(reason(
            Category::Claim,
            Severity::Unknown,
            format!("could not check the claim board: {e}"),
        ));
    }
    out
}

fn policy_reasons(facts: &Facts) -> Vec<Reason> {
    // Only a step that says `required = false` turns the policy advisory.
    let severity = if facts.gates.policy_required == Some(false) {
        Severity::Warn
    } else {
        Severity::Block
    };
    let mut out: Vec<Reason> = facts
        .policy
        .hits
        .iter()
        .map(|h| {
            let what = if h.review {
                "needs human review"
            } else {
                "is denied"
            };
            let why = h
                .message
                .as_deref()
                .map(|m| format!(": {m}"))
                .unwrap_or_default();
            reason(
                Category::Policy,
                severity,
                format!("{} {what} by rule `{}`{why}", h.target, h.rule),
            )
        })
        .collect();
    if let Some(e) = &facts.policy.error {
        out.push(reason(
            Category::Policy,
            Severity::Unknown,
            format!("could not evaluate the policy: {e}"),
        ));
    }
    out
}

fn test_reasons(tests: &TestFacts) -> Vec<Reason> {
    let place = if tests.temporary {
        " (in a temporary worktree of head, without untracked files such as node_modules)"
    } else {
        ""
    };
    // The runs first: whatever else is known, a failed one must block.
    let mut out = Vec::new();
    for r in &tests.runs {
        match &r.result {
            RunResult::Passed => {}
            RunResult::Failed => out.push(reason(
                Category::Tests,
                Severity::Block,
                format!("tests failed: `{}`{place}", r.command),
            )),
            RunResult::Unknown(why) => out.push(reason(
                Category::Tests,
                Severity::Unknown,
                format!("no result from `{}`: {why}", r.command),
            )),
        }
    }
    let n = tests.selected.len();
    let (severity, message) = if let Some(e) = &tests.error {
        (
            Severity::Unknown,
            format!("could not select the affected tests: {e}"),
        )
    } else if n == 0 {
        let why = tests.mode_reason.as_deref().unwrap_or("no reason given");
        match tests.mode {
            Mode::None => (Severity::Info, format!("no affected tests ({why})")),
            _ => (
                Severity::Warn,
                format!("no tests Yonk recognizes cover this change ({why})"),
            ),
        }
    } else if let Some(why) = &tests.skipped {
        (
            Severity::Unknown,
            format!("{n} affected test file(s) not run: {why}"),
        )
    } else if tests.runs.is_empty() {
        (
            Severity::Unknown,
            format!("no runner for the {n} affected test file(s)"),
        )
    } else if out.is_empty() {
        (
            Severity::Info,
            format!("{n} of {} test file(s) affected, all passed", tests.total),
        )
    } else {
        return out;
    };
    out.push(reason(Category::Tests, severity, message));
    out
}

fn pipeline_reasons(gates: &Gates) -> Vec<Reason> {
    let mut out = Vec::new();
    if let Some(e) = &gates.error {
        out.push(reason(
            Category::Pipeline,
            Severity::Unknown,
            format!("can't tell which gates apply: {e}"),
        ));
    }
    for s in &gates.not_run {
        let (severity, need) = if s.required {
            (Severity::Unknown, "required")
        } else {
            (Severity::Info, "optional")
        };
        out.push(reason(
            Category::Pipeline,
            severity,
            format!(
                "{need} `{}` step `{}` is not run by this tool: use `yonk ci run`",
                s.kind.as_str(),
                s.name
            ),
        ));
    }
    out
}

fn summary(verdict: Verdict, reasons: &[Reason]) -> String {
    let top = match reasons.first() {
        Some(r) if r.severity > Severity::Info => r.severity,
        _ => return format!("{}: nothing blocks landing", verdict.as_str()),
    };
    let same: Vec<&str> = reasons
        .iter()
        .filter(|r| r.severity == top)
        .map(|r| r.message.as_str())
        .collect();
    let shown: Vec<&str> = same.iter().take(3).copied().collect();
    let more = if same.len() > shown.len() {
        format!(" (+{} more)", same.len() - shown.len())
    } else {
        String::new()
    };
    format!("{}: {}{more}", verdict.as_str(), shown.join("; "))
}

/// The tool's JSON answer.
pub fn report(facts: &Facts, decision: &Decision) -> Value {
    let tests = &facts.tests;
    json!({
        "verdict": decision.verdict.as_str(),
        "can_land": decision.verdict.can_land(),
        "summary": decision.summary,
        "reasons": decision.reasons.iter().map(|r| json!({
            "category": r.category.as_str(),
            "severity": r.severity.as_str(),
            "message": r.message,
        })).collect::<Vec<_>>(),
        "base": facts.base,
        "base_commit": facts.base_commit,
        "head_commit": facts.head_commit,
        "gates": facts.gates.source,
        "conflicts": facts.merge.conflicts,
        "findings": facts.merge.findings.iter().map(|f| json!({
            "path": f.path,
            "line": f.line,
            "kind": f.kind.label(),
            "symbol": f.symbol,
            "message": f.message,
        })).collect::<Vec<_>>(),
        "claims": facts.claims.held.iter().map(|c| json!({
            "target": c.target,
            "agent": c.agent,
            "branch": c.branch,
        })).collect::<Vec<_>>(),
        "policy_hits": facts.policy.hits.iter().map(|h| json!({
            "rule": h.rule,
            "effect": if h.review { "review" } else { "deny" },
            "target": h.target,
            "message": h.message,
        })).collect::<Vec<_>>(),
        "tests": {
            "mode": mode_str(tests.mode),
            "mode_reason": tests.mode_reason,
            "affected": tests.selected.iter().take(MAX_LISTED_TESTS).collect::<Vec<_>>(),
            "affected_count": tests.selected.len(),
            "total": tests.total,
            "runs": tests.runs.iter().map(|r| json!({
                "command": r.command,
                "result": match r.result {
                    RunResult::Passed => "passed",
                    RunResult::Failed => "failed",
                    RunResult::Unknown(_) => "unknown",
                },
                "output": r.output,
            })).collect::<Vec<_>>(),
        },
    })
}

fn mode_str(mode: Mode) -> &'static str {
    match mode {
        Mode::Selected => "selected",
        Mode::Full => "full",
        Mode::None => "none",
    }
}

// ------------------------------------------------------------------- gather

/// Collect the facts for `req` in the repository containing `dir`. Errors
/// only for a bad request (not a repository, an unknown revision); a part
/// that fails to evaluate is recorded in the facts and weighs as `unknown`.
pub fn gather(dir: &Path, req: &Request) -> Result<Facts> {
    let root = PathBuf::from(
        git(dir, &["rev-parse", "--show-toplevel"])
            .context("not inside a git repository: start `yonk mcp` from your repo")?
            .trim_end_matches(['\r', '\n']),
    );
    let mut config_error = None;
    let named = match &req.base {
        Some(_) => None,
        None => Some(match Config::load(&root) {
            Ok(c) => (c.main, c.remote),
            Err(e) => {
                let missing = matches!(&e, ConfigError::Io { source, .. }
                    if source.kind() == std::io::ErrorKind::NotFound);
                if !missing {
                    config_error = Some(format!("the working tree's {CONFIG_PATH}: {e}"));
                }
                ("main".to_string(), None)
            }
        }),
    };
    // A full ref name, so a tag called `main` can't stand in for the branch.
    let (base, base_ref) = match (&req.base, &named) {
        (Some(b), _) => (b.clone(), b.clone()),
        (None, Some((main, Some(remote)))) => (
            format!("{remote}/{main}"),
            format!("refs/remotes/{remote}/{main}"),
        ),
        (None, Some((main, None))) => (main.clone(), format!("refs/heads/{main}")),
        (None, None) => bail!("no base to land on; pass `base`"),
    };
    // Resolved once, so every part judges the same commits.
    let base_commit = commit(&root, &base_ref)
        .with_context(|| format!("unknown base `{base}` (pass `base`, e.g. origin/main)"))?;
    let head_commit =
        commit(&root, &req.head).with_context(|| format!("unknown head `{}`", req.head))?;

    let mut gates = gates(&root, &base_commit, &head_commit, named.as_ref());
    gates.error = config_error.or(gates.error);

    // What the change touches: entities where Yonk can tell, else files.
    let repo = Git { repo: root.clone() };
    let touches = qgit::touches(&repo, &base_commit, &head_commit)
        .map_err(|e| format!("{:#}", anyhow::Error::from(e)));
    let claims = touches
        .clone()
        .and_then(|t| held_claims(&root, t, req.agent.clone()).map_err(|e| format!("{e:#}")));
    let policy = policy_facts(
        &root,
        &base_commit,
        &head_commit,
        &touches,
        gates.policy_required == Some(true),
    );

    // Uncommitted work is only head's when head is what is checked out.
    let checked_out = commit(&root, "HEAD").is_ok_and(|c| c == head_commit);
    let status = git(
        &root,
        &["status", "--porcelain", "--untracked-files=normal"],
    );
    let clean = matches!(&status, Ok(s) if s.trim().is_empty());
    let tests = test_facts(
        &root,
        &base_commit,
        &head_commit,
        checked_out && clean,
        req.run_tests,
    )
    .unwrap_or_else(|e| TestFacts::failed(format!("{e:#}")));

    Ok(Facts {
        base,
        merge: merge_facts(&root, &base_commit, &head_commit),
        claims: match claims {
            Ok(held) => ClaimFacts { error: None, held },
            Err(e) => ClaimFacts {
                error: Some(e),
                held: BTreeSet::new(),
            },
        },
        policy: policy.unwrap_or_else(|e| PolicyFacts {
            error: Some(format!("{e:#}")),
            hits: Vec::new(),
        }),
        tests,
        gates,
        dirty: checked_out && !clean,
        base_commit,
        head_commit,
    })
}

/// The gates as committed on the base. `named` is the (main, remote) the
/// default base was built from: a base that names another one means the
/// change was judged against the wrong branch.
fn gates(root: &Path, base: &str, head: &str, named: Option<&(String, Option<String>)>) -> Gates {
    let broken = |e: String| Gates {
        error: Some(e),
        ..Gates::default()
    };
    let config = match read_at(root, base, CONFIG_PATH) {
        Ok(None) => return Gates::default(),
        Ok(Some(text)) => match Config::parse(&text) {
            Ok(c) => c,
            Err(e) => return broken(format!("{CONFIG_PATH} on the base commit: {e}")),
        },
        Err(e) => return broken(format!("{e:#}")),
    };
    // If the listing fails, assume there is an environment to start.
    let mut args = vec!["ls-tree", "--name-only", head, "--"];
    args.extend(COMPOSE_FILES);
    let has_compose = git(root, &args).map_or(true, |out| !out.trim().is_empty());
    let mut gates = Gates::from_config(&config, has_compose);
    if let Some((main, remote)) = named {
        if *main != config.main || *remote != config.remote {
            gates.error = Some(format!(
                "{CONFIG_PATH} on the base commit names another main or remote than the working \
                 tree's; pass `base`"
            ));
        }
    }
    gates
}

/// Merge head onto the base with `yonk check` and `yonk preview`, then ask
/// `git merge-tree` whether it sees a conflict that neither reported.
fn merge_facts(root: &Path, base: &str, head: &str) -> MergeFacts {
    let mut facts = MergeFacts::default();
    let checked = crate::check_cmd::check_refs(root, base, head);
    let preview = crate::preview::preview(root, head, base);
    match checked {
        Ok(r) => {
            facts.conflicts.extend(r.conflicts);
            facts.findings = r
                .findings
                .into_iter()
                .map(|l| FindingFact {
                    line: l.line,
                    path: l.finding.path,
                    kind: l.finding.kind,
                    symbol: l.finding.symbol,
                    message: l.finding.message,
                })
                .collect();
            // The check skips a file it can't analyze without saying so.
            match unanalyzed(root, base, head) {
                Ok(skipped) => facts.errors.extend(skipped),
                Err(e) => facts.errors.push(format!(
                    "could not tell which files the semantic check skipped: {e:#}"
                )),
            }
        }
        Err(e) => facts
            .errors
            .push(format!("could not run the semantic check: {e:#}")),
    }
    // Paths Yonk merges cleanly where git's line merge conflicts.
    let mut driver: BTreeSet<String> = BTreeSet::new();
    match preview {
        Ok(p) => {
            // `yonk check` reads a rename as a delete plus an add, so an edit
            // on the other side looks like a conflict there. The preview
            // follows the rename; its clean merge went unchecked.
            for f in p.files.iter().filter(|f| f.outcome == "clean") {
                if let Some(from) = &f.renamed_from {
                    let cleared = facts.conflicts.remove(from) | facts.conflicts.remove(&f.path);
                    if cleared || f.strategy != "trivial" {
                        facts.errors.push(format!(
                            "{} (renamed from {from}) merges cleanly, but was not checked for \
                             semantic breaks: rebase, then ask again",
                            f.path
                        ));
                    }
                }
                if f.git_would_conflict {
                    driver.insert(f.path.clone());
                }
            }
            let conflicts = p.files.into_iter().filter(|f| f.outcome != "clean");
            facts.conflicts.extend(conflicts.map(|f| f.path));
        }
        Err(e) => facts
            .errors
            .push(format!("could not merge the change in memory: {e:#}")),
    }
    match merge_tree(root, base, head) {
        Ok(found) => {
            for (path, stages) in found {
                // git moves a file out of a directory's way (`x~<rev>`); the
                // preview reports it where it was.
                let known = |p: &str| facts.conflicts.contains(p);
                if known(&path) || moved_aside(&path, [base, head]).is_some_and(known) {
                    continue;
                }
                if driver.contains(&path) && stages.content_only() {
                    facts.needs_driver.push(path);
                } else {
                    facts.errors.push(format!(
                        "git reports a conflict on {path} that Yonk does not model (such as \
                         file modes, or a rename)"
                    ));
                }
            }
        }
        Err(e) => facts
            .errors
            .push(format!("could not cross-check with git: {e:#}")),
    }
    facts
}

/// Why the semantic check could not analyze each file it skipped: one message
/// per file in a supported language, changed on either side since the merge
/// base, that has a version `yonk check` can't read or parse. Other files
/// (images, docs) have no code to check.
fn unanalyzed(root: &Path, base: &str, head: &str) -> Result<Vec<String>> {
    let ancestor = git(root, &["merge-base", base, head])?;
    let ancestor = ancestor.trim();
    // Path -> blob ids of the merge base, the base and the head.
    let mut paths: BTreeMap<String, [Option<String>; 3]> = BTreeMap::new();
    for (is_base, side) in [(true, base), (false, head)] {
        for e in diff_raw(root, ancestor, side, Renames::Off)? {
            if Language::from_path(Path::new(&e.path)).is_none() {
                continue;
            }
            let [_, ours, theirs] = paths
                .entry(e.path)
                .or_insert_with(|| [e.old.clone(), e.old.clone(), e.old]);
            *(if is_base { ours } else { theirs }) = e.new;
        }
    }
    let mut ids: Vec<&str> = paths.values().flatten().flatten().map(|s| &**s).collect();
    ids.sort_unstable();
    ids.dedup();
    let blobs = cat_blobs(root, &ids)?;
    let mut out = Vec::new();
    for (path, versions) in &paths {
        let texts = versions.each_ref().map(|id| match id {
            None => Some(""),
            Some(id) => blobs.get(id.as_str()).and_then(|b| b.as_deref()),
        });
        if let Some(why) = why_unanalyzed(Path::new(path), texts) {
            out.push(format!("{path} was not checked for semantic breaks: {why}"));
        }
    }
    Ok(out)
}

/// Why `yonk check` can't analyze a file, given its text at the merge base,
/// the base and the head (`""` if absent, `None` if unreadable), or `None` if
/// it can. The merged text counts too: a line merge of files that parse may
/// not parse.
fn why_unanalyzed(path: &Path, texts: [Option<&str>; 3]) -> Option<String> {
    let lang = Language::from_path(path)?;
    let [Some(ancestor), Some(ours), Some(theirs)] = texts else {
        return Some("it is not UTF-8 text".into());
    };
    let why = |text: &str| {
        if text.len() > MAX_FILE_BYTES {
            return Some(format!("it is over {MAX_FILE_BYTES} bytes"));
        }
        let parsed = yonk_core::parse::parse_entities(lang, text);
        parsed.err().map(|e| e.to_string())
    };
    let distinct = BTreeSet::from([ancestor, ours, theirs]);
    if let Some(found) = distinct.iter().find_map(|text| why(text)) {
        return Some(found);
    }
    if distinct.len() < 3 {
        return None; // The merge takes one of the versions as it is.
    }
    let opts = MergeOptions::default();
    let merged = match yonk_core::merge::merge_files_report(path, ancestor, ours, theirs, &opts) {
        Ok(r) => match r.outcome {
            MergeOutcome::Clean(text) => text,
            // Reported as a conflict already.
            MergeOutcome::Conflict { .. } => return None,
        },
        // As the merge driver does: fall back to lines.
        Err(_) => {
            let m = yonk_core::line::merge_lines(ancestor, ours, theirs, &Default::default());
            if !m.is_clean() {
                return None;
            }
            m.text
        }
    };
    why(&merged).map(|e| format!("once merged, {e}"))
}

/// The path a file had before git moved it out of a directory's way, when
/// `path` is such a new name: `<path>~<rev>`, with each `/` of the merged
/// revision as `_`, then `_<n>` if that name was taken.
fn moved_aside<'a>(path: &'a str, revs: [&str; 2]) -> Option<&'a str> {
    let strip = |path: &'a str| {
        revs.iter()
            .find_map(|rev| path.strip_suffix(&rev.replace('/', "_"))?.strip_suffix('~'))
    };
    // As it is first: a revision may itself end in `_<n>`.
    strip(path).or_else(|| {
        let (bare, n) = path.rsplit_once('_')?;
        let number = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
        strip(bare).filter(|_| number)
    })
}

/// The modes of a conflicted path: merge base, base side, head side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Stages([Option<String>; 3]);

impl Stages {
    /// Whether only the text can be in conflict: regular files on every side
    /// that has one, whose modes merge.
    fn content_only(&self) -> bool {
        let [base, ours, theirs] = &self.0;
        let regular = self.0.iter().flatten().all(|m| m.starts_with("100"));
        regular && (ours == theirs || (base.is_some() && (ours == base || theirs == base)))
    }
}

/// The paths `git merge-tree` leaves in conflict. It writes loose objects,
/// but no ref, index or file.
fn merge_tree(root: &Path, base: &str, head: &str) -> Result<BTreeMap<String, Stages>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["merge-tree", "--write-tree", "-z", "--no-messages"])
        .args([base, head])
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    match out.status.code() {
        Some(0) => Ok(BTreeMap::new()),
        Some(1) => {
            let text = String::from_utf8(out.stdout).context("git printed non-UTF-8 output")?;
            parse_merge_tree(&text)
        }
        _ => bail!(
            "git merge-tree failed (it needs git 2.38 or later): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

/// Parse `<tree>NUL`, then `<mode> <object> <stage>TAB<path>NUL` entries.
///
/// Text cut anywhere but at the end of an entry is an error. A cut exactly
/// there can't be seen here: with `-z --no-messages` git prints nothing after
/// the last entry, so what is left is well-formed. [`merge_tree`] covers it by
/// trusting only exit codes 0 and 1, which a killed git doesn't return.
fn parse_merge_tree(text: &str) -> Result<BTreeMap<String, Stages>> {
    // Every entry ends in NUL: without it, the last path may be cut short.
    if !text.ends_with('\0') {
        bail!("`git merge-tree` output is truncated");
    }
    let mut found: BTreeMap<String, Stages> = BTreeMap::new();
    for entry in text.split('\0').skip(1).filter(|e| !e.is_empty()) {
        let parsed = entry.split_once('\t').and_then(|(meta, path)| {
            let mut meta = meta.split(' ');
            let mode = meta.next()?;
            let stage: usize = meta.nth(1)?.parse().ok()?;
            Some((mode, stage.checked_sub(1).filter(|s| *s < 3)?, path))
        });
        let Some((mode, stage, path)) = parsed else {
            bail!("unexpected `git merge-tree` entry: {entry}");
        };
        let stages = found.entry(path.to_string()).or_default();
        if let Some(slot) = stages.0.get_mut(stage) {
            *slot = Some(mode.to_string());
        }
    }
    if found.is_empty() {
        bail!("git merge-tree reports a conflict but names no file");
    }
    Ok(found)
}

/// Live claims of other agents that clash with editing what the change touches.
fn held_claims(
    root: &Path,
    touches: Vec<Touch>,
    agent: Option<String>,
) -> Result<BTreeSet<HeldClaim>> {
    let agent = crate::claim_board::agent_id(agent)
        .context("cannot determine the agent id; pass `agent`")?;
    let dir = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let board = Board::for_git_dir(Path::new(dir.trim_end_matches(['\r', '\n'])));
    let now = claims::now_secs();
    let mut held = BTreeSet::new();
    for t in touches {
        let target = Target {
            path: t.path,
            symbol: t.entity,
        };
        for c in board.clashes(&agent, &target, Intent::Replace, now)? {
            held.insert(HeldClaim {
                target: c.target().to_string(),
                agent: c.agent,
                branch: c.branch,
            });
        }
    }
    Ok(held)
}

/// Evaluate the base commit's policy on the change, as an agent merging it.
fn policy_facts(
    root: &Path,
    base: &str,
    head: &str,
    touches: &std::result::Result<Vec<Touch>, String>,
    required: bool,
) -> Result<PolicyFacts> {
    let Some(text) = read_at(root, base, POLICY_PATH)? else {
        if required {
            bail!("the pipeline requires it, but {POLICY_PATH} is not on the base commit");
        }
        return Ok(PolicyFacts::default());
    };
    let policy = Policy::from_json(&text)
        .with_context(|| format!("invalid {POLICY_PATH} on the base commit"))?;
    let mut changes = branch_changes(root, base, head)?;
    // `branch_changes` leaves submodules out; the touches have them.
    let touches = touches.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
    let known: BTreeSet<String> = changes.iter().map(|c| c.path.clone()).collect();
    let missed: BTreeSet<&str> = touches
        .iter()
        .map(|t| t.path.as_str())
        .filter(|p| !known.contains(*p))
        .collect();
    changes.extend(missed.into_iter().map(Change::path));
    let decision = policy.evaluate(&PolicyRequest {
        actor: ActorKind::Agent,
        action: Action::Merge,
        changes: &changes,
    });
    Ok(PolicyFacts {
        error: None,
        hits: decision
            .violations
            .into_iter()
            .map(|v| PolicyHit {
                review: v.effect == Effect::Review,
                target: match &v.entity {
                    Some(e) => format!("{}::{e}", v.path),
                    None => v.path,
                },
                rule: v.rule,
                message: v.message,
            })
            .collect(),
    })
}

// -------------------------------------------------------------------- tests

/// Select the tests the change affects and, with `run`, run them on the head
/// commit: here when `in_place`, else in a temporary worktree.
fn test_facts(root: &Path, base: &str, head: &str, in_place: bool, run: bool) -> Result<TestFacts> {
    let fork = git(root, &["merge-base", base, head])
        .context("the change and the base have no common history")?;
    let temporary = if in_place {
        None
    } else {
        Some(Worktree::at(root, head)?)
    };
    let dir = temporary.as_ref().map_or(root, |w| w.dir.as_path());
    let plan = verify_cmd::plan(dir, fork.trim())?;
    let runs = if run {
        verify_cmd::commands(dir, &plan)
            .iter()
            .map(|c| run_command(dir, c))
            .collect()
    } else {
        Vec::new()
    };
    Ok(TestFacts {
        error: None,
        mode: plan.mode,
        mode_reason: plan.reason,
        selected: plan.tests.into_iter().map(|t| t.path).collect(),
        total: plan.total_tests,
        skipped: (!run).then(|| "run_tests is false".to_string()),
        temporary: temporary.is_some(),
        runs,
    })
}

fn run_command(dir: &Path, cmd: &RunCmd) -> TestRun {
    let mut child = Command::new(&cmd.program);
    child
        .args(&cmd.args)
        .current_dir(dir.join(&cmd.dir))
        .stdin(Stdio::null());
    // They would point a test's own git calls at this repository.
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        child.env_remove(var);
    }
    let (result, output) = match child.output() {
        Err(e) => (
            RunResult::Unknown(format!(
                "starting {} failed (is it installed?): {e}",
                cmd.program
            )),
            String::new(),
        ),
        Ok(o) if o.status.success() => (RunResult::Passed, String::new()),
        Ok(o) => {
            let result = match o.status.code() {
                Some(_) => RunResult::Failed,
                None => RunResult::Unknown(format!("it was killed ({})", o.status)),
            };
            (result, tail(&o.stdout, &o.stderr))
        }
    };
    TestRun {
        command: std::iter::once(&cmd.program)
            .chain(&cmd.args)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        result,
        output,
    }
}

/// The last [`OUTPUT_TAIL`] bytes of a runner's stdout then stderr, cut on a
/// character boundary.
fn tail(stdout: &[u8], stderr: &[u8]) -> String {
    let mut all = String::from_utf8_lossy(stdout).into_owned();
    all.push_str(&String::from_utf8_lossy(stderr));
    let all = all.trim_end();
    if all.len() <= OUTPUT_TAIL {
        return all.to_string();
    }
    let from = all.len() - OUTPUT_TAIL;
    let start = (from..all.len()).find(|i| all.is_char_boundary(*i));
    format!("...{}", start.and_then(|s| all.get(s..)).unwrap_or(""))
}

/// A temporary detached worktree of a commit, removed on drop.
struct Worktree {
    root: PathBuf,
    dir: PathBuf,
}

impl Worktree {
    fn at(root: &Path, head: &str) -> Result<Worktree> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "yonk-land-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            head.get(..12).unwrap_or(head)
        ));
        if dir.exists() {
            bail!("{} is in the way; remove it", dir.display());
        }
        // Guarded before it exists, so a checkout that fails halfway goes too.
        let tree = Worktree {
            root: root.to_path_buf(),
            dir,
        };
        let path = tree.dir.to_string_lossy();
        git(
            root,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "add",
                "--quiet",
                "--detach",
                &path,
                head,
            ],
        )?;
        Ok(tree)
    }
}

impl Drop for Worktree {
    fn drop(&mut self) {
        let path = self.dir.to_string_lossy();
        let remove = || git(&self.root, &["worktree", "remove", "--force", &path]);
        if remove().is_err() {
            // Not `worktree prune`: it would also drop the user's own
            // worktrees whose directory is only away for now.
            let _ = std::fs::remove_dir_all(&self.dir);
            let _ = remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    // ------------------------------------------------- fixture states

    fn finding(kind: FindingKind) -> FindingFact {
        FindingFact {
            path: Some("app.py".into()),
            line: Some(5),
            kind,
            symbol: "foo".into(),
            message: "`foo` is used but main renamed it".into(),
        }
    }

    fn held() -> HeldClaim {
        HeldClaim {
            target: "src/a.ts::login".into(),
            agent: "agent-b".into(),
            branch: "agent/b".into(),
        }
    }

    fn hit(review: bool) -> PolicyHit {
        PolicyHit {
            rule: "no-agent-payments".into(),
            review,
            target: "payments/pay.ts".into(),
            message: Some("agents can't merge into payments/".into()),
        }
    }

    fn ran(result: RunResult) -> TestRun {
        TestRun {
            command: "pytest tests/test_app.py".into(),
            result,
            output: String::new(),
        }
    }

    fn step(kind: StepKind, required: bool) -> StepNotRun {
        StepNotRun {
            name: "lint".into(),
            kind,
            required,
        }
    }

    /// A clean change whose one affected test file passed, under the default
    /// gates.
    fn base_facts() -> Facts {
        Facts {
            base: "main".into(),
            base_commit: "b".repeat(40),
            head_commit: "h".repeat(40),
            dirty: false,
            gates: Gates::default(),
            merge: MergeFacts::default(),
            claims: ClaimFacts::default(),
            policy: PolicyFacts::default(),
            tests: TestFacts {
                error: None,
                mode: Mode::Selected,
                mode_reason: None,
                selected: vec!["tests/test_app.py".into()],
                total: 4,
                skipped: None,
                temporary: false,
                runs: vec![ran(RunResult::Passed)],
            },
        }
    }

    type Fixture = (&'static str, fn(&mut Facts), Verdict, Category);

    /// One row per rule. The category is that of the heaviest reason.
    const FIXTURES: &[Fixture] = &[
        ("tests pass", |_| {}, Verdict::Ready, Category::Tests),
        (
            "no affected tests",
            |f| {
                f.tests.mode = Mode::None;
                f.tests.selected.clear();
                f.tests.runs.clear();
            },
            Verdict::Ready,
            Category::Tests,
        ),
        (
            "no affected tests, and not asked to run any",
            |f| {
                f.tests.mode = Mode::None;
                f.tests.selected.clear();
                f.tests.runs.clear();
                f.tests.skipped = Some("run_tests is false".into());
            },
            Verdict::Ready,
            Category::Tests,
        ),
        (
            "Yonk merges what git can't",
            |f| f.merge.needs_driver.push("a.py".into()),
            Verdict::Ready,
            Category::Conflict,
        ),
        (
            "optional step not run",
            |f| f.gates.not_run.push(step(StepKind::Run, false)),
            Verdict::Ready,
            Category::Tests,
        ),
        (
            "both-edited finding",
            |f| f.merge.findings.push(finding(FindingKind::BothEdited)),
            Verdict::ReadyWithWarnings,
            Category::Finding,
        ),
        (
            "both-edited finding, check strict",
            |f| {
                f.merge.findings.push(finding(FindingKind::BothEdited));
                f.gates.check_strict = true;
            },
            Verdict::Blocked,
            Category::Finding,
        ),
        (
            "finding, check optional",
            |f| {
                f.merge.findings.push(finding(FindingKind::BrokenReference));
                f.gates.check_optional = true;
            },
            Verdict::ReadyWithWarnings,
            Category::Finding,
        ),
        (
            "claim held, claims advisory",
            |f| {
                f.claims.held.insert(held());
                f.gates.claims_block = false;
            },
            Verdict::ReadyWithWarnings,
            Category::Claim,
        ),
        (
            "policy hit, policy optional",
            |f| {
                f.policy.hits.push(hit(false));
                f.gates.policy_required = Some(false);
            },
            Verdict::ReadyWithWarnings,
            Category::Policy,
        ),
        (
            "full run wanted, but there are no tests",
            |f| {
                f.tests.mode = Mode::Full;
                f.tests.selected.clear();
                f.tests.runs.clear();
            },
            Verdict::ReadyWithWarnings,
            Category::Tests,
        ),
        (
            "uncommitted work",
            |f| f.dirty = true,
            Verdict::ReadyWithWarnings,
            Category::Worktree,
        ),
        (
            "merge conflict",
            |f| {
                f.merge.conflicts.insert("notes.txt".into());
            },
            Verdict::Blocked,
            Category::Conflict,
        ),
        (
            "broken reference",
            |f| f.merge.findings.push(finding(FindingKind::BrokenReference)),
            Verdict::Blocked,
            Category::Finding,
        ),
        (
            "claim held",
            |f| {
                f.claims.held.insert(held());
            },
            Verdict::Blocked,
            Category::Claim,
        ),
        (
            "policy deny, no policy step",
            |f| f.policy.hits.push(hit(false)),
            Verdict::Blocked,
            Category::Policy,
        ),
        (
            "policy review, policy required",
            |f| {
                f.policy.hits.push(hit(true));
                f.gates.policy_required = Some(true);
            },
            Verdict::Blocked,
            Category::Policy,
        ),
        (
            "a test fails",
            |f| f.tests.runs.push(ran(RunResult::Failed)),
            Verdict::Blocked,
            Category::Tests,
        ),
        (
            "a blocker outweighs an unknown",
            |f| {
                f.tests = TestFacts::failed("x".into());
                f.merge.conflicts.insert("notes.txt".into());
            },
            Verdict::Blocked,
            Category::Conflict,
        ),
        (
            "merge could not be evaluated",
            |f| f.merge.errors.push("bad object".into()),
            Verdict::Unknown,
            Category::Conflict,
        ),
        (
            "claim board unreadable",
            |f| f.claims.error = Some("corrupt board".into()),
            Verdict::Unknown,
            Category::Claim,
        ),
        (
            "policy unreadable, even if optional",
            |f| {
                f.policy.error = Some("invalid".into());
                f.gates.policy_required = Some(false);
            },
            Verdict::Unknown,
            Category::Policy,
        ),
        (
            "test selection failed",
            |f| f.tests = TestFacts::failed("no merge base".into()),
            Verdict::Unknown,
            Category::Tests,
        ),
        (
            "affected tests not run",
            |f| {
                f.tests.runs.clear();
                f.tests.skipped = Some("run_tests is false".into());
            },
            Verdict::Unknown,
            Category::Tests,
        ),
        (
            "affected tests without a runner",
            |f| f.tests.runs.clear(),
            Verdict::Unknown,
            Category::Tests,
        ),
        (
            "a runner did not start",
            |f| {
                let why = "starting pytest failed".to_string();
                f.tests.runs.push(ran(RunResult::Unknown(why)));
            },
            Verdict::Unknown,
            Category::Tests,
        ),
        (
            "a failed run counts with nothing selected",
            |f| {
                f.tests.mode = Mode::None;
                f.tests.selected.clear();
                f.tests.runs = vec![ran(RunResult::Failed)];
            },
            Verdict::Blocked,
            Category::Tests,
        ),
        (
            "a failed run outweighs a failed selection",
            |f| {
                f.tests = TestFacts::failed("no merge base".into());
                f.tests.runs.push(ran(RunResult::Failed));
            },
            Verdict::Blocked,
            Category::Tests,
        ),
        (
            "gates unreadable",
            |f| f.gates.error = Some("line 1: missing main".into()),
            Verdict::Unknown,
            Category::Pipeline,
        ),
        (
            "required run step",
            |f| f.gates.not_run.push(step(StepKind::Run, true)),
            Verdict::Unknown,
            Category::Pipeline,
        ),
        (
            "required env step",
            |f| f.gates.not_run.push(step(StepKind::Env, true)),
            Verdict::Unknown,
            Category::Pipeline,
        ),
    ];

    #[test]
    fn every_verdict_kind_from_fixture_states() {
        let mut seen = Vec::new();
        for (name, change, want, category) in FIXTURES {
            let mut facts = base_facts();
            change(&mut facts);
            let d = decide(&facts);
            assert_eq!(d.verdict, *want, "{name}: {d:#?}");
            assert_eq!(d.reasons[0].category, *category, "{name}: {d:#?}");
            assert!(d.summary.starts_with(want.as_str()), "{name}: {d:#?}");
            let sorted = d.reasons.windows(2).all(|w| w[0].severity >= w[1].severity);
            assert!(sorted, "{name}: {d:#?}");
            let doc = report(&facts, &d);
            assert_eq!(doc["verdict"], json!(want.as_str()), "{name}");
            let can_land = matches!(want, Verdict::Ready | Verdict::ReadyWithWarnings);
            assert_eq!(doc["can_land"], json!(can_land), "{name}");
            seen.push(*want);
        }
        for v in [
            Verdict::Ready,
            Verdict::ReadyWithWarnings,
            Verdict::Blocked,
            Verdict::Unknown,
        ] {
            assert!(seen.contains(&v), "no fixture for {v:?}");
        }
    }

    #[test]
    fn summary_names_the_blockers_and_counts_the_rest() {
        let mut facts = base_facts();
        let ready = decide(&facts).summary;
        assert_eq!(ready, "ready: nothing blocks landing");
        for i in 0..5 {
            facts.merge.conflicts.insert(format!("f{i}.txt"));
        }
        let s = decide(&facts).summary;
        assert!(s.starts_with("blocked: f0.txt conflicts"), "{s}");
        assert!(s.ends_with("(+2 more)"), "{s}");
    }

    #[test]
    fn gates_follow_the_pipeline() {
        let gates = |steps: &str, compose| {
            let text = format!("main = \"main\"\n{steps}");
            Gates::from_config(&Config::parse(&text).unwrap(), compose)
        };
        let g = gates("[[step]]\nkind = \"queue\"\n", true);
        assert!(!g.claims_block && !g.check_optional && g.not_run.is_empty());
        assert_eq!(g.policy_required, None);

        let g = gates(
            "[[step]]\nkind = \"claim\"\n[[step]]\nkind = \"check\"\nrequired = false\n\
             [[step]]\nkind = \"policy\"\nrequired = false\n[[step]]\nkind = \"env\"\n",
            false,
        );
        assert!(g.claims_block && g.check_optional && g.not_run.is_empty());
        assert_eq!(g.policy_required, Some(false));

        // A second, required step of a kind wins; a compose file needs `env`.
        let g = gates(
            "[[step]]\nkind = \"check\"\nrequired = false\n[[step]]\nkind = \"check\"\n\
             [[step]]\nkind = \"env\"\n",
            true,
        );
        assert!(!g.check_optional);
        assert_eq!(g.not_run.len(), 1);
        assert_eq!(g.not_run[0].kind, StepKind::Env);

        // Only a required step's `strict` counts.
        let check = "[[step]]\nkind = \"check\"\n";
        let strict = format!("{check}strict = true\n");
        let optional = format!("{strict}required = false\n");
        for (steps, want) in [
            (strict.clone(), true),
            (check.to_string(), false),
            (optional.clone(), false),
            (format!("{optional}{check}"), false),
            (format!("{check}{strict}"), true),
        ] {
            assert_eq!(gates(&steps, false).check_strict, want, "{steps}");
        }
    }

    #[test]
    fn merge_tree_modes_tell_text_conflicts_from_the_rest() {
        let content_only = |stages: &[(&str, u8)]| {
            let mut text = "tree\0".to_string();
            for (mode, stage) in stages {
                text.push_str(&format!("{mode} abc {stage}\ta b.py\0"));
            }
            parse_merge_tree(&text).unwrap()["a b.py"].content_only()
        };
        for (stages, want) in [
            (&[("100644", 1), ("100644", 2), ("100644", 3)][..], true),
            (&[("100644", 1), ("100755", 2), ("100644", 3)], true),
            (&[("100644", 2), ("100644", 3)], true),
            (&[("100644", 2), ("100755", 3)], false),
            (&[("100644", 1), ("120000", 2), ("100644", 3)], false),
            (&[("100644", 1), ("160000", 2), ("160000", 3)], false),
        ] {
            assert_eq!(content_only(stages), want, "{stages:?}");
        }
        for bad in [
            "tree\0",
            "tree\0nonsense\0",
            "tree\x00100644 abc 9\ta\0",
            // Cut inside the last path: it was read as a conflict on `a`.
            "tree\x00100644 abc 1\ta.ts\x00100644 abc 2\ta",
        ] {
            assert!(parse_merge_tree(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn tail_keeps_the_end_on_a_char_boundary() {
        assert_eq!(tail(b"out\n", b"err\n"), "out\nerr");
        let t = tail(format!("{}x", "é".repeat(OUTPUT_TAIL)).as_bytes(), b"");
        assert!(t.starts_with("...é") && t.ends_with("éx"), "{t}");
        assert!(t.len() <= OUTPUT_TAIL + 3, "{}", t.len());
    }

    #[cfg(unix)]
    #[test]
    fn a_runner_passes_fails_or_gives_no_result() {
        let run = |program: &str, args: &[&str]| {
            let cmd = RunCmd {
                dir: String::new(),
                program: program.into(),
                args: args.iter().map(|a| a.to_string()).collect(),
                tests: Vec::new(),
                exact: true,
                funcs: Vec::new(),
                run_ids: Vec::new(),
            };
            run_command(&std::env::temp_dir(), &cmd)
        };
        assert_eq!(run("true", &[]).result, RunResult::Passed);
        let failed = run("sh", &["-c", "echo why; exit 3"]);
        assert_eq!(failed.result, RunResult::Failed);
        assert_eq!(failed.output, "why");
        for (program, args) in [
            ("yonk-no-such-runner", &[][..]),
            ("sh", &["-c", "kill -9 $$"]),
        ] {
            let r = run(program, args).result;
            assert!(matches!(r, RunResult::Unknown(_)), "{program}: {r:?}");
        }
    }

    // --------------------------------------------------------- registry

    #[test]
    fn the_server_calls_the_tool() {
        let tools = crate::mcp::registry();
        let t = tools.iter().find(|t| t.name == "can_i_land").unwrap();
        for bad in [
            json!({"head": 1}),
            json!({"base": {}}),
            json!({"run_tests": "yes"}),
            json!({"agent": []}),
            json!([1]),
            json!({"head": "no-such-rev"}),
            json!({"base": "no-such-rev"}),
            json!({"base": "--all"}),
        ] {
            assert!((t.handler)(&bad).is_err(), "{bad}");
        }
        let r = Request::from_args(&json!({"head": "pr", "base": " "})).unwrap();
        let want = Request {
            head: "pr".into(),
            ..Request::default()
        };
        assert_eq!(r, want);
        assert_eq!(Request::from_args(&Value::Null), Ok(Request::default()));
    }

    // ---------------------------------------------------- fixture repos

    struct Repo(TempDir);

    impl Repo {
        /// A repository with `files` on main, and `pr` checked out off it.
        fn new(files: &[(&str, &str)]) -> Repo {
            let r = Repo(TempDir::new("mcp-ci"));
            r.git(&["init", "-q", "-b", "main"]);
            r.commit(files);
            r.git(&["checkout", "-q", "-b", "pr"]);
            r
        }

        /// `pr` commits `pr` and main then commits `main`; main is checked out.
        fn forked(files: &[(&str, &str)], pr: &[(&str, &str)], main: &[(&str, &str)]) -> Repo {
            let r = Repo::new(files);
            r.commit(pr);
            r.git(&["checkout", "-q", "main"]);
            r.commit(main);
            r
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(self.0.path())
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "git {args:?}: {err}");
            String::from_utf8(out.stdout).unwrap()
        }

        fn write(&self, path: &str, text: impl AsRef<[u8]>) {
            let full = self.0.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }

        fn commit(&self, files: &[(&str, &str)]) {
            for (path, text) in files {
                self.write(path, text);
            }
            self.commit_all();
        }

        fn commit_all(&self) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--allow-empty", "-m", "c"]);
        }

        /// Ask about `pr`, listing the tests only.
        fn ask(&self) -> (Facts, Decision) {
            self.ask_with(&Request {
                head: "pr".into(),
                run_tests: false,
                agent: Some("me".into()),
                ..Request::default()
            })
        }

        fn ask_with(&self, req: &Request) -> (Facts, Decision) {
            let facts = gather(self.0.path(), req).unwrap();
            let d = decide(&facts);
            // Whatever the verdict, nothing is left behind.
            assert_eq!(self.git(&["worktree", "list"]).lines().count(), 1);
            (facts, d)
        }
    }

    /// The verdict and the category of its heaviest reason.
    fn top(d: &Decision) -> (Verdict, Category) {
        (d.verdict, d.reasons[0].category)
    }

    const NOTES: &[(&str, &str)] = &[("notes.md", "a\n")];
    const UTIL: &str = "def foo():\n    return 1\n";

    #[test]
    fn repo_docs_change_is_ready() {
        let r = Repo::forked(NOTES, &[("docs/new.md", "x\n")], &[("other.md", "y\n")]);
        let (facts, d) = r.ask();
        assert_eq!(d.verdict, Verdict::Ready, "{d:#?}");
        assert!(facts.tests.temporary && !facts.dirty);
        assert_eq!(r.git(&["status", "--porcelain"]), "");

        // Checked out: judged in place, unless there is uncommitted work.
        r.git(&["checkout", "-q", "pr"]);
        let head = Request::default();
        let (facts, d) = r.ask_with(&head);
        assert_eq!(d.verdict, Verdict::Ready, "{d:#?}");
        assert!(!facts.tests.temporary);
        r.write("notes.md", "edited\n");
        let (facts, d) = r.ask_with(&head);
        assert_eq!(top(&d), (Verdict::ReadyWithWarnings, Category::Worktree));
        assert!(facts.tests.temporary);
    }

    #[test]
    fn repo_affected_tests_run_on_head() {
        let lib = "pub fn one() -> i32 {\n    1\n}\n";
        let r = Repo::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"landfix\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
            ),
            (".gitignore", "target\nCargo.lock\n"),
            ("src/lib.rs", lib),
            (
                "tests/one.rs",
                "#[test]\nfn one() {\n    assert_eq!(landfix::one(), 1);\n}\n",
            ),
        ]);
        r.commit(&[("src/lib.rs", "pub fn one() -> i32 {\n    2 - 1\n}\n")]);
        let run = |r: &Repo| {
            r.ask_with(&Request {
                head: "pr".into(),
                agent: Some("me".into()),
                ..Request::default()
            })
        };
        let (facts, d) = run(&r);
        assert_eq!(d.verdict, Verdict::Ready, "{d:#?}\n{:#?}", facts.tests);
        assert!(!facts.tests.runs.is_empty());
        // The same change, not run: that is no pass.
        assert_eq!(top(&r.ask().1), (Verdict::Unknown, Category::Tests));

        r.commit(&[("src/lib.rs", "pub fn one() -> i32 {\n    2\n}\n")]);
        let (facts, d) = run(&r);
        assert_eq!(top(&d), (Verdict::Blocked, Category::Tests), "{d:#?}");
        let failed = |t: &TestRun| t.result == RunResult::Failed && !t.output.is_empty();
        assert!(facts.tests.runs.iter().any(failed), "{:#?}", facts.tests);
    }

    #[test]
    fn repo_conflicts_block() {
        let r = Repo::forked(NOTES, &[("notes.md", "b\n")], &[("notes.md", "c\n")]);
        let (facts, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Blocked, Category::Conflict), "{d:#?}");
        assert!(facts.merge.conflicts.contains("notes.md"));
        assert!(facts.merge.errors.is_empty(), "{facts:#?}");

        // A binary both sides changed: `yonk check` alone skips it.
        let r = Repo::new(NOTES);
        r.write("logo.png", b"\xff\x00pr");
        r.commit_all();
        r.git(&["checkout", "-q", "main"]);
        r.write("logo.png", b"\xff\x00main");
        r.commit_all();
        let (facts, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Blocked, Category::Conflict), "{d:#?}");
        assert!(facts.merge.conflicts.contains("logo.png"));
    }

    #[test]
    fn repo_submodule_against_a_directory_blocks() {
        // A submodule where the change has a directory.
        let r = Repo::forked(NOTES, &[("a/b", "x\n")], &[]);
        let id = r.git(&["rev-parse", "HEAD"]);
        let link = format!("160000,{},a", id.trim());
        r.git(&["update-index", "--add", "--cacheinfo", &link]);
        std::fs::create_dir(r.0.join("a")).unwrap();
        r.git(&["commit", "-q", "-m", "submodule"]);
        let (facts, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Blocked, Category::Conflict), "{d:#?}");
        assert!(facts.merge.conflicts.contains("a"), "{facts:#?}");
    }

    #[test]
    fn repo_file_against_a_directory_blocks() {
        // Either side may have the file; git moves it to `a~<commit>`.
        let (file, dir) = (&[("a", "y\n")], &[("a/b", "x\n")]);
        for (pr, main) in [(dir, file), (file, dir)] {
            let (facts, d) = Repo::forked(NOTES, pr, main).ask();
            assert_eq!(top(&d), (Verdict::Blocked, Category::Conflict), "{d:#?}");
            assert!(facts.merge.conflicts.contains("a"), "{facts:#?}");
            let aside = facts.merge.errors.iter().any(|e| e.contains("a~"));
            assert!(!aside, "{facts:#?}");
        }
    }

    #[test]
    fn moved_aside_finds_the_path_before_git_moved_it() {
        for (path, revs, want) in [
            ("a~main", ["main", "pr"], Some("a")),
            ("d/a~pr", ["main", "pr"], Some("d/a")),
            ("a~main_0", ["main", "pr"], Some("a")),
            ("a~feat_x", ["main", "feat/x"], Some("a")),
            ("a~v_1", ["main", "v_1"], Some("a")),
            ("a~v_1_2", ["main", "v_1"], Some("a")),
            ("a~b", ["main", "pr"], None),
            ("a~main_", ["main", "pr"], None),
            ("a~main_x", ["main", "pr"], None),
            ("a", ["main", "pr"], None),
        ] {
            assert_eq!(moved_aside(path, revs), want, "{path} {revs:?}");
        }
    }

    #[test]
    fn repo_mode_clash_on_a_new_file_blocks() {
        // The same new file, executable on one side only.
        let r = Repo::new(NOTES);
        r.write("tool.md", "x\n");
        r.git(&["add", "-A"]);
        r.git(&["update-index", "--chmod=+x", "tool.md"]);
        r.git(&["commit", "-q", "-m", "c"]);
        r.git(&["checkout", "-q", "-f", "main"]);
        r.commit(&[("tool.md", "x\n")]);
        let (facts, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Blocked, Category::Conflict), "{d:#?}");
        assert!(facts.merge.conflicts.contains("tool.md"), "{facts:#?}");
    }

    #[test]
    fn repo_clean_merge_across_a_rename_is_unknown_not_blocked() {
        let text: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let r = Repo::new(&[("old.md", &text)]);
        r.git(&["mv", "old.md", "new.md"]);
        r.commit_all();
        r.git(&["checkout", "-q", "main"]);
        r.commit(&[("old.md", &text.replace("line 3\n", "line three\n"))]);
        let (facts, d) = r.ask();
        assert!(facts.merge.conflicts.is_empty(), "{facts:#?}");
        assert_eq!(top(&d), (Verdict::Unknown, Category::Conflict), "{d:#?}");
        assert!(d.summary.contains("new.md (renamed from old.md)"), "{d:#?}");
    }

    #[test]
    fn repo_broken_reference_blocks_unless_check_is_optional() {
        let app = "from util import *\n\n\ndef main():\n    return 0\n";
        let r = Repo::forked(
            &[("util.py", UTIL), ("app.py", app)],
            &[("app.py", &app.replace("return 0", "return foo()"))],
            &[("util.py", "def bar():\n    return 1\n")],
        );
        let (facts, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Blocked, Category::Finding), "{d:#?}");
        assert_eq!(facts.merge.findings[0].symbol, "foo");

        let ci = "main = \"main\"\n[[step]]\nkind = \"check\"\nrequired = false\n";
        r.commit(&[(CONFIG_PATH, ci)]);
        let (facts, d) = r.ask();
        assert_eq!(facts.gates.source, CONFIG_PATH);
        let warn = |x: &Reason| x.category == Category::Finding && x.severity == Severity::Warn;
        assert!(d.reasons.iter().any(warn), "{d:#?}");
    }

    /// At least `bytes` of comments, in a few very long lines: finding what a
    /// change touches is slow on a big file of many lines.
    fn padding(tag: &str, bytes: usize) -> String {
        let fill = "x".repeat(100_000);
        (0..=bytes / 100_000)
            .map(|i| format!("# {tag}{i} {fill}\n"))
            .collect()
    }

    /// `pr` renames `foo` in `util.py`, main adds a use of it in `app.py`.
    /// `util` makes the bytes of `util.py` from its code.
    fn renamed_under_a_new_use(util: impl Fn(&str) -> Vec<u8>) -> (Facts, Decision) {
        let r = Repo::new(NOTES);
        r.git(&["checkout", "-q", "main"]);
        r.write("util.py", util(UTIL));
        r.commit_all();
        r.git(&["checkout", "-q", "-B", "pr"]);
        r.write("util.py", util(&UTIL.replace("foo", "bar")));
        r.commit_all();
        r.git(&["checkout", "-q", "main"]);
        r.commit(&[("app.py", "from util import foo\n\nprint(foo())\n")]);
        r.ask()
    }

    #[test]
    fn repo_source_the_check_cannot_analyze_is_unknown() {
        // Analyzable: the break is found.
        let (facts, d) = renamed_under_a_new_use(|code| code.into());
        assert_eq!(top(&d), (Verdict::Blocked, Category::Finding), "{d:#?}");
        assert!(facts.merge.errors.is_empty(), "{facts:#?}");

        let latin1 = |code: &str| {
            let mut bytes = b"# -*- coding: latin-1 -*-\n# caf\xe9\n".to_vec();
            bytes.extend_from_slice(code.as_bytes());
            bytes
        };
        let oversized = |code: &str| format!("{code}{}", padding("p", MAX_FILE_BYTES)).into_bytes();
        let unparsable = |code: &str| format!("{code}\n\ndef broken(:\n").into_bytes();
        for (why, (facts, d)) in [
            ("not UTF-8", renamed_under_a_new_use(latin1)),
            ("bytes", renamed_under_a_new_use(oversized)),
            ("syntax error", renamed_under_a_new_use(unparsable)),
        ] {
            assert_eq!(d.verdict, Verdict::Unknown, "{why}: {d:#?}");
            let named = |e: &String| e.starts_with("util.py was not checked") && e.contains(why);
            assert!(facts.merge.errors.iter().any(named), "{why}: {facts:#?}");
        }
    }

    #[test]
    fn repo_unanalyzable_source_on_the_base_side_is_unknown() {
        let r = Repo::forked(NOTES, &[("notes.md", "b\n")], &[]);
        r.write("app.py", b"# caf\xe9\n");
        r.commit_all();
        let (facts, d) = r.ask();
        assert_eq!(d.verdict, Verdict::Unknown, "{d:#?}");
        assert_eq!(facts.merge.errors.len(), 1, "{facts:#?}");
    }

    #[test]
    fn repo_binary_that_is_not_source_does_not_count_as_unchecked() {
        let r = Repo::new(NOTES);
        r.write("logo.png", b"\xff\x00pr");
        r.commit_all();
        let (facts, d) = r.ask();
        assert!(facts.merge.errors.is_empty(), "{facts:#?}");
        // Warned about only because the repository has no tests.
        let want = (Verdict::ReadyWithWarnings, Category::Tests);
        assert_eq!(top(&d), want, "{d:#?}");
    }

    #[test]
    fn a_merged_text_over_the_limit_is_unanalyzed() {
        // Each side fits; only the merge of both is too big.
        let half = MAX_FILE_BYTES / 2;
        let ours = format!("{}{UTIL}", padding("a", half));
        let theirs = format!("{UTIL}{}", padding("b", half));
        let texts = [Some(UTIL), Some(&*ours), Some(&*theirs)];
        let why = why_unanalyzed(Path::new("util.py"), texts).unwrap();
        assert!(why.starts_with("once merged"), "{why}");
        // Absent versions and a plain edit are fine.
        let added = [Some(""), Some(""), Some(UTIL)];
        assert_eq!(why_unanalyzed(Path::new("util.py"), added), None);
    }

    #[test]
    fn repo_both_edited_blocks_only_when_check_is_strict() {
        let body = "def f(x):\n    a = 1\n    b = 2\n    c = 3\n    d = 4\n    \
                    return a + b + c + d + x\n";
        let r = Repo::forked(
            &[("f.py", body)],
            &[("f.py", &body.replace("d = 4", "d = 40"))],
            &[("f.py", &body.replace("a = 1", "a = 10"))],
        );
        let (facts, d) = r.ask();
        let want = (Verdict::ReadyWithWarnings, Category::Finding);
        assert_eq!(top(&d), want, "{d:#?}");
        assert_eq!(facts.merge.findings[0].kind, FindingKind::BothEdited);

        let ci = "main = \"main\"\n[[step]]\nkind = \"check\"\nstrict = true\n";
        r.commit(&[(CONFIG_PATH, ci)]);
        let (_, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Blocked, Category::Finding), "{d:#?}");
    }

    #[test]
    fn repo_another_agents_claim_blocks_but_yours_does_not() {
        let r = Repo::forked(NOTES, &[("notes.md", "b\n")], &[]);
        let board = Board::for_git_dir(&r.0.join(".git"));
        let now = claims::now_secs();
        let notes = [Target::parse("notes.md").unwrap()];
        board.claim("me", "pr", &notes, 3600, false, now).unwrap();
        let (_, d) = r.ask();
        assert_eq!(d.verdict, Verdict::Ready, "{d:#?}");

        board.release("me", &notes, now).unwrap();
        board.claim("them", "b", &notes, 3600, false, now).unwrap();
        let (facts, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Blocked, Category::Claim), "{d:#?}");
        assert_eq!(facts.claims.held.len(), 1);
    }

    #[test]
    fn repo_policy_comes_from_the_base() {
        let rules = r#"{"rules": [{"name": "frozen", "effect": "deny", "actors": ["agent"],
            "paths": ["notes.md"], "message": "notes are frozen"}]}"#;
        // The change also empties the policy: the base's still judges it.
        let r = Repo::forked(
            &[("notes.md", "a\n"), (POLICY_PATH, rules)],
            &[("notes.md", "b\n"), (POLICY_PATH, "{\"rules\": []}")],
            &[],
        );
        let (_, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Blocked, Category::Policy), "{d:#?}");
        assert!(d.summary.contains("notes are frozen"), "{d:#?}");

        // Invalid on the base, or required but missing there.
        let ci = "main = \"main\"\n[[step]]\nkind = \"policy\"\n";
        for main in [(POLICY_PATH, "{"), (CONFIG_PATH, ci)] {
            let r = Repo::forked(NOTES, &[("notes.md", "b\n")], &[main]);
            let (_, d) = r.ask();
            assert_eq!(top(&d), (Verdict::Unknown, Category::Policy), "{d:#?}");
        }
    }

    #[test]
    fn repo_pipeline_comes_from_the_base() {
        let lint = "main = \"main\"\n[[step]]\nkind = \"run\"\ncommand = \"make lint\"\n";
        let none = "main = \"main\"\n[[step]]\nkind = \"check\"\n";
        let main_req = Request {
            agent: Some("me".into()),
            run_tests: false,
            ..Request::default()
        };
        // Head drops the required step; the base's pipeline still has it.
        let r = Repo::new(&[("notes.md", "a\n"), (CONFIG_PATH, lint)]);
        r.commit(&[(CONFIG_PATH, none)]);
        let (_, d) = r.ask_with(&main_req);
        let step = |x: &Reason| x.category == Category::Pipeline && x.message.contains("ci run");
        assert!(d.reasons.iter().any(step), "{d:#?}");
        assert_eq!(d.verdict, Verdict::Unknown, "{d:#?}");

        // Head points the default base at another branch.
        r.git(&["branch", "elsewhere", "main"]);
        r.commit(&[(CONFIG_PATH, &none.replace("\"main\"", "\"elsewhere\""))]);
        let (facts, d) = r.ask_with(&main_req);
        assert_eq!(facts.base, "elsewhere");
        assert!(facts.gates.error.is_some(), "{facts:#?}");
        assert_eq!(d.verdict, Verdict::Unknown, "{d:#?}");

        // A pipeline on the base that doesn't parse.
        let r = Repo::forked(NOTES, &[("notes.md", "b\n")], &[(CONFIG_PATH, "nonsense")]);
        let (_, d) = r.ask();
        assert_eq!(top(&d), (Verdict::Unknown, Category::Pipeline), "{d:#?}");
    }

    #[test]
    fn repo_required_env_step_needs_a_compose_file() {
        let env = "main = \"main\"\n[[step]]\nkind = \"env\"\n";
        let base = [("notes.md", "a\n"), (CONFIG_PATH, env)];
        let r = Repo::forked(&base, &[("notes.md", "b\n")], &[]);
        assert_eq!(r.ask().1.verdict, Verdict::Ready);
        let r = Repo::forked(&base, &[("compose.yaml", "services: {}\n")], &[]);
        let not_run = r.ask().0.gates.not_run;
        assert_eq!(not_run.len(), 1, "{not_run:#?}");
    }

    #[test]
    fn repo_unrelated_histories_are_unknown() {
        let r = Repo::new(NOTES);
        r.git(&["checkout", "-q", "--orphan", "island"]);
        r.commit(&[("notes.md", "b\n")]);
        let (facts, d) = r.ask_with(&Request {
            head: "island".into(),
            agent: Some("me".into()),
            ..Request::default()
        });
        assert_eq!(d.verdict, Verdict::Unknown, "{d:#?}");
        // The reason names the underlying git failure, not just the summary.
        let error = facts.claims.error.expect("claims were not checked");
        assert!(error.contains("no common history"), "{error}");
        assert!(error.contains("merge-base"), "{error}");
    }
}

/// `can_land` never says yes over a blocking fact or a gate that could not be
/// evaluated, checked against a model written from the module's doc comment.
#[cfg(test)]
mod property {
    use std::cell::Cell;

    use proptest::prelude::*;
    use proptest::sample::{select, Index};
    use proptest::test_runner::{RngSeed, TestRunner};

    use super::*;

    type Check = Result<(), TestCaseError>;

    /// 256 cases unless `PROPTEST_CASES` is set, which may also lower it.
    fn config() -> ProptestConfig {
        let env = ProptestConfig::default();
        ProptestConfig {
            cases: if std::env::var_os("PROPTEST_CASES").is_some() {
                env.cases
            } else {
                256
            },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// Runs the property, then checks that each counter reached its minimum.
    /// Minimums are for 256 cases and scale with the case count; a run of
    /// fewer than 128 is too small to judge.
    fn check<S: Strategy>(
        strategy: S,
        reach: &[(&str, &Cell<u32>, u32)],
        test: impl Fn(S::Value) -> Check,
    ) {
        let config = config();
        let cases = config.cases;
        if let Err(e) = TestRunner::new(config).run(&strategy, test) {
            panic!("{e}");
        }
        for (what, seen, min) in reach {
            let seen = seen.get();
            println!("{what}: {seen} in {cases} cases");
            assert!(
                cases < 128 || u64::from(seen) * 256 >= u64::from(*min) * u64::from(cases),
                "{what}: only {seen} in {cases} cases, want {min} per 256"
            );
        }
    }

    fn count(c: &Cell<u32>, hit: bool) {
        c.set(c.get() + u32::from(hit));
    }

    // ---------------------------------------------------------- generator

    /// Every kind: `model` lists them too, and stops compiling on a new one.
    const KINDS: [FindingKind; 7] = [
        FindingKind::BrokenReference,
        FindingKind::DuplicateDefinition,
        FindingKind::BothEdited,
        FindingKind::ArityMismatch,
        FindingKind::MissingField,
        FindingKind::LockfileMismatch,
        FindingKind::PinMismatch,
    ];

    /// A name from a small pool, so that repeats happen. No name contains
    /// another, nor any of the fixed text of a reason.
    fn name(pool: [&'static str; 3]) -> impl Strategy<Value = String> {
        select(pool.to_vec()).prop_map(String::from)
    }

    /// Mostly nothing: with this many sources of trouble, an even chance of
    /// each would block nearly every case.
    fn few<T: std::fmt::Debug + Clone + 'static>(
        item: impl Strategy<Value = T> + 'static,
    ) -> impl Strategy<Value = Vec<T>> {
        prop_oneof![9 => Just(Vec::new()), 1 => prop::collection::vec(item, 1..4)]
    }

    fn rarely(pool: [&'static str; 3]) -> impl Strategy<Value = Option<String>> {
        prop::option::weighted(0.05, name(pool))
    }

    fn gates() -> impl Strategy<Value = Gates> {
        let step = (
            name(["<lint>", "<docs>", "<bench>"]),
            select(vec![StepKind::Run, StepKind::Env]),
            any::<bool>(),
        )
            .prop_map(|(name, kind, required)| StepNotRun {
                name,
                kind,
                required,
            });
        (
            rarely(["<gates-1>", "<gates-2>", "<gates-3>"]),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            select(vec![None, Some(true), Some(false)]),
            few(step),
        )
            .prop_map(
                |(error, claims_block, check_optional, check_strict, policy_required, not_run)| {
                    Gates {
                        source: "generated".into(),
                        error,
                        claims_block,
                        check_optional,
                        check_strict,
                        policy_required,
                        not_run,
                    }
                },
            )
    }

    fn merge() -> impl Strategy<Value = MergeFacts> {
        let finding = (
            prop::option::of(name(["x.py", "y.go", "z.ts"])),
            prop::option::of(1usize..99),
            select(KINDS.to_vec()),
            name(["<finding-1>", "<finding-2>", "<finding-3>"]),
        )
            .prop_map(|(path, line, kind, message)| FindingFact {
                path,
                line,
                kind,
                symbol: "foo".into(),
                message,
            });
        (
            few(name(["<merge-1>", "<merge-2>", "<merge-3>"])),
            few(name(["a.ts", "b.py", "c d.go"])),
            few(name(["e.ts", "f.py", "g.go"])),
            few(finding),
        )
            .prop_map(|(errors, conflicts, needs_driver, findings)| MergeFacts {
                errors,
                conflicts: conflicts.into_iter().collect(),
                needs_driver,
                findings,
            })
    }

    fn claims() -> impl Strategy<Value = ClaimFacts> {
        let held = (
            name(["h.ts::login", "i.py", "j.go::Run"]),
            name(["agent-1", "agent-2", "agent-3"]),
        )
            .prop_map(|(target, agent)| HeldClaim {
                target,
                branch: format!("branch/{agent}"),
                agent,
            });
        (rarely(["<board-1>", "<board-2>", "<board-3>"]), few(held)).prop_map(|(error, held)| {
            ClaimFacts {
                error,
                held: held.into_iter().collect(),
            }
        })
    }

    fn hit() -> impl Strategy<Value = PolicyHit> {
        (
            name(["<rule-1>", "<rule-2>", "<rule-3>"]),
            any::<bool>(),
            name(["k.ts", "l.py::pay", "m.go"]),
            prop::option::of(name(["why", "because", "so"])),
        )
            .prop_map(|(rule, review, target, message)| PolicyHit {
                rule,
                review,
                target,
                message,
            })
    }

    fn policy() -> impl Strategy<Value = PolicyFacts> {
        let error = rarely(["<policy-1>", "<policy-2>", "<policy-3>"]);
        (error, few(hit())).prop_map(|(error, hits)| PolicyFacts { error, hits })
    }

    fn run(result: impl Strategy<Value = RunResult>) -> impl Strategy<Value = TestRun> {
        (name(["<pytest>", "<vitest>", "<gotest>"]), result).prop_map(|(command, result)| TestRun {
            command,
            result,
            output: String::new(),
        })
    }

    /// Every field on its own, so also mixes `gather` does not build today:
    /// runs with nothing selected, or beside a failed selection.
    fn tests() -> impl Strategy<Value = TestFacts> {
        let result = prop_oneof![
            Just(RunResult::Passed),
            Just(RunResult::Failed),
            name(["<killed>", "<missing>", "<signal>"]).prop_map(RunResult::Unknown),
        ];
        let runs = prop_oneof![
            12 => prop::collection::vec(run(Just(RunResult::Passed)), 1..4),
            1 => Just(Vec::new()),
            3 => prop::collection::vec(run(result), 1..4),
        ];
        let test = name(["test_a.py", "b.test.ts", "c_test.go"]);
        (
            rarely(["<select-1>", "<select-2>", "<select-3>"]),
            select(vec![Mode::Selected, Mode::Full, Mode::None]),
            prop::option::of(name(["docs only", "config changed", "lockfile"])),
            prop_oneof![1 => Just(Vec::new()), 3 => prop::collection::vec(test, 1..4)],
            0usize..9,
            rarely(["<skip-1>", "<skip-2>", "<skip-3>"]),
            any::<bool>(),
            runs,
        )
            .prop_map(
                |(error, mode, mode_reason, selected, total, skipped, temporary, runs)| TestFacts {
                    error,
                    mode,
                    mode_reason,
                    selected,
                    total,
                    skipped,
                    temporary,
                    runs,
                },
            )
    }

    fn facts() -> impl Strategy<Value = Facts> {
        let dirty = prop::bool::weighted(0.2);
        (gates(), merge(), claims(), policy(), tests(), dirty).prop_map(
            |(gates, merge, claims, policy, tests, dirty)| Facts {
                base: "main".into(),
                base_commit: "b".repeat(40),
                head_commit: "h".repeat(40),
                dirty,
                gates,
                merge,
                claims,
                policy,
                tests,
            },
        )
    }

    // -------------------------------------------------------------- model

    /// What the module's doc comment says of some facts. Each entry is a
    /// category and a text its reason must contain.
    #[derive(Debug, Default)]
    struct Model {
        blocks: Vec<(&'static str, String)>,
        unknowns: Vec<(&'static str, String)>,
        warns: Vec<(&'static str, String)>,
    }

    impl Model {
        fn verdict(&self) -> Verdict {
            if !self.blocks.is_empty() {
                Verdict::Blocked
            } else if !self.unknowns.is_empty() {
                Verdict::Unknown
            } else if !self.warns.is_empty() {
                Verdict::ReadyWithWarnings
            } else {
                Verdict::Ready
            }
        }
    }

    fn model(facts: &Facts) -> Model {
        let mut m = Model::default();
        let gates = &facts.gates;

        for path in &facts.merge.conflicts {
            m.blocks.push(("conflict", path.clone()));
        }
        for f in &facts.merge.findings {
            let blocks = match f.kind {
                FindingKind::BothEdited => gates.check_strict,
                // No `_`: a new kind must be classified here (and generated).
                FindingKind::BrokenReference
                | FindingKind::DuplicateDefinition
                | FindingKind::ArityMismatch
                | FindingKind::MissingField
                | FindingKind::LockfileMismatch
                | FindingKind::PinMismatch => !gates.check_optional,
            };
            let to = if blocks { &mut m.blocks } else { &mut m.warns };
            to.push(("finding", f.message.clone()));
        }
        for c in &facts.claims.held {
            let to = if gates.claims_block {
                &mut m.blocks
            } else {
                &mut m.warns
            };
            to.push(("claim", format!("{} is claimed by {}", c.target, c.agent)));
        }
        for h in &facts.policy.hits {
            let to = if gates.policy_required == Some(false) {
                &mut m.warns
            } else {
                &mut m.blocks
            };
            let what = if h.review {
                "needs human review"
            } else {
                "is denied"
            };
            to.push((
                "policy",
                format!("{} {what} by rule `{}`", h.target, h.rule),
            ));
        }

        // A check that could not run never reads as a pass, optional or not.
        for e in &facts.merge.errors {
            m.unknowns.push(("conflict", e.clone()));
        }
        for (category, error) in [
            ("claim", &facts.claims.error),
            ("policy", &facts.policy.error),
            ("pipeline", &gates.error),
            ("tests", &facts.tests.error),
        ] {
            m.unknowns.extend(error.clone().map(|e| (category, e)));
        }
        for s in gates.not_run.iter().filter(|s| s.required) {
            m.unknowns.push(("pipeline", s.name.clone()));
        }

        let tests = &facts.tests;
        for r in &tests.runs {
            match &r.result {
                RunResult::Passed => {}
                RunResult::Failed => m.blocks.push(("tests", r.command.clone())),
                RunResult::Unknown(why) => m.unknowns.push(("tests", why.clone())),
            }
        }
        if tests.error.is_none() {
            if tests.selected.is_empty() {
                if tests.mode != Mode::None {
                    m.warns.push(("tests", "no tests".into()));
                }
            } else if let Some(why) = &tests.skipped {
                m.unknowns.push(("tests", why.clone()));
            } else if tests.runs.is_empty() {
                m.unknowns.push(("tests", "no runner".into()));
            }
        }

        if facts.dirty {
            m.warns.push(("worktree", "uncommitted".into()));
        }
        m
    }

    /// Whether `reasons` of `severity` are exactly the `want`ed ones, each
    /// matched to a reason of its own.
    fn explained(d: &Decision, severity: Severity, want: &[(&'static str, String)]) -> bool {
        let mut left: Vec<&Reason> = d
            .reasons
            .iter()
            .filter(|r| r.severity == severity)
            .collect();
        want.iter().all(|(category, needle)| {
            let at = left
                .iter()
                .position(|r| r.category.as_str() == *category && r.message.contains(needle));
            at.map(|i| left.swap_remove(i)).is_some()
        }) && left.is_empty()
    }

    // --------------------------------------------------------- the verdict

    /// The shapes `verdict_matches_the_model` must reach, with their minimum
    /// per 256 cases: about half of what is usual, or a quarter for the rare
    /// ones, whose counts vary more from seed to seed.
    const SHAPES: [(&str, u32); 19] = [
        ("ready", 30),
        ("ready with warnings", 20),
        ("unknown", 25),
        ("blocked", 40),
        ("blocking conflict", 7),
        ("blocking finding", 2),
        ("blocking claim", 3),
        ("blocking policy hit", 4),
        ("failed run", 5),
        ("merge error", 6),
        ("claims error", 2),
        ("policy error", 2),
        ("gates error", 4),
        ("tests error", 2),
        ("required step not run", 4),
        ("run without a result", 6),
        ("skipped with tests selected", 1),
        ("no runs with tests selected", 2),
        ("runs with nothing selected or a failed selection", 28),
    ];

    fn shapes(facts: &Facts, model: &Model) -> [bool; SHAPES.len()] {
        let verdict = model.verdict();
        let blocks = |category| model.blocks.iter().any(|(c, _)| *c == category);
        let tests = &facts.tests;
        let selected = tests.error.is_none() && !tests.selected.is_empty();
        [
            verdict == Verdict::Ready,
            verdict == Verdict::ReadyWithWarnings,
            verdict == Verdict::Unknown,
            verdict == Verdict::Blocked,
            blocks("conflict"),
            blocks("finding"),
            blocks("claim"),
            blocks("policy"),
            blocks("tests"),
            !facts.merge.errors.is_empty(),
            facts.claims.error.is_some(),
            facts.policy.error.is_some(),
            facts.gates.error.is_some(),
            tests.error.is_some(),
            facts.gates.not_run.iter().any(|s| s.required),
            tests
                .runs
                .iter()
                .any(|r| matches!(r.result, RunResult::Unknown(_))),
            selected && tests.skipped.is_some(),
            selected && tests.skipped.is_none() && tests.runs.is_empty(),
            !tests.runs.is_empty() && !selected,
        ]
    }

    #[test]
    fn verdict_matches_the_model() {
        let seen: [Cell<u32>; SHAPES.len()] = Default::default();
        let reach: Vec<_> = SHAPES
            .iter()
            .zip(&seen)
            .map(|((what, min), seen)| (*what, seen, *min))
            .collect();
        check(facts(), &reach, |facts| {
            let model = model(&facts);
            let want = model.verdict();
            let d = decide(&facts);
            prop_assert_eq!(d.verdict, want, "{:#?}\n{:#?}", model, d);
            let can_land = model.blocks.is_empty() && model.unknowns.is_empty();
            prop_assert_eq!(d.verdict.can_land(), can_land);
            let doc = report(&facts, &d);
            prop_assert_eq!(&doc["can_land"], &json!(can_land));
            prop_assert_eq!(&doc["verdict"], &json!(want.as_str()));
            for (seen, hit) in seen.iter().zip(shapes(&facts, &model)) {
                count(seen, hit);
            }
            Ok(())
        });
    }

    #[test]
    fn every_blocking_fact_has_a_reason() {
        let [blocks, unknowns, warns]: [Cell<u32>; 3] = Default::default();
        let reach = [
            ("several blocks", &blocks, 20),
            ("several unknowns", &unknowns, 8),
            ("several warnings", &warns, 8),
        ];
        check(facts(), &reach, |facts| {
            let m = model(&facts);
            let d = decide(&facts);
            for (severity, want, seen) in [
                (Severity::Block, &m.blocks, &blocks),
                (Severity::Unknown, &m.unknowns, &unknowns),
                (Severity::Warn, &m.warns, &warns),
            ] {
                prop_assert!(
                    explained(&d, severity, want),
                    "{severity:?}: {want:#?}\n{d:#?}"
                );
                count(seen, want.len() > 1);
            }
            Ok(())
        });
    }

    /// How strongly a verdict speaks against landing.
    fn rank(v: Verdict) -> usize {
        match v {
            Verdict::Ready => 0,
            Verdict::ReadyWithWarnings => 1,
            Verdict::Unknown => 2,
            Verdict::Blocked => 3,
        }
    }

    #[test]
    fn adding_a_blocker_never_weakens() {
        let [landable, unknown, untested]: [Cell<u32>; 3] = Default::default();
        let reach = [
            ("starts landable", &landable, 50),
            ("starts unknown", &unknown, 35),
            (
                "failed run beside no, failed or skipped tests",
                &untested,
                40,
            ),
        ];
        check((facts(), hit()), &reach, |(facts, hit)| {
            let before = decide(&facts).verdict;
            count(&landable, before.can_land());
            count(&unknown, before == Verdict::Unknown);
            let tests = &facts.tests;
            count(
                &untested,
                tests.error.is_some() || tests.skipped.is_some() || tests.selected.is_empty(),
            );

            let mut conflict = facts.clone();
            conflict.merge.conflicts.insert("new.ts".into());
            let mut failed = facts.clone();
            failed.tests.runs.push(TestRun {
                command: "<new>".into(),
                result: RunResult::Failed,
                output: String::new(),
            });
            let advisory = facts.gates.policy_required == Some(false);
            let mut denied = facts;
            denied.policy.hits.push(hit);

            for (name, facts, blocks) in [
                ("conflict", conflict, true),
                ("failed run", failed, true),
                ("policy hit", denied, !advisory),
            ] {
                let after = decide(&facts).verdict;
                prop_assert!(
                    rank(after) >= rank(before),
                    "{name}: {before:?} to {after:?}"
                );
                prop_assert!(!blocks || after == Verdict::Blocked, "{name}: {after:?}");
            }
            Ok(())
        });
    }

    #[test]
    fn order_does_not_matter() {
        fn turn<T>(v: &mut [T], by: Index, reverse: bool) {
            if !v.is_empty() {
                v.rotate_left(by.index(v.len()));
            }
            if reverse {
                v.reverse();
            }
        }
        fn reasons(d: &Decision) -> Vec<(Severity, &'static str, &str)> {
            let mut out: Vec<_> = d
                .reasons
                .iter()
                .map(|r| (r.severity, r.category.as_str(), r.message.as_str()))
                .collect();
            out.sort_unstable();
            out
        }
        let moved = Cell::new(0);
        check(
            (facts(), any::<Index>(), any::<bool>()),
            &[("reordered", &moved, 60)],
            |(facts, by, reverse)| {
                let mut other = facts.clone();
                turn(&mut other.merge.errors, by, reverse);
                turn(&mut other.merge.needs_driver, by, reverse);
                turn(&mut other.merge.findings, by, reverse);
                turn(&mut other.policy.hits, by, reverse);
                turn(&mut other.tests.selected, by, reverse);
                turn(&mut other.tests.runs, by, reverse);
                turn(&mut other.gates.not_run, by, reverse);
                count(&moved, other != facts);
                // Not the summary: it names the first reasons.
                let (a, b) = (decide(&facts), decide(&other));
                prop_assert_eq!(a.verdict, b.verdict);
                prop_assert_eq!(reasons(&a), reasons(&b));
                Ok(())
            },
        );
    }

    // --------------------------------------------------- git merge-tree text

    /// A path, its stage (0 to 2) and its mode there.
    type Entry = (String, usize, &'static str);

    fn entries() -> impl Strategy<Value = Vec<Entry>> {
        let chars = vec!['a', 'b', '.', '1', ' ', '\t', '\n', 'é', '/', '~'];
        let path = prop::collection::vec(select(chars), 1..9).prop_map(String::from_iter);
        let mode = select(vec!["100644", "100755", "120000", "160000"]);
        // The bits of the mask are the stages the path has.
        let stages = (1u8..8, prop::array::uniform3(mode));
        prop::collection::btree_map(path, stages, 1..5)
            .prop_map(|paths| {
                let mut out = Vec::new();
                for (path, (mask, modes)) in paths {
                    for (stage, mode) in modes.into_iter().enumerate() {
                        if mask & (1 << stage) != 0 {
                            out.push((path.clone(), stage, mode));
                        }
                    }
                }
                out
            })
            .prop_shuffle()
    }

    fn stages(entries: &[Entry]) -> BTreeMap<String, Stages> {
        let mut out: BTreeMap<String, Stages> = BTreeMap::new();
        for (path, stage, mode) in entries {
            out.entry(path.clone()).or_default().0[*stage] = Some(mode.to_string());
        }
        out
    }

    #[test]
    fn merge_tree_text_round_trips_or_errors() {
        let [mid_path, between]: [Cell<u32>; 2] = Default::default();
        let reach = [
            ("cut inside a path", &mid_path, 120),
            ("cut between entries", &between, 110),
        ];
        check(entries(), &reach, |entries| {
            let mut text = format!("{}\0", "0123456789".repeat(4));
            // Where each entry's path starts, and where the entry ends, past
            // its NUL.
            let mut spans = Vec::new();
            for (path, stage, mode) in &entries {
                let id = "abcdef0123".repeat(4);
                text.push_str(&format!("{mode} {id} {}\t", stage + 1));
                let path_at = text.len();
                text.push_str(&format!("{path}\0"));
                spans.push((path_at, text.len()));
            }
            prop_assert_eq!(parse_merge_tree(&text).unwrap(), stages(&entries));

            // Every cut: none, inside the tree id, after its NUL, and on.
            let (mut in_path, mut at_end) = (false, false);
            for cut in (0..text.len()).filter(|c| text.is_char_boundary(*c)) {
                let got = parse_merge_tree(&text[..cut]);
                if let Some(i) = spans.iter().position(|(_, end)| *end == cut) {
                    // Whole entries are well-formed text themselves: only
                    // git's exit status can tell that more was due.
                    prop_assert_eq!(got.unwrap(), stages(&entries[..=i]));
                    at_end = true;
                } else {
                    prop_assert!(got.is_err(), "{:?}: {:?}", &text[..cut], got);
                    in_path |= spans.iter().any(|(at, end)| *at < cut && cut < end - 1);
                }
            }
            count(&mid_path, in_path);
            count(&between, at_end);
            Ok(())
        });
    }

    #[test]
    fn arbitrary_text_never_panics() {
        let fragments = vec![
            "\0",
            "\t",
            " ",
            "100644",
            "0",
            "4",
            "99999999999999999999999999",
            "é",
            "100644 abc 1\ta\0",
        ];
        let text = prop_oneof![
            any::<String>(),
            prop::collection::vec(select(fragments), 0..12).prop_map(|f| f.concat()),
            prop::collection::vec(select(vec!["\0", "100644 abc 1\ta\0"]), 0..6)
                .prop_map(|f| format!("tree\0{}", f.concat())),
        ];
        let [accepted, refused]: [Cell<u32>; 2] = Default::default();
        let reach = [("accepted", &accepted, 28), ("refused", &refused, 100)];
        check(text, &reach, |text| {
            let got = parse_merge_tree(&text);
            count(&accepted, got.is_ok());
            count(&refused, got.is_err());
            if let Ok(found) = got {
                prop_assert!(!found.is_empty() && text.ends_with('\0'), "{found:?}");
            }
            Ok(())
        });
    }
}
