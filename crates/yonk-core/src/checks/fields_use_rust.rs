//! `k.n` in Rust after the other side renamed or removed the field `n` of the
//! struct ([`FindingKind::BrokenReference`]). Git merges this cleanly, but the
//! result does not compile (`E0609`, no field on type).
//!
//! Also `k.n + 1` after the other side changed the field's type from a built-in
//! number type to an `Option` of it (`E0369`, or `E0277` for `1 + k.n`).
//!
//! # What counts
//!
//! A struct is followed when every version of the merge defines its name once,
//! in the same place and with named fields. A field counts as lost when base
//! and one side have it, and the other side and the merged text don't. A file
//! is reported when its merged text reads or writes the field, and the side
//! that kept the field does so there more often than base. The side that lost
//! the field must have no such use in any file: otherwise it was broken before
//! the merge, or misread here.
//!
//! In `k.n`, `k` is `self` in a method of an `impl`, or a parameter or `let`
//! with a written type `K`, `&K` or `&mut K`. `K` is found through the file's
//! own modules, a full path, or one plain `use`, also with `as`.
//!
//! `k` may also be a call `mk()` or `a::mk(x)` of a free function, found in the
//! same ways. The merge's files must define its name once, outside any
//! function, with a return type written as exactly `K`. Each version is looked
//! up on its own, as `mk` may return another type there.
//!
//! A field counts as wrapped when base and one side write its type as a number
//! type `t`, and the other side and the merged text as `Option<t>`. Then only
//! `+`, `-`, `*`, `/` and `%` between `k.n` itself and a number literal count
//! as uses: a comparison, a match, a method call or an assignment may be valid.
//! No crate can implement these operators for the standard `Option` and a
//! number.
//!
//! # What is left out
//!
//! The finding can reject a clean merge, so anything unclear is left out:
//!
//! - a call `k.n()`;
//! - a struct that a text with the word `Deref` mentions, in the merge or in
//!   an unchanged file of the crate (`k.n` may be the target's field);
//! - a struct that a macro there may implement `Deref` for: a macro call that
//!   can stand for items names it, a `macro_rules!` body does, or the file has
//!   such a call and gives the struct another name;
//! - a struct, or a module around it, under `#[cfg]` or an attribute not known
//!   to leave it alone, and a struct with a field under `#[cfg]`;
//! - a use under `#[cfg]`, other than `#[cfg(test)]`;
//! - a local whose name the function binds twice, or that a macro call there
//!   mentions, as the macro may bind it again;
//! - a type name that a type parameter, a glob import, an import inside the
//!   function or a macro call as a statement may bind;
//! - an `async` function, and one that is, or is in a module that is, under
//!   `#[cfg]` or an attribute not known to leave it alone;
//! - a call `mk()` where a local, an item inside a function, an import there or
//!   a macro may bind `mk`;
//! - a wrapped field when `Option` or `t` may not be the standard one: the
//!   struct's file declares or imports the name (even from `std`), a macro
//!   there names `Option`, or the struct's module has a glob import;
//! - any `#[path]` or `include!` in the crate's known files, and unchanged
//!   files that can't be listed or read.
//!
//! A use that check 1 (`broken_references`) reported is not repeated.
//!
//! # Known misses
//!
//! A macro's arguments (`println!("{}", k.n)`); a longer chain (`a.b.n`) and
//! any other value (`(*k).n`, `(mk()).n`, `mk()?.n`); a local without a written
//! type; a call of a method or an associated function (`x.k().n`,
//! `K::new().n`), with written type arguments (`mk::<T>().n`), or of a function
//! that returns `&K` or an alias, is imported with `as`, is defined in an
//! unchanged file, or whose name the merge's files define twice; a parameter
//! of type `Self`, and `self` with a written type; generic structs, `Box<K>`
//! and `&&K`; a type reached through a glob import (`use super::*`
//! included), an alias or a re-export; a name that two crates of the merge
//! define; tuple fields, unions, and a struct that lost its braces; patterns
//! and literals (`K { n }`), which other checks look at.
//!
//! For a wrapped field: `+=`, comparisons and bit operators; an operand that is
//! no plain literal (`k.n + x`, `k.n + -1`); `(k.n) + 1` and `-k.n`; the type
//! written `std::option::Option<t>`; and an `Option` of any other type.
//!
//! # Cost
//!
//! A comparison of the entities of the files a side changed. Only when a field
//! seems gone or wrapped on one side, and the other side changed a file with its name:
//! one walk of each version of the files with the struct's name for the
//! definitions, then of the merged files with the field's name for the uses,
//! and then, only if there is one, of the other versions. A version with a use
//! on a call has a second walk, of the files with the function's name.
//! Unchanged files are listed and read only when a finding is ready, and then
//! those that name the struct and have a macro are parsed.

