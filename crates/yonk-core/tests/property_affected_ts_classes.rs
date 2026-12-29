//! `TestMap::affected` never misses a test in a generated TypeScript repo of
//! classes: a test whose calls lead to a changed method, constructor, field
//! initialiser, static block or base class is always selected, and a test
//! that touches no class related to the change is not. The oracle follows
//! the generated calls; nothing is compiled or run.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::{select as one_of, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::verify::{diff_entities, ChangedEntity, Framework, Selection, TestFile, TestMap};

/// Cases per property unless `PROPTEST_CASES` says otherwise. The floors of
/// [`Counts::at_least`] are set for this many.
const CASES: u32 = 256;

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: match std::env::var_os("PROPTEST_CASES") {
            Some(_) => env.cases,
            None => CASES,
        },
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(tree: &Tree) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-classes-{}-{n}", std::process::id());
        let dir = Dir(std::env::temp_dir().join(name));
        for (path, text) in tree {
            dir.write(path, text);
        }
        dir
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let full = self.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn map(&self) -> TestMap {
        TestMap::build(self, None).unwrap()
    }
}

impl Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<String, usize>>);

impl Counts {
    fn hit(&self, name: impl Into<String>) {
        *self.0.borrow_mut().entry(name.into()).or_default() += 1;
    }

    /// Checked only when at least [`CASES`] cases ran.
    fn at_least(&self, floor: usize, names: &[&str]) {
        if config().cases < CASES {
            return;
        }
        let counts = self.0.borrow();
        for &name in names {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:#?}");
        }
    }
}

/// Path -> text.
type Tree = BTreeMap<String, String>;

const PACKAGE: &str = "{ \"name\": \"app\", \"devDependencies\": { \"vitest\": \"^3.0.0\" } }\n";

// What proptest generates and shrinks. Every choice is an `Index`, lowered
// to a valid one by `Repo::new`, so any shrunk plan is a valid repo.

/// How a class is declared and exported.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Decl {
    Class,
    /// `class C {}` and `export { C as X }`.
    Alias,
    /// `export default class C {}`; the first of a file only.
    Default,
    /// `export const C = class {}`, which never splits.
    Const,
}

/// How a file names a class or helper of another file. A default export is
/// always imported as one.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    Named,
    Renamed,
    Namespace,
    Default,
}

