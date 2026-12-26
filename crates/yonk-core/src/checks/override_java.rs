//! Part of check 1, [`FindingKind::BrokenReference`]: one side removes a
//! method from a Java class or interface, changes its parameters or its return
//! type, or makes it static or more visible, and the other adds an `@Override`
//! of it as it was. Git merges this cleanly, but the result does not compile
//! (`method does not override or implement a method from a supertype`, `return
//! type int is not compatible with long`, `overridden method is static`, or
//! `attempting to assign weaker access privileges; was public`).
//!
//! # A removed method
//!
//! A method with `@Override` that one side added to a class, record, enum,
//! interface or anonymous class, when no supertype in the merged text declares
//! a method it may override, and one of them did until the other side removed
//! it. Parameters are compared by the simple names of their types, and a type
//! parameter may be any reference type.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a supertype the merge's files don't show (even a JDK one), or whose
//! name may mean another type, also of a type around it, whose member types
//! are in scope; an annotation on a superclass or its fields (Lombok writes
//! methods); cyclic supertypes; the body of an enum constant; methods of
//! `Object`, and those every enum or the components of a record have; another
//! type named `Override`. An `@Override` of the same method name that had no
//! target before the merge keeps the check silent too.
//!
//! The supertype must have fewer methods of that name than before; else the
//! parameters may have changed, see below. Not reported is a method removed
//! from a type nested more than one level deep, whose methods are no entities
//! of their own.
//!
//! # Changed parameters
//!
//! The same `@Override` without a target, when the supertype has as many
//! methods of that name as before or more, and exactly one of them has
//! parameters that no method of that name had: the other side changed the
//! types or the number of the parameters. The merge must have kept that
//! method, and the old one must be the only one the override could match, with
//! the same parameters. The rules for doubt above hold here as well.
//!
//! Known misses: a parameter with type arguments, or whose type is a type
//! parameter, in the old method, the new one or the override; a type replaced
//! by one of the same simple name from another package; two or more new
//! overloads at once; a method of a type nested more than one level deep; an
//! override without `@Override`, which is legal Java but no longer overrides.
//!
//! # A changed return type
//!
//! An `@Override` that one side added with the return type the method had,
//! when the other side changed that type and the merge kept both. One of the
//! two types must be primitive or `void`: there Java wants them equal. The
//! supertype's method must be the only one the override may match, with the
//! same parameters, and one it can override; every other method it may match
//! must disagree with it too. The rules for doubt above hold here as well. A
//! method of the same name whose return type was already wrong before the
//! merge, with or without `@Override`, keeps the check silent. So does an
//! override that already did not fit one of its supertypes' methods, by its
//! return type, its access or as that is static, even if it fit the others.
//!
//! A public method without `@Override` counts too when its class, enum or
//! record names the interface with the method in its own `implements`, and it
//! has no parameters or only primitives and arrays of them. A class of the same
//! simple name may be another type (`p.Item`, `q.Item`), and then the method is
//! a legal overload.
//!
//! Known misses: two reference types, arrays included, as the new one may be a
//! subtype; a type parameter as the return type or that of a parameter; an
//! implementation without `@Override` that has a parameter of any class or
//! interface type, even `String`; any other override without `@Override`, as
//! one of a superclass's method, under an indirect interface or in an anonymous
//! class; a method that was there before its class got the `implements`; the
//! accessors of a record, and methods named like those of `Object` or of every
//! enum; an override that another supertype still agrees with; `[]` added or
//! removed after the parameters (`int size()[]`); a method of a type nested
//! more than one level deep.
//!
//! # A method made static or more visible
//!
//! An `@Override` that one side added, when the other side made the method
//! `static`, or gave it an access (package-private, `protected`, `public`)
//! above that of the override, and the merge kept both. A method of an
//! interface is public with or without the word. The supertype must be the
//! same kind of type in every version, and have only that method for the
//! override to match, as for a return type; the rules for doubt are the same.
//!
//! Known misses: an override without `@Override`; one that was there before
//! and whose access the other side lowered; a method made `static final`; an
//! override that another supertype's method still fits; a method of a type
//! nested more than one level deep.
//!
//! # All of them
//!
//! A type in another file is found as in the `impls_java` module: by package,
//! in the same source tree or, from a test tree, the main tree of its module.
//! Files without a `package` share the default package of their tree.
//!
//! An `@Override` that the name-only check already reported as a use of the
//! method is not reported again.
//!
//! # Cost
//!
//! Nothing but a look at the entities' names and headers unless a side removed
//! a method from a Java type, changed the types or number of a method's
//! parameters, changed a return type to or from a primitive or `void`, or
//! added `static` or a wider access to a method, and the other changed a Java
//! file that has the word `Override` and that method's name. For a return type
//! in a file with an interface, `implements` does instead of `Override`. Then
//! one walk of each Java file per version, and of the input versions only when
//! the merged text has such an override.

use super::{
    strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS,
    THEIRS,
};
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

