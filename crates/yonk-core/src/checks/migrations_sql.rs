//! Two numbered `.sql` migrations with the same number, one added by each
//! side in the same directory (bead yonk-1lp83.66). Their names differ, so the
//! merge is clean.
//!
//! Only file names are read, never the SQL. The directory is listed only once
//! both sides added a file with the same number to it. It must then hold at
//! least two numbers before the merge, none of them twice, and one `.sql` name
//! that can't be read with certainty silences it, as does a `.py` file, since
//! Django and Alembic have their own checks.
//!
//! A changed path that the merge's files lack (conflicted, not UTF-8) can't be
//! seen from here, and may repeat a number: `files_in` gives `None` for its
//! directory.
//!
//! An empty text is a missing file here, so base may hold an empty migration
//! that looks absent. A changed one that is empty in all of base, ours and
//! theirs silences the directory, as does one that looks added with a number
//! that base has under another name. One limit is left: an empty migration of
//! base that a side filled in looks added when nothing else in base has its
//! number.

use super::{FileVersions, Finding, FindingKind, RepoFiles};
use std::collections::{BTreeMap, BTreeSet};

/// What a file name says about the migration in it.
enum Name<'a> {
    /// Not a numbered `.sql` file.
    Other,
    /// It starts like one, but may count in another way.
    Unclear,
    Numbered(Numbered<'a>),
}

#[derive(Clone, Copy)]
struct Numbered<'a> {
    /// As written, with leading zeros.
    digits: &'a str,
    number: u64,
    /// `V2__x`, not `2_x`.
    v: bool,
    /// The file name without `.sql`, `.up.sql` or `.down.sql`: the same for
    /// both files of one migration.
    stem: &'a str,
}

/// The migration that one side added with some number.
struct Added<'a> {
    name: Numbered<'a>,
    /// The first of its files in sort order.
    path: &'a str,
}

/// The paths each side added, by directory and number.
type Groups<'a> = BTreeMap<(&'a str, u64), [Vec<(Numbered<'a>, &'a str)>; 2]>;

pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let Some(repo) = repo else { return };
    let mut groups = Groups::new();
    for f in files {
        let sides = added_by(f);
        if sides == [false, false] {
            continue;
        }
        let (dir, name) = split(f.path);
        if let Name::Numbered(n) = parse(name) {
            let group = groups.entry((dir, n.number)).or_default();
            for (added, _) in group.iter_mut().zip(sides).filter(|(_, side)| *side) {
                added.push((n, f.path));
            }
        }
    }

    let mut clashes: BTreeMap<&str, Vec<[Added; 2]>> = BTreeMap::new();
    for ((dir, _), [ours, theirs]) in &groups {
        let (Some(ours), Some(theirs)) = (only(ours), only(theirs)) else {
            continue;
        };
        let (a, b) = (ours.name, theirs.name);
        if a.stem != b.stem && a.digits == b.digits && a.v == b.v {
            clashes.entry(dir).or_default().push([ours, theirs]);
        }
    }
    for (dir, clashes) in clashes {
        let Some(listed) = repo.files_in(dir) else {
            continue;
        };
        let Some(before) = numbers_before(dir, files, &listed) else {
            continue;
        };
        let new = clashes
            .iter()
            .filter(|[ours, _]| !before.contains(&ours.name.number));
        out.extend(new.map(finding));
    }
}

/// Whether ours and theirs added the file, and the merge kept it.
fn added_by(f: &FileVersions) -> [bool; 2] {
    let new = f.base.is_empty() && !f.merged.is_empty();
    [f.ours, f.theirs].map(|side| new && !side.is_empty())
}

/// The directory (`""` is the root) and the file name.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// The one migration these files are of. `None` without any, or with two: then
/// that side repeated the number itself.
fn only<'a>(files: &[(Numbered<'a>, &'a str)]) -> Option<Added<'a>> {
    let &(name, path) = files.iter().min_by_key(|(_, path)| *path)?;
    let one = files.iter().all(|(n, _)| n.stem == name.stem);
    one.then_some(Added { name, path })
}

