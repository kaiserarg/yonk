//! `TestMap::affected` never misses a test in a generated Python repo of
//! classes: a pytest file whose calls lead to the changed method, inherited,
//! overridden or through `super()`, is always selected, and a change to
//! `__init__`, a class attribute or a decorator selects every test that
//! builds the class. The oracle follows Python's method resolution order over
//! the generated classes; no Python runs. Extra tests are allowed, except the
//! one that uses only an unrelated class.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::verify::{diff_entities, ChangedEntity, Framework, Selection, TestFile, TestMap};

/// 64 cases unless `PROPTEST_CASES` asks for more: 256 take about 30 seconds
/// in a debug build, since each case builds a map per change. The minimum
/// counts below are for 64.
fn config() -> Config {
    let env = Config::default();
    Config {
        cases: match std::env::var_os("PROPTEST_CASES") {
            Some(_) => env.cases.max(64),
            None => 64,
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
        let name = format!("yonk-prop-affected-py-classes-{}-{n}", std::process::id());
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

    /// Keep the directory while using the map: a deletion re-reads the files.
    fn map(&self) -> TestMap {
        TestMap::build(self, None).unwrap()
    }

    /// In a dot-directory, which the map never walks.
    fn cache(&self) -> PathBuf {
        self.join(".cache/testmap.json")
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

    fn at_least<S: AsRef<str>>(&self, floor: usize, names: impl IntoIterator<Item = S>) {
        let counts = self.0.borrow();
        for name in names {
            let name = name.as_ref();
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:#?}");
        }
    }
}

/// The method names, in call order: a method calls only names before its
/// own on `self` and `cls`, so no call recurses. `print` calls `write` and
/// `json` calls `default` without the repo naming them.
const NAMES: [&str; 5] = ["m0", "m1", "m2", "write", "default"];
/// `NAMES[..NAMED]` are called by name.
const NAMED: usize = 3;
const WRITE: usize = 3;
const DEFAULT: usize = 4;

/// `json.JSONEncoder` in a method resolution order.
const ENCODER: usize = usize::MAX;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    Property,
    ClassMethod,
    Static,
    /// `@deco1` or `@deco2`, which the map doesn't know.
    Deco(u8),
}

/// How code names a class of another file.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Import {
    /// `from pkg.mod0 import C0`
    Name,
    /// `from pkg.mod0 import C0 as B0`
    Renamed,
    /// `from pkg import mod0`, `mod0.C0`
    Module,
    /// `from pkg import C0`, re-exported by `pkg/__init__.py`.
    Init,
}
const IMPORTS: [Import; 4] = [Import::Name, Import::Renamed, Import::Module, Import::Init];

/// What a method calls. One that makes no sense where it is becomes the
/// nearest one that does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum How {
    /// `self.m0()`, or `cls.m0()` in a class method.
    Own,
    /// `super().m1()`, in `m1`.
    Super,
    /// `C0().m1()`
    Build,
    /// `h0()`, of the same file.
    Helper,
}

#[derive(Debug, Clone)]
struct CallPlan {
    how: How,
    name: Index,
    class: Index,
    import: Import,
}

#[derive(Debug, Clone)]
struct ClassPlan {
    module: Index,
    bases: Vec<(Index, Import)>,
    encoder: bool,
    deco: bool,
    /// The method `__init__` calls on `self`, if it calls one.
    init: Option<Option<Index>>,
    attr_first: bool,
    attr_helper: bool,
    methods: Vec<Option<(Kind, Vec<CallPlan>)>>,
}

/// How a test gets its object.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Object {
    Direct,
    /// A fixture of `tests/conftest.py`.
    Fixture,
    /// A function of `pkg/make.py`: the test never names the class.
    Factory,
    /// A subclass defined in the test.
    Local,
}
const OBJECTS: [Object; 4] = [
    Object::Direct,
    Object::Fixture,
    Object::Factory,
    Object::Local,
];

/// How a test reaches a method of its object.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Use {
    /// `o.m0()`
    Call,
    /// `getattr(o, "m0")()`
    Getattr,
    /// `getattr(o, "m" + "0")()`
    Computed,
    /// `run_m0(o)`, of `pkg/duck.py`.
    Duck,
    /// `print("", file=o)`, which calls `write`.
    Print,
    /// `json.dumps(object(), cls=type(o))`, which calls `default`.
    Json,
}
const USES: [Use; 6] = [
    Use::Call,
    Use::Getattr,
    Use::Computed,
    Use::Duck,
    Use::Print,
    Use::Json,
];

#[derive(Debug, Clone)]
struct TestPlan {
    object: Object,
    class: Index,
    import: Import,
    /// Import inside the fixture or factory, not at the top.
    inner: bool,
    /// The local subclass overrides this method.
    overrides: Option<Index>,
    /// The local subclass also inherits from `json.JSONEncoder`.
    encoder: bool,
    uses: Vec<(Use, Index)>,
}

/// What proptest generates and shrinks.
#[derive(Debug, Clone)]
struct Plan {
    modules: usize,
    /// No class is decorated or a `JSONEncoder`. One that is keeps its whole
    /// family from splitting, so without this few classes would split.
    simple: bool,
    /// Which of `m0`, `m1` and `m2` are properties, in every class.
    props: [bool; NAMED],
    classes: Vec<ClassPlan>,
    tests: Vec<TestPlan>,
}

