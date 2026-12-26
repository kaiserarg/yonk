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
//!
//! # Far behind the base
//!
//! The cost grows with what the PR changes, not with what the base changed
//! since: Python files that only the base changed are checked only if they may
//! have a part in a finding (module `skip` below). The findings are the same,
//! and `files` still counts every changed file. `YONK_CHECK_EVERY_FILE=1`
//! checks every file, to compare. Files in other languages are all checked.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Args, ValueEnum};
use yonk_core::checks::{
    check_merge_in, is_in_dir, is_under_dir, submodule_hides, FileVersions, Finding, FindingKind,
    RepoFiles,
};
use yonk_core::merge::merge_files_report;
use yonk_core::structured::changelog::with_side_order;
use yonk_core::{MergeOptions, MergeOutcome};

use crate::gitread::{cat_blobs, commit, diff_raw_and_submodules, git};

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

impl Blobs {
    /// The blob the merge takes as it is (`None` in it: no file), if it doesn't
    /// have to merge the two sides.
    fn taken(&self) -> Option<&Option<String>> {
        if self.head == self.ancestor || self.base == self.head {
            Some(&self.base)
        } else if self.base == self.ancestor {
            Some(&self.head)
        } else {
            None
        }
    }
}

/// Set to `1`, checks also the files that can't have a part in a finding.
const EVERY_FILE_ENV: &str = "YONK_CHECK_EVERY_FILE";

/// Merge `head` into `base` in memory and run the semantic checks.
pub fn check_refs(repo: &Path, base: &str, head: &str) -> Result<Report> {
    let every_file = std::env::var_os(EVERY_FILE_ENV).is_some_and(|v| v == "1");
    check_refs_with(repo, base, head, every_file)
}

/// [`check_refs`], on every changed file with `every_file`.
fn check_refs_with(repo: &Path, base: &str, head: &str, every_file: bool) -> Result<Report> {
    check_refs_by(repo, base, head, every_file, &check_merge_in)
}

/// The checks to run: [`check_merge_in`], but for tests.
type Check<'a> = &'a dyn Fn(&[FileVersions], &dyn RepoFiles) -> Vec<Finding>;

/// [`check_refs_with`], with `check` for the checks.
fn check_refs_by(
    repo: &Path,
    base: &str,
    head: &str,
    every_file: bool,
    check: Check,
) -> Result<Report> {
    let base_c = commit(repo, base)?;
    let head_c = commit(repo, head)?;
    let ancestor = git(repo, &["merge-base", &base_c, &head_c])
        .with_context(|| format!("`{base}` and `{head}` have no common ancestor"))?;
    let ancestor = ancestor.trim().to_string();

    // Path -> blobs. A path changed on only one side keeps the ancestor's
    // blob on the other.
    let mut paths: BTreeMap<String, Blobs> = BTreeMap::new();
    let mut submodules: Vec<String> = Vec::new();
    for (side_is_base, side) in [(true, &base_c), (false, &head_c)] {
        let (entries, changed) = diff_raw_and_submodules(repo, &ancestor, side)?;
        submodules.extend(changed);
        for entry in entries {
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
    // Those left in conflict too, and which of them `merged_files` has.
    let mut all_changed: Vec<skip::Changed> = Vec::new();
    let mut merged_at: Vec<usize> = Vec::new();
    // Whether the merge has each changed path, `None` if that is unknown. By
    // blob, not by text: a file that is only empty is still there.
    let mut in_merge: HashMap<&str, Option<bool>> = HashMap::with_capacity(paths.len());
    let mut report = Report::default();
    for (path, b) in &paths {
        in_merge.insert(path, b.taken().map(|id| id.is_some()));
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
        all_changed.push(skip::Changed {
            path,
            ancestor: anc,
            base: ours,
            head: theirs,
        });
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
                Some(m) => {
                    // Also if nothing is left of its text.
                    in_merge.insert(path, Some(true));
                    m
                }
                None => {
                    report.conflicts.push(path.clone());
                    continue;
                }
            }
        };
        merged_files.push((path, anc, ours, theirs, merged));
        merged_at.push(all_changed.len() - 1);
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
    // a changed one left out above (conflicted, binary) is not read, and makes
    // a listing it belongs in unknown. So does a changed submodule, which only
    // the head may have.
    let unknown = Unknown {
        files: paths
            .keys()
            .map(String::as_str)
            .filter(|p| !merged_by_path.contains_key(p))
            .collect(),
        submodules,
    };
    let tree = crate::gitread::TreeFiles {
        repo,
        rev: &base_c,
        skip: &|p| paths.contains_key(p),
    };
    let tree = MergedFiles {
        tree: &tree,
        in_merge: &in_merge,
        submodules: &unknown.submodules,
    };
    let mut keep = vec![true; versions.len()];
    if !every_file {
        let relevant = skip::relevant(&all_changed);
        for (keep, at) in keep.iter_mut().zip(&merged_at) {
            *keep = relevant.get(*at).copied().unwrap_or(true);
        }
    }
    report.findings = check_kept(&versions, keep, &unknown, &tree, check)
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

/// How often [`check_kept`] adds the files a check asked for before it checks
/// every file.
const MAX_ROUNDS: usize = 4;

/// What the merge changed that no round checks.
#[derive(Default)]
struct Unknown<'a> {
    /// Files in conflict, or not UTF-8.
    files: Vec<&'a str>,
    /// Submodules either side added, changed or removed.
    submodules: Vec<String>,
}

/// The base's tree, which also knows which files the merge has.
struct MergedFiles<'a> {
    tree: &'a dyn RepoFiles,
    /// Every changed path, and whether the merge has it: `None` if that is
    /// unknown, as for a conflict.
    in_merge: &'a HashMap<&'a str, Option<bool>>,
    /// Submodules either side added, changed or removed.
    submodules: &'a [String],
}

// The trait has defaults for most of these: one that is not passed on would
// silently lose findings.
impl RepoFiles for MergedFiles<'_> {
    fn package_manifests(&self) -> Vec<String> {
        self.tree.package_manifests()
    }

    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        self.tree.files_named(names)
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.tree.files_in(dir)
    }

    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        self.tree.files_under(dir)
    }

    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        // A file that became a submodule reads as deleted in `in_merge`.
        let hidden = |p: &String| self.submodules.iter().any(|s| submodule_hides(s, p, false));
        if paths.iter().any(hidden) {
            return None;
        }
        let mut kept: HashSet<&str> = HashSet::new();
        let mut unchanged: Vec<String> = Vec::new();
        for path in paths {
            match self.in_merge.get(path.as_str()) {
                Some(None) => return None,
                Some(Some(true)) => {
                    kept.insert(path);
                }
                Some(Some(false)) => {}
                None => unchanged.push(path.rsplit('/').next().unwrap_or(path).to_string()),
            }
        }
        // The merge has the files neither side changed as the base has them.
        let named = if unchanged.is_empty() {
            Vec::new()
        } else {
            self.tree.files_named(&unchanged)?
        };
        let same = |p: &&String| !self.in_merge.contains_key(p.as_str());
        kept.extend(named.iter().filter(same).map(String::as_str));
        let kept = paths.iter().filter(|p| kept.contains(p.as_str()));
        Some(kept.cloned().collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.tree.read(paths)
    }
}

