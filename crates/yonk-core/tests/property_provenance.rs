//! Merge provenance (`provenance.rs`) names the side each entity really came
//! from: the decisions of a traced merge are checked against an independent
//! model of what each side did to each function, and against the merged text.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use yonk_core::{
    merge::{merge_files_report, merge_files_traced, MergeOptions, MergeReport, MergeStrategy},
    provenance::{
        file_provenance, Decision, EntityProvenance, FileProvenance, Note, Trace, NOTE_VERSION,
    },
};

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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lang {
    Ts,
    Py,
    Go,
}
use Lang::*;
const LANGS: [Lang; 3] = [Ts, Py, Go];

impl Lang {
    fn path(self) -> &'static str {
        match self {
            Ts => "gen.ts",
            Py => "gen.py",
            Go => "gen.go",
        }
    }

    /// The start of the declaration of `name`, which no other text contains.
    fn declaration(self, name: &str) -> String {
        match self {
            Ts => format!("function {name}("),
            Py => format!("def {name}("),
            Go => format!("func {name}("),
        }
    }
}

const LINES: usize = 4;

/// A function; `body` holds the value each of its lines assigns.
#[derive(Clone, Debug, PartialEq)]
struct Func {
    name: String,
    id: usize,
    body: [usize; LINES],
}

impl Func {
    fn new(prefix: char, n: usize, id: usize) -> Func {
        Func {
            name: format!("{prefix}{n}"),
            id,
            body: [0, 1, 2, 3].map(|line| id * 100 + line),
        }
    }

    fn set(mut self, line: usize, variant: usize) -> Func {
        self.body[line] = self.id * 100 + 10 * (variant + 1) + line;
        self
    }

    /// The exact code, with its last newline and no blank lines around it.
    fn code(&self, lang: Lang) -> String {
        let mut s = lang.declaration(&self.name);
        s += if lang == Py { "):\n" } else { ") {\n" };
        for (line, value) in self.body.iter().enumerate() {
            let var = format!("x{}_{line}", self.id);
            s += &match lang {
                Ts => format!("  const {var} = {value};\n"),
                Py => format!("    {var} = {value}\n"),
                Go => format!("\t{var} := {value}\n"),
            };
        }
        if lang != Py {
            s += "}\n";
        }
        s
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Keep,
    Edit { line: usize, variant: usize },
    Delete,
}

#[derive(Clone, Debug)]
struct Side {
    /// What the side does to each base function (the extra ones are unused).
    ops: Vec<Op>,
    /// The functions `a0..` it adds: before which base function, and with
    /// which of two bodies.
    adds: Vec<Option<(usize, usize)>>,
}

#[derive(Clone, Debug)]
struct Case {
    functions: usize,
    /// Start TS and Python files with an import (Go has its package clause).
    header: bool,
    sides: [Side; 2],
}

const MAX_FUNCTIONS: usize = 6;

fn side() -> impl Strategy<Value = Side> {
    let op = prop_oneof![
        5 => Just(Op::Keep),
        2 => (0..LINES, 0usize..2).prop_map(|(line, variant)| Op::Edit { line, variant }),
        1 => Just(Op::Delete),
    ];
    let add = prop_oneof![
        5 => Just(None),
        1 => (0..=MAX_FUNCTIONS, 0usize..2).prop_map(Some),
    ];
    (
        prop::collection::vec(op, MAX_FUNCTIONS),
        prop::collection::vec(add, 4),
    )
        .prop_map(|(ops, adds)| Side { ops, adds })
}

fn cases() -> impl Strategy<Value = Case> {
    (1..=MAX_FUNCTIONS, any::<bool>(), side(), side()).prop_map(|(functions, header, o, t)| Case {
        functions,
        header,
        sides: [o, t],
    })
}

impl Case {
    /// The functions of base, ours and theirs, in file order.
    fn versions(&self) -> [Vec<Func>; 3] {
        let base: Vec<_> = (0..self.functions).map(|i| Func::new('f', i, i)).collect();
        let [ours, theirs] = self.sides.each_ref().map(|side| {
            let mut out = Vec::new();
            for slot in 0..=self.functions {
                for (n, add) in side.adds.iter().enumerate() {
                    if let Some((at, variant)) = *add {
                        if at.min(self.functions) == slot {
                            out.push(Func::new('a', n, 10 + n).set(1, variant));
                        }
                    }
                }
                let Some(f) = base.get(slot) else { continue };
                match side.ops[slot] {
                    Op::Keep => out.push(f.clone()),
                    Op::Edit { line, variant } => out.push(f.clone().set(line, variant)),
                    Op::Delete => (),
                }
            }
            out
        });
        [base, ours, theirs]
    }

