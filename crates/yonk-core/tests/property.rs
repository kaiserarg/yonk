//! Property tests that hunt false clean merges (bead yonk-ifd.2).
//!
//! A generator builds a base file of N entities (functions, or methods of one
//! class) in TypeScript, Python or Go, then applies random edits on "ours"
//! and "theirs": keep, delete, or modify body lines; add new entities; move
//! one entity. Every body line carries a token (`v17`) that occurs nowhere
//! else, so the expected content of any correct merge is known line by line.
//!
//! Invariants checked on every case:
//!
//! 1. `merge_files` never errors or panics.
//! 2. A clean merge contains every change from both sides: each line either
//!    side added is present, each base line either side removed is absent,
//!    each line both kept is present, no token or entity header appears
//!    twice, and no conflict markers are left.
//! 3. Edits that touch disjoint entities (at most one side touched each
//!    entity, or both made the identical change) merge clean.
//! 4. Same-entity edits that touch one statement on both sides (both
//!    rewrite or delete it, both insert at one spot, or one inserts next to
//!    a line the other rewrote), delete-versus-modify, and the same name
//!    added on both sides with different bodies are never clean. Edits to
//!    different statements of one entity that git's line merge conflicts
//!    on (adjacent lines) may merge clean (the statement-level merge, bead
//!    yonk-he0h); then the result holds exactly both sides' statements, in
//!    an order both sides agree with.
//!
//! Run more cases locally with `PROPTEST_CASES=5000 cargo test -p yonk-core
//! --test property`.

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

/// Cases per language and layout. The acceptance criterion asks for at
/// least 256 per language; each language runs two layouts.
const CASES: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Ts,
    Py,
    Go,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Top-level functions.
    Functions,
    /// Methods: inside one class for TS and Python, with a receiver for Go.
    Methods,
    /// Keyed top-level statements: `describe('f', function ...)` calls in
    /// TS, `if f:` blocks in Python. Go has no top-level statements.
    Statements,
    /// Functions nested in one top-level `if` block (TS and Python only).
    Block,
    /// Top-level functions between two stand-alone section comments: one
    /// right after an import, one before a fixed last function that no
    /// side touches (see [`render`]).
    Sections,
    /// Repeated calls of one callee, `app.use(function f0(x) {...})`,
    /// merged as units keyed by order (`app.use(…)#1`, TS only).
    Repeated,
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
/// - Only one entity had [`FILLER`] lines, both sides took one out of it, and
///   a side wrote one in another entity: it may have moved the line there,
///   which the other side deleted (merge.rs, `stranded`).
///
/// Every other disjoint case, deletions, moves, and additions before the
/// first entity included, must merge clean. That covers an entity deleted
/// on both sides next to an addition (bead yonk-h7fy): the move detector
/// (merge.rs, `relocated`) takes an addition for the deleted entity renamed
/// only when it holds a line of that entity no other one has, and the
/// generator's additions hold only fresh tokens.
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
    filler_may_have_moved(m)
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

/// A false conflict the engine keeps out of caution: repeated calls
/// (`app.use(...)`) pair by order only while no side added, deleted or
/// moved one; otherwise the group folds back into the code before it, as
/// before bead yonk-uqmq, and may conflict as git does.
fn known_false_conflict(layout: Layout, m: &Model) -> bool {
    let same = |v: &[Ent]| v.iter().map(|e| &e.name).eq(m.base.iter().map(|e| &e.name));
    layout == Layout::Repeated && !(same(&m.ours) && same(&m.theirs))
}

/// The layouts a language supports.
fn path(lang: Lang) -> &'static str {
    match lang {
        Lang::Ts => "gen.ts",
        Lang::Py => "gen.py",
        Lang::Go => "gen.go",
    }
}

/// The header line of an entity, as rendered (trimmed).
fn header(lang: Lang, layout: Layout, name: &str) -> String {
    match (lang, layout) {
        (Lang::Ts, Layout::Functions | Layout::Sections) => {
            format!("function {name}(x: number): number {{")
        }
        (Lang::Ts, Layout::Methods) => format!("{name}(x: number): number {{"),
        (Lang::Py, Layout::Functions | Layout::Sections) => format!("def {name}(x):"),
        (Lang::Py, Layout::Methods) => format!("def {name}(self, x):"),
        (Lang::Ts, Layout::Block) => format!("function {name}(x: number): number {{"),
        (Lang::Py, Layout::Block) => format!("def {name}(x):"),
        (Lang::Go, Layout::Functions | Layout::Block | Layout::Sections) => {
            format!("func {name}(x int) int {{")
        }
        (Lang::Go, Layout::Methods) => format!("func (b *Box) {name}(x int) int {{"),
        (Lang::Ts, Layout::Statements) => {
            format!("describe('{name}', function (x: number): number {{")
        }
        (Lang::Py, Layout::Statements) => format!("if {name}:"),
        (Lang::Ts, Layout::Repeated) => format!("app.use(function {name}(x: number): number {{"),
        (_, Layout::Repeated) => unreachable!("only TS repeats statements here"),
        (Lang::Go, Layout::Statements) => unreachable!("Go has no top-level statements"),
    }
}

/// One entity's source text, without separating blank lines.
fn render_ent(lang: Lang, layout: Layout, e: &Ent) -> String {
    let nested = matches!(layout, Layout::Methods | Layout::Block) && lang != Lang::Go;
    let ind = if nested { "    " } else { "" };
    let (inner, close) = match (lang, layout) {
        (Lang::Ts, Layout::Statements | Layout::Repeated) => ("  ", Some("});")),
        (Lang::Ts | Lang::Go, _) => ("  ", Some("}")),
        (Lang::Py, _) => ("    ", None),
    };
    let mut s = format!("{ind}{}\n", header(lang, layout, &e.name));
    for &v in &e.body {
        let line = match lang {
            _ if v == FILLER => "x = x + 1".to_owned(),
            Lang::Ts => format!("const v{v} = {v};"),
            Lang::Py => format!("v{v} = {v}"),
            Lang::Go => format!("v{v} := {v}"),
        };
        s.push_str(&format!("{ind}{inner}{line}\n"));
    }
    let ret = match (lang, layout) {
        (Lang::Py, Layout::Statements) => "pass",
        (Lang::Ts, _) => "return x;",
        (Lang::Py | Lang::Go, _) => "return x",
    };
    s.push_str(&format!("{ind}{inner}{ret}\n"));
    if let Some(c) = close {
        s.push_str(&format!("{ind}{c}\n"));
    }
    s
}

