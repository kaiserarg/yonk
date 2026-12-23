//! Signature refactors checked against a model that binds arguments to
//! parameters: apply the changes to the model, render both files again, and
//! expect `plan` to give exactly those bytes, or to refuse when the model does.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use std::cell::RefCell;
use yonk_core::{
    edit::verify,
    refactor::{plan, Op, RefactorError, SigChange, SourceFile},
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

const TS: Language = Language::TypeScript;
const PY: Language = Language::Python;
const GO: Language = Language::Go;

fn langs() -> [Language; 4] {
    [
        TS,
        PY,
        GO,
        Language::from_name("rust").expect("Rust is built in"),
    ]
}

type Files = Vec<(&'static str, String)>;

// ---- What proptest generates: one shape, lowered to each language.

#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    Lead,
    Between,
    Tail,
}

#[derive(Clone, Copy, Debug)]
struct Style {
    /// One item per line.
    tall: bool,
    trailing: bool,
    comment: Option<At>,
    /// In a tall list, `// c` rather than `/* c */`.
    line_comment: bool,
}

#[derive(Clone, Debug)]
enum Arg {
    Atom(usize),
    Call(Call),
}

#[derive(Clone, Debug)]
struct Call {
    args: Vec<Arg>,
    /// Arguments left off the end (TS and Python).
    omit: usize,
    /// Arguments passed by keyword, from the end (Python).
    keywords: usize,
    /// Arguments the rest parameter collects, when there is one and the call
    /// passes every parameter before it by position.
    extra: Vec<Arg>,
    /// A spread argument in place of `extra`.
    spread: bool,
    style: Style,
}

#[derive(Clone, Copy, Debug)]
struct RawChange {
    kind: u8,
    a: usize,
    b: usize,
    text: usize,
}

#[derive(Clone, Debug)]
struct Case {
    params: usize,
    /// A rest parameter after them (not in Rust, which has none).
    rest: bool,
    style: Style,
    /// Each call, and whether it stands in the defining file.
    calls: Vec<(Call, bool)>,
    changes: Vec<RawChange>,
    crlf: bool,
}

fn style() -> impl Strategy<Value = Style> {
    let comment = prop_oneof![
        12 => Just(None),
        2 => Just(Some(At::Lead)),
        1 => Just(Some(At::Between)),
        2 => Just(Some(At::Tail)),
    ];
    (any::<bool>(), any::<bool>(), comment, any::<bool>()).prop_map(
        |(tall, trailing, comment, line_comment)| Style {
            tall,
            trailing,
            comment,
            line_comment,
        },
    )
}

fn call(params: usize, depth: usize) -> BoxedStrategy<Call> {
    let atom = (0..ATOMS).prop_map(Arg::Atom);
    let arg = if depth == 0 {
        atom.boxed()
    } else {
        prop_oneof![5 => atom, 1 => call(params, depth - 1).prop_map(Arg::Call)].boxed()
    };
    let few = || prop_oneof![8 => Just(0usize), 1 => 1..6usize];
    (
        prop::collection::vec(arg.clone(), params),
        few(),
        few(),
        prop::collection::vec(arg, 0..4),
        prop::bool::weighted(0.05),
        style(),
    )
        .prop_map(|(args, omit, keywords, extra, spread, style)| Call {
            args,
            omit,
            keywords,
            extra,
            spread,
            style,
        })
        .boxed()
}

fn cases() -> impl Strategy<Value = Case> {
    let change = (0..4u8, 0..60usize, 0..60usize, 0..ATOMS)
        .prop_map(|(kind, a, b, text)| RawChange { kind, a, b, text });
    (0..6usize)
        .prop_flat_map(move |params| {
            (
                Just(params),
                prop::bool::weighted(0.33),
                style(),
                prop::collection::vec((call(params, 2), any::<bool>()), 1..5),
                prop::collection::vec(change.clone(), 1..4),
                any::<bool>(),
            )
        })
        .prop_map(|(params, rest, style, calls, changes, crlf)| Case {
            params,
            rest,
            style,
            calls,
            changes,
            crlf,
        })
}

// ---- Texts per language. Most hold commas or brackets of their own.

const ATOMS: usize = 6;

fn atom(l: Language, i: usize) -> &'static str {
    let (list, lambda) = match l {
        TS => ("[1, 2]", "(x, y) => x"),
        PY => ("[1, 2]", "lambda x, y: x"),
        GO => ("[]int{1, 2}", "func(x, y int) int { return x }"),
        _ => ("[1, 2]", "|x, y| x"),
    };
    ["w", "\"a, b)\"", "\"([é\"", "g(1, h(2, 3))", list, lambda][i]
}

