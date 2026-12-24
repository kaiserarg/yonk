//! Check missing Java abstract methods (`checks/impls_java.rs`) against a
//! model of what `javac` accepts: each side adds methods to interfaces, takes
//! methods out of classes, adds supertypes and new types, and a type that need
//! not be abstract but lacks a method does not compile.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

use proptest::{
    prelude::*,
    sample::Index,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Return type, name and parameter count.
const METHODS: [(&str, &str, usize); 7] = [
    ("int", "load", 0),
    ("int", "load", 1),
    ("int", "save", 1),
    ("int", "save", 2),
    ("int", "size", 0),
    ("String", "name", 0),
    ("String", "toString", 0),
];
/// Every enum has it.
const NAME: usize = 5;
/// Every object has it.
const TO_STRING: usize = 6;

/// By type id: those base may have, then two new ones per side. A type only
/// has supertypes with a lower id.
const TYPES: [&str; 10] = [
    "Store", "Cache", "Index", "Queue", "Disk", "Local", "Remote", "Cloud", "Tape", "Shelf",
];
const OLD: usize = 6;
const NEW: usize = 2;

/// What a type's body has for one method.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Empty,
    Abstract,
    /// A plain method of a class, a `default` one of an interface.
    Body,
    /// Interfaces only, like `Private`: no subtype inherits it.
    Static,
    Private,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Interface,
    AbstractClass,
    Class,
    Record,
    Enum,
    Anonymous,
}

/// A supertype that is not in the merge.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Extra {
    Nothing,
    /// JDK interfaces without methods.
    Cloneable,
    Serializable,
    Unseen,
    UnseenPath,
    UnseenClass,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wrap {
    TopLevel,
    /// In the body of another class.
    Member,
    /// In a method.
    Local,
}

#[derive(Clone, Debug, PartialEq)]
struct Type {
    kind: Kind,
    /// Supertypes of the merge.
    superclass: Option<usize>,
    interfaces: Vec<usize>,
    extra: Extra,
    /// It may have methods the text does not show: an annotation, or for an
    /// enum a constant with a body.
    unclear: bool,
    /// An interface with a type parameter.
    generic: bool,
    wrap: Wrap,
    /// Picks between ways to write the same thing.
    style: usize,
    /// Index into `PACKAGES` and `TREES`, when each type has its file.
    package: usize,
    tree: usize,
    slots: [Slot; METHODS.len()],
}

const PACKAGES: [&str; 2] = ["p", "q"];
/// The second one, the tests of the first, also sees the first one's types.
const TREES: [&str; 3] = ["src/main/java", "src/test/java", "other/src/main/java"];

impl Type {
    fn is_interface(&self) -> bool {
        self.kind == Kind::Interface
    }

    /// Whether `javac` wants every method implemented.
    fn is_concrete(&self) -> bool {
        !matches!(self.kind, Kind::Interface | Kind::AbstractClass)
    }

    fn supers(&self) -> impl Iterator<Item = usize> + '_ {
        self.superclass.iter().chain(&self.interfaces).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    /// One file, checked without a path.
    Single,
    /// A file per type. Types of the other package are imported by name, or
    /// with `*`.
    Files { glob: bool },
}

/// One version of the program.
#[derive(Clone, Debug)]
struct Version(BTreeMap<usize, Type>);

/// An interface and a method of it.
type Member = (usize, usize);

impl Version {
    /// The type and its supertypes in the merge.
    fn family(&self, id: usize) -> BTreeSet<usize> {
        let mut all = BTreeSet::new();
        let mut todo = vec![id];
        while let Some(t) = todo.pop() {
            if all.insert(t) {
                todo.extend(self.0[&t].supers());
            }
        }
        all
    }

    fn slot(&self, id: usize, m: usize) -> Slot {
        self.0.get(&id).map_or(Slot::Empty, |t| t.slots[m])
    }

    /// What the type has for the method from its superclasses and itself.
    fn in_classes(&self, id: usize, m: usize) -> Slot {
        let mut at = Some(id).filter(|id| !self.0[id].is_interface());
        while let Some(t) = at {
            if self.slot(t, m) != Slot::Empty {
                return self.slot(t, m);
            }
            at = self.0[&t].superclass;
        }
        let inherited = m == TO_STRING || (m == NAME && self.0[&id].kind == Kind::Enum);
        match inherited {
            true => Slot::Body,
            false => Slot::Empty,
        }
    }

    /// The interface methods the type inherits that no other one overrides.
    fn in_interfaces(&self, id: usize, m: usize) -> Vec<Slot> {
        let mut all = self.family(id);
        all.retain(|t| {
            self.0[t].is_interface() && matches!(self.slot(*t, m), Slot::Abstract | Slot::Body)
        });
        let overridden = |t: &usize| all.iter().any(|k| k != t && self.family(*k).contains(t));
        all.iter()
            .filter(|t| !overridden(t))
            .map(|t| self.slot(*t, m))
            .collect()
    }

