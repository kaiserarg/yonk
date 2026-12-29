//! Part of check 1, [`FindingKind::BrokenReference`]: one side changes how many
//! generic parameters a Rust type or trait takes, the other adds a use with the
//! old number of arguments. Git merges this cleanly, but the result does not
//! compile (`E0107`, wrong number of generic arguments). Or one side gives a
//! type its first lifetime (`S` -> `S<'a>`), and the other adds a field of the
//! bare type `S`, where a lifetime can't be left out (`E0106`).
//!
//! # What counts
//!
//! A struct, enum, union or trait is followed when every version of the merge
//! defines it once, in the same place, one side changed its parameters, and the
//! merge kept that. A use is a path with written arguments (`S<i32>`,
//! `S::<i32>`) that leads there. It may start with a module that the file
//! imports once, by a plain `use` in the same inline module
//! (`use crate::a; a::S<i32>`). A file is reported when the merged text has a
//! use that doesn't fit the new parameters, and the other side added it and it
//! did fit there. The side that changed the type must have no such use at all:
//! otherwise it was broken before the merge, or misread here. A path that only
//! may lead to the type doesn't count there: it may be of another type with the
//! same name.
//!
//! A trait is used in an `impl T<u32> for S`, in a bound (`X: T<u32>`), and in
//! any other path with arguments (`dyn T<u32>`, `<S as T<u32>>::f`). Below,
//! "type" means a trait too, unless it says otherwise.
//!
//! The arguments of the standard macros that take plain values (`println!`,
//! `assert!`, `vec!`, ..) are read too, from their tokens. There, `S<` only
//! starts a type inside other generic arguments (`size_of::<S<i32>>()`) or a
//! `<..>` that starts an expression (`<S<i32>>::new()`), or in the type after
//! the `:` of a `let` or a closure parameter (`let s: S<i32> = ..`,
//! `|s: S<i32>| ..`), and `S::<i32>` counts before another `::`. Any other `<`
//! is a comparison.
//!
//! When a type that is no trait had no lifetime and now has one, a bare path to
//! it (`S`, `crate::a::S`) is a use too, but only as the type of a field of a
//! struct, a union or an enum variant, or inside that type: in the arguments of
//! another type (`Vec<S>`), behind a reference or pointer, or in an array or a
//! tuple. In a function's signature or body the lifetime may be left out.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a type (or a module around it) under `#[cfg]` or an attribute not known
//! to leave it alone, any `#[path]` in the merge, a type that an unreadable file
//! mentions, and a bare name that the file also gives to something else.
//! Parameters with a default may be missing, and so may all lifetimes, and in
//! an expression (`S::<'a>::new()`) all types.
//!
//! Known misses: `S::<i32>(..)` (it may be a function), a glob import other
//! than `super::*`, a re-export, an argument of the wrong kind (a type for a
//! constant), and a type under `#[cfg]`. So is `a::S<i32>` when the file binds
//! `a` twice, or imports it with a glob, a `pub use`, a `use` in a function or
//! under `#[cfg]`, or through a re-export or another import; and
//! `self::a::S<i32>` for any imported `a`.
//!
//! Of a bare `S`, the misses are: one in a type alias, an associated type or an
//! `impl` header (`impl S {}`, `E0726`); one that lacks only types or constants
//! (`S` -> `S<T>`); one inside a `dyn`, a `fn` or a binding (`Item = S`) in a
//! field; one in the default of a type parameter; and a field, or an item
//! around it, under `#[cfg]` or an attribute not known to leave it alone. So is
//! a field of type `S<i32>` after `S<T>` became `S<'a, T>`.
//!
//! Of a trait, the misses are: a use that also names an associated type
//! (`T<u32, Out = u8>`); a bare `T` after `T` became `T<A>` or `T<'a>`
//! (`impl T for S`); a trait under an attribute not known to leave it alone
//! (`#[async_trait]`); and a bare name that is also a type parameter or an
//! associated type in that file.
//!
//! With macros, the misses are: the arguments of any other macro, and
//! `macro_rules!` bodies; a standard macro whose name the merge's files
//! redefine, or the file imports from another crate (`pretty_assertions`); a
//! type after `as` or a closure's `->`; a type after the `:` of a `const` or
//! `static`, of a pattern of several tokens (`let P(x): ..`), or in a closure
//! whose first parameter has no type; what follows any other `:` (a field or a
//! binding), as it may be a value or a pattern; `S::<i32> { .. }`; and arguments
//! that hold an item, an attribute or a `$`. A standard name redefined by a glob import, by
//! `#[macro_use]` or in a file no side changed is not noticed.
//!
//! # Cost
//!
//! One text scan for type and trait headers in the files a side changed. Only
//! when a generic type or trait of the base has other parameters on one side,
//! or a type (no trait) without parameters got a lifetime there, and the other
//! side changed a file with its name: one walk of each version of the files
//! with that name for the definitions, then of the merged ones for the uses,
//! and then, only if one doesn't fit, of the other versions.

