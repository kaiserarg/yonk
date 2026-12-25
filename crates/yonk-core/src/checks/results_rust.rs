//! Part of [`FindingKind::ArityMismatch`]: one side makes a Rust function
//! return a `Result` or `Option` where it returned a plain value, and the
//! other adds a call that uses the plain value (`load() + 1`). Or one side
//! makes it return the plain value, and the other adds a call with `?`,
//! `.unwrap()` or `.expect(..)`. Git merges both cleanly, and neither
//! compiles.
//!
//! # What counts
//!
//! A free function is followed when every version of the merge defines it once,
//! in the same place, only one side changed its written return type, and the
//! merge kept that. One of the two types must be *plain*: a number, `bool`,
//! `char`, `String` or `()`. The other must be *wrapped*: `Result<T, E>` or
//! `Option<T>`, also as `std::result::Result<T, E>`. No crate can implement an
//! operator between a literal and one of those, or `?` for a plain type.
//!
//! Once the type is wrapped, these new uses of a call are reported:
//!
//! - an operand of `-` or `!`, of `&&` or `||`, of `as`, or of any other binary
//!   operator whose other operand is a literal (`load() + 1`, `"a" == load()`);
//! - the last expression of a function whose own written return type is plain,
//!   and `return load();` in one.
//!
//! Once it is plain, these are: `load()?`, `load().unwrap()` and
//! `load().expect(..)`.
//!
//! A file is reported when the other side added such a use to it and the merged
//! text has one. The side that changed the type must have none at all:
//! otherwise it was broken before the merge, or misread here. A path may start
//! with a module the file imports (`use crate::a; a::load()`).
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
//!   either name: it may be a trait's, for plain types.
//!
//! Known misses:
//!
//! - methods, `async fn`, and a `Result` that became an `Option`;
//! - a call that is matched, passed on, or used through a variable, in a
//!   condition (`if load()`), in a `let` with a type, or with `+=`;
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
//! Only when a side changed a return type to or from one of those: one walk of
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
    let merged = misuses(files, &targets, own_unwrap, MERGED)?;
    let mut called = merged.iter().map(|c| c.iter().any(|&n| n > 0));
    targets.retain(|_| called.next().unwrap_or(false));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let merged = merged.iter().filter(|c| c.iter().any(|&n| n > 0));
    let base = misuses(files, &targets, own_unwrap, BASE)?;
    let ours = misuses(files, &targets, own_unwrap, OURS)?;
    let theirs = misuses(files, &targets, own_unwrap, THEIRS)?;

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
        let counts = merged.iter().zip(other.iter().zip(base));
        for (f, (&merged, (other, base))) in files.iter().zip(counts) {
            if merged > 0 && other > base {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::ArityMismatch,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message: message(t),
                });
            }
        }
    }
    Some(out)
}

fn message(t: &Target) -> String {
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let usage = match t.change {
        Change::Wrapped => format!("uses its result as `{}`", one_line(t.old)),
        Change::Unwrapped => "uses `?`, `.unwrap()` or `.expect(..)` on its result".to_string(),
    };
    format!(
        "{} made `{}` return `{}`, but {} added a call that {usage}",
        t.side.name(),
        t.name,
        one_line(t.new),
        t.side.other().name(),
    )
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Text

/// The functions whose return type a side may have changed to or from a
/// `Result` or `Option`, by a look at the text alone.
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
            if swapped(true) || swapped(false) {
                out.insert(name);
            }
        }
    }
    out
}

fn is_wrapped(text: &str) -> bool {
    text.contains("Result") || text.contains("Option")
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

/// How a function's return type changed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    /// From a plain type to a `Result` or `Option`.
    Wrapped,
    /// The other way around.
    Unwrapped,
}

/// A free function whose return type one side changed.
struct Target<'a> {
    name: &'a str,
    /// The file that defines it, and the inline modules around it there.
    file: usize,
    scope: Vec<&'a str>,
    side: MergeSide,
    change: Change,
    /// The return types as written.
    old: &'a str,
    new: &'a str,
}

/// What a function's written return type is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A primitive type, `String` or `()`.
    Plain,
    /// The standard `Result` or `Option`.
    Wrapped,
}

/// A known return type. It only is what it looks like when nothing in the file
/// [hides](Facts::hides) `name`.
#[derive(Clone, Copy, PartialEq)]
struct Returns<'a> {
    kind: Kind,
    text: &'a str,
    /// The first name in it; `None` for `()`.
    name: Option<&'a str>,
}

/// A target's place, the same in every version, for [`Resolver`].
struct Place<'a>(Home<'a>);

