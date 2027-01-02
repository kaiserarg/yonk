//! Never-worse-than-git property tests for the Rust and Java packs (bead
//! yonk-slg.31).
//!
//! `tests/property.rs` hunts false clean merges in TypeScript, Python and
//! Go. This file runs the same generator shape on the Rust and Java packs:
//! a base file of N entities (Rust: top-level functions, methods of one
//! `impl`, functions in one inline `mod`, functions between section
//! comments; Java: methods of one class, methods of a nested class), then
//! random edits on "ours" and "theirs": keep, delete, or modify body lines;
//! add new entities; move one entity. Every body line carries a token
//! (`v17`) that occurs nowhere else, so the expected content of any correct
//! merge is known line by line.
//!
//! Invariants checked on every case:
//!
//! 1. `merge_files` never errors or panics.
//! 2. Never worse than git: whenever git's whole-file line merge
//!    (`git merge-file`) is clean and no correct merge must conflict, Yonk
//!    is clean too.
//! 3. Yonk never emits a clean result that drops or duplicates a change:
//!    when git would conflict, a clean Yonk result is only allowed when no
//!    entity was changed incompatibly on both sides, and it must then hold
//!    each line either side added, lack each base line either side removed,
//!    keep each line both kept, and name every entity exactly once.
//! 4. Edits that touch disjoint entities merge clean.
//! 5. Same-entity edits that git's line merge conflicts on when merging that
//!    entity alone, delete-versus-modify, and the same name added on both
//!    sides with different bodies are never clean.
//!
//! A failing seed found here is filed as a bead (discovered-from
//! yonk-slg.31) and pinned by name in `known_false_conflict`, never skipped
//! silently. Run more cases locally with `PROPTEST_CASES=5000 cargo test
//! -p yonk-core --test property_packs`.

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::{MergeOptions, MergeOutcome};

/// A body line without a token that repeats across and within entities, so
/// the line diff has ambiguous alignments to get wrong.
const FILLER: u32 = 0;

/// Cases per language and layout; the acceptance criterion asks for at
/// least 256 per language.
const CASES: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    Java,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Rust: top-level functions. (Java has no top-level functions.)
    Functions,
    /// Rust: methods of one `impl Box`. Java: methods of `class Box`.
    Methods,
    /// Rust: functions in one inline `mod m { ... }`. Java: methods of a
    /// nested `static class Inner` (members of members: `Box.Inner.f0`).
    Block,
    /// Rust: top-level functions between two stand-alone section comments,
    /// one right after a `use`, one before a fixed last function that no
    /// side touches.
    Sections,
}

/// The layouts `lang` renders.
fn layouts(lang: Lang) -> Vec<Layout> {
    match lang {
        Lang::Rust => vec![
            Layout::Functions,
            Layout::Methods,
            Layout::Block,
            Layout::Sections,
        ],
        Lang::Java => vec![Layout::Methods, Layout::Block],
    }
}

/// One entity in one version: its name and the tokens of its body lines.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ent {
    name: String,
    body: Vec<u32>,
}

/// What one side does to one base entity.
#[derive(Debug, Clone)]
enum Edit {
    Keep,
    Delete,
    /// Body edits: `(op, position)`; op 0 replaces a line, 1 inserts one,
    /// 2 deletes one (or replaces the last remaining line), 3 inserts a
    /// [`FILLER`] line.
    Modify(Vec<(u8, u8)>),
}

/// Raw generated input; [`Model::build`] turns it into three versions.
#[derive(Debug, Clone)]
struct Spec {
    /// Body of each base entity (its length is the entity count): `true`
    /// is a [`FILLER`] line, `false` a line with a fresh token.
    base: Vec<Vec<bool>>,
    ours: Vec<Edit>,
    theirs: Vec<Edit>,
    /// Theirs makes exactly ours' change to this base entity.
    mirror: Vec<bool>,
    /// Additions on one side: `(position, body length)`.
    ours_adds: Vec<(u8, u8)>,
    theirs_adds: Vec<(u8, u8)>,
    /// Same name added on both sides: positions, body length, same body?
    both_adds: Vec<(u8, u8, u8, bool)>,
    /// Move one entity: `(from, to)` in the side's final list.
    ours_move: Option<(u8, u8)>,
    theirs_move: Option<(u8, u8)>,
}

fn edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        5 => Just(Edit::Keep),
        1 => Just(Edit::Delete),
        4 => prop::collection::vec((0u8..4, any::<u8>()), 1..4).prop_map(Edit::Modify),
    ]
}

fn spec() -> impl Strategy<Value = Spec> {
    (1usize..7).prop_flat_map(|n| {
        let mv = prop::option::weighted(0.15, (any::<u8>(), any::<u8>()));
        (
            prop::collection::vec(prop::collection::vec(prop::bool::weighted(0.25), 1..5), n),
            prop::collection::vec(edit(), n),
            prop::collection::vec(edit(), n),
            prop::collection::vec(prop::bool::weighted(0.15), n),
            prop::collection::vec((any::<u8>(), 1u8..4), 0..3),
            prop::collection::vec((any::<u8>(), 1u8..4), 0..3),
            prop::collection::vec((any::<u8>(), any::<u8>(), 1u8..4, any::<bool>()), 0..2),
            mv.clone(),
            mv,
        )
            .prop_map(|(base, ours, theirs, mirror, oa, ta, ba, om, tm)| Spec {
                base,
                ours,
                theirs,
                mirror,
                ours_adds: oa,
                theirs_adds: ta,
                both_adds: ba,
                ours_move: om,
                theirs_move: tm,
            })
    })
}