/// A whole file.
fn render(lang: Lang, layout: Layout, ents: &[Ent]) -> String {
    let sep = if lang == Lang::Py && matches!(layout, Layout::Functions | Layout::Sections) {
        "\n\n"
    } else {
        "\n"
    };
    let body: Vec<String> = ents.iter().map(|e| render_ent(lang, layout, e)).collect();
    let body = body.join(sep);
    match (lang, layout) {
        (Lang::Ts, Layout::Functions) => format!("// generated\n\n{body}"),
        (Lang::Ts, Layout::Methods) => format!("// generated\n\nclass Box {{\n{body}}}\n"),
        (Lang::Py, Layout::Functions) => format!("# generated\n\n\n{body}"),
        // A field first, so the class body is never empty.
        (Lang::Py, Layout::Methods) => {
            format!("# generated\n\n\nclass Box:\n    kind = 0\n\n{body}")
        }
        (Lang::Ts, Layout::Block) => format!("// generated\n\nif (FLAG) {{\n{body}}}\n"),
        // A statement first, so the block is never empty.
        (Lang::Py, Layout::Block) => format!("# generated\n\n\nif FLAG:\n    flag = 0\n\n{body}"),
        (Lang::Go, Layout::Functions | Layout::Block) => format!("package gen\n\n{body}"),
        (Lang::Go, Layout::Methods) => format!("package gen\n\ntype Box struct{{}}\n\n{body}"),
        (Lang::Ts, Layout::Statements | Layout::Repeated) => format!("// generated\n\n{body}"),
        (_, Layout::Repeated) => unreachable!("only TS repeats statements here"),
        (Lang::Py, Layout::Statements) => format!("# generated\n\n{body}"),
        (Lang::Go, Layout::Statements) => unreachable!("Go has no top-level statements"),
        (_, Layout::Sections) => {
            let last = Ent {
                name: SECTIONS_LAST.into(),
                body: vec![FILLER],
            };
            let last = render_ent(lang, Layout::Functions, &last);
            let [open, end] = SECTIONS[match lang {
                Lang::Py => 1,
                _ => 0,
            }];
            match lang {
                Lang::Ts => {
                    format!("import {{ z }} from \"z\";\n\n{open}\n\n{body}\n{end}\n\n{last}")
                }
                Lang::Py => format!("import os\n\n{open}\n\n\n{body}\n\n{end}\n\n\n{last}"),
                Lang::Go => {
                    format!("package gen\n\nimport \"os\"\n\n{open}\n\n{body}\n{end}\n\n{last}")
                }
            }
        }
    }
}

/// The section comments of [`Layout::Sections`] (`//` languages, Python):
/// one after the import, one before [`SECTIONS_LAST`].
const SECTIONS: [[&str; 2]; 2] = [
    ["// ---- section", "// ---- end"],
    ["# ---- section", "# ---- end"],
];

/// The function after the last section comment of [`Layout::Sections`].
const SECTIONS_LAST: &str = "zz";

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

