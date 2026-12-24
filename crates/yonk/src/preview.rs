//! `yonk preview <rev> [--into <rev>] [--json]`: dry-run merging `rev` into
//! `--into` (default `HEAD`) and report, per file, whether Yonk merges it
//! cleanly and whether plain git would conflict. Bead yonk-dff.18.
//!
//! The merge runs in memory on blobs read straight from the object database
//! (`git merge-base`, `git diff --raw`, one `git cat-file --batch`): the
//! working tree, the index, the config and every ref stay untouched (only
//! `merge.directoryRenames` and, for some conflicts, `merge.conflictStyle` are
//! read), and no merge driver has to be registered.
//!
//! Only files changed on both sides (or moved by a directory rename, or in the
//! way of a directory, both below) are listed: any other file changed on one
//! side takes that side's version, which can't conflict. For each one:
//! - `clean`, with the strategy that merged it: `entity` (entity by entity),
//!   `structured` (lockfiles, `go.sum`, changelogs), `line` (whole-file line
//!   merge) or `trivial` (both sides made the same change);
//! - `conflict`, with the names of the top-level entities left in conflict
//!   (best effort: empty when the file has no entity parser or a version
//!   doesn't parse). A file that isn't UTF-8 is merged line by line, byte for
//!   byte, as the driver does; one with a NUL byte near its start, or whose
//!   blob can't be read, is a `binary` conflict;
//! - `git_would_conflict`: whether git's own line merge (histogram, as
//!   `git merge` runs it) conflicts on the same file.
//!
//! A changelog both sides added entries to is merged with the side order the
//! driver would learn from the past merges reachable from `--into`
//! ([`crate::changelog_order::order_at`], bead yonk-72w9), so the preview
//! runs the same merge the driver will.
//!
//! The files of one merge are linked as the driver links them (bead
//! yonk-ttoqt, rule in `yonk_core::checks::crossfile_conflicts`): a file that
//! Yonk merges cleanly where git conflicts keeps git's conflict when its new
//! code uses an entity that a file merged *before* it left in conflict. It is
//! then a `line` conflict. The order matters, so the files are merged in git's:
//! first the renamed files whose contents git merges while it follows renames
//! (renamed apart, or onto another file's path), then the rest from the last
//! path to the first, comparing each path as if it ended in `/`. A file merged
//! before the conflict it uses stays clean, as it does in the driver.
//!
//! Refactors recorded in `Yonk-Refactor:` trailers are replayed as the driver
//! replays them ([`crate::refactor_replay`], bead yonk-widh1): the merge then
//! runs on the rewritten versions, so one side's new call of a function the
//! other side renamed is clean. `git_would_conflict` is still about the
//! versions as committed. Where the replay can't be modelled (`YONK_REPLAY=0`,
//! several merge bases, an operation that refuses), the versions are merged as
//! committed.
//!
//! Before the files are linked, a cleanly merged JavaScript or TypeScript file is checked as
//! the driver checks it (bead yonk-vqqui, rule in
//! `yonk_core::checks::npm_deps`): one side's new import of an npm package the
//! other side removed from `package.json` is a conflict. The `package.json`
//! files come from the three commits; when they can't be read, the file gets
//! git's line merge, as in the driver. After a replay, both rules see the
//! rewritten versions.
//!
//! Renames are followed the way `git merge` follows them (exact and
//! similar-content file renames, 50% similarity, rename limit 7000): a file
//! renamed on one side and edited on the other is merged at its new path and
//! listed with `renamed_from`. Both sides renaming one file to different paths
//! (rename/rename), or two files ending up at one path (rename/add,
//! rename/rename onto one path), is a `rename` conflict. The second only when
//! git conflicts: it runs the driver on the two files, without a base, and that
//! may merge them. A renamed file the other side edited is merged at its old
//! path first, and both merges have to be clean. Both files are then listed as
//! clean. A file the sides renamed apart is merged first too, and meets the
//! other file at either new path. That is always a conflict, but the names the
//! second merge leaves in conflict count for the files merged later, as they do
//! for any pair that conflicts. More than two files at one path, or a renamed file the other side
//! deleted, are always a conflict.
//!
//! File modes merge too: a file both sides add, one of them executable, is a
//! `rename` conflict (two files at one path) even when its contents merge. So
//! is a file that ends up a symlink on one side and a regular file on the
//! other when both changed it (git's "distinct types"), whatever the contents.
//! Git runs no driver on symlinks: two different targets are a `line` conflict.
//!
//! A submodule is followed like a file whose contents are its commit: it can be
//! renamed, moved by a directory rename or in the way of a directory, and is a
//! type of its own next to regular files and symlinks. Two different commits
//! are a `line` conflict, unless the submodule is checked out and one side's
//! commit contains the other's (and both the base's): git takes that one.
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
//! A file can't share its path with a directory: when the merge leaves a file
//! at `x` and another below `x/` (one side adds `x`, the other `x/y.ts`), the
//! file `x` is a `location` conflict, listed at `x` though git records it as
//! `x~HEAD` or `x~<rev>`. When the side that has `x/y.ts` replaced an `x` the
//! other side left alone, nothing is in the way and the merge is clean.
//!
//! Exit codes: 0 every file merges cleanly, 1 at least one conflict, 2 on
//! error (bad revision, not a repository).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::checks::crossfile_conflicts::{self, RunLog};
use yonk_core::checks::{npm_deps, FileVersions};
use yonk_core::line::{self, ConflictStyle, DiffAlgorithm};
use yonk_core::merge::{FallbackReason, MergeReport, MergeStrategy};
use yonk_core::packet::{self, PacketInput};
use yonk_core::parse::parse_entities;
use yonk_core::provenance::Trace;
use yonk_core::refactor::{self, replay};
use yonk_core::structured::changelog::with_side_order;
use yonk_core::{EntityKind, Language, MergeOptions, MergeOutcome};

use crate::gitread::{cat_blobs, commit, diff_raw_with_submodules, git, RawEntry, Renames};
use crate::merge_cmd::{self, merge_one};
use crate::refactor_replay;

/// The mode of a symlink in a git tree.
const SYMLINK: &str = "120000";

/// The mode of a submodule in a git tree. Its id names a commit of another
/// repository, never a blob to read.
const SUBMODULE: &str = "160000";

/// The id of the empty blob, in a SHA-1 and in a SHA-256 repository.
const EMPTY_BLOBS: [&str; 2] = [
    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813",
];

/// The variables that point git at another repository than the one asked for.
const REPO_VARS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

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
    /// One entry per file changed on both sides, moved by a directory rename
    /// or in the way of a directory, sorted by path.
    pub files: Vec<FileOutcome>,
    pub total: Totals,
    /// Whether every file merges cleanly.
    pub clean: bool,
}

#[derive(Debug, Default)]
pub struct Totals {
    /// Files and submodules changed on either side.
    pub changed: usize,
    /// Files listed: changed on both sides, moved by a directory rename, or
    /// in the way of a directory.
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
    /// two files ending up at one path, also when only their modes differ, or
    /// two of a regular file, a symlink and a submodule on the two sides),
    /// `location` (moved by the other side's directory rename, or a file
    /// where the merge needs a directory) or `binary` (not UTF-8 with a NUL
    /// byte near the start, or an unreadable blob).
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
        split_empty_renames(diff_raw_with_submodules(
            repo,
            &base,
            &ours,
            Renames::Detect,
        )?),
        split_empty_renames(diff_raw_with_submodules(
            repo,
            &base,
            &theirs,
            Renames::Detect,
        )?),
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
    let in_the_way = files_in_the_way(repo, [&ours, &theirs], &targets, &slots)?;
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
    // Mergeable contents are not enough: the types and modes must merge too.
    let in_both = slots.iter().filter(|(_, s)| {
        s.changed[0] && s.changed[1] && s.sides.iter().all(|(_, blob)| blob.is_some())
    });
    let mut met: Vec<(&str, [&str; 2])> = targets
        .iter()
        .filter_map(|(path, keys)| Some((*path, met_at(path, keys, &slots)?)))
        .collect();
    let keys: BTreeSet<&str> = in_both
        .map(|(key, _)| key.as_str())
        .chain(met.iter().flat_map(|(_, keys)| *keys))
        .chain(same.iter().flat_map(|path| targets[path].iter().copied()))
        .collect();
    let modes = slot_modes(repo, [&base, &ours, &theirs], &keys, &slots)?;
    same.retain(|path| {
        let mut merged = targets[path].iter().map(|key| merged_mode(&modes[key]));
        let first = merged.next().flatten();
        first.is_some() && merged.all(|mode| mode == first)
    });

    // Only blobs: a submodule's commit is not in this repository. A file with
    // no modes is deleted on a side, and needs no text.
    let mut ids: Vec<&str> = slots
        .iter()
        .filter(|(_, s)| s.changed[0] && s.changed[1])
        .filter_map(|(key, s)| Some((s, modes.get(key.as_str())?)))
        .flat_map(|(s, modes)| {
            [&s.base, &s.sides[0].1, &s.sides[1].1]
                .into_iter()
                .zip(modes)
        })
        .filter(|(_, mode)| mode.as_deref() != Some(SUBMODULE))
        .filter_map(|(id, _)| id.as_deref())
        .collect();
    // Git merges the contents of two regular files only, and doesn't follow a
    // rename whose file is of another type on the other side.
    met.retain(|(_, keys)| {
        (0..2).all(|s| {
            let modes = &modes[keys[s]];
            modes[s + 1].is_some() && modes.iter().flatten().all(|m| non_file(m).is_none())
        })
    });
    for (_, keys) in &met {
        ids.extend((0..2).filter_map(|s| slots[keys[s]].sides[s].1.as_deref()));
    }
    ids.sort_unstable();
    ids.dedup();
    let blobs = cat_blobs(repo, &ids)?;