/// A base entity's body on ours and theirs (`None`: deleted).
type SideBodies = (Option<Vec<u32>>, Option<Vec<u32>>);

/// The three versions as entity lists, plus what each side did.
#[derive(Debug)]
struct Model {
    base: Vec<Ent>,
    ours: Vec<Ent>,
    theirs: Vec<Ent>,
    /// Per base entity: its body on each side (`None`: deleted).
    sides: Vec<SideBodies>,
    /// Names added on both sides, with whether the bodies are equal.
    both_added: Vec<(String, bool)>,
    /// Names each side moved.
    ours_moved: Option<String>,
    theirs_moved: Option<String>,
}

impl Model {
    fn build(spec: &Spec) -> Model {
        let mut next = 0u32;
        let mut fresh = || {
            next += 1;
            next
        };
        let base: Vec<Ent> = spec
            .base
            .iter()
            .enumerate()
            .map(|(i, lines)| Ent {
                name: format!("f{i}"),
                body: lines
                    .iter()
                    .map(|&filler| if filler { FILLER } else { fresh() })
                    .collect(),
            })
            .collect();
        let mut apply = |e: &Edit, body: &[u32]| -> Option<Vec<u32>> {
            match e {
                Edit::Keep => Some(body.to_vec()),
                Edit::Delete => None,
                Edit::Modify(ops) => {
                    let mut b = body.to_vec();
                    for &(op, pos) in ops {
                        let pos = pos as usize;
                        match op {
                            1 => b.insert(pos % (b.len() + 1), fresh()),
                            3 => b.insert(pos % (b.len() + 1), FILLER),
                            2 if b.len() > 1 => {
                                b.remove(pos % b.len());
                            }
                            _ => {
                                let i = pos % b.len();
                                b[i] = fresh();
                            }
                        }
                    }
                    Some(b)
                }
            }
        };
        let mut sides = Vec::with_capacity(base.len());
        for (i, e) in base.iter().enumerate() {
            let o = apply(&spec.ours[i], &e.body);
            let t = if spec.mirror[i] {
                o.clone()
            } else {
                apply(&spec.theirs[i], &e.body)
            };
            sides.push((o, t));
        }
        let side_list = |pick: fn(&SideBodies) -> &Option<Vec<u32>>| {
            base.iter()
                .zip(&sides)
                .filter_map(|(e, s)| {
                    pick(s).as_ref().map(|b| Ent {
                        name: e.name.clone(),
                        body: b.clone(),
                    })
                })
                .collect::<Vec<_>>()
        };
        let mut ours = side_list(|s| &s.0);
        let mut theirs = side_list(|s| &s.1);
        let insert = |list: &mut Vec<Ent>, pos: u8, ent: Ent| {
            let at = pos as usize % (list.len() + 1);
            list.insert(at, ent);
        };
        for (k, &(pos, len)) in spec.ours_adds.iter().enumerate() {
            let body = (0..len).map(|_| fresh()).collect();
            let name = format!("a{k}");
            insert(&mut ours, pos, Ent { name, body });
        }
        for (k, &(pos, len)) in spec.theirs_adds.iter().enumerate() {
            let body = (0..len).map(|_| fresh()).collect();
            let name = format!("b{k}");
            insert(&mut theirs, pos, Ent { name, body });
        }
        let mut both_added = Vec::new();
        for (k, &(po, pt, len, same)) in spec.both_adds.iter().enumerate() {
            let name = format!("c{k}");
            let body: Vec<u32> = (0..len).map(|_| fresh()).collect();
            let other = if same {
                body.clone()
            } else {
                (0..len).map(|_| fresh()).collect()
            };
            insert(
                &mut ours,
                po,
                Ent {
                    name: name.clone(),
                    body,
                },
            );
            insert(
                &mut theirs,
                pt,
                Ent {
                    name: name.clone(),
                    body: other,
                },
            );
            both_added.push((name, same));
        }
        let do_move = |list: &mut Vec<Ent>, mv: Option<(u8, u8)>| -> Option<String> {
            let (from, to) = mv?;
            if list.len() < 2 {
                return None;
            }
            let from = from as usize % list.len();
            let e = list.remove(from);
            let to = to as usize % (list.len() + 1);
            let name = e.name.clone();
            list.insert(to, e);
            (to != from).then_some(name)
        };
        let ours_moved = do_move(&mut ours, spec.ours_move);
        let theirs_moved = do_move(&mut theirs, spec.theirs_move);
        Model {
            base,
            ours,
            theirs,
            sides,
            both_added,
            ours_moved,
            theirs_moved,
        }
    }
}

/// Base entities whose order relative to `name` differs between base and
/// `side`: the entities the move of `name` on that side passed.
fn passed(base: &[Ent], side: &[Ent], name: &str) -> Vec<String> {
    let at = |list: &[Ent], n: &str| list.iter().position(|e| e.name == n);
    let (Some(bx), Some(sx)) = (at(base, name), at(side, name)) else {
        return Vec::new();
    };
    base.iter()
        .enumerate()
        .filter(|(_, e)| e.name != name)
        .filter_map(|(by, e)| {
            let sy = at(side, &e.name)?;
            ((by < bx) != (sy < sx)).then(|| e.name.clone())
        })
        .collect()
}

