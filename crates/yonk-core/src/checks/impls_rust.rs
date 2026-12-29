//! Part of check 5, [`FindingKind::MissingField`]: one side adds a required
//! item to a Rust trait, the other adds an `impl` of that trait written for
//! the old items. Git merges this cleanly, but the result does not compile
//! (`E0046`, not all trait items implemented). The same goes for a trait method
//! whose number of parameters one side changes (`E0050`), or whose `self` it
//! removes (`E0185`) or adds (`E0186`), and an `impl` written for the old form;
//! and for a method whose `&self` one side turns into `&mut self` or
//! `self: Box<Self>`, or whose return type or a parameter's type it changes (all
//! `E0053`), and an `impl` with the old one. Last, one side adds a supertrait
//! (`trait T: Debug`) and the other an `impl T for S` for a new type `S` that
//! doesn't implement it (`E0277`). And the reverse of an added item: one side
//! removes the only `impl T for S`, the other adds code that needs it (`E0599`
//! or `E0277`); see [below](#a-removed-impl).
//!
//! # What counts
//!
//! A trait requires each function, type and constant it declares without a
//! default. In one version of the merge's files, an impl is *bad* when it
//! lacks an item its trait requires in that version. A bad impl of the merged
//! text is reported when all it lacks became required on one side only (added
//! there, or its default removed), and no impl of the trait is bad in base,
//! ours or theirs.
//!
//! A method an impl defines, required or not, is *misshapen* when the trait's
//! has another number of parameters, or only one of the two takes `self`. One
//! of the merged text is reported when one side alone gave the trait's method
//! its new shape, the impl's method has the old one, and base, ours and theirs
//! have neither a bad impl of the trait nor a misshapen method in one.
//!
//! A method of the trait's shape is *mistyped* when it takes `self` another way
//! (`self`, `&self`, `&mut self`, `self: Box<Self>`), or when its return type
//! or the type of a parameter is certain to be another one. Only the first such
//! difference counts, in that order. One of the merged text is reported when
//! one side alone made that change to the trait's method, the impl's method is
//! written as the trait's was in base, and base, ours and theirs have no impl
//! of the trait with any of these faults. Types are compared as written,
//! lifetimes aside, and only `()`, primitive types, `String`, `Vec`, `Option`,
//! `Result`, `Box` and references to these are known; any other type may be the
//! same as any type.
//!
//! A supertrait is *new* when only one side and the merged text have it in
//! `trait T: ..`. It counts when it is one that `#[derive]` can give, by a path
//! that surely leads to the one of `std`, or a trait that the merge's files
//! declare once. An `impl T for S` of the merged text is reported when the
//! other side has it too, `S` is a struct, enum or union without parameters
//! that the other side added to the same module of the same file, and nothing
//! in the merge's files may implement the supertrait for `S`. All that an impl
//! lacks is one finding.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a trait or impl with a macro call in its body, or with an attribute not
//!   known to leave its items alone (`#[cfg]`, or a macro that may add some);
//!   the same for an attribute on a module around it, except `#[cfg]`;
//! - a required item with such an attribute, or with a `where` clause on
//!   `Self` (the impl of an unsized type may omit it);
//! - the shape of a method, in the trait or the impl, with such an attribute on
//!   it or any attribute on a parameter, with a C-variadic `...`, or defined
//!   twice; in the trait, also one with a `where` clause on `Self`;
//! - the parameter types of a trait with parameters of its own, lifetimes
//!   included, and of a parameter without a name (`fn a(&u32)`, Rust 2015);
//! - a return or parameter type with a name that its file may bind to something
//!   else: an item or type parameter of that name, a `use` with that word, or
//!   for a name that is no primitive type any glob but `use super::*` in an
//!   inline module; the same for the `Box` of a `self: Box<Self>`;
//! - a trait name defined twice in the merge's files, or a path that does not
//!   lead to the trait through the file's own modules or one `use`. Re-exports
//!   and globs other than `use super::*` are not followed;
//! - negative impls, and every file of a merge that uses specialization.
//!
//! For supertraits, also:
//!
//! - auto traits, `Sized` and lifetimes;
//! - a trait, a supertrait, an `S` or an impl under a `#[cfg]`, its own or that
//!   of a module around it, the `mod x;` line of its file included;
//! - a trait that had a supertrait besides auto traits, `Sized`, `Debug`,
//!   `Default` and `Hash`, which may imply the new one, or that has a `where`
//!   clause on `Self`;
//! - an `S` with a derive or attribute that this module doesn't know, and one
//!   that a macro, a type alias, a `use .. as` or an attribute names: they may
//!   implement anything for it. So may an impl for `S` of a trait of unknown
//!   name, or one with an unknown attribute;
//! - a supertrait from the merge's files with any generic impl, or that a macro
//!   names, and any supertrait that a `use` gives another name;
//! - every impl of the trait, when the side that added the supertrait already
//!   has one for a type that lacks it, and an `S` that lacks an old supertrait.
//!
//! Still missed: a method with other generics; any other typed `self`
//! (`self: Rc<Self>`, `self: Arc<Self>`, `self: Pin<&mut Self>`, `self: &Self`)
//! against another form; the return type of an `async fn`; parameter types in a generic
//! trait or without a name; a return or parameter type not listed above or with
//! a name bound again; methods under attributes this module doesn't know
//! (`#[instrument]`); a `crate::` path in a file outside a `src` directory,
//! whose crate root is unknown; and impls in files outside the merge. Of
//! supertraits: an `S` that is older than the merge, generic, or declared in
//! another module than the impl; a generic impl; a bound in `where Self: ..` or
//! with arguments (`PartialEq<u32>`, `Into<u32>`); other traits of `std`
//! (`Display`) and those of other crates; and traits with other old supertraits.
//!
//! A supertrait that base already declares may have a blanket impl
//! (`impl<X> B for X`) in a file that neither side changed. This module doesn't
//! see that file, so an `impl T for S` that the blanket impl makes right is
//! reported wrongly.
//!
//! # A removed impl
//!
//! An `impl T for S` is *removed* when base and the other side have it as the
//! only one, and one side and the merged text surely have none. Every version
//! declares the trait `T` and the struct, enum or union `S` once, without
//! parameters. A use of the impl is
//!
//! - `s.go()`, when `T` declares `go` with a `self` and is in scope by its own
//!   name, and `s` is a parameter written as `s: S`, `s: &S` or `s: &mut S`;
//! - `w(S)`, or `w(S(..))` for a tuple struct, when `w` is a function of the
//!   merge's files and its parameter there is written as `impl T`;
//! - `Box::new(S)`, or `Box::new(S(..))`, as the last expression or in a
//!   `return` of a function that returns `Box<dyn T>`.
//!
//! A file is reported once for each impl when the other side added such a use
//! to it and the merged text has one. The side that removed the impl must have
//! none in any file, by the last names alone: otherwise it was broken before the
//! merge, or misread here. Left out:
//!
//! - an impl, `S` or `T` under a `#[cfg]` or an attribute that this module
//!   doesn't know, or in a file whose `mod x;` line has a `#[cfg]`;
//! - an `S` that may have the trait in another way: by any of what is said of
//!   supertraits above (a macro, an alias, a generic impl, an impl elsewhere);
//! - an `S` that may fall under an `impl<X: Marker> T for X` outside the merge:
//!   a side gave it a derive or a trait, or added a generic impl of any trait or
//!   a macro that may write one;
//! - a `go` that `S` itself or another trait of the merge has, or that a macro
//!   in one of them may add, one of the usual methods of `std`
//!   ([`STD_METHODS`]), and every method when `S` implements a trait from
//!   outside the merge that can't be derived (`Deref`, but also `Display`);
//! - a parameter `s` that the function may bind again, and a `w` that it names
//!   other than in a call, which may be a local;
//! - a `w` that is defined twice, or that has an unknown attribute or one on a
//!   parameter; an `S` in a file with a function or constant of that name; and a
//!   `Box` that the file may bind to something else;
//! - a use under an attribute this module doesn't know, `#[cfg(test)]` on the
//!   module around it included; `#[test]` is known.
//!
//! Still missed: parameters written as `<X: T>` or `&impl T`; a method call on a
//! local, a field or any longer expression; `S { .. }` literals and an enum's
//! variants; `let b: Box<dyn T>` and a `Box::new` in any other place; uses in the
//! arguments of a macro; a `T` that is imported through a glob or `as _`; and a
//! `w` in a file outside the merge.
//!
//! What sits in a file outside the merge can't be seen, so a use is reported
//! wrongly when such a file gives `S` its own `go`, another trait with a `go`
//! that takes `self` or an `impl Deref`, or has the `mod x;` line with a
//! `#[cfg]`.
//!
//! # Cost
//!
//! One walk of each version whose text has the word `trait`. Impls are only
//! looked for when a trait requires more, or has a method of another shape,
//! `self`, return type or parameter type, on one side, and in the merged text
//! first. The merged files of the trait and the impl are walked once more, for
//! names bound again, only when a return or parameter type or a
//! `self: Box<Self>` is about to be reported.
//!
//! Supertraits are compared in the first walk. Only when one is new on one side:
//! two more walks of the merged files for the impls and what may implement
//! something, and one of the trait's file for each bound. Only when an impl
//! surely lacks one: walks of the other versions.
//!
//! For removed impls, a count of the `impl .. for ..` in the texts of the files
//! that a side changed. Only when it has fewer of one, and the other side changed
//! a file that names the type: a walk of base and that side. Only when it surely
//! lost the impl: walks of every version for the impls and their uses.

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use tree_sitter::Node;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let Some(files) = files
        .iter()
        .filter(|f| f.lang.name() == "rust")
        .map(RustFile::new)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    // `None`: a file can't be parsed again, so it may hold anything.
    let _ = removed_impls(&files, opaque, out);
    let Some(traits) = changed_traits(&files, opaque) else {
        return; // A file can't be parsed again: it may define anything.
    };
    let has = |word: &str| files.iter().any(|f| f.src.iter().any(|s| s.contains(word)));
    // With specialization, an impl may inherit items from another one.
    if traits.is_empty() || ["default fn", "default impl", "specialization"].map(has) != [false; 3]
    {
        return;
    }
    let merge = Merge(Resolver::new(&files, &traits));

    let sides = [MergeSide::Ours, MergeSide::Theirs];
    let mut broken: Vec<Report> = Vec::new();
    let read = merge.bad_impls(MERGED, |file, name, node, fault| {
        let Some(t) = traits.get(name) else { return };
        let Some(header) = header(node, files[file].src[MERGED]) else {
            return;
        };
        let mut report = |part, side, message| {
            broken.push(Report {
                name,
                part,
                finding: Finding {
                    path: files[file].path.map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: name.to_string(),
                    side: Some(side),
                    message,
                },
            });
        };
        let missing = &fault.missing;
        if !missing.is_empty() {
            let by = |(_, added): &(_, &BTreeSet<Item>)| missing.is_subset(added);
            if let Some((side, _)) = sides.into_iter().zip(&t.added).find(by) {
                let message = message(name, side, missing, &header);
                report(Part::Missing, side, message);
            }
        }
        for m in &fault.misshapen {
            let by = |(_, old): &(_, &BTreeMap<&str, Shape>)| old.get(m.name) == Some(&m.found);
            if let Some((side, _)) = sides.into_iter().zip(&t.reshaped).find(by) {
                let message = shape_message(name, side, m, &header);
                report(Part::Shape, side, message);
            }
        }
        for m in &fault.mistyped {
            let by = |(_, new): &(_, &BTreeSet<_>)| new.contains(&(m.sig, m.name));
            let Some((side, _)) = sides.into_iter().zip(&t.resigned).find(by) else {
                continue;
            };
            let [Some(old), Some(new)] = [BASE, MERGED].map(|v| t.defs[v].method(m.name)) else {
                continue;
            };
            if !m.found.same(old, m.sig) {
                continue;
            }
            // Walks the files again, so only now.
            let clear = [(t.defs[MERGED].home.file, new), (file, &m.found)]
                .iter()
                .all(|(file, method)| match m.sig {
                    Sig::Receiver => {
                        method.receiver != Some(Receiver::Boxed)
                            || !rebound(&files[*file], &Ty::Named("Box", Vec::new()))
                    }
                    Sig::Returns | Sig::Param(_) => {
                        let ty = method.written(m.sig);
                        ty.is_some_and(|(_, ty)| !rebound(&files[*file], ty))
                    }
                });
            if let Some(message) = sig_message(name, side, m, new, &header).filter(|_| clear) {
                report(Part::Signature, side, message);
            }
        }
    });
    if read.is_none() {
        return;
    }
    let Some(lacking) = merge.supertraits(opaque) else {
        return;
    };
    broken.extend(lacking);
    for v in [BASE, OURS, THEIRS] {
        if broken.is_empty() {
            return;
        }
        // Broken before the merge. A misshapen method says nothing about the
        // items an impl lacks, nor a mistyped one about either.
        let read = merge.bad_impls(v, |_, name, _, fault| {
            let worst = if !fault.missing.is_empty() {
                Part::Missing
            } else if !fault.misshapen.is_empty() {
                Part::Shape
            } else {
                Part::Signature
            };
            broken.retain(|r| r.name != name || r.part < worst);
        });
        if read.is_none() {
            return;
        }
    }
    out.extend(broken.into_iter().map(|r| r.finding));
}