use super::imports::any_binder;
use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target as Strict, Versions,
};
use super::{
    mentions, strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles,
    BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::parse::parse_with_tree;
use crate::Language;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// Attributes that neither remove a type nor change its fields.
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

/// More attributes that leave a function's signature alone.
const HARMLESS_ON_FN: &[&str] = &["cold", "inline", "no_mangle", "track_caller"];

/// Macros of the standard library that define no item where they are called.
const NO_ITEMS: &[&str] = &[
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
    "matches",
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

/// The built-in number types.
const NUMBERS: &[&str] = &[
    "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "u128", "u16", "u32", "u64", "u8",
    "usize",
];

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let mut fields = BTreeSet::new();
    for f in rust() {
        for side in SIDES {
            let other = side.other().version();
            fields.extend(candidates(f, side).into_iter().filter(|n| {
                rust().any(|f| f.src[other] != f.src[BASE] && mentions(f.src[other], n))
            }));
        }
    }
    if fields.is_empty() {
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
    let Some(mut found) = findings(&files, opaque, &fields) else {
        return;
    };
    found.retain(|(_, new)| {
        !out.iter().any(|o| {
            o.kind == new.kind && o.path == new.path && o.symbol == new.symbol && o.side == new.side
        })
    });
    if let Some(repo) = repo {
        let mut unchanged = Unchanged {
            repo,
            texts: BTreeMap::new(),
        };
        found.retain(|((path, name), _)| path.map_or(true, |p| unchanged.leave_alone(p, name)));
    }
    out.extend(found.into_iter().map(|(_, finding)| finding));
}

/// A struct: the path of its file, and its name.
type Owner<'a> = (Option<&'a str>, &'a str);

fn findings<'a>(
    files: &[RustFile<'_, 'a>],
    opaque: &[&str],
    fields: &BTreeSet<&str>,
) -> Option<Vec<(Owner<'a>, Finding)>> {
    let mut out = Vec::new();
    let mut names = owners(files, fields)?;
    names.retain(|name| {
        let mut merged = files
            .iter()
            .map(|f| f.src[MERGED])
            .chain(opaque.iter().copied());
        !merged.any(|text| may_deref(text, name))
            && !["struct", "enum", "union", "type", "trait"]
                .iter()
                .any(|keyword| may_define(opaque, keyword, name))
    });
    if names.is_empty() {
        return Some(out);
    }
    let targets = targets(files, &names, fields)?;
    if targets.is_empty() {
        return Some(out);
    }
    let merged = uses(files, opaque, &targets, MERGED)?;
    if merged.is_empty() {
        return Some(out);
    }
    let base = uses(files, opaque, &targets, BASE)?;
    let ours = uses(files, opaque, &targets, OURS)?;
    let theirs = uses(files, opaque, &targets, THEIRS)?;

    for (&owner, target) in &targets {
        for (&field, &Change { by, how }) in &target.lost {
            let (side, other) = match by {
                MergeSide::Ours => (&ours, &theirs),
                MergeSide::Theirs => (&theirs, &ours),
            };
            let is_of = |u: &&Use| u.owner == owner && u.field == field;
            if side.iter().any(|u| is_of(&u)) {
                continue; // Broken before the merge.
            }
            for (file, f) in files.iter().enumerate() {
                let here = |u: &&Use| u.file == file && is_of(u);
                let Some(added) = merged.iter().find(here) else {
                    continue;
                };
                if other.iter().filter(here).count() <= base.iter().filter(here).count() {
                    continue;
                }
                let home = files.get(target.home.file).and_then(|f| f.path);
                let (by_name, other_name) = (by.name(), by.other().name());
                let Use { value, line, .. } = added;
                let message = match how {
                    How::Gone => format!(
                        "{by_name} renamed or removed the field `{field}` of `{owner}`, but \
                         {other_name} added a use of it, `{value}.{field}`"
                    ),
                    How::Wrapped(t) => format!(
                        "{by_name} changed the field `{field}` of `{owner}` from `{t}` to \
                         `Option<{t}>`, but {other_name} added arithmetic with a number on it, \
                         `{value}.{field}` (line {line})"
                    ),
                };
                let finding = Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: field.to_string(),
                    side: Some(by),
                    message,
                };
                out.push(((home, owner), finding));
            }
        }
    }
    Some(out)
}

/// Whether a module may not be where its file's path says, or hold more than
/// its file shows.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path")
        || (src.contains("cfg_attr") && src.contains("path ="))
        || src.contains("include!")
}

/// Whether `text` may implement `Deref` for `name`.
fn may_deref(text: &str, name: &str) -> bool {
    // The last is a derive macro for it.
    ["Deref", "deref", "Shrinkwrap"]
        .iter()
        .any(|word| text.contains(word))
        && mentions(text, name)
}

/// The Rust files the merge did not change, by directory, read when needed.
struct Unchanged<'r> {
    repo: &'r dyn RepoFiles,
    texts: BTreeMap<String, Option<Vec<String>>>,
}

impl Unchanged<'_> {
    /// Whether no unchanged file beside the one at `path` makes the struct
    /// `name` there unclear. `false` if they are not all known.
    fn leave_alone(&mut self, path: &str, name: &str) -> bool {
        let repo = self.repo;
        let texts = self
            .texts
            .entry(source_dir(path))
            .or_insert_with_key(|dir| {
                let mut paths = repo.files_under(dir)?;
                paths.retain(|p| p.ends_with(".rs"));
                if paths.is_empty() {
                    return Some(Vec::new());
                }
                let texts = repo.read(&paths);
                if texts.len() != paths.len() {
                    return None;
                }
                texts.into_iter().collect()
            });
        texts.as_ref().is_some_and(|all| {
            !all.iter()
                .any(|t| moves_modules(t) || may_deref(t, name) || macro_may_name(t, name))
        })
    }
}

/// Whether a macro in the unchanged file `text` may add an `impl` for `name`,
/// also if the file can't be parsed.
fn macro_may_name(text: &str, name: &str) -> bool {
    if !text.contains('!') || !mentions(text, name) {
        return false;
    }
    let rust = Language::from_name("rust");
    let Some(parsed) = rust.and_then(|rust| parse_with_tree(rust, text).ok()) else {
        return true;
    };
    let mut macros = Macros::default();
    walk(&parsed.tree, |node| macros.add(node, text));
    macros.may_name(name)
}

/// The path up to its last `src`, or else the file's directory.
fn source_dir(path: &str) -> String {
    let mut dirs: Vec<&str> = path.split('/').collect();
    dirs.pop();
    if let Some(i) = dirs.iter().rposition(|d| *d == "src") {
        dirs.truncate(i + 1);
    }
    dirs.join("/")
}

// ---------------------------------------------------------------- Text

/// The fields that `side` may have taken from a struct of `f`, or wrapped in an
/// `Option`, by the texts alone. A guess that saves the walks: the trees decide.
fn candidates<'f>(f: &'f FileAnalysis, side: MergeSide) -> Vec<&'f str> {
    let v = side.version();
    let mut out = Vec::new();
    if f.src[v] == f.src[BASE] || !f.src[BASE].contains("struct") {
        return out;
    }
    if f.src[v].contains("Option") {
        out.extend(wrapped(f.src[BASE], f.src[v]));
    }
    let mut texts: HashMap<(EntityKind, &str), &str> = HashMap::new();
    // A struct whose fields got a line each has another kind of entity.
    let mut by_name: HashMap<&str, &str> = HashMap::new();
    for e in f.entities[v].iter() {
        let text = f.src[v].get(e.span.clone()).unwrap_or_default();
        texts.insert(e.key(), text);
        by_name.insert(&e.name, text);
    }
    for e in f.entities[BASE].iter() {
        // A field on a line of its own is an entity.
        if let Some((_, field)) = strip_dup_suffix(&e.name).rsplit_once(".field ") {
            if !texts.contains_key(&e.key()) {
                out.push(field.strip_prefix("r#").unwrap_or(field));
            }
            continue;
        }
        let old = f.src[BASE].get(e.span.clone()).unwrap_or_default();
        if !old.contains("struct") {
            continue;
        }
        let new = texts.get(&e.key()).or_else(|| by_name.get(&*e.name));
        let Some(new) = new.filter(|new| **new != old) else {
            continue;
        };
        let left = labels(new);
        out.extend(labels(old).into_iter().filter(|field| {
            !left.contains(field) && !by_name.contains_key(&*format!("{}.field {field}", e.name))
        }));
    }
    out
}