/// The return types an override must repeat exactly.
const EXACT: &[&str] = &[
    "void", "boolean", "byte", "short", "int", "long", "char", "float", "double",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let mut names = candidates(&files);
    names.extend(reparametered(&files));
    let retyped = retyped(&files);
    let remodified = remodified(&files);
    if names.is_empty() && retyped.is_empty() && remodified.is_empty() {
        return;
    }
    let changes = [
        (Change::Returns, &retyped),
        (Change::Static, &remodified),
        (Change::Weaker, &remodified),
    ];
    let Some(merged) = Version::new(&files, MERGED) else {
        return;
    };
    let mut dangling = merged.dangling(&names);
    let mut clashing: Vec<Clashing> = changes
        .iter()
        .flat_map(|(change, names)| merged.clashing(names, *change))
        .collect();
    clashing.retain_mut(|c| c.method.is_override || merged.implements(c));
    if dangling.is_empty() && clashing.is_empty() {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        Version::new(&files, BASE),
        Version::new(&files, OURS),
        Version::new(&files, THEIRS),
    ) else {
        return;
    };
    for v in [&base, &ours, &theirs] {
        // Without a target before the merge.
        let old: HashSet<&str> = v.dangling(&names).iter().map(|d| d.method.name).collect();
        dangling.retain(|d| !old.contains(d.method.name));
        // Wrong in the same way before the merge.
        for (change, names) in changes {
            let old = v.clashing(names, change);
            let old: HashSet<&str> = old.iter().map(|c| c.method.name).collect();
            clashing.retain(|c| c.change != change || !old.contains(c.method.name));
        }
        // Refused before the merge, even if another supertype's method fit.
        clashing.retain(|c| {
            let ty = merged.types.get(c.ty);
            ty.is_some_and(|ty| !v.misfits(ty, c.method))
        });
    }

    // The name of the supertype the method was in.
    let mut broken: BTreeMap<Key, &str> = BTreeMap::new();
    // That name, and the method's parameters before and after.
    let mut moved: BTreeMap<Key, [String; 3]> = BTreeMap::new();
    for d in &dangling {
        let Some(ty) = merged.types.get(d.ty) else {
            continue;
        };
        let reached = || d.chain.iter().filter_map(|&t| merged.types.get(t));
        if reached().chain([ty]).any(|t| may_declare(opaque, t.name)) {
            continue;
        }
        for (side, remover, adder) in [
            (MergeSide::Ours, &ours, &theirs),
            (MergeSide::Theirs, &theirs, &ours),
        ] {
            let added = adder.overrides(ty, d.method);
            if added.len() <= base.overrides(ty, d.method).len()
                || !remover.overrides(ty, d.method).is_empty()
            {
                continue;
            }
            let key = (d.ty, d.method.name, side);
            let versions = [&base, remover, adder, &merged];
            let inherits = |up: &Type| added.iter().any(|&t| adder.reaches(t, up));
            let target = reached()
                .filter(|up| removed(up, d.method, ty, versions) == Some(true) && inherits(up))
                .map(|up| up.name)
                .min();
            keep_least(&mut broken, key, target);
            let target = reached()
                .filter_map(|up| {
                    let (old, new) = changed_params(up, d.method, ty, versions)?;
                    inherits(up).then(|| [up.name.to_string(), old, new])
                })
                .min();
            keep_least(&mut moved, key, target);
        }
    }
    for (key, target) in broken {
        let did = format!("removed `{target}.{}`", key.1);
        report(&files, &merged, key, &did, "an `@Override` of it", out);
    }
    for (key, [up, old, new]) in moved {
        let did = format!(
            "changed the parameters of `{up}.{}` from `{old}` to `{new}`",
            key.1
        );
        // The override has exactly the old ones.
        let what = format!("an `@Override` of it with `{old}`");
        report(&files, &merged, key, &did, &what, out);
    }

    // The supertype's name, its method's return type or access before and
    // after, and that of the override; and whether that has an `@Override`.
    let mut wrong: BTreeMap<(Change, Key), ([String; 4], bool)> = BTreeMap::new();
    for c in &clashing {
        let Some(ty) = merged.types.get(c.ty) else {
            continue;
        };
        let reached = || c.chain.iter().filter_map(|&t| merged.types.get(t));
        if reached().chain([ty]).any(|t| may_declare(opaque, t.name)) {
            continue;
        }
        for (side, changer, adder) in [
            (MergeSide::Ours, &ours, &theirs),
            (MergeSide::Theirs, &theirs, &ours),
        ] {
            let mut added = adder.overrides(ty, c.method);
            if added.len() <= base.overrides(ty, c.method).len()
                || !changer.overrides(ty, c.method).is_empty()
            {
                continue;
            }
            // The merge kept the override as it was added.
            added.retain(|&t| {
                adder.types.get(t).is_some_and(|t| {
                    t.methods.iter().any(|m| {
                        (m.is_override || !c.method.is_override)
                            && m.surely_matches(c.method)
                            && match c.change {
                                Change::Returns => m.returns == c.method.returns,
                                Change::Static | Change::Weaker => {
                                    m.is_static == c.method.is_static && m.access == c.method.access
                                }
                            }
                    })
                })
            });
            let target = c
                .targets
                .iter()
                .filter_map(|&up| merged.types.get(up))
                .filter(|up| added.iter().any(|&t| adder.reaches(t, up)))
                .filter_map(|up| {
                    let versions = [&base, changer, adder, &merged];
                    let [old, new, own] = match c.change {
                        Change::Returns => {
                            if !c.method.is_override && !same_kind(up, versions) {
                                return None;
                            }
                            let (old, new) = changed_return(up, c.method, ty, versions)?;
                            [old.text(), new.text(), c.method.returns?.text()]
                        }
                        Change::Static | Change::Weaker => {
                            let of = changed_modifier(up, c.method, ty, c.change, versions)?;
                            [of.0, of.1, c.method.access_in(ty.kind)].map(|a| a.text().to_string())
                        }
                    };
                    Some(([up.name.to_string(), old, new, own], c.method.is_override))
                })
                .min();
            let key = (c.change, (c.ty, c.method.name, side));
            keep_least(&mut wrong, key, target);
        }
    }
    for ((change, key), ([up, old, new, own], is_override)) in wrong {
        let method = format!("`{up}.{}`", key.1);
        let added = if is_override {
            "an `@Override` of it"
        } else {
            "an implementation of it"
        };
        let (did, what) = match change {
            Change::Returns => (
                format!("changed the return type of {method} from `{old}` to `{new}`"),
                format!("{added} that returns `{own}`"),
            ),
            Change::Static => (format!("made {method} static"), added.to_string()),
            Change::Weaker => (
                format!("made {method} {new}"),
                format!("{added} that is {own}"),
            ),
        };
        report(&files, &merged, key, &did, &what, out);
    }
}

/// How a supertype's method stops fitting a method that overrides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    /// Its return type is another.
    Returns,
    /// It is static.
    Static,
    /// It is more visible than the override.
    Weaker,
}

impl Change {
    const ALL: [Change; 3] = [Change::Returns, Change::Static, Change::Weaker];

    /// Whether `method` of the type `ty` surely does not fit `m` of its
    /// supertype `up` in this way, if it overrides that.
    fn misfit(self, ty: &Type, method: &Method, up: &Type, m: &Method) -> bool {
        if self == Change::Returns {
            return m.clashes(method);
        }
        if method.is_static || method.access == Access::Private {
            // It overrides nothing.
            return false;
        }
        match self {
            Change::Static => m.hides(),
            _ => !m.is_fixed() && m.access_in(up.kind) > method.access_in(ty.kind),
        }
    }
}

/// What a finding is about: the merged type with the override, the method's
/// name, and the side that changed the supertype.
type Key<'a> = (usize, &'a str, MergeSide);

/// Put `value` at `key`, unless a smaller one is there.
fn keep_least<K: Ord, V: Ord>(map: &mut BTreeMap<K, V>, key: K, value: Option<V>) {
    let Some(value) = value else {
        return;
    };
    match map.get_mut(&key) {
        Some(found) if *found <= value => {}
        Some(found) => *found = value,
        None => {
            map.insert(key, value);
        }
    }
}

/// Add the finding for the override of `method` in the merged type `t`: what
/// `side` `did`, and `what` the other side added. Nothing when the file already
/// has one for that method and side.
fn report(
    files: &[&FileAnalysis],
    merged: &Version,
    (t, method, side): Key,
    did: &str,
    what: &str,
    out: &mut Vec<Finding>,
) {
    let Some(ty) = merged.types.get(t) else {
        return;
    };
    let path = files.get(ty.file).and_then(|f| f.path);
    // The body of an anonymous or nested class has no entities, so there
    // the name-only check may see the method's name as a use.
    if out.iter().any(|f| {
        f.kind == FindingKind::BrokenReference
            && f.path.as_deref() == path
            && f.symbol == method
            && f.side == Some(side)
    }) {
        return;
    }
    let place = match ty.kind {
        Kind::Anonymous => "an anonymous class".to_string(),
        _ => format!("`{}`", ty.name),
    };
    out.push(Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: method.to_string(),
        side: Some(side),
        message: format!(
            "{} {did}, but {} added {what} in {place}",
            side.name(),
            side.other().name(),
        ),
    });
}

/// The names of the methods one side removed from a type, when the other side
/// changed a file that may have an `@Override` of it. Reads no tree.
fn candidates<'f>(files: &[&'f FileAnalysis]) -> HashSet<&'f str> {
    let mut out = HashSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (s, o) = (side.version(), side.other().version());
        let removed: HashSet<&str> = files
            .iter()
            .filter(|f| f.src[s] != f.src[BASE])
            .flat_map(|f| {
                let left = |name: &String| f.defs[s].get(name).copied().unwrap_or(0);
                f.defs[BASE]
                    .iter()
                    .filter(move |(name, count)| left(name) < **count)
                    .filter_map(|(name, _)| Some(name.rsplit_once('.')?.1))
            })
            .collect();
        if removed.is_empty() {
            continue;
        }
        let texts: Vec<&str> = files
            .iter()
            .filter(|f| f.src[o] != f.src[BASE] && f.src[o].contains("Override"))
            .map(|f| f.src[o])
            .collect();
        out.extend(
            removed
                .into_iter()
                .filter(|name| texts.iter().any(|text| text.contains(name))),
        );
    }
    out
}

/// The names of the methods whose return type one side changed to or from one
/// of [`EXACT`], when the other side changed a file that may have an
/// `@Override` of it, or the implementation of an interface's method. Reads no
/// tree.
fn retyped<'f>(files: &[&'f FileAnalysis]) -> HashSet<&'f str> {
    changed_headers(files, true, returned, |_, base, new| {
        // Any two may be the same method: a parameter's name may have changed
        // too. An overload only added or removed has no pair.
        base.iter().any(|(old, _)| {
            new.iter()
                .any(|(new, _)| old != new && (EXACT.contains(old) || EXACT.contains(new)))
        })
    })
}