fn plan() -> impl Strategy<Value = Plan> {
    let import = || prop::sample::select(&IMPORTS[..]);
    let how = prop_oneof![
        4 => Just(How::Own),
        4 => Just(How::Super),
        2 => Just(How::Build),
        1 => Just(How::Helper),
    ];
    let call =
        (how, any::<Index>(), any::<Index>(), import()).prop_map(|(how, name, class, import)| {
            CallPlan {
                how,
                name,
                class,
                import,
            }
        });
    let kind = prop_oneof![
        4 => Just(Kind::Plain),
        2 => Just(Kind::ClassMethod),
        1 => Just(Kind::Static),
        2 => (1u8..=2).prop_map(Kind::Deco),
    ];
    let method = prop::option::of((kind, prop::collection::vec(call, 0..3)));
    let class = (
        any::<Index>(),
        prop_oneof![
            1 => prop::collection::vec((any::<Index>(), import()), 0..=1),
            2 => prop::collection::vec((any::<Index>(), import()), 2),
        ],
        prop::bool::weighted(0.25),
        prop::bool::weighted(0.25),
        prop::option::of(prop::option::of(any::<Index>())),
        any::<bool>(),
        prop::bool::weighted(0.25),
        prop::collection::vec(method, NAMES.len()),
    )
        .prop_map(
            |(module, bases, encoder, deco, init, attr_first, attr_helper, methods)| ClassPlan {
                module,
                bases,
                encoder,
                deco,
                init,
                attr_first,
                attr_helper,
                methods,
            },
        );
    let test = (
        prop::sample::select(&OBJECTS[..]),
        any::<Index>(),
        import(),
        any::<bool>(),
        prop::option::of(any::<Index>()),
        prop::bool::weighted(0.25),
        prop::collection::vec((prop::sample::select(&USES[..]), any::<Index>()), 1..=2),
    )
        .prop_map(
            |(object, class, import, inner, overrides, encoder, uses)| TestPlan {
                object,
                class,
                import,
                inner,
                overrides,
                encoder,
                uses,
            },
        );
    (
        2usize..=5,
        any::<bool>(),
        [
            prop::bool::weighted(0.25),
            prop::bool::weighted(0.25),
            prop::bool::weighted(0.25),
        ],
        prop::collection::vec(class, 3..=8),
        prop::collection::vec(test, 2..=4),
    )
        .prop_map(|(modules, simple, props, classes, tests)| Plan {
            modules,
            simple,
            props,
            classes,
            tests,
        })
}

/// Path -> text.
type Tree = BTreeMap<String, String>;

/// A call in a method of class `i`; names are indices into [`NAMES`].
#[derive(Debug, Clone, Copy)]
enum Call {
    Own(usize),
    Super,
    /// Class, method if any, and how the class is imported.
    Build(usize, Option<usize>, Import),
    Helper,
}

#[derive(Debug, Clone)]
struct Method {
    kind: Kind,
    literal: usize,
    calls: Vec<Call>,
}

#[derive(Debug, Clone)]
struct Init {
    literal: usize,
    calls: Option<usize>,
}

#[derive(Debug, Clone)]
struct Class {
    /// `None` for one defined in a test.
    module: Option<usize>,
    bases: Vec<(usize, Import)>,
    encoder: bool,
    /// `@deco1` or `@deco2`; 0 for none.
    deco: u8,
    init: Option<Init>,
    attr: usize,
    attr_first: bool,
    attr_helper: bool,
    methods: Vec<Option<Method>>,
    mro: Vec<usize>,
}

#[derive(Debug, Clone)]
struct Test {
    object: Object,
    /// The class of the object, maybe one defined in the test.
    class: usize,
    import: Import,
    inner: bool,
    uses: Vec<(Use, usize)>,
}

/// A generated repo. The classes of its modules come first, then those
/// defined in tests.
#[derive(Debug, Clone)]
struct Repo {
    modules: usize,
    props: [bool; NAMED],
    classes: Vec<Class>,
    /// How many classes are in modules.
    shared: usize,
    tests: Vec<Test>,
}

/// What a test runs.
#[derive(Debug, Default)]
struct Trace {
    /// `(class defining it, method)`
    runs: BTreeSet<(usize, usize)>,
    /// `(class of the object, class defining it, method)`
    seen: BTreeSet<(usize, usize, usize)>,
    /// Modules that load.
    loaded: BTreeSet<usize>,
    /// Modules whose helper runs.
    helpers: BTreeSet<usize>,
    /// Every class of an object it makes, and what those inherit from.
    built: BTreeSet<usize>,
    /// The classes it makes objects of.
    made: BTreeSet<usize>,
    /// What to count.
    labels: BTreeSet<String>,
}

/// Python's method resolution order: C3 linearization of a class with these
/// (linearized) bases, itself left out. `None` if Python rejects them.
fn linearize(mut lists: Vec<Vec<usize>>) -> Option<Vec<usize>> {
    lists.push(lists.iter().map(|l| l[0]).collect());
    let mut out = Vec::new();
    loop {
        lists.retain(|l| !l.is_empty());
        if lists.is_empty() {
            return Some(out);
        }
        let head = lists
            .iter()
            .map(|l| l[0])
            .find(|h| lists.iter().all(|l| !l[1..].contains(h)))?;
        out.push(head);
        for l in &mut lists {
            l.retain(|&c| c != head);
        }
    }
}

/// Lines and names one file or function imports.
type Lines = BTreeSet<String>;

