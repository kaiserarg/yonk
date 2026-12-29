//! Check missing TypeScript interface members (`checks/impls_ecma.rs`)
//! against a model of interfaces that extend each other and classes that
//! implement them: each side may add members, `extends` and `implements`
//! clauses, interfaces and classes, and the model unites them.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

/// Sorted, as the check lists members by name.
const NAMES: [&str; 7] = ["alpha", "beta", "delta", "gamma", "kind", "size", "toString"];
/// Every object has `toString`, so no class lacks it.
const TO_STRING: usize = 6;

/// The keys of the declarations each side adds; those of base start at 0.
const ADDED: [usize; 2] = [10, 20];

/// What makes a declaration unknown to the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Unknown {
    /// It extends an imported name.
    Imported,
    /// Its name is declared a second time.
    Repeated,
    /// It has a computed key.
    Computed,
}

#[derive(Clone, Debug, Default)]
struct Iface {
    /// Index into `NAMES`, and whether it is required.
    members: BTreeMap<usize, bool>,
    bases: BTreeSet<usize>,
    unknown: BTreeSet<Unknown>,
}

#[derive(Clone, Debug)]
struct Class {
    base: Option<usize>,
    implements: BTreeSet<usize>,
    members: BTreeSet<usize>,
    unknown: Option<Unknown>,
    is_abstract: bool,
    /// Nobody gives it the members it lacks, so it is broken before the merge.
    sloppy: bool,
    /// It also implements an imported type, which hides nothing.
    far: bool,
    /// Picks how members are written, and the lookalikes of those it lacks.
    style: usize,
}

/// One version of the file.
#[derive(Clone, Debug, Default)]
struct World {
    ifaces: BTreeMap<usize, Iface>,
    classes: BTreeMap<usize, Class>,
}

impl World {
    /// The members of interface `i` with whether each is required, or `None`
    /// when TypeScript rejects it: an optional member hides a required one
    /// (TS2430), or its bases disagree on one it does not declare (TS2320).
    fn shape(&self, i: usize) -> Option<BTreeMap<usize, bool>> {
        let iface = &self.ifaces[&i];
        let mut shape = iface.members.clone();
        for base in &iface.bases {
            for (name, required) in self.shape(*base)? {
                let known = *shape.entry(name).or_insert(required);
                let own = iface.members.contains_key(&name);
                if known != required && !(own && known) {
                    return None;
                }
            }
        }
        Some(shape)
    }

    fn required(&self, i: usize) -> BTreeSet<usize> {
        let shape = self.shape(i).expect("only valid interfaces are kept");
        shape.into_iter().filter(|m| m.1).map(|m| m.0).collect()
    }

    fn is_valid(&self) -> bool {
        self.ifaces.keys().all(|i| self.shape(*i).is_some())
    }

    fn class_members(&self, c: usize) -> BTreeSet<usize> {
        let class = &self.classes[&c];
        let mut members = class.members.clone();
        members.extend(class.base.iter().flat_map(|b| self.class_members(*b)));
        members
    }

    /// The members class `c` needs for interface `i` and does not have. Empty
    /// when this version has no such class or the class does not list `i`.
    fn lacks(&self, c: usize, i: usize) -> BTreeSet<usize> {
        if !self.implements(c, i) {
            return BTreeSet::new();
        }
        let mut lacks = &self.required(i) - &self.class_members(c);
        lacks.remove(&TO_STRING);
        lacks
    }

    fn implements(&self, c: usize, i: usize) -> bool {
        self.classes
            .get(&c)
            .is_some_and(|class| class.implements.contains(&i))
    }

    fn iface_unknown(&self, i: usize) -> BTreeSet<Unknown> {
        let iface = &self.ifaces[&i];
        let mut unknown = iface.unknown.clone();
        unknown.extend(iface.bases.iter().flat_map(|b| self.iface_unknown(*b)));
        unknown
    }

    fn class_unknown(&self, c: usize) -> BTreeSet<Unknown> {
        let class = &self.classes[&c];
        let mut unknown: BTreeSet<_> = class.unknown.into_iter().collect();
        unknown.extend(class.base.iter().flat_map(|b| self.class_unknown(*b)));
        unknown
    }

