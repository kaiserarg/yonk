//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Java
//! class or method `final`, or a class `abstract`, and the other adds an
//! `extends`, an override or a `new` that this forbids; or one side drops the
//! `static` of a method and the other adds a call `K.run()`; or one side turns
//! a class into an interface, or back, and the other adds an `extends K`, a
//! `new K()` or an `implements K`; or one side drops `AutoCloseable`,
//! `Closeable` or `Iterable` from the `implements` of a class and the other
//! adds a try-with-resources or a for-each over it. Git merges this cleanly,
//! but the result does not compile (`cannot inherit from final K`, `K is
//! abstract; cannot be instantiated`, `non-static method run() cannot be
//! referenced from a static context`, `no interface expected here`, `interface
//! expected here`, `incompatible types`, `for-each not applicable`).
//!
//! # What counts
//!
//! A class or method is followed when every version of the merge declares it
//! once, in the same file and class and, for a method, with the same parameter
//! types, exactly one side added the modifier (or dropped `static`), and the
//! merge kept that. It is broken by
//!
//! - for a class now `final`: `class B extends K` and `new K() { .. }`;
//! - for a class now `abstract`: `new K(..)` without a body;
//! - for a method now `final`: a method with the same name and parameter types
//!   in a class, named or anonymous, that inherits from `K`;
//! - for a method no longer `static`: outside `K`, a call `K.run(..)` with a
//!   fitting number of arguments, or a `K::run` that is assigned or cast;
//! - for a class now an interface: `class U extends K` and `new K(..)` without
//!   a body;
//! - for an interface now a class: `implements K` of a class, enum or record;
//! - for a class without `AutoCloseable`: `try (K k = ..)`, and `try (var k =
//!   new K(..))` or one over a local or parameter declared as `K`;
//! - for a class without `Iterable`: `for (.. : new K(..))`, or over a local or
//!   parameter declared as `K`.
//!
//! A file is reported when the other side added such a use to one of its types
//! and the merged text has one. The restricting side must have none at all:
//! otherwise it was broken before the merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a merge with a Java file that can't be parsed (see [`looks_like_java`]);
//! a type name that is declared twice, is a type parameter, or is imported from
//! elsewhere; a type of another source tree (see [`sees`]); a type name used
//! inside a type with a supertype the merge doesn't show, from which it may
//! inherit a member type of that name; cyclic superclasses; a parameter type
//! that may mean different types in the two files (see
//! [`means_same`](Version::means_same)). Static and private methods override
//! nothing, nor does a method in another package when `K`'s is
//! package-private.
//!
//! For a class that became an interface, or back, so is a use that did not
//! compile before either: of a package-private `K` in another package, `extends
//! K` where `K` was `final`, and `new K()` where it was `abstract`.
//!
//! For a dropped interface, so is a `K` that in the merge may still get it, or
//! the other of the two for a resource: it has a supertype that is not in the
//! merge and is none of a few JDK types known not to. So is an interface name
//! that may not mean the JDK's, a `new` of an abstract `K`, and a value whose
//! type is not written, such as a `var` local or a field.
//!
//! For a dropped `static`, so is a call that an overload still `static` may
//! take, or an instance overload on the side that adds the call; a `K` that is
//! a variable anywhere in the merge, or has Lombok's `@UtilityClass`; a file
//! with an `import static a.B.*`, which may bring a variable `K`; and a method
//! the call may not see.
//!
//! Known misses for a dropped `static`: `p.K.run()`; `K::run` as an argument or
//! `return` value, with varargs, or where `K` has a supertype or another `run`;
//! a call of a statically imported or inherited method; a `K` with a
//! superclass; the methods of interfaces, enums and records; uses inside `K`;
//! and a `static` on another line than the method's name and its `(`, unless
//! that line has only modifiers or starts with an annotation.
//!
//! Known misses for a class that became an interface, or back: `new K(1) { .. }`,
//! as an interface has no constructor; an `interface J extends K` or a lambda
//! for a `K` that became a class; and a change from or to an enum, a record or
//! an annotation.
//!
//! Known misses for all but a dropped `static`: `K::new`, qualified names
//! (`extends p.K`) and types imported with `.*`.
//!
//! Known misses for `final` and `abstract`: a method or class that is new or
//! whose parameter types changed too, parameters whose type is a type
//! parameter, a static method that hides a `final` one, and a declaration whose
//! line the restricting side also changed before its name.
//!
//! # Cost
//!
//! A comparison of the changed lines of each Java file a side changed. Only
//! when a declaration there may have gained a modifier or lost `static`, or a
//! `class K` may have become an `interface K` or back (the words are compared,
//! so one with a comment before its name is missed): one walk of that file's
//! four versions. Only when one did: one walk of every merged Java file, and
//! then, only if one has a forbidden use, of the other versions that differ
//! from it.

use super::paths_rust::{children, text};
use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

/// Words that may stand before a declaration.
const MODIFIERS: &[&str] = &[
    "public",
    "protected",
    "private",
    "static",
    "final",
    "abstract",
    "synchronized",
    "native",
    "strictfp",
    "sealed",
    "non-sealed",
];

/// Common types of `java.lang`, which every file sees without an import.
const JAVA_LANG: &[&str] = &[
    "Object",
    "String",
    "CharSequence",
    "StringBuilder",
    "Number",
    "Integer",
    "Long",
    "Short",
    "Byte",
    "Character",
    "Boolean",
    "Double",
    "Float",
    "Class",
    "Throwable",
    "Exception",
    "RuntimeException",
    "Runnable",
    "Iterable",
    "Comparable",
];

/// The methods every class inherits from `Object`.
const OBJECT_METHODS: &[&str] = &[
    "clone",
    "equals",
    "finalize",
    "getClass",
    "hashCode",
    "notify",
    "notifyAll",
    "toString",
    "wait",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let changed = |v: usize| files.iter().any(|f| f.src[v] != f.src[BASE]);
    if !changed(OURS) || !changed(THEIRS) {
        return;
    }
    let gated: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            [OURS, THEIRS].iter().any(|&v| {
                may_restrict(f.src[BASE], f.src[v])
                    || may_change_kind(f.src[BASE], f.src[v])
                    || may_drop_interface(f.src[BASE], f.src[v])
            })
        })
        .map(|(file, _)| file)
        .collect();
    if gated.is_empty() {
        return;
    }
    // `None`: a version can't be read, so its uses are unknown.
    if let Some(found) = findings(&files, &gated, opaque) {
        out.extend(found);
    }
}

fn findings(files: &[&FileAnalysis], gated: &[usize], opaque: &[&str]) -> Option<Vec<Finding>> {
    let mut targets = Vec::new();
    for &file in gated {
        targets.extend(restricted(file, files.get(file)?)?);
    }
    if targets.is_empty() || opaque.iter().any(|text| looks_like_java(text)) {
        return Some(Vec::new());
    }
    let merged = Version::new(files, MERGED, opaque, None)?;
    let mut broken: Vec<(&Target, Uses)> =
        targets.iter().map(|t| (t, merged.uses(t, true))).collect();
    broken.retain(|(_, uses)| !uses.is_empty());
    if broken.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, BASE, opaque, Some(&merged))?;
    let ours = Version::new(files, OURS, opaque, Some(&merged))?;
    let theirs = Version::new(files, THEIRS, opaque, Some(&merged))?;

    let mut out = Vec::new();
    for (t, uses) in broken {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if !side.uses(t, true).is_empty() {
            continue; // Broken before the merge.
        }
        if let Change::Dropped(name) = t.change {
            if base.declares_jdk(t, name).is_none() || merged.never_gets(t, name).is_none() {
                continue;
            }
        }
        let (before, after) = (base.uses(t, false), other.uses(t, true));
        let mut by_file: BTreeMap<usize, Added> = BTreeMap::new();
        for (at, offsets) in uses {
            let count = |uses: &Uses| uses.get(&at).map_or(0, Vec::len);
            if count(&after) > count(&before) {
                let (file, form, ty) = at;
                let text = files.get(file)?.src[MERGED];
                let line = |at: usize| Some(text.get(..at)?.matches('\n').count() + 1);
                let lines = offsets.into_iter().map(line).collect::<Option<_>>()?;
                by_file.entry(file).or_default().insert((form, ty), lines);
            }
        }
        for (file, added) in by_file {
            let finding = Finding {
                path: files.get(file)?.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: t.method.as_ref().map_or(t.name, |m| m.name).to_string(),
                side: Some(t.side),
                message: t.message(&added),
            };
            // Two overloads that lost `static` can break the same call.
            if !out.contains(&finding) {
                out.push(finding);
            }
        }
    }
    Some(out)
}