/// Shapes where touching disjoint entities is no proof of a clean merge,
/// because the engine can't tell the two sides' edits apart from one that
/// touches the same entity on both sides, and conflicts (or takes git's line
/// merge) on purpose rather than risk a false clean merge:
///
/// - One side moved an entity past one the other side deleted. A swap reads
///   the same whichever of the two moved, and a delete against a move
///   conflicts (merge.rs, `flips`).
/// - Both sides deleted an entity and a side added one. The addition may be
///   the deleted entity renamed and edited, which the other side's delete
///   must conflict with (merge.rs, `relocated` and `resembles`); the
///   generator's short bodies make any addition look like that.
/// - Only one entity had [`FILLER`] lines, both sides took one out of it, and
///   a side wrote one in another entity: it may have moved the line there,
///   which the other side deleted (merge.rs, `stranded`).
///
/// Every other disjoint case, deletions, moves, and additions before the
/// first entity included, must merge clean.
fn ambiguous(m: &Model) -> Option<String> {
    let deleted_by = |theirs_side: bool, name: &str| {
        m.base.iter().zip(&m.sides).any(|(e, (o, t))| {
            e.name == name
                && if theirs_side {
                    t.is_none()
                } else {
                    o.is_none()
                }
        })
    };
    for (moved, side, other_is_theirs) in [
        (&m.ours_moved, &m.ours, true),
        (&m.theirs_moved, &m.theirs, false),
    ] {
        let Some(x) = moved else { continue };
        if let Some(y) = passed(&m.base, side, x)
            .into_iter()
            .find(|y| deleted_by(other_is_theirs, y))
        {
            return Some(format!("{x} moved past {y}, which the other side deleted"));
        }
    }
    let base_names: HashSet<&str> = m.base.iter().map(|e| e.name.as_str()).collect();
    let added = m
        .ours
        .iter()
        .chain(&m.theirs)
        .any(|e| !base_names.contains(e.name.as_str()));
    let both_deleted = m
        .base
        .iter()
        .zip(&m.sides)
        .find(|(_, (o, t))| o.is_none() && t.is_none());
    match both_deleted {
        Some((e, _)) if added => Some(format!(
            "{} deleted on both sides next to an addition",
            e.name
        )),
        _ => filler_may_have_moved(m),
    }
}

/// The function that alone held [`FILLER`] lines in base, if both sides took
/// one out of it (or deleted it) and one of them wrote one somewhere else.
fn filler_may_have_moved(m: &Model) -> Option<String> {
    let fillers = |body: &[u32]| body.iter().filter(|v| **v == FILLER).count();
    let in_file = |ents: &[Ent]| ents.iter().map(|e| fillers(&e.body)).sum::<usize>();
    let (at, had) = m
        .base
        .iter()
        .map(|e| fillers(&e.body))
        .enumerate()
        .find(|(_, n)| *n > 0)?;
    if in_file(&m.base) != had {
        return None;
    }
    let (o, t) = &m.sides[at];
    let held = [o, t].map(|s| s.as_deref().map_or(0, fillers));
    let elsewhere = in_file(&m.ours) > held[0] || in_file(&m.theirs) > held[1];
    (held.iter().all(|n| *n < had) && elsewhere).then(|| {
        let name = &m.base[at].name;
        format!("a line that only {name} had, deleted there by both sides, is elsewhere on one")
    })
}

/// False conflicts the engine still has by design of its units, named so
/// they are not mistaken for a passing invariant 4. Each is a follow-up
/// filed as a bead and gets a named test that pins it still conflicting
/// (and no worse than git); remove both once the bead is fixed. None today:
/// the last one, a Java nested class emptied (or filled from empty) on one
/// side, merges clean since bead yonk-5w57
/// (`java_emptied_nested_class_merges_clean`).
fn known_false_conflict(_lang: Lang, _layout: Layout, _m: &Model) -> bool {
    false
}

fn path(lang: Lang) -> &'static str {
    match lang {
        Lang::Rust => "gen.rs",
        Lang::Java => "Gen.java",
    }
}

/// The header line of an entity, as rendered (trimmed).
fn header(lang: Lang, layout: Layout, name: &str) -> String {
    match (lang, layout) {
        (Lang::Rust, Layout::Methods) => format!("fn {name}(&self, x: i32) -> i32 {{"),
        (Lang::Rust, _) => format!("fn {name}(x: i32) -> i32 {{"),
        (Lang::Java, _) => format!("int {name}(int x) {{"),
    }
}

/// Indentation of an entity's header.
fn indent(lang: Lang, layout: Layout) -> &'static str {
    match (lang, layout) {
        (Lang::Rust, Layout::Functions | Layout::Sections) => "",
        (Lang::Java, Layout::Block) => "        ",
        _ => "    ",
    }
}

