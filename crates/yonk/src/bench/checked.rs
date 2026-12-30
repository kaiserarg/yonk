//! `yonk bench`: run `yonk check`'s semantic checks on every merge where
//! Yonk removed a conflict, and report the removals they flag: candidates
//! for a false clean merge (like express `c319fe260ade`, a rename against a
//! new caller), found by the bench instead of by hand.
//!
//! Runs right after the replay's Yonk merge, on its worktree (a
//! [`MergeView`] of [`Run::Yonk`]), so nothing is merged again. Like
//! `yonk check --base --head`, every file either side changed since the
//! merge base goes to [`yonk_core::checks::check_merge_in`] (base, ours,
//! theirs, and Yonk's merged file from the worktree), so cross-file breaks
//! count; files Yonk left conflicted are not checked. Unchanged files the
//! checks need (a `go.mod`, an imported decorator module) are read from the
//! first parent's tree, as `yonk check` does. A finding is a suspect
//! when it is in a file whose conflict Yonk removed and it is a break
//! (`yonk check` without `--strict`: any kind but `both-edited`, which every
//! removed conflict has by definition).
//!
//! The same checks also run on plain git's result for each file Yonk
//! conflicted on and git merged cleanly ([`classify_added`]): a
//! `broken-reference` there, or a semantic break the merge driver itself
//! counts in git's clean result (`MergeReport::breaks`), makes Yonk's
//! conflict a caught break, counted apart from the conflicts Yonk added.
//! A conflict the driver keeps on structure alone (`refused_clean`) stays
//! a conflict added, but is counted apart as a clean merge refused.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::Stdio;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use yonk_core::checks::{
    check_merge_in, is_in_dir, is_under_dir, submodule_hides, FileVersions, Finding, FindingKind,
    RepoFiles, MAX_FILE_BYTES,
};
use yonk_core::merge::{merge_files_report, MergeOptions};

use super::replay::{MergeRecord, MergeView, Run};

/// A possible false clean merge: a check finding in a file whose conflict
/// Yonk removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suspect {
    pub commit: String,
    pub path: String,
    /// The finding's kind label (`broken-reference`, ...).
    pub kind: &'static str,
    pub symbol: String,
    pub message: String,
}

/// Suspects per merge, collected through [`Checked::inspect`].
#[derive(Debug, Default)]
pub struct Checked {
    by_merge: HashMap<String, Vec<Suspect>>,
    /// Merges whose check could not run, with the error (reported on stderr
    /// by the caller, never fatal).
    pub errors: Vec<(String, String)>,
}

impl Checked {
    /// Check a Yonk run that removed at least one conflict.
    pub fn inspect(&mut self, view: &MergeView<'_>) {
        if view.run != Run::Yonk {
            return;
        }
        let removed: BTreeSet<&str> = view
            .git_conflicted
            .iter()
            .filter(|f| !view.conflicted.contains(f))
            .map(String::as_str)
            .collect();
        if removed.is_empty() {
            return;
        }
        match check_view(view, &removed) {
            Ok(s) => {
                self.by_merge.insert(view.merge.commit.clone(), s);
            }
            Err(e) => self
                .errors
                .push((view.merge.commit.clone(), format!("{e:#}"))),
        }
    }

    /// The suspects of one merge.
    pub fn suspects(&self, commit: &str) -> &[Suspect] {
        self.by_merge.get(commit).map_or(&[], Vec::as_slice)
    }

    /// Removed conflicts (files) of one merge with at least one suspect.
    pub fn removed_flagged(&self, commit: &str) -> usize {
        self.suspects(commit)
            .iter()
            .map(|s| s.path.as_str())
            .collect::<BTreeSet<_>>()
            .len()
    }

    /// [`Self::removed_flagged`] summed over `records`.
    pub fn total_flagged(&self, records: &[MergeRecord]) -> usize {
        records
            .iter()
            .map(|r| self.removed_flagged(&r.commit))
            .sum()
    }

    /// The text section: how many removals the checks flag, and each
    /// suspect. Empty when no conflict was removed.
    pub fn render_text(&self, records: &[MergeRecord]) -> String {
        let removed: usize = records.iter().map(MergeRecord::conflicts_removed).sum();
        if removed == 0 {
            return String::new();
        }
        let mut out = format!(
            "{} of {} removed conflicts flagged by yonk check (possible false clean merges).\n",
            self.total_flagged(records),
            removed
        );
        for r in records {
            for s in self.suspects(&r.commit) {
                out.push_str(&format!(
                    "  {}  {}: {}: {}\n",
                    r.commit.get(..12).unwrap_or(&r.commit),
                    s.path,
                    s.kind,
                    s.message
                ));
            }
        }
        out
    }