    fn render(&self, lang: Lang, functions: &[Func]) -> String {
        let gap = if lang == Py { "\n\n" } else { "\n" };
        let header = match lang {
            Ts if self.header => Some("import { z } from \"z\";\n"),
            Py if self.header => Some("import os\n"),
            Go => Some("package p\n"),
            _ => None,
        };
        header
            .map(str::to_owned)
            .into_iter()
            .chain(functions.iter().map(|f| f.code(lang)))
            .collect::<Vec<_>>()
            .join(gap)
    }

    fn texts(&self, lang: Lang) -> [String; 3] {
        self.versions().map(|v| self.render(lang, &v))
    }
}

/// One function in base, ours and theirs.
type Versions = [Option<Func>; 3];

/// Every function of any version, by name.
fn model(versions: &[Vec<Func>; 3]) -> BTreeMap<String, Versions> {
    let mut out: BTreeMap<String, Versions> = BTreeMap::new();
    for (k, version) in versions.iter().enumerate() {
        for f in version {
            out.entry(f.name.clone()).or_default()[k] = Some(f.clone());
        }
    }
    out
}

/// The function both sides' line edits combine to (`Some(None)`: deleted), or
/// `None` when the sides clash.
fn combined([b, o, t]: &Versions) -> Option<Option<Func>> {
    if o == t {
        return Some(o.clone());
    }
    let (Some(b), Some(o), Some(t)) = (b, o, t) else {
        return None;
    };
    let mut out = b.clone();
    for line in 0..LINES {
        let [b, o, t] = [b, o, t].map(|f| f.body[line]);
        out.body[line] = match (o == b, t == b) {
            (true, _) => t,
            (_, true) => o,
            _ if o == t => o,
            _ => return None,
        };
    }
    Some(Some(out))
}

/// Functions that may share a conflict block with a neighbour. In TS and
/// Python, a function one side deleted and the other edited conflicts as one
/// block that also takes in the changed units around it, up to the nearest
/// unchanged ones (`merge/deleted_parent.rs`), while the trace is told only
/// about the deleted function: a neighbour just one side touched is recorded
/// as kept though it lies inside the block.
fn swept(case: &Case, lang: Lang, versions: &[Vec<Func>; 3]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if lang == Go {
        return out;
    }
    let find = |v: &[Func], name: &str| v.iter().position(|f| f.name == name);
    let base = &versions[0];
    // A function's unit is its code and the blank lines before it, which only
    // the first function of a file without a header lacks.
    let unchanged = |f: &Func| {
        let units = versions.each_ref().map(|v| {
            let at = find(v, &f.name)?;
            Some((&v[at], at == 0 && !case.header))
        });
        units[0] == units[1] && units[0] == units[2]
    };
    for (i, f) in base.iter().enumerate() {
        let [o, t] = [1, 2].map(|k| find(&versions[k], &f.name).map(|at| &versions[k][at]));
        let clash = matches!((o, t), (Some(kept), None) | (None, Some(kept)) if kept != f);
        if !clash {
            continue;
        }
        let before = base[..i].iter().rfind(|f| unchanged(f));
        let after = base[i + 1..].iter().find(|f| unchanged(f));
        for v in versions {
            let at = |f: &Func| find(v, &f.name);
            let from = before.and_then(at).map_or(0, |at| at + 1);
            let to = after.and_then(at).unwrap_or(v.len());
            out.extend(v[from..to].iter().map(|f| f.name.clone()));
        }
    }
    out
}

/// `text` with every conflict block resolved to ours, or to theirs.
fn pick(text: &str, ours: bool) -> String {
    let mut out = String::new();
    // The section of a block the line is in: ours (`true`) or theirs.
    let mut section = None;
    for line in text.split_inclusive('\n') {
        match line.get(..7) {
            Some("<<<<<<<") => section = Some(true),
            Some("=======") => section = Some(false),
            Some(">>>>>>>") => section = None,
            _ if section.map_or(true, |s| s == ours) => out += line,
            _ => (),
        }
    }
    out
}

fn merge(
    lang: Lang,
    [b, o, t]: [&str; 3],
) -> Result<(MergeReport, Trace, FileProvenance), TestCaseError> {
    let (path, opts) = (Path::new(lang.path()), MergeOptions::default());
    let mut trace = Trace::default();
    let report = merge_files_traced(path, b, o, t, &opts, Some(&mut trace))
        .map_err(|e| TestCaseError::fail(e.to_string()))?;
    // Tracing changes nothing: not the text, nor the rest of the report.
    let plain =
        merge_files_report(path, b, o, t, &opts).map_err(|e| TestCaseError::fail(e.to_string()))?;
    prop_assert_eq!(&plain, &report);
    let file = file_provenance(lang.path(), &report, trace.clone(), o == b);
    Ok((report, trace, file))
}

/// What holds for every merge, whatever its input.
fn check_any(
    report: &MergeReport,
    trace: &Trace,
    file: &FileProvenance,
    ours_unchanged: bool,
    ctx: &str,
) -> Result<(), TestCaseError> {
    let conflicts = report.outcome.conflicts();
    prop_assert_eq!(file.conflicts, conflicts, "{}", ctx);
    prop_assert_eq!(
        conflicts > 0,
        file.decision == Decision::Conflict,
        "{}",
        ctx
    );
    match report.strategy {
        MergeStrategy::Line(_) => {
            prop_assert!(
                conflicts > 0 || file.decision == Decision::LinePreferred,
                "{ctx}"
            );
        }
        MergeStrategy::Trivial => {
            let want = if ours_unchanged {
                Decision::Theirs
            } else {
                Decision::Ours
            };
            prop_assert_eq!(file.decision, want, "{}", ctx);
        }
        MergeStrategy::Entity | MergeStrategy::GitIdentical => {
            prop_assert_eq!(&file.entities, &trace.entities, "{}", ctx);
            prop_assert!(
                conflicts > 0
                    || file
                        .entities
                        .iter()
                        .all(|e| e.decision != Decision::Conflict),
                "{ctx}"
            );
            return round_trip(vec![file.clone()]);
        }
    }
    prop_assert!(
        trace.entities.is_empty() && file.entities.is_empty(),
        "{ctx}"
    );
    round_trip(vec![file.clone()])
}

fn round_trip(files: Vec<FileProvenance>) -> Result<(), TestCaseError> {
    let note = Note {
        version: NOTE_VERSION,
        files,
    };
    let text = note.to_json();
    let parsed = Note::parse(&text).map_err(|e| TestCaseError::fail(format!("{e}\n{text}")))?;
    prop_assert_eq!(parsed, note);
    Ok(())
}

/// The merged text holds `want` once and no other version of it, or, when it
/// was deleted, none at all.
fn holds(
    lang: Lang,
    merged: &str,
    name: &str,
    want: Option<&Func>,
    ctx: &str,
) -> Result<(), TestCaseError> {
    let copies = merged.matches(&lang.declaration(name)).count();
    prop_assert_eq!(copies, usize::from(want.is_some()), "{}: {}", name, ctx);
    if let Some(f) = want {
        let exact = merged.matches(&f.code(lang)).count();
        prop_assert_eq!(exact, 1, "{}: {}", name, ctx);
    }
    Ok(())
}

fn check_sides(case: &Case, lang: Lang) -> Result<(), TestCaseError> {
    let texts = case.texts(lang);
    let [b, o, t] = texts.each_ref().map(String::as_str);
    let (report, trace, file) = merge(lang, [b, o, t])?;
    let merged = report.outcome.text();
    let ctx = format!("{file:#?}\nbase\n{b}\nours\n{o}\ntheirs\n{t}\nmerged\n{merged}");
    check_any(&report, &trace, &file, o == b, &ctx)?;
    if !by_entity(&report) {
        return Ok(());
    }

    let versions = case.versions();
    let swept = swept(case, lang, &versions);
    let mut touched = model(&versions);
    touched.retain(|_, [b, o, t]| o != b || t != b);
    let mut names: Vec<&str> = file.entities.iter().map(|e| e.name.as_str()).collect();
    names.sort_unstable();
    let want: Vec<&str> = touched.keys().map(String::as_str).collect();
    prop_assert_eq!(names, want, "{}", ctx);

    for e in &file.entities {
        let sides = &touched[&e.name];
        let [b, o, t] = sides;
        prop_assert_eq!(&e.kind, "function", "{}", ctx);
        for (side, name) in [(o, &e.ours), (t, &e.theirs)] {
            let want = match (b, side) {
                (None, None) => "absent",
                (None, _) => "added",
                (_, None) => "deleted",
                _ if b == side => "unchanged",
                _ => "modified",
            };
            prop_assert_eq!(name, want, "{}: {}", e.name, ctx);
        }
        let result = match e.decision {
            Decision::Ours => {
                prop_assert!(o != b && t == b, "{}: {ctx}", e.name);
                o.clone()
            }
            Decision::Theirs => {
                prop_assert!(o == b && t != b, "{}: {ctx}", e.name);
                t.clone()
            }
            Decision::Combined => {
                prop_assert!(o != b && t != b, "{}: {ctx}", e.name);
                let both = combined(sides);
                // Two clashing edits in a neighbour's block: also recorded
                // as combined, for the reason given at `swept`.
                let edits = b.is_some() && o.is_some() && t.is_some();
                prop_assert!(
                    both.is_some() || (edits && swept.contains(&e.name)),
                    "{} clashes: {ctx}",
                    e.name
                );
                both.flatten()
            }
            Decision::Conflict => {
                // Both sides added the same function, first in a file without
                // a header on one side only: the merge conflicts on the blank
                // line before it (`merge.rs`), and the trace rightly says so.
                let first = |k: usize| versions[k].first().is_some_and(|f| f.name == e.name);
                let blank_line = lang != Go && !case.header && b.is_none() && first(1) != first(2);
                prop_assert!(o != b && t != b, "{}: {ctx}", e.name);
                prop_assert!(o != t || blank_line, "{}: {ctx}", e.name);
                continue;
            }
            Decision::LinePreferred => {
                return Err(TestCaseError::fail(format!("{}: {ctx}", e.name)));
            }
        };
        let exact = holds(lang, merged, &e.name, result.as_ref(), &ctx);
        if exact.is_ok() || !swept.contains(&e.name) {
            exact?;
            continue;
        }
        // In a neighbour's block, taking a side named by the decision gives
        // that side's exact code.
        if e.decision != Decision::Theirs {
            holds(lang, &pick(merged, true), &e.name, o.as_ref(), &ctx)?;
        }
        if e.decision != Decision::Ours {
            holds(lang, &pick(merged, false), &e.name, t.as_ref(), &ctx)?;
        }
    }
    Ok(())
}

fn by_entity(report: &MergeReport) -> bool {
    matches!(
        report.strategy,
        MergeStrategy::Entity | MergeStrategy::GitIdentical
    )
}

/// Cut `text` at a character boundary and put garbage there.
fn damage(text: &str, at: usize, garbage: &str, truncate: bool) -> String {
    let mut at = at % (text.len() + 1);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let rest = if truncate { "" } else { &text[at..] };
    format!("{}{garbage}{rest}", &text[..at])
}

/// Text that JSON has to escape, or that could end a line of the pending file.
fn text() -> impl Strategy<Value = String> {
    "[a-z/.\"\\\\\n\r\t{}:,é✓\u{2028}\u{0} ]{0,12}"
}

fn decision() -> impl Strategy<Value = Decision> {
    prop::sample::select(vec![
        Decision::Ours,
        Decision::Theirs,
        Decision::Combined,
        Decision::LinePreferred,
        Decision::Conflict,
    ])
}

fn record(
    path: impl Strategy<Value = String>,
    head: impl Strategy<Value = Option<String>>,
    theirs: impl Strategy<Value = Vec<String>>,
    head_log: impl Strategy<Value = Option<u64>>,
) -> impl Strategy<Value = FileProvenance> {
    let entity = (text(), text(), decision(), text(), text()).prop_map(
        |(kind, name, decision, ours, theirs)| EntityProvenance {
            kind,
            name,
            decision,
            ours,
            theirs,
        },
    );
    (
        path,
        text(),
        decision(),
        0usize..4,
        prop::collection::vec(entity, 0..4),
        head,
        (theirs, head_log),
    )
        .prop_map(
            |(path, strategy, decision, conflicts, entities, head, (theirs, head_log))| {
                FileProvenance {
                path,
                strategy,
                decision,
                conflicts,
                entities,
                head,
                theirs,
                kept_ours: false,
                head_log,
            }},
        )
}

const PARENT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MERGED: [&str; 2] = [
    "cccccccccccccccccccccccccccccccccccccccc",
    "dddddddddddddddddddddddddddddddddddddddd",
];
/// `HEAD`'s reflog: a merge that ran after its first entry was undone by the
/// second, and one that ran after that is concluded by the third.
const LOG: &[u8] = b"old\nreset\ncommit\n";
const UNDONE: u64 = 4;
const CONCLUDED: u64 = 10;

/// One line of the pending file.
#[derive(Clone, Debug)]
enum Line {
    Whole(FileProvenance),
    /// A record cut short: only a part of its line was written.
    Torn(FileProvenance, usize),
    Blank(&'static str),
}

fn pending() -> impl Strategy<Value = Vec<Line>> {
    let rec = || {
        record(
            prop::sample::select(vec!["a.py", "b \"q\".ts", "é\n.go"]).prop_map(str::to_owned),
            prop::sample::select(vec![Some(PARENT), Some(OTHER), None])
                .prop_map(|h| h.map(str::to_owned)),
            prop::sample::subsequence(vec![MERGED[0], MERGED[1], OTHER], 0..=3)
                .prop_map(|t| t.into_iter().map(str::to_owned).collect()),
            prop::sample::select(vec![Some(UNDONE), Some(CONCLUDED), None]),
        )
    };
    let line = prop_oneof![
        4 => rec().prop_map(Line::Whole),
        2 => (rec(), any::<usize>()).prop_map(|(r, at)| Line::Torn(r, at)),
        1 => prop::sample::select(vec!["", "  ", "\t"]).prop_map(Line::Blank),
    ];
    prop::collection::vec(line, 0..10)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn names_the_right_side(case in cases()) {
        for lang in LANGS {
            check_sides(&case, lang)?;
        }
    }

    #[test]
    fn damaged_inputs_never_panic(
        case in cases(),
        damage_at in prop::collection::vec(
            (
                0usize..10_000,
                prop::sample::select(vec!["", "\"", "/*", "{", "é", "\r\n"]),
                any::<bool>(),
            ),
            3,
        ),
    ) {
        for lang in LANGS {
            let texts = case.texts(lang);
            let broken = [0, 1, 2].map(|k| {
                let (at, garbage, truncate) = damage_at[k];
                damage(&texts[k], at, garbage, truncate)
            });
            // Each one damaged alone, then all three.
            for only in [Some(0), Some(1), Some(2), None] {
                let srcs = [0, 1, 2].map(|k| {
                    let hit = only.map_or(true, |j| j == k);
                    if hit { broken[k].as_str() } else { texts[k].as_str() }
                });
                let (report, trace, file) = merge(lang, srcs)?;
                let ctx = format!("{srcs:#?}\n{report:#?}\n{file:#?}");
                check_any(&report, &trace, &file, srcs[1] == srcs[0], &ctx)?;
            }
        }
    }

    #[test]
    fn notes_round_trip(files in prop::collection::vec(
        record(
            text(),
            prop::option::of(text()),
            prop::collection::vec(text(), 0..3),
            prop::option::of(any::<u64>()),
        ),
        0..5,
    )) {
        round_trip(files)?;
    }

    #[test]
    fn pending_keeps_only_this_merge(lines in pending()) {
        let mut text = String::new();
        let mut want: BTreeMap<String, FileProvenance> = BTreeMap::new();
        for line in &lines {
            match line {
                Line::Whole(r) => {
                    text += &serde_json::to_string(r).unwrap();
                    let aborted = r.theirs.iter().any(|t| t == OTHER);
                    let undone = r.head_log == Some(UNDONE);
                    if r.head.as_deref() != Some(OTHER) && !aborted && !undone {
                        let bare = FileProvenance {
                            head: None,
                            theirs: vec![],
                            head_log: None,
                            ..r.clone()
                        };
                        want.insert(r.path.clone(), bare);
                    }
                }
                Line::Torn(r, at) => {
                    let whole = serde_json::to_string(r).unwrap();
                    let mut at = at % whole.len();
                    while !whole.is_char_boundary(at) {
                        at -= 1;
                    }
                    text += &whole[..at];
                }
                Line::Blank(s) => text += s,
            }
            text.push('\n');
        }
        let want = (!want.is_empty()).then(|| Note {
            version: NOTE_VERSION,
            files: want.into_values().collect(),
        });
        let got = Note::from_pending(&text, PARENT, &MERGED, LOG);
        prop_assert_eq!(got, want, "{}", text);
    }
}

/// What the generated merges reached, for one language.
#[derive(Debug, Default)]
struct Reached {
    by_entity: usize,
    ours: usize,
    theirs: usize,
    combined: usize,
    conflict: usize,
    /// Decisions other than a conflict checked against the merged text as it
    /// is, not [`swept`] into a neighbour's block.
    exact: usize,
    deleted: usize,
    added: usize,
    /// No header, and a side deleted the first function or added one before
    /// it: only the blank lines before an untouched function changed.
    blank_only: usize,
}

#[test]
fn generator_reaches_provenance() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let mut reached = LANGS.map(|_| Reached::default());
    for _ in 0..256 {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        let versions = case.versions();
        // Untouched functions that are first in one version and not in another.
        let shifted = model(&versions).iter().any(|(name, [b, o, t])| {
            let first: BTreeSet<bool> = versions
                .iter()
                .map(|v| v.first().is_some_and(|f| &f.name == name))
                .collect();
            b == o && b == t && first.len() == 2
        });
        for (lang, r) in LANGS.into_iter().zip(&mut reached) {
            let texts = case.texts(lang);
            let (report, _, file) = merge(lang, texts.each_ref().map(String::as_str)).unwrap();
            if !by_entity(&report) {
                continue;
            }
            r.by_entity += 1;
            r.blank_only += usize::from(shifted && !case.header && lang != Go);
            let swept = swept(&case, lang, &versions);
            for e in &file.entities {
                r.exact +=
                    usize::from(e.decision != Decision::Conflict && !swept.contains(&e.name));
                match e.decision {
                    Decision::Ours => r.ours += 1,
                    Decision::Theirs => r.theirs += 1,
                    Decision::Combined => r.combined += 1,
                    Decision::Conflict => r.conflict += 1,
                    Decision::LinePreferred => (),
                }
                if matches!(e.decision, Decision::Ours | Decision::Theirs) {
                    let change = [&e.ours, &e.theirs];
                    r.deleted += usize::from(change.iter().any(|c| *c == "deleted"));
                    r.added += usize::from(change.iter().any(|c| *c == "added"));
                }
            }
        }
    }
    eprintln!("{reached:#?}");
    // About half of what the fixed seed reaches.
    for (lang, r) in LANGS.into_iter().zip(&reached) {
        for (what, count, least) in [
            ("merged by entity", r.by_entity, 90),
            ("ours", r.ours, 130),
            ("theirs", r.theirs, 140),
            ("combined", r.combined, 37),
            ("conflict", r.conflict, 45),
            ("exact text", r.exact, 240),
            ("one-sided delete", r.deleted, 55),
            ("one-sided add", r.added, 110),
            (
                "blank lines only",
                r.blank_only,
                if lang == Go { 0 } else { 10 },
            ),
        ] {
            assert!(count >= least, "{lang:?} {what}: {count} < {least}");
        }
    }
}
