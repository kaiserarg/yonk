//! Line-set merge for files that are mostly a set of lines:
//! `requirements*.txt` / `constraints*.txt` and `*.txt` / `*.in` files in a
//! `requirements/` or `constraints/` directory (pip, pip-compile), and
//! `.gitignore`, `.dockerignore`, `.npmignore`.
//!
//! The typical conflict in these files is two branches each appending a line
//! at the end: the line merge sees two insertions at the same place and gives
//! up. Here, when **both sides only inserted lines** (every base line is kept,
//! unchanged and in order), the result is the base with each side's new lines
//! kept next to the base line they followed: ours first, then theirs' lines
//! not already added by ours.
//!
//! Anything else is [`Structured::Unsupported`] and the caller's line merge
//! writes the file exactly as it would have anyway: a base line deleted or
//! edited, a version without a final newline, a pip line continuation (`\`),
//! or a place where it is unclear which base line an insertion follows
//! (repeated identical lines) and the other side inserted there too.
//!
//! Order matters in ignore files: the last matching pattern wins and `!`
//! re-includes. So, for ignore files, the merge also defers to the line merge
//! when both sides inserted at the same place and either insertion has a `!`
//! pattern (putting theirs after ours could override ours, or the reverse),
//! and when both sides added the same pattern at different places (keeping
//! one copy would move the other). Positive patterns inserted at the same
//! place can be unioned in any order without changing what is ignored.
//!
//! For requirements, order does not matter. The same package added on both
//! sides with the same specifier is written once; with different specifiers
//! (pins, extras, markers or URLs) it is a [`Structured::Conflict`].
//!
//! Requirement files whose `==` pins were bumped (pip-compile outputs
//! upgraded on two branches) get a second merge when the first one does not
//! apply: it merges the lines with the versions left out, then
//! keeps each package's version by the three-way rule, and the higher one
//! ([`bump::pick_higher`], PEP 440) when both sides bumped it. Each pin's
//! `# via` lines travel with it, and packages both sides inserted at the
//! same place (such as both appended at the end) are kept from each side.
//!
//! Where neither applies and git's line merge conflicts, one side may have
//! only added packages while the other only removed or reordered some: then
//! the result is the second side's file with the new packages put in, by the
//! section's order if it is sorted, else after the line they followed. It
//! stays git's conflict when a comment, blank line or option changed, a kept
//! package moved to another section, a changed line is a bare URL, path or
//! file name, or a new package would come to stand right under a comment it
//! was not added under.
//!
//! Last, a requirements file may be a sorted list of blocks set apart by one
//! blank line, each a package under the comment lines that say what needs it
//! (Home Assistant's `requirements_all.txt`). Where git conflicts, such files
//! merge block by block, by package name: a block only one side added, changed
//! or removed is taken from that side, comments and all, and the blocks are
//! written in the file's order. It stays git's conflict when both sides
//! changed or added a package differently, anything above the first block
//! (such as an option line) or a commented-out pin changed, both sides added
//! or removed the same comment line in different blocks, or the order is in
//! doubt. It also does when both sides removed the same package and one of
//! them added a package of its own, or put a comment line of the removed one
//! in another block: it may be the same package replaced in two ways.
//!
//! Any other `*.txt` file may be a sorted list with no repeats (skipped
//! tests, known failures), one entry a line. It has no [`Flavor`], since only
//! its content tells: at least 20 lines in base, and all three versions
//! strictly increasing in the same order (by bytes, ignoring case, or as
//! JavaScript's `localeCompare`), with no blank, indented or comment line.
//! Where git's line merge conflicts on such a file, the result is every kept
//! and added line, sorted; a line either side removed stays removed. It stays
//! git's conflict when that is in doubt:
//!
//! - a license, `CMakeLists.txt`, `robots.txt`, `llms.txt` or pip file;
//! - orders that all fit the three versions but not their union, or entries
//!   that differ only in case;
//! - both sides removed the same line and one added a line of its own (it may
//!   be the same line changed in two ways);
//! - one side added an entry (`foo=1`) whose name the other side removed or
//!   added with something else after it (`foo=2`);
//! - both sides changed the same stretch, and one of them did more than only
//!   add, only remove, or change one line.

use super::{bump, Structured};
use crate::line;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Which kind of line-set file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    /// `requirements*.txt`, `constraints*.txt`: order does not matter.
    Requirements,
    /// `.gitignore`, `.dockerignore`, `.npmignore`: order matters for `!`.
    Ignore,
}

/// The flavor for a file name, if it is a line-set file.
pub fn flavor_for_name(name: &str) -> Option<Flavor> {
    match name {
        ".gitignore" | ".dockerignore" | ".npmignore" => return Some(Flavor::Ignore),
        _ => {}
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".txt")?;
    (stem.starts_with("requirements") || stem.starts_with("constraints"))
        .then_some(Flavor::Requirements)
}

/// The flavor for a path: [`flavor_for_name`], or [`Flavor::Requirements`]
/// for a `*.txt` or `*.in` file in a directory named `requirements` or
/// `constraints` (`requirements/dev.txt`, pip-compile's
/// `requirements/docs.in`).
pub fn flavor_for_path(path: &Path) -> Option<Flavor> {
    let name = path.file_name()?.to_str()?;
    if let Some(f) = flavor_for_name(name) {
        return Some(f);
    }
    let dir = path.parent()?.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".txt")
        .or_else(|| lower.strip_suffix(".in"))?;
    (!stem.is_empty() && matches!(dir, "requirements" | "constraints"))
        .then_some(Flavor::Requirements)
}

/// Merge three versions of a line-set file. See the module docs.
pub fn merge(flavor: Flavor, base: &str, ours: &str, theirs: &str) -> Structured {
    match merge_insertions(flavor, base, ours, theirs) {
        Structured::Unsupported if flavor == Flavor::Requirements => {
            match merge_pins(base, ours, theirs) {
                Structured::Unsupported => match merge_removals(base, ours, theirs) {
                    Structured::Unsupported => merge_blocks(base, ours, theirs),
                    r => r,
                },
                r => r,
            }
        }
        r => r,
    }
}

/// The insertions-only merge (see the module docs).
fn merge_insertions(flavor: Flavor, base: &str, ours: &str, theirs: &str) -> Structured {
    insertions_merge(flavor, base, ours, theirs, false)
}

/// [`merge_insertions`]; with `keyed`, the texts are [`merge_pins`] key
/// lines and a pin key counts as the requirement it stands for (so the same
/// package added on both sides is written once, or is a conflict when its
/// extras or markers differ).
fn insertions_merge(
    flavor: Flavor,
    base: &str,
    ours: &str,
    theirs: &str,
    keyed: bool,
) -> Structured {
    let req = |l: &str| {
        requirement(if keyed {
            l.strip_prefix(PIN_KEY).unwrap_or(l)
        } else {
            l
        })
    };
    if [base, ours, theirs]
        .iter()
        .any(|s| !s.is_empty() && !s.ends_with('\n'))
    {
        return Structured::Unsupported;
    }
    let b: Vec<&str> = base.split_inclusive('\n').collect();
    let o: Vec<&str> = ours.split_inclusive('\n').collect();
    let t: Vec<&str> = theirs.split_inclusive('\n').collect();
    if flavor == Flavor::Requirements
        && [&b, &o, &t]
            .iter()
            .any(|v| v.iter().any(|l| l.trim_end().ends_with('\\')))
    {
        return Structured::Unsupported;
    }
    let (Some(og), Some(tg)) = (insertions(&b, &o), insertions(&b, &t)) else {
        return Structured::Unsupported;
    };
    // A gap whose insertion point is ambiguous on one side may only hold
    // insertions from that side.
    if (0..=b.len()).any(|g| {
        (og.unstable[g] && !tg.gaps[g].is_empty()) || (tg.unstable[g] && !og.gaps[g].is_empty())
    }) {
        return Structured::Unsupported;
    }

    // Lines to drop from theirs' insertions: (gap, index in gap).
    let mut drop: HashSet<(usize, usize)> = HashSet::new();
    match flavor {
        Flavor::Ignore => {
            let ours_patterns: HashMap<&str, usize> = og
                .gaps
                .iter()
                .enumerate()
                .flat_map(|(g, ls)| ls.iter().filter(|l| is_pattern(l)).map(move |l| (*l, g)))
                .collect();
            for (g, ts) in tg.gaps.iter().enumerate() {
                let os = &og.gaps[g];
                if !os.is_empty()
                    && !ts.is_empty()
                    && os.iter().chain(ts.iter()).any(|l| is_negation(l))
                {
                    return Structured::Unsupported;
                }
                for (i, l) in ts.iter().enumerate() {
                    match ours_patterns.get(l) {
                        Some(&og_gap) if og_gap != g => return Structured::Unsupported,
                        _ => {}
                    }
                    if !l.trim().is_empty() && os.contains(l) {
                        drop.insert((g, i));
                    }
                }
            }
        }
        Flavor::Requirements => {
            // Multiple constraints for one package cannot be compared by
            // picking just the first. Validate both sides before deduplication.
            let mut ours_reqs = HashMap::new();
            let mut theirs_reqs = HashMap::new();
            for (side, specs) in [(&og, &mut ours_reqs), (&tg, &mut theirs_reqs)] {
                for l in side.gaps.iter().flatten() {
                    if let Some((name, spec)) = req(l) {
                        if specs
                            .insert(name, spec.clone())
                            .is_some_and(|prev| prev != spec)
                        {
                            return Structured::Unsupported;
                        }
                    }
                }
            }
            for (g, ts) in tg.gaps.iter().enumerate() {
                let os = &og.gaps[g];
                for (i, l) in ts.iter().enumerate() {
                    if let Some((name, spec)) = req(l) {
                        match ours_reqs.get(&name) {
                            Some(s) if *s == spec => {
                                drop.insert((g, i));
                            }
                            Some(_) => return Structured::conflict_on(&name),
                            None => {}
                        }
                    } else if !l.trim().is_empty() && os.contains(l) {
                        drop.insert((g, i));
                    }
                }
            }
        }
    }

    let mut out = String::with_capacity(ours.len() + theirs.len());
    for g in 0..=b.len() {
        og.gaps[g].iter().for_each(|l| out.push_str(l));
        // A blank line just before a dropped line separated a group that
        // ours already added: drop it too.
        let ts = &tg.gaps[g];
        let mut dropped = vec![false; ts.len()];
        for i in (0..ts.len()).rev() {
            dropped[i] = drop.contains(&(g, i))
                || (ts[i].trim().is_empty() && dropped.get(i + 1).copied().unwrap_or(false));
        }
        let kept: Vec<&str> = ts
            .iter()
            .zip(&dropped)
            .filter(|(_, d)| !**d)
            .map(|(l, _)| *l)
            .collect();
        // Keep standalone blank lines unless ours filled this gap.
        // Discard separators left behind by a dropped group.
        let none_dropped = kept.len() == ts.len();
        if kept.iter().any(|l| !l.trim().is_empty()) || (none_dropped && og.gaps[g].is_empty()) {
            kept.iter().for_each(|l| out.push_str(l));
        }
        if let Some(l) = b.get(g) {
            out.push_str(l);
        }
    }
    Structured::Clean(out)
}

