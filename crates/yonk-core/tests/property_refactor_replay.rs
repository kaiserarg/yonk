//! Replaying a recorded signature change onto the other branch's new callers,
//! checked against a model that binds arguments to parameters.
//!
//! Side A changes the signature of `foo` (and may rename it); side B adds
//! callers and may refactor `helper`. Every expected text is rendered from the
//! model with the operations applied to it, never from yonk's own output, so
//! equality also proves that comments, strings, shadowed names and other
//! modules' `foo` are untouched. Rest parameters and comments inside lists are
//! left to `property_refactor_signature.rs`.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use std::cell::RefCell;
use yonk_core::{
    edit::verify,
    merge_files,
    refactor::{
        plan,
        replay::{prepare, Prepared},
        Op, SigChange, SourceFile,
    },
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

const TS: Language = Language::TypeScript;
const PY: Language = Language::Python;
const GO: Language = Language::Go;
const LANGS: [Language; 3] = [TS, PY, GO];

/// Indexes of the two refactored functions.
const FOO: usize = 0;
const HELPER: usize = 1;

// ---- What proptest generates: one shape, lowered to each language.

/// How the file being merged sees the functions.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    Def,
    Plain,
    Alias,
    Namespace,
}
use Style::*;

#[derive(Clone, Debug)]
enum RawArg {
    Atom(usize),
    Call(RawCall),
}

#[derive(Clone, Debug)]
struct RawCall {
    func: usize,
    args: Vec<RawArg>,
    /// Arguments left off the end (TS and Python).
    omit: usize,
    /// Arguments passed by keyword, from the end (Python).
    keywords: usize,
    /// A spread argument at the end.
    spread: bool,
}

#[derive(Clone, Copy, Debug)]
struct RawChange {
    kind: u8,
    a: usize,
    b: usize,
    atom: usize,
    mention: Option<Mention>,
}

/// Where an added parameter calls the function the other side refactors.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mention {
    Arg,
    Param,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Rename {
    No,
    Before,
    After,
    /// No signature change.
    Only,
}

#[derive(Clone, Debug)]
struct RawOps {
    changes: Vec<RawChange>,
    rename: Rename,
}

#[derive(Clone, Debug)]
struct Case {
    style: Style,
    /// Side B creates the file (never the defining one).
    new_file: bool,
    params: [usize; 2],
    base: Vec<RawCall>,
    a_calls: Vec<RawCall>,
    b_calls: Vec<RawCall>,
    /// B's first call goes into an existing function.
    inline: bool,
    /// B adds a function that calls nothing.
    idle: bool,
    /// B adds a function that binds `foo` itself, one of two ways.
    shadow: Option<bool>,
    a_ops: RawOps,
    b_ops: Option<RawOps>,
}

const PARAMS: usize = 4;
const ATOMS: usize = 4;

fn call(depth: usize) -> BoxedStrategy<RawCall> {
    let atom = (0..ATOMS).prop_map(RawArg::Atom);
    let arg = if depth == 0 {
        atom.boxed()
    } else {
        prop_oneof![5 => atom, 1 => call(depth - 1).prop_map(RawArg::Call)].boxed()
    };
    let few = || prop_oneof![6 => Just(0usize), 1 => 1..PARAMS];
    (
        prop_oneof![3 => Just(FOO), 1 => Just(HELPER)],
        prop::collection::vec(arg, PARAMS),
        few(),
        few(),
        prop::bool::weighted(0.08),
    )
        .prop_map(|(func, args, omit, keywords, spread)| RawCall {
            func,
            args,
            omit,
            keywords,
            spread,
        })
        .boxed()
}

fn ops(only_rename: u32) -> impl Strategy<Value = RawOps> {
    let mention = prop_oneof![
        8 => Just(None),
        1 => Just(Some(Mention::Arg)),
        1 => Just(Some(Mention::Param)),
    ];
    let change = (0..3u8, 0..60usize, 0..60usize, 0..ATOMS, mention).prop_map(
        |(kind, a, b, atom, mention)| RawChange {
            kind,
            a,
            b,
            atom,
            mention,
        },
    );
    let rename = prop_oneof![
        3 => Just(Rename::No),
        1 => Just(Rename::Before),
        1 => Just(Rename::After),
        only_rename => Just(Rename::Only),
    ];
    (prop::collection::vec(change, 1..4), rename)
        .prop_map(|(changes, rename)| RawOps { changes, rename })
}

