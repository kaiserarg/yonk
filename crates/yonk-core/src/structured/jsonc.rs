//! Key-level 3-way merge for JSONC config files: `tsconfig.json`,
//! `jsconfig.json`, `.vscode/settings.json`, `.eslintrc.json` and friends
//! written with `//` or `/* */` comments or trailing commas, which the
//! strict JSON config merge ([`super::json::merge_config`]) leaves to the
//! line merge. It runs on the shared `keyed` core, with the same rules as
//! the TOML and YAML config merges.
//!
//! The document is the root object; each member of an object laid out one
//! member per line (the `{` ends its line, apart from a comment, and the `}`
//! starts its own) is an entry, and such an object merges key by key. Any
//! other value (a scalar, an array, an object written another way) is a
//! leaf, merged as lines when both sides changed it. Comments and blank
//! lines belong to the member after them, so they travel with it; a comment
//! after the last member stays before the `}`.
//!
//! Commas: before merging, the last member of each keyed object gets a
//! comma if it has none, so a key appended after it does not make it look
//! changed. The merged text then drops that comma again wherever the object
//! had no trailing comma in ours (or, for an object only theirs has, in
//! theirs), so a file without trailing commas stays without.
//!
//! Anything outside this subset (invalid JSONC, a root that is not an object
//! laid out as above, a member that shares its line with another, a key
//! with a backslash escape, duplicate keys) is [`Structured::Unsupported`],
//! and the line merge runs instead. The merged text is parsed again; if it
//! no longer parses, its top-level keys are not the merged ones, a comment
//! shows up more often than on either side, or an object in it repeats a key
//! that the inputs do not ([`introduced_repeat`]), the merge is a
//! [`Structured::Conflict`] (which the caller leaves to the line merge when
//! that is clean and repeats no key).

use super::json::{decode_key, DEPENDENCY_SECTIONS};
use super::keyed::{self, Body, Entry};
use super::{Structured, MAX_CLASH_KEY_CHARS};
use crate::line::{self, DiffAlgorithm};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Deepest nesting parsed; deeper input is left to the line merge.
const MAX_DEPTH: usize = 128;

/// Merge three versions of a JSONC config file. See the module docs.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (
        Normalized::new(base),
        Normalized::new(ours),
        Normalized::new(theirs),
    ) else {
        return Structured::Unsupported;
    };
    let (Some(bb), Some(ob), Some(tb)) = (b.body(), o.body(), t.body()) else {
        return Structured::Unsupported;
    };
    let (merged, keys) = match keyed::merge_body(Some(&bb), &ob, &tb, &fragment_ok) {
        Ok(m) => m,
        Err(keyed::Conflict) => return Structured::unnamed_conflict(),
    };
    let Some(text) = restore_commas(&merged, &[&o.trailing, &t.trailing, &b.trailing]) else {
        return Structured::unnamed_conflict();
    };
    let reparsed = parse(&text).and_then(|root| {
        let mut keys = Vec::with_capacity(root.members.len());
        for m in &root.members {
            keys.push(m.key);
        }
        (canonical(&text, &root) && no_duplicates(&root)).then_some(keys)
    });
    match reparsed {
        Some(k)
            if k == keys
                && !comments_multiplied(base, &text, ours, theirs)
                && introduced_repeat(base, ours, theirs, &text).is_none() =>
        {
            Structured::Clean(text)
        }
        _ => Structured::unnamed_conflict(),
    }
}

/// Whether `text` parses as JSON with comments and trailing commas.
pub(super) fn reads(text: &str) -> bool {
    repeats(text).is_some()
}

/// Where a key sits: the keys of the objects around it, `None` for an array
/// (its items have no stable name), and the key itself.
type KeyPlace = (Vec<Option<String>>, String);

/// The key that an object in `merged` (a clean merge of the three versions)
/// holds more often than the inputs explain, as a dotted path (`x.n`,
/// `list[].n`) fit for a conflict marker line; the first one in path order.
/// Every parser keeps one copy and silently drops the other side's value
/// (yonk-b5aq3).
///
/// Copies merge as a value does: a count only one side changed is that
/// side's, so a repeat base already had, or one side wrote itself, is not
/// new. A side that is not JSON or JSONC (a missing comma, say) explains no
/// repeat, but does not switch the check off: the count then comes from the
/// side that parses, or from base if neither does. So where no version
/// parses but `merged` does, every repeat counts as new, even an old one.
/// `None` when there is no new repeat, or `merged` is beyond this scan.
pub fn introduced_repeat(base: &str, ours: &str, theirs: &str, merged: &str) -> Option<String> {
    let merged = repeats(merged)?;
    if merged.is_empty() {
        return None;
    }
    let (base, ours, theirs) = (repeats(base), repeats(ours), repeats(theirs));
    let ((path, key), _) = merged.iter().find(|(place, &n)| {
        let get = |m: &BTreeMap<KeyPlace, usize>| m.get(*place).copied().unwrap_or(0);
        let b = base.as_ref().map_or(0, get);
        let allowed = match (ours.as_ref().map(get), theirs.as_ref().map(get)) {
            (Some(o), Some(t)) if o == b => t,
            (Some(o), Some(t)) if t == b => o,
            (Some(o), Some(t)) => o.max(t),
            (Some(n), None) | (None, Some(n)) => n,
            (None, None) => b,
        };
        n > allowed
    })?;
    let mut dotted = String::new();
    for part in path.iter().map(Option::as_deref).chain([Some(&**key)]) {
        match part {
            Some(k) => {
                if !dotted.is_empty() {
                    dotted.push('.');
                }
                dotted.push_str(k);
            }
            None => dotted.push_str("[]"),
        }
    }
    let printable = |c: char| if c.is_control() { '?' } else { c };
    Some(
        dotted
            .chars()
            .take(MAX_CLASH_KEY_CHARS)
            .map(printable)
            .collect(),
    )
}

/// The keys that objects in `text` (JSON or JSONC, any root value, any
/// layout) hold more than once, with the number of extra copies; `None` when
/// it does not parse.
fn repeats(text: &str) -> Option<BTreeMap<KeyPlace, usize>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut p = Parser {
        s: text,
        b: text.as_bytes(),
        i: 0,
    };
    let mut out = BTreeMap::new();
    p.trivia()?;
    p.count_repeats(&mut Vec::new(), &mut out)?;
    p.trivia()?;
    (p.i == p.b.len()).then_some(out)
}