/// The labels that `old` has before a number type, and `new` before `Option`
/// more often than `old`.
fn wrapped<'s>(old: &'s str, new: &str) -> Vec<&'s str> {
    let is_option = |after: &str| after.starts_with("Option");
    let mut more: HashMap<&str, isize> = HashMap::new();
    for (label, _) in typed_labels(new).filter(|(_, after)| is_option(after)) {
        *more.entry(label).or_default() += 1;
    }
    let mut numbers = Vec::new();
    for (label, after) in typed_labels(old) {
        if is_option(after) {
            *more.entry(label).or_default() -= 1;
        } else if NUMBERS.iter().any(|t| after.starts_with(t)) {
            numbers.push(label);
        }
    }
    numbers.retain(|label| more.get(label).is_some_and(|n| *n > 0));
    numbers
}

/// The words before a single `:`.
fn labels(text: &str) -> HashSet<&str> {
    typed_labels(text).map(|(word, _)| word).collect()
}

/// The words before a single `:`, each with the text after it.
fn typed_labels(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(':')
        .filter_map(move |(i, _)| {
            let (before, after) = (text.get(..i)?, text.get(i + 1..)?);
            if before.ends_with(':') || after.starts_with(':') {
                return None;
            }
            let before = before.trim_end();
            let word = before.get(before.trim_end_matches(is_word).len()..)?;
            Some((word, after.trim_start()))
        })
        .filter(|(word, _)| !word.is_empty())
}

// ---------------------------------------------------------------- Structs

/// The fields of a struct, and their types.
type Fields<'a> = BTreeMap<&'a str, Written<'a>>;

/// The type of a field as it is written.
#[derive(Clone, Copy, PartialEq)]
enum Written<'a> {
    /// One of [`NUMBERS`].
    Number(&'a str),
    /// `Option` of one of [`NUMBERS`].
    Option(&'a str),
    Other,
}

/// What one side did to a field.
#[derive(Clone, Copy)]
struct Change<'a> {
    by: MergeSide,
    how: How<'a>,
}

#[derive(Clone, Copy)]
enum How<'a> {
    /// Renamed or removed.
    Gone,
    /// Changed from this number type to an `Option` of it.
    Wrapped(&'a str),
}

/// A struct that every version defines once, in the same place.
struct Target<'a> {
    home: Home<'a>,
    /// The fields that one side alone renamed, removed or wrapped.
    lost: BTreeMap<&'a str, Change<'a>>,
}

impl<'a> Versions<'a> for Target<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.home
    }
}

/// The structs of the base with one of `fields`; `None` when a file can't be
/// parsed again.
fn owners<'a>(files: &[RustFile<'_, 'a>], fields: &BTreeSet<&str>) -> Option<BTreeSet<&'a str>> {
    let mut out = BTreeSet::new();
    for f in files {
        let src = f.src[BASE];
        let changed = SIDES.iter().any(|s| f.src[s.version()] != src);
        if !changed || !src.contains("struct") || !fields.iter().any(|n| mentions(src, n)) {
            continue;
        }
        walk(&*f.trees[BASE].get()?, |node| {
            if node.kind() != "struct_item" {
                return;
            }
            let own = node
                .child_by_field_name("body")
                .and_then(|b| self::fields(b, src));
            if own.is_some_and(|own| own.keys().any(|n| fields.contains(n))) {
                out.extend(name(node, "name", src));
            }
        });
    }
    Some(out)
}

/// One definition: its file, the inline modules around it, and its fields.
type Definition<'a> = (usize, Vec<&'a str>, Fields<'a>);

/// The structs out of `names` that every version defines once, in the same
/// place, and that lost one of `fields` on one side, or had it wrapped; `None`
/// when a file can't be parsed again.
fn targets<'a>(
    files: &[RustFile<'_, 'a>],
    names: &BTreeSet<&'a str>,
    fields: &BTreeSet<&str>,
) -> Option<BTreeMap<&'a str, Target<'a>>> {
    // By version; `None` for a definition we can't use.
    type Definitions<'a> = [Vec<Option<Definition<'a>>>; 4];
    let mut found: BTreeMap<&'a str, Definitions<'a>> = BTreeMap::new();
    let mut unclear: BTreeSet<&str> = BTreeSet::new();
    for (file, f) in files.iter().enumerate() {
        let mut macros = Macros::default();
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !names.iter().any(|n| mentions(src, n)) {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if v == MERGED {
                    macros.add(node, src);
                }
                if matches!(
                    node.kind(),
                    "struct_item" | "enum_item" | "union_item" | "type_item" | "trait_item"
                ) {
                    if let Some(name) = name(node, "name", src).filter(|n| names.contains(n)) {
                        found.entry(name).or_default()[v].push(definition(node, src, file));
                    }
                }
            });
        }
        unclear.extend(names.iter().filter(|n| macros.may_name(n)));
    }
    let mut out = BTreeMap::new();
    for (name, definitions) in found {
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = definitions.map(only) else {
            continue;
        };
        let same = |d: &Definition| d.0 == base.0 && d.1 == base.1;
        if unclear.contains(name) || ![&ours, &theirs, &merged].into_iter().all(same) {
            continue;
        }
        let mut lost = BTreeMap::new();
        for (&field, &old) in base.2.iter().filter(|(n, _)| fields.contains(*n)) {
            let gone = |d: &Definition| !d.2.contains_key(field);
            let by = match (gone(&ours), gone(&theirs), gone(&merged)) {
                (true, false, true) => Some(MergeSide::Ours),
                (false, true, true) => Some(MergeSide::Theirs),
                _ => None,
            };
            if let Some(by) = by {
                let how = How::Gone;
                lost.insert(field, Change { by, how });
                continue;
            }
            let Written::Number(t) = old else {
                continue;
            };
            let is = |d: &Definition, ty: Written| d.2.get(field) == Some(&ty);
            let (kept, wrapped) = (Written::Number(t), Written::Option(t));
            let by = match (is(&ours, wrapped), is(&theirs, wrapped)) {
                (true, false) if is(&theirs, kept) => MergeSide::Ours,
                (false, true) if is(&ours, kept) => MergeSide::Theirs,
                _ => continue,
            };
            let Some(f) = files.get(base.0).filter(|_| is(&merged, wrapped)) else {
                continue;
            };
            if standard_types(f, by.version(), &base.1, t)?
                && standard_types(f, MERGED, &base.1, t)?
            {
                let how = How::Wrapped(t);
                lost.insert(field, Change { by, how });
            }
        }
        if !lost.is_empty() {
            let (file, scope, _) = base;
            let home = Home { file, scope };
            out.insert(name, Target { home, lost });
        }
    }
    Some(out)
}