#[derive(Debug, Clone)]
struct RefPlan {
    class: Index,
    /// Take a class of the same file if there is one.
    near: bool,
    form: Form,
    barrel: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum MakerKind {
    New,
    Make,
    Helper,
    Ternary,
}

#[derive(Debug, Clone)]
struct MakerPlan {
    kind: MakerKind,
    a: RefPlan,
    b: RefPlan,
    flag: bool,
    /// In a test: through a `const mk = () => ...` of the test file.
    local: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CallKind {
    This,
    Super,
    Static,
    ThisField,
    Made,
    MadeField,
    Text,
}

#[derive(Debug, Clone)]
struct CallPlan {
    kind: CallKind,
    maker: MakerPlan,
    name: Index,
    field: Index,
    /// `const o = <maker>; o.m()`, not `<maker>.m()`.
    bound: bool,
}

type BodyPlan = Vec<CallPlan>;

#[derive(Debug, Clone)]
struct ClassPlan {
    file: Index,
    /// Has no base or subclass, sets each field once and calls through it:
    /// the only shape whose `this.f.m()` narrows (`this_fields.rs`).
    holder: bool,
    decl: Decl,
    base: Option<RefPlan>,
    methods: BTreeMap<usize, BodyPlan>,
    statics: BTreeMap<usize, BodyPlan>,
    /// `static make()`: `new this()`, or `new` of another class.
    make: Option<Option<RefPlan>>,
    to_string: Option<BodyPlan>,
    /// Set in the initialiser, in the constructor or in both.
    fields: BTreeMap<usize, (MakerPlan, Option<MakerPlan>, bool)>,
    inits: InitPlan,
}

#[derive(Debug, Clone)]
struct InitPlan {
    constructor: Option<BodyPlan>,
    field: Option<BodyPlan>,
    static_field: Option<BodyPlan>,
    static_block: Option<BodyPlan>,
}

#[derive(Debug, Clone)]
struct HelperPlan {
    file: Index,
    arrow: bool,
    maker: MakerPlan,
}

#[derive(Debug, Clone)]
struct Plan {
    modules: usize,
    classes: Vec<ClassPlan>,
    helpers: Vec<HelperPlan>,
    tests: Vec<BodyPlan>,
}

fn ref_plan() -> impl Strategy<Value = RefPlan> {
    let form = one_of(vec![Form::Named, Form::Renamed, Form::Namespace]);
    (
        any::<Index>(),
        prop::bool::weighted(0.8),
        form,
        any::<bool>(),
    )
        .prop_map(|(class, near, form, barrel)| RefPlan {
            class,
            near,
            form,
            barrel,
        })
}

/// `ternaries` of about ten objects come from a `? :`.
fn maker_plan(ternaries: usize) -> impl Strategy<Value = MakerPlan> {
    use MakerKind::*;
    let mut kinds = vec![New, New, Make, Make, Make, Make, Helper];
    kinds.extend(vec![Ternary; ternaries]);
    let kind = one_of(kinds);
    (
        kind,
        ref_plan(),
        ref_plan(),
        any::<bool>(),
        prop::bool::weighted(0.3),
    )
        .prop_map(|(kind, a, b, flag, local)| MakerPlan {
            kind,
            a,
            b,
            flag,
            local,
        })
}

fn body_plan(calls: std::ops::RangeInclusive<usize>) -> impl Strategy<Value = BodyPlan> {
    use CallKind::*;
    let kind = one_of(vec![
        This, This, This, This, Super, Super, Static, ThisField, Made, Made, Made, MadeField, Text,
        Text,
    ]);
    let call = (
        kind,
        maker_plan(2),
        any::<Index>(),
        any::<Index>(),
        any::<bool>(),
    )
        .prop_map(|(kind, maker, name, field, bound)| CallPlan {
            kind,
            maker,
            name,
            field,
            bound,
        });
    prop::collection::vec(call, calls)
}

fn class_plan() -> impl Strategy<Value = ClassPlan> {
    let decl = prop_oneof![
        7 => Just(Decl::Class),
        2 => Just(Decl::Alias),
        2 => Just(Decl::Default),
        1 => Just(Decl::Const),
    ];
    let maybe = |p: f64| prop::option::weighted(p, body_plan(0..=2));
    // A field set to one of two classes must not pass for the first.
    let field = (
        maker_plan(8),
        prop::option::weighted(0.2, maker_plan(8)),
        any::<bool>(),
    );
    let inits = (maybe(0.3), maybe(0.2), maybe(0.15), maybe(0.04)).prop_map(
        |(constructor, field, static_field, static_block)| InitPlan {
            constructor,
            field,
            static_field,
            static_block,
        },
    );
    (
        any::<Index>(),
        decl,
        prop::option::weighted(0.75, ref_plan()),
        prop::collection::btree_map(0..6usize, body_plan(0..=2), 1..=3),
        prop::collection::btree_map(0..2usize, body_plan(0..=2), 0..=1),
        prop::option::weighted(0.6, prop::option::weighted(0.7, ref_plan())),
        maybe(0.3),
        prop::collection::btree_map(0..2usize, field, 0..=2),
        (inits, prop::bool::weighted(0.3)),
    )
        .prop_map(
            |(file, decl, base, methods, statics, make, to_string, fields, (inits, holder))| {
                ClassPlan {
                    file,
                    holder,
                    decl,
                    base,
                    methods,
                    statics,
                    make,
                    to_string,
                    fields,
                    inits,
                }
            },
        )
}

fn plan() -> impl Strategy<Value = Plan> {
    let helper = (any::<Index>(), any::<bool>(), maker_plan(2))
        .prop_map(|(file, arrow, maker)| HelperPlan { file, arrow, maker });
    (
        2usize..=5,
        prop::collection::vec(class_plan(), 3..=8),
        prop::collection::vec(helper, 0..=3),
        prop::collection::vec(body_plan(1..=2), 2..=4),
    )
        .prop_map(|(modules, classes, helpers, tests)| Plan {
            modules,
            classes,
            helpers,
            tests,
        })
}

// The repo a plan stands for.

/// Class `i` has a method `m{OWN + i}` no other class has. A shared name is
/// often mentioned elsewhere in what a test runs, which hides a call linked
/// to the wrong class; this one is mentioned only where it is called. It
/// calls that of what each field holds, and of what its own `make()` gives.
const OWN: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Item {
    Class(usize),
    Helper(usize),
}

/// A class or helper named in a file; `link` is `None` for one of its own.
#[derive(Debug, Clone, Copy)]
struct Ref {
    item: Item,
    link: Option<(Form, bool)>,
}

impl Ref {
    fn class(&self) -> usize {
        match self.item {
            Item::Class(c) => c,
            Item::Helper(h) => unreachable!("h{h} is no class"),
        }
    }
}

/// An expression that gives an object.
#[derive(Debug, Clone)]
enum Maker {
    New(Ref),
    Make(Ref),
    /// Calls the helper.
    Helper(Ref),
    /// `true ? new A() : new B()`
    Ternary(bool, Ref, Ref),
    /// Through a function of the test file.
    Local(Box<Maker>),
}

/// Instance methods, fields and static methods by number: `m0`, `f0`, `s0`.
#[derive(Debug, Clone)]
enum Call {
    This(usize),
    Super(usize),
    Static(Ref, usize),
    ThisStatic(usize),
    ThisField(usize, usize),
    Made(Maker, bool, usize),
    MadeField(Maker, bool, usize, usize),
    Text(Maker, bool),
}

type Body = Vec<Call>;

#[derive(Debug, Default)]
struct Class {
    file: usize,
    decl: Option<Decl>,
    base: Option<Ref>,
    methods: BTreeMap<usize, Body>,
    statics: BTreeMap<usize, Body>,
    /// `Some(None)` returns `new this()`.
    make: Option<Option<Ref>>,
    to_string: Option<Body>,
    /// The value given by the initialiser and by the constructor.
    fields: BTreeMap<usize, [Option<Maker>; 2]>,
    constructor: Option<Body>,
    field: Option<Body>,
    static_field: Option<Body>,
    static_block: Option<Body>,
}

#[derive(Debug)]
struct Helper {
    file: usize,
    arrow: bool,
    maker: Maker,
}

/// A piece of code with a literal to edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Unit {
    Method(usize, usize),
    Static(usize, usize),
    Make(usize),
    ToString(usize),
    Constructor(usize),
    Field(usize),
    StaticField(usize),
    StaticBlock(usize),
    Helper(usize),
}

impl Unit {
    fn item(self) -> Item {
        match self {
            Unit::Method(c, _) | Unit::Static(c, _) => Item::Class(c),
            Unit::Make(c) | Unit::ToString(c) | Unit::Constructor(c) => Item::Class(c),
            Unit::Field(c) | Unit::StaticField(c) | Unit::StaticBlock(c) => Item::Class(c),
            Unit::Helper(h) => Item::Helper(h),
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Unit::Method(..) => "changed method",
            Unit::Static(..) => "changed static method",
            Unit::Make(_) => "changed factory",
            Unit::ToString(_) => "changed toString",
            Unit::Constructor(_) => "changed constructor",
            Unit::Field(_) => "changed field",
            Unit::StaticField(_) => "changed static field",
            Unit::StaticBlock(_) => "changed static block",
            Unit::Helper(_) => "changed helper",
        }
    }

