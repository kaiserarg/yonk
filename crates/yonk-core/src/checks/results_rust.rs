//! Part of [`FindingKind::ArityMismatch`]: one side makes a Rust function
//! return a `Result` or `Option` where it returned a plain value, and the
//! other adds a call that uses the plain value (`load() + 1`). Or one side
//! makes it return the plain value, and the other adds a call with `?`,
//! `.unwrap()` or `.expect(..)`. Or one side makes it return a plain value or
//! the other wrapper, and the other matches a call against the old one (`if let
//! Some(x) = load()`). Git merges all of them cleanly, and none compiles.
//!
//! # What counts
//!
//! A free function is followed when every version of the merge defines it once,
//! in the same place, only one side changed its written return type, and the
//! merge kept that. Each of the two types must be *plain* (a number, `bool`,
//! `char`, `String` or `()`) or *wrapped* (`Result<T, E>` or `Option<T>`, also
//! as `std::result::Result<T, E>`), and they may not both be plain, both a
//! `Result` or both an `Option`. No crate can implement an operator between a
//! literal and a wrapped type, or `?` for a plain type.
//!
//! Once a plain type is wrapped, these new uses of a call are reported:
//!
//! - an operand of `-` or `!`, of `&&` or `||`, of `as`, or of any other binary
//!   operator whose other operand is a literal (`load() + 1`, `"a" == load()`);
//! - the last expression of a function whose own written return type is plain,
//!   and `return load();` in one;
//! - the value of a `let` with the old type written out, when the call names the
//!   function by a path (`let x: u32 = crate::a::load();`).
//!
//! Once a wrapped type is plain, these are: `load()?`, `load().unwrap()` and
//! `load().expect(..)`.
//!
//! Once an `Option` is plain or a `Result`, so is a call matched directly
//! against `Some(..)` or `None`; once a `Result` is plain or an `Option`, one
//! matched against `Ok(..)` or `Err(..)`. That is the value of an `if let`, a
//! `while let`, a `let .. else` without a type, or a `match` with such an arm.
//!
//! A file is reported when the other side added such a use to it and the merged
//! text has one. The side that changed the type must have none at all:
//! otherwise it was broken before the merge, or misread here. A path may start
//! with a module the file imports (`use crate::a; a::load()`).
//!
//! A method is followed the same way (`k.load() + 1`, `k.load().unwrap()`) when
//! every version declares it `pub`, in a plain `impl K` next to a `K`
//! without type parameters. Its calls are those on a parameter, or on a `let` before the call, whose written
//! type is exactly what the method takes: `k: &K` for `&self`, `k: &mut K` for
//! `&mut self` and `k: K` for `self`. Rust then tries the type's own method
//! before any trait's, but only if the caller may see it: it skips a private one
//! and calls the trait's. A `pub` one is seen wherever its type is.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - any other return type: an alias (`io::Result<T>`, `Result<T>`), `impl
//!   Trait`, a reference, a type of the user's own; and a type whose name the
//!   file declares or imports itself, or may import with a glob next to the
//!   function;
//! - a function (or a module around it) under `#[cfg]` or an attribute not known
//!   to leave it alone, an `async fn`, any `#[path]` in the merge, and a
//!   function whose file may not be its module (`a.rs` beside `a/mod.rs`, or an
//!   inline `mod a { .. }` in another file);
//! - a call under such an attribute (`#[test]` and `#[cfg(test)]` are fine), and
//!   one in a file or item that gives a name in it another meaning;
//! - `.unwrap()` and `.expect(..)` when a text of the merge has a function of
//!   either name: it may be a trait's, for plain types;
//! - a pattern when the file declares or imports one of the two names (`Some` and
//!   `None`, or `Ok` and `Err`) itself, or may import it with a glob in the same
//!   module; and a `match` arm with an attribute;
//! - a method that is not plainly `pub` (private, `pub(crate)`, `pub(super)`): a
//!   call may be of a trait's method, from a file that is not in the merge;
//! - a method when a file names both its type and `Deref`, or when a trait or a
//!   trait's `impl` has a method of that name.
//!
//! Known misses:
//!
//! - `async fn`, and `?` after a `Result` that became an `Option` or the other
//!   way around;
//! - a call that is passed on, or used through a variable, in a condition (`if
//!   load()`), or with `+=`;
//! - a wrapped type matched as the old plain one (`match load() { 1 => .. }`);
//! - `match &load()`, `matches!(load(), Some(_))`, a constructor with a path
//!   (`Option::Some(x)`), one that is not the whole pattern (`y @ Some(_)`), `let
//!   Ok(x) = load();` without an `else`, and a `let .. else` with a type;
//! - a bare call in a `let` with a type (`use crate::a::load; let x: u32 =
//!   load();`), and a `let` whose type is not the old one as written: `u64` for
//!   an old `u32` was broken before, and any other name may be an alias;
//! - `self.load()`, `K::load(&k)`, and a call on a closure parameter, on a `let`
//!   without a type, or on any other expression;
//! - a receiver that is not exactly what the method takes (`k: K` for `&self`),
//!   that a macro in the function also uses, or whose name is bound again there
//!   (`if let Some(k) = k.load()`);
//! - a method of a generic type, or of an `impl` in another file or module than
//!   its type;
//! - an operator whose other operand is no literal (`load() + x`, `load() ==
//!   other()`): it may be valid with two `Result`s, or by the user's own `impl`;
//! - a last expression inside an `if`, a `match` or a block;
//! - any call in the arguments of a macro;
//! - an import of the function itself with `as`, any import inside a function,
//!   a glob import other than `super::*`, and a re-export.
//!
//! A trait with an `unwrap` in a file that is not part of the merge is not seen,
//! nor is a type that a macro declares.
//!
//! # Cost
//!
//! One text scan for `fn` in the changed files that name `Result` or `Option`.
//! Only when a side changed a return type to, from or between those: one walk of
//! each version of its file, then of the merged files with that name, and then,
//! only if one has such a use, of the other versions.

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

