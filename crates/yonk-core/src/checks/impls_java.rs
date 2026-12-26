//! Part of check 5, [`FindingKind::MissingField`]: one side adds an abstract
//! method to a Java interface, the other adds a class that implements the
//! interface as it was. Git merges this cleanly, but the result does not
//! compile (`T is not abstract and does not override abstract method b()`).
//!
//! # What counts
//!
//! Classes, records, enums and anonymous classes, against the interfaces they
//! name or inherit. An anonymous class `new I() { .. }` is read as a class that
//! extends or implements `I`. Methods are matched by name and parameter count. A
//! type is reported only when the merged text lacks a method that exactly one
//! side added, and no type in base, ours or theirs lacks that method already.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: an abstract class; a supertype the merge's files don't show, or whose
//! name may mean another type (declared twice, a type parameter, imported from
//! elsewhere), also of a type around it, whose member types are in scope; an
//! annotation on the class, a superclass or a field of either (Lombok writes
//! methods); an enum with constant bodies; and a method that any class or
//! other interface reached declares, whatever its modifiers or types. The
//! JDK's `Serializable` and `Cloneable` have no members, so they are seen
//! through, unless the name may mean another type.
//!
//! A supertype written with its package, `p.K` in an `implements` list or in an
//! interface's `extends`, is read when `K` is a top-level interface of package
//! `p` in the merge and no part of `p` may be a type: it doesn't start with an
//! uppercase letter, and it is no type of the merge, type parameter or import. A
//! type `p` that the merge doesn't show, in the same package or behind an
//! `import x.*`, is an accepted risk, since such a name is against convention.
//!
//! A type in another file is found by package, and only in the same source tree
//! (the path without the package's directories) or, from a test tree, in the
//! main tree of the same module (`src/test/java` and `src/main/java`). Another
//! tree may see its own type of that package and name, which the merge need not
//! show. Paths can't tell which modules depend on each other, so a class that
//! implements an interface of another module is deliberately not reported.
//! Files without a `package` share the unnamed package when they are in the same
//! directory, or in those two trees. The types of a file with a method outside a
//! type (a compact source file) are seen in that file only.
//!
//! Still missed: a type and its interface in two files of which only one has a
//! `package`; an abstract method added to an abstract class; and a supertype
//! written `p.K<..>`, `new p.K() {}`, a superclass written with its package, an
//! interface written with its outer type (`O.K`), and one whose name the merge
//! declares twice, for example also in the package of the class.
//!
//! # A type that became `sealed`
//!
//! Also here, as [`FindingKind::BrokenReference`]: one side makes a class or
//! interface `sealed` with a `permits` list, the other adds a class, record,
//! enum or interface that extends or implements it. A subtype the list does not
//! name does not compile, wherever it is.
//!
//! The supertype is found by the rules above, and it must be the only type of
//! its name, in one file, in every version. Only a direct subtype that is new on
//! the other side counts, and nothing is reported when the side that sealed the
//! type left a subtype out of the list itself, or when a file that can't be
//! read may declare the type. The list is compared by simple name, so a
//! permitted type of the same name elsewhere hides a finding.
//!
//! Still missed: an anonymous class of the `sealed` type; a type `sealed` without `permits`, which
//! allows the subtypes in its own file; a type that was `sealed` before and
//! whose `permits` changed; a supertype written with its package or outer type
//! (`implements p.K`) or imported by `import p.*`; a subtype in another file when
//! only one of them has a `package`; and a name declared twice.
//!
//! # A lambda for an interface that gained a second method
//!
//! Also here, as [`FindingKind::BrokenReference`]: an interface with one
//! abstract method, its own or inherited, gains another on one side, and the
//! other side adds a lambda or method reference for it. An interface with two is
//! no functional interface, so that does not compile.
//!
//! Only a lambda whose type is written counts: the initializer of a field, an
//! interface constant or a local, or the value a method returns. The interface
//! and all it extends are found by the rules above. Methods that repeat a public
//! one of `Object` are not counted. Nothing is reported when the side that added
//! the method has such a lambda for the interface itself, when the interface is
//! marked `@FunctionalInterface` (that side is broken alone), or when a file that
//! can't be read may declare one of the interfaces.
//!
//! Still missed: a lambda that is an argument, in a `var`, assigned after the
//! declaration, in an array, behind a cast, a ternary or parentheses, or returned
//! from a lambda; an interface that declares two methods of one name and
//! parameter count, a method with type parameters, or a method that a type it
//! extends declares too; an interface that only one side has or that both sides
//! gave a method; and a supertype the merge doesn't show, of the interface or of
//! a class around the lambda.
//!
//! # An interface that became a class
//!
//! Also here, as [`FindingKind::BrokenReference`]: one side turns an interface
//! into a class, the other adds a use that only an interface allows. That is a
//! class, record or enum that `implements` it, an interface that `extends` it, or
//! a lambda or method reference that initializes a field, an interface constant or
//! a local of its type. `class U extends K` and `new K() { .. }` are right after
//! the change and never reported.
//!
//! The interface is found by the rules above, and it must be the only type of
//! its name, in one file, in every version. Nothing is reported when the side
//! that made the class left any such use of the name itself or kept
//! `@FunctionalInterface` on it, when the use was broken on its own side (a type
//! that lacks a method, a lambda for an interface that is not surely functional),
//! or when a file that can't be read may declare the type.
//!
//! Still missed: a lambda that is returned, an argument, in a `var`, behind a
//! cast or a ternary, or assigned after the declaration; a supertype written with
//! its package or outer type (`implements p.K`, `O.K`) or imported by
//! `import p.*`; an interface that became a record or an enum, or that was
//! `sealed`; and a name declared twice.
//!
//! # Cost
//!
//! Nothing unless a side changed a Java file with the word `interface`, or
//! wrote one with the word `permits`. Then one walk of each Java file in base,
//! ours and theirs, and in the merged text only when an interface gained a
//! method or became a class, or a type became `sealed`.

use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Methods every class has from `Object`.
const OBJECT_METHODS: &[&str] = &[
    "equals",
    "hashCode",
    "toString",
    "getClass",
    "notify",
    "notifyAll",
    "wait",
    "clone",
    "finalize",
];