/// [`super::json::version_parts_split`] for versions outside the strict
/// layout: whether, in one object, ours changed one part of a version and
/// theirs another. Values are compared without the blanks and comments around
/// them. `false` when a version is beyond this module's parser, which
/// [`merge`] refuses too.
pub(super) fn version_parts_split(base: &str, ours: &str, theirs: &str) -> bool {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return false;
    };
    version_parts_split_in([base, ours, theirs], [&b, &o, &t], None)
}

/// [`version_parts_split`] for the objects of base, ours and theirs under the
/// key `parent`.
fn version_parts_split_in(
    texts: [&str; 3],
    [b, o, t]: [&Obj<'_>; 3],
    parent: Option<&str>,
) -> bool {
    let (mut left, mut right) = (false, false);
    for b in &b.members {
        if b.obj.is_none() && !crate::merge::version_parts::is_part_in(b.key, parent) {
            continue;
        }
        let same_key = |m: &&Member<'_>| m.key == b.key;
        let (Some(o), Some(t)) = (
            o.members.iter().find(same_key),
            t.members.iter().find(same_key),
        ) else {
            continue;
        };
        if let (Some(bo), Some(oo), Some(to)) = (&b.obj, &o.obj, &t.obj) {
            if version_parts_split_in(texts, [bo, oo, to], Some(b.key)) {
                return true;
            }
        } else if let (Some(b), Some(o), Some(t)) =
            (b.scalar(texts[0]), o.scalar(texts[1]), t.scalar(texts[2]))
        {
            left |= o != b && t == b;
            right |= t != b && o == b;
        }
    }
    left && right
}

/// Whether one side moved a member to another object while the other side
/// deleted it, or added a key beside it, where it was. A key merge goes by
/// path: it sees a member that both sides removed, and keeps the moved copy,
/// so the deletion is lost without a word. Say ours puts `dependencies`
/// inside a new `dependencies` object and theirs deletes
/// `dependencies.methods`. A clean key merge of such versions is not to be
/// trusted; git's line merge decides.
///
/// In a `package.json` (`manifest`), a dependency moved from one top-level
/// dependency section to another is no such case: there the move wins, and
/// git's line merge says the same. That holds only when the dependency's own
/// line moved. Where the lines of a section's header went away or came in
/// around it (see [`kept_under_another_key`]), git's line merge decides.
///
/// `false` when a version is beyond this module's parser (invalid JSONC, a
/// key with a backslash escape). Objects inside arrays have no path and are
/// not looked at.
pub(super) fn moved_and_deleted(
    base: &str,
    ours: &str,
    theirs: &str,
    manifest: bool,
    diff_algorithm: DiffAlgorithm,
) -> bool {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return false;
    };
    let mut gone = Vec::new();
    find_gone([&b, &o, &t], &mut Vec::new(), &mut gone);
    if gone.is_empty() {
        return false;
    }
    let sides = [((ours, &o), (theirs, &t)), ((theirs, &t), (ours, &o))];
    for ((text, side), (other_text, other)) in sides {
        let mut keys = HashSet::new();
        all_keys(side, &mut keys);
        for g in &gone {
            // Most deleted keys are nowhere else: no need to look.
            if g.by.is_some_and(|by| !std::ptr::eq(by, side))
                || !g.members.iter().all(|m| keys.contains(m.key))
            {
                continue;
            }
            let moved_here = |path: &[&str], obj: &Obj<'_>| {
                let held = |text: &str, root: &Obj<'_>| {
                    at(root, path).is_some_and(|x| g.is_in(base, text, x))
                };
                g.is_in(base, text, obj)
                    && !held(base, &b)
                    && !held(other_text, other)
                    && !(manifest && dependency_section(&g.path) && dependency_section(path))
            };
            if any_object(side, &mut Vec::new(), &moved_here) {
                return true;
            }
        }
    }
    let anywhere = |_: &[&str], _: &str| true;
    kept_under_another_key(
        [base, ours, theirs],
        [&b, &o, &t],
        &gone,
        diff_algorithm,
        &anywhere,
    )
}

/// [`moved_and_deleted`] for an npm lockfile: only the lines a side left where
/// they were count, and only as dependencies of a package that base has too.
///
/// A lockfile's entries hold the same few lines (`"dev": true`,
/// `"license": "MIT"`), so a member with the same value somewhere else is no
/// sign of a move. Those lines also line up by chance: a new package with the
/// deleted one it stands in for, or the `license` a newer npm adds to every
/// entry with that of a deleted package. Nor is a package that one side hoisted
/// (`node_modules/a/node_modules/b` to `node_modules/b`) a member of another
/// entry: the key merge keeps it.
pub(super) fn lock_kept_and_deleted(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: DiffAlgorithm,
) -> bool {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return false;
    };
    let mut gone = Vec::new();
    find_gone([&b, &o, &t], &mut Vec::new(), &mut gone);
    let in_old_package = |path: &[&str], key: &str| {
        let package = lock_package(path);
        path[package..]
            .last()
            .is_some_and(|k| k.contains("ependencies") || *k == "requires")
            && at(&b, &path[..package]).is_some()
            && lock_package(&[path, &[key]].concat()) == package
    };
    kept_under_another_key(
        [base, ours, theirs],
        [&b, &o, &t],
        &gone,
        diff_algorithm,
        &in_old_package,
    )
}

/// How many keys of `path`, in an npm lockfile, lead to the package's entry it
/// is in: `packages`, `node_modules/a` in lockfile v2 and v3, and
/// `dependencies`, `a`, `dependencies`, `b` in v1. 0 outside of any.
fn lock_package(path: &[&str]) -> usize {
    match path {
        ["packages", _, ..] => 2,
        _ => {
            path.chunks_exact(2)
                .take_while(|pair| pair[0] == "dependencies")
                .count()
                * 2
        }
    }
}

