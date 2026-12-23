//! `yonk preview <rev> [--into <rev>] [--json]`: dry-run merging `rev` into
//! `--into` (default `HEAD`) and report, per file, whether Yonk merges it
//! cleanly and whether plain git would conflict. Bead yonk-dff.18.
//!
//! The merge runs in memory on blobs read straight from the object database
//! (`git merge-base`, `git diff --raw`, one `git cat-file --batch`): the
//! working tree, the index, the config and every ref stay untouched (only
//! `merge.directoryRenames` is read), and no merge driver has to be
//! registered.
//!
//! Only files changed on both sides (or moved by a directory rename, below)
//! are listed: a file changed on one side takes that side's version, which
//! can't conflict. For each one:
//! - `clean`, with the strategy that merged it: `entity` (entity by entity),
//!   `structured` (lockfiles, `go.sum`, changelogs), `line` (whole-file line
//!   merge) or `trivial` (both sides made the same change);
//! - `conflict`, with the names of the top-level entities left in conflict
//!   (best effort: empty when the file has no entity parser or a version
//!   doesn't parse);
//! - `git_would_conflict`: whether git's own line merge (histogram, as
//!   `git merge` runs it) conflicts on the same file.
//!
//! A changelog both sides added entries to is merged with the side order the
//! driver would learn from the past merges reachable from `--into`
//! ([`crate::changelog_order::order_at`], bead yonk-72w9), so the preview
//! runs the same merge the driver will.
//!
//! Renames are followed the way `git merge` follows them (exact and
//! similar-content file renames, 50% similarity, rename limit 7000): a file
//! renamed on one side and edited on the other is merged at its new path and
//! listed with `renamed_from`. Both sides renaming one file to different paths
//! (rename/rename), or two files ending up at one path (rename/add,
//! rename/rename onto one path), is a `rename` conflict. The second is
//! conservative: git runs the driver on the two files, which may merge them.
//! Only two files with the same contents and mode are called clean.
//!
//! File modes merge too: a file both sides add, one of them executable, is a
//! `rename` conflict (two files at one path) even when its contents merge.
//!
//! Directory renames are inferred the way merge-ort infers them: when one
//! side removes a directory and the majority of its renamed files land in one
//! new directory, a file the other side adds (or renames) into the old
//! directory follows it to the new one. Such a file is listed too, with
//! `renamed_from` and the strategy `location`. As with `git merge`, what
//! happens next depends on `merge.directoryRenames`: unset or `conflict` (git's
//! default) is a file location conflict that leaves the merge unclean, `true`
//! moves the file silently, `false` turns the inference off. A file added
//! into a directory split evenly between new directories stays put and is a
//! `location` conflict, as git's "directory rename split" is. A directory
//! renamed on both sides is left alone. Split and majority are counted per
//! directory, as merge-ort counts them. Also as in merge-ort:
//! - a directory can be renamed to the top level (`src/old/f -> f` renames
//!   `src/old` to the root), but the top level is never renamed;
//! - a directory moved into its own subdirectory (`d/f -> d/sub/f`) still
//!   exists, so it is not renamed; one merged into its parent (`d/sub/f ->
//!   d/f`) is, and can move a file the other side renamed into it back to
//!   its old path. Such a rename back to itself is a `location` conflict
//!   whatever `merge.directoryRenames` says: git 2.43 merges it cleanly
//!   under `true`, but newer merge-ort releases conflict, so the preview
//!   takes the conservative answer rather than risk a false clean merge;
//! - directory renames are applied once, never chained: a rename into a
//!   directory the side itself renamed away is skipped (git's "Avoiding
//!   applying x -> z rename to x/f, because z itself was renamed").
//! - nor is a file moved whose path is one that a directory rename would send
//!   a new file of the other side to;
//! - a file whose new path is already a file or directory on the side that
//!   renamed the directory stays put and is a `location` conflict, whatever
//!   `merge.directoryRenames` says (git's "Existing file/dir ... in the way
//!   of implicit directory rename(s)").
//!
//! Exit codes: 0 every file merges cleanly, 1 at least one conflict, 2 on
//! error (bad revision, not a repository).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::line::{self, DiffAlgorithm};
use yonk_core::merge::{merge_files_report, MergeReport, MergeStrategy};
use yonk_core::parse::parse_entities;
use yonk_core::structured::changelog::with_side_order;
use yonk_core::{EntityKind, Language, MergeOptions, MergeOutcome};

use crate::gitread::{cat_blobs, commit, diff_raw, git, RawEntry, Renames};

/// The line diff `git merge` (merge-ort) uses, whatever `diff.algorithm` says.
const GIT_MERGE_DIFF: DiffAlgorithm = DiffAlgorithm::Histogram;

