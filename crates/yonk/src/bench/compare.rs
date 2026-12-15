//! `yonk bench compare old.json new.json`: the regressions between two
//! benchmark runs.
//!
//! Both files are multi-repo benchmark runs (the public run's
//! `bench/latest.json`: a `repos` array of `{repo, added, removed, ...}` and
//! a `false_clean_merges_known` array of `{repo, commit, file, ...}`). The
//! `--json` document of a single `yonk bench` run is accepted too, as one
//! repo named after its `repo` field (or `.`), read from its `summary`.
//!
//! A **regression** is any of:
//! - a repo whose `added` (conflicts Yonk added over git) rose;
//! - a repo whose `removed` (conflicts Yonk removed) fell;
//! - an entry of `false_clean_merges_known` (keyed by repo, commit and file)
//!   that the old run does not list.
//!
//! A repo's `caught_breaks` (conflicts Yonk added where git's clean result
//! has a broken reference: wanted conflicts, counted apart from `added`; 0
//! when the run has no such field) is shown but never a regression, so a
//! run that moves files from `added` to `caught_breaks` compares as better.
//! Likewise `clean_merges_refused` (of `added`, the files the merge driver
//! refused to merge cleanly on structure alone, such as an edit against a
//! delete; 0 when the run has no such field) is shown, never a regression:
//! a rise in it already shows as `added` rising.
//!
//! Repos in only one of the runs are shown but are not regressions (the
//! corpus changed, there is nothing to compare). The command exits 1 on any
//! regression, 0 otherwise, and 2 (through `main`) when a file can't be read.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};

/// Version of the `compare --json` document (same rules as `bench --json`).
pub const JSON_VERSION: u64 = 1;

#[derive(Args, Debug)]
pub struct CompareArgs {
    /// The earlier run (e.g. the last public `bench/latest.json`).
    #[arg(value_name = "OLD.json")]
    pub old: PathBuf,
    /// The run to check against it.
    #[arg(value_name = "NEW.json")]
    pub new: PathBuf,
    /// Print one JSON document on stdout instead of the table.
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: CompareArgs) -> Result<ExitCode> {
    let old = Run::load(&args.old)?;
    let new = Run::load(&args.new)?;
    let cmp = compare(&old, &new);
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&crate::json_out::stamp("bench-compare", cmp.to_json()))?
        );
    } else {
        print!("{}", cmp.render_text());
    }
    Ok(ExitCode::from(cmp.exit_code()))
}

/// One repo's counts in a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoStats {
    pub repo: String,
    pub added: u64,
    pub removed: u64,
    /// Caught breaks (see the module docs); 0 when the run has none.
    pub caught_breaks: u64,
    /// Clean merges refused, among `added` (see the module docs); 0 when the
    /// run has none.
    pub clean_merges_refused: u64,
    /// `head` and `merges`, when the run records them: a change means the
    /// counts may not be comparable, which the report notes.
    pub head: Option<String>,
    pub merges: Option<u64>,
}

/// A known false clean merge: a file Yonk merged cleanly but wrongly.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FalseClean {
    pub repo: String,
    pub commit: String,
    pub file: String,
}

/// The parts of a benchmark run that `compare` reads.
#[derive(Debug, Default)]
pub struct Run {
    pub repos: Vec<RepoStats>,
    pub false_cleans: Vec<FalseClean>,
}

