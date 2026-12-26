//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Rust
//! function `unsafe`, the other adds a call of it outside an `unsafe` block.
//! Git merges this cleanly, but the result does not compile (`E0133`, call to
//! unsafe function is unsafe and requires unsafe block).
//!
//! # What counts
//!
//! A free function is followed when every version of the merge defines it once,
//! in the same place, one side made it `unsafe`, and the merge kept that. A
//! call is *outside* when neither an `unsafe` block nor an `unsafe fn` is
//! around it in its own function. A file is reported when the other side added
//! such a call to it and the merged text has one. The side that made the
//! function `unsafe` must have none at all: otherwise it was broken before the
//! merge, or misread here. A path may start with a module the file imports
//! (`use crate::a; a::load()`), and a bare call may use the name an import gives
//! the function (`use crate::a::load as l; l()`).
//!
//! A bare call may also reach the function through a glob import
//! (`use crate::a::*; load()`), and the finding then gives the call's line. The
//! glob must be the file's only one, name the function's own module, and be
//! written in the call's module. The function must be `pub` or `pub(crate)` in
//! every version, and nothing else in the file may have its name.
//!
//! A method is followed the same way when it is in a plain `impl K` next to a
//! `K` without type parameters. Its calls are:
//!
//! - those on a parameter whose written type is exactly what the method takes:
//!   `k: &K` for `&self`, `k: &mut K` for `&mut self` and `k: K` for `self`;
//! - those on a variable that an earlier `let` around the call surely makes a
//!   `K`: `let k: K = ..`, `let k = K { .. }`, or `let k = K` for a unit
//!   struct. It must be `mut` for `&mut self`;
//! - those by a path to the type: `K::load(k)`.
//!
//! Rust then tries the type's own method before a trait's that takes `self`
//! the same way.
//!
//! A call by path also counts in the arguments of the standard macros that take
//! expressions: the `print!`, `format!`, `write!`, `assert!`, `debug_assert!`
//! and `panic!` families, `dbg!`, `todo!`, `unimplemented!`, `unreachable!` and
//! `vec!`, also in each other's arguments and as `std::println!`. The parser
//! gives those arguments as plain tokens, so an `unsafe { .. }` among them is
//! told by its keyword.
//!
//! # Editions
//!
//! An `unsafe fn` allows the call in its body in every edition. In edition 2024
//! the compiler warns about it (`unsafe_op_in_unsafe_fn`) but still accepts it,
//! so it is never reported, in a macro or not. A crate that denies that lint is
//! missed.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a function (or a module around it) under `#[cfg]` or an attribute not
//! known to leave it alone, any `#[path]` in the merge, and a call in a file or
//! item that gives a name in it another meaning. So is a method when a file
//! names both its type and `Deref`, when a trait or a trait's `impl` has a
//! method of that name, or when an enum has a variant of it. Only the merge's
//! files are looked at: a trait outside them is not seen. An import's own name
//! for a function is left out when anything else in the file binds that name.
//! A macro's arguments are left out when they have an attribute or an item, and
//! so are calls in them of a bare name that they may also bind. A macro is not
//! taken for the standard one when the merge has a `macro_rules!` of that name,
//! or the file imports the name from elsewhere.
//!
//! Known misses:
//!
//! - a call in the arguments of any other macro (`matches!`, `log::info!`), and
//!   `k.load()`, `load::<T>()` and `<K>::load(k)` in those of a standard one;
//! - any import inside a function, a re-export, and an import's own name for a
//!   function used in a path (`self::l()`);
//! - a call through a glob import other than `super::*` when the file has a
//!   second glob, when the glob is inside a function or under an attribute such
//!   as `#[cfg(test)]` (also on its `mod`), when its path starts with an
//!   imported name (`use crate::a; use a::b::*;`), when it reaches a re-export
//!   or a function that is not `pub` or `pub(crate)`, or when its module also
//!   calls a macro in place of an item, which may define the name;
//! - `self.load()`, `Self::load(self)`, `K::load` as a value, and an associated
//!   function without `self`;
//! - a call on a closure parameter, or on a `let` with any other value (`K(1)`,
//!   `K::new()`, `&K`) or type (`&K`);
//! - a parameter that is not exactly what the method takes (`k: K` for
//!   `&self`), and a variable that a macro in the function also uses;
//! - a method of a generic type, or of an `impl` in another file or module
//!   than its type;
//! - a type or a module reached by a glob import, also by `super::*`.
//!
//! Not seen, so that a finding may be wrong: a glob import or a `#[macro_use]`
//! that replaces a standard macro with one from outside the merge's files, and,
//! beside a glob import, an attribute, a derive or a macro called in a function
//! that defines a function of the target's name without writing it there.
//!
//! # Cost
//!
//! One text scan for `unsafe fn` in the changed files. Only when a side has a
//! new one of a name the base has: one walk of each version of its file, then
//! of the merged files with that name, and then, only if one has a call
//! outside `unsafe`, of the other versions.

use super::paths_rust::{
    children, may_define, name, scope, segments, text, At, Home, Names, Resolver, RustFile,
    Target as Strict, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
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
    "track_caller",
    "warn",
];

/// Attributes that add to a type but leave its own methods alone.
const HARMLESS_ON_TYPES: &[&str] = &["derive", "non_exhaustive", "repr", "serde"];

/// The standard macros whose arguments are all expressions, apart from format
/// strings.
const MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "eprint",
    "eprintln",
    "format",
    "format_args",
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

