use super::{
    block_of, empty_class_closer, family, split_member, Entity, EntityChange, EntityKind, HashMap,
    HashSet, Sources,
};
use crate::{
    matching::has_members,
    parse::parse_entities,
    validate::{loose_edits_kept, loose_line_rewritten, loose_lines},
    Language,
};

/// Which added classes get a closer of their own, beside those with members
/// on a side that still has every base class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Empties {
    None,
    /// Those on a side that still has every base class.
    Added,
    /// Also those on a side without some base class: each can be that class
    /// renamed, whose closer pairs better where it is in base.
    BesideRenamed,
    /// Those of `BesideRenamed`, and the added classes with members on a side
    /// without some base class. Otherwise the closer of such a class, and the
    /// blank line after it, lead the next unit: a class the other side adds
    /// there can end up between the two.
    WithMembers,
    /// Every one without members, and every class in base, with members too.
    /// And one that could be another renamed and moved is a class added and
    /// another deleted: with no members before or after, only the place could
    /// tell that it is the same class.
    Unpaired,
}

/// When the first entity after a class changes, its closer needs a stable
/// key across versions. Otherwise two independent additions can each carry it.
/// With `empties`, so does a class without members that one side adds.
pub(super) fn split_ends(versions: [(&[Entity], &str); 3], empties: Empties) -> HashSet<String> {
    ends(versions, empties).0
}

/// [`split_ends`], and whether `empties` adds to them: whether one is an added
/// class without members, or one with members that only `WithMembers` splits.
fn ends(versions: [(&[Entity], &str); 3], empties: Empties) -> (HashSet<String>, bool) {
    let mut repeated = HashSet::new();
    let [(base_classes, base), (ours_classes, ours), (theirs_classes, theirs)] =
        versions.map(|(version, src)| {
            // Each class, in order, with the class right before it whose
            // closer leads its header unless that class has its own end.
            let mut classes = Vec::new();
            let mut before = None;
            let mut followers = HashMap::new();
            let mut seen = HashSet::new();
            let mut named = version
                .iter()
                .filter(|e| e.kind != EntityKind::Interstitial)
                .peekable();
            while let Some(class) = named.next() {
                if class.kind != EntityKind::Class {
                    before = None;
                    continue;
                }
                let name = family(&class.name);
                let closer_apart = src
                    .as_bytes()
                    .get(class.span.clone())
                    .is_some_and(|text| empty_class_closer(text).is_some());
                classes.push((name, before, closer_apart));
                before = closer_apart.then_some(name);
                if !seen.insert(name) || name != class.name {
                    repeated.insert(name);
                    continue;
                }
                let prefix = format!("{name}.");
                let mut members = false;
                while named
                    .next_if(|e| e.kind == EntityKind::Method && e.name.starts_with(&prefix))
                    .is_some()
                {
                    members = true;
                }
                if members {
                    before = Some(name);
                    let next = named.peek().map(|e| (e.kind, e.name.as_str()));
                    followers.insert(name, next);
                }
            }
            (classes, followers)
        });
    // A one-sided change to a base class's follower needs the original anchors
    // for moves and deleted-parent checks. Competing additions after a base
    // class need a shared end, and classes added on one or both sides need
    // their own end so their closer never goes into the shared `$` trailer.
    let mut out: HashSet<String> = base
        .iter()
        .filter_map(|(&name, before)| {
            let changed = |after: &Option<_>| after.is_some() && after != before;
            (!repeated.contains(name) && changed(ours.get(name)?) && changed(theirs.get(name)?))
                .then(|| name.to_owned())
        })
        .collect();
    let mut more = false;
    if empties == Empties::Unpaired {
        // With members too: the class added after one carries its closer.
        let whole = base_classes.iter().filter(|(name, _, closer_apart)| {
            (*closer_apart || base.contains_key(name)) && !repeated.contains(name)
        });
        out.extend(whole.map(|&(name, ..)| name.to_owned()));
    }
    let base_classes: HashSet<&str> = base_classes.into_iter().map(|(name, ..)| name).collect();
    for (classes, followers) in [(&ours_classes, &ours), (&theirs_classes, &theirs)] {
        // Skip sides missing a base class: an added-looking name there can be
        // that base class renamed, whose closer still matches base's `$`.
        let names: HashSet<&str> = classes.iter().map(|&(name, ..)| name).collect();
        let complete = base_classes.is_subset(&names);
        let split_empties = match empties {
            Empties::None => false,
            Empties::Added => complete,
            Empties::BesideRenamed | Empties::WithMembers | Empties::Unpaired => true,
        };
        if !complete && !split_empties {
            continue;
        }
        for &(name, before, closer_apart) in classes {
            // A class without members too: code the other side adds at the
            // same place would land between its header and its closer. Not
            // when its header carries the closer of the class before it: its
            // own then stands in for that one in the next unit.
            let empty = split_empties && closer_apart && before.map_or(true, |b| out.contains(b));
            let members = followers.contains_key(name);
            let beside = members && !complete && empties == Empties::WithMembers;
            if ((complete && members) || beside || empty)
                && !repeated.contains(name)
                && !base_classes.contains(name)
            {
                out.insert(name.to_owned());
                more |= empty || beside;
            }
        }
    }
    (out, more)
}