/// What a finding is about, the worst first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Missing,
    Shape,
    Signature,
    Supertrait,
}

/// A finding on the trait `name`, until an earlier version drops it.
struct Report<'a> {
    name: &'a str,
    part: Part,
    finding: Finding,
}

fn message(name: &str, side: MergeSide, missing: &BTreeSet<Item>, header: &str) -> String {
    let names: Vec<String> = missing.iter().map(|(_, n)| format!("`{n}`")).collect();
    let them = if names.len() == 1 { "it" } else { "them" };
    format!(
        "`{name}` requires {} since {}, but `{header}` from {} doesn't define {them}",
        names.join(", "),
        side.name(),
        side.other().name(),
    )
}

fn shape_message(name: &str, side: MergeSide, m: &Misshapen, header: &str) -> String {
    format!(
        "`{name}::{}` takes {} since {}, but `{header}` from {} defines it with {} (line {})",
        m.name,
        m.wanted,
        side.name(),
        side.other().name(),
        m.found,
        m.line,
    )
}

fn sig_message(
    name: &str,
    side: MergeSide,
    m: &Mistyped,
    wanted: &Method,
    header: &str,
) -> Option<String> {
    let (since, from) = (side.name(), side.other().name());
    let method = m.name;
    let what = match m.sig {
        Sig::Receiver => format!(
            "takes `{}` since {since}, but `{header}` from {from} defines it with `{}`",
            wanted.receiver?, m.found.receiver?,
        ),
        Sig::Returns => format!(
            "returns `{}` since {since}, but `{header}` from {from} returns `{}`",
            one_line(wanted.returns.as_ref()?.0),
            one_line(m.found.returns.as_ref()?.0),
        ),
        Sig::Param(i) => format!(
            "takes `{}` as parameter {} since {since}, but `{header}` from {from} takes `{}`",
            one_line(wanted.written(m.sig)?.0),
            i + 1,
            one_line(m.found.written(m.sig)?.0),
        ),
    };
    Some(format!("`{name}::{method}` {what} (line {})", m.line))
}

fn super_message(name: &str, side: MergeSide, missing: &[&str], header: &str) -> String {
    let names: Vec<String> = missing.iter().map(|n| format!("`{n}`")).collect();
    let (what, them) = match missing {
        [_] => ("a supertrait", "it"),
        _ => ("supertraits", "them"),
    };
    format!(
        "`{name}` requires {} as {what} since {}, but `{header}` from {} is for a type that \
         doesn't implement {them}",
        names.join(", "),
        side.name(),
        side.other().name(),
    )
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `impl I for T`, on one line.
fn header(node: Node, src: &str) -> Option<String> {
    let part = |field| field_text(node, field, src).map(one_line);
    Some(format!("impl {} for {}", part("trait")?, part("type")?))
}

// ---------------------------------------------------------------- Traits

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Fn,
    Type,
    Const,
}

/// An item of a trait or an impl.
type Item<'a> = (Kind, &'a str);

/// What an impl's method must have in common with the trait's, whatever the
/// types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    has_self: bool,
    /// The parameters besides `self`.
    params: usize,
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let receiver = if self.has_self { "`self` and " } else { "" };
        let s = if self.params == 1 { "" } else { "s" };
        write!(f, "{receiver}{} parameter{s}", self.params)
    }
}

/// The shape of a function; `None` when an attribute may remove a parameter,
/// or for a variadic one.
fn shape(function: Node) -> Option<Shape> {
    let mut out = Shape {
        has_self: false,
        params: 0,
    };
    for n in children(function.child_by_field_name("parameters")?) {
        match n.kind() {
            "(" | ")" | "," => {}
            "attribute_item" | "variadic_parameter" => return None,
            "self_parameter" => out.has_self = true,
            _ if is_typed_self(n) => out.has_self = true,
            _ => out.params += 1,
        }
    }
    Some(out)
}

/// Whether a parameter is `self: Box<Self>` or the like.
fn is_typed_self(n: Node) -> bool {
    n.kind() == "parameter"
        && n.child_by_field_name("pattern")
            .is_some_and(|p| p.kind() == "self")
}

/// The type of each parameter that [`shape`] counts, and its text.
fn params<'a>(function: Node, src: &'a str) -> Vec<(&'a str, Ty<'a>)> {
    let Some(list) = function.child_by_field_name("parameters") else {
        return Vec::new();
    };
    children(list)
        .into_iter()
        .filter(|&n| !matches!(n.kind(), "(" | ")" | "," | "self_parameter") && !is_typed_self(n))
        .map(|n| {
            // In Rust 2015 `n` may be a bare type, which can have a field
            // `type` of its own.
            let read = || {
                let of = n.child_by_field_name("type")?;
                Some((text(of, src)?, ty(of, src, 0)))
            };
            let read = if n.kind() == "parameter" {
                read()
            } else {
                None
            };
            read.unwrap_or(("", Ty::Unclear))
        })
        .collect()
}

/// How a method takes `self`, lifetimes aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Receiver {
    Value,
    Ref,
    RefMut,
    /// `self: Box<Self>`.
    Boxed,
}

impl fmt::Display for Receiver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Receiver::Value => "self",
            Receiver::Ref => "&self",
            Receiver::RefMut => "&mut self",
            Receiver::Boxed => "self: Box<Self>",
        })
    }
}

/// The receiver of a function; `None` without one or for a typed one other than
/// `self: Box<Self>`.
fn receiver(function: Node, src: &str) -> Option<Receiver> {
    let parameters = children(function.child_by_field_name("parameters")?);
    if let Some(&typed) = parameters.iter().find(|&&n| is_typed_self(n)) {
        let ty = field_text(typed, "type", src)?;
        let ty = ty.chars().filter(|c| !c.is_whitespace());
        return ty.eq("Box<Self>".chars()).then_some(Receiver::Boxed);
    }
    let parts = children(*parameters.iter().find(|n| n.kind() == "self_parameter")?);
    let has = |kind| parts.iter().any(|n| n.kind() == kind);
    Some(match (has("&"), has("mutable_specifier")) {
        (false, _) => Receiver::Value, // `mut self` is the body's business.
        (true, false) => Receiver::Ref,
        (true, true) => Receiver::RefMut,
    })
}

/// A type, as far as its text tells.
#[derive(Debug, Clone)]
enum Ty<'a> {
    Unit,
    /// A primitive type or one of the prelude, with its arguments.
    Named(&'a str, Vec<Ty<'a>>),
    /// A reference, and whether it is `&mut`.
    Ref(bool, Box<Ty<'a>>),
    /// Maybe the same as any other type.
    Unclear,
}

/// How many types deep to read; nothing real goes deeper.
const MAX_TYPE_DEPTH: usize = 8;

/// Read a type that is `depth` types deep in another.
fn ty<'a>(node: Node, src: &'a str, depth: usize) -> Ty<'a> {
    let read = || {
        if depth > MAX_TYPE_DEPTH {
            return None;
        }
        Some(match node.kind() {
            "unit_type" => Ty::Unit,
            "primitive_type" => Ty::Named(text(node, src)?, Vec::new()),
            "type_identifier" => match text(node, src)? {
                name @ "String" => Ty::Named(name, Vec::new()),
                _ => return None,
            },
            "generic_type" => {
                let name = field_text(node, "type", src)?;
                if !matches!(name, "Vec" | "Option" | "Result" | "Box") {
                    return None;
                }
                let args = children(node.child_by_field_name("type_arguments")?);
                let args = args.into_iter().filter(Node::is_named);
                Ty::Named(name, args.map(|n| ty(n, src, depth + 1)).collect())
            }
            "reference_type" => {
                let mutable = children(node)
                    .iter()
                    .any(|n| n.kind() == "mutable_specifier");
                let to = ty(node.child_by_field_name("type")?, src, depth + 1);
                Ty::Ref(mutable, Box::new(to))
            }
            _ => return None,
        })
    };
    read().unwrap_or(Ty::Unclear)
}

impl<'a> Ty<'a> {
    /// Whether the two are certain to be different types, if their names mean
    /// the usual ones.
    fn differs(&self, other: &Ty) -> bool {
        match (self, other) {
            (Ty::Unclear, _) | (_, Ty::Unclear) | (Ty::Unit, Ty::Unit) => false,
            (Ty::Ref(m, a), Ty::Ref(n, b)) => m != n || a.differs(b),
            (Ty::Named(m, a), Ty::Named(n, b)) => {
                // `Vec<T>` and `Vec<T, A>` may be the same.
                m != n || a.len() == b.len() && a.iter().zip(b).any(|(a, b)| a.differs(b))
            }
            _ => true,
        }
    }

    fn names(&self, out: &mut Vec<&'a str>) {
        match self {
            Ty::Named(name, args) => {
                out.push(name);
                args.iter().for_each(|a| a.names(out));
            }
            Ty::Ref(_, to) => to.names(out),
            Ty::Unit | Ty::Unclear => {}
        }
    }
}

