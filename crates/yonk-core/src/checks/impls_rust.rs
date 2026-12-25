//! Part of check 5, [`FindingKind::MissingField`]: one side adds a required
//! item to a Rust trait, the other adds an `impl` of that trait written for
//! the old items. Git merges this cleanly, but the result does not compile
//! (`E0046`, not all trait items implemented). The same goes for a trait method
//! whose number of parameters one side changes (`E0050`), or whose `self` it
//! removes (`E0185`) or adds (`E0186`), and an `impl` written for the old form.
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
//! - a trait name defined twice in the merge's files, or a path that does not
//!   lead to the trait through the file's own modules or one `use`. Re-exports
//!   and globs other than `use super::*` are not followed;
//! - negative impls, and every file of a merge that uses specialization.
//!
//! Still missed: a method with as many parameters as before but other types,
//! `&self` against `&mut self`, another return type or other generics; methods
//! under attributes this module doesn't know (`#[instrument]`); and impls in
//! files outside the merge.
//!
//! # Cost
//!
//! One walk of each version whose text has the word `trait`. Impls are only
//! looked for when a trait requires more, or has a method of another shape, on
//! one side, and in the merged text first.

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
    });
    if read.is_none() {
        return;
    }
    for v in [BASE, OURS, THEIRS] {
        if broken.is_empty() {
            return;
        }
        // Broken before the merge. A misshapen method says nothing about the
        // items an impl lacks.
        let read = merge.bad_impls(v, |_, name, _, fault| {
            let all = !fault.missing.is_empty();
            broken.retain(|r| r.name != name || !all && r.part == Part::Missing);
        });
        if read.is_none() {
            return;
        }
    }
    out.extend(broken.into_iter().map(|r| r.finding));
}

/// What a finding is about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Missing,
    Shape,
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

/// `impl I for T`, on one line.
fn header(node: Node, src: &str) -> Option<String> {
    let part = |field| {
        let words: Vec<&str> = field_text(node, field, src)?.split_whitespace().collect();
        Some(words.join(" "))
    };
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
            // `self: Box<Self>`
            "parameter"
                if n.child_by_field_name("pattern")
                    .is_some_and(|p| p.kind() == "self") =>
            {
                out.has_self = true;
            }
            _ => out.params += 1,
        }
    }
    Some(out)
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
    methods: Methods<'a, Shape>,
}

impl Def<'_> {
    fn shape(&self, method: &str) -> Option<Shape> {
        *self.methods.get(method)?
    }
}

/// A trait that requires more, or has a method of another shape, on one side.
struct Trait<'a> {
    defs: [Def<'a>; 4],
    /// The items only ours, and only theirs, made required and the merge
    /// requires too.
    added: [BTreeSet<Item<'a>>; 2],
    /// The methods only ours, and only theirs, gave another shape that the
    /// merge has too, with their old shape.
    reshaped: [BTreeMap<&'a str, Shape>; 2],
}

impl<'a> Versions<'a> for Trait<'a> {
    fn home(&self, v: usize) -> &Home<'a> {
        &self.defs[v].home
    }
}

/// The traits that every version defines once, in the same file, and that
/// require a new item, or have a method of another shape, on one side.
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
        if added.iter().all(BTreeSet::is_empty) && reshaped.iter().all(BTreeMap::is_empty) {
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
        let method = matches!(n.kind(), "function_signature_item" | "function_item");
        if kind.is_some() || method {
            let name = name(n, "name", src)?;
            let clear = clear && !on_self();
            if let Some(kind) = kind.filter(|_| clear) {
                required.insert((kind, name));
            }
            if method {
                let shape = if clear { shape(n) } else { None };
                add_method(&mut methods, name, shape);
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
                    if !fault.missing.is_empty() || !fault.misshapen.is_empty() {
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
        let misshapen = provided.methods.iter().filter_map(|(&name, method)| {
            let (found, line) = (*method)?;
            let wanted = def.shape(name)?;
            (found != wanted).then_some(Misshapen {
                name,
                wanted,
                found,
                line,
            })
        });
        let fault = Fault {
            missing: def.required.difference(&provided.items).copied().collect(),
            misshapen: misshapen.collect(),
        };
        Some((name, fault))
    }
}

/// What an impl's body defines.
struct Provided<'a> {
    /// Every item, `#[cfg]` ones included.
    items: BTreeSet<Item<'a>>,
    /// The shape of each method and the 1-based line of its name.
    methods: Methods<'a, (Shape, usize)>,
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
            let shape = if clear { shape(n) } else { None };
            let line = id.start_position().row + 1;
            add_method(&mut methods, name, shape.map(|s| (s, line)));
        }
        items.insert((kind, name));
        clear = true;
    }
    Some(Provided { items, methods })
}
