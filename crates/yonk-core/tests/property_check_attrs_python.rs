//! Check lost Python attributes (`checks/attrs_python.rs`) against a model of
//! what may define `self.x`: one side removes the last store of an attribute
//! in a generated family of classes, the other adds reads of it. The model
//! builds the merged text itself.
//!
//! The shapes the check gets wrong are left out by [`Case::restrict`],
//! [`others`], [`cases`] and [`Kind::forms`]; each says which.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};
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

const ATTRS: [&str; 3] = ["size", "kind", "note"];
/// Not in the order of the classes, which the check sorts by name.
const CLASSES: [&str; 4] = ["Node", "Leaf", "Tree", "Bush"];
const PATHS: [&str; 2] = ["pkg/model.py", "pkg/usage.py"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Side(MergeSide),
    Merged,
}
use Version::*;

fn other(side: MergeSide) -> MergeSide {
    match side {
        Ours => Theirs,
        Theirs => Ours,
    }
}

/// Which versions hold a piece of code.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Always,
    RemovedBy(MergeSide),
    AddedBy(MergeSide),
}
use When::*;

impl When {
    fn holds(self, version: Version) -> bool {
        match self {
            Always => true,
            RemovedBy(side) => version == Base || version == Side(other(side)),
            AddedBy(side) => version == Merged || version == Side(side),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// `self.x` gets a value.
    Store,
    /// `x` is named in the class body.
    Var,
    /// `del self.x` or `self.x: int`: no value, but a hint that something
    /// else sets it.
    Valueless,
    /// Raises when `x` is undefined.
    Read,
    /// Like a read, but may not raise, or not be of this class's `x`.
    Guarded,
    /// A store through another receiver.
    Foreign,
    /// `x` is tested or read by a string.
    Tested,
    /// Attributes are set by computed name.
    Dynamic,
    /// The class handles missing attributes itself.
    Doubt,
    /// `self` is given to a function that may set anything.
    Handoff,
}
use Kind::*;

/// The form of [`Store`] the grammar reads as `(*self).x`.
const STARRED: usize = 4;
/// The last form of [`Var`] sets nothing outside a dataclass.
const BARE_VAR: usize = 4;
/// The first forms of [`Foreign`] stand outside the class.
const MODULE_FOREIGN: usize = 3;

impl Kind {
    /// The ways to write it. `ATTR`, `CLASS` and `ID` are filled in. What is
    /// no class member by itself goes into a method ([`Kind::is_body`]).
    fn forms(self) -> &'static [&'static str] {
        match self {
            Store => &[
                "self.ATTR = 1",
                "self.ATTR: int = 1",
                "self.ATTR, rest = pair()",
                "[rest, (self.ATTR, last)] = pair()",
                "*self.ATTR, last = pair()",
                "rest = self.ATTR = 1",
                "with make() as self.ATTR:\n    pass",
                "for self.ATTR in make():\n    pass",
                "if ready():\n    self.ATTR = 1",
                "def later():\n    self.ATTR = 1\nlater()",
            ],
            Var => &[
                "ATTR = 1",
                "ATTR: int = 1",
                "if FLAG:\n    ATTR = 1",
                "@property\ndef ATTR(self):\n    return 1",
                "ATTR: int",
            ],
            Valueless => &["del self.ATTR", "del rest, self.ATTR", "self.ATTR: int"],
            Read => &[
                "return self.ATTR",
                "self.ATTR += 1",
                "self.ATTR[0] = 1",
                "self.ATTR.inner = 1",
                "return lambda y: self.ATTR + y",
                "return f\"{self.ATTR}\"",
                "return [y + self.ATTR for y in make()]",
                "def inner():\n    return self.ATTR\nreturn inner",
                "try:\n    return self.ATTR\nfinally:\n    ready()",
                "if self.ATTR:\n    ready()",
            ],
            Guarded => &[
                "def mID(self):\n    try:\n        return self.ATTR\n    except Exception:\n        return 1",
                "def mID(self):\n    with suppress(Exception):\n        return self.ATTR",
                "def mID(self, peer):\n    return peer.ATTR",
                "@staticmethod\ndef mID(self):\n    return self.ATTR",
                "@classmethod\ndef mID(cls):\n    return cls.ATTR",
                "@retry\ndef mID(self):\n    return self.ATTR",
                "def mID(self):\n    def inner(self):\n        return self.ATTR\n    return inner",
                "def mID(self):\n    return lambda self: self.ATTR",
                "def mID(self):\n    self = make()\n    return self.ATTR",
                "def mID(self):\n    return [self.ATTR for self in make()]",
            ],
            Foreign => &[
                "def fID(obj):\n    obj.ATTR = 1",
                "CLASS.ATTR = 1",
                "for obj in make():\n    obj.ATTR, rest = pair()",
                "def mID(self, peer):\n    peer.ATTR = 1",
                "def mID(self):\n    self.peer.ATTR = 1",
                // Restricted: a plain `type(self).x = 1` is a false alarm, as
                // the grammar reads it as a `type` statement.
                "def mID(self):\n    type(self).ATTR, rest = pair()",
                "def mID(self):\n    self.__class__.ATTR = 1",
                "@classmethod\ndef mID(cls):\n    cls.ATTR = 1",
                "def mID(self):\n    def inner(self):\n        self.ATTR = 1\n    return inner",
            ],
            Tested => &[
                "if hasattr(self, 'ATTR'):\n    ready()",
                "ready(getattr(self, \"ATTR\", None))",
            ],
            Dynamic => &[
                "setattr(self, key(), 1)",
                "object.__setattr__(self, key(), 1)",
                "self.__dict__.update(make())",
                "vars(self).update(make())",
                "ready(hasattr(self, key()))",
            ],
            Doubt => &[
                "__slots__ = ('ATTR', 'peer')",
                "def __getattr__(self, name):\n    return 1",
                "def __getattribute__(self, name):\n    return 1",
                "def mID(self):\n    try:\n        ready()\n    except AttributeError:\n        pass",
            ],
            Handoff => &["fillID(self)", "ready(owner=self)\nfillID(1, self)"],
        }
    }

    fn is_body(self) -> bool {
        matches!(
            self,
            Store | Valueless | Read | Tested | Dynamic | Handoff
        )
    }
}

/// A piece of code about one attribute, in one class.
#[derive(Clone, Copy, Debug)]
struct Item {
    kind: Kind,
    form: usize,
    attr: usize,
    class: usize,
    when: When,
    /// In `__init__`, not in a method of its own.
    init: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Parent {
    None,
    Object,
    /// An earlier class of the file.
    Class(usize),
    Unknown(usize),
}
const UNKNOWN_PARENTS: [&str; 4] = [
    "(Outside)",
    "(lib.Outside)",
    "(metaclass=Meta)",
    "(Outside[int])",
];

#[derive(Clone, Copy, Debug)]
struct Head {
    parent: Parent,
    decorator: usize,
}
const DECORATORS: [&str; 4] = [
    "",
    "@dataclass\n",
    "@dataclasses.dataclass(eq=False)\n",
    "@register\n",
];
const UNKNOWN_DECORATOR: usize = 3;

impl Head {
    fn dataclass(self) -> bool {
        matches!(self.decorator, 1 | 2)
    }