/// Methods every enum has besides those.
const ENUM_METHODS: &[&str] = &[
    "name",
    "ordinal",
    "compareTo",
    "valueOf",
    "values",
    "getDeclaringClass",
    "describeConstable",
];

/// JDK interfaces without methods or member types: package, name, path.
const MARKERS: &[(&str, &str, &str)] = &[
    ("java.io", "Serializable", "java.io.Serializable"),
    ("java.lang", "Cloneable", "java.lang.Cloneable"),
];

/// A method: its name and parameter count.
type Method<'a> = (&'a str, usize);

/// A method of an interface: the file, the interface's name, the method.
type Member<'a> = (usize, &'a str, Method<'a>);

/// What one finding tells.
#[derive(Default)]
struct Broken<'a> {
    methods: Vec<&'a str>,
    types: Vec<String>,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let changed = |f: &&FileAnalysis| {
        let [base, ours, theirs, _] = f.src;
        base.contains("interface") && (ours != base || theirs != base)
    };
    let permits = |f: &&FileAnalysis| {
        let [base, ours, theirs, _] = f.src;
        [ours, theirs]
            .iter()
            .any(|side| *side != base && side.contains("permits"))
    };
    let grows = files.iter().any(changed);
    let seals = files.iter().any(permits);
    if !grows && !seals {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        Version::new(&files, BASE),
        Version::new(&files, OURS),
        Version::new(&files, THEIRS),
    ) else {
        return;
    };
    let grown = if grows {
        grown(&base, &ours, &theirs)
    } else {
        HashMap::new()
    };
    let sealed = if seals {
        sealed(&base, &ours, &theirs)
    } else {
        Vec::new()
    };
    let turned = if grows {
        turned(&base, &ours, &theirs)
    } else {
        Vec::new()
    };
    if grown.is_empty() && sealed.is_empty() && turned.is_empty() {
        return;
    }
    let Some(merged) = Version::new(&files, MERGED) else {
        return;
    };
    let reference = |file: usize, name: &str, side, message| Finding {
        path: files
            .get(file)
            .and_then(|f| f.path)
            .map(|path| path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: name.to_string(),
        side: Some(side),
        message,
    };
    for (name, side) in sealed {
        let (sealer, other) = match side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        not_permitted(
            name,
            side,
            [&base, sealer, other, &merged],
            opaque,
            |file, message| out.push(reference(file, name, side, message)),
        );
    }
    for (name, side) in turned {
        let (maker, other) = match side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        not_an_interface(
            name,
            side,
            [&base, maker, other, &merged],
            opaque,
            |file, message| out.push(reference(file, name, side, message)),
        );
    }
    if grown.is_empty() {
        return;
    }
    for (site, side, message) in lambdas([&base, &ours, &theirs, &merged], &grown, opaque) {
        out.push(reference(site.file, site.interface, side, message));
    }

    let mut missing: Vec<(usize, Member)> = Vec::new();
    for t in 0..merged.types.len() {
        let lacks = merged.missing(t).unwrap_or_default();
        missing.extend(
            lacks
                .into_iter()
                .filter(|m| grown.contains_key(m))
                .map(|m| (t, m)),
        );
    }
    for v in [&base, &ours, &theirs] {
        if missing.is_empty() {
            return;
        }
        // Missing before the merge.
        let old: HashSet<Member> = (0..v.types.len())
            .filter_map(|t| v.missing(t))
            .flatten()
            .collect();
        missing.retain(|(_, m)| !old.contains(m));
    }

    // By file of the type, interface and side.
    let mut broken: BTreeMap<(usize, &str, MergeSide), Broken> = BTreeMap::new();
    for (t, member) in missing {
        let (Some(ty), Some(&side)) = (merged.types.get(t), grown.get(&member)) else {
            continue;
        };
        let (_, interface, (method, _)) = member;
        let declared = |words: &str, name: &str| {
            let text = format!("{words} {name}");
            opaque.iter().any(|o| o.contains(&text))
        };
        if declared("interface", interface) || (!ty.name.is_empty() && declared("class", ty.name)) {
            continue;
        }
        let entry = broken.entry((ty.file, interface, side)).or_default();
        if !entry.methods.contains(&method) {
            entry.methods.push(method);
        }
        let grower = if side == MergeSide::Ours {
            &ours
        } else {
            &theirs
        };
        let label = ty.label(grower, side.other());
        if !entry.types.contains(&label) {
            entry.types.push(label);
        }
    }
    for ((file, interface, side), mut b) in broken {
        b.methods.sort_unstable();
        out.push(Finding {
            path: files
                .get(file)
                .and_then(|f| f.path)
                .map(|path| path.to_string()),
            kind: FindingKind::MissingField,
            symbol: interface.to_string(),
            side: Some(side),
            message: message(interface, side, &b),
        });
    }
}

fn message(interface: &str, side: MergeSide, broken: &Broken) -> String {
    let methods: Vec<String> = broken.methods.iter().map(|m| format!("`{m}`")).collect();
    let (noun, it) = match methods.len() {
        1 => ("method", "it"),
        _ => ("methods", "every one of them"),
    };
    let verb = match broken.types.len() {
        1 => "doesn't",
        _ => "don't",
    };
    format!(
        "`{interface}` gained {noun} {} in {}, but {} {verb} implement {it}",
        methods.join(", "),
        side.name(),
        broken.types.join(", "),
    )
}

/// The abstract methods exactly one side added to an interface, and that side.
/// The interface is the only type of its name, in one file, in every version.
fn grown<'a>(
    base: &Version<'a>,
    ours: &Version<'a>,
    theirs: &Version<'a>,
) -> HashMap<Member<'a>, MergeSide> {
    let mut out = HashMap::new();
    for name in base.by_name.keys() {
        let (Some(b), Some(o), Some(t)) = (
            base.interface(name),
            ours.interface(name),
            theirs.interface(name),
        ) else {
            continue;
        };
        if b.file != o.file || b.file != t.file {
            continue;
        }
        for (side, new, other) in [(MergeSide::Ours, o, t), (MergeSide::Theirs, t, o)] {
            for (&method, &is_abstract) in &new.methods {
                if is_abstract && !b.requires(method) && !other.requires(method) {
                    out.insert((b.file, *name, method), side);
                }
            }
        }
    }
    out
}