/// Whether `empties` splits the closers of more added classes than
/// [`Empties::None`] does.
pub(super) fn splits_more(versions: [(&[Entity], &str); 3], empties: Empties) -> bool {
    ends(versions, empties).1
}

/// Whether a side has a new class without members and lacks a class of base:
/// the one can pass for the other, renamed.
pub(super) fn replaces_class([base, ours, theirs]: [&[Entity]; 3]) -> bool {
    fn classes(version: &[Entity]) -> impl Iterator<Item = (usize, &str)> {
        let class = |(_, e): &(usize, &Entity)| e.kind == EntityKind::Class;
        let named = version.iter().enumerate().filter(class);
        named.map(|(i, e)| (i, family(&e.name)))
    }
    let was: HashSet<&str> = classes(base).map(|(_, name)| name).collect();
    !was.is_empty()
        && [ours, theirs].into_iter().any(|side| {
            let is: HashSet<&str> = classes(side).map(|(_, name)| name).collect();
            !was.is_subset(&is)
                && classes(side).any(|(i, name)| !was.contains(name) && !has_members(side, i))
        })
}

/// How far to trust a merge with an added empty class, the best one first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Doubt {
    None,
    Conflict,
    /// A conflict only because the clean unit merge had code in the wrong
    /// place and was refused: other units may put it right.
    Refused,
    /// Clean, with a blank line before a closing brace that neither side has
    /// there.
    Blank,
    /// Clean, but it lost one side's delete or edit of loose code, or put
    /// code in another order than a side has it.
    Code,
}

/// What is in doubt about `merged`, the clean merge of `src`.
pub(super) fn doubt(lang: Language, src: Sources, entities: [&[Entity]; 3], merged: &str) -> Doubt {
    let Ok(result) = parse_entities(lang, merged) else {
        return Doubt::Code;
    };
    let [b, o, t] = entities;
    let loose = [
        loose_lines(b, src.base),
        loose_lines(o, src.ours),
        loose_lines(t, src.theirs),
        loose_lines(&result, merged),
    ];
    let [b, o, t, _] = &loose;
    if !loose_edits_kept(loose.each_ref())
        || loose_line_rewritten([b, o, t])
        || !order_kept(src.ours, merged, |_| true)
        || !order_kept(src.theirs, merged, |_| true)
    {
        return Doubt::Code;
    }
    if blank_slid_in(src, merged) {
        return Doubt::Blank;
    }
    Doubt::None
}

/// Whether `merged` has code in another order than a side has it, though
/// neither side moved any: base and both sides agree on the order of the lines
/// they share. Lines of brackets alone don't count, nor those that some version
/// has twice: one that is there once in two others can be part of different
/// code in each.
pub(super) fn misordered(src: Sources, merged: &str) -> bool {
    let Sources { base, ours, theirs } = src;
    let mut repeated = HashSet::new();
    for text in [base, ours, theirs] {
        let mut seen = HashSet::new();
        repeated.extend(text.lines().filter(|line| !seen.insert(*line)));
    }
    let counts = |line: &str| line.contains(char::is_alphanumeric) && !repeated.contains(line);
    let kept = |a, b| order_kept(a, b, counts);
    (!kept(ours, merged) || !kept(theirs, merged))
        && kept(base, ours)
        && kept(base, theirs)
        && kept(ours, theirs)
}

