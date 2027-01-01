//! The absorbed-tip walk: find the commit of a branch that a target already
//! holds as a squash merge. Shared git helper (bead yonk-b9fo), moved out of
//! `yonk restack` (bead yonk-6pc6) so `yonk sync-pr` and `yonk land`
//! (bead yonk-367i) can use the same walk.
//!
//! [`later_side`] is the per-file form of the walk, for one conflicted file of
//! a merge in progress: `yonk resolve <path>` uses it (bead yonk-cw5k9.17).
//! [`later_conflicts`] is the same question for the file's conflicts alone,
//! when its other lines differ (bead yonk-cw5k9.75).
//! [`longer_side`] is the answer for such a file when neither side ever held
//! the other's, but one holds every change of the other (bead yonk-cw5k9.46).
//!
//! They only read refs; `git merge-tree --write-tree` writes loose objects but
//! never touches the worktree, the index, the config or a ref.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use yonk_core::parse::parse_entities;
use yonk_core::{EntityKind, Language};

/// Most commits of one branch tested for an absorbed parent tip. Each test is
/// one `git merge-tree`; a parent tip deeper than this is not looked for.
pub const MAX_ABSORB_WALK: usize = 200;

/// The newest commit of `target..tip` that `target` absorbs: merging it into
/// `target` (git's own line merge, over their real merge base) changes
/// nothing, so every change it made is already in `target`. That is what a
/// squash merge of a parent branch leaves behind, so this commit is the
/// parent's tip (or `tip` itself when the whole branch was squash-merged).
///
/// `None` when no commit is absorbed, for example because `target` changed
/// the parent's lines after the squash: the caller then rebases as before,
/// which is never cleaner than the truth. Commits with no net change against
/// their merge base (a revert back to it) are skipped: they say nothing
/// about a parent. A commit `target` holds as the same patch is left to
/// the rebase (`None`).
///
/// That merge alone is not enough. When a later commit undoes part of what
/// was squashed, its net change is a part of the squash, so merging it changes
/// nothing either, yet its undo is not in `target` and dropping it would lose
/// the undo. So `target` must also hold the change from every older commit of
/// the branch up to this one ([`holds_every_step`]).
///
/// `repo` is any directory of the repository (`git -C <repo>`).
pub fn absorbed_tip(repo: &Path, target: &str, tip: &str) -> Result<Option<String>> {
    let tree = |rev: &str| {
        ok(
            repo,
            &["rev-parse", "--verify", "-q", &format!("{rev}^{{tree}}")],
        )
    };
    let target_tree = tree(target)?;
    let commits = ok(
        repo,
        &[
            "rev-list",
            "--topo-order",
            &format!("--max-count={MAX_ABSORB_WALK}"),
            &format!("{target}..{tip}"),
        ],
    )?;
    for p in commits.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (code, out) = run(
            repo,
            &["merge-tree", "--write-tree", "--no-messages", target, p],
        )?;
        if code != 0 || out.lines().next().map(str::trim) != Some(&target_tree) {
            continue;
        }
        let (code, mb) = run(repo, &["merge-base", target, p])?;
        if code != 0 || tree(mb.trim())? == tree(p)? {
            continue;
        }
        if !holds_every_step(repo, target, &target_tree, p)? {
            continue;
        }
        // Already in `target` as the same patch (a cherry-pick, or a parent of
        // one commit squashed as is): the rebase skips it by patch-id and
        // keeps the branch's own commits, so leave it to the rebase.
        let (code, cherry) = run(repo, &["cherry", target, p, &format!("{p}~1")])?;
        if code == 0 && cherry.lines().any(|l| l.starts_with('-')) {
            return Ok(None);
        }
        return Ok(Some(p.to_string()));
    }
    Ok(None)
}

/// Whether `target` holds the change from each older commit `q` of
/// `target..p` to `p`: merging `p` into `target` over `q` changes nothing. It
/// is false when `p` undoes something `q` did and `target` still has it.
///
/// Every `q` is tested, without a cap: one left out could hide an undo. A
/// conflict, or a git without `merge-tree --merge-base` (older than 2.40),
/// counts as not held, never as an error: the caller then rebases as before.
fn holds_every_step(repo: &Path, target: &str, target_tree: &str, p: &str) -> Result<bool> {
    let older = ok(
        repo,
        &["rev-list", "--topo-order", &format!("{target}..{p}")],
    )?;
    for q in older.lines().map(str::trim).filter(|q| *q != p) {
        let base = format!("--merge-base={q}");
        let (code, out) = run(
            repo,
            &[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                &base,
                target,
                p,
            ],
        )?;
        if code != 0 || out.lines().next().map(str::trim) != Some(target_tree) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The side of a merge in progress whose version of a file is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kept {
    Ours,
    Theirs,
}

impl Kept {
    pub fn label(self) -> &'static str {
        match self {
            Kept::Ours => "ours",
            Kept::Theirs => "theirs",
        }
    }

    pub fn other(self) -> Kept {
        match self {
            Kept::Ours => Kept::Theirs,
            Kept::Theirs => Kept::Ours,
        }
    }
}

/// Why a match is more than chance (see [`later_side`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// The merge base does not have the file.
    NewFile,
    /// Every file git leaves in conflict matches in the same direction.
    AllConflicts,
    /// Another conflicted file, not in the merge base, matches in the same
    /// direction at the same commit.
    NewFileToo,
    /// It is the only file in conflict, and the kept side still has every word
    /// of the other's edit, some of them too long for chance ([`all_kept`]).
    AllKept,
}

/// [`later_side`]'s answer: one side started from the other's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Later {
    pub kept: Kept,
    /// The commit of the kept side that holds the other side's exact file.
    pub held_at: String,
    pub guard: Guard,
}

/// A file in a commit or an index stage: its mode and blob id.
type Entry = (String, String);

/// The commits of one side that changed a file, newest first, each with the
/// file's entry there (`None`: it was deleted).
type History = Vec<(String, Option<Entry>)>;

/// Of the conflicted file `path` in the merge in progress, the side that is
/// later: its own commits since the merge base once held the other side's
/// exact file, byte for byte, and then changed it. The inner `Err` says why
/// the file has to stay a conflict; in doubt it does.
///
/// A version file bumped on both sides can match by chance, so a match alone
/// is not enough. Either the file is not in the merge base
/// ([`Guard::NewFile`]), or every file git leaves in conflict (at least two)
/// matches in the same direction ([`Guard::AllConflicts`]), or one of the other
/// conflicted files is not in the merge base and the same commit held the
/// other side's exact version of it too ([`Guard::NewFileToo`]), or it is the
/// only file in conflict and the later side still has all that the other side's
/// edit added ([`Guard::AllKept`]). And the other
/// side must never have held a version the later side held afterwards: then
/// it went back to its file on purpose. Nor may the later side itself have gone
/// back to a version from before it held the other's ([`built_on`]): it then
/// undid that work.
/// A match that is only the merge base's version says nothing.
///
/// `top` is the top of the work tree and `path` is relative to it. Nothing is
/// read from the worktree.
pub fn later_side(top: &Path, path: &str) -> Result<Result<Later, String>> {
    macro_rules! stay {
        ($($why:tt)*) => { return Ok(Err(format!($($why)*))) };
    }
    let Merge {
        ours,
        theirs,
        base,
        stages,
    } = match merge_in_progress(top, path)? {
        Ok(merge) => merge,
        Err(why) => stay!("{why}"),
    };
    let (theirs, base) = (theirs.as_str(), base.as_str());
    let set = conflict_set(top, &ours, theirs)?;
    let mut paths: Vec<&str> = set.iter().map(String::as_str).collect();
    if !set.contains(path) {
        paths.push(path);
    }

    let tips = [
        entries(top, &ours, &paths)?,
        entries(top, theirs, &paths)?,
        entries(top, base, &paths)?,
    ];
    if stages.get(&2) != tips[0].get(path) || stages.get(&3) != tips[1].get(path) {
        stay!("the index does not hold the two branches' own versions of it");
    }
    let find = |file: &str| direction(top, file, [&ours, theirs], [&tips[0], &tips[1], &tips[2]]);

    let (kept, held_at) = match find(path)? {
        Ok(found) => found,
        Err(why) => stay!("{why}"),
    };
    let guard = if !stages.contains_key(&1) && !tips[2].contains_key(path) {
        Guard::NewFile
    } else {
        let mut unmatched = None;
        for odd in paths.iter().filter(|p| **p != path) {
            match find(odd)? {
                Ok((k, _)) if k == kept => {}
                Ok(_) => stay!(
                    "{} once held {}' exact file, but that can be chance: the file is in the merge \
                     base and `{odd}`, also in conflict, does not match the same way",
                    kept.label(),
                    kept.other().label()
                ),
                Err(why) if why == NEITHER_LATER => stay!(
                    "the file is in the merge base and `{odd}`, also in conflict, matches both \
                     ways: {why}"
                ),
                Err(_) => unmatched = unmatched.or(Some(*odd)),
            }
        }
        if let Some(odd) = unmatched {
            let other = &tips[usize::from(kept == Kept::Ours)];
            let mut proof = false;
            for new in paths.iter().filter(|p| **p != path) {
                if tips[2].contains_key(*new) || !matches!(find(new)?, Ok((k, _)) if k == kept) {
                    continue;
                }
                let held = entries(top, &held_at, &[new])?;
                let Some(entry) = other.get(*new).filter(|e| held.get(*new) == Some(*e)) else {
                    continue;
                };
                // A file of a few short lines can be the same by chance.
                if text(top, &entry.1).is_ok_and(|t| telling(t.lines(), "").len() >= MIN_TELLING) {
                    proof = true;
                    break;
                }
            }
            if !proof {
                stay!(
                    "{} once held {}' exact file, but that can be chance: the file is in the merge \
                     base and `{odd}`, also in conflict, does not match the same way",
                    kept.label(),
                    kept.other().label()
                );
            }
            Guard::NewFileToo
        } else if paths.len() < 2 {
            let (mine, other) = match kept {
                Kept::Ours => (0, 1),
                Kept::Theirs => (1, 0),
            };
            let version = |i: usize| match tips[i].get(path) {
                Some((_, id)) => text(top, id),
                None => Err("one side does not have it".into()),
            };
            let why = match (version(2), version(mine), version(other)) {
                (Ok(b), Ok(m), Ok(o)) => all_kept(&b, &o, &m).err(),
                (Err(why), ..) | (_, Err(why), _) | (.., Err(why)) => Some(why),
            };
            if let Some(why) = why {
                stay!(
                    "{} once held {}' exact file, but that can be chance: the file is in the merge \
                     base and no other file is in conflict, and {why}",
                    kept.label(),
                    kept.other().label()
                );
            }
            Guard::AllKept
        } else {
            Guard::AllConflicts
        }
    };
    Ok(Ok(Later {
        kept,
        held_at,
        guard,
    }))
}

/// The fewest telling lines ([`telling`]) that make a match more than chance.
const MIN_TELLING: usize = 3;

/// The fewest letters and digits of a line or word that count as telling.
const LONG: usize = 12;

/// The lines of each side of a conflict that count as its place.
const CONTEXT: usize = 2;

/// The distinct lines, trimmed, that `base` lacks and that are long enough not
/// to be written the same way by chance: at least [`LONG`] letters and digits.
fn telling<'a>(lines: impl Iterator<Item = &'a str>, base: &str) -> BTreeSet<&'a str> {
    let base: BTreeSet<&str> = base.lines().map(str::trim).collect();
    lines
        .map(str::trim)
        .filter(|l| l.chars().filter(|c| c.is_alphanumeric()).count() >= LONG && !base.contains(l))
        .collect()
}

/// Whether `later` still has all that `early` changed in `base`, and that is
/// more than chance; else why not. Words are what blanks separate, so an edit
/// inside one very long line counts like any other.
///
/// Every word `early` has more often than `base` is at least as often in
/// `later`, and no long word it has less often is back. [`MIN_TELLING`]
/// distinct long words must be new: a version number that two branches both
/// wrote has none, and one that `later` raised again is not kept.
fn all_kept(base: &str, early: &str, later: &str) -> Result<(), String> {
    let [b, e, l] = [base, early, later].map(|text| {
        let mut n: BTreeMap<&str, usize> = BTreeMap::new();
        for word in text.split_whitespace() {
            *n.entry(word).or_default() += 1;
        }
        n
    });
    let long = |w: &str| w.chars().filter(|c| c.is_alphanumeric()).count() >= LONG;
    let added = || e.iter().filter(|(w, n)| **n > times(&b, *w));
    if added().any(|(w, n)| times(&l, w) < *n) {
        return Err("it changed some of that edit again".into());
    }
    if b.iter()
        .any(|(w, n)| long(w) && times(&e, w) < *n && times(&l, w) > times(&e, w))
    {
        return Err("it has a word again that the edit removed".into());
    }
    if added().filter(|(w, _)| long(w)).count() < MIN_TELLING {
        return Err("the edit adds only a few long words".into());
    }
    Ok(())
}

/// One side's commits that changed a file, newest first, each with the file's
/// entry and text there (`None`: it was deleted).
type Versions = Vec<(String, Option<(Entry, String)>)>;

/// The file the merge wrote, with every conflict taken as one side.
pub struct SideText {
    pub text: String,
    /// The lines of `text`, counted from 0, that each conflict gave.
    pub conflicts: Vec<Range<usize>>,
}

/// Of the conflicted file `path` in the merge in progress, the side that is
/// later in every conflict. A conflict and the [`CONTEXT`] lines around it are
/// its region; the other side may have no lines of its own there. One commit of
/// the later side since the merge base held the other side's exact region of
/// each conflict, and that side's own version now has none of those regions
/// anywhere. Returns that side and commit. The inner `Err` says why the file
/// has to stay a conflict; in doubt it does. `sides` is ours, then theirs, of
/// the file as the merge wrote it.
///
/// Only the conflicts are taken from that side, so the rest of the file may
/// differ. More guards:
///
/// - against chance, every region has a line of the other side's version that
///   the merge base lacks ([`telling`]), [`MIN_TELLING`] in all;
/// - no commit of the other side ever had the later side's region of a
///   conflict, or a line it adds more often than now;
/// - the other side never held a version of the file that the later side held
///   afterwards;
/// - the later side did not go back: neither the merge base nor one of its
///   versions from before it held those regions ([`built_on`]) has its own
///   region of a conflict, and it put no such version of the whole file back;
/// - in the other side's history, newest first, each of its regions is there
///   once in one unbroken run of versions from its tip, so it never changed or
///   deleted one and then put it back.
///
/// Only TypeScript, JavaScript, Python and Go files get an answer, as only
/// their results can be checked.
///
/// `top` is the top of the work tree and `path` is relative to it.
pub fn later_conflicts(
    top: &Path,
    path: &str,
    sides: &[SideText; 2],
) -> Result<Result<(Kept, String), String>> {
    macro_rules! stay {
        ($($why:tt)*) => { return Ok(Err(format!($($why)*))) };
    }
    if Language::from_path(Path::new(path)).is_none() {
        stay!("its language can't be checked");
    }
    let merge = match merge_in_progress(top, path)? {
        Ok(merge) => merge,
        Err(why) => stay!("{why}"),
    };
    let (ours, theirs) = (merge.ours.as_str(), merge.theirs.as_str());
    let (Some(stage2), Some(stage3)) = (merge.stages.get(&2), merge.stages.get(&3)) else {
        stay!("one side does not have the file");
    };
    let tips = [
        entries(top, ours, &[path])?,
        entries(top, theirs, &[path])?,
        entries(top, &merge.base, &[path])?,
    ];
    if tips[0].get(path) != Some(stage2)
        || tips[1].get(path) != Some(stage3)
        || tips[2].get(path) != merge.stages.get(&1)
    {
        stay!("the index does not hold the branches' own versions of it");
    }
    let modes = [Some(stage2), Some(stage3), merge.stages.get(&1)];
    if modes
        .into_iter()
        .flatten()
        .any(|(mode, _)| *mode != stage2.0 || (mode != "100644" && mode != "100755"))
    {
        stay!("its file mode changed, or it is not a regular file");
    }
    let base = match merge.stages.get(&1) {
        Some((_, id)) => text(top, id),
        None => Ok(String::new()),
    };
    let now = [text(top, &stage2.1), text(top, &stage3.1)];
    let (Ok(base), [Ok(ours_now), Ok(theirs_now)]) = (base, now) else {
        stay!("a version of it cannot be read as text");
    };
    let now = [ours_now, theirs_now];
    let (Some(ours_past), Some(theirs_past)) = (
        history(top, theirs, ours, path)?,
        history(top, ours, theirs, path)?,
    ) else {
        stay!("one side changed it in more than {MAX_ABSORB_WALK} commits");
    };
    let mut read: [Versions; 2] = [Vec::new(), Vec::new()];
    for (versions, past) in read.iter_mut().zip([ours_past, theirs_past]) {
        for (commit, entry) in past {
            let version = match entry {
                Some(entry) => {
                    let Ok(body) = text(top, &entry.1) else {
                        stay!("a version of it in the history cannot be read as text");
                    };
                    Some((entry, body))
                }
                None => None,
            };
            versions.push((commit, version));
        }
    }

    let views: [Vec<&str>; 2] = [0, 1].map(|i| sides[i].text.split_inclusive('\n').collect());
    let blocks = [0, 1].map(|i| {
        sides[i]
            .conflicts
            .iter()
            .map(|r| views[i].get(r.clone()).unwrap_or_default())
            .collect::<Vec<_>>()
    });
    if blocks[0].is_empty() || blocks[0].len() != blocks[1].len() {
        stay!("it has no conflicts to take from one side");
    }
    // Each conflict of side `i` with the lines around it, and whether it is
    // at the start or the end of the file.
    let regions = [0, 1].map(|i| {
        sides[i]
            .conflicts
            .iter()
            .filter_map(|r| {
                let from = r.start.checked_sub(CONTEXT);
                let to = r.end.saturating_add(CONTEXT);
                let lines = views[i].get(from.unwrap_or(0)..to.min(views[i].len()))?;
                Some((lines, from.is_none(), to > views[i].len()))
            })
            .collect::<Vec<_>>()
    });
    if sides[0].conflicts.is_empty()
        || sides[0].conflicts.len() != sides[1].conflicts.len()
        || (0..2).any(|i| regions[i].len() != sides[i].conflicts.len())
    {
        stay!("it has no conflicts to take from one side");
    }
    // Where `body` has a region: how many times.
    let times = |lines: &[&str], (want, first, last): &(&[&str], bool, bool)| {
        if want.is_empty() {
            return 0;
        }
        lines
            .windows(want.len())
            .enumerate()
            .filter(|(at, w)| {
                w == want && (!first || *at == 0) && (!last || at + want.len() == lines.len())
            })
            .count()
    };
    // Whether `body` has each region of side `i`, once.
    let holds = |body: &str, i: usize| {
        let lines: Vec<&str> = body.split_inclusive('\n').collect();
        regions[i].iter().all(|r| times(&lines, r) == 1)
    };
    let mut found = None;
    for kept in [Kept::Ours, Kept::Theirs] {
        let (mine, other) = match kept {
            Kept::Ours => (0, 1),
            Kept::Theirs => (1, 0),
        };
        let Some(at) = read[mine]
            .iter()
            .position(|(_, v)| v.as_ref().is_some_and(|(_, body)| holds(body, other)))
        else {
            continue;
        };
        if found.is_some() {
            stay!("each side once held the other's text of the conflicts, so neither is later");
        }
        found = Some((kept, mine, other, at));
    }
    let Some((kept, mine, other, at)) = found else {
        stay!("no commit of one side held the other's text of every conflict at the same place");
    };

    let mut all = BTreeSet::new();
    // Only lines of the other side's own version count: the rest is the later
    // side's work, and says nothing about what it took from the other.
    let theirs_own: BTreeSet<&str> = now[other].lines().map(str::trim).collect();
    for (region, ..) in &regions[other] {
        let mut own = telling(region.iter().copied(), &base);
        own.retain(|l| theirs_own.contains(l));
        if own.is_empty() {
            stay!("a conflict matches in only common lines, which can be chance");
        }
        all.extend(own);
    }
    if all.len() < MIN_TELLING {
        stay!("the conflicts match in only a few lines, which can be chance");
    }
    // Whether `body` has any region of side `i`, anywhere.
    let any = |body: &str, i: usize| {
        let lines: Vec<&str> = body.split_inclusive('\n').collect();
        regions[i].iter().any(|r| times(&lines, r) > 0)
    };
    if any(&now[mine], other) {
        stay!(
            "{} still has {}' text of a conflict, so nothing shows that it changed it",
            kept.label(),
            kept.other().label()
        );
    }
    let since: BTreeSet<&Entry> = read[mine][..at]
        .iter()
        .filter_map(|(_, v)| v.as_ref().map(|(e, _)| e))
        .collect();
    let holders: Vec<&str> = read[mine]
        .iter()
        .filter(|(_, v)| v.as_ref().is_some_and(|(_, body)| holds(body, other)))
        .map(|(commit, _)| commit.as_str())
        .collect();
    let mut back = any(&base, mine) || merge.stages.get(&1).is_some_and(|e| since.contains(e));
    for (commit, version) in &read[mine][at + 1..] {
        let again = |(e, body): &(Entry, String)| any(body, mine) || since.contains(e);
        if back || !version.as_ref().is_some_and(again) {
            continue;
        }
        back = !built_on(top, commit, &holders)?;
    }
    if back {
        stay!("{}", went_back_on(kept));
    }
    let others = || read[other].iter().filter_map(|(_, v)| v.as_ref());
    if others().any(|(e, body)| any(body, mine) || since.contains(e)) {
        stay!("each side's history holds a version the other moved on from, so neither is later");
    }
    let trimmed = |body: &str| -> BTreeMap<String, usize> {
        let mut n = BTreeMap::new();
        for line in body.lines() {
            *n.entry(line.trim().to_owned()).or_default() += 1;
        }
        n
    };
    let lines_of = |i: usize| -> BTreeSet<&str> {
        blocks[i]
            .iter()
            .flat_map(|b| b.iter())
            .map(|l| l.trim())
            .collect()
    };
    let extra: Vec<&str> = lines_of(mine)
        .difference(&lines_of(other))
        .copied()
        .filter(|l| l.chars().any(char::is_alphanumeric))
        .collect();
    let (tip, start) = (trimmed(&now[other]), trimmed(&base));
    let dropped = others().any(|(_, body)| {
        let then = trimmed(body);
        extra.iter().any(|l| {
            let n = |of: &BTreeMap<String, usize>| of.get(*l).copied().unwrap_or(0);
            n(&then) > n(&tip).max(n(&start))
        })
    });
    if dropped {
        stay!(
            "{} had a line that {} adds in a conflict, and removed it",
            kept.other().label(),
            kept.label()
        );
    }
    // The other side's versions, its tip first: once a region is not there, an
    // older version that has it means that it came back.
    let versions: Vec<Vec<&str>> = std::iter::once(Some(now[other].as_str()))
        .chain(
            read[other]
                .iter()
                .map(|(_, v)| v.as_ref().map(|(_, body)| body.as_str())),
        )
        .map(|body| body.map_or_else(Vec::new, |b| b.split_inclusive('\n').collect()))
        .collect();
    let came_back = regions[other].iter().any(|r| {
        versions
            .iter()
            .skip_while(|v| times(v, r) == 1)
            .any(|v| times(v, r) == 1)
    });
    if came_back {
        stay!(
            "a conflict's text of {} came back after it was changed or deleted",
            kept.other().label()
        );
    }
    Ok(Ok((kept, read[mine][at].0.clone())))
}

