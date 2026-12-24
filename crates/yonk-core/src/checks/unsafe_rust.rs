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
//! merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a function (or a module around it) under `#[cfg]` or an attribute not
//! known to leave it alone, any `#[path]` in the merge, and a bare call in a
//! file or item that gives the name another meaning.
//!
//! Known misses: a call in a macro's arguments, a method, an import with `as`
//! or inside a function, a path that starts with an imported name
//! (`use crate::a; a::load()`), a glob import other than `super::*`, a
//! re-export, and a function under `#[cfg]`.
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
    let merged = outside(files, &targets, MERGED)?;
    let mut called = merged.iter().map(|c| c.iter().any(|&n| n > 0));
    targets.retain(|_| called.next().unwrap_or(false));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let merged = merged.iter().filter(|c| c.iter().any(|&n| n > 0));
    let base = outside(files, &targets, BASE)?;
    let ours = outside(files, &targets, OURS)?;
    let theirs = outside(files, &targets, THEIRS)?;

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
                    kind: FindingKind::BrokenReference,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message: format!(
                        "{} made `{}` unsafe, but {} added a call outside an `unsafe` block",
                        t.side.name(),
                        t.name,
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

/// A function that one side made `unsafe`.
struct Target<'a> {
    name: &'a str,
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
        // Whether each definition is `unsafe`, by version; `None` for one we
        // can't use.
        type Definitions = [Vec<Option<bool>>; 4];
        let mut found: BTreeMap<(Vec<&'a str>, &'a str), Definitions> = BTreeMap::new();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() != "function_item" {
                    return;
                }
                let Some(name) = name(node, "name", src).filter(|n| names.contains(n)) else {
                    return;
                };
                // Not a method or a function inside another.
                if let Some((scope, false)) = scope(node, src) {
                    let is_unsafe = always_there(node, src).then(|| is_unsafe(node));
                    found.entry((scope, name)).or_default()[v].push(is_unsafe);
                }
            });
        }
        for ((scope, name), definitions) in found {
            let [[Some(false)], [Some(ours)], [Some(theirs)], [Some(true)]] =
                definitions.each_ref().map(Vec::as_slice)
            else {
                continue;
            };
            let side = match (ours, theirs) {
                (true, false) => MergeSide::Ours,
                (false, true) => MergeSide::Theirs,
                _ => continue,
            };
            if !may_define(opaque, "fn", name) {
                out.push(Target {
                    name,
                    file,
                    scope,
                    side,
                });
            }
        }
    }
    Some(out)
}

/// Whether the function `item` is declared `unsafe`.
fn is_unsafe(item: Node) -> bool {
    children(item)
        .into_iter()
        .filter(|n| n.kind() == "function_modifiers")
        .any(|n| children(n).iter().any(|m| m.kind() == "unsafe"))
}

/// Whether `item` and the modules around it have only [`HARMLESS`]
/// attributes: no `#[cfg]`, and no macro that may rewrite it.
fn always_there(item: Node, src: &str) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            let harmless = || {
                let path = a.named_child(0).and_then(|a| a.named_child(0));
                path.and_then(|p| text(p, src))
                    .is_some_and(|p| HARMLESS.contains(&p))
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
    path: Vec<&'a str>,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// Inside another item of that module (a function, an `impl`).
    nested: bool,
    /// The [`outermost`] item around it.
    item: usize,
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
}

impl<'a> Facts<'a> {
    fn new() -> Self {
        Facts {
            // The mode in which any glob import in a function is unclear.
            names: Names::new(Strict::Trait),
            calls: Vec::new(),
            values: Vec::new(),
            bound: HashSet::new(),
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
                if !is_member(node) {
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
            _ => {}
        }
    }

    fn add_call(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        let mut callee = node.child_by_field_name("function");
        if let Some(generic) = callee.filter(|n| n.kind() == "generic_function") {
            callee = generic.child_by_field_name("function");
        }
        let Some(path) = callee
            .filter(|n| matches!(n.kind(), "identifier" | "scoped_identifier"))
            .and_then(|n| text(n, src))
            .map(segments)
        else {
            return;
        };
        if !path.last().is_some_and(|n| targets.contains(n)) || in_unsafe(node) {
            return;
        }
        if let Some((scope, nested)) = scope(node, src) {
            self.calls.push(Call {
                path,
                scope,
                nested,
                item: outermost(node),
            });
        }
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
/// when a file can't be parsed again.
fn outside(files: &[RustFile], targets: &[Target], v: usize) -> Option<Vec<Vec<usize>>> {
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
        if !names.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut facts = Facts::new();
        walk(&*f.trees[v].get()?, |node| facts.add(node, src, &names));
        for call in &facts.calls {
            let at = At {
                v,
                file,
                names: &facts.names,
                scope: call.scope.clone(),
                nested: call.nested,
            };
            for ((t, resolver), counts) in targets.iter().zip(&resolvers).zip(&mut out) {
                let is_target = call.path.last() == Some(&t.name)
                    && !(call.path.len() == 1 && facts.shadowed(call, t, file))
                    && resolver.resolve(&call.path, &at).is_some();
                if let Some(n) = counts.get_mut(file).filter(|_| is_target) {
                    *n += 1;
                }
            }
        }
    }
    Some(out)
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
