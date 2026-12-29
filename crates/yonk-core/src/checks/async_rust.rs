//! Part of [`FindingKind::ArityMismatch`]: one side makes a Rust function
//! `async`, the other adds a call that uses its result without `.await`. Git
//! merges this cleanly, but the call now gives a future: using it as the
//! result does not compile, and dropping it means the function never runs.
//!
//! # What counts
//!
//! A free function is followed when every version of the merge defines it once,
//! in the same place, one side made it `async`, and the merge kept that. A
//! call is a *misuse* when a future can't be what its place wants: an operand
//! of arithmetic or a comparison, `?`, a field, a method in [`METHODS`], the
//! value of a `let` with a primitive type (`let n: i32 = load();`), or a
//! statement of its own. A file is reported when the other side added a misuse
//! to it and the merged text has one. The side that made the function `async`
//! must have none at all: otherwise it was broken before the merge, or misread
//! here. A path may start with a module the file imports
//! (`use crate::a; a::load()`).
//!
//! A call that is a whole argument of `println!`, `format!` or `assert_eq!`
//! after the format string or as one of the two compared values is a misuse
//! too: a future is neither `Display` nor `Debug`. So is a whole element of a
//! `vec![..]` whose written type is `Vec<T>` with a `T` known not to be a
//! future: the value of a `let` with that type, or what a function with that
//! return type returns.
//!
//! A method is followed the same way when it is in a plain `impl K` next to a
//! `K` without type parameters. Its calls are those on a parameter, or on a
//! `let` before the call, whose written type is exactly what the method takes:
//! `k: &K` for `&self`, `k: &mut K` for `&mut self` and `k: K` for `self`.
//! Rust then tries the type's own method before any trait's.
//!
//! So is a method of a generic type, when its `impl` is for every `K`: as many
//! type parameters as `K` has, each an argument of `K` once, and no bound or
//! `where` on either (`struct K<T>` with `impl<T> K<T>`). No other `impl` can
//! then have a method of that name. The receiver's type must be written with
//! arguments (`k: &K<u8>`), and the message names the lines of the calls.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a future that is passed on, stored, returned or spawned, a function
//! that may have returned a future already, a function (or a module around it)
//! under `#[cfg]` or an attribute not known to leave it alone (`tokio::main`
//! makes it sync again), a macro that may not be the standard one (an import of
//! its name or a glob import in the file, a `macro_rules!` of its name or a
//! `macro_use` anywhere in the merge), any `#[path]` in the merge, a function
//! whose file may not be its module (`a.rs` beside `a/mod.rs`, or an inline
//! `mod a { .. }` in another file), and a call in a file or item that gives a
//! name in it another meaning. So is a method when a file names both its type and `Deref`, or
//! when a trait or a trait's `impl` has a method of that name. A statement
//! `load();` counts only when the return type is known not to be a future:
//! `Job` may be an alias of one.
//!
//! Known misses:
//!
//! - a call in a condition, an index, `*`, `as` or `+=`, a method not in
//!   [`METHODS`], a `let` with any other type, and a result used through a
//!   variable;
//! - a call in the arguments of any other macro, or of a macro in a macro; and
//!   in the four above a method call, a turbofish, a named argument (`n =
//!   load()`), a call in a larger expression (`load() + 1`), and a `vec![..]`
//!   anywhere else (`f(vec![load()])`);
//! - an import of the function itself with `as`, any import inside a function,
//!   a glob import other than `super::*`, a module or a receiver's type reached
//!   by `super::*`, and a re-export;
//! - `self.load()`, `K::load(&k)`, and a call on a closure parameter or on a
//!   `let` without a type;
//! - a receiver that is not exactly what the method takes (`k: K` for
//!   `&self`), or that a macro in the function also uses;
//! - a macro redefined in a file that is not part of the merge is not seen, so
//!   its arguments are read as the standard one's;
//! - a method of an `impl` in another file or module than its type;
//! - a method of a generic type whose `impl` is for particular arguments
//!   (`impl K<u8>`, `impl<T> K<Vec<T>>`), or where the type or the `impl` has a
//!   bound, a `where`, or a lifetime or const parameter; and a call on a
//!   receiver of a generic type written without arguments (`k: &K`);
//! - a function under `#[cfg]`.
//!
//! # Cost
//!
//! One text scan for `async fn` in the changed files. Only when a side has a
//! new one of a name the base has: one walk of each version of its file, then
//! of the merged files with that name, and then, only if one has a misuse, of
//! the other versions.

