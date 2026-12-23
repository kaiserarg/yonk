//! Drift radar fingerprints (`dupes/mod.rs`): the same function under other
//! names, comments, layout and literals keeps its fingerprint; another
//! member, operator, variable or statement changes it.
//!
//! Functions are generated as a small language-neutral tree, rendered per
//! language to [`Piece`]s, and printed under a [`Look`] (names, literals,
//! layout). A rewrite changes the look, an edit changes the pieces.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};
use yonk_core::{
    dupes::{fingerprint_source, similarity, DupesOptions, Fingerprint, FnPrint, Index},
    Language,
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

/// Run `test` on `config().cases` values; panics with the shrunk case.
fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>) {
    if let Err(e) = TestRunner::new(config()).run(&strategy, test) {
        panic!("{e}");
    }
}

/// How often each interesting case came up, so no property passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<String, usize>>);

impl Counts {
    fn add(&self, key: impl Into<String>, n: usize) {
        *self.0.borrow_mut().entry(key.into()).or_default() += n;
    }

    fn at_least(&self, floors: &[(&str, usize)]) {
        let counts = self.0.borrow();
        println!("{counts:#?}");
        for &(key, floor) in floors {
            let seen = counts.get(key).copied().unwrap_or(0);
            assert!(seen >= floor, "only {seen} of {floor} cases: {key}");
        }
    }
}

const LANGS: [Language; 3] = [Language::TypeScript, Language::Python, Language::Go];

// ---------------------------------------------------------------- the tree

const MEMBERS: [&str; 5] = ["total", "count", "size", "name", "value"];

/// Names for functions, parameters and locals. They include the member words
/// but not the free callees (`load`, `store`) or a keyword of any language,
/// so renaming from one permutation to another is one-to-one and captures
/// nothing.
const POOL: [&str; 26] = [
    "total",
    "count",
    "size",
    "name",
    "value",
    "alpha",
    "beta",
    "gamma",
    "delta",
    "acc",
    "row",
    "cell",
    "left",
    "right",
    "user",
    "order",
    "price",
    "qty",
    "x",
    "y",
    "z1",
    "_tmp",
    "fooBar",
    "snake_case",
    "élan",
    "Upper",
];

const ARITH: &[&str] = &["+", "-", "*"];
const COMPARE: &[&str] = &["<", ">", "<=", ">=", "==", "!="];
const AUGMENT: &[&str] = &["+=", "-=", "*="];

/// Variables are indices, taken modulo the names in scope.
#[derive(Debug, Clone)]
enum Operand {
    Var(usize),
    Member(usize, usize),
    Num,
    Str,
    Interpolated(usize),
}

#[derive(Debug, Clone)]
enum Stmt {
    /// `v = a op b`, a new local.
    Local(Operand, usize, Operand),
    Augment(usize, usize, Operand),
    /// `store(a, b)`
    Call(Operand, Operand),
    /// `load(size=v)` in Python, `load(v.size)` elsewhere.
    Keyword(usize, usize),
    MemberCall(usize, usize, Operand),
    MemberWrite(usize, usize, Operand),
    Recurse(Operand),
    /// The body declares no locals, so scopes stay trivial.
    If(Operand, usize, Operand, Vec<Stmt>),
}

#[derive(Debug, Clone)]
struct Func {
    params: usize,
    body: Vec<Stmt>,
    ret: (Operand, usize, Operand),
}

fn operand() -> impl Strategy<Value = Operand> {
    prop_oneof![
        4 => (0usize..32).prop_map(Operand::Var),
        2 => (0usize..32, 0usize..5).prop_map(|(v, m)| Operand::Member(v, m)),
        1 => Just(Operand::Num),
        1 => Just(Operand::Str),
        1 => (0usize..32).prop_map(Operand::Interpolated),
    ]
}

fn simple() -> impl Strategy<Value = Stmt> {
    let (v, m) = (0usize..32, 0usize..5);
    prop_oneof![
        (v.clone(), 0usize..3, operand()).prop_map(|(v, op, a)| Stmt::Augment(v, op, a)),
        (operand(), operand()).prop_map(|(a, b)| Stmt::Call(a, b)),
        (v.clone(), m.clone()).prop_map(|(v, m)| Stmt::Keyword(v, m)),
        (v.clone(), m.clone(), operand()).prop_map(|(v, m, a)| Stmt::MemberCall(v, m, a)),
        (v, m, operand()).prop_map(|(v, m, a)| Stmt::MemberWrite(v, m, a)),
        operand().prop_map(Stmt::Recurse),
    ]
}

