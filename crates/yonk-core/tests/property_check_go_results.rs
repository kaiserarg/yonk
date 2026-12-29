//! Check calls assigned to the old number of results of a Go function
//! (`checks/arity.rs`, "Go results") against a model of what the Go compiler
//! accepts: a side changes how many results functions return, the other adds
//! calls written for the old number.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::Language;
use MergeSide::{Ours, Theirs};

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

const NAMES: [&str; 3] = ["Load", "Open", "Split"];
/// Two packages with functions of the same names.
const PACKAGES: [&str; 2] = ["p", "q"];
/// The files, and the package of `PACKAGES` each is in. The last one is a
/// `main` that imports both; `p` imports `q`.
const FILES: [(&str, Option<usize>); 4] = [
    ("p/a.go", Some(0)),
    ("p/b.go", Some(0)),
    ("q/q.go", Some(1)),
    ("cmd/main.go", None),
];

/// The results of a function: how many, and how they are written.
#[derive(Clone, Copy, Debug)]
struct Results {
    count: usize,
    style: usize,
}

impl Results {
    fn render(self) -> String {
        let named: Vec<String> = (0..self.count).map(|i| format!("r{i}")).collect();
        match (self.count, self.style) {
            (0, 0) => String::new(),
            (0, _) => "()".into(),
            (1, 0) => "int".into(),
            (_, 1) => format!("({} int)", named.join(", ")),
            (_, 2) => format!("({} int)", named.join(" int, ")),
            (n, _) => format!("({})", vec!["int"; n].join(", ")),
        }
    }
}

/// `func`, the name and parameters, then the results and a body.
fn function(head: &str, results: Results) -> String {
    let values = vec!["1"; results.count].join(", ");
    let results = results.render();
    format!("\nfunc {head}() {results} {{\n\treturn {values}\n}}\n")
}

#[derive(Clone, Debug)]
struct Func {
    old: Results,
    new: Results,
    /// The sides that replace `old` by `new`; both do it alike.
    changers: Vec<MergeSide>,
}