use super::paths_rust::{
    children, field_text, name, scope, segments, text, At, Home, Names, Resolver, RustFile,
    Target as Strict, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// Attributes that neither remove a type nor change its parameters.
const HARMLESS: &[&str] = &[
    "allow",
    "clap",
    "deny",
    "deprecated",
    "derive",
    "diesel",
    "doc",
    "expect",
    "forbid",
    "must_use",
    "non_exhaustive",
    "repr",
    "serde",
    "sqlx",
    "strum",
    "warn",
];

/// The standard macros whose arguments are plain values.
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

/// The crates that [`VALUE_MACROS`] come from.
const STANDARD: &[&str] = &["alloc", "core", "std"];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let mut names = BTreeSet::new();
    for f in rust() {
        for (name, side) in candidates(&f.src) {
            let other = side.other().version();
            if rust().any(|f| f.src[other] != f.src[BASE] && mentions(f.src[other], name)) {
                names.insert(name);
            }
        }
    }
    // What a file that can't be parsed says about a name is unknown.
    names.retain(|name| !opaque.iter().any(|t| mentions(t, name)));
    if names.is_empty() {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    let mut texts = files.iter().flat_map(|f| &f.src).chain(opaque);
    if texts.any(|s| moves_modules(s)) {
        return;
    }
    // `None`: a file can't be parsed again, so its uses are unknown.
    if let Some(found) = findings(&files, &names) {
        out.extend(found);
    }
}

fn findings(files: &[RustFile], names: &BTreeSet<&str>) -> Option<Vec<Finding>> {
    let targets = targets(files, names)?;
    let mut out = Vec::new();
    if targets.is_empty() {
        return Some(out);
    }
    let merged = uses(files, &targets, MERGED)?;
    let misfits = |u: &Use| targets.get(u.name).is_some_and(|t| !u.fits(t.new));
    if !merged.iter().any(|u| u.clear && misfits(u)) {
        return Some(out);
    }
    let base = uses(files, &targets, BASE)?;
    let ours = uses(files, &targets, OURS)?;
    let theirs = uses(files, &targets, THEIRS)?;

    for (&name, t) in &targets {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        // An unclear use may be of another type with this name: it hides nothing.
        if side.iter().any(|u| u.clear && u.name == name && misfits(u)) {
            continue; // Broken before the merge.
        }
        for (file, f) in files.iter().enumerate() {
            let count = |uses: &[Use], key: &str| {
                uses.iter()
                    .filter(|u| u.file == file && u.name == name && u.key() == key)
                    .count()
            };
            let added = merged
                .iter()
                .filter(|u| u.file == file && u.name == name && u.clear)
                .filter(|u| misfits(u) && u.fits(t.old))
                .find(|u| {
                    let key = u.key();
                    count(other, &key) > count(&base, &key)
                });
            if let Some(added) = added {
                let text = added.text.split_whitespace().collect::<Vec<_>>().join(" ");
                let place = if added.args.bare {
                    format!(" without a lifetime in a field (line {})", added.line)
                } else {
                    String::new()
                };
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(t.side),
                    message: format!(
                        "{} {}, but {} added `{text}`{place}",
                        t.side.name(),
                        change(name, t.old, t.new),
                        t.side.other().name(),
                    ),
                });
            }
        }
    }
    Some(out)
}

/// What a side did to the parameters of the type `name`.
fn change(name: &str, old: Params, new: Params) -> String {
    let first_lifetime = Params {
        lifetimes: 1,
        ..old
    };
    if old.lifetimes == 0 && new == first_lifetime {
        return format!("gave `{name}` a lifetime parameter");
    }
    let only_types = old.lifetimes == new.lifetimes && old.consts == new.consts;
    let (kind, from, to) = if only_types {
        ("type", old.max - old.consts, new.max - new.consts)
    } else {
        let all = |p: Params| p.lifetimes + p.max;
        ("generic", all(old), all(new))
    };
    let nth = match to {
        2 => "second",
        3 => "third",
        4 => "fourth",
        _ => "",
    };
    if from + 1 == to && !nth.is_empty() {
        format!("gave `{name}` a {nth} {kind} parameter")
    } else if from == to {
        format!("changed the {kind} parameters of `{name}`")
    } else {
        let s = if from == 1 { "" } else { "s" };
        format!("changed `{name}` from {from} {kind} parameter{s} to {to}")
    }
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Parameters

/// How many generic parameters a type has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Params {
    lifetimes: usize,
    /// Type and constant parameters without a default.
    required: usize,
    /// All type and constant parameters.
    max: usize,
    /// The constants among them.
    consts: usize,
}

impl Params {
    fn add(&mut self, is_const: bool, has_default: bool) {
        self.max += 1;
        self.required += usize::from(!has_default);
        self.consts += usize::from(is_const);
    }
}

// ---------------------------------------------------------------- Text

/// What looks like a definition, by name: the parameters of each one, or `None`
/// for a list that does not end.
type Headers<'a> = HashMap<&'a str, Vec<Option<Params>>>;

/// The types and traits of the base whose parameters only one side may have
/// changed, and that side, by a look at the text alone. A type without
/// parameters only counts when it may have got a lifetime, such a trait never.
fn candidates<'a>(src: &[&'a str; 4]) -> Vec<(&'a str, MergeSide)> {
    let mut out = changed_headers(src, headers, true);
    out.extend(changed_headers(src, trait_headers, false));
    out
}

/// [`candidates`] among the definitions that `headers` reads. `lifetimes`:
/// whether one without parameters counts when it may have got a lifetime.
fn changed_headers<'a>(
    src: &[&'a str; 4],
    headers: fn(&'a str) -> Headers<'a>,
    lifetimes: bool,
) -> Vec<(&'a str, MergeSide)> {
    let [base, ours, theirs, _] = *src;
    if ours == base && theirs == base {
        return Vec::new();
    }
    let old = headers(base);
    if old.is_empty() {
        return Vec::new();
    }
    let [in_ours, in_theirs] = [ours, theirs].map(|s| (s != base).then(|| headers(s)));
    old.iter()
        .filter_map(|(name, params)| {
            let changed = |side: &Option<Headers>| {
                side.as_ref()
                    .and_then(|all| all.get(name))
                    .is_some_and(|new| new != params)
            };
            let (side, new) = match (changed(&in_ours), changed(&in_theirs)) {
                (true, false) => (MergeSide::Ours, &in_ours),
                (false, true) => (MergeSide::Theirs, &in_theirs),
                _ => return None,
            };
            let generic = || params.iter().any(|p| *p != Some(Params::default()));
            let has_lifetime = || {
                new.as_ref()
                    .and_then(|all| all.get(name))
                    .is_some_and(|new| new.iter().flatten().any(|p| p.lifetimes > 0))
            };
            (generic() || (lifetimes && has_lifetime())).then_some((*name, side))
        })
        .collect()
}

/// Everything that looks like the definition of a struct, enum or union.
fn headers(src: &str) -> Headers<'_> {
    headers_of(src, &["struct", "enum", "union"])
}

/// Everything that looks like the definition of a trait.
fn trait_headers(src: &str) -> Headers<'_> {
    headers_of(src, &["trait"])
}