/// The names of the methods of which one side changed the types or the number
/// of the parameters, when the other side changed a file that may have an
/// `@Override` of it. Reads no tree.
fn reparametered<'f>(files: &[&'f FileAnalysis]) -> HashSet<&'f str> {
    changed_headers(files, false, returned, |full, base, new| {
        if is_constructor(full) {
            return false;
        }
        let mut old: Vec<_> = base.iter().map(|(_, p)| written_types(p)).collect();
        let mut added = false;
        for (_, params) in new {
            let types = written_types(params);
            match old.iter().position(|o| *o == types) {
                Some(at) => {
                    old.swap_remove(at);
                }
                None => added = true,
            }
        }
        added && !old.is_empty()
    })
}

/// The names of the methods one side made static or more visible, when the
/// other side changed a file that may have an `@Override` of it. Reads no tree.
fn remodified<'f>(files: &[&'f FileAnalysis]) -> HashSet<&'f str> {
    changed_headers(files, false, scanned, |full, base, new| {
        let raised = |old: &Scanned, new: &Scanned| {
            // Nothing overrides a private method.
            old.access != Access::Private
                && ((new.is_static && !old.is_static) || new.access > old.access)
                && written_types(old.params) == written_types(new.params)
        };
        !is_constructor(full)
            && base
                .iter()
                .any(|old| new.iter().any(|new| raised(old, new)))
    })
}

/// Whether the entity `full` is named like the type it is in.
fn is_constructor(full: &str) -> bool {
    let mut parts = full.rsplit('.');
    parts.next() == parts.next()
}

/// The names of the methods one side changed, when the other side changed a
/// file that may have an `@Override` of it or, with `plain` and for a file with
/// an interface, a class that implements one. `read` gets the text of a method
/// and its name. `is` gets the full name, what was read of the methods of that
/// name that only base has, and of those only that side has. Reads no tree.
fn changed_headers<'f, H: PartialEq>(
    files: &[&'f FileAnalysis],
    plain: bool,
    read: impl Fn(&'f str, &str) -> Option<H>,
    is: impl Fn(&str, &[H], &[H]) -> bool,
) -> HashSet<&'f str> {
    let mut out = HashSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (s, o) = (side.version(), side.other().version());
        // Each text, and whether it has the word `Override`.
        let texts: Vec<(&str, bool)> = files
            .iter()
            .filter(|f| f.src[o] != f.src[BASE])
            .map(|f| (f.src[o], f.src[o].contains("Override")))
            .filter(|(text, marked)| *marked || (plain && text.contains("implements")))
            .collect();
        if texts.is_empty() {
            continue;
        }
        for f in files.iter().filter(|f| f.src[s] != f.src[BASE]) {
            let plain = plain && f.src[BASE].contains("interface");
            if !plain && !texts.iter().any(|(_, marked)| *marked) {
                continue;
            }
            let mut changed: HashMap<&'f str, [Vec<H>; 2]> = HashMap::new();
            for (v, i) in [(BASE, 0), (s, 1)] {
                for e in f.entities[v].iter() {
                    let full = strip_dup_suffix(&e.name);
                    let Some((_, method)) = full.rsplit_once('.') else {
                        continue;
                    };
                    let text = f.src[v].get(e.span.clone());
                    let Some(header) = text.and_then(|text| read(text, method)) else {
                        continue;
                    };
                    let [base, new] = changed.entry(full).or_default();
                    if i == 0 {
                        base.push(header);
                    } else if let Some(at) = base.iter().position(|h| *h == header) {
                        base.swap_remove(at);
                    } else {
                        new.push(header);
                    }
                }
            }
            out.extend(changed.into_iter().filter_map(|(full, [base, new])| {
                let (_, method) = full.rsplit_once('.')?;
                let mut texts = texts.iter().filter(|(_, marked)| plain || *marked);
                let found = is(full, &base, &new) && texts.any(|(text, _)| text.contains(method));
                found.then_some(method)
            }));
        }
    }
    out
}

/// The last word of a method's return type, empty when that ends in `]` or `>`,
/// and the text of its parameters.
type Header<'a> = (&'a str, &'a str);

/// The [`Header`] of the method `name` that `text` declares.
fn returned<'a>(text: &'a str, name: &str) -> Option<Header<'a>> {
    scanned(text, name).map(|s| (s.returns, s.params))
}

/// What the text of a method says before its body.
#[derive(Debug, PartialEq)]
struct Scanned<'a> {
    /// See [`Header`].
    returns: &'a str,
    params: &'a str,
    is_static: bool,
    /// As written: a method of an interface may say nothing and be public.
    access: Access,
}

/// What `text` says of the method `name` that it declares: the word before
/// `name (`, what the parentheses hold, and the modifiers. `None` for anything
/// but a method. Only a first look: the syntax trees decide.
fn scanned<'a>(text: &'a str, name: &str) -> Option<Scanned<'a>> {
    let (mut is_static, mut access) = (false, Access::Package);
    let mut depth = 0usize;
    // The last two tokens outside parentheses, empty unless a word.
    let (mut before, mut last) = ("", "");
    // The text after the parenthesis that opens the parameters.
    let mut params = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let len = match skipped(rest) {
            Some(len) => len,
            None if in_word(c) => {
                let len = rest.find(|c| !in_word(c)).unwrap_or(rest.len());
                if depth == 0 {
                    (before, last) = (last, rest.get(..len)?);
                    is_static |= last == "static";
                    access = Access::from_word(last).unwrap_or(access);
                }
                len
            }
            None => {
                match c {
                    '(' => {
                        if depth == 0 && last == name {
                            params = Some(rest.get(1..)?);
                        }
                        depth += 1;
                    }
                    ')' => {
                        depth = depth.saturating_sub(1);
                        if let (0, Some(params)) = (depth, params) {
                            let len = params.len().checked_sub(rest.len())?;
                            return Some(Scanned {
                                returns: before,
                                params: params.get(..len)?,
                                is_static,
                                access,
                            });
                        }
                    }
                    '{' | ';' | '=' if depth == 0 => return None,
                    _ => {}
                }
                if depth == 0 && !c.is_whitespace() {
                    (before, last) = (last, "");
                }
                c.len_utf8()
            }
        };
        rest = rest.get(len..)?;
    }
    None
}

/// The last word of each parameter's type and its array dimensions, read from
/// the text of a method's parameters. Only a first look, as [`returned`].
fn written_types(params: &str) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    // In parentheses or type arguments.
    let mut depth = 0usize;
    // Of the current parameter: its last two words, and its dimensions.
    let (mut before, mut last, mut dims) = ("", "", 0);
    let mut rest = params;
    loop {
        let c = rest.chars().next();
        if c.is_none() || (c == Some(',') && depth == 0) {
            // `K this` is the receiver.
            if !before.is_empty() && last != "this" {
                out.push((before, dims));
            }
            (before, last, dims) = ("", "", 0);
        }
        let Some(c) = c else {
            return out;
        };
        let len = match skipped(rest) {
            Some(len) => len,
            None if in_word(c) => {
                let len = rest.find(|c| !in_word(c)).unwrap_or(rest.len());
                if let (0, Some(word)) = (depth, rest.get(..len).filter(|_| c != '@')) {
                    (before, last) = (last, word);
                }
                len
            }
            None if depth == 0 && rest.starts_with("...") => {
                dims += 1;
                3
            }
            None => {
                match c {
                    '(' | '<' => depth += 1,
                    ')' | '>' => depth = depth.saturating_sub(1),
                    '[' if depth == 0 => dims += 1,
                    _ => {}
                }
                c.len_utf8()
            }
        };
        rest = rest.get(len..).unwrap_or("");
    }
}