#[derive(Args, Debug)]
pub struct PreviewArgs {
    /// The branch or commit to merge.
    pub rev: String,
    /// The branch or commit to merge into (default: `HEAD`).
    #[arg(long, value_name = "REV", default_value = "HEAD")]
    pub into: String,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: PreviewArgs) -> Result<ExitCode> {
    let repo = std::env::current_dir().context("reading the current directory")?;
    let report = preview(&repo, &args.rev, &args.into)?;
    let mut out = std::io::stdout().lock();
    if args.json {
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&crate::json_out::stamp("preview", report.to_json()))?
        )?;
    } else {
        render_text(&report, &mut out)?;
    }
    out.flush()?;
    Ok(if report.clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

/// The whole dry run.
#[derive(Debug)]
pub struct Report {
    /// The revision merged, as given.
    pub rev: String,
    /// The revision merged into, as given.
    pub into: String,
    /// The merge base commit.
    pub base: String,
    /// One entry per file changed on both sides, sorted by path.
    pub files: Vec<FileOutcome>,
    pub total: Totals,
    /// Whether every file merges cleanly.
    pub clean: bool,
}

#[derive(Debug, Default)]
pub struct Totals {
    /// Files changed on either side.
    pub changed: usize,
    /// Files listed: changed on both sides, or moved by a directory rename.
    pub both: usize,
    pub clean: usize,
    pub conflicted: usize,
    /// Files plain git would leave in conflict.
    pub git_would_conflict: usize,
}

#[derive(Debug)]
pub struct FileOutcome {
    /// The path the merged file ends up at.
    pub path: String,
    /// The merge base's path, when one side renamed the file; for a file a
    /// directory rename moves, its path before the move.
    pub renamed_from: Option<String>,
    /// `clean` or `conflict`.
    pub outcome: &'static str,
    /// `entity`, `structured`, `line`, `trivial`, `delete` (modified on one
    /// side, deleted on the other), `rename` (renamed to different paths, or
    /// two files ending up at one path, also when only their modes differ),
    /// `location` (moved by the other side's directory rename) or `binary`.
    pub strategy: &'static str,
    /// Conflict blocks Yonk leaves (0 when clean).
    pub conflicts: usize,
    /// Top-level entities left in conflict (best effort).
    pub entities: Vec<String>,
    pub git_would_conflict: bool,
}

impl Report {
    /// The `--json` document.
    pub fn to_json(&self) -> serde_json::Value {
        let files: Vec<serde_json::Value> = self
            .files
            .iter()
            .map(|f| {
                serde_json::json!({
                    "path": f.path,
                    "renamed_from": f.renamed_from,
                    "outcome": f.outcome,
                    "strategy": f.strategy,
                    "conflicts": f.conflicts,
                    "entities": f.entities,
                    "git_would_conflict": f.git_would_conflict,
                })
            })
            .collect();
        let t = &self.total;
        serde_json::json!({
            "rev": self.rev,
            "into": self.into,
            "base": self.base,
            "files": files,
            "total": {
                "changed": t.changed,
                "both": t.both,
                "clean": t.clean,
                "conflicted": t.conflicted,
                "git_would_conflict": t.git_would_conflict,
            },
            "clean": self.clean,
        })
    }
}

/// One file of the merge base (or one file added on a side), followed
/// through each side: where it ends up and with which blob.
struct Slot {
    /// The blob in the merge base (`None`: added on a side).
    base: Option<String>,
    /// Per side (ours, theirs): the path and blob it ends up with.
    sides: [(String, Option<String>); 2],
    changed: [bool; 2],
    /// Per side: the path before the other side's directory rename moved it.
    moved: [Option<String>; 2],
    /// A directory rename covers it, but it stays where the side put it: the
    /// other side split that directory between new directories, or already
    /// has a file or directory at the new path. Either way git conflicts.
    stays: bool,
}

impl Slot {
    /// Whether the sides renamed the file `key` to different paths.
    fn renamed_apart(&self, key: &str) -> bool {
        let [(p0, _), (p1, _)] = &self.sides;
        p0 != p1 && p0 != key && p1 != key
    }
}

/// The path(s) a slot ends up at: a side's new path when it renamed the file
/// (both, when the sides renamed it to different paths), else its own.
fn slot_paths<'a>(key: &'a str, slot: &'a Slot) -> Vec<&'a str> {
    let mut paths: Vec<&str> = slot
        .sides
        .iter()
        .map(|(p, _)| p.as_str())
        .filter(|p| *p != key)
        .collect();
    paths.dedup();
    if paths.is_empty() {
        paths.push(key);
    }
    paths
}

/// Merge `rev` into `into` in memory, inside `repo`.
pub fn preview(repo: &Path, rev: &str, into: &str) -> Result<Report> {
    let ours = commit(repo, into)?;
    let theirs = commit(repo, rev)?;
    let base = git(repo, &["merge-base", &ours, &theirs])
        .with_context(|| format!("`{into}` and `{rev}` have no common ancestor"))?
        .trim()
        .to_string();

    // Keyed by the merge base's path (a rename's source), or by the added
    // path for a file the base lacks.
    let mut slots: BTreeMap<String, Slot> = BTreeMap::new();
    let diffs = [
        diff_raw(repo, &base, &ours, Renames::Detect)?,
        diff_raw(repo, &base, &theirs, Renames::Detect)?,
    ];
    let mode = dir_rename_mode(repo);
    let dir_renames = if mode == DirRenames::Off {
        [BTreeMap::new(), BTreeMap::new()]
    } else {
        let mut d = [
            dir_renames(repo, &ours, &diffs[0])?,
            dir_renames(repo, &theirs, &diffs[1])?,
        ];
        // A directory both sides renamed is left alone (merge-ort does too).
        let both: Vec<String> = d[0]
            .keys()
            .filter(|k| d[1].contains_key(*k))
            .cloned()
            .collect();
        for k in &both {
            d[0].remove(k);
            d[1].remove(k);
        }
        d
    };
    for (side, entries) in diffs.into_iter().enumerate() {
        for e in entries {
            let key = e.from.unwrap_or_else(|| e.path.clone());
            let slot = slots.entry(key.clone()).or_insert_with(|| Slot {
                base: e.old.clone(),
                sides: [(key.clone(), e.old.clone()), (key.clone(), e.old.clone())],
                changed: [false; 2],
                moved: [None, None],
                stays: false,
            });
            slot.sides[side] = (e.path, e.new);
            slot.changed[side] = true;
        }
    }
    // Whether side `s` added the file, or renamed it, to where it is.
    let new_here = |key: &str, slot: &Slot, s: usize| {
        let (path, blob) = &slot.sides[s];
        slot.changed[s] && blob.is_some() && (slot.base.is_none() || path != key)
    };
    // Per side: where the other side's directory renames would send its new
    // paths, chained or not.
    let mut sent: [BTreeSet<String>; 2] = Default::default();
    for (key, slot) in &slots {
        for s in (0..2).filter(|&s| new_here(key, slot, s)) {
            let to = moved_path(&dir_renames[1 - s], &BTreeMap::new(), &slot.sides[s].0);
            sent[s].extend(to.flatten());
        }
    }
    // A path a side adds, or renames a file to, inside a directory the other
    // side renamed follows that directory.
    for (key, slot) in slots.iter_mut() {
        for s in 0..2 {
            if !new_here(key, slot, s) {
                continue;
            }
            let path = &slot.sides[s].0;
            match moved_path(&dir_renames[1 - s], &dir_renames[s], path) {
                // As in merge-ort, a path a file of the other side would be
                // sent to is not moved on.
                Some(Some(_)) if sent[1 - s].contains(path) => {}
                Some(Some(to)) => {
                    let from = std::mem::replace(&mut slot.sides[s].0, to);
                    slot.moved[s] = Some(from);
                }
                // A split directory: the file stays, and git conflicts.
                Some(None) => slot.stays = true,
                None => {}
            }
        }
    }
    keep_paths_in_the_way(repo, &base, [&ours, &theirs], &mut slots)?;
    let mut total = Totals {
        changed: slots.len(),
        ..Totals::default()
    };

    // Where each slot ends up: one path, or two when the sides renamed it
    // to different paths (rename/rename). A path two slots end up at is a
    // rename/add or rename/rename collision.
    let mut targets: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (key, slot) in &slots {
        // A side that changed the file and left one: without it, the file
        // is deleted (on both sides, or on one and untouched on the other).
        let kept = (0..2).any(|s| slot.changed[s] && slot.sides[s].1.is_some());
        if !kept {
            continue;
        }
        for path in slot_paths(key, slot) {
            targets.entry(path).or_default().push(key);
        }
    }
    let mut collided: BTreeMap<&str, &str> = BTreeMap::new(); // key -> path
    let mut same: BTreeSet<&str> = BTreeSet::new();
    for (path, keys) in &targets {
        if keys.len() > 1 {
            if same_file(path, keys, &slots, mode) {
                same.insert(path);
            }
            for key in keys {
                collided.entry(key).or_insert(path);
            }
        }
    }
    // Equal contents are not enough: the modes must merge too. A file with a
    // base always has a side that kept its mode, unless its type changed.
    let added_twice = slots
        .iter()
        .filter(|(_, s)| s.base.is_none() && s.sides.iter().all(|(_, blob)| blob.is_some()));
    let keys: BTreeSet<&str> = added_twice
        .map(|(key, _)| key.as_str())
        .chain(same.iter().flat_map(|path| targets[path].iter().copied()))
        .collect();
    let modes = merged_modes(repo, [&base, &ours, &theirs], &keys, &slots)?;
    same.retain(|path| {
        let mode = &modes[targets[path][0]];
        mode.is_some() && targets[path].iter().all(|key| modes[key] == *mode)
    });

    let mut ids: Vec<&str> = slots
        .values()
        .filter(|s| s.changed[0] && s.changed[1])
        .flat_map(|s| [&s.base, &s.sides[0].1, &s.sides[1].1])
        .filter_map(|id| id.as_deref())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let blobs = cat_blobs(repo, &ids)?;

    let mut files = Vec::new();
    for (key, slot) in &slots {
        let [(_, o), (_, t)] = &slot.sides;
        let moved = slot.moved.iter().flatten().next();
        // A directory rename moved the file back to its own base path:
        // newer merge-ort releases conflict on it even when
        // `merge.directoryRenames` is `true`, so never call it clean.
        let to_self = moved.is_some() && slot.base.is_some() && slot_paths(key, slot)[0] == key;
        let renamed_from = |path: &str| {
            if slot.base.is_none() {
                moved.filter(|m| m.as_str() != path).cloned()
            } else {
                (path != key).then(|| key.clone())
            }
        };
        let rename_conflict = |path: &str| FileOutcome {
            path: path.to_string(),
            renamed_from: renamed_from(path),
            outcome: "conflict",
            strategy: "rename",
            conflicts: 1,
            entities: Vec::new(),
            git_would_conflict: true,
        };
        if slot.renamed_apart(key) {
            // Both sides renamed it, to different paths.
            files.push(rename_conflict(key));
        } else if let Some(path) = collided.get(key.as_str()) {
            files.push(if same.contains(path) {
                FileOutcome {
                    outcome: "clean",
                    strategy: "trivial",
                    conflicts: 0,
                    git_would_conflict: false,
                    ..rename_conflict(path)
                }
            } else {
                rename_conflict(path)
            });
        } else if !(slot.changed[0] && slot.changed[1]) {
            // Changed on one side only: that side's version wins, at the
            // path the other side's directory rename gives it.
            if moved.is_some() || slot.stays {
                let path = slot_paths(key, slot)[0];
                let clean = mode == DirRenames::Move && !slot.stays && !to_self;
                files.push(FileOutcome {
                    path: path.to_string(),
                    renamed_from: renamed_from(path),
                    outcome: if clean { "clean" } else { "conflict" },
                    strategy: "location",
                    conflicts: usize::from(!clean),
                    entities: Vec::new(),
                    git_would_conflict: !clean,
                });
            }
        } else {
            let path = slot_paths(key, slot)[0];
            let mut f = preview_file(repo, &ours, path, &slot.base, o, t, &blobs);
            f.renamed_from = renamed_from(path);
            if modes.get(key.as_str()).is_some_and(Option::is_none) {
                f.git_would_conflict = true;
                if f.outcome == "clean" {
                    f.outcome = "conflict";
                    f.strategy = "rename";
                    f.conflicts = 1;
                }
            }
            if (moved.is_some() && mode == DirRenames::Conflict) || slot.stays || to_self {
                // git also reports a file location conflict.
                f.git_would_conflict = true;
                if f.outcome == "clean" {
                    f.outcome = "conflict";
                    f.strategy = "location";
                    f.conflicts = 1;
                }
            }
            files.push(f);
        }
    }
    files.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.renamed_from.cmp(&b.renamed_from))
    });
    total.both = files.len();
    for f in &files {
        if f.outcome == "clean" {
            total.clean += 1;
        } else {
            total.conflicted += 1;
        }
        total.git_would_conflict += usize::from(f.git_would_conflict);
    }
    Ok(Report {
        rev: rev.to_string(),
        into: into.to_string(),
        base,
        clean: total.conflicted == 0,
        files,
        total,
    })
}

/// Whether the files `keys` that end up at `path` are one from each side with
/// the same contents, which git merges cleanly when their modes are the same
/// too (the caller checks, with [`merged_modes`]). Not when git conflicts
/// whatever the contents: a renamed file the other side deleted, or a
/// directory rename unless `merge.directoryRenames` is `true`. A renamed file
/// the other side edited has contents only a merge knows: not the same.
fn same_file(path: &str, keys: &[&str], slots: &BTreeMap<String, Slot>, mode: DirRenames) -> bool {
    let mut blobs: [Option<&String>; 2] = [None, None];
    for &key in keys {
        let slot = &slots[key];
        let Some(s) = (0..2).find(|&s| slot.changed[s] && slot.sides[s].0 == path) else {
            return false;
        };
        let moved = slot.moved.iter().any(Option::is_some);
        if slot.stays
            || (moved && (mode != DirRenames::Move || key == path))
            || slot.renamed_apart(key)
            || slot.sides[1 - s].1 != slot.base
            || blobs[s].is_some()
        {
            return false;
        }
        blobs[s] = slot.sides[s].1.as_ref();
    }
    blobs[0].is_some() && blobs[0] == blobs[1]
}

/// The mode the file of each of `keys` has after the merge, as merge-ort
/// merges modes: the one a side changed, or `None` when both sides changed it
/// differently (always so when both added the file with different modes).
/// `commits` are the base, ours and theirs. Runs no git command for no keys.
fn merged_modes<'a>(
    repo: &Path,
    commits: [&str; 3],
    keys: &BTreeSet<&'a str>,
    slots: &BTreeMap<String, Slot>,
) -> Result<BTreeMap<&'a str, Option<String>>> {
    // Where the file is in each commit, if it is there.
    let path_in = |key: &'a str, n: usize| -> Option<String> {
        let slot = &slots[key];
        let Some(s) = n.checked_sub(1) else {
            return slot.base.as_ref().map(|_| key.to_string());
        };
        let (path, blob) = &slot.sides[s];
        let path = slot.moved[s].as_ref().unwrap_or(path);
        blob.as_ref().map(|_| path.clone())
    };
    let mut found: [BTreeMap<&str, String>; 3] = Default::default();
    for (n, commit) in commits.into_iter().enumerate() {
        let paths: Vec<(&str, String)> = keys
            .iter()
            .filter_map(|key| Some((*key, path_in(key, n)?)))
            .collect();
        let asked: Vec<&str> = paths.iter().map(|(_, p)| p.as_str()).collect();
        let modes = file_modes(repo, commit, &asked)?;
        for (key, path) in &paths {
            let mode = modes
                .get(path)
                .with_context(|| format!("`{path}` is not in {commit}"))?;
            found[n].insert(key, mode.clone());
        }
    }
    let merged = |key: &str| {
        let [b, o, t] = found.each_ref().map(|modes| modes.get(key));
        match (o, t) {
            (mode, None) | (None, mode) => mode.cloned(),
            _ if o == t || t == b => o.cloned(),
            _ if o == b => t.cloned(),
            _ => None,
        }
    };
    Ok(keys.iter().map(|key| (*key, merged(key))).collect())
}