/// Whether a side left the line of a member where it was but changed the
/// lines around it, so that the member is now under another object, and the
/// other side does not have it there. Say theirs deletes the lines from the
/// end of `dependencies` to the first of `devDependencies`, so the rest of
/// those are now `dependencies`, and ours deletes two of the rest and the
/// header too. By key theirs added them to `dependencies`; by line it never
/// touched them, and ours' deletion would be lost.
///
/// Lines are matched by the line diff from base, without their indentation
/// and last comma, which change with the place. `counts` tells whether a member
/// that is now in the object at a path, under a key, is to be looked at.
fn kept_under_another_key(
    texts: [&str; 3],
    roots: [&Obj<'_>; 3],
    gone: &[Gone<'_, '_>],
    diff_algorithm: DiffAlgorithm,
    counts: &dyn Fn(&[&str], &str) -> bool,
) -> bool {
    /// Every member with the offset of its key, those of objects included.
    fn starts<'a>(members: &[Member<'a>], out: &mut Vec<(usize, &'a str)>) {
        for m in members {
            out.push((m.start, m.key));
            if let Some(obj) = &m.obj {
                starts(&obj.members, out);
            }
        }
    }
    let mut members = Vec::new();
    for g in gone.iter().filter(|g| g.by.is_none()) {
        starts(g.members, &mut members);
    }
    if members.is_empty() {
        return false;
    }
    let bare = |text: &str| -> String {
        text.split('\n')
            .flat_map(|l| {
                let l = l.trim();
                [l.strip_suffix(',').unwrap_or(l), "\n"]
            })
            .collect()
    };
    let line_starts = texts.map(|text| -> Vec<usize> {
        std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect()
    });
    let line_of =
        |version: usize, at: usize| line_starts[version].partition_point(|s| *s <= at) - 1;
    let bare_base = bare(texts[0]);
    [(1, 2), (2, 1)].into_iter().any(|(side, other)| {
        let hunks = line::diff_ranges(&bare_base, &bare(texts[side]), diff_algorithm);
        // The members whose line `side` kept, by their line there.
        let kept: HashSet<(usize, &str)> = members
            .iter()
            .filter_map(|&(start, key)| {
                let at = line_of(0, start);
                let before = hunks[..hunks.partition_point(|(a, _)| a.start <= at)].last();
                let now = match before {
                    Some((a, _)) if a.contains(&at) => return None,
                    Some((a, b)) => at - a.end + b.end,
                    None => at,
                };
                Some((now, key))
            })
            .collect();
        let only_here = |path: &[&str], obj: &Obj<'_>| {
            obj.members.iter().any(|m| {
                kept.contains(&(line_of(side, m.start), m.key))
                    && counts(path, m.key)
                    && !at(roots[other], path)
                        .is_some_and(|x| x.members.iter().any(|n| n.key == m.key))
            })
        };
        !kept.is_empty() && any_object(roots[side], &mut Vec::new(), &only_here)
    })
}

/// Members of one object in base that a side no longer has there.
struct Gone<'t, 'a> {
    /// The object's key path.
    path: Vec<&'a str>,
    /// One member, or all of the object's when they went together.
    members: &'t [Member<'a>],
    /// The root of the only side they are gone from; `None` when both.
    by: Option<&'t Obj<'a>>,
}

impl Gone<'_, '_> {
    /// Whether `obj`, an object of `text`, holds every one of the members,
    /// at least one of them with its value in `base`. (A single one needs its
    /// value: a key alone, such as `type`, is no sign of a move.)
    fn is_in(&self, base: &str, text: &str, obj: &Obj<'_>) -> bool {
        let mut same_value = false;
        for m in self.members {
            let Some(n) = obj.members.iter().find(|n| n.key == m.key) else {
                return false;
            };
            same_value = same_value || same_member(m.text(base), n.text(text));
        }
        same_value
    }
}

/// Collect the members to look for elsewhere from the objects that base, ours
/// and theirs (`roots`) all have.
fn find_gone<'t, 'a>(
    roots: [&'t Obj<'a>; 3],
    path: &mut Vec<&'a str>,
    out: &mut Vec<Gone<'t, 'a>>,
) {
    fn walk<'t, 'a>(
        roots: [&'t Obj<'a>; 3],
        [b, o, t]: [&'t Obj<'a>; 3],
        path: &mut Vec<&'a str>,
        out: &mut Vec<Gone<'t, 'a>>,
    ) {
        let index = |obj: &'t Obj<'a>| -> HashMap<&'a str, &'t Member<'a>> {
            obj.members.iter().map(|m| (m.key, m)).collect()
        };
        let (bi, oi, ti) = (index(b), index(o), index(t));
        for m in &b.members {
            match (oi.get(m.key), ti.get(m.key)) {
                (None, None) => {
                    out.push(Gone {
                        path: path.clone(),
                        members: std::slice::from_ref(m),
                        by: None,
                    });
                    // Its header may be gone and its members kept.
                    if let Some(obj) = m.obj.as_ref().filter(|obj| !obj.members.is_empty()) {
                        path.push(m.key);
                        out.push(Gone {
                            path: path.clone(),
                            members: &obj.members,
                            by: None,
                        });
                        path.pop();
                    }
                }
                (Some(om), Some(tm)) => {
                    if let (Some(bo), Some(oo), Some(to)) = (&m.obj, &om.obj, &tm.obj) {
                        path.push(m.key);
                        walk(roots, [bo, oo, to], path, out);
                        path.pop();
                    }
                }
                _ => {}
            }
        }
        // One side emptied the object and the other added to it.
        for (root, side, other) in [(roots[1], &oi, &ti), (roots[2], &ti, &oi)] {
            if !b.members.is_empty()
                && !b.members.iter().any(|m| side.contains_key(m.key))
                && other
                    .keys()
                    .any(|k| !bi.contains_key(k) && !side.contains_key(k))
            {
                out.push(Gone {
                    path: path.clone(),
                    members: &b.members,
                    by: Some(root),
                });
            }
        }
    }
    walk(roots, roots, path, out);
}

/// Every key of `obj` and the objects under it.
fn all_keys<'a>(obj: &Obj<'a>, out: &mut HashSet<&'a str>) {
    for m in &obj.members {
        out.insert(m.key);
        if let Some(o) = &m.obj {
            all_keys(o, out);
        }
    }
}

/// Whether `f` holds for `obj` or an object under it, given its key path.
fn any_object<'a>(
    obj: &Obj<'a>,
    path: &mut Vec<&'a str>,
    f: &dyn Fn(&[&str], &Obj<'_>) -> bool,
) -> bool {
    f(path, obj)
        || obj.members.iter().any(|m| {
            m.obj.as_ref().is_some_and(|o| {
                path.push(m.key);
                let found = any_object(o, path, f);
                path.pop();
                found
            })
        })
}

/// The object at `path` under `root`.
fn at<'t, 'a>(root: &'t Obj<'a>, path: &[&str]) -> Option<&'t Obj<'a>> {
    path.iter().try_fold(root, |obj, key| {
        obj.members.iter().find(|m| m.key == *key)?.obj.as_ref()
    })
}

/// Whether `path` is a top-level dependency section of a `package.json`.
fn dependency_section(path: &[&str]) -> bool {
    matches!(path, [section] if DEPENDENCY_SECTIONS
        .iter()
        .any(|s| s.trim_matches('"') == *section))
}