/// The crates that have the [`MACROS`].
const STD: &[&str] = &["std", "core", "alloc"];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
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
    let mut targets = made_unsafe(files, names, opaque)?;
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let redefined = redefined_macros(files, opaque);
    // The targets' names that are also a trait's method, or a variant, in some
    // version.
    let mut in_traits = HashSet::new();
    let merged = outside(files, &targets, MERGED, &redefined, &mut in_traits)?;
    let any = |counts: &[Count]| counts.iter().any(|c| c.calls + c.globbed > 0);
    let mut called = merged.iter().map(|c| any(c));
    targets.retain(|_| called.next().unwrap_or(false));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let merged = merged.iter().filter(|c| any(c));
    let base = outside(files, &targets, BASE, &redefined, &mut in_traits)?;
    let ours = outside(files, &targets, OURS, &redefined, &mut in_traits)?;
    let theirs = outside(files, &targets, THEIRS, &redefined, &mut in_traits)?;

    let mut out = Vec::new();
    let counts = merged.zip(&base).zip(ours.iter().zip(&theirs));
    for (t, ((merged, base), (ours, theirs))) in targets.iter().zip(counts) {
        let (side, other) = match t.side {
            MergeSide::Ours => (ours, theirs),
            MergeSide::Theirs => (theirs, ours),
        };
        if any(side) {
            continue; // Broken before the merge.
        }
        if t.method.is_some() && in_traits.contains(t.name) {
            continue; // The call may be of that.
        }
        let label = match &t.method {
            Some(m) => format!("{}::{}", m.owner, t.name),
            None => t.name.to_string(),
        };
        let counts = merged.iter().zip(side).zip(other.iter().zip(base));
        for (f, ((merged, side), (other, base))) in files.iter().zip(counts) {
            let line = if merged.calls > 0 && other.calls > base.calls {
                String::new()
            } else if merged.globbed > 0 && other.globbed > base.globbed && !side.bare {
                merged
                    .line
                    .map(|n| format!(" (line {n})"))
                    .unwrap_or_default()
            } else {
                continue;
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: t.name.to_string(),
                side: Some(t.side),
                message: format!(
                    "{} made `{label}` unsafe, but {} added a call outside an `unsafe` block{line}",
                    t.side.name(),
                    t.side.other().name(),
                ),
            });
        }
    }
    Some(out)
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Text

/// The functions a side may have made `unsafe`, by a look at the text alone.
fn candidates<'a>(src: &[&'a str; 4]) -> HashSet<&'a str> {
    let [base, ours, theirs, _] = *src;
    let changed = |s: &str| s != base && s.contains("unsafe");
    if !changed(ours) && !changed(theirs) {
        return HashSet::new();
    }
    let [in_base, in_ours, in_theirs, in_merged] = src.map(unsafe_fns);
    let count = |fns: &HashMap<&str, usize>, name| fns.get(name).copied().unwrap_or(0);
    in_merged
        .into_iter()
        .filter(|&(name, merged)| {
            let old = count(&in_base, name);
            merged > old
                && (count(&in_ours, name) > old || count(&in_theirs, name) > old)
                && mentions(base, name)
        })
        .map(|(name, _)| name)
        .collect()
}

/// How often `unsafe fn NAME` or `unsafe extern "ABI" fn NAME` is written, by
/// name.
fn unsafe_fns(src: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for (i, _) in src.match_indices("unsafe") {
        let (before, rest) = src.split_at(i);
        if before.chars().next_back().is_some_and(is_word) {
            continue;
        }
        if let Some(name) = unsafe_fn(rest) {
            *out.entry(name).or_default() += 1;
        }
    }
    out
}

/// The name of the `unsafe fn` that `text` starts with.
fn unsafe_fn(text: &str) -> Option<&str> {
    let mut rest = keyword(text, "unsafe")?;
    if let Some(after) = keyword(rest, "extern") {
        rest = match after.strip_prefix('"') {
            Some(abi) => abi.split_once('"')?.1.trim_start(),
            None => after,
        };
    }
    let rest = keyword(rest, "fn")?;
    let rest = rest.strip_prefix("r#").unwrap_or(rest);
    let name = rest.split(|c| !is_word(c)).next()?;
    (!name.is_empty()).then_some(name)
}

/// What `src` writes as `NAME as ALIAS` for one of `names`: the names that its
/// imports may give them. Also a cast's type (`load as usize`), which is no
/// function's name.
fn aliases<'a>(src: &'a str, names: &HashSet<&str>) -> HashSet<&'a str> {
    let mut out = HashSet::new();
    for name in names {
        for (i, _) in src.match_indices(name) {
            let (before, rest) = src.split_at(i);
            if !before.chars().next_back().is_some_and(is_word) {
                out.extend(keyword(rest, name).and_then(alias));
            }
        }
    }
    out
}

/// The name after the `as` that `text` starts with.
fn alias(text: &str) -> Option<&str> {
    let rest = keyword(text, "as")?;
    let rest = rest.strip_prefix("r#").unwrap_or(rest);
    let name = rest.split(|c| !is_word(c)).next()?;
    (!name.is_empty()).then_some(name)
}

/// What follows the whole word `word` at the start of `text`.
fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(word)?;
    (!rest.starts_with(is_word)).then(|| rest.trim_start())
}