/// Whether `c` is part of a word. An annotation is a word of its own, never a
/// method's name.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '@')
}

/// The length of the comment or literal `text` starts with.
fn skipped(text: &str) -> Option<usize> {
    if text.starts_with("//") {
        return Some(text.find('\n').unwrap_or(text.len()));
    }
    if let Some(comment) = text.strip_prefix("/*") {
        return Some(comment.find("*/").map_or(text.len(), |i| i + 4));
    }
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    Some(1 + quoted(text.get(1..)?, quote))
}

/// The length of a literal up to and with its closing `quote`.
fn quoted(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if !escaped && c == quote {
            return i + c.len_utf8();
        }
        escaped = !escaped && c == '\\';
    }
    text.len()
}

/// Whether a file that can't be read may declare the type `name`.
fn may_declare(opaque: &[&str], name: &str) -> bool {
    !name.is_empty()
        && ["class", "interface"].iter().any(|word| {
            let text = format!("{word} {name}");
            opaque.iter().any(|o| o.contains(&text))
        })
}

/// Whether `remover` took the method that `method` of the merged type `ty`
/// overrides out of `up`, and `adder` still has it. `up` must be the only type
/// of its name, in one file, in every version.
fn removed(
    up: &Type,
    method: &Method,
    ty: &Type,
    [base, remover, adder, merged]: [&Version; 4],
) -> Option<bool> {
    let [b, r, a, _] = [
        base.same(up)?,
        remover.same(up)?,
        adder.same(up)?,
        merged.same(up)?,
    ];
    let same_package = merged.same_package(up, ty)?;
    let has = |t: &Type| {
        t.methods.iter().any(|m| {
            let visible = m.is_open() || t.kind == Kind::Interface || same_package;
            !m.is_fixed() && visible && m.may_match(method)
        })
    };
    let count = |t: &Type| t.methods.iter().filter(|m| m.name == method.name).count();
    Some(has(b) && has(a) && !r.methods.iter().any(|m| m.may_match(method)) && count(r) < count(b))
}

/// The parameters, before and after, of the method that `method` of the merged
/// type `ty` overrides in `up`, when only `changer` changed their types or
/// number and the merge kept that. `up` is found as in [`removed`].
fn changed_params(
    up: &Type,
    method: &Method,
    ty: &Type,
    [base, changer, adder, merged]: [&Version; 4],
) -> Option<(String, String)> {
    let same_package = merged.same_package(up, ty)?;
    let (before, after) = (base.same(up)?, changer.same(up)?);
    let old = before.target(method, same_package)?;
    adder.same(up)?.target(method, same_package)?;
    let named = |t: &Type| t.methods.iter().filter(|m| m.name == method.name).count();
    if after.methods.iter().any(|m| m.may_match(method)) || named(after) < named(before) {
        return None;
    }
    // The only method of that name that base has nothing like.
    let mut added = after
        .methods
        .iter()
        .filter(|m| m.name == method.name && !before.methods.iter().any(|old| old.may_match(m)));
    let new = added.next().filter(|_| added.next().is_none())?;
    let kept = merged
        .same(up)?
        .methods
        .iter()
        .any(|m| m.surely_matches(new));
    let clear = kept && ![old, new, method].iter().any(|m| m.is_generic);
    clear.then_some((old.signature()?, new.signature()?))
}

/// The return types, before and after, of the method of `up` that `method` of
/// the merged type `ty` overrides, when only `changer` changed it and the
/// merge kept that. `up` is found as in [`removed`].
fn changed_return<'a>(
    up: &Type,
    method: &Method,
    ty: &Type,
    [base, changer, adder, merged]: [&Version<'a>; 4],
) -> Option<(Param<'a>, Param<'a>)> {
    let same_package = merged.same_package(up, ty)?;
    let returns = |v: &Version<'a>| v.same(up)?.target(method, same_package)?.returns;
    let (old, new) = (returns(base)?, returns(changer)?);
    let changed = old != new && !old.var && !new.var;
    (changed && returns(adder)? == old && returns(merged)? == new).then_some((old, new))
}

/// The access, before and after, of the method of `up` that `method` of the
/// merged type `ty` overrides, when only `changer` made it static or raised its
/// access, as `change` says, and the merge kept that. `up` is found as in
/// [`removed`].
fn changed_modifier(
    up: &Type,
    method: &Method,
    ty: &Type,
    change: Change,
    versions: [&Version; 4],
) -> Option<(Access, Access)> {
    if !same_kind(up, versions) {
        return None;
    }
    let [base, changer, adder, merged] = versions;
    let same_package = merged.same_package(up, ty)?;
    let old = |v: &Version| {
        let target = v.same(up)?.target(method, same_package)?;
        Some(target.access_in(up.kind))
    };
    let new = |v: &Version| {
        let target = v.same(up)?.pick(method, same_package, change)?;
        (change != Change::Static || target.hides()).then(|| target.access_in(up.kind))
    };
    let (before, after) = (old(base)?, new(changer)?);
    let changed = change == Change::Static || after > before;
    (changed && old(adder)? == before && new(merged)? == after).then_some((before, after))
}

/// Whether `up` is a class in all the versions, or an interface in all, and so
/// on.
fn same_kind(up: &Type, versions: [&Version; 4]) -> bool {
    versions
        .iter()
        .all(|v| v.same(up).is_some_and(|t| t.kind == up.kind))
}

/// An `@Override` method of a type, none of whose supertypes has it.
struct Dangling<'v, 'a> {
    ty: usize,
    method: &'v Method<'a>,
    /// Every supertype.
    chain: Vec<usize>,
}

/// A method of a type that does not fit the one it overrides.
struct Clashing<'v, 'a> {
    /// What does not fit.
    change: Change,
    ty: usize,
    method: &'v Method<'a>,
    /// Every supertype.
    chain: Vec<usize>,
    /// Those with the method that does not fit.
    targets: Vec<usize>,
}

/// The type of a parameter, or the one a method returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Param<'a> {
    /// Without its package, outer types and type arguments.
    name: &'a str,
    /// Array dimensions; `int...` has one.
    dims: usize,
    /// Or `void`.
    primitive: bool,
    /// The name may be that of a type parameter.
    var: bool,
}

impl Param<'_> {
    fn may_equal(&self, other: &Param) -> bool {
        if self.var || other.var {
            let bare = |p: &Param| p.primitive && p.dims == 0;
            return !bare(self) && !bare(other);
        }
        self.name == other.name && self.dims == other.dims
    }

    /// Whether a method that returns one surely can't override one that
    /// returns the other. Two reference types may be subtypes.
    fn clashes(&self, other: &Param) -> bool {
        let exact = |p: &Param| p.primitive && p.dims == 0;
        !self.var
            && !other.var
            && (exact(self) || exact(other))
            && (self.name != other.name || self.dims != other.dims)
    }

    fn text(&self) -> String {
        format!("{}{}", self.name, "[]".repeat(self.dims))
    }
}

/// Who may use a method, from the fewest on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Access {
    Private,
    Package,
    Protected,
    Public,
}

impl Access {
    /// The access a modifier gives.
    fn from_word(word: &str) -> Option<Self> {
        match word {
            "private" => Some(Access::Private),
            "protected" => Some(Access::Protected),
            "public" => Some(Access::Public),
            _ => None,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Access::Private => "private",
            Access::Package => "package-private",
            Access::Protected => "protected",
            Access::Public => "public",
        }
    }
}

#[derive(Debug)]
struct Method<'a> {
    name: &'a str,
    /// `None` for a type not read.
    params: Vec<Option<Param<'a>>>,
    /// `None` for a type not read.
    returns: Option<Param<'a>>,
    /// A parameter may have type arguments.
    is_generic: bool,
    is_override: bool,
    is_static: bool,
    is_final: bool,
    /// As written; see [`access_in`](Self::access_in).
    access: Access,
}