/// The classes and interfaces exactly one side made `sealed` with a `permits`
/// list, and that side. Each is the only type of its name, in one file, in every
/// version.
fn sealed<'a>(
    base: &Version<'a>,
    ours: &Version<'a>,
    theirs: &Version<'a>,
) -> Vec<(&'a str, MergeSide)> {
    let mut out = Vec::new();
    for name in base.by_name.keys() {
        let (Some(b), Some(o), Some(t)) = (
            base.only_type(name),
            ours.only_type(name),
            theirs.only_type(name),
        ) else {
            continue;
        };
        if !matches!(b.kind, Kind::Class | Kind::Interface)
            || b.is_sealed
            || [o, t].iter().any(|n| (n.file, n.kind) != (b.file, b.kind))
        {
            continue;
        }
        if o.permits.is_some() && !t.is_sealed {
            out.push((*name, MergeSide::Ours));
        } else if t.permits.is_some() && !o.is_sealed {
            out.push((*name, MergeSide::Theirs));
        }
    }
    out.sort_unstable();
    out
}

/// The interfaces exactly one side turned into a class, and that side. Each is
/// the only type of its name, in one file, in every version.
fn turned<'a>(
    base: &Version<'a>,
    ours: &Version<'a>,
    theirs: &Version<'a>,
) -> Vec<(&'a str, MergeSide)> {
    let mut out = Vec::new();
    for name in base.by_name.keys() {
        let (Some(b), Some(o), Some(t)) = (
            base.interface(name),
            ours.only_type(name),
            theirs.only_type(name),
        ) else {
            continue;
        };
        if b.file != o.file || b.file != t.file {
            continue;
        }
        let (side, class, interface) = match (o.kind, t.kind) {
            (Kind::Class, Kind::Interface) => (MergeSide::Ours, o, t),
            (Kind::Interface, Kind::Class) => (MergeSide::Theirs, t, o),
            _ => continue,
        };
        // A class marked so does not compile, and a `sealed` interface may not
        // have permitted the new subtype.
        if !class.functional_annotation && !interface.is_sealed {
            out.push((*name, side));
        }
    }
    out.sort_unstable();
    out
}

/// Report, by file and message, each use of `name` that is new on the other
/// side and wrong now that `side` made it a class.
fn not_an_interface(
    name: &str,
    side: MergeSide,
    [base, maker, other, merged]: [&Version; 4],
    opaque: &[&str],
    mut report: impl FnMut(usize, String),
) {
    let (Some(old), Some(new)) = (maker.only_type(name), merged.only_type(name)) else {
        return;
    };
    if new.kind != Kind::Class || new.file != old.file || may_declare(opaque, name) {
        return;
    }
    // Broken before the merge, by any use that may be of this type.
    let names_it = |s: &Super| {
        let last = s.path.and_then(|p| p.rsplit_once('.')).map(|(_, n)| n);
        s.listed && (s.name == Some(name) || last == Some(name))
    };
    if maker.types.iter().flat_map(|ty| &ty.supers).any(names_it)
        || maker.sites.iter().any(|s| s.interface == name)
    {
        return;
    }

    let was = base.implementers(name);
    let added = other.implementers(name);
    for (ty, line) in merged.implementers(name) {
        let same = |u: &Type| (u.file, u.name) == (ty.file, ty.name);
        // It lacks a method on its own side.
        let lacks = |(t, u): (usize, &Type)| {
            same(u) && other.missing(t).is_some_and(|lacks| !lacks.is_empty())
        };
        if was.iter().any(|(u, _)| same(u))
            || !added.iter().any(|(u, _)| same(u))
            || other.types.iter().enumerate().any(lacks)
        {
            continue;
        }
        let verb = if ty.kind == Kind::Interface {
            "extends"
        } else {
            "implements"
        };
        report(
            ty.file,
            format!(
                "`{name}` became a class in {}, but {} `{}` from {} {verb} it (line {line})",
                side.name(),
                ty.kind.word(),
                ty.name,
                side.other().name(),
            ),
        );
    }

    let was_functional = || {
        let asked = other.asked(other.only(name)?)?;
        Some(asked.len() == 1 && !asked.iter().any(|(_, i, _)| may_declare(opaque, i)))
    };
    let mut sites = merged
        .sites
        .iter()
        .filter(|s| s.interface == name && !s.returned)
        .peekable();
    if sites.peek().is_none() || was_functional() != Some(true) {
        return;
    }
    for site in sites {
        let is_new = !base.sites.iter().any(|s| base.same_site(s, merged, site))
            && other.sites.iter().any(|s| {
                other.same_site(s, merged, site) && other.resolve(s.file, name, s.at).is_some()
            });
        if !is_new
            || merged.resolve(site.file, name, site.at).is_none()
            || !merged.known(site.within)
        {
            continue;
        }
        report(
            site.file,
            format!(
                "`{name}` became a class in {} and is no longer an interface, but `{}` from {} is a {} (line {})",
                side.name(),
                site.name,
                side.other().name(),
                site.value(),
                site.line,
            ),
        );
    }
}

/// Report, by file and message, each subtype of `name` that is new on the other
/// side and that the `permits` list `side` wrote does not name.
fn not_permitted(
    name: &str,
    side: MergeSide,
    [base, sealer, other, merged]: [&Version; 4],
    opaque: &[&str],
    mut report: impl FnMut(usize, String),
) {
    let (Some(old), Some(new)) = (sealer.only_type(name), merged.only_type(name)) else {
        return;
    };
    let (Some(own), Some(list)) = (&old.permits, &new.permits) else {
        return;
    };
    if (old.file, old.kind) != (new.file, new.kind) {
        return;
    }
    if may_declare(opaque, name) {
        return;
    }
    let before = sealer.subtypes(name);
    // Broken before the merge.
    if before.iter().any(|(ty, _)| !own.contains(&ty.name)) {
        return;
    }
    let was = base.subtypes(name);
    let added = other.subtypes(name);
    let permitted: Vec<String> = list.iter().map(|p| format!("`{p}`")).collect();
    for (ty, line) in merged.subtypes(name) {
        let among = |uses: &[(&Type, usize)]| {
            uses.iter()
                .any(|(u, _)| (u.file, u.name) == (ty.file, ty.name))
        };
        if list.contains(&ty.name) || !among(&added) || among(&was) || among(&before) {
            continue;
        }
        let kind = ty.kind.word();
        let verb = if new.kind == Kind::Class || ty.kind == Kind::Interface {
            "extends"
        } else {
            "implements"
        };
        report(
            ty.file,
            format!(
                "`{name}` became `sealed` in {} and permits only {}, but {kind} `{}` from {} {verb} it (line {line})",
                side.name(),
                permitted.join(", "),
                ty.name,
                side.other().name(),
            ),
        );
    }
}