impl Run {
    pub fn load(path: &Path) -> Result<Run> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let doc: Value = serde_json::from_str(&text)
            .with_context(|| format!("parsing {} as JSON", path.display()))?;
        Run::from_json(&doc)
            .with_context(|| format!("reading the benchmark run {}", path.display()))
    }

    pub fn from_json(doc: &Value) -> Result<Run> {
        let mut run = Run::default();
        if let Some(repos) = doc.get("repos") {
            let Some(repos) = repos.as_array() else {
                bail!("`repos` is not an array");
            };
            for (i, r) in repos.iter().enumerate() {
                let repo = str_field(r, "repo").with_context(|| format!("repos[{i}]"))?;
                if run.repos.iter().any(|x| x.repo == repo) {
                    bail!("repo {repo} is listed twice");
                }
                run.repos.push(RepoStats {
                    added: int_field(r, "added").with_context(|| format!("repo {repo}"))?,
                    removed: int_field(r, "removed").with_context(|| format!("repo {repo}"))?,
                    caught_breaks: int_field_or_0(r, "caught_breaks")
                        .with_context(|| format!("repo {repo}"))?,
                    clean_merges_refused: int_field_or_0(r, "clean_merges_refused")
                        .with_context(|| format!("repo {repo}"))?,
                    head: r.get("head").and_then(Value::as_str).map(str::to_owned),
                    merges: r.get("merges").and_then(Value::as_u64),
                    repo,
                });
            }
        } else if let Some(summary) = doc.get("summary") {
            // A single `yonk bench --json` document.
            let repo = doc
                .get("repo")
                .and_then(Value::as_str)
                .unwrap_or(".")
                .to_owned();
            run.repos.push(RepoStats {
                repo,
                added: int_field(summary, "conflicts_added").context("summary")?,
                removed: int_field(summary, "conflicts_removed").context("summary")?,
                caught_breaks: int_field_or_0(summary, "caught_breaks").context("summary")?,
                clean_merges_refused: int_field_or_0(summary, "clean_merges_refused")
                    .context("summary")?,
                head: None,
                merges: summary.get("merges").and_then(Value::as_u64),
            });
        } else {
            bail!("neither a `repos` array (benchmark run) nor a `summary` (yonk bench --json)");
        }
        if let Some(list) = doc.get("false_clean_merges_known") {
            let Some(list) = list.as_array() else {
                bail!("`false_clean_merges_known` is not an array");
            };
            for (i, f) in list.iter().enumerate() {
                let ctx = || format!("false_clean_merges_known[{i}]");
                run.false_cleans.push(FalseClean {
                    repo: str_field(f, "repo").with_context(ctx)?,
                    commit: str_field(f, "commit").with_context(ctx)?,
                    file: str_field(f, "file").with_context(ctx)?,
                });
            }
        }
        Ok(run)
    }
}

fn str_field(v: &Value, key: &str) -> Result<String> {
    match v.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => bail!("`{key}` is not a string"),
        None => bail!("`{key}` is missing"),
    }
}

/// [`int_field`], 0 when `key` is absent (a field newer than some runs).
fn int_field_or_0(v: &Value, key: &str) -> Result<u64> {
    if v.get(key).is_none() {
        return Ok(0);
    }
    int_field(v, key)
}

fn int_field(v: &Value, key: &str) -> Result<u64> {
    match v.get(key) {
        Some(n) => n
            .as_u64()
            .with_context(|| format!("`{key}` is not a non-negative integer")),
        None => bail!("`{key}` is missing"),
    }
}

/// One repo's row in the comparison.
#[derive(Debug)]
pub struct RepoDelta {
    pub repo: String,
    pub old: Option<RepoStats>,
    pub new: Option<RepoStats>,
}

impl RepoDelta {
    fn added_rose(&self) -> bool {
        matches!((&self.old, &self.new), (Some(o), Some(n)) if n.added > o.added)
    }

    fn removed_fell(&self) -> bool {
        matches!((&self.old, &self.new), (Some(o), Some(n)) if n.removed < o.removed)
    }

    pub fn is_regression(&self) -> bool {
        self.added_rose() || self.removed_fell()
    }

    /// Why the counts may not be comparable: the head or merge count changed.
    fn corpus_note(&self) -> Option<String> {
        let (o, n) = (self.old.as_ref()?, self.new.as_ref()?);
        let mut notes = Vec::new();
        if let (Some(a), Some(b)) = (&o.head, &n.head) {
            if a != b {
                notes.push(format!("head {a} -> {b}"));
            }
        }
        if let (Some(a), Some(b)) = (o.merges, n.merges) {
            if a != b {
                notes.push(format!("merges {a} -> {b}"));
            }
        }
        (!notes.is_empty()).then(|| notes.join(", "))
    }

