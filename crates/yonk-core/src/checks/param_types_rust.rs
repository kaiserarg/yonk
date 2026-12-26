//! Part of [`FindingKind::ArityMismatch`]: one side changes the type of a Rust
//! function's parameter (`n: u32` to `n: &str`), and the other adds a call
//! that passes a value of the old type (`f(1)`). The number of parameters
//! stays the same. Git merges both cleanly, and the result does not compile.
//!
//! # What counts
//!
//! A free function is followed when every version of the merge defines it once,
//! in the same place, only one side changed the types of its parameters, not
//! their number, and the merge kept that. These types are known:
//!
//! - numbers, `bool`, `char`, `&str` and `String`;
//! - `Option<..>`, `Result<..>`, `Vec<..>` and `Box<..>`;
//! - any other reference: it takes no value that is written without `&`, but
//!   it may take a string (`&Alias`), unless it is to a primitive type or a
//!   `String`;
//! - a struct declared beside the function, in the same file and module.
//!
//! A function in a plain `impl K` is followed the same way when `K` is a
//! struct, enum or union without type parameters, declared beside the `impl`:
//!
//! - an associated function, by the path of its type: `crate::a::K::new(1)`,
//!   or `K::new(1)` where `K` is imported or declared;
//! - a method, on a parameter whose written type is exactly what the method
//!   takes: `k: &K` for `&self`, `k: &mut K` for `&mut self` and `k: K` for
//!   `self`. Rust then tries the type's own method before any trait's. `k: K`
//!   for `&self` counts too when no text of the merge may implement a trait
//!   for `K` and it derives only [`BY_REF_DERIVES`]: a trait's method that
//!   takes `self` by value would come first.
//!
//! An argument proves its type when it is a number, string, `char` or `bool`
//! literal, a struct literal (`T { .. }`), or the name of a unit struct (`T`);
//! also in parentheses, and a number after `-`. A call is wrong when such an
//! argument fits the old type of its parameter and can't fit the new one. A
//! number without a suffix fits every type of its family: integer or float.
//!
//! A file is reported once per function, when the other side added such a call
//! to it and the merged text has one. The side that changed the type must have
//! none at all: otherwise it was broken before the merge, or misread here. The
//! path of the function or struct may start with a module the file imports
//! (`use crate::a; a::f(1)`). So may the path of a type.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a parameter whose old or new type is any other: a type parameter, also
//!   inside a type (`&T`, `Option<T>`), `impl Trait`, `dyn Trait`, an alias, an
//!   enum, a path (`std::string::String`);
//! - a type whose name the file declares or imports itself, or may import with
//!   a glob next to the function; a struct whose name the file has twice;
//! - `&x`, a variable, a call, a block, a macro, `b"x"` and `c"x"`; a negative
//!   number for an unsigned type, and whether a number is in range;
//! - a function, struct or module under `#[cfg]` or an attribute not known to
//!   leave it alone, a parameter list with any attribute, any `#[path]` in the
//!   merge, and a function whose file may not be its module (`a.rs` beside
//!   `a/mod.rs`, or an inline `mod a { .. }` in another file);
//! - a call under such an attribute (`#[test]` and `#[cfg(test)]` are fine) or
//!   with one on an argument, and one in a file or item that gives a name in it
//!   another meaning;
//! - a method or associated function when a file of the merge names both its
//!   type and `Deref`, when a trait, a trait's `impl` or a macro has a function
//!   of that name or an enum such a variant, when its `impl` or type has an
//!   attribute as above, when it takes `self: T`, and when a side changed how
//!   it takes `self`.
//!
//! Known misses:
//!
//! - `self.f(1)`, `Self::new(1)`, `<K>::new(1)`, and a method called by its
//!   path (`K::f(&k, 1)`);
//! - a method called on anything but a parameter (a `let`, a closure's
//!   parameter, a field, a call), or on one that the function binds again or
//!   uses in a macro;
//! - `k: &K` for `self`, and `k: K` or `k: &mut K` where the method takes
//!   another form of it, other than the one above;
//! - a function of a generic type, or of an `impl` in another file or module
//!   than its type, and a type reached by `super::*`;
//! - any call in the arguments of a macro;
//! - `T(1)`, `None`, `Some(1)`, and tuple, array and pointer types;
//! - a struct declared elsewhere than the function, and its bare name in a
//!   child module with `use super::*`;
//! - an import of the function itself with `as`, any import inside a function,
//!   a glob import other than `super::*`, and a re-export.
//!
//! A type that a macro declares is not seen, and neither is a trait or a `Deref`
//! in a file outside the merge.
//!
//! # Cost
//!
//! One text scan for `fn` in the changed files. Only when a side changed the
//! type of a parameter, and not the number of them: one walk of each version of
//! its file, then of the merged files with that name, and then, only if one has
//! such a call, of the other versions. For a method, also a text scan of the
//! merge for its type.

use super::paths_rust::{
    children, may_define, name, scope, segments, text, At, Home, Names, Resolver, RustFile,
    Target as Strict, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS,
    THEIRS,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::Node;

/// Attributes that change neither whether a function exists nor what it is.
const HARMLESS: &[&str] = &[
    "allow",
    "cold",
    "deny",
    "deprecated",
    "doc",
    "expect",
    "forbid",
    "inline",
    "must_use",
    "no_mangle",
    "target_feature",
    "tracing::instrument",
    "track_caller",
    "warn",
];

/// More of them, for a struct.
const HARMLESS_ON_TYPES: &[&str] = &["derive", "non_exhaustive", "repr", "serde"];

/// Derived traits without a method that takes `self` by value (`Ord::max`).
const BY_REF_DERIVES: &[&str] = &[
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Eq",
    "Hash",
    "PartialEq",
    "PartialOrd",
];

const INTEGERS: &[&str] = &[
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
];
const FLOATS: &[&str] = &["f32", "f64"];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let names: Vec<HashSet<&str>> = rust().map(|f| candidates(&f.src)).collect();
    if names.iter().all(HashSet::is_empty) {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    if files.iter().any(|f| f.src.iter().any(|s| moves_modules(s))) {
        return;
    }
    // `None`: a file can't be parsed again, so its calls are unknown.
    if let Some(found) = findings(&files, &names, opaque) {
        out.extend(found);
    }
}

fn findings(files: &[RustFile], names: &[HashSet<&str>], opaque: &[&str]) -> Option<Vec<Finding>> {
    let mut targets = changed(files, names, opaque)?;
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let any = |c: &Counts| c.iter().flatten().any(|&n| n > 0);
    // The targets' names that may also be a trait's or a variant's.
    let mut in_traits = HashSet::new();
    let mut merged = wrong_calls(files, &targets, MERGED, &mut in_traits)?;
    let mut called = merged.iter().map(any);
    targets.retain(|_| called.next().unwrap_or(false));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    merged.retain(any);
    let base = wrong_calls(files, &targets, BASE, &mut in_traits)?;
    let ours = wrong_calls(files, &targets, OURS, &mut in_traits)?;
    let theirs = wrong_calls(files, &targets, THEIRS, &mut in_traits)?;

    let mut out = Vec::new();
    let counts = merged.iter().zip(&base).zip(ours.iter().zip(&theirs));
    for (t, ((merged, base), (ours, theirs))) in targets.iter().zip(counts) {
        let (side, other) = match t.side {
            MergeSide::Ours => (ours, theirs),
            MergeSide::Theirs => (theirs, ours),
        };
        if any(side) {
            continue; // Broken before the merge.
        }
        if t.owner.is_some() && in_traits.contains(t.name) {
            continue; // The call may be of the trait's.
        }
        let counts = merged.iter().zip(other.iter().zip(base));
        for (f, (merged, (other, base))) in files.iter().zip(counts) {
            // By parameter; the first one is enough.
            let mut counts = merged.iter().zip(other.iter().zip(base));
            let wrong = counts.position(|(&merged, (other, base))| merged > 0 && other > base);
            if let Some(message) = wrong.and_then(|i| message(t, i)) {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::ArityMismatch,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message,
                });
            }
        }
    }
    Some(out)
}