/// Whether a text that can't be read may declare a type called `name`.
fn may_declare(opaque: &[&str], name: &str) -> bool {
    ["interface", "class", "record", "enum"]
        .map(|kind| format!("{kind} {name}"))
        .iter()
        .any(|text| opaque.iter().any(|o| o.contains(text)))
}

/// The merged lambdas and method references for an interface that is no longer
/// functional, each with the side that added a method to it and the message.
fn lambdas<'v, 'a>(
    versions: [&'v Version<'a>; 4],
    grown: &HashMap<Member<'a>, MergeSide>,
    opaque: &[&str],
) -> Vec<(&'v Site<'a>, MergeSide, String)> {
    let [_, _, _, merged] = versions;
    merged
        .sites
        .iter()
        .filter_map(|site| {
            let (side, message) = broken_lambda(site, versions, grown, opaque)?;
            Some((site, side, message))
        })
        .collect()
}

/// The side that broke `site`, of the merged version, and the message; `None`
/// when it is not surely broken, or not by the merge.
fn broken_lambda(
    site: &Site,
    [base, ours, theirs, merged]: [&Version; 4],
    grown: &HashMap<Member, MergeSide>,
    opaque: &[&str],
) -> Option<(MergeSide, String)> {
    let name = site.interface;
    let t = merged.resolve(site.file, name, site.at)?;
    let asked = merged.asked(t)?;
    if asked.len() < 2 {
        return None;
    }
    let mut new: Vec<(&str, MergeSide)> = asked
        .iter()
        .filter_map(|member| Some((member.2 .0, *grown.get(member)?)))
        .collect();
    let side = new.first()?.1;
    if new.iter().any(|(_, s)| *s != side) {
        return None;
    }
    let (grower, other) = match side {
        MergeSide::Ours => (ours, theirs),
        MergeSide::Theirs => (theirs, ours),
    };
    let interface = merged.types.get(t)?;
    let was_functional = |v: &Version| {
        let t = v.only(name)?;
        let same_file = v.types.get(t)?.file == interface.file;
        Some(same_file && v.asked(t)?.len() == 1)
    };
    if interface.functional_annotation
        || was_functional(base) != Some(true)
        || was_functional(other) != Some(true)
        // Broken before the merge.
        || grower.sites.iter().any(|s| s.interface == name)
        || !other.sites.iter().any(|s| other.same_site(s, merged, site))
        || !merged.known(site.within)
        || may_declare(opaque, name)
        || asked.iter().any(|(_, i, _)| may_declare(opaque, i))
    {
        return None;
    }
    new.sort_unstable();
    let methods: Vec<String> = new.iter().map(|(m, _)| format!("`{m}`")).collect();
    let noun = if new.len() == 1 { "method" } else { "methods" };
    let verb = if site.returned { "returns" } else { "is" };
    let value = site.value();
    Some((
        side,
        format!(
            "`{name}` gained {noun} {} in {} and is no longer a functional interface, but `{}` from {} {verb} a {value} (line {})",
            methods.join(", "),
            side.name(),
            site.name,
            side.other().name(),
            site.line,
        ),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Class,
    Record,
    Enum,
    Interface,
    /// `@interface`
    Annotation,
    /// `new I() { .. }`
    Anonymous,
    /// The body of an enum constant.
    Constant,
}

impl Kind {
    /// The word a message uses for a type with a name.
    fn word(self) -> &'static str {
        match self {
            Kind::Record => "record",
            Kind::Enum => "enum",
            Kind::Interface => "interface",
            _ => "class",
        }
    }
}

/// A supertype as a declaration names it.
struct Super<'a> {
    /// `None` for a form not read.
    name: Option<&'a str>,
    /// The text of a name written `p.K`, in an `implements` list or an
    /// interface's `extends`. Only [`Version::missing`] and
    /// [`not_an_interface`] read it.
    path: Option<&'a str>,
    /// In an `implements` list or an interface's `extends`, where only an
    /// interface may stand.
    listed: bool,
    /// The line it is on, from 1.
    line: usize,
}

/// A type one version of a file declares.
struct Type<'a> {
    file: usize,
    /// Empty for a body without a name.
    name: &'a str,
    kind: Kind,
    top_level: bool,
    /// Where its declaration starts.
    at: usize,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// The type whose body it is in.
    outer: Option<usize>,
    /// Superclass and interfaces.
    supers: Vec<Super<'a>>,
    is_sealed: bool,
    /// The simple names a `sealed` type permits; `None` without a list, or with
    /// a form not read.
    permits: Option<Vec<&'a str>>,
    /// Whether each method is one an interface asks its classes to write.
    methods: HashMap<Method<'a>, bool>,
    /// The abstract methods an interface declares, overloads of one parameter
    /// count each; without those every object has. `None` when a lambda may not
    /// stand for them, or that is unclear.
    asks: Option<Vec<Method<'a>>>,
    /// A class or interface marked `@FunctionalInterface`.
    functional_annotation: bool,
    is_abstract: bool,
    /// It may have methods its text does not show.
    unclear: bool,
}

impl<'a> Type<'a> {
    fn add(&mut self, method: Method<'a>, is_abstract: bool) {
        *self.methods.entry(method).or_insert(true) &= is_abstract;
    }

    fn requires(&self, method: Method) -> bool {
        self.methods.get(&method) == Some(&true)
    }

    /// Whether every object has `name` from a class no file shows.
    fn inherits(&self, name: &str) -> bool {
        OBJECT_METHODS.contains(&name) || (self.kind == Kind::Enum && ENUM_METHODS.contains(&name))
    }