fn parse(file: &str) -> Name<'_> {
    let Some(stem) = file.strip_suffix(".sql") else {
        return Name::Other;
    };
    let (v, rest) = match stem.strip_prefix('V') {
        Some(rest) => (true, rest),
        None => (false, stem),
    };
    if !rest.starts_with(|c: char| c.is_ascii_digit()) {
        return Name::Other;
    }
    numbered(stem, v, rest).map_or(Name::Unclear, Name::Numbered)
}

/// Reads `rest`, the stem from its first digit on.
fn numbered<'a>(stem: &'a str, v: bool, rest: &'a str) -> Option<Numbered<'a>> {
    let direction = |s: &'a str| s.strip_suffix(".up").or_else(|| s.strip_suffix(".down"));
    let stem = direction(stem).unwrap_or(stem);
    let rest = direction(rest).unwrap_or(rest);
    let (digits, title) = rest.split_once(if v { "__" } else { "_" })?;
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    // `2024_01_x` counts in more than its first part.
    let first = title.split('_').next()?;
    if title.is_empty() || title.contains('.') || (!first.is_empty() && all_digits(first)) {
        return None;
    }
    // A year or a day is not the next free number: two files may share it.
    let date = matches!(digits.len(), 4 | 8) && ["19", "20"].iter().any(|c| digits.starts_with(c));
    if !all_digits(digits) || date {
        return None;
    }
    Some(Numbered {
        digits,
        number: digits.parse().ok()?,
        v,
        stem,
    })
}

/// The numbers of the migrations in `dir` before the merge; `None` when they
/// don't show that each number is used once. `listed` may be one side's tree,
/// so the files of the merge come from `files` alone.
fn numbers_before(dir: &str, files: &[FileVersions], listed: &[String]) -> Option<BTreeSet<u64>> {
    let in_merge: BTreeSet<&str> = files.iter().map(|f| f.path).collect();
    let unchanged = listed.iter().map(String::as_str);
    let names = unchanged
        .filter(|path| !in_merge.contains(path))
        .map(|path| (path, true))
        .chain(files.iter().map(|f| (f.path, !f.base.is_empty())));

    let mut before: BTreeMap<u64, &str> = BTreeMap::new();
    let mut style = None;
    for (path, in_base) in names {
        let (parent, name) = split(path);
        if parent != dir {
            continue;
        }
        if name.ends_with(".py") {
            return None;
        }
        let n = match parse(name) {
            Name::Other => continue,
            Name::Unclear => return None,
            Name::Numbered(n) => n,
        };
        if *style.get_or_insert(n.v) != n.v {
            return None;
        }
        if in_base && *before.entry(n.number).or_insert(n.stem) != n.stem {
            return None;
        }
    }
    // Without a base text, a file may still have been in base, as an empty one.
    for f in files.iter().filter(|f| f.base.is_empty()) {
        let (parent, name) = split(f.path);
        let Name::Numbered(n) = parse(name) else {
            continue;
        };
        if parent != dir {
            continue;
        }
        // Added or deleted while empty: which of them can't be told.
        let unknown = f.ours.is_empty() && f.theirs.is_empty();
        let repeats = before.get(&n.number).is_some_and(|stem| *stem != n.stem);
        if unknown || repeats {
            return None;
        }
    }
    (before.len() >= 2).then(|| before.into_keys().collect())
}

fn finding([ours, theirs]: &[Added; 2]) -> Finding {
    let digits = ours.name.digits;
    Finding {
        path: Some(theirs.path.to_string()),
        kind: FindingKind::DuplicateDefinition,
        symbol: digits.to_string(),
        side: None,
        message: format!(
            "both sides added a migration numbered `{digits}`: `{}` (ours) and `{}` (theirs)",
            ours.path, theirs.path
        ),
    }
}