/// Whether two members read the same but for their lines' indentation.
fn same_member(a: &str, b: &str) -> bool {
    a.lines().map(str::trim).eq(b.lines().map(str::trim))
}

/// A version with a comma after the last member of every keyed object, and
/// which of those objects had one already, by key path. The version is
/// parsed once: `root` is its parse tree with the offsets moved past the
/// inserted commas, the tree a parse of `text` would give.
struct Normalized<'a> {
    text: String,
    trailing: HashMap<Vec<String>, bool>,
    root: Obj<'a>,
}

impl<'a> Normalized<'a> {
    fn new(text: &'a str) -> Option<Normalized<'a>> {
        let root = parse(text)?;
        if !canonical(text, &root) || !no_duplicates(&root) {
            return None;
        }
        let mut trailing = HashMap::new();
        let mut inserts = Vec::new();
        let mut path = Vec::new();
        walk_keyed(text, &root, &mut path, &mut |path, obj| {
            if let Some(last) = obj.members.last() {
                trailing.insert(path.to_vec(), last.comma.is_some());
                if last.comma.is_none() {
                    inserts.push(last.value_end);
                }
            }
        });
        inserts.sort_unstable();
        let mut out = String::with_capacity(text.len() + inserts.len());
        let mut at = 0;
        for &i in &inserts {
            out.push_str(&text[at..i]);
            out.push(',');
            at = i;
        }
        out.push_str(&text[at..]);
        let root = if inserts.is_empty() {
            root
        } else {
            shift(root, &inserts)
        };
        debug_assert!(
            parse(&out).as_ref() == Some(&root) && canonical(&out, &root),
            "shifted tree differs from a parse of the normalized text"
        );
        Some(Normalized {
            text: out,
            trailing,
            root,
        })
    }

    /// The keyed entries of the normalized text. The inserted commas keep
    /// every layout check as it was on the original (each sits at the end
    /// of a value, before the trivia that follows it), so the original
    /// passing `canonical` and `no_duplicates` is enough.
    fn body(&self) -> Option<Body<'_>> {
        body_of(&self.text, &self.root)
    }
}

/// `obj`, parsed from a text, as it sits in that text with a comma inserted
/// before each byte offset in `inserts` (sorted, distinct): every offset
/// moves past the commas before it, and a member whose value ends at an
/// insert gets that comma.
fn shift<'a>(obj: Obj<'a>, inserts: &[usize]) -> Obj<'a> {
    // A byte at `j` moves past every comma inserted at or before it; the
    // end of a value at `j` (one past its last byte) only past those before.
    let byte = |j: usize| j + inserts.partition_point(|&i| i <= j);
    let end = |j: usize| j + inserts.partition_point(|&i| i < j);
    Obj {
        open: byte(obj.open),
        close: byte(obj.close),
        members: obj
            .members
            .into_iter()
            .map(|m| {
                let inserted = inserts.binary_search(&m.value_end).is_ok();
                let value_end = end(m.value_end);
                Member {
                    key: m.key,
                    start: byte(m.start),
                    value_start: byte(m.value_start),
                    value_end,
                    comma: match m.comma {
                        Some(c) => Some(byte(c)),
                        None if inserted => Some(value_end),
                        None => None,
                    },
                    obj: m.obj.map(|o| shift(o, inserts)),
                }
            })
            .collect(),
    }
}

/// Drop the comma after the last member of each keyed object of `text`
/// whose first known version (ours, theirs, base) had none there.
fn restore_commas(text: &str, styles: &[&HashMap<Vec<String>, bool>]) -> Option<String> {
    let root = parse(text)?;
    if !canonical(text, &root) {
        return None;
    }
    let mut drops = Vec::new();
    let mut path = Vec::new();
    walk_keyed(text, &root, &mut path, &mut |path, obj| {
        let Some(comma) = obj.members.last().and_then(|m| m.comma) else {
            return;
        };
        let keep = styles
            .iter()
            .find_map(|s| s.get(path).copied())
            .unwrap_or(false);
        if !keep {
            drops.push(comma);
        }
    });
    drops.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for d in drops {
        out.push_str(&text[at..d]);
        at = d + 1;
    }
    out.push_str(&text[at..]);
    Some(out)
}

/// `text` (a line merge of entry `ours`) is still one member with its key,
/// keyed (or not) as `ours` is.
fn fragment_ok(text: &str, ours: &Entry<'_>) -> bool {
    let wrapped = format!("{{\n{text}}}\n");
    body(&wrapped).is_some_and(|b| {
        b.members.len() == 1
            && b.members[0].key == ours.key
            && b.members[0].body.is_some() == ours.body.is_some()
    })
}

/// Whether a comment line shows up in `merged` more often than in either
/// side (a comment both sides' new keys carried would be written twice), or
/// survives a side that removed it (a comment that ends an object in base
/// travels with the key ours appends after it, out of reach of theirs'
/// deletion).
fn comments_multiplied(base: &str, merged: &str, ours: &str, theirs: &str) -> bool {
    fn count(text: &str) -> HashMap<&str, usize> {
        let mut m = HashMap::new();
        for l in text.lines() {
            let s = l.trim();
            if s.starts_with("//") || s.starts_with("/*") || s.starts_with('*') {
                *m.entry(l.trim_end_matches('\r')).or_default() += 1;
            }
        }
        m
    }
    let (b, o, t) = (count(base), count(ours), count(theirs));
    let get = |m: &HashMap<&str, usize>, l: &str| m.get(l).copied().unwrap_or(0);
    count(merged).into_iter().any(|(l, n)| {
        let (b, o, t) = (get(&b, l), get(&o, l), get(&t, l));
        n > o.max(t) || ((o < b || t < b) && n > o.min(t))
    })
}

// ---------------------------------------------------------------------------
// Parsing

/// An object, with byte offsets into the text it was parsed from.
#[derive(Debug, PartialEq)]
struct Obj<'a> {
    /// The `{`.
    open: usize,
    /// The `}`.
    close: usize,
    members: Vec<Member<'a>>,
}

#[derive(Debug, PartialEq)]
struct Member<'a> {
    /// The key without its quotes.
    key: &'a str,
    /// The opening quote of the key.
    start: usize,
    /// The value's first byte.
    value_start: usize,
    /// One past the value's last byte.
    value_end: usize,
    /// The comma after the value, if any.
    comma: Option<usize>,
    /// The value, when it is an object.
    obj: Option<Obj<'a>>,
}

