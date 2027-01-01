//! Key-wise 3-way merge for JSON manifests and lockfiles (`package.json`,
//! `package-lock.json`, `npm-shrinkwrap.json`) and for other JSON config
//! files (`tsconfig.json`, `.eslintrc.json`, `composer.json`; see
//! [`merge_config`]).
//!
//! Each version is parsed into an order-preserving tree that keeps every
//! scalar and key exactly as written. The merge only runs when all three
//! versions are laid out the way npm writes them (`JSON.stringify(v, null,
//! indent)`: one member per line, two or four spaces or a tab), with arrays
//! and objects written on a single line kept as they are. This is checked
//! by printing each parsed version back and comparing byte for byte; any
//! difference means [`Structured::Unsupported`], so the output never
//! reformats a file.
//!
//! [`merge_config`] also reads a looser layout: translation files with
//! thousands of keys, where a few lines have another indent or `"key":"v"`.
//! There each member still has its own line, but the blanks on that line are
//! free. They are kept with the member (see `Gaps`) and printed back, so
//! every line neither side touched stays as it was, byte for byte, apart from
//! the comma a last member gains or loses. Blanks merge like a value: a
//! change on one side is taken, and different changes on both are a
//! [`Structured::Conflict`]. An array, or an object written another way, is
//! one value there (see `parse_loose` and `merge_loose`). A value both sides
//! wrote alike but for its blanks is no conflict, and CRLF files merge as LF
//! ones do (see `merge_layouts`).
//!
//! Keys match by their spelling. A key may hold backslash escapes (a jest
//! `transform` pattern like `"^.+\\.(t|j)s$"`).
//!
//! Two keys of one object that decode to the same string are ambiguous, so
//! they make the merge [`Structured::Unsupported`], with two exceptions. Old
//! duplicates: when every copy is in base and both sides kept all of them,
//! unchanged and in the same order, they are printed back as they are and
//! the rest of the file still merges by key (see `old_duplicates_kept`,
//! which checks the three versions and then the merged result).
//! New copies, in [`merge_config`] and its strict layout only: one side added copies of a key base
//! has, and the other side kept every base copy as it was. All copies stay as
//! the first side has them, and a line on stderr names the key (see
//! `new_copies_kept`).
//!
//! Merge rules, value by value: equal on both sides, or changed on one side
//! only, takes that value; objects changed on both sides (or added on both
//! sides) merge key by key; anything else changed on both sides (the same
//! key with different scalars or arrays, or changed on one side and removed
//! on the other) is a [`Structured::Conflict`]. Arrays are atomic in
//! lockfiles ([`merge_lock`]). [`merge_config`] and [`merge`] merge an array
//! changed on both sides as lines; [`merge`] also checks the result element
//! by element (see `items_kept`), so two edits to one element, or an element
//! lost or repeated, stay a conflict. When such refused arrays are the only
//! clashes and git's line merge of the file is clean, the caller puts
//! markers around those arrays alone (see `merge_marking_arrays`); with any
//! other clash the whole file is one conflict.
//!
//! When both sides only added objects to an array, and git's line merge
//! conflicts because they went to the same place, both are kept, ours first,
//! if every object of the list has its own `author_id`, `name` or `url`. An
//! item edited, removed or moved on either side, a list of anything but
//! objects, new items that may be the same one or share an id, or a number
//! anywhere in the document that both sides changed alike and that may count
//! the list keep the conflict: see `keep_both_added` and `same_new_count`.
//! Items told apart by `metadata.name`, as Kubernetes writes them, may also be
//! edited or removed on one side while the other leaves them alone, and a list
//! sorted by that name in all three versions stays sorted: see
//! `merge_by_metadata_name`.
//!
//! Key order follows ours. A key only theirs added goes right after the key
//! that precedes it in theirs (after any keys ours added at the same place, but
//! before one ours added further down: see `keyed::places`).
//! When every version of an object has its keys in sorted (byte) order, as
//! npm keeps `dependencies`, the merged keys are sorted too.
//!
//! The final newline merges the same way as a value: a side that adds or
//! removes it wins, and otherwise the file keeps its ending.
//!
//! In `package.json` ([`merge`]) one kind of value changed on both sides is
//! not a conflict: a dependency (under `dependencies`, `devDependencies`,
//! `peerDependencies` or `optionalDependencies`) or the top-level `version`
//! bumped from base to two different semvers. The higher one is taken, as
//! [`bump::pick_higher`] decides; a dependency may also go from an exact
//! pin to a caret or tilde range on one side
//! ([`bump::pick_higher_npm_range`]; the decision table for every driver is
//! in [`bump`]). See `resolve_bumps`.
//!
//! A dependency removed on one side and bumped on the other is not a
//! conflict either (decision yonk-gs11): the removal wins. Release merges
//! (`Merge tag '3.x'` into 4.x) bring the old line's bumps of a dependency
//! the new line dropped; `yonk bench --why` found the human merge kept the
//! removal in 124 of 124 such keys in express and nest. The rule is narrow:
//! the key must be a string in base, gone from that section on one side,
//! and on the other side raised from base by [`bump::npm_range_raised`]
//! (same operator, or an exact pin against a `^`/`~` range, strictly
//! higher). A downgrade, `workspace:*`, a git URL, a non-string value, or a
//! removing side that moved the key to another dependency section keeps the
//! conflict. [`clashes`] reports such a key as settled, as it does a bump.
//!
//! A string under the top-level `scripts` that both sides changed merges word
//! by word when they changed different words, and commands both sides added at
//! one place of an `&&` chain are all kept, ours first. Anything the rule is
//! not sure of stays a conflict: see `resolve_scripts` and `merge_script`.

use super::bump::{self, Scheme, Side};
use super::Structured;
use crate::line;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Write as _;

/// Deepest nesting parsed; deeper input is left to the line merge.
const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone)]
enum Kind<'a> {
    /// A string, number, `true`, `false` or `null`, as written.
    Scalar(&'a str),
    Array(Vec<Value<'a>>),
    /// Members in source order; each key as written, quotes included.
    Object(Vec<(&'a str, Value<'a>)>),
    /// Text printed as is: an array changed on both sides and merged as
    /// lines, the placeholder of one that can't be (see `merge_array_lines`
    /// and `refuse_array`), or a script merged by words (`resolve_scripts`).
    /// Never in a parsed document.
    Merged(String),
}

#[derive(Debug, Clone)]
struct Value<'a> {
    kind: Kind<'a>,
    /// The source text of an array or object written on one line, printed
    /// as is.
    inline: Option<&'a str>,
    /// The blanks around the member this value belongs to. Only in a loose
    /// layout (see [`parse_loose`]), and then on every value.
    gaps: Option<Gaps<'a>>,
}

/// The spaces and tabs of one member's lines, as written.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Gaps<'a> {
    /// Before the key.
    before: &'a str,
    /// Between the key and the value: the `:` and the blanks around it.
    colon: &'a str,
    /// Between the value (or its comma) and the end of the line.
    tail: &'a str,
    /// Before the closing `}` of an object laid out over several lines.
    close: &'a str,
}

impl PartialEq for Value<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.gaps == other.gaps
            && match (&self.kind, &other.kind) {
                (Kind::Scalar(a), Kind::Scalar(b)) => a == b,
                (Kind::Array(a), Kind::Array(b)) => a == b,
                (Kind::Object(a), Kind::Object(b)) => a == b,
                _ => false,
            }
    }
}

/// A parsed document and how it was laid out.
struct Doc<'a> {
    root: Value<'a>,
    indent: &'a str,
    /// `"\n"` or `""`: what follows the root value.
    trailer: &'a str,
    /// Whether any member key has a backslash escape.
    escaped_keys: bool,
    /// Whether any object has two keys that decode to the same string.
    has_dups: bool,
}

/// Merge three versions of a `package.json`. See the module docs. An array
/// changed on both sides merges as lines when every element of the result is
/// one that base, ours and theirs account for; otherwise it is a conflict.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    merge_with(base, ours, theirs, crate::line::DiffAlgorithm::default())
}

/// [`merge`] with the caller's line diff for arrays changed on both sides.
pub fn merge_with(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: crate::line::DiffAlgorithm,
) -> Structured {
    let Some((b, mut o, mut t)) = parse_all(base, ours, theirs) else {
        return Structured::Unsupported;
    };
    let add_items = !same_new_count(Some(&b.root), &o.root, &t.root);
    resolve_bumps(&b.root, &mut o.root, &mut t.root);
    resolve_scripts(&b, &mut o, &mut t);
    let lines = ArrayLines::package_json(o.indent, diff_algorithm, add_items);
    merge_docs(
        &b,
        &o,
        &t,
        &b.root,
        ours.len() + theirs.len() / 8,
        Some(lines),
    )
}

/// Merge three versions of a JSON config file with no rule of its own
/// (`tsconfig.json`, `.eslintrc.json`, `composer.json`): each key, at any
/// depth, is an entity. Ours' formatting and key order are kept and theirs'
/// new keys are placed as in [`merge`]; the same key changed differently on
/// both sides is a conflict on that key only. Unlike [`merge`], there is no
/// version-bump rule, and an array changed on both sides merges as lines, as
/// git would, on that array's own text: the result must parse back as one
/// array printed the same way, with no duplicate keys, or it is a conflict.
/// Unlike in [`merge`], both sides may edit different lines of one element.
/// Where those lines conflict only because both sides added objects at one
/// place, all of them are kept, ours first, when each object of the list is
/// told apart by its `author_id`, `name` or `url` (see `keep_both_added`).
/// Objects told apart by `metadata.name` may also be edited or removed on one
/// side, and stay sorted by it (see `merge_by_metadata_name`).
/// A duplicate key elsewhere is kept as it is when neither side touched any
/// of its copies, or when one side only added copies and the other side
/// touched none (in the strict layout only); a line on stderr then names the
/// key.
///
/// A file with one member per line but irregular blanks on those lines merges
/// by key too, each line kept as written; an array changed on both sides is a
/// conflict there. Such a file goes to the JSONC merge first, and keeps that
/// answer if it has one.
///
/// Where that is not clean, two differences in layout alone stop being one:
/// files with CRLF line ends merge as if they had LF, and a value that both
/// sides wrote with other blanks is taken as ours has it (see
/// `merge_layouts`).
///
/// Anything this merge cannot read (comments, as `tsconfig.json` allows;
/// trailing commas; blank lines or two members on a line; a
/// duplicate key a side removed, moved or edited, that both sides added
/// copies to, or that base does not have; in the looser layout, any copy a
/// side added) is [`Structured::Unsupported`], so the caller runs the line
/// merge.
pub fn merge_config(base: &str, ours: &str, theirs: &str) -> Structured {
    merge_config_with(base, ours, theirs, crate::line::DiffAlgorithm::default())
}

/// [`merge_config`] with the caller's line diff for arrays changed on both
/// sides.
pub fn merge_config_with(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: crate::line::DiffAlgorithm,
) -> Structured {
    let (Some(b), Some(mut o), Some(t)) = (parse_doc(base), parse_doc(ours), parse_doc(theirs))
    else {
        let answer = merge_loose(base, ours, theirs);
        if matches!(answer, Structured::Clean(_)) {
            return answer;
        }
        return merge_layouts(base, ours, theirs, diff_algorithm).unwrap_or(answer);
    };
    // Ours on one line, as `{}`, has no indent of its own.
    if !ours.trim_end().contains('\n') {
        let other = if theirs.trim_end().contains('\n') {
            &t
        } else {
            &b
        };
        o.indent = other.indent;
    }
    let Some(copies) = config_copies(&b, &o, &t) else {
        return Structured::Unsupported;
    };
    // The caller's own check for split version parts does not read a file
    // with new copies.
    if !copies.added.is_empty() && version_parts_split_in(&b.root, &o.root, &t.root, None) {
        return Structured::Unsupported;
    }
    let lines = ArrayLines {
        indent: o.indent,
        alg: diff_algorithm,
        whole_items: false,
        add_items: !same_new_count(Some(&b.root), &o.root, &t.root),
        refused: None,
    };
    let cap = ours.len() + theirs.len() / 8;
    let merged = merge_docs(&b, &o, &t, copies.like, cap, Some(lines));
    if matches!(merged, Structured::Clean(_)) {
        report_added_copies(&copies.added);
    }
    merged
}

/// The duplicate keys [`merge_config`] may keep in one merge.
struct Copies<'v, 'a> {
    /// The version whose copies the merged result must hold.
    like: &'v Value<'a>,
    /// The dotted path of every copy one side added.
    added: Vec<String>,
}

/// What [`merge_config`] does with the duplicate keys of three versions: keep
/// old ones neither side touched, or else also the copies that one side, the
/// same for the whole document, added. `None` when neither rule holds.
fn config_copies<'v, 'a>(b: &'v Doc<'a>, o: &'v Doc<'a>, t: &'v Doc<'a>) -> Option<Copies<'v, 'a>> {
    let has_dups = b.has_dups || o.has_dups || t.has_dups;
    if !has_dups || old_duplicates_kept(&b.root, &o.root, &t.root) {
        let like = &b.root;
        let added = Vec::new();
        return Some(Copies { like, added });
    }
    [(&o.root, &t.root), (&t.root, &o.root)]
        .into_iter()
        .find_map(|(like, k)| {
            let mut added = Vec::new();
            new_copies_kept(&b.root, like, k, &mut Vec::new(), &mut added)
                .then_some(Copies { like, added })
        })
}

/// Say on stderr, once per key, that the merged file holds it more than once.
/// The path of the file is not known here.
fn report_added_copies(added: &[String]) {
    let mut seen = HashSet::new();
    for key in added.iter().filter(|k| seen.insert(k.as_str())) {
        let key = key.replace(char::is_control, "?");
        // `eprintln!` panics when stderr is closed.
        let _ = writeln!(
            std::io::stderr(),
            "yonk: JSON key `{key}` is there more than once: one side added another copy, \
             and parsers keep only the last"
        );
    }
}

/// [`merge_config`] for three versions of which at least one is outside the
/// strict layout but all are within the loose one (see [`parse_loose`]).
fn merge_loose(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse_loose(base), parse_loose(ours), parse_loose(theirs))
    else {
        return Structured::Unsupported;
    };
    match super::jsonc::merge(base, ours, theirs) {
        Structured::Unsupported => {}
        answer => return answer,
    }
    // A copy a side added is refused in this layout. The caller's own check
    // for split version parts does not read a file with escaped keys.
    if !old_duplicates_kept(&b.root, &o.root, &t.root)
        || version_parts_split_in(&b.root, &o.root, &t.root, None)
    {
        return Structured::Unsupported;
    }
    let cap = ours.len() + theirs.len() / 8;
    let merged = merge_docs(&b, &o, &t, &b.root, cap, None);
    if let Structured::Clean(text) = &merged {
        let sound =
            parse_loose(text).is_some_and(|m| old_duplicates_kept(&b.root, &m.root, &m.root));
        if !sound {
            return Structured::Unsupported;
        }
    }
    merged
}

/// [`merge_config`] for versions outside the strict layout that did not merge
/// as they are: with LF line ends when theirs are all CRLF, else with every
/// value both sides wrote alike laid out as ours has it. `None`, so the caller
/// keeps its answer, when neither applies or the result is not clean.
fn merge_layouts(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: crate::line::DiffAlgorithm,
) -> Option<Structured> {
    let merged = |b: &str, o: &str, t: &str| {
        let answer = match merge_config_with(b, o, t, diff_algorithm) {
            Structured::Unsupported => super::jsonc::merge(b, o, t),
            answer => answer,
        };
        match answer {
            Structured::Clean(text) => Some(text),
            _ => None,
        }
    };
    let roots = parse_any_layout(base, ours, theirs)?;
    // The caller's own check for this reads the strict layout only.
    if version_parts_split_in(&roots[0], &roots[1], &roots[2], None) {
        return None;
    }
    let versions = [base, ours, theirs];
    let text = if versions.iter().any(|v| v.contains('\r')) {
        // A string can't hold a raw line end, so only blanks change.
        let crlf = |v: &&str| {
            let ends = v.matches("\r\n").count();
            v.matches('\n').count() == ends && v.matches('\r').count() == ends
        };
        if !versions.iter().all(crlf) {
            return None;
        }
        let [b, o, t] = versions.map(|v| v.replace("\r\n", "\n"));
        merged(&b, &o, &t)?.replace('\n', "\r\n")
    } else {
        merged(base, ours, &with_layout_of_ours(ours, theirs, &roots)?)?
    };
    Some(Structured::Clean(text))
}

/// The root values of three JSON documents in any layout. `None` when one has
/// a comment, a trailing comma or a duplicate key.
fn parse_any_layout<'a>(base: &'a str, ours: &'a str, theirs: &'a str) -> Option<[Value<'a>; 3]> {
    let parse = |s: &'a str| {
        let mut p = Parser::new(s);
        let root = p.value(0)?;
        p.ws();
        (p.i == p.b.len() && !p.has_dups).then_some(root)
    };
    Some([parse(base)?, parse(ours)?, parse(theirs)?])
}

/// `theirs` with every member that both sides added, or changed, to the same
/// value written as ours has it. `None` when that changes nothing. `roots`
/// are base, ours and theirs (see [`parse_any_layout`]).
fn with_layout_of_ours<'a>(
    ours: &'a str,
    theirs: &'a str,
    [b, o, t]: &[Value<'a>; 3],
) -> Option<String> {
    fn members<'v, 'a>(v: &'v Value<'a>) -> Option<&'v Members<'a>> {
        match &v.kind {
            Kind::Object(m) => Some(m),
            _ => None,
        }
    }
    /// Collects the key of each such member, in ours and in theirs.
    fn walk<'a>(
        b: &Members<'a>,
        o: &Members<'a>,
        t: &Members<'a>,
        out: &mut Vec<(&'a str, &'a str)>,
    ) {
        let index = |m| -> HashMap<&'a str, (&'a str, &Value<'a>)> {
            let m: &Members<'a> = m;
            m.iter().map(|(k, v)| (*k, (*k, v))).collect()
        };
        let (bi, oi) = (index(b), index(o));
        let empty = Vec::new();
        for (key, tv) in t {
            let Some(&(ours_key, ov)) = oi.get(key) else {
                continue;
            };
            let bv = bi.get(key).map(|(_, v)| *v);
            if ov == tv {
                if bv != Some(ov) {
                    out.push((ours_key, *key));
                }
                continue;
            }
            // One side left it alone, or they are not three objects.
            if bv == Some(ov) || bv == Some(tv) {
                continue;
            }
            let bm = bv.map_or(Some(&empty), members);
            if let (Some(bm), Some(om), Some(tm)) = (bm, members(ov), members(tv)) {
                walk(bm, om, tm, out);
            }
        }
    }
    let mut keys = Vec::new();
    walk(members(b)?, members(o)?, members(t)?, &mut keys);

    let mut out = String::with_capacity(theirs.len() + 64);
    let mut done = 0;
    for (ours_key, key) in keys {
        let (from, to) = (member_at(ours, ours_key)?, member_at(theirs, key)?);
        // From the start of the line, if both have one of their own.
        let (from_start, to_start) = match (from.line, to.line) {
            (Some(f), Some(t)) => (f, t),
            _ => (from.key, to.key),
        };
        out.push_str(theirs.get(done..to_start)?);
        out.push_str(ours.get(from_start..from.end)?);
        done = to.end;
    }
    out.push_str(theirs.get(done..)?);
    (out != theirs).then_some(out)
}

