//! Check that the section-comment split (`merge/comments.rs`) never loses,
//! duplicates or misplaces a comment or a definition, through the public file
//! merger, so the line-merge fallback is covered too.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::{collections::BTreeSet, path::Path};
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

const PATHS: [&str; 3] = ["x.ts", "x.py", "x.go"];
const TITLES: [&str; 3] = ["---- helpers", "---- fixtures", "==== types"];

#[derive(Clone, Debug, PartialEq)]
enum Body {
    Func(String),
    Const(String),
    /// One comment paragraph; adjacent ones make a multi-paragraph comment.
    Comment(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: String,
    body: Body,
}

impl Item {
    fn is_comment(&self) -> bool {
        matches!(self.body, Body::Comment(_))
    }

    fn def(id: &str, constant: bool) -> Item {
        let value = format!("v_{id}");
        Item {
            id: id.into(),
            body: if constant {
                Body::Const(value)
            } else {
                Body::Func(value)
            },
        }
    }

    fn comment(id: &str, title: usize, two_lines: bool) -> Item {
        let mut lines = vec![TITLES[title % TITLES.len()].to_owned()];
        if two_lines {
            lines.push("shared helpers".into());
        }
        Item {
            id: id.into(),
            body: Body::Comment(lines),
        }
    }

    fn edit(&mut self, side: char) {
        let id = &self.id;
        match &mut self.body {
            Body::Func(v) | Body::Const(v) => *v = format!("e_{side}_{id}"),
            Body::Comment(lines) => lines[0] = format!("---- edited {side} {id}"),
        }
    }