impl Member<'_> {
    /// One past the member, its comma included.
    fn end(&self) -> usize {
        self.comma.map_or(self.value_end, |c| c + 1)
    }

    /// Its key and value in `text`, which it was parsed from.
    fn text<'t>(&self, text: &'t str) -> &'t str {
        text.get(self.start..self.value_end).unwrap_or_default()
    }

    /// Its value in `text`, when that is neither an object nor an array.
    fn scalar<'t>(&self, text: &'t str) -> Option<&'t str> {
        text.get(self.value_start..self.value_end)
            .filter(|v| !v.starts_with(['{', '[']))
    }
}

/// Parse a JSONC document whose root is an object.
fn parse(text: &str) -> Option<Obj<'_>> {
    let mut p = Parser {
        s: text,
        b: text.as_bytes(),
        i: 0,
    };
    p.trivia()?;
    if p.b.get(p.i) != Some(&b'{') {
        return None;
    }
    let root = p.value(0)?.1?;
    p.trivia()?;
    (p.i == p.b.len()).then_some(root)
}

struct Parser<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    /// Skip whitespace and comments; `None` on an unterminated comment.
    fn trivia(&mut self) -> Option<()> {
        loop {
            match self.b.get(self.i) {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.i += 1,
                Some(b'/') => match self.b.get(self.i + 1) {
                    Some(b'/') => {
                        while self.b.get(self.i).is_some_and(|c| *c != b'\n') {
                            self.i += 1;
                        }
                    }
                    Some(b'*') => {
                        let rest = self.s.get(self.i + 2..)?;
                        self.i += 2 + rest.find("*/")? + 2;
                    }
                    _ => return None,
                },
                _ => return Some(()),
            }
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.b.get(self.i) == Some(&c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    /// A value at the cursor (no leading trivia): its end, and the object
    /// it is, if it is one.
    fn value(&mut self, depth: usize) -> Option<(usize, Option<Obj<'a>>)> {
        if depth > MAX_DEPTH {
            return None;
        }
        match *self.b.get(self.i)? {
            b'{' => {
                let open = self.i;
                self.i += 1;
                let mut members = Vec::new();
                loop {
                    self.trivia()?;
                    if self.eat(b'}') {
                        break;
                    }
                    let start = self.i;
                    let key = self.string()?;
                    let key = key.get(1..key.len() - 1)?;
                    if key.contains('\\') {
                        return None;
                    }
                    self.trivia()?;
                    if !self.eat(b':') {
                        return None;
                    }
                    self.trivia()?;
                    let value_start = self.i;
                    let (value_end, obj) = self.value(depth + 1)?;
                    self.trivia()?;
                    let comma = (self.b.get(self.i) == Some(&b',')).then_some(self.i);
                    members.push(Member {
                        key,
                        start,
                        value_start,
                        value_end,
                        comma,
                        obj,
                    });
                    if comma.is_some() {
                        self.i += 1;
                    } else {
                        self.trivia()?;
                        if !self.eat(b'}') {
                            return None;
                        }
                        break;
                    }
                }
                Some((
                    self.i,
                    Some(Obj {
                        open,
                        close: self.i - 1,
                        members,
                    }),
                ))
            }
            b'[' => {
                self.i += 1;
                loop {
                    self.trivia()?;
                    if self.eat(b']') {
                        break;
                    }
                    self.value(depth + 1)?;
                    self.trivia()?;
                    if !self.eat(b',') {
                        if !self.eat(b']') {
                            return None;
                        }
                        break;
                    }
                }
                Some((self.i, None))
            }
            b'"' => {
                self.string()?;
                Some((self.i, None))
            }
            _ => {
                self.literal()?;
                Some((self.i, None))
            }
        }
    }

    /// Walk the value at the cursor (no leading trivia), adding the extra
    /// copies of each repeated key to `out`. Unlike [`Self::value`] it looks
    /// inside arrays and reads escaped keys, comparing what they stand for.
    fn count_repeats(
        &mut self,
        path: &mut Vec<Option<Cow<'a, str>>>,
        out: &mut BTreeMap<KeyPlace, usize>,
    ) -> Option<()> {
        if path.len() > MAX_DEPTH {
            return None;
        }
        let close = match *self.b.get(self.i)? {
            b'{' => b'}',
            b'[' => b']',
            b'"' => return self.string().map(drop),
            _ => return self.literal().map(drop),
        };
        self.i += 1;
        let mut keys = Vec::new();
        loop {
            self.trivia()?;
            if self.eat(close) {
                break;
            }
            if close == b'}' {
                let raw = self.string()?;
                // An invalid escape stands for itself.
                let key = decode_key(raw).unwrap_or(Cow::Borrowed(raw));
                self.trivia()?;
                if !self.eat(b':') {
                    return None;
                }
                self.trivia()?;
                keys.push(key.clone());
                path.push(Some(key));
            } else {
                path.push(None);
            }
            self.count_repeats(path, out)?;
            path.pop();
            self.trivia()?;
            if !self.eat(b',') {
                if !self.eat(close) {
                    return None;
                }
                break;
            }
        }
        keys.sort_unstable();
        for w in keys.windows(2).filter(|w| w[0] == w[1]) {
            let at = path
                .iter()
                .map(|k| k.as_ref().map(|k| k.to_string()))
                .collect();
            *out.entry((at, w[0].to_string())).or_default() += 1;
        }
        Some(())
    }

    /// A string token, quotes included.
    fn string(&mut self) -> Option<&'a str> {
        let start = self.i;
        if !self.eat(b'"') {
            return None;
        }
        loop {
            match *self.b.get(self.i)? {
                b'"' => {
                    self.i += 1;
                    return self.s.get(start..self.i);
                }
                b'\\' => self.i += 2,
                c if c < 0x20 => return None,
                _ => self.i += 1,
            }
        }
    }

    /// A number, `true`, `false` or `null`.
    fn literal(&mut self) -> Option<&'a str> {
        let start = self.i;
        while self
            .b
            .get(self.i)
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.'))
        {
            self.i += 1;
        }
        let tok = self.s.get(start..self.i)?;
        let t = tok.strip_prefix('-').unwrap_or(tok);
        let number = t.starts_with(|c: char| c.is_ascii_digit())
            && t.bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-'));
        (matches!(tok, "true" | "false" | "null") || number).then_some(tok)
    }
}

// ---------------------------------------------------------------------------
// Layout

/// One past the `'\n'` that ends the line holding byte `i`.
fn line_end(text: &str, i: usize) -> usize {
    text.get(i..)
        .and_then(|r| r.find('\n'))
        .map_or(text.len(), |n| i + n + 1)
}