/// Attributes that add to a type but leave its own methods alone.
const HARMLESS_ON_TYPES: &[&str] = &["derive", "non_exhaustive", "repr", "serde"];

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
    let own_unwrap = files
        .iter()
        .flat_map(|f| f.src)
        .chain(opaque.iter().copied())
        .any(defines_unwrap);
    // The targets' names that are also a trait's method in some version.
    let mut in_traits = HashSet::new();
    let has_site = |uses: &[Uses]| uses.iter().any(|u| !u.sites.is_empty());
    let mut merged = misuses(files, &targets, own_unwrap, MERGED, &mut in_traits)?;
    let mut called = merged.iter().map(|uses| has_site(uses));
    targets.retain(|_| called.next().unwrap_or(false));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    merged.retain(|uses| has_site(uses));
    let base = misuses(files, &targets, own_unwrap, BASE, &mut in_traits)?;
    let ours = misuses(files, &targets, own_unwrap, OURS, &mut in_traits)?;
    let theirs = misuses(files, &targets, own_unwrap, THEIRS, &mut in_traits)?;

    let mut out = Vec::new();
    let uses = merged.iter().zip(&base).zip(ours.iter().zip(&theirs));
    for (t, ((merged, base), (ours, theirs))) in targets.iter().zip(uses) {
        let (side, other) = match t.side {
            MergeSide::Ours => (ours, theirs),
            MergeSide::Theirs => (theirs, ours),
        };
        if has_site(side) || side.iter().any(|u| u.unreported_let) {
            continue; // Broken before the merge.
        }
        if t.method.is_some() && in_traits.contains(t.name) {
            continue; // The call may be of the trait's.
        }
        let uses = merged.iter().zip(other.iter().zip(base));
        for (f, (merged, (other, base))) in files.iter().zip(uses) {
            let first = merged.sites.iter().min_by_key(|(line, _)| *line);
            if let Some(&first) = first.filter(|_| other.sites.len() > base.sites.len()) {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::ArityMismatch,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message: message(t, first),
                });
            }
        }
    }
    Some(out)
}