// ------------------------------------------------------------------- Gate

/// Whether `side` may have made a class or method of `base` `final` or
/// `abstract`, or dropped its `static`: a line of `base` is gone, and a new one
/// that declares the same has more of the former words or fewer of the latter,
/// or a new or a gone line has one where that can't be told.
fn may_restrict(base: &str, side: &str) -> bool {
    let restricts = || ["final", "abstract"].iter().any(|word| side.contains(word));
    if base == side || !(restricts() || base.contains("static")) {
        return false;
    }
    let mut lines: HashMap<&str, isize> = HashMap::new();
    for line in base.lines() {
        *lines.entry(line.trim()).or_insert(0) += 1;
    }
    for line in side.lines() {
        *lines.entry(line.trim()).or_insert(0) -= 1;
    }
    // The fewest restricting words, and the most `static`, among the gone lines
    // with each head.
    let mut gone: HashMap<String, Words> = HashMap::new();
    let mut new: Vec<(String, Words)> = Vec::new();
    for (line, n) in lines {
        if n == 0 {
            continue;
        }
        match head(line) {
            Head::Other => {}
            Head::Open(words) => {
                if (n < 0 && words.restricts > 0) || (n > 0 && words.statics > 0) {
                    return true;
                }
            }
            Head::Declares(head, words) if n > 0 => {
                let old = gone.entry(head).or_insert(words);
                old.restricts = words.restricts.min(old.restricts);
                old.statics = words.statics.max(old.statics);
            }
            Head::Declares(head, words) => new.push((head, words)),
        }
    }
    new.iter().any(|(head, words)| {
        gone.get(head)
            .is_some_and(|old| words.restricts > old.restricts || words.statics < old.statics)
    })
}

/// Whether `side` may have made a class of `base` an interface, or an interface
/// a class: it has a `class K` or `interface K` where `base` has the other.
fn may_change_kind(base: &str, side: &str) -> bool {
    if base == side || !(base.contains("interface") || side.contains("interface")) {
        return false;
    }
    let old: HashSet<(bool, &str)> = kinds(base).collect();
    kinds(side).any(|(is_interface, name)| old.contains(&(!is_interface, name)))
}

/// Whether `side` may have dropped a JDK interface from an `implements` of
/// `base`: a line of `base` that names one is gone.
fn may_drop_interface(base: &str, side: &str) -> bool {
    if base == side || !base.contains("implements") {
        return false;
    }
    let named = |line: &&str| line.contains("Closeable") || line.contains("Iterable");
    let mut lines: HashMap<&str, usize> = HashMap::new();
    for line in side.lines().map(str::trim).filter(named) {
        *lines.entry(line).or_insert(0) += 1;
    }
    base.lines().map(str::trim).filter(named).any(|line| {
        let left = lines.entry(line).or_insert(0);
        let gone = *left == 0;
        *left = left.saturating_sub(1);
        gone
    })
}

/// The name after each word `class` or `interface` of `text`, and whether it is
/// the latter.
fn kinds(text: &str) -> impl Iterator<Item = (bool, &str)> {
    let mut words = text.split_whitespace();
    std::iter::from_fn(move || loop {
        let is_interface = match words.next()? {
            "interface" => true,
            "class" => false,
            _ => continue,
        };
        let next = words.clone().next()?;
        let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let name = next.split(|c| !is_name(c)).next().unwrap_or(next);
        if !name.is_empty() {
            return Some((is_interface, name));
        }
    })
}

/// How many words of a line matter here.
#[derive(Debug, Clone, Copy, Default)]
struct Words {
    /// `final` and `abstract`
    restricts: usize,
    /// `static`
    statics: usize,
}

impl Words {
    fn add(&mut self, word: &str) {
        self.restricts += usize::from(matches!(word, "final" | "abstract"));
        self.statics += usize::from(word == "static");
    }

    fn is_empty(self) -> bool {
        self.restricts + self.statics == 0
    }
}

/// What a line says about the modifiers of a class or method.
enum Head {
    /// Nothing.
    Other,
    /// It has such words, but what they belong to is not clear: the line has
    /// only modifiers, or starts with an annotation.
    Open(Words),
    /// The start of a declaration, up to its name and without modifiers, and
    /// the words before that.
    Declares(String, Words),
}

fn head(line: &str) -> Head {
    let mut count = Words::default();
    if line.starts_with('@') {
        // The first `(` may be the annotation's.
        line.split_whitespace().for_each(|word| count.add(word));
        return match count.is_empty() {
            true => Head::Other,
            false => Head::Open(count),
        };
    }
    // A `=` before the `(` starts the value of a variable.
    let end = line.find(['(', '=', ';']).unwrap_or(line.len());
    let mut is_declaration = line.get(end..).is_some_and(|rest| rest.starts_with('('));
    let mut head = String::new();
    let mut words = line.get(..end).unwrap_or(line).split_whitespace();
    while let Some(word) = words.next() {
        if MODIFIERS.contains(&word) {
            count.add(word);
            continue;
        }
        head.push_str(word);
        head.push(' ');
        if word == "class" {
            let name = words.next().unwrap_or("");
            let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
            head.push_str(name.split(|c| !is_name(c)).next().unwrap_or(name));
            is_declaration = true;
            break;
        }
    }
    match (head.is_empty(), count.is_empty()) {
        (true, true) => Head::Other,
        (true, false) => Head::Open(count),
        _ if is_declaration => Head::Declares(head, count),
        _ => Head::Other,
    }
}

/// Whether `text`, of a file that has no path here because it was not
/// analyzed, is Java: it has a `package a.b;`, which Go and Kotlin write
/// without the `;`, and is no protobuf file, which starts with `syntax = ..;`.
fn looks_like_java(text: &str) -> bool {
    let mut package = false;
    for line in text.lines().map(str::trim_start) {
        if line.starts_with("syntax") {
            return false;
        }
        package |= line
            .strip_prefix("package ")
            .is_some_and(|rest| rest.contains(';'));
    }
    package
}

// ---------------------------------------------------------------- Targets

/// How a use breaks the changed declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    /// `class B extends K`
    Subclass,
    /// `new K() { .. }`
    Anonymous,
    /// `new K()`
    New,
    Override,
    /// `K.run()`
    Call,
    /// `K::run`
    Reference,
    /// `class U implements K`
    Implements,
    /// `try (K k = ..)`
    Try,
    /// `for (.. : new K())`
    ForEach,
}

/// The added uses in one file: the form and the type each is in, and its lines
/// in the merged text.
type Added = BTreeMap<(Form, String), Vec<usize>>;

/// What one side made a class or method.
enum Change {
    Final,
    Abstract,
    /// No longer `static`.
    Instance(Dropped),
    /// A class became an interface. Which uses compiled on the other side:
    Interface {
        /// `extends K`, as `K` is not `final` there.
        extends: bool,
        /// `new K()`, as `K` is not `abstract` there.
        new: bool,
    },
    /// An interface became a class.
    Class,
    /// A class no longer `implements` this JDK interface.
    Dropped(&'static str),
}

/// The JDK interfaces that a `try` needs one of.
const CLOSEABLE: &[&str] = &["AutoCloseable", "Closeable"];
/// The one that a for-each needs, unless it loops over an array.
const ITERABLE: &[&str] = &["Iterable"];

/// JDK types that are neither closeable nor iterable.
const NEITHER: &[&str] = &[
    "Object",
    "Runnable",
    "Comparable",
    "Cloneable",
    "Serializable",
];

/// The package of the JDK type `name`, one of those above.
fn jdk_package(name: &str) -> &'static str {
    match name {
        "Closeable" | "Serializable" => "java.io",
        _ => "java.lang",
    }
}

/// What a call of a method that lost its `static` depends on.
struct Dropped {
    takes: Arity,
    /// The overloads that are still static, and those that already were not on
    /// the side that adds the uses.
    blockers: Vec<Arity>,
    /// `K::run` can mean nothing else: `K` has no supertype and no other method
    /// of this name.
    only: bool,
}

/// How many arguments a method takes.
#[derive(Clone, Copy)]
struct Arity {
    params: usize,
    varargs: bool,
}

impl Dropped {
    /// Whether `call`, by its arguments alone, can only mean the method.
    fn breaks(&self, call: &Call) -> bool {
        match call.args {
            Some(args) => {
                self.takes.accepts(args) && !self.blockers.iter().any(|b| b.accepts(args))
            }
            None => self.only && !self.takes.varargs,
        }
    }
}

