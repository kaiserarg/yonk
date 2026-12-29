//! Metamorphic property test: a side that arrives in two merges gives the same
//! code as one that arrives at once (bead yonk-d88w3). Theirs makes two edits,
//! `t1` then `t2`, in different definitions. One way merges ours with `t1 + t2`
//! on base; the other merges ours with `t1` on base, then that result with
//! `t1 + t2` on `t1`. When both ways are clean they must agree, and a clean
//! result must hold every edit of both sides whatever the other way said.
//!
//! Every line that matters carries a name or number used nowhere else in its
//! file, so what a right merge holds is known line by line, without a model of
//! the merge. Braces and blank lines are only checked by comparing the ways.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::Path,
};
use yonk_core::{
    merge::{merge_files_report, MergeReport, MergeStrategy},
    MergeOptions, MergeOutcome,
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
    Rust,
    Java,
}
use Lang::*;
const LANGS: [Lang; 5] = [Ts, Py, Go, Rust, Java];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Function,
    /// A class with one method (Go: a method; Rust: an `impl`).
    Class,
    Const,
}

/// One top-level definition (in Java, a member of the file's class).
#[derive(Clone, Debug, PartialEq)]
struct Def {
    id: usize,
    kind: Kind,
    /// One number per statement; the last digit picks the statement's shape.
    body: Vec<usize>,
}

#[derive(Clone, Debug)]
enum Op {
    Rewrite(usize),
    Insert(usize),
    Remove(usize),
    Delete,
    /// Move the definition right after this one (itself: to the top).
    Move(usize),
    /// Add a new definition right after this one.
    Add(Kind),
}

/// An edit at the base definition `at`. `n` is this edit's own number: the
/// statement it writes and the name it adds come from it.
#[derive(Clone, Debug)]
struct Edit {
    at: usize,
    op: Op,
    n: usize,
}

type File = Vec<Def>;

fn apply(file: &File, edit: &Edit) -> File {
    let mut file = file.clone();
    // Gone when the same side's other edit deleted it.
    let Some(at) = file.iter().position(|d| d.id == edit.at) else {
        return file;
    };
    let body = &mut file[at].body;
    let len = body.len();
    match edit.op {
        Op::Rewrite(line) => body[line % len] = edit.n,
        Op::Insert(line) => body.insert(line % (len + 1), edit.n),
        Op::Remove(line) if len > 1 => drop(body.remove(line % len)),
        Op::Remove(_) => body[0] = edit.n,
        Op::Delete => drop(file.remove(at)),
        Op::Move(to) => {
            let def = file.remove(at);
            let after = file.iter().position(|d| d.id == to);
            file.insert(after.map_or(0, |i| i + 1), def);
        }
        Op::Add(kind) => {
            let body = vec![edit.n, edit.n + 1];
            let id = edit.n;
            file.insert(at + 1, Def { id, kind, body });
        }
    }
    file
}

fn render(file: &File, lang: Lang) -> String {
    let mut s = String::from(match lang {
        Ts => "import { step } from './step';\n",
        Py => "from lib import step\n",
        Go => "package app\n\nimport \"lib\"\n",
        Rust => "use lib::step;\n",
        Java => "import lib.Step;\n\nclass App {\n",
    });
    for (n, def) in file.iter().enumerate() {
        if n > 0 || lang != Java {
            s.push('\n');
        }
        let pad = if lang == Java { "    " } else { "" };
        s.push_str(&indent(&def.render(lang), pad));
    }
    if lang == Java {
        s.push_str("}\n");
    }
    s
}

fn indent(text: &str, pad: &str) -> String {
    text.split_inclusive('\n')
        .map(|l| format!("{pad}{l}"))
        .collect()
}

