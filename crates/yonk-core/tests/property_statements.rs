//! The adjacent-statement merge (`merge/statements.rs`), through the public
//! file merger: it never merges edits that touch the same statement or depend
//! on each other (bead yonk-3uas).
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{line, merge_files, parse::parse_entities, Language, MergeOptions, MergeOutcome};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Ts,
    Js,
    Py,
    Go,
}

const LANGS: [Lang; 4] = [Lang::Ts, Lang::Js, Lang::Py, Lang::Go];

impl Lang {
    fn path(self) -> &'static Path {
        Path::new(match self {
            Lang::Ts => "x.ts",
            Lang::Js => "x.js",
            Lang::Py => "x.py",
            Lang::Go => "x.go",
        })
    }

    fn language(self) -> Language {
        match self {
            Lang::Ts => Language::TypeScript,
            Lang::Js => Language::JavaScript,
            Lang::Py => Language::Python,
            Lang::Go => Language::Go,
        }
    }
}

/// Random choices a case is built from; they shrink towards zero.
struct Dice {
    rolls: Vec<u16>,
    at: usize,
}

impl Dice {
    fn new(rolls: &[u16]) -> Self {
        Dice {
            rolls: rolls.to_vec(),
            at: 0,
        }
    }

    fn below(&mut self, n: usize) -> usize {
        let r = self.rolls[self.at % self.rolls.len()];
        // Past the end, rolls repeat with a shift.
        let r = usize::from(r) + self.at / self.rolls.len();
        self.at += 1;
        r % n
    }
}

fn rolls() -> impl Strategy<Value = Vec<u16>> {
    prop::collection::vec(any::<u16>(), 64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Assign,
    Call,
    Return,
    Increment,
    Block,
    MultiCall,
    SplitAssign,
    Chain,
    Template,
    LeadingComment,
    TrailingComment,
    /// A block header with no body of its own (TS/JS): `target` is the
    /// keyword, `arg` what its parentheses hold.
    Header,
    Comment,
}

/// One statement. `tok` is unique to it, so it can be traced.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stmt {
    shape: Shape,
    tok: String,
    target: String,
    arg: String,
}

impl Stmt {
    fn writes(&self) -> Vec<&str> {
        match self.shape {
            Shape::Assign | Shape::SplitAssign => vec![&self.target],
            Shape::Chain => vec![&self.target, "y0"],
            Shape::Increment => vec![&self.tok],
            _ => vec![],
        }
    }

    fn reads(&self) -> Vec<&str> {
        match self.shape {
            Shape::Increment => vec![&self.tok],
            Shape::Comment => vec![],
            _ => vec![&self.arg],
        }
    }

    fn lines(&self, lang: Lang) -> Vec<String> {
        let Stmt {
            tok, target, arg, ..
        } = self;
        let semi = if matches!(lang, Lang::Ts | Lang::Js) {
            ";"
        } else {
            ""
        };
        let comment = if lang == Lang::Py { "#" } else { "//" };
        let call = format!("do_{tok}({arg}){semi}");
        match self.shape {
            Shape::Assign => vec![format!("{target} = do_{tok}({arg}){semi}")],
            Shape::Call => vec![call],
            Shape::Return => vec![format!("return {call}")],
            Shape::Increment => vec![format!("{tok}++{semi}")],
            Shape::Block => match lang {
                Lang::Ts | Lang::Js => vec![
                    format!("if ({arg}) {{"),
                    format!("  {call}"),
                    "}".to_owned(),
                ],
                Lang::Go => vec![
                    format!("if {arg} > 0 {{"),
                    format!("\t{call}"),
                    "}".to_owned(),
                ],
                Lang::Py => vec![format!("if {arg}:"), format!("    {call}")],
            },
            Shape::MultiCall => vec![
                format!("do_{tok}("),
                format!("    {arg},"),
                format!("    {tok}){semi}"),
            ],
            Shape::SplitAssign => vec![
                format!("{target} ={}", if lang == Lang::Py { " \\" } else { "" }),
                format!("    {call}"),
            ],
            Shape::Chain => vec![format!("{target} = y0 = do_{tok}({arg}){semi}")],
            Shape::Template => vec![match lang {
                Lang::Ts | Lang::Js => format!("do_{tok}(`n ${{{arg}}}`);"),
                Lang::Py => format!("do_{tok}(f\"n {{{arg}}}\")"),
                Lang::Go => format!("do_{tok}(format({arg}))"),
            }],
            Shape::LeadingComment => vec![format!("{comment} about {tok}"), call],
            Shape::TrailingComment => vec![format!("{call} {comment} {tok}")],
            Shape::Header => vec![format!("{target} ({arg})")],
            Shape::Comment => vec![format!("{comment} about {tok}")],
        }
    }
}