    fn verdict(&self) -> String {
        match (&self.old, &self.new) {
            (None, Some(_)) => "new repo".to_owned(),
            (Some(_), None) => "not in new run".to_owned(),
            (None, None) => String::new(),
            (Some(o), Some(n)) => {
                let mut why = Vec::new();
                if n.added > o.added {
                    why.push("added rose");
                }
                if n.removed < o.removed {
                    why.push("removed fell");
                }
                if !why.is_empty() {
                    format!("REGRESSION: {}", why.join(", "))
                } else if n.added < o.added || n.removed > o.removed {
                    "better".to_owned()
                } else {
                    "same".to_owned()
                }
            }
        }
    }
}

/// The result of comparing two runs.
#[derive(Debug)]
pub struct Comparison {
    /// Old run's repo order, then repos new in the new run.
    pub repos: Vec<RepoDelta>,
    /// False clean merges the new run lists and the old one does not.
    pub new_false_cleans: Vec<FalseClean>,
    /// False clean merges the old run lists and the new one no longer does.
    pub gone_false_cleans: Vec<FalseClean>,
}

pub fn compare(old: &Run, new: &Run) -> Comparison {
    let mut repos: Vec<RepoDelta> = old
        .repos
        .iter()
        .map(|o| RepoDelta {
            repo: o.repo.clone(),
            old: Some(o.clone()),
            new: new.repos.iter().find(|n| n.repo == o.repo).cloned(),
        })
        .collect();
    repos.extend(
        new.repos
            .iter()
            .filter(|n| !old.repos.iter().any(|o| o.repo == n.repo))
            .map(|n| RepoDelta {
                repo: n.repo.clone(),
                old: None,
                new: Some(n.clone()),
            }),
    );
    let diff = |a: &[FalseClean], b: &[FalseClean]| {
        let mut out: Vec<FalseClean> = a.iter().filter(|f| !b.contains(f)).cloned().collect();
        out.sort();
        out.dedup();
        out
    };
    Comparison {
        repos,
        new_false_cleans: diff(&new.false_cleans, &old.false_cleans),
        gone_false_cleans: diff(&old.false_cleans, &new.false_cleans),
    }
}

impl Comparison {
    /// Repos that regressed, plus repos with a new false clean merge, each
    /// once, in table order then false-clean order.
    pub fn regressed_repos(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self
            .repos
            .iter()
            .filter(|r| r.is_regression())
            .map(|r| r.repo.as_str())
            .collect();
        for f in &self.new_false_cleans {
            if !out.contains(&f.repo.as_str()) {
                out.push(&f.repo);
            }
        }
        out
    }

    pub fn regression_count(&self) -> usize {
        self.repos.iter().filter(|r| r.is_regression()).count() + self.new_false_cleans.len()
    }

    /// 1 on any regression, else 0.
    pub fn exit_code(&self) -> u8 {
        u8::from(self.regression_count() > 0)
    }