fn func() -> impl Strategy<Value = Func> {
    let stmt = prop_oneof![
        3 => (operand(), 0usize..3, operand()).prop_map(|(a, op, b)| Stmt::Local(a, op, b)),
        4 => simple(),
        2 => (operand(), 0usize..6, operand(), prop::collection::vec(simple(), 1..3))
            .prop_map(|(a, op, b, body)| Stmt::If(a, op, b, body)),
    ];
    // With the final return: 3 to 10 statements.
    (
        1usize..4,
        prop::collection::vec(stmt, 2..10),
        (operand(), 0usize..3, operand()),
    )
        .prop_map(|(params, body, ret)| Func { params, body, ret })
}

// --------------------------------------------------------------- rendering

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Text(&'static str),
    /// Name `id`: 0 is the function, then parameters, then locals.
    Var {
        id: usize,
        decl: bool,
    },
    Member(usize),
    Op(&'static [&'static str], usize),
    Num,
    Str,
    /// Text of an interpolated string.
    Fragment,
    /// After an operator or comma: free layout.
    Gap,
    StmtEnd,
    Open {
        single: bool,
    },
    Close,
}
use Piece::{Close, Fragment, Gap, Member, Num, Open, StmtEnd, Text};

fn render(f: &Func, lang: Language) -> Vec<Piece> {
    let mut r = Renderer {
        lang,
        names: 1 + f.params,
        out: Vec::new(),
    };
    r.func(f);
    r.out
}

struct Renderer {
    lang: Language,
    /// Names in scope, the function included.
    names: usize,
    out: Vec<Piece>,
}

impl Renderer {
    fn put(&mut self, pieces: impl IntoIterator<Item = Piece>) {
        self.out.extend(pieces);
    }

    fn by_lang(&mut self, ts: &'static str, py: &'static str, go: &'static str) {
        self.put([Text(match self.lang {
            Language::Python => py,
            Language::Go => go,
            _ => ts,
        })]);
    }

    fn declare(&mut self, id: usize) {
        self.put([Piece::Var { id, decl: true }]);
    }

    /// A use of a parameter or local.
    fn var(&mut self, v: usize) {
        let id = 1 + v % (self.names - 1);
        self.put([Piece::Var { id, decl: false }]);
    }

    fn member(&mut self, v: usize, m: usize) {
        self.var(v);
        self.put([Text("."), Member(m)]);
    }

    fn operand(&mut self, o: &Operand) {
        match *o {
            Operand::Var(v) => self.var(v),
            Operand::Member(v, m) => self.member(v, m),
            Operand::Num => self.put([Num]),
            Operand::Str => self.put([Piece::Str]),
            Operand::Interpolated(v) if self.lang == Language::Go => {
                self.put([Text("load(")]);
                self.var(v);
                self.put([Text(")")]);
            }
            Operand::Interpolated(v) => {
                self.by_lang("`", "f\"", "");
                self.put([Fragment]);
                self.by_lang("${", "{", "");
                self.var(v);
                self.put([Text("}"), Fragment]);
                self.by_lang("`", "\"", "");
            }
        }
    }