fn cases() -> impl Strategy<Value = Case> {
    let calls = |n| prop::collection::vec(call(2), n);
    (
        (
            prop::sample::select(vec![Def, Plain, Alias, Namespace]),
            prop::bool::weighted(0.25),
            (0..=PARAMS, 0..=PARAMS),
        ),
        (calls(1..4), calls(0..2), calls(0..4)),
        (
            any::<bool>(),
            any::<bool>(),
            prop::option::weighted(0.25, any::<bool>()),
        ),
        ops(0),
        prop::option::of(ops(1)),
    )
        .prop_map(
            |((style, new, params), (base, a, b), (inline, idle, shadow), a_ops, b_ops)| {
                let new_file = new && style != Def;
                Case {
                    style,
                    new_file,
                    params: [params.0, params.1],
                    base,
                    a_calls: if new_file { Vec::new() } else { a },
                    b_calls: b,
                    inline,
                    idle,
                    shadow,
                    a_ops,
                    b_ops,
                }
            },
        )
}

// ---- Texts per language.

fn old_name(l: Language, func: usize) -> &'static str {
    match (l, func) {
        (GO, FOO) => "Foo",
        (GO, _) => "Helper",
        (_, FOO) => "foo",
        _ => "helper",
    }
}

fn new_name(l: Language, func: usize) -> &'static str {
    match (l, func) {
        (GO, FOO) => "Renamed",
        (GO, _) => "Moved",
        (_, FOO) => "renamed",
        _ => "moved",
    }
}

fn atom(l: Language, i: usize) -> String {
    let list = if l == GO { "[]int{1, 2}" } else { "[1, 2]" };
    let quoted = format!("\"{}(1, 2)\"", old_name(l, FOO));
    ["w", "7", &quoted, list][i].to_string()
}

/// The text of an added argument: no atom that spells a function's name, which
/// (even in a string) counts as a mention of it.
fn added_arg(l: Language, i: usize) -> String {
    atom(l, i).replace(old_name(l, FOO), "text")
}

fn declared(l: Language, name: &str) -> String {
    match l {
        TS => format!("{name}: number"),
        PY => name.to_string(),
        _ => format!("{name} int"),
    }
}

// ---- The model.

#[derive(Clone, Debug)]
enum Val {
    Text(String),
    Call(Call),
}

#[derive(Clone, Debug)]
struct Arg {
    param: String,
    keyword: bool,
    val: Val,
}

#[derive(Clone, Debug)]
struct Call {
    func: usize,
    args: Vec<Arg>,
    spread: bool,
}

#[derive(Clone, Debug)]
struct Sig {
    name: String,
    /// Each parameter's name and declaration.
    params: Vec<(String, String)>,
}

/// One version of the repository: the defining file and the merged file.
#[derive(Clone, Debug)]
struct World {
    lang: Language,
    style: Style,
    exists: bool,
    sigs: [Sig; 2],
    base: Vec<Call>,
    a: Vec<Call>,
    b: Vec<Call>,
    inline: bool,
    idle: bool,
    shadow: Option<bool>,
}

#[derive(Clone, Debug)]
enum Change {
    Rename,
    Sig(Vec<SigChange>),
}

/// The model refuses the change.
#[derive(Debug)]
struct Refused;

/// `plain` keeps every call to that function positional and complete, as the
/// side that refactors it needs; `None` allows every shape.
fn lower(l: Language, params: &[usize; 2], c: &RawCall, plain: &[usize]) -> Call {
    let n = params[c.func];
    let odd = !plain.contains(&c.func);
    let passed = n - if odd && l != GO { c.omit.min(n) } else { 0 };
    let keywords = if odd && l == PY {
        c.keywords.min(passed)
    } else {
        0
    };
    let args = c.args[..passed].iter().enumerate().map(|(i, a)| Arg {
        param: format!("p{i}"),
        keyword: i >= passed - keywords,
        val: match a {
            RawArg::Atom(k) => Val::Text(atom(l, *k)),
            RawArg::Call(c) => Val::Call(lower(l, params, c, plain)),
        },
    });
    Call {
        func: c.func,
        args: args.collect(),
        spread: odd && c.spread,
    }
}

