//! Check missing Python abstract methods (`checks/impls_python.rs`) against a
//! model of what Python does: each side makes methods abstract, defines them,
//! adds bases, subclasses and calls, and a call of a class that still has an
//! abstract method raises a `TypeError`.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, Finding, FindingKind, MergeSide};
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

const METHODS: [&str; 4] = ["load", "save", "scan", "drop"];

/// By class id: four that base may have, then two new ones per side. A class
/// only has bases with a lower id, and the file defines them in this order.
const CLASSES: [&str; 8] = [
    "Store", "Cache", "Index", "Queue", "Disk", "Local", "Remote", "Cloud",
];
const OLD: usize = 4;
const NEW: usize = 2;
/// Stands for `ABC` in a method resolution order.
const ABC: usize = CLASSES.len();

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// What a class body does with one method name.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Empty,
    /// Index into `ABSTRACT`.
    Abstract(usize),
    /// Index into `CONCRETE`.
    Concrete(usize),
}
use Slot::*;

/// `@A` is `abstractmethod` as the file imports it, `NAME` the method.
const ABSTRACT: [&str; 5] = [
    "    @A\n    def NAME(self): ...\n",
    "    @property\n    @A\n    def NAME(self):\n        \"\"\"Doc.\"\"\"\n",
    "    @classmethod\n    @A\n    def NAME(cls): ...\n",
    "    @staticmethod\n    @A\n    def NAME(): ...\n",
    "    @A\n    async def NAME(self): ...\n",
];
/// The first `DEFS` define the method, the others set it in the class body.
const CONCRETE: [&str; 6] = [
    "    def NAME(self):\n        return 1\n",
    "    @property\n    def NAME(self):\n        return 1\n",
    "    async def NAME(self):\n        return 1\n",
    "    NAME = helper\n",
    "    NAME: object = helper\n",
    "    NAME = None\n",
];
const DEFS: usize = 3;

/// What a class has after its bases from the file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Extra {
    Nothing,
    Abc,
    Meta,
    /// A base from a module that is not in the merge.
    Unknown,
    UnknownAttribute,
}

#[derive(Clone, Debug)]
struct Class {
    bases: Vec<usize>,
    extra: Extra,
    slots: [Slot; METHODS.len()],
}

/// Statements that name the class `$T`; `#` makes their own names unique. The
/// first `CREATE` create it, the next `GUARDED` do so where it may fail or
/// never run, and the others only mention it.
const USES: [&str; 9] = [
    "v# = $T()\n",
    "def make_#() -> $T:\n    return $T()\n",
    "keep($T())\n",
    "def show_#(x=None):\n    if x is None:\n        x = $T()\n    return x\n",
    "try:\n    v# = $T()\nexcept TypeError:\n    v# = None\n",
    "with suppress(TypeError):\n    $T()\n",
    "v# = lambda: $T()\n",
    "v# = [$T]\n",
    "def is_#(x):\n    return isinstance(x, $T)\n",
];
const CREATE: usize = 4;
const GUARDED: usize = 3;

#[derive(Clone, Copy, Debug)]
struct Use {
    class: usize,
    /// Index into `USES`.
    form: usize,
}

/// What one side does.
#[derive(Clone, Debug)]
struct Edit {
    /// (class, method, its new state) for classes of base.
    slots: Vec<(usize, usize, Slot)>,
    /// (class, its additional base), both classes of base.
    rebase: Option<(usize, usize)>,
    classes: Vec<Class>,
    uses: Vec<Use>,
}

#[derive(Clone, Debug)]
struct Case {
    classes: Vec<Class>,
    uses: Vec<Use>,
    edits: [Edit; 2],
    /// `import abc` instead of `from abc import ..`.
    qualified: bool,
}

/// One version of the file.
struct Version {
    classes: BTreeMap<usize, Class>,
    /// With the number that makes the names of the use unique.
    uses: Vec<(usize, Use)>,
}