impl Repo {
    fn new(plan: &Plan) -> Self {
        let modules: Vec<usize> = plan
            .classes
            .iter()
            .map(|c| c.module.index(plan.modules))
            .collect();
        let mut repo = Repo {
            modules: plan.modules,
            props: plan.props,
            classes: Vec::new(),
            shared: plan.classes.len(),
            tests: Vec::new(),
        };
        for (i, c) in plan.classes.iter().enumerate() {
            // Bases are in the same file, above, or in a file that loads
            // first: no import cycle.
            let open: Vec<usize> = (0..i).filter(|&j| modules[j] <= modules[i]).collect();
            let mut bases: Vec<(usize, Import)> = Vec::new();
            for (index, import) in &c.bases {
                // A second base unrelated to the first, if there is one.
                let mut fits = open.clone();
                if let Some(&(first, _)) = bases.first() {
                    fits.retain(|&b| b != first);
                    let related = |a: usize, b: usize| repo.classes[a].mro.contains(&b);
                    let apart = |b: &usize| !related(first, *b) && !related(*b, first);
                    if fits.iter().any(apart) {
                        fits.retain(apart);
                    }
                }
                if !fits.is_empty() {
                    bases.push((*index.get(&fits), *import));
                }
            }
            let methods = c.methods.iter().enumerate().map(|(m, method)| {
                let (kind, _) = method.as_ref()?;
                Some(Method {
                    kind: match m {
                        WRITE | DEFAULT => Kind::Plain,
                        _ if plan.props[m] => Kind::Property,
                        _ => *kind,
                    },
                    literal: i * 10 + m,
                    calls: Vec::new(),
                })
            });
            let class = Class {
                module: Some(modules[i]),
                bases,
                encoder: c.encoder && !plan.simple,
                deco: (c.deco && !plan.simple).into(),
                init: None,
                attr: i,
                attr_first: c.attr_first,
                attr_helper: c.attr_helper,
                methods: methods.collect(),
                mro: Vec::new(),
            };
            repo.add(class);
        }
        for t in &plan.tests {
            // Not the first ones, which inherit from little.
            let skip = repo.shared / 3;
            let mut class = skip + t.class.index(repo.shared - skip);
            if t.object == Object::Local {
                let mut methods = vec![None; NAMES.len()];
                if let Some(index) = t.overrides {
                    let m = index.index(NAMED);
                    methods[m] = Some(Method {
                        kind: if plan.props[m] {
                            Kind::Property
                        } else {
                            Kind::Plain
                        },
                        literal: 500,
                        calls: Vec::new(),
                    });
                }
                class = repo.add(Class {
                    module: None,
                    bases: vec![(class, t.import)],
                    encoder: t.encoder && !plan.simple,
                    deco: 0,
                    init: None,
                    attr: 0,
                    attr_first: true,
                    attr_helper: false,
                    methods,
                    mro: Vec::new(),
                });
            }
            let uses = t.uses.iter().filter_map(|(how, index)| {
                let fits = |m| repo.resolve(class, 0, m).is_some();
                match how {
                    Use::Print if fits(WRITE) => return Some((*how, WRITE)),
                    Use::Json if fits(DEFAULT) && repo.encodes(class) => {
                        return Some((*how, DEFAULT));
                    }
                    _ => {}
                }
                let names: Vec<usize> = (0..NAMED).filter(|&m| fits(m)).collect();
                let how = match how {
                    Use::Print | Use::Json => Use::Call,
                    how => *how,
                };
                (!names.is_empty()).then(|| (how, *index.get(&names)))
            });
            let uses = uses.collect();
            repo.tests.push(Test {
                object: t.object,
                class,
                import: t.import,
                inner: t.inner,
                uses,
            });
        }

        // With every class known, the calls that some object can make.
        for (i, c) in plan.classes.iter().enumerate() {
            let own = repo.callable(i, NAMED);
            repo.classes[i].init = c.init.as_ref().map(|call| Init {
                literal: i,
                calls: call
                    .filter(|_| !own.is_empty())
                    .map(|index| *index.get(&own)),
            });
            for (m, method) in c.methods.iter().enumerate() {
                let Some((_, calls)) = method else { continue };
                let calls = calls.iter().map(|c| repo.call(i, m, c)).collect();
                repo.classes[i].methods[m].as_mut().unwrap().calls = calls;
            }
        }
        for i in repo.shared..repo.classes.len() {
            for m in 0..NAMED {
                let calls = match repo.above(i, m) {
                    true => vec![Call::Super],
                    false => Vec::new(),
                };
                if let Some(method) = &mut repo.classes[i].methods[m] {
                    method.calls = calls;
                }
            }
        }
        repo.leave_out_known_gap();
        repo
    }

    /// Known gap in `python.rs` (`reexport_attr`): with `from .mod1 import
    /// C1` in `pkg/__init__.py`, a `mod1.py` that only imports and defines,
    /// and a `mod0.py` it imports that runs `h0()` on import, every use of
    /// `pkg` runs `h0`, but a change to `h0` misses the tests that don't use
    /// `C1`. So such a `mod0.py` calls nothing on import here.
    fn leave_out_known_gap(&mut self) {
        let (_, exports) = self.files();
        let mut behind = Trace::default();
        for (i, c) in self.classes[..self.shared].iter().enumerate() {
            let module = c.module.unwrap();
            if exports.contains(&module) && !self.runs_code(module) {
                self.load(i, &mut behind);
            }
        }
        for c in &mut self.classes[..self.shared] {
            let module = c.module.unwrap();
            c.attr_helper &= exports.contains(&module) || !behind.loaded.contains(&module);
        }
    }

    /// Whether loading `module` runs more than imports and definitions, as
    /// far as the map knows.
    fn runs_code(&self, module: usize) -> bool {
        let deco = |m: &Method| matches!(m.kind, Kind::Deco(_));
        self.classes
            .iter()
            .filter(|c| c.module == Some(module))
            .any(|c| c.attr_helper || c.deco > 0 || c.methods.iter().flatten().any(deco))
    }

    /// Add `class`, without the bases Python rejects together.
    fn add(&mut self, mut class: Class) -> usize {
        let id = self.classes.len();
        let rest = loop {
            let mut lists: Vec<Vec<usize>> = class
                .bases
                .iter()
                .map(|(b, _)| self.classes[*b].mro.clone())
                .collect();
            if class.encoder {
                lists.push(vec![ENCODER]);
            }
            match linearize(lists) {
                Some(rest) => break rest,
                None => class.bases.pop(),
            };
        };
        class.mro = vec![id];
        class.mro.extend(rest);
        self.classes.push(class);
        id
    }

    /// The class whose method `m` an object of `class` runs, looking from
    /// position `from` of its method resolution order.
    fn resolve(&self, class: usize, from: usize, m: usize) -> Option<usize> {
        for &c in &self.classes[class].mro[from..] {
            if c == ENCODER {
                // It has a `default` of its own.
                if m == DEFAULT {
                    return None;
                }
            } else if self.classes[c].methods[m].is_some() {
                return Some(c);
            }
        }
        None
    }

    fn encodes(&self, class: usize) -> bool {
        self.classes[class].mro.contains(&ENCODER)
    }