    /// `` class `T` from theirs ``, when `grower`, the version of the side that
    /// changed the interface, has no such type.
    fn label(&self, grower: &Version, other: MergeSide) -> String {
        let kind = match self.kind {
            Kind::Record => "record",
            Kind::Enum => "enum",
            Kind::Anonymous => return "an anonymous class".to_string(),
            _ => "class",
        };
        if grower.by_name.contains_key(self.name) {
            format!("{kind} `{}`", self.name)
        } else {
            format!("{kind} `{}` from {}", self.name, other.name())
        }
    }
}

/// A lambda or method reference whose interface is written.
struct Site<'a> {
    file: usize,
    /// The simple name of its type.
    interface: &'a str,
    /// The type whose body it is in.
    within: Option<usize>,
    /// The variable it initializes, or the method that returns it.
    name: &'a str,
    returned: bool,
    is_lambda: bool,
    /// Where the declaration or `return` starts.
    at: usize,
    /// The line it is on, from 1.
    line: usize,
}

impl Site<'_> {
    /// What a message calls it.
    fn value(&self) -> &'static str {
        if self.is_lambda {
            "lambda"
        } else {
            "method reference"
        }
    }
}

/// The names one version of a file binds, besides its types.
#[derive(Default)]
struct Names<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single-type and single static imports: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    /// The path before `.*` of each other import.
    globs: Vec<&'a str>,
    type_params: HashSet<&'a str>,
    /// It has a method outside a type, so its types are members of a class
    /// without a name and no other file sees them.
    compact: bool,
}

/// One version of all Java files of the merge.
struct Version<'a> {
    files: Vec<Names<'a>>,
    types: Vec<Type<'a>>,
    by_name: HashMap<&'a str, Vec<usize>>,
    sites: Vec<Site<'a>>,
}

impl<'a> Version<'a> {
    /// `None` if a file has no tree or a syntax error.
    fn new(files: &[&FileAnalysis<'a>], v: usize) -> Option<Self> {
        let mut out = Version {
            files: Vec::with_capacity(files.len()),
            types: Vec::new(),
            by_name: HashMap::new(),
            sites: Vec::new(),
        };
        for (file, f) in files.iter().enumerate() {
            out.read(file, &*f.tree(v)?, f.src.get(v)?)?;
            if let Some(names) = out.files.last_mut() {
                let package = names.package;
                names.root = f.path.map(|path| source_root(path, package));
            }
        }
        for (t, ty) in out.types.iter().enumerate() {
            if !ty.name.is_empty() {
                out.by_name.entry(ty.name).or_default().push(t);
            }
        }
        Some(out)
    }

    /// The only type called `name`.
    fn only(&self, name: &str) -> Option<usize> {
        match self.by_name.get(name)?.as_slice() {
            &[t] => Some(t),
            _ => None,
        }
    }

    /// [`only`](Self::only), as a type.
    fn only_type(&self, name: &str) -> Option<&Type<'a>> {
        self.types.get(self.only(name)?)
    }

