//! Part of check 1, [`FindingKind::BrokenReference`]: one side drops `const`
//! from a Rust function, the other adds a call of it where Rust needs a
//! constant (`const N: u32 = crate::a::f();`). Git merges this cleanly, but the
//! result does not compile (`E0015`, cannot call non-const function).
//!
//! # What is reported
//!
//! A free function is followed when every version of the merge defines it once,
//! in the same place, one side dropped its `const`, and the merge kept that. A
//! call of it counts in
//!
//! - the value of a `const` or `static`, also of one in a function, an `impl`
//!   or a trait;
//! - an array length, in a type (`[u8; f()]`) or a value (`[0; f()]`);
//! - the discriminant of an enum variant;
//! - a `const { .. }` block.
//!
//! The innermost of these, a closure, an `async` block or a function around the
//! call decides: `LazyLock::new(|| f())` in a `static` is no such call. The path
//! may start with a module the file imports (`use crate::a; a::f()`), and a bare
//! call may be of an imported function. There is one finding for each file to
//! which the other side added such a call, if the merged text has one. The side
//! that dropped `const` must have none in any file: otherwise it was broken
//! before the merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a function or a call under `#[cfg]`, `#![cfg]` or an attribute not known to
//!   leave it alone, or in a file whose `mod` is under one in its parent file;
//! - any `#[path]` in the merge, and a function made by a macro;
//! - a bare call in a file with a glob import (also `use super::*`), or where a
//!   variable, a parameter or another item may have the name;
//! - a function that a file which can't be parsed may define too. Calls in such a
//!   file are not seen.
//!
//! Known misses:
//!
//! - associated functions (`K::new()`), and a function moved to another file;
//! - a call in a `const fn` that is still `const`;
//! - const generic arguments and defaults (`S<{ f() }>`), unless they are in one
//!   of the places above;
//! - the arguments of a macro (`const _: () = assert!(f() > 0);`);
//! - an import under another name (`use crate::a::f as g`), a function reached
//!   by a glob import or a re-export, and an import inside a function.
//!
//! Not seen, so that a finding may be wrong: a file that no `mod` leads to, and
//! a `mod` that is an argument of a macro not named `cfg_..`.
//!
//! # Cost
//!
//! One text scan for `const fn` in the changed files. Only when a side dropped
//! one that the base has, and the merged text still has the name: one walk of
//! each version of its file, then of the merged files with that name, and then,
//! only if one has such a call, of the other versions. The parent files of a
//! module are only read when there is something to report.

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
    "track_caller",
    "warn",
];

/// The same for the types, constants and statics around a call.
const HARMLESS_ON_USES: &[&str] = &[
    "derive",
    "export_name",
    "link_section",
    "non_exhaustive",
    "repr",
    "serde",
    "used",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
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
    let mut texts = files.iter().flat_map(|f| f.src);
    if texts.any(moves_modules) || opaque.iter().any(|t| moves_modules(t)) {
        return;
    }
    // `None`: a file can't be parsed again, so its calls are unknown.
    if let Some(found) = findings(&files, &names, opaque, repo) {
        out.extend(found);
    }
}

fn findings(
    files: &[RustFile],
    names: &[HashSet<&str>],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
) -> Option<Vec<Finding>> {
    let mut targets = made_plain(files, names, opaque)?;
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let any = |uses: &[Uses]| uses.iter().any(|u| u.count > 0);
    let merged = count(files, &targets, MERGED)?;
    let mut called = merged.iter().map(|u| any(u));
    targets.retain(|_| called.next().unwrap_or(false));
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let merged = merged.iter().filter(|u| any(u));
    let base = count(files, &targets, BASE)?;
    let ours = count(files, &targets, OURS)?;
    let theirs = count(files, &targets, THEIRS)?;

    let unclear = |f: &RustFile| {
        f.path
            .is_some_and(|path| module_unclear(path, files, opaque, repo))
    };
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
        let counts = merged.iter().zip(other.iter().zip(base));
        let mut broken = files
            .iter()
            .zip(counts)
            .filter(|(_, (merged, (other, base)))| other.count > base.count && merged.count > 0)
            .filter_map(|(f, (merged, _))| Some((f, merged.first?)))
            .peekable();
        if broken.peek().is_none() || !files.get(t.file).is_some_and(|f| !unclear(f)) {
            continue;
        }
        for (f, (place, line)) in broken.filter(|(f, _)| !unclear(f)) {
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: t.name.to_string(),
                side: Some(t.side),
                message: format!(
                    "{} removed `const` from the function `{}`, but {} added a call of it in \
                     {place}, which needs a constant (line {line})",
                    t.side.name(),
                    t.name,
                    t.side.other().name(),
                ),
            });
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- Text

