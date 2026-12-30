//! [`check_refs`]: the semantic checks on a pull request merged onto its
//! base, behind `yonk check --base <ref> --head <ref>` (the CLI's
//! `check_cmd.rs`, which has the flags, the output and the exit codes).
//! Beads yonk-5we.5 and yonk-2t9ra.
//!
//! It merges `head` into `base` the way the yonk merge driver would, file by
//! file, and runs [`check_merge_in`] over every file the merge changes (a
//! changelog with the side order the caller gives, [`ChangelogOrder`]).
//!
//! The merge runs in memory on blobs read straight from the object database
//! (`git diff --raw` + one `git cat-file --batch`), not in a checked-out
//! worktree: the user's working tree, index, config and refs are never
//! touched, nothing needs cleaning up, and no merge driver has to be
//! registered. The result is the same as checking out `base` in a temp
//! worktree and running `git merge head` with yonk as the merge driver.
//!
//! Files the merge leaves in conflict are listed but not checked: a conflict
//! already demands a human. Those git merges cleanly are named apart.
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
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::checks::{
    check_merge_in, is_in_dir, is_under_dir, submodule_hides, FileVersions, Finding, FindingKind,
    RepoFiles,
};
use crate::gitread::{
    cat_blobs, commit, diff_raw_and_submodules, git, GitError, Result, TreeFiles,
};
use crate::merge::merge_files_report;
use crate::structured::changelog::{with_side_order, SideOrder};
use crate::{MergeOptions, MergeOutcome};

mod merged;
pub use merged::check_merged;

/// What `yonk check` found.
#[derive(Debug, Default)]
pub struct Report {
    pub findings: Vec<Located>,
    /// Paths the merge leaves in conflict (not checked).
    pub conflicts: Vec<String>,
    /// Those of `conflicts` that git merges cleanly.
    pub git_clean: Vec<String>,
    /// Number of files the merge changes relative to the merge base.
    pub files: usize,
}

impl Report {
    /// Whether the findings count as a break: any finding but a both-edited
    /// one. With `strict`, any finding at all does, and so does a conflict
    /// that git would merge without asking.
    pub fn breaks(&self, strict: bool) -> bool {
        (strict && !self.git_clean.is_empty())
            || self
                .findings
                .iter()
                .any(|l| strict || l.finding.kind != FindingKind::BothEdited)
    }