/// The modes (`100644`, `100755`, `120000`) of the files `paths` in `commit`.
fn file_modes(repo: &Path, commit: &str, paths: &[&str]) -> Result<BTreeMap<String, String>> {
    let mut modes = BTreeMap::new();
    // In chunks: a command line has a maximum length.
    for paths in paths.chunks(256) {
        let mut args = vec!["--literal-pathspecs", "ls-tree", "-z", "--full-tree"];
        args.extend([commit, "--"]);
        args.extend(paths);
        // "<mode> <type> <id>\t<path>"
        for line in git(repo, &args)?.split_terminator('\0') {
            let entry = line.split_once('\t');
            let Some((mode, path)) = entry.and_then(|(m, p)| Some((m.split_once(' ')?.0, p)))
            else {
                bail!("unexpected `git ls-tree` line: {line}");
            };
            modes.insert(path.to_string(), mode.to_string());
        }
    }
    Ok(modes)
}

/// Undo the directory-rename moves whose new path is already a file or
/// directory on either side or in the base: merge-ort
/// leaves such a file where it was and conflicts ("Existing file/dir at ...
/// in the way of implicit directory rename(s)"). It does the same with two
/// files of one side that would move to one path ("Cannot map more than one
/// path"). A new path that only the other side puts a changed file at is left
/// to the collision check, and one that is the file's own base path (moved
/// back where it was) is not in the way.
fn keep_paths_in_the_way(
    repo: &Path,
    base: &str,
    commits: [&str; 2],
    slots: &mut BTreeMap<String, Slot>,
) -> Result<()> {
    if !slots.values().any(|s| s.moved.iter().any(Option::is_some)) {
        return Ok(());
    }
    // Per side: the paths its changed files end up at by themselves, and how
    // many files a directory rename sends to each path.
    let mut ends: [BTreeSet<String>; 2] = Default::default();
    let mut sent: [BTreeMap<String, usize>; 2] = Default::default();
    for slot in slots.values() {
        for s in 0..2 {
            let (path, blob) = &slot.sides[s];
            if slot.moved[s].is_some() {
                *sent[s].entry(path.clone()).or_default() += 1;
            } else if slot.changed[s] && blob.is_some() {
                ends[s].insert(path.clone());
            }
        }
    }
    for s in 0..2 {
        let in_way = |key: &str, slot: &Slot| {
            let to = &slot.sides[s].0;
            slot.moved[s].is_some()
                && to != key
                && (ends[s].contains(to) || sent[s][to] > 1 || !ends[1 - s].contains(to))
        };
        let wanted: Vec<String> = slots
            .iter()
            .filter(|(key, slot)| in_way(key, slot))
            .map(|(_, slot)| slot.sides[s].0.clone())
            .collect();
        if wanted.is_empty() {
            continue;
        }
        let asked: Vec<&str> = wanted.iter().map(String::as_str).collect();
        // As merge-ort's `path_in_way`: the new path is in the way when it
        // is a file or directory on either side, or in the base (a path the
        // renaming side deleted still blocks the move).
        let mut present: BTreeSet<String> = BTreeSet::new();
        for commit in [commits[1 - s], commits[s], base] {
            present.extend(
                paths_present(repo, commit, &asked)?
                    .into_iter()
                    .map(str::to_string),
            );
        }
        for (key, slot) in slots.iter_mut() {
            let to = &slot.sides[s].0;
            if in_way(key, slot) && (present.contains(to) || sent[s][to] > 1) {
                if let Some(from) = slot.moved[s].take() {
                    slot.sides[s].0 = from;
                }
                slot.stays = true;
            }
        }
    }
    Ok(())
}

/// `merge.directoryRenames`, as `git merge` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirRenames {
    /// `false`: no directory rename inference.
    Off,
    /// `conflict` (the default): move the file, and report a conflict.
    Conflict,
    /// `true`: move the file, cleanly.
    Move,
}

fn dir_rename_mode(repo: &Path) -> DirRenames {
    let value = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["config", "--get", "merge.directoryRenames"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .to_ascii_lowercase()
        });
    parse_dir_rename_mode(value.as_deref())
}

fn parse_dir_rename_mode(value: Option<&str>) -> DirRenames {
    match value {
        Some("true" | "yes" | "on" | "1") => DirRenames::Move,
        Some("false" | "no" | "off" | "0") => DirRenames::Off,
        _ => DirRenames::Conflict,
    }
}

/// The parent directory of a path (`""` at the top level).
fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

/// For each file rename `old -> new`, the directory pairs it implies, as
/// merge-ort counts them: the parent directories with their common trailing
/// components, from the files' own directories up to the part that differs.
/// `a/b/c/f -> x/b/c/f` implies `a/b/c -> x/b/c`, `a/b -> x/b` and `a -> x`.
/// A directory can be renamed to the top level (`""`): `a/b/f -> b/f`
/// implies `a/b -> b` and `a -> ""`. The top level itself always exists, so
/// it is never renamed: a rename out of it implies nothing.
fn implied_dir_pairs<'a>(old: &'a str, new: &'a str) -> Vec<(&'a str, &'a str)> {
    let (mut od, mut nd) = (parent(old), parent(new));
    let mut pairs = Vec::new();
    while !od.is_empty() && od != nd {
        pairs.push((od, nd));
        if nd.is_empty() {
            break;
        }
        let (ol, nl) = (od.rsplit('/').next(), nd.rsplit('/').next());
        if ol != nl {
            break;
        }
        (od, nd) = (parent(od), parent(nd));
    }
    pairs
}

/// The directories one side renamed (old -> new): the side removed the old
/// directory, and one new directory got a strict majority of the renames
/// out of it. A tie (a split directory) maps to `None`: `git merge` reports
/// a "directory rename split" conflict for a file the other side adds there.
fn dir_renames(
    repo: &Path,
    commit: &str,
    diff: &[RawEntry],
) -> Result<BTreeMap<String, Option<String>>> {
    let mut votes: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    for e in diff {
        let Some(from) = &e.from else { continue };
        for (od, nd) in implied_dir_pairs(from, &e.path) {
            *votes.entry(od).or_default().entry(nd).or_default() += 1;
        }
    }
    if votes.is_empty() {
        return Ok(BTreeMap::new());
    }
    let dirs: Vec<&str> = votes.keys().copied().collect();
    let present = paths_present(repo, commit, &dirs)?;
    let mut renames = BTreeMap::new();
    for (od, targets) in votes {
        if present.contains(od) {
            continue;
        }
        let best = targets.values().copied().max().unwrap_or(0);
        let mut winners = targets.iter().filter(|(_, n)| **n == best);
        let to = match (winners.next(), winners.next()) {
            (Some((nd, _)), None) => Some((*nd).to_string()),
            _ => None,
        };
        renames.insert(od.to_string(), to);
    }
    Ok(renames)
}

/// What the deepest directory the other side renamed (`renames`) does to a
/// path a side adds or renames a file to: moves it (`Some(Some(new path))`),
/// or is split (`Some(None)`). `None` when no directory rename applies, and,
/// as in merge-ort, when the target directory is one the side itself renamed
/// away (`own`): directory renames are applied once, never chained, so a file
/// the side moved into `x` while the other side renamed `x -> z` and the
/// side renamed `z -> y` stays in `x`.
fn moved_path(
    renames: &BTreeMap<String, Option<String>>,
    own: &BTreeMap<String, Option<String>>,
    path: &str,
) -> Option<Option<String>> {
    let mut dir = parent(path);
    while !dir.is_empty() {
        if let Some(to) = renames.get(dir) {
            let Some(to) = to else { return Some(None) };
            if matches!(own.get(to), Some(Some(_))) {
                return None;
            }
            // Renamed to the top level: drop the leading `/` too.
            let rest = &path[dir.len()..];
            let rest = if to.is_empty() {
                rest.strip_prefix('/').unwrap_or(rest)
            } else {
                rest
            };
            return Some(Some(format!("{to}{rest}")));
        }
        dir = parent(dir);
    }
    None
}

/// Which of `paths` exist in `commit`'s tree, in one `git cat-file
/// --batch-check`. A path with a newline can't be asked and counts as present
/// (so no directory rename is inferred from it).
fn paths_present<'a>(repo: &Path, commit: &str, paths: &[&'a str]) -> Result<BTreeSet<&'a str>> {
    let (asked, odd): (Vec<&str>, Vec<&str>) = paths.iter().partition(|p| !p.contains('\n'));
    let mut present: BTreeSet<&str> = odd.into_iter().collect();
    if asked.is_empty() {
        return Ok(present);
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "--batch-check"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("running git cat-file")?;
    let input: String = asked.iter().map(|p| format!("{commit}:{p}\n")).collect();
    let mut stdin = child.stdin.take().context("git cat-file stdin")?;
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let mut out = String::new();
    child
        .stdout
        .take()
        .context("git cat-file stdout")?
        .read_to_string(&mut out)?;
    let status = child.wait()?;
    let _ = writer.join();
    if !status.success() {
        bail!("git cat-file failed");
    }
    let lines: Vec<&str> = out.lines().collect();
    if lines.len() != asked.len() {
        bail!("truncated git cat-file output");
    }
    for (p, line) in asked.into_iter().zip(lines) {
        if !line.ends_with(" missing") {
            present.insert(p);
        }
    }
    Ok(present)
}

/// The conflicts git's own line merge leaves.
fn line_conflicts(r: &MergeReport, b: &str, o: &str, t: &str, opts: &MergeOptions) -> usize {
    r.line_conflicts.unwrap_or_else(|| {
        line::merge_lines_with_options(b, o, t, &Default::default(), &opts.line).conflicts
    })
}