    // The files whose contents both sides changed, merged in git's order: a
    // conflict is linked only to files merged after it.
    let replayable = slots.iter().any(|(key, s)| {
        let paths = || slot_paths(key, s).into_iter().chain([key.as_str()]);
        s.changed[0] && s.changed[1] && paths().any(refactor::is_supported_path)
    }) || met
        .iter()
        .any(|(path, _)| refactor::is_supported_path(path));
    let mut links = Links::new([&base, &ours, &theirs]);
    if replayable {
        links.replay = Replay::read(repo, &base, &ours, &theirs);
    }
    let mut last: Vec<(&str, &str, &Slot)> = Vec::new(); // path, key, slot
    let type_conflict = |key: &str, slot: &Slot| type_conflict(slot, modes.get(key)?);
    // Git gives the driver no base when a symlink or a submodule became a file
    // on both sides.
    let driver_base = |key: &str, slot: &Slot| {
        let [(_, o), (_, t)] = &slot.sides;
        let two_way = modes.get(key).is_some_and(both_replace_non_file)
            && o != t
            && slot.base != *o
            && slot.base != *t;
        slot.base.clone().filter(|_| !two_way)
    };
    let in_pair: BTreeSet<&str> = met.iter().flat_map(|(_, keys)| *keys).collect();
    // The merges of renamed files at their old paths, by key.
    let mut nested: BTreeMap<&str, (FileOutcome, Option<Vec<u8>>)> = BTreeMap::new();
    let mut nested_opts = merge_options();
    // As git asks for, to tell these markers from the outer merge's.
    nested_opts.line.marker_size += 1;
    for (key, slot) in slots.iter().filter(|(_, s)| s.changed[0] && s.changed[1]) {
        let [(_, o), (_, t)] = &slot.sides;
        if !slot.renamed_apart(key) && !collided.contains_key(key.as_str()) {
            last.push((slot_paths(key, slot)[0], key, slot));
        } else if slot.base.is_some()
            && o.is_some()
            && t.is_some()
            && (in_pair.contains(key.as_str()) || crossfile_conflicts::is_code_path(key))
            && type_conflict(key, slot).is_none()
        {
            // git merges its contents first, at its old path. Unless it is in
            // a pair, the file is a `rename` conflict anyway: only its
            // conflicts' names count.
            if in_pair.contains(key.as_str()) {
                // Its markers are in what the second merge reads.
                nested_opts.line.style = *links.style.get_or_insert_with(|| conflict_style(repo));
            }
            let ids = [&driver_base(key, slot), o, t];
            let merge = merge_blobs(repo, &ours, key, ids, &blobs, &nested_opts, &mut links);
            nested.insert(key, merge);
        }
    }
    // The merges left, in git's order: of one file, or of two at one path.
    enum Last<'a> {
        File(&'a str, &'a Slot),
        Pair([&'a str; 2]),
    }
    let mut last: Vec<(&str, Last)> = last
        .into_iter()
        .map(|(path, key, slot)| (path, Last::File(key, slot)))
        .chain(met.into_iter().map(|(path, keys)| (path, Last::Pair(keys))))
        .collect();
    last.sort_by(|(a, _), (b, _)| merge_order(a, b));
    let mut merged: BTreeMap<&str, FileOutcome> = BTreeMap::new();
    // The pairs that merge cleanly, by path.
    let mut paired: BTreeMap<&str, FileOutcome> = BTreeMap::new();
    for (path, what) in last {
        let (key, slot) = match what {
            Last::File(key, slot) => (key, slot),
            Last::Pair(keys) => {
                // Also when the pair conflicts anyway: the names its merge
                // leaves in conflict count for the files after it.
                let side = |s: usize| {
                    let slot = &slots[keys[s]];
                    let own = match nested.get(keys[s]) {
                        Some((_, Some(bytes))) => return Some(bytes.clone()),
                        // The driver refused the first merge: git goes on with
                        // our version, or with each side's own at its own path
                        // when the sides renamed the file apart.
                        Some((_, None)) if !slot.renamed_apart(keys[s]) => 0,
                        _ => s,
                    };
                    read_blob(repo, &slot.sides[own].1, &blobs)
                };
                let (Some(o), Some(t)) = (side(0), side(1)) else {
                    continue;
                };
                // Two files that are the same as committed: git takes one and
                // runs no second merge, even if a first merge changed it. The
                // pair stays a conflict here.
                let committed = |s: usize| (&slots[keys[s]].sides[s].1, &modes[keys[s]][s + 1]);
                let in_place = (0..2).all(|s| slots[keys[s]].moved[s].is_none());
                if o != t && in_place && committed(0) == committed(1) {
                    continue;
                }
                let mut f = merge_pair(repo, &ours, path, [&o, &t], &mut links);
                let merges = |key: &str| {
                    let slot = &slots[key];
                    let moved = slot.moved.iter().any(Option::is_some);
                    let deleted = slot.sides.iter().any(|(_, blob)| blob.is_none());
                    !(slot.stays
                        || slot.renamed_apart(key)
                        || (moved && (mode != DirRenames::Move || key == path))
                        || (slot.base.is_some() && deleted)
                        || nested.get(key).is_some_and(|(f, _)| f.outcome != "clean"))
                };
                let [ours_mode, theirs_mode] = keys.map(|key| merged_mode(&modes[key]));
                if f.outcome == "clean"
                    && keys.into_iter().all(merges)
                    && ours_mode.is_some()
                    && ours_mode == theirs_mode
                {
                    f.git_would_conflict |= keys
                        .iter()
                        .any(|key| nested.get(key).is_some_and(|(f, _)| f.git_would_conflict));
                    paired.insert(path, f);
                }
                continue;
            }
        };
        let [(_, o), (_, t)] = &slot.sides;
        let conflict = type_conflict(key, slot);
        let forwards = |modes| submodule_fast_forwards(repo, key, slot, modes);
        let f = match conflict {
            Some(_) if modes.get(key).is_some_and(forwards) => FileOutcome {
                path: path.to_string(),
                renamed_from: None,
                outcome: "clean",
                strategy: "trivial",
                conflicts: 0,
                entities: Vec::new(),
                git_would_conflict: false,
            },
            // Git runs no driver, so later files have no conflict to link to.
            Some(strategy) => FileOutcome {
                path: path.to_string(),
                renamed_from: None,
                outcome: "conflict",
                strategy,
                conflicts: 1,
                entities: Vec::new(),
                git_would_conflict: true,
            },
            None => {
                let ids = [&driver_base(key, slot), o, t];
                preview_file(repo, &ours, path, ids, &blobs, &mut links)
            }
        };
        merged.insert(key, f);
    }

    let mut files = Vec::new();
    for (key, slot) in &slots {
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
            } else if let Some(f) = paired.get(path) {
                FileOutcome {
                    outcome: f.outcome,
                    strategy: f.strategy,
                    conflicts: 0,
                    git_would_conflict: f.git_would_conflict,
                    ..rename_conflict(path)
                }
            } else {
                rename_conflict(path)
            });
        } else if let Some(mut f) = merged.remove(key.as_str()) {
            f.renamed_from = renamed_from(&f.path);
            if modes
                .get(key.as_str())
                .is_some_and(|m| merged_mode(m).is_none())
            {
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
        } else if moved.is_some() || slot.stays {
            // Changed on one side only: that side's version wins, at the
            // path the other side's directory rename gives it.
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
    }
    // A file where the merge also needs a directory conflicts, whatever its
    // contents merge to, and also when only one side changed it.
    for path in in_the_way {
        let mut listed = false;
        for f in files.iter_mut().filter(|f| f.path == path) {
            listed = true;
            if f.outcome == "clean" {
                f.outcome = "conflict";
                f.strategy = "location";
                f.conflicts = 1;
                f.git_would_conflict = true;
            }
        }
        if !listed {
            files.push(FileOutcome {
                path,
                renamed_from: None,
                outcome: "conflict",
                strategy: "location",
                conflicts: 1,
                entities: Vec::new(),
                git_would_conflict: true,
            });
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

/// The files the merge leaves at a path where it also needs a directory: the
/// ancestors of a changed file's final path (`targets`) that are files too.
/// `commits` are ours and theirs. Runs no git command unless a directory
/// rename moved a file.
fn files_in_the_way(
    repo: &Path,
    commits: [&str; 2],
    targets: &BTreeMap<&str, Vec<&str>>,
    slots: &BTreeMap<String, Slot>,
) -> Result<BTreeSet<String>> {
    let ancestors = |path| {
        std::iter::successors(Some(parent(path)), |dir| Some(parent(dir)))
            .take_while(|dir| !dir.is_empty())
    };
    let mut found: BTreeSet<String> = targets
        .keys()
        .flat_map(|path| ancestors(path))
        .filter(|dir| targets.contains_key(dir))
        .map(str::to_string)
        .collect();
    // Without a move, a file neither side changed can't be in the way: the
    // side with a file below its path replaced it. A moved file may land
    // below one, though, and `targets` doesn't list that one.
    let asked: BTreeSet<&str> = slots
        .values()
        .flat_map(|slot| slot.moved.iter().zip(&slot.sides))
        .filter(|(moved, _)| moved.is_some())
        .flat_map(|(_, (path, _))| ancestors(path))
        .filter(|dir| !targets.contains_key(dir))
        .collect();
    let asked: Vec<&str> = asked.into_iter().collect();
    let [ours, theirs] = commits.map(|commit| file_modes(repo, commit, &asked));
    let theirs = theirs?;
    let is_file = |mode: &String| mode != "040000";
    found.extend(
        ours?
            .into_iter()
            .filter(|(path, mode)| is_file(mode) && theirs.get(path).is_some_and(is_file))
            .map(|(path, _)| path),
    );
    Ok(found)
}

/// Whether the files `keys` that end up at `path` are one from each side with
/// the same contents, which git merges cleanly when their modes are the same
/// too (the caller checks, with [`merged_mode`]). Not when git conflicts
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

/// The two files (their keys, ours and theirs) that meet at `path`, one from
/// each side, as when one side renames a file there and the other adds one. Git
/// runs the driver on such a pair, without a base; a renamed file the other side
/// also changed, at its old path or renamed to another one, is merged there
/// first. `None` for any other files at one path.
fn met_at<'a>(
    path: &str,
    keys: &[&'a str],
    slots: &BTreeMap<String, Slot>,
) -> Option<[&'a str; 2]> {
    if keys.len() != 2 {
        return None;
    }
    let from = |s: usize| {
        keys.iter().copied().find(|key| {
            let slot = &slots[*key];
            let (at, blob) = &slot.sides[s];
            let other = &slot.sides[1 - s].1;
            slot.changed[s]
                && at == path
                && blob.is_some()
                && (other.is_none()
                    || !slot.changed[1 - s]
                    || (slot.base.is_some() && *key != path && slot.sides[1 - s].0 != path))
        })
    };
    let met = [from(0)?, from(1)?];
    (met[0] != met[1]).then_some(met)
}

/// The modes of one file in the base, ours and theirs; `None` where it is not.
type Modes = [Option<String>; 3];

/// The mode a file has after the merge, as merge-ort merges modes: the one a
/// side changed, or `None` when both sides changed it differently (always so
/// when both added the file with different modes) or it has
/// [`distinct_types`].
fn merged_mode(modes: &Modes) -> Option<&str> {
    if distinct_types(modes) {
        return None;
    }
    let [b, o, t] = modes.each_ref().map(Option::as_deref);
    match (o, t) {
        (mode, None) | (None, mode) => mode,
        _ if o == t || t == b => o,
        _ if o == b => t,
        _ => None,
    }
}

/// The mode of a symlink or a submodule; `None` for a regular file, whichever
/// its mode.
fn non_file(mode: &str) -> Option<&str> {
    [SYMLINK, SUBMODULE].contains(&mode).then_some(mode)
}

/// Whether the sides have two different types of file: regular, symlink or
/// submodule. Git conflicts on that when both sides changed the file.
fn distinct_types([_, o, t]: &Modes) -> bool {
    matches!((o, t), (Some(o), Some(t)) if non_file(o) != non_file(t))
}

/// Whether both sides turned a symlink or a submodule into a regular file.
fn both_replace_non_file([b, o, t]: &Modes) -> bool {
    let regular = |mode: &Option<String>| mode.as_ref().is_some_and(|m| non_file(m).is_none());
    b.as_deref().and_then(non_file).is_some() && regular(o) && regular(t)
}

/// The strategy to report for a file both sides changed that git leaves in
/// conflict without a content merge: [`distinct_types`], or symlinks or
/// submodules whose targets or commits both sides changed differently (but see
/// [`submodule_fast_forwards`]). `None` for any other file.
fn type_conflict(slot: &Slot, modes: &Modes) -> Option<&'static str> {
    if distinct_types(modes) {
        return Some("rename");
    }
    let [(_, o), (_, t)] = &slot.sides;
    // Both sides have the same type here.
    let no_text = modes[1].as_deref().and_then(non_file).is_some();
    (no_text && o != t && slot.base != *o && slot.base != *t).then_some("line")
}

/// Whether git merges the submodule `key`, which both sides moved to another
/// commit, by taking one side's: that commit contains the other's, and both
/// contain the base's. As git does, this asks the submodule's own repository,
/// where it is checked out. Without it, or on any error: `false`, a conflict.
fn submodule_fast_forwards(repo: &Path, key: &str, slot: &Slot, modes: &Modes) -> bool {
    let [(ours_path, ours), (theirs_path, theirs)] = &slot.sides;
    let (Some(base), Some(ours), Some(theirs)) = (&slot.base, ours, theirs) else {
        return false;
    };
    let submodules = modes.iter().all(|m| m.as_deref() == Some(SUBMODULE));
    if !submodules || ours_path != key || theirs_path != key {
        return false;
    }
    let Ok(top) = git(repo, &["rev-parse", "--show-toplevel"]) else {
        return false;
    };
    let git_dir = Path::new(top.strip_suffix('\n').unwrap_or(&top))
        .join(key)
        .join(".git");
    let contains = |old: &str, new: &str| {
        // `--git-dir`, not `-C`: git must not look for another repository in
        // the directories above when this one is missing or broken. Nor may a
        // hook's environment point it at the superproject's objects, or a
        // partial clone fetch a missing commit (older versions of git know
        // only `GIT_ALLOW_PROTOCOL`).
        let mut cmd = Command::new("git");
        for var in REPO_VARS {
            cmd.env_remove(var);
        }
        cmd.env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .arg("--git-dir")
            .arg(&git_dir)
            .args(["merge-base", "--is-ancestor", old, new])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    contains(base, ours)
        && contains(base, theirs)
        && (contains(ours, theirs) || contains(theirs, ours))
}

/// The [`Modes`] of the file of each of `keys`. `commits` are the base, ours
/// and theirs. Runs no git command for no keys.
fn slot_modes<'a>(
    repo: &Path,
    commits: [&str; 3],
    keys: &BTreeSet<&'a str>,
    slots: &BTreeMap<String, Slot>,
) -> Result<BTreeMap<&'a str, Modes>> {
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
    let mut found: BTreeMap<&str, Modes> =
        keys.iter().map(|key| (*key, Modes::default())).collect();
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
            found.entry(key).or_default()[n] = Some(mode.clone());
        }
    }
    Ok(found)
}

/// The modes of the entries `paths` in `commit`: `100644`, `100755` or
/// `120000` for a file, `160000` for a submodule, `040000` for a directory.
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
            // `paths_present` leaves out submodules.
            let modes = file_modes(repo, commit, &asked)?;
            present.extend(
                modes
                    .into_iter()
                    .filter(|(_, mode)| mode == SUBMODULE)
                    .map(|(path, _)| path),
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
    let value = git_config(repo, "merge.directoryRenames").map(|v| v.to_ascii_lowercase());
    parse_dir_rename_mode(value.as_deref())
}

/// `git config --get <key>` in `repo`, trimmed; `None` when unset.
fn git_config(repo: &Path, key: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["config", "--get", key])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    out.status.success().then_some(value)
}

fn parse_dir_rename_mode(value: Option<&str>) -> DirRenames {
    match value {
        Some("true" | "yes" | "on" | "1") => DirRenames::Move,
        Some("false" | "no" | "off" | "0") => DirRenames::Off,
        _ => DirRenames::Conflict,
    }
}

/// A side's changes with each rename of an empty file as a delete and an add.
/// `git diff` pairs empty files, but merge-ort never does (it turns
/// `rename_empty` off): to `git merge` the old path is deleted, the new one is
/// a new file, and no directory rename follows from the two.
fn split_empty_renames(entries: Vec<RawEntry>) -> Vec<RawEntry> {
    let empty = |id: &Option<String>| id.as_deref().is_some_and(|id| EMPTY_BLOBS.contains(&id));
    let mut split = Vec::with_capacity(entries.len());
    for mut e in entries {
        if empty(&e.old) || empty(&e.new) {
            if let Some(from) = e.from.take() {
                split.push(RawEntry {
                    path: from,
                    from: None,
                    old: e.old.take(),
                    new: None,
                });
            }
        }
        split.push(e);
    }
    split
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

/// Whether a line of `git cat-file --batch-check` says that a path is no file
/// or directory. A submodule's commit is `missing` from this repository, or
/// `submodule` in newer versions of git, but a `commit` if it is here too.
fn absent(line: &str) -> bool {
    line.ends_with(" missing")
        || line.ends_with(" submodule")
        || line.split(' ').nth(1) == Some("commit")
}

/// Which of `paths` are files or directories in `commit`'s tree, in one `git
/// cat-file --batch-check`. A submodule is neither, so a directory replaced by
/// one is gone, as in merge-ort. A path with a newline can't be asked and counts as present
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
        if !absent(line) {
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

/// The order `git merge` merges file contents in: from the last path to the
/// first, each compared as if it ended in `/` (merge-ort sorts a file next to
/// a directory of its name), so `a.ts` comes before `a.ts.ts`.
fn merge_order(a: &str, b: &str) -> std::cmp::Ordering {
    b.bytes().chain(*b"/").cmp(a.bytes().chain(*b"/"))
}

/// The refactors each side recorded since the merge base, which the driver
/// replays onto the other side's code (`refactor_replay::prepare`).
struct Replay {
    ours: Vec<refactor::Op>,
    theirs: Vec<refactor::Op>,
    manifests: replay::SideManifests,
}

impl Replay {
    /// `None` when there is nothing to replay, replay is turned off, or the
    /// merge isn't one the preview models: with several merge bases git
    /// merges a virtual one.
    fn read(repo: &Path, base: &str, ours: &str, theirs: &str) -> Option<Replay> {
        if replay_disabled(std::env::var(refactor_replay::ENV_DISABLE).ok().as_deref()) {
            return None;
        }
        let recorded = |side| refactor_replay::recorded(repo, base, side);
        let (ours_ops, theirs_ops) = (recorded(ours)?, recorded(theirs)?);
        if ours_ops.is_empty() && theirs_ops.is_empty() {
            return None;
        }
        let bases = git(repo, &["merge-base", "--all", ours, theirs]).ok()?;
        if bases.lines().count() != 1 {
            return None;
        }
        let manifests = |rev| refactor_replay::manifests_at(repo, rev);
        Some(Replay {
            ours: ours_ops,
            theirs: theirs_ops,
            manifests: replay::SideManifests {
                base: manifests(base),
                ours: manifests(ours),
                theirs: manifests(theirs),
            },
        })
    }

    /// The versions the driver merges `path` from instead of these, if any.
    fn prepare(&self, path: &str, b: &str, o: &str, t: &str) -> Option<replay::Prepared> {
        if b == o || b == t || !refactor::is_supported_path(path) {
            return None;
        }
        replay::prepare_in(path, b, o, t, &self.ours, &self.theirs, &self.manifests)
    }
}

/// Whether this value of `YONK_REPLAY` turns replay off, as in the driver.
fn replay_disabled(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim().to_ascii_lowercase();
        ["0", "false", "off", "no"].contains(&v.as_str())
    })
}

/// A `package.json`: its path, and its text in the base, ours, theirs and
/// the merge (empty where it is absent).
type Manifest = (String, [String; 4]);

/// What the driver knows of the merge beyond the file it merges: what the
/// files merged so far leave for the files merged after them (its cross-file
/// record, `merge_cmd::cross_file_links`, in memory), the merge's
/// `package.json` files, and the refactors to replay.
struct Links {
    /// The merge base, ours and theirs.
    commits: [String; 3],
    /// The manifests that govern the scripts of a directory, once read;
    /// `None` when they can't be read.
    manifests: BTreeMap<String, Option<Vec<Manifest>>>,
    log: RunLog,
    /// `merge.conflictStyle`, once read.
    style: Option<ConflictStyle>,
    /// The recorded refactors, if the driver would replay any.
    replay: Option<Replay>,
}

impl Links {
    fn new(commits: [&str; 3]) -> Links {
        Links {
            commits: commits.map(str::to_owned),
            manifests: BTreeMap::new(),
            log: RunLog::default(),
            style: None,
            replay: None,
        }
    }

