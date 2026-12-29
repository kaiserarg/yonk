//! Check constructor calls (`new K(..)` in TypeScript and JavaScript, `K(..)`
//! in Python) against a model of the argument counts each constructor takes:
//! one side changes a constructor, the other adds calls written for the old
//! one. The model also writes the merged text, so no merge engine is involved.
//!
//! Every call fits the constructor its author saw, as code that ran before the
//! merge does. Calls with keyword arguments are left out: they belong to
//! another check of the same kind (`checks/kwargs_python.rs`).
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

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
    Js,
    Py,
}
use Lang::*;

/// One name starts with the other, so a finding must name the right one.
const NAMES: [&str; 2] = ["Box", "BoxItem"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Required,
    /// `x?` in TypeScript.
    Optional,
    Default,
    Rest,
    /// Python: keyword-only, with a default.
    Keyword,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Param {
    id: usize,
    role: Role,
    /// How it is written.
    form: usize,
}

/// The parameters of a constructor, without `self`.
#[derive(Clone, Debug, PartialEq)]
struct Params(Vec<Param>);

impl Params {
    fn count(&self, roles: &[Role]) -> usize {
        self.0.iter().filter(|p| roles.contains(&p.role)).count()
    }

    fn has(&self, role: Role) -> bool {
        self.count(&[role]) > 0
    }

    /// Arguments can't be left out before the last required parameter.
    fn min(&self) -> usize {
        let last = self.0.iter().rposition(|p| p.role == Role::Required);
        last.map_or(0, |i| i + 1)
    }

    fn max(&self) -> Option<usize> {
        let plain = self.count(&[Role::Required, Role::Optional, Role::Default]);
        (!self.has(Role::Rest)).then_some(plain)
    }

    fn accepts(&self, n: usize) -> bool {
        n >= self.min() && self.max().map_or(true, |max| n <= max)
    }

    /// An accepted number of arguments, picked by `seed`.
    fn fit(&self, seed: usize) -> usize {
        let min = self.min();
        min + seed % (self.max().unwrap_or(min + 2) - min + 1)
    }

    /// Put the parameters in an order `lang` allows.
    fn normalize(&mut self, lang: Lang) {
        self.0.sort_by_key(|p| match p.role {
            Role::Rest => 2,
            Role::Keyword => 3,
            // JavaScript takes a required parameter after a default one.
            Role::Optional | Role::Default if lang == Py => 1,
            _ => 0,
        });
        let min = self.min();
        for (i, p) in self.0.iter_mut().enumerate() {
            // TypeScript has no required parameter after `x?`.
            if p.role == Role::Optional && (lang != Ts || i < min) {
                p.role = Role::Default;
            }
        }
    }

    fn render(&self, lang: Lang) -> String {
        let mut out: Vec<String> = Vec::new();
        if lang == Py {
            out.push("self".into());
        }
        for p in &self.0 {
            let name = format!("p{}", p.id);
            if p.role == Role::Keyword && !self.has(Role::Rest) {
                out.push("*".into());
            }
            out.push(match (p.role, lang) {
                (Role::Required, Ts) => match p.form % 4 {
                    0 => format!("private {name}: any"),
                    1 => format!("{{ {name}, q{name} }}: any"),
                    2 => format!("{name}: Map<string, number>"),
                    _ => format!("{name}: number"),
                },
                (Role::Required, Js) if p.form % 4 == 0 => format!("[{name}, q{name}]"),
                (Role::Required, Py) if p.form % 4 == 0 => format!("{name}: Dict[str, int]"),
                (Role::Required, _) => name,
                (Role::Optional, _) => format!("{name}?: number"),
                (Role::Default, Ts) if p.form % 2 == 0 => format!("readonly {name}: number = 1"),
                (Role::Default, Py) if p.form % 2 == 0 => format!("{name}: tuple = (1, 2)"),
                (Role::Default, _) => format!("{name} = [1, 2]"),
                (Role::Rest, Ts) => format!("...{name}: number[]"),
                (Role::Rest, Js) => format!("...{name}"),
                (Role::Rest, Py) => format!("*{name}"),
                (Role::Keyword, _) => format!("{name}=1"),
            });
        }
        out.join(", ")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Plain,
    /// With a base class in the same file.
    Extends,
    /// Python: the fields are the parameters.
    Dataclass,
    /// One version has no constructor of its own but inherits one from a file
    /// outside the merge.
    Inherits,
}

#[derive(Clone, Debug)]
struct Class {
    kind: Kind,
    /// `None`: inherited.
    old: Option<Params>,
    new: Option<Params>,
    changer: MergeSide,
}

impl Class {
    fn params(&self, changed: bool) -> Option<&Params> {
        if changed { &self.new } else { &self.old }.as_ref()
    }

    /// A count for a call whose author saw the changed or the old class.
    fn fit(&self, changed: bool, seed: usize) -> usize {
        self.params(changed).map_or(seed % 4, |p| p.fit(seed))
    }

    /// Old and new parameters, if the check can know them.
    fn known(&self) -> Option<(&Params, &Params)> {
        match self.kind {
            Kind::Plain | Kind::Extends => self.old.as_ref().zip(self.new.as_ref()),
            Kind::Dataclass | Kind::Inherits => None,
        }
    }

    fn render(&self, lang: Lang, name: &str, export: &str, changed: bool) -> String {
        let params = self.params(changed);
        let base = match self.kind {
            Kind::Plain | Kind::Dataclass => None,
            Kind::Extends => Some("Root"),
            Kind::Inherits => Some("Base"),
        };
        if lang != Py {
            let extends = base.map_or(String::new(), |b| format!(" extends {b}"));
            let body = if base.is_some() { " super(); " } else { "" };
            let ctor = params.map_or(String::new(), |p| {
                format!("  constructor({}) {{{body}}}\n", p.render(lang))
            });
            return format!(
                "{export}class {name}{extends} {{\n{ctor}  size() {{\n    return 1;\n  }}\n}}\n"
            );
        }
        let bases = base.map_or(String::new(), |b| format!("({b})"));
        let size = "    def size(self):\n        return 1\n";
        match params {
            Some(p) if self.kind == Kind::Dataclass => {
                let fields: String =
                    p.0.iter()
                        .map(|p| match p.role {
                            Role::Required => format!("    p{}: int\n", p.id),
                            _ => format!("    p{}: int = 1\n", p.id),
                        })
                        .collect();
                format!("@dataclass\nclass {name}:\n{fields}\n{size}")
            }
            Some(p) => {
                let init = p.render(lang);
                format!("class {name}{bases}:\n    def __init__({init}):\n        pass\n\n{size}")
            }
            None => format!("class {name}{bases}:\n{size}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Local {
    Param,
    Const,
    Loop,
    Class,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Plain,
    Spread,
    /// A local hides the class.
    Shadowed(Local),
    /// A local of the same name that does not reach the call.
    Decoy,
}

#[derive(Clone, Debug)]
struct Call {
    class: usize,
    /// Whether the side that changes the class adds it, or the other one.
    by_changer: bool,
    seed: usize,
    shape: Shape,
    /// Where the call is, for plain ones, and how the arguments are written.
    place: usize,
    args: usize,
    use_file: bool,
    /// The merge resolution rewrote it for the new constructor.
    adapted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Side(MergeSide),
    Merged,
}
use Version::*;

#[derive(Clone, Debug)]
struct Case {
    lang: Lang,
    classes: [Class; 2],
    /// A call in base per class, which the changing side repairs.
    existing: [usize; 2],
    calls: Vec<Call>,
    two_files: bool,
    /// JavaScript: the first class is the default export.
    default_export: bool,
}

fn other(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

impl Case {
    fn author(&self, call: &Call) -> MergeSide {
        let changer = self.classes[call.class].changer;
        if call.by_changer {
            changer
        } else {
            other(changer)
        }
    }

    /// The plain arguments of `call` in `version`.
    fn arg_count(&self, call: &Call, version: Version) -> usize {
        let new = call.by_changer || (call.adapted && version == Merged);
        self.classes[call.class].fit(new, call.seed)
    }

    fn file_of(&self, call: &Call) -> usize {
        usize::from(self.two_files && call.use_file)
    }

    /// The calls to class `i` that the merge kept as written for the old one,
    /// with their plain argument counts.
    fn kept(&self, i: usize) -> impl Iterator<Item = (&Call, usize)> {
        self.calls
            .iter()
            .filter(move |c| c.class == i && !c.by_changer && !c.adapted)
            .map(|c| (c, self.arg_count(c, Merged)))
    }

    /// The calls that must be reported: class, file, argument count.
    fn broken(&self) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        for (i, class) in self.classes.iter().enumerate() {
            let Some((_, new)) = class.known() else {
                continue;
            };
            out.extend(
                self.kept(i)
                    .filter(|(c, n)| {
                        matches!(c.shape, Shape::Plain | Shape::Decoy) && !new.accepts(*n)
                    })
                    .map(|(c, n)| (i, self.file_of(c), n)),
            );
        }
        out
    }

    /// Why calls that must not be reported look like they should be: the
    /// count is not the number of parameters, or would be wrong for a call
    /// that reached a constructor with the parameters shown.
    fn near_misses(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (i, class) in self.classes.iter().enumerate() {
            for (call, n) in self.kept(i) {
                let (Some(_), Some(new)) = (&class.old, &class.new) else {
                    out.push("inherited");
                    continue;
                };
                let fits = new.accepts(n);
                match call.shape {
                    _ if class.kind == Kind::Dataclass => {
                        if !fits {
                            out.push("dataclass");
                        }
                    }
                    Shape::Spread if !fits => out.push("spread"),
                    Shape::Shadowed(_) if !fits => out.push("shadowed"),
                    Shape::Plain | Shape::Decoy if fits && class.old != class.new => {
                        if new.has(Role::Rest) && n >= new.0.len() {
                            out.push("rest");
                        } else if n < new.0.len() {
                            for (role, what) in [
                                (Role::Optional, "optional"),
                                (Role::Default, "default"),
                                (Role::Rest, "rest"),
                            ] {
                                if new.has(role) {
                                    out.push(what);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    fn call_expr(&self, class: usize, n: usize, form: usize, spread: bool) -> String {
        const ARGS: [&str; 5] = ["1", "\"a, b\"", "[1, 2]", "pick(1, 2)", "(3)"];
        let name = NAMES[class];
        let mut args: Vec<&str> = (0..n).map(|i| ARGS[(form + i) % ARGS.len()]).collect();
        if spread {
            args.push(if self.lang == Py { "*xs" } else { "...xs" });
        }
        let list = args.join(", ");
        let trailing = if args.is_empty() { "" } else { "," };
        match (self.lang, form % 6) {
            (Py, 1) if n == 1 && !spread => format!("{name}(x for x in xs)"),
            (Py, 2) => format!("{name}(\n        # one, two\n        {list}{trailing}\n    )"),
            (Py, _) => format!("{name}({list})"),
            (_, 1) if args.is_empty() => format!("new {name}"),
            (_, 2) => format!("new {name}(/* one, two */ {list}{trailing})"),
            _ => format!("new {name}({list})"),
        }
    }

    /// The `i`-th added call, in a definition of its own.
    fn render_call(&self, i: usize, call: &Call, n: usize) -> String {
        let name = NAMES[call.class];
        let e = self.call_expr(call.class, n, call.args, call.shape == Shape::Spread);
        let py = self.lang == Py;
        let function = |param: &str, body: String| {
            if py {
                format!("def use{i}({param}):\n{body}")
            } else {
                let ty = if self.lang == Ts && !param.is_empty() {
                    ": any"
                } else {
                    ""
                };
                format!("export function use{i}({param}{ty}) {{\n{body}}}\n")
            }
        };
        let ret = if py {
            format!("    return {e}\n")
        } else {
            format!("  return {e};\n")
        };
        match (call.shape, py) {
            (Shape::Plain | Shape::Spread, true) => match call.place % 3 {
                0 => format!("v{i} = {e}\n"),
                1 => format!("class User{i}:\n    def make(self):\n        return {e}\n"),
                _ => function("", ret),
            },
            (Shape::Plain | Shape::Spread, false) => match call.place % 4 {
                0 => format!("export const v{i} = {e};\n"),
                1 => format!("class User{i} {{\n  made = {e};\n}}\n"),
                2 => format!("export const use{i} = () => {e};\n"),
                _ => function("", ret),
            },
            (Shape::Decoy, true) => {
                function("", format!("    pick([{name} for {name} in xs])\n{ret}"))
            }
            (Shape::Decoy, false) => function(
                "",
                format!("  {{\n    const {name} = 1;\n    pick({name});\n  }}\n{ret}"),
            ),
            (Shape::Shadowed(Local::Param), _) => function(name, ret),
            (Shape::Shadowed(Local::Const), true) => {
                function("", format!("    {name} = pick()\n{ret}"))
            }
            (Shape::Shadowed(Local::Const), false) => {
                function("", format!("  const {name} = pick();\n{ret}"))
            }
            (Shape::Shadowed(Local::Loop), true) => {
                function("", format!("    for {name} in xs:\n        {e}\n"))
            }
            (Shape::Shadowed(Local::Loop), false) => function(
                "",
                format!("  for (const {name} of xs) {{\n    {e};\n  }}\n"),
            ),
            (Shape::Shadowed(Local::Class), true) => function(
                "",
                format!("    class {name}:\n        def __init__(self, *a):\n            pass\n\n{ret}"),
            ),
            (Shape::Shadowed(Local::Class), false) => function(
                "",
                format!("  class {name} {{\n    constructor(...a) {{}}\n  }}\n{ret}"),
            ),
        }
    }

    fn paths(&self) -> Vec<&'static str> {
        let all = match self.lang {
            Ts => ["src/lib.ts", "src/app.ts"],
            Js => ["src/lib.js", "src/app.js"],
            Py => ["pkg/lib.py", "pkg/app.py"],
        };
        all[..=usize::from(self.two_files)].to_vec()
    }

    fn render(&self, version: Version, file: usize) -> String {
        let [a, b] = NAMES;
        let mut parts: Vec<String> = Vec::new();
        parts.push(match (self.lang, file) {
            (Py, 0) => "from dataclasses import dataclass\nfrom outside import Base\n".into(),
            (Py, _) => format!("from .lib import {a}, {b}\n"),
            (_, 0) => "import { Base } from \"./outside\";\n".into(),
            _ if self.default_export => format!("import {a}, {{ {b} }} from \"./lib\";\n"),
            _ => format!("import {{ {a}, {b} }} from \"./lib\";\n"),
        });
        let changed = |i: usize| match version {
            Base => false,
            Side(side) => side == self.classes[i].changer,
            Merged => true,
        };
        if file == 0 {
            parts.push(match self.lang {
                Py => "class Root:\n    pass\n".into(),
                _ => "class Root {}\n".into(),
            });
            for (i, class) in self.classes.iter().enumerate() {
                let export = match i {
                    0 if self.default_export => "export default ",
                    _ => "export ",
                };
                parts.push(class.render(self.lang, NAMES[i], export, changed(i)));
            }
        }
        if file + 1 == self.paths().len() {
            for (i, &seed) in self.existing.iter().enumerate() {
                let n = self.classes[i].fit(changed(i), seed);
                let e = self.call_expr(i, n, 0, false);
                parts.push(match self.lang {
                    Py => format!("first{i} = {e}\n"),
                    _ => format!("export const first{i} = {e};\n"),
                });
            }
        }
        for (i, call) in self.calls.iter().enumerate() {
            let there = match version {
                Base => false,
                Side(side) => side == self.author(call),
                Merged => true,
            };
            if there && self.file_of(call) == file {
                parts.push(self.render_call(i, call, self.arg_count(call, version)));
            }
        }
        parts.join(if self.lang == Py { "\n\n" } else { "\n" })
    }

    /// Each file's text in one version.
    fn texts(&self, version: Version) -> Vec<String> {
        (0..self.paths().len())
            .map(|file| self.render(version, file))
            .collect()
    }

    fn lang(&self) -> Language {
        match self.lang {
            Ts => Language::TypeScript,
            Js => Language::JavaScript,
            Py => Language::Python,
        }
    }

    /// The arity findings of a merge, given each version's texts per file.
    /// A merge of one file runs through `check`, which leaves out the path.
    fn findings(&self, versions: [&[String]; 4]) -> Vec<Finding> {
        let [base, ours, theirs, merged] = versions;
        let paths = self.paths();
        let mut found = if let [path] = paths[..] {
            let mut found = check(self.lang(), &base[0], &ours[0], &theirs[0], &merged[0]);
            for f in &mut found {
                f.path = Some(path.into());
            }
            found
        } else {
            let files: Vec<FileVersions> = paths
                .iter()
                .enumerate()
                .map(|(i, path)| FileVersions {
                    path,
                    base: &base[i],
                    ours: &ours[i],
                    theirs: &theirs[i],
                    merged: &merged[i],
                })
                .collect();
            check_merge(&files)
        };
        found.retain(|f| f.kind == FindingKind::ArityMismatch);
        found.sort();
        found
    }
}

/// `f` as the merge with ours and theirs swapped must report it.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(other);
    f.message = f
        .message
        .replace("ours", "\0")
        .replace("theirs", "ours")
        .replace('\0', "theirs");
    f
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Add(Role),
    Remove,
    /// A required parameter gets a default, or a default one loses it.
    ToggleDefault,
    Nothing,
}

fn class(lang: Lang) -> impl Strategy<Value = Class> {
    let change = prop_oneof![
        5 => Just(Change::Add(Role::Required)),
        2 => Just(Change::Add(Role::Optional)),
        1 => Just(Change::Add(Role::Default)),
        1 => Just(Change::Add(Role::Rest)),
        4 => Just(Change::Remove),
        3 => Just(Change::ToggleDefault),
        1 => Just(Change::Nothing),
    ];
    let role = prop_oneof![
        4 => Just(Role::Required),
        2 => Just(Role::Optional),
        1 => Just(Role::Default),
    ];
    let kind = prop_oneof![
        5 => Just(Kind::Plain),
        2 => Just(Kind::Extends),
        2 => Just(if lang == Py { Kind::Dataclass } else { Kind::Plain }),
        1 => Just(Kind::Inherits),
    ];
    (
        prop::collection::vec((role, 0usize..4), 0..4),
        prop::bool::weighted(0.1),
        prop::bool::weighted(0.2),
        kind,
        change,
        (any::<usize>(), 0usize..4, any::<bool>()),
        any::<bool>(),
    )
        .prop_map(
            move |(list, rest, keyword, kind, change, (at, form, gains), ours)| {
                let mut list: Vec<Param> = list
                    .into_iter()
                    .enumerate()
                    .map(|(id, (role, form))| Param { id, role, form })
                    .collect();
                let extra = |id, role| Param { id, role, form };
                if rest && kind != Kind::Dataclass {
                    list.push(extra(7, Role::Rest));
                }
                if keyword && lang == Py && kind != Kind::Dataclass {
                    list.push(extra(8, Role::Keyword));
                }
                let mut old = Params(list);
                old.normalize(lang);
                let mut new = old.clone();
                let slots = new.0.len();
                match change {
                    Change::Add(Role::Rest) if rest || kind == Kind::Dataclass => {}
                    Change::Add(role) => new.0.insert(at % (slots + 1), extra(9, role)),
                    Change::Remove if slots > 0 => {
                        new.0.remove(at % slots);
                    }
                    Change::ToggleDefault if slots > 0 => {
                        let p = &mut new.0[at % slots];
                        p.role = match p.role {
                            Role::Required => Role::Default,
                            Role::Optional | Role::Default => Role::Required,
                            role => role,
                        };
                    }
                    _ => {}
                }
                new.normalize(lang);
                let (mut old, mut new) = (Some(old), Some(new));
                if kind == Kind::Inherits {
                    // The side adds a constructor of its own, or drops it.
                    *(if gains { &mut old } else { &mut new }) = None;
                }
                Class {
                    kind,
                    old,
                    new,
                    changer: if ours {
                        MergeSide::Ours
                    } else {
                        MergeSide::Theirs
                    },
                }
            },
        )
}

fn call() -> impl Strategy<Value = Call> {
    let shape = prop_oneof![
        5 => Just(Shape::Plain),
        2 => Just(Shape::Spread),
        1 => Just(Shape::Shadowed(Local::Param)),
        1 => Just(Shape::Shadowed(Local::Const)),
        1 => Just(Shape::Shadowed(Local::Loop)),
        1 => Just(Shape::Shadowed(Local::Class)),
        2 => Just(Shape::Decoy),
    ];
    (
        0usize..2,
        prop::bool::weighted(0.2),
        0usize..12,
        shape,
        0usize..12,
        0usize..30,
        any::<bool>(),
        prop::bool::weighted(0.15),
    )
        .prop_map(
            |(class, by_changer, seed, shape, place, args, use_file, adapted)| Call {
                class,
                by_changer,
                seed,
                shape,
                place,
                args,
                use_file,
                adapted,
            },
        )
}

fn cases() -> impl Strategy<Value = Case> {
    prop_oneof![3 => Just(Ts), 3 => Just(Js), 4 => Just(Py)]
        .prop_flat_map(|lang| {
            (
                Just(lang),
                [class(lang), class(lang)],
                [0usize..12, 0usize..12],
                prop::collection::vec(call(), 1..5),
                any::<bool>(),
                any::<bool>(),
            )
        })
        .prop_map(
            |(lang, classes, existing, calls, two_files, default_export)| {
                let mut case = Case {
                    lang,
                    classes,
                    existing,
                    calls,
                    two_files,
                    default_export,
                };
                // A second class of the name, even a local one, makes the
                // name ambiguous: the check then reports no call to it.
                let broken = case.broken();
                for call in &mut case.calls {
                    if call.shape == Shape::Shadowed(Local::Class)
                        && broken.iter().any(|b| b.0 == call.class)
                    {
                        call.shape = Shape::Shadowed(Local::Const);
                    }
                }
                case
            },
        )
}

#[test]
fn reports_exactly_the_calls_that_no_longer_fit() {
    let config = config();
    let cases_run = config.cases;
    let seen: RefCell<BTreeMap<String, u32>> = RefCell::default();
    let bump = |what: &str| *seen.borrow_mut().entry(what.into()).or_default() += 1;
    TestRunner::new(config)
        .run(&cases(), |c| {
            let base = c.texts(Base);
            let ours = c.texts(Side(MergeSide::Ours));
            let theirs = c.texts(Side(MergeSide::Theirs));
            let merged = c.texts(Merged);
            let all = [&base, &ours, &theirs, &merged];
            let mut ctx = String::new();
            for (label, texts) in ["base", "ours", "theirs", "merged"].iter().zip(all) {
                for (path, text) in c.paths().iter().zip(texts) {
                    ctx += &format!("--- {path} {label}\n{text}");
                    // The check is silent on a file it can't parse.
                    let parsed = parse_entities(c.lang(), text);
                    prop_assert!(parsed.is_ok(), "{:?}\n{}", parsed, ctx);
                }
            }

            // One finding per class and file, which counts the calls.
            let broken = c.broken();
            let mut expected: BTreeMap<(&str, &str), (usize, MergeSide)> = BTreeMap::new();
            for &(class, file, _) in &broken {
                expected
                    .entry((c.paths()[file], NAMES[class]))
                    .or_insert((0, c.classes[class].changer))
                    .0 += 1;
            }
            let found = c.findings([&base, &ours, &theirs, &merged]);
            let named: Vec<_> = found
                .iter()
                .map(|f| (f.path.as_deref().unwrap_or(""), f.symbol.as_str()))
                .collect();
            let wanted: Vec<_> = expected.keys().copied().collect();
            prop_assert_eq!(named, wanted, "{:#?}\n{}", found, ctx);
            for (f, (n, side)) in found.iter().zip(expected.values()) {
                let plural = if *n == 1 { "" } else { "s" };
                let count = format!("added {n} call{plural} with");
                prop_assert_eq!(f.side, Some(*side), "{:#?}\n{}", f, ctx);
                prop_assert!(f.message.contains(&count), "{count}: {f:#?}\n{ctx}");
            }

            // Swapping the sides changes nothing but their names.
            let mut back: Vec<Finding> = c
                .findings([&base, &theirs, &ours, &merged])
                .into_iter()
                .map(swapped)
                .collect();
            back.sort();
            prop_assert_eq!(&back, &found, "swapped\n{}", ctx);

            // One side equals base, so the merge is the other side. The merged
            // text as that side is a change that broke its own calls.
            for versions in [
                [&base, &ours, &base, &ours],
                [&base, &base, &theirs, &theirs],
                [&base, &merged, &base, &merged],
                [&base, &base, &merged, &merged],
            ] {
                let found = c.findings(versions.map(|v| &v[..]));
                prop_assert!(found.is_empty(), "one-sided: {found:#?}\n{ctx}");
            }

            if broken.is_empty() {
                let mut near = c.near_misses();
                near.sort_unstable();
                near.dedup();
                if !near.is_empty() {
                    bump("near miss");
                }
                near.into_iter().for_each(bump);
                return Ok(());
            }
            bump("broken");
            bump(match c.lang {
                Ts => "broken ts",
                Js => "broken js",
                Py => "broken py",
            });
            if broken.iter().any(|b| b.1 == 1) {
                bump("broken in the importing file");
            }
            if expected.len() > 1 {
                bump("several findings");
            }
            let min = |class: usize| c.classes[class].new.as_ref().map_or(0, Params::min);
            if broken.iter().any(|&(class, _, n)| n < min(class)) {
                bump("too few");
            }
            if broken.iter().any(|&(class, _, n)| n > min(class)) {
                bump("too many");
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));

    // The generator must reach every shape, not pass vacuously.
    let seen = seen.into_inner();
    eprintln!("{seen:?} of {cases_run}");
    for (what, share) in [
        ("broken", 10),
        ("near miss", 10),
        ("broken ts", 60),
        ("broken js", 60),
        ("broken py", 60),
        ("broken in the importing file", 60),
        ("several findings", 256),
        ("too few", 60),
        ("too many", 60),
        ("optional", 256),
        ("default", 60),
        ("rest", 256),
        ("spread", 256),
        ("inherited", 60),
        ("dataclass", 256),
        ("shadowed", 60),
    ] {
        let n = seen.get(what).copied().unwrap_or(0);
        assert!(n * share >= cases_run, "{what}: only {n} of {cases_run}");
    }
}