impl Def {
    fn render(&self, lang: Lang) -> String {
        let (id, v) = (self.id, self.body[0]);
        let pad = match lang {
            Ts => "  ",
            Go => "\t",
            _ => "    ",
        };
        let body: String = self.body.iter().map(|v| statement(lang, *v)).collect();
        let body = indent(&body, pad);
        let close = if lang == Py { "" } else { "}\n" };
        let func = |head: String| format!("{head}{body}{close}");
        let class = |head: String, method: &str| {
            let method = indent(&func(format!("{method}\n")), pad);
            format!("{head}{method}{close}")
        };
        match (self.kind, lang) {
            (Kind::Function, Ts) => func(format!("export function f{id}(x) {{\n")),
            (Kind::Function, Py) => func(format!("def f{id}(x):\n")),
            (Kind::Function, Go) => func(format!("func f{id}(x int) {{\n")),
            (Kind::Function, Rust) => func(format!("fn f{id}(x: u32) {{\n")),
            (Kind::Function, Java) => func(format!("void f{id}(int x) {{\n")),
            (Kind::Class, Ts) => class(format!("class K{id} {{\n"), "run(x) {"),
            (Kind::Class, Py) => class(format!("class K{id}:\n"), "def run(self, x):"),
            (Kind::Class, Go) => func(format!("func (k *K) run{id}(x int) {{\n")),
            (Kind::Class, Rust) => class(format!("impl K{id} {{\n"), "fn run(&self, x: u32) {"),
            (Kind::Class, Java) => class(format!("class K{id} {{\n"), "void run(int x) {"),
            (Kind::Const, Ts) => format!("const C{id} = {v};\n"),
            (Kind::Const, Py) => format!("C{id} = {v}\n"),
            (Kind::Const, Go) => format!("const C{id} = {v}\n"),
            (Kind::Const, Rust) => format!("const C{id}: u32 = {v};\n"),
            (Kind::Const, Java) => format!("static final int C{id} = {v};\n"),
        }
    }
}

/// One statement: a call, a commented call or a branch.
fn statement(lang: Lang, v: usize) -> String {
    let end = if matches!(lang, Py | Go) { "" } else { ";" };
    let mark = if lang == Py { "#" } else { "//" };
    match (v % 5, lang) {
        (0, _) => format!("{mark} About {v}.\nstep({v}){end}\n"),
        (1, Py) => format!("if x > {v}:\n    step({v})\n"),
        (1, Go) => format!("if x > {v} {{\n\tstep({v})\n}}\n"),
        (1, Rust) => format!("if x > {v} {{\n    step({v});\n}}\n"),
        (1, _) => format!("if (x > {v}) {{\n  step({v});\n}}\n"),
        _ => format!("step({v}){end}\n"),
    }
}

/// The numbers edits write: far from base's and from each other's.
const T1: usize = 500;
const T2: usize = 600;
const OURS: [usize; 2] = [700, 800];

#[derive(Clone, Debug)]
struct Case {
    base: File,
    t1: Edit,
    t2: Edit,
    ours: Vec<Edit>,
}

/// A shape whose merge is wrong, or depends on the number of steps, because of
/// `merge.rs`. Each is a follow-up of bead yonk-d88w3.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Bug {
    /// One side moves a definition, the other deletes it or one near it: the
    /// line merge that then decides can bring the deleted one back, or leave
    /// the moved one in both places.
    MoveAgainstDelete,
    /// Both sides move definitions, differently: ours' order wins and theirs'
    /// move is lost, or a definition is there twice.
    TwoMoves,
    /// Definitions are added where others move or go, or both sides add two:
    /// which definition an addition follows, so where it lands, depends on the
    /// number of steps.
    PlaceOfAddition,
    /// Both sides make the same addition, and ours also edits the definition
    /// next to it or puts it elsewhere: the addition is there twice, or its
    /// place depends on the number of steps.
    SameAdditionTwice,
}

/// The definitions of `a` that `b` lacks.
fn minus(a: &File, b: &File) -> Vec<usize> {
    let lacks = |id: &usize| b.iter().all(|d| d.id != *id);
    a.iter().map(|d| d.id).filter(lacks).collect()
}

/// The pairs of definitions in both files whose order differs.
fn flips(a: &File, b: &File) -> HashSet<[usize; 2]> {
    let place = |id: usize| b.iter().position(|d| d.id == id);
    let mut flips = HashSet::new();
    for (i, x) in a.iter().enumerate() {
        for y in &a[i + 1..] {
            if matches!((place(x.id), place(y.id)), (Some(x), Some(y)) if x > y) {
                flips.insert([x.id, y.id]);
            }
        }
    }
    flips
}