/// Whether a name in `ty` may mean something else in the merged text of `file`.
fn rebound(file: &RustFile, ty: &Ty) -> bool {
    let mut names = Vec::new();
    ty.names(&mut names);
    if names.is_empty() {
        return false;
    }
    let src = file.src[MERGED];
    let Some(tree) = file.trees[MERGED].get() else {
        return true;
    };
    // Primitive types are in lower case, and no glob is known to hide one.
    // `use std::i32` imports a module, which does not either.
    let imported: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| n.starts_with(char::is_uppercase))
        .collect();
    let mut found = false;
    walk(&tree, |node| {
        found = found
            || match node.kind() {
                "struct_item" | "enum_item" | "union_item" | "trait_item" | "type_item"
                | "associated_type" | "type_parameter" => {
                    name(node, "name", src).is_some_and(|n| names.contains(&n))
                }
                "use_as_clause" => name(node, "alias", src).is_some_and(|n| names.contains(&n)),
                "use_declaration" if !imported.is_empty() => {
                    let word = |c: char| c.is_alphanumeric() || c == '_';
                    let path = text(node, src).unwrap_or_default();
                    path.split(|c| !word(c)).any(|w| imported.contains(&w))
                }
                "use_wildcard" if !imported.is_empty() => {
                    // This file's own names, which the walk sees.
                    let of_super = text(node, src).is_some_and(|t| t == "super::*");
                    let inline = scope(node, src).is_some_and(|(mods, _)| !mods.is_empty());
                    !(of_super && inline)
                }
                _ => false,
            };
    });
    found
}

/// A part of a method's signature that an impl must repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sig {
    Receiver,
    Returns,
    /// The type of a parameter, counted from 0 without `self`.
    Param(usize),
}

/// What is known of a method.
#[derive(Debug, Clone)]
struct Method<'a> {
    shape: Shape,
    /// `None` without `self` or for a typed one other than `self: Box<Self>`.
    receiver: Option<Receiver>,
    /// The return type and its text; `None` for an `async fn`.
    returns: Option<(&'a str, Ty<'a>)>,
    /// The type of each parameter besides `self`, and its text; empty in a
    /// generic trait.
    params: Vec<(&'a str, Ty<'a>)>,
}

impl<'a> Method<'a> {
    /// Every part to compare with a method of the same shape, in order.
    fn sigs(&self) -> impl Iterator<Item = Sig> {
        let params = (0..self.params.len()).map(Sig::Param);
        [Sig::Receiver, Sig::Returns].into_iter().chain(params)
    }

    /// The type at `sig` and its text, if known.
    fn written(&self, sig: Sig) -> Option<&(&'a str, Ty<'a>)> {
        match sig {
            Sig::Receiver => None,
            Sig::Returns => self.returns.as_ref(),
            Sig::Param(i) => self.params.get(i),
        }
    }

    /// Whether `sig` is known and written alike in both.
    fn same(&self, other: &Method, sig: Sig) -> bool {
        match sig {
            Sig::Receiver => self.receiver.is_some() && self.receiver == other.receiver,
            Sig::Returns | Sig::Param(_) => match (self.written(sig), other.written(sig)) {
                (Some((a, _)), Some((b, _))) => a == b,
                _ => false,
            },
        }
    }

    /// Whether `sig` is certain to be different.
    fn differs(&self, other: &Method, sig: Sig) -> bool {
        match sig {
            Sig::Receiver => match (self.receiver, other.receiver) {
                (Some(a), Some(b)) => a != b,
                _ => false,
            },
            Sig::Returns | Sig::Param(_) => match (self.written(sig), other.written(sig)) {
                (Some((_, a)), Some((_, b))) => a.differs(b),
                _ => false,
            },
        }
    }
}

/// Read a function; `None` when its [`shape`] is unclear.
fn method<'a>(function: Node, src: &'a str) -> Option<Method<'a>> {
    let shape = shape(function)?;
    let is_async = children(function)
        .into_iter()
        .filter(|n| n.kind() == "function_modifiers")
        .any(|n| children(n).iter().any(|m| m.kind() == "async"));
    let returns = match function.child_by_field_name("return_type") {
        _ if is_async => None,
        None => Some(("()", Ty::Unit)),
        Some(n) => text(n, src).map(|t| (t, ty(n, src, 0))),
    };
    Some(Method {
        shape,
        receiver: receiver(function, src),
        returns,
        params: params(function, src),
    })
}

/// Methods by name; `None` for one whose shape is unclear.
type Methods<'a, T> = BTreeMap<&'a str, Option<T>>;

/// Add a method; one defined twice is unclear.
fn add_method<'a, T>(methods: &mut Methods<'a, T>, name: &'a str, method: Option<T>) {
    methods
        .entry(name)
        .and_modify(|m| *m = None)
        .or_insert(method);
}

/// A trait in one version.
struct Def<'a> {
    home: Home<'a>,
    /// The items every impl must define.
    required: BTreeSet<Item<'a>>,
    /// Its methods, those with a default included.
    methods: Methods<'a, Method<'a>>,
    /// Its supertraits as written, lifetimes included; `None` when there may be
    /// more (`where Self: ..`) or the trait is under a `#[cfg]`.
    bounds: Option<Vec<&'a str>>,
}

impl<'a> Def<'a> {
    fn method(&self, name: &str) -> Option<&Method<'a>> {
        self.methods.get(name)?.as_ref()
    }

    fn shape(&self, method: &str) -> Option<Shape> {
        Some(self.method(method)?.shape)
    }
}

/// A trait that requires more, or has a method of another shape, `self`, return
/// type or parameter type, or a new supertrait, on one side.
struct Trait<'a> {
    defs: [Def<'a>; 4],
    /// The items only ours, and only theirs, made required and the merge
    /// requires too.
    added: [BTreeSet<Item<'a>>; 2],
    /// The methods only ours, and only theirs, gave another shape that the
    /// merge has too, with their old shape.
    reshaped: [BTreeMap<&'a str, Shape>; 2],
    /// What only ours, and only theirs, changed in the signature of a method
    /// that kept its shape, and the merge has too.
    resigned: [BTreeSet<(Sig, &'a str)>; 2],
    /// The supertraits only ours, and only theirs, added and the merge has too.
    supers: [Vec<&'a str>; 2],
}

impl<'a> Versions<'a> for Trait<'a> {
    fn home(&self, v: usize) -> &Home<'a> {
        &self.defs[v].home
    }
}

/// The traits that every version defines once, in the same file, and that
/// require a new item, or have a method of another shape, `self`, return type or
/// parameter type, or a new supertrait, on one side.
fn changed_traits<'a>(
    files: &[RustFile<'_, 'a>],
    opaque: &[&str],
) -> Option<BTreeMap<&'a str, Trait<'a>>> {
    // Every definition by name and version; `None` for one we can't use.
    let mut found: BTreeMap<&str, [Vec<Option<Def>>; 4]> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !src.contains("trait") {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() == "trait_item" {
                    if let Some(name) = name(node, "name", src) {
                        found.entry(name).or_default()[v].push(definition(node, src, file));
                    }
                }
            });
        }
    }
    let mut out = BTreeMap::new();
    for (name, defs) in found {
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = defs.map(only) else {
            continue;
        };
        if [&ours, &theirs, &merged]
            .iter()
            .any(|d| d.home.file != base.home.file)
        {
            continue;
        }
        let added = [(&ours, &theirs), (&theirs, &ours)].map(|(side, other)| {
            let new = |i: &&Item| {
                side.required.contains(*i)
                    && !other.required.contains(*i)
                    && !base.required.contains(*i)
            };
            merged.required.iter().filter(new).copied().collect()
        });
        let reshaped = [(&ours, &theirs), (&theirs, &ours)].map(|(side, other)| {
            let old = |&method: &&'a str| {
                let old = base.shape(method)?;
                let new = merged.shape(method)?;
                let one_side = other.shape(method)? == old && side.shape(method)? == new;
                (one_side && old != new).then_some((method, old))
            };
            merged.methods.keys().filter_map(old).collect()
        });
        let resigned = [(&ours, &theirs), (&theirs, &ours)].map(|(side, other)| {
            let changed = |&method: &&'a str| {
                let [old, new, side, other] =
                    [&base, &merged, side, other].map(|d| d.method(method));
                let (old, new, side, other) = (old?, new?, side?, other?);
                if [new, side, other].iter().any(|m| m.shape != old.shape) {
                    return None;
                }
                let one_side = |&sig: &Sig| {
                    old.differs(new, sig) && other.same(old, sig) && side.same(new, sig)
                };
                let sigs = new.sigs().filter(one_side);
                Some(sigs.map(|sig| (sig, method)).collect::<Vec<_>>())
            };
            let methods = merged.methods.keys();
            methods.filter_map(changed).flatten().collect()
        });
        let supers = [(&ours, &theirs), (&theirs, &ours)]
            .map(|(side, other)| new_supers(&base, side, other, &merged).unwrap_or_default());
        if added.iter().all(BTreeSet::is_empty)
            && reshaped.iter().all(BTreeMap::is_empty)
            && resigned.iter().all(BTreeSet::is_empty)
            && supers.iter().all(Vec::is_empty)
        {
            continue;
        }
        if may_define(opaque, "trait", name) {
            continue;
        }
        let defs = [base, ours, theirs, merged];
        out.insert(
            name,
            Trait {
                defs,
                added,
                reshaped,
                resigned,
                supers,
            },
        );
    }
    Some(out)
}

/// The one usable definition of a version.
fn only(mut defs: Vec<Option<Def>>) -> Option<Def> {
    match defs.len() {
        1 => defs.pop()?,
        _ => None,
    }
}

/// Read a `trait_item`; `None` when it is inside a function or a macro may
/// change its items.
fn definition<'a>(node: Node, src: &'a str, file: usize) -> Option<Def<'a>> {
    let (scope, nested) = scope(node, src)?;
    if nested || !readable(node, src) {
        return None;
    }
    // An impl may write an argument for a parameter of the trait.
    let generic = node.child_by_field_name("type_parameters").is_some();
    let mut required = BTreeSet::new();
    let mut methods = Methods::new();
    let mut clear = true;
    for n in children(node.child_by_field_name("body")?) {
        let kind = match n.kind() {
            "{" | "}" => continue,
            "attribute_item" => {
                clear &= harmless(n, src);
                continue;
            }
            "function_signature_item" => Some(Kind::Fn),
            "associated_type" => Some(Kind::Type),
            "const_item" if n.child_by_field_name("value").is_none() => Some(Kind::Const),
            "function_item" | "type_item" | "const_item" => None, // Has a default.
            _ => return None,
        };
        let on_self = || {
            children(n)
                .into_iter()
                .filter(|c| c.kind() == "where_clause")
                .any(|c| !text(c, src).is_some_and(|t| !t.contains("Self")))
        };
        let is_method = matches!(n.kind(), "function_signature_item" | "function_item");
        if kind.is_some() || is_method {
            let name = name(n, "name", src)?;
            let clear = clear && !on_self();
            if let Some(kind) = kind.filter(|_| clear) {
                required.insert((kind, name));
            }
            if is_method {
                let mut method = if clear { method(n, src) } else { None };
                if let Some(m) = method.as_mut().filter(|_| generic) {
                    m.params.clear();
                }
                add_method(&mut methods, name, method);
            }
        }
        clear = true;
    }
    Some(Def {
        home: Home { file, scope },
        required,
        methods,
        bounds: bounds(node, src),
    })
}