/// One file changed on both sides; blob ids `None` = absent on that side.
/// `into` is the commit merged into, whose past merges set a changelog's
/// side order as they would for the driver there.
fn preview_file(
    repo: &Path,
    into: &str,
    path: &str,
    b: &Option<String>,
    o: &Option<String>,
    t: &Option<String>,
    blobs: &HashMap<&str, Option<String>>,
) -> FileOutcome {
    let outcome = |clean: bool, strategy, conflicts, entities, git: bool| FileOutcome {
        path: path.to_string(),
        renamed_from: None,
        outcome: if clean { "clean" } else { "conflict" },
        strategy,
        conflicts,
        entities,
        git_would_conflict: git,
    };
    if o == t {
        // Same change (or both deleted): git and Yonk agree, nothing to merge.
        return outcome(true, "trivial", 0, Vec::new(), false);
    }
    if b.is_some() && (o.is_none() || t.is_none()) {
        // Modified on one side, deleted on the other.
        return outcome(false, "delete", 1, Vec::new(), true);
    }
    if b.is_some() && (b == o || b == t) {
        // Edited on one side, only renamed on the other: the edit wins, also
        // when the file is binary.
        return outcome(true, "trivial", 0, Vec::new(), false);
    }
    let text = |id: &Option<String>| -> Option<&str> {
        match id {
            None => Some(""),
            Some(id) => blobs.get(id.as_str()).and_then(|t| t.as_deref()),
        }
    };
    let (Some(bt), Some(ot), Some(tt)) = (text(b), text(o), text(t)) else {
        // Binary or not UTF-8, and the sides differ: neither can merge it.
        return outcome(false, "binary", 1, Vec::new(), true);
    };
    let file = Path::new(path);
    let opts = merge_options();
    let report = merge_driver(repo, into, file, bt, ot, tt, &opts);
    let git_conflicts = line_conflicts(&report, bt, ot, tt, &opts);
    let strategy = match report.strategy {
        MergeStrategy::Trivial => "trivial",
        MergeStrategy::Entity if report.entities.is_none() => "structured",
        MergeStrategy::Entity | MergeStrategy::GitIdentical => "entity",
        MergeStrategy::Line(_) => "line",
    };
    match &report.outcome {
        MergeOutcome::Clean(_) => outcome(true, strategy, 0, Vec::new(), git_conflicts > 0),
        MergeOutcome::Conflict { conflicts, .. } => outcome(
            false,
            strategy,
            (*conflicts).max(1),
            conflicted_entities(file, bt, ot, tt, &opts),
            git_conflicts > 0,
        ),
    }
}

/// The options the merge driver merges with, as far as they decide whether a
/// merge is clean and what a clean merge contains.
fn merge_options() -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm: GIT_MERGE_DIFF,
            ..Default::default()
        },
        ..MergeOptions::default()
    }
}

/// The merge driver's merge of `path` into the commit `into`, with the
/// changelog side order the driver would learn there (bead yonk-72w9).
fn merge_driver(
    repo: &Path,
    into: &str,
    path: &Path,
    b: &str,
    o: &str,
    t: &str,
    opts: &MergeOptions,
) -> MergeReport {
    let order = crate::changelog_order::order_at(repo, into, path, b, o, t);
    with_side_order(order, || merge_one(path, b, o, t, opts))
}

/// The merge driver's merge: entity merge, falling back to the whole-file
/// line merge on any error. A conflicted text is never reported as clean.
fn merge_one(path: &Path, b: &str, o: &str, t: &str, opts: &MergeOptions) -> MergeReport {
    match merge_files_report(path, b, o, t, opts) {
        Ok(r) => r,
        Err(_) => {
            // Fallback is sacred.
            let m = line::merge_lines_with_options(b, o, t, &Default::default(), &opts.line);
            let conflicts = m.conflicts;
            MergeReport {
                outcome: if conflicts == 0 {
                    MergeOutcome::Clean(m.text)
                } else {
                    MergeOutcome::Conflict {
                        merged: m.text,
                        conflicts,
                    }
                },
                strategy: MergeStrategy::Line(yonk_core::merge::FallbackReason::ParseError),
                entities: None,
                import_sets: 0,
                breaks: 0,
                refused_clean: false,
                config_clash: None,
                config_break: None,
                line_conflicts: Some(conflicts),
            }
        }
    }
}

/// Names of the top-level entities a conflicted merge leaves in conflict:
/// those that both sides changed differently and whose own three versions
/// don't merge cleanly. Empty when the language has no entity parser or a
/// version fails to parse.
fn conflicted_entities(path: &Path, b: &str, o: &str, t: &str, opts: &MergeOptions) -> Vec<String> {
    let Some(lang) = Language::from_path(path) else {
        return Vec::new();
    };
    let index = |src: &str| -> Option<BTreeMap<String, String>> {
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        for e in parse_entities(lang, src).ok()? {
            if e.kind == EntityKind::Interstitial {
                continue;
            }
            // Duplicate names (overloads, `#n` keys) are compared together.
            map.entry(e.name)
                .or_default()
                .push_str(src.get(e.span).unwrap_or_default());
        }
        Some(map)
    };
    let (Some(bm), Some(om), Some(tm)) = (index(b), index(o), index(t)) else {
        return Vec::new();
    };
    let names: BTreeSet<&String> = bm.keys().chain(om.keys()).chain(tm.keys()).collect();
    names
        .into_iter()
        .filter(|n| {
            let get =
                |m: &BTreeMap<String, String>| m.get(*n).map_or("", String::as_str).to_owned();
            let (eb, eo, et) = (get(&bm), get(&om), get(&tm));
            eo != eb
                && et != eb
                && eo != et
                && merge_one(path, &eb, &eo, &et, opts).outcome.conflicts() > 0
        })
        .cloned()
        .collect()
}

/// Text report: one line per file, then a total line. A renamed file reads
/// `new/path (renamed from old/path): ...`.
pub fn render_text(report: &Report, out: &mut dyn Write) -> Result<()> {
    for f in &report.files {
        write!(out, "{}", f.path)?;
        if let Some(from) = &f.renamed_from {
            write!(out, " (renamed from {from})")?;
        }
        write!(out, ": {}", f.outcome)?;
        if f.outcome == "clean" {
            write!(out, " ({})", f.strategy)?;
        } else {
            write!(
                out,
                " ({}, {} block{})",
                f.strategy,
                f.conflicts,
                plural(f.conflicts)
            )?;
            if !f.entities.is_empty() {
                write!(out, " in {}", f.entities.join(", "))?;
            }
        }
        let git = if f.git_would_conflict {
            "would conflict"
        } else {
            "clean"
        };
        writeln!(out, "; git: {git}")?;
    }
    let t = &report.total;
    writeln!(
        out,
        "yonk preview: {} into {}: {} file{} changed on both sides, {} clean, {} conflicted (git: {} conflicted)",
        report.rev,
        report.into,
        t.both,
        plural(t.both),
        t.clean,
        t.conflicted,
        t.git_would_conflict,
    )?;
    Ok(())
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_conflicted_entity_only() {
        let base = "function a() {\n  return 1;\n}\n\nfunction b() {\n  return 2;\n}\n";
        let ours = "function a() {\n  return 10;\n}\n\nfunction b() {\n  return 20;\n}\n";
        let theirs = "function a() {\n  return 11;\n}\n\nfunction b() {\n  return 2;\n}\n";
        let names = conflicted_entities(
            Path::new("x.ts"),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        );
        assert_eq!(names, vec!["a".to_string()]);
    }

    #[test]
    fn no_names_without_a_parser() {
        let names =
            conflicted_entities(Path::new("x.txt"), "a\n", "b\n", "c\n", &Default::default());
        assert!(names.is_empty());
    }

    #[test]
    fn implies_directory_pairs_like_merge_ort() {
        assert_eq!(
            implied_dir_pairs("a/b/c/f.ts", "x/b/c/f.ts"),
            vec![("a/b/c", "x/b/c"), ("a/b", "x/b"), ("a", "x")]
        );
        assert_eq!(
            implied_dir_pairs("src/old/f.ts", "lib/new/g.ts"),
            vec![("src/old", "lib/new")]
        );
        // Same directory, or out of the top level: no directory rename.
        assert!(implied_dir_pairs("src/f.ts", "src/g.ts").is_empty());
        assert!(implied_dir_pairs("f.ts", "src/f.ts").is_empty());
        // Into the top level: the directory is renamed to the root.
        assert_eq!(implied_dir_pairs("src/f.ts", "f.ts"), vec![("src", "")]);
        assert_eq!(
            implied_dir_pairs("a/b/f.ts", "b/f.ts"),
            vec![("a/b", "b"), ("a", "")]
        );
        assert_eq!(
            implied_dir_pairs("x/y/sub/f.ts", "sub/g.ts"),
            vec![("x/y/sub", "sub"), ("x/y", "")]
        );
        // Into its own subdirectory, or merged into its parent.
        assert_eq!(
            implied_dir_pairs("d/f.ts", "d/sub/f.ts"),
            vec![("d", "d/sub")]
        );
        assert_eq!(
            implied_dir_pairs("d/sub/f.ts", "d/f.ts"),
            vec![("d/sub", "d")]
        );
    }

    #[test]
    fn moves_under_the_deepest_renamed_directory() {
        let renames: BTreeMap<String, Option<String>> = [
            ("src".to_string(), Some("lib".to_string())),
            ("src/x".to_string(), Some("pkg/x2".to_string())),
            ("split".to_string(), None),
        ]
        .into_iter()
        .collect();
        let none = BTreeMap::new();
        let m = |p: &str| moved_path(&renames, &none, p);
        assert_eq!(m("src/x/y/f.ts"), Some(Some("pkg/x2/y/f.ts".to_string())));
        assert_eq!(m("src/z/f.ts"), Some(Some("lib/z/f.ts".to_string())));
        assert_eq!(m("split/f.ts"), Some(None));
        assert_eq!(m("srcs/f.ts"), None);
        assert_eq!(m("f.ts"), None);
    }

    #[test]
    fn moves_into_the_top_level() {
        let renames: BTreeMap<String, Option<String>> = [
            ("src/old".to_string(), Some(String::new())),
            ("x/y".to_string(), Some(String::new())),
            ("x/y/sub".to_string(), Some("sub".to_string())),
        ]
        .into_iter()
        .collect();
        let none = BTreeMap::new();
        let m = |p: &str| moved_path(&renames, &none, p);
        assert_eq!(m("src/old/f.ts"), Some(Some("f.ts".to_string())));
        assert_eq!(m("src/old/d/f.ts"), Some(Some("d/f.ts".to_string())));
        assert_eq!(m("x/y/new.ts"), Some(Some("new.ts".to_string())));
        assert_eq!(m("x/y/sub/f.ts"), Some(Some("sub/f.ts".to_string())));
    }

    #[test]
    fn never_chains_directory_renames() {
        // The other side renamed x -> z; this side renamed z -> y (and w ->
        // x). A file this side moved into x stays: z itself was renamed.
        let theirs: BTreeMap<String, Option<String>> = [("x".to_string(), Some("z".to_string()))]
            .into_iter()
            .collect();
        let ours: BTreeMap<String, Option<String>> = [
            ("z".to_string(), Some("y".to_string())),
            ("w".to_string(), Some("x".to_string())),
        ]
        .into_iter()
        .collect();
        assert_eq!(moved_path(&theirs, &ours, "x/f"), None);
        // Without the own rename of z, it moves.
        let other: BTreeMap<String, Option<String>> = [("w".to_string(), Some("x".to_string()))]
            .into_iter()
            .collect();
        assert_eq!(
            moved_path(&theirs, &other, "x/f"),
            Some(Some("z/f".to_string()))
        );
        // A split own directory does not block the move.
        let split: BTreeMap<String, Option<String>> =
            [("z".to_string(), None)].into_iter().collect();
        assert_eq!(
            moved_path(&theirs, &split, "x/f"),
            Some(Some("z/f".to_string()))
        );
    }

    #[test]
    fn reads_merge_directory_renames() {
        assert_eq!(parse_dir_rename_mode(None), DirRenames::Conflict);
        assert_eq!(
            parse_dir_rename_mode(Some("conflict")),
            DirRenames::Conflict
        );
        assert_eq!(parse_dir_rename_mode(Some("true")), DirRenames::Move);
        assert_eq!(parse_dir_rename_mode(Some("1")), DirRenames::Move);
        assert_eq!(parse_dir_rename_mode(Some("false")), DirRenames::Off);
        assert_eq!(parse_dir_rename_mode(Some("off")), DirRenames::Off);
    }

    #[test]
    fn changelog_side_order_is_learned_at_into() {
        use crate::changelog_order::fixture;
        // (past merges ours first, theirs first, want theirs new first)
        for (o, t, want) in [(0, 2, true), (2, 0, false), (0, 0, false)] {
            let dir = fixture::repo("preview-changelog-order", o, t);
            let start = fixture::diverge(&dir);
            // HEAD elsewhere: the preview learns from `into`, not HEAD.
            fixture::git(&dir, &["checkout", "-q", "--detach", "main~1"]);
            let report = preview(&dir, "pr", "main").unwrap();
            let [f] = &report.files[..] else {
                panic!("{report:#?}");
            };
            assert_eq!((f.outcome, f.strategy), ("clean", "structured"));
            let add =
                |e: &str| start.replace("## Unreleased\n\n", &format!("## Unreleased\n\n- {e}\n"));
            let into = commit(&dir, "main").unwrap();
            let opts = MergeOptions::default();
            let r = merge_driver(
                &dir,
                &into,
                Path::new("CHANGELOG.md"),
                &start,
                &add("ours new"),
                &add("theirs new"),
                &opts,
            );
            let MergeOutcome::Clean(text) = r.outcome else {
                panic!("{r:#?}");
            };
            assert_eq!(fixture::theirs_new_first(&text), want, "{o} {t}: {text}");
        }
    }
}