    /// The only type called `name`, if it is an interface.
    fn interface(&self, name: &str) -> Option<&Type<'a>> {
        self.only_type(name).filter(|ty| ty.kind == Kind::Interface)
    }

    /// The named types that surely name the only type called `name` as a
    /// supertype, and the line where they do.
    fn subtypes(&self, name: &str) -> Vec<(&Type<'a>, usize)> {
        self.naming(name, |_| true)
    }

    /// The [`subtypes`](Self::subtypes) that name it where only an interface may
    /// stand.
    fn implementers(&self, name: &str) -> Vec<(&Type<'a>, usize)> {
        self.naming(name, |s| s.listed)
    }

    /// The [`subtypes`](Self::subtypes) that name it in a supertype that `is` one
    /// to look at.
    fn naming(&self, name: &str, is: impl Fn(&Super) -> bool) -> Vec<(&Type<'a>, usize)> {
        let Some(target) = self.only(name) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ty in &self.types {
            if !matches!(
                ty.kind,
                Kind::Class | Kind::Record | Kind::Enum | Kind::Interface
            ) {
                continue;
            }
            let Some(sup) = ty.supers.iter().find(|s| s.name == Some(name) && is(s)) else {
                continue;
            };
            if self.resolve(ty.file, name, ty.at) == Some(target) && self.known(ty.outer) {
                out.push((ty, sup.line));
            }
        }
        out
    }

    /// Whether the merge shows every type that `start` and the types around it
    /// inherit from. One it doesn't show may have a member type that hides the
    /// one [`resolve`](Self::resolve) finds.
    fn known(&self, start: Option<usize>) -> bool {
        let mut todo: Vec<usize> = start.into_iter().collect();
        let mut seen: HashSet<usize> = todo.iter().copied().collect();
        while let Some(t) = todo.pop() {
            let Some(up) = self.types.get(t) else {
                return false;
            };
            let mut next: Vec<usize> = up.outer.into_iter().collect();
            for sup in &up.supers {
                let Some(name) = sup.name else {
                    return false;
                };
                if self.is_marker(up.file, name) {
                    continue;
                }
                let Some(t) = self.resolve(up.file, name, up.at) else {
                    return false;
                };
                next.push(t);
            }
            todo.extend(next.into_iter().filter(|t| seen.insert(*t)));
        }
        true
    }

    /// The abstract methods of interface `start`, its own and inherited; `None`
    /// when that is unclear, or a lambda can't stand for one of them.
    fn asked(&self, start: usize) -> Option<Vec<Member<'a>>> {
        let mut out = Vec::new();
        // A method two types declare may be an override, or have a body.
        let mut declared: HashSet<Method<'a>> = HashSet::new();
        let mut todo = vec![start];
        let mut seen = HashSet::from([start]);
        while let Some(t) = todo.pop() {
            let up = self.types.get(t)?;
            if up.kind != Kind::Interface || up.unclear || up.is_sealed || !self.known(up.outer) {
                return None;
            }
            if !up.methods.keys().all(|m| declared.insert(*m)) {
                return None;
            }
            let mut own: HashSet<Method<'a>> = HashSet::new();
            for &method in up.asks.as_ref()? {
                if !own.insert(method) {
                    return None;
                }
                out.push((up.file, up.name, method));
            }
            for sup in &up.supers {
                let name = sup.name?;
                if self.is_marker(up.file, name) {
                    continue;
                }
                let t = self.resolve(up.file, name, up.at)?;
                // It extends itself, which never compiles.
                if t == start {
                    return None;
                }
                if seen.insert(t) {
                    todo.push(t);
                }
            }
        }
        Some(out)
    }

    /// Whether `site` of this version is `there`, a site of `other`.
    fn same_site(&self, site: &Site, other: &Version, there: &Site) -> bool {
        let here = site.within.and_then(|t| self.types.get(t));
        let around = there.within.and_then(|t| other.types.get(t));
        (site.file, site.interface, site.name, site.returned)
            == (there.file, there.interface, there.name, there.returned)
            && here.map(|ty| ty.name) == around.map(|ty| ty.name)
    }

    /// The type of the merge that `name` means at `at` in `file`, if that is
    /// certain once no unseen type is around `at` ([`missing`](Self::missing)
    /// sees to that).
    fn resolve(&self, file: usize, name: &str, at: usize) -> Option<usize> {
        let t = self.only(name)?;
        let ty = self.types.get(t)?;
        let here = self.files.get(file)?;
        if here.type_params.contains(name) {
            return None;
        }
        if ty.file == file {
            return ty.scope.contains(&at).then_some(t);
        }
        let there = self.files.get(ty.file)?;
        if !sees(here.root?, there.root?) {
            return None;
        }
        let mut imports = here.imports.iter().filter(|(n, _)| *n == name).peekable();
        let found = match (here.package, there.package) {
            (Some(from), Some(package)) => {
                if imports.peek().is_some() {
                    let full = format!("{package}.{name}");
                    imports.all(|(_, path)| *path == full)
                } else {
                    from == package
                }
            }
            // The unnamed package, from which nothing can be imported.
            (None, None) => imports.peek().is_none() && !there.compact,
            _ => false,
        };
        (ty.top_level && found).then_some(t)
    }

    /// The top-level interface of the merge that `path`, written `p.K` in `file`,
    /// means; `None` when that is unclear, or a part of `p` may be a type.
    fn resolve_path(&self, file: usize, path: &str) -> Option<usize> {
        let (package, name) = path.rsplit_once('.')?;
        let t = self.only(name)?;
        let ty = self.types.get(t)?;
        let here = self.files.get(file)?;
        let there = self.files.get(ty.file)?;
        if ty.kind != Kind::Interface || !ty.top_level || there.package != Some(package) {
            return None;
        }
        // Without a path there is one file, and it has no root.
        if ty.file != file && !sees(here.root?, there.root?) {
            return None;
        }
        let may_be_type = |part: &str| {
            part.starts_with(char::is_uppercase)
                || self.by_name.contains_key(part)
                || here.type_params.contains(part)
                || here.imports.iter().any(|(n, _)| *n == part)
        };
        (!package.split('.').any(may_be_type)).then_some(t)
    }

    /// Whether the interface `name` in `file` is one of [`MARKERS`]. An unseen
    /// type of that name in the same package is an accepted risk: it matters
    /// only if it extends the interface that grew and has the new method.
    fn is_marker(&self, file: usize, name: &str) -> bool {
        if MARKERS.iter().any(|(_, _, path)| *path == name) {
            return true;
        }
        let Some((package, _, path)) = MARKERS.iter().find(|(_, n, _)| *n == name) else {
            return false;
        };
        let Some(here) = self.files.get(file) else {
            return false;
        };
        // `resolve` decides about a name the merge declares.
        if self.by_name.contains_key(name) || here.type_params.contains(name) {
            return false;
        }
        let mut imports = here.imports.iter().filter(|(n, _)| *n == name).peekable();
        if imports.peek().is_some() {
            imports.all(|(_, p)| p == path)
        } else {
            *package == "java.lang" || here.globs.contains(package)
        }
    }

    /// The interface methods that type `start` must have and lacks; `None`
    /// when it need not have them, or that is unclear.
    fn missing(&self, start: usize) -> Option<Vec<Member<'a>>> {
        let ty = self.types.get(start)?;
        if ty.is_abstract
            || ty.supers.is_empty()
            || matches!(ty.kind, Kind::Interface | Kind::Annotation | Kind::Constant)
        {
            return None;
        }
        // The interface that asks for each method; `None` once another one
        // does too, or once a type reached has it.
        let mut wanted: HashMap<Method<'a>, Option<usize>> = HashMap::new();
        // Each type to read, and whether `start` inherits from it. The types
        // around those only have to be known: a member type they inherit from
        // a type not seen would hide the one `resolve` finds.
        let mut todo = vec![(start, true)];
        let mut seen = HashSet::from([(start, true)]);
        while let Some((t, inherited)) = todo.pop() {
            let up = self.types.get(t)?;
            if inherited {
                if up.unclear {
                    return None;
                }
                for (&method, &is_abstract) in &up.methods {
                    wanted
                        .entry(method)
                        .and_modify(|w| *w = None)
                        .or_insert(is_abstract.then_some(t));
                }
            }
            let mut next: Vec<(usize, bool)> = up.outer.map(|o| (o, false)).into_iter().collect();
            for sup in &up.supers {
                let t = match (sup.name, sup.path) {
                    (Some(name), _) if self.is_marker(up.file, name) => continue,
                    (Some(name), _) => self.resolve(up.file, name, up.at)?,
                    (None, Some(path)) => self.resolve_path(up.file, path)?,
                    (None, None) => return None,
                };
                next.push((t, inherited));
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        let lacks = wanted.into_iter().filter_map(|(method, interface)| {
            let interface = self.types.get(interface?)?;
            (!ty.inherits(method.0)).then_some((interface.file, interface.name, method))
        });
        Some(lacks.collect())
    }

    /// Add what `tree`, the version's text `src` of `file`, declares.
    fn read(&mut self, file: usize, tree: &Tree, src: &'a str) -> Option<()> {
        if tree.root_node().has_error() {
            return None;
        }
        let mut names = Names::default();
        // The types around the current node, innermost last: end byte, index.
        let mut around: Vec<(usize, usize)> = Vec::new();
        // The methods and lambdas around it, innermost last: end byte, and a
        // method's return type and name.
        let mut returns: Vec<(usize, Option<(&str, &str)>)> = Vec::new();
        walk(tree, |node| {
            while around.last().is_some_and(|a| node.start_byte() >= a.0) {
                around.pop();
            }
            while returns.last().is_some_and(|r| node.start_byte() >= r.0) {
                returns.pop();
            }
            let within = around.last().map(|a| a.1);
            if let Some(mut ty) = declared(node, src, within) {
                ty.file = file;
                if let (Kind::Constant, Some(e)) =
                    (ty.kind, within.and_then(|t| self.types.get_mut(t)))
                {
                    e.unclear = true;
                }
                around.push((node.end_byte(), self.types.len()));
                self.types.push(ty);
                return;
            }
            let mut site = |interface, name, returned, value: Node| {
                let is_lambda = match value.kind() {
                    "lambda_expression" => true,
                    "method_reference" => false,
                    _ => return,
                };
                self.sites.push(Site {
                    file,
                    interface,
                    within,
                    name,
                    returned,
                    is_lambda,
                    at: node.start_byte(),
                    line: value.start_position().row + 1,
                });
            };
            match node.kind() {
                "field_declaration" | "constant_declaration" | "local_variable_declaration" => {
                    for (interface, name, value) in initialized(node, src) {
                        site(interface, name, false, value);
                    }
                }
                "return_statement" => {
                    let value = children(node).into_iter().find(|c| c.is_named());
                    if let (Some(&(_, Some((interface, name)))), Some(value)) =
                        (returns.last(), value)
                    {
                        site(interface, name, true, value);
                    }
                }
                "method_declaration" => returns.push((node.end_byte(), returned(node, src))),
                "lambda_expression" => returns.push((node.end_byte(), None)),
                _ => {}
            }
            match node.kind() {
                "package_declaration" => names.package = path(node).and_then(|n| text(n, src)),
                "import_declaration" => {
                    if children(node).iter().any(|c| c.kind() == "asterisk") {
                        names.globs.extend(path(node).and_then(|n| text(n, src)));
                    }
                    names.imports.extend(import(node, src));
                }
                "type_parameter" => names.type_params.extend(
                    children(node)
                        .into_iter()
                        .find(|c| c.kind() == "type_identifier")
                        .and_then(|n| text(n, src)),
                ),
                "method_declaration" | "field_declaration" => {
                    let Some(ty) = within.and_then(|t| self.types.get_mut(t)) else {
                        names.compact = true;
                        return;
                    };
                    if node.kind() == "field_declaration" {
                        ty.unclear |= has_modifier(node, is_annotation);
                    } else if let Some((name, count)) = method(node, src) {
                        let is_abstract = ty.kind == Kind::Interface
                            && node.child_by_field_name("body").is_none()
                            && !has_modifier(node, |m| {
                                matches!(m, "default" | "static" | "private")
                            });
                        ty.add((name, count), is_abstract);
                        if is_abstract && !repeats_object(node, (name, count), src) {
                            let clear = !OBJECT_METHODS.contains(&name)
                                && node.child_by_field_name("type_parameters").is_none();
                            match &mut ty.asks {
                                Some(asks) if clear => asks.push((name, count)),
                                asks => *asks = None,
                            }
                        }
                    } else {
                        ty.unclear = true;
                    }
                }
                _ => {}
            }
        });
        self.files.push(names);
        Some(())
    }
}

