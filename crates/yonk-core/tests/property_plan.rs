//! Check `yonk plan` against an independent overlap oracle: two tasks that
//! touch the same code must never share a parallel group. Bead yonk-0osav.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use yonk_core::plan::{parse_tasks, plan, EntityIndex, Footprint, Plan, Task};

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

type Source = (&'static str, &'static str);

const SOURCES: &[Source] = &[
    (
        "src/shapes.ts",
        "export function area(r: number) {\n  return r * r;\n}\n\nexport function perimeter(r: number) {\n  return 2 * r;\n}\n",
    ),
    (
        "src/circle.ts",
        "export class Circle {\n  grow() {\n    return 1;\n  }\n  area() {\n    return 2;\n  }\n}\n",
    ),
    (
        "app/geo.py",
        "def area(r):\n    return r\n\n\ndef load(path):\n    return path\n",
    ),
    (
        "src/point.rs",
        "use std::fmt;\n\nstruct Point;\n\nimpl fmt::Display for Point {\n    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {\n        Ok(())\n    }\n}\n",
    ),
    ("src2/x.ts", "export function other() {\n  return 3;\n}\n"),
    ("bad.py", "def (:\n"),
];

/// `(spelling, canonical path)`.
const PATHS: &[(&str, &str)] = &[
    ("src", "src"),
    ("src/", "src"),
    ("src2", "src2"),
    (".", ""),
    ("docs/a.md", "docs/a.md"),
    ("app/geo.py", "app/geo.py"),
    ("src/point.rs", "src/point.rs"),
    ("src/shapes.ts", "src/shapes.ts"),
    ("./src//shapes.ts", "src/shapes.ts"),
    ("src\\shapes.ts", "src/shapes.ts"),
    ("app/../src/shapes.ts", "src/shapes.ts"),
];