/// Property tests (bead yonk-8zbvd): the preview predicts what a real
/// `git merge` with the Yonk driver does, and never panics.
#[cfg(test)]
mod property {
    use super::*;
    use clap::Parser;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::process::Output;
    use std::sync::atomic::{AtomicU32, Ordering};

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

    /// The cases of [`predicts_git_merge`]. Each starts about 20 processes, so
    /// 256 take about 20 seconds one by one (debug build); [`SHARDS`] threads
    /// share them.
    const GIT_CASES: u32 = 256;
    const SHARDS: u32 = 4;

    /// The configuration of one thread, with its own seed. Unlike
    /// [`config`]'s, a smaller `PROPTEST_CASES` counts too.
    fn git_config(shard: u32) -> Config {
        let all = config();
        let cases = if std::env::var_os("PROPTEST_CASES").is_some() {
            Config::default().cases
        } else {
            GIT_CASES
        };
        let RngSeed::Fixed(seed) = all.rng_seed else {
            unreachable!("config() fixes the seed");
        };
        Config {
            cases: cases.div_ceil(SHARDS),
            rng_seed: RngSeed::Fixed(seed.wrapping_add(u64::from(shard) << 32)),
            ..all
        }
    }

    // ---- The driver -----------------------------------------------------

    /// `yonk merge` as clap parses it.
    #[derive(Parser)]
    struct Shim {
        #[command(flatten)]
        args: crate::merge_cmd::MergeArgs,
    }

    /// Not a test by itself: the merge driver git runs in
    /// [`predicts_git_merge`]. A unit test has no `yonk` binary to install,
    /// so the test binary runs this "test" with the driver's arguments in the
    /// environment, and exits as `yonk merge` does.
    #[test]
    fn driver_shim() {
        let var = |name: &str| std::env::var(format!("YONK_SHIM_{name}"));
        let Ok(path) = var("P") else { return };
        let [size, base, ours, theirs] = ["L", "O", "A", "B"].map(|n| var(n).unwrap());
        let shim = Shim::parse_from([
            "merge",
            "--marker-size",
            &size,
            &base,
            &ours,
            &theirs,
            &path,
        ]);
        let result = crate::merge_cmd::run(shim.args);
        if let Err(e) = &result {
            eprintln!("yonk merge: {e:#}");
        }
        let clean = result.is_ok_and(|code| code == ExitCode::SUCCESS);
        std::process::exit(i32::from(!clean));
    }

    // ---- The generator --------------------------------------------------

    /// Directories. The base uses the first three; the others are fresh
    /// targets for a directory rename.
    const DIRS: [&str; 5] = ["src", "lib", "pkg", "core", "util"];
    const EXTS: [&str; 3] = ["ts", "py", "json"];
    /// Names an added or renamed file takes: few, so they collide.
    const NAMES: [&str; 2] = ["one", "two"];

    /// A function or a JSON object with two independent values.
    #[derive(Clone, Debug, PartialEq)]
    struct Entity {
        id: u8,
        values: [u8; 2],
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Damage {
        /// Cut after this percentage of the text.
        Cut(u8),
        /// Not code at all; the kind and a value.
        Garbage(u8, u8),
    }

    /// The kind of garbage that is not UTF-8.
    const NOT_UTF8: u8 = 1;

    fn damage() -> impl Strategy<Value = Damage> {
        prop_oneof![
            (20u8..95).prop_map(Damage::Cut),
            (
                prop::sample::select(&[0, NOT_UTF8, NOT_UTF8, 2, 3][..]),
                0u8..2
            )
                .prop_map(|(kind, v)| Damage::Garbage(kind, v)),
        ]
    }

    #[derive(Clone)]
    struct File {
        /// In every line and name, so no two files look alike or share names:
        /// git then pairs renames unambiguously, and no file uses another's
        /// entities.
        tag: String,
        ext: &'static str,
        entities: Vec<Entity>,
        damage: Option<Damage>,
        /// Mode 100755, not 100644.
        exec: bool,
    }