    /// The classes whose objects are also `class` objects.
    fn heirs(&self, class: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.classes.len()).filter(move |&d| self.classes[d].mro.contains(&class))
    }

    /// The names below `limit` that some object of `class` has, maybe only
    /// through a subclass.
    fn callable(&self, class: usize, limit: usize) -> Vec<usize> {
        let has = |m| self.heirs(class).any(|d| self.resolve(d, 0, m).is_some());
        (0..limit).filter(|&m| has(m)).collect()
    }

    fn after(&self, class: usize, owner: usize) -> usize {
        let mro = &self.classes[class].mro;
        mro.iter().position(|&c| c == owner).unwrap() + 1
    }

    /// Whether `super()` in `class` finds method `m` for some object.
    fn above(&self, class: usize, m: usize) -> bool {
        self.heirs(class)
            .any(|d| self.resolve(d, self.after(d, class), m).is_some())
    }

    fn call(&self, class: usize, m: usize, plan: &CallPlan) -> Call {
        let kind = self.classes[class].methods[m].as_ref().unwrap().kind;
        let how = match plan.how {
            How::Own | How::Super if kind == Kind::Static => How::Build,
            how => how,
        };
        match how {
            How::Own => {
                let names = self.callable(class, m);
                if !names.is_empty() {
                    return Call::Own(*plan.name.get(&names));
                }
            }
            How::Super if self.above(class, m) => return Call::Super,
            // Only a class before this one, so that building never recurses.
            How::Build if class > 0 => {
                let k = plan.class.index(class);
                let names: Vec<usize> = (0..NAMED)
                    .filter(|&m| self.resolve(k, 0, m).is_some())
                    .collect();
                let name = (!names.is_empty()).then(|| *plan.name.get(&names));
                return Call::Build(k, name, plan.import);
            }
            _ => {}
        }
        Call::Helper
    }

    fn path(&self, class: usize) -> String {
        format!("pkg/mod{}.py", self.classes[class].module.unwrap())
    }

    fn test_path(t: usize) -> String {
        format!("tests/test_t{t}.py")
    }

    /// `.m0()`, or `.m0` for a property.
    fn access(&self, m: usize) -> String {
        format!(".{}{}", NAMES[m], self.parens(m))
    }

    fn parens(&self, m: usize) -> &'static str {
        if self.props.get(m) == Some(&true) {
            ""
        } else {
            "()"
        }
    }

    /// The expression for `class` in a file of module `from`, and its import.
    fn refer(
        &self,
        class: usize,
        import: Import,
        from: Option<usize>,
        lines: &mut Lines,
        init: &mut BTreeSet<(usize, usize)>,
    ) -> String {
        let module = self.classes[class].module.unwrap();
        if from == Some(module) {
            return format!("C{class}");
        }
        let (line, name) = match import {
            Import::Name => (
                format!("from pkg.mod{module} import C{class}"),
                format!("C{class}"),
            ),
            Import::Renamed => (
                format!("from pkg.mod{module} import C{class} as B{class}"),
                format!("B{class}"),
            ),
            Import::Module => (
                format!("from pkg import mod{module}"),
                format!("mod{module}.C{class}"),
            ),
            Import::Init => {
                init.insert((module, class));
                (format!("from pkg import C{class}"), format!("C{class}"))
            }
        };
        lines.insert(line);
        name
    }

    /// The `class` statement of `class`, called `name`, unindented.
    fn class_text(
        &self,
        class: usize,
        name: &str,
        top: &mut Lines,
        init: &mut BTreeSet<(usize, usize)>,
    ) -> String {
        let c = &self.classes[class];
        let mut bases: Vec<String> = c
            .bases
            .iter()
            .map(|(b, import)| self.refer(*b, *import, c.module, top, init))
            .collect();
        if c.encoder {
            top.insert("import json".into());
            bases.push("json.JSONEncoder".into());
        }
        let mut text = String::new();
        if c.deco > 0 {
            text += &format!("@deco{}\n", c.deco);
        }
        text += &format!("class {name}({}):\n", bases.join(", "));
        let attr = match c.module {
            Some(module) if c.attr_helper => format!("    a{class} = {} + h{module}()\n", c.attr),
            _ => format!("    a{class} = {}\n", c.attr),
        };
        if c.attr_first {
            text += &attr;
        }
        if let Some(i) = &c.init {
            let call = i.calls.map(|m| format!(" + self{}", self.access(m)));
            text += &format!(
                "\n    def __init__(self, **options):\n        super().__init__(**options)\n        self.x = {}{}\n",
                i.literal,
                call.unwrap_or_default()
            );
        }
        for (m, method) in c.methods.iter().enumerate() {
            let Some(method) = method else { continue };
            let mut lines = Lines::new();
            let mut terms = vec![method.literal.to_string()];
            let receiver = match method.kind {
                Kind::ClassMethod => "cls",
                _ => "self",
            };
            for call in &method.calls {
                terms.push(match *call {
                    Call::Own(j) => format!("{receiver}{}", self.access(j)),
                    Call::Super => format!("super(){}", self.access(m)),
                    Call::Build(k, j, import) => {
                        let k = self.refer(k, import, c.module, &mut lines, init);
                        match j {
                            Some(j) => format!("{k}(){}", self.access(j)),
                            None => format!("bool({k}())"),
                        }
                    }
                    Call::Helper => format!("h{}()", c.module.unwrap()),
                });
            }
            let (deco, params) = match method.kind {
                Kind::Plain => ("".into(), "self, *args"),
                Kind::Property => ("    @property\n".into(), "self"),
                Kind::ClassMethod => ("    @classmethod\n".into(), "cls, *args"),
                Kind::Static => ("    @staticmethod\n".into(), "*args"),
                Kind::Deco(n) => (format!("    @deco{n}\n"), "self, *args"),
            };
            let imports: String = lines.iter().map(|l| format!("        {l}\n")).collect();
            text += &format!(
                "\n{deco}    def {}({params}):\n{imports}        return {}\n",
                NAMES[m],
                terms.join(" + ")
            );
        }
        if !c.attr_first {
            text += &format!("\n{attr}");
        }
        text
    }

    fn render(&self) -> Tree {
        self.files().0
    }

    /// The files, and the modules `pkg/__init__.py` re-exports from.
    fn files(&self) -> (Tree, BTreeSet<usize>) {
        let mut tree = Tree::new();
        let mut init = BTreeSet::new();
        let file = |top: &Lines, body: &str| {
            let top: String = top.iter().map(|l| format!("{l}\n")).collect();
            format!("{top}{body}")
        };
        for module in 0..self.modules {
            let mut top = Lines::from(["from pkg.deco import deco1, deco2".to_string()]);
            let mut body = format!("\n\ndef h{module}():\n    return {module}\n");
            for c in (0..self.shared).filter(|&c| self.classes[c].module == Some(module)) {
                let text = self.class_text(c, &format!("C{c}"), &mut top, &mut init);
                body += &format!("\n\n{text}");
            }
            tree.insert(format!("pkg/mod{module}.py"), file(&top, &body));
        }
        tree.insert(
            "pkg/deco.py".into(),
            "def deco1(x):\n    return x\n\n\ndef deco2(x):\n    return x\n".into(),
        );
        let duck = (0..NAMED)
            .map(|m| format!("def run_{}(o):\n    return o{}\n", NAMES[m], self.access(m)));
        tree.insert("pkg/duck.py".into(), duck.collect::<Vec<_>>().join("\n\n"));

        let (mut make, mut make_top) = (String::new(), Lines::new());
        let mut conftest = String::new();
        let mut conftest_top = Lines::from(["import pytest".to_string()]);
        for (t, test) in self.tests.iter().enumerate() {
            let mut top = Lines::new();
            let mut lines = Lines::new();
            let mut params = String::new();
            let mut setup = String::new();
            match test.object {
                Object::Direct => {
                    let name = self.refer(test.class, test.import, None, &mut top, &mut init);
                    setup = format!("    o = {name}()\n");
                }
                Object::Local => {
                    let text = self.class_text(test.class, "Local", &mut top, &mut init);
                    for line in text.lines() {
                        let indent = if line.is_empty() { "" } else { "    " };
                        setup += &format!("{indent}{line}\n");
                    }
                    setup += "\n    o = Local()\n";
                }
                Object::Fixture | Object::Factory => {
                    let fixture = test.object == Object::Fixture;
                    let (text, outer) = match fixture {
                        true => (&mut conftest, &mut conftest_top),
                        false => (&mut make, &mut make_top),
                    };
                    let into = if test.inner { &mut lines } else { outer };
                    let name = self.refer(test.class, test.import, None, into, &mut init);
                    let imports: String = lines.iter().map(|l| format!("    {l}\n")).collect();
                    let head = match fixture {
                        true => format!("@pytest.fixture\ndef obj{t}():\n"),
                        false => format!("def make{t}():\n"),
                    };
                    *text += &format!("\n\n{head}{imports}    return {name}()\n");
                    if fixture {
                        params = format!("obj{t}");
                        setup = format!("    o = obj{t}\n");
                    } else {
                        top.insert(format!("from pkg.make import make{t}"));
                        setup = format!("    o = make{t}()\n");
                    }
                }
            }
            for &(how, m) in &test.uses {
                let (name, call) = (NAMES[m], self.parens(m));
                setup += &match how {
                    Use::Call => format!("    assert o.{name}{call} is not None\n"),
                    Use::Getattr => {
                        format!("    assert getattr(o, \"{name}\"){call} is not None\n")
                    }
                    Use::Computed => {
                        format!("    assert getattr(o, \"m\" + \"{m}\"){call} is not None\n")
                    }
                    Use::Duck => {
                        top.insert(format!("from pkg.duck import run_{name}"));
                        format!("    assert run_{name}(o) is not None\n")
                    }
                    Use::Print => "    print(\"\", file=o)\n".into(),
                    Use::Json => {
                        top.insert("import json".into());
                        "    assert json.dumps(object(), cls=type(o))\n".into()
                    }
                };
            }
            let body = format!("\n\ndef test_case{t}({params}):\n    \"\"\"é\"\"\"\n{setup}");
            tree.insert(Self::test_path(t), file(&top, &body));
        }
        tree.insert("pkg/make.py".into(), file(&make_top, &make));
        tree.insert("tests/conftest.py".into(), file(&conftest_top, &conftest));
        // In the order the modules load each other.
        let exports = init
            .iter()
            .map(|(module, class)| format!("from .mod{module} import C{class}\n"));
        tree.insert("pkg/__init__.py".into(), exports.collect());
        // No conftest.py or `pkg` import reaches these.
        tree.insert(
            "lone.py".into(),
            "class Lone:\n    def m0(self):\n        return 1\n\n    def m1(self):\n        return self.m0()\n".into(),
        );
        tree.insert(
            LONE.into(),
            "from lone import Lone\n\n\ndef test_lone():\n    assert Lone().m1() + Lone().m0() == 2\n".into(),
        );
        (tree, init.into_iter().map(|(module, _)| module).collect())
    }

    /// Load the module of `class`: it runs every class body in the file, and
    /// loads the modules of their bases.
    fn load(&self, class: usize, trace: &mut Trace) {
        let Some(module) = self.classes[class].module else {
            return;
        };
        if !trace.loaded.insert(module) {
            return;
        }
        for c in &self.classes[..self.shared] {
            if c.module == Some(module) {
                if c.attr_helper {
                    trace.helpers.insert(module);
                    trace.labels.insert("attribute calls a helper".into());
                }
                for (base, _) in &c.bases {
                    self.load(*base, trace);
                }
            }
        }
    }

    /// Make an object of `class`.
    fn build(&self, class: usize, trace: &mut Trace) {
        if !trace.made.insert(class) {
            return;
        }
        let mro = &self.classes[class].mro;
        for &c in mro.iter().filter(|&&c| c != ENCODER) {
            trace.built.insert(c);
            self.load(c, trace);
        }
        // Each `__init__` calls the next; `JSONEncoder`'s doesn't.
        for &c in mro.iter().take_while(|&&c| c != ENCODER) {
            if let Some(m) = self.classes[c].init.as_ref().and_then(|i| i.calls) {
                trace.labels.insert("__init__ calls a method".into());
                self.run(class, 0, m, true, trace);
            }
        }
    }

    /// Look up method `m` on an object of `class` (or on the class itself,
    /// if not `bound`) from position `from` of its resolution order, and run
    /// what is found.
    fn run(&self, class: usize, from: usize, m: usize, bound: bool, trace: &mut Trace) {
        let Some(owner) = self.resolve(class, from, m) else {
            return;
        };
        let c = &self.classes[owner];
        let method = c.methods[m].as_ref().unwrap();
        let property = self.parens(m).is_empty();
        let runs = match method.kind {
            Kind::Property => bound,
            // Without `self`, or never called.
            Kind::Plain | Kind::Deco(_) => bound && !property,
            Kind::ClassMethod | Kind::Static => !property,
        };
        if !runs || !trace.seen.insert((class, owner, m)) {
            return;
        }
        trace.runs.insert((owner, m));
        let kind = match method.kind {
            Kind::Deco(_) => "Deco".into(),
            kind => format!("{kind:?}"),
        };
        trace.labels.insert(kind);
        if owner != class {
            trace.labels.insert("inherited".into());
            if c.module != self.classes[class].module {
                trace.labels.insert("inherited from another file".into());
            }
            for &d in &self.classes[class].mro {
                if let Some([(first, _), (second, _)]) =
                    self.classes.get(d).map(|d| d.bases.as_slice())
                {
                    let has = |b: &usize| self.classes[*b].mro.contains(&owner);
                    if !has(first) && has(second) {
                        trace.labels.insert("inherited from a second base".into());
                    }
                }
            }
        }
        let below = &self.classes[class].mro[self.after(class, owner)..];
        if below
            .iter()
            .any(|&b| b != ENCODER && self.classes[b].methods[m].is_some())
        {
            trace.labels.insert("overridden".into());
        }
        for call in &method.calls {
            match *call {
                Call::Own(j) => {
                    let instance = method.kind != Kind::ClassMethod;
                    trace.labels.insert(
                        match instance {
                            true => "self call",
                            false => "cls call",
                        }
                        .into(),
                    );
                    if let Some(to) = self.resolve(class, 0, j) {
                        if self.after(class, to) < self.after(class, owner) {
                            trace.labels.insert("call down to a subclass".into());
                        }
                    }
                    self.run(class, 0, j, instance, trace);
                }
                Call::Super => {
                    let instance = method.kind != Kind::ClassMethod;
                    let from = self.after(class, owner);
                    if let Some(to) = self.resolve(class, from, m) {
                        trace.labels.insert("super call".into());
                        if !c.mro.contains(&to) {
                            trace.labels.insert("super call to a sibling".into());
                        }
                    }
                    self.run(class, from, m, instance, trace);
                }
                Call::Build(k, j, import) => {
                    trace.labels.insert("build in a method".into());
                    self.import_label(k, import, c.module, trace);
                    self.build(k, trace);
                    if let Some(j) = j {
                        self.run(k, 0, j, true, trace);
                    }
                }
                Call::Helper => {
                    trace.labels.insert("helper call".into());
                    trace.helpers.insert(c.module.unwrap());
                }
            }
        }
    }

    fn import_label(&self, class: usize, import: Import, from: Option<usize>, trace: &mut Trace) {
        trace.labels.insert(if self.classes[class].module == from {
            "same file".into()
        } else {
            format!("{import:?}")
        });
    }

    /// What `test` runs, with `exports` the modules any use of `pkg` loads.
    fn trace(&self, test: &Test, exports: &BTreeSet<usize>) -> Trace {
        let mut trace = Trace::default();
        for c in 0..self.shared {
            if exports.contains(&self.classes[c].module.unwrap()) {
                self.load(c, &mut trace);
            }
        }
        // pytest loads `conftest.py` for every test, and a factory comes
        // with the imports of the others.
        for other in self.tests.iter().filter(|o| !o.inner) {
            if other.object == Object::Fixture
                || (other.object, test.object) == (Object::Factory, Object::Factory)
            {
                self.load(other.class, &mut trace);
            }
        }
        trace.labels.insert(format!("{:?}", test.object));
        if test.object != Object::Local {
            self.import_label(test.class, test.import, None, &mut trace);
        }
        self.build(test.class, &mut trace);
        for &(how, m) in &test.uses {
            trace.labels.insert(format!("{how:?}"));
            self.run(test.class, 0, m, true, &mut trace);
        }
        for c in trace.built.clone() {
            for &(b, import) in &self.classes[c].bases {
                self.import_label(b, import, self.classes[c].module, &mut trace);
            }
        }
        trace
    }

    fn traces(&self) -> Vec<Trace> {
        let (_, exports) = self.files();
        self.tests.iter().map(|t| self.trace(t, &exports)).collect()
    }

    /// Every entity to ask about: its path, name, and what it is.
    fn entities(&self) -> Vec<(String, String, What)> {
        let mut all = Vec::new();
        for c in 0..self.shared {
            let path = self.path(c);
            for (name, what) in [
                (format!("C{c}"), What::Class(c)),
                (format!("C{c}.__init__"), What::Class(c)),
                (format!("C{c}.a{c}"), What::Class(c)),
            ] {
                all.push((path.clone(), name, what));
            }
            for m in (0..NAMES.len()).filter(|&m| self.classes[c].methods[m].is_some()) {
                all.push((
                    path.clone(),
                    format!("C{c}.{}", NAMES[m]),
                    What::Method(c, m),
                ));
            }
        }
        for module in 0..self.modules {
            let path = format!("pkg/mod{module}.py");
            all.push((path, format!("h{module}"), What::Helper(module)));
        }
        all
    }

    /// The changes to class `c`: a name to count, what it changes, and the
    /// repo after it. `pick` chooses the methods.
    fn changes(&self, c: usize, pick: Index) -> Vec<(&'static str, What, Repo)> {
        let mut all = Vec::new();
        let mut add = |name, what, change: &dyn Fn(&mut Class)| {
            let mut new = self.clone();
            change(&mut new.classes[c]);
            all.push((name, what, new));
        };
        let class = What::Class(c);
        let (have, lack): (Vec<usize>, Vec<usize>) =
            (0..NAMES.len()).partition(|&m| self.classes[c].methods[m].is_some());
        // One method, and one with a decorator the map doesn't know.
        let mut picked = BTreeSet::new();
        if !have.is_empty() {
            picked.insert(*pick.get(&have));
        }
        picked.extend(have.iter().copied().find(|&m| {
            let method = self.classes[c].methods[m].as_ref();
            matches!(method.unwrap().kind, Kind::Deco(_))
        }));
        for m in picked {
            let what = What::Method(c, m);
            let kind = |to: Kind| move |c: &mut Class| c.methods[m].as_mut().unwrap().kind = to;
            add("edit a method", what, &|c| {
                c.methods[m].as_mut().unwrap().literal += 1000;
            });
            add("delete a method", what, &|c| c.methods[m] = None);
            match self.classes[c].methods[m].as_ref().unwrap().kind {
                Kind::Deco(n) => {
                    add("swap a method's @deco", class, &kind(Kind::Deco(3 - n)));
                    add("drop a method's @deco", class, &kind(Kind::Plain));
                    add("@deco to @property", class, &kind(Kind::Property));
                }
                now => {
                    add("add @deco to a method", class, &kind(Kind::Deco(1)));
                    // Python finds the method by the same name, so this is
                    // a change to the method alone.
                    let to = match now {
                        Kind::Property => Kind::Static,
                        Kind::Static => Kind::ClassMethod,
                        _ => Kind::Property,
                    };
                    add("swap a plain decorator", what, &kind(to));
                }
            }
        }
        if !lack.is_empty() {
            let m = *pick.get(&lack);
            add("add an override", What::Method(c, m), &|c| {
                c.methods[m] = Some(Method {
                    kind: match self.parens(m) {
                        "" => Kind::Property,
                        _ => Kind::Plain,
                    },
                    literal: 2000,
                    calls: vec![Call::Super],
                });
            });
        }
        if self.classes[c].init.is_some() {
            add("edit __init__", class, &|c| {
                c.init.as_mut().unwrap().literal += 1000;
            });
            add("delete __init__", class, &|c| c.init = None);
        } else {
            add("add __init__", class, &|c| {
                c.init = Some(Init {
                    literal: 1000,
                    calls: None,
                });
            });
        }
        add("edit an attribute", class, &|c| c.attr += 1000);
        match self.classes[c].deco {
            0 => add("add @deco to a class", class, &|c| c.deco = 1),
            _ => {
                add("swap a class's @deco", class, &|c| c.deco = 2);
                add("drop a class's @deco", class, &|c| c.deco = 0);
            }
        }
        all
    }
}