fn param(l: Language, i: usize) -> &'static str {
    let all = match l {
        TS => [
            "p0: number",
            "p1: [number, string] = [1, \"a, b)\"]",
            "p2: Map<string, number>",
            "p3?: (a: number, b: string) => void",
            "{ p4, z }: P",
        ],
        PY => [
            "p0",
            "p1=(1, 2)",
            "p2: dict[str, int]",
            "p3: str = \"a, b)\"",
            "p4=lambda x, y: x",
        ],
        GO => [
            "p0 int",
            "p1 map[string]int",
            "p2 func(int, string) error",
            "p3 struct{ a, b int }",
            "p4 []int",
        ],
        _ => [
            "p0: u32",
            "p1: (u8, u8)",
            "p2: HashMap<String, u8>",
            "p3: fn(u8, u8) -> u8",
            "mut p4: [u8; 2]",
        ],
    };
    all[i]
}

/// The rest parameter's name in the model.
const REST: &str = "rs";

fn rest_param(l: Language) -> &'static str {
    match l {
        TS => "...rs: number[]",
        PY => "*rs",
        _ => "rs ...int",
    }
}

fn new_param(l: Language, name: &str, text: usize) -> String {
    let ty = match (l, text % 2) {
        (TS, 0) => ": [number, string]",
        (TS, _) => " = f(1, \")\")",
        (PY, 0) => ": int = 5",
        (PY, _) => "=(1, \"(\")",
        (GO, 0) => " map[string]int",
        (GO, _) => " func(int, int)",
        (_, 0) => ": (u8, u8)",
        _ => ": &str",
    };
    format!("{name}{ty}")
}

// ---- The model of one language's files.

#[derive(Clone, Debug)]
enum Text {
    Plain(String),
    Call(List),
    /// `...w`, `*w`, `w...`.
    Spread,
}

/// An item and the parameter it declares or is bound to.
#[derive(Clone, Debug)]
struct Item {
    param: String,
    keyword: bool,
    text: Text,
}

#[derive(Clone, Debug)]
struct List {
    items: Vec<Item>,
    tall: bool,
    trailing: bool,
    /// Where the comment stands, and its text.
    comment: Option<(At, String)>,
    line_comment: bool,
    depth: usize,
}

#[derive(Clone, Debug)]
struct Model {
    lang: Language,
    params: List,
    calls: Vec<(List, bool)>,
    crlf: bool,
}

/// The model refuses the change.
#[derive(Debug)]
struct Refused;

struct Lower {
    lang: Language,
    comments: usize,
    rest: bool,
}

impl Lower {
    fn list(&mut self, items: Vec<Item>, s: Style, depth: usize) -> List {
        // A `#` comment needs its own line end; a comment between items needs
        // two of them.
        let comment = s
            .comment
            .filter(|_| self.lang != PY || s.tall)
            .filter(|at| *at != At::Between || items.len() > 1)
            .map(|at| {
                self.comments += 1;
                (at, format!("mark{}.", self.comments))
            });
        List {
            tall: s.tall,
            trailing: s.trailing || (self.lang == GO && s.tall),
            comment,
            line_comment: s.line_comment,
            depth,
            items,
        }
    }

    fn arg(&mut self, a: &Arg, depth: usize) -> Text {
        match a {
            Arg::Atom(k) => Text::Plain(atom(self.lang, *k).into()),
            Arg::Call(c) => Text::Call(self.call(c, depth + 1)),
        }
    }