/// The position of the first occurrence of every `v<digits>` token.
fn token_positions(text: &str) -> HashMap<u32, usize> {
    let mut out = HashMap::new();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'v' && (i == 0 || !ident(b[i - 1])) {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && (j == b.len() || !ident(b[j])) {
                if let Ok(n) = text[i + 1..j].parse::<u32>() {
                    out.entry(n).or_insert(i);
                }
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// The hunks of a body edit, with every line a distinct token kept in
/// order: `(base range, inserted tokens)`. `None` if the kept tokens are
/// not in base's order.
fn body_hunks(base: &[u32], side: &[u32]) -> Option<Vec<(usize, usize, Vec<u32>)>> {
    let bs: HashSet<u32> = base.iter().copied().collect();
    let ss: HashSet<u32> = side.iter().copied().collect();
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < base.len() || j < side.len() {
        if i < base.len() && j < side.len() && base[i] == side[j] {
            i += 1;
            j += 1;
            continue;
        }
        let (i0, j0) = (i, j);
        while i < base.len() && !ss.contains(&base[i]) {
            i += 1;
        }
        while j < side.len() && !bs.contains(&side[j]) {
            j += 1;
        }
        if (i, j) == (i0, j0) {
            return None;
        }
        out.push((i0, i, side[j0..j].to_vec()));
    }
    Some(out)
}

/// Labels for [`FILLER`] lines when telling them apart: base's `i`th
/// filler is `BASE_FILLER + i`, a side's new filler `NEW_FILLER + n`
/// (see [`readings`]).
const BASE_FILLER: u32 = 1 << 30;
const NEW_FILLER: u32 = 1 << 29;

/// Base's body with every filler labelled apart.
fn label_base(base: &[u32]) -> Vec<u32> {
    let mut k = 0;
    base.iter()
        .map(|&v| {
            if v == FILLER {
                k += 1;
                BASE_FILLER + k - 1
            } else {
                v
            }
        })
        .collect()
}

/// Length of the longest common subsequence of `a` and `b`.
fn lcs(a: &[u32], b: &[u32]) -> usize {
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diag = 0;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = if x == y { diag + 1 } else { up.max(row[j]) };
            diag = up;
        }
    }
    row[b.len()]
}

/// Every way a line diff may read `side` against `base` (fillers are
/// identical lines, so which base filler a side's filler is, or whether it
/// is a new one, is up to the alignment): `side` with its fillers labelled
/// as in [`label_base`] or as new, for each labelling that keeps base's
/// order and matches as many lines as a longest common subsequence (what
/// any minimal diff matches). Without fillers that is `side` itself, when
/// it keeps base's order.
fn readings(base: &[u32], side: &[u32]) -> Vec<Vec<u32>> {
    let best = lcs(base, side);
    let lb = label_base(base);
    let nb = base.iter().filter(|v| **v == FILLER).count() as u32;
    let mut out = Vec::new();
    // Depth-first over the side's fillers: each is the next unused base
    // filler from `from` on, or a new one.
    fn go(
        side: &[u32],
        at: usize,
        from: u32,
        nb: u32,
        cur: &mut Vec<u32>,
        done: &mut dyn FnMut(&[u32]),
    ) {
        if at == side.len() {
            done(cur);
            return;
        }
        if side[at] != FILLER {
            cur.push(side[at]);
            go(side, at + 1, from, nb, cur, done);
            cur.pop();
            return;
        }
        cur.push(NEW_FILLER + at as u32);
        go(side, at + 1, from, nb, cur, done);
        cur.pop();
        for f in from..nb {
            cur.push(BASE_FILLER + f);
            go(side, at + 1, f + 1, nb, cur, done);
            cur.pop();
        }
    }
    let bs: HashSet<u32> = lb.iter().copied().collect();
    go(side, 0, 0, nb, &mut Vec::new(), &mut |r: &[u32]| {
        let matched = r.iter().filter(|v| bs.contains(v)).count();
        if matched == best && body_hunks(&lb, r).is_some() {
            // A new filler is named by where it sits (after which base
            // line, its rank among new fillers there), so the same
            // insertion on both sides reads as one identical edit.
            let (mut kept, mut rank) = (0u32, 0u32);
            let named = r
                .iter()
                .map(|&v| {
                    if let Some(i) = lb.iter().position(|b| *b == v) {
                        kept = i as u32 + 1;
                        rank = 0;
                        v
                    } else if (NEW_FILLER..BASE_FILLER).contains(&v) {
                        rank += 1;
                        NEW_FILLER + kept * 64 + rank
                    } else {
                        v
                    }
                })
                .collect();
            out.push(named);
        }
    });
    out
}

/// Whether ours' and theirs' edits of one body touch one statement under
/// some reading of the two diffs (see [`readings`] and
/// [`statements_overlap`]). `true` when a side has no reading that keeps
/// base's order (a move).
fn edits_overlap(base: &[u32], ours: &[u32], theirs: &[u32]) -> bool {
    let lb = label_base(base);
    let (ro, rt) = (readings(base, ours), readings(base, theirs));
    if ro.is_empty() || rt.is_empty() {
        return true;
    }
    ro.iter()
        .any(|o| rt.iter().any(|t| statements_overlap(&lb, o, t)))
}

/// Whether ours' and theirs' edits of one body (every line a statement
/// with its own token) touch one statement: both change or delete it
/// (unless identically), both insert at one spot, or one inserts right
/// next to a hunk where the other inserted lines (a rewrite there may be
/// a deletion plus an insertion, so the order is a guess).
fn statements_overlap(base: &[u32], ours: &[u32], theirs: &[u32]) -> bool {
    let (Some(oh), Some(th)) = (body_hunks(base, ours), body_hunks(base, theirs)) else {
        return true;
    };
    oh.iter().any(|a| {
        th.iter().any(|c| {
            if a == c {
                return false;
            }
            let (a0, a1, c0, c1) = (a.0, a.1, c.0, c.1);
            let ins_touches =
                |p: usize, h: &(usize, usize, Vec<u32>)| (p == h.0 || p == h.1) && !h.2.is_empty();
            a0.max(c0) < a1.min(c1)
                || (a0 == a1 && c0 < a0 && a0 < c1)
                || (c0 == c1 && a0 < c0 && c0 < a1)
                || (a0 == a1 && ins_touches(a0, c))
                || (c0 == c1 && ins_touches(c0, a))
        })
    })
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
    // Function expressions passed to `app.use` don't define their name: two
    // `app.use(function c0 ...)` calls are two registrations, not a clash.
    let unnamed;
    let spec = if layout == Layout::Repeated && !spec.both_adds.is_empty() {
        unnamed = Spec {
            both_adds: Vec::new(),
            ..spec.clone()
        };
        &unnamed
    } else {
        spec
    };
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
    let histogram = || {
        let opts = yonk_core::line::MergeOptions {
            diff_algorithm: yonk_core::line::DiffAlgorithm::Histogram,
            ..Default::default()
        };
        let h = yonk_core::line::merge_lines_with_options(
            &base,
            &ours,
            &theirs,
            &Labels::default(),
            &opts,
        );
        if h.is_clean() {
            h.text
        } else {
            String::new()
        }
    };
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
    // Bodies whose statements a clean result must keep in the same order.
    let mut orders: Vec<Vec<u32>> = Vec::new();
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
                    if lm.is_clean() {
                        let merged = tokens(&lm.text);
                        for v in e.body.iter().chain(o).chain(t) {
                            if merged.contains_key(v) {
                                required.insert(*v);
                            } else {
                                forbidden.insert(*v);
                            }
                        }
                    } else {
                        // Git conflicts on adjacent lines. Every line is a
                        // statement; edits that touch one statement on both
                        // sides, under any minimal reading of the diffs
                        // (identical filler lines may align either way),
                        // must conflict.
                        if edits_overlap(&e.body, o, t) {
                            must_conflict
                                .push(format!("{}: overlapping edits on both sides", e.name));
                        }
                        // A clean merge holds exactly both sides' statements.
                        let (os, ts): (HashSet<u32>, HashSet<u32>) =
                            (o.iter().copied().collect(), t.iter().copied().collect());
                        for v in o.iter().chain(t) {
                            if !b.contains(v) {
                                required.insert(*v);
                            }
                        }
                        for v in &b {
                            if os.contains(v) && ts.contains(v) {
                                required.insert(*v);
                            } else {
                                forbidden.insert(*v);
                            }
                        }
                        orders.push(o.clone());
                        orders.push(t.clone());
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
    if ambiguous(&m).is_some() || known_false_conflict(layout, &m) {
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
    match &outcome {
        MergeOutcome::Conflict { .. } => {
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
        // A group the generator resized folds back into plain code, which
        // only git's line merge sees: `git merge`'s histogram result is the
        // bar there, as before bead yonk-uqmq (follow-up filed: it keeps a
        // statement one side moved and edited and the other deleted).
        MergeOutcome::Clean(text) if layout == Layout::Repeated && *text == histogram() => Ok(seen),
        MergeOutcome::Clean(text) => {
            if let Some(why) = must_conflict.first() {
                return Err(format!(
                    "FALSE CLEAN MERGE: {why}{}\n--- result\n{text}",
                    ctx()
                ));
            }
            let fail = |what: String| {
                Err(format!(
                    "FALSE CLEAN MERGE: {what}{}\n--- result\n{text}",
                    ctx()
                ))
            };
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
            let at = token_positions(text);
            for side in &orders {
                let seq: Vec<usize> = side
                    .iter()
                    .filter(|v| **v != FILLER)
                    .filter_map(|v| at.get(v).copied())
                    .collect();
                if seq.windows(2).any(|w| w[0] > w[1]) {
                    return fail(format!("statements out of a side's order: {side:?}"));
                }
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
                let [open, end] = SECTIONS[usize::from(lang == Lang::Py)];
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
            if layout == Layout::Block {
                // Every function stays in the block.
                let lang =
                    yonk_core::Language::from_path(Path::new(path(lang))).ok_or("no language")?;
                let ents = yonk_core::parse::parse_entities(lang, text)
                    .map_err(|e| format!("clean result does not parse: {e}"))?;
                let block = match lang {
                    yonk_core::Language::Python => "if FLAG/",
                    _ => "if (FLAG)/",
                };
                if let Some(e) = ents.iter().find(|e| {
                    e.kind == yonk_core::EntityKind::Function && !e.name.starts_with(block)
                }) {
                    return fail(format!("{} left the block", e.name));
                }
            }
            Ok(seen)
        }
    }
}

/// Runner config: at least [`CASES`] cases (`PROPTEST_CASES` raises it) and
/// a fixed seed so CI is reproducible (`PROPTEST_RNG_SEED` changes it).
fn config(min_cases: u32) -> Config {
    let env = Config::default();
    let rng_seed = match env.rng_seed {
        RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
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
    run_with(lang, layout, config(CASES));
}

fn run_with(lang: Lang, layout: Layout, config: Config) {
    let mut runner = TestRunner::new(config);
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
fn typescript_functions() {
    run(Lang::Ts, Layout::Functions);
}

#[test]
fn typescript_methods() {
    run(Lang::Ts, Layout::Methods);
}

#[test]
fn python_functions() {
    run(Lang::Py, Layout::Functions);
}

#[test]
fn python_methods() {
    run(Lang::Py, Layout::Methods);
}

#[test]
fn typescript_statements() {
    run(Lang::Ts, Layout::Statements);
}

#[test]
fn python_statements() {
    run(Lang::Py, Layout::Statements);
}

#[test]
fn typescript_block() {
    run(Lang::Ts, Layout::Block);
}

#[test]
fn python_block() {
    run(Lang::Py, Layout::Block);
}

#[test]
fn go_functions() {
    run(Lang::Go, Layout::Functions);
}

#[test]
fn go_methods() {
    run(Lang::Go, Layout::Methods);
}

/// Invariants 1, 2 and 4 in full; invariant 3 only where no side added,
/// deleted or moved an entity, since a group whose members change folds
/// back into the code before it (bead yonk-uqmq).
#[test]
fn typescript_repeated_statements() {
    run(Lang::Ts, Layout::Repeated);
}

#[test]
fn typescript_sections() {
    run(Lang::Ts, Layout::Sections);
}

#[test]
fn python_sections() {
    run(Lang::Py, Layout::Sections);
}

#[test]
fn go_sections() {
    run(Lang::Go, Layout::Sections);
}

/// Bead yonk-6d0t: both sides add a function at the end, right before the
/// stand-alone `// ---- end` comment. The comment used to fold into the
/// unit before it, a different one on each side, so the entity merge
/// emitted it twice and fell back to a line merge that conflicted.
#[test]
fn additions_before_a_section_comment_on_both_sides_merge_clean() {
    let mut spec = plain(1);
    spec.ours_adds = vec![(1, 1)];
    spec.theirs_adds = vec![(1, 1)];
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        let seen = check(lang, Layout::Sections, &spec).unwrap();
        assert!(seen.clean, "{lang:?}");
    }
}

/// Invariant 3 next to deletions, moves and a new first entity (bead
/// yonk-jy6): the runs above enforce it in full, apart from the shapes
/// `ambiguous` names. This run adds cases from a second seed, so the shapes
/// that used to conflict keep being hunted beyond the per-language seed.
#[test]
fn disjoint_edits_with_deletions_and_moves_merge_clean() {
    let base = config(CASES);
    let rng_seed = match base.rng_seed {
        RngSeed::Fixed(n) => RngSeed::Fixed(n ^ 0x6a79_3600),
        other => other,
    };
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in layouts(lang) {
            let config = Config {
                rng_seed,
                ..base.clone()
            };
            run_with(lang, layout, config);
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

/// Found by the property tests: ours deletes `f1`, theirs deletes `f0`.
/// The file header used to be folded into `f0`'s unit and move into `f1`'s
/// in theirs, so deleting `f1` read as delete-versus-modify. Fixed with the
/// header unit (bead yonk-x05).
#[test]
fn adjacent_deletions_of_the_first_entities_merge_clean() {
    let mut spec = plain(2);
    spec.ours[1] = Edit::Delete;
    spec.theirs[0] = Edit::Delete;
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        check(lang, Layout::Functions, &spec).unwrap();
    }
}

/// Found by the property tests (bead yonk-x05): both sides add a different
/// function before the first one. The file header used to ride with each
/// addition, so the entity merge emitted it twice, the loose-line guard fell
/// back, and the line merge conflicted. The header is now its own unit.
#[test]
fn additions_before_the_first_entity_on_both_sides_merge_clean() {
    let mut spec = plain(1);
    spec.ours_adds = vec![(0, 1)];
    spec.theirs_adds = vec![(0, 1)];
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        check(lang, Layout::Functions, &spec).unwrap();
    }
}

/// Found by the property tests (bead yonk-74b): theirs deletes the only
/// method of a class, ours adds a method after it. The emptied TS class used
/// to keep its closer in the header unit, so the new method landed outside
/// the class and the merge fell back to a line conflict.
#[test]
fn method_added_next_to_a_deleted_method_merges_clean() {
    let mut spec = plain(1);
    spec.theirs[0] = Edit::Delete;
    spec.ours_adds = vec![(1, 1)];
    for lang in [Lang::Ts, Lang::Py] {
        check(lang, Layout::Methods, &spec).unwrap();
    }
}

/// Found by the property tests (bead yonk-wpj): one side adds or deletes an
/// entity right before one the other side deletes. Blank lines go to the
/// unit after them, so the deleted entity's leading blank lines changed on
/// the first side and the deletion read as delete-versus-modify.
#[test]
fn deletion_next_to_an_addition_or_deletion_merges_clean() {
    // Ours adds an entity before f1, theirs deletes f1.
    let mut add = plain(2);
    add.ours_adds = vec![(1, 2)];
    add.theirs[1] = Edit::Delete;
    // Ours deletes f1, theirs deletes f2, which follows it.
    let mut del = plain(3);
    del.ours[1] = Edit::Delete;
    del.theirs[2] = Edit::Delete;
    // Theirs adds a method before the class's only one, ours deletes it.
    let mut first = plain(1);
    first.theirs_adds = vec![(0, 1)];
    first.ours[0] = Edit::Delete;
    // The same with the sides swapped (bead yonk-bhjs).
    let mut swapped = plain(1);
    swapped.ours_adds = vec![(0, 1)];
    swapped.theirs[0] = Edit::Delete;
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in [Layout::Functions, Layout::Methods] {
            for spec in [&add, &del] {
                check(lang, layout, spec).unwrap();
            }
        }
        check(lang, Layout::Methods, &first).unwrap();
        check(lang, Layout::Methods, &swapped).unwrap();
    }
    // An entity added before the only top-level function one side deletes:
    // a changed first entity is no false conflict (bead yonk-bhjs).
    check(Lang::Ts, Layout::Functions, &first).unwrap();
    check(Lang::Ts, Layout::Functions, &swapped).unwrap();
}

/// Found by the property tests once invariant 3 ran in full (bead
/// yonk-jy6): each side deletes a different method, emptying the class; or
/// both delete one entity while one side keeps a similar one; or one side
/// empties a block the other adds a function to. All merge clean, Python's
/// `if FLAG:` block included, though it parses as one statement once it
/// holds no function (bead yonk-uxc9; merge.rs, `unkey_emptied_blocks`).
#[test]
fn emptied_scopes_and_shared_deletions_merge_clean() {
    let mut halves = plain(2);
    halves.ours[1] = Edit::Delete;
    halves.theirs[0] = Edit::Delete;
    let mut kept = plain(3);
    kept.base[0] = vec![false, false, false, true];
    kept.base[1] = vec![true];
    kept.ours[0] = Edit::Delete;
    kept.ours[1] = Edit::Delete;
    kept.theirs[0] = Edit::Delete;
    let mut emptied = plain(1);
    emptied.ours[0] = Edit::Delete;
    emptied.theirs_adds = vec![(0, 1)];
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in layouts(lang) {
            for spec in [&halves, &kept, &emptied] {
                let m = Model::build(spec);
                assert!(ambiguous(&m).is_none(), "{lang:?} {layout:?}");
                if !known_false_conflict(layout, &m) {
                    let seen = check(lang, layout, spec).unwrap();
                    assert!(seen.clean, "{lang:?} {layout:?} {spec:?}");
                }
            }
        }
    }
}

/// The shapes `ambiguous` leaves out of invariant 3, and that the merge of
/// each is still no false clean merge.
#[test]
fn ambiguous_shapes_are_named_and_never_merge_wrong() {
    // Ours swaps f0 and f1, theirs deletes f1.
    let mut swap = plain(3);
    swap.ours_move = Some((0, 1));
    swap.theirs[1] = Edit::Delete;
    for (spec, want) in [(&swap, "moved past f1")] {
        let m = Model::build(spec);
        let why = ambiguous(&m).unwrap_or_default();
        assert!(why.contains(want), "{why}");
        for lang in [Lang::Ts, Lang::Py, Lang::Go] {
            for layout in layouts(lang) {
                check(lang, layout, spec).unwrap();
            }
        }
    }
    // Both sides take the only filler line out of f1. Theirs writes one in f0.
    let mut filler = plain(3);
    filler.base[1] = vec![true];
    filler.ours[1] = Edit::Modify(vec![(0, 0)]);
    filler.mirror[1] = true;
    filler.theirs[0] = Edit::Modify(vec![(3, 0)]);
    let why = ambiguous(&Model::build(&filler)).unwrap_or_default();
    assert!(why.contains("only f1 had"), "{why}");
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in layouts(lang) {
            check(lang, layout, &filler).unwrap();
        }
    }
    // Not when another function has such a line too, or nobody writes one.
    let mut two = filler.clone();
    two.base[2] = vec![true];
    assert_eq!(ambiguous(&Model::build(&two)), None);
    filler.theirs[0] = Edit::Keep;
    assert_eq!(ambiguous(&Model::build(&filler)), None);
    // A move that passes nothing the other side deleted is in scope.
    let mut far = plain(3);
    far.ours_move = Some((0, 1));
    far.theirs[2] = Edit::Delete;
    let m = Model::build(&far);
    assert_eq!(passed(&m.base, &m.ours, "f0"), vec!["f1".to_owned()]);
    assert_eq!(ambiguous(&m), None);
}

/// A line that two functions have, which each side deletes one of, and both
/// sides write it in a third one: every version holds it twice, the merge
/// once. That is no lost line.
#[test]
fn a_repeated_line_deleted_twice_and_written_once_merges_clean() {
    let mut spec = plain(4);
    (spec.base[1], spec.base[2]) = (vec![true], vec![true]);
    spec.ours[2] = Edit::Delete;
    spec.theirs[1] = Edit::Delete;
    spec.ours[3] = Edit::Modify(vec![(3, 0)]);
    spec.mirror[3] = true;
    assert_eq!(ambiguous(&Model::build(&spec)), None);
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in layouts(lang) {
            if layout == Layout::Repeated {
                continue;
            }
            let seen = check(lang, layout, &spec).unwrap_or_else(|e| panic!("{e}"));
            assert!(seen.clean, "{lang:?} {layout:?}");
        }
    }
}

/// Found by the property tests (bead yonk-h7fy): both sides delete `f2`
/// and one side adds a function. With a one-line body, `f2` and the new
/// function share the header's shape and `return x`, which read as `f2`
/// renamed and edited (a move against a delete) and conflicted. In the
/// statements layout, a delete-versus-modify of `f2` merged clean when the
/// side that deleted it added its lines elsewhere (a filler line in `f1`,
/// `return x;` in a new statement): that read as the statement rewritten.
#[test]
fn shared_deletion_next_to_an_addition_merges_clean() {
    // Both delete f2, theirs adds b0.
    let mut renamed = plain(3);
    renamed.ours[2] = Edit::Delete;
    renamed.theirs[2] = Edit::Delete;
    renamed.theirs_adds = vec![(1, 1)];
    // The same with filler bodies, and ours adding too.
    let mut filler = renamed.clone();
    filler.base[2] = vec![true];
    filler.ours_adds = vec![(0, 2)];
    for spec in [&renamed, &filler] {
        let m = Model::build(spec);
        assert_eq!(ambiguous(&m), None);
        for lang in [Lang::Ts, Lang::Py, Lang::Go] {
            for layout in layouts(lang) {
                if known_false_conflict(layout, &m) {
                    continue;
                }
                let seen = check(lang, layout, spec).unwrap();
                assert!(seen.clean, "{lang:?} {layout:?}");
            }
        }
    }
    // Ours adds a line to f2, theirs deletes it, moves a filler into f1 and
    // adds b0: never clean.
    let mut spec = plain(3);
    spec.base[2] = vec![true];
    spec.ours[2] = Edit::Modify(vec![(1, 19)]);
    spec.theirs[1] = Edit::Modify(vec![(3, 29)]);
    spec.theirs[2] = Edit::Delete;
    spec.theirs_adds = vec![(47, 1)];
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in layouts(lang) {
            let seen = check(lang, layout, &spec).unwrap();
            assert!(seen.must_conflict && !seen.clean, "{lang:?} {layout:?}");
        }
    }
}

/// Delete-versus-modify still conflicts when the modifying side also
/// changed the entity's leading blank lines (bead yonk-wpj).
#[test]
fn deletion_versus_modify_next_to_an_addition_conflicts() {
    let mut spec = plain(2);
    spec.ours_adds = vec![(1, 1)];
    spec.ours[1] = Edit::Modify(vec![(0, 0)]);
    spec.theirs[1] = Edit::Delete;
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in [Layout::Functions, Layout::Methods] {
            let seen = check(lang, layout, &spec).unwrap();
            assert!(seen.must_conflict && !seen.clean, "{lang:?} {layout:?}");
        }
    }
}

