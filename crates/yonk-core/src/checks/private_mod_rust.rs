//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Rust
//! module private (`pub mod convert;` to `mod convert;`), the other adds a use
//! of a path through it (`use crate::a::convert::f;`) from outside its parent
//! module. Git merges this cleanly, but the result does not compile (`E0603`,
//! module is private).
//!
//! # What counts
//!
//! A module is followed when every version of the merge declares it once, in
//! the same file, one side narrowed who can see it, the other side did not
//! touch that, and the merge kept the narrower form. A use is *out of reach*
//! when it sits in the module's crate, but outside the module that can still
//! see it. A file is reported when the other side added such a use to it and
//! the merged text has one. The narrowing side must have none at all:
//! otherwise it was broken before the merge, or misread here.
//!
//! Modules are placed by their files' paths, so the merge need not contain the
//! `mod` items that lead to them. A path that starts with an imported name
//! (`use crate::a; a::convert::f()`) is followed through that one import.
//!
//! A path in the arguments of a standard macro that takes plain values
//! (`println!("{}", crate::a::convert::f())`) counts like one in other code.
//! It is left out when a file of the merge defines a macro of that name, when
//! the user's file imports one, or when the arguments declare items.
//! A macro that replaces a standard one is not noticed when it comes from a
//! glob import (`use other::*`), from `#[macro_use] extern crate other`, or from
//! a `macro_rules!` in a file that is not part of the merge: its arguments are
//! taken for plain values.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a `mod` under `#[cfg]` or declared twice, `pub(in ..)`, any `#[path]`
//! in the merge, a parent module that two files or an import may hold, an
//! import that may be of a function with the module's name, and an imported
//! name that the file binds more than once, in any module. `crate::` leads
//! nowhere in a file without a path or outside `src` (or under `src/bin`): the
//! file may be any module of its crate. A path into `lib.rs` or `main.rs`,
//! which are roots of two crates, only counts in that file itself.
//!
//! Known misses:
//!
//! - a path in the arguments of any other macro, also of one inside a standard
//!   macro's, or in `#[derive(..)]`;
//! - one from another crate, such as a file in `tests/`: the library's name is
//!   in `Cargo.toml`, which [`run`] is not given (it would need the
//!   repository's files, `Context::repo`);
//! - one that starts with a name imported inside a function or by a glob, or
//!   whose import itself starts with an imported name;
//! - one that reaches an imported name through `self::` or `super::`.
//!
//! # Cost
//!
//! One walk of each version of a file that a side changed and whose four
//! versions all have the word `mod`. Only when a module was narrowed: one walk
//! of every merged file, and then, only if one has a use out of reach, of the
//! other versions that have the module's name. These walks also go through the
//! arguments of the macro calls that have the name.

use super::paths_rust::{children, may_define, name, scope, segments, text, RustFile};
use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, HashSet};
use tree_sitter::Node;

/// The standard macros whose arguments are plain values: the same list as
/// `VALUE_MACROS` in `locals_rust.rs`.
const VALUE_MACROS: &[&str] = &[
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
    // `None`: a file can't be parsed again, so its uses are unknown.
    if let Some(found) = findings(&files, opaque) {
        out.extend(found);
    }
}