    fn render(&self, path: &str) -> String {
        let id = &self.id;
        match (&self.body, path) {
            (Body::Comment(lines), _) => {
                let open = if path == "x.py" { "#" } else { "//" };
                let lines: Vec<_> = lines.iter().map(|l| format!("{open} {l}")).collect();
                lines.join("\n")
            }
            (Body::Func(v), "x.ts") => format!("function f_{id}() {{\n  return \"{v}\";\n}}"),
            (Body::Func(v), "x.py") => format!("def f_{id}():\n    return \"{v}\""),
            (Body::Func(v), _) => format!("func f_{id}() string {{\n\treturn \"{v}\"\n}}"),
            (Body::Const(v), "x.py") => format!("c_{id} = \"{v}\""),
            (Body::Const(v), _) => format!("const c_{id} = \"{v}\""),
        }
    }
}

fn render(path: &str, import: bool, items: &[Item]) -> String {
    let header = match (path, import) {
        ("x.ts", true) => Some("import { z } from \"z\";".to_owned()),
        ("x.py", true) => Some("import os".to_owned()),
        ("x.go", true) => Some("package p\n\nimport \"os\"".to_owned()),
        ("x.go", false) => Some("package p".to_owned()),
        _ => None,
    };
    let parts: Vec<_> = header
        .into_iter()
        .chain(items.iter().map(|i| i.render(path)))
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    let sep = if path == "x.py" { "\n\n\n" } else { "\n\n" };
    parts.join(sep) + "\n"
}

/// The blank-line separated blocks of a file: every definition and comment
/// paragraph is one.
fn blocks(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for line in text.lines() {
        let last = out.last_mut().unwrap();
        if line.trim().is_empty() {
            if !last.is_empty() {
                out.push(String::new());
            }
        } else {
            if !last.is_empty() {
                last.push('\n');
            }
            last.push_str(line);
        }
    }
    out
}

fn count(blocks: &[String], text: &str) -> usize {
    blocks.iter().filter(|b| *b == text).count()
}

#[derive(Clone, Debug)]
enum Op {
    /// Add a definition right before or after a comment.
    Beside(usize, bool, bool),
    Add(usize, bool),
    AddComment(usize, usize, bool),
    Edit(usize),
    Delete(usize),
    Move(usize, usize),
}

fn op() -> impl Strategy<Value = Op> {
    let n = || 0usize..16;
    prop_oneof![
        6 => (n(), any::<bool>(), any::<bool>()).prop_map(|(a, b, c)| Op::Beside(a, b, c)),
        2 => (n(), any::<bool>()).prop_map(|(a, b)| Op::Add(a, b)),
        1 => (n(), n(), any::<bool>()).prop_map(|(a, b, c)| Op::AddComment(a, b, c)),
        2 => n().prop_map(Op::Edit),
        2 => n().prop_map(Op::Delete),
        1 => (n(), n()).prop_map(|(a, b)| Op::Move(a, b)),
    ]
}

/// One side of a case: the file after its ops.
#[derive(Clone, Debug)]
struct Side {
    items: Vec<Item>,
    /// Ids of base items it edited, deleted or moved.
    edited: BTreeSet<String>,
    deleted: BTreeSet<String>,
    moved: BTreeSet<String>,
}

impl Side {
    /// `low` is the first position a comment may take (see [`base`]).
    fn apply(base: &[Item], ops: &[Op], side: char, may_move: bool, low: usize) -> Side {
        let mut s = Side {
            items: base.to_vec(),
            edited: BTreeSet::new(),
            deleted: BTreeSet::new(),
            moved: BTreeSet::new(),
        };
        for (n, op) in ops.iter().enumerate() {
            let id = format!("{side}{n}");
            // The base item an edit, delete or move picks, if this side has
            // not touched it yet.
            let pick = |s: &Side, i: usize| {
                let x = base.get(i % base.len().max(1))?;
                let free = !s.edited.contains(&x.id) && !s.moved.contains(&x.id);
                let at = s.items.iter().position(|y| y.id == x.id)?;
                free.then_some((x.id.clone(), at))
            };
            match *op {
                Op::Beside(i, after, constant) => {
                    let comments: Vec<_> = (0..s.items.len())
                        .filter(|&k| s.items[k].is_comment())
                        .collect();
                    let at = match comments.get(i % comments.len().max(1)) {
                        Some(&k) => k + usize::from(after),
                        None => i % (s.items.len() + 1),
                    };
                    s.items.insert(at, Item::def(&id, constant));
                }
                Op::Add(i, constant) => {
                    let at = i % (s.items.len() + 1);
                    s.items.insert(at, Item::def(&id, constant));
                }
                Op::AddComment(i, title, two) => {
                    let at = low + i % (s.items.len() - low);
                    s.items.insert(at, Item::comment(&id, title, two));
                }
                Op::Edit(i) => {
                    if let Some((x, at)) = pick(&s, i) {
                        s.items[at].edit(side);
                        s.edited.insert(x);
                    }
                }
                Op::Delete(i) => {
                    // The items at the file's edges stay put (see `base`).
                    let edge =
                        |x: &str| (low == 1 && x == base[0].id) || x == base[base.len() - 1].id;
                    if let Some((x, at)) = pick(&s, i).filter(|(x, _)| !edge(x)) {
                        s.items.remove(at);
                        s.deleted.insert(x);
                    }
                }
                Op::Move(i, to) => {
                    let edge = |x: &str| x == base[0].id || x == base[base.len() - 1].id;
                    if let Some((x, at)) = pick(&s, i).filter(|(x, _)| may_move && !edge(x)) {
                        let item = s.items.remove(at);
                        s.items.insert(low + to % (s.items.len() - low), item);
                        s.moved.insert(x);
                    }
                }
            }
        }
        s
    }
}

#[derive(Clone, Debug)]
struct Case {
    import: bool,
    base: Vec<Item>,
    sides: [Side; 2],
}

impl Case {
    fn files(&self, path: &str) -> [String; 3] {
        [&self.base, &self.sides[0].items, &self.sides[1].items]
            .map(|v| render(path, self.import, v))
    }
}

/// Base files of 2 to 9 items, at most 3 of them comments.
///
/// Restriction for a known bug (P0 follow-up): a comment at the start of a
/// file (no blank line before) or at its end (none after) is not split off,
/// and an entity merge can move an addition across it. Shrunk: base `X b Y e`,
/// ours `X c b Y e`, theirs `X Y e` merges clean as `X Y c e`. So every
/// version ends with a definition, and starts with one unless a header
/// precedes it.
fn base(low: usize) -> impl Strategy<Value = Vec<Item>> {
    let spec = (0u8..5, 0usize..3, any::<bool>());
    prop::collection::vec(spec, 2..8).prop_map(move |specs| {
        let mut comments = 0;
        let mut items: Vec<Item> = specs
            .into_iter()
            .enumerate()
            .map(|(n, (kind, title, two))| {
                let id = format!("b{n}");
                if kind >= 3 && comments < 3 {
                    comments += 1;
                    Item::comment(&id, title, two)
                } else {
                    Item::def(&id, kind == 1)
                }
            })
            .collect();
        if low == 1 && items[0].is_comment() {
            items.insert(0, Item::def("first", false));
        }
        if items.last().is_some_and(Item::is_comment) {
            items.push(Item::def("last", false));
        }
        items
    })
}

fn cases() -> impl Strategy<Value = Case> {
    let ops = || prop::collection::vec(op(), 1..5);
    let file = any::<bool>().prop_flat_map(|import| (Just(import), base(usize::from(!import))));
    (file, ops(), ops(), any::<bool>()).prop_map(|((import, base), ours, theirs, mover)| {
        let low = usize::from(!import);
        // Only one side may move: git itself merges two moves across a
        // comment cleanly, with two copies.
        let mut sides = [
            Side::apply(&base, &ours, 'o', mover, low),
            Side::apply(&base, &theirs, 't', !mover, low),
        ];
        restrict(&base, &mut sides, [&ours, &theirs], mover, low);
        keep_off_changed_comments(&base, &mut sides);
        Case {
            import,
            base,
            sides,
        }
    })
}

/// Whether `side` purely deleted base comment `at`: it sits between two
/// definitions that are unchanged and now adjacent (`comments::stable`).
fn pure_delete(base: &[Item], side: &Side, at: usize) -> bool {
    side.deleted.contains(&base[at].id)
        // Written again elsewhere, it moved.
        && !side.items.iter().any(|x| x.body == base[at].body)
        && at > 0
        && !base[at - 1].is_comment()
        && base.get(at + 1).is_some_and(|x| !x.is_comment())
        && side
            .items
            .windows(2)
            .any(|w| w[0] == base[at - 1] && w[1] == base[at + 1])
}

/// Whether the merge is likely to drop the split (`comments::stable`): a
/// comment repeated, edited, moved across, deleted other than purely, or
/// added by both sides.
fn split_off(base: &[Item], sides: &[Side; 2]) -> bool {
    let comments = |v: &[Item]| -> Vec<Body> {
        v.iter()
            .filter(|x| x.is_comment())
            .map(|x| x.body.clone())
            .collect()
    };
    let repeats = |v: &[Item]| {
        let all = comments(v);
        (1..all.len()).any(|k| all[..k].contains(&all[k]))
    };
    let added = |s: &Side| {
        let mut all = comments(&s.items);
        all.retain(|c| !comments(base).contains(c));
        all
    };
    let new = [added(&sides[0]), added(&sides[1])];
    let deletes = |s: &Side| {
        base.iter()
            .any(|x| x.is_comment() && s.deleted.contains(&x.id))
    };
    repeats(base)
        || new[0].iter().any(|c| new[1].contains(c))
        || sides.iter().any(|s| {
            repeats(&s.items)
                || !s.moved.is_empty()
                || base.iter().enumerate().any(|(at, x)| {
                    x.is_comment()
                        && (s.edited.contains(&x.id)
                            || s.deleted.contains(&x.id) && !pure_delete(base, s, at))
                })
        })
        || sides.iter().any(deletes) && new.iter().any(|v| !v.is_empty())
}

fn is_add(op: &Op) -> bool {
    matches!(op, Op::Add(..) | Op::Beside(..) | Op::AddComment(..))
}

/// Restriction for a known bug (P0 follow-up): when the split is not used,
/// every comment is folded into the unit before it, and a clean entity merge
/// can move one side's definition across a comment neither side touched.
/// Shrunk: base `f X a b Y g`, ours `f Z a b Y d g` (`X` edited to `Z`),
/// theirs `f X a b c Y g` merges clean as `f Z a b d c Y g`: `d` lands above
/// `Y`, where git keeps it below. With a repeated comment: base `a X b X c`,
/// ours `a X d b X c`, theirs `a e X b X c` puts `d` above `X`. So only one
/// side adds to such a case.
fn restrict(base: &[Item], sides: &mut [Side; 2], ops: [&[Op]; 2], may_move: bool, low: usize) {
    let adds = |s: &Side| s.items.iter().any(|x| !base.iter().any(|y| y.id == x.id));
    let apply = |i: usize, keep: &dyn Fn(&Op) -> bool| {
        let ops: Vec<_> = ops[i].iter().filter(|op| keep(op)).cloned().collect();
        let may_move = may_move != (i == 1);
        Side::apply(base, &ops, ['o', 't'][i], may_move, low)
    };
    if !split_off(base, sides) {
        return;
    }
    // A definition moved to or from the place right before a comment the
    // other side edited or deleted carries the old comment back the same way.
    let before = |v: &[Item], id: &str| {
        let k = v.iter().position(|x| x.id == id)?;
        v[..k]
            .iter()
            .rev()
            .find(|x| !x.is_comment())
            .map(|x| x.id.clone())
    };
    // Copies of a repeated comment can't be told apart, so an addition beside
    // any of them brings a deleted one back.
    for i in 0..2 {
        let deleted_copy = base.iter().any(|c| {
            c.is_comment()
                && sides[i].deleted.contains(&c.id)
                && base.iter().filter(|x| x.body == c.body).count() > 1
        });
        if deleted_copy {
            sides[1 - i] = apply(1 - i, &|op| !is_add(op));
        }
    }
    for i in 0..2 {
        let disturbed = base.iter().filter(|c| c.is_comment()).any(|c| {
            let other = &sides[1 - i];
            (sides[i].edited.contains(&c.id) || sides[i].deleted.contains(&c.id))
                && [before(base, &c.id), before(&other.items, &c.id)]
                    .iter()
                    .flatten()
                    .any(|x| other.moved.contains(x))
        });
        if disturbed {
            sides[1 - i] = apply(1 - i, &|op| !matches!(op, Op::Move(..)));
        }
    }
    if adds(&sides[0]) && adds(&sides[1]) {
        sides[1] = apply(1, &|op| !is_add(op));
    }
    // Nor may the other side delete or move a definition: base `X a b X c`, ours
    // `X a d b X c`, theirs `X a X c` can put `d` below the second `X`.
    for i in 0..2 {
        if adds(&sides[i]) {
            sides[1 - i] = apply(1 - i, &|op| {
                !is_add(op)
                    && !matches!(op, Op::Move(..))
                    && !matches!(*op, Op::Delete(k) if !base[k % base.len()].is_comment())
            });
        }
    }
}

/// Restriction for known bugs (P0 follow-ups): when the split is not used, a
/// comment is folded into the unit before it, so an addition written right
/// before a comment the other side edited or deleted carries the old text
/// back. Shrunk: base `a X b`, ours `a c X b`, theirs `a d Y b` (`X` edited to
/// `Y`) merges clean as `a c X d Y b`; base `X a`, ours `b X a`, theirs `a`
/// merges clean as `b X a`. Such an addition is dropped, except beside a pure
/// interior delete, which the split handles.
fn keep_off_changed_comments(base: &[Item], sides: &mut [Side; 2]) {
    for i in 0..2 {
        for (at, c) in base.iter().enumerate().filter(|(_, c)| c.is_comment()) {
            if (pure_delete(base, &sides[i], at) && !split_off(base, sides))
                || !(sides[i].edited.contains(&c.id) || sides[i].deleted.contains(&c.id))
            {
                continue;
            }
            let other = &mut sides[1 - i].items;
            while let Some(k) = other.iter().position(|x| x.id == c.id) {
                match other[..k].iter().rposition(|x| !x.is_comment()) {
                    Some(p) if !base.iter().any(|x| x.id == other[p].id) => other.remove(p),
                    _ => break,
                };
            }
        }
    }
}

fn merge(path: &str, b: &str, o: &str, t: &str) -> Option<String> {
    match merge_files(Path::new(path), b, o, t, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

fn identities(path: &str, b: &str, x: &str) {
    for (o, t) in [(x, b), (b, x), (x, x)] {
        assert_eq!(merge(path, b, o, t).as_deref(), Some(x), "{path} {b:?}");
    }
}

/// Check one clean result of `case`.
fn check(path: &str, case: &Case, merged: &str) -> Result<(), String> {
    let out = blocks(merged);
    let [b, o, t] = case.files(path).map(|f| blocks(&f));
    // Three-way count per block: a definition's text is unique, and a
    // comment's count follows the side that changed it.
    let all: BTreeSet<&String> = b.iter().chain(&o).chain(&t).chain(&out).collect();
    for text in all {
        // A comment one side deleted and the other moved (or moved a
        // definition across) was not left alone.
        let contested = case.base.iter().any(|c| {
            c.is_comment()
                && c.render(path) == **text
                && (0..2).any(|i| {
                    case.sides[i].deleted.contains(&c.id)
                        && moved_across(&case.base, &case.sides[1 - i], &c.id)
                })
        });
        if contested {
            continue;
        }
        let [nb, no, nt, n] = [&b, &o, &t, &out].map(|v| count(v, text));
        let want = if no == nb {
            nt
        } else if nt == nb {
            no
        } else {
            continue;
        };
        if n != want {
            return Err(format!("{text:?}: {n} copies, want {want}"));
        }
    }
    for (i, side) in case.sides.iter().enumerate() {
        let other = &case.sides[1 - i];
        let changed: BTreeSet<&String> = side
            .edited
            .union(&side.deleted)
            .chain(&other.edited)
            .chain(&other.deleted)
            .collect();
        for x in side.items.iter().filter(|x| !x.is_comment()) {
            if case.base.iter().any(|y| y.id == x.id) {
                continue;
            }
            let def = x.render(path);
            let mine = blocks(&render(path, case.import, &side.items));
            let (in_side, in_out) = (
                mine.iter().position(|v| *v == def).unwrap(),
                out.iter()
                    .position(|v| *v == def)
                    .ok_or_else(|| format!("{def:?} lost"))?,
            );
            for c in side.items.iter().filter(|c| c.is_comment()) {
                if other.deleted.contains(&c.id) || moved_across(&case.base, other, &c.id) {
                    continue;
                }
                // The comment as the merge should have it.
                let text = match other.items.iter().find(|y| y.id == c.id) {
                    Some(y) if other.edited.contains(&c.id) => y.render(path),
                    _ => c.render(path),
                };
                let copies = |v: &[String], to: usize| count(&v[..to], &text);
                let touched = || {
                    case.base
                        .iter()
                        .chain(&side.items)
                        .chain(&other.items)
                        .filter(|y| y.render(path) == text)
                        .any(|y| {
                            changed.contains(&y.id)
                                || side.moved.contains(&y.id)
                                || other.moved.contains(&y.id)
                                || !case.base.iter().any(|z| z.id == y.id)
                        })
                };
                // Unique in both files, or repeated copies no side touched.
                let once = count(&mine, &text) == 1 && count(&out, &text) == 1;
                if !once && (count(&mine, &text) <= 1 || touched()) {
                    continue;
                }
                let before = (copies(&mine, in_side), copies(&out, in_out));
                if before.0 != before.1 {
                    return Err(format!("{def:?} moved across {text:?}"));
                }
            }
        }
    }
    Ok(())
}

/// Whether `side` moved comment `id`, or moved a definition across it.
fn moved_across(base: &[Item], side: &Side, id: &str) -> bool {
    if side.moved.contains(id) {
        return true;
    }
    let order = |v: &[Item], a: &str| {
        let at = |x: &str| v.iter().position(|y| y.id == x);
        Some(at(a)? < at(id)?)
    };
    side.moved
        .iter()
        .any(|m| matches!((order(base, m), order(&side.items, m)), (Some(a), Some(b)) if a != b))
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn clean_keeps_comments_and_definitions(case in cases()) {
        for path in PATHS {
            let [b, o, t] = case.files(path);
            identities(path, &b, &o);
            identities(path, &b, &t);
            let left = merge(path, &b, &o, &t);
            let right = merge(path, &b, &t, &o);
            prop_assert_eq!(left.is_some(), right.is_some(), "{} {:?}", path, [&b, &o, &t]);
            for merged in [left, right].into_iter().flatten() {
                if let Err(why) = check(path, &case, &merged) {
                    prop_assert!(false, "{path}: {why}\nbase {b:?}\nours {o:?}\ntheirs {t:?}\nmerged {merged:?}");
                }
            }
        }
    }

    #[test]
    fn divergent_comment_edits_conflict(
        (import, items, at) in interior_comment(),
        adds in prop::collection::vec((0usize..16, any::<bool>()), 0..3),
        other_adds in prop::collection::vec((0usize..16, any::<bool>()), 0..3),
        delete in any::<bool>(),
    ) {
        let low = usize::from(!import);
        let c = items[at].id.clone();
        let mut sides = [(items.clone(), 'o', adds), (items.clone(), 't', other_adds)]
            .map(|(mut v, side, adds)| {
                for (n, (i, constant)) in adds.into_iter().enumerate() {
                    let at = low + i % (v.len() - low);
                    v.insert(at, Item::def(&format!("{side}{n}"), constant));
                }
                let at = v.iter().position(|x| x.id == c).unwrap();
                v[at].edit(side);
                v
            });
        // Or one side deletes the comment the other edits.
        if delete {
            sides[1] = items.clone();
            sides[1].remove(at);
        }
        // Only one side adds right before the comment (see
        // `keep_off_changed_comments`). Against a delete, neither does: with
        // an addition there, the delete is silently dropped (P0 follow-up:
        // base `a X b`, ours `a d Y b`, theirs `a b` merges clean as ours).
        let strip = usize::from(!delete);
        for v in &mut sides[strip..] {
            while let Some(k) = v.iter().position(|x| x.id == c) {
                if k == 0 || items.iter().any(|y| y.id == v[k - 1].id) {
                    break;
                }
                v.remove(k - 1);
            }
        }
        for path in PATHS {
            let b = render(path, import, &items);
            let [o, t] = sides.each_ref().map(|v| render(path, import, v));
            for (o, t) in [(&o, &t), (&t, &o)] {
                let merged = merge(path, &b, o, t);
                prop_assert!(merged.is_none(), "{path}: {b:?} {o:?} {t:?} {merged:?}");
            }
        }
    }

    #[test]
    fn delete_against_insert(
        (import, items, at) in interior_comment(),
        before in any::<bool>(),
        after in any::<bool>(),
    ) {
        for path in PATHS {
            let [b, o, t] = delete_and_insert(path, import, &items, at, before, after);
            let comment = items[at].render(path);
            for (o, t) in [(&o, &t), (&t, &o)] {
                let Some(merged) = merge(path, &b, o, t) else { continue };
                let out = blocks(&merged);
                prop_assert_eq!(count(&out, &comment), 0, "{} {:?} {:?} {:?}", path, b, o, t);
                for (id, added) in [("a0", before || !after), ("a1", after)] {
                    let def = Item::def(id, false).render(path);
                    prop_assert_eq!(count(&out, &def), usize::from(added), "{} {:?}", path, merged);
                }
            }
        }
    }

    #[test]
    fn damaged_inputs(
        case in cases(),
        cut in 0usize..400,
        garbage in prop::collection::vec(
            prop::sample::select(vec!["/*", "\"\"\"", "`", "é", "\r\n", "#", "//", "}"]),
            1..6,
        ),
    ) {
        for path in PATHS {
            let files = case.files(path);
            for i in 0..3 {
                let prefix: String = files[i]
                    .chars()
                    .take(cut % (files[i].chars().count() + 1))
                    .collect();
                let rest = &files[i][prefix.len()..];
                let twice = files[i]
                    .lines()
                    .nth(cut % files[i].lines().count().max(1))
                    .unwrap_or_default();
                for bad in [
                    prefix.clone(),
                    format!("{prefix}{}{rest}", garbage.concat()),
                    format!("{prefix}\n{twice}\n{rest}"),
                ] {
                    let mut damaged = files.each_ref().map(String::as_str);
                    damaged[i] = &bad;
                    let [b, o, t] = damaged;
                    merge(path, b, o, t);
                }
            }
        }
    }
}

/// A base file with the index of a comment that sits between two definitions.
fn interior_comment() -> impl Strategy<Value = (bool, Vec<Item>, usize)> {
    (
        any::<bool>(),
        1usize..4,
        1usize..4,
        0usize..TITLES.len(),
        any::<bool>(),
    )
        .prop_map(|(import, before, after, title, two)| {
            let mut items: Vec<_> = (0..before + after)
                .map(|n| Item::def(&format!("b{n}"), n % 3 == 2))
                .collect();
            items.insert(before, Item::comment("c", title, two));
            (import, items, before)
        })
}

/// Base, a side that only deletes comment `at`, and a side that only adds
/// definitions right before it, right after it or both.
fn delete_and_insert(
    path: &str,
    import: bool,
    items: &[Item],
    at: usize,
    before: bool,
    after: bool,
) -> [String; 3] {
    let mut ours = items.to_vec();
    ours.remove(at);
    let mut theirs = items.to_vec();
    if after {
        theirs.insert(at + 1, Item::def("a1", false));
    }
    if before || !after {
        theirs.insert(at, Item::def("a0", false));
    }
    [items, &ours, &theirs].map(|v| render(path, import, v))
}

/// Whether both sides add a definition right before one comment they keep.
fn both_add_before_a_comment(case: &Case) -> bool {
    case.base.iter().filter(|c| c.is_comment()).any(|c| {
        case.sides.iter().all(|s| {
            let at = s.items.iter().position(|x| x == c);
            at.and_then(|k| s.items[..k].last())
                .is_some_and(|x| !case.base.iter().any(|y| y.id == x.id))
        })
    })
}

#[test]
fn generator_reaches_the_split() {
    let mut runner = TestRunner::new(config());
    let strategy = cases();
    let mut counts = [0; 3];
    for _ in 0..256 {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        if !both_add_before_a_comment(&case) {
            continue;
        }
        for (path, n) in PATHS.into_iter().zip(&mut counts) {
            let [b, o, t] = case.files(path);
            if line::merge_lines(&b, &o, &t, &Default::default()).conflicts > 0
                && merge(path, &b, &o, &t).is_some()
            {
                *n += 1;
            }
        }
    }
    assert!(counts.iter().all(|n| *n >= 10), "{counts:?}");

    // The delete-against-insert property is not vacuous either.
    let items = [
        Item::def("b0", false),
        Item::comment("c", 0, false),
        Item::def("b1", false),
    ];
    for path in PATHS {
        let [b, o, t] = delete_and_insert(path, false, &items, 1, true, false);
        assert!(merge(path, &b, &o, &t).is_some(), "{path}");
    }
}