    /// [`Report::git_clean`], to look paths up in.
    pub fn git_clean_set(&self) -> HashSet<&str> {
        self.git_clean.iter().map(String::as_str).collect()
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

/// The order for a changelog both sides added to: given the repository, the
/// base commit, the path, and the merge base, base side and head side texts.
/// The CLI passes what it learns from past merges; a caller with nothing to
/// learn from can answer [`SideOrder::default`].
pub type ChangelogOrder<'a> = &'a dyn Fn(&Path, &str, &Path, &str, &str, &str) -> SideOrder;

/// Merge `head` into `base` in memory and run the semantic checks.
pub fn check_refs(repo: &Path, base: &str, head: &str, order: ChangelogOrder) -> Result<Report> {
    let every_file = std::env::var_os(EVERY_FILE_ENV).is_some_and(|v| v == "1");
    check_refs_with(repo, base, head, every_file, order)
}

/// [`check_refs`], on every changed file with `every_file`.
fn check_refs_with(
    repo: &Path,
    base: &str,
    head: &str,
    every_file: bool,
    order: ChangelogOrder,
) -> Result<Report> {
    check_refs_by(repo, base, head, every_file, &check_merge_in, order)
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
    order: ChangelogOrder,
) -> Result<Report> {
    let base_c = commit(repo, base)?;
    let head_c = commit(repo, head)?;
    let ancestor = git(repo, &["merge-base", &base_c, &head_c]).map_err(|e| GitError::Context {
        message: format!("`{base}` and `{head}` have no common ancestor"),
        source: e.into(),
    })?;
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
                // Not UTF-8 need not be binary to git.
                if git_merges_blobs_cleanly(repo, b) {
                    report.git_clean.push(path.clone());
                }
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
            match merge_text(repo, &base_c, path, anc, ours, theirs, order) {
                Some(m) => {
                    // Also if nothing is left of its text.
                    in_merge.insert(path, Some(true));
                    m
                }
                None => {
                    report.conflicts.push(path.clone());
                    // An add/add is a conflict in git too.
                    let versions = [anc, ours, theirs].map(str::as_bytes);
                    if b.ancestor.is_some() && git_merges_cleanly(versions) {
                        report.git_clean.push(path.clone());
                    }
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
    let tree = TreeFiles {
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
#[doc(hidden)] // Public for the CLI's test of the order it passes.
pub fn merge_text(
    repo: &Path,
    into: &str,
    path: &str,
    base: &str,
    ours: &str,
    theirs: &str,
    order: ChangelogOrder,
) -> Option<String> {
    let file = Path::new(path);
    let order = order(repo, into, file, base, ours, theirs);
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
            let m = crate::line::merge_lines(base, ours, theirs, &Default::default());
            m.is_clean().then_some(m.text)
        }
    }
}

/// [`git_merges_cleanly`] on the blobs as they are. `false` for an add/add or
/// a delete/modify.
fn git_merges_blobs_cleanly(repo: &Path, b: &Blobs) -> bool {
    let read = |id: &Option<String>| {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["cat-file", "blob", id.as_deref()?])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        out.status.success().then_some(out.stdout)
    };
    let (Some(base), Some(ours), Some(theirs)) = (read(&b.ancestor), read(&b.base), read(&b.head))
    else {
        return false;
    };
    git_merges_cleanly([&base, &ours, &theirs])
}

/// Whether git's own merge of a file's base, ours and theirs versions is
/// clean. `false` also when git can't be asked, or takes the file for binary.
fn git_merges_cleanly([base, ours, theirs]: [&[u8]; 3]) -> bool {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-check-{}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    // Not `create_dir_all`: the directory must be a new one.
    if std::fs::create_dir(&dir).is_err() {
        return false;
    }
    let clean = [("ours", ours), ("base", base), ("theirs", theirs)]
        .iter()
        .all(|(name, text)| std::fs::write(dir.join(name), text).is_ok())
        && {
            let merge_file = |algorithm: &[&str]| {
                Command::new("git")
                    .current_dir(&dir)
                    .args(["merge-file", "-p", "-q"])
                    .args(algorithm)
                    .args(["ours", "base", "theirs"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .ok()
                    .and_then(|status| status.code())
            };
            // `git merge` diffs by histogram. A git older than 2.44 doesn't
            // take the option (exit 129).
            let code = match merge_file(&["--diff-algorithm=histogram"]) {
                Some(129) => merge_file(&[]),
                code => code,
            };
            code == Some(0)
        };
    let _ = std::fs::remove_dir_all(&dir);
    clean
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
mod skip;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU32;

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
    pub(super) struct Repo(TempDir);

    impl Repo {
        pub(super) fn new(tag: &str) -> Repo {
            let r = Repo(TempDir::new(tag));
            r.git(&["init", "-q", "-b", "main"]);
            r
        }

        pub(super) fn path(&self) -> &Path {
            &self.0 .0
        }

        pub(super) fn git(&self, args: &[&str]) -> String {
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
        pub(super) fn commit(&self, msg: &str, files: &[(&str, &str)]) {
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
        pub(super) fn commit_bytes(&self, msg: &str, path: &str, bytes: Option<&[u8]>) {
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
        check_refs_by(r.path(), base, head, false, &check, &ours_first).unwrap();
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
                repo: &TreeFiles {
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
        let ours = TreeFiles {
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
            let report = check_refs_by(r.path(), base, head, false, &check, &ours_first).unwrap();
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
        let report = check_refs(r.path(), "main", "pr", &ours_first).unwrap();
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
    fn pr_already_on_base_has_nothing_to_check() {
        let r = Repo::new("same");
        r.commit("init", &[("util.py", UTIL)]);
        let report = check_refs(r.path(), "main", "main", &ours_first).unwrap();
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
        let report = check_refs(r.path(), "main", "pr", &ours_first).unwrap();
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
        let report = check_refs(r.path(), "main", "pr", &ours_first).unwrap();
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
        assert!(check_refs(r.path(), "main", "nope", &ours_first).is_err());
        assert!(check_refs(r.path(), "--all", "main", &ours_first).is_err());
        let not_repo = TempDir::new("notrepo");
        assert!(check_refs(&not_repo.0, "main", "main", &ours_first).is_err());
    }

    #[test]
    fn binary_files_are_skipped() {
        let r = Repo::new("binary");
        r.commit("init", &[("a.py", UTIL)]);
        std::fs::write(r.path().join("blob.bin"), [0xff, 0xfe, 0, 1]).unwrap();
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "bin"]);
        let report = check_refs(r.path(), "main", "pr", &ours_first).unwrap();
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
            let report = check_refs(r.path(), "main", "pr", &ours_first).unwrap();
            assert_eq!(report.conflicts, vec!["blob.bin"], "{name}");
            assert_eq!(report.files, 1, "{name}");
            assert!(report.findings.is_empty(), "{name}: {report:#?}");
        }
    }

    fn ours_first(_: &Path, _: &str, _: &Path, _: &str, _: &str, _: &str) -> SideOrder {
        SideOrder::default()
    }

    /// The caller learns the order from the base commit's history, so it must
    /// be asked about that commit, with the base branch's text as "ours".
    #[test]
    fn the_changelog_order_is_asked_for_at_the_base() {
        let r = Repo::new("order");
        r.commit("init", &[("CHANGELOG.md", "# Log\n\n- old\n")]);
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit("pr", &[("CHANGELOG.md", "# Log\n\n- pr\n- old\n")]);
        r.git(&["checkout", "-q", "main"]);
        r.commit("main", &[("CHANGELOG.md", "# Log\n\n- main\n- old\n")]);
        let asked = RefCell::new(Vec::new());
        let order = |_: &Path, rev: &str, path: &Path, base: &str, ours: &str, theirs: &str| {
            let texts = [base, ours, theirs].map(str::to_owned);
            asked
                .borrow_mut()
                .push((rev.to_owned(), path.to_path_buf(), texts));
            SideOrder::default()
        };
        check_refs(r.path(), "main", "pr", &order).unwrap();
        let texts = [
            "# Log\n\n- old\n",
            "# Log\n\n- main\n- old\n",
            "# Log\n\n- pr\n- old\n",
        ];
        let want = (
            commit(r.path(), "main").unwrap(),
            "CHANGELOG.md".into(),
            texts.map(str::to_owned),
        );
        assert_eq!(asked.into_inner(), [want]);
    }
}