impl Arity {
    fn accepts(self, args: usize) -> bool {
        match self.varargs {
            true => args + 1 >= self.params,
            false => args == self.params,
        }
    }
}

/// A class or method that one side made `final` or `abstract`, or whose
/// `static` it dropped, or a type it made an interface or a class.
struct Target<'a> {
    file: usize,
    /// The class, or that of the method: its name, and `Outer.Inner`.
    name: &'a str,
    path: String,
    /// The method that changed; `None` for the class itself.
    method: Option<TargetMethod<'a>>,
    change: Change,
    side: MergeSide,
}

struct TargetMethod<'a> {
    name: &'a str,
    /// The text of each parameter's type.
    params: Vec<String>,
    /// Who can see it on the side that adds the uses.
    vis: Vis,
    /// It is package-private there or in the merge.
    in_package: bool,
}

impl Target<'_> {
    fn message(&self, added: &Added) -> String {
        let of = |form: Form| -> Vec<&str> {
            let added = added.keys().filter(|(f, _)| *f == form);
            added.map(|(_, ty)| ty.as_str()).collect()
        };
        let places = |types: Vec<&str>| {
            let types: Vec<String> = types.iter().map(|ty| format!("`{ty}`")).collect();
            types.join(", ")
        };
        let method = self.method.as_ref();
        let called = method.map_or("", |m| m.name);
        let mut uses: Vec<String> = Vec::new();
        // The forms that are reported with their lines.
        let with_lines = if matches!(self.change, Change::Dropped(_)) {
            vec![
                (Form::Try, format!("a `try` over `{}`", self.name)),
                (Form::ForEach, format!("a for-each over `{}`", self.name)),
            ]
        } else if matches!(self.change, Change::Interface { .. } | Change::Class) {
            vec![
                (Form::Subclass, format!("`extends {}`", self.name)),
                (Form::New, format!("`new {}()`", self.name)),
                (Form::Implements, format!("`implements {}`", self.name)),
            ]
        } else {
            uses.extend(of(Form::Subclass).into_iter().map(|ty| {
                let name = ty.rsplit('.').next().unwrap_or(ty);
                format!("`class {name} extends {}`", self.name)
            }));
            for (form, what) in [
                (Form::Anonymous, "an anonymous subclass of it".to_string()),
                (Form::New, format!("`new {}()`", self.name)),
                (Form::Override, "an override of it".to_string()),
            ] {
                let types = of(form);
                if !types.is_empty() {
                    uses.push(format!("{what} in {}", places(types)));
                }
            }
            vec![
                (Form::Call, format!("`{}.{called}()`", self.name)),
                (Form::Reference, format!("`{}::{called}`", self.name)),
            ]
        };
        for (form, what) in with_lines {
            let added = added.iter().filter(|((f, _), _)| *f == form);
            let places: Vec<String> = added
                .map(|((_, ty), lines)| {
                    let s = if lines.len() == 1 { "" } else { "s" };
                    let lines: Vec<String> = lines.iter().map(usize::to_string).collect();
                    format!("`{ty}` (line{s} {})", lines.join(", "))
                })
                .collect();
            if !places.is_empty() {
                uses.push(format!("{what} in {}", places.join(", ")));
            }
        }
        format!(
            "{} made `{}{}` {}, but {} added {}",
            self.side.name(),
            self.path,
            method.map_or(String::new(), |m| format!(".{}", m.name)),
            match self.change {
                Change::Final => "final",
                Change::Abstract => "abstract",
                Change::Instance(_) => "an instance method",
                Change::Interface { .. } => "an interface",
                Change::Class => "a class",
                Change::Dropped("Iterable") => "not `Iterable`",
                Change::Dropped("Closeable") => "not `Closeable`",
                Change::Dropped(_) => "not `AutoCloseable`",
            },
            self.side.other().name(),
            uses.join(", "),
        )
    }
}

/// The classes and methods of `f` that exactly one side made `final` or
/// `abstract`, or whose `static` it dropped, and the types it made an interface
/// or a class. `None` if a version can't be read.
fn restricted<'a>(file: usize, f: &FileAnalysis<'a>) -> Option<Vec<Target<'a>>> {
    let versions = [
        JavaFile::read(f, BASE)?,
        JavaFile::read(f, OURS)?,
        JavaFile::read(f, THEIRS)?,
        JavaFile::read(f, MERGED)?,
    ];
    let mut out = Vec::new();
    for ty in versions[MERGED].types.iter().filter(|ty| ty.is_class) {
        let [Some(b), Some(o), Some(t), Some(m)] = versions.each_ref().map(|v| v.class(&ty.path))
        else {
            continue;
        };
        let all = [b, o, t, m];
        let target = |side, change, method| Target {
            file,
            name: m.name,
            path: m.path.clone(),
            method,
            change,
            side,
        };
        if let Some(side) = added_by(all.map(|ty| ty.is_abstract)) {
            out.push(target(side, Change::Abstract, None));
        }
        for method in m.methods.iter().filter(|m| !m.is_static) {
            if let Some((side, method, dropped)) = dropped(all, method) {
                out.push(target(side, Change::Instance(dropped), Some(method)));
            }
        }
        for family in [CLOSEABLE, ITERABLE] {
            let had = b
                .implements
                .iter()
                .find_map(|written| family.iter().find(|name| last(written) == **name));
            let lacks = |ty: &Type| !ty.implements.iter().any(|w| family.contains(&last(w)));
            if let (Some(name), Some(side)) = (had, added_by(all.map(lacks))) {
                out.push(target(side, Change::Dropped(name), None));
            }
        }
        if let Some(side) = added_by(all.map(|ty| ty.is_final)) {
            out.push(target(side, Change::Final, None));
            continue; // Every override needs a subclass.
        }
        for method in m.methods.iter().filter(|m| m.is_final) {
            let Some(params) = &method.params else {
                continue;
            };
            let [Some(b), Some(o), Some(t), Some(m)] =
                all.map(|ty| ty.method(method.name, params.iter().map(|p| p.text.as_str())))
            else {
                continue;
            };
            let all = [b, o, t, m];
            let Some(side) = added_by(all.map(|m| m.is_final)) else {
                continue;
            };
            if all.iter().any(|m| m.is_static || m.vis == Vis::Private) {
                continue;
            }
            let vis = match side {
                MergeSide::Ours => t.vis,
                MergeSide::Theirs => o.vis,
            };
            let method = TargetMethod {
                name: method.name,
                params: params.iter().map(|p| p.text.clone()).collect(),
                vis,
                in_package: vis == Vis::Package || m.vis == Vis::Package,
            };
            out.push(target(side, Change::Final, Some(method)));
        }
    }
    let is_either = |ty: &Type| ty.is_class || ty.is_interface;
    for ty in versions[MERGED].types.iter().filter(|ty| is_either(ty)) {
        let [Some(b), Some(o), Some(t), Some(m)] = versions.each_ref().map(|v| v.only(&ty.path))
        else {
            continue;
        };
        let all = [b, o, t, m];
        if !all.iter().all(|ty| is_either(ty)) {
            continue;
        }
        let (side, change) = if let Some(side) = added_by(all.map(|ty| ty.is_interface)) {
            let user = match side {
                MergeSide::Ours => t,
                MergeSide::Theirs => o,
            };
            let change = Change::Interface {
                extends: !user.is_final,
                new: !user.is_abstract,
            };
            (side, change)
        } else if let Some(side) = added_by(all.map(|ty| ty.is_class)) {
            (side, Change::Class)
        } else {
            continue;
        };
        out.push(Target {
            file,
            name: m.name,
            path: m.path.clone(),
            method: None,
            change,
            side,
        });
    }
    Some(out)
}

/// The simple name of the type name `written`.
fn last(written: &str) -> &str {
    written.rsplit('.').next().unwrap_or(written)
}