/// Whether the lines that `side` and `merged` both have once, and that
/// `counts` allows, are in the same order in both. Not so when the other side
/// moved code, either.
fn order_kept(side: &str, merged: &str, counts: impl Fn(&str) -> bool) -> bool {
    // Where each line is, or `None` if it repeats.
    let mut at: HashMap<&str, Option<usize>> = HashMap::new();
    for (i, line) in merged.lines().enumerate() {
        at.entry(line).and_modify(|i| *i = None).or_insert(Some(i));
    }
    let mut once: HashMap<&str, bool> = HashMap::new();
    for line in side.lines() {
        once.entry(line).and_modify(|o| *o = false).or_insert(true);
    }
    let places: Vec<usize> = side
        .lines()
        .filter(|line| counts(line) && once.get(line) == Some(&true))
        .filter_map(|line| at.get(line).copied().flatten())
        .collect();
    places.windows(2).all(|pair| pair[0] < pair[1])
}

/// Whether `merged` has a blank line right before a closing brace that the
/// sides' own changes don't explain: the one after a block slid into it.
/// Counted by the code line before it, so one that a side deletes elsewhere
/// hides none. Both sides can add some of their own, and more than the larger
/// side has is then right: counting those as a doubt could turn a right merge
/// into a conflict.
fn blank_slid_in(src: Sources, merged: &str) -> bool {
    fn ends(text: &str) -> HashMap<&str, usize> {
        let mut out = HashMap::new();
        let (mut code, mut blank) = ("", false);
        for line in text.lines().map(str::trim) {
            if line.is_empty() {
                blank = true;
                continue;
            }
            if blank && line.starts_with('}') {
                *out.entry(code).or_default() += 1;
            }
            (code, blank) = (line, false);
        }
        out
    }
    let sides = [src.base, src.ours, src.theirs].map(ends);
    ends(merged).into_iter().any(|(code, n)| {
        let [b, o, t] = sides
            .each_ref()
            .map(|side| side.get(code).copied().unwrap_or_default());
        n > (o + t).saturating_sub(b).max(o).max(t)
    })
}

/// A final inner suite can share a gap with the outer suite's closer.
/// Keep the outer line separate so an added outer case can land between
/// them. Only split complete suite closer lines at the top-level boundary.
pub(super) fn outer_closer<'a>(
    owner: &'a str,
    ends: &HashSet<String>,
    next: Option<&Entity>,
    gap: &str,
) -> Option<(&'a str, usize)> {
    let (root, _) = owner.split_once('.')?;
    if !ends.contains(root) || next.is_some_and(|e| e.name.starts_with(&format!("{root}."))) {
        return None;
    }
    let (inner, outer) = gap.trim_end().rsplit_once('\n')?;
    let closer = |line: &str| matches!(line.trim(), "})" | "});");
    (closer(outer) && closer(inner.lines().next_back()?)).then_some((root, inner.len() + 1))
}

/// Containers by kind and full name: the `#n` keeps repeated `impl K` blocks
/// apart.
pub(super) type Containers = HashSet<(EntityKind, String)>;

/// The containers whose closer starts on the line their last member ends on
/// (`}}`, `});});`). Units can't split a line, so that closer is part of the
/// member's unit there, not a unit of its own.
pub(super) fn shared_closers(entities: &[Entity], src: &str) -> Containers {
    let mut out = HashSet::new();
    for (i, pair) in entities.windows(2).enumerate() {
        let [member, gap] = pair else { continue };
        if member.kind != EntityKind::Method || gap.kind != EntityKind::Interstitial {
            continue;
        }
        let before = gap.span.start.checked_sub(1);
        let mid_line = before
            .and_then(|at| src.as_bytes().get(at))
            .is_some_and(|&b| b != b'\n');
        let line = src
            .get(gap.span.clone())
            .and_then(|text| text.lines().next())
            .unwrap_or_default();
        let closers = line.contains('}')
            && line
                .chars()
                .all(|c| c.is_whitespace() || "})];,".contains(c));
        if !mid_line || !closers {
            continue;
        }
        let Some((owner, _)) = split_member(family(&member.name)) else {
            continue;
        };
        // Members don't carry their block's `#n`: it is the nearest one above.
        let block = entities
            .iter()
            .take(i)
            .rfind(|e| container(e) && family(&e.name) == owner);
        out.extend(block.map(|e| (e.kind, e.name.clone())));
    }
    out
}