/// Whether `Option` and the number type `number` mean the standard ones in the
/// inline module `module` of version `v` of `f`; `None` when the file can't be
/// parsed again.
fn standard_types(f: &RustFile, v: usize, module: &[&str], number: &str) -> Option<bool> {
    let src = f.src[v];
    let is_either = |n: Option<&str>| n.is_some_and(|n| n == "Option" || n == number);
    // An unreadable node may name anything.
    let has = |n: Node, name: &str| text(n, src).map_or(true, |t| mentions(t, name));
    let mut standard = true;
    walk(&*f.trees[v].get()?, |node| {
        let hides = match node.kind() {
            "struct_item" | "enum_item" | "union_item" | "type_item" | "trait_item"
            | "mod_item" | "type_parameter" => is_either(name(node, "name", src)),
            "extern_crate_declaration" => has(node, "Option") || has(node, number),
            "use_declaration" => {
                let glob = text(node, src).map_or(true, |t| t.contains('*'));
                has(node, "Option")
                    || has(node, number)
                    || (glob && matches!(scope(node, src), Some((at, false)) if at == module))
            }
            "macro_definition" => has(node, "Option"),
            "macro_invocation" => has(node, "Option") && is_item(node, src),
            _ => false,
        };
        standard &= !hides;
    });
    Some(standard)
}

/// What a file's macros may implement a trait for.
#[derive(Default)]
struct Macros<'s> {
    /// The calls that may expand to items.
    calls: Vec<&'s str>,
    /// The `macro_rules!` definitions: a body may name a type itself.
    rules: Vec<&'s str>,
    /// The declarations that may give a type another name.
    aliases: Vec<&'s str>,
}

impl<'s> Macros<'s> {
    fn add(&mut self, node: Node, src: &'s str) {
        let to = match node.kind() {
            "macro_invocation" if is_item(node, src) => &mut self.calls,
            "macro_definition" => &mut self.rules,
            "use_declaration" | "type_item" => &mut self.aliases,
            _ => return,
        };
        to.extend(text(node, src));
    }

    /// Whether a macro may add an `impl` for the type `name`.
    fn may_name(&self, name: &str) -> bool {
        let renames = |t: &&str| mentions(t, name) && (mentions(t, "as") || t.contains('='));
        self.calls
            .iter()
            .chain(&self.rules)
            .any(|t| mentions(t, name))
            || (!self.calls.is_empty() && self.aliases.iter().any(renames))
    }
}

/// Whether the macro call `node` may stand for items: it is among those of a
/// module, or a statement, as an `impl` in a function counts everywhere.
fn is_item(node: Node, src: &str) -> bool {
    let around = match node.parent() {
        Some(p) if p.kind() == "expression_statement" => p.parent(),
        p => p,
    };
    around.is_some_and(|p| match p.kind() {
        "source_file" => true,
        "declaration_list" => p.parent().is_some_and(|p| p.kind() == "mod_item"),
        "block" => defines_items(node, src),
        _ => false,
    })
}

/// The one usable definition of a version.
fn only(mut definitions: Vec<Option<Definition>>) -> Option<Definition> {
    match definitions.len() {
        1 => definitions.pop()?,
        _ => None,
    }
}

/// Read the struct `item`; `None` when it is something else, is inside a
/// function, has no named fields, or may be compiled out or rewritten.
fn definition<'a>(item: Node, src: &'a str, file: usize) -> Option<Definition<'a>> {
    if item.kind() != "struct_item" {
        return None;
    }
    let (scope, false) = scope(item, src)? else {
        return None; // Inside a function.
    };
    if !always_there(item, src, &[]) {
        return None;
    }
    Some((file, scope, fields(item.child_by_field_name("body")?, src)?))
}

/// The named fields in `body`; `None` for a tuple, or if one may be compiled
/// out.
fn fields<'a>(body: Node, src: &'a str) -> Option<Fields<'a>> {
    if body.kind() != "field_declaration_list" {
        return None;
    }
    let mut out = Fields::new();
    for child in children(body) {
        match child.kind() {
            "attribute_item" if is_cfg(child, src) => return None,
            "field_declaration" => {
                let ty = child.child_by_field_name("type");
                let ty = ty.map_or(Written::Other, |ty| written(ty, src));
                out.insert(name(child, "name", src)?, ty);
            }
            _ => {}
        }
    }
    Some(out)
}

fn written<'a>(ty: Node, src: &'a str) -> Written<'a> {
    if let Some(t) = number(ty, src) {
        return Written::Number(t);
    }
    if ty.kind() != "generic_type" || field_text(ty, "type", src) != Some("Option") {
        return Written::Other;
    }
    let args = ty.child_by_field_name("type_arguments").map(children);
    let mut args = args.into_iter().flatten().filter(|a| a.is_named());
    match (args.next().and_then(|a| number(a, src)), args.next()) {
        (Some(t), None) => Written::Option(t),
        _ => Written::Other,
    }
}