    /// The per-repo delta table, the false clean merges that appeared or
    /// went away, and a last line naming the regressed repos (or saying
    /// there are none). Ends with a newline.
    pub fn render_text(&self) -> String {
        let cell = |v: Option<u64>| v.map_or_else(|| "-".to_owned(), |v| v.to_string());
        let change = |o: Option<u64>, n: Option<u64>| match (o, n) {
            (Some(o), Some(n)) if o != n => {
                format!("{o} -> {n} ({:+})", n as i128 - o as i128)
            }
            _ => format!("{} -> {}", cell(o), cell(n)),
        };
        let header = [
            "REPO",
            "ADDED",
            "REFUSED CLEAN",
            "REMOVED",
            "CAUGHT BREAKS",
            "VERDICT",
        ];
        let rows: Vec<[String; 6]> = self
            .repos
            .iter()
            .map(|r| {
                let o = r.old.as_ref();
                let n = r.new.as_ref();
                [
                    r.repo.clone(),
                    change(o.map(|s| s.added), n.map(|s| s.added)),
                    change(
                        o.map(|s| s.clean_merges_refused),
                        n.map(|s| s.clean_merges_refused),
                    ),
                    change(o.map(|s| s.removed), n.map(|s| s.removed)),
                    change(o.map(|s| s.caught_breaks), n.map(|s| s.caught_breaks)),
                    r.verdict(),
                ]
            })
            .collect();
        let mut width = header.map(str::len);
        for row in &rows {
            for (w, c) in width.iter_mut().zip(row) {
                *w = (*w).max(c.chars().count());
            }
        }
        let line = |cells: [&str; 6]| {
            let mut l = String::new();
            for (i, c) in cells.iter().enumerate() {
                if i > 0 {
                    l.push_str("  ");
                }
                if i == cells.len() - 1 {
                    l.push_str(c);
                } else {
                    l.push_str(&format!("{c:<w$}", w = width[i]));
                }
            }
            l.truncate(l.trim_end().len());
            l.push('\n');
            l
        };
        let mut out = line(header);
        for row in &rows {
            out.push_str(&line(std::array::from_fn(|i| row[i].as_str())));
        }
        for r in &self.repos {
            if let Some(note) = r.corpus_note() {
                out.push_str(&format!(
                    "note: {}: {note}; the counts may not be comparable\n",
                    r.repo
                ));
            }
        }
        if !self.new_false_cleans.is_empty() {
            out.push_str("\nNew false clean merges (REGRESSION):\n");
            for f in &self.new_false_cleans {
                out.push_str(&format!("  {}  {}  {}\n", f.repo, f.commit, f.file));
            }
        }
        if !self.gone_false_cleans.is_empty() {
            out.push_str("\nFalse clean merges no longer listed:\n");
            for f in &self.gone_false_cleans {
                out.push_str(&format!("  {}  {}  {}\n", f.repo, f.commit, f.file));
            }
        }
        out.push('\n');
        let n = self.regression_count();
        if n == 0 {
            out.push_str("No regressions.\n");
        } else {
            out.push_str(&format!(
                "{n} regression{} in: {}\n",
                if n == 1 { "" } else { "s" },
                self.regressed_repos().join(", ")
            ));
        }
        out
    }

    /// The `--json` document. Fields (version 1):
    /// - `version` (int), `regression` (bool), `regressed_repos` (strings);
    /// - `regressions` (array): `{kind, repo, ...}` with `kind` one of
    ///   `added_rose` / `removed_fell` (plus `old`, `new`) or
    ///   `new_false_clean` (plus `commit`, `file`);
    /// - `repos` (array): `{repo, old, new, verdict}`, `old`/`new` being
    ///   `{added, removed, caught_breaks, clean_merges_refused}` or `null`
    ///   when the repo is not in that run (`caught_breaks` and
    ///   `clean_merges_refused` are never a regression);
    /// - `false_cleans_gone` (array of `{repo, commit, file}`).
    pub fn to_json(&self) -> Value {
        let stats = |s: &Option<RepoStats>| match s {
            Some(s) => {
                json!({
                    "added": s.added,
                    "removed": s.removed,
                    "caught_breaks": s.caught_breaks,
                    "clean_merges_refused": s.clean_merges_refused,
                })
            }
            None => Value::Null,
        };
        let fc = |f: &FalseClean| json!({"repo": f.repo, "commit": f.commit, "file": f.file});
        let mut regressions = Vec::new();
        for r in &self.repos {
            if let (Some(o), Some(n)) = (&r.old, &r.new) {
                if r.added_rose() {
                    regressions.push(json!({"kind": "added_rose", "repo": r.repo, "old": o.added, "new": n.added}));
                }
                if r.removed_fell() {
                    regressions.push(json!({"kind": "removed_fell", "repo": r.repo, "old": o.removed, "new": n.removed}));
                }
            }
        }
        for f in &self.new_false_cleans {
            regressions.push(json!({"kind": "new_false_clean", "repo": f.repo, "commit": f.commit, "file": f.file}));
        }
        json!({
            "version": JSON_VERSION,
            "regression": self.regression_count() > 0,
            "regressed_repos": self.regressed_repos(),
            "regressions": regressions,
            "repos": self.repos.iter().map(|r| json!({
                "repo": r.repo,
                "old": stats(&r.old),
                "new": stats(&r.new),
                "verdict": r.verdict(),
            })).collect::<Vec<_>>(),
            "false_cleans_gone": self.gone_false_cleans.iter().map(fc).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        crate::test_support::manifest_dir()
            .join("tests/fixtures/bench-compare")
            .join(name)
    }

    fn load(name: &str) -> Run {
        Run::load(&fixture(name)).unwrap()
    }

    fn row<'a>(text: &'a str, repo: &str) -> &'a str {
        text.lines()
            .find(|l| l.starts_with(&format!("{repo} ")))
            .unwrap_or_else(|| panic!("no row for {repo}:\n{text}"))
    }