impl Call {
    fn apply(
        &self,
        l: Language,
        func: usize,
        changes: &[SigChange],
        orders: &[Vec<String>],
    ) -> Result<Call, Refused> {
        let mut out = self.clone();
        for a in &mut out.args {
            if let Val::Call(c) = &a.val {
                a.val = Val::Call(c.apply(l, func, changes, orders)?);
            }
        }
        if self.func != func {
            return Ok(out);
        }
        if self.spread {
            return Err(Refused);
        }
        for (k, c) in changes.iter().enumerate() {
            let (old, new) = (&orders[k], &orders[k + 1]);
            let positional = out.args.iter().filter(|a| !a.keyword).count();
            match c {
                SigChange::Add { index, arg, .. } => {
                    let keyword = *index > positional;
                    if keyword && l != PY {
                        return Err(Refused);
                    }
                    out.args.push(Arg {
                        param: new[*index].clone(),
                        keyword,
                        val: Val::Text(arg.clone()),
                    });
                }
                SigChange::Remove { index, .. } | SigChange::RemoveRest { index, .. } => {
                    out.args.retain(|a| a.param != old[*index])
                }
                SigChange::Move { from, to } => {
                    if *from.min(to) < positional && *from.max(to) >= positional {
                        return Err(Refused);
                    }
                }
            }
            // Positional arguments follow the parameters; keyword arguments
            // keep the order they were written in.
            out.args.sort_by_key(|a| {
                let place = new.iter().position(|p| *p == a.param);
                (a.keyword, place.filter(|_| !a.keyword))
            });
        }
        Ok(out)
    }

    fn render(&self, w: &World) -> String {
        let mut args: Vec<String> = self
            .args
            .iter()
            .map(|a| {
                let val = match &a.val {
                    Val::Text(t) => t.clone(),
                    Val::Call(c) => c.render(w),
                };
                if a.keyword {
                    format!("{}={val}", a.param)
                } else {
                    val
                }
            })
            .collect();
        if self.spread {
            args.push(match w.lang {
                TS => "...xs".into(),
                PY => "*xs".into(),
                _ => "xs...".into(),
            });
        }
        format!("{}({})", w.callee(self.func), args.join(", "))
    }

    fn any(&self, f: &dyn Fn(&Call) -> bool) -> bool {
        f(self)
            || self
                .args
                .iter()
                .any(|a| matches!(&a.val, Val::Call(c) if c.any(f)))
    }
}

impl World {
    fn new(l: Language, case: &Case, a: bool, b: bool) -> World {
        let sig = |func: usize| Sig {
            name: old_name(l, func).into(),
            params: (0..case.params[func])
                .map(|i| (format!("p{i}"), declared(l, &format!("p{i}"))))
                .collect(),
        };
        let calls = |on: bool, raw: &[RawCall], plain: &[usize]| -> Vec<Call> {
            let raw = if on { raw } else { &[] };
            raw.iter()
                .map(|c| lower(l, &case.params, c, plain))
                .collect()
        };
        // A side's own refactor must accept its own callers.
        let b_plain: &[usize] = if case.b_ops.is_some() { &[HELPER] } else { &[] };
        World {
            lang: l,
            style: case.style,
            exists: b || !case.new_file,
            sigs: [sig(FOO), sig(HELPER)],
            base: calls(!case.new_file, &case.base, &[FOO, HELPER]),
            a: calls(a, &case.a_calls, &[FOO]),
            b: calls(b, &case.b_calls, b_plain),
            inline: case.inline,
            idle: b && case.idle,
            shadow: case.shadow.filter(|_| b),
        }
    }

    fn apply(&self, func: usize, change: &Change) -> Result<World, Refused> {
        let mut out = self.clone();
        let changes = match change {
            Change::Rename => {
                out.sigs[func].name = new_name(self.lang, func).into();
                return Ok(out);
            }
            Change::Sig(changes) => changes,
        };
        let params = &mut out.sigs[func].params;
        let ids = |ps: &[(String, String)]| ps.iter().map(|p| p.0.clone()).collect::<Vec<_>>();
        let mut orders = vec![ids(params)];
        for c in changes {
            match c {
                SigChange::Add { index, param, .. } => {
                    params.insert(*index, (param[..2].to_string(), param.clone()));
                }
                SigChange::Remove { index, .. } | SigChange::RemoveRest { index, .. } => {
                    params.remove(*index);
                }
                SigChange::Move { from, to } => {
                    let p = params.remove(*from);
                    params.insert(*to, p);
                }
            }
            orders.push(ids(params));
        }
        for list in [&mut out.base, &mut out.a, &mut out.b] {
            for c in list.iter_mut() {
                *c = c.apply(self.lang, func, changes, &orders)?;
            }
        }
        Ok(out)
    }