/// Where a member is in the text of its document.
struct MemberAt {
    /// The start of the line after the one the text before it ends on.
    line: Option<usize>,
    key: usize,
    /// The end of its value.
    end: usize,
}

/// Where the member with this `key`, a slice of `text`, is.
fn member_at(text: &str, key: &str) -> Option<MemberAt> {
    let start = (key.as_ptr() as usize).checked_sub(text.as_ptr() as usize)?;
    let before = text.get(..start)?.trim_end().len();
    let line = text[before..start].find('\n').map(|i| before + i + 1);
    let mut p = Parser::new(text);
    p.i = start;
    p.string()?;
    p.ws();
    if !p.eat(b':') {
        return None;
    }
    p.value(0)?;
    Some(MemberAt {
        line,
        key: start,
        end: p.i,
    })
}

/// Every key of a `package.json` that both sides changed differently, as
/// [`merge`] sees them, for reports (`yonk bench --why`); [`merge`] itself
/// stops at the first. Each key is a dotted path as in
/// [`Structured::clash_key`] (`version`, `dependencies.typescript`,
/// `(root)`), in ours' order, then keys only theirs has. `settled` is true
/// when the bump rule (`resolve_bumps`) takes the higher version there or the
/// two edits of a script merge (`resolve_scripts`), so [`merge`] does not
/// conflict on it. An array [`merge`] merges as lines is
/// not listed; this is what [`merge`] sees with the default line diff
/// (Myers), not [`merge_with`] another one. `None` when [`merge`] would
/// return [`Structured::Unsupported`] (a layout it does not handle).
pub fn clashes(base: &str, ours: &str, theirs: &str) -> Option<Vec<Clash>> {
    let (b, o, t) = parse_all(base, ours, theirs)?;
    let lines = ArrayLines::package_json(
        o.indent,
        crate::line::DiffAlgorithm::default(),
        !same_new_count(Some(&b.root), &o.root, &t.root),
    );
    let mut raw = Vec::new();
    collect_clashes(
        Some(&b.root),
        Some(&o.root),
        Some(&t.root),
        &mut Vec::new(),
        lines,
        &mut raw,
    );
    let (mut o, mut t) = (o, t);
    resolve_bumps(&b.root, &mut o.root, &mut t.root);
    resolve_scripts(&b, &mut o, &mut t);
    let mut left = Vec::new();
    collect_clashes(
        Some(&b.root),
        Some(&o.root),
        Some(&t.root),
        &mut Vec::new(),
        lines,
        &mut left,
    );
    Some(
        raw.into_iter()
            .map(|key| Clash {
                settled: !left.contains(&key),
                key,
            })
            .collect(),
    )
}

/// One key both sides changed differently (see [`clashes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clash {
    /// The dotted key path.
    pub key: String,
    /// Whether a rule settles it: both sides bumped a version, or changed
    /// different words of one script.
    pub settled: bool,
}

/// [`merge_value`]'s conflict test, walked over every member instead of
/// stopping at the first clash: pushes each clashing key path to `out`.
fn collect_clashes<'a>(
    b: Option<&Value<'a>>,
    o: Option<&Value<'a>>,
    t: Option<&Value<'a>>,
    path: &mut Vec<&'a str>,
    lines: ArrayLines<'_>,
    out: &mut Vec<String>,
) {
    if o == t || t == b || o == b {
        return;
    }
    if let (Some(b), Some(o), Some(t)) = (b, o, t) {
        // `None` for anything but three arrays.
        if merge_array_lines(b, o, t, path.len(), lines).is_some() {
            return;
        }
    }
    let empty = Vec::new();
    let base_members = match b.map(|v| &v.kind) {
        None => Some(&empty),
        Some(Kind::Object(m)) => Some(m),
        Some(_) => None,
    };
    let (Some(bm), Some(Kind::Object(om)), Some(Kind::Object(tm))) =
        (base_members, o.map(|v| &v.kind), t.map(|v| &v.kind))
    else {
        out.push(key_path(path));
        return;
    };
    fn find<'m, 'a>(m: &'m Members<'a>, k: &str) -> Option<&'m Value<'a>> {
        m.iter().find(|(mk, _)| *mk == k).map(|(_, v)| v)
    }
    for (k, ov) in om {
        path.push(k);
        collect_clashes(find(bm, k), Some(ov), find(tm, k), path, lines, out);
        path.pop();
    }
    for (k, tv) in tm {
        if find(om, k).is_none() {
            path.push(k);
            collect_clashes(find(bm, k), None, Some(tv), path, lines, out);
            path.pop();
        }
    }
}

/// A member key path (JSON string tokens) as a dotted key, `(root)` when
/// empty.
fn key_path(path: &[&str]) -> String {
    if path.is_empty() {
        return "(root)".to_owned();
    }
    let mut key = String::new();
    for (i, k) in path.iter().enumerate() {
        if i > 0 {
            key.push('.');
        }
        // A member key is its JSON string token, quotes included.
        match serde_json::from_str::<String>(k) {
            Ok(k) => key.push_str(&k),
            Err(_) => key.push_str(k.trim_matches('"')),
        }
    }
    key
}

/// The `package.json` objects whose members are dependency versions.
pub(super) const DEPENDENCY_SECTIONS: [&str; 4] = [
    "\"dependencies\"",
    "\"devDependencies\"",
    "\"peerDependencies\"",
    "\"optionalDependencies\"",
];

/// Settle every dependency version, and the top-level `version`, that both
/// sides bumped from base to different semvers: the side holding the lower
/// version is set to the higher one, so the key-wise merge then sees the
/// same value on both sides. Only string values present in all three
/// versions are touched, and only where [`bump::pick_higher_npm_range`]
/// (dependencies) or [`bump::pick_higher`] (the version) answers; anything
/// else (a downgrade, `workspace:*`, a git URL, a key inside a single-line
/// object) is left for [`merge_value`] to conflict on. The winning value is
/// copied as written, so the output stays byte-identical to what either
/// side wrote.
///
/// A dependency one side removed and the other raised (see the module
/// docs) is set back to base's value on the side that kept it, so the merge
/// sees a one-sided removal. Any other removal against a change keeps its
/// conflict.
fn resolve_bumps<'a>(b: &Value<'a>, o: &mut Value<'a>, t: &mut Value<'a>) {
    // The package's own version is one exact semver, never a range, so it
    // takes the plain rule: a pin against a range there is malformed and
    // keeps its conflict.
    resolve_bump(b, o, t, &["\"version\""], |b, o, t| {
        bump::pick_higher(b, o, t, Scheme::Semver)
    });
    let mut removals: Vec<(Side, &str, &'a str, &'a str)> = Vec::new();
    for section in DEPENDENCY_SECTIONS {
        let (Some(bm), Some(om), Some(tm)) = (
            members_at(b, section),
            members_at(o, section),
            members_at(t, section),
        ) else {
            continue;
        };
        let scalars = |m: &Members<'a>| -> HashMap<&'a str, &'a str> {
            m.iter()
                .filter_map(|(k, v)| match v.kind {
                    Kind::Scalar(s) => Some((*k, s)),
                    _ => None,
                })
                .collect()
        };
        let (bs, os, ts) = (scalars(bm), scalars(om), scalars(tm));
        // Removed on one side, raised on the other: the removal wins
        // (yonk-gs11). The side that kept it is reset to base's value
        // below, so the key-wise merge sees a one-sided removal.
        for (k, bv) in bm {
            let Kind::Scalar(bv) = bv.kind else {
                continue;
            };
            let has = |m: &Members<'a>| m.iter().any(|(mk, _)| mk == k);
            let (kept, removed_by, kv) = match (has(om), has(tm)) {
                (false, true) => (Side::Theirs, &*o, ts.get(k)),
                (true, false) => (Side::Ours, &*t, os.get(k)),
                _ => continue,
            };
            let raised = match (unquote(bv), kv.and_then(|v| unquote(v))) {
                (Some(bu), Some(ku)) => bump::npm_range_raised(bu, ku),
                _ => false,
            };
            if raised && !moved_section(b, removed_by, section, k) {
                removals.push((kept, section, *k, bv));
            }
        }
        let keys: Vec<&'a str> = om
            .iter()
            .filter_map(|(k, v)| {
                let Kind::Scalar(ov) = v.kind else {
                    return None;
                };
                let (bv, tv) = (bs.get(k)?, ts.get(k)?);
                (ov != *tv && ov != *bv && tv != bv).then_some(*k)
            })
            .collect();
        for key in keys {
            resolve_bump(b, o, t, &[section, key], bump::pick_higher_npm_range);
        }
    }
    for (kept, section, key, base_value) in removals {
        let side = match kept {
            Side::Ours => &mut *o,
            Side::Theirs => &mut *t,
        };
        if let Some(slot) = scalar_slot(side, &[section, key]) {
            *slot = base_value;
        }
    }
}

/// Whether `key` sits in a dependency section of `r` other than `section`
/// where base does not have it: a dependency moved between sections (say
/// to `devDependencies`), not dropped. Single-line sections count too.
fn moved_section(b: &Value<'_>, r: &Value<'_>, section: &str, key: &str) -> bool {
    let has = |v: &Value<'_>, s: &str| -> bool {
        let Kind::Object(root) = &v.kind else {
            return false;
        };
        root.iter().any(|(rk, sv)| {
            *rk == s && matches!(&sv.kind, Kind::Object(m) if m.iter().any(|(k, _)| *k == key))
        })
    };
    DEPENDENCY_SECTIONS
        .iter()
        .any(|&other| other != section && has(r, other) && !has(b, other))
}

/// The members of the multi-line object under the top-level `key`.
fn members_at<'v, 'a>(v: &'v Value<'a>, key: &str) -> Option<&'v Members<'a>> {
    if v.inline.is_some() {
        return None;
    }
    let Kind::Object(members) = &v.kind else {
        return None;
    };
    let section = &members.iter().find(|(k, _)| *k == key)?.1;
    match (&section.kind, section.inline) {
        (Kind::Object(m), None) => Some(m),
        _ => None,
    }
}

/// If the string scalar at `path` was bumped on both sides and `higher`
/// picks one, set the other side to the winner's value.
fn resolve_bump<'a>(
    b: &Value<'a>,
    o: &mut Value<'a>,
    t: &mut Value<'a>,
    path: &[&str],
    higher: fn(&str, &str, &str) -> Option<Side>,
) {
    let (Some(bv), Some(ov), Some(tv)) =
        (scalar_at(b, path), scalar_at(o, path), scalar_at(t, path))
    else {
        return;
    };
    let (Some(bu), Some(ou), Some(tu)) = (unquote(bv), unquote(ov), unquote(tv)) else {
        return;
    };
    let Some(side) = higher(bu, ou, tu) else {
        return;
    };
    let (loser, winner) = match side {
        Side::Ours => (t, ov),
        Side::Theirs => (o, tv),
    };
    if let Some(slot) = scalar_slot(loser, path) {
        *slot = winner;
        bump::record(&dotted(path), ou, tu, side);
    }
}

/// A JSON key path as a dotted name, quotes dropped: `dependencies.express`.
fn dotted(path: &[&str]) -> String {
    let mut key = String::new();
    for (i, k) in path.iter().enumerate() {
        if i > 0 {
            key.push('.');
        }
        key.push_str(k.trim_matches('"'));
    }
    key
}

/// The contents of a JSON string token without escapes.
fn unquote(s: &str) -> Option<&str> {
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .filter(|s| !s.contains('\\'))
}

/// Merge every top-level `scripts` string both sides changed whose edits
/// [`merge_script`] can combine: ours gets the merged text and theirs goes back
/// to base's, so the key-wise merge sees a one-sided change. Every other script
/// is left for [`merge_value`] to conflict on.
fn resolve_scripts<'a>(b: &Doc<'a>, o: &mut Doc<'a>, t: &mut Doc<'a>) {
    const SCRIPTS: &str = "\"scripts\"";
    if b.has_dups || o.has_dups || t.has_dups {
        return;
    }
    let (Some(bm), Some(om), Some(tm)) = (
        members_at(&b.root, SCRIPTS),
        members_at(&o.root, SCRIPTS),
        members_at(&t.root, SCRIPTS),
    ) else {
        return;
    };
    let find = |m: &Members<'a>, key: &str| {
        m.iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| match v.kind {
                Kind::Scalar(s) => Some(s),
                _ => None,
            })
    };
    let mut settled: Vec<(&'a str, &'a str, String)> = Vec::new();
    for (key, ov) in om {
        let Kind::Scalar(ov) = ov.kind else { continue };
        let Some(tv) = find(tm, key).filter(|tv| *tv != ov) else {
            continue;
        };
        let Some(bv) = find(bm, key).filter(|bv| *bv != ov && *bv != tv) else {
            continue;
        };
        let (Some(bu), Some(ou), Some(tu)) = (unquote(bv), unquote(ov), unquote(tv)) else {
            continue;
        };
        if let Some(text) = merge_script(bu, ou, tu) {
            settled.push((key, bv, format!("\"{text}\"")));
        }
    }
    for (key, base, text) in settled {
        let path = [SCRIPTS, key];
        if let (Some(ours), Some(theirs)) = (
            value_slot(&mut o.root, &path),
            scalar_slot(&mut t.root, &path),
        ) {
            *ours = Kind::Merged(text);
            *theirs = base;
        }
    }
}

/// What joins the commands of a script [`merge_script`] reads.
const AND: &str = "&&";

/// A script as its words, and the range of words of each command between `&&`.
struct Script<'a> {
    words: Vec<&'a str>,
    commands: Vec<std::ops::Range<usize>>,
}

impl<'a> Script<'a> {
    /// `None` for an empty script or command, two spaces in a row, or a
    /// character the shell could read as more than a part of a word (quotes,
    /// `|`, `;`, `$`, parentheses, a lone `&`, redirections).
    fn read(text: &'a str) -> Option<Self> {
        let plain = |w: &str| {
            !w.is_empty()
                && w.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-./:@=,+*".contains(&c))
        };
        let words: Vec<&str> = text.split(' ').collect();
        if !words.iter().all(|w| *w == AND || plain(w)) {
            return None;
        }
        let mut commands = Vec::new();
        let mut start = 0;
        for command in words.split(|w| *w == AND) {
            if command.is_empty() {
                return None;
            }
            commands.push(start..start + command.len());
            start += command.len() + 1;
        }
        Some(Script { words, commands })
    }

    fn command(&self, n: usize) -> &[&'a str] {
        &self.words[self.commands[n].clone()]
    }

    fn all(&self) -> Vec<&[&'a str]> {
        (0..self.commands.len()).map(|n| self.command(n)).collect()
    }
}

/// One change a side made to base's words.
struct ScriptEdit<'a> {
    /// The words of base it replaces; empty for an insertion.
    at: std::ops::Range<usize>,
    /// The positions in base it reaches. The other side's edit may not meet
    /// them.
    span: (usize, usize),
    new: Vec<&'a str>,
    /// The command it changes words of, in base and in the side. `None` when
    /// it adds or removes whole commands.
    within: Option<(usize, usize)>,
}

/// The three-way merge of a script both sides changed, words split at spaces.
/// `None`, a conflict, unless the edits are clearly independent:
///
/// - the sides changed different words, with an unchanged word between them.
///   At one same place, only whole `&&` commands or file paths of a list are
///   both kept, ours first;
/// - each changed command is surely one of base's, edited (`surely_paired`);
/// - neither changed an option in front of words the other changed, which may
///   be the option's values;
/// - no command either side touched changes the shell the others run in (`cd`);
/// - no command one side wrote is, but for more arguments, one the other side
///   wrote elsewhere, which would run it twice;
/// - a command both sides edited still runs the same program, and holds no
///   word or option twice in the result.
fn merge_script(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let (b, o, t) = (
        Script::read(base)?,
        Script::read(ours)?,
        Script::read(theirs)?,
    );
    let (oe, te) = (script_edits(&b, &o)?, script_edits(&b, &t)?);
    let same = |x: &ScriptEdit<'_>, y: &ScriptEdit<'_>| x.at == y.at && x.new == y.new;
    let own = |x: &[ScriptEdit<'_>], y: &[ScriptEdit<'_>]| -> Vec<usize> {
        (0..x.len())
            .filter(|&i| !y.iter().any(|e| same(&x[i], e)))
            .collect()
    };
    let (only_o, only_t) = (own(&oe, &te), own(&te, &oe));
    if only_o.iter().any(|&i| sets_shell_state(&b, &o, &oe[i]))
        || only_t.iter().any(|&i| sets_shell_state(&b, &t, &te[i]))
    {
        return None;
    }
    let mut both_edited = false;
    for x in only_o.iter().map(|&i| &oe[i]) {
        for y in only_t.iter().map(|&i| &te[i]) {
            let touch = x.span.0 <= y.span.1 && y.span.0 <= x.span.1;
            if touch && !both_kept(&b, x, y) {
                return None;
            }
            let same_command =
                matches!((x.within, y.within), (Some((bc, _)), Some((tb, _))) if bc == tb);
            if !same_command && write_one_command(&new_commands(&o, x), &new_commands(&t, y)) {
                return None;
            }
            let (Some((bc, oc)), Some((tb, tc))) = (x.within, y.within) else {
                continue;
            };
            if bc != tb {
                continue;
            }
            both_edited = true;
            if reaches_values(&b, bc, x, y) || reaches_values(&b, bc, y, x) {
                return None;
            }
            let program = program_of(b.command(bc))?;
            if program_of(o.command(oc)) != Some(program)
                || program_of(t.command(tc)) != Some(program)
                || (RUNNERS.contains(&program) && !(x.at.is_empty() && y.at.is_empty()))
            {
                return None;
            }
        }
    }

    // Ours first where both insert: the sort is stable.
    let mut edits: Vec<&ScriptEdit<'_>> = oe.iter().collect();
    edits.extend(only_t.iter().map(|&i| &te[i]));
    let merged = apply_edits(&b, edits)?.join(" ");
    let m = Script::read(&merged)?;
    let commands = m.all();
    let distinct = commands.iter().collect::<HashSet<_>>().len() == commands.len();
    let sound = distinct && (!both_edited || commands.iter().all(|c| words_once(c)));
    sound.then_some(merged)
}

/// What turns base into `side`, in order. `None` when that is ambiguous: a
/// command or word repeated or moved, or an edited command that could be another
/// one of base's (see [`surely_paired`]).
fn script_edits<'a>(b: &Script<'a>, side: &Script<'a>) -> Option<Vec<ScriptEdit<'a>>> {
    let mut edits = Vec::new();
    let gaps = align(&b.all(), &side.all())?;
    if !surely_paired(b, side, &gaps) {
        return None;
    }
    for (bg, sg) in gaps {
        // Where base's command before the gap ends and the one after starts.
        let before = bg.start.checked_sub(1).map(|n| b.commands[n].end);
        let after = b.commands.get(bg.end).map(|c| c.start);
        let span = (before.unwrap_or(0), after.unwrap_or(b.words.len()));
        if bg.is_empty() {
            let added = &side.words[side.commands[sg.start].start..side.commands[sg.end - 1].end];
            let (at, new) = match before {
                Some(end) => (end, [&[AND], added].concat()),
                None => (0, [added, &[AND]].concat()),
            };
            edits.push(ScriptEdit {
                at: at..at,
                span,
                new,
                within: None,
            });
        } else if sg.is_empty() {
            // One `&&` goes with the commands.
            let at = match (before, after) {
                (_, Some(next)) => b.commands[bg.start].start..next,
                (Some(end), None) => end..b.words.len(),
                (None, None) => return None,
            };
            edits.push(ScriptEdit {
                at,
                span,
                new: Vec::new(),
                within: None,
            });
        } else {
            // `surely_paired`: one command, edited.
            let (bc, sc) = (bg.start, sg.start);
            let start = b.commands[bc].start;
            for (bw, sw) in align(b.command(bc), side.command(sc))? {
                let at = start + bw.start..start + bw.end;
                edits.push(ScriptEdit {
                    span: (at.start, at.end),
                    at,
                    new: side.command(sc)[sw].to_vec(),
                    within: Some((bc, sc)),
                });
            }
        }
    }
    (apply_edits(b, edits.iter().collect())? == side.words).then_some(edits)
}