/// Whether a nested block ending in `}}` is one whole member in one version
/// (the parser can't split its members) and, emptied, only its header line in
/// another: its closer is then in the member there and after it here.
pub(super) fn member_closer_moved(versions: [(&[Entity], &str); 3]) -> bool {
    let mut headers = HashSet::new();
    let mut joined = HashSet::new();
    for (entities, src) in versions {
        for e in entities.iter().filter(|e| e.kind == EntityKind::Method) {
            let text = src.get(e.span.clone()).unwrap_or_default().trim_end();
            if text.ends_with('{') {
                headers.insert(family(&e.name));
            } else if text.ends_with('}') {
                let last = text.lines().next_back().unwrap_or_default();
                if last.matches('}').count() > 1
                    && last.chars().all(|c| c == '}' || c.is_whitespace())
                {
                    joined.insert(family(&e.name));
                }
            }
        }
    }
    !headers.is_disjoint(&joined)
}

/// The top-level classes (Rust: `impl`, `mod` and `trait` blocks too) whose
/// closer leads a later unit of this version, by index in `units`. Until
/// that unit is emitted the class is still open, so a top-level unit without
/// the closer would land inside it (bead yonk-tksjh).
pub(super) fn open_containers(units: &[Entity], src: &str) -> HashSet<usize> {
    let mut out = HashSet::new();
    for (i, class) in units.iter().enumerate() {
        if class.kind != EntityKind::Class || block_of(class).is_some() {
            continue;
        }
        let after = units.get(i + 1..).unwrap_or_default();
        let members = after
            .iter()
            .take_while(|e| e.kind == EntityKind::Method)
            .count();
        let text = |e: &Entity| src.get(e.span.clone()).unwrap_or_default();
        // Without members, only a header split off its closer is open.
        let open = members > 0 || text(class).trim_end().ends_with('{');
        if open
            && after
                .get(members)
                .is_some_and(|e| leads_with_closer(text(e)))
        {
            out.insert(i);
        }
    }
    out
}

/// Whether the first non-blank line of `text` starts with a closing bracket.
pub(super) fn leads_with_closer(text: &str) -> bool {
    text.trim_start().starts_with(['}', ')', ']'])
}

/// How many levels of nested blocks [`doubled`] looks into.
const DOUBLED_DEPTH: usize = 8;

/// Whether `merged`, one unit's line merge, holds a definition twice, with
/// the same text, that neither side holds as often. When a side also edits the
/// member before a function both sides added, the line diffs can line up on
/// different closers, and the merge then inserts that function twice.
pub(super) fn doubled(lang: Language, sides: [&str; 2], merged: &str) -> bool {
    doubled_within(lang, sides, merged, DOUBLED_DEPTH)
}