/// A merge in progress: its two sides' commits and their one merge base, and
/// the index entries of one file in it, by stage.
struct Merge {
    ours: String,
    theirs: String,
    base: String,
    stages: BTreeMap<u8, Entry>,
}

/// The one plain merge of two branches in progress, whose whole history is
/// here, and `path`'s index entries in it; or why there is no such merge.
fn merge_in_progress(top: &Path, path: &str) -> Result<Result<Merge, String>> {
    macro_rules! stay {
        ($($why:tt)*) => { return Ok(Err(format!($($why)*))) };
    }
    let git_path = |name: &str| -> Result<std::path::PathBuf> {
        Ok(top.join(ok(top, &["rev-parse", "--git-path", name])?))
    };
    let Ok(heads) = std::fs::read_to_string(git_path("MERGE_HEAD")?) else {
        stay!("no `git merge` is in progress");
    };
    let heads: Vec<&str> = heads.lines().collect();
    let [theirs] = heads[..] else {
        stay!("the merge in progress has more than two sides");
    };
    if git_path("rebase-merge")?.exists() || git_path("rebase-apply")?.exists() {
        stay!("a rebase is in progress");
    }
    if ok(top, &["rev-parse", "--is-shallow-repository"])? != "false" {
        stay!("the clone is shallow, so the branches' history is incomplete");
    }
    let ours = ok(top, &["rev-parse", "--verify", "-q", "HEAD^{commit}"])?;
    let (_, bases) = run(top, &["merge-base", "--all", &ours, theirs])?;
    let bases: Vec<&str> = bases.lines().collect();
    let [base] = bases[..] else {
        stay!(
            "the two sides have {} merge bases, not exactly one",
            bases.len()
        );
    };

    let mut stages: BTreeMap<u8, Entry> = BTreeMap::new();
    for line in nul_list(top, &["ls-files", "-u", "-z"])? {
        if let Some((entry, stage, file)) = index_entry(&line) {
            if file == path {
                stages.insert(stage, entry);
            }
        }
    }
    if stages.is_empty() {
        stay!("git does not list it as in conflict");
    }
    Ok(Ok(Merge {
        theirs: theirs.to_owned(),
        base: base.to_owned(),
        ours,
        stages,
    }))
}

/// [`longer_side`]'s answer: one side holds every change of the other.
// `yonk resolve` does not call it yet: resolve.rs is outside this bead's scope.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Longer {
    pub kept: Kept,
    /// The kept side's tip, whose file is the result.
    pub tip: String,
}

/// Of the conflicted file `path` in the merge in progress, the side that
/// holds every change of the other and more, when no commit of the shorter
/// side since the merge base ever had one of the extra lines: it then can't
/// have removed them on purpose. Where the shorter side deleted or replaced a
/// line, the longer one must not have other lines ([`same_cuts`]). Each line
/// the shorter side added must also be in the same place of the code in both
/// versions ([`same_place`]), so only TypeScript, JavaScript, Python and Go
/// files get an answer. The `Err` says why the file has to stay a conflict; in
/// doubt, or when git can't read something, it does.
///
/// `top` is the top of the work tree and `path` is relative to it. Nothing is
/// read from the worktree.
#[cfg_attr(not(test), allow(dead_code))]
pub fn longer_side(top: &Path, path: &str) -> Result<Longer, String> {
    let merge = merge_in_progress(top, path).map_err(|e| format!("{e:#}"))??;
    let entry = |commit: &str| -> Result<Option<Entry>, String> {
        let found = entries(top, commit, &[path]).map_err(|e| format!("{e:#}"))?;
        Ok(found.get(path).cloned())
    };
    let [Some(base), Some(ours), Some(theirs)] = [1, 2, 3].map(|n| merge.stages.get(&n)) else {
        return Err("the merge base or one side does not have the file".into());
    };
    for (commit, stage) in [
        (&merge.base, base),
        (&merge.ours, ours),
        (&merge.theirs, theirs),
    ] {
        if entry(commit)?.as_ref() != Some(stage) {
            return Err("the index does not hold the branches' own versions of it".into());
        }
    }
    if base.0 != "100644" && base.0 != "100755" {
        return Err("it is not a regular file".into());
    }
    if ours.0 != base.0 || theirs.0 != base.0 {
        return Err("its file mode changed".into());
    }

    let texts = [
        text(top, &base.1)?,
        text(top, &ours.1)?,
        text(top, &theirs.1)?,
    ];
    let [b, o, t] = [0, 1, 2].map(|i| Version {
        id: [&base.1, &ours.1, &theirs.1][i],
        lines: texts[i].lines().collect(),
    });
    let (kept, held) = match (contained(top, &b, &t, &o)?, contained(top, &b, &o, &t)?) {
        (Ok(held), Err(_)) => (Kept::Ours, held),
        (Err(_), Ok(held)) => (Kept::Theirs, held),
        (Ok(_), Ok(_)) => return Err("each side holds every change of the other".into()),
        (Err(in_ours), Err(in_theirs)) => {
            return Err(format!(
                "neither side holds every change of the other: in ours, {in_ours}; in theirs, \
                 {in_theirs}"
            ))
        }
    };
    let (long, short, tips) = match kept {
        Kept::Ours => (&merge.ours, &merge.theirs, [&t, &o]),
        Kept::Theirs => (&merge.theirs, &merge.ours, [&o, &t]),
    };
    same_cuts([&b, tips[0], tips[1]], &held)
        .and_then(|()| {
            let versions = [&b, tips[0], tips[1]];
            never_had(top, path, [long, short], &base.0, versions, &held)
        })
        .and_then(|()| same_place(path, tips, &held))
        .map_err(|why| format!("{} holds more, but {why}", kept.label()))?;
    Ok(Longer {
        kept,
        tip: long.clone(),
    })
}

/// One version of a file: its blob id and its lines.
struct Version<'a> {
    id: &'a str,
    lines: Vec<&'a str>,
}

/// What the longer side has beyond the shorter one.
struct More<'a> {
    /// Lines that only the longer side has, trimmed and not blank.
    extra: BTreeSet<&'a str>,
    /// Lines of the merge base that only the longer side removed, likewise.
    removed: BTreeSet<&'a str>,
    /// The line map from the shorter to the longer version.
    across: LineMap,
    /// The runs in which the shorter and the longer version differ.
    runs: Vec<Run>,
    /// For each line of the shorter version, whether that side added it.
    added: Vec<bool>,
    /// The runs in which the shorter and the longer version differ from the
    /// merge base.
    cuts: [Vec<Run>; 2],
}

/// Whether `long` holds every change `short` made to `base`, in the same
/// places, and more. The inner `Err` names what is missing or unsafe.
fn contained<'a>(
    top: &Path,
    base: &Version<'a>,
    short: &Version<'a>,
    long: &Version<'a>,
) -> Result<Result<More<'a>, &'static str>, String> {
    let (to_short, short_cuts) = line_map(top, base, short)?;
    let (to_long, long_cuts) = line_map(top, base, long)?;
    let (across, runs) = line_map(top, short, long)?;
    Ok(contained_by(
        [base, short, long],
        [&to_short, &to_long],
        across,
        runs,
        [short_cuts, long_cuts],
    ))
}

/// [`contained`], given the line maps base to short, base to long and short to
/// long, the runs in which short and long differ, and those in which each
/// differs from base.
fn contained_by<'a>(
    [base, short, long]: [&Version<'a>; 3],
    [to_short, to_long]: [&LineMap; 2],
    across: LineMap,
    runs: Vec<Run>,
    cuts: [Vec<Run>; 2],
) -> Result<More<'a>, &'static str> {
    let mut short_added = vec![true; short.lines.len()];
    let mut removed = BTreeSet::new();
    let mut short_removed = BTreeSet::new();
    for (i, line) in base.lines.iter().enumerate() {
        match (to_short[i], to_long[i]) {
            (None, Some(_)) => return Err("a line the other side deleted is still there"),
            (None, None) => {
                short_removed.insert(line.trim());
            }
            (Some(s), l) => {
                short_added[s] = false;
                if across[s] != l {
                    return Err("the lines do not line up in one way");
                }
                if l.is_none() {
                    removed.insert(line.trim());
                }
            }
        }
    }
    let mut adds = false;
    for (s, line) in short.lines.iter().enumerate() {
        if short_added[s] {
            if across[s].is_none() {
                return Err("a line the other side added is missing or elsewhere");
            }
            adds |= !line.trim().is_empty();
        }
    }
    if !adds {
        return Err("the other side added no line to look for");
    }
    let (in_short, in_long) = (count(&short.lines), count(&long.lines));
    let times = |of: &BTreeMap<&str, usize>, line: &str| of.get(line).copied().unwrap_or(0);
    short_removed.remove("");
    if short_removed
        .iter()
        .any(|l| times(&in_long, l) > times(&in_short, l))
    {
        return Err("a line the other side deleted is there in another place");
    }

    let mut from_short = vec![None; long.lines.len()];
    for (s, l) in across.iter().enumerate() {
        if let Some(l) = l {
            from_short[*l] = Some(s);
        }
    }
    let mut extra = BTreeSet::new();
    for (gone, new) in &runs {
        let (gone, new_lines) = (&short.lines[gone.clone()], &long.lines[new.clone()]);
        if new_lines.is_empty() {
            return Err("it only deletes lines somewhere");
        }
        if !balanced(gone) || !balanced(new_lines) {
            return Err("its extra lines open or close a block");
        }
        extra.extend(new_lines.iter().map(|l| l.trim()));
        // A new `def` above a line the other side added would take it over.
        // Lines edited in place at the same depth open nothing new.
        let in_place = gone.len() == new_lines.len()
            && gone
                .iter()
                .zip(new_lines)
                .all(|(a, b)| indent(a) == indent(b));
        let next = (new.end..long.lines.len()).find(|&l| !long.lines[l].trim().is_empty());
        if let Some(next) = next.filter(|_| !in_place) {
            let depth = indent(long.lines[next]);
            if from_short[next].is_some_and(|s| short_added[s])
                && new_lines
                    .iter()
                    .any(|l| !l.trim().is_empty() && !indent(l).starts_with(depth))
            {
                return Err("its extra lines may take over a line the other side added");
            }
        }
    }
    extra.remove("");
    removed.remove("");
    if extra.is_empty() {
        return Err("it has no extra line");
    }
    Ok(More {
        extra,
        removed,
        across,
        runs,
        added: short_added,
        cuts,
    })
}

/// Whether the longer side has no other lines where the shorter one deleted or
/// replaced a line of the merge base: the two may then have replaced it by
/// different things. Wherever the shorter side cut a line, one of these holds:
///
/// - The longer side changed the same lines to the same ones, and has no more
///   lines beside them, blank lines aside.
/// - The shorter side only put more into its lines ([`extends`]) and so
///   removed nothing. The longer side has them and maybe more around them.
fn same_cuts([base, short, long]: [&Version; 3], held: &More) -> Result<(), String> {
    let blank = |lines: &[&str]| lines.iter().all(|l| l.trim().is_empty());
    let [in_short, in_long] = &held.cuts;
    for (old, new) in in_short {
        let lost = || "its lines are lost".to_owned();
        let cut = base.lines.get(old.clone()).ok_or_else(lost)?;
        if blank(cut) {
            continue;
        }
        let ours = short.lines.get(new.clone()).ok_or_else(lost)?;
        let other = || "it has other lines where the other side deleted one".to_owned();
        let at = in_long.iter().position(|(o, _)| o == old);
        let at = at.ok_or_else(other)?;
        let theirs = &in_long[at].1;

        let extended = cut.len() == ours.len()
            && cut.iter().zip(ours).all(|(from, to)| extends(from, to))
            && new.clone().all(|s| {
                let l = held.across.get(s).copied().flatten();
                l.is_some_and(|l| theirs.contains(&l))
            });
        if extended {
            continue;
        }
        if long.lines.get(theirs.clone()) != Some(ours) {
            return Err(other());
        }
        let is_blank = |line: &&&str| line.trim().is_empty();
        let from = old.start
            - base.lines[..old.start]
                .iter()
                .rev()
                .take_while(is_blank)
                .count();
        let to = old.end + base.lines[old.end..].iter().take_while(is_blank).count();
        for (i, (o, n)) in in_long.iter().enumerate() {
            let beside = i != at && o.start <= to && o.end >= from;
            if beside && !blank(long.lines.get(n.clone()).ok_or_else(lost)?) {
                return Err(other());
            }
        }
    }
    Ok(())
}

/// Whether the line `to` is `from` with only more put into it: the same indent
/// and first token, and every token of `from` in the same order.
fn extends(from: &str, to: &str) -> bool {
    let (old, new) = (tokens(from), tokens(to));
    let mut rest = new.iter();
    indent(from) == indent(to)
        && old.first() == new.first()
        && old.iter().all(|token| rest.any(|t| t == token))
}

/// The words of a line, and each other character that is not a space.
fn tokens(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut rest = line.trim_start();
    while let Some(c) = rest.chars().next() {
        let end = if in_word(c) {
            rest.find(|c| !in_word(c)).unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        let (token, after) = rest.split_at(end);
        tokens.push(token);
        rest = after.trim_start();
    }
    tokens
}

/// The [`tokens`] of `lines`, each with the number of its line, without what a
/// formatter changes: there is no `,` or `;` before a closing bracket, and
/// every `"` is a `'`.
fn laid_out<'a>(lines: &[&'a str]) -> Vec<(&'a str, usize)> {
    let mut out: Vec<(&str, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        for token in tokens(line) {
            if matches!(token, ")" | "]" | "}") {
                while matches!(out.last(), Some(("," | ";", _))) {
                    out.pop();
                }
            }
            out.push((if token == "\"" { "'" } else { token }, i));
        }
    }
    out
}

/// The tokens of a line as in [`laid_out`], without the `,` and `;` it ends in:
/// a formatter may add or drop those too.
fn key(line: &str) -> Vec<&str> {
    let mut key: Vec<&str> = laid_out(&[line]).into_iter().map(|(t, _)| t).collect();
    while key.len() > 1 && matches!(key.last(), Some(&("," | ";"))) {
        key.pop();
    }
    key
}

/// Whether a line with this [`key`] has a word, so that it is more than brackets.
fn has_word(key: &[&str]) -> bool {
    key.iter().any(|token| token.starts_with(in_word))
}

fn times<K: Ord>(of: &BTreeMap<K, usize>, what: &K) -> usize {
    of.get(what).copied().unwrap_or(0)
}

fn count_keys<'a>(lines: &[&'a str]) -> BTreeMap<Vec<&'a str>, usize> {
    let mut times = BTreeMap::new();
    for line in lines {
        *times.entry(key(line)).or_insert(0) += 1;
    }
    times
}

/// Each place where one of `keys` is in `lines`, also inside a line or over
/// several: the key, and its first and last line.
fn inside<'k>(lines: &[&str], keys: &[&'k [&'k str]]) -> Vec<(&'k [&'k str], [usize; 2])> {
    let mut by_first: BTreeMap<&str, Vec<&'k [&'k str]>> = BTreeMap::new();
    for key in keys {
        if let Some(first) = key.first() {
            by_first.entry(first).or_default().push(key);
        }
    }
    let (tokens, at): (Vec<&str>, Vec<usize>) = laid_out(lines).into_iter().unzip();
    let mut found = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        for key in by_first.get(token).into_iter().flatten() {
            if tokens[i..].starts_with(key) {
                found.push((*key, [at[i], at[i + key.len() - 1]]));
            }
        }
    }
    found
}

/// Whether the lines `first` to `last` are all in the other version, with
/// nothing between them.
fn untouched(map: &[Option<usize>], [first, last]: [usize; 2]) -> bool {
    map.get(first..=last).is_some_and(|to| {
        to.iter().all(Option::is_some)
            && to
                .windows(2)
                .all(|pair| pair[1] == pair[0].map(|line| line + 1))
    })
}

/// Two lines that follow each other, blank lines aside, by their [`key`]s.
type Pair<'a> = (Vec<&'a str>, Vec<&'a str>);

/// Each [`Pair`] in `lines`, with the numbers of its two lines.
fn pairs<'a>(lines: &[&'a str]) -> Vec<(Pair<'a>, [usize; 2])> {
    let filled: Vec<(usize, Vec<&str>)> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(i, line)| (i, key(line)))
        .collect();
    filled
        .iter()
        .zip(filled.iter().skip(1))
        .map(|((i, a), (j, b))| ((a.clone(), b.clone()), [*i, *j]))
        .collect()
}

fn count_pairs<'a>(lines: &[&'a str]) -> BTreeMap<Pair<'a>, usize> {
    let mut times = BTreeMap::new();
    for (pair, _) in pairs(lines) {
        *times.entry(pair).or_insert(0) += 1;
    }
    times
}