fn findings(files: &[RustFile], opaque: &[&str]) -> Option<Vec<Finding>> {
    let places: Vec<Place> = files
        .iter()
        .map(|f| place(f.path.unwrap_or_default()))
        .collect();
    let mut targets = narrowed(files, &places, opaque)?;
    if targets.is_empty() || files.iter().any(|f| f.src.iter().any(|s| moves_modules(s))) {
        return Some(Vec::new());
    }
    let names: HashSet<&str> = targets.iter().map(|t| t.name).collect();

    let merged = Version::new(files, &places, opaque, MERGED, &names)?;
    targets.retain(|t| {
        (0..files.len()).any(|file| merged.out_of_reach(t, file, true) > 0) && !merged.unclear(t)
    });
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, &places, opaque, BASE, &names)?;
    let ours = Version::new(files, &places, opaque, OURS, &names)?;
    let theirs = Version::new(files, &places, opaque, THEIRS, &names)?;

    let mut out = Vec::new();
    for t in &targets {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        let only_mod = [&base, &ours, &theirs, &merged]
            .iter()
            .all(|v| v.only_a_module(t));
        let count = |v: &Version, file| v.out_of_reach(t, file, only_mod);
        // With the paths that may have been such uses all along: moving an
        // import can make one clear.
        let possible = |v: &Version, file| count(v, file) + v.unsure(t, file, only_mod);
        if (0..files.len()).any(|file| count(side, file) > 0) {
            continue; // Broken before the merge.
        }
        for (file, f) in files.iter().enumerate() {
            if count(&merged, file) > 0
                && count(other, file) > count(&base, file)
                && possible(other, file) > possible(&base, file)
            {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message: t.message(),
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

// ---------------------------------------------------------------- Modules

/// Where a file sits in its crate, as [`RustFile`] has it.
struct Place<'a> {
    /// The path up to `src`, or the file itself when it is a crate root of
    /// its own (`tests/x.rs`, `src/bin/x.rs`); empty without a path.
    krate: String,
    /// The module path in that crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
}

/// The crate and module path of the file at `path`.
fn place(path: &str) -> Place<'_> {
    let own_crate = || Place {
        krate: path.to_string(),
        module: Vec::new(),
    };
    let comps: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let Some(i) = comps.iter().rposition(|c| *c == "src") else {
        return own_crate();
    };
    let (krate, module) = comps.split_at(i + 1);
    let mut module = module.to_vec();
    if module.is_empty() || (module.len() > 1 && module.first() == Some(&"bin")) {
        return own_crate();
    }
    if let Some(last) = module.last_mut() {
        *last = last.strip_suffix(".rs").unwrap_or(last);
    }
    match module.as_slice() {
        ["lib" | "main"] => module.clear(),
        [.., "mod"] => {
            module.pop();
        }
        _ => {}
    }
    Place {
        krate: krate.join("/"),
        module,
    }
}

/// A module that one side made harder to see.
struct Target<'a> {
    name: &'a str,
    /// The file that declares it, and the inline modules around it there.
    file: usize,
    scope: Vec<&'a str>,
    /// The full path of its parent module; never empty.
    parent: Vec<&'a str>,
    /// The module that can still see it, with everything below.
    reach: Vec<&'a str>,
    side: MergeSide,
}

impl Target<'_> {
    fn message(&self) -> String {
        let name = self.name;
        let parent = self.parent.last().copied().unwrap_or_default();
        let (narrowed, outside) = if self.reach == self.parent {
            (
                format!("made `mod {name}` private"),
                "outside its parent module",
            )
        } else {
            (
                format!("limited `mod {name}` to `pub(super)`"),
                "outside its reach",
            )
        };
        format!(
            "{} {narrowed}, but {} added a use of `{parent}::{name}` from {outside}",
            self.side.name(),
            self.side.other().name(),
        )
    }
}

/// The modules only one side narrowed; `None` when a file can't be parsed
/// again.
fn narrowed<'a>(
    files: &[RustFile<'_, 'a>],
    places: &[Place<'a>],
    opaque: &[&str],
) -> Option<Vec<Target<'a>>> {
    let mut out = Vec::new();
    for (file, (f, place)) in files.iter().zip(places).enumerate() {
        let changed = f.src[OURS] != f.src[BASE] || f.src[THEIRS] != f.src[BASE];
        if !changed || !f.src.iter().all(|s| s.contains("mod")) {
            continue;
        }
        // The reach of each declaration by version; `None` for one we can't use.
        type Reaches<'a> = [Vec<Option<Vec<&'a str>>>; 4];
        let mut found: BTreeMap<(Vec<&'a str>, &'a str), Reaches<'a>> = BTreeMap::new();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() != "mod_item" {
                    return;
                }
                let (Some(name), Some((scope, false))) =
                    (name(node, "name", src), scope(node, src))
                else {
                    return;
                };
                let parent = [place.module.as_slice(), &scope].concat();
                let reach = (!under_cfg(node, src))
                    .then(|| reach(node, src, parent))
                    .flatten();
                found.entry((scope, name)).or_default()[v].push(reach);
            });
        }
        for ((scope, name), reaches) in found {
            let [Some(base), Some(ours), Some(theirs), Some(merged)] = reaches.map(only) else {
                continue;
            };
            let (side, reach) = if theirs == base {
                (MergeSide::Ours, ours)
            } else if ours == base {
                (MergeSide::Theirs, theirs)
            } else {
                continue;
            };
            let narrower = reach.len() > base.len() && reach.starts_with(&base);
            let parent = [place.module.as_slice(), &scope].concat();
            // All of the crate sees into its root.
            if !narrower || merged != reach || parent.is_empty() || may_define(opaque, "mod", name)
            {
                continue;
            }
            out.push(Target {
                name,
                file,
                scope,
                parent,
                reach,
                side,
            });
        }
    }
    Some(out)
}