    /// Add to a `--json` document: `removed_flagged` (int) in `summary` (the
    /// repo replayed) and in each `merges` entry, and a top-level
    /// `false_clean_suspects` array of `{commit, path, kind, symbol,
    /// message}`, in replay order.
    pub fn add_to_json(&self, doc: &mut Value, records: &[MergeRecord]) {
        if let Some(summary) = doc.get_mut("summary").and_then(Value::as_object_mut) {
            summary.insert("removed_flagged".into(), json!(self.total_flagged(records)));
        }
        if let Some(merges) = doc.get_mut("merges").and_then(Value::as_array_mut) {
            for (entry, r) in merges.iter_mut().zip(records) {
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert(
                        "removed_flagged".into(),
                        json!(self.removed_flagged(&r.commit)),
                    );
                }
            }
        }
        let suspects: Vec<Value> = records
            .iter()
            .flat_map(|r| self.suspects(&r.commit))
            .map(|s| {
                json!({
                    "commit": s.commit,
                    "path": s.path,
                    "kind": s.kind,
                    "symbol": s.symbol,
                    "message": s.message,
                })
            })
            .collect();
        if let Some(obj) = doc.as_object_mut() {
            obj.insert("false_clean_suspects".into(), Value::Array(suspects));
        }
    }
}

/// Run the checks on the Yonk-merged worktree of `view`; the suspects in
/// the `removed` files.
fn check_view(view: &MergeView<'_>, removed: &BTreeSet<&str>) -> Result<Vec<Suspect>> {
    let mut suspects: Vec<Suspect> = merge_findings(view, Merged::Worktree)?
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .filter_map(|f| {
            let path = f.path?;
            removed.contains(path.as_str()).then(|| Suspect {
                commit: view.merge.commit.clone(),
                path,
                kind: f.kind.label(),
                symbol: f.symbol,
                message: f.message,
            })
        })
        .collect();
    suspects.sort_by(|a, b| (&a.path, a.kind, &a.symbol).cmp(&(&b.path, b.kind, &b.symbol)));
    suspects.dedup();
    Ok(suspects)
}

/// What the bench makes of the `added` files (Yonk conflicted, git merged
/// cleanly): see [`classify_added`]. Both lists sorted, never overlapping.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AddedVerdicts {
    /// Caught breaks: git's clean result there is broken.
    pub caught_breaks: Vec<String>,
    /// Clean merges refused: of the rest, the files the merge driver
    /// conflicts on on structure alone, with no finding in git's clean
    /// result (`MergeReport::refused_clean`, bead yonk-bokd). Still
    /// conflicts added; this only says why.
    pub refused_clean: Vec<String>,
}

/// Sorts the `added` files (Yonk conflicted, git merged cleanly).
///
/// Caught breaks: those whose plain-git result has a `broken-reference`
/// finding (a use of a name one side deleted or renamed), or that the merge
/// driver conflicts on because of a break in git's line merge (as in express
/// `8a5ecd3d8934`, see `driver_verdicts`). Clean merges refused: of the
/// others, those the merge driver conflicts on with `refused_clean` set.
/// `git_clean` is the plain-git run's stage-0 index
/// (path -> `"<mode> <oid>"`, see `replay::clean_entries`); `view` is
/// any view of the replay's worktree whose `conflicted` is plain git's
/// conflicted files. Like the suspects, every file either side changed is
/// checked, so a definition moved to another file is seen.
pub fn classify_added(
    view: &MergeView<'_>,
    git_clean: &BTreeMap<String, String>,
    added: &[String],
) -> Result<AddedVerdicts> {
    if added.is_empty() {
        return Ok(AddedVerdicts::default());
    }
    let mut paths: Vec<String> = merge_findings(view, Merged::Index(git_clean))?
        .into_iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .filter_map(|f| f.path)
        .filter(|p| added.contains(p))
        .collect();
    // The repo-wide checks miss some dangling names the merge driver sees
    // (express `8a5ecd3d8934`: a `var deprecate = require('depd')(...)`
    // one side deleted, a `deprecate(...)` call the other kept). So also
    // ask the merge driver itself, per file: a file it conflicts on while
    // counting a semantic break in git's clean result (`MergeReport::breaks`,
    // bead yonk-pxp6) is a caught break too.
    let rest: Vec<&String> = added.iter().filter(|p| !paths.contains(p)).collect();
    let mut refused_clean = Vec::new();
    if !rest.is_empty() {
        let (caught, refused) = driver_verdicts(view, &rest)?;
        paths.extend(caught);
        refused_clean = refused;
    }
    paths.sort_unstable();
    paths.dedup();
    refused_clean.retain(|p| !paths.contains(p));
    refused_clean.sort_unstable();
    refused_clean.dedup();
    Ok(AddedVerdicts {
        caught_breaks: paths,
        refused_clean,
    })
}