impl Method<'_> {
    /// Private, static or final: nothing overrides it.
    fn is_fixed(&self) -> bool {
        self.is_static || self.is_final || self.access == Access::Private
    }

    /// Public or protected.
    fn is_open(&self) -> bool {
        self.access >= Access::Protected
    }

    /// The access of the method in a type of this kind.
    fn access_in(&self, kind: Kind) -> Access {
        match (kind, self.access) {
            (Kind::Interface, Access::Package) => Access::Public,
            (_, access) => access,
        }
    }

    /// Whether it is static, so that a subtype can't have an instance method
    /// like it. One that is final too is left out.
    fn hides(&self) -> bool {
        self.is_static && !self.is_final && self.access != Access::Private
    }

    /// Whether one of the two may override the other, by name and parameters.
    fn may_match(&self, other: &Method) -> bool {
        self.name == other.name
            && self.params.len() == other.params.len()
            && self
                .params
                .iter()
                .zip(&other.params)
                .all(|pair| match pair {
                    (Some(a), Some(b)) => a.may_equal(b),
                    _ => true,
                })
    }

    /// Whether the two surely have the same name and parameters.
    fn surely_matches(&self, other: &Method) -> bool {
        self.name == other.name
            && self.params == other.params
            && self.params.iter().all(|p| p.is_some_and(|p| !p.var))
    }

    /// The types of the parameters; `None` if one was not read.
    fn signature(&self) -> Option<String> {
        let types: Option<Vec<String>> = self.params.iter().map(|p| Some((*p)?.text())).collect();
        Some(format!("({})", types?.join(", ")))
    }

    /// Whether the return type of one surely does not fit the other's.
    fn clashes(&self, other: &Method) -> bool {
        matches!((self.returns, other.returns), (Some(a), Some(b)) if a.clashes(&b))
    }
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
    /// Superclass and interfaces; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
    methods: Vec<Method<'a>>,
    /// The components of a record.
    components: Vec<&'a str>,
    /// It may have methods its text does not show.
    unclear: bool,
}

impl<'a> Type<'a> {
    /// Whether `method` overrides one that no file shows.
    fn implied(&self, method: &Method) -> bool {
        OBJECT_METHODS.contains(&method.name)
            || (self.kind == Kind::Enum && ENUM_METHODS.contains(&method.name))
            || (method.params.is_empty() && self.components.contains(&method.name))
    }

