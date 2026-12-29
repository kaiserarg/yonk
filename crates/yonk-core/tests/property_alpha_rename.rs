//! Merging does not depend on what definitions are called: giving every
//! function, variable, method and class of all three versions a fresh name
//! gives the same merge, with the new names in it.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestCaseResult, TestRunner},
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use yonk_core::{
    merge::{merge_files_report, MergeReport, MergeStrategy},
    packet::{self, Intent, PacketInput},
    parse::parse_entities,
    Language, MergeOptions, MergeOutcome,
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
    fn path(self) -> &'static str {
        match self {
            Ts => "gen.ts",
            Js => "gen.js",
            Py => "gen.py",
            Go => "gen.go",
            Rust => "gen.rs",
            Java => "Main.java",
        }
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

// ---- Names ----

/// Every name a generated file may define. None is a keyword or appears in a
/// template below.
const WORDS: [&str; 26] = [
    "load",
    "parse_all",
    "emit",
    "go_on",
    "hash_of",
    "index",
    "join_lines",
    "keep",
    "limit",
    "merge_two",
    "nx",
    "open_file",
    "put",
    "query",
    "read",
    "scan_tree",
    "total",
    "undo",
    "visit",
    "walk",
    "apply",
    "build",
    "count",
    "draw",
    "expand_it",
    "fetch",
];
const METHODS: usize = 6; // 6..12
const CLASSES: usize = 12; // 12..14, capitalised like the next
const NEW_CLASS: usize = 14; // what a side renames a class to
const SHARED: usize = 15; // 15..18, new on either side
const OWN: [usize; 2] = [18, 22]; // four each, new on one side

fn capital(id: usize, word: &str) -> String {
    let (first, rest) = word.split_at(1);
    if (CLASSES..SHARED).contains(&id) {
        first.to_uppercase() + rest
    } else {
        word.to_owned()
    }
}

fn shuffled(d: &mut Dice) -> Vec<usize> {
    let mut v: Vec<usize> = (0..WORDS.len()).collect();
    for i in (1..v.len()).rev() {
        v.swap(i, i - d.below(i + 1));
    }
    v
}

/// The names by id, and the fresh name of each: another length, and another
/// first letter for each, so the two alphabetical orders are unrelated. The
/// case of the first letter stays, since it means something in Go.
///
/// No name ends in another one (`load`, `preload`), old or new: conflict
/// packets find a block's entity by substring (`packet::build`), so there a
/// block that starts with `load(` can be reported as `preload`'s.
fn names(d: &mut Dice) -> (Vec<String>, HashMap<String, String>) {
    let order = shuffled(d);
    let old: Vec<String> = (0..WORDS.len())
        .map(|id| capital(id, WORDS[order[id]]))
        .collect();
    let mut letters = shuffled(d);
    let alphabetical = |letters: &[usize]| {
        let mut by_name: Vec<_> = old.iter().zip(letters).collect();
        by_name.sort();
        by_name.windows(2).all(|w| w[0].1 < w[1].1)
    };
    if alphabetical(&letters) {
        letters.reverse();
    }
    let map = old.iter().zip(&letters).map(|(name, &l)| {
        let mut len = 2 + d.below(12);
        if len == name.len() {
            len += 1;
        }
        let first = if name.starts_with(char::is_uppercase) {
            b'A'
        } else {
            b'a'
        };
        let first = char::from(first + u8::try_from(l).unwrap());
        (name.clone(), format!("{first}{}", "0".repeat(len - 1)))
    });
    let map = map.collect();
    (old, map)
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// `text` with every whole word in `map` replaced.
fn rename(text: &str, map: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let end = if word(c) {
            rest.find(|c| !word(c)).unwrap_or(rest.len())
        } else {
            rest.find(word).unwrap_or(rest.len())
        };
        let (token, tail) = rest.split_at(end);
        out.push_str(map.get(token).map_or(token, String::as_str));
        rest = tail;
    }
    out
}

// ---- Model ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Call,
    Plain,
    If,
    Comment,
}

/// One statement (or list item): a use of the definition `name`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stmt {
    shape: Shape,
    name: usize,
    k: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Fun,
    /// A variable: a number, or a list with one item per line.
    Var,
    Class,
}

#[derive(Clone, Debug, PartialEq)]
struct Def {
    kind: Kind,
    name: usize,
    /// A doc comment naming another definition.
    doc: Option<usize>,
    /// A second parameter, or the variable's value.
    val: usize,
    body: Vec<Stmt>,
    methods: Vec<Def>,
}