    /// Apply the driver's npm dependency check
    /// (`merge_cmd::npm_dependency_breaks`) to the merge of `path`
    /// (`versions`: base, ours, theirs): a clean merge that keeps a side's new
    /// import of a package the merged `package.json` files no longer declare
    /// gets the import put in a conflict. True when it did. What can't be
    /// checked gets git's line merge in place of a clean entity merge.
    fn npm_breaks(
        &mut self,
        repo: &Path,
        path: &str,
        versions: [&str; 3],
        report: &mut MergeReport,
        opts: &MergeOptions,
    ) -> bool {
        let [base, ours, theirs] = versions;
        if report.outcome.conflicts() > 0
            || !npm_deps::may_add_package_import(path, base, ours, theirs)
        {
            return false;
        }
        let commits = &self.commits;
        let manifests = self
            .manifests
            .entry(parent(path).to_owned())
            .or_insert_with(|| read_manifests(repo, path, commits).ok());
        let found = manifests.as_ref().and_then(|manifests| {
            let files: Vec<FileVersions> = manifests
                .iter()
                .map(|(path, [base, ours, theirs, merged])| FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                })
                .collect();
            let script = FileVersions {
                path,
                base,
                ours,
                theirs,
                merged: report.outcome.text(),
            };
            npm_deps::script_missing_imports(&script, &files)
        });
        let Some(found) = found else {
            if matches!(report.strategy, MergeStrategy::Entity) {
                *report = git_line_report(versions, opts);
            }
            return false;
        };
        if found.is_empty() {
            return false;
        }
        let style = *self.style.get_or_insert_with(|| conflict_style(repo));
        let (merged, blocks) =
            npm_deps::conflict_imports(report.outcome.text(), &found, style, opts.line.marker_size);
        report.outcome = MergeOutcome::Conflict {
            merged,
            conflicts: blocks.max(1),
        };
        true
    }

    /// Apply the driver's cross-file rule to the merge of `path` (`versions`:
    /// base, ours, theirs). A conflicted file records its conflicted entities.
    /// A clean one whose new code uses a recorded entity gets git's conflict,
    /// if git has one, and records nothing. `npm`: [`Links::npm_breaks`] made
    /// the conflict.
    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        repo: &Path,
        path: &str,
        versions: [&str; 3],
        report: &mut MergeReport,
        trace: &Trace,
        opts: &MergeOptions,
        npm: bool,
    ) {
        if !crossfile_conflicts::is_code_path(path) {
            return;
        }
        if report.outcome.conflicts() > 0 {
            let names = self.conflicted_names(repo, path, versions, report, trace, opts, npm);
            let names = names.into_iter().map(|name| (path.to_owned(), name));
            self.log.conflicts.extend(names);
            return;
        }
        if self.log.conflicts.is_empty() {
            return;
        }
        let [b, o, t] = versions;
        let used = crossfile_conflicts::added_by_either(b, o, t);
        if self.log.conflict_used_by(path, &used).is_none() {
            return;
        }
        let git = line::merge_lines_with_options(b, o, t, &Default::default(), &opts.line);
        if merge_cmd::git_conflicts(report, || git.conflicts) {
            *report = merge_cmd::kept_link_report(git);
        }
    }

    /// The entities a conflicted merge names for later files, as the driver
    /// names them (`merge_cmd::conflicted_names`). After a line merge they
    /// come from the conflict blocks, whose extent depends on the style. The
    /// blocks of an `npm` conflict are in the report only, already styled.
    #[allow(clippy::too_many_arguments)]
    fn conflicted_names(
        &mut self,
        repo: &Path,
        path: &str,
        [base, ours, theirs]: [&str; 3],
        report: &MergeReport,
        trace: &Trace,
        opts: &MergeOptions,
        npm: bool,
    ) -> Vec<String> {
        if !matches!(report.strategy, MergeStrategy::Line(_)) {
            return merge_cmd::conflicted_names(report, trace, None);
        }
        let style = *self.style.get_or_insert_with(|| conflict_style(repo));
        let styled = (style != ConflictStyle::Merge && !npm).then(|| {
            let line = line::MergeOptions { style, ..opts.line };
            line::merge_lines_with_options(base, ours, theirs, &Default::default(), &line).text
        });
        let input = PacketInput {
            path,
            base,
            ours,
            theirs,
            merged: styled.as_deref().unwrap_or(report.outcome.text()),
            marker_size: opts.line.marker_size,
        };
        let built = packet::build(&input, packet::Intent::default());
        merge_cmd::conflicted_names(report, trace, Some(&built))
    }
}

/// git's line merge, for a file the npm check can't decide
/// (`merge_cmd::git_line_report`).
fn git_line_report([base, ours, theirs]: [&str; 3], opts: &MergeOptions) -> MergeReport {
    let line::LineMerge { text, conflicts } =
        line::merge_lines_with_options(base, ours, theirs, &Default::default(), &opts.line);
    MergeReport {
        outcome: if conflicts == 0 {
            MergeOutcome::Clean(text)
        } else {
            MergeOutcome::Conflict {
                merged: text,
                conflicts,
            }
        },
        strategy: MergeStrategy::Line(FallbackReason::Ambiguous),
        entities: None,
        import_sets: 0,
        line_conflicts: Some(conflicts),
        breaks: 0,
        refused_clean: false,
        config_clash: None,
        config_break: None,
    }
}

/// The `package.json` files that govern the script at `path`: those above it
/// and the members of their workspaces, read from `commits` as the driver
/// reads them for a `git merge` (`merge_cmd::read_manifests`).
fn read_manifests(repo: &Path, path: &str, commits: &[String; 3]) -> Result<Vec<Manifest>> {
    let mut out = manifest_batch(repo, npm_deps::manifest_paths(path), commits)?;
    let roots: Vec<(&str, npm_deps::Workspace)> = out
        .iter()
        .flat_map(|(path, [base, ours, theirs, _])| {
            [base, ours, theirs]
                .into_iter()
                .filter_map(|text| npm_deps::Workspace::from_manifest(text))
                .map(|workspace| (path.as_str(), workspace))
        })
        .collect();
    if roots.is_empty() {
        return Ok(out);
    }
    let mut members = BTreeSet::new();
    for commit in commits {
        for path in crate::gitread::package_manifests(repo, commit)? {
            if !out.iter().any(|(p, _)| *p == path)
                && roots.iter().any(|(root, w)| w.includes(root, &path))
            {
                members.insert(path);
            }
        }
    }
    if !members.is_empty() {
        out.extend(manifest_batch(
            repo,
            members.into_iter().collect(),
            commits,
        )?);
    }
    Ok(out)
}

/// The manifests at `paths` in one `git cat-file --batch`; one absent from
/// all three commits is left out.
fn manifest_batch(repo: &Path, paths: Vec<String>, commits: &[String; 3]) -> Result<Vec<Manifest>> {
    // The driver gives up on such a path, so its answer is the one to match.
    if paths.iter().any(|p| p.contains(char::is_whitespace)) {
        bail!("a path git cat-file cannot name");
    }
    let specs: Vec<String> = paths
        .iter()
        .flat_map(|p| commits.each_ref().map(|commit| format!("{commit}:{p}")))
        .collect();
    let ids: Vec<&str> = specs.iter().map(String::as_str).collect();
    let blobs = cat_blobs(repo, &ids)?;
    let mut out = Vec::new();
    for (path, specs) in paths.into_iter().zip(specs.chunks_exact(3)) {
        let text = |i: usize| blobs.get(specs[i].as_str()).cloned().flatten();
        let versions = [text(0), text(1), text(2)];
        if versions.iter().all(Option::is_none) {
            continue;
        }
        let [base, ours, theirs] = versions.map(Option::unwrap_or_default);
        let merged = merged_manifest(&base, &ours, &theirs);
        out.push((path, [base, ours, theirs, merged]));
    }
    Ok(out)
}

/// A `package.json` as the driver's npm check merges it
/// (`merge_cmd::merged_manifest`, default options included); markers when it
/// conflicts, and `npm_deps` then takes its packages as unknown.
fn merged_manifest(base: &str, ours: &str, theirs: &str) -> String {
    if ours == theirs || base == theirs {
        return ours.to_owned();
    }
    if base == ours {
        return theirs.to_owned();
    }
    let opts = MergeOptions::default();
    match yonk_core::merge_files(Path::new("package.json"), base, ours, theirs, &opts) {
        Ok(outcome) => outcome.text().to_owned(),
        Err(_) => {
            line::merge_lines_with_options(base, ours, theirs, &Default::default(), &opts.line).text
        }
    }
}

/// `merge.conflictStyle` in `repo`; unset or unknown means git's default.
fn conflict_style(repo: &Path) -> ConflictStyle {
    git_config(repo, "merge.conflictStyle")
        .and_then(|v| merge_cmd::parse_style(&v))
        .unwrap_or_default()
}

/// A [`FileOutcome`] with no `renamed_from`.
fn file_outcome(
    path: &str,
    strategy: &'static str,
    conflicts: usize,
    entities: Vec<String>,
    git_would_conflict: bool,
) -> FileOutcome {
    FileOutcome {
        path: path.to_string(),
        renamed_from: None,
        outcome: if conflicts == 0 { "clean" } else { "conflict" },
        strategy,
        conflicts,
        entities,
        git_would_conflict,
    }
}

/// The merge of a file changed on both sides that its blob ids (base, ours,
/// theirs; `None` = absent) decide, and the blob that wins. `None` when the
/// contents have to be merged.
fn decided<'a>(
    path: &str,
    [b, o, t]: [&'a Option<String>; 3],
) -> Option<(FileOutcome, &'a Option<String>)> {
    let trivial = || file_outcome(path, "trivial", 0, Vec::new(), false);
    if o == t {
        // Same change (or both deleted): git and Yonk agree, nothing to merge.
        return Some((trivial(), o));
    }
    if b.is_some() && (o.is_none() || t.is_none()) {
        // Modified on one side, deleted on the other.
        return Some((file_outcome(path, "delete", 1, Vec::new(), true), &None));
    }
    if b.is_some() && (b == o || b == t) {
        // Edited on one side, only renamed on the other: the edit wins, also
        // when the file is binary.
        return Some((trivial(), if b == o { t } else { o }));
    }
    None
}

/// One file changed on both sides; `ids` are its blobs in the base, ours and
/// theirs, `None` = absent there. `into` is the commit merged into, whose past
/// merges set a changelog's side order as they would for the driver there.
/// `links` holds the conflicts of the files merged before this one, the merge's
/// commits and the refactors to replay.
fn preview_file(
    repo: &Path,
    into: &str,
    path: &str,
    ids: [&Option<String>; 3],
    blobs: &HashMap<&str, Option<String>>,
    links: &mut Links,
) -> FileOutcome {
    match decided(path, ids) {
        Some((f, _)) => f,
        None => merge_contents(repo, into, path, ids, blobs, &merge_options(), links).0,
    }
}

/// [`preview_file`], with the merged bytes, conflict markers included. They are
/// `None` when there are none: a binary conflict or a blob that can't be read.
fn merge_blobs(
    repo: &Path,
    into: &str,
    path: &str,
    ids: [&Option<String>; 3],
    blobs: &HashMap<&str, Option<String>>,
    opts: &MergeOptions,
    links: &mut Links,
) -> (FileOutcome, Option<Vec<u8>>) {
    match decided(path, ids) {
        Some((f, id)) => (f, read_blob(repo, id, blobs)),
        None => merge_contents(repo, into, path, ids, blobs, opts, links),
    }
}

/// The bytes of a blob, from `blobs` when it is UTF-8 (see [`blob_bytes`]).
fn read_blob(
    repo: &Path,
    id: &Option<String>,
    blobs: &HashMap<&str, Option<String>>,
) -> Option<Vec<u8>> {
    let text = id.as_deref().and_then(|id| blobs.get(id)?.as_ref());
    match text {
        Some(text) => Some(text.clone().into_bytes()),
        None => blob_bytes(repo, id),
    }
}

/// The driver's merge of the blobs `ids`, and its bytes (see [`merge_blobs`]).
fn merge_contents(
    repo: &Path,
    into: &str,
    path: &str,
    ids: [&Option<String>; 3],
    blobs: &HashMap<&str, Option<String>>,
    opts: &MergeOptions,
    links: &mut Links,
) -> (FileOutcome, Option<Vec<u8>>) {
    let text = |id: &Option<String>| -> Option<&str> {
        match id {
            None => Some(""),
            Some(id) => blobs.get(id.as_str()).and_then(|t| t.as_deref()),
        }
    };
    if let [Some(b), Some(o), Some(t)] = ids.map(text) {
        let (f, merged) = merge_text(repo, into, path, [b, o, t], opts, links);
        return (f, Some(merged.into_bytes()));
    }
    // Not UTF-8, or a lost blob: the driver merges bytes, or gives up.
    match ids.map(|id| blob_bytes(repo, id)) {
        [Some(b), Some(o), Some(t)] => merge_raw(path, [&b, &o, &t], opts),
        _ => (file_outcome(path, "binary", 1, Vec::new(), true), None),
    }
}

/// The driver's merge of two files at one path, ours and theirs: without a base.
fn merge_pair(
    repo: &Path,
    into: &str,
    path: &str,
    [o, t]: [&[u8]; 2],
    links: &mut Links,
) -> FileOutcome {
    if o == t {
        return file_outcome(path, "trivial", 0, Vec::new(), false);
    }
    let opts = merge_options();
    match (std::str::from_utf8(o), std::str::from_utf8(t)) {
        (Ok(o), Ok(t)) => merge_text(repo, into, path, ["", o, t], &opts, links).0,
        _ => merge_raw(path, [b"", o, t], &opts).0,
    }
}

/// The driver's merge of versions (base, ours, theirs) that aren't all UTF-8,
/// and its bytes; `None` for a binary conflict.
fn merge_raw(
    path: &str,
    versions: [&[u8]; 3],
    opts: &MergeOptions,
) -> (FileOutcome, Option<Vec<u8>>) {
    match merge_bytes(versions, opts) {
        Some(m) => (
            file_outcome(path, "line", m.conflicts, Vec::new(), m.conflicts > 0),
            // Each char is one byte.
            m.text.chars().map(|c| u8::try_from(c).ok()).collect(),
        ),
        None => (file_outcome(path, "binary", 1, Vec::new(), true), None),
    }
}

/// The driver's merge of `original` (base, ours, theirs) at `path`, and its
/// text, conflict markers included.
fn merge_text(
    repo: &Path,
    into: &str,
    path: &str,
    original: [&str; 3],
    opts: &MergeOptions,
    links: &mut Links,
) -> (FileOutcome, String) {
    let [bt, ot, tt] = original;
    let file = Path::new(path);
    // As in `merge_cmd::run`: replay, merge, npm check, link rule, all on the
    // same versions.
    let prepared = links
        .replay
        .as_ref()
        .and_then(|r| r.prepare(path, bt, ot, tt));
    let versions = prepared
        .as_ref()
        .map_or(original, |p| [&p.base, &p.ours, &p.theirs]);
    let replayed = prepared.is_some();
    let [vb, vo, vt] = versions;
    let (mut report, trace) = merge_driver(repo, into, file, vb, vo, vt, opts);
    let npm = links.npm_breaks(repo, path, versions, &mut report, opts);
    links.apply(repo, path, versions, &mut report, &trace, opts, npm);
    let git_conflicts = if replayed {
        // The report's own count is of the rewritten versions.
        line::merge_lines_with_options(bt, ot, tt, &Default::default(), &opts.line).conflicts
    } else {
        line_conflicts(&report, bt, ot, tt, opts)
    };
    let strategy = match report.strategy {
        // Only the replay made two versions equal; the sides differ.
        MergeStrategy::Trivial if replayed => "entity",
        MergeStrategy::Trivial => "trivial",
        MergeStrategy::Entity if report.entities.is_none() => "structured",
        MergeStrategy::Entity | MergeStrategy::GitIdentical => "entity",
        MergeStrategy::Line(_) => "line",
    };
    let git = git_conflicts > 0;
    match report.outcome {
        MergeOutcome::Clean(text) => (file_outcome(path, strategy, 0, Vec::new(), git), text),
        MergeOutcome::Conflict { merged, conflicts } => {
            let entities = conflicted_entities(file, versions, opts);
            let f = file_outcome(path, strategy, conflicts.max(1), entities, git);
            // Only a first merge's text (longer markers) is merged again.
            if opts.line.marker_size == merge_options().line.marker_size {
                return (f, merged);
            }
            let text = name_markers(path, versions, &merged, opts).unwrap_or(merged);
            (f, text)
        }
    }
}

