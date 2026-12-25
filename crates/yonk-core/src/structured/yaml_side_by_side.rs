//! YAML keys, named list items and workflow steps edited side by side, where
//! git's line merge conflicts.
//!
//! The callers are plain YAML files (`*.yml`, `*.yaml` that is no workflow,
//! Compose, pre-commit or lock file) and, after their own key merge, workflows
//! and Compose files (`yaml::merge_guarded`). They ask only where git's line
//! merge conflicts, and use a result only when it is clean, so a clean result
//! must be right: no later check looks at it. Everything in doubt is
//! [`Structured::Unsupported`], which keeps git's conflict.
//!
//! The merge is the shared keyed merge ([`keyed`]) over `yaml::parse_lists`,
//! in which a list of mappings is split too: an item with a `name:` is keyed
//! by it, any other by its first line. So one side can add, change or remove
//! a key or an item next to one the other side touched. What both sides added
//! at one place comes out ours first, then theirs. The order of a list has
//! meaning (steps run in turn), so there [`arrange`] puts what one side added
//! in place of an item it removed where that item was: what the other side
//! added before or after the item stays before or after its replacement,
//! whichever side is ours.
//!
//! What both sides changed stays a conflict: a scalar, a flow collection, a
//! `>` text, a plain list. The one exception is a `|` text (a `run: |`
//! script), merged as lines where that merge is clean, as git does.
//!
//! [`safe`] refuses, before the merge, shapes in which joining entries could
//! go wrong; [`sound`] checks the result.

use super::keyed::{self, Body, Entry};
use super::{yaml, Structured};
use std::collections::{HashMap, HashSet};

/// Merge three versions: [`Structured::Clean`], or
/// [`Structured::Unsupported`] to keep git's conflict.
pub(super) fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    try_merge(base, ours, theirs).map_or(Structured::Unsupported, Structured::Clean)
}

fn try_merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    // Entries of a side with other line endings would leave a mixed file.
    let crlf = line_ending(base)?;
    if line_ending(ours)? != crlf || line_ending(theirs)? != crlf {
        return None;
    }
    let b = yaml::parse_lists(base)?;
    let o = yaml::parse_lists(ours)?;
    let t = yaml::parse_lists(theirs)?;
    if !safe(&b, &o, &t, Kind::Map) {
        return None;
    }
    let (joined, keys) =
        keyed::merge_body_with(Some(&b), &o, &t, &literal_ok, &|_, _, _| None).ok()?;
    let mut text = String::with_capacity(joined.len());
    let j = yaml::parse_lists(&joined)?;
    arrange(&j, [&b, &o, &t], Kind::Map, &mut text)?;
    let m = yaml::parse_lists(&text)?;
    let same_keys = m.members.iter().map(|e| e.key.as_str()).eq(keys);
    let ok = same_keys
        && yaml::preserves_lines([&b, &o, &t, &m])
        && yaml::added_twice([base, ours, theirs], &text).is_none()
        && !comment_twice([base, ours, theirs], &text)
        && sound(&m, [Some(&b), Some(&o), Some(&t)], Kind::Map)
        && !dangling(&b, &o, ours, &text)
        && !dangling(&b, &t, theirs, &text);
    ok.then_some(text)
}

/// Whether every line ends in CRLF (`true`) or none does; `None` for a mix.
fn line_ending(text: &str) -> Option<bool> {
    let cr = text.matches('\r').count();
    if cr == 0 {
        return Some(false);
    }
    (cr == text.matches("\r\n").count() && cr == text.matches('\n').count()).then_some(true)
}

/// Whether the merged text repeats a comment more often than the two sides'
/// edits account for: both added a key after one trailing comment, and each
/// key took that comment along.
fn comment_twice([b, o, t]: [&str; 3], merged: &str) -> bool {
    let mut counts: HashMap<&str, [usize; 4]> = HashMap::new();
    for (i, text) in [b, o, t, merged].into_iter().enumerate() {
        for l in text.lines().map(str::trim).filter(|l| l.starts_with('#')) {
            counts.entry(l).or_default()[i] += 1;
        }
    }
    counts.values().any(|&[b, o, t, m]| m + b > o + t)
}