/// Whether no commit of `short` since the merge base ever had one of the extra
/// lines, or lacked a line that only the longer side removed. `versions` are
/// the merge base's, the shorter tip's and the longer tip's.
///
/// Counting a line in each version misses one that moved, so also no commit
/// may take out an extra line or put in a removed one, wherever it is, and no
/// version may have a line that git finds again among the extra ones, or an
/// extra line next to a line that it is next to in the longer version.
///
/// A line that was only laid out in another way is the same line ([`key`]), and
/// an extra line also counts where it was a part of a longer one, such as a
/// name in an import list, or went over several. No commit may change the lines
/// of such a place, even if the tip has the same text as often: a name that left
/// a list can have come back in a call.
///
/// Every commit of the branch counts, also one on a side branch whose work a
/// merge dropped ([`history`] leaves those out). So git's shortcuts for the
/// history of one path are off, and a merge is compared with each parent.
fn never_had(
    top: &Path,
    path: &str,
    [long, short]: [&str; 2],
    mode: &str,
    [base, tip, longer]: [&Version; 3],
    held: &More,
) -> Result<(), String> {
    let range = format!("{long}..{short}");
    let log = raw(
        top,
        &[
            "-c",
            "log.follow=false",
            "-c",
            "log.showRoot=true",
            "--literal-pathspecs",
            "log",
            "--full-history",
            "--sparse",
            "--diff-merges=separate",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--no-color",
            "--no-show-signature",
            "--format=%x00%H",
            &range,
            "--",
            path,
        ],
    )?;
    let log = String::from_utf8_lossy(&log);
    let mut commits = BTreeSet::new();
    let mut blobs = BTreeSet::from([base.id, tip.id]);
    let mut steps = BTreeSet::new();
    // `\0<commit>`, then `:<old mode> <new mode> <old id> <new id> <status>\t<path>`.
    for part in log.split('\0').skip(1) {
        let mut lines = part.lines();
        let commit = lines.next().unwrap_or_default();
        for line in lines.filter(|l| !l.is_empty()) {
            let fields: Vec<&str> = line.split([' ', '\t']).take(5).collect();
            let [old_mode, new_mode, old, new, _] = fields[..] else {
                return Err("git's history of the other side can't be read".into());
            };
            if [old, new].iter().any(|id| id.bytes().all(|b| b == b'0')) {
                return Err("a commit of the other side added, deleted or renamed the file".into());
            }
            if old_mode.strip_prefix(':') != Some(mode) || new_mode != mode {
                return Err("a commit of the other side changed its file mode".into());
            }
            commits.insert(commit);
            blobs.extend([old, new]);
            steps.insert((old, new));
        }
    }
    if commits.is_empty() {
        return Err("no commit of the other side changed the file".into());
    }
    if commits.len() > MAX_ABSORB_WALK {
        return Err(format!(
            "the other side changed it in more than {MAX_ABSORB_WALK} commits"
        ));
    }
    const HAD: &str = "the other side once had one of the extra lines";
    const PUT_BACK: &str = "the other side put back a line that it deletes";
    let extra: BTreeSet<Vec<&str>> = held.extra.iter().map(|l| key(l)).collect();
    let removed: BTreeSet<Vec<&str>> = held.removed.iter().map(|l| key(l)).collect();
    let (at_tip, keys_at_tip) = (count(&tip.lines), count_keys(&tip.lines));
    let mut bodies = BTreeMap::new();
    for id in blobs {
        let body = text(top, id)?;
        let lines: Vec<&str> = body.lines().collect();
        // By key alone, a line that lost its `;` and got it back never changed.
        let (then, keys_then) = (count(&lines), count_keys(&lines));
        let more = |l: &&str| times(&then, l) > times(&at_tip, l);
        let more_keys = |k: &Vec<&str>| times(&keys_then, k) > times(&keys_at_tip, k);
        if held.extra.iter().any(more) || extra.iter().any(more_keys) {
            return Err(HAD.into());
        }
        let less = |l: &&str| times(&then, l) < times(&at_tip, l);
        let less_keys = |k: &Vec<&str>| times(&keys_then, k) < times(&keys_at_tip, k);
        if held.removed.iter().any(less) || removed.iter().any(less_keys) {
            return Err(PUT_BACK.into());
        }
        bodies.insert(id, body);
    }

    let versions: BTreeMap<&str, Version> = bodies
        .iter()
        .map(|(&id, body)| {
            let lines = body.lines().collect();
            (id, Version { id, lines })
        })
        .collect();
    let worded: Vec<&[&str]> = extra
        .iter()
        .map(Vec::as_slice)
        .filter(|key| has_word(key))
        .collect();
    let places: BTreeMap<&str, _> = versions
        .iter()
        .map(|(&id, version)| (id, inside(&version.lines, &worded)))
        .collect();
    let count_places = |id: &str| {
        let mut times = BTreeMap::new();
        for (key, _) in places.get(id).into_iter().flatten() {
            *times.entry(*key).or_insert(0) += 1;
        }
        times
    };
    let places_at_tip = count_places(tip.id);
    for id in places.keys() {
        let then = count_places(id);
        if then.iter().any(|(k, n)| *n > times(&places_at_tip, k)) {
            return Err(HAD.into());
        }
    }
    for (old, new) in steps {
        let (Some(old), Some(new)) = (versions.get(old), versions.get(new)) else {
            return Err("git's history of the other side can't be read".into());
        };
        let (map, runs) = line_map(top, old, new)?;
        let mut had = places.get(old.id).into_iter().flatten();
        if had.any(|(_, lines)| !untouched(&map, *lines)) {
            return Err(HAD.into());
        }
        let mut gone = old.lines.iter().zip(&map).filter(|(_, to)| to.is_none());
        if gone.any(|(line, _)| extra.contains(&key(line))) {
            return Err(HAD.into());
        }
        let mut put_in = runs
            .iter()
            .flat_map(|(_, run)| new.lines.get(run.clone()).unwrap_or_default());
        if put_in.any(|line| removed.contains(&key(line))) {
            return Err(PUT_BACK.into());
        }
    }
    // git may see the lines around an extra line as the ones that moved.
    let is_extra = |l: usize| held.runs.iter().any(|(_, run)| run.contains(&l));
    let beside: BTreeSet<Pair> = pairs(&longer.lines)
        .into_iter()
        .filter(|((a, b), [i, j])| (is_extra(*i) && has_word(a)) || (is_extra(*j) && has_word(b)))
        .map(|(pair, _)| pair)
        .collect();
    let pairs_at_tip = count_pairs(&tip.lines);
    for version in versions.values() {
        // The lines that the shorter side added part some of the base's own.
        if version.id != base.id && version.id != tip.id {
            let then = count_pairs(&version.lines);
            if beside
                .iter()
                .any(|pair| times(&then, pair) > times(&pairs_at_tip, pair))
            {
                return Err(HAD.into());
            }
        }
        let (map, _) = line_map(top, version, longer)?;
        let mut lines = version.lines.iter().zip(&map);
        if lines.any(|(line, to)| !line.trim().is_empty() && to.is_some_and(is_extra)) {
            return Err(HAD.into());
        }
    }
    Ok(())
}

/// The languages whose rules [`same_place`] knows.
const PLACED: [Language; 5] = [
    Language::Tsx,
    Language::TypeScript,
    Language::JavaScript,
    Language::Python,
    Language::Go,
];

/// [`same_place`] parses the file once per run, so it reads at most this many.
const MAX_RUNS: usize = 64;

/// Whether each line the shorter side added is in the same place of the code
/// in both versions, `[short, long]`: extra lines around it can put it under
/// another table, tag, condition or decorator while the line itself stays the
/// same. The CLI has no syntax tree, only the top-level entities, so this
/// combines them with checks of the lines. Each check can only refuse:
///
/// - The file is in one of the languages of [`PLACED`].
/// - The shorter version still parses with any one run of extra lines put in,
///   so no run needs another one to close what it opens.
/// - The lines that enclose the added line, by indentation, are the same, and
///   so is its top-level entity. So are the lines that open what an `else`,
///   a `case` or a closing bracket among them goes on with, and no run is in
///   the condition that they are under ([`same_head`]).
/// - No run closes a JSX tag that it did not open ([`closes_foreign_tag`]).
/// - No run closes a tag or a type argument list with a `>` whose `<` it does
///   not have, or the other way round ([`splits_angles`]).
/// - No run ends in something that takes the next line ([`loose_end`]) or
///   stands before a line that continues it ([`continues`]).
/// - No run comes between a line that takes the next one and that next line,
///   when the shorter side added either of them ([`governs`]).
/// - No run above the added line can end the code before it ([`exits`]), shift
///   its number or position ([`numbered`], [`positional`]), or stand before a
///   directive or docstring, which has to come first.
///
/// What the extra lines do to the values that an added line reads is not
/// checked: that is what any longer version of the code does.
fn same_place(path: &str, [short, long]: [&Version; 2], held: &More) -> Result<(), String> {
    let lang = Language::from_path(Path::new(path))
        .filter(|lang| PLACED.contains(lang))
        .ok_or("Yonk can't tell where a line belongs in this kind of file")?;
    if held.runs.len() > MAX_RUNS {
        return Err(format!("it differs in more than {MAX_RUNS} places"));
    }

    let jsx = lang == Language::Tsx || lang == Language::JavaScript;
    let angles = jsx || lang == Language::TypeScript;
    let filled = |line: &&str| !line.trim().is_empty();
    for (gone, new) in &held.runs {
        for (version, run) in [(short, gone), (long, new)] {
            let lines = version.lines.get(run.clone()).ok_or("its lines are lost")?;
            if jsx && closes_foreign_tag(&lines.join("\n")) {
                return Err("its extra lines close a JSX tag that they do not open".into());
            }
            if angles && splits_angles(&lines.join("\n")) {
                return Err("its extra lines have only one end of a tag or type".into());
            }
            let rest = version.lines.get(run.end..).unwrap_or_default();
            let next = rest.iter().find(|l| filled(l));
            if loose_end(lang, lines) || next.is_some_and(|next| continues(lines, next)) {
                return Err("its extra lines may take over the line after them".into());
            }
        }
        // The lines that the run comes between on the shorter side.
        let (above, below) = (&short.lines[..gone.start], &short.lines[gone.end..]);
        let last = above.iter().rposition(&filled);
        let next = below.iter().position(&filled).map(|i| gone.end + i);
        let theirs = [last, next]
            .into_iter()
            .flatten()
            .any(|at| held.added.get(at).is_some_and(|added| *added));
        let first = long.lines[new.clone()].iter().find(|l| filled(l));
        if theirs && governs(lang, above, first.unwrap_or(&"")) {
            return Err("its extra lines come between a line and the one it applies to".into());
        }
    }

    let parse = |lines: &[&str]| {
        let text = lines.join("\n") + "\n";
        parse_entities(lang, &text).map_err(|_| "a version of it does not parse".to_owned())
    };
    let entities = [parse(&short.lines)?, parse(&long.lines)?];
    for (gone, new) in &held.runs {
        let mut lines = short.lines[..gone.start].to_vec();
        lines.extend(&long.lines[new.clone()]);
        lines.extend(&short.lines[gone.end..]);
        parse(&lines).map_err(|_| "some of its extra lines do not parse without the others")?;
    }

    let starts = [line_starts(short), line_starts(long)];
    // The kind and, where it means something, the name of a line's entity.
    let entity = |side: usize, at: usize| {
        let byte = *starts[side].get(at)?;
        let found = entities[side].iter().find(|e| e.span.contains(&byte))?;
        let named = !matches!(found.kind, EntityKind::Import | EntityKind::Interstitial);
        Some((found.kind, named.then_some(found.name.as_str())))
    };
    // For each run, the entities it has a line in, and whether that line may
    // leave the code around it.
    let mut touched = Vec::with_capacity(held.runs.len());
    for (gone, new) in &held.runs {
        let mut places = Vec::new();
        for (side, version, run) in [(0, short, gone), (1, long, new)] {
            for at in run
                .clone()
                .filter(|&at| !version.lines[at].trim().is_empty())
            {
                places.push((entity(side, at), exits(version.lines[at])));
            }
        }
        touched.push(places);
    }
    for (s, line) in short.lines.iter().enumerate() {
        if line.trim().is_empty() || !held.added.get(s).is_some_and(|added| *added) {
            continue;
        }
        let l = held.across.get(s).copied().flatten();
        let l = l.ok_or("a line the other side added is missing")?;
        if !same_parents([short, long], [s, l], held) {
            return Err("a line the other side added is in another block".into());
        }
        let place = entity(0, s);
        if place.is_none() || place != entity(1, l) {
            return Err("a line the other side added is in another definition".into());
        }

        let above = || held.runs.iter().zip(&touched).filter(|(r, _)| r.1.end <= l);
        if above().next().is_none() {
            continue;
        }
        // A `return` in another definition ends only that one.
        let leaves = |(of, exits): &(Option<(EntityKind, _)>, bool)| {
            let own = of.is_some_and(|(kind, _)| {
                !matches!(
                    kind,
                    EntityKind::Import | EntityKind::Interstitial | EntityKind::Statement
                )
            });
            *exits && (!own || *of == place)
        };
        if above().any(|(_, places)| places.iter().any(leaves)) {
            return Err(
                "its extra lines may end the code before a line the other side added".into(),
            );
        }
        // Python's `auto()` counts whole members, each an entity of its own.
        let counts = lang == Language::Python && numbered(lang, line);
        let shifts = above().any(|(_, places)| places.iter().any(|(of, _)| *of == place));
        let in_list = || {
            (0..=l)
                .rev()
                .take_while(|&at| long.lines[at].trim().is_empty() || entity(1, at) == place)
                .any(|at| numbered(lang, long.lines[at]))
        };
        if counts || (shifts && in_list()) {
            return Err(
                "its extra lines may change the number of a line the other side added".into(),
            );
        }
        let list = positional(lang, &long.lines, l);
        if list.is_some_and(|open| above().any(|(run, _)| run.1.end > open)) {
            return Err(
                "its extra lines may shift the position of a line the other side added".into(),
            );
        }
        if lone_string(line) {
            return Err("its extra lines stand before a directive or docstring".into());
        }
    }
    Ok(())
}

/// The byte of each line's first character that is not blank, when the lines
/// are joined with `\n`.
fn line_starts(version: &Version) -> Vec<usize> {
    let mut at = 0;
    let start = |line: &&str| {
        let start = at + indent(line).len();
        at += line.len() + 1;
        start
    };
    version.lines.iter().map(start).collect()
}

/// Whether line `at[0]` of the shorter version and `at[1]` of the longer one
/// are enclosed by the same lines. A JSX tag whose line was edited in place
/// still counts as the same.
fn same_parents(versions: [&Version; 2], mut at: [usize; 2], held: &More) -> bool {
    if !same_head(versions, at, at[1], held) {
        return false;
    }
    loop {
        let [Ok(s), Ok(l)] = [0, 1].map(|i| parent(&versions[i].lines, at[i])) else {
            return false;
        };
        let (s, l) = match (s, l) {
            (None, None) => return true,
            (Some(s), Some(l)) => (s, l),
            _ => return false,
        };
        let edited_tag = || {
            let (a, b) = (versions[0].lines[s], versions[1].lines[l]);
            held.runs.iter().any(|(gone, new)| {
                gone.contains(&s)
                    && new.contains(&l)
                    && gone.len() == new.len()
                    && s - gone.start == l - new.start
            }) && indent(a) == indent(b)
                && tag(a).is_some()
                && tag(a) == tag(b)
        };
        if held.across.get(s) != Some(&Some(l)) && !edited_tag() {
            return false;
        }
        if !same_head(versions, [s, l], at[1], held) {
            return false;
        }
        at = [s, l];
    }
}

/// Whether line `at[0]` of the shorter version and `at[1]` of the longer one go
/// on with the same lines ([`head`]). `inner` is the line of the longer version
/// that this one encloses, or the line itself. Under a condition or a loop, no
/// extra line may be between its first line and the end of its head, or in a
/// branch before this one: it may change when `inner` runs.
fn same_head([short, long]: [&Version; 2], at: [usize; 2], inner: usize, held: &More) -> bool {
    let (s, l) = (head(&short.lines, at[0]), head(&long.lines, at[1]));
    let same = |(s, l): (&usize, &usize)| held.across.get(*s) == Some(&Some(*l));
    if s.len() != l.len() || !s.iter().zip(&l).all(same) {
        return false;
    }
    let first = l.last().copied().unwrap_or(at[1]);
    let words = long.lines[first].trim_start().trim_start_matches('}');
    let word = first_word(words.trim_start());
    // `) && (` or `) : (`, but not the `}: Props) {` after a parameter list.
    let operand = |&l: &usize| {
        let line = long.lines[l].trim();
        let rest = line.trim_start_matches([')', ']', '}']);
        rest.len() < line.len()
            && rest.ends_with('(')
            && [" ? ", " : ", " && ", " || ", " ?? "]
                .iter()
                .any(|op| rest.starts_with(op))
    };
    let branches = HEADS.contains(&word)
        || ["elif", "try", "select", "match"].contains(&word)
        || operand(&at[1])
        || l.iter().any(operand);
    // `if a &&` goes on in the next lines, which are indented like its body.
    let ends = |&l: &usize| {
        let text = long.lines[at[1]..=l].join("\n");
        let text = text.trim().trim_start_matches([')', ']', '}']);
        text.strip_suffix(['{', ':'])
            .is_some_and(|text| balanced(&[text]))
    };
    let last = if operand(&at[1]) {
        at[1]
    } else {
        (at[1]..inner).find(ends).unwrap_or(inner)
    };
    !branches
        || !held
            .runs
            .iter()
            .any(|(_, run)| run.start <= last && run.end > first)
}

/// The lines that line `at` goes on with, nearest first: of an `else` its `if`,
/// of a closing bracket the line that opens it, and so on up to the first one.
/// They are the ones above it with the same indent, comments aside.
fn head(lines: &[&str], at: usize) -> Vec<usize> {
    const NEXT: &[&str] = &[
        "else", "elif", "except", "finally", "catch", "case", "default",
    ];
    let mut found = Vec::new();
    let mut at = at;
    while let Some(line) = lines.get(at) {
        let (depth, code) = (indent(line), line.trim_start());
        if !code.starts_with([')', ']', '}']) && !NEXT.contains(&first_word(code)) {
            break;
        }
        let above = lines[..at]
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, l)| !l.trim().is_empty())
            .take_while(|(_, l)| indent(l).starts_with(depth))
            .find(|(_, l)| {
                let code = l.trim_start();
                let comment = ["//", "/*", "*", "#"].iter().any(|c| code.starts_with(c));
                indent(l) == depth && !comment
            });
        let Some((above, _)) = above else {
            break;
        };
        found.push(above);
        at = above;
    }
    found
}

