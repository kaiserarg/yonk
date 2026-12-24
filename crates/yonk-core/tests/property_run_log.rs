//! Check the log of one merge's conflicts (`checks/crossfile_conflicts.rs`)
//! against a model: it survives a round trip, a damaged log is `None` or a
//! valid log, and a file is linked exactly when its added code uses a name in
//! conflict in another file.
//!
//! The scan for added names is per line and infers the language from the
//! text, so these shapes are left out of the generated code (each hides a
//! name, or shows one):
//! - calls inside a Python f-string: `f"{callMe()}"`;
//! - two apostrophes in JSX text around a call: `Don't {callMe()} don't`;
//! - the last line of a multi-line Rust `"` string, when it opens another
//!   string it doesn't close: `end" + callMe("`;
//! - `//` in JSX text: `<p>http://x {callMe()}</p>`.
use std::{
    cell::Cell,
    collections::{BTreeSet, HashSet},
};

use proptest::{
    collection::vec,
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::checks::crossfile_conflicts::{
    added_by_either, added_identifiers, is_code_path, short_name, Link, RunLog,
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

/// Run `case` on generated input. It returns which interesting things
/// happened; each must happen in at least its floor of the (at least 256)
/// cases. Floors are about half of what the fixed seed gives.
fn run<S: Strategy, const N: usize>(
    strategy: &S,
    floors: [(&str, u32); N],
    case: impl Fn(S::Value) -> Result<[bool; N], TestCaseError>,
) {
    let counts: [Cell<u32>; N] = std::array::from_fn(|_| Cell::new(0));
    TestRunner::new(config())
        .run(strategy, |input| {
            for (count, seen) in counts.iter().zip(case(input)?) {
                count.set(count.get() + u32::from(seen));
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    for ((what, floor), count) in floors.iter().zip(&counts) {
        println!("{what}: {} cases", count.get());
        assert!(
            count.get() >= *floor,
            "{what}: only {} cases, want {floor}",
            count.get()
        );
    }
}

/// Paths a careless log would mix up.
const PATHS: [&str; 8] = [
    "a.go", "a b.go", "a\tb.go", "a\nb.go", "a\\tb.go", "q\"'.ts", "é/ü.py", "",
];
/// Last segments that code spells, so a use of one links.
const LINKABLE: [&str; 4] = ["setA", "$x1", "_yy", "été"];
/// Last segments that no code spells, or that are too short to link.
const NOT_LINKABLE: [&str; 5] = ["go", "say hi", "a\tb", "it's", ""];
/// Names the generated code uses.
const USED: [&str; 7] = ["setA", "$x1", "_yy", "été", "go", "other", "say"];
/// Names that only appear in strings and comments.
const HIDDEN: [&str; 3] = ["hiddenA", "setHidden", "çaché"];

/// Characters that mean something to the log or to the scan for names.
fn odd_text(len: std::ops::Range<usize>) -> impl Strategy<Value = String> {
    let chars = vec![
        'a', 'n', 't', 'r', '1', '_', ' ', '\t', '\n', '\r', '\\', '"', '\'', '`', '/', 'é',
        '\u{a0}', '\u{2028}', '🦀',
    ];
    vec(select(chars), len).prop_map(String::from_iter)
}

fn path() -> impl Strategy<Value = String> {
    prop_oneof![8 => select(&PATHS[..]).prop_map(str::to_owned), 1 => odd_text(0..8)]
}

/// An entity name and the name a use of it spells, which is never taken from
/// `short_name`: it is part of the model.
#[derive(Debug, Clone)]
struct Entity {
    name: String,
    short: Option<&'static str>,
}

fn entity() -> impl Strategy<Value = Entity> {
    let last = prop_oneof![
        3 => select(&LINKABLE[..]).prop_map(|s| (s, Some(s))),
        1 => select(&NOT_LINKABLE[..]).prop_map(|s| (s, None)),
    ];
    let qualifier = select(vec!["", "T.", "S::", "p/"]);
    (qualifier, last, select(vec!["", "#2"])).prop_map(|(q, (last, short), suffix)| Entity {
        name: format!("{q}{last}{suffix}"),
        short,
    })
}

fn names() -> impl Strategy<Value = Vec<String>> {
    vec(select(&USED[..]).prop_map(str::to_owned), 0..4)
}

/// What one merge records, before it is a [`RunLog`].
#[derive(Debug, Clone)]
struct Model {
    key: String,
    conflicts: Vec<(String, Entity)>,
    clean: Vec<(String, Vec<String>)>,
    /// In the order they were found, with duplicates.
    links: Vec<Link>,
}

fn link() -> impl Strategy<Value = Link> {
    (path(), path(), entity(), any::<bool>()).prop_map(|(path, conflict, entity, kept_conflict)| {
        Link {
            path,
            conflict,
            entity: entity.name,
            kept_conflict,
        }
    })
}

fn model() -> impl Strategy<Value = Model> {
    // Repeat some links, with either outcome, and mix the order.
    let links = vec((link(), any::<bool>(), any::<bool>()), 0..5)
        .prop_map(|links| {
            let mut all = Vec::new();
            for (link, again, kept_conflict) in links {
                if again {
                    all.push(Link {
                        kept_conflict,
                        ..link.clone()
                    });
                }
                all.push(link);
            }
            all
        })
        .prop_shuffle();
    (
        prop_oneof![Just("abc GITHEAD_x".to_owned()), odd_text(0..8)],
        vec((path(), entity()), 0..5),
        vec((path(), names()), 0..4),
        links,
    )
        .prop_map(|(key, conflicts, clean, links)| Model {
            key,
            conflicts,
            clean,
            links,
        })
}

impl Model {
    fn log(&self) -> RunLog {
        let mut log = RunLog {
            key: self.key.clone(),
            conflicts: self
                .conflicts
                .iter()
                .map(|(p, e)| (p.clone(), e.name.clone()))
                .collect(),
            clean: self.clean.clone(),
            links: Vec::new(),
            ..RunLog::default()
        };
        for link in &self.links {
            log.add_link(link.clone());
        }
        log
    }

    /// The first conflict outside `path` whose name `used` holds.
    fn conflict_used_by(&self, path: &str, used: &BTreeSet<String>) -> Option<(&str, &str)> {
        for (p, e) in &self.conflicts {
            if p != path && e.short.is_some_and(|s| used.contains(s)) {
                return Some((p, &e.name));
            }
        }
        None
    }
}

/// The entries of `log` in the order `render` writes them.
fn entries(log: &RunLog) -> Vec<String> {
    let conflicts = log.conflicts.iter().map(|c| format!("conflict {c:?}"));
    let clean = log.clean.iter().map(|c| format!("clean {c:?}"));
    let links = log.links.iter().map(|l| format!("{l:?}"));
    let tests = log.tests.iter().map(|t| format!("tests {t:?}"));
    let rivals = log.rivals.iter().map(|r| format!("rival {r:?}"));
    conflicts
        .chain(clean)
        .chain(links)
        .chain(tests)
        .chain(rivals)
        .collect()
}

#[test]
fn round_trip() {
    let floors = [
        ("tab or newline in a field", 115),
        ("duplicate link", 75),
        ("empty clean list", 35),
    ];
    run(&model(), floors, |model| {
        let mut log = model.log();
        let mut want: Vec<Link> = Vec::new();
        log.links.clear();
        for link in &model.links {
            let new = !want.iter().any(|l| {
                (&l.path, &l.conflict, &l.entity) == (&link.path, &link.conflict, &link.entity)
            });
            prop_assert_eq!(log.add_link(link.clone()), new, "{:?}", link);
            if new {
                want.push(link.clone());
            }
        }
        // The first link's outcome wins.
        prop_assert_eq!(&log.links, &want);

        let text = log.render();
        let back = RunLog::parse(&text);
        prop_assert_eq!(back.as_ref(), Some(&log), "{:?}", text);
        let back = back.unwrap();
        for path in PATHS
            .iter()
            .copied()
            .chain(want.iter().map(|l| &*l.conflict))
        {
            let to: Vec<&Link> = want.iter().filter(|l| l.conflict == path).collect();
            prop_assert_eq!(log.links_to(path), to.clone());
            prop_assert_eq!(back.links_to(path), to);
        }

        let odd = |s: &str| s.contains(['\t', '\n', '\r']);
        Ok([
            odd(&log.key)
                || log.conflicts.iter().any(|(p, n)| odd(p) || odd(n))
                || log.clean.iter().any(|(p, _)| odd(p))
                || want
                    .iter()
                    .any(|l| odd(&l.path) || odd(&l.conflict) || odd(&l.entity)),
            want.len() < model.links.len(),
            log.clean.iter().any(|(_, names)| names.is_empty()),
        ])
    });
}

#[derive(Debug, Clone)]
enum Damage {
    /// Keep the text before a char boundary: a write that did not finish.
    Cut(Index),
    Insert(Index, String),
    Garbage(String),
    KeyedGarbage(String),
}

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        3 => any::<Index>().prop_map(Damage::Cut),
        3 => (any::<Index>(), odd_text(1..6)).prop_map(|(at, s)| Damage::Insert(at, s)),
        1 => odd_text(0..40).prop_map(Damage::Garbage),
        1 => odd_text(0..40).prop_map(Damage::KeyedGarbage),
    ]
}

/// A char boundary of `text`, both ends included.
fn boundary(text: &str, at: &Index) -> usize {
    let all: Vec<usize> = (0..=text.len())
        .filter(|&i| text.is_char_boundary(i))
        .collect();
    *at.get(&all)
}

/// Test files, some of them broken, for `rival_tests`.
fn js_text(pieces: std::ops::Range<usize>) -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        6 => select(vec![
            "describe('s', () => {\n",
            "  it('a', () => { setA() })\n",
            "  it(\"b\\\"é\", () => { setA(1) })\n",
            "  test('c', () => {\n    $x1(setA)\n  })\n",
            "  it('open\n",
            "it(\n",
            "})\n",
        ]).prop_map(str::to_owned),
        1 => odd_text(0..8),
    ];
    vec(piece, pieces).prop_map(|p| format!("describe('s', () => {{\n{}", p.concat()))
}

#[test]
fn torn_or_garbage() {
    let strategy = (
        model(),
        damage(),
        path(),
        (js_text(0..2), js_text(2..7), js_text(2..7)),
    );
    let floors = [
        ("no log", 18),
        ("a log", 105),
        ("cut", 45),
        ("rival tests", 15),
    ];
    run(&strategy, floors, |(model, damage, path, texts)| {
        let whole = model.log();
        let mut text = whole.render();
        let mut cut = false;
        match damage {
            Damage::Cut(at) => {
                text.truncate(boundary(&text, &at));
                cut = true;
            }
            Damage::Insert(at, s) => text.insert_str(boundary(&text, &at), &s),
            Damage::Garbage(s) => text = s,
            Damage::KeyedGarbage(s) => text = format!("key\t{s}"),
        }
        let parsed = RunLog::parse(&text);
        prop_assert_eq!(parsed.is_some(), text.starts_with("key\t"), "{:?}", text);
        if let Some(log) = &parsed {
            let back = RunLog::parse(&log.render());
            prop_assert_eq!(back.as_ref(), Some(log), "{:?}", text);
            let complete = text.matches('\n').count();
            if cut && complete > 0 {
                // Every complete line is read; the torn one adds an entry at most.
                prop_assert_eq!(&log.key, &whole.key);
                let (got, want) = (entries(log), entries(&whole));
                prop_assert_eq!(&got[..complete - 1], &want[..complete - 1], "{:?}", text);
                prop_assert!(got.len() <= complete, "{:?}: {:?}", text, got);
            }
        }

        // Nothing panics on a damaged log or on damaged code.
        let mut log = parsed.clone().unwrap_or_else(|| whole.clone());
        let (base, ours, theirs) = &texts;
        for (b, o, t) in [
            (base, ours, theirs),
            (&text, ours, base),
            (ours, &text, &path),
        ] {
            let mut union = added_identifiers(b, o);
            union.extend(added_identifiers(b, t));
            let used = added_by_either(b, o, t);
            prop_assert_eq!(&used, &union);
            if let Some((file, _)) = log.conflict_used_by(&path, &used) {
                prop_assert_ne!(file, &path);
            }
        }
        let names: Vec<String> = log.conflicts.iter().map(|(_, n)| n.clone()).collect();
        prop_assert!(log
            .clean_users_of(&path, &names)
            .iter()
            .all(|(p, _)| *p != path));
        for s in names.iter().chain([&text, &path]) {
            is_code_path(s);
            short_name(s);
        }
        let rivals = log.rival_tests("x.test.ts", base, ours, theirs);
        if let Some(r) = &rivals {
            let conflict = (r.conflict.clone(), r.entity.clone());
            prop_assert!(log.conflicts.contains(&conflict), "{:?}", r);
            prop_assert!(!r.message("x.test.ts").is_empty());
        }
        log.links_to(&path);
        log.add_link(Link {
            path: path.clone(),
            conflict: text,
            entity: path,
            kept_conflict: true,
        });
        prop_assert_eq!(RunLog::parse(&log.render()), Some(log));
        Ok([parsed.is_none(), parsed.is_some(), cut, rivals.is_some()])
    });
}

#[test]
fn conflict_used_by_matches_model() {
    // Often ask about a file that has a conflict itself.
    let asked = prop_oneof![
        path().prop_map(Err),
        any::<Index>().prop_map(Ok::<Index, String>),
    ];
    let strategy = (model(), asked, names(), vec(entity(), 0..4));
    let floors = [
        ("linked", 20),
        ("not linked", 105),
        ("only its own conflict", 5),
        ("earlier clean file linked", 24),
    ];
    run(&strategy, floors, |(model, asked, used, entities)| {
        let path = match asked {
            Ok(_) if model.conflicts.is_empty() => String::new(),
            Ok(at) => at.get(&model.conflicts).0.clone(),
            Err(path) => path,
        };
        let used: BTreeSet<String> = used.into_iter().collect();
        let names: Vec<String> = entities.iter().map(|e| e.name.clone()).collect();
        let want = model.conflict_used_by(&path, &used);
        let mut users = Vec::new();
        for (p, added) in model.clean.iter().filter(|(p, _)| *p != path) {
            for e in &entities {
                if e.short.is_some_and(|s| added.iter().any(|a| a == s)) {
                    users.push((p.as_str(), e.name.as_str()));
                }
            }
        }
        // The driver answers from a log it reads back from disk.
        let log = model.log();
        let back = RunLog::parse(&log.render()).expect("a rendered log parses");
        for log in [&log, &back] {
            prop_assert_eq!(log.conflict_used_by(&path, &used), want);
            prop_assert_eq!(log.clean_users_of(&path, &names), users.clone());
        }
        let own = model
            .conflicts
            .iter()
            .any(|(p, e)| *p == path && e.short.is_some_and(|s| used.contains(s)));
        Ok([
            want.is_some(),
            want.is_none(),
            want.is_none() && own,
            !users.is_empty(),
        ])
    });
}

/// The language of all versions of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Js,
    Go,
    Python,
    Rust,
}

