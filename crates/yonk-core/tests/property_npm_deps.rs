//! Imports of packages the merged `package.json` lost (`checks/npm_deps.rs`),
//! through `check_merge`, against an oracle written from the module's rule.
use proptest::{
    prelude::*,
    sample::{select, subsequence},
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::collections::{BTreeMap, BTreeSet};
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

// Versions of a file, as indexes: base, ours, theirs, merged.
const BASE: usize = 0;
const MERGED: usize = 3;
const SIDES: [(MergeSide, usize, usize); 2] = [(MergeSide::Ours, 1, 2), (MergeSide::Theirs, 2, 1)];

const PACKAGES: [&str; 3] = ["lodash", "rxjs", "@org/pkg"];
const PROVIDERS: [&str; 6] = [
    "lodash",
    "rxjs",
    "@org/pkg",
    "@types/lodash",
    "@types/rxjs",
    "@types/org__pkg",
];
const SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];
const NESTED: &str = "packages/a";
const SCRIPTS: [&str; 4] = [
    "src/x.ts",
    "packages/a/src/y.ts",
    "packages/a/z.tsx",
    "packages/b/w.js",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    /// Valid in JavaScript and TypeScript.
    Runtime,
    /// TypeScript syntax that may still load the module.
    TsRuntime,
    /// TypeScript only, always erased: `@types/p` is enough.
    TypeOnly,
}
use Class::*;