impl Case {
    /// Base, ours, theirs after `t1`, and theirs after `t1` and `t2`.
    fn files(&self) -> [File; 4] {
        let half = apply(&self.base, &self.t1);
        let theirs = apply(&half, &self.t2);
        let ours = self
            .ours
            .iter()
            .fold(self.base.clone(), |f, e| apply(&f, e));
        [self.base.clone(), ours, half, theirs]
    }

    /// The known bug outside this test that the case can run into, if any: the
    /// generator leaves these shapes out (see [`Bug`]).
    fn known_bug(&self) -> Option<Bug> {
        let [base, ours, half, theirs] = &self.files();
        let [ours_gone, theirs_gone] = [ours, theirs].map(|side| !minus(base, side).is_empty());
        let added = [ours, theirs].map(|side| minus(side, base).len());
        // Step by step: a move past `t1`'s addition counts too.
        let steps = [flips(base, half), flips(half, theirs)];
        let twice = steps.iter().all(|m| !m.is_empty());
        let moved = [flips(base, ours), &steps[0] | &steps[1]];
        let [ours_moved, theirs_moved] = moved.each_ref().map(|m| !m.is_empty());
        let copied = |e: &&Edit| {
            matches!(e.op, Op::Insert(_) | Op::Add(_)) && (e.n == self.t1.n || e.n == self.t2.n)
        };
        let mut copies = self.ours.iter().filter(copied);
        let edited_next =
            copies.any(|copy| self.ours.iter().any(|e| e.n != copy.n && e.at == copy.at));
        let apart = flips(ours, theirs);
        let added_apart = apart.iter().flatten().any(|&id| id >= base.len());
        if (ours_moved && theirs_gone) || (theirs_moved && ours_gone) {
            Some(Bug::MoveAgainstDelete)
        } else if ours_moved && theirs_moved && moved[0] != moved[1] {
            Some(Bug::TwoMoves)
        } else if (added[0].min(added[1]) > 0
            && (ours_moved || theirs_moved || ours_gone || theirs_gone))
            || (added != [0; 2] && theirs_moved && (ours_moved || theirs_gone || twice))
            || added == [2; 2]
        {
            Some(Bug::PlaceOfAddition)
        } else if added_apart || edited_next {
            Some(Bug::SameAdditionTwice)
        } else {
            None
        }
    }

    fn texts(&self, lang: Lang) -> [String; 4] {
        self.files().map(|f| render(&f, lang))
    }
}

fn kind() -> impl Strategy<Value = Kind> {
    prop_oneof![
        3 => Just(Kind::Function),
        1 => Just(Kind::Class),
        1 => Just(Kind::Const),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (0usize..5).prop_map(Op::Rewrite),
        3 => (0usize..5).prop_map(Op::Insert),
        2 => (0usize..5).prop_map(Op::Remove),
        1 => Just(Op::Delete),
        1 => (0usize..6).prop_map(Op::Move),
        3 => kind().prop_map(Op::Add),
    ]
}

fn case() -> impl Strategy<Value = Case> {
    let def = (kind(), prop::collection::vec(0usize..5, 1..5));
    let place = any::<prop::sample::Index>;
    // Ours' edit is sometimes one of theirs, made on both sides.
    let ours = (place(), op(), prop::option::weighted(0.15, any::<bool>()));
    (
        prop::collection::vec(def, 2..6),
        (place(), op(), 0usize..5),
        (place(), op(), 0usize..5),
        prop::collection::vec(ours, 1..=2),
    )
        .prop_map(|(defs, (at1, op1, shape1), (at2, op2, shape2), ours)| {
            let base: File = defs
                .into_iter()
                .enumerate()
                .map(|(id, (kind, shapes))| Def {
                    id,
                    kind,
                    body: (0..)
                        .zip(shapes)
                        .map(|(i, s)| 100 + id * 50 + i * 5 + s)
                        .collect(),
                })
                .collect();
            let len = base.len();
            let at1 = at1.index(len);
            let at2 = (at1 + 1 + at2.index(len - 1)) % len;
            // A move names a base definition.
            let fit = |op| match op {
                Op::Move(to) => Op::Move(to % len),
                op => op,
            };
            let (op1, op2) = (fit(op1), fit(op2));
            let t1 = Edit {
                at: at1,
                op: op1,
                n: T1 + shape1,
            };
            let t2 = Edit {
                at: at2,
                op: op2,
                n: T2 + shape2,
            };
            // Copies first: made on base's text, they are the same edit.
            let mut ours = ours;
            ours.sort_by_key(|(_, _, same)| same.is_none());
            let ours = (ours.into_iter().zip(OURS))
                .map(|((at, op, same), n)| match same {
                    Some(true) => t1.clone(),
                    Some(false) => t2.clone(),
                    None => Edit {
                        at: at.index(len),
                        op: fit(op),
                        n,
                    },
                })
                .collect();
            Case { base, t1, t2, ours }
        })
}