impl Version {
    /// Python's method resolution order (C3) without `object`, or `None` when
    /// Python rejects the class.
    fn mro(&self, id: usize) -> Option<Vec<usize>> {
        let mut out = vec![id];
        let Some(class) = self.classes.get(&id) else {
            return Some(out); // `ABC`
        };
        let mut bases = class.bases.clone();
        if class.extra == Extra::Abc {
            bases.push(ABC);
        }
        let mut lists: Vec<Vec<usize>> = bases.iter().map(|b| self.mro(*b)).collect::<Option<_>>()?;
        lists.push(bases);
        loop {
            lists.retain(|l| !l.is_empty());
            if lists.is_empty() {
                return Some(out);
            }
            let next = lists
                .iter()
                .map(|l| l[0])
                .find(|head| !lists.iter().any(|l| l[1..].contains(head)))?;
            out.push(next);
            for l in &mut lists {
                if l[0] == next {
                    l.remove(0);
                }
            }
        }
    }

    /// The class and its ancestors in the file, in resolution order.
    fn family(&self, id: usize) -> Vec<usize> {
        let mut all = self.mro(id).expect("the generator checks it");
        all.retain(|c| *c != ABC);
        all
    }

    fn slot(&self, class: usize, method: usize) -> Slot {
        self.classes.get(&class).map_or(Empty, |c| c.slots[method])
    }

    fn is_abstract(&self, class: usize, method: usize) -> bool {
        matches!(self.slot(class, method), Abstract(_))
    }

    /// Whether the metaclass of the class is `ABCMeta`.
    fn is_abc(&self, id: usize) -> bool {
        self.family(id)
            .iter()
            .any(|c| matches!(self.classes[c].extra, Extra::Abc | Extra::Meta))
    }

    /// `__abstractmethods__`, computed the way `ABCMeta` does.
    fn abstracts(&self, id: usize) -> BTreeSet<usize> {
        if !self.is_abc(id) {
            return BTreeSet::new();
        }
        let family = self.family(id);
        let inherited = self.classes[&id]
            .bases
            .iter()
            .flat_map(|b| self.abstracts(*b))
            .filter(|m| {
                let found = family.iter().find(|c| self.slot(**c, *m) != Empty);
                found.is_some_and(|c| self.is_abstract(*c, *m))
            });
        (0..METHODS.len())
            .filter(|m| self.is_abstract(id, *m))
            .chain(inherited)
            .collect()
    }

    /// The abstract methods without a definition anywhere in the family. The
    /// check documents that it goes by this, not by the resolution order.
    fn missing(&self, id: usize) -> BTreeSet<usize> {
        let family = self.family(id);
        let mut missing = self.abstracts(id);
        missing.retain(|m| {
            !family
                .iter()
                .any(|c| matches!(self.slot(*c, *m), Concrete(_)))
        });
        missing
    }

    /// The abstract declarations in the family that Python heeds.
    fn declarations(&self, id: usize) -> Vec<(usize, usize)> {
        self.family(id)
            .into_iter()
            .filter(|c| self.is_abc(*c))
            .flat_map(|c| (0..METHODS.len()).map(move |m| (c, m)))
            .filter(|(c, m)| self.is_abstract(*c, *m))
            .collect()
    }

    fn used(&self, id: usize, forms: std::ops::Range<usize>) -> bool {
        self.uses
            .iter()
            .any(|(_, u)| u.class == id && forms.contains(&u.form))
    }

    fn created(&self, id: usize) -> bool {
        self.used(id, 0..CREATE)
    }