/// Found by the property tests (bead yonk-3ap6): one side deletes the only
/// method of a class, the other adds a method before it, so the old first
/// method gains a blank line in front of it. That blank line is no edit
/// against the delete. `deletion_next_to_an_addition_or_deletion_merges_clean`
/// covers theirs adding; this is the mirror, with ours adding.
#[test]
fn method_added_before_a_method_the_other_side_deletes_merges_clean() {
    let mut spec = plain(1);
    spec.theirs[0] = Edit::Delete;
    spec.ours_adds = vec![(0, 1)];
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        let seen = check(lang, Layout::Methods, &spec).unwrap();
        assert!(seen.clean, "{lang:?}");
    }
}

/// The layouts `lang` renders: Go has no top-level `if`.
fn layouts(lang: Lang) -> Vec<Layout> {
    match lang {
        Lang::Go => vec![Layout::Functions, Layout::Methods, Layout::Sections],
        Lang::Ts | Lang::Py => vec![
            Layout::Functions,
            Layout::Methods,
            Layout::Block,
            Layout::Statements,
            Layout::Sections,
        ]
        .into_iter()
        .chain((lang == Lang::Ts).then_some(Layout::Repeated))
        .collect(),
    }
}

/// The properties are not vacuous: the generator reaches the entity merge,
/// produces clean entity merges, and produces cases that must conflict.
#[test]
fn generator_covers_the_interesting_cases() {
    use proptest::strategy::ValueTree;
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in layouts(lang) {
            let mut runner = TestRunner::new(config(CASES));
            let (mut entity, mut entity_clean, mut must) = (0u32, 0u32, 0u32);
            for _ in 0..CASES {
                let s = spec().new_tree(&mut runner).unwrap().current();
                let seen = check(lang, layout, &s).unwrap();
                if seen.strategy == MergeStrategy::Entity {
                    entity += 1;
                    entity_clean += u32::from(seen.clean);
                }
                must += u32::from(seen.must_conflict);
            }
            let at_least = CASES / 10;
            let stats = format!("{lang:?} {layout:?}: entity {entity}, entity clean {entity_clean}, must conflict {must}");
            eprintln!("{stats}");
            assert!(entity >= at_least, "{stats}");
            // A repeated group the generator resizes folds back, so the
            // clean merges there are git's; `merge::groups`' own property
            // test covers clean entity merges with groups kept.
            if layout != Layout::Repeated {
                assert!(entity_clean >= at_least, "{stats}");
            }
            assert!(must >= at_least, "{stats}");
        }
    }
}