/// One entity's source text, without separating blank lines.
fn render_ent(lang: Lang, layout: Layout, e: &Ent) -> String {
    let ind = indent(lang, layout);
    let mut s = format!("{ind}{}\n", header(lang, layout, &e.name));
    for &v in &e.body {
        let line = match lang {
            _ if v == FILLER => "x = x + 1;".to_owned(),
            Lang::Rust => format!("let v{v} = {v};"),
            Lang::Java => format!("int v{v} = {v};"),
        };
        s.push_str(&format!("{ind}    {line}\n"));
    }
    let ret = match lang {
        Lang::Rust => "x",
        Lang::Java => "return x;",
    };
    s.push_str(&format!("{ind}    {ret}\n{ind}}}\n"));
    s
}

/// The stand-alone comments of [`Layout::Sections`].
const SECTIONS: [&str; 2] = ["// ---- section", "// ---- end"];

/// The function after the last section comment of [`Layout::Sections`].
const SECTIONS_LAST: &str = "zz";

/// A whole file.
fn render(lang: Lang, layout: Layout, ents: &[Ent]) -> String {
    let body: Vec<String> = ents.iter().map(|e| render_ent(lang, layout, e)).collect();
    let body = body.join("\n");
    match (lang, layout) {
        (Lang::Rust, Layout::Functions) => format!("// generated\n\n{body}"),
        (Lang::Rust, Layout::Methods) => {
            format!("// generated\n\npub struct Box;\n\nimpl Box {{\n{body}}}\n")
        }
        (Lang::Rust, Layout::Block) => format!("// generated\n\nmod m {{\n{body}}}\n"),
        (Lang::Rust, Layout::Sections) => {
            let last = Ent {
                name: SECTIONS_LAST.into(),
                body: vec![FILLER],
            };
            let last = render_ent(lang, Layout::Functions, &last);
            let [open, end] = SECTIONS;
            format!("use std::fmt;\n\n{open}\n\n{body}\n{end}\n\n{last}")
        }
        // A field first, so the class body is never empty.
        (Lang::Java, Layout::Methods) => {
            format!("package gen;\n\nclass Box {{\n    int kind = 0;\n\n{body}}}\n")
        }
        (Lang::Java, Layout::Block) => format!(
            "package gen;\n\nclass Box {{\n    int kind = 0;\n\n    static class Inner {{\n{body}    }}\n}}\n"
        ),
        (Lang::Java, Layout::Functions | Layout::Sections) => {
            unreachable!("Java has no top-level functions")
        }
    }
}