    /// The method that `method` of a subtype surely overrides: the only one it
    /// may match.
    fn target(&self, method: &Method, same_package: bool) -> Option<&Method<'a>> {
        self.found(method, same_package).filter(|m| !m.is_fixed())
    }

    /// The method `change` is about, for `method` of a subtype: its
    /// [`target`](Self::target), or what that was before it became static.
    fn pick(&self, method: &Method, same_package: bool, change: Change) -> Option<&Method<'a>> {
        match change {
            Change::Static => self.found(method, same_package),
            Change::Returns | Change::Weaker => self.target(method, same_package),
        }
    }

    /// The only method that `method` of a subtype may match, if it surely does
    /// and is visible there.
    fn found(&self, method: &Method, same_package: bool) -> Option<&Method<'a>> {
        let mut found = self.methods.iter().filter(|m| m.may_match(method));
        let target = found.next().filter(|_| found.next().is_none())?;
        let visible = target.is_open() || self.kind == Kind::Interface || same_package;
        (visible && target.surely_matches(method)).then_some(target)
    }

    /// What tells the type from others of its file: its name, or for an
    /// anonymous class that of its supertype.
    fn key(&self) -> (bool, &'a str) {
        match self.supers.first() {
            Some(Some(name)) if self.kind == Kind::Anonymous => (true, name),
            _ => (false, self.name),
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
    type_params: HashSet<&'a str>,
}

/// One version of all Java files of the merge.
struct Version<'a> {
    files: Vec<Names<'a>>,
    types: Vec<Type<'a>>,
    by_name: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Version<'a> {
    /// `None` if a file has no tree or a syntax error, or `@Override` may mean
    /// another annotation.
    fn new(files: &[&FileAnalysis<'a>], v: usize) -> Option<Self> {
        let mut out = Version {
            files: Vec::with_capacity(files.len()),
            types: Vec::new(),
            by_name: HashMap::new(),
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
        (!out.has_other_override()).then_some(out)
    }

    /// The only type called `name`.
    fn only(&self, name: &str) -> Option<usize> {
        match self.by_name.get(name)?.as_slice() {
            &[t] => Some(t),
            _ => None,
        }
    }

    /// The type of the merge that `name` means at `at` in `file`, if that is
    /// certain once no unseen type is around `at` ([`chain`](Self::chain)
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
        let found = if imports.peek().is_some() {
            // Nothing can import from the default package.
            let full = format!("{}.{name}", there.package?);
            imports.all(|(_, path)| *path == full)
        } else {
            here.package == there.package
        };
        (ty.top_level && found).then_some(t)
    }

    /// The type that is `other`, of any version, in this one: the only one of
    /// its name, in the same file.
    fn same(&self, other: &Type) -> Option<&Type<'a>> {
        self.types
            .get(self.only(other.name)?)
            .filter(|ty| ty.file == other.file)
    }

    /// Whether `@Override` may mean another annotation.
    fn has_other_override(&self) -> bool {
        self.by_name.contains_key("Override")
            || self
                .files
                .iter()
                .flat_map(|f| &f.imports)
                .any(|(name, path)| *name == "Override" && *path != "java.lang.Override")
    }

    /// Every supertype of `start`; `None` when that is unclear, or one may
    /// have methods its text does not show.
    fn chain(&self, start: usize) -> Option<Vec<usize>> {
        let kind = self.types.get(start)?.kind;
        if matches!(kind, Kind::Annotation | Kind::Constant) {
            return None;
        }
        // Each type to read, and whether `start` inherits from it. The types
        // around those only have to be known: a member type they inherit from
        // a type not seen would hide the one `resolve` finds.
        let mut todo = vec![(start, true)];
        let mut seen = HashSet::from([(start, true)]);
        let mut chain = Vec::new();
        // From each type `start` inherits from to its direct supertypes.
        let mut edges: Vec<(usize, usize)> = Vec::new();
        while let Some((t, inherited)) = todo.pop() {
            let up = self.types.get(t)?;
            if inherited && t != start {
                if up.unclear {
                    return None;
                }
                chain.push(t);
            }
            let mut next: Vec<(usize, bool)> = up.outer.map(|o| (o, false)).into_iter().collect();
            for name in &up.supers {
                let to = self.resolve(up.file, (*name)?, up.at)?;
                if inherited {
                    edges.push((t, to));
                }
                next.push((to, inherited));
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        // Take off the types without supertypes until none is left. A cycle
        // never goes.
        while !edges.is_empty() {
            let before = edges.len();
            let lower: HashSet<usize> = edges.iter().map(|e| e.0).collect();
            edges.retain(|e| lower.contains(&e.1));
            if edges.len() == before {
                return None;
            }
        }
        Some(chain)
    }

    /// The `@Override` methods called one of `names` that surely have no
    /// target.
    fn dangling(&self, names: &HashSet<&str>) -> Vec<Dangling<'_, 'a>> {
        let mut out = Vec::new();
        for (t, ty) in self.types.iter().enumerate() {
            let mut methods = ty
                .methods
                .iter()
                .filter(|m| m.is_override && names.contains(m.name) && !ty.implied(m))
                .peekable();
            if methods.peek().is_none() {
                continue;
            }
            let Some(chain) = self.chain(t) else {
                continue;
            };
            let ups = || chain.iter().filter_map(|&up| self.types.get(up));
            for method in methods {
                if !ups().any(|up| up.methods.iter().any(|m| m.may_match(method))) {
                    out.push(Dangling {
                        ty: t,
                        method,
                        chain: chain.clone(),
                    });
                }
            }
        }
        out
    }

    /// The methods called one of `names`, with or without `@Override`, that in
    /// the way of `change` surely do not fit any of those they may override.
    fn clashing(&self, names: &HashSet<&str>, change: Change) -> Vec<Clashing<'_, 'a>> {
        let mut out = Vec::new();
        if names.is_empty() {
            return out;
        }
        for (t, ty) in self.types.iter().enumerate() {
            let mut methods = ty
                .methods
                .iter()
                .filter(|m| names.contains(m.name) && !ty.implied(m))
                .peekable();
            if methods.peek().is_none() {
                continue;
            }
            let Some(chain) = self.chain(t) else {
                continue;
            };
            let ups = || {
                chain
                    .iter()
                    .filter_map(|&up| Some((up, self.types.get(up)?)))
            };
            for method in methods {
                let fits = |up: &Type, m: &Method| {
                    m.may_match(method) && !change.misfit(ty, method, up, m)
                };
                if ups().any(|(_, up)| up.methods.iter().any(|m| fits(up, m))) {
                    continue;
                }
                let targets: Vec<usize> = ups()
                    .filter(|(_, up)| {
                        self.same_package(up, ty)
                            .is_some_and(|same| up.pick(method, same, change).is_some())
                    })
                    .map(|(up, _)| up)
                    .collect();
                if !targets.is_empty() {
                    out.push(Clashing {
                        change,
                        ty: t,
                        method,
                        chain: chain.clone(),
                        targets,
                    });
                }
            }
        }
        out
    }

    /// Whether `method` of `ty`, both of any version, is here too and in any way
    /// surely does not fit one of the methods it overrides, whether or not it
    /// fits the others.
    fn misfits(&self, ty: &Type, method: &Method) -> bool {
        self.types.iter().enumerate().any(|(t, own)| {
            if own.file != ty.file || own.key() != ty.key() {
                return false;
            }
            let mut methods = own
                .methods
                .iter()
                .filter(|m| m.name == method.name && m.params == method.params)
                .peekable();
            if methods.peek().is_none() {
                return false;
            }
            let Some(chain) = self.chain(t) else {
                return false;
            };
            let ups = || chain.iter().filter_map(|&up| self.types.get(up));
            methods.any(|method| {
                ups().any(|up| {
                    let same_package = self.same_package(up, own) == Some(true);
                    Change::ALL.iter().any(|&change| {
                        // Nothing inherits the static method of an interface.
                        (change != Change::Static || up.kind != Kind::Interface)
                            && up
                                .pick(method, same_package, change)
                                .is_some_and(|m| change.misfit(own, method, up, m))
                    })
                })
            })
        })
    }

    /// Whether the method of `c`, without `@Override`, surely implements one
    /// whose return type changed: it is in a class that names the interface
    /// itself, and its parameters are primitives or arrays of them. A class of
    /// the same simple name may be another type, which makes the method an
    /// overload. Keeps only such interfaces as targets.
    fn implements(&self, c: &mut Clashing) -> bool {
        let Some(ty) = self.types.get(c.ty) else {
            return false;
        };
        if c.change != Change::Returns
            || !matches!(ty.kind, Kind::Class | Kind::Enum | Kind::Record)
            || c.method.is_static
            || c.method.access != Access::Public
            || !c
                .method
                .params
                .iter()
                .all(|p| p.is_some_and(|p| p.primitive))
        {
            return false;
        }
        c.targets.retain(|&up| {
            self.types
                .get(up)
                .is_some_and(|up| up.kind == Kind::Interface && ty.supers.contains(&Some(up.name)))
        });
        !c.targets.is_empty()
    }

    /// Whether the files of two types are in the same package.
    fn same_package(&self, a: &Type, b: &Type) -> Option<bool> {
        Some(self.files.get(a.file)?.package == self.files.get(b.file)?.package)
    }

    /// The types that are `ty`, of any version, once per `@Override` of
    /// `method` they have; when `method` has none, once per method like it.
    fn overrides(&self, ty: &Type, method: &Method) -> Vec<usize> {
        let types = self.types.iter().enumerate();
        types
            .filter(|(_, t)| t.file == ty.file && t.key() == ty.key())
            .flat_map(|(i, t)| t.methods.iter().map(move |m| (i, m)))
            .filter(|(_, m)| m.is_override || !method.is_override)
            .filter(|(_, m)| m.name == method.name && m.params == method.params)
            .map(|(i, _)| i)
            .collect()
    }

    /// Whether the type `t` surely inherits from `up`, of any version.
    fn reaches(&self, t: usize, up: &Type) -> bool {
        let same = |t: &usize| {
            let ty = self.types.get(*t);
            ty.is_some_and(|ty| ty.file == up.file && ty.name == up.name)
        };
        self.chain(t).is_some_and(|chain| chain.iter().any(same))
    }

    /// Add what `tree`, the version's text `src` of `file`, declares.
    fn read(&mut self, file: usize, tree: &Tree, src: &'a str) -> Option<()> {
        if tree.root_node().has_error() {
            return None;
        }
        let mut names = Names::default();
        let first = self.types.len();
        // The types around the current node, innermost last: end byte, index.
        let mut around: Vec<(usize, usize)> = Vec::new();
        walk(tree, |node| {
            while around.last().is_some_and(|a| node.start_byte() >= a.0) {
                around.pop();
            }
            let within = around.last().map(|a| a.1);
            if let Some(mut ty) = declared(node, src, within) {
                ty.file = file;
                around.push((node.end_byte(), self.types.len()));
                self.types.push(ty);
                return;
            }
            match node.kind() {
                "package_declaration" => names.package = path(node).and_then(|n| text(n, src)),
                "import_declaration" => names.imports.extend(import(node, src)),
                "type_parameter" => names.type_params.extend(
                    children(node)
                        .into_iter()
                        .find(|c| c.kind() == "type_identifier")
                        .and_then(|n| text(n, src)),
                ),
                "method_declaration" | "field_declaration" => {
                    let Some(ty) = within.and_then(|t| self.types.get_mut(t)) else {
                        return;
                    };
                    if node.kind() == "field_declaration" {
                        ty.unclear |=
                            ty.kind != Kind::Interface && has_modifier(node, is_annotation);
                    } else if let Some(method) = method(node, src) {
                        ty.methods.push(method);
                    } else {
                        ty.unclear = true;
                    }
                }
                _ => {}
            }
        });
        let methods = self
            .types
            .iter_mut()
            .skip(first)
            .flat_map(|t| &mut t.methods);
        for method in methods {
            let params = method.params.iter_mut().flatten();
            for ty in params.chain(&mut method.returns) {
                ty.var = names.type_params.contains(ty.name);
            }
        }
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
        methods: Vec::new(),
        components: Vec::new(),
        unclear: kind == Kind::Annotation,
    };
    match kind {
        Kind::Constant => return Some(ty),
        Kind::Anonymous => {
            // `outer.new I() {}` names a member of the type of `outer`.
            let bare = parent.child(0).is_some_and(|c| c.kind() == "new");
            let name = parent.child_by_field_name("type").filter(|_| bare);
            ty.supers = vec![name.and_then(|n| type_name(n, src))];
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
    ty.unclear |= kind != Kind::Interface && has_modifier(node, is_annotation);
    for child in children(node) {
        match child.kind() {
            "superclass" => ty.supers.extend(types(child, src)),
            "super_interfaces" | "extends_interfaces" => {
                for list in children(child) {
                    if list.kind() == "type_list" {
                        ty.supers.extend(types(list, src));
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
                    ty.components.extend(name.and_then(|n| text(n, src)));
                }
            }
            _ => {}
        }
    }
    Some(ty)
}

/// The types a `type_list` or `superclass` names.
fn types<'a>(list: Node, src: &'a str) -> Vec<Option<&'a str>> {
    children(list)
        .into_iter()
        .filter(|n| n.is_named())
        .map(|n| type_name(n, src))
        .collect()
}

/// The simple name of a type written `I` or `I<..>`.
fn type_name<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    (node.kind() == "type_identifier")
        .then(|| text(node, src))
        .flatten()
}

fn method<'a>(node: Node, src: &'a str) -> Option<Method<'a>> {
    let is_override = |n: &Node| {
        is_annotation(n.kind())
            && n.child_by_field_name("name")
                .and_then(|n| text(n, src))
                .is_some_and(|name| matches!(name, "Override" | "java.lang.Override"))
    };
    let params = node.child_by_field_name("parameters")?;
    Some(Method {
        name: text(node.child_by_field_name("name")?, src)?,
        params: children(params)
            .into_iter()
            .filter(|n| n.is_named() && n.kind() != "receiver_parameter")
            .map(|n| param(n, src))
            .collect(),
        returns: node
            .child_by_field_name("type")
            .and_then(|ty| type_of(ty, dimensions(node), src)),
        is_generic: text(params, src)?.contains('<'),
        is_override: children(node)
            .into_iter()
            .filter(|c| c.kind() == "modifiers")
            .any(|m| children(m).iter().any(is_override)),
        is_static: has_modifier(node, |m| m == "static"),
        is_final: has_modifier(node, |m| m == "final"),
        access: ["private", "protected", "public"]
            .into_iter()
            .find(|word| has_modifier(node, |m| m == *word))
            .and_then(Access::from_word)
            .unwrap_or(Access::Package),
    })
}