/// The last path segment of an `attribute_item` (`async_trait`).
fn attribute<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    let path = n.named_child(0)?.named_child(0)?;
    segments(text(path, src)?).pop()
}

/// Whether the attribute `n` is known to neither add nor remove items.
fn harmless(n: Node, src: &str) -> bool {
    matches!(
        attribute(n, src),
        Some(
            "allow"
                | "async_trait"
                | "automatically_derived"
                | "deny"
                | "deprecated"
                | "doc"
                | "expect"
                | "inline"
                | "must_use"
                | "warn"
        )
    )
}

/// Whether no attribute on a trait or impl, or on a module around it, may
/// change its items. `#[cfg]` on a module is fine: both sides of a path into
/// it are there or not.
fn readable(node: Node, src: &str) -> bool {
    let mut item = Some(node);
    while let Some(n) = item {
        if n == node || n.kind() == "mod_item" {
            let mut above = n.prev_sibling();
            while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
                let on_mod =
                    || n != node && matches!(attribute(a, src), Some("cfg" | "macro_use" | "path"));
                if !a.is_extra() && !harmless(a, src) && !on_mod() {
                    return false;
                }
                above = a.prev_sibling();
            }
        }
        item = n.parent();
    }
    true
}

// ---------------------------------------------------------------- Impls

/// What is wrong with an impl.
struct Fault<'a> {
    /// The required items it lacks.
    missing: BTreeSet<Item<'a>>,
    misshapen: Vec<Misshapen<'a>>,
    mistyped: Vec<Mistyped<'a>>,
}

impl Fault<'_> {
    fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.misshapen.is_empty() && self.mistyped.is_empty()
    }
}

/// An impl's method of another shape than the trait's.
struct Misshapen<'a> {
    name: &'a str,
    /// The trait's shape.
    wanted: Shape,
    /// The impl's.
    found: Shape,
    /// The 1-based line of its name in the impl's file.
    line: usize,
}

/// An impl's method of the trait's shape whose `sig` is another one.
struct Mistyped<'a> {
    name: &'a str,
    /// The first part that differs.
    sig: Sig,
    /// The impl's method.
    found: Method<'a>,
    /// The 1-based line of its name in the impl's file.
    line: usize,
}

/// The impls of the merge's files, and the traits their paths lead to.
struct Merge<'m, 't, 'a>(Resolver<'m, 't, 'a, Trait<'a>>);

impl<'a> Merge<'_, '_, 'a> {
    /// Call `bad` with the file, the trait, the node and the fault of each impl
    /// in version `v` that doesn't fit its trait there. `None` when a file can't
    /// be parsed again: some impl may be missed.
    fn bad_impls(
        &self,
        v: usize,
        mut bad: impl FnMut(usize, &'a str, Node<'_>, &Fault<'a>),
    ) -> Option<()> {
        self.impls(v, |file, name, node| {
            if let Some(fault) = self.fault(node, v, file, name).filter(|f| !f.is_empty()) {
                bad(file, name, node, &fault);
            }
        })
    }

    /// Call `visit` with the file, the trait and the node of each impl in version
    /// `v` of one of the traits. `None` when a file can't be parsed again.
    fn impls(&self, v: usize, mut visit: impl FnMut(usize, &'a str, Node<'_>)) -> Option<()> {
        for (file, f) in self.0.files.iter().enumerate() {
            let src = f.src[v];
            if !src.contains("impl") {
                continue;
            }
            let mut names = Names::new(Target::Trait);
            let mut impls = Vec::new();
            let tree = f.trees[v].get()?;
            walk(&tree, |node| match node.kind() {
                "impl_item" => impls.push(node),
                _ => names.add(node, src),
            });
            for node in impls {
                if let Some(name) = self.implemented(node, v, file, &names) {
                    visit(file, name, node);
                }
            }
        }
        Some(())
    }

    /// The trait an impl is of; `None` for an impl to leave out.
    fn implemented(&self, node: Node, v: usize, file: usize, names: &Names<'a>) -> Option<&'a str> {
        let src = self.0.files[file].src[v];
        let mut path = node.child_by_field_name("trait")?;
        if path.kind() == "generic_type" {
            path = path.child_by_field_name("type")?;
        }
        let (scope, nested) = scope(node, src)?;
        let at = At {
            v,
            file,
            names,
            scope,
            nested,
        };
        let name = self.0.resolve(&segments(text(path, src)?), &at)?;
        let negative = children(node).iter().any(|n| n.kind() == "!");
        (!negative && readable(node, src)).then_some(name)
    }

    /// How an impl of the trait `name` doesn't fit it; `None` when a macro call
    /// may define more.
    fn fault(&self, node: Node, v: usize, file: usize, name: &str) -> Option<Fault<'a>> {
        let src = self.0.files[file].src[v];
        let provided = provided(node.child_by_field_name("body")?, src)?;
        let def = &self.0.items.get(name)?.defs[v];
        let mut fault = Fault {
            missing: def.required.difference(&provided.items).copied().collect(),
            misshapen: Vec::new(),
            mistyped: Vec::new(),
        };
        for (name, method) in provided.methods {
            let (Some((found, line)), Some(wanted)) = (method, def.method(name)) else {
                continue;
            };
            if found.shape != wanted.shape {
                fault.misshapen.push(Misshapen {
                    name,
                    wanted: wanted.shape,
                    found: found.shape,
                    line,
                });
                continue;
            }
            if let Some(sig) = wanted.sigs().find(|&sig| found.differs(wanted, sig)) {
                fault.mistyped.push(Mistyped {
                    name,
                    sig,
                    found,
                    line,
                });
            }
        }
        Some(fault)
    }
}

/// What an impl's body defines.
struct Provided<'a> {
    /// Every item, `#[cfg]` ones included.
    items: BTreeSet<Item<'a>>,
    /// Each method and the 1-based line of its name.
    methods: Methods<'a, (Method<'a>, usize)>,
}

/// Read an impl's body; `None` when a macro call may define more.
fn provided<'a>(body: Node, src: &'a str) -> Option<Provided<'a>> {
    let mut items = BTreeSet::new();
    let mut methods = Methods::new();
    let mut clear = true;
    for n in children(body) {
        let kind = match n.kind() {
            "{" | "}" => continue,
            "attribute_item" => {
                clear &= harmless(n, src);
                continue;
            }
            "function_item" => Kind::Fn,
            "type_item" => Kind::Type,
            "const_item" => Kind::Const,
            _ => return None,
        };
        let id = n.child_by_field_name("name")?;
        let name = name(n, "name", src)?;
        if kind == Kind::Fn {
            let method = if clear { method(n, src) } else { None };
            let line = id.start_position().row + 1;
            add_method(&mut methods, name, method.map(|m| (m, line)));
        }
        items.insert((kind, name));
        clear = true;
    }
    Some(Provided { items, methods })
}

// ---------------------------------------------------------------- Supertraits

/// The traits that can be derived, and their modules in `std` and `core`.
const DERIVABLE: [(&str, &str); 9] = [
    ("clone", "Clone"),
    ("cmp", "Eq"),
    ("cmp", "Ord"),
    ("cmp", "PartialEq"),
    ("cmp", "PartialOrd"),
    ("default", "Default"),
    ("fmt", "Debug"),
    ("hash", "Hash"),
    ("marker", "Copy"),
];
/// Traits that types have without an impl.
const AUTO: [&str; 4] = ["Send", "Sized", "Sync", "Unpin"];
/// Derivable traits that imply no other derivable one, nor one of the merge.
const LONE: [&str; 3] = ["Debug", "Default", "Hash"];
/// Other traits of `std` often written by hand. A trait of any other name may be
/// the supertrait under an alias.
const OTHER_TRAITS: [&str; 6] = ["Display", "Drop", "Error", "From", "Iterator", "TryFrom"];
/// Macros of `std` that implement nothing when called in a function.
const VALUE_MACROS: [&str; 19] = [
    "assert",
    "assert_eq",
    "assert_ne",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "eprintln",
    "format",
    "matches",
    "panic",
    "print",
    "println",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

fn is_derivable(name: &str) -> bool {
    DERIVABLE.iter().any(|(_, t)| *t == name)
}

fn is_lifetime(bound: &str) -> bool {
    bound.starts_with('\'')
}

/// The last name of a path.
fn last(path: &str) -> &str {
    segments(path).pop().unwrap_or_default()
}

/// The supertraits of a `trait_item`; see [`Def::bounds`].
fn bounds<'a>(node: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let on_self = |n: &Node| {
        n.kind() == "where_clause" && !text(*n, src).is_some_and(|t| !t.contains("Self"))
    };
    if children(node).iter().any(on_self) {
        return None;
    }
    let Some(list) = node.child_by_field_name("bounds") else {
        return Some(Vec::new());
    };
    if under_cfg(node, src) {
        return None;
    }
    let bounds = children(list).into_iter().filter(Node::is_named);
    bounds.map(|n| text(n, src)).collect()
}

/// The supertraits that only `side` added and the merged text has too. `None`
/// when the supertraits of a version are unclear, or an old one may imply more.
fn new_supers<'a>(base: &Def, side: &Def, other: &Def, merged: &Def<'a>) -> Option<Vec<&'a str>> {
    let [base, side, other] = [base, side, other].map(|d| d.bounds.as_ref());
    let (base, side, other) = (base?, side?, other?);
    let old = || base.iter().chain(other);
    if !old().all(|b| is_lifetime(b) || AUTO.contains(&last(b)) || LONE.contains(&last(b))) {
        return None;
    }
    let is_new = |b: &&'a str| {
        // No lifetime, `?Sized`, `for<'a> ..` or arguments.
        let path = b.chars().all(|c| c.is_alphanumeric() || "_:#".contains(c));
        path && !AUTO.contains(&last(b))
            && side.iter().any(|s| last(s) == last(b))
            && !old().any(|o| last(o) == last(b))
    };
    Some(
        merged
            .bounds
            .as_ref()?
            .iter()
            .copied()
            .filter(is_new)
            .collect(),
    )
}

/// Whether `node` or a module around it in its file is under a `#[cfg]`.
fn under_cfg(node: Node, src: &str) -> bool {
    let is_cfg = |a: Node| matches!(attribute(a, src), Some("cfg" | "cfg_attr"));
    let mut item = Some(node);
    while let Some(n) = item {
        if (n == node || n.kind() == "mod_item") && attributes(n).into_iter().any(is_cfg) {
            return true;
        }
        // Inner attributes come first: don't read every item of the file.
        let mut cursor = n.walk();
        let mut head = n.children(&mut cursor).take_while(|c| {
            c.is_extra() || matches!(c.kind(), "{" | "shebang" | "inner_attribute_item")
        });
        if n != node && head.any(|c| is_cfg_inner(c, src)) {
            return true;
        }
        item = n.parent();
    }
    false
}

fn is_cfg_inner(n: Node, src: &str) -> bool {
    n.kind() == "inner_attribute_item" && attribute(n, src) == Some("cfg")
}

/// The `attribute_item`s directly above `item`.
fn attributes(item: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut above = item.prev_sibling();
    while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
        if !a.is_extra() {
            out.push(a);
        }
        above = a.prev_sibling();
    }
    out
}

/// A supertrait that is known well enough to tell who lacks it.
struct Super<'a> {
    name: &'a str,
    /// Declared in the merge's files; otherwise one of [`DERIVABLE`].
    local: bool,
}