/// The type `ty` if it is one of [`NUMBERS`].
fn number<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    if ty.kind() != "primitive_type" {
        return None;
    }
    text(ty, src).filter(|t| NUMBERS.contains(t))
}

/// The path of an attribute (`serde`, `cxx::bridge`).
fn attribute<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    text(n.named_child(0)?.named_child(0)?, src)
}

/// Whether an attribute may remove what it is on; so may an unreadable one.
fn is_cfg(n: Node, src: &str) -> bool {
    !matches!(attribute(n, src), Some(a) if a != "cfg" && a != "cfg_attr")
}

/// Whether `item` and the modules around it have only [`HARMLESS`]
/// attributes, or on `item` itself ones of `also`: no `#[cfg]`, and no macro
/// that may rewrite it.
fn always_there(item: Node, src: &str, also: &[&str]) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item"
                && !attribute(a, src).is_some_and(|path| {
                    HARMLESS.contains(&path) || (n == item && also.contains(&path))
                })
            {
                return false;
            }
            above = a.prev_sibling();
        }
        // `#![cfg(..)]` in a file or an inline module.
        if matches!(n.kind(), "source_file" | "declaration_list")
            && children(n)
                .into_iter()
                .any(|c| c.kind() == "inner_attribute_item" && is_cfg(c, src))
        {
            return false;
        }
        next = n.parent();
    }
    true
}

// ---------------------------------------------------------------- Uses

/// A use `value.field` of a lost field; for a wrapped one, in arithmetic.
struct Use<'a> {
    file: usize,
    /// The struct's name.
    owner: &'a str,
    field: &'a str,
    /// `self`, the local or the call, without its arguments.
    value: Cow<'a, str>,
    /// From 1.
    line: usize,
}

/// A field of a call, `mk().n`, before it is known what `mk` returns.
struct Pending<'a> {
    file: usize,
    /// The path of the function.
    callee: Vec<&'a str>,
    /// The inline modules around the call.
    scope: Vec<&'a str>,
    /// Whether it is inside an item of the innermost one.
    nested: bool,
    field: &'a str,
    is_arithmetic: bool,
    value: Cow<'a, str>,
    line: usize,
}

/// What one version of a file binds.
struct Bindings<'a> {
    names: Names<'a>,
    /// `Names` leaves enums out, but one may hide an import's `as` name.
    enums: HashSet<&'a str>,
    /// The `use` declarations inside functions.
    local_uses: Vec<&'a str>,
    /// The functions, constants and statics that are no item of a module, nor
    /// a member of an `impl` or a trait.
    nested_values: HashSet<&'a str>,
}

impl<'a> Bindings<'a> {
    fn new() -> Self {
        Bindings {
            names: Names::new(Strict::Enum),
            enums: HashSet::new(),
            local_uses: Vec::new(),
            nested_values: HashSet::new(),
        }
    }

    fn add(&mut self, node: Node, src: &'a str, targets: &BTreeMap<&'a str, Target<'a>>) {
        let in_module = || matches!(scope(node, src), Some((_, false)));
        match node.kind() {
            // Every struct with a target's name is the target ([`targets`]).
            "struct_item" if name(node, "name", src).is_some_and(|n| targets.contains_key(n)) => {
                return;
            }
            "enum_item" => self.enums.extend(name(node, "name", src)),
            "function_item" | "function_signature_item" | "const_item" | "static_item"
                if !is_member(node) && !in_module() =>
            {
                self.nested_values.extend(name(node, "name", src));
            }
            "use_declaration" if !in_module() => self.local_uses.extend(text(node, src)),
            // `Names` would follow `use super::*`.
            "use_declaration"
                if text(node, src).is_some_and(|u| u.contains('*') && mentions(u, "super")) =>
            {
                return;
            }
            _ => {}
        }
        self.names.add(node, src);
    }

    /// The place of `from`, in version `v` of `file`, to look up `path`;
    /// `None` when something there may hide what the module binds.
    fn at(
        &self,
        path: &[&'a str],
        from: Node,
        src: &'a str,
        v: usize,
        file: usize,
    ) -> Option<At<'_, 'a>> {
        let (scope, nested) = scope(from, src)?;
        let rooted = matches!(path.first(), Some(&("crate" | "self" | "super")));
        let mut local_uses = self.local_uses.iter();
        // Something in a function may take the path's first name, which
        // `Names` does not tell for a module.
        let hidden = match path {
            [one] => self.enums.contains(one) || (nested && local_uses.any(|u| u.contains('*'))),
            [first, ..] => {
                nested && !rooted && local_uses.any(|u| u.contains('*') || mentions(u, first))
            }
            [] => true,
        };
        if hidden || (nested && !rooted && macro_may_define(from, src)) {
            return None;
        }
        Some(At {
            v,
            file,
            names: &self.names,
            scope,
            nested,
        })
    }
}

/// The path of the type `ty`, if it is written as nothing but one.
fn type_path<'a>(ty: Node, src: &'a str) -> Option<Vec<&'a str>> {
    matches!(ty.kind(), "type_identifier" | "scoped_type_identifier")
        .then(|| text(ty, src).map(segments))
        .flatten()
}