impl Lang {
    /// The first line of every version, which shows the language.
    fn marker(self) -> &'static str {
        match self {
            Lang::Js => "const z = {};",
            Lang::Go => "package p; var z = T{}",
            Lang::Python => "import os",
            Lang::Rust => "fn z() {}",
        }
    }
}

/// A quote whose strings may span lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Multi {
    Tick,
    Triple,
}

/// The shapes that need the language or the other lines to be read.
const SHAPES: [&str; 5] = [
    "floor division",
    "lifetime or char literal",
    "regex literal",
    "template literal",
    "multi-line string",
];

/// A line of code and the identifiers it uses outside strings and comments.
#[derive(Debug, Clone)]
struct Line {
    text: String,
    ids: Vec<&'static str>,
    /// Every name on the line, strings included. They all count when the line
    /// has a string (`closes`) that may be the code between two strings,
    /// because a line of either version leaves such a string open (`opens`).
    unsure_ids: Vec<&'static str>,
    closes: Option<Multi>,
    opens: Option<Multi>,
    hides: bool,
    unclosed: bool,
    /// Its index in `SHAPES`.
    shape: Option<usize>,
}

/// The shapes of `line` that fit `lang`: the common ones (`//` comments and
/// `'` strings only where the language has them), and those of `SHAPES`.
fn shapes(lang: Lang) -> (Vec<u8>, Vec<u8>) {
    match lang {
        Lang::Js => ((0..=10).collect(), vec![20, 21, 22, 30, 31, 32, 40, 41, 42]),
        Lang::Go => ((0..=10).collect(), vec![40, 41, 42]),
        Lang::Python => (vec![0, 1, 3, 5, 6, 7, 9], vec![11, 12, 43, 44]),
        Lang::Rust => (vec![0, 2, 3, 4, 5, 6, 8, 9, 10], vec![13, 14]),
    }
}