/// Marks a key line that stands for a pinned requirement (see
/// [`merge_pins`]); a file holding it is left to the line merge.
const PIN_KEY: char = '\u{1}';
/// Stands for the pinned version inside a key line.
const VERSION_SLOT: char = '\u{0}';

/// A `==`-pinned requirement: its version and the indented comment lines
/// that follow it (pip-compile's `# via` block, empty when there is none).
#[derive(Clone, Copy)]
struct Pin<'a> {
    version: &'a str,
    via: &'a str,
}

/// One version of a requirements file as [`merge_pins`] sees it.
struct PinView<'a> {
    /// One line per unit: a literal line, or for a pinned requirement
    /// [`PIN_KEY`] and its line with [`VERSION_SLOT`] for the version (its
    /// `# via` lines folded into the unit).
    keys: String,
    /// The pinned requirements by normalized name.
    pins: HashMap<String, Pin<'a>>,
    /// The names of requirements that are not `==`-pinned.
    unpinned: HashSet<String>,
}

/// Split one version for [`merge_pins`]; `None` when a package is listed
/// twice or the text holds a key marker.
fn pin_view(text: &str) -> Option<PinView<'_>> {
    if text.contains([PIN_KEY, VERSION_SLOT]) {
        return None;
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut view = PinView {
        keys: String::with_capacity(text.len()),
        pins: HashMap::new(),
        unpinned: HashSet::new(),
    };
    let mut offset = 0;
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let start = offset;
        offset += l.len();
        i += 1;
        let body = l.strip_suffix('\n').unwrap_or(l);
        let Some((name, _)) = requirement(l) else {
            view.keys.push_str(body);
            view.keys.push('\n');
            continue;
        };
        if view.pins.contains_key(&name) || view.unpinned.contains(&name) {
            return None;
        }
        let Some((vs, ve)) = pin_span(body) else {
            view.unpinned.insert(name);
            view.keys.push_str(body);
            view.keys.push('\n');
            continue;
        };
        let via_start = offset;
        while i < lines.len() && is_via(lines[i]) {
            offset += lines[i].len();
            i += 1;
        }
        view.keys.push(PIN_KEY);
        view.keys.push_str(&body[..vs]);
        view.keys.push(VERSION_SLOT);
        view.keys.push_str(&body[ve..]);
        view.keys.push('\n');
        view.pins.insert(
            name,
            Pin {
                version: &text[start + vs..start + ve],
                via: &text[via_start..offset],
            },
        );
    }
    Some(view)
}

/// An indented comment line, as pip-compile writes under a package
/// (`    # via flask`).
fn is_via(l: &str) -> bool {
    l.starts_with([' ', '\t']) && l.trim_start().starts_with('#')
}

/// The byte range of the version in a requirement line pinned with `==`
/// (`name[extras] == version`, then nothing, a `;` marker or a comment), or
/// `None` for any other specifier.
fn pin_span(l: &str) -> Option<(usize, usize)> {
    let lead = l.len() - l.trim_start().len();
    let name_end = l[lead..]
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .map_or(l.len(), |e| lead + e);
    let mut p = name_end + (l[name_end..].len() - l[name_end..].trim_start().len());
    if l[p..].starts_with('[') {
        p += l[p..].find(']')? + 1;
        p += l[p..].len() - l[p..].trim_start().len();
    }
    let rest = l[p..].strip_prefix("==")?;
    if rest.starts_with('=') {
        return None;
    }
    let vs = l.len() - rest.trim_start().len();
    let ve = l[vs..]
        .find(|c: char| c.is_whitespace() || matches!(c, ';' | ',' | '#'))
        .map_or(l.len(), |e| vs + e);
    let tail = l[ve..].trim_start();
    (ve > vs && (tail.is_empty() || tail.starts_with([';', '#']))).then_some((vs, ve))
}

/// The usual three-way rule for one value: `None` when both sides changed
/// it differently.
fn three_way<T: PartialEq + Copy>(base: T, ours: T, theirs: T) -> Option<T> {
    if ours == theirs || theirs == base {
        Some(ours)
    } else if ours == base {
        Some(theirs)
    } else {
        None
    }
}

/// The merge for requirement files whose `==` pins changed (pip-compile
/// outputs bumped by Renovate, Dependabot or `pip-compile --upgrade`).
///
/// Each pinned requirement and its `# via` lines become one key line with
/// the version left out, and the key lines are merged as lines: a clean
/// merge there means the two sides agree on which packages are listed,
/// where, and with which extras and markers. When the line merge of the
/// key lines conflicts but both sides only inserted key lines (packages
/// added at the same place, such as both appended at the end), the key lines
/// get the insertions-only merge instead: a package added on both sides is
/// written once, or is a conflict when its extras or markers differ. Each
/// package's version and
/// `# via` block then get the three-way rule; when both sides bumped the
/// same pin, [`bump::pick_higher`] (PEP 440) keeps the higher version and
/// that side's `# via` block. A downgrade, a pin bumped on one side and
/// removed on the other, or a `# via` block changed on both sides without a
/// pin bump to choose by is a [`Structured::Conflict`]. Any other conflict
/// among the key lines, a package listed twice or pinned in one version but not
/// another, and a line continuation are [`Structured::Unsupported`].
fn merge_pins(base: &str, ours: &str, theirs: &str) -> Structured {
    let texts = [base, ours, theirs];
    if texts.iter().any(|s| {
        (!s.is_empty() && !s.ends_with('\n')) || s.lines().any(|l| l.trim_end().ends_with('\\'))
    }) {
        return Structured::Unsupported;
    }
    let (Some(b), Some(o), Some(t)) = (pin_view(base), pin_view(ours), pin_view(theirs)) else {
        return Structured::Unsupported;
    };
    let views = [&b, &o, &t];
    if views.iter().all(|v| v.pins.is_empty())
        || views.iter().any(|v| {
            v.unpinned
                .iter()
                .any(|n| views.iter().any(|w| w.pins.contains_key(n)))
        })
    {
        return Structured::Unsupported;
    }
    let keys = line::merge_lines(&b.keys, &o.keys, &t.keys, &line::Labels::default());
    let keys = if keys.is_clean() {
        keys.text
    } else {
        // Both sides inserted packages at the same place (often both
        // appended at the end): when the key lines are only insertions on
        // both sides, union them as the insertions-only merge does.
        match insertions_merge(Flavor::Requirements, &b.keys, &o.keys, &t.keys, true) {
            Structured::Clean(k) => k,
            r => return r,
        }
    };

    // Each package's merged pin, `None` when the merge removes it.
    let mut merged: HashMap<&str, Option<Pin<'_>>> = HashMap::new();
    for name in views.iter().flat_map(|v| v.pins.keys()) {
        if merged.contains_key(name.as_str()) {
            continue;
        }
        let (bp, op, tp) = (b.pins.get(name), o.pins.get(name), t.pins.get(name));
        let chosen = match three_way(
            bp.map(|p| p.version),
            op.map(|p| p.version),
            tp.map(|p| p.version),
        ) {
            Some(v) => v.map(|v| (v, None)),
            None => {
                let (Some(bp), Some(op), Some(tp)) = (bp, op, tp) else {
                    return Structured::conflict_on(name);
                };
                let side =
                    bump::pick_higher(bp.version, op.version, tp.version, bump::Scheme::Pep440);
                let Some(side) = side else {
                    return Structured::conflict_on(name);
                };
                bump::record(name, op.version, tp.version, side);
                match side {
                    bump::Side::Ours => Some((op.version, Some(op.via))),
                    bump::Side::Theirs => Some((tp.version, Some(tp.via))),
                }
            }
        };
        let pin = match (
            chosen,
            three_way(bp.map(|p| p.via), op.map(|p| p.via), tp.map(|p| p.via)),
        ) {
            (None, Some(None)) => None,
            (Some((version, _)), Some(Some(via))) => Some(Pin { version, via }),
            (Some((version, Some(via))), None) => Some(Pin { version, via }),
            _ => return Structured::conflict_on(name),
        };
        merged.insert(name, pin);
    }

    let mut out = String::with_capacity(ours.len().max(theirs.len()));
    // A line merge can put two additions of the same unpinned package
    // in different gaps. Each input pin view required unique names.
    let mut unpinned = HashMap::new();
    for k in keys.split_inclusive('\n') {
        let Some(line) = k.strip_prefix(PIN_KEY) else {
            if let Some((name, spec)) = requirement(k) {
                if let Some(previous) = unpinned.get(&name) {
                    return if previous == &spec {
                        Structured::Unsupported
                    } else {
                        Structured::conflict_on(&name)
                    };
                }
                unpinned.insert(name, spec);
            }
            out.push_str(k);
            continue;
        };
        let Some((name, _)) = requirement(line) else {
            return Structured::Unsupported;
        };
        // Taking the pin out of the map also catches a package written twice.
        let Some(pin) = merged.get_mut(name.as_str()).and_then(Option::take) else {
            return Structured::Unsupported;
        };
        let Some((head, tail)) = line.split_once(VERSION_SLOT) else {
            return Structured::Unsupported;
        };
        out.push_str(head);
        out.push_str(pin.version);
        out.push_str(tail);
        out.push_str(pin.via);
    }
    if merged.values().any(Option::is_some) {
        // A package the merge keeps but the key lines lost.
        return Structured::Unsupported;
    }
    Structured::Clean(out)
}

