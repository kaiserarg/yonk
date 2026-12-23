//! Check the Python pin check against an independent model over a map of
//! file, package and version: a mismatch is reported exactly when the merge
//! caused it. The model never parses text; the generator renders it.
use proptest::{
    prelude::*,
    sample::{select, subsequence, Index},
    test_runner::{Config, RngSeed, TestRunner},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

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

const PATHS: [&str; 4] = [
    "requirements.txt",
    "package_constraints.txt",
    "pyproject.toml",
    "homeassistant/components/x/manifest.json",
];

/// Normalized name, then the two spellings files use.
const PACKAGES: [(&str, [&str; 2]); 4] = [
    ("zeroconf", ["zeroconf", "Zeroconf"]),
    ("foo", ["foo", "Foo"]),
    ("foo-bar", ["foo-bar", "foo_bar"]),
    (
        "py-synologydsm-api",
        ["py-synologydsm-api", "Py_SynologyDSM.api"],
    ),
];

const VERSIONS: [&str; 4] = ["1.0.0", "1.0.1", "2!1.0", "1.0.post1+local"];

/// How one version of a file mentions a package. Numbers index [`VERSIONS`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Spec {
    Absent,
    Exact(u8),
    Twice(u8, u8),
    Ge(u8),
    Compat(u8),
    Arbitrary(u8),
    Wild(u8),
}

use Spec::{Absent, Arbitrary, Compat, Exact, Ge, Twice, Wild};

#[derive(Debug, Clone)]
struct File {
    path: &'static str,
    /// `[base, ours, theirs]` per package, in [`PACKAGES`] order.
    specs: Vec<[Spec; 3]>,
    take_theirs: bool,
    conflicted: bool,
    style: u8,
}

type Texts = [String; 4];
/// Path, normalized package name, side.
type Row = (String, String, Option<MergeSide>);

impl File {
    fn taken(&self, package: usize) -> Spec {
        self.specs[package][if self.take_theirs { 2 } else { 1 }]
    }

    /// The requirement strings of one side (0 base, 1 ours, 2 theirs).
    fn requirements(&self, side: usize) -> Vec<String> {
        let spelling = PATHS.iter().position(|p| *p == self.path).unwrap() % 2;
        let mut out = Vec::new();
        for (specs, (_, names)) in self.specs.iter().zip(PACKAGES) {
            let name = names[spelling];
            let mut pin = |op: &str, version: &str| {
                out.push(match self.style {
                    1 => format!("{name}[extra]{op}{version}"),
                    2 => format!("{name} {op} {version}"),
                    _ => format!("{name}{op}{version}"),
                });
            };
            let version = |v: u8| VERSIONS[usize::from(v)];
            match specs[side] {
                Absent => (),
                Exact(v) => pin("==", version(v)),
                Twice(v, w) => {
                    pin("==", version(v));
                    pin("==", version(w));
                }
                Ge(v) => pin(">=", version(v)),
                Compat(v) => pin("~=", version(v)),
                Arbitrary(v) => pin("===", version(v)),
                Wild(v) => pin("==", &format!("1.{v}.*")),
            }
        }
        out
    }

    fn render(&self, side: usize) -> String {
        let reqs = self.requirements(side);
        if self.path.ends_with(".json") {
            let quoted: Vec<String> = reqs.iter().map(|r| format!("\"{r}\"")).collect();
            return format!(
                "{{\"domain\": \"x\", \"requirements\": [{}]}}\n",
                quoted.join(", ")
            );
        }
        if self.path.ends_with(".toml") {
            let lines: String = reqs.iter().map(|r| format!("    \"{r}\",\n")).collect();
            return format!("[project]\nname = \"x\"\ndependencies = [\n{lines}]\n");
        }
        let tail = match self.style {
            3 => "; python_version==\"3.9\"",
            4 => "  # note",
            _ => "",
        };
        let mut text = String::new();
        for (name, _) in &PACKAGES[..self.specs.len()] {
            text.push_str(&format!("# {name}==9.9.9\n"));
        }
        for req in reqs {
            text.push_str(&format!("{req}{tail}\n"));
        }
        text
    }