    fn args(old: &str, new: &str, json: bool) -> CompareArgs {
        CompareArgs {
            old: fixture(old),
            new: fixture(new),
            json,
        }
    }

    #[test]
    fn a_rise_in_added_for_one_repo_exits_1_and_names_the_repo() {
        let cmp = compare(&load("old.json"), &load("added-rose.json"));
        assert_eq!(cmp.exit_code(), 1);
        assert_eq!(cmp.regressed_repos(), ["pallets/flask"]);
        let text = cmp.render_text();
        let flask = row(&text, "pallets/flask");
        assert!(
            flask.contains("0 -> 1 (+1)"),
            "row shows the delta:\n{text}"
        );
        assert!(flask.contains("REGRESSION: added rose"), "{text}");
        assert!(text.ends_with("1 regression in: pallets/flask\n"), "{text}");
        // Only flask regressed; express is unchanged.
        let express = row(&text, "expressjs/express");
        assert!(
            express.contains("2 -> 2") && express.ends_with("same"),
            "{text}"
        );
        let doc = cmp.to_json();
        assert_eq!(doc["regression"], true);
        assert_eq!(doc["regressions"][0]["kind"], "added_rose");
        assert_eq!(doc["regressions"][0]["repo"], "pallets/flask");
        assert_eq!(
            run(args("old.json", "added-rose.json", false)).unwrap(),
            ExitCode::from(1)
        );
        assert_eq!(
            run(args("old.json", "added-rose.json", true)).unwrap(),
            ExitCode::from(1)
        );
    }

    #[test]
    fn identical_files_exit_0_and_print_no_regressions() {
        let cmp = compare(&load("old.json"), &load("old.json"));
        assert_eq!(cmp.exit_code(), 0);
        assert!(cmp.regressed_repos().is_empty());
        let text = cmp.render_text();
        assert!(text.ends_with("\nNo regressions.\n"), "{text}");
        assert!(!text.contains("REGRESSION"), "{text}");
        assert_eq!(cmp.to_json()["regressions"], json!([]));
        assert_eq!(
            run(args("old.json", "old.json", false)).unwrap(),
            ExitCode::SUCCESS
        );
    }

    #[test]
    fn a_new_false_clean_merge_counts_as_a_regression() {
        let cmp = compare(&load("old.json"), &load("new-false-clean.json"));
        assert_eq!(cmp.exit_code(), 1);
        assert_eq!(cmp.regressed_repos(), ["nestjs/nest"]);
        assert_eq!(
            cmp.new_false_cleans,
            [FalseClean {
                repo: "nestjs/nest".into(),
                commit: "5d1b19bca65c".into(),
                file: "packages/core/nest-application.ts".into(),
            }]
        );
        // Counts are unchanged: the false clean alone makes it a regression.
        assert!(cmp.repos.iter().all(|r| !r.is_regression()));
        let text = cmp.render_text();
        assert!(
            text.contains("New false clean merges (REGRESSION):"),
            "{text}"
        );
        assert!(text.ends_with("1 regression in: nestjs/nest\n"), "{text}");
        assert_eq!(cmp.to_json()["regressions"][0]["kind"], "new_false_clean");
        assert_eq!(
            run(args("old.json", "new-false-clean.json", false)).unwrap(),
            ExitCode::from(1)
        );
    }