    fn call(&mut self, c: &Call, depth: usize) -> List {
        let n = c.args.len();
        let omits = self.lang == TS || self.lang == PY;
        let passed = n - if omits { c.omit.min(n) } else { 0 };
        let positional = passed
            - if self.lang == PY {
                c.keywords.min(passed)
            } else {
                0
            };
        let mut items: Vec<Item> = c.args[..passed]
            .iter()
            .enumerate()
            .map(|(i, a)| Item {
                param: format!("p{i}"),
                keyword: i >= positional,
                text: self.arg(a, depth),
            })
            .collect();
        if self.rest && positional == n {
            let mut collected = |text| {
                items.push(Item {
                    param: REST.into(),
                    keyword: false,
                    text,
                })
            };
            if c.spread {
                collected(Text::Spread);
            } else {
                c.extra.iter().for_each(|a| collected(self.arg(a, depth)));
            }
        }
        self.list(items, c.style, depth)
    }
}

fn lower(lang: Language, case: &Case) -> Model {
    let rest = case.rest && matches!(lang, TS | PY | GO);
    let mut lo = Lower {
        lang,
        comments: 0,
        rest,
    };
    let mut params: Vec<Item> = (0..case.params)
        .map(|i| Item {
            param: format!("p{i}"),
            keyword: false,
            text: Text::Plain(param(lang, i).into()),
        })
        .collect();
    let mut style = case.style;
    if rest {
        params.push(Item {
            param: REST.into(),
            keyword: false,
            text: Text::Plain(rest_param(lang).into()),
        });
        // A comma after a rest parameter is a syntax error in TypeScript.
        style.trailing &= lang != TS;
    }
    Model {
        lang,
        params: lo.list(params, style, 0),
        calls: case
            .calls
            .iter()
            .map(|(c, here)| (lo.call(c, 1), *here))
            .collect(),
        crlf: case.crlf,
    }
}

/// Turn the raw numbers into changes with valid indexes.
fn resolve(l: Language, params: usize, raw: &[RawChange]) -> Vec<SigChange> {
    let mut len = params;
    raw.iter()
        .enumerate()
        .map(|(k, r)| match r.kind {
            1 if len > 0 => {
                len -= 1;
                SigChange::Remove {
                    index: r.a % (len + 1),
                    name: None,
                }
            }
            // The last one, where a rest parameter stands.
            3 if len > 0 => {
                len -= 1;
                SigChange::Remove {
                    index: len,
                    name: None,
                }
            }
            2 if len > 0 => SigChange::Move {
                from: r.a % len,
                to: r.b % len,
            },
            _ => {
                len += 1;
                SigChange::Add {
                    index: r.a % len,
                    param: new_param(l, &format!("q{k}"), r.b),
                    arg: atom(l, r.text).into(),
                }
            }
        })
        .collect()
}

impl List {
    fn positional(&self) -> usize {
        self.items.iter().filter(|i| !i.keyword).count()
    }

    /// Any list here or nested below for which `f` holds.
    fn any(&self, f: &dyn Fn(&List) -> bool) -> bool {
        f(self)
            || self
                .items
                .iter()
                .any(|i| matches!(&i.text, Text::Call(c) if c.any(f)))
    }

    fn each(&mut self, f: &mut dyn FnMut(&mut List)) {
        f(self);
        for i in &mut self.items {
            if let Text::Call(c) = &mut i.text {
                c.each(f);
            }
        }
    }

    /// The list with `items` instead: how its layout and comment carry over.
    fn with_items(&self, items: Vec<Item>) -> Result<List, Refused> {
        let (before, after) = (self.items.len(), items.len());
        if let Some((at, _)) = &self.comment {
            // Between items it can't be placed; with no items on one side
            // of the change it would be lost.
            if *at == At::Between || (before == 0) != (after == 0) {
                return Err(Refused);
            }
        }
        let mut out = List {
            items,
            ..self.clone()
        };
        if before == 0 && after > 0 {
            (out.tall, out.trailing) = (false, false);
        }
        Ok(out)
    }
}

/// The parameter names after each change, starting with the original ones.
fn orders(params: &List, changes: &[SigChange]) -> Vec<Vec<String>> {
    let mut now: Vec<String> = params.items.iter().map(|i| i.param.clone()).collect();
    let mut out = vec![now.clone()];
    for c in changes {
        match c {
            SigChange::Add { index, param, .. } => now.insert(*index, param[..2].to_string()),
            SigChange::Remove { index, .. } | SigChange::RemoveRest { index, .. } => {
                now.remove(*index);
            }
            SigChange::Move { from, to } => {
                let p = now.remove(*from);
                now.insert(*to, p);
            }
        }
        out.push(now.clone());
    }
    out
}