/// Counts of every `v<digits>` token in `text`.
fn tokens(text: &str) -> HashMap<u32, usize> {
    let mut out = HashMap::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let word_start = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        if b[i] == b'v' && word_start {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let word_end = j == b.len() || !(b[j].is_ascii_alphanumeric() || b[j] == b'_');
            if j > i + 1 && word_end {
                if let Ok(n) = text[i + 1..j].parse::<u32>() {
                    *out.entry(n).or_insert(0) += 1;
                }
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// What a checked case exercised, for the coverage test.
#[derive(Debug, Clone, Copy)]
struct Seen {
    strategy: MergeStrategy,
    clean: bool,
    /// Any correct merge must conflict.
    must_conflict: bool,
}

/// Check one case. `Err` describes the broken invariant.
fn check(lang: Lang, layout: Layout, spec: &Spec) -> Result<Seen, String> {
    let m = Model::build(spec);
    let base = render(lang, layout, &m.base);
    let ours = render(lang, layout, &m.ours);
    let theirs = render(lang, layout, &m.theirs);
    let ctx = || format!("\n--- base\n{base}--- ours\n{ours}--- theirs\n{theirs}");
    let report = merge_files_report(
        Path::new(path(lang)),
        &base,
        &ours,
        &theirs,
        &MergeOptions::default(),
    )
    .map_err(|e| format!("merge_files errored: {e}{}", ctx()))?;
    let strategy = report.strategy;
    let git = merge_lines(&base, &ours, &theirs, &Labels::default());
    let ctx = || format!("{}\n--- strategy: {strategy:?}", ctx());
    let outcome = report.outcome;

    // What any correct merge must report as a conflict, and what must merge
    // clean because the two sides touched disjoint entities.
    let mut must_conflict: Vec<String> = Vec::new();
    let mut disjoint = m.ours_moved.is_none() || m.theirs_moved.is_none();
    let mut required: HashSet<u32> = HashSet::new();
    let mut forbidden: HashSet<u32> = HashSet::new();
    let mut headers_in: Vec<String> = Vec::new();
    let mut headers_out: Vec<String> = Vec::new();
    for (e, (o, t)) in m.base.iter().zip(&m.sides) {
        let b: HashSet<u32> = e.body.iter().copied().collect();
        let changed = |s: &Option<Vec<u32>>| s.as_ref() != Some(&e.body);
        let moved = [&m.ours_moved, &m.theirs_moved]
            .iter()
            .any(|mv| mv.as_deref() == Some(e.name.as_str()));
        if changed(o) && changed(t) && o != t {
            disjoint = false;
        }
        if moved && (changed(o) || changed(t)) {
            disjoint = false;
        }
        match (o, t) {
            (None, None) => {
                forbidden.extend(&b);
                headers_out.push(e.name.clone());
            }
            (None, Some(x)) | (Some(x), None) => {
                if x == &e.body {
                    forbidden.extend(&b);
                    headers_out.push(e.name.clone());
                } else {
                    must_conflict.push(format!(
                        "{} deleted on one side, modified on the other",
                        e.name
                    ));
                }
            }
            (Some(o), Some(t)) => {
                headers_in.push(e.name.clone());
                if o != t && o != &e.body && t != &e.body {
                    // Both changed it differently: the expected tokens are
                    // those of git's line merge of this entity alone. (Set
                    // algebra over the sides would be wrong here: a filler
                    // deleted and re-inserted elsewhere is also a move of
                    // its neighbours, and the diff may read it either way.)
                    let ent = |body: &Vec<u32>| {
                        render_ent(
                            lang,
                            layout,
                            &Ent {
                                name: e.name.clone(),
                                body: body.clone(),
                            },
                        )
                    };
                    let lm = merge_lines(&ent(&e.body), &ent(o), &ent(t), &Labels::default());
                    if !lm.is_clean() {
                        must_conflict.push(format!("{}: overlapping edits on both sides", e.name));
                    }
                    let merged = tokens(&lm.text);
                    for v in e.body.iter().chain(o).chain(t) {
                        if merged.contains_key(v) {
                            required.insert(*v);
                        } else {
                            forbidden.insert(*v);
                        }
                    }
                } else {
                    // At most one side changed it: the set algebra is exact.
                    let os: HashSet<u32> = o.iter().copied().collect();
                    let ts: HashSet<u32> = t.iter().copied().collect();
                    required.extend(os.difference(&b));
                    required.extend(ts.difference(&b));
                    for v in &b {
                        if os.contains(v) && ts.contains(v) {
                            required.insert(*v);
                        } else {
                            forbidden.insert(*v);
                        }
                    }
                }
            }
        }
    }
    let base_names: HashSet<&str> = m.base.iter().map(|e| e.name.as_str()).collect();
    for e in m.ours.iter().chain(&m.theirs) {
        if !base_names.contains(e.name.as_str()) {
            required.extend(&e.body);
            headers_in.push(e.name.clone());
        }
    }
    for (name, same) in &m.both_added {
        disjoint = false;
        if !same {
            must_conflict.push(format!("{name} added on both sides with different bodies"));
        }
    }
    if m.ours_moved.is_some() && m.ours_moved == m.theirs_moved {
        disjoint = false;
    }
    if ambiguous(&m).is_some() || known_false_conflict(lang, layout, &m) {
        disjoint = false;
    }

    // Filler lines repeat, so only tokens are tracked.
    required.remove(&FILLER);
    forbidden.remove(&FILLER);

    let seen = Seen {
        strategy,
        clean: matches!(outcome, MergeOutcome::Clean(_)),
        must_conflict: !must_conflict.is_empty(),
    };
    // Why `text`, as a clean merge, is wrong: a lost or duplicated change,
    // or an entity out of place. `None`: a correct clean merge.
    let wrong = |text: &str| -> Option<String> {
        let fail = |what: String| Some(what);
        if text
            .lines()
            .any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
        {
            return fail("clean result holds conflict markers".into());
        }
        let got = tokens(text);
        for (v, n) in &got {
            if *n > 1 {
                return fail(format!("v{v} appears {n} times"));
            }
        }
        let mut missing: Vec<u32> = required
            .iter()
            .filter(|v| !got.contains_key(v))
            .copied()
            .collect();
        missing.sort_unstable();
        if !missing.is_empty() {
            return fail(format!("lost changes: {missing:?}"));
        }
        let mut kept: Vec<u32> = forbidden
            .iter()
            .filter(|v| got.contains_key(v))
            .copied()
            .collect();
        kept.sort_unstable();
        if !kept.is_empty() {
            return fail(format!("removed lines came back: {kept:?}"));
        }
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        let count = |name: &str| {
            let h = header(lang, layout, name);
            lines.iter().filter(|l| **l == h).count()
        };
        for name in &headers_in {
            let n = count(name);
            if n != 1 {
                return fail(format!("entity {name} appears {n} times, expected once"));
            }
        }
        for name in &headers_out {
            if count(name) != 0 {
                return fail(format!("deleted entity {name} is still present"));
            }
        }
        if layout == Layout::Sections {
            // Each section comment once, and every function between
            // them, with the untouched last function after them.
            let [open, end] = SECTIONS;
            let at = |l: &str| lines.iter().position(|x| *x == l);
            let once = |l: &str| lines.iter().filter(|x| **x == l).count() == 1;
            let last = header(lang, layout, SECTIONS_LAST);
            if !once(open) || !once(end) || !once(&last) {
                return fail("a section comment or the last function is not there once".into());
            }
            let (open, end, last) = (at(open), at(end), at(&last));
            if !(open < end && end < last) {
                return fail("section comments out of order".into());
            }
            for name in &headers_in {
                let h = at(&header(lang, layout, name));
                if !(open < h && h < end) {
                    return fail(format!("{name} left its section"));
                }
            }
        }
        if let Some((open, close)) = scope(lang, layout) {
            // Every entity stays inside its `impl`, `mod` or class.
            let raw: Vec<&str> = text.lines().collect();
            let opens: Vec<usize> = (0..raw.len()).filter(|&i| raw[i] == open).collect();
            let [start] = opens[..] else {
                return fail(format!("{open:?} is not there once"));
            };
            let Some(end) = (start + 1..raw.len()).find(|&i| raw[i] == close) else {
                return fail(format!("{open:?} is not closed"));
            };
            for name in &headers_in {
                let h = header(lang, layout, name);
                let inside = (start + 1..end).any(|i| raw[i].trim() == h);
                if !inside {
                    return fail(format!("{name} left {open:?}"));
                }
            }
        }
        None
    };
    match &outcome {
        MergeOutcome::Conflict { .. } => {
            // Never worse than git: a clean line merge that is itself a
            // correct merge must not turn into a conflict. (A clean line
            // merge that duplicates an entity or loses a change is git's
            // false clean merge, and a conflict is better there.)
            if git.is_clean() && must_conflict.is_empty() && wrong(&git.text).is_none() {
                return Err(format!(
                    "WORSE THAN GIT: git's line merge is clean and correct, Yonk conflicts{}\n--- result\n{}",
                    ctx(),
                    outcome.text()
                ));
            }
            if disjoint {
                return Err(format!(
                    "disjoint-entity edits did not merge clean{}\n--- result\n{}",
                    ctx(),
                    outcome.text()
                ));
            }
            Ok(seen)
        }
        // Byte for byte what git's whole-file line merge returns: Yonk is no
        // worse than git here, which is the bar (git may align repeated
        // filler lines across entities differently than a per-entity merge).
        MergeOutcome::Clean(text) if git.is_clean() && *text == git.text => Ok(seen),
        MergeOutcome::Clean(text) => {
            let why = must_conflict.first().cloned().or_else(|| wrong(text));
            match why {
                Some(why) => Err(format!(
                    "FALSE CLEAN MERGE: {why}{}\n--- result\n{text}",
                    ctx()
                )),
                None => Ok(seen),
            }
        }
    }
}

/// The opening and closing line (untrimmed) of the scope every entity of
/// `layout` must stay in, if any.
fn scope(lang: Lang, layout: Layout) -> Option<(&'static str, &'static str)> {
    match (lang, layout) {
        (Lang::Rust, Layout::Methods) => Some(("impl Box {", "}")),
        (Lang::Rust, Layout::Block) => Some(("mod m {", "}")),
        (Lang::Java, Layout::Methods) => Some(("class Box {", "}")),
        (Lang::Java, Layout::Block) => Some(("    static class Inner {", "    }")),
        _ => None,
    }
}

/// Runner config: at least `min_cases` cases (`PROPTEST_CASES` raises it)
/// and a fixed seed so CI is reproducible (`PROPTEST_RNG_SEED` changes it).
fn config(min_cases: u32) -> Config {
    let env = Config::default();
    let rng_seed = match env.rng_seed {
        RngSeed::Random => RngSeed::Fixed(0x534c_4731),
        fixed => fixed,
    };
    Config {
        cases: env.cases.max(min_cases),
        rng_seed,
        failure_persistence: None,
        ..env
    }
}

fn run(lang: Lang, layout: Layout) {
    let mut runner = TestRunner::new(config(CASES));
    let result = runner.run(&spec(), |s| {
        check(lang, layout, &s)
            .map(|_| ())
            .map_err(TestCaseError::fail)
    });
    if let Err(e) = result {
        panic!("{lang:?} {layout:?}: {e}");
    }
}

#[test]
fn rust_functions() {
    run(Lang::Rust, Layout::Functions);
}

#[test]
fn rust_methods() {
    run(Lang::Rust, Layout::Methods);
}

#[test]
fn rust_block() {
    run(Lang::Rust, Layout::Block);
}

#[test]
fn rust_sections() {
    run(Lang::Rust, Layout::Sections);
}

#[test]
fn java_methods() {
    run(Lang::Java, Layout::Methods);
}

#[test]
fn java_block() {
    run(Lang::Java, Layout::Block);
}

/// Pinned regression seeds: each replays [`SEED_CASES`] generated cases
/// from a fixed RNG seed, independent of `PROPTEST_RNG_SEED`. Append the
/// seed of any failure the runs above find (after its fix lands) so it
/// keeps being checked.
const REGRESSION_SEEDS: &[(Lang, Layout, u64)] = &[
    (Lang::Rust, Layout::Functions, 0x534c_4731),
    (Lang::Rust, Layout::Methods, 0x0000_0001),
    (Lang::Rust, Layout::Block, 0x594f_4e4b),
    (Lang::Rust, Layout::Sections, 0x6a79_3600),
    (Lang::Java, Layout::Methods, 0x534c_4731),
    (Lang::Java, Layout::Block, 0x0000_0002),
];

/// Cases replayed per regression seed.
const SEED_CASES: u32 = 32;

/// One line per generated case of `seed`: the spec, Yonk's outcome, and
/// the invariant check's verdict.
fn replay(lang: Lang, layout: Layout, seed: u64) -> Vec<String> {
    use proptest::strategy::ValueTree;
    let mut runner = TestRunner::new(Config {
        cases: SEED_CASES,
        rng_seed: RngSeed::Fixed(seed),
        failure_persistence: None,
        ..Config::default()
    });
    (0..SEED_CASES)
        .map(|_| {
            let s = spec()
                .new_tree(&mut runner)
                .expect("the generator never rejects")
                .current();
            let m = Model::build(&s);
            let merged = merge_files_report(
                Path::new(path(lang)),
                &render(lang, layout, &m.base),
                &render(lang, layout, &m.ours),
                &render(lang, layout, &m.theirs),
                &MergeOptions::default(),
            )
            .map(|r| r.outcome);
            let verdict = check(lang, layout, &s).map(|seen| seen.clean);
            format!("{s:?}\n{merged:?}\n{verdict:?}")
        })
        .collect()
}

#[test]
fn regression_seeds_replay_deterministically() {
    for &(lang, layout, seed) in REGRESSION_SEEDS {
        let first = replay(lang, layout, seed);
        let again = replay(lang, layout, seed);
        assert_eq!(
            first, again,
            "{lang:?} {layout:?} seed {seed:#x} is not deterministic"
        );
        assert_eq!(first.len(), SEED_CASES as usize);
        for (i, case) in first.iter().enumerate() {
            assert!(
                !case.contains("\nErr("),
                "{lang:?} {layout:?} seed {seed:#x} case {i}:\n{case}"
            );
        }
    }
}

/// The properties are not vacuous: the generator reaches the entity merge,
/// produces non-trivial clean merges (entity by entity, or git-identical
/// for the Java nested class, which is one entity), and produces cases that
/// must conflict.
#[test]
fn generator_covers_the_interesting_cases() {
    use proptest::strategy::ValueTree;
    for lang in [Lang::Rust, Lang::Java] {
        for layout in layouts(lang) {
            let mut runner = TestRunner::new(config(CASES));
            let (mut entity, mut entity_clean, mut must) = (0u32, 0u32, 0u32);
            for _ in 0..CASES {
                let s = spec().new_tree(&mut runner).unwrap().current();
                let seen = check(lang, layout, &s).unwrap_or_else(|e| panic!("{e}"));
                if seen.strategy == MergeStrategy::Entity {
                    entity += 1;
                }
                if matches!(
                    seen.strategy,
                    MergeStrategy::Entity | MergeStrategy::GitIdentical
                ) {
                    entity_clean += u32::from(seen.clean);
                }
                must += u32::from(seen.must_conflict);
            }
            let at_least = CASES / 10;
            let stats = format!("{lang:?} {layout:?}: entity {entity}, entity clean {entity_clean}, must conflict {must}");
            eprintln!("{stats}");
            assert!(entity >= at_least, "{stats}");
            assert!(entity_clean >= at_least, "{stats}");
            assert!(must >= at_least, "{stats}");
        }
    }
}

/// The generator's own sanity: every version it renders parses, with each
/// generated entity found by the pack, so the properties above exercise the
/// entity merge and not only the fallback.
#[test]
fn generated_files_parse() {
    use yonk_core::parse::parse_entities;
    let mut runner = TestRunner::new(config(64));
    for lang in [Lang::Rust, Lang::Java] {
        let l = yonk_core::Language::from_path(Path::new(path(lang))).expect("pack registered");
        for layout in layouts(lang) {
            runner
                .run(&spec(), |s| {
                    let m = Model::build(&s);
                    for ents in [&m.base, &m.ours, &m.theirs] {
                        let src = render(lang, layout, ents);
                        let parsed = parse_entities(l, &src);
                        prop_assert!(parsed.is_ok(), "{src}");
                        let names: Vec<String> =
                            parsed.iter().flatten().map(|e| e.name.clone()).collect();
                        for e in ents.iter() {
                            let want = match (lang, layout) {
                                (Lang::Rust, Layout::Functions | Layout::Sections) => {
                                    e.name.clone()
                                }
                                (Lang::Rust, Layout::Methods) => format!("Box.{}", e.name),
                                (Lang::Rust, Layout::Block) => format!("m.{}", e.name),
                                (Lang::Java, Layout::Methods) => format!("Box.{}", e.name),
                                // The nested class is one member entity.
                                (Lang::Java, _) => "Box.Inner".to_owned(),
                            };
                            prop_assert!(names.contains(&want), "{want} not in {names:?}\n{src}");
                        }
                    }
                    Ok(())
                })
                .unwrap();
        }
    }
}

/// A spec with `n` one-line base entities and no edits.
fn plain(n: usize) -> Spec {
    Spec {
        base: vec![vec![false]; n],
        ours: vec![Edit::Keep; n],
        theirs: vec![Edit::Keep; n],
        mirror: vec![false; n],
        ours_adds: vec![],
        theirs_adds: vec![],
        both_adds: vec![],
        ours_move: None,
        theirs_move: None,
    }
}

/// Hand-written shapes per layout: disjoint edits merge clean, and
/// delete-versus-modify and different same-name additions conflict.
#[test]
fn hand_written_shapes_hold() {
    let mut disjoint = plain(3);
    disjoint.ours[0] = Edit::Modify(vec![(0, 0)]);
    disjoint.theirs[2] = Edit::Modify(vec![(1, 0)]);
    disjoint.theirs_adds = vec![(1, 2)];
    let mut del_mod = plain(2);
    del_mod.ours[1] = Edit::Modify(vec![(0, 0)]);
    del_mod.theirs[1] = Edit::Delete;
    let mut both = plain(1);
    both.both_adds = vec![(1, 1, 2, false)];
    for lang in [Lang::Rust, Lang::Java] {
        for layout in layouts(lang) {
            let seen = check(lang, layout, &disjoint).unwrap_or_else(|e| panic!("{e}"));
            assert!(seen.clean, "{lang:?} {layout:?}");
            for spec in [&del_mod, &both] {
                let seen = check(lang, layout, spec).unwrap_or_else(|e| panic!("{e}"));
                assert!(seen.must_conflict && !seen.clean, "{lang:?} {layout:?}");
            }
        }
    }
}

/// Lines that the file repeats. Each side deletes another copy and both write
/// the same new one: the file then holds the line as often in every version,
/// and the merge less often. And ours replaces a copy beside which theirs
/// inserts one more, while ours writes the line elsewhere too: no code moved.
#[test]
fn edits_to_repeated_lines_merge_clean() {
    let mut replaced = plain(4);
    (replaced.base[1], replaced.base[3]) = (vec![true], vec![true]);
    replaced.ours[3] = Edit::Delete;
    replaced.theirs[1] = Edit::Delete;
    replaced.ours[0] = Edit::Modify(vec![(3, 0)]);
    replaced.mirror[0] = true;
    let mut inserted = plain(3);
    inserted.base[1] = vec![false, true, true];
    inserted.ours[1] = Edit::Modify(vec![(0, 1)]);
    inserted.ours[2] = Edit::Modify(vec![(3, 0)]);
    inserted.theirs[1] = Edit::Modify(vec![(3, 1)]);
    for lang in [Lang::Rust, Lang::Java] {
        for layout in layouts(lang) {
            for spec in [&replaced, &inserted] {
                let seen = check(lang, layout, spec).unwrap_or_else(|e| panic!("{e}"));
                assert!(seen.clean, "{lang:?} {layout:?}");
            }
        }
    }
}

/// The checker itself catches a wrong clean merge: a result that drops one
/// side's change must fail, and so must a token that appears twice.
#[test]
fn checker_rejects_a_lost_change() {
    let mut spec = plain(2);
    spec.ours[0] = Edit::Modify(vec![(0, 0)]);
    spec.theirs[1] = Edit::Modify(vec![(0, 0)]);
    let m = Model::build(&spec);
    let ours = tokens(&render(Lang::Rust, Layout::Functions, &m.ours));
    let theirs_new = m.sides[1].1.as_ref().unwrap()[0];
    assert!(!ours.contains_key(&theirs_new));
    assert_eq!(
        tokens("v1 v22 xv3 v4a v5"),
        HashMap::from([(1, 1), (22, 1), (5, 1)])
    );
}

/// Formerly a known false conflict (bead yonk-5w57): a Java nested class
/// without members stayed one entity holding its closing brace, so when
/// one side emptied `Inner` (or filled it from empty) and the other added
/// or changed a member, the units didn't line up and the line merge ran.
/// Its header now stops before its closer, as it does when it has members:
/// each case merges clean and correct, where git's line merge conflicts.
#[test]
fn java_emptied_nested_class_merges_clean() {
    // Theirs deletes Inner's only method; ours adds one before it.
    let mut emptied = plain(1);
    emptied.theirs[0] = Edit::Delete;
    emptied.ours_adds = vec![(0, 1)];
    // Ours empties Inner; theirs adds one after its only method.
    let mut emptied_other_side = plain(1);
    emptied_other_side.ours[0] = Edit::Delete;
    emptied_other_side.theirs_adds = vec![(1, 1)];
    // Base Inner is empty; each side fills it with a different method.
    let mut filled = plain(0);
    filled.ours_adds = vec![(0, 1)];
    filled.theirs_adds = vec![(0, 1)];
    for (what, spec) in [
        ("emptied by theirs", &emptied),
        ("emptied by ours", &emptied_other_side),
        ("filled from empty on both sides", &filled),
    ] {
        let m = Model::build(spec);
        let base = render(Lang::Java, Layout::Block, &m.base);
        let ours = render(Lang::Java, Layout::Block, &m.ours);
        let theirs = render(Lang::Java, Layout::Block, &m.theirs);
        assert!(
            !merge_lines(&base, &ours, &theirs, &Labels::default()).is_clean(),
            "{what}: git's line merge conflicts here"
        );
        for layout in [Layout::Block, Layout::Methods] {
            let seen = check(Lang::Java, layout, spec).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(!seen.must_conflict, "{what} {layout:?}");
            assert!(seen.clean, "{what} {layout:?}: merges clean");
        }
    }
}

/// Formerly a known false conflict (bead yonk-zlce): the Java pack kept a
/// nested `static class Inner` whole, so different edits to its methods
/// conflicted wherever git's line merge did. Its members are entities now:
/// both sides adding a different method first in `Inner` while ours edits
/// `f0` merges clean and correct, where git still conflicts.
#[test]
fn java_nested_class_members_merge_like_top_level_ones() {
    let mut adds = plain(1);
    adds.ours[0] = Edit::Modify(vec![(0, 0)]);
    adds.ours_adds = vec![(0, 1)];
    adds.theirs_adds = vec![(0, 1)];
    let m = Model::build(&adds);
    let base = render(Lang::Java, Layout::Block, &m.base);
    let ours = render(Lang::Java, Layout::Block, &m.ours);
    let theirs = render(Lang::Java, Layout::Block, &m.theirs);
    let git = merge_lines(&base, &ours, &theirs, &Labels::default());
    assert!(!git.is_clean(), "git's line merge conflicts here");
    for layout in [Layout::Block, Layout::Methods] {
        let seen = check(Lang::Java, layout, &adds).unwrap_or_else(|e| panic!("{e}"));
        assert!(!seen.must_conflict, "{layout:?}");
        assert!(seen.clean, "{layout:?}: disjoint member edits merge clean");
    }
}