/// The generator's own sanity: every version it renders parses, so the
/// properties above exercise the entity merge and not only the fallback.
#[test]
fn generated_files_parse() {
    use yonk_core::parse::parse_entities;
    use yonk_core::Language;
    let mut runner = TestRunner::new(config(64));
    for (lang, l) in [
        (Lang::Ts, Language::TypeScript),
        (Lang::Py, Language::Python),
        (Lang::Go, Language::Go),
    ] {
        for layout in layouts(lang) {
            runner
                .run(&spec(), |s| {
                    let m = Model::build(&s);
                    for ents in [&m.base, &m.ours, &m.theirs] {
                        let src = render(lang, layout, ents);
                        let parsed = parse_entities(l, &src);
                        prop_assert!(parsed.is_ok(), "{src}");
                        // Statements are their own entities, not folded.
                        if layout == Layout::Statements {
                            let n = parsed
                                .iter()
                                .flatten()
                                .filter(|e| e.kind == yonk_core::EntityKind::Statement)
                                .count();
                            prop_assert_eq!(n, ents.len(), "{}", src);
                        }
                    }
                    Ok(())
                })
                .unwrap();
        }
    }
}

/// The checker itself catches a wrong clean merge: a result that drops one
/// side's change must fail invariant 2.
#[test]
fn checker_rejects_a_lost_change() {
    let mut spec = plain(2);
    spec.ours[0] = Edit::Modify(vec![(0, 0)]);
    spec.theirs[1] = Edit::Modify(vec![(0, 0)]);
    assert!(check(Lang::Ts, Layout::Functions, &spec).is_ok());
    let m = Model::build(&spec);
    let got = tokens(&render(Lang::Ts, Layout::Functions, &m.ours));
    // Ours alone lacks theirs' new line: a merge returning it would be wrong.
    let theirs_new = m.sides[1].1.as_ref().unwrap()[0];
    assert!(!got.contains_key(&theirs_new));
    assert_eq!(
        tokens("v1 v22 xv3 v4a v5"),
        HashMap::from([(1, 1), (22, 1), (5, 1)])
    );
}