    /// Whether `javac` rejects a concrete type `id` over the method: a class
    /// wins over the interfaces, and those must agree on one body.
    fn lacks(&self, id: usize, m: usize) -> bool {
        match self.in_classes(id, m) {
            Slot::Abstract => true,
            Slot::Empty => {
                let found = self.in_interfaces(id, m);
                found.contains(&Slot::Abstract) || found.len() > 1
            }
            _ => false,
        }
    }

    /// Whether every supertype is in the merge, in a file whose name for it
    /// can't mean another type.
    fn sees_all(&self, id: usize, layout: Layout) -> bool {
        self.family(id).iter().all(|t| {
            let from = &self.0[t];
            let known = matches!(
                from.extra,
                Extra::Nothing | Extra::Cloneable | Extra::Serializable
            );
            known
                && from.supers().all(|s| {
                    let to = &self.0[&s];
                    match layout {
                        Layout::Single => true,
                        Layout::Files { glob } => {
                            (from.tree == to.tree || (from.tree, to.tree) == (1, 0))
                                && (from.package == to.package || !glob)
                        }
                    }
                })
        })
    }

    fn is_unclear(&self, id: usize) -> bool {
        self.family(id).iter().any(|t| self.0[t].unclear)
    }

    /// The types of the family that declare the method in any way.
    fn declarers(&self, id: usize, m: usize) -> Vec<usize> {
        let mut all = self.family(id);
        all.retain(|t| self.slot(*t, m) != Slot::Empty);
        all.into_iter().collect()
    }

    /// Whether the check can be sure that `id` lacks the method, which only
    /// the interface of `member` asks for.
    fn surely_lacks(&self, id: usize, (interface, m): Member, layout: Layout) -> bool {
        self.0[&id].is_concrete()
            && self.sees_all(id, layout)
            && !self.is_unclear(id)
            && self.lacks(id, m)
            && self.declarers(id, m) == [interface]
            && self.0[&interface].is_interface()
    }

    /// Whether some type surely lacks the method.
    fn is_broken(&self, member: Member, layout: Layout) -> bool {
        self.0.keys().any(|id| self.surely_lacks(*id, member, layout))
    }

    /// Give the types from `from` on the methods `javac` asks for.
    fn complete(&mut self, from: usize) {
        let ids: Vec<usize> = self.0.range(from..).map(|(id, _)| *id).collect();
        for id in ids {
            for m in 0..METHODS.len() {
                let inherited = self.in_interfaces(id, m);
                let bad = if self.0[&id].is_concrete() {
                    self.lacks(id, m)
                } else if matches!(self.slot(id, m), Slot::Static | Slot::Private) {
                    // It can't hide a method of an instance.
                    !inherited.is_empty()
                } else {
                    // Interfaces that don't agree.
                    self.in_classes(id, m) == Slot::Empty
                        && inherited.len() > 1
                        && inherited.contains(&Slot::Body)
                };
                if bad {
                    self.0.get_mut(&id).unwrap().slots[m] = Slot::Body;
                }
            }
        }
    }

    /// The type's file, or its part of the only one.
    fn text(&self, id: usize, layout: Layout) -> String {
        let Some(ty) = self.0.get(&id) else {
            return String::new(); // The file is not there.
        };
        let mut out = String::new();
        if let Layout::Files { glob } = layout {
            writeln!(out, "package {};\n", PACKAGES[ty.package]).unwrap();
            let mut imports = BTreeSet::new();
            for s in ty.supers() {
                let package = self.0[&s].package;
                if package != ty.package {
                    let name = if glob { "*" } else { TYPES[s] };
                    imports.insert(format!("import {}.{name};\n", PACKAGES[package]));
                }
            }
            out.extend(imports);
        }
        out += &self.declaration(id, layout);
        out
    }