/// The call after `changes`: arguments stay bound to their parameters, and
/// the positional ones follow the parameters' order.
fn change_call(
    l: Language,
    call: &List,
    changes: &[SigChange],
    orders: &[Vec<String>],
) -> Result<List, Refused> {
    let mut items = Vec::new();
    for i in &call.items {
        let text = match &i.text {
            // It may pass any number of arguments.
            Text::Spread => return Err(Refused),
            Text::Call(c) => Text::Call(change_call(l, c, changes, orders)?),
            plain => plain.clone(),
        };
        items.push(Item { text, ..i.clone() });
    }
    for (k, c) in changes.iter().enumerate() {
        let (old, new) = (&orders[k], &orders[k + 1]);
        let positional = items.iter().filter(|i| !i.keyword).count();
        match c {
            SigChange::Add { index, arg, .. } => {
                let keyword = *index > positional;
                if keyword && l != PY {
                    return Err(Refused);
                }
                items.push(Item {
                    param: new[*index].clone(),
                    keyword,
                    text: Text::Plain(arg.clone()),
                });
            }
            SigChange::Remove { index, .. } | SigChange::RemoveRest { index, .. } => {
                items.retain(|i| i.param != old[*index])
            }
            SigChange::Move { from, to } => {
                let (lo, hi) = (*from.min(to), *from.max(to));
                if lo < positional && hi >= positional {
                    return Err(Refused);
                }
            }
        }
        let place = |i: &Item| new.iter().position(|p| *p == i.param);
        // Stable: keyword arguments keep the order they were written in.
        items.sort_by_key(|i| (i.keyword, if i.keyword { None } else { place(i) }));
    }
    call.with_items(items)
}

impl Model {
    fn apply(&self, changes: &[SigChange]) -> Result<Model, Refused> {
        let orders = orders(&self.params, changes);
        let mut declared: Vec<Item> = self.params.items.clone();
        for (k, c) in changes.iter().enumerate() {
            // Positions after a rest parameter mean nothing to a call.
            if let Some(rest) = orders[k].iter().position(|p| p == REST) {
                let past = match c {
                    SigChange::Add { index, .. } => *index > rest,
                    SigChange::Move { from, to } => *from.max(to) >= rest,
                    _ => false,
                };
                if past {
                    return Err(Refused);
                }
            }
            if let SigChange::Add { index, param, .. } = c {
                declared.push(Item {
                    param: orders[k + 1][*index].clone(),
                    keyword: false,
                    text: Text::Plain(param.clone()),
                });
            }
        }
        let last = orders.last().expect("the original order");
        let params = last
            .iter()
            .map(|p| {
                let found = declared.iter().find(|i| i.param == *p);
                found.expect("declared").clone()
            })
            .collect();
        let calls = self
            .calls
            .iter()
            .map(|(c, here)| Ok((change_call(self.lang, c, changes, &orders)?, *here)))
            .collect::<Result<_, Refused>>()?;
        Ok(Model {
            params: self.params.with_items(params)?,
            calls,
            ..self.clone()
        })
    }

    fn any_call(&self, f: &dyn Fn(&List) -> bool) -> bool {
        self.calls.iter().any(|(c, _)| c.any(f))
    }