/// Whether only spaces and tabs come before byte `i` on its line.
fn starts_line(text: &str, i: usize) -> bool {
    text.get(..i).is_some_and(|before| {
        before
            .rsplit('\n')
            .next()
            .is_some_and(|l| l.bytes().all(|c| matches!(c, b' ' | b'\t')))
    })
}

/// Whether the rest of the line from byte `i` holds only whitespace and
/// comments that end on it.
fn rest_is_trivia(text: &str, i: usize) -> bool {
    let Some(mut s) = text.get(i..line_end(text, i)) else {
        return false;
    };
    loop {
        s = s.trim_start();
        if s.is_empty() || s.starts_with("//") {
            return true;
        }
        let Some(r) = s.strip_prefix("/*") else {
            return false;
        };
        match r.find("*/") {
            Some(n) if !r[..n].contains('\n') => s = &r[n + 2..],
            _ => return false,
        }
    }
}

/// Whether `obj` is laid out one member per line, so it merges key by key.
fn keyed_layout(text: &str, obj: &Obj<'_>) -> bool {
    rest_is_trivia(text, obj.open + 1)
        && starts_line(text, obj.close)
        && obj
            .members
            .iter()
            .all(|m| starts_line(text, m.start) && rest_is_trivia(text, m.end()))
}

/// Whether the root is a keyed object and nothing follows its `}` on its
/// line but trivia.
fn canonical(text: &str, root: &Obj<'_>) -> bool {
    keyed_layout(text, root) && rest_is_trivia(text, root.close + 1)
}

/// No object, at any depth, has two members with the same key.
fn no_duplicates(obj: &Obj<'_>) -> bool {
    let mut keys: Vec<&str> = obj.members.iter().map(|m| m.key).collect();
    keys.sort_unstable();
    keys.windows(2).all(|w| w[0] != w[1])
        && obj
            .members
            .iter()
            .filter_map(|m| m.obj.as_ref())
            .all(no_duplicates)
}

/// Visit `obj` and every keyed object under it, with its key path.
fn walk_keyed<'a>(
    text: &str,
    obj: &Obj<'a>,
    path: &mut Vec<String>,
    f: &mut dyn FnMut(&[String], &Obj<'a>),
) {
    f(path, obj);
    for m in &obj.members {
        if let Some(o) = m.obj.as_ref().filter(|o| keyed_layout(text, o)) {
            path.push(m.key.to_owned());
            walk_keyed(text, o, path, f);
            path.pop();
        }
    }
}

/// Split a JSONC document into keyed entries; `None` outside the subset.
fn body(text: &str) -> Option<Body<'_>> {
    let root = parse(text)?;
    if !canonical(text, &root) || !no_duplicates(&root) {
        return None;
    }
    body_of(text, &root)
}

/// Split `text`, whose parse is `root` (checked `canonical` and
/// `no_duplicates`), into keyed entries.
fn body_of<'a>(text: &'a str, root: &Obj<'_>) -> Option<Body<'a>> {
    let head_end = line_end(text, root.open);
    let (members, last) = members(text, root, head_end)?;
    Some(Body {
        head: text.get(..head_end)?,
        members,
        tail: text.get(last..)?,
    })
}