    fn unknown(self) -> bool {
        self.decorator == UNKNOWN_DECORATOR || matches!(self.parent, Parent::Unknown(_))
    }
}

/// What a second file of the merge holds.
#[derive(Clone, Copy, Debug)]
struct Elsewhere {
    /// A subclass of `class`, not a store through any receiver.
    extends: bool,
    class: usize,
    attr: usize,
    when: When,
}

/// Why a new read of an attribute whose store went away is no finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Excuse {
    /// The class gave it no value in base: the read was broken from the start.
    NeverDefined,
    /// The class still sets it.
    SameClass,
    Relative,
    Valueless,
    Foreign,
    Tested,
    Dynamic,
    /// The form of [`Kind::Doubt`].
    Doubt(usize),
    UnknownParent,
    UnknownDecorator,
    /// No read surely raises.
    Guarded,
    /// The removing side reads it too.
    BrokenAlone,
    Handoff,
    StoredElsewhere,
    ExtendedElsewhere,
}

#[derive(Clone, Debug)]
struct Case {
    heads: Vec<Head>,
    items: Vec<Item>,
    elsewhere: Option<Elsewhere>,
}

impl Case {
    /// The first class above `class` in this file.
    fn root(&self, class: usize) -> usize {
        match self.heads[class].parent {
            Parent::Class(up) => self.root(up),
            _ => class,
        }
    }