/// An `impl I for S` without parameters.
struct Candidate<'a> {
    file: usize,
    trait_name: &'a str,
    /// `S`, a plain name.
    ty: &'a str,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    header: String,
}

/// Read an impl of `trait_name`; `None` for one that is generic, in a function,
/// under a `#[cfg]`, or for more than a plain name.
fn candidate<'a>(
    node: Node,
    src: &'a str,
    file: usize,
    trait_name: &'a str,
) -> Option<Candidate<'a>> {
    let (scope, nested) = scope(node, src)?;
    let ty = node.child_by_field_name("type")?;
    let plain = ty.kind() == "type_identifier"
        && node.child_by_field_name("type_parameters").is_none()
        && !children(node).iter().any(|n| n.kind() == "where_clause");
    if nested || !plain || under_cfg(node, src) {
        return None;
    }
    Some(Candidate {
        file,
        trait_name,
        ty: name(node, "type", src)?,
        scope,
        header: header(node, src)?,
    })
}

impl<'a> Merge<'_, '_, 'a> {
    /// The impls of the merged text whose type lacks a supertrait that the other
    /// side added. `None` when a file can't be parsed again.
    fn supertraits(&self, opaque: &[&str]) -> Option<Vec<Report<'a>>> {
        let traits = self.0.items;
        let mut out = Vec::new();
        let has_new = |t: &Trait| t.supers.iter().any(|s| !s.is_empty());
        if !traits.values().any(has_new) {
            return Some(out);
        }
        let candidates = self.candidates(MERGED)?;
        if candidates.is_empty() {
            return Some(out);
        }
        let merged = Facts::read(self.0.files, MERGED)?;
        for (i, side) in [MergeSide::Ours, MergeSide::Theirs].into_iter().enumerate() {
            let mut lacking: Vec<(&Candidate, Vec<Super>)> = Vec::new();
            for (name, t) in traits.iter().filter(|(_, t)| !t.supers[i].is_empty()) {
                let of = || candidates.iter().filter(|c| c.trait_name == *name);
                let home = &t.defs[MERGED].home;
                if of().next().is_none() || merged.cfg_file(&self.0.files[home.file]) {
                    continue;
                }
                let known = |b: &&'a str| self.known_super(b, home, &merged, opaque);
                let new: Vec<Super> = t.supers[i].iter().filter_map(known).collect();
                let old = t.defs[side.other().version()].bounds.iter().flatten();
                let old: Option<Vec<Super>> = old
                    .filter(|b| !is_lifetime(b) && !AUTO.contains(&last(b)))
                    .map(|b| known(b).filter(|s| !s.local))
                    .collect();
                let Some(old) = old else { continue };
                for c in of() {
                    let lacks = |s: &Super| merged.lacks(c.ty, s, opaque);
                    let beside = merged.types.get(c.ty).is_some_and(|t| {
                        t.iter()
                            .all(|t| t.home.file == c.file && t.home.scope == c.scope)
                    });
                    if !beside || merged.cfg_file(&self.0.files[c.file]) || old.iter().any(lacks) {
                        continue;
                    }
                    let missing: Vec<Super> = new
                        .iter()
                        .filter(|s| lacks(s))
                        .map(|s| Super { ..*s })
                        .collect();
                    if !missing.is_empty() {
                        lacking.push((c, missing));
                    }
                }
            }
            if lacking.is_empty() {
                continue;
            }
            let theirs = self.candidates(side.other().version())?;
            let before = self.candidates(side.version())?;
            let [base, changed] = [BASE, side.version()].map(|v| Facts::read(self.0.files, v));
            let (base, changed) = (base?, changed?);
            for (c, missing) in lacking {
                // An older type may have its impls in a file outside the merge.
                let is_new = !base.defines(c.ty) && !changed.defines(c.ty);
                let from_other = theirs.iter().any(|t| {
                    (t.trait_name, t.file, t.ty) == (c.trait_name, c.file, c.ty)
                        && t.scope == c.scope
                });
                let was_broken = before.iter().any(|b| {
                    b.trait_name == c.trait_name
                        && missing.iter().any(|s| changed.lacks(b.ty, s, opaque))
                });
                if !is_new || !from_other || was_broken {
                    continue;
                }
                let names: Vec<&str> = missing.iter().map(|s| s.name).collect();
                out.push(Report {
                    name: c.trait_name,
                    part: Part::Supertrait,
                    finding: Finding {
                        path: self.0.files[c.file].path.map(str::to_string),
                        kind: FindingKind::MissingField,
                        symbol: c.trait_name.to_string(),
                        side: Some(side),
                        message: super_message(c.trait_name, side, &names, &c.header),
                    },
                });
            }
        }
        Some(out)
    }

    /// The impls in version `v` of the traits with a new supertrait.
    fn candidates(&self, v: usize) -> Option<Vec<Candidate<'a>>> {
        let mut out = Vec::new();
        self.impls(v, |file, name, node| {
            let of = self.0.items.get(name);
            if of.is_some_and(|t| t.supers.iter().any(|s| !s.is_empty())) {
                out.extend(candidate(node, self.0.files[file].src[v], file, name));
            }
        })?;
        Some(out)
    }

    /// What the supertrait `bound` of a trait at `home` in the merged text is.
    fn known_super(
        &self,
        bound: &'a str,
        home: &Home<'a>,
        merged: &Facts<'a>,
        opaque: &[&str],
    ) -> Option<Super<'a>> {
        let file = &self.0.files[home.file];
        if is_std(bound, file)? {
            let name = last(bound);
            return Some(Super { name, local: false });
        }
        let src = file.src[MERGED];
        let mut names = Names::new(Target::Trait);
        walk(&*file.trees[MERGED].get()?, |node| names.add(node, src));
        let at = At {
            v: MERGED,
            file: home.file,
            names: &names,
            scope: home.scope.clone(),
            nested: false,
        };
        let name = Resolver::new(self.0.files, &merged.traits).resolve(&segments(bound), &at)?;
        let local = merged.traits.get(name)?;
        let clear = local.clear
            && !merged.cfg_file(&self.0.files[local.home.file])
            && !may_define(opaque, "trait", name);
        clear.then_some(Super { name, local: true })
    }
}

/// Whether the path `bound` surely leads to one of [`DERIVABLE`] in the merged
/// text of `file`. `None` when the file can't be parsed again.
fn is_std(bound: &str, file: &RustFile) -> Option<bool> {
    let is_root = |s: &str| matches!(s, "std" | "core");
    let mut path = segments(bound);
    if path.first() == Some(&"") {
        path.remove(0);
        if !path.first().is_some_and(|s| is_root(s)) {
            return Some(false);
        }
    }
    let (first, needs_use) = match path.as_slice() {
        [root, module, name] if is_root(root) && DERIVABLE.contains(&(*module, *name)) => {
            (*root, false)
        }
        [module, name] if DERIVABLE.contains(&(*module, *name)) => (*module, true),
        // The others are in the prelude.
        [name] if is_derivable(name) => (*name, matches!(*name, "Debug" | "Hash")),
        _ => return Some(false),
    };
    let src = file.src[MERGED];
    let mut other = false;
    let mut imported = false;
    walk(&*file.trees[MERGED].get()?, |node| match node.kind() {
        "struct_item"
        | "enum_item"
        | "union_item"
        | "trait_item"
        | "type_item"
        | "mod_item"
        | "extern_crate_declaration" => {
            let is_first = |field| name(node, field, src) == Some(first);
            other |= is_first("name") || is_first("alias");
        }
        "use_declaration" => {
            let arg = field_text(node, "argument", src).unwrap_or_default();
            let path = arg.trim_start_matches("::");
            let of_std = path.starts_with("std::") || path.starts_with("core::");
            if of_std && is_root(first) {
                return;
            }
            if mentions(arg, first) {
                let plain = !arg.contains('/') && !arg.split_whitespace().any(|w| w == "as");
                other |= !of_std || !plain;
                imported |= binds(arg, first);
            }
            if !of_std && arg.contains('*') && !is_root(first) {
                // The names of this file, which the walk sees.
                let inline = scope(node, src).is_some_and(|(mods, _)| !mods.is_empty());
                other |= !(arg == "super::*" && inline);
            }
        }
        _ => {}
    });
    Some(!other && (imported || !needs_use))
}

/// Whether a `use` of `arg`, without `as`, binds `name`: as the end of a path,
/// or by `name::{self, ..}`.
fn binds(arg: &str, name: &str) -> bool {
    let arg: String = arg.split_whitespace().collect();
    let mut ends = arg.split([',', '{', '}']).map(|path| last(path) == name);
    ends.any(|end| end) || mentions(&arg.replace("::{self", "@"), &format!("{name}@"))
}

/// What one version of the merge's files says about who implements what.
#[derive(Default)]
struct Facts<'a> {
    traits: BTreeMap<&'a str, Declared<'a>>,
    /// Every struct, enum, union and type alias by name.
    types: BTreeMap<&'a str, Vec<Type<'a>>>,
    impls: Vec<Impl<'a>>,
    /// Macros, and calls of them, that may write an impl.
    macros: Vec<&'a str>,
    /// Type aliases, `use .. as` and attributes: a type named in one may get
    /// impls that don't name it.
    aliases: Vec<&'a str>,
    /// The names that a `use` gives another name.
    renamed: BTreeSet<&'a str>,
    /// The modules whose `mod x;` is under a `#[cfg]`.
    cfg_mods: BTreeSet<&'a str>,
    /// An `include!` may hold anything.
    includes: bool,
}

/// A trait of the merge's files.
struct Declared<'a> {
    home: Home<'a>,
    /// Declared once, outside of functions, and without parameters, a `#[cfg]`
    /// or an attribute that may write impls.
    clear: bool,
}

impl<'a> Versions<'a> for Declared<'a> {
    /// Only one version is read.
    fn home(&self, _: usize) -> &Home<'a> {
        &self.home
    }
}

struct Type<'a> {
    home: Home<'a>,
    /// What it derives, by last name; `None` for a type that may have other
    /// impls, or is generic, no struct, enum or union, or under a `#[cfg]`.
    derives: Option<Vec<&'a str>>,
}

struct Impl<'a> {
    /// The last name of its trait; `None` for an inherent impl.
    of: Option<&'a str>,
    /// Its trait and type as written.
    trait_text: &'a str,
    ty: &'a str,
    generic: bool,
    readable: bool,
}

impl<'a> Facts<'a> {
    /// `None` when a file can't be parsed again.
    fn read(files: &[RustFile<'_, 'a>], v: usize) -> Option<Self> {
        let mut out = Facts::default();
        for (file, f) in files.iter().enumerate() {
            let src = f.src[v];
            walk(&*f.trees[v].get()?, |node| out.add(node, src, file));
        }
        Some(out)
    }