// ---------------------------------------------------------------------------
// Object and dict literals merged key by key (bead yonk-slg.23).
//
// A base literal of N plain keys; each side keeps, deletes or changes each
// base key and adds keys anywhere among its own (fresh keys, or a key the
// other side adds too, with the same value or another). A clean merge must
// hold every key either side added and every change, each key once; a key
// changed on both sides differently, deleted on one and changed on the other,
// or added on both with different values is never clean.

/// One literal entry: key and value token.
type Entry = (String, u32);

#[derive(Debug, Clone)]
struct KeySpec {
    /// Per base key, per side: 0 keep, 1 delete, 2 change.
    edits: Vec<(u8, u8)>,
    /// Additions per side: `(position, shared key index or none, same value)`.
    ours_adds: Vec<(u8, Option<u8>, bool)>,
    theirs_adds: Vec<(u8, Option<u8>, bool)>,
    inline: bool,
    trailing_comma: bool,
}

fn key_spec() -> impl Strategy<Value = KeySpec> {
    let edit = prop_oneof![5 => Just(0u8), 1 => Just(1u8), 3 => Just(2u8)];
    let add = (
        any::<u8>(),
        prop::option::weighted(0.3, 0u8..2),
        any::<bool>(),
    );
    (
        prop::collection::vec((edit.clone(), edit), 0..6),
        prop::collection::vec(add.clone(), 0..4),
        prop::collection::vec(add, 0..4),
        prop::bool::weighted(0.25),
        any::<bool>(),
    )
        .prop_map(|(edits, oa, ta, inline, trailing_comma)| KeySpec {
            edits,
            ours_adds: oa,
            theirs_adds: ta,
            inline,
            trailing_comma,
        })
}