/// The functions a side may have dropped `const` from, by a look at the text
/// alone.
fn candidates<'a>(src: &[&'a str; 4]) -> HashSet<&'a str> {
    let [base, ours, theirs, merged] = *src;
    if (ours == base && theirs == base) || !base.contains("const") {
        return HashSet::new();
    }
    let in_base = const_fns(base);
    if in_base.is_empty() {
        return HashSet::new();
    }
    let [in_ours, in_theirs, in_merged] = [ours, theirs, merged].map(const_fns);
    let count = |fns: &HashMap<&str, usize>, name| fns.get(name).copied().unwrap_or(0);
    in_base
        .into_iter()
        .filter(|&(name, old)| {
            count(&in_merged, name) < old
                && (count(&in_ours, name) < old || count(&in_theirs, name) < old)
                && mentions(merged, name)
        })
        .map(|(name, _)| name)
        .collect()
}

/// How often `const fn NAME` is written, also with `async`, `unsafe` or
/// `extern "ABI"` before the `fn`, by name.
fn const_fns(src: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for (i, _) in src.match_indices("const") {
        let (before, rest) = src.split_at(i);
        if before.chars().next_back().is_some_and(is_word) {
            continue;
        }
        if let Some(name) = const_fn(rest) {
            *out.entry(name).or_default() += 1;
        }
    }
    out
}

/// The name of the `const fn` that `text` starts with.
fn const_fn(text: &str) -> Option<&str> {
    let mut rest = keyword(text, "const")?;
    loop {
        if let Some(after) = keyword(rest, "async").or_else(|| keyword(rest, "unsafe")) {
            rest = after;
        } else if let Some(after) = keyword(rest, "extern") {
            rest = match after.strip_prefix('"') {
                Some(abi) => abi.split_once('"')?.1.trim_start(),
                None => after,
            };
        } else {
            break;
        }
    }
    first_word(keyword(rest, "fn")?)
}

/// What follows the whole word `word` at the start of `text`.
fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(word)?;
    (!rest.starts_with(is_word)).then(|| rest.trim_start())
}