/// A requirements file cut at the lines that are no requirement (comments,
/// blank lines, options): `sections[i]` comes before `others[i]`, and the last
/// section after all of them.
#[derive(Clone)]
struct Sections<'a> {
    sections: Vec<Vec<&'a str>>,
    others: Vec<&'a str>,
    /// Each package's section, by normalized name.
    places: HashMap<String, usize>,
}

impl<'a> Sections<'a> {
    /// `None` without a final newline, with a `\r` or a line continuation, or
    /// when a package is listed twice.
    fn new(text: &'a str) -> Option<Self> {
        if !text.ends_with('\n') || text.contains('\r') {
            return None;
        }
        let mut sections = vec![Vec::new()];
        let mut others = Vec::new();
        let mut places = HashMap::new();
        for l in text.split_inclusive('\n') {
            if l.trim_end().ends_with('\\') {
                return None;
            }
            let Some((name, _)) = requirement(l) else {
                others.push(l);
                sections.push(Vec::new());
                continue;
            };
            if places.insert(name, others.len()).is_some() {
                return None;
            }
            sections.last_mut()?.push(l);
        }
        Some(Self {
            sections,
            others,
            places,
        })
    }

    fn text(&self) -> String {
        let mut out = String::new();
        for (i, section) in self.sections.iter().enumerate() {
            out.extend(section.iter().chain(self.others.get(i)).copied());
        }
        out
    }

    /// Whether `line` stands right under a comment.
    fn under_comment(&self, section: usize, line: &str) -> bool {
        let first = self.sections.get(section).and_then(|s| s.first());
        let above = section.checked_sub(1).and_then(|i| self.others.get(i));
        first == Some(&line) && above.is_some_and(|l| l.trim_start().starts_with('#'))
    }
}

/// Fewest packages a section must have for [`merge_removals`] to call it
/// sorted.
const SORTED_SECTION_MIN: usize = 5;

/// The merge for requirement files where one side only added packages and the
/// other only removed or reordered some (see the module docs). Clean only
/// where git's line merge conflicts, else [`Structured::Unsupported`].
fn merge_removals(base: &str, ours: &str, theirs: &str) -> Structured {
    let merged = add_beside_removals(base, ours, theirs)
        .or_else(|| add_beside_removals(base, theirs, ours))
        .filter(|_| !line::merge_lines(base, ours, theirs, &line::Labels::default()).is_clean());
    merged.map_or(Structured::Unsupported, Structured::Clean)
}

fn add_beside_removals(base: &str, adder: &str, remover: &str) -> Option<String> {
    let base_lines: Vec<&str> = base.split_inclusive('\n').collect();
    let adder_lines: Vec<&str> = adder.split_inclusive('\n').collect();
    insertions(&base_lines, &adder_lines)?;
    let [b, a, r] = [
        Sections::new(base)?,
        Sections::new(adder)?,
        Sections::new(remover)?,
    ];
    if a.others != b.others || r.others != b.others {
        return None;
    }
    // Package names are unique, so a line is one package.
    let known: HashSet<&str> = b.sections.iter().flatten().copied().collect();
    let left: HashSet<&str> = r.sections.iter().flatten().copied().collect();
    let moved = |s: &Sections| {
        let mut places = s.places.iter();
        places.any(|(name, at)| b.places.get(name).is_some_and(|was| was != at))
    };
    if !left.is_subset(&known) || moved(&a) || moved(&r) {
        return None;
    }

    let mut out = r.clone();
    let mut added = 0;
    for (i, section) in a.sections.iter().enumerate() {
        let target = out.sections.get_mut(i)?;
        let order = [Order::Bytes, Order::Caseless]
            .into_iter()
            .find(|o| target.len() >= SORTED_SECTION_MIN && o.holds(target));
        for (j, line) in section.iter().enumerate() {
            if known.contains(line) {
                continue;
            }
            let (name, _) = requirement(line)?;
            if b.places.contains_key(&name) || is_bare_file(line) {
                return None;
            }
            let at = match order {
                Some(o) => target.partition_point(|l| o.cmp(l, line) == Ordering::Less),
                None => {
                    let before = section.iter().take(j).rev();
                    before
                        .filter_map(|l| target.iter().position(|k| k == l))
                        .next()
                        .map_or(0, |p| p + 1)
                }
            };
            target.insert(at, line);
            added += 1;
        }
    }
    let gone = known.difference(&left);
    if added == 0 || gone.into_iter().any(|l| is_bare_file(l)) {
        return None;
    }
    // A comment above a removed package must not come to describe a new one.
    for (i, section) in out.sections.iter().enumerate() {
        let first = section.first().filter(|l| !known.contains(*l));
        if first.is_some_and(|l| out.under_comment(i, l) && !a.under_comment(i, l)) {
            return None;
        }
    }

    // The result lists what the remover kept and the new packages, once each.
    let text = out.text();
    let check = Sections::new(&text)?;
    let kept = r.places.keys().all(|n| check.places.contains_key(n));
    let new = a.places.keys().filter(|n| !b.places.contains_key(*n));
    let all_new = new.into_iter().all(|n| check.places.contains_key(n));
    (kept && all_new && check.places.len() == r.places.len() + added).then_some(text)
}

/// One package of a requirements file with a comment above each package.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Block<'a> {
    /// The whole block, without the final newline.
    text: &'a str,
    /// The comment lines, without the final newline.
    comments: &'a str,
    /// The requirement line, without the `# ` of a commented-out one.
    line: &'a str,
    /// Whether the requirement is commented out (`# foo==1.0`).
    disabled: bool,
}

impl<'a> Block<'a> {
    /// The block and its normalized package name, or `None` when `text` is
    /// not comment lines followed by one requirement.
    fn parse(text: &'a str) -> Option<(String, Self)> {
        let (comments, last) = text.rsplit_once('\n')?;
        let commented_out = |l: &'a str| l.strip_prefix("# ").filter(|p| pin_span(p).is_some());
        // A commented-out pin above another requirement: two packages.
        if !comments
            .split('\n')
            .all(|l| l.starts_with('#') && commented_out(l).is_none())
        {
            return None;
        }
        let disabled = commented_out(last);
        let line = disabled.unwrap_or(last);
        let (name, _) = requirement(line)?;
        let block = Block {
            text,
            comments,
            line,
            disabled: disabled.is_some(),
        };
        // `securetar==1.0` ends like an archive, but a pin has a name.
        let named = pin_span(line).is_some() || !is_bare_file(line);
        (line.trim() == line && named).then_some((name, block))
    }
}