/// What a symbol does when no chosen source defines it.
#[derive(Debug, Clone, Copy)]
enum Missing {
    /// It is listed in `unresolved` under this name.
    Unresolved(&'static str),
    /// It is pinned, so the task touches this file.
    Touches(&'static str),
}
use Missing::{Touches, Unresolved};

/// `(spelling, entities it may name, what happens when none exists)`.
type Symbol = (&'static str, &'static [&'static str], Missing);

const SYMBOLS: &[Symbol] = &[
    (
        "area",
        &[
            "src/shapes.ts::area",
            "src/circle.ts::Circle.area",
            "app/geo.py::area",
        ],
        Unresolved("area"),
    ),
    (
        "perimeter",
        &["src/shapes.ts::perimeter"],
        Unresolved("perimeter"),
    ),
    ("Circle", &["src/circle.ts::Circle"], Unresolved("Circle")),
    (
        "Circle.grow",
        &["src/circle.ts::Circle.grow"],
        Unresolved("Circle.grow"),
    ),
    (
        "grow()",
        &["src/circle.ts::Circle.grow"],
        Unresolved("grow"),
    ),
    (
        "fmt",
        &["src/point.rs::fmt::Display for Point.fmt"],
        Unresolved("fmt"),
    ),
    (
        "src/shapes.ts::perimeter",
        &["src/shapes.ts::perimeter"],
        Touches("src/shapes.ts"),
    ),
    ("src/shapes.ts::volume", &[], Touches("src/shapes.ts")),
    ("newThing", &[], Unresolved("newThing")),
    ("otherThing", &[], Unresolved("otherThing")),
    (
        "src/point.rs::fmt::Display for Point.fmt",
        &["src/point.rs::fmt::Display for Point.fmt"],
        Touches("src/point.rs"),
    ),
];

/// The symbols before this one hold no space. A markdown list splits at spaces
/// and a title hint can't hold one, so only JSON can spell the last symbol.
const SPACED: usize = SYMBOLS.len() - 1;

/// One task as indices into the pools, so the tests know what it means.
#[derive(Debug, Clone)]
struct Spec {
    paths: Vec<usize>,
    symbols: Vec<usize>,
    /// A backticked word in the title.
    hint: Option<Hint>,
}

#[derive(Debug, Clone, Copy)]
enum Hint {
    Path(&'static str),
    Symbol(usize),
}

impl Spec {
    /// The task, without an id.
    fn task(&self, n: usize) -> Task {
        let title = match self.hint {
            None => format!("Task {n}"),
            Some(Hint::Path(p)) => format!("Task {n} in `{p}`"),
            Some(Hint::Symbol(s)) => format!("Task {n} on `{}`", SYMBOLS[s].0),
        };
        Task {
            id: String::new(),
            title,
            paths: self.paths.iter().map(|&p| PATHS[p].0.into()).collect(),
            symbols: self.symbols.iter().map(|&s| SYMBOLS[s].0.into()).collect(),
        }
    }

    fn canonical_paths(&self) -> BTreeSet<&'static str> {
        let mut out: BTreeSet<_> = self.paths.iter().map(|&p| PATHS[p].1).collect();
        if let Some(Hint::Path(p)) = self.hint {
            out.insert(p);
        }
        out
    }

    fn all_symbols(&self) -> Vec<Symbol> {
        let mut out: Vec<_> = self.symbols.iter().map(|&s| SYMBOLS[s]).collect();
        if let Some(Hint::Symbol(s)) = self.hint {
            out.push(SYMBOLS[s]);
        }
        out
    }
}

/// Tasks with ids `t0`, `t1`, ...
fn tasks_of(specs: &[Spec]) -> Vec<Task> {
    let with_id = |(n, s): (usize, &Spec)| Task {
        id: format!("t{n}"),
        ..s.task(n)
    };
    specs.iter().enumerate().map(with_id).collect()
}

/// A task naming only the first `symbols` symbols of the pool.
fn spec(symbols: usize) -> impl Strategy<Value = Spec> {
    let hint = prop_oneof![
        4 => Just(None),
        1 => prop::sample::select(vec!["src/shapes.ts", "app/geo.py", "docs/a.md"])
            .prop_map(|p| Some(Hint::Path(p))),
        1 => (0..SPACED).prop_map(|s| Some(Hint::Symbol(s))),
    ];
    (
        prop::collection::vec(0..PATHS.len(), 0..=3),
        prop::collection::vec(0..symbols, 0..=3),
        hint,
    )
        .prop_map(|(paths, symbols, hint)| Spec {
            paths,
            symbols,
            hint,
        })
}

fn specs() -> impl Strategy<Value = Vec<Spec>> {
    prop::collection::vec(spec(SYMBOLS.len()), 0..=8)
}

fn sources() -> impl Strategy<Value = Vec<Source>> {
    prop::sample::subsequence(SOURCES.to_vec(), 0..=SOURCES.len())
}

// The oracle. It works on path components and known file names, never by
// searching an entity string for `::`.

fn components(path: &str) -> Vec<&str> {
    path.split('/').filter(|c| !c.is_empty()).collect()
}

fn paths_touch(a: &str, b: &str) -> bool {
    let (a, b) = (components(a), components(b));
    a.starts_with(&b) || b.starts_with(&a)
}

fn names_touch(a: &str, b: &str) -> bool {
    a == b || a.starts_with(&format!("{b}.")) || b.starts_with(&format!("{a}."))
}

/// `(file, name)` of an entity string.
fn entity(e: &str) -> (&'static str, &str) {
    SOURCES
        .iter()
        .find_map(|(path, _)| Some((*path, e.strip_prefix(path)?.strip_prefix("::")?)))
        .unwrap_or_else(|| panic!("entity of no known file: {e}"))
}

fn touch(a: &Footprint, b: &Footprint) -> bool {
    let covered = |x: &Footprint, y: &Footprint| {
        x.paths
            .iter()
            .any(|p| y.entities.iter().any(|e| paths_touch(p, entity(e).0)))
    };
    a.entities.iter().any(|ea| {
        let (fa, na) = entity(ea);
        b.entities.iter().any(|eb| {
            let (fb, nb) = entity(eb);
            fa == fb && names_touch(na, nb)
        })
    }) || covered(a, b)
        || covered(b, a)
        || a.paths
            .iter()
            .any(|p| b.paths.iter().any(|q| paths_touch(p, q)))
        || a.unresolved.iter().any(|s| b.unresolved.contains(s))
}

/// The promise of `yonk plan`, for tasks with unique ids.
fn check_plan(tasks: &[Task], p: &Plan) -> Result<(), TestCaseError> {
    let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    let planned: Vec<&str> = p.tasks.iter().map(|t| t.id.as_str()).collect();
    prop_assert_eq!(&planned, &ids);

    let mut group_of = BTreeMap::new();
    for (g, group) in p.groups.iter().enumerate() {
        prop_assert!(!group.is_empty(), "empty group: {:#?}", p);
        for id in group {
            prop_assert!(
                group_of.insert(id.as_str(), g).is_none(),
                "{} is in two groups: {:#?}",
                id,
                p
            );
        }
    }
    let grouped: BTreeSet<&str> = group_of.keys().copied().collect();
    prop_assert_eq!(grouped, ids.iter().copied().collect::<BTreeSet<_>>());

    let mut want = Vec::new();
    for (i, a) in p.tasks.iter().enumerate() {
        for b in &p.tasks[i + 1..] {
            if touch(&a.footprint, &b.footprint) {
                prop_assert!(
                    group_of[a.id.as_str()] < group_of[b.id.as_str()],
                    "{} and {} overlap but don't run in list order: {:#?}",
                    a.id,
                    b.id,
                    p
                );
                want.push((a.id.as_str(), b.id.as_str()));
            }
        }
    }
    let listed: Vec<(&str, &str)> = p
        .serialize
        .iter()
        .map(|o| (o.first.as_str(), o.then.as_str()))
        .collect();
    prop_assert_eq!(listed, want, "wrong overlaps: {:#?}", p);
    prop_assert!(p.serialize.iter().all(|o| !o.reasons.is_empty()));
    Ok(())
}

fn index(sources: &[Source]) -> EntityIndex {
    EntityIndex::from_sources(sources.iter().copied())
}

/// Overlapping pairs without their direction, with the reasons.
fn pairs(p: &Plan) -> BTreeMap<BTreeSet<&str>, &[String]> {
    p.serialize
        .iter()
        .map(|o| {
            let pair = BTreeSet::from([o.first.as_str(), o.then.as_str()]);
            (pair, o.reasons.as_slice())
        })
        .collect()
}

/// How one task is spelled in markdown.
#[derive(Debug, Clone)]
struct Style {
    bullet: &'static str,
    checkbox: bool,
    paths_key: &'static str,
    hint_prefix: &'static str,
    separator: &'static str,
    backticks: bool,
}

fn style() -> impl Strategy<Value = Style> {
    (
        prop::sample::select(vec!["-", "*", "+", "1.", "##"]),
        any::<bool>(),
        prop::sample::select(vec!["paths", "files"]),
        prop::sample::select(vec!["  ", "  - ", "\t"]),
        prop::sample::select(vec![", ", ",", " "]),
        any::<bool>(),
    )
        .prop_map(
            |(bullet, checkbox, paths_key, hint_prefix, separator, backticks)| Style {
                bullet,
                checkbox,
                paths_key,
                hint_prefix,
                separator,
                backticks,
            },
        )
}

fn markdown(tasks: &[Task], styles: &[Style], crlf: bool, bom: bool) -> String {
    let mut out = String::new();
    for (task, style) in tasks.iter().zip(styles) {
        let checkbox = if style.checkbox { "[ ] " } else { "" };
        out.push_str(&format!("{} {checkbox}{}\n", style.bullet, task.title));
        for (key, values) in [(style.paths_key, &task.paths), ("symbols", &task.symbols)] {
            if values.is_empty() {
                continue;
            }
            let values: Vec<String> = values
                .iter()
                .map(|v| match style.backticks {
                    true => format!("`{v}`"),
                    false => v.clone(),
                })
                .collect();
            let values = values.join(style.separator);
            out.push_str(&format!("{}{key}: {values}\n", style.hint_prefix));
        }
    }
    if crlf {
        out = out.replace('\n', "\r\n");
    }
    if bom {
        out.insert(0, '\u{feff}');
    }
    out
}

/// 1 to `max` tasks without ids, and a style for each.
fn styled_tasks(max: usize) -> impl Strategy<Value = (Vec<Task>, Vec<Style>)> {
    prop::collection::vec((spec(SPACED), style()), 1..=max).prop_map(|rows| {
        rows.into_iter()
            .enumerate()
            .map(|(n, (spec, style))| (spec.task(n), style))
            .unzip()
    })
}

/// Random characters mixed with the fragments the parsers look for.
fn garbage() -> impl Strategy<Value = String> {
    let fragment = prop::sample::select(vec![
        "- ",
        "* ",
        "1. ",
        "# ",
        "[ ]",
        "paths:",
        "symbols:",
        "`",
        "::",
        "..",
        "/",
        ".",
        "é",
        "\n",
        "\r\n",
        "  ",
        "\u{feff}",
        "area",
        "Circle",
        "src/shapes.ts",
        "{",
        "[",
        "\"title\":",
        "\"",
        "}",
        "]",
        ",",
        "def ",
        "function ",
        "class ",
        "(",
        ")",
    ])
    .prop_map(str::to_string);
    let chars = prop::collection::vec(any::<char>(), 0..200).prop_map(String::from_iter);
    let mixed = prop::collection::vec(
        prop_oneof![4 => fragment, 1 => any::<char>().prop_map(String::from)],
        0..60,
    )
    .prop_map(|parts| parts.concat());
    prop_oneof![1 => chars, 3 => mixed]
}

/// The text cut at a character boundary, `at` of the way through.
fn cut(text: &str, at: prop::sample::Index) -> &str {
    let bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    match bounds.is_empty() {
        true => text,
        false => &text[..*at.get(&bounds)],
    }
}

/// Any text is an error or a task list the plan holds for.
fn check_text(text: &str, index: &EntityIndex) -> Result<(), TestCaseError> {
    if let Ok(tasks) = parse_tasks(text) {
        prop_assert!(!tasks.is_empty());
        check_plan(&tasks, &plan(&tasks, index))?;
    }
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn groups_never_hold_overlapping_tasks(sources in sources(), specs in specs()) {
        let tasks = tasks_of(&specs);
        let p = plan(&tasks, &index(&sources));
        check_plan(&tasks, &p)?;
        prop_assert_eq!(p.groups.is_empty(), tasks.is_empty());
    }

    // Without this, the oracle above would trust a footprint that lost a hint.
    #[test]
    fn footprints_keep_every_hint(sources in sources(), specs in specs()) {
        let p = plan(&tasks_of(&specs), &index(&sources));
        for (spec, planned) in specs.iter().zip(&p.tasks) {
            let fp = &planned.footprint;
            let paths = spec.canonical_paths();
            for path in &paths {
                let inside = |e: &String| components(entity(e).0).starts_with(&components(path));
                prop_assert!(
                    fp.paths.contains(*path) || fp.entities.iter().any(inside),
                    "path {:?} is lost: {:#?}", path, planned
                );
            }
            for (symbol, entities, missing) in spec.all_symbols() {
                let known: Vec<&str> = entities
                    .iter()
                    .copied()
                    .filter(|e| sources.iter().any(|(path, _)| *path == entity(e).0))
                    .collect();
                let found = known.iter().filter(|e| fp.entities.contains(**e)).count();
                if known.is_empty() {
                    let kept = match missing {
                        Unresolved(name) => fp.unresolved.contains(name),
                        Touches(path) => fp.paths.contains(path),
                    };
                    prop_assert!(kept, "new symbol {} is lost: {:#?}", symbol, planned);
                } else if paths.is_empty() {
                    prop_assert_eq!(found, known.len(), "{} lost a match: {:#?}", symbol, planned);
                } else {
                    prop_assert!(found > 0, "symbol {} is lost: {:#?}", symbol, planned);
                }
            }
        }
    }

    #[test]
    fn plan_is_deterministic_and_order_free(
        sources in sources(),
        (specs, order) in specs().prop_flat_map(|specs| {
            let order: Vec<usize> = (0..specs.len()).collect();
            (Just(specs), Just(order).prop_shuffle())
        }),
    ) {
        let tasks = tasks_of(&specs);
        let p = plan(&tasks, &index(&sources));
        prop_assert_eq!(&p, &plan(&tasks, &index(&sources)));

        let shuffled: Vec<Task> = order.iter().map(|&i| tasks[i].clone()).collect();
        let q = plan(&shuffled, &index(&sources));
        check_plan(&shuffled, &q)?;
        prop_assert_eq!(pairs(&p), pairs(&q));
    }

    #[test]
    fn json_and_markdown_agree(
        (tasks, styles) in styled_tasks(8),
        crlf in any::<bool>(),
        bom in any::<bool>(),
    ) {
        let bare = serde_json::to_string(&tasks).unwrap();
        let want: Vec<Task> = tasks
            .iter()
            .enumerate()
            .map(|(i, t)| Task { id: format!("T{}", i + 1), ..t.clone() })
            .collect();
        prop_assert_eq!(&parse_tasks(&bare).unwrap(), &want);
        prop_assert_eq!(&parse_tasks(&format!("{{\"tasks\": {bare}}}")).unwrap(), &want);
        let md = markdown(&tasks, &styles, crlf, bom);
        let got = parse_tasks(&md);
        prop_assert!(got.is_ok(), "{:?}: {:?}", md, got);
        prop_assert_eq!(&got.unwrap(), &want, "{}", md);
    }

    #[test]
    fn malformed_input_never_panics(
        (tasks, styles) in styled_tasks(3),
        garbage in garbage(),
        source in garbage(),
        open in prop::sample::select(vec!["[", "{"]),
        from in any::<prop::sample::Index>(),
        to in any::<prop::sample::Index>(),
    ) {
        let json = serde_json::to_string(&tasks).unwrap();
        for (end, _) in json.char_indices() {
            prop_assert!(parse_tasks(&json[..end]).is_err(), "accepted {:?}", &json[..end]);
        }
        let trailing = format!("{json}x");
        prop_assert!(parse_tasks(&trailing).is_err(), "accepted {:?}", trailing);

        let broken = format!("{open}{garbage}");
        if serde_json::from_str::<serde_json::Value>(&broken).is_err() {
            prop_assert!(parse_tasks(&broken).is_err(), "accepted {:?}", broken);
        }

        // Garbage source text, next to files that parse.
        let index = EntityIndex::from_sources([
            SOURCES[0],
            ("src/circle.ts", source.as_str()),
            ("app/geo.py", source.as_str()),
            ("src/point.rs", source.as_str()),
        ]);
        let md = markdown(&tasks, &styles, false, false);
        let (head, tail) = (cut(&md, from), &md[cut(&md, to).len()..]);
        for text in [&broken, &garbage, head, &format!("{head}{garbage}{tail}")] {
            check_text(text, &index)?;
        }
    }
}
