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
//! (`use crate::a; a::load()`).
//!
//! A method is followed the same way when it is in a plain `impl K` next to a
//! `K` without type parameters. Its calls are those on a parameter whose
//! written type is exactly what the method takes: `k: &K` for `&self`,
//! `k: &mut K` for `&mut self` and `k: K` for `self`. Rust then tries the
//! type's own method before any trait's.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a function (or a module around it) under `#[cfg]` or an attribute not
//! known to leave it alone, any `#[path]` in the merge, and a call in a file or
//! item that gives a name in it another meaning. So is a method when a file
//! names both its type and `Deref`, or when a trait or a trait's `impl` has a
//! method of that name.
//!
//! Known misses:
//!
//! - a call in a macro's arguments;
//! - an import of the function itself with `as`, any import inside a function,
//!   a glob import other than `super::*`, and a re-export;
//! - `self.load()`, `K::load(&k)`, and a call on a `let` or closure parameter;
//! - a receiver that is not exactly what the method takes (`k: K` for
//!   `&self`), or that a macro in the function also uses;
//! - a method of a generic type, or of an `impl` in another file or module
//!   than its type;
//! - a receiver whose type is reached by `super::*`.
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
    // The targets' names that are also a trait's method in some version.
    let mut in_traits = HashSet::new();
    let merged = outside(files, &targets, MERGED, &mut in_traits)?;
    let mut called = merged.iter().map(|c| c.iter().any(|&n| n > 0));
    targets.retain(|_| called.next().unwrap_or(false));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let merged = merged.iter().filter(|c| c.iter().any(|&n| n > 0));
    let base = outside(files, &targets, BASE, &mut in_traits)?;
    let ours = outside(files, &targets, OURS, &mut in_traits)?;
    let theirs = outside(files, &targets, THEIRS, &mut in_traits)?;

    let mut out = Vec::new();
    let counts = merged.zip(&base).zip(ours.iter().zip(&theirs));
    for (t, ((merged, base), (ours, theirs))) in targets.iter().zip(counts) {
        let (side, other) = match t.side {
            MergeSide::Ours => (ours, theirs),
            MergeSide::Theirs => (theirs, ours),
        };
        if side.iter().any(|&n| n > 0) {
            continue; // Broken before the merge.
        }
        if t.method.is_some() && in_traits.contains(t.name) {
            continue; // The call may be of the trait's.
        }
        let label = match &t.method {
            Some(m) => format!("{}::{}", m.owner, t.name),
            None => t.name.to_string(),
        };
        let counts = merged.iter().zip(other.iter().zip(base));
        for (f, (&merged, (other, base))) in files.iter().zip(counts) {
            if merged > 0 && other > base {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message: format!(
                        "{} made `{label}` unsafe, but {} added a call outside an `unsafe` block",
                        t.side.name(),
                        t.side.other().name(),
                    ),
                });
            }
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

/// What a target that is a method belongs to.
struct Method<'a> {
    owner: &'a str,
    via: Via,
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

    fn via(&self) -> Option<Via> {
        self.method.as_ref().map(|m| m.via)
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
}