    fn related(&self, a: usize, b: usize) -> bool {
        self.root(a) == self.root(b)
    }

    fn at(&self, version: Version) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(move |i| i.when.holds(version))
    }

    /// Whether `class` itself gives `attr` a value.
    fn sets(&self, class: usize, attr: usize, version: Version) -> bool {
        self.at(version)
            .any(|i| (i.class, i.attr) == (class, attr) && self.valued(i))
    }

    fn valued(&self, i: &Item) -> bool {
        match i.kind {
            Store => true,
            Var => i.form != BARE_VAR || self.heads[i.class].dataclass(),
            _ => false,
        }
    }

    /// Why nothing in the merged first file says that `attr` is undefined.
    fn definitions(&self, class: usize, attr: usize) -> BTreeSet<Excuse> {
        self.at(Merged)
            .filter(|i| i.attr == attr)
            .filter_map(|i| match i.kind {
                Foreign => Some(Excuse::Foreign),
                Tested => Some(Excuse::Tested),
                Store | Var | Valueless if !self.related(i.class, class) => None,
                Store | Var | Valueless if !self.valued(i) => Some(Excuse::Valueless),
                Store | Var if i.class == class => Some(Excuse::SameClass),
                Store | Var => Some(Excuse::Relative),
                _ => None,
            })
            .collect()
    }

    /// The side that took the value of `attr` in `class` away.
    fn remover(&self, class: usize, attr: usize) -> Option<MergeSide> {
        self.items
            .iter()
            .filter(|i| (i.class, i.attr) == (class, attr))
            .find_map(|i| match i.when {
                RemovedBy(side) if i.kind != Read => Some(side),
                _ => None,
            })
    }

    /// Each (class, attribute) one side removes and the other reads anew,
    /// with the removing side and why that is fine. The model: it is broken
    /// when there is no excuse.
    fn suspects(&self) -> Vec<(usize, usize, MergeSide, BTreeSet<Excuse>)> {
        let mut out = Vec::new();
        for class in 0..self.heads.len() {
            for attr in 0..ATTRS.len() {
                let Some(remover) = self.remover(class, attr) else {
                    continue;
                };
                let here = |i: &&Item| (i.class, i.attr) == (class, attr);
                let mut added = self
                    .items
                    .iter()
                    .filter(here)
                    .filter(|i| i.when == AddedBy(other(remover)));
                if !added.any(|i| matches!(i.kind, Read | Guarded)) {
                    continue;
                }
                let mut why = self.definitions(class, attr);
                if !self.sets(class, attr, Base) {
                    why.insert(Excuse::NeverDefined);
                }
                if !self.at(Merged).filter(here).any(|i| i.kind == Read) {
                    why.insert(Excuse::Guarded);
                }
                if self.at(Side(remover)).filter(here).any(|i| i.kind == Read) {
                    why.insert(Excuse::BrokenAlone);
                }
                // What the file doesn't explain, in any version.
                for i in &self.items {
                    match i.kind {
                        Dynamic => why.insert(Excuse::Dynamic),
                        Doubt if self.related(i.class, class) => why.insert(Excuse::Doubt(i.form)),
                        Handoff if i.class == class && i.when == AddedBy(remover) => {
                            why.insert(Excuse::Handoff)
                        }
                        _ => false,
                    };
                }
                for (i, head) in self.heads.iter().enumerate() {
                    if self.related(i, class) && head.unknown() {
                        why.insert(match head.parent {
                            Parent::Unknown(_) => Excuse::UnknownParent,
                            _ => Excuse::UnknownDecorator,
                        });
                    }
                }
                match self.elsewhere.filter(|e| e.when.holds(Merged)) {
                    Some(e) if e.extends && e.class == class => {
                        why.insert(Excuse::ExtendedElsewhere);
                    }
                    Some(e) if !e.extends && e.attr == attr => {
                        why.insert(Excuse::StoredElsewhere);
                    }
                    _ => {}
                }
                out.push((class, attr, remover, why));
            }
        }
        out
    }