    fn declaration(&self, id: usize, layout: Layout) -> String {
        let ty = &self.0[&id];
        let name = TYPES[id];
        let refer = |s: usize| match self.0[&s].generic {
            true => format!("{}<String>", TYPES[s]),
            false => TYPES[s].to_string(),
        };
        let mut extends: Vec<String> = ty.superclass.map(refer).into_iter().collect();
        let mut implements: Vec<String> = ty.interfaces.iter().map(|s| refer(*s)).collect();
        match ty.extra {
            Extra::Nothing => {}
            Extra::Cloneable => implements.push("Cloneable".into()),
            Extra::Serializable => implements.insert(0, "java.io.Serializable".into()),
            Extra::Unseen => implements.push("Vendor".into()),
            Extra::UnseenPath => implements.push("vendor.Vendor".into()),
            Extra::UnseenClass => extends.push("Vendor".into()),
        }
        // A record may have a method as the accessor of a component.
        let component = |m: usize| {
            ty.kind == Kind::Record
                && ty.slots[m] == Slot::Body
                && METHODS[m].2 == 0
                && m != TO_STRING
                && (ty.style + m) % 2 == 0
        };
        let mut head = String::new();
        if ty.unclear && ty.kind != Kind::Enum {
            head += "@Data\n";
        }
        if ty.wrap == Wrap::TopLevel && layout != Layout::Single {
            head += "public ";
        }
        head += &match ty.kind {
            Kind::Interface => format!("interface {name}{}", if ty.generic { "<V>" } else { "" }),
            Kind::AbstractClass => format!("abstract class {name}"),
            Kind::Class => format!("class {name}"),
            Kind::Enum => format!("enum {name}"),
            Kind::Record => {
                let components: Vec<String> = (0..METHODS.len())
                    .filter(|m| component(*m))
                    .map(|m| format!("{} {}", METHODS[m].0, METHODS[m].1))
                    .collect();
                format!("record {name}({})", components.join(", "))
            }
            Kind::Anonymous => {
                extends.append(&mut implements);
                format!("Object it = new {}()", extends.remove(0))
            }
        };
        if ty.is_interface() {
            extends.append(&mut implements);
        }
        for (word, list) in [("extends", extends), ("implements", implements)] {
            if !list.is_empty() {
                let comment = if ty.style % 5 == 0 { "/* old */ " } else { "" };
                write!(head, " {word} {comment}{}", list.join(", ")).unwrap();
            }
        }

        let mut body = String::new();
        if ty.kind == Kind::Enum {
            body += match ty.unclear {
                true => "    ONE {}, TWO;\n",
                false => "    ONE, TWO;\n",
            };
        }
        if ty.kind == Kind::Class && ty.style % 3 == 0 {
            body += "    private int count = 0;\n";
        }
        for (m, (result, method, count)) in METHODS.into_iter().enumerate() {
            let form = ty.style + m;
            let params = match (count, form % 2) {
                (0, _) => "",
                (1, 0) => "int key",
                (1, _) => "final int k",
                (_, 0) => "int key, int... rest",
                _ => "int key, int[] rest",
            };
            let modifiers = match (ty.slots[m], ty.is_interface()) {
                (Slot::Empty, _) => continue,
                (Slot::Body, _) if component(m) => continue,
                (Slot::Abstract, true) => {
                    ["", "public ", "public abstract ", "@Deprecated\n    "][form % 4]
                }
                (Slot::Abstract, false) => "public abstract ",
                (Slot::Body, true) => ["default ", "public default "][form % 2],
                (Slot::Body, false) => ["public ", "@Override\n    public "][form % 2],
                (Slot::Static, _) => "static ",
                (Slot::Private, _) => "private ",
            };
            let end = match (ty.slots[m], result) {
                (Slot::Abstract, _) => ";",
                (_, "int") => " {\n        return 1;\n    }",
                _ => " {\n        return \"\";\n    }",
            };
            writeln!(body, "    {modifiers}{result} {method}({params}){end}").unwrap();
        }
        let semicolon = if ty.kind == Kind::Anonymous { ";" } else { "" };
        let text = format!("{head} {{\n{body}}}{semicolon}\n");
        match ty.wrap {
            Wrap::TopLevel => format!("\n{text}"),
            Wrap::Member => format!("\nclass In{name} {{\n{text}}}\n"),
            Wrap::Local => format!("\nclass In{name} {{\n    void run() {{\n{text}    }}\n}}\n"),
        }
    }
}

/// What the model says about one type of the merged program and one method
/// that exactly one side added to an interface of its family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    /// It must be reported.
    Broken,
    // Near misses: the type..
    /// ..need not have it, as it has a body in the interface or is not
    /// inherited,
    NotAbstract,
    /// ..is an abstract class,
    AbstractClass,
    /// ..has a supertype the merge doesn't surely show,
    Unseen,
    /// ..defines it,
    DefinedHere,
    /// ..has a superclass in the merge that defines it,
    Inherited,
    /// ..has it from `Object` or `Enum`,
    BuiltIn,
    /// ..has a `default` method of another interface.
    DefaultBetween,
    // Broken or not, but left out by the check's documentation:
    /// an annotation or a constant with a body,
    Unclear,
    /// another type of the family declares the method too,
    Several,
    /// a type of base, ours or theirs lacks the method already.
    BrokenBefore,
}
use Verdict::*;

impl Verdict {
    fn is_near_miss(self) -> bool {
        (NotAbstract..=DefaultBetween).contains(&self)
    }
}

const ALL: [Verdict; 11] = [
    Broken,
    NotAbstract,
    AbstractClass,
    Unseen,
    DefinedHere,
    Inherited,
    BuiltIn,
    DefaultBetween,
    Unclear,
    Several,
    BrokenBefore,
];

/// One type, one method, and what must happen.
#[derive(Clone, Copy, Debug)]
struct Judged {
    id: usize,
    member: Member,
    /// The side that added the method.
    side: MergeSide,
    verdict: Verdict,
}

/// What a finding tells: its path, the interface, the side that changed it,
/// the methods, and the types as the message has them.
type Report = (
    Option<String>,
    String,
    Option<MergeSide>,
    BTreeSet<String>,
    BTreeSet<String>,
);

/// Path, then base, ours, theirs and merged.
type File = (Option<String>, [String; 4]);