/// What to say about `t`, whose first new misuse in a file is on `line`.
fn message(t: &Target, (line, misuse): (usize, Misuse)) -> String {
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let usage = match misuse {
        Misuse::Operand | Misuse::Tail | Misuse::Let => {
            format!("uses its result as `{}`", one_line(t.old.text))
        }
        Misuse::Try | Misuse::Unwrap => {
            "uses `?`, `.unwrap()` or `.expect(..)` on its result".to_string()
        }
        Misuse::Pattern(Wrapper::Option) => {
            "matches its result with `Some(..)` or `None`".to_string()
        }
        Misuse::Pattern(Wrapper::Result) => {
            "matches its result with `Ok(..)` or `Err(..)`".to_string()
        }
    };
    let label = match &t.method {
        Some(m) => format!("{}::{}", m.owner, t.name),
        None => t.name.to_string(),
    };
    let has_line = t.method.is_some() || matches!(misuse, Misuse::Let | Misuse::Pattern(_));
    let place = match has_line {
        true => format!(" (line {line})"),
        false => String::new(),
    };
    format!(
        "{} made `{label}` return `{}`, but {} added a call that {usage}{place}",
        t.side.name(),
        one_line(t.new.text),
        t.side.other().name(),
    )
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Text

/// The functions whose return type a side may have changed to, from or between
/// `Result` and `Option`, by a look at the text alone.
fn candidates<'a>(src: &[&'a str; 4]) -> HashSet<&'a str> {
    let [base, ours, theirs, _] = *src;
    let sides = || [ours, theirs].into_iter().filter(|s| *s != base);
    if sides().next().is_none() || !(is_wrapped(base) || sides().any(is_wrapped)) {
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
            let swapped = |wrapped| {
                removed.iter().any(|t| is_wrapped(t) != wrapped)
                    && added.iter().any(|t| is_wrapped(t) == wrapped)
            };
            let rewrapped = || {
                let mut old = removed.iter().filter_map(|t| wrapper(t));
                old.any(|old| added.iter().filter_map(|t| wrapper(t)).any(|w| w != old))
            };
            if swapped(true) || swapped(false) || rewrapped() {
                out.insert(name);
            }
        }
    }
    out
}

fn is_wrapped(text: &str) -> bool {
    text.contains("Result") || text.contains("Option")
}

/// The wrapper that the written type `text` seems to be.
fn wrapper(text: &str) -> Option<Wrapper> {
    let path = text.split('<').next()?;
    match path.rsplit("::").next()?.trim() {
        "Result" => Some(Wrapper::Result),
        "Option" => Some(Wrapper::Option),
        _ => None,
    }
}

/// What `from` has more of than `of`.
fn without<'a>(from: &[&'a str], of: &[&str]) -> Vec<&'a str> {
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

/// The written return types of the functions in `src`, by name; `""` for none.
fn signatures(src: &str) -> HashMap<&str, Vec<&str>> {
    let mut out: HashMap<&str, Vec<&str>> = HashMap::new();
    for (name, rest) in functions(src) {
        if let Some(returns) = return_text(rest) {
            out.entry(name).or_default().push(returns);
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

/// The return type in `rest`, the text after a function's name.
fn return_text(rest: &str) -> Option<&str> {
    let mut rest = rest.trim_start();
    if rest.starts_with('<') {
        rest = after_group(rest, '<', '>')?.trim_start();
    }
    if !rest.starts_with('(') {
        return None;
    }
    let rest = after_group(rest, '(', ')')?.trim_start();
    let Some(returns) = rest.strip_prefix("->") else {
        return Some("");
    };
    let mut before = ' ';
    let end = returns.char_indices().find(|&(i, c)| {
        let starts_word = !is_word(before);
        before = c;
        matches!(c, '{' | ';') || (starts_word && keyword(&returns[i..], "where").is_some())
    });
    end.map(|(i, _)| returns[..i].trim())
}

/// What follows the group that `text` starts with. The `>` of `->` closes
/// nothing.
fn after_group(text: &str, open: char, close: char) -> Option<&str> {
    let mut depth = 0usize;
    let mut before = ' ';
    for (i, c) in text.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close && !(c == '>' && before == '-') {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return text.get(i + c.len_utf8()..);
            }
        }
        before = c;
    }
    None
}

/// Whether `src` may give plain types an `unwrap` or `expect` of its own.
fn defines_unwrap(src: &str) -> bool {
    (src.contains("unwrap") || src.contains("expect"))
        && functions(src).any(|(name, _)| matches!(name, "unwrap" | "expect"))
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

/// A standard type that holds a value or none.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wrapper {
    Result,
    Option,
}

impl Wrapper {
    /// The names its values are matched with.
    fn constructors(self) -> [&'static str; 2] {
        match self {
            Wrapper::Result => ["Ok", "Err"],
            Wrapper::Option => ["Some", "None"],
        }
    }
}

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

/// A function or method whose return type one side changed.
struct Target<'a> {
    name: &'a str,
    /// `None` for a free function.
    method: Option<Method<'a>>,
    /// The file that defines it, and the inline modules around it there.
    file: usize,
    scope: Vec<&'a str>,
    side: MergeSide,
    /// The return types; never of the same [`Kind`].
    old: Returns<'a>,
    new: Returns<'a>,
}

/// What a written type is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A primitive type, `String` or `()`.
    Plain,
    /// The standard `Result` or `Option`.
    Wrapped(Wrapper),
}

