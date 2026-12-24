//! Merging does not depend on code no edit is near: adding the same new,
//! unchanged definitions around all three versions gives the same merge, with
//! those definitions around it. No model of the right answer is needed.
//!
//! What an edit is next to does matter: git's line merge conflicts on two
//! edits that touch, and a change at the very end of a file touches whatever
//! is put after it. So where a side changed the first or last definition (or
//! put something before or after it), all versions, with and without the
//! added code, get one more unchanged definition there, a blank line away
//! ([`Case::guarded`]).
//!
//! One difference is git's own. When Yonk returns the whole-file line merge,
//! it promises git's answer, and git's diffs do depend on far-away lines: one
//! more `}` anywhere can make histogram anchor on another line, or Myers pick
//! another of two equally short diffs. Then `git merge` itself conflicts with
//! the added code and not without it, or draws a conflict's edges elsewhere.
//! Only where the line merge alone shows this ([`line_merge_differs`]) may a
//! line fallback differ too, and the added code must still come out whole.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use std::path::Path;
use yonk_core::{
    line::{self, DiffAlgorithm, Labels},
    merge::{merge_files_report, FallbackReason, MergeReport, MergeStrategy},
    parse::parse_entities,
    Entity, Language, MergeOptions,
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

/// The five languages; TypeScript's pack also as plain JavaScript.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lang {
    Ts,
    Js,
    Py,
    Go,
    Rust,
    Java,
}
use Lang::{Go, Java, Js, Py, Rust, Ts};

const LANGS: [Lang; 6] = [Ts, Js, Py, Go, Rust, Java];

impl Lang {
    fn path(self) -> &'static Path {
        Path::new(match self {
            Ts => "gen.ts",
            Js => "gen.js",
            Py => "gen.py",
            Go => "gen.go",
            Rust => "gen.rs",
            Java => "Main.java",
        })
    }

    /// What stays around every definition: added code goes inside it.
    fn frame(self) -> (&'static str, &'static str) {
        match self {
            Go => ("package p\n\n", ""),
            Java => ("class Main {\n", "\n}"),
            _ => ("", ""),
        }
    }

    fn parses(self, text: &str) -> bool {
        parse_entities(Language::from_path(self.path()).unwrap(), text).is_ok()
    }
}

/// Random choices a case is built from; they shrink towards zero.
struct Dice {
    rolls: Vec<u16>,
    at: usize,
}

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        // Past the end, rolls repeat with a shift.
        let r = usize::from(self.rolls[self.at % self.rolls.len()]) + self.at / self.rolls.len();
        self.at += 1;
        r % n
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == n - 1
    }
}

// ---- Model ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Fun,
    /// A variable holding a number.
    Var,
    /// A variable holding a list, one item per line.
    List,
    Class,
}

#[derive(Clone, Debug, PartialEq)]
struct Def {
    kind: Kind,
    name: String,
    doc: Option<usize>,
    /// The variable's value, the class's field, or (odd) a second parameter.
    val: usize,
    /// Statements or list items: a shape and a number.
    body: Vec<(usize, usize)>,
    methods: Vec<Def>,
}