    fn all(&self, ops: &[(usize, Change)]) -> Result<World, Refused> {
        ops.iter()
            .try_fold(self.clone(), |w, (func, c)| w.apply(*func, c))
    }

    fn callee(&self, func: usize) -> String {
        let name = &self.sigs[func].name;
        match (self.style, self.lang) {
            (Def | Plain, _) => name.clone(),
            (Alias, GO) => format!("u.{name}"),
            (Alias, _) => ["f", "h"][func].into(),
            (Namespace, GO) => format!("util.{name}"),
            (Namespace, _) => format!("lib.{name}"),
        }
    }

    fn function(&self, id: &str, body: &[String]) -> String {
        let l = self.lang;
        let lines: String = body
            .iter()
            .map(|b| match l {
                TS => format!("    {b};\n"),
                PY => format!("    {b}\n"),
                _ => format!("\t_ = {b}\n"),
            })
            .collect();
        match l {
            TS => format!("\nexport function {id}() {{\n{lines}}}\n"),
            PY => format!("\n\ndef {id}():\n{lines}"),
            _ => format!("\nfunc {id}() {{\n{lines}}}\n"),
        }
    }

    /// Everything after the imports and definitions.
    fn body(&self) -> String {
        let mut s = String::from(decoys(self.lang));
        for (i, c) in self.a.iter().enumerate() {
            s += &self.function(&format!("from_a{i}"), &[c.render(self)]);
        }
        let inline = self.inline && !self.base.is_empty() && !self.b.is_empty();
        for (i, c) in self.base.iter().enumerate() {
            let mut lines = vec![c.render(self)];
            if inline && i + 1 == self.base.len() {
                lines.push(self.b[0].render(self));
            }
            s += &self.function(&format!("old{i}"), &lines);
        }
        for (i, c) in self.b.iter().enumerate().skip(usize::from(inline)) {
            s += &self.function(&format!("from_b{i}"), &[c.render(self)]);
        }
        if self.idle {
            s += &self.function("idle", &["w".into()]);
        }
        if let Some(local) = self.shadow {
            s += shadow(self.lang, local);
        }
        s
    }

    /// The defining file, then the merged file if that is another one.
    fn files(&self) -> Vec<(&'static str, String)> {
        let l = self.lang;
        let [first, second] = &self.sigs;
        let define = |s: &Sig| {
            let ps: Vec<&str> = s.params.iter().map(|p| p.1.as_str()).collect();
            let (name, ps) = (&s.name, ps.join(", "));
            match l {
                TS => format!("export function {name}({ps}) {{\n    return 0;\n}}\n"),
                PY => format!("def {name}({ps}):\n    return 0\n"),
                _ => format!("func {name}({ps}) int {{\n\treturn 0\n}}\n"),
            }
        };
        let (path, user, other) = match l {
            TS => (
                "src/lib.ts",
                "src/app.ts",
                "import * as other from './other';\n",
            ),
            PY => ("pkg/lib.py", "pkg/app.py", "import pkg.other as other\n"),
            _ if self.style == Plain => (
                "util/lib.go",
                "util/app.go",
                "import other \"example.com/m/other\"\n",
            ),
            _ => (
                "util/lib.go",
                "app/app.go",
                "import other \"example.com/m/other\"\n",
            ),
        };
        let package = |p: &str| match l {
            GO => format!("package {p}\n\n"),
            _ => String::new(),
        };
        let mut def = package("util") + other + "\n" + &define(first) + "\n" + &define(second);
        if self.style == Def {
            def += &self.body();
            return vec![(path, def)];
        }
        if !self.exists {
            return vec![(path, def)];
        }
        let (f, h) = (&first.name, &second.name);
        let import = match (l, self.style) {
            (TS, Plain) => format!("import {{ {f}, {h} }} from './lib';\n"),
            (TS, Alias) => format!("import {{ {f} as f, {h} as h }} from './lib';\n"),
            (TS, _) => "import * as lib from './lib';\n".into(),
            (PY, Plain) => format!("from pkg.lib import {f}, {h}\n"),
            (PY, Alias) => format!("from .lib import {f} as f, {h} as h\n"),
            (PY, _) => "import pkg.lib as lib\n".into(),
            (_, Plain) => String::new(),
            (_, Alias) => "import u \"example.com/m/util\"\n".into(),
            _ => "import \"example.com/m/util\"\n".into(),
        };
        let pkg = if self.style == Plain { "util" } else { "app" };
        let text = package(pkg) + other + &import + &self.body();
        vec![(path, def), (user, text)]
    }