/// A requirements file as [`merge_blocks`] sees it.
struct Blocks<'a> {
    /// The paragraphs before the first block.
    preamble: Vec<&'a str>,
    by_name: HashMap<String, Block<'a>>,
    /// The requirement lines, in the file's order.
    lines: Vec<&'a str>,
}

impl<'a> Blocks<'a> {
    /// `None` when a paragraph after the first block is not a block, a
    /// package is listed twice, or the paragraphs are not set apart by
    /// exactly one blank line.
    fn new(text: &'a str) -> Option<Self> {
        let body = text.strip_suffix('\n')?;
        if text.contains('\r') || body.lines().any(|l| l.trim_end().ends_with('\\')) {
            return None;
        }
        let mut blocks = Blocks {
            preamble: Vec::new(),
            by_name: HashMap::new(),
            lines: Vec::new(),
        };
        for paragraph in body.split("\n\n") {
            if paragraph.split('\n').any(str::is_empty) {
                return None;
            }
            match Block::parse(paragraph) {
                Some((name, block)) => {
                    blocks.lines.push(block.line);
                    if blocks.by_name.insert(name, block).is_some() {
                        return None;
                    }
                }
                None if blocks.lines.is_empty() => blocks.preamble.push(paragraph),
                None => return None,
            }
        }
        Some(blocks)
    }
}

/// The merge for sorted requirement files with a comment above each package
/// (see the module docs). Clean only where git's line merge conflicts, else
/// [`Structured::Unsupported`].
fn merge_blocks(base: &str, ours: &str, theirs: &str) -> Structured {
    merge_commented_blocks(base, ours, theirs)
        .filter(|_| !line::merge_lines(base, ours, theirs, &line::Labels::default()).is_clean())
        .map_or(Structured::Unsupported, Structured::Clean)
}

/// The comment lines of a block, none when it is absent.
fn comment_lines(block: Option<Block<'_>>) -> HashSet<&str> {
    block.map_or_else(HashSet::new, |v| v.comments.split('\n').collect())
}

fn merge_commented_blocks(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let b = Blocks::new(base)?;
    if b.lines.len() < SORTED_SECTION_MIN {
        return None;
    }
    let [o, t] = [Blocks::new(ours)?, Blocks::new(theirs)?];
    if o.preamble != b.preamble || t.preamble != b.preamble {
        return None;
    }
    let mut orders = Order::ALL.to_vec();
    orders.retain(|order| [&b, &o, &t].iter().all(|v| order.holds(&v.lines)));
    let order = *orders.first()?;

    let names: HashSet<&String> = [&b, &o, &t].iter().flat_map(|v| v.by_name.keys()).collect();
    let mut merged: Vec<Block> = Vec::with_capacity(names.len());
    // The comment lines each side added or removed.
    let mut ours_comments = HashSet::new();
    let mut theirs_comments = HashSet::new();
    // The comment lines of the packages both sides removed.
    let mut gone_comments = HashSet::new();
    let mut one_side_added = false;
    for name in names {
        let [was, our, their] = [&b, &o, &t].map(|v| v.by_name.get(name).copied());
        // A package both sides changed is a conflict; the higher version is
        // not picked, as its comment may have changed with it.
        merged.extend(three_way(was, our, their)?);
        if our == their {
            if our.is_none() {
                gone_comments.extend(comment_lines(was));
            }
            continue;
        }
        one_side_added |= was.is_none();
        if [was, our, their].iter().flatten().any(|v| v.disabled) {
            return None;
        }
        let old = comment_lines(was);
        ours_comments.extend(old.symmetric_difference(&comment_lines(our)).copied());
        theirs_comments.extend(old.symmetric_difference(&comment_lines(their)).copied());
    }
    // Both sides may have chosen a package for the same user of it.
    if !ours_comments.is_disjoint(&theirs_comments) {
        return None;
    }
    // One side may have replaced a package that the other only removed, or
    // replaced with something else.
    if !gone_comments.is_empty()
        && (one_side_added
            || !gone_comments.is_disjoint(&ours_comments)
            || !gone_comments.is_disjoint(&theirs_comments))
    {
        return None;
    }

    merged.sort_unstable_by(|x, y| order.cmp(x.line, y.line));
    let lines: Vec<&str> = merged.iter().map(|v| v.line).collect();
    if !orders.iter().all(|order| order.holds(&lines)) {
        return None;
    }
    let mut paragraphs = b.preamble;
    paragraphs.extend(merged.iter().map(|v| v.text));
    Some(paragraphs.join("\n\n") + "\n")
}

/// Whether a requirement line is a URL, a path or a file without a package
/// name (`name @ url` has one), so that [`requirement`]'s name for it is not
/// one.
fn is_bare_file(line: &str) -> bool {
    let Some((name, spec)) = requirement(line) else {
        return false;
    };
    let archives = ["whl", "zip", "gz", "tar", "bz2", "xz", "tbz", "tlz", "lzma"];
    if archives.iter().any(|end| name.ends_with(end)) {
        return true;
    }
    let after_extras = match spec.strip_prefix('[') {
        Some(extras) => match extras.split_once(']') {
            Some((_, rest)) => rest,
            None => return true,
        },
        None => &spec,
    };
    match after_extras.strip_prefix('@') {
        // `git@host:some/path` is no `name @ url`.
        Some(url) => !url.contains("://"),
        None => spec.contains(['/', '\\']),
    }
}

/// One side's insertions relative to the base.
struct Inserted<'a> {
    /// `gaps[g]`: the lines inserted before base line `g` (`g == base.len()`:
    /// at the end).
    gaps: Vec<Vec<&'a str>>,
    /// `unstable[g]`: a repeated line makes it unclear whether an insertion
    /// near gap `g` belongs to it or a neighbouring gap.
    unstable: Vec<bool>,
}

/// The side as the base plus inserted lines, or `None` when the side deleted,
/// edited or reordered a base line (the base is not a subsequence of it).
fn insertions<'a>(base: &[&str], side: &[&'a str]) -> Option<Inserted<'a>> {
    if side.len() < base.len() {
        return None;
    }
    // Earliest and latest positions of each base line in `side`.
    let mut early = Vec::with_capacity(base.len());
    let mut j = 0;
    for l in base {
        while j < side.len() && side[j] != *l {
            j += 1;
        }
        if j == side.len() {
            return None;
        }
        early.push(j);
        j += 1;
    }
    let mut late = vec![0; base.len()];
    let mut j = side.len();
    for (i, l) in base.iter().enumerate().rev() {
        loop {
            // `early` proves a match exists at or after early[i].
            j -= 1;
            if side[j] == *l {
                break;
            }
        }
        late[i] = j;
    }
    let mut gaps = vec![Vec::new(); base.len() + 1];
    let mut prev = 0;
    for (g, &pos) in early.iter().enumerate() {
        gaps[g].extend_from_slice(&side[prev..pos]);
        prev = pos + 1;
    }
    gaps[base.len()].extend_from_slice(&side[prev..]);
    let mut unstable = vec![false; base.len() + 1];
    for i in 0..base.len() {
        if early[i] != late[i] {
            unstable[i] = true;
            unstable[i + 1] = true;
        }
    }
    Some(Inserted { gaps, unstable })
}

/// An ignore-file pattern line (not blank, not a comment).
fn is_pattern(l: &str) -> bool {
    let t = l.trim();
    !t.is_empty() && !t.starts_with('#')
}

/// An ignore-file line that re-includes (`!pattern`).
fn is_negation(l: &str) -> bool {
    l.trim_start().starts_with('!')
}

/// Whether `text`, a clean merge of `sides`, lists a package more often than
/// each of them does: pip refuses a package that is required twice.
pub(super) fn required_twice(sides: [&str; 3], text: &str) -> bool {
    let count = |v: &str| {
        let mut names: HashMap<String, usize> = HashMap::new();
        for (name, _) in v.lines().filter_map(requirement) {
            *names.entry(name).or_default() += 1;
        }
        names
    };
    let sides = sides.map(count);
    count(text)
        .iter()
        .any(|(name, n)| *n > 1 && sides.iter().all(|s| s.get(name).copied().unwrap_or(0) < *n))
}

/// A requirement line as (normalized package name, specifier without spaces
/// or comment), or `None` for blank lines, comments and options (`-r`, `-e`,
/// `--index-url`, ...).
fn requirement(l: &str) -> Option<(String, String)> {
    let l = match l.find(" #").or_else(|| l.find("\t#")) {
        Some(i) => &l[..i],
        None => l,
    };
    let l = l.trim();
    if !l.chars().next()?.is_ascii_alphanumeric() {
        return None;
    }
    let end = l
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(l.len());
    let name: String = l[..end]
        .chars()
        .map(|c| match c {
            '_' | '.' => '-',
            c => c.to_ascii_lowercase(),
        })
        .collect();
    let spec: String = l[end..].chars().filter(|c| !c.is_whitespace()).collect();
    Some((name, spec))
}

/// Fewest lines base must have for [`merge_text_list`]: a short file can be
/// sorted by chance.
const TEXT_LIST_MIN_LINES: usize = 20;