fn doubled_within(lang: Language, sides: [&str; 2], merged: &str, depth: usize) -> bool {
    // Parse only if some line of code is there more often than on each side.
    fn lines(text: &str) -> HashMap<&str, usize> {
        let mut out = HashMap::new();
        for line in text.lines().map(str::trim) {
            if line.contains(char::is_alphanumeric) {
                *out.entry(line).or_insert(0) += 1;
            }
        }
        out
    }
    let counts = sides.map(lines);
    let more = |(line, n): (&str, usize)| {
        n > 1
            && counts
                .iter()
                .all(|c| c.get(line).is_some_and(|&side| side < n))
    };
    if depth == 0 || !lines(merged).into_iter().any(more) {
        return false;
    }
    // The definitions by name and text, and the text of each member.
    fn definitions(lang: Language, text: &str) -> Option<HashMap<(String, &str), usize>> {
        let mut out = HashMap::new();
        for e in parse_entities(lang, text).ok()? {
            if matches!(
                e.kind,
                EntityKind::Function | EntityKind::Method | EntityKind::Class | EntityKind::Type
            ) {
                let code = text.get(e.span.clone())?.trim();
                *out.entry((family(&e.name).to_owned(), code)).or_insert(0) += 1;
            }
        }
        Some(out)
    }
    let (Some(ours), Some(theirs), Some(result)) = (
        definitions(lang, sides[0]),
        definitions(lang, sides[1]),
        definitions(lang, merged),
    ) else {
        return false;
    };
    if result.iter().any(|(key, &n)| {
        n > 1
            && [&ours, &theirs]
                .iter()
                .all(|side| side.get(key).is_some_and(|&s| s < n))
    }) {
        return true;
    }
    // A nested block is one member here: look into it too.
    let only = |side: &HashMap<(String, &str), usize>, name: &str| {
        let mut found = side.keys().filter(|(n, _)| n == name);
        let (_, text) = found.next()?;
        found.next().is_none().then(|| (*text).to_owned())
    };
    result.keys().any(|(name, text)| {
        text.len() < merged.trim().len()
            && only(&ours, name)
                .zip(only(&theirs, name))
                .is_some_and(|(o, t)| doubled_within(lang, [&o, &t], text, depth - 1))
    })
}

fn container(e: &Entity) -> bool {
    !matches!(e.kind, EntityKind::Method | EntityKind::Interstitial)
}

/// Whether a container's closer shares its last member's line in one version
/// and not in another that has the container (`shared`: [`shared_closers`] of
/// base, ours and theirs). The closer is then in different units, and what a
/// side adds after the container can land before it (bead yonk-6epq). So it
/// can when a side deletes a container with a shared closer.
pub(super) fn closer_line_changed(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    shared: &[Containers; 3],
) -> bool {
    if shared.iter().all(HashSet::is_empty) {
        return false;
    }
    let changed = changes
        .iter()
        .filter(|c| c.kind != EntityKind::Interstitial)
        .any(|c| {
            // Each version's own name: a side may have renamed the container.
            let mut present = [c.base, c.ours.index, c.theirs.index]
                .into_iter()
                .zip(units)
                .zip(shared)
                .filter_map(|((at, units), shared)| {
                    let unit = units.get(at?)?;
                    Some(shared.contains(&(unit.kind, unit.name.clone())))
                });
            let first = present.next();
            // Without a deleted block, the closer of the one before it is in
            // another unit too.
            let deleted = c.ours.index.is_none() || c.theirs.index.is_none();
            present.any(|s| Some(s) != first)
                || (c.base.is_some() && deleted && first == Some(true))
        });
    changed || repeated_closer_changed(units, shared)
}