fn render_literal(lang: Lang, entries: &[Entry], inline: bool, trailing_comma: bool) -> String {
    let entry = |(k, v): &Entry| match lang {
        Lang::Py => format!("\"{k}\": v{v}"),
        _ => format!("{k}: v{v}"),
    };
    let body: Vec<String> = entries.iter().map(entry).collect();
    let inner = if body.is_empty() {
        String::new()
    } else if inline {
        format!(" {} ", body.join(", "))
    } else {
        let indent = if lang == Lang::Py { "    " } else { "  " };
        let comma = if trailing_comma { "," } else { "" };
        format!("\n{indent}{}{comma}\n", body.join(&format!(",\n{indent}")))
    };
    match lang {
        Lang::Py => format!("TABLE = {{{inner}}}\n"),
        _ => format!("export const table = {{{inner}}};\n"),
    }
}

/// The entries of a clean merged literal, as `key -> values`.
fn parse_literal(text: &str) -> HashMap<String, Vec<u32>> {
    let open = text.find('{').map_or(0, |i| i + 1);
    let close = text.rfind('}').unwrap_or(text.len());
    let mut out: HashMap<String, Vec<u32>> = HashMap::new();
    for piece in text[open..close.max(open)].split([',', '\n']) {
        let piece = piece.trim();
        if let Some((k, v)) = piece.split_once(':') {
            let k = k.trim().trim_matches('"').to_owned();
            let v = v.trim().trim_start_matches('v').parse().unwrap_or(u32::MAX);
            out.entry(k).or_default().push(v);
        }
    }
    out
}

/// Checks one case; `Ok(true)` when the merge came out clean.
fn check_keys(lang: Lang, s: &KeySpec) -> Result<bool, String> {
    let mut next = 1000u32;
    let mut fresh = || {
        next += 1;
        next
    };
    let base: Vec<Entry> = (0..s.edits.len())
        .map(|i| (format!("k{i}"), i as u32 + 1))
        .collect();
    // Per key, the expected result: Some(Some(v)) present with v,
    // Some(None) absent, None a conflict.
    let mut want: HashMap<String, Option<Option<u32>>> = HashMap::new();
    let side = |pick: fn(&(u8, u8)) -> u8, fresh: &mut dyn FnMut() -> u32| -> Vec<Option<u32>> {
        base.iter()
            .zip(&s.edits)
            .map(|((_, v), e)| match pick(e) {
                0 => Some(*v),
                1 => None,
                _ => Some(fresh()),
            })
            .collect()
    };
    let o_vals = side(|e| e.0, &mut fresh);
    let t_vals = side(|e| e.1, &mut fresh);
    for (i, (k, v)) in base.iter().enumerate() {
        let (o, t, b) = (o_vals[i], t_vals[i], Some(*v));
        let w = if o == t || t == b {
            Some(o)
        } else if o == b {
            Some(t)
        } else {
            None
        };
        want.insert(k.clone(), w);
    }
    let mut ours: Vec<Entry> = base
        .iter()
        .zip(&o_vals)
        .filter_map(|((k, _), v)| v.map(|v| (k.clone(), v)))
        .collect();
    let mut theirs: Vec<Entry> = base
        .iter()
        .zip(&t_vals)
        .filter_map(|((k, _), v)| v.map(|v| (k.clone(), v)))
        .collect();
    // Shared keys: value per side.
    let shared_value: Vec<u32> = (0..2).map(|_| fresh()).collect();
    let mut added: HashMap<String, (Option<u32>, Option<u32>)> = HashMap::new();
    for (adds, list, ours_side, tag) in [
        (&s.ours_adds, &mut ours, true, "o"),
        (&s.theirs_adds, &mut theirs, false, "t"),
    ] {
        for (n, &(pos, shared, same)) in adds.iter().enumerate() {
            let (k, v) = match shared {
                Some(m) => {
                    let k = format!("s{m}");
                    if list.iter().any(|(x, _)| *x == k) {
                        continue;
                    }
                    let v = if same || ours_side {
                        shared_value[m as usize]
                    } else {
                        fresh()
                    };
                    (k, v)
                }
                None => (format!("{tag}{n}"), fresh()),
            };
            let at = pos as usize % (list.len() + 1);
            list.insert(at, (k.clone(), v));
            let e = added.entry(k).or_default();
            if ours_side {
                e.0 = Some(v);
            } else {
                e.1 = Some(v);
            }
        }
    }
    for (k, (o, t)) in &added {
        let w = match (o, t) {
            (Some(o), Some(t)) if o != t => None,
            _ => Some(o.or(*t)),
        };
        want.insert(k.clone(), w);
    }
    let (b, o, t) = (
        render_literal(lang, &base, s.inline, s.trailing_comma),
        render_literal(lang, &ours, s.inline, s.trailing_comma),
        render_literal(lang, &theirs, s.inline, s.trailing_comma),
    );
    let r = merge_files_report(Path::new(path(lang)), &b, &o, &t, &MergeOptions::default())
        .map_err(|e| format!("error: {e}"))?;
    let MergeOutcome::Clean(merged) = &r.outcome else {
        return Ok(false);
    };
    let ctx = || format!("\nbase:\n{b}\nours:\n{o}\ntheirs:\n{t}\nmerged:\n{merged}");
    if merged.contains("<<<<<<<") || merged.contains(">>>>>>>") {
        return Err(format!("clean merge with markers{}", ctx()));
    }
    let got = parse_literal(merged);
    for (k, w) in &want {
        let Some(w) = w else {
            return Err(format!("{k} conflicts but the merge is clean{}", ctx()));
        };
        let have = got.get(k).map(Vec::as_slice).unwrap_or(&[]);
        match w {
            Some(v) if have != [*v] => {
                return Err(format!("{k} should be v{v} once, got {have:?}{}", ctx()))
            }
            None if !have.is_empty() => {
                return Err(format!("{k} was deleted, got {have:?}{}", ctx()))
            }
            _ => {}
        }
    }
    if let Some(k) = got.keys().find(|k| !want.contains_key(*k)) {
        return Err(format!("unexpected key {k}{}", ctx()));
    }
    Ok(true)
}