    fn text(&self, qualified: bool) -> String {
        let (import, abc) = match qualified {
            true => ("import abc", "abc."),
            false => ("from abc import ABC, ABCMeta, abstractmethod", ""),
        };
        let mut out = format!(
            "{import}\nfrom contextlib import suppress\n\nimport vendor\nfrom vendor import Mixin\n\n\n\
             def helper(self):\n    return 1\n\n\ndef keep(x):\n    return x\n"
        );
        for (id, class) in &self.classes {
            let mut bases: Vec<String> =
                class.bases.iter().map(|b| CLASSES[*b].to_string()).collect();
            match class.extra {
                Extra::Nothing => {}
                Extra::Abc => bases.push(format!("{abc}ABC")),
                Extra::Meta => bases.push(format!("metaclass={abc}ABCMeta")),
                Extra::Unknown => bases.push("Mixin".into()),
                Extra::UnknownAttribute => bases.push("vendor.Mixin".into()),
            }
            let bases = match bases.is_empty() {
                true => String::new(),
                false => format!("({})", bases.join(", ")),
            };
            write!(out, "\n\nclass {}{bases}:\n    \"\"\"Doc.\"\"\"\n", CLASSES[*id]).unwrap();
            for (slot, name) in class.slots.iter().zip(METHODS) {
                let body = match slot {
                    Empty => continue,
                    Abstract(form) => ABSTRACT[*form],
                    Concrete(form) => CONCRETE[*form],
                };
                out.push('\n');
                out += &body
                    .replace("@A", &format!("@{abc}abstractmethod"))
                    .replace("NAME", name);
            }
        }
        for (n, u) in &self.uses {
            out += "\n\n";
            out += &USES[u.form]
                .replace('#', &n.to_string())
                .replace("$T", CLASSES[u.class]);
        }
        out
    }
}

/// What the model says about one class of the merged file.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// It must be reported: the side, and the methods as the message has them.
    Broken(MergeSide, Vec<String>),
    /// It misses methods that one side made abstract, and others.
    Mixed,
    /// It must not be reported.
    Silent(Why),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Why {
    /// No side made a method abstract that the class has, or nothing creates
    /// the class and it would be fine or unknown anyway.
    Unrelated,
    /// Near misses: a side did, but..
    /// ..nothing in the file creates the class,
    NeverCreated,
    /// ..it is only created where that may fail,
    OnlyGuarded,
    /// ..the class defines the method,
    DefinedHere,
    /// ..the class sets it in its body,
    SetHere,
    /// ..a class between the two, or a mixin, has it,
    DefinedBetween,
    /// ..a base is unknown,
    UnknownBase,
    /// ..`ABC` is not among the bases, so Python ignores the decorator.
    NoAbc,
    /// Broken, but left out by the check's documentation:
    /// a class after the abstract one in the resolution order has the method,
    DefinedBehind,
    /// the class has abstract methods of its own, and it is not that one side
    /// made it so and only the other calls it,
    AbstractItself,
    /// one of the sides alone, or base, is broken too,
    BrokenBefore,
    /// no side made the missing method abstract.
    OldMethod,
}
use Why::*;

impl Why {
    fn is_near_miss(self) -> bool {
        (NeverCreated..=NoAbc).contains(&self)
    }
}

impl Case {
    /// Base with the edits of the given sides.
    fn version(&self, sides: [bool; 2]) -> Version {
        let mut classes: BTreeMap<usize, Class> = self.classes.iter().cloned().enumerate().collect();
        let mut uses: Vec<(usize, Use)> = self.uses.iter().copied().enumerate().collect();
        for (i, edit) in self.edits.iter().enumerate().filter(|(i, _)| sides[*i]) {
            for (class, method, slot) in &edit.slots {
                classes.get_mut(class).unwrap().slots[*method] = *slot;
            }
            if let Some((class, base)) = edit.rebase {
                classes.get_mut(&class).unwrap().bases.push(base);
            }
            classes.extend((OLD + i * NEW..).zip(edit.classes.iter().cloned()));
            uses.extend((10 * (i + 1)..).zip(edit.uses.iter().copied()));
        }
        Version { classes, uses }
    }

    /// Base, ours, theirs, merged.
    fn versions(&self) -> [Version; 4] {
        [[false, false], [true, false], [false, true], [true, true]].map(|s| self.version(s))
    }