impl Def {
    fn render(&self, lang: Lang, blank: bool, depth: usize, class: Option<&str>) -> String {
        let unit = match lang {
            Go => "\t",
            Ts | Js => "  ",
            _ => "    ",
        };
        let pad = unit.repeat(depth);
        let (name, val) = (&self.name, self.val);
        let mark = if lang == Py { "#" } else { "//" };
        let semi = if matches!(lang, Py | Go) { "" } else { ";" };
        let mut out = Vec::new();
        if let Some(n) = self.doc {
            out.push(format!("{pad}{mark} Step {n}."));
        }
        match self.kind {
            Kind::Var => out.push(match lang {
                Ts | Js => format!("const {name} = {val};"),
                Py => format!("{name} = {val}"),
                Go => format!("var {name} = {val}"),
                Rust => format!("static {name}: i32 = {val};"),
                Java => format!("{pad}static int {name} = {val};"),
            }),
            Kind::List => {
                let (open, close) = match lang {
                    Ts | Js => (format!("const {name} = ["), "];"),
                    Py => (format!("{name} = ["), "]"),
                    Go => (format!("var {name} = []int{{"), "}"),
                    Rust => (format!("static {name}: &[i32] = &["), "];"),
                    Java => (format!("static int[] {name} = {{"), "};"),
                };
                out.push(format!("{pad}{open}"));
                let items = self.body.iter();
                out.extend(items.map(|(shape, k)| format!("{pad}{unit}{}{k},", shape + 1)));
                out.push(format!("{pad}{close}"));
            }
            Kind::Fun => {
                let args = |first: &str, second: &str| {
                    let more = if val % 2 == 1 { second } else { "" };
                    format!("{name}({first}{more})")
                };
                let head = match (lang, class) {
                    (Ts, None) => format!("function {} {{", args("x: number", ", y: number")),
                    (Ts, _) => format!("{} {{", args("x: number", ", y: number")),
                    (Js, None) => format!("function {} {{", args("x", ", y")),
                    (Js, _) => format!("{} {{", args("x", ", y")),
                    (Py, None) => format!("def {}:", args("x", ", y")),
                    (Py, _) => format!("def {}:", args("self, x", ", y")),
                    (Go, None) => format!("func {} int {{", args("x int", ", y int")),
                    (Go, Some(c)) => {
                        format!("func (s *{c}) {} int {{", args("x int", ", y int"))
                    }
                    (Rust, _) => format!("fn {} -> i32 {{", args("mut x: i32", ", y: i32")),
                    (Java, _) => format!("static int {} {{", args("int x", ", int y")),
                };
                out.push(format!("{pad}{head}"));
                let pad_in = format!("{pad}{unit}");
                for (shape, k) in &self.body {
                    match shape {
                        0 => out.push(format!("{pad_in}x = x + {k}{semi}")),
                        1 => out.push(format!("{pad_in}x = step(x, {k}){semi}")),
                        2 => out.push(format!("{pad_in}{mark} Then {k}.")),
                        _ => {
                            let (open, close) = match lang {
                                Py => (format!("if x > {k}:"), None),
                                Go | Rust => (format!("if x > {k} {{"), Some("}")),
                                _ => (format!("if (x > {k}) {{"), Some("}")),
                            };
                            out.push(format!("{pad_in}{open}"));
                            out.push(format!("{pad_in}{unit}x = {k}{semi}"));
                            out.extend(close.map(|c| format!("{pad_in}{c}")));
                        }
                    }
                }
                out.push(format!("{pad_in}return x{semi}"));
                if lang != Py {
                    out.push(format!("{pad}}}"));
                }
            }
            Kind::Class => {
                out.push(match lang {
                    Ts | Js => format!("class {name} {{\n{unit}size = {val};"),
                    Py => format!("class {name}:\n{unit}size = {val}"),
                    Go => format!("type {name} struct {{\n{unit}size [{val}]int\n}}"),
                    Rust => format!(
                        "struct {name} {{\n{unit}size: [i32; {val}],\n}}\n\nimpl {name} {{"
                    ),
                    Java => format!(
                        "{pad}static class {name} {{\n{pad}{unit}static int size = {val};"
                    ),
                });
                // Go's methods stand on their own.
                let inner = if lang == Go { depth } else { depth + 1 };
                for (i, m) in self.methods.iter().enumerate() {
                    if blank && (i > 0 || lang != Rust) {
                        out.push(String::new());
                    }
                    out.push(m.render(lang, blank, inner, Some(name)));
                }
                if !matches!(lang, Py | Go) {
                    out.push(format!("{pad}}}"));
                }
            }
        }
        out.join("\n")
    }
}

// ---- Generator ----