#[derive(Clone, Debug)]
struct Case {
    layout: Layout,
    /// Base, ours, theirs, merged.
    versions: [Version; 4],
}

impl Case {
    fn path(&self, id: usize) -> Option<String> {
        let ty = &self.versions[3].0[&id];
        (self.layout != Layout::Single).then(|| {
            let (tree, package) = (TREES[ty.tree], PACKAGES[ty.package]);
            format!("{tree}/{package}/{}.java", TYPES[id])
        })
    }

    fn files(&self) -> Vec<File> {
        let ids: Vec<usize> = self.versions[3].0.keys().copied().collect();
        let text = |id: usize| self.versions.each_ref().map(|v| v.text(id, self.layout));
        if self.layout != Layout::Single {
            return ids.iter().map(|id| (self.path(*id), text(*id))).collect();
        }
        let mut all: [String; 4] = Default::default();
        for id in ids {
            for (all, one) in all.iter_mut().zip(text(id)) {
                *all += &one;
            }
        }
        vec![(None, all)]
    }

    /// The side that alone gave the interface this method, or made it what it
    /// is in the merged text.
    fn added_by(&self, (interface, m): Member) -> Option<MergeSide> {
        let [base, ours, theirs, _] = &self.versions;
        if !base.0.contains_key(&interface) {
            return None; // A new interface.
        }
        let [base, ours, theirs] = [base, ours, theirs].map(|v| v.slot(interface, m));
        match (ours != base, theirs != base) {
            (true, false) => Some(MergeSide::Ours),
            (false, true) => Some(MergeSide::Theirs),
            _ => None,
        }
    }

    fn grower(&self, side: MergeSide) -> &Version {
        match side {
            MergeSide::Ours => &self.versions[1],
            MergeSide::Theirs => &self.versions[2],
        }
    }

    fn verdict(&self, id: usize, member: Member) -> Verdict {
        let merged = &self.versions[3];
        let (interface, m) = member;
        if merged.slot(interface, m) != Slot::Abstract {
            return NotAbstract;
        }
        if !merged.0[&id].is_concrete() {
            return AbstractClass;
        }
        if !merged.sees_all(id, self.layout) {
            return Unseen;
        }
        if !merged.lacks(id, m) {
            return if merged.slot(id, m) == Slot::Body {
                DefinedHere
            } else if merged.in_classes(id, m) == Slot::Empty {
                DefaultBetween
            } else if merged.declarers(id, m).iter().any(|t| !merged.0[t].is_interface()) {
                Inherited
            } else {
                BuiltIn
            };
        }
        if merged.is_unclear(id) {
            return Unclear;
        }
        if !merged.surely_lacks(id, member, self.layout) {
            return Several;
        }
        match self.versions[..3].iter().any(|v| v.is_broken(member, self.layout)) {
            true => BrokenBefore,
            false => Broken,
        }
    }

    fn judged(&self) -> Vec<Judged> {
        let merged = &self.versions[3];
        let mut out = Vec::new();
        for (&id, ty) in &merged.0 {
            if ty.is_interface() {
                continue;
            }
            for interface in merged.family(id) {
                if !merged.0[&interface].is_interface() {
                    continue;
                }
                for m in 0..METHODS.len() {
                    let member = (interface, m);
                    let side = self.added_by(member);
                    let Some(side) = side.filter(|_| merged.slot(interface, m) != Slot::Empty)
                    else {
                        continue;
                    };
                    out.push(Judged {
                        id,
                        member,
                        side,
                        verdict: self.verdict(id, member),
                    });
                }
            }
        }
        out
    }

    /// Whether the side that added the method did not know that the type
    /// would need it.
    fn is_news(&self, j: &Judged) -> bool {
        let grower = self.grower(j.side);
        !grower.0.contains_key(&j.id) || !grower.family(j.id).contains(&j.member.0)
    }

    /// The findings there must be: one for each file, interface and side.
    fn expected(&self) -> Vec<Report> {
        let mut out: BTreeMap<_, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
        for j in self.judged() {
            if j.verdict != Broken {
                continue;
            }
            let ty = &self.versions[3].0[&j.id];
            let word = match ty.kind {
                Kind::Record => "record",
                Kind::Enum => "enum",
                _ => "class",
            };
            let known = self.grower(j.side).0.contains_key(&j.id);
            let label = match (ty.kind, known) {
                (Kind::Anonymous, _) => "an anonymous class".to_string(),
                (_, true) => format!("{word} `{}`", TYPES[j.id]),
                (_, false) => {
                    format!("{word} `{}` from {}", TYPES[j.id], side_name(other(j.side)))
                }
            };
            let interface = TYPES[j.member.0].to_string();
            let key = (self.path(j.id), interface, side_name(j.side));
            let (methods, types) = out.entry(key).or_default();
            methods.insert(METHODS[j.member.1].1.to_string());
            types.insert(label);
        }
        out.into_iter()
            .map(|((path, interface, side), (methods, types))| {
                let side = SIDES.into_iter().find(|s| side_name(*s) == side);
                (path, interface, side, methods, types)
            })
            .collect()
    }
}