/// Everything that looks like a definition with one of the keywords `words`.
fn headers_of<'a>(src: &'a str, words: &[&str]) -> Headers<'a> {
    let mut out = Headers::new();
    for word in words {
        for (i, _) in src.match_indices(word) {
            let (before, rest) = src.split_at(i);
            if before.chars().next_back().is_some_and(is_word) {
                continue;
            }
            if let Some((name, params)) = header(rest, word) {
                out.entry(name).or_default().push(params);
            }
        }
    }
    out
}

/// The name and parameters of the `word` definition that `text` starts with.
fn header<'a>(text: &'a str, word: &str) -> Option<(&'a str, Option<Params>)> {
    let rest = text.strip_prefix(word)?;
    let name = rest.trim_start();
    if name.len() == rest.len() {
        return None;
    }
    let name = name.strip_prefix("r#").unwrap_or(name);
    let (name, rest) = name.split_at(name.find(|c| !is_word(c)).unwrap_or(name.len()));
    if name.is_empty() {
        return None;
    }
    let params = match rest.trim_start().strip_prefix('<') {
        Some(list) => parameters(list),
        None => Some(Params::default()),
    };
    Some((name, params))
}

/// The parameters in `list`, which starts after the `<`.
fn parameters(list: &str) -> Option<Params> {
    let mut out = Params::default();
    let mut depth = 0usize;
    let mut start = 0;
    let mut has_default = false;
    let mut previous = ' ';
    for (i, c) in list.char_indices() {
        let arrow = c == '>' && previous == '-'; // `Fn() -> T`
        let ends = depth == 0 && !arrow && matches!(c, ',' | '>');
        match c {
            _ if ends => {
                let one = list.get(start..i)?.trim();
                if one.starts_with('\'') {
                    out.lifetimes += 1;
                } else if !one.is_empty() {
                    let is_const = one
                        .strip_prefix("const")
                        .is_some_and(|rest| rest.starts_with(char::is_whitespace));
                    out.add(is_const, has_default);
                }
                if c == '>' {
                    return Some(out);
                }
                start = i + 1;
                has_default = false;
            }
            '<' | '(' | '[' | '{' => depth += 1,
            _ if arrow => {}
            '>' | ')' | ']' | '}' => depth = depth.checked_sub(1)?,
            '=' if depth == 0 => has_default = true,
            _ => {}
        }
        previous = c;
    }
    None
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// ---------------------------------------------------------------- Types

/// A type or trait whose parameters one side changed. Its place is the same in
/// every version.
struct Target<'a> {
    home: Home<'a>,
    is_trait: bool,
    side: MergeSide,
    old: Params,
    new: Params,
}

impl Target<'_> {
    /// Whether a bare use in a field, fine before, now lacks a lifetime. A bare
    /// trait is no field's type.
    fn gained_lifetime(&self) -> bool {
        !self.is_trait && self.old.lifetimes == 0 && self.new.lifetimes > 0
    }
}

impl<'a> Versions<'a> for Target<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.home
    }
}

/// One definition.
struct Definition<'a> {
    file: usize,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    is_trait: bool,
    params: Params,
}

impl Definition<'_> {
    /// Whether `other` is the same item, whatever its parameters are.
    fn same_place(&self, other: &Self) -> bool {
        (self.file, &self.scope, self.is_trait) == (other.file, &other.scope, other.is_trait)
    }
}

/// The types and traits out of `names` whose parameters only one side changed;
/// `None` when a file can't be parsed again.
fn targets<'a>(
    files: &[RustFile<'_, 'a>],
    names: &BTreeSet<&str>,
) -> Option<BTreeMap<&'a str, Target<'a>>> {
    // By version; `None` for a definition we can't use.
    type Definitions<'a> = [Vec<Option<Definition<'a>>>; 4];
    let mut found: BTreeMap<&'a str, Definitions<'a>> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !names.iter().any(|n| mentions(src, n)) {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if !matches!(
                    node.kind(),
                    "struct_item" | "enum_item" | "union_item" | "type_item" | "trait_item"
                ) {
                    return;
                }
                if let Some(name) = name(node, "name", src).filter(|n| names.contains(n)) {
                    let definition = definition(node, src).map(|(scope, params)| Definition {
                        file,
                        scope,
                        is_trait: node.kind() == "trait_item",
                        params,
                    });
                    found.entry(name).or_default()[v].push(definition);
                }
            });
        }
    }
    let mut out = BTreeMap::new();
    for (name, definitions) in found {
        let [[Some(base)], [Some(ours)], [Some(theirs)], [Some(merged)]] =
            definitions.each_ref().map(Vec::as_slice)
        else {
            continue;
        };
        if [ours, theirs, merged].iter().any(|d| !d.same_place(base)) {
            continue;
        }
        let (old, new) = (base.params, merged.params);
        let side = match (ours.params == old, theirs.params == old) {
            (false, true) if ours.params == new => MergeSide::Ours,
            (true, false) if theirs.params == new => MergeSide::Theirs,
            _ => continue,
        };
        let target = Target {
            home: Home {
                file: base.file,
                scope: base.scope.clone(),
            },
            is_trait: base.is_trait,
            side,
            old,
            new,
        };
        out.insert(name, target);
    }
    Some(out)
}

/// The inline modules around the type or trait `item` and its parameters, if
/// both are clear.
fn definition<'a>(item: Node, src: &'a str) -> Option<(Vec<&'a str>, Params)> {
    if !matches!(
        item.kind(),
        "struct_item" | "enum_item" | "union_item" | "trait_item"
    ) || !always_there(item, src)
    {
        return None;
    }
    let (scope, false) = scope(item, src)? else {
        return None; // Inside a function.
    };
    let mut params = Params::default();
    if let Some(list) = item.child_by_field_name("type_parameters") {
        for n in children(list).into_iter().filter(Node::is_named) {
            match n.kind() {
                "lifetime_parameter" => params.lifetimes += 1,
                "type_parameter" => {
                    params.add(false, n.child_by_field_name("default_type").is_some());
                }
                "const_parameter" => params.add(true, n.child_by_field_name("value").is_some()),
                // `#[cfg]` may remove the next one.
                _ => return None,
            }
        }
    }
    Some((scope, params))
}