    /// Leave out what the check gets wrong, and nothing else.
    fn restrict(mut self) -> Self {
        // Missed: a new read in a relative of the class that lost the store.
        for at in 0..self.items.len() {
            let i = self.items[at];
            if i.kind != Read
                || self.sets(i.class, i.attr, Base)
                || !self.definitions(i.class, i.attr).is_empty()
            {
                continue;
            }
            let owner = (0..self.heads.len())
                .find(|&c| self.related(c, i.class) && self.sets(c, i.attr, Base));
            if let Some(owner) = owner {
                self.items[at].class = owner;
            }
        }
        // Missed: a starred store that goes away or is in an unrelated class.
        // It stays where it must keep the check silent.
        let suspects = self.suspects();
        for at in 0..self.items.len() {
            let i = self.items[at];
            let mut of_attr = suspects.iter().filter(|s| s.1 == i.attr);
            let kept = i.when.holds(Merged) && of_attr.all(|s| self.related(s.0, i.class));
            if (i.kind, i.form) == (Store, STARRED) && !kept {
                self.items[at].form = 0;
            }
        }
        // Missed: the removing side also adds a `hasattr(self, 'y')`,
        // `getattr(self, 'y')`, `type(self)` or starred store to the class.
        // The check takes it for a helper that may set `x`.
        for i in &mut self.items {
            let harmless = i.kind == Tested
                || (i.kind, i.form) == (Store, STARRED)
                || i.kind.forms()[i.form].contains("type(self)");
            let silences = |s: &(usize, usize, MergeSide, _)| {
                (s.0, AddedBy(s.2)) == (i.class, i.when) && s.1 != i.attr
            };
            if harmless && suspects.iter().any(silences) {
                i.when = Always;
            }
        }
        // False alarm: the store moved to a helper that a relative calls.
        let relative_of_suspect = |class: usize, removers: &[MergeSide]| {
            suspects.iter().any(|(c, _, remover, _)| {
                *c != class && self.related(*c, class) && removers.contains(remover)
            })
        };
        let moved = |i: &Item| match (i.kind, i.when) {
            (Handoff, AddedBy(side)) => relative_of_suspect(i.class, &[side]),
            _ => false,
        };
        let items = self.items.iter().copied().filter(|i| !moved(i)).collect();
        // False alarm: another file extends a subclass of the class.
        let elsewhere = self
            .elsewhere
            .filter(|e| !e.extends || !relative_of_suspect(e.class, &[Ours, Theirs]));
        Case {
            heads: self.heads,
            items,
            elsewhere,
        }
    }

    fn render(&self, version: Version) -> String {
        let text = |id: usize, i: &Item| {
            i.kind.forms()[i.form]
                .replace("ATTR", ATTRS[i.attr])
                .replace("CLASS", CLASSES[i.class])
                .replace("ID", &id.to_string())
        };
        let in_module = |i: &Item| i.kind == Foreign && i.form < MODULE_FOREIGN;
        let mut out = String::from("import dataclasses\nfrom lib import *\n");
        for (class, head) in self.heads.iter().enumerate() {
            let parent = match head.parent {
                Parent::None => String::new(),
                Parent::Object => "(object)".into(),
                Parent::Class(up) => format!("({})", CLASSES[up]),
                Parent::Unknown(form) => UNKNOWN_PARENTS[form].into(),
            };
            let mut init = String::from("def __init__(self):\n    ready()\n");
            let mut members = String::new();
            for (id, i) in self.items.iter().enumerate() {
                if i.class != class || in_module(i) || !i.when.holds(version) {
                    continue;
                }
                let text = text(id, i);
                if !i.kind.is_body() {
                    members += &format!("\n{text}\n");
                } else if i.init {
                    init += &indent(&text);
                } else {
                    members += &format!("\ndef m{id}(self):\n{}", indent(&text));
                }
            }
            out += &format!(
                "\n\n{}class {}{parent}:\n{}",
                DECORATORS[head.decorator],
                CLASSES[class],
                indent(&(init + &members))
            );
        }
        for (id, i) in self.items.iter().enumerate() {
            if in_module(i) && i.when.holds(version) {
                out += &format!("\n\n{}\n", text(id, i));
            }
        }
        out
    }

    fn render_elsewhere(&self, e: Elsewhere, version: Version) -> String {
        let (class, attr) = (CLASSES[e.class], ATTRS[e.attr]);
        let mut out = String::from("from pkg.model import *\n");
        if e.when.holds(version) {
            out += &if e.extends {
                format!("\n\nclass Far({class}):\n    {attr} = 1\n")
            } else {
                format!("\n\ndef far(obj):\n    obj.{attr} = 1\n")
            };
        }
        out
    }