fn run_keys(lang: Lang) {
    let mut runner = TestRunner::new(config(CASES));
    let (clean, total) = (std::cell::Cell::new(0u32), std::cell::Cell::new(0u32));
    let result = runner.run(&key_spec(), |s| {
        let was_clean = check_keys(lang, &s).map_err(TestCaseError::fail)?;
        total.set(total.get() + 1);
        clean.set(clean.get() + u32::from(was_clean));
        Ok(())
    });
    if let Err(e) = result {
        panic!("{lang:?} object keys: {e}");
    }
    // The generator must reach clean merges, not only conflicts.
    assert!(
        clean.get() * 4 >= total.get(),
        "{lang:?}: only {} of {} cases merged clean",
        clean.get(),
        total.get()
    );
}

#[test]
fn object_keys_never_lose_an_added_key_typescript() {
    run_keys(Lang::Ts);
}

#[test]
fn object_keys_never_lose_an_added_key_python() {
    run_keys(Lang::Py);
}

/// Measures how many disjoint cases conflict (false conflicts), per language
/// and layout, without failing. Not a gate: run with `--ignored
/// --nocapture` to track the rate (`PROPTEST_CASES` sets the sample size).
#[test]
#[ignore = "measurement, not a gate"]
fn false_conflict_rate() {
    use proptest::strategy::ValueTree;
    let cases = Config::default().cases.max(CASES);
    let (mut all, mut total, mut all_inner) = (0u32, 0u32, 0u32);
    for lang in [Lang::Ts, Lang::Py, Lang::Go] {
        for layout in [Layout::Functions, Layout::Methods] {
            let mut runner = TestRunner::new(config(CASES));
            // `inner`: false conflicts where neither side changed which
            // entity comes first (the file header rides with it).
            let (mut n, mut inner) = (0u32, 0u32);
            for _ in 0..cases {
                let s = spec().new_tree(&mut runner).unwrap().current();
                if let Err(e) = check(lang, layout, &s) {
                    assert!(e.starts_with("disjoint-entity"), "{e}");
                    n += 1;
                    let m = Model::build(&s);
                    let first = |v: &[Ent]| v.first().map(|e| e.name.clone());
                    if first(&m.ours) == first(&m.base) && first(&m.theirs) == first(&m.base) {
                        inner += 1;
                    }
                    if std::env::var_os("YONK_SHOW_FALSE_CONFLICTS").is_some() {
                        eprintln!("{lang:?} {layout:?}: {e}\n=====");
                    }
                }
            }
            eprintln!("{lang:?} {layout:?}: {n}/{cases} false conflicts ({inner} with the first entity unchanged)");
            all += n;
            all_inner += inner;
            total += cases;
        }
    }
    eprintln!("total: {all}/{total} false conflicts ({all_inner} with the first entity unchanged)");
}

/// Whether a definition starts right after the end of another one, with no
/// blank line between (`}` then `f1(...)`), or a blank line opens a block
/// (`{` or `:` then a blank line). The generated code never does either.
fn blank_lines_off(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    lines.windows(2).any(|w| {
        let (prev, cur) = (w[0].trim_end(), w[1].trim_start());
        let opener = prev.ends_with('{') || prev.ends_with(':');
        let starts_def = ["function ", "def ", "func ", "describe(", "it(", "test("]
            .iter()
            .any(|k| cur.starts_with(k))
            || (cur.starts_with(['f', 'a', 'b'])
                && cur[1..].starts_with(|c: char| c.is_ascii_digit()));
        (starts_def && !prev.is_empty() && !opener && !prev.trim_start().starts_with("//"))
            || (opener && cur.is_empty())
    })
}

/// Bead yonk-bpqq: when both sides delete an entity and add others, the
/// units around the deletion keep the blank lines of their new position. A
/// unit that came first in its class on one side (no blank line before it)
/// and now follows a sibling gets one; one that now opens its class loses
/// it. Cosmetic, but a clean merge should read like either side.
#[test]
fn shared_deletion_keeps_blank_lines_between_members() {
    let mut runner = TestRunner::new(config(CASES));
    let result = runner.run(&(spec(), any::<u8>()), |(mut s, k)| {
        // Every case deletes one entity on both sides.
        let k = usize::from(k) % s.base.len();
        s.ours[k] = Edit::Delete;
        s.theirs[k] = Edit::Delete;
        s.mirror[k] = false;
        let m = Model::build(&s);
        for lang in [Lang::Ts, Lang::Py, Lang::Go] {
            for layout in layouts(lang) {
                let [base, ours, theirs] =
                    [&m.base, &m.ours, &m.theirs].map(|v| render(lang, layout, v));
                if [&base, &ours, &theirs].iter().any(|t| blank_lines_off(t)) {
                    continue;
                }
                let report = merge_files_report(
                    Path::new(path(lang)),
                    &base,
                    &ours,
                    &theirs,
                    &MergeOptions::default(),
                )
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
                if let MergeOutcome::Clean(text) = &report.outcome {
                    if blank_lines_off(text) {
                        return Err(TestCaseError::fail(format!(
                            "{lang:?} {layout:?}\n--- base\n{base}--- ours\n{ours}--- theirs\n{theirs}--- merged\n{text}"
                        )));
                    }
                }
            }
        }
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}