/// The one usable declaration of a version.
fn only<T>(mut found: Vec<Option<T>>) -> Option<T> {
    match found.len() {
        1 => found.pop()?,
        _ => None,
    }
}

/// The module of this crate that can see the `mod` item `node` of `parent`,
/// with everything below it: `[]` for the whole crate. `None` when unclear.
fn reach<'a>(node: Node, src: &str, mut parent: Vec<&'a str>) -> Option<Vec<&'a str>> {
    let Some(vis) = children(node)
        .into_iter()
        .find(|n| n.kind() == "visibility_modifier")
    else {
        return Some(parent);
    };
    let vis: String = text(vis, src)?.split_whitespace().collect();
    match vis.as_str() {
        "pub(self)" => Some(parent),
        "pub(super)" => {
            parent.pop()?;
            Some(parent)
        }
        "pub" | "pub(crate)" | "crate" => Some(Vec::new()),
        _ => None,
    }
}

/// Whether `#[cfg]` decides if `item` or a module around it exists.
fn under_cfg(item: Node, src: &str) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        if n.kind() == "mod_item" && has_cfg(n, src) {
            return true;
        }
        next = n.parent();
    }
    false
}

/// Whether a `#[cfg(..)]` or `#[cfg_attr(..)]` is above `item`.
fn has_cfg(item: Node, src: &str) -> bool {
    let mut above = item.prev_sibling();
    while let Some(n) = above.filter(|n| n.is_extra() || n.kind() == "attribute_item") {
        let is_cfg = n.kind() == "attribute_item"
            && text(n, src).is_some_and(|t| {
                t.trim_start_matches(|c: char| c == '#' || c == '[' || c.is_whitespace())
                    .starts_with("cfg")
            });
        if is_cfg {
            return true;
        }
        above = n.prev_sibling();
    }
    false
}

// ---------------------------------------------------------------- Uses

/// What a path that ends at a module's name means.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// `use a::m::{self}` or `use a::m::*`: the module.
    Module,
    /// `use a::m`: everything called `m`, which may be a function too.
    Import,
    /// `a::m` in code: never a module.
    Code,
}

/// A path as it is written.
struct Written<'a> {
    path: Vec<&'a str>,
    end: End,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// Inside another item of that module (a function, an `impl`).
    nested: bool,
    /// The macros whose arguments it is in, outermost first.
    macros: Vec<&'a str>,
    /// In a macro's arguments, where it may be something else than a path.
    doubt: bool,
}

/// A name that an import outside of functions binds.
struct Alias<'a> {
    /// The inline modules around the import.
    scope: Vec<&'a str>,
    name: &'a str,
    /// Where it leads, as written; `[""]` for another crate.
    path: Vec<&'a str>,
}

/// What one version of a file declares, and its paths with a target's name.
#[derive(Default)]
struct Facts<'a> {
    paths: Vec<Written<'a>>,
    /// Each `mod`: the inline modules around it, its name, and whether it has
    /// a body.
    mods: Vec<(Vec<&'a str>, &'a str, bool)>,
    aliases: Vec<Alias<'a>>,
    /// The inline modules with a glob import or a macro call among their
    /// items: they may hold any name.
    open: Vec<Vec<&'a str>>,
    /// Functions, constants, statics and macros, wherever they are.
    values: HashSet<&'a str>,
    /// The macros it defines, wherever they are.
    macros: HashSet<&'a str>,
    /// What imports and items inside functions bind.
    locals: HashSet<&'a str>,
    local_glob: bool,
}

