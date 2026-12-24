//! Which side's new changelog entries go first, learned from the repo's own
//! past merges (bead yonk-qb11, a follow-up of yonk-slg.66).
//!
//! Where both sides added entries at the same place, the three versions
//! can't say whose go first: click and express put the merging branch's
//! (ours) first; typeorm picks either (5 merges ours first, 8 theirs first).
//! So when a changelog merge would come out differently under the two
//! orders, the merge driver looks at the last [`LOOKBACK`] merges reachable
//! from `HEAD` that changed the same file, replays each one's changelog merge
//! in both orders, and counts which one the person who merged wrote. Theirs
//! first wins only with strictly more votes; anything else (no history, a
//! tie, no git) keeps ours first, the default.
//!
//! Two new release headings at the same place are not a side-order
//! question: the core merge puts the higher version first under either
//! order (yonk-c0tl), so such a merge neither triggers the learning nor
//! counts as a vote.
//!
//! Cheap on the hot path: nothing runs unless the file is a changelog whose
//! merge both orders resolve cleanly to different texts, and then the answer
//! is cached in the git dir (`yonk/changelog-order`), keyed by the list of
//! past merges, so a repeated merge costs one `git log`. Offline: git only.
//! `git config merge.yonk.changelogOrder ours|theirs` fixes the order
//! instead (`learn`, the default, learns it).
//!
//! `yonk preview` and `yonk check --pr` merge in memory without checking
//! out the branch merged into, so they learn from that commit's past merges
//! instead of `HEAD`'s ([`order_at`], bead yonk-72w9).
//!
//! `yonk bench` replays each merge through this driver in a worktree at the
//! merge's first parent, so its learning sees only merges older than the
//! one replayed. The bench's in-process merges only ask clean or conflict,
//! which the order never changes (yonk-slg.66).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use yonk_core::line::DiffAlgorithm;
use yonk_core::structured::changelog::{self, with_side_order, SideOrder};
use yonk_core::structured::{self, Format, Structured};

use crate::gitread;

/// How many past merges of the file the learning reads, newest first.
///
/// Tuned on the public bench (yonk-a3ln, re-measured in yonk-0oo90,
/// docs/BENCHMARK.md): replaying every changelog merge of click, express and
/// typeorm with the order learned at its first parent, 1 to 5 merges let a
/// lone theirs-first vote flip click's next merges (5 wrong of 13 against 1).
/// From 10 up, click and express get the same answers from every window;
/// typeorm, which has no habit, gets 7 wrong of 13 with 10 or 20 merges and 6
/// with 40 or more. 20 bounds the `git log` and blob reads on a cache miss.
pub const LOOKBACK: usize = 20;

/// The git config key that fixes the order (`ours`, `theirs` or `learn`).
pub const CONFIG_KEY: &str = "merge.yonk.changelogOrder";

/// The line diff the merge driver runs (`git merge`'s histogram).
const DIFF: DiffAlgorithm = DiffAlgorithm::Histogram;

/// Cache entries kept in the git dir.
const CACHE_LINES: usize = 32;

/// The votes of a repo's past merges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Learned {
    pub order: SideOrder,
    /// Past merges written ours first, and theirs first.
    pub ours_first: usize,
    pub theirs_first: usize,
}

impl Learned {
    fn from_votes(ours_first: usize, theirs_first: usize) -> Learned {
        Learned {
            order: decide(ours_first, theirs_first),
            ours_first,
            theirs_first,
        }
    }
}

/// Theirs first only with strictly more votes: a tie or no vote keeps the
/// default.
pub fn decide(ours_first: usize, theirs_first: usize) -> SideOrder {
    if theirs_first > ours_first {
        SideOrder::TheirsFirst
    } else {
        SideOrder::OursFirst
    }
}

/// The changelog merge of `base`, `ours` and `theirs` in both orders (ours
/// first, theirs first), when both are clean and differ: the only case the
/// order decides anything. `None` for every other merge.
pub fn both_orders(base: &str, ours: &str, theirs: &str) -> Option<(String, String)> {
    let run = |order| with_side_order(order, || changelog::merge_with(base, ours, theirs, DIFF));
    let Structured::Clean(a) = run(SideOrder::OursFirst) else {
        return None;
    };
    let Structured::Clean(z) = run(SideOrder::TheirsFirst) else {
        return None;
    };
    (a != z).then_some((a, z))
}

/// Which order a past merge's person wrote (`merged`), or `None` when the
/// order didn't matter or can't be told. An exact match decides. Else the
/// first line where the two orders differ (ours' entry against theirs')
/// decides by which comes first in `merged`, so other edits the person made
/// don't hide it. Every other place where the orders differ must then agree:
/// a merge that interleaves the two sides' entries, or puts ours first in one
/// section and theirs first in another, is no vote. Only non-blank lines that
/// occur once are looked up.
pub fn past_order(base: &str, ours: &str, theirs: &str, merged: &str) -> Option<SideOrder> {
    let (a, z) = both_orders(base, ours, theirs)?;
    if merged == a {
        return Some(SideOrder::OursFirst);
    }
    if merged == z {
        return Some(SideOrder::TheirsFirst);
    }
    let (in_merged, in_a) = (single_lines(merged), single_lines(&a));
    let at = |line: &str| -> Option<usize> {
        in_a.get(line).copied().flatten()?;
        in_merged.get(line).copied().flatten()
    };
    let (la, lz) = a.lines().zip(z.lines()).find(|(x, y)| x != y)?;
    let order = if at(la)? < at(lz)? {
        SideOrder::OursFirst
    } else {
        SideOrder::TheirsFirst
    };
    let text = |s| -> Vec<&str> { str::lines(s).filter(|l| !l.trim().is_empty()).collect() };
    every_place_agrees(&text(&a), &text(&z), order, at).then_some(order)
}

/// The non-blank lines of `text`, each with its line number, or `None` when
/// it occurs more than once.
fn single_lines(text: &str) -> HashMap<&str, Option<usize>> {
    let mut lines = HashMap::new();
    for (i, l) in text.lines().enumerate() {
        if !l.trim().is_empty() {
            lines.entry(l).and_modify(|n| *n = None).or_insert(Some(i));
        }
    }
    lines
}

/// Whether the past merge, where `at` finds a line, has the two sides' blocks
/// in `order` at every place where `a` (ours first) and `z` (theirs first)
/// differ. `false` when a difference is not two swapped blocks. A place with
/// a block `at` finds nothing of says nothing.
fn every_place_agrees(
    a: &[&str],
    z: &[&str],
    order: SideOrder,
    at: impl Fn(&str) -> Option<usize>,
) -> bool {
    let (mut a, mut z) = (a, z);
    while let (Some(x), Some(y)) = (a.first(), z.first()) {
        if x == y {
            (a, z) = (&a[1..], &z[1..]);
            continue;
        }
        let (Some(n), Some(m)) = (a.iter().position(|l| l == y), z.iter().position(|l| l == x))
        else {
            return false;
        };
        let ((ours, rest_a), (theirs, rest_z)) = (a.split_at(n), z.split_at(m));
        if !rest_a.starts_with(theirs) || !rest_z.starts_with(ours) {
            return false;
        }
        let (first, second) = match order {
            SideOrder::OursFirst => (ours, theirs),
            SideOrder::TheirsFirst => (theirs, ours),
        };
        let last_of_first = first.iter().filter_map(|l| at(l)).max();
        let first_of_second = second.iter().filter_map(|l| at(l)).min();
        if let (Some(f), Some(s)) = (last_of_first, first_of_second) {
            if f > s {
                return false;
            }
        }
        (a, z) = (&rest_a[m..], &rest_z[n..]);
    }
    a.is_empty() && z.is_empty()
}