/// The side that dropped the `static` of `method`, which is in the last of the
/// versions `all` of a class, if a call through the class surely breaks.
fn dropped<'a>(
    all: [&Type<'a>; 4],
    method: &Method<'a>,
) -> Option<(MergeSide, TargetMethod<'a>, Dropped)> {
    let params = method.params.as_ref()?;
    let [Some(b), Some(o), Some(t), Some(m)] =
        all.map(|ty| ty.method(method.name, params.iter().map(|p| p.text.as_str())))
    else {
        return None;
    };
    let side = added_by([b, o, t, m].map(|m| !m.is_static))?;
    // A superclass may have a static overload. Those of an interface are not
    // inherited.
    let may_inherit = |ty: &Type| ty.superclass.is_some() || ty.supers.contains(&None);
    if [b, o, t, m].iter().any(|m| m.vis == Vis::Private)
        || all.iter().any(|ty| may_inherit(ty))
        || all[MERGED].is_utility
    {
        return None;
    }
    let (user, vis) = match side {
        MergeSide::Ours => (all[THEIRS], t.vis),
        MergeSide::Theirs => (all[OURS], o.vis),
    };
    let named = |ty: &'_ Type<'a>, is_static: bool| -> Option<Vec<Arity>> {
        let named = ty.methods.iter().filter(|m| m.name == method.name);
        // An overload that can't be read may fit any call.
        let arities: Vec<(bool, Arity)> = named
            .map(|m| Some((m.is_static, m.arity()?)))
            .collect::<Option<_>>()?;
        let wanted = arities.into_iter().filter(|(s, _)| *s == is_static);
        Some(wanted.map(|(_, arity)| arity).collect())
    };
    let mut blockers = named(all[MERGED], true)?;
    blockers.extend(named(user, false)?);
    let is_only = |ty: &Type| {
        ty.supers.is_empty() && ty.methods.iter().filter(|m| m.name == method.name).count() == 1
    };
    let dropped = Dropped {
        takes: method.arity()?,
        blockers,
        only: is_only(all[MERGED]) && is_only(user) && !OBJECT_METHODS.contains(&method.name),
    };
    let method = TargetMethod {
        name: method.name,
        params: params.iter().map(|p| p.text.clone()).collect(),
        vis,
        in_package: vis == Vis::Package || m.vis == Vis::Package,
    };
    Some((side, method, dropped))
}

/// The only side that added a modifier the merge has, given which versions
/// have it.
fn added_by([base, ours, theirs, merged]: [bool; 4]) -> Option<MergeSide> {
    match (base, ours, theirs, merged) {
        (false, true, false, true) => Some(MergeSide::Ours),
        (false, false, true, true) => Some(MergeSide::Theirs),
        _ => None,
    }
}

// --------------------------------------------------------------- One file

/// Who can see a declaration, fewest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Vis {
    Private,
    Package,
    Protected,
    Public,
}

/// The type of a parameter.
struct Param<'a> {
    /// Without whitespace, `[]` after the name included; `T[]` for `T...`.
    text: String,
    /// Every type name in it.
    names: Vec<&'a str>,
}

struct Method<'a> {
    name: &'a str,
    /// `None` if one has a form not read.
    params: Option<Vec<Param<'a>>>,
    /// The last parameter is a `T...`.
    varargs: bool,
    vis: Vis,
    is_static: bool,
    is_final: bool,
}

impl Method<'_> {
    /// `None` if a parameter can't be read.
    fn arity(&self) -> Option<Arity> {
        Some(Arity {
            params: self.params.as_ref()?.len(),
            varargs: self.varargs,
        })
    }
}

/// A type one version of a file declares.
struct Type<'a> {
    /// Empty for a body without a name.
    name: &'a str,
    /// `Outer.Inner`
    path: String,
    /// Declared with `class`.
    is_class: bool,
    /// Declared with `interface`, not `@interface`.
    is_interface: bool,
    is_final: bool,
    is_abstract: bool,
    is_public: bool,
    /// It has Lombok's `@UtilityClass`, which makes every method static.
    is_utility: bool,
    top_level: bool,
    /// The type whose body it is in.
    outer: Option<usize>,
    range: Range<usize>,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// What a class `extends`, or an anonymous one is made from, if that can be
    /// read.
    superclass: Option<&'a str>,
    /// Where the type that a class `extends` starts.
    superclass_at: usize,
    /// The types after `implements` that can be read, and where each starts.
    interfaces: Vec<(&'a str, usize)>,
    /// The name of each type after `implements`, as written.
    implements: Vec<&'a str>,
    /// The simple names of all its supertypes; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
    methods: Vec<Method<'a>>,
}

impl<'a> Type<'a> {
    /// The only method with this name and these parameter types.
    fn method<'p>(
        &self,
        name: &str,
        params: impl Iterator<Item = &'p str> + Clone,
    ) -> Option<&Method<'a>> {
        let mut found = self.methods.iter().filter(|m| {
            let own = m.params.iter().flatten().map(|p| p.text.as_str());
            m.name == name && m.params.is_some() && own.eq(params.clone())
        });
        found.next().filter(|_| found.next().is_none())
    }
}

/// `new K(..)` without a body.
struct New<'a> {
    name: &'a str,
    at: usize,
    within: usize,
}

/// `K.run(..)` or `K::run`, where `K` may also be a variable.
struct Call<'a> {
    class: &'a str,
    method: &'a str,
    /// How many arguments it has; `None` for `K::run`.
    args: Option<usize>,
    at: usize,
    within: usize,
}

/// A `try` resource or a for-each over a value that is written to be a `K`.
struct Over<'a> {
    /// [`Form::Try`] or [`Form::ForEach`].
    form: Form,
    class: &'a str,
    /// Where `class` is written.
    class_at: usize,
    /// The value is a `new K(..)`.
    is_new: bool,
    at: usize,
    within: usize,
}

/// What one version of a file declares and uses.
#[derive(Default)]
struct JavaFile<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single imports, static ones too: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    /// The `a.b` of each `import a.b.*`.
    wildcards: BTreeSet<&'a str>,
    /// It has an `import static a.B.*`.
    static_glob: bool,
    type_params: HashSet<&'a str>,
    /// Every field, enum constant, parameter and local variable.
    vars: HashSet<&'a str>,
    types: Vec<Type<'a>>,
    news: Vec<New<'a>>,
    calls: Vec<Call<'a>>,
    overs: Vec<Over<'a>>,
}

impl<'a> JavaFile<'a> {
    /// Version `v` of `f`. `None` if it has no tree, a syntax error, or a
    /// declaration that can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize) -> Option<Self> {
        let src: &'a str = f.src.get(v)?;
        let tree = f.tree(v)?;
        let tree: &Tree = &tree;
        if tree.root_node().has_error() {
            return None;
        }
        let mut out = JavaFile::default();
        // The types around the current node, innermost last.
        let mut around: Vec<usize> = Vec::new();
        let mut readable = true;
        walk(tree, |node| {
            while around
                .last()
                .and_then(|&t| out.types.get(t))
                .is_some_and(|ty| node.start_byte() >= ty.range.end)
            {
                around.pop();
            }
            let within = around.last().copied();
            if is_type(node) {
                match declared(node, src, &out.types, within) {
                    Some(ty) => {
                        around.push(out.types.len());
                        out.types.push(ty);
                    }
                    None => readable = false,
                }
                return;
            }
            readable &= out.visit(node, src, within).is_some();
        });
        out.root = f.path.map(|p| source_root(p, out.package));
        readable.then_some(out)
    }

    /// Add what `node` itself declares or uses; `None` if it can't be read.
    fn visit(&mut self, node: Node, src: &'a str, within: Option<usize>) -> Option<()> {
        if matches!(node.kind(), "resource" | "enhanced_for_statement") {
            if let Some(within) = within {
                self.overs.extend(over(node, src, within));
            }
        }
        match node.kind() {
            "package_declaration" => self.package = Some(text(path(node)?, src)?),
            "import_declaration" => {
                let path = path(node)?;
                let full = text(path, src)?;
                let has = |kind: &str| children(node).iter().any(|c| c.kind() == kind);
                if has("asterisk") {
                    self.wildcards.insert(full);
                    self.static_glob |= has("static");
                } else {
                    let name = path.child_by_field_name("name").unwrap_or(path);
                    self.imports.push((text(name, src)?, full));
                }
            }
            "type_parameter" => {
                let name = children(node)
                    .into_iter()
                    .find(|c| c.kind() == "type_identifier")?;
                self.type_params.insert(text(name, src)?);
            }
            "method_declaration" => {
                let modifiers = modifiers(node);
                let has = |kind: &str| modifiers.iter().any(|m| m.kind() == kind);
                let list = node.child_by_field_name("parameters")?;
                let method = Method {
                    name: text(node.child_by_field_name("name")?, src)?,
                    params: params(list, src),
                    varargs: children(list)
                        .iter()
                        .any(|p| p.kind() == "spread_parameter"),
                    vis: match () {
                        () if has("public") => Vis::Public,
                        () if has("protected") => Vis::Protected,
                        () if has("private") => Vis::Private,
                        () => Vis::Package,
                    },
                    is_static: has("static"),
                    is_final: has("final"),
                };
                self.types.get_mut(within?)?.methods.push(method);
            }
            "object_creation_expression" => {
                let parts = children(node);
                // Not `outer.new K()`, which names a member of `outer`'s type.
                let is_plain = parts.first().is_some_and(|c| c.kind() == "new")
                    && !parts.iter().any(|c| c.kind() == "class_body");
                let name = node
                    .child_by_field_name("type")
                    .and_then(|n| simple_type(n, src));
                if let (true, Some(name), Some(within)) = (is_plain, name, within) {
                    self.news.push(New {
                        name,
                        at: node.start_byte(),
                        within,
                    });
                }
            }
            "method_invocation" | "method_reference" => {
                if let Some(within) = within {
                    self.calls.extend(call(node, src, within));
                }
            }
            "variable_declarator"
            | "formal_parameter"
            | "catch_formal_parameter"
            | "enhanced_for_statement"
            | "resource"
            | "instanceof_expression"
            | "enum_constant" => self.add_var(node.child_by_field_name("name"), src),
            // `K -> ..`
            "lambda_expression" => self.add_var(node.child_by_field_name("parameters"), src),
            "inferred_parameters" | "type_pattern" | "record_pattern_component" => {
                for child in children(node) {
                    self.add_var(Some(child), src);
                }
            }
            _ => {}
        }
        Some(())
    }

    /// Add the variable `name`, if it is one name.
    fn add_var(&mut self, name: Option<Node>, src: &'a str) {
        let name = name.filter(|n| n.kind() == "identifier");
        self.vars.extend(name.and_then(|n| text(n, src)));
    }

    /// The only type at `path`.
    fn only(&self, path: &str) -> Option<&Type<'a>> {
        let mut found = self
            .types
            .iter()
            .filter(|ty| !ty.name.is_empty() && ty.path == path);
        found.next().filter(|_| found.next().is_none())
    }

    /// The only type at `path`, if it is a class.
    fn class(&self, path: &str) -> Option<&Type<'a>> {
        self.only(path).filter(|ty| ty.is_class)
    }

    /// The path of the innermost type with a name that type `t` is in.
    fn label(&self, mut t: usize) -> Option<&str> {
        loop {
            let ty = self.types.get(t)?;
            if !ty.name.is_empty() {
                return Some(&ty.path);
            }
            t = ty.outer?;
        }
    }
}

