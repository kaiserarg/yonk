//! Check repeated names in TS/JS blocks, enums and JSX elements
//! (`checks/dups_ecma.rs`, `checks/dups_jsx.rs`) against a model that counts
//! the names of every container. Both sides add, move and remove names; the
//! model merges the versions itself, slot by slot, as a line merge would.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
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

const NAMES: [&str; 5] = ["z", "y", "x", "w", "id"];
/// The same names as JSX attributes, two of them in forms only JSX has.
const ATTRS: [&str; 5] = ["z", "y", "x", "data-w", "xlink:id"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Block,
    Enum,
    Element,
}
use Kind::*;

/// One line (or nested block) of a container. What it means depends on the
/// container it is in, so an item can move between any two.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Item {
    /// Index into `NAMES`.
    name: usize,
    form: usize,
    value: usize,
}

const VAR: usize = 5;
const NESTED: usize = 6;
const ITEM_FORMS: usize = 7;

impl Item {
    /// An element's item that sets its name through a spread.
    fn is_spread(self) -> bool {
        self.form >= VAR
    }

    /// The name this item declares in its own container, if any.
    fn declares(self, kind: Kind) -> Option<&'static str> {
        match kind {
            Block => (self.form < VAR).then_some(NAMES[self.name]),
            Enum => Some(NAMES[self.name]),
            Element => (!self.is_spread()).then_some(ATTRS[self.name]),
        }
    }

    /// An attribute's text and the value it has at runtime.
    fn attr_value(self) -> (&'static str, &'static str) {
        [
            ("={1}", "1"),
            ("={2}", "2"),
            ("=\"a\"", "a"),
            ("={'a'}", "a"),
            ("", "true"),
            ("={true}", "true"),
        ][self.value]
    }

    fn render(self, kind: Kind, valued: bool) -> String {
        let (n, v) = (NAMES[self.name], self.value);
        match kind {
            Block => match self.form {
                0 => format!("    let {n} = {v};\n"),
                1 => format!("    const {n} = {v};\n"),
                2 => format!("    class {n} {{}}\n"),
                3 => format!("    const {{ q: {n} }} = go({v});\n"),
                4 => format!("    let [{n}] = go({v});\n"),
                // Its own names: `var z` beside `let z` is another error.
                VAR => format!("    var v_{n} = {v};\n"),
                _ => format!("    {{\n      const {n} = {v};\n    }}\n"),
            },
            Enum => {
                let name = match self.form {
                    0 => format!("'{n}'"),
                    1 => format!("['{n}']"),
                    _ => n.to_string(),
                };
                if valued || v % 2 == 0 {
                    format!("    {name} = {v},\n")
                } else {
                    format!("    {name},\n")
                }
            }
            Element if self.is_spread() => format!("    {{...{{ '{}': {v} }}}}\n", ATTRS[self.name]),
            Element => format!("    {}{}\n", ATTRS[self.name], self.attr_value().0),
        }
    }
}

const FORMS: usize = 6;
const SWITCH: usize = 4;

#[derive(Clone, Copy, Debug)]
struct Container {
    file: usize,
    kind: Kind,
    form: usize,
    /// Enum: every member has a value, which makes the members entities.
    valued: bool,
}

/// The items of one container. Slots have a line between them that no side
/// changes, so edits in two slots never conflict.
type Slots = Vec<Vec<Item>>;