/// The [`MACROS`] that some text of the merge defines itself.
fn redefined_macros(files: &[RustFile], opaque: &[&str]) -> HashSet<&'static str> {
    let mut out = HashSet::new();
    let texts = files.iter().flat_map(|f| f.src);
    for src in texts.chain(opaque.iter().copied()) {
        for (i, _) in src.match_indices("macro_rules") {
            let (_, rest) = src.split_at(i);
            let name = keyword(rest, "macro_rules")
                .and_then(|rest| rest.strip_prefix('!'))
                .map(str::trim_start)
                .map(|rest| rest.strip_prefix("r#").unwrap_or(rest))
                .and_then(|rest| rest.split(|c| !is_word(c)).next());
            out.extend(MACROS.iter().filter(|m| Some(**m) == name));
        }
    }
    out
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

/// What a target that is a method belongs to.
struct Method<'a> {
    owner: &'a str,
    via: Via,
    /// Whether the type is a unit struct in every version.
    unit: bool,
}

/// A function or method that one side made `unsafe`.
struct Target<'a> {
    name: &'a str,
    /// `None` for a free function.
    method: Option<Method<'a>>,
    /// The file that defines it, and the inline modules around it there.
    file: usize,
    scope: Vec<&'a str>,
    side: MergeSide,
    /// Whether it is [`Definition::open`] in every version.
    open: bool,
}

/// A target's place, the same in every version, for [`Resolver`].
struct Place<'a>(Home<'a>);

impl<'a> Versions<'a> for Place<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.0
    }
}

impl<'a> Target<'a> {
    /// The item a path leads to: a method's type, or the function itself.
    fn item(&self) -> &'a str {
        self.method.as_ref().map_or(self.name, |m| m.owner)
    }
}

/// Where a function is defined in a file: the inline modules around it, the
/// type it is a method of, and its name.
type Key<'a> = (Vec<&'a str>, Option<&'a str>, &'a str);

/// One definition of a function.
#[derive(Clone, Copy)]
struct Definition {
    is_unsafe: bool,
    /// `None` for a free function.
    via: Option<Via>,
    /// Whether it is `pub` or `pub(crate)`: a glob import in any module of the
    /// crate brings it in.
    open: bool,
}

/// One declaration of a type in a file.
struct Declared<'a> {
    scope: Vec<&'a str>,
    name: &'a str,
    /// Whether it is a plain struct, enum or union that is always there.
    plain: bool,
    /// Whether it is a unit struct (`struct K;`), so that `K` is also a value.
    unit: bool,
}

/// The functions only one side made `unsafe`, out of each file's candidate
/// `names`; `None` when a file can't be parsed again.
fn made_unsafe<'a>(
    files: &[RustFile<'_, 'a>],
    names: &[HashSet<&str>],
    opaque: &[&str],
) -> Option<Vec<Target<'a>>> {
    let mut out = Vec::new();
    for (file, (f, names)) in files.iter().zip(names).enumerate() {
        if names.is_empty() {
            continue;
        }
        // By version; `None` for a definition we can't use.
        let mut found: BTreeMap<Key<'a>, [Vec<Option<Definition>>; 4]> = BTreeMap::new();
        let mut types: [Vec<Declared<'a>>; 4] = Default::default();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            walk(&*f.trees[v].get()?, |node| match node.kind() {
                "function_item" => {
                    let Some(name) = name(node, "name", src).filter(|n| names.contains(n)) else {
                        return;
                    };
                    if let Some((scope, owner, definition)) = definition(node, src) {
                        found.entry((scope, owner, name)).or_default()[v].push(definition);
                    }
                }
                "struct_item" | "enum_item" | "union_item" | "type_item" => {
                    types[v].extend(declared(node, src));
                }
                _ => {}
            });
        }
        for ((scope, owner, name), definitions) in found {
            let [[Some(base)], [Some(ours)], [Some(theirs)], [Some(merged)]] =
                definitions.each_ref().map(Vec::as_slice)
            else {
                continue;
            };
            let side = match [base, ours, theirs, merged].map(|d| d.is_unsafe) {
                [false, true, false, true] => MergeSide::Ours,
                [false, false, true, true] => MergeSide::Theirs,
                _ => continue,
            };
            let method = match (owner, base.via) {
                (None, None) => None,
                (Some(owner), Some(via)) => {
                    let same = [ours, theirs, merged].iter().all(|d| d.via == Some(via));
                    if !same
                        || !types.iter().all(|t| is_plain_type(t, &scope, owner))
                        || may_deref(files, opaque, owner)
                    {
                        continue;
                    }
                    // Each version declares it once there: it is plain.
                    let is_it = |t: &&Declared| t.name == owner && t.scope == scope;
                    let unit = types
                        .iter()
                        .all(|types| types.iter().find(is_it).is_some_and(|t| t.unit));
                    Some(Method { owner, via, unit })
                }
                _ => continue,
            };
            if !may_define(opaque, "fn", name) {
                out.push(Target {
                    name,
                    method,
                    file,
                    scope,
                    side,
                    open: [base, ours, theirs, merged].iter().all(|d| d.open),
                });
            }
        }
    }
    Some(out)
}