/// The call or method reference `node`, if it is made on a single name and, for
/// a reference, must have the type of a variable or a cast. As an argument it
/// may select another overload of the method called and still compile.
fn call<'a>(node: Node, src: &'a str, within: usize) -> Option<Call<'a>> {
    let parts = children(node);
    let (class, method, args) = if node.kind() == "method_invocation" {
        let object = node.child_by_field_name("object")?;
        // Not `K.super.run()`.
        if object.kind() != "identifier" || parts.iter().any(|c| c.kind() == "super") {
            return None;
        }
        let args = children(node.child_by_field_name("arguments")?);
        let args = args.iter().filter(|a| a.is_named()).count();
        (object, node.child_by_field_name("name")?, Some(args))
    } else {
        let (class, method) = (*parts.first()?, *parts.last()?);
        let typed = matches!(
            node.parent()?.kind(),
            "variable_declarator" | "assignment_expression" | "cast_expression"
        );
        if !typed
            || !matches!(class.kind(), "identifier" | "type_identifier")
            || method.kind() != "identifier"
        {
            return None;
        }
        (class, method, None)
    };
    Some(Call {
        class: text(class, src)?,
        method: text(method, src)?,
        args,
        at: node.start_byte(),
        within,
    })
}

/// The `try` resource or for-each `node`, if the type of its value is written:
/// that of the resource itself, a `new K(..)` without a body, or a local or
/// parameter.
fn over<'a>(node: Node, src: &'a str, within: usize) -> Option<Over<'a>> {
    let is_try = node.kind() == "resource";
    let value = match node.child_by_field_name("value") {
        Some(value) => value,
        // `try (k)`
        None => children(node).into_iter().find(|c| c.is_named())?,
    };
    let mut value = value;
    while value.kind() == "parenthesized_expression" {
        value = children(value).into_iter().find(|c| c.is_named())?;
    }
    let made = (value.kind() == "object_creation_expression").then_some(value);
    let made = made.and_then(|n| {
        let parts = children(n);
        let is_plain = parts.first().is_some_and(|c| c.kind() == "new")
            && !parts.iter().any(|c| c.kind() == "class_body");
        is_plain.then(|| n.child_by_field_name("type")).flatten()
    });
    let declared = node.child_by_field_name("type").filter(|_| is_try);
    // The type a resource is declared with, unless that only says it is closed.
    let own = match declared {
        Some(ty) => {
            let written = text(ty, src)?;
            (written != "var" && !CLOSEABLE.contains(&last(written))).then_some(ty)
        }
        None => None,
    };
    let ty = match own {
        Some(ty) if node.child_by_field_name("dimensions").is_none() => ty,
        Some(_) => return None,
        None => match made {
            Some(ty) => ty,
            None if value.kind() == "identifier" => local_type(value, text(value, src)?, src)?,
            None => return None,
        },
    };
    let class = simple_type(ty, src)?;
    Some(Over {
        form: if is_try { Form::Try } else { Form::ForEach },
        class,
        class_at: ty.start_byte(),
        is_new: made.and_then(|n| simple_type(n, src)) == Some(class),
        at: node.start_byte(),
        within,
    })
}

/// The type written for the local variable or parameter `name` that is in scope
/// at `node`, looked for up to the method or class body around it.
fn local_type<'t>(node: Node<'t>, name: &str, src: &str) -> Option<Node<'t>> {
    let is_name = |n: Option<Node>| n.and_then(|n| text(n, src)) == Some(name);
    // `Some` if `decl` declares `name`, with its type if that says it all.
    let declares = |decl: Node<'t>| -> Option<Option<Node<'t>>> {
        let named: Vec<Node> = match decl.kind() {
            "local_variable_declaration" => children(decl)
                .into_iter()
                .filter(|c| c.kind() == "variable_declarator")
                .collect(),
            "formal_parameter" | "resource" | "enhanced_for_statement" => vec![decl],
            _ => return None,
        };
        let found = named
            .into_iter()
            .find(|n| is_name(n.child_by_field_name("name")))?;
        let plain = found.child_by_field_name("dimensions").is_none();
        Some(decl.child_by_field_name("type").filter(|_| plain))
    };
    let mut at = node;
    loop {
        let parent = at.parent()?;
        match parent.kind() {
            "block"
            | "constructor_body"
            | "switch_block_statement_group"
            | "resource_specification" => {
                let mut before = at.prev_named_sibling();
                while let Some(sibling) = before {
                    if let Some(found) = declares(sibling) {
                        return found;
                    }
                    before = sibling.prev_named_sibling();
                }
            }
            "for_statement" | "try_with_resources_statement" => {
                let decls = children(parent).into_iter().flat_map(|c| match c.kind() {
                    "resource_specification" => children(c),
                    _ => vec![c],
                });
                // Not the resources after `at`, which is then one of them.
                if at.kind() != "resource_specification" {
                    if let Some(found) = decls.into_iter().find_map(declares) {
                        return found;
                    }
                }
            }
            "enhanced_for_statement" if parent.child_by_field_name("body") == Some(at) => {
                if let Some(found) = declares(parent) {
                    return found;
                }
            }
            // Its type is no single one.
            "catch_clause" => {
                let param = children(parent)
                    .into_iter()
                    .find(|c| c.kind() == "catch_formal_parameter");
                if is_name(param.and_then(|p| p.child_by_field_name("name"))) {
                    return None;
                }
            }
            "lambda_expression" => {
                let params = parent.child_by_field_name("parameters")?;
                match params.kind() {
                    "formal_parameters" => {
                        if let Some(found) = children(params).into_iter().find_map(declares) {
                            return found;
                        }
                    }
                    "identifier" if is_name(Some(params)) => return None,
                    _ if children(params).into_iter().any(|p| is_name(Some(p))) => return None,
                    _ => {}
                }
            }
            "method_declaration" | "constructor_declaration" => {
                let params = parent.child_by_field_name("parameters")?;
                return children(params).into_iter().find_map(declares)?;
            }
            // A field may hide a local from further out.
            "class_body" | "enum_body_declarations" | "interface_body" | "program" => return None,
            _ => {}
        }
        at = parent;
    }
}