use super::paths_rust::{
    children, may_define, name, scope, segments, text, At, Home, Names, Resolver, RustFile,
    Target as Strict, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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

/// Attributes that add to a type but leave its own methods alone.
const HARMLESS_ON_TYPES: &[&str] = &["derive", "non_exhaustive", "repr", "serde"];

/// Methods of common results that a future does not have. Never one that
/// `Future`, `FutureExt`, `TryFutureExt` or every type has, such as `map`,
/// `then`, `map_err`, `and_then`, `unwrap_or_else`, `boxed`, `into` or `poll`.
const METHODS: &[&str] = &[
    "as_bytes",
    "as_str",
    "clone",
    "contains",
    "ends_with",
    "expect",
    "is_empty",
    "is_err",
    "is_none",
    "is_ok",
    "is_some",
    "iter",
    "len",
    "parse",
    "starts_with",
    "to_string",
    "to_vec",
    "trim",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
];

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
    let mut targets = made_async(files, names, opaque)?;
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let macros = redefined_macros(files, opaque);
    // The targets' names that are also a trait's method in some version.
    let mut in_traits = HashSet::new();
    let merged = misuses(files, &targets, &macros, MERGED, &mut in_traits)?;
    let any = |lines: &[Vec<usize>]| lines.iter().any(|l| !l.is_empty());
    let mut called = merged.iter().map(|c| any(c));
    targets.retain(|_| called.next().unwrap_or(false));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let merged = merged.iter().filter(|c| any(c));
    let base = misuses(files, &targets, &macros, BASE, &mut in_traits)?;
    let ours = misuses(files, &targets, &macros, OURS, &mut in_traits)?;
    let theirs = misuses(files, &targets, &macros, THEIRS, &mut in_traits)?;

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
            continue; // The call may be of the trait's.
        }
        let label = match &t.method {
            Some(m) => format!("{}::{}", m.owner, t.name),
            None => t.name.to_string(),
        };
        let counts = merged.iter().zip(other.iter().zip(base));
        for (f, (merged, (other, base))) in files.iter().zip(counts) {
            if !merged.is_empty() && other.len() > base.len() {
                let place = match t.arity() {
                    0 => String::new(),
                    _ => at_lines(merged),
                };
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::ArityMismatch,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message: format!(
                        "{} made `{label}` async, but {} added a call that uses its result \
                         without `.await`{place}",
                        t.side.name(),
                        t.side.other().name(),
                    ),
                });
            }
        }
    }
    Some(out)
}

/// ` (line 2)` or ` (lines 2, 5)`.
fn at_lines(lines: &[usize]) -> String {
    let lines: Vec<String> = BTreeSet::from_iter(lines)
        .into_iter()
        .map(usize::to_string)
        .collect();
    let noun = if lines.len() == 1 { "line" } else { "lines" };
    format!(" ({noun} {})", lines.join(", "))
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Text

/// The functions a side may have made `async`, by a look at the text alone.
fn candidates<'a>(src: &[&'a str; 4]) -> HashSet<&'a str> {
    let [base, ours, theirs, _] = *src;
    let changed = |s: &str| s != base && s.contains("async");
    if !changed(ours) && !changed(theirs) {
        return HashSet::new();
    }
    let [in_base, in_ours, in_theirs, in_merged] = src.map(async_fns);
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

/// How often `async fn NAME` is written, by name, also with `unsafe` or
/// `extern "ABI"` before the `fn`.
fn async_fns(src: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for (i, _) in src.match_indices("async") {
        let (before, rest) = src.split_at(i);
        if before.chars().next_back().is_some_and(is_word) {
            continue;
        }
        if let Some(name) = async_fn(rest) {
            *out.entry(name).or_default() += 1;
        }
    }
    out
}