    /// The name of the member, as the entity has it.
    fn member(self) -> Option<String> {
        Some(match self {
            Unit::Method(_, m) => format!("m{m}"),
            Unit::Static(_, s) => format!("s{s}"),
            Unit::Make(_) => "make".into(),
            Unit::ToString(_) => "toString".into(),
            Unit::Constructor(_) => "constructor".into(),
            Unit::Field(_) => "v".into(),
            Unit::StaticField(_) => "sv".into(),
            Unit::StaticBlock(_) | Unit::Helper(_) => return None,
        })
    }
}

/// Where a body stands: `this` is an instance of the class, or the class.
#[derive(Debug, Clone, Copy)]
enum Scope {
    Instance(usize),
    Static(usize),
    Test,
}

#[derive(Debug)]
struct Repo {
    modules: usize,
    /// The last one is `Lone`, which nothing but the last test uses.
    classes: Vec<Class>,
    helpers: Vec<Helper>,
    tests: Vec<Body>,
}

/// One of `items`, unless there is none.
fn pick<T: Copy>(index: Index, items: &[T]) -> Option<T> {
    (!items.is_empty()).then(|| items[index.index(items.len())])
}

fn module_path(file: usize) -> String {
    format!("src/m{file}.ts")
}

impl Repo {
    fn new(plan: &Plan) -> Repo {
        let mut with_default = BTreeSet::new();
        let mut repo = Repo {
            modules: plan.modules,
            classes: Vec::new(),
            helpers: Vec::new(),
            tests: Vec::new(),
        };
        // What the bodies need to know first: names, bases, what makes what.
        for (i, p) in plan.classes.iter().enumerate() {
            let file = p.file.index(plan.modules);
            let decl = match p.decl {
                Decl::Default if !with_default.insert(file) => Decl::Class,
                decl => decl,
            };
            repo.classes.push(Class {
                file,
                decl: Some(decl),
                methods: BTreeMap::from([(OWN + i, Vec::new())]),
                statics: p.statics.keys().map(|&s| (s, Vec::new())).collect(),
                ..Class::default()
            });
            let lower = |p: &RefPlan| repo.class_ref(p, file, |c| c < i);
            let parent = |p| repo.class_ref(p, file, |c| c < i && !plan.classes[c].holder);
            let base = p.base.as_ref().filter(|_| !p.holder).and_then(parent);
            let make = p.make.as_ref().map(|o| o.as_ref().and_then(lower));
            let names = p.methods.keys().map(|&m| (m, Vec::new()));
            repo.classes[i].methods.extend(names);
            repo.classes[i].base = base;
            repo.classes[i].make = make;
        }
        let all = repo.classes.len();
        for p in &plan.helpers {
            let file = p.file.index(plan.modules);
            let maker = repo.maker(&p.maker, file, all).unwrap();
            repo.helpers.push(Helper {
                file,
                arrow: p.arrow,
                maker,
            });
        }
        // A field holds an object of an earlier class: construction ends.
        for (i, p) in plan.classes.iter().enumerate() {
            let file = repo.classes[i].file;
            for (&f, (value, second, in_constructor)) in &p.fields {
                let mut value = value.clone();
                if p.holder {
                    // `new ns.C()` does not narrow.
                    for r in [&mut value.a, &mut value.b] {
                        if r.form == Form::Namespace {
                            r.form = Form::Renamed;
                        }
                    }
                }
                let Some(value) = repo.maker(&value, file, i) else {
                    continue;
                };
                let second = second.as_ref().filter(|_| !p.holder);
                let second = second.and_then(|m| repo.maker(m, file, i));
                let both = match (second, in_constructor) {
                    (Some(second), _) => [Some(value), Some(second)],
                    (None, true) => [None, Some(value)],
                    (None, false) => [Some(value), None],
                };
                repo.classes[i].fields.insert(f, both);
            }
        }
        for (i, p) in plan.classes.iter().enumerate() {
            let file = repo.classes[i].file;
            let body = |b: &BodyPlan| repo.body(b, file, Scope::Instance(i));
            let fixed = |b: &BodyPlan| repo.body(b, file, Scope::Static(i));
            let through = |b: &BodyPlan| {
                let mut b = b.clone();
                if let Some(call) = b.first_mut().filter(|_| p.holder) {
                    call.kind = CallKind::ThisField;
                }
                body(&b)
            };
            let class = &repo.classes[i];
            let mut own: Body = class
                .fields
                .keys()
                .map(|&f| Call::ThisField(f, OWN + repo.held(i, f).unwrap()))
                .collect();
            if class.make.is_some() {
                let maker = Maker::Make(Ref {
                    item: Item::Class(i),
                    link: None,
                });
                let made = repo.made(&maker);
                own.push(Call::Made(maker, true, OWN + made));
            }
            let methods = p.methods.iter().map(|(&m, b)| (m, through(b))).collect();
            let statics = p.statics.iter().map(|(&s, b)| (s, fixed(b))).collect();
            let to_string = p.to_string.as_ref().map(body);
            let sets = repo.classes[i].fields.values().any(|f| f[1].is_some());
            let none = Vec::new();
            let constructor = p.inits.constructor.as_ref().or(sets.then_some(&none));
            let constructor = constructor.map(body);
            let field = p.inits.field.as_ref().map(body);
            let static_field = p.inits.static_field.as_ref().map(fixed);
            let static_block = p.inits.static_block.as_ref().map(fixed);
            let class = &mut repo.classes[i];
            class.methods.extend::<BTreeMap<_, _>>(methods);
            class.methods.insert(OWN + i, own);
            class.statics = statics;
            class.to_string = to_string;
            class.constructor = constructor;
            class.field = field;
            class.static_field = static_field;
            class.static_block = static_block;
        }
        for (i, p) in plan.tests.iter().enumerate() {
            let body = repo.body(p, plan.modules + i, Scope::Test);
            repo.tests.push(body);
        }
        let lone = Ref {
            item: Item::Class(all),
            link: Some((Form::Named, false)),
        };
        repo.classes.push(Class {
            decl: Some(Decl::Class),
            methods: BTreeMap::from([(0, Vec::new())]),
            ..Class::default()
        });
        repo.tests.push(vec![Call::Made(Maker::New(lone), true, 0)]);
        repo
    }

    fn link(&self, item: Item, p: &RefPlan, from: usize) -> Ref {
        let (file, default, n) = match item {
            Item::Class(c) => {
                let class = &self.classes[c];
                (class.file, class.decl == Some(Decl::Default), c)
            }
            Item::Helper(h) => (self.helpers[h].file, false, h),
        };
        let link = match p.form {
            _ if file == from => None,
            // `export *` leaves the default export out.
            _ if default => Some((Form::Default, false)),
            // One binding of a name per file, so one place it comes from.
            Form::Named => Some((Form::Named, (from + n) % 2 == 1)),
            form => Some((form, p.barrel)),
        };
        Ref { item, link }
    }

    /// A class that `ok` holds for, named in file `from`.
    fn class_ref(&self, p: &RefPlan, from: usize, ok: impl Fn(usize) -> bool) -> Option<Ref> {
        let all: Vec<usize> = (0..self.classes.len()).filter(|&c| ok(c)).collect();
        let near: Vec<usize> = all
            .iter()
            .copied()
            .filter(|&c| self.classes[c].file == from)
            .collect();
        let from_all = || pick(p.class, &all);
        let class = match p.near {
            true => pick(p.class, &near).or_else(from_all),
            false => from_all(),
        }?;
        Some(self.link(Item::Class(class), p, from))
    }

    /// An object of a class below `limit`.
    fn maker(&self, p: &MakerPlan, from: usize, limit: usize) -> Option<Maker> {
        let new = |p: &RefPlan| self.class_ref(p, from, |c| c < limit);
        match p.kind {
            MakerKind::New => {}
            MakerKind::Make => {
                let ok = |c| c < limit && self.maker_of(c).is_some();
                if let Some(r) = self.class_ref(&p.a, from, ok) {
                    return Some(Maker::Make(r));
                }
            }
            MakerKind::Helper => {
                let ok: Vec<usize> = (0..self.helpers.len())
                    .filter(|&h| self.made(&self.helpers[h].maker) < limit)
                    .collect();
                if let Some(h) = pick(p.a.class, &ok) {
                    return Some(Maker::Helper(self.link(Item::Helper(h), &p.a, from)));
                }
            }
            MakerKind::Ternary => return Some(Maker::Ternary(p.flag, new(&p.a)?, new(&p.b)?)),
        }
        new(&p.a).map(Maker::New)
    }

    fn body(&self, plan: &BodyPlan, from: usize, scope: Scope) -> Body {
        plan.iter().map(|p| self.call(p, from, scope)).collect()
    }