impl Container {
    fn render(&self, id: usize, lang: Language, slots: &Slots) -> String {
        let ts = lang != Language::JavaScript;
        let (head, tail) = match self.kind {
            Block => match self.form {
                1 => (format!("const f{id} = () => {{\n"), "};\n".into()),
                2 => (format!("class C{id} {{\n  m() {{\n"), "  }\n}\n".into()),
                3 => (
                    format!("function f{id}() {{\n  if (go({id})) {{\n"),
                    "  }\n}\n".into(),
                ),
                SWITCH => (
                    format!("function f{id}(s) {{\n  switch (s) {{\n"),
                    "  }\n}\n".into(),
                ),
                5 if ts => (format!("namespace N{id} {{\n"), "}\n".into()),
                _ => (format!("function f{id}() {{\n"), "}\n".to_string()),
            },
            Enum => match self.form {
                0 | 1 => (format!("export enum E{id} {{\n"), "}\n".into()),
                2 | 3 => (format!("const enum E{id} {{\n"), "}\n".into()),
                _ => (
                    format!("function f{id}() {{\n  enum E{id} {{\n"),
                    "  }\n}\n".into(),
                ),
            },
            Element => match self.form {
                0 | 1 => (format!("const e{id} = (\n  <A{id}\n"), "  />\n);\n".into()),
                2 | 3 => (
                    format!("const e{id} = (\n  <A{id}\n"),
                    format!("  >\n    <B z={{7}} y={{7}} />\n  </A{id}>\n);\n"),
                ),
                _ => (
                    format!("function F{id}() {{\n  return (\n  <P z={{7}} y={{7}}>\n  <A{id}\n"),
                    "  />\n  </P>\n  );\n}\n".into(),
                ),
            },
        };
        let mut s = head;
        for (i, slot) in slots.iter().enumerate() {
            s += &match self.kind {
                Block if self.form == SWITCH => format!("    case {i}:\n"),
                Block => format!("    go({i});\n"),
                Enum if self.valued || i % 2 == 0 => format!("    K{i} = 1{i},\n"),
                Enum => format!("    K{i},\n"),
                Element => format!("    k{i}={{0}}\n"),
            };
            for item in slot {
                s += &item.render(self.kind, self.valued);
            }
        }
        s + &tail
    }

    /// How often `slots` declares each name.
    fn counts(&self, slots: &Slots) -> BTreeMap<&'static str, usize> {
        let mut n = BTreeMap::new();
        for name in slots.iter().flatten().filter_map(|i| i.declares(self.kind)) {
            *n.entry(name).or_insert(0) += 1;
        }
        n
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Ours,
    Theirs,
    /// Both make the same change in the same place.
    Same,
}

/// A slot: container and position, both taken modulo what there is.
type At = (usize, usize);

#[derive(Clone, Debug)]
enum Op {
    Add(Side, At, Item),
    Remove(Side, At),
    Move(Side, At, At),
    /// Ours adds one item, theirs another.
    AddTwo([(At, Item); 2]),
    /// Both take an item away; each puts it in a place of its own.
    MoveApart(At, [At; 2]),
}

#[derive(Clone, Debug)]
struct Case {
    langs: Vec<Language>,
    containers: Vec<Container>,
    /// Base, ours, theirs and merged: the slots of every container.
    versions: [Vec<Slots>; 4],
}

const BASE: usize = 0;
const OURS: usize = 1;
const THEIRS: usize = 2;
const MERGED: usize = 3;

/// The three-way merge of slots that at most one side changed, or both alike.
fn merge(base: &[Slots], ours: &[Slots], theirs: &[Slots]) -> Vec<Slots> {
    let mut merged = base.to_vec();
    for (c, slots) in merged.iter_mut().enumerate() {
        for (s, slot) in slots.iter_mut().enumerate() {
            let (o, t) = (&ours[c][s], &theirs[c][s]);
            assert!(o == slot || t == slot || o == t, "conflict");
            *slot = if o == slot { t } else { o }.clone();
        }
    }
    merged
}