/// Whether every command the side put in place of one of base's is surely an
/// edit of that command. The other side's edit of it lands there, so a side that
/// moved and edited commands, or dropped one and added another, must not pass:
///
/// - one command took the place of one, not a run of several;
/// - neither shares a word with any other command the side changed, added or
///   removed. A moved command keeps a word, its program if nothing else.
fn surely_paired(
    b: &Script<'_>,
    side: &Script<'_>,
    gaps: &[(std::ops::Range<usize>, std::ops::Range<usize>)],
) -> bool {
    let words = |n: usize| {
        let (bg, sg) = &gaps[n];
        let of_base = bg.clone().flat_map(|c| b.command(c));
        of_base.chain(sg.clone().flat_map(|c| side.command(c)))
    };
    (0..gaps.len()).all(|n| {
        let (bg, sg) = &gaps[n];
        if bg.is_empty() || sg.is_empty() {
            return true;
        }
        let own: HashSet<_> = words(n).collect();
        let mut others = (0..gaps.len()).filter(|&m| m != n).flat_map(words);
        bg.len() == 1 && sg.len() == 1 && !others.any(|w| own.contains(w))
    })
}

/// The gaps between the items `base` and `side` share, as a range of each.
/// `None` when an item repeats in either or the shared ones changed order.
#[allow(clippy::type_complexity)]
fn align<T: Eq + std::hash::Hash>(
    base: &[T],
    side: &[T],
) -> Option<Vec<(std::ops::Range<usize>, std::ops::Range<usize>)>> {
    let index: HashMap<&T, usize> = side.iter().enumerate().map(|(i, x)| (x, i)).collect();
    if index.len() != side.len() || base.iter().collect::<HashSet<_>>().len() != base.len() {
        return None;
    }
    let shared = base
        .iter()
        .enumerate()
        .filter_map(|(i, x)| Some((i, *index.get(x)?)));
    let mut gaps = Vec::new();
    let (mut bi, mut si) = (0, 0);
    for (i, j) in shared.chain([(base.len(), side.len())]) {
        if j < si {
            return None;
        }
        if i > bi || j > si {
            gaps.push((bi..i, si..j));
        }
        (bi, si) = (i + 1, j + 1);
    }
    Some(gaps)
}

/// Base's words with `edits` made; `None` when two of them overlap.
fn apply_edits<'a>(b: &Script<'a>, mut edits: Vec<&ScriptEdit<'a>>) -> Option<Vec<&'a str>> {
    edits.sort_by_key(|e| (e.at.start, e.at.end));
    let mut words = Vec::with_capacity(b.words.len() + 8);
    let mut done = 0;
    for e in edits {
        words.extend_from_slice(b.words.get(done..e.at.start)?);
        words.extend_from_slice(&e.new);
        done = e.at.end;
    }
    words.extend_from_slice(b.words.get(done..)?);
    Some(words)
}

/// The commands `edit` leaves in `side` that base does not have: the whole ones
/// it adds, or the one it changes words of.
fn new_commands<'e, 'a>(side: &'e Script<'a>, edit: &'e ScriptEdit<'a>) -> Vec<&'e [&'a str]> {
    match edit.within {
        Some((_, sc)) => vec![side.command(sc)],
        None => {
            let commands = edit.new.split(|w| *w == AND);
            commands.filter(|c| !c.is_empty()).collect()
        }
    }
}

/// Whether some command of `x` and some command of `y` may be the same one with
/// other arguments: all words of one are in the other.
fn write_one_command(x: &[&[&str]], y: &[&[&str]]) -> bool {
    let holds = |all: &[&str], some: &[&str]| some.iter().all(|w| all.contains(w));
    x.iter()
        .any(|c| y.iter().any(|d| holds(c, d) || holds(d, c)))
}

/// Whether two edits that meet are insertions at one place that can both stay:
/// whole commands ([`write_one_command`] compares them), or file paths.
fn both_kept(b: &Script<'_>, x: &ScriptEdit<'_>, y: &ScriptEdit<'_>) -> bool {
    if x.at != y.at || !x.at.is_empty() {
        return false;
    }
    match (x.within, y.within) {
        (None, None) => true,
        (Some((command, _)), Some(_)) => {
            let mut new = x.new.iter().chain(&y.new).map(|w| path_extension(w));
            let Some(Some(ext)) = new.next() else {
                return false;
            };
            let listed = b
                .command(command)
                .iter()
                .filter(|w| path_extension(w) == Some(ext));
            // After an option, the first path could be its value.
            let after_option = x.at.start > 0 && b.words[x.at.start - 1].starts_with('-');
            new.all(|e| e == Some(ext)) && listed.count() >= 2 && !after_option
        }
        _ => false,
    }
}

/// The extension of a word that can only be a file's path.
fn path_extension(word: &str) -> Option<&str> {
    if word.starts_with(['-', '@']) || word.contains(['=', ':']) {
        return None;
    }
    let (stem, ext) = word.rsplit('/').next()?.rsplit_once('.')?;
    let letters = ext.bytes().any(|c| c.is_ascii_alphabetic());
    (!stem.is_empty() && letters && ext.bytes().all(|c| c.is_ascii_alphanumeric())).then_some(ext)
}

/// Whether `y` changes words that may be values of an option `x` adds, changes
/// or removes: those from `x` up to the next option of base's command, or up to
/// its end after a `--`.
fn reaches_values(b: &Script<'_>, command: usize, x: &ScriptEdit<'_>, y: &ScriptEdit<'_>) -> bool {
    let touched = || b.words[x.at.clone()].iter().chain(&x.new);
    if y.at.start < x.at.end || !touched().any(|w| w.starts_with('-') && !w.contains('=')) {
        return false;
    }
    let end = b.commands[command].end;
    let next = (x.at.end..end).find(|&i| b.words[i].starts_with('-'));
    touched().any(|w| *w == "--") || y.at.start <= next.unwrap_or(end)
}

/// Programs whose arguments pick what really runs, so two edits merge only when
/// both just add words.
const RUNNERS: [&str; 32] = [
    "npm",
    "npx",
    "pnpm",
    "pnpx",
    "yarn",
    "bun",
    "bunx",
    "node",
    "deno",
    "tsx",
    "ts-node",
    "sh",
    "bash",
    "python",
    "python3",
    "dotenv",
    "dotenvx",
    "env-cmd",
    "cross-env-shell",
    "nodemon",
    "concurrently",
    "npm-run-all",
    "run-s",
    "run-p",
    "turbo",
    "nx",
    "lerna",
    "nyc",
    "c8",
    "time",
    "uv",
    "poetry",
];

/// Whether `word` is a shell assignment, `NAME=value`.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    })
}

/// The program a command runs: its first word after any variables it sets.
fn program_of<'a>(command: &[&'a str]) -> Option<&'a str> {
    let sets_env = |w: &str| is_assignment(w) || matches!(w, "cross-env" | "env");
    command.iter().copied().find(|w| !sets_env(w))
}

/// Whether a command that `e` adds, removes or edits changes the shell for the
/// commands after it, which the other side may have written for the old one.
fn sets_shell_state(b: &Script<'_>, side: &Script<'_>, e: &ScriptEdit<'_>) -> bool {
    const STATE: [&str; 15] = [
        "cd", "pushd", "popd", "export", "set", "unset", "source", ".", "exec", "exit", "alias",
        "eval", "trap", "umask", "return",
    ];
    let sets = |c: &[&str]| program_of(c).map_or(true, |p| STATE.contains(&p));
    match e.within {
        Some((bc, sc)) => sets(b.command(bc)) || sets(side.command(sc)),
        None => [&b.words[e.at.clone()], &e.new]
            .iter()
            .flat_map(|words| words.split(|w| *w == AND))
            .any(|c| !c.is_empty() && sets(c)),
    }
}

/// Whether a command holds no word twice, options and variables counted by name.
///
/// - Long options are one however they are spelled: `--maxWorkers=2` and
///   `--max-workers`, `--noEmit` and `--emit`.
/// - A short option may hold several, or a value: `-sj8` is `-s` and `-j`. Every
///   letter up to the first other character counts, and all numbers (`-5`) are
///   one option.
/// - A short option may not stand beside a long one it could abbreviate.
fn words_once(command: &[&str]) -> bool {
    let mut seen: HashSet<String> = HashSet::new();
    let (mut short, mut long) = (HashSet::new(), HashSet::new());
    for w in command {
        let name = match w.split_once('=') {
            Some((name, _)) if w.starts_with('-') || is_assignment(w) => name,
            _ => w.strip_prefix("./").unwrap_or(w),
        };
        let mut keys: HashSet<String> = HashSet::new();
        if let Some(option) = name.strip_prefix("--") {
            let option = option.replace(['-', '_'], "").to_ascii_lowercase();
            let positive = option.strip_prefix("no").unwrap_or(&option);
            long.extend(option.chars().next());
            long.extend(positive.chars().next());
            keys.insert(format!("--{positive}"));
        } else if let Some(option) = name.strip_prefix('-') {
            let letters = option.chars().take_while(char::is_ascii_alphabetic);
            keys.extend(letters.clone().map(|c| format!("-{c}")));
            short.extend(letters.map(|c| c.to_ascii_lowercase()));
            if keys.is_empty() {
                let number = option.starts_with(|c: char| c.is_ascii_digit());
                keys.insert(if number { "-0" } else { name }.to_owned());
                short.extend(option.chars().next());
            }
        } else {
            keys.insert(name.to_owned());
        }
        if !keys.into_iter().all(|key| seen.insert(key)) {
            return false;
        }
    }
    short.is_disjoint(&long)
}

/// Merge three versions of an npm lockfile (`package-lock.json`,
/// `npm-shrinkwrap.json`): the key-wise merge, except for the project's own
/// version. `package.json`'s dependency bump rule does not apply here.
///
/// The lockfile's top-level `"version"` (and `packages[""].version` in
/// lockfile v2 and v3) is a copy of `package.json`'s version, which npm
/// rewrites on every install. When both sides bumped it to different valid
/// semvers (two release branches), the higher one is taken instead of a
/// conflict, as [`merge`] does for `package.json`'s own version. Any other
/// value changed on both sides is still a [`Structured::Conflict`].
pub fn merge_lock(base: &str, ours: &str, theirs: &str) -> Structured {
    let Some((b, mut o, mut t)) = parse_all(base, ours, theirs) else {
        return Structured::Unsupported;
    };
    for path in [
        &["\"version\""][..],
        &["\"packages\"", "\"\"", "\"version\""],
    ] {
        reconcile_version(&b.root, &mut o.root, &mut t.root, path);
    }
    merge_docs(&b, &o, &t, &b.root, ours.len() + theirs.len() / 8, None)
}

/// How an array changed on both sides merges as lines.
#[derive(Clone, Copy)]
struct ArrayLines<'i> {
    /// The indent unit the array is printed with.
    indent: &'i str,
    alg: crate::line::DiffAlgorithm,
    /// Whether each element must come out whole (see [`items_kept`]).
    whole_items: bool,
    /// Whether objects both sides added at one place are all kept (see
    /// [`keep_both_added`]). Off for the whole document when both sides made
    /// the same change to what may be a count (see [`same_new_count`]).
    add_items: bool,
    /// Where to put the arrays that can't merge as lines, each leaving a
    /// placeholder in the result, instead of conflicting on the first (see
    /// [`merge_marking_arrays`]).
    refused: Option<&'i RefCell<Vec<RefusedArray>>>,
}

/// The three versions of an array that can't merge as lines, printed as they
/// sit in the document.
struct RefusedArray {
    base: String,
    ours: String,
    theirs: String,
}

impl<'i> ArrayLines<'i> {
    /// The rule for `package.json`, shared by [`merge_with`], [`clashes`] and
    /// [`merge_marking_arrays`].
    fn package_json(indent: &'i str, alg: crate::line::DiffAlgorithm, add_items: bool) -> Self {
        ArrayLines {
            indent,
            alg,
            whole_items: true,
            add_items,
            refused: None,
        }
    }
}

/// [`merge_with`] for a `package.json` whose only clashes are arrays both sides
/// changed that can't merge as lines: everything else merged by key, with one
/// conflict around each such array, and the number of conflicts. A conflict
/// holds whole lines, the array's key and closing bracket included, so either
/// side of it leaves valid JSON.
///
/// `None` when no array was refused, when anything else clashes, or when
/// [`merge`] would not vouch for the rest of the file: the caller then marks
/// the whole file. Never a clean merge. Arrays merge with
/// `opts.diff_algorithm`, which must be the one [`merge_with`] ran with, or
/// the two could disagree on which arrays are refused.
pub(super) fn merge_marking_arrays(
    base: &str,
    ours: &str,
    theirs: &str,
    labels: &line::Labels,
    opts: &line::MergeOptions,
) -> Option<(String, usize)> {
    // NUL marks the placeholders. The parser lets one through after a
    // backslash, so check for it here.
    if [base, ours, theirs].iter().any(|s| s.contains('\0'))
        || version_parts_split(base, ours, theirs)
    {
        return None;
    }
    let (b, mut o, mut t) = parse_all(base, ours, theirs)?;
    let add_items = !same_new_count(Some(&b.root), &o.root, &t.root);
    resolve_bumps(&b.root, &mut o.root, &mut t.root);
    resolve_scripts(&b, &mut o, &mut t);
    let refused = RefCell::new(Vec::new());
    let lines = ArrayLines {
        refused: Some(&refused),
        ..ArrayLines::package_json(o.indent, opts.diff_algorithm, add_items)
    };
    let cap = ours.len() + theirs.len() / 8;
    let Structured::Clean(text) = merge_docs(&b, &o, &t, &b.root, cap, Some(lines)) else {
        return None;
    };
    let refused = refused.take();
    let mut out = String::with_capacity(text.len());
    let mut marked = 0;
    for line in text.split_inclusive('\n') {
        let Some((pre, rest)) = line.split_once('\0') else {
            out.push_str(line);
            continue;
        };
        let (index, post) = rest.split_once('\0')?;
        let array = refused.get(index.parse::<usize>().ok()?)?;
        let side = |array: &str| format!("{pre}{array}{post}");
        out.push_str(&super::whole_file_conflict(
            &side(&array.base),
            &side(&array.ours),
            &side(&array.theirs),
            labels,
            opts,
        ));
        marked += 1;
    }
    (marked > 0 && marked == refused.len()).then_some((out, marked))
}

/// Merge three parsed versions; with `lines`, merge arrays changed on both
/// sides as lines (see [`merge`] and [`merge_config`]) instead of
/// conflicting on them. The result must hold the duplicate keys of `like`,
/// each copy as it is there, and no others.
fn merge_docs(
    b: &Doc<'_>,
    o: &Doc<'_>,
    t: &Doc<'_>,
    like: &Value<'_>,
    cap: usize,
    lines: Option<ArrayLines<'_>>,
) -> Structured {
    match merge_value(Some(&b.root), Some(&o.root), Some(&t.root), 0, lines) {
        Ok(Some(root)) => {
            // Keys match by their spelling, so two spellings of one key
            // (`"a"` and `"\u0061"`) from different sides could both land in
            // one object: a new duplicate key, which is not a clean merge.
            // The duplicates of `like` (base, or the side that added copies)
            // must all still be there, in the same order.
            let check = [b, o, t].iter().any(|d| d.escaped_keys || d.has_dups);
            if check && !old_duplicates_kept(like, &root, &root) {
                return Structured::Unsupported;
            }
            let mut out = String::with_capacity(cap);
            write_value(&mut out, &root, 0, o.indent);
            // The final newline merges like a value: the side that changed it
            // wins. It is there or not, so two sides that both changed it agree.
            let trailer = if o.trailer == b.trailer {
                t.trailer
            } else {
                o.trailer
            };
            out.push_str(trailer);
            Structured::Clean(out)
        }
        Ok(None) => Structured::Unsupported,
        Err(Conflict(mut path)) => {
            path.reverse();
            Structured::conflict_on(&key_path(&path))
        }
    }
}

/// If the string scalar at `path` changed on both sides to two different
/// valid semvers, set the lower side to the higher one. Nothing happens when
/// the path is missing on any side, goes through a single-line object, or a
/// value is not a plain semver string.
fn reconcile_version<'a>(b: &Value<'a>, o: &mut Value<'a>, t: &mut Value<'a>, path: &[&str]) {
    let (Some(bv), Some(ov), Some(tv)) =
        (scalar_at(b, path), scalar_at(o, path), scalar_at(t, path))
    else {
        return;
    };
    if ov == tv || ov == bv || tv == bv || bump::policy() == bump::BumpPolicy::Conflict {
        return;
    }
    let (Some(ou), Some(tu)) = (unquote(ov), unquote(tv)) else {
        return;
    };
    let Some(order) = super::go_sum::compare_npm_semver(ou, tu) else {
        return;
    };
    let (loser, winner, side) = match order {
        std::cmp::Ordering::Less => (o, tv, Side::Theirs),
        std::cmp::Ordering::Greater => (t, ov, Side::Ours),
        // Equal precedence but different text (build metadata): conflict.
        std::cmp::Ordering::Equal => return,
    };
    if let Some(slot) = scalar_slot(loser, path) {
        *slot = winner;
        bump::record(&dotted(path), ou, tu, side);
    }
}

/// The scalar at `path` (object keys, quotes included), if every object on
/// the way is laid out over several lines.
fn scalar_at<'a>(v: &Value<'a>, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for key in path {
        if cur.inline.is_some() {
            return None;
        }
        let Kind::Object(members) = &cur.kind else {
            return None;
        };
        cur = &members.iter().find(|(k, _)| k == key)?.1;
    }
    match cur.kind {
        Kind::Scalar(s) => Some(s),
        _ => None,
    }
}

fn scalar_slot<'v, 'a>(v: &'v mut Value<'a>, path: &[&str]) -> Option<&'v mut &'a str> {
    match value_slot(v, path)? {
        Kind::Scalar(s) => Some(s),
        _ => None,
    }
}

/// The value at `path`, if every object on the way is laid out over several
/// lines.
fn value_slot<'v, 'a>(v: &'v mut Value<'a>, path: &[&str]) -> Option<&'v mut Kind<'a>> {
    let mut cur = v;
    for key in path {
        if cur.inline.is_some() {
            return None;
        }
        let Kind::Object(members) = &mut cur.kind else {
            return None;
        };
        cur = &mut members.iter_mut().find(|(k, _)| k == key)?.1;
    }
    Some(&mut cur.kind)
}