    fn binary(&mut self, a: &Operand, ops: &'static [&'static str], op: usize, b: &Operand) {
        self.operand(a);
        self.put([Text(" "), Piece::Op(ops, op), Gap]);
        self.operand(b);
    }

    fn func(&mut self, f: &Func) {
        self.by_lang("function ", "def ", "func ");
        self.declare(0);
        self.put([Text("(")]);
        for p in 1..=f.params {
            if p > 1 {
                self.put([Text(","), Gap]);
            }
            self.declare(p);
            self.by_lang("", "", " int");
        }
        self.by_lang(")", ")", ") int");
        self.put([Open { single: false }]);
        for s in &f.body {
            self.stmt(s);
        }
        self.put([Text("return ")]);
        self.binary(&f.ret.0, ARITH, f.ret.1, &f.ret.2);
        self.put([StmtEnd, Close]);
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Local(a, op, b) => {
                self.by_lang("let ", "", "");
                self.declare(self.names);
                self.by_lang(" =", " =", " :=");
                self.put([Gap]);
                self.binary(a, ARITH, *op, b);
                self.names += 1;
            }
            Stmt::Augment(v, op, a) => {
                self.var(*v);
                self.put([Text(" "), Piece::Op(AUGMENT, *op), Gap]);
                self.operand(a);
            }
            Stmt::Call(a, b) => {
                self.put([Text("store(")]);
                self.operand(a);
                self.put([Text(","), Gap]);
                self.operand(b);
                self.put([Text(")")]);
            }
            Stmt::Keyword(v, m) => {
                self.put([Text("load(")]);
                if self.lang == Language::Python {
                    self.put([Member(*m), Text("=")]);
                    self.var(*v);
                } else {
                    self.member(*v, *m);
                }
                self.put([Text(")")]);
            }
            Stmt::MemberCall(v, m, a) => {
                self.member(*v, *m);
                self.put([Text("(")]);
                self.operand(a);
                self.put([Text(")")]);
            }
            Stmt::MemberWrite(v, m, a) => {
                self.member(*v, *m);
                self.put([Text(" ="), Gap]);
                self.operand(a);
            }
            Stmt::Recurse(a) => {
                self.put([Piece::Var { id: 0, decl: false }, Text("(")]);
                self.operand(a);
                self.put([Text(")")]);
            }
            Stmt::If(a, op, b, body) => {
                self.by_lang("if (", "if ", "if ");
                self.binary(a, COMPARE, *op, b);
                self.by_lang(")", "", "");
                self.put([Open {
                    single: body.len() == 1,
                }]);
                for s in body {
                    self.stmt(s);
                }
                self.put([Close]);
                return;
            }
        }
        self.put([StmtEnd]);
    }
}

/// Everything a rewrite may change. `literals` and `layout` are choices, read
/// in order and around again; all zeros is the plain look.
#[derive(Debug, Clone)]
struct Look {
    names: Vec<&'static str>,
    literals: Vec<u8>,
    layout: Vec<u8>,
}

struct Choices<'a>(&'a [u8], usize);

impl Choices<'_> {
    fn below(&mut self, n: usize) -> usize {
        self.1 += 1;
        usize::from(self.0[(self.1 - 1) % self.0.len()]) % n
    }

    fn pick(&mut self, from: &[&'static str]) -> &'static str {
        from[self.below(from.len())]
    }
}

const NUMBERS: &[&str] = &["1", "0", "42", "3.5", "0x1F", "1e3"];
const FRAGMENTS: &[&str] = &["q", "", " x.total ", "\\n", "é'", "// # "];

fn strings(lang: Language) -> &'static [&'static str] {
    match lang {
        Language::Python => &[
            r#""a""#,
            r#""""#,
            r#""it's } # x.total""#,
            r#""\n\"é""#,
            "'b'",
            r#""a" 'b'"#,
            r#""""c""""#,
        ],
        Language::Go => &[
            r#""a""#,
            r#""""#,
            r#""it's } // x.total""#,
            r#""\n\"é""#,
            "`b\"`",
        ],
        _ => &[
            r#""a""#,
            r#""""#,
            r#""it's } // x.total""#,
            r#""\n\"é""#,
            "'b'",
            "`c`",
        ],
    }
}