    fn add(&mut self, node: Node, src: &'a str, file: usize) {
        let whole = || text(node, src).unwrap_or_default();
        match node.kind() {
            "trait_item" => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                let (scope, nested) = scope(node, src).unwrap_or((Vec::new(), true));
                let clear = !nested
                    && node.child_by_field_name("type_parameters").is_none()
                    && readable(node, src)
                    && !under_cfg(node, src);
                self.traits
                    .entry(name)
                    .and_modify(|d| d.clear = false)
                    .or_insert(Declared {
                        home: Home { file, scope },
                        clear,
                    });
            }
            "struct_item" | "enum_item" | "union_item" | "type_item" | "associated_type" => {
                if node.kind() == "type_item" {
                    self.aliases.push(whole());
                }
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                let (scope, nested) = scope(node, src).unwrap_or((Vec::new(), true));
                let derives = if nested { None } else { derives(node, src) };
                self.types.entry(name).or_default().push(Type {
                    home: Home { file, scope },
                    derives,
                });
            }
            "impl_item" => {
                let trait_text = field_text(node, "trait", src);
                self.impls.push(Impl {
                    of: trait_text.map(|t| last(t.split('<').next().unwrap_or_default())),
                    trait_text: trait_text.unwrap_or_default(),
                    ty: field_text(node, "type", src).unwrap_or_default(),
                    generic: node.child_by_field_name("type_parameters").is_some(),
                    readable: readable(node, src),
                });
            }
            "macro_definition" => self.macros.push(whole()),
            "macro_invocation" => {
                let called = field_text(node, "macro", src).map(last);
                self.includes |= called == Some("include");
                let in_block = || {
                    std::iter::successors(node.parent(), Node::parent).any(|n| n.kind() == "block")
                };
                if !(called.is_some_and(|m| VALUE_MACROS.contains(&m)) && in_block()) {
                    self.macros.push(whole());
                }
            }
            "use_as_clause" => {
                self.aliases.push(whole());
                if name(node, "alias", src) != Some("_") {
                    self.renamed.extend(field_text(node, "path", src).map(last));
                }
            }
            "attribute_item" | "inner_attribute_item" => {
                if attribute(node, src) != Some("derive") {
                    self.aliases.push(whole());
                }
            }
            "mod_item" if node.child_by_field_name("body").is_none() && under_cfg(node, src) => {
                self.cfg_mods.extend(name(node, "name", src));
            }
            _ => {}
        }
    }

    fn defines(&self, ty: &str) -> bool {
        self.types.contains_key(ty) || self.traits.contains_key(ty)
    }

    /// Whether a module that `file` is or lies in may be under a `#[cfg]` where
    /// it is declared.
    fn cfg_file(&self, file: &RustFile) -> bool {
        let mut parts = file.path.unwrap_or_default().split(['/', '\\', '.']);
        parts.any(|p| self.cfg_mods.contains(p))
    }

    /// Whether the type `ty` surely doesn't implement `s`.
    fn lacks(&self, ty: &str, s: &Super, opaque: &[&str]) -> bool {
        let Some([def]) = self.types.get(ty).map(Vec::as_slice) else {
            return false;
        };
        let Some(derives) = &def.derives else {
            return false;
        };
        if derives.contains(&s.name)
            || self.includes
            || self.traits.contains_key(ty)
            || self.renamed.contains(s.name)
        {
            return false;
        }
        let may_write = |t: &&str| mentions(t, ty) || (s.local && mentions(t, s.name));
        if self.macros.iter().any(may_write)
            || opaque.iter().any(may_write)
            || self.aliases.iter().any(|t| mentions(t, ty))
        {
            return false;
        }
        !self.impls.iter().any(|i| {
            let for_ty = mentions(i.ty, ty);
            let covers = i.of == Some(s.name)
                && (for_ty
                    || mentions(i.trait_text, ty)
                    || (s.local && i.generic)
                    // A macro, or `<A as B>::C`.
                    || i.ty.contains('!')
                    || i.ty.split_whitespace().any(|w| w == "as"));
            let known = i.of.map_or(true, |t| {
                is_derivable(t) || OTHER_TRAITS.contains(&t) || self.traits.contains_key(t)
            });
            covers || (for_ty && !(known && i.readable))
        })
    }
}

/// See [`Type::derives`].
fn derives<'a>(node: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let plain = matches!(node.kind(), "struct_item" | "enum_item" | "union_item")
        && node.child_by_field_name("type_parameters").is_none();
    if !plain || under_cfg(node, src) {
        return None;
    }
    let mut out = Vec::new();
    for a in attributes(node) {
        match attribute(a, src)? {
            "derive" => {
                let list = field_text(a.named_child(0)?, "arguments", src)?;
                let list = list.strip_prefix('(')?.strip_suffix(')')?;
                for path in list.split(',').filter(|p| !p.trim().is_empty()) {
                    let name = last(path);
                    if !is_derivable(name) && !matches!(name, "Serialize" | "Deserialize") {
                        return None;
                    }
                    out.push(name);
                }
            }
            "repr" | "non_exhaustive" | "serde" => {}
            _ if harmless(a, src) => {}
            _ => return None,
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- Removed impls

/// Methods that a type may have from a trait of `std` in the prelude, or one
/// often imported, whatever the merge says.
const STD_METHODS: [&str; 23] = [
    "borrow",
    "borrow_mut",
    "clamp",
    "clone",
    "clone_from",
    "clone_into",
    "cmp",
    "eq",
    "fmt",
    "ge",
    "gt",
    "hash",
    "into",
    "le",
    "lt",
    "max",
    "min",
    "ne",
    "partial_cmp",
    "to_owned",
    "to_string",
    "try_into",
    "type_id",
];

/// An `impl t for s` that one side removed.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Pair<'a> {
    t: &'a str,
    s: &'a str,
}

impl<'a> Pair<'a> {
    fn as_super(self) -> Super<'a> {
        Super {
            name: self.t,
            local: true,
        }
    }
}

/// Code that needs an `impl t for s`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Need<'a> {
    /// `s.go()`, with the name of the method.
    Method(&'a str),
    /// `w(S)`, with the name of the function.
    Bound(&'a str),
    /// `Box::new(S)` as a `Box<dyn T>`.
    Dyn,
}

/// How often each file has each need.
type Needs<'a> = BTreeMap<usize, BTreeMap<Need<'a>, usize>>;

fn count(needs: &Needs, file: usize, need: &Need) -> usize {
    let of_file = needs.get(&file);
    of_file.and_then(|n| n.get(need)).copied().unwrap_or(0)
}

/// Report the uses that one side added of an impl that the other removed.
/// `None` when a file can't be parsed again: it may hold anything.
fn removed_impls(files: &[RustFile], opaque: &[&str], out: &mut Vec<Finding>) -> Option<()> {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let mut pairs = lost_pairs(files, x);
        pairs.retain(|p| {
            let mut changed = files.iter().filter(|f| f.src[y] != f.src[BASE]);
            changed.any(|f| mentions(f.src[y], p.s))
        });
        if pairs.is_empty() {
            continue;
        }
        let (base, changed) = (Facts::read(files, BASE)?, Facts::read(files, x)?);
        pairs.retain(|p| {
            [&base, &changed].iter().all(|f| f.declares(*p))
                && changed.lacks(p.s, &p.as_super(), opaque)
                && !may_define(opaque, "trait", p.t)
                && !changed.may_newly_implement(*p, &base)
        });
        if pairs.is_empty() {
            continue;
        }
        let (other, merged) = (Facts::read(files, y)?, Facts::read(files, MERGED)?);
        for p in pairs {
            let clear = [&other, &merged].iter().all(|f| f.declares(p))
                && merged.lacks(p.s, &p.as_super(), opaque)
                && !merged.may_newly_implement(p, &base)
                && !merged.conditional_homes(p, files);
            if !clear || !sole_impl(files, &base, BASE, p)? || !sole_impl(files, &other, y, p)? {
                continue;
            }
            let found = needs(files, &merged, MERGED, p, true)?;
            if found.is_empty() {
                continue;
            }
            let now = needs(files, &other, y, p, true)?;
            let old = needs(files, &base, BASE, p, true)?;
            let mut new = Vec::new();
            for (file, uses) in &found {
                let f = files.get(*file)?;
                let added = |n: &&Need| {
                    count(&now, *file, n) > count(&old, *file, n)
                        && (**n != Need::Dyn || !rebound(f, &Ty::Named("Box", Vec::new())))
                };
                if let Some(need) = uses.keys().find(added) {
                    new.push(Finding {
                        path: f.path.map(str::to_string),
                        kind: FindingKind::MissingField,
                        symbol: p.t.to_string(),
                        side: Some(side),
                        message: removed_message(p, side, need),
                    });
                }
            }
            // Broken before the merge, or misread here.
            if !new.is_empty() && needs(files, &changed, x, p, false)?.is_empty() {
                out.extend(new);
            }
        }
    }
    Some(())
}

fn removed_message(Pair { t, s }: Pair, side: MergeSide, need: &Need) -> String {
    let what = match need {
        Need::Method(method) => format!("a call of `{method}` on a value of type `{s}`"),
        Need::Bound(function) => format!("a call of `{function}` with a value of type `{s}`"),
        Need::Dyn => format!("a `Box::new` of a value of type `{s}` as a `Box<dyn {t}>`"),
    };
    format!(
        "{} removed `impl {t} for {s}`, but {} added {what}, which needs it",
        side.name(),
        side.other().name(),
    )
}

/// The impls that version `v` has fewer of than base, by the texts alone.
fn lost_pairs<'a>(files: &[RustFile<'_, 'a>], v: usize) -> Vec<Pair<'a>> {
    let mut counts: BTreeMap<Pair, (usize, usize)> = BTreeMap::new();
    for f in files.iter().filter(|f| f.src[v] != f.src[BASE]) {
        impl_heads(f.src[BASE], |p| counts.entry(p).or_default().0 += 1);
        impl_heads(f.src[v], |p| counts.entry(p).or_default().1 += 1);
    }
    let lost = counts.into_iter().filter(|(_, (was, is))| is < was);
    lost.map(|(p, _)| p).collect()
}

/// Call `visit` with each `impl T for S` in a text, by the last names.
fn impl_heads<'a>(src: &'a str, mut visit: impl FnMut(Pair<'a>)) {
    /// Words to read of one; nothing without type parameters has more.
    const WORDS: usize = 16;
    let is_name = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_');
    for (i, word) in src.match_indices("impl") {
        let line = src[..i].rsplit('\n').next().unwrap_or_default();
        if line.contains("//") {
            continue;
        }
        let mut words = src[i + word.len()..].split_whitespace().take(WORDS);
        let mut t = "";
        while let Some(word) = words.next().filter(|w| !w.contains(['{', ';'])) {
            if word == "for" {
                let ty = words.next().unwrap_or_default();
                let ty = ty.split(['{', ';']).next().unwrap_or_default();
                let p = Pair { t, s: last(ty) };
                if is_name(p.t) && is_name(p.s) {
                    visit(p);
                }
                break;
            }
            t = last(word);
        }
    }
}

impl<'a> Facts<'a> {
    /// Whether both names of `p` are declared once and in a way we can use.
    fn declares(&self, p: Pair) -> bool {
        let plain = |types: &Vec<Type>| matches!(&types[..], [ty] if ty.derives.is_some());
        self.traits.get(p.t).is_some_and(|t| t.clear) && self.types.get(p.s).is_some_and(plain)
    }