fn def(d: &mut Dice, kind: Kind, name: String) -> Def {
    let len = match kind {
        Kind::Fun => 1 + d.below(5),
        Kind::List => 2 + d.below(3),
        Kind::Var | Kind::Class => 0,
    };
    let methods = if kind == Kind::Class {
        1 + d.below(3)
    } else {
        0
    };
    Def {
        kind,
        doc: d.one_in(4).then(|| d.below(9)),
        val: 1 + d.below(9),
        body: (0..len).map(|_| (d.below(4), 1 + d.below(9))).collect(),
        methods: (0..methods)
            .map(|m| def(d, Kind::Fun, format!("{}_m{m}", name.to_lowercase())))
            .collect(),
        name,
    }
}

fn any_def(d: &mut Dice, name: &str) -> Def {
    let kinds = [Kind::Fun, Kind::Fun, Kind::Var, Kind::List, Kind::Class];
    let kind = kinds[d.below(5)];
    let name = if kind == Kind::Class {
        name[..1].to_uppercase() + &name[1..]
    } else {
        name.to_owned()
    };
    def(d, kind, name)
}

/// One edit to `defs`; `new` is a name this side has not used yet.
fn edit(d: &mut Dice, defs: &mut Vec<Def>, new: &str) {
    let op = d.below(10);
    if op == 0 || defs.is_empty() {
        let added = any_def(d, new);
        let at = d.below(defs.len() + 1);
        defs.insert(at, added);
        return;
    }
    let i = d.below(defs.len());
    match op {
        1 => {
            defs.remove(i);
        }
        2 => {
            let moved = defs.remove(i);
            let at = d.below(defs.len() + 1);
            defs.insert(at, moved);
        }
        3 if defs[i].kind != Kind::Class => defs[i].name = new.to_owned(),
        4 => defs[i].val += 1 + d.below(3),
        5 if defs[i].kind == Kind::Class => {
            let added = def(d, Kind::Fun, new.to_owned());
            let at = d.below(defs[i].methods.len() + 1);
            defs[i].methods.insert(at, added);
        }
        _ => {
            let target = if defs[i].kind == Kind::Class {
                let m = d.below(defs[i].methods.len());
                &mut defs[i].methods[m]
            } else {
                &mut defs[i]
            };
            if target.kind == Kind::Var {
                target.val += 1;
                return;
            }
            let s = (d.below(4), 1 + d.below(9));
            let at = d.below(target.body.len() + 1);
            match d.below(3) {
                0 => target.body.insert(at, s),
                1 if at < target.body.len() => {
                    target.body.remove(at);
                }
                _ if at < target.body.len() => target.body[at] = s,
                _ => target.body.push(s),
            }
        }
    }
}

/// The guards' names; a class's is capitalised.
const GUARDS: [&str; 2] = ["first_kept", "last_kept"];

#[derive(Clone, Debug)]
struct Case {
    lang: Lang,
    /// The definitions of base, ours and theirs, without the frame.
    cores: [String; 3],
    /// Unchanged definitions to go before and after them.
    guards: [String; 2],
    /// Whether they do: whether an edit touches the first or the last one.
    guarded: [bool; 2],
    /// The added code at the start and at the end; not both empty.
    added: [String; 2],
    final_newline: bool,
    crlf: bool,
}

impl Case {
    /// `core` as a whole file, with the added code or without.
    fn file(&self, core: &str, with_added: bool) -> String {
        let (head, foot) = self.lang.frame();
        let guard = |i: usize| if self.guarded[i] { self.guards[i].as_str() } else { "" };
        let mut parts = vec![guard(0), core, guard(1)];
        if with_added {
            parts.insert(0, &self.added[0]);
            parts.push(&self.added[1]);
        }
        parts.retain(|p| !p.is_empty());
        let end = if self.final_newline { "\n" } else { "" };
        self.eol(&format!("{head}{}{foot}{end}", parts.join("\n\n")))
    }

    fn files(&self, with_added: bool) -> [String; 3] {
        self.cores.each_ref().map(|c| self.file(c, with_added))
    }