fn print(lang: Language, pieces: &[Piece], look: &Look) -> String {
    let python = lang == Language::Python;
    let mut literals = Choices(&look.literals, 0);
    let mut layout = Choices(&look.layout, 0);
    let width = [4, 2, 1, 8][layout.below(4)];
    let mut out = String::from(if lang == Language::Go {
        "package p\n\n"
    } else {
        ""
    });
    let (mut depth, mut line_start) = (0usize, true);
    // Inside a one-line block, which ends at its `Close`.
    let mut inline = false;
    let notes: &[&str] = if python {
        &["# it's x.total", "# \"} {", "#"]
    } else {
        &["// it's x.total", "// \"} {", "/* ` */", "/* a\n b */"]
    };
    for piece in pieces {
        if line_start && *piece != Close {
            let extra_lines = [0, 0, 1, 2][layout.below(4)];
            for _ in 0..extra_lines {
                let pad = " ".repeat(depth * width);
                match layout.below(3) {
                    0 => out.push('\n'),
                    1 => out += &format!("{pad}{}\n", layout.pick(notes)),
                    _ if python && depth > 0 => out += &format!("{pad}\"\"\"Doc x.total.\"\"\"\n"),
                    _ => out.push_str("  \n"),
                }
            }
            out += &" ".repeat(depth * width);
            line_start = false;
        }
        match piece {
            Text(t) => out += t,
            Piece::Var { id, .. } => out += look.names[*id],
            Member(m) => out += MEMBERS[*m],
            Piece::Op(class, i) => out += class[*i],
            Num => out += literals.pick(NUMBERS),
            Piece::Str => out += literals.pick(strings(lang)),
            Fragment => out += literals.pick(FRAGMENTS),
            Gap => {
                out += layout.pick(if python {
                    &[" ", "", "   ", " \\\n      "]
                } else {
                    &[" ", "", "\t ", " /* , x.total */ ", "\n\n  "]
                })
            }
            Open { single } => {
                out += if python { ":" } else { " {" };
                depth += 1;
                inline = *single && layout.below(2) == 1;
                line_start = !inline;
                out.push(if inline { ' ' } else { '\n' });
            }
            StmtEnd | Close => {
                if *piece == StmtEnd {
                    out += if lang == Language::TypeScript {
                        ";"
                    } else {
                        ""
                    };
                    if inline {
                        continue;
                    }
                } else {
                    depth -= 1;
                    if !python {
                        let pad = " ".repeat(depth * width);
                        out += if inline { " " } else { &pad };
                        out.push('}');
                    } else if !inline {
                        continue;
                    }
                    inline = false;
                }
                if layout.below(4) == 3 {
                    out += "  ";
                    out += layout.pick(notes);
                }
                out.push('\n');
                line_start = true;
            }
        }
    }
    out
}

fn names() -> impl Strategy<Value = Vec<&'static str>> {
    Just(POOL.to_vec()).prop_shuffle()
}

fn choices() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 8..40)
}

fn look() -> impl Strategy<Value = Look> {
    (names(), choices(), choices()).prop_map(|(names, literals, layout)| Look {
        names,
        literals,
        layout,
    })
}

fn plain(names: Vec<&'static str>) -> Look {
    Look {
        names,
        literals: vec![0],
        layout: vec![0],
    }
}

// ----------------------------------------------------------- fingerprinting

fn fingerprints(lang: Language, src: &str) -> Option<Vec<FnPrint>> {
    let opts = DupesOptions {
        min_tokens: 1,
        ..DupesOptions::default()
    };
    fingerprint_source(lang, src, &opts).ok()
}

/// The fingerprint of the one function in `src`, which must parse.
fn fingerprint(lang: Language, src: &str) -> Result<Fingerprint, TestCaseError> {
    let found = fingerprints(lang, src);
    prop_assert!(
        found.as_ref().is_some_and(|f| f.len() == 1),
        "{lang:?}: expected one function, got {found:?} in\n{src}"
    );
    Ok(found.unwrap_or_default().remove(0).print)
}

fn same_clone(a: &Fingerprint, b: &Fingerprint) -> bool {
    a.exact == b.exact && a.tokens == b.tokens
}

// ------------------------------------------------------------------- edits

const EDITS: [&str; 4] = ["member", "operator", "variable", "statement"];

/// Change one member, operator or variable use of `pieces`, or drop one
/// statement of `f`. `at` picks the place and `to` the replacement; `None`
/// when there is no such place.
fn edit(f: &Func, lang: Language, kind: &str, at: usize, to: usize) -> Option<Vec<Piece>> {
    let mut pieces = render(f, lang);
    if kind == "statement" {
        let mut f = f.clone();
        f.body.remove(at % f.body.len());
        return Some(render(&f, lang));
    }
    let places: Vec<usize> = (0..pieces.len())
        .filter(|&i| {
            matches!(
                (kind, &pieces[i]),
                ("member", Member(_))
                    | ("operator", Piece::Op(..))
                    | ("variable", Piece::Var { decl: false, .. })
            )
        })
        .collect();
    let i = *places.get(at % places.len().max(1))?;
    // Another value: 1..n steps around a ring of n.
    let other = |old: usize, n: usize| (old + 1 + to % (n - 1)) % n;
    // Ids run from 0 to the number of declarations, so the replacement
    // already occurs elsewhere in the function: never a pure rename.
    let declared = pieces
        .iter()
        .filter(|p| matches!(p, Piece::Var { decl: true, .. }))
        .count();
    match &mut pieces[i] {
        Member(m) => *m = other(*m, MEMBERS.len()),
        Piece::Op(class, op) => *op = other(*op, class.len()),
        Piece::Var { id, .. } => *id = other(*id, declared),
        _ => return None,
    }
    Some(pieces)
}