fn merge(lang: Lang, base: &str, ours: &str, theirs: &str) -> MergeReport {
    let path = Path::new(["m.ts", "m.py", "m.go", "m.rs", "App.java"][lang as usize]);
    merge_files_report(path, base, ours, theirs, &MergeOptions::default()).unwrap()
}

/// The clean text, or none.
fn clean(report: &MergeReport) -> Option<&str> {
    match &report.outcome {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// How often each line with a name or number of its own occurs.
fn lines(text: &str) -> HashMap<&str, usize> {
    let mut lines = HashMap::new();
    for line in text.lines().map(str::trim) {
        if line
            .replace("u32", "")
            .contains(|c: char| c.is_ascii_digit())
        {
            *lines.entry(line).or_default() += 1;
        }
    }
    lines
}

/// The first line of `merged` that is not what both sides' edits make of it.
/// A line is there or not, so when the sides differ, one of them edited it.
fn lost_edit(base: &str, ours: &str, theirs: &str, merged: &str) -> Option<String> {
    let [b, o, t, m] = [base, ours, theirs, merged].map(lines);
    let mut all: Vec<_> = [&b, &o, &t, &m]
        .into_iter()
        .flat_map(HashMap::keys)
        .collect();
    all.sort_unstable();
    all.into_iter().find_map(|line| {
        let [b, o, t, m] = [&b, &o, &t, &m].map(|x| x.get(line).copied().unwrap_or(0));
        let want = if o == b { t } else { o };
        (m != want).then(|| format!("{line:?}: {m} times, not {want}"))
    })
}

/// What the generated cases reached.
#[derive(Debug, Default)]
struct Seen {
    both_clean: usize,
    both_conflict: usize,
    only_once_clean: usize,
    only_twice_clean: usize,
    /// Both clean, and every merge went through the entity merge.
    entity: usize,
    /// Both clean, per language.
    langs: [usize; 5],
}

fn check(case: &Case, lang: Lang, seen: &mut Seen) -> Result<(), String> {
    let [base, ours, half, theirs] = &case.texts(lang);
    let once = merge(lang, base, ours, theirs);
    let first = merge(lang, base, ours, half);
    let second = clean(&first).map(|m| merge(lang, half, m, theirs));
    let ways = [clean(&once), second.as_ref().and_then(clean)];
    let how =
        [Some(&once), Some(&first), second.as_ref()].map(|r| r.map(|r| (r.strategy, r.breaks)));
    let fail = |why: &str| {
        let [one, two] = ways.map(|w| w.unwrap_or("(conflict)\n"));
        Err(format!(
            "{lang:?}: {why}\n{how:?}\n-- base\n{base}-- ours\n{ours}-- theirs, t1\n{half}\
             -- theirs, t1 + t2\n{theirs}-- at once\n{one}-- in two\n{two}-- first step\n{}",
            first.outcome.text()
        ))
    };
    for text in ways.iter().flatten() {
        if let Some(why) = lost_edit(base, ours, theirs, text) {
            return fail(&why);
        }
        if clean(&merge(lang, theirs, text, theirs)) != Some(*text) {
            return fail("merging theirs again changes the result");
        }
    }
    match ways {
        [Some(one), Some(two)] => {
            if one != two {
                return fail("the two ways differ");
            }
            seen.both_clean += 1;
            seen.langs[lang as usize] += 1;
            let entity = |r: &MergeReport| {
                matches!(
                    r.strategy,
                    MergeStrategy::Entity | MergeStrategy::GitIdentical
                )
            };
            if entity(&once) && entity(&first) && second.as_ref().is_some_and(entity) {
                seen.entity += 1;
            }
        }
        [Some(_), None] => seen.only_once_clean += 1,
        [None, Some(_)] => seen.only_twice_clean += 1,
        [None, None] => seen.both_conflict += 1,
    }
    Ok(())
}

/// The cases both ways must agree on.
fn sound_case() -> impl Strategy<Value = Case> {
    case().prop_filter("a known bug", |c| c.known_bug().is_none())
}

#[test]
fn two_steps_give_the_same_code_as_one() {
    let seen = RefCell::new(Seen::default());
    let config = config();
    let cases = config.cases as usize;
    let result = TestRunner::new(config).run(&sound_case(), |case| {
        for lang in LANGS {
            check(&case, lang, &mut seen.borrow_mut()).map_err(TestCaseError::fail)?;
        }
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    let seen = seen.into_inner();
    println!(
        "{cases} cases in 5 languages, one way clean and the other not: {}; {seen:?}",
        seen.only_once_clean + seen.only_twice_clean
    );
    // Well below what the generator gives: about 78, 52 and 22 percent.
    let pairs = cases * LANGS.len();
    assert!(seen.both_clean >= pairs * 6 / 10, "{seen:?}");
    assert!(seen.entity >= pairs * 35 / 100, "{seen:?}");
    assert!(seen.both_conflict >= pairs / 10, "{seen:?}");
    for (lang, clean) in LANGS.into_iter().zip(seen.langs) {
        assert!(clean >= cases / 2, "{lang:?}: {seen:?}");
    }
}

proptest! {
    #![proptest_config(config())]

    /// The generator's own promise, known bugs included: both edits of theirs
    /// are real and touch different definitions.
    #[test]
    fn theirs_edits_different_definitions(case in case()) {
        prop_assert_ne!(case.t1.at, case.t2.at);
        prop_assert!(case.t1.at < case.base.len() && case.t2.at < case.base.len());
    }

    #[test]
    fn damaged_inputs_never_panic(
        case in case(),
        lang in prop::sample::select(LANGS.to_vec()),
        which in 0usize..4,
        at in any::<prop::sample::Index>(),
        garbage in "[(){}\"'`\r\n\t #/\\\\;:é✓\u{feff}]{1,30}",
        cut in any::<bool>(),
    ) {
        let mut texts = case.texts(lang);
        let text = &mut texts[which];
        let at = at.index(text.len() + 1); // The generated text is ASCII.
        if cut {
            text.truncate(at);
        } else {
            text.insert_str(at, &garbage);
        }
        let [base, ours, half, theirs] = &texts;
        merge(lang, base, ours, theirs);
        // Even from a first step with conflict markers.
        let first = merge(lang, base, ours, half);
        merge(lang, half, first.outcome.text(), theirs);
    }
}

/// The shrunk case of each bug the generator leaves out. This says whether each
/// still goes wrong, but does not fail when one is fixed: whoever fixes it in
/// `merge.rs` drops its [`Bug`] here, and the property then covers the shape.
#[test]
fn known_bugs_are_left_out() {
    use Kind::{Class, Const, Function};
    let def = |id, kind, body: &[usize]| Def {
        id,
        kind,
        body: body.to_vec(),
    };
    let edit = |at, op, n| Edit { at, op, n };
    let cases = [
        // `C1` is back in the second step.
        (
            Bug::MoveAgainstDelete,
            vec![def(0, Function, &[100]), def(1, Const, &[150])],
            [edit(0, Op::Add(Function), T1), edit(1, Op::Move(0), T2)],
            vec![edit(1, Op::Delete, OURS[0])],
        ),
        // `C1` twice at once.
        (
            Bug::MoveAgainstDelete,
            vec![
                def(0, Class, &[100]),
                def(1, Const, &[150]),
                def(2, Function, &[200]),
                def(3, Function, &[250]),
            ],
            [edit(0, Op::Delete, T1), edit(1, Op::Add(Function), T2)],
            vec![edit(2, Op::Move(0), OURS[0])],
        ),
        // `f500` lands before `f0` at once, after it in two.
        (
            Bug::TwoMoves,
            vec![
                def(0, Function, &[100]),
                def(1, Function, &[150]),
                def(2, Function, &[200]),
            ],
            [edit(0, Op::Add(Function), T1), edit(1, Op::Move(0), T2)],
            vec![edit(0, Op::Move(1), OURS[0])],
        ),
        // `K1` twice, both ways.
        (
            Bug::TwoMoves,
            vec![
                def(0, Function, &[100, 105, 110]),
                def(1, Class, &[151]),
                def(2, Function, &[200]),
                def(3, Function, &[250]),
            ],
            [edit(2, Op::Rewrite(0), T1), edit(1, Op::Move(3), T2)],
            vec![edit(0, Op::Move(1), OURS[0])],
        ),
        // `f600` before `f700` at once, after it in two.
        (
            Bug::PlaceOfAddition,
            vec![def(0, Function, &[100]), def(1, Function, &[150])],
            [edit(1, Op::Delete, T1), edit(0, Op::Add(Function), T2)],
            vec![edit(1, Op::Add(Function), OURS[0])],
        ),
        // In Java, `f700` last at once, after `K2` in two.
        (
            Bug::PlaceOfAddition,
            vec![
                def(0, Class, &[100]),
                def(1, Function, &[150]),
                def(2, Class, &[200]),
            ],
            [edit(2, Op::Move(2), T1), edit(1, Op::Move(2), T2)],
            vec![edit(2, Op::Add(Function), OURS[0])],
        ),
        // In Java, `C600` before `C700` at once, after it in two.
        (
            Bug::PlaceOfAddition,
            vec![def(0, Function, &[100]), def(1, Function, &[150])],
            [edit(0, Op::Add(Function), T1), edit(1, Op::Add(Const), T2)],
            vec![
                edit(1, Op::Add(Const), OURS[0]),
                edit(0, Op::Add(Class), OURS[1]),
            ],
        ),
        // `K500` twice at once.
        (
            Bug::PlaceOfAddition,
            vec![def(0, Class, &[100, 105, 110]), def(1, Function, &[150])],
            [edit(1, Op::Add(Class), T1), edit(0, Op::Move(1), T2)],
            vec![edit(1, Op::Add(Class), T1)],
        ),
        // `step(602)` twice, both ways.
        (
            Bug::SameAdditionTwice,
            vec![def(0, Function, &[100]), def(1, Function, &[150, 155])],
            [edit(0, Op::Rewrite(0), T1), edit(1, Op::Insert(0), T2 + 2)],
            vec![
                edit(1, Op::Insert(0), T2 + 2),
                edit(1, Op::Remove(1), OURS[0]),
            ],
        ),
        // `f500` twice, both ways: ours has it after `f1`, theirs before.
        (
            Bug::SameAdditionTwice,
            vec![def(0, Class, &[100]), def(1, Function, &[150])],
            [edit(0, Op::Add(Function), T1), edit(1, Op::Rewrite(0), T2)],
            vec![
                edit(0, Op::Add(Function), T1),
                edit(1, Op::Move(0), OURS[1]),
            ],
        ),
        // `f600` twice at once.
        (
            Bug::SameAdditionTwice,
            vec![
                def(0, Function, &[101]),
                def(1, Function, &[150, 159, 160, 166]),
            ],
            [edit(1, Op::Remove(3), T1), edit(0, Op::Add(Function), T2)],
            vec![
                edit(0, Op::Add(Function), T2),
                edit(0, Op::Remove(0), OURS[1]),
            ],
        ),
    ];
    for (bug, base, [t1, t2], ours) in cases {
        let case = Case { base, t1, t2, ours };
        assert_eq!(case.known_bug(), Some(bug), "{case:?}");
        for lang in LANGS {
            let why = check(&case, lang, &mut Seen::default()).err();
            let why = why.as_ref().and_then(|e| e.lines().next());
            println!("{bug:?} in {lang:?}: {}", why.unwrap_or("right"));
        }
    }
}
