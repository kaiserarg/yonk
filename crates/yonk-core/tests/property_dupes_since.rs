//! Check `dupes::since::added_fns` against a model of what a branch did:
//! moved and untouched functions are never new, new bodies and extra copies
//! always are.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::dupes::cache::{fingerprint_all, CachedFn, Prints};
use yonk_core::dupes::since::{added_fns, ChangedFile, MOVE_SIMILARITY};
use yonk_core::dupes::{similarity, Fingerprint};
use yonk_core::entity::EntityKind;
use yonk_core::Language;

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

/// Base functions live in the first three files; the tip may use all four.
const PATHS: [&str; 4] = ["a.ts", "b.ts", "c.ts", "d.ts"];
const BASE_FILES: usize = 3;
const MAX_BASE: usize = 8;
const MAX_ADDED: usize = 3;

/// A function body. Fingerprints drop local names and literals but keep
/// member names, so bodies differ by those.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Body {
    Base(usize),
    /// The base body with one statement appended.
    Edited(usize),
    /// What a rewrite of base function `k` left.
    Rewritten(usize),
    Added(usize),
}

impl Body {
    fn all() -> Vec<Body> {
        let mut v: Vec<Body> = (0..MAX_ADDED).map(Body::Added).collect();
        for k in 0..MAX_BASE {
            v.extend([Body::Base(k), Body::Edited(k), Body::Rewritten(k)]);
        }
        v
    }

    fn render(self, name: &str) -> String {
        let id = match self {
            Body::Base(k) | Body::Edited(k) => format!("b{k}"),
            Body::Rewritten(k) => format!("r{k}"),
            Body::Added(n) => format!("n{n}"),
        };
        let mut s = format!("function {name}(xs) {{\n");
        for part in ["x", "y", "z"] {
            s.push_str(&format!("  xs.p{id}{part}(xs.q{id}{part});\n"));
        }
        if matches!(self, Body::Edited(_)) {
            s.push_str(&format!("  xs.e{id}(xs.q{id}x);\n"));
        }
        s.push_str("}\n");
        s
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Op {
    Keep,
    Move,
    Rename,
    MoveRename,
    Edit,
    MoveEdit,
    Copy,
    MoveCopy,
    Rewrite,
    Delete,
}

const OPS: [Op; 10] = [
    Op::Keep,
    Op::Move,
    Op::Rename,
    Op::MoveRename,
    Op::Edit,
    Op::MoveEdit,
    Op::Copy,
    Op::MoveCopy,
    Op::Rewrite,
    Op::Delete,
];

/// One function of one side of one file.
#[derive(Debug, Clone)]
struct Func {
    file: usize,
    name: String,
    body: Body,
    /// Kept by the branch in its file under its name.
    kept: bool,
    line: u32,
}

/// Base function `k` is named `f{k}`.
#[derive(Debug, Clone)]
struct Case {
    ops: Vec<Op>,
    base: Vec<Func>,
    tip: Vec<Func>,
}

/// Lays `funcs` out in their files, in order, and records the start lines.
fn sources(funcs: &mut [Func]) -> Vec<Option<String>> {
    let mut out: Vec<Option<String>> = vec![None; PATHS.len()];
    for f in funcs {
        let src = out[f.file].get_or_insert_with(String::new);
        f.line = src.lines().count() as u32 + 1;
        src.push_str(&f.body.render(&f.name));
        src.push('\n');
    }
    out
}

fn prints(src: &str) -> Prints {
    Arc::new(fingerprint_all(Language::TypeScript, src))
}

fn changed(base: &[Option<String>], here: &[Option<String>]) -> Vec<ChangedFile> {
    PATHS
        .iter()
        .zip(base.iter().zip(here))
        .map(|(path, (b, h))| ChangedFile {
            path: path.to_string(),
            base: b.as_deref().map(prints),
            here: h.as_deref().map(prints),
        })
        .collect()
}

impl Case {
    fn sources(&self) -> (Vec<Option<String>>, Vec<Option<String>>) {
        (
            sources(&mut self.base.clone()),
            sources(&mut self.tip.clone()),
        )
    }

    fn files(&self) -> Vec<ChangedFile> {
        let (base, tip) = self.sources();
        changed(&base, &tip)
    }

    fn unique_name(&self, f: &Func) -> bool {
        let same = |g: &&Func| g.file == f.file && g.name == f.name;
        self.tip.iter().filter(same).count() == 1
    }

    /// A function has, in place, the name another base function of its file
    /// had: a swap or a chain of renames.
    fn swaps_or_chains(&self) -> bool {
        self.tip.iter().any(|f| {
            let Body::Base(k) = f.body else { return false };
            self.base[k].file == f.file
                && self
                    .base
                    .iter()
                    .any(|b| b.file == f.file && b.name == f.name && b.body != f.body)
        })
    }

    /// A kept function sits below another one of the same name, so the
    /// parser numbers it (`f0#2`).
    fn renumbers_kept(&self) -> bool {
        self.tip.iter().enumerate().any(|(i, f)| {
            f.kept
                && self.tip[..i]
                    .iter()
                    .any(|g| g.file == f.file && g.name == f.name)
        })
    }
}

/// Names the tip may give: every base name plus a few others.
fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => (0..MAX_BASE).prop_map(|k| format!("f{k}")),
        1 => (0usize..3).prop_map(|k| format!("g{k}")),
    ]
}