/// The inline modules around the function `item`, the type it is a method of,
/// and what it is there. `None` when it is neither a free function nor in a
/// plain `impl K`.
#[allow(clippy::type_complexity)]
fn definition<'a>(
    item: Node,
    src: &'a str,
) -> Option<(Vec<&'a str>, Option<&'a str>, Option<Definition>)> {
    let there = always_there(item, src, &[]);
    let is_unsafe = is_unsafe(item);
    let open = is_open(item, src);
    if let (scope, false) = scope(item, src)? {
        let free = Definition {
            is_unsafe,
            via: None,
            open,
        };
        return Some((scope, None, there.then_some(free)));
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
    let method = self_via(item).filter(|_| there).map(|via| Definition {
        is_unsafe,
        via: Some(via),
        open,
    });
    Some((scope, Some(name(block, "type", src)?), method))
}

/// How the function `item` takes `self`; `None` for `self: T` or no `self`.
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
    let (scope, false) = scope(item, src)? else {
        return None;
    };
    Some(Declared {
        scope,
        name: name(item, "name", src)?,
        plain: item.kind() != "type_item"
            && item.child_by_field_name("type_parameters").is_none()
            && always_there(item, src, HARMLESS_ON_TYPES),
        unit: item.kind() == "struct_item" && item.child_by_field_name("body").is_none(),
    })
}

/// Whether `types` declares `name` in `scope` once, as a plain type.
fn is_plain_type(types: &[Declared], scope: &[&str], name: &str) -> bool {
    let mut same = types.iter().filter(|t| t.name == name && t.scope == scope);
    same.next().is_some_and(|t| t.plain) && same.next().is_none()
}

/// Whether some text of the merge may implement `Deref` for the type `owner`.
fn may_deref(files: &[RustFile], opaque: &[&str], owner: &str) -> bool {
    let mut texts = files
        .iter()
        .flat_map(|f| f.src)
        .chain(opaque.iter().copied());
    texts.any(|t| t.contains("Deref") && mentions(t, owner))
}

/// Whether the function `item` is declared `unsafe`.
fn is_unsafe(item: Node) -> bool {
    children(item)
        .into_iter()
        .filter(|n| n.kind() == "function_modifiers")
        .any(|n| children(n).iter().any(|m| m.kind() == "unsafe"))
}

/// Whether `item` is `pub` or `pub(crate)`.
fn is_open(item: Node, src: &str) -> bool {
    children(item)
        .into_iter()
        .find(|n| n.kind() == "visibility_modifier")
        .and_then(|n| text(n, src))
        .map(|t| t.split_whitespace().collect::<String>())
        .is_some_and(|t| matches!(t.as_str(), "pub" | "pub(crate)"))
}

/// Whether `item` and what is around it have only [`HARMLESS`] attributes, or
/// ones in `more`: no `#[cfg]`, and no macro that may rewrite it.
fn always_there(item: Node, src: &str, more: &[&str]) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            let harmless = || {
                let path = a.named_child(0).and_then(|a| a.named_child(0));
                path.and_then(|p| text(p, src))
                    .is_some_and(|p| HARMLESS.contains(&p) || more.contains(&p))
            };
            if a.kind() == "attribute_item" && !harmless() {
                return false;
            }
            above = a.prev_sibling();
        }
        next = n.parent();
    }
    true
}

// ---------------------------------------------------------------- Calls

/// What a method is called on.
#[derive(Clone, Copy)]
enum Held {
    /// A parameter, by how its written type has the method's.
    Param(Via),
    /// A variable that is the type itself.
    Let {
        mutable: bool,
        /// Its value is a bare path (`K`), which is only a value of the type
        /// `K` when that is a unit struct.
        unit: bool,
    },
}

impl Held {
    /// Whether a call on it is surely of `m`, if its type is `m`'s.
    fn takes(self, m: &Method) -> bool {
        match self {
            Held::Param(via) => via == m.via,
            Held::Let { mutable, unit } => (m.via != Via::Mut || mutable) && (!unit || m.unit),
        }
    }
}

/// A call outside `unsafe` of something with a target's name, or with a name
/// that an import may give a target (see [`aliases`]).
struct Call<'a> {
    name: &'a str,
    /// The written path of the function, or of what tells the type of the
    /// receiver.
    path: Vec<&'a str>,
    /// The receiver of a method call; `None` for a call by path.
    held: Option<Held>,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// Inside another item of that module (a function, an `impl`).
    nested: bool,
    /// The [`outermost`] item around it.
    item: usize,
    /// The [`MACROS`] whose arguments it is in.
    macros: Vec<&'a str>,
    /// Its line, from 1.
    line: usize,
}

/// One glob import (`use a::b::*`).
struct Glob<'a> {
    /// The path before the `*`.
    path: Vec<&'a str>,
    /// The inline modules around it; `None` inside a function.
    scope: Option<Vec<&'a str>>,
    /// Whether it is always there.
    clear: bool,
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

/// What one version of a file calls, and what else has a target's name (or one
/// of its [`aliases`]) there.
struct Facts<'a> {
    names: Names<'a>,
    calls: Vec<Call<'a>>,
    /// Functions, constants and statics that are no members: the name, and the
    /// inline modules around a free function (`None` for all others).
    values: Vec<(&'a str, Option<Vec<&'a str>>)>,
    /// The same of any name, and const parameters, wherever they are.
    value_items: HashSet<&'a str>,
    /// What patterns bind, with the [`outermost`] item around them.
    bound: HashSet<(usize, &'a str)>,
    imports: Vec<Import<'a>>,
    /// Every glob import.
    globs: Vec<Glob<'a>>,
    /// A glob import inside a function.
    local_glob: bool,
    /// The inline modules around each macro call that stands for items.
    item_macros: Vec<Vec<&'a str>>,
    /// The macro definitions, and the calls of macros other than [`MACROS`].
    macro_texts: Vec<&'a str>,
    /// Modules and types: the name, and the inline modules around it (`None`
    /// inside a function, and for a type parameter).
    types: Vec<(&'a str, Option<Vec<&'a str>>)>,
    /// The targets' names that a trait or a trait's `impl` has a method of, or
    /// an enum a variant (`K::load(..)` may be either).
    in_traits: HashSet<&'a str>,
}