impl<'a> Versions<'a> for Place<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.0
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
        type Found<'a> = [Vec<Option<Returns<'a>>>; 4];
        let mut found: BTreeMap<(Vec<&'a str>, &'a str), Found<'a>> = BTreeMap::new();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            let mut facts = Facts::new();
            let mut here = Vec::new();
            walk(&*f.trees[v].get()?, |node| {
                facts.add(node, src, &HashSet::new());
                if node.kind() != "function_item" {
                    return;
                }
                let Some(name) = name(node, "name", src).filter(|n| names.contains(n)) else {
                    return;
                };
                if let Some((scope, false)) = scope(node, src) {
                    let usable = !is_async(node) && always_there(node, src, |_| false);
                    here.push((scope, name, returns(node, src).filter(|_| usable)));
                }
            });
            for (scope, name, returns) in here {
                let returns = returns.filter(|r| !facts.hides(r, &scope));
                found.entry((scope, name)).or_default()[v].push(returns);
            }
        }
        for ((scope, name), definitions) in found {
            let [[Some(base)], [Some(ours)], [Some(theirs)], [Some(merged)]] =
                definitions.each_ref().map(Vec::as_slice)
            else {
                continue;
            };
            let (side, new) = match (ours == base, theirs == base) {
                (false, true) => (MergeSide::Ours, ours),
                (true, false) => (MergeSide::Theirs, theirs),
                _ => continue,
            };
            let change = match (base.kind, new.kind) {
                (Kind::Plain, Kind::Wrapped) => Change::Wrapped,
                (Kind::Wrapped, Kind::Plain) => Change::Unwrapped,
                _ => continue,
            };
            if merged == new
                && !may_define(opaque, "fn", name)
                && !module_unclear(files, opaque, file)
            {
                out.push(Target {
                    name,
                    file,
                    scope,
                    side,
                    change,
                    old: base.text,
                    new: new.text,
                });
            }
        }
    }
    Some(out)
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
    let written = text(ty, src)?;
    let (kind, name) = match ty.kind() {
        "unit_type" => (Kind::Plain, None),
        "primitive_type" if written != "str" => (Kind::Plain, Some(written)),
        "type_identifier" if written == "String" => (Kind::Plain, Some(written)),
        "generic_type" => {
            let path = segments(text(ty.child_by_field_name("type")?, src)?);
            let mut arguments = children(ty.child_by_field_name("type_arguments")?);
            arguments.retain(Node::is_named);
            match (path.as_slice(), arguments.len()) {
                (["Result"] | ["std" | "core", "result", "Result"], 2)
                | (["Option"] | ["std" | "core", "option", "Option"], 1) => {}
                _ => return None,
            }
            (Kind::Wrapped, path.first().copied())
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
    /// `load()?`
    Try,
    /// `load().unwrap()` or `load().expect("..")`
    Unwrap,
}

/// A call of something with a target's name whose use may not fit its type.
struct Call<'a> {
    name: &'a str,
    /// The written path of the function.
    path: Vec<&'a str>,
    misuse: Misuse,
    /// For [`Misuse::Tail`]: the plain type the function around it returns.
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
        }
    }

    fn add(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        self.names.add(node, src);
        match node.kind() {
            "call_expression" => self.add_call(node, src, targets),
            "function_item" | "function_signature_item" | "const_item" | "static_item" => {
                let name = name(node, "name", src).filter(|n| targets.contains(n));
                if let Some(name) = name.filter(|_| !is_member(node)) {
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
        let path = callee
            .filter(|n| matches!(n.kind(), "identifier" | "scoped_identifier"))
            .and_then(|n| text(n, src))
            .map(segments)
            .unwrap_or_default();
        let Some(name) = path.last().copied().filter(|n| targets.contains(n)) else {
            return;
        };
        let Some((misuse, returns)) = misuse(node, src) else {
            return;
        };
        if !always_there(node, src, |a| matches!(a, "test" | "cfg(test)")) {
            return;
        }
        if let Some((scope, nested)) = scope(node, src) {
            self.calls.push(Call {
                name,
                path,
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
        returns.name.is_some_and(|name| {
            self.types.iter().any(|(n, _)| *n == name)
                || self.imports.iter().any(|i| i.alias == name)
                || self.globs.iter().any(|g| g == scope)
        })
    }

    /// The path of `call` with an imported first name written out, as
    /// [`Resolver`] needs it. `None` when that name's meaning is unclear.
    fn expand(&self, call: &Call<'a>) -> Option<Vec<&'a str>> {
        let (first, rest) = call.path.split_first()?;
        if rest.is_empty() || matches!(*first, "crate" | "self" | "super") {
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
        Some(call.path.clone())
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

/// How many calls in version `v` don't fit the new return type, by target and
/// file. `None` when a file can't be parsed again.
fn misuses<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &[Target<'a>],
    own_unwrap: bool,
    v: usize,
) -> Option<Vec<Vec<usize>>> {
    let names: HashSet<&str> = targets.iter().map(|t| t.name).collect();
    let items: Vec<BTreeMap<&str, Place>> = targets
        .iter()
        .map(|t| {
            let home = Home {
                file: t.file,
                scope: t.scope.clone(),
            };
            BTreeMap::from([(t.name, Place(home))])
        })
        .collect();
    let resolvers: Vec<_> = items.iter().map(|i| Resolver::new(files, i)).collect();
    let mut out = vec![vec![0; files.len()]; targets.len()];
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if src.contains("#![cfg") || !names.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut facts = Facts::new();
        walk(&*f.trees[v].get()?, |node| facts.add(node, src, &names));
        for call in &facts.calls {
            let change = match call.misuse {
                Misuse::Operand | Misuse::Tail => Change::Wrapped,
                Misuse::Unwrap if own_unwrap => continue,
                Misuse::Try | Misuse::Unwrap => Change::Unwrapped,
            };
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
            let bare = call.path.len() == 1;
            let Some(path) = facts.expand(call) else {
                continue;
            };
            for ((t, resolver), counts) in targets.iter().zip(&resolvers).zip(&mut out) {
                let is_target = call.name == t.name
                    && change == t.change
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

/// The inline modules around `item`, also from inside a function.
fn modules_around<'a>(item: Node, src: &'a str) -> Option<Vec<&'a str>> {
    scope(item, src).map(|(scope, _)| scope)
}

/// How `call` uses its result, if only a plain or only a wrapped type allows
/// that; for [`Misuse::Tail`], with what the function around it returns.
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