fn cases() -> impl Strategy<Value = Case> {
    let op = prop_oneof![4 => Just(Op::Keep), 9 => prop::sample::select(OPS.to_vec())];
    // Two spare places for a function: files as steps from its own, order
    // in the file, and a name.
    let func = (
        0..BASE_FILES,
        op,
        [1..PATHS.len(), 0..PATHS.len()],
        [any::<u16>(), any::<u16>()],
        name(),
    );
    let added = (0..PATHS.len(), any::<u16>(), name());
    (
        prop::collection::vec(func, 1..=MAX_BASE),
        prop_oneof![
            1 => Just(Vec::new()),
            1 => prop::collection::vec(added, 1..=MAX_ADDED)
        ],
    )
        .prop_map(|(funcs, added)| {
            let mut ops = Vec::new();
            let mut base = Vec::new();
            let mut tip: Vec<(u16, Func)> = Vec::new();
            for (k, (file, op, steps, order, new_name)) in funcs.into_iter().enumerate() {
                let own = format!("f{k}");
                let to = (file + steps[0]) % PATHS.len();
                let to2 = (file + steps[1]) % PATHS.len();
                let func = |file: usize, name: &str, body: Body| Func {
                    file,
                    name: name.to_string(),
                    body,
                    kept: false,
                    line: 0,
                };
                let body = Body::Base(k);
                let kept = Func {
                    kept: true,
                    ..func(file, &own, body)
                };
                let now = match op {
                    Op::Keep => vec![kept],
                    Op::Move => vec![func(to, &own, body)],
                    Op::Rename => vec![func(file, &new_name, body)],
                    Op::MoveRename => vec![func(to, &new_name, body)],
                    Op::Edit => vec![func(file, &own, Body::Edited(k))],
                    Op::MoveEdit => vec![func(to, &own, Body::Edited(k))],
                    Op::Copy => vec![kept, func(to2, &new_name, body)],
                    Op::MoveCopy => vec![func(to, &own, body), func(to2, &new_name, body)],
                    Op::Rewrite => vec![func(file, &own, Body::Rewritten(k))],
                    Op::Delete => vec![],
                };
                tip.extend(order.into_iter().zip(now));
                base.push(func(file, &own, body));
                ops.push(op);
            }
            for (n, (file, order, name)) in added.into_iter().enumerate() {
                let f = Func {
                    file,
                    name,
                    body: Body::Added(n),
                    kept: false,
                    line: 0,
                };
                tip.push((order, f));
            }
            tip.sort_by_key(|(order, _)| *order);
            let mut tip: Vec<Func> = tip.into_iter().map(|(_, f)| f).collect();
            sources(&mut base);
            sources(&mut tip);
            Case { ops, base, tip }
        })
}