    /// Give every class what it lacks, as its author would.
    fn repair(&mut self) {
        let classes: Vec<usize> = self.classes.keys().copied().collect();
        for c in classes {
            if self.classes[&c].sloppy {
                continue;
            }
            for i in self.classes[&c].implements.clone() {
                let lacks = self.lacks(c, i);
                self.classes.get_mut(&c).unwrap().members.extend(lacks);
            }
        }
    }

    /// Both sides' edits together. Sides only ever add, so this is a union.
    fn merge(&self, other: &World) -> World {
        let mut merged = self.clone();
        for (i, theirs) in &other.ifaces {
            let iface = merged.ifaces.entry(*i).or_default();
            for (name, required) in &theirs.members {
                *iface.members.entry(*name).or_default() |= required;
            }
            iface.bases.extend(&theirs.bases);
            iface.unknown.extend(&theirs.unknown);
        }
        for (c, theirs) in &other.classes {
            let class = merged.classes.entry(*c).or_insert_with(|| theirs.clone());
            class.implements.extend(&theirs.implements);
            class.members.extend(&theirs.members);
        }
        merged
    }

    fn render(&self, layout: Layout) -> String {
        let mut ifaces: Vec<String> = self
            .ifaces
            .iter()
            .map(|(i, iface)| render_iface(*i, iface))
            .collect();
        if layout.reversed {
            ifaces.reverse();
        }
        // A class must follow the class it extends.
        let classes = self.classes.iter().map(|(c, class)| render_class(*c, class));
        let blocks: Vec<String> = if layout.classes_first {
            classes.chain(ifaces).collect()
        } else {
            ifaces.into_iter().chain(classes).collect()
        };
        let head = "import { Far } from './far';\n\nconst key = 'computed';\n\n";
        head.to_string() + &blocks.join("\n")
    }
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    reversed: bool,
    classes_first: bool,
    tsx: bool,
}

fn iface_name(i: usize) -> String {
    format!("I{i}")
}

fn class_name(c: usize) -> String {
    format!("C{c}")
}

fn render_iface(i: usize, iface: &Iface) -> String {
    let name = iface_name(i);
    let mut bases: Vec<String> = iface.bases.iter().map(|b| iface_name(*b)).collect();
    if iface.unknown.contains(&Unknown::Imported) {
        bases.push("Far".into());
    }
    let extends = match bases.is_empty() {
        true => String::new(),
        false => format!(" extends {}", bases.join(", ")),
    };
    let mut s = format!("export interface {name}{extends} {{\n");
    for (m, required) in &iface.members {
        let (n, mark) = (NAMES[*m], if *required { "" } else { "?" });
        s += &match (i + m) % 3 {
            0 => format!("  {n}{mark}(): string;\n"),
            1 => format!("  {n}{mark}: () => string;\n"),
            _ => format!("  '{n}'{mark}: () => string;\n"),
        };
    }
    if iface.unknown.contains(&Unknown::Computed) {
        s += "  [key]?: string;\n";
    }
    s += "}\n";
    if iface.unknown.contains(&Unknown::Repeated) {
        s += &format!("\nexport interface {name} {{\n  again?: string;\n}}\n");
    }
    s
}