/// The source tree of the file at `path`: its directory without those of its
/// package, or the whole directory when that doesn't end in them.
fn source_root<'a>(path: &'a str, package: Option<&str>) -> &'a str {
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let Some(package) = package.map(|p| p.replace('.', "/")) else {
        return dir;
    };
    match dir.strip_suffix(package.as_str()) {
        Some("") => "",
        // `ap` does not end in the directory `p`.
        Some(root) => root.strip_suffix('/').unwrap_or(dir),
        None => dir,
    }
}

/// Whether code in the source tree `from` surely sees the types of the tree
/// `to`: the same tree, or the main tree of the module `from` tests.
fn sees(from: &str, to: &str) -> bool {
    let tests = || {
        let module = to.strip_suffix("src/main/java")?;
        let set = from
            .strip_prefix(module)?
            .strip_prefix("src/")?
            .strip_suffix("/java")?;
        let is_test = set == "test" || (set.ends_with("Test") && !set.contains('/'));
        Some(is_test && (module.is_empty() || module.ends_with('/')))
    };
    from == to || tests() == Some(true)
}

/// The type `node` declares, or whose body it is when that has no name.
fn declared<'a>(node: Node, src: &'a str, outer: Option<usize>) -> Option<Type<'a>> {
    let kind = match node.kind() {
        "class_declaration" => Kind::Class,
        "record_declaration" => Kind::Record,
        "enum_declaration" => Kind::Enum,
        "interface_declaration" => Kind::Interface,
        "annotation_type_declaration" => Kind::Annotation,
        "class_body" => match node.parent()?.kind() {
            "object_creation_expression" => Kind::Anonymous,
            "enum_constant" => Kind::Constant,
            _ => return None,
        },
        _ => return None,
    };
    let parent = node.parent()?;
    let mut ty = Type {
        file: 0,
        name: "",
        kind,
        top_level: parent.kind() == "program",
        at: node.start_byte(),
        scope: 0..0,
        outer,
        supers: Vec::new(),
        is_sealed: false,
        permits: None,
        methods: HashMap::new(),
        asks: Some(Vec::new()),
        functional_annotation: false,
        is_abstract: false,
        unclear: kind == Kind::Annotation,
    };
    match kind {
        Kind::Constant => return Some(ty),
        Kind::Anonymous => {
            ty.supers = vec![Super {
                name: parent
                    .child_by_field_name("type")
                    .and_then(|n| type_name(n, src)),
                path: None,
                listed: false,
                line: node.start_position().row + 1,
            }];
            // `outer.new I() {}` names a member of the type of `outer`.
            ty.unclear = parent.child(0).map_or(true, |c| c.kind() != "new");
            return Some(ty);
        }
        _ => {}
    }
    // A name that can't be read must not look like a body without one.
    ty.name = node
        .child_by_field_name("name")
        .and_then(|n| text(n, src))
        .unwrap_or("?");
    ty.scope = match parent.kind() {
        "program" | "class_body" | "interface_body" | "annotation_type_body" => parent.byte_range(),
        "enum_body_declarations" => parent.parent().unwrap_or(parent).byte_range(),
        // A local type, from its declaration on.
        _ => node.start_byte()..parent.end_byte(),
    };
    ty.is_abstract = has_modifier(node, |m| m == "abstract");
    ty.is_sealed = has_modifier(node, |m| m == "sealed");
    ty.unclear |= kind != Kind::Interface && has_modifier(node, is_annotation);
    ty.functional_annotation =
        matches!(kind, Kind::Class | Kind::Interface) && is_marked_functional(node, src);
    for child in children(node) {
        match child.kind() {
            // A class is never one of `MARKERS`, so such a name is unclear.
            "superclass" => {
                ty.supers
                    .extend(types(child, src, false).into_iter().map(|s| Super {
                        name:
                            s.name.filter(|name| {
                                !MARKERS.iter().any(|(_, n, p)| n == name || p == name)
                            }),
                        path: None,
                        ..s
                    }))
            }
            "permits" if ty.is_sealed => ty.permits = permitted(child, src),
            "super_interfaces" | "extends_interfaces" => {
                for list in children(child) {
                    if list.kind() == "type_list" {
                        ty.supers.extend(types(list, src, true));
                    }
                }
            }
            "formal_parameters" => {
                for component in children(child) {
                    let name = match component.kind() {
                        "formal_parameter" => component.child_by_field_name("name"),
                        "spread_parameter" => children(component)
                            .pop()
                            .and_then(|d| d.child_by_field_name("name")),
                        _ => continue,
                    };
                    match name.and_then(|n| text(n, src)) {
                        Some(name) => ty.add((name, 0), false),
                        None => ty.unclear = true,
                    }
                }
            }
            _ => {}
        }
    }
    Some(ty)
}