/// Parse the three versions of a merge. `None` when one of them is outside
/// what this merge reads, or when a duplicate key is not provably untouched
/// on both sides (see [`old_duplicates_kept`]).
fn parse_all<'a>(
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
) -> Option<(Doc<'a>, Doc<'a>, Doc<'a>)> {
    let (b, o, t) = (parse_doc(base)?, parse_doc(ours)?, parse_doc(theirs)?);
    let has_dups = b.has_dups || o.has_dups || t.has_dups;
    (!has_dups || old_duplicates_kept(&b.root, &o.root, &t.root)).then_some((b, o, t))
}

/// Whether every JSON parser reads `text`: no comments, no trailing commas.
fn is_strict(text: &str) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
}

/// Whether `text` is `git` without a comma after a last member, and that comma
/// is what makes `git` invalid (the owner's decision of December 30, 2026:
/// drop it, also where a side wrote it).
pub(super) fn only_drops_commas(git: &str, text: &str) -> bool {
    /// `text` without the commas right before a closing bracket.
    fn dropped(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let (mut in_string, mut escaped) = (false, false);
        for (i, c) in text.char_indices() {
            if in_string {
                in_string = escaped || c != '"';
                escaped = c == '\\' && !escaped;
            } else if c == '"' {
                in_string = true;
            } else if c == ',' && text[i + 1..].trim_start().starts_with(['}', ']']) {
                continue;
            }
            out.push(c);
        }
        out
    }
    is_strict(text) && !is_strict(git) && dropped(git) == text
}

/// Whether `text`, a clean merge of `sides`, is JSON if they all are, else
/// JSON with comments and trailing commas if they all are.
pub(super) fn reads_like(sides: [&str; 3], text: &str) -> bool {
    if sides.iter().all(|v| is_strict(v)) {
        return is_strict(text);
    }
    super::jsonc::reads(text) || !sides.iter().all(|v| super::jsonc::reads(v))
}

/// Parse `text` and check it prints back byte for byte.
fn parse_doc(text: &str) -> Option<Doc<'_>> {
    let (body, trailer) = match text.strip_suffix('\n') {
        Some(b) => (b, "\n"),
        None => (text, ""),
    };
    let mut p = Parser::new(body);
    let root = p.value(0)?;
    p.ws();
    if p.i != p.b.len() {
        return None;
    }
    let indent = detect_indent(body);
    let mut printed = String::with_capacity(body.len());
    write_value(&mut printed, &root, 0, indent);
    (printed == body).then_some(Doc {
        root,
        indent,
        trailer,
        escaped_keys: p.escaped_keys,
        has_dups: p.has_dups,
    })
}

/// Parse `text`, a JSON object with one member per line but any blanks on
/// those lines, and check it prints back byte for byte. An object in it that
/// is laid out the same way is read member by member; any other value is kept
/// as its source text, a [`Kind::Scalar`]. `None` for anything else: blank
/// lines, comments, trailing commas, CRLF, a blank before a comma, a
/// duplicate key inside a value kept as text.
fn parse_loose(text: &str) -> Option<Doc<'_>> {
    let (body, trailer) = match text.strip_suffix('\n') {
        Some(b) => (b, "\n"),
        None => (text, ""),
    };
    // `Parser` takes some strings and numbers JSON does not allow.
    if !body.starts_with("{\n")
        || body.contains('\r')
        || serde_json::from_str::<serde::de::IgnoredAny>(body).is_err()
    {
        return None;
    }
    let mut p = Parser::new(body);
    let root = p.loose_object(0)?;
    if p.i != p.b.len() {
        return None;
    }
    let mut printed = String::with_capacity(body.len());
    write_value(&mut printed, &root, 0, "");
    (printed == body).then_some(Doc {
        root,
        indent: "",
        trailer,
        escaped_keys: p.escaped_keys,
        has_dups: p.has_dups,
    })
}

/// A member key (a JSON string token, quotes included) as the string it
/// stands for; `None` for an invalid escape or a lone surrogate.
pub(super) fn decode_key(key: &str) -> Option<Cow<'_, str>> {
    if key.contains('\\') {
        serde_json::from_str::<String>(key).ok().map(Cow::Owned)
    } else {
        Some(Cow::Borrowed(key.get(1..key.len().checked_sub(1)?)?))
    }
}

/// Whether two keys of one object decode to the same string; `None` when a
/// key does not decode.
fn duplicate_keys(members: &[(&str, Value<'_>)]) -> Option<bool> {
    repeated_keys(members).map(|keys| !keys.is_empty())
}

/// The decoded keys that `members` holds more than once; `None` when a key
/// does not decode.
fn repeated_keys<'m>(members: &'m [(&str, Value<'_>)]) -> Option<Vec<Cow<'m, str>>> {
    let mut keys = members
        .iter()
        .map(|(k, _)| decode_key(k))
        .collect::<Option<Vec<_>>>()?;
    keys.sort_unstable();
    Some(
        keys.windows(2)
            .filter(|w| w[0] == w[1])
            .map(|w| w[0].clone())
            .collect(),
    )
}

/// Whether any object in `v` has two keys that decode to the same string.
fn has_duplicate_keys(v: &Value<'_>) -> bool {
    match &v.kind {
        Kind::Scalar(_) | Kind::Merged(_) => false,
        Kind::Array(items) => items.iter().any(has_duplicate_keys),
        Kind::Object(members) => {
            duplicate_keys(members).unwrap_or(true)
                || members.iter().any(|(_, v)| has_duplicate_keys(v))
        }
    }
}

/// Whether two values are the same text, layout included (`==` ignores
/// whether an array or object sits on one line), as are the blanks around
/// them.
fn same_text(a: &Value<'_>, b: &Value<'_>) -> bool {
    let print = |v: &Value<'_>| {
        let mut s = String::new();
        write_value(&mut s, v, 0, "  ");
        s
    };
    a.gaps == b.gaps && print(a) == print(b)
}

/// Whether every duplicate key in the three values is an old one that
/// neither `o` nor `t` touched: each copy is in `b`, and both sides hold the
/// same copies with the same text, in the same order, also relative to the
/// other keys they share with `b`. Anything less certain is `false`.
fn old_duplicates_kept(b: &Value<'_>, o: &Value<'_>, t: &Value<'_>) -> bool {
    if ![b, o, t].into_iter().any(has_duplicate_keys) {
        return true;
    }
    if same_text(b, o) && same_text(b, t) {
        return true;
    }
    // Changed somewhere: only multi-line objects are looked into. An array
    // has no keys to match its items by.
    if [b, o, t].iter().any(|v| v.inline.is_some()) {
        return false;
    }
    let (Kind::Object(bm), Kind::Object(om), Kind::Object(tm)) = (&b.kind, &o.kind, &t.kind) else {
        return false;
    };
    let mut dups: HashSet<Cow<'_, str>> = HashSet::new();
    for m in [bm, om, tm] {
        let Some(keys) = repeated_keys(m) else {
            return false;
        };
        dups.extend(keys);
    }
    let is_dup = |k: &str| decode_key(k).is_some_and(|k| dups.contains(&k));
    let by_key = [bm, om, tm]
        .map(|m| -> HashMap<&str, &Value<'_>> { m.iter().map(|(k, v)| (*k, v)).collect() });
    let [bk, ok, tk] = &by_key;
    if !dups.is_empty() {
        for (s, sk) in [(om, ok), (tm, tk)] {
            if !copies_kept((bm, bk), (s, sk), &is_dup) {
                return false;
            }
        }
    }
    // The other keys, each once per version: look inside their values.
    [bm, om, tm]
        .into_iter()
        .flatten()
        .filter(|(k, _)| !is_dup(k))
        .all(|(k, v)| match (bk.get(k), ok.get(k), tk.get(k)) {
            // Once per key: every key all three have is in `b`.
            (Some(bv), Some(ov), Some(tv)) => {
                !std::ptr::eq(*bv, v) || old_duplicates_kept(bv, ov, tv)
            }
            _ => !has_duplicate_keys(v),
        })
}

/// Whether side `s` holds base's copies of the keys that `is_dup` picks: the
/// same ones, with the same text, in the same order, also relative to the
/// other keys the two share. Each version comes with its members by key.
fn copies_kept<'m, 'a>(
    (b, bk): (&'m Members<'a>, &HashMap<&str, &Value<'_>>),
    (s, sk): (&'m Members<'a>, &HashMap<&str, &Value<'_>>),
    is_dup: &dyn Fn(&str) -> bool,
) -> bool {
    let (bc, sc) = (members_where(b, is_dup), members_where(s, is_dup));
    let same = bc.len() == sc.len()
        && bc
            .iter()
            .zip(&sc)
            .all(|((bk, bv), (sk, sv))| bk == sk && same_text(bv, sv));
    // A copy moved past another key.
    let in_order = || {
        b.iter()
            .map(|(k, _)| *k)
            .filter(|k| sk.contains_key(k))
            .eq(s.iter().map(|(k, _)| *k).filter(|k| bk.contains_key(k)))
    };
    same && in_order()
}

/// Whether every duplicate key in the three values is an old one that neither
/// side touched (see [`old_duplicates_kept`]) or one that side `a` only added
/// copies to: base has the key, `a` still holds every base copy, unedited and
/// in place, and side `k` holds exactly base's copies. Every copy must be
/// spelled the same way. Pushes the dotted path of each added copy to `added`;
/// `path` is where the values are. Anything less certain is `false`.
fn new_copies_kept<'a>(
    b: &Value<'a>,
    a: &Value<'a>,
    k: &Value<'a>,
    path: &mut Vec<&'a str>,
    added: &mut Vec<String>,
) -> bool {
    if ![b, a, k].into_iter().any(has_duplicate_keys) {
        return true;
    }
    if same_text(b, a) && same_text(b, k) {
        return true;
    }
    if [b, a, k].iter().any(|v| v.inline.is_some()) {
        return false;
    }
    let (Kind::Object(bm), Kind::Object(am), Kind::Object(km)) = (&b.kind, &a.kind, &k.kind) else {
        return false;
    };
    // The decoded keys repeated in any version, with their one spelling.
    let mut dups: HashMap<Cow<'_, str>, Option<&str>> = HashMap::new();
    for m in [bm, am, km] {
        let Some(keys) = repeated_keys(m) else {
            return false;
        };
        dups.extend(keys.into_iter().map(|key| (key, None)));
    }
    if !dups.is_empty() {
        for (key, _) in [bm, am, km].into_iter().flatten() {
            let Some(spelling) = decode_key(key).and_then(|d| dups.get_mut(&d)) else {
                continue;
            };
            if *spelling.get_or_insert(key) != *key {
                return false;
            }
        }
    }
    let is_dup = |key: &str| decode_key(key).is_some_and(|d| dups.contains_key(&d));
    let by_key = [bm, am, km]
        .map(|m| -> HashMap<&str, &Value<'a>> { m.iter().map(|(k, v)| (*k, v)).collect() });
    let [bk, ak, kk] = &by_key;
    if !dups.is_empty() {
        if !copies_kept((bm, bk), (km, kk), &is_dup) {
            return false;
        }
        // `copy_numbers` passes over a key that `a` removed altogether.
        if bm
            .iter()
            .any(|(key, _)| is_dup(key) && !ak.contains_key(key))
        {
            return false;
        }
        let Some(numbers) = copy_numbers(bm, am) else {
            return false;
        };
        let mut old: HashMap<&str, usize> = HashMap::new();
        for (key, _) in bm {
            *old.entry(key).or_default() += 1;
        }
        let parent = path.last().and_then(|p| decode_key(p));
        for ((key, v), n) in am.iter().zip(numbers) {
            let count = old.get(key).copied().unwrap_or(0);
            if !is_dup(key) || n < count {
                continue;
            }
            // `version_parts_split_in` reads the first copy only, so it would
            // miss a version part changed by a new copy.
            let Some(name) = decode_key(key) else {
                return false;
            };
            let version_part = crate::merge::version_parts::is_part_in(&name, parent.as_deref());
            if count == 0 || version_part || has_duplicate_keys(v) {
                return false;
            }
            path.push(key);
            added.push(key_path(path));
            path.pop();
        }
    }
    // The other keys, each once per version: look inside their values.
    for (key, v) in [bm, am, km].into_iter().flatten() {
        if is_dup(key) {
            continue;
        }
        let kept = match (bk.get(key), ak.get(key), kk.get(key)) {
            // Once per key: every key all three have is in `b`.
            (Some(bv), Some(av), Some(kv)) => {
                !std::ptr::eq(*bv, v) || {
                    path.push(key);
                    let kept = new_copies_kept(bv, av, kv, path, added);
                    path.pop();
                    kept
                }
            }
            _ => !has_duplicate_keys(v),
        };
        if !kept {
            return false;
        }
    }
    true
}

/// Which copy of its key each member of `m` is: the number of the base copy
/// it stands for, or, for a copy base does not have, base's count and up. 0
/// for a key that neither version repeats. `None` when `m` does not hold every
/// base copy of the keys the two share, unedited and in base's order.
///
/// The members are matched as one sequence, not key by key: of base's `s, d`
/// against `d, s, d`, the second `d` is the old one.
fn copy_numbers<'a>(b: &Members<'a>, m: &Members<'a>) -> Option<Vec<usize>> {
    let (bn, mn) = (occurrences(b), occurrences(m));
    if bn.iter().chain(&mn).all(|n| *n == 0) {
        return Some(mn);
    }
    let count = |m: &Members<'a>| {
        let mut counts: HashMap<&'a str, usize> = HashMap::new();
        for (k, _) in m {
            *counts.entry(k).or_default() += 1;
        }
        counts
    };
    let (in_b, in_m) = (count(b), count(m));
    let mut old = b
        .iter()
        .zip(bn)
        .filter(|((k, _), _)| in_m.contains_key(k))
        .peekable();
    let mut new: HashMap<&str, usize> = HashMap::new();
    let mut numbers = Vec::with_capacity(m.len());
    for (k, v) in m {
        let in_base = in_b.get(k).copied().unwrap_or(0);
        let repeated = in_base > 1 || in_m.get(k).is_some_and(|n| *n > 1);
        let same = old.next_if(|((bk, bv), _)| bk == k && (!repeated || same_text(bv, v)));
        numbers.push(match same {
            Some((_, n)) => n,
            None if repeated => {
                let n = new.entry(k).or_default();
                *n += 1;
                in_base + *n - 1
            }
            None => 0,
        });
    }
    old.peek().is_none().then_some(numbers)
}

/// For each member of `m`, how many members before it have the same key.
fn occurrences(m: &Members<'_>) -> Vec<usize> {
    let mut seen: HashMap<&str, usize> = HashMap::with_capacity(m.len());
    m.iter()
        .map(|(k, _)| {
            let n = seen.entry(k).or_default();
            *n += 1;
            *n - 1
        })
        .collect()
}

/// The members of `m` whose key passes `keep`, in order.
fn members_where<'m, 'a>(
    m: &'m Members<'a>,
    keep: &dyn Fn(&str) -> bool,
) -> Vec<&'m (&'a str, Value<'a>)> {
    m.iter().filter(|(k, _)| keep(k)).collect()
}

/// The indent unit: the leading whitespace of the second line.
fn detect_indent(body: &str) -> &str {
    let Some(second) = body.split('\n').nth(1) else {
        return "  ";
    };
    let n = second
        .bytes()
        .take_while(|c| *c == b' ' || *c == b'\t')
        .count();
    if n == 0 {
        "  "
    } else {
        &second[..n]
    }
}

struct Parser<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
    /// Set once a member key with a backslash escape is parsed.
    escaped_keys: bool,
    /// Set once an object with two keys that decode to the same string is
    /// parsed.
    has_dups: bool,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Parser {
            s,
            b: s.as_bytes(),
            i: 0,
            escaped_keys: false,
            has_dups: false,
        }
    }

    fn ws(&mut self) {
        while let Some(c) = self.b.get(self.i) {
            if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                self.i += 1;
            } else {
                break;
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

    fn value(&mut self, depth: usize) -> Option<Value<'a>> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.ws();
        let start = self.i;
        let kind = match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut members: Vec<(&'a str, Value<'a>)> = Vec::new();
                let mut escaped = false;
                self.ws();
                if !self.eat(b'}') {
                    loop {
                        self.ws();
                        let key = self.string()?;
                        if key.contains('\\') {
                            escaped = true;
                        }
                        self.ws();
                        if !self.eat(b':') {
                            return None;
                        }
                        let v = self.value(depth + 1)?;
                        members.push((key, v));
                        self.ws();
                        if self.eat(b'}') {
                            break;
                        }
                        if !self.eat(b',') {
                            return None;
                        }
                    }
                }
                self.flag_keys(&members, escaped)?;
                Kind::Object(members)
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if !self.eat(b']') {
                    loop {
                        items.push(self.value(depth + 1)?);
                        self.ws();
                        if self.eat(b']') {
                            break;
                        }
                        if !self.eat(b',') {
                            return None;
                        }
                    }
                }
                Kind::Array(items)
            }
            b'"' => Kind::Scalar(self.string()?),
            _ => Kind::Scalar(self.literal()?),
        };
        let inline = match kind {
            Kind::Scalar(_) => None,
            _ => {
                let raw = self.s.get(start..self.i)?;
                (!raw.contains('\n')).then_some(raw)
            }
        };
        Some(Value {
            kind,
            inline,
            gaps: None,
        })
    }

    /// Duplicate keys are ambiguous: flag them for the caller to check (see
    /// [`parse_all`]). An escaped key could equal another key spelled
    /// differently, so when there is one, keys compare decoded (an escape
    /// that does not decode is unsupported).
    fn flag_keys(&mut self, members: &[(&'a str, Value<'a>)], escaped: bool) -> Option<()> {
        if escaped {
            self.escaped_keys = true;
            if duplicate_keys(members)? {
                self.has_dups = true;
            }
        } else {
            let mut keys: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
            keys.sort_unstable();
            if keys.windows(2).any(|w| w[0] == w[1]) {
                self.has_dups = true;
            }
        }
        Some(())
    }

    /// The spaces and tabs from here on.
    fn blanks(&mut self) -> Option<&'a str> {
        let start = self.i;
        while matches!(self.b.get(self.i), Some(b' ' | b'\t')) {
            self.i += 1;
        }
        self.s.get(start..self.i)
    }

    /// Whether an object starts here that has its first member on the next
    /// line.
    fn at_loose_object(&self) -> bool {
        self.b.get(self.i..).is_some_and(|b| b.starts_with(b"{\n"))
    }

    /// An object with one member per line (see [`parse_loose`]). Its own
    /// `gaps` hold only `close`; the caller fills in the rest.
    fn loose_object(&mut self, depth: usize) -> Option<Value<'a>> {
        if depth > MAX_DEPTH || !self.eat(b'{') || !self.eat(b'\n') {
            return None;
        }
        let mut members: Vec<(&'a str, Value<'a>)> = Vec::new();
        let mut escaped = false;
        loop {
            let before = self.blanks()?;
            let key = self.string()?;
            escaped |= key.contains('\\');
            let colon = self.i;
            self.blanks()?;
            if !self.eat(b':') {
                return None;
            }
            self.blanks()?;
            let colon = self.s.get(colon..self.i)?;
            let mut v = if self.at_loose_object() {
                self.loose_object(depth + 1)?
            } else {
                self.value_as_text(depth + 1)?
            };
            let more = self.eat(b',');
            let tail = self.blanks()?;
            if !self.eat(b'\n') {
                return None;
            }
            v.gaps = Some(Gaps {
                before,
                colon,
                tail,
                close: v.gaps.unwrap_or_default().close,
            });
            members.push((key, v));
            if !more {
                break;
            }
        }
        let close = self.blanks()?;
        if !self.eat(b'}') {
            return None;
        }
        self.flag_keys(&members, escaped)?;
        Some(Value {
            kind: Kind::Object(members),
            inline: None,
            gaps: Some(Gaps {
                close,
                ..Gaps::default()
            }),
        })
    }

    /// The value that starts here, as its source text. `None` if it starts on
    /// a later line or holds a duplicate key.
    fn value_as_text(&mut self, depth: usize) -> Option<Value<'a>> {
        let start = self.i;
        if self.b.get(start) == Some(&b'\n') {
            return None;
        }
        let v = self.value(depth)?;
        if has_duplicate_keys(&v) {
            return None;
        }
        Some(Value {
            kind: Kind::Scalar(self.s.get(start..self.i)?),
            inline: None,
            gaps: None,
        })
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
        while let Some(c) = self.b.get(self.i) {
            if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.') {
                self.i += 1;
            } else {
                break;
            }
        }
        let tok = self.s.get(start..self.i)?;
        let number = |t: &str| {
            let t = t.strip_prefix('-').unwrap_or(t);
            t.starts_with(|c: char| c.is_ascii_digit())
                && t.bytes()
                    .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-'))
        };
        (matches!(tok, "true" | "false" | "null") || number(tok)).then_some(tok)
    }
}