/// [`closer_line_changed`] for repeated containers (two `impl K` blocks).
/// Their headers are alike, so the matcher may pair an emptied block with
/// none and hide the change: compare them by position instead.
fn repeated_closer_changed(units: [&[Entity]; 3], shared: &[Containers; 3]) -> bool {
    let mut blocks: HashMap<(EntityKind, &str), [Vec<bool>; 3]> = HashMap::new();
    for (v, (units, shared)) in units.into_iter().zip(shared).enumerate() {
        for e in units.iter().filter(|e| container(e)) {
            let flags = blocks.entry((e.kind, family(&e.name))).or_default();
            if let Some(flags) = flags.get_mut(v) {
                flags.push(shared.contains(&(e.kind, e.name.clone())));
            }
        }
    }
    blocks.values().any(|flags| {
        // With one layout everywhere, no closer can have moved.
        let mixed = flags.iter().flatten().any(|s| *s) && flags.iter().flatten().any(|s| !*s);
        let [base, ours, theirs] = flags;
        mixed && flags.iter().any(|f| f.len() > 1) && (base != ours || base != theirs)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubled_definitions() {
        let file = |outer: &str, fns: &[&str]| {
            let body: String = fns
                .iter()
                .map(|f| format!("    fn {f}() {{\n      run({f}_x);\n    }}\n"))
                .collect();
            match outer {
                "" => format!("  mod K {{\n{body}  }}\n"),
                outer => format!("mod {outer} {{\n  mod K {{\n{body}  }}\n}}\n"),
            }
        };
        // (what, enclosing mod, ours, theirs, merged, doubled)
        type Fns = &'static [&'static str];
        let cases: [(&str, &str, Fns, Fns, Fns, bool); 6] = [
            ("once", "", &["a", "b"], &["a", "b"], &["a", "b"], false),
            (
                "twice",
                "",
                &["a", "b"],
                &["a", "b"],
                &["a", "b", "b"],
                true,
            ),
            (
                "nested",
                "J",
                &["a", "b"],
                &["a", "b"],
                &["a", "b", "b"],
                true,
            ),
            (
                "a side has two",
                "",
                &["b", "b"],
                &["b"],
                &["b", "b"],
                false,
            ),
            (
                "one side only",
                "",
                &["a", "b"],
                &["a"],
                &["a", "b", "b"],
                false,
            ),
            ("empty", "", &[], &[], &[], false),
        ];
        let rust = Language::from_path(std::path::Path::new("k.rs")).unwrap();
        for (what, outer, ours, theirs, merged, want) in cases {
            let [o, t, m] = [ours, theirs, merged].map(|fns| file(outer, fns));
            assert_eq!(doubled(rust, [&o, &t], &m), want, "{what}");
        }
        // The same statement added at two places in one function is fine.
        let one = "fn f() {\n  log();\n  a();\n}\n";
        let two = "fn f() {\n  log();\n  a();\n  log();\n}\n";
        assert!(!doubled(rust, [one, one], two));
        assert!(!doubled(rust, ["fn f(", "}}"], "\0 fn f( \n fn f("));
    }

    #[test]
    fn shared_closers_by_layout() {
        let suite = "describe('K', function () {\n  it('a', function () {\n    f();\n  });\n  \
                     it('b', function () {\n    g();\n  });});\n";
        let cases = [
            ("joined", "k.rs", "mod K {\n  fn a() {\n  }}\n", true),
            ("spaced", "k.rs", "mod K {\n  fn a() {\n  } }\n", true),
            ("crlf", "k.rs", "mod K {\r\n  fn a() {\r\n  }}\r\n", true),
            (
                "no final newline",
                "k.rs",
                "mod K {\n  fn a() {\n  }}",
                true,
            ),
            (
                "trailing semicolon",
                "k.ts",
                "class K {\n  a() {\n  }};\n",
                true,
            ),
            // A suite is split only if each case owns its lines, so this one
            // is a single statement.
            ("suite", "k.js", suite, false),
            ("own line", "k.rs", "mod K {\n  fn a() {\n  }\n}\n", false),
            (
                "own line, crlf",
                "k.rs",
                "mod K {\r\n  fn a() {\r\n  }\r\n}\r\n",
                false,
            ),
            (
                "own line, no final newline",
                "k.rs",
                "mod K {\n  fn a() {\n  }\n}",
                false,
            ),
            ("no member", "k.rs", "mod K {\n}\n", false),
        ];
        for (what, path, src, want) in cases {
            let lang = Language::from_path(std::path::Path::new(path)).unwrap();
            let entities = parse_entities(lang, src).unwrap();
            let got = shared_closers(&entities, src);
            assert_eq!(got.len(), usize::from(want), "{what}: {got:?} {entities:?}");
            for (kind, name) in &got {
                assert!(
                    entities.iter().any(|e| e.kind == *kind && e.name == *name),
                    "{what}: {name} {entities:?}"
                );
            }
        }
    }

    #[test]
    fn open_containers_by_layout() {
        let cases: [(&str, &str, &str, &[&str]); 11] = [
            ("empty", "k.rs", "impl K {\n}\nfn f() {\n}\n", &["K"]),
            ("blank line", "k.rs", "impl K {\n}\n\nfn f() {\n}\n", &["K"]),
            ("crlf", "k.rs", "impl K {\r\n}\r\nfn f() {\r\n}\r\n", &["K"]),
            (
                "members",
                "k.rs",
                "impl K {\n  fn a() {\n  }\n}\nfn f() {\n}\n",
                &["K"],
            ),
            (
                "two",
                "k.rs",
                "impl K {\n}\nmod L {\n}\nfn f() {\n}\n",
                &["K", "L"],
            ),
            ("one line", "k.rs", "impl K {}\nfn f() {\n}\n", &[]),
            (
                "joined",
                "k.rs",
                "mod K {\n  fn a() {\n  }}\nfn f() {\n}\n",
                &[],
            ),
            ("end of file", "k.rs", "fn f() {\n}\nimpl K {\n}\n", &["K"]),
            ("no final newline", "k.rs", "impl K {\n}", &["K"]),
            (
                "typescript",
                "k.ts",
                "class K {\n}\nfunction f() {\n}\n",
                &["K"],
            ),
            (
                "python",
                "k.py",
                "class K:\n    def a(self):\n        pass\n\n\ndef f():\n    pass\n",
                &[],
            ),
        ];
        for (what, path, src, want) in cases {
            let lang = Language::from_path(std::path::Path::new(path)).unwrap();
            let entities = parse_entities(lang, src).unwrap();
            let units = super::super::units(entities, src, true, None, &HashSet::new());
            let mut got: Vec<_> = open_containers(&units, src)
                .into_iter()
                .map(|i| units[i].name.as_str())
                .collect();
            got.sort_unstable();
            assert_eq!(got, want, "{what}: {units:?}");
        }
    }

    #[test]
    fn shared_closers_tell_repeated_blocks_apart() {
        let joined = "impl K {\n  fn a() {\n  }}\n";
        let own = "impl K {\n  fn b() {\n  }\n}\n";
        let empty = "impl K {\n}\n";
        let cases: [(&str, [&str; 2], &[&str]); 5] = [
            ("both", [joined, joined], &["K", "K#2"]),
            ("first", [joined, own], &["K"]),
            ("second", [own, joined], &["K#2"]),
            ("first emptied", [empty, joined], &["K#2"]),
            ("second emptied", [joined, empty], &["K"]),
        ];
        let lang = Language::from_path(std::path::Path::new("k.rs")).unwrap();
        for (what, blocks, want) in cases {
            let src = format!("struct K;\n{}", blocks.concat());
            let got = shared_closers(&parse_entities(lang, &src).unwrap(), &src);
            let want = want.iter().map(|n| (EntityKind::Class, (*n).to_owned()));
            assert_eq!(got, want.collect(), "{what}");
        }
    }

    #[test]
    fn a_blank_line_slid_in_only_if_no_side_explains_it() {
        let class = |n: u8, gap: &str| format!("class C{n} {{\n  f() {{\n  }}\n{gap}}}\n\n");
        let [c1, c2, c3] = [1, 2, 3].map(|n| class(n, ""));
        let [b1, b2, b3] = [1, 2, 3].map(|n| class(n, "\n"));
        let empty = "class E {\n}\n";
        let blank = "class E {\n\n}\n";
        for (base, ours, theirs, merged, slid) in [
            // Neither side has one.
            (
                c1.clone(),
                c1.clone() + &c2,
                c3.clone() + &c1,
                c3.clone() + &b1 + &c2,
                true,
            ),
            // Each side adds one of its own.
            (
                c1.clone(),
                c1.clone() + &b2,
                b3.clone() + &c1,
                b3.clone() + &c1 + &b2,
                false,
            ),
            // One more than that.
            (
                c1.clone(),
                c1.clone() + &b2,
                b3.clone() + &c1,
                b3.clone() + &b1 + &b2,
                true,
            ),
            // A deleted one doesn't make room for one in an empty class.
            (
                b1.clone(),
                b1.clone() + empty,
                c2.clone(),
                c2.clone() + blank,
                true,
            ),
        ] {
            let src = Sources {
                base: &base,
                ours: &ours,
                theirs: &theirs,
            };
            assert_eq!(blank_slid_in(src, &merged), slid, "{merged}");
        }
    }
}