    /// The base, ours, theirs and merged text of each file.
    fn files(&self) -> Vec<[String; 4]> {
        let versions = [Base, Side(Ours), Side(Theirs), Merged];
        let mut files = vec![versions.map(|v| self.render(v))];
        files.extend(
            self.elsewhere
                .map(|e| versions.map(|v| self.render_elsewhere(e, v))),
        );
        files
    }
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|l| match l {
            "" => "\n".into(),
            _ => format!("    {l}\n"),
        })
        .collect()
}

/// Every broken reference, from this check or another, of the versions
/// `pick` puts in the places of base, ours, theirs and merged.
fn findings(files: &[[String; 4]], pick: [usize; 4]) -> Vec<Finding> {
    let mut found = if let [file] = files {
        let [base, ours, theirs, merged] = pick.map(|v| file[v].as_str());
        check(Language::Python, base, ours, theirs, merged)
    } else {
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(PATHS)
            .map(|(file, path)| {
                let [base, ours, theirs, merged] = pick.map(|v| file[v].as_str());
                FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                }
            })
            .collect();
        check_merge(&versions)
    };
    found.retain(|f| f.kind == FindingKind::BrokenReference);
    found
}

/// The class a finding of this check names; `None` for another check's.
fn class_of(f: &Finding) -> Option<&str> {
    let start = format!("`self.{}` of class `", f.symbol);
    f.message.strip_prefix(&start)?.split('`').next()
}

/// This check's findings, as (class, attribute, removing side).
fn own(found: &[Finding]) -> Vec<(String, String, MergeSide)> {
    let mut own: Vec<_> = found
        .iter()
        .filter_map(|f| Some((class_of(f)?.to_string(), f.symbol.clone(), f.side?)))
        .collect();
    own.sort();
    own
}

/// How `kind` is placed relative to the attribute's remover.
fn when(kind: Kind, pick: usize, remover: MergeSide) -> When {
    match (kind, pick % 4) {
        // On the removing side the check takes one for a read.
        (Guarded, _) | (_, 0) => AddedBy(other(remover)),
        (_, 1) => AddedBy(remover),
        (_, 2) => RemovedBy(remover),
        _ => Always,
    }
}

type Pick = (Kind, usize, usize, usize, bool);

/// A kind with a form, a class, a [`when`] and `init`.
fn pick(kind: impl Strategy<Value = Kind>) -> impl Strategy<Value = Pick> {
    (kind, any::<usize>(), any::<usize>(), 0usize..4, any::<bool>())
}

fn heads() -> impl Strategy<Value = Vec<Head>> {
    let parent = prop_oneof![
        30 => Just(None),
        10 => Just(Some(Parent::Object)),
        50 => (0usize..4).prop_map(|up| Some(Parent::Class(up))),
        4 => (0..UNKNOWN_PARENTS.len()).prop_map(|form| Some(Parent::Unknown(form))),
    ];
    let decorator = prop_oneof![60 => Just(0usize), 36 => 1usize..3, 3 => Just(UNKNOWN_DECORATOR)];
    prop::collection::vec((parent, decorator), 1..=CLASSES.len()).prop_map(|heads| {
        let head = |(at, (parent, decorator)): (usize, (Option<Parent>, usize))| Head {
            parent: match parent {
                Some(Parent::Class(_)) if at == 0 => Parent::None,
                Some(Parent::Class(up)) => Parent::Class(up % at),
                parent => parent.unwrap_or(Parent::None),
            },
            decorator,
        };
        heads.into_iter().enumerate().map(head).collect()
    })
}

/// What happens to one attribute: its home class loses `removed`, and the
/// other side adds `read` there. `extras` go anywhere.
#[derive(Clone, Debug)]
struct Plan {
    home: usize,
    remover: MergeSide,
    removed: Pick,
    read: Pick,
    extras: Vec<Pick>,
}

fn plans() -> impl Strategy<Value = Plan> {
    let removed = prop_oneof![8 => Just(Store), 4 => Just(Var), 1 => Just(Valueless)];
    let read = prop_oneof![5 => Just(Read), 1 => Just(Guarded)];
    let extra = prop_oneof![
        6 => Just(Store),
        3 => Just(Var),
        2 => Just(Valueless),
        5 => Just(Read),
        1 => Just(Guarded),
        2 => Just(Foreign),
        2 => Just(Tested),
        1 => Just(Dynamic),
        2 => Just(Doubt),
        2 => Just(Handoff),
    ];
    (
        any::<usize>(),
        prop::sample::select(vec![Ours, Theirs]),
        pick(removed),
        pick(read),
        prop::collection::vec(pick(extra), 0..3),
    )
        .prop_map(|(home, remover, removed, read, extras)| Plan {
            home,
            remover,
            removed,
            read,
            extras,
        })
}