/// Check those of `files` that `keep` says. A check may read a file left out,
/// such as the module a decorator comes from, or list its directory; then it is
/// kept as well, and all is checked again. `unknown` is what `files` lacks.
fn check_kept(
    files: &[FileVersions],
    mut keep: Vec<bool>,
    unknown: &Unknown,
    repo: &dyn RepoFiles,
    check: Check,
) -> Vec<Finding> {
    for _ in 0..MAX_ROUNDS {
        let kept: Vec<FileVersions> = files
            .iter()
            .zip(&keep)
            .filter_map(|(f, keep)| keep.then_some(*f))
            .collect();
        let left_out: HashSet<&str> = files
            .iter()
            .zip(&keep)
            .filter_map(|(f, keep)| (!keep).then_some(f.path))
            .collect();
        let recorder = Recorder {
            repo,
            unknown,
            left_out,
            asked_for: RefCell::default(),
        };
        let findings = check(&kept, &recorder);
        let asked_for = recorder.asked_for.into_inner();
        if asked_for.is_empty() {
            return findings;
        }
        for (f, keep) in files.iter().zip(&mut keep) {
            *keep |= asked_for.contains(f.path);
        }
    }
    let recorder = Recorder {
        repo,
        unknown,
        left_out: HashSet::new(),
        asked_for: RefCell::default(),
    };
    check(files, &recorder)
}

/// Notes which files left out of the check are asked for, and gives no listing
/// that lacks a file the check can't know of.
struct Recorder<'a> {
    repo: &'a dyn RepoFiles,
    unknown: &'a Unknown<'a>,
    /// Files this round does not check, though it could.
    left_out: HashSet<&'a str>,
    asked_for: RefCell<BTreeSet<String>>,
}

impl Recorder<'_> {
    /// `files`, the repository's listing of `dir`, at any depth if `deep`. A
    /// file left out that belongs in it is asked for: the listing lacks it, as
    /// it lacks every changed file.
    fn list(
        &self,
        dir: &str,
        deep: bool,
        files: impl FnOnce() -> Option<Vec<String>>,
    ) -> Option<Vec<String>> {
        let within = if deep { is_under_dir } else { is_in_dir };
        let hidden = |s: &String| submodule_hides(s, dir, deep);
        if self.unknown.files.iter().any(|p| within(p, dir))
            || self.unknown.submodules.iter().any(hidden)
        {
            return None;
        }
        let files = files()?;
        let left_out = self.left_out.iter().filter(|p| within(p, dir));
        self.asked_for
            .borrow_mut()
            .extend(left_out.map(|p| p.to_string()));
        Some(files)
    }
}

impl RepoFiles for Recorder<'_> {
    fn package_manifests(&self) -> Vec<String> {
        self.repo.package_manifests()
    }

    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        self.repo.files_named(names)
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.list(dir, false, || self.repo.files_in(dir))
    }

    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        self.list(dir, true, || self.repo.files_under(dir))
    }

    /// Asks for no file: the answer covers those left out too, so another round
    /// would give the same one.
    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        self.repo.in_merged_tree(paths)
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let left_out = paths.iter().filter(|p| self.left_out.contains(p.as_str()));
        self.asked_for.borrow_mut().extend(left_out.cloned());
        self.repo.read(paths)
    }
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

/// Which of the changed files the checks need (bead yonk-1lp83.44).
///
/// A pull request far behind its target meets thousands of files that only
/// the target changed. A finding needs a change from both sides, so such a
/// file matters only if it says something about a name both sides are
/// concerned with. [`relevant`] works out those names and keeps every file
/// that mentions one, because a mention can silence a finding as well as
/// cause one.
///
/// Only Python files that the target alone changed are ever left out: some
/// checks of other languages ask a question of every file of the merge. The
/// rules err on the side of keeping a file:
///
/// - the *concerns* are the names the pull request defines, changes or drops,
///   and those the target does of which the pull request has any word. A
///   function only counts as changed if its [`interface`](skip::interface)
///   is. A class based on one, and another name an import gives it, is one
///   too;
/// - a file is kept if it, or its path, has one of them as a word, defines a
///   class such a class is based on, or has the module name of a file that
///   concerns the pull request (an import may mean either);
/// - a file is kept if a check looks for what it has in any file: see
///   [`Info::always`], [`GLOBAL_WORDS`] and the end of [`relevant`].
///
/// A check that reads a file left out gets it back
/// ([`check_kept`](super::check_kept)).
mod skip {
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use yonk_core::checks::MAX_FILE_BYTES;
    use yonk_core::parse::parse_entities;
    use yonk_core::{Entity, EntityKind, Language};

    const MAX_THREADS: usize = 16;
    const THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;

    /// Python's keywords, which name nothing.
    const KEYWORDS: [&str; 35] = [
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
        "try", "while", "with", "yield",
    ];

    /// Words that start a block: they decide when the lines in it run.
    const HEADS: [&str; 12] = [
        "if", "elif", "else", "try", "except", "finally", "with", "for", "while", "match", "case",
        "async",
    ];

    /// Words that silence `shape_python` in any Python file of the merge,
    /// whatever else is in it. One file with each is enough.
    const GLOBAL_WORDS: [&str; 9] = [
        "setattr",
        "__setattr__",
        "__dict__",
        "__class__",
        "vars",
        "exec",
        "eval",
        "locals",
        "globals",
    ];

    /// Too many classes have it to look at every file that does.
    const INIT: &str = "__init__";

    /// Distributions imported under another name, as in `checks::py_deps`.
    const IMPORT_NAMES: [(&str, &str); 3] = [
        ("pillow", "PIL"),
        ("pyyaml", "yaml"),
        ("scikit_learn", "sklearn"),
    ];