/// The type of one parameter; `None` for a form not read.
fn param<'a>(node: Node, src: &'a str) -> Option<Param<'a>> {
    let (ty, declarator, dims) = match node.kind() {
        "formal_parameter" => (node.child_by_field_name("type")?, node, 0),
        "spread_parameter" => {
            let mut parts = children(node)
                .into_iter()
                .filter(|c| c.is_named() && c.kind() != "modifiers" && !is_annotation(c.kind()));
            (parts.next()?, parts.next()?, 1)
        }
        _ => return None,
    };
    type_of(ty, dims + dimensions(declarator), src)
}

/// The type `ty` with `dims` more array dimensions; `None` for a form not
/// read.
fn type_of<'a>(mut ty: Node, mut dims: usize, src: &'a str) -> Option<Param<'a>> {
    while ty.kind() == "array_type" {
        dims += dimensions(ty);
        ty = ty.child_by_field_name("element")?;
    }
    if ty.kind() == "generic_type" {
        ty = children(ty).into_iter().next()?;
    }
    if ty.kind() == "scoped_type_identifier" {
        ty = children(ty).pop()?;
    }
    let primitive = matches!(
        ty.kind(),
        "integral_type" | "floating_point_type" | "boolean_type" | "void_type"
    );
    (primitive || ty.kind() == "type_identifier").then_some(())?;
    Some(Param {
        name: text(ty, src)?,
        dims,
        primitive,
        var: false,
    })
}