    /// The call `p` stands for, or the nearest one that exists here.
    fn call(&self, p: &CallPlan, from: usize, scope: Scope) -> Call {
        let method = |class| pick(p.name, &self.visible(class, |c| &c.methods));
        let field = |class| {
            let f = pick(p.field, &self.visible(class, |c| &c.fields))?;
            Some((f, method(self.held(class, f)?)?))
        };
        match (p.kind, scope) {
            (CallKind::ThisField, Scope::Instance(c)) => {
                if let Some((f, m)) = field(c) {
                    return Call::ThisField(f, m);
                }
            }
            (CallKind::Super, Scope::Instance(c)) => {
                if let Some(m) = self.base(c).and_then(method) {
                    return Call::Super(m);
                }
            }
            (CallKind::This, Scope::Static(c)) => {
                if let Some(s) = pick(p.name, &self.visible(c, |c| &c.statics)) {
                    return Call::ThisStatic(s);
                }
            }
            (CallKind::Static, _) => {
                let ok = |c| !self.visible(c, |c| &c.statics).is_empty();
                if let Some(r) = self.class_ref(&p.maker.a, from, ok) {
                    let s = pick(p.name, &self.visible(r.class(), |c| &c.statics));
                    return Call::Static(r, s.unwrap());
                }
            }
            _ => {}
        }
        if let (CallKind::This | CallKind::Super | CallKind::ThisField, Scope::Instance(c)) =
            (p.kind, scope)
        {
            return Call::This(method(c).unwrap());
        }
        let maker = self.maker(&p.maker, from, self.classes.len()).unwrap();
        let class = self.made(&maker);
        let maker = match scope {
            Scope::Test if p.maker.local => Maker::Local(Box::new(maker)),
            _ => maker,
        };
        match p.kind {
            CallKind::Text => Call::Text(maker, p.bound),
            CallKind::MadeField | CallKind::ThisField if field(class).is_some() => {
                let (f, m) = field(class).unwrap();
                Call::MadeField(maker, p.bound, f, m)
            }
            _ => Call::Made(maker, p.bound, method(class).unwrap()),
        }
    }

    // How JavaScript looks members up.

    fn base(&self, class: usize) -> Option<usize> {
        self.classes[class].base.map(|r| r.class())
    }

    /// `class` and its bases, nearest first.
    fn chain(&self, class: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(class), |&c| self.base(c))
    }

    fn visible<T>(&self, class: usize, of: impl Fn(&Class) -> &BTreeMap<usize, T>) -> Vec<usize> {
        let names: BTreeSet<usize> = self
            .chain(class)
            .flat_map(|c| of(&self.classes[c]).keys().copied())
            .collect();
        names.into_iter().collect()
    }

    fn find(&self, class: usize, has: impl Fn(&Class) -> bool) -> Option<usize> {
        self.chain(class).find(|&c| has(&self.classes[c]))
    }

    /// The class whose `make` runs on `class.make()`.
    fn maker_of(&self, class: usize) -> Option<usize> {
        self.find(class, |c| c.make.is_some())
    }

    /// The class of the object `maker` gives.
    fn made(&self, maker: &Maker) -> usize {
        match maker {
            Maker::New(r) => r.class(),
            Maker::Make(r) => {
                let definer = self.maker_of(r.class()).unwrap();
                let other = self.classes[definer].make.unwrap();
                other.map_or(r.class(), |o| o.class())
            }
            Maker::Helper(r) => match r.item {
                Item::Helper(h) => self.made(&self.helpers[h].maker),
                Item::Class(c) => unreachable!("C{c} is no helper"),
            },
            Maker::Ternary(flag, a, b) => if *flag { a } else { b }.class(),
            Maker::Local(inner) => self.made(inner),
        }
    }

    /// The class of what field `f` of a `class` holds: its last write.
    fn held(&self, class: usize, f: usize) -> Option<usize> {
        let owner = self.find(class, |c| c.fields.contains_key(&f))?;
        let [first, second] = &self.classes[owner].fields[&f];
        second.as_ref().or(first.as_ref()).map(|m| self.made(m))
    }

    fn units(&self) -> Vec<Unit> {
        let mut out = Vec::new();
        for (i, c) in self.classes.iter().enumerate() {
            out.extend(c.methods.keys().map(|&m| Unit::Method(i, m)));
            out.extend(c.statics.keys().map(|&s| Unit::Static(i, s)));
            out.extend(c.make.map(|_| Unit::Make(i)));
            for (body, unit) in [
                (&c.to_string, Unit::ToString(i)),
                (&c.constructor, Unit::Constructor(i)),
                (&c.field, Unit::Field(i)),
                (&c.static_field, Unit::StaticField(i)),
                (&c.static_block, Unit::StaticBlock(i)),
            ] {
                out.extend(body.as_ref().map(|_| unit));
            }
        }
        out.extend((0..self.helpers.len()).map(Unit::Helper));
        out
    }

    fn file_of(&self, item: Item) -> usize {
        match item {
            Item::Class(c) => self.classes[c].file,
            Item::Helper(h) => self.helpers[h].file,
        }
    }

    /// The name of `item` in its own file.
    fn name(&self, item: Item) -> String {
        match item {
            Item::Class(c) if c + 1 == self.classes.len() => "Lone".into(),
            Item::Class(c) => format!("C{c}"),
            Item::Helper(h) => format!("h{h}"),
        }
    }

    fn test_path(&self, test: usize) -> String {
        match test + 1 == self.tests.len() {
            true => "src/lone.test.ts".into(),
            false => format!("src/t{test}.test.ts"),
        }
    }

    // The text of the repo.

    /// Every file, with the literal of `edited` changed.
    fn render(&self, edited: Option<Unit>) -> Tree {
        let literal = |unit| if edited == Some(unit) { 1001 } else { 1 };
        let mut files: Vec<Out> = (0..self.modules).map(Out::new).collect();
        for i in 0..self.classes.len() {
            self.class_text(i, &literal, &mut files[self.classes[i].file]);
        }
        for (i, h) in self.helpers.iter().enumerate() {
            let out = &mut files[h.file];
            let maker = self.maker_text(&h.maker, out);
            let block = format!(
                "{{\n  void {};\n  return {maker};\n}}",
                literal(Unit::Helper(i))
            );
            out.body += &match h.arrow {
                true => format!("export const h{i} = () => {block};\n"),
                false => format!("export function h{i}() {block}\n"),
            };
        }
        let mut tree = Tree::from([("package.json".into(), PACKAGE.into())]);
        for (i, out) in files.into_iter().enumerate() {
            tree.insert(module_path(i), out.text());
            let star = format!("export * from './m{i}';\n");
            tree.insert(format!("src/star{i}.ts"), star);
        }
        for (i, body) in self.tests.iter().enumerate() {
            let mut out = Out::new(self.modules + i);
            out.imports
                .insert("import { expect, test } from 'vitest';".into());
            let (lines, value) = self.body_text(body, 1, true, &mut out);
            out.body = format!(
                "test('case {i} é', () => {{\n{lines}  expect({value}).toBeDefined();\n}});\n"
            );
            tree.insert(self.test_path(i), out.text());
        }
        tree
    }

