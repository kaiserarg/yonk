//! Check missing Go interface methods (`checks/impls_go.rs`) against a small
//! model of Go's method sets: one side adds methods to an interface, the other
//! adds types that are asserted to implement it.
//!
//! A case is a list of declarations per version. The model reads only that
//! list, and so does the merged text: the merge engine is not involved.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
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

/// Name and signature, sorted by name.
const METHODS: [(&str, &str); 6] = [
    ("Close", "() error"),
    ("Flush", "()"),
    ("Len", "() int"),
    ("Read", "(p []byte) (int, error)"),
    ("ReadAll", "() []byte"),
    ("Sync", "()"),
];
// One name starts with the other: only whole names may match.
const IFACES: [&str; 2] = ["I", "Ix"];
const TYPES: [&str; 2] = ["T", "Tx"];
/// The struct in base that new types may embed.
const EMBEDDED: &str = "E";

/// A set of methods: bit `i` is `METHODS[i]`.
type Set = u8;
const ALL: Set = (1 << METHODS.len()) - 1;

fn members(set: Set) -> impl Iterator<Item = usize> {
    (0..METHODS.len()).filter(move |i| set & (1 << i) != 0)
}

// ------------------------------------------------------------ Declarations

#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    /// `T{}`
    Value,
    /// `&T{}`
    Address,
    /// `(*T)(nil)`
    Nil,
}