/// The uses of the lost fields of `targets` in version `v`, in source order by
/// file; `None` when a file can't be parsed again.
fn uses<'a>(
    files: &[RustFile<'_, 'a>],
    opaque: &[&str],
    targets: &BTreeMap<&'a str, Target<'a>>,
    v: usize,
) -> Option<Vec<Use<'a>>> {
    let resolver = Resolver::new(files, targets);
    let lost: BTreeSet<&str> = targets
        .values()
        .flat_map(|t| t.lost.keys().copied())
        .collect();
    let change = |owner, field| targets.get(owner)?.lost.get(field);
    let mut out = Vec::new();
    let mut calls: Vec<Pending> = Vec::new();
    // Of the files with one of `calls`.
    let mut bound: BTreeMap<usize, Bindings> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !lost.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut bindings = Bindings::new();
        let mut found = Vec::new();
        let tree = f.trees[v].get()?;
        walk(&tree, |node| {
            if node.kind() == "field_expression" {
                if let Some(field) = name(node, "field", src).filter(|n| lost.contains(n)) {
                    found.push((node, field));
                }
            }
            bindings.add(node, src, targets);
        });
        let mut locals = Locals {
            src,
            found: HashMap::new(),
        };
        // The struct that the type `ty` is, or refers to. What its path leads
        // to depends on the place of `from`.
        let struct_of = |ty: Node, from: Node| {
            let ty = match ty.kind() {
                "reference_type" => ty.child_by_field_name("type")?,
                _ => ty,
            };
            let path = type_path(ty, src)?;
            resolver.resolve(&path, &bindings.at(&path, from, src, v, file)?)
        };
        let calls_before = calls.len();
        for (node, field) in found {
            if is_called(node) {
                continue;
            }
            let Some(value) = node.child_by_field_name("value") else {
                continue;
            };
            if value.kind() == "call_expression" {
                if !may_be_compiled_out(node, src) {
                    calls.extend(pending(node, value, field, &bindings, src, v, file));
                }
                continue;
            }
            let typed = match value.kind() {
                "self" => self_type(node),
                "identifier" => locals.type_of(value),
                _ => None,
            };
            let owner = typed.and_then(|(ty, from)| struct_of(ty, from));
            let Some((owner, change)) = owner.and_then(|o| Some((o, change(o, field)?))) else {
                continue;
            };
            if matches!(change.how, How::Wrapped(_)) && !is_arithmetic(node, src) {
                continue;
            }
            if may_be_compiled_out(node, src) {
                continue;
            }
            if let Some(value) = text(value, src) {
                out.push(Use {
                    file,
                    owner,
                    field,
                    value: value.into(),
                    line: node.start_position().row + 1,
                });
            }
        }
        if calls.len() > calls_before {
            bound.insert(file, bindings);
        }
    }
    if calls.is_empty() {
        return Some(out);
    }
    let wanted = calls.iter().filter_map(|c| c.callee.last().copied());
    let functions = functions(files, opaque, targets, &wanted.collect(), v)?;
    let resolver = Resolver::new(files, &functions);
    for call in calls {
        let Some(bindings) = bound.get(&call.file) else {
            continue;
        };
        let at = At {
            v,
            file: call.file,
            names: &bindings.names,
            scope: call.scope,
            nested: call.nested,
        };
        let function = resolver.resolve(&call.callee, &at);
        let Some(owner) = function.and_then(|f| functions.get(f)).map(|f| f.owner) else {
            continue;
        };
        let Some(change) = change(owner, call.field) else {
            continue;
        };
        if matches!(change.how, How::Wrapped(_)) && !call.is_arithmetic {
            continue;
        }
        out.push(Use {
            file: call.file,
            owner,
            field: call.field,
            value: call.value,
            line: call.line,
        });
    }
    out.sort_by_key(|u| (u.file, u.line));
    Some(out)
}

/// The use `node` of `field` on the call `value`; `None` when that is no plain
/// path, or something in a function may bind its name.
fn pending<'a>(
    node: Node,
    value: Node,
    field: &'a str,
    bindings: &Bindings<'a>,
    src: &'a str,
    v: usize,
    file: usize,
) -> Option<Pending<'a>> {
    let function = value.child_by_field_name("function")?;
    if !matches!(function.kind(), "identifier" | "scoped_identifier") {
        return None;
    }
    let written = text(function, src)?;
    let callee = segments(written);
    if let [one] = callee.as_slice() {
        let around = function_around(node)?;
        if bindings.nested_values.contains(one)
            || !matches!(binders(around, one, src), Some((0, _)))
        {
            return None;
        }
    }
    let At { scope, nested, .. } = bindings.at(&callee, node, src, v, file)?;
    let arguments = children(value.child_by_field_name("arguments")?);
    let dots = if arguments.iter().any(|a| a.is_named()) {
        ".."
    } else {
        ""
    };
    Some(Pending {
        file,
        callee,
        scope,
        nested,
        field,
        is_arithmetic: is_arithmetic(node, src),
        value: format!("{written}({dots})").into(),
        line: node.start_position().row + 1,
    })
}

/// A free function that one version defines once, and that returns a target.
struct Function<'a> {
    home: Home<'a>,
    /// The struct's name.
    owner: &'a str,
}

impl<'a> Versions<'a> for Function<'a> {
    /// The map with this function is of one version, the only one asked for.
    fn home(&self, _: usize) -> &Home<'a> {
        &self.home
    }
}

/// The functions out of `wanted` that version `v` defines once and that return
/// one of `targets`; `None` when a file can't be parsed again.
fn functions<'a>(
    files: &[RustFile<'_, 'a>],
    opaque: &[&str],
    targets: &BTreeMap<&'a str, Target<'a>>,
    wanted: &BTreeSet<&'a str>,
    v: usize,
) -> Option<BTreeMap<&'a str, Function<'a>>> {
    let resolver = Resolver::new(files, targets);
    // `None` for a definition we can't use.
    let mut found: BTreeMap<&'a str, Vec<Option<Function<'a>>>> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !src.contains("fn") || !wanted.iter().any(|n| mentions(src, n)) {
            continue;
        }
        let mut bindings = Bindings::new();
        let mut items = Vec::new();
        let tree = f.trees[v].get()?;
        walk(&tree, |node| {
            bindings.add(node, src, targets);
            if node.kind() == "function_item" && !is_member(node) {
                let name = name(node, "name", src).filter(|n| wanted.contains(n));
                items.extend(name.map(|name| (name, node)));
            }
        });
        let function = |item: Node| {
            let (scope, false) = scope(item, src)? else {
                return None; // Inside a function.
            };
            if is_async(item) || !always_there(item, src, HARMLESS_ON_FN) {
                return None;
            }
            let path = type_path(item.child_by_field_name("return_type")?, src)?;
            let owner = resolver.resolve(&path, &bindings.at(&path, item, src, v, file)?)?;
            let home = Home { file, scope };
            Some(Function { home, owner })
        };
        for (name, item) in items {
            found.entry(name).or_default().push(function(item));
        }
    }
    let usable = found.into_iter().filter_map(|(name, mut definitions)| {
        let one = definitions.pop()?.filter(|_| definitions.is_empty())?;
        (!may_define(opaque, "fn", name)).then_some((name, one))
    });
    Some(usable.collect())
}

fn is_async(item: Node) -> bool {
    children(item)
        .into_iter()
        .filter(|n| n.kind() == "function_modifiers")
        .any(|n| children(n).iter().any(|m| m.kind() == "async"))
}