/// The name that `text` starts with, without a raw identifier's `r#`.
fn first_word(text: &str) -> Option<&str> {
    let text = text.strip_prefix("r#").unwrap_or(text);
    let name = text.split(|c| !is_word(c)).next()?;
    (!name.is_empty()).then_some(name)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// ---------------------------------------------------------------- Modules

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

/// Whether the file at `path` may be left out of its crate, or stand for
/// another module: a `mod` that leads to it is under a `cfg`, in some version
/// of a file of the merge or in one the merge did not change.
fn module_unclear(
    path: &str,
    files: &[RustFile],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
) -> bool {
    let mut unchanged = Vec::new();
    let mut unchanged_mods = Vec::new();
    for (module, parents) in parents(path) {
        if opaque.iter().any(|t| declares_unclear(t, module)) {
            return true;
        }
        for parent in parents {
            match files.iter().find(|f| f.path == Some(parent.as_str())) {
                Some(f) => {
                    if f.src.iter().any(|s| declares_unclear(s, module)) {
                        return true;
                    }
                }
                None => {
                    unchanged.push(parent);
                    unchanged_mods.push(module);
                }
            }
        }
    }
    let Some(repo) = repo.filter(|_| !unchanged.is_empty()) else {
        return false;
    };
    let texts = repo.read(&unchanged);
    let mut texts = texts.iter().zip(unchanged_mods);
    texts.any(|(text, module)| {
        text.as_ref()
            .is_some_and(|t| moves_modules(t) || declares_unclear(t, module))
    })
}

/// Each module on the way to the file at `path`, outermost first, with the
/// files that may declare it.
fn parents(path: &str) -> Vec<(&str, [String; 2])> {
    let comps: Vec<&str> = path.split('/').collect();
    let Some(src) = comps.iter().rposition(|c| *c == "src") else {
        return Vec::new();
    };
    let (root, below) = comps.split_at(src + 1);
    let mut mods = below.to_vec();
    if let Some(file) = mods.pop() {
        match file.strip_suffix(".rs").unwrap_or(file) {
            "mod" => {}
            "lib" | "main" if mods.is_empty() => {}
            name => mods.push(name),
        }
    }
    let mut dir = root.join("/");
    let mut out = Vec::new();
    for (i, module) in mods.into_iter().enumerate() {
        let declared_in = match i {
            0 => [format!("{dir}/lib.rs"), format!("{dir}/main.rs")],
            _ => [format!("{dir}.rs"), format!("{dir}/mod.rs")],
        };
        out.push((module, declared_in));
        dir = format!("{dir}/{module}");
    }
    out
}

/// Whether `src` has a `mod` of the name `module` that may not always be there:
/// one with a `cfg` before it, or any at all next to a macro like `cfg_if!`.
fn declares_unclear(src: &str, module: &str) -> bool {
    if !mentions(src, module) {
        return false;
    }
    // Without line comments, whose `;` would hide an attribute above them.
    let code: Vec<&str> = src
        .lines()
        .map(|l| l.split_once("//").map_or(l, |(code, _)| code))
        .collect();
    let code = code.join("\n");
    let mut found = false;
    for (i, _) in code.match_indices("mod") {
        let (before, rest) = code.split_at(i);
        if before.chars().next_back().is_some_and(is_word)
            || keyword(rest, "mod").and_then(first_word) != Some(module)
        {
            continue;
        }
        found = true;
        let item = before.rsplit([';', '{', '}']).next().unwrap_or(before);
        if item.contains("cfg") || item.contains("macro_use") {
            return true;
        }
    }
    found && calls_cfg_macro(&code)
}

/// Whether `code` calls a macro named `cfg_..` (`cfg_if!`, `cfg_rt!`).
fn calls_cfg_macro(code: &str) -> bool {
    code.match_indices("cfg_").any(|(i, _)| {
        let (_, rest) = code.split_at(i);
        let rest = rest.trim_start_matches(is_word).trim_start();
        rest.starts_with('!')
    })
}

// ---------------------------------------------------------------- Functions

/// A free function that one side dropped `const` from.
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

/// The functions only one side dropped `const` from, out of each file's
/// candidate `names`; `None` when a file can't be parsed again.
fn made_plain<'a>(
    files: &[RustFile<'_, 'a>],
    names: &[HashSet<&str>],
    opaque: &[&str],
) -> Option<Vec<Target<'a>>> {
    let mut out = Vec::new();
    for (file, (f, names)) in files.iter().zip(names).enumerate() {
        if names.is_empty() {
            continue;
        }
        // Whether each definition is `const`, by version; `None` for one we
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
                if let Some((scope, false)) = scope(node, src) {
                    let there = always_there(node, src, &[]);
                    found.entry((scope, name)).or_default()[v].push(there.then(|| is_const(node)));
                }
            });
        }
        for ((scope, name), definitions) in found {
            let [[Some(base)], [Some(ours)], [Some(theirs)], [Some(merged)]] =
                definitions.each_ref().map(Vec::as_slice)
            else {
                continue;
            };
            let side = match [base, ours, theirs, merged] {
                [true, false, true, false] => MergeSide::Ours,
                [true, true, false, false] => MergeSide::Theirs,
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

/// Whether the function `item` is declared `const`.
fn is_const(item: Node) -> bool {
    children(item)
        .into_iter()
        .filter(|n| n.kind() == "function_modifiers")
        .any(|n| children(n).iter().any(|m| m.kind() == "const"))
}

/// Whether `item` and what is around it have only [`HARMLESS`] attributes, or
/// ones in `more`: no `#[cfg]` or `#![cfg]`, and no macro that may rewrite it.
fn always_there(item: Node, src: &str, more: &[&str]) -> bool {
    let harmless = |a: Node| {
        let path = a.named_child(0).and_then(|a| a.named_child(0));
        path.and_then(|p| text(p, src))
            .is_some_and(|p| HARMLESS.contains(&p) || more.contains(&p))
    };
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item" && !harmless(a) {
                return false;
            }
            above = a.prev_sibling();
        }
        // These have their own attributes inside.
        let mut inside = n.walk();
        if matches!(n.kind(), "match_arm" | "field_initializer")
            && n.children(&mut inside)
                .any(|a| a.kind() == "attribute_item" && !harmless(a))
        {
            return false;
        }
        // Inner attributes come before everything else.
        let mut inner = n.walk();
        if matches!(n.kind(), "source_file" | "declaration_list" | "block")
            && n.children(&mut inner)
                .take_while(|c| {
                    c.is_extra() || matches!(c.kind(), "{" | "shebang" | "inner_attribute_item")
                })
                .filter(|c| c.kind() == "inner_attribute_item")
                .any(|c| text(c, src).unwrap_or("cfg").contains("cfg"))
        {
            return false;
        }
        next = n.parent();
    }
    true
}

// ---------------------------------------------------------------- Calls