    fn class_text(&self, i: usize, literal: &dyn Fn(Unit) -> usize, out: &mut Out) {
        let c = &self.classes[i];
        let mut text = String::new();
        for (f, [first, _]) in &c.fields {
            text += &match first {
                Some(maker) => format!("  f{f} = {};\n", self.maker_text(maker, out)),
                None => format!("  f{f}: any;\n"),
            };
        }
        for (name, body, unit) in [
            ("v", &c.field, Unit::Field(i)),
            ("static sv", &c.static_field, Unit::StaticField(i)),
        ] {
            if let Some(body) = body {
                let (_, value) = self.body_text(body, literal(unit), false, out);
                text += &format!("  {name} = {value};\n");
            }
        }
        if let Some(body) = &c.static_block {
            let (lines, value) = self.body_text(body, literal(Unit::StaticBlock(i)), true, out);
            text += &format!("  static {{\n{lines}  void ({value});\n  }}\n");
        }
        if let Some(body) = &c.constructor {
            text += "  constructor() {\n";
            if c.base.is_some() {
                text += "  super();\n";
            }
            for (f, [_, second]) in &c.fields {
                if let Some(maker) = second {
                    text += &format!("  this.f{f} = {};\n", self.maker_text(maker, out));
                }
            }
            let (lines, value) = self.body_text(body, literal(Unit::Constructor(i)), true, out);
            text += &format!("{lines}  void ({value});\n  }}\n");
        }
        let methods = c.methods.iter().map(|(&m, b)| (Unit::Method(i, m), b));
        let statics = c.statics.iter().map(|(&s, b)| (Unit::Static(i, s), b));
        let to_string = c.to_string.iter().map(|b| (Unit::ToString(i), b));
        for (unit, body) in methods.chain(statics).chain(to_string) {
            let (lines, value) = self.body_text(body, literal(unit), true, out);
            let fixed = if matches!(unit, Unit::Static(..)) {
                "static "
            } else {
                ""
            };
            let name = unit.member().unwrap();
            text += &format!("  {fixed}{name}() {{\n{lines}  return {value};\n  }}\n");
        }
        if let Some(other) = &c.make {
            let class = match other {
                Some(r) => self.ref_text(r, out),
                None => "this".into(),
            };
            let literal = literal(Unit::Make(i));
            text +=
                &format!("  static make() {{\n  void {literal};\n  return new {class}();\n  }}\n");
        }
        let extends = match &c.base {
            Some(r) => format!(" extends {}", self.ref_text(r, out)),
            None => String::new(),
        };
        let name = self.name(Item::Class(i));
        out.body += &match c.decl.unwrap() {
            Decl::Class => format!("export class {name}{extends} {{\n{text}}}\n"),
            Decl::Alias => {
                format!("class {name}{extends} {{\n{text}}}\nexport {{ {name} as X{i} }};\n")
            }
            Decl::Default => format!("export default class {name}{extends} {{\n{text}}}\n"),
            Decl::Const => format!("export const {name} = class{extends} {{\n{text}}};\n"),
        };
    }

    /// The statements of `body` and the value it returns. Without `lines`
    /// (an initialiser) there is no place for a `const`.
    fn body_text(&self, body: &Body, n: usize, lines: bool, out: &mut Out) -> (String, String) {
        let mut text = String::new();
        let mut value = n.to_string();
        for (i, call) in body.iter().enumerate() {
            let mut made = |maker: &Maker, bound: bool| {
                let maker = self.maker_text(maker, out);
                if !(bound && lines) {
                    // `new A().m()` is fine, `true ? a : b.m()` is not.
                    return match maker.contains('?') {
                        true => format!("({maker})"),
                        false => maker,
                    };
                }
                text += &format!("  const o{i} = {maker};\n");
                format!("o{i}")
            };
            let call = match call {
                Call::This(m) => format!("this.m{m}()"),
                Call::Super(m) => format!("super.m{m}()"),
                Call::ThisStatic(s) => format!("this.s{s}()"),
                Call::ThisField(f, m) => format!("this.f{f}.m{m}()"),
                Call::Made(maker, bound, m) => format!("{}.m{m}()", made(maker, *bound)),
                Call::MadeField(maker, bound, f, m) => {
                    format!("{}.f{f}.m{m}()", made(maker, *bound))
                }
                Call::Text(maker, bound) => format!("String({})", made(maker, *bound)),
                Call::Static(r, s) => format!("{}.s{s}()", self.ref_text(r, out)),
            };
            value += &format!(" + {call}");
        }
        (text, value)
    }

    fn maker_text(&self, maker: &Maker, out: &mut Out) -> String {
        match maker {
            Maker::New(r) => format!("new {}()", self.ref_text(r, out)),
            Maker::Make(r) => format!("{}.make()", self.ref_text(r, out)),
            Maker::Helper(r) => format!("{}()", self.ref_text(r, out)),
            Maker::Ternary(flag, a, b) => format!(
                "{flag} ? new {}() : new {}()",
                self.ref_text(a, out),
                self.ref_text(b, out)
            ),
            Maker::Local(inner) => {
                let inner = self.maker_text(inner, out);
                let name = format!("mk{}", out.locals.len());
                out.locals.push(format!("const {name} = () => {inner};"));
                format!("{name}()")
            }
        }
    }

    /// `r` as an expression, imported if need be.
    fn ref_text(&self, r: &Ref, out: &mut Out) -> String {
        let name = self.name(r.item);
        let Some((form, barrel)) = r.link else {
            return name;
        };
        let file = self.file_of(r.item);
        let exported = match r.item {
            Item::Class(c) if self.classes[c].decl == Some(Decl::Alias) => format!("X{c}"),
            _ => name.clone(),
        };
        let (from, tag) = match barrel {
            true => ("star", "b"),
            false => ("m", "d"),
        };
        let spec = format!("'./{from}{file}'");
        // A name bound in two files widens: `ns.x` looks `x` up among the
        // imports of `ns`'s file too. So each file has its own.
        let tag = format!("{tag}{}", out.id);
        let local = format!("{name}_{tag}");
        let (import, text) = match form {
            Form::Named => (format!("{{ {exported} }}"), exported),
            Form::Renamed => (format!("{{ {exported} as {local} }}"), local),
            Form::Default => (local.clone(), local),
            Form::Namespace => {
                let ns = format!("ns{file}_{tag}");
                (format!("* as {ns}"), format!("{ns}.{exported}"))
            }
        };
        out.imports.insert(format!("import {import} from {spec};"));
        text
    }

    // The oracle.