/// The entries of keyed object `obj`, the first starting at `from`, and
/// where the last one ends.
fn members<'a>(text: &'a str, obj: &Obj<'_>, from: usize) -> Option<(Vec<Entry<'a>>, usize)> {
    let mut out = Vec::with_capacity(obj.members.len());
    let mut at = from;
    for m in &obj.members {
        let end = line_end(text, m.end());
        let sub = match &m.obj {
            Some(o) if keyed_layout(text, o) => {
                let head_end = line_end(text, o.open);
                let (members, last) = members(text, o, head_end)?;
                Some(Body {
                    head: text.get(at..head_end)?,
                    members,
                    tail: text.get(last..end)?,
                })
            }
            _ => None,
        };
        out.push(Entry {
            key: m.key.to_owned(),
            text: text.get(at..end)?,
            body: sub,
        });
        at = end;
    }
    Some((out, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(base: &str, ours: &str, theirs: &str) -> String {
        match merge(base, ours, theirs) {
            Structured::Clean(s) => s,
            other => panic!("{other:?}"),
        }
    }

    const BASE: &str = "\
{
  // Shared settings.
  \"compilerOptions\": {
    \"target\": \"ES2022\", // keep in sync with Node
    /* module system */
    \"module\": \"NodeNext\",
    \"strict\": true
  },
  \"include\": [\"src\"]
}
";

    #[test]
    fn comments_parallel_options_merge_clean() {
        let ours = BASE.replace(
            "    \"strict\": true\n",
            "    \"strict\": true,\n    // Build output.\n    \"outDir\": \"dist\"\n",
        );
        let theirs = BASE
            .replace(
                "    \"strict\": true\n",
                "    \"strict\": true,\n    \"declaration\": true\n",
            )
            .replace(
                "  \"include\": [\"src\"]\n",
                "  \"include\": [\"src\"],\n  \"exclude\": [\"node_modules\"]\n",
            );
        assert_eq!(
            clean(BASE, &ours, &theirs),
            "\
{
  // Shared settings.
  \"compilerOptions\": {
    \"target\": \"ES2022\", // keep in sync with Node
    /* module system */
    \"module\": \"NodeNext\",
    \"strict\": true,
    // Build output.
    \"outDir\": \"dist\",
    \"declaration\": true
  },
  \"include\": [\"src\"],
  \"exclude\": [\"node_modules\"]
}
"
        );
    }

    #[test]
    fn trailing_commas_are_kept() {
        let base = "{\n  \"a\": 1,\n  \"b\": {\n    \"x\": 1,\n  },\n}\n";
        let ours = "{\n  \"a\": 2,\n  \"b\": {\n    \"x\": 1,\n    \"y\": 2,\n  },\n}\n";
        let theirs =
            "{\n  \"a\": 1,\n  \"b\": {\n    \"x\": 1,\n    \"z\": 3,\n  },\n  \"c\": 3,\n}\n";
        assert_eq!(
            clean(base, ours, theirs),
            "{\n  \"a\": 2,\n  \"b\": {\n    \"x\": 1,\n    \"y\": 2,\n    \"z\": 3,\n  },\n  \"c\": 3,\n}\n"
        );
    }

    #[test]
    fn same_key_changed_differently_conflicts() {
        let ours = BASE.replace("ES2022", "ES2023");
        let theirs = BASE.replace("ES2022", "ES2020");
        assert!(merge(BASE, &ours, &theirs).is_conflict());
        // Changed on one side, removed on the other.
        let removed = BASE.replace("    \"module\": \"NodeNext\",\n", "");
        let changed = BASE.replace("NodeNext", "ESNext");
        assert!(merge(BASE, &removed, &changed).is_conflict());
    }

    #[test]
    fn unsupported_inputs_fall_back() {
        let ok = "{\n  \"a\": 1\n}\n";
        for bad in [
            "{\n  \"a\": 1,, \n}\n",           // double comma
            "{\n  \"a\": 1 /* open\n}\n",      // unterminated comment
            "{ \"a\": 1,\n  \"b\": 2\n}\n",    // member on the `{` line
            "{\n  \"a\": 1, \"b\": 2\n}\n",    // two members on one line
            "{\n  \"a\": 1,\n  \"a\": 2\n}\n", // duplicate key
            "{\n  \"a\\u0041\": 1\n}\n",       // escaped key
            "[1, 2]\n",                        // root is not an object
            "{\n  \"a\": 1\n}\n}\n",           // trailing junk
            "{\n  \"a\": undefined\n}\n",      // not JSON
            "{\n  \"a\": 1 }\n",               // `}` not on its own line
        ] {
            assert_eq!(merge(ok, ok, bad), Structured::Unsupported, "{bad:?}");
            assert_eq!(merge(bad, ok, ok), Structured::Unsupported, "{bad:?}");
        }
    }

    #[test]
    fn leaf_objects_and_arrays_merge_as_lines() {
        let base = "{\n  \"paths\": { \"@a/*\": [\"a/*\"] },\n  \"lib\": [\n    \"dom\",\n    \"es2020\",\n    \"x\",\n  ],\n}\n";
        let ours = base.replace("\"dom\"", "\"dom.iterable\"");
        let theirs = base.replace("\"x\"", "\"y\"");
        assert_eq!(
            clean(base, &ours, &theirs),
            base.replace("\"dom\"", "\"dom.iterable\"")
                .replace("\"x\"", "\"y\"")
        );
        // An inline object changed on both sides is one value: a conflict.
        let o = base.replace("\"a/*\"]", "\"b/*\"]");
        let t = base.replace("\"a/*\"]", "\"c/*\"]");
        assert!(merge(base, &o, &t).is_conflict());
    }

    #[test]
    fn comment_carried_by_both_sides_is_not_doubled() {
        let base = "{\n  \"a\": 1,\n  // end\n}\n";
        let ours = "{\n  \"a\": 1,\n  // end\n  \"b\": 2\n}\n";
        let theirs = "{\n  \"a\": 1,\n  // end\n  \"c\": 3\n}\n";
        assert!(!matches!(merge(base, ours, theirs), Structured::Clean(_)));
        // Theirs deletes the comment ours' new key now follows: not clean.
        let theirs = "{\n  \"a\": 1\n}\n";
        assert!(!matches!(merge(base, ours, theirs), Structured::Clean(_)));
    }

    #[test]
    fn strict_json_with_odd_layout_stays_strict() {
        // Plain JSON the strict merge would reprint differently: a nested
        // object written `"a":{` with no space; no trailing commas added.
        let base = "{\n    \"a\":{\n        \"x\": 1\n    }\n}\n";
        let ours = "{\n    \"a\":{\n        \"x\": 1,\n        \"y\": 2\n    }\n}\n";
        let theirs = "{\n    \"a\":{\n        \"x\": 1\n    },\n    \"b\": true\n}\n";
        let merged = clean(base, ours, theirs);
        assert_eq!(
            merged,
            "{\n    \"a\":{\n        \"x\": 1,\n        \"y\": 2\n    },\n    \"b\": true\n}\n"
        );
        assert!(serde_json::from_str::<serde_json::Value>(&merged).is_ok());
    }

    #[test]
    fn crlf_and_no_final_newline() {
        let base = "{\r\n  \"a\": 1 // one\r\n}";
        let ours = "{\r\n  \"a\": 1, // one\r\n  \"b\": 2\r\n}";
        let theirs = "{\r\n  \"a\": 1, // one\r\n  \"c\": 3\r\n}";
        assert_eq!(
            clean(base, ours, theirs),
            "{\r\n  \"a\": 1, // one\r\n  \"b\": 2,\r\n  \"c\": 3\r\n}"
        );
    }

    /// The merge as it was before `Normalized` kept its parse tree: each
    /// version normalized, then the normalized text parsed again by `body`.
    fn merge_parsing_twice(base: &str, ours: &str, theirs: &str) -> Structured {
        fn normalized(text: &str) -> Option<(String, HashMap<Vec<String>, bool>)> {
            let n = Normalized::new(text)?;
            Some((n.text, n.trailing))
        }
        let (Some(b), Some(o), Some(t)) = (normalized(base), normalized(ours), normalized(theirs))
        else {
            return Structured::Unsupported;
        };
        let (Some(bb), Some(ob), Some(tb)) = (body(&b.0), body(&o.0), body(&t.0)) else {
            return Structured::Unsupported;
        };
        let (merged, keys) = match keyed::merge_body(Some(&bb), &ob, &tb, &fragment_ok) {
            Ok(m) => m,
            Err(keyed::Conflict) => return Structured::unnamed_conflict(),
        };
        let Some(text) = restore_commas(&merged, &[&o.1, &t.1, &b.1]) else {
            return Structured::unnamed_conflict();
        };
        let reparsed = parse(&text).and_then(|root| {
            let keys: Vec<&str> = root.members.iter().map(|m| m.key).collect();
            (canonical(&text, &root) && no_duplicates(&root)).then_some(keys)
        });
        match reparsed {
            Some(k) if k == keys && !comments_multiplied(base, &text, ours, theirs) => {
                Structured::Clean(text)
            }
            _ => Structured::unnamed_conflict(),
        }
    }

    /// Every fixture with three versions (the JSONC ones, and the JSON,
    /// TOML, YAML and other ones, which must stay `Unsupported` or merge
    /// alike), plus the inputs of the tests above.
    fn three_way_inputs() -> Vec<(String, String, String, String)> {
        let root = crate::test_support::manifest_dir().join("src/structured/fixtures");
        let mut out = Vec::new();
        let mut dirs: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        dirs.sort();
        for dir in dirs {
            let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok();
            if let (Some(b), Some(o), Some(t)) = (read("base"), read("ours"), read("theirs")) {
                out.push((dir.display().to_string(), b, o, t));
            }
        }
        let crlf = (
            "{\r\n  \"a\": 1 // one\r\n}",
            "{\r\n  \"a\": 1, // one\r\n  \"b\": 2\r\n}",
            "{\r\n  \"a\": 1, // one\r\n  \"c\": 3\r\n}",
        );
        let commas = (
            "{\n  \"a\": 1,\n  \"b\": {\n    \"x\": 1,\n  },\n}\n",
            "{\n  \"a\": 2,\n  \"b\": {\n    \"x\": 1,\n    \"y\": 2,\n  },\n}\n",
            "{\n  \"a\": 1,\n  \"b\": {\n    \"x\": 1,\n    \"z\": 3,\n  },\n  \"c\": 3,\n}\n",
        );
        let nested = (
            "{\n  \"a\": {\n    \"b\": {\n      \"c\": 1 /* c */\n    } // b\n  }\n}\n",
            "{\n  \"a\": {\n    \"b\": {\n      \"c\": 1, /* c */\n      \"d\": 2\n    } // b\n  }\n}\n",
            "{\n  \"a\": {\n    \"b\": {\n      \"c\": 1 /* c */\n    }, // b\n    \"e\": [1]\n  },\n  \"f\": { \"g\": 1 }\n}\n",
        );
        for (name, (b, o, t)) in [("crlf", crlf), ("commas", commas), ("nested", nested)] {
            out.push((name.into(), b.into(), o.into(), t.into()));
        }
        out
    }

    /// Parsing each version once gives byte-identical results to parsing
    /// the normalized text again, on every fixture and in every role.
    #[test]
    fn single_parse_output_is_identical() {
        let mut jsonc = 0;
        for (name, b, o, t) in three_way_inputs() {
            for (x, y, z) in [(&b, &o, &t), (&b, &t, &o), (&o, &b, &t)] {
                let got = merge(x, y, z);
                assert_eq!(got, merge_parsing_twice(x, y, z), "{name}");
                if name.contains("jsonc") && matches!(got, Structured::Clean(_)) {
                    jsonc += 1;
                }
            }
        }
        // The JSONC fixtures really merge here, not fall back.
        assert!(jsonc > 0);
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/tsconfig_jsonc_parallel_options");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        assert_eq!(
            merge(&read("base"), &read("ours"), &read("theirs")),
            Structured::Clean(read("expected"))
        );
    }

    /// The tree `Normalized` keeps is the tree a parse of its text gives,
    /// and it splits into the same entries.
    #[test]
    fn shifted_tree_matches_reparse() {
        for (name, b, o, t) in three_way_inputs() {
            for v in [&b, &o, &t] {
                let Some(n) = Normalized::new(v) else {
                    continue;
                };
                assert_eq!(parse(&n.text).as_ref(), Some(&n.root), "{name}");
                assert_eq!(
                    format!("{:?}", n.body()),
                    format!("{:?}", body(&n.text)),
                    "{name}"
                );
            }
        }
    }

    /// The fixture: a `tsconfig.json` with comments and trailing commas,
    /// `target` changed differently on both sides, conflicts on that line
    /// only; theirs' new key is merged.
    #[test]
    fn fixture_same_key_conflicts_on_that_key_only() {
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/tsconfig_jsonc_same_key_conflict");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let (base, ours, theirs) = (read("base"), read("ours"), read("theirs"));
        assert!(merge(&base, &ours, &theirs).is_conflict());
        let r = crate::merge::merge_files_report(
            std::path::Path::new("tsconfig.json"),
            &base,
            &ours,
            &theirs,
            &crate::merge::MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(r.outcome.conflicts(), 1, "{r:?}");
        let text = r.outcome.text();
        let hunk = &text[text.find("<<<<<<<").unwrap()..text.find(">>>>>>>").unwrap()];
        assert!(hunk.contains("ES2023") && hunk.contains("ES2020"), "{text}");
        assert!(!hunk.contains("exclude"), "{text}");
        assert!(
            text.contains("  \"exclude\": [\"node_modules\"],\n"),
            "{text}"
        );
    }

    /// Each way [`introduced_repeat`] decides how many copies the inputs
    /// explain, in both side orders. A version without its comma does not
    /// parse.
    #[test]
    fn introduced_repeat_counts_against_the_readable_versions() {
        const ONE: &str = "{\"n\": 1, \"a\": 1}";
        const NONE: &str = "{\"a\": 1}";
        const TWO: &str = "{\"n\": 1, \"a\": 1, \"n\": 9}";
        const THREE: &str = "{\"n\": 1, \"a\": 1, \"n\": 9, \"n\": 5}";
        const BAD: &str = "{\"n\": 1 \"a\": 1}";
        // (name, base, ours, theirs, merged, the new repeat).
        let cases = [
            ("added twice", NONE, ONE, ONE, TWO, Some("n")),
            ("no repeat", NONE, ONE, NONE, ONE, None),
            ("old repeat", TWO, TWO, TWO, TWO, None),
            ("one side's own repeat", NONE, TWO, NONE, TWO, None),
            ("one side removed it", TWO, ONE, TWO, TWO, Some("n")),
            ("both changed it", TWO, THREE, ONE, THREE, None),
            ("bad base", BAD, ONE, ONE, TWO, Some("n")),
            ("bad base, own repeat", BAD, TWO, ONE, TWO, None),
            ("one bad side", NONE, BAD, ONE, TWO, Some("n")),
            ("one bad side and base", BAD, BAD, ONE, TWO, Some("n")),
            ("one bad side, old repeat", TWO, BAD, TWO, TWO, None),
            ("one bad side, more copies", TWO, BAD, TWO, THREE, Some("n")),
            ("bad sides", NONE, BAD, BAD, TWO, Some("n")),
            ("bad sides, old repeat", TWO, BAD, BAD, TWO, None),
            ("nothing parses", BAD, BAD, BAD, TWO, Some("n")),
            ("bad merged text", NONE, ONE, ONE, BAD, None),
        ];
        for (name, base, ours, theirs, merged, want) in cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let got = introduced_repeat(base, o, t, merged);
                assert_eq!(got.as_deref(), want, "{name}");
            }
        }
        // Where the key sits, how it is spelled, and what is printed of it.
        for (merged, want) in [
            ("{\"x\": {\"n\": 1, /* c */ \"n\": 2,},}", "x.n"),
            ("{\"l\": [0, {\"n\": 1, \"\\u006e\": 2}]}", "l[].n"),
            ("{\"n\\n\": 1, \"n\\n\": 2}", "n?"),
        ] {
            let got = introduced_repeat("{}", "{}", "{}", merged);
            assert_eq!(got.as_deref(), Some(want), "{merged}");
        }
        let deep = format!("{}{TWO}{}", "[".repeat(200), "]".repeat(200));
        assert_eq!(introduced_repeat("{}", "{}", "{}", &deep), None);
    }
}