    /// Whether the trait or the type may be compiled only sometimes.
    fn conditional_homes(&self, p: Pair, files: &[RustFile]) -> bool {
        let of_trait = self.traits.get(p.t).map(|t| &t.home);
        let of_type = self.types.get(p.s).and_then(|t| t.first());
        let homes = [of_trait, of_type.map(|t| &t.home)];
        let sure = |home: &Home| files.get(home.file).is_some_and(|f| !self.cfg_file(f));
        !homes.into_iter().all(|home| home.is_some_and(sure))
    }

    /// Whether the type may fall under an `impl<X: Marker> T for X` that we
    /// can't see, by something that `base` doesn't have.
    fn may_newly_implement(&self, p: Pair, base: &Self) -> bool {
        let derives = |f: &Self| -> BTreeSet<&'a str> {
            let types = f.types.get(p.s).into_iter().flatten();
            types
                .flat_map(|t| t.derives.iter().flatten().copied())
                .collect()
        };
        let is_old = |i: &Impl| {
            let mut old = base.impls.iter();
            old.any(|b| (b.trait_text, b.ty) == (i.trait_text, i.ty))
        };
        !derives(self).is_subset(&derives(base))
            || self.macros.iter().any(|m| !base.macros.contains(m))
            || self
                .impls
                .iter()
                .any(|i| i.of.is_some() && (i.generic || mentions(i.ty, p.s)) && !is_old(i))
    }

    /// Whether the type has a trait that may give it any method: one that is
    /// not in the merge's files, `Deref` included.
    fn has_foreign_trait(&self, s: &str) -> bool {
        let foreign = |t: &str| !is_derivable(t) && !self.traits.contains_key(t);
        let mut impls = self.impls.iter();
        impls.any(|i| mentions(i.ty, s) && i.of.is_some_and(foreign))
    }
}

/// What the paths of one version of a file lead to.
struct Paths<'n, 'a> {
    v: usize,
    file: usize,
    src: &'a str,
    names: &'n Names<'a>,
}

impl<'a> Paths<'_, 'a> {
    /// Whether the path `written` at `node` surely leads to the item `name`.
    fn lead<D: Versions<'a>>(
        &self,
        to: &Resolver<'_, '_, 'a, D>,
        node: Node,
        written: &'a str,
        name: &str,
    ) -> bool {
        let Some((scope, nested)) = scope(node, self.src) else {
            return false;
        };
        let at = At {
            v: self.v,
            file: self.file,
            names: self.names,
            scope,
            nested,
        };
        last(written) == name && to.resolve(&segments(written), &at) == Some(name)
    }
}

/// The names of a file for paths to a trait or a function, and for paths to the
/// type `s`, whose own item is left out: nothing would resolve to it.
fn names_for<'a>(tree: &tree_sitter::Tree, src: &'a str, s: &str) -> (Names<'a>, Names<'a>) {
    let (mut of_trait, mut of_type) = (Names::new(Target::Trait), Names::new(Target::Enum));
    walk(tree, |node| {
        of_trait.add(node, src);
        let own = matches!(node.kind(), "struct_item" | "union_item")
            && name(node, "name", src) == Some(s);
        if !own {
            of_type.add(node, src);
        }
    });
    (of_trait, of_type)
}

/// The type of `p` as the only item of a [`Resolver`].
fn only_type<'a>(facts: &Facts<'a>, p: Pair<'a>) -> BTreeMap<&'a str, Declared<'a>> {
    let types = facts.types.get(p.s).into_iter().flatten();
    let declared = |t: &Type<'a>| Declared {
        home: Home {
            file: t.home.file,
            scope: t.home.scope.clone(),
        },
        clear: true,
    };
    types.map(|t| (p.s, declared(t))).collect()
}

/// Whether version `v` has one impl of the pair, which is always compiled and
/// surely of this trait for this type. `None` when a file can't be parsed again.
fn sole_impl<'a>(
    files: &[RustFile<'_, 'a>],
    facts: &Facts<'a>,
    v: usize,
    p: Pair<'a>,
) -> Option<bool> {
    let types = only_type(facts, p);
    let to_type = Resolver::new(files, &types);
    let to_trait = Resolver::new(files, &facts.traits);
    let (mut all, mut sure) = (0, 0);
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !mentions(src, p.t) || !mentions(src, p.s) {
            continue;
        }
        let tree = f.trees[v].get()?;
        let mut impls = Vec::new();
        walk(&tree, |node| {
            if node.kind() == "impl_item"
                && field_text(node, "trait", src).map(last) == Some(p.t)
                && field_text(node, "type", src).map(last) == Some(p.s)
            {
                impls.push(node);
            }
        });
        if impls.is_empty() {
            continue;
        }
        all += impls.len();
        let (of_trait, of_type) = names_for(&tree, src, p.s);
        let paths = |names| Paths {
            v,
            file,
            src,
            names,
        };
        let is_sure = |node: &&Node| {
            let written = |field| field_text(**node, field, src).unwrap_or_default();
            candidate(**node, src, file, p.t).is_some()
                && readable(**node, src)
                && !children(**node).iter().any(|n| n.kind() == "!")
                && !facts.cfg_file(f)
                && paths(&of_trait).lead(&to_trait, **node, written("trait"), p.t)
                && paths(&of_type).lead(&to_type, **node, written("type"), p.s)
        };
        sure += impls.iter().filter(is_sure).count();
    }
    Some(all == 1 && sure == 1)
}

/// What one version of the merge's files says of a pair's trait, its type and
/// the functions that take the trait.
#[derive(Default)]
struct Code<'a> {
    /// The methods of the trait.
    methods: BTreeSet<&'a str>,
    /// The functions that the type itself or another trait has.
    hidden: BTreeSet<&'a str>,
    /// The type may have any method besides these.
    any_method: bool,
    /// The type is a unit struct, or a tuple struct.
    unit: bool,
    tuple: bool,
    /// The functions outside of impls and traits by name; clear when it is the
    /// only one and always compiled.
    functions: BTreeMap<&'a str, Declared<'a>>,
    /// Whether each parameter of these is `impl T`.
    takes: BTreeMap<&'a str, Vec<Vec<bool>>>,
}

impl<'a> Code<'a> {
    /// See [`needs`] for `sure`.
    fn read(
        files: &[RustFile<'_, 'a>],
        facts: &Facts<'a>,
        v: usize,
        p: Pair<'a>,
        sure: bool,
    ) -> Option<Self> {
        let mut out = Code {
            any_method: facts.has_foreign_trait(p.s),
            ..Code::default()
        };
        let to_trait = Resolver::new(files, &facts.traits);
        for (file, f) in files.iter().enumerate() {
            let src = f.src[v];
            let tree = f.trees[v].get()?;
            let mut names = Names::new(Target::Trait);
            let mut functions = Vec::new();
            walk(&tree, |node| {
                names.add(node, src);
                match node.kind() {
                    "trait_item" => {
                        out.add_members(node, src, name(node, "name", src) == Some(p.t))
                    }
                    "impl_item" if node.child_by_field_name("trait").is_none() => {
                        if field_text(node, "type", src).is_some_and(|ty| mentions(ty, p.s)) {
                            out.add_members(node, src, false);
                        }
                    }
                    "struct_item" if name(node, "name", src) == Some(p.s) => {
                        let body = node.child_by_field_name("body").map(|b| b.kind());
                        out.unit |= body.is_none();
                        out.tuple |= body == Some("ordered_field_declaration_list");
                    }
                    "function_item" | "function_signature_item" if !is_member(node) => {
                        functions.push(node);
                    }
                    _ => {}
                }
            });
            let paths = Paths {
                v,
                file,
                src,
                names: &names,
            };
            for node in functions {
                let Some(own) = name(node, "name", src) else {
                    continue;
                };
                let is_trait = |ty: Node| {
                    let written = text(ty, src).unwrap_or_default();
                    is_path(ty)
                        && if sure {
                            paths.lead(&to_trait, node, written, p.t)
                        } else {
                            last(written) == p.t
                        }
                };
                let takes = |n: &Node| {
                    let ty = n.child_by_field_name("type");
                    let ty = ty.filter(|ty| ty.kind() == "abstract_type");
                    ty.and_then(|ty| ty.child_by_field_name("trait"))
                        .is_some_and(is_trait)
                };
                let list = node.child_by_field_name("parameters").map(children);
                let mut list = list.unwrap_or_default();
                list.retain(Node::is_named);
                let (scope, nested) = scope(node, src).unwrap_or((Vec::new(), true));
                let clear = !nested
                    && node.kind() == "function_item"
                    && list.iter().all(|n| n.kind() == "parameter")
                    && !facts.cfg_file(f)
                    && !conditional(node, src);
                let takes = list.iter().map(takes).collect();
                out.takes.entry(own).or_default().push(takes);
                let home = Home { file, scope };
                out.functions
                    .entry(own)
                    .and_modify(|d| d.clear = false)
                    .or_insert(Declared { home, clear });
            }
        }
        Some(out)
    }

    /// Add what a trait or an impl defines.
    fn add_members(&mut self, item: Node, src: &'a str, wanted: bool) {
        let body = item.child_by_field_name("body").map(children);
        for n in body.unwrap_or_default() {
            match n.kind() {
                "function_item" | "function_signature_item" => {
                    let Some(name) = name(n, "name", src) else {
                        continue;
                    };
                    if !wanted {
                        self.hidden.insert(name);
                    } else if shape(n).is_some_and(|s| s.has_self) {
                        self.methods.insert(name);
                    }
                }
                "{" | "}" | "attribute_item" | "type_item" | "associated_type" | "const_item" => {}
                _ => self.any_method = true,
            }
        }
    }

    /// Whether a call of `method` on the type can only be the trait's.
    fn only_of_trait(&self, method: &str) -> bool {
        !self.any_method && !self.hidden.contains(method) && !STD_METHODS.contains(&method)
    }
}