    /// The merged file: its path is the same in every version.
    fn text(&self) -> String {
        if !self.exists {
            return String::new();
        }
        self.files().pop().expect("a file").1
    }
}

/// A comment, a string, a method and another module's function, all `foo`.
fn decoys(l: Language) -> &'static str {
    match l {
        TS => "\n// foo(1, 2)\nconst text = \"foo(1, 2) é\";\nclass K {\n    foo(a, b) {\n        return this.foo(1,  2);\n    }\n}\nother.foo(1,  2);\n",
        PY => "\n# foo(1, 2)\ntext = \"foo(1, 2) é\"\n\n\nclass K:\n    def foo(self, a,  b):\n        return self.foo(1,  2)\n\n\nother.foo(1,  2)\n",
        _ => "\n// Foo(1, 2)\nvar text = \"Foo(1, 2) é\"\n\ntype K struct{}\n\nfunc (k K) Foo(a int,  b int) int {\n\treturn k.Foo(1,  2)\n}\n\nvar _ = other.Foo(1,  2)\n",
    }
}

fn shadow(l: Language, local: bool) -> &'static str {
    match (l, local) {
        (TS, false) => "\nfunction shadow(foo) {\n    return foo(1,  2);\n}\n",
        (TS, true) => "\nfunction shadow() {\n    const foo = w;\n    return foo(1,  2);\n}\n",
        (PY, false) => "\n\ndef shadow(foo):\n    return foo(1,  2)\n",
        (PY, true) => "\n\ndef shadow():\n    foo = w\n    return foo(1,  2)\n",
        (_, false) => "\nfunc shadow(Foo func(int, int) int) int {\n\treturn Foo(1,  2)\n}\n",
        (_, true) => "\nfunc shadow() int {\n\tFoo := w\n\treturn Foo(1,  2)\n}\n",
    }
}

/// The raw operations of the side that refactors `func`, with valid indexes,
/// and whether one of them mentions the other side's function.
fn resolve(l: Language, func: usize, params: usize, raw: &RawOps) -> (Vec<(usize, Change)>, bool) {
    let mut len = params;
    let mut mentions = false;
    let changes: Vec<SigChange> = raw
        .changes
        .iter()
        .enumerate()
        .map(|(k, r)| match r.kind {
            1 if len > 0 => {
                len -= 1;
                SigChange::Remove {
                    index: r.a % (len + 1),
                    name: None,
                }
            }
            2 if len > 0 => SigChange::Move {
                from: r.a % len,
                to: r.b % len,
            },
            _ => {
                len += 1;
                let mut param = declared(l, &format!("q{k}"));
                let mut arg = added_arg(l, r.atom);
                let other = format!("{}(1)", old_name(l, 1 - func));
                match r.mention {
                    Some(Mention::Param) if l != GO => param += &format!(" = {other}"),
                    Some(_) => arg = other,
                    None => {}
                }
                mentions |= r.mention.is_some();
                SigChange::Add {
                    index: r.a % len,
                    param,
                    arg,
                }
            }
        })
        .collect();
    let sig = (func, Change::Sig(changes));
    let rename = (func, Change::Rename);
    match raw.rename {
        Rename::No => (vec![sig], mentions),
        Rename::Before => (vec![rename, sig], mentions),
        Rename::After => (vec![sig, rename], mentions),
        Rename::Only => (vec![rename], false),
    }
}

/// Run the side's refactors with `plan`, one after the other, and return the
/// recorded operations. Each step must give the model's files.
fn record(start: &World, changes: &[(usize, Change)]) -> Result<(Vec<Op>, World), TestCaseError> {
    let mut w = start.clone();
    let mut ops = Vec::new();
    for (func, change) in changes {
        let mut files = w.files();
        let (file, symbol) = (files[0].0.to_string(), w.sigs[*func].name.clone());
        let op = match change {
            Change::Rename => Op::Rename {
                file,
                symbol,
                to: new_name(w.lang, *func).into(),
                via: Vec::new(),
            },
            Change::Sig(changes) => Op::Signature {
                file,
                symbol,
                changes: changes.clone(),
                via: Vec::new(),
            },
        };
        let sources: Vec<SourceFile> = files
            .iter()
            .map(|(path, text)| SourceFile { path, text })
            .collect();
        let p = plan(&sources, &op)
            .map_err(|e| TestCaseError::fail(format!("{e}\n{op:?}\n{files:#?}")))?;
        for c in p.changes {
            let f = files.iter_mut().find(|f| f.0 == c.path);
            f.expect("a file that was given").1 = c.new_text;
        }
        w = w
            .apply(*func, change)
            .map_err(|_| TestCaseError::fail(format!("the model refuses {op:?}\n{w:#?}")))?;
        prop_assert_eq!(&files, &w.files(), "{:?}", op);
        ops.push(p.op);
    }
    Ok((ops, w))
}