impl<'a> Facts<'a> {
    fn new() -> Self {
        Facts {
            // The mode in which any glob import in a function is unclear.
            names: Names::new(Strict::Trait),
            calls: Vec::new(),
            values: Vec::new(),
            value_items: HashSet::new(),
            bound: HashSet::new(),
            imports: Vec::new(),
            globs: Vec::new(),
            local_glob: false,
            item_macros: Vec::new(),
            macro_texts: Vec::new(),
            types: Vec::new(),
            in_traits: HashSet::new(),
        }
    }

    fn add(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        self.names.add(node, src);
        match node.kind() {
            "call_expression" => self.add_call(node, src, targets),
            "macro_invocation" => {
                // `m!();` is a statement, also between items.
                let statement = node.parent().filter(|p| p.kind() == "expression_statement");
                self.item_macros
                    .extend(module_scope(statement.unwrap_or(node), src));
                self.add_macro(node, src, targets);
            }
            "macro_definition" => self.macro_texts.extend(text(node, src)),
            "function_item" | "function_signature_item" | "const_item" | "static_item" => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                let member = is_member(node);
                if !member {
                    self.value_items.insert(name);
                }
                if !targets.contains(name) {
                    return;
                }
                if member {
                    if node.kind().starts_with("function") && is_trait_member(node) {
                        self.in_traits.insert(name);
                    }
                } else {
                    let free = scope(node, src)
                        .filter(|(_, nested)| !nested && node.kind() == "function_item");
                    self.values.push((name, free.map(|(scope, _)| scope)));
                }
            }
            "const_parameter" => self.value_items.extend(name(node, "name", src)),
            "enum_variant" => {
                let name = name(node, "name", src).filter(|n| targets.contains(n));
                self.in_traits.extend(name);
            }
            "identifier" | "shorthand_field_identifier" => {
                let name = plain_text(node, src);
                if let Some(name) = name.filter(|n| targets.contains(n)) {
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
        let clear = always_there(item, src, &[]);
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
                    self.globs.push(Glob {
                        path: joined(node.named_child(0)),
                        scope: scope.clone(),
                        clear,
                    });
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
        let Some(mut path) = path else {
            return;
        };
        let Some(name) = path.last().copied().filter(|n| targets.contains(n)) else {
            return;
        };
        if in_unsafe(node) {
            return;
        }
        let mut held = None;
        if callee.kind() == "field_expression" {
            let Some((by, ty)) = receiver(callee, src) else {
                return;
            };
            (held, path) = (Some(by), ty);
        }
        if let Some((scope, nested)) = scope(node, src) {
            self.calls.push(Call {
                name,
                path,
                held,
                scope,
                nested,
                item: outermost(node),
                macros: Vec::new(),
                line: node.start_position().row + 1,
            });
        }
    }

    /// Adds the calls by path in the arguments of the macro call `node`, if it
    /// is one of the [`MACROS`]. The arguments are plain tokens.
    fn add_macro(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        let path = node.child_by_field_name("macro");
        let path = path.and_then(|p| text(p, src)).map(segments);
        let Some(outer) = path.and_then(|p| std_macro(&p)) else {
            self.macro_texts.extend(text(node, src));
            return;
        };
        let args = children(node)
            .into_iter()
            .find(|n| n.kind() == "token_tree");
        let Some(args) = args.filter(|&n| {
            text(n, src).is_some_and(|args| targets.iter().any(|t| mentions(args, t)))
        }) else {
            return;
        };
        if in_unsafe(node) {
            return;
        }
        let Some((scope, nested)) = scope(node, src) else {
            return;
        };
        let item = outermost(node);

        let mut calls = Vec::new();
        // The names with a use that is no call: maybe a new variable.
        let mut other: HashSet<&str> = HashSet::new();
        let mut todo = vec![(args, vec![outer])];
        while let Some((group, macros)) = todo.pop() {
            let tokens = children(group);
            let kind = |i: Option<usize>| i.and_then(|i| tokens.get(i)).map_or("", |n| n.kind());
            for (i, &token) in tokens.iter().enumerate() {
                let before = kind(i.checked_sub(1));
                match token.kind() {
                    // An attribute or an item: the names may mean anything.
                    "#" | "fn" | "use" | "mod" | "struct" | "enum" | "union" | "trait" | "impl"
                    | "type" | "const" | "static" => return,
                    "token_tree" if before == "unsafe" => {}
                    "token_tree" => {
                        let mut macros = macros.clone();
                        let called = i.checked_sub(2).filter(|_| before == "!");
                        if let Some(end) = called.filter(|&end| kind(Some(end)) == "identifier") {
                            let path = path_before(&tokens, end, src);
                            let Some(inner) = path.and_then(|(_, p)| std_macro(&p)) else {
                                let inside = text(token, src).unwrap_or_default();
                                other.extend(targets.iter().filter(|t| mentions(inside, t)));
                                continue;
                            };
                            macros.push(inner);
                        }
                        todo.push((token, macros));
                    }
                    "identifier" => {
                        let Some(name) = plain_text(token, src) else {
                            return;
                        };
                        if name == "macro_rules" {
                            return;
                        }
                        if !targets.contains(name) {
                            continue;
                        }
                        let after = tokens.get(i + 1);
                        let is_call = after
                            .filter(|n| n.kind() == "token_tree")
                            .and_then(|n| n.child(0))
                            .is_some_and(|n| n.kind() == "(");
                        if !is_call {
                            let in_path = after.is_some_and(|n| n.kind() == "::");
                            if !in_path && !matches!(before, "." | "::") {
                                other.insert(name);
                            }
                            continue;
                        }
                        let Some((start, path)) = path_before(&tokens, i, src) else {
                            continue;
                        };
                        // A method, a label, or a macro's variable. In
                        // `k.0.load()` the number may be read as `0.`.
                        if matches!(
                            kind(start.checked_sub(1)),
                            "." | "'" | "$" | "float_literal" | "integer_literal"
                        ) {
                            continue;
                        }
                        calls.push(Call {
                            name,
                            path,
                            held: None,
                            scope: scope.clone(),
                            nested,
                            item,
                            macros: macros.clone(),
                            line: token.start_position().row + 1,
                        });
                    }
                    _ => {}
                }
            }
        }
        calls.retain(|c| c.path.len() > 1 || !other.contains(c.name));
        self.calls.extend(calls);
    }

    /// Whether `call` is in the arguments of a macro that may not be the
    /// standard one: the merge has one of that name, or the file imports it.
    fn in_other_macro(&self, call: &Call<'a>, redefined: &HashSet<&str>) -> bool {
        call.macros.iter().any(|m| {
            redefined.contains(m)
                || self.imports.iter().any(|i| {
                    i.alias == *m && !i.path.first().is_some_and(|first| STD.contains(first))
                })
        })
    }

    /// `path`, written at `call`, with an imported first name written out, as
    /// [`Resolver`] needs it. `None` when that name's meaning is unclear.
    fn expand(&self, path: &[&'a str], call: &Call<'a>) -> Option<Vec<&'a str>> {
        let (first, rest) = path.split_first()?;
        if matches!(*first, "crate" | "self" | "super") {
            return Some(path.to_vec());
        }
        let here = Some(&call.scope);
        let imports = || self.imports.iter().filter(|i| i.alias == *first);
        let types = || self.types.iter().filter(|(n, _)| n == first);
        if (call.nested && self.local_glob)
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

    /// Whether the bare `call`, which [`Resolver`] says is of `t`, may be of
    /// something it doesn't know. For an import's own name (`use a::load as l`)
    /// anything else of that name in the file will do.
    fn shadowed(&self, call: &Call<'a>, t: &Target<'a>, file: usize) -> bool {
        if call.name != t.name {
            return self.value_items.contains(call.name)
                || self.bound.iter().any(|(_, name)| *name == call.name)
                || self
                    .imports
                    .iter()
                    .any(|i| i.alias == call.name && !i.clear);
        }
        let is_target =
            |scope: &Option<Vec<&str>>| file == t.file && scope.as_ref() == Some(&t.scope);
        self.bound.contains(&(call.item, call.name))
            || self
                .values
                .iter()
                .any(|(name, scope)| *name == call.name && !is_target(scope))
    }

    /// The path of what the bare `call` names if the file's only glob import
    /// brings it in. `None` when that is unclear, or anything else in the file
    /// may have the name.
    fn glob_path(&self, call: &Call<'a>) -> Option<Vec<&'a str>> {
        let ([_], None, [glob]) = (call.path.as_slice(), call.held, self.globs.as_slice()) else {
            return None;
        };
        let name = call.name;
        let brings = glob.clear && glob.scope.as_ref() == Some(&call.scope);
        // Without a path (`use *`) the name alone would be looked up here.
        if !brings || glob.path.is_empty() {
            return None;
        }
        let taken = self.values.iter().any(|(n, _)| *n == name)
            || self.value_items.contains(name)
            || self.types.iter().any(|(n, _)| *n == name)
            || self.bound.iter().any(|(_, n)| *n == name)
            || self.imports.iter().any(|i| i.alias == name)
            || self.item_macros.contains(&call.scope)
            || self.macro_texts.iter().any(|t| mentions(t, name));
        (!taken).then(|| [glob.path.as_slice(), &[name]].concat())
    }

    /// Whether the path that tells the receiver's type may be of a constant or
    /// a function instead of a unit struct.
    fn may_be_value(&self, call: &Call<'a>) -> bool {
        matches!(call.held, Some(Held::Let { unit: true, .. }))
            && call
                .path
                .last()
                .is_some_and(|n| self.value_items.contains(n))
    }
}

/// The calls of one target outside `unsafe` in one version of a file.
#[derive(Clone, Default)]
struct Count {
    /// Those that lead to it without a glob import other than `super::*`.
    calls: usize,
    /// Those that only a glob import leads to it, and the first one's line.
    globbed: usize,
    line: Option<usize>,
    /// Whether some bare call has its name, whatever that leads to.
    bare: bool,
}

/// The calls outside `unsafe` in version `v`, by target and file. `None` when
/// a file can't be parsed again. Adds the names that a trait has a method
/// of, or an enum a variant, to `in_traits`.
fn outside<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &[Target<'a>],
    v: usize,
    redefined: &HashSet<&str>,
    in_traits: &mut HashSet<&'a str>,
) -> Option<Vec<Vec<Count>>> {
    let names: HashSet<&str> = targets.iter().map(|t| t.name).collect();
    let items: Vec<BTreeMap<&str, Place>> = targets
        .iter()
        .map(|t| {
            let home = Home {
                file: t.file,
                scope: t.scope.clone(),
            };
            BTreeMap::from([(t.item(), Place(home))])
        })
        .collect();
    let resolvers: Vec<_> = items.iter().map(|i| Resolver::new(files, i)).collect();
    let mut out = vec![vec![Count::default(); files.len()]; targets.len()];
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !names.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut called = aliases(src, &names);
        called.extend(&names);
        let mut facts = Facts::new();
        walk(&*f.trees[v].get()?, |node| facts.add(node, src, &called));
        in_traits.extend(&facts.in_traits);
        for call in &facts.calls {
            let bare = call.held.is_none() && call.path.len() == 1;
            if bare {
                for (t, counts) in targets.iter().zip(&mut out) {
                    if let Some(count) = counts.get_mut(file).filter(|_| call.name == t.name) {
                        count.bare = true;
                    }
                }
            }
            if facts.in_other_macro(call, redefined) {
                continue;
            }
            let at = At {
                v,
                file,
                names: &facts.names,
                scope: call.scope.clone(),
                nested: call.nested,
            };
            let path = match bare {
                true => Some(call.path.clone()),
                false => facts.expand(&call.path, call),
            };
            // The type in `K::load(k)`.
            let owner = match call.path.split_last() {
                Some((_, owner)) if call.held.is_none() => facts.expand(owner, call),
                _ => None,
            };
            let by_glob = facts.glob_path(call);
            for ((t, resolver), counts) in targets.iter().zip(&resolvers).zip(&mut out) {
                let leads = |path: &Option<Vec<&'a str>>| {
                    path.as_ref()
                        .is_some_and(|p| resolver.resolve(p, &at).is_some())
                };
                let named = call.name == t.name;
                let is_target = match (&t.method, call.held) {
                    // The import of a bare name tells what it is.
                    (None, None) if bare => leads(&path) && !facts.shadowed(call, t, file),
                    (None, None) => named && leads(&path),
                    (None, Some(_)) => false,
                    (Some(_), None) => named && leads(&owner),
                    (Some(m), Some(held)) => {
                        named && held.takes(m) && !facts.may_be_value(call) && leads(&path)
                    }
                };
                let Some(count) = counts.get_mut(file) else {
                    continue;
                };
                if is_target {
                    count.calls += 1;
                } else if t.method.is_none() && t.open && named && leads(&by_glob) {
                    count.globbed += 1;
                    count.line = Some(count.line.map_or(call.line, |line| line.min(call.line)));
                }
            }
        }
    }
    Some(out)
}

/// The name of the macro at `path`, if it is one of the [`MACROS`].
fn std_macro<'a>(path: &[&'a str]) -> Option<&'a str> {
    let name = match path {
        [name] => name,
        [krate, name] if STD.contains(krate) => name,
        _ => return None,
    };
    MACROS.contains(name).then_some(*name)
}