/// The message for a call that doesn't fit parameter `i` (from 0) of `t`.
fn message(t: &Target, i: usize) -> Option<String> {
    let one_line = |p: &Param| p.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let old = one_line(t.old.get(i)?);
    let new = one_line(t.new.get(i)?);
    Some(format!(
        "{} changed the type of parameter {} of `{}` from `{old}` to `{new}`, but {} added a \
         call that passes a `{old}`",
        t.side.name(),
        i + 1,
        t.label(),
        t.side.other().name(),
    ))
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Text

/// The functions of which a side may have changed the type of a parameter, but
/// not the number of them, by a look at the text alone.
fn candidates<'a>(src: &[&'a str; 4]) -> HashSet<&'a str> {
    let [base, ours, theirs, _] = *src;
    let sides = || [ours, theirs].into_iter().filter(|s| *s != base);
    if sides().next().is_none() {
        return HashSet::new();
    }
    let old = signatures(base);
    let mut out = HashSet::new();
    for side in sides() {
        for (name, new) in signatures(side) {
            let Some(old) = old.get(name) else {
                continue;
            };
            let removed = without(old, &new);
            let added = without(&new, old);
            if removed
                .iter()
                .any(|r| added.iter().any(|a| a.len() == r.len()))
            {
                out.insert(name);
            }
        }
    }
    out
}

/// What `from` has more of than `of`.
fn without<T: Clone + PartialEq>(from: &[T], of: &[T]) -> Vec<T> {
    let mut left = of.to_vec();
    let mut out = from.to_vec();
    out.retain(|t| match left.iter().position(|l| l == t) {
        Some(i) => {
            left.swap_remove(i);
            false
        }
        None => true,
    });
    out
}

/// The written parameter types of the functions in `src`, by name.
fn signatures(src: &str) -> HashMap<&str, Vec<Vec<&str>>> {
    let mut out: HashMap<&str, Vec<Vec<&str>>> = HashMap::new();
    for (name, rest) in functions(src) {
        if let Some(list) = parameter_text(rest) {
            out.entry(name).or_default().push(parameter_types(list));
        }
    }
    out
}

/// Every `fn NAME` in `src`: the name, and the text after it.
fn functions(src: &str) -> impl Iterator<Item = (&str, &str)> {
    src.match_indices("fn").filter_map(|(i, _)| {
        let (before, rest) = src.split_at(i);
        if before.chars().next_back().is_some_and(is_word) {
            return None;
        }
        let rest = keyword(rest, "fn")?;
        let rest = rest.strip_prefix("r#").unwrap_or(rest);
        let (name, rest) = rest.split_at(rest.find(|c| !is_word(c))?);
        (!name.is_empty()).then_some((name, rest))
    })
}

/// What is between the parentheses in `rest`, the text after a function's name.
fn parameter_text(rest: &str) -> Option<&str> {
    let mut rest = rest.trim_start();
    if rest.starts_with('<') {
        rest = group(rest, '<', '>')?.1.trim_start();
    }
    group(rest, '(', ')').map(|(list, _)| list)
}

/// What is in the group that `text` starts with, and what follows it. The `>`
/// of `->` closes nothing.
fn group(text: &str, open: char, close: char) -> Option<(&str, &str)> {
    let inner = text.strip_prefix(open)?;
    let mut depth = 1usize;
    let mut before = ' ';
    for (i, c) in inner.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close && !(c == '>' && before == '-') {
            depth -= 1;
            if depth == 0 {
                return Some((inner.get(..i)?, inner.get(i + c.len_utf8()..)?));
            }
        }
        before = c;
    }
    None
}

/// The types in the parameter list `list`: what follows the first single `:`
/// of each parameter, or all of one without it (`self`).
fn parameter_types(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut before = ' ';
    // Where the current parameter's type starts, and whether that is after `:`.
    let (mut start, mut typed) = (0, false);
    let mut chars = list.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            '>' if before == '-' => {}
            ')' | ']' | '}' | '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.extend(list.get(start..i));
                (start, typed) = (i + 1, false);
            }
            ':' if depth == 0 && !typed && before != ':' => {
                if !chars.peek().is_some_and(|&(_, next)| next == ':') {
                    (start, typed) = (i + 1, true);
                }
            }
            _ => {}
        }
        before = c;
    }
    // Nothing follows a trailing comma.
    out.extend(list.get(start..).filter(|l| !l.trim().is_empty()));
    out.into_iter().map(str::trim).collect()
}

/// What follows the whole word `word` at the start of `text`.
fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(word)?;
    (!rest.starts_with(is_word)).then(|| rest.trim_start())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// ---------------------------------------------------------------- Functions

/// How a method takes `self`, or a parameter its type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Via {
    Value,
    Ref,
    Mut,
}

/// The type whose `impl` has a target.
struct Owner<'a> {
    name: &'a str,
    /// `None` for an associated function.
    via: Option<Via>,
    /// Whether a call on a `K` finds a `&self` method. Rust first tries the
    /// methods that take a `K` by value, also a trait's (`Iterator::skip`).
    by_value_ok: bool,
}

impl Owner<'_> {
    /// Whether a call on a value held as `held` is of this method, or a call
    /// by path (`None`) of this associated function.
    fn is_called_via(&self, held: Option<Via>) -> bool {
        held == self.via
            || (self.by_value_ok && self.via == Some(Via::Ref) && held == Some(Via::Value))
    }
}

/// A function or method with a parameter whose type one side changed.
struct Target<'a> {
    name: &'a str,
    /// `None` for a free function.
    owner: Option<Owner<'a>>,
    /// The file that defines it, and the inline modules around it there.
    file: usize,
    scope: Vec<&'a str>,
    side: MergeSide,
    /// As many as in `new`.
    old: Vec<Param<'a>>,
    new: Vec<Param<'a>>,
}

/// Where a function is defined in a file: the inline modules around it, the
/// type whose `impl` has it, and its name.
type Key<'a> = (Vec<&'a str>, Option<&'a str>, &'a str);

/// One definition of a candidate function.
#[derive(PartialEq)]
struct Definition<'a> {
    /// `None` without a `self`.
    via: Option<Via>,
    /// Without the `self`.
    params: Vec<Param<'a>>,
}

/// One declaration of a type in a file.
struct Declared<'a> {
    scope: Vec<&'a str>,
    name: &'a str,
    /// Whether it is a struct, enum or union without type parameters that is
    /// always there.
    plain: bool,
    /// Whether it derives only [`BY_REF_DERIVES`].
    by_ref_derives: bool,
}

impl<'a> Target<'a> {
    /// The item a path leads to: the type whose `impl` has it, or itself.
    fn item(&self) -> &'a str {
        self.owner.as_ref().map_or(self.name, |o| o.name)
    }

    fn label(&self) -> String {
        match &self.owner {
            Some(o) => format!("{}::{}", o.name, self.name),
            None => self.name.to_string(),
        }
    }

    /// The structs its parameters had as types, declared beside it.
    fn structs(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.old.iter().filter_map(|p| match p.ty {
            Ty::Struct { name, .. } => Some(name),
            _ => None,
        })
    }
}

/// A parameter's type, as known and as written.
#[derive(Clone, Copy, PartialEq)]
struct Param<'a> {
    ty: Ty<'a>,
    text: &'a str,
}