/// Whether `item` and the modules around it have only [`HARMLESS`]
/// attributes: no `#[cfg]`, and no macro that may rewrite it.
fn always_there(item: Node, src: &str) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        if !harmless_attributes(n, src) {
            return false;
        }
        next = n.parent();
    }
    true
}

/// Whether the attributes just above `item` are all [`HARMLESS`].
fn harmless_attributes(item: Node, src: &str) -> bool {
    let mut above = item.prev_sibling();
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
    true
}

// ---------------------------------------------------------------- Imports

/// What one version of a file binds that a path may start with (`a` in
/// `a::S<i32>`).
#[derive(Default)]
struct Imports<'a> {
    uses: Vec<Import<'a>>,
    /// The names of items and type parameters, wherever they are.
    others: HashSet<&'a str>,
    /// A `use ..::*` inside a function, which may shadow any name there.
    local_glob: bool,
}

/// One name a `use` binds.
struct Import<'a> {
    alias: &'a str,
    path: Vec<&'a str>,
    /// The inline modules around it; `None` inside a function.
    scope: Option<Vec<&'a str>>,
    /// Neither a re-export nor under an attribute that may remove it.
    plain: bool,
}

impl<'a> Imports<'a> {
    fn add(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "struct_item" | "union_item" | "enum_item" | "type_item" | "trait_item"
            | "mod_item" | "type_parameter" => self.others.extend(name(node, "name", src)),
            "extern_crate_declaration" => {
                self.others.extend(name(node, "name", src));
                self.others.extend(name(node, "alias", src));
            }
            "use_declaration" => self.add_use(node, src),
            _ => {}
        }
    }

    fn add_use(&mut self, item: Node, src: &'a str) {
        let Some(arg) = item.child_by_field_name("argument") else {
            return;
        };
        let scope = scope(item, src).and_then(|(s, nested)| (!nested).then_some(s));
        let exported = || {
            children(item)
                .iter()
                .any(|c| c.kind() == "visibility_modifier")
        };
        let plain = harmless_attributes(item, src) && !exported();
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
                    let path = joined(node.child_by_field_name("path"));
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                }
                "use_wildcard" => self.local_glob |= scope.is_none(),
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let alias = name(node, "alias", src);
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds `a`.
                    }
                    if let Some(alias) = alias.or(path.last().copied()) {
                        self.uses.push(Import {
                            alias,
                            path,
                            scope: scope.clone(),
                            plain,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether a `use` binds `alias` to something outside the standard library.
    fn replaces(&self, alias: &str) -> bool {
        let standard = |u: &Import| u.path.first().is_some_and(|c| STANDARD.contains(c));
        self.uses.iter().any(|u| u.alias == alias && !standard(u))
    }

    /// The target that `path` leads to, and whether that is clear: `false`
    /// when it only may lead there.
    fn resolve<'t>(
        &self,
        path: &[&'a str],
        at: &At<'_, 'a>,
        resolver: &Resolver<'_, 't, 'a, Target<'a>>,
    ) -> Option<(&'a str, bool)> {
        let direct = resolver.resolve(path, at).map(|name| (name, true));
        let Some((first, rest @ [.., last])) = path.split_first() else {
            return direct; // A bare name: `Names` knows its imports.
        };
        let named = || self.uses.iter().filter(|u| u.alias == *first);
        let here = |u: &Import| match &u.scope {
            Some(scope) => *scope == at.scope,
            None => at.nested,
        };
        if named().next().is_none() || (direct.is_some() && !named().any(here)) {
            return direct;
        }
        let unclear = || Some((*resolver.items.get_key_value(last)?.0, false));
        let mut all = named();
        let (Some(import), None) = (all.next(), all.next()) else {
            return unclear();
        };
        let hidden = self.others.contains(first) || (at.nested && self.local_glob);
        if hidden || !import.plain || import.scope.as_ref() != Some(&at.scope) {
            return unclear();
        }
        let full = [import.path.as_slice(), rest].concat();
        if let Some(name) = resolver.resolve(&full, at) {
            return Some((name, true));
        }
        // Another crate's module, unless the import may lead to a re-export.
        let foreign = import.path.first().is_some_and(|root| {
            !matches!(*root, "crate" | "self" | "super")
                && !self.others.contains(root)
                && !self.uses.iter().any(|u| u.alias == *root)
        });
        if foreign {
            return None;
        }
        unclear()
    }
}

// ---------------------------------------------------------------- Uses

/// A path to a target with generic arguments, or a bare one in a field.
struct Use<'a> {
    /// The target's name.
    name: &'a str,
    file: usize,
    text: &'a str,
    /// Its line in this version, from 1; for a use in a macro, the macro's.
    line: usize,
    args: Args,
    /// Whether the path surely leads to the target. If not, the use is neither
    /// reported nor taken as a sign that a side was broken before the merge. It
    /// only counts when looking for what a side added: a use that a side merely
    /// made clear is not new.
    clear: bool,
}

impl Use<'_> {
    fn fits(&self, p: Params) -> bool {
        let Args {
            lifetimes,
            others,
            inferred,
            bare,
        } = self.args;
        (lifetimes == 0 || lifetimes == p.lifetimes)
            && !(bare && p.lifetimes > 0)
            && (inferred || (p.required..=p.max).contains(&others))
    }

    /// The text without whitespace, to find the same use in another version.
    fn key(&self) -> String {
        self.text.split_whitespace().collect()
    }
}

/// The arguments a use has.
#[derive(Clone, Copy)]
struct Args {
    lifetimes: usize,
    /// Types and constants.
    others: usize,
    /// Whether types and constants are left to the compiler: `S::<'a>::new()`.
    inferred: bool,
    /// A field's type without any `<..>`, where a lifetime can't be left out.
    bare: bool,
}