/// What a [`Body`] is: a mapping, a list, or the mapping of one list item.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Map,
    List,
    Item,
}

/// The kind of `inner`, the value of a member of a `parent`.
fn child(parent: Kind, inner: &Body<'_>) -> Kind {
    if parent == Kind::List {
        Kind::Item
    } else if key_line(inner.members.first()).is_some_and(yaml::is_dash) {
        Kind::List
    } else {
        Kind::Map
    }
}

/// The first line of an entry that is no comment.
fn key_line<'a>(e: Option<&Entry<'a>>) -> Option<&'a str> {
    e?.text.lines().find(|l| !yaml::is_trivia(l))
}

fn find<'e, 'a>(b: &'e Body<'a>, key: &str) -> Option<&'e Entry<'a>> {
    b.members.iter().find(|e| e.key == key)
}

/// The members of a body by key.
type Index<'e, 'a> = HashMap<&'e str, &'e Entry<'a>>;

fn index<'e, 'a>(b: &'e Body<'a>) -> Index<'e, 'a> {
    b.members.iter().map(|e| (e.key.as_str(), e)).collect()
}

/// The members of `b` whose key is not in `old`.
fn added<'e, 'a>(b: &'e Body<'a>, old: &Index<'_, '_>) -> Vec<&'e Entry<'a>> {
    let members = b.members.iter();
    members
        .filter(|e| !old.contains_key(e.key.as_str()))
        .collect()
}

/// Whether the three versions of a mapping or list that both sides changed
/// can be merged by key, all the way down to where only one side changed.
fn safe(b: &Body<'_>, o: &Body<'_>, t: &Body<'_>, kind: Kind) -> bool {
    // The column of the members, and for a list item the gap after its dash.
    let column = |x: &Body<'_>| {
        key_line(x.members.first()).map(|l| {
            let n = yaml::indent(l);
            let dash = yaml::is_dash(l);
            (dash, n, if dash { yaml::indent(&l[n + 1..]) } else { 0 })
        })
    };
    let Some(col) = column(b) else {
        return false; // an empty base says nothing about what goes together
    };
    if column(o) != Some(col) || column(t) != Some(col) {
        return false;
    }
    let (bi, oi, ti) = (index(b), index(o), index(t));
    let (new_o, new_t) = (added(o, &bi), added(t, &bi));
    // Added by both: one entry when it is the same key and text, but a list
    // may want the item twice.
    let clash = |e: &&Entry<'_>| {
        ti.get(e.key.as_str())
            .is_some_and(|x| kind == Kind::List || x.text != e.text)
    };
    if new_o.iter().any(clash) {
        return false;
    }
    // Removed by both with something new beside it: perhaps one entry
    // renamed in two ways, and the merge would keep both.
    let gone = |e: &Entry<'_>| {
        let k = e.key.as_str();
        !oi.contains_key(k) && !ti.contains_key(k)
    };
    if !(new_o.is_empty() && new_t.is_empty()) && b.members.iter().any(gone) {
        return false;
    }
    let kind_ok = match kind {
        Kind::List => {
            list_safe(b, [(o, &oi), (t, &ti)], &bi)
                && !same_work(&new_o, &new_t)
                && !moved(b, o, &oi, &new_o)
                && !moved(b, t, &ti, &new_t)
        }
        // The first key carries the dash.
        Kind::Item => {
            let first = |x: &Body<'_>| x.members[0].key.clone();
            first(b) == first(o) && first(b) == first(t) && same_action(b, o, t)
        }
        Kind::Map => same_action(b, o, t),
    };
    kind_ok
        && b.members.iter().all(|be| {
            let (Some(oe), Some(te)) = (oi.get(be.key.as_str()), ti.get(be.key.as_str())) else {
                return true;
            };
            if oe.text == te.text || oe.text == be.text || te.text == be.text {
                return true;
            }
            match (&be.body, &oe.body, &te.body) {
                (Some(bb), Some(ob), Some(tb)) => {
                    let k = child(kind, bb);
                    k == child(kind, ob) && k == child(kind, tb) && safe(bb, ob, tb, k)
                }
                // The merge leaves these to `literal_ok`.
                _ => true,
            }
        })
}