// -------------------------------------------------------------- properties

#[test]
fn rewrites_keep_the_fingerprint() {
    let counts = Counts::default();
    check((func(), names(), look()), |(f, base_names, new)| {
        let base = plain(base_names);
        let rewrites = [
            (
                "rename",
                Look {
                    names: new.names.clone(),
                    ..base.clone()
                },
            ),
            (
                "layout",
                Look {
                    layout: new.layout.clone(),
                    ..base.clone()
                },
            ),
            (
                "literals",
                Look {
                    literals: new.literals.clone(),
                    ..base.clone()
                },
            ),
            ("all", new),
        ];
        for lang in LANGS {
            let pieces = render(&f, lang);
            let before = print(lang, &pieces, &base);
            let a = fingerprint(lang, &before)?;
            for (what, look) in &rewrites {
                let after = print(lang, &pieces, look);
                let b = fingerprint(lang, &after)?;
                prop_assert!(
                    same_clone(&a, &b) && similarity(&a, &b) == 1.0,
                    "{lang:?} {what}: {} -> {} tokens\n{before}\n{after}",
                    a.tokens,
                    b.tokens
                );
                counts.add(format!("{lang:?} {what}"), usize::from(before != after));
                if *what == "layout" {
                    let one_line = after.lines().any(|l| {
                        l.trim_start().starts_with("if ") && l.contains(" { ") && l.contains(" }")
                    });
                    counts.add(format!("{lang:?} one-line block"), usize::from(one_line));
                    counts.add(
                        format!("{lang:?} continuation"),
                        usize::from(after.contains("\\\n")),
                    );
                }
            }
            counts.add(
                format!("{lang:?} interpolation"),
                usize::from(pieces.contains(&Fragment)),
            );
            let shared = pieces.iter().any(|p| match p {
                Piece::Var { id, .. } => pieces
                    .iter()
                    .any(|q| matches!(q, Member(m) if MEMBERS[*m] == base.names[*id])),
                _ => false,
            });
            counts.add(
                format!("{lang:?} local named like a member"),
                usize::from(shared),
            );
        }
        Ok(())
    });
    counts.at_least(&[
        ("typescript rename", 128),
        ("typescript layout", 128),
        ("typescript literals", 110),
        ("typescript all", 128),
        ("typescript local named like a member", 50),
        ("python rename", 128),
        ("python layout", 128),
        ("python literals", 110),
        ("python all", 128),
        ("python local named like a member", 50),
        ("go rename", 128),
        ("go layout", 128),
        ("go literals", 110),
        ("go all", 128),
        ("go local named like a member", 50),
        ("typescript interpolation", 90),
        ("python interpolation", 90),
        ("go one-line block", 18),
        ("typescript one-line block", 18),
        ("python continuation", 100),
    ]);
}

#[test]
fn edits_change_the_fingerprint() {
    let counts = Counts::default();
    let strategy = (func(), look(), any::<usize>(), any::<usize>());
    check(strategy, |(f, look, at, to)| {
        for lang in LANGS {
            let before = print(lang, &render(&f, lang), &look);
            let a = fingerprint(lang, &before)?;
            for kind in EDITS {
                let Some(pieces) = edit(&f, lang, kind, at, to) else {
                    continue;
                };
                // Same look, so only the edit differs.
                let after = print(lang, &pieces, &look);
                let b = fingerprint(lang, &after)?;
                prop_assert!(a.exact != b.exact, "{lang:?} {kind}\n{before}\n{after}");
                counts.add(format!("{lang:?} {kind}"), 1);
            }
        }
        Ok(())
    });
    counts.at_least(&[
        ("typescript member", 125),
        ("typescript operator", 125),
        ("typescript variable", 125),
        ("typescript statement", 125),
        ("python member", 125),
        ("python operator", 125),
        ("python variable", 125),
        ("python statement", 125),
        ("go member", 125),
        ("go operator", 125),
        ("go variable", 125),
        ("go statement", 125),
    ]);
}

