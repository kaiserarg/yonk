//! Check lockfile mismatch findings against a simple model of what
//! `package.json` asks for and `package-lock.json` records and installs.
use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestRunner},
};
use serde_json::{json, Map, Value};
use std::{cell::RefCell, collections::BTreeMap};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};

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

const VERSIONS: &[&str] = &["1.0.0", "1.2.0", "1.5.0", "2.0.0", "2.3.0"];

/// Each spec and the `VERSIONS` it accepts, written by hand. `latest` is a
/// tag, so no version can be shown to violate it.
const SPECS: &[(&str, &[&str])] = &[
    ("1.0.0", &["1.0.0"]),
    ("1.2.0", &["1.2.0"]),
    ("^1.0.0", &["1.0.0", "1.2.0", "1.5.0"]),
    ("^1.2.0", &["1.2.0", "1.5.0"]),
    ("~1.2.0", &["1.2.0"]),
    ("^2.0.0", &["2.0.0", "2.3.0"]),
    ("*", VERSIONS),
    ("latest", VERSIONS),
];

const FIELDS: &[&str] = &[
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

fn required(field: &str) -> bool {
    matches!(field, "dependencies" | "devDependencies")
}

fn accepts(spec: &str, version: &str) -> bool {
    let (_, versions) = SPECS.iter().find(|(s, _)| *s == spec).unwrap();
    versions.contains(&version)
}

/// How often the generator reached each interesting shape.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, usize>>);

impl Counts {
    fn hit(&self, what: &'static str) {
        *self.0.borrow_mut().entry(what).or_default() += 1;
    }

    fn at_least(&self, min: usize, what: &[&str]) {
        let counts = self.0.borrow();
        for w in what {
            let n = counts.get(w).copied().unwrap_or(0);
            assert!(n >= min, "only {n} of `{w}`, want {min}: {counts:?}");
        }
    }
}

/// One package in one version of the pair: the manifest's spec, the root
/// entry's spec and the installed version.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Cell {
    want: Option<&'static str>,
    locked: Option<&'static str>,
    version: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Lacks(&'static str),
    LeftOver(&'static str),
    Differs(&'static str, &'static str),
    Installs(&'static str, &'static str),
    Missing(&'static str),
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Lacks(_) => "lacks",
            Kind::LeftOver(_) => "left over",
            Kind::Differs(..) => "differs",
            Kind::Installs(..) => "installs",
            Kind::Missing(_) => "missing install",
        }
    }

    /// What the message must start with: the lockfile entry and the problem.
    fn detail(self, field: &str, name: &str) -> String {
        let detail = match self {
            Kind::Lacks(want) => format!("lacks {field} `{name}`, which `{want}` "),
            Kind::LeftOver(locked) => format!("still records {field} `{name}` (`{locked}`)"),
            Kind::Differs(locked, want) => {
                format!("records {field} `{name}` as `{locked}`, but it is `{want}` ")
            }
            Kind::Installs(version, want) => {
                format!("installs `{name}` {version}, but {field} asks for `{want}` ")
            }
            Kind::Missing(want) => {
                return format!(
                    "packages[\"node_modules/{name}\"] is missing, but {field} asks for `{want}` "
                )
            }
        };
        format!("packages[\"\"] {detail}")
    }
}

/// The model. npm may leave out an optional or peer package, and a tag may
/// mean any package, so only a required range shows that one is missing.
fn mismatch(field: &str, cell: &Cell) -> Option<Kind> {
    match (cell.want, cell.locked) {
        (None, None) => None,
        (Some(want), None) => Some(Kind::Lacks(want)),
        (None, Some(locked)) => Some(Kind::LeftOver(locked)),
        (Some(want), Some(locked)) if want != locked => Some(Kind::Differs(locked, want)),
        (Some(want), Some(_)) => match cell.version {
            Some(v) => (!accepts(want, v)).then_some(Kind::Installs(v, want)),
            None => (required(field) && want != "latest").then_some(Kind::Missing(want)),
        },
    }
}

/// Package `i`; every other name is scoped.
fn name(i: usize) -> String {
    if i % 2 == 0 {
        format!("p{i}")
    } else {
        format!("@org/p{i}")
    }
}

#[derive(Debug, Clone, Copy)]
struct Layout {
    dir: &'static str,
    lock: &'static str,
    lock_version: u8,
    lock_first: bool,
}

fn layouts() -> impl Strategy<Value = Layout> {
    (
        select(&["", "web/"][..]),
        select(&["package-lock.json", "npm-shrinkwrap.json"][..]),
        2u8..4,
        any::<bool>(),
    )
        .prop_map(|(dir, lock, lock_version, lock_first)| Layout {
            dir,
            lock,
            lock_version,
            lock_first,
        })
}

/// A manifest and its lockfile.
#[derive(Debug, Clone)]
struct Files {
    manifest: String,
    lock: String,
}

type Rows = [(&'static str, Cell)];

fn insert(fields: &mut Map<String, Value>, field: &str, name: &str, spec: &str) {
    fields.entry(field).or_insert_with(|| json!({}))[name] = json!(spec);
}

/// Render the rows. A field without entries is left out. Lockfile version 1
/// has only the legacy `dependencies`, 3 only `packages` and 2 has both.
fn render(rows: &Rows, lock_version: u8) -> Files {
    let mut manifest = Map::new();
    let mut root = Map::new();
    let mut packages = Map::new();
    let mut legacy = Map::new();
    manifest.insert("name".into(), json!("app"));
    root.insert("name".into(), json!("app"));
    for (i, (field, cell)) in rows.iter().enumerate() {
        let name = name(i);
        if let Some(want) = cell.want {
            insert(&mut manifest, field, &name, want);
        }
        if let Some(locked) = cell.locked {
            insert(&mut root, field, &name, locked);
        }
        if let Some(version) = cell.version {
            packages.insert(format!("node_modules/{name}"), json!({"version": version}));
            legacy.insert(name, json!({"version": version}));
        }
    }
    packages.insert(String::new(), Value::Object(root));
    let mut lock = json!({"name": "app", "lockfileVersion": lock_version});
    if lock_version > 1 {
        lock["packages"] = Value::Object(packages);
    }
    if lock_version < 3 {
        lock["dependencies"] = Value::Object(legacy);
    }
    Files {
        manifest: serde_json::to_string_pretty(&Value::Object(manifest)).unwrap(),
        lock: serde_json::to_string_pretty(&lock).unwrap(),
    }
}

/// The lockfile findings of a merge, ordered by package name.
fn findings(layout: Layout, [base, ours, theirs, merged]: [&Files; 4]) -> Vec<Finding> {
    let (manifest_path, lock_path) = (
        format!("{}package.json", layout.dir),
        format!("{}{}", layout.dir, layout.lock),
    );
    let mut files = [
        FileVersions {
            path: &manifest_path,
            base: &base.manifest,
            ours: &ours.manifest,
            theirs: &theirs.manifest,
            merged: &merged.manifest,
        },
        FileVersions {
            path: &lock_path,
            base: &base.lock,
            ours: &ours.lock,
            theirs: &theirs.lock,
            merged: &merged.lock,
        },
    ];
    if layout.lock_first {
        files.reverse();
    }
    let mut found = check_merge(&files);
    found.retain(|f| f.kind == FindingKind::LockfileMismatch);
    found.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    for f in &found {
        assert_eq!(f.path.as_deref(), Some(lock_path.as_str()));
        assert!(f.message.contains(&manifest_path), "{}", f.message);
    }
    found
}

fn symbols(found: &[Finding]) -> Vec<&str> {
    found.iter().map(|f| f.symbol.as_str()).collect()
}

fn specs() -> impl Strategy<Value = &'static str> {
    select(SPECS).prop_map(|(spec, _)| spec)
}

/// A package both files agree on, installed at an accepted version.
fn installed() -> impl Strategy<Value = Cell> {
    (select(SPECS), any::<Index>()).prop_map(|((spec, versions), i)| Cell {
        want: Some(spec),
        locked: Some(spec),
        version: Some(i.get(versions)),
    })
}

/// A package both files agree on. npm may leave an optional or peer package
/// out, so those can lack the install.
fn agreed(field: &'static str) -> impl Strategy<Value = Cell> {
    (installed(), prop::bool::weighted(0.3)).prop_map(move |(mut cell, skipped)| {
        if skipped && !required(field) {
            cell.version = None;
        }
        cell
    })
}

/// A package the two files disagree on, in each of the five ways.
fn mismatched(field: &'static str) -> impl Strategy<Value = Cell> {
    (installed(), 0..5, specs(), select(VERSIONS))
        .prop_map(|(mut cell, how, spec, version)| {
            match how {
                0 => cell.want = None,
                1 => cell.locked = None,
                2 => cell.want = Some(spec),
                3 => cell.version = Some(version),
                _ => cell.version = None,
            }
            cell
        })
        .prop_filter("the files agree", move |cell| {
            mismatch(field, cell).is_some()
        })
}

/// What one side does to a package.
#[derive(Debug, Clone)]
enum Edit {
    Keep,
    Both(Cell),
    ManifestOnly(Option<&'static str>),
}

impl Edit {
    fn apply(&self, base: Cell) -> Cell {
        match *self {
            Edit::Keep => base,
            Edit::Both(cell) => cell,
            Edit::ManifestOnly(want) => Cell { want, ..base },
        }
    }
}

/// Add, bump or remove a package in both files.
fn edits_to_both(field: &'static str) -> impl Strategy<Value = Edit> {
    prop_oneof![
        3 => Just(Edit::Keep),
        3 => agreed(field).prop_map(Edit::Both),
        2 => Just(Edit::Both(Cell::default())),
    ]
}

fn edits(field: &'static str) -> impl Strategy<Value = Edit> {
    prop_oneof![
        5 => edits_to_both(field),
        2 => prop::option::weighted(0.7, specs()).prop_map(Edit::ManifestOnly),
    ]
}

/// One package in the base, ours, theirs and merged versions.
#[derive(Debug, Clone)]
struct Row {
    field: &'static str,
    cells: [Cell; 4],
}

fn rows() -> impl Strategy<Value = Vec<Row>> {
    let row = select(FIELDS).prop_flat_map(|field| {
        let base = prop_oneof![
            5 => agreed(field),
            1 => Just(Cell::default()),
            3 => mismatched(field),
        ];
        let pick = prop_oneof![
            4 => any::<bool>().prop_map(|side| [side; 3]),
            // Both specs from one side, the install from the other.
            6 => any::<bool>().prop_map(|side| [side, side, !side]),
            2 => any::<[bool; 3]>(),
        ];
        (base, edits(field), edits(field), pick).prop_map(move |(base, ours, theirs, pick)| {
            let (o, t) = (ours.apply(base), theirs.apply(base));
            let [want, locked, version] = pick.map(|theirs| if theirs { t } else { o });
            let merged = Cell {
                want: want.want,
                locked: locked.locked,
                version: version.version,
            };
            Row {
                field,
                cells: [base, o, t, merged],
            }
        })
    });
    prop::collection::vec(row, 1..7)
}

/// Packages that agree in base, edited in both files only and merged from
/// one side each.
fn agreeing_rows() -> impl Strategy<Value = Vec<Row>> {
    let row = select(FIELDS).prop_flat_map(|field| {
        (
            agreed(field),
            edits_to_both(field),
            edits_to_both(field),
            any::<bool>(),
        )
            .prop_map(move |(base, ours, theirs, pick)| {
                let (o, t) = (ours.apply(base), theirs.apply(base));
                Row {
                    field,
                    cells: [base, o, t, if pick { t } else { o }],
                }
            })
    });
    prop::collection::vec(row, 1..7)
}

fn column(rows: &[Row], i: usize) -> Vec<(&'static str, Cell)> {
    rows.iter().map(|r| (r.field, r.cells[i])).collect()
}

fn render_all(rows: &[Row], lock_version: u8) -> [Files; 4] {
    std::array::from_fn(|i| render(&column(rows, i), lock_version))
}

#[test]
fn findings_match_the_model() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&(rows(), layouts()), |(rows, layout)| {
            let mut expected = Vec::new();
            for (i, row) in rows.iter().enumerate() {
                let [base, _, _, merged] = &row.cells;
                if !required(row.field)
                    && merged.want.is_some()
                    && merged.want == merged.locked
                    && merged.version.is_none()
                {
                    counts.hit("optional or peer not installed");
                }
                match mismatch(row.field, merged) {
                    None => (),
                    same if same == mismatch(row.field, base) => counts.hit("already in base"),
                    Some(kind) => {
                        counts.hit(kind.label());
                        let name = name(i);
                        let detail = kind.detail(row.field, &name);
                        expected.push((name, detail));
                    }
                }
            }
            if rows
                .iter()
                .all(|r| mismatch(r.field, &r.cells[3]).is_none())
            {
                counts.hit("merged pair agrees");
            }
            expected.sort();
            let [b, o, t, m] = &render_all(&rows, layout.lock_version);
            let found = findings(layout, [b, o, t, m]);
            let names: Vec<&str> = expected.iter().map(|(name, _)| name.as_str()).collect();
            prop_assert_eq!(symbols(&found), names, "{:?}", &found);
            for (f, (_, start)) in found.iter().zip(&expected) {
                prop_assert!(f.message.starts_with(start), "{}\n{}", f.message, start);
            }
            prop_assert_eq!(findings(layout, [b, t, o, m]), found);
            Ok(())
        })
        .unwrap();
    counts.at_least(
        10,
        &[
            "lacks",
            "left over",
            "differs",
            "installs",
            "missing install",
            "already in base",
            "merged pair agrees",
            "optional or peer not installed",
        ],
    );
}

#[test]
fn agreeing_pairs_are_clean() {
    let counts = Counts::default();
    let strategy = (
        agreeing_rows(),
        layouts(),
        select(FIELDS),
        any::<Index>(),
        specs(),
    );
    TestRunner::new(config())
        .run(&strategy, |(rows, layout, field, at, spec)| {
            let [b, o, t, m] = &render_all(&rows, layout.lock_version);
            prop_assert_eq!(findings(layout, [b, o, t, m]), vec![]);

            // Now break the root entry for one package at a time.
            let merged = column(&rows, 3);
            let check = |what, broken: &Rows, i| {
                counts.hit(what);
                let broken = render(broken, layout.lock_version);
                let found = findings(layout, [b, o, t, &broken]);
                prop_assert_eq!(symbols(&found), vec![name(i)], "{}", what);
                Ok(())
            };
            let mut added = merged.clone();
            added.push((
                field,
                Cell {
                    locked: Some(spec),
                    ..Cell::default()
                },
            ));
            check("added", &added, merged.len())?;
            let present: Vec<usize> = (0..merged.len())
                .filter(|&i| merged[i].1.locked.is_some())
                .collect();
            if !present.is_empty() {
                let i = *at.get(&present);
                let mut broken = merged.clone();
                broken[i].1.locked = None;
                check("removed", &broken, i)?;
                if merged[i].1.locked != Some(spec) {
                    broken[i].1.locked = Some(spec);
                    check("changed", &broken, i)?;
                }
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(100, &["added", "removed", "changed"]);
}

#[test]
fn base_mismatch_is_not_reported() {
    let counts = Counts::default();
    let strategy = (
        select(FIELDS).prop_flat_map(|field| (Just(field), mismatched(field))),
        agreeing_rows(),
        layouts(),
        specs(),
    );
    TestRunner::new(config())
        .run(&strategy, |((field, bad), mut rows, layout, third)| {
            rows.push(Row {
                field,
                cells: [bad; 4],
            });
            let [b, o, t, m] = &render_all(&rows, layout.lock_version);
            counts.hit(mismatch(field, &bad).unwrap().label());
            prop_assert_eq!(findings(layout, [b, o, t, m]), vec![]);

            // The same package, mismatched in a new way, is the merge's.
            if bad.want != Some(third) && bad.locked != Some(third) {
                counts.hit("third spec");
                let last = rows.len() - 1;
                rows[last].cells[3].want = Some(third);
                let merged = render(&column(&rows, 3), layout.lock_version);
                let found = findings(layout, [b, o, t, &merged]);
                prop_assert_eq!(symbols(&found), vec![name(last)]);
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(
        20,
        &[
            "lacks",
            "left over",
            "differs",
            "installs",
            "missing install",
            "third spec",
        ],
    );
}

/// With every install gone, each format reports exactly the required
/// packages, never an optional or peer one.
#[test]
fn missing_optional_and_peer_installs() {
    let counts = Counts::default();
    // A tag may mean any package, so its install is never missed.
    let ranges = installed().prop_filter("a tag", |c| c.want != Some("latest"));
    let strategy = (
        prop::collection::vec((select(FIELDS), ranges), 1..7),
        layouts(),
    );
    TestRunner::new(config())
        .run(&strategy, |(rows, layout)| {
            let bare: Vec<_> = rows
                .iter()
                .map(|&(field, cell)| {
                    (
                        field,
                        Cell {
                            version: None,
                            ..cell
                        },
                    )
                })
                .collect();
            let names = |want_required: bool| -> Vec<String> {
                let mut names: Vec<String> = (0..rows.len())
                    .filter(|&i| required(rows[i].0) == want_required)
                    .map(name)
                    .collect();
                names.sort();
                names
            };
            if !names(false).is_empty() {
                counts.hit("optional or peer");
            }
            if !names(true).is_empty() {
                counts.hit("required");
            }
            for version in [1, layout.lock_version] {
                let (b, m) = (render(&rows, version), render(&bare, version));
                let found = findings(layout, [&b, &b, &m, &m]);
                prop_assert_eq!(symbols(&found), names(true), "version {}", version);
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(100, &["optional or peer", "required"]);
}

/// `text` with the value at JSON pointer `at` replaced.
fn with_value(text: &str, at: &str, value: Value) -> String {
    let mut doc: Value = serde_json::from_str(text).unwrap();
    *doc.pointer_mut(at).unwrap() = value;
    doc.to_string()
}

fn cut(text: &str, at: &Index) -> usize {
    let starts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    *at.get(&starts)
}

fn damaged(text: &str, garbage: &str, at: &Index) -> Vec<String> {
    let mut noisy = text.to_owned();
    noisy.insert_str(cut(text, at), garbage);
    let noisy_prefix = noisy[..cut(&noisy, at)].to_owned();
    vec![
        text[..cut(text, at)].to_owned(),
        noisy,
        noisy_prefix,
        String::new(),
        "[]".to_owned(),
        "null".to_owned(),
    ]
}

#[test]
fn damaged_inputs_never_panic() {
    let garbage = "[\\[\\]{}\",:0-9a\\\\é🚀\\n ]{1,24}";
    let strategy = (layouts(), garbage, any::<Index>());
    TestRunner::new(config())
        .run(&strategy, |(layout, garbage, at)| {
            // The merge leaves the lockfile at `^1.0.0`, so the intact pair
            // has a finding.
            let cell = Cell {
                want: Some("^1.0.0"),
                locked: Some("^1.0.0"),
                version: Some("1.2.0"),
            };
            let bumped = Cell {
                want: Some("^2.0.0"),
                ..cell
            };
            let base = render(&[("dependencies", cell)], layout.lock_version);
            let merged = render(&[("dependencies", bumped)], layout.lock_version);
            let run = |base: &Files, merged: &Files| findings(layout, [base, base, merged, merged]);
            let intact = run(&base, &merged);
            prop_assert_eq!(symbols(&intact), vec!["p0"]);

            // A strict prefix of a JSON object never parses: no findings.
            let short = Files {
                lock: merged.lock[..cut(&merged.lock, &at)].to_owned(),
                ..merged.clone()
            };
            prop_assert_eq!(run(&base, &short), vec![]);
            let short = Files {
                manifest: merged.manifest[..cut(&merged.manifest, &at)].to_owned(),
                ..merged.clone()
            };
            prop_assert_eq!(run(&base, &short), vec![]);

            let mut manifests = damaged(&merged.manifest, &garbage, &at);
            for (path, value) in [
                ("/dependencies", json!([])),
                ("/dependencies", json!(null)),
                ("/dependencies/p0", json!(5)),
            ] {
                manifests.push(with_value(&merged.manifest, path, value));
            }
            for manifest in manifests {
                let bad = Files {
                    manifest,
                    ..merged.clone()
                };
                let _ = run(&bad, &merged);
                let _ = run(&base, &bad);
            }

            let mut locks = damaged(&merged.lock, &garbage, &at);
            for (path, value) in [
                ("/packages", json!(5)),
                ("/packages/", json!("x")),
                ("/packages//dependencies", json!([])),
                ("/packages//dependencies/p0", json!(5)),
                ("/packages/node_modules~1p0", json!([])),
                ("/packages/node_modules~1p0/version", json!(7)),
                ("/lockfileVersion", json!("3")),
            ] {
                locks.push(with_value(&merged.lock, path, value));
            }
            for lock in locks {
                // The manifest that agrees with the lockfile reaches the
                // installed version, the bumped one the recorded spec.
                for manifest in [&base.manifest, &merged.manifest] {
                    let bad = Files {
                        lock: lock.clone(),
                        manifest: manifest.clone(),
                    };
                    let _ = run(&bad, &merged);
                    let _ = run(&base, &bad);
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn odd_specs_and_versions_never_panic() {
    let counts = Counts::default();
    let text = || {
        prop_oneof![
            3 => "[0-9xX*.^~<>=| v+-]{0,16}",
            3 => "(\\^|~|<=?|>=?|=|v)?[0-9]{1,2}(\\.([0-9]|x|\\*)){0,2}(-[0-9a-z]{1,3})?",
            1 => Just("18446744073709551615.0.0".to_owned()),
            1 => Just("^9007199254740991.0.0".to_owned()),
        ]
    };
    let versions = prop_oneof![1 => text(), 1 => select(VERSIONS).prop_map(str::to_owned)];
    TestRunner::new(config())
        .run(&(layouts(), text(), versions), |(layout, spec, version)| {
            let files = |spec: &str, version: &str| Files {
                manifest: json!({"dependencies": {"p0": spec}}).to_string(),
                lock: json!({
                    "lockfileVersion": layout.lock_version,
                    "packages": {
                        "": {"dependencies": {"p0": spec}},
                        "node_modules/p0": {"version": version},
                    },
                })
                .to_string(),
            };
            let base = files("1.0.0", "1.0.0");
            let merged = files(&spec, &version);
            let found = findings(layout, [&base, &base, &merged, &merged]);
            // The recorded spec is the manifest's, so only the range
            // comparison can report anything.
            for f in &found {
                counts.hit("version outside the range");
                prop_assert!(f.message.contains("installs `p0`"), "{}", f);
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(20, &["version outside the range"]);
}