/// Whether both sides kept a list's items in order, and all of those
/// without a name: such an item has nothing to recognise it by once its
/// first line changes.
fn list_safe(b: &Body<'_>, sides: [(&Body<'_>, &Index<'_, '_>); 2], bi: &Index<'_, '_>) -> bool {
    fn keys<'e>(x: &'e Body<'_>) -> impl Iterator<Item = &'e str> {
        x.members.iter().map(|e| e.key.as_str())
    }
    let named = |k: &&str| k.starts_with("- name:");
    sides.iter().all(|(x, xi)| {
        let kept = keys(b).filter(|k| xi.contains_key(k));
        let now = keys(x).filter(|k| bi.contains_key(k));
        kept.eq(now)
            && keys(b)
                .filter(|k| !named(k))
                .eq(keys(x).filter(|k| !named(k)))
    })
}

/// Where in a list an item goes. The item at `i` in base is at `2 * i + 2`,
/// so the odd numbers are the gaps between two base items.
type Place = usize;

/// The place of each item of `side`, by key. What the side added goes in the
/// gap where it stands; where the side also removed base items there, it
/// replaces them and goes to the place of the first. The second value holds
/// the first and last place of each such replaced run. The side keeps base's
/// order ([`list_safe`]).
fn places<'e>(b: &Body<'_>, side: &'e Body<'_>) -> (HashMap<&'e str, Place>, Vec<(Place, Place)>) {
    let base: HashMap<&str, Place> = b
        .members
        .iter()
        .enumerate()
        .map(|(i, e)| (e.key.as_str(), 2 * i + 2))
        .collect();
    let mut out = HashMap::with_capacity(side.members.len());
    let mut runs = Vec::new();
    let mut new: Vec<&str> = Vec::new();
    let mut prev = 0;
    let end = 2 * b.members.len() + 2;
    let keys = side.members.iter().map(|e| Some(e.key.as_str()));
    for k in keys.chain([None]) {
        let at = k.map_or(Some(end), |k| base.get(k).copied());
        let Some(at) = at else {
            new.extend(k);
            continue;
        };
        if !new.is_empty() {
            let replaced = at > prev + 2;
            if replaced {
                runs.push((prev + 2, at - 2));
            }
            let place = if replaced { prev + 2 } else { prev + 1 };
            out.extend(new.drain(..).map(|k| (k, place)));
        }
        out.extend(k.map(|k| (k, at)));
        prev = at;
    }
    (out, runs)
}

/// Write the merged `m` to `out`, with the items of every list both sides
/// changed at their [`places`]. `None` when one side added an item in the
/// middle of a run of items the other side replaced: nothing says which of
/// them the replacement stands for.
fn arrange(m: &Body<'_>, [b, o, t]: [&Body<'_>; 3], kind: Kind, out: &mut String) -> Option<()> {
    let (bi, oi, ti) = (index(b), index(o), index(t));
    let mut members: Vec<&Entry<'_>> = m.members.iter().collect();
    if kind == Kind::List {
        let ((po, runs_o), (pt, runs_t)) = (places(b, o), places(b, t));
        let inside = |runs: &[(Place, Place)], x: &HashMap<&str, Place>| {
            x.values()
                .any(|p| p % 2 == 1 && runs.iter().any(|(first, last)| first < p && p < last))
        };
        if inside(&runs_o, &pt) || inside(&runs_t, &po) {
            return None;
        }
        // A stable sort: ours stay first where both added in one gap.
        members.sort_by_key(|e| {
            let k = e.key.as_str();
            po.get(k).or_else(|| pt.get(k)).copied()
        });
    }
    out.push_str(m.head);
    for e in members {
        let k = e.key.as_str();
        match (&e.body, bi.get(k), oi.get(k), ti.get(k)) {
            (Some(inner), Some(be), Some(oe), Some(te))
                if oe.text != te.text && oe.text != be.text && te.text != be.text =>
            {
                let below = [be.body.as_ref()?, oe.body.as_ref()?, te.body.as_ref()?];
                arrange(inner, below, child(kind, inner), out)?;
            }
            _ => out.push_str(e.text),
        }
    }
    out.push_str(m.tail);
    Some(())
}

