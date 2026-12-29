//! Check that the section-comment split (`merge/comments.rs`) never loses,
//! duplicates or misplaces a comment or a definition, through the public file
//! merger, so the line-merge fallback is covered too.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::{cell::LazyCell, collections::BTreeSet, path::Path};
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
    out.retain(|b| !b.is_empty());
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
    fn apply(base: &[Item], ops: &[Op], side: char, may_move: bool) -> Side {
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
                    let at = i % s.items.len().max(1);
                    s.items.insert(at, Item::comment(&id, title, two));
                }
                Op::Edit(i) => {
                    if let Some((x, at)) = pick(&s, i) {
                        s.items[at].edit(side);
                        s.edited.insert(x);
                    }
                }
                Op::Delete(i) => {
                    if let Some((x, at)) = pick(&s, i) {
                        s.items.remove(at);
                        s.deleted.insert(x);
                    }
                }
                Op::Move(i, to) => {
                    let edge = |x: &str| x == base[0].id || x == base[base.len() - 1].id;
                    if let Some((x, at)) = pick(&s, i).filter(|(x, _)| may_move && !edge(x)) {
                        let item = s.items.remove(at);
                        s.items.insert(to % s.items.len().max(1), item);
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

/// Base files of 2 to 7 items, at most 3 of them comments.
///
/// Any version may end with a comment, which is not split off then.
fn base() -> impl Strategy<Value = Vec<Item>> {
    let spec = (0u8..5, 0usize..3, any::<bool>());
    prop::collection::vec(spec, 2..8).prop_map(move |specs| {
        let mut comments = 0;
        specs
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
            .collect()
    })
}

fn cases() -> impl Strategy<Value = Case> {
    let ops = || prop::collection::vec(op(), 1..5);
    let file = (any::<bool>(), base());
    (file, ops(), ops(), any::<bool>()).prop_map(|((import, base), ours, theirs, mover)| {
        // Only one side may move: git itself merges two moves across a
        // comment cleanly, with two copies.
        let sides = [
            Side::apply(&base, &ours, 'o', mover),
            Side::apply(&base, &theirs, 't', !mover),
        ];
        Case {
            import,
            base,
            sides,
        }
    })
}

/// Cases around two adjacent comments with the same first line: ours adds a
/// definition between them, theirs adds one before both and deletes or edits
/// a definition after them, and each side may do one thing more. Myers often
/// pairs the first comment with the second and puts ours' addition above
/// both, a clean merge only the histogram check in `contested_line_report`
/// (`merge.rs`) stops. [`cases`] gets there about once in 2000 cases.
fn twin_comments() -> impl Strategy<Value = Case> {
    let defs = || prop::collection::vec(any::<bool>(), 1..3);
    let base = (defs(), 0..TITLES.len(), any::<[bool; 2]>(), defs());
    let extra = || prop::option::of(op());
    let kinds = any::<[bool; 2]>();
    let ops = (kinds, 0usize..2, any::<bool>(), extra(), extra());
    (any::<bool>(), base, ops).prop_map(|(import, base, ops)| {
        let (before, title, two, after) = base;
        let ([o, t], at, delete, more_ours, more_theirs) = ops;
        let def = |(n, constant): (usize, &bool)| Item::def(&format!("b{n}"), *constant);
        let mut base: Vec<_> = before.iter().chain(&after).enumerate().map(def).collect();
        let twins = [("c0", two[0]), ("c1", two[1])].map(|(id, two)| Item::comment(id, title, two));
        base.splice(before.len()..before.len(), twins);
        let below = before.len() + 2 + at % after.len();
        let change = if delete { Op::Delete(below) } else { Op::Edit(below) };
        let ours: Vec<_> = [Op::Beside(0, true, o)].into_iter().chain(more_ours).collect();
        let theirs = [Op::Beside(0, false, t), change];
        let theirs: Vec<_> = theirs.into_iter().chain(more_theirs).collect();
        let sides = [
            Side::apply(&base, &ours, 'o', false),
            Side::apply(&base, &theirs, 't', false),
        ];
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

/// Whether the merge is likely to drop the split (`comments::stable`), so that
/// the line merge decides where both sides changed the same place: a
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

/// The clean result of git's line merge, if it is clean: `git merge` diffs
/// with histogram, `git merge-file` with Myers.
fn git_clean([b, o, t]: &[String; 3], diff_algorithm: line::DiffAlgorithm) -> Option<String> {
    let opts = line::MergeOptions {
        diff_algorithm,
        ..Default::default()
    };
    let r = line::merge_lines_with_options(b, o, t, &Default::default(), &opts);
    r.is_clean().then_some(r.text)
}

/// Whether one side dropped a base comment reading `text` (deleted it, or
/// edited it away) and wrote a new one with the same text: base `a X b c`,
/// ours `a b X c`, theirs `a b c`, with ours' `X` a new item. The counts then
/// say ours changed nothing, but its new copy is right to stay.
fn rewritten(path: &str, case: &Case, text: &str) -> bool {
    let reads = |x: &Item| x.is_comment() && x.render(path) == text;
    case.sides.iter().any(|s| {
        let dropped = |c: &Item| s.deleted.contains(&c.id) || s.edited.contains(&c.id);
        let new = |x: &Item| !case.base.iter().any(|y| y.id == x.id);
        case.base.iter().any(|c| reads(c) && dropped(c))
            && s.items.iter().any(|x| reads(x) && new(x))
    })
}

/// The base comments reading `text` that side `i` moved, or moved something
/// across, tested with `f`.
fn moved_comment(path: &str, case: &Case, text: &str, f: impl Fn(&Item, usize) -> bool) -> bool {
    case.base
        .iter()
        .filter(|c| c.is_comment() && c.render(path) == text)
        .any(|c| (0..2).any(|i| moved_across(&case.base, &case.sides[i], &c.id) && f(c, i)))
}

/// Whether one side moved the comment `text` and the other wrote a second one:
/// base `a X b`, ours `X a b`, theirs `X a X b`. Both put `X` before `a`, so
/// one copy (`X a b`) is right.
fn written_twice(path: &str, case: &Case, text: &str) -> bool {
    moved_comment(path, case, text, |_, i| {
        let new = |x: &Item| !case.base.iter().any(|y| y.id == x.id);
        let other = &case.sides[1 - i].items;
        other.iter().any(|x| new(x) && x.render(path) == text)
    })
}

/// Whether one side deleted the definition `text` and the other moved it, or
/// moved something across it.
fn deleted_and_moved(path: &str, case: &Case, text: &str) -> bool {
    case.base
        .iter()
        .filter(|x| !x.is_comment() && x.render(path) == text)
        .any(|x| {
            (0..2).any(|i| {
                case.sides[i].deleted.contains(&x.id)
                    && moved_across(&case.base, &case.sides[1 - i], &x.id)
            })
        })
}

/// Whether the last base items before `x` and `c`, both on `side`, that
/// `other` kept are the other way round on `other`. Additions follow the item
/// they were put after, so base `a b g`, ours `a d b X g` and theirs `b a g`
/// give `b X a d g`, with `d` below `X`.
fn anchors_swapped(base: &[Item], side: &Side, other: &Side, x: &str, c: &str) -> bool {
    let at = |v: &[Item], id: &str| v.iter().position(|y| y.id == id);
    let anchor = |id: &str| {
        let before = &side.items[..at(&side.items, id)?];
        before
            .iter()
            .rev()
            .find(|y| at(base, &y.id).is_some() && at(&other.items, &y.id).is_some())
    };
    let (Some(x), Some(c)) = (anchor(x), anchor(c)) else {
        return false;
    };
    let order = |v: &[Item]| Some(at(v, &x.id)?.cmp(&at(v, &c.id)?));
    matches!((order(&side.items), order(&other.items)), (Some(a), Some(b)) if a != b)
}

/// Check one clean result of `case`, whose files are `files`.
///
/// One shape gets a wrong clean merge from git too, and Yonk takes git's text.
/// It passes only when the result is exactly that text: a definition one side
/// deleted and the other moved ([`deleted_and_moved`]). Base `X a b c`, ours
/// `b X a c`, theirs `X a c`: `b` stays. For a swap Yonk takes
/// `git merge-file`'s text, which can be clean where `git merge` conflicts:
/// Go, base `X a b c`, ours `b o X p a c` (`o` and `p` constants), theirs
/// `X a c`.
fn check(path: &str, case: &Case, files: &[String; 3], merged: &str) -> Result<(), String> {
    let out = blocks(merged);
    let [b, o, t] = files.each_ref().map(|f| blocks(f));
    let same = |diff| git_clean(files, diff).as_deref() == Some(merged);
    let as_git = LazyCell::new(|| same(line::DiffAlgorithm::Histogram));
    let as_merge_file = LazyCell::new(|| same(line::DiffAlgorithm::Myers));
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
        if contested || rewritten(path, case, text) {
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
        let known = || {
            n + 1 == want && written_twice(path, case, text)
                || deleted_and_moved(path, case, text) && (*as_git || *as_merge_file)
        };
        if n != want && !known() {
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
                if other.deleted.contains(&c.id)
                    || moved_across(&case.base, other, &c.id)
                    || anchors_swapped(&case.base, side, other, &x.id, &c.id)
                {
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

/// Whether `side` moved item `id`, or moved another one across it. A comment
/// it dropped and wrote again elsewhere moved.
fn moved_across(base: &[Item], side: &Side, id: &str) -> bool {
    if side.moved.contains(id) {
        return true;
    }
    let before = |v: &[Item], a: &str, b: &str| {
        let at = |x: &str| v.iter().position(|y| y.id == x);
        Some(at(a)? < at(b)?)
    };
    let crossed = |old: &str, new: &str| matches!((before(base, old, id), before(&side.items, new, id)), (Some(a), Some(b)) if a != b);
    let added = |x: &Item| !base.iter().any(|y| y.id == x.id);
    side.moved.iter().any(|m| crossed(m, m))
        || base
            .iter()
            .filter(|c| c.is_comment() && !side.items.contains(c))
            .any(|c| {
                let mut again = side.items.iter().filter(|x| x.body == c.body && added(x));
                again.any(|x| c.id == id || crossed(&c.id, &x.id))
            })
}

/// A file whose definitions differ in nothing but their name, so the matcher
/// pairs a deleted one with an added one as a rename.
#[derive(Clone, Debug)]
struct LookAlikes {
    base: Vec<Item>,
    /// Base plus `o`.
    ours: Vec<Item>,
    /// Base without one definition, plus `u`, with the comment maybe moved.
    theirs: Vec<Item>,
}

impl LookAlikes {
    fn files(&self, path: &str) -> [String; 3] {
        [&self.base, &self.ours, &self.theirs].map(|v| {
            // `Item::render` prefixes a function's name with `f_`.
            let v: Vec<_> = v
                .iter()
                .cloned()
                .map(|mut x| {
                    if let Body::Func(v) = &mut x.body {
                        *v = format!("f_{}", x.id);
                    }
                    x
                })
                .collect();
            render(path, false, &v)
        })
    }
}

fn look_alikes() -> impl Strategy<Value = LookAlikes> {
    let at = || 0usize..16;
    let comment = prop::option::of((at(), 0..TITLES.len()));
    let moved = prop::option::of(at());
    (3usize..7, comment, at(), at(), at(), moved).prop_map(|(n, comment, o, gone, u, moved)| {
        let mut base: Vec<_> = (0..n).map(|k| Item::def(&format!("b{k}"), false)).collect();
        if let Some((at, title)) = comment {
            base.insert(at % (n + 1), Item::comment("c", title, false));
        }
        let mut ours = base.clone();
        ours.insert(o % (ours.len() + 1), Item::def("o", false));
        let mut theirs = base.clone();
        theirs.retain(|x| x.id != format!("b{}", gone % n));
        theirs.insert(u % (theirs.len() + 1), Item::def("u", false));
        let at = theirs.iter().position(Item::is_comment);
        if let (Some(at), Some(to)) = (at, moved) {
            let c = theirs.remove(at);
            theirs.insert(to % (theirs.len() + 1), c);
        }
        LookAlikes { base, ours, theirs }
    })
}

/// Check that a clean merge of `case` has every kept definition, `o` and `u`
/// once, with `o` on the side of each kept definition where ours put it.
/// Returns how many of the merges were clean.
///
/// `o` may differ only where theirs moved the comment and the result is git's
/// own clean text: base `a X b c`, ours `a o X b c`, theirs `u X a c` give
/// `u o X a c`, as a line merge keeps `X` in place and `o` right before it.
fn check_look_alikes(case: &LookAlikes) -> Result<usize, String> {
    let mut clean = 0;
    for path in PATHS {
        let [b, o, t] = &case.files(path);
        for (o, t) in [(o, t), (t, o)] {
            let Some(merged) = merge(path, b, o, t) else {
                continue;
            };
            clean += 1;
            let fail = |why: String| {
                format!("{path}: {why}\nbase {b:?}\nours {o:?}\ntheirs {t:?}\nmerged {merged:?}")
            };
            let out = blocks(&merged);
            // Where the definition `id` starts, if it is there once.
            let find = |id: &str| {
                let name = format!(" f_{id}()");
                let mut all = (0..out.len()).filter(|&k| out[k].contains(&name));
                match (all.next(), all.next()) {
                    (Some(k), None) => Ok(k),
                    (k, _) => Err(fail(format!(
                        "{id} is there {}",
                        if k.is_some() { "twice" } else { "never" }
                    ))),
                }
            };
            let added = find("o")?;
            find("u")?;
            let moved_comment = || {
                let order = |v: &[Item]| {
                    let kept = |x: &&Item| case.base.contains(x) && case.theirs.contains(x);
                    v.iter()
                        .filter(kept)
                        .map(|x| x.id.clone())
                        .collect::<Vec<_>>()
                };
                order(&case.base) != order(&case.theirs)
            };
            let as_git = || {
                let files = [b, o, t].map(String::clone);
                [line::DiffAlgorithm::Histogram, line::DiffAlgorithm::Myers]
                    .into_iter()
                    .any(|diff| git_clean(&files, diff).as_deref() == Some(merged.as_str()))
            };
            let in_ours = case.ours.iter().position(|x| x.id == "o").unwrap();
            for (k, x) in case.ours.iter().enumerate() {
                let kept = case.theirs.iter().any(|y| y.id == x.id);
                if x.is_comment() || !kept {
                    continue;
                }
                let same_side = (find(&x.id)? < added) == (k < in_ours);
                if !same_side && !(moved_comment() && as_git()) {
                    return Err(fail(format!("o moved across {}", x.id)));
                }
            }
        }
    }
    Ok(clean)
}

/// The property below says nothing about a conflict, so a fixed sample must
/// hold clean merges.
#[test]
fn look_alike_additions_do_merge_clean() {
    let mut runner = TestRunner::new(config());
    let clean: usize = (0..64)
        .map(|_| look_alikes().new_tree(&mut runner).unwrap().current())
        .map(|case| check_look_alikes(&case).unwrap_or_else(|why| panic!("{why}")))
        .sum();
    // Of 64 cases in 3 languages and 2 side orders.
    assert!(clean >= 64, "only {clean} clean merges");
}

proptest! {
    #![proptest_config(config())]
    /// Bead yonk-7cm46.
    #[test]
    fn an_addition_stays_between_the_kept_definitions(case in look_alikes()) {
        if let Err(why) = check_look_alikes(&case) {
            prop_assert!(false, "{why}");
        }
    }

    #[test]
    fn clean_keeps_comments_and_definitions(case in cases(), twins in twin_comments()) {
        for (case, path) in [&case, &twins].into_iter().flat_map(|c| PATHS.map(|p| (c, p))) {
            let files = case.files(path);
            let [b, o, t] = &files;
            identities(path, b, o);
            identities(path, b, t);
            let left = merge(path, b, o, t);
            let right = merge(path, b, t, o);
            prop_assert_eq!(left.is_some(), right.is_some(), "{} {:?}", path, files);
            let swapped = [b, t, o].map(String::clone);
            for (files, merged) in [(&files, left), (&swapped, right)] {
                let Some(merged) = merged else { continue };
                if let Err(why) = check(path, case, files, &merged) {
                    prop_assert!(false, "{path}: {why}\nbase {b:?}\nours {o:?}\ntheirs {t:?}\nmerged {merged:?}");
                }
            }
        }
    }

    #[test]
    fn divergent_comment_edits_conflict(
        (import, items, at) in edited_comment(),
        adds in prop::collection::vec((0usize..16, any::<bool>()), 0..3),
        other_adds in prop::collection::vec((0usize..16, any::<bool>()), 0..3),
        delete in any::<bool>(),
    ) {
        let c = items[at].id.clone();
        let mut sides = [(items.clone(), 'o', adds), (items.clone(), 't', other_adds)]
            .map(|(mut v, side, adds)| {
                for (n, (i, constant)) in adds.into_iter().enumerate() {
                    let at = i % (v.len() + 1);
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

/// `sides` conflict on `base` in every language and in both side orders, in a
/// file that starts with its comments, without an import.
fn assert_header_conflict(base: &[Item], sides: [&[Item]; 2]) {
    for path in PATHS {
        let b = render(path, false, base);
        let [o, t] = sides.map(|v| render(path, false, v));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let merged = merge(path, &b, o, t);
            assert!(
                merged.is_none(),
                "{path}: {b:?} {o:?} {t:?} merged {merged:?}"
            );
        }
    }
}

/// Base `X Y Z a b`, ours `X Y o W a b` (`Z` edited to `W`), theirs
/// `Z X Y a b`: both `Z` and `W` came back (bead yonk-zjop9).
#[test]
fn header_comment_edited_by_one_side_and_moved_by_the_other_conflicts() {
    let [x, y, z] = [0, 1, 2].map(|n| Item::comment(&format!("c{n}"), n, false));
    let [a, b, o] = ["a", "b", "o"].map(|id| Item::def(id, false));
    let mut w = z.clone();
    w.edit('o');
    assert_header_conflict(
        &[x.clone(), y.clone(), z.clone(), a.clone(), b.clone()],
        [
            &[x.clone(), y.clone(), o, w, a.clone(), b.clone()],
            &[z, x, y, a, b],
        ],
    );
}

/// Base `X Y b`, ours `Y b`, theirs `Y' X t b`, with `Y'` another title or
/// `Y` plus a second line: `X` came back (bead yonk-zjop9).
#[test]
fn header_comment_deleted_by_one_side_and_moved_by_the_other_conflicts() {
    let [x, y] = [0, 1].map(|n| Item::comment(&format!("c{n}"), n, false));
    let [b, t] = ["b", "t"].map(|id| Item::def(id, false));
    let mut edited = y.clone();
    edited.edit('t');
    for changed in [edited, Item::comment("c1", 1, true)] {
        assert_header_conflict(
            &[x.clone(), y.clone(), b.clone()],
            [
                &[y.clone(), b.clone()],
                &[changed, x.clone(), t.clone(), b.clone()],
            ],
        );
    }
}

/// `ours` and `theirs` conflict on `base` in every language and in both side
/// orders, with an import and without.
fn assert_look_alike_conflict(base: &[Item], ours: &[Item], theirs: &[Item]) {
    for (path, import) in PATHS.into_iter().flat_map(|p| [(p, false), (p, true)]) {
        let [b, o, t] = [base, ours, theirs].map(|v| render(path, import, v));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let merged = merge(path, &b, o, t);
            assert!(
                merged.is_none(),
                "{path}: {b:?} {o:?} {t:?} merged {merged:?}"
            );
        }
    }
}

/// Base `a X X b`, ours `a o X p X q b`, theirs `a X t X b`: `t` landed above
/// both comments (bead yonk-nrtxs).
#[test]
fn addition_between_equal_comments_is_not_moved_above_them() {
    let [a, b, o, p, q, t] = ["a", "b", "o", "p", "q", "t"].map(|id| Item::def(id, false));
    let [x, x2] = ["c0", "c1"].map(|id| Item::comment(id, 0, false));
    assert_look_alike_conflict(
        &[a.clone(), x.clone(), x2.clone(), b.clone()],
        &[a.clone(), o, x.clone(), p, x2.clone(), q, b.clone()],
        &[a, x, t, x2, b],
    );
}

/// `X`, `X+` (`X` plus a second line) and `X+` edited to `Y+`, once with
/// another section's title and once with one of its own.
fn second_line_look_alikes() -> (Item, Item, [Item; 2]) {
    let plus = Item::comment("c1", 0, true);
    let mut edited = plus.clone();
    edited.edit('o');
    let titled = Item::comment("c1", 1, true);
    (Item::comment("c0", 0, false), plus, [titled, edited])
}

/// Base `a X X+ b`, ours `a o X Y+ d b` (`X+` edited to `Y+`), theirs
/// `a X t X+ b`: a clean merge is fine, but only with `t` between the two
/// comments. It landed above both (bead yonk-nrtxs).
#[test]
fn addition_before_an_edited_look_alike_stays_between_the_comments() {
    let [a, b, d, o, t] = ["a", "b", "d", "o", "t"].map(|id| Item::def(id, false));
    let (x, plus, edits) = second_line_look_alikes();
    let base = [a.clone(), x.clone(), plus.clone(), b.clone()];
    let theirs = [a.clone(), x.clone(), t.clone(), plus, b.clone()];
    for y in edits {
        let ours = [&a, &o, &x, &y, &d, &b].map(Item::clone);
        for path in PATHS {
            let [base, ours, theirs] = [&base[..], &ours, &theirs].map(|v| render(path, false, v));
            for (o, t_side) in [(&ours, &theirs), (&theirs, &ours)] {
                let Some(merged) = merge(path, &base, o, t_side) else {
                    continue;
                };
                let out = blocks(&merged);
                let at = |i: &Item| out.iter().position(|v| *v == i.render(path));
                let order = [at(&x), at(&t), at(&y)];
                assert!(
                    order.iter().all(Option::is_some) && order.is_sorted(),
                    "{path}: {merged:?}"
                );
            }
        }
    }
}

/// The same with a definition `p` of ours between the comments, or with `X+`
/// deleted: `t` landed above `X` too, and here no order is git's to pick.
#[test]
fn addition_before_an_edited_look_alike_conflicts_next_to_another() {
    let [a, b, d, o, p, t] = ["a", "b", "d", "o", "p", "t"].map(|id| Item::def(id, false));
    let (x, plus, edits) = second_line_look_alikes();
    let base = [&a, &x, &plus, &b].map(Item::clone);
    let theirs = [&a, &x, &t, &plus, &b].map(Item::clone);
    for y in edits {
        let ours = [&a, &o, &x, &p, &y, &d, &b].map(Item::clone);
        assert_look_alike_conflict(&base, &ours, &theirs);
        let ours = [&a, &o, &x, &p, &y, &b].map(Item::clone);
        assert_look_alike_conflict(&base, &ours, &theirs);
    }
    let ours = [&a, &o, &x, &d, &b].map(Item::clone);
    assert_look_alike_conflict(&base, &ours, &theirs);
}

/// A base file with the index of a comment that follows a definition, and
/// may be the last item.
fn interior_comment() -> impl Strategy<Value = (bool, Vec<Item>, usize)> {
    comment_after(1)
}

/// The same, or with the comment as the first item.
fn edited_comment() -> impl Strategy<Value = (bool, Vec<Item>, usize)> {
    comment_after(0)
}

/// A base file with the index of a comment that has at least `min`
/// definitions before it; it may be the last item, but never the only one.
fn comment_after(min: usize) -> impl Strategy<Value = (bool, Vec<Item>, usize)> {
    (
        any::<bool>(),
        min..4,
        0usize..4,
        0usize..TITLES.len(),
        any::<bool>(),
    )
        .prop_map(|(import, before, after, title, two)| {
            let after = after.max(usize::from(before == 0));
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
    // About 10 of 256 cases get there (70 to 100 of 2048, by seed): a sample
    // of 2048 keeps the count clear of the bound.
    for _ in 0..2048 {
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
    assert!(counts.iter().all(|n| *n >= 40), "{counts:?}");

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

/// [`twin_comments`] gives enough files that Myers merges cleanly into a text
/// [`check`] refuses that `clean_keeps_comments_and_definitions` fails if
/// `contested_line_report` takes Myers' word for it.
#[test]
fn generator_reaches_the_histogram_check() {
    let mut runner = TestRunner::new(config());
    let strategy = twin_comments();
    let wrong = (0..256)
        .map(|_| strategy.new_tree(&mut runner).unwrap().current())
        .filter(|case| {
            PATHS.into_iter().any(|path| {
                let files = case.files(path);
                let myers = git_clean(&files, line::DiffAlgorithm::Myers);
                myers.is_some_and(|m| check(path, case, &files, &m).is_err())
            })
        })
        .count();
    // About 30, most of them TypeScript.
    assert!(wrong >= 10, "only {wrong} wrong Myers merges");
}

/// Cases that drop the split while both sides add an item: how a comment
/// folded into the unit before it once pulled additions across it. About 390
/// of 1024 get there, and at least 135 of those merge clean.
#[test]
fn generator_reaches_contested_additions() {
    let mut runner = TestRunner::new(config());
    let strategy = cases();
    let (mut reached, mut clean) = (0, [0; 3]);
    for _ in 0..1024 {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        let adds = |s: &Side| {
            let new = |x: &Item| !case.base.iter().any(|y| y.id == x.id);
            s.items.iter().any(new)
        };
        if !split_off(&case.base, &case.sides) || !case.sides.iter().all(adds) {
            continue;
        }
        reached += 1;
        for (path, n) in PATHS.into_iter().zip(&mut clean) {
            let [b, o, t] = case.files(path);
            *n += usize::from(merge(path, &b, &o, &t).is_some());
        }
    }
    assert!(
        reached >= 180 && clean.iter().all(|n| *n >= 80),
        "{reached} {clean:?}"
    );
}