    /// The same with added code that repeats no line of the rest: other
    /// numbers and other words. Only for the shape in [`build`].
    fn with_unlike_lines(mut self) -> Self {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let unlike = |text: &str| {
            let mut out = String::new();
            for piece in text.split_inclusive(|c| !word(c)) {
                let end = piece.find(|c| !word(c)).unwrap_or(piece.len());
                let (token, rest) = piece.split_at(end);
                out.push_str(match token {
                    "x" => "w",
                    "size" => "width",
                    "Then" => "Later",
                    "Step" => "Phase",
                    other => other,
                });
                if !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()) {
                    out.push('0');
                }
                out.push_str(rest);
            }
            out
        };
        self.added = self.added.each_ref().map(|a| unlike(a));
        self
    }

    fn eol(&self, s: &str) -> String {
        if self.crlf {
            s.replace('\n', "\r\n")
        } else {
            s.to_owned()
        }
    }

    /// What a file starts and ends with, whatever the merge: the frame, and
    /// the added code if `with_added`.
    fn edges(&self, with_added: bool) -> [String; 2] {
        let (head, foot) = self.lang.frame();
        let end = if self.final_newline { "\n" } else { "" };
        let mut before = head.to_owned();
        let mut after = format!("{foot}{end}");
        if with_added && !self.added[0].is_empty() {
            before = format!("{before}{}\n\n", self.added[0]);
        }
        if with_added && !self.added[1].is_empty() {
            after = format!("\n\n{}{after}", self.added[1]);
        }
        [self.eol(&before), self.eol(&after)]
    }

    /// A merge of the files without the added code, with that code put
    /// around it; `None` if the merge lost the frame.
    fn surround(&self, merged: &str) -> Option<String> {
        let [head, foot] = self.edges(false);
        let inner = merged.strip_prefix(&head)?.strip_suffix(&foot)?;
        let [before, after] = self.edges(true);
        Some(format!("{before}{inner}{after}"))
    }
}

fn build(lang: Lang, rolls: Vec<u16>) -> Case {
    let mut d = Dice { rolls, at: 0 };
    let n = 2 + d.below(5);
    let base: Vec<Def> = (0..n)
        .map(|i| any_def(&mut d, &format!("base{i}")))
        .collect();
    let [ours, theirs] = ["ours", "theirs"].map(|own| {
        let mut side = base.clone();
        for n in 0..1 + d.below(3) {
            // Both sides can add or rename to the same name.
            let own = if d.one_in(3) { "shared" } else { own };
            edit(&mut d, &mut side, &format!("{own}{n}"));
        }
        side
    });
    let sides = [&ours, &theirs];
    let depth = usize::from(lang == Java);
    let blank = !d.one_in(4);
    let guarded = [
        sides.iter().any(|s| s.first() != base.first()),
        sides.iter().any(|s| s.last() != base.last()),
    ];
    let guards = GUARDS.map(|name| any_def(&mut d, name).render(lang, blank, depth, None));
    // At the start, at the end, or split over both.
    let count = 1 + d.below(5);
    let cut = match d.below(3) {
        0 => 0,
        1 => count,
        _ => count / 2,
    };
    let extra: Vec<String> = (0..count)
        .map(|i| any_def(&mut d, &format!("extra{i}")).render(lang, blank, depth, None))
        .collect();
    let gap = if blank { "\n\n" } else { "\n" };
    let core = |defs: &[Def]| {
        let defs = defs.iter().map(|x| x.render(lang, blank, depth, None));
        defs.collect::<Vec<_>>().join(gap)
    };
    let case = Case {
        lang,
        cores: [core(&base), core(&ours), core(&theirs)],
        guards,
        guarded,
        added: [extra[..cut].join(gap), extra[cut..].join(gap)],
        final_newline: !d.one_in(8),
        crlf: d.one_in(12),
    };
    // A known bug, not covered here: when one side deletes a definition and
    // the other replaces it with a look-alike of another name, the merge
    // conflicts only if the two share a line no other definition in the file
    // has (`relocated` in `merge.rs`). Added code that repeats that line hides
    // the conflict. So where both sides lost a definition and one added
    // another, the added code repeats no line.
    let has = |defs: &[Def], x: &Def| defs.iter().any(|y| y.name == x.name);
    let lost = base.iter().any(|x| sides.iter().all(|s| !has(s, x)));
    let gained = sides.iter().any(|s| s.iter().any(|x| !has(&base, x)));
    if lost && gained {
        case.with_unlike_lines()
    } else {
        case
    }
}