/// Whether `side` removed an item and added one that does the same work
/// elsewhere in the list: renamed and moved, so what the other side put next
/// to it may belong to it still.
fn moved(b: &Body<'_>, side: &Body<'_>, si: &Index<'_, '_>, new: &[&Entry<'_>]) -> bool {
    let (at, runs) = places(b, side);
    b.members.iter().enumerate().any(|(i, old)| {
        if si.contains_key(old.key.as_str()) {
            return false;
        }
        let was = work(old);
        let run = runs
            .iter()
            .find(|(first, last)| (*first..=*last).contains(&(2 * i + 2)));
        new.iter().any(|e| {
            at.get(e.key.as_str()) != run.map(|r| &r.0) && work(e).iter().any(|w| was.contains(w))
        })
    })
}

/// What an item does: its `id`, script, image and action.
fn work(e: &Entry<'_>) -> Vec<(&'static str, String)> {
    let field = |k: &'static str| {
        let v = value(find(e.body.as_ref()?, k)?);
        Some((k, if k == "uses" { action(&v) } else { v }))
    };
    let fields = ["id", "run", "image", "uses"];
    fields.into_iter().filter_map(field).collect()
}

/// Whether an item one side added does the work of one the other side added:
/// the same `id`, script, image or action under two names.
fn same_work(new_o: &[&Entry<'_>], new_t: &[&Entry<'_>]) -> bool {
    let ours: HashSet<_> = new_o.iter().flat_map(|e| work(e)).collect();
    new_t
        .iter()
        .flat_map(|e| work(e))
        .any(|w| ours.contains(&w))
}

/// Whether a step or job that both sides changed still uses the same action:
/// one side's `with:` would otherwise go to the other side's new action.
fn same_action(b: &Body<'_>, o: &Body<'_>, t: &Body<'_>) -> bool {
    let uses = |x: &Body<'_>| find(x, "uses").map(|e| action(&value(e)));
    uses(b) == uses(o) && uses(b) == uses(t)
}

/// An action without its version.
fn action(uses: &str) -> String {
    uses.split('@').next().unwrap_or(uses).to_owned()
}

/// The value of an entry, for comparing: unquoted, or its lines trimmed.
fn value(e: &Entry<'_>) -> String {
    if let Some(v) = yaml::plain_value(e) {
        return v.to_owned();
    }
    let mut lines = e.text.lines().filter(|l| !yaml::is_trivia(l));
    let first = lines.next().and_then(|l| l.split_once(':'));
    let mut out = first.map_or("", |(_, v)| v.trim()).to_owned();
    for l in lines {
        out.push('\n');
        out.push_str(l.trim());
    }
    out
}

/// Accepts the line merge of an entry both sides changed: only a `|` text
/// that is still one entry with its key.
fn literal_ok(text: &str, ours: &Entry<'_>) -> bool {
    let literal = |e: &Entry<'_>| {
        let l = key_line(Some(e)).map(|l| l.trim_start_matches([' ', '-']));
        l.and_then(yaml::key_of)
            .is_some_and(|(_, v)| v.trim_start().starts_with('|'))
    };
    literal(ours) && yaml::parse_lists_entry(text).is_some_and(|m| m.key == ours.key && literal(&m))
}

/// Keys that one mapping may not hold together, in workflows, Kubernetes
/// manifests and Compose files.
const EXCLUSIVE: [(&str, &str); 13] = [
    ("run", "uses"),
    ("run", "with"),
    ("uses", "steps"),
    ("uses", "runs-on"),
    ("uses", "shell"),
    ("uses", "working-directory"),
    ("branches", "branches-ignore"),
    ("tags", "tags-ignore"),
    ("paths", "paths-ignore"),
    ("value", "valueFrom"),
    ("configMapKeyRef", "secretKeyRef"),
    ("configMapRef", "secretRef"),
    ("network_mode", "networks"),
];