/// A merge as the driver sees it, and the model behind it.
struct Setup {
    path: &'static str,
    base: String,
    /// The side that refactored `foo`.
    a: String,
    b: String,
    a_ops: Vec<Op>,
    b_ops: Vec<Op>,
    /// A's operations mention `helper`, or B's `foo`, and both have some.
    crossed: bool,
    a_changes: Vec<(usize, Change)>,
    b_changes: Vec<(usize, Change)>,
    a_world: World,
    b_world: World,
}

fn setup(l: Language, case: &Case) -> Result<Setup, TestCaseError> {
    let (a_changes, a_mentions) = resolve(l, FOO, case.params[FOO], &case.a_ops);
    let (b_changes, b_mentions) = match &case.b_ops {
        Some(raw) => resolve(l, HELPER, case.params[HELPER], raw),
        None => (Vec::new(), false),
    };
    let base = World::new(l, case, false, false);
    let (a_ops, a_world) = record(&World::new(l, case, true, false), &a_changes)?;
    let (b_ops, b_world) = record(&World::new(l, case, false, true), &b_changes)?;
    let s = Setup {
        path: World::new(l, case, true, true)
            .files()
            .pop()
            .expect("a file")
            .0,
        base: base.text(),
        a: a_world.text(),
        b: b_world.text(),
        crossed: !b_ops.is_empty() && (a_mentions || b_mentions),
        a_ops,
        b_ops,
        a_changes,
        b_changes,
        a_world,
        b_world,
    };
    for t in [&s.base, &s.a, &s.b] {
        prop_assert!(verify(l, t).is_ok(), "generated {}:\n{}", s.path, t);
    }
    Ok(s)
}

/// `prepare` both ways round, which must agree. The order of `replayed` may
/// differ.
fn both_ways(
    path: &str,
    [base, a, b]: [&str; 3],
    a_ops: &[Op],
    b_ops: &[Op],
) -> Result<Option<Prepared>, TestCaseError> {
    let p = prepare(path, base, a, b, a_ops, b_ops);
    let q = prepare(path, base, b, a, b_ops, a_ops);
    let texts = p.as_ref().map(|p| [&p.base, &p.ours, &p.theirs]);
    let swapped = q.as_ref().map(|q| [&q.base, &q.theirs, &q.ours]);
    prop_assert_eq!(
        texts,
        swapped,
        "swapping the sides of {}\n{:?}\n{:?}\n{}\n{}\n{}",
        path,
        a_ops,
        b_ops,
        base,
        a,
        b
    );
    Ok(p)
}

/// The merge the driver would do: of the prepared texts, or the originals.
fn merged(path: &str, texts: [&str; 3], p: Option<&Prepared>) -> MergeOutcome {
    let [b, o, t] = p.map_or(texts, |p| [&p.base, &p.ours, &p.theirs]);
    merge_files(path.as_ref(), b, o, t, &MergeOptions::default())
        .unwrap_or_else(|e| panic!("{path} {e:?}\n{b}\n{o}\n{t}"))
}

/// What the generator reached, for one language.
#[derive(Clone, Copy, Debug, Default)]
struct Reached {
    /// Replays that rewrote a call to `foo` B added.
    replayed: u32,
    new_files: u32,
    renamed: u32,
    both_ops: u32,
    nested: u32,
    /// The new signature doesn't fit a call.
    refused: u32,
    /// `foo` is also a local where the function is called by that name.
    shadow_refused: u32,
    /// It is, in a file that calls the function through an alias or module.
    shadow_kept: u32,
    /// An added argument calls the function the other side refactored.
    crossed: u32,
}