type Form = (&'static str, Class);

/// `$` is the binding, `%` the specifier. `export type * from` is left out:
/// the grammar does not parse it.
const FORMS: [Form; 15] = [
    ("import $ from '%'", Runtime),
    ("import * as $ from '%'", Runtime),
    ("import { x as $ } from \"%\"", Runtime),
    ("import '%'", Runtime),
    ("export { x as $ } from '%'", Runtime),
    ("export * from '%'", Runtime),
    ("const $ = require('%')", Runtime),
    ("const $ = import('%')", Runtime),
    ("const $ = require(/* c */ '%')", Runtime),
    (
        "const $ = import(/* webpackChunkName: \"x\" */ '%')",
        Runtime,
    ),
    ("import { type T as $ } from '%'", TsRuntime),
    ("import $ = require('%')", TsRuntime),
    ("import type { T as $ } from '%'", TypeOnly),
    ("export type { T as $ } from '%'", TypeOnly),
    ("import type $ = require('%')", TypeOnly),
];

/// Specifiers that name no package, though they contain a package's name.
const NON_PACKAGES: [&str; 5] = ["./", "../", "/", "#", "node:"];

#[derive(Clone, Debug)]
struct Item {
    form: Form,
    specifier: String,
    package: Option<&'static str>,
    present: [bool; 4],
}

#[derive(Clone, Debug)]
struct Script {
    path: &'static str,
    items: Vec<Item>,
}

#[derive(Clone, Copy, Debug)]
enum Damage {
    Markers,
    Cut(usize),
}

type Deps = BTreeMap<&'static str, usize>;

#[derive(Clone, Debug)]
enum Text {
    Absent,
    Deps(Deps),
    Broken(Deps, Damage),
}

#[derive(Clone, Debug)]
struct Manifest {
    dir: &'static str,
    versions: [Text; 4],
}

#[derive(Clone, Debug)]
struct Case {
    manifests: Vec<Manifest>,
    scripts: Vec<Script>,
}

type File = (String, [String; 4]);

impl Text {
    fn declares(&self, provider: &str) -> bool {
        matches!(self, Text::Deps(d) if d.contains_key(provider))
    }

    fn broken(&self) -> bool {
        matches!(self, Text::Broken(..))
    }

    fn render(&self) -> String {
        let json = |deps: &Deps| {
            let mut sections: BTreeMap<&str, BTreeMap<&str, &str>> = BTreeMap::new();
            for (name, section) in deps {
                sections
                    .entry(SECTIONS[*section])
                    .or_default()
                    .insert(name, "^1.0.0");
            }
            if sections.is_empty() {
                sections.insert(SECTIONS[0], BTreeMap::new());
            }
            serde_json::to_string_pretty(&sections).unwrap()
        };
        match self {
            Text::Absent => String::new(),
            Text::Deps(deps) => json(deps) + "\n",
            Text::Broken(deps, Damage::Markers) => {
                let json = json(deps);
                format!("<<<<<<< ours\n{json}\n=======\n{json}\n>>>>>>> theirs\n")
            }
            Text::Broken(deps, Damage::Cut(at)) => {
                let json = json(deps);
                json[..1 + at % (json.len() - 1)].to_string()
            }
        }
    }
}

impl Manifest {
    fn path(&self) -> String {
        match self.dir {
            "" => "package.json".into(),
            dir => format!("{dir}/package.json"),
        }
    }

    fn governs(&self, script: &str) -> bool {
        self.dir.is_empty() || script.starts_with(&format!("{}/", self.dir))
    }
}

impl Script {
    fn render(&self, version: usize) -> String {
        let mut out = String::from("const keep = 1;\n");
        for (i, item) in self.items.iter().enumerate() {
            if item.present[version] {
                let line = item.form.0.replace('$', &format!("b{i}"));
                out.push_str(&line.replace('%', &item.specifier));
                out.push_str(";\n");
            }
        }
        out
    }
}

impl Case {
    fn files(&self) -> Vec<File> {
        let manifests = self
            .manifests
            .iter()
            .map(|m| (m.path(), m.versions.each_ref().map(Text::render)));
        let scripts = self
            .scripts
            .iter()
            .map(|s| (s.path.to_string(), std::array::from_fn(|v| s.render(v))));
        manifests.chain(scripts).collect()
    }
}

/// Every finding about a package of the pool. The bindings are `b0`, `b1`,
/// .., so findings of the other checks never carry such a symbol.
fn findings(files: &[File]) -> Vec<Finding> {
    let versions: Vec<_> = files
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
    found.retain(|f| {
        f.kind == FindingKind::BrokenReference && PACKAGES.contains(&f.symbol.as_str())
    });
    found
}

/// Script, package, side that added the import, side blamed.
type Key = (String, String, MergeSide, Option<MergeSide>);

fn key(f: &Finding) -> Key {
    let added = [
        ("ours added", MergeSide::Ours),
        ("theirs added", MergeSide::Theirs),
    ];
    let (_, side) = added
        .into_iter()
        .find(|(words, _)| f.message.contains(words))
        .expect("the message names the side that added the import");
    let path = f.path.clone().expect("the finding has a path");
    (path, f.symbol.clone(), side, f.side)
}

/// How a script's governing manifests are read.
#[derive(Clone, Copy, PartialEq)]
enum Rule {
    /// The documented rule.
    Real,
    /// A merged manifest that does not parse declares nothing.
    BrokenDeclaresNothing,
    /// Only the nearest manifest counts.
    NearestOnly,
}

/// The findings the module doc asks for, with whether the import is type-only.
fn expected(case: &Case, script: &Script, rule: Rule) -> BTreeSet<(Key, bool)> {
    let mut governing: Vec<_> = case
        .manifests
        .iter()
        .filter(|m| m.governs(script.path))
        .collect();
    if rule == Rule::NearestOnly {
        let nearest = governing.iter().map(|m| m.dir.len()).max();
        governing.retain(|m| Some(m.dir.len()) == nearest);
    }
    let mut out = BTreeSet::new();
    if rule != Rule::BrokenDeclaresNothing && governing.iter().any(|m| m.versions[MERGED].broken())
    {
        return out;
    }
    let declared = |v: usize, p: &str| governing.iter().any(|m| m.versions[v].declares(p));
    for (package, types) in PACKAGES.into_iter().zip(&PROVIDERS[3..]) {
        for type_only in [false, true] {
            let count = |v: usize| {
                script
                    .items
                    .iter()
                    .filter(|i| i.package == Some(package) && i.present[v])
                    .filter(|i| (i.form.1 == TypeOnly) == type_only)
                    .count()
            };
            let mut providers = vec![package];
            if type_only {
                providers.push(types);
            }
            let any = |v: usize| providers.iter().any(|p| declared(v, p));
            for (side, y, x) in SIDES {
                let added_and_kept = count(y) > count(BASE) && count(MERGED) > count(x);
                if !added_and_kept || !any(y) || any(MERGED) {
                    continue;
                }
                let removed = providers
                    .iter()
                    .any(|p| declared(y, p) && declared(BASE, p))
                    && !any(x)
                    && !governing.iter().any(|m| m.versions[x].broken());
                let blamed = removed.then_some(SIDES[x - 1].0);
                let key = (script.path.to_string(), package.to_string(), side, blamed);
                out.insert((key, type_only));
            }
        }
    }
    out
}

fn forms(path: &str) -> Vec<Form> {
    let js = path.ends_with(".js");
    FORMS
        .into_iter()
        .filter(|(_, class)| !js || *class == Runtime)
        .collect()
}

fn item(path: &'static str) -> impl Strategy<Value = Item> {
    let form = prop_oneof![
        2 => select(forms(path)),
        1 => select(forms(path)).prop_map(move |f| match path.ends_with(".js") {
            true => f,
            false => FORMS[12 + f.0.len() % 3],
        }),
    ];
    let specifier = select(&PACKAGES[..]).prop_flat_map(|p| {
        prop_oneof![
            4 => Just((p.to_string(), Some(p))),
            2 => Just((format!("{p}/sub"), Some(p))),
            1 => select(&NON_PACKAGES[..]).prop_map(move |pre| (format!("{pre}{p}"), None)),
        ]
    });
    let present = prop_oneof![
        4 => Just([false, true, false, true]),
        4 => Just([false, false, true, true]),
        1 => Just([false, true, false, false]),
        1 => Just([false, false, true, false]),
        1 => Just([false, true, true, true]),
        1 => Just([true; 4]),
        1 => any::<[bool; 4]>(),
    ];
    (form, specifier, present).prop_map(|(form, (specifier, package), present)| Item {
        form,
        specifier,
        package,
        present,
    })
}

fn script(path: &'static str) -> impl Strategy<Value = Script> {
    prop::collection::vec(item(path), 1..7).prop_map(move |items| Script { path, items })
}

fn manifest(dir: &'static str) -> impl Strategy<Value = Manifest> {
    let present = prop_oneof![
        4 => Just([true, true, false, false]),
        4 => Just([true, false, true, false]),
        2 => Just([false, true, false, false]),
        2 => Just([false, false, true, false]),
        1 => Just([true, true, true, false]),
        2 => Just([true; 4]),
        1 => any::<[bool; 4]>(),
    ];
    let damage = prop_oneof![Just(Damage::Markers), any::<usize>().prop_map(Damage::Cut)];
    // `None` deletes the file in that version.
    let special = prop_oneof![
        6 => Just(None),
        1 => (0usize..4, Just(None)).prop_map(Some),
        2 => (select(vec![0, 1, 2, MERGED, MERGED]), damage.prop_map(Some)).prop_map(Some),
    ];
    let rows = prop::collection::vec(
        (
            select(&PROVIDERS[..]),
            present,
            prop::array::uniform4(0usize..4),
        ),
        1..6,
    );
    (rows, special).prop_map(move |(rows, special)| {
        let mut versions = std::array::from_fn(|v| {
            let rows = rows.iter().filter(|(_, present, _)| present[v]);
            Text::Deps(rows.map(|(p, _, sections)| (*p, sections[v])).collect())
        });
        if let Some((v, damage)) = special {
            versions[v] = match (&versions[v], damage) {
                (Text::Deps(deps), Some(damage)) => Text::Broken(deps.clone(), damage),
                _ => Text::Absent,
            };
        }
        Manifest { dir, versions }
    })
}

fn cases() -> impl Strategy<Value = Case> {
    let scripts = subsequence(&SCRIPTS[..], 1..4)
        .prop_flat_map(|paths| paths.into_iter().map(script).collect::<Vec<_>>());
    (manifest(""), prop::option::of(manifest(NESTED)), scripts).prop_map(
        |(root, nested, scripts)| Case {
            manifests: std::iter::once(root).chain(nested).collect(),
            scripts,
        },
    )
}

/// One import that must be reported: `side` added it and the nested manifest
/// (which governs the script) lost its package.
fn certain() -> impl Strategy<Value = (Case, &'static str)> {
    (
        select(&SCRIPTS[1..3]),
        select(&FORMS[..]),
        0..PACKAGES.len(),
        any::<bool>(),
        any::<bool>(),
        prop::array::uniform4(0usize..4),
        any::<bool>(),
    )
        .prop_map(|(path, form, p, ours, in_base, sections, types)| {
            let package = PACKAGES[p];
            let provider = match form.1 {
                TypeOnly if types => PROVIDERS[p + 3],
                _ => package,
            };
            let present = [false, ours, !ours, true];
            let nested = std::array::from_fn(|v| {
                let has = (v == BASE && in_base) || (v != MERGED && present[v]);
                Text::Deps(has.then_some((provider, sections[v])).into_iter().collect())
            });
            let root = std::array::from_fn(|_| Text::Deps(Deps::new()));
            let case = Case {
                manifests: vec![
                    Manifest {
                        dir: "",
                        versions: root,
                    },
                    Manifest {
                        dir: NESTED,
                        versions: nested,
                    },
                ],
                scripts: vec![Script {
                    path,
                    items: vec![Item {
                        form,
                        specifier: package.to_string(),
                        package: Some(package),
                        present,
                    }],
                }],
            };
            (case, provider)
        })
}

/// `ours` and `theirs` exchanged in a message.
fn swap_words(message: &str) -> String {
    message
        .replace("ours", "\0")
        .replace("theirs", "ours")
        .replace('\0', "theirs")
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn reports_exactly_the_lost_declarations(case in cases()) {
        let files = case.files();
        let found = findings(&files);
        let want: BTreeSet<_> = case
            .scripts
            .iter()
            .flat_map(|s| expected(&case, s, Rule::Real))
            .collect();
        let got: BTreeSet<Key> = found.iter().map(key).collect();
        let want_keys: BTreeSet<Key> = want.iter().map(|(k, _)| k.clone()).collect();
        prop_assert_eq!(&got, &want_keys, "{:#?}\n{:#?}", files, found);
        // A runtime and a type-only import of one package may each give one.
        for (path, package, added, _) in &got {
            let same = |k: &Key| (&k.0, &k.1, &k.2) == (path, package, added);
            let reported = found.iter().filter(|f| same(&key(f))).count();
            let classes = want.iter().filter(|(k, _)| same(k)).count();
            prop_assert!(reported <= classes, "{:#?}\n{:#?}", files, found);
        }
    }

    #[test]
    fn never_reports_non_packages_or_governed(
        (case, provider) in certain(),
        section in 0usize..4,
        cut in any::<usize>(),
    ) {
        let found = findings(&case.files());
        prop_assert_eq!(found.len(), 1, "{:#?}\n{:#?}", case.files(), found);

        let mut quiet = Vec::new();
        for prefix in NON_PACKAGES {
            let mut c = case.clone();
            c.scripts[0].items[0].specifier.insert_str(0, prefix);
            quiet.push(c);
        }
        let mut parent = case.clone();
        parent.manifests[0].versions[MERGED] = Text::Deps([(provider, section)].into());
        quiet.push(parent);
        for manifest in 0..2 {
            for damage in [Damage::Markers, Damage::Cut(cut)] {
                let mut c = case.clone();
                c.manifests[manifest].versions[MERGED] = Text::Broken(Deps::new(), damage);
                quiet.push(c);
            }
        }
        for c in quiet {
            let found = findings(&c.files());
            prop_assert!(found.is_empty(), "{:#?}\n{:#?}", c.files(), found);
        }
    }

    #[test]
    fn swapping_sides_swaps_findings(case in cases()) {
        let files = case.files();
        let mut swapped = files.clone();
        for (_, versions) in &mut swapped {
            versions.swap(1, 2);
        }
        let mut want = findings(&files);
        for f in &mut want {
            f.message = swap_words(&f.message);
            f.side = f.side.map(|s| match s {
                MergeSide::Ours => MergeSide::Theirs,
                MergeSide::Theirs => MergeSide::Ours,
            });
        }
        want.sort();
        let mut got = findings(&swapped);
        got.sort();
        prop_assert_eq!(got, want, "{:#?}", files);
    }

    #[test]
    fn damaged_inputs(
        case in cases(),
        index in any::<usize>(),
        garbage in prop::collection::vec(
            select(vec!["'", "\"", "`", "{", "}", "(", "\\", "é", "\r\n", "<<<<<<<", "/*", "@", "\0"]),
            1..8,
        ),
    ) {
        let files = case.files();
        for (file, version) in (0..files.len()).flat_map(|f| (0..4).map(move |v| (f, v))) {
            let text = &files[file].1[version];
            let mut noisy = text.clone();
            noisy.insert_str(index % (text.len() + 1), &garbage.concat());
            let mut at = index % (noisy.len() + 1);
            while !noisy.is_char_boundary(at) {
                at -= 1;
            }
            let cut = noisy[..at].to_string();
            for bad in [noisy, cut] {
                let mut damaged = files.clone();
                damaged[file].1[version] = bad;
                findings(&damaged);
            }
        }
    }
}

/// The properties above hold vacuously if nothing is ever reported, so count
/// what the generator reaches.
#[test]
fn generator_reaches_the_check() {
    let mut runner = TestRunner::new(config());
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..256 {
        let case = cases().new_tree(&mut runner).unwrap().current();
        let found = findings(&case.files());
        let expects = |rule: Rule| {
            case.scripts
                .iter()
                .map(|s| expected(&case, s, rule))
                .collect::<Vec<_>>()
        };
        let real = expects(Rule::Real);
        let suppressed = [Rule::BrokenDeclaresNothing, Rule::NearestOnly]
            .into_iter()
            .any(|rule| {
                expects(rule)
                    .iter()
                    .zip(&real)
                    .any(|(l, r)| !l.is_subset(r))
            });
        let in_path = |part: &str| {
            found
                .iter()
                .any(|f| f.path.as_deref().is_some_and(|p| p.contains(part)))
        };
        for (what, reached) in [
            ("finding", !found.is_empty()),
            ("removed", found.iter().any(|f| f.side.is_some())),
            ("dropped", found.iter().any(|f| f.side.is_none())),
            ("type-only", real.iter().flatten().any(|(_, t)| *t)),
            ("nested", case.manifests.len() == 2 && in_path(NESTED)),
            ("js", in_path(".js")),
            ("suppressed", suppressed),
        ] {
            *counts.entry(what).or_default() += usize::from(reached);
        }
    }
    println!("{counts:?}");
    for (what, least) in [
        ("finding", 60),
        ("removed", 10),
        ("dropped", 10),
        ("type-only", 10),
        ("nested", 10),
        ("js", 10),
        ("suppressed", 20),
    ] {
        assert!(counts[what] >= least, "{what} < {least}: {counts:?}");
    }
}