/// What a parameter's written type is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ty<'a> {
    Int(&'a str),
    Float(&'a str),
    Bool,
    Char,
    /// `&str`
    Str,
    String,
    /// The standard `Option`, `Result`, `Vec` or `Box`.
    Std(&'a str),
    /// Any other reference; `known` when it can't be a `&str` by another name.
    Ref {
        known: Option<&'a str>,
    },
    /// A struct declared beside the function; `unit` for `struct T;`.
    Struct {
        name: &'a str,
        unit: bool,
    },
    Unclear,
}

/// A struct that a file declares.
struct Struct<'a> {
    name: &'a str,
    unit: bool,
    /// Whether it is always there, as written.
    clear: bool,
}

/// A target's place, the same in every version, for [`Resolver`].
struct Place<'a>(Home<'a>);

impl<'a> Versions<'a> for Place<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.0
    }
}

/// The functions with a parameter whose type only one side changed, out of each
/// file's candidate `names`; `None` when a file can't be parsed again.
fn changed<'a>(
    files: &[RustFile<'_, 'a>],
    names: &[HashSet<&str>],
    opaque: &[&str],
) -> Option<Vec<Target<'a>>> {
    let mut out = Vec::new();
    for (file, (f, names)) in files.iter().zip(names).enumerate() {
        if names.is_empty() || f.src.iter().any(|s| s.contains("#![cfg")) {
            continue;
        }
        // By version; `None` for a definition we can't use.
        type Found<'a> = [Vec<Option<Definition<'a>>>; 4];
        let mut found: BTreeMap<Key<'a>, Found<'a>> = BTreeMap::new();
        let mut types: [Vec<Declared<'a>>; 4] = Default::default();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            let mut facts = Facts::new();
            let mut structs = Vec::new();
            let mut here = Vec::new();
            walk(&*f.trees[v].get()?, |node| {
                facts.add(node, src, &HashSet::new());
                if node.kind() == "struct_item" {
                    structs.extend(name(node, "name", src).map(|name| Struct {
                        name,
                        unit: node.child_by_field_name("body").is_none(),
                        clear: always_there(node, src, is_harmless_on_types),
                    }));
                }
                match node.kind() {
                    "struct_item" | "enum_item" | "union_item" | "type_item" => {
                        types[v].extend(declared(node, src));
                    }
                    "function_item" => {
                        let name = name(node, "name", src).filter(|n| names.contains(n));
                        here.extend(name.and_then(|name| {
                            let (scope, owner, definition) = definition(node, src)?;
                            Some(((scope, owner, name), definition))
                        }));
                    }
                    _ => {}
                }
            });
            for (key, mut definition) in here {
                for p in definition.iter_mut().flat_map(|d| &mut d.params) {
                    p.ty = facts.known(p.ty, &key.0, &structs);
                }
                found.entry(key).or_default()[v].push(definition);
            }
        }
        for ((scope, owner, name), mut definitions) in found {
            let [[Some(base)], [Some(ours)], [Some(theirs)], [Some(merged)]] =
                definitions.each_mut().map(Vec::as_mut_slice)
            else {
                continue;
            };
            let (side, new) = match (ours == base, theirs == base) {
                (false, true) => (MergeSide::Ours, ours),
                (true, false) => (MergeSide::Theirs, theirs),
                _ => continue,
            };
            if merged != new
                || new.via != base.via
                || new.params.len() != base.params.len()
                || may_define(opaque, "fn", name)
                || module_unclear(files, opaque, file)
            {
                continue;
            }
            let owner = match owner {
                Some(owner) => {
                    if !types.iter().all(|t| is_plain_type(t, &scope, owner))
                        || may_deref(files, opaque, owner)
                    {
                        continue;
                    }
                    let by_ref = types
                        .iter()
                        .flatten()
                        .all(|t| t.by_ref_derives || t.name != owner || t.scope != scope);
                    Some(Owner {
                        name: owner,
                        via: base.via,
                        by_value_ok: base.via == Some(Via::Ref)
                            && by_ref
                            && !may_have_traits(files, opaque, owner),
                    })
                }
                None => None,
            };
            out.push(Target {
                name,
                owner,
                file,
                scope,
                side,
                old: std::mem::take(&mut base.params),
                new: std::mem::take(&mut new.params),
            });
        }
    }
    Some(out)
}

/// The inline modules around the function `item`, the type whose `impl` has it,
/// and what it is there (`None` when that is unclear). `None` when it is neither
/// a free function nor in a plain `impl K`.
#[allow(clippy::type_complexity)]
fn definition<'a>(
    item: Node,
    src: &'a str,
) -> Option<(Vec<&'a str>, Option<&'a str>, Option<Definition<'a>>)> {
    let usable = always_there(item, src, |_| false);
    if let (scope, false) = scope(item, src)? {
        let params = parameters(item, src, false).filter(|_| usable);
        return Some((
            scope,
            None,
            params.map(|params| Definition { via: None, params }),
        ));
    }
    let block = item
        .parent()
        .filter(|p| p.kind() == "declaration_list")?
        .parent()
        .filter(|p| p.kind() == "impl_item")?;
    let has = |field| block.child_by_field_name(field).is_some();
    if has("trait")
        || has("type_parameters")
        || block.child_by_field_name("type")?.kind() != "type_identifier"
    {
        return None;
    }
    let (scope, false) = scope(block, src)? else {
        return None;
    };
    let params = parameters(item, src, true).filter(|_| usable);
    let definition = params.map(|params| Definition {
        via: self_via(item),
        params,
    });
    Some((scope, Some(name(block, "type", src)?), definition))
}

/// How the function `item` takes `self`; `None` without a plain `self`.
fn self_via(item: Node) -> Option<Via> {
    let params = children(item.child_by_field_name("parameters")?);
    let this = params.into_iter().find(|p| p.kind() == "self_parameter")?;
    let parts = children(this);
    let has = |kind| parts.iter().any(|p| p.kind() == kind);
    Some(match (has("&"), has("mutable_specifier")) {
        (false, _) => Via::Value,
        (true, false) => Via::Ref,
        (true, true) => Via::Mut,
    })
}

/// The type that `item` declares, unless it is inside a function.
fn declared<'a>(item: Node, src: &'a str) -> Option<Declared<'a>> {
    let scope = module_scope(item, src)?;
    Some(Declared {
        scope,
        name: name(item, "name", src)?,
        plain: item.kind() != "type_item"
            && item.child_by_field_name("type_parameters").is_none()
            && always_there(item, src, is_harmless_on_types),
        by_ref_derives: has_by_ref_derives(item, src),
    })
}

/// Whether every trait that the type `item` derives is in [`BY_REF_DERIVES`].
fn has_by_ref_derives(item: Node, src: &str) -> bool {
    let mut above = item.prev_sibling();
    while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
        let attribute = a.named_child(0).filter(|_| !a.is_extra());
        let derived = attribute
            .and_then(|a| text(a, src))
            .and_then(|a| keyword(a, "derive"));
        let mut words = derived.unwrap_or_default().split(|c| !is_word(c));
        if words.any(|w| !w.is_empty() && !BY_REF_DERIVES.contains(&w)) {
            return false;
        }
        above = a.prev_sibling();
    }
    true
}

/// Whether `types` declares `name` in `scope` once, as a plain type.
fn is_plain_type(types: &[Declared], scope: &[&str], name: &str) -> bool {
    let mut same = types.iter().filter(|t| t.name == name && t.scope == scope);
    same.next().is_some_and(|t| t.plain) && same.next().is_none()
}

/// Every text of the merge.
fn texts<'s>(files: &'s [RustFile], opaque: &'s [&str]) -> impl Iterator<Item = &'s str> {
    let parsed = files.iter().flat_map(|f| f.src);
    parsed.chain(opaque.iter().copied())
}