fn rolls() -> impl Strategy<Value = Vec<u16>> {
    prop::collection::vec(any::<u16>(), 240)
}

fn cases() -> impl Strategy<Value = Case> {
    (prop::sample::select(&LANGS[..]), rolls()).prop_map(|(lang, rolls)| build(lang, rolls))
}

// ---- Property ----

fn merge(lang: Lang, [b, o, t]: &[String; 3]) -> MergeReport {
    merge_files_report(lang.path(), b, o, t, &MergeOptions::default()).unwrap()
}

/// Whether git's whole-file line merge, with either diff, is itself changed
/// by the added code.
fn line_merge_differs(c: &Case) -> bool {
    [DiffAlgorithm::Myers, DiffAlgorithm::Histogram]
        .into_iter()
        .any(|diff_algorithm| {
            let opts = line::MergeOptions {
                diff_algorithm,
                ..Default::default()
            };
            let [alone, around] = [false, true].map(|with_added| {
                let [b, o, t] = c.files(with_added);
                line::merge_lines_with_options(&b, &o, &t, &Labels::default(), &opts).text
            });
            c.surround(&alone) != Some(around)
        })
}

fn is_line(r: &MergeReport) -> bool {
    matches!(r.strategy, MergeStrategy::Line(_))
}

/// Merges `c` with and without the added code and compares. Returns whether
/// the two differ only because git's line merges do.
fn same_merge(c: &Case) -> Result<bool, TestCaseError> {
    let files = c.files(false);
    let alone = merge(c.lang, &files);
    let around = merge(c.lang, &c.files(true));
    let (got, want) = (around.outcome.text(), c.surround(alone.outcome.text()));
    let clean = [&alone, &around].map(|r| r.outcome.conflicts() == 0);
    if clean[0] == clean[1] && want.as_deref() == Some(got) {
        return Ok(false);
    }
    // Same frame and added code, whatever is between them.
    let [before, after] = c.edges(true);
    let whole = got.starts_with(&before) && got.ends_with(&after);
    let gits = is_line(&alone) && is_line(&around) && line_merge_differs(c);
    let [b, o, t] = &files;
    prop_assert!(
        whole && gits,
        "{:?} {:?}\n--- base\n{b}\n--- ours\n{o}\n--- theirs\n{t}\n--- added\n{}\n--- and\n{}\n\
         --- alone\n{}\n--- around\n{got}",
        alone.strategy,
        around.strategy,
        c.added[0],
        c.added[1],
        alone.outcome.text(),
    );
    Ok(true)
}

/// `s` cut at, or with `junk` put at, its `at`-th character.
fn damage(s: &str, at: usize, junk: Option<&str>) -> String {
    let at = at % (s.chars().count() + 1);
    let at = s.char_indices().nth(at).map_or(s.len(), |(i, _)| i);
    let (head, tail) = s.split_at(at);
    junk.map_or(head.to_owned(), |junk| format!("{head}{junk}{tail}"))
}

/// `c` with one version's definitions damaged. The damage can be in the first
/// or last one, so both guards are in. If it still parses, definitions may be
/// gone: the shape [`build`] keeps repeated lines out of.
fn damaged(c: &Case, which: usize, at: usize, junk: Option<&str>) -> Case {
    let mut c = c.clone();
    c.cores[which] = damage(&c.cores[which], at, junk);
    c.guarded = [true; 2];
    if c.files(false).iter().all(|f| c.lang.parses(f)) {
        c.with_unlike_lines()
    } else {
        c
    }
}