fn check(l: Language, case: &Case, r: &mut Reached) -> Result<(), TestCaseError> {
    let s = setup(l, case)?;
    let texts = [s.base.as_str(), &s.a, &s.b];
    let got = both_ways(s.path, texts, &s.a_ops, &s.b_ops)?;
    let about = || {
        format!(
            "{}\nA: {:?}\nB: {:?}\n--- base\n{}\n--- a\n{}\n--- b\n{}",
            s.path, s.a_ops, s.b_ops, s.base, s.a, s.b
        )
    };
    let bound = case.shadow.is_some() && matches!(case.style, Def | Plain);
    let want = s
        .a_world
        .all(&s.b_changes)
        .and_then(|a| Ok((a, s.b_world.all(&s.a_changes)?)));
    let (want_a, want_b) = match want {
        Ok(w) if !s.crossed && !bound => w,
        refused => {
            prop_assert!(got.is_none(), "should be refused: {:#?}\n{}", got, about());
            r.crossed += u32::from(s.crossed);
            r.shadow_refused += u32::from(bound && !s.crossed);
            r.refused += u32::from(refused.is_err() && !bound && !s.crossed);
            return Ok(());
        }
    };
    if want_a.text() == s.a && want_b.text() == s.b {
        prop_assert!(got.is_none(), "nothing to replay: {:#?}\n{}", got, about());
        return Ok(());
    }
    // Base callers are plain, so every order accepts them.
    let changes = [s.a_changes.as_slice(), &s.b_changes].concat();
    let want_base = World::new(l, case, false, false)
        .all(&changes)
        .expect("base callers are plain");
    // Each side's callers as its own refactor left them, then the other's. A
    // side may have removed an argument whose call the other can't rewrite, so
    // one order for all callers would refuse a merge that is fine.
    let want_merged = World {
        a: want_a.a.clone(),
        ..want_b.clone()
    };
    let Some(p) = got else {
        return Err(TestCaseError::fail(format!("not replayed: {}", about())));
    };
    prop_assert_eq!(&p.base, &want_base.text(), "base of {}", about());
    prop_assert_eq!(&p.ours, &want_a.text(), "a of {}", about());
    prop_assert_eq!(&p.theirs, &want_b.text(), "b of {}", about());

    match merged(s.path, texts, Some(&p)) {
        MergeOutcome::Clean(text) => {
            prop_assert_eq!(text, want_merged.text(), "merge of {}", about())
        }
        MergeOutcome::Conflict { merged, .. } => {
            prop_assert!(!case.a_calls.is_empty(), "{}\n{}", merged, about())
        }
    }

    let adds = |f: &dyn Fn(&Call) -> bool| s.b_world.b.iter().any(|c| c.any(f));
    if adds(&|c| c.func == FOO) {
        r.replayed += 1;
        r.new_files += u32::from(case.new_file);
        r.renamed += u32::from(case.a_ops.rename != Rename::No);
        r.both_ops += u32::from(case.b_ops.is_some());
        r.nested += u32::from(adds(&|c| {
            c.args
                .iter()
                .any(|a| matches!(&a.val, Val::Call(i) if i.func == FOO || c.func == FOO))
        }));
        r.shadow_kept += u32::from(case.shadow.is_some());
    }
    Ok(())
}