    /// A path that either side changed: its text in the merge base, on the
    /// target and on the pull request, `""` where it does not exist.
    #[derive(Debug, Clone, Copy)]
    pub(super) struct Changed<'a> {
        pub(super) path: &'a str,
        pub(super) ancestor: &'a str,
        pub(super) base: &'a str,
        pub(super) head: &'a str,
    }

    impl<'a> Changed<'a> {
        /// The last part of the name a Python file is imported by.
        fn module(&self) -> Option<&'a str> {
            is_python(self.path).then(|| module_name(self.path))
        }

        /// Whether it may be left out: only the target changed it.
        fn candidate(&self) -> bool {
            self.head == self.ancestor && self.base != self.ancestor && is_python(self.path)
        }
    }

    fn is_python(path: &str) -> bool {
        Language::from_path(Path::new(path)) == Some(Language::Python)
    }

    /// The words of `text`, split as `checks` does to see whether a text
    /// mentions a name.
    fn all_words(text: &str) -> impl Iterator<Item = &str> {
        text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .filter(|w| !w.is_empty())
    }

    /// Those that may be a name.
    fn words(text: &str) -> impl Iterator<Item = &str> {
        all_words(text).filter(|w| !w.starts_with(|c: char| c.is_ascii_digit()) && !is_keyword(w))
    }

    fn is_keyword(word: &str) -> bool {
        KEYWORDS.binary_search(&word).is_ok()
    }

    /// What one side did to a file.
    #[derive(Debug, Default)]
    struct Touched {
        /// The parts of the name of each definition it added, removed or
        /// changed, but for the body of a function: `K` and `run` of `K.run`.
        definitions: Vec<Vec<String>>,
        /// Other names it may have unbound.
        loose: Vec<String>,
        /// What a deleted file was imported by.
        module: Vec<String>,
        /// It made a function async.
        made_async: bool,
    }

    /// What [`relevant`] knows of one file.
    #[derive(Debug, Default)]
    struct Info<'a> {
        /// The words of its path and of all its versions.
        words: Vec<&'a str>,
        on_base: Touched,
        on_head: Touched,
        /// Names with what each stands on: a class with its bases, and an
        /// import's alias with the name it hides.
        above: Vec<(&'a str, Vec<&'a str>)>,
        /// Some check may ask for it, whatever the pull request is about.
        always: bool,
        /// Its version on the target defines an `__init__`.
        has_init: bool,
        /// The [`GLOBAL_WORDS`] of its version on the target.
        global: Vec<&'static str>,
    }

    /// Whether each of `files` has to be checked, in order. `files` are all
    /// changed paths with text, also those left in conflict.
    pub(super) fn relevant(files: &[Changed]) -> Vec<bool> {
        let keep_all = || vec![true; files.len()];
        if !files.iter().any(Changed::candidate) {
            return keep_all();
        }
        // On any failure, every file is checked.
        let Some(infos) = infos(files) else {
            return keep_all();
        };
        let all = || files.iter().zip(&infos);
        let of_pr = || all().filter(|(f, _)| f.head != f.ancestor);

        // From a name to what it stands on, and back.
        let mut above: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut below: HashMap<&str, Vec<&str>> = HashMap::new();
        for (name, bases) in infos.iter().flat_map(|i| &i.above) {
            above.entry(name).or_default().extend(bases);
            for base in bases {
                below.entry(base).or_default().push(name);
            }
        }

        // What the pull request talks about.
        let code = of_pr().filter(|(f, _)| !is_prose(f.path));
        let mut about: HashSet<&str> = code.flat_map(|(_, i)| i.words.iter().copied()).collect();
        close(&mut about, &above);

        // Which files have a change that concerns it, and the names.
        let mut concerns: HashSet<&str> = HashSet::new();
        let mut homes: Vec<&Changed> = Vec::new();
        let mut callers_of_async: HashSet<&str> = HashSet::new();
        for (f, info) in all() {
            let mut found: Vec<&str> = Vec::new();
            for (touched, by_pr) in [(&info.on_head, true), (&info.on_base, false)] {
                let known = |w: &&String| by_pr || about.contains(w.as_str());
                // The names of a deleted module may be in another one now.
                let gone = touched.module.iter().any(|w| known(&w));
                let start = found.len();
                for parts in &touched.definitions {
                    if gone || parts.iter().filter(|p| *p != INIT).any(|p| known(&p)) {
                        found.extend(parts.iter().map(String::as_str));
                    }
                }
                let loose = touched.loose.iter().chain(&touched.module);
                found.extend(loose.filter(known).map(String::as_str));
                if touched.made_async && found.len() > start {
                    callers_of_async.extend(&info.words);
                }
            }
            if f.head != f.ancestor || !found.is_empty() {
                homes.push(f);
            }
            concerns.extend(found.into_iter().filter(|w| *w != INIT));
        }
        let init_touched = infos.iter().any(|i| {
            let touched = i.on_head.definitions.iter().chain(&i.on_base.definitions);
            touched.flatten().any(|p| p == INIT)
        });
        // One file that still has an `__init__` tells the checks that the name
        // is not gone. Without one, every mention of it counts.
        let init_witness = all().position(|(f, i)| f.candidate() && i.has_init);
        if init_touched && init_witness.is_none() {
            concerns.insert(INIT);
        }
        close(&mut concerns, &below);

        // The classes those of the concerns, and of the pull request, are
        // based on: they have to be found for the checks to read a class.
        let mut bases: HashSet<&str> = HashSet::new();
        let mut from: Vec<&str> = concerns.iter().copied().collect();
        from.extend(of_pr().flat_map(|(_, i)| i.above.iter().map(|(name, _)| *name)));
        while let Some(name) = from.pop() {
            for &base in above.get(name).into_iter().flatten() {
                if bases.insert(base) {
                    from.push(base);
                }
            }
        }
        let has_base = |i: &Info| i.above.iter().any(|(name, _)| bases.contains(name));

        let mut stems: HashSet<&str> = homes.iter().filter_map(|f| f.module()).collect();
        stems.extend(
            all()
                .filter(|(_, i)| has_base(i))
                .filter_map(|(f, _)| f.module()),
        );

        // Two migrations of one directory, or an Alembic revision anywhere.
        let added = || of_pr().filter(|(f, _)| f.ancestor.is_empty() && is_python(f.path));
        let dirs: HashSet<&str> = added().map(|(f, _)| dir(f.path)).collect();
        let revision = "down_revision";
        let revisions = added().any(|(f, _)| f.head.contains(revision));
        // Files of other kinds name files by their path, and see where one
        // went by its text.
        let names_paths = of_pr().any(|(f, _)| !is_python(f.path) && !is_prose(f.path));

        let mut keep: Vec<bool> = all()
            .map(|(f, i)| {
                !f.candidate()
                    || i.always
                    || i.words.iter().any(|w| concerns.contains(w))
                    || has_base(i)
                    || stems.contains(module_name(f.path))
                    || dirs.contains(dir(f.path))
                    || (revisions && [f.ancestor, f.base].iter().any(|t| t.contains(revision)))
                    || (names_paths && (f.ancestor.is_empty() || f.base.is_empty()))
                    || (!callers_of_async.is_empty()
                        && async_defs(f.base)
                            .chain(async_defs(f.ancestor))
                            .any(|name| callers_of_async.contains(name)))
            })
            .collect();

        // One file is enough for each of these.
        let mut also = |at: Option<usize>| {
            if let Some(slot) = at.and_then(|at| keep.get_mut(at)) {
                *slot = true;
            }
        };
        also(init_witness);
        for word in GLOBAL_WORDS {
            also(all().position(|(f, i)| f.candidate() && i.global.contains(&word)));
        }
        // Whether a package a module was deleted from still has a file.
        let mut packages: HashSet<&str> = HashSet::new();
        for f in homes
            .iter()
            .filter(|f| f.base.is_empty() || f.head.is_empty())
        {
            packages.extend(ancestors(f.path));
        }
        for (at, (f, _)) in all().enumerate() {
            if packages.is_empty() {
                break;
            }
            if f.candidate() && !f.base.is_empty() && f.path.ends_with(".py") {
                let found: Vec<&str> = ancestors(f.path)
                    .filter(|dir| packages.contains(dir))
                    .collect();
                if !found.is_empty() {
                    also(Some(at));
                    found.iter().for_each(|dir| {
                        packages.remove(dir);
                    });
                }
            }
        }
        keep
    }

    /// Add to `names` all that `next` leads to from them.
    fn close<'a>(names: &mut HashSet<&'a str>, next: &HashMap<&'a str, Vec<&'a str>>) {
        let mut todo: Vec<&str> = names.iter().copied().collect();
        while let Some(name) = todo.pop() {
            for &other in next.get(name).into_iter().flatten() {
                if names.insert(other) {
                    todo.push(other);
                }
            }
        }
    }

    /// The directory of `path`, `""` at the root.
    fn dir(path: &str) -> &str {
        path.rsplit_once('/').map_or("", |(dir, _)| dir)
    }

    /// Every directory above `path`, but not the root.
    fn ancestors(path: &str) -> impl Iterator<Item = &str> {
        std::iter::successors(Some(dir(path)), |d| Some(dir(d))).take_while(|d| !d.is_empty())
    }

    /// The last part of the name a module is imported by: `b` of `a/b.py` and
    /// of `a/b/__init__.py`.
    fn module_name(path: &str) -> &str {
        let last = |path: &'_ str| path.rfind('/').map_or(0, |i| i + 1);
        let file = path.get(last(path)..).unwrap_or(path);
        let stem = file.split('.').next().unwrap_or(file);
        // A package, also a JavaScript or Rust one.
        if matches!(stem, INIT | "index" | "mod") {
            let dir = dir(path);
            return dir.get(last(dir)..).unwrap_or(dir);
        }
        stem
    }

    fn is_prose(path: &str) -> bool {
        let extension = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        matches!(
            extension.as_deref(),
            Some("md" | "markdown" | "rst" | "txt" | "adoc")
        )
    }

    /// The names after `async def` in `text`.
    fn async_defs(text: &str) -> impl Iterator<Item = &str> {
        text.split("async def ")
            .skip(1)
            .filter_map(|rest| all_words(rest).next())
    }

    /// [`Info::read`] of each file, on a few threads. `None` if one failed.
    fn infos<'a>(files: &[Changed<'a>]) -> Option<Vec<Info<'a>>> {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let threads = cores.min(MAX_THREADS).min(files.len()).max(1);
        let next = AtomicUsize::new(0);
        let work = || {
            let mut done = Vec::new();
            while let Some((at, f)) = {
                let at = next.fetch_add(1, Ordering::Relaxed);
                files.get(at).map(|f| (at, f))
            } {
                done.push((at, Info::read(f)));
            }
            done
        };
        let work = &work;
        let parts: Option<Vec<_>> = std::thread::scope(|s| {
            let workers: Vec<_> = (0..threads)
                .map(|_| {
                    std::thread::Builder::new()
                        .name("yonk-relevant".into())
                        .stack_size(THREAD_STACK_BYTES)
                        .spawn_scoped(s, work)
                })
                .collect();
            // Join them all before looking at the results.
            let parts: Vec<_> = workers
                .into_iter()
                .filter_map(|w| w.ok())
                .map(|w| w.join().ok())
                .collect();
            parts.into_iter().collect()
        });
        let mut read: Vec<(usize, Info)> = parts?.into_iter().flatten().collect();
        read.sort_unstable_by_key(|(at, _)| *at);
        (read.len() == files.len()).then(|| read.into_iter().map(|(_, info)| info).collect())
    }

    impl<'a> Info<'a> {
        fn read(f: &Changed<'a>) -> Info<'a> {
            let versions = [f.ancestor, f.base, f.head];
            let mut info = Info::default();
            info.words.extend(words(f.path));
            for (i, text) in versions.iter().enumerate() {
                if !versions.iter().take(i).any(|t| t == text) {
                    info.words.extend(words(text));
                }
            }
            info.words.sort_unstable();
            info.words.dedup();

            let lang = Language::from_path(Path::new(f.path));
            if lang == Some(Language::Python) {
                for (i, text) in versions.iter().enumerate() {
                    if !versions.iter().take(i).any(|t| t == text) {
                        stands_on(text, &mut info.above);
                    }
                }
                info.global = GLOBAL_WORDS.to_vec();
                info.global.retain(|w| all_words(f.base).any(|b| b == *w));
            }
            let Some(lang) = lang else {
                info.on_base = Touched::plain(f.path, f.ancestor, f.base);
                info.on_head = Touched::plain(f.path, f.ancestor, f.head);
                return info;
            };
            let parse = |text: &str| -> Option<Vec<Entity>> {
                (text.len() <= MAX_FILE_BYTES)
                    .then(|| parse_entities(lang, text).ok())
                    .flatten()
            };
            let old = parse(f.ancestor);
            let mut touched = |new: &str| {
                if new == f.ancestor {
                    return Touched::default();
                }
                let parsed = parse(new);
                if lang == Language::Python && new == f.base {
                    info.has_init = parsed.iter().flatten().any(|e| {
                        !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import)
                            && name_parts(&e.name).any(|p| p == INIT)
                    });
                }
                match (&old, &parsed) {
                    (Some(old), Some(entities)) => {
                        Touched::read(lang, f.path, (f.ancestor, old), (new, entities))
                    }
                    // The checks can't read it either: to them it defines and
                    // uses nothing, and they only look for words in it.
                    _ => {
                        info.always = true;
                        let mut unread = Touched::default();
                        if new.is_empty() {
                            unread.module = deleted_module(f.path);
                        }
                        unread
                    }
                }
            };
            let mut on_base = touched(f.base);
            let mut on_head = touched(f.head);
            // `attrs_python` reads a class both sides changed, and then asks
            // every file about an attribute that one of them dropped.
            if lang == Language::Python && f.base != f.ancestor && f.head != f.ancestor {
                on_base.loose.extend(lost_attributes(f.ancestor, f.base));
                on_head.loose.extend(lost_attributes(f.ancestor, f.head));
            }
            info.on_base = on_base;
            info.on_head = on_head;
            info.always |= module_file(f.path) == "__init__"
                || versions.iter().any(|text| asked_for_anywhere(text));
            info
        }
    }

    /// The names that `new` has less often after a dot than `old`.
    fn lost_attributes(old: &str, new: &str) -> Vec<String> {
        let mut left: HashMap<&str, i64> = HashMap::new();
        for (text, step) in [(old, 1), (new, -1)] {
            for part in text.split('.').skip(1) {
                if let Some(name) = words(part).next().filter(|n| part.starts_with(n)) {
                    *left.entry(name).or_default() += step;
                }
            }
        }
        left.retain(|_, n| *n > 0);
        left.into_keys().map(str::to_string).collect()
    }

    /// The name of the file at `path` without its extension.
    fn module_file(path: &str) -> &str {
        let file = path.rsplit('/').next().unwrap_or(path);
        file.split('.').next().unwrap_or(file)
    }

    /// Whether a check looks for something `text` has in every file: a star
    /// import, another module or `__init__` put in place of one, or a class
    /// made abstract by hand.
    fn asked_for_anywhere(text: &str) -> bool {
        let after = |word: &'static str| {
            text.match_indices(word)
                .filter_map(move |(i, _)| Some(text.get(i + word.len()..)?.trim_start()))
        };
        [
            "sys.modules",
            "__abstractmethods__",
            "update_abstractmethods",
        ]
        .iter()
        .any(|word| text.contains(word))
            || after("import").any(|rest| rest.starts_with('*'))
            || after(".__init__").any(|rest| !rest.starts_with('('))
            || (text.contains("setattr")
                && (text.contains("\"__init__\"") || text.contains("'__init__'")))
    }

    /// Push each `class N(bases)` and each `X as N` of the Python `text`.
    /// Goes by the words, so that one in a string counts too.
    fn stands_on<'a>(text: &'a str, out: &mut Vec<(&'a str, Vec<&'a str>)>) {
        for (i, word) in text.match_indices("class") {
            let Some(rest) = text.get(i + word.len()..) else {
                continue;
            };
            let head = rest.trim_start();
            if head.len() == rest.len() {
                continue;
            }
            let Some(name) = words(head).next().filter(|n| head.starts_with(n)) else {
                continue;
            };
            // Up to the `:` of the class; `[T: int]` and `(a[b:c])` have one too.
            let mut depth = 0usize;
            let end = head.char_indices().find(|&(_, c)| {
                match c {
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                c == ':' && depth == 0
            });
            let head = end.and_then(|(end, _)| head.get(..end)).unwrap_or(head);
            out.push((name, words(head).filter(|w| *w != name).collect()));
        }
        for line in text.lines() {
            // `except E as e` and `with f as g` name no class or module.
            let first = all_words(line).next();
            if matches!(first, Some("except" | "with" | "case")) && !line.contains("import") {
                continue;
            }
            let mut before = None;
            let mut all = all_words(line).peekable();
            while let Some(word) = all.next() {
                if let ("as", Some(target), Some(&alias)) = (word, before, all.peek()) {
                    if !is_keyword(alias) {
                        out.push((alias, vec![target]));
                    }
                }
                before = Some(word);
            }
        }
    }

    /// The identifiers in the name of an entity: `K` and `f` of `K.f#2`.
    fn name_parts(name: &str) -> impl Iterator<Item = &str> {
        name.split(['.', '/']).filter_map(|part| {
            let part = part.split_once('#').map_or(part, |(head, n)| match head {
                "" => n, // A JavaScript private name.
                _ => head,
            });
            let part = ["get ", "set ", "field "]
                .iter()
                .find_map(|p| part.strip_prefix(p))
                .unwrap_or(part);
            (words(part).next() == Some(part)).then_some(part)
        })
    }

    /// What another file can tell of the Python function `text`: its decorators
    /// and signature, and its `return`s, `yield`s and nested definitions with
    /// their columns. `None` if that can't be read. No check asks for more of
    /// a function in another file.
    fn interface(text: &str) -> Option<Vec<(usize, &str)>> {
        let mut out = Vec::new();
        let mut depth = 0usize;
        // Where a signature or a statement of interest began, once in one.
        let mut open: Option<usize> = Some(0);
        let mut in_head = true;
        let mut seen_def = false;
        let mut line = 0;
        let mut at = 0;
        // Only a tuple's values are counted: any other `return` is like the next.
        let mut commas = false;
        let statement = |start: usize, end: usize, commas: bool| {
            let text = text.get(start..end)?.trim_end();
            match text.strip_prefix("return") {
                Some(value) if !commas && !value.trim_start().starts_with('(') => Some("return"),
                _ => Some(text),
            }
        };
        while let Some(rest) = text.get(at..).filter(|rest| !rest.is_empty()) {
            let c = rest.chars().next()?;
            let mut end = at + c.len_utf8();
            if c == '#' {
                at += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            if matches!(c, '"' | '\'') {
                at += string_len(rest)?;
                continue;
            }
            if c == '\\' {
                // A continued line.
                at = end + rest.get(1..)?.chars().next()?.len_utf8();
                continue;
            }
            if c.is_alphanumeric() || c == '_' {
                let word = all_words(rest).next()?;
                end = at + word.len();
                if depth == 0 && in_head {
                    seen_def |= word == "def";
                } else if depth == 0
                    && open.is_none()
                    && matches!(word, "return" | "def" | "class" | "lambda")
                {
                    open = Some(at);
                    commas = false;
                }
                if word == "yield" && !in_head {
                    out.push((0, word));
                }
            }
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.checked_sub(1)?,
                ',' if depth == 0 => commas = true,
                ':' if depth == 0 && in_head && seen_def => {
                    out.push((0, text.get(..at)?));
                    in_head = false;
                    open = None;
                }
                '\n' if depth == 0 => {
                    if let Some(start) = open.filter(|_| !in_head) {
                        out.push((start.saturating_sub(line), statement(start, at, commas)?));
                        open = None;
                    }
                    line = end;
                }
                _ => {}
            }
            at = end;
        }
        if let Some(start) = open.filter(|_| !in_head) {
            out.push((
                start.saturating_sub(line),
                statement(start, text.len(), commas)?,
            ));
        }
        (!in_head && depth == 0).then_some(out)
    }

    /// The length of the string literal that `text` starts with, from its
    /// first quote. `None` if it doesn't end.
    fn string_len(text: &str) -> Option<usize> {
        let quote = ["\"\"\"", "'''", "\"", "'"]
            .into_iter()
            .find(|q| text.starts_with(q))?;
        let mut at = quote.len();
        loop {
            let rest = text.get(at..)?;
            if rest.starts_with(quote) {
                return Some(at + quote.len());
            }
            let c = rest.chars().next()?;
            at += c.len_utf8();
            if c == '\\' {
                at += rest.get(1..)?.chars().next()?.len_utf8();
            }
        }
    }

    impl Touched {
        /// Note that the definition with the entity name `name` is another one.
        fn define(&mut self, name: &str) {
            let parts: Vec<String> = name_parts(name).map(str::to_string).collect();
            if !parts.is_empty() {
                self.definitions.push(parts);
            }
        }

        /// What changed from `old` to `new`, each a text with its entities.
        fn read(
            lang: Language,
            path: &str,
            (old, old_entities): (&str, &[Entity]),
            (new, new_entities): (&str, &[Entity]),
        ) -> Touched {
            // Occurrences in the old version less those in the new one. What is
            // between two definitions is named after them, so not by that.
            let mut left: HashMap<(EntityKind, &str, &str), i64> = HashMap::new();
            for (text, entities, step) in [(old, old_entities, 1), (new, new_entities, -1)] {
                for e in entities {
                    let name = match e.kind {
                        EntityKind::Interstitial | EntityKind::Import => "",
                        _ => e.name.as_str(),
                    };
                    let text = text.get(e.span.clone()).unwrap_or_default();
                    *left.entry((e.kind, name, text)).or_default() += step;
                }
            }
            left.retain(|_, n| *n != 0);

            let mut out = Touched::default();
            if new.is_empty() {
                out.module = deleted_module(path);
            }
            let python = lang == Language::Python;
            let mut imported: HashMap<&str, i64> = HashMap::new();
            let mut loose = Lines::default();
            let mut functions: HashMap<(EntityKind, &str), [Vec<&str>; 2]> = HashMap::new();
            for (&(kind, name, text), &n) in &left {
                match kind {
                    EntityKind::Function | EntityKind::Method if python => {
                        let [before, after] = functions.entry((kind, name)).or_default();
                        if n > 0 { before } else { after }.push(text);
                        continue;
                    }
                    // Everything gets at a class or constant by its name, and
                    // the bases of a class are followed.
                    EntityKind::Class | EntityKind::Constant | EntityKind::Type if python => {}
                    // An import that is added is a use, not a definition. Who
                    // imports from a deleted module names the module.
                    EntityKind::Import if python => {
                        for name in imported_names(text) {
                            *imported.entry(name).or_default() += n;
                        }
                    }
                    EntityKind::Interstitial if python && is_docstring(text) => {}
                    EntityKind::Function | EntityKind::Method => {}
                    _ => loose.add(text, n),
                }
                out.define(name);
            }
            for ((_, name), [before, after]) in functions {
                if let ([before], [after]) = (before.as_slice(), after.as_slice()) {
                    let same = interface(before);
                    if same.is_some() && same == interface(after) {
                        continue;
                    }
                    let is_async = |text: &str| text.contains("async def");
                    out.made_async |= !is_async(before) && is_async(after);
                }
                out.define(name);
            }
            if !new.is_empty() {
                let gone = imported.iter().filter(|(_, n)| **n > 0);
                out.loose.extend(gone.map(|(w, _)| w.to_string()));
            }
            loose.unbound(python, &mut out.loose);
            out
        }

        /// The same for a file in no known language: the packages a
        /// requirements file lost, by the names they are imported by, and what
        /// a deleted file is imported by.
        fn plain(path: &str, old: &str, new: &str) -> Touched {
            let mut out = Touched::default();
            if old == new {
                return out;
            }
            if new.is_empty() {
                out.module = deleted_module(path);
            }
            if path.ends_with(".toml") || path.to_ascii_lowercase().ends_with(".txt") {
                let kept: HashSet<&str> = new.lines().collect();
                let name_char = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
                for line in old.lines().filter(|l| !kept.contains(l)) {
                    for word in line.split(|c| !name_char(c)).filter(|w| !w.is_empty()) {
                        let parts = word.split(['-', '_', '.']).filter(|p| !p.is_empty());
                        let name = parts.collect::<Vec<_>>().join("_").to_ascii_lowercase();
                        let import = IMPORT_NAMES.iter().find(|(dist, _)| *dist == name);
                        out.loose
                            .push(import.map_or(name, |(_, import)| import.to_string()));
                    }
                }
            }
            out
        }
    }

    /// The words an import of the deleted file at `path` has.
    fn deleted_module(path: &str) -> Vec<String> {
        let name = module_name(path);
        words(name).map(str::to_string).collect()
    }

    /// Whether `text` is one string and nothing else.
    fn is_docstring(text: &str) -> bool {
        let text = text.trim();
        ["\"\"\"", "'''"].iter().any(|quote| {
            text.strip_prefix(quote)
                .and_then(|t| t.strip_suffix(quote))
                .is_some_and(|t| !t.contains(quote))
        })
    }

    /// The names that the import statements in `text` bind, and those they
    /// bind under another one, without `from __future__`.
    fn imported_names(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let (mut in_module, mut future) = (false, false);
        let code = |line: &'_ str| line.find('#').unwrap_or(line.len());
        for line in text.lines() {
            for word in all_words(line.get(..code(line)).unwrap_or(line)) {
                match word {
                    "from" => (in_module, future) = (true, false),
                    "import" => {
                        future &= in_module;
                        in_module = false;
                    }
                    "__future__" if in_module => future = true,
                    _ if in_module || future || is_keyword(word) => {}
                    _ => out.push(word),
                }
            }
        }
        out
    }

    /// The lines of statements that are no definition, by how many more the
    /// old version has than the new one.
    #[derive(Default)]
    struct Lines<'a> {
        left: HashMap<&'a str, i64>,
        /// All of them, changed or not.
        old: HashSet<&'a str>,
        new: HashSet<&'a str>,
    }

    impl<'a> Lines<'a> {
        fn add(&mut self, text: &'a str, n: i64) {
            let comment = |l: &&str| l.trim_start().starts_with(['#', '/', '*']);
            for line in text.lines().map(str::trim_end).filter(|l| !comment(l)) {
                *self.left.entry(line).or_default() += n;
                match n > 0 {
                    true => self.old.insert(line),
                    false => self.new.insert(line),
                };
            }
        }

        /// The names that may no longer be bound, or not in the same way. In
        /// another language than Python, those of every line that changed.
        fn unbound(self, python: bool, out: &mut Vec<String>) {
            let indent = |line: &str| line.len() - line.trim_start().len();
            let changed = || self.left.iter().filter(|(_, n)| **n != 0);
            if !python {
                out.extend(changed().flat_map(|(l, _)| words(l)).map(str::to_string));
                return;
            }
            let mut left: HashMap<(usize, &str), i64> = HashMap::new();
            for (line, n) in changed() {
                for word in words(line) {
                    *left.entry((indent(line), word)).or_default() += n;
                }
            }
            let gone = left.iter().filter(|(_, n)| **n > 0);
            out.extend(gone.map(|((_, word), _)| word.to_string()));
            // Under another condition, the lines that stayed mean another thing.
            let is_head = |l: &str| all_words(l).next().is_some_and(|w| HEADS.contains(&w));
            if changed().any(|(line, _)| is_head(line)) {
                let stayed = self.old.intersection(&self.new);
                let inner = stayed.filter(|l| indent(l) > 0);
                out.extend(inner.flat_map(|l| words(l)).map(str::to_string));
            }
        }
    }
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

    type Listed = Option<Vec<String>>;

    /// One round of checks, as a check sees it.
    #[derive(Debug, PartialEq)]
    struct Round {
        /// The paths of the merge's files.
        versions: Vec<String>,
        /// `files_in` and `files_under` of each directory asked for, sorted.
        listed: Vec<(Listed, Listed)>,
    }

    /// The rounds of `yonk check --base <base> --head <head>` with a check that
    /// lists `dirs`.
    fn rounds(r: &Repo, base: &str, head: &str, dirs: &[&str]) -> Vec<Round> {
        let rounds = RefCell::new(Vec::new());
        let sorted = |files: Listed| {
            files.map(|mut files| {
                files.sort();
                files
            })
        };
        let check = |files: &[FileVersions], repo: &dyn RepoFiles| {
            let list = |dir: &&str| (sorted(repo.files_in(dir)), sorted(repo.files_under(dir)));
            rounds.borrow_mut().push(Round {
                versions: files.iter().map(|f| f.path.to_string()).collect(),
                listed: dirs.iter().map(list).collect(),
            });
            Vec::new()
        };
        check_refs_by(r.path(), base, head, false, &check).unwrap();
        rounds.into_inner()
    }

    const SIDES: [(&str, &str); 2] = [("main", "pr"), ("pr", "main")];

    fn some(paths: &[&str]) -> Listed {
        Some(paths.iter().map(|p| p.to_string()).collect())
    }

    /// A changed file that is in the merge's files is left out of a listing, and
    /// does not make it unknown.
    #[test]
    fn a_check_lists_a_directory() {
        let r = Repo::new("list");
        r.commit(
            "init",
            &[
                ("d/keep.txt", "keep\n"),
                ("d/old.txt", "old\n"),
                ("d/sub/deep.txt", "deep\n"),
                ("dd/x.txt", "x\n"),
            ],
        );
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit("add", &[("d/new.txt", "new\n")]);
        r.git(&["checkout", "-q", "main"]);
        r.commit("edit", &[("d/old.txt", "older\n")]);
        for (base, head) in SIDES {
            let want = Round {
                versions: vec!["d/new.txt".into(), "d/old.txt".into()],
                listed: vec![
                    (
                        some(&["d/keep.txt"]),
                        some(&["d/keep.txt", "d/sub/deep.txt"]),
                    ),
                    (some(&[]), some(&[])),
                ],
            };
            let got = rounds(&r, base, head, &["d", "nope"]);
            assert_eq!(got, [want], "{head} onto {base}");
        }
    }

    /// The caller can't add a changed file that is not in the merge's files, so
    /// it must not take the listing for a full one.
    #[test]
    fn a_changed_file_the_merge_leaves_out_makes_a_listing_unknown() {
        type Bytes = Option<&'static [u8]>;
        let old: Bytes = Some(b"one\n");
        // The file in the merge base, on main and in the pull request.
        let cases: [(&str, [Bytes; 3]); 3] = [
            ("not UTF-8, added", [None, None, Some(b"\xff\xfe\n")]),
            ("conflict", [old, Some(b"two\n"), Some(b"three\n")]),
            ("modified and deleted", [old, Some(b"two\n"), None]),
        ];
        for (name, [ancestor, main, pr]) in cases {
            for (path, listed_in) in [("d/c.txt", None), ("d/sub/c.txt", some(&["d/keep.txt"]))] {
                let r = Repo::new("unknown");
                r.commit(
                    "init",
                    &[
                        ("d/keep.txt", "keep\n"),
                        ("d/sub/keep.txt", "keep\n"),
                        ("e/keep.txt", "keep\n"),
                    ],
                );
                if ancestor.is_some() {
                    r.commit_bytes("file", path, ancestor);
                }
                r.git(&["checkout", "-q", "-b", "pr"]);
                r.commit_bytes("pr", path, pr);
                r.git(&["checkout", "-q", "main"]);
                if main != ancestor {
                    r.commit_bytes("main", path, main);
                }
                for (base, head) in SIDES {
                    let want = Round {
                        versions: vec![],
                        listed: vec![
                            (listed_in.clone(), None),
                            (some(&["e/keep.txt"]), some(&["e/keep.txt"])),
                        ],
                    };
                    let got = rounds(&r, base, head, &["d", "e"]);
                    assert_eq!(got, [want], "{name}, {path}, {head} onto {base}");
                }
            }
        }
    }

    #[test]
    fn a_listing_the_repository_cannot_give_stays_unknown() {
        let r = Repo::new("no-list");
        r.commit("init", &[("d/keep.txt", "keep\n")]);
        let head = r.git(&["rev-parse", "HEAD"]);
        let info = format!("160000,{},d/sub", head.trim());
        r.git(&["update-index", "--add", "--cacheinfo", &info]);
        let with_submodule = r.git(&["write-tree"]);
        let keep = some(&["d/keep.txt"]);
        for (rev, dir, is_in, is_under) in [
            ("HEAD", "d", &keep, &keep),
            ("no-such-rev", "d", &None, &None),
            (with_submodule.trim(), "d", &keep, &None),
            (with_submodule.trim(), "d/sub", &None, &None),
        ] {
            let recorder = Recorder {
                repo: &crate::gitread::TreeFiles {
                    repo: r.path(),
                    rev,
                    skip: &|_| false,
                },
                unknown: &Unknown::default(),
                left_out: HashSet::new(),
                asked_for: RefCell::default(),
            };
            assert_eq!(&recorder.files_in(dir), is_in, "{rev} {dir}");
            assert_eq!(&recorder.files_under(dir), is_under, "{rev} {dir}");
        }
    }

    /// The base's tree lacks a submodule only the head has, so git's listing
    /// alone would read as complete, or as empty.
    #[test]
    fn a_submodule_one_side_changes_makes_a_listing_unknown() {
        const ID: [&str; 2] = [
            "1111111111111111111111111111111111111111",
            "2222222222222222222222222222222222222222",
        ];
        let submodule = |r: &Repo, id: &str| {
            let info = format!("160000,{id},d/sub");
            r.git(&["update-index", "--add", "--cacheinfo", &info]);
            r.git(&["commit", "-q", "-m", "submodule"]);
        };
        let remove = |r: &Repo| {
            r.git(&["rm", "-q", "--cached", "d/sub"]);
            r.git(&["commit", "-q", "-m", "remove"]);
        };
        // What `d/sub` is in the merge base, and what the pull request does.
        for case in ["added", "was a file", "changed", "removed", "ignored"] {
            let r = Repo::new("submodule");
            r.commit("init", &[("d/keep.txt", "keep\n"), ("e/x.txt", "x\n")]);
            match case {
                "was a file" => r.commit("file", &[("d/sub", "file\n")]),
                "changed" | "removed" => submodule(&r, ID[0]),
                "ignored" => {
                    let text = "[submodule \"s\"]\n\tpath = d/sub\n\turl = u\n\tignore = all\n";
                    r.commit("modules", &[(".gitmodules", text)]);
                }
                _ => {}
            }
            r.git(&["checkout", "-q", "-b", "pr"]);
            match case {
                "removed" => remove(&r),
                "was a file" => {
                    remove(&r);
                    submodule(&r, ID[1]);
                }
                _ => submodule(&r, ID[1]),
            }
            // Move only the branch: the work tree has no `d/sub` to check out.
            r.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            r.git(&["reset", "-q"]);
            let _ = std::fs::remove_file(r.path().join("d/sub"));
            r.git(&["commit", "-q", "--allow-empty", "-m", "main"]);
            let (keep, x) = (some(&["d/keep.txt"]), some(&["e/x.txt"]));
            for (base, head) in SIDES {
                let got = rounds(&r, base, head, &["d", "d/sub", "d/sub/x", "", "e"]);
                let last = got.last().unwrap();
                let root = if case == "ignored" {
                    some(&[".gitmodules"])
                } else {
                    some(&[])
                };
                let want = [
                    (keep.clone(), None),
                    (None, None),
                    (None, None),
                    (root, None),
                    (x.clone(), x.clone()),
                ];
                assert_eq!(last.listed, want, "{case}, {head} onto {base}");
            }
        }
    }

    /// A file left out as irrelevant is in no listing, so listing its directory
    /// brings it back.
    #[test]
    fn listing_a_directory_asks_for_the_files_left_out_of_it() {
        let r = Repo::new("ask");
        r.commit(
            "init",
            &[
                ("pr.py", "def one():\n    pass\n"),
                ("d/idle.py", "A = 1\n"),
                ("d/keep.py", "B = 1\n"),
            ],
        );
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit("pr", &[("pr.py", "ONE = 1\n")]);
        r.git(&["checkout", "-q", "main"]);
        r.commit("idle", &[("d/idle.py", "A = 2\n")]);
        let versions = |dirs: &[&str]| -> Vec<Vec<String>> {
            let rounds = rounds(&r, "main", "pr", dirs);
            rounds.into_iter().map(|round| round.versions).collect()
        };
        assert_eq!(versions(&["e"]), [["pr.py"]]);
        assert_eq!(
            versions(&["d"]),
            [vec!["pr.py"], vec!["d/idle.py", "pr.py"]]
        );
        let last = rounds(&r, "main", "pr", &["d"]).pop().unwrap();
        let keep = some(&["d/keep.py"]);
        assert_eq!(last.listed, [(keep.clone(), keep)]);
    }

    /// A repository that gives one answer about the merged tree.
    struct Answers(Listed);

    impl RepoFiles for Answers {
        fn in_merged_tree(&self, _: &[String]) -> Option<Vec<String>> {
            self.0.clone()
        }

        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            vec![None; paths.len()]
        }
    }

    #[test]
    fn the_recorder_forwards_in_merged_tree() {
        let r = Repo::new("forward");
        r.commit("init", &[("x", "x\n")]);
        let ours = crate::gitread::TreeFiles {
            repo: r.path(),
            rev: "HEAD",
            skip: &|_| false,
        };
        let answers = [some(&["x"]), some(&[]), None].map(Answers);
        let mut cases: Vec<(&dyn RepoFiles, Listed)> = Vec::new();
        cases.extend(answers.iter().map(|a| (a as &dyn RepoFiles, a.0.clone())));
        // One side's tree is not the merge's.
        cases.push((&ours, None));
        for (repo, want) in cases {
            let recorder = Recorder {
                repo,
                unknown: &Unknown::default(),
                left_out: HashSet::from(["x"]),
                asked_for: RefCell::default(),
            };
            assert_eq!(recorder.in_merged_tree(&["x".to_string()]), want);
            assert!(recorder.asked_for.borrow().is_empty(), "{want:?}");
        }
    }

    #[test]
    fn the_merged_tree_is_known_but_for_conflicts() {
        const TEXT: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let r = Repo::new("merged-tree");
        r.commit(
            "init",
            &[
                ("d/emptied", TEXT),
                ("d/edited", TEXT),
                ("d/merged", TEXT),
                ("d/same", TEXT),
                ("d/deleted", TEXT),
                ("d/conflict", "one\n"),
                ("d/modify-delete", "one\n"),
                ("d/sub", "file\n"),
            ],
        );
        r.commit_bytes("empty", "d/same-empty", Some(b""));
        r.commit_bytes("binary", "d/bin", Some(BIN_A));
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit(
            "pr",
            &[
                ("d/edited", "new\n"),
                ("d/merged", &TEXT.replace('1', "one")),
                ("d/deleted", ""),
                ("d/conflict", "two\n"),
                ("d/modify-delete", ""),
            ],
        );
        r.commit_bytes("empty", "d/emptied", Some(b""));
        r.commit_bytes("binary", "d/bin", Some(BIN_B));
        r.commit_bytes("new binary", "d/new-bin", Some(BIN_A));
        r.git(&["rm", "-q", "--cached", "d/sub"]);
        let info = "160000,1111111111111111111111111111111111111111,d/sub";
        r.git(&["update-index", "--add", "--cacheinfo", info]);
        r.git(&["commit", "-q", "-m", "submodule"]);
        r.git(&["checkout", "-q", "-f", "main"]);
        r.commit(
            "main",
            &[
                ("d/merged", &TEXT.replace('9', "nine")),
                ("d/conflict", "three\n"),
                ("d/modify-delete", "two\n"),
            ],
        );
        r.commit_bytes("binary", "d/bin", Some(BIN_C));

        let cases: [(&[&str], Listed); 15] = [
            (&["d/emptied"], some(&["d/emptied"])),
            (&["d/edited"], some(&["d/edited"])),
            (&["d/merged"], some(&["d/merged"])),
            (&["d/new-bin"], some(&["d/new-bin"])),
            (&["d/same"], some(&["d/same"])),
            (&["d/same-empty"], some(&["d/same-empty"])),
            (&["d/deleted"], some(&[])),
            // Another directory has a file of that name.
            (&["same"], some(&[])),
            (
                &["d/same", "d/deleted", "d/never", "d/emptied"],
                some(&["d/same", "d/emptied"]),
            ),
            (&["d/conflict"], None),
            (&["d/modify-delete"], None),
            (&["d/bin"], None),
            (&["d/sub"], None),
            (&["d/sub/x"], None),
            (&["d/emptied", "d/conflict"], None),
        ];
        for (base, head) in SIDES {
            let checks = RefCell::new(0);
            let check = |_: &[FileVersions], repo: &dyn RepoFiles| {
                *checks.borrow_mut() += 1;
                for (paths, want) in &cases {
                    let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
                    let got = repo.in_merged_tree(&paths);
                    assert_eq!(&got, want, "{paths:?}, {head} onto {base}");
                }
                Vec::new()
            };
            let report = check_refs_by(r.path(), base, head, false, &check).unwrap();
            let conflicts = ["d/bin", "d/conflict", "d/modify-delete"];
            assert_eq!(report.conflicts, conflicts, "{head} onto {base}");
            assert_eq!(checks.into_inner(), 1, "{head} onto {base}");
        }
    }

    /// The paths [`skip::relevant`] keeps of `files`, each a path with its text
    /// in the merge base, on the base and on the head.
    fn kept<'a>(files: &[(&'a str, &str, &str, &str)]) -> Vec<&'a str> {
        let changed: Vec<skip::Changed> = files
            .iter()
            .map(|&(path, ancestor, base, head)| skip::Changed {
                path,
                ancestor,
                base,
                head,
            })
            .collect();
        let keep = skip::relevant(&changed);
        assert_eq!(keep.len(), files.len());
        let kept = files.iter().zip(keep).filter(|(_, keep)| *keep);
        kept.map(|(f, _)| f.0).collect()
    }

    /// With 200 files that only the base changed, a few are left to check: a
    /// count, not a time, so that it holds on a busy machine.
    #[test]
    fn few_files_of_a_far_behind_pr_are_checked() {
        let component = |i: usize, n: usize| {
            format!(
                "import logging\n\n\ndef setup(hass):\n    return Device{i}(hass)\n\n\n\
                 class Device{i}:\n    def __init__(self, hass):\n        self.n_{i} = {n}\n\n    \
                 def step_{i}(self):\n        return {n}\n"
            )
        };
        let many: Vec<_> = (0..200)
            .map(|i| {
                let path = format!("comp/c{i}/mod_{i}.py");
                (path, component(i, 1), component(i, 2))
            })
            .collect();
        let mut files: Vec<_> = many
            .iter()
            .map(|(path, old, new)| (path.as_str(), old.as_str(), new.as_str(), old.as_str()))
            .collect();
        let tool =
            "def tool_start():\n    return 1\n\n\ndef setup(hass):\n    return tool_start()\n";
        let renamed = tool.replace("tool_start", "tool_begin");
        let user = "from app.tool import tool_start\n\nX = tool_start()\n";
        files.push(("app/tool.py", tool, tool, &renamed));
        files.push(("app/use.py", "", user, ""));
        let kept = kept(&files);
        assert!(kept.contains(&"app/tool.py") && kept.contains(&"app/use.py"));
        assert!(kept.len() <= 5, "{kept:?}");
    }

    /// Only what other files can tell of a function makes it a changed one.
    #[test]
    fn another_function_body_concerns_no_other_file() {
        let old = "@deco(\"(\")\ndef one(a=\")\", b: int = 1):\n    x = 1  # )\n    return x\n";
        for (from, to, stays) in [
            ("x = 1", "x = 'def f(:'", false),
            ("x = 1", "x = y[1:\n2]", false),
            ("b: int", "c: int", true),
            ("1):", "1, *c):", true),
            ("@deco", "@other", true),
            ("def", "async def", true),
            ("return x", "return f(x, 1)", false),
            ("return x", "return x, 1", true),
            ("return x", "return (\n        x, 1)", true),
            ("return x", "if a:\n        return x", true),
            ("x = 1", "yield 1", true),
            ("x = 1", "def g():\n        pass", true),
        ] {
            let new = old.replacen(from, to, 1);
            let user = ("a/user.py", "", "from pr import one\n", "");
            let files = [("pr.py", old, old, new.as_str()), user];
            assert_eq!(kept(&files).len() == 2, stays, "{from:?} to {to:?}");
        }
    }

    /// The rules that no finding of the fixtures needs on its own.
    #[test]
    fn only_a_python_file_the_base_changed_is_left_out() {
        let pr = (
            "pr.py",
            "def one():\n    pass\n",
            "def one():\n    pass\n",
            "ONE = 1\n",
        );
        let (old, new) = ("A = 1\n", "A = 2\n");
        for (path, base, stays) in [
            ("a/idle.py", new, false),
            ("a/idle.pyi", new, false),
            ("a/idle.go", "package a\n", true),
            ("a/idle.txt", new, true),
            ("a/__init__.py", new, true),
            // The module name of a file of the pull request.
            ("a/pr.py", new, true),
            ("a/idle.py", "A = 2 # one\n", true),
            ("a/idle.py", "A = (\n", true),
            ("a/idle.py", "from b import *\n", true),
            ("a/idle.py", "B.__init__ = A\n", true),
            ("a/idle.py", "B.__init__(A)\n", false),
        ] {
            let files = [pr, (path, old, base, old)];
            assert_eq!(kept(&files).contains(&path), stays, "{path}: {base:?}");
        }
        let both = [pr, ("a/idle.py", old, new, "A = 3\n")];
        assert_eq!(kept(&both).len(), 2);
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