/// Whether nothing but the added code changed in a damaged case, so that both
/// merges must agree. Not if the added code makes a cut version parse. And not
/// if a guard is no longer a definition of its own: a cut `const x =` takes
/// the one after it as its value, so that guard is part of the edit.
fn comparable(c: &Case) -> bool {
    let language = Language::from_path(c.lang.path()).unwrap();
    let parsed = [false, true].map(|with_added| {
        let files = c.files(with_added);
        let parsed: Result<Vec<_>, _> = files.iter().map(|f| parse_entities(language, f)).collect();
        parsed.ok()
    });
    let kept = |versions: &Vec<Vec<Entity>>| {
        versions.iter().all(|entities| {
            let named = |name: &str| {
                let mut names = entities.iter().map(|e| e.name.as_str());
                names.any(|n| n.eq_ignore_ascii_case(name))
            };
            GUARDS.iter().all(|guard| named(guard))
        })
    };
    match &parsed {
        [None, None] => true,
        [Some(alone), Some(around)] => kept(alone) && kept(around),
        _ => false,
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn added_code_changes_nothing(c in cases()) {
        same_merge(&c)?;
    }

    /// The same with one version cut short or with garbage in it.
    #[test]
    fn damaged_inputs(c in cases(), which in 0usize..3, at in any::<usize>(),
                      junk in "[(){}\\[\\]\"'`:;#/*\\\\é✓<>=\\t\\r\\n ]{1,40}") {
        for junk in [None, Some(junk.as_str())] {
            let c = damaged(&c, which, at, junk);
            if comparable(&c) {
                same_merge(&c)?;
            }
            // Damage anywhere in the file, the added code included: no panic.
            let mut files = c.files(true);
            files[which] = damage(&files[which], at, junk);
            merge(c.lang, &files);
        }
    }
}

/// The generated files parse, and reach every kind of merge in every language
/// with the added code on either side; and the one excuse for a different
/// result, git's own, stays rare.
#[test]
fn generator_reaches_the_merge() {
    #[derive(Debug, Default)]
    struct Seen {
        entity_clean: usize,
        conflict: usize,
        both_edited: usize,
        at_start: usize,
        at_end: usize,
        /// Added code right next to the first or last definition.
        unguarded: usize,
        /// Damaged, unparseable and compared.
        damaged: usize,
    }
    const RUNS: usize = 60;
    let mut runner = TestRunner::new(config());
    let (mut git_identical, mut line, mut excused) = (0, 0, 0);
    for lang in LANGS {
        let mut seen = Seen::default();
        for _ in 0..RUNS {
            let c = build(lang, rolls().new_tree(&mut runner).unwrap().current());
            for with_added in [false, true] {
                for f in c.files(with_added) {
                    assert!(lang.parses(&f), "{lang:?}\n{f}");
                }
            }
            for (before, after) in c.files(false).iter().zip(c.files(true)) {
                assert_eq!(c.surround(before), Some(after));
            }

            let cut = damaged(&c, 0, c.cores[0].len() / 2, None);
            let falls_back = |r: MergeReport| {
                r.strategy == MergeStrategy::Line(FallbackReason::ParseError)
            };
            seen.damaged +=
                usize::from(comparable(&cut) && falls_back(merge(lang, &cut.files(true))));

            let r = merge(lang, &c.files(true));
            let clean = r.outcome.conflicts() == 0;
            seen.entity_clean += usize::from(clean && r.strategy == MergeStrategy::Entity);
            seen.conflict += usize::from(!clean);
            seen.both_edited += usize::from(r.entities.is_some_and(|e| e.both > 0));
            seen.at_start += usize::from(!c.added[0].is_empty());
            seen.at_end += usize::from(!c.added[1].is_empty());
            seen.unguarded += usize::from((0..2).any(|i| !c.guarded[i] && !c.added[i].is_empty()));
            git_identical += usize::from(r.strategy == MergeStrategy::GitIdentical);
            line += usize::from(is_line(&r));
            excused += usize::from(same_merge(&c).unwrap());
        }
        let enough = seen.entity_clean >= 12
            && seen.conflict >= 6
            && seen.both_edited >= 6
            && seen.at_start >= 20
            && seen.at_end >= 20
            && seen.unguarded >= 12
            && seen.damaged >= 8;
        assert!(enough, "{lang:?}: {seen:?} of {RUNS}");
    }
    assert!(git_identical >= 10, "{git_identical}");
    assert!(line >= 5, "{line}");
    assert!(excused <= 3, "{excused}");
}