/// The name of the `async fn` that `text` starts with.
fn async_fn(text: &str) -> Option<&str> {
    let mut rest = keyword(text, "async")?;
    rest = keyword(rest, "unsafe").unwrap_or(rest);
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
    /// How many type parameters the owner has.
    arity: usize,
}

/// A function or method that one side made `async`.
struct Target<'a> {
    name: &'a str,
    /// `None` for a free function.
    method: Option<Method<'a>>,
    /// The file that defines it, and the inline modules around it there.
    file: usize,
    scope: Vec<&'a str>,
    side: MergeSide,
    /// Its result was no future before, so a call that drops it was fine.
    bare_ok: bool,
}

/// Where a function is defined in a file: the inline modules around it, the
/// type it is a method of, and its name.
type Key<'a> = (Vec<&'a str>, Option<&'a str>, &'a str);

/// One definition of a candidate function.
#[derive(Clone, Copy)]
struct Definition {
    is_async: bool,
    returns: Returns,
    /// `None` for a free function.
    via: Option<Via>,
    /// How many type parameters the type it is a method of has.
    arity: usize,
}

/// One declaration of a type in a file.
struct Declared<'a> {
    scope: Vec<&'a str>,
    name: &'a str,
    /// How many type parameters it has. `None` unless it is a struct, enum or
    /// union that is always there and takes any types (see [`type_params`]).
    arity: Option<usize>,
}

/// What a function's declared return type says about its result.
#[derive(Clone, Copy, PartialEq)]
enum Returns {
    /// Not a future.
    Plain,
    /// A type we don't know: it may be an alias of a future.
    Unknown,
    /// It may well be a future.
    Future,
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

    /// How many type parameters a method's type has.
    fn arity(&self) -> usize {
        self.method.as_ref().map_or(0, |m| m.arity)
    }
}

/// The functions only one side made `async`, out of each file's candidate
/// `names`; `None` when a file can't be parsed again.
fn made_async<'a>(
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
            if base.is_async || !merged.is_async {
                continue;
            }
            let (side, calling) = match (ours.is_async, theirs.is_async) {
                (true, false) => (MergeSide::Ours, theirs),
                (false, true) => (MergeSide::Theirs, ours),
                _ => continue,
            };
            let returns = [base.returns, calling.returns];
            if returns.contains(&Returns::Future) {
                continue;
            }
            let method = match (owner, base.via) {
                (None, None) => None,
                (Some(owner), Some(via)) => {
                    let arity = base.arity;
                    let same = [ours, theirs, merged]
                        .iter()
                        .all(|d| d.via == Some(via) && d.arity == arity);
                    if !same
                        || !types.iter().all(|t| is_plain_type(t, &scope, owner, arity))
                        || may_deref(files, opaque, owner)
                    {
                        continue;
                    }
                    Some(Method { owner, via, arity })
                }
                _ => continue,
            };
            if !may_define(opaque, "fn", name) && !module_unclear(files, opaque, file) {
                out.push(Target {
                    name,
                    method,
                    file,
                    scope,
                    side,
                    bare_ok: returns == [Returns::Plain; 2],
                });
            }
        }
    }
    Some(out)
}