impl Case {
    fn new(
        langs: Vec<Language>,
        parts: Vec<(Container, Slots)>,
        ops: &[Op],
    ) -> Case {
        let (mut containers, base): (Vec<Container>, Vec<Slots>) = parts.into_iter().unzip();
        for c in &mut containers {
            c.file %= langs.len();
            // JavaScript has no enums, `.ts` no JSX.
            match (langs[c.file], c.kind) {
                (Language::JavaScript, Enum) => c.kind = Element,
                (Language::TypeScript, Element) => c.kind = Enum,
                _ => {}
            }
        }
        let mut sides = [base.clone(), base.clone()];
        let mut owners: BTreeMap<At, Side> = BTreeMap::new();
        let at = |(c, s): At| {
            let c = c % base.len();
            (c, s % base[c].len())
        };
        for op in ops {
            // What each side does to a slot: push an item, or drop the last.
            let last = |side: Side, (c, s): At| {
                let v = usize::from(side == Side::Theirs);
                sides[v][c][s].last().copied()
            };
            let edits: Vec<(Side, At, Option<Item>)> = match *op {
                Op::Add(side, a, item) => vec![(side, at(a), Some(item))],
                Op::Remove(side, a) => vec![(side, at(a), None)],
                Op::Move(side, from, to) => match last(side, at(from)) {
                    Some(item) => vec![(side, at(from), None), (side, at(to), Some(item))],
                    None => continue,
                },
                Op::AddTwo([(a, x), (b, y)]) => vec![
                    (Side::Ours, at(a), Some(x)),
                    (Side::Theirs, at(b), Some(y)),
                ],
                Op::MoveApart(from, [a, b]) => match last(Side::Same, at(from)) {
                    Some(item) => vec![
                        (Side::Same, at(from), None),
                        (Side::Ours, at(a), Some(item)),
                        (Side::Theirs, at(b), Some(item)),
                    ],
                    None => continue,
                },
            };
            // Two sides in one slot would be a conflict: leave the op out.
            let mut after = owners.clone();
            if edits
                .iter()
                .any(|&(side, a, _)| *after.entry(a).or_insert(side) != side)
            {
                continue;
            }
            owners = after;
            for (side, (c, s), item) in edits {
                for (v, other) in sides.iter_mut().zip([Side::Theirs, Side::Ours]) {
                    if side == other {
                        continue;
                    }
                    match item {
                        Some(item) => v[c][s].push(item),
                        None => drop(v[c][s].pop()),
                    }
                }
            }
        }
        let [ours, theirs] = sides;
        let merged = merge(&base, &ours, &theirs);
        Case {
            langs,
            containers,
            versions: [base, ours, theirs, merged],
        }
    }

    /// The same merge with other sides.
    fn with_sides(&self, ours: usize, theirs: usize) -> Case {
        let [base, ours, theirs] = [BASE, ours, theirs].map(|v| self.versions[v].clone());
        let merged = merge(&base, &ours, &theirs);
        Case {
            versions: [base, ours, theirs, merged],
            ..self.clone()
        }
    }

    fn render(&self, version: usize, file: usize) -> String {
        let mut s = String::new();
        for (id, c) in self.containers.iter().enumerate() {
            if c.file == file {
                s += &c.render(id, self.langs[file], &self.versions[version][id]);
                s.push('\n');
            }
        }
        s
    }

    /// Each file's path and its base, ours, theirs and merged text.
    fn files(&self) -> Vec<(String, [String; 4])> {
        self.langs
            .iter()
            .enumerate()
            .map(|(i, lang)| {
                let ext = match *lang {
                    Language::TypeScript => "ts",
                    Language::Tsx => "tsx",
                    _ => "jsx",
                };
                let texts = [BASE, OURS, THEIRS, MERGED].map(|v| self.render(v, i));
                (format!("src/m{i}.{ext}"), texts)
            })
            .collect()
    }

    /// Whether an input already repeats `name` in a container of `id`'s kind
    /// in its file. The checks never match containers between versions, so
    /// that silences the name in the whole file; an enum goes by its name.
    fn repeated_before(&self, id: usize, name: &str) -> bool {
        let c = self.containers[id];
        self.containers.iter().enumerate().any(|(i, other)| {
            other.file == c.file
                && other.kind == c.kind
                && (c.kind != Enum || i == id)
                && [BASE, OURS, THEIRS]
                    .iter()
                    .any(|&v| other.counts(&self.versions[v][i]).get(name) > Some(&1))
        })
    }

    /// Whether the merged element `id` sets `name` to one value only. Plain
    /// JavaScript accepts that.
    fn harmless(&self, id: usize, name: &str) -> bool {
        let c = self.containers[id];
        let values: BTreeSet<&str> = self.versions[MERGED][id]
            .iter()
            .flatten()
            .filter(|i| i.declares(c.kind) == Some(name))
            .map(|i| i.attr_value().1)
            .collect();
        c.kind == Element && self.langs[c.file] == Language::JavaScript && values.len() == 1
    }