/// The path that ends with the name at `end` in a macro's `tokens`, and where
/// it starts. `None` when a part of it is no plain name (`<T>::a`, `::a`).
fn path_before<'a>(tokens: &[Node], end: usize, src: &'a str) -> Option<(usize, Vec<&'a str>)> {
    let segment = |i: usize| {
        let token = *tokens.get(i)?;
        matches!(token.kind(), "identifier" | "crate" | "self" | "super")
            .then(|| plain_text(token, src))?
    };
    let mut start = end;
    let mut path = vec![segment(end)?];
    while start
        .checked_sub(1)
        .and_then(|i| tokens.get(i))
        .is_some_and(|n| n.kind() == "::")
    {
        start = start.checked_sub(2)?;
        path.push(segment(start)?);
    }
    path.reverse();
    Some((start, path))
}

/// The text of the identifier `node`, without a raw one's `r#`.
fn plain_text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    text(node, src).map(|t| t.strip_prefix("r#").unwrap_or(t))
}

/// The inline modules around `item`; `None` inside a function.
fn module_scope<'a>(item: Node, src: &'a str) -> Option<Vec<&'a str>> {
    scope(item, src).and_then(|(scope, nested)| (!nested).then_some(scope))
}

/// The receiver of `callee` (`k.load`), and the path that tells its type.
/// `None` unless it is a parameter of the function around it, or a variable of
/// an earlier `let` around the call, that nothing in there may rebind.
fn receiver<'a>(callee: Node, src: &'a str) -> Option<(Held, Vec<&'a str>)> {
    let value = callee.child_by_field_name("value")?;
    if value.kind() != "identifier" {
        return None;
    }
    let plain = |n: Node| plain_text(n, src);
    let var = plain(value)?;
    let mut function = callee.parent()?;
    while function.kind() != "function_item" {
        if matches!(function.kind(), "const_item" | "static_item" | "mod_item") {
            return None;
        }
        function = function.parent()?;
    }

    let mut bindings = 0;
    let mut todo = vec![function];
    while let Some(n) = todo.pop() {
        match n.kind() {
            "identifier" | "shorthand_field_identifier" => {
                let in_macro = || n.parent().is_some_and(|p| p.kind() == "token_tree");
                if plain(n) == Some(var) && (is_binding(n) || in_macro()) {
                    bindings += 1;
                }
            }
            "const_item" | "static_item" if name(n, "name", src) == Some(var) => bindings += 1,
            _ => {}
        }
        todo.extend(children(n));
    }
    if bindings != 1 {
        return None;
    }

    let binds_var = |n: &Node| {
        n.child_by_field_name("pattern")
            .is_some_and(|p| p.kind() == "identifier" && plain(p) == Some(var))
    };
    let param = children(function.child_by_field_name("parameters")?)
        .into_iter()
        .filter(|p| p.kind() == "parameter")
        .find(binds_var);
    let Some(param) = param else {
        return let_type(let_before(callee, function, binds_var)?, src);
    };
    let mut ty = param.child_by_field_name("type")?;
    let mut via = Via::Value;
    if ty.kind() == "reference_type" {
        let is_mut = children(ty).iter().any(|c| c.kind() == "mutable_specifier");
        via = if is_mut { Via::Mut } else { Via::Ref };
        ty = ty.child_by_field_name("type")?;
    }
    Some((Held::Param(via), type_path(ty, src)?))
}