fn render_class(c: usize, class: &Class) -> String {
    let name = class_name(c);
    let base = match class.base {
        Some(base) => Some(class_name(base)),
        None => (class.unknown == Some(Unknown::Imported)).then(|| "Far".into()),
    };
    let mut head = format!("class {name}");
    if class.is_abstract {
        head = format!("abstract {head}");
    }
    if let Some(base) = &base {
        head += &format!(" extends {base}");
    }
    let mut listed: Vec<String> = class.implements.iter().map(|i| iface_name(*i)).collect();
    if class.far {
        listed.insert(0, "Far".into());
    }
    if !listed.is_empty() {
        head += &format!(" implements {}", listed.join(", "));
    }
    let mut parameters = Vec::new();
    let mut body = String::new();
    for (m, n) in NAMES.iter().enumerate() {
        let form = class.style / (m + 1);
        if class.members.contains(&m) {
            body += &match form % 5 {
                0 => format!("  {n}() {{\n    return '';\n  }}\n"),
                1 => format!("  {n} = () => '';\n"),
                2 => format!("  get {n}() {{\n    return () => '';\n  }}\n"),
                3 => format!("  '{n}'() {{\n    return '';\n  }}\n"),
                _ => {
                    parameters.push(format!("public {n} = () => ''"));
                    continue;
                }
            };
        } else if m != TO_STRING {
            // Neither gives an instance the member.
            match form % 7 {
                0 => body += &format!("  static {n}() {{}}\n"),
                1 => body += &format!("  #{n}() {{}}\n"),
                2 => parameters.push(format!("{n} = ''")),
                _ => {}
            }
        }
    }
    if !parameters.is_empty() {
        let call = if base.is_some() { "    super();\n" } else { "" };
        let parameters = parameters.join(", ");
        body += &format!("  constructor({parameters}) {{\n{call}  }}\n");
    }
    if class.unknown == Some(Unknown::Computed) {
        body += "  [key]() {}\n";
    }
    let mut s = format!("export {head} {{\n{body}}}\n");
    if class.unknown == Some(Unknown::Repeated) {
        s += &format!("\nexport interface {name} {{\n  again?: string;\n}}\n");
    }
    s
}

/// One edit of an interface. Numbers are taken modulo what there is.
#[derive(Clone, Debug)]
enum Edit {
    Member(usize, usize, bool),
    /// Make an optional member required.
    Require(usize, usize),
    Extend(usize, usize),
    /// Extend a new interface with these members, which may have a base.
    ExtendNew(usize, Vec<(usize, bool)>, Option<usize>),
    Hide(usize, Unknown),
}

impl Edit {
    /// Apply it as side `side`. An interface extends only ones before it, or a
    /// new one that does, so there is no cycle.
    fn apply(&self, world: &mut World, count: usize, side: usize) {
        match self {
            Edit::Member(i, name, required) => {
                let members = &mut world.ifaces.get_mut(&(i % count)).unwrap().members;
                members.entry(*name).or_insert(*required);
            }
            Edit::Require(i, nth) => {
                let members = &mut world.ifaces.get_mut(&(i % count)).unwrap().members;
                let optional: Vec<_> = members.values_mut().filter(|r| !**r).collect();
                let n = optional.len().max(1);
                if let Some(required) = optional.into_iter().nth(nth % n) {
                    *required = true;
                }
            }
            Edit::Extend(i, base) => {
                let i = i % count;
                if i > 0 {
                    world.ifaces.get_mut(&i).unwrap().bases.insert(base % i);
                }
            }
            Edit::ExtendNew(i, members, base) => {
                let (i, new) = (i % count, ADDED[side]);
                if world.ifaces.contains_key(&new) {
                    return;
                }
                let iface = Iface {
                    members: members.iter().copied().collect(),
                    bases: base.filter(|_| i > 0).map(|b| b % i).into_iter().collect(),
                    unknown: BTreeSet::new(),
                };
                world.ifaces.insert(new, iface);
                world.ifaces.get_mut(&i).unwrap().bases.insert(new);
            }
            Edit::Hide(i, unknown) => {
                world.ifaces.get_mut(&(i % count)).unwrap().unknown.insert(*unknown);
            }
        }
    }
}

#[derive(Clone, Debug)]
struct RawClass {
    base: Option<usize>,
    implements: Vec<usize>,
    members: Vec<usize>,
    unknown: Option<Unknown>,
    is_abstract: bool,
    sloppy: bool,
    far: bool,
    style: usize,
}