/// The inline modules around the function `item`, the type it is a method of,
/// and what it is there: `None` when we can't use it, such as in an `impl` for
/// some arguments of `K` only. `None` for all when it is neither a free
/// function nor in an `impl K` or `impl K<..>`.
#[allow(clippy::type_complexity)]
fn definition<'a>(
    item: Node,
    src: &'a str,
) -> Option<(Vec<&'a str>, Option<&'a str>, Option<Definition>)> {
    let there = always_there(item, src, &[]);
    let is_async = is_async(item);
    let returns = returns(item, src);
    if let (scope, false) = scope(item, src)? {
        let free = Definition {
            is_async,
            returns,
            via: None,
            arity: 0,
        };
        return Some((scope, None, there.then_some(free)));
    }
    let block = item
        .parent()
        .filter(|p| p.kind() == "declaration_list")?
        .parent()
        .filter(|p| p.kind() == "impl_item")?;
    let has = |field| block.child_by_field_name(field).is_some();
    if has("trait") {
        return None;
    }
    let ty = block.child_by_field_name("type")?;
    let (owner, arity) = match ty.kind() {
        "type_identifier" if !has("type_parameters") => (name(block, "type", src)?, Some(0)),
        "generic_type" if ty.child_by_field_name("type")?.kind() == "type_identifier" => {
            (name(ty, "type", src)?, general_arity(block, ty, src))
        }
        _ => return None,
    };
    let (scope, false) = scope(block, src)? else {
        return None;
    };
    let method = self_via(item)
        .zip(arity)
        .filter(|_| there)
        .map(|(via, arity)| Definition {
            is_async,
            returns,
            via: Some(via),
            arity,
        });
    Some((scope, Some(owner), method))
}

/// The names of the type parameters of `item`, a type or an `impl`. `None` when
/// it may not take every type, or has parameters of another kind.
fn type_params<'a>(item: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let Some(params) = item.child_by_field_name("type_parameters") else {
        return Some(Vec::new());
    };
    if children(item).iter().any(|n| n.kind() == "where_clause") {
        return None;
    }
    children(params)
        .into_iter()
        .filter(Node::is_named)
        .map(|p| {
            let any = p.kind() == "type_parameter" && p.child_by_field_name("bounds").is_none();
            name(p, "name", src).filter(|_| any)
        })
        .collect()
}

/// How many arguments the type `ty` of the `impl` `block` has, if they are the
/// parameters of `block`, each once: `impl<A, B> K<B, A>`.
fn general_arity(block: Node, ty: Node, src: &str) -> Option<usize> {
    let params = type_params(block, src)?;
    let arguments = children(ty.child_by_field_name("type_arguments")?);
    let arguments: Vec<&str> = arguments
        .into_iter()
        .filter(Node::is_named)
        .map(|a| text(a, src).filter(|_| a.kind() == "type_identifier"))
        .map(|a| a.map(|a| a.strip_prefix("r#").unwrap_or(a)))
        .collect::<Option<_>>()?;
    let each_once = !params.is_empty()
        && arguments.len() == params.len()
        && params.iter().all(|p| arguments.contains(p));
    each_once.then_some(params.len())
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
    let usable = item.kind() != "type_item" && always_there(item, src, HARMLESS_ON_TYPES);
    Some(Declared {
        scope,
        name: name(item, "name", src)?,
        arity: type_params(item, src).filter(|_| usable).map(|p| p.len()),
    })
}

/// Whether `types` declares `name` in `scope` once, as a type with `arity` type
/// parameters that take any type.
fn is_plain_type(types: &[Declared], scope: &[&str], name: &str, arity: usize) -> bool {
    let mut same = types.iter().filter(|t| t.name == name && t.scope == scope);
    same.next().is_some_and(|t| t.arity == Some(arity)) && same.next().is_none()
}