/// Whether some text of the merge may implement `Deref` for the type `owner`.
fn may_deref(files: &[RustFile], opaque: &[&str], owner: &str) -> bool {
    texts(files, opaque).any(|t| t.contains("Deref") && mentions(t, owner))
}

/// Whether some text of the merge may implement a trait for the type `owner`,
/// also by another name of it or in a macro.
fn may_have_traits(files: &[RustFile], opaque: &[&str], owner: &str) -> bool {
    texts(files, opaque).any(|t| {
        mentions(t, owner) && (is_implemented_or_renamed(t, owner) || is_in_macro(t, owner))
    })
}

/// Whether `src` has the text `for path::NAME`, `NAME as` or `= path::NAME;`.
fn is_implemented_or_renamed(src: &str, name: &str) -> bool {
    src.match_indices(name).any(|(i, _)| {
        let (before, rest) = src.split_at(i);
        let after = rest.strip_prefix(name).unwrap_or(rest);
        if before.ends_with(is_word) || after.starts_with(is_word) {
            return false;
        }
        let mut before = without_raw(before);
        while let Some(path) = before.strip_suffix("::") {
            before = without_raw(path.trim_end().trim_end_matches(is_word));
        }
        let after = after.trim_start();
        let implemented = before
            .strip_suffix("for")
            .is_some_and(|b| !b.ends_with(is_word));
        implemented
            || keyword(after, "as").is_some()
            || (before.ends_with('=') && after.starts_with(';'))
    })
}

/// `before`, the text before a name, without the name's `r#`.
fn without_raw(before: &str) -> &str {
    before.strip_suffix("r#").unwrap_or(before).trim_end()
}

/// Whether `name` is in the arguments of a macro in `src`.
fn is_in_macro(src: &str, name: &str) -> bool {
    src.match_indices('!').any(|(i, _)| {
        let rest = src.get(i + 1..).unwrap_or_default().trim_start();
        let arguments = [('(', ')'), ('[', ']'), ('{', '}')]
            .into_iter()
            .find_map(|(open, close)| group(rest, open, close));
        arguments.is_some_and(|(inner, _)| mentions(inner, name))
    })
}

/// The parameters of the function `item`, for a `member` of an `impl` without
/// its `self`; `None` when one has an attribute or is no plain `pattern: type`.
fn parameters<'a>(item: Node, src: &'a str, member: bool) -> Option<Vec<Param<'a>>> {
    let generics: HashSet<&str> = item
        .child_by_field_name("type_parameters")
        .map(children)
        .into_iter()
        .flatten()
        .filter_map(|p| name(p, "name", src))
        .collect();
    children(item.child_by_field_name("parameters")?)
        .into_iter()
        .filter(|p| p.is_named() && !(member && p.kind() == "self_parameter"))
        .map(|p| {
            let pattern = p.child_by_field_name("pattern")?;
            if p.kind() != "parameter" || pattern.kind() == "self" {
                return None; // `self: &Self`
            }
            let ty = p.child_by_field_name("type")?;
            Some(Param {
                ty: written_type(ty, src, &generics),
                text: text(ty, src)?,
            })
        })
        .collect()
}

/// What the type `node` looks like. [`Facts::known`] tells whether it is that.
fn written_type<'a>(node: Node, src: &'a str, generics: &HashSet<&str>) -> Ty<'a> {
    if is_open(node, src, generics) {
        return Ty::Unclear;
    }
    let Some(written) = text(node, src) else {
        return Ty::Unclear;
    };
    match node.kind() {
        "primitive_type" => match written {
            "bool" => Ty::Bool,
            "char" => Ty::Char,
            _ if INTEGERS.contains(&written) => Ty::Int(written),
            _ if FLOATS.contains(&written) => Ty::Float(written),
            _ => Ty::Unclear,
        },
        "type_identifier" if written == "String" => Ty::String,
        "type_identifier" => Ty::Struct {
            name: written.strip_prefix("r#").unwrap_or(written),
            unit: false,
        },
        "generic_type" => match name(node, "type", src) {
            Some(name @ ("Option" | "Result" | "Vec" | "Box")) => Ty::Std(name),
            _ => Ty::Unclear,
        },
        "reference_type" => {
            let mutable = children(node)
                .iter()
                .any(|n| n.kind() == "mutable_specifier");
            let to = node.child_by_field_name("type");
            match to.and_then(|t| Some((t.kind(), text(t, src)?))) {
                Some(("primitive_type", "str")) if !mutable => Ty::Str,
                Some(("primitive_type", "str")) => Ty::Ref { known: None },
                Some(("primitive_type", to) | ("type_identifier", to @ "String")) => {
                    Ty::Ref { known: Some(to) }
                }
                Some(_) => Ty::Ref { known: None },
                None => Ty::Unclear,
            }
        }
        _ => Ty::Unclear,
    }
}

/// Whether the caller has a say in the type `node`: it has a type parameter,
/// an `impl Trait` or a `dyn Trait` in it.
fn is_open(node: Node, src: &str, generics: &HashSet<&str>) -> bool {
    let mut todo = vec![node];
    while let Some(n) = todo.pop() {
        match n.kind() {
            "dynamic_type" | "abstract_type" => return true,
            "type_identifier" | "identifier" => {
                let name = text(n, src).map(|t| t.strip_prefix("r#").unwrap_or(t));
                if name.is_some_and(|n| generics.contains(n)) {
                    return true;
                }
            }
            _ => todo.extend(children(n)),
        }
    }
    false
}

/// Whether `attribute` (`derive(Debug)`) leaves a struct as it is written.
fn is_harmless_on_types(attribute: &str) -> bool {
    let end = attribute.find(|c| !is_word(c)).unwrap_or(attribute.len());
    let (path, rest) = attribute.split_at(end);
    HARMLESS_ON_TYPES.contains(&path) && !rest.trim_start().starts_with("::")
}

/// Whether another file of the merge may be the module that `files[file]` is:
/// `x/a.rs` beside `x/a/mod.rs`, or an inline `mod a { .. }` somewhere.
fn module_unclear(files: &[RustFile], opaque: &[&str], file: usize) -> bool {
    let Some(module) = files.get(file).and_then(|f| f.path).map(module_path) else {
        return false;
    };
    let name = module.rsplit(['/', '\\']).next().unwrap_or(module);
    let inline = |s: &&str| has_inline_module(s, name);
    let elsewhere = files.iter().enumerate().any(|(i, f)| {
        let twin = || f.path.map(module_path) == Some(module) && !f.src[MERGED].trim().is_empty();
        i != file && (twin() || f.src.iter().any(inline))
    });
    elsewhere || opaque.iter().any(inline)
}

/// The path of a module's file without `.rs` or `/mod.rs`.
fn module_path(path: &str) -> &str {
    let path = path.strip_suffix(".rs").unwrap_or(path);
    let dir = path.strip_suffix("/mod");
    dir.or_else(|| path.strip_suffix("\\mod")).unwrap_or(path)
}

/// Whether `src` has the text `mod NAME {`.
fn has_inline_module(src: &str, module: &str) -> bool {
    src.match_indices("mod").any(|(i, _)| {
        let (before, rest) = src.split_at(i);
        let body = keyword(rest, "mod")
            .map(|r| r.strip_prefix("r#").unwrap_or(r))
            .and_then(|r| keyword(r, module));
        !before.chars().next_back().is_some_and(is_word) && body.is_some_and(|b| b.starts_with('{'))
    })
}

