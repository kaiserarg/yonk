//! Stable, versioned `--json` output for harnesses (bead yonk-5we.6).
//!
//! Every JSON document yonk prints is one object with two fixed fields:
//!
//! - `schema`: `"yonk/<command>"` (`merge`, `claim`, `who`, `stats`, `log`,
//!   `capabilities`, `check`, ..., subcommands joined with `-`:
//!   `policy-check`), or `"yonk/error"` for a failed command (bead yonk-dff.5).
//! - `schema_version`: an integer, [`SCHEMA_VERSION`].
//!
//! The documents of `merge`, `claim`, `who`, `stats`, `log` and
//! `capabilities` are built here; the other commands build their own and add
//! the envelope with [`stamp`] (bead yonk-4x6b). Each has a JSON Schema in
//! `schemas/<name>.schema.json`. `yonk check --json` keeps every key of its
//! original report (bead yonk-et26); the envelope only adds two.
//!
//! Those built here are built by hand from core types, so a
//! change in `yonk-core` can't silently change what harnesses parse. Within
//! one `schema_version`, fields are only ever *added*; renaming, removing or
//! retyping a field bumps the version. Optional values are always present
//! (as `null`), so every document of one kind has the same keys.
//! The published JSON Schemas live in `schemas/<command>.schema.json` at the
//! repository root (validated against the real output by
//! `crates/yonk/tests/json_schemas.rs`); `docs/EMBEDDING.md` section 5
//! documents them for harness authors. The snapshot tests below pin the
//! exact shapes, so a change here must update the schema file too.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};
use yonk_core::checks::{self, Finding, MergeSide};
use yonk_core::claims::{Claim, Target};
use yonk_core::merge::{FallbackReason, MergeStrategy};
use yonk_core::stats::{self, Bucket, Totals};
use yonk_core::Language;

/// Version of every `yonk/*` JSON schema. Bump on any breaking change.
pub const SCHEMA_VERSION: u32 = 1;

/// Wrap `fields` (a JSON object) with the `schema` and `schema_version` keys.
/// Keys are sorted at every level, so the bytes stay the same whether or not
/// serde_json's `preserve_order` feature is on (another module turns it on).
fn envelope(command: &str, mut fields: Value) -> Value {
    if let Value::Object(map) = &mut fields {
        map.insert("schema".into(), json!(format!("yonk/{command}")));
        map.insert("schema_version".into(), json!(SCHEMA_VERSION));
    }
    fields.sort_all_objects();
    fields
}

/// Add the `schema` (`"yonk/<name>"`) and `schema_version` keys to a
/// document a command built itself, keeping its own key order (the two keys
/// come first). Used by the commands whose documents are not built here:
/// `check`, `radar`, `blame`, `outline`, `show`, `find`, `preview`,
/// `verify`, `status`, `bench`, `bench-compare`, `bench-edit`,
/// `policy-check`, `queue-status`, `dupes`, `context`, `edit-<op>`,
/// `explain`, `audit` and `audit-verify`. A document that is not an object is returned unchanged.
pub fn stamp(name: &str, doc: Value) -> Value {
    let Value::Object(fields) = doc else {
        return doc;
    };
    let mut map = serde_json::Map::with_capacity(fields.len() + 2);
    map.insert("schema".into(), json!(format!("yonk/{name}")));
    map.insert("schema_version".into(), json!(SCHEMA_VERSION));
    for (k, v) in fields {
        if k != "schema" && k != "schema_version" {
            map.insert(k, v);
        }
    }
    Value::Object(map)
}

/// Print a document as one line of compact JSON on stdout.
pub fn print(doc: &Value) {
    println!("{doc}");
}