/// Print `v` the way `JSON.stringify(v, null, indent)` does, keeping
/// single-line arrays and objects as written. A member with [`Gaps`] gets
/// those blanks instead.
fn write_value(out: &mut String, v: &Value<'_>, depth: usize, indent: &str) {
    if let Some(raw) = v.inline {
        out.push_str(raw);
        return;
    }
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth {
            out.push_str(indent);
        }
    };
    match &v.kind {
        Kind::Scalar(s) => out.push_str(s),
        Kind::Merged(s) => out.push_str(s),
        Kind::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                newline(out, depth + 1);
                write_value(out, item, depth + 1, indent);
            }
            newline(out, depth);
            out.push(']');
        }
        Kind::Object(members) => {
            if members.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            if let Some(own) = v.gaps {
                for (n, (k, item)) in members.iter().enumerate() {
                    let gaps = item.gaps.unwrap_or_default();
                    out.push('\n');
                    out.push_str(gaps.before);
                    out.push_str(k);
                    out.push_str(gaps.colon);
                    write_value(out, item, depth + 1, indent);
                    if n + 1 < members.len() {
                        out.push(',');
                    }
                    out.push_str(gaps.tail);
                }
                out.push('\n');
                out.push_str(own.close);
                out.push('}');
                return;
            }
            for (n, (k, item)) in members.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                newline(out, depth + 1);
                out.push_str(k);
                out.push_str(": ");
                write_value(out, item, depth + 1, indent);
            }
            newline(out, depth);
            out.push('}');
        }
    }
}

/// A clash, with its member keys from the clashing value up to the root.
struct Conflict<'a>(Vec<&'a str>);

/// 3-way merge of one value at nesting `depth`; `None` is "absent".
/// `Ok(None)` means the merged value is absent (removed). With `lines`,
/// an array changed on both sides merges as lines.
fn merge_value<'a>(
    b: Option<&Value<'a>>,
    o: Option<&Value<'a>>,
    t: Option<&Value<'a>>,
    depth: usize,
    lines: Option<ArrayLines<'_>>,
) -> Result<Option<Value<'a>>, Conflict<'a>> {
    if o == t || t == b {
        return Ok(o.cloned());
    }
    if o == b {
        return Ok(t.cloned());
    }
    // Both changed, differently: only objects on both sides merge deeper.
    // An object both sides added merges against an empty base.
    let empty = Vec::new();
    let base_members = match b.map(|v| &v.kind) {
        None => &empty,
        Some(Kind::Object(m)) => m,
        Some(Kind::Array(_)) => {
            return match (b, o, t, lines) {
                (Some(b), Some(o), Some(t), Some(lines)) => {
                    merge_array_lines(b, o, t, depth, lines)
                        .or_else(|| refuse_array(b, o, t, depth, lines))
                        .map(Some)
                        .ok_or(Conflict(Vec::new()))
                }
                _ => Err(Conflict(Vec::new())),
            };
        }
        Some(_) => return Err(Conflict(Vec::new())),
    };
    let (Some(o), Some(t)) = (o, t) else {
        return Err(Conflict(Vec::new()));
    };
    let (Kind::Object(om), Kind::Object(tm)) = (&o.kind, &t.kind) else {
        return Err(Conflict(Vec::new()));
    };
    // The blanks around the object merge like a value.
    let gaps = match b.map(|b| b.gaps) {
        _ if o.gaps == t.gaps => o.gaps,
        Some(b) if t.gaps == b => o.gaps,
        Some(b) if o.gaps == b => t.gaps,
        _ => return Err(Conflict(Vec::new())),
    };
    Ok(Some(Value {
        kind: Kind::Object(merge_members(base_members, om, tm, depth + 1, lines)?),
        inline: None,
        gaps,
    }))
}

/// Line merge of an array changed on both sides, each version printed as it
/// sits at `depth`. When the line merge conflicts, [`keep_both_added`]
/// decides. Otherwise `None` (a conflict) unless the clean result parses back
/// as one array that prints the same way and holds no object with two keys
/// that decode to the same string. With `whole_items`, [`items_kept`] must
/// hold too.
fn merge_array_lines<'a>(
    b: &Value<'a>,
    o: &Value<'a>,
    t: &Value<'a>,
    depth: usize,
    lines: ArrayLines<'_>,
) -> Option<Value<'a>> {
    let indent = lines.indent;
    if !matches!(
        (&b.kind, &o.kind, &t.kind),
        (Kind::Array(_), Kind::Array(_), Kind::Array(_))
    ) {
        return None;
    }
    let print = |v: &Value<'_>| {
        let mut s = String::new();
        write_value(&mut s, v, depth, indent);
        s.push('\n');
        s
    };
    let opts = crate::line::MergeOptions {
        diff_algorithm: lines.alg,
        ..crate::line::MergeOptions::default()
    };
    let lm = crate::line::merge_lines_with_options(
        &print(b),
        &print(o),
        &print(t),
        &crate::line::Labels::default(),
        &opts,
    );
    if !lm.is_clean() {
        return keep_both_added(b, o, t, lines);
    }
    let text = lm.text.strip_suffix('\n')?;
    let mut p = Parser {
        s: text,
        b: text.as_bytes(),
        i: 0,
        escaped_keys: false,
        has_dups: false,
    };
    let v = p.value(depth)?;
    if p.i != text.len() || !matches!(v.kind, Kind::Array(_)) || has_duplicate_keys(&v) {
        return None;
    }
    let mut again = String::with_capacity(text.len());
    write_value(&mut again, &v, depth, indent);
    if again != text || (lines.whole_items && !items_kept(b, o, t, &v, indent)) {
        return None;
    }
    Some(Value {
        kind: Kind::Merged(text.to_owned()),
        inline: None,
        gaps: None,
    })
}

/// The keys that can tell the objects of a list apart, tried in this order.
const ITEM_KEYS: [&str; 3] = ["author_id", "name", "url"];

/// Array `b` with the objects both sides added to it: in each place ours'
/// first, then theirs'. `None` (a conflict) unless all of this holds:
///
/// - Every item of the three versions is an object, and one of [`ITEM_KEYS`]
///   is in all of them, a non-empty string no other item of that version has.
/// - Both sides hold every item of `b` with the same text and in the same
///   order, so neither edited, removed or moved one.
/// - No new item of ours can be the same as, or clash with, one of theirs
///   (see [`share_a_new_value`]).
/// - Each version is laid out over several lines, with no duplicate key.
/// - Nothing in the document that both sides changed alike may be a count of
///   the list ([`ArrayLines::add_items`]).
///
/// Where no [`ITEM_KEYS`] key fits, [`merge_by_metadata_name`] decides on the
/// items instead of the first three points.
fn keep_both_added<'a>(
    b: &Value<'a>,
    o: &Value<'a>,
    t: &Value<'a>,
    lines: ArrayLines<'_>,
) -> Option<Value<'a>> {
    if !lines.add_items
        || [b, o, t]
            .iter()
            .any(|v| v.inline.is_some() || has_duplicate_keys(v))
    {
        return None;
    }
    let (Kind::Array(bi), Kind::Array(oi), Kind::Array(ti)) = (&b.kind, &o.kind, &t.kind) else {
        return None;
    };
    let told_apart = ITEM_KEYS
        .iter()
        .any(|key| [bi, oi, ti].iter().all(|items| told_apart_by(items, key)));
    let items = if told_apart {
        add_both(bi, oi, ti)?
    } else {
        merge_by_metadata_name(bi, oi, ti)?
    };
    let merged = Value {
        kind: Kind::Array(items),
        inline: None,
        gaps: None,
    };
    items_kept(b, o, t, &merged, lines.indent).then_some(merged)
}

/// The items of `b` with those only added on each side, ours first in each
/// place. `None` (a conflict) when a side did anything else, or when new items
/// of both sides may clash.
fn add_both<'a>(b: &[Value<'a>], o: &[Value<'a>], t: &[Value<'a>]) -> Option<Vec<Value<'a>>> {
    let (ours, theirs) = (added_items(b, o)?, added_items(b, t)?);
    let base: Vec<_> = b.iter().collect();
    if share_a_new_value(&base, &ours.concat(), &theirs.concat(), true)? {
        return None;
    }
    let mut items = Vec::with_capacity((o.len() + t.len()).saturating_sub(b.len()));
    let mut old = b.iter();
    for (ours, theirs) in ours.into_iter().zip(theirs) {
        items.extend(ours.into_iter().chain(theirs).cloned());
        items.extend(old.next().cloned());
    }
    Some(items)
}

/// What one side did to a base item.
#[derive(Clone, Copy)]
enum OldItem<'v, 'a> {
    Kept,
    Edited(&'v Value<'a>),
    Removed,
}

/// What one side did to a list whose items `metadata.name` tells apart.
struct NamedEdits<'v, 'a> {
    /// One entry per base item.
    old: Vec<OldItem<'v, 'a>>,
    /// The new items: one list for the place before each base item and one
    /// for the end.
    new: Vec<Vec<&'v Value<'a>>>,
}

impl<'v, 'a> NamedEdits<'v, 'a> {
    /// `None` when `side` holds the base items in another order, or changed
    /// what an item is (see [`same_identity`]). `names` are those of `base`.
    fn read(
        base: &[Value<'a>],
        names: &HashMap<Cow<'_, str>, usize>,
        side: &'v [Value<'a>],
    ) -> Option<Self> {
        let mut old = vec![OldItem::Removed; base.len()];
        let mut new = vec![Vec::new(); base.len() + 1];
        // The place after the last base item seen.
        let mut place = 0;
        for item in side {
            let Some(&i) = names.get(&metadata_name(item)?) else {
                new.get_mut(place)?.push(item);
                continue;
            };
            if i < place {
                return None;
            }
            place = i + 1;
            let was = base.get(i)?;
            *old.get_mut(i)? = if same_text(was, item) {
                OldItem::Kept
            } else if same_identity(was, item) {
                OldItem::Edited(item)
            } else {
                return None;
            };
        }
        Some(Self { old, new })
    }

    /// The items this side added or edited.
    fn changed(&self) -> Vec<&'v Value<'a>> {
        let edited = self.old.iter().filter_map(|old| match old {
            OldItem::Edited(item) => Some(*item),
            _ => None,
        });
        self.new.iter().flatten().copied().chain(edited).collect()
    }
}