    /// The model: every finding there must be, as file, container kind,
    /// symbol, element and count. Blocks have no name to report, so one name
    /// repeated in two blocks of a file is one finding.
    fn broken(&self) -> Vec<Expected> {
        let mut out: BTreeMap<(usize, Kind, String, Option<usize>), usize> = BTreeMap::new();
        for (id, c) in self.containers.iter().enumerate() {
            for (name, n) in c.counts(&self.versions[MERGED][id]) {
                if n < 2 || self.repeated_before(id, name) || self.harmless(id, name) {
                    continue;
                }
                let (symbol, element) = match c.kind {
                    Block => (name.to_string(), None),
                    Enum => (format!("E{id}.{name}"), None),
                    Element => (name.to_string(), Some(id)),
                };
                let most = out.entry((c.file, c.kind, symbol, element)).or_default();
                *most = n.max(*most);
            }
        }
        out.into_iter()
            .map(|((file, kind, symbol, element), count)| Expected {
                file,
                kind,
                symbol,
                element,
                count,
            })
            .collect()
    }

    /// The valid shapes this merge made that look like a repeat.
    fn near_misses(&self) -> BTreeSet<&'static str> {
        let mut out = BTreeSet::new();
        let merged = &self.versions[MERGED];
        // Per container, whether a side brought an item to it.
        let brought = |v: usize, id: usize, wanted: &dyn Fn(&Item) -> bool| {
            let base = self.versions[BASE][id].iter();
            base.zip(&self.versions[v][id]).any(|(b, s)| {
                let n = |slot: &[Item]| slot.iter().filter(|i| wanted(i)).count();
                n(s) > n(b)
            })
        };
        let both = |a: usize, b: usize, f: &dyn Fn(&Item) -> bool, g: &dyn Fn(&Item) -> bool| {
            (brought(OURS, a, f) && brought(THEIRS, b, g))
                || (brought(OURS, b, g) && brought(THEIRS, a, f))
        };
        for (id, c) in self.containers.iter().enumerate() {
            for (n, name) in NAMES.iter().enumerate() {
                let declares = |k: Kind| move |i: &Item| i.name == n && i.declares(k).is_some();
                for (j, other) in self.containers.iter().enumerate().skip(id + 1) {
                    if both(id, j, &declares(c.kind), &declares(other.kind)) {
                        out.insert(match (c.file == other.file, c.kind == other.kind) {
                            (false, _) => "two files",
                            (_, false) => "two kinds",
                            _ => match c.kind {
                                Block => "two blocks",
                                Enum => "two enums",
                                Element => "two elements",
                            },
                        });
                    }
                }
                let is = |form: usize| move |i: &Item| i.name == n && i.form == form;
                match c.kind {
                    Block => {
                        if both(id, id, &is(VAR), &is(VAR)) {
                            out.insert("var twice");
                        }
                        if both(id, id, &declares(Block), &is(NESTED)) {
                            out.insert("nested block");
                        }
                    }
                    Element => {
                        let spread = |i: &Item| i.name == n && i.is_spread();
                        if both(id, id, &declares(Element), &spread) {
                            out.insert("spread");
                        }
                    }
                    Enum => {}
                }
                let shown = if c.kind == Element { ATTRS[n] } else { name };
                if c.counts(&merged[id]).get(shown) > Some(&1) {
                    if self.repeated_before(id, shown) {
                        out.insert("repeated before");
                    } else if self.harmless(id, shown) {
                        out.insert("equal values");
                    }
                }
            }
        }
        out
    }

    fn describe(&self) -> String {
        let mut s = String::new();
        for (path, versions) in self.files() {
            for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
                s += &format!("--- {path} {label}\n{text}");
            }
        }
        s
    }
}

#[derive(Debug)]
struct Expected {
    file: usize,
    kind: Kind,
    symbol: String,
    element: Option<usize>,
    count: usize,
}