impl RawClass {
    /// Add it to `world` as class `c`.
    fn add(&self, world: &mut World, c: usize) {
        let before: Vec<usize> = world.classes.keys().copied().collect();
        let base = self.base.filter(|_| !before.is_empty());
        let base = base.map(|b| before[b % before.len()]);
        let inherited = base.map_or_else(BTreeSet::new, |b| world.class_members(b));
        let listable = listable(world);
        let implements = self.implements.iter().map(|i| listable[i % listable.len()]);
        let class = Class {
            base,
            implements: implements.collect(),
            members: &self.members.iter().copied().collect() - &inherited,
            // It can't extend an import as well.
            unknown: self
                .unknown
                .filter(|u| base.is_none() || *u != Unknown::Imported),
            is_abstract: self.is_abstract,
            sloppy: self.sloppy,
            far: self.far,
            style: self.style,
        };
        world.classes.insert(c, class);
    }
}

/// The interfaces a class may list. Not a new one that extends another: the
/// check misses a member the other side adds to that base, as the new
/// interface is in one side only.
fn listable(world: &World) -> Vec<usize> {
    let ifaces = world.ifaces.iter();
    ifaces
        .filter(|(i, iface)| **i < ADDED[0] || iface.bases.is_empty())
        .map(|(i, _)| *i)
        .collect()
}

/// Whether the merge of two sides is valid and an interface of base requires
/// nothing there that it requires on neither side. The check misses that: one
/// side makes `I` extend `J`, the other adds a member to `J`.
fn is_judged_merge(sides: [&World; 2]) -> bool {
    let merged = sides[0].merge(sides[1]);
    merged.is_valid()
        && merged.ifaces.keys().filter(|i| **i < ADDED[0]).all(|i| {
            let either = &sides[0].required(*i) | &sides[1].required(*i);
            merged.required(*i).is_subset(&either)
        })
}

#[derive(Clone, Debug)]
struct RawSide {
    edits: Vec<Edit>,
    /// Interfaces to add to the `implements` clause of classes of base.
    implements: Vec<(usize, usize)>,
    classes: Vec<RawClass>,
}

#[derive(Clone, Debug)]
struct Case {
    base: World,
    sides: [World; 2],
    merged: World,
    layout: Layout,
}

impl Case {
    fn new(
        ifaces: usize,
        edits: &[Edit],
        classes: &[RawClass],
        raw: &[RawSide; 2],
        layout: Layout,
    ) -> Case {
        let mut base = World::default();
        base.ifaces.extend((0..ifaces).map(|i| (i, Iface::default())));
        for edit in edits {
            let mut next = base.clone();
            edit.apply(&mut next, ifaces, 0);
            if next.is_valid() {
                base = next;
            }
        }
        for (c, class) in classes.iter().enumerate() {
            class.add(&mut base, c);
        }
        base.repair();
        let mut sides = [base.clone(), base.clone()];
        for (side, raw) in raw.iter().enumerate() {
            for edit in &raw.edits {
                let mut next = sides[side].clone();
                edit.apply(&mut next, ifaces, side);
                if next.is_valid() && is_judged_merge([&next, &sides[1 - side]]) {
                    sides[side] = next;
                }
            }
            let world = &mut sides[side];
            for (c, i) in &raw.implements {
                let listable = listable(world);
                let class = world.classes.get_mut(&(c % classes.len())).unwrap();
                class.implements.insert(listable[i % listable.len()]);
            }
            for (n, class) in raw.classes.iter().enumerate() {
                class.add(world, ADDED[side] + n);
            }
            world.repair();
        }
        let merged = sides[0].merge(&sides[1]);
        Case {
            base,
            sides,
            merged,
            layout,
        }
    }

    /// The classes of the merge with the interfaces they list.
    fn pairs(&self) -> Vec<(usize, usize)> {
        let classes = self.merged.classes.iter();
        classes
            .flat_map(|(c, class)| class.implements.iter().map(|i| (*c, *i)))
            .collect()
    }

    /// What the class lacks only in the merge.
    fn newly_lacks(&self, c: usize, i: usize) -> BTreeSet<usize> {
        let mut lacks = self.merged.lacks(c, i);
        for version in [&self.base, &self.sides[0], &self.sides[1]] {
            lacks = &lacks - &version.lacks(c, i);
        }
        lacks
    }