impl Func {
    fn in_version(&self, version: Version) -> Results {
        let changed = match version {
            Base => false,
            Side(side) => self.changers.contains(&side),
            Merged => !self.changers.is_empty(),
        };
        if changed {
            self.new
        } else {
            self.old
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Side(MergeSide),
    Merged,
}
use Version::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Shape {
    /// The call is all of the right side of an assignment, in one of
    /// `ASSIGN_FORMS` ways.
    Assign(usize),
    /// `f()`, `defer f()`, `go f()`.
    Statement(usize),
    /// `g(f())`, as a statement or assigned itself.
    Pass(usize),
    /// Assigned, but from a method of the function's name, called on a
    /// parameter or on a literal, which no local hides.
    Method(usize),
    /// Assigned, but a parameter hides the function or its package.
    Hidden,
}

const ASSIGN_FORMS: usize = 10;

#[derive(Clone, Debug)]
struct Call {
    /// The version that adds it: base, or a side.
    author: Version,
    /// Index into `FILES`.
    file: usize,
    /// Index into `PACKAGES`, then `NAMES`.
    target: (usize, usize),
    shape: Shape,
    /// Which variables are `_`.
    blanks: u8,
    /// The merge resolution rewrote it for the merged function.
    adapted: bool,
}

impl Call {
    /// The code that calls the function `name` with `n` results, all in the
    /// top-level declaration `id`.
    fn render(&self, id: &str, name: &str, n: usize) -> String {
        let package = PACKAGES[self.target.0];
        let own = FILES[self.file].1 == Some(self.target.0);
        let prefix = if own {
            String::new()
        } else {
            format!("{package}.")
        };
        let f = format!("{prefix}{name}()");
        let func = |params: &str, body: String| format!("\nfunc {id}({params}) {{\n\t{body}\n}}\n");
        // `:=` needs a new variable, so its first one is never blank.
        let vars = |stem: &str, declares: bool| -> Vec<String> {
            (0..n)
                .map(|i| match self.blanks & (1 << i) != 0 {
                    true if i > 0 || !declares => "_".into(),
                    _ => format!("{stem}{i}"),
                })
                .collect()
        };
        let used = |vars: &[String]| {
            let used: Vec<&str> = vars.iter().map(|v| &**v).filter(|v| *v != "_").collect();
            format!("use({})", used.join(", "))
        };
        let declare = |f: &str| {
            let v = vars("x", true);
            format!("{} := {f}\n\t{}", v.join(", "), used(&v))
        };
        let form = match self.shape {
            Shape::Method(0) => return func("", declare(&format!("{prefix}T{{}}.{name}()"))),
            Shape::Method(_) => return func(&format!("t {prefix}T"), declare(&format!("t.{name}()"))),
            Shape::Hidden => {
                let results = Results { count: n, style: 3 }.render();
                let param = if own {
                    format!("{name} func() {results}")
                } else {
                    format!("{package} interface{{ {name}() {results} }}")
                };
                return func(&param, declare(&f));
            }
            Shape::Statement(1) => return func("", format!("defer {f}")),
            Shape::Statement(2) => return func("", format!("go {f}")),
            Shape::Statement(_) => return func("", f),
            // Nothing to assign or to pass on.
            _ if n == 0 => return func("", f),
            Shape::Pass(0) => return func("", format!("use({f})")),
            Shape::Pass(_) => return func("", format!("x := use({f})\n\tuse(x)")),
            Shape::Assign(form) => form,
        };
        let (new, any) = (vars("x", true), vars("x", false));
        let (new_list, any_list) = (new.join(", "), any.join(", "));
        let global = vars(&format!("{id}V"), false).join(", ");
        match form {
            0 => func("", declare(&f)),
            1 => func(
                "x0, x1, x2 int",
                format!("{any_list} = {f}\n\t{}", used(&any)),
            ),
            2 => func("", format!("var {any_list} = {f}\n\t{}", used(&any))),
            3 => func("", format!("var {any_list} int = {f}\n\t{}", used(&any))),
            4 => func("", format!("if {new_list} := {f}; {} > 0 {{\n\t}}", used(&new))),
            5 => format!("\nvar {global} = {f}\n"),
            6 => format!("\nvar (\n\t{id}W = 1\n\t{global} = {f}\n)\n"),
            7 => {
                let items: Vec<String> = (0..n).map(|i| format!("v[{i}]")).collect();
                func("v []int", format!("{} = {f}", items.join(", ")))
            }
            8 => func("", format!("func() {{\n\t{}\n\t}}()", declare(&f))),
            _ => func(
                "",
                format!(
                    "{} /* a */ := /* b */ {f} // c\n\t{}",
                    new.join(" /* , */, "),
                    used(&new)
                ),
            ),
        }
    }
}

/// Why a call next to a change is no break.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum NearMiss {
    Statement,
    Pass,
    Method,
    Hidden,
    /// Assigned from the function of the other package.
    OtherPackage,
    /// The side that changed the function wrote or updated it.
    Updated,
    /// The merge resolution updated it.
    Adapted,
}

const NEAR_MISSES: usize = 7;

#[derive(Clone, Debug)]
struct Case {
    /// Per package of `PACKAGES`, one function per name.
    funcs: [Vec<Func>; 2],
    calls: Vec<Call>,
    /// Only `p/a.go`, checked with `check`.
    one_file: bool,
    /// A `go.mod` in the merge names the module.
    go_mod: bool,
}

/// Each file's path and its base, ours, theirs and merged text.
type Texts = Vec<(&'static str, [String; 4])>;

impl Case {
    fn func(&self, call: &Call) -> &Func {
        &self.funcs[call.target.0][call.target.1]
    }

    /// How many results `call` is written for in `version`, if it is there.
    fn written_for(&self, call: &Call, version: Version) -> Option<usize> {
        if ![Base, version].contains(&call.author) && version != Merged {
            return None;
        }
        let func = self.func(call);
        Some(match call.shape {
            // What these call never changes.
            Shape::Method(_) | Shape::Hidden => func.old.count,
            _ if version == Merged && call.author != Base && !call.adapted => {
                func.in_version(call.author).count
            }
            // Its author, or the side that changed the function, saw to it.
            _ => func.in_version(version).count,
        })
    }

    /// The model: whether the merge kept an assignment that no longer fits.
    fn is_broken(&self, call: &Call) -> bool {
        matches!(call.shape, Shape::Assign(_))
            && self.written_for(call, Merged) != Some(self.func(call).new_count())
    }

    fn near_miss(&self, call: &Call) -> Option<NearMiss> {
        let func = self.func(call);
        let changed = func.old.count != func.new_count();
        let by_other = |f: &Func| match call.author {
            Side(side) => f.changers == [side.other()],
            _ => false,
        };
        match call.shape {
            Shape::Assign(_) if self.is_broken(call) => None,
            Shape::Assign(_) if changed && by_other(func) => Some(NearMiss::Adapted),
            Shape::Assign(_) if changed => Some(NearMiss::Updated),
            Shape::Assign(_) => {
                let other = &self.funcs[1 - call.target.0][call.target.1];
                let trap = !self.one_file
                    && by_other(other)
                    && other.old.count == func.old.count
                    && other.new_count() != func.old.count;
                trap.then_some(NearMiss::OtherPackage)
            }
            _ if !changed || !by_other(func) => None,
            Shape::Statement(_) => Some(NearMiss::Statement),
            Shape::Pass(_) => Some(NearMiss::Pass),
            Shape::Method(_) => Some(NearMiss::Method),
            Shape::Hidden => Some(NearMiss::Hidden),
        }
    }

    fn render(&self, version: Version, file: usize) -> String {
        let (_, package) = FILES[file];
        let mut s = format!("package {}\n", package.map_or("main", |p| PACKAGES[p]));
        // Imports, each used once whatever the calls are.
        let imports: &[&str] = match package {
            _ if self.one_file => &[],
            Some(0) => &["q"],
            Some(_) => &[],
            None => &["p", "q"],
        };
        for i in imports {
            s += &format!("\nimport \"example.com/m/{i}\"\n");
        }
        for i in imports {
            s += &format!("\nvar _ {i}.T\n");
        }
        if file != 1 {
            s += "\nfunc use(v ...any) int {\n\treturn len(v)\n}\n";
            if let Some(p) = package {
                s += "\ntype T struct{}\n";
                for (func, name) in self.funcs[p].iter().zip(NAMES) {
                    s += &function(name, func.in_version(version));
                    s += &function(&format!("(t T) {name}"), func.old);
                }
            } else {
                s += "\nfunc main() {}\n";
            }
        }
        for (i, call) in self.calls.iter().enumerate() {
            if call.file != file {
                continue;
            }
            if let Some(n) = self.written_for(call, version) {
                s += &call.render(&format!("call{i}"), NAMES[call.target.1], n);
            }
        }
        s
    }

    fn texts(&self) -> Texts {
        let files = if self.one_file { 1 } else { FILES.len() };
        let mut texts: Texts = (0..files)
            .map(|i| {
                let versions = [Base, Side(Ours), Side(Theirs), Merged];
                (FILES[i].0, versions.map(|v| self.render(v, i)))
            })
            .collect();
        if self.go_mod && !self.one_file {
            let text = "module example.com/m\n\ngo 1.22\n".to_string();
            texts.push(("go.mod", std::array::from_fn(|_| text.clone())));
        }
        texts
    }

    /// The findings the merge must have: one for each file and function with
    /// broken calls, which its message counts.
    fn expected(&self) -> Vec<Finding> {
        let mut broken: BTreeMap<(usize, (usize, usize)), usize> = BTreeMap::new();
        for call in self.calls.iter().filter(|c| self.is_broken(c)) {
            *broken.entry((call.file, call.target)).or_default() += 1;
        }
        let results = |n: usize| format!("{n} result{}", if n == 1 { "" } else { "s" });
        let mut out: Vec<Finding> = broken
            .into_iter()
            .map(|((file, (package, name)), n)| {
                let func = &self.funcs[package][name];
                let &[side] = func.changers.as_slice() else {
                    panic!("one side broke the calls of the other: {func:?}");
                };
                Finding {
                    path: (!self.one_file).then(|| FILES[file].0.to_string()),
                    kind: FindingKind::ArityMismatch,
                    symbol: NAMES[name].to_string(),
                    side: Some(side),
                    message: format!(
                        "{} changed `{}` to return {}, but {} added {n} assignment{} for {} \
                         that the merge kept",
                        side.label(),
                        NAMES[name],
                        results(func.new.count),
                        side.other().label(),
                        if n == 1 { "" } else { "s" },
                        results(func.old.count),
                    ),
                }
            })
            .collect();
        out.sort();
        // Functions of one name in two packages may give one file two equal
        // findings (the message has no package), which the check reports once.
        out.dedup();
        out
    }
}

impl Func {
    fn new_count(&self) -> usize {
        self.in_version(Merged).count
    }
}

trait SideExt {
    fn other(self) -> Self;
    fn label(self) -> &'static str;
}

impl SideExt for MergeSide {
    fn other(self) -> Self {
        match self {
            Ours => Theirs,
            Theirs => Ours,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Ours => "ours",
            Theirs => "theirs",
        }
    }
}

/// The arity findings, sorted, when the four versions of a merge are the
/// `pick`ed ones of `texts`.
fn findings(c: &Case, texts: &Texts, pick: [usize; 4]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = texts
        .iter()
        .map(|(path, text)| {
            let [base, ours, theirs, merged] = pick.map(|i| text[i].as_str());
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    let mut found = match versions.as_slice() {
        [f] if c.one_file => check(Language::Go, f.base, f.ours, f.theirs, f.merged),
        files => check_merge(files),
    };
    found.retain(|f| f.kind == FindingKind::ArityMismatch);
    found.sort();
    found
}

const MERGE: [usize; 4] = [0, 1, 2, 3];

fn show(texts: &Texts) -> String {
    let mut s = String::new();
    for (path, versions) in texts {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            s += &format!("--- {path} {label}\n{text}");
        }
    }
    s
}

fn results(counts: std::ops::RangeInclusive<usize>) -> impl Strategy<Value = Results> {
    (counts, 0usize..4).prop_map(|(count, style)| Results { count, style })
}

fn funcs() -> impl Strategy<Value = Func> {
    let changers = prop_oneof![
        2 => Just(vec![]),
        3 => Just(vec![Ours]),
        3 => Just(vec![Theirs]),
        1 => Just(vec![Ours, Theirs]),
    ];
    // The new number may be the old one, written in another way.
    (results(1..=3), results(0..=3), changers).prop_map(|(old, new, changers)| Func {
        old,
        new,
        changers,
    })
}

fn calls() -> impl Strategy<Value = Call> {
    (
        prop_oneof![1 => Just(Base), 2 => Just(Side(Ours)), 2 => Just(Side(Theirs))],
        0..FILES.len(),
        (0..PACKAGES.len(), 0..NAMES.len()),
        prop_oneof![
            4 => (0..ASSIGN_FORMS).prop_map(Shape::Assign),
            1 => (0usize..3).prop_map(Shape::Statement),
            1 => (0usize..2).prop_map(Shape::Pass),
            1 => (0usize..2).prop_map(Shape::Method),
            1 => Just(Shape::Hidden),
        ],
        any::<u8>(),
        prop::bool::weighted(0.15),
    )
        .prop_map(|(author, file, target, shape, blanks, adapted)| Call {
            author,
            file,
            target,
            shape,
            blanks,
            adapted,
        })
}

fn cases() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec((funcs(), funcs()), 1..=NAMES.len()),
        prop::collection::vec(calls(), 1..7),
        prop::bool::weighted(0.3),
        any::<bool>(),
    )
        .prop_map(|(funcs, mut calls, one_file, go_mod)| {
            for c in &mut calls {
                c.target.1 %= funcs.len();
                if one_file {
                    c.file = 0;
                    c.target.0 = 0;
                } else if FILES[c.file].1 == Some(1) {
                    c.target.0 = 1; // `q` can't import `p` back.
                }
            }
            let (p, q) = funcs.into_iter().unzip();
            Case {
                funcs: [p, q],
                calls,
                one_file,
                go_mod,
            }
        })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn stale_assignments_are_reported_and_valid_calls_never(c in cases()) {
        let texts = c.texts();
        prop_assert_eq!(findings(&c, &texts, MERGE), c.expected(), "\n{}", show(&texts));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        let texts = c.texts();
        // The side is ours, theirs, or one that did all the merge did, even
        // if that broke its own calls.
        for side in [1, 2, 3] {
            for pick in [[0, side, 0, side], [0, 0, side, side]] {
                let found = findings(&c, &texts, pick);
                prop_assert!(found.is_empty(), "{pick:?}: {found:#?}\n{}", show(&texts));
            }
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let texts = c.texts();
        let mut swapped = findings(&c, &texts, [0, 2, 1, 3]);
        for f in &mut swapped {
            f.side = f.side.map(SideExt::other);
            let words = f.message.split(' ').map(|w| match w {
                "ours" => "theirs",
                "theirs" => "ours",
                w => w,
            });
            f.message = words.collect::<Vec<_>>().join(" ");
        }
        swapped.sort();
        prop_assert_eq!(findings(&c, &texts, MERGE), swapped, "\n{}", show(&texts));
    }
}

#[test]
fn generator_reaches_the_check() {
    const CASES: usize = 512;
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    // Cases with a finding, and cases without one that have a near miss.
    let (mut broken, mut near) = (0, 0);
    let mut kinds: BTreeMap<NearMiss, usize> = BTreeMap::new();
    let mut broken_forms = BTreeSet::new();
    let mut method_forms = BTreeSet::new();
    // By changing side.
    let mut sides = [0; 2];
    let (mut one_file, mut same_package, mut imported) = (0, 0, 0);
    let (mut fewer, mut more, mut repeated) = (0, 0, 0);
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let found = findings(&c, &c.texts(), MERGE);
        let misses: BTreeSet<NearMiss> = c.calls.iter().filter_map(|x| c.near_miss(x)).collect();
        broken += usize::from(!found.is_empty());
        near += usize::from(found.is_empty() && !misses.is_empty());
        let methods = c
            .calls
            .iter()
            .filter(|x| c.near_miss(x) == Some(NearMiss::Method));
        method_forms.extend(methods.map(|x| x.shape));
        for kind in misses {
            *kinds.entry(kind).or_default() += 1;
        }
        sides[0] += usize::from(found.iter().any(|f| f.side == Some(Ours)));
        sides[1] += usize::from(found.iter().any(|f| f.side == Some(Theirs)));
        repeated += usize::from(found.iter().any(|f| f.message.contains("assignments")));
        for call in c.calls.iter().filter(|x| c.is_broken(x)) {
            broken_forms.insert(call.shape);
            let func = c.func(call);
            if func.new.count < func.old.count {
                fewer += 1;
            } else {
                more += 1;
            }
            match FILES[call.file].1 {
                _ if c.one_file => one_file += 1,
                Some(p) if p == call.target.0 => same_package += 1,
                _ => imported += 1,
            }
        }
    }
    eprintln!(
        "broken {broken}, near misses {near} of {CASES}: {kinds:?}; sides {sides:?}, \
         one file {one_file}, same package {same_package}, imported {imported}, \
         fewer {fewer}, more {more}, repeated {repeated}, forms {broken_forms:?}"
    );
    assert!(broken * 10 >= CASES && near * 10 >= CASES);
    assert_eq!(kinds.len(), NEAR_MISSES);
    assert!(kinds.values().all(|n| *n >= 10));
    assert!(sides.iter().all(|n| *n >= 10));
    assert!([one_file, same_package, imported, fewer, more]
        .iter()
        .all(|n| *n >= 10));
    assert!(repeated > 0);
    assert_eq!(broken_forms.len(), ASSIGN_FORMS);
    assert_eq!(method_forms.len(), 2);
}