/// Whether `node` and what is around it have only [`HARMLESS`] attributes, or
/// ones whose text (`cfg(test)`) `also` allows: no other `#[cfg]`, and no macro
/// that may rewrite it.
fn always_there(node: Node, src: &str, also: fn(&str) -> bool) -> bool {
    let harmless = |a: Node| {
        let Some(attribute) = a.named_child(0) else {
            return false;
        };
        let path = attribute.named_child(0).and_then(|p| text(p, src));
        path.is_some_and(|p| HARMLESS.contains(&p)) || text(attribute, src).is_some_and(also)
    };
    let mut next = Some(node);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item" && !harmless(a) {
                return false;
            }
            above = a.prev_sibling();
        }
        next = n.parent();
        // A match arm holds its own attributes, before its pattern.
        if let Some(arm) = next.filter(|p| p.kind() == "match_arm") {
            let mut own = children(arm).into_iter();
            if own.any(|a| a.kind() == "attribute_item" && !harmless(a)) {
                return false;
            }
        }
    }
    true
}

// ---------------------------------------------------------------- Arguments

/// What an argument shows of its type.
#[derive(Clone, Debug, PartialEq)]
enum Arg<'a> {
    Int {
        suffix: Option<&'static str>,
        negative: bool,
    },
    Float {
        suffix: Option<&'static str>,
    },
    Str,
    Char,
    Bool,
    /// `T { .. }`, or with `unit` just `T`, which may also be something else.
    Struct {
        path: Vec<&'a str>,
        unit: bool,
    },
    Other,
}

/// The arguments of `call`; `None` when one has an attribute.
fn arguments<'a>(call: Node, src: &'a str) -> Option<Vec<Arg<'a>>> {
    children(call.child_by_field_name("arguments")?)
        .into_iter()
        .filter(Node::is_named)
        .map(|n| (n.kind() != "attribute_item").then(|| argument(n, src)))
        .collect()
}

fn argument<'a>(mut node: Node, src: &'a str) -> Arg<'a> {
    let mut negative = false;
    loop {
        let inner = match node.kind() {
            "parenthesized_expression" => children(node).into_iter().find(Node::is_named),
            "unary_expression" if node.child(0).is_some_and(|op| op.kind() == "-") => {
                negative = true;
                children(node).pop()
            }
            _ => break,
        };
        match inner {
            Some(n) => node = n,
            None => return Arg::Other,
        }
    }
    let Some(written) = text(node, src) else {
        return Arg::Other;
    };
    let path = |n: Option<Node>| {
        n.filter(|n| {
            matches!(
                n.kind(),
                "identifier" | "scoped_identifier" | "type_identifier" | "scoped_type_identifier"
            )
        })
        .and_then(|n| text(n, src))
        .map(segments)
    };
    match node.kind() {
        "integer_literal" | "float_literal" => number(written, negative),
        _ if negative => Arg::Other,
        // Not `b"x"`, `c"x"` or `b'x'`.
        "string_literal" if written.starts_with('"') => Arg::Str,
        "raw_string_literal" if written.starts_with('r') => Arg::Str,
        "char_literal" if written.starts_with('\'') => Arg::Char,
        "boolean_literal" => Arg::Bool,
        "struct_expression" => match path(node.child_by_field_name("name")) {
            Some(path) => Arg::Struct { path, unit: false },
            None => Arg::Other,
        },
        "identifier" | "scoped_identifier" => match path(Some(node)) {
            Some(path) => Arg::Struct { path, unit: true },
            None => Arg::Other,
        },
        _ => Arg::Other,
    }
}

/// The number literal `written`: `1f32` is a float, and `0x1f32` an integer.
fn number<'a>(written: &str, negative: bool) -> Arg<'a> {
    let written = written.replace('_', "");
    let hex = written.starts_with("0x");
    let radix = hex || written.starts_with("0o") || written.starts_with("0b");
    let suffix_start = written
        .find(['i', 'u'])
        .or_else(|| written.find('f').filter(|_| !hex));
    let (digits, suffix) = written.split_at(suffix_start.unwrap_or(written.len()));
    let is_float = !radix && digits.contains(['.', 'e', 'E']);
    let known = |list: &[&'static str]| list.iter().copied().find(|s| *s == suffix);
    match (known(INTEGERS), known(FLOATS)) {
        (None, None) if !suffix.is_empty() => Arg::Other,
        (Some(_), _) if is_float => Arg::Other,
        (_, Some(_)) if radix => Arg::Other,
        (None, suffix) if is_float || suffix.is_some() => Arg::Float { suffix },
        (suffix, _) => Arg::Int { suffix, negative },
    }
}

/// Whether a parameter of type `ty` can take `arg`, whose path, if it has one,
/// is just the name of a struct declared beside the function. `None` when that
/// is unclear.
fn takes(ty: Ty, arg: &Arg) -> Option<bool> {
    Some(match (ty, arg) {
        (Ty::Unclear, _) | (_, Arg::Other) => return None,
        (Ty::Int(ty), Arg::Int { negative: true, .. }) if ty.starts_with('u') => return None,
        (Ty::Int(ty), Arg::Int { suffix, .. }) | (Ty::Float(ty), Arg::Float { suffix }) => {
            !suffix.is_some_and(|s| s != ty)
        }
        (Ty::Ref { known: None }, Arg::Str) => return None,
        (Ty::Struct { name, unit }, Arg::Struct { path, unit: bare }) => {
            path.as_slice() == [name] && (unit || !bare)
        }
        (Ty::Str, Arg::Str) | (Ty::Char, Arg::Char) | (Ty::Bool, Arg::Bool) => true,
        _ => false,
    })
}

// ---------------------------------------------------------------- Calls

/// Where a call is written.
struct Site<'a> {
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// Inside another item of that module (a function, an `impl`).
    nested: bool,
    /// The [`outermost`] item around it.
    item: usize,
}

/// A call of something with a target's name.
struct Call<'a> {
    name: &'a str,
    /// The written path of the function, or of the type a method is called on.
    path: Vec<&'a str>,
    /// How the receiver of a method call has that type.
    via: Option<Via>,
    arguments: Vec<Arg<'a>>,
    site: Site<'a>,
}

/// One name a `use` binds.
struct Import<'a> {
    alias: &'a str,
    path: Vec<&'a str>,
    /// The inline modules around it; `None` inside a function.
    scope: Option<Vec<&'a str>>,
    /// Whether it is always there.
    clear: bool,
}

/// What one version of a file calls, and what else has a target's name there.
struct Facts<'a> {
    names: Names<'a>,
    calls: Vec<Call<'a>>,
    /// Functions, constants and statics that are no members: the name, and the
    /// inline modules around a free function (`None` for all others).
    values: Vec<(&'a str, Option<Vec<&'a str>>)>,
    /// What patterns bind, with the [`outermost`] item around them.
    bound: HashSet<(usize, &'a str)>,
    imports: Vec<Import<'a>>,
    /// The inline modules around each glob import, also of one in a function.
    globs: Vec<Vec<&'a str>>,
    /// A glob import inside a function.
    local_glob: bool,
    /// Modules and types: the name, and the inline modules around it (`None`
    /// inside a function, and for a type parameter).
    types: Vec<(&'a str, Option<Vec<&'a str>>)>,
    /// The targets' names that a trait or a trait's `impl` has a function of,
    /// or an enum a variant; also a function in a macro, which may be one.
    in_traits: HashSet<&'a str>,
}

impl<'a> Facts<'a> {
    fn new() -> Self {
        Facts {
            // The mode in which any glob import in a function is unclear.
            names: Names::new(Strict::Trait),
            calls: Vec::new(),
            values: Vec::new(),
            bound: HashSet::new(),
            imports: Vec::new(),
            globs: Vec::new(),
            local_glob: false,
            types: Vec::new(),
            in_traits: HashSet::new(),
        }
    }