/// The order the merge driver uses for `path` (git's `%P`, relative to the
/// top of the work tree `repo`): ours first unless the file is a changelog
/// whose merge the order changes, and then the configured or learned order.
/// Never fails: any git error keeps ours first. A theirs-first choice is
/// noted on stderr.
pub fn driver_order(
    repo: &Path,
    path: Option<&Path>,
    base: &str,
    ours: &str,
    theirs: &str,
) -> SideOrder {
    let Some(path) = path else {
        return SideOrder::OursFirst;
    };
    let (order, learned) = choose(repo, "HEAD", path, base, ours, theirs);
    if let Some(l) = learned.filter(|l| l.order == SideOrder::TheirsFirst) {
        eprintln!(
            "yonk: {}: theirs' new entries first, as in {} of {} past merges ({CONFIG_KEY})",
            path.display(),
            l.theirs_first,
            l.ours_first + l.theirs_first
        );
    }
    order
}

/// The order the merge driver would use for `path` when merging into the
/// commit `rev` (`HEAD` once checked out), learned from the merges reachable
/// from `rev` rather than from `HEAD`: `yonk preview` and `yonk check --pr`
/// merge in memory without checking anything out (bead yonk-72w9). Quiet,
/// and like [`driver_order`] never fails.
pub fn order_at(
    repo: &Path,
    rev: &str,
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
) -> SideOrder {
    choose(repo, rev, path, base, ours, theirs).0
}

/// [`driver_order`] and [`order_at`]: the order, and the votes when it was
/// learned.
fn choose(
    repo: &Path,
    rev: &str,
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
) -> (SideOrder, Option<Learned>) {
    if structured::format_for(path) != Some(Format::Changelog)
        || both_orders(base, ours, theirs).is_none()
    {
        return (SideOrder::OursFirst, None);
    }
    match configured(repo) {
        Some(Some(order)) => return (order, None),
        Some(None) => {}
        None => return (SideOrder::OursFirst, None),
    }
    match learn_at(repo, rev, path) {
        Ok(Some(l)) => (l.order, Some(l)),
        _ => (SideOrder::OursFirst, None),
    }
}

/// `merge.yonk.changelogOrder`: `Some(Some(order))` fixed, `Some(None)` to
/// learn (unset or `learn`), `None` for an unknown value (reported; ours
/// first).
fn configured(repo: &Path) -> Option<Option<SideOrder>> {
    let value = gitread::git(repo, &["config", "--get", CONFIG_KEY]).unwrap_or_default();
    match parse_config(&value) {
        Ok(v) => Some(v),
        Err(()) => {
            eprintln!(
                "yonk merge: unknown {CONFIG_KEY} {:?}, using ours",
                value.trim()
            );
            None
        }
    }
}

/// A `merge.yonk.changelogOrder` value: `Ok(None)` means learn.
fn parse_config(value: &str) -> Result<Option<SideOrder>, ()> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "learn" => Ok(None),
        "ours" => Ok(Some(SideOrder::OursFirst)),
        "theirs" => Ok(Some(SideOrder::TheirsFirst)),
        _ => Err(()),
    }
}

/// The order of `path`'s last [`LOOKBACK`] merges reachable from `rev`
/// (`HEAD` for the driver) in `repo`, from the cache when those merges were
/// already counted. `None` when the path can't be passed to git or `rev`
/// could be read as an option.
pub fn learn_at(repo: &Path, rev: &str, path: &Path) -> Result<Option<Learned>> {
    let Some(p) = path.to_str().filter(|p| !p.contains('\n') && !p.is_empty()) else {
        return Ok(None);
    };
    if rev.is_empty() || rev.starts_with('-') {
        return Ok(None);
    }
    let n = LOOKBACK.to_string();
    let log = gitread::git(
        repo,
        &[
            "--literal-pathspecs",
            "log",
            "--merges",
            "--no-show-signature",
            "-n",
            &n,
            "--format=%H %P",
            rev,
            "--",
            p,
        ],
    )?;
    let key = cache_key(p, &log);
    let cache = gitread::git(repo, &["rev-parse", "--absolute-git-dir"])
        .ok()
        .map(|d| PathBuf::from(d.trim()).join("yonk").join("changelog-order"));
    let cached = cache
        .as_deref()
        .and_then(|c| std::fs::read_to_string(c).ok());
    if let Some(hit) = cached.as_deref().and_then(|t| cache_lookup(t, &key)) {
        return Ok(Some(hit));
    }
    let (mut ours, mut theirs) = (0, 0);
    for merge in log.lines().filter_map(parse_merge) {
        match vote(repo, p, merge) {
            Some(SideOrder::OursFirst) => ours += 1,
            Some(SideOrder::TheirsFirst) => theirs += 1,
            None => {}
        }
    }
    let learned = Learned::from_votes(ours, theirs);
    if let Some(c) = &cache {
        let _ = cache_store(c, cached.as_deref().unwrap_or(""), &key, learned);
    }
    Ok(Some(learned))
}

/// `<commit> <parent1> <parent2>` from `git log --format=%H %P`; octopus
/// merges are skipped.
fn parse_merge(line: &str) -> Option<[&str; 3]> {
    let mut ids = line.split_whitespace();
    let m = [ids.next()?, ids.next()?, ids.next()?];
    ids.next().is_none().then_some(m)
}

/// The order one past merge of `path` used, read from git. Any git
/// failure (no merge base in a shallow clone, a side without the file)
/// skips the merge.
fn vote(repo: &Path, path: &str, merge: [&str; 3]) -> Option<SideOrder> {
    let [base, ours, theirs, merged] = versions(repo, path, merge)?;
    past_order(&base, &ours, &theirs, &merged)
}

/// Base, ours, theirs and the result of one past merge of `path`.
fn versions(repo: &Path, path: &str, [commit, p1, p2]: [&str; 3]) -> Option<[String; 4]> {
    let mb = gitread::git(repo, &["merge-base", p1, p2]).ok()?;
    let base = mb.split_whitespace().next()?;
    let specs = [base, p1, p2, commit].map(|rev| format!("{rev}:{path}"));
    let refs: Vec<&str> = specs.iter().map(String::as_str).collect();
    let blobs = gitread::cat_blobs(repo, &refs).ok()?;
    // Cloned, not taken: the base can be one of the parents (same key).
    let text = |i: usize| blobs.get(refs[i]).cloned().flatten();
    // Both sides adding the file: an empty base.
    let b = text(0).unwrap_or_default();
    Some([b, text(1)?, text(2)?, text(3)?])
}

