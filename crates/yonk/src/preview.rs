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
//! rename/rename onto one path), is a `rename` conflict.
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
    /// two files ending up at one path), `location` (moved by the other side's
    /// directory rename) or `binary`.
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
    // A path a side adds, or renames a file to, inside a directory the other
    // side renamed follows that directory.
    for (key, slot) in slots.iter_mut() {
        for s in 0..2 {
            let (path, blob) = &slot.sides[s];
            let new_here = slot.base.is_none() || path != key;
            if !(slot.changed[s] && blob.is_some() && new_here) {
                continue;
            }
            match moved_path(&dir_renames[1 - s], &dir_renames[s], path) {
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
    for (path, keys) in &targets {
        if keys.len() > 1 {
            for key in keys {
                collided.entry(key).or_insert(path);
            }
        }
    }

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
        let [(p0, o), (p1, t)] = &slot.sides;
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
        if let Some(path) = collided.get(key.as_str()) {
            files.push(rename_conflict(path));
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
        } else if p0 != p1 && p0 != key && p1 != key {
            // Both sides renamed it, to different paths.
            files.push(rename_conflict(key));
        } else {
            let path = slot_paths(key, slot)[0];
            let mut f = preview_file(repo, &ours, path, &slot.base, o, t, &blobs);
            f.renamed_from = renamed_from(path);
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

/// Undo the directory-rename moves whose new path is already a file or
/// directory on either side or in the base: merge-ort
/// leaves such a file where it was and conflicts ("Existing file/dir at ...
/// in the way of implicit directory rename(s)"). A new path that another
/// changed file also ends up at is left to the collision check, and one that
/// is the file's own base path (moved back where it was) is not in the way.
fn keep_paths_in_the_way(
    repo: &Path,
    base: &str,
    commits: [&str; 2],
    slots: &mut BTreeMap<String, Slot>,
) -> Result<()> {
    if !slots.values().any(|s| s.moved.iter().any(Option::is_some)) {
        return Ok(());
    }
    let ends: BTreeSet<String> = slots
        .values()
        .flat_map(|slot| {
            (0..2)
                .filter(|&s| {
                    slot.changed[s] && slot.sides[s].1.is_some() && slot.moved[s].is_none()
                })
                .map(|s| slot.sides[s].0.clone())
        })
        .collect();
    for s in 0..2 {
        let in_way = |key: &str, slot: &Slot| {
            let to = &slot.sides[s].0;
            slot.moved[s].is_some() && to != key && !ends.contains(to)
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
            if in_way(key, slot) && present.contains(&slot.sides[s].0) {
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
    let opts = MergeOptions {
        line: line::MergeOptions {
            diff_algorithm: GIT_MERGE_DIFF,
            ..Default::default()
        },
        ..MergeOptions::default()
    };
    let report = merge_driver(repo, into, file, bt, ot, tt, &opts);
    let git_conflicts = report.line_conflicts.unwrap_or_else(|| {
        line::merge_lines_with_options(bt, ot, tt, &Default::default(), &opts.line).conflicts
    });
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