    fn add(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        self.names.add(node, src);
        match node.kind() {
            "call_expression" => self.add_call(node, src, targets),
            "function_item" | "function_signature_item" | "const_item" | "static_item" => {
                let Some(name) = name(node, "name", src).filter(|n| targets.contains(n)) else {
                    return;
                };
                if is_member(node) {
                    if node.kind().starts_with("function") && is_trait_member(node) {
                        self.in_traits.insert(name);
                    }
                } else {
                    let free = scope(node, src)
                        .filter(|(_, nested)| !nested && node.kind() == "function_item");
                    self.values.push((name, free.map(|(scope, _)| scope)));
                }
            }
            "enum_variant" => {
                let name = name(node, "name", src).filter(|n| targets.contains(n));
                self.in_traits.extend(name);
            }
            "identifier" | "shorthand_field_identifier" => {
                let name = text(node, src).map(|n| n.strip_prefix("r#").unwrap_or(n));
                if let Some(name) = name.filter(|n| targets.contains(n)) {
                    if is_in_tokens(node)
                        && node.prev_sibling().and_then(|p| text(p, src)) == Some("fn")
                    {
                        self.in_traits.insert(name);
                    }
                    if is_binding(node) {
                        self.bound.insert((outermost(node), name));
                    }
                }
            }
            "use_declaration" => self.add_use(node, src),
            "mod_item"
            | "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "trait_item"
            | "extern_crate_declaration"
            | "type_parameter" => {
                let scope = match node.kind() {
                    "type_parameter" => None,
                    _ => module_scope(node, src),
                };
                for field in ["name", "alias"] {
                    let name = name(node, field, src);
                    self.types.extend(name.map(|n| (n, scope.clone())));
                }
            }
            _ => {}
        }
    }

    fn add_use(&mut self, item: Node, src: &'a str) {
        let Some(arg) = item.child_by_field_name("argument") else {
            return;
        };
        let scope = module_scope(item, src);
        let clear = always_there(item, src, |_| false);
        let mut todo = vec![(arg, Vec::new())];
        while let Some((node, prefix)) = todo.pop() {
            let joined = |n: Option<Node>| {
                let mut path: Vec<&'a str> = prefix.clone();
                path.extend(n.and_then(|n| text(n, src)).into_iter().flat_map(segments));
                path
            };
            match node.kind() {
                "use_list" => {
                    todo.extend(children(node).into_iter().map(|n| (n, prefix.clone())));
                }
                "scoped_use_list" => {
                    let path = match node.child_by_field_name("path") {
                        Some(path) => joined(Some(path)),
                        None => vec![""], // `use ::{a::b}`: other crates.
                    };
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                }
                "use_wildcard" => {
                    self.local_glob |= scope.is_none();
                    self.globs.extend(modules_around(item, src));
                }
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds the module `a`.
                    }
                    if let Some(alias) = name(node, "alias", src).or(path.last().copied()) {
                        self.imports.push(Import {
                            alias,
                            path,
                            scope: scope.clone(),
                            clear,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn add_call(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        let mut callee = node.child_by_field_name("function");
        if let Some(generic) = callee.filter(|n| n.kind() == "generic_function") {
            callee = generic.child_by_field_name("function");
        }
        let Some(callee) = callee else {
            return;
        };
        let path = match callee.kind() {
            "identifier" | "scoped_identifier" => text(callee, src).map(segments),
            "field_expression" => name(callee, "field", src).map(|n| vec![n]),
            _ => None,
        };
        let mut path = path.unwrap_or_default();
        let Some(name) = path.last().copied().filter(|n| targets.contains(n)) else {
            return;
        };
        let Some(arguments) = arguments(node, src) else {
            return;
        };
        if arguments.iter().all(|a| *a == Arg::Other)
            || !always_there(node, src, |a| matches!(a, "test" | "cfg(test)"))
        {
            return;
        }
        let mut via = None;
        if callee.kind() == "field_expression" {
            let Some((held, ty)) = receiver(callee, src) else {
                return;
            };
            (via, path) = (Some(held), ty);
        }
        if let Some((scope, nested)) = scope(node, src) {
            self.calls.push(Call {
                name,
                path,
                via,
                arguments,
                site: Site {
                    scope,
                    nested,
                    item: outermost(node),
                },
            });
        }
    }

    /// `ty`, written in the inline module `scope`, or [`Ty::Unclear`] when its
    /// name may be of another type here. `structs` are those of the file.
    fn known(&self, ty: Ty<'a>, scope: &[&'a str], structs: &[Struct<'a>]) -> Ty<'a> {
        let imported = |name: &str| self.imports.iter().any(|i| i.alias == name);
        let std_name = match ty {
            Ty::Unclear | Ty::Ref { known: None } => return ty,
            Ty::Struct { name, .. } => {
                let mut types = self.types.iter().filter(|(n, _)| *n == name);
                let beside = types
                    .next()
                    .is_some_and(|(_, s)| s.as_deref() == Some(scope));
                let item = structs.iter().find(|s| s.name == name && s.clear);
                return match item {
                    Some(item) if beside && types.next().is_none() && !imported(name) => {
                        Ty::Struct {
                            name,
                            unit: item.unit,
                        }
                    }
                    _ => Ty::Unclear,
                };
            }
            Ty::Int(name) | Ty::Float(name) | Ty::Std(name) | Ty::Ref { known: Some(name) } => name,
            Ty::Bool => "bool",
            Ty::Char => "char",
            Ty::Str => "str",
            Ty::String => "String",
        };
        let hidden = imported(std_name)
            || self.types.iter().any(|(n, _)| *n == std_name)
            || self.globs.iter().any(|g| g == scope);
        if hidden {
            Ty::Unclear
        } else {
            ty
        }
    }

    /// `path`, written at `site`, with an imported first name written out, as
    /// [`Resolver`] needs it. `None` when that name's meaning is unclear.
    fn expand(&self, path: &[&'a str], site: &Site<'a>) -> Option<Vec<&'a str>> {
        if path.len() == 1 {
            return Some(path.to_vec());
        }
        self.expand_type(path, site)
    }

    /// [`expand`](Self::expand) for the path of a type, which may be just a
    /// name.
    fn expand_type(&self, path: &[&'a str], site: &Site<'a>) -> Option<Vec<&'a str>> {
        let (first, rest) = path.split_first()?;
        if matches!(*first, "crate" | "self" | "super") {
            return Some(path.to_vec());
        }
        let here = Some(&site.scope);
        let imports = || self.imports.iter().filter(|i| i.alias == *first);
        let types = || self.types.iter().filter(|(n, _)| n == first);
        if (site.nested && self.local_glob)
            || imports().any(|i| i.scope.is_none())
            || types().any(|(_, scope)| scope.is_none())
        {
            return None;
        }
        let mut bound = imports().filter(|i| i.scope.as_ref() == here);
        if let Some(import) = bound.next() {
            let only = bound.next().is_none() && !types().any(|(_, s)| s.as_ref() == here);
            return (only && import.clear).then(|| [import.path.as_slice(), rest].concat());
        }
        Some(match rest {
            [] => vec!["self", first],
            _ => path.to_vec(),
        })
    }

    /// Whether a bare `name` at `site` may be of something that [`Resolver`]
    /// doesn't know. `home` is where the function `name` is, if it is one of
    /// this file.
    fn shadowed(&self, name: &str, site: &Site<'a>, home: Option<&Vec<&'a str>>) -> bool {
        let is_target = |scope: &Option<Vec<&str>>| home.is_some() && scope.as_ref() == home;
        self.bound.contains(&(site.item, name))
            || self
                .values
                .iter()
                .any(|(n, scope)| *n == name && !is_target(scope))
            || self.imports.iter().any(|i| i.alias == name && !i.clear)
    }

    /// Whether a bare `name` at `site` is the struct that this file declares in
    /// the module `home`.
    fn is_own_struct(&self, name: &str, site: &Site<'a>, home: &[&'a str]) -> bool {
        let mut types = self.types.iter().filter(|(n, _)| *n == name);
        let beside = types
            .next()
            .is_some_and(|(_, s)| s.as_deref() == Some(home));
        beside
            && types.next().is_none()
            && site.scope == home
            && !(site.nested && self.local_glob)
            && !self.imports.iter().any(|i| i.alias == name)
    }
}

/// How many calls don't fit the new type of a parameter but did fit the old
/// one, by file and parameter.
type Counts = Vec<Vec<usize>>;

/// The [`Counts`] of version `v`, by target. `None` when a file can't be parsed
/// again. Adds [`Facts::in_traits`] to `in_traits`.
fn wrong_calls<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &[Target<'a>],
    v: usize,
    in_traits: &mut HashSet<&'a str>,
) -> Option<Vec<Counts>> {
    let functions: HashSet<&str> = targets.iter().map(|t| t.name).collect();
    let has_owner = targets.iter().any(|t| t.owner.is_some());
    let mut names = functions.clone();
    names.extend(targets.iter().flat_map(Target::structs));
    let items: Vec<BTreeMap<&str, Place>> = targets
        .iter()
        .map(|t| {
            let place = |name| {
                let home = Home {
                    file: t.file,
                    scope: t.scope.clone(),
                };
                (name, Place(home))
            };
            t.structs().chain([t.item()]).map(place).collect()
        })
        .collect();
    let resolvers: Vec<_> = items.iter().map(|i| Resolver::new(files, i)).collect();
    let mut out: Vec<Counts> = targets
        .iter()
        .map(|t| vec![vec![0; t.old.len()]; files.len()])
        .collect();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        // Its calls don't count, but it may have a trait.
        let unclear = src.contains("#![cfg");
        if (unclear && !has_owner) || !functions.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut facts = Facts::new();
        walk(&*f.trees[v].get()?, |node| facts.add(node, src, &names));
        in_traits.extend(&facts.in_traits);
        if unclear {
            continue;
        }
        for call in &facts.calls {
            let at = At {
                v,
                file,
                names: &facts.names,
                scope: call.site.scope.clone(),
                nested: call.site.nested,
            };
            let bare = call.via.is_none() && call.path.len() == 1;
            // What the call leads to if it is of a free function, and the type
            // if it is of a member.
            let (function, ty) = match call.via {
                Some(_) => (None, Some(call.path.as_slice())),
                None => (
                    facts.expand(&call.path, &call.site),
                    call.path.split_last().map(|(_, ty)| ty),
                ),
            };
            let ty = ty.and_then(|ty| facts.expand_type(ty, &call.site));
            for ((t, resolver), counts) in targets.iter().zip(&resolvers).zip(&mut out) {
                let home = (file == t.file).then_some(&t.scope);
                if call.name != t.name || call.arguments.len() != t.old.len() {
                    continue;
                }
                let path = match &t.owner {
                    None if bare && facts.shadowed(t.name, &call.site, home) => None,
                    None => function.as_ref(),
                    Some(owner) => ty.as_ref().filter(|_| owner.is_called_via(call.via)),
                };
                if path.and_then(|p| resolver.resolve(p, &at)) != Some(t.item()) {
                    continue;
                }
                // The struct of the merge that a path leads to.
                let resolved = |path: &[&'a str]| {
                    let full = match path {
                        [name] if facts.shadowed(name, &call.site, None) => return None,
                        [name]
                            if home.is_some_and(|h| facts.is_own_struct(name, &call.site, h)) =>
                        {
                            vec!["self", *name]
                        }
                        _ => facts.expand(path, &call.site)?,
                    };
                    resolver.resolve(&full, &at)
                };
                let types = t.old.iter().zip(&t.new);
                let Some(counts) = counts.get_mut(file) else {
                    continue;
                };
                for ((arg, (old, new)), n) in call.arguments.iter().zip(types).zip(counts) {
                    if old == new {
                        continue;
                    }
                    let named = match arg {
                        Arg::Struct { path, unit } => match resolved(path) {
                            Some(name) => &Arg::Struct {
                                path: vec![name],
                                unit: *unit,
                            },
                            None => continue,
                        },
                        _ => arg,
                    };
                    if takes(old.ty, named) == Some(true) && takes(new.ty, named) == Some(false) {
                        *n += 1;
                    }
                }
            }
        }
    }
    Some(out)
}

/// The inline modules around `item`; `None` inside a function.
fn module_scope<'a>(item: Node, src: &'a str) -> Option<Vec<&'a str>> {
    scope(item, src).and_then(|(scope, nested)| (!nested).then_some(scope))
}

/// The inline modules around `item`, also from inside a function.
fn modules_around<'a>(item: Node, src: &'a str) -> Option<Vec<&'a str>> {
    scope(item, src).map(|(scope, _)| scope)
}