#[test]
fn new_callers_match_or_the_replay_is_refused() {
    let config = config();
    let n = config.cases;
    let reached = RefCell::new([Reached::default(); 3]);
    let result = TestRunner::new(config).run(&cases(), |case| {
        for (l, r) in LANGS.into_iter().zip(reached.borrow_mut().iter_mut()) {
            check(l, &case, r)?;
        }
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    for (l, r) in LANGS.iter().zip(reached.borrow().iter()) {
        println!("{l:?} of {n}: {r:?}");
        // About half of what the fixed seed reaches.
        assert!(
            r.replayed >= n / 6
                && r.new_files >= n / 26
                && r.renamed >= n / 16
                && r.both_ops >= n / 14
                && r.nested >= n / 16
                && r.refused >= n / 40
                && r.shadow_refused >= n / 20
                && r.shadow_kept >= n / 28
                && r.crossed >= n / 15,
            "{l:?} of {n}: {r:?}"
        );
    }
}

/// B adds `foo(w, helper(foo(w, w, ...xs)))`, then removes `helper`'s
/// parameter: the call A's change can't rewrite is gone, so this replays.
#[test]
fn a_call_the_other_side_removed_does_not_refuse() {
    let call = |func, args: Vec<RawArg>, spread| RawCall {
        func,
        args,
        omit: 0,
        keywords: 0,
        spread,
    };
    let w = || RawArg::Atom(0);
    let inner = call(FOO, vec![w(), w()], true);
    let helper = call(HELPER, vec![RawArg::Call(inner)], false);
    let ops = |kind| RawOps {
        changes: vec![RawChange {
            kind,
            a: 0,
            b: 0,
            atom: 1,
            mention: None,
        }],
        rename: Rename::No,
    };
    let case = Case {
        style: Plain,
        new_file: false,
        params: [2, 1],
        base: vec![call(FOO, vec![w(), w()], false)],
        a_calls: Vec::new(),
        b_calls: vec![call(FOO, vec![w(), RawArg::Call(helper)], false)],
        inline: false,
        idle: false,
        shadow: None,
        a_ops: ops(0),
        b_ops: Some(ops(1)),
    };
    for l in LANGS {
        // A's change alone, before B's refactor, can't rewrite the inner call.
        let (a_changes, _) = resolve(l, FOO, case.params[FOO], &case.a_ops);
        let early = World::new(l, &case, false, true).all(&a_changes);
        assert!(early.is_err(), "{l:?}");
        let mut r = Reached::default();
        check(l, &case, &mut r).unwrap_or_else(|e| panic!("{l:?}: {e}"));
        assert_eq!(r.replayed, 1, "{l:?}");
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
        _ => noise.to_string(),
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn nothing_to_do(mut case in cases(), idle in any::<bool>()) {
        case.new_file = false;
        case.shadow = None;
        for l in LANGS {
            // Callers on both sides, but nothing recorded.
            let s = setup(l, &case)?;
            let texts = [s.base.as_str(), &s.a, &s.b];
            prop_assert!(both_ways(s.path, texts, &[], &[])?.is_none());

            // A file with a `foo` of its own, whose calls stay.
            let path = match l {
                TS => "src/own.ts",
                PY => "pkg/own.py",
                _ => "own/own.go",
            };
            let own = World { style: Def, ..World::new(l, &case, false, false) };
            let more = World { style: Def, ..World::new(l, &case, false, true) };
            let (own, more) = (own.text(), more.text());
            prop_assert!(both_ways(path, [&own, &own, &more], &s.a_ops, &s.b_ops)?.is_none());

            // B leaves the file alone, or adds a function that calls nothing.
            // Old callers may still be replayed, so the merge is what counts.
            let quiet = Case {
                b_calls: Vec::new(),
                b_ops: None,
                idle,
                ..case.clone()
            };
            let s = setup(l, &quiet)?;
            let texts = [s.base.as_str(), &s.a, &s.b];
            prop_assert_eq!(s.base == s.b, !idle);
            let p = both_ways(s.path, texts, &s.a_ops, &[])?;
            let want = World { idle, ..s.a_world.clone() }.text();
            match merged(s.path, texts, p.as_ref()) {
                MergeOutcome::Clean(text) => prop_assert_eq!(text, want),
                MergeOutcome::Conflict { merged, .. } => prop_assert!(false, "{}", merged),
            }
        }
    }

    #[test]
    fn damaged_input_never_panics(
        case in cases(),
        how in 0..4u8,
        at in any::<u16>(),
        noise in "([(){}\\[\\],#/*'\"`é\n \\\\=.]|foo|p0){0,12}",
        far in prop::option::of((0..3u8, prop_oneof![0..12usize, Just(usize::MAX)])),
    ) {
        for l in LANGS {
            let mut s = setup(l, &case)?;
            if let (Some((kind, index)), Some(Op::Signature { changes, .. })) = (
                far,
                s.a_ops.iter_mut().find(|o| matches!(o, Op::Signature { .. })),
            ) {
                changes.push(match kind {
                    0 => SigChange::Add {
                        index,
                        param: declared(l, "q9"),
                        arg: "w".into(),
                    },
                    1 => SigChange::Remove { index, name: None },
                    _ => SigChange::Move { from: 0, to: index },
                });
            }
            for k in 0..3 {
                let mut texts = [s.base.clone(), s.a.clone(), s.b.clone()];
                texts[k] = damage(&texts[k], how, at.into(), &noise);
                let texts = [texts[0].as_str(), &texts[1], &texts[2]];
                let p = both_ways(s.path, texts, &s.a_ops, &s.b_ops)?;
                if let Some(p) = &p {
                    for (new, old) in [&p.base, &p.ours, &p.theirs].into_iter().zip(texts) {
                        prop_assert!(new == old || verify(l, new).is_ok(), "{}\n{}", old, new);
                    }
                }
                merged(s.path, texts, p.as_ref());
            }
        }
    }
}