/// Whether a file may be a sorted or headed list by its
/// path: `*.txt`, but no name known to hold something else (a license,
/// `CMakeLists.txt`, `robots.txt`, `llms.txt`, pip requirements, also by
/// their directory). [`merge_text_list`] decides by content.
pub(super) fn is_text_list_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".txt") else {
        return false;
    };
    let never = ["license", "licence", "cmakelists", "robots", "llms"];
    let pip = path.components().any(|c| {
        let c = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        c.contains("requirements") || c.contains("constraints")
    });
    !never.iter().any(|n| stem.starts_with(n)) && !pip && crate::Language::from_path(path).is_none()
}

/// A sort order a text list may be in. Lines that compare equal count as a
/// repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    /// By bytes (`LC_ALL=C sort`).
    Bytes,
    /// By bytes, ASCII letters lowercased.
    Caseless,
    /// As JavaScript's `localeCompare` for `en-US` orders ASCII text:
    /// punctuation, digits, then letters whatever their case.
    Locale,
}

/// ASCII characters in [`Order::Locale`], letters lowercased.
const LOCALE_ORDER: &[u8; 69] =
    b" _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789abcdefghijklmnopqrstuvwxyz";

/// Each byte's place in [`LOCALE_ORDER`].
const LOCALE_RANK: [u8; 256] = {
    let mut rank = [u8::MAX; 256];
    let mut i = 0;
    while i < LOCALE_ORDER.len() {
        rank[LOCALE_ORDER[i] as usize] = i as u8;
        rank[LOCALE_ORDER[i].to_ascii_uppercase() as usize] = i as u8;
        i += 1;
    }
    rank
};

impl Order {
    const ALL: [Order; 3] = [Order::Bytes, Order::Caseless, Order::Locale];

    fn cmp(self, a: &str, b: &str) -> Ordering {
        let by = |f: fn(u8) -> u8| a.bytes().map(f).cmp(b.bytes().map(f));
        match self {
            Order::Bytes => a.cmp(b),
            Order::Caseless => by(|c| c.to_ascii_lowercase()),
            Order::Locale => by(|c| LOCALE_RANK[c as usize]),
        }
    }

    /// Whether `lines` are strictly increasing in this order.
    fn holds(self, lines: &[&str]) -> bool {
        (self != Order::Locale || lines.iter().all(|l| l.is_ascii()))
            && lines
                .windows(2)
                .all(|w| self.cmp(w[0], w[1]) == Ordering::Less)
    }
}

/// The lines of one version of a text list; `None` when it is empty, has no
/// final newline, or holds a line that is no list entry (blank, indented,
/// with trailing space or a control character, or a comment or negation).
fn text_list_lines(text: &str) -> Option<Vec<&str>> {
    let lines: Vec<&str> = text.strip_suffix('\n')?.split('\n').collect();
    lines
        .iter()
        .all(|l| {
            !l.is_empty()
                && l.trim() == *l
                && !l.contains(char::is_control)
                && !["#", "//", "!"].iter().any(|p| l.starts_with(p))
        })
        .then_some(lines)
}

/// What a list entry is about: the line, lowercased, up to the first
/// character after its first that may start a value or a note (`foo` for
/// `foo=1` and `Foo # flaky`).
pub(super) fn text_list_key(line: &str) -> String {
    let end = line
        .char_indices()
        .skip(1)
        .find(|(_, c)| c.is_whitespace() || "=:,;|#@<>~!".contains(*c))
        .map_or(line.len(), |(i, _)| i);
    line[..end].to_lowercase()
}

/// A line of a text list and the versions that hold it.
struct ListRow<'a> {
    line: &'a str,
    base: bool,
    /// Ours, theirs.
    sides: [bool; 2],
}

impl ListRow<'_> {
    fn removed(&self, side: usize) -> bool {
        self.base && !self.sides[side]
    }

    fn added(&self, side: usize) -> bool {
        !self.base && self.sides[side]
    }

    /// Added by `side` only.
    fn added_alone(&self, side: usize) -> bool {
        self.added(side) && !self.sides[1 - side]
    }
}

/// Merge three versions of a sorted list with no repeats, one entry a line,
/// that git's line merge conflicts on: every kept and added line, sorted.
/// Only [`Structured::Clean`] or [`Structured::Unsupported`]; see the module
/// docs for what is refused.
pub(super) fn merge_text_list(base: &str, ours: &str, theirs: &str) -> Structured {
    text_list_union(base, ours, theirs).map_or(Structured::Unsupported, Structured::Clean)
}

fn text_list_union(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let versions = [
        text_list_lines(base)?,
        text_list_lines(ours)?,
        text_list_lines(theirs)?,
    ];
    if versions[0].len() < TEXT_LIST_MIN_LINES {
        return None;
    }
    let orders: Vec<Order> = Order::ALL
        .into_iter()
        .filter(|o| versions.iter().all(|v| o.holds(v)))
        .collect();
    let first = *orders.first()?;
    let mut all = versions.concat();
    all.sort_by(|a, b| first.cmp(a, b));
    all.dedup();
    // Where the orders place a new line differently, or two lines differ only
    // in case, the right result is unclear.
    if !orders.iter().all(|o| o.holds(&all)) {
        return None;
    }

    // Every version is a subsequence of `all`, so one walk finds who has what.
    let mut rest = versions.each_ref().map(|v| v.iter().peekable());
    let rows: Vec<ListRow> = all
        .into_iter()
        .map(|line| {
            let [base, ours, theirs] = rest
                .each_mut()
                .map(|r| r.next_if(|l| **l == line).is_some());
            let sides = [ours, theirs];
            ListRow { line, base, sides }
        })
        .collect();
    if both_renamed(&rows) || keys_clash(&rows) || unclear_change(&rows) {
        return None;
    }

    let mut out = String::with_capacity(ours.len() + theirs.len());
    for r in rows.iter().filter(|r| !r.removed(0) && !r.removed(1)) {
        out.push_str(r.line);
        out.push('\n');
    }
    Some(out)
}

/// Whether both sides removed a line and either added one the other lacks:
/// they may have changed that line in two ways.
fn both_renamed(rows: &[ListRow]) -> bool {
    rows.iter().any(|r| r.removed(0) && r.removed(1))
        && rows.iter().any(|r| r.added_alone(0) || r.added_alone(1))
}

/// Whether one side added an entry with the key of one the other side removed
/// or added (`foo=1` against `foo=2`).
fn keys_clash(rows: &[ListRow]) -> bool {
    (0..2).any(|side| {
        let other = 1 - side;
        let touched: HashSet<String> = rows
            .iter()
            .filter(|r| r.removed(other) || r.added_alone(other))
            .map(|r| text_list_key(r.line))
            .collect();
        rows.iter()
            .any(|r| r.added_alone(side) && touched.contains(&text_list_key(r.line)))
    })
}