    #[test]
    fn verdicts_cover_each_case() {
        let stats = |repo: &str, added, removed| RepoStats {
            repo: repo.into(),
            added,
            removed,
            caught_breaks: 0,
            clean_merges_refused: 0,
            head: None,
            merges: None,
        };
        let old = Run {
            repos: vec![
                stats("same", 1, 5),
                stats("better", 1, 5),
                stats("fell", 0, 5),
                stats("both", 0, 5),
                stats("gone", 9, 0),
            ],
            false_cleans: vec![FalseClean {
                repo: "same".into(),
                commit: "abc".into(),
                file: "a.ts".into(),
            }],
        };
        let new = Run {
            repos: vec![
                stats("same", 1, 5),
                stats("better", 0, 6),
                stats("fell", 0, 4),
                stats("both", 1, 4),
                stats("fresh", 3, 0),
            ],
            false_cleans: vec![],
        };
        let cmp = compare(&old, &new);
        let verdicts: Vec<(&str, String)> = cmp
            .repos
            .iter()
            .map(|r| (r.repo.as_str(), r.verdict()))
            .collect();
        assert_eq!(
            verdicts,
            [
                ("same", "same".to_owned()),
                ("better", "better".to_owned()),
                ("fell", "REGRESSION: removed fell".to_owned()),
                ("both", "REGRESSION: added rose, removed fell".to_owned()),
                ("gone", "not in new run".to_owned()),
                ("fresh", "new repo".to_owned()),
            ]
        );
        assert_eq!(cmp.regressed_repos(), ["fell", "both"]);
        assert_eq!(cmp.regression_count(), 2);
        // A false clean that went away is reported, not a regression.
        assert_eq!(cmp.gone_false_cleans.len(), 1);
        assert!(cmp
            .render_text()
            .contains("False clean merges no longer listed:"));
    }

    /// Conflicts that are caught breaks (like express 8a5ecd3d8934 and nest
    /// 5d1b19bca65c on main 8182136), now counted as `caught_breaks`:
    /// express's `added` falls as its caught breaks rise, nest's caught
    /// breaks rise, and neither is a regression. `old.json` predates the
    /// field, so its caught breaks read as 0.
    #[test]
    fn a_caught_break_is_not_a_regression() {
        let cmp = compare(&load("old.json"), &load("caught-breaks.json"));
        assert_eq!(cmp.exit_code(), 0, "{}", cmp.render_text());
        assert!(cmp.regressed_repos().is_empty());
        let text = cmp.render_text();
        assert!(text.ends_with("\nNo regressions.\n"), "{text}");
        let express = row(&text, "expressjs/express");
        assert!(express.contains("2 -> 0 (-2)"), "{text}");
        assert!(express.contains("0 -> 2 (+2)"), "{text}");
        assert!(express.ends_with("better"), "{text}");
        let nest = row(&text, "nestjs/nest");
        assert!(nest.contains("0 -> 3 (+3)"), "{text}");
        assert!(nest.ends_with("same"), "{text}");
        let doc = cmp.to_json();
        assert_eq!(doc["regression"], false);
        assert_eq!(doc["regressions"], json!([]));
        let nest = doc["repos"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["repo"] == "nestjs/nest")
            .unwrap();
        assert_eq!(nest["old"]["caught_breaks"], 0);
        assert_eq!(nest["new"]["caught_breaks"], 3);
        assert_eq!(
            run(args("old.json", "caught-breaks.json", false)).unwrap(),
            ExitCode::SUCCESS
        );
        // A rise in caught breaks with `added` unchanged is no regression
        // either, also for a single `yonk bench --json` document.
        let single = |caught: u64| {
            Run::from_json(&json!({
                "summary": {"conflicts_added": 0, "conflicts_removed": 1, "caught_breaks": caught},
            }))
            .unwrap()
        };
        let cmp = compare(&single(0), &single(4));
        assert_eq!(cmp.exit_code(), 0);
        assert_eq!(cmp.repos[0].new.as_ref().unwrap().caught_breaks, 4);
    }