impl<'a> Facts<'a> {
    fn new(f: &RustFile<'_, 'a>, v: usize, names: &HashSet<&str>) -> Option<Self> {
        let mut facts = Facts::default();
        let src = f.src[v];
        // The end of the last `use` or visibility: their paths are no code.
        let mut skip = 0;
        walk(&*f.trees[v].get()?, |node| match node.kind() {
            "use_declaration" => {
                skip = node.end_byte();
                facts.add_use(node, src, names);
            }
            "visibility_modifier" => skip = skip.max(node.end_byte()),
            "scoped_identifier" | "scoped_type_identifier" => {
                if node.start_byte() >= skip && !is_prefix(node) {
                    let path = text(node, src).map(segments).unwrap_or_default();
                    facts.add_path(path, End::Code, node, src, names);
                }
            }
            kind => {
                facts.add_item(node, src);
                if kind == "macro_invocation" {
                    facts.add_macro(node, src, names);
                }
            }
        });
        Some(facts)
    }

    fn add_path(
        &mut self,
        path: Vec<&'a str>,
        end: End,
        node: Node,
        src: &'a str,
        names: &HashSet<&str>,
    ) {
        if !path.iter().any(|s| names.contains(s)) {
            return;
        }
        if let Some((scope, nested)) = scope(node, src) {
            self.paths.push(Written {
                path,
                end,
                scope,
                nested,
                macros: Vec::new(),
                doubt: false,
            });
        }
    }

    /// Add the paths in the arguments of the macro call `node`, which the
    /// parser leaves as tokens.
    fn add_macro(&mut self, node: Node, src: &'a str, names: &HashSet<&str>) {
        if !text(node, src).is_some_and(|t| names.iter().any(|n| t.contains(n))) {
            return;
        }
        let (Some((scope, nested)), Some(called)) = (
            scope(node, src),
            node.child_by_field_name("macro").and_then(|m| text(m, src)),
        ) else {
            return;
        };
        let called = segments(called);
        let (known, called) = match called.as_slice() {
            [name] | ["std" | "core" | "alloc", name] | ["", "std" | "core" | "alloc", name] => {
                (VALUE_MACROS.contains(name), *name)
            }
            _ => (false, ""),
        };
        let first = self.paths.len();
        let mut items = false;
        let mut todo: Vec<(Node, Vec<&'a str>, bool)> = children(node)
            .into_iter()
            .filter(|n| n.kind() == "token_tree")
            .map(|n| (n, vec![called], !known))
            .collect();
        while let Some((group, macros, doubt)) = todo.pop() {
            let tokens = children(group);
            let kind = |i: Option<usize>| i.and_then(|i| tokens.get(i)).map_or("", Node::kind);
            let mut i = 0;
            while let Some(&token) = tokens.get(i) {
                let at = i;
                i += 1;
                items |= declares_item(token, src);
                if token.kind() == "token_tree" {
                    let mut inner = macros.clone();
                    let unknown = match (kind(at.checked_sub(2)), kind(at.checked_sub(1))) {
                        // An attribute, `#[..]` or `#![..]`.
                        (_, "#") | ("#", "!") => true,
                        ("identifier", "!") => {
                            let name = text(tokens[at - 2], src).unwrap_or_default();
                            inner.push(name);
                            !VALUE_MACROS.contains(&name) || kind(at.checked_sub(3)) == "::"
                        }
                        _ => false,
                    };
                    todo.push((token, inner, doubt || unknown));
                    continue;
                }
                if !matches!(token.kind(), "crate" | "self" | "super" | "identifier")
                    || matches!(kind(at.checked_sub(1)), "::" | "." | "$")
                {
                    continue;
                }
                while kind(Some(i)) == "::" && is_segment(kind(Some(i + 1))) {
                    i += 2;
                }
                let path: Vec<&'a str> = tokens[at..i]
                    .iter()
                    .step_by(2)
                    .filter_map(|n| text(*n, src))
                    .flat_map(segments)
                    .collect();
                if path.iter().any(|s| names.contains(s)) {
                    self.paths.push(Written {
                        path,
                        end: End::Code,
                        scope: scope.clone(),
                        nested,
                        macros: macros.clone(),
                        // `a::m!(..)` calls a macro.
                        doubt: doubt || kind(Some(i)) == "!",
                    });
                }
            }
        }
        // They may bind the first name of any of these paths.
        if items {
            self.paths[first..].iter_mut().for_each(|w| w.doubt = true);
        }
    }

    fn add_item(&mut self, node: Node, src: &'a str) {
        if node.kind() == "macro_definition" {
            self.macros.extend(name(node, "name", src));
        }
        match node.kind() {
            "mod_item" => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                match scope(node, src) {
                    Some((scope, false)) => {
                        let inline = node.child_by_field_name("body").is_some();
                        self.mods.push((scope, name, inline));
                    }
                    _ => {
                        self.locals.insert(name);
                    }
                }
            }
            "struct_item" | "union_item" | "enum_item" | "type_item" | "trait_item"
            | "type_parameter" => self.locals.extend(name(node, "name", src)),
            "extern_crate_declaration" => {
                let bound = name(node, "alias", src).or_else(|| name(node, "name", src));
                self.bind(bound, vec![""], scope(node, src));
            }
            "function_item"
            | "function_signature_item"
            | "const_item"
            | "static_item"
            | "macro_definition" => self.values.extend(name(node, "name", src)),
            "macro_invocation" => {
                // `m!();` at the top of a file is an expression.
                let item = node
                    .parent()
                    .filter(|p| p.kind() == "expression_statement")
                    .unwrap_or(node);
                if let Some((scope, false)) = scope(item, src) {
                    self.open.push(scope);
                }
            }
            _ => {}
        }
    }