/// Print the `yonk/merge` report for a finished merge. `versions` is
/// `[base, ours, theirs, merged]`. Semantic checks run only here, so a plain
/// merge driver call (no `--json`) pays nothing for them; a merge that left
/// conflicts gets none (its markers already demand a human). The strategy
/// comes with [`yonk_core::merge::MergeReport::git_text_taken`].
pub fn print_merge(
    path: &Path,
    output: &Path,
    versions: [&str; 4],
    conflicts: usize,
    (strategy, git_text_taken): (MergeStrategy, bool),
    checks_not_run: &[&str],
    dry_run: bool,
) {
    let [base, ours, theirs, merged] = versions;
    let mut findings = match Language::from_path(path) {
        Some(lang) if conflicts == 0 => checks::check(lang, base, ours, theirs, merged),
        _ => Vec::new(),
    };
    for f in &mut findings {
        f.path
            .get_or_insert_with(|| path.to_string_lossy().into_owned());
    }
    print(&merge(&MergeDoc {
        path,
        output,
        strategy,
        conflicts,
        git_text_taken: git_text_taken && conflicts == 0,
        findings: &findings,
        checks_not_run: if conflicts == 0 { checks_not_run } else { &[] },
        dry_run,
    }));
}

/// What a finished `yonk merge` did.
pub struct MergeDoc<'a> {
    /// The path used for language detection (git's `%P`, else OURS).
    pub path: &'a Path,
    /// Where the result was written.
    pub output: &'a Path,
    pub strategy: MergeStrategy,
    pub conflicts: usize,
    /// Git's clean text was taken over Yonk's own clean text.
    pub git_text_taken: bool,
    pub findings: &'a [Finding],
    /// The checks that apply to this clean merge and could not read the
    /// other files of a git merge.
    pub checks_not_run: &'a [&'a str],
    /// `--dry-run`: nothing was written to `output`.
    pub dry_run: bool,
}

/// `yonk/merge`.
pub fn merge(d: &MergeDoc) -> Value {
    let (strategy, reason) = strategy_parts(d.strategy);
    envelope(
        "merge",
        json!({
            "path": d.path.to_string_lossy(),
            "output": d.output.to_string_lossy(),
            "language": stats::language_name(Language::from_path(d.path)),
            "strategy": strategy,
            "fallback_reason": reason,
            "clean": d.conflicts == 0,
            "conflicts": d.conflicts,
            "git_text_taken": d.git_text_taken,
            "findings": d.findings.iter().map(finding).collect::<Vec<_>>(),
            "checks_not_run": d.checks_not_run,
            "dry_run": d.dry_run,
        }),
    )
}

/// `yonk/claim` for a claim attempt. `claimed` is false when another agent
/// holds an overlapping claim and `--force` was not given.
pub fn claim(
    agent: &str,
    branch: &str,
    targets: &[Target],
    claimed: bool,
    conflicts: &[Claim],
) -> Value {
    envelope(
        "claim",
        json!({
            "action": "claim",
            "agent": agent,
            "branch": branch,
            "targets": targets.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "claimed": claimed,
            "released": 0,
            "conflicts": conflicts.iter().map(claim_entry).collect::<Vec<_>>(),
            "dry_run": false,
        }),
    )
}

/// `yonk/claim` for `--release`. Empty `targets` means "all of this agent's".
pub fn release(agent: &str, targets: &[Target], released: usize) -> Value {
    envelope(
        "claim",
        json!({
            "action": "release",
            "agent": agent,
            "branch": Value::Null,
            "targets": targets.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "claimed": false,
            "released": released,
            "conflicts": [],
            "dry_run": false,
        }),
    )
}

/// A `yonk/claim` document from [`claim`] or [`release`], marked as a
/// `--dry-run` preview: `claimed` / `released` say what *would* happen.
pub fn dry_run(mut doc: Value) -> Value {
    doc["dry_run"] = json!(true);
    doc
}

/// `yonk/error`: a failed command in `--json` mode. `exit_code` is the
/// process's exit code (2, or 1 for commands that reserve 2 for a result).
pub fn error(code: crate::capabilities::ErrorCode, message: &str, exit_code: u8) -> Value {
    envelope(
        "error",
        json!({
            "code": code.as_str(),
            "message": message,
            "next_step": code.next_step(),
            "retryable": code.retryable(),
            "exit_code": exit_code,
        }),
    )
}