/// The uses of `targets` in version `v`, by file: first those with arguments in
/// ordinary code, in source order, then the bare ones in fields, then those in
/// macros. `None` when a file can't be parsed again.
fn uses<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &BTreeMap<&'a str, Target<'a>>,
    v: usize,
) -> Option<Vec<Use<'a>>> {
    let resolver = Resolver::new(files, targets);
    let read_fields = targets.values().any(Target::gained_lifetime);
    let redefined: HashSet<&str> = files.iter().flat_map(|f| macro_rules(f.src[v])).collect();
    let mut out = Vec::new();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !targets.keys().any(|n| mentions(src, n)) {
            continue;
        }
        let mut names = Names::new(Strict::Enum);
        // `Names` leaves enums out, but one may hide an import's `as` name.
        let mut enums = HashSet::new();
        let mut generic = Vec::new();
        // The first node of each field, for its attributes, and its type.
        let mut fields = Vec::new();
        // The tokens of a macro, and whether they may be plain values.
        let mut macros = Vec::new();
        let mut imports = Imports::default();
        let tree = f.trees[v].get()?;
        walk(&tree, |node| {
            imports.add(node, src);
            match node.kind() {
                // Every type with a target's name is the target ([`targets`]).
                "struct_item" | "union_item" | "enum_item" | "trait_item"
                    if name(node, "name", src).is_some_and(|n| targets.contains_key(n)) => {}
                "enum_item" => enums.extend(name(node, "name", src)),
                "generic_type" | "generic_type_with_turbofish" => generic.push(node),
                "field_declaration" if read_fields => {
                    fields.extend(node.child_by_field_name("type").map(|t| (node, t)));
                }
                "ordered_field_declaration_list" if read_fields => {
                    let mut cursor = node.walk();
                    let types = node.children_by_field_name("type", &mut cursor);
                    fields.extend(types.map(|t| (tuple_field(t), t)));
                }
                "macro_invocation" => {
                    let tokens = children(node)
                        .into_iter()
                        .find(|c| c.kind() == "token_tree");
                    macros.extend(tokens.map(|t| (t, standard_macro(node, src))));
                }
                "macro_rule" => {
                    macros.extend(node.child_by_field_name("right").map(|t| (t, None)));
                }
                _ => names.add(node, src),
            }
        });
        let resolve = |node: Node, path: &[&'a str]| {
            if matches!(path, [one] if enums.contains(one)) {
                return None;
            }
            let (scope, nested) = scope(node, src)?;
            let at = At {
                v,
                file,
                names: &names,
                scope,
                nested,
            };
            imports.resolve(path, &at, &resolver)
        };
        for node in generic {
            let Some(path) = field_text(node, "type", src).map(segments) else {
                continue;
            };
            let Some((name, clear)) = resolve(node, &path) else {
                continue;
            };
            if let (Some(args), Some(text)) = (arguments(node, src), text(node, src)) {
                out.push(Use {
                    name,
                    file,
                    text,
                    line: line(node),
                    args,
                    clear,
                });
            }
        }
        for (field, field_type) in fields {
            for node in bare_types(field_type) {
                let Some(text) = text(node, src) else {
                    continue;
                };
                let Some((name, clear)) = resolve(node, &segments(text)) else {
                    continue;
                };
                if !targets.get(name).is_some_and(Target::gained_lifetime) {
                    continue;
                }
                out.push(Use {
                    name,
                    file,
                    text,
                    line: line(node),
                    args: Args {
                        lifetimes: 0,
                        others: 0,
                        inferred: false,
                        bare: true,
                    },
                    clear: clear && always_there(field, src),
                });
            }
        }
        let plain = |name: &str| {
            VALUE_MACROS.contains(&name) && !redefined.contains(name) && !imports.replaces(name)
        };
        for (tokens, name) in macros {
            let value = name.is_some_and(plain);
            for found in macro_uses(tokens, value, plain, src) {
                let Some((name, clear)) = resolve(tokens, &segments(found.path)) else {
                    continue;
                };
                out.push(Use {
                    name,
                    file,
                    text: found.text,
                    line: line(tokens),
                    args: found.args,
                    clear: clear && found.clear,
                });
            }
        }
    }
    Some(out)
}

/// The line `node` starts on, from 1.
fn line(node: Node) -> usize {
    node.start_position().row + 1
}

/// The first node after the attributes of the tuple field with type
/// `field_type`: its `pub`, if it has one.
fn tuple_field(field_type: Node) -> Node {
    let mut before = field_type.prev_sibling();
    while let Some(n) = before.filter(Node::is_extra) {
        before = n.prev_sibling();
    }
    before
        .filter(|n| n.kind() == "visibility_modifier")
        .unwrap_or(field_type)
}

/// The paths without arguments in a field's type, in source order, where a
/// lifetime can't be left out. In `fn(S)` and `dyn Fn(S)` it can.
fn bare_types(field_type: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut todo = vec![field_type];
    while let Some(node) = todo.pop() {
        match node.kind() {
            "type_identifier" | "scoped_type_identifier" => out.push(node),
            "generic_type" => {
                let list = node.child_by_field_name("type_arguments");
                todo.extend(list.into_iter().flat_map(children));
            }
            "reference_type" | "pointer_type" => todo.extend(node.child_by_field_name("type")),
            "array_type" => todo.extend(node.child_by_field_name("element")),
            "tuple_type" => todo.extend(children(node)),
            _ => {}
        }
    }
    out.sort_by_key(Node::start_byte);
    out
}

/// The arguments of a generic type; `None` for any that is no argument for a
/// parameter: `Out = u32` names a trait's associated type.
fn arguments(node: Node, src: &str) -> Option<Args> {
    let list = node.child_by_field_name("type_arguments")?;
    let (mut lifetimes, mut others) = (0, 0);
    for n in children(list).into_iter().filter(Node::is_named) {
        match n.kind() {
            "lifetime" => lifetimes += 1,
            "type_binding" | "trait_bounds" => return None,
            _ if n.is_error() || n.is_missing() => return None,
            _ => others += 1,
        }
    }
    let path = src.get(node.start_byte()..list.start_byte())?;
    Some(Args {
        lifetimes,
        others,
        inferred: others == 0 && path.trim_end().ends_with("::"),
        bare: false,
    })
}