    /// Whether the check may judge the class against the interface.
    fn judged(&self, c: usize, i: usize) -> bool {
        !self.merged.classes[&c].is_abstract
            && self.merged.class_unknown(c).is_empty()
            && self.merged.iface_unknown(i).is_empty()
    }

    /// The findings the check must give: sorted, one for each class, interface
    /// and side.
    fn expected(&self) -> Vec<Seen> {
        let mut out = Vec::new();
        for (c, i) in self.pairs() {
            if !self.judged(c, i) {
                continue;
            }
            let lacks = self.newly_lacks(c, i);
            let requires = |side: usize, m: &usize| {
                let world: &World = &self.sides[side];
                world.ifaces.contains_key(&i) && world.required(i).contains(m)
            };
            // No break may go unseen because the model blames nobody.
            for m in &lacks {
                assert_ne!(requires(0, m), requires(1, m), "C{c}, I{i}: {}", NAMES[*m]);
            }
            for (side, label) in [(0, "ours"), (1, "theirs")] {
                let names: Vec<String> = lacks
                    .iter()
                    .filter(|m| requires(side, m))
                    .map(|m| format!("`{}`", NAMES[*m]))
                    .collect();
                if names.is_empty() {
                    continue;
                }
                let noun = if names.len() == 1 { "member" } else { "members" };
                let (iface, class) = (iface_name(i), class_name(c));
                let text = format!(
                    "{label} added required {noun} {} to `{iface}`, but class `{class}`, ",
                    names.join(", ")
                );
                out.push((iface, side, text));
            }
        }
        out.sort();
        out
    }

    /// Links between a class and an interface the merge brought together with
    /// a member new to it, by why the class is not broken.
    fn near_misses(&self) -> BTreeSet<Near> {
        let mut out = BTreeSet::new();
        for (c, i) in self.pairs() {
            for (side, other) in [(0, 1), (1, 0)] {
                let [this, that] = [&self.sides[side], &self.sides[other]];
                let listed_only_there = that.implements(c, i) && !this.implements(c, i);
                if !listed_only_there || !this.ifaces.contains_key(&i) {
                    continue;
                }
                let Some(before) = that.shape(i) else {
                    continue;
                };
                for (m, required) in this.shape(i).unwrap() {
                    if before.get(&m).is_some_and(|known| *known >= required) {
                        continue;
                    }
                    let lacks = self.merged.lacks(c, i).contains(&m);
                    let class = &self.merged.classes[&c];
                    if !required {
                        out.insert(Near::Optional);
                    } else if m == TO_STRING {
                        out.insert(Near::Object);
                    } else if !lacks {
                        out.insert(match class.members.contains(&m) {
                            true => Near::Own,
                            false => Near::Inherited,
                        });
                    } else if class.is_abstract {
                        out.insert(Near::Abstract);
                    } else {
                        out.extend(self.merged.class_unknown(c).into_iter().map(Near::Class));
                        out.extend(self.merged.iface_unknown(i).into_iter().map(Near::Iface));
                    }
                }
            }
        }
        out
    }

    fn texts(&self) -> [String; 4] {
        let [ours, theirs] = &self.sides;
        [&self.base, ours, theirs, &self.merged].map(|w| w.render(self.layout))
    }

    fn lang(&self) -> Language {
        match self.layout.tsx {
            true => Language::Tsx,
            false => Language::TypeScript,
        }
    }
}

/// Why a class that a merge brings to a new member is not reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Near {
    Optional,
    Object,
    Own,
    Inherited,
    Abstract,
    Class(Unknown),
    Iface(Unknown),
}

/// A finding's symbol, the index of its side, and its message as far as it
/// names the members and the class.
type Seen = (String, usize, String);

fn unknowns() -> impl Strategy<Value = Unknown> {
    prop::sample::select(vec![
        Unknown::Imported,
        Unknown::Repeated,
        Unknown::Computed,
    ])
}