/// A new statement with the unique token `tok`.
fn fresh(dice: &mut Dice, lang: Lang, tok: String) -> Stmt {
    const SHAPES: [Shape; 11] = [
        Shape::Assign,
        Shape::Call,
        Shape::Return,
        Shape::Block,
        Shape::MultiCall,
        Shape::SplitAssign,
        Shape::Template,
        Shape::LeadingComment,
        Shape::TrailingComment,
        Shape::Increment,
        Shape::Chain,
    ];
    // Assignments and calls are the common case. The last shapes don't
    // exist everywhere: no `++` in Python, no `a = b = c` in Go.
    let mut shape = match dice.below(20) {
        n if n < SHAPES.len() => SHAPES[n],
        n if n % 2 == 0 => Shape::Assign,
        _ => Shape::Call,
    };
    if (lang == Lang::Py && shape == Shape::Increment)
        || (lang == Lang::Go && shape == Shape::Chain)
    {
        shape = Shape::Assign;
    }
    Stmt {
        shape,
        tok,
        target: format!("x{}", dice.below(4)),
        arg: format!("x{}", dice.below(4)),
    }
}

/// `old` rewritten: a new callee or first right-hand token, and sometimes a
/// renamed target.
fn rewritten(dice: &mut Dice, old: &Stmt, tok: String) -> Stmt {
    let target = if dice.below(4) == 0 {
        format!("r_{tok}")
    } else {
        old.target.clone()
    };
    Stmt {
        tok,
        target,
        ..old.clone()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Side {
    /// New statement before base statement `gap` (or at the end).
    inserts: Vec<(usize, Stmt)>,
    /// Base statement `slot` rewritten, or deleted.
    changes: Vec<(usize, Option<Stmt>)>,
}

impl Side {
    fn insert_at(&self, gap: usize) -> Option<&Stmt> {
        self.inserts.iter().find(|i| i.0 == gap).map(|i| &i.1)
    }

    fn change_at(&self, slot: usize) -> Option<&Option<Stmt>> {
        self.changes.iter().find(|c| c.0 == slot).map(|c| &c.1)
    }

    /// Whether this side can insert at `gap`: an insertion next to a slot
    /// it rewrites or deletes would read as a rewrite.
    fn can_insert(&self, gap: usize) -> bool {
        self.insert_at(gap).is_none()
            && self.change_at(gap).is_none()
            && gap
                .checked_sub(1)
                .map_or(true, |s| self.change_at(s).is_none())
    }

    fn can_change(&self, slot: usize) -> bool {
        self.change_at(slot).is_none()
            && self.insert_at(slot).is_none()
            && self.insert_at(slot + 1).is_none()
    }
}

#[derive(Debug, Clone)]
struct Case {
    lang: Lang,
    base: Vec<Stmt>,
    ours: Side,
    theirs: Side,
    /// The edit both sides made identically.
    shared: Side,
}

fn render(lang: Lang, stmts: &[&Stmt]) -> String {
    let (mut out, indent, end) = match lang {
        Lang::Ts | Lang::Js => (
            "function f(x0, x1, x2, x3) {\n".to_owned(),
            "  ",
            "}\n\nfunction g() {\n  return 1;\n}\n",
        ),
        Lang::Py => (
            "def f(x0, x1, x2, x3):\n".to_owned(),
            "    ",
            "\ndef g():\n    return 1\n",
        ),
        Lang::Go => (
            "package p\n\nfunc f(x0, x1, x2, x3 int) {\n".to_owned(),
            "\t",
            "}\n\nfunc g() int {\n\treturn 1\n}\n",
        ),
    };
    for line in stmts.iter().flat_map(|s| s.lines(lang)) {
        out.push_str(indent);
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(end);
    out
}

impl Case {
    /// The statements after applying `sides` to base; of two edits at one
    /// place, the first side's wins.
    fn apply(&self, sides: &[&Side]) -> String {
        let mut out = Vec::new();
        for i in 0..=self.base.len() {
            out.extend(sides.iter().find_map(|s| s.insert_at(i)));
            if let Some(old) = self.base.get(i) {
                match sides.iter().find_map(|s| s.change_at(i)) {
                    Some(new) => out.extend(new.as_ref()),
                    None => out.push(old),
                }
            }
        }
        render(self.lang, &out)
    }

    fn texts(&self) -> [String; 3] {
        [
            self.apply(&[]),
            self.apply(&[&self.ours, &self.shared]),
            self.apply(&[&self.theirs, &self.shared]),
        ]
    }

    /// Both sides changed one statement differently, or inserted different
    /// ones at one place.
    fn clashes(&self) -> bool {
        self.ours
            .changes
            .iter()
            .any(|(s, new)| self.theirs.change_at(*s).is_some_and(|n| n != new))
            || self
                .ours
                .inserts
                .iter()
                .any(|(g, new)| self.theirs.insert_at(*g).is_some_and(|n| n != new))
    }

    /// Known bug, not the statement merger's (git merges it too): an
    /// inserted block that shares its first line with the statement after
    /// it, or its last line with the one before, can be read by the line
    /// diff as inserted one line over. Two insertions at one place then look
    /// apart and merge clean in a guessed order. Shrunk (TS): base
    /// `if (x2) {` / `do_b3(x2);` / `}`; ours inserts `if (x2) {` /
    /// `do_o1(x2);` / `}` above it, theirs `x0 = do_t1(x0);` above it;
    /// merged: theirs, ours, base.
    fn slid_insertion(&self, [b, o, t]: &[String; 3]) -> bool {
        let slides = |(gap, new): &(usize, Stmt)| {
            let new = new.lines(self.lang);
            let first = |s: &Stmt| s.lines(self.lang).first().cloned();
            let last = |s: &Stmt| s.lines(self.lang).pop();
            let before = gap.checked_sub(1).and_then(|i| self.base.get(i));
            self.base.get(*gap).and_then(first).as_ref() == new.first()
                || before.and_then(last).as_ref() == new.last()
        };
        !git_conflicts(b, o, t)
            && self.ours.inserts.iter().any(|x| {
                self.theirs
                    .insert_at(x.0)
                    .is_some_and(|y| *y != x.1 && (slides(x) || slides(&(x.0, y.clone()))))
            })
    }

    /// One side writes a name, before or after its edit, that the other
    /// side's new statements read.
    fn depends(&self) -> bool {
        let meets = |w: &Side, r: &Side| {
            let old = w.changes.iter().map(|c| &self.base[c.0]);
            let new = w.changes.iter().filter_map(|c| c.1.as_ref());
            let inserted = w.inserts.iter().map(|i| &i.1);
            let writes: Vec<&str> = old
                .chain(new)
                .chain(inserted)
                .flat_map(Stmt::writes)
                .collect();
            r.changes
                .iter()
                .filter_map(|c| c.1.as_ref())
                .chain(r.inserts.iter().map(|i| &i.1))
                .flat_map(Stmt::reads)
                .any(|n| writes.contains(&n))
        };
        meets(&self.ours, &self.theirs) || meets(&self.theirs, &self.ours)
    }
}

fn base_of(dice: &mut Dice, lang: Lang, n: usize) -> Vec<Stmt> {
    (0..n).map(|i| fresh(dice, lang, format!("b{i}"))).collect()
}

fn case(lang: Lang, rolls: &[u16]) -> Case {
    let dice = &mut Dice::new(rolls);
    let n = 2 + dice.below(7);
    let mut base = base_of(dice, lang, n);
    let mut sides = [Side::default(), Side::default()];
    // Slots theirs or ours delete; one statement must survive both.
    let mut deleted = vec![false; n];
    let mut made = 0;
    let mut near = 0;
    for (who, prefix) in ["o", "t"].into_iter().enumerate() {
        for edit in 0..1 + dice.below(4) / 3 {
            made += 1;
            let tok = format!("{prefix}{made}");
            // Theirs mostly edits next to ours.
            let at = if who == 1 && edit == 0 && dice.below(5) > 0 {
                (near + dice.below(3)).saturating_sub(1)
            } else {
                dice.below(n + 1)
            };
            let side = &mut sides[who];
            let kind = dice.below(5);
            if kind < 2 && at <= n && side.can_insert(at) {
                side.inserts.push((at, fresh(dice, lang, tok)));
                near = at;
                continue;
            }
            let slot = at.min(n - 1);
            if !side.can_change(slot) {
                continue;
            }
            let survivors = deleted.iter().filter(|d| !**d).count();
            let new = if kind == 2 && (deleted[slot] || survivors > 1) {
                deleted[slot] = true;
                None
            } else {
                Some(rewritten(dice, &base[slot], tok))
            };
            side.changes.push((slot, new));
            near = slot;
        }
    }
    let [ours, theirs] = sides;
    let touched = |slot: usize| {
        [&ours, &theirs]
            .iter()
            .any(|s| s.change_at(slot).is_some() || s.insert_at(slot).is_some())
    };
    // Sometimes one identical edit on both sides, away from the others.
    let mut shared = Side::default();
    if dice.below(4) == 0 {
        let free: Vec<usize> = (0..n)
            .filter(|&s| (s.saturating_sub(2)..=s + 2).all(|i| !touched(i)))
            .collect();
        if !free.is_empty() {
            let slot = free[dice.below(free.len())];
            let new = rewritten(dice, &base[slot], "s0".to_owned());
            shared.changes.push((slot, Some(new)));
        }
    }
    // Exact repeats, only of and among statements nobody touches.
    let context: Vec<usize> = (0..n)
        .filter(|&s| {
            ours.change_at(s).is_none()
                && theirs.change_at(s).is_none()
                && shared.change_at(s).is_none()
        })
        .collect();
    if context.len() > 1 && dice.below(3) == 0 {
        let from = context[dice.below(context.len())];
        let to = context[dice.below(context.len())];
        base[to] = base[from].clone();
    }
    Case {
        lang,
        base,
        ours,
        theirs,
        shared,
    }
}

fn merge(lang: Lang, b: &str, o: &str, t: &str) -> MergeOutcome {
    merge_files(lang.path(), b, o, t, &MergeOptions::default()).expect("merge")
}

/// Whether git's line merge conflicts under both of its diffs; Yonk may take
/// either one's clean result.
fn git_conflicts(b: &str, o: &str, t: &str) -> bool {
    [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram]
        .into_iter()
        .all(|diff_algorithm| {
            let opts = line::MergeOptions {
                diff_algorithm,
                ..Default::default()
            };
            line::merge_lines_with_options(b, o, t, &Default::default(), &opts).conflicts > 0
        })
}

/// The merge, after checking that swapping the sides changes neither the
/// status nor a clean result, and that a clean result parses.
fn both_ways(lang: Lang, [b, o, t]: &[String; 3]) -> Result<Option<String>, TestCaseError> {
    let clean = |m: MergeOutcome| match m {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    };
    let ab = clean(merge(lang, b, o, t));
    let ba = clean(merge(lang, b, t, o));
    prop_assert_eq!(&ab, &ba, "{:?} swapped\n{}\n{}\n{}", lang, b, o, t);
    if let Some(text) = &ab {
        prop_assert!(
            parse_entities(lang.language(), text).is_ok(),
            "{lang:?} does not parse\n{text}"
        );
    }
    Ok(ab)
}

fn never_clean(case: &Case) -> Result<(), TestCaseError> {
    let texts = case.texts();
    let got = both_ways(case.lang, &texts)?;
    if case.slid_insertion(&texts) {
        return Ok(());
    }
    let [b, o, t] = &texts;
    prop_assert!(got.is_none(), "{case:?}\n{b}\n{o}\n{t}\nmerged:\n{got:?}");
    Ok(())
}

/// A base of fresh statements around which the targeted edits are placed.
fn targeted(lang: Lang, rolls: &[u16]) -> (Case, Dice, usize) {
    let mut dice = Dice::new(rolls);
    let n = 5 + dice.below(4);
    let base = base_of(&mut dice, lang, n);
    let case = Case {
        lang,
        base,
        ours: Side::default(),
        theirs: Side::default(),
        shared: Side::default(),
    };
    let at = dice.below(n - 4);
    (case, dice, at)
}

fn stmt(shape: Shape, tok: &str, target: &str, arg: &str) -> Stmt {
    Stmt {
        shape,
        tok: tok.to_owned(),
        target: target.to_owned(),
        arg: arg.to_owned(),
    }
}

/// Text damaged the ways a broken file is: cut short, with stray syntax, or
/// with a line twice.
fn damage(text: &str, how: usize, at: usize) -> String {
    const GARBAGE: [&str; 14] = [
        "\"", "'", "`", "/*", "\"\"\"", "\\", "(", "{", "[", "}", ")", "é", "\r\n", "${",
    ];
    let mut at = at % (text.len() + 1);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let (head, tail) = text.split_at(at);
    match how % (GARBAGE.len() + 2) {
        0 => head.to_owned(),
        1 => {
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            let i = at % lines.len().max(1);
            let mut out = lines.clone();
            if let Some(l) = lines.get(i) {
                out.insert(i, l);
            }
            out.concat()
        }
        n => format!("{head}{}{tail}", GARBAGE[n - 2]),
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn random_edits_merge_safely(rolls in rolls()) {
        for lang in LANGS {
            let case = case(lang, &rolls);
            let texts = case.texts();
            let [b, o, t] = &texts;
            for (got, want) in [
                (merge(lang, b, o, b), o),
                (merge(lang, b, b, t), t),
                (merge(lang, b, o, o), o),
            ] {
                prop_assert_eq!(got, MergeOutcome::Clean(want.clone()), "{:?}", &case);
            }
            let Some(got) = both_ways(lang, &texts)? else {
                continue;
            };
            if case.slid_insertion(&texts) {
                continue;
            }
            prop_assert!(!case.clashes(), "clash merged: {case:?}\n{b}\n{o}\n{t}\n{got}");
            prop_assert!(
                !(case.depends() && git_conflicts(b, o, t)),
                "dependency merged: {case:?}\n{b}\n{o}\n{t}\n{got}"
            );
            // Every new statement once, every deleted one gone, the rest in
            // order.
            let want = case.apply(&[&case.ours, &case.theirs, &case.shared]);
            prop_assert_eq!(&got, &want, "{:?}\n{}\n{}\n{}", &case, b, o, t);
        }
    }

    #[test]
    fn edits_of_one_statement_conflict(rolls in rolls()) {
        for lang in LANGS {
            let (case, mut dice, at) = targeted(lang, &rolls);
            let ours = rewritten(&mut dice, &case.base[at], "o1".to_owned());
            let theirs = rewritten(&mut dice, &case.base[at], "t1".to_owned());
            for other in [Some(theirs), None] {
                let mut case = case.clone();
                case.ours.changes.push((at, Some(ours.clone())));
                case.theirs.changes.push((at, other));
                never_clean(&case)?;
            }
        }
    }

    #[test]
    fn insertions_at_one_place_conflict(rolls in rolls()) {
        for lang in LANGS {
            let (mut case, mut dice, at) = targeted(lang, &rolls);
            case.ours.inserts.push((at, fresh(&mut dice, lang, "o1".to_owned())));
            case.theirs.inserts.push((at, fresh(&mut dice, lang, "t1".to_owned())));
            never_clean(&case)?;
        }
    }

    #[test]
    fn an_adjacent_dependency_conflicts(rolls in rolls()) {
        for lang in LANGS {
            let (mut case, mut dice, at) = targeted(lang, &rolls);
            let write = fresh_writer(&mut dice, lang, "x0");
            case.base[at] = stmt(write.shape, "b90", "x0", "x1");
            case.base[at + 1] = stmt(Shape::Call, "b91", "x2", "x2");
            case.ours.changes.push((at, Some(write)));
            let read = reader(&mut dice, "t1", "x0");
            case.theirs.changes.push((at + 1, Some(read)));
            let [b, o, t] = case.texts();
            prop_assume!(git_conflicts(&b, &o, &t));
            never_clean(&case)?;
        }
    }

    #[test]
    fn a_distant_dependency_conflicts(rolls in rolls()) {
        for lang in LANGS {
            let (mut case, mut dice, at) = targeted(lang, &rolls);
            let write = fresh_writer(&mut dice, lang, "x0");
            case.base[at] = stmt(write.shape, "b90", "x0", "x1");
            case.base[at + 1] = stmt(Shape::Call, "b91", "x2", "x2");
            case.base[at + 3] = stmt(Shape::Call, "b93", "x2", "x2");
            // A safe touching pair, and a read two statements further on.
            case.ours.changes.push((at, Some(write)));
            case.theirs.changes.push((at + 1, Some(stmt(Shape::Call, "t1", "x2", "x3"))));
            let read = reader(&mut dice, "t2", "x0");
            case.theirs.changes.push((at + 3, Some(read)));
            let [b, o, t] = case.texts();
            prop_assume!(git_conflicts(&b, &o, &t));
            never_clean(&case)?;
        }
    }

    #[test]
    fn a_bare_header_captures_nothing(rolls in rolls()) {
        for lang in [Lang::Ts, Lang::Js] {
            let (mut case, mut dice, at) = targeted(lang, &rolls);
            // A call, a comment, the statement under it, three calls.
            let under = fresh(&mut dice, lang, "b92".to_owned());
            let six = [
                stmt(Shape::Call, "b90", "x2", "x2"),
                stmt(Shape::Comment, "b91", "x2", "x2"),
                under.clone(),
                stmt(Shape::Call, "b93", "x2", "x2"),
                stmt(Shape::Call, "b94", "x2", "x2"),
                stmt(Shape::Call, "b95", "x2", "x2"),
            ];
            case.base.splice(at..at, six);
            let (keyword, held) = [("if", "x1"), ("while", "x1"), ("for", "; x1;")][dice.below(3)];
            let header = stmt(Shape::Header, "o1", keyword, held);
            case.ours.inserts.push((at + 1, header));
            let b94 = rewritten(&mut dice, &case.base[at + 4], "o2".to_owned());
            case.ours.changes.push((at + 4, Some(b94)));
            let b95 = rewritten(&mut dice, &case.base[at + 5], "t2".to_owned());
            case.theirs.changes.push((at + 5, Some(b95)));
            let mut inserted = case.clone();
            let new = fresh(&mut dice, lang, "t1".to_owned());
            inserted.theirs.inserts.push((at + 2, new));
            never_clean(&inserted)?;
            for new in [Some(rewritten(&mut dice, &under, "t1".to_owned())), None] {
                let mut case = case.clone();
                case.theirs.changes.push((at + 2, new));
                never_clean(&case)?;
            }
        }
    }

    #[test]
    fn damaged_input_never_fails(
        rolls in rolls(),
        hurt in prop::collection::vec((any::<usize>(), any::<usize>()), 3),
    ) {
        for lang in LANGS {
            let texts = case(lang, &rolls).texts();
            for which in 0..3 {
                let mut texts = texts.clone();
                let (how, at) = hurt[which];
                texts[which] = damage(&texts[which], how, at);
                let [b, o, t] = &texts;
                let got = merge_files(lang.path(), b, o, t, &MergeOptions::default());
                prop_assert!(got.is_ok(), "{lang:?}\n{b}\n{o}\n{t}");
            }
            let all: Vec<String> = texts.iter().zip(&hurt).map(|(x, h)| damage(x, h.0, h.1)).collect();
            let got = merge_files(lang.path(), &all[0], &all[1], &all[2], &MergeOptions::default());
            prop_assert!(got.is_ok(), "{lang:?}\n{all:?}");
        }
    }
}

/// An assignment to `name` in one of the shapes that hide it differently.
fn fresh_writer(dice: &mut Dice, lang: Lang, name: &str) -> Stmt {
    let shapes = [Shape::Assign, Shape::SplitAssign, Shape::Chain];
    let mut shape = shapes[dice.below(shapes.len())];
    if lang == Lang::Go && shape == Shape::Chain {
        shape = Shape::Assign;
    }
    stmt(shape, "o1", name, "x1")
}

/// A statement that reads `name`, in the open or inside a template string.
fn reader(dice: &mut Dice, tok: &str, name: &str) -> Stmt {
    let shapes = [Shape::Call, Shape::MultiCall, Shape::Template, Shape::Block];
    stmt(shapes[dice.below(shapes.len())], tok, "x2", name)
}

/// Bead yonk-lhvf: `if (x)` above a comment would capture what the other
/// side puts or changes below it.
#[test]
fn a_header_above_a_comment_conflicts() {
    let base = "function f(x, y) {\n  a();\n  // note\n  target();\n  k2();\n  b();\n  c();\n}\n";
    let ours = base
        .replace("a();\n", "a();\n  if (x)\n")
        .replace("b();", "b(9);");
    for (from, to) in [
        ("// note\n", "// note\n  ins();\n"),
        ("target();", "target(7);"),
        ("  target();\n", ""),
    ] {
        let theirs = base.replace("c();", "c(3);").replace(from, to);
        for lang in [Lang::Ts, Lang::Js] {
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let got = merge(lang, base, o, t);
                assert!(
                    matches!(got, MergeOutcome::Conflict { .. }),
                    "{lang:?}\n{o}\n{t}\n{got:?}"
                );
            }
        }
    }
}

#[test]
fn generator_reaches_the_merger() {
    let mut runner = TestRunner::new(config());
    let mut counts = [0; 4];
    for _ in 0..256 {
        let rolls = rolls().new_tree(&mut runner).unwrap().current();
        for (lang, count) in LANGS.into_iter().zip(&mut counts) {
            let [b, o, t] = case(lang, &rolls).texts();
            if git_conflicts(&b, &o, &t)
                && matches!(merge(lang, &b, &o, &t), MergeOutcome::Clean(_))
            {
                *count += 1;
            }
        }
    }
    println!("{counts:?}");
    assert!(counts.iter().all(|n| *n >= 10), "{counts:?}");
}