/// Where Rust needs a constant around `call`; `None` where it does not.
fn needs_const(call: Node) -> Option<&'static str> {
    let mut child = call;
    while let Some(n) = child.parent() {
        let is_field = |field| n.child_by_field_name(field) == Some(child);
        match n.kind() {
            "array_type" | "array_expression" if is_field("length") => {
                return Some("an array length");
            }
            "enum_variant" if is_field("value") => return Some("an enum discriminant"),
            "const_block" => return Some("a `const` block"),
            "const_item" if is_field("value") => return Some("a `const`"),
            "static_item" if is_field("value") => return Some("a `static`"),
            "closure_expression" | "async_block" | "gen_block" | "function_item" | "mod_item" => {
                return None;
            }
            _ => child = n,
        }
    }
    None
}

/// A call of something with a target's name where Rust needs a constant.
struct Call<'a> {
    name: &'a str,
    /// The written path of the function.
    path: Vec<&'a str>,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// Inside another item of that module.
    nested: bool,
    /// The [`outermost`] item around it.
    item: usize,
    /// What needs the constant.
    place: &'static str,
    /// Its line, from 1.
    line: usize,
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
    /// Functions, constants, statics and const parameters with a target's name
    /// that are no members, and the inline modules around a free function
    /// (`None` for all others).
    values: Vec<(&'a str, Option<Vec<&'a str>>)>,
    /// What patterns bind, with the [`outermost`] item around them.
    bound: HashSet<(usize, &'a str)>,
    imports: Vec<Import<'a>>,
    /// Any glob import, and one inside a function.
    glob: bool,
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
            glob: false,
            local_glob: false,
            types: Vec::new(),
        }
    }

    fn add(&mut self, node: Node, src: &'a str, targets: &HashSet<&str>) {
        self.names.add(node, src);
        match node.kind() {
            "call_expression" => self.calls.extend(call(node, src, targets)),
            "function_item"
            | "function_signature_item"
            | "const_item"
            | "static_item"
            | "const_parameter" => {
                let name = name(node, "name", src).filter(|n| targets.contains(n));
                if let Some(name) = name.filter(|_| !is_member(node)) {
                    let free = Some(node).filter(|n| n.kind() == "function_item");
                    self.values
                        .push((name, free.and_then(|n| module_scope(n, src))));
                }
            }
            "identifier" | "shorthand_field_identifier" => {
                let name = text(node, src).map(|t| t.strip_prefix("r#").unwrap_or(t));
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
                    self.glob = true;
                    self.local_glob |= scope.is_none();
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

    /// The path of `call`, with an imported first name written out, as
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
        Some(call.path.clone())
    }

    /// Whether the bare `call`, which [`Resolver`] says is of `t`, may be of
    /// something it doesn't know.
    fn shadowed(&self, call: &Call<'a>, t: &Target<'a>, file: usize) -> bool {
        let is_target =
            |scope: &Option<Vec<&str>>| file == t.file && scope.as_ref() == Some(&t.scope);
        self.glob
            || self.bound.contains(&(call.item, call.name))
            || self
                .imports
                .iter()
                .any(|i| i.alias == call.name && !i.clear)
            || self
                .values
                .iter()
                .any(|(name, scope)| *name == call.name && !is_target(scope))
    }
}

/// The call `node`, if it is of one of the names `targets`, by a path, and
/// always there in a place that needs a constant.
fn call<'a>(node: Node, src: &'a str, targets: &HashSet<&str>) -> Option<Call<'a>> {
    let mut callee = node.child_by_field_name("function")?;
    if callee.kind() == "generic_function" {
        callee = callee.child_by_field_name("function")?;
    }
    if !matches!(callee.kind(), "identifier" | "scoped_identifier") {
        return None;
    }
    let path = segments(text(callee, src)?);
    let name = path.last().copied().filter(|n| targets.contains(n))?;
    let place = needs_const(node)?;
    let (scope, nested) = scope(node, src)?;
    always_there(node, src, HARMLESS_ON_USES).then(|| Call {
        name,
        path,
        scope,
        nested,
        item: outermost(node),
        place,
        line: node.start_position().row + 1,
    })
}