/// The items of a list whose items `metadata.name` tells apart, the
/// Kubernetes form: each side's additions, edits and removals. New items go
/// after the base item they follow, ours' first; when the names rise in byte
/// order in all three versions, the result is sorted by name instead. `None`
/// (a conflict) unless all of this holds:
///
/// - Every item has a `metadata.name`, a non-empty string no other item of
///   that version has.
/// - No name is new on both sides, whatever the items hold.
/// - No base item is edited or removed on both sides, not even alike.
/// - No side reordered the base items, or changed the `kind`, `apiVersion` or
///   `metadata.namespace` of one.
/// - The new and edited items of the two sides share no new value (see
///   [`share_a_new_value`]).
/// - No new or edited item mentions the name of an item the other side removed.
fn merge_by_metadata_name<'a>(
    b: &[Value<'a>],
    o: &[Value<'a>],
    t: &[Value<'a>],
) -> Option<Vec<Value<'a>>> {
    let names = by_metadata_name(b)?;
    let (our_names, their_names) = (by_metadata_name(o)?, by_metadata_name(t)?);
    if our_names
        .keys()
        .any(|name| their_names.contains_key(name) && !names.contains_key(name))
    {
        return None;
    }
    let ours = NamedEdits::read(b, &names, o)?;
    let theirs = NamedEdits::read(b, &names, t)?;
    let (our_changes, their_changes) = (ours.changed(), theirs.changed());
    let base: Vec<_> = b.iter().collect();
    if share_a_new_value(&base, &our_changes, &their_changes, true)? {
        return None;
    }
    let mut items: Vec<&Value<'a>> = Vec::with_capacity(o.len() + t.len());
    let mut places = ours.new.iter().zip(&theirs.new);
    for ((was, our), their) in b.iter().zip(&ours.old).zip(&theirs.old) {
        let (new_ours, new_theirs) = places.next()?;
        items.extend(new_ours.iter().chain(new_theirs));
        let (done, other_changes) = match (our, their) {
            (done, OldItem::Kept) => (done, &their_changes),
            (OldItem::Kept, done) => (done, &our_changes),
            _ => return None,
        };
        match done {
            OldItem::Kept => items.push(was),
            OldItem::Edited(item) => items.push(item),
            OldItem::Removed => {
                let name = metadata_name(was)?;
                if other_changes.iter().any(|v| mentions(v, &name)) {
                    return None;
                }
            }
        }
    }
    let (new_ours, new_theirs) = places.next()?;
    items.extend(new_ours.iter().chain(new_theirs));
    if [b, o, t].into_iter().all(names_rise) {
        items.sort_by_cached_key(|item| metadata_name(item));
    }
    Some(items.into_iter().cloned().collect())
}

/// Where each `metadata.name` of `items` is. `None` when an item has none or
/// two items share one.
fn by_metadata_name<'v>(items: &'v [Value<'_>]) -> Option<HashMap<Cow<'v, str>, usize>> {
    let mut names = HashMap::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        if names.insert(metadata_name(item)?, i).is_some() {
            return None;
        }
    }
    Some(names)
}

/// Whether each item's `metadata.name` is greater, in byte order, than the one
/// before it.
fn names_rise(items: &[Value<'_>]) -> bool {
    items
        .windows(2)
        .all(|w| matches!(w, [a, b] if metadata_name(a) < metadata_name(b)))
}

/// The member of object `v` whose key decodes to `key`.
fn member<'v, 'a>(v: &'v Value<'a>, key: &str) -> Option<&'v Value<'a>> {
    let Kind::Object(members) = &v.kind else {
        return None;
    };
    members
        .iter()
        .find(|(k, _)| decode_key(k).is_some_and(|k| k == key))
        .map(|(_, v)| v)
}

/// The `metadata.name` of `item`, if it is a non-empty string.
fn metadata_name<'v>(item: &'v Value<'_>) -> Option<Cow<'v, str>> {
    match member(member(item, "metadata")?, "name")?.kind {
        Kind::Scalar(s) if s.starts_with('"') => decode_key(s).filter(|name| !name.is_empty()),
        _ => None,
    }
}

/// Whether two items of one `metadata.name` also agree on the members that
/// say, with the name, which object it is. One that does not decode never
/// agrees.
fn same_identity(a: &Value<'_>, b: &Value<'_>) -> bool {
    let same = |a: Option<&Value<'_>>, b: Option<&Value<'_>>| match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => plain_text(a).is_some_and(|a| plain_text(b) == Some(a)),
        _ => false,
    };
    let namespace = |v| member(member(v, "metadata")?, "namespace");
    same(member(a, "kind"), member(b, "kind"))
        && same(member(a, "apiVersion"), member(b, "apiVersion"))
        && same(namespace(a), namespace(b))
}

/// Whether the string `name` is a value anywhere in `v`. A string that does
/// not decode is taken for it.
fn mentions(v: &Value<'_>, name: &str) -> bool {
    match &v.kind {
        Kind::Scalar(s) => s.starts_with('"') && decode_key(s).map_or(true, |s| s == name),
        Kind::Merged(_) => true,
        Kind::Array(items) => items.iter().any(|v| mentions(v, name)),
        Kind::Object(members) => members.iter().any(|(_, v)| mentions(v, name)),
    }
}

/// Whether every item is an object whose member `key` is a non-empty string
/// that no other item has.
fn told_apart_by(items: &[Value<'_>], key: &str) -> bool {
    let mut seen = HashSet::new();
    items.iter().all(|item| {
        let Kind::Object(members) = &item.kind else {
            return false;
        };
        let id = members
            .iter()
            .find(|(k, _)| decode_key(k).is_some_and(|k| k == key))
            .and_then(|(_, v)| match v.kind {
                Kind::Scalar(s) if s.starts_with('"') => decode_key(s),
                _ => None,
            });
        id.is_some_and(|id| !id.is_empty() && seen.insert(id))
    })
}

/// The items `side` added to `base`, one list for the place before each base
/// item and one for the end. `None` unless `side` still holds every base item
/// unchanged and in order.
fn added_items<'v, 'a>(
    base: &[Value<'a>],
    side: &'v [Value<'a>],
) -> Option<Vec<Vec<&'v Value<'a>>>> {
    let mut places = vec![Vec::new()];
    let mut old = base.iter().peekable();
    for item in side {
        if old.next_if(|b| same_text(b, item)).is_some() {
            places.push(Vec::new());
        } else {
            places.last_mut()?.push(item);
        }
    }
    old.peek().is_none().then_some(places)
}

/// Whether an object of `ours` and one of `theirs`, new on each side, have the
/// same value for some member, also inside nested objects and arrays: two new
/// items with `"id": 7`. A value like a role is meant to repeat, so a member
/// that already has one value twice in `base` doesn't count, but at the `top`
/// an [`ITEM_KEYS`] member always does. `None` when a string does not decode.
fn share_a_new_value(
    base: &[&Value<'_>],
    ours: &[&Value<'_>],
    theirs: &[&Value<'_>],
    top: bool,
) -> Option<bool> {
    let mut fields: HashMap<Cow<'_, str>, [Vec<&Value<'_>>; 3]> = HashMap::new();
    for (version, values) in [base, ours, theirs].into_iter().enumerate() {
        for value in values {
            if let Kind::Object(members) = &value.kind {
                for (k, v) in members {
                    fields.entry(decode_key(k)?).or_default()[version].push(v);
                }
            }
        }
    }
    for (key, [base, ours, theirs]) in &fields {
        if ours.is_empty() || theirs.is_empty() {
            continue;
        }
        let listed = top && ITEM_KEYS.contains(&key.as_ref());
        // Each value as a whole, then what the arrays among them hold.
        let [in_base, in_ours, in_theirs] = [base, ours, theirs].map(|values| {
            let mut out = Vec::new();
            values.iter().for_each(|v| push_items(v, &mut out));
            out
        });
        if same_unrepeated(base, ours, theirs, listed)?
            || same_unrepeated(&in_base, &in_ours, &in_theirs, listed)?
            || share_a_new_value(&in_base, &in_ours, &in_theirs, false)?
        {
            return Some(true);
        }
    }
    Some(false)
}

/// Whether `ours` and `theirs` have a value in common, and `base` has none
/// twice or the values are `listed` ones, which never repeat. `None` when a
/// string does not decode.
fn same_unrepeated(
    base: &[&Value<'_>],
    ours: &[&Value<'_>],
    theirs: &[&Value<'_>],
    listed: bool,
) -> Option<bool> {
    let plain = |values: &[&Value<'_>]| -> Option<Vec<String>> {
        values.iter().map(|v| plain_text(v)).collect()
    };
    let in_ours: HashSet<String> = plain(ours)?.into_iter().collect();
    if !plain(theirs)?.iter().any(|v| in_ours.contains(v)) {
        return Some(false);
    }
    let mut seen = HashSet::new();
    Some(listed || plain(base)?.into_iter().all(|v| seen.insert(v)))
}

/// Push `v`, or in place of an array its items at any depth.
fn push_items<'v, 'a>(v: &'v Value<'a>, out: &mut Vec<&'v Value<'a>>) {
    match &v.kind {
        Kind::Array(items) => items.iter().for_each(|v| push_items(v, out)),
        _ => out.push(v),
    }
}

/// `v` as text that is the same for every layout, escape and number format
/// of one value. `None` when a string does not decode.
fn plain_text(v: &Value<'_>) -> Option<String> {
    let string = |s: &str| decode_key(s).map(|s| format!("{s:?}"));
    Some(match &v.kind {
        Kind::Scalar(s) if s.starts_with('"') => string(s)?,
        Kind::Scalar(s) => s
            .parse::<f64>()
            .map_or_else(|_| (*s).to_owned(), |n| (n + 0.0).to_string()),
        Kind::Merged(_) => return None,
        Kind::Array(items) => {
            let items: Option<Vec<_>> = items.iter().map(plain_text).collect();
            format!("[{}]", items?.join(","))
        }
        Kind::Object(members) => {
            let mut members = members
                .iter()
                .map(|(k, v)| Some(format!("{}:{}", string(k)?, plain_text(v)?)))
                .collect::<Option<Vec<_>>>()?;
            members.sort_unstable();
            format!("{{{}}}", members.join(","))
        }
    })
}

/// Whether both sides made the same change, anywhere in the document, to a
/// value that may count the items of a list: `"total": 2` to `3`, beside the
/// list, above it or in another object, would be wrong for a list that keeps
/// what both added. A value only both sides have counts as changed. This
/// can't tell a count from any other number, so it answers for all of them.
///
/// When both sides only added items to an array, an item both added is the
/// same change. After any other edit on both sides, items are matched by their
/// `metadata.name`; where that does not tell them apart, every number in the
/// array may be one.
fn same_new_count(b: Option<&Value<'_>>, o: &Value<'_>, t: &Value<'_>) -> bool {
    if b == Some(o) || b == Some(t) {
        return false;
    }
    match (&o.kind, &t.kind) {
        (Kind::Scalar(_), Kind::Scalar(_)) => o == t && holds_number(o),
        (Kind::Object(om), Kind::Object(tm)) => {
            let bm = match b.map(|b| &b.kind) {
                Some(Kind::Object(bm)) => bm.as_slice(),
                _ => &[],
            };
            let index = |m| -> HashMap<&str, &Value<'_>> {
                let m: &[(&str, Value<'_>)] = m;
                m.iter().map(|(k, v)| (*k, v)).collect()
            };
            let (bm, tm) = (index(bm), index(tm));
            om.iter().any(|(k, o)| {
                tm.get(k)
                    .is_some_and(|t| same_new_count(bm.get(k).copied(), o, t))
            })
        }
        (Kind::Array(oi), Kind::Array(ti)) => {
            let bi = match b.map(|b| &b.kind) {
                Some(Kind::Array(bi)) => bi.as_slice(),
                _ => &[],
            };
            if let (Some(ours), Some(theirs)) = (added_items(bi, oi), added_items(bi, ti)) {
                return share_a_counting_item(&ours.concat(), &theirs.concat());
            }
            let (Some(bn), Some(on), Some(tn)) = (
                by_metadata_name(bi),
                by_metadata_name(oi),
                by_metadata_name(ti),
            ) else {
                return holds_number(o);
            };
            let new = |names: &HashMap<_, usize>| -> Vec<_> {
                let new = names.iter().filter(|(name, _)| !bn.contains_key(*name));
                new.map(|(_, &i)| i).collect()
            };
            let ours: Vec<_> = new(&on).into_iter().filter_map(|i| oi.get(i)).collect();
            let theirs: Vec<_> = new(&tn).into_iter().filter_map(|i| ti.get(i)).collect();
            on.iter().any(|(name, &i)| {
                let b = bn.get(name).and_then(|&i| bi.get(i));
                let t = tn.get(name).and_then(|&i| ti.get(i));
                matches!((oi.get(i), t), (Some(o), Some(t)) if same_new_count(b, o, t))
            }) || share_a_counting_item(&ours, &theirs)
        }
        _ => false,
    }
}

/// Whether an item of `ours` and one of `theirs` are the same value and hold a
/// number. An item that does not decode is taken for a shared one.
fn share_a_counting_item(ours: &[&Value<'_>], theirs: &[&Value<'_>]) -> bool {
    let ours: HashSet<_> = ours.iter().map(|v| plain_text(v)).collect();
    theirs
        .iter()
        .any(|t| holds_number(t) && (ours.contains(&plain_text(t)) || ours.contains(&None)))
}

/// Whether `v` is or holds a number, or a string with a digit in it (`"3"`,
/// `"3 people"`).
fn holds_number(v: &Value<'_>) -> bool {
    match &v.kind {
        Kind::Scalar(s) => s.contains(|c: char| c.is_ascii_digit()),
        Kind::Merged(s) => s.contains(|c: char| c.is_ascii_digit()),
        Kind::Array(items) => items.iter().any(holds_number),
        Kind::Object(members) => members.iter().any(|(_, v)| holds_number(v)),
    }
}

/// Put an array [`merge_array_lines`] refused in [`ArrayLines::refused`] and
/// return its placeholder, its index between two NULs. `None` (a conflict)
/// when nothing collects them or a side is not an array.
fn refuse_array<'a>(
    b: &Value<'a>,
    o: &Value<'a>,
    t: &Value<'a>,
    depth: usize,
    lines: ArrayLines<'_>,
) -> Option<Value<'a>> {
    let mut refused = lines.refused?.borrow_mut();
    if ![b, o, t].iter().all(|v| matches!(v.kind, Kind::Array(_))) {
        return None;
    }
    let print = |v: &Value<'_>| {
        let mut s = String::new();
        write_value(&mut s, v, depth, lines.indent);
        s
    };
    let index = refused.len();
    refused.push(RefusedArray {
        base: print(b),
        ours: print(o),
        theirs: print(t),
    });
    Some(Value {
        kind: Kind::Merged(format!("\0{index}\0")),
        inline: None,
        gaps: None,
    })
}

/// Whether array `m`, a merge of `o` and `t` over `b`, holds each element
/// exactly as often as a 3-way merge of its number of copies says. Elements
/// are compared by their printed text, layout included. A mix of two edits
/// to one element, an element both sides added or moved to different places
/// (kept twice), and copies both sides changed the number of differently all
/// fail.
fn items_kept(b: &Value<'_>, o: &Value<'_>, t: &Value<'_>, m: &Value<'_>, indent: &str) -> bool {
    let mut copies: HashMap<String, [usize; 4]> = HashMap::new();
    for (version, v) in [b, o, t, m].into_iter().enumerate() {
        let Kind::Array(items) = &v.kind else {
            return false;
        };
        for item in items {
            let mut text = String::new();
            write_value(&mut text, item, 0, indent);
            copies.entry(text).or_default()[version] += 1;
        }
    }
    copies.values().all(|&[b, o, t, m]| {
        if o == t || t == b {
            m == o
        } else {
            o == b && m == t
        }
    })
}

type Members<'a> = Vec<(&'a str, Value<'a>)>;

fn merge_members<'a>(
    b: &Members<'a>,
    o: &Members<'a>,
    t: &Members<'a>,
    depth: usize,
    lines: Option<ArrayLines<'_>>,
) -> Result<Members<'a>, Conflict<'a>> {
    // Members match by key and, of a duplicate key, by copy. Duplicates only
    // get here when `old_duplicates_kept` or `new_copies_kept` allows them, so
    // `copy_numbers` answers; a new copy has a number the other side lacks.
    type Index<'a> = HashMap<(&'a str, usize), usize>;
    let index = |m: &Members<'a>, copy: &[usize]| -> Index<'a> {
        let keys = m.iter().zip(copy).enumerate();
        keys.map(|(i, ((k, _), n))| ((*k, *n), i)).collect()
    };
    let zeros = |m: &Members<'a>| vec![0; m.len()];
    let (mut on, mut tn) = (zeros(o), zeros(t));
    let (mut bi, mut oi, mut ti) = (index(b, &zeros(b)), index(o, &on), index(t, &tn));
    if bi.len() < b.len() || oi.len() < o.len() || ti.len() < t.len() {
        on = copy_numbers(b, o).unwrap_or_else(|| occurrences(o));
        tn = copy_numbers(b, t).unwrap_or_else(|| occurrences(t));
        (bi, oi, ti) = (index(b, &occurrences(b)), index(o, &on), index(t, &tn));
    }
    let get = |m: &Members<'a>, idx: &Index<'a>, id: &(&'a str, usize)| -> Option<Value<'a>> {
        idx.get(id).map(|&i| m[i].1.clone())
    };

    // Each merged member under its key and copy number.
    let mut out: Vec<((&'a str, usize), Value<'a>)> = Vec::with_capacity(o.len().max(t.len()));
    for ((k, ov), n) in o.iter().zip(&on) {
        let id = (*k, *n);
        let (bv, tv) = (get(b, &bi, &id), get(t, &ti, &id));
        let merged =
            merge_value(bv.as_ref(), Some(ov), tv.as_ref(), depth, lines).map_err(|mut c| {
                c.0.push(k);
                c
            })?;
        if let Some(v) = merged {
            out.push((id, v));
        }
    }
    let sorted = |m: &Members<'_>| m.windows(2).all(|w| w[0].0 < w[1].0);
    let keep_sorted = sorted(o) && sorted(t) && sorted(b);

    // Members only theirs has: added by theirs, or removed by ours.
    let mut prev: Option<(&'a str, usize)> = None;
    // The places of ours' and theirs' members, when first asked for.
    let mut all_places: Option<[Vec<super::keyed::Place>; 2]> = None;
    for (i, ((k, tv), &n)) in t.iter().zip(&tn).enumerate() {
        let id = (*k, n);
        if oi.contains_key(&id) {
            prev = Some(id);
            continue;
        }
        let bv = get(b, &bi, &id);
        let merged = merge_value(bv.as_ref(), None, Some(tv), depth, lines).map_err(|mut c| {
            c.0.push(k);
            c
        })?;
        let Some(v) = merged else {
            continue;
        };
        if keep_sorted {
            out.push((id, v));
        } else {
            // After the member before it in theirs, then past members only
            // ours added there, up to one that ours added further down.
            let anchor = prev.and_then(|p| out.iter().position(|(id, _)| *id == p));
            let mut at = anchor.map_or(0, |i| i + 1);
            while at < out.len() && !ti.contains_key(&out[at].0) && !bi.contains_key(&out[at].0) {
                let [op, tp] = all_places.get_or_insert_with(|| {
                    let base_at = |m: &Members<'a>, copy: &[usize]| {
                        let ids = m.iter().zip(copy);
                        super::keyed::places(
                            ids.map(|((k, _), n)| bi.get(&(*k, *n)).copied()),
                            b.len(),
                        )
                    };
                    [base_at(o, &on), base_at(t, &tn)]
                });
                if oi.get(&out[at].0).is_some_and(|&j| tp[i].before(op[j])) {
                    break;
                }
                at += 1;
            }
            out.insert(at, (id, v));
        }
        prev = Some(id);
    }
    if keep_sorted {
        out.sort_by_key(|(id, _)| *id);
    }
    Ok(out.into_iter().map(|((k, _), v)| (k, v)).collect())
}

/// Whether, in one object, ours changed one part of a version and theirs
/// another: a merge by key would make a version that neither side wrote.
pub(super) fn version_parts_split(base: &str, ours: &str, theirs: &str) -> bool {
    let Some((b, o, t)) = parse_all(base, ours, theirs) else {
        // Comments, CRLF or other blanks.
        return super::jsonc::version_parts_split(base, ours, theirs);
    };
    version_parts_split_in(&b.root, &o.root, &t.root, None)
}

/// [`version_parts_split`] for the objects `b`, `o` and `t` under the key
/// `parent`.
fn version_parts_split_in(
    b: &Value<'_>,
    o: &Value<'_>,
    t: &Value<'_>,
    parent: Option<&str>,
) -> bool {
    let (Kind::Object(b), Kind::Object(o), Kind::Object(t)) = (&b.kind, &o.kind, &t.kind) else {
        return false;
    };
    let mut left = false;
    let mut right = false;
    for (key, b) in b {
        let Some(name) = unquote(key) else { continue };
        if !matches!(b.kind, Kind::Object(_))
            && !crate::merge::version_parts::is_part_in(name, parent)
        {
            continue;
        }
        let (Some((_, o)), Some((_, t))) = (
            o.iter().find(|(k, _)| k == key),
            t.iter().find(|(k, _)| k == key),
        ) else {
            continue;
        };
        match (&b.kind, &o.kind, &t.kind) {
            (Kind::Object(_), _, _) if version_parts_split_in(b, o, t, Some(name)) => return true,
            (Kind::Scalar(b), Kind::Scalar(o), Kind::Scalar(t)) => {
                left |= o != b && t == b;
                right |= t != b && o == b;
            }
            _ => {}
        }
    }
    left && right
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_requires_shared_scalar_keys_in_one_object() {
        let b = r#"{"version":{"minor":1,"patch":2},"appVersion":{"patch":2}}"#;
        let o = b.replace('1', "3");
        for t in [
            "{",
            r#"{"version":{"minor":4,"patch":2}}"#,
            r#"{"version":{"minor":1,"patch":[4]}}"#,
            r#"{"version":{"minor":1,"major":4}}"#,
            r#"{"version":{"minor":1,"patch":2},"appVersion":{"patch":4}}"#,
        ] {
            assert!(!version_parts_split(b, &o, t), "{t}");
        }
    }

    #[test]
    fn one_sided_version_parts() {
        let b =
            "{\n  \"version\": {\n    \"minor\": 1,\n    \"patch\": 2\n  },\n  \"other\": 3\n}\n";
        let o = b.replace('1', "4").replace('2', "5");
        let t = b.replace('3', "6");
        assert!(matches!(
            crate::structured::merge(crate::structured::Format::Json, b, &o, &t),
            Structured::Clean(_)
        ));
    }

    fn clean(base: &str, ours: &str, theirs: &str) -> String {
        match merge(base, ours, theirs) {
            Structured::Clean(s) => s,
            other => panic!("expected clean, got {other:?}"),
        }
    }

    fn config(base: &str, ours: &str, theirs: &str) -> String {
        match merge_config(base, ours, theirs) {
            Structured::Clean(s) => s,
            other => panic!("expected clean, got {other:?}"),
        }
    }

    #[test]
    fn config_arrays_merge_as_lines() {
        let base = "{\n  \"files\": [\n    \"a\",\n    \"b\",\n    \"c\"\n  ]\n}\n";
        let ours = "{\n  \"files\": [\n    \"a0\",\n    \"b\",\n    \"c\"\n  ]\n}\n";
        let theirs = "{\n  \"files\": [\n    \"a\",\n    \"b\",\n    \"c0\"\n  ]\n}\n";
        assert_eq!(
            config(base, ours, theirs),
            "{\n  \"files\": [\n    \"a0\",\n    \"b\",\n    \"c0\"\n  ]\n}\n"
        );
        // `package.json` merges separate elements the same way.
        assert_eq!(clean(base, ours, theirs), config(base, ours, theirs));
        // Nested arrays print at their own depth.
        let nest = |x: &str, y: &str| {
            format!("{{\n  \"o\": {{\n    \"f\": [\n      \"{x}\",\n      \"b\",\n      \"{y}\"\n    ]\n  }}\n}}\n")
        };
        assert_eq!(
            config(&nest("a", "c"), &nest("a0", "c"), &nest("a", "c0")),
            nest("a0", "c0")
        );
        // Both appended: the line merge conflicts, so does the key.
        let ours = "{\n  \"files\": [\n    \"a\",\n    \"b\",\n    \"c\",\n    \"d\"\n  ]\n}\n";
        let theirs = "{\n  \"files\": [\n    \"a\",\n    \"b\",\n    \"c\",\n    \"e\"\n  ]\n}\n";
        assert_eq!(
            merge_config(base, ours, theirs),
            Structured::conflict_on("files")
        );
        // Single-line arrays changed on both sides: one line, a conflict.
        let one = |v: &str| format!("{{\n  \"lib\": [{v}]\n}}\n");
        assert!(merge_config(&one("\"a\""), &one("\"b\""), &one("\"c\"")).is_conflict());
        // An array that turned into an object on one side: a conflict.
        let obj = "{\n  \"files\": {\n    \"a\": 1\n  }\n}\n";
        assert!(merge_config(base, ours, obj).is_conflict());
    }

    #[test]
    fn config_array_line_merge_refuses_duplicate_keys() {
        // Each side adds `"b"` to the same object in an array, at different
        // lines: the line merge is clean but the object has `"b"` twice.
        let arr = |members: &str| format!("{{\n  \"o\": [\n    {{\n{members}    }}\n  ]\n}}\n");
        let base = arr("      \"a\": 1,\n      \"m\": 1,\n      \"z\": 1\n");
        let ours = arr("      \"b\": 1,\n      \"a\": 1,\n      \"m\": 1,\n      \"z\": 1\n");
        let theirs = arr("      \"a\": 1,\n      \"m\": 1,\n      \"z\": 2,\n      \"b\": 2\n");
        assert!(merge_config(&base, &ours, &theirs).is_conflict());
    }

    #[test]
    fn config_keeps_ours_layout_and_adds_theirs_keys() {
        // Four-space indent, single-line arrays and objects kept as written.
        let base = "{\n    \"compilerOptions\": {\n        \"strict\": true,\n        \"paths\": {\"@/*\": [\"src/*\"]}\n    }\n}";
        let ours = base.replace(
            "\"strict\": true,",
            "\"strict\": true,\n        \"outDir\": \"dist\",",
        );
        let theirs = base.replace(
            "\"strict\": true,",
            "\"strict\": true,\n        \"noEmit\": true,",
        );
        assert_eq!(
            config(base, &ours, &theirs),
            base.replace(
                "\"strict\": true,",
                "\"strict\": true,\n        \"outDir\": \"dist\",\n        \"noEmit\": true,"
            )
        );
        // Not laid out as JSON.stringify would: left to the line merge.
        let odd = "{ \"a\": 1,\n  \"b\": 2 }\n";
        assert_eq!(merge_config(odd, odd, odd), Structured::Unsupported);
    }

    #[test]
    fn clashes_lists_every_key_and_marks_settled_bumps() {
        let pkg = |version: &str, a: &str, b: &str, main: &str| {
            format!(
                "{{\n  \"version\": \"{version}\",\n  \"main\": \"{main}\",\n  \"dependencies\": {{\n    \"a\": \"{a}\",\n    \"b\": \"{b}\"\n  }}\n}}\n"
            )
        };
        let c = |key: &str, settled| Clash {
            key: key.into(),
            settled,
        };
        let base = pkg("1.0.0", "^1.0.0", "^1.0.0", "i.js");
        // (ours, theirs, expected clashes)
        let cases = [
            // Nothing changed on both sides.
            (
                pkg("1.0.0", "^1.1.0", "^1.0.0", "i.js"),
                pkg("1.0.0", "^1.0.0", "^1.0.0", "x.js"),
                vec![],
            ),
            // Own version bumped on both sides: settled.
            (
                pkg("1.1.0", "^1.0.0", "^1.0.0", "i.js"),
                pkg("2.0.0", "^1.0.0", "^1.0.0", "i.js"),
                vec![c("version", true)],
            ),
            // Every clash listed, not just the first; a downgrade is not settled.
            (
                pkg("1.1.0", "^1.2.0", "^0.9.0", "a.js"),
                pkg("1.2.0", "^1.3.0", "^1.1.0", "b.js"),
                vec![
                    c("version", true),
                    c("main", false),
                    c("dependencies.a", true),
                    c("dependencies.b", false),
                ],
            ),
        ];
        for (ours, theirs, want) in cases {
            assert_eq!(
                clashes(&base, &ours, &theirs),
                Some(want),
                "{ours} / {theirs}"
            );
        }
        // A key both sides added differently, and one ours removed while
        // theirs changed it.
        let base = "{\n  \"a\": 1,\n  \"b\": 1\n}\n";
        let ours = "{\n  \"a\": 2,\n  \"c\": 1\n}\n";
        let theirs = "{\n  \"a\": 3,\n  \"b\": 2,\n  \"c\": 2\n}\n";
        assert_eq!(
            clashes(base, ours, theirs),
            Some(vec![c("a", false), c("c", false), c("b", false)])
        );
        // The first key agrees with merge's clash key.
        assert_eq!(merge(base, ours, theirs).clash_key(), Some("a"));
        // An array that merges as lines is not listed; one that doesn't is.
        let files = |a: &str, b: &str, c: &str| {
            format!("{{\n  \"files\": [\n    \"{a}\",\n    \"{b}\",\n    \"{c}\"\n  ]\n}}\n")
        };
        let (fb, fo) = (files("a", "b", "c"), files("a0", "b", "c"));
        assert_eq!(clashes(&fb, &fo, &files("a", "b", "c0")), Some(vec![]));
        assert_eq!(
            clashes(&fb, &fo, &files("a1", "b", "c")),
            Some(vec![c("files", false)])
        );
        // A layout merge does not handle: None, as merge is Unsupported.
        let odd = "{\n  \"a\" : 2\n}\n";
        assert_eq!(clashes(base, odd, theirs), None);
        assert_eq!(merge(base, odd, theirs), Structured::Unsupported);
    }

    #[test]
    fn round_trips_npm_layout() {
        for doc in [
            "{\n  \"a\": 1,\n  \"b\": [\n    \"x\",\n    {}\n  ],\n  \"c\": {\n    \"d\": null\n  }\n}\n",
            "{\n    \"a\": \"\\\"q\\\"\",\n    \"files\": [\"a\", \"b\"]\n}",
            "{\n\t\"a\": -1.5e3\n}\n",
            "[]\n",
            "{}",
        ] {
            assert!(parse_doc(doc).is_some(), "{doc}");
        }
    }

    #[test]
    fn unsupported_inputs() {
        let ok = "{\n  \"a\": 1\n}\n";
        for bad in [
            "{\n  \"a\": 1,\n}\n",                   // trailing comma
            "{\n  \"a\" : 1\n}\n",                   // not npm layout
            "{\n  \"a\": 1\n}\n\n",                  // extra blank line
            "{\n  \"a\": 1,\n  \"a\": 2\n}\n",       // duplicate key
            "{\n  \"a\": 1,\n  \"\\u0061\": 2\n}\n", // duplicate key, escaped
            "{\n  \"\\q\": 1\n}\n",                  // invalid escape in a key
            "{\n  \"\\ud800\": 1\n}\n",              // lone surrogate in a key
            "{\n  \"a\": tru\n}\n",                  // bad literal
            "{\n  \"a\": 1\n}\n// comment\n",        // trailing junk
            "{\r\n  \"a\": 1\r\n}\r\n",              // CRLF
        ] {
            assert_eq!(merge(ok, bad, ok), Structured::Unsupported, "{bad}");
            assert_eq!(merge(bad, ok, ok), Structured::Unsupported, "{bad}");
        }
        let deep = format!("{}{}\n", "[".repeat(500), "]".repeat(500));
        assert_eq!(merge(ok, &deep, ok), Structured::Unsupported);
    }

    #[test]
    fn escaped_keys_merge_key_wise() {
        // Every key spelled the same on all sides: merged by keys, escapes
        // kept as written.
        let doc = |a: &str, b: &str| {
            format!("{{\n  \"\\u0061\": {a},\n  \"x\\\"y\": {{\n    \"\\\\\": {b}\n  }}\n}}\n")
        };
        assert_eq!(
            clean(&doc("1", "1"), &doc("2", "1"), &doc("1", "3")),
            doc("2", "3")
        );
        assert_eq!(
            merge(&doc("1", "1"), &doc("2", "1"), &doc("3", "1")),
            Structured::conflict_on("a")
        );
    }

    #[test]
    fn two_spellings_of_one_key_never_merge_clean() {
        let base = "{\n  \"b\": 1\n}\n";
        let ours = "{\n  \"b\": 1,\n  \"\\u0061\": 1\n}\n";
        let theirs = "{\n  \"b\": 1,\n  \"a\": 2\n}\n";
        assert_eq!(merge(base, ours, theirs), Structured::Unsupported);
        assert_eq!(merge(base, theirs, ours), Structured::Unsupported);
        // Nested too.
        let nest = |inner: &str| format!("{{\n  \"o\": {{\n    \"b\": 1{inner}\n  }}\n}}\n");
        assert_eq!(
            merge(
                &nest(""),
                &nest(",\n    \"\\u0061\": 1"),
                &nest(",\n    \"a\": 1")
            ),
            Structured::Unsupported
        );
        // A respelled key is a removal plus an addition: with no other
        // copy of the key, that merges clean.
        let respelled = "{\n  \"b\": 2,\n  \"a\": 1\n}\n";
        let one = "{\n  \"b\": 1,\n  \"a\": 1\n}\n";
        assert_eq!(
            clean(ours, respelled, one),
            "{\n  \"b\": 2,\n  \"a\": 1\n}\n"
        );
    }

    #[test]
    fn nestjs_jest_transform_key_merges_by_keys() {
        // `nest new` writes this jest `transform` key; it is the same on
        // all sides, so the file merges by keys instead of by lines.
        let doc = |version: &str, extra_dep: &str| {
            format!(
                r#"{{
  "name": "api",
  "version": "{version}",
  "scripts": {{
    "build": "nest build",
    "test": "jest"
  }},
  "dependencies": {{
    "@nestjs/common": "^10.0.0",
    "@nestjs/core": "^10.0.0"{extra_dep}
  }},
  "jest": {{
    "moduleFileExtensions": [
      "js",
      "json",
      "ts"
    ],
    "rootDir": "src",
    "testRegex": ".*\\.spec\\.ts$",
    "transform": {{
      "^.+\\.(t|j)s$": "ts-jest"
    }},
    "testEnvironment": "node"
  }}
}}
"#
            )
        };
        let base = doc("0.0.1", "");
        let ours = doc("0.0.2", "");
        let theirs = doc("0.0.1", ",\n    \"rxjs\": \"^7.8.1\"");
        assert!(parse_doc(&base).is_some_and(|d| d.escaped_keys));
        assert_eq!(
            clean(&base, &ours, &theirs),
            doc("0.0.2", ",\n    \"rxjs\": \"^7.8.1\"")
        );
    }

    #[test]
    fn same_key_different_values_conflicts() {
        let base = "{\n  \"name\": \"1.0.0\",\n  \"deps\": {\n    \"a\": \"1\"\n  }\n}\n";
        let cases = [
            // scalar changed both ways
            (
                "{\n  \"name\": \"1.1.0\",\n  \"deps\": {\n    \"a\": \"1\"\n  }\n}\n",
                "{\n  \"name\": \"2.0.0\",\n  \"deps\": {\n    \"a\": \"1\"\n  }\n}\n",
            ),
            // nested key changed both ways
            (
                "{\n  \"name\": \"1.0.0\",\n  \"deps\": {\n    \"a\": \"2\"\n  }\n}\n",
                "{\n  \"name\": \"1.0.0\",\n  \"deps\": {\n    \"a\": \"3\"\n  }\n}\n",
            ),
            // same new key added with different values
            (
                "{\n  \"name\": \"1.0.0\",\n  \"deps\": {\n    \"a\": \"1\",\n    \"b\": \"1\"\n  }\n}\n",
                "{\n  \"name\": \"1.0.0\",\n  \"deps\": {\n    \"a\": \"1\",\n    \"b\": \"2\"\n  }\n}\n",
            ),
            // changed on one side, removed on the other
            (
                "{\n  \"name\": \"1.0.0\",\n  \"deps\": {\n    \"a\": \"2\"\n  }\n}\n",
                "{\n  \"name\": \"1.0.0\",\n  \"deps\": {}\n}\n",
            ),
            // object on one side, scalar on the other
            (
                "{\n  \"name\": \"1.0.0\",\n  \"deps\": {\n    \"a\": \"1\",\n    \"x\": 1\n  }\n}\n",
                "{\n  \"name\": \"1.0.0\",\n  \"deps\": \"none\"\n}\n",
            ),
        ];
        for (ours, theirs) in cases {
            assert!(merge(base, ours, theirs).is_conflict(), "{ours}{theirs}");
            assert!(merge(base, theirs, ours).is_conflict(), "{theirs}{ours}");
        }
    }

    #[test]
    fn adjacent_array_edits_conflict() {
        let base = "{\n  \"files\": [\n    \"a\",\n    \"b\"\n  ]\n}\n";
        let ours = "{\n  \"files\": [\n    \"z\",\n    \"b\"\n  ]\n}\n";
        let theirs = "{\n  \"files\": [\n    \"a\",\n    \"y\"\n  ]\n}\n";
        assert!(merge(base, ours, theirs).is_conflict());
        // One side only: taken.
        assert_eq!(clean(base, ours, base), ours);
    }

    #[test]
    fn parallel_additions_keep_sorted_order() {
        let base = "{\n  \"dependencies\": {\n    \"b\": \"1\",\n    \"d\": \"1\"\n  }\n}\n";
        let ours = "{\n  \"dependencies\": {\n    \"a\": \"1\",\n    \"b\": \"1\",\n    \"d\": \"2\"\n  }\n}\n";
        let theirs = "{\n  \"dependencies\": {\n    \"b\": \"1\",\n    \"c\": \"1\",\n    \"d\": \"1\",\n    \"e\": \"1\"\n  }\n}\n";
        let want = "{\n  \"dependencies\": {\n    \"a\": \"1\",\n    \"b\": \"1\",\n    \"c\": \"1\",\n    \"d\": \"2\",\n    \"e\": \"1\"\n  }\n}\n";
        assert_eq!(clean(base, ours, theirs), want);
    }

    /// An object with each of `keys` holding an object of its own, so that
    /// edits of two neighbours are apart for git too. `deps` holds `own` as
    /// well, where both sides may add a line: a conflict only git has.
    fn blocks(keys: &[&str], own: &str) -> String {
        let block = |k: &&str| {
            let own = if *k == "deps" { own } else { "" };
            let old = k.trim_end_matches(['O', 'T']);
            format!("  \"{k}\": {{\n    \"{old}1\": 1,\n{own}    \"{old}2\": 2\n  }}")
        };
        let all: Vec<String> = keys.iter().map(block).collect();
        format!("{{\n{}\n}}\n", all.join(",\n"))
    }

    /// `bug-clean-merge-moves-a-json-key-when`: a key only ours has, further
    /// down than theirs' new key, was passed when theirs' was put in.
    #[test]
    fn a_renamed_key_keeps_its_place() {
        let base = ["name", "deps", "dev", "mid", "eng", "files"];
        let cases: [[&[&str]; 3]; 4] = [
            // Each side renames a key.
            [
                &["name", "deps", "dev", "mid", "engO", "files"],
                &["name", "deps", "devT", "mid", "eng", "files"],
                &["name", "deps", "devT", "mid", "engO", "files"],
            ],
            // Neighbours, and the first and last key.
            [
                &["name", "deps", "dev", "mid", "eng", "filesO"],
                &["nameT", "deps", "dev", "mid", "engT", "files"],
                &["nameT", "deps", "dev", "mid", "engT", "filesO"],
            ],
            // Both delete the key between the two.
            [
                &["name", "deps", "dev", "engO", "files"],
                &["name", "deps", "devT", "eng", "files"],
                &["name", "deps", "devT", "engO", "files"],
            ],
            // One renames a key, the other adds one after it.
            [
                &["name", "deps", "dev", "newO", "mid", "eng", "files"],
                &["name", "deps", "devT", "mid", "eng", "files"],
                &["name", "deps", "devT", "newO", "mid", "eng", "files"],
            ],
        ];
        let (x, y) = ("    \"x\": 1,\n", "    \"y\": 1,\n");
        for [ours, theirs, want] in cases {
            let b = blocks(&base, "");
            let (o, t) = (blocks(ours, x), blocks(theirs, y));
            assert_eq!(clean(&b, &o, &t), blocks(want, &format!("{x}{y}")));
            assert_eq!(clean(&b, &t, &o), blocks(want, &format!("{y}{x}")));
        }
    }

    /// Every pair of one-key edits (rename, add, delete): where git's line
    /// merge is clean, the keys stand in git's order.
    #[test]
    fn keys_stand_where_git_puts_them() {
        let base = ["m", "deps", "z", "c", "q", "a"];
        let edits = |mark: char| -> Vec<Vec<String>> {
            let old: Vec<String> = base.iter().map(|k| k.to_string()).collect();
            let mut all = Vec::new();
            for i in 0..=old.len() {
                let mut add = old.clone();
                add.insert(i, format!("new{mark}"));
                all.push(add);
                if i < old.len() {
                    let (mut rename, mut delete) = (old.clone(), old.clone());
                    rename[i].push(mark);
                    delete.remove(i);
                    all.extend([rename, delete]);
                }
            }
            all
        };
        let text = |keys: &[String]| {
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            blocks(&keys, "")
        };
        let b = blocks(&base, "");
        let mut compared = 0;
        for o in edits('O') {
            for t in edits('T') {
                let (o, t) = (text(&o), text(&t));
                let git = crate::line::merge_lines(&b, &o, &t, &crate::line::Labels::default());
                let Structured::Clean(got) = merge(&b, &o, &t) else {
                    continue;
                };
                // A line merge may leave the comma of a deleted last key.
                if git.is_clean() && parse_doc(&git.text).is_some() {
                    assert_eq!(got, git.text, "ours:\n{o}theirs:\n{t}");
                    compared += 1;
                }
            }
        }
        assert!(compared > 150, "{compared}");
    }

    #[test]
    fn unsorted_keys_insert_after_their_anchor() {
        let base = "{\n  \"name\": \"x\",\n  \"version\": \"1\",\n  \"main\": \"i.js\"\n}\n";
        let ours = "{\n  \"name\": \"x\",\n  \"version\": \"1\",\n  \"types\": \"i.d.ts\",\n  \"main\": \"i.js\"\n}\n";
        let theirs = "{\n  \"name\": \"x\",\n  \"version\": \"2\",\n  \"license\": \"MIT\",\n  \"main\": \"i.js\",\n  \"bin\": \"b\"\n}\n";
        let want = "{\n  \"name\": \"x\",\n  \"version\": \"2\",\n  \"types\": \"i.d.ts\",\n  \"license\": \"MIT\",\n  \"main\": \"i.js\",\n  \"bin\": \"b\"\n}\n";
        assert_eq!(clean(base, ours, theirs), want);
    }

    #[test]
    fn removals_and_identical_changes() {
        let base = "{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}\n";
        let ours = "{\n  \"a\": 1,\n  \"c\": 4\n}\n";
        let theirs = "{\n  \"b\": 2,\n  \"c\": 4\n}\n";
        assert_eq!(clean(base, ours, theirs), "{\n  \"c\": 4\n}\n");
    }

    #[test]
    fn both_added_object_merges_key_wise() {
        let base = "{\n  \"a\": 1\n}\n";
        let ours = "{\n  \"a\": 1,\n  \"scripts\": {\n    \"test\": \"t\"\n  }\n}\n";
        let theirs = "{\n  \"a\": 1,\n  \"scripts\": {\n    \"lint\": \"l\"\n  }\n}\n";
        // One key each is trivially sorted, so the result is sorted too.
        let want =
            "{\n  \"a\": 1,\n  \"scripts\": {\n    \"lint\": \"l\",\n    \"test\": \"t\"\n  }\n}\n";
        assert_eq!(clean(base, ours, theirs), want);
    }

    #[test]
    fn lock_takes_the_higher_project_version() {
        let doc = |v: &str, dep: &str| {
            format!(
                "{{\n  \"name\": \"app\",\n  \"version\": \"{v}\",\n  \"lockfileVersion\": 3,\n  \"packages\": {{\n    \"\": {{\n      \"version\": \"{v}\"\n    }},\n    \"node_modules/x\": {{\n      \"version\": \"{dep}\"\n    }}\n  }}\n}}\n"
            )
        };
        let base = doc("0.2.6", "1.0.0");
        // (ours, theirs, merged project version)
        for (o, t, want) in [
            ("0.2.8", "0.2.7", "0.2.8"),
            ("0.2.12", "0.2.13", "0.2.13"),
            ("0.2.0-alpha.25", "0.2.0-alpha.27", "0.2.0-alpha.27"),
            ("0.3.0-rc.1", "0.2.10", "0.3.0-rc.1"),
            ("1.0.0", "1.0.0-beta.1", "1.0.0"),
        ] {
            let got = merge_lock(&base, &doc(o, "1.0.0"), &doc(t, "1.0.0"));
            assert_eq!(got, Structured::Clean(doc(want, "1.0.0")), "{o} {t}");
        }
        // Only the project's own version: a dependency moved two ways, a
        // version that is not plain semver, or equal precedence with
        // different text still conflicts.
        for (ours, theirs) in [
            (doc("0.2.6", "1.1.0"), doc("0.2.6", "1.2.0")),
            (doc("0.2.8", "1.1.0"), doc("0.2.7", "1.2.0")),
            (doc("0.2.8", "1.0.0"), doc("next", "1.0.0")),
            (doc("v0.2.8", "1.0.0"), doc("0.2.7", "1.0.0")),
            (doc("0.2.8", "1.0.0"), doc("0.2", "1.0.0")),
            (doc("0.2.8+a", "1.0.0"), doc("0.2.8+b", "1.0.0")),
        ] {
            assert!(merge_lock(&base, &ours, &theirs).is_conflict());
        }
        // package.json takes the higher version too (yonk-slg.47).
        let manifest = |v: &str| format!("{{\n  \"name\": \"app\",\n  \"version\": \"{v}\"\n}}\n");
        assert_eq!(
            merge(&manifest("0.2.6"), &manifest("0.2.8"), &manifest("0.2.7")),
            Structured::Clean(manifest("0.2.8"))
        );
    }

    #[test]
    fn lock_v1_has_only_the_top_level_version() {
        let doc = |v: &str| {
            format!(
                "{{\n  \"name\": \"app\",\n  \"version\": \"{v}\",\n  \"lockfileVersion\": 1\n}}\n"
            )
        };
        assert_eq!(
            merge_lock(&doc("0.1.12"), &doc("0.2.0-alpha.28"), &doc("0.1.16")),
            Structured::Clean(doc("0.2.0-alpha.28"))
        );
    }

    /// A `package.json` with a version, the four dependency sections and
    /// `scripts`/`engines`, each holding `x`.
    fn manifest(version: &str, x: &str) -> String {
        let mut out = format!("{{\n  \"name\": \"app\",\n  \"version\": \"{version}\",\n");
        for section in [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
            "scripts",
            "engines",
        ] {
            out.push_str(&format!(
                "  \"{section}\": {{\n    \"a\": \"1.0.0\",\n    \"x\": \"{x}\",\n    \"z\": \"1.0.0\"\n  }},\n"
            ));
        }
        out.push_str("  \"private\": true\n}\n");
        out
    }

    /// `manifest`, with `x` set to `v` in `section` only.
    fn with_dep(section: &str, v: &str) -> String {
        let doc = manifest("1.0.0", "1.0.0");
        let from = format!("\"{section}\": {{\n    \"a\": \"1.0.0\",\n    \"x\": \"1.0.0\"");
        let to = format!("\"{section}\": {{\n    \"a\": \"1.0.0\",\n    \"x\": \"{v}\"");
        doc.replace(&from, &to)
    }

    fn fixture(name: &str) -> String {
        let path = crate::test_support::manifest_dir()
            .join("../../tests/fixtures/bumps/package-json")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    #[test]
    fn bumps_same_dependency_to_higher() {
        // express f9256ef36fa9: `merge-descriptors` 1.0.1 -> 1.0.3 vs
        // ^2.0.0 and `version` 4.19.2 -> 4.20.0 vs 5.0.0-beta.3, next to
        // one-sided dependency and `scripts` changes. The human kept the
        // higher of each; the rest of the file is the plain key-wise merge.
        let (base, ours, theirs) = (
            fixture("base.json"),
            fixture("ours.json"),
            fixture("theirs.json"),
        );
        let want = fixture("expected.json");
        assert_eq!(
            merge(&base, &ours, &theirs),
            Structured::Clean(want.clone())
        );
        assert_eq!(merge(&base, &theirs, &ours), Structured::Clean(want));

        // Every dependency section and the version, on either side.
        for section in [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ] {
            let base = manifest("1.0.0", "1.0.0");
            for (o, t, want) in [
                ("1.0.3", "^2.0.0", "^2.0.0"),
                ("^2.0.0", "1.0.3", "^2.0.0"),
                ("^1.2.0", "^1.10.0", "^1.10.0"),
                ("~1.0.5", "~1.0.4", "~1.0.5"),
                ("=1.0.1", "~1.1.0", "~1.1.0"),
                ("2.0.0", "5.0.0-beta.3", "5.0.0-beta.3"),
            ] {
                let (ours, theirs) = (with_dep(section, o), with_dep(section, t));
                assert_eq!(
                    merge(&base, &ours, &theirs),
                    Structured::Clean(with_dep(section, want)),
                    "{section}: {o} vs {t}"
                );
            }
        }
        let base = manifest("4.19.2", "1.0.0");
        for (o, t, want) in [
            ("5.0.0-beta.3", "4.20.0", "5.0.0-beta.3"),
            ("4.20.0", "5.0.0-beta.3", "5.0.0-beta.3"),
        ] {
            assert_eq!(
                merge(&base, &manifest(o, "1.0.0"), &manifest(t, "1.0.0")),
                Structured::Clean(manifest(want, "1.0.0")),
                "version: {o} vs {t}"
            );
        }
        // Bumps on both sides next to other one-sided changes.
        let base = manifest("1.0.0", "1.0.0");
        let ours =
            with_dep("devDependencies", "1.2.0").replace("\"private\": true", "\"private\": false");
        let theirs = with_dep("devDependencies", "1.3.0")
            .replace("\"version\": \"1.0.0\"", "\"version\": \"1.0.1\"");
        let want = with_dep("devDependencies", "1.3.0")
            .replace("\"private\": true", "\"private\": false")
            .replace("\"version\": \"1.0.0\"", "\"version\": \"1.0.1\"");
        assert_eq!(merge(&base, &ours, &theirs), Structured::Clean(want));
    }

    #[test]
    fn other_keys_keep_their_conflicts() {
        let base = manifest("1.0.0", "1.0.0");
        for section in ["scripts", "engines"] {
            let ours = with_dep(section, "1.0.3");
            let theirs = with_dep(section, "1.0.4");
            assert!(merge(&base, &ours, &theirs).is_conflict(), "{section}");
        }
        // A nested dependency object (not a top-level section) is not a bump.
        let base =
            "{\n  \"pkg\": {\n    \"dependencies\": {\n      \"x\": \"1.0.0\"\n    }\n  }\n}\n";
        let ours = base.replace("\"x\": \"1.0.0\"", "\"x\": \"1.0.1\"");
        let theirs = base.replace("\"x\": \"1.0.0\"", "\"x\": \"1.0.2\"");
        assert!(merge(base, &ours, &theirs).is_conflict());
        // A single-line dependency object is left alone.
        let base = "{\n  \"dependencies\": {\"x\": \"1.0.0\"}\n}\n";
        let ours = base.replace("1.0.0", "1.0.1");
        let theirs = base.replace("1.0.0", "1.0.2");
        assert!(merge(base, &ours, &theirs).is_conflict());
    }

    /// `manifest("1.0.0", "1.0.0")` with `x` removed from `section` only.
    fn without_dep(section: &str) -> String {
        let doc = manifest("1.0.0", "1.0.0");
        let from = format!("\"{section}\": {{\n    \"a\": \"1.0.0\",\n    \"x\": \"1.0.0\",\n");
        let to = format!("\"{section}\": {{\n    \"a\": \"1.0.0\",\n");
        assert!(doc.contains(&from));
        doc.replace(&from, &to)
    }

    #[test]
    fn removal_beats_a_raise() {
        // yonk-gs11: one side dropped the dependency, the other bumped it
        // (express `Merge tag '3.x'` into 4.x: 4.x dropped `connect`, the
        // 3.x tag bumped it). Humans kept the removal in 124 of 124.
        let base = manifest("1.0.0", "1.0.0");
        for section in [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ] {
            let removed = without_dep(section);
            for raised in [
                "1.0.1",
                "2.0.0",
                "^1.2.0",
                "~1.0.5",
                "=1.1.0",
                "5.0.0-beta.3",
            ] {
                let bumped = with_dep(section, raised);
                for (ours, theirs) in [(&removed, &bumped), (&bumped, &removed)] {
                    assert_eq!(
                        merge(&base, ours, theirs),
                        Structured::Clean(removed.clone()),
                        "{section}: removed vs {raised}"
                    );
                    let c = clashes(&base, ours, theirs).unwrap();
                    let key = format!("{section}.x");
                    assert_eq!(c, vec![Clash { key, settled: true }], "{section}: {raised}");
                }
            }
        }
        // Next to other changes on both sides: each is still merged.
        let ours =
            without_dep("dependencies").replace("\"version\": \"1.0.0\"", "\"version\": \"2.0.0\"");
        let theirs = with_dep("dependencies", "1.1.0")
            .replace("\"version\": \"1.0.0\"", "\"version\": \"1.0.1\"")
            .replace("\"private\": true", "\"private\": false");
        let want = without_dep("dependencies")
            .replace("\"version\": \"1.0.0\"", "\"version\": \"2.0.0\"")
            .replace("\"private\": true", "\"private\": false");
        assert_eq!(
            merge(&base, &ours, &theirs),
            Structured::Clean(want.clone())
        );
        assert_eq!(merge(&base, &theirs, &ours), Structured::Clean(want));
    }

    /// yonk-9b7s: the release-line shape itself (express `Merge tag '3.x'`
    /// into 4.x, 49 files). The new line takes a major own-version bump and
    /// drops several dependencies; the old line takes a patch release and
    /// bumps those same dependencies (patch, major, pin to caret). No
    /// separate release-line rule is needed: the yonk-gs11 removal rule and
    /// the bump rule settle every key, in both merge directions. A removed
    /// dependency the old line lowered, or one the new line moved to
    /// another section, still conflicts.
    #[test]
    fn express_release_line_merge_keeps_the_removals() {
        let doc = |version: &str, deps: &[(&str, &str)], dev: &[(&str, &str)]| {
            let list = |m: &[(&str, &str)]| {
                m.iter()
                    .map(|(k, v)| format!("    \"{k}\": \"{v}\""))
                    .collect::<Vec<_>>()
                    .join(",\n")
            };
            format!(
                "{{\n  \"name\": \"express\",\n  \"version\": \"{version}\",\n  \"dependencies\": {{\n{}\n  }},\n  \"devDependencies\": {{\n{}\n  }}\n}}\n",
                list(deps),
                list(dev)
            )
        };
        let dev = [("mocha", "1.12.0"), ("should", "1.2.2")];
        let base = doc(
            "3.4.0",
            &[
                ("commander", "1.2.0"),
                ("connect", "2.9.0"),
                ("cookie", "0.1.0"),
                ("mkdirp", "0.3.5"),
                ("send", "0.1.4"),
            ],
            &dev,
        );
        // 4.x: major release, drops commander, connect and mkdirp, bumps
        // send, adds parseurl.
        let four = doc(
            "4.0.0",
            &[
                ("cookie", "0.1.0"),
                ("parseurl", "1.0.1"),
                ("send", "0.2.0"),
            ],
            &dev,
        );
        // 3.x: patch release that bumps every one of them.
        let three = |connect: &str| {
            doc(
                "3.4.1",
                &[
                    ("commander", "^1.3.0"),
                    ("connect", connect),
                    ("cookie", "0.1.0"),
                    ("mkdirp", "1.0.0"),
                    ("send", "0.1.5"),
                ],
                &[("mocha", "1.13.0"), ("should", "1.2.2")],
            )
        };
        let bumped = three("2.9.1");
        // The 3.x devDependency bump of a key 4.x left alone merges in.
        let want = four.replacen("\"mocha\": \"1.12.0\"", "\"mocha\": \"1.13.0\"", 1);
        assert_ne!(want, four);
        assert_eq!(
            merge(&base, &four, &bumped),
            Structured::Clean(want.clone())
        );
        assert_eq!(merge(&base, &bumped, &four), Structured::Clean(want));
        for (o, t) in [(&four, &bumped), (&bumped, &four)] {
            let mut keys: Vec<_> = clashes(&base, o, t).unwrap();
            keys.sort_by(|a, b| a.key.cmp(&b.key));
            let want: Vec<_> = [
                "dependencies.commander",
                "dependencies.connect",
                "dependencies.mkdirp",
                "dependencies.send",
                "version",
            ]
            .map(|key| Clash {
                key: key.to_owned(),
                settled: true,
            })
            .to_vec();
            assert_eq!(keys, want);
        }

        // The old line lowered a dependency the new line dropped: not a
        // raise, so no clean merge.
        let lowered = three("2.8.0");
        for (o, t) in [(&four, &lowered), (&lowered, &four)] {
            assert!(merge(&base, o, t).is_conflict());
            let open: Vec<_> = clashes(&base, o, t)
                .unwrap()
                .into_iter()
                .filter(|c| !c.settled)
                .map(|c| c.key)
                .collect();
            assert_eq!(open, ["dependencies.connect"]);
        }

        // The new line moved connect to devDependencies rather than
        // dropping it: the bump would be lost silently, so it conflicts.
        let moved = doc(
            "4.0.0",
            &[
                ("cookie", "0.1.0"),
                ("parseurl", "1.0.1"),
                ("send", "0.2.0"),
            ],
            &[
                ("connect", "2.9.0"),
                ("mocha", "1.12.0"),
                ("should", "1.2.2"),
            ],
        );
        assert!(merge(&base, &moved, &bumped).is_conflict());
        assert!(merge(&base, &bumped, &moved).is_conflict());
    }

    #[test]
    fn removal_against_any_other_change_conflicts() {
        let base = manifest("1.0.0", "1.0.0");
        let removed = without_dep("dependencies");
        // Not a raise: a downgrade, the same version spelled otherwise, a
        // caret against a tilde, a non-registry spec, a non-string.
        let base_caret = base.replacen("\"x\": \"1.0.0\"", "\"x\": \"^1.2.0\"", 1);
        let removed_caret = base_caret.replacen("    \"x\": \"^1.2.0\",\n", "", 1);
        for (b, r, changed) in [
            (&base, &removed, "0.9.0"),
            (&base, &removed, "^1.0.0"),
            (&base, &removed, "1.0.0-rc.1"),
            (&base_caret, &removed_caret, "~1.3.0"),
            (&base_caret, &removed_caret, "^1.1.0"),
            (&base, &removed, "workspace:*"),
            (&base, &removed, "github:a/b#v1.2.0"),
            (&base, &removed, "latest"),
            (&base, &removed, ">=1.1.0"),
        ] {
            let from = if b == &base {
                "\"x\": \"1.0.0\""
            } else {
                "\"x\": \"^1.2.0\""
            };
            let other = b.replacen(from, &format!("\"x\": \"{changed}\""), 1);
            assert_ne!(&other, b);
            assert!(merge(b, r, &other).is_conflict(), "removed vs {changed}");
            assert!(merge(b, &other, r).is_conflict(), "{changed} vs removed");
            let c = clashes(b, r, &other).unwrap();
            assert!(c.iter().any(|c| !c.settled), "{changed}: {c:?}");
        }
        let nested = base.replacen("\"x\": \"1.0.0\"", "\"x\": {\"v\": \"1.1.0\"}", 1);
        assert!(merge(&base, &removed, &nested).is_conflict());
        let number = base.replacen("\"x\": \"1.0.0\"", "\"x\": 2", 1);
        assert!(merge(&base, &removed, &number).is_conflict());

        // Moved to another dependency section on the removing side: the
        // bump would be lost silently, so it stays a conflict.
        let dev_x = "\"devDependencies\": {\n    \"a\": \"1.0.0\",\n    \"x\": \"1.0.0\",\n";
        let dev_no_x = "\"devDependencies\": {\n    \"a\": \"1.0.0\",\n";
        let base = manifest("1.0.0", "1.0.0").replacen(dev_x, dev_no_x, 1);
        let dropped = base.replacen("    \"x\": \"1.0.0\",\n", "", 1);
        let moved = dropped.replacen(dev_no_x, dev_x, 1);
        let bumped = base.replacen("\"x\": \"1.0.0\"", "\"x\": \"1.1.0\"", 1);
        assert_ne!(moved, dropped);
        // Control: dropped, not moved, is the removal rule.
        assert_eq!(
            merge(&base, &dropped, &bumped),
            Structured::Clean(dropped.clone())
        );
        assert!(merge(&base, &moved, &bumped).is_conflict());
        assert!(merge(&base, &bumped, &moved).is_conflict());
        // Moved into a single-line section counts too.
        let base = "{\n  \"dependencies\": {\n    \"x\": \"1.0.0\",\n    \"y\": \"1.0.0\"\n  },\n  \"private\": true\n}\n";
        let dropped =
            "{\n  \"dependencies\": {\n    \"y\": \"1.0.0\"\n  },\n  \"private\": true\n}\n";
        let moved = "{\n  \"dependencies\": {\n    \"y\": \"1.0.0\"\n  },\n  \"devDependencies\": {\"x\": \"1.0.0\"},\n  \"private\": true\n}\n";
        let bumped = base.replacen("\"x\": \"1.0.0\"", "\"x\": \"1.1.0\"", 1);
        assert_eq!(
            merge(base, dropped, &bumped),
            Structured::Clean(dropped.to_owned())
        );
        assert!(merge(base, moved, &bumped).is_conflict());
        assert!(merge(base, &bumped, moved).is_conflict());

        // The whole section removed on one side is not this rule.
        let base = "{\n  \"dependencies\": {\n    \"x\": \"1.0.0\"\n  },\n  \"private\": true\n}\n";
        let gone = "{\n  \"private\": true\n}\n";
        let bumped = base.replace("1.0.0", "1.1.0");
        assert!(merge(base, gone, &bumped).is_conflict());
        // Added on both sides with different versions: no base to compare.
        let base = manifest("1.0.0", "1.0.0").replacen("    \"x\": \"1.0.0\",\n", "", 1);
        assert!((merge(
            &base,
            &with_dep("dependencies", "1.1.0"),
            &with_dep("dependencies", "1.2.0")
        ))
        .is_conflict());
    }

    #[test]
    fn downgrade_conflicts() {
        let base = manifest("1.0.0", "^1.2.3");
        for (o, t) in [
            ("^1.2.0", "^1.4.0"),
            ("^1.4.0", "^1.2.0"),
            ("^1.2.3", "^1.4.0"), // unchanged on ours: not a both-sides bump
            ("1.2.0", "^1.4.0"),
            ("^1.3.0", "~1.4.0"), // caret against tilde
            (">=1.3.0", "1.4.0"), // open range against a pin
            ("^1.3.0", "^1.3.0+b"),
        ] {
            let doc = |v: &str| base.replacen("\"x\": \"^1.2.3\"", &format!("\"x\": \"{v}\""), 1);
            let got = merge(&base, &doc(o), &doc(t));
            if o == "^1.2.3" {
                assert_eq!(got, Structured::Clean(doc(t)));
            } else {
                assert!((got).is_conflict(), "{o} vs {t}");
            }
        }
        // The package's own version moved down on one side.
        let base = manifest("5.0.0-beta.3", "1.0.0");
        assert!((merge(
            &base,
            &manifest("4.20.0", "1.0.0"),
            &manifest("5.0.0", "1.0.0")
        ))
        .is_conflict());
    }

    #[test]
    fn workspace_and_git_specs_conflict() {
        let base = manifest("1.0.0", "1.0.0");
        for (o, t) in [
            ("workspace:*", "1.1.0"),
            ("1.1.0", "workspace:^1.2.0"),
            ("github:a/b#x", "1.1.0"),
            ("1.2.0", "github:a/b#v1.3.0"),
            ("git+https://github.com/a/b.git#v1.2.0", "1.1.0"),
            ("npm:other@1.2.0", "1.1.0"),
            ("latest", "1.1.0"),
            ("1.1.0 || 2.0.0", "1.1.0"),
            ("file:../x", "link:../x"),
        ] {
            let (ours, theirs) = (with_dep("dependencies", o), with_dep("dependencies", t));
            assert!(merge(&base, &ours, &theirs).is_conflict(), "{o} vs {t}");
            assert!(merge(&base, &theirs, &ours).is_conflict(), "{t} vs {o}");
        }
    }

    #[test]
    fn keeps_inline_arrays_and_four_space_indent() {
        let base = "{\n    \"files\": [\"a\"],\n    \"v\": 1\n}";
        let ours = "{\n    \"files\": [\"a\"],\n    \"v\": 2\n}";
        let theirs = "{\n    \"files\": [\"a\", \"b\"],\n    \"v\": 1\n}";
        assert_eq!(
            clean(base, ours, theirs),
            "{\n    \"files\": [\"a\", \"b\"],\n    \"v\": 2\n}"
        );
    }
}