fn line(lang: Lang) -> impl Strategy<Value = Line> {
    use Multi::{Tick, Triple};
    let (common, special) = shapes(lang);
    (
        prop_oneof![select(common), select(special)],
        select(&USED[..]),
        select(&USED[..]),
        select(&HIDDEN[..]),
    )
        .prop_map(|(shape, a, b, h)| {
            let (text, ids) = match shape {
                0 => (format!("{a}({b})"), vec![a, b]),
                1 => (
                    format!(r#"v := {a}("a\"{h}" + '{h}', `{h}`) + {b}"#),
                    vec!["v", a, b],
                ),
                2 => (format!("{a}() // {h}"), vec![a]),
                3 => (format!("{a}(0x1f, 1e9)"), vec![a]),
                4 => (format!("// {h}"), vec![]),
                5 => (String::new(), vec![]),
                // An apostrophe in JSX text.
                6 => (format!("<p>Don't {{{a}()}}</p>"), vec!["p", "Don", "t", a]),
                // The last line of a multi-line string.
                7 => (format!("end` + {a}({b})"), vec!["end", a, b]),
                // An unclosed quote hides neither later strings nor comments.
                8 => (
                    format!("<p>Don't {{{a}(\"{h}\")}} // {h}"),
                    vec!["p", "Don", "t", a],
                ),
                9 => (format!("}}{a}.{b};"), vec![a, b]),
                // A division is no regex.
                10 => (format!("({a} / {b}) // {h}"), vec![a, b]),
                // Python's floor division, also on a continuation line.
                11 => (format!("v = {a} // {b}(\"{h}\")"), vec!["v", a, b]),
                12 => (format!("// {a}({b})"), vec![a, b]),
                // Rust's lifetimes and char literals.
                13 => (
                    format!("fn f<'a>(p: {a}<'a>) -> {b}<'a>"),
                    vec!["fn", "f", "a", "p", a, b],
                ),
                14 => (
                    format!(r#"v = ('"', {a}("{h}"), '\'', {b}("{h}"))"#),
                    vec!["v", a, b],
                ),
                // Regex literals; one with a quote makes every name count.
                20 => (
                    format!(r#"/"/.test({a}("{h}"), {b})"#),
                    vec!["test", a, h, b],
                ),
                21 => (format!(r"/x\//.test({a}({b}))"), vec!["x", "test", a, b]),
                22 => (
                    format!(r#"if ({b}) /['"]/.test({a}("{h}"))"#),
                    vec!["if", b, "test", a, h],
                ),
                // Template literals, and the middle line of one.
                30 => (format!("`{h} ${{{a}({b})}} http://{h}`"), vec![a, b]),
                31 => (
                    format!("`{h} ${{{a}({{v: `{h} ${{{b}(\"{h}\")}}`}})}}`"),
                    vec![a, "v", b],
                ),
                32 => (format!("http://x/${{{a}()}}"), vec!["http", "x", a]),
                // The first line of a multi-line string, and last lines that
                // open another string with the same quote.
                40 => (format!("v = {a}(`{h}"), vec!["v", a, h]),
                41 => (format!("end` + {a}(`{h}`)"), vec!["end", a, h]),
                42 => (format!("end` + {a}(`"), vec!["end"]),
                43 => (format!("v = {a}(\"\"\"{h}"), vec!["v", a, h]),
                _ => (format!("end\"\"\" + {a}(\"\"\"{h}"), vec!["end", h]),
            };
            let unsure_ids = match shape {
                1 => vec!["v", a, "a", h, b],
                30 => vec![h, a, b, "http"],
                31 => vec![h, a, "v", b],
                42 => vec!["end", a],
                44 => vec!["end", a, h],
                _ => ids.clone(),
            };
            Line {
                text,
                ids,
                unsure_ids,
                closes: match shape {
                    1 | 30 | 31 | 42 => Some(Tick),
                    44 => Some(Triple),
                    _ => None,
                },
                opens: match shape {
                    7 | 40 | 41 => Some(Tick),
                    43 => Some(Triple),
                    _ => None,
                },
                hides: matches!(shape, 1 | 2 | 4 | 8 | 10 | 11 | 14 | 30 | 31),
                unclosed: matches!(shape, 6..=8 | 40 | 41 | 43),
                shape: match shape {
                    11 | 12 => Some(0),
                    13 | 14 => Some(1),
                    20..=22 => Some(2),
                    30..=32 => Some(3),
                    41 | 42 | 44 => Some(4),
                    _ => None,
                },
            }
        })
}

/// One version of a file: the language's marker line, its lines, each with an
/// indent, and line ending.
#[derive(Debug, Clone)]
struct Version {
    lang: Lang,
    lines: Vec<(&'static str, Line)>,
    crlf: bool,
}

const INDENTS: [&str; 3] = ["", "\t", "    "];

impl Version {
    fn text(&self) -> String {
        let end = if self.crlf { "\r\n" } else { "\n" };
        std::iter::once(format!("{}{end}", self.lang.marker()))
            .chain(
                self.lines
                    .iter()
                    .map(|(indent, l)| format!("{indent}{}{end}", l.text)),
            )
            .collect()
    }

    /// The lines whose text `base` lacks.
    fn added<'a>(&'a self, base: &Version) -> Vec<&'a Line> {
        let old: HashSet<&str> = base.lines.iter().map(|(_, l)| &*l.text).collect();
        self.lines
            .iter()
            .map(|(_, l)| l)
            .filter(|l| !old.contains(&*l.text))
            .collect()
    }

    fn added_ids(&self, base: &Version) -> BTreeSet<String> {
        self.ids(self.added(base), base)
    }

    fn all_ids(&self, base: &Version) -> BTreeSet<String> {
        self.ids(self.lines.iter().map(|(_, l)| l), base)
    }

    /// The names `lines` of this version use, next to `base`.
    fn ids<'a>(
        &self,
        lines: impl IntoIterator<Item = &'a Line>,
        base: &Version,
    ) -> BTreeSet<String> {
        lines
            .into_iter()
            .flat_map(|l| {
                if self.unsure(l, base) {
                    &l.unsure_ids
                } else {
                    &l.ids
                }
            })
            .map(|s| s.to_string())
            .collect()
    }

    /// Whether a string on `line` may be the code between two strings.
    fn unsure(&self, line: &Line, base: &Version) -> bool {
        let mut all = base.lines.iter().chain(&self.lines);
        line.closes.is_some() && all.any(|(_, l)| l.opens == line.closes)
    }
}

fn version() -> impl Strategy<Value = Version> {
    select(vec![Lang::Js, Lang::Go, Lang::Python, Lang::Rust]).prop_flat_map(|lang| {
        (vec((select(&INDENTS[..]), line(lang)), 0..5), any::<bool>())
            .prop_map(move |(lines, crlf)| Version { lang, lines, crlf })
    })
}

/// Keep, drop, re-indent and move lines of `base`, and insert new ones.
fn side(base: Version) -> impl Strategy<Value = Version> {
    let (n, lang) = (base.lines.len(), base.lang);
    (
        vec((0..6u8, select(&INDENTS[..]), any::<Index>()), n),
        vec((any::<Index>(), select(&INDENTS[..]), line(lang)), 0..5),
        prop::bool::weighted(0.2),
    )
        .prop_map(move |(edits, new, flip)| {
            let mut lines = Vec::new();
            for ((indent, line), (edit, other, at)) in base.lines.iter().zip(edits) {
                match edit {
                    0 => {}
                    1 => lines.push((other, line.clone())),
                    2 => lines.insert(at.index(lines.len() + 1), (*indent, line.clone())),
                    _ => lines.push((*indent, line.clone())),
                }
            }
            for (at, indent, line) in new {
                lines.insert(at.index(lines.len() + 1), (indent, line));
            }
            Version {
                lang,
                lines,
                crlf: base.crlf != flip,
            }
        })
}

fn versions() -> impl Strategy<Value = [Version; 3]> {
    version()
        .prop_flat_map(|base| (Just(base.clone()), side(base.clone()), side(base)))
        .prop_map(|(b, o, t)| [b, o, t])
}

#[test]
fn added_identifiers_match_model() {
    let strategy = (versions(), select(&INDENTS[..]));
    let floors = [
        ("name only in unchanged lines", 90),
        ("new name", 75),
        ("hidden name", 50),
        ("unclosed quote", 35),
        (SHAPES[0], 7),
        (SHAPES[1], 17),
        (SHAPES[2], 12),
        (SHAPES[3], 12),
        (SHAPES[4], 28),
        ("string read as code", 20),
    ];
    run(&strategy, floors, |([base, ours, theirs], indent)| {
        let (b, o, t) = (base.text(), ours.text(), theirs.text());
        let (want_o, want_t) = (ours.added_ids(&base), theirs.added_ids(&base));
        prop_assert_eq!(&added_identifiers(&b, &o), &want_o, "{:?} {:?}", b, o);
        prop_assert_eq!(&added_identifiers(&b, &t), &want_t, "{:?} {:?}", b, t);
        let either: BTreeSet<String> = want_o.union(&want_t).cloned().collect();
        prop_assert_eq!(added_by_either(&b, &o, &t), either);

        // Layout alone adds nothing.
        let mut same = base.clone();
        same.crlf = !same.crlf;
        for (i, _) in &mut same.lines {
            *i = indent;
        }
        for same in [&b, &same.text()] {
            let got = added_identifiers(&b, same);
            prop_assert!(got.is_empty(), "{:?} {:?}: {:?}", b, same, got);
        }

        let added = ours.added(&base);
        let shape = |i| added.iter().any(|l| l.shape == Some(i));
        Ok([
            ours.all_ids(&base).difference(&want_o).next().is_some(),
            !want_o.is_empty(),
            added.iter().any(|l| l.hides),
            added.iter().any(|l| l.unclosed),
            shape(0),
            shape(1),
            shape(2),
            shape(3),
            shape(4),
            added.iter().any(|l| ours.unsure(l, &base)),
        ])
    });
}

#[test]
fn texts_link_end_to_end() {
    let floors = [
        ("name in an added line", 34),
        ("name only in unchanged lines", 18),
    ];
    let strategy = (model(), path(), versions());
    run(&strategy, floors, |(model, path, [base, ours, theirs])| {
        let used = added_by_either(&base.text(), &ours.text(), &theirs.text());
        let mut added = ours.added_ids(&base);
        added.extend(theirs.added_ids(&base));
        let log = RunLog::parse(&model.log().render()).expect("a rendered log parses");
        let want = model.conflict_used_by(&path, &added);
        prop_assert_eq!(log.conflict_used_by(&path, &used), want);
        // Some conflict elsewhere is used, but only by code nobody added.
        let mut all = ours.all_ids(&base);
        all.extend(theirs.all_ids(&base));
        let old_use = model.conflict_used_by(&path, &all).is_some();
        Ok([want.is_some(), want.is_none() && old_use])
    });
}