/// A known written type. It only is what it looks like when nothing in the file
/// [hides](Facts::hides) `name`.
#[derive(Clone, Copy, PartialEq)]
struct Returns<'a> {
    kind: Kind,
    text: &'a str,
    /// The first name in it; `None` for `()`.
    name: Option<&'a str>,
}

/// Where a function is defined in a file: the inline modules around it, the
/// type it is a method of, and its name.
type Key<'a> = (Vec<&'a str>, Option<&'a str>, &'a str);

/// One definition of a candidate function.
#[derive(Clone, Copy)]
struct Definition<'a> {
    returns: Returns<'a>,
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

/// The functions whose return type only one side changed, out of each file's
/// candidate `names`; `None` when a file can't be parsed again.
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
        let mut found: BTreeMap<Key<'a>, [Vec<Option<Definition<'a>>>; 4]> = BTreeMap::new();
        let mut types: [Vec<Declared<'a>>; 4] = Default::default();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            let mut facts = Facts::new();
            let mut here = Vec::new();
            walk(&*f.trees[v].get()?, |node| {
                facts.add(node, src, &HashSet::new());
                match node.kind() {
                    "function_item" => {
                        let name = name(node, "name", src).filter(|n| names.contains(n));
                        if let Some(name) = name {
                            here.extend(definition(node, src).map(|(s, o, d)| ((s, o, name), d)));
                        }
                    }
                    "struct_item" | "enum_item" | "union_item" | "type_item" => {
                        types[v].extend(declared(node, src));
                    }
                    _ => {}
                }
            });
            for (key, definition) in here {
                let definition = definition.filter(|d| !facts.hides(&d.returns, &key.0));
                found.entry(key).or_default()[v].push(definition);
            }
        }
        for ((scope, owner, name), definitions) in found {
            let [[Some(base)], [Some(ours)], [Some(theirs)], [Some(merged)]] =
                definitions.each_ref().map(Vec::as_slice)
            else {
                continue;
            };
            let same_via = [ours, theirs, merged].iter().all(|d| d.via == base.via);
            let via = base.via;
            let [base, ours, theirs, merged] = [base, ours, theirs, merged].map(|d| d.returns);
            let (side, new) = match (ours == base, theirs == base) {
                (false, true) => (MergeSide::Ours, ours),
                (true, false) => (MergeSide::Theirs, theirs),
                _ => continue,
            };
            if base.kind == new.kind {
                continue;
            }
            let method = match (owner, via) {
                (None, None) => None,
                (Some(owner), Some(via)) => {
                    if !same_via
                        || !types.iter().all(|t| is_plain_type(t, &scope, owner))
                        || may_deref(files, opaque, owner)
                    {
                        continue;
                    }
                    Some(Method { owner, via })
                }
                _ => continue,
            };
            if merged == new
                && !may_define(opaque, "fn", name)
                && !module_unclear(files, opaque, file)
            {
                out.push(Target {
                    name,
                    method,
                    file,
                    scope,
                    side,
                    old: base,
                    new,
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
) -> Option<(Vec<&'a str>, Option<&'a str>, Option<Definition<'a>>)> {
    let usable = !is_async(item) && always_there(item, src, |_| false);
    let returns = returns(item, src).filter(|_| usable);
    if let (scope, false) = scope(item, src)? {
        let free = returns.map(|returns| Definition { returns, via: None });
        return Some((scope, None, free));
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
    // Where a call can't see the method, Rust takes a trait's of that name.
    let method = returns
        .filter(|_| is_pub(item, src))
        .zip(self_via(item))
        .map(|(returns, via)| Definition {
            returns,
            via: Some(via),
        });
    Some((scope, Some(name(block, "type", src)?), method))
}

/// Whether `item` is declared `pub`, without a restriction like `pub(crate)`.
fn is_pub(item: Node, src: &str) -> bool {
    children(item)
        .into_iter()
        .any(|n| n.kind() == "visibility_modifier" && text(n, src) == Some("pub"))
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
            && always_there(item, src, is_harmless_on_types),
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

/// Whether the text `attribute` (`derive(Debug)`) is one of
/// [`HARMLESS_ON_TYPES`].
fn is_harmless_on_types(attribute: &str) -> bool {
    let end = attribute.find(|c| !is_word(c)).unwrap_or(attribute.len());
    let (path, rest) = attribute.split_at(end);
    HARMLESS_ON_TYPES.contains(&path) && !rest.trim_start().starts_with("::")
}

/// What the function `item` returns; `None` for a type we don't know.
fn returns<'a>(item: Node, src: &'a str) -> Option<Returns<'a>> {
    let Some(ty) = item.child_by_field_name("return_type") else {
        return Some(Returns {
            kind: Kind::Plain,
            text: "()",
            name: None,
        });
    };
    known_type(ty, src)
}

/// What the written type `ty` is; `None` for one we don't know.
fn known_type<'a>(ty: Node, src: &'a str) -> Option<Returns<'a>> {
    let written = text(ty, src)?;
    let (kind, name) = match ty.kind() {
        "unit_type" => (Kind::Plain, None),
        "primitive_type" if written != "str" => (Kind::Plain, Some(written)),
        "type_identifier" if written == "String" => (Kind::Plain, Some(written)),
        "generic_type" => {
            let path = segments(text(ty.child_by_field_name("type")?, src)?);
            let mut arguments = children(ty.child_by_field_name("type_arguments")?);
            arguments.retain(Node::is_named);
            let wrapper = match (path.as_slice(), arguments.len()) {
                (["Result"] | ["std" | "core", "result", "Result"], 2) => Wrapper::Result,
                (["Option"] | ["std" | "core", "option", "Option"], 1) => Wrapper::Option,
                _ => return None,
            };
            (Kind::Wrapped(wrapper), path.first().copied())
        }
        _ => return None,
    };
    Some(Returns {
        kind,
        text: written,
        name,
    })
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

// ---------------------------------------------------------------- Calls

/// How a call uses its result.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Misuse {
    /// As a plain value, in an operation: `load() + 1`.
    Operand,
    /// As the result of the function around it.
    Tail,
    /// As the value of a `let` with a plain type: `let x: u32 = load();`.
    Let,
    /// `load()?`
    Try,
    /// `load().unwrap()` or `load().expect("..")`
    Unwrap,
    /// Matched against a constructor of that type: `if let Some(x) = load()`.
    Pattern(Wrapper),
}

impl Misuse {
    /// Whether a use like this fits `old`, and no longer fits `new`.
    fn breaks(self, old: Kind, new: Kind) -> bool {
        match self {
            Misuse::Operand | Misuse::Tail | Misuse::Let => old == Kind::Plain,
            Misuse::Try | Misuse::Unwrap => new == Kind::Plain,
            Misuse::Pattern(wrapper) => old == Kind::Wrapped(wrapper),
        }
    }
}

/// A call of something with a target's name whose use may not fit its type.
struct Call<'a> {
    name: &'a str,
    /// The written path of the function, or of the type a method is called on.
    path: Vec<&'a str>,
    /// How the receiver of a method call has that type.
    via: Option<Via>,
    /// The line it starts on, from 1.
    line: usize,
    misuse: Misuse,
    /// The plain type it must have: for [`Misuse::Tail`] what the function
    /// around it returns, for [`Misuse::Let`] the `let`'s.
    returns: Option<Returns<'a>>,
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

/// How one version of a file uses a target.
#[derive(Clone, Default)]
struct Uses {
    /// The misuses that are reported, with their lines.
    sites: Vec<(usize, Misuse)>,
    /// Whether a [`Misuse::Let`] is there that is not reported: of a bare name,
    /// or with a plain type other than the old one.
    unreported_let: bool,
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
    /// The targets' names that a trait or a trait's `impl` has a method of.
    in_traits: HashSet<&'a str>,
    /// The constants named like a constructor of a [`Wrapper`]: a pattern may
    /// mean one of them.
    constants: HashSet<&'a str>,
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
            constants: HashSet::new(),
        }
    }

    fn add(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        self.names.add(node, src);
        match node.kind() {
            "call_expression" => self.add_call(node, src, targets),
            "function_item" | "function_signature_item" | "const_item" | "static_item" => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                if node.kind() == "const_item" && matches!(name, "Some" | "None" | "Ok" | "Err") {
                    self.constants.insert(name);
                }
                if !targets.contains(name) {
                    return;
                }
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
        let Some((misuse, returns)) = misuse(node, src) else {
            return;
        };
        let mut via = None;
        if callee.kind() == "field_expression" {
            let Some((held, ty)) = receiver(callee, src) else {
                return;
            };
            (via, path) = (Some(held), ty);
        }
        if !always_there(node, src, |a| matches!(a, "test" | "cfg(test)")) {
            return;
        }
        if let Some((scope, nested)) = scope(node, src) {
            self.calls.push(Call {
                name,
                path,
                via,
                line: node.start_position().row + 1,
                misuse,
                returns,
                scope,
                nested,
                item: outermost(node),
            });
        }
    }

    /// Whether the name in `returns`, written in the inline module `scope`,
    /// may be of another type than the standard one.
    fn hides(&self, returns: &Returns, scope: &[&str]) -> bool {
        returns.name.is_some_and(|n| self.hides_name(n, scope))
    }

    /// Whether `name`, written in the inline module `scope`, may be of another
    /// type than the standard one.
    fn hides_name(&self, name: &str, scope: &[&str]) -> bool {
        self.types.iter().any(|(n, _)| *n == name)
            || self.imports.iter().any(|i| i.alias == name)
            || self.globs.iter().any(|g| g == scope)
    }

    /// Whether a constructor of `wrapper` in a pattern in the inline module
    /// `scope` may be something else.
    fn hides_constructors(&self, wrapper: Wrapper, scope: &[&str]) -> bool {
        let mut names = wrapper.constructors().into_iter();
        names.any(|n| self.constants.contains(n) || self.hides_name(n, scope))
    }

    /// The path of `call` with an imported first name written out, as
    /// [`Resolver`] needs it. `None` when that name's meaning is unclear.
    fn expand(&self, call: &Call<'a>) -> Option<Vec<&'a str>> {
        let (first, rest) = call.path.split_first()?;
        let bare = call.via.is_none() && rest.is_empty();
        if bare || matches!(*first, "crate" | "self" | "super") {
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
            || self.imports.iter().any(|i| i.alias == t.name && !i.clear)
    }
}

/// The calls in version `v` that don't fit the new return type, by target and
/// file. `None` when a file can't be parsed again. Adds the names that a trait
/// has a method of to `in_traits`.
fn misuses<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &[Target<'a>],
    own_unwrap: bool,
    v: usize,
    in_traits: &mut HashSet<&'a str>,
) -> Option<Vec<Vec<Uses>>> {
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
    let mut out = vec![vec![Uses::default(); files.len()]; targets.len()];
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !names.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut facts = Facts::new();
        walk(&*f.trees[v].get()?, |node| facts.add(node, src, &names));
        in_traits.extend(&facts.in_traits);
        if src.contains("#![cfg") {
            continue;
        }
        for call in &facts.calls {
            match call.misuse {
                Misuse::Unwrap if own_unwrap => continue,
                Misuse::Pattern(w) if facts.hides_constructors(w, &call.scope) => continue,
                _ => {}
            }
            if call.returns.is_some_and(|r| facts.hides(&r, &call.scope)) {
                continue; // It may return a type that is no plain one.
            }
            let at = At {
                v,
                file,
                names: &facts.names,
                scope: call.scope.clone(),
                nested: call.nested,
            };
            let bare = call.via.is_none() && call.path.len() == 1;
            let Some(path) = facts.expand(call) else {
                continue;
            };
            for ((t, resolver), uses) in targets.iter().zip(&resolvers).zip(&mut out) {
                let is_target = call.name == t.name
                    && call.via == t.via()
                    && call.misuse.breaks(t.old.kind, t.new.kind)
                    && !(bare && facts.shadowed(call, t, file))
                    && resolver.resolve(&path, &at).is_some();
                let Some(uses) = uses.get_mut(file).filter(|_| is_target) else {
                    continue;
                };
                let is_old = || call.returns.is_some_and(|r| r.text == t.old.text);
                if call.misuse == Misuse::Let && (bare || !is_old()) {
                    uses.unreported_let = true;
                } else {
                    uses.sites.push((call.line, call.misuse));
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

/// The written type of the receiver of `callee` (`k.load`): how it holds the
/// type, and the type's path. `None` unless it is a parameter or a `let` with a
/// type of the function around it, and nothing in there may bind it again.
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
    matches!(ty.kind(), "type_identifier" | "scoped_type_identifier")
        .then(|| text(ty, src).map(|t| (via, segments(t))))?
}

/// How `call` uses its result, if only a plain type, only a wrapped one or only
/// one of the wrappers allows that; for [`Misuse::Tail`] and [`Misuse::Let`],
/// with the type written for it.
fn misuse<'a>(call: Node, src: &'a str) -> Option<(Misuse, Option<Returns<'a>>)> {
    let (node, parent) = unwrapped(call)?;
    let is_operand = match parent.kind() {
        "try_expression" => return Some((Misuse::Try, None)),
        "field_expression" => {
            return is_unwrap(parent, src).then_some((Misuse::Unwrap, None));
        }
        "block" | "return_expression" => {
            let returns = returns(returned_from(node, parent)?, src)?;
            return (returns.kind == Kind::Plain).then_some((Misuse::Tail, Some(returns)));
        }
        "let_condition" | "match_expression" | "let_declaration"
            if parent.child_by_field_name("value") == Some(node) && is_refutable(parent) =>
        {
            return matched(parent, src).map(|w| (Misuse::Pattern(w), None));
        }
        "let_declaration" if parent.child_by_field_name("value") == Some(node) => {
            let written = known_type(parent.child_by_field_name("type")?, src)?;
            return (written.kind == Kind::Plain).then_some((Misuse::Let, Some(written)));
        }
        "unary_expression" => parent
            .child(0)
            .is_some_and(|op| matches!(op.kind(), "-" | "!")),
        "type_cast_expression" => parent.child_by_field_name("value") == Some(node),
        "binary_expression" => {
            let side = |field| parent.child_by_field_name(field);
            let other = match side("left") == Some(node) {
                true => side("right"),
                false => side("left"),
            };
            side("operator").is_some_and(|op| matches!(op.kind(), "&&" | "||"))
                || other.is_some_and(is_literal)
        }
        _ => false,
    };
    is_operand.then_some((Misuse::Operand, None))
}

/// Whether `node`, which matches a value, is no `let` or a `let .. else` without
/// a type.
fn is_refutable(node: Node) -> bool {
    let has = |field| node.child_by_field_name(field).is_some();
    node.kind() != "let_declaration" || (has("alternative") && !has("type"))
}

/// The type whose constructors the patterns of `node` name: a `match`, or a
/// `let` of any form. `None` when there are none, or of both types.
fn matched(node: Node, src: &str) -> Option<Wrapper> {
    let mut todo = Vec::new();
    if node.kind() == "match_expression" {
        for arm in children(node.child_by_field_name("body")?) {
            let has_attribute = || {
                let mut parts = children(arm).into_iter();
                parts.any(|n| matches!(n.kind(), "attribute_item" | "inner_attribute_item"))
            };
            if arm.kind() != "match_arm" || has_attribute() {
                continue;
            }
            // The pattern comes first in it, then the guard.
            let parts = arm.child_by_field_name("pattern").map(children);
            let mut parts = parts.into_iter().flatten();
            todo.extend(parts.find(|n| n.is_named() && !n.is_extra()));
        }
    } else {
        todo.push(node.child_by_field_name("pattern")?);
    }
    let mut found = None;
    while let Some(pattern) = todo.pop() {
        let wrapper = match pattern.kind() {
            "or_pattern" => {
                todo.extend(children(pattern));
                continue;
            }
            "tuple_struct_pattern" => {
                let constructor = pattern.child_by_field_name("type");
                let constructor = constructor.filter(|c| c.kind() == "identifier");
                match constructor.and_then(|c| text(c, src)) {
                    Some("Some") => Wrapper::Option,
                    Some("Ok" | "Err") => Wrapper::Result,
                    _ => continue,
                }
            }
            "identifier" if text(pattern, src) == Some("None") => Wrapper::Option,
            _ => continue,
        };
        if found.is_some_and(|f| f != wrapper) {
            return None;
        }
        found = Some(wrapper);
    }
    found
}

/// Whether `field` is the callee of `.unwrap()` or `.expect(x)`.
fn is_unwrap(field: Node, src: &str) -> bool {
    let arguments = field
        .parent()
        .filter(|p| p.kind() == "call_expression")
        .filter(|p| p.child_by_field_name("function") == Some(field))
        .and_then(|p| p.child_by_field_name("arguments"))
        .map(|a| children(a).iter().filter(|n| n.is_named()).count());
    matches!(
        (name(field, "field", src), arguments),
        (Some("unwrap"), Some(0)) | (Some("expect"), Some(1))
    )
}

/// Whether `node` is a literal, also in parentheses or after `-` or `&`.
fn is_literal(mut node: Node) -> bool {
    loop {
        let inner = match node.kind() {
            "integer_literal" | "float_literal" | "string_literal" | "raw_string_literal"
            | "char_literal" | "boolean_literal" => return true,
            "parenthesized_expression" => children(node).into_iter().find(Node::is_named),
            "reference_expression" => children(node).pop(),
            "unary_expression" if node.child(0).is_some_and(|op| op.kind() == "-") => {
                children(node).pop()
            }
            _ => None,
        };
        match inner {
            Some(n) => node = n,
            None => return false,
        }
    }
}

/// The function that returns `node`, whose parent is a block or a `return`.
fn returned_from<'t>(node: Node<'t>, parent: Node<'t>) -> Option<Node<'t>> {
    if parent.kind() == "block" {
        let mut next = node.next_sibling();
        while let Some(extra) = next.filter(Node::is_extra) {
            next = extra.next_sibling();
        }
        return parent
            .parent()
            .filter(|_| next.is_some_and(|n| n.kind() == "}"))
            .filter(|f| f.kind() == "function_item")
            .filter(|f| f.child_by_field_name("body") == Some(parent));
    }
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
    Some(around)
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
    fn return_types_are_found_in_the_text() {
        for (src, want) in [
            ("fn a() {}", &[("a", "")][..]),
            ("pub fn a(x: (u8, u8)) -> i32 { 1 }", &[("a", "i32")]),
            (
                "fn a<F: Fn(i32) -> i32, T>(f: F) -> Option<T> {",
                &[("a", "Option<T>")],
            ),
            (
                "fn a(f: fn(u8) -> u8) -> Result<u8, E>\nwhere\n    E: X {",
                &[("a", "Result<u8, E>")],
            ),
            ("fn a() -> nowhere {", &[("a", "nowhere")]),
            ("fn a() -> wherever;", &[("a", "wherever")]),
            ("fn a() where X: Y {}", &[("a", "")]),
            ("fn\n r#a () ->\n i32;", &[("a", "i32")]),
            ("fn é(ü: É) -> Öption<é> {}", &[("é", "Öption<é>")]),
            ("éfn a() {} my_fn b() {} fn_c() {}", &[]),
            ("type F = fn(i32) -> i32;", &[]),
            // Cut off.
            ("fn", &[]),
            ("fn a", &[]),
            ("fn a<T", &[]),
            ("fn a(x: é", &[]),
            ("fn a() -> é", &[]),
            ("fn a>() {}", &[]),
        ] {
            let found = signatures(src);
            let found: Vec<_> = found
                .into_iter()
                .flat_map(|(n, r)| r.into_iter().map(move |r| (n, r)))
                .collect();
            assert_eq!(found, want, "{src}");
        }
    }

    /// Without a candidate, no file is parsed or walked.
    #[test]
    fn only_a_changed_return_type_passes_the_text_gate() {
        let plain = "fn a() -> i32 { b() }";
        let result = "fn a() -> Result<i32, E> { b() }";
        let more = "fn a() -> i32 { b() }\nimpl K { fn a() -> Option<u8> { b() } }";
        for (name, base, side, want) in [
            ("wrapped", plain, result, &["a"][..]),
            ("unwrapped", result, plain, &["a"]),
            (
                "from nothing",
                "fn a() {}",
                "fn a() -> Option<u8> {}",
                &["a"],
            ),
            ("nothing changed", result, result, &[]),
            ("body edit", result, "fn a() -> Result<i32, E> { c() }", &[]),
            (
                "parameter",
                result,
                "fn a(x: u8) -> Result<i32, E> { b() }",
                &[],
            ),
            (
                "number type",
                plain,
                "fn a() -> u8 { b() /* Option */ }",
                &[],
            ),
            (
                "error type",
                result,
                "fn a() -> Result<i32, F> { b() }",
                &[],
            ),
            (
                "new function",
                plain,
                "fn a() -> i32 { b() }\nfn c() -> Option<u8> {}",
                &[],
            ),
            (
                "another wrapper",
                "fn a() -> Option<i32> { b() }",
                result,
                &["a"],
            ),
            (
                "another wrapper, by path",
                "fn a() -> std::option::Option<i32> { b() }",
                result,
                &["a"],
            ),
            (
                "wrapper inside",
                "fn a() -> Option<i32> { b() }",
                "fn a() -> Option<Result<i32, E>> { b() }",
                &[],
            ),
            ("new method of that name", plain, more, &[]),
            ("method removed", more, plain, &[]),
        ] {
            for src in [[base, side, base, side], [base, base, side, side]] {
                let found: Vec<&str> = candidates(&src).into_iter().collect();
                assert_eq!(found, want, "{name}");
            }
        }
    }

    #[test]
    fn a_trait_may_define_unwrap() {
        for (src, want) in [
            ("trait T { fn unwrap(self); }", true),
            ("trait T { fn  r#expect(self); }", true),
            ("fn unwrap_all() { x.unwrap() }", false),
            ("fn a() { x.expect(\"fn\") }", false),
        ] {
            assert_eq!(defines_unwrap(src), want, "{src}");
        }
    }
}