    /// The defining file, the caller file and, in Rust, the crate root.
    fn render(&self) -> Files {
        let l = self.lang;
        let (mut def, mut app) = (String::new(), String::new());
        for (i, (c, here)) in self.calls.iter().enumerate() {
            let call = format!("foo{}", c.render(l));
            let text = match l {
                TS => format!("export function u{i}() {{\n    return {call};\n}}\n"),
                PY => format!("def u{i}():\n    return {call}\n"),
                GO => format!("func u{i}() {{\n    _ = {call}\n}}\n"),
                _ => format!("pub fn u{i}() {{\n    let _ = {call};\n}}\n"),
            };
            if *here { &mut def } else { &mut app }.push_str(&text);
        }
        let params = self.params.render(l);
        let mut files: Files = match l {
            TS => vec![
                ("src/lib.ts", format!("// foo(1, 2)\nexport function foo{params}: void {{}}\n{def}")),
                ("src/app.ts", format!("import {{ foo }} from './lib';\n// foo(1, 2)\nconst s = \"foo(1, 2)\";\nclass K {{\n    foo(a, b) {{}}\n}}\nnew K().foo(1,  2);\n{app}")),
            ],
            PY => vec![
                ("lib.py", format!("# foo(1, 2)\ndef foo{params}:\n    pass\n{def}")),
                ("app.py", format!("from lib import foo\n# foo(1, 2)\ns = \"foo(1, 2)\"\nclass K:\n    def foo(self, a,  b):\n        pass\nK().foo(1,  2)\n{app}")),
            ],
            GO => vec![
                ("m/a.go", format!("package m\n\n// foo(1, 2)\nfunc foo{params} int {{ return 0 }}\n{def}")),
                ("m/b.go", format!("package m\n\n// foo(1, 2)\nvar s = \"foo(1, 2)\"\n\ntype K struct{{}}\n\nfunc (k K) foo(a int,  b int) {{ k.foo(1,  2) }}\n{app}")),
            ],
            _ => vec![
                ("src/m.rs", format!("// foo(1, 2)\npub fn foo{params} {{}}\n{def}")),
                ("src/n.rs", format!("use crate::m::foo;\n// foo(1, 2)\nconst S: &str = \"foo(1, 2)\";\nstruct K;\nimpl K {{\n    fn foo(&self, a: u8,  b: u8) {{ self.foo(1,  2) }}\n}}\n{app}")),
                ("src/lib.rs", "pub mod m;\nmod n;\n".into()),
            ],
        };
        if self.crlf {
            for (_, t) in &mut files {
                *t = t.replace('\n', "\r\n");
            }
        }
        files
    }
}

impl List {
    /// The list with its parentheses.
    fn render(&self, l: Language) -> String {
        let close = format!("\n{}", "    ".repeat(self.depth));
        let pad = format!("{close}    ");
        // A comment, and what must follow it before the next item.
        let (note, gap) = match &self.comment {
            None => (String::new(), String::new()),
            Some((_, m)) if l == PY => (format!("# {m}"), pad.clone()),
            Some((_, m)) if self.tall && self.line_comment => (format!("// {m}"), pad.clone()),
            Some((_, m)) => (format!("/* {m} */"), " ".into()),
        };
        let at = |want| matches!(&self.comment, Some((at, _)) if *at == want);
        let mut s = String::from("(");
        if self.items.is_empty() {
            if self.comment.is_some() {
                let (open, end) = if self.tall {
                    (&*pad, &*close)
                } else {
                    ("", "")
                };
                s.push_str(&format!("{open}{note}{end}"));
            }
            return s + ")";
        }
        let open = if self.tall { &pad } else { "" };
        s.push_str(open);
        if at(At::Lead) {
            s.push_str(&note);
            s.push_str(&gap);
        }
        for (k, i) in self.items.iter().enumerate() {
            if k > 0 {
                s.push_str(if self.tall { "," } else { ", " });
                s.push_str(open);
            }
            if k == 1 && at(At::Between) {
                s.push_str(&note);
                s.push_str(&gap);
            }
            if i.keyword {
                s.push_str(&format!("{}=", i.param));
            }
            match &i.text {
                Text::Plain(t) => s.push_str(t),
                Text::Call(c) => s.push_str(&format!("foo{}", c.render(l))),
                Text::Spread => s.push_str(match l {
                    TS => "...w",
                    PY => "*w",
                    _ => "w...",
                }),
            }
        }
        if self.trailing {
            s.push(',');
        }
        if at(At::Tail) {
            s.push_str(&format!(" {note}"));
        }
        if self.tall {
            s.push_str(&close);
        }
        s + ")"
    }
}

// ---- Running `plan`.