fn edits() -> impl Strategy<Value = Edit> {
    let (n, name) = (0usize..60, 0..NAMES.len());
    let required = || prop::bool::weighted(0.65);
    let members = prop::collection::vec((name.clone(), required()), 0..3);
    prop_oneof![
        10 => (n.clone(), name, required()).prop_map(|(i, m, r)| Edit::Member(i, m, r)),
        2 => (n.clone(), n.clone()).prop_map(|(i, m)| Edit::Require(i, m)),
        3 => (n.clone(), n.clone()).prop_map(|(i, b)| Edit::Extend(i, b)),
        2 => (n.clone(), members, prop::option::of(n.clone()))
            .prop_map(|(i, m, b)| Edit::ExtendNew(i, m, b)),
        1 => (n, unknowns()).prop_map(|(i, u)| Edit::Hide(i, u)),
    ]
}

fn raw_classes() -> impl Strategy<Value = RawClass> {
    (
        prop::option::of(0usize..60),
        prop::collection::vec(0usize..60, 0..4),
        prop::collection::vec(0..NAMES.len(), 0..3),
        prop::option::weighted(0.2, unknowns()),
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.1),
        prop::bool::weighted(0.15),
        any::<u16>(),
    )
        .prop_map(
            |(base, implements, members, unknown, is_abstract, sloppy, far, style)| RawClass {
                base,
                implements,
                members,
                unknown,
                is_abstract,
                sloppy,
                far,
                style: style.into(),
            },
        )
}

fn raw_sides() -> impl Strategy<Value = RawSide> {
    (
        prop::collection::vec(edits(), 0..5),
        prop::collection::vec((0usize..60, 0usize..60), 0..3),
        prop::collection::vec(raw_classes(), 0..3),
    )
        .prop_map(|(edits, implements, classes)| RawSide {
            edits,
            implements,
            classes,
        })
}

fn cases() -> impl Strategy<Value = Case> {
    (
        1usize..5,
        prop::collection::vec(edits(), 0..8),
        prop::collection::vec(raw_classes(), 1..4),
        [raw_sides(), raw_sides()],
        any::<[bool; 3]>(),
    )
        .prop_map(|(ifaces, edits, classes, sides, layout)| {
            let [reversed, classes_first, tsx] = layout;
            let layout = Layout {
                reversed,
                classes_first,
                tsx,
            };
            Case::new(ifaces, &edits, &classes, &sides, layout)
        })
}

fn missing_members(lang: Language, [base, ours, theirs, merged]: [&str; 4]) -> Vec<Finding> {
    let mut found = check(lang, base, ours, theirs, merged);
    found.retain(|f| f.kind == FindingKind::MissingField);
    found
}

fn seen(found: &[Finding]) -> Vec<Seen> {
    let mut out: Vec<Seen> = found
        .iter()
        .map(|f| {
            let side = match f.side {
                Some(MergeSide::Ours) => 0,
                Some(MergeSide::Theirs) => 1,
                None => 2,
            };
            let end = f.message.find("which implements").unwrap_or(f.message.len());
            (f.symbol.clone(), side, f.message[..end].to_string())
        })
        .collect();
    out.sort();
    out
}

/// The same findings with the sides' names exchanged.
fn swapped(found: Vec<Seen>) -> Vec<Seen> {
    let mut out: Vec<Seen> = found
        .into_iter()
        .map(|(symbol, side, text)| {
            let (_, rest) = text.split_once(' ').expect("a side's name comes first");
            let label = ["theirs", "ours"][side];
            (symbol, 1 - side, format!("{label} {rest}"))
        })
        .collect();
    out.sort();
    out
}