/// Of `paths`, those the merge driver (`merge_files_report` on the merge
/// base's, ours' and theirs' blobs) leaves conflicted while counting a
/// semantic break in git's clean line merge of the same inputs (first
/// list), and those it leaves conflicted as a refused clean merge, with no
/// break (second list). Each file is merged once. A path absent on a side,
/// binary, too large or not UTF-8 is in neither, and so is one whose merge
/// fails: it stays a plain conflict added.
fn driver_verdicts(view: &MergeView<'_>, paths: &[&String]) -> Result<(Vec<String>, Vec<String>)> {
    let (p1, p2) = (&view.merge.parent1, &view.merge.parent2);
    let mb = view.git_stdout(&["merge-base", p1, p2], "finding the merge base")?;
    let ancestor = String::from_utf8_lossy(&mb).trim().to_owned();
    if ancestor.is_empty() {
        bail!("no merge base");
    }
    let names: Vec<String> = paths
        .iter()
        .flat_map(|p| [&ancestor, p1, p2].map(|rev| format!("{rev}:{p}")))
        .collect();
    // `cat-file --batch` reads one object name per line.
    if names.iter().any(|n| n.contains('\n')) {
        return Ok((Vec::new(), Vec::new()));
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let blobs = cat_blobs(view, &refs)?;
    let opts = MergeOptions::default();
    let mut caught = Vec::new();
    let mut refused = Vec::new();
    for (path, three) in paths.iter().zip(names.chunks(3)) {
        let text = |n: &String| blobs.get(n.as_str()).and_then(|b| b.as_deref());
        let (Some(b), Some(o), Some(t)) = (text(&three[0]), text(&three[1]), text(&three[2]))
        else {
            continue;
        };
        if let Ok(r) = merge_files_report(Path::new(path.as_str()), b, o, t, &opts) {
            if r.outcome.conflicts() == 0 {
                continue;
            }
            if r.breaks > 0 {
                caught.push((*path).clone());
            } else if r.refused_clean {
                refused.push((*path).clone());
            }
        }
    }
    Ok((caught, refused))
}

/// Where a merge's result is read from.
#[derive(Clone, Copy)]
enum Merged<'a> {
    /// The files in the view's worktree.
    Worktree,
    /// Stage-0 index entries (path -> `"<mode> <oid>"`) saved after a merge;
    /// a changed path without one was deleted by the merge.
    Index(&'a BTreeMap<String, String>),
}

/// [`check_merge_in`] over every file either side of `view`'s merge changed
/// since the merge base, minus the view's conflicted files, with the merged
/// text read from `merged`; files neither side changed (a `go.mod`) are
/// read from the first parent's tree.
fn merge_findings(view: &MergeView<'_>, merged: Merged<'_>) -> Result<Vec<Finding>> {
    let (p1, p2) = (&view.merge.parent1, &view.merge.parent2);
    let mb = view.git_stdout(&["merge-base", p1, p2], "finding the merge base")?;
    let ancestor = String::from_utf8_lossy(&mb).trim().to_owned();
    if ancestor.is_empty() {
        bail!("no merge base");
    }
    // Path -> blob ids (ancestor, ours, theirs); a path changed on one side
    // keeps the ancestor's blob on the other.
    let mut paths: BTreeMap<String, [Option<String>; 3]> = BTreeMap::new();
    // Those either side changed, and those of them a file on one side.
    let (mut submodules, mut swapped) = (Vec::new(), Vec::new());
    for (slot, side) in [(1, p1), (2, p2)] {
        let raw = view.git_stdout(
            &[
                "diff",
                "--raw",
                "-z",
                "--no-renames",
                "--no-abbrev",
                "--no-ext-diff",
                "--ignore-submodules=none",
                &ancestor,
                side,
            ],
            "listing changed files",
        )?;
        let diff = parse_diff_raw(&raw);
        submodules.extend(diff.submodules);
        swapped.extend(diff.swapped);
        for (path, old, new) in diff.files {
            let e = paths
                .entry(path)
                .or_insert_with(|| [old.clone(), old.clone(), old]);
            e[slot] = new;
        }
    }
    let conflicted: BTreeSet<&str> = view.conflicted.iter().map(String::as_str).collect();
    paths.retain(|p, _| !conflicted.contains(p.as_str()));

    // The merged blob of a path, for `Merged::Index`: `None` when deleted.
    let index_oid = |path: &str| match merged {
        Merged::Index(entries) => entries.get(path).map(|e| e.rsplit(' ').next().unwrap_or(e)),
        Merged::Worktree => None,
    };
    let mut ids: Vec<&str> = paths
        .values()
        .flatten()
        .filter_map(|id| id.as_deref())
        .chain(paths.keys().filter_map(|p| index_oid(p)))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let blobs = cat_blobs(view, &ids)?;
    let text = |id: &Option<String>| match id {
        None => Some(""),
        Some(id) => blobs.get(id.as_str()).and_then(|b| b.as_deref()),
    };

    let mut files: Vec<(&str, &str, &str, &str, Cow<str>)> = Vec::new();
    for (path, [a, o, t]) in &paths {
        let (Some(a), Some(o), Some(t)) = (text(a), text(o), text(t)) else {
            continue; // binary, not UTF-8 or too large: nothing to check
        };
        let merged = match merged {
            Merged::Worktree => match std::fs::read(view.worktree.join(path)) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(s) if s.len() <= MAX_FILE_BYTES => share(s, [t, o, a]),
                    _ => continue,
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Cow::Borrowed(""),
                Err(_) => continue,
            },
            Merged::Index(_) => match index_oid(path) {
                None => Cow::Borrowed(""),
                Some(id) => match blobs.get(id).and_then(|b| b.as_deref()) {
                    Some(s) => Cow::Borrowed(s),
                    None => continue,
                },
            },
        };
        files.push((path, a, o, t, merged));
    }
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, base, ours, theirs, merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    // Files neither side changed (a `go.mod`, an imported decorator module)
    // come from ours' tree, as in `yonk check`; a changed one left out above
    // (conflicted, binary) is not read, and makes a listing it belongs in
    // unknown.
    let checked: BTreeSet<&str> = files.iter().map(|f| f.0).collect();
    let changed = paths.keys().chain(&swapped).map(String::as_str);
    let left_out = left_out(&conflicted, changed, &checked);
    let tree = ViewTree {
        view,
        rev: p1,
        merged,
        left_out: &left_out,
        submodules: &submodules,
        skip: &|p| paths.contains_key(p) || conflicted.contains(p),
    };
    Ok(check_merge_in(&versions, &tree))
}