    /// An import of `path` binds `name` in `scope`, as [`scope`] gives it.
    fn bind(
        &mut self,
        name: Option<&'a str>,
        path: Vec<&'a str>,
        scope: Option<(Vec<&'a str>, bool)>,
    ) {
        let Some(name) = name else { return };
        match scope {
            Some((scope, false)) => self.aliases.push(Alias { scope, name, path }),
            _ => {
                self.locals.insert(name);
            }
        }
    }

    fn add_use(&mut self, item: Node, src: &'a str, names: &HashSet<&str>) {
        let Some(arg) = item.child_by_field_name("argument") else {
            return;
        };
        let scope = scope(item, src);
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
                    match &scope {
                        Some((s, false)) => self.open.push(s.clone()),
                        _ => self.local_glob = true,
                    }
                    let path = joined(node.named_child(0));
                    self.add_path(path, End::Module, item, src, names);
                }
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    let mut end = End::Import;
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds the module `a`.
                        end = End::Module;
                    }
                    let bound = name(node, "alias", src).or(path.last().copied());
                    self.bind(bound, path.clone(), scope.clone());
                    self.add_path(path, end, item, src, names);
                }
                _ => {}
            }
        }
    }

    fn declares(&self, scope: &[&str], name: &str) -> bool {
        self.mods.iter().any(|(s, n, _)| s == scope && *n == name)
    }

    /// Whether something in a function may hide the module's `name` from `w`.
    fn shadowed(&self, w: &Written<'a>, name: &str) -> bool {
        w.nested && (self.local_glob || self.locals.contains(name))
    }

    /// The path of the import that binds the first name of `w`. `None` when the
    /// file binds that name in any other place too, or a glob may.
    fn import(&self, w: &Written<'a>) -> Option<&[&'a str]> {
        let first = *w.path.first()?;
        if (w.nested && self.local_glob)
            || self.locals.contains(first)
            || self.mods.iter().any(|(_, name, _)| *name == first)
        {
            return None;
        }
        let mut bound = self.aliases.iter().filter(|a| a.name == first);
        match (bound.next(), bound.next()) {
            (Some(only), None) if only.scope == w.scope => Some(&only.path),
            _ => None,
        }
    }

    /// The full path that `w`, written in module `at` of the file at `place`,
    /// leads to through modules. `None` when that is unclear.
    fn resolve(
        &self,
        w: &Written<'a>,
        at: &[&'a str],
        place: &Place<'a>,
        file: &RustFile<'_, 'a>,
    ) -> Option<Vec<&'a str>> {
        let (first, rest) = w.path.split_first()?;
        let start = match *first {
            "crate" | "self" | "super" => self.start(first, &w.scope, at, place, file)?,
            child if self.declares(&w.scope, child) => {
                if self.shadowed(w, child) {
                    return None;
                }
                self.start(child, &w.scope, at, place, file)?
            }
            _ => {
                // One import only: `use a::a;` would lead back to itself.
                let (first, rest) = self.import(w)?.split_first()?;
                append(self.start(first, &w.scope, at, place, file)?, rest)?
            }
        };
        append(start, rest)
    }

    /// The module that `first` means at the start of a path in `scope`, which
    /// is the module `at`. `None` for another crate or an import.
    fn start(
        &self,
        first: &'a str,
        scope: &[&'a str],
        at: &[&'a str],
        place: &Place<'a>,
        file: &RustFile<'_, 'a>,
    ) -> Option<Vec<&'a str>> {
        match first {
            // The file may be any module of its crate, not the root.
            "crate" if place.krate == file.path.unwrap_or_default() => None,
            "crate" => Some(Vec::new()),
            "self" => Some(at.to_vec()),
            "super" => append(at.to_vec(), &[first]),
            child if self.declares(scope, child) => append(at.to_vec(), &[child]),
            _ => None,
        }
    }

    /// Whether `w`, which [`resolve`](Self::resolve) leads nowhere of interest,
    /// starts with a name (or an import of one) that this file may bind to
    /// something else than [`resolve`](Self::resolve) knows.
    fn unsure(&self, w: &Written<'a>) -> bool {
        let written = self.import(w).unwrap_or(&w.path);
        let relative = |s: &&str| matches!(*s, "self" | "super");
        let Some(name) = written.iter().copied().find(|s| !relative(s)) else {
            return false;
        };
        let imported = self.aliases.iter().any(|a| a.name == name);
        if written.first().is_some_and(relative) {
            return imported;
        }
        if name == "crate" || name.is_empty() {
            return false;
        }
        self.shadowed(w, name)
            || (!self.declares(&w.scope, name)
                && (imported || self.locals.contains(name) || self.open.contains(&w.scope)))
    }
}