/// The nearest line above `at` that is indented less. `Err`: tabs and spaces
/// are mixed, so the depths can't be compared.
fn parent(lines: &[&str], at: usize) -> Result<Option<usize>, ()> {
    let depth = indent(lines[at]);
    for (i, line) in lines[..at].iter().enumerate().rev() {
        let above = indent(line);
        if above.len() == line.len() {
            continue; // blank
        }
        if !depth.starts_with(above) && !above.starts_with(depth) {
            return Err(());
        }
        if above.len() < depth.len() {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

/// The name of the JSX tag that a line starts with.
fn tag(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('<')?;
    let name = &rest[..name_len(rest)];
    (!name.is_empty()).then_some(name)
}

/// The length of the JSX tag name `text` starts with, 0 for a fragment.
fn name_len(text: &str) -> usize {
    text.find(|c: char| !in_word(c) && !matches!(c, '.' | ':' | '-'))
        .unwrap_or(text.len())
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Whether `text` closes a JSX tag that it did not open before. tree-sitter
/// does not compare tag names, so a parse alone can't tell. This reads text,
/// not a tree: what may not be an opening tag (a type argument, a string)
/// counts as none, and with a comment in the text no closing tag is trusted.
fn closes_foreign_tag(text: &str) -> bool {
    let comment = text.contains("//") || text.contains("/*");
    let mut open: Vec<&str> = Vec::new();
    for (i, _) in text.match_indices('<') {
        let rest = text[i + 1..].trim_start();
        if let Some(name) = rest.strip_prefix('/') {
            let name = name.trim_start();
            let name = &name[..name_len(name)];
            match open.iter().rposition(|o| *o == name) {
                Some(at) if !comment => open.truncate(at),
                _ => return true,
            }
        } else if !text[..i].ends_with(|c| in_word(c) || matches!(c, '"' | '\'' | '`'))
            && stays_open(rest)
        {
            open.push(&rest[..name_len(rest)]);
        }
    }
    false
}

/// Whether the JSX tag that `text` is in ends in `>` and not in `/>`.
fn stays_open(text: &str) -> bool {
    let (mut quote, mut depth, mut before) = (None, 0usize, ' ');
    for c in text.chars() {
        match (quote, c) {
            (Some(q), _) => {
                if c == q {
                    quote = None;
                }
            }
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '{' | '<') => depth += 1,
            (None, '>') if depth == 0 => return before != '/',
            // The `>` of an arrow function closes nothing.
            (None, '}' | '>') if before != '=' || c == '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        before = c;
    }
    false
}

/// Whether `text` has a `>` or `/>` without its `<`, or a `<` without its `>`:
/// the lines around it are then in another tag, or type argument list, than
/// they were. A `<` or `>` with a space on both sides, or in `<=`, `>=`, `<<`
/// or `>>` after a space, compares or shifts. Text in strings and comments
/// counts too: that can only refuse more.
fn splits_angles(text: &str) -> bool {
    let mut open = Vec::new();
    let mut quote = None;
    let mut before = '\n';
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().unwrap_or('\n');
        let in_tag = open.last() == Some(&'>');
        if quote.is_some() {
            if quote == Some(c) {
                quote = None;
            }
            before = c;
            continue;
        }
        match c {
            // Elsewhere an apostrophe may be JSX text.
            '"' | '\'' | '`' if in_tag => quote = Some(c),
            '(' => open.push(')'),
            '[' => open.push(']'),
            '{' => open.push('}'),
            ')' | ']' | '}' if open.pop() != Some(c) => return true,
            '>' if before == '=' => {}
            '>' if in_tag => {
                open.pop();
            }
            '<' | '>' if before == ' ' && matches!(next, ' ' | '=') => {}
            '<' | '>' if before == ' ' && next == c => while chars.next_if_eq(&c).is_some() {},
            '<' => open.push('>'),
            '>' => return true,
            _ => {}
        }
        // A `<` at the start of a line opens a tag, however it is spaced.
        before = match c {
            ' ' | '\t' if before == '\n' => '\n',
            '\t' => ' ',
            _ => c,
        };
    }
    quote.is_some() || open.contains(&'>')
}

/// Words that need what comes after them.
const OPEN_WORDS: &[&str] = &[
    "abstract",
    "and",
    "as",
    "async",
    "await",
    "class",
    "const",
    "declare",
    "default",
    "defer",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "finally",
    "from",
    "func",
    "function",
    "get",
    "go",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "is",
    "lambda",
    "let",
    "new",
    "not",
    "of",
    "or",
    "override",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "set",
    "static",
    "throw",
    "try",
    "typeof",
    "var",
    "void",
    "yield",
];

/// Words whose statement goes on after the `)` of its head.
const HEADS: &[&str] = &[
    "if", "else", "do", "for", "await", "while", "switch", "with", "catch",
];

/// Whether `lines` may end in something that belongs to the line after them,
/// such as a decorator, a comment or an `if` without braces, or have a `case`
/// that the lines after them fall under.
fn loose_end(lang: Language, lines: &[&str]) -> bool {
    let case = |line: &&str| {
        let line = line.trim_start();
        let word = first_word(line);
        word == "case" || (word == "default" && line[word.len()..].trim_start().starts_with(':'))
    };
    if lines.iter().any(case) {
        return true;
    }
    let Some(last) = lines.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty()) else {
        return false;
    };
    let ends = |c: char| in_word(c) || "\"'`,;)]}>".contains(c);
    last.starts_with('@')
        || ["//", "/*", "*/"].iter().any(|mark| last.contains(mark))
        || (lang == Language::Python && last.contains('#'))
        || !last.ends_with(ends)
        || last.ends_with("=>")
        || OPEN_WORDS.contains(&last_word(last))
        || (last.ends_with(')') && ends_a_head(lines))
}

/// Whether the last `)` of `lines` ends a decorator or the head of a statement.
fn ends_a_head(lines: &[&str]) -> bool {
    let text = lines.join("\n");
    let (mut open, mut from) = (Vec::new(), None);
    for (i, c) in text.char_indices() {
        match c {
            '(' => open.push(i),
            ')' => from = open.pop(),
            _ => {}
        }
    }
    let Some(from) = from else {
        return true;
    };
    let before = &text[..from];
    let line = before.rsplit('\n').next().unwrap_or(before);
    let head = line.trim_start().trim_start_matches('}').trim_start();
    head.starts_with('@')
        || HEADS.contains(&first_word(head))
        || HEADS.contains(&last_word(before.trim_end()))
}

/// Whether the line `next` may continue the statement that `lines` end in.
fn continues(lines: &[&str], next: &str) -> bool {
    let Some(last) = lines.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty()) else {
        return false;
    };
    let next = next.trim_start();
    // Python joins two strings that follow each other, also `f"..."`.
    let quote = |c| c == '"' || c == '\'';
    let string = next.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    next.starts_with(|c| "([`.?:=&|+-*/%^,".contains(c))
        || ["else", "elif", "catch", "except", "finally"].contains(&first_word(next))
        || (last.ends_with(quote) && string.starts_with(quote))
}

/// Whether the last of the lines `above` applies to the line right after it,
/// such as a comment, a decorator or an `if` without braces, or `next` would
/// continue its statement. A line that opens a block applies to all of it.
fn governs(lang: Language, above: &[&str], next: &str) -> bool {
    let Some(end) = above.iter().rposition(|l| !l.trim().is_empty()) else {
        return false;
    };
    let last = above[end].trim();
    let python = lang == Language::Python;
    let comment =
        ["//", "/*", "*/"].iter().any(|mark| last.contains(mark)) || (python && last.contains('#'));
    if !comment && (last.ends_with(['{', '(', '[']) || (python && last.ends_with(':'))) {
        return false;
    }
    // Up to the line that opens the last `)`.
    let mut start = end;
    let mut unopened = 0usize;
    loop {
        for c in above[start].chars().rev() {
            match c {
                ')' => unopened += 1,
                '(' => unopened = unopened.saturating_sub(1),
                _ => {}
            }
        }
        if unopened == 0 || start == 0 {
            break;
        }
        start -= 1;
    }
    let lines = &above[start..=end];
    // A bracket in a string may pair the last `)` with the wrong `(`.
    let head = |line: &&str| {
        indent(line).len() <= indent(above[end]).len()
            && HEADS.contains(&first_word(
                line.trim_start().trim_start_matches('}').trim_start(),
            ))
    };
    loose_end(lang, lines)
        || continues(lines, next)
        || (last.ends_with(')') && lines.iter().any(head))
}

/// Words that leave a block, and the usual names of calls that never return.
const EXITS: &[&str] = &[
    "return",
    "throw",
    "raise",
    "break",
    "continue",
    "goto",
    "fallthrough",
    "panic",
    "exit",
    "_exit",
    "quit",
    "abort",
    "Exit",
    "Goexit",
    "Fatal",
    "Fatalf",
    "Fatalln",
];

/// Whether `line` has a word of [`EXITS`]. A conditional exit counts too: the
/// line after it runs less often than it did.
fn exits(line: &str) -> bool {
    line.split(|c| !in_word(c))
        .any(|word| EXITS.contains(&word))
}

/// Whether `line` may open a list whose members get their value from the ones
/// above them, or be such a member: a TypeScript `enum`, a Go `const` group
/// or Python's `auto()`. A Go `const` with a name opens none.
fn numbered(lang: Language, line: &str) -> bool {
    let has = |word: &str| line.split(|c| !in_word(c)).any(|w| w == word);
    match lang {
        Language::Go => {
            has("iota")
                || (has("const")
                    && !line
                        .trim_start()
                        .strip_prefix("const ")
                        .is_some_and(|rest| rest.trim_start().starts_with(in_word)))
        }
        Language::Python => has("auto"),
        _ => has("enum"),
    }
}

/// The line that opens the list which line `at` is a member of, if a member's
/// position in it matters: arguments, also of types, parameters, arrays and
/// tuples. A `(`
/// that only groups, as in `return (`, opens none. Brackets in strings and
/// comments count too, so the line that encloses `at` is looked at as well.
fn positional(lang: Language, lines: &[&str], at: usize) -> Option<usize> {
    let opens_list = |line: usize, byte: usize| {
        let (before, rest) = lines[line].split_at(byte);
        let before = before.trim_end();
        let word = last_word(before);
        match rest.as_bytes().first() {
            Some(b'[' | b'<') => true,
            Some(b'(') if lang == Language::Python => word != "import",
            Some(b'(') => {
                !GROUPS.contains(&word)
                    && !before.ends_with("=>")
                    && before.ends_with(|c| in_word(c) || ")]>".contains(c))
            }
            // An element of a Go slice; a field or a map entry has its key.
            Some(b'{') if lang == Language::Go => {
                let line = lines[at].trim();
                let key = first_word(line);
                line.ends_with(',')
                    && (key.is_empty() || !line[key.len()..].trim_start().starts_with(':'))
            }
            _ => false,
        }
    };
    if let Ok(Some(parent)) = parent(lines, at) {
        let last = lines[parent].trim_end().len().saturating_sub(1);
        if lines[parent].trim_end().ends_with(['(', '[', '<']) && opens_list(parent, last) {
            return Some(parent);
        }
    }
    let mut closed = Vec::new();
    for (i, line) in lines[..at].iter().enumerate().rev() {
        for (byte, c) in line.char_indices().rev() {
            let open = match c {
                ')' | ']' | '}' => {
                    closed.push(c);
                    continue;
                }
                '(' => ')',
                '[' => ']',
                '{' => '}',
                _ => continue,
            };
            match closed.pop() {
                None => return opens_list(i, byte).then_some(i),
                Some(close) if close == open => {}
                // Some bracket is in a string: no telling, so any run counts.
                Some(_) => return Some(0),
            }
        }
    }
    None
}

/// Words before a `(` that opens no list of arguments.
const GROUPS: &[&str] = &[
    "return", "await", "yield", "throw", "typeof", "void", "default", "case", "in", "of", "import",
    "var", "type", "const",
];

/// Whether `line` is, or starts, a statement that is only a string.
fn lone_string(line: &str) -> bool {
    let line = line.trim().trim_end_matches(';').trim_end();
    let text = line.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let quote = |c| c == '"' || c == '\'';
    ["\"\"\"", "'''"].iter().any(|q| text.starts_with(q))
        || (text.starts_with(quote) && line.ends_with(quote))
}

fn first_word(text: &str) -> &str {
    &text[..text.find(|c| !in_word(c)).unwrap_or(text.len())]
}

fn last_word(text: &str) -> &str {
    text.rsplit(|c| !in_word(c)).next().unwrap_or(text)
}

/// For each line of one version, its line in the other (`None`: it is gone).
type LineMap = Vec<Option<usize>>;

/// The lines of one version and those of the other that stand in their place.
type Run = (Range<usize>, Range<usize>);

/// The line map from `a` to `b`, and the runs of lines in which they differ,
/// by git's histogram diff.
fn line_map(top: &Path, a: &Version, b: &Version) -> Result<(LineMap, Vec<Run>), String> {
    let diff = raw(
        top,
        &[
            "diff",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-indent-heuristic",
            "--inter-hunk-context=0",
            "--diff-algorithm=histogram",
            a.id,
            b.id,
        ],
    )?;
    let unread = || "git's diff of two versions can't be read".to_owned();
    let mut map = LineMap::with_capacity(a.lines.len());
    let mut runs = Vec::new();
    let mut at = 0;
    // The lines between two runs are the same on both sides.
    let same = |map: &mut LineMap, at: usize, to: usize| -> Result<(), String> {
        for l in at..to {
            if a.lines.get(map.len()).is_none() || a.lines.get(map.len()) != b.lines.get(l) {
                return Err(unread());
            }
            map.push(Some(l));
        }
        Ok(())
    };
    for line in String::from_utf8_lossy(&diff).lines() {
        let Some(head) = line.strip_prefix("@@ -") else {
            continue;
        };
        let run = head
            .split_once(" @@")
            .and_then(|(ranges, _)| ranges.split_once(" +"))
            .and_then(|(old, new)| Some((hunk_range(old)?, hunk_range(new)?)));
        let (old, new) = run.ok_or_else(unread)?;
        if new.start < at || new.end > b.lines.len() || old.end > a.lines.len() {
            return Err(unread());
        }
        same(&mut map, at, new.start)?;
        if map.len() != old.start {
            return Err(unread());
        }
        map.resize(old.end, None);
        at = new.end;
        runs.push((old, new));
    }
    same(&mut map, at, b.lines.len())?;
    if map.len() != a.lines.len() {
        return Err(unread());
    }
    Ok((map, runs))
}

/// The lines, counted from 0, of one side of a hunk header: `<start>[,<n>]`,
/// where an empty range names the line before it.
fn hunk_range(text: &str) -> Option<Range<usize>> {
    let (start, n) = text.split_once(',').unwrap_or((text, "1"));
    let (start, n): (usize, usize) = (start.parse().ok()?, n.parse().ok()?);
    let start = if n == 0 { start } else { start.checked_sub(1)? };
    Some(start..start.checked_add(n)?)
}

/// How often each line is there, trimmed.
fn count<'a>(lines: &[&'a str]) -> BTreeMap<&'a str, usize> {
    let mut times = BTreeMap::new();
    for line in lines {
        *times.entry(line.trim()).or_insert(0) += 1;
    }
    times
}

