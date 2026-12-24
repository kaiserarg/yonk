//! `yonk check --base <ref> --head <ref>`: run the semantic checks on a PR
//! merged onto its base. Bead yonk-5we.5; the GitHub Action in `action/`
//! runs it on every PR. `check.rs` owns the command and hands over here when
//! `--base` or `--head` is given.
//!
//! It merges `head` into `base` the way the yonk merge driver would, file by
//! file, and runs [`yonk_core::checks::check_merge`] over every file the
//! merge changes (a changelog with the side order the driver would learn
//! from `base`'s past merges, [`crate::changelog_order::order_at`]). It
//! prints the findings as text, GitHub Actions annotations (`--format
//! github`) or JSON (`--format json`, or `--json`).
//!
//! `--history <N>` replays this over past changes (`check_history.rs`).
//!
//! The merge runs in memory on blobs read straight from the object database
//! (`git diff --raw` + one `git cat-file --batch`), not in a checked-out
//! worktree: the user's working tree, index, config and refs are never
//! touched, nothing needs cleaning up, and no merge driver has to be
//! registered. The result is the same as checking out `base` in a temp
//! worktree and running `git merge head` with yonk as the merge driver.
//!
//! Exit codes match the merge-commit mode of `yonk check`: 0 no break found,
//! 2 a broken reference or duplicate definition was found (with `--strict`,
//! any finding), 1 on error (bad refs, not a repository). Files the merge
//! leaves in conflict are listed but not checked: a conflict already demands
//! a human.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Args, ValueEnum};
use yonk_core::checks::{check_merge_in, FileVersions, Finding, FindingKind};
use yonk_core::merge::merge_files_report;
use yonk_core::structured::changelog::with_side_order;
use yonk_core::{MergeOptions, MergeOutcome};

use crate::gitread::{cat_blobs, commit, diff_raw, git, Renames};

/// Exit code when the check found a break (same as merge-commit mode).
const EXIT_FOUND: u8 = 2;
/// Exit code on error (same as merge-commit mode).
const EXIT_ERROR: u8 = 1;

/// The PR-mode flags of `yonk check`, flattened into `check::CheckArgs`.
#[derive(Args, Debug, Default)]
pub struct PrArgs {
    /// PR mode: the branch the PR merges into (its target), e.g. `origin/main`.
    /// Merges `--head` onto it in memory and checks the result.
    #[arg(long, requires = "head", conflicts_with = "rev")]
    pub base: Option<String>,
    /// PR mode: the PR's head commit or branch.
    #[arg(long, requires = "base", conflicts_with = "rev")]
    pub head: Option<String>,
    /// PR mode output format (`--json` is the same as `--format json`).
    #[arg(long, value_enum, requires = "base", conflicts_with = "json")]
    pub format: Option<Format>,
    /// PR mode: the repository to check (default: the current directory).
    #[arg(long, short = 'C', requires = "base")]
    pub repo: Option<PathBuf>,
    /// Replay the last N merged changes of `HEAD` and list the ones with a
    /// break, and how many were checked, skipped or failed to run. A squashed
    /// change needs its pull request's head (`refs/pull/N/head`) in the clone.
    #[arg(
        long,
        value_name = "N",
        conflicts_with_all = ["rev", "base", "head", "format", "fix", "onto", "from", "hook"]
    )]
    pub history: Option<u32>,
}