    /// What runs when `test` does.
    fn trace(&self, test: usize) -> Trace {
        let mut trace = Trace::default();
        self.run(&self.tests[test], None, &mut trace);
        while let Some(frame) = trace.todo.pop() {
            match frame {
                Frame::Method(c, m, this) => {
                    trace.units.insert(Unit::Method(c, m));
                    self.run(&self.classes[c].methods[&m], Some((c, this)), &mut trace);
                }
                Frame::ToString(c, this) => {
                    trace.units.insert(Unit::ToString(c));
                    let body = self.classes[c].to_string.as_ref().unwrap();
                    self.run(body, Some((c, this)), &mut trace);
                }
                Frame::Static(c, s, this) => {
                    trace.units.insert(Unit::Static(c, s));
                    self.run(&self.classes[c].statics[&s], Some((c, this)), &mut trace);
                }
                Frame::Make(c, this) => {
                    trace.units.insert(Unit::Make(c));
                    match self.classes[c].make.as_ref().unwrap() {
                        Some(other) => {
                            trace.note("make another class");
                            self.make(&Maker::New(*other), &mut trace);
                        }
                        None => {
                            trace.note("new this()");
                            trace.push(Frame::Build(this));
                        }
                    }
                }
                Frame::Load(c) => {
                    let class = &self.classes[c];
                    for (body, unit) in [
                        (&class.static_field, Unit::StaticField(c)),
                        (&class.static_block, Unit::StaticBlock(c)),
                    ] {
                        if let Some(body) = body {
                            trace.units.insert(unit);
                            self.run(body, Some((c, c)), &mut trace);
                        }
                    }
                    if let Some(base) = &class.base {
                        trace.name(base);
                        match base.link {
                            Some((Form::Namespace, _)) => trace.note("extends ns.C"),
                            Some(_) => trace.note("cross-file base"),
                            None => trace.note("same-file base"),
                        }
                        trace.push(Frame::Load(base.class()));
                    }
                    trace.note(match class.decl.unwrap() {
                        Decl::Class => "export class",
                        Decl::Alias => "export { C as X }",
                        Decl::Default => "export default class",
                        Decl::Const => "const class",
                    });
                }
                Frame::Build(this) => {
                    trace.push(Frame::Load(this));
                    for c in self.chain(this) {
                        trace.built.insert(c);
                        let class = &self.classes[c];
                        for maker in class.fields.values().flatten().flatten() {
                            self.make(maker, &mut trace);
                        }
                        for (body, unit) in [
                            (&class.field, Unit::Field(c)),
                            (&class.constructor, Unit::Constructor(c)),
                        ] {
                            if let Some(body) = body {
                                trace.units.insert(unit);
                                self.run(body, Some((c, this)), &mut trace);
                            }
                        }
                    }
                }
                Frame::Helper(h) => {
                    trace.units.insert(Unit::Helper(h));
                    self.make(&self.helpers[h].maker, &mut trace);
                }
            }
        }
        trace
    }

    /// The calls of `body`, written in class `.0` with `this` a `.1`.
    fn run(&self, body: &Body, scope: Option<(usize, usize)>, trace: &mut Trace) {
        let method = |class: usize, m: usize, this: usize, trace: &mut Trace| {
            let definer = self.find(class, |c| c.methods.contains_key(&m));
            if let Some(definer) = definer {
                if definer != class {
                    trace.note("inherited");
                }
                trace.push(Frame::Method(definer, m, this));
            }
            definer
        };
        for call in body {
            match call {
                Call::This(m) => {
                    let (own, this) = scope.unwrap();
                    trace.note("this.m()");
                    let definer = method(this, *m, this, trace);
                    if definer.is_some_and(|d| !self.chain(own).any(|c| c == d)) {
                        trace.note("overridden");
                    }
                }
                Call::Super(m) => {
                    let (own, this) = scope.unwrap();
                    trace.note("super.m()");
                    method(self.base(own).unwrap(), *m, this, trace);
                }
                Call::ThisField(f, m) => {
                    let (_, this) = scope.unwrap();
                    if let Some(held) = self.held(this, *f) {
                        trace.note("this.f.m()");
                        method(held, *m, held, trace);
                    }
                }
                Call::Made(maker, bound, m) => {
                    trace.note(if *bound { "o.m()" } else { "maker.m()" });
                    let class = self.make(maker, trace);
                    method(class, *m, class, trace);
                }
                Call::MadeField(maker, _, f, m) => {
                    let class = self.make(maker, trace);
                    if let Some(held) = self.held(class, *f) {
                        trace.note("o.f.m()");
                        method(held, *m, held, trace);
                    }
                }
                Call::Text(maker, _) => {
                    let class = self.make(maker, trace);
                    if let Some(definer) = self.find(class, |c| c.to_string.is_some()) {
                        trace.note("String(o)");
                        trace.push(Frame::ToString(definer, class));
                    }
                }
                Call::Static(r, s) => {
                    trace.note("C.s()");
                    trace.name(r);
                    self.run_static(r.class(), *s, trace);
                }
                Call::ThisStatic(s) => {
                    trace.note("this.s()");
                    self.run_static(scope.unwrap().1, *s, trace);
                }
            }
        }
    }

    fn run_static(&self, class: usize, s: usize, trace: &mut Trace) {
        trace.push(Frame::Load(class));
        if let Some(definer) = self.find(class, |c| c.statics.contains_key(&s)) {
            trace.push(Frame::Static(definer, s, class));
        }
    }

    /// Runs `maker`; the class of its object.
    fn make(&self, maker: &Maker, trace: &mut Trace) -> usize {
        match maker {
            Maker::New(r) => {
                trace.note("new C()");
                trace.name(r);
                trace.push(Frame::Build(r.class()));
            }
            Maker::Make(r) => {
                trace.note("C.make()");
                trace.name(r);
                trace.push(Frame::Load(r.class()));
                let definer = self.maker_of(r.class()).unwrap();
                trace.push(Frame::Make(definer, r.class()));
            }
            Maker::Helper(r) => {
                trace.note("helper()");
                trace.name(r);
                if let Item::Helper(h) = r.item {
                    trace.push(Frame::Helper(h));
                }
            }
            Maker::Ternary(flag, a, b) => {
                trace.note("ternary");
                self.make(&Maker::New(if *flag { *a } else { *b }), trace);
            }
            Maker::Local(inner) => {
                trace.note("test-local helper");
                self.make(inner, trace);
            }
        }
        self.made(maker)
    }

    /// The classes and helpers `test` names, with everything any member of
    /// them names, their bases and their subclasses (`this.m()` may be an
    /// override): all that a selection may follow. A static block runs when
    /// its file is loaded, so what one names counts for all who load it.
    fn may_touch(&self, test: usize) -> BTreeSet<Item> {
        let mut seen = BTreeSet::new();
        let mut todo = Vec::new();
        named(&self.tests[test], &mut todo);
        let mut loaded = BTreeSet::new();
        let mut files: Vec<usize> = todo.iter().map(|&item| self.file_of(item)).collect();
        while let Some(file) = files.pop() {
            if !loaded.insert(file) {
                continue;
            }
            let classes = (0..self.classes.len()).map(Item::Class);
            let helpers = (0..self.helpers.len()).map(Item::Helper);
            for item in classes.chain(helpers) {
                if self.file_of(item) != file {
                    continue;
                }
                let mut names = Vec::new();
                self.named_in(item, &mut names);
                files.extend(names.into_iter().map(|item| self.file_of(item)));
                if let Item::Class(c) = item {
                    let block = self.classes[c].static_block.iter();
                    block.for_each(|body| named(body, &mut todo));
                }
            }
        }
        while let Some(item) = todo.pop() {
            if !seen.insert(item) {
                continue;
            }
            self.named_in(item, &mut todo);
            if let Item::Class(i) = item {
                let subclasses = (0..self.classes.len()).filter(|&d| self.base(d) == Some(i));
                todo.extend(subclasses.map(Item::Class));
            }
        }
        seen
    }