fn side_name(side: MergeSide) -> &'static str {
    match side {
        MergeSide::Ours => "ours",
        MergeSide::Theirs => "theirs",
    }
}

fn other(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

/// A type before its supertypes are known.
#[derive(Clone, Debug)]
struct Draft {
    ty: Type,
    superclass: Option<Index>,
    interfaces: Vec<Index>,
}

/// What one side does.
#[derive(Clone, Debug)]
struct Edit {
    /// (interface, method, its new state)
    adds: Vec<(Index, usize, Slot)>,
    /// (class, one of its methods) to take out.
    removes: Vec<(Index, Index)>,
    /// (type, its additional interface)
    rebase: Option<(Index, Index)>,
    /// `rebase` picks the type among the interfaces only.
    rebase_interface: bool,
    drafts: Vec<Draft>,
    /// The side does not implement what it added in the types that were there.
    careless: bool,
}

/// Make the draft a type `javac` accepts below the types of `known`.
fn build(draft: &Draft, known: &Version) -> Type {
    let of = |is: fn(&Type) -> bool| -> Vec<usize> {
        let found = known.0.iter().filter(|(_, t)| is(t));
        found.map(|(id, _)| *id).collect()
    };
    let interfaces = of(Type::is_interface);
    let classes = of(|t| matches!(t.kind, Kind::Class | Kind::AbstractClass));
    let mut ty = draft.ty.clone();
    if !interfaces.is_empty() {
        for i in &draft.interfaces {
            let i = interfaces[i.index(interfaces.len())];
            if !ty.interfaces.contains(&i) {
                ty.interfaces.push(i);
            }
        }
    }
    let extends = matches!(ty.kind, Kind::Class | Kind::AbstractClass | Kind::Anonymous);
    if extends && !classes.is_empty() {
        ty.superclass = draft.superclass.map(|i| classes[i.index(classes.len())]);
    }
    if ty.kind == Kind::Anonymous {
        // `new` takes one type.
        ty.interfaces.truncate(usize::from(ty.superclass.is_none()));
        ty.extra = Extra::Nothing;
        ty.unclear = false;
        if ty.supers().next().is_none() {
            ty.kind = Kind::Class;
        }
    }
    if ty.extra == Extra::UnseenClass && (ty.kind != Kind::Class || ty.superclass.is_some()) {
        ty.extra = Extra::Unseen;
    }
    if ty.is_interface() {
        ty.unclear = false;
        ty.wrap = Wrap::TopLevel;
    } else {
        ty.generic = false;
        if ty.kind == Kind::Anonymous && ty.wrap == Wrap::TopLevel {
            ty.wrap = Wrap::Member;
        }
    }
    for (m, slot) in ty.slots.iter_mut().enumerate() {
        *slot = match (*slot, ty.kind) {
            (s, Kind::Interface) => interface_slot(m, s),
            (Slot::Body, Kind::Enum) if m == NAME => Slot::Empty, // It is final.
            (Slot::Body, _) => Slot::Body,
            (Slot::Abstract, Kind::AbstractClass) if ty.style % 4 == 0 => Slot::Abstract,
            _ => Slot::Empty,
        };
    }
    ty
}

/// An interface can't give a method of `Object` a body.
fn interface_slot(m: usize, slot: Slot) -> Slot {
    match slot {
        Slot::Empty => Slot::Empty,
        _ if m == TO_STRING => Slot::Abstract,
        slot => slot,
    }
}

impl Edit {
    fn apply(&self, base: &Version, side: usize) -> Version {
        let mut out = base.clone();
        let ids = |interface: bool| -> Vec<usize> {
            let found = base.0.iter().filter(|(_, t)| t.is_interface() == interface);
            found.map(|(id, _)| *id).collect()
        };
        let (interfaces, classes) = (ids(true), ids(false));
        for (i, m, slot) in &self.adds {
            let id = interfaces[i.index(interfaces.len())];
            out.0.get_mut(&id).unwrap().slots[*m] = interface_slot(*m, *slot);
        }
        if !classes.is_empty() {
            for (i, m) in &self.removes {
                let id = classes[i.index(classes.len())];
                let slots = &mut out.0.get_mut(&id).unwrap().slots;
                let has: Vec<usize> =
                    (0..METHODS.len()).filter(|m| slots[*m] != Slot::Empty).collect();
                if !has.is_empty() {
                    slots[has[m.index(has.len())]] = Slot::Empty;
                }
            }
        }
        if let Some((t, i)) = &self.rebase {
            let id = match self.rebase_interface {
                true => interfaces[t.index(interfaces.len())],
                false => t.index(base.0.len()),
            };
            let i = interfaces[i.index(interfaces.len())];
            let ty = out.0.get_mut(&id).unwrap();
            if i < id && ty.kind != Kind::Anonymous && !ty.interfaces.contains(&i) {
                ty.interfaces.push(i);
            }
        }
        let first = OLD + side * NEW;
        for (id, draft) in (first..).zip(&self.drafts) {
            let ty = build(draft, &out);
            out.0.insert(id, ty);
        }
        out.complete(if self.careless { first } else { 0 });
        out
    }
}

/// The merged program; `None` when both sides changed the same thing in
/// different ways.
fn merge(base: &Version, ours: &Version, theirs: &Version) -> Option<Version> {
    fn pick<T: PartialEq + Clone>(base: &T, ours: &T, theirs: &T) -> Option<T> {
        match (ours == base, theirs == base) {
            (true, _) => Some(theirs.clone()),
            (_, true) => Some(ours.clone()),
            _ => (ours == theirs).then(|| ours.clone()),
        }
    }
    let mut out = ours.clone();
    for (id, t) in &theirs.0 {
        let Some(b) = base.0.get(id) else {
            out.0.insert(*id, t.clone());
            continue;
        };
        let o = &ours.0[id];
        let ty = out.0.get_mut(id)?;
        ty.interfaces = pick(&b.interfaces, &o.interfaces, &t.interfaces)?;
        for m in 0..METHODS.len() {
            ty.slots[m] = pick(&b.slots[m], &o.slots[m], &t.slots[m])?;
        }
    }
    Some(out)
}

fn slots() -> impl Strategy<Value = Slot> {
    prop_oneof![
        30 => Just(Slot::Empty),
        8 => Just(Slot::Abstract),
        4 => Just(Slot::Body),
        1 => Just(Slot::Static),
        1 => Just(Slot::Private),
    ]
}

fn draft(kind: impl Strategy<Value = Kind>) -> impl Strategy<Value = Draft> {
    let extra = prop_oneof![
        24 => Just(Extra::Nothing),
        2 => Just(Extra::Cloneable),
        2 => Just(Extra::Serializable),
        1 => Just(Extra::Unseen),
        1 => Just(Extra::UnseenPath),
        1 => Just(Extra::UnseenClass),
    ];
    let wrap = prop_oneof![
        3 => Just(Wrap::TopLevel),
        1 => Just(Wrap::Member),
        1 => Just(Wrap::Local),
    ];
    let place = (
        prop::bool::weighted(0.25),
        prop_oneof![12 => Just(0usize), 3 => Just(1), 1 => Just(2)],
    );
    (
        kind,
        prop::option::weighted(0.4, any::<Index>()),
        prop::collection::vec(any::<Index>(), 1..4),
        (extra, prop::bool::weighted(0.06), prop::bool::weighted(0.2)),
        (wrap, 0..60usize, place),
        prop::array::uniform7(slots()),
    )
        .prop_map(
            |(
                kind,
                superclass,
                interfaces,
                (extra, unclear, generic),
                (wrap, style, (package, tree)),
                slots,
            )| Draft {
                ty: Type {
                    kind,
                    superclass: None,
                    interfaces: Vec::new(),
                    extra,
                    unclear,
                    generic,
                    wrap,
                    style,
                    package: usize::from(package),
                    tree,
                    slots,
                },
                superclass,
                interfaces,
            },
        )
}

fn any_kind() -> impl Strategy<Value = Kind> {
    prop_oneof![
        2 => Just(Kind::Interface),
        2 => Just(Kind::AbstractClass),
        5 => Just(Kind::Class),
        2 => Just(Kind::Record),
        2 => Just(Kind::Enum),
        2 => Just(Kind::Anonymous),
    ]
}

fn edits() -> impl Strategy<Value = Edit> {
    let adds = prop_oneof![
        6 => Just(Slot::Abstract),
        2 => Just(Slot::Body),
        1 => Just(Slot::Static),
        1 => Just(Slot::Private),
    ];
    (
        prop::collection::vec((any::<Index>(), 0..METHODS.len(), adds), 0..4),
        prop::collection::vec((any::<Index>(), any::<Index>()), 0..3),
        prop::option::weighted(0.6, (any::<Index>(), any::<Index>())),
        prop::collection::vec(draft(any_kind()), 1..=NEW),
        prop::bool::weighted(0.15),
    )
        .prop_map(|(adds, removes, rebase, drafts, careless)| Edit {
            adds,
            removes,
            rebase,
            rebase_interface: false,
            drafts,
            careless,
        })
}

fn cases() -> impl Strategy<Value = Case> {
    let layout = prop_oneof![
        6 => Just(Layout::Single),
        5 => Just(Layout::Files { glob: false }),
        1 => Just(Layout::Files { glob: true }),
    ];
    (
        layout,
        prop::collection::vec(draft(Just(Kind::Interface)), 1..=3),
        prop::collection::vec(draft(any_kind()), 1..=OLD - 3),
        edits(),
        edits(),
        // A method both sides add. Then only an interface that one of them
        // makes extend that one can break a type of the other.
        prop::option::weighted(0.3, (any::<Index>(), any::<Index>(), 0..METHODS.len())),
    )
        .prop_filter_map(
            "both sides changed the same thing",
            |(layout, mut interfaces, others, mut ours, mut theirs, shared)| {
                if let Some((i, sub, m)) = shared {
                    ours.adds.push((i, m, Slot::Abstract));
                    theirs.adds.push((i, m, Slot::Abstract));
                    theirs.rebase = Some((sub, i));
                    theirs.rebase_interface = true;
                    let below = &mut ours.drafts[0];
                    (below.interfaces, below.superclass) = (vec![sub], None);
                    below.ty.slots[m] = Slot::Empty;
                    if !below.ty.is_concrete() {
                        below.ty.kind = Kind::Class;
                    }
                    interfaces.iter_mut().for_each(|d| d.interfaces.clear());
                }
                let mut base = Version(BTreeMap::new());
                for (id, d) in interfaces.iter().chain(&others).enumerate() {
                    let ty = build(d, &base);
                    base.0.insert(id, ty);
                }
                base.complete(0);
                let [ours, theirs] = [ours.apply(&base, 0), theirs.apply(&base, 1)];
                let merged = merge(&base, &ours, &theirs)?;
                let mut versions = [base, ours, theirs, merged];
                // Other types can only name a type at the top level.
                let named: BTreeSet<usize> =
                    versions.iter().flat_map(|v| v.0.values()).flat_map(Type::supers).collect();
                for v in &mut versions {
                    for id in &named {
                        if let Some(ty) = v.0.get_mut(id) {
                            ty.wrap = Wrap::TopLevel;
                        }
                    }
                }
                Some(Case { layout, versions })
            },
        )
}

/// The check's findings on the versions of each file with these indexes, as
/// base, ours, theirs and merged.
fn findings(files: &[File], [base, ours, theirs, merged]: [usize; 4]) -> Vec<Finding> {
    let mut found = match files {
        [(None, v)] => {
            let java = Language::from_path(Path::new("X.java")).unwrap();
            check(java, &v[base], &v[ours], &v[theirs], &v[merged])
        }
        _ => {
            let versions: Vec<FileVersions> = files
                .iter()
                .map(|(path, v)| FileVersions {
                    path: path.as_deref().unwrap(),
                    base: &v[base],
                    ours: &v[ours],
                    theirs: &v[theirs],
                    merged: &v[merged],
                })
                .collect();
            check_merge(&versions)
        }
    };
    found.retain(|f| f.kind == FindingKind::MissingField);
    found
}

/// Read `` `I` gained method `a` in ours, but class `T` from theirs doesn't
/// implement it `` back.
fn report(f: &Finding) -> Report {
    let read = || {
        let (gained, types) = f.message.split_once(", but ")?;
        let (_, methods) = gained.split_once(" gained method")?;
        let types = types
            .strip_suffix(" implement it")
            .or_else(|| types.strip_suffix(" implement every one of them"))?;
        let types = types.strip_suffix(" doesn't").or_else(|| types.strip_suffix(" don't"))?;
        let methods: Vec<String> =
            methods.split('`').skip(1).step_by(2).map(String::from).collect();
        let types: Vec<String> = types.split(", ").map(String::from).collect();
        Some((methods, types))
    };
    let (methods, types) = read().unwrap_or_else(|| panic!("unknown message: {f:?}"));
    let unique = |list: Vec<String>| {
        let set: BTreeSet<String> = list.iter().cloned().collect();
        assert_eq!(set.len(), list.len(), "named twice: {f:?}");
        set
    };
    (f.path.clone(), f.symbol.clone(), f.side, unique(methods), unique(types))
}

/// The finding with ours and theirs exchanged.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(other);
    let words = f.message.split(' ').map(|w| match w {
        "ours" => "theirs",
        "theirs" => "ours",
        "ours," => "theirs,",
        "theirs," => "ours,",
        w => w,
    });
    f.message = words.collect::<Vec<_>>().join(" ");
    f
}