/// Whether `item` belongs to an `impl` or a trait: no bare name leads to it.
fn is_member(item: Node) -> bool {
    item.parent()
        .filter(|p| p.kind() == "declaration_list")
        .and_then(|p| p.parent())
        .is_some_and(|p| matches!(p.kind(), "impl_item" | "trait_item"))
}

/// Whether the member `item` is a trait's, or in a trait's `impl`.
fn is_trait_member(item: Node) -> bool {
    item.parent()
        .and_then(|p| p.parent())
        .is_some_and(|p| p.kind() == "trait_item" || p.child_by_field_name("trait").is_some())
}

/// Whether `node` is directly among the tokens of a macro.
fn is_in_tokens(node: Node) -> bool {
    node.parent().is_some_and(|p| p.kind() == "token_tree")
}

/// The written type of the receiver of `callee` (`k.f`): how it holds the type,
/// and the type's path. `None` unless it is a parameter of the function around
/// it, and nothing in there may bind it again.
fn receiver<'a>(callee: Node, src: &'a str) -> Option<(Via, Vec<&'a str>)> {
    let value = callee.child_by_field_name("value")?;
    if value.kind() != "identifier" {
        return None;
    }
    let plain = |n: Node| text(n, src).map(|t| t.strip_prefix("r#").unwrap_or(t));
    let var = plain(value)?;
    let mut function = callee.parent()?;
    while function.kind() != "function_item" {
        if matches!(function.kind(), "const_item" | "static_item" | "mod_item") {
            return None;
        }
        function = function.parent()?;
    }
    // The one parameter that binds it, once `bindings` is 1.
    let mut held = None;
    let mut bindings = 0;
    let mut todo = vec![function];
    while let Some(n) = todo.pop() {
        if matches!(n.kind(), "identifier" | "shorthand_field_identifier")
            && plain(n) == Some(var)
            && (is_binding(n) || is_in_tokens(n))
        {
            bindings += 1;
            held = n
                .parent()
                .filter(|p| p.child_by_field_name("pattern") == Some(n));
        }
        todo.extend(children(n));
    }
    let held = held.filter(|h| {
        bindings == 1
            && h.kind() == "parameter"
            && h.parent() == function.child_by_field_name("parameters")
    })?;

    let mut ty = held.child_by_field_name("type")?;
    let mut via = Via::Value;
    if ty.kind() == "reference_type" {
        let is_mut = children(ty).iter().any(|c| c.kind() == "mutable_specifier");
        via = if is_mut { Via::Mut } else { Via::Ref };
        ty = ty.child_by_field_name("type")?;
    }
    if !matches!(ty.kind(), "type_identifier" | "scoped_type_identifier") {
        return None;
    }
    Some((via, segments(text(ty, src)?)))
}

/// Whether the name `node` is part of a pattern, and so may be a new variable.
fn is_binding(node: Node) -> bool {
    let mut child = node;
    while let Some(n) = child.parent() {
        match n.kind() {
            "closure_parameters" => return true,
            "call_expression" | "arguments" | "block" | "declaration_list" | "token_tree" => {
                return false;
            }
            _ if n.child_by_field_name("pattern") == Some(child) => return true,
            _ => child = n,
        }
    }
    false
}