    fn texts(&self) -> [String; 4] {
        self.versions().map(|v| v.text(self.qualified))
    }

    /// Whether every class exists in Python: no two edits of the same thing,
    /// and a resolution order in every version.
    fn is_valid(&self) -> bool {
        let [ours, theirs] = &self.edits;
        let mut slots = BTreeSet::new();
        ours.slots
            .iter()
            .chain(&theirs.slots)
            .all(|(c, m, _)| slots.insert((*c, *m)))
            && (ours.rebase.is_none() || ours.rebase.map(|r| r.0) != theirs.rebase.map(|r| r.0))
            && self
                .versions()
                .iter()
                .all(|v| v.classes.keys().all(|id| v.mro(*id).is_some()))
    }

    /// The side that made the class itself abstract while the other one added a
    /// call of it, and the methods as the message has them.
    fn made_abstract(
        &self,
        [base, ours, theirs, merged]: &[Version; 4],
        id: usize,
    ) -> Option<(MergeSide, Vec<String>)> {
        let unknown = |c: &usize| {
            let extra = merged.classes[c].extra;
            matches!(extra, Extra::Unknown | Extra::UnknownAttribute)
        };
        if !base.classes.contains_key(&id) || merged.family(id).iter().any(unknown) {
            return None;
        }
        // The abstract declarations behind the methods the class misses.
        let declared = |v: &Version| -> BTreeSet<(usize, usize)> {
            let missing = v.missing(id);
            let mut all = v.declarations(id);
            all.retain(|(_, m)| missing.contains(m));
            all.into_iter().collect()
        };
        let broken = declared(merged);
        if !broken.iter().any(|(c, _)| *c == id) || !base.missing(id).is_empty() {
            return None;
        }
        let sides = [
            (MergeSide::Ours, ours, theirs),
            (MergeSide::Theirs, theirs, ours),
        ];
        let (side, ..) = sides.into_iter().find(|(_, x, y)| {
            // A call in a `try` or a lambda counts as an old one, but not one in
            // a `with suppress(..)`.
            let old_call = x.used(id, 0..CREATE + 1) || x.used(id, CREATE + 2..CREATE + GUARDED);
            y.missing(id).is_empty()
                && broken.is_subset(&declared(x))
                && y.created(id)
                && !old_call
        })?;
        let mut names: Vec<String> = broken
            .iter()
            .map(|(c, m)| format!("{}.{}", CLASSES[*c], METHODS[*m]))
            .collect();
        names.sort();
        Some((side, names))
    }

