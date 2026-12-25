//! Part of check 5, [`FindingKind::MissingField`]: one side adds a required
//! item to a Rust trait, the other adds an `impl` of that trait written for
//! the old items. Git merges this cleanly, but the result does not compile
//! (`E0046`, not all trait items implemented). The same goes for a trait method
//! whose number of parameters one side changes (`E0050`), or whose `self` it
//! removes (`E0185`) or adds (`E0186`), and an `impl` written for the old form;
//! and for a method whose `&self` one side turns into `&mut self` or
//! `self: Box<Self>`, or whose return type or a parameter's type it changes (all
//! `E0053`), and an `impl` with the old one.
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
//! Still missed: a method with other generics; any other typed `self`
//! (`self: Rc<Self>`, `self: Arc<Self>`, `self: Pin<&mut Self>`, `self: &Self`)
//! against another form; the return type of an `async fn`; parameter types in a generic
//! trait or without a name; a return or parameter type not listed above or with
//! a name bound again; methods under attributes this module doesn't know
//! (`#[instrument]`); a `crate::` path in a file outside a `src` directory,
//! whose crate root is unknown; and impls in files outside the merge.
//!
//! # Cost
//!
//! One walk of each version whose text has the word `trait`. Impls are only
//! looked for when a trait requires more, or has a method of another shape,
//! `self`, return type or parameter type, on one side, and in the merged text
//! first. The merged files of the trait and the impl are walked once more, for
//! names bound again, only when a return or parameter type or a
//! `self: Box<Self>` is about to be reported.

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
};
use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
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
/// type or parameter type, on one side.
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
}

impl<'a> Versions<'a> for Trait<'a> {
    fn home(&self, v: usize) -> &Home<'a> {
        &self.defs[v].home
    }
}

/// The traits that every version defines once, in the same file, and that
/// require a new item, or have a method of another shape, `self`, return type or
/// parameter type, on one side.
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
        if added.iter().all(BTreeSet::is_empty)
            && reshaped.iter().all(BTreeMap::is_empty)
            && resigned.iter().all(BTreeSet::is_empty)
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
                if let Some((name, fault)) = self.fault(node, v, file, &names) {
                    if !fault.is_empty() {
                        bad(file, name, node, &fault);
                    }
                }
            }
        }
        Some(())
    }

    /// The trait an impl is of and how it doesn't fit it; `None` for an impl to
    /// leave out.
    fn fault(
        &self,
        node: Node,
        v: usize,
        file: usize,
        names: &Names<'a>,
    ) -> Option<(&'a str, Fault<'a>)> {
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
        if children(node).iter().any(|n| n.kind() == "!") || !readable(node, src) {
            return None;
        }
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
        Some((name, fault))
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