    /// Base, ours, theirs and merged.
    fn texts(&self) -> Texts {
        let [b, o, t] = [0, 1, 2].map(|side| self.render(side));
        let merged = if self.conflicted {
            format!("<<<<<<< ours\n{o}=======\n{t}>>>>>>> theirs\n")
        } else if self.take_theirs {
            t.clone()
        } else {
            o.clone()
        };
        [b, o, t, merged]
    }
}

/// A deviation from the package's shared row; `None` follows the row.
fn deviation() -> impl Strategy<Value = Option<Spec>> {
    let v = || 0u8..4;
    prop_oneof![
        40 => Just(None),
        1 => v().prop_map(|v| Some(Exact(v))),
        1 => Just(Some(Absent)),
        1 => (v(), v(), any::<bool>())
            .prop_map(|(v, w, same)| Some(Twice(v, if same { v } else { w }))),
        1 => v().prop_map(|v| Some(Ge(v))),
        1 => v().prop_map(|v| Some(Compat(v))),
        1 => v().prop_map(|v| Some(Arbitrary(v))),
        1 => v().prop_map(|v| Some(Wild(v))),
    ]
}

/// Files that mostly agree on each package on every side: independent random
/// versions would almost never do so.
fn files() -> impl Strategy<Value = Vec<File>> {
    let paths = subsequence(PATHS.to_vec(), 2..=4);
    let rows = prop::collection::vec([0u8..4, 0u8..4, 0u8..4], 1..=3);
    (paths, rows).prop_flat_map(|(paths, rows)| {
        let packages = rows.len();
        let file = (
            prop::collection::vec([deviation(), deviation(), deviation()], packages),
            any::<bool>(),
            prop::bool::weighted(0.1),
            0u8..5,
        );
        prop::collection::vec(file, paths.len()).prop_map(move |files| {
            files
                .into_iter()
                .zip(&paths)
                .map(|((specs, take_theirs, conflicted, style), path)| File {
                    path,
                    specs: specs
                        .iter()
                        .zip(&rows)
                        .map(|(d, row)| [0, 1, 2].map(|s| d[s].unwrap_or(Exact(row[s]))))
                        .collect(),
                    take_theirs,
                    conflicted,
                    style,
                })
                .collect()
        })
    })
}

/// What the rule says about one package over `files`.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// Fewer than two pinning files, one merged version, or no version in
    /// which two files shared the pin.
    Nothing,
    /// The merged versions differ, but a file pins the package twice.
    PinnedTwice,
    /// The merged versions differ, but so did those of an input version.
    AlreadyDiffered,
    Report(Vec<Row>),
}

fn model(files: &[&File], package: usize) -> Verdict {
    let group: Vec<(&File, u8)> = files
        .iter()
        .filter_map(|f| match f.taken(package) {
            Exact(v) => Some((*f, v)),
            _ => None,
        })
        .collect();
    let merged: BTreeSet<u8> = group.iter().map(|(_, v)| *v).collect();
    if merged.len() < 2 {
        return Verdict::Nothing;
    }
    let twice = |f: &File| f.specs[package].iter().any(|s| matches!(s, Twice(..)));
    if group.iter().any(|(f, _)| twice(f)) {
        return Verdict::PinnedTwice;
    }
    let sides: Vec<Vec<u8>> = (0..3)
        .map(|side| {
            group
                .iter()
                .filter_map(|(f, _)| match f.specs[package][side] {
                    Exact(v) => Some(v),
                    _ => None,
                })
                .collect()
        })
        .collect();
    if sides
        .iter()
        .any(|pins| pins.iter().collect::<BTreeSet<_>>().len() > 1)
    {
        return Verdict::AlreadyDiffered;
    }
    if sides.iter().all(|pins| pins.len() < 2) {
        return Verdict::Nothing;
    }
    Verdict::Report(
        group
            .iter()
            .map(|(f, _)| {
                let side = if f.take_theirs {
                    MergeSide::Theirs
                } else {
                    MergeSide::Ours
                };
                (
                    f.path.to_owned(),
                    PACKAGES[package].0.to_owned(),
                    Some(side),
                )
            })
            .collect(),
    )
}