/// The `let` that `wanted` accepts among those in scope at `node`: before it,
/// in a block around it inside `function`.
fn let_before<'t>(
    node: Node<'t>,
    function: Node<'t>,
    wanted: impl Fn(&Node) -> bool,
) -> Option<Node<'t>> {
    let mut inner = node;
    while inner != function {
        let mut before = inner.prev_sibling();
        while let Some(n) = before {
            if n.kind() == "let_declaration" && wanted(&n) {
                return Some(n);
            }
            before = n.prev_sibling();
        }
        inner = inner.parent()?;
    }
    None
}

/// The variable of the `let` item, and the path that tells its type. `None`
/// when it is not surely a plain type itself, or the `let` has an attribute
/// (`#[cfg]`).
fn let_type<'a>(item: Node, src: &'a str) -> Option<(Held, Vec<&'a str>)> {
    let mut above = item.prev_sibling();
    while let Some(n) = above.filter(Node::is_extra) {
        above = n.prev_sibling();
    }
    if above.is_some_and(|n| n.kind() == "attribute_item") {
        return None;
    }
    let mutable = children(item)
        .iter()
        .any(|c| c.kind() == "mutable_specifier");
    let held = |unit| Held::Let { mutable, unit };
    // A written type decides, whatever the value looks like.
    if let Some(ty) = item.child_by_field_name("type") {
        return Some((held(false), type_path(ty, src)?));
    }
    let value = item.child_by_field_name("value")?;
    match value.kind() {
        "struct_expression" => {
            let ty = value.child_by_field_name("name")?;
            Some((held(false), type_path(ty, src)?))
        }
        "identifier" | "scoped_identifier" => Some((held(true), segments(text(value, src)?))),
        _ => None,
    }
}