/// The paths the merge changed that the checks don't get: the `conflicted`
/// ones, and those of `changed` that are not `checked` (not UTF-8, too large,
/// or a submodule on one side).
fn left_out<'a>(
    conflicted: &BTreeSet<&'a str>,
    changed: impl Iterator<Item = &'a str>,
    checked: &BTreeSet<&str>,
) -> Vec<&'a str> {
    let unread = changed.filter(|p| !checked.contains(p));
    conflicted.iter().copied().chain(unread).collect()
}

/// One commit's tree in the replay's worktree, as [`RepoFiles`] (bead
/// yonk-4wex): one `git cat-file --batch` with the replay's isolated git.
/// A path `skip` holds, a path git can't name on one line, or any git
/// error reads as absent.
struct ViewTree<'a> {
    view: &'a MergeView<'a>,
    rev: &'a str,
    /// Where the merge's result is, which `rev`'s tree is not.
    merged: Merged<'a>,
    skip: &'a dyn Fn(&str) -> bool,
    /// See [`left_out`].
    left_out: &'a [&'a str],
    /// The submodules either side added, changed or removed.
    submodules: &'a [String],
}

impl ViewTree<'_> {
    fn list(&self, dir: &str, deep: bool) -> Option<Vec<String>> {
        let unknown = (self.left_out, self.submodules);
        known_files(dir, self.rev, deep, self.skip, unknown, |args| {
            let out = self.view.git_stdout(args, "listing a directory").ok()?;
            String::from_utf8(out).ok()
        })
    }
}

impl RepoFiles for ViewTree<'_> {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let args = [
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            "--name-only",
            self.rev,
        ];
        let tree = self.view.git_stdout(&args, "listing a tree").ok()?;
        let tree = String::from_utf8(tree).ok()?;
        Some(paths_named(&tree, names))
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.list(dir, false)
    }

    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        self.list(dir, true)
    }

    /// From the merge's index: the one saved for [`Merged::Index`], as a
    /// later merge replaced it in the worktree.
    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        if paths.iter().any(|p| is_unmerged(p, self.view.conflicted)) {
            return None;
        }
        match self.merged {
            Merged::Index(entries) => files_among(paths, entries.iter().map(index_entry)),
            Merged::Worktree => {
                let args = ["ls-files", "--stage", "-z"];
                let out = self.view.git_stdout(&args, "listing merged files").ok()?;
                files_among(
                    paths,
                    parse_stage(&String::from_utf8(out).ok()?)?.into_iter(),
                )
            }
        }
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let specs = tree_specs(self.rev, paths, self.skip);
        let ids: Vec<&str> = specs.iter().flatten().map(String::as_str).collect();
        let Ok(mut blobs) = cat_blobs(self.view, &ids) else {
            return vec![None; paths.len()];
        };
        specs
            .iter()
            .map(|s| s.as_deref().and_then(|s| blobs.remove(s).flatten()))
            .collect()
    }
}

/// Whether the merge left `path` without a result: it is one of the
/// `conflicted`, or a file/directory conflict moved it to `path~side`.
fn is_unmerged(path: &str, conflicted: &[String]) -> bool {
    conflicted.iter().any(|c| {
        c.strip_prefix(path)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('~'))
    })
}

/// An entry of [`Merged::Index`] as [`files_among`] reads it: (path, mode).
fn index_entry<'a>((path, entry): (&'a String, &'a String)) -> (&'a str, &'a str) {
    let mode = entry.split(' ').next().unwrap_or(entry);
    (path, mode)
}

/// The (path, mode) of the stage-0 entries of `git ls-files --stage -z`;
/// `None` if one can't be read.
fn parse_stage(out: &str) -> Option<Vec<(&str, &str)>> {
    let mut entries = Vec::new();
    for entry in out.split_terminator('\0') {
        // "<mode> <oid> <stage>\t<path>"
        let (meta, path) = entry.split_once('\t')?;
        let mut meta = meta.split(' ');
        let (mode, stage) = (meta.next()?, meta.nth(1)?);
        if stage == "0" {
            entries.push((path, mode));
        }
    }
    Some(entries)
}

/// Those of `paths` that are files among `entries`, the (path, mode) of
/// everything in a merge's result, for [`RepoFiles::in_merged_tree`]. `None`
/// if that is unknown: a path is a submodule or lies in one, or holds U+FFFD,
/// which is how a name that is not UTF-8 is spelled.
pub fn files_among<'a>(
    paths: &[String],
    entries: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<Vec<String>> {
    if paths
        .iter()
        .any(|p| p.contains(char::REPLACEMENT_CHARACTER))
    {
        return None;
    }
    let mut files = BTreeSet::new();
    for (path, mode) in entries {
        if mode != "160000" {
            files.insert(path);
        } else if paths.iter().any(|p| submodule_hides(path, p, false)) {
            return None;
        }
    }
    let kept = paths.iter().filter(|p| files.contains(p.as_str()));
    Some(kept.cloned().collect())
}

