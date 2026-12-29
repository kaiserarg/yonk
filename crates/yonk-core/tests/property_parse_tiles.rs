//! `parse_entities` on random files in five languages: the spans always tile
//! the source, every definition is an entity once, and an edit in one body
//! leaves every other entity alone. Expected entities come from the generated
//! model, never from the parser.
use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestCaseResult, TestRunner},
};
use std::{cell::RefCell, collections::BTreeMap, collections::HashSet};
use yonk_core::parse::{
    parse_entities, parse_entities_many, with_parse_threads, ParseError, ParseThreads,
    PARALLEL_MIN_BYTES,
};
use yonk_core::{Entity, EntityKind, Language};

/// Every test runs this many cases per language; `PROPTEST_CASES` overrides
/// the default of 256, up or down.
fn config() -> Config {
    let env = Config::default();
    let default = std::env::var_os("PROPTEST_CASES").is_none();
    Config {
        cases: if default { 256 } else { env.cases },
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
use Lang::{Go, Java, Py, Rust, Ts};

const LANGS: [Lang; 5] = [Ts, Py, Go, Rust, Java];

impl Lang {
    fn language(self) -> Language {
        let name = match self {
            Ts => "typescript",
            Py => "python",
            Go => "go",
            Rust => "rust",
            Java => "java",
        };
        Language::from_name(name).expect("registered language")
    }
}

// ---- Model ----

#[derive(Clone, Debug, PartialEq)]
enum Stmt {
    Assign(u8),
    Text(u8),
    Comment(u8),
    Blank,
    If(u8, Vec<Stmt>),
    Loop(u8, Vec<Stmt>),
}

/// What surrounds a definition: blank lines, a doc comment, a decorator or
/// attribute (where the language has one), and a non-ASCII name.
#[derive(Clone, Copy, Debug)]
struct Meta {
    blanks: u8,
    doc: bool,
    deco: bool,
    accent: bool,
}

#[derive(Clone, Debug)]
struct Fun {
    meta: Meta,
    body: Vec<Stmt>,
    /// A comment after the final `return`.
    trailing: Option<u8>,
}

#[derive(Clone, Debug)]
enum Def {
    Fun(Fun),
    Const(Meta),
    /// A class, or its nearest equivalent: fields, a nested class (Python and
    /// Java), methods.
    Class(Meta, u8, Option<(Meta, Vec<Fun>)>, Vec<Fun>),
    /// An interface, struct or attribute-only class with 1 to 3 members.
    Shape(Meta, u8),
    /// A block around definitions: `if` (TypeScript, Python), `mod` (Rust),
    /// a nested class (Java), a `const ( ... )` group (Go).
    Block(Meta, Vec<Fun>),
}

#[derive(Clone, Debug)]
struct File {
    imports: u8,
    defs: Vec<Def>,
    crlf: bool,
    bom: bool,
    final_newline: bool,
}

fn stmt(numbers: std::ops::Range<u8>) -> impl Strategy<Value = Stmt> {
    let leaf = prop_oneof![
        3 => numbers.clone().prop_map(Stmt::Assign),
        1 => numbers.clone().prop_map(Stmt::Text),
        1 => numbers.clone().prop_map(Stmt::Comment),
        1 => Just(Stmt::Blank),
    ];
    leaf.prop_recursive(2, 6, 3, move |inner| {
        let body = prop::collection::vec(inner, 0..3);
        prop_oneof![
            (numbers.clone(), body.clone()).prop_map(|(n, b)| Stmt::If(n, b)),
            (numbers.clone(), body).prop_map(|(n, b)| Stmt::Loop(n, b)),
        ]
    })
}

fn meta() -> impl Strategy<Value = Meta> {
    (0u8..3, any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(blanks, doc, deco, accent)| {
        Meta {
            blanks,
            doc,
            deco,
            accent,
        }
    })
}

fn fun() -> impl Strategy<Value = Fun> {
    let trailing = prop::option::weighted(0.2, 0u8..100);
    (meta(), prop::collection::vec(stmt(0..100), 0..4), trailing).prop_map(
        |(meta, body, trailing)| Fun {
            meta,
            body,
            trailing,
        },
    )
}

fn funs(sizes: std::ops::Range<usize>) -> impl Strategy<Value = Vec<Fun>> {
    prop::collection::vec(fun(), sizes)
}

fn def() -> impl Strategy<Value = Def> {
    let inner = prop::option::of((meta(), funs(0..3)));
    prop_oneof![
        3 => fun().prop_map(Def::Fun),
        2 => meta().prop_map(Def::Const),
        2 => (meta(), 0u8..3, inner, funs(0..3)).prop_map(|(m, n, i, f)| Def::Class(m, n, i, f)),
        1 => (meta(), 1u8..4).prop_map(|(m, n)| Def::Shape(m, n)),
        1 => (meta(), funs(1..3)).prop_map(|(m, f)| Def::Block(m, f)),
    ]
}

/// A valid file with at least one function.
fn file() -> impl Strategy<Value = File> {
    (
        0u8..3,
        prop::collection::vec(def(), 0..5),
        (fun(), any::<Index>()),
        any::<bool>(),
        prop::bool::weighted(0.3),
        any::<bool>(),
    )
        .prop_map(|(imports, mut defs, (f, at), crlf, bom, final_newline)| {
            defs.insert(at.index(defs.len() + 1), Def::Fun(f));
            File {
                imports,
                defs,
                crlf,
                bom,
                final_newline,
            }
        })
}

impl File {
    /// Every function whose body is rendered in `lang`, in source order.
    fn functions(&mut self, lang: Lang) -> Vec<&mut Fun> {
        let mut out = Vec::new();
        let mut grouped = false;
        for def in &mut self.defs {
            match def {
                Def::Fun(f) => out.push(f),
                Def::Class(_, _, inner, methods) => {
                    if let (Py | Java, Some((_, fs))) = (lang, inner) {
                        out.extend(fs);
                    }
                    out.extend(methods);
                }
                Def::Block(_, fs) => {
                    // Go's first block is a group of constants.
                    if lang != Go || grouped {
                        out.extend(fs);
                    }
                    grouped = true;
                }
                Def::Const(_) | Def::Shape(..) => (),
            }
        }
        out
    }
}

// ---- Renderer ----

/// The source of a file and what the model says is in it.
struct Rendered {
    src: String,
    /// Every named entity, in source order.
    want: Vec<(EntityKind, String)>,
    /// Each function's entity (an index into `want`) and the token that only
    /// its body holds.
    bodies: Vec<(usize, String)>,
}

struct Writer {
    lang: Lang,
    out: Rendered,
    depth: usize,
    next_id: usize,
    decorated: bool,
    nested: bool,
    grouped: bool,
}

fn render(file: &File, lang: Lang) -> Rendered {
    writer(file, lang).out
}

fn writer(file: &File, lang: Lang) -> Writer {
    let mut w = Writer {
        lang,
        out: Rendered {
            src: String::new(),
            want: Vec::new(),
            bodies: Vec::new(),
        },
        depth: 0,
        next_id: 0,
        decorated: false,
        nested: false,
        grouped: false,
    };
    w.imports(file.imports);
    for def in &file.defs {
        w.def(def);
    }
    let src = &mut w.out.src;
    if !file.final_newline {
        src.truncate(src.trim_end_matches('\n').len());
    }
    if file.crlf {
        *src = src.replace('\n', "\r\n");
    }
    if file.bom {
        src.insert(0, '\u{feff}');
    }
    w
}

impl Writer {
    fn line(&mut self, text: &str) {
        let indent = if self.lang == Go { "\t" } else { "    " };
        self.out.src.push_str(&indent.repeat(self.depth));
        self.out.src.push_str(text);
        self.out.src.push('\n');
    }

    fn want(&mut self, kind: EntityKind, name: impl Into<String>) {
        self.out.want.push((kind, name.into()));
    }

    fn name(&mut self, prefix: &str, meta: Meta) -> String {
        self.next_id += 1;
        let accent = if meta.accent { "_é" } else { "" };
        format!("{prefix}{}{accent}", self.next_id)
    }

    /// The opening line of a block.
    fn open(&mut self, head: &str) {
        self.line(&format!(
            "{head}{}",
            if self.lang == Py { ":" } else { " {" }
        ));
        self.depth += 1;
    }

    fn close(&mut self) {
        self.depth -= 1;
        if self.lang != Py {
            self.line("}");
        }
    }

    /// Blank lines, doc comment and decorator. `decorable`: TypeScript and
    /// Python decorate only classes and functions of some kinds.
    fn lead(&mut self, meta: Meta, decorable: bool) {
        for _ in 0..meta.blanks {
            self.out.src.push('\n');
        }
        if meta.doc {
            self.line(match self.lang {
                Ts | Java => "/** doc é */",
                Py => "# doc é",
                Go => "// doc é",
                Rust => "/// doc é",
            });
        }
        let deco = match self.lang {
            Ts | Py if decorable => "@deco(1)",
            Rust => "#[allow(dead_code)]",
            Java => "@Deprecated",
            _ => return,
        };
        if meta.deco {
            self.line(deco);
            self.decorated = true;
        }
    }

    fn imports(&mut self, n: u8) {
        match self.lang {
            Go => self.line("package p"),
            Java => {
                self.line("package p;");
                self.want(EntityKind::Constant, "package");
            }
            _ => (),
        }
        for i in 0..n {
            self.line(&match self.lang {
                Ts => format!("import {{ a{i} }} from \"./m{i}\";"),
                Py => format!("import m{i}"),
                Go => format!("import \"m{i}\""),
                Rust => format!("use m{i}::a;"),
                Java => format!("import m{i}.A;"),
            });
        }
        if n > 0 {
            let name = if self.lang == Rust { "use" } else { "import" };
            self.want(EntityKind::Import, name);
        }
    }

    fn stmts(&mut self, v: &str, stmts: &[Stmt]) {
        let (lang, semi) = (
            self.lang,
            if matches!(self.lang, Py | Go) {
                ""
            } else {
                ";"
            },
        );
        for s in stmts {
            match s {
                Stmt::Assign(n) => self.line(&format!("{v} = {v} + {n}{semi}")),
                Stmt::Text(n) => self.line(&format!("{v} = \"}}{{ é 🎉 {n}\"{semi}")),
                Stmt::Comment(n) => self.comment(*n),
                Stmt::Blank => self.out.src.push('\n'),
                Stmt::If(n, body) | Stmt::Loop(n, body) => {
                    self.nested = true;
                    let word = match s {
                        Stmt::If(..) => "if",
                        _ if lang == Go => "for",
                        _ => "while",
                    };
                    self.open(&if matches!(lang, Ts | Java) {
                        format!("{word} ({v} < {n})")
                    } else {
                        format!("{word} {v} < {n}")
                    });
                    self.stmts(v, body);
                    // Python needs a statement in every block.
                    self.line(&format!("{v} = {v} - {n}{semi}"));
                    self.close();
                }
            }
        }
    }

    fn comment(&mut self, n: u8) {
        let mark = if self.lang == Py { "#" } else { "//" };
        self.line(&format!("{mark} note }}{{ é {n}"));
    }

    /// A function. `scope` is the prefix of its entity name; `owner` is its
    /// class when it is a method.
    fn fun(&mut self, f: &Fun, kind: EntityKind, scope: &str, owner: Option<&str>) {
        let lang = self.lang;
        self.lead(f.meta, lang != Ts || owner.is_some());
        let name = self.name("f", f.meta);
        let v = format!("v{}_", self.next_id);
        self.want(kind, format!("{scope}{name}"));
        self.out.bodies.push((self.out.want.len() - 1, v.clone()));
        let (head, first) = match (lang, owner) {
            (Ts, None) => (format!("function {name}(a: number): number"), "let "),
            (Ts, Some(_)) => (format!("{name}(a: number): number"), "let "),
            (Py, None) => (format!("def {name}(a)"), ""),
            (Py, Some(_)) => (format!("def {name}(self, a)"), ""),
            (Go, None) => (format!("func {name}(a int) int"), "var "),
            (Go, Some(t)) => (format!("func (t *{t}) {name}(a int) int"), "var "),
            (Rust, None) => (format!("fn {name}(a: i32) -> i32"), "let mut "),
            (Rust, Some(_)) => (format!("fn {name}(&self, a: i32) -> i32"), "let mut "),
            (Java, _) => (format!("int {name}(int a)"), "int "),
        };
        let semi = if matches!(lang, Py | Go) { "" } else { ";" };
        self.open(&head);
        self.line(&format!("{first}{v} = a{semi}"));
        self.stmts(&v, &f.body);
        self.line(&format!("return {v}{semi}"));
        if let Some(n) = f.trailing {
            self.comment(n);
        }
        self.close();
    }

    fn def(&mut self, def: &Def) {
        match def {
            // Java has no functions or constants outside a class.
            Def::Fun(f) if self.lang == Java => {
                self.class(f.meta, 0, None, std::slice::from_ref(f))
            }
            Def::Fun(f) => self.fun(f, EntityKind::Function, "", None),
            Def::Const(m) if self.lang == Java => self.class(*m, 1, None, &[]),
            Def::Const(m) => {
                self.lead(*m, false);
                let x = self.name("X", *m);
                self.line(&match self.lang {
                    Ts => format!("const {x} = 1;"),
                    Py => format!("{x} = 1"),
                    Go => format!("const {x} = 1"),
                    _ => format!("const {x}: i32 = 1;"),
                });
                self.want(EntityKind::Constant, x);
            }
            Def::Class(m, fields, inner, methods) => {
                self.class(*m, *fields, inner.as_ref(), methods);
            }
            Def::Shape(m, n) => self.shape(*m, *n),
            Def::Block(m, fs) => self.block(*m, fs),
        }
    }

    fn class(&mut self, m: Meta, fields: u8, inner: Option<&(Meta, Vec<Fun>)>, methods: &[Fun]) {
        let lang = self.lang;
        self.lead(m, true);
        let c = self.name("C", m);
        if matches!(lang, Go | Rust) {
            self.record(&c, fields);
            if lang == Rust {
                self.open(&format!("impl {c}"));
                self.want(EntityKind::Class, &c);
            }
        } else {
            self.open(&format!("class {c}"));
            self.want(EntityKind::Class, &c);
            for i in 0..fields {
                self.line(&match lang {
                    Ts => format!("x{i}: number = 1;"),
                    Py => format!("x{i} = 1"),
                    _ => format!("int x{i} = 1;"),
                });
                self.want(EntityKind::Method, format!("{c}.x{i}"));
            }
        }
        let inner = inner.filter(|_| matches!(lang, Py | Java));
        if let Some((m, fs)) = inner {
            self.lead(*m, true);
            let i = format!("{c}.{}", self.name("I", *m));
            let own = &i[c.len() + 1..];
            self.open(&format!("class {own}"));
            self.want(EntityKind::Method, &i);
            for f in fs {
                self.fun(f, EntityKind::Method, &format!("{i}."), Some(own));
            }
            if lang == Py && fs.is_empty() {
                self.line("pass");
            }
            self.close();
        }
        for f in methods {
            self.fun(f, EntityKind::Method, &format!("{c}."), Some(&c));
        }
        if lang == Py && fields == 0 && inner.is_none() && methods.is_empty() {
            self.line("pass");
        }
        if lang != Go {
            self.close();
        }
    }

    /// A Go or Rust struct over several lines.
    fn record(&mut self, name: &str, fields: u8) {
        let go = self.lang == Go;
        self.open(&if go {
            format!("type {name} struct")
        } else {
            format!("struct {name}")
        });
        self.want(EntityKind::Type, name);
        for i in 0..fields {
            if go {
                self.line(&format!("x{i} int"));
                self.want(EntityKind::Type, format!("{name}.x{i}"));
            } else {
                self.line(&format!("x{i}: i32,"));
                self.want(EntityKind::Method, format!("{name}.field x{i}"));
            }
        }
        self.close();
        if go {
            self.want(EntityKind::Type, format!("{name} }}"));
        }
    }

    fn shape(&mut self, m: Meta, n: u8) {
        self.lead(m, self.lang != Ts);
        let s = self.name("S", m);
        if matches!(self.lang, Go | Rust) {
            return self.record(&s, n);
        }
        let word = if self.lang == Py {
            "class"
        } else {
            "interface"
        };
        self.open(&format!("{word} {s}"));
        self.want(EntityKind::Class, &s);
        for i in 0..n {
            self.line(&match self.lang {
                Ts => format!("x{i}: number;"),
                Py => format!("x{i}: int"),
                _ => format!("int x{i}();"),
            });
            self.want(EntityKind::Method, format!("{s}.x{i}"));
        }
        self.close();
    }

    fn block(&mut self, m: Meta, fs: &[Fun]) {
        let first = !std::mem::replace(&mut self.grouped, true);
        match self.lang {
            Java => {
                for f in fs {
                    self.class(m, 0, None, std::slice::from_ref(f));
                }
            }
            Go if first => {
                self.lead(m, false);
                self.line("const (");
                self.want(EntityKind::Constant, "const (");
                self.depth += 1;
                for f in fs {
                    self.lead(f.meta, false);
                    let x = self.name("X", f.meta);
                    self.line(&format!("{x} = 1"));
                    self.want(EntityKind::Constant, x);
                }
                self.depth -= 1;
                self.line(")");
                self.want(EntityKind::Constant, "const )");
            }
            // A second group would be numbered `const (#2`.
            Go => {
                for f in fs {
                    self.fun(f, EntityKind::Function, "", None);
                }
            }
            Rust => {
                self.lead(m, true);
                let name = self.name("m", m);
                self.open(&format!("mod {name}"));
                self.want(EntityKind::Class, &name);
                for f in fs {
                    self.fun(f, EntityKind::Method, &format!("{name}."), None);
                }
                self.close();
            }
            Ts | Py => {
                self.lead(m, false);
                let flag = self.name("FLAG", m);
                let head = if self.lang == Ts {
                    format!("if ({flag})")
                } else {
                    format!("if {flag}")
                };
                self.open(&head);
                for f in fs {
                    self.fun(f, EntityKind::Function, &format!("{head}/"), None);
                }
                self.close();
            }
        }
    }
}

// ---- Edits and garbage ----

#[derive(Clone, Debug)]
enum Op {
    Replace(Index, Stmt),
    Insert(Index, Stmt),
    Delete(Index),
    Trail,
}

/// An edit in the body of one function. New statements use numbers the
/// generator never does, so an edit always changes the text.
fn edit() -> impl Strategy<Value = (Index, Op)> {
    let op = prop_oneof![
        (any::<Index>(), stmt(100..200)).prop_map(|(i, s)| Op::Replace(i, s)),
        (any::<Index>(), stmt(100..200)).prop_map(|(i, s)| Op::Insert(i, s)),
        any::<Index>().prop_map(Op::Delete),
        Just(Op::Trail),
    ];
    (any::<Index>(), op)
}

/// `file` with the edit made, and which of its functions changed.
fn apply(file: &File, lang: Lang, (which, op): &(Index, Op)) -> (File, usize) {
    let mut out = file.clone();
    let mut functions = out.functions(lang);
    let at = which.index(functions.len());
    let f = &mut *functions[at];
    let len = f.body.len();
    match op {
        Op::Replace(i, s) if len > 0 && f.body[i.index(len)] != *s => {
            f.body[i.index(len)] = s.clone();
        }
        Op::Delete(i) if len > 0 => {
            f.body.remove(i.index(len));
        }
        Op::Replace(i, s) | Op::Insert(i, s) => f.body.insert(i.index(len + 1), s.clone()),
        Op::Delete(_) | Op::Trail => f.trailing = Some(200),
    }
    (out, at)
}

#[derive(Clone, Debug)]
enum Damage {
    Truncate(Index),
    Cut(Index, usize),
    Repeat(Index, usize),
    Swap(Index, usize, Index, usize),
    Junk(Index, &'static str),
}

fn damage() -> impl Strategy<Value = Vec<Damage>> {
    let junk = prop::sample::select(vec![
        "{", "}", "(", ")", "\"", "'", "`", "\"\"\"", "/*", "*/", "//", "#", "@", ";", "\r", "\n",
        "\n\n", "\t", "\0", "\u{c}", "\u{a0}", "\u{2028}", "\u{feff}", "é", "🎉", "if", "\\",
    ]);
    let space = prop::sample::select(vec![" ", "\n", "\t"]);
    let at = any::<Index>;
    let one = prop_oneof![
        1 => at().prop_map(Damage::Truncate),
        2 => (at(), 1usize..40).prop_map(|(a, n)| Damage::Cut(a, n)),
        2 => (at(), 1usize..40).prop_map(|(a, n)| Damage::Repeat(a, n)),
        2 => (at(), 1usize..40, at(), 1usize..40).prop_map(|(a, n, b, m)| Damage::Swap(a, n, b, m)),
        3 => (at(), junk).prop_map(|(a, j)| Damage::Junk(a, j)),
        // Often harmless, so enough damaged files still parse.
        4 => (at(), space).prop_map(|(a, j)| Damage::Junk(a, j)),
    ];
    prop::collection::vec(one, 1..=4)
}

/// `src` with every damage done, always at character boundaries.
fn garble(src: &str, damage: &[Damage]) -> String {
    let mut s: Vec<char> = src.chars().collect();
    for d in damage {
        let len = s.len();
        let pos = |i: &Index| i.index(len + 1);
        let end = |a: usize, n: &usize| (a + n).min(len);
        match d {
            Damage::Truncate(i) => s.truncate(pos(i)),
            Damage::Cut(i, n) => drop(s.drain(pos(i)..end(pos(i), n))),
            Damage::Repeat(i, n) => {
                let part = s[pos(i)..end(pos(i), n)].to_vec();
                s.splice(pos(i)..pos(i), part);
            }
            Damage::Swap(i, n, j, m) => {
                let ((a, n), (b, m)) = if pos(i) <= pos(j) {
                    ((pos(i), n), (pos(j), m))
                } else {
                    ((pos(j), m), (pos(i), n))
                };
                let (a_end, b_end) = (end(a, n).min(b), end(b, m));
                let mut swapped = s[b..b_end].to_vec();
                swapped.extend_from_slice(&s[a_end..b]);
                swapped.extend_from_slice(&s[a..a_end]);
                s.splice(a..b_end, swapped);
            }
            Damage::Junk(i, j) => drop(s.splice(pos(i)..pos(i), j.chars())),
        }
    }
    s.into_iter().collect()
}

// ---- Checks ----

/// How often each interesting input was generated, so no test is vacuous.
#[derive(Default)]
struct Seen(RefCell<BTreeMap<String, u32>>);

impl Seen {
    fn add(&self, what: impl Into<String>, hit: bool) {
        *self.0.borrow_mut().entry(what.into()).or_default() += u32::from(hit);
    }

    /// Every key counted so far was hit at least `min` times, and there are
    /// at least `keys` of them.
    fn check(&self, lang: Lang, keys: usize, min: u32) {
        let seen = self.0.borrow();
        assert!(seen.len() >= keys, "{lang:?}: only saw {seen:?}");
        for (what, n) in seen.iter() {
            assert!(
                *n >= min,
                "{lang:?}: {what} {n} times, want {min}: {seen:?}"
            );
        }
    }
}

/// Run `test` on `config().cases` values of `strategy` for every language,
/// then check its counters.
fn for_each_lang<S: Strategy>(
    strategy: impl Fn() -> S,
    keys: usize,
    share: u32,
    test: impl Fn(Lang, S::Value, &Seen) -> TestCaseResult,
) {
    for lang in LANGS {
        let config = config();
        let min = config.cases / share;
        let seen = Seen::default();
        TestRunner::new(config)
            .run(&strategy(), |value| test(lang, value, &seen))
            .unwrap_or_else(|e| panic!("{lang:?}: {e}"));
        seen.check(lang, keys, min);
    }
}

/// Non-empty spans, in order, with no gap or overlap, on character
/// boundaries, that concatenate to `src`; and unique keys.
fn check_tiles(src: &str, entities: &[Entity]) -> TestCaseResult {
    let (mut pos, mut joined, mut keys) = (0, String::new(), HashSet::new());
    for e in entities {
        prop_assert_eq!(e.span.start, pos, "gap or overlap at {:?} in {:?}", e, src);
        prop_assert!(e.span.end > e.span.start, "empty {:?} in {:?}", e, src);
        let text = src.get(e.span.clone());
        prop_assert!(text.is_some(), "{:?} splits a character of {:?}", e, src);
        joined.push_str(text.unwrap_or_default());
        prop_assert!(keys.insert(e.key()), "repeated {:?} in {:?}", e, src);
        pos = e.span.end;
    }
    prop_assert_eq!(pos, src.len());
    prop_assert_eq!(joined, src);
    Ok(())
}

/// The entities of a valid file, tiling checked.
fn parse_valid(lang: Lang, src: &str) -> Result<Vec<Entity>, TestCaseError> {
    let entities = parse_entities(lang.language(), src)
        .map_err(|e| TestCaseError::fail(format!("{e} in {src}")))?;
    check_tiles(src, &entities)?;
    Ok(entities)
}

fn named(entities: &[Entity]) -> Vec<&Entity> {
    let named = |e: &&Entity| e.kind != EntityKind::Interstitial;
    entities.iter().filter(named).collect()
}

#[test]
fn valid_files_tile_and_name_every_definition() {
    for_each_lang(file, 10, 16, |lang, file, seen| {
        let w = writer(&file, lang);
        let Rendered { src, want, bodies } = &w.out;
        let entities = parse_valid(lang, src)?;
        let found = named(&entities);
        let keys: Vec<_> = found.iter().map(|e| (e.kind, e.name.clone())).collect();
        prop_assert_eq!(&keys, want, "in {}", src);
        for (at, token) in bodies {
            for (i, e) in found.iter().enumerate() {
                let holds = src[e.span.clone()].contains(token.as_str());
                prop_assert_eq!(holds, i == *at, "{} in {:?} of {}", token, e, src);
            }
        }

        let kinds: &[EntityKind] = match lang {
            Go => &[
                EntityKind::Function,
                EntityKind::Method,
                EntityKind::Type,
                EntityKind::Constant,
                EntityKind::Import,
            ],
            Rust => &[
                EntityKind::Function,
                EntityKind::Class,
                EntityKind::Method,
                EntityKind::Type,
                EntityKind::Constant,
                EntityKind::Import,
            ],
            Java => &[
                EntityKind::Class,
                EntityKind::Method,
                EntityKind::Constant,
                EntityKind::Import,
            ],
            Ts | Py => &[
                EntityKind::Function,
                EntityKind::Class,
                EntityKind::Method,
                EntityKind::Constant,
                EntityKind::Import,
            ],
        };
        for kind in kinds {
            seen.add(format!("{kind:?}"), keys.iter().any(|(k, _)| k == kind));
        }
        seen.add("four or more entities", keys.len() >= 4);
        seen.add("crlf", file.crlf);
        seen.add("bom", file.bom);
        seen.add("no final newline", !src.ends_with('\n'));
        seen.add("non-ASCII name", keys.iter().any(|(_, n)| !n.is_ascii()));
        seen.add("nested block", w.nested);
        if lang != Go {
            seen.add("decorator", w.decorated);
        }
        Ok(())
    });
}

/// Shrunk from the property above: tree-sitter-go ends a top-level `type`,
/// `const` or `var` only at a newline, so a file whose last line had none was
/// a syntax error and every merge of it fell back to lines.
#[test]
fn go_file_may_end_in_a_declaration_without_a_newline() {
    use EntityKind::{Constant, Type};
    let cases: [(&str, &[(EntityKind, &str)]); 7] = [
        (
            "type T struct {\n\tx int\n}",
            &[(Type, "T"), (Type, "T.x"), (Type, "T }")],
        ),
        ("type T struct {\r\n}", &[(Type, "T"), (Type, "T }")]),
        ("type T int // é", &[(Type, "T")]),
        ("const X = 1", &[(Constant, "X")]),
        ("var x = 1 \t", &[(Constant, "x")]),
        ("var x = 1\r", &[(Constant, "x")]),
        (
            "const (\n\tX = 1\n)",
            &[
                (Constant, "const ("),
                (Constant, "X"),
                (Constant, "const )"),
            ],
        ),
    ];
    for (decl, want) in cases {
        let src = format!("package p\n\n{decl}");
        let entities = parse_valid(Go, &src).unwrap_or_else(|e| panic!("{e}"));
        let keys: Vec<_> = named(&entities).iter().map(|e| e.key()).collect();
        assert_eq!(keys, want, "{src:?}");
    }
    // The added newline hides no error, and none is reported past the end.
    for bad in [
        "package p\ntype T struct {",
        "package p\nvar x =",
        "package p\nvar x = `a",
    ] {
        match parse_entities(Language::Go, bad) {
            Err(ParseError::Syntax { offset, .. }) => assert!(offset <= bad.len(), "{bad:?}"),
            other => panic!("{bad:?}: {other:?}"),
        }
    }
}

#[test]
fn an_empty_file_has_no_entities() {
    for lang in LANGS {
        assert_eq!(parse_entities(lang.language(), ""), Ok(Vec::new()));
    }
}

#[test]
fn garbage_never_panics_and_tiles_or_errors() {
    let input = || (file(), damage());
    for_each_lang(input, 2, 32, |lang, (file, damage), seen| {
        let src = render(&file, lang).src;
        let before = parse_valid(lang, &src)?;
        let bad = garble(&src, &damage);
        let result = parse_entities(lang.language(), &bad);
        if let Ok(entities) = &result {
            check_tiles(&bad, entities)?;
        }
        seen.add("parsed", result.is_ok() && bad != src);
        seen.add("rejected", result.is_err());
        // The cached parser keeps nothing from the garbage.
        prop_assert_eq!(parse_valid(lang, &src)?, before);
        Ok(())
    });
}

#[test]
fn an_edit_in_one_body_leaves_the_others_alone() {
    let input = || (file(), edit());
    for_each_lang(input, 5, 16, |lang, (file, edit), seen| {
        let old = render(&file, lang);
        let (edited, which) = apply(&file, lang, &edit);
        let new = render(&edited, lang);
        let (a, b) = (parse_valid(lang, &old.src)?, parse_valid(lang, &new.src)?);
        let (at, _) = old.bodies[which];
        let target = &old.want[at];
        prop_assert_eq!(a.len(), b.len(), "{} became {}", old.src, new.src);
        for (x, y) in a.iter().zip(&b) {
            prop_assert_eq!(x.key(), y.key(), "{} became {}", old.src, new.src);
            let same = old.src[x.span.clone()] == new.src[y.span.clone()];
            let is_target = x.key() == (target.0, target.1.as_str());
            prop_assert_eq!(same, !is_target, "{:?}: {} became {}", x, old.src, new.src);
        }
        let op = match edit.1 {
            Op::Replace(..) => "replace",
            Op::Insert(..) => "insert",
            Op::Delete(_) => "delete",
            Op::Trail => "trailing comment",
        };
        for name in ["replace", "insert", "delete", "trailing comment"] {
            seen.add(name, name == op);
        }
        seen.add("other functions", old.bodies.len() > 1);
        Ok(())
    });
}

/// `parse_entities_many` equals one call per source, errors included.
fn check_many(lang: Lang, srcs: [&str; 3]) -> TestCaseResult {
    let want = srcs.map(|s| parse_entities(lang.language(), s));
    for mode in [
        ParseThreads::Auto,
        ParseThreads::Serial,
        ParseThreads::Always,
    ] {
        let got = with_parse_threads(mode, || parse_entities_many(lang.language(), srcs));
        prop_assert_eq!(&got, &want, "{:?} on {:?}", mode, srcs);
    }
    Ok(())
}

#[test]
fn parse_many_matches_separate_calls() {
    let input = || (file(), edit(), damage());
    for_each_lang(input, 2, 32, |lang, (file, edit, damage), seen| {
        let valid = render(&file, lang).src;
        let edited = render(&apply(&file, lang, &edit).0, lang).src;
        let bad = garble(&valid, &damage);
        let failed = parse_entities(lang.language(), &bad).is_err();
        seen.add("all parsed", !failed);
        seen.add("one failed", failed);
        check_many(lang, [&valid, &edited, &bad])
    });
}

/// Big enough for `ParseThreads::Auto` to use threads.
#[test]
fn parse_many_matches_separate_calls_on_big_files() {
    for lang in LANGS {
        let (mark, code) = match lang {
            Ts => ("//", "function f() {}\n"),
            Py => ("#", "def f():\n    pass\n"),
            Go => ("//", "package p\n\nfunc f() {}\n"),
            Rust => ("//", "fn f() {}\n"),
            Java => ("//", "class F {\n    int f() { return 1; }\n}\n"),
        };
        let pad = format!("{mark} {}\n", "padding é ".repeat(PARALLEL_MIN_BYTES / 8));
        let big = format!("{code}\n{pad}");
        assert!(big.len() > PARALLEL_MIN_BYTES);
        assert!(parse_entities(lang.language(), &big).is_ok());
        let (longer, bad) = (format!("{big}\n{pad}"), format!("{big}\n}}("));
        check_many(lang, [&big, &longer, &bad]).unwrap_or_else(|e| panic!("{lang:?}: {e}"));
    }
}