fn indent(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// Whether `lines` close every bracket, block comment and multi-line string
/// that they open, and no other. Text in strings counts too: that can only
/// refuse more.
fn balanced(lines: &[&str]) -> bool {
    let text = lines.join("\n");
    let mut open = Vec::new();
    for c in text.chars() {
        match c {
            '(' => open.push(')'),
            '[' => open.push(']'),
            '{' => open.push('}'),
            ')' | ']' | '}' if open.pop() != Some(c) => return false,
            _ => {}
        }
    }
    open.is_empty()
        && text.matches("/*").count() == text.matches("*/").count()
        && ["`", "\"\"\"", "'''"]
            .iter()
            .all(|quote| text.matches(quote).count() % 2 == 0)
}

/// A blob as text; an empty, binary or unreadable one is an error.
fn text(top: &Path, id: &str) -> Result<String, String> {
    let body = raw(top, &["cat-file", "blob", id])?;
    if body.is_empty() {
        return Err("a version of it is empty".into());
    }
    if body.contains(&0) {
        return Err("a version of it is binary".into());
    }
    String::from_utf8(body).map_err(|_| "a version of it is not UTF-8".into())
}

/// Runs git and returns its stdout as it is. Git 2.45 and newer then fetch
/// nothing that a partial clone lacks: that is an error, as in a clone with
/// missing history. An older git may fetch it.
fn raw(top: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(top)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("running git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git can't read its history: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

/// Which side's version of `file` is the later one, and that side's newest
/// commit that holds the other side's; or why neither is. `commits` and
/// `tips` are ours, then theirs; the last of `tips` is the merge base.
fn direction(
    top: &Path,
    file: &str,
    commits: [&str; 2],
    tips: [&BTreeMap<String, Entry>; 3],
) -> Result<Result<(Kept, String), String>> {
    let (Some(ours), Some(theirs)) = (tips[0].get(file), tips[1].get(file)) else {
        return Ok(Err("one side does not have the file".into()));
    };
    for (mode, blob) in [ours, theirs] {
        if mode != "100644" && mode != "100755" {
            return Ok(Err("it is not a regular file".into()));
        }
        if is_empty_blob(blob) {
            return Ok(Err("one side's file is empty".into()));
        }
    }
    if ours.0 != theirs.0 {
        return Ok(Err("the two sides give it different file modes".into()));
    }
    let base = tips[2].get(file);
    if base == Some(ours) || base == Some(theirs) {
        return Ok(Err("one side's file is the merge base's version".into()));
    }
    let (Some(ours_past), Some(theirs_past)) = (
        history(top, commits[1], commits[0], file)?,
        history(top, commits[0], commits[1], file)?,
    ) else {
        return Ok(Err(format!(
            "one side changed it in more than {MAX_ABSORB_WALK} commits"
        )));
    };
    let mut found = None;
    for (kept, mine, other, wanted) in [
        (Kept::Ours, &ours_past, &theirs_past, theirs),
        (Kept::Theirs, &theirs_past, &ours_past, ours),
    ] {
        let Some(at) = mine.iter().position(|(_, e)| e.as_ref() == Some(wanted)) else {
            continue;
        };
        let since: BTreeSet<&Entry> = mine[..at].iter().filter_map(|(_, e)| e.as_ref()).collect();
        let went_back = |e: &Option<Entry>| e.as_ref().is_some_and(|e| since.contains(e));
        if found.is_some() || other.iter().any(|(_, e)| went_back(e)) {
            return Ok(Err(NEITHER_LATER.into()));
        }
        // Newer than `at`, yet the same as a version from before it that was
        // not itself made from the other side's file.
        let mut back = base.is_some_and(|e| since.contains(e));
        let holders: Vec<&str> = mine
            .iter()
            .filter(|(_, e)| e.as_ref() == Some(wanted))
            .map(|(commit, _)| commit.as_str())
            .collect();
        for (commit, entry) in &mine[at + 1..] {
            if !back && entry.as_ref().is_some_and(|e| since.contains(e)) {
                back = !built_on(top, commit, &holders)?;
            }
        }
        if back {
            return Ok(Err(went_back_on(kept)));
        }
        found = Some((kept, mine[at].0.clone()));
    }
    Ok(found
        .ok_or_else(|| "neither side's own commits ever held the other side's exact file".into()))
}

/// Why [`direction`] gives no side when both match.
const NEITHER_LATER: &str =
    "each side's history holds a version the other moved on from, so neither is later";

/// Whether `commit` has one of `holders` in its history. A branch that held the
/// other side's file, worked on it, tried something more and took only that
/// back is still built on it: it undid its own work, not the other's.
fn built_on(top: &Path, commit: &str, holders: &[&str]) -> Result<bool> {
    for holder in holders {
        match run(top, &["merge-base", "--is-ancestor", holder, commit])?.0 {
            0 => return Ok(true),
            1 => {}
            _ => anyhow::bail!("`git merge-base --is-ancestor {holder} {commit}` failed"),
        }
    }
    Ok(false)
}

/// Why a side that undid the other's work is not the later one.
fn went_back_on(kept: Kept) -> String {
    format!(
        "{} held {}' version and then went back to an older one",
        kept.label(),
        kept.other().label()
    )
}

/// The empty file's blob id, in SHA-1 and SHA-256 repositories.
fn is_empty_blob(id: &str) -> bool {
    id == "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        || id == "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
}

/// Every file git leaves in conflict in this merge. The index alone is not
/// enough: a file resolved by hand, or merged by the Yonk driver, is no
/// longer listed there, and the files that are left could then all match by
/// chance. So git's own line merge is done again next to it.
fn conflict_set(top: &Path, ours: &str, theirs: &str) -> Result<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for what in ["-u", "--resolve-undo"] {
        for line in nul_list(top, &["ls-files", what, "-z"])? {
            if let Some((_, _, file)) = index_entry(&line) {
                set.insert(file.to_owned());
            }
        }
    }
    let (code, out) = run(
        top,
        &[
            "-c",
            "merge.yonk.driver=git merge-file --marker-size=%L %A %O %B",
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            ours,
            theirs,
        ],
    )?;
    if code != 0 && code != 1 {
        anyhow::bail!("`git merge-tree` failed (it needs git 2.38 or newer)");
    }
    // The first field is the merged tree's id.
    set.extend(
        out.split('\0')
            .skip(1)
            .filter(|f| !f.is_empty())
            .map(String::from),
    );
    Ok(set)
}

/// The commits of `other..tip` that changed `file`, newest first. `None` when
/// there are more than [`MAX_ABSORB_WALK`].
///
/// A stacked branch often gets its parent's work by merging it, so merged-in
/// commits count, but only when the merge took something from them. Git's
/// history of one path does that: at a merge whose file is the same as one
/// parent's, it follows only that parent. A version on a side branch that the
/// merge dropped is then not found.
fn history(top: &Path, other: &str, tip: &str, file: &str) -> Result<Option<History>> {
    let max = format!("--max-count={}", MAX_ABSORB_WALK + 1);
    let range = format!("{other}..{tip}");
    let commits = ok(
        top,
        &[
            "--literal-pathspecs",
            "rev-list",
            "--topo-order",
            &max,
            &range,
            "--",
            file,
        ],
    )?;
    let commits: Vec<&str> = commits.lines().collect();
    if commits.len() > MAX_ABSORB_WALK {
        return Ok(None);
    }
    let at = |c: &&str| Ok(((*c).to_owned(), entries(top, c, &[file])?.remove(file)));
    commits.iter().map(at).collect::<Result<_>>().map(Some)
}

/// The entries of `paths` in `commit`; a path it lacks is left out.
fn entries(top: &Path, commit: &str, paths: &[&str]) -> Result<BTreeMap<String, Entry>> {
    let mut args = vec!["ls-tree", "-z", "--full-tree", commit, "--"];
    args.extend(paths);
    let list = nul_list(top, &args)?;
    // `<mode> <type> <id>\t<path>`
    Ok(list
        .iter()
        .filter_map(|line| {
            let (meta, file) = line.split_once('\t')?;
            let mut meta = meta.split(' ');
            let (mode, _, id) = (meta.next()?, meta.next()?, meta.next()?);
            Some((file.to_owned(), (mode.to_owned(), id.to_owned())))
        })
        .collect())
}

/// One line of `ls-files -u` or `--resolve-undo`: `<mode> <id> <stage>\t<path>`.
fn index_entry(line: &str) -> Option<(Entry, u8, &str)> {
    let (meta, file) = line.split_once('\t')?;
    let mut meta = meta.split(' ');
    let entry = (meta.next()?.to_owned(), meta.next()?.to_owned());
    Some((entry, meta.next()?.parse().ok()?, file))
}

/// Runs a git command that prints a NUL-separated list (`-z`).
fn nul_list(top: &Path, args: &[&str]) -> Result<Vec<String>> {
    let out = ok(top, args)?;
    Ok(out
        .split('\0')
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

/// Runs `git -C <repo> <args>`: its exit code and stdout.
fn run(repo: &Path, args: &[&str]) -> Result<(i32, String)> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

/// Runs git and returns its trimmed stdout; fails with its stderr.
fn ok(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        anyhow::bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    struct Repo(TempDir);

    impl Repo {
        fn new(tag: &str) -> Repo {
            let r = Repo(TempDir::new(tag));
            r.git(&["init", "-q", "-b", "main"]);
            r.git(&["config", "user.name", "t"]);
            r.git(&["config", "user.email", "t@example.com"]);
            r.git(&["config", "commit.gpgsign", "false"]);
            r
        }
        fn git(&self, args: &[&str]) -> String {
            ok(self.0.path(), args).expect("git")
        }
        fn commit(&self, file: &str, body: &str, msg: &str) -> String {
            std::fs::write(self.0.path().join(file), body).expect("write");
            self.git(&["add", file]);
            self.git(&["commit", "-q", "-m", msg]);
            self.git(&["rev-parse", "HEAD"])
        }
        fn tip(&self, tag: &str, target: &str, tip: &str) -> Option<String> {
            absorbed_tip(self.0.path(), target, tip).unwrap_or_else(|e| panic!("{tag}: {e:#}"))
        }
    }

    /// main: base; parent: p1, p2 (squash-merged into main); child: c1 on p2.
    fn stack(tag: &str) -> (Repo, String, String) {
        let r = Repo::new(tag);
        r.commit("a.txt", "one\n", "base");
        r.commit("m.txt", "main side\n", "main work");
        r.git(&["checkout", "-q", "-b", "parent", "HEAD~1"]);
        r.commit("p.txt", "p1\n", "p1");
        let p2 = r.commit("p.txt", "p1\np2\n", "p2");
        r.git(&["checkout", "-q", "-b", "child"]);
        let c1 = r.commit("c.txt", "child\n", "c1");
        (r, p2, c1)
    }

    fn squash_parent(r: &Repo) {
        r.git(&["checkout", "-q", "main"]);
        r.git(&["merge", "-q", "--squash", "parent"]);
        r.git(&["commit", "-q", "-m", "squash parent"]);
    }

    #[test]
    fn finds_the_parent_tip_of_a_squash_merged_parent() {
        let (r, p2, _) = stack("absorb-parent");
        squash_parent(&r);
        assert_eq!(r.tip("parent", "main", "child"), Some(p2));
    }

    #[test]
    fn a_branch_squash_merged_whole_is_its_own_tip() {
        let (r, p2, _) = stack("absorb-whole");
        squash_parent(&r);
        assert_eq!(r.tip("whole", "main", "parent"), Some(p2));
    }

    #[test]
    fn nothing_absorbed_without_a_squash() {
        let (r, _, _) = stack("absorb-none");
        assert_eq!(r.tip("none", "main", "child"), None);
    }

    #[test]
    fn nothing_absorbed_when_target_changed_the_parent_lines_after_the_squash() {
        let (r, _, _) = stack("absorb-changed");
        squash_parent(&r);
        r.commit("p.txt", "p1\nchanged\n", "edit parent lines");
        assert_eq!(r.tip("changed", "main", "child"), None);
    }

    #[test]
    fn a_cherry_picked_single_commit_parent_is_left_to_the_rebase() {
        let r = Repo::new("absorb-cherry");
        r.commit("a.txt", "one\n", "base");
        r.git(&["checkout", "-q", "-b", "child"]);
        let p = r.commit("p.txt", "p\n", "parent");
        r.commit("c.txt", "c\n", "child");
        r.git(&["checkout", "-q", "main"]);
        r.git(&["cherry-pick", p.as_str()]);
        assert_eq!(r.tip("cherry", "main", "child"), None);
    }

    /// Shrunk case of `mod property`: c3 puts back what c2 changed, so its net
    /// change is c1's, which the squash of c1 and c2 holds. The undo is not in
    /// main, so neither c3 nor an empty commit on top of it is absorbed.
    #[test]
    fn a_later_undo_of_squashed_work_is_not_absorbed() {
        let r = Repo::new("absorb-undo");
        r.commit("a.txt", "a\n", "base a");
        r.commit("b.txt", "b\n", "base b");
        r.git(&["checkout", "-q", "-b", "child"]);
        r.commit("a.txt", "a1\n", "c1");
        let c2 = r.commit("b.txt", "b2\n", "c2");
        r.git(&["checkout", "-q", "main"]);
        r.git(&["merge", "-q", "--squash", c2.as_str()]);
        r.git(&["commit", "-q", "-m", "squash c1 and c2"]);
        r.git(&["checkout", "-q", "child"]);
        r.commit("b.txt", "b\n", "c3 undoes c2");
        assert_eq!(r.tip("undo", "main", "child"), Some(c2.clone()));
        r.git(&["commit", "-q", "--allow-empty", "-m", "c4 is empty"]);
        assert_eq!(r.tip("undo, empty", "main", "child"), Some(c2));
    }

    #[test]
    fn an_unknown_target_is_an_error_not_a_panic() {
        let (r, _, _) = stack("absorb-unknown");
        assert!(absorbed_tip(r.0.path(), "no-such-ref", "child").is_err());
    }
}

/// Generated histories against a model that knows which commits were squashed.
#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::io::Write;

    /// `cases` unless `PROPTEST_CASES` is set, which may also lower it.
    fn config(cases: u32) -> Config {
        let env = Config::default();
        Config {
            cases: if std::env::var_os("PROPTEST_CASES").is_some() {
                env.cases
            } else {
                cases
            },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// The branch uses the first three; `m` is only in the target.
    const FILES: [&str; 4] = ["a", "b", "c", "m"];

    /// A file is three slots, each holding a token.
    type Tree = BTreeMap<&'static str, [String; 3]>;

    #[derive(Debug, Clone)]
    enum Op {
        /// Gives a slot a new token; creates a missing file.
        Set(usize, usize),
        /// Puts a file back as it is in the base commit.
        Restore(usize),
        /// Puts back the tree before the previous commit.
        Undo,
        Empty,
        Remove(usize),
    }

    #[derive(Debug, Clone)]
    struct Case {
        branch: Vec<Op>,
        /// How many branch commits the target squash-merged; 0 is none.
        squashed: usize,
        /// The target takes the squash back.
        reverted: bool,
        /// Target edits (file, slot) before and after the squash.
        before: Option<(usize, usize)>,
        after: Vec<(usize, usize)>,
        style: usize,
    }

    fn cases() -> impl Strategy<Value = Case> {
        let op = prop_oneof![
            4 => (0usize..3, 0usize..3).prop_map(|(f, s)| Op::Set(f, s)),
            2 => (0usize..3).prop_map(Op::Restore),
            1 => Just(Op::Undo),
            1 => Just(Op::Empty),
            1 => (0usize..3).prop_map(Op::Remove),
        ];
        let edit = (0usize..4, 0usize..3);
        prop::collection::vec(op, 1..=5)
            .prop_flat_map(move |branch| {
                let n = branch.len();
                (
                    Just(branch),
                    0..=n,
                    prop::bool::weighted(0.2),
                    prop::option::of(edit.clone()),
                    prop::collection::vec(edit.clone(), 0..=2),
                    0usize..4,
                )
            })
            .prop_map(|(branch, squashed, reverted, before, after, style)| Case {
                branch,
                squashed,
                reverted: reverted && squashed > 0,
                before,
                after,
                style,
            })
    }

    /// Sets one slot to `token`. A missing file gets its other slots from the
    /// token too, so both sides never create the same content.
    fn set(tree: &mut Tree, file: usize, slot: usize, token: &str) {
        tree.entry(FILES[file])
            .or_insert_with(|| [0, 1, 2].map(|s| format!("{token}.{s}")))[slot] = token.into();
    }

    /// The trees of a case. `branch[0]` is the base, `branch[j]` is commit j.
    struct Model {
        branch: Vec<Tree>,
        target: Vec<Tree>,
    }

    impl Case {
        /// Tokens are unique per commit and side, so the target holds a branch
        /// change only through the squash.
        fn model(&self) -> Model {
            let base: Tree = ["a", "b"]
                .into_iter()
                .map(|f| (f, [0, 1, 2].map(|s| format!("base-{f}{s}"))))
                .collect();
            let mut branch = vec![base.clone()];
            for (i, op) in self.branch.iter().enumerate() {
                let mut t = branch[i].clone();
                match *op {
                    Op::Set(f, s) => set(&mut t, f, s, &format!("b{i}")),
                    Op::Restore(f) => match base.get(FILES[f]) {
                        Some(slots) => drop(t.insert(FILES[f], slots.clone())),
                        None => drop(t.remove(FILES[f])),
                    },
                    Op::Undo => t = branch[i.saturating_sub(1)].clone(),
                    Op::Empty => {}
                    Op::Remove(f) => drop(t.remove(FILES[f])),
                }
                branch.push(t);
            }

            let mut target = Vec::new();
            let mut t = base.clone();
            if let Some((f, s)) = self.before {
                set(&mut t, f, s, "t0");
                target.push(t.clone());
            }
            if self.squashed > 0 {
                let unsquashed = t.clone();
                squash(&mut t, &base, &branch[self.squashed]);
                target.push(t.clone());
                if self.reverted {
                    t = unsquashed;
                    target.push(t.clone());
                }
            }
            for (i, &(f, s)) in self.after.iter().enumerate() {
                set(&mut t, f, s, &format!("t{}", i + 1));
                target.push(t.clone());
            }
            Model { branch, target }
        }

        /// How many branch commits the target still holds.
        fn held(&self) -> usize {
            if self.reverted {
                0
            } else {
                self.squashed
            }
        }
    }

    /// Everything `from` changed since `base` takes `from`'s value. Done here
    /// because `git merge --squash` can conflict.
    fn squash(target: &mut Tree, base: &Tree, from: &Tree) {
        for f in FILES {
            match (base.get(f), from.get(f)) {
                (b, n) if b == n => {}
                (_, None) => drop(target.remove(f)),
                (Some(b), Some(n)) => {
                    let slots = target.entry(f).or_insert_with(|| b.clone());
                    for s in (0..3).filter(|&s| b[s] != n[s]) {
                        slots[s] = n[s].clone();
                    }
                }
                (None, Some(n)) => drop(target.insert(f, n.clone())),
            }
        }
    }

    /// Whether `later` has the base's value where `prefix` had changed it.
    fn restores(base: &Tree, prefix: &Tree, later: &Tree) -> bool {
        let slot = |t: &Tree, f: &str, s: usize| t.get(f).map(|x| x[s].clone());
        FILES.iter().any(|f| {
            (0..3).any(|s| {
                let b = slot(base, f, s);
                slot(prefix, f, s) != b && slot(later, f, s) == b
            })
        })
    }

    /// Style 0: fixed lines between the slots, so edits to different slots
    /// merge. 1: none, so they conflict. 2: also no final newline. 3: garbage
    /// bytes that git treats as binary.
    fn render(file: &str, slots: &[String; 3], style: usize) -> Vec<u8> {
        let mut out = Vec::new();
        if style == 3 {
            out.extend_from_slice(b"\0\xff\xfe");
        }
        for (s, token) in slots.iter().enumerate() {
            if style == 0 && s > 0 {
                for n in 0..4 {
                    out.extend_from_slice(format!("context {file} {s} {n}\n").as_bytes());
                }
            }
            out.extend_from_slice(token.as_bytes());
            out.push(b'\n');
        }
        if style == 2 {
            out.pop();
        }
        out
    }

    /// Builds the case with one `git fast-import`: branch `feat`, and `main`
    /// checked out. Returns the branch's commit ids, `ids[0]` being the base.
    fn build(dir: &Path, model: &Model, style: usize) -> Vec<String> {
        let mut input = Vec::new();
        let mut mark = 0;
        let mut commit = |branch: &str, from: Option<usize>, tree: &Tree| {
            mark += 1;
            let msg = format!("commit {mark}");
            let time = 1_700_000_000 + mark;
            input.extend_from_slice(
                format!(
                    "commit refs/heads/{branch}\nmark :{mark}\ncommitter t <t@example.com> {time} +0000\ndata {}\n{msg}\n",
                    msg.len()
                )
                .as_bytes(),
            );
            if let Some(from) = from {
                input.extend_from_slice(format!("from :{from}\n").as_bytes());
            }
            input.extend_from_slice(b"deleteall\n");
            for (file, slots) in tree {
                let body = render(file, slots, style);
                input.extend_from_slice(
                    format!("M 100644 inline {file}\ndata {}\n", body.len()).as_bytes(),
                );
                input.extend_from_slice(&body);
                input.push(b'\n');
            }
            input.push(b'\n');
            mark
        };
        let base = commit("main", None, &model.branch[0]);
        let mut tip = base;
        for tree in &model.branch[1..] {
            tip = commit("feat", Some(tip), tree);
        }
        let mut tip = base;
        for tree in &model.target {
            tip = commit("main", Some(tip), tree);
        }

        ok(dir, &["init", "-q", "-b", "main"]).expect("git init");
        let marks = dir.join(".git/marks");
        let mut child = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["fast-import", "--quiet"])
            .arg(format!("--export-marks={}", marks.display()))
            .stdin(Stdio::piped())
            .spawn()
            .expect("git fast-import");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(&input).expect("write to fast-import");
        drop(stdin);
        assert!(child.wait().expect("fast-import").success());
        ok(dir, &["reset", "-q", "--hard", "main"]).expect("git reset");

        let marks = std::fs::read_to_string(marks).expect("marks");
        let ids: BTreeMap<usize, String> = marks
            .lines()
            .filter_map(|l| l.strip_prefix(':')?.split_once(' '))
            .map(|(m, id)| (m.parse().expect("mark"), id.to_string()))
            .collect();
        (1..=model.branch.len()).map(|m| ids[&m].clone()).collect()
    }

    /// Refs, HEAD, index, config and worktree files. The files are read
    /// directly because `git status` may rewrite the index.
    fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        let refs = ok(dir, &["for-each-ref"]).expect("for-each-ref");
        out.insert("refs".into(), refs.into_bytes());
        for f in [".git/HEAD", ".git/index", ".git/config"] {
            out.insert(f.into(), std::fs::read(dir.join(f)).expect(f));
        }
        for entry in std::fs::read_dir(dir).expect("read_dir") {
            let entry = entry.expect("entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != ".git" {
                out.insert(
                    format!("worktree/{name}"),
                    std::fs::read(entry.path()).expect("worktree file"),
                );
            }
        }
        out
    }

    fn bump(n: &Cell<u32>, when: bool) {
        n.set(n.get() + u32::from(when));
    }

    /// Only commits of the squashed prefix are absorbed, and the walk changes
    /// nothing. Every case needs a real repository and dozens of git runs, so
    /// this is 128 cases, not 256; `PROPTEST_CASES` overrides it.
    #[test]
    fn only_squashed_commits_are_absorbed() {
        let [found, none_held, later_work, reverted, undone] = [const { Cell::new(0u32) }; 5];
        let config = config(128);
        let cases_run = config.cases;
        TestRunner::new(config)
            .run(&cases(), |case| {
                let model = case.model();
                let held = case.held();
                let tmp = TempDir::new("absorb-prop");
                let dir = tmp.path();
                let ids = build(dir, &model, case.style);
                std::fs::write(dir.join("a"), "dirty\n").expect("dirty a file");
                std::fs::write(dir.join("untracked"), "new\n").expect("add a file");

                let before = snapshot(dir);
                let got = absorbed_tip(dir, "main", "feat");
                prop_assert!(before == snapshot(dir), "the walk changed the repository");
                let got = match got {
                    Ok(got) => got,
                    Err(e) => return Err(TestCaseError::fail(format!("{e:#}"))),
                };

                let (base, prefix) = (&model.branch[0], &model.branch[held]);
                let later = &model.branch[held + 1..];
                let at = match &got {
                    None => None,
                    Some(p) => {
                        let at = ids.iter().position(|id| id == p);
                        prop_assert!(at.is_some(), "{p} is not a commit of the branch");
                        at
                    }
                };
                if let Some(j) = at {
                    prop_assert!(held > 0, "commit {j} absorbed, but nothing is squashed");
                    prop_assert!(j > 0, "the base is not a commit of the branch");
                    // A later commit with the very tree of the last squashed
                    // one (empty, or an edit and its undo) may be named:
                    // dropping up to it loses nothing.
                    prop_assert!(
                        j <= held || model.branch[j] == *prefix,
                        "commit {j} absorbed, but only {held} are squashed"
                    );
                }

                bump(&found, at.is_some_and(|j| j <= held));
                bump(&none_held, held == 0);
                bump(&later_work, held > 0 && later.iter().any(|t| t != prefix));
                bump(&reverted, case.reverted);
                bump(
                    &undone,
                    held > 0 && later.iter().any(|t| restores(base, prefix, t)),
                );
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));

        // The generator must reach each shape, or the property says nothing.
        let reach = [
            ("absorbed in the prefix", found.get(), 10),
            ("nothing held", none_held.get(), 22),
            ("later work", later_work.get(), 18),
            ("squash reverted", reverted.get(), 6),
            ("later undo of squashed work", undone.get(), 4),
        ];
        println!("{cases_run} cases: {reach:?}");
        if cases_run >= 128 {
            for (what, n, min) in reach {
                assert!(n >= min, "{what}: {n} cases, want at least {min}");
            }
        }
    }

    /// Any text as a revision is an answer or an error, never a panic, and an
    /// answer is a commit of `target..tip`. One repository serves all cases.
    #[test]
    fn garbage_revisions_never_panic() {
        let case = Case {
            branch: vec![Op::Set(0, 0), Op::Set(1, 0), Op::Set(2, 0)],
            squashed: 2,
            reverted: false,
            before: None,
            after: vec![(3, 0)],
            style: 0,
        };
        let tmp = TempDir::new("absorb-garbage");
        let dir = tmp.path();
        let ids = build(dir, &case.model(), case.style);
        let sha = (prop::sample::select(ids), 0usize..=40).prop_map(|(id, n)| id[..n].to_string());
        let fixed = prop::sample::select(vec![
            "",
            "--all",
            "-h",
            "--",
            "main..feat",
            "^feat",
            "feat^",
            "feat~9",
            "feat:a",
            "feat^{",
            "@{",
            "ma\0in",
            "\0",
            "main\n",
        ]);
        let rev = prop_oneof![
            4 => prop::sample::select(vec!["main", "feat", "HEAD"]).prop_map(String::from),
            2 => sha,
            2 => fixed.prop_map(String::from),
            1 => "\\PC{0,12}",
            1 => any::<String>(),
        ];
        let [some, answers, errors] = [const { Cell::new(0u32) }; 3];
        let config = config(256);
        let cases_run = config.cases;
        TestRunner::new(config)
            .run(&(rev.clone(), rev), |(target, tip)| {
                let got = absorbed_tip(dir, &target, &tip);
                bump(&answers, got.is_ok());
                bump(&errors, got.is_err());
                if let Ok(Some(p)) = got {
                    bump(&some, true);
                    let range = ok(dir, &["rev-list", &format!("{target}..{tip}")]);
                    let range = range.map_err(|e| TestCaseError::fail(format!("{e:#}")))?;
                    prop_assert!(range.lines().any(|id| id == p), "{p} not in the range");
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        println!("{cases_run} cases: {some:?} absorbed, {answers:?} answers, {errors:?} errors");
        if cases_run >= 128 {
            assert!(some.get() >= 5, "{some:?} absorbed");
            assert!(answers.get() >= 30, "{answers:?} answers");
            assert!(errors.get() >= 30, "{errors:?} errors");
        }
    }
}

/// [`longer_side`] on real merges: the clean case in both side orders, and one
/// test for every case that must stay a conflict.
#[cfg(test)]
mod longer {
    use super::*;
    use crate::test_support::TempDir;

    const FILE: &str = "src/ShareMenu.tsx";

    const BASE: &str = "\
import { Copy } from 'icons'
import { useState } from 'react'

export interface ShareMenuProps {
  url: string
  title?: string
}

export function ShareMenu({
  url,
  title,
}: ShareMenuProps) {
  const [open, setOpen] = useState(false)

  return (
    <Menu open={open} onOpenChange={setOpen}>
      <MenuContent className=\"w-40\">
        <MenuItem icon={<Copy />}>
          {open ? 'Copied' : 'Copy link'}
        </MenuItem>
      </MenuContent>
    </Menu>
  )
}
";

    /// `text` with each `from` (which it has once) replaced.
    fn edit(text: &str, edits: &[(&str, &str)]) -> String {
        let mut text = text.to_owned();
        for (from, to) in edits {
            assert_eq!(text.matches(from).count(), 1, "{from:?} in {text}");
            text = text.replace(from, to);
        }
        text
    }

    fn short() -> String {
        edit(
            BASE,
            &[
                (
                    "  title?: string\n",
                    "  title?: string\n  copyLabel?: string\n  extraItems?: ReactNode\n",
                ),
                (
                    "  title,\n",
                    "  title,\n  copyLabel = 'Copy link',\n  extraItems,\n",
                ),
                (
                    "        <MenuItem",
                    "        {extraItems}\n        <MenuItem",
                ),
                (": 'Copy link'}", ": copyLabel}"),
            ],
        )
    }

    /// Every edit of [`short`], and more between and after its lines.
    fn long() -> String {
        edit(
            &short(),
            &[
                ("import { useState", "import { useTheme } from 'themes'\nimport { useState"),
                ("  copyLabel?: string\n", "  copyLabel?: string\n  showMail?: boolean\n"),
                ("  extraItems,\n", "  showMail = false,\n  extraItems,\n"),
                ("  const [open", "  const theme = useTheme()\n  const [open"),
                ("w-40", "w-44"),
                (
                    "</MenuItem>\n",
                    "</MenuItem>\n        {showMail && (\n          <MenuItem theme={theme}>Mail</MenuItem>\n        )}\n",
                ),
            ],
        )
    }

    struct Repo(TempDir);

    impl Repo {
        /// `main` with `base`, and the branches `short` and `long` on it.
        fn new(tag: &str, file: &str, base: &str) -> Repo {
            let r = Repo(TempDir::new(tag));
            r.git(&["init", "-q", "-b", "main"]);
            r.git(&["config", "user.name", "t"]);
            r.git(&["config", "user.email", "t@example.com"]);
            r.git(&["config", "commit.gpgsign", "false"]);
            r.commit("README.md", "# menu\n");
            if !base.is_empty() {
                r.commit(file, base);
            }
            r.git(&["branch", "short"]);
            r.git(&["branch", "long"]);
            r
        }

        fn git(&self, args: &[&str]) -> String {
            ok(self.0.path(), args).expect("git")
        }

        fn commit(&self, file: &str, body: &str) {
            let path = self.0.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, body).expect("write");
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--allow-empty", "-m", "work"]);
        }

        fn commits(&self, branch: &str, file: &str, bodies: &[&str]) {
            self.git(&["checkout", "-q", branch]);
            for body in bodies {
                self.commit(file, body);
            }
        }

        /// Merges `long` and `short` in both orders and hands each answer to
        /// `check`, with the side that is `long`. Nothing may be written.
        fn both(&self, file: &str, check: impl Fn(Kept, Result<Longer, String>)) {
            for (ours, theirs, kept) in [
                ("long", "short", Kept::Ours),
                ("short", "long", Kept::Theirs),
            ] {
                self.git(&["checkout", "-q", ours]);
                let (code, out) =
                    run(self.0.path(), &["merge", "-q", "--no-edit", theirs]).expect("merge");
                assert_eq!(code, 1, "{file} conflicts: {out}");
                let state = || {
                    let file = std::fs::read(self.0.path().join(file)).ok();
                    (self.git(&["ls-files", "-s"]), file)
                };
                let before = state();
                check(kept, longer_side(self.0.path(), file));
                assert!(before == state(), "something was written");
                self.git(&["reset", "-q", "--hard"]);
            }
        }

        fn stays(&self, file: &str, why: &str) {
            self.both(file, |_, got| {
                let said = got.expect_err(&format!("{file} at {:?} stays", self.0.path()));
                assert!(said.contains(why), "want {why:?} in {said:?}");
            });
        }

        fn keeps_long(&self, file: &str) {
            let tip = self.git(&["rev-parse", "long"]);
            self.both(file, |kept, got| {
                let tip = tip.clone();
                assert_eq!(got, Ok(Longer { kept, tip }));
            });
        }
    }

    /// The usual case, with these versions of the shorter and longer side.
    fn menu(tag: &str, shorts: &[&str], longs: &[&str]) -> Repo {
        let r = Repo::new(tag, FILE, BASE);
        r.commits("short", FILE, shorts);
        r.commits("long", FILE, longs);
        r
    }

    #[test]
    fn the_longer_side_is_kept_in_both_orders() {
        menu("longer-clean", &[&short()], &[&long()]).keeps_long(FILE);
    }

    #[test]
    fn several_commits_that_never_had_the_extra_lines_are_fine() {
        let first = edit(BASE, &[("  title,\n", "  title,\n  extraItems,\n")]);
        menu("longer-steps", &[&first, &short()], &[&short(), &long()]).keeps_long(FILE);
    }

    #[test]
    fn an_extra_line_the_shorter_side_once_had_stays() {
        let had = edit(
            &short(),
            &[("  extraItems,\n", "  showMail = false,\n  extraItems,\n")],
        );
        menu("longer-had", &[&had, &short()], &[&long()])
            .stays(FILE, "once had one of the extra lines");
    }

    #[test]
    fn an_extra_line_on_a_side_branch_whose_merge_dropped_it_stays() {
        let r = menu("longer-dropped", &[&short()], &[&long()]);
        r.git(&["checkout", "-q", "-b", "side", "short"]);
        r.commit(FILE, &long());
        r.git(&["checkout", "-q", "short"]);
        r.git(&["merge", "-q", "-s", "ours", "--no-edit", "side"]);
        r.stays(FILE, "once had one of the extra lines");
    }

    /// The extra line came with a merge from main and left with the next one,
    /// so no commit of the branch itself added or removed it.
    #[test]
    fn an_extra_line_that_came_and_went_with_merges_stays() {
        let r = Repo::new("longer-merged", FILE, BASE);
        let mail = edit(BASE, &[("  title,\n", "  title,\n  showMail = false,\n")]);
        r.commits("main", FILE, &[&mail, BASE]);
        r.git(&["checkout", "-q", "short"]);
        r.commit("other.txt", "other\n");
        r.git(&["merge", "-q", "--no-edit", "main~1"]);
        r.git(&["merge", "-q", "--no-edit", "main"]);
        r.commit(FILE, &short());
        r.git(&["branch", "-f", "long", "main"]);
        r.commits("long", FILE, &[&long()]);
        r.stays(FILE, "once had one of the extra lines");
    }

    #[test]
    fn an_extra_line_the_shorter_side_deleted_from_the_base_stays() {
        let kept_both = edit(&long(), &[("  title,\n", "  url,\n  title,\n")]);
        let r = Repo::new(
            "longer-deleted",
            FILE,
            &edit(BASE, &[("  title,\n", "  url,\n  title,\n")]),
        );
        r.commits("short", FILE, &[&short()]);
        r.commits("long", FILE, &[&kept_both]);
        r.stays(FILE, "a line the other side deleted is still there");
    }

    #[test]
    fn a_line_the_shorter_side_deleted_that_is_elsewhere_in_the_longer_one_stays() {
        let base = edit(BASE, &[("  const [open", "  trace(url)\n  const [open")]);
        let moved = edit(&long(), &[("\n  return (", "  trace(url)\n\n  return (")]);
        let r = Repo::new("longer-moved", FILE, &base);
        r.commits("short", FILE, &[&short()]);
        r.commits("long", FILE, &[&moved]);
        r.stays(
            FILE,
            "a line the other side deleted is there in another place",
        );
    }

    #[test]
    fn a_line_the_shorter_side_deleted_and_put_back_stays() {
        let without = edit(BASE, &[("      <MenuContent className=\"w-40\">\n", "")]);
        menu("longer-back", &[&without, &short()], &[&long()])
            .stays(FILE, "put back a line that it deletes");
    }

    /// A function with these lines, split at the commas; an empty one is blank.
    fn body(lines: &str) -> String {
        let lines = lines.split_terminator(',');
        let lines: String = lines.map(|l| format!("  {l}\n")).collect();
        format!("function f() {{\n{lines}}}\n").replace("  \n", "\n")
    }

    /// The longer side may have replaced the line that the shorter one deleted.
    #[test]
    fn other_lines_where_the_shorter_side_deleted_one_stay() {
        let ts = |[base, short, long]: [&str; 3]| [body(base), body(short), body(long)];
        let imports = |head: &str, tail: &str| format!("{head}\n{}", body(tail));
        for (i, (name, versions)) in [
            (
                "a.ts",
                ts(["a(),old(),c()", "a(),c(),b()", "a(),fresh(),c(),x(),b()"]),
            ),
            // A blank line between the deletion and the new line, on each side.
            (
                "a.ts",
                ts(["a(),old(),,c()", "a(),,c(),b()", "a(),,fresh(),c(),x(),b()"]),
            ),
            (
                "a.ts",
                ts(["a(),,old(),c()", "a(),,c(),b()", "a(),fresh(),,c(),x(),b()"]),
            ),
            (
                "a.ts",
                ts([
                    "a(),old(),c()",
                    "a(),d(),c(),b()",
                    "a(),fresh(),d(),c(),x(),b()",
                ]),
            ),
            (
                "a.ts",
                [
                    imports("import a from 'a'", "c()"),
                    imports("import z from 'z'", "c(),b()"),
                    imports("import a2 from 'a'\nimport z from 'z'", "c(),x(),b()"),
                ],
            ),
            (
                "a.py",
                [
                    "def f():\n    a()\n    old()\n    c()\n",
                    "def f():\n    a()\n    c()\n    b()\n",
                    "def f():\n    a()\n    fresh()\n    c()\n    x()\n    b()\n",
                ]
                .map(str::to_owned),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let versions = [&versions[0], &versions[1], &versions[2]].map(String::as_str);
            file(&format!("cut-{i}"), name, versions)
                .stays(name, "other lines where the other side deleted one");
        }
    }

    #[test]
    fn the_same_deletion_on_both_sides_is_kept() {
        let versions = ["a(),old(),c()", "a(),c(),b()", "a(),c(),x(),b()"].map(body);
        let versions = [&versions[0], &versions[1], &versions[2]].map(String::as_str);
        file("cut-same", "a.ts", versions).keeps_long("a.ts");
    }

    #[test]
    fn an_extra_import_beside_an_extended_one_is_kept() {
        let versions = [
            "import { A } from 'a'\n",
            "import { A, B } from 'a'\n",
            "import { X } from 'x'\nimport { A, B } from 'a'\n",
        ]
        .map(|head| format!("{head}\na()\n"));
        let versions = [&versions[0], &versions[1], &versions[2]].map(String::as_str);
        file("cut-extended", "a.ts", versions).keeps_long("a.ts");
    }

    #[test]
    fn extended_lines() {
        for (from, to, want) in [
            ("import { A } from 'a'", "import { A, B } from 'a'", true),
            ("  f(a)", "  f(a, é)", true),
            ("  f(a)", "    f(a, b)", false),
            ("f(a, b)", "f(b, a, c)", false),
            ("old()", "x(old())", false),
            ("f(a)", "f(ab)", false),
            ("", "a", false),
        ] {
            assert_eq!(extends(from, to), want, "{from:?} to {to:?}");
        }
    }

    /// The shorter side's tip has the line as often as before, but elsewhere.
    #[test]
    fn an_extra_line_the_shorter_side_once_had_elsewhere_stays() {
        let had = "once had one of the extra lines";
        for (i, [then, tip, long]) in [
            [
                "a(),flush(),b()",
                "a(),b(),flush()",
                "a(),flush(),b(),flush()",
            ],
            [
                "a(),flush(),b(),d()",
                "a(),b(),d(),flush()",
                "a(),flush(),b(),d(),flush()",
            ],
        ]
        .map(|lines| lines.map(body))
        .iter()
        .enumerate()
        {
            let repo = |tag: &str, shorts: &[&str]| {
                let r = Repo::new(&format!("longer-{tag}-{i}"), "a.ts", &body("a()"));
                r.commits("short", "a.ts", shorts);
                r.commits("long", "a.ts", &[long]);
                r
            };
            repo("elsewhere", &[then, tip]).stays("a.ts", had);
            repo("only-there", &[tip]).keeps_long("a.ts");

            let r = repo("elsewhere-side", &[tip]);
            r.git(&["checkout", "-q", "-b", "side", "main"]);
            r.commit("a.ts", then);
            r.git(&["checkout", "-q", "short"]);
            r.git(&["merge", "-q", "-s", "ours", "--no-edit", "side"]);
            r.stays("a.ts", had);
        }
    }

    /// Only the longer side replaces the first `flush()`. The shorter one moved
    /// it away and back, and always had two.
    #[test]
    fn a_line_the_shorter_side_moved_away_and_back_stays() {
        let [base, away, short, long] = [
            "flush(),a(),c(),flush(),d()",
            "a(),c(),flush(),d(),flush()",
            "flush(),a(),c(),flush(),d(),b()",
            "y(),a(),c(),flush(),d(),x(),b()",
        ]
        .map(body);
        let repo = |tag: &str, shorts: &[&str]| {
            let r = Repo::new(&format!("longer-{tag}"), "a.ts", &base);
            r.commits("short", "a.ts", shorts);
            r.commits("long", "a.ts", &[&long]);
            r
        };
        repo("moved-back", &[&away, &short]).stays("a.ts", "put back a line that it deletes");
        repo("not-moved", &[&short]).keeps_long("a.ts");
    }

    /// The first commit has the extra line in another form.
    #[test]
    fn an_extra_line_the_shorter_side_once_had_laid_out_differently_stays() {
        let go = |lines: &str| {
            format!(
                "package a\n\ntype T struct {{\n\tURL string\n\n{lines}\tExtraItems string\n}}\n"
            )
        };
        let go_base = "package a\n\ntype T struct {\n\tURL string\n}\n".to_owned();
        let ts = |lines: &str| format!("f()\n{lines}");
        let had = |line: &str| edit(&short(), &[("  extraItems,\n", line)]);
        let prop = edit(
            &short(),
            &[(
                "  extraItems?: ReactNode\n",
                "  showMail?: boolean;\n  extraItems?: ReactNode\n",
            )],
        );
        let menu = |had: String| [BASE.to_owned(), had, short(), long()];
        for (tag, name, [base, had, short, long]) in [
            (
                "spaces",
                "a.go",
                [
                    go_base,
                    go("\tMail bool\n"),
                    go(""),
                    go("\tMail       bool\n"),
                ],
            ),
            (
                "comma",
                FILE,
                menu(had("  extraItems,\n  showMail = false\n")),
            ),
            ("semicolon", FILE, menu(prop)),
            (
                "in-a-line",
                "a.ts",
                [
                    ts(""),
                    ts("export { a, mail }\n"),
                    ts("export {\n  a,\n}\n"),
                    ts("export {\n  a,\n  mail,\n}\n"),
                ],
            ),
            // The way Prettier wraps a call, and an object type.
            (
                "wrapped",
                "a.ts",
                [
                    "a()",
                    "a(),b(\n    x;\n    y;\n  )",
                    "a(),c()",
                    "a(),b(x; y),c()",
                ]
                .map(|lines| body(lines).replace(';', ",")),
            ),
            (
                "wrapped-type",
                "a.ts",
                [
                    ts(""),
                    ts("type P = {\n  a: A;\n  b: B;\n}\n"),
                    ts("c()\n"),
                    ts("type P = { a: A; b: B }\nc()\n"),
                ],
            ),
            (
                "quotes",
                "a.ts",
                ["a()", "a(),b(\"x\")", "a(),c()", "a(),b('x'),c()"].map(body),
            ),
            // The tip has `mail` as often, but in a call: in other lines than
            // the list, and in the same ones.
            (
                "used-instead",
                "a.ts",
                [
                    ts("g()\n"),
                    ts("export { a, mail }\ng()\n"),
                    ts("export {\n  a,\n}\ng()\nuse(mail)\n"),
                    ts("export {\n  a,\n  mail,\n}\ng()\nuse(mail)\n"),
                ],
            ),
            (
                "used-beside",
                "a.ts",
                [
                    ts(""),
                    ts("export { a, mail }\n"),
                    ts("export {\n  a,\n}\nuse(mail)\n"),
                    ts("export {\n  a,\n  mail,\n}\nuse(mail)\n"),
                ],
            ),
            // The commit after it only puts a line into the call.
            (
                "parted",
                "a.ts",
                [
                    "a()",
                    "a(),b(\n    x;\n    y;\n  )",
                    "a(),b(\n    x;\n    z;\n    y;\n  ),c(b(x; y))",
                    "a(),b(\n    x;\n    z;\n    y;\n  ),b(x; y),c(b(x; y))",
                ]
                .map(|lines| body(lines).replace(';', ",")),
            ),
            // git sees `b()` as the line that moved.
            (
                "beside",
                "a.ts",
                [
                    "a()",
                    "a(),flush(x),g(),h(),b()",
                    "a(),b(),flush(x),g(),h()",
                    "a(),flush( x ),b(),flush(x),g(),h()",
                ]
                .map(body),
            ),
            (
                "moved",
                "a.ts",
                [
                    "a()",
                    "a(),flush(x),b()",
                    "a(),b(),flush(x)",
                    "a(),flush( x ),b(),flush(x)",
                ]
                .map(body),
            ),
        ] {
            let repo = |tag: &str, shorts: &[&str]| {
                let r = Repo::new(&format!("longer-form-{tag}"), name, &base);
                r.commits("short", name, shorts);
                r.commits("long", name, &[&long]);
                r
            };
            repo(tag, &[&had, &short]).stays(name, "once had one of the extra lines");
            repo(&format!("{tag}-not"), &[&short]).keeps_long(name);
        }
    }

    /// Only the longer side removes `old(x)`. The shorter one had it in another
    /// form in between.
    #[test]
    fn a_line_the_shorter_side_laid_out_differently_and_put_back_stays() {
        let [base, short, long] = ["old(x),c()", "old(x),c(),b()", "y(),c(),z(),b()"].map(body);
        for (i, form) in ["old( x ),c()", "old(x);,c()"].map(body).iter().enumerate() {
            let r = Repo::new(&format!("longer-reformed-{i}"), "a.ts", &base);
            r.commits("short", "a.ts", &[form, &short]);
            r.commits("long", "a.ts", &[&long]);
            r.stays("a.ts", "put back a line that it deletes");
        }
        file("reformed-not", "a.ts", [&base, &short, &long]).keeps_long("a.ts");
    }

    /// The longer side turns `x` into `!x` in the condition that the shared
    /// `b()` is under. Its extra `c()` makes git conflict.
    #[test]
    fn an_edited_condition_around_a_shared_line_stays() {
        let ts = |lines: &str| format!("function f(x: boolean) {{\n{lines}}}\n");
        let jsx = |lines: &str| format!("const m = (\n  <A>\n{lines}  </A>\n)\n");
        let block = "in another block";
        for (i, (name, text, from, to, why)) in [
            (
                "a.ts",
                ts("  if (\n    x\n  ) {\n    a()\n@  }\n"),
                "    x\n",
                "    !x\n",
                block,
            ),
            (
                "a.ts",
                ts("  if (\n    x\n  ) {\n    d()\n  } else {\n    a()\n@  }\n"),
                "    x\n",
                "    !x\n",
                block,
            ),
            (
                "a.ts",
                ts("  if (\n    x\n  ) {\n    d()\n  }\n  // no\n  else {\n    a()\n@  }\n"),
                "    x\n",
                "    !x\n",
                block,
            ),
            (
                "a.tsx",
                jsx("    {a(\n      x\n    ) ? (\n      <D />\n    ) : (\n      <>\n        <E />\n@      </>\n    )}\n"),
                "      x\n",
                "      !x\n",
                block,
            ),
            (
                "a.tsx",
                jsx("    {a(\n      x\n    ) && (\n      <>\n        <E />\n@      </>\n    )}\n"),
                "      x\n",
                "      !x\n",
                block,
            ),
            // The rest of the head is indented like the body.
            (
                "a.py",
                "def f(x):\n    if (y\n        and x\n        and z):\n        a()\n@".to_owned(),
                "and x",
                "and not x",
                block,
            ),
            (
                "a.py",
                "def f(x):\n    if (\n        x\n    ):\n        d()\n    else:\n        a()\n@".to_owned(),
                "        x\n",
                "        not x\n",
                block,
            ),
            (
                "a.go",
                "package a\n\nfunc f(x bool) {\n\tif y(a,\n\t\tx,\n\t\tz) {\n\t\ta()\n@\t}\n}\n".to_owned(),
                "\t\tx,",
                "\t\t!x,",
                block,
            ),
            // A head on one line is an extra line that opens a block.
            (
                "a.ts",
                ts("  if (x) {\n    d()\n  } else {\n    a()\n@  }\n"),
                "(x) {",
                "(!x) {",
                "open or close a block",
            ),
            (
                "a.tsx",
                jsx("    {open ? (\n      <D />\n    ) : (\n      <>\n        <E />\n@      </>\n    )}\n"),
                "{open ?",
                "{!open ?",
                "open or close a block",
            ),
            (
                "a.py",
                "def f(x):\n    if x:\n        d()\n    else:\n        a()\n@".to_owned(),
                "if x:",
                "if not x:",
                "take over the line after",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let (pad, [b, c]) = match name {
                "a.tsx" => ("        ", ["<B />", "<C />"]),
                "a.ts" => ("    ", ["b()", "c()"]),
                "a.go" => ("\t\t", ["b()", "c()"]),
                _ => ("        ", ["b()", "c()"]),
            };
            let base = text.replace('@', "");
            let short = text.replace('@', &format!("{pad}{b}\n"));
            let long = text.replace('@', &format!("{pad}{c}\n{pad}{b}\n"));
            let edited = edit(&long, &[(from, to)]);
            file(&format!("head-{i}"), name, [&base, &short, &edited]).stays(name, why);
            file(&format!("head-{i}-same"), name, [&base, &short, &long]).keeps_long(name);
        }
    }

    /// The condition has no extra line, but the branch before the shared one has.
    #[test]
    fn an_edited_branch_before_a_shared_one_stays() {
        let text = |d: &str, b: &str| {
            format!("function f(x) {{\n  if (x) {{\n    {d}\n  }} else {{\n    a()\n{b}  }}\n}}\n")
        };
        let versions = [
            text("d()", ""),
            text("d()", "    b()\n"),
            text("e()", "    c()\n    b()\n"),
        ];
        let [base, short, long] = &versions;
        file("branch", "a.ts", [base, short, long]).stays("a.ts", "in another block");
    }

    /// New parameters above the end of the list change no line of the body.
    #[test]
    fn an_extra_parameter_above_a_shared_line_is_kept() {
        let text = |a: &str, b: &str| {
            format!("export function X({{\n  url,\n{a}}}: Props) {{\n  a()\n{b}}}\n")
        };
        let versions = [
            text("", ""),
            text("", "  b()\n"),
            text("  mail,\n", "  c()\n  b()\n"),
        ];
        let [base, short, long] = &versions;
        file("parameter", "a.tsx", [base, short, long]).keeps_long("a.tsx");
    }

    #[test]
    fn keys() {
        for (line, want) in [
            ("", &[][..]),
            (";", &[";"]),
            (",;", &[","]),
            ("a,;", &["a"]),
            ("  Mail \t bool", &["Mail", "bool"]),
            ("é ,", &["é"]),
            ("f( é );", &["f", "(", "é", ")"]),
            ("f([a, b,],);", &["f", "(", "[", "a", ",", "b", "]", ")"]),
            ("{ a; }", &["{", "a", "}"]),
            ("), b", &[")", ",", "b"]),
            ("\"a\"", &["'", "a", "'"]),
        ] {
            assert_eq!(key(line), want, "{line:?}");
        }
    }

    #[test]
    fn keys_inside_a_text() {
        let keys: [&[&str]; 3] = [&["é"], &["f", "(", "x", ")"], &["x"]];
        let got = inside(&["f(é, x)", "", "f(", "  x,", ")", "f("], &keys);
        let want = [
            (keys[0], [0, 0]),
            (keys[2], [0, 0]),
            (keys[1], [2, 4]),
            (keys[2], [3, 3]),
        ];
        assert_eq!(got, want);
        assert!(inside(&[], &keys).is_empty());
    }

    #[test]
    fn untouched_lines() {
        let map = [Some(0), Some(1), Some(3), None];
        for (lines, want) in [
            ([0, 0], true),
            ([0, 1], true),
            ([1, 2], false),
            ([2, 3], false),
            ([3, 3], false),
            ([2, 4], false),
        ] {
            assert_eq!(untouched(&map, lines), want, "{lines:?}");
        }
    }

    #[test]
    fn heads() {
        for (text, want) in [
            ("} else {", &[][..]),
            ("a()\nb()", &[]),
            ("if (\n  x\n) {\n  a()\n\n} else {", &[2, 0]),
            ("if (x) {\n}\n// é\nelse {", &[1, 0]),
            ("  a()\n}", &[]),
            ("if x:\n  a()\nelif y:\n  b()\nelse:", &[2, 0]),
            ("  a (\nb\n  )", &[]),
            // Tabs and spaces are mixed.
            ("\tif (x) {\n    a()\n\t}", &[]),
            ("\tif (x) {\n\t    a()\n\t}", &[0]),
        ] {
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(head(&lines, lines.len() - 1), want, "{text}");
        }
        assert!(head(&[], 0).is_empty());
    }

    #[test]
    fn a_change_the_longer_side_lacks_stays() {
        let more = [
            ("line", ("  extraItems,\n", "  extraItems,\n  size,\n")),
            ("deletion", ("  url: string\n", "")),
            ("edit", (": copyLabel}", ": copyLabel.trim()}")),
        ];
        for (what, change) in more {
            menu(
                &format!("longer-lacks-{what}"),
                &[&edit(&short(), &[change])],
                &[&long()],
            )
            .stays(FILE, "neither side holds every change of the other");
        }
    }

    #[test]
    fn a_shared_line_at_another_place_stays() {
        let moved = edit(
            &long(),
            &[
                ("        {extraItems}\n", ""),
                (
                    "      </MenuContent>",
                    "        {extraItems}\n      </MenuContent>",
                ),
            ],
        );
        menu("longer-place", &[&short()], &[&moved]).stays(FILE, "is missing or elsewhere");
    }

    /// `audit()` is in `save` on the shorter side and in `load` on the longer.
    #[test]
    fn a_new_def_that_takes_over_the_shorter_sides_line_stays() {
        let base = "def save(x):\n    write(x)\n";
        let short = "def save(x):\n    write(x)\n    audit()\n";
        for (tag, head) in [("def", "def load(x):"), ("class", "class Load:")] {
            let long = format!("def save(x):\n    write(x)\n\n{head}\n    audit()\n");
            let r = Repo::new(&format!("longer-{tag}"), "a.py", base);
            r.commits("short", "a.py", &[short]);
            r.commits("long", "a.py", &[&long]);
            r.stays("a.py", "may take over a line the other side added");
        }
    }

    #[test]
    fn extra_lines_that_open_a_block_around_a_shared_line_stay() {
        let wrapped = edit(
            &long(),
            &[(
                "        {extraItems}\n",
                "        {showMail && (\n        {extraItems}\n        )}\n",
            )],
        );
        menu("longer-block", &[&short()], &[&wrapped]).stays(FILE, "open or close a block");
    }

    #[test]
    fn a_shorter_side_that_only_deletes_stays() {
        let without = edit(BASE, &[("  title,\n", "")]);
        let more = edit(BASE, &[("  title,\n", "  size,\n")]);
        menu("longer-deletes", &[&without], &[&more]).stays(FILE, "added no line to look for");
    }

    #[test]
    fn a_file_that_is_not_in_the_base_stays() {
        let r = Repo::new("longer-new", FILE, "");
        r.commits("short", FILE, &[&short()]);
        r.commits("long", FILE, &[&long()]);
        r.stays(FILE, "does not have the file");
    }

    #[test]
    fn a_file_the_shorter_side_deleted_and_added_again_stays() {
        let r = Repo::new("longer-again", FILE, BASE);
        r.git(&["checkout", "-q", "short"]);
        r.git(&["rm", "-q", FILE]);
        r.git(&["commit", "-q", "-m", "gone"]);
        r.commit(FILE, &short());
        r.commits("long", FILE, &[&long()]);
        r.stays(FILE, "added, deleted or renamed the file");
    }

    #[test]
    fn a_file_the_shorter_side_renamed_stays() {
        let r = Repo::new("longer-renamed", FILE, BASE);
        r.git(&["checkout", "-q", "short"]);
        r.git(&["mv", FILE, "src/Menu.tsx"]);
        r.commit("src/Menu.tsx", &short());
        r.commits("long", FILE, &[&long()]);
        r.stays("src/Menu.tsx", "the branches' own versions");
    }

    #[test]
    fn a_changed_file_mode_stays() {
        let r = menu("longer-mode", &[&short()], &[&long()]);
        for branch in ["short", "long"] {
            r.git(&["checkout", "-q", branch]);
            r.git(&["update-index", "--chmod=+x", FILE]);
            r.git(&["commit", "-q", "-m", "mode"]);
            r.git(&["reset", "-q", "--hard"]);
        }
        r.stays(FILE, "its file mode changed");
    }

    #[test]
    fn more_commits_than_the_walk_reads_stay() {
        let bodies: Vec<String> = (0..MAX_ABSORB_WALK)
            .map(|n| edit(BASE, &[("  title,\n", &format!("  title,\n  step{n},\n"))]))
            .collect();
        let short = short();
        let mut shorts: Vec<&str> = bodies.iter().map(String::as_str).collect();
        shorts.push(&short);
        menu("longer-many", &shorts, &[&long()]).stays(FILE, "in more than 200 commits");
    }

    #[test]
    fn a_shallow_clone_stays() {
        let r = menu("longer-shallow", &[&short()], &[&long()]);
        let root = r.git(&["rev-parse", "main"]);
        std::fs::write(r.0.path().join(".git/shallow"), format!("{root}\n")).expect("shallow");
        r.stays(FILE, "the clone is shallow");
    }

    #[test]
    fn a_missing_version_of_the_history_stays() {
        let step = edit(BASE, &[("  title,\n", "  title,\n  step,\n")]);
        let r = menu("longer-missing", &[&step, &short()], &[&long()]);
        let id = r.git(&["rev-parse", &format!("short~1:{FILE}")]);
        let object =
            r.0.path()
                .join(".git/objects")
                .join(&id[..2])
                .join(&id[2..]);
        std::fs::remove_file(object).expect("a loose object");
        r.stays(FILE, "can't read its history");
    }

    #[test]
    fn a_binary_or_non_utf8_version_stays() {
        for (tag, junk) in [("nul", &b"\0\n"[..]), ("latin", &b"\xe9\n"[..])] {
            let r = Repo::new(&format!("longer-{tag}"), "a.txt", "a\nb\n");
            for (branch, body) in [("short", "a\nx\nb\n"), ("long", "a\nx\ny\nb\n")] {
                r.git(&["checkout", "-q", branch]);
                std::fs::write(r.0.path().join("a.txt"), [body.as_bytes(), junk].concat())
                    .expect("write");
                r.git(&["commit", "-q", "-am", "work"]);
            }
            r.both("a.txt", |_, got| {
                let said = got.expect_err("stays a conflict");
                assert!(
                    said.contains("is binary") || said.contains("is not UTF-8"),
                    "{said}"
                );
            });
        }
    }

    #[test]
    fn no_merge_in_progress_stays() {
        let r = menu("longer-idle", &[&short()], &[&long()]);
        let said = longer_side(r.0.path(), FILE).expect_err("no merge");
        assert!(said.contains("no `git merge` is in progress"), "{said}");
    }

    /// `file` with these versions, one commit each.
    fn file(tag: &str, file: &str, [base, short, long]: [&str; 3]) -> Repo {
        let r = Repo::new(&format!("longer-{tag}"), file, base);
        r.commits("short", file, &[short]);
        r.commits("long", file, &[long]);
        r
    }

    /// `y = 2` is in table `a` on the shorter side and in `b` on the longer.
    #[test]
    fn a_section_header_above_a_shared_line_stays() {
        for name in ["a.toml", "a.ini", "a.unknown"] {
            let versions = [
                "[a]\nx = 1\n",
                "[a]\nx = 1\ny = 2\n",
                "[a]\nx = 1\n[b]\ny = 2\n",
            ];
            file(&format!("section-{name}"), name, versions).stays(name, "this kind of file");
        }
    }

    #[test]
    fn a_heading_above_a_shared_line_stays() {
        let versions = [
            "# Setup\n\nInstall it.\n",
            "# Setup\n\nInstall it.\nRestart the server.\n",
            "# Setup\n\nInstall it.\n# Removal\nRestart the server.\n",
        ];
        file("heading", "a.md", versions).stays("a.md", "this kind of file");
    }

    #[test]
    fn a_compile_condition_on_a_shared_line_stays() {
        let c = [
            "int a;\n",
            "int a;\nint b;\n",
            "int a;\n#ifdef X\nint b;\n#endif\n",
        ];
        file("ifdef", "a.c", c).stays("a.c", "this kind of file");
        let rust = [
            "fn a() {}\n",
            "fn a() {}\nfn b() {}\n",
            "fn a() {}\n#[cfg(test)]\nfn b() {}\n",
        ];
        file("cfg", "a.rs", rust).stays("a.rs", "this kind of file");
    }

    /// The wrapper is not indented, so only the tags show it.
    #[test]
    fn a_jsx_tag_around_a_shared_line_stays() {
        for (tag, above, below, why) in [
            (
                "show",
                "<Show when={showMail}>",
                "</Show>",
                "close a JSX tag",
            ),
            ("fragment", "<>", "</>", "close a JSX tag"),
            (
                "decoy",
                "<Show when={showMail}>",
                "<Show/></Show>",
                "close a JSX tag",
            ),
            (
                "reopened",
                "</MenuContent><MenuContent side=\"top\">",
                "<Mail />",
                "close a JSX tag",
            ),
        ] {
            let wrapped = format!("        {above}\n        {{extraItems}}\n        {below}\n");
            // The edit of the line above would be in one run with the tag.
            let changes = [("        {extraItems}\n", &wrapped[..]), ("w-44", "w-40")];
            let wrapped = edit(&long(), &changes);
            menu(&format!("longer-jsx-{tag}"), &[&short()], &[&wrapped]).stays(FILE, why);
        }
    }

    /// The opening tag alone, with the closing one in the place of a line.
    #[test]
    fn extra_lines_that_need_each_other_to_parse_stay() {
        let base = "export const a = (\n  <A>\n    <B />\n  </A>\n)\n";
        let short = "export const a = (\n  <A>\n    <B />\n    {c}\n  </A>\n)\n";
        let long =
            "export const a = (\n  <A>\n    <B />\n    <D>\n    {c}\n    <E></E></D>\n  </A>\n)\n";
        file("pieces", "a.tsx", [base, short, long]).stays("a.tsx", "close a JSX tag");
        // `</D>` is in the run that opens another `D`, so the names agree.
        let long = "export const a = (\n  <A>\n    <B />\n    <D>\n    {c}\n    <E>{<D>\n    </D>}\n    </E>\n    </D>\n  </A>\n)\n";
        file("pieces-2", "a.tsx", [base, short, long]).stays("a.tsx", "close a JSX tag");
        let long = "export const a = (\n  <A>\n    <B />\n    <D>\n    {c}\n  </A>\n)\n";
        file("pieces-3", "a.tsx", [base, short, long]).stays("a.tsx", "does not parse");
    }

    #[test]
    fn a_python_branch_or_decorator_above_a_shared_line_stays() {
        // The first lines are only there to make git conflict.
        let base = "v = 1\nu()\nif a:\n    b()\n";
        let short = "v = 1\nw = 1\nu()\nif a:\n    b()\n    audit()\n";
        for (tag, branch, why) in [
            ("else", "    x()\nelse:\n", "take over the line after"),
            ("else-2", "    x()\nelse:\n    y()\n", "another block"),
        ] {
            let long = edit(
                short,
                &[
                    ("w = 1\n", "z = 1\nw = 1\n"),
                    ("if a:\n", &format!("if a:\n{branch}")),
                ],
            );
            file(tag, "a.py", [base, short, &long]).stays("a.py", why);
        }

        let base = "def a():\n    pass\n";
        let short = "def a():\n    pass\ndef b():\n    pass\n";
        let long = "def a():\n    pass\n@cache\ndef b():\n    pass\n";
        file("decorator", "a.py", [base, short, long]).stays("a.py", "take over the line after");
    }

    #[test]
    fn a_condition_or_case_above_a_shared_statement_stays() {
        let base = "function f(kind: string, showMail: boolean) {\n  a()\n}\n";
        let short = "function f(kind: string, showMail: boolean) {\n  a()\n  b()\n}\n";
        let long =
            "function f(kind: string, showMail: boolean) {\n  a()\n  if (showMail)\n  b()\n}\n";
        file("if", "a.ts", [base, short, long]).stays("a.ts", "take over the line after");
        file("if-tsx", "a.tsx", [base, short, long]).stays("a.tsx", "take over the line after");

        let base = "switch (kind) {\n  case 'a':\n    a()\n}\n";
        let short = "switch (kind) {\n  case 'a':\n    a()\n    b()\n}\n";
        let long = "switch (kind) {\n  case 'a':\n    a()\n    case 'b':\n    b()\n}\n";
        file("case", "a.ts", [base, short, long]).stays("a.ts", "take over the line after");
    }

    /// The shorter side adds a line that applies to the next one, and the
    /// longer side has another line between the two.
    #[test]
    fn an_extra_line_after_one_that_applies_to_the_next_stays() {
        let ts = "function f(x: number) {\n  z()\n";
        let js = "function f(x) {\n  z()\n";
        let py = "def f(x):\n    z()\n";
        let go = "package a\n\nfunc f(x int) {\n\tz()\n}\n\n";
        for (i, (name, head, governor, extra, governed, tail)) in [
            ("a.ts", ts, "  if (x)\n", "  b()\n", "  a()\n", "}\n"),
            ("a.js", js, "  if (x)\n", "  b()\n", "  a()\n", "}\n"),
            ("a.ts", ts, "  if (x)\n\n", "  b()\n", "  a()\n", "}\n"),
            (
                "a.ts",
                ts,
                "  if (\n    x\n  )\n",
                "  b()\n",
                "  a()\n",
                "}\n",
            ),
            ("a.ts", ts, "  while (x)\n", "  b()\n", "  a()\n", "}\n"),
            (
                "a.ts",
                ts,
                "  for (const y of x)\n",
                "  b()\n",
                "  a()\n",
                "}\n",
            ),
            (
                "a.ts",
                ts,
                "  if (x) {\n    c()\n  } else\n",
                "  b()\n",
                "  a()\n",
                "}\n",
            ),
            (
                "a.ts",
                ts,
                "  // @ts-expect-error\n",
                "  b()\n",
                "  a()\n",
                "}\n",
            ),
            (
                "a.ts",
                ts,
                "  /* eslint-disable-next-line */\n",
                "  b()\n",
                "  a()\n",
                "}\n",
            ),
            ("a.ts", ts, "  const y =\n", "  b()\n", "  a()\n", "}\n"),
            // The extra line goes on with the shared statement.
            ("a.ts", ts, "  c()\n", "  .b()\n", "  a()\n", "}\n"),
            (
                "a.py",
                py,
                "    # noqa: F821\n",
                "    b()\n",
                "    a()\n",
                "",
            ),
            (
                "a.go",
                go,
                "//go:noinline\n",
                "func b() {}\n\n",
                "func a() {}\n",
                "",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let base = format!("{head}{tail}");
            let short = format!("{head}{governor}{governed}{tail}");
            let long = format!("{head}{governor}{extra}{governed}{tail}");
            let r = file(&format!("applies-{i}"), name, [&base, &short, &long]);
            r.stays(name, "the one it applies to");
        }
        // The comment is in the base, and only the line under it is new.
        let base = "// @ts-expect-error\nz()\n";
        let short = "// @ts-expect-error\na()\nz()\n";
        let long = "// @ts-expect-error\nb()\na()\nz()\n";
        file("applies-base", "a.ts", [base, short, long]).stays("a.ts", "the one it applies to");
    }

    /// `c` is a prop of `Menu` on the shorter side and of `Foo` on the longer.
    #[test]
    fn a_jsx_tag_split_around_a_shared_attribute_stays() {
        let head = "export const m = (\n  <>\n    <Menu\n      a\n";
        for (i, (extra, tail)) in [
            ("      />\n      <Foo\n", "    />\n  </>\n)\n"),
            ("      b />\n      <Foo\n", "    />\n  </>\n)\n"),
            ("      /><Foo\n", "    />\n  </>\n)\n"),
            ("      ></Menu>\n      <Menu\n", "    ></Menu>\n  </>\n)\n"),
        ]
        .into_iter()
        .enumerate()
        {
            for name in ["a.tsx", "a.jsx"] {
                let parts = [head, extra, "      c\n", tail];
                let r = grown(&format!("split-{i}-{name}"), name, parts);
                r.both(name, |_, got| {
                    let said = got.expect_err(extra);
                    let split = said.contains("only one end of a tag");
                    assert!(split || said.contains("close a JSX tag"), "{said}");
                });
            }
        }
        // The same with type arguments.
        let parts = [
            "type T = P<\n  Q<\n    A\n",
            "    >,\n    Q<\n",
            "    | C\n",
            "  >\n>\n",
        ];
        grown("split-type", "a.ts", parts).stays("a.ts", "only one end of a tag");
    }

    /// Versions of `head`, some lines and `tail`: the shorter side adds `shared`
    /// after `last`, the longer one `extra` and `shared`.
    fn grown(tag: &str, name: &str, [head, extra, shared, tail]: [&str; 4]) -> Repo {
        let versions =
            ["", shared, &format!("{extra}{shared}")].map(|added| format!("{head}{added}{tail}"));
        file(tag, name, [&versions[0], &versions[1], &versions[2]])
    }

    #[test]
    fn an_extra_member_that_renumbers_a_shared_one_stays() {
        let go = "package a\n\nconst (\n\tA = iota\n\tB\n";
        let go_func = "package a\n\nfunc f() {\n\tconst (\n\t\tA = iota\n\t\tB\n";
        let py = "class E(Enum):\n    A = auto()\n    B = auto()\n";
        for (i, (name, parts)) in [
            (
                "a.ts",
                ["enum E {\n  A,\n  B,\n", "  X = 9,\n", "  C,\n", "}\n"],
            ),
            (
                "a.ts",
                ["enum E {\n  A,\n  B,\n", "  X,\n", "  C,\n", "}\n"],
            ),
            (
                "a.tsx",
                [
                    "export const enum E {\n  A,\n",
                    "  X,\n",
                    "  C = A | 4,\n",
                    "}\n",
                ],
            ),
            (
                "a.ts",
                [
                    "namespace N {\n  export enum E {\n    A,\n",
                    "    X,\n",
                    "    C,\n",
                    "  }\n}\n",
                ],
            ),
            ("a.go", [go, "\tX = 9\n", "\tC\n", ")\n"]),
            ("a.go", [go, "\tX\n", "\tC\n", ")\n"]),
            ("a.go", [go, "\t_\n", "\tC\n", ")\n"]),
            (
                "a.go",
                [
                    "package a\n\nconst (\n\tA = 1\n",
                    "\tX = 9\n",
                    "\tC\n",
                    ")\n",
                ],
            ),
            (
                "a.go",
                [go_func, "\t\tX = 9\n", "\t\tC\n", "\t)\n\tg(A, B)\n}\n"],
            ),
            ("a.py", [py, "    X = auto()\n", "    C = auto()\n", ""]),
        ]
        .into_iter()
        .enumerate()
        {
            grown(&format!("number-{i}"), name, parts).stays(name, "may change the number");
        }
        // The extra member is further up than the shared one.
        let base = "enum E {\n  A,\n  B,\n}\n";
        let short = "enum E {\n  A,\n  B,\n  C,\n}\n";
        let long = "enum E {\n  A,\n  X,\n  B,\n  C,\n  D,\n}\n";
        file("number-up", "a.ts", [base, short, long]).stays("a.ts", "may change the number");
    }

    #[test]
    fn an_exit_above_a_shared_statement_stays() {
        let ts = "function f(x: number) {\n  a()\n";
        let ts_loop = "function f(x: number[]) {\n  for (const y of x) {\n    a()\n";
        let py = "def f(x):\n    a()\n";
        let py_loop = "def f(x):\n    for y in x:\n        a()\n";
        let go = "package a\n\nfunc f(x int) {\n\ta()\n";
        let go_loop = "package a\n\nfunc f() {\n\tfor {\n\t\ta()\n";
        for (i, (name, parts)) in [
            ("a.ts", [ts, "  return 1\n", "  b()\n", "}\n"]),
            ("a.tsx", [ts, "  throw new E()\n", "  b()\n", "}\n"]),
            (
                "a.js",
                ["function f(x) {\n  a()\n", "  return\n", "  b()\n", "}\n"],
            ),
            ("a.ts", [ts, "  if (x) return\n", "  b()\n", "}\n"]),
            (
                "a.ts",
                [ts, "  if (x) {\n    return 1\n  }\n", "  b()\n", "}\n"],
            ),
            ("a.ts", [ts, "  process.exit(1)\n", "  b()\n", "}\n"]),
            ("a.ts", [ts_loop, "    break\n", "    b()\n", "  }\n}\n"]),
            ("a.ts", [ts_loop, "    continue\n", "    b()\n", "  }\n}\n"]),
            ("a.ts", ["a()\n", "throw new E()\n", "b()\n", ""]),
            ("a.py", [py, "    return 1\n", "    b()\n", ""]),
            ("a.py", [py, "    raise E()\n", "    b()\n", ""]),
            ("a.py", [py_loop, "        break\n", "        b()\n", ""]),
            ("a.py", [py_loop, "        continue\n", "        b()\n", ""]),
            ("a.py", ["a()\n", "raise E()\n", "b()\n", ""]),
            ("a.go", [go, "\treturn\n", "\tb()\n", "}\n"]),
            ("a.go", [go, "\tpanic(x)\n", "\tb()\n", "}\n"]),
            ("a.go", [go_loop, "\t\tbreak\n", "\t\tb()\n", "\t}\n}\n"]),
            ("a.go", [go_loop, "\t\tcontinue\n", "\t\tb()\n", "\t}\n}\n"]),
        ]
        .into_iter()
        .enumerate()
        {
            // A bare `return` is refused as a word that takes the next line.
            let why = if parts[1].trim().ends_with("return") {
                "may take over the line after"
            } else {
                "may end the code"
            };
            grown(&format!("exit-{i}"), name, parts).stays(name, why);
        }
        // The exit is further up than the shared line.
        let base = "def f(x):\n    a()\n    c()\n";
        let short = "def f(x):\n    a()\n    c()\n    b()\n";
        let long = "def f(x):\n    a()\n    return 1\n    c()\n    b()\n    d()\n";
        file("exit-up", "a.py", [base, short, long]).stays("a.py", "may end the code");
    }

    #[test]
    fn an_extra_line_that_shifts_a_shared_argument_stays() {
        for (i, (name, parts)) in [
            (
                "a.ts",
                ["function f(\n  a: A,\n", "  x: X,\n", "  c: C,\n", ") {}\n"],
            ),
            ("a.ts", ["go(\n  a,\n", "  x,\n", "  c,\n", ")\n"]),
            ("a.ts", ["const l = [\n  a,\n", "  x,\n", "  c,\n", "]\n"]),
            ("a.ts", ["go(\n  '{',\n", "  x,\n", "  c,\n", ")\n"]),
            (
                "a.ts",
                ["type T = P<\n  A,\n", "  X,\n", "  C,\n", "  D\n>\n"],
            ),
            (
                "a.py",
                ["def f(\n    a,\n", "    x,\n", "    c,\n", "):\n    pass\n"],
            ),
            ("a.py", ["t = (\n    a,\n", "    x,\n", "    c,\n", ")\n"]),
            (
                "a.go",
                [
                    "package a\n\nvar l = []T{\n\ta,\n",
                    "\tx,\n",
                    "\tc,\n",
                    "}\n",
                ],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            grown(&format!("shift-{i}"), name, parts).stays(name, "may shift the position");
        }
    }

    #[test]
    fn an_extra_line_before_a_directive_or_docstring_stays() {
        for (i, (name, parts)) in [
            (
                "a.tsx",
                ["", "import a from 'a';\n", "'use client'\n", "b()\n"],
            ),
            (
                "a.py",
                [
                    "def f():\n",
                    "    a()\n",
                    "    \"\"\"Doc.\"\"\"\n",
                    "    b()\n",
                ],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            grown(&format!("first-{i}"), name, parts).stays(name, "directive or docstring");
        }
    }

    /// What looks like the cases above but does not change the shared line.
    #[test]
    fn extra_lines_that_change_no_shared_line_are_kept() {
        for (i, (name, parts)) in [
            // The exit is below the shared line, or in another function.
            (
                "a.ts",
                [
                    "function f() {\n  a()\n",
                    "  c()\n",
                    "  b()\n",
                    "  return 1\n}\n",
                ],
            ),
            (
                "a.ts",
                [
                    "a()\n",
                    "function g() {\n  return 1\n}\n",
                    "function f() {\n  b()\n}\n",
                    "",
                ],
            ),
            // Another prop of the same tag.
            (
                "a.tsx",
                [
                    "const m = (\n  <Menu\n    a\n",
                    "    b={(x) => x > 1}\n",
                    "    c\n",
                    "  />\n)\n",
                ],
            ),
            // Names, not positions.
            (
                "a.ts",
                ["const o = {\n  a: 1,\n", "  x: 2,\n", "  c: 3,\n", "}\n"],
            ),
            (
                "a.py",
                ["from m import (\n    a,\n", "    x,\n", "    c,\n", ")\n"],
            ),
            (
                "a.go",
                [
                    "package a\n\nvar t = T{\n\tA: 1,\n",
                    "\tX: 2,\n",
                    "\tC: 3,\n",
                    "}\n",
                ],
            ),
            // Each constant has its own value.
            (
                "a.go",
                [
                    "package a\n\nconst (\n\tA = 1\n",
                    "\tX = 9\n",
                    "\tC = 3\n",
                    ")\n",
                ],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            grown(&format!("fine-{i}"), name, parts).keeps_long(name);
        }
        // The shared line above opens a block, or is a whole call.
        for (tag, above) in [
            ("opens", "  g(() => {\n"),
            ("call", "  g(() => {\n    h(\n      1\n    )\n"),
        ] {
            let base = "function f() {\n  a()\n}\n";
            let with =
                |extra: &str| format!("function f() {{\n  a()\n{above}{extra}    b()\n  }})\n}}\n");
            let (short, long) = (with(""), with("    c()\n"));
            file(&format!("fine-{tag}"), "a.ts", [base, &short, &long]).keeps_long("a.ts");
        }
    }

    #[test]
    fn a_shared_line_in_another_definition_stays() {
        // Nothing is indented, so only the entity's name tells.
        let base = "class\nA\nextends B {\na = 1\n}\n";
        let short = "class\nA\nextends B {\na = 1\nb = 2\n}\n";
        let long = "class\nZ\nextends B {\na = 1\nc = 3\nb = 2\n}\n";
        file("definition", "a.ts", [base, short, long]).stays("a.ts", "another definition");
    }

    #[test]
    fn more_places_than_are_read_stay() {
        let list = |line: &dyn Fn(usize) -> String| {
            let lines: String = (0..=MAX_RUNS).map(line).collect();
            format!("x = [\n{lines}]\n")
        };
        let versions = [
            list(&|i| format!("    {i},\n")),
            list(&|i| format!("    {i},\n    a{i},\n")),
            list(&|i| format!("    {i},\n    b{i},\n    a{i},\n")),
        ];
        let [base, short, long] = &versions;
        file("places", "a.py", [base, short, long]).stays("a.py", "in more than 64 places");
    }

    #[test]
    fn a_version_that_does_not_parse_stays() {
        let versions = [
            "x = = 1\na()\n",
            "x = = 1\na()\nb()\n",
            "x = = 1\na()\nc()\nb()\n",
        ];
        file("syntax", "a.py", versions).stays("a.py", "a version of it does not parse");
    }

    #[test]
    fn python_and_go_files_are_kept_too() {
        let versions = [
            "def save(x):\n    write(x)\n",
            "def save(x):\n    write(x)\n    audit(x)\n",
            "def save(x):\n    write(x)\n    flush(x)\n    audit(x)\n",
        ];
        file("python", "a.py", versions).keeps_long("a.py");
        let versions = [
            "package a\n\nfunc save(x int) {\n\twrite(x)\n}\n",
            "package a\n\nfunc save(x int) {\n\twrite(x)\n\taudit(x)\n}\n",
            "package a\n\nfunc save(x int) {\n\twrite(x)\n\tflush(x)\n\taudit(x)\n}\n",
        ];
        file("go", "a.go", versions).keeps_long("a.go");
    }

    #[test]
    fn foreign_closing_tags() {
        for (text, want) in [
            ("", false),
            ("é <Ünit>ß</Ünit>", false),
            ("<A><B /></A>", false),
            ("<A.b x={() => 1}>{a > b}</A.b>", false),
            ("<List<Item> x></List>", false),
            ("<></>", false),
            ("< A >\n< / A >", false),
            ("</A>", true),
            ("</>", true),
            ("<A/></A>", true),
            ("<A x={y > 1} />\n</A>", true),
            ("<List<Item> />\n</List>", true),
            ("</A><A>", true),
            ("<A></B>", true),
            ("<A><B></A></B>", true),
            // Not tags, or not sure to be.
            ("f<A>()}</A><A>{(", true),
            ("'<A>'</A>", true),
            ("/* <A> */</A>", true),
            ("// <A>\n</A>", true),
            ("a <", false),
        ] {
            assert_eq!(closes_foreign_tag(text), want, "{text}");
        }
    }

    #[test]
    fn split_angles() {
        for (text, want) in [
            ("", false),
            ("é <Ünit a=\">\">ß</Ünit>", false),
            ("<A x={y > 1} f={() => 1} />", false),
            ("<>Don't</>", false),
            ("const m = new Map<string, () => void>()", false),
            ("const b = a > 1 && c < 2 || d >= 3 || e <= 4", false),
            ("const b = (a << 2) + (a >> 1) + (a >>> 1)", false),
            ("b={(x) => x}", false),
            ("/>", true),
            (">", true),
            ("b />", true),
            ("b={1}>", true),
            ("<Foo", true),
            ("  < Foo", true),
            ("/>\n<Foo", true),
            ("<A />\n/>\n<A", true),
            ("<A b=\"", true),
            ("(<A)", true),
        ] {
            assert_eq!(splits_angles(text), want, "{text}");
        }
    }

    #[test]
    fn governing_lines() {
        let (ts, py) = (Language::TypeScript, Language::Python);
        for (lang, above, next, want) in [
            (ts, "", "b()", false),
            (ts, "a()\n\n", "b()", false),
            (ts, "f(\n  a\n)", "b()", false),
            (ts, "f(() => {\n  if (a) b()\n})", "b()", false),
            (ts, "if (x)\n  a()", "b()", false),
            (ts, "if (x) {", "b()", false),
            (ts, "a,", "b,", false),
            (ts, "if (x)", "b()", true),
            (ts, "f(() => {\n  if (\n    s === ')'\n  )", "b()", true),
            (ts, "f(() => {\n  if (a &&\n    s === ')')", "b()", true),
            (ts, "@Component({\n  a: 1,\n})", "b()", true),
            (ts, "// see {", "b()", true),
            (ts, "a", ".b()", true),
            (py, "if x:", "b()", false),
            (py, "# note:", "b()", true),
        ] {
            let lines: Vec<&str> = above.lines().collect();
            assert_eq!(governs(lang, &lines, next), want, "{above} | {next}");
        }
    }

    #[test]
    fn loose_ends() {
        let ts = Language::TypeScript;
        for (lang, text, want) in [
            (ts, "", false),
            (ts, "\n  \n", false),
            (ts, "const ü = 'é'", false),
            (ts, "é…", true),
            (ts, "  showMail = false,", false),
            (ts, "const theme = useTheme()", false),
            (ts, "{showMail && (\n  <Mail />\n)}", false),
            (ts, "if (a) {\n  b()\n}", false),
            (ts, "if (a)\n\n", true),
            (ts, "if (\n  a\n)", true),
            (ts, "if (a) {\n} else if (b)", true),
            (ts, "a(); while (f(b))", true),
            (ts, "for await (const a of b)", true),
            (ts, "else", true),
            (ts, "a = () =>", true),
            (ts, "a =", true),
            (ts, "a // note", true),
            (ts, "/* note */", true),
            (ts, "@Input()", true),
            (ts, "@Component(\n  a,\n)", true),
            (ts, "export default", true),
            (ts, "export", true),
            (ts, "defaults", false),
            (ts, "case 'b':\n  a()", true),
            (ts, "default :\n  a()", true),
            (ts, "defaultValue: 1,", false),
            (Language::Python, "a()  # note", true),
            (Language::Python, "@cache", true),
            (Language::Python, "case 1:\n    a()", true),
            (Language::Go, "//go:embed a.txt", true),
            (Language::Go, "case 1:\n\ta()", true),
        ] {
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(loose_end(lang, &lines), want, "{text}");
        }
    }

    #[test]
    fn continued_lines() {
        for (text, next, want) in [
            ("", ".b()", false),
            ("a", "é()", false),
            ("a", "<Mail />", false),
            ("a", "{extraItems}", false),
            ("a", "  .b()", true),
            ("a", "(b)", true),
            ("a", "? b", true),
            ("}", "else {", true),
            ("a()", "elif b:", true),
            ("a()", "elsewhere()", false),
            ("'a'", "f'b'", true),
            ("'a',", "'b',", false),
        ] {
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(continues(&lines, next), want, "{text} | {next}");
        }
    }

    #[test]
    fn parents() {
        for (lines, want) in [
            (&["a", "  b", "", "  c"][..], Ok(Some(0))),
            (&["é", "ß"], Ok(None)),
            (&["a", "\tb", "  c"], Err(())),
            (&["\ta", "    b"], Err(())),
        ] {
            assert_eq!(parent(lines, lines.len() - 1), want, "{lines:?}");
        }
    }

    #[test]
    fn hunk_ranges() {
        for (text, want) in [
            ("3", Some(2..3)),
            ("3,2", Some(2..4)),
            ("3,0", Some(3..3)),
            ("0,0", Some(0..0)),
            ("0,1", None),
            ("x", None),
            ("18446744073709551615,2", None),
            ("18446744073709551616,1", None),
        ] {
            assert_eq!(hunk_range(text), want, "{text}");
        }
    }

    #[test]
    fn balance() {
        for (text, want) in [
            ("f(a[1], {b})", true),
            ("f(\n)", true),
            (")(", false),
            ("(]", false),
            ("if (x) {", false),
            ("/* note", false),
            ("/* note */", true),
            ("`a", false),
            ("\"\"\"doc", false),
            ("'''doc'''", true),
        ] {
            assert_eq!(balanced(&[text]), want, "{text}");
        }
    }
}