// ---------------------------------------------------------------- Macros

/// The names of the `macro_rules!` in `src`, by a look at the text alone.
fn macro_rules(src: &str) -> impl Iterator<Item = &str> {
    src.split("macro_rules").skip(1).filter_map(|rest| {
        let name = rest.trim_start().strip_prefix('!')?.trim_start();
        let name = name.strip_prefix("r#").unwrap_or(name);
        name.split(|c| !is_word(c)).next().filter(|n| !n.is_empty())
    })
}

/// The name of the macro that `call` runs, if its path may lead to the standard
/// library: `println` or `std::println`.
fn standard_macro<'a>(call: Node, src: &'a str) -> Option<&'a str> {
    let path = segments(field_text(call, "macro", src)?);
    let (name, before) = path.split_last()?;
    before
        .first()
        .map_or(true, |krate| STANDARD.contains(krate))
        .then_some(*name)
}

/// A path with generic arguments among a macro's tokens.
struct MacroUse<'a> {
    start: usize,
    path: &'a str,
    text: &'a str,
    args: Args,
    /// Whether this surely is a type in a plain value.
    clear: bool,
}

/// An open `<` among a macro's tokens.
struct Frame {
    /// The bytes of the path before it; `None` when it has none we can follow.
    path: Option<(usize, usize)>,
    /// `::` before the `<`.
    turbofish: bool,
    lifetimes: usize,
    others: usize,
    /// Whether the argument being read is a lifetime; `None` before its first
    /// token.
    argument: Option<bool>,
    /// It has something that is no argument for a parameter (`Out = u32`).
    odd: bool,
}

impl Frame {
    /// Read one token directly inside this `<..>`.
    fn read(&mut self, token: &str) {
        match token {
            "," => {
                self.odd |= self.argument.is_none();
                self.end_argument();
            }
            "=" | ":" => self.odd = true,
            _ => {
                self.argument.get_or_insert(token == "'");
            }
        }
    }

    fn end_argument(&mut self) {
        match self.argument.take() {
            Some(true) => self.lifetimes += 1,
            Some(false) => self.others += 1,
            None => {}
        }
    }

    /// The use that this `<..>` is, when it ends at byte `end`.
    fn close(mut self, end: usize, clear: bool, src: &str) -> Option<MacroUse<'_>> {
        self.end_argument(); // Or a trailing comma.
        let (start, path_end) = self.path.filter(|_| !self.odd)?;
        Some(MacroUse {
            start,
            path: src.get(start..path_end)?,
            text: src.get(start..end)?,
            args: Args {
                lifetimes: self.lifetimes,
                others: self.others,
                inferred: self.others == 0 && self.turbofish,
                bare: false,
            },
            clear,
        })
    }
}

/// The paths with generic arguments in `tree`, the tokens of a macro, in source
/// order. None is clear unless the macro takes plain values (`value`); `plain`
/// says so of a macro called in them.
fn macro_uses<'a>(
    tree: Node,
    value: bool,
    plain: impl Fn(&str) -> bool,
    src: &'a str,
) -> Vec<MacroUse<'a>> {
    let mut out = Vec::new();
    if !text(tree, src).is_some_and(|t| t.contains('<')) {
        return out;
    }
    // Something we may misread makes every use in the macro unclear.
    let mut doubt = false;
    // Groups to read, whether they are inside a type, and whether they are clear.
    let mut todo = vec![(tree, false, value)];
    while let Some((group, mut is_type, clear)) = todo.pop() {
        let is_array = group.child(0).is_some_and(|c| c.kind() == "[");
        let mut tokens = children(group);
        tokens.retain(|t| !matches!(t.kind(), "(" | ")" | "[" | "]" | "{" | "}"));
        let kind = |i: Option<usize>| i.and_then(|i| tokens.get(i)).map(Node::kind);
        let mut frames: Vec<Frame> = Vec::new();
        // Inside the type after a `:`: the tokens that end it.
        let mut until: Option<&[&str]> = None;
        for (i, &token) in tokens.iter().enumerate() {
            let typed = is_type || until.is_some() || !frames.is_empty();
            let before = kind(i.checked_sub(1));
            // Whether a `<` here opens generic arguments; if not, it compares.
            let opens = typed || before == Some("::") || starts_expression(before);
            let closes = match token.kind() {
                ">" => 1,
                ">>" => 2,
                _ => 0,
            };
            if closes == 0 {
                if let Some(frame) = frames.last_mut() {
                    frame.read(token.kind());
                }
            }
            match token.kind() {
                "token_tree" | "token_repetition" => {
                    let block = token.child(0).is_some_and(|c| c.kind() == "{");
                    let called = (before == Some("!"))
                        .then(|| i.checked_sub(2))
                        .flatten()
                        .filter(|&m| is_name(kind(Some(m))));
                    let clear = clear
                        && called.map_or(true, |m| {
                            kind(m.checked_sub(1)) != Some("::")
                                && tokens
                                    .get(m)
                                    .and_then(|m| text(*m, src))
                                    .is_some_and(&plain)
                        });
                    todo.push((token, typed && !block, clear));
                }
                "<" if opens => frames.push(open(&tokens, i)),
                "<<" if opens => doubt = true,
                ">=" | ">>=" | "<=" | "<<=" if !frames.is_empty() => doubt = true,
                ">" | ">>" => {
                    doubt |= closes == 2 && frames.len() == 1;
                    for n in 1..=closes {
                        let Some(frame) = frames.pop() else {
                            break;
                        };
                        // Outside a type, `S::<i32>(..)` may be a function.
                        let in_type = is_type || until.is_some() || !frames.is_empty();
                        if in_type || kind(Some(i + 1)) == Some("::") {
                            out.extend(frame.close(token.start_byte() + n, clear, src));
                        }
                    }
                }
                // The length in `[T; N]`.
                ";" if is_array => is_type = false,
                // An item or attribute may give a name another meaning.
                "#" | "$" | "struct" | "enum" | "union" | "type" | "trait" | "use" | "mod"
                | "fn" | "impl" => doubt = true,
                "identifier" if text(token, src) == Some("macro_rules") => doubt = true,
                _ => {}
            }
            if frames.is_empty() {
                if until.is_some_and(|ends| ends.contains(&token.kind())) {
                    until = None;
                } else if until.is_none() && !is_type && token.kind() == ":" {
                    until = annotation(&tokens, i);
                }
            }
        }
        doubt |= !frames.is_empty() || until.is_some();
    }
    if doubt {
        out.iter_mut().for_each(|u| u.clear = false);
    }
    out.sort_by_key(|u| u.start);
    out
}