/// [`files_in`], or [`files_under`] with `deep`; `None` too if one of
/// `left_out` belongs in the listing, or one of the changed `submodules` hides
/// a part of it. `rev`'s tree need not have either.
fn known_files(
    dir: &str,
    rev: &str,
    deep: bool,
    skip: &dyn Fn(&str) -> bool,
    (left_out, submodules): (&[&str], &[String]),
    ls: impl FnOnce(&[&str]) -> Option<String>,
) -> Option<Vec<String>> {
    let within = if deep { is_under_dir } else { is_in_dir };
    if left_out.iter().any(|p| within(p, dir))
        || submodules.iter().any(|s| submodule_hides(s, dir, deep))
    {
        return None;
    }
    if deep {
        files_under(dir, rev, skip, ls)
    } else {
        files_in(dir, rev, skip, ls)
    }
}

/// The files directly in `dir` (`""` is the root) of `rev`'s tree, without
/// those in `skip`; `None` when they are unknown. `ls` runs git with the given
/// arguments. A copy of `gitread::files_in`, because the bench's integration
/// tests compile this file without that module; a test in `gitread.rs` runs
/// both on the same trees.
pub fn files_in(
    dir: &str,
    rev: &str,
    skip: &dyn Fn(&str) -> bool,
    ls: impl FnOnce(&[&str]) -> Option<String>,
) -> Option<Vec<String>> {
    list(dir, rev, false, skip, ls)
}

/// The files at any depth below `dir`, by the rules of [`files_in`]. A
/// submodule below `dir` makes them unknown too.
pub fn files_under(
    dir: &str,
    rev: &str,
    skip: &dyn Fn(&str) -> bool,
    ls: impl FnOnce(&[&str]) -> Option<String>,
) -> Option<Vec<String>> {
    list(dir, rev, true, skip, ls)
}

/// [`files_in`], or [`files_under`] with `deep`.
fn list(
    dir: &str,
    rev: &str,
    deep: bool,
    skip: &dyn Fn(&str) -> bool,
    ls: impl FnOnce(&[&str]) -> Option<String>,
) -> Option<Vec<String>> {
    // Git would normalize such a path, or reject it.
    if !dir.is_empty() && dir.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return None;
    }
    // Without `--literal-pathspecs`, a leading `:` in `dir` is magic.
    let mut args = vec!["--literal-pathspecs", "ls-tree"];
    if deep {
        args.push("-r");
    }
    args.extend(["-z", "--full-tree", rev, "--"]);
    // The trailing slash lists what is in `dir`, not `dir` itself. The
    // directories above it are named to see a submodule among them: git lists
    // nothing for a path in one, as for a missing directory. With `-r`, it also
    // lists all that is in them.
    let children = format!("{dir}/");
    if !dir.is_empty() {
        args.extend(dir.match_indices('/').map(|(end, _)| &dir[..end]));
        args.push(&children);
    }
    let mut files = Vec::new();
    for entry in ls(&args)?.split_terminator('\0') {
        // "<mode> <type> <id>\t<path>"
        let (meta, path) = entry.split_once('\t')?;
        let kind = meta.split(' ').nth(1)?;
        let wanted = if deep {
            is_under_dir(path, dir)
        } else {
            is_in_dir(path, dir)
        };
        if kind == "commit" && submodule_hides(path, dir, deep) {
            return None;
        }
        if kind == "blob" && wanted && !skip(path) {
            files.push(path.to_owned());
        }
    }
    Some(files)
}

/// The paths of a NUL-terminated listing whose file name is one of `names`.
fn paths_named(tree: &str, names: &[String]) -> Vec<String> {
    let named = |p: &&str| names.iter().any(|n| p.rsplit('/').next() == Some(n));
    let paths = tree.split_terminator('\0').filter(named);
    paths.map(str::to_owned).collect()
}

/// The `rev:path` object name of each path, `None` for one that must not
/// be read: empty, holding whitespace (`cat-file --batch` reads one name
/// per line), or in `skip`.
fn tree_specs(rev: &str, paths: &[String], skip: &dyn Fn(&str) -> bool) -> Vec<Option<String>> {
    paths
        .iter()
        .map(|p| {
            let plain = !p.is_empty() && !p.contains(char::is_whitespace) && !skip(p);
            plain.then(|| format!("{rev}:{p}"))
        })
        .collect()
}

/// What [`parse_diff_raw`] reads.
#[derive(Debug, Default, PartialEq)]
struct RawDiff {
    /// (path, old blob, new blob), a blob `None` when the path is absent on
    /// that side. Paths in `submodules` are not here.
    files: Vec<(String, Option<String>, Option<String>)>,
    /// Paths that are a submodule on either side.
    submodules: Vec<String>,
    /// Those of `submodules` that are a file on the other side.
    swapped: Vec<String>,
}

/// Read the output of `git diff --raw -z --no-abbrev --no-renames`.
fn parse_diff_raw(out: &[u8]) -> RawDiff {
    let mut fields = out.split(|&b| b == 0);
    let mut diff = RawDiff::default();
    while let Some(meta) = fields.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = fields.next() else { break };
        let meta = String::from_utf8_lossy(meta);
        // ":<old mode> <new mode> <old id> <new id> <status>"
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old_id, new_id, _] = parts[..] else {
            continue;
        };
        let path = String::from_utf8_lossy(path).into_owned();
        if old_mode == "160000" || new_mode == "160000" {
            let no_file = |mode| mode == "160000" || mode == "000000";
            if !no_file(old_mode) || !no_file(new_mode) {
                diff.swapped.push(path.clone());
            }
            diff.submodules.push(path);
            continue;
        }
        let blob = |mode: &str, id: &str| {
            let file = mode.starts_with("100") || mode == "120000";
            (file && id.bytes().any(|b| b != b'0')).then(|| id.to_owned())
        };
        diff.files
            .push((path, blob(old_mode, old_id), blob(new_mode, new_id)));
    }
    diff
}