    /// What the text of `item` names.
    fn named_in(&self, item: Item, out: &mut Vec<Item>) {
        let c = match item {
            Item::Helper(h) => return named_by(&self.helpers[h].maker, out),
            Item::Class(c) => &self.classes[c],
        };
        let inits = [&c.constructor, &c.field, &c.static_field, &c.static_block];
        let inits = inits.into_iter().chain([&c.to_string]).flatten();
        for body in c.methods.values().chain(c.statics.values()).chain(inits) {
            named(body, out);
        }
        for maker in c.fields.values().flatten().flatten() {
            named_by(maker, out);
        }
        let own = c.base.iter().chain(c.make.iter().flatten());
        out.extend(own.map(|r| r.item));
    }
}

/// What `body` names.
fn named(body: &Body, out: &mut Vec<Item>) {
    for call in body {
        match call {
            Call::Made(maker, ..) | Call::MadeField(maker, ..) | Call::Text(maker, _) => {
                named_by(maker, out)
            }
            Call::Static(r, _) => out.push(r.item),
            Call::This(_) | Call::Super(_) | Call::ThisStatic(_) | Call::ThisField(..) => {}
        }
    }
}

fn named_by(maker: &Maker, out: &mut Vec<Item>) {
    match maker {
        Maker::New(r) | Maker::Make(r) | Maker::Helper(r) => out.push(r.item),
        Maker::Ternary(_, a, b) => out.extend([a.item, b.item]),
        Maker::Local(inner) => named_by(inner, out),
    }
}

/// One file being rendered.
#[derive(Default)]
struct Out {
    id: usize,
    imports: BTreeSet<String>,
    locals: Vec<String>,
    body: String,
}

impl Out {
    fn new(id: usize) -> Out {
        Out {
            id,
            ..Out::default()
        }
    }

    fn text(self) -> String {
        let lines = self.imports.into_iter().chain(self.locals);
        let top: String = lines.map(|l| l + "\n").collect();
        format!("{top}\n{}", self.body)
    }
}

/// Code that runs. The last class is that of `this`; the one before a name
/// is where the member is defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Frame {
    Method(usize, usize, usize),
    ToString(usize, usize),
    Static(usize, usize, usize),
    Make(usize, usize),
    /// The class definition itself: static fields and blocks, bases first.
    Load(usize),
    /// Fields and constructors of the class and its bases.
    Build(usize),
    Helper(usize),
}

#[derive(Default)]
struct Trace {
    todo: Vec<Frame>,
    seen: BTreeSet<Frame>,
    units: BTreeSet<Unit>,
    built: BTreeSet<usize>,
    /// The shapes met on the way, for [`Counts`].
    notes: BTreeSet<&'static str>,
}

impl Trace {
    fn push(&mut self, frame: Frame) {
        if self.seen.insert(frame) {
            self.todo.push(frame);
        }
    }

    fn note(&mut self, shape: &'static str) {
        self.notes.insert(shape);
    }

    fn name(&mut self, r: &Ref) {
        self.note(match r.link {
            None => "same file",
            Some((Form::Named, _)) => "import { C }",
            Some((Form::Renamed, _)) => "import { C as D }",
            Some((Form::Default, _)) => "import C",
            Some((Form::Namespace, _)) => "import * as ns",
        });
        if r.link.is_some_and(|(_, barrel)| barrel) {
            self.note("barrel");
        }
    }
}

fn paths(selection: &Selection) -> BTreeSet<&str> {
    selection.tests.iter().map(|t| t.path.as_str()).collect()
}

fn show(tree: &Tree) -> String {
    tree.iter()
        .filter(|(path, _)| !path.starts_with("src/star"))
        .map(|(path, text)| format!("--- {path}\n{text}"))
        .collect()
}

/// The one member an edit of `unit` changes. `None` where the class is one
/// that never splits, or the code has no name of its own.
fn member_change(repo: &Repo, unit: Unit) -> Option<ChangedEntity> {
    let Item::Class(c) = unit.item() else {
        return None;
    };
    let member = unit
        .member()
        .filter(|_| repo.classes[c].decl != Some(Decl::Const))?;
    let name = format!("{}.{member}", repo.name(unit.item()));
    let path = module_path(repo.file_of(unit.item()));
    Some(ChangedEntity::entity(path, name))
}

/// The changes `diff_entities` sees in an edit of `unit`.
fn diff(
    repo: &Repo,
    unit: Unit,
    old: &Tree,
    new: &Tree,
) -> Result<Vec<ChangedEntity>, TestCaseError> {
    let path = module_path(repo.file_of(unit.item()));
    let changes = diff_entities(&path, &old[&path], &new[&path]);
    prop_assert!(!changes.is_empty(), "{unit:?} is no change");
    if let Some(change) = member_change(repo, unit) {
        prop_assert_eq!(&changes, &[change]);
    }
    Ok(changes)
}