/// Fingerprints that need not come from code, with few distinct shingles so
/// that sets overlap.
fn raw_print() -> impl Strategy<Value = Fingerprint> {
    (0u64..4, 0u32..3, prop::collection::vec(0u64..12, 0..10))
        .prop_map(|(exact, tokens, shingles)| Fingerprint::from_parts(exact, tokens, shingles))
}

#[test]
fn similarity_is_a_similarity() {
    let counts = Counts::default();
    let strategy = (
        (func(), func()),
        (raw_print(), raw_print()),
        look(),
        0usize..3,
    );
    check(strategy, |((f, g), raw, look, lang)| {
        let lang = LANGS[lang];
        let code = (
            fingerprint(lang, &print(lang, &render(&f, lang), &look))?,
            fingerprint(lang, &print(lang, &render(&g, lang), &look))?,
        );
        for (source, (a, b)) in [("code", code), ("raw", raw)] {
            let s = similarity(&a, &b);
            prop_assert_eq!(s.to_bits(), similarity(&b, &a).to_bits());
            prop_assert!((0.0..=1.0).contains(&s), "{}", s);
            prop_assert_eq!(similarity(&a, &a), 1.0);
            prop_assert_eq!(similarity(&b, &b), 1.0);
            let empty = a.shingles.is_empty() || b.shingles.is_empty();
            counts.add(format!("{source} partial"), usize::from(s > 0.0 && s < 1.0));
            counts.add(format!("{source} empty"), usize::from(empty));
        }
        Ok(())
    });
    counts.at_least(&[
        ("code partial", 110),
        ("raw partial", 60),
        ("raw empty", 25),
    ]);
}

const THRESHOLDS: [f64; 4] = [0.0, 0.5, 0.8, 1.0];

/// Pairs as (smaller loc, larger loc, similarity bits).
type PairSet = BTreeSet<(usize, usize, u64)>;

/// Check every lookup of the index holding `prints` in `order`; returns its
/// pairs per threshold.
fn check_index(
    prints: &[Fingerprint],
    order: &[usize],
    counts: &Counts,
) -> Result<Vec<PairSet>, TestCaseError> {
    let mut index = Index::new();
    for &loc in order {
        index.insert(loc, prints[loc].clone());
    }
    let at = |i: usize| &prints[order[i]];
    let mut sets = Vec::new();
    for t in THRESHOLDS {
        for query in prints {
            let hits = index.similar(query, t);
            let found: BTreeSet<usize> = hits.iter().map(|h| h.0).collect();
            prop_assert_eq!(found.len(), hits.len(), "duplicate hit");
            for &(i, s) in &hits {
                prop_assert!(s >= t, "{} under {}", s, t);
                prop_assert_eq!(s.to_bits(), similarity(query, at(i)).to_bits());
            }
            for i in 0..order.len() {
                prop_assert!(
                    found.contains(&i) || !same_clone(query, at(i)),
                    "clone missed"
                );
            }
        }
        let pairs = index.pairs(t, |_, _| true);
        let mut set = PairSet::new();
        for p in &pairs {
            prop_assert!(p.a < p.b);
            prop_assert!(p.similarity >= t, "{} under {}", p.similarity, t);
            prop_assert_eq!(
                p.similarity.to_bits(),
                similarity(at(p.a), at(p.b)).to_bits()
            );
            let (x, y) = (order[p.a], order[p.b]);
            prop_assert!(
                set.insert((x.min(y), x.max(y), p.similarity.to_bits())),
                "duplicate"
            );
        }
        for b in 0..order.len() {
            for a in 0..b {
                if same_clone(at(a), at(b)) {
                    prop_assert!(pairs.iter().any(|p| (p.a, p.b) == (a, b)), "clone missed");
                    counts.add("clone pairs", 1);
                }
            }
        }
        sets.push(set);
    }
    // Candidates at 0.0 that a higher threshold turned away.
    counts.add("rejected at 0.8", sets[0].len() - sets[2].len());
    counts.add("near pairs at 0.5", sets[1].len() - sets[3].len());
    Ok(sets)
}