/// `path` with the segments of `rest` after it; `None` above the crate's root.
fn append<'a>(mut path: Vec<&'a str>, rest: &[&'a str]) -> Option<Vec<&'a str>> {
    for seg in rest {
        match *seg {
            "super" => {
                path.pop()?;
            }
            seg => path.push(seg),
        }
    }
    Some(path)
}

/// Whether a scoped name is only the start of a longer path, also of one with
/// type arguments (`a::T::<u8>::new`).
fn is_prefix(node: Node) -> bool {
    let generic = |n: &Node| {
        matches!(
            n.kind(),
            "generic_type" | "generic_type_with_turbofish" | "generic_function"
        )
    };
    let parent = node.parent();
    let above = match parent.filter(generic) {
        Some(n) => n.parent(),
        None => parent,
    };
    above.is_some_and(|n| matches!(n.kind(), "scoped_identifier" | "scoped_type_identifier"))
}

/// Whether a token of this kind can follow `::` in a path. The words that are
/// keywords only in some places are tokens of their own.
fn is_segment(kind: &str) -> bool {
    matches!(
        kind,
        "crate" | "self" | "super" | "identifier" | "primitive_type" | "default" | "union" | "gen"
    )
}

/// Whether `token`, in a macro's arguments, may start an item or an import.
fn declares_item(token: Node, src: &str) -> bool {
    match token.kind() {
        "use" | "mod" | "fn" | "struct" | "enum" | "trait" | "type" | "const" | "static" => true,
        "identifier" => matches!(text(token, src), Some("extern" | "macro_rules")),
        _ => false,
    }
}

/// The files of the merge in one version.
struct Version<'m, 't, 'a> {
    files: &'m [RustFile<'t, 'a>],
    places: &'m [Place<'a>],
    /// The merged files that can't be parsed.
    opaque: &'m [&'m str],
    /// What each file holds, empty for one that matters to no target.
    facts: Vec<Facts<'a>>,
}