/// Whether some text of the merge may implement `Deref` for the type `owner`.
fn may_deref(files: &[RustFile], opaque: &[&str], owner: &str) -> bool {
    let mut texts = files
        .iter()
        .flat_map(|f| f.src)
        .chain(opaque.iter().copied());
    texts.any(|t| t.contains("Deref") && mentions(t, owner))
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

/// Whether the function `item` is declared `async`.
fn is_async(item: Node) -> bool {
    children(item)
        .into_iter()
        .filter(|n| n.kind() == "function_modifiers")
        .any(|n| children(n).iter().any(|m| m.kind() == "async"))
}

/// What the return type of the function `item` says.
fn returns(item: Node, src: &str) -> Returns {
    let Some(declared) = item.child_by_field_name("return_type") else {
        return Returns::Plain;
    };
    result(declared, src)
}

/// What a result of the written type `declared` is.
fn result(declared: Node, src: &str) -> Returns {
    let Some(written) = text(declared, src) else {
        return Returns::Future;
    };
    let mut words = written.split(|c| !is_word(c));
    if words.any(|w| w.contains("Future") || matches!(w, "impl" | "dyn")) {
        return Returns::Future;
    }
    let outer = match declared.kind() {
        "unit_type" | "primitive_type" => return Returns::Plain,
        "generic_type" => declared.child_by_field_name("type"),
        _ => Some(declared),
    };
    let known = outer
        .filter(|n| matches!(n.kind(), "type_identifier" | "scoped_type_identifier"))
        .and_then(|n| text(n, src))
        .and_then(|path| segments(path).last().copied())
        .is_some_and(|n| matches!(n, "Result" | "Option" | "Vec" | "String"));
    if known {
        Returns::Plain
    } else {
        Returns::Unknown
    }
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

/// How a call uses its result as something a future is not.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Misuse {
    /// It drops it: `load();`.
    Bare,
    /// It needs the value: `load() + 1`.
    Value,
}

/// The standard macros whose arguments are read.
const MACROS: &[&str] = &["assert_eq", "format", "println", "vec"];

/// A misused call of something with a target's name.
struct Call<'a> {
    name: &'a str,
    /// The written path of the function, or of the type a method is called on.
    path: Vec<&'a str>,
    /// How the receiver of a method call has that type.
    via: Option<Via>,
    /// Whether that type is written with arguments: `K<u8>`.
    generic: bool,
    /// Its line in the file, from 1.
    line: usize,
    misuse: Misuse,
    /// The one of [`MACROS`] it is an argument of.
    in_macro: Option<&'a str>,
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
    /// A glob import that may bring in a macro: any but a `use super::*` in an
    /// inline module, whose parent's imports are in this file.
    other_glob: bool,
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
            other_glob: false,
            types: Vec::new(),
            in_traits: HashSet::new(),
        }
    }

    fn add(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        self.names.add(node, src);
        match node.kind() {
            "call_expression" => self.add_call(node, src, targets),
            "macro_invocation" => self.add_macro(node, src, targets),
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
                "use_wildcard" => {
                    self.local_glob |= scope.is_none();
                    let inline = scope.as_ref().is_some_and(|s| !s.is_empty());
                    let of_super = joined(node.named_child(0)) == ["super"];
                    self.other_glob |= !(inline && of_super);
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
        let Some(misuse) = misuse(node, src) else {
            return;
        };
        let mut via = None;
        let mut generic = false;
        if callee.kind() == "field_expression" {
            let Some((held, ty, with_arguments)) = receiver(callee, src) else {
                return;
            };
            (via, path, generic) = (Some(held), ty, with_arguments);
        }
        if let Some((scope, nested)) = scope(node, src) {
            self.calls.push(Call {
                name,
                path,
                via,
                generic,
                line: callee.end_position().row + 1,
                misuse,
                in_macro: None,
                scope,
                nested,
                item: outermost(node),
            });
        }
    }

    /// Add the calls that are whole arguments of one of [`MACROS`]. Its
    /// arguments are only tokens, so anything but `path(..)` is left out.
    fn add_macro(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        let Some(path) = node.child_by_field_name("macro") else {
            return;
        };
        let path = text(path, src).map(segments).unwrap_or_default();
        let in_macro = match path.as_slice() {
            [m] | ["std" | "core" | "alloc", m] | ["", "std" | "core" | "alloc", m] => *m,
            _ => return,
        };
        if !MACROS.contains(&in_macro) {
            return;
        }
        let parts = children(node);
        let Some(tree) = parts.iter().find(|n| n.kind() == "token_tree") else {
            return;
        };
        if !text(*tree, src).is_some_and(|t| targets.iter().any(|n| mentions(t, n))) {
            return;
        }
        let format_string = match in_macro {
            "vec" if needs_values(node, src) => None,
            "vec" => return,
            "assert_eq" => Some(2),
            _ => Some(0),
        };
        let Some((scope, nested)) = scope(node, src) else {
            return;
        };
        let tokens = children(*tree);
        let [_, tokens @ .., _] = tokens.as_slice() else {
            return;
        };
        let arguments = tokens.split(|t| matches!(t.kind(), "," | ";"));
        for (i, argument) in arguments.enumerate() {
            let path = called_path(argument, src).filter(|_| Some(i) != format_string);
            let Some(path) = path else {
                continue;
            };
            if let Some(name) = path.last().copied().filter(|n| targets.contains(n)) {
                self.calls.push(Call {
                    name,
                    path,
                    via: None,
                    generic: false,
                    line: node.start_position().row + 1,
                    misuse: Misuse::Value,
                    in_macro: Some(in_macro),
                    scope: scope.clone(),
                    nested,
                    item: outermost(node),
                });
            }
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

/// The lines of the misused calls version `v` has, by target and file. `None`
/// when a file can't be parsed again. Adds the names that a trait has a method
/// of to `in_traits`.
fn misuses<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &[Target<'a>],
    redefined: &[&str],
    v: usize,
    in_traits: &mut HashSet<&'a str>,
) -> Option<Vec<Vec<Vec<usize>>>> {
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
    let mut out = vec![vec![Vec::new(); files.len()]; targets.len()];
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !names.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut facts = Facts::new();
        walk(&*f.trees[v].get()?, |node| facts.add(node, src, &names));
        in_traits.extend(&facts.in_traits);
        for call in &facts.calls {
            if call.in_macro.is_some_and(|m| {
                facts.other_glob
                    || redefined.contains(&m)
                    || facts.imports.iter().any(|i| i.alias == m)
            }) {
                continue; // The macro may be another one.
            }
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
            for ((t, resolver), lines) in targets.iter().zip(&resolvers).zip(&mut out) {
                let is_target = call.name == t.name
                    && call.via == t.via()
                    && call.generic == (t.arity() > 0)
                    && (call.misuse == Misuse::Value || t.bare_ok)
                    && !(bare && facts.shadowed(call, t, file))
                    && resolver.resolve(&path, &at).is_some();
                if let Some(lines) = lines.get_mut(file).filter(|_| is_target) {
                    lines.push(call.line);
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
/// type, the type's path, and whether it has type arguments. `None` unless it
/// is a parameter or a `let` with a type of the function around it, and nothing
/// in there may bind it again.
fn receiver<'a>(callee: Node, src: &'a str) -> Option<(Via, Vec<&'a str>, bool)> {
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
    // The one parameter or `let` that binds it, once `bindings` is 1.
    let mut held = None;
    let mut bindings = 0;
    let mut todo = vec![function];
    while let Some(n) = todo.pop() {
        if matches!(n.kind(), "identifier" | "shorthand_field_identifier") {
            let in_macro = || n.parent().is_some_and(|p| p.kind() == "token_tree");
            if plain(n) == Some(var) && (is_binding(n) || in_macro()) {
                bindings += 1;
                held = n
                    .parent()
                    .filter(|p| p.child_by_field_name("pattern") == Some(n));
            }
        }
        todo.extend(children(n));
    }
    if bindings != 1 {
        return None;
    }
    let held = held.filter(|h| match h.kind() {
        "parameter" => h.parent() == function.child_by_field_name("parameters"),
        "let_declaration" => {
            let block = h.parent().filter(|b| b.kind() == "block");
            h.end_byte() <= callee.start_byte()
                && block.is_some_and(|b| callee.end_byte() <= b.end_byte())
        }
        _ => false,
    })?;

    let mut ty = held.child_by_field_name("type")?;
    let mut via = Via::Value;
    if ty.kind() == "reference_type" {
        let is_mut = children(ty).iter().any(|c| c.kind() == "mutable_specifier");
        via = if is_mut { Via::Mut } else { Via::Ref };
        ty = ty.child_by_field_name("type")?;
    }
    let generic = ty.kind() == "generic_type";
    if generic {
        ty = ty.child_by_field_name("type")?;
    }
    matches!(ty.kind(), "type_identifier" | "scoped_type_identifier")
        .then(|| text(ty, src).map(|t| (via, segments(t), generic)))?
}

/// Those of [`MACROS`] that some text of the merge may define itself.
fn redefined_macros(files: &[RustFile], opaque: &[&str]) -> Vec<&'static str> {
    let texts = || {
        let parsed = files.iter().flat_map(|f| f.src);
        parsed.chain(opaque.iter().copied())
    };
    let any = texts().any(|t| t.contains("macro_use"));
    let defined = |m: &str| texts().any(|t| defines_macro(t, m));
    let macros = MACROS.iter().copied();
    macros.filter(|m| any || defined(m)).collect()
}

/// Whether `src` has the text `macro_rules! NAME`.
fn defines_macro(src: &str, name: &str) -> bool {
    src.split("macro_rules").skip(1).any(|rest| {
        let rest = rest.trim_start().strip_prefix('!').map(str::trim_start);
        rest.map(|r| r.strip_prefix("r#").unwrap_or(r))
            .is_some_and(|r| keyword(r, name).is_some())
    })
}

/// The path that is called if `tokens` are exactly `path(..)`.
fn called_path<'a>(tokens: &[Node], src: &'a str) -> Option<Vec<&'a str>> {
    let (arguments, path) = tokens.split_last()?;
    let is_call = arguments.kind() == "token_tree"
        && arguments.child(0).is_some_and(|open| open.kind() == "(");
    let is_path = path.len() % 2 == 1
        && path.iter().enumerate().all(|(i, n)| match n.kind() {
            "identifier" | "self" | "super" | "crate" => i % 2 == 0,
            "::" => i % 2 == 1,
            _ => false,
        });
    let range = path.first()?.start_byte()..path.last()?.end_byte();
    let written = src.get(range).filter(|_| is_call && is_path)?;
    Some(segments(written))
}

/// Whether the `vec![..]` at `invocation` must be a `Vec` of something that is
/// not a future, by the type written for it.
fn needs_values(invocation: Node, src: &str) -> bool {
    written_type(invocation).is_some_and(|ty| is_vec_of_values(ty, src))
}

/// The type written for the value `node`: its `let`'s, or the return type of
/// the function that returns it.
fn written_type(node: Node) -> Option<Node> {
    let (node, parent) = unwrapped(node)?;
    let function = match parent.kind() {
        "let_declaration" => {
            let is_value = parent.child_by_field_name("value") == Some(node);
            return parent.child_by_field_name("type").filter(|_| is_value);
        }
        "block" => {
            let mut next = node.next_sibling();
            while let Some(extra) = next.filter(Node::is_extra) {
                next = extra.next_sibling();
            }
            let function = parent
                .parent()
                .filter(|_| next.is_some_and(|n| n.kind() == "}"))?;
            function
                .child_by_field_name("body")
                .filter(|body| *body == parent && function.kind() == "function_item")?;
            function
        }
        "return_expression" => {
            let mut around = parent.parent()?;
            while around.kind() != "function_item" {
                if matches!(
                    around.kind(),
                    "closure_expression" | "async_block" | "gen_block"
                ) {
                    return None;
                }
                around = around.parent()?;
            }
            around
        }
        _ => return None,
    };
    function.child_by_field_name("return_type")
}

/// Whether `ty` is `Vec<T>` with a `T` that is known not to be a future.
fn is_vec_of_values(ty: Node, src: &str) -> bool {
    let is_vec = ty.kind() == "generic_type"
        && ty
            .child_by_field_name("type")
            .and_then(|n| text(n, src))
            .is_some_and(|path| segments(path).last() == Some(&"Vec"));
    let Some(arguments) = ty.child_by_field_name("type_arguments").filter(|_| is_vec) else {
        return false;
    };
    let mut arguments = children(arguments);
    arguments.retain(Node::is_named);
    matches!(arguments.as_slice(), [of] if result(*of, src) == Returns::Plain)
}

/// `node` with the parentheses around it, and the parent of that.
fn unwrapped(mut node: Node) -> Option<(Node, Node)> {
    let mut parent = node.parent()?;
    while parent.kind() == "parenthesized_expression" {
        node = parent;
        parent = node.parent()?;
    }
    Some((node, parent))
}

/// How `call` misuses its result if that is a future; `None` when it may not.
fn misuse(call: Node, src: &str) -> Option<Misuse> {
    let (node, parent) = unwrapped(call)?;
    let is_misuse = match parent.kind() {
        "expression_statement" => return Some(Misuse::Bare),
        "try_expression" => true,
        // Any other written type may be an alias of a future.
        "let_declaration" => {
            parent.child_by_field_name("value") == Some(node)
                && parent
                    .child_by_field_name("type")
                    .is_some_and(|t| t.kind() == "primitive_type")
        }
        "unary_expression" => parent
            .child(0)
            .is_some_and(|op| matches!(op.kind(), "-" | "!")),
        // A type of the user's own on the left may take a future with others.
        "binary_expression" => {
            parent.child_by_field_name("left") == Some(node)
                || parent.child_by_field_name("operator").is_some_and(|op| {
                    matches!(
                        op.kind(),
                        "+" | "-"
                            | "*"
                            | "/"
                            | "%"
                            | "=="
                            | "!="
                            | "<"
                            | "<="
                            | ">"
                            | ">="
                            | "&&"
                            | "||"
                    )
                })
        }
        "field_expression" => {
            !is_method(parent)
                || parent
                    .child_by_field_name("field")
                    .and_then(|n| text(n, src))
                    .is_some_and(|n| METHODS.contains(&n))
        }
        _ => false,
    };
    is_misuse.then_some(Misuse::Value)
}

/// Whether `field` names a method that is called, not a field that is read.
fn is_method(field: Node) -> bool {
    field.parent().is_some_and(|p| {
        matches!(p.kind(), "call_expression" | "generic_function")
            && p.child_by_field_name("function") == Some(field)
    })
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
    fn async_functions_are_found_in_the_text() {
        for (src, want) in [
            ("async fn a() {}", &["a"][..]),
            ("pub async\n  fn r#a() {}", &["a"]),
            ("async unsafe fn a() {}", &["a"]),
            ("async extern \"C\" fn a() {}", &["a"]),
            ("async unsafe extern fn a() {}", &["a"]),
            ("async unsafe extern \"C", &[]),
            ("not_async fn a() {}", &[]),
            ("async_fn a() {}", &[]),
            ("é async fn é() {}", &["é"]),
            ("async { f() }", &[]),
            ("async move { f() }", &[]),
            ("async || f()", &[]),
            ("async", &[]),
        ] {
            let found: Vec<&str> = async_fns(src).into_keys().collect();
            assert_eq!(found, want, "{src}");
        }
    }

    #[test]
    fn only_a_function_made_async_passes_the_text_gate() {
        let sync = "fn a() { b() }";
        let made = "async fn a() { b() }";
        let method = "impl K { fn a(&self) { b() } }";
        let made_method = "impl K { async fn a(&self) { b() } }";
        let edited_method = "impl K { async fn a(&self) { c() } }";
        for (name, base, side, want) in [
            ("made async", sync, made, &["a"][..]),
            ("nothing changed", made, made, &[]),
            ("new block", sync, "fn a() { async { b() } }", &[]),
            ("new move block", sync, "fn a() { async move { b() } }", &[]),
            ("body edit", made, "async fn a() { c() }", &[]),
            ("new function", sync, "fn a() { b() }\nasync fn c() {}", &[]),
            ("made sync", made, sync, &[]),
            ("method made async", method, made_method, &["a"]),
            ("method body edit", made_method, edited_method, &[]),
        ] {
            for src in [[base, side, base, side], [base, base, side, side]] {
                let found: Vec<&str> = candidates(&src).into_iter().collect();
                assert_eq!(found, want, "{name}");
            }
        }
        // The merge did not keep it.
        assert!(candidates(&[sync, made, sync, sync]).is_empty());
    }
}