/// FNV-1a of the path and the list of past merges: stable across builds.
fn cache_key(path: &str, log: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.bytes().chain([0]).chain(log.bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// A cache line is `<key> <ours votes> <theirs votes>`.
fn cache_lookup(text: &str, key: &str) -> Option<Learned> {
    text.lines().rev().find_map(|l| {
        let mut f = l.split(' ');
        if f.next()? != key {
            return None;
        }
        let ours = f.next()?.parse().ok()?;
        let theirs = f.next()?.parse().ok()?;
        f.next()
            .is_none()
            .then(|| Learned::from_votes(ours, theirs))
    })
}

/// Append `key`'s votes to the cache, keeping the last [`CACHE_LINES`]
/// lines; written to a temp file and renamed, so a reader never sees half.
fn cache_store(file: &Path, old: &str, key: &str, l: Learned) -> Result<()> {
    let lines: Vec<&str> = old.lines().filter(|x| !x.starts_with(key)).collect();
    let mut text = String::new();
    for line in &lines[lines.len().saturating_sub(CACHE_LINES - 1)..] {
        text.push_str(line);
        text.push('\n');
    }
    let _ = writeln!(text, "{key} {} {}", l.ours_first, l.theirs_first);
    let dir = file.parent().context("cache path has no parent")?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("changelog-order.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// Changelog repos for the tests here and in `preview` and `check_cmd`.
#[cfg(test)]
pub(crate) mod fixture {
    use crate::test_support::TempDir;
    use std::path::Path;
    use std::process::Command;

    pub const BASE: &str = "# Changelog\n\n## Unreleased\n\n- old entry\n";

    pub fn side(entry: &str) -> String {
        BASE.replace(
            "## Unreleased\n\n",
            &format!("## Unreleased\n\n- {entry}\n"),
        )
    }

    pub fn merged(first: &str, second: &str) -> String {
        BASE.replace(
            "## Unreleased\n\n",
            &format!("## Unreleased\n\n- {first}\n- {second}\n"),
        )
    }

    /// A repo whose changelog merges were written `theirs_first` times
    /// theirs first and `ours_first` times ours first.
    pub fn repo(tag: &str, ours_first: usize, theirs_first: usize) -> TempDir {
        let dir = TempDir::new(tag);
        let git = |args: &[&str]| git(dir.path(), args);
        let write = |text: &str| std::fs::write(dir.join("CHANGELOG.md"), text).unwrap();
        git(&["init", "-q", "-b", "main"]);
        let mut current = BASE.to_string();
        write(&current);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "base"]);
        let orders =
            std::iter::repeat_n(false, ours_first).chain(std::iter::repeat_n(true, theirs_first));
        for (i, theirs_wins) in orders.enumerate() {
            let entry = |who: &str| format!("{who} {i}");
            let add = |text: &str, e: &str| {
                text.replace("## Unreleased\n\n", &format!("## Unreleased\n\n- {e}\n"))
            };
            git(&["checkout", "-q", "-b", &format!("side{i}")]);
            write(&add(&current, &entry("theirs")));
            git(&["commit", "-qam", "theirs"]);
            git(&["checkout", "-q", "main"]);
            let ours = add(&current, &entry("ours"));
            write(&ours);
            git(&["commit", "-qam", "ours"]);
            // Plain git conflicts here; the person writes the order.
            let _ = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(["merge", "-q", "--no-ff", "--no-edit", &format!("side{i}")])
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", dir.join("no-gitconfig"))
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
                .output()
                .unwrap();
            let (first, second) = if theirs_wins {
                (entry("theirs"), entry("ours"))
            } else {
                (entry("ours"), entry("theirs"))
            };
            current = add(&add(&current, &second), &first);
            write(&current);
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", "merge"]);
        }
        dir
    }

    /// Run git in `dir` with an isolated config; panics on failure.
    pub fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", dir.join("no-gitconfig"))
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    /// A new pair of entries in `dir`'s changelog, as in a merge still to
    /// come: branch `pr` adds `theirs new` and `main` adds `ours new` at the
    /// top of `Unreleased`. Returns the changelog `main` started from; `main`
    /// is checked out.
    pub fn diverge(dir: &Path) -> String {
        let file = dir.join("CHANGELOG.md");
        let current = std::fs::read_to_string(&file).unwrap();
        let add =
            |e: &str| current.replace("## Unreleased\n\n", &format!("## Unreleased\n\n- {e}\n"));
        git(dir, &["checkout", "-q", "-b", "pr"]);
        std::fs::write(&file, add("theirs new")).unwrap();
        git(dir, &["commit", "-qam", "pr"]);
        git(dir, &["checkout", "-q", "main"]);
        std::fs::write(&file, add("ours new")).unwrap();
        git(dir, &["commit", "-qam", "main"]);
        current
    }

    /// Whether `theirs new` comes before `ours new` in `text`.
    pub fn theirs_new_first(text: &str) -> bool {
        let at = |e: &str| text.find(e).unwrap_or_else(|| panic!("{e} in {text}"));
        at("- theirs new\n") < at("- ours new\n")
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::*;
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn decide_needs_strictly_more_theirs_votes() {
        for (o, t, want) in [
            (0, 0, SideOrder::OursFirst),
            (2, 2, SideOrder::OursFirst),
            (3, 1, SideOrder::OursFirst),
            (1, 2, SideOrder::TheirsFirst),
            (0, 1, SideOrder::TheirsFirst),
        ] {
            assert_eq!(decide(o, t), want, "{o} vs {t}");
        }
    }

    #[test]
    fn both_orders_only_when_order_matters() {
        let (o, t) = (side("ours"), side("theirs"));
        let (a, z) = both_orders(BASE, &o, &t).expect("order matters");
        assert_eq!(a, merged("ours", "theirs"));
        assert_eq!(z, merged("theirs", "ours"));
        // One side only: a plain line merge, nothing to order.
        assert_eq!(both_orders(BASE, &o, BASE), None);
        // The same entry on both sides is a conflict in both orders.
        assert_eq!(both_orders(BASE, &o, &o), None);
    }

    #[test]
    fn past_order_reads_what_the_person_wrote() {
        let (o, t) = (side("ours"), side("theirs"));
        let ours_first = merged("ours", "theirs");
        let theirs_first = merged("theirs", "ours");
        // (merged, want)
        let cases = [
            (ours_first.clone(), Some(SideOrder::OursFirst)),
            (theirs_first.clone(), Some(SideOrder::TheirsFirst)),
            // The person also edited another line: the entries still tell.
            (
                theirs_first.replace("old entry", "old entry, reworded"),
                Some(SideOrder::TheirsFirst),
            ),
            (
                ours_first.replace("# Changelog", "# Changes"),
                Some(SideOrder::OursFirst),
            ),
            // The person dropped one entry: can't tell.
            (side("ours"), None),
        ];
        for (m, want) in cases {
            assert_eq!(past_order(BASE, &o, &t, &m), want, "{m}");
        }
        // The order didn't matter: no vote, whatever was written.
        assert_eq!(past_order(BASE, &o, BASE, &o), None);
    }

    /// Shrunk cases of `mod property`: each mix voted by its first place.
    #[test]
    fn past_order_gives_no_vote_for_a_mix() {
        // One place: ours adds two entries, theirs one.
        let ours = side("ours 1\n- ours 2");
        let theirs = side("theirs");
        for (m, want) in [
            (side("ours 1\n- theirs\n- ours 2"), None),
            (
                side("ours 1\n- ours 2\n- theirs, reworded\n- theirs"),
                Some(SideOrder::OursFirst),
            ),
        ] {
            assert_eq!(past_order(BASE, &ours, &theirs, &m), want, "{m}");
        }

        // Two places, ours first or theirs first in each.
        let two = |a: &str, b: &str| {
            format!("# Changelog\n\n## Unreleased\n\n{a}- new\n\n## 1.0.0\n\n{b}- old\n")
        };
        let base = two("", "");
        let ours = two("- ours a\n", "- ours b\n");
        let theirs = two("- theirs a\n", "- theirs b\n");
        let (oa, ta) = ("- ours a\n- theirs a\n", "- theirs a\n- ours a\n");
        let (ob, tb) = ("- ours b\n- theirs b\n", "- theirs b\n- ours b\n");
        for (m, want) in [
            (two(oa, tb), None),
            (two(ta, ob), None),
            (two(oa, ob), Some(SideOrder::OursFirst)),
            (two(ta, tb), Some(SideOrder::TheirsFirst)),
        ] {
            for m in [m.replace("# Changelog", "# Changes"), m] {
                assert_eq!(past_order(&base, &ours, &theirs, &m), want, "{m}");
            }
        }
    }

    /// yonk-c0tl: two new release headings at the same place are ordered by
    /// version in the core merge (higher first), so both orders agree: the
    /// learning neither runs for such a merge nor counts one as a vote (10
    /// of typeorm's 26 votes in yonk-a3ln were this shape).
    #[test]
    fn parallel_releases_are_not_a_side_order_question() {
        let base = "# Changelog\n\n## 0.1.0\n\n- a\n";
        let ours = "# Changelog\n\n## 0.1.1\n\n- fix\n\n## 0.1.0\n\n- a\n";
        let theirs = "# Changelog\n\n## 0.2.0\n\n- feature\n\n## 0.1.0\n\n- a\n";
        let higher_first =
            "# Changelog\n\n## 0.2.0\n\n- feature\n\n## 0.1.1\n\n- fix\n\n## 0.1.0\n\n- a\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            assert_eq!(both_orders(base, o, t), None);
            assert_eq!(past_order(base, o, t, higher_first), None);
            for order in [SideOrder::OursFirst, SideOrder::TheirsFirst] {
                let got = with_side_order(order, || changelog::merge_with(base, o, t, DIFF));
                assert_eq!(got, Structured::Clean(higher_first.into()), "{order:?}");
            }
            // No git needed: the driver keeps ours first without looking.
            let none = Path::new("/nonexistent/yonk-c0tl");
            let path = Some(Path::new("CHANGELOG.md"));
            assert_eq!(driver_order(none, path, base, o, t), SideOrder::OursFirst);
        }
        // Headings that are not versions still leave it to the order.
        let unversioned = theirs.replace("## 0.2.0", "## Next");
        assert!(both_orders(base, ours, &unversioned).is_some());
    }

    /// The range the public-bench measurement (yonk-a3ln, yonk-0oo90) found
    /// safe: under 10 a single odd past merge decides; past 40 nothing
    /// changed but the cost of a cache miss. Re-measure before moving it outside.
    #[test]
    fn lookback_stays_in_the_measured_plateau() {
        assert!((10..=40).contains(&LOOKBACK), "{LOOKBACK}");
    }

    /// The click shape behind the floor of 10: one theirs-first merge
    /// among older ours-first ones. A short window sees only it and flips
    /// the order; a [`LOOKBACK`]-long one keeps ours.
    #[test]
    fn one_odd_merge_does_not_flip_a_long_window() {
        let votes = |n: usize| {
            let history = std::iter::once(SideOrder::TheirsFirst)
                .chain(std::iter::repeat_n(SideOrder::OursFirst, 12))
                .take(n);
            let t = history
                .clone()
                .filter(|o| *o == SideOrder::TheirsFirst)
                .count();
            decide(history.count() - t, t)
        };
        assert_eq!(votes(1), SideOrder::TheirsFirst);
        assert_eq!(votes(LOOKBACK), SideOrder::OursFirst);
    }

    #[test]
    fn config_values() {
        for (v, want) in [
            ("", Ok(None)),
            ("learn\n", Ok(None)),
            ("Ours", Ok(Some(SideOrder::OursFirst))),
            ("theirs", Ok(Some(SideOrder::TheirsFirst))),
            ("sideways", Err(())),
        ] {
            assert_eq!(parse_config(v), want, "{v:?}");
        }
    }

    #[test]
    fn cache_round_trip_keeps_the_newest_lines() {
        let dir = TempDir::new("changelog-order-cache");
        let file = dir.join("yonk").join("changelog-order");
        let mut text = String::new();
        for i in 0..CACHE_LINES + 5 {
            let key = cache_key("CHANGELOG.md", &i.to_string());
            cache_store(&file, &text, &key, Learned::from_votes(i, 1)).unwrap();
            text = std::fs::read_to_string(&file).unwrap();
        }
        assert_eq!(text.lines().count(), CACHE_LINES);
        let newest = cache_key("CHANGELOG.md", &(CACHE_LINES + 4).to_string());
        assert_eq!(
            cache_lookup(&text, &newest),
            Some(Learned::from_votes(CACHE_LINES + 4, 1))
        );
        assert_eq!(cache_lookup(&text, &cache_key("CHANGELOG.md", "0")), None);
        assert_eq!(cache_lookup("garbage\nxx 1\n", "xx"), None);
        assert_ne!(cache_key("a", "b"), cache_key("b", "a"));
    }

    #[test]
    fn learns_the_order_from_past_merges_and_caches_it() {
        let path = Path::new("CHANGELOG.md");
        for (ours, theirs, want) in [
            (0, 0, Learned::from_votes(0, 0)),
            (1, 2, Learned::from_votes(1, 2)),
            (2, 1, Learned::from_votes(2, 1)),
        ] {
            let dir = repo("changelog-order-learn", ours, theirs);
            let got = learn_at(&dir, "HEAD", path).unwrap().unwrap();
            assert_eq!(got, want);
            // The second call reads the cache.
            let cache = dir.join(".git/yonk/changelog-order");
            let text = std::fs::read_to_string(&cache).unwrap();
            assert_eq!(text.lines().count(), 1, "{text}");
            std::fs::write(&cache, text.replace(&format!(" {ours} {theirs}"), " 0 9")).unwrap();
            assert_eq!(
                learn_at(&dir, "HEAD", path).unwrap().unwrap(),
                Learned::from_votes(0, 9)
            );
        }
    }

    #[test]
    fn driver_order_learns_only_when_it_matters() {
        let dir = repo("changelog-order-driver", 0, 2);
        let path = Some(Path::new("CHANGELOG.md"));
        let (o, t) = (side("ours"), side("theirs"));
        assert_eq!(
            driver_order(&dir, path, BASE, &o, &t),
            SideOrder::TheirsFirst
        );
        // Not a changelog, no path, or an order that changes nothing.
        let notes = Some(Path::new("notes.txt"));
        assert_eq!(
            driver_order(&dir, notes, BASE, &o, &t),
            SideOrder::OursFirst
        );
        assert_eq!(driver_order(&dir, None, BASE, &o, &t), SideOrder::OursFirst);
        assert_eq!(
            driver_order(&dir, path, BASE, &o, BASE),
            SideOrder::OursFirst
        );
        // No git repo at all: the default.
        let bare = TempDir::new("changelog-order-nogit");
        assert_eq!(
            driver_order(&bare, path, BASE, &o, &t),
            SideOrder::OursFirst
        );
    }

    #[test]
    fn order_at_learns_from_the_rev_not_head() {
        let dir = repo("changelog-order-at", 0, 2);
        let path = Path::new("CHANGELOG.md");
        let (o, t) = (side("ours"), side("theirs"));
        // HEAD on the first commit, before any merge: the driver there
        // keeps ours first, a merge into main learns theirs first.
        git(&dir, &["checkout", "-q", "-b", "old", "main~3"]);
        assert_eq!(
            driver_order(&dir, Some(path), BASE, &o, &t),
            SideOrder::OursFirst
        );
        assert_eq!(
            order_at(&dir, "main", path, BASE, &o, &t),
            SideOrder::TheirsFirst
        );
        assert_eq!(
            order_at(&dir, "old", path, BASE, &o, &t),
            SideOrder::OursFirst
        );
        // An order that changes nothing, a rev that reads as an option.
        assert_eq!(
            order_at(&dir, "main", path, BASE, &o, BASE),
            SideOrder::OursFirst
        );
        assert_eq!(learn_at(&dir, "--all", path).unwrap(), None);
        // A fixed order wins over the history.
        git(&dir, &["config", CONFIG_KEY, "ours"]);
        assert_eq!(
            order_at(&dir, "main", path, BASE, &o, &t),
            SideOrder::OursFirst
        );
    }
}

/// Generated changelogs and past merges, against a model that knows which
/// entries each side added and in which order the past merge wrote them.
#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

    /// Cases per property unless `PROPTEST_CASES` overrides it.
    const CASES: u32 = 256;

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

    const HEADINGS: [&str; 3] = ["## Unreleased", "## 1.1.0", "## 1.0.0"];

    /// Entries, each `true` when it has a continuation line.
    type Entries = Vec<bool>;

    #[derive(Debug, Clone)]
    struct Section {
        base: Entries,
        /// What each side adds: `[ours, theirs]`, each `[top, bottom]`.
        new: [[Entries; 2]; 2],
    }

    /// How the past merge arranged one place.
    #[derive(Debug, Clone)]
    enum Pick {
        Ours,
        Theirs,
        /// Whole entries sorted by these keys; may come out as either order.
        Shuffled(Vec<u8>),
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Reword {
        Nothing,
        Title,
        BaseEntry,
    }

    #[derive(Debug, Clone)]
    struct Case {
        sections: Vec<Section>,
        /// One per possible place, two a section.
        past: Vec<Pick>,
        /// What else the person edited, so that an exact match can't decide.
        reword: Reword,
    }

    fn cases() -> impl Strategy<Value = Case> {
        let entries = |max| prop::collection::vec(any::<bool>(), 0..=max);
        let side = move || [entries(2), entries(2)];
        let section = (entries(3), [side(), side()]).prop_map(|(base, new)| Section { base, new });
        let places = 2 * HEADINGS.len();
        // At most two entries per side and end, both ends in one place.
        let pick = prop_oneof![
            2 => Just(Pick::Ours),
            2 => Just(Pick::Theirs),
            3 => prop::collection::vec(any::<u8>(), 8).prop_map(Pick::Shuffled),
        ];
        let past = prop_oneof![
            1 => Just(vec![Pick::Ours; places]),
            1 => Just(vec![Pick::Theirs; places]),
            2 => prop::collection::vec(pick, places),
        ];
        let reword = select(vec![Reword::Nothing, Reword::Title, Reword::BaseEntry]);
        (
            prop::collection::vec(section, 1..=HEADINGS.len()),
            past,
            reword,
        )
            .prop_map(|(sections, past, reword)| Case {
                sections,
                past,
                reword,
            })
    }

    /// The entries of `who`, every line unique in the file.
    fn entries(who: &str, section: usize, end: &str, continued: &[bool]) -> Vec<String> {
        let entry = |(i, more): (usize, &bool)| {
            let name = format!("{who} s{section} {end} {i}");
            let rest = if *more {
                format!("  more on {name}\n")
            } else {
                String::new()
            };
            format!("- {name}\n{rest}")
        };
        continued.iter().enumerate().map(entry).collect()
    }

    /// The top or bottom of a section, or all of one with no base entries.
    struct Place {
        /// Index in [`Case::past`].
        id: usize,
        ours: Vec<String>,
        theirs: Vec<String>,
    }

    impl Place {
        fn contested(&self) -> bool {
            !self.ours.is_empty() && !self.theirs.is_empty()
        }

        fn ours_first(&self) -> Vec<String> {
            [&self.ours[..], &self.theirs].concat()
        }

        fn theirs_first(&self) -> Vec<String> {
            [&self.theirs[..], &self.ours].concat()
        }

        /// The place as the past merge wrote it.
        fn past(&self, case: &Case) -> Vec<String> {
            match &case.past[self.id] {
                Pick::Ours => self.ours_first(),
                Pick::Theirs => self.theirs_first(),
                Pick::Shuffled(keys) => {
                    let mut v: Vec<_> = keys.iter().zip(self.ours_first()).collect();
                    v.sort_by_key(|(k, _)| **k);
                    v.into_iter().map(|(_, e)| e).collect()
                }
            }
        }

        /// The order of a contested place in the past merge; `None` for
        /// interleaved entries.
        fn past_order(&self, case: &Case) -> Option<SideOrder> {
            let ours: Vec<bool> = self
                .past(case)
                .iter()
                .map(|e| self.ours.contains(e))
                .collect();
            if ours.is_sorted_by(|a, b| a >= b) {
                Some(SideOrder::OursFirst)
            } else if ours.is_sorted() {
                Some(SideOrder::TheirsFirst)
            } else {
                None
            }
        }
    }

    impl Case {
        fn places_of(&self, s: usize) -> Vec<Place> {
            let sec = &self.sections[s];
            let new = |side: usize, end: usize| {
                let who = ["ours", "theirs"][side];
                entries(who, s, ["top", "bottom"][end], &sec.new[side][end])
            };
            if sec.base.is_empty() {
                let all = |side| [new(side, 0), new(side, 1)].concat();
                return vec![Place {
                    id: 2 * s,
                    ours: all(0),
                    theirs: all(1),
                }];
            }
            (0..2)
                .map(|end| Place {
                    id: 2 * s + end,
                    ours: new(0, end),
                    theirs: new(1, end),
                })
                .collect()
        }

        fn contested(&self) -> Vec<Place> {
            (0..self.sections.len())
                .flat_map(|s| self.places_of(s))
                .filter(Place::contested)
                .collect()
        }

        /// The file with each place filled by `fill`.
        fn render(&self, fill: impl Fn(&Place) -> Vec<String>) -> String {
            let mut out = String::from("# Changelog\n\n");
            for (s, sec) in self.sections.iter().enumerate() {
                let mut places = self.places_of(s).into_iter();
                let mut body = places.next().map_or(Vec::new(), |p| fill(&p));
                body.extend(entries("base", s, "old", &sec.base));
                body.extend(places.flat_map(|p| fill(&p)));
                if !body.is_empty() {
                    body.push("\n".into());
                }
                let _ = write!(out, "{}\n\n{}", HEADINGS[s], body.concat());
            }
            out
        }

        /// Base, ours, theirs and the past merge.
        fn texts(&self) -> [String; 4] {
            let merged = self.render(|p| p.past(self));
            [
                self.render(|_| Vec::new()),
                self.render(|p| p.ours.clone()),
                self.render(|p| p.theirs.clone()),
                match self.reword {
                    Reword::Nothing => merged,
                    Reword::Title => merged.replacen("# Changelog", "# Changes", 1),
                    Reword::BaseEntry => merged.replacen("- base", "- reworded base", 1),
                },
            ]
        }

        /// The one order of every contested place, if they agree.
        fn past_order(&self) -> Option<SideOrder> {
            let mut orders = self.contested().into_iter().map(|p| p.past_order(self));
            let first = orders.next()??;
            orders.all(|o| o == Some(first)).then_some(first)
        }
    }

    fn text_lines(s: &str) -> Vec<&str> {
        s.lines().filter(|l| !l.trim().is_empty()).collect()
    }

    fn sorted(mut v: Vec<&str>) -> Vec<&str> {
        v.sort_unstable();
        v
    }

    fn bump(n: &Cell<u32>, when: bool) {
        n.set(n.get() + u32::from(when));
    }

    /// The generator must reach each shape, or the property says nothing.
    /// The minimums are for [`CASES`] cases.
    fn assert_reached(cases_run: u32, reach: &[(&str, u32, u32)]) {
        println!("{cases_run} cases: {reach:?}");
        if cases_run >= CASES {
            for (what, n, min) in reach {
                assert!(n >= min, "{what}: {n} cases, want at least {min}");
            }
        }
    }

    #[test]
    fn both_orders_keeps_every_entry() {
        let [some, none, several] = [const { Cell::new(0u32) }; 3];
        let config = config(CASES);
        let cases_run = config.cases;
        TestRunner::new(config)
            .run(&cases(), |case| {
                let [base, ours, theirs, _] = case.texts();
                let contested = case.contested().len();
                let got = both_orders(&base, &ours, &theirs);
                prop_assert_eq!(got.is_some(), contested > 0);
                bump(&some, contested > 0);
                bump(&none, contested == 0);
                bump(&several, contested > 1);
                let Some((a, z)) = got else { return Ok(()) };
                let want_a = case.render(Place::ours_first);
                let want_z = case.render(Place::theirs_first);
                prop_assert_eq!(text_lines(&a), text_lines(&want_a));
                prop_assert_eq!(text_lines(&z), text_lines(&want_z));
                let new = text_lines(&want_a)
                    .into_iter()
                    .filter(|l| l.contains("ours") || l.contains("theirs"));
                for line in new {
                    for text in [&a, &z] {
                        prop_assert_eq!(text.lines().filter(|l| *l == line).count(), 1);
                    }
                }
                prop_assert_eq!(sorted(a.lines().collect()), sorted(z.lines().collect()));
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        assert_reached(
            cases_run,
            &[
                ("contested", some.get(), 108),
                ("not contested", none.get(), 19),
                ("several places", several.get(), 67),
            ],
        );
    }

    #[test]
    fn past_order_names_the_order_or_none() {
        let [ours_first, theirs_first, interleaved, disagree, reworded, uncontested] =
            [const { Cell::new(0u32) }; 6];
        let config = config(CASES);
        let cases_run = config.cases;
        TestRunner::new(config)
            .run(&cases(), |case| {
                let [base, ours, theirs, merged] = case.texts();
                let want = case.past_order();
                let orders: Vec<_> = case
                    .contested()
                    .iter()
                    .map(|p| p.past_order(&case))
                    .collect();
                let mixed = orders.contains(&None);
                bump(&ours_first, want == Some(SideOrder::OursFirst));
                bump(&theirs_first, want == Some(SideOrder::TheirsFirst));
                bump(&interleaved, mixed);
                bump(&disagree, !mixed && !orders.is_empty() && want.is_none());
                bump(&reworded, want.is_some() && case.reword != Reword::Nothing);
                bump(&uncontested, orders.is_empty());
                prop_assert_eq!(past_order(&base, &ours, &theirs, &merged), want);
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        assert_reached(
            cases_run,
            &[
                ("ours first", ours_first.get(), 36),
                ("theirs first", theirs_first.get(), 40),
                ("interleaved", interleaved.get(), 16),
                ("places disagree", disagree.get(), 15),
                ("a vote with other edits", reworded.get(), 50),
                ("not contested", uncontested.get(), 19),
            ],
        );
    }

    /// Lines that mean something to the changelog merge, and any others.
    fn junk() -> impl Strategy<Value = String> {
        let known = select(vec![
            "```",
            "---",
            "===",
            "##",
            "## 1.1.0",
            "[x]: y",
            ".. _x: y",
            "\r",
            "",
            "- é 日本 🦀",
            "<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<",
        ]);
        let line = prop_oneof![".{0,60}", known.prop_map(str::to_owned)];
        prop::collection::vec(line, 0..6).prop_map(|v| v.join("\n") + "\n")
    }

    #[derive(Debug, Clone)]
    enum Damage {
        Cut(Index),
        NoFinalNewline,
        Insert(Index, String),
        Replace(String),
    }

    fn damage() -> impl Strategy<Value = Damage> {
        prop_oneof![
            1 => any::<Index>().prop_map(Damage::Cut),
            1 => Just(Damage::NoFinalNewline),
            3 => (any::<Index>(), junk()).prop_map(|(i, j)| Damage::Insert(i, j)),
            1 => junk().prop_map(Damage::Replace),
        ]
    }

    impl Damage {
        fn apply(&self, text: &str) -> String {
            let at = |i: &Index| {
                let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
                *i.get(&ends)
            };
            match self {
                Damage::Cut(i) => text[..at(i)].to_owned(),
                Damage::NoFinalNewline => text.trim_end_matches('\n').to_owned(),
                Damage::Insert(i, junk) => {
                    let (head, tail) = text.split_at(at(i));
                    format!("{head}{junk}{tail}")
                }
                Damage::Replace(junk) => junk.clone(),
            }
        }
    }

    #[test]
    fn never_panics_on_garbage() {
        let [ordered, input_damaged] = [const { Cell::new(0u32) }; 2];
        let config = config(CASES);
        let cases_run = config.cases;
        TestRunner::new(config)
            .run(&(cases(), damage(), junk()), |(case, damage, junk)| {
                let whole = case.texts();
                for i in 0..whole.len() {
                    let mut texts = whole.clone();
                    texts[i] = damage.apply(&whole[i]);
                    let [base, ours, theirs, merged] = &texts;
                    let orders = both_orders(base, ours, theirs);
                    let vote = past_order(base, ours, theirs, merged);
                    bump(&ordered, orders.is_some());
                    bump(&input_damaged, orders.is_some() && i < 3);
                    match orders {
                        Some((a, z)) => {
                            prop_assert_eq!(sorted(text_lines(&a)), sorted(text_lines(&z)));
                        }
                        None => prop_assert_eq!(vote, None),
                    }
                }
                let _ = cache_lookup(&junk, "```");
                let _ = parse_config(&junk);
                for line in junk.lines() {
                    let _ = parse_merge(line);
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        assert_reached(
            cases_run,
            &[
                ("still ordered, of 4 a case", ordered.get(), 244),
                ("ordered with a damaged side", input_damaged.get(), 131),
            ],
        );
    }

    #[test]
    fn decide_is_symmetric() {
        let [equal, differ] = [const { Cell::new(0u32) }; 2];
        let config = config(CASES);
        let cases_run = config.cases;
        let votes = prop_oneof![
            any::<(usize, usize)>(),
            (0usize..=LOOKBACK, 0usize..=LOOKBACK),
            any::<usize>().prop_map(|n| (n, n)),
        ];
        TestRunner::new(config)
            .run(&votes, |(o, t)| {
                let (got, swapped) = (decide(o, t), decide(t, o));
                if o == t {
                    prop_assert_eq!(got, SideOrder::OursFirst);
                    prop_assert_eq!(swapped, SideOrder::OursFirst);
                } else {
                    prop_assert_ne!(got, swapped);
                }
                bump(&equal, o == t);
                bump(&differ, o != t);
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        assert_reached(
            cases_run,
            &[("a tie", equal.get(), 41), ("no tie", differ.get(), 86)],
        );
    }

    #[test]
    fn cache_round_trip() {
        let dir = TempDir::new("changelog-order-prop");
        let file = dir.join("yonk").join("changelog-order");
        let inputs = (
            ".{1,20}",
            "[0-9a-f \n]{0,80}",
            any::<[usize; 4]>(),
            prop::collection::vec(junk(), 0..4),
        );
        TestRunner::new(config(CASES))
            .run(&inputs, |(path, log, [o, t, o2, t2], garbage)| {
                let key = cache_key(&path, &log);
                let other = cache_key(&path, &format!("{log}other"));
                let absent = cache_key(&path, &format!("{log}absent"));
                prop_assert!(key != other && key != absent && other != absent);

                // Junk, and lines of the key itself that are not valid.
                let bad = [
                    "",
                    " 1",
                    " 1 x",
                    " 1 2 3",
                    "  1 2",
                    " 99999999999999999999999 1",
                ]
                .map(|rest| format!("{key}{rest}\n"))
                .concat();
                let garbage = garbage.concat() + &bad;
                prop_assert_eq!(cache_lookup(&garbage, &key), None);

                let theirs = Learned::from_votes(o2, t2);
                let old = format!("{garbage}{other} {o2} {t2}\n");
                let learned = Learned::from_votes(o, t);
                cache_store(&file, &old, &key, learned).expect("store");
                let text = std::fs::read_to_string(&file).expect("read the cache");
                prop_assert_eq!(cache_lookup(&text, &key), Some(learned));
                prop_assert_eq!(cache_lookup(&text, &other), Some(theirs));
                prop_assert_eq!(cache_lookup(&text, &absent), None);
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
    }
}

/// Replays every past changelog merge of a real repo with the order learned
/// at its first parent: the figures behind [`LOOKBACK`] in
/// `docs/BENCHMARK.md` (yonk-a3ln, yonk-0oo90).
///
/// ```bash
/// YONK_CHANGELOG_REPO=/abs/clone YONK_CHANGELOG_PATH=CHANGELOG.md \
///   cargo test --release -p yonk --bin yonk replay_past_merges -- --ignored --nocapture
/// ```
///
/// Delete the clone's `.git/yonk` first: the cached votes don't name the
/// rule that counted them, so an older build's would be reused.
#[cfg(test)]
mod replay {
    use super::fixture::{repo, side, BASE};
    use super::*;
    use std::collections::HashSet;

    /// Past merges read, in the order of the docs table.
    const WINDOWS: [usize; 7] = [1, 3, 5, 10, LOOKBACK, 40, usize::MAX];

    /// Merges `yonk bench --limit 300` replays.
    const BENCH_LIMIT: usize = 300;

    /// [`past_order`] before yonk-ekiei: the first place where the two orders
    /// differ decides alone, so a mix votes too.
    fn past_order_first_place(
        base: &str,
        ours: &str,
        theirs: &str,
        merged: &str,
    ) -> Option<SideOrder> {
        let (a, z) = both_orders(base, ours, theirs)?;
        if merged == a {
            return Some(SideOrder::OursFirst);
        }
        if merged == z {
            return Some(SideOrder::TheirsFirst);
        }
        let (la, lz) = a.lines().zip(z.lines()).find(|(x, y)| x != y)?;
        let lines = single_lines(merged);
        let at = |line: &str| lines.get(line).copied().flatten();
        Some(if at(la)? < at(lz)? {
            SideOrder::OursFirst
        } else {
            SideOrder::TheirsFirst
        })
    }

    /// A merge that votes: the order written, and what every older merge of
    /// the file votes, newest first (`None`: no vote).
    #[derive(Debug, Clone)]
    struct Case {
        written: SideOrder,
        older: Vec<Option<SideOrder>>,
    }

    fn split(votes: impl Iterator<Item = Option<SideOrder>>) -> (usize, usize) {
        votes.flatten().fold((0, 0), |(o, t), v| match v {
            SideOrder::OursFirst => (o + 1, t),
            SideOrder::TheirsFirst => (o, t + 1),
        })
    }

    /// The order learned from the newest `window` merges. The window counts
    /// merges, voting or not, as `git log -n` does in [`learn_at`].
    fn learned(older: &[Option<SideOrder>], window: usize) -> Learned {
        let (ours, theirs) = split(older.iter().take(window).copied());
        Learned::from_votes(ours, theirs)
    }

    /// How many cases the order learned from `window` merges gets wrong.
    fn wrong(cases: &[Case], window: usize) -> usize {
        cases
            .iter()
            .filter(|c| learned(&c.older, window).order != c.written)
            .count()
    }

    /// [`learn_at`]'s merges of `path` reachable from `rev`, without its limit.
    fn merges(repo: &Path, rev: &str, path: &str) -> Vec<[String; 3]> {
        let args = [
            "--literal-pathspecs",
            "log",
            "--merges",
            "--no-show-signature",
            "--format=%H %P",
            rev,
            "--",
            path,
        ];
        let log = gitread::git(repo, &args).unwrap();
        // An octopus merge would take a place in `git log -n` but is not
        // listed here; the comparison with `learn_at` would tell.
        log.lines()
            .filter_map(parse_merge)
            .map(|m| m.map(str::to_owned))
            .collect()
    }

    /// One merge of the file: its vote by the first place alone and by
    /// [`past_order`], and the older merges at its first parent.
    struct Replayed {
        commit: String,
        votes: [Option<SideOrder>; 2],
        older: Vec<String>,
    }

    struct Replay {
        merges: Vec<Replayed>,
        votes: HashMap<String, [Option<SideOrder>; 2]>,
    }

    impl Replay {
        /// Replays `path`'s merges reachable from `HEAD`, checking that a
        /// window of [`LOOKBACK`] learns what the merge driver learns.
        fn run(repo: &Path, path: &str) -> Replay {
            let mut votes = HashMap::new();
            let mut count = |m: &[String; 3]| {
                *votes.entry(m[0].clone()).or_insert_with(|| {
                    match versions(repo, path, [&m[0], &m[1], &m[2]]) {
                        Some([b, o, t, m]) => [
                            past_order_first_place(&b, &o, &t, &m),
                            past_order(&b, &o, &t, &m),
                        ],
                        None => [None, None],
                    }
                })
            };
            let mut replayed = Vec::new();
            for m in merges(repo, "HEAD", path) {
                let mine = count(&m);
                let mut older = Vec::new();
                if mine != [None, None] {
                    let past = merges(repo, &m[1], path);
                    let new: Vec<_> = past.iter().map(|p| count(p)[1]).collect();
                    let driver = learn_at(repo, &m[1], Path::new(path)).unwrap();
                    assert_eq!(Some(learned(&new, LOOKBACK)), driver, "at {}^1", m[0]);
                    older = past.into_iter().map(|[id, ..]| id).collect();
                }
                let [commit, ..] = m;
                replayed.push(Replayed {
                    commit,
                    votes: mine,
                    older,
                });
            }
            Replay {
                merges: replayed,
                votes,
            }
        }

        /// The merges that vote under `rule` (0: first place, 1: today's),
        /// of those in `only` if given.
        fn cases(&self, rule: usize, only: Option<&HashSet<String>>) -> Vec<Case> {
            self.merges
                .iter()
                .filter(|m| only.is_none_or(|o| o.contains(&m.commit)))
                .filter_map(|m| {
                    Some(Case {
                        written: m.votes[rule]?,
                        older: m.older.iter().map(|id| self.votes[id][rule]).collect(),
                    })
                })
                .collect()
        }

        fn report(&self, what: &str, only: Option<&HashSet<String>>) {
            let listed = |m: &&Replayed| only.is_none_or(|o| o.contains(&m.commit));
            println!(
                "{what}: {} merges",
                self.merges.iter().filter(listed).count()
            );
            for (rule, name) in ["first place", "every place"].into_iter().enumerate() {
                let cases = self.cases(rule, only);
                let (o, t) = split(cases.iter().map(|c| Some(c.written)));
                println!(
                    "  {name}: {} votes, {o} ours first, {t} theirs first",
                    o + t
                );
                for w in WINDOWS {
                    let name = if w == usize::MAX {
                        "all".to_owned()
                    } else {
                        w.to_string()
                    };
                    println!("    window {name}: {} wrong", wrong(&cases, w));
                }
                println!("    always ours: {t} wrong");
            }
            for m in self.merges.iter().filter(listed) {
                let [old, new] = m.votes;
                if old != new {
                    println!("  changed {}: {old:?} -> {new:?}", m.commit);
                }
            }
        }
    }

    #[test]
    #[ignore = "needs YONK_CHANGELOG_REPO and YONK_CHANGELOG_PATH"]
    fn replay_past_merges() {
        let (Some(repo), Ok(path)) = (
            std::env::var_os("YONK_CHANGELOG_REPO").map(PathBuf::from),
            std::env::var("YONK_CHANGELOG_PATH"),
        ) else {
            eprintln!("YONK_CHANGELOG_REPO or YONK_CHANGELOG_PATH unset, nothing to replay");
            return;
        };
        let replay = Replay::run(&repo, &path);
        replay.report(&format!("{path}, all history"), None);
        // The merges `yonk bench` takes: two parents, newest first.
        let all = gitread::git(&repo, &["rev-list", "--merges", "--parents", "HEAD"]).unwrap();
        let bench: HashSet<String> = all
            .lines()
            .filter_map(parse_merge)
            .take(BENCH_LIMIT)
            .map(|[id, ..]| id.to_owned())
            .collect();
        replay.report(&format!("{path}, bench window"), Some(&bench));
    }

    /// Two merges ours first, then three theirs first: each one checked
    /// against the driver's own learning in [`Replay::run`].
    #[test]
    fn replays_the_fixture_history() {
        let dir = repo("changelog-order-replay", 2, 3);
        let replay = Replay::run(&dir, "CHANGELOG.md");
        assert_eq!(replay.merges.len(), 5);
        for rule in [0, 1] {
            let cases = replay.cases(rule, None);
            let votes = split(cases.iter().map(|c| Some(c.written)));
            assert_eq!(votes, (2, 3));
            // Oldest first, the merges are O O T T T. One back misses only
            // the first T; three back misses the first two (O O, then O O T);
            // the whole history also ties at the last one (O O T T).
            for (window, want) in [(1, 1), (3, 2), (LOOKBACK, 3), (usize::MAX, 3)] {
                assert_eq!(wrong(&cases, window), want, "rule {rule}, window {window}");
            }
        }
        let newest = HashSet::from([replay.merges[0].commit.clone()]);
        assert_eq!(replay.cases(1, Some(&newest)).len(), 1);
    }

    #[test]
    fn a_window_counts_merges_not_votes() {
        const O: Option<SideOrder> = Some(SideOrder::OursFirst);
        const T: Option<SideOrder> = Some(SideOrder::TheirsFirst);
        // (older merges newest first, window, order learned)
        for (older, window, want) in [
            (&[None, T][..], 1, SideOrder::OursFirst),
            (&[None, T], 2, SideOrder::TheirsFirst),
            (&[T, None, O], 2, SideOrder::TheirsFirst),
            (&[T, None, O], 3, SideOrder::OursFirst),
            (&[None, None, None], usize::MAX, SideOrder::OursFirst),
            (&[], 5, SideOrder::OursFirst),
        ] {
            for written in [SideOrder::OursFirst, SideOrder::TheirsFirst] {
                let case = Case {
                    written,
                    older: older.to_vec(),
                };
                let got = wrong(&[case], window);
                assert_eq!(got, usize::from(written != want), "{older:?} {window}");
            }
        }
    }

    /// Why today's rule casts fewer votes: a mix voted by its first place.
    #[test]
    fn only_a_mix_loses_its_vote() {
        let ours = side("ours 1\n- ours 2");
        let theirs = side("theirs");
        for (merged, old, new) in [
            (
                side("ours 1\n- theirs\n- ours 2"),
                Some(SideOrder::OursFirst),
                None,
            ),
            (
                side("ours 1\n- ours 2\n- theirs").replace("old", "older"),
                Some(SideOrder::OursFirst),
                Some(SideOrder::OursFirst),
            ),
            (side("ours 1\n- ours 2"), None, None),
        ] {
            let got = past_order_first_place(BASE, &ours, &theirs, &merged);
            assert_eq!(got, old, "{merged}");
            assert_eq!(past_order(BASE, &ours, &theirs, &merged), new, "{merged}");
        }
    }
}