fn is_type(node: Node) -> bool {
    match node.kind() {
        "class_declaration"
        | "record_declaration"
        | "enum_declaration"
        | "interface_declaration"
        | "annotation_type_declaration" => true,
        "class_body" => node
            .parent()
            .is_some_and(|p| matches!(p.kind(), "object_creation_expression" | "enum_constant")),
        _ => false,
    }
}

/// The type `node` declares, or whose body it is when that has no name.
fn declared<'a>(
    node: Node,
    src: &'a str,
    types: &[Type<'a>],
    outer: Option<usize>,
) -> Option<Type<'a>> {
    let parent = node.parent()?;
    let name = match node.kind() {
        "class_body" => "",
        _ => text(node.child_by_field_name("name")?, src)?,
    };
    let path = match outer {
        Some(t) => format!("{}.{name}", types.get(t)?.path),
        None => name.to_string(),
    };
    let mut superclass = None;
    let mut superclass_at = node.start_byte();
    let mut interfaces = Vec::new();
    let mut implements = Vec::new();
    let mut supers = Vec::new();
    // The supertype of an enum constant's body is the enum around it.
    if parent.kind() == "object_creation_expression" {
        let plain = children(parent).first().is_some_and(|c| c.kind() == "new");
        let ty = parent.child_by_field_name("type").filter(|_| plain);
        superclass = ty.and_then(|n| simple_type(n, src));
        supers.push(superclass);
    } else if node.kind() != "class_body" {
        for child in children(node) {
            let lists = match child.kind() {
                "superclass" => vec![child],
                "super_interfaces" | "extends_interfaces" => children(child)
                    .into_iter()
                    .filter(|c| c.kind() == "type_list")
                    .collect(),
                _ => continue,
            };
            for ty in lists.into_iter().flat_map(children) {
                if ty.is_named() {
                    let at = ty.start_byte();
                    if child.kind() == "super_interfaces" {
                        let name = match ty.kind() {
                            "generic_type" => children(ty).into_iter().next(),
                            _ => Some(ty),
                        };
                        implements.extend(name.and_then(|n| text(n, src)));
                    }
                    let ty = simple_type(ty, src);
                    match child.kind() {
                        "superclass" => (superclass, superclass_at) = (ty, at),
                        "super_interfaces" => interfaces.extend(ty.map(|ty| (ty, at))),
                        _ => {}
                    }
                    supers.push(ty);
                }
            }
        }
    }
    let modifiers = modifiers(node);
    let has = |kind: &str| modifiers.iter().any(|m| m.kind() == kind);
    Some(Type {
        name,
        path,
        is_class: node.kind() == "class_declaration",
        is_interface: node.kind() == "interface_declaration",
        is_final: has("final"),
        is_abstract: has("abstract"),
        is_public: has("public"),
        is_utility: modifiers
            .iter()
            .filter(|m| matches!(m.kind(), "annotation" | "marker_annotation"))
            .filter_map(|m| text(m.child_by_field_name("name")?, src))
            .any(|name| name.rsplit('.').next().map(str::trim) == Some("UtilityClass")),
        top_level: parent.kind() == "program",
        outer,
        range: node.byte_range(),
        scope: match parent.kind() {
            "program" | "class_body" | "interface_body" | "annotation_type_body" => {
                parent.byte_range()
            }
            "enum_body_declarations" => parent.parent()?.byte_range(),
            // A local type, from its declaration on.
            _ => node.start_byte()..parent.end_byte(),
        },
        superclass,
        superclass_at,
        interfaces,
        implements,
        supers,
        methods: Vec::new(),
    })
}

/// The modifiers and annotations of a declaration.
fn modifiers(node: Node) -> Vec<Node> {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .flat_map(children)
        .collect()
}

/// The simple name of a type written `K` or `K<..>`.
fn simple_type<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    (node.kind() == "type_identifier")
        .then(|| text(node, src))
        .flatten()
}

/// The types in a parameter list; `None` if one has a form not read.
fn params<'a>(list: Node, src: &'a str) -> Option<Vec<Param<'a>>> {
    let mut out = Vec::new();
    for p in children(list) {
        let (ty, end) = match p.kind() {
            "formal_parameter" => {
                let end = match p.child_by_field_name("dimensions") {
                    Some(d) => text(d, src)?,
                    None => "",
                };
                (p.child_by_field_name("type")?, end)
            }
            "spread_parameter" => {
                let ty = children(p).into_iter().find(|c| c.kind() != "modifiers")?;
                (ty, "[]")
            }
            "receiver_parameter" => continue,
            _ if p.is_named() => return None,
            _ => continue,
        };
        let mut names = Vec::new();
        type_names(ty, src, &mut names)?;
        let written = text(ty, src)?.chars().chain(end.chars());
        out.push(Param {
            text: written.filter(|c| !c.is_whitespace()).collect(),
            names,
        });
    }
    Some(out)
}

/// Add every type name in the type `node`. `None` for a dotted name, an
/// annotation or a comment, which the text would not compare well.
///
/// Iterative, like [`walk`]: a deeply nested type must not overflow the stack.
fn type_names<'a>(node: Node, src: &'a str, out: &mut Vec<&'a str>) -> Option<()> {
    // The cursor can't leave `node`.
    let mut cursor = node.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "type_identifier" => out.push(text(node, src)?),
            "scoped_type_identifier" | "annotation" | "marker_annotation" => return None,
            _ if node.is_extra() => return None,
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Some(());
            }
        }
    }
}

// ----------------------------------------------------------------- Syntax

// These have twins in `visibility_java.rs` and `override_java.rs`, which are
// private there.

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

/// The name in a `package` or `import` declaration.
fn path(node: Node) -> Option<Node> {
    children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
}

// -------------------------------------------------------------- All files

/// Where the uses that a change forbids start, by file, form and type path.
type Uses = BTreeMap<(usize, Form, String), Vec<usize>>;

/// A type: its file, its index there.
type At = (usize, usize);

/// One version of all Java files of the merge.
struct Version<'a, 'o> {
    files: Vec<Rc<JavaFile<'a>>>,
    /// Every type with a name.
    by_name: HashMap<&'a str, Vec<At>>,
    /// The texts that can't be read.
    opaque: &'o [&'o str],
}

impl<'a, 'o> Version<'a, 'o> {
    /// `None` if a file can't be read. A file that is the same in `merged`,
    /// the merged version, is not read again.
    fn new(
        files: &[&FileAnalysis<'a>],
        v: usize,
        opaque: &'o [&'o str],
        merged: Option<&Self>,
    ) -> Option<Self> {
        let mut out = Version {
            files: Vec::with_capacity(files.len()),
            by_name: HashMap::new(),
            opaque,
        };
        for (i, f) in files.iter().enumerate() {
            let same = merged.filter(|_| f.src.get(v) == f.src.get(MERGED));
            let file = match same.and_then(|m| m.files.get(i)) {
                Some(file) => Rc::clone(file),
                None => Rc::new(JavaFile::read(f, v)?),
            };
            for (t, ty) in file.types.iter().enumerate() {
                if !ty.name.is_empty() {
                    out.by_name.entry(ty.name).or_default().push((i, t));
                }
            }
            out.files.push(file);
        }
        Some(out)
    }