#[test]
fn every_test_that_reaches_a_changed_member_is_selected() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&(plan(), any::<Index>()), |(plan, index)| {
            let repo = Repo::new(&plan);
            let units = repo.units();
            let old = repo.render(None);
            // The tree the map sees holds one of the edits. An edit of a
            // literal leaves the graph alone, so the map serves them all.
            let picked = pick(index, &units).unwrap();
            let edited = repo.render(Some(picked));
            let map = Dir::new(&edited).map();
            let tests: Vec<String> = (0..repo.tests.len()).map(|t| repo.test_path(t)).collect();
            let mut all: Vec<TestFile> = tests
                .iter()
                .map(|path| TestFile {
                    path: path.clone(),
                    framework: Framework::Vitest,
                })
                .collect();
            all.sort();
            prop_assert_eq!(map.tests(), all);

            let traces: Vec<Trace> = (0..tests.len()).map(|t| repo.trace(t)).collect();
            let touched: Vec<BTreeSet<Item>> =
                (0..tests.len()).map(|t| repo.may_touch(t)).collect();
            for note in traces.iter().flat_map(|t| &t.notes) {
                counts.hit(*note);
            }
            for &unit in &units {
                // Diffing every member would take most of the run's time.
                let changes = match member_change(&repo, unit) {
                    Some(change) if unit != picked => vec![change],
                    _ => diff(&repo, unit, &old, &repo.render(Some(unit)))?,
                };
                let selection = map.affected(&changes);
                prop_assert!(selection.unmapped.is_empty(), "{selection:?}");
                let got = paths(&selection);
                let whole = changes.iter().any(|c| c.entity.is_none());
                for (t, path) in tests.iter().enumerate() {
                    let selected = got.contains(path.as_str());
                    if traces[t].units.contains(&unit) {
                        let tree = || show(&edited);
                        prop_assert!(selected, "{unit:?}: missed {path}\n{}", tree());
                        counts.hit(unit.kind());
                    } else if whole {
                        counts.hit("whole file changed");
                    } else if !touched[t].contains(&unit.item()) {
                        let tree = || show(&edited);
                        prop_assert!(!selected, "{unit:?}: needless {path}\n{}", tree());
                        counts.hit("unrelated skipped");
                    } else if let (Unit::Method(c, _), false) = (unit, selected) {
                        if traces[t].built.contains(&c) {
                            counts.hit("split paid off");
                        }
                    }
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    // About half of what the default seed gives.
    let floors: [(usize, &[&str]); 8] = [
        (4000, &["unrelated skipped"]),
        (1000, &["changed method"]),
        (
            500,
            &["changed constructor", "changed factory", "split paid off"],
        ),
        // What else changes; how classes are declared, extended, imported.
        (
            150,
            &[
                "changed field",
                "changed static field",
                "changed static method",
            ],
        ),
        (
            100,
            &[
                "changed helper",
                "changed toString",
                "cross-file base",
                "same-file base",
            ],
        ),
        (60, &["changed static block", "extends ns.C", "const class"]),
        (
            150,
            &["export class", "export default class", "export { C as X }"],
        ),
        (
            120,
            &[
                "import { C }",
                "import { C as D }",
                "import C",
                "import * as ns",
                "barrel",
                "same file",
            ],
        ),
    ];
    // How an object is made, and how its method is called.
    let calls: [(usize, &[&str]); 5] = [
        (
            200,
            &[
                "new C()",
                "C.make()",
                "new this()",
                "make another class",
                "ternary",
            ],
        ),
        (200, &["o.m()", "maker.m()", "this.m()"]),
        (140, &["this.f.m()", "inherited", "test-local helper"]),
        (80, &["helper()", "o.f.m()", "C.s()", "String(o)"]),
        (25, &["super.m()", "this.s()", "overridden"]),
    ];
    for (floor, names) in floors.into_iter().chain(calls) {
        counts.at_least(floor, names);
    }
}

#[derive(Debug, Clone)]
enum Damage {
    Truncate,
    Splice(Vec<&'static str>),
    NotUtf8,
}

const SOUP: [&str; 30] = [
    "class",
    "extends",
    "static {",
    "static",
    "super.",
    "super(",
    "this.",
    "#x",
    "get",
    "set",
    "new",
    "constructor",
    "make",
    "m0",
    "f0 =",
    "{",
    "}",
    "(",
    ")",
    "[",
    "]",
    "=>",
    "?",
    ":",
    "@",
    "import",
    "export default",
    "`${",
    "é",
    ";\n",
];

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        Just(Damage::Truncate),
        prop::collection::vec(one_of(&SOUP[..]), 1..12).prop_map(Damage::Splice),
        Just(Damage::NotUtf8),
    ]
}

#[test]
fn broken_class_files_never_panic() {
    let counts = Counts::default();
    let strategy = (plan(), any::<Index>(), any::<Index>(), damage());
    TestRunner::new(config())
        .run(&strategy, |(plan, file, at, damage)| {
            let repo = Repo::new(&plan);
            let tree = repo.render(None);
            let files: Vec<&String> = tree.keys().filter(|p| !p.contains("star")).collect();
            let path = file.get(&files).to_string();
            let old = &tree[&path];
            let cuts: Vec<usize> = (0..=old.len())
                .filter(|&i| old.is_char_boundary(i))
                .collect();
            let (head, tail) = old.split_at(*at.get(&cuts));
            let (kind, new) = match &damage {
                Damage::Truncate => ("truncated", head.as_bytes().to_vec()),
                Damage::Splice(soup) => {
                    let new = [head, &soup.join(" "), tail].concat();
                    ("spliced", new.into_bytes())
                }
                Damage::NotUtf8 => {
                    let new = [head.as_bytes(), b"\xff\xfe", tail.as_bytes()].concat();
                    ("not UTF-8", new)
                }
            };
            let dir = Dir::new(&tree);
            dir.write(&path, &new);
            let new = String::from_utf8_lossy(&new);
            let mut changes = diff_entities(&path, old, &new);
            changes.extend(diff_entities(&path, &new, old));
            let map = dir.map();
            map.affected(&changes);
            for unit in repo.units() {
                map.affected(&Vec::from_iter(member_change(&repo, unit)));
            }
            counts.hit(kind);
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(40, &["truncated", "spliced", "not UTF-8"]);
}

/// The tests a change to `entity` of the file at `path` selects.
fn select(files: &[(&str, &str)], path: &str, entity: &str) -> Vec<String> {
    let tree: Tree = files
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect();
    let map = Dir::new(&tree).map();
    let selection = map.affected(&[ChangedEntity::entity(path, entity)]);
    selection.tests.into_iter().map(|t| t.path).collect()
}

/// The generator gives every class a name of its own; here two files share
/// one, and the file an import names decides.
#[test]
fn same_named_classes_in_two_files() {
    let a = "export class Box { run() { return 1; } idle() { return 2; } }\n";
    let b = "import { Box as Base } from './a';
export class Box extends Base { run() { return super.run(); } }
export class Other { run() { return 3; } }
";
    let cases = [
        // (test body, a.ts Box.run, a.ts Box.idle, b.ts Box.run)
        // An override in a subclass is always kept: see `lineage`.
        ("a.run()", true, false, true),
        ("a.idle()", false, true, false),
        ("b.run()", true, false, true),
        ("b.idle()", false, true, false),
        ("a.run() + b.idle()", true, true, true),
        ("other.run()", false, false, false),
    ];
    for (body, a_run, a_idle, b_run) in cases {
        let mut inline = body.to_string();
        let mut bound = String::from("{ ");
        for (local, class) in [("a", "A"), ("b", "B"), ("other", "Other")] {
            let call = format!("{local}.");
            if body.starts_with(&call) || body.contains(&format!(" {call}")) {
                bound += &format!("const {local} = new {class}(); ");
                inline = inline.replace(&call, &format!("new {class}()."));
            }
        }
        bound += &format!("return {body}; }}");
        for call in [inline, bound] {
            let test = format!(
                "import {{ Box as A }} from './a';
import {{ Box as B, Other }} from './b';
test('x', () => {call});
"
            );
            let files = [("a.ts", a), ("b.ts", b), ("x.test.ts", test.as_str())];
            for (path, entity, reached) in [
                ("a.ts", "Box.run", a_run),
                ("a.ts", "Box.idle", a_idle),
                ("b.ts", "Box.run", b_run),
            ] {
                let got = !select(&files, path, entity).is_empty();
                assert_eq!(got, reached, "{path} {entity}: {call}");
            }
        }
    }
}