/// Read blobs with one `git cat-file --batch`: id -> text, `None` for a
/// blob that is not UTF-8 or larger than [`MAX_FILE_BYTES`].
fn cat_blobs(view: &MergeView<'_>, ids: &[&str]) -> Result<HashMap<String, Option<String>>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut child = view
        .git()
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("running git cat-file")?;
    let mut stdin = child.stdin.take().context("git cat-file's stdin")?;
    let stdout = child.stdout.take().context("git cat-file's stdout")?;
    let mut input = ids.join("\n");
    input.push('\n');
    // Write from another thread so a full stdout pipe can't deadlock us.
    let read = std::thread::scope(|s| {
        let writer = s.spawn(move || stdin.write_all(input.as_bytes()));
        let mut stdout = BufReader::new(stdout);
        let read = read_batch(&mut stdout, ids);
        // Close the pipe before the join: after an error, git still writes
        // to it, and so never reads the rest of the writer's input.
        drop(stdout);
        let _ = writer.join();
        read
    });
    let status = child.wait().context("waiting for git cat-file")?;
    let map = read?;
    if !status.success() {
        bail!("git cat-file failed");
    }
    Ok(map)
}

/// Read `git cat-file --batch`'s answers for `ids` from `r`, holding one
/// copy of each blob: id -> text, as [`cat_blobs`] returns it. A blob that is
/// too large is skipped without being loaded.
fn read_batch(r: &mut impl BufRead, ids: &[&str]) -> Result<HashMap<String, Option<String>>> {
    let mut map = HashMap::with_capacity(ids.len());
    for id in ids {
        let mut line = Vec::new();
        r.read_until(b'\n', &mut line).context("reading blobs")?;
        if line.pop() != Some(b'\n') {
            bail!("truncated git cat-file output");
        }
        let header = String::from_utf8_lossy(&line);
        // "<name> missing" for an object name that resolves to nothing (the
        // name, like `rev:path`, may itself contain spaces).
        if header.ends_with(" missing") {
            map.insert((*id).to_owned(), None);
            continue;
        }
        let mut parts = header.split(' ');
        let (Some(_), Some(kind)) = (parts.next(), parts.next()) else {
            bail!("unexpected git cat-file header: {header}");
        };
        if kind == "missing" {
            map.insert((*id).to_owned(), None);
            continue;
        }
        let size: u64 = parts
            .next()
            .and_then(|s| s.parse().ok())
            .with_context(|| format!("unexpected git cat-file header: {header}"))?;
        let mut body = r.by_ref().take(size);
        let (read, text) = match usize::try_from(size) {
            Ok(n) if n <= MAX_FILE_BYTES => {
                let mut bytes = Vec::with_capacity(n);
                let read = body.read_to_end(&mut bytes).context("reading blobs")?;
                (read as u64, String::from_utf8(bytes).ok())
            }
            _ => {
                let read = std::io::copy(&mut body, &mut std::io::sink());
                (read.context("reading blobs")?, None)
            }
        };
        let mut newline = Vec::new();
        r.by_ref()
            .take(1)
            .read_to_end(&mut newline)
            .context("reading blobs")?;
        if read != size || newline.is_empty() {
            bail!("truncated git cat-file output");
        }
        map.insert((*id).to_owned(), text);
    }
    Ok(map)
}