/// How many `[]` the `dimensions` of `node` have.
fn dimensions(node: Node) -> usize {
    node.child_by_field_name("dimensions").map_or(0, |d| {
        children(d).iter().filter(|c| c.kind() == "[").count()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::analyze;
    use std::path::Path;

    const K: &str = "class K {\n    void run() {\n    }\n}\n";
    const EMPTY: &str = "class K {\n}\n";
    const EDITED: &str = "class K {\n    void run() {\n        go();\n    }\n}\n";
    const B: &str = "class B extends K {\n    @Override\n    void run() {\n    }\n}\n";

    /// The names of a merge of `K.java` on one side, `B.java` on the other.
    fn names(k: &str, b: &str) -> Vec<String> {
        names_of(candidates, K, k, b)
    }

    fn names_of(
        find: for<'f> fn(&[&'f FileAnalysis]) -> HashSet<&'f str>,
        base: &str,
        k: &str,
        b: &str,
    ) -> Vec<String> {
        let lang = crate::Language::from_path(Path::new("K.java")).unwrap();
        let found =
            [[k, base, "", b], [base, k, b, ""]].map(|[k_ours, k_theirs, b_ours, b_theirs]| {
                let files = [
                    analyze(lang, Some("K.java"), [base, k_ours, k_theirs, k]).unwrap(),
                    analyze(lang, Some("B.java"), ["", b_ours, b_theirs, b]).unwrap(),
                ];
                let files: Vec<&FileAnalysis> = files.iter().collect();
                let mut names: Vec<String> = find(&files).iter().map(|n| n.to_string()).collect();
                names.sort_unstable();
                names
            });
        assert_eq!(found[0], found[1]);
        found[0].clone()
    }

    /// Without a candidate, the check reads no tree.
    #[test]
    fn other_changes_give_no_candidate() {
        assert_eq!(names(EMPTY, B), ["run"]);
        for (what, k, b) in [
            ("a body edit and an @Override", EDITED, B),
            ("a removal alone", EMPTY, ""),
            ("an @Override alone", K, B),
            (
                "a removal and a class without @Override",
                EMPTY,
                "class B extends K {\n    void run() {}\n}\n",
            ),
            (
                "a removal and an @Override of another method",
                EMPTY,
                "class B extends K {\n    @Override\n    void go() {}\n}\n",
            ),
        ] {
            assert!(names(k, b).is_empty(), "{what}");
        }
    }

    /// Without a name here either, the check reads no tree.
    #[test]
    fn only_a_changed_exact_return_type_is_retyped() {
        let class = |method: &str| format!("class K {{\n    {method}\n}}\n");
        let sub = "class B extends K {\n    @Override\n    int size(int x) {\n        return 2;\n    }\n}\n";
        let plain = sub.replace("    @Override\n", "");
        let old = "int size(int x) { return 1; }";
        let doc = |method: &str| {
            format!("/** See {{@code int size(}}, it's one. */\n    @Foo(\")\")\n    @Bar({{1}}) // size(\n    {method}")
        };
        let of = |base: &str, k: &str, b: &str| names_of(retyped, &class(base), &class(k), b);
        for (base, k) in [
            (old, "long size(int x) { return 1; }"),
            (old, "Integer size(int x) { return 1; }"),
            (old, "int[] size(int x) { return null; }"),
            ("List<A> size(int x) { return a; }", old),
            ("void size(int x) {}", old),
            (&doc(old), &doc("long size(int x) { return 1; }")),
            (
                &doc("abstract int /* a */ size /* b */ (int x);"),
                &doc("abstract long size(int x);"),
            ),
            // An overload that has the old or the new type.
            (
                old,
                "long size(int y) { return 1; }\n\n    int size() { return 1; }",
            ),
            (
                "int size(int x) { return 1; }\n\n    long size() { return 1; }",
                "long size(int x) { return 1; }",
            ),
            (
                "int size(int x) { return 1; }\n\n    long size() { return 1; }",
                "long size(int x) { return 1; }\n\n    int size() { return 1; }",
            ),
        ] {
            assert_eq!(of(base, k, sub), ["size"], "{base} -> {k}");
            assert!(of(base, k, &plain).is_empty(), "no Override: {base} -> {k}");
            assert!(of(base, k, "").is_empty(), "alone: {base} -> {k}");
        }
        for (what, base, k) in [
            ("nothing", old, old.to_string()),
            ("a body edit", old, "int size(int x) { return 3; }".into()),
            ("a modifier", old, format!("public {old}")),
            (
                "a renamed parameter",
                old,
                "int size(int y) { return 1; }".into(),
            ),
            (
                "an overload",
                old,
                format!("{old}\n\n    long size(long x) {{ return 1; }}"),
            ),
            (
                "an overload and a body edit",
                old,
                "long size() { return 1; }\n\n    int size(int x) { return 3; }".into(),
            ),
            (
                "a removed overload",
                "int size(int x) { return 1; }\n\n    long size() { return 1; }",
                old.into(),
            ),
            (
                "two methods in another order",
                "int size(int x) { return 1; }\n\n    long size() { return 1; }",
                "long size() { return 1; }\n\n    int size(int x) { return 1; }".into(),
            ),
            (
                "two class types",
                "Number size(int x) { return 1; }",
                "Integer size(int x) { return 1; }".into(),
            ),
            ("a field", "int size = 1;", "long size = 1;".into()),
        ] {
            assert!(of(base, &k, sub).is_empty(), "{what}");
        }
    }

    #[test]
    fn any_text_has_a_returned_word_or_none() {
        let text =
            "/** é size( */ @Ünï(\"\\\")é\") @size(1) public <T> Größe /*é*/ size (int x) { }";
        assert_eq!(returned(text, "size"), Some(("Größe", "int x")));
        assert_eq!(returned("a.b.List<int[]> size()", "size"), Some(("", "")));
        assert_eq!(returned("size()", "size"), Some(("", "")));
        assert_eq!(
            returned("int size(@A(\")\") int x /* ) */, int y) {}", "size"),
            Some(("int", "@A(\")\") int x /* ) */, int y"))
        );
        for i in 0..=text.len() {
            for part in [text.get(..i), text.get(i..)].into_iter().flatten() {
                returned(part, "size");
            }
        }
        for odd in [
            "",
            "\"",
            "'\\",
            "/*",
            "/*/",
            "/",
            "//",
            ")(",
            "é",
            "\"é",
            "int size",
            "int size(",
            "int size(int x",
        ] {
            assert_eq!(returned(odd, "size"), None, "{odd}");
        }
    }

    /// Without a name here either, the check reads no tree.
    #[test]
    fn only_changed_parameter_types_are_reparametered() {
        let class = |methods: &str| format!("class K {{\n    {methods}\n}}\n");
        let sub = "class B extends K {\n    @Override\n    void run(int x) {\n    }\n}\n";
        let plain = sub.replace("    @Override\n", "");
        let of = |base: &str, k: &str, b: &str| names_of(reparametered, &class(base), &class(k), b);
        let old = "void run(int x) {}";
        for (base, k) in [
            (old, "void run(long x) {}"),
            (old, "void run(Integer x) {}"),
            (old, "void run(int[] x) {}"),
            (old, "void run(int... x) {}"),
            (old, "void run() {}"),
            ("void run() {}", old),
            (old, "void run(int x, int y) {}"),
            (old, "void run(@A(\"int x\") final /* int */ long x) {}"),
            // One of two overloads.
            (
                "void run(int x) {}\n\n    void run(char x) {}",
                "void run(char x) {}\n\n    void run(long x) {}",
            ),
        ] {
            assert_eq!(of(base, k, sub), ["run"], "{base} -> {k}");
            assert!(of(base, k, &plain).is_empty(), "no Override: {base} -> {k}");
            assert!(of(base, k, "").is_empty(), "alone: {base} -> {k}");
        }
        for (what, base, k) in [
            ("nothing", old, old),
            ("a body edit", old, "void run(int x) { go(); }"),
            ("a return type", old, "int run(int x) { return 1; }"),
            ("a renamed parameter", old, "void run(int y) {}"),
            ("final", old, "void run(final int x) {}"),
            ("an annotation", old, "void run(@A(1) int x) {}"),
            ("a receiver", old, "void run(K this, int x) {}"),
            (
                "a written package",
                "void run(String x) {}",
                "void run(java.lang.String x) {}",
            ),
            (
                "type arguments",
                "void run(Map<A, B> x) {}",
                "void run(Map<A, List<B>> x) {}",
            ),
            ("dimensions", "void run(int[] x) {}", "void run(int x[]) {}"),
            (
                "an overload",
                old,
                "void run(long x) {}\n\n    void run(int y) {}",
            ),
            (
                "a removed overload",
                "void run(long x) {}\n\n    void run(int y) {}",
                old,
            ),
            ("a constructor", "K(int run) {}", "K(long run) {}"),
            ("a field", "int run = 1;", "long run = 1;"),
        ] {
            assert!(of(base, k, sub).is_empty(), "{what}");
        }
    }

    /// Without a name here either, the check reads no tree.
    #[test]
    fn only_static_or_a_raised_access_is_remodified() {
        let class = |methods: &str| format!("class K {{\n    {methods}\n}}\n");
        let sub = "class B extends K {\n    @Override\n    void run(int x) {\n    }\n}\n";
        let plain = "class B implements K {\n    void run(int x) {\n    }\n}\n";
        let of = |base: &str, k: &str, b: &str| names_of(remodified, &class(base), &class(k), b);
        let old = "void run(int x) {}";
        for (base, k) in [
            (old, "static void run(int x) {}"),
            (old, "@A(1) static /* a */ <T> void run(int y) {}"),
            (old, "protected void run(int x) {}"),
            (old, "public void run(int x) {}"),
            ("protected void run(int x) {}", "public void run(int x) {}"),
            // One of two overloads.
            (
                "void run(int x) {}\n\n    public void run() {}",
                "public void run() {}\n\n    public void run(int x) {}",
            ),
        ] {
            assert_eq!(of(base, k, sub), ["run"], "{base} -> {k}");
            assert!(of(base, k, plain).is_empty(), "no Override: {base} -> {k}");
            assert!(of(base, k, "").is_empty(), "alone: {base} -> {k}");
        }
        for (what, base, k) in [
            ("nothing", old, old),
            ("a body edit", old, "void run(int x) { go(); }"),
            (
                "the word in a comment",
                old,
                "/* static */ void run(int x) {}",
            ),
            (
                "the word in the body",
                old,
                "void run(int x) { class A { public static int a; } }",
            ),
            ("lowered access", "public void run(int x) {}", old),
            ("no longer static", "static void run(int x) {}", old),
            ("a private method", "private void run(int x) {}", old),
            ("final", old, "final void run(int x) {}"),
            (
                "an overload",
                old,
                "void run(int x) { go(); }\n\n    public static void run() {}",
            ),
            ("a constructor", "K(int run) {}", "public K(int run) {}"),
            ("a field", "int run = 1;", "public static int run = 1;"),
        ] {
            assert!(of(base, k, sub).is_empty(), "{what}");
        }
    }

    /// Only the method of an interface needs no `@Override`.
    #[test]
    fn a_class_that_implements_is_enough_for_an_interface() {
        let plain =
            "class B implements K {\n    public int size() {\n        return 2;\n    }\n}\n";
        let of = |kind: &str, b: &str| {
            let k = |ty: &str| format!("{kind} K {{\n    {ty} size();\n}}\n");
            names_of(retyped, &k("int"), &k("long"), b)
        };
        assert_eq!(of("interface", plain), ["size"]);
        assert!(of("abstract class", plain).is_empty());
        assert!(of("interface", &plain.replace("implements", "extends")).is_empty());
        assert!(of("interface", &plain.replace("size", "go")).is_empty());
    }

    #[test]
    fn any_text_has_written_types() {
        let text = "K this, final @Ünï(\"\\\")é,\") Größe /*é,*/ a, a.b.Map<int[], X<Y>>[] b[], int... c // d,\n";
        let types = [("Größe", 0), ("Map", 2), ("int", 1)];
        assert_eq!(written_types(text), types);
        for i in 0..=text.len() {
            for part in [text.get(..i), text.get(i..)].into_iter().flatten() {
                written_types(part);
            }
        }
        for odd in [
            "", " ", ",", ",,", "int", "\"", "'\\", "/*", "/*/", "/", ")(", ">", "é", "\"é",
            "K this", "(int x", "[...",
        ] {
            assert_eq!(written_types(odd), [], "{odd}");
        }
    }
}