/// Every file after `changes`. Each changed file must parse.
fn run(l: Language, files: &Files, changes: Vec<SigChange>) -> Result<Files, RefactorError> {
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    let op = Op::Signature {
        file: files[0].0.into(),
        symbol: "foo".into(),
        changes,
        via: Vec::new(),
    };
    let p = plan(&sources, &op)?;
    let mut out = files.clone();
    for c in p.changes {
        assert!(verify(l, &c.new_text).is_ok(), "{}", c.new_text);
        let file = out.iter_mut().find(|f| f.0 == c.path);
        file.expect("a file that was given").1 = c.new_text;
    }
    Ok(out)
}

/// What the generator reached, for one language.
#[derive(Clone, Copy, Debug, Default)]
struct Reached {
    accepted: u32,
    nested: u32,
    tall: u32,
    commented: u32,
    refused: u32,
    /// Accepted, and removed a rest parameter for which a call passes two
    /// arguments or more.
    rest: u32,
}

fn check(l: Language, case: &Case, reached: &mut Reached) -> Result<(), TestCaseError> {
    let model = lower(l, case);
    let files = model.render();
    for (path, text) in &files {
        prop_assert!(verify(l, text).is_ok(), "generated {}:\n{}", path, text);
    }
    let changes = resolve(l, model.params.items.len(), &case.changes);
    let got = run(l, &files, changes.clone());
    match model.apply(&changes) {
        Err(Refused) => {
            reached.refused += 1;
            prop_assert!(
                matches!(got, Err(RefactorError::CannotRewrite { .. })),
                "{:?}\n{:#?}\nshould be refused: {:#?}",
                changes,
                files,
                got
            );
        }
        Ok(want) => {
            let want = want.render();
            prop_assert_eq!(got.as_ref(), Ok(&want), "{:?}\n{:#?}", changes, files);
            // Comments stay with their list: gone only with a removed
            // argument, never doubled.
            let join = |f: &Files| f.iter().map(|f| f.1.as_str()).collect::<String>();
            let (before, after) = (join(&files), join(&want));
            for k in 1..=before.matches("mark").count() {
                let copies = after.matches(&format!("mark{k}.")).count();
                prop_assert!(copies <= 1, "comment {} is there {} times", k, copies);
            }
            if want != files {
                reached.accepted += 1;
                let calls = |f: &dyn Fn(&List) -> bool| u32::from(model.any_call(f));
                reached.nested += calls(&|c| c.depth > 1);
                reached.tall += calls(&|c| c.tall && !c.items.is_empty());
                reached.commented += calls(&|c| c.comment.is_some());
                let kept = orders(&model.params, &changes)
                    .last()
                    .is_some_and(|o| o.iter().any(|p| p == REST));
                let collects = |c: &List| c.items.iter().filter(|i| i.param == REST).count() > 1;
                reached.rest += if kept { 0 } else { calls(&collects) };
            }
        }
    }
    Ok(())
}