/// Whether `item` is a member of an `impl` or a trait.
fn is_member(item: Node) -> bool {
    item.parent()
        .and_then(|list| list.parent())
        .is_some_and(|p| matches!(p.kind(), "impl_item" | "trait_item"))
}

/// Whether the field expression `node` is the method of a call.
fn is_called(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        matches!(p.kind(), "call_expression" | "generic_function")
            && p.child_by_field_name("function") == Some(node)
    })
}

/// Whether `node` is an operand of arithmetic whose other one is a number
/// literal.
fn is_arithmetic(node: Node, src: &str) -> bool {
    let Some(p) = node.parent().filter(|p| p.kind() == "binary_expression") else {
        return false;
    };
    let (Some(left), Some(right)) = (
        p.child_by_field_name("left"),
        p.child_by_field_name("right"),
    ) else {
        return false;
    };
    let other = if left == node { right } else { left };
    matches!(other.kind(), "integer_literal" | "float_literal")
        && matches!(
            field_text(p, "operator", src),
            Some("+" | "-" | "*" | "/" | "%")
        )
}

/// The type of the `impl` whose method, with a plain `self`, is the innermost
/// function around `node`, and that `impl`.
fn self_type(node: Node) -> Option<(Node, Node)> {
    let func = function_around(node)?;
    let params = func.child_by_field_name("parameters")?;
    if !children(params)
        .iter()
        .any(|p| p.kind() == "self_parameter")
    {
        return None;
    }
    let item = func.parent()?.parent()?;
    if item.kind() != "impl_item" {
        return None;
    }
    Some((item.child_by_field_name("type")?, item))
}

fn function_around(node: Node) -> Option<Node> {
    let mut func = node.parent()?;
    while func.kind() != "function_item" {
        func = func.parent()?;
    }
    Some(func)
}

/// Looks up the locals of a file's functions.
struct Locals<'t, 'a> {
    src: &'a str,
    /// By function and name: the parameter or `let` that alone binds the name.
    found: HashMap<(usize, &'a str), Option<Node<'t>>>,
}

impl<'t> Locals<'t, '_> {
    /// The written type of the local `value`, and the parameter or `let` it is
    /// from. `None` when that is unclear.
    fn type_of(&mut self, value: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
        let src = self.src;
        let local = text(value, src)?;
        let func = function_around(value)?;
        let binder = (*self
            .found
            .entry((func.id(), local))
            .or_insert_with(|| only_binder(func, local, src)))?;
        let around = binder.parent()?;
        let seen = match binder.kind() {
            "parameter" => func.child_by_field_name("parameters") == Some(around),
            _ => {
                binder.end_byte() <= value.start_byte()
                    && around.byte_range().contains(&value.start_byte())
            }
        };
        if !seen || may_be_compiled_out(binder, src) {
            return None;
        }
        Some((binder.child_by_field_name("type")?, binder))
    }
}

/// The parameter or `let` of `func` that binds `local` as a whole, if nothing
/// else in it binds that name or may do so.
fn only_binder<'t>(func: Node<'t>, local: &str, src: &str) -> Option<Node<'t>> {
    let (count, only) = binders(func, local, src)?;
    only.filter(|_| count == 1)
}

/// How often the patterns in `func` bind `local`, and the last parameter or
/// `let` found that binds it as a whole; `None` when something else in `func`
/// may bind it.
fn binders<'t>(func: Node<'t>, local: &str, src: &str) -> Option<(usize, Option<Node<'t>>)> {
    let plain = local.strip_prefix("r#").unwrap_or(local);
    let is_local =
        |n: Node| text(n, src).is_some_and(|t| t.strip_prefix("r#").unwrap_or(t) == plain);
    let mut only = None;
    let mut count = 0;
    let mut stack = vec![func];
    while let Some(n) = stack.pop() {
        let patterns = match n.kind() {
            "let_declaration" | "let_condition" | "parameter" | "for_expression" => {
                n.child_by_field_name("pattern").into_iter().collect()
            }
            "match_pattern" => vec![n],
            // Its typed parameters are `parameter` nodes of their own.
            "closure_parameters" => children(n)
                .into_iter()
                .filter(|p| p.is_named() && p.kind() != "parameter")
                .collect(),
            "const_item" | "static_item" => {
                if n.child_by_field_name("name").is_some_and(is_local) {
                    return None;
                }
                Vec::new()
            }
            "macro_invocation" => {
                let harmless = field_text(n, "macro", src).is_some_and(|m| NO_ITEMS.contains(&m));
                if !harmless && text(n, src).map_or(true, |t| mentions(t, plain)) {
                    return None;
                }
                Vec::new()
            }
            _ => Vec::new(),
        };
        for pattern in patterns {
            let unclear = any_binder(pattern, |b| {
                if b.kind() == "macro_invocation" {
                    return true; // It may bind any name.
                }
                count += usize::from(is_local(b));
                false
            });
            if unclear {
                return None;
            }
            if pattern.kind() == "identifier"
                && is_local(pattern)
                && matches!(n.kind(), "let_declaration" | "parameter")
            {
                only = Some(n);
            }
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    Some((count, only))
}

/// Whether `node` or something around it is under a `#[cfg]` other than
/// `#[cfg(test)]`.
fn may_be_compiled_out(node: Node, src: &str) -> bool {
    let removes = |a: Node| {
        is_cfg(a, src)
            && !text(a, src).is_some_and(|t| {
                let t: String = t.split_whitespace().collect();
                matches!(t.as_str(), "#[cfg(test)]" | "#![cfg(test)]")
            })
    };
    let mut next = Some(node);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item" && removes(a) {
                return true;
            }
            above = a.prev_sibling();
        }
        let own = match n.kind() {
            // `#![cfg(..)]`.
            "source_file" | "declaration_list" | "block" => "inner_attribute_item",
            // These hold the attributes above them.
            "match_arm" | "field_initializer" => "attribute_item",
            _ => "",
        };
        if !own.is_empty()
            && children(n)
                .into_iter()
                .any(|c| c.kind() == own && removes(c))
        {
            return true;
        }
        next = n.parent();
    }
    false
}

