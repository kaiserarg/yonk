//! `radar::entity_changes` reports every changed definition and no unchanged
//! one.
//!
//! `reports_exactly_the_changed_entities` and `symbol_query_is_exact` edit a
//! small model of a file and compare the answer with what the model says
//! changed; the model never asks the parser. `unsplittable_is_one_file_change`
//! and `never_panics` take broken text and raw bytes.
use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use yonk_core::parse::parse_entities;
use yonk_core::radar::{entity_changes, ChangeKind, EntityChange};
use yonk_core::{EntityKind, Language};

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

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<String, usize>>);

impl Counts {
    fn hit_if(&self, cond: bool, name: &str) {
        if cond {
            *self.0.borrow_mut().entry(name.to_string()).or_default() += 1;
        }
    }

    fn at_least(&self, floor: usize, names: &[&str]) {
        let counts = self.0.borrow();
        for name in names {
            let n = counts.get(*name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

// --- The model ---

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lang {
    Ts,
    Py,
    Go,
    Rust,
    Java,
}
use Lang::*;

const LANGS: [&str; 5] = ["Ts", "Py", "Go", "Rust", "Java"];

impl Lang {
    fn path(self) -> &'static str {
        match self {
            Ts => "src/a.ts",
            Py => "src/a.py",
            Go => "a.go",
            Rust => "src/a.rs",
            Java => "src/A.java",
        }
    }
}

/// A function, a class with members, or a member. Ids are unique in a pair
/// of versions, and an edit always raises a version, so it never undoes one.
#[derive(Debug, Clone)]
struct Def {
    id: usize,
    is_class: bool,
    /// Version of the signature, or of the class header.
    sig: u8,
    /// Version of the body (never raised on a class).
    body: u8,
    /// Version of the comment after the definition; 0 is no comment.
    note: u8,
    kids: Vec<Def>,
}

type Row = (String, EntityKind, ChangeKind);

/// What the model says about one entity: its versions and the texts its
/// source must contain.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    kind: EntityKind,
    versions: (u8, u8),
    needles: Vec<String>,
}

#[derive(Debug, Clone)]
struct Model {
    lang: Lang,
    defs: Vec<Def>,
}

impl Model {
    fn make(&self, is_class: bool, members: usize, next: &mut usize) -> Def {
        let mut fresh = |is_class| {
            *next += 1;
            Def {
                id: *next,
                is_class,
                sig: 0,
                body: 0,
                note: 0,
                kids: Vec::new(),
            }
        };
        // Java has no top-level functions.
        let is_class = is_class || self.lang == Java;
        let mut d = fresh(is_class);
        if is_class {
            // Never an empty class: without members its header is all of it.
            d.kids = (0..members.max(1)).map(|_| fresh(false)).collect();
        }
        d
    }

    fn header(&self, d: &Def) -> String {
        let (id, sig) = (d.id, d.sig);
        match self.lang {
            Ts | Java => format!("class K{id} extends B{id}v{sig} {{\n\n"),
            Py => format!("class K{id}(B{id}v{sig}):\n\n"),
            Rust => format!("impl K{id} where B{id}v{sig}: Sized {{\n\n"),
            Go => format!("type K{id} struct{{ B{id}v{sig} int }}\n\n"),
        }
    }

    fn function(&self, d: &Def, class: Option<usize>) -> String {
        let Def { id, sig, body, .. } = *d;
        let name = format!("{}{id}", if class.is_some() { "m" } else { "f" });
        let pad = if class.is_some() && self.lang != Go {
            "    "
        } else {
            ""
        };
        let (head, end) = match (self.lang, class) {
            (Ts, None) => (format!("function {name}(p{sig}: number) {{"), ";"),
            (Ts, Some(_)) => (format!("{name}(p{sig}: number) {{"), ";"),
            (Py, None) => (format!("def {name}(p{sig}):"), ""),
            (Py, Some(_)) => (format!("def {name}(self, p{sig}):"), ""),
            (Go, None) => (format!("func {name}(p{sig} int) {{"), ""),
            (Go, Some(c)) => (format!("func (r *K{c}) {name}(p{sig} int) {{"), ""),
            (Rust, _) => (format!("fn {name}(p{sig}: u8) {{"), ";"),
            (Java, _) => (format!("void {name}(int p{sig}) {{"), ";"),
        };
        let close = if self.lang == Py {
            String::new()
        } else {
            format!("{pad}}}\n")
        };
        format!("{pad}{head}\n{pad}    step({id}, {body}){end}\n{close}")
    }

    /// A blank line after every item, so no comment touches the definition
    /// after it (it would belong to that definition).
    fn render(&self) -> String {
        let comment = |d: &Def, pad: &str| match (d.note, self.lang) {
            (0, _) => String::new(),
            (v, Py) => format!("{pad}# note {} {v}\n\n", d.id),
            (v, _) => format!("{pad}// note {} {v}\n\n", d.id),
        };
        let mut s = String::from(if self.lang == Go { "package p\n\n" } else { "" });
        for d in &self.defs {
            if d.is_class {
                s += &self.header(d);
                for k in &d.kids {
                    s += &self.function(k, Some(d.id));
                    s.push('\n');
                    s += &comment(k, if self.lang == Go { "" } else { "    " });
                }
                if !matches!(self.lang, Py | Go) {
                    s += "}\n\n";
                }
            } else {
                s += &self.function(d, None);
                s.push('\n');
            }
            s += &comment(d, "");
        }
        s
    }

    /// Every entity by name (unique in the model).
    fn items(&self) -> BTreeMap<String, Item> {
        let mut out = BTreeMap::new();
        let item = |d: &Def, kind, needles| Item {
            kind,
            versions: (d.sig, d.body),
            needles,
        };
        let code = |d: &Def| vec![format!("p{}", d.sig), format!("step({}, {})", d.id, d.body)];
        for d in &self.defs {
            if !d.is_class {
                let name = format!("f{}", d.id);
                out.insert(name, item(d, EntityKind::Function, code(d)));
                continue;
            }
            let kind = match self.lang {
                Go => EntityKind::Type,
                _ => EntityKind::Class,
            };
            let header = vec![format!("B{}v{}", d.id, d.sig)];
            out.insert(format!("K{}", d.id), item(d, kind, header));
            for k in &d.kids {
                let name = format!("K{}.m{}", d.id, k.id);
                out.insert(name, item(k, EntityKind::Method, code(k)));
            }
        }
        out
    }

    /// Ids in file order, to tell a pure reorder.
    fn order(&self) -> Vec<usize> {
        let ids = |d: &Def| {
            let kids: Vec<usize> = d.kids.iter().map(|k| k.id).collect();
            [vec![d.id], kids].concat()
        };
        self.defs.iter().flat_map(ids).collect()
    }

    fn apply(&mut self, op: &Op, next: &mut usize) {
        if let Op::Add(at, is_class, members) = op {
            let new = self.make(*is_class, *members, next);
            let classes = self.defs.iter_mut().filter(|d| d.is_class);
            let mut classes: Vec<_> = classes.collect();
            // A plain function joins a class half of the time.
            if !new.is_class && at.index(2) == 0 && !classes.is_empty() {
                let n = classes.len();
                let kids = &mut classes[at.index(n)].kids;
                kids.insert(at.index(kids.len() + 1), new);
            } else {
                self.defs.insert(at.index(self.defs.len() + 1), new);
            }
            return;
        }
        // Every (list, position): `None` is the top level, `Some` a class.
        let mut all: Vec<(Option<usize>, usize)> = Vec::new();
        for (i, d) in self.defs.iter().enumerate() {
            all.push((None, i));
            all.extend((0..d.kids.len()).map(|k| (Some(i), k)));
        }
        let (Op::Body(at) | Op::Sig(at) | Op::Delete(at) | Op::Move(at, _) | Op::Note(at)) = op
        else {
            return;
        };
        if all.is_empty() {
            return;
        }
        let (class, i) = all[at.index(all.len())];
        let list = match class {
            None => &mut self.defs,
            Some(c) => &mut self.defs[c].kids,
        };
        match op {
            Op::Body(_) if !list[i].is_class => list[i].body += 1,
            Op::Body(_) | Op::Sig(_) => list[i].sig += 1,
            Op::Delete(_) if class.is_none() || list.len() > 1 => {
                list.remove(i);
            }
            Op::Move(_, to) => {
                let d = list.remove(i);
                list.insert(to.index(list.len() + 1), d);
            }
            // Python: only top-level comments; an indented one could belong
            // to the function above it.
            Op::Note(_) if class.is_none() || self.lang != Py => list[i].note += 1,
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
enum Op {
    /// Edit a body (a class: its header).
    Body(Index),
    Sig(Index),
    Delete(Index),
    Move(Index, Index),
    Note(Index),
    Add(Index, bool, usize),
}

/// Two versions of a file; `None` where it does not exist.
#[derive(Debug, Clone)]
struct Pair {
    lang: Lang,
    base: Option<Model>,
    tip: Option<Model>,
}

impl Pair {
    fn bytes(&self) -> [Option<Vec<u8>>; 2] {
        [&self.base, &self.tip].map(|m| m.as_ref().map(|m| m.render().into_bytes()))
    }

    fn items(&self) -> [BTreeMap<String, Item>; 2] {
        [&self.base, &self.tip].map(|m| m.as_ref().map(Model::items).unwrap_or_default())
    }

    /// The changed entities, sorted; order and comments don't count.
    fn expected(&self) -> Vec<Row> {
        let [old, new] = self.items();
        let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
        let mut rows: Vec<Row> = Vec::new();
        for name in names {
            let change = match (old.get(name), new.get(name)) {
                (None, _) => ChangeKind::Added,
                (_, None) => ChangeKind::Deleted,
                (Some(a), Some(b)) if a.versions != b.versions => ChangeKind::Modified,
                _ => continue,
            };
            let kind = new.get(name).or(old.get(name)).unwrap().kind;
            rows.push((name.clone(), kind, change));
        }
        rows
    }
}

fn lang() -> impl Strategy<Value = Lang> {
    prop::sample::select(vec![Ts, Py, Go, Rust, Java])
}

fn move_op() -> impl Strategy<Value = Op> {
    (any::<Index>(), any::<Index>()).prop_map(|(i, to)| Op::Move(i, to))
}

fn note_op() -> impl Strategy<Value = Op> {
    any::<Index>().prop_map(Op::Note)
}

fn op() -> impl Strategy<Value = Op> {
    let at = any::<Index>;
    prop_oneof![
        at().prop_map(Op::Body),
        at().prop_map(Op::Sig),
        at().prop_map(Op::Delete),
        move_op(),
        note_op(),
        (at(), any::<bool>(), 1usize..4).prop_map(|(i, c, m)| Op::Add(i, c, m)),
    ]
}

fn pair() -> impl Strategy<Value = Pair> {
    let ops = prop_oneof![
        6 => prop::collection::vec(op(), 0..=5),
        1 => prop::collection::vec(move_op(), 1..=5),
        1 => prop::collection::vec(note_op(), 1..=5),
    ];
    // Which side does not exist: 0 the base, 1 the tip, else none.
    let missing = prop_oneof![8 => Just(2u8), 1 => Just(0), 1 => Just(1)];
    (
        lang(),
        prop::collection::vec((any::<bool>(), 1usize..4), 1..=6),
        ops,
        missing,
    )
        .prop_map(|(lang, defs, ops, missing)| {
            let mut next = 0;
            let mut base = Model {
                lang,
                defs: Vec::new(),
            };
            for (is_class, members) in defs {
                let def = base.make(is_class, members, &mut next);
                base.defs.push(def);
            }
            let mut tip = base.clone();
            for op in &ops {
                tip.apply(op, &mut next);
            }
            Pair {
                lang,
                base: (missing != 0).then_some(base),
                tip: (missing != 1).then_some(tip),
            }
        })
}

// --- Checks ---

fn ask(path: &str, sides: &[Option<Vec<u8>>; 2], symbol: Option<&str>) -> Vec<EntityChange> {
    entity_changes(path, sides[0].as_deref(), sides[1].as_deref(), symbol)
}

/// The named changes, sorted, and how many are unnamed.
fn rows(changes: &[EntityChange]) -> (Vec<Row>, usize) {
    let mut named: Vec<Row> = changes
        .iter()
        .filter_map(|c| Some((c.name.clone()?, c.kind?, c.change)))
        .collect();
    named.sort_by(|a, b| a.0.cmp(&b.0));
    let unnamed = changes.len() - named.len();
    (named, unnamed)
}

/// `got` is one file-level change that fits which sides exist.
fn check_file_level(
    got: &[EntityChange],
    sides: &[Option<Vec<u8>>; 2],
) -> Result<(), TestCaseError> {
    let [base, tip] = sides;
    let change = match (base, tip) {
        (None, _) => ChangeKind::Added,
        (_, None) => ChangeKind::Deleted,
        _ => ChangeKind::File,
    };
    let want = EntityChange {
        name: None,
        kind: None,
        label: None,
        change,
        theirs: tip.clone().and_then(|t| String::from_utf8(t).ok()),
    };
    prop_assert_eq!(got, &[want][..]);
    Ok(())
}

#[test]
fn reports_exactly_the_changed_entities() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&pair(), |pair| {
            let sides = pair.bytes();
            let want = pair.expected();
            let differ = sides[0] != sides[1];
            let got = ask(pair.lang.path(), &sides, None);

            let both = pair.base.as_ref().zip(pair.tip.as_ref());
            let quiet = want.is_empty() && differ;
            let moved = both.is_some_and(|(b, t)| b.order() != t.order());
            counts.hit_if(!want.is_empty(), &format!("{:?}", pair.lang));
            for kind in [ChangeKind::Added, ChangeKind::Modified, ChangeKind::Deleted] {
                let any = want.iter().any(|r| r.2 == kind);
                counts.hit_if(any && both.is_some(), &format!("{kind:?}"));
            }
            counts.hit_if(want.iter().any(|r| r.1 == EntityKind::Method), "member");
            counts.hit_if(quiet && moved, "reorder");
            counts.hit_if(quiet && !moved && both.is_some(), "note");
            counts.hit_if(both.is_none(), "missing side");
            counts.hit_if(!differ, "equal");

            if quiet {
                return check_file_level(&got, &sides);
            }
            prop_assert_eq!(rows(&got), (want, 0));
            let [_, new] = pair.items();
            for c in &got {
                prop_assert!(c.label.is_some(), "{c:?}");
                if c.change == ChangeKind::Deleted {
                    prop_assert_eq!(&c.theirs, &None);
                    continue;
                }
                let text = c.theirs.as_deref().unwrap_or_default();
                for needle in &new[c.name.as_ref().unwrap()].needles {
                    prop_assert!(text.contains(needle), "no {needle:?} in {c:?}");
                }
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(5, &LANGS);
    counts.at_least(5, &["Added", "Modified", "Deleted", "member"]);
    counts.at_least(5, &["reorder", "note", "missing side", "equal"]);
}

#[test]
fn symbol_query_is_exact() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&pair(), |pair| {
            let sides = pair.bytes();
            let all = pair.expected();
            let [old, new] = pair.items();
            let mut symbols: BTreeSet<&str> = ["K", "f", "missing"].into();
            symbols.extend(old.keys().chain(new.keys()).map(String::as_str));
            for s in symbols {
                let member = format!("{s}.");
                let hit = |r: &&Row| r.0 == s || r.0.starts_with(&member);
                let want: Vec<Row> = all.iter().filter(hit).cloned().collect();
                counts.hit_if(!want.is_empty(), "changed");
                counts.hit_if(want.is_empty() && !all.is_empty(), "other changed");
                counts.hit_if(want.iter().any(|r| r.0 != s), "through a member");
                let got = ask(pair.lang.path(), &sides, Some(s));
                prop_assert_eq!(rows(&got), (want, 0), "symbol {}", s);
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(5, &["changed", "other changed", "through a member"]);
}

proptest! {
    #![proptest_config(config())]

    /// Repeated names: asking for the name finds an edit to any of them, and
    /// asking for one of them finds only that one.
    #[test]
    fn overloads_answer_to_their_name(
        java in any::<bool>(),
        n in 2usize..13,
        at in any::<Index>(),
    ) {
        let at = at.index(n);
        let render = |edited: bool| {
            let mut s = String::from("class K {\n\n");
            for i in 0..n {
                let v = u8::from(edited && i == at);
                let head = if java { format!("void m(T{i} p)") } else { "m(p: number)".into() };
                s += &format!("    {head} {{\n        step({i}, {v});\n    }}\n\n");
            }
            s += "    void_m1() {\n    }\n\n}\n";
            if java { s.replace("void_m1", "void m1") } else { s }
        };
        let path = if java { Java.path() } else { Ts.path() };
        let sides = [render(false), render(true)].map(|s| Some(s.into_bytes()));
        let key = |i: usize| if i == 0 { "K.m".to_string() } else { format!("K.m#{}", i + 1) };
        let want = (vec![(key(at), EntityKind::Method, ChangeKind::Modified)], 0);
        for s in ["K.m", "K", &key(at)] {
            prop_assert_eq!(&rows(&ask(path, &sides, Some(s))), &want, "symbol {}", s);
        }
        for i in (1..n).filter(|&i| i != at) {
            prop_assert_eq!(ask(path, &sides, Some(&key(i))), vec![], "symbol {}", key(i));
        }
        prop_assert_eq!(ask(path, &sides, Some("K.m1")), vec![]);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Break {
    Binary,
    Syntax,
    Path,
}

#[test]
fn unsplittable_is_one_file_change() {
    let counts = Counts::default();
    let how = prop::sample::select(vec![Break::Binary, Break::Syntax, Break::Path]);
    // Break the base, the tip or both.
    let input = (pair(), how, 1u8..4);
    TestRunner::new(config())
        .run(&input, |(pair, how, which)| {
            let mut sides = pair.bytes();
            let mut broken = how == Break::Path;
            for (i, side) in sides.iter_mut().enumerate() {
                let Some(b) = side.as_mut().filter(|_| which & (1 << i) != 0) else {
                    continue;
                };
                match how {
                    Break::Binary => b.insert(0, 0xff),
                    Break::Syntax => b.extend_from_slice(b"\n)))(((\n"),
                    Break::Path => continue,
                }
                broken = true;
            }
            let path = match how {
                Break::Path => "a.txt",
                _ => pair.lang.path(),
            };
            if !broken {
                return Ok(());
            }
            for symbol in [None, Some("f1"), Some("K1"), Some("missing")] {
                let got = ask(path, &sides, symbol);
                if sides[0] == sides[1] {
                    prop_assert_eq!(got, vec![]);
                } else {
                    check_file_level(&got, &sides)?;
                }
            }
            if sides[0] != sides[1] {
                counts.hit_if(true, &format!("{how:?}"));
                counts.hit_if(how != Break::Path, &format!("{:?}", pair.lang));
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(5, &LANGS);
    counts.at_least(5, &["Binary", "Syntax", "Path"]);
}

// --- Any input ---

#[derive(Debug, Clone)]
enum Damage {
    None,
    /// At any byte, also inside a character.
    Truncate(Index),
    Cut(Index, Index),
    Insert(Index, Vec<u8>),
    /// Repeat a run of lines: duplicate names, usually still valid code.
    RepeatLines(Index, Index),
    Replace(Vec<u8>),
}

fn damage(mut bytes: Vec<u8>, how: &Damage) -> Vec<u8> {
    let n = bytes.len() + 1;
    match how {
        Damage::None => {}
        Damage::Truncate(at) => bytes.truncate(at.index(n)),
        Damage::Cut(a, b) => {
            let (a, b) = (a.index(n), b.index(n));
            bytes.drain(a.min(b)..a.max(b));
        }
        Damage::Insert(at, extra) => {
            let at = at.index(n);
            bytes.splice(at..at, extra.iter().copied());
        }
        Damage::RepeatLines(a, b) => {
            let mut lines: Vec<&[u8]> = bytes.split_inclusive(|&b| b == b'\n').collect();
            let (a, b) = (a.index(lines.len() + 1), b.index(lines.len() + 1));
            let run = lines[a.min(b)..a.max(b)].to_vec();
            lines.splice(a.max(b)..a.max(b), run);
            bytes = lines.concat();
        }
        Damage::Replace(with) => bytes.clone_from(with),
    }
    bytes
}

fn soup() -> impl Strategy<Value = Vec<u8>> {
    let token = prop::sample::select(vec![
        "{",
        "}",
        "(",
        ")",
        "def ",
        "class ",
        "function ",
        "func ",
        "fn ",
        "impl ",
        "void ",
        "f",
        "K",
        ":",
        "\n",
        "\r\n",
        "    ",
        "é",
        "\\",
        "'",
        "/*",
        "*/",
        "//",
        "#",
        ";",
        "=",
        "1",
    ]);
    prop::collection::vec(token, 0..40).prop_map(|t| t.concat().into_bytes())
}

fn any_damage() -> impl Strategy<Value = Damage> {
    let at = any::<Index>;
    let bytes = |n| prop::collection::vec(any::<u8>(), n);
    prop_oneof![
        3 => Just(Damage::None),
        1 => at().prop_map(Damage::Truncate),
        1 => (at(), at()).prop_map(|(a, b)| Damage::Cut(a, b)),
        1 => (at(), bytes(1..6)).prop_map(|(i, x)| Damage::Insert(i, x)),
        2 => (at(), at()).prop_map(|(a, b)| Damage::RepeatLines(a, b)),
        1 => soup().prop_map(Damage::Replace),
        1 => bytes(0..60).prop_map(Damage::Replace),
    ]
}

#[test]
fn never_panics() {
    let counts = Counts::default();
    let symbol = prop::sample::select(vec!["", ".", "#", "é", "f1", "K1", "K1.", "K1.m2", "f1#2"]);
    let input = (pair(), any_damage(), any_damage(), symbol);
    TestRunner::new(config())
        .run(&input, |(pair, left, right, symbol)| {
            let path = pair.lang.path();
            let [base, tip] = pair.bytes();
            let sides = [
                base.map(|b| damage(b, &left)),
                tip.map(|b| damage(b, &right)),
            ];
            let all = ask(path, &sides, None);
            let some = ask(path, &sides, Some(symbol));
            if sides[0] == sides[1] {
                prop_assert!(all.is_empty() && some.is_empty());
                return Ok(());
            }
            let lang = Language::from_path(Path::new(path)).unwrap();
            let splits = sides
                .iter()
                .flatten()
                .all(|b| std::str::from_utf8(b).is_ok_and(|s| parse_entities(lang, s).is_ok()));
            let damaged = !matches!((&left, &right), (Damage::None, Damage::None));
            counts.hit_if(damaged && splits, "splits");
            counts.hit_if(damaged && !splits, "does not split");
            if !splits {
                check_file_level(&all, &sides)?;
                return check_file_level(&some, &sides);
            }
            prop_assert!(!all.is_empty(), "files differ but no change");
            prop_assert!(some.iter().all(|c| c.name.is_some() && all.contains(c)));
            for c in all.iter().filter(|c| c.name.is_some()) {
                let got = ask(path, &sides, c.name.as_deref());
                prop_assert!(got.contains(c), "{c:?} not found by its name");
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(20, &["splits", "does not split"]);
}