/// `merged` with the entity and the packet of each conflict named in its opening
/// marker, as the driver writes them (`merge_cmd::annotate`). `None` when the
/// path has no packet.
fn name_markers(
    path: &str,
    [base, ours, theirs]: [&str; 3],
    merged: &str,
    opts: &MergeOptions,
) -> Option<String> {
    let file = packet::packet_file(Path::new(".git"), path)?;
    let shown = file.to_string_lossy().replace('\\', "/");
    let input = PacketInput {
        path,
        base,
        ours,
        theirs,
        merged,
        marker_size: opts.line.marker_size,
    };
    let built = packet::build(&input, packet::Intent::default());
    Some(packet::annotate_entity_markers(merged, &built, &shown))
}

/// How many leading bytes git, and the driver, look for a NUL in to call a
/// file binary.
const BINARY_PROBE: usize = 8000;

/// The bytes of a blob, empty for a file that isn't there (`None`), as git
/// hands them to the driver. `None` when git can't read the blob: it must not
/// pass for an empty file.
fn blob_bytes(repo: &Path, id: &Option<String>) -> Option<Vec<u8>> {
    let Some(id) = id else {
        return Some(Vec::new());
    };
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "blob", id])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// The driver's merge of a file (base, ours, theirs) that isn't UTF-8, line by
/// line with each byte as one char (`merge_cmd::merge_bytes`). `None` for a
/// binary file, which the driver refuses.
fn merge_bytes(versions: [&[u8]; 3], opts: &MergeOptions) -> Option<line::LineMerge> {
    let binary = |v: &[u8]| v.iter().take(BINARY_PROBE).any(|b| *b == 0);
    if versions.into_iter().any(binary) {
        return None;
    }
    let [b, o, t] = versions.map(|v| v.iter().map(|b| char::from(*b)).collect::<String>());
    Some(line::merge_lines_with_options(
        &b,
        &o,
        &t,
        &Default::default(),
        &opts.line,
    ))
}

/// The options the merge driver merges with, as far as they decide whether a
/// merge is clean and what a clean merge contains.
fn merge_options() -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm: GIT_MERGE_DIFF,
            level: line::MergeLevel::Zealous,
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
) -> (MergeReport, Trace) {
    let order = crate::changelog_order::order_at(repo, into, path, b, o, t);
    with_side_order(order, || merge_one(path, b, o, t, opts))
}