#[derive(Clone, Copy, Debug)]
enum Decl {
    Interface {
        name: &'static str,
        methods: Set,
        embeds: Option<&'static str>,
    },
    Type {
        name: &'static str,
        /// What it is, when it embeds nothing.
        kind: usize,
        /// The embedded struct, and whether it is embedded as a pointer.
        embeds: Option<(&'static str, bool)>,
        grouped: bool,
    },
    Method {
        receiver: &'static str,
        pointer: bool,
        method: usize,
    },
    Assert {
        ty: &'static str,
        iface: &'static str,
        form: Form,
        grouped: bool,
    },
}

const KINDS: [&str; 5] = [
    "struct{}",
    "struct {\n\tsize, limit int\n}",
    "map[string]int",
    "[]int",
    "func(int) int",
];
/// A function type has no composite literal.
const FUNC: usize = 4;

impl Decl {
    fn render(self) -> String {
        match self {
            Decl::Interface {
                name,
                methods,
                embeds,
            } => {
                let mut s = format!("type {name} interface {{\n");
                if let Some(e) = embeds {
                    s += &format!("\t{e}\n");
                }
                for (m, signature) in members(methods).map(|i| METHODS[i]) {
                    s += &format!("\t{m}{signature}\n");
                }
                s + "}\n"
            }
            Decl::Type {
                name,
                kind,
                embeds,
                grouped,
            } => {
                let def = match embeds {
                    Some((e, true)) => format!("struct {{\n\t*{e}\n}}"),
                    Some((e, false)) => format!("struct {{\n\tn int\n\t{e}\n}}"),
                    None => KINDS[kind].to_string(),
                };
                match grouped {
                    true => format!("type (\n{name} {def}\n)\n"),
                    false => format!("type {name} {def}\n"),
                }
            }
            Decl::Method {
                receiver,
                pointer,
                method,
            } => {
                let (m, signature) = METHODS[method];
                let star = if pointer { "*" } else { "" };
                // Receivers with and without a name.
                let name = if method % 2 == 0 { "x " } else { "" };
                format!("func ({name}{star}{receiver}) {m}{signature} {{\n\tpanic(0)\n}}\n")
            }
            Decl::Assert {
                ty,
                iface,
                form,
                grouped,
            } => {
                let value = match form {
                    Form::Value => format!("{ty}{{}}"),
                    Form::Address => format!("&{ty}{{}}"),
                    Form::Nil => format!("(*{ty})(nil)"),
                };
                match grouped {
                    true => format!("var (\n\t_ {iface} = {value}\n)\n"),
                    false => format!("var _ {iface} = {value}\n"),
                }
            }
        }
    }
}

/// One package in one version: each declaration with its file (0 or 1).
type Decls = Vec<(usize, Decl)>;

// ------------------------------------------------------------------- Model

/// The methods declared on `ty` itself: with a value receiver, and with any.
fn declared(decls: &Decls, ty: &str) -> (Set, Set) {
    let mut sets = (0, 0);
    for (_, d) in decls {
        if let Decl::Method {
            receiver,
            pointer,
            method,
        } = *d
        {
            if receiver == ty {
                sets.0 |= Set::from(!pointer) << method;
                sets.1 |= 1 << method;
            }
        }
    }
    sets
}

/// The struct `ty` embeds.
fn embedded(decls: &Decls, ty: &str) -> Option<(&'static str, bool)> {
    decls.iter().find_map(|(_, d)| match *d {
        Decl::Type { name, embeds, .. } if name == ty => embeds,
        _ => None,
    })
}

/// The method set of `ty`, or of `*ty`.
fn method_set(decls: &Decls, ty: &str, pointer: bool) -> Set {
    let (by_value, any) = declared(decls, ty);
    let own = if pointer { any } else { by_value };
    let promoted = embedded(decls, ty).map_or(0, |(e, star)| method_set(decls, e, pointer || star));
    // The type's own method hides a promoted one, whatever its receiver.
    own | (promoted & !any)
}

/// The methods listed in `iface` itself, and the interface it embeds.
fn interface(decls: &Decls, iface: &str) -> (Set, Option<&'static str>) {
    decls
        .iter()
        .find_map(|(_, d)| match *d {
            Decl::Interface {
                name,
                methods,
                embeds,
            } if name == iface => Some((methods, embeds)),
            _ => None,
        })
        .expect("every version has every interface")
}

fn required(decls: &Decls, iface: &str) -> Set {
    let (own, embeds) = interface(decls, iface);
    own | embeds.map_or(0, |e| required(decls, e))
}

fn has_type(decls: &Decls, ty: &str) -> bool {
    decls
        .iter()
        .any(|(_, d)| matches!(d, Decl::Type { name, .. } if *name == ty))
}

/// What the model says of one assertion in the merged text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    /// It compiles.
    Valid,
    /// It lacks these methods, and must be reported.
    Broken(Set),
    /// It doesn't compile as shown, but the check's module doc leaves it out:
    /// base declares the type, so an unchanged file may have the method.
    InBase,
    /// Same, because the interface embeds another one.
    EmbeddedInterface,
    /// Same, because the type embeds a struct.
    EmbeddedStruct,
    /// Same, because the method exists, but with a pointer receiver, and the
    /// assertion is about the value.
    PointerReceiver,
}

fn judge(base: &Decls, merged: &Decls, ty: &str, iface: &str, form: Form) -> Verdict {
    let need = required(merged, iface);
    let lacks = need & !method_set(merged, ty, form != Form::Value);
    let undeclared = lacks & !declared(merged, ty).1;
    if lacks == 0 {
        Verdict::Valid
    } else if has_type(base, ty) {
        Verdict::InBase
    } else if interface(merged, iface).1.is_some() {
        Verdict::EmbeddedInterface
    } else if embedded(merged, ty).is_some() {
        Verdict::EmbeddedStruct
    } else if undeclared == 0 {
        Verdict::PointerReceiver
    } else {
        Verdict::Broken(undeclared)
    }
}

// --------------------------------------------------------------- Generator

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    /// The version of side 0 or 1.
    Side(usize),
    Merged,
}
use Version::*;

const VERSIONS: [Version; 4] = [Base, Side(0), Side(1), Merged];

impl Version {
    fn has_side(self, side: usize) -> bool {
        self == Merged || self == Side(side)
    }
}

#[derive(Clone, Debug)]
struct Iface {
    base: Set,
    /// What each side adds and removes.
    adds: [Set; 2],
    removes: [Set; 2],
    /// `Ix` only: it embeds `I`, in base or added by a side.
    embeds: Option<Version>,
    file: usize,
}