impl<'m, 't, 'a> Version<'m, 't, 'a> {
    /// Read version `v`: all files of the merged text, and of the others only
    /// those with one of the targets' `names`.
    fn new(
        files: &'m [RustFile<'t, 'a>],
        places: &'m [Place<'a>],
        opaque: &'m [&'m str],
        v: usize,
        names: &HashSet<&str>,
    ) -> Option<Self> {
        let facts = files
            .iter()
            .map(|f| {
                let src = f.src[v];
                if src.is_empty() || (v != MERGED && !names.iter().any(|n| src.contains(n))) {
                    return Some(Facts::default());
                }
                Facts::new(f, v, names)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Version {
            files,
            places,
            opaque,
            facts,
        })
    }

    /// How many paths in `file` lead through `t` from where it can't be seen.
    /// `only_mod`: nothing else has its name ([`only_a_module`](Self::only_a_module)).
    fn out_of_reach(&self, t: &Target<'a>, file: usize, only_mod: bool) -> usize {
        self.facts.get(file).map_or(0, |facts| {
            let through = |w: &&Written<'a>| self.leads_through(t, file, w, only_mod);
            facts.paths.iter().filter(through).count()
        })
    }

    /// How many more paths in `file` may do so, for all this check can tell.
    fn unsure(&self, t: &Target<'a>, file: usize, only_mod: bool) -> usize {
        self.facts.get(file).map_or(0, |facts| {
            let may = |w: &&Written<'a>| {
                w.path.iter().skip(1).any(|s| *s == t.name)
                    && (self.in_doubt(facts, w) || facts.unsure(w))
                    && !self.leads_through(t, file, w, only_mod)
            };
            facts.paths.iter().filter(may).count()
        })
    }

    /// Whether `w`, in the file with `facts`, is in the arguments of a macro
    /// that may not take plain values: another one, or one with a standard
    /// macro's name.
    fn in_doubt(&self, facts: &Facts<'a>, w: &Written<'a>) -> bool {
        w.doubt
            || w.macros.iter().any(|m| {
                facts.locals.contains(m)
                    || facts.aliases.iter().any(|a| a.name == *m)
                    || self.facts.iter().any(|f| f.macros.contains(m))
                    || may_define(self.opaque, "macro_rules!", m)
            })
    }

    /// Whether `w` in `file` leads through `t` from where it can't be seen.
    fn leads_through(&self, t: &Target<'a>, file: usize, w: &Written<'a>, only_mod: bool) -> bool {
        let (Some(f), Some(place), Some(home), Some(facts)) = (
            self.files.get(file),
            self.places.get(file),
            self.places.get(t.file),
            self.facts.get(file),
        ) else {
            return false;
        };
        if self.in_doubt(facts, w) {
            return false;
        }
        // `lib.rs` and `main.rs` are roots of two crates.
        if file != t.file && (place.krate != home.krate || home.module.is_empty()) {
            return false;
        }
        let at = [place.module.as_slice(), &w.scope].concat();
        if at.starts_with(&t.reach) {
            return false;
        }
        let Some(path) = facts.resolve(w, &at, place, f) else {
            return false;
        };
        match path.strip_prefix(t.parent.as_slice()) {
            Some([name]) if *name == t.name => match w.end {
                End::Module => true,
                End::Import => only_mod,
                End::Code => false,
            },
            Some([name, ..]) => *name == t.name,
            _ => false,
        }
    }

    /// Whether an import of `t`'s name from its parent can only mean `t`.
    fn only_a_module(&self, t: &Target<'a>) -> bool {
        self.facts.get(t.file).is_some_and(|f| {
            !f.values.contains(t.name)
                && !f.open.contains(&t.scope)
                && !f
                    .aliases
                    .iter()
                    .any(|a| a.scope == t.scope && a.name == t.name)
        })
    }

    /// Whether the path of `t`'s parent may lead somewhere else: another file
    /// may be that module, or bind it or a module above it.
    fn unclear(&self, t: &Target<'a>) -> bool {
        let Some(home) = self.places.get(t.file) else {
            return true;
        };
        let leads_to_parent = |place: &Place<'a>, scope: &[&'a str], name: &'a str| {
            t.parent
                .starts_with(&[place.module.as_slice(), scope, &[name]].concat())
        };
        self.files
            .iter()
            .zip(self.places)
            .zip(&self.facts)
            .enumerate()
            .filter(|(_, ((f, place), _))| place.krate == home.krate && !f.src[MERGED].is_empty())
            .any(|(file, ((_, place), facts))| {
                let other = file != t.file;
                (other && place.module == home.module)
                    || facts.mods.iter().any(|(scope, name, inline)| {
                        other && *inline && leads_to_parent(place, scope, name)
                    })
                    || facts.aliases.iter().any(|a| {
                        leads_to_parent(place, &a.scope, a.name)
                            && !facts.declares(&a.scope, a.name)
                    })
            })
    }
}