/// Where the outermost item around `node` in its innermost module starts.
fn outermost(node: Node) -> usize {
    let mut item = node;
    while let Some(n) = item.parent() {
        let is_module = n.kind() == "source_file"
            || (n.kind() == "declaration_list"
                && n.parent().is_some_and(|p| p.kind() == "mod_item"));
        if is_module {
            break;
        }
        item = n;
    }
    item.start_byte()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_types_are_found_in_the_text() {
        for (src, want) in [
            ("fn a() {}", &[("a", &[][..])][..]),
            ("fn a(x: u8) {}", &[("a", &["u8"])]),
            (
                "fn a(\n    x: u8,\n    y: &'a str,\n) {}",
                &[("a", &["u8", "&'a str"])],
            ),
            (
                "fn a<F: Fn(i32) -> i32, T>(f: F, g: fn(u8, u8) -> u8, m: Map<K, V>) {",
                &[("a", &["F", "fn(u8, u8) -> u8", "Map<K, V>"])],
            ),
            (
                "fn a(P { x: y, z }: P, (b, c): (u8, u8)) {}",
                &[("a", &["P", "(u8, u8)"])],
            ),
            ("fn a(b::C(d): b::C) {}", &[("a", &["b::C"])]),
            (
                "fn a(&self, x: [u8; 2]) {}",
                &[("a", &["&self", "[u8; 2]"])],
            ),
            ("fn\n r#a (é: É) {}", &[("a", &["É"])]),
            ("éfn a(x: u8) {} my_fn b(x: u8) {}", &[]),
            // Cut off, or no list.
            ("fn", &[]),
            ("fn a", &[]),
            ("fn a<T", &[]),
            ("fn a(x: é", &[]),
            ("fn a>(x: u8) {}", &[]),
            ("fn a(x:) {}", &[("a", &[])]),
            ("fn a(>>, x: u8) {}", &[("a", &[">>", "u8"])]),
        ] {
            let found = signatures(src);
            let found: Vec<_> = found
                .iter()
                .flat_map(|(n, all)| all.iter().map(|types| (*n, types.as_slice())))
                .collect();
            assert_eq!(found, want, "{src}");
        }
    }

    /// Without a candidate, no file is parsed or walked.
    #[test]
    fn only_a_changed_parameter_type_passes_the_text_gate() {
        let base = "fn a(x: u8) { b() }";
        let more = "fn a(x: u8) { b() }\nimpl K { fn a(x: u16) { b() } }";
        for (name, base, side, want) in [
            ("type", base, "fn a(x: &str) { b() }", &["a"][..]),
            (
                "second",
                "fn a(x: u8, y: u8) {}",
                "fn a(x: u8, y: i8) {}",
                &["a"],
            ),
            (
                "method",
                "impl K { fn a(&self, x: u8) {} }",
                "impl K { fn a(&self, x: &str) {} }",
                &["a"],
            ),
            (
                "method body edit",
                "impl K { fn a(&self, x: u8) {} }",
                "impl K { fn a(&self, x: u8) { b() } }",
                &[],
            ),
            ("nothing changed", base, base, &[]),
            ("body edit", base, "fn a(x: u8) { let y: u16 = c(1); }", &[]),
            ("renamed parameter", base, "fn a(y: u8) { b() }", &[]),
            ("layout", base, "fn a(\n    x: u8,\n) { b() }", &[]),
            ("added parameter", base, "fn a(x: &str, y: u8) { b() }", &[]),
            ("removed parameter", base, "fn a() { b() }", &[]),
            ("return type", base, "fn a(x: u8) -> u8 { b() }", &[]),
            (
                "new function",
                base,
                "fn a(x: u8) { b() }\nfn c(x: &str) {}",
                &[],
            ),
            ("renamed function", base, "fn c(x: &str) { b() }", &[]),
            ("new method of that name", base, more, &[]),
            ("method removed", more, base, &[]),
        ] {
            for src in [[base, side, base, side], [base, base, side, side]] {
                let found: Vec<&str> = candidates(&src).into_iter().collect();
                assert_eq!(found, want, "{name}");
            }
        }
    }

    #[test]
    fn a_number_literal_shows_its_type() {
        let int = |suffix| Arg::Int {
            suffix,
            negative: false,
        };
        for (written, want) in [
            ("1", int(None)),
            ("1_000", int(None)),
            ("1u8", int(Some("u8"))),
            ("1_usize", int(Some("usize"))),
            ("1isize", int(Some("isize"))),
            ("0x1f32", int(None)),
            ("0xE", int(None)),
            ("0x1f_u64", int(Some("u64"))),
            ("0b1i8", int(Some("i8"))),
            (
                "1f32",
                Arg::Float {
                    suffix: Some("f32"),
                },
            ),
            (
                "1.5_f64",
                Arg::Float {
                    suffix: Some("f64"),
                },
            ),
            ("1.", Arg::Float { suffix: None }),
            ("1e5", Arg::Float { suffix: None }),
            ("1E-5", Arg::Float { suffix: None }),
            ("1u7", Arg::Other),
            ("1f16", Arg::Other),
            ("1.5u8", Arg::Other),
            ("0b1f32", Arg::Other),
        ] {
            assert_eq!(number(written, false), want, "{written}");
        }
    }

    #[test]
    fn what_a_type_takes() {
        let int = |suffix, negative| Arg::Int { suffix, negative };
        let float = |suffix| Arg::Float { suffix };
        let named = |name, unit| Arg::Struct {
            path: vec![name],
            unit,
        };
        let one = int(None, false);
        let unit = Ty::Struct {
            name: "T",
            unit: true,
        };
        let braced = Ty::Struct {
            name: "T",
            unit: false,
        };
        let to_u32 = Ty::Ref { known: Some("u32") };
        let to_other = Ty::Ref { known: None };
        for (ty, arg, want) in [
            (Ty::Int("u32"), one.clone(), Some(true)),
            (Ty::Int("u32"), int(Some("u32"), false), Some(true)),
            (Ty::Int("u32"), int(Some("u8"), false), Some(false)),
            (Ty::Int("i32"), int(None, true), Some(true)),
            (Ty::Int("u32"), int(None, true), None),
            (Ty::Int("u32"), float(None), Some(false)),
            (Ty::Int("u32"), Arg::Str, Some(false)),
            (Ty::Float("f64"), float(None), Some(true)),
            (Ty::Float("f64"), float(Some("f32")), Some(false)),
            (Ty::Float("f64"), one.clone(), Some(false)),
            (Ty::Bool, Arg::Bool, Some(true)),
            (Ty::Bool, Arg::Char, Some(false)),
            (Ty::Char, Arg::Char, Some(true)),
            (Ty::Char, Arg::Str, Some(false)),
            (Ty::Str, Arg::Str, Some(true)),
            (Ty::Str, one.clone(), Some(false)),
            (Ty::String, Arg::Str, Some(false)),
            (Ty::Std("Option"), one.clone(), Some(false)),
            (to_u32, one.clone(), Some(false)),
            (to_u32, Arg::Str, Some(false)),
            (to_other, one.clone(), Some(false)),
            (to_other, Arg::Str, None),
            (to_other, named("T", true), Some(false)),
            (unit, named("T", true), Some(true)),
            (unit, named("T", false), Some(true)),
            (braced, named("T", false), Some(true)),
            (braced, named("T", true), Some(false)),
            (unit, named("U", true), Some(false)),
            (unit, one.clone(), Some(false)),
            (Ty::Unclear, one, None),
            (Ty::Int("u32"), Arg::Other, None),
        ] {
            assert_eq!(takes(ty, &arg), want, "{ty:?} {arg:?}");
        }
    }
}