#[test]
fn index_is_sound() {
    let counts = Counts::default();
    // Each function comes with a clone under another look and an edit.
    let member = (
        func(),
        look(),
        look(),
        0usize..4,
        any::<usize>(),
        any::<bool>(),
        any::<bool>(),
    );
    let strategy = (0usize..3, prop::collection::vec(member, 2..7)).prop_flat_map(|(l, fs)| {
        let n = fs.len() * 3;
        (
            Just(l),
            Just(fs),
            Just((0..n).collect::<Vec<_>>()).prop_shuffle(),
        )
    });
    check(strategy, |(lang, funcs, shuffled)| {
        let lang = LANGS[lang];
        let mut prints = Vec::new();
        for (f, one, two, kind, at, clone, edited) in &funcs {
            let pieces = render(f, lang);
            prints.push(fingerprint(lang, &print(lang, &pieces, one))?);
            if *clone {
                prints.push(fingerprint(lang, &print(lang, &pieces, two))?);
            }
            if let Some(p) = edit(f, lang, EDITS[*kind], *at, *at).filter(|_| *edited) {
                prints.push(fingerprint(lang, &print(lang, &p, two))?);
            }
        }
        let order: Vec<usize> = (0..prints.len()).collect();
        let other: Vec<usize> = shuffled.into_iter().filter(|&i| i < prints.len()).collect();
        counts.add("reordered", usize::from(order != other));
        let sets = check_index(&prints, &order, &counts)?;
        prop_assert_eq!(sets, check_index(&prints, &other, &counts)?);
        Ok(())
    });
    counts.at_least(&[
        ("clone pairs", 2000),
        ("near pairs at 0.5", 600),
        ("rejected at 0.8", 190),
        ("reordered", 125),
    ]);
}

const GARBAGE: [&str; 14] = [
    "é", "\0", "\"", "'", "`", "${", "f\"{", "/*", "\\", "}", "(", "\n", "\t#", "🦀",
];

#[test]
fn never_panics() {
    let counts = Counts::default();
    let strategy = (
        func(),
        look(),
        (
            0usize..4,
            any::<prop::sample::Index>(),
            any::<prop::sample::Index>(),
        ),
        prop::collection::vec(prop::sample::select(GARBAGE.to_vec()), 1..4),
        ".{0,40}",
    );
    check(strategy, |(f, look, (how, x, y), garbage, noise)| {
        let langs = [
            Language::TypeScript,
            Language::JavaScript,
            Language::Python,
            Language::Go,
        ];
        for lang in langs {
            let src = print(lang, &render(&f, lang), &look);
            let mut cuts: Vec<usize> = src.char_indices().map(|(i, _)| i).collect();
            cuts.push(src.len());
            let (x, y) = (cuts[x.index(cuts.len())], cuts[y.index(cuts.len())]);
            let (x, y) = (x.min(y), x.max(y));
            let garbage = garbage.concat();
            let (what, broken) = match how {
                0 => ("truncated", src[..x].to_string()),
                1 => ("range deleted", [&src[..x], &src[y..]].concat()),
                2 => ("garbage", [&src[..x], &garbage, &src[x..]].concat()),
                _ => ("noise", noise.clone()),
            };
            let Some(found) = fingerprints(lang, &broken) else {
                counts.add(format!("{what} err"), 1);
                continue;
            };
            counts.add(format!("{what} ok"), 1);
            counts.add("functions in broken source", found.len());
            for p in &found {
                prop_assert!(broken.get(p.span.clone()).is_some(), "span {:?}", p.span);
                prop_assert!(1 <= p.lines.0 && p.lines.0 <= p.lines.1, "{:?}", p.lines);
                prop_assert_eq!(similarity(&p.print, &p.print), 1.0);
            }
        }
        Ok(())
    });
    counts.at_least(&[
        ("truncated err", 85),
        ("truncated ok", 10),
        ("range deleted err", 80),
        ("range deleted ok", 40),
        ("garbage err", 110),
        ("garbage ok", 30),
        ("noise err", 140),
        ("noise ok", 5),
        ("functions in broken source", 75),
    ]);
}
