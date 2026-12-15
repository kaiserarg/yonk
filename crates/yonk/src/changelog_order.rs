//! Which side's new changelog entries go first, learned from the repo's own
//! past merges (bead yonk-qb11, a follow-up of yonk-slg.66).
//!
//! Where both sides added entries at the same place, the three versions
//! can't say whose go first: click and express put the merging branch's
//! (ours) first; typeorm picks either, about half and half. So when a
//! changelog merge would come out differently under the two orders, the
//! merge driver looks at the last [`LOOKBACK`] merges reachable from `HEAD`
//! that changed the same file, replays each one's changelog merge in both
//! orders, and counts which one the person who merged wrote. Theirs first
//! wins only with strictly more votes; anything else (no history, a tie, no
//! git) keeps ours first, the default.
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

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use yonk_core::line::DiffAlgorithm;
use yonk_core::structured::changelog::{self, with_side_order, SideOrder};
use yonk_core::structured::{self, Format, Structured};

use crate::gitread;

/// How many past merges of the file the learning reads, newest first.
///
/// Tuned on the public bench (yonk-a3ln, docs/BENCHMARK.md): replaying every
/// changelog merge of click, express and typeorm with the order learned at
/// its first parent, 1 to 5 merges let a lone theirs-first vote flip click's
/// next merges (5 wrong of 26 against 1), and 10, 20, 40 or the whole
/// history give the same answers on all three. 20 sits inside that plateau
/// and bounds the `git log` and blob reads on a cache miss.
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
/// order didn't matter or can't be told. An exact match decides; else the
/// first line where the two orders differ (ours' entry against theirs'),
/// when both lines are non-blank and occur once in `merged`, decides by
/// which comes first there, so other edits the person made don't hide it.
pub fn past_order(base: &str, ours: &str, theirs: &str, merged: &str) -> Option<SideOrder> {
    let (a, z) = both_orders(base, ours, theirs)?;
    if merged == a {
        return Some(SideOrder::OursFirst);
    }
    if merged == z {
        return Some(SideOrder::TheirsFirst);
    }
    let (la, lz) = a.lines().zip(z.lines()).find(|(x, y)| x != y)?;
    let at = |needle: &str| -> Option<usize> {
        if needle.trim().is_empty() {
            return None;
        }
        let mut hits = merged.lines().enumerate().filter(|(_, l)| *l == needle);
        let (i, _) = hits.next()?;
        hits.next().is_none().then_some(i)
    };
    let (pa, pz) = (at(la)?, at(lz)?);
    Some(if pa < pz {
        SideOrder::OursFirst
    } else {
        SideOrder::TheirsFirst
    })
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
fn vote(repo: &Path, path: &str, [commit, p1, p2]: [&str; 3]) -> Option<SideOrder> {
    let mb = gitread::git(repo, &["merge-base", p1, p2]).ok()?;
    let base = mb.split_whitespace().next()?;
    let specs = [base, p1, p2, commit].map(|rev| format!("{rev}:{path}"));
    let refs: Vec<&str> = specs.iter().map(String::as_str).collect();
    let blobs = gitread::cat_blobs(repo, &refs).ok()?;
    let text = |i: usize| blobs.get(refs[i]).and_then(|b| b.as_deref());
    // Both sides adding the file: an empty base.
    let b = text(0).unwrap_or("");
    past_order(b, text(1)?, text(2)?, text(3)?)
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

    /// The range the public-bench measurement (yonk-a3ln) found safe: under
    /// 10 a single odd past merge decides; past 40 nothing changed but the
    /// cost of a cache miss. Re-measure before moving it outside.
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