/// `yonk/capabilities`: `commands` are built by `capabilities::document`.
pub fn capabilities(
    version: &str,
    commands: Vec<Value>,
    codes: &[crate::capabilities::ErrorCode],
) -> Value {
    envelope(
        "capabilities",
        json!({
            "yonk_version": version,
            "global_flags": ["--dry-run", "--output-mode <OUTPUT_MODE>", "--budget <TOKENS>", "--cursor <CURSOR>"],
            "dry_run_modes": {
                "preview": "the command writes; --dry-run reports what it would change and writes nothing",
                "no-op": "the command only reads; --dry-run changes nothing",
                "refused": "the command's effect is the action itself; --dry-run exits with error code dry-run-unsupported before doing anything",
            },
            "commands": commands,
            "error_codes": codes.iter().map(|c| json!({
                "code": c.as_str(),
                "next_step": c.next_step(),
                "retryable": c.retryable(),
            })).collect::<Vec<_>>(),
        }),
    )
}

/// `yonk/who`.
pub fn who(claims: &[Claim]) -> Value {
    envelope(
        "who",
        json!({ "claims": claims.iter().map(claim_entry).collect::<Vec<_>>() }),
    )
}

/// `yonk/log`: `fields` (`range`, `paths`, `entity`, `commits`) are built
/// by `log_cmd`, which owns that schema (`schemas/log.schema.json`).
pub fn log(fields: Value) -> Value {
    envelope("log", fields)
}