/// Whether a macro call in a block around `node` may define an item there,
/// which would hide what the module binds.
fn macro_may_define(node: Node, src: &str) -> bool {
    let mut parent = node.parent();
    while let Some(n) = parent {
        if n.kind() == "block" && children(n).into_iter().any(|c| defines_items(c, src)) {
            return true;
        }
        parent = n.parent();
    }
    false
}

/// Whether `statement` is a macro call that may expand to items.
fn defines_items(statement: Node, src: &str) -> bool {
    let call = match statement.kind() {
        "expression_statement" => statement.named_child(0),
        _ => Some(statement),
    };
    call.is_some_and(|c| {
        c.kind() == "macro_invocation"
            && !field_text(c, "macro", src).is_some_and(|m| NO_ITEMS.contains(&m))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn labels_are_the_words_before_a_colon() {
        for (text, want) in [
            ("struct K { pub n: i32, r#m : a::B }", &["m", "n"][..]),
            ("struct É { é: u8 }", &["é"]),
            ("a::b ::c :: d", &[]),
            (": :", &[]),
            ("", &[]),
        ] {
            let mut got: Vec<&str> = labels(text).into_iter().collect();
            got.sort_unstable();
            assert_eq!(got, want, "{text}");
        }
    }

    #[test]
    fn the_directory_of_a_crates_sources() {
        for (path, want) in [
            ("src/a.rs", "src"),
            ("crates/x/src/a/b.rs", "crates/x/src"),
            ("src/x/src/a.rs", "src/x/src"),
            ("tests/x.rs", "tests"),
            ("x.rs", ""),
        ] {
            assert_eq!(source_dir(path), want, "{path}");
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
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_struct_lost_a_field() {
        const ONE: &str = "pub struct K { pub m: i32 }\n";
        const TWO: &str = "pub struct K { pub n: i32, pub m: i32 }\n";
        const TYPE: &str = "pub struct K { pub n: u8, pub m: i32 }\n";
        const LINES: &str = "pub struct K {\n    pub n: i32,\n    pub m: i32,\n}\n";
        const LINE: &str = "pub struct K {\n    pub m: i32,\n}\n";
        const LINES_TYPE: &str = "pub struct K {\n    pub n: u8,\n    pub m: i32,\n}\n";
        const FN: &str = "pub fn f(n: i32) {}\n";
        const FN_NEW: &str = "pub fn f(m: i32) {}\n";
        const USE: &str = "use crate::a::K;\n\npub fn u(k: &K) -> i32 { k.n + 1 }\n";
        const OTHER: &str = "pub fn u(s: i32) {}\n";
        let used = ["", "", USE, USE];
        let changed = [TWO, ONE, TWO, ONE];
        for (name, a) in [
            ("one line", changed),
            ("a line each", [LINES, LINE, LINES, LINE]),
            ("to one line", [LINES, ONE, LINES, ONE]),
            ("to a line each", [TWO, LINE, TWO, LINE]),
        ] {
            assert_eq!(cost(&[a, used]), (1, true), "{name}");
        }
        for (name, files) in [
            ("a changed type", [[TWO, TYPE, TWO, TYPE], used]),
            (
                "a changed type, a line each",
                [[LINES, LINES_TYPE, LINES, LINES_TYPE], used],
            ),
            ("a new layout", [[TWO, LINES, TWO, LINES], used]),
            ("an added field", [[ONE, TWO, ONE, TWO], used]),
            ("a changed parameter", [[FN, FN_NEW, FN, FN_NEW], used]),
            ("nothing changed", [[TWO; 4], used]),
            ("no use of the name", [changed, ["", "", OTHER, OTHER]]),
            ("a use on the same side", [changed, ["", USE, "", USE]]),
            ("an old use", [changed, [USE; 4]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn trees_are_read_for_a_call_only_after_a_struct_lost_a_field() {
        const OLD: &str = "pub struct K { pub n: i32, pub m: i32 }\npub fn mk() -> K { todo!() }\n";
        const NEW: &str = "pub struct K { pub m: i32 }\npub fn mk() -> K { todo!() }\n";
        const USE: &str = "pub fn u() -> i32 { crate::a::mk().n }\n";
        let used = ["", "", USE, USE];
        for (name, a, want) in [
            ("a lost field", [OLD, NEW, OLD, NEW], (1, true)),
            ("an unchanged struct", [OLD; 4], (0, false)),
            ("an added field", [NEW, OLD, NEW, OLD], (0, false)),
        ] {
            assert_eq!(cost(&[a, used]), want, "{name}");
        }
    }

    #[test]
    fn wrapped_labels_went_from_a_number_to_an_option() {
        for (old, new, want) in [
            ("n: u32", "n: Option<u32>", &["n"][..]),
            ("r#n : u32", "r#n : Option<u32>", &["n"]),
            ("n: u32", "n: u8", &[]),
            ("n: u32", "m: Option<u32>", &[]),
            ("n: String", "n: Option<String>", &[]),
            ("n: u32, n: Option<u8>", "n: u32, n: Option<u8>", &[]),
            (
                "n: u32, n: Option<u8>",
                "n: Option<u32>, n: Option<u8>",
                &["n"],
            ),
        ] {
            assert_eq!(wrapped(old, new), want, "{old} -> {new}");
        }
    }

    #[test]
    fn trees_are_read_after_a_field_became_an_option() {
        const OLD: &str = "pub struct K { pub n: i32 }\n";
        const NEW: &str = "pub struct K { pub n: Option<i32> }\n";
        const LINES: &str = "pub struct K {\n    pub n: i32,\n}\n";
        const LINES_NEW: &str = "pub struct K {\n    pub n: Option<i32>,\n}\n";
        const USE: &str = "use crate::a::K;\n\npub fn u(k: &K) -> i32 { k.n + 1 }\n";
        const OTHER: &str = "pub fn u(s: i32) {}\n";
        for (name, a) in [
            ("one line", [OLD, NEW, OLD, NEW]),
            ("a line each", [LINES, LINES_NEW, LINES, LINES_NEW]),
        ] {
            assert_eq!(cost(&[a, ["", "", USE, USE]]), (1, true), "{name}");
            assert_eq!(cost(&[a, ["", "", OTHER, OTHER]]), (0, false), "{name}");
        }
    }
}