    fn verdict(&self, versions: &[Version; 4], id: usize) -> Verdict {
        if let Some((side, names)) = self.made_abstract(versions, id) {
            return Verdict::Broken(side, names);
        }
        let [base, ours, theirs, merged] = versions;
        // The side that made a method abstract; `None` for an old one.
        let made_by = |(class, method): &(usize, usize)| match (
            base.is_abstract(*class, *method),
            ours.is_abstract(*class, *method),
            theirs.is_abstract(*class, *method),
        ) {
            (false, true, false) => Some(MergeSide::Ours),
            (false, false, true) => Some(MergeSide::Theirs),
            _ => None,
        };
        let broken_before = [base, ours, theirs].iter().any(|v| {
            v.classes.contains_key(&id) && v.created(id) && !v.missing(id).is_empty()
        });
        let family = merged.family(id);
        let mut declared = merged.declarations(id);
        let new: Vec<_> = declared.iter().filter(|d| made_by(d).is_some()).collect();
        if new.is_empty() {
            let ignored = family
                .iter()
                .flat_map(|c| (0..METHODS.len()).map(move |m| (*c, m)))
                .any(|d| merged.is_abstract(d.0, d.1) && made_by(&d).is_some());
            let broken = merged.created(id) && !merged.missing(id).is_empty();
            return Verdict::Silent(match merged.created(id) {
                true if ignored && !broken => NoAbc,
                true if broken && !broken_before => OldMethod,
                _ => Unrelated,
            });
        }
        if family.iter().any(|c| {
            let extra = merged.classes[c].extra;
            matches!(extra, Extra::Unknown | Extra::UnknownAttribute)
        }) {
            return Verdict::Silent(match merged.created(id) {
                true => UnknownBase,
                false => Unrelated,
            });
        }
        if merged.abstracts(id).is_empty() {
            if !merged.created(id) {
                return Verdict::Silent(Unrelated);
            }
            let own = |m: usize| merged.slot(id, m);
            return Verdict::Silent(match new.iter().map(|(_, m)| own(*m)).next() {
                Some(Concrete(form)) if form < DEFS => DefinedHere,
                Some(Concrete(_)) => SetHere,
                _ => DefinedBetween,
            });
        }
        if (0..METHODS.len()).any(|m| merged.is_abstract(id, m)) {
            return Verdict::Silent(AbstractItself);
        }
        let missing = merged.missing(id);
        if missing.is_empty() {
            return Verdict::Silent(DefinedBehind);
        }
        if !merged.created(id) {
            return Verdict::Silent(match merged.used(id, CREATE..CREATE + GUARDED) {
                true => OnlyGuarded,
                false => NeverCreated,
            });
        }
        if broken_before {
            return Verdict::Silent(BrokenBefore);
        }
        declared.retain(|(_, m)| missing.contains(m));
        let makers: Vec<_> = declared.iter().map(made_by).collect();
        match makers[0] {
            Some(side) if makers.iter().all(|m| *m == Some(side)) => {
                let mut names: Vec<String> = declared
                    .iter()
                    .map(|(c, m)| format!("{}.{}", CLASSES[*c], METHODS[*m]))
                    .collect();
                names.sort();
                Verdict::Broken(side, names)
            }
            _ if makers.iter().all(Option::is_none) => Verdict::Silent(OldMethod),
            _ => Verdict::Mixed,
        }
    }

    /// By class id.
    fn verdicts(&self) -> Vec<(usize, Verdict)> {
        let versions = self.versions();
        let ids = versions[3].classes.keys();
        ids.map(|id| (*id, self.verdict(&versions, *id))).collect()
    }

    /// The check misses a class that lacks a method one side made abstract
    /// when it also lacks one from somewhere else (see `added_by` there), so
    /// no case creates such a class. Everything else in the case stays.
    fn without_mixed(mut self) -> Self {
        for (id, verdict) in self.verdicts() {
            if verdict == Verdict::Mixed {
                let [ours, theirs] = &mut self.edits;
                for uses in [&mut self.uses, &mut ours.uses, &mut theirs.uses] {
                    uses.retain(|u| u.class != id || u.form >= CREATE);
                }
            }
        }
        self
    }
}

fn slots(empty: u32, abstracts: u32, concrete: u32) -> impl Strategy<Value = Slot> + Clone {
    prop_oneof![
        empty => Just(Empty),
        abstracts => (0..ABSTRACT.len()).prop_map(Abstract),
        concrete => (0..CONCRETE.len()).prop_map(Concrete),
    ]
}

/// The class with this id, whose bases are among `known`.
fn class(known: Vec<usize>) -> impl Strategy<Value = Class> {
    let bases = match known.len() {
        0 => Just(Vec::new()).boxed(),
        n => {
            // The last one makes for deeper hierarchies.
            let last = Just(vec![known[n - 1]]);
            let several = prop::sample::subsequence(known, 1..=n.min(2)).prop_shuffle();
            prop_oneof![1 => Just(Vec::new()), 4 => last, 5 => several].boxed()
        }
    };
    let root = prop_oneof![
        12 => Just(Extra::Abc),
        6 => Just(Extra::Meta),
        2 => Just(Extra::Nothing),
        1 => Just(Extra::Unknown),
    ];
    let sub = prop_oneof![
        16 => Just(Extra::Nothing),
        1 => Just(Extra::Abc),
        1 => Just(Extra::Meta),
        1 => Just(Extra::Unknown),
        1 => Just(Extra::UnknownAttribute),
    ];
    (bases, root, sub, prop::array::uniform4(slots(40, 1, 8))).prop_map(
        |(bases, root, sub, slots)| Class {
            extra: if bases.is_empty() { root } else { sub },
            bases,
            slots,
        },
    )
}