/// `yonk/stats`.
pub fn stats(t: &Totals) -> Value {
    let buckets = |m: &BTreeMap<String, Bucket>| -> Value {
        m.iter()
            .map(|(k, b)| {
                (
                    k.clone(),
                    json!({ "merges": b.merges, "conflicts_avoided": b.conflicts_avoided }),
                )
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    envelope(
        "stats",
        json!({
            "merges": t.merges,
            "clean": t.clean,
            "conflicted": t.conflicted,
            "merges_saved": t.merges_saved,
            "conflicts_avoided": t.conflicts_avoided,
            "conflicts_left": t.conflicts_left,
            "skipped_lines": t.skipped_lines,
            "breaks_caught": t.breaks_caught,
            "clean_merges_refused": t.clean_merges_refused,
            "git_text_taken": t.git_text_taken,
            "views": t.views,
            "view_bytes": t.view_bytes,
            "view_git_bytes": t.view_git_bytes,
            "tokens_saved": t.tokens_saved(),
            "by_language": buckets(&t.by_language),
            "by_strategy": buckets(&t.by_strategy),
        }),
    )
}

/// One claim, with `expires_at` precomputed and `symbol` always present.
fn claim_entry(c: &Claim) -> Value {
    json!({
        "agent": c.agent,
        "branch": c.branch,
        "path": c.path,
        "symbol": c.symbol,
        "intent": c.intent.as_str(),
        "created_at": c.created_at,
        "ttl_secs": c.ttl_secs,
        "expires_at": c.expires_at(),
    })
}

/// One semantic-check finding.
fn finding(f: &Finding) -> Value {
    json!({
        "path": f.path,
        "kind": f.kind.label(),
        "symbol": f.symbol,
        "side": f.side.map(|s| match s {
            MergeSide::Ours => "ours",
            MergeSide::Theirs => "theirs",
        }),
        "message": f.message,
    })
}

/// Split a strategy into its stable name and, for line merges, the reason.
fn strategy_parts(s: MergeStrategy) -> (&'static str, Option<&'static str>) {
    match s {
        MergeStrategy::Trivial => ("trivial", None),
        MergeStrategy::Entity => ("entity", None),
        MergeStrategy::GitIdentical => ("git-identical", None),
        MergeStrategy::Line(r) => (
            "line",
            Some(match r {
                FallbackReason::UnsupportedLanguage => "unsupported-language",
                FallbackReason::TooLarge => "too-large",
                FallbackReason::ParseError => "parse-error",
                FallbackReason::ParseCancelled => "parse-cancelled",
                FallbackReason::InvalidResult(_) => "invalid-result",
                FallbackReason::Ambiguous => "ambiguous",
                FallbackReason::EntityConflict => "entity-conflict",
                FallbackReason::CrossFileConflict => "cross-file-conflict",
                FallbackReason::LinesNotKept => "lines-not-kept",
            }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::checks::FindingKind;

    /// Snapshot: pretty JSON with sorted keys, compared byte for byte.
    fn snap(v: &Value) -> String {
        serde_json::to_string_pretty(v).unwrap()
    }

    fn assert_versioned(v: &Value, command: &str) {
        assert_eq!(SCHEMA_VERSION, 1, "bumping the version needs new snapshots");
        assert_eq!(v["schema_version"], json!(1));
        assert_eq!(v["schema"], json!(format!("yonk/{command}")));
    }

    fn sample_claim(symbol: Option<&str>) -> Claim {
        Claim {
            agent: "alice".into(),
            branch: "feat/x".into(),
            path: "src/a.ts".into(),
            symbol: symbol.map(Into::into),
            intent: Default::default(),
            created_at: 1000,
            ttl_secs: 7200,
        }
    }

    fn sample_finding() -> Finding {
        Finding {
            path: Some("src/a.ts".into()),
            kind: FindingKind::BrokenReference,
            symbol: "foo".into(),
            side: Some(MergeSide::Ours),
            message: "ours renamed or deleted `foo`, but the merge still uses it".into(),
        }
    }

    #[test]
    fn merge_schema_snapshot() {
        let findings = [sample_finding()];
        let v = merge(&MergeDoc {
            path: Path::new("src/a.ts"),
            output: Path::new("/tmp/out.ts"),
            strategy: MergeStrategy::Entity,
            conflicts: 0,
            git_text_taken: false,
            findings: &findings,
            checks_not_run: &["deleted-method"],
            dry_run: false,
        });
        assert_versioned(&v, "merge");
        assert_eq!(
            snap(&v),
            r#"{
  "checks_not_run": [
    "deleted-method"
  ],
  "clean": true,
  "conflicts": 0,
  "dry_run": false,
  "fallback_reason": null,
  "findings": [
    {
      "kind": "broken-reference",
      "message": "ours renamed or deleted `foo`, but the merge still uses it",
      "path": "src/a.ts",
      "side": "ours",
      "symbol": "foo"
    }
  ],
  "git_text_taken": false,
  "language": "typescript",
  "output": "/tmp/out.ts",
  "path": "src/a.ts",
  "schema": "yonk/merge",
  "schema_version": 1,
  "strategy": "entity"
}"#
        );
    }

    #[test]
    fn merge_line_fallback_snapshot() {
        let v = merge(&MergeDoc {
            path: Path::new("notes.txt"),
            output: Path::new("notes.txt"),
            strategy: MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
            conflicts: 2,
            git_text_taken: false,
            findings: &[],
            checks_not_run: &[],
            dry_run: true,
        });
        assert_versioned(&v, "merge");
        assert_eq!(
            snap(&v),
            r#"{
  "checks_not_run": [],
  "clean": false,
  "conflicts": 2,
  "dry_run": true,
  "fallback_reason": "unsupported-language",
  "findings": [],
  "git_text_taken": false,
  "language": "other",
  "output": "notes.txt",
  "path": "notes.txt",
  "schema": "yonk/merge",
  "schema_version": 1,
  "strategy": "line"
}"#
        );
    }

    #[test]
    fn strategy_parts_cover_every_reason() {
        let table = [
            (MergeStrategy::Trivial, ("trivial", None)),
            (MergeStrategy::Entity, ("entity", None)),
            (MergeStrategy::GitIdentical, ("git-identical", None)),
            (
                MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
                ("line", Some("unsupported-language")),
            ),
            (
                MergeStrategy::Line(FallbackReason::TooLarge),
                ("line", Some("too-large")),
            ),
            (
                MergeStrategy::Line(FallbackReason::ParseError),
                ("line", Some("parse-error")),
            ),
            (
                MergeStrategy::Line(FallbackReason::ParseCancelled),
                ("line", Some("parse-cancelled")),
            ),
            (
                MergeStrategy::Line(FallbackReason::InvalidResult(
                    yonk_core::validate::Rejection::ParseError,
                )),
                ("line", Some("invalid-result")),
            ),
            (
                MergeStrategy::Line(FallbackReason::Ambiguous),
                ("line", Some("ambiguous")),
            ),
            (
                MergeStrategy::Line(FallbackReason::EntityConflict),
                ("line", Some("entity-conflict")),
            ),
            (
                MergeStrategy::Line(FallbackReason::CrossFileConflict),
                ("line", Some("cross-file-conflict")),
            ),
            (
                MergeStrategy::Line(FallbackReason::LinesNotKept),
                ("line", Some("lines-not-kept")),
            ),
        ];
        for (s, want) in table {
            assert_eq!(strategy_parts(s), want, "{s:?}");
            // Agrees with the stats file's naming.
            let joined = match want.1 {
                Some(r) => format!("line:{r}"),
                None => want.0.to_string(),
            };
            assert_eq!(stats::strategy_name(s), joined);
        }
    }

    /// Every fallback reason. A new one doesn't compile until `next` has it.
    fn every_reason() -> Vec<FallbackReason> {
        use FallbackReason::*;
        let next = |r| match r {
            UnsupportedLanguage => Some(TooLarge),
            TooLarge => Some(ParseError),
            ParseError => Some(ParseCancelled),
            ParseCancelled => Some(InvalidResult(yonk_core::validate::Rejection::ParseError)),
            InvalidResult(_) => Some(Ambiguous),
            Ambiguous => Some(EntityConflict),
            EntityConflict => Some(CrossFileConflict),
            CrossFileConflict => Some(LinesNotKept),
            LinesNotKept => None,
        };
        std::iter::successors(Some(UnsupportedLanguage), |r| next(*r)).collect()
    }

    /// The schemas and docs/EMBEDDING.md list exactly the strategies and
    /// fallback reasons that the code prints.
    #[test]
    fn schemas_and_guide_list_every_reason() {
        use std::collections::BTreeSet;
        let read = |path: &str| {
            let root = crate::test_support::manifest_dir().join("../..");
            std::fs::read_to_string(root.join(path)).unwrap()
        };
        let listed = |schema: &str, at: &str| -> BTreeSet<Option<String>> {
            let schema: Value = serde_json::from_str(&read(schema)).unwrap();
            let names = schema.pointer(at).and_then(Value::as_array).unwrap();
            names.iter().map(|v| v.as_str().map(Into::into)).collect()
        };
        let mut reasons = BTreeSet::from([None]);
        let mut strategies: BTreeSet<Option<String>> = [
            MergeStrategy::Trivial,
            MergeStrategy::Entity,
            MergeStrategy::GitIdentical,
        ]
        .map(|s| Some(stats::strategy_name(s).to_string()))
        .into();
        for reason in every_reason() {
            let line = MergeStrategy::Line(reason);
            reasons.insert(strategy_parts(line).1.map(Into::into));
            strategies.insert(Some(stats::strategy_name(line).to_string()));
        }
        assert_eq!(
            listed(
                "schemas/merge.schema.json",
                "/properties/fallback_reason/enum"
            ),
            reasons
        );
        assert_eq!(
            listed(
                "schemas/explain.schema.json",
                "/$defs/file/properties/strategy/enum"
            ),
            strategies
        );
        let guide = read("docs/EMBEDDING.md");
        let row = guide
            .lines()
            .find(|l| l.starts_with("| `fallback_reason` |"));
        let row = row.expect("EMBEDDING.md has the field");
        for reason in reasons.iter().flatten() {
            assert!(row.contains(&format!("`{reason}`")), "no {reason} in {row}");
        }
    }

    #[test]
    fn claim_schema_snapshot() {
        let targets = [Target::parse("src/a.ts::foo").unwrap()];
        let v = claim(
            "bob",
            "feat/y",
            &targets,
            false,
            &[sample_claim(Some("foo"))],
        );
        assert_versioned(&v, "claim");
        assert_eq!(
            snap(&v),
            r#"{
  "action": "claim",
  "agent": "bob",
  "branch": "feat/y",
  "claimed": false,
  "conflicts": [
    {
      "agent": "alice",
      "branch": "feat/x",
      "created_at": 1000,
      "expires_at": 8200,
      "intent": "replace",
      "path": "src/a.ts",
      "symbol": "foo",
      "ttl_secs": 7200
    }
  ],
  "dry_run": false,
  "released": 0,
  "schema": "yonk/claim",
  "schema_version": 1,
  "targets": [
    "src/a.ts::foo"
  ]
}"#
        );
    }

    #[test]
    fn release_schema_snapshot() {
        let v = release("alice", &[], 3);
        assert_versioned(&v, "claim");
        assert_eq!(
            snap(&v),
            r#"{
  "action": "release",
  "agent": "alice",
  "branch": null,
  "claimed": false,
  "conflicts": [],
  "dry_run": false,
  "released": 3,
  "schema": "yonk/claim",
  "schema_version": 1,
  "targets": []
}"#
        );
        // Same keys as a claim document: one shape per schema.
        let a: Vec<_> = v.as_object().unwrap().keys().collect();
        let c = claim("a", "b", &[], true, &[]);
        let b: Vec<_> = c.as_object().unwrap().keys().collect();
        assert_eq!(a, b);
    }

    #[test]
    fn who_schema_snapshot() {
        let v = who(&[sample_claim(None)]);
        assert_versioned(&v, "who");
        assert_eq!(
            snap(&v),
            r#"{
  "claims": [
    {
      "agent": "alice",
      "branch": "feat/x",
      "created_at": 1000,
      "expires_at": 8200,
      "intent": "replace",
      "path": "src/a.ts",
      "symbol": null,
      "ttl_secs": 7200
    }
  ],
  "schema": "yonk/who",
  "schema_version": 1
}"#
        );
        let empty = who(&[]);
        assert_versioned(&empty, "who");
        assert_eq!(empty["claims"], json!([]));
    }

    #[test]
    fn stats_schema_snapshot() {
        let t = stats::aggregate(concat!(
            r#"{"outcome":"clean","language":"go","strategy":"entity","conflicts":0,"line_conflicts":2}"#,
            "\n",
            r#"{"outcome":"conflict","language":"python","strategy":"line:parse-error","conflicts":1,"line_conflicts":1}"#,
            "\n",
            r#"{"ts":1,"view":"diff","bytes":200,"git_bytes":2210}"#,
            "\nnot json\n"
        ));
        let v = stats(&t);
        assert_versioned(&v, "stats");
        assert_eq!(
            snap(&v),
            r#"{
  "breaks_caught": 0,
  "by_language": {
    "go": {
      "conflicts_avoided": 2,
      "merges": 1
    },
    "python": {
      "conflicts_avoided": 0,
      "merges": 1
    }
  },
  "by_strategy": {
    "entity": {
      "conflicts_avoided": 2,
      "merges": 1
    },
    "line:parse-error": {
      "conflicts_avoided": 0,
      "merges": 1
    }
  },
  "clean": 1,
  "clean_merges_refused": 0,
  "conflicted": 1,
  "conflicts_avoided": 2,
  "conflicts_left": 1,
  "git_text_taken": 0,
  "merges": 2,
  "merges_saved": 1,
  "schema": "yonk/stats",
  "schema_version": 1,
  "skipped_lines": 1,
  "tokens_saved": 502,
  "view_bytes": 200,
  "view_git_bytes": 2210,
  "views": 1
}"#
        );
    }

    /// One snapshot per error code: the compact line a harness reads.
    #[test]
    fn error_schema_snapshot_for_each_code() {
        use crate::capabilities::ErrorCode;
        let want = [
            r#"{"code":"usage","exit_code":2,"message":"m","next_step":"fix the command line; `yonk <command> --help` or `yonk capabilities --json` lists the flags and arguments","retryable":false,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"invalid-argument","exit_code":2,"message":"m","next_step":"fix the value named in the message (targets are <path> or <path>::<symbol>, durations look like 30m or 2h) and run the command again","retryable":false,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"not-a-repo","exit_code":2,"message":"m","next_step":"run the command inside a git repository (or pass its --repo flag), or `git init` first","retryable":false,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"not-found","exit_code":2,"message":"m","next_step":"check that the path, entity or revision in the message exists (`ls <path>`, `yonk outline <path>`, `git rev-parse --verify <rev>`), then run the command again","retryable":false,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"permission-denied","exit_code":2,"message":"m","next_step":"make the file in the message readable and writable for this user, or run from a directory you own","retryable":false,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"board-locked","exit_code":2,"message":"m","next_step":"another yonk process holds the claim board lock: wait a few seconds and run the same command again","retryable":true,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"board-corrupt","exit_code":2,"message":"m","next_step":"move the claim board file named in the message aside (it is rebuilt empty) and claim again","retryable":false,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"dry-run-unsupported","exit_code":2,"message":"m","next_step":"run without --dry-run, or use the read-only alternative named in the message","retryable":false,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"io","exit_code":2,"message":"m","next_step":"check the file or directory named in the message (disk space, mounts), then run the command again","retryable":false,"schema":"yonk/error","schema_version":1}"#,
            r#"{"code":"failed","exit_code":2,"message":"m","next_step":"read the message; if it looks like a yonk bug, report it with the command line at https://github.com/kaiserarg/yonk/issues","retryable":false,"schema":"yonk/error","schema_version":1}"#,
        ];
        assert_eq!(
            ErrorCode::ALL.len(),
            want.len(),
            "add a snapshot for the new code"
        );
        for (code, want) in ErrorCode::ALL.into_iter().zip(want) {
            let v = error(code, "m", 2);
            assert_versioned(&v, "error");
            assert_eq!(v.to_string(), want, "{code:?}");
        }
        assert_eq!(error(ErrorCode::Failed, "m", 1)["exit_code"], json!(1));
    }

    #[test]
    fn claim_dry_run_marks_the_document_only() {
        let real = claim("a", "b", &[], true, &[]);
        let dry = dry_run(real.clone());
        assert_eq!(real["dry_run"], json!(false));
        assert_eq!(dry["dry_run"], json!(true));
        let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&real), keys(&dry));
        assert_eq!(dry_run(release("a", &[], 1))["released"], json!(1));
    }

    /// `stamp` puts the envelope first, keeps the other keys in order, and
    /// leaves non-objects alone.
    #[test]
    fn stamp_adds_envelope_first() {
        let v = stamp(
            "radar",
            json!({ "version": 1, "path": "a.ts", "clear": true }),
        );
        assert_versioned(&v, "radar");
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(&keys[..2], ["schema", "schema_version"]);
        assert_eq!(v["path"], "a.ts");
        assert_eq!(v["version"], 1);
        // Stamping twice is the same as once.
        assert_eq!(stamp("radar", v.clone()), v);
        assert_eq!(stamp("x", json!([1, 2])), json!([1, 2]));
    }

    #[test]
    fn printed_documents_are_single_line() {
        let s = who(&[sample_claim(Some("a\nb"))]).to_string();
        assert!(!s.contains('\n'), "{s}");
    }
}