/// Every use of the pair's impl in version `v`. When `sure`, only those that
/// can't compile without it; otherwise also what looks like one by the last
/// names alone. `None` when a file can't be parsed again.
fn needs<'a>(
    files: &[RustFile<'_, 'a>],
    facts: &Facts<'a>,
    v: usize,
    p: Pair<'a>,
    sure: bool,
) -> Option<Needs<'a>> {
    let mut out = Needs::new();
    let code = Code::read(files, facts, v, p, sure)?;
    let types = only_type(facts, p);
    let to_type = Resolver::new(files, &types);
    let to_trait = Resolver::new(files, &facts.traits);
    let to_function = Resolver::new(files, &code.functions);
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !mentions(src, p.s) || (sure && facts.cfg_file(f)) {
            continue;
        }
        let tree = f.trees[v].get()?;
        let mut calls = Vec::new();
        // Functions and constants, which a value may be instead.
        let mut values = BTreeSet::new();
        walk(&tree, |node| match node.kind() {
            "call_expression" => calls.push(node),
            "function_item"
            | "function_signature_item"
            | "const_item"
            | "static_item"
            | "const_parameter" => {
                let kind = node.kind();
                values.extend(name(node, "name", src).map(|n| (n, kind.starts_with("function"))));
            }
            _ => {}
        });
        if calls.is_empty() {
            continue;
        }
        let (of_trait, of_type) = names_for(&tree, src, p.s);
        let paths = |names| Paths {
            v,
            file,
            src,
            names,
        };
        let is_type = |node: Node| {
            let written = text(node, src).unwrap_or_default();
            if sure {
                paths(&of_type).lead(&to_type, node, written, p.s)
            } else {
                last(written) == p.s
            }
        };
        let is_trait = |node: Node| {
            let written = text(node, src).unwrap_or_default();
            if sure {
                paths(&of_trait).lead(&to_trait, node, written, p.t)
            } else {
                last(written) == p.t
            }
        };
        let named = |n: &str, is_function| values.contains(&(n, is_function));
        let hidden_value = sure && (named(p.s, true) || named(p.s, false));
        // `S` or `S(..)`.
        let is_value = |node: Node| {
            let path = match node.kind() {
                "call_expression" if code.tuple => node.child_by_field_name("function"),
                _ if code.unit => Some(node),
                _ => None,
            };
            let path = path.filter(|n| matches!(n.kind(), "identifier" | "scoped_identifier"));
            !hidden_value && path.is_some_and(is_type)
        };
        let need = |call: Node| -> Option<Need<'a>> {
            let callee = call.child_by_field_name("function")?;
            let function = function_around(call)?;
            if callee.kind() == "field_expression" {
                let method = name(callee, "field", src)?;
                let receiver = callee.child_by_field_name("value")?;
                let receiver = Some(receiver).filter(|r| r.kind() == "identifier")?;
                let receiver = plain_text(receiver, src)?;
                let ty = parameter_type(function, receiver, src)?;
                let clear = !sure
                    || code.only_of_trait(method)
                        && paths(&of_trait).lead(&to_trait, call, p.t, p.t)
                        && !rebinds(function.child_by_field_name("body")?, receiver, src);
                let found = code.methods.contains(method) && is_type(ty) && clear;
                return found.then_some(Need::Method(method));
            }
            if !matches!(callee.kind(), "identifier" | "scoped_identifier") {
                return None;
            }
            let written = text(callee, src)?;
            let mut args = children(call.child_by_field_name("arguments")?);
            args.retain(Node::is_named);
            if is_box_new(written) {
                let [value] = args[..] else { return None };
                let returned = boxed_trait(function.child_by_field_name("return_type")?, src)?;
                let found = is_value(value) && is_trait(returned) && is_result(call, function);
                return found.then_some(Need::Dyn);
            }
            let (own, takes) = code.takes.get_key_value(last(written))?;
            let fits = |takes: &Vec<bool>| {
                let mut both = takes.iter().zip(&args);
                takes.len() == args.len() && both.any(|(takes, arg)| *takes && is_value(*arg))
            };
            let clear = !sure
                || code.functions.get(own).is_some_and(|d| d.clear)
                    && paths(&of_trait).lead(&to_function, call, written, own)
                    && !named(own, false)
                    && (callee.kind() != "identifier" || only_called(function, own, src));
            (takes.iter().any(fits) && clear).then_some(Need::Bound(own))
        };
        let mut found: BTreeMap<Need, usize> = BTreeMap::new();
        for call in calls {
            if let Some(need) = need(call).filter(|_| !sure || !conditional(call, src)) {
                *found.entry(need).or_insert(0) += 1;
            }
        }
        if !found.is_empty() {
            out.insert(file, found);
        }
    }
    Some(out)
}

/// Whether a function is an item of an impl or a trait.
fn is_member(function: Node) -> bool {
    let list = function.parent();
    list.and_then(|n| n.parent())
        .is_some_and(|n| matches!(n.kind(), "impl_item" | "trait_item"))
}

/// Whether a type is only a path, without generic arguments.
fn is_path(ty: Node) -> bool {
    matches!(ty.kind(), "type_identifier" | "scoped_type_identifier")
}

/// The text of an identifier without its `r#`.
fn plain_text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    segments(text(n, src)?).pop()
}

/// The nearest function around `node`.
fn function_around(node: Node) -> Option<Node> {
    std::iter::successors(node.parent(), Node::parent).find(|n| n.kind() == "function_item")
}

/// `S` in `s: S`, `s: &S` or `s: &mut S`, for the only parameter `s`.
fn parameter_type<'t>(function: Node<'t>, s: &str, src: &str) -> Option<Node<'t>> {
    let mut list = children(function.child_by_field_name("parameters")?);
    list.retain(|n| {
        let pattern = n.child_by_field_name("pattern");
        n.kind() == "parameter"
            && pattern.is_some_and(|p| p.kind() == "identifier" && plain_text(p, src) == Some(s))
    });
    let [parameter] = list[..] else {
        return None;
    };
    // `#[cfg(..)] s: S`.
    if parameter
        .prev_sibling()
        .is_some_and(|n| n.kind() == "attribute_item")
    {
        return None;
    }
    let mut ty = parameter.child_by_field_name("type")?;
    if ty.kind() == "reference_type" {
        ty = ty.child_by_field_name("type")?;
    }
    is_path(ty).then_some(ty)
}

/// Whether something in `body` may bind `s` again: it is anywhere but where
/// only a value can be.
fn rebinds(body: Node, s: &str, src: &str) -> bool {
    let mut todo = vec![body];
    while let Some(n) = todo.pop() {
        let is_name = matches!(n.kind(), "identifier" | "shorthand_field_identifier");
        if is_name && plain_text(n, src) == Some(s) && !is_expression(n, src) {
            return true;
        }
        todo.extend(children(n));
    }
    false
}

/// Whether an identifier is surely no pattern.
fn is_expression(identifier: Node, src: &str) -> bool {
    let Some(parent) = identifier.parent() else {
        return false;
    };
    match parent.kind() {
        "arguments"
        | "await_expression"
        | "binary_expression"
        | "block"
        | "field_expression"
        | "match_expression"
        | "parenthesized_expression"
        | "reference_expression"
        | "return_expression"
        | "try_expression"
        | "unary_expression" => true,
        "let_declaration" => parent.child_by_field_name("value") == Some(identifier),
        "token_tree" => std::iter::successors(Some(parent), Node::parent)
            .find(|n| n.kind() == "macro_invocation")
            .and_then(|m| field_text(m, "macro", src))
            .is_some_and(|m| VALUE_MACROS.contains(&last(m))),
        _ => false,
    }
}

/// Whether `function` has the name `w` only where it is called.
fn only_called(function: Node, w: &str, src: &str) -> bool {
    let mut todo = vec![function];
    while let Some(n) = todo.pop() {
        let is_name = matches!(n.kind(), "identifier" | "shorthand_field_identifier");
        if is_name && plain_text(n, src) == Some(w) {
            let call = n.parent().filter(|c| c.kind() == "call_expression");
            if call.and_then(|c| c.child_by_field_name("function")) != Some(n) {
                return false;
            }
        }
        todo.extend(children(n));
    }
    true
}

/// Whether a path is `Box::new`.
fn is_box_new(path: &str) -> bool {
    matches!(segments(path)[..], ["Box", "new"])
}

/// `T` in the type `Box<dyn T>`.
fn boxed_trait<'t>(ty: Node<'t>, src: &str) -> Option<Node<'t>> {
    if ty.kind() != "generic_type" || field_text(ty, "type", src) != Some("Box") {
        return None;
    }
    let mut args = children(ty.child_by_field_name("type_arguments")?);
    args.retain(Node::is_named);
    let [arg] = args[..] else {
        return None;
    };
    let of = Some(arg).filter(|a| a.kind() == "dynamic_type")?;
    of.child_by_field_name("trait").filter(|t| is_path(*t))
}

/// Whether `function` surely gives back the value of `call`: it is its last
/// expression, or in a `return` of its own.
fn is_result(call: Node, function: Node) -> bool {
    let Some(parent) = call.parent() else {
        return false;
    };
    if parent.kind() == "return_expression" {
        return std::iter::successors(Some(parent), Node::parent)
            .take_while(|n| *n != function)
            .all(|n| !matches!(n.kind(), "closure_expression" | "async_block" | "gen_block"));
    }
    function.child_by_field_name("body") == Some(parent)
        && children(parent).into_iter().rfind(Node::is_named) == Some(call)
}

/// Whether an attribute on `node` or on something around it may take it out or
/// change it.
fn conditional(node: Node, src: &str) -> bool {
    let changes = |a: &Node| !harmless(*a, src) && attribute(*a, src) != Some("test");
    let is_attribute = |n: &Node| n.kind() == "attribute_item";
    under_cfg(node, src)
        || std::iter::successors(Some(node), Node::parent).any(|n| {
            // A match arm and a field of a literal hold their own.
            let mut cursor = n.walk();
            let mut own = n
                .children(&mut cursor)
                .take_while(|c| c.is_extra() || is_attribute(c))
                .filter(is_attribute);
            attributes(n).iter().any(changes)
                || (n.kind() != "source_file" && own.any(|a| changes(&a)))
        })
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    const A: &str = "pub trait T {\n    fn go(&self) {}\n}\n\npub struct S;\n\nimpl T for S {}\n";
    const USE: &str = "use crate::a::{S, T};\n\npub fn y(s: S) {\n    s.go()\n}\n";

    /// The most bytes parsed again and the number of findings, when ours changes
    /// `src/a.rs` from [`A`] to `ours` and theirs adds `user` as `src/b.rs`.
    fn cost(ours: &str, user: &str) -> (usize, usize) {
        let version = |path, base, ours, theirs, merged| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        let files = [
            version("src/a.rs", A, ours, A, ours),
            version("src/b.rs", "", "", user, user),
        ]
        .map(|f| analyze_file(&f, false).unwrap());
        let files: Vec<RustFile> = files.iter().map(|f| RustFile::new(f).unwrap()).collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| {
            removed_impls(&files, &[], &mut out).unwrap();
        });
        (peak, out.len())
    }

    #[test]
    fn nothing_is_parsed_unless_an_impl_is_gone_and_its_type_is_named() {
        let removed = A.replace("impl T for S {}\n", "");
        for (name, ours, user) in [
            ("unchanged", A.to_string(), USE),
            ("unrelated edit", format!("{A}\nfn f() {{}}\n"), USE),
            (
                "added impl",
                format!("{A}\nstruct R;\n\nimpl T for R {{}}\n"),
                USE,
            ),
            (
                "body",
                A.replace("S {}", "S {\n    fn go(&self) {}\n}"),
                USE,
            ),
            ("type not named", removed.clone(), "fn y() {}\n"),
        ] {
            assert_eq!(cost(&ours, user), (0, 0), "{name}");
        }
        let (peak, found) = cost(&removed, USE);
        assert!(peak > 0);
        assert_eq!(found, 1);
    }

    #[test]
    fn the_impls_of_a_text() {
        for (text, want) in [
            ("impl T for S {}", vec![("T", "S")]),
            ("unsafe impl a::T<u8> for b::r#S{}", vec![]),
            ("unsafe impl a::T for b::r#S{}", vec![("T", "S")]),
            ("impl T\n    for S\n{\n}", vec![("T", "S")]),
            ("impl<X> T for S<X> {}", vec![]),
            ("impl S { fn f() { for x in y {} } }", vec![]),
            ("// impl T for S", vec![]),
            ("impl T for", vec![]),
            ("impl for S", vec![]),
            ("é impl T for É {}", vec![("T", "É")]),
            ("simple", vec![]),
        ] {
            let mut found = Vec::new();
            impl_heads(text, |p| found.push((p.t, p.s)));
            assert_eq!(found, want, "{text}");
        }
    }
}