#[test]
fn rewrites_match_the_model() {
    let config = config();
    let cases_run = config.cases;
    let reached = RefCell::new([Reached::default(); 4]);
    let result = TestRunner::new(config).run(&cases(), |case| {
        for (l, r) in langs().into_iter().zip(reached.borrow_mut().iter_mut()) {
            check(l, &case, r)?;
        }
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    for (l, r) in langs().iter().zip(reached.borrow().iter()) {
        println!("{l:?} of {cases_run}: {r:?}");
        assert!(
            r.accepted >= cases_run / 3
                && r.nested >= cases_run / 8
                && r.tall >= cases_run / 8
                && r.commented >= cases_run / 16
                && r.refused >= cases_run / 8
                && (!matches!(*l, TS | PY | GO) || r.rest >= cases_run / 64),
            "{l:?} of {cases_run}: {r:?}"
        );
    }
}

/// `text` damaged at a char boundary near `at`.
fn damage(text: &str, how: u8, at: usize, noise: &str) -> String {
    let mut at = at % (text.len() + 1);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let (a, b) = text.split_at(at);
    match how {
        0 => a.to_string(),
        1 => format!("{a}{noise}{b}"),
        2 => format!("{a}}}([{{{{]{b}"),
        3 => noise.to_string(),
        _ => text.to_string(),
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn add_then_remove_restores(case in cases(), at in 0..60usize, text in 0..ATOMS) {
        for l in langs() {
            let mut model = lower(l, &case);
            // Only what the model accepts: no comment that would be lost, and
            // outside Python every call passes the arguments before the new one.
            let mut limit = case.params;
            let mut tame = |c: &mut List| {
                c.items.retain(|i| !matches!(i.text, Text::Spread));
                let empty = c.items.is_empty();
                c.comment.take_if(|(at, _)| empty || *at == At::Between);
                if l != PY {
                    limit = limit.min(c.positional());
                }
            };
            for (c, _) in &mut model.calls {
                c.each(&mut tame);
            }
            let empty = model.params.items.is_empty();
            model.params.comment.take_if(|(at, _)| empty || *at == At::Between);
            let files = model.render();
            let index = at % (limit + 1);
            let add = SigChange::Add {
                index,
                param: new_param(l, "q0", at),
                arg: atom(l, text).into(),
            };
            let added = run(l, &files, vec![add]);
            prop_assert!(added.is_ok(), "{:?}\n{:#?}", added, files);
            let added = added.unwrap();
            prop_assert_ne!(&added, &files);
            let back = run(l, &added, vec![SigChange::Remove { index, name: None }]);
            prop_assert_eq!(back.as_ref(), Ok(&files), "through {:#?}", added);
        }
    }

    #[test]
    fn damaged_input_never_panics(
        case in cases(),
        hows in (0..5u8, 0..5u8),
        ats in any::<(u16, u16)>(),
        noise in "([(){}\\[\\],#/*'\"`é\n \\\\=.]|foo|p0){0,12}",
        far in prop::option::of((0..3u8, prop_oneof![0..12usize, Just(usize::MAX)])),
    ) {
        for l in langs() {
            let model = lower(l, &case);
            let mut files = model.render();
            files[0].1 = damage(&files[0].1, hows.0, ats.0.into(), &noise);
            files[1].1 = damage(&files[1].1, hows.1, ats.1.into(), &noise);
            let mut changes = resolve(l, model.params.items.len(), &case.changes);
            match far {
                Some((0, index)) => changes.push(SigChange::Add {
                    index,
                    param: new_param(l, "q9", index),
                    arg: "w".into(),
                }),
                Some((1, index)) => changes.push(SigChange::Remove { index, name: None }),
                Some((_, to)) => changes.push(SigChange::Move { from: 0, to }),
                None => {}
            }
            // `run` checks that every file it changes parses.
            let _ = run(l, &files, changes);
        }
    }
}

/// Swapping an outer list whose two calls swap into each other's text gives
/// back the source text: the inner rewrites must not go in on their own.
#[test]
fn swapped_nested_calls() {
    for l in langs() {
        let nested = |a: &str, b: &str| {
            let plain = |param: &str, t: &str| Item {
                param: param.into(),
                keyword: false,
                text: Text::Plain(t.into()),
            };
            list(vec![plain("p0", a), plain("p1", b)], 2)
        };
        let outer = |a, b| {
            let call = |param: &str, c| Item {
                param: param.into(),
                keyword: false,
                text: Text::Call(c),
            };
            list(vec![call("p0", a), call("p1", b)], 1)
        };
        let case = Case {
            params: 2,
            rest: false,
            style: Style {
                tall: false,
                trailing: false,
                comment: None,
                line_comment: false,
            },
            calls: Vec::new(),
            changes: Vec::new(),
            crlf: false,
        };
        let mut model = lower(l, &case);
        model.calls = vec![(outer(nested("2", "1"), nested("1", "2")), false)];
        let files = model.render();
        assert!(files[1].1.contains("foo(foo(2, 1), foo(1, 2))"));
        let out = run(l, &files, vec![SigChange::Move { from: 0, to: 1 }]).unwrap();
        assert_eq!(out[1], files[1], "the calls read the same after the swap");
        let (a, b) = (param(l, 0), param(l, 1));
        let swapped = files[0]
            .1
            .replace(&format!("({a}, {b})"), &format!("({b}, {a})"));
        assert_ne!(swapped, files[0].1);
        assert_eq!(out[0].1, swapped);
    }
}

fn list(items: Vec<Item>, depth: usize) -> List {
    List {
        items,
        tall: false,
        trailing: false,
        comment: None,
        line_comment: false,
        depth,
    }
}