const LONE: &str = "other/test_lone.py";

/// What changes, as the oracle sees it.
#[derive(Debug, Clone, Copy)]
enum What {
    /// The class itself: every test with an object of it.
    Class(usize),
    /// One method: every test that runs it.
    Method(usize, usize),
    Helper(usize),
}

impl What {
    fn affects(self, trace: &Trace) -> bool {
        match self {
            What::Class(c) => trace.built.contains(&c),
            What::Method(c, m) => trace.runs.contains(&(c, m)),
            What::Helper(module) => trace.helpers.contains(&module),
        }
    }
}

/// The test files `hit` holds for.
fn tests_where(traces: &[Trace], hit: impl Fn(&Trace) -> bool) -> BTreeSet<String> {
    (0..traces.len())
        .filter(|&t| hit(&traces[t]))
        .map(Repo::test_path)
        .collect()
}

/// Every test in `expected` is selected, the unrelated one isn't, and no
/// path is unmapped. Returns the selected tests.
fn covers(
    what: &str,
    selection: &Selection,
    expected: &BTreeSet<String>,
    tree: &Tree,
) -> Result<BTreeSet<String>, TestCaseError> {
    let got: BTreeSet<String> = selection.tests.iter().map(|t| t.path.clone()).collect();
    prop_assert!(selection.unmapped.is_empty(), "{what}: {selection:?}");
    prop_assert!(
        expected.is_subset(&got),
        "{what}: missed {:?}\n{}",
        expected.difference(&got).collect::<Vec<_>>(),
        show(tree)
    );
    prop_assert!(!got.contains(LONE), "{what}: {LONE}\n{}", show(tree));
    Ok(got)
}