#[derive(Clone, Debug)]
struct Ty {
    kind: usize,
    /// Embeds `E`; as a pointer if true.
    embeds: Option<bool>,
    in_base: bool,
    /// In base, but the other side deletes it, and the merge resolution keeps
    /// it. Only then does the check have to look for the type in base.
    dropped: bool,
    /// The side that adds the type, or for a type in base, its assertions.
    side: usize,
    /// Which methods get a pointer receiver, where the assertions allow it.
    pointer: Set,
    /// Methods no interface asked for when the type was written.
    extra: Set,
    /// Interface, form, grouped, file.
    asserts: Vec<(usize, Form, bool, usize)>,
    /// Somebody added what the merged interfaces need: the merge resolution,
    /// or for a type in base, the other side.
    adapted: bool,
    grouped: bool,
    file: usize,
    methods_file: usize,
}

#[derive(Clone, Debug)]
struct Package {
    ifaces: [Iface; 2],
    /// The methods of `E`, and which of them have a pointer receiver.
    embedded: (Set, Set),
    types: Vec<Ty>,
    /// The declarations of a file are in reverse order.
    reversed: bool,
}

impl Package {
    fn interfaces(&self, v: Version) -> Decls {
        let mut out = Decls::new();
        for (i, iface) in self.ifaces.iter().enumerate() {
            let mut methods = iface.base;
            for s in (0..2).filter(|&s| v.has_side(s)) {
                methods &= !iface.removes[s];
            }
            for s in (0..2).filter(|&s| v.has_side(s)) {
                methods |= iface.adds[s];
            }
            let embeds = iface
                .embeds
                .is_some_and(|by| by == Base || by == v || v == Merged);
            let decl = Decl::Interface {
                name: IFACES[i],
                methods,
                embeds: embeds.then_some(IFACES[0]),
            };
            out.push((iface.file, decl));
        }
        out
    }

    fn embedded_struct(&self) -> Decls {
        let ty = Decl::Type {
            name: EMBEDDED,
            kind: 0,
            embeds: None,
            grouped: false,
        };
        let (set, pointer) = self.embedded;
        let mut out = vec![(0, ty)];
        out.extend(methods(EMBEDDED, set, pointer).map(|m| (0, m)));
        out
    }

    /// Type `i`, its methods and its assertions, in a version.
    fn ty(&self, i: usize, v: Version) -> Decls {
        let (name, t) = (TYPES[i], &self.types[i]);
        let dropped = t.dropped && v == Side(1 - t.side);
        if dropped || (!t.in_base && !v.has_side(t.side)) {
            return Decls::new();
        }
        let decl = Decl::Type {
            name,
            kind: t.kind,
            embeds: t.embeds.map(|star| (EMBEDDED, star)),
            grouped: t.grouped,
        };
        let mut out = vec![(t.file, decl)];

        // Its author wrote what the interfaces needed. Without an assertion,
        // the type happens to fit `I`.
        let fits: Vec<&str> = match t.asserts.as_slice() {
            [] => vec![IFACES[0]],
            asserts => asserts.iter().map(|a| IFACES[a.0]).collect(),
        };
        let needs = |v| {
            let decls = self.interfaces(v);
            fits.iter().fold(0, |set, i| set | required(&decls, i))
        };
        let by_value = t.asserts.iter().any(|a| a.1 == Form::Value);
        let need = needs(Side(t.side)) | if t.in_base { needs(Base) } else { 0 };
        let mut context = self.embedded_struct();
        context.push(out[0]);
        let own = t.extra | (need & !method_set(&context, name, !by_value));
        let pointer = if by_value { t.pointer & !need } else { t.pointer };
        let written = methods(name, own, pointer).map(|m| (t.methods_file, m));
        context.extend(written.clone());
        out.extend(written);

        let adapts = v == Merged || (t.in_base && v == Side(1 - t.side));
        if t.adapted && adapts {
            let lacks = needs(Merged) & !method_set(&context, name, !by_value) & !own;
            let pointer = if by_value { 0 } else { t.pointer };
            out.extend(methods(name, lacks, pointer).map(|m| (t.methods_file, m)));
        }
        if v.has_side(t.side) {
            for &(iface, form, grouped, file) in &t.asserts {
                let decl = Decl::Assert {
                    ty: name,
                    iface: IFACES[iface],
                    form,
                    grouped,
                };
                out.push((file, decl));
            }
        }
        out
    }