/// Restricted: an unchanged store in another file is no excuse to the check,
/// though it may well set the attribute.
fn others() -> impl Strategy<Value = Option<(bool, usize, usize, When)>> {
    let when = prop::sample::select(vec![
        AddedBy(Ours),
        AddedBy(Theirs),
        RemovedBy(Ours),
        RemovedBy(Theirs),
        Always,
    ]);
    let other = (any::<bool>(), any::<usize>(), any::<usize>(), when)
        .prop_map(|(extends, class, attr, when)| (extends || when == Always, class, attr, when));
    prop::option::weighted(0.25, other)
}

/// Restricted: only one side removes stores of an attribute. When each side
/// removes one of two, the check misses the new read.
fn cases() -> impl Strategy<Value = Case> {
    (
        heads(),
        prop::collection::vec(plans(), 1..=ATTRS.len()),
        others(),
    )
        .prop_map(|(heads, plans, elsewhere)| {
            let n = heads.len();
            let mut items = Vec::new();
            for (attr, p) in plans.iter().enumerate() {
                let item = |(kind, form, class, _, init): Pick, when| Item {
                    kind,
                    form: form % kind.forms().len(),
                    attr,
                    class: class % n,
                    when,
                    // A `return` would end `__init__`.
                    init: init && kind != Read,
                };
                for (pick, when) in [
                    (p.removed, RemovedBy(p.remover)),
                    (p.read, AddedBy(other(p.remover))),
                ] {
                    items.push(Item {
                        class: p.home % n,
                        ..item(pick, when)
                    });
                }
                for &extra in &p.extras {
                    items.push(item(extra, when(extra.0, extra.3, p.remover)));
                }
            }
            Case {
                elsewhere: elsewhere.map(|(extends, class, plan, when)| {
                    let attr = plan % plans.len();
                    // Mostly the class that matters.
                    let home = plans[attr].home % n;
                    Elsewhere {
                        extends,
                        class: if class % 4 == 0 { class / 4 % n } else { home },
                        attr,
                        when,
                    }
                }),
                heads,
                items,
            }
            .restrict()
        })
}

const AS_IS: [usize; 4] = [0, 1, 2, 3];
const SWAPPED: [usize; 4] = [0, 2, 1, 3];

proptest! {
    #![proptest_config(config())]

    #[test]
    fn a_read_is_reported_only_when_nothing_sets_the_attribute(c in cases()) {
        let files = c.files();
        let found = findings(&files, AS_IS);
        let suspects = c.suspects();
        let mut ctx = format!("{found:#?}\n{suspects:?}\n");
        for (file, path) in files.iter().zip(PATHS) {
            for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(file) {
                ctx += &format!("--- {path} {label}\n{text}");
                prop_assert!(parse_entities(Language::Python, text).is_ok(), "{}", ctx);
            }
        }

        // Each broken attribute, with the classes that read it.
        let mut broken: BTreeMap<&str, (MergeSide, Vec<&str>)> = BTreeMap::new();
        for (class, attr, remover, _) in suspects.iter().filter(|s| s.3.is_empty()) {
            let (_, classes) = broken.entry(ATTRS[*attr]).or_insert((*remover, Vec::new()));
            classes.push(CLASSES[*class]);
        }
        for (attr, (remover, classes)) in &broken {
            // Another check may be the one that reports a removed property.
            let of_attr: Vec<_> = found.iter().filter(|f| f.symbol == *attr).collect();
            prop_assert_eq!(of_attr.len(), 1, "{} is broken\n{}", attr, ctx);
            let f = of_attr[0];
            prop_assert_eq!(f.side, Some(*remover), "{}", ctx);
            prop_assert!(class_of(f).iter().all(|c| classes.contains(c)), "{}", ctx);
            prop_assert!(f.path.iter().all(|p| p == PATHS[0]), "{}", ctx);
        }
        for (_, attr, _) in own(&found) {
            prop_assert!(broken.contains_key(attr.as_str()), "{} is fine\n{}", attr, ctx);
        }

        let mut swapped = own(&findings(&files, SWAPPED));
        for (_, _, side) in &mut swapped {
            *side = other(*side);
        }
        prop_assert_eq!(swapped, own(&found), "sides swapped\n{}", ctx);

        for side in [1, 2] {
            for pick in [[0, side, 0, side], [0, 0, side, side]] {
                prop_assert_eq!(own(&findings(&files, pick)), [], "one-sided {:?}\n{}", pick, ctx);
            }
        }
    }
}