/// The calls of one target in one version of a file.
#[derive(Clone, Default)]
struct Uses {
    count: usize,
    /// What needs the constant at the first one, and its line.
    first: Option<(&'static str, usize)>,
}

/// The calls that need a constant in version `v`, by target and file. `None`
/// when a file can't be parsed again.
fn count<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &[Target<'a>],
    v: usize,
) -> Option<Vec<Vec<Uses>>> {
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
    let mut out = vec![vec![Uses::default(); files.len()]; targets.len()];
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
            let bare = call.path.len() == 1;
            let path = match bare {
                true => Some(call.path.clone()),
                false => facts.expand(call),
            };
            let Some(path) = path else {
                continue;
            };
            for ((t, resolver), uses) in targets.iter().zip(&resolvers).zip(&mut out) {
                if call.name != t.name
                    || resolver.resolve(&path, &at).is_none()
                    || (bare && facts.shadowed(call, t, file))
                {
                    continue;
                }
                if let Some(uses) = uses.get_mut(file) {
                    uses.count += 1;
                    // The walk is in the order of the text.
                    uses.first.get_or_insert((call.place, call.line));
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
    fn const_functions_are_found_in_the_text() {
        for (src, want) in [
            ("const fn a() {}", &["a"][..]),
            ("pub const unsafe\n  fn r#a() {}", &["a"]),
            ("const async fn a() {}", &["a"]),
            ("const extern \"C\" fn a() {}", &["a"]),
            ("const unsafe extern fn a() {}", &["a"]),
            ("const extern \"C", &[]),
            ("const N: fn() = a;", &[]),
            ("const { a() }", &[]),
            ("not_const fn a() {}", &[]),
            ("const_fn a() {}", &[]),
            ("é const fn é() {}", &["é"]),
            ("const fn", &[]),
            ("const", &[]),
        ] {
            let found: Vec<&str> = const_fns(src).into_keys().collect();
            assert_eq!(found, want, "{src}");
        }
    }

    /// Without a candidate, [`run`] stops before it looks at any tree.
    #[test]
    fn only_a_dropped_const_passes_the_text_gate() {
        let was = "const fn a() { b() }";
        let dropped = "fn a() { b() }";
        for (name, base, side, want) in [
            ("dropped", was, dropped, &["a"][..]),
            ("nothing changed", was, was, &[]),
            ("body edit", was, "const fn a() { c() }", &[]),
            ("made const", dropped, was, &[]),
            (
                "new const",
                was,
                "const fn a() { b() }\nconst N: u32 = a();",
                &[],
            ),
            (
                "new const fn",
                was,
                "const fn a() { b() }\nconst fn c() {}",
                &[],
            ),
            ("deleted", was, "", &[]),
            (
                "another const dropped",
                "const N: u32 = 1;",
                "static N: u32 = 1;",
                &[],
            ),
        ] {
            for src in [[base, side, base, side], [base, base, side, side]] {
                let found: Vec<&str> = candidates(&src).into_iter().collect();
                assert_eq!(found, want, "{name}");
            }
        }
        // The merge did not keep it.
        assert!(candidates(&[was, dropped, was, was]).is_empty());
    }

    #[test]
    fn the_files_that_may_declare_a_module() {
        let pair = |a: &str, b: &str| [a.to_string(), b.to_string()];
        for (path, want) in [
            ("src/lib.rs", vec![]),
            ("tests/t.rs", vec![]),
            ("", vec![]),
            ("src/a.rs", vec![("a", pair("src/lib.rs", "src/main.rs"))]),
            (
                "x/src/a/mod.rs",
                vec![("a", pair("x/src/lib.rs", "x/src/main.rs"))],
            ),
            (
                "src/a/b.rs",
                vec![
                    ("a", pair("src/lib.rs", "src/main.rs")),
                    ("b", pair("src/a.rs", "src/a/mod.rs")),
                ],
            ),
        ] {
            assert_eq!(parents(path), want, "{path}");
        }
    }

    #[test]
    fn a_mod_that_may_not_be_there_is_unclear() {
        for (src, want) in [
            ("mod a;", false),
            ("pub(crate) mod a;", false),
            ("#[cfg(x)]\nmod b;\nmod a;", false),
            (
                "#![cfg_attr(docsrs, feature(doc_cfg))]\nmod b;\nmod a;",
                false,
            ),
            ("cfg_if! { if #[cfg(x)] { mod b; } }", false),
            ("mod aa;", false),
            ("#[cfg(x)]\nmod a;", true),
            ("#[cfg(x)] // Only x; not y.\npub mod r#a;", true),
            ("#[cfg(test)]\nmod a {\n    mod b;\n}", true),
            ("#[macro_use]\nmod a;", true),
            ("cfg_if::cfg_if! { if #[cfg(x)] { mod a; } }", true),
            ("cfg_rt! {\n    mod a;\n}", true),
        ] {
            assert_eq!(declares_unclear(src, "a"), want, "{src}");
        }
    }
}