impl Expected {
    fn is(&self, f: &Finding, paths: &[String]) -> bool {
        let Expected { symbol, count, .. } = self;
        let text = match (self.kind, self.element) {
            (Block, _) => format!("the merged file declares `{symbol}` {count} times in one block"),
            (Enum, _) => {
                let (owner, name) = symbol.split_once('.').unwrap();
                format!("the merged file has the member `{name}` {count} times in enum `{owner}`")
            }
            (Element, id) => format!(
                "the merged file has the attribute `{symbol}` {count} times on one `<A{}>`",
                id.unwrap()
            ),
        };
        f.path.as_ref() == Some(&paths[self.file])
            && f.side.is_none()
            && if by_sibling(f) {
                self.kind == Enum && plain(&f.symbol) == *symbol
            } else {
                f.symbol == *symbol && f.message.starts_with(&text)
            }
    }
}

/// Whether `duplicate_definitions` in `checks/mod.rs` reported this. It runs
/// first and sees the members of enums where all have values; the check tested
/// here then leaves the name to it.
fn by_sibling(f: &Finding) -> bool {
    f.message.starts_with("both sides added `")
}

/// `E0.z` for an entity named `E0.z`, `E0.'z'` or `E0.['z']`.
fn plain(symbol: &str) -> String {
    symbol.replace(['\'', '[', ']'], "")
}

fn items() -> impl Strategy<Value = Item> {
    (0..NAMES.len(), 0..ITEM_FORMS, 0usize..6).prop_map(|(name, form, value)| Item {
        name,
        form,
        value,
    })
}

fn containers() -> impl Strategy<Value = (Container, Slots)> {
    (
        any::<bool>(),
        prop::sample::select(vec![Block, Block, Enum, Element]),
        0..FORMS,
        any::<bool>(),
        prop::collection::vec(prop::option::weighted(0.25, items()), 3..6),
    )
        .prop_map(|(second, kind, form, valued, slots)| {
            let container = Container {
                file: usize::from(second),
                kind,
                form,
                valued,
            };
            let slots = slots.into_iter().map(|i| i.into_iter().collect());
            (container, slots.collect())
        })
}

fn ops() -> impl Strategy<Value = Op> {
    let at = || (0usize..60, 0usize..60);
    let side = || {
        prop_oneof![
            4 => Just(Side::Ours),
            4 => Just(Side::Theirs),
            1 => Just(Side::Same),
        ]
    };
    // Two places, mostly in one container.
    let places = || {
        (at(), 1usize..3, prop::bool::weighted(0.4)).prop_map(|((c, s), by, apart)| {
            [(c, s), (c + usize::from(apart), s + by)]
        })
    };
    prop_oneof![
        3 => (side(), at(), items()).prop_map(|(s, a, i)| Op::Add(s, a, i)),
        1 => (side(), at()).prop_map(|(s, a)| Op::Remove(s, a)),
        2 => (side(), at(), at()).prop_map(|(s, a, b)| Op::Move(s, a, b)),
        3 => (places(), items(), items(), any::<bool>()).prop_map(|([a, b], x, y, alike)| {
            let form = if alike { x.form } else { y.form };
            Op::AddTwo([(a, x), (b, Item { name: x.name, form, ..y })])
        }),
        2 => (at(), places()).prop_map(|(from, to)| Op::MoveApart(from, to)),
    ]
}

fn cases() -> impl Strategy<Value = Case> {
    let lang = prop::sample::select(vec![
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
    ]);
    (
        prop::collection::vec(lang, 1..3),
        prop::collection::vec(containers(), 1..5),
        prop::collection::vec(ops(), 1..5),
    )
        .prop_map(|(langs, parts, ops)| Case::new(langs, parts, &ops))
}

fn duplicates(case: &Case) -> Vec<Finding> {
    let files = case.files();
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
    let only = |mut found: Vec<Finding>| {
        found.retain(|f| f.kind == FindingKind::DuplicateDefinition);
        // The order is not part of the promise.
        found.sort_by_cached_key(|f| (f.path.clone(), f.symbol.clone(), f.message.clone()));
        found
    };
    let found = only(check_merge(&versions));
    // One file alone gets the same findings, without its path.
    if let ([lang], [f]) = (case.langs.as_slice(), versions.as_slice()) {
        let mut alone = only(check(*lang, f.base, f.ours, f.theirs, f.merged));
        for a in &mut alone {
            a.path = Some(f.path.to_string());
        }
        assert_eq!(alone, found);
    }
    found
}