fn context(versions: &[String; 4]) -> String {
    ["base", "ours", "theirs", "merged"]
        .iter()
        .zip(versions)
        .map(|(label, text)| format!("--- {label}\n{text}"))
        .collect()
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn broken_classes_are_reported_and_valid_ones_never(c in cases()) {
        let texts = c.texts();
        let [base, ours, theirs, merged] = texts.each_ref().map(String::as_str);
        let found = seen(&missing_members(c.lang(), [base, ours, theirs, merged]));
        prop_assert_eq!(&found, &c.expected(), "{}", context(&texts));

        let back = seen(&missing_members(c.lang(), [base, theirs, ours, merged]));
        prop_assert_eq!(swapped(back), found.clone(), "swapped\n{}", context(&texts));

        let path = if c.layout.tsx { "src/a.tsx" } else { "src/a.ts" };
        let mut in_merge = check_merge(&[FileVersions { path, base, ours, theirs, merged }]);
        in_merge.retain(|f| f.kind == FindingKind::MissingField);
        prop_assert!(in_merge.iter().all(|f| f.path.as_deref() == Some(path)));
        prop_assert_eq!(seen(&in_merge), found, "check_merge\n{}", context(&texts));
    }

    #[test]
    fn one_sided_merges_have_no_finding(c in cases()) {
        let [base, ours, _, merged] = c.texts();
        // The united text stands for one side that made all the edits. The
        // check skips a merge that equals one side; a comment on the other
        // side gets past that.
        for (side, note) in [(&merged, ""), (&merged, "\n// A note.\n"), (&ours, "\n// A note.\n")] {
            let (noted, result) = (format!("{base}{note}"), format!("{side}{note}"));
            for (a, b) in [(side, &noted), (&noted, side)] {
                let found = missing_members(c.lang(), [&base, a, b, &result]);
                prop_assert!(found.is_empty(), "{found:#?}\n{base}--- side\n{side}");
            }
        }
    }
}

#[test]
fn generator_reaches_the_check() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    const CASES: usize = 1024;
    let (mut broken, mut near) = (0, 0);
    // Cases with a broken class, by what the merge did to it.
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    let mut nears: BTreeMap<Near, usize> = BTreeMap::new();
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        // Without this a valid case could pass because it doesn't parse.
        for text in c.texts() {
            let parsed = yonk_core::parse::parse_entities(c.lang(), &text);
            assert!(parsed.is_ok(), "doesn't parse\n{text}");
        }
        let near_misses = c.near_misses();
        let found = c.expected();
        broken += usize::from(!found.is_empty());
        near += usize::from(found.is_empty() && !near_misses.is_empty());
        for reason in near_misses {
            *nears.entry(reason).or_default() += 1;
        }
        let mut reached = BTreeSet::new();
        for (class, iface) in c.pairs() {
            if !c.judged(class, iface) {
                continue;
            }
            for m in c.newly_lacks(class, iface) {
                let merged = &c.merged;
                reached.insert(match c.base.classes.contains_key(&class) {
                    true => "implements added",
                    false => "class added",
                });
                reached.insert(match merged.ifaces[&iface].members.contains_key(&m) {
                    true => "own member",
                    false => "inherited member",
                });
                if c.base.ifaces.contains_key(&iface) && c.base.shape(iface).unwrap().contains_key(&m) {
                    reached.insert("optional made required");
                }
                if merged.classes[&class].base.is_some() {
                    reached.insert("class with a base");
                }
                if merged.classes[&class].far {
                    reached.insert("imported type listed too");
                }
            }
            let already = c.sides.iter().any(|s| !s.lacks(class, iface).is_empty());
            if already {
                reached.insert("already broken");
            }
        }
        if found.iter().any(|f| f.2.contains("members")) {
            reached.insert("several members");
        }
        if found.iter().any(|f| f.1 == 0) && found.iter().any(|f| f.1 == 1) {
            reached.insert("both sides blamed");
        }
        for kind in reached {
            *kinds.entry(kind).or_default() += 1;
        }
    }
    eprintln!("{broken} broken, {near} near misses of {CASES}\n{kinds:#?}\n{nears:#?}");
    assert!(broken * 10 >= CASES, "{broken} broken");
    assert!(near * 10 >= CASES, "{near} near misses");
    assert_eq!(kinds.len(), 10, "{kinds:?}");
    assert!(kinds.values().all(|n| *n >= 5), "{kinds:?}");
    assert_eq!(nears.len(), 11, "{nears:?}");
    assert!(nears.values().all(|n| *n >= 10), "{nears:?}");
}