/// Whether no mapping of the merged `m` holds an [`EXCLUSIVE`] pair, and no
/// list an `id` twice, that none of the `inputs` (the same place in base,
/// ours and theirs) holds.
fn sound(m: &Body<'_>, inputs: [Option<&Body<'_>>; 3], kind: Kind) -> bool {
    let was = |f: &dyn Fn(&Body<'_>) -> bool| inputs.iter().flatten().any(|x| f(x));
    if kind == Kind::List {
        let twice = |x: &Body<'_>| {
            let mut seen = HashSet::new();
            ids(x).into_iter().any(|id| !seen.insert(id))
        };
        if twice(m) && !was(&twice) {
            return false;
        }
    } else {
        for (p, q) in EXCLUSIVE {
            let both = |x: &Body<'_>| find(x, p).is_some() && find(x, q).is_some();
            if both(m) && !was(&both) {
                return false;
            }
        }
    }
    let inputs = inputs.map(|x| x.map(index).unwrap_or_default());
    m.members.iter().all(|e| {
        let Some(inner) = &e.body else { return true };
        let below = [0, 1, 2].map(|i| inputs[i].get(e.key.as_str())?.body.as_ref());
        sound(inner, below, child(kind, inner))
    })
}

/// The `id` of each item of a list that has one.
fn ids(list: &Body<'_>) -> Vec<String> {
    let id = |e: &Entry<'_>| Some(value(find(e.body.as_ref()?, "id")?));
    list.members.iter().filter_map(id).collect()
}

/// Mappings whose keys are names that other places refer to.
const NAMES: [&str; 11] = [
    "env",
    "environment",
    "outputs",
    "inputs",
    "jobs",
    "services",
    "volumes",
    "networks",
    "configs",
    "secrets",
    "stages",
];

/// Whether the merged text mentions a name that `side` (its text is
/// `side_text`) removed on a line `side` doesn't have: the other side may
/// still use what is gone.
fn dangling(base: &Body<'_>, side: &Body<'_>, side_text: &str, merged: &str) -> bool {
    let mut names = HashSet::new();
    removed(base, side, Kind::Map, None, &mut names);
    if names.is_empty() {
        return false;
    }
    let mut left: HashMap<&str, usize> = HashMap::new();
    for l in side_text.lines() {
        *left.entry(l).or_default() += 1;
    }
    merged.lines().any(|l| match left.get_mut(l) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => names.iter().any(|name| mentions(l, name)),
    })
}

/// Whether `name` is in `l` as a whole word.
fn mentions(l: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    !name.is_empty()
        && l.match_indices(name).any(|(i, _)| {
            !l[..i].chars().next_back().is_some_and(word)
                && !l[i + name.len()..].chars().next().is_some_and(word)
        })
}

/// Collect the names in `b`, the value of the key `under`, that are gone from
/// `side`: keys of [`NAMES`] mappings, step ids, and the names of list items,
/// except of `steps:`, which nothing can refer to.
fn removed(
    b: &Body<'_>,
    side: &Body<'_>,
    kind: Kind,
    under: Option<&str>,
    names: &mut HashSet<String>,
) {
    if kind == Kind::List {
        let now: HashSet<String> = ids(side).into_iter().collect();
        names.extend(ids(b).into_iter().filter(|id| !now.contains(id)));
    }
    let empty = Body::default();
    let left = index(side);
    for e in &b.members {
        let now = left.get(e.key.as_str());
        if now.is_none() {
            match kind {
                Kind::List if under != Some("steps") => {
                    names.extend(e.key.strip_prefix("- name:").map(str::to_owned));
                }
                Kind::Map if under.is_some_and(|u| NAMES.contains(&u)) => {
                    names.insert(e.key.clone());
                }
                _ => {}
            }
        }
        let Some(inner) = &e.body else { continue };
        // The variables of a step that is gone went with it; the other side
        // left that step alone, or the merge would be a conflict.
        if now.is_none() && kind == Kind::List && under == Some("steps") {
            continue;
        }
        let below = now.and_then(|n| n.body.as_ref()).unwrap_or(&empty);
        // An item's own key is no name of a mapping.
        let under = (kind != Kind::List).then_some(e.key.as_str());
        removed(inner, below, child(kind, inner), under, names);
    }
}