/// [`duplicates`] without the sibling's findings for enum members an input
/// repeats already: it counts `z` and `'z'` apart, so it can still report one
/// that the checks tested here leave alone.
fn judged(case: &Case) -> Vec<Finding> {
    let mut found = duplicates(case);
    found.retain(|f| {
        let symbol = plain(&f.symbol);
        let member = symbol
            .strip_prefix('E')
            .and_then(|s| s.split_once('.'))
            .and_then(|(id, name)| Some((id.parse().ok()?, name)));
        !by_sibling(f) || !member.is_some_and(|(id, name)| case.repeated_before(id, name))
    });
    found
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn repeats_the_merge_made_are_reported_once_and_no_others(c in cases()) {
        let files = c.files();
        for (lang, (_, versions)) in c.langs.iter().zip(&files) {
            for text in versions {
                prop_assert!(parse_entities(*lang, text).is_ok(), "{lang:?}\n{text}");
            }
        }
        let paths: Vec<String> = files.into_iter().map(|(path, _)| path).collect();
        let found = judged(&c);
        let expected = c.broken();
        let ctx = || format!("found {found:#?}\nexpected {expected:#?}\n{}", c.describe());
        prop_assert_eq!(found.len(), expected.len(), "{}", ctx());
        for e in &expected {
            let n = found.iter().filter(|f| e.is(f, &paths)).count();
            prop_assert_eq!(n, 1, "{:?}\n{}", e, ctx());
        }
    }

    #[test]
    fn swapped_sides_give_the_same_findings(c in cases()) {
        let swapped = c.with_sides(THEIRS, OURS);
        prop_assert_eq!(&swapped.versions[MERGED], &c.versions[MERGED]);
        prop_assert_eq!(duplicates(&swapped), duplicates(&c), "{}", c.describe());
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        for (ours, theirs) in [(OURS, BASE), (BASE, OURS), (THEIRS, BASE), (BASE, THEIRS)] {
            let one = c.with_sides(ours, theirs);
            prop_assert_eq!(duplicates(&one), vec![], "{}", one.describe());
        }
    }
}

#[test]
fn generator_reaches_the_checks() {
    const CASES: usize = 1024;
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let (mut broken, mut near) = (0, 0);
    // Cases with a finding, per kind of container and language.
    let mut reported: BTreeMap<String, usize> = BTreeMap::new();
    let mut moved = 0;
    // Near misses in cases without any finding.
    let mut valid: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let expected = c.broken();
        assert_eq!(judged(&c).len(), expected.len(), "{}", c.describe());
        let kinds: BTreeSet<String> = expected
            .iter()
            .map(|e| format!("{:?} {:?}", e.kind, c.langs[e.file]))
            .collect();
        for k in kinds {
            *reported.entry(k).or_default() += 1;
        }
        // A name some container of base has already: only a move repeats it.
        moved += usize::from(expected.iter().any(|e| {
            c.containers.iter().enumerate().any(|(id, k)| {
                let name = e.symbol.rsplit('.').next().unwrap();
                k.file == e.file
                    && k.kind == e.kind
                    && k.counts(&c.versions[BASE][id]).contains_key(name)
            })
        }));
        if expected.is_empty() {
            let misses = c.near_misses();
            // A repeat in base alone is too easy to count.
            near += usize::from(misses.iter().any(|m| *m != "repeated before"));
            for m in misses {
                *valid.entry(m).or_default() += 1;
            }
        } else {
            broken += 1;
        }
    }
    eprintln!("broken {broken}, near misses {near} of {CASES}\n{reported:?}\nmoved {moved}\n{valid:?}");
    assert!(broken * 10 >= CASES && near * 10 >= CASES);
    for kind in [
        "Block javascript",
        "Block tsx",
        "Block typescript",
        "Element javascript",
        "Element tsx",
        "Enum tsx",
        "Enum typescript",
    ] {
        assert!(reported.get(kind) >= Some(&5), "{kind}");
    }
    assert!(moved >= 10);
    for shape in [
        "equal values",
        "nested block",
        "repeated before",
        "spread",
        "two blocks",
        "two elements",
        "two enums",
        "two files",
        "two kinds",
        "var twice",
    ] {
        assert!(valid.get(shape) >= Some(&4), "{shape}");
    }
}