#[test]
fn generator_reaches_the_check() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    const SAMPLE: usize = 2048;
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let (mut broken, mut near_misses, mut reported_here) = (0, 0, 0);
    // How often each excuse is the only one.
    let mut excuses: BTreeMap<Excuse, usize> = BTreeMap::new();
    // The forms seen of broken attributes and of those with a single excuse.
    let mut forms: BTreeMap<(bool, Kind), BTreeSet<usize>> = BTreeMap::new();
    let (mut in_family, mut two_files, mut decoys) = (0, 0, 0);
    for _ in 0..SAMPLE {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let suspects = c.suspects();
        let is_broken = suspects.iter().any(|s| s.3.is_empty());
        broken += usize::from(is_broken);
        near_misses += usize::from(!is_broken && !suspects.is_empty());
        for (class, attr, _, why) in &suspects {
            let mut decisive = |kind: Kind| {
                let here = c.items.iter().filter(|i| i.attr == *attr && i.kind == kind);
                let seen = forms.entry((why.is_empty(), kind)).or_default();
                seen.extend(here.map(|i| i.form));
            };
            if let Some(only) = why.first().filter(|_| why.len() == 1) {
                *excuses.entry(*only).or_default() += 1;
                match only {
                    Excuse::SameClass | Excuse::Relative => decisive(Store),
                    Excuse::Guarded => decisive(Guarded),
                    Excuse::Foreign => decisive(Foreign),
                    Excuse::Tested => decisive(Tested),
                    Excuse::Dynamic => decisive(Dynamic),
                    Excuse::Valueless => decisive(Valueless),
                    Excuse::Handoff => decisive(Handoff),
                    _ => {}
                }
            }
            if !why.is_empty() {
                continue;
            }
            for kind in [Store, Var, Read] {
                decisive(kind);
            }
            let family = (0..c.heads.len()).filter(|i| c.related(*i, *class)).count();
            in_family += usize::from(family > 1);
            two_files += usize::from(c.elsewhere.is_some());
            // An unrelated class still sets an attribute of that name.
            decoys += usize::from(c.at(Merged).any(|i| i.attr == *attr && c.valued(i)));
        }
        if is_broken {
            reported_here += usize::from(!own(&findings(&c.files(), AS_IS)).is_empty());
        }
    }
    eprintln!(
        "{SAMPLE} cases: broken {broken} (by this check {reported_here}), near misses \
         {near_misses}; broken in a family {in_family}, with two files {two_files}, with a decoy \
         {decoys}; only excuse {excuses:?}; forms {forms:?}"
    );
    assert!(broken >= SAMPLE / 10 && near_misses >= SAMPLE / 10);
    assert!(reported_here >= SAMPLE / 10);
    assert!(in_family >= 50 && two_files >= 20 && decoys >= 5);
    let all = [
        Excuse::NeverDefined,
        Excuse::SameClass,
        Excuse::Relative,
        Excuse::Valueless,
        Excuse::Foreign,
        Excuse::Tested,
        Excuse::Dynamic,
        Excuse::UnknownParent,
        Excuse::UnknownDecorator,
        Excuse::Guarded,
        Excuse::BrokenAlone,
        Excuse::Handoff,
        Excuse::StoredElsewhere,
        Excuse::ExtendedElsewhere,
    ];
    let doubts = (0..Doubt.forms().len()).map(Excuse::Doubt);
    for excuse in all.into_iter().chain(doubts) {
        let n = excuses.get(&excuse).copied().unwrap_or(0);
        assert!(n >= 3, "{excuse:?} alone decides only {n} times");
    }
    for ((broken, kind), seen) in &forms {
        let left_out = usize::from(*broken && *kind == Store); // `STARRED`
        assert_eq!(
            seen.len(),
            kind.forms().len() - left_out,
            "{kind:?}: {seen:?}"
        );
    }
}