/// Names of the top-level entities a conflicted merge leaves in conflict:
/// those that both sides changed differently and whose own three versions
/// don't merge cleanly. Empty when the language has no entity parser or a
/// version fails to parse.
fn conflicted_entities(path: &Path, [b, o, t]: [&str; 3], opts: &MergeOptions) -> Vec<String> {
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
                && merge_one(path, &eb, &eo, &et, opts).0.outcome.conflicts() > 0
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
    fn a_submodule_is_no_file_or_directory() {
        let id = "a".repeat(40);
        for (line, want) in [
            (format!("{id} blob 12"), false),
            (format!("{id} tree 34"), false),
            (format!("{id} commit 56"), true),
            (format!("{id} submodule"), true),
            (format!("{id}:some dir/x missing"), true),
        ] {
            assert_eq!(absent(&line), want, "{line}");
        }
    }

    #[test]
    fn splits_renames_of_empty_files_only() {
        type Entry<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<&'a str>);
        let split = |(path, from, old, new): Entry| -> Vec<[Option<String>; 4]> {
            let own = |s: Option<&str>| s.map(str::to_string);
            let entry = RawEntry {
                path: path.to_string(),
                from: own(from),
                old: own(old),
                new: own(new),
            };
            split_empty_renames(vec![entry])
                .into_iter()
                .map(|e| [Some(e.path), e.from, e.old, e.new])
                .collect()
        };
        let row = |(path, from, old, new): Entry| {
            [Some(path), from, old, new].map(|s| s.map(str::to_string))
        };
        for id in EMPTY_BLOBS.map(Some) {
            assert_eq!(
                split(("b", Some("a"), id, id)),
                [row(("a", None, id, None)), row(("b", None, None, id))]
            );
        }
        let (empty, full) = (Some(EMPTY_BLOBS[0]), Some("1234"));
        for same in [
            ("b", Some("a"), full, full),
            ("b", None, None, empty),
            ("b", None, empty, None),
            ("b", None, empty, full),
        ] {
            assert_eq!(split(same), [row(same)]);
        }
    }

    #[test]
    fn names_the_conflicted_entity_only() {
        let base = "function a() {\n  return 1;\n}\n\nfunction b() {\n  return 2;\n}\n";
        let ours = "function a() {\n  return 10;\n}\n\nfunction b() {\n  return 20;\n}\n";
        let theirs = "function a() {\n  return 11;\n}\n\nfunction b() {\n  return 2;\n}\n";
        let names = conflicted_entities(
            Path::new("x.ts"),
            [base, ours, theirs],
            &MergeOptions::default(),
        );
        assert_eq!(names, vec!["a".to_string()]);
    }

    #[test]
    fn merges_in_git_order() {
        // The order git 2.43 runs the driver in.
        let want = [
            "z.ts", "b.ts", "a0.ts", "a/x.ts", "a.tsx", "a.ts", "a.ts.ts", "a-b.ts",
        ];
        let mut got = want;
        got.sort_unstable();
        got.sort_by(|a, b| merge_order(a, b));
        assert_eq!(got, want);
    }

    #[test]
    fn merges_modes_and_types() {
        const F: Option<&str> = Some("100644");
        const X: Option<&str> = Some("100755");
        const L: Option<&str> = Some(SYMLINK);
        const S: Option<&str> = Some(SUBMODULE);
        // (base, ours, theirs, merged mode, distinct types)
        let cases = [
            (F, F, F, F, false),
            (F, X, F, X, false),
            (F, F, X, X, false),
            (F, X, X, X, false),
            (X, F, X, F, false),
            // Added on both sides, or on one.
            (None, F, F, F, false),
            (None, F, X, None, false),
            (None, X, F, None, false),
            (None, X, None, X, false),
            (None, None, L, L, false),
            // Deleted on one side, or on both.
            (F, None, X, X, false),
            (F, L, None, L, false),
            (F, None, None, None, false),
            // A symlink on one side only: never one mode.
            (F, L, X, None, true),
            (F, X, L, None, true),
            (F, L, F, None, true),
            (F, F, L, None, true),
            (None, L, F, None, true),
            (None, X, L, None, true),
            (L, L, F, None, true),
            (L, X, L, None, true),
            // The same type on both sides.
            (F, L, L, L, false),
            (None, L, L, L, false),
            (L, F, F, F, false),
            (L, F, X, None, false),
            (L, X, F, None, false),
            // A submodule is a third type.
            (F, S, F, None, true),
            (F, X, S, None, true),
            (S, S, F, None, true),
            (S, L, S, None, true),
            (None, S, L, None, true),
            (None, L, S, None, true),
            (S, S, S, S, false),
            (F, S, S, S, false),
            (None, S, S, S, false),
            (F, S, None, S, false),
            (S, F, F, F, false),
            (S, F, X, None, false),
        ];
        for (b, o, t, merged, distinct) in cases {
            let modes: Modes = [b, o, t].map(|m| m.map(str::to_string));
            assert_eq!(merged_mode(&modes), merged, "{modes:?}");
            assert_eq!(distinct_types(&modes), distinct, "{modes:?}");
        }
    }

    #[test]
    fn no_names_without_a_parser() {
        let names = conflicted_entities(
            Path::new("x.txt"),
            ["a\n", "b\n", "c\n"],
            &Default::default(),
        );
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
            let MergeOutcome::Clean(text) = r.0.outcome else {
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
        /// Calls the first function of this file of the base (not in JSON).
        calls: Option<usize>,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Damage {
        /// Cut after this percentage of the text.
        Cut(u8),
        /// Not code at all; the kind and a value.
        Garbage(u8, u8),
        /// A first line in Latin-1, so not UTF-8; the rest stays, and merges.
        /// With a NUL byte in that line, the file is binary.
        Latin1 { nul: bool },
        /// No bytes at all: git follows no rename of an empty file.
        Empty,
    }

    /// The kind of garbage that is not UTF-8.
    const NOT_UTF8: u8 = 1;

    fn damage() -> impl Strategy<Value = Damage> {
        prop_oneof![
            1 => (20u8..95).prop_map(Damage::Cut),
            1 => prop::bool::weighted(0.25).prop_map(|nul| Damage::Latin1 { nul }),
            1 => (
                prop::sample::select(&[0, NOT_UTF8, NOT_UTF8, 2, 3][..]),
                0u8..2
            )
                .prop_map(|(kind, v)| Damage::Garbage(kind, v)),
            1 => Just(Damage::Empty),
        ]
    }

    #[derive(Clone)]
    struct File {
        /// In every line and name, so no two files look alike or share names:
        /// git then pairs renames unambiguously, and a file uses another's
        /// entities only where [`Entity::calls`] says so.
        tag: String,
        ext: &'static str,
        entities: Vec<Entity>,
        damage: Option<Damage>,
        /// Mode 100755, not 100644.
        exec: bool,
        /// A symlink (mode 120000), whatever the damage and `exec` say.
        link: bool,
        /// The function `<tag>_f0` is called `<tag>_g0` here (not in JSON).
        renamed: bool,
        /// Imports `left-pad` (TypeScript only).
        imports: bool,
        /// These exact contents instead, whatever the rest says.
        raw: Option<String>,
    }

    /// On one line, so that a shrunk case is readable.
    impl std::fmt::Debug for File {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}:", self.tag)?;
            if let Some(raw) = &self.raw {
                return write!(f, " {raw:?}");
            }
            for e in &self.entities {
                let [a, b] = e.values;
                write!(f, " {}={a},{b}", e.id)?;
                if let Some(n) = e.calls {
                    write!(f, " calls {}", tag(n))?;
                }
            }
            if self.imports {
                write!(f, " imports")?;
            }
            if self.exec {
                write!(f, " exec")?;
            }
            if self.link {
                write!(f, " link")?;
            }
            if self.renamed {
                write!(f, " renamed")?;
            }
            self.damage.map_or(Ok(()), |d| write!(f, " {d:?}"))
        }
    }

    impl File {
        fn new(tag: String, ext: usize, n: u8, value: u8) -> File {
            let entity = |id| Entity {
                id,
                values: [value, 0],
                calls: None,
            };
            File {
                tag,
                ext: EXTS[ext],
                entities: (0..n).map(entity).collect(),
                damage: None,
                exec: false,
                link: false,
                renamed: false,
                imports: false,
                raw: None,
            }
        }

        /// A file with these contents, its path as its tag.
        fn raw(path: &str, text: &str) -> File {
            File {
                raw: Some(text.to_string()),
                ..File::new(path.to_string(), 0, 0, 0)
            }
        }

        fn mode(&self) -> &'static str {
            match (self.link, self.exec) {
                (true, _) => SYMLINK,
                (_, true) => "100755",
                _ => "100644",
            }
        }

        /// The file's bytes, for a symlink its target. Only [`Damage::Empty`]
        /// leaves none, and a symlink always has some.
        fn render(&self) -> Vec<u8> {
            if let Some(raw) = &self.raw {
                return raw.clone().into_bytes();
            }
            let t = &self.tag;
            if self.link {
                let v = self.entities.first().map_or(0, |e| e.values[0]);
                return format!("{t}_target{v}").into_bytes();
            }
            let one = |e: &Entity| {
                let (i, [a, b]) = (e.id, e.values);
                let first = |here: bool| if here && self.renamed { "g" } else { "f" };
                let d = first(i == 0);
                let call = |indent: &str, end: &str| {
                    e.calls.map_or(String::new(), |n| {
                        let callee = tag(n);
                        let c = first(callee == *t);
                        format!("{indent}{callee}_{c}0({t}_x){end}\n")
                    })
                };
                let (ts, py) = (call("  ", ";"), call("    ", ""));
                match self.ext {
                    "ts" => format!(
                        "export function {t}_{d}{i}({t}_x: number): number {{ // {t}\n  \
                         const {t}_a{i} = {t}_x + {a};\n  \
                         const {t}_m{i} = {t}_a{i} * 2;\n  \
                         const {t}_n{i} = {t}_m{i} - {t}_x;\n  \
                         const {t}_b{i} = {t}_n{i} + {b};\n{ts}  \
                         return {t}_b{i};\n}} // {t}_f{i}\n"
                    ),
                    "py" => format!(
                        "def {t}_{d}{i}({t}_x):\n    \
                         {t}_a{i} = {t}_x + {a}\n    \
                         {t}_m{i} = {t}_a{i} * 2\n    \
                         {t}_n{i} = {t}_m{i} - {t}_x\n    \
                         {t}_b{i} = {t}_n{i} + {b}\n{py}    \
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
                _ if self.imports => {
                    format!(
                        "// {t}\nimport {t}_p from 'left-pad';\n{}",
                        parts.join("\n")
                    )
                }
                _ => format!("// {t}\n{}", parts.join("\n")),
            };
            match self.damage {
                None => text.into_bytes(),
                Some(Damage::Empty) => Vec::new(),
                Some(Damage::Latin1 { nul }) => {
                    let end: &[u8] = if nul { b"\0\n" } else { b"\n" };
                    [b"// caf\xe9", end, text.as_bytes()].concat()
                }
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
            calls: Option<usize>,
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
        /// Turn it into a symlink.
        Symlink {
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
        /// Rename the first function, `<tag>_f0`, and its callers in the file.
        RenameFn {
            f: usize,
        },
        /// Import `left-pad`.
        Import {
            f: usize,
        },
    }

    const MAX_FILES: usize = 7;

    fn op() -> impl Strategy<Value = Op> {
        let f = || 0..MAX_FILES;
        prop_oneof![
            8 => (f(), 0usize..4, 0usize..2, 1u8..4)
                .prop_map(|(f, e, slot, v)| Op::Edit { f, e, slot, v }),
            3 => (f(), 10u8..12, 0u8..2, 0usize..6)
                .prop_map(|(f, id, v, at)| Op::AddEntity { f, id, v, at, calls: None }),
            2 => (f(), 0usize..5).prop_map(|(f, e)| Op::DeleteEntity { f, e }),
            5 => (0usize..3, 0usize..2, 0usize..3, 0u8..2, prop::bool::weighted(0.4))
                .prop_map(|(dir, name, ext, v, exec)| Op::AddFile { dir, name, ext, v, exec }),
            1 => f().prop_map(|f| Op::Chmod { f }),
            1 => f().prop_map(|f| Op::Symlink { f }),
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
            Op::AddEntity {
                f,
                id,
                v,
                at,
                calls,
            } => edit(tree, f, &|file| {
                if file.entities.iter().all(|e| e.id != id) {
                    let values = [v, v];
                    let at = at.min(file.entities.len());
                    file.entities.insert(at, Entity { id, values, calls });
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
            Op::Symlink { f } => edit(tree, f, &|file| file.link = true),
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
            Op::Import { f } => edit(tree, f, &|file| file.imports = true),
            Op::Damage { f, damage } => edit(tree, f, &|file| file.damage = Some(damage)),
            Op::RenameFn { f } => edit(tree, f, &|file| file.renamed = file.ext != "json"),
        }
    }

    #[derive(Clone, Debug)]
    struct Case {
        base: Tree,
        /// `main` (merged into) and `feature`.
        sides: [Tree; 2],
        /// `merge.directoryRenames`.
        mode: &'static str,
        /// `merge.conflictStyle`.
        style: &'static str,
        /// The `Yonk-Refactor:` lines of each side's commit.
        trailers: [Vec<String>; 2],
    }

    /// The trailer for [`Op::RenameFn`] on the base's file `path`.
    fn rename_trailer(path: &str, tag: &str, to: &str) -> String {
        refactor::trailer::format(&refactor::Op::Rename {
            file: path.to_string(),
            symbol: format!("{tag}_f0"),
            to: format!("{tag}_{to}0"),
            via: Vec::new(),
        })
    }

    /// The root `package.json`, with and without `left-pad`.
    const PACKAGE: &str = "package.json";
    const WITH_PAD: &str = "{\n  \"dependencies\": {\n    \"left-pad\": \"1.0.0\",\n    \
                            \"zod\": \"3.0.0\"\n  }\n}\n";
    const WITHOUT_PAD: &str = "{\n  \"dependencies\": {\n    \"zod\": \"3.0.0\"\n  }\n}\n";

    /// A file, and one that needs a directory at the same path.
    const CLASH: &str = "clash.ts";
    const CLASH_LEAF: &str = "clash.ts/leaf.ts";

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
        // Both sides first edit the first function of `f` differently, and
        // each appends a function that calls it to the file `next` after `f`.
        let link = (0..4usize, 1..4usize);
        // The base, ours and theirs each have a file, a directory at the same
        // path, or neither: (which, value).
        let clash = prop::array::uniform3((0usize..3, 0u8..3));
        // One side first turns `f` into a symlink, the other changes its mode:
        // (f, whether ours has the symlink).
        let types = (0..4usize, any::<bool>());
        // One side first renames the first function of `f` with a trailer, the
        // other adds a caller of it or edits it:
        // (f, whether ours renames, whether the other adds a caller).
        let refactor = (0..4usize, any::<bool>(), any::<bool>());
        // One side first imports `left-pad` in `f`; the other removes it from
        // `package.json` and edits another function of `f`: (f, whether ours
        // imports it).
        let npm = (0..4usize, any::<bool>());
        // `f` is empty in the base. One side first renames it, the other
        // deletes or fills it: (f, whether ours renames, whether the other
        // deletes).
        let empty = (0..4usize, any::<bool>(), any::<bool>());
        (
            prop::collection::vec(file, 4..=MAX_FILES),
            prop::option::weighted(0.15, meet),
            prop::option::weighted(0.4, link),
            prop::collection::vec(op(), 3..14),
            prop::collection::vec(op(), 3..14),
            prop::sample::select(&["conflict", "true", "false"][..]),
            prop::option::weighted(0.15, clash),
            prop::option::weighted(0.1, types),
            prop::option::weighted(0.2, npm),
            prop::option::weighted(0.2, refactor),
            prop::option::weighted(0.15, empty),
        )
            .prop_map(
                |(
                    mut files,
                    meet,
                    link,
                    mut ours,
                    mut theirs,
                    mode,
                    clash,
                    types,
                    npm,
                    refactor,
                    empty,
                )| {
                    if let Some((f, _)) = npm {
                        files[f].1 = 0;
                    }
                    let mut trailers: [Vec<String>; 2] = Default::default();
                    if let Some((f, ours_renames, caller)) = refactor {
                        let other = if caller {
                            Op::AddEntity {
                                f,
                                id: 30,
                                v: 1,
                                at: usize::MAX,
                                calls: Some(f),
                            }
                        } else {
                            Op::Edit {
                                f,
                                e: 0,
                                slot: 1,
                                v: 5,
                            }
                        };
                        let mut ops = [Op::RenameFn { f }, other];
                        if !ours_renames {
                            ops.reverse();
                        }
                        let [o, t] = ops;
                        ours.insert(0, o);
                        theirs.insert(0, t);
                        let (dir, ext) = (files[f].0, EXTS[files[f].1]);
                        if ext != "json" {
                            let path = format!("{}/{}.{ext}", DIRS[dir], tag(f));
                            let line = rename_trailer(&path, &tag(f), "g");
                            trailers[usize::from(!ours_renames)].push(line);
                        }
                    }
                    if let Some((f, next)) = link {
                        for (n, ops) in (1..).zip([&mut ours, &mut theirs]) {
                            let edit = Op::Edit {
                                f,
                                e: 0,
                                slot: 0,
                                v: n,
                            };
                            let user = Op::AddEntity {
                                f: (f + next) % 4,
                                id: 20 + n,
                                v: n,
                                at: usize::MAX,
                                calls: Some(f),
                            };
                            ops.splice(0..0, [edit, user]);
                        }
                    }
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
                    if let Some((f, ours_links)) = types {
                        let mut ops = [Op::Symlink { f }, Op::Chmod { f }];
                        if !ours_links {
                            ops.reverse();
                        }
                        let [o, t] = ops;
                        ours.insert(0, o);
                        theirs.insert(0, t);
                    }
                    if let Some((f, ours_imports)) = npm {
                        let edit = Op::Edit {
                            f,
                            e: 1,
                            slot: 0,
                            v: 1,
                        };
                        let mut ops = [Op::Import { f }, edit];
                        if !ours_imports {
                            ops.reverse();
                        }
                        let [o, t] = ops;
                        ours.insert(0, o);
                        theirs.insert(0, t);
                    }
                    if let Some((f, ours_renames, deletes)) = empty {
                        files[f].3 = Some(Damage::Empty);
                        let rename = Op::RenameFile {
                            f,
                            dir: 3,
                            name: None,
                        };
                        let other = if deletes {
                            Op::DeleteFile { f }
                        } else {
                            let damage = Damage::Garbage(0, 0);
                            Op::Damage { f, damage }
                        };
                        let mut ops = [rename, other];
                        if !ours_renames {
                            ops.reverse();
                        }
                        let [o, t] = ops;
                        ours.insert(0, o);
                        theirs.insert(0, t);
                    }
                    let mut base = Tree::new();
                    for (n, (dir, ext, len, damage, exec)) in files.into_iter().enumerate() {
                        let mut file = File::new(tag(n), ext, len, 0);
                        file.damage = damage;
                        file.exec = exec;
                        base.insert(format!("{}/{}.{}", DIRS[dir], tag(n), EXTS[ext]), file);
                    }
                    let mut sides = [ours, theirs].map(|ops| {
                        let mut tree = base.clone();
                        ops.iter().for_each(|op| apply(&mut tree, op));
                        tree
                    });
                    // At the top level, which no directory rename touches, and
                    // with a tag each, so that git sees no rename between them.
                    let [ours, theirs] = &mut sides;
                    for (tree, (which, v)) in [&mut base, ours, theirs]
                        .into_iter()
                        .zip(clash.into_iter().flatten())
                    {
                        let (path, tag) = match which {
                            0 => continue,
                            1 => (CLASH, "clash"),
                            _ => (CLASH_LEAF, "leaf"),
                        };
                        tree.insert(path.to_string(), File::new(tag.to_string(), 0, 3, v));
                    }
                    if let Some((_, ours_imports)) = npm {
                        let [ours, theirs] = &mut sides;
                        for (tree, with) in [
                            (&mut base, true),
                            (ours, ours_imports),
                            (theirs, !ours_imports),
                        ] {
                            let text = if with { WITH_PAD } else { WITHOUT_PAD };
                            tree.insert(PACKAGE.to_string(), File::raw(PACKAGE, text));
                        }
                    }
                    let mut case = Case {
                        base,
                        sides,
                        mode,
                        style: "merge",
                        trailers,
                    };
                    case.unlink_collisions();
                    if case.moves_back() {
                        case.mode = "false";
                    }
                    case
                },
            )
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

        /// Undo a symlink made of a file the other side renamed, when the side
        /// with the symlink has another file that may end up at the new path.
        /// The preview says `rename` conflict, as for any two files at one
        /// path; git takes the renamed file for an added one and can merge the
        /// two cleanly, whatever their contents.
        fn unlink_collisions(&mut self) {
            let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
            for s in 0..2 {
                let (linking, other) = (&self.sides[s], &self.sides[1 - s]);
                let met = |path: &String, file: &File| {
                    let home = self.base.get(path).is_some_and(|b| b.tag == file.tag);
                    let to = path_of(other, &file.tag).filter(|to| *to != path);
                    let taken = |to: &String| {
                        let mut files = linking.iter();
                        files.any(|(p, f)| f.tag != file.tag && name(p) == name(to))
                    };
                    file.link && home && to.is_some_and(taken)
                };
                let paths: Vec<String> = linking
                    .iter()
                    .filter(|(path, file)| met(path, file))
                    .map(|(path, _)| path.clone())
                    .collect();
                for path in paths {
                    if let Some(file) = self.sides[s].get_mut(&path) {
                        file.link = false;
                    }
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

    /// A commit's files: path, mode and contents.
    type Files = Vec<(String, &'static str, Vec<u8>)>;

    /// The case's repository, see [`repository`].
    fn build(case: &Case) -> TempDir {
        let files = |tree: &Tree| -> Files {
            let file = |(p, f): (&String, &File)| (p.clone(), f.mode(), f.render());
            tree.iter().map(file).collect()
        };
        let [ours, theirs] = &case.sides;
        repository(
            case.mode,
            case.style,
            [&case.base, ours, theirs].map(files),
            &case.trailers,
        )
    }

    /// A repository with three commits (`base`, and `main` and `feature` on
    /// top of it), `main` checked out, the driver installed and one untracked
    /// file. The commits come from one `git fast-import`, much faster than add
    /// and commit.
    fn repository(
        mode: &str,
        style: &str,
        trees: [Files; 3],
        trailers: &[Vec<String>; 2],
    ) -> TempDir {
        let tmp = TempDir::new();
        let dir = &tmp.0;
        git_ok(dir, &["init", "-q", "-b", "main", "--template="], b"");
        let exe = std::env::current_exe().unwrap();
        let config = format!(
            "[user]\n\tname = T\n\temail = t@example.com\n\
             [core]\n\tautocrlf = false\n\
             [merge]\n\tdirectoryRenames = {}\n\tconflictStyle = {}\n\
             [merge \"yonk\"]\n\tname = Yonk\n\tdriver = \"YONK_SHIM_L=%L YONK_SHIM_O=%O \
             YONK_SHIM_A=%A YONK_SHIM_B=%B YONK_SHIM_P=%P '{}' --exact \
             preview::property::driver_shim --nocapture\"\n",
            mode,
            style,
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
        let commits = [
            ("base", "", &[][..]),
            ("main", "from refs/heads/base\n", &trailers[0][..]),
            ("feature", "from refs/heads/base\n", &trailers[1][..]),
        ];
        for ((name, from, trailers), tree) in commits.into_iter().zip(trees) {
            let mut message = name.to_string();
            if !trailers.is_empty() {
                message = format!("{name}\n\n{}\n", trailers.join("\n"));
            }
            let head = format!(
                "commit refs/heads/{name}\ncommitter T <t@example.com> 1700000000 +0000\n\
                 data {}\n{message}\n{from}deleteall\n",
                message.len()
            );
            stream.extend_from_slice(head.as_bytes());
            for (path, mode, bytes) in tree {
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

    /// The bytes of the file at `path`, for a symlink its target.
    fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
        if path.symlink_metadata()?.is_symlink() {
            let target = std::fs::read_link(path)?;
            return Ok(target.into_os_string().into_encoded_bytes());
        }
        std::fs::read(path)
    }

    /// Every file below `dir`, `.git` included.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let (mut files, mut dirs) = (BTreeMap::new(), vec![dir.to_path_buf()]);
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                // Not `path.is_dir()`, which follows a symlink.
                if entry.file_type().unwrap().is_dir() {
                    // Also notice an added or removed empty directory.
                    files.insert(path.clone(), Vec::new());
                    dirs.push(path);
                } else {
                    let bytes = read_file(&path).unwrap();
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

    /// The path of a file git moved out of the way of a directory, or of a
    /// symlink on the other side: `x` for `x~HEAD` and `x~feature`, which may have a number (`x~HEAD_0`).
    fn before_moved_aside(path: &str) -> Option<&str> {
        let bare = match path.rsplit_once('_') {
            Some((bare, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => bare,
            _ => path,
        };
        bare.strip_suffix("~HEAD")
            .or_else(|| bare.strip_suffix("~feature"))
    }

    /// What git prints when a renamed file's own merge conflicts and another
    /// file is at its new path. It forgets that conflict when the two then merge
    /// (the markers are in the file), and can exit 0: the preview doesn't.
    const NESTED: &str = "CONFLICT (rename involved in collision)";

    /// The report's conflicted paths are git's. Only three shapes may differ,
    /// where the index can't hold what the report says, or doesn't ([`NESTED`]).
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
            let nested = f.strategy == "rename" && stdout.contains(NESTED);
            prop_assert!(
                f.strategy == "location" && printed || nested,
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
        match f.strategy {
            // The same change on both sides, a deletion included, or edited
            // on one side and only renamed on the other.
            "trivial" => {
                let (mut b, o, t) = (bytes(b), bytes(o), bytes(t));
                if b.is_none() && o.is_some() && t.is_some() {
                    // Both add it: git merges them on an empty base, so an
                    // empty file and another one give the other one.
                    b = Some(Vec::new());
                }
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
            _ => {
                let raw = [b, o, t].map(|f| bytes(f).unwrap_or_default());
                Some(driver_merge(
                    dir,
                    &f.path,
                    raw.each_ref().map(Vec::as_slice),
                ))
            }
        }
    }

    /// The driver's clean merge of `raw` (base, ours, theirs) at `path`.
    fn driver_merge(dir: &Path, path: &str, raw: [&[u8]; 3]) -> Vec<u8> {
        let [b, o, t] = raw.map(std::str::from_utf8);
        if let (Ok(b), Ok(o), Ok(t)) = (b, o, t) {
            let replay = Replay::read(dir, "base", "main", "feature");
            let p = replay.as_ref().and_then(|r| r.prepare(path, b, o, t));
            let [b, o, t] = p
                .as_ref()
                .map_or([b, o, t], |p| [&p.base, &p.ours, &p.theirs]);
            let (r, _) = merge_driver(dir, "main", Path::new(path), b, o, t, &merge_options());
            return match r.outcome {
                MergeOutcome::Clean(text) => text.into_bytes(),
                MergeOutcome::Conflict { .. } => panic!("{path} conflicts"),
            };
        }
        let m = merge_bytes(raw, &merge_options()).expect("no NUL byte");
        assert_eq!(m.conflicts, 0, "{path} conflicts");
        m.text.chars().map(|c| u8::try_from(c).unwrap()).collect()
    }

    /// What two files the report calls clean at one path must contain: each
    /// renamed one merged at its old path, then the two without a base.
    fn pair_content(case: &Case, dir: &Path, pair: [&FileOutcome; 2]) -> Option<Vec<u8>> {
        let old = |f: &FileOutcome| f.renamed_from.clone().unwrap_or_else(|| f.path.clone());
        let mut sides: [Option<Vec<u8>>; 2] = [None, None];
        let is_base = |f: &&FileOutcome| case.base.contains_key(&old(f));
        for f in pair.into_iter().filter(is_base) {
            let from = old(f);
            let base = &case.base[&from];
            let at = case.sides.each_ref().map(|tree| path_of(tree, &base.tag));
            // The side that renamed it.
            let s = at.iter().position(|p| p.is_some_and(|p| *p != from))?;
            let [o, t] = [0, 1].map(|s| at[s].map(|p| case.sides[s][p].render()));
            let (b, o, t) = (base.render(), o?, t?);
            sides[s] = Some(match () {
                () if o == t || t == b => o,
                () if o == b => t,
                () => driver_merge(dir, &from, [&b, &o, &t]),
            });
        }
        for f in pair.into_iter().filter(|f| !is_base(f)) {
            let from = old(f);
            let s = (0..2).find(|&s| sides[s].is_none() && case.sides[s].contains_key(&from))?;
            sides[s] = Some(case.sides[s][&from].render());
        }
        let [o, t] = sides;
        let (o, t) = (o?, t?);
        if o == t {
            return Some(o);
        }
        Some(driver_merge(dir, &pair[0].path, [b"", &o, &t]))
    }

    /// The names and counters of what [`predicts_git_merge`] must reach.
    const REACH: [&str; 23] = [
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
        "clean merge of non-UTF-8 text",
        "kept for a cross-file link",
        "file against directory",
        "distinct types",
        "npm dependency break",
        "replayed a refactor",
        "clean merge of two different files at one path",
        "empty file renamed and deleted",
    ];

    /// The least count of each in [`GIT_CASES`] cases: half of what the fixed
    /// seed gives.
    const LEAST: [u32; REACH.len()] = [
        40, 26, 65, 57, 52, 14, 5, 4, 89, 27, 20, 9, 6, 98, 6, 5, 5, 3, 23, 14, 6, 1, 6,
    ];

    /// The same for [`never_panics_on_garbage`], in 256 cases.
    const LEAST_GARBAGE: [u32; 5] = [18, 29, 23, 22, 18];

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
        let conflicts_on = |p: &str| {
            let mut files = report.files.iter();
            files.any(|f| f.outcome == "conflict" && f.path == p)
        };
        let mut git: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (path, stages) in unmerged(dir) {
            let path = match before_moved_aside(&path).filter(|p| conflicts_on(p)) {
                Some(p) => p.to_string(),
                None => path,
            };
            git.entry(path).or_default().extend(stages);
        }
        // `x` and `x~HEAD` came one after the other.
        git.values_mut().for_each(|stages| stages.sort_unstable());
        let forgotten = !report.clean && stdout.contains(NESTED);
        prop_assert!(
            report.clean == merge.status.success() || forgotten,
            "git: {git:?}\n{context}"
        );
        if let Err(e) = same_conflicts(&report, &git, &stdout) {
            return Err(TestCaseError::fail(format!("{e}\ngit: {git:?}\n{context}")));
        }
        for f in report.files.iter().filter(|f| f.outcome == "clean") {
            let pair: Vec<&FileOutcome> =
                report.files.iter().filter(|g| g.path == f.path).collect();
            let want = match pair[..] {
                [a, b] => pair_content(case, dir, [a, b]),
                _ => clean_content(case, dir, f),
            };
            let got = read_file(&dir.join(&f.path)).ok();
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
            any(&|f| {
                let [ours, theirs] = &case.sides;
                let latin1 = |tree| {
                    let file = case.find(tree, f).map(File::render);
                    file.is_some_and(|v| std::str::from_utf8(&v).is_err())
                };
                is(f, "clean", &["line"]) && [&case.base, ours, theirs].into_iter().any(latin1)
            }),
            stderr.contains(": kept git's conflict: its new code uses"),
            stdout.contains("CONFLICT (file/directory)"),
            stdout.contains("CONFLICT (distinct types)"),
            stderr.contains("the import is left in conflict"),
            stderr.contains("replayed recorded refactor"),
            report
                .files
                .windows(2)
                .any(|w| w[0].path == w[1].path && w.iter().all(|f| is(f, "clean", &content))),
            case.base.iter().any(|(path, file)| {
                let at = case.sides.each_ref().map(|t| path_of(t, &file.tag));
                file.render().is_empty()
                    && matches!(at, [Some(to), None] | [None, Some(to)] if to != path)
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
        /// A symlink, and one to another target.
        const LINK: u8 = 101;
        const LINK2: u8 = 102;
        /// An empty file, and an executable one.
        const EMPTY: u8 = 103;
        const EMPTY_EXEC: u8 = 104;
        /// Added to a value: the same edit under a Latin-1 first line.
        const LATIN1: u8 = 50;
        /// The same with a NUL byte in that line.
        const NUL: u8 = 70;
        let tree = |files: Files| -> Tree {
            let file = |&(path, tag, v): &(&str, &str, u8)| {
                let mut file = File::new(tag.to_string(), 0, 3, 0);
                match v {
                    GARBAGE => file.damage = Some(Damage::Garbage(NOT_UTF8, 0)),
                    EXEC => file.exec = true,
                    LINK | LINK2 => {
                        file.link = true;
                        file.entities[0].values[0] = v - LINK;
                    }
                    EMPTY | EMPTY_EXEC => {
                        file.damage = Some(Damage::Empty);
                        file.exec = v == EMPTY_EXEC;
                    }
                    LATIN1.. => {
                        let nul = v >= NUL;
                        file.damage = Some(Damage::Latin1 { nul });
                        let v = v - if nul { NUL } else { LATIN1 };
                        file.entities[usize::from(v > 1)].values[0] = v;
                    }
                    _ => file.entities[usize::from(v > 1)].values[0] = v,
                }
                (path.to_string(), file)
            };
            files.iter().map(file).collect()
        };
        // (name, merge.directoryRenames, base, ours, theirs, want)
        type Want = &'static [(&'static str, &'static str, bool)];
        let cases: [(&str, &str, Files, Files, Files, Want); 48] = [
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
            (
                "edits of two functions in a Latin-1 file merge",
                "conflict",
                &[("src/base0.ts", "base0", LATIN1)],
                &[("src/base0.ts", "base0", LATIN1 + 1)],
                &[("src/base0.ts", "base0", LATIN1 + 2)],
                &[("src/base0.ts", "", true)],
            ),
            (
                "a NUL byte makes the same edits a conflict",
                "conflict",
                &[("src/base0.ts", "base0", LATIN1)],
                &[("src/base0.ts", "base0", NUL + 1)],
                &[("src/base0.ts", "base0", LATIN1 + 2)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "a file added where the other side adds a directory",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", 0), ("x", "file", 0)],
                &[("src/base0.ts", "base0", 0), ("x/y.ts", "leaf", 0)],
                &[("x", "", false)],
            ),
            (
                "an untouched file the other side replaces with a directory is not in the way",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("x", "file", 0)],
                &[("src/base0.ts", "base0", 1), ("x", "file", 0)],
                &[("src/base0.ts", "base0", 0), ("x/y.ts", "leaf", 0)],
                &[],
            ),
            (
                "ours turns a file into a symlink, theirs makes it executable",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "base0", EXEC)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "ours makes a file executable, theirs turns it into a symlink",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", EXEC)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "a symlink on our side, an edit on theirs",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "base0", 1)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "an edit on our side, a symlink on theirs",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", 1)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "a symlink on our side, a rename on theirs",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/one.ts", "base0", 0)],
                &[("src/one.ts", "src/base0.ts", false)],
            ),
            (
                "a rename on our side, a symlink on theirs",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/one.ts", "base0", 0)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/one.ts", "src/base0.ts", false)],
            ),
            (
                "both sides make the same symlink",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "", true)],
            ),
            (
                "both sides make a symlink, to different targets",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "base0", LINK2)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "both sides change the target of a symlink",
                "conflict",
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "base0", LINK2)],
                &[("src/base0.ts", "other", LINK)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "a symlink and a file added at one path",
                "conflict",
                &[],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "a file and a symlink added at one path",
                "conflict",
                &[],
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "both sides turn a symlink into a file, with different contents",
                "conflict",
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "base0", 1)],
                &[("src/base0.ts", "base0", 2)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "both sides turn a symlink into one file, modes apart",
                "conflict",
                &[("src/base0.ts", "base0", LINK)],
                &[("src/base0.ts", "base0", 0)],
                &[("src/base0.ts", "base0", EXEC)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "two different files renamed to one path merge",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/one.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "base1", 0)],
                &[
                    ("src/one.ts", "src/base0.ts", true),
                    ("src/one.ts", "src/base1.ts", true),
                ],
            ),
            (
                "the same when theirs also edits the file ours renames",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/one.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "base0", 2), ("src/one.ts", "base1", 0)],
                &[
                    ("src/one.ts", "src/base0.ts", true),
                    ("src/one.ts", "src/base1.ts", true),
                ],
            ),
            (
                "the same when both sides edit it, in different functions",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/one.ts", "base0", 1), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "base0", 2), ("src/one.ts", "base1", 0)],
                &[
                    ("src/one.ts", "src/base0.ts", true),
                    ("src/one.ts", "src/base1.ts", true),
                ],
            ),
            (
                "both sides edit one function of it",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/one.ts", "base0", 2), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "base0", 3), ("src/one.ts", "base1", 0)],
                &[
                    ("src/one.ts", "src/base0.ts", false),
                    ("src/one.ts", "src/base1.ts", false),
                ],
            ),
            (
                "a renamed file and an added one with other versions of its functions",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/one.ts", "base0", 1)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "base0", 2)],
                &[
                    ("src/one.ts", "", false),
                    ("src/one.ts", "src/base0.ts", false),
                ],
            ),
            (
                "one of two files renamed to one path is deleted on the other side",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/one.ts", "base0", 0)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "base1", 0)],
                &[
                    ("src/one.ts", "src/base0.ts", false),
                    ("src/one.ts", "src/base1.ts", false),
                ],
            ),
            (
                "two different files renamed to one path, modes apart",
                "conflict",
                &[("src/base0.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/one.ts", "base0", 0), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "base0", 0), ("src/one.ts", "base1", EXEC)],
                &[
                    ("src/one.ts", "src/base0.ts", false),
                    ("src/one.ts", "src/base1.ts", false),
                ],
            ),
            (
                "a renamed file and a different added one merge",
                "conflict",
                &[("src/base0.ts", "base0", 0)],
                &[("src/one.ts", "base0", 1)],
                &[("src/base0.ts", "base0", 2), ("src/one.ts", "new", 0)],
                &[
                    ("src/one.ts", "", true),
                    ("src/one.ts", "src/base0.ts", true),
                ],
            ),
            (
                "two different files meet through a directory rename",
                "true",
                &[
                    ("pkg/base1.ts", "base1", 0),
                    ("pkg/base2.ts", "base2", 0),
                    ("src/base0.ts", "base0", 0),
                ],
                &[
                    ("pkg/base2.ts", "base2", 0),
                    ("src/base0.ts", "base0", 0),
                    ("src/one.ts", "base1", 0),
                ],
                &[
                    ("lib/base0.ts", "base0", 0),
                    ("lib/one.ts", "base2", 0),
                    ("pkg/base1.ts", "base1", 0),
                ],
                &[
                    ("lib/one.ts", "pkg/base1.ts", true),
                    ("lib/one.ts", "pkg/base2.ts", true),
                ],
            ),
            (
                "the same is a location conflict by default",
                "conflict",
                &[
                    ("pkg/base1.ts", "base1", 0),
                    ("pkg/base2.ts", "base2", 0),
                    ("src/base0.ts", "base0", 0),
                ],
                &[
                    ("pkg/base2.ts", "base2", 0),
                    ("src/base0.ts", "base0", 0),
                    ("src/one.ts", "base1", 0),
                ],
                &[
                    ("lib/base0.ts", "base0", 0),
                    ("lib/one.ts", "base2", 0),
                    ("pkg/base1.ts", "base1", 0),
                ],
                &[
                    ("lib/one.ts", "pkg/base1.ts", false),
                    ("lib/one.ts", "pkg/base2.ts", false),
                ],
            ),
            (
                "an empty file ours renames and theirs deletes is clean",
                "conflict",
                &[
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/one.ts", "base0", EMPTY), ("src/base1.ts", "base1", 0)],
                &[("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "", true)],
            ),
            (
                "an empty file theirs renames and ours deletes is clean",
                "conflict",
                &[
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/base1.ts", "base1", 0)],
                &[("src/one.ts", "base0", EMPTY), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "", true)],
            ),
            (
                "an empty file ours renames and theirs fills",
                "conflict",
                &[
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/one.ts", "base0", EMPTY), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "base0", 1), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "an empty file theirs renames and ours fills",
                "conflict",
                &[
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/base0.ts", "base0", 1), ("src/base1.ts", "base1", 0)],
                &[("src/one.ts", "base0", EMPTY), ("src/base1.ts", "base1", 0)],
                &[("src/base0.ts", "", false)],
            ),
            (
                "an empty file ours renames and theirs makes executable",
                "conflict",
                &[
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/one.ts", "base0", EMPTY), ("src/base1.ts", "base1", 0)],
                &[
                    ("src/base0.ts", "base0", EMPTY_EXEC),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/base0.ts", "", false)],
            ),
            (
                "an empty file renamed apart is clean",
                "conflict",
                &[
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/one.ts", "base0", EMPTY), ("src/base1.ts", "base1", 0)],
                &[("src/base1.ts", "base1", 0), ("src/two.ts", "base0", EMPTY)],
                &[("src/base0.ts", "", true)],
            ),
            (
                "an empty file renamed onto an added one is clean",
                "conflict",
                &[
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/one.ts", "base0", EMPTY), ("src/base1.ts", "base1", 0)],
                &[
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                    ("src/one.ts", "new", 0),
                ],
                &[("src/one.ts", "", true)],
            ),
            (
                "a moved empty file renames no directory",
                "conflict",
                &[
                    ("pkg/base1.ts", "base1", 0),
                    ("src/base0.ts", "base0", EMPTY),
                ],
                &[
                    ("lib/base0.ts", "base0", EMPTY),
                    ("pkg/base1.ts", "base1", 0),
                ],
                &[
                    ("pkg/base1.ts", "base1", 0),
                    ("src/base0.ts", "base0", EMPTY),
                    ("src/one.ts", "new", 0),
                ],
                &[],
            ),
            (
                "an empty file moved into a renamed directory is a new file there",
                "conflict",
                &[
                    ("pkg/base0.ts", "base0", EMPTY),
                    ("src/base1.ts", "base1", 0),
                ],
                &[("src/base1.ts", "base1", 0), ("src/one.ts", "base0", EMPTY)],
                &[
                    ("lib/base1.ts", "base1", 0),
                    ("pkg/base0.ts", "base0", EMPTY),
                ],
                &[("lib/one.ts", "src/one.ts", false)],
            ),
        ];
        for (name, mode, base, ours, theirs, want) in cases {
            let sides = [tree(ours), tree(theirs)];
            let base = tree(base);
            let case = Case {
                base,
                sides,
                mode,
                style: "merge",
                trailers: Default::default(),
            };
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

    /// Two files at one path leave a conflict that a file merged later uses:
    /// git runs the driver on the two, and the later file is linked to it.
    #[test]
    fn links_to_two_files_at_one_path() {
        let file = |n, change: &dyn Fn(&mut File)| {
            let mut file = File::new(tag(n), 0, 3, 0);
            change(&mut file);
            file
        };
        let caller = |id| {
            file(2, &|f| {
                f.entities.push(Entity {
                    id,
                    values: [id, id],
                    calls: Some(1),
                });
            })
        };
        let tree = |files: [(&str, File); 2]| Tree::from(files.map(|(p, f)| (p.to_string(), f)));
        let renamed = file(1, &|f| f.entities[0].values[0] = 1);
        // Too short to be a rename: git sees a deleted and an added file.
        let added = file(1, &|f| {
            f.entities[0].values[0] = 2;
            f.damage = Some(Damage::Cut(33));
        });
        let base = tree([
            ("src/base1.ts", file(1, &|_| ())),
            ("src/base2.ts", file(2, &|_| ())),
        ]);
        let mut sides = [
            tree([("src/one.ts", renamed), ("src/base2.ts", caller(21))]),
            tree([("src/one.ts", added), ("src/base2.ts", caller(22))]),
        ];
        for name in ["ours renames", "theirs renames"] {
            let case = Case {
                base: base.clone(),
                sides: sides.clone(),
                mode: "false",
                style: "merge",
                trailers: Default::default(),
            };
            let report =
                check(&case, &Default::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let f = report.files.iter().find(|f| f.path == "src/base2.ts");
            let f = f.unwrap_or_else(|| panic!("{name}: {report:#?}"));
            assert_eq!((f.outcome, f.strategy), ("conflict", "line"), "{name}");
            sides.reverse();
        }
    }

    /// A base file as [`File::new`] makes it, with these first values set:
    /// (function, value).
    fn edited(n: usize, values: &[(usize, u8)]) -> File {
        let mut file = File::new(tag(n), 0, 3, 0);
        for &(e, v) in values {
            file.entities[e].values[0] = v;
        }
        file
    }

    /// `src/base2.ts` with a new function that calls `base1_f0`.
    fn calls_base1(id: u8) -> File {
        let mut file = edited(2, &[]);
        file.entities.push(Entity {
            id,
            values: [id, id],
            calls: Some(1),
        });
        file
    }

    /// A case from the files next to `src/base2.ts`, which calls `base1_f0`
    /// from a different new function on each side.
    fn meeting(base: &[(&str, File)], sides: [&[(&str, File)]; 2], style: &'static str) -> Case {
        let tree = |files: &[(&str, File)], caller: File| -> Tree {
            let files = files.iter().map(|(p, f)| (p.to_string(), f.clone()));
            files.chain([("src/base2.ts".into(), caller)]).collect()
        };
        Case {
            base: tree(base, edited(2, &[])),
            sides: [
                tree(sides[0], calls_base1(21)),
                tree(sides[1], calls_base1(22)),
            ],
            mode: "false",
            style,
            trailers: Default::default(),
        }
    }

    fn base2(report: &Report) -> (&'static str, &'static str) {
        let f = report.files.iter().find(|f| f.path == "src/base2.ts");
        let f = f.unwrap_or_else(|| panic!("{report:#?}"));
        (f.outcome, f.strategy)
    }

    /// As [`links_to_two_files_at_one_path`], when the other side also edited
    /// the renamed file: git merges that one first, at its old path, and the
    /// result meets the other file (bead yonk-eykqp).
    #[test]
    fn links_to_a_merged_file_at_a_shared_path() {
        const OLD: &str = "src/base1.ts";
        const ONE: &str = "src/one.ts";
        const TWO: &str = "src/two.ts";
        let one = |values: &[(usize, u8)]| edited(1, values);
        let base = [(OLD, one(&[]))];
        // (name, style, ours, theirs)
        type Row<'a> = (
            &'a str,
            &'static str,
            Vec<(&'a str, File)>,
            Vec<(&'a str, File)>,
        );
        let mut rows: Vec<Row> = vec![
            (
                "only renamed on one side",
                "merge",
                vec![(ONE, one(&[]))],
                vec![(OLD, one(&[(0, 1)])), (ONE, one(&[(0, 2)]))],
            ),
            (
                "a clean first merge",
                "merge",
                vec![(ONE, one(&[(2, 1)]))],
                vec![(OLD, one(&[(0, 1)])), (ONE, one(&[(0, 2), (2, 1)]))],
            ),
            (
                "a clean first merge, renamed apart",
                "merge",
                vec![(ONE, one(&[(2, 1)]))],
                vec![(TWO, one(&[(0, 1)])), (ONE, one(&[(0, 2), (2, 1)]))],
            ),
        ];
        for style in ["merge", "diff3", "zdiff3"] {
            rows.push((
                "a conflicted first merge",
                style,
                vec![(ONE, one(&[(1, 1)]))],
                vec![(OLD, one(&[(0, 1), (1, 2)])), (ONE, one(&[]))],
            ));
        }
        for (name, style, ours, theirs) in &rows {
            let mut sides = [&ours[..], &theirs[..]];
            for way in ["ours renames", "theirs renames"] {
                let case = meeting(&base, sides, style);
                let name = format!("{name}, {style}, {way}");
                let report =
                    check(&case, &Default::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
                // Under zdiff3 the driver finds no name in the blocks of a
                // file with nested markers, so git links nothing either.
                let want = match *style {
                    "zdiff3" => ("clean", "entity"),
                    _ => ("conflict", "line"),
                };
                assert_eq!(base2(&report), want, "{name}: {report:#?}");
                sides.reverse();
            }
        }
    }

    /// Both sides rename a file to one path, and each edits the file the other
    /// side renamed: two first merges, one of them in conflict, then one of
    /// their results.
    #[test]
    fn two_merged_files_at_a_shared_path() {
        let base = [
            ("src/base0.ts", edited(0, &[])),
            ("src/base1.ts", edited(1, &[])),
        ];
        let ours = [
            ("src/base0.ts", edited(0, &[(0, 1)])),
            ("src/one.ts", edited(1, &[(0, 2)])),
        ];
        let theirs = [
            ("src/one.ts", edited(0, &[(2, 1)])),
            ("src/base1.ts", edited(1, &[(0, 1)])),
        ];
        let mut sides = [&ours[..], &theirs[..]];
        for name in ["one way", "the other way"] {
            let case = meeting(&base, sides, "merge");
            let report =
                check(&case, &Default::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(base2(&report), ("conflict", "line"), "{name}: {report:#?}");
            sides.reverse();
        }
    }

    /// No conflict to link to: the added file is what the first merge gives, or
    /// what the other side's file was before it (git then runs no second
    /// merge). The preview calls the shared path clean for "the result" only;
    /// for the others it is still a conflict, which git doesn't have, so
    /// [`check`] can't compare them.
    #[test]
    fn no_link_when_git_takes_one_of_the_two_files() {
        let base = [("src/base1.ts", edited(1, &[]))];
        for (name, renamed, added) in [
            ("the result", &[(2, 1)][..], &[(0, 1), (2, 1)][..]),
            ("only renamed", &[], &[]),
            ("as committed", &[(2, 1)], &[(2, 1)]),
        ] {
            let ours = [("src/one.ts", edited(1, renamed))];
            let theirs = [
                ("src/base1.ts", edited(1, &[(0, 1)])),
                ("src/one.ts", edited(1, added)),
            ];
            let mut sides = [&ours[..], &theirs[..]];
            for way in ["ours renames", "theirs renames"] {
                let tmp = build(&meeting(&base, sides, "merge"));
                let report = preview(&tmp.0, "feature", "main").unwrap();
                assert_eq!(base2(&report).0, "clean", "{name}, {way}: {report:#?}");
                let mut shared = report.files.iter().filter(|f| f.path == "src/one.ts");
                let clean = shared.all(|f| f.outcome == "clean");
                assert_eq!(clean, name == "the result", "{name}, {way}: {report:#?}");
                let merge = merge_feature(&tmp.0);
                assert!(merge.status.success(), "{name}, {way}: {merge:?}");
                sides.reverse();
            }
        }
    }

    /// A renamed file that is not text, in every version or in the base only,
    /// goes through the first merge too.
    #[test]
    fn first_merge_of_no_text() {
        let one = |nul: Option<bool>, values: &[(usize, u8)]| File {
            damage: nul.map(|nul| Damage::Latin1 { nul }),
            ..edited(1, values)
        };
        for (nul, everywhere) in [(false, true), (true, true), (false, false), (true, false)] {
            let side = everywhere.then_some(nul);
            let base = [("src/base1.ts", one(Some(nul), &[]))];
            for renamed in [&[][..], &[(2, 1)]] {
                let ours = [("src/one.ts", one(side, renamed))];
                let theirs = [
                    ("src/base1.ts", one(side, &[(0, 1)])),
                    ("src/one.ts", one(None, &[(0, 2)])),
                ];
                let mut sides = [&ours[..], &theirs[..]];
                for way in ["ours renames", "theirs renames"] {
                    let name = format!("nul: {nul}, everywhere: {everywhere}, {renamed:?}, {way}");
                    let case = meeting(&base, sides, "merge");
                    check(&case, &Default::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
                    sides.reverse();
                }
            }
        }
    }

    /// As [`first_merge_of_no_text`], when the other side renames the file too,
    /// to a path of its own: git gives each path its own side's version, and
    /// only that one meets the file added there.
    #[test]
    fn first_merge_of_no_text_renamed_apart() {
        let base = File {
            damage: Some(Damage::Latin1 { nul: true }),
            ..edited(1, &[])
        };
        let base = [("src/base1.ts", base)];
        let ours = [
            ("src/two.ts", edited(1, &[])),
            ("src/one.ts", edited(1, &[(2, 1)])),
        ];
        let theirs = [("src/one.ts", edited(1, &[(0, 1)]))];
        let mut sides = [&ours[..], &theirs[..]];
        for way in ["theirs meets", "ours meets"] {
            let case = meeting(&base, sides, "merge");
            let report = check(&case, &Default::default()).unwrap_or_else(|e| panic!("{way}: {e}"));
            if way == "theirs meets" {
                assert_eq!(base2(&report), ("conflict", "line"), "{way}: {report:#?}");
            }
            sides.reverse();
        }
    }

    /// As [`two_merged_files_at_a_shared_path`], with both first merges in
    /// conflict: two files with markers meet, and the driver has named the
    /// entities in them.
    #[test]
    fn two_conflicted_files_at_a_shared_path() {
        let base = [
            ("src/base0.ts", edited(0, &[])),
            ("src/base1.ts", edited(1, &[])),
        ];
        let ours = [
            ("src/base0.ts", edited(0, &[(0, 1)])),
            ("src/one.ts", edited(1, &[(0, 2)])),
        ];
        let theirs = [
            ("src/one.ts", edited(0, &[(0, 2), (2, 1)])),
            ("src/base1.ts", edited(1, &[(0, 1)])),
        ];
        for style in ["merge", "diff3"] {
            let mut sides = [&ours[..], &theirs[..]];
            for way in ["one way", "the other way"] {
                let case = meeting(&base, sides, style);
                check(&case, &Default::default()).unwrap_or_else(|e| panic!("{style}, {way}: {e}"));
                // The index holds what the two first merges gave.
                let tmp = build(&case);
                let dir = &tmp.0;
                merge_feature(dir);
                let mut opts = merge_options();
                opts.line.marker_size += 1;
                opts.line.style = conflict_style(dir);
                for (stage, side) in [(2, 0), (3, 1)] {
                    // The one file this side renamed.
                    let (old, old_file) = base
                        .iter()
                        .find(|(p, _)| !case.sides[side].contains_key(*p))
                        .unwrap();
                    let at_tag = |s: usize| {
                        let tree = &case.sides[s];
                        tree[path_of(tree, &old_file.tag).unwrap()].render()
                    };
                    let versions = [old_file.render(), at_tag(0), at_tag(1)]
                        .map(|v| String::from_utf8(v).unwrap());
                    let mut links = Links::new(["base", "main", "feature"]);
                    let versions = versions.each_ref().map(String::as_str);
                    let (_, mine) = merge_text(dir, "main", old, versions, &opts, &mut links);
                    let blob = format!(":{stage}:src/one.ts");
                    let git = git_ok(dir, &["cat-file", "blob", &blob], b"");
                    let git = String::from_utf8(git).unwrap();
                    assert!(git.contains("<<<<<<<< ours (yonk: "), "{git}");
                    assert_eq!(mine, git, "{style}, {way}, stage {stage}");
                }
                sides.reverse();
            }
        }
    }

    // ---- Refactor replay ------------------------------------------------

    fn merge_feature(dir: &Path) -> Output {
        run_git(dir, &["merge", "--no-commit", "--no-ff", "feature"], b"")
    }

    /// One side renames a function and records it (bead yonk-widh1).
    #[test]
    fn replay_regressions() {
        const PATH: &str = "src/base0.ts";
        let file = |change: &dyn Fn(&mut File)| {
            let mut file = File::new(tag(0), 0, 3, 0);
            change(&mut file);
            file
        };
        let caller = |file: &mut File| {
            file.entities.push(Entity {
                id: 30,
                values: [1, 1],
                calls: Some(0),
            });
        };
        let edited = |file: &mut File| file.entities[0].values[1] = 5;
        let same = file(&|_| ());
        let renamed = file(&|f| f.renamed = true);
        let calls = file(&caller);
        let edits = file(&edited);
        // Renamed to `base0_f9`, the name of an entity with that id.
        let other_name = file(&|f| f.entities[0].id = 9);
        // Defines the new name already, and calls the old one.
        let taken = file(&|f| {
            f.entities[1].id = 9;
            caller(f);
        });
        let calls_renamed = file(&|f| {
            f.renamed = true;
            caller(f);
        });
        let edits_renamed = file(&|f| {
            f.renamed = true;
            edited(f);
        });
        let to_g = || vec![rename_trailer(PATH, "base0", "g")];
        let to_f9 = || {
            vec![refactor::trailer::format(&refactor::Op::Rename {
                file: PATH.to_string(),
                symbol: "base0_f0".to_string(),
                to: "base0_f9".to_string(),
                via: Vec::new(),
            })]
        };
        // (name, ours, theirs, their trailers, the merged file if clean)
        type Row<'a> = (
            &'a str,
            &'a File,
            &'a File,
            [Vec<String>; 2],
            Option<&'a File>,
        );
        let cases: [Row; 8] = [
            (
                "theirs renames, ours adds a caller",
                &calls,
                &renamed,
                [vec![], to_g()],
                Some(&calls_renamed),
            ),
            (
                "ours renames, theirs adds a caller",
                &renamed,
                &calls,
                [to_g(), vec![]],
                Some(&calls_renamed),
            ),
            (
                "theirs renames, ours edits the body",
                &edits,
                &renamed,
                [vec![], to_g()],
                Some(&edits_renamed),
            ),
            (
                "ours renames, theirs edits the body",
                &renamed,
                &edits,
                [to_g(), vec![]],
                Some(&edits_renamed),
            ),
            (
                "both rename it, differently",
                &other_name,
                &renamed,
                [to_f9(), to_g()],
                None,
            ),
            (
                "ours already has the new name, so the replay refuses",
                &taken,
                &other_name,
                [vec![], to_f9()],
                None,
            ),
            (
                "a rename without a trailer, ours adds a caller",
                &calls,
                &renamed,
                Default::default(),
                None,
            ),
            (
                "a trailer for another file",
                &calls,
                &renamed,
                [vec![], vec![rename_trailer("src/x.ts", "base0", "g")]],
                None,
            ),
        ];
        for (name, ours, theirs, trailers, want) in cases {
            let tree = |f: &File| Tree::from([(PATH.to_string(), f.clone())]);
            let case = Case {
                base: tree(&same),
                sides: [tree(ours), tree(theirs)],
                mode: "conflict",
                style: "merge",
                trailers,
            };
            let report =
                check(&case, &Default::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(report.clean, want.is_some(), "{name}: {report:#?}");
            let [f] = &report.files[..] else {
                panic!("{name}: {report:#?}");
            };
            if let Some(want) = want {
                assert_eq!(f.strategy, "entity", "{name}");
                let tmp = build(&case);
                assert!(merge_feature(&tmp.0).status.success(), "{name}");
                let got = String::from_utf8(read_file(&tmp.0.join(PATH)).unwrap()).unwrap();
                assert_eq!(got, String::from_utf8(want.render()).unwrap(), "{name}");
            }
            // Without the driver, git merges the versions as committed.
            let tmp = build(&case);
            std::fs::remove_file(tmp.0.join(".git/info/attributes")).unwrap();
            let clean = merge_feature(&tmp.0).status.success();
            assert_eq!(f.git_would_conflict, !clean, "{name}: {report:#?}");
        }
    }

    /// A repository of plain files; `side` (0 `main`, 1 `feature`) renames `foo`
    /// of `src/lib.ts` to `bar` with a trailer.
    fn renamed_foo(trees: [&[(&str, &str)]; 3], side: usize) -> TempDir {
        let files = |files: &[(&str, &str)]| -> Files {
            let file = |&(path, text): &(&str, &str)| (path.to_string(), "100644", text.into());
            files.iter().map(file).collect()
        };
        let trailer = refactor::trailer::format(&refactor::Op::Rename {
            file: "src/lib.ts".to_string(),
            symbol: "foo".to_string(),
            to: "bar".to_string(),
            via: Vec::new(),
        });
        let mut trailers: [Vec<String>; 2] = Default::default();
        trailers[side].push(trailer);
        repository("conflict", "merge", trees.map(files), &trailers)
    }

    const LIB: &str = "export function foo(x: number) {\n  return x;\n}\n";
    const LIB_BAR: &str = "export function bar(x: number) {\n  return x;\n}\n";

    #[test]
    fn replays_onto_an_importer() {
        let app = "import { foo } from './lib';\n\nexport function a() {\n  return foo(1);\n}\n";
        let more = format!("{app}\nexport function b() {{\n  return foo(2);\n}}\n");
        let theirs = app.replace("foo", "bar");
        let tmp = renamed_foo(
            [
                &[("src/lib.ts", LIB), ("src/app.ts", app)],
                &[("src/lib.ts", LIB), ("src/app.ts", &more)],
                &[("src/lib.ts", LIB_BAR), ("src/app.ts", &theirs)],
            ],
            1,
        );
        let report = preview(&tmp.0, "feature", "main").unwrap();
        assert!(report.clean, "{report:#?}");
        assert_eq!(report.files.len(), 1, "{report:#?}");
        assert!(merge_feature(&tmp.0).status.success());
        let got = std::fs::read_to_string(tmp.0.join("src/app.ts")).unwrap();
        assert_eq!(got, more.replace("foo", "bar"));
    }

    /// One side renames `foo` and may remove `left-pad` from `package.json`;
    /// the other imports it in the same file. The npm check runs on the
    /// replayed versions, as in the driver.
    #[test]
    fn replay_and_npm_check_in_one_merge() {
        let with = "{\n  \"dependencies\": {\n    \"left-pad\": \"1.0.0\"\n  }\n}\n";
        let without = "{\n  \"dependencies\": {}\n}\n";
        let imports = format!(
            "import pad from 'left-pad';\n\n{}",
            LIB.replace("return x", "return pad(x)")
        );
        // (name, package.json of the renaming side, which side renames, clean)
        let cases = [
            ("theirs renames and removes it", without, 1, false),
            ("theirs renames, it stays declared", with, 1, true),
            ("ours renames and removes it", without, 0, false),
            ("ours renames, it stays declared", with, 0, true),
        ];
        for (name, manifest, side, clean) in cases {
            let base = [("package.json", with), ("src/lib.ts", LIB)];
            let importer = [("package.json", with), ("src/lib.ts", imports.as_str())];
            let renamer = [("package.json", manifest), ("src/lib.ts", LIB_BAR)];
            let mut sides = [&importer[..], &renamer[..]];
            if side == 0 {
                sides.reverse();
            }
            let tmp = renamed_foo([&base, sides[0], sides[1]], side);
            let report = preview(&tmp.0, "feature", "main").unwrap();
            let merge = merge_feature(&tmp.0);
            let stderr = String::from_utf8_lossy(&merge.stderr);
            let context = format!("{name}: {report:#?}\n{stderr}");
            assert_eq!(report.clean, merge.status.success(), "{context}");
            assert_eq!(report.clean, clean, "{context}");
            assert!(stderr.contains("replayed recorded refactor"), "{context}");
            let left = stderr.contains("the import is left in conflict");
            assert_eq!(left, !clean, "{context}");
            let [f] = &report.files[..] else {
                panic!("{context}");
            };
            // As committed, both sides changed the same lines.
            assert!(f.git_would_conflict, "{context}");
        }
    }

    #[test]
    fn no_replay_with_two_merge_bases() {
        let ours = LIB.replace("return x", "return x + 1");
        let tmp = renamed_foo(
            [
                &[("src/lib.ts", LIB)],
                &[("src/lib.ts", &ours)],
                &[("src/lib.ts", LIB_BAR)],
            ],
            1,
        );
        let dir = &tmp.0;
        assert!(Replay::read(dir, "base", "main", "feature").is_some());
        // Each side merges the other's first commit, and renames again.
        let trailer = refactor::trailer::format(&refactor::Op::Rename {
            file: "src/lib.ts".to_string(),
            symbol: "bar".to_string(),
            to: "baz".to_string(),
            via: Vec::new(),
        });
        let cross = |tree: &str, parents: [&str; 2]| {
            let [p, q] = parents;
            let message = format!("cross\n\n{trailer}\n");
            let args = ["commit-tree", tree, "-p", p, "-p", q];
            let id = git_ok(dir, &args, message.as_bytes());
            String::from_utf8(id).unwrap().trim().to_string()
        };
        let a = cross("main^{tree}", ["main", "feature"]);
        let b = cross("feature^{tree}", ["feature", "main"]);
        let bases = git_ok(dir, &["merge-base", "--all", &a, &b], b"");
        assert_eq!(bases.iter().filter(|c| **c == b'\n').count(), 2);
        assert!(Replay::read(dir, "main", &a, &b).is_none());
    }

    #[test]
    fn reads_the_replay_switch() {
        for off in ["0", "false", "off", "no", " OFF\n", "False"] {
            assert!(replay_disabled(Some(off)), "{off:?}");
        }
        for on in [None, Some(""), Some("1"), Some("true"), Some("00")] {
            assert!(!replay_disabled(on), "{on:?}");
        }
    }

    /// The driver's npm dependency check (bead yonk-vqqui): a dependency
    /// removed from `package.json` on one side and imported on the other.
    #[test]
    fn npm_breaks_match_git() {
        /// `a.ts`: an optional first line, and the value in its last function.
        fn script(import: &str, v: u8) -> String {
            let mut text = format!("import z from 'zod';\n{import}\n");
            for name in ["one", "two", "three"] {
                let v = if name == "three" { v } else { 0 };
                text.push_str(&format!(
                    "export function {name}(x: number): number {{\n  const y = x + 1;\n  \
                     const w = y * 2;\n  return w + {v};\n}}\n\n"
                ));
            }
            text
        }
        const PAD: &str = "import pad from 'left-pad';\n";
        /// Two units on one line and a name defined twice: once a side adds a
        /// unit, Yonk merges the file line by line.
        const TWICE: &str = "let p1 = 1; let p2 = 2;\nexport function dup() {\n  return 1;\n}\n\
                             export function dup() {\n  return 2;\n}\n\n";
        type Texts = Vec<(&'static str, String)>;
        /// Path, clean, strategy.
        type Want = &'static [(&'static str, bool, &'static str)];
        let with = || WITH_PAD.to_string();
        let without = || WITHOUT_PAD.to_string();
        const PLAIN: &str = "{\n  \"name\": \"web\"\n}\n";
        const ROOT: &str = "{\n  \"workspaces\": [\"packages/*\"]\n}\n";
        let lib = |name: &str| format!("{{\n  \"name\": \"{name}\"\n}}\n");
        let bumped = || WITH_PAD.replace("3.0.0", "3.1.0");
        let named = |name: &str, text: String| {
            text.replacen("{\n", &format!("{{\n  \"name\": \"{name}\",\n"), 1)
        };
        let pad_bumped = || WITH_PAD.replace("1.0.0", "1.1.0");
        // `load` requires `left-pad`; the value is in another function.
        let loader = |require: bool, v: u8| {
            let body = if require {
                "require('left-pad')"
            } else {
                "null"
            };
            let load =
                format!("export function load() {{\n  const p = {body};\n  return p;\n}}\n\n");
            load + &script("", v)
        };
        // Each side adds a function at the end, so git conflicts; ours calls `load`.
        let caller = |added: &str| script("", 0) + added;
        let cases: Vec<(&str, Texts, Texts, Texts, Want)> = vec![
            (
                "ours imports it, theirs removes it and edits another function",
                vec![("a.ts", script("", 0)), ("package.json", with())],
                vec![("a.ts", script(PAD, 0)), ("package.json", with())],
                vec![("a.ts", script("", 1)), ("package.json", without())],
                &[("a.ts", false, "entity")],
            ),
            (
                "the same with the sides swapped",
                vec![("a.ts", script("", 0)), ("package.json", with())],
                vec![("a.ts", script("", 1)), ("package.json", without())],
                vec![("a.ts", script(PAD, 0)), ("package.json", with())],
                &[("a.ts", false, "entity")],
            ),
            (
                "nobody removes it",
                vec![("a.ts", script("", 0)), ("package.json", with())],
                vec![("a.ts", script(PAD, 0)), ("package.json", with())],
                vec![("a.ts", script("", 1)), ("package.json", with())],
                &[("a.ts", true, "entity")],
            ),
            (
                "theirs doesn't touch the script, so git runs no driver",
                vec![("a.ts", script("", 0)), ("package.json", with())],
                vec![("a.ts", script(PAD, 0)), ("package.json", with())],
                vec![("a.ts", script("", 0)), ("package.json", without())],
                &[],
            ),
            (
                "a package.json further up still declares it",
                vec![
                    ("package.json", with()),
                    ("web/a.ts", script("", 0)),
                    ("web/package.json", with()),
                ],
                vec![
                    ("package.json", with()),
                    ("web/a.ts", script(PAD, 0)),
                    ("web/package.json", with()),
                ],
                vec![
                    ("package.json", with()),
                    ("web/a.ts", script("", 1)),
                    ("web/package.json", PLAIN.to_string()),
                ],
                &[("web/a.ts", true, "entity")],
            ),
            (
                "the import is not new",
                vec![("a.ts", script(PAD, 0)), ("package.json", with())],
                vec![("a.ts", script(PAD, 2)), ("package.json", with())],
                vec![
                    ("a.ts", script(PAD, 0) + "// end\n"),
                    ("package.json", without()),
                ],
                &[("a.ts", true, "entity")],
            ),
            (
                "both sides edit package.json, theirs removing it",
                vec![("a.ts", script("", 0)), ("package.json", with())],
                vec![("a.ts", script(PAD, 0)), ("package.json", bumped())],
                vec![("a.ts", script("", 1)), ("package.json", without())],
                &[
                    ("a.ts", false, "entity"),
                    ("package.json", true, "structured"),
                ],
            ),
            (
                "ours also bumps it, and the removal wins",
                vec![("a.ts", script("", 0)), ("package.json", with())],
                vec![("a.ts", script(PAD, 0)), ("package.json", pad_bumped())],
                vec![("a.ts", script("", 1)), ("package.json", without())],
                &[
                    ("a.ts", false, "entity"),
                    ("package.json", true, "structured"),
                ],
            ),
            (
                "package.json conflicts, so its packages are unknown",
                vec![
                    ("a.ts", script("", 0)),
                    ("package.json", named("app", with())),
                ],
                vec![
                    ("a.ts", script(PAD, 0)),
                    ("package.json", named("mine", with())),
                ],
                vec![
                    ("a.ts", script("", 1)),
                    ("package.json", named("yours", without())),
                ],
                &[
                    ("a.ts", true, "entity"),
                    ("package.json", false, "structured"),
                ],
            ),
            (
                "theirs deletes package.json",
                vec![("a.ts", script("", 0)), ("package.json", with())],
                vec![("a.ts", script(PAD, 0)), ("package.json", with())],
                vec![("a.ts", script("", 1))],
                &[("a.ts", false, "entity")],
            ),
            (
                "theirs also renames the script",
                vec![("a.ts", script("", 0)), ("package.json", with())],
                vec![("a.ts", script(PAD, 0)), ("package.json", with())],
                vec![("lib/b.ts", script("", 1)), ("package.json", without())],
                &[("lib/b.ts", false, "entity")],
            ),
            (
                "a directory whose manifest the driver can't name",
                vec![("my app/a.ts", script("", 0)), ("package.json", with())],
                vec![("my app/a.ts", script(PAD, 0)), ("package.json", with())],
                vec![("my app/a.ts", script("", 1)), ("package.json", without())],
                &[("my app/a.ts", true, "entity")],
            ),
            (
                "the same where git conflicts, so git's line merge is kept",
                vec![("my app/a.ts", script("", 0)), ("package.json", with())],
                vec![("my app/a.ts", script(PAD, 0)), ("package.json", with())],
                vec![
                    ("my app/a.ts", script("import q from 'zod/q';\n", 0)),
                    ("package.json", without()),
                ],
                &[("my app/a.ts", false, "line")],
            ),
            (
                "a workspace member is gone",
                vec![
                    ("package.json", ROOT.to_string()),
                    ("packages/app/a.ts", script("", 0)),
                    ("packages/app/package.json", lib("app")),
                    ("packages/pad/package.json", lib("left-pad")),
                ],
                vec![
                    ("package.json", ROOT.to_string()),
                    ("packages/app/a.ts", script(PAD, 0)),
                    ("packages/app/package.json", lib("app")),
                    ("packages/pad/package.json", lib("left-pad")),
                ],
                vec![
                    ("package.json", ROOT.to_string()),
                    ("packages/app/a.ts", script("", 1)),
                    ("packages/app/package.json", lib("app")),
                ],
                &[("packages/app/a.ts", false, "entity")],
            ),
            (
                "a function that requires it is called by another file's new code",
                vec![
                    ("a.ts", caller("")),
                    ("package.json", with()),
                    ("z.ts", loader(false, 0)),
                ],
                vec![
                    (
                        "a.ts",
                        caller("export function mine() {\n  return load();\n}\n"),
                    ),
                    ("package.json", with()),
                    ("z.ts", loader(true, 0)),
                ],
                vec![
                    (
                        "a.ts",
                        caller("export function yours() {\n  return 2;\n}\n"),
                    ),
                    ("package.json", without()),
                    ("z.ts", loader(false, 1)),
                ],
                &[("a.ts", true, "entity"), ("z.ts", false, "entity")],
            ),
            (
                "the same after a line merge, which names the function",
                vec![
                    ("a.ts", caller("")),
                    ("package.json", with()),
                    ("z.ts", TWICE.to_string() + &loader(false, 0)),
                ],
                vec![
                    (
                        "a.ts",
                        caller("export function mine() {\n  return load();\n}\n"),
                    ),
                    ("package.json", with()),
                    ("z.ts", TWICE.to_string() + &loader(true, 0)),
                ],
                vec![
                    (
                        "a.ts",
                        caller("export function yours() {\n  return 2;\n}\n"),
                    ),
                    ("package.json", without()),
                    (
                        "z.ts",
                        TWICE.to_string()
                            + &loader(false, 1)
                            + "export function dup() {\n  return 3;\n}\n",
                    ),
                ],
                &[("a.ts", false, "line"), ("z.ts", false, "line")],
            ),
        ];
        let tree = |files: Texts| -> Tree {
            let file = |(p, text): (&str, String)| (p.to_string(), File::raw(p, &text));
            files.into_iter().map(file).collect()
        };
        for (name, base, ours, theirs, want) in cases {
            let (base, sides) = (tree(base), [tree(ours), tree(theirs)]);
            for style in ["merge", "diff3"] {
                let case = Case {
                    base: base.clone(),
                    sides: sides.clone(),
                    mode: "conflict",
                    style,
                    trailers: Default::default(),
                };
                let report = check(&case, &Default::default())
                    .unwrap_or_else(|e| panic!("{name} ({style}): {e}"));
                let got: Vec<_> = report
                    .files
                    .iter()
                    .map(|f| (f.path.as_str(), f.outcome == "clean", f.strategy))
                    .collect();
                assert_eq!(got, want, "{name} ({style}): {report:#?}");
            }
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
                .prop_map(|(id, v, at)| Op::AddEntity { f: 0, id, v, at, calls: None }),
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
                let raw = versions
                    .each_ref()
                    .map(|(v, _)| v.as_deref().unwrap_or(b""));
                let nul = raw.iter().any(|v| v.iter().take(8000).any(|b| *b == 0));
                prop_assert_eq!(merge_bytes(raw, &merge_options()).is_none(), nul);
                let path = format!("x.{}", EXTS[ext]);
                let dir = Path::new(".");
                let [b, o, t] = &ids;
                let mut links = Links::new(["HEAD"; 3]);
                let f = preview_file(dir, "HEAD", &path, [b, o, t], &blobs, &mut links);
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
                    // These ids name no blob, so no bytes to merge either.
                    prop_assert_eq!((f.outcome, f.strategy), ("conflict", "binary"));
                    add(&binary, true);
                    return Ok(());
                };
                let opts = merge_options();
                let (r, _) = merge_driver(dir, "HEAD", Path::new(&path), &bt, &ot, &tt, &opts);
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