/// The path of the type `ty`, if it is no more than that.
fn type_path<'a>(ty: Node, src: &'a str) -> Option<Vec<&'a str>> {
    matches!(ty.kind(), "type_identifier" | "scoped_type_identifier")
        .then(|| text(ty, src).map(segments))?
}

/// Whether unsafe calls are allowed at `node`: closures and `async` blocks
/// inherit that, an item inside a function does not.
fn in_unsafe(node: Node) -> bool {
    let mut parent = node.parent();
    while let Some(n) = parent {
        match n.kind() {
            "unsafe_block" => return true,
            "function_item" => return is_unsafe(n),
            "const_item" | "static_item" | "mod_item" => return false,
            _ => parent = n.parent(),
        }
    }
    false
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
    fn unsafe_functions_are_found_in_the_text() {
        for (src, want) in [
            ("unsafe fn a() {}", &["a"][..]),
            ("pub const unsafe\n  fn r#a() {}", &["a"]),
            ("unsafe extern \"C\" fn a() {}", &["a"]),
            ("unsafe extern fn a() {}", &["a"]),
            ("unsafe extern \"C\" { fn a(); }", &[]),
            ("unsafe extern \"C", &[]),
            ("type F = unsafe fn(i32);", &[]),
            ("not_unsafe fn a() {}", &[]),
            ("unsafe_fn a() {}", &[]),
            ("é unsafe fn é() {}", &["é"]),
            ("unsafe { f() }", &[]),
            ("unsafe", &[]),
        ] {
            let found: Vec<&str> = unsafe_fns(src).into_keys().collect();
            assert_eq!(found, want, "{src}");
        }
    }

    #[test]
    fn the_names_an_import_gives_are_found_in_the_text() {
        for (src, want) in [
            ("use a::load as l;", &["l"][..]),
            ("use a::r#load as l;", &["l"]),
            ("use a::load as r#l;", &["l"]),
            ("use a::{load as\n    l};", &["l"]),
            ("use é::load as é;", &["é"]),
            ("use a::reload as l;", &[]),
            ("use a::loader as l;", &[]),
            ("load assert", &[]),
            ("use a::load;", &[]),
            ("use a::load as", &[]),
            ("use a::load as ", &[]),
            ("load", &[]),
        ] {
            let found: Vec<&str> = aliases(src, &HashSet::from(["load"])).into_iter().collect();
            assert_eq!(found, want, "{src}");
        }
    }

    #[test]
    fn only_a_function_made_unsafe_passes_the_text_gate() {
        let safe = "fn a() { b() }";
        let made = "unsafe fn a() { b() }";
        for (name, base, side, want) in [
            ("made unsafe", safe, made, &["a"][..]),
            ("nothing changed", made, made, &[]),
            ("new block", safe, "fn a() { unsafe { b() } }", &[]),
            ("body edit", made, "unsafe fn a() { c() }", &[]),
            (
                "new function",
                safe,
                "fn a() { b() }\nunsafe fn c() {}",
                &[],
            ),
            ("made safe", made, safe, &[]),
        ] {
            for src in [[base, side, base, side], [base, base, side, side]] {
                let found: Vec<&str> = candidates(&src).into_iter().collect();
                assert_eq!(found, want, "{name}");
            }
        }
        // The merge did not keep it.
        assert!(candidates(&[safe, made, safe, safe]).is_empty());
    }
}