fn uses(known: Vec<usize>, n: std::ops::Range<usize>) -> impl Strategy<Value = Vec<Use>> {
    let form = prop_oneof![4 => 0..CREATE, 1 => CREATE..USES.len()];
    // More often a later class, which is less likely to be a base.
    let late = (0..known.len(), 0..known.len()).prop_map(move |(a, b)| known[a.max(b)]);
    let one = (late, form).prop_map(|(class, form)| Use { class, form });
    prop::collection::vec(one, n)
}

fn edit(old: usize, side: usize) -> impl Strategy<Value = Edit> {
    let first = OLD + side * NEW;
    let known = move |new: usize| (0..old).chain(first..first + new).collect::<Vec<_>>();
    let rebase = (1..old, any::<prop::sample::Index>()).prop_map(|(c, b)| (c, b.index(c)));
    // More often an earlier class, which is more likely to have subclasses.
    let early = (0..old, 0..old).prop_map(|(a, b)| a.min(b));
    let slot = (early, 0..METHODS.len(), slots(0, 5, 1));
    (0..=NEW).prop_flat_map(move |new| {
        (
            prop::collection::vec(slot.clone(), 0..3),
            prop::option::weighted(0.2, rebase.clone()),
            (0..new).map(|n| class(known(n))).collect::<Vec<_>>(),
            uses(known(new), 1..4),
        )
            .prop_map(|(slots, rebase, classes, uses)| Edit {
                slots,
                rebase,
                classes,
                uses,
            })
    })
}

fn cases() -> impl Strategy<Value = Case> {
    (2..=OLD)
        .prop_flat_map(|old| {
            (
                (0..old).map(|n| class((0..n).collect())).collect::<Vec<_>>(),
                uses((0..old).collect(), 0..2),
                edit(old, 0),
                edit(old, 1),
                any::<bool>(),
            )
        })
        .prop_map(|(classes, uses, ours, theirs, qualified)| Case {
            classes,
            uses,
            edits: [ours, theirs],
            qualified,
        })
        .prop_filter("not valid Python", Case::is_valid)
        .prop_map(Case::without_mixed)
}

fn findings(base: &str, ours: &str, theirs: &str, merged: &str) -> Vec<Finding> {
    let mut found = check(Language::Python, base, ours, theirs, merged);
    found.retain(|f| f.kind == FindingKind::MissingField);
    found.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    found
}

/// The methods a message names, as `Class.method`.
fn methods(message: &str) -> Vec<String> {
    let quoted = message.split('`').skip(1).step_by(2);
    quoted.filter(|q| q.contains('.')).map(String::from).collect()
}

fn other(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

/// The finding with ours and theirs exchanged.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(other);
    let words = f.message.split(' ').map(|w| match w {
        "ours" => "theirs",
        "theirs" => "ours",
        w => w,
    });
    f.message = words.collect::<Vec<_>>().join(" ");
    f
}