    /// `clean_merges_refused` is read from both input shapes (0 when
    /// absent), shown in the table and the JSON, and never a regression on
    /// its own: it is part of `added`, which is.
    #[test]
    fn clean_merges_refused_are_shown_not_judged() {
        let multi = |added: u64, refused: Option<u64>| {
            let mut r = json!({"repo": "a/b", "added": added, "removed": 5});
            if let Some(n) = refused {
                r["clean_merges_refused"] = json!(n);
            }
            Run::from_json(&json!({"repos": [r]})).unwrap()
        };
        let old = multi(2, None);
        assert_eq!(old.repos[0].clean_merges_refused, 0);
        // Same `added`, more of it refused clean: same, exit 0.
        let cmp = compare(&old, &multi(2, Some(2)));
        assert_eq!(cmp.exit_code(), 0);
        let text = cmp.render_text();
        assert!(text.starts_with("REPO "), "{text}");
        assert!(
            text.lines().next().unwrap().contains("REFUSED CLEAN"),
            "{text}"
        );
        let r = row(&text, "a/b");
        assert!(r.contains("0 -> 2 (+2)"), "{text}");
        assert!(r.ends_with("same"), "{text}");
        let doc = cmp.to_json();
        assert_eq!(doc["repos"][0]["old"]["clean_merges_refused"], 0);
        assert_eq!(doc["repos"][0]["new"]["clean_merges_refused"], 2);
        // `added` rising is still the regression, refused clean or not.
        let cmp = compare(&old, &multi(3, Some(3)));
        assert_eq!(cmp.exit_code(), 1);
        assert_eq!(cmp.to_json()["regressions"][0]["kind"], "added_rose");
        // A single `yonk bench --json` document.
        let single = Run::from_json(&json!({
            "summary": {"conflicts_added": 1, "conflicts_removed": 1, "clean_merges_refused": 1},
        }))
        .unwrap();
        assert_eq!(single.repos[0].clean_merges_refused, 1);
    }

    #[test]
    fn a_single_bench_json_document_is_read_as_one_repo() {
        let doc = json!({
            "version": 1,
            "summary": {"merges": 10, "conflicts_added": 2, "conflicts_removed": 3},
            "merges": [],
        });
        let run = Run::from_json(&doc).unwrap();
        assert_eq!(run.repos.len(), 1);
        assert_eq!(run.repos[0].repo, ".");
        assert_eq!((run.repos[0].added, run.repos[0].removed), (2, 3));
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        for doc in [
            json!({}),
            json!({"repos": 3}),
            json!({"repos": [{"repo": "a"}]}),
            json!({"repos": [{"repo": "a", "added": -1, "removed": 0}]}),
            json!({"repos": [{"repo": "a", "added": 0, "removed": 0}, {"repo": "a", "added": 0, "removed": 0}]}),
            json!({"repos": [], "false_clean_merges_known": [{"repo": "a"}]}),
            json!({"repos": [{"repo": "a", "added": 0, "removed": 0, "caught_breaks": -1}]}),
            json!({"repos": [{"repo": "a", "added": 0, "removed": 0, "clean_merges_refused": "x"}]}),
        ] {
            assert!(Run::from_json(&doc).is_err(), "{doc}");
        }
        assert!(run(args("old.json", "does-not-exist.json", false)).is_err());
    }

    #[test]
    fn a_changed_head_is_noted() {
        let mut new = load("old.json");
        new.repos[0].head = Some("ffffffffff".into());
        let text = compare(&load("old.json"), &new).render_text();
        assert!(
            text.contains("note: expressjs/express: head 43fca52d28 -> ffffffffff"),
            "{text}"
        );
    }
}