/// Whether, between two lines all versions share, both sides changed
/// something and one of them both removed and added lines, but not exactly
/// one of each.
fn unclear_change(rows: &[ListRow]) -> bool {
    rows.split(|r| r.base && r.sides == [true; 2])
        .any(|region| {
            let [ours, theirs] = [0, 1].map(|side| {
                let removed = region.iter().filter(|r| r.removed(side)).count();
                let added = region.iter().filter(|r| r.added(side)).count();
                (removed, added)
            });
            let unclear = |(removed, added)| removed > 0 && added > 0 && (removed, added) != (1, 1);
            ours != (0, 0) && theirs != (0, 0) && (unclear(ours) || unclear(theirs))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line;
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};
    use std::path::Path;

    fn clean(r: Structured) -> String {
        match r {
            Structured::Clean(s) => s,
            other => panic!("expected clean, got {other:?}"),
        }
    }

    #[test]
    fn blank_only_insertion_is_kept() {
        for flavor in [Flavor::Requirements, Flavor::Ignore] {
            for (base, ours, theirs, expected) in [
                ("", "", "\n", "\n"),
                ("", "\n", "", "\n"),
                ("a\n", "a\n", "a\n\n", "a\n\n"),
                ("a\nb\n", "a\nb\n", "a\n\n\nb\n", "a\n\n\nb\n"),
                ("", "\n", "\n", "\n"),
            ] {
                assert_eq!(
                    clean(merge(flavor, base, ours, theirs)),
                    expected,
                    "{flavor:?}"
                );
            }
        }
    }

    #[test]
    fn duplicate_pin_in_another_gap_leaves_no_separator() {
        let ours = "requests==2.31.0\nflask==3.0.0\n";
        let theirs = "flask==3.0.0\n\nrequests==2.31.0\n";
        assert_eq!(
            clean(merge(
                Flavor::Requirements,
                "requests==2.31.0\n",
                ours,
                theirs
            )),
            ours
        );
    }

    #[test]
    fn driver_keeps_blank_insertion_in_empty_requirements() {
        let report = merge_files_report(
            Path::new("requirements.txt"),
            "",
            "",
            "\n",
            &MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(report.outcome, MergeOutcome::Clean("\n".into()));
    }

    #[test]
    fn flavor_by_name() {
        let cases: &[(&str, Option<Flavor>)] = &[
            ("requirements.txt", Some(Flavor::Requirements)),
            ("requirements-dev.txt", Some(Flavor::Requirements)),
            ("constraints.txt", Some(Flavor::Requirements)),
            ("requirements*.txt", Some(Flavor::Requirements)),
            (".gitignore", Some(Flavor::Ignore)),
            (".dockerignore", Some(Flavor::Ignore)),
            (".npmignore", Some(Flavor::Ignore)),
            ("requirements.in", None),
            ("notes.txt", None),
            ("gitignore", None),
        ];
        for (name, want) in cases {
            assert_eq!(flavor_for_name(name), *want, "{name}");
        }
    }

    #[test]
    fn line_set_both_add_merge_clean() {
        use Flavor::{Ignore, Requirements};
        // (name, flavor, base, ours, theirs, expected)
        let cases: &[(&str, Flavor, &str, &str, &str, &str)] = &[
            (
                "end of file",
                Ignore,
                "target/\n*.log\n",
                "target/\n*.log\n.env\n",
                "target/\n*.log\nnode_modules/\n",
                "target/\n*.log\n.env\nnode_modules/\n",
            ),
            (
                "end of file, requirements",
                Requirements,
                "flask==3.0.0\nrequests==2.31.0\n",
                "flask==3.0.0\nrequests==2.31.0\nnumpy==1.26.4\n",
                "flask==3.0.0\nrequests==2.31.0\npandas==2.2.0\n",
                "flask==3.0.0\nrequests==2.31.0\nnumpy==1.26.4\npandas==2.2.0\n",
            ),
            (
                "middle of file, same place",
                Requirements,
                "aiohttp==3.9.1\nzope==5.0\n",
                "aiohttp==3.9.1\nclick==8.1.7\nzope==5.0\n",
                "aiohttp==3.9.1\ndjango==5.0\nzope==5.0\n",
                "aiohttp==3.9.1\nclick==8.1.7\ndjango==5.0\nzope==5.0\n",
            ),
            (
                "middle of file, different places",
                Ignore,
                "a\nb\nc\n",
                "a\nx\nb\nc\n",
                "a\nb\ny\nc\nz\n",
                "a\nx\nb\ny\nc\nz\n",
            ),
            (
                "same line added on both sides",
                Ignore,
                "dist/\n",
                "dist/\n.env\ncoverage/\n",
                "dist/\n.env\n.cache/\n",
                "dist/\n.env\ncoverage/\n.cache/\n",
            ),
            (
                "same package and pin on both sides, different places",
                Requirements,
                "a==1\nm==1\n",
                "a==1\nNumPy == 1.26  # math\nm==1\n",
                "a==1\nm==1\nnumpy==1.26\nz==2\n",
                "a==1\nNumPy == 1.26  # math\nm==1\nz==2\n",
            ),
            (
                "blank lines and comments",
                Ignore,
                "# build\ntarget/\n",
                "# build\ntarget/\n\n# editors\n.idea/\n",
                "# build\ntarget/\n\n# os\n.DS_Store\n",
                "# build\ntarget/\n\n# editors\n.idea/\n\n# os\n.DS_Store\n",
            ),
            (
                "same comment block on both sides",
                Requirements,
                "flask==3.0.0\n",
                "flask==3.0.0\n\n# dev\npytest==8.0.0\n",
                "flask==3.0.0\n\n# dev\npytest==8.0.0\nruff==0.3.0\n",
                "flask==3.0.0\n\n# dev\npytest==8.0.0\nruff==0.3.0\n",
            ),
            (
                "only blank lines left from theirs",
                Ignore,
                "a\n",
                "a\n\nb\n",
                "a\n\nb\n\n",
                "a\n\nb\n",
            ),
            (
                "negation on one side only, separate places",
                Ignore,
                "*.log\nbuild/\n",
                "*.log\n!keep.log\nbuild/\n",
                "*.log\nbuild/\nout/\n",
                "*.log\n!keep.log\nbuild/\nout/\n",
            ),
            ("empty base", Ignore, "", "a\n", "b\n", "a\nb\n"),
            (
                "crlf",
                Ignore,
                "a\r\n",
                "a\r\nb\r\n",
                "a\r\nc\r\n",
                "a\r\nb\r\nc\r\n",
            ),
        ];
        for (name, flavor, base, ours, theirs, want) in cases {
            let got = clean(merge(*flavor, base, ours, theirs));
            assert_eq!(got, *want, "{name}");
        }
        // Through the driver: a real path, reported as a structured merge,
        // where git's line merge conflicts.
        let (b, o, t) = (
            "target/\n*.log\n",
            "target/\n*.log\n.env\n",
            "target/\n*.log\nnode_modules/\n",
        );
        let git = line::merge_lines(b, o, t, &line::Labels::default());
        assert!(!git.is_clean());
        for path in [
            "web/.gitignore",
            ".dockerignore",
            "requirements-dev.txt",
            // yonk-fqdj: a requirements file named by its directory.
            "requirements/dev.txt",
            "backend/requirements/docs.in",
            "constraints/py311.txt",
            "svc/constraints/pins.in",
        ] {
            let r = merge_files_report(Path::new(path), b, o, t, &MergeOptions::default()).unwrap();
            assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean("target/\n*.log\n.env\nnode_modules/\n".into()),
                "{path}"
            );
        }
    }

    /// yonk-fqdj: the driver picks the requirements merge for a file in a
    /// `requirements/` or `constraints/` directory (a both-sides `==` bump
    /// merges cleanly), and leaves the same text elsewhere to the line merge.
    #[test]
    fn driver_dispatches_requirements_dirs() {
        let b = "flask==3.0.0\nrequests==2.31.0\n";
        let o = "flask==3.0.1\nrequests==2.31.0\n";
        let t = "flask==3.0.2\nrequests==2.31.0\n";
        let opts = MergeOptions::default();
        for path in [
            "requirements/base.txt",
            "a/b/requirements/dev.in",
            "constraints/py311.txt",
            "constraints/tests.in",
        ] {
            let r = merge_files_report(Path::new(path), b, o, t, &opts).unwrap();
            assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean("flask==3.0.2\nrequests==2.31.0\n".into()),
                "{path}"
            );
        }
        for path in [
            "docs/pins.txt",
            "requirements/dev.cfg",
            "my-requirements/dev.txt",
        ] {
            let r = merge_files_report(Path::new(path), b, o, t, &opts).unwrap();
            assert_ne!(r.strategy, MergeStrategy::Entity, "{path}");
            assert!(
                matches!(r.outcome, MergeOutcome::Conflict { .. }),
                "{path}: {:?}",
                r.outcome
            );
        }
    }

    #[test]
    fn line_set_deletion_defers_to_line_merge() {
        use Flavor::{Ignore, Requirements};
        // (name, path, flavor, base, ours, theirs)
        let cases: &[(&str, &str, Flavor, &str, &str, &str)] = &[
            (
                "deleted line",
                ".gitignore",
                Ignore,
                "a\nb\nc\n",
                "a\nc\nx\n",
                "a\nb\nc\ny\n",
            ),
            (
                // yonk-sayq: an edited pin beside insertions at the same
                // place merges (see
                // `pin_bumps_beside_same_place_insertions_merge_clean`), but
                // not when a line is also deleted there.
                "edited pin, deleted line",
                "requirements.txt",
                Requirements,
                "flask==3.0.0\nrequests==2.31.0\n",
                "flask==3.0.1\nrequests==2.31.0\nnumpy==1\n",
                "flask==3.0.0\npandas==2\n",
            ),
            (
                "reordered",
                ".npmignore",
                Ignore,
                "a\nb\n",
                "b\na\nc\n",
                "a\nb\nd\n",
            ),
            (
                "negation at the same place",
                ".gitignore",
                Ignore,
                "*.log\n",
                "*.log\n!keep.log\n",
                "*.log\nkeep.log\n",
            ),
            (
                "same pattern at different places",
                ".gitignore",
                Ignore,
                "a\n!b\n",
                "a\nb\n!b\n",
                "a\n!b\nb\n",
            ),
            (
                "no final newline",
                ".gitignore",
                Ignore,
                "a\n",
                "a\nb",
                "a\nc\n",
            ),
            (
                "ambiguous insertion point",
                ".gitignore",
                Ignore,
                "a\n\nb\n",
                "a\n\nc\n\nb\n",
                "a\n\nd\nb\n",
            ),
            (
                "line continuation",
                "requirements.txt",
                Requirements,
                "a==1 \\\n    --hash=sha256:00\n",
                "a==1 \\\n    --hash=sha256:00\nb==1\n",
                "a==1 \\\n    --hash=sha256:00\nc==1\n",
            ),
        ];
        for (name, path, flavor, base, ours, theirs) in cases {
            assert_eq!(
                merge(*flavor, base, ours, theirs),
                Structured::Unsupported,
                "{name}"
            );
            let opts = MergeOptions::default();
            let r = merge_files_report(Path::new(path), base, ours, theirs, &opts).unwrap();
            let lm = line::merge_lines_with_options(
                base,
                ours,
                theirs,
                &line::Labels::default(),
                &opts.line,
            );
            assert_eq!(r.outcome.text(), lm.text, "{name}: not the line merge");
            assert_eq!(r.outcome.conflicts(), lm.conflicts, "{name}");
            assert_ne!(r.strategy, MergeStrategy::Entity, "{name}");
        }
    }

    #[test]
    fn repeated_constraints_are_not_clean_in_either_order() {
        for (base, ours, theirs) in [
            ("", "x>=1\nx>=2\n", "x>=1\n"),
            ("a==1\n", "x>=1\na==2\n", "a==1\nx>=2\n"),
            ("a==1\n", "x>=1\na==2\n", "a==1\nx>=1\n"),
        ] {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                assert!(!matches!(
                    merge(Flavor::Requirements, base, o, t),
                    Structured::Clean(_)
                ));
            }
        }
    }

    #[test]
    fn requirements_conflicting_pins_conflict() {
        // (name, base, ours, theirs, the clashing package, normalized)
        let cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "same place",
                "flask==3.0.0\n",
                "flask==3.0.0\nnumpy==1.26.4\n",
                "flask==3.0.0\nnumpy==2.0.0\n",
                "numpy",
            ),
            (
                "different places, normalized names",
                "a==1\nm==1\n",
                "a==1\nPy_Yaml==6.0\nm==1\n",
                "a==1\nm==1\npy-yaml>=6.0.1\n",
                "py-yaml",
            ),
            (
                "pinned and unpinned",
                "a==1\n",
                "a==1\nrich\n",
                "a==1\nrich==13.7\n",
                "rich",
            ),
        ];
        for (name, base, ours, theirs, key) in cases {
            assert_eq!(
                merge(Flavor::Requirements, base, ours, theirs),
                Structured::Conflict(Some(key.to_string())),
                "{name}"
            );
            let r = merge_files_report(
                Path::new("requirements.txt"),
                base,
                ours,
                theirs,
                &MergeOptions::default(),
            )
            .unwrap();
            assert!(r.outcome.conflicts() > 0, "{name}: {r:?}");
            assert!(r.outcome.text().contains("<<<<<<< ours\n"), "{name}");
        }
    }

    #[test]
    fn requirement_lines_parse() {
        let cases: &[(&str, Option<(&str, &str)>)] = &[
            ("Flask==3.0\n", Some(("flask", "==3.0"))),
            (
                "zope.interface >= 6 # pinned\n",
                Some(("zope-interface", ">=6")),
            ),
            (
                "requests[socks]==2.31\n",
                Some(("requests", "[socks]==2.31")),
            ),
            ("# comment\n", None),
            ("-r base.txt\n", None),
            ("--index-url https://x\n", None),
            ("\n", None),
        ];
        for (l, want) in cases {
            let got = requirement(l);
            let want = want.map(|(n, s)| (n.to_owned(), s.to_owned()));
            assert_eq!(got, want, "{l:?}");
        }
    }

    #[test]
    fn requirements_dir_is_routed() {
        use crate::structured::{format_for, Format};
        let cases: &[(&str, Option<Flavor>)] = &[
            ("requirements/dev.txt", Some(Flavor::Requirements)),
            ("requirements/docs.in", Some(Flavor::Requirements)),
            ("requirements/tests.txt", Some(Flavor::Requirements)),
            ("backend/requirements/prod.txt", Some(Flavor::Requirements)),
            ("constraints/py311.txt", Some(Flavor::Requirements)),
            ("requirements-dev.txt", Some(Flavor::Requirements)),
            ("web/.gitignore", Some(Flavor::Ignore)),
            ("docs/notes.txt", None),
            ("notes.txt", None),
            ("requirements/README.md", None),
            ("requirements/.txt", None),
            ("my-requirements/dev.txt", None),
        ];
        for (path, want) in cases {
            assert_eq!(flavor_for_path(Path::new(path)), *want, "{path}");
            if let Some(f) = want {
                assert_eq!(
                    format_for(Path::new(path)),
                    Some(Format::LineSet(*f)),
                    "{path}"
                );
            }
        }
        assert_eq!(
            format_for(Path::new("docs/notes.txt")),
            Some(Format::HeadedList)
        );
    }

    /// The fixture under `tests/fixtures/bumps/requirements/<case>`.
    fn bump_fixture(case: &str) -> [String; 4] {
        let dir = crate::test_support::manifest_dir()
            .join("../../tests/fixtures/bumps/requirements")
            .join(case);
        ["base", "ours", "theirs", "expected"]
            .map(|n| std::fs::read_to_string(dir.join(format!("{n}.txt"))).unwrap())
    }

    /// flask 4e6384da325f, `requirements/dev.txt`: `pip-compile --upgrade`
    /// on 3.0.x and on main bumped the same pins (cryptography 42.0.8 and
    /// 43.0.0, mypy 1.10.1 and 1.11.1, pre-commit 3.7.1 and 3.8.0, ...) and
    /// main dropped the trailing "unsafe" comment. Git conflicts; the human
    /// merge kept the higher pins.
    #[test]
    fn pip_compile_both_bump() {
        let [base, ours, theirs, expected] = bump_fixture("pip_compile_both_bump");
        let git = line::merge_lines(&base, &ours, &theirs, &line::Labels::default());
        assert!(!git.is_clean());
        let got = clean(merge(Flavor::Requirements, &base, &ours, &theirs));
        assert_eq!(got, expected);
        for (pin, via) in [
            ("cryptography==43.0.0\n", "    # via -r typing.txt\n"),
            ("mypy==1.11.1\n", "    # via -r typing.txt\n"),
            ("pre-commit==3.8.0\n", "    # via -r dev.in\n"),
        ] {
            assert!(got.contains(&format!("{pin}{via}")), "{pin}");
        }
        // The `# via` blocks are those of the inputs, line for line.
        let via = |s: &str| s.lines().filter(|l| is_via(l)).count();
        assert_eq!(via(&got), via(&theirs));
        // Swapping sides picks the same pins.
        assert_eq!(
            clean(merge(Flavor::Requirements, &base, &theirs, &ours)),
            expected
        );
        // Through the driver, by its real path.
        let r = merge_files_report(
            Path::new("requirements/dev.txt"),
            &base,
            &ours,
            &theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.outcome, MergeOutcome::Clean(expected));
    }

    #[test]
    fn pin_bumps_merge_clean() {
        // (name, base, ours, theirs, expected)
        let cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "higher pin from either side",
                "a==1.0\n    # via x\nb==2.0\n    # via y\n",
                "a==1.2\n    # via x\nb==2.1\n    # via y\n",
                "a==1.1\n    # via x\nb==2.3\n    # via y\n",
                "a==1.2\n    # via x\nb==2.3\n    # via y\n",
            ),
            (
                "via block taken from the chosen side",
                "a==1.0\n    # via x\nz==1\n",
                "a==1.1\n    # via\n    #   x\n    #   y\nz==1\n",
                "a==2.0\n    # via\n    #   x\n    #   w\nz==1\n",
                "a==2.0\n    # via\n    #   x\n    #   w\nz==1\n",
            ),
            (
                "one side bumps, the other edits the via block",
                "a==1.0\n    # via x\n",
                "a==1.1\n    # via x\n",
                "a==1.0\n    # via\n    #   x\n    #   y\n",
                "a==1.1\n    # via\n    #   x\n    #   y\n",
            ),
            (
                "one side bumps, the other adds a marker",
                "a==1.0\nb==1\n",
                "a==1.1\nb==1\n",
                "a==1.0 ; python_version < \"3.12\"\nb==1\n",
                "a==1.1 ; python_version < \"3.12\"\nb==1\n",
            ),
            (
                "bumps beside an added and a removed package",
                "# header\na==1.0\nb==1.0\nc==1.0\nd==1.0\n",
                "# header\na==1.1\nab==3.0\nb==1.0\nc==1.0\nd==1.0\n",
                "# header\na==1.3\nb==1.0\nc==1.0\n",
                "# header\na==1.3\nab==3.0\nb==1.0\nc==1.0\n",
            ),
            (
                "extras, spaces and comments kept",
                "requests[socks] == 2.31.0  # net\n",
                "requests[socks] == 2.32.0  # net\n",
                "requests[socks] == 2.32.3  # net\n",
                "requests[socks] == 2.32.3  # net\n",
            ),
            (
                "pre-releases and normalized names",
                "Zope.Interface==6.0\n",
                "Zope.Interface==7.0rc1\n",
                "Zope.Interface==6.4.post1\n",
                "Zope.Interface==7.0rc1\n",
            ),
            (
                "crlf",
                "a==1.0\r\n    # via x\r\n",
                "a==1.1\r\n    # via x\r\n",
                "a==1.2\r\n    # via x\r\n",
                "a==1.2\r\n    # via x\r\n",
            ),
        ];
        for (name, base, ours, theirs, want) in cases {
            let got = merge(Flavor::Requirements, base, ours, theirs);
            assert_eq!(got, Structured::Clean((*want).into()), "{name}");
        }
    }

    #[test]
    fn pin_bump_vs_removal_conflicts() {
        // (name, base, ours, theirs)
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "bumped on one side, removed on the other",
                "a==1.0\n    # via x\nb==1.0\n    # via y\n",
                "a==1.1\n    # via x\nb==1.1\n    # via y\n",
                "a==1.2\n    # via x\n",
            ),
            (
                "removed with its via block, bumped",
                "a==1.0\n    # via x\nb==1.0\n",
                "b==1.0\n",
                "a==1.1\n    # via x\nb==1.0\n",
            ),
            (
                "downgrade on one side",
                "a==1.5\nb==1\n",
                "a==1.4\nb==1\n",
                "a==1.6\nb==1\n",
            ),
            (
                "same version, via blocks differ",
                "a==1.0\n    # via x\n",
                "a==1.1\n    # via y\n",
                "a==1.1\n    # via z\n",
            ),
            (
                "via block edited on both sides, pin on one",
                "a==1.0\n    # via x\n",
                "a==1.1\n    # via y\n",
                "a==1.0\n    # via z\n",
            ),
        ];
        for (name, base, ours, theirs) in cases {
            assert!(
                merge(Flavor::Requirements, base, ours, theirs).is_conflict(),
                "{name}"
            );
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let r = merge_files_report(
                    Path::new("requirements/dev.txt"),
                    base,
                    o,
                    t,
                    &MergeOptions::default(),
                )
                .unwrap();
                assert!(r.outcome.conflicts() > 0, "{name}: {r:?}");
            }
        }
    }

    #[test]
    fn pin_changes_beyond_bumps_defer_to_line_merge() {
        // (name, base, ours, theirs)
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "markers changed on both sides",
                "a==1.0\n",
                "a==1.1 ; python_version < \"3.12\"\n",
                "a==1.2 ; sys_platform == \"linux\"\n",
            ),
            (
                "extras changed on both sides",
                "a==1.0\n",
                "a[x]==1.1\n",
                "a[y]==1.2\n",
            ),
            (
                "pinned on one side, a range on the other",
                "a==1.0\n",
                "a==1.1\n",
                "a>=1.0\n",
            ),
            (
                "url on one side",
                "a==1.0\n",
                "a==1.1\n",
                "a @ https://example.com/a-1.2.tar.gz\n",
            ),
            (
                "-r line changed on both sides",
                "-r base.txt\na==1.0\n",
                "-r common.txt\na==1.1\n",
                "-r shared.txt\na==1.2\n",
            ),
            (
                "same package listed twice",
                "a==1.0\na==1.0 ; python_version < \"3\"\n",
                "a==1.1\na==1.0 ; python_version < \"3\"\n",
                "a==1.2\na==1.0 ; python_version < \"3\"\n",
            ),
            (
                "hashes",
                "a==1.0 \\\n    --hash=sha256:00\n",
                "a==1.1 \\\n    --hash=sha256:11\n",
                "a==1.2 \\\n    --hash=sha256:22\n",
            ),
            (
                "both sides insert at the same place beside an edited marker",
                "a==1.0\nz==1\n",
                "a==1.1 ; python_version < \"3.12\"\nb==1\nz==1\n",
                "a==1.0 ; sys_platform == \"linux\"\nc==1\nz==1\n",
            ),
            (
                "both sides insert, one deletes a comment",
                "# top\na==1.0\n",
                "a==1.1\nb==1\n",
                "# top\na==1.0\nc==1\n",
            ),
        ];
        for (name, base, ours, theirs) in cases {
            assert_eq!(
                merge(Flavor::Requirements, base, ours, theirs),
                Structured::Unsupported,
                "{name}"
            );
        }
    }

    /// yonk-sayq: packages both sides inserted at the same place merge
    /// alongside pin bumps, where git's line merge conflicts.
    #[test]
    fn pin_bumps_beside_same_place_insertions_merge_clean() {
        // (name, base, ours, theirs, expected)
        let cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "both sides append at the end beside a bump",
                "a==1.0\n",
                "a==1.1\nb==1\n",
                "a==1.0\nc==1\n",
                "a==1.1\nb==1\nc==1\n",
            ),
            (
                "both bump the same pin and append",
                "a==1.0\n    # via x\n",
                "a==1.2\n    # via x\nb==1\n    # via a\n",
                "a==1.1\n    # via x\nc==2\n    # via a\n",
                "a==1.2\n    # via x\nb==1\n    # via a\nc==2\n    # via a\n",
            ),
            (
                "same place in the middle, via blocks travel",
                "a==1.0\n    # via x\nz==1.0\n    # via y\n",
                "a==1.0\n    # via x\nb==1\n    # via a\nz==1.1\n    # via y\n",
                "a==1.3\n    # via x\nc==1\n    # via z\nz==1.0\n    # via y\n",
                "a==1.3\n    # via x\nb==1\n    # via a\nc==1\n    # via z\nz==1.1\n    # via y\n",
            ),
            (
                "same package and pin added on both sides",
                "a==1.0\n",
                "a==1.1\nb==1\nd==1\n",
                "a==1.0\nc==1\nd==1\n",
                "a==1.1\nb==1\nd==1\nc==1\n",
            ),
            (
                "same package and pin added at different places",
                "a==1.0\nm==1\n",
                "a==1.1\nd==1\nm==1\nb==1\n",
                "a==1.0\nm==1\nc==1\nd==1\n",
                "a==1.1\nd==1\nm==1\nb==1\nc==1\n",
            ),
            (
                "unpinned lines, comments and blank lines",
                "a==1.0\n",
                "a==1.1\n\n# dev\npytest>=8\n",
                "a==1.0\n\n# dev\nruff\n",
                "a==1.1\n\n# dev\npytest>=8\nruff\n",
            ),
            (
                "crlf",
                "a==1.0\r\n",
                "a==1.1\r\nb==1\r\n",
                "a==1.0\r\nc==1\r\n",
                "a==1.1\r\nb==1\r\nc==1\r\n",
            ),
        ];
        for (name, base, ours, theirs, want) in cases {
            let git = line::merge_lines(base, ours, theirs, &line::Labels::default());
            assert!(!git.is_clean(), "{name}: git merges it already");
            let got = merge(Flavor::Requirements, base, ours, theirs);
            assert_eq!(got, Structured::Clean((*want).into()), "{name}");
            // Swapping sides keeps the same lines and pins.
            let swapped = clean(merge(Flavor::Requirements, base, theirs, ours));
            let mut a: Vec<&str> = swapped.lines().filter(|l| !is_via(l)).collect();
            let mut b: Vec<&str> = want.lines().filter(|l| !is_via(l)).collect();
            a.sort_unstable();
            b.sort_unstable();
            assert_eq!(a, b, "{name}: swapped");
            let r = merge_files_report(
                Path::new("requirements/dev.txt"),
                base,
                ours,
                theirs,
                &MergeOptions::default(),
            )
            .unwrap();
            assert_eq!(r.strategy, MergeStrategy::Entity, "{name}");
            assert_eq!(r.outcome, MergeOutcome::Clean((*want).into()), "{name}");
        }
    }

    /// yonk-sayq: the same package added on both sides with a different pin,
    /// extras or markers stays a conflict when it sits beside a bump.
    #[test]
    fn same_place_insertions_beside_bumps_conflict() {
        // (name, base, ours, theirs, the clashing package)
        let cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "different pins",
                "a==1.0\n",
                "a==1.1\nb==1\n",
                "a==1.0\nb==2\n",
                "b",
            ),
            (
                "different markers",
                "a==1.0\n",
                "a==1.1\nb==1\n",
                "a==1.0\nb==1 ; os_name == \"nt\"\n",
                "b",
            ),
            (
                "different extras",
                "a==1.0\n",
                "a==1.1\nB[x]==1\n",
                "a==1.0\nb==1\n",
                "b",
            ),
            (
                "different ranges",
                "a==1.0\n",
                "a==1.1\nrich>=13\n",
                "a==1.0\nrich>=12\n",
                "rich",
            ),
        ];
        for (name, base, ours, theirs, key) in cases {
            assert_eq!(
                merge(Flavor::Requirements, base, ours, theirs),
                Structured::Conflict(Some(key.to_string())),
                "{name}"
            );
            assert!(
                merge(Flavor::Requirements, base, theirs, ours).is_conflict(),
                "{name}: swapped"
            );
            let r = merge_files_report(
                Path::new("requirements/dev.txt"),
                base,
                ours,
                theirs,
                &MergeOptions::default(),
            )
            .unwrap();
            assert!(r.outcome.conflicts() > 0, "{name}: {r:?}");
        }
    }

    #[test]
    fn pin_spans_parse() {
        let cases: &[(&str, Option<&str>)] = &[
            ("flask==3.0.0", Some("3.0.0")),
            ("  flask == 3.0.0  # web", Some("3.0.0")),
            ("requests[socks,security]==2.31", Some("2.31")),
            ("a==1.0; python_version<'3.12'", Some("1.0")),
            ("a===1.0", None),
            ("a>=1.0", None),
            ("a==1.0,<2", None),
            ("a==", None),
            ("a[x==1", None),
            ("a", None),
        ];
        for (l, want) in cases {
            assert_eq!(pin_span(l).map(|(s, e)| &l[s..e]), *want, "{l:?}");
        }
    }
}