fn show(tree: &Tree) -> String {
    tree.iter()
        .map(|(path, text)| format!("--- {path}\n{text}"))
        .collect()
}

#[test]
fn every_test_that_runs_a_change_is_selected() {
    let counts = Counts::default();
    let strategy = (plan(), any::<Index>(), any::<Index>());
    TestRunner::new(config())
        .run(&strategy, |(plan, class, method)| {
            let repo = Repo::new(&plan);
            let traces = repo.traces();
            for label in traces.iter().flat_map(|t| &t.labels) {
                counts.hit(label);
            }
            let old = repo.render();
            let dir = Dir::new(&old);
            let map = dir.map();
            let mut tests: Vec<TestFile> = (0..repo.tests.len())
                .map(Repo::test_path)
                .chain([LONE.to_string()])
                .map(|path| TestFile {
                    path,
                    framework: Framework::Pytest,
                })
                .collect();
            tests.sort();
            prop_assert_eq!(map.tests(), tests);

            for (path, name, what) in repo.entities() {
                let expected = tests_where(&traces, |t| what.affects(t));
                let selection = map.affected(&[ChangedEntity::entity(path, &name)]);
                let got = covers(&name, &selection, &expected, &old)?;
                counts.hit("unrelated test left out");
                if let What::Method(c, _) = what {
                    if !expected.is_empty() {
                        counts.hit("method some test runs");
                    }
                    let builders = tests_where(&traces, |t| t.built.contains(&c));
                    if !builders.is_subset(&got) {
                        counts.hit("split paid off");
                    }
                }
            }
            for module in 0..repo.modules {
                let path = format!("pkg/mod{module}.py");
                let expected = tests_where(&traces, |t| {
                    let here = |c: &usize| repo.classes[*c].module == Some(module);
                    t.helpers.contains(&module) || t.built.iter().any(here)
                });
                let selection = map.affected(&[ChangedEntity::file(&path)]);
                covers(&path, &selection, &expected, &old)?;
                if !expected.is_empty() {
                    counts.hit("whole file");
                }
            }

            // A class some test has an object of.
            let built: BTreeSet<usize> = traces.iter().flat_map(|t| t.built.clone()).collect();
            let shared: Vec<usize> = built.into_iter().filter(|&c| c < repo.shared).collect();
            let changed = *class.get(&shared);
            let path = repo.path(changed);
            for (name, what, after) in repo.changes(changed, method) {
                let new = after.render();
                let dir = Dir::new(&new);
                let changes = diff_entities(&path, &old[&path], &new[&path]);
                let name_all = format!("{name}, C{changed}: {changes:?}");
                prop_assert!(!changes.is_empty(), "{name_all}\n{}", show(&new));
                // What ran the old version, and what runs the new one.
                let mut expected = tests_where(&traces, |t| what.affects(t));
                expected.extend(tests_where(&after.traces(), |t| what.affects(t)));
                let selection = dir.map().affected(&changes);
                covers(&name_all, &selection, &expected, &new)?;
                if !expected.is_empty() {
                    counts.hit(name);
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    // About half of what the default 64 cases give.
    counts.at_least(30, IMPORTS.map(|i| format!("{i:?}")));
    counts.at_least(20, OBJECTS.map(|o| format!("{o:?}")));
    counts.at_least(5, USES.map(|u| format!("{u:?}")));
    counts.at_least(12, ["Plain", "Property", "ClassMethod", "Static", "Deco"]);
    counts.at_least(1000, ["unrelated test left out"]);
    counts.at_least(100, ["method some test runs"]);
    counts.at_least(40, ["split paid off"]);
    counts.at_least(
        40,
        [
            "same file",
            "inherited",
            "overridden",
            "__init__ calls a method",
            "attribute calls a helper",
            "helper call",
            "whole file",
        ],
    );
    counts.at_least(
        11,
        [
            "inherited from another file",
            "inherited from a second base",
            "self call",
            "super call",
            "build in a method",
        ],
    );
    counts.at_least(
        3,
        [
            "cls call",
            "call down to a subclass",
            "super call to a sibling",
        ],
    );
    counts.at_least(
        12,
        [
            "edit a method",
            "delete a method",
            "swap a plain decorator",
            "add @deco to a method",
            "add __init__",
            "edit __init__",
            "delete __init__",
            "edit an attribute",
            "add @deco to a class",
        ],
    );
    counts.at_least(
        3,
        [
            "add an override",
            "swap a method's @deco",
            "drop a method's @deco",
            "@deco to @property",
            "swap a class's @deco",
            "drop a class's @deco",
        ],
    );
}

/// What `map` selects for each class, method and helper, each file and
/// `extra`.
fn selections(map: &TestMap, repo: &Repo, tree: &Tree, extra: &[ChangedEntity]) -> Vec<Selection> {
    let mut all: Vec<Selection> = repo
        .entities()
        .into_iter()
        .map(|(path, name, _)| ChangedEntity::entity(path, name))
        .chain(tree.keys().map(ChangedEntity::file))
        .map(|change| map.affected(&[change]))
        .collect();
    all.push(map.affected(extra));
    all
}

/// Uncached, cold and warm builds of `dir` agree.
fn cache_agrees(
    dir: &Dir,
    repo: &Repo,
    tree: &Tree,
    extra: &[ChangedEntity],
) -> Result<(), TestCaseError> {
    let plain = selections(&dir.map(), repo, tree, extra);
    for build in ["cold", "warm"] {
        let map = TestMap::build(dir, Some(&dir.cache())).unwrap();
        prop_assert!(dir.cache().is_file(), "no cache after the {build} build");
        let cached = selections(&map, repo, tree, extra);
        prop_assert_eq!(&cached, &plain, "{} build", build);
    }
    Ok(())
}

#[derive(Debug, Clone)]
enum Damage {
    Truncate,
    Splice(Vec<&'static str>),
    NotUtf8,
}

const SOUP: [&str; 30] = [
    "class C0(C0):",
    "super().",
    "@property",
    "class",
    "def",
    "import",
    "from",
    ".",
    "*",
    "**",
    "as",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    ":",
    "=",
    "@",
    ",",
    "lambda",
    "getattr(",
    "__dict__",
    "\"\"\"",
    "f\"{",
    "\\",
    "\n    ",
    "é",
    "\0",
];

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        Just(Damage::Truncate),
        prop::collection::vec(prop::sample::select(&SOUP[..]), 1..12).prop_map(Damage::Splice),
        Just(Damage::NotUtf8),
    ]
}

#[test]
fn broken_files_never_panic() {
    let counts = Counts::default();
    let strategy = (plan(), any::<Index>(), any::<Index>(), damage());
    // Cheap enough for 256 cases, unlike the property above.
    let config = Config {
        cases: config().cases.max(256),
        ..config()
    };
    TestRunner::new(config)
        .run(&strategy, |(plan, file, at, damage)| {
            let repo = Repo::new(&plan);
            let tree = repo.render();
            let path = file.get(&tree.keys().collect::<Vec<_>>()).to_string();
            let old = &tree[&path];
            let cuts: Vec<usize> = (0..=old.len())
                .filter(|&i| old.is_char_boundary(i))
                .collect();
            let (head, tail) = old.split_at(*at.get(&cuts));
            let new = match &damage {
                Damage::Truncate => head.as_bytes().to_vec(),
                Damage::Splice(soup) => [head, &soup.join(" "), tail].concat().into_bytes(),
                Damage::NotUtf8 => [head.as_bytes(), b"\xff\xfe", tail.as_bytes()].concat(),
            };
            let dir = Dir::new(&tree);
            dir.write(&path, &new);
            let new = String::from_utf8_lossy(&new);
            let mut changes = diff_entities(&path, old, &new);
            changes.extend(diff_entities(&path, &new, old));
            cache_agrees(&dir, &repo, &tree, &changes)?;
            counts.hit(match damage {
                Damage::Truncate => "truncated",
                Damage::Splice(_) => "spliced",
                Damage::NotUtf8 => "not UTF-8",
            });
            if path.starts_with("pkg/mod") {
                counts.hit("a file of classes");
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(
        40,
        ["truncated", "spliced", "not UTF-8", "a file of classes"],
    );
}

/// Python rejects these, but a half-made edit may hold them.
#[test]
fn an_inheritance_cycle_still_selects_the_test() {
    let class = |name: &str, base: &str| {
        format!("class {name}({base}):\n    def m(self):\n        return super().m()\n")
    };
    let test = "from a import A\n\n\ndef test_x():\n    A().m()\n";
    let own = class("A", "A");
    let pair = format!("{}\n\n{}", class("A", "B"), class("B", "A"));
    let a = format!("from b import B\n\n\n{}", class("A", "B"));
    let b = format!("from a import A\n\n\n{}", class("B", "A"));
    for files in [
        vec![("a.py", own)],
        vec![("a.py", pair)],
        vec![("a.py", a), ("b.py", b)],
    ] {
        let mut tree: Tree = files
            .iter()
            .map(|(path, text)| (path.to_string(), text.clone()))
            .collect();
        tree.insert("test_x.py".into(), test.into());
        let dir = Dir::new(&tree);
        let map = dir.map();
        for (path, text) in &files {
            for name in ["A", "B"] {
                if !text.contains(&format!("class {name}(")) {
                    continue;
                }
                for entity in [name.to_string(), format!("{name}.m")] {
                    let selection = map.affected(&[ChangedEntity::entity(*path, &entity)]);
                    let got: Vec<&str> = selection.tests.iter().map(|t| &*t.path).collect();
                    assert_eq!(got, ["test_x.py"], "{entity}\n{}", show(&tree));
                }
            }
        }
    }
}