    fn get(&self, (file, t): At) -> Option<&Type<'a>> {
        self.files.get(file)?.types.get(t)
    }

    /// Whether a text that can't be read may declare the type `name`.
    fn may_hide(&self, name: &str) -> bool {
        !self.opaque.is_empty()
            && ["class", "interface", "enum", "record"].iter().any(|word| {
                let text = format!("{word} {name}");
                self.opaque.iter().any(|o| o.contains(&text))
            })
    }

    /// The type of the merge that `name` means at `at` in `file`, if that is
    /// certain once no type around `at` inherits another one.
    fn lookup(&self, file: usize, name: &str, at: usize) -> Option<At> {
        let &[(to, t)] = self.by_name.get(name)?.as_slice() else {
            return None;
        };
        let (here, there) = (self.files.get(file)?, self.files.get(to)?);
        let ty = there.types.get(t)?;
        if here.type_params.contains(name) || self.may_hide(name) {
            return None;
        }
        if to == file {
            return ty.scope.contains(&at).then_some((to, t));
        }
        let (from, package) = (here.package?, there.package?);
        if !ty.top_level || !sees(here.root?, there.root?) {
            return None;
        }
        let mut imports = here.imports.iter().filter(|i| i.0 == name).peekable();
        let found = if imports.peek().is_some() {
            let full = format!("{package}.{name}");
            imports.all(|i| i.1 == full)
        } else {
            from == package
        };
        found.then_some((to, t))
    }

    /// Whether the merge shows every supertype of the type `t` and of those
    /// around it, and in turn of each of these.
    ///
    /// Any member type they have is then in `by_name`, where
    /// [`lookup`](Self::lookup) needs a name to be the only one.
    fn shows_supers(&self, t: At) -> Option<()> {
        let mut todo = vec![t];
        let mut seen = HashSet::from([t]);
        while let Some((file, t)) = todo.pop() {
            let ty = self.get((file, t))?;
            let mut next: Vec<At> = ty.outer.map(|o| (file, o)).into_iter().collect();
            for sup in &ty.supers {
                next.push(self.lookup(file, (*sup)?, ty.range.start)?);
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        Some(())
    }

    /// The superclass of `t`, if that is certain.
    fn superclass(&self, t: At) -> Option<At> {
        self.supertype(t, self.get(t)?.superclass?)
    }

    /// The type that `name` means after the `extends` or `implements` of `t`, if
    /// that is certain. What `t` itself inherits is not in scope there.
    fn supertype(&self, t: At, name: &str) -> Option<At> {
        let ty = self.get(t)?;
        let found = self.lookup(t.0, name, ty.range.start)?;
        if let Some(outer) = ty.outer {
            self.shows_supers((t.0, outer))?;
        }
        Some(found)
    }

    /// The uses that the change of `t` forbids. Unless `surely`, also calls,
    /// and uses of a type that became an interface or a class, that may mean
    /// another type or be allowed.
    fn uses(&self, t: &Target, surely: bool) -> Uses {
        let mut out = Uses::new();
        let mut add = |file: usize, form: Form, within: usize, at: usize| {
            let label = self.files.get(file).and_then(|f| f.label(within));
            if let Some(label) = label {
                let key = (file, form, label.to_string());
                out.entry(key).or_default().push(at);
            }
        };
        if let (Change::Instance(dropped), Some(method)) = (&t.change, &t.method) {
            let class = self.class(t).filter(|_| !self.has_var(t.name));
            for (file, here) in self.files.iter().enumerate() {
                for call in &here.calls {
                    if call.class != t.name || call.method != method.name || !dropped.breaks(call) {
                        continue;
                    }
                    let is_sure = || self.calls(file, call, class?, method);
                    if !surely || is_sure().is_some() {
                        let form = match call.args {
                            Some(_) => Form::Call,
                            None => Form::Reference,
                        };
                        add(file, form, call.within, call.at);
                    }
                }
            }
            return out;
        }
        if let Change::Dropped(dropped) = t.change {
            let class = self.class(t);
            let needed = match ITERABLE.contains(&dropped) {
                true => Form::ForEach,
                false => Form::Try,
            };
            for (file, here) in self.files.iter().enumerate() {
                for over in &here.overs {
                    if over.class != t.name || over.form != needed {
                        continue;
                    }
                    let is_sure = || {
                        let k = class?;
                        self.shows_supers((file, over.within))?;
                        let found = self.lookup(file, t.name, over.class_at)?;
                        let is_abstract = self.get(k)?.is_abstract;
                        (found == k && self.can_see(file, k) && !(over.is_new && is_abstract))
                            .then_some(())
                    };
                    if !surely || is_sure().is_some() {
                        add(file, over.form, over.within, over.at);
                    }
                }
            }
            return out;
        }
        if let Change::Interface { .. } | Change::Class = t.change {
            let class = self.class(t);
            let is_sure = |file: usize, found: Option<At>| {
                found.is_some() && found == class && class.is_some_and(|k| self.can_see(file, k))
            };
            for (file, here) in self.files.iter().enumerate() {
                for (i, ty) in here.types.iter().enumerate() {
                    let named = || self.supertype((file, i), t.name);
                    match t.change {
                        // Not `new K() { .. }`, which is no `class`.
                        Change::Interface { extends: true, .. }
                            if ty.is_class
                                && ty.superclass == Some(t.name)
                                && (!surely || is_sure(file, named())) =>
                        {
                            add(file, Form::Subclass, i, ty.superclass_at);
                        }
                        Change::Class => {
                            for (_, at) in ty.interfaces.iter().filter(|(name, _)| *name == t.name)
                            {
                                if !surely || is_sure(file, named()) {
                                    add(file, Form::Implements, i, *at);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if !matches!(t.change, Change::Interface { new: true, .. }) {
                    continue;
                }
                for new in here.news.iter().filter(|new| new.name == t.name) {
                    let named = || {
                        self.shows_supers((file, new.within))?;
                        self.lookup(file, t.name, new.at)
                    };
                    if !surely || is_sure(file, named()) {
                        add(file, Form::New, new.within, new.at);
                    }
                }
            }
            return out;
        }
        let Some(class) = self.class(t) else {
            return out;
        };
        for (file, here) in self.files.iter().enumerate() {
            if matches!(t.change, Change::Abstract) {
                for new in here.news.iter().filter(|new| new.name == t.name) {
                    if self.lookup(file, t.name, new.at) == Some(class)
                        && self.shows_supers((file, new.within)).is_some()
                    {
                        add(file, Form::New, new.within, new.at);
                    }
                }
                continue;
            }
            for (i, ty) in here.types.iter().enumerate() {
                if let Some(target) = &t.method {
                    let params = || target.params.iter().map(String::as_str);
                    let overrides = ty
                        .method(target.name, params())
                        .is_some_and(|m| self.overrides((file, i), m, class, target).is_some());
                    if overrides {
                        add(file, Form::Override, i, ty.range.start);
                    }
                } else if ty.superclass == Some(t.name) && self.superclass((file, i)) == Some(class)
                {
                    let form = match ty.name {
                        "" => Form::Anonymous,
                        _ => Form::Subclass,
                    };
                    add(file, form, i, ty.range.start);
                }
            }
        }
        out
    }

    /// Whether the name `written` in `file` surely means the JDK type `name`.
    fn is_jdk(&self, file: usize, written: &str, name: &str) -> bool {
        let package = jdk_package(name);
        let full = format!("{package}.{name}");
        if written != name {
            return written == full;
        }
        let Some(here) = self.files.get(file) else {
            return false;
        };
        if here.type_params.contains(name) || self.by_name.contains_key(name) || self.may_hide(name)
        {
            return false;
        }
        let mut imports = here.imports.iter().filter(|i| i.0 == name).peekable();
        match imports.peek() {
            Some(_) => imports.all(|i| i.1 == full),
            None => package == "java.lang" || here.wildcards.contains(package),
        }
    }

    /// `Some` if the class of `t` surely `implements` the JDK's `name`.
    fn declares_jdk(&self, t: &Target, name: &str) -> Option<()> {
        let class = self.class(t)?;
        let ty = self.get(class)?;
        if let Some(outer) = ty.outer {
            self.shows_supers((class.0, outer))?;
        }
        ty.implements
            .iter()
            .any(|written| self.is_jdk(class.0, written, name))
            .then_some(())
    }

    /// `Some` if the class of `t` surely gets neither `dropped` nor another
    /// interface that does for the same statement, from any supertype.
    fn never_gets(&self, t: &Target, dropped: &str) -> Option<()> {
        let other = match ITERABLE.contains(&dropped) {
            true => CLOSEABLE,
            false => ITERABLE,
        };
        let class = self.class(t)?;
        let mut todo = vec![class];
        let mut seen = HashSet::from([class]);
        while let Some(at) = todo.pop() {
            for sup in &self.get(at)?.supers {
                let name = (*sup)?;
                if self.by_name.contains_key(name) {
                    let next = self.supertype(at, name)?;
                    if seen.insert(next) {
                        todo.push(next);
                    }
                    continue;
                }
                let harmless = NEITHER.contains(&name) || other.contains(&name);
                if !harmless || !self.is_jdk(at.0, name, name) {
                    return None;
                }
            }
        }
        Some(())
    }

    /// Whether code in `file` may use the type `t`, which is not nested in one
    /// of another file.
    fn can_see(&self, file: usize, t: At) -> bool {
        let package = |file: usize| self.files.get(file).and_then(|f| f.package);
        file == t.0
            || (package(file).is_some() && package(file) == package(t.0))
            || self.get(t).is_some_and(|ty| ty.is_public)
    }

    /// Whether any file has a variable `name`, which hides a type of that name.
    fn has_var(&self, name: &str) -> bool {
        self.files.iter().any(|f| f.vars.contains(name))
    }

    /// `Some` if `call` in `file`, written with the names of `class` and
    /// `method`, surely is one of that method from outside the class, once no
    /// variable has the name of `class`.
    fn calls(&self, file: usize, call: &Call, class: At, method: &TargetMethod) -> Option<()> {
        let (here, there) = (self.files.get(file)?, self.files.get(class.0)?);
        // A static import may bring a variable, even one named like a type of
        // this file.
        let imported = file == class.0 && here.imports.iter().any(|i| i.0 == call.class);
        if here.static_glob || imported || self.lookup(file, call.class, call.at)? != class {
            return None;
        }
        let same_package = here.package.is_some() && here.package == there.package;
        let is_public = method.vis == Vis::Public && self.get(class)?.is_public;
        if file != class.0 && !same_package && !is_public {
            return None;
        }
        let mut around = Some(call.within);
        while let Some(t) = around {
            if (file, t) == class {
                return None;
            }
            around = self.get((file, t))?.outer;
        }
        self.shows_supers((file, call.within))
    }

    /// The class of `t` in this version, unless it inherits from itself.
    fn class(&self, t: &Target) -> Option<At> {
        let &[class] = self.by_name.get(t.name)?.as_slice() else {
            return None;
        };
        if class.0 != t.file || self.get(class)?.path != t.path {
            return None;
        }
        let mut seen = HashSet::from([class]);
        let mut at = class;
        while let Some(up) = self.superclass(at) {
            if !seen.insert(up) {
                return None;
            }
            at = up;
        }
        Some(class)
    }

    /// `Some` if `method` of the type `t`, which has the name and the written
    /// parameters of `target`, surely overrides that method of `class`.
    fn overrides(&self, t: At, method: &Method, class: At, target: &TargetMethod) -> Option<()> {
        // One that fewer can see does not compile without the `final` either.
        if method.is_static || method.vis < target.vis {
            return None;
        }
        let package = |file: usize| self.files.get(file)?.package;
        let mut seen = HashSet::from([t]);
        let mut at = t;
        while at != class || seen.len() == 1 {
            let same_package =
                at.0 == class.0 || package(at.0).is_some_and(|here| Some(here) == package(class.0));
            if target.in_package && !same_package {
                return None;
            }
            at = self.superclass(at)?;
            if !seen.insert(at) {
                return None;
            }
        }
        let params = method.params.as_ref()?;
        let mut names = params.iter().flat_map(|p| &p.names).peekable();
        if names.peek().is_some() {
            // Either class may inherit a member type of such a name.
            self.shows_supers(t)?;
            self.shows_supers(class)?;
        }
        names
            .all(|name| self.means_same(name, t.0, class.0) == Some(true))
            .then_some(())
    }

    /// Whether the type `name` surely is the same one in the files `a` and `b`,
    /// if no type there inherits another one.
    fn means_same(&self, name: &str, a: usize, b: usize) -> Option<bool> {
        let (here, there) = (self.files.get(a)?, self.files.get(b)?);
        let declared = self.by_name.get(name);
        let is_top = |t: &At| self.get(*t).is_some_and(|ty| ty.top_level);
        if here.type_params.contains(name)
            || there.type_params.contains(name)
            || declared.is_some_and(|types| !types.iter().all(is_top))
            || self.may_hide(name)
        {
            return Some(false);
        }
        if a == b {
            return Some(true);
        }
        let imports = |f: &JavaFile<'a>| -> BTreeSet<&'a str> {
            let named = f.imports.iter().filter(|i| i.0 == name);
            named.map(|i| i.1).collect()
        };
        let (from, to) = (imports(here), imports(there));
        if !from.is_empty() || !to.is_empty() {
            return Some(from.len() == 1 && from == to);
        }
        let same_scope = here.package.is_some()
            && here.package == there.package
            && here.wildcards == there.wildcards;
        Some(same_scope || (declared.is_none() && JAVA_LANG.contains(&name)))
    }
}

#[cfg(test)]
mod tests {
    use super::{may_change_kind, may_restrict};

    #[test]
    fn only_a_class_that_became_an_interface_or_back_opens_the_gate() {
        for (name, base, side, want) in [
            ("to interface", "class K {}", "interface K {}", true),
            ("to class", "interface K {}", "class K {}", true),
            (
                "modifiers",
                "public final class K {}",
                "public interface K {}",
                true,
            ),
            ("type parameter", "class K<T> {}", "interface K<T> {}", true),
            ("no space", "class K{}", "interface K{}", true),
            ("own line", "class\nK {}", "interface\nK {}", true),
            (
                "unchanged",
                "class K {} interface J {}",
                "class K {} interface J {}",
                false,
            ),
            (
                "body",
                "interface K { int A = 1; }",
                "interface K { int A = 2; }",
                false,
            ),
            ("annotation", "class K {}", "@interface K {}", false),
            (
                "new interface",
                "class K {}",
                "class K {} interface J {}",
                false,
            ),
            ("longer name", "class K {}", "interface K2 {}", false),
            ("no name", "class", "interface", false),
            ("enum", "interface K {}", "enum K {}", false),
        ] {
            assert_eq!(may_change_kind(base, side), want, "{name}");
        }
    }

    #[test]
    fn only_a_new_modifier_on_a_declaration_opens_the_gate() {
        let base = "public class K<T> extends L {\n    public void run(int a) {\n        go();\n        Foo x = new Foo();\n    }\n\n    int f = 1;\n    int g;\n    K(int a) {}\n    @A(1) public void g() {}\n    public\n    void h() {}\n    final void i() {}\n}\n";
        for (name, from, to, want) in [
            ("nothing", "go();", "go();", false),
            ("body", "go();", "stop();", false),
            ("final field", "int g;", "final int g;", false),
            (
                "final field with a value",
                "int f = 1",
                "final int f = 1",
                false,
            ),
            ("final local", "Foo x =", "final Foo x =", false),
            ("final parameter", "run(int a)", "run(final int a)", false),
            (
                "new final class",
                "    int g;",
                "    static final class N {}\n    int g;",
                false,
            ),
            (
                "new final method",
                "    int g;",
                "    final void n() {}\n    int g;",
                false,
            ),
            ("public removed", "public void run", "void run", false),
            ("final removed", "final void i", "void i", false),
            ("other word", "go();", "go(); // finally abstracted", false),
            (
                "final class",
                "public class K",
                "public final class K",
                true,
            ),
            (
                "abstract class",
                "public class K",
                "public abstract class K",
                true,
            ),
            (
                "final method",
                "public void run",
                "public final void run",
                true,
            ),
            (
                "and a parameter",
                "public void run(",
                "final void run(int b, ",
                true,
            ),
            (
                "and a supertype",
                "public class K<T> extends L",
                "final class K<T>",
                true,
            ),
            (
                "after an annotation",
                "@A(1) public",
                "@A(1) public final",
                true,
            ),
            (
                "on its own line",
                "    public\n",
                "    public final\n",
                true,
            ),
            ("on a new line", "    void h", "    final\n    void h", true),
        ] {
            let side = base.replacen(from, to, 1);
            assert_eq!(side == base, name == "nothing", "{name}");
            assert_eq!(may_restrict(base, &side), want, "{name}\n{side}");
        }
    }

    #[test]
    fn a_dropped_static_on_a_method_opens_the_gate() {
        let base = "class K {\n    public static int run(int a) {\n        return a;\n    }\n\n    static int f = g();\n    static int h;\n    static void gone() {}\n    @A(1) static void i() {}\n    static\n    void j() {}\n    void k() {}\n}\n";
        for (name, from, to, want) in [
            ("body", "return a;", "return 1;", false),
            ("field with a value", "static int f", "int f", false),
            ("field", "static int h", "int h", false),
            ("removed method", "    static void gone() {}\n", "", false),
            ("static added", "void k", "static void k", false),
            ("public removed", "public static", "static", false),
            ("method", "public static int run", "public int run", true),
            (
                "and a parameter",
                "static int run(",
                "int run(int b, ",
                true,
            ),
            ("after an annotation", "@A(1) static", "@A(1)", true),
            ("on its own line", "    static\n", "", true),
        ] {
            let side = base.replacen(from, to, 1);
            assert_ne!(side, base, "{name}");
            assert_eq!(may_restrict(base, &side), want, "{name}\n{side}");
        }
    }
}