struct Style {
    lang: Lang,
    blank: bool,
    final_newline: bool,
    crlf: bool,
}

impl Style {
    fn render(&self, defs: &[Def], names: &[String]) -> String {
        let depth = usize::from(self.lang == Java);
        let mut out: Vec<String> = Vec::new();
        for d in defs {
            if self.blank && !out.is_empty() {
                out.push(String::new());
            }
            self.def(d, names, depth, None, &mut out);
        }
        let (head, foot) = match self.lang {
            Go => ("package p\n\n", ""),
            Java => ("class Main {\n", "}\n"),
            _ => ("", ""),
        };
        let mut s = format!("{head}{}\n{foot}", out.join("\n"));
        if !self.final_newline {
            s.pop();
        }
        if self.crlf {
            s = s.replace('\n', "\r\n");
        }
        s
    }

    fn def(
        &self,
        d: &Def,
        names: &[String],
        depth: usize,
        class: Option<&str>,
        out: &mut Vec<String>,
    ) {
        let lang = self.lang;
        let unit = match lang {
            Go => "\t",
            Ts | Js => "  ",
            _ => "    ",
        };
        let pad = unit.repeat(depth);
        let name = &names[d.name];
        let mark = if lang == Py { "#" } else { "//" };
        if let Some(n) = d.doc {
            out.push(format!("{pad}{mark} See {}.", names[n]));
        }
        let semi = if matches!(lang, Py | Go) { "" } else { ";" };
        let val = d.val;
        match d.kind {
            Kind::Var if d.body.is_empty() => out.push(match lang {
                Ts | Js => format!("const {name} = {val};"),
                Py => format!("{name} = {val}"),
                Go => format!("var {name} = {val}"),
                Rust => format!("static {name}: i32 = {val};"),
                Java => format!("{pad}static int {name} = {val};"),
            }),
            Kind::Var => {
                let (open, close) = match lang {
                    Ts | Js => (format!("const {name} = ["), "];"),
                    Py => (format!("{name} = ["), "]"),
                    Go => (format!("var {name} = []int{{"), "}"),
                    Rust => (format!("static {name}: &[i32] = &["), "];"),
                    Java => (format!("{pad}static int[] {name} = {{"), "};"),
                };
                out.push(open);
                for s in &d.body {
                    out.push(format!("{pad}{unit}{}({}),", names[s.name], s.k));
                }
                out.push(format!("{pad}{close}"));
            }
            Kind::Fun => {
                let two = val % 2 == 1;
                let args = |one: &str, more: &str| {
                    if two {
                        format!("{one}, {more}")
                    } else {
                        one.to_owned()
                    }
                };
                let head = match (lang, class) {
                    (Ts, None) => format!("function {name}({}) {{", args("x: number", "y: number")),
                    (Ts, _) => format!("{name}({}) {{", args("x: number", "y: number")),
                    (Js, None) => format!("function {name}({}) {{", args("x", "y")),
                    (Js, _) => format!("{name}({}) {{", args("x", "y")),
                    (Py, None) => format!("def {name}({}):", args("x", "y")),
                    (Py, _) => format!("def {name}({}):", args("self, x", "y")),
                    (Go, None) => format!("func {name}({}) int {{", args("x int", "y int")),
                    (Go, Some(c)) => {
                        format!("func (s *{c}) {name}({}) int {{", args("x int", "y int"))
                    }
                    (Rust, _) => format!("fn {name}({}) -> i32 {{", args("mut x: i32", "y: i32")),
                    (Java, _) => format!("static int {name}({}) {{", args("int x", "int y")),
                };
                out.push(format!("{pad}{head}"));
                let pad_in = format!("{pad}{unit}");
                for Stmt { shape, name, k } in &d.body {
                    let n = &names[*name];
                    match (shape, lang) {
                        (Shape::Call, _) => out.push(format!("{pad_in}x = {n}(x + {k}){semi}")),
                        (Shape::Plain, _) => out.push(format!("{pad_in}x = x * {k}{semi}")),
                        (Shape::Comment, _) => {
                            out.push(format!("{pad_in}{mark} {n} wants {k}"));
                        }
                        (Shape::If, _) => {
                            let (open, close) = match lang {
                                Py => (format!("if x > {k}:"), None),
                                Go | Rust => (format!("if x > {k} {{"), Some("}")),
                                _ => (format!("if (x > {k}) {{"), Some("}")),
                            };
                            out.push(format!("{pad_in}{open}"));
                            out.push(format!("{pad_in}{unit}x = {n}(x){semi}"));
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
                let field = match lang {
                    Ts | Js => format!("size = {val};"),
                    Py => format!("size = {val}"),
                    Go => format!("size [{val}]int"),
                    Rust => format!("size: [i32; {val}],"),
                    Java => format!("static int size = {val};"),
                };
                out.push(match lang {
                    Ts | Js => format!("class {name} {{"),
                    Py => format!("class {name}:"),
                    Go => format!("type {name} struct {{"),
                    Rust => format!("struct {name} {{"),
                    Java => format!("{pad}static class {name} {{"),
                });
                out.push(format!("{pad}{unit}{field}"));
                // Go's methods stand on their own, Rust's in an `impl`.
                if matches!(lang, Go | Rust) {
                    out.push("}".to_owned());
                }
                if lang == Rust {
                    out.push(format!("impl {name} {{"));
                }
                let inner = if lang == Go { depth } else { depth + 1 };
                for (i, m) in d.methods.iter().enumerate() {
                    if self.blank && (i > 0 || lang != Rust) {
                        out.push(String::new());
                    }
                    self.def(m, names, inner, Some(name), out);
                }
                if !matches!(lang, Py | Go) {
                    out.push(format!("{pad}}}"));
                }
            }
        }
    }
}

// ---- Generator ----

fn stmt(d: &mut Dice, defined: &[usize]) -> Stmt {
    Stmt {
        shape: [
            Shape::Call,
            Shape::Call,
            Shape::Plain,
            Shape::If,
            Shape::Comment,
        ][d.below(5)],
        name: defined[d.below(defined.len())],
        k: 1 + d.below(9),
    }
}

fn def(d: &mut Dice, kind: Kind, name: usize, defined: &[usize]) -> Def {
    let len = match kind {
        Kind::Fun => 1 + d.below(5),
        Kind::Var => [0, 0, 2, 3][d.below(4)],
        Kind::Class => 0,
    };
    Def {
        kind,
        name,
        doc: d.one_in(4).then(|| defined[d.below(defined.len())]),
        val: 1 + d.below(9),
        body: (0..len).map(|_| stmt(d, defined)).collect(),
        methods: Vec::new(),
    }
}

fn base(d: &mut Dice) -> Vec<Def> {
    let n = 2 + d.below(METHODS - 1);
    let classes = d.below(3);
    let mut defined: Vec<usize> = (0..n).collect();
    defined.extend(CLASSES..CLASSES + classes);
    let mut defs: Vec<Def> = (0..n)
        .map(|id| {
            let kind = if d.one_in(4) { Kind::Var } else { Kind::Fun };
            def(d, kind, id, &defined)
        })
        .collect();
    for c in 0..classes {
        let mut class = def(d, Kind::Class, CLASSES + c, &defined);
        for m in 0..1 + d.below(3) {
            let id = METHODS + 3 * c + m;
            class.methods.push(def(d, Kind::Fun, id, &defined));
        }
        let at = d.below(defs.len() + 1);
        defs.insert(at, class);
    }
    defs
}

/// Points every use of `from` in `defs` at `to`.
fn retarget(defs: &mut [Def], from: usize, to: usize) {
    for d in defs {
        for s in d.body.iter_mut().filter(|s| s.name == from) {
            s.name = to;
        }
        if d.doc == Some(from) {
            d.doc = Some(to);
        }
        retarget(&mut d.methods, from, to);
    }
}

/// One edit to `defs`; `new` is a name this side has not used yet.
fn edit(d: &mut Dice, defs: &mut Vec<Def>, new: usize) {
    let mut defined: Vec<usize> = defs.iter().map(|x| x.name).collect();
    if defined.is_empty() {
        defined.push(new);
    }
    let op = d.below(12);
    if op == 0 || defs.is_empty() {
        let kind = if d.one_in(4) { Kind::Var } else { Kind::Fun };
        let added = def(d, kind, new, &defined);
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
        3 | 4 => {
            // A real rename, with or without its callers.
            let class = defs[i].kind == Kind::Class;
            let (target, new) = if class && !defined.contains(&NEW_CLASS) && d.one_in(2) {
                (&mut defs[i], NEW_CLASS)
            } else if class {
                (&mut defs[i].methods[0], new)
            } else {
                (&mut defs[i], new)
            };
            let from = std::mem::replace(&mut target.name, new);
            if op == 3 {
                retarget(defs, from, new);
            }
        }
        5 => defs[i].val += 1 + d.below(3),
        6 if defs[i].kind == Kind::Class => {
            let added = def(d, Kind::Fun, new, &defined);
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
            let s = stmt(d, &defined);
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

#[derive(Clone, Debug)]
struct Case {
    lang: Lang,
    /// Base, ours, theirs.
    files: [String; 3],
    map: HashMap<String, String>,
}

fn build(lang: Lang, rolls: Vec<u16>) -> Case {
    let mut d = Dice { rolls, at: 0 };
    let base = base(&mut d);
    let [ours, theirs] = OWN.map(|own| {
        let mut side = base.clone();
        for n in 0..1 + d.below(3) {
            let new = if d.one_in(3) { SHARED } else { own } + n;
            edit(&mut d, &mut side, new);
        }
        side
    });
    let style = Style {
        lang,
        blank: !d.one_in(4),
        final_newline: !d.one_in(8),
        crlf: d.one_in(12),
    };
    let (names, map) = names(&mut d);
    Case {
        lang,
        files: [base, ours, theirs].map(|v| style.render(&v, &names)),
        map,
    }
}

fn cases() -> impl Strategy<Value = Case> {
    let rolls = prop::collection::vec(any::<u16>(), 160);
    (prop::sample::select(LANGS.to_vec()), rolls).prop_map(|(lang, rolls)| build(lang, rolls))
}

// ---- Property ----

fn merge(lang: Lang, [b, o, t]: &[String; 3]) -> MergeReport {
    merge_files_report(Path::new(lang.path()), b, o, t, &MergeOptions::default()).unwrap()
}

/// Each conflicted entity: name, kind, marker lines and its three texts.
type Conflicted = (Option<String>, String, Vec<usize>, [Option<String>; 3]);

fn conflicted(lang: Lang, [base, ours, theirs]: &[String; 3], merged: &str) -> Vec<Conflicted> {
    let input = PacketInput {
        path: lang.path(),
        base,
        ours,
        theirs,
        merged,
        marker_size: 0,
    };
    packet::build(&input, Intent::default())
        .conflicts
        .into_iter()
        .map(|c| (c.entity, c.kind, c.lines, [c.base, c.ours, c.theirs]))
        .collect()
}

/// Merges `files` as they are and renamed, and compares; the conflicted
/// entities only if `packets`.
fn same_merge(
    lang: Lang,
    files: &[String; 3],
    map: &HashMap<String, String>,
    packets: bool,
) -> TestCaseResult {
    let new = |s: &str| rename(s, map);
    let renamed = files.each_ref().map(|s| new(s));
    let first = merge(lang, files);
    let second = merge(lang, &renamed);
    let context = || {
        let [b, o, t] = files;
        format!(
            "{lang:?}\n== base\n{b}\n== ours\n{o}\n== theirs\n{t}\n== merged ({:?})\n{}\n== renamed, merged ({:?})\n{}\n== map {map:?}",
            first.strategy,
            first.outcome.text(),
            second.strategy,
            second.outcome.text(),
        )
    };
    let want = match &first.outcome {
        MergeOutcome::Clean(s) => MergeOutcome::Clean(new(s)),
        MergeOutcome::Conflict { merged, conflicts } => MergeOutcome::Conflict {
            merged: new(merged),
            conflicts: *conflicts,
        },
    };
    prop_assert_eq!(&second.outcome, &want, "{}", context());
    // How it got there too: strategy, entity counts, breaks.
    let want = MergeReport {
        outcome: want,
        ..first.clone()
    };
    prop_assert_eq!(&second, &want, "{}", context());
    if packets && first.outcome.conflicts() > 0 {
        let want: Vec<Conflicted> = conflicted(lang, files, first.outcome.text())
            .into_iter()
            .map(|(name, kind, lines, texts)| {
                let texts = texts.map(|t| t.map(|t| new(&t)));
                (name.map(|n| new(&n)), kind, lines, texts)
            })
            .collect();
        let got = conflicted(lang, &renamed, second.outcome.text());
        prop_assert!(!got.is_empty(), "{}", context());
        prop_assert_eq!(got, want, "{}", context());
    }
    Ok(())
}

/// `s` cut at, or with `junk` put at, its `at`-th character, and whether
/// that left every word whole.
fn damage(s: &str, at: usize, junk: Option<&str>) -> (String, bool) {
    let at = at % (s.chars().count() + 1);
    let at = s.char_indices().nth(at).map_or(s.len(), |(i, _)| i);
    let (head, tail) = s.split_at(at);
    let joins = |a: &str, b: &str| a.ends_with(word) && b.starts_with(word);
    let split = joins(head, tail);
    match junk {
        Some(junk) => (
            format!("{head}{junk}{tail}"),
            !(split || joins(head, junk) || joins(junk, tail)),
        ),
        None => (head.to_owned(), !split),
    }
}

/// A cut name (`x = e` of `x = emit(x)`) is no longer renamed with the
/// others and is a substring of one: the shape [`names`] leaves out. The
/// merge must still not care, but its packet is not compared.
fn damaged(c: &Case, which: usize, at: usize, junk: &str) -> TestCaseResult {
    for junk in [None, Some(junk)] {
        let mut files = c.files.clone();
        let (text, whole) = damage(&files[which], at, junk);
        files[which] = text;
        same_merge(c.lang, &files, &c.map, whole)?;
    }
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn renaming_only_renames(c in cases()) {
        same_merge(c.lang, &c.files, &c.map, true)?;
    }

    /// A damaged version falls back to the line merge, which must not care
    /// about names either.
    #[test]
    fn damaged_inputs(c in cases(), which in 0usize..3, at in any::<usize>(),
                      junk in "[(){}\\[\\]\"'`:;#/*\\\\é✓<>=\\t\\r\\n ]{1,40}") {
        damaged(&c, which, at, &junk)?;
    }
}

/// The generated files parse and reach every outcome in every language, and
/// the renaming changes lengths and order.
#[test]
fn generator_reaches_the_merge() {
    #[derive(Debug, Default)]
    struct Seen {
        entity_clean: usize,
        conflict: usize,
        named_conflict: usize,
        both_edited: usize,
        damaged_conflict: usize,
    }
    const RUNS: usize = 60;
    let mut runner = TestRunner::new(config());
    let rolls = prop::collection::vec(any::<u16>(), 160);
    let mut git_identical = 0;
    for lang in LANGS {
        let mut seen = Seen::default();
        for _ in 0..RUNS {
            let c = build(lang, rolls.new_tree(&mut runner).unwrap().current());
            let language = Language::from_path(Path::new(lang.path())).unwrap();
            for f in &c.files {
                assert!(parse_entities(language, f).is_ok(), "{lang:?}\n{f}");
            }
            assert_ne!(rename(&c.files[0], &c.map), c.files[0]);
            let mut pairs: Vec<_> = c.map.iter().collect();
            pairs.sort();
            assert!(pairs.iter().all(|(old, new)| old.len() != new.len()));
            assert!(pairs.windows(2).any(|w| w[0].1 > w[1].1));
            let fresh: HashSet<_> = c.map.values().collect();
            assert_eq!(fresh.len(), WORDS.len());
            assert!(!c.map.keys().any(|old| fresh.contains(old)));
            let suffix = |a: &String, b: &String| a != b && a.ends_with(b.as_str());
            for (a, new_a) in &c.map {
                assert!(!c
                    .map
                    .iter()
                    .any(|(b, new_b)| suffix(a, b) || suffix(new_a, new_b)));
            }

            let mut files = c.files.clone();
            let (text, whole) = damage(&files[0], files[0].len() / 2, None);
            files[0] = text;
            let conflicts = merge(lang, &files).outcome.conflicts();
            seen.damaged_conflict += usize::from(whole && conflicts > 0);

            let r = merge(lang, &c.files);
            let clean = r.outcome.conflicts() == 0;
            seen.entity_clean += usize::from(clean && r.strategy == MergeStrategy::Entity);
            git_identical += usize::from(r.strategy == MergeStrategy::GitIdentical);
            seen.both_edited += usize::from(r.entities.is_some_and(|e| e.both > 0));
            seen.conflict += usize::from(!clean);
            seen.named_conflict += usize::from(
                !clean
                    && conflicted(lang, &c.files, r.outcome.text())
                        .iter()
                        .any(|e| e.0.as_ref().is_some_and(|n| rename(n, &c.map) != *n)),
            );
        }
        let enough = seen.damaged_conflict >= 8
            && seen.entity_clean >= 12
            && seen.conflict >= 8
            && seen.named_conflict >= 8
            && seen.both_edited >= 12;
        assert!(enough, "{lang:?}: {seen:?} of {RUNS}");
    }
    assert!(git_identical >= 10, "{git_identical}");
}