/// The pin mismatches [`check_merge`] reports.
fn mismatches(files: &[(&str, Texts)]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind == FindingKind::PinMismatch);
    found
}

/// Sorted, with duplicates kept.
fn rows(found: Vec<Finding>) -> Vec<Row> {
    let mut rows: Vec<Row> = found
        .into_iter()
        .map(|f| (f.path.expect("a path"), f.symbol, f.side))
        .collect();
    rows.sort();
    rows
}

#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, usize>>);

impl Counts {
    fn hit_if(&self, hit: bool, name: &'static str) {
        *self.0.borrow_mut().entry(name).or_default() += usize::from(hit);
    }

    fn at_least(&self, floors: &[(&str, usize)]) {
        let counts = self.0.borrow();
        println!("{counts:?}");
        for (name, floor) in floors {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= *floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

#[test]
fn findings_match_model() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&files(), |files| {
            let packages = 0..files[0].specs.len();
            let all: Vec<&File> = files.iter().collect();
            let clean: Vec<&File> = files.iter().filter(|f| !f.conflicted).collect();
            let verdicts: Vec<Verdict> = packages.clone().map(|p| model(&clean, p)).collect();

            let any = |f: fn(&Verdict) -> bool| verdicts.iter().any(f);
            counts.hit_if(any(|v| matches!(v, Verdict::Report(_))), "reported");
            counts.hit_if(any(|v| *v == Verdict::AlreadyDiffered), "already differed");
            counts.hit_if(any(|v| *v == Verdict::PinnedTwice), "pinned twice");
            // Only the conflict markers keep these from being reported.
            let hidden = packages.clone().any(|p| {
                verdicts[p] == Verdict::Nothing && matches!(model(&all, p), Verdict::Report(_))
            });
            counts.hit_if(hidden, "conflicted");
            let takes = |shape: fn(Spec) -> bool| {
                clean
                    .iter()
                    .any(|f| packages.clone().any(|p| shape(f.taken(p))))
            };
            counts.hit_if(takes(|s| matches!(s, Ge(_))), ">=");
            counts.hit_if(takes(|s| matches!(s, Compat(_))), "~=");
            counts.hit_if(takes(|s| matches!(s, Arbitrary(_))), "===");
            counts.hit_if(takes(|s| matches!(s, Wild(_))), "wildcard");

            let mut want: Vec<Row> = verdicts
                .into_iter()
                .flat_map(|v| match v {
                    Verdict::Report(rows) => rows,
                    _ => Vec::new(),
                })
                .collect();
            want.sort();
            let texts: Vec<(&str, Texts)> = files.iter().map(|f| (f.path, f.texts())).collect();
            prop_assert_eq!(rows(mismatches(&texts)), want, "{:#?}", texts);
            Ok(())
        })
        .unwrap();
    counts.at_least(&[
        ("reported", 50),
        ("already differed", 10),
        ("pinned twice", 10),
        ("conflicted", 10),
        (">=", 10),
        ("~=", 10),
        ("===", 10),
        ("wildcard", 10),
    ]);
}

#[test]
fn silent_shapes() {
    let file = |path, specs, take_theirs, conflicted| File {
        path,
        specs: vec![specs],
        take_theirs,
        conflicted,
        style: 0,
    };
    let found = |specs, conflicted| {
        let pair = [
            file(PATHS[0], [Exact(0), Exact(1), Exact(2)], true, false),
            file(PATHS[2], specs, false, conflicted),
        ];
        rows(mismatches(&pair.map(|f| (f.path, f.texts()))))
    };
    let row = |path: &str, side| (path.to_owned(), "zeroconf".to_owned(), Some(side));
    assert_eq!(
        found([Exact(0), Exact(1), Exact(2)], false),
        [
            row(PATHS[2], MergeSide::Ours),
            row(PATHS[0], MergeSide::Theirs),
        ]
    );
    // The second file is merged to ours.
    let cases = [
        ("markers", [Exact(0), Exact(1), Exact(2)], true),
        (">=", [Exact(0), Ge(1), Exact(2)], false),
        ("~=", [Exact(0), Compat(1), Exact(2)], false),
        ("===", [Exact(0), Arbitrary(1), Exact(2)], false),
        ("wildcard", [Exact(0), Wild(1), Exact(2)], false),
        ("absent", [Exact(0), Absent, Exact(2)], false),
        ("equal twice", [Exact(0), Twice(1, 1), Exact(2)], false),
        ("different twice", [Exact(0), Twice(1, 3), Exact(2)], false),
        (
            "equal twice in base",
            [Twice(0, 0), Exact(1), Exact(2)],
            false,
        ),
        (
            "different twice in base",
            [Twice(0, 3), Exact(1), Exact(2)],
            false,
        ),
        (
            "equal twice in theirs",
            [Exact(0), Exact(1), Twice(2, 2)],
            false,
        ),
        (
            "different twice in theirs",
            [Exact(0), Exact(1), Twice(2, 3)],
            false,
        ),
        ("differed in base", [Exact(3), Exact(1), Exact(2)], false),
        ("differed in ours", [Exact(0), Exact(3), Exact(2)], false),
        ("differed in theirs", [Exact(0), Exact(1), Exact(3)], false),
    ];
    for (name, specs, conflicted) in cases {
        assert_eq!(found(specs, conflicted), [], "{name}");
    }
}

#[derive(Debug, Clone)]
enum Damage {
    None,
    Cut(Index),
    Insert(Index, String),
    Crlf,
}

impl Damage {
    fn apply(&self, text: &str) -> String {
        // Every char boundary, the end included.
        let at = |i: &Index| {
            let mut ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
            ends.push(text.len());
            *i.get(&ends)
        };
        match self {
            Damage::None => text.to_owned(),
            Damage::Cut(i) => text[..at(i)].to_owned(),
            Damage::Insert(i, garbage) => {
                let (head, tail) = text.split_at(at(i));
                format!("{head}{garbage}{tail}")
            }
            Damage::Crlf => text.replace('\n', "\r\n"),
        }
    }
}

fn damage() -> impl Strategy<Value = Damage> {
    let garbage = prop_oneof![
        4 => "[=!<>~*#;\"' .,a1é\\[\\]\n-]{0,40}",
        1 => select(vec!["\n<<<<<<< a\n", "\n=======\n", "\n>>>>>>> b\n"]).prop_map(str::to_owned),
    ];
    prop_oneof![
        2 => Just(Damage::None),
        1 => any::<Index>().prop_map(Damage::Cut),
        1 => (any::<Index>(), garbage).prop_map(|(i, g)| Damage::Insert(i, g)),
        1 => Just(Damage::Crlf),
    ]
}

fn has_markers(text: &str) -> bool {
    ["<<<<<<<", "=======", ">>>>>>>"]
        .iter()
        .any(|m| text.starts_with(m) || text.contains(&format!("\n{m}")))
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn damaged_inputs(
        files in files(),
        damages in prop::collection::vec([damage(), damage(), damage(), damage()], 4),
    ) {
        let texts: Vec<(&str, Texts)> = files
            .iter()
            .zip(&damages)
            .map(|(f, d)| {
                let texts = f.texts();
                (f.path, [0, 1, 2, 3].map(|i| d[i].apply(&texts[i])))
            })
            .collect();
        let mut seen = BTreeSet::new();
        for (path, symbol, _) in rows(mismatches(&texts)) {
            let input = texts.iter().find(|(p, _)| *p == path);
            prop_assert!(input.is_some(), "{path} is no input: {texts:#?}");
            prop_assert!(!has_markers(&input.unwrap().1[3]), "{path} has markers: {texts:#?}");
            prop_assert!(seen.insert((path, symbol)), "reported twice: {texts:#?}");
        }
    }
}