/// One declaration of a type in a file.
struct Declared<'a> {
    scope: Vec<&'a str>,
    name: &'a str,
    /// Whether it is a plain struct, enum or union that is always there.
    plain: bool,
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
                    Some(Method { owner, via })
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
    if let (scope, false) = scope(item, src)? {
        let free = Definition {
            is_unsafe,
            via: None,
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

/// A call outside `unsafe` of something with a target's name.
struct Call<'a> {
    name: &'a str,
    /// The written path of the function, or of the type a method is called on.
    path: Vec<&'a str>,
    /// How the receiver of a method call has that type.
    via: Option<Via>,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// Inside another item of that module (a function, an `impl`).
    nested: bool,
    /// The [`outermost`] item around it.
    item: usize,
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
    /// A glob import inside a function.
    local_glob: bool,
    /// Modules and types: the name, and the inline modules around it (`None`
    /// inside a function, and for a type parameter).
    types: Vec<(&'a str, Option<Vec<&'a str>>)>,
    /// The targets' names that a trait or a trait's `impl` has a method of.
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
            "identifier" | "shorthand_field_identifier" => {
                let name = text(node, src).map(|n| n.strip_prefix("r#").unwrap_or(n));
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
                "use_wildcard" => self.local_glob |= scope.is_none(),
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
                scope,
                nested,
                item: outermost(node),
            });
        }
    }

    /// The path of `call` with an imported first name written out, as
    /// [`Resolver`] needs it. `None` when that name's meaning is unclear.
    fn expand(&self, call: &Call<'a>) -> Option<Vec<&'a str>> {
        let (first, rest) = call.path.split_first()?;
        if matches!(*first, "crate" | "self" | "super") {
            return Some(call.path.clone());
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
            _ => call.path.clone(),
        })
    }

    /// Whether a bare call of `t`'s name in `file` may be of something that
    /// [`Resolver`] doesn't know.
    fn shadowed(&self, call: &Call<'a>, t: &Target<'a>, file: usize) -> bool {
        let is_target =
            |scope: &Option<Vec<&str>>| file == t.file && scope.as_ref() == Some(&t.scope);
        self.bound.contains(&(call.item, t.name))
            || self
                .values
                .iter()
                .any(|(name, scope)| *name == t.name && !is_target(scope))
    }
}

/// How many calls outside `unsafe` version `v` has, by target and file. `None`
/// when a file can't be parsed again. Adds the names that a trait has a method
/// of to `in_traits`.
fn outside<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &[Target<'a>],
    v: usize,
    in_traits: &mut HashSet<&'a str>,
) -> Option<Vec<Vec<usize>>> {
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
    let mut out = vec![vec![0; files.len()]; targets.len()];
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !names.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut facts = Facts::new();
        walk(&*f.trees[v].get()?, |node| facts.add(node, src, &names));
        in_traits.extend(&facts.in_traits);
        for call in &facts.calls {
            let at = At {
                v,
                file,
                names: &facts.names,
                scope: call.scope.clone(),
                nested: call.nested,
            };
            let bare = call.via.is_none() && call.path.len() == 1;
            let path = match bare {
                true => Some(call.path.clone()),
                false => facts.expand(call),
            };
            let Some(path) = path else {
                continue;
            };
            for ((t, resolver), counts) in targets.iter().zip(&resolvers).zip(&mut out) {
                let is_target = call.name == t.name
                    && call.via == t.via()
                    && !(bare && facts.shadowed(call, t, file))
                    && resolver.resolve(&path, &at).is_some();
                if let Some(n) = counts.get_mut(file).filter(|_| is_target) {
                    *n += 1;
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

/// The written type of the receiver of `callee` (`k.load`): how it holds the
/// type, and the type's path. `None` unless it is a parameter of the function
/// around it that nothing in there may rebind.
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
    let is_var = |n: Node| n.kind() == "identifier" && plain(n) == Some(var);
    let param = children(function.child_by_field_name("parameters")?)
        .into_iter()
        .filter(|p| p.kind() == "parameter")
        .find(|p| p.child_by_field_name("pattern").is_some_and(is_var))?;

    let mut bindings = 0;
    let mut todo = vec![function];
    while let Some(n) = todo.pop() {
        if matches!(n.kind(), "identifier" | "shorthand_field_identifier") {
            let in_macro = || n.parent().is_some_and(|p| p.kind() == "token_tree");
            if plain(n) == Some(var) && (is_binding(n) || in_macro()) {
                bindings += 1;
            }
        }
        todo.extend(children(n));
    }
    if bindings != 1 {
        return None;
    }

    let mut ty = param.child_by_field_name("type")?;
    let mut via = Via::Value;
    if ty.kind() == "reference_type" {
        let is_mut = children(ty).iter().any(|c| c.kind() == "mutable_specifier");
        via = if is_mut { Via::Mut } else { Via::Ref };
        ty = ty.child_by_field_name("type")?;
    }
    matches!(ty.kind(), "type_identifier" | "scoped_type_identifier")
        .then(|| text(ty, src).map(|t| (via, segments(t))))?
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