    /// On one line, so that a shrunk case is readable.
    impl std::fmt::Debug for File {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}:", self.tag)?;
            for Entity { id, values: [a, b] } in &self.entities {
                write!(f, " {id}={a},{b}")?;
            }
            if self.exec {
                write!(f, " exec")?;
            }
            self.damage.map_or(Ok(()), |d| write!(f, " {d:?}"))
        }
    }

    impl File {
        fn new(tag: String, ext: usize, n: u8, value: u8) -> File {
            let entity = |id| Entity {
                id,
                values: [value, 0],
            };
            File {
                tag,
                ext: EXTS[ext],
                entities: (0..n).map(entity).collect(),
                damage: None,
                exec: false,
            }
        }

        /// The file's bytes: never empty.
        fn render(&self) -> Vec<u8> {
            let t = &self.tag;
            let one = |e: &Entity| {
                let (i, [a, b]) = (e.id, e.values);
                match self.ext {
                    "ts" => format!(
                        "export function {t}_f{i}({t}_x: number): number {{ // {t}\n  \
                         const {t}_a{i} = {t}_x + {a};\n  \
                         const {t}_m{i} = {t}_a{i} * 2;\n  \
                         const {t}_n{i} = {t}_m{i} - {t}_x;\n  \
                         const {t}_b{i} = {t}_n{i} + {b};\n  \
                         return {t}_b{i};\n}} // {t}_f{i}\n"
                    ),
                    "py" => format!(
                        "def {t}_f{i}({t}_x):\n    \
                         {t}_a{i} = {t}_x + {a}\n    \
                         {t}_m{i} = {t}_a{i} * 2\n    \
                         {t}_n{i} = {t}_m{i} - {t}_x\n    \
                         {t}_b{i} = {t}_n{i} + {b}\n    \
                         return {t}_b{i}\n"
                    ),
                    _ => format!(
                        "  \"{t}_k{i}\": {{\n    \
                         \"{t}_a{i}\": {a},\n    \
                         \"{t}_m{i}\": \"{t}_m\",\n    \
                         \"{t}_n{i}\": \"{t}_n\",\n    \
                         \"{t}_b{i}\": {b}\n  }}"
                    ),
                }
            };
            let parts: Vec<String> = self.entities.iter().map(one).collect();
            let text = match self.ext {
                "json" => format!("{{\n{}\n}}\n", parts.join(",\n")),
                // A file whose entities are all deleted still has this line.
                "py" => format!("# {t}\n{}", parts.join("\n")),
                _ => format!("// {t}\n{}", parts.join("\n")),
            };
            match self.damage {
                None => text.into_bytes(),
                Some(Damage::Cut(percent)) => {
                    let end = (text.len() * usize::from(percent) / 100).max(3);
                    text.as_bytes()[..end.min(text.len())].to_vec()
                }
                Some(Damage::Garbage(kind, v)) => match kind {
                    0 => format!("{t} )}}]({{ {v} \"'`\n{t} \\ /* {t}").into_bytes(),
                    NOT_UTF8 => [&[0xff, 0xfe, b'\n'], t.as_bytes(), &[0x80, v]].concat(),
                    2 => format!("<<<<<<< {t}\n{t} {v}\n=======\n>>>>>>> {t}\n").into_bytes(),
                    _ => format!("{t}\0{v}\r\n\u{feff}{t}\r{t}\u{2028}\n").into_bytes(),
                },
            }
        }
    }

    /// One change a side makes. `f` numbers the base's files; an op whose
    /// file is gone, or whose target exists, does nothing.
    #[derive(Clone, Debug)]
    enum Op {
        Edit {
            f: usize,
            e: usize,
            slot: usize,
            v: u8,
        },
        AddEntity {
            f: usize,
            id: u8,
            v: u8,
            at: usize,
        },
        DeleteEntity {
            f: usize,
            e: usize,
        },
        AddFile {
            dir: usize,
            name: usize,
            ext: usize,
            v: u8,
            exec: bool,
        },
        /// Make it executable, or not.
        Chmod {
            f: usize,
        },
        DeleteFile {
            f: usize,
        },
        /// `name: None` keeps the file's name.
        RenameFile {
            f: usize,
            dir: usize,
            name: Option<usize>,
        },
        RenameDir {
            from: usize,
            to: usize,
        },
        Damage {
            f: usize,
            damage: Damage,
        },
    }

    const MAX_FILES: usize = 7;

    fn op() -> impl Strategy<Value = Op> {
        let f = || 0..MAX_FILES;
        prop_oneof![
            8 => (f(), 0usize..4, 0usize..2, 1u8..4)
                .prop_map(|(f, e, slot, v)| Op::Edit { f, e, slot, v }),
            3 => (f(), 10u8..12, 0u8..2, 0usize..6)
                .prop_map(|(f, id, v, at)| Op::AddEntity { f, id, v, at }),
            2 => (f(), 0usize..5).prop_map(|(f, e)| Op::DeleteEntity { f, e }),
            4 => (0usize..3, 0usize..2, 0usize..3, 0u8..2, prop::bool::weighted(0.25))
                .prop_map(|(dir, name, ext, v, exec)| Op::AddFile { dir, name, ext, v, exec }),
            1 => f().prop_map(|f| Op::Chmod { f }),
            1 => f().prop_map(|f| Op::DeleteFile { f }),
            4 => (f(), 0usize..5, prop::option::of(0usize..2))
                .prop_map(|(f, dir, name)| Op::RenameFile { f, dir, name }),
            2 => (0usize..3, 0usize..5).prop_map(|(from, to)| Op::RenameDir { from, to }),
            2 => (f(), damage()).prop_map(|(f, damage)| Op::Damage { f, damage }),
        ]
    }

    /// A commit's files by path.
    type Tree = BTreeMap<String, File>;

    fn tag(n: usize) -> String {
        format!("base{n}")
    }

    fn path_of<'a>(tree: &'a Tree, tag: &str) -> Option<&'a String> {
        tree.iter().find(|(_, f)| f.tag == tag).map(|(p, _)| p)
    }

    fn rename(tree: &mut Tree, from: &str, to: String) {
        if !tree.contains_key(&to) {
            let file = tree.remove(from).unwrap();
            tree.insert(to, file);
        }
    }

    fn apply(tree: &mut Tree, op: &Op) {
        let find = |tree: &Tree, f: usize| path_of(tree, &tag(f)).cloned();
        let edit = |tree: &mut Tree, f: usize, change: &dyn Fn(&mut File)| {
            if let Some(path) = find(tree, f) {
                change(tree.get_mut(&path).unwrap());
            }
        };
        match *op {
            Op::Edit { f, e, slot, v } => edit(tree, f, &|file| {
                if let Some(entity) = file.entities.get_mut(e) {
                    entity.values[slot] = v;
                }
            }),
            Op::AddEntity { f, id, v, at } => edit(tree, f, &|file| {
                if file.entities.iter().all(|e| e.id != id) {
                    let values = [v, v];
                    let at = at.min(file.entities.len());
                    file.entities.insert(at, Entity { id, values });
                }
            }),
            Op::DeleteEntity { f, e } => edit(tree, f, &|file| {
                if e < file.entities.len() {
                    file.entities.remove(e);
                }
            }),
            Op::AddFile {
                dir,
                name,
                ext,
                v,
                exec,
            } => {
                let path = format!("{}/{}.{}", DIRS[dir], NAMES[name], EXTS[ext]);
                let tag = format!("new{dir}{name}{ext}");
                tree.entry(path).or_insert_with(|| File {
                    exec,
                    ..File::new(tag, ext, 3, v)
                });
            }
            Op::Chmod { f } => edit(tree, f, &|file| file.exec = !file.exec),
            Op::DeleteFile { f } => {
                if let Some(path) = find(tree, f) {
                    tree.remove(&path);
                }
            }
            Op::RenameFile { f, dir, name } => {
                if let Some(path) = find(tree, f) {
                    let file = path.rsplit('/').next().unwrap();
                    let to = match name {
                        Some(n) => format!("{}/{}.{}", DIRS[dir], NAMES[n], tree[&path].ext),
                        None => format!("{}/{file}", DIRS[dir]),
                    };
                    rename(tree, &path, to);
                }
            }
            Op::RenameDir { from, to } => {
                let inside: Vec<String> = tree
                    .keys()
                    .filter(|p| parent(p) == DIRS[from])
                    .cloned()
                    .collect();
                let to = |p: &str| format!("{}{}", DIRS[to], &p[DIRS[from].len()..]);
                if inside.iter().all(|p| !tree.contains_key(&to(p))) {
                    for path in inside {
                        rename(tree, &path, to(&path));
                    }
                }
            }
            Op::Damage { f, damage } => edit(tree, f, &|file| file.damage = Some(damage)),
        }
    }

    #[derive(Clone, Debug)]
    struct Case {
        base: Tree,
        /// `main` (merged into) and `feature`.
        sides: [Tree; 2],
        /// `merge.directoryRenames`.
        mode: &'static str,
    }

    fn case() -> impl Strategy<Value = Case> {
        let file = (
            0usize..3,
            0usize..3,
            3u8..6,
            prop::option::weighted(0.05, damage()),
            prop::bool::weighted(0.25),
        );
        // Both sides first put a file at one path: ours renames `f` there,
        // theirs renames `g` or adds a file.
        let meet = (0..4usize, 0..4usize, 0usize..3, 0usize..2, any::<bool>());
        (
            prop::collection::vec(file, 4..=MAX_FILES),
            prop::option::weighted(0.15, meet),
            prop::collection::vec(op(), 3..14),
            prop::collection::vec(op(), 3..14),
            prop::sample::select(&["conflict", "true", "false"][..]),
        )
            .prop_map(|(files, meet, mut ours, mut theirs, mode)| {
                if let Some((f, g, dir, name, add)) = meet {
                    let to = |f| Op::RenameFile {
                        f,
                        dir,
                        name: Some(name),
                    };
                    ours.insert(0, to(f));
                    let ext = files[f].1;
                    let new = Op::AddFile {
                        dir,
                        name,
                        ext,
                        v: 0,
                        exec: false,
                    };
                    theirs.insert(0, if add { new } else { to(g) });
                }
                let mut base = Tree::new();
                for (n, (dir, ext, len, damage, exec)) in files.into_iter().enumerate() {
                    let mut file = File::new(tag(n), ext, len, 0);
                    file.damage = damage;
                    file.exec = exec;
                    base.insert(format!("{}/{}.{}", DIRS[dir], tag(n), EXTS[ext]), file);
                }
                let sides = [ours, theirs].map(|ops| {
                    let mut tree = base.clone();
                    ops.iter().for_each(|op| apply(&mut tree, op));
                    tree
                });
                let mut case = Case { base, sides, mode };
                case.clash_collisions();
                if case.moves_back() {
                    case.mode = "false";
                }
                case
            })
    }

    impl Case {
        /// Whether a directory rename may move a file one side renamed back
        /// to its own base path. The preview calls that a conflict on
        /// purpose, as newer git does (see the module docs). git 2.43 can
        /// exit 0 on it, even after printing `CONFLICT (file location)`, or
        /// report it as renamed to two paths, so there is no one answer to
        /// compare with: such a case runs without directory renames.
        fn moves_back(&self) -> bool {
            (0..2).any(|s| {
                self.sides[s].iter().any(|(path, file)| {
                    let Some(home) = path_of(&self.base, &file.tag) else {
                        return false;
                    };
                    home != path
                        && self.sides[1 - s].iter().any(|(to, moved)| {
                            path_of(&self.base, &moved.tag)
                                .is_some_and(|from| parent(from) == parent(path))
                                && parent(to) == parent(home)
                        })
                })
            })
        }

        /// Make two files that may end up at one path conflict there. git
        /// runs the driver on such a pair (after merging each renamed file
        /// with the other side's edits), and the driver merges two files with
        /// different functions cleanly, while the preview always says
        /// conflict. So both get contents that only merge line by line, with
        /// no line in common; the base has them too, so the renames stand.
        fn clash_collisions(&mut self) {
            let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
            let mut tags: BTreeSet<String> = BTreeSet::new();
            for (p, a) in &self.sides[0] {
                for (q, b) in &self.sides[1] {
                    // Two versions of one added file become the same file.
                    let added = p != q && path_of(&self.base, &a.tag).is_none();
                    if name(p) == name(q) && (a.tag != b.tag || added) {
                        tags.extend([a.tag.clone(), b.tag.clone()]);
                    }
                }
            }
            let [ours, theirs] = &mut self.sides;
            for tree in [&mut self.base, ours, theirs] {
                for file in tree.values_mut().filter(|f| tags.contains(&f.tag)) {
                    file.damage = Some(Damage::Garbage(0, 0));
                }
            }
        }

        /// The file `tree` holds for a report entry: at its path, at its old
        /// path, or wherever the side moved the base's file.
        fn find<'a>(&self, tree: &'a Tree, f: &FileOutcome) -> Option<&'a File> {
            let Some(old) = &f.renamed_from else {
                return tree.get(&f.path);
            };
            tree.get(&f.path).or_else(|| tree.get(old)).or_else(|| {
                let path = path_of(tree, &self.base.get(old)?.tag)?;
                tree.get(path)
            })
        }
    }

    // ---- The repository -------------------------------------------------

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> TempDir {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("yonk-preview-property-{}-{n}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run_git(dir: &Path, args: &[&str], input: &[u8]) -> Output {
        let mut child = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // git reads all of its input before it writes more than a line.
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    fn git_ok(dir: &Path, args: &[&str], input: &[u8]) -> Vec<u8> {
        let out = run_git(dir, args, input);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {err}");
        out.stdout
    }

    /// A repository with the case's three commits, `main` checked out, the
    /// driver installed and one untracked file. The commits come from one
    /// `git fast-import`, much faster than add and commit.
    fn build(case: &Case) -> TempDir {
        let tmp = TempDir::new();
        let dir = &tmp.0;
        git_ok(dir, &["init", "-q", "-b", "main", "--template="], b"");
        let exe = std::env::current_exe().unwrap();
        let config = format!(
            "[user]\n\tname = T\n\temail = t@example.com\n\
             [core]\n\tautocrlf = false\n\
             [merge]\n\tdirectoryRenames = {}\n\
             [merge \"yonk\"]\n\tname = Yonk\n\tdriver = \"YONK_SHIM_L=%L YONK_SHIM_O=%O \
             YONK_SHIM_A=%A YONK_SHIM_B=%B YONK_SHIM_P=%P '{}' --exact \
             preview::property::driver_shim --nocapture\"\n",
            case.mode,
            exe.display()
        );
        let git_dir = dir.join(".git");
        let mut all = std::fs::read_to_string(git_dir.join("config")).unwrap();
        all.push_str(&config);
        std::fs::write(git_dir.join("config"), all).unwrap();
        std::fs::create_dir_all(git_dir.join("info")).unwrap();
        let attributes = "*.ts merge=yonk\n*.py merge=yonk\n*.json merge=yonk\n";
        std::fs::write(git_dir.join("info/attributes"), attributes).unwrap();

        let mut stream = Vec::new();
        let [ours, theirs] = &case.sides;
        let commits = [
            ("base", "", &case.base),
            ("main", "from refs/heads/base\n", ours),
            ("feature", "from refs/heads/base\n", theirs),
        ];
        for (name, from, tree) in commits {
            let head = format!(
                "commit refs/heads/{name}\ncommitter T <t@example.com> 1700000000 +0000\n\
                 data {}\n{name}\n{from}deleteall\n",
                name.len()
            );
            stream.extend_from_slice(head.as_bytes());
            for (path, file) in tree {
                let bytes = file.render();
                let mode = if file.exec { "100755" } else { "100644" };
                let head = format!("M {mode} inline {path}\ndata {}\n", bytes.len());
                stream.extend_from_slice(head.as_bytes());
                stream.extend_from_slice(&bytes);
                stream.push(b'\n');
            }
        }
        git_ok(dir, &["fast-import", "--quiet"], &stream);
        git_ok(dir, &["reset", "-q", "--hard", "main"], b"");
        std::fs::write(dir.join("untracked.txt"), "mine\n").unwrap();
        tmp
    }

    /// Every file below `dir`, `.git` included.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let (mut files, mut dirs) = (BTreeMap::new(), vec![dir.to_path_buf()]);
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    // Also notice an added or removed empty directory.
                    files.insert(path.clone(), Vec::new());
                    dirs.push(path);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    files.insert(path, bytes);
                }
            }
        }
        files
    }

    /// `git ls-files -u`: the stages of each conflicted path.
    fn unmerged(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let out = String::from_utf8(git_ok(dir, &["ls-files", "-u", "-z"], b"")).unwrap();
        let mut paths: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for line in out.split_terminator('\0') {
            let (meta, path) = line.split_once('\t').unwrap();
            let stage = meta.as_bytes()[meta.len() - 1] - b'0';
            paths.entry(path.to_string()).or_default().push(stage);
        }
        paths
    }

    /// The report's conflicted paths are git's. Only two shapes may differ,
    /// where the index can't hold what the report says.
    fn same_conflicts(
        report: &Report,
        git: &BTreeMap<String, Vec<u8>>,
        stdout: &str,
    ) -> Result<(), TestCaseError> {
        let conflicted = || report.files.iter().filter(|f| f.outcome == "conflict");
        let mine: BTreeSet<&str> = conflicted().map(|f| f.path.as_str()).collect();
        for f in conflicted().filter(|f| !git.contains_key(&f.path)) {
            // A file that stays in a split directory, or whose new path is
            // taken, is a conflict git prints but doesn't record.
            let printed = stdout.contains("CONFLICT (directory rename split)")
                || stdout.contains("CONFLICT (implicit dir rename)");
            prop_assert!(
                f.strategy == "location" && printed,
                "only the preview conflicts on {}",
                f.path
            );
        }
        // Renamed to two paths: the report lists the old path; git lists it
        // with the base's version only, and each new path with one side's,
        // unless another file is there too (then the report lists that one).
        let split = conflicted()
            .filter(|f| f.strategy == "rename" && git.get(&f.path).is_some_and(|s| s == &[1]))
            .count();
        let shared = conflicted()
            .filter(|f| f.strategy == "rename" && git.get(&f.path).is_some_and(|s| s == &[2, 3]))
            .count();
        let extra: Vec<_> = git
            .iter()
            .filter(|(p, _)| !mine.contains(p.as_str()))
            .collect();
        // Counted by stage: two such files may share a new path.
        let of = |stage: u8| extra.iter().filter(|(_, s)| s.contains(&stage)).count();
        prop_assert!(
            of(1) == 0 && of(2) <= split && of(3) <= split && of(2) + of(3) + shared >= 2 * split,
            "only git conflicts on some of {:?}",
            extra
        );
        Ok(())
    }

    /// What a file the report calls clean must contain after the merge.
    fn clean_content(case: &Case, dir: &Path, f: &FileOutcome) -> Option<Vec<u8>> {
        let [ours, theirs] = &case.sides;
        let [b, o, t] = [&case.base, ours, theirs].map(|tree| case.find(tree, f));
        let bytes = |f: Option<&File>| f.map(File::render);
        let text = |f: Option<&File>| String::from_utf8(bytes(f).unwrap_or_default()).unwrap();
        let merge = |path: &str, b: &str, o: &str, t: &str| {
            let r = merge_driver(dir, "main", Path::new(path), b, o, t, &merge_options());
            match r.outcome {
                MergeOutcome::Clean(text) => text,
                MergeOutcome::Conflict { .. } => panic!("{path} conflicts"),
            }
        };
        match f.strategy {
            // The same change on both sides, a deletion included, or edited
            // on one side and only renamed on the other.
            "trivial" => {
                let (b, o, t) = (bytes(b), bytes(o), bytes(t));
                assert!(o == t || o == b || t == b, "{}: not trivial", f.path);
                if o == b {
                    t
                } else {
                    o
                }
            }
            // Changed on one side only: that side's version.
            "location" => {
                let (b, o, t) = (bytes(b), bytes(o), bytes(t));
                if o.is_none() || o == b {
                    t
                } else {
                    o
                }
            }
            _ => Some(merge(&f.path, &text(b), &text(o), &text(t)).into_bytes()),
        }
    }

    /// The names and counters of what [`predicts_git_merge`] must reach.
    const REACH: [&str; 15] = [
        "clean entity merge",
        "clean line or structured merge",
        "content conflict",
        "delete",
        "rename",
        "location conflict",
        "clean location",
        "binary",
        "renamed_from",
        "damaged and changed on both sides",
        "both add one path",
        "two files at one path",
        "clean merge",
        "driver ran",
        "mode conflict",
    ];

    /// The least count of each in [`GIT_CASES`] cases: half of what the fixed
    /// seed gives.
    const LEAST: [u32; REACH.len()] = [41, 26, 23, 39, 38, 11, 3, 6, 84, 26, 21, 15, 33, 85, 6];

    /// The same for [`never_panics_on_garbage`], in 256 cases.
    const LEAST_GARBAGE: [u32; 5] = [15, 35, 14, 23, 17];

    fn check(case: &Case, seen: &[Cell<u32>; REACH.len()]) -> Result<Report, TestCaseError> {
        let tmp = build(case);
        let dir = &tmp.0;

        // No git command between the snapshots: `git status` alone may
        // rewrite the index.
        let before = snapshot(dir);
        let report = preview(dir, "feature", "main").unwrap();
        let after = snapshot(dir);
        prop_assert!(before == after, "the preview changed the repository");

        let merge = run_git(dir, &["merge", "--no-commit", "--no-ff", "feature"], b"");
        let stdout = String::from_utf8_lossy(&merge.stdout);
        let stderr = String::from_utf8_lossy(&merge.stderr);
        let context = format!("{report:#?}\n{stdout}\n{stderr}");
        let git_dir = dir.join(".git");
        prop_assert!(git_dir.join("MERGE_HEAD").exists(), "no merge: {context}");
        prop_assert!(!stderr.contains("panicked at"), "{context}");
        let git = unmerged(dir);
        prop_assert_eq!(
            report.clean,
            merge.status.success(),
            "git: {:?}\n{}",
            git,
            context
        );
        if let Err(e) = same_conflicts(&report, &git, &stdout) {
            return Err(TestCaseError::fail(format!("{e}\ngit: {git:?}\n{context}")));
        }
        for f in report.files.iter().filter(|f| f.outcome == "clean") {
            let want = clean_content(case, dir, f);
            let got = std::fs::read(dir.join(&f.path)).ok();
            prop_assert!(
                got == want,
                "{}: merged as\n{}\nnot\n{}\n{context}",
                f.path,
                String::from_utf8_lossy(&got.unwrap_or_default()),
                String::from_utf8_lossy(&want.unwrap_or_default())
            );
        }

        let any = |p: &dyn Fn(&FileOutcome) -> bool| report.files.iter().any(p);
        let is = |f: &FileOutcome, outcome, strategies: &[&str]| {
            f.outcome == outcome && strategies.contains(&f.strategy)
        };
        let damaged = |f: &FileOutcome| {
            let files = case.sides.each_ref().map(|tree| case.find(tree, f));
            files.iter().flatten().any(|f| f.damage.is_some())
        };
        let content = ["entity", "structured", "line"];
        let reached = [
            any(&|f| is(f, "clean", &["entity"])),
            any(&|f| is(f, "clean", &["structured", "line"])),
            any(&|f| is(f, "conflict", &content)),
            any(&|f| is(f, "conflict", &["delete"])),
            any(&|f| is(f, "conflict", &["rename"])),
            any(&|f| is(f, "conflict", &["location"])),
            any(&|f| is(f, "clean", &["location"])),
            any(&|f| is(f, "conflict", &["binary"])),
            any(&|f| f.renamed_from.is_some()),
            any(&|f| content.contains(&f.strategy) && damaged(f)),
            git.values().any(|stages| stages == &[2, 3]),
            report.files.windows(2).any(|w| w[0].path == w[1].path),
            report.clean && !report.files.is_empty(),
            git_dir.join("yonk").exists(),
            any(&|f| {
                let modes = case.sides.each_ref().map(|t| Some(t.get(&f.path)?.exec));
                f.renamed_from.is_none()
                    && is(f, "conflict", &["rename"])
                    && !case.base.contains_key(&f.path)
                    && matches!(modes, [Some(a), Some(b)] if a != b)
            }),
        ];
        for (count, yes) in seen.iter().zip(reached) {
            count.set(count.get() + u32::from(yes));
        }
        Ok(report)
    }

    #[test]
    fn predicts_git_merge() {
        let shard = |n| {
            let seen: [Cell<u32>; REACH.len()] = Default::default();
            TestRunner::new(git_config(n))
                .run(&case(), |case| check(&case, &seen).map(|_| ()))
                .unwrap_or_else(|e| panic!("{e}"));
            seen.map(|c| c.get())
        };
        let mut seen = [0; REACH.len()];
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..SHARDS).map(|n| scope.spawn(move || shard(n))).collect();
            for thread in threads {
                let counts = thread.join().expect("a case failed, see above");
                seen.iter_mut().zip(counts).for_each(|(sum, n)| *sum += n);
            }
        });
        let seen: Vec<_> = REACH.into_iter().zip(seen).collect();
        println!("{seen:?}");
        // A run with fewer cases can't reach everything.
        let enough = git_config(0).cases * SHARDS >= GIT_CASES;
        for (&(name, count), least) in seen.iter().zip(LEAST) {
            assert!(!enough || count >= least, "{name}: {count} < {least}");
        }
    }

    /// The bugs [`predicts_git_merge`] found, shrunk.
    #[test]
    fn regressions() {
        // (path, tag, first value) of each file. A tag `base<n>` names a file
        // of the base.
        type Files = &'static [(&'static str, &'static str, u8)];
        const GARBAGE: u8 = 99;
        /// Executable, with the contents of value 0.
        const EXEC: u8 = 100;
        let tree = |files: Files| -> Tree {
            let file = |&(path, tag, v): &(&str, &str, u8)| {
                let mut file = File::new(tag.to_string(), 0, 3, 0);
                match v {
                    GARBAGE => file.damage = Some(Damage::Garbage(NOT_UTF8, 0)),
                    EXEC => file.exec = true,
                    _ => file.entities[usize::from(v > 1)].values[0] = v,
                }
                (path.to_string(), file)
            };
            files.iter().map(file).collect()
        };
        // (name, merge.directoryRenames, base, ours, theirs, want)
        type Want = &'static [(&'static str, &'static str, bool)];
        let cases: [(&str, &str, Files, Files, Files, Want); 12] = [
            (
                "one file added on both sides, met through a directory rename, is clean",
                "true",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "new", 0)],
                &[("lib/base0.ts", "base0", 0), ("lib/one.ts", "new", 0)],
                &[("lib/one.ts", "", true), ("lib/one.ts", "src/one.ts", true)],
            ),
            (
                "a file renamed apart is listed at its old path, whatever is at the new ones",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("lib/one.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[
                    ("lib/one.ts", "new", 0),
                    ("lib/two.ts", "base0", 0),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("lib/one.ts", "", false), ("src/base0.ts", "", false)],
            ),
            (
                "a binary edit of a file the other side only renamed is clean",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[
                    ("src/base0.ts", "base0", GARBAGE),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("lib/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("lib/base0.ts", "src/base0.ts", true)],
            ),
            (
                "a file stays when its own side has a file at the new path",
                "true",
                &[("lib/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[
                    ("lib/base0.ts", "base0", 0),
                    ("lib/one.ts", "new1", 0),
                    ("src/base1.ts", "base1", 0),
                    ("src/one.ts", "new2", 0),
                ],
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("lib/one.ts", "", false)],
            ),
            (
                "two files of one side stay when both would move to one path",
                "true",
                &[("lib/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[
                    ("lib/base0.ts", "base0", 0),
                    ("lib/one.ts", "new1", 0),
                    ("src/base1.ts", "base1", 0),
                    ("src/one.ts", "new2", 0),
                ],
                &[("pkg/base0.ts", "base0", 0), ("pkg/base1.ts", "base1", 0)],
                &[("lib/one.ts", "", false), ("src/one.ts", "", false)],
            ),
            (
                "a file stays where the other side's directory rename sends another",
                "true",
                &[
                    ("lib/base0.ts", "base0", 0),
                    ("pkg/base1.ts", "base1", 0),
                    ("src/base2.ts", "base2", 0),
                ],
                &[
                    ("lib/base0.ts", "base0", 0),
                    ("pkg/base1.ts", "base1", 0),
                    ("pkg/one.ts", "base2", 0),
                ],
                &[
                    ("lib/base0.ts", "base0", 0),
                    ("lib/base1.ts", "base1", 0),
                    ("src/base2.ts", "base2", 0),
                    ("src/one.ts", "new", 0),
                ],
                &[],
            ),
            (
                "a renamed file and an identical one added at its new path, modes apart",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/one.ts", "base0", 0)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "base0", EXEC)],
                &[
                    ("src/one.ts", "", false),
                    ("src/one.ts", "src/base0.ts", false),
                ],
            ),
            (
                "the same with one mode is clean",
                "conflict",
                &[("src/base0.ts", "base0", EXEC)],
                &[("src/one.ts", "base0", EXEC)],
                &[
                    ("src/base0.ts", "base0", EXEC),
                    ("src/one.ts", "base0", EXEC),
                ],
                &[
                    ("src/one.ts", "", true),
                    ("src/one.ts", "src/base0.ts", true),
                ],
            ),
            (
                "a renamed file takes the mode the other side gave it",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/one.ts", "base0", 0)],
                &[
                    ("src/base0.ts", "base0", EXEC),
                    ("src/one.ts", "base0", EXEC),
                ],
                &[
                    ("src/one.ts", "", true),
                    ("src/one.ts", "src/base0.ts", true),
                ],
            ),
            (
                "one file added on both sides, modes apart, met through a directory rename",
                "true",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "new", EXEC)],
                &[("lib/base0.ts", "base0", 0), ("lib/one.ts", "new", 0)],
                &[
                    ("lib/one.ts", "", false),
                    ("lib/one.ts", "src/one.ts", false),
                ],
            ),
            (
                "one file added at one path on both sides, modes apart",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "new", EXEC)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "new", 0)],
                &[("src/one.ts", "", false)],
            ),
            (
                "a mode change and an edit of one file merge",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", EXEC)],
                &[("src/base0.ts", "base0", 1)],
                &[("src/base0.ts", "", true)],
            ),
        ];
        for (name, mode, base, ours, theirs, want) in cases {
            let sides = [tree(ours), tree(theirs)];
            let base = tree(base);
            let case = Case { base, sides, mode };
            let report =
                check(&case, &Default::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let got: Vec<_> = report
                .files
                .iter()
                .map(|f| {
                    let from = f.renamed_from.as_deref().unwrap_or("");
                    (f.path.as_str(), from, f.outcome == "clean")
                })
                .collect();
            assert_eq!(got, want, "{name}: {report:#?}");
        }
    }

    // ---- Garbage, without git -------------------------------------------

    /// One version of a file: the bytes, or absent. The flag loses the blob
    /// (`git cat-file` says "missing").
    type Version = (Option<Vec<u8>>, bool);

    fn versions() -> impl Strategy<Value = (usize, [Version; 3])> {
        let change = prop_oneof![
            6 => (0usize..4, 0usize..2, 1u8..4).prop_map(|(e, slot, v)| Op::Edit { f: 0, e, slot, v }),
            3 => (10u8..12, 0u8..2, 0usize..6)
                .prop_map(|(id, v, at)| Op::AddEntity { f: 0, id, v, at }),
            2 => (0usize..4).prop_map(|e| Op::DeleteEntity { f: 0, e }),
            3 => damage().prop_map(|damage| Op::Damage { f: 0, damage }),
            1 => Just(Op::DeleteFile { f: 0 }),
        ];
        let side = (
            prop::collection::vec(change, 0..5),
            prop::bool::weighted(0.03),
        );
        let base = (
            prop::option::weighted(0.2, damage()),
            prop::bool::weighted(0.8),
        );
        (0usize..3, base, prop::array::uniform3(side)).prop_map(
            |(ext, (damage, has_base), sides)| {
                let mut file = File::new(tag(0), ext, 4, 0);
                file.damage = damage;
                let base = Tree::from([("x".to_string(), file)]);
                let mut n = 0;
                let versions = sides.map(|(ops, lost)| {
                    let mut tree = base.clone();
                    // The first is the base's version, unchanged.
                    if n > 0 {
                        ops.iter().for_each(|op| apply(&mut tree, op));
                    } else if !has_base {
                        tree.clear();
                    }
                    n += 1;
                    (tree.values().next().map(File::render), lost)
                });
                (ext, versions)
            },
        )
    }

    #[test]
    fn never_panics_on_garbage() {
        let [merged, conflicts, binary, deleted, added] = <[Cell<u32>; 5]>::default();
        let add = |c: &Cell<u32>, yes: bool| c.set(c.get() + u32::from(yes));
        TestRunner::new(config())
            .run(&versions(), |(ext, versions)| {
                // Equal contents have equal ids, as in git.
                let ids = versions
                    .each_ref()
                    .map(|(v, _)| v.as_ref().map(|v| format!("{v:?}")));
                let mut blobs = HashMap::new();
                for (id, (bytes, lost)) in ids.iter().zip(&versions) {
                    if let (Some(id), Some(bytes), false) = (id, bytes, lost) {
                        blobs.insert(id.as_str(), String::from_utf8(bytes.clone()).ok());
                    }
                }
                let path = format!("x.{}", EXTS[ext]);
                let dir = Path::new(".");
                let [b, o, t] = &ids;
                let f = preview_file(dir, "HEAD", &path, b, o, t, &blobs);
                prop_assert_eq!(f.outcome == "clean", f.conflicts == 0, "{:#?}", f);
                prop_assert!(["clean", "conflict"].contains(&f.outcome), "{f:#?}");
                let gone = b.is_some() && (o.is_none() || t.is_none());
                if o == t || gone {
                    let want = if o == t { "trivial" } else { "delete" };
                    prop_assert_eq!(f.strategy, want);
                    add(&deleted, gone && o != t);
                    return Ok(());
                }
                if b.is_some() && (b == o || b == t) {
                    prop_assert_eq!((f.outcome, f.strategy), ("clean", "trivial"));
                    return Ok(());
                }
                let text = |id: &Option<String>| match id {
                    None => Some(String::new()),
                    Some(id) => blobs.get(id.as_str()).cloned().flatten(),
                };
                let (Some(bt), Some(ot), Some(tt)) = (text(b), text(o), text(t)) else {
                    prop_assert_eq!((f.outcome, f.strategy), ("conflict", "binary"));
                    add(&binary, true);
                    return Ok(());
                };
                let opts = merge_options();
                let r = merge_driver(dir, "HEAD", Path::new(&path), &bt, &ot, &tt, &opts);
                let left = r.outcome.conflicts();
                prop_assert_eq!(
                    f.outcome == "clean",
                    matches!(r.outcome, MergeOutcome::Clean(_))
                );
                prop_assert_eq!(f.conflicts, left, "{:#?}", f);
                add(&merged, left == 0);
                add(&conflicts, left > 0);
                add(&added, b.is_none());
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let seen = [merged, conflicts, binary, deleted, added].map(|c| c.get());
        println!("merged, conflicts, binary, deleted, added: {seen:?}");
        assert!(
            seen.iter().zip(LEAST_GARBAGE).all(|(n, least)| *n >= least),
            "{seen:?}"
        );
    }
}