impl PrArgs {
    /// Whether PR mode (or `--history`, which replays it) was asked for.
    pub fn active(&self) -> bool {
        self.base.is_some() || self.head.is_some() || self.history.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// One line per finding.
    Text,
    /// GitHub Actions workflow commands (`::warning file=...::...`).
    Github,
    /// A JSON object with `findings`, `conflicts`, `files` and `clear`.
    Json,
}

/// Run PR mode. Errors are reported here and exit 1 (main maps errors to 2,
/// which this command reserves for findings).
pub fn run(pr: &PrArgs, strict: bool, json: bool) -> Result<ExitCode> {
    if let Some(n) = pr.history {
        return crate::check_history::run(n, pr.repo.as_deref(), strict, json);
    }
    let format = if json {
        Format::Json
    } else {
        pr.format.unwrap_or(Format::Text)
    };
    let result = (|| -> Result<Report> {
        let (Some(base), Some(head)) = (&pr.base, &pr.head) else {
            bail!("PR mode needs both --base and --head");
        };
        let repo = match &pr.repo {
            Some(p) => p.clone(),
            None => std::env::current_dir().context("reading the current directory")?,
        };
        check_refs(&repo, base, head)
    })();
    match result {
        Ok(report) => {
            let mut out = std::io::stdout().lock();
            render(&report, format, strict, &mut out)?;
            out.flush()?;
            Ok(ExitCode::from(if report.breaks(strict) {
                EXIT_FOUND
            } else {
                0
            }))
        }
        Err(err) => Ok(crate::capabilities::report_error(
            "yonk check",
            &err,
            json,
            EXIT_ERROR,
        )),
    }
}

/// What `yonk check` found.
#[derive(Debug, Default)]
pub struct Report {
    pub findings: Vec<Located>,
    /// Paths the merge leaves in conflict (not checked).
    pub conflicts: Vec<String>,
    /// Number of files the merge changes relative to the merge base.
    pub files: usize,
}

impl Report {
    /// Whether the findings count as a break: any finding but a both-edited
    /// one, or any finding at all with `strict`.
    pub fn breaks(&self, strict: bool) -> bool {
        self.findings
            .iter()
            .any(|l| strict || l.finding.kind != FindingKind::BothEdited)
    }
}

/// A finding plus a best-effort 1-based line in the merged file.
#[derive(Debug)]
pub struct Located {
    pub finding: Finding,
    pub line: Option<usize>,
}

/// One path's blob ids: merge base, base side, head side. `None` = absent.
#[derive(Debug, Default, Clone)]
struct Blobs {
    ancestor: Option<String>,
    base: Option<String>,
    head: Option<String>,
}

/// Merge `head` into `base` in memory and run the semantic checks.
pub fn check_refs(repo: &Path, base: &str, head: &str) -> Result<Report> {
    let base_c = commit(repo, base)?;
    let head_c = commit(repo, head)?;
    let ancestor = git(repo, &["merge-base", &base_c, &head_c])
        .with_context(|| format!("`{base}` and `{head}` have no common ancestor"))?;
    let ancestor = ancestor.trim().to_string();

    // Path -> blobs. A path changed on only one side keeps the ancestor's
    // blob on the other.
    let mut paths: BTreeMap<String, Blobs> = BTreeMap::new();
    for (side_is_base, side) in [(true, &base_c), (false, &head_c)] {
        for entry in diff_raw(repo, &ancestor, side, Renames::Off)? {
            let b = paths.entry(entry.path).or_insert_with(|| Blobs {
                ancestor: entry.old.clone(),
                base: entry.old.clone(),
                head: entry.old.clone(),
            });
            if side_is_base {
                b.base = entry.new;
            } else {
                b.head = entry.new;
            }
        }
    }

    let mut ids: Vec<&str> = paths
        .values()
        .flat_map(|b| [&b.ancestor, &b.base, &b.head])
        .filter_map(|id| id.as_deref())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let blobs = cat_blobs(repo, &ids)?;
    let text = |id: &Option<String>| -> Option<&str> {
        match id {
            None => Some(""),
            Some(id) => blobs.get(id.as_str()).and_then(|b| b.as_deref()),
        }
    };

    // (path, base, ours, theirs, merged): ours = base branch, theirs = head.
    let mut merged_files: Vec<(&str, &str, &str, &str, String)> = Vec::new();
    let mut report = Report::default();
    for (path, b) in &paths {
        let changed = |id: &Option<String>| id != &b.ancestor;
        let (Some(anc), Some(ours), Some(theirs)) =
            (text(&b.ancestor), text(&b.base), text(&b.head))
        else {
            // Binary or not UTF-8: nothing to check, but two different
            // changes can't be merged.
            if changed(&b.base) && changed(&b.head) && b.base != b.head {
                report.files += 1;
                report.conflicts.push(path.clone());
            }
            continue;
        };
        report.files += 1;
        let merged = if !changed(&b.head) || b.base == b.head {
            ours.to_string()
        } else if !changed(&b.base) {
            theirs.to_string()
        } else if b.ancestor.is_some() && (b.base.is_none() || b.head.is_none()) {
            // Modified on one side, deleted on the other.
            report.conflicts.push(path.clone());
            continue;
        } else {
            match merge_text(repo, &base_c, path, anc, ours, theirs) {
                Some(m) => m,
                None => {
                    report.conflicts.push(path.clone());
                    continue;
                }
            }
        };
        merged_files.push((path, anc, ours, theirs, merged));
    }

    let versions: Vec<FileVersions> = merged_files
        .iter()
        .map(|(path, base, ours, theirs, merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let merged_by_path: HashMap<&str, &str> = merged_files
        .iter()
        .map(|(p, _, _, _, m)| (*p, m.as_str()))
        .collect();
    // Files neither side changed (a `go.mod`) come from the base's tree;
    // a changed one left out above (conflicted, binary) is not read.
    let tree = crate::gitread::TreeFiles {
        repo,
        rev: &base_c,
        skip: &|p| paths.contains_key(p),
    };
    report.findings = check_merge_in(&versions, &tree)
        .into_iter()
        .map(|finding| {
            let line = finding
                .path
                .as_deref()
                .and_then(|p| merged_by_path.get(p))
                .and_then(|text| find_line(text, &finding));
            Located { finding, line }
        })
        .collect();
    Ok(report)
}

/// Merge one file like the yonk merge driver run with `into` checked out:
/// entity merge, falling back to the line merge on any error, and a
/// changelog's side order learned from `into`'s past merges (bead
/// yonk-72w9). `None` when conflicts remain.
fn merge_text(
    repo: &Path,
    into: &str,
    path: &str,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Option<String> {
    let file = Path::new(path);
    let order = crate::changelog_order::order_at(repo, into, file, base, ours, theirs);
    with_side_order(order, || merge_text_with(file, base, ours, theirs))
}

/// [`merge_text`] under the side order in effect.
fn merge_text_with(path: &Path, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files_report(path, base, ours, theirs, &opts) {
        Ok(r) => match r.outcome {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        },
        Err(_) => {
            // Fallback is sacred.
            let m = yonk_core::line::merge_lines(base, ours, theirs, &Default::default());
            m.is_clean().then_some(m.text)
        }
    }
}

/// Best-effort line for an annotation: the first whole-word occurrence of the
/// finding's plain symbol name in the merged file.
fn find_line(text: &str, f: &Finding) -> Option<usize> {
    let name = f.symbol.rsplit('.').next().unwrap_or(&f.symbol);
    let name = name
        .strip_prefix("get ")
        .or_else(|| name.strip_prefix("set "))
        .unwrap_or(name);
    if name.is_empty() {
        return None;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let (i, _) = text.match_indices(name).find(|(i, _)| {
        let before = text[..*i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })?;
    Some(text[..i].bytes().filter(|&b| b == b'\n').count() + 1)
}

/// Write the report in `format`.
pub fn render(report: &Report, format: Format, strict: bool, out: &mut dyn Write) -> Result<()> {
    match format {
        Format::Text => {
            render_rows(report, out)?;
            writeln!(
                out,
                "yonk check: {} finding{} in {} changed file{}, {} conflicted",
                report.findings.len(),
                plural(report.findings.len()),
                report.files,
                plural(report.files),
                report.conflicts.len(),
            )?;
        }
        Format::Github => {
            for l in &report.findings {
                let f = &l.finding;
                let mut props = Vec::new();
                if let Some(p) = &f.path {
                    props.push(format!("file={}", escape_property(p)));
                    if let Some(n) = l.line {
                        props.push(format!("line={n}"));
                    }
                }
                props.push(format!(
                    "title={}",
                    escape_property(&format!("yonk: {}", title(f.kind)))
                ));
                writeln!(
                    out,
                    "::warning {}::{}",
                    props.join(","),
                    escape_data(&f.message)
                )?;
            }
            for p in &report.conflicts {
                writeln!(
                    out,
                    "::notice file={},title={}::{}",
                    escape_property(p),
                    escape_property("yonk: merge conflict"),
                    escape_data("merging this PR onto its base leaves conflicts in this file")
                )?;
            }
            writeln!(
                out,
                "yonk check: {} finding{}, {} conflicted file{}",
                report.findings.len(),
                plural(report.findings.len()),
                report.conflicts.len(),
                plural(report.conflicts.len()),
            )?;
        }
        Format::Json => {
            let findings: Vec<serde_json::Value> = report
                .findings
                .iter()
                .map(finding_json)
                .collect::<Result<_, serde_json::Error>>()?;
            let doc = serde_json::json!({
                "findings": findings,
                "conflicts": report.conflicts,
                "files": report.files,
                "clear": !report.breaks(strict),
            });
            let doc = crate::json_out::stamp("check", doc);
            writeln!(out, "{}", serde_json::to_string_pretty(&doc)?)?;
        }
    }
    Ok(())
}

/// The text format's lines, without the closing count: one per finding, then
/// one per conflicted file.
pub(crate) fn render_rows(report: &Report, out: &mut dyn Write) -> Result<()> {
    for l in &report.findings {
        let f = &l.finding;
        match (f.path.as_deref().map(one_line), l.line) {
            (Some(p), Some(n)) => write!(out, "{p}:{n}: ")?,
            (Some(p), None) => write!(out, "{p}: ")?,
            _ => {}
        }
        writeln!(out, "{}: {}", f.kind.label(), one_line(&f.message))?;
    }
    for p in &report.conflicts {
        writeln!(
            out,
            "{}: conflict: the merge leaves conflicts here; not checked",
            one_line(p)
        )?;
    }
    Ok(())
}

/// A finding as the JSON format shows it.
pub(crate) fn finding_json(l: &Located) -> Result<serde_json::Value, serde_json::Error> {
    let mut v = serde_json::to_value(&l.finding)?;
    if let serde_json::Value::Object(m) = &mut v {
        m.insert("line".into(), l.line.into());
    }
    Ok(v)
}

fn title(kind: FindingKind) -> &'static str {
    match kind {
        FindingKind::BrokenReference => "broken reference",
        FindingKind::DuplicateDefinition => "duplicate definition",
        FindingKind::BothEdited => "both sides edited",
        FindingKind::ArityMismatch => "argument count mismatch",
        // Also a match missing a variant, or a type missing a method.
        FindingKind::MissingField => "code out of step with a changed type",
        FindingKind::LockfileMismatch => "lockfile out of step with package.json",
        FindingKind::PinMismatch => "pins out of step across files",
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// Show line breaks as `\r` and `\n`, so that a path or message holding one
/// stays on its line of the text format.
pub(crate) fn one_line(s: &str) -> String {
    s.replace('\r', "\\r").replace('\n', "\\n")
}

/// Escape a workflow-command message.
fn escape_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// Escape a workflow-command property value.
fn escape_property(s: &str) -> String {
    escape_data(s).replace(':', "%3A").replace(',', "%2C")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            static N: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "yonk-check-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A fixture repo with isolated git config.
    struct Repo(TempDir);

    impl Repo {
        fn new(tag: &str) -> Repo {
            let r = Repo(TempDir::new(tag));
            r.git(&["init", "-q", "-b", "main"]);
            r
        }

        fn path(&self) -> &Path {
            &self.0 .0
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(self.path())
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .expect("git runs");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap()
        }

        /// Write files (empty content deletes) and commit everything.
        fn commit(&self, msg: &str, files: &[(&str, &str)]) {
            for (p, text) in files {
                let full = self.path().join(p);
                if text.is_empty() {
                    let _ = std::fs::remove_file(&full);
                } else {
                    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                    std::fs::write(&full, text).unwrap();
                }
            }
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
        }

        /// Write one file's raw bytes (`None` deletes it) and commit.
        fn commit_bytes(&self, msg: &str, path: &str, bytes: Option<&[u8]>) {
            let full = self.path().join(path);
            match bytes {
                Some(b) => std::fs::write(&full, b).unwrap(),
                None => std::fs::remove_file(&full).unwrap(),
            }
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", msg]);
        }
    }

    const UTIL: &str = "def foo():\n    return 1\n";
    const APP: &str = "from util import *\n\n\ndef main():\n    return 0\n";

    /// main renames `foo` to `bar`; the PR branch adds a call to `foo`.
    fn rename_plus_call() -> Repo {
        let r = Repo::new("rename");
        r.commit("init", &[("util.py", UTIL), ("app.py", APP)]);
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit(
            "call foo",
            &[(
                "app.py",
                "from util import *\n\n\ndef main():\n    return foo()\n",
            )],
        );
        r.git(&["checkout", "-q", "main"]);
        r.commit("rename foo", &[("util.py", "def bar():\n    return 1\n")]);
        r
    }

    #[test]
    fn rename_plus_call_pr_produces_a_finding() {
        let r = rename_plus_call();
        let report = check_refs(r.path(), "main", "pr").unwrap();
        assert!(report.conflicts.is_empty(), "{report:?}");
        assert_eq!(report.files, 2);
        let [l] = &report.findings[..] else {
            panic!("expected one finding, got {report:#?}");
        };
        assert_eq!(l.finding.kind, FindingKind::BrokenReference);
        assert_eq!(l.finding.symbol, "foo");
        assert_eq!(l.finding.path.as_deref(), Some("app.py"));
        assert_eq!(l.line, Some(5));

        // Nothing in the repo was touched.
        assert_eq!(r.git(&["status", "--porcelain"]), "");
        assert_eq!(r.git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "main");
    }

    #[test]
    fn clean_pr_produces_no_findings() {
        let r = Repo::new("clean");
        r.commit("init", &[("util.py", UTIL), ("app.py", APP)]);
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit(
            "add helper",
            &[(
                "app.py",
                "from util import *\n\n\ndef main():\n    return 0\n\n\ndef helper():\n    return 2\n",
            )],
        );
        r.git(&["checkout", "-q", "main"]);
        r.commit(
            "edit foo",
            &[
                ("util.py", "def foo():\n    return 42\n"),
                ("README", "hi\n"),
            ],
        );
        let report = check_refs(r.path(), "main", "pr").unwrap();
        assert!(report.findings.is_empty(), "{report:#?}");
        assert!(report.conflicts.is_empty());
        assert_eq!(report.files, 3);

        let mut out = Vec::new();
        render(&report, Format::Github, false, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(!out.contains("::warning"), "{out}");
    }

    #[test]
    fn pr_already_on_base_has_nothing_to_check() {
        let r = Repo::new("same");
        r.commit("init", &[("util.py", UTIL)]);
        let report = check_refs(r.path(), "main", "main").unwrap();
        assert_eq!(report.files, 0);
        assert!(report.findings.is_empty());
    }

    #[test]
    fn conflicts_are_listed_not_checked() {
        let r = Repo::new("conflict");
        r.commit("init", &[("util.py", UTIL), ("notes.txt", "a\n")]);
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit(
            "pr",
            &[
                ("notes.txt", "b\n"),
                ("util.py", "def foo():\n    return 3\n"),
            ],
        );
        r.git(&["checkout", "-q", "main"]);
        r.commit(
            "main",
            &[("notes.txt", "c\n"), ("util.py", "")], // util.py deleted
        );
        let report = check_refs(r.path(), "main", "pr").unwrap();
        assert_eq!(report.conflicts, vec!["notes.txt", "util.py"]);
        assert!(report.findings.is_empty());
    }

    #[test]
    fn both_sides_merged_entity_by_entity_then_checked() {
        // Both branches edit util.py: main renames foo, the PR adds a
        // function that mentions foo as an attribute of a module, which may
        // be this file. The merge is clean, and the check must see the merged
        // text. (A new call or read of foo conflicts in the
        // merge itself: beads yonk-pxp6, yonk-1a81 and yonk-7l79.)
        let r = Repo::new("both");
        r.commit("init", &[("util.py", UTIL)]);
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit(
            "pr",
            &[(
                "util.py",
                "def foo():\n    return 1\n\n\ndef handlers():\n    import h\n    return [h.foo]\n",
            )],
        );
        r.git(&["checkout", "-q", "main"]);
        r.commit("main", &[("util.py", "def bar():\n    return 1\n")]);
        let report = check_refs(r.path(), "main", "pr").unwrap();
        assert!(report.conflicts.is_empty(), "{report:#?}");
        assert!(
            report.findings.iter().any(
                |l| l.finding.kind == FindingKind::BrokenReference && l.finding.symbol == "foo"
            ),
            "{report:#?}"
        );
    }

    #[test]
    fn bad_refs_are_errors_not_panics() {
        let r = Repo::new("bad");
        r.commit("init", &[("a.py", UTIL)]);
        assert!(check_refs(r.path(), "main", "nope").is_err());
        assert!(check_refs(r.path(), "--all", "main").is_err());
        let not_repo = TempDir::new("notrepo");
        assert!(check_refs(&not_repo.0, "main", "main").is_err());
    }

    #[test]
    fn binary_files_are_skipped() {
        let r = Repo::new("binary");
        r.commit("init", &[("a.py", UTIL)]);
        std::fs::write(r.path().join("blob.bin"), [0xff, 0xfe, 0, 1]).unwrap();
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "bin"]);
        let report = check_refs(r.path(), "main", "pr").unwrap();
        assert_eq!(report.files, 0);
    }

    // Not UTF-8, and different from each other.
    const BIN_A: &[u8] = &[0xff, 0xfe, 0, 1];
    const BIN_B: &[u8] = &[0xff, 0xfe, 0, 2];
    const BIN_C: &[u8] = &[0xff, 0xfe, 0, 3];

    /// `blob.bin` at the merge base, on `main` and on `pr` (`None` = absent).
    type Sides = [Option<&'static [u8]>; 3];

    /// A repo whose `main` and `pr` hold `blob.bin` as `sides` says.
    fn diverge(tag: &str, [ancestor, base, head]: Sides) -> Repo {
        let r = Repo::new(tag);
        r.commit("init", &[("a.py", UTIL)]);
        if ancestor.is_some() {
            r.commit_bytes("blob", "blob.bin", ancestor);
        }
        r.git(&["checkout", "-q", "-b", "pr"]);
        if head != ancestor {
            r.commit_bytes("pr", "blob.bin", head);
        }
        r.git(&["checkout", "-q", "main"]);
        if base != ancestor {
            r.commit_bytes("main", "blob.bin", base);
        }
        r
    }

    fn rendered(report: &Report, format: Format) -> String {
        let mut out = Vec::new();
        render(report, format, false, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn binary_changed_on_both_sides_is_a_conflict() {
        let rows: [(&str, Sides); 6] = [
            ("both change", [Some(BIN_A), Some(BIN_B), Some(BIN_C)]),
            ("head deletes", [Some(BIN_A), Some(BIN_B), None]),
            ("base deletes", [Some(BIN_A), None, Some(BIN_B)]),
            ("both add", [None, Some(BIN_A), Some(BIN_B)]),
            (
                "latin-1 text, edits apart",
                [
                    Some(b"caf\xe9\n1\n2\n3\n4\nend\n"),
                    Some(b"caf\xe9s\n1\n2\n3\n4\nend\n"),
                    Some(b"caf\xe9\n1\n2\n3\n4\nfin\n"),
                ],
            ),
            (
                "text against binary",
                [Some(b"one\n"), Some(b"two\n"), Some(BIN_A)],
            ),
        ];
        for (name, sides) in rows {
            let r = diverge("bin-conflict", sides);
            let report = check_refs(r.path(), "main", "pr").unwrap();
            assert_eq!(report.conflicts, vec!["blob.bin"], "{name}");
            assert_eq!(report.files, 1, "{name}");
            assert!(report.findings.is_empty(), "{name}: {report:#?}");
        }
    }

    #[test]
    fn binary_conflict_is_rendered() {
        let r = diverge("bin-render", [Some(BIN_A), Some(BIN_B), Some(BIN_C)]);
        let report = check_refs(r.path(), "main", "pr").unwrap();
        let text = rendered(&report, Format::Text);
        assert!(text.contains("blob.bin: conflict:"), "{text}");
        assert!(text.contains("1 conflicted"), "{text}");
        let json: serde_json::Value =
            serde_json::from_str(&rendered(&report, Format::Json)).unwrap();
        assert_eq!(json["conflicts"], serde_json::json!(["blob.bin"]));
    }

    #[test]
    fn binary_without_two_different_changes_is_clear() {
        let rows: [(&str, Sides); 6] = [
            ("base only", [Some(BIN_A), Some(BIN_B), Some(BIN_A)]),
            ("head only", [Some(BIN_A), Some(BIN_A), Some(BIN_B)]),
            ("base deletes", [Some(BIN_A), None, Some(BIN_A)]),
            ("head deletes", [Some(BIN_A), Some(BIN_A), None]),
            ("same change", [Some(BIN_A), Some(BIN_B), Some(BIN_B)]),
            ("same add", [None, Some(BIN_A), Some(BIN_A)]),
        ];
        for (name, sides) in rows {
            let r = diverge("bin-clear", sides);
            let report = check_refs(r.path(), "main", "pr").unwrap();
            assert!(report.conflicts.is_empty(), "{name}: {report:#?}");
            assert_eq!(report.files, 0, "{name}");
            let json: serde_json::Value =
                serde_json::from_str(&rendered(&report, Format::Json)).unwrap();
            assert_eq!(json["clear"], true, "{name}");
        }
    }

    #[test]
    fn formats() {
        let r = rename_plus_call();
        let report = check_refs(r.path(), "main", "pr").unwrap();
        let render_to = |f| {
            let mut out = Vec::new();
            render(&report, f, false, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let text = render_to(Format::Text);
        assert!(
            text.starts_with("app.py:5: broken-reference: `foo`"),
            "{text}"
        );
        let gh = render_to(Format::Github);
        assert!(
            gh.starts_with(
                "::warning file=app.py,line=5,title=yonk%3A broken reference::`foo` was renamed"
            ),
            "{gh}"
        );
        let json: serde_json::Value = serde_json::from_str(&render_to(Format::Json)).unwrap();
        assert_eq!(json["findings"][0]["symbol"], "foo");
        assert_eq!(json["findings"][0]["kind"], "broken-reference");
        assert_eq!(json["findings"][0]["line"], 5);
    }

    #[test]
    fn missing_field_title_fits_every_cause() {
        // (cause, type, src/m.rs before, src/m.rs on main, what the PR adds)
        let rows = [
            (
                "match",
                "E",
                "pub enum E {\n    A,\n    B,\n}\n",
                "pub enum E {\n    A,\n    B,\n    C,\n}\n",
                "\nfn h(e: E) -> u8 {\n    match e {\n        E::A => 1,\n        E::B => 2,\n    }\n}\n",
            ),
            (
                "struct-literal",
                "P",
                "pub struct P {\n    pub a: u8,\n}\n",
                "pub struct P {\n    pub a: u8,\n    pub b: u8,\n}\n",
                "\nfn h() -> P {\n    P { a: 1 }\n}\n",
            ),
        ];
        for (cause, ty, before, after, added) in rows {
            let user = format!("use crate::m::{ty};\n\nfn pad() {{\n    one();\n}}\n");
            let r = Repo::new(&format!("missing-field-{cause}"));
            r.commit("base", &[("src/m.rs", before), ("src/n.rs", &user)]);
            r.git(&["checkout", "-q", "-b", "pr"]);
            r.commit("use", &[("src/n.rs", &format!("{user}{added}"))]);
            r.git(&["checkout", "-q", "main"]);
            r.commit("change type", &[("src/m.rs", after)]);

            let report = check_refs(r.path(), "main", "pr").unwrap();
            assert!(report.conflicts.is_empty(), "{cause}: {report:?}");
            assert_eq!(report.findings.len(), 1, "{cause}: {report:?}");
            let found = &report.findings[0];
            assert_eq!(found.finding.kind, FindingKind::MissingField, "{cause}");
            assert_eq!(found.finding.path.as_deref(), Some("src/n.rs"), "{cause}");

            let gh = rendered(&report, Format::Github);
            assert!(
                gh.contains("title=yonk%3A code out of step with a changed type::"),
                "{cause}: {gh}"
            );
            // The label is a documented, stable name: only the title is reworded.
            let text = rendered(&report, Format::Text);
            assert!(text.contains("missing-field: "), "{cause}: {text}");
            let json: serde_json::Value =
                serde_json::from_str(&rendered(&report, Format::Json)).unwrap();
            assert_eq!(json["findings"][0]["kind"], "missing-field", "{cause}");
        }
    }

    #[test]
    fn workflow_command_escaping() {
        assert_eq!(escape_data("50%\r\nx"), "50%25%0D%0Ax");
        assert_eq!(escape_property("a:b,c"), "a%3Ab%2Cc");
    }

    /// Parse `yonk check <args>` the way the CLI does.
    fn parse(args: &[&str]) -> Result<crate::check::CheckArgs, clap::Error> {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            check: crate::check::CheckArgs,
        }
        let argv = std::iter::once("check").chain(args.iter().copied());
        Cli::try_parse_from(argv).map(|c| c.check)
    }

    #[test]
    fn pr_mode_flags_parse_and_conflict_with_merge_mode() {
        let a = parse(&["--base", "main", "--head", "pr", "--format", "github"]).unwrap();
        assert!(a.pr.active());
        assert_eq!(a.pr.format, Some(Format::Github));
        assert!(!parse(&[]).unwrap().pr.active());
        assert!(!parse(&["HEAD~1", "--json"]).unwrap().pr.active());
        for bad in [
            &["--base", "main"][..],
            &["--head", "pr"],
            &["HEAD", "--base", "main", "--head", "pr"],
            &[
                "--base", "main", "--head", "pr", "--json", "--format", "text",
            ],
            &["--format", "github"],
            &["--base", "main", "--head", "pr", "--format", "xml"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn exit_codes_match_merge_commit_mode() {
        let pr = |base: &str, head: &str, repo: &Path| PrArgs {
            base: Some(base.into()),
            head: Some(head.into()),
            format: None,
            repo: Some(repo.to_path_buf()),
            history: None,
        };
        let r = rename_plus_call();
        let broken = pr("main", "pr", r.path());
        assert_eq!(run(&broken, false, false).unwrap(), ExitCode::from(2));
        assert_eq!(run(&broken, false, true).unwrap(), ExitCode::from(2));
        let same = pr("main", "main", r.path());
        assert_eq!(run(&same, true, false).unwrap(), ExitCode::SUCCESS);
        let bad = pr("main", "nope", r.path());
        assert_eq!(run(&bad, false, false).unwrap(), ExitCode::from(1));
    }

    #[test]
    fn both_edited_breaks_only_with_strict() {
        let r = Repo::new("strict");
        r.commit("init", &[("util.py", UTIL)]);
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit(
            "pr",
            &[("util.py", "def foo():\n    x = 1\n    return 1\n")],
        );
        r.git(&["checkout", "-q", "main"]);
        r.commit(
            "main",
            &[("util.py", "def foo():\n    return 1\n    # done\n")],
        );
        let report = check_refs(r.path(), "main", "pr").unwrap();
        assert!(report.conflicts.is_empty(), "{report:#?}");
        assert!(
            !report.findings.is_empty()
                && report
                    .findings
                    .iter()
                    .all(|l| l.finding.kind == FindingKind::BothEdited),
            "{report:#?}"
        );
        assert!(!report.breaks(false));
        assert!(report.breaks(true));
        let mut out = Vec::new();
        render(&report, Format::Json, true, &mut out).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(json["clear"], false);
    }

    #[test]
    fn action_runs_yonk_check_with_annotations() {
        let action = include_str!("../../../action/action.yml");
        assert!(action.contains("yonk\" check") || action.contains("yonk check"));
        assert!(action.contains("--format github"));
        // Exit 2 means findings, not failure: the step must not abort on it
        // and must still fail on exit 1. GitHub runs `shell: bash` with `-e`,
        // so the step has to turn it off explicitly.
        assert!(
            action.contains("set +e -uo pipefail\n        out="),
            "{action}"
        );
        assert!(action.contains("\"$code\" -ne 2"), "{action}");
        assert!(action.contains("grep -q '^yonk check: '"), "{action}");
        let workflow = include_str!("../../../.github/workflows/yonk-check.yml");
        assert!(workflow.contains("uses: ./action"), "{workflow}");
    }

    #[test]
    fn changelog_side_order_is_learned_at_the_base() {
        use crate::changelog_order::fixture;
        // (past merges ours first, theirs first, want theirs new first)
        for (o, t, want) in [(0, 2, true), (2, 0, false), (0, 0, false)] {
            let dir = fixture::repo("check-changelog-order", o, t);
            let start = fixture::diverge(&dir);
            // HEAD elsewhere: PR mode learns from `--base`, not HEAD.
            fixture::git(&dir, &["checkout", "-q", "--detach", "main~1"]);
            let report = check_refs(&dir, "main", "pr").unwrap();
            assert!(report.conflicts.is_empty(), "{report:#?}");
            assert_eq!(report.files, 1);
            let add =
                |e: &str| start.replace("## Unreleased\n\n", &format!("## Unreleased\n\n- {e}\n"));
            let base = commit(&dir, "main").unwrap();
            let text = merge_text(
                &dir,
                &base,
                "CHANGELOG.md",
                &start,
                &add("ours new"),
                &add("theirs new"),
            )
            .expect("clean");
            assert_eq!(fixture::theirs_new_first(&text), want, "{o} {t}: {text}");
        }
    }
}

/// `render` shows every finding and conflict exactly once, whatever the
/// paths and messages hold.
#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };
    use serde_json::{json, Value};
    use std::cell::Cell;
    use yonk_core::checks::MergeSide;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    const KINDS: [FindingKind; 7] = [
        FindingKind::BrokenReference,
        FindingKind::DuplicateDefinition,
        FindingKind::BothEdited,
        FindingKind::ArityMismatch,
        FindingKind::MissingField,
        FindingKind::LockfileMismatch,
        FindingKind::PinMismatch,
    ];

    /// The kind's place in [`KINDS`]. Exhaustive, so that a new kind has to
    /// be added here and there.
    fn kind_index(kind: FindingKind) -> usize {
        match kind {
            FindingKind::BrokenReference => 0,
            FindingKind::DuplicateDefinition => 1,
            FindingKind::BothEdited => 2,
            FindingKind::ArityMismatch => 3,
            FindingKind::MissingField => 4,
            FindingKind::LockfileMismatch => 5,
            FindingKind::PinMismatch => 6,
        }
    }

    const FRAGMENTS: [&str; 21] = [
        "a",
        "src/",
        ".py",
        " ",
        "%",
        "%0A",
        "%25",
        "%3A",
        ",",
        ":",
        "::",
        "=",
        "\"",
        "\n",
        "\r",
        "\r\n",
        "\n::error file=x::y",
        "\nyonk check: ",
        "é",
        "日本",
        "\u{2028}",
    ];

    fn text() -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(&FRAGMENTS[..]), 1..6)
            .prop_map(|parts| parts.concat())
    }

    fn located() -> impl Strategy<Value = Located> {
        (
            prop::option::weighted(0.8, text()),
            prop::sample::select(&KINDS[..]),
            text(),
            prop::option::of(prop::sample::select(
                &[MergeSide::Ours, MergeSide::Theirs][..],
            )),
            text(),
            prop::option::of(1usize..=9999),
        )
            .prop_map(|(path, kind, symbol, side, message, line)| Located {
                finding: Finding {
                    path,
                    kind,
                    symbol,
                    side,
                    message,
                },
                line,
            })
    }

    fn reports() -> impl Strategy<Value = Report> {
        (
            prop::collection::vec(located(), 0..6),
            prop::collection::vec(text(), 0..4),
            0usize..50,
            // Otherwise a report with findings but no break is rare.
            prop::bool::weighted(0.2),
        )
            .prop_map(|(mut findings, conflicts, files, only_both_edited)| {
                if only_both_edited {
                    for l in &mut findings {
                        l.finding.kind = FindingKind::BothEdited;
                    }
                }
                Report {
                    findings,
                    conflicts,
                    files,
                }
            })
    }

    fn rendered(report: &Report, format: Format, strict: bool) -> String {
        let mut out = Vec::new();
        render(report, format, strict, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// The output's lines, a lone `\r` ending one too: a runner or terminal
    /// may treat it so.
    fn lines(out: &str) -> Vec<&str> {
        out.strip_suffix('\n')
            .expect("the output ends in a line break")
            .split(['\n', '\r'])
            .collect()
    }

    fn has_break(s: &str) -> bool {
        s.contains(['\n', '\r'])
    }

    /// What the text format shows for `s`.
    fn shown(s: &str) -> String {
        s.chars()
            .map(|c| match c {
                '\n' => "\\n".to_string(),
                '\r' => "\\r".to_string(),
                c => c.to_string(),
            })
            .collect()
    }

    /// Undo GitHub's escapes in one pass. `None` if a `%` starts no known one.
    fn decode(s: &str, escapes: &[(&str, char)]) -> Option<String> {
        let mut pieces = s.split('%');
        let mut out = pieces.next()?.to_string();
        for piece in pieces {
            let (rest, c) = escapes
                .iter()
                .find_map(|(code, c)| Some((piece.strip_prefix(code)?, *c)))?;
            out.push(c);
            out.push_str(rest);
        }
        Some(out)
    }

    const DATA: [(&str, char); 3] = [("25", '%'), ("0D", '\r'), ("0A", '\n')];
    const PROPERTY: [(&str, char); 5] = [
        ("25", '%'),
        ("0D", '\r'),
        ("0A", '\n'),
        ("3A", ':'),
        ("2C", ','),
    ];

    #[derive(Debug, PartialEq)]
    struct Command {
        name: String,
        props: Vec<(String, String)>,
        data: String,
    }

    /// Parse one `::name key=value,...::data` line. `None` if malformed.
    fn command(line: &str) -> Option<Command> {
        let (head, data) = line.strip_prefix("::")?.split_once("::")?;
        let (name, props) = head.split_once(' ')?;
        let props = props
            .split(',')
            .map(|prop| {
                let (key, value) = prop.split_once('=')?;
                if value.contains(':') {
                    return None;
                }
                Some((key.to_string(), decode(value, &PROPERTY)?))
            })
            .collect::<Option<_>>()?;
        Some(Command {
            name: name.to_string(),
            props,
            data: decode(data, &DATA)?,
        })
    }

    type Check = Result<(), TestCaseError>;

    fn check_text(report: &Report) -> Check {
        let out = rendered(report, Format::Text, false);
        let lines = lines(&out);
        let (findings, conflicts) = (report.findings.len(), report.conflicts.len());
        prop_assert_eq!(lines.len(), findings + conflicts + 1, "{}", out);
        for (l, line) in report.findings.iter().zip(&lines) {
            let f = &l.finding;
            let place = match (&f.path, l.line) {
                (Some(p), Some(n)) => format!("{}:{n}: ", shown(p)),
                (Some(p), None) => format!("{}: ", shown(p)),
                (None, _) => String::new(),
            };
            let want = format!("{place}{}: {}", f.kind.label(), shown(&f.message));
            prop_assert_eq!(*line, want);
        }
        for (p, line) in report.conflicts.iter().zip(&lines[findings..]) {
            let want = format!("{}: conflict: ", shown(p));
            prop_assert!(line.starts_with(&want), "{:?} for {:?}", line, p);
        }
        let summary = lines[findings + conflicts];
        let numbers: Vec<usize> = summary
            .split(' ')
            .filter_map(|word| word.parse().ok())
            .collect();
        prop_assert!(summary.starts_with("yonk check: "), "{}", summary);
        prop_assert_eq!(numbers, [findings, report.files, conflicts]);
        Ok(())
    }

    fn check_github(report: &Report) -> Check {
        let out = rendered(report, Format::Github, false);
        let lines = lines(&out);
        let (findings, conflicts) = (report.findings.len(), report.conflicts.len());
        prop_assert_eq!(lines.len(), findings + conflicts + 1, "{}", out);
        let commands = lines
            .iter()
            .filter(|line| line.trim_start().starts_with("::"))
            .count();
        prop_assert_eq!(commands, findings + conflicts, "{}", out);
        prop_assert!(lines[findings + conflicts].starts_with("yonk check: "));

        let prop = |key: &str, value: String| (key.to_string(), value);
        for (l, line) in report.findings.iter().zip(&lines) {
            let f = &l.finding;
            let mut props = Vec::new();
            if let Some(p) = &f.path {
                props.push(prop("file", p.clone()));
                props.extend(l.line.map(|n| prop("line", n.to_string())));
            }
            props.push(prop("title", format!("yonk: {}", title(f.kind))));
            let want = Command {
                name: "warning".into(),
                props,
                data: f.message.clone(),
            };
            prop_assert_eq!(command(line), Some(want), "{}", line);
        }
        for (p, line) in report.conflicts.iter().zip(&lines[findings..]) {
            let Some(got) = command(line) else {
                return Err(TestCaseError::fail(format!("malformed: {line}")));
            };
            prop_assert_eq!(got.name, "notice");
            let files: Vec<_> = got.props.iter().filter(|(k, _)| k == "file").collect();
            prop_assert_eq!(files, [&prop("file", p.clone())]);
        }
        Ok(())
    }

    fn check_json(report: &Report, strict: bool) -> Check {
        let out = rendered(report, Format::Json, strict);
        let doc: Value =
            serde_json::from_str(&out).map_err(|e| TestCaseError::fail(format!("{e}: {out}")))?;
        let findings: Vec<Value> = report
            .findings
            .iter()
            .map(|l| {
                let f = &l.finding;
                json!({
                    "path": f.path,
                    "kind": f.kind.label(),
                    "symbol": f.symbol,
                    "side": f.side.map(|s| match s {
                        MergeSide::Ours => "ours",
                        MergeSide::Theirs => "theirs",
                    }),
                    "message": f.message,
                    "line": l.line,
                })
            })
            .collect();
        prop_assert_eq!(&doc["findings"], &Value::Array(findings));
        prop_assert_eq!(&doc["conflicts"], &json!(report.conflicts));
        prop_assert_eq!(&doc["files"], &json!(report.files));
        prop_assert_eq!(&doc["clear"], &json!(!report.breaks(strict)));
        Ok(())
    }

    fn check_breaks(report: &Report) -> Check {
        let (lax, strict) = (report.breaks(false), report.breaks(true));
        prop_assert!(strict || !lax, "strict must not hide a break");
        prop_assert_eq!(strict, !report.findings.is_empty());
        let real = report
            .findings
            .iter()
            .any(|l| l.finding.kind != FindingKind::BothEdited);
        prop_assert_eq!(lax, real);
        Ok(())
    }

    #[test]
    fn every_finding_is_shown_once_in_every_format() {
        let kinds: [Cell<u32>; KINDS.len()] = Default::default();
        // What a case held, and the least number of such cases in 256.
        let reach: [(&str, u32, Cell<u32>); 6] = [
            ("finding path with a line break", 30, Cell::new(0)),
            ("finding path with `%`, `,` or `:`", 30, Cell::new(0)),
            ("message with a line break", 30, Cell::new(0)),
            ("conflict path with a line break", 30, Cell::new(0)),
            ("finding without a path", 30, Cell::new(0)),
            ("only both-edited findings", 20, Cell::new(0)),
        ];
        let config = config();
        let cases = config.cases;
        let result = TestRunner::new(config).run(&reports(), |report| {
            let found = &report.findings;
            for l in found {
                let seen = &kinds[kind_index(l.finding.kind)];
                seen.set(seen.get() + 1);
            }
            let path = |test: fn(&str) -> bool| {
                found
                    .iter()
                    .any(|l| l.finding.path.as_deref().is_some_and(test))
            };
            let held = [
                path(has_break),
                path(|p| p.contains(['%', ',', ':'])),
                found.iter().any(|l| has_break(&l.finding.message)),
                report.conflicts.iter().any(|p| has_break(p)),
                found.iter().any(|l| l.finding.path.is_none()),
                !found.is_empty() && !report.breaks(false),
            ];
            for ((_, _, seen), held) in reach.iter().zip(held) {
                seen.set(seen.get() + u32::from(held));
            }

            check_text(&report)?;
            check_github(&report)?;
            check_json(&report, false)?;
            check_json(&report, true)?;
            check_breaks(&report)
        });
        if let Err(e) = result {
            panic!("{e}");
        }

        // The minimums are for 256 cases and grow with the case count.
        let enough = |what: &str, seen: u32, min: u32| {
            println!("{what}: {seen} in {cases} cases");
            assert!(
                u64::from(seen) * 256 >= u64::from(min) * u64::from(cases),
                "{what}: only {seen} in {cases} cases, want {min} per 256"
            );
        };
        for (kind, seen) in KINDS.iter().zip(&kinds) {
            enough(kind.label(), seen.get(), 30);
        }
        for (what, min, seen) in &reach {
            enough(what, seen.get(), *min);
        }
    }

    /// The shrunk failure (a message that is one line break), then breaks in
    /// every place the text format prints.
    #[test]
    fn text_keeps_one_line_per_finding() {
        let located = |path: Option<&str>, message: &str, line| Located {
            finding: Finding {
                path: path.map(String::from),
                kind: FindingKind::BrokenReference,
                symbol: "a".into(),
                side: None,
                message: message.into(),
            },
            line,
        };
        let shrunk = Report {
            findings: vec![located(None, "\n", None)],
            ..Report::default()
        };
        assert_eq!(
            rendered(&shrunk, Format::Text, false),
            "broken-reference: \\n\n\
             yonk check: 1 finding in 0 changed files, 0 conflicted\n"
        );
        let report = Report {
            findings: vec![located(Some("a\nb.py"), "x\r\ny", Some(3))],
            conflicts: vec!["c\n::error::d".into()],
            files: 2,
        };
        let text = rendered(&report, Format::Text, false);
        assert_eq!(
            text,
            "a\\nb.py:3: broken-reference: x\\r\\ny\n\
             c\\n::error::d: conflict: the merge leaves conflicts here; not checked\n\
             yonk check: 1 finding in 2 changed files, 1 conflicted\n"
        );
        assert!(text.lines().all(|line| !line.starts_with("::")), "{text}");
    }
}