    fn decls(&self, v: Version) -> Decls {
        let mut out = self.interfaces(v);
        out.extend(self.embedded_struct());
        out.extend((0..self.types.len()).flat_map(|i| self.ty(i, v)));
        if self.reversed {
            out.reverse();
        }
        out
    }
}

fn methods(receiver: &'static str, set: Set, pointer: Set) -> impl Iterator<Item = Decl> + Clone {
    (0..METHODS.len())
        .filter(move |m| set & (1 << m) != 0)
        .map(move |method| Decl::Method {
            receiver,
            pointer: pointer & (1 << method) != 0,
            method,
        })
}

#[derive(Clone, Debug)]
struct Case {
    /// The second one, if any, declares the same names.
    packages: Vec<Package>,
    /// The second package is the external test package in the directory of the
    /// first, not a package of the same name in another directory.
    external: bool,
}

/// A file's path, and its base, two sides and merged text.
type File = (&'static str, [String; 4]);

/// (path, type, interface, missing methods, side that added them).
type Expected = (String, &'static str, &'static str, Set, MergeSide);

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

impl Case {
    fn place(&self, package: usize) -> ([&'static str; 2], &'static str) {
        match (package, self.external) {
            (0, _) => (["p/a.go", "p/b.go"], "p"),
            (_, true) => (["p/a_test.go", "p/b_test.go"], "p_test"),
            (_, false) => (["q/a.go", "q/b.go"], "p"),
        }
    }

    /// The files, with side 0 as ours. A version without declarations in a
    /// file doesn't have the file.
    fn files(&self) -> Vec<File> {
        let mut out = Vec::new();
        for (p, package) in self.packages.iter().enumerate() {
            let (paths, name) = self.place(p);
            let versions = VERSIONS.map(|v| package.decls(v));
            for (i, path) in paths.into_iter().enumerate() {
                let texts = versions.each_ref().map(|decls| {
                    let here = decls.iter().filter(|(file, _)| *file == i);
                    let body: String = here.map(|(_, d)| format!("\n{}", d.render())).collect();
                    match body.is_empty() {
                        true => body,
                        false => format!("package {name}\n{body}"),
                    }
                });
                if texts.iter().any(|t| !t.is_empty()) {
                    out.push((path, texts));
                }
            }
        }
        out
    }

    /// The verdict on every (package, type, interface) the merged text asserts,
    /// and the first file that does.
    fn verdicts(&self) -> BTreeMap<(usize, &'static str, &'static str), (Verdict, usize)> {
        let mut out = BTreeMap::new();
        for (p, package) in self.packages.iter().enumerate() {
            let [base, merged] = [Base, Merged].map(|v| package.decls(v));
            for &(file, d) in &merged {
                let Decl::Assert {
                    ty, iface, form, ..
                } = d
                else {
                    continue;
                };
                let verdict = judge(&base, &merged, ty, iface, form);
                let slot = out.entry((p, ty, iface)).or_insert((verdict, file));
                // Only the receiver rule depends on the form.
                slot.0 = slot.0.max(verdict);
                slot.1 = slot.1.min(file);
            }
        }
        out
    }

    /// The findings the check must have, sorted.
    fn expected(&self) -> Vec<Expected> {
        let mut out = Vec::new();
        for ((p, ty, iface), (verdict, file)) in self.verdicts() {
            if let Verdict::Broken(lacks) = verdict {
                let ours = has_type(&self.packages[p].decls(Side(0)), ty);
                let grower = SIDES[usize::from(ours)];
                let path = self.place(p).0[file].to_string();
                out.push((path, ty, iface, lacks, grower));
            }
        }
        out.sort_by_key(|e| (e.0.clone(), e.1, e.2));
        out
    }

    /// The reasons why a type that lacks, or would lack, a method the other
    /// side added to an interface is not reported.
    fn near_misses(&self) -> BTreeSet<Near> {
        let mut out = BTreeSet::new();
        let verdicts = self.verdicts();
        for (p, package) in self.packages.iter().enumerate() {
            let merged = package.decls(Merged);
            for (i, t) in package.types.iter().enumerate() {
                let ty = TYPES[i];
                let author = package.decls(Side(t.side));
                let (_, own) = declared(&author, ty);
                for iface in IFACES {
                    let old = required(&author, iface);
                    let gained = required(&merged, iface) & !old;
                    let have = method_set(&merged, ty, true);
                    let verdict = verdicts.get(&(p, ty, iface)).map(|(v, _)| *v);
                    match verdict {
                        // The same names in the other package did change.
                        Some(Verdict::Valid) if gained == 0 => {
                            let elsewhere = self.packages.iter().enumerate().any(|(q, other)| {
                                let old = required(&other.decls(Side(t.side)), iface);
                                let new = required(&other.decls(Merged), iface);
                                q != p && new & !old & !have != 0
                            });
                            if elsewhere {
                                out.insert(Near::OtherPackage);
                            }
                        }
                        Some(Verdict::Valid) if gained & !own == 0 => {
                            out.insert(Near::OwnMethod);
                        }
                        Some(Verdict::Valid) if t.adapted => {
                            out.insert(Near::Adapted);
                        }
                        Some(Verdict::Valid) => {
                            out.insert(Near::Promoted);
                        }
                        Some(Verdict::Broken(_)) => {}
                        Some(left_out) => {
                            out.insert(Near::LeftOut(left_out));
                        }
                        None if old & !have == 0 && gained & !have != 0 && !t.in_base => {
                            out.insert(Near::NoAssertion);
                        }
                        None => {}
                    }
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Near {
    /// The type fits the old interface, but nothing says it must.
    NoAssertion,
    /// Only the interface of that name in the other package grew.
    OtherPackage,
    /// The type happens to have the new method.
    OwnMethod,
    /// It was added to the merged text.
    Adapted,
    /// The embedded struct has it.
    Promoted,
    LeftOut(Verdict),
}

fn sets() -> impl Strategy<Value = Set> {
    0..=ALL
}

/// Sets of few methods.
fn small_sets() -> impl Strategy<Value = Set> {
    (sets(), sets()).prop_map(|(a, b)| a & b)
}

/// Mostly file 0.
fn file() -> impl Strategy<Value = usize> {
    prop_oneof![2 => Just(0usize), 1 => Just(1usize)]
}

fn ifaces() -> impl Strategy<Value = Iface> {
    let change = |weight| {
        prop_oneof![
            10 - weight => Just(0 as Set),
            weight => small_sets(),
        ]
    };
    (
        small_sets(),
        [change(5), change(5)],
        [change(1), change(1)],
        prop_oneof![
            7 => Just(None),
            2 => Just(Some(Base)),
            1 => (0..2usize).prop_map(|s| Some(Side(s))),
        ],
        file(),
    )
        .prop_map(|(base, adds, removes, embeds, file)| Iface {
            base,
            adds: adds.map(|a| a & !base),
            removes: removes.map(|r| r & base),
            embeds,
            file,
        })
}

fn types() -> impl Strategy<Value = Ty> {
    let form = prop::sample::select(vec![Form::Value, Form::Address, Form::Nil]);
    let assert = (0..IFACES.len(), form, any::<bool>(), file());
    (
        0..KINDS.len(),
        prop::option::weighted(0.25, any::<bool>()),
        (prop::bool::weighted(0.2), any::<bool>(), 0..2usize),
        (sets(), sets(), any::<bool>()),
        prop::collection::vec(assert, 0..4),
        prop::bool::weighted(0.15),
        any::<bool>(),
        (file(), file()),
    )
        .prop_map(
            |(
                kind,
                embeds,
                (in_base, dropped, side),
                (pointer, extra, has_extra),
                mut asserts,
                adapted,
                grouped,
                (file, methods_file),
            )| {
                if kind == FUNC && embeds.is_none() {
                    asserts.iter_mut().for_each(|a| a.1 = Form::Nil);
                }
                Ty {
                    kind,
                    embeds,
                    in_base,
                    dropped: in_base && dropped,
                    side,
                    pointer,
                    extra: if has_extra { extra } else { 0 },
                    asserts,
                    adapted,
                    grouped,
                    file,
                    methods_file,
                }
            },
        )
}

fn packages() -> impl Strategy<Value = Package> {
    (
        [ifaces(), ifaces()],
        (sets(), small_sets()),
        prop::collection::vec(types(), 1..=TYPES.len()),
        any::<bool>(),
    )
        .prop_map(|(mut ifaces, embedded, types, reversed)| {
            ifaces[0].embeds = None; // Only `Ix` embeds `I`.
            Package {
                ifaces,
                embedded,
                types,
                reversed,
            }
        })
}

fn cases() -> impl Strategy<Value = Case> {
    let count = prop_oneof![2 => Just(1usize), 1 => Just(2usize)];
    (
        count.prop_flat_map(|n| prop::collection::vec(packages(), n)),
        any::<bool>(),
    )
        .prop_map(|(packages, external)| Case { packages, external })
}

// --------------------------------------------------------------- The check

/// The findings when `order` picks base, ours, theirs and merged from each
/// file's four texts. No other check has a [`FindingKind::MissingField`] here:
/// no struct changes its fields.
fn missing_methods(files: &[File], order: [usize; 4]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, texts)| {
            let [base, ours, theirs, merged] = order.map(|v| texts[v].as_str());
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind == FindingKind::MissingField);
    found
}

const AS_IS: [usize; 4] = [0, 1, 2, 3];
const SWAPPED: [usize; 4] = [0, 2, 1, 3];

/// The words in backticks: the interface, the missing methods, the type.
fn quoted(message: &str) -> Vec<&str> {
    message.split('`').skip(1).step_by(2).collect()
}

/// The same finding with ours and theirs swapped.
fn swap_sides(mut f: Finding) -> Finding {
    f.side = f.side.map(|s| match s {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    });
    let words = f.message.split(' ').map(|word| {
        let name = word.trim_end_matches(',');
        let swapped = match name {
            "ours" => "theirs",
            "theirs" => "ours",
            _ => return word.to_string(),
        };
        word.replace(name, swapped)
    });
    f.message = words.collect::<Vec<_>>().join(" ");
    f
}

fn show(files: &[File]) -> String {
    let mut s = String::new();
    for (path, texts) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(texts) {
            s += &format!("--- {path} {label}\n{text}");
        }
    }
    s
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn missing_methods_are_reported_once_and_valid_types_never(c in cases()) {
        let files = c.files();
        let mut found = missing_methods(&files, AS_IS);
        found.sort_by_key(|f| {
            let iface = quoted(&f.message)[0].to_string();
            (f.path.clone(), f.symbol.clone(), iface)
        });
        let expected = c.expected();
        let ctx = format!("expected {expected:?}\nfound {found:#?}\n{}", show(&files));
        prop_assert_eq!(found.len(), expected.len(), "{}", ctx);
        for (f, (path, ty, iface, lacks, grower)) in found.iter().zip(&expected) {
            let mut names = vec![*iface];
            names.extend(members(*lacks).map(|m| METHODS[m].0));
            names.push(ty);
            prop_assert!(
                f.path.as_ref() == Some(path)
                    && f.symbol == *ty
                    && f.side == Some(*grower)
                    && quoted(&f.message) == names,
                "{ctx}"
            );
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let files = c.files();
        let mut found = missing_methods(&files, AS_IS);
        let mut swapped: Vec<Finding> = missing_methods(&files, SWAPPED)
            .into_iter()
            .map(swap_sides)
            .collect();
        found.sort();
        swapped.sort();
        prop_assert_eq!(found, swapped, "{}", show(&files));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        let files = c.files();
        // Text 3, the merged one, is a side that may itself be broken.
        for order in [[0, 1, 0, 1], [0, 0, 2, 2], [0, 3, 0, 3], [0, 0, 3, 3]] {
            let found = missing_methods(&files, order);
            prop_assert!(found.is_empty(), "{order:?}: {found:#?}\n{}", show(&files));
        }
    }

    /// The generator's own promise: what a side asserts holds in its version.
    #[test]
    fn both_sides_compile_before_the_merge(c in cases()) {
        for package in &c.packages {
            for side in 0..2 {
                let decls = package.decls(Side(side));
                for (_, d) in &decls {
                    if let Decl::Assert { ty, iface, form, .. } = *d {
                        let have = method_set(&decls, ty, form != Form::Value);
                        prop_assert_eq!(required(&decls, iface) & !have, 0, "{}", show(&c.files()));
                    }
                }
            }
        }
    }
}

#[test]
fn generator_reaches_every_kind_of_case() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    const CASES: usize = 1024;
    let strategy = cases();
    let (mut broken, mut near) = (0, 0);
    let mut reasons: BTreeMap<Near, usize> = BTreeMap::new();
    // Broken cases, and those with a dropped type: by kind of case. Then by form
    // of assertion.
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    let mut forms = [0; 3];
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let expected = c.expected();
        let why = c.near_misses();
        broken += usize::from(!expected.is_empty());
        near += usize::from(expected.is_empty() && !why.is_empty());
        for reason in why {
            *reasons.entry(reason).or_default() += 1;
        }
        let mut count = |kind, reached: bool| *kinds.entry(kind).or_default() += usize::from(reached);
        count("several findings", expected.len() > 1);
        count("two packages", !expected.is_empty() && c.packages.len() > 1);
        for (side, name) in SIDES.into_iter().zip(["ours", "theirs"]) {
            count(name, expected.iter().any(|e| e.4 == side));
        }
        count("several methods", expected.iter().any(|e| e.3.count_ones() > 1));
        for ((p, ty, iface), (verdict, _)) in c.verdicts() {
            let i = TYPES.iter().position(|t| *t == ty).unwrap();
            let t = &c.packages[p].types[i];
            count("dropped type", verdict == Verdict::InBase && t.dropped);
            if !matches!(verdict, Verdict::Broken(_)) {
                continue;
            }
            let interface = c.packages[p].ifaces.iter().zip(IFACES);
            let (interface, _) = interface.into_iter().find(|(_, n)| *n == iface).unwrap();
            count("type and interface apart", interface.file != t.file);
            count("type and methods apart", t.file != t.methods_file);
            let asserts = t.asserts.iter().filter(|a| IFACES[a.0] == iface);
            count("asserted twice", asserts.clone().count() > 1);
            for a in asserts {
                forms[a.1 as usize] += 1;
            }
        }
    }
    eprintln!("broken {broken}, near misses {near}, of {CASES}\n{reasons:?}\n{kinds:?}\n{forms:?}");
    assert!(broken * 10 >= CASES, "{broken} broken");
    assert!(near * 10 >= CASES, "{near} near misses");
    for reason in [
        Near::NoAssertion,
        Near::OtherPackage,
        Near::OwnMethod,
        Near::Adapted,
        Near::Promoted,
        Near::LeftOut(Verdict::InBase),
        Near::LeftOut(Verdict::EmbeddedInterface),
        Near::LeftOut(Verdict::EmbeddedStruct),
        Near::LeftOut(Verdict::PointerReceiver),
    ] {
        let n = reasons.get(&reason).copied().unwrap_or(0);
        assert!(n >= 5, "{reason:?}: {n}");
    }
    assert!(kinds.values().chain(&forms).all(|n| *n >= 10), "{kinds:?} {forms:?}");
}