/// `files` in another order (`ChangedFile` is not `Clone`).
fn reordered(files: &[ChangedFile], order: impl Iterator<Item = usize>) -> Vec<ChangedFile> {
    order
        .map(|i| ChangedFile {
            path: files[i].path.clone(),
            base: files[i].base.clone(),
            here: files[i].here.clone(),
        })
        .collect()
}

/// The answer for `files`, checked to be the same reversed and rotated.
fn same_in_any_order(
    files: &[ChangedFile],
) -> Result<HashSet<(String, String, u32)>, TestCaseError> {
    let want = added_fns(files);
    let n = files.len();
    prop_assert_eq!(
        &added_fns(&reordered(files, (0..n).rev())),
        &want,
        "reversed"
    );
    for by in 1..n {
        let got = added_fns(&reordered(files, (0..n).map(|i| (i + by) % n)));
        prop_assert_eq!(&got, &want, "rotated by {}", by);
    }
    Ok(want)
}

#[derive(Debug, Clone)]
enum Damage {
    None,
    Missing,
    Truncate(prop::sample::Index),
    Insert(prop::sample::Index, &'static str),
}

fn damage() -> impl Strategy<Value = Damage> {
    let garbage = [
        "}",
        "{",
        "`",
        "/*",
        "\0",
        "é🦀",
        "function",
        "function f0(",
        "\r",
        "'",
    ];
    prop_oneof![
        1 => Just(Damage::None),
        1 => Just(Damage::Missing),
        3 => any::<prop::sample::Index>().prop_map(Damage::Truncate),
        3 => (any::<prop::sample::Index>(), prop::sample::select(garbage.to_vec()))
            .prop_map(|(at, s)| Damage::Insert(at, s)),
    ]
}

impl Damage {
    fn apply(&self, src: Option<String>) -> Option<String> {
        let mut src = src.unwrap_or_default();
        let boundary = |at: &prop::sample::Index| {
            let mut i = at.index(src.len() + 1);
            while !src.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        match self {
            Damage::None => {}
            Damage::Missing => return None,
            Damage::Truncate(at) => {
                let i = boundary(at);
                src.truncate(i);
            }
            Damage::Insert(at, s) => {
                let i = boundary(at);
                src.insert_str(i, s);
            }
        }
        Some(src)
    }
}

/// Prints no parser would give: colliding hashes, no shingles, repeated
/// names and lines.
fn handmade() -> impl Strategy<Value = Option<Prints>> {
    let one = (
        0u8..3,
        0u32..3,
        0u64..3,
        0u32..2,
        prop::collection::vec(0u64..4, 0..3),
    )
        .prop_map(|(name, line, exact, tokens, shingles)| CachedFn {
            name: format!("f{name}"),
            kind: EntityKind::Function,
            lines: (line, line),
            print: Fingerprint::from_parts(exact, tokens, shingles),
        });
    prop::option::weighted(0.8, prop::collection::vec(one, 0..6).prop_map(Arc::new))
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn new_functions_match_the_model(case in cases()) {
        let new: HashSet<(String, u32)> =
            added_fns(&case.files()).into_iter().map(|(p, _, line)| (p, line)).collect();
        let is_new = |f: &Func| new.contains(&(PATHS[f.file].to_string(), f.line));

        // Copies of each base body here: (all, called new).
        let mut copies: HashMap<usize, (usize, usize)> = HashMap::new();
        for f in &case.tip {
            match f.body {
                Body::Base(k) => {
                    let n = copies.entry(k).or_default();
                    n.0 += 1;
                    n.1 += usize::from(is_new(f));
                    if f.kept && case.unique_name(f) {
                        prop_assert!(!is_new(f), "untouched {f:?} is new");
                    }
                }
                Body::Added(_) | Body::Rewritten(_) => {
                    prop_assert!(is_new(f), "new code {f:?} is not new");
                }
                Body::Edited(k) => {
                    // Edited on the way to another file is a matter of
                    // similarity, not of this model.
                    if case.ops[k] == Op::Edit {
                        prop_assert!(is_new(f), "edited {f:?} is not new");
                    }
                }
            }
        }
        // Every base body exists once in the base, so one copy is the
        // original, moved or not, and the rest are new.
        for (k, (all, called_new)) in copies {
            prop_assert_eq!(called_new, all - 1, "copies of f{} called new, of {}", k, all);
        }
        // Nothing else is reported.
        for (path, line) in &new {
            prop_assert!(
                case.tip.iter().any(|f| PATHS[f.file] == path && f.line == *line),
                "{path}:{line} is no function"
            );
        }
    }

    #[test]
    fn file_order_does_not_matter(case in cases()) {
        same_in_any_order(&case.files())?;
    }

    #[test]
    fn damaged_inputs_never_panic(
        case in cases(),
        damage in prop::collection::vec((damage(), damage()), PATHS.len()),
        made in prop::collection::vec((handmade(), handmade()), 0..4),
    ) {
        let (base, tip) = case.sources();
        let base: Vec<_> = base.into_iter().zip(&damage).map(|(s, d)| d.0.apply(s)).collect();
        let tip: Vec<_> = tip.into_iter().zip(&damage).map(|(s, d)| d.1.apply(s)).collect();
        let mut files = changed(&base, &tip);
        files.extend(made.into_iter().enumerate().map(|(i, (base, here))| ChangedFile {
            path: format!("made{i}.ts"),
            base,
            here,
        }));
        for (path, name, line) in same_in_any_order(&files)? {
            let here = files.iter().find(|f| f.path == path).and_then(|f| f.here.as_deref());
            prop_assert!(
                here.is_some_and(|fns| fns.iter().any(|g| g.name == name && g.lines.0 == line)),
                "{path}::{name}:{line} is no function here"
            );
        }
    }
}

/// The model relies on this: only an edit resembles its original.
#[test]
fn bodies_are_distinct() {
    let all: Vec<(Body, Fingerprint)> = Body::all()
        .into_iter()
        .map(|b| {
            let fns = prints(&b.render("f"));
            assert_eq!(fns.len(), 1, "{b:?}");
            (b, fns[0].print.clone())
        })
        .collect();
    for (i, (a, pa)) in all.iter().enumerate() {
        for (b, pb) in &all[..i] {
            assert_ne!((pa.exact, pa.tokens), (pb.exact, pb.tokens), "{a:?} {b:?}");
            let edit = matches!((a, b), (Body::Edited(x), Body::Base(y)) if x == y);
            let s = similarity(pa, pb);
            assert_eq!(s >= MOVE_SIMILARITY, edit, "{a:?} {b:?}: {s}");
        }
    }
}

#[test]
fn generator_reaches_every_shape() {
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let mut ops: HashMap<Op, usize> = HashMap::new();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for _ in 0..256 {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        for op in &case.ops {
            *ops.entry(*op).or_default() += 1;
        }
        let files = case.files();
        let parsed: usize = files
            .iter()
            .filter_map(|f| f.here.as_ref())
            .map(|p| p.len())
            .sum();
        assert_eq!(parsed, case.tip.len(), "every function is parsed: {case:?}");
        let new = added_fns(&files);
        for (shape, hit) in [
            ("swap or chain", case.swaps_or_chains()),
            ("renumbered", case.renumbers_kept()),
            ("some new", !new.is_empty()),
            ("none new", new.is_empty()),
        ] {
            *seen.entry(shape).or_default() += usize::from(hit);
        }
    }
    // About half of what this seed gives.
    for op in OPS {
        let min = if op == Op::Keep { 200 } else { 30 };
        let n = ops.get(&op).copied().unwrap_or(0);
        assert!(n >= min, "{op:?}: {n} of at least {min}");
    }
    for (shape, min) in [
        ("swap or chain", 7),
        ("renumbered", 7),
        ("some new", 100),
        ("none new", 20),
    ] {
        let n = seen[shape];
        assert!(n >= min, "{shape}: {n} of at least {min}");
    }
}