fn show(files: &[File]) -> String {
    let mut out = String::new();
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            let path = path.as_deref().unwrap_or("no path");
            writeln!(out, "--- {path} {label}\n{text}").unwrap();
        }
    }
    out
}

/// In one order: an interface both sides changed has two findings in a file.
fn sorted<T>(mut list: Vec<T>, key: impl Fn(&T) -> (Option<String>, String, Option<MergeSide>)) -> Vec<T> {
    list.sort_by_key(|x| {
        let (path, symbol, side) = key(x);
        (path, symbol, side.map(side_name))
    });
    list
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn broken_types_are_reported_once_and_valid_ones_never(c in cases()) {
        let files = c.files();
        let key = |r: &Report| (r.0.clone(), r.1.clone(), r.2);
        let found = findings(&files, [0, 1, 2, 3]).iter().map(report).collect();
        let found = sorted(found, key);
        let expected = sorted(c.expected(), key);
        prop_assert_eq!(found, expected, "{:?}\n{}", c.judged(), show(&files));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        let files = c.files();
        for side in [1, 2] {
            prop_assert_eq!(findings(&files, [0, side, 0, side]), [], "{}", show(&files));
            prop_assert_eq!(findings(&files, [0, 0, side, side]), [], "{}", show(&files));
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let files = c.files();
        let key = |f: &Finding| (f.path.clone(), f.symbol.clone(), f.side);
        let found = sorted(findings(&files, [0, 1, 2, 3]), key);
        let back = findings(&files, [0, 2, 1, 3]).into_iter().map(swapped).collect();
        prop_assert_eq!(found, sorted(back, key), "{}", show(&files));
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
    let java = Language::from_path(Path::new("X.java")).unwrap();
    const CASES: usize = 1024;
    let mut broken = 0;
    // Cases without a finding where one is close.
    let mut near = 0;
    // How many pairs of a type and a method got each verdict. A near miss
    // only counts when the other side brought the type and interface together.
    let mut verdicts: BTreeMap<Verdict, usize> = BTreeMap::new();
    // What the broken pairs have, and other things a case may have.
    let mut shapes: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        for (path, versions) in c.files() {
            for text in &versions {
                let parsed = parse_entities(java, text);
                assert!(parsed.is_ok(), "{path:?}: {parsed:?}\n{text}");
            }
        }
        let [base, _, _, merged] = &c.versions;
        // Broken, but by a method that both sides added.
        let by_both = merged.0.keys().any(|id| {
            merged.family(*id).into_iter().any(|i| {
                (0..METHODS.len()).any(|m| {
                    let [b, o, t] = [0, 1, 2].map(|v| c.versions[v].slot(i, m));
                    base.0.contains_key(&i)
                        && b != Slot::Abstract
                        && [o, t] == [Slot::Abstract; 2]
                        && merged.surely_lacks(*id, (i, m), c.layout)
                        && !c.versions[..3].iter().any(|v| v.is_broken((i, m), c.layout))
                })
            })
        });
        *shapes.entry("added by both").or_default() += usize::from(by_both);
        let judged = c.judged();
        let is_broken = judged.iter().any(|j| j.verdict == Broken);
        let mut close = false;
        for j in &judged {
            if j.verdict.is_near_miss() && !c.is_news(j) {
                continue;
            }
            *verdicts.entry(j.verdict).or_default() += 1;
            close |= j.verdict.is_near_miss();
            if j.verdict != Broken {
                continue;
            }
            let ty = &merged.0[&j.id];
            let (interface, m) = j.member;
            let family = merged.family(j.id);
            let same_name = |t: &usize| {
                (0..METHODS.len()).any(|k| {
                    k != m && METHODS[k].1 == METHODS[m].1 && merged.slot(*t, k) == Slot::Body
                })
            };
            let extra = |e: Extra| family.iter().any(|t| merged.0[t].extra == e);
            let kind = match ty.kind {
                Kind::Class => "class",
                Kind::Record => "record",
                Kind::Enum => "enum",
                Kind::Anonymous => "anonymous class",
                Kind::Interface | Kind::AbstractClass => panic!("{j:?}"),
            };
            let class_of = |k: Kind| ty.superclass.is_some_and(|s| merged.0[&s].kind == k);
            for (shape, is) in [
                (kind, true),
                (side_name(j.side), true),
                ("type of base", base.0.contains_key(&j.id)),
                ("through another type", !ty.interfaces.contains(&interface)),
                ("superclass", class_of(Kind::Class)),
                ("abstract superclass", class_of(Kind::AbstractClass)),
                ("other parameter count", same_name(&j.id)),
                ("was default", base.slot(interface, m) == Slot::Body),
                ("method taken out", base.slot(j.id, m) == Slot::Body),
                ("generic", merged.0[&interface].generic),
                ("Cloneable", extra(Extra::Cloneable)),
                ("Serializable", extra(Extra::Serializable)),
                ("member type", ty.wrap == Wrap::Member),
                ("local type", ty.wrap == Wrap::Local),
                ("one file", c.layout == Layout::Single),
                ("other file", c.layout != Layout::Single),
                ("other package", c.layout != Layout::Single && ty.package != merged.0[&interface].package),
                ("test tree", c.layout != Layout::Single && ty.tree != merged.0[&interface].tree),
            ] {
                *shapes.entry(shape).or_default() += usize::from(is);
            }
        }
        let reports = c.expected();
        let several = usize::from(reports.len() > 1);
        *shapes.entry("several findings").or_default() += several;
        let has = |is: fn(&Report) -> bool| usize::from(reports.iter().any(is));
        *shapes.entry("several methods").or_default() += has(|r| r.3.len() > 1);
        *shapes.entry("several types").or_default() += has(|r| r.4.len() > 1);
        broken += usize::from(is_broken);
        near += usize::from(!is_broken && close);
    }
    eprintln!("of {CASES}: broken {broken}, near misses {near}; {verdicts:?}; {shapes:?}");
    assert!(broken * 10 >= CASES && near * 10 >= CASES);
    for v in ALL {
        assert!(verdicts.get(&v).is_some_and(|n| *n >= 5), "{v:?}: {verdicts:?}");
    }
    for (shape, n) in &shapes {
        assert!(*n >= 5, "{shape}: {shapes:?}");
    }
}