fn show(texts: &[String; 4]) -> String {
    let labels = ["base", "ours", "theirs", "merged"];
    let parts = labels.iter().zip(texts);
    parts.map(|(l, t)| format!("--- {l}\n{t}")).collect()
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn broken_classes_are_reported_once_and_valid_ones_never(c in cases()) {
        let texts = c.texts();
        let [base, ours, theirs, merged] = &texts;
        let found: Vec<_> = findings(base, ours, theirs, merged)
            .into_iter()
            .map(|f| (f.symbol, f.side, methods(&f.message)))
            .collect();
        let verdicts = c.verdicts();
        let mut expected: Vec<_> = verdicts
            .iter()
            .filter_map(|(id, v)| match v {
                Verdict::Broken(side, names) => {
                    Some((CLASSES[*id].to_string(), Some(*side), names.clone()))
                }
                _ => None,
            })
            .collect();
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        prop_assert_eq!(found, expected, "{:?}\n{}", verdicts, show(&texts));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        let texts = c.texts();
        let [base, ours, theirs, _] = &texts;
        for side in [ours, theirs] {
            prop_assert_eq!(findings(base, side, base, side), [], "{}", show(&texts));
            prop_assert_eq!(findings(base, base, side, side), [], "{}", show(&texts));
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let texts = c.texts();
        let [base, ours, theirs, merged] = &texts;
        let found = findings(base, ours, theirs, merged);
        let back: Vec<_> = findings(base, theirs, ours, merged)
            .into_iter()
            .map(swapped)
            .collect();
        prop_assert_eq!(found, back, "{}", show(&texts));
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
    let mut broken = 0;
    // Cases without a finding where one is close.
    let mut near = 0;
    let mut sides = [0; 2];
    // By the distance to the furthest class with a missing method.
    let mut levels = [0; 3];
    // Classes that one side made abstract and the other calls.
    let mut itself = 0;
    let (mut old_class, mut several_methods, mut several_classes) = (0, 0, 0);
    let mut why: BTreeMap<Why, usize> = BTreeMap::new();
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let merged = c.version([true, true]);
        let mut reports = 0;
        let mut close = false;
        for (id, verdict) in c.verdicts() {
            match verdict {
                Verdict::Broken(side, names) => {
                    reports += 1;
                    sides[SIDES.iter().position(|s| *s == side).unwrap()] += 1;
                    old_class += usize::from(id < OLD);
                    several_methods += usize::from(names.len() > 1);
                    let own = format!("{}.", CLASSES[id]);
                    if names.iter().any(|n| n.starts_with(&own)) {
                        itself += 1;
                        continue;
                    }
                    let bases = &merged.classes[&id].bases;
                    let has = |c: &usize| {
                        let class = format!("{}.", CLASSES[*c]);
                        names.iter().any(|n| n.starts_with(&class))
                    };
                    let parents = bases.iter().flat_map(|b| &merged.classes[b].bases);
                    let level = match bases.iter().any(has) {
                        true => 0,
                        false if parents.clone().any(has) => 1,
                        false => 2,
                    };
                    levels[level] += 1;
                }
                Verdict::Silent(w) => {
                    close |= w.is_near_miss();
                    *why.entry(w).or_default() += 1;
                }
                Verdict::Mixed => panic!("the generator leaves it out: {c:?}"),
            }
        }
        broken += usize::from(reports > 0);
        several_classes += usize::from(reports > 1);
        near += usize::from(reports == 0 && close);
    }
    eprintln!(
        "of {CASES}: broken {broken}, near misses {near}; sides {sides:?}, levels {levels:?}, \
         itself {itself}, old class {old_class}, several methods {several_methods}, \
         several classes {several_classes}, silent {why:?}"
    );
    assert!(broken * 10 >= CASES && near * 10 >= CASES);
    assert!(sides.iter().chain(&levels).all(|n| *n >= 5));
    assert!(itself > 0);
    assert!(old_class >= 10 && several_methods >= 5 && several_classes >= 5);
    for w in [
        Unrelated,
        NeverCreated,
        OnlyGuarded,
        DefinedHere,
        SetHere,
        DefinedBetween,
        UnknownBase,
        NoAbc,
        DefinedBehind,
        AbstractItself,
        BrokenBefore,
        OldMethod,
    ] {
        // `OldMethod` takes a new base and a new call from different sides.
        let least = if w == OldMethod { 1 } else { 5 };
        assert!(why.get(&w).is_some_and(|n| *n >= least), "{w:?}: {why:?}");
    }
}