/// The types a `type_list` or `superclass` names, and whether they are
/// [`listed`](Super::listed).
fn types<'a>(list: Node, src: &'a str, listed: bool) -> Vec<Super<'a>> {
    children(list)
        .into_iter()
        .filter(|n| n.is_named())
        .map(|n| Super {
            name: type_name(n, src),
            path: (n.kind() == "scoped_type_identifier")
                .then(|| text(n, src))
                .flatten(),
            listed,
            line: n.start_position().row + 1,
        })
        .collect()
}

/// The simple names in a `permits` clause; `None` if one can't be read.
fn permitted<'a>(clause: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let list = children(clause)
        .into_iter()
        .find(|c| c.kind() == "type_list")?;
    children(list)
        .into_iter()
        .filter(|n| n.is_named())
        .map(|n| match n.kind() {
            "type_identifier" => text(n, src),
            // `p.A`
            "scoped_type_identifier" => children(n)
                .pop()
                .filter(|last| last.kind() == "type_identifier")
                .and_then(|last| text(last, src)),
            _ => None,
        })
        .collect()
}

/// The simple name of a type written `I` or `I<..>`, or a path in [`MARKERS`].
fn type_name<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    let name = text(node, src)?;
    match node.kind() {
        "type_identifier" => Some(name),
        "scoped_type_identifier" => MARKERS
            .iter()
            .any(|(_, _, path)| *path == name)
            .then_some(name),
        _ => None,
    }
}

fn method<'a>(node: Node, src: &'a str) -> Option<Method<'a>> {
    let name = text(node.child_by_field_name("name")?, src)?;
    let params = children(node.child_by_field_name("parameters")?)
        .into_iter()
        .filter(|n| matches!(n.kind(), "formal_parameter" | "spread_parameter"))
        .count();
    Some((name, params))
}

/// The type, name and value of each variable `node` declares with a value and a
/// type [`type_name`] reads.
fn initialized<'t, 'a>(node: Node<'t>, src: &'a str) -> Vec<(&'a str, &'a str, Node<'t>)> {
    let Some(interface) = node
        .child_by_field_name("type")
        .and_then(|n| type_name(n, src))
    else {
        return Vec::new();
    };
    let mut cursor = node.walk();
    node.children_by_field_name("declarator", &mut cursor)
        // `K k[]` is an array.
        .filter(|d| d.child_by_field_name("dimensions").is_none())
        .filter_map(|d| {
            let name = text(d.child_by_field_name("name")?, src)?;
            Some((interface, name, d.child_by_field_name("value")?))
        })
        .collect()
}

/// The return type and name of a method, when [`type_name`] reads the type.
fn returned<'a>(method: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    if method.child_by_field_name("dimensions").is_some() {
        return None;
    }
    let interface = type_name(method.child_by_field_name("type")?, src)?;
    Some((interface, text(method.child_by_field_name("name")?, src)?))
}

/// Whether the interface method `node` repeats a public method of `Object`, so
/// that every object has it.
fn repeats_object(node: Node, method: Method, src: &str) -> bool {
    match method {
        ("toString" | "hashCode", 0) => true,
        ("equals", 1) => {
            let param = node.child_by_field_name("parameters").and_then(|p| {
                children(p)
                    .into_iter()
                    .find(|c| c.kind() == "formal_parameter")
            });
            param.is_some_and(|p| {
                p.child_by_field_name("dimensions").is_none()
                    && p.child_by_field_name("type")
                        .and_then(|t| text(t, src))
                        .is_some_and(|t| matches!(t, "Object" | "java.lang.Object"))
            })
        }
        _ => false,
    }
}

fn is_marked_functional(node: Node, src: &str) -> bool {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .flat_map(children)
        .filter(|c| is_annotation(c.kind()))
        .filter_map(|c| text(c.child_by_field_name("name")?, src))
        .any(|name| {
            matches!(
                name,
                "FunctionalInterface" | "java.lang.FunctionalInterface"
            )
        })
}

/// The simple name an import binds and its path; `None` for `a.*`.
fn import<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    if children(node).iter().any(|c| c.kind() == "asterisk") {
        return None;
    }
    let path = path(node)?;
    let name = path.child_by_field_name("name").unwrap_or(path);
    Some((text(name, src)?, text(path, src)?))
}

/// The name in a `package` or `import` declaration.
fn path(node: Node) -> Option<Node> {
    children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
}

/// Whether a modifier or annotation of this kind is on `node`.
fn has_modifier(node: Node, is: impl Fn(&str) -> bool) -> bool {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .any(|m| children(m).iter().any(|c| is(c.kind())))
}

fn is_annotation(kind: &str) -> bool {
    matches!(kind, "annotation" | "marker_annotation")
}

/// The children of `n` without comments, anonymous nodes included.
fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}