/// `text`, borrowed from the first of `known` equal to it, so a merged file
/// that is one side's is not held twice.
fn share<'b>(text: String, known: [&'b str; 3]) -> Cow<'b, str> {
    match known.into_iter().find(|k| *k == text) {
        Some(k) => Cow::Borrowed(k),
        None => Cow::Owned(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_specs_leave_out_skipped_and_unnameable_paths() {
        let paths: Vec<String> = ["go.mod", "a/go.mod", "x y.py", "", "app/deco.py"]
            .map(String::from)
            .into();
        let specs = tree_specs("abc", &paths, &|p| p == "a/go.mod");
        assert_eq!(
            specs,
            vec![
                Some("abc:go.mod".to_owned()),
                None,
                None,
                None,
                Some("abc:app/deco.py".to_owned()),
            ]
        );
    }

    #[test]
    fn the_merged_files_are_exact_or_unknown() {
        let stage = "100644 1 0\ta/empty\x00100755 2 0\ta b\x00120000 3 0\tlink\x00\
                     100644 4 1\tc\x00100644 5 3\tc\x00160000 6 0\tsub\x00";
        let entries = parse_stage(stage).unwrap();
        let kept = |paths: &[&str]| {
            let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
            files_among(&paths, entries.iter().copied())
        };
        let have = ["a/empty", "a b", "link"].map(String::from).to_vec();
        let asked = ["a/empty", "a b", "link", "c", "a", "gone", "subway"];
        assert_eq!(kept(&asked), Some(have));
        for path in ["sub", "sub/x/y", "a/\u{fffd}"] {
            assert_eq!(kept(&["a/empty", path]), None, "{path}");
        }
        for bad in ["100644 1 0\0", "100644\ta\0"] {
            assert_eq!(parse_stage(bad), None, "{bad:?}");
        }
        let index = BTreeMap::from([("s".to_owned(), "160000 1".to_owned())]);
        let asked = ["s/x".to_owned()];
        assert_eq!(files_among(&asked, index.iter().map(index_entry)), None);
        let conflicted = ["a/b".to_owned(), "d~HEAD".to_owned()];
        for (path, open) in [("a/b", true), ("d", true), ("a", false), ("a/bc", false)] {
            assert_eq!(is_unmerged(path, &conflicted), open, "{path}");
        }
    }

    #[test]
    fn paths_are_listed_by_exact_file_name() {
        let tree = "K.java\0a b/K.java\0a/XK.java\0K.java/x\0a/K.kt\0k.java\0";
        for (names, want) in [
            (&["K.java"][..], &["K.java", "a b/K.java"][..]),
            (&["K.java", "K.kt"], &["K.java", "a b/K.java", "a/K.kt"]),
            (&["L.java"], &[]),
            (&[], &[]),
        ] {
            let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            assert_eq!(paths_named(tree, &names), want, "{names:?}");
        }
        assert!(paths_named("", &["K.java".to_owned()]).is_empty());
    }

    #[test]
    fn a_directory_listing_is_exact_or_unknown() {
        let list = |out: Option<&str>| {
            files_in("d", "abc", &|p| p == "d/skip", |args| {
                let want = "--literal-pathspecs ls-tree -z --full-tree abc -- d/";
                assert_eq!(args.join(" "), want);
                out.map(str::to_owned)
            })
        };
        let ok = "100644 blob 1\td/f g\0";
        let rest = "100644 blob 1\td/skip\x00040000 tree 1\td/t\x00160000 commit 1\td/sub\x00";
        let some = Some(vec!["d/f g".to_owned()]);
        assert_eq!(list(Some(&format!("{ok}{rest}"))), some);
        assert_eq!(list(Some("")), Some(vec![]));
        // A git error, `d` itself a submodule, malformed entries.
        assert_eq!(list(None), None);
        assert_eq!(list(Some("160000 commit 1\td\0")), None);
        for bad in ["d/g\0", "100644\td/g\0"] {
            assert_eq!(list(Some(&format!("{ok}{bad}"))), None, "{bad:?}");
        }
        for dir in ["d/", "/", "../d", "d/./e"] {
            let listed = files_in(dir, "abc", &|_| false, |_| Some(String::new()));
            assert_eq!(listed, None, "{dir:?}");
        }
    }

    #[test]
    fn a_deep_listing_is_exact_or_unknown() {
        let list = |out: Option<&str>| {
            files_under("a/d", "abc", &|p| p == "a/d/skip", |args| {
                let want = "--literal-pathspecs ls-tree -r -z --full-tree abc -- a a/d/";
                assert_eq!(args.join(" "), want);
                out.map(str::to_owned)
            })
        };
        // Git lists all of `a`, because it is named.
        let ok = "100644 blob 1\ta/x\x00160000 commit 1\ta/sub\0\
                  100644 blob 1\ta/d/e/f\x00100644 blob 1\ta/d/skip\0\
                  100644 blob 1\ta/dd/g\0";
        assert_eq!(list(Some(ok)), Some(vec!["a/d/e/f".to_owned()]));
        assert_eq!(list(Some("")), Some(vec![]));
        assert_eq!(list(None), None);
        for bad in ["a", "a/d", "a/d/sub", "a/d/e/sub"] {
            let out = format!("{ok}160000 commit 1\t{bad}\0");
            assert_eq!(list(Some(&out)), None, "{bad:?}");
        }
        assert_eq!(list(Some(&format!("{ok}a/d/g\0"))), None);
    }

    #[test]
    fn conflicted_and_unreadable_files_are_left_out() {
        let conflicted = BTreeSet::from(["d/conflict"]);
        let changed = ["d/binary", "d/checked"];
        let checked = BTreeSet::from(["d/checked"]);
        assert_eq!(
            left_out(&conflicted, changed.into_iter(), &checked),
            ["d/conflict", "d/binary"]
        );
    }

    /// Also when git does not list the file, because only theirs added it.
    #[test]
    fn a_left_out_file_makes_its_directories_unknown() {
        let list = |dir: &str, deep, left_out: &[&str]| {
            let skip = |p: &str| p == "d/checked" || left_out.contains(&p);
            known_files(dir, "abc", deep, &skip, (left_out, &[]), |_| {
                let out = "100644 blob 1\td/checked\x00100644 blob 1\td/keep\0";
                Some(out.to_owned())
            })
        };
        let keep = Some(vec!["d/keep".to_owned()]);
        for (left_out, is_in, is_under) in [
            (&[][..], &keep, &keep),
            (&["e/new", "dd/new", "new"], &keep, &keep),
            (&["d/new"], &None, &None),
            (&["d/sub/new"], &keep, &None),
        ] {
            assert_eq!(&list("d", false, left_out), is_in, "{left_out:?}");
            assert_eq!(&list("d", true, left_out), is_under, "{left_out:?}");
        }
        assert_eq!(list("", true, &["d/sub/new"]), None);
    }

    /// Git does not list a submodule that only theirs has.
    #[test]
    fn a_changed_submodule_makes_its_directories_unknown() {
        let submodules = ["d/sub".to_owned()];
        let known = |dir: &str, deep| {
            let ls = |_: &[&str]| Some(String::new());
            known_files(dir, "abc", deep, &|_| false, (&[], &submodules), ls).is_some()
        };
        for (dir, shallow, deep) in [
            ("", true, false),
            ("d", true, false),
            ("d/sub", false, false),
            ("d/sub/x", false, false),
            ("d/subs", true, true),
            ("e", true, true),
        ] {
            assert_eq!(known(dir, false), shallow, "{dir:?}");
            assert_eq!(known(dir, true), deep, "{dir:?}");
        }
    }

    #[test]
    fn diff_raw_parsing() {
        let z = "0".repeat(40);
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let out = format!(
            ":100644 100644 {a} {b} M\0m.js\0:000000 100644 {z} {a} A\0new.py\0:160000 160000 {a} {b} M\0sub\0:100644 000000 {a} {z} D\0gone.go\0\
             :000000 160000 {z} {a} A\0d/added\0:160000 000000 {a} {z} D\0d/removed\0\
             :100644 160000 {a} {b} T\0d/was_file\0:160000 120000 {a} {b} T\0d/now_link\0"
        );
        let e = parse_diff_raw(out.as_bytes());
        assert_eq!(
            e.submodules,
            ["sub", "d/added", "d/removed", "d/was_file", "d/now_link"]
        );
        assert_eq!(e.swapped, ["d/was_file", "d/now_link"]);
        assert_eq!(
            e.files,
            vec![
                ("m.js".to_owned(), Some(a.clone()), Some(b.clone())),
                ("new.py".to_owned(), None, Some(a.clone())),
                ("gone.go".to_owned(), Some(a), None),
            ]
        );
    }

    #[test]
    fn read_batch_reads_each_answer() {
        let big = MAX_FILE_BYTES + 1;
        let oversized = [
            format!("a blob {big}\n").into_bytes(),
            vec![b'x'; big],
            b"\nb blob 3\nhi\n\n".to_vec(),
        ]
        .concat();
        let largest = [
            format!("a blob {MAX_FILE_BYTES}\n").into_bytes(),
            vec![b'x'; MAX_FILE_BYTES],
            b"\n".to_vec(),
        ]
        .concat();
        let full = "x".repeat(MAX_FILE_BYTES);
        type Want<'a> = &'a [(&'a str, Option<&'a str>)];
        let cases: &[(&str, &[u8], Want)] = &[
            ("no ids", b"", &[]),
            (
                "normal, with newlines in the body",
                b"a blob 4\nx\ny\n\nb blob 1\nz\n",
                &[("a", Some("x\ny\n")), ("b", Some("z"))],
            ),
            (
                "empty blob",
                b"a blob 0\n\nb blob 1\nz\n",
                &[("a", Some("")), ("b", Some("z"))],
            ),
            (
                "missing names, one with spaces",
                b"r:x y z.py missing\nq missing\nb blob 1\nz\n",
                &[("r:x y z.py", None), ("q", None), ("b", Some("z"))],
            ),
            (
                "not UTF-8",
                b"a blob 2\n\xff\xfe\nb blob 1\nz\n",
                &[("a", None), ("b", Some("z"))],
            ),
            (
                "oversized, then normal",
                &oversized,
                &[("a", None), ("b", Some("hi\n"))],
            ),
            ("the largest size", &largest, &[("a", Some(&full))]),
        ];
        for (name, input, want) in cases {
            let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
            // A small buffer splits headers and bodies over many reads.
            let mut r = BufReader::with_capacity(7, *input);
            let got = read_batch(&mut r, &ids).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert_eq!(got.len(), want.len(), "{name}");
            for (id, text) in *want {
                assert!(got[*id].as_deref() == *text, "{name}: {id}");
            }
        }
    }

    #[test]
    fn read_batch_rejects_bad_output() {
        let huge = format!("a blob {}\nx\n", u64::MAX);
        let cases: &[(&str, &[u8], &str)] = &[
            ("nothing", b"", "truncated"),
            ("half a header", b"a blob", "truncated"),
            ("half a body", b"a blob 5\nxy", "truncated"),
            ("no newline after the body", b"a blob 2\nxy", "truncated"),
            ("a huge size", huge.as_bytes(), "truncated"),
            ("one word", b"a\nx\n", "unexpected"),
            ("no size", b"a blob\nx\n", "unexpected"),
            ("a bad size", b"a blob -1\nx\n", "unexpected"),
        ];
        for (name, input, want) in cases {
            let e = read_batch(&mut &**input, &["a"]).expect_err(name);
            assert!(format!("{e:#}").contains(want), "{name}: {e:#}");
        }
    }

    #[test]
    fn share_borrows_an_equal_text() {
        let known = ["base", "ours", "theirs"];
        for k in known {
            assert!(matches!(share(k.to_owned(), known), Cow::Borrowed(b) if b == k));
        }
        assert!(matches!(share("merged".to_owned(), known), Cow::Owned(o) if o == "merged"));
    }
}