/// Whether an expression starts after the token `before`, so that a `<` there
/// can't compare.
fn starts_expression(before: Option<&str>) -> bool {
    matches!(
        before,
        None | Some("," | "=" | "==" | "!=" | "&" | "&&" | "||" | "!" | "*" | ";")
    )
}

/// The tokens that end the type which the `:` at `tokens[i]` starts. `None` when
/// a value or a pattern may follow: only `let x:` and `|x:` are sure.
fn annotation(tokens: &[Node], i: usize) -> Option<&'static [&'static str]> {
    // The kind of the token `n` before the `:`.
    let back = |n: usize| i.checked_sub(n).and_then(|i| tokens.get(i)).map(Node::kind);
    if !matches!(back(1), Some("identifier" | "_" | "token_tree")) {
        return None;
    }
    let mutable = back(2) == Some("mutable_specifier");
    match back(2 + usize::from(mutable)) {
        Some("let") => Some(&["=", ";"]),
        Some("|") => Some(&["|"]),
        _ => None,
    }
}

/// Whether a token of this kind may be a segment of a path. Some keywords are
/// only reserved in places.
fn is_name(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some("identifier" | "self" | "super" | "crate" | "default" | "gen")
    )
}

/// The generic arguments that the `<` at `tokens[i]` opens.
fn open(tokens: &[Node], i: usize) -> Frame {
    // The token `n` before the `<`.
    let back = |n: usize| i.checked_sub(n).and_then(|i| tokens.get(i));
    let is = |n: usize, kind: &str| back(n).is_some_and(|t| t.kind() == kind);
    let named = |n: usize| is_name(back(n).map(Node::kind));
    let turbofish = is(1, "::");
    let last = 1 + usize::from(turbofish);
    let mut first = last;
    while is(first + 1, "::") && named(first + 2) {
        first += 2;
    }
    let whole = named(last) && !["::", ".", "$", "'"].iter().any(|k| is(first + 1, k));
    Frame {
        path: back(first)
            .zip(back(last))
            .filter(|_| whole)
            .map(|(a, b)| (a.start_byte(), b.end_byte())),
        turbofish,
        lifetimes: 0,
        others: 0,
        argument: None,
        odd: false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    fn params(lifetimes: usize, required: usize, max: usize, consts: usize) -> Params {
        Params {
            lifetimes,
            required,
            max,
            consts,
        }
    }

    #[test]
    fn headers_are_read_from_the_text() {
        for (src, name, want) in [
            ("struct S;", "S", Some(params(0, 0, 0, 0))),
            ("pub struct S<T>(T);", "S", Some(params(0, 1, 1, 0))),
            ("enum r#S <'a, T,> {}", "S", Some(params(1, 1, 1, 0))),
            (
                "union S<\n    T,\n    U,\n> {}",
                "S",
                Some(params(0, 2, 2, 0)),
            ),
            ("struct S<T, U = Vec<T>>(T);", "S", Some(params(0, 1, 2, 0))),
            (
                "struct S<F: Fn(i32, u8) -> T, T>(F);",
                "S",
                Some(params(0, 2, 2, 0)),
            ),
            (
                "struct S<I: Iterator<Item = u8>>(I);",
                "S",
                Some(params(0, 1, 1, 0)),
            ),
            (
                "struct S<const N: usize, const M: usize = 3>;",
                "S",
                Some(params(0, 1, 2, 2)),
            ),
            (
                "struct S<T = [u8; { 1 + 2 }]>(T);",
                "S",
                Some(params(0, 0, 1, 0)),
            ),
            (
                "struct S<constant>(constant);",
                "S",
                Some(params(0, 1, 1, 0)),
            ),
            ("struct S<>;", "S", Some(params(0, 0, 0, 0))),
            ("struct é<é>(é);", "é", Some(params(0, 1, 1, 0))),
            ("struct S<T", "S", None),
            ("struct S<é", "S", None),
            ("struct S<T)>", "S", None),
        ] {
            assert_eq!(headers(src), HashMap::from([(name, vec![want])]), "{src}");
        }
        for src in [
            "",
            "struct",
            "struct ",
            "é",
            "structS<T>",
            "my_struct S<T>",
            "éenum S<T>",
            "a.union(b)",
        ] {
            assert_eq!(headers(src), HashMap::new(), "{src}");
        }
    }

    #[test]
    fn trait_headers_are_read_from_the_text() {
        let src = "pub unsafe trait T<A: Fn(u8) -> u8, B = u32>: X<A> {}";
        let want = HashMap::from([("T", vec![Some(params(0, 1, 2, 0))])]);
        assert_eq!(trait_headers(src), want);
        assert_eq!(headers(src), HashMap::new());
        for src in ["my_trait T<A>", "struct T<A>(A);", "traits T<A>"] {
            assert_eq!(trait_headers(src), HashMap::new(), "{src}");
        }
    }

    #[test]
    fn a_change_is_put_into_words() {
        let types = |n| params(0, n, n, 0);
        for (old, new, want) in [
            (types(1), types(2), "gave `S` a second type parameter"),
            (types(2), types(3), "gave `S` a third type parameter"),
            (types(1), types(3), "changed `S` from 1 type parameter to 3"),
            (
                types(4),
                types(5),
                "changed `S` from 4 type parameters to 5",
            ),
            (
                types(2),
                types(1),
                "changed `S` from 2 type parameters to 1",
            ),
            (types(1), types(0), "changed `S` from 1 type parameter to 0"),
            (
                types(1),
                params(0, 2, 2, 1),
                "gave `S` a second generic parameter",
            ),
            (
                params(1, 0, 0, 0),
                params(2, 0, 0, 0),
                "gave `S` a second generic parameter",
            ),
            (
                params(1, 1, 1, 0),
                types(1),
                "changed `S` from 2 generic parameters to 1",
            ),
            (
                params(0, 1, 2, 0),
                types(2),
                "changed the type parameters of `S`",
            ),
        ] {
            assert_eq!(change("S", old, new), want);
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["src/a.rs", "src/b.rs"])
            .map(|(&[base, ours, theirs, merged], path)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).unwrap()
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_type_changed_its_parameters() {
        const ONE: &str = "pub struct S<T>(pub T);\n";
        const TWO: &str = "pub struct S<T, U>(pub T, pub U);\n";
        const RENAMED: &str = "pub struct S<X>(pub X);\n";
        const FIELD: &str = "pub struct S<T>(pub T, pub T);\n";
        const PLAIN: &str = "pub struct S(pub i32);\n";
        const USE: &str = "use crate::a::S;\n\npub fn b(s: S<i32>) {}\n";
        const OTHER: &str = "pub fn b(s: i32) {}\n";
        let used = ["", "", USE, USE];
        let changed = [ONE, TWO, ONE, TWO];
        assert_eq!(cost(&[changed, used]), (1, true));
        const PATH: &str = "use crate::a;\n\npub fn b(s: a::S<i32>) {}\n";
        let path = ["", "", PATH, PATH];
        assert_eq!(cost(&[changed, path]), (1, true));
        const MACRO: &str =
            "use crate::a::S;\n\npub fn b() {\n    println!(\"{}\", size_of::<S<i32>>());\n}\n";
        let printed = ["", "", MACRO, MACRO];
        assert_eq!(cost(&[changed, printed]), (1, true));
        const LET: &str =
            "use crate::a::S;\n\npub fn b() {\n    vec![{ let s: S<i32> = f(); s }];\n}\n";
        let annotated = ["", "", LET, LET];
        assert_eq!(cost(&[changed, annotated]), (1, true));
        for (name, files) in [
            ("a body edit", [[ONE, FIELD, ONE, FIELD], used]),
            ("a body edit, path", [[ONE, FIELD, ONE, FIELD], path]),
            ("a body edit, macro", [[ONE, FIELD, ONE, FIELD], printed]),
            ("a body edit, let", [[ONE, FIELD, ONE, FIELD], annotated]),
            ("a renamed parameter", [[ONE, RENAMED, ONE, RENAMED], used]),
            ("a new generic type", [["", ONE, "", ONE], used]),
            ("not generic before", [[PLAIN, ONE, PLAIN, ONE], used]),
            ("a deleted type", [[ONE, "", ONE, ""], used]),
            ("nothing changed", [[ONE; 4], used]),
            ("no use of the name", [changed, ["", "", OTHER, OTHER]]),
            ("a use on the same side", [changed, ["", USE, "", USE]]),
            ("an old use", [changed, [USE; 4]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn a_first_lifetime_is_put_into_words() {
        for (old, new, want) in [
            (
                params(0, 0, 0, 0),
                params(1, 0, 0, 0),
                "gave `S` a lifetime parameter",
            ),
            (
                params(0, 1, 2, 1),
                params(1, 1, 2, 1),
                "gave `S` a lifetime parameter",
            ),
            (
                params(0, 0, 0, 0),
                params(2, 0, 0, 0),
                "changed `S` from 0 generic parameters to 2",
            ),
            (
                params(0, 0, 0, 0),
                params(1, 1, 1, 0),
                "changed `S` from 0 generic parameters to 2",
            ),
        ] {
            assert_eq!(change("S", old, new), want);
        }
    }

    #[test]
    fn trees_are_read_after_a_plain_type_got_a_lifetime() {
        const PLAIN: &str = "pub struct S(pub &'static str);\n";
        const LIFETIME: &str = "pub struct S<'a>(pub &'a str);\n";
        const FIELD: &str = "pub struct Q(pub crate::a::S);\n";
        const OTHER: &str = "pub struct Q(pub i32);\n";
        let changed = [PLAIN, LIFETIME, PLAIN, LIFETIME];
        assert_eq!(cost(&[changed, ["", "", FIELD, FIELD]]), (1, true));
        for (name, files) in [
            ("no use of the name", [changed, ["", "", OTHER, OTHER]]),
            ("an old use", [changed, [FIELD; 4]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn trees_are_read_only_after_a_trait_changed_its_parameters() {
        const PLAIN: &str = "pub trait T {}\n";
        const ONE: &str = "pub trait T<A> {}\n";
        const TWO: &str = "pub trait T<A, B> {}\n";
        const RENAMED: &str = "pub trait T<X> {}\n";
        const BODY: &str = "pub trait T<A> {\n    fn f(&self) {}\n}\n";
        const LIFETIME: &str = "pub trait T<'a> {}\n";
        const USE: &str = "pub struct S;\nimpl crate::a::T<u32> for S {}\n";
        const FIELD: &str = "pub struct S(Box<dyn crate::a::T>);\n";
        const OTHER: &str = "pub struct S;\n";
        let used = ["", "", USE, USE];
        let changed = [ONE, TWO, ONE, TWO];
        assert_eq!(cost(&[changed, used]), (1, true));
        let field = ["", "", FIELD, FIELD];
        for (name, files) in [
            ("a body edit", [[ONE, BODY, ONE, BODY], used]),
            ("a renamed parameter", [[ONE, RENAMED, ONE, RENAMED], used]),
            (
                "a first lifetime",
                [[PLAIN, LIFETIME, PLAIN, LIFETIME], field],
            ),
            ("a first type", [[PLAIN, ONE, PLAIN, ONE], field]),
            ("no use of the name", [changed, ["", "", OTHER, OTHER]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
