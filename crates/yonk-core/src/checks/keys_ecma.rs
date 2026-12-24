//! A key one side removes from a TypeScript or JavaScript constant object while
//! the other side adds a use of it (bead yonk-99f0u): `K.b` or `K['b']`, in the
//! file that declares `K` or in one that imports it by name.
//!
//! `K` is a top-level `const` without a type annotation whose value is an
//! object literal, also `{..} as const`, `{..} satisfies T` or
//! `Object.freeze({..})`. The key must be in base and on the using side, and
//! neither on the removing side nor in the merge; the removing side must have
//! no use of it left, so the merge is what broke it.
//!
//! A key lost that way is followed one step through a spread (bead
//! yonk-z9wn5.20): `Outer.b`, where `Outer` is such an object with
//! `...Inner` in it and `Inner` lost `b`. It is only reported when every
//! spread of `Outer` is a known constant object without spreads of its own,
//! and neither `Outer` nor any of them still has the key. `Outer`, and the
//! other objects it spreads, may be in files the merge did not change:
//! [`spread_from_repo`] reads those from the repository, if there is one.
//!
//! The entity merge's validation reads these findings, so a false one can cost
//! a good merge. Everything that is not known to be harmless therefore drops
//! the key without a finding:
//!
//! - a spread (but for `Outer` above), computed, numeric or escaped key in any
//!   version of the object, or `this` inside it;
//! - in a file that has `K`, any use of the name but reading a member,
//!   `typeof K` in a type, `{ ...K }`, and `Object.keys`, `values` or
//!   `entries`: an alias, an argument, a write, a second binding (a shadow),
//!   `{ K }`, `'b' in K`;
//! - in any file of the merge, `export { K as Z }`, a destructured `K`, or an
//!   `m.K` that is more than read.
//!
//! Limits: uses through a namespace import (`m.K.b`), a barrel file, a package
//! or path alias, destructuring (`const { b } = K`, which drops the key) or the
//! type `(typeof K)['b']` are not reported, and neither is a use that copes
//! with a missing key (`K?.b`, `K.b ?? x`, `K.b || x`, `K.b?.x`,
//! `typeof K.b === ..`). Neither is a key lost through a spread of a spread.
//! Unchanged files are only read to find `Outer` and what it spreads, so a
//! write to one of these objects in any other unchanged file is not seen.

use super::{
    mentions, node_field, parse_with_tree, plain_string, unwrapped, uses_ts, walk, FileAnalysis,
    FileVersions, Finding, FindingKind, MergeSide, RepoFiles, TreeRef, BASE, MAX_FILE_BYTES,
    MERGED,
};
use crate::Language;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use tree_sitter::{Node, Tree};

/// Each top-level constant object by its name; `None` if unknown.
type Objects<'a> = HashMap<&'a str, Option<Literal<'a>>>;

/// What an object literal holds.
struct Literal<'a> {
    keys: HashSet<&'a str>,
    /// The names it spreads: `K` for `...K`.
    spreads: Vec<&'a str>,
}

impl<'a> Literal<'a> {
    /// All its keys, if no spread can add any.
    fn all_keys(&self) -> Option<&HashSet<&'a str>> {
        self.spreads.is_empty().then_some(&self.keys)
    }
}

/// Keys every object still answers to once its own is gone.
const INHERITED: [&str; 12] = [
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

/// A key that `side` removed from the object `name` of `files[home]` and that
/// the other side still has.
struct Lost<'a> {
    home: usize,
    name: &'a str,
    key: &'a str,
    side: MergeSide,
}

/// A file this check looks at.
enum File<'f, 'a> {
    Merge(&'f FileAnalysis<'a>),
    /// One the merge did not change, so the same in all four versions.
    Repo {
        path: &'f str,
        lang: Language,
        src: &'f str,
        tree: Tree,
    },
}

impl<'f> File<'f, '_> {
    /// The unchanged file at `path`; `None` if it is too large or can't be
    /// parsed. One with syntax errors is kept: an import may still name it.
    fn from_repo(path: &'f str, src: &'f str) -> Option<Self> {
        if src.len() > MAX_FILE_BYTES {
            return None;
        }
        let lang = Language::from_path(Path::new(path))?;
        let tree = parse_with_tree(lang, src).ok()?.tree;
        Some(File::Repo {
            path,
            lang,
            src,
            tree,
        })
    }

    fn path(&self) -> Option<&'f str> {
        match self {
            File::Merge(f) => f.path,
            File::Repo { path, .. } => Some(path),
        }
    }

    fn lang(&self) -> Language {
        match self {
            File::Merge(f) => f.lang,
            File::Repo { lang, .. } => *lang,
        }
    }

    fn src(&self, v: usize) -> &'f str {
        match self {
            File::Merge(f) => f.src[v],
            File::Repo { src, .. } => src,
        }
    }

    fn tree(&self, v: usize) -> Option<TreeRef<'_>> {
        match self {
            File::Merge(f) => f.tree(v),
            File::Repo { tree, .. } => Some(TreeRef::Kept(tree)),
        }
    }

    /// Whether version `v` has a syntax tree without errors.
    fn tree_ok(&self, v: usize) -> bool {
        match self {
            File::Merge(f) => f.tree_ok(v),
            File::Repo { tree, .. } => !tree.root_node().has_error(),
        }
    }
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let lost = lost(files, opaque);
    if lost.is_empty() {
        return;
    }
    let files: Vec<File> = files.iter().map(File::Merge).collect();
    for l in &lost {
        let target = Target {
            files: &files,
            home: l.home,
            name: l.name,
            key: l.key,
        };
        target.report_uses(l.side, None, out);
    }
    for (home, name, key) in spreading_reads(&files, &lost).outers {
        for l in lost.iter().filter(|l| l.key == key) {
            report_spread(&files, (home, name), l, opaque, out);
        }
    }
}

/// The part of this check that needs `repo`: uses of a lost key through an
/// object that spreads the one that lost it, where that object or another one
/// it spreads is in a file the merge did not change. `versions` are all files
/// of the merge, `files` the analyzed ones.
///
/// At most two calls to [`RepoFiles::read`]: the files that may declare the
/// spreading objects, then those that may declare what these spread. None
/// unless a file of the merge reads a lost key off an imported object, or off
/// one that spreads an imported object.
pub(super) fn spread_from_repo(
    versions: &[FileVersions],
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: &dyn RepoFiles,
    out: &mut Vec<Finding>,
) {
    let lost = lost(files, opaque);
    if lost.is_empty() {
        return;
    }
    let in_merge: HashSet<&str> = versions.iter().map(|f| f.path).collect();
    let analyzed: HashSet<&str> = files.iter().filter_map(|f| f.path).collect();
    // The texts outlive `known`, which borrows them.
    let (outer_files, inner_files);
    let mut known: Vec<File> = files.iter().map(File::Merge).collect();

    let mut wanted = BTreeSet::new();
    for stems in spreading_reads(&known, &lost).unplaced {
        // A file of the merge the import may name is deleted, ambiguous or
        // can't be read: it stays unknown.
        if !with_extensions(&stems).any(|p| in_merge.contains(p.as_str())) {
            wanted.extend(with_extensions(&stems));
        }
    }
    outer_files = read_files(repo, wanted.iter().cloned().collect());
    if !add_files(&mut known, &outer_files) {
        return;
    }

    let outers = spreading_reads(&known, &lost).outers;
    let mut inner = BTreeSet::new();
    let mut follow = Vec::new();
    for (home, name, key) in outers {
        let Some(file) = known.get(home) else {
            continue;
        };
        if matches!(file, File::Merge(_))
            && (0..4).all(|v| spreading(&known, home, v, name).is_some())
        {
            continue; // All of it is in the merge, so `run` has checked it.
        }
        let Some(mut paths) = spread_paths(&known, home, name) else {
            continue;
        };
        if paths
            .iter()
            .any(|p| in_merge.contains(p.as_str()) && !analyzed.contains(p.as_str()))
        {
            continue;
        }
        if let (File::Merge(_), Some(path)) = (file, file.path()) {
            // The import of `name` may name one of these instead.
            paths.extend(with_extensions(&twins(path)));
        }
        inner.extend(paths);
        follow.push((home, name, key));
    }
    inner.retain(|p| !in_merge.contains(p.as_str()) && !wanted.contains(p));
    inner_files = read_files(repo, inner.into_iter().collect());
    if !add_files(&mut known, &inner_files) {
        return;
    }
    for (home, name, key) in follow {
        for l in lost.iter().filter(|l| l.key == key) {
            report_spread(&known, (home, name), l, opaque, out);
        }
    }
}

/// The files of `paths` that `repo` has, each with its text.
fn read_files(repo: &dyn RepoFiles, paths: Vec<String>) -> Vec<(String, String)> {
    if paths.is_empty() {
        return Vec::new();
    }
    let texts = repo.read(&paths);
    paths
        .into_iter()
        .zip(texts)
        .filter_map(|(path, text)| Some((path, text?)))
        .collect()
}

/// Append unchanged files to `known`; false if one can't be analyzed.
fn add_files<'f>(known: &mut Vec<File<'f, '_>>, files: &'f [(String, String)]) -> bool {
    for (path, src) in files {
        let Some(file) = File::from_repo(path, src) else {
            return false;
        };
        known.push(file);
    }
    true
}

/// Every path the imports of the objects that `name` of `files[home]` spreads
/// can name, in any version. `None` if one of them is not known.
fn spread_paths(files: &[File], home: usize, name: &str) -> Option<BTreeSet<String>> {
    let importer = files.get(home)?.path()?;
    let mut out = BTreeSet::new();
    for v in 0..4 {
        let (_, spreads) = literal_spreads(files, home, v, name)?;
        for source in spreads.iter().filter_map(|s| s.source) {
            out.extend(with_extensions(&stems(importer, source)?));
        }
    }
    Some(out)
}

/// The keys one side removed from a constant object, but for those an
/// unreadable file may give it.
fn lost<'a>(files: &[FileAnalysis<'a>], opaque: &[&str]) -> Vec<Lost<'a>> {
    let mut out = Vec::new();
    for (home, d) in files.iter().enumerate() {
        if !uses_ts(d.lang) || d.src[BASE] == d.src[MERGED] || !d.src[BASE].contains("const") {
            continue;
        }
        let objects = |v: usize| Some(const_objects(&*d.tree(v)?, d.src[v]));
        let (Some(base), Some(merged)) = (objects(BASE), objects(MERGED)) else {
            continue;
        };
        let gone = lost_keys(&base, &merged);
        if gone.is_empty() {
            continue;
        }
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (x, y) = (side.version(), side.other().version());
            let (Some(removing), Some(using)) = (objects(x), objects(y)) else {
                continue;
            };
            for &(name, key) in &gone {
                if has_key(&removing, name, key) == Some(false)
                    && has_key(&using, name, key) == Some(true)
                    && !opaque.iter().any(|t| mentions(t, name) && mentions(t, key))
                {
                    out.push(Lost {
                        home,
                        name,
                        key,
                        side,
                    });
                }
            }
        }
    }
    out
}

/// What [`spreading_reads`] finds.
#[derive(Default)]
struct SpreadingReads<'f> {
    /// The file that declares the object, its name there, the key.
    outers: BTreeSet<(usize, &'f str, &'f str)>,
    /// The [`stems`] of each import of such an object that [`resolve`] can't
    /// place.
    unplaced: BTreeSet<Vec<String>>,
}

/// Reads in the merge's files of lost keys off objects that may get them from
/// a spread.
fn spreading_reads<'f>(files: &[File<'f, '_>], lost: &[Lost]) -> SpreadingReads<'f> {
    let mut out = SpreadingReads::default();
    let keys: HashSet<&str> = lost.iter().map(|l| l.key).collect();
    if keys.is_empty() {
        return out;
    }
    for (i, f) in files.iter().enumerate() {
        let src = f.src(MERGED);
        if !matches!(f, File::Merge(_))
            || !uses_ts(f.lang())
            || !keys.iter().any(|k| src.contains(k))
        {
            continue;
        }
        let Some(tree) = f.tree(MERGED) else {
            continue;
        };
        let mut reads: BTreeSet<(&str, &str)> = BTreeSet::new();
        walk(&tree, |node| {
            let Some(key) = member(node, src).filter(|k| keys.contains(k)) else {
                return;
            };
            let object = node.child_by_field_name("object").map(unwrapped);
            let object = object.filter(|o| o.kind() == "identifier");
            if let Some(name) = object.and_then(|o| src.get(o.byte_range())) {
                reads.insert((name, key));
            }
        });
        if reads.is_empty() {
            continue;
        }
        let declared = const_objects(&tree, src);
        let imported = specifiers(&tree, src);
        for (local, key) in reads {
            if let Some(object) = declared.get(local) {
                if object.as_ref().is_some_and(|o| !o.spreads.is_empty()) {
                    out.outers.insert((i, local, key));
                }
                continue;
            }
            for spec in imported.iter().filter(|s| s.local == local) {
                if let Some(home) = resolve(files, f.path(), spec.source) {
                    out.outers.insert((home, spec.name, key));
                } else if let Some(stems) = f.path().and_then(|p| stems(p, spec.source)) {
                    out.unplaced.insert(stems);
                }
            }
        }
    }
    out
}

/// The objects a literal spreads: the file that declares each, and its name
/// there.
type Spreads<'a> = Vec<(usize, &'a str)>;

/// The only one of `files` the relative import `source` in the file at
/// `importer` can name.
fn resolve(files: &[File], importer: Option<&str>, source: &str) -> Option<usize> {
    let stems = stems(importer?, source)?;
    let mut named = files.iter().enumerate().filter(|(_, f)| {
        uses_ts(f.lang()) && f.path().is_some_and(|p| stems.iter().any(|s| s == stem(p)))
    });
    match (named.next(), named.next()) {
        (Some((home, _)), None) => Some(home),
        _ => None,
    }
}

/// `f` of version `v` of `files[home]`, if all of it is known.
fn read<'f, R>(
    files: &[File<'f, '_>],
    home: usize,
    v: usize,
    f: impl FnOnce(&Tree, &'f str) -> R,
) -> Option<R> {
    let file = files.get(home).filter(|f| f.tree_ok(v))?;
    Some(f(&*file.tree(v)?, file.src(v)))
}

/// An object a literal spreads.
struct Spread<'a> {
    /// The relative or other import it comes from; `None` for the same file.
    source: Option<&'a str>,
    /// Its name in the file that declares it.
    name: &'a str,
}

/// The keys the object `name` of `files[home]` has itself in version `v`, and
/// what it spreads. `None` unless each is a top-level `const` of the same file
/// or imported by name.
fn literal_spreads<'f>(
    files: &[File<'f, '_>],
    home: usize,
    v: usize,
    name: &str,
) -> Option<(HashSet<&'f str>, Vec<Spread<'f>>)> {
    let (mut objects, imported) = read(files, home, v, |tree, src| {
        (const_objects(tree, src), specifiers(tree, src))
    })?;
    let outer = objects.remove(name)??;
    let mut spreads = Vec::with_capacity(outer.spreads.len());
    for local in outer.spreads {
        if objects.contains_key(local) {
            spreads.push(Spread {
                source: None,
                name: local,
            });
            continue;
        }
        let mut specs = imported.iter().filter(|s| s.local == local);
        let (Some(spec), None) = (specs.next(), specs.next()) else {
            return None;
        };
        spreads.push(Spread {
            source: Some(spec.source),
            name: spec.name,
        });
    }
    Some((outer.keys, spreads))
}

/// [`literal_spreads`] with the file of each object. `None` unless each
/// imported one is exported by one of `files`.
fn spreading<'f>(
    files: &[File<'f, '_>],
    home: usize,
    v: usize,
    name: &str,
) -> Option<(HashSet<&'f str>, Spreads<'f>)> {
    let (keys, literal) = literal_spreads(files, home, v, name)?;
    let mut spreads = Vec::with_capacity(literal.len());
    for Spread { source, name } in literal {
        let Some(source) = source else {
            spreads.push((home, name));
            continue;
        };
        let from = resolve(files, files.get(home)?.path(), source)?;
        if !read(files, from, v, |tree, src| exports(tree, src, name))? {
            return None;
        }
        spreads.push((from, name));
    }
    Some((keys, spreads))
}

/// Whether the object `name` of `files[home]` has `key` in version `v`, itself
/// or from a spread; `None` if that is not certain.
fn supplies(files: &[File], home: usize, v: usize, name: &str, key: &str) -> Option<bool> {
    let (own, spreads) = spreading(files, home, v, name)?;
    let mut found = own.contains(key);
    for (home, name) in spreads {
        let objects = read(files, home, v, const_objects)?;
        found |= has_key(&objects, name, key)?;
    }
    Some(found)
}

/// Report the uses of `outer.key` the merge broke, where the object `outer` of
/// `files[home]` spreads the one that lost the key.
fn report_spread(
    files: &[File],
    (home, outer): (usize, &str),
    lost: &Lost,
    opaque: &[&str],
    out: &mut Vec<Finding>,
) {
    let key = lost.key;
    let Some((_, spreads)) = spreading(files, home, MERGED, outer) else {
        return;
    };
    if !spreads.contains(&(lost.home, lost.name))
        || opaque
            .iter()
            .any(|t| mentions(t, outer) && mentions(t, key))
    {
        return;
    }
    let (x, y) = (lost.side.version(), lost.side.other().version());
    for (v, has) in [(MERGED, false), (x, false), (y, true), (BASE, true)] {
        if supplies(files, home, v, outer, key) != Some(has) {
            return;
        }
    }
    let target = |home, name| Target {
        files,
        home,
        name,
        key,
    };
    // `Object.assign(Inner, ..)` may add the key again.
    if spreads
        .iter()
        .all(|&(home, name)| target(home, name).uses(MERGED).is_some())
    {
        target(home, outer).report_uses(lost.side, Some(lost.name), out);
    }
}

/// The (object, key) pairs of `base` whose object `merged` still has, without
/// the key.
fn lost_keys<'a>(base: &Objects<'a>, merged: &Objects) -> BTreeSet<(&'a str, &'a str)> {
    let mut out = BTreeSet::new();
    for (&name, object) in base {
        let keys = object.as_ref().and_then(Literal::all_keys);
        for &key in keys.into_iter().flatten() {
            if has_key(merged, name, key) == Some(false) && !INHERITED.contains(&key) {
                out.insert((name, key));
            }
        }
    }
    out
}

/// Whether object `name` has `key`; `None` if the object is unknown or has a
/// spread.
fn has_key(objects: &Objects, name: &str, key: &str) -> Option<bool> {
    Some(objects.get(name)?.as_ref()?.all_keys()?.contains(key))
}

fn report(
    f: &File,
    side: MergeSide,
    (name, key): (&str, &str),
    spread: Option<&str>,
    extra: usize,
    out: &mut Vec<Finding>,
) {
    // The parser can make a function-valued key an entity, which
    // `broken_references` then reports.
    let reported = out.iter().any(|o| {
        o.kind == FindingKind::BrokenReference
            && o.path.as_deref() == f.path()
            && o.symbol == key
            && o.side == Some(side)
    });
    if reported {
        return;
    }
    let spread = spread.map_or(String::new(), |inner| {
        format!(" in `{inner}`, which `{name}` spreads")
    });
    out.push(Finding {
        path: f.path().map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: key.to_string(),
        side: Some(side),
        message: format!(
            "`{name}.{key}` was renamed or deleted by {}{spread}, but {} added {extra} use{} of it \
             that the merge kept",
            side.name(),
            side.other().name(),
            if extra == 1 { "" } else { "s" },
        ),
    });
}

/// The objects the top-level `const` declarations of `tree` bind.
fn const_objects<'a>(tree: &Tree, src: &'a str) -> Objects<'a> {
    let mut out = Objects::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for child in root.named_children(&mut c) {
        let declaration = match child.kind() {
            "export_statement" => child.child_by_field_name("declaration"),
            _ => Some(child),
        };
        let Some(declaration) = declaration.filter(|d| {
            d.kind() == "lexical_declaration" && node_field(*d, "kind", src) == Some("const")
        }) else {
            continue;
        };
        let mut c = declaration.walk();
        for declarator in declaration.named_children(&mut c) {
            let Some(name) = declarator
                .child_by_field_name("name")
                .filter(|n| n.kind() == "identifier")
                .and_then(|n| src.get(n.byte_range()))
            else {
                continue;
            };
            // An annotation such as `Record<string, number>` allows any key.
            let keys = match declarator.child_by_field_name("type") {
                Some(_) => None,
                None => declarator
                    .child_by_field_name("value")
                    .and_then(|v| object_literal(v, src)),
            };
            out.entry(name).and_modify(|k| *k = None).or_insert(keys);
        }
    }
    out
}

/// The object literal `value` is; `None` if it is something else, has a key
/// that can't be read or spreads more than a name.
fn object_literal<'a>(value: Node, src: &'a str) -> Option<Literal<'a>> {
    let mut node = unwrapped(value);
    loop {
        let inner = match node.kind() {
            "object" => break,
            "satisfies_expression" => node.named_child(0)?,
            "as_expression" => {
                let last = node.child_count().checked_sub(1)?;
                if node.child(u32::try_from(last).ok()?)?.kind() != "const" {
                    return None;
                }
                node.named_child(0)?
            }
            "call_expression" if node_field(node, "function", src) == Some("Object.freeze") => {
                let arguments = node.child_by_field_name("arguments")?;
                if arguments.named_child_count() != 1 {
                    return None;
                }
                arguments.named_child(0)?
            }
            _ => return None,
        };
        node = unwrapped(inner);
    }
    let mut keys = HashSet::new();
    let mut spreads = Vec::new();
    let mut c = node.walk();
    for entry in node.named_children(&mut c) {
        let key = match entry.kind() {
            "comment" => continue,
            "pair" => entry.child_by_field_name("key")?,
            "method_definition" => entry.child_by_field_name("name")?,
            "shorthand_property_identifier" => entry,
            "spread_element" => {
                let mut c = entry.walk();
                let mut parts = entry
                    .named_children(&mut c)
                    .filter(|n| n.kind() != "comment");
                match (parts.next(), parts.next()) {
                    (Some(name), None) if name.kind() == "identifier" => {
                        spreads.push(src.get(name.byte_range())?);
                    }
                    _ => return None,
                }
                continue;
            }
            _ => return None,
        };
        let key = match key.kind() {
            "string" => plain_string(key, src)?,
            "property_identifier" | "shorthand_property_identifier" => {
                src.get(key.byte_range()).filter(|k| !k.contains('\\'))?
            }
            _ => return None,
        };
        if key == "__proto__" {
            return None;
        }
        keys.insert(key);
    }
    Some(Literal { keys, spreads })
}

/// Key `key` of the constant object `name` that `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [File<'f, 'a>],
    home: usize,
    name: &'f str,
    key: &'f str,
}

impl Target<'_, '_> {
    /// Report the files that use the key `side` removed, from
    /// the object `spread` if not from this one. Nothing if the removing side
    /// has uses itself: it was broken before.
    fn report_uses(&self, side: MergeSide, spread: Option<&str>, out: &mut Vec<Finding>) {
        let clean = self
            .uses(side.version())
            .is_some_and(|uses| uses.iter().all(|&n| n == 0));
        if !clean {
            return;
        }
        let Some(uses) = self.uses(MERGED) else {
            return;
        };
        for (f, extra) in self.files.iter().zip(uses) {
            if extra > 0 && (spread.is_none() || f.tree_ok(MERGED)) {
                report(f, side, (self.name, self.key), spread, extra, out);
            }
        }
    }

    /// How often version `v` of each file uses the key; `None` if some file
    /// may do more with the object than read it.
    fn uses(&self, v: usize) -> Option<Vec<usize>> {
        let home = self.files.get(self.home)?;
        let exported = exports(&*home.tree(MERGED)?, home.src(MERGED), self.name);
        let mut out = Vec::with_capacity(self.files.len());
        for (i, f) in self.files.iter().enumerate() {
            if !uses_ts(f.lang()) || !f.src(v).contains(self.name) {
                out.push(0);
                continue;
            }
            let (tree, src) = (&*f.tree(v)?, f.src(v));
            let is_home = |source: &str| resolve(self.files, f.path(), source) == Some(self.home);
            let locals = if i == self.home {
                HashMap::from([(self.name, true)])
            } else {
                specifiers(tree, src)
                    .into_iter()
                    .filter(|s| s.name == self.name)
                    .map(|s| (s.local, exported && is_home(s.source)))
                    .collect()
            };
            out.push(self.scan(tree, src, &locals, i == self.home)?);
        }
        Some(out)
    }

    /// Uses of the key in one file, where `locals` names the object, each with
    /// whether its uses count. `None` to give up.
    fn scan(
        &self,
        tree: &Tree,
        src: &str,
        locals: &HashMap<&str, bool>,
        home: bool,
    ) -> Option<usize> {
        let mut uses = 0;
        let mut known = true;
        let mut own: Range<usize> = 0..0;
        walk(tree, |node| {
            if !known {
                return;
            }
            let text = || src.get(node.byte_range());
            match node.kind() {
                "identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern" => {
                    let Some(name) = text() else {
                        return;
                    };
                    let Some(&counts) = locals.get(name) else {
                        // `const { K } = require(..)`: the object, unfollowed.
                        known = node.kind() != "shorthand_property_identifier_pattern"
                            || name != self.name;
                        return;
                    };
                    if node.kind() != "identifier" {
                        known = false;
                    } else if is_binding(node, src) {
                        if home
                            && node
                                .parent()
                                .is_some_and(|p| p.kind() == "variable_declarator")
                        {
                            own = node.parent().map_or(0..0, |p| p.byte_range());
                        }
                    } else if !only_read(node, src) {
                        known = false;
                    } else if counts && self.is_use(node, src) {
                        uses += 1;
                    }
                }
                // `this.b = 1` in one of the object's own functions.
                "this" => known = !own.contains(&node.start_byte()),
                "type_identifier" => {
                    let class = node.parent().is_some_and(|p| {
                        matches!(
                            p.kind(),
                            "class_declaration" | "abstract_class_declaration" | "class"
                        )
                    });
                    known = !(class && text().is_some_and(|t| locals.contains_key(t)));
                }
                "export_specifier" => {
                    known = node.child_by_field_name("alias").is_none()
                        || node_field(node, "name", src) != Some(self.name);
                }
                "pair_pattern" => known = node_field(node, "key", src) != Some(self.name),
                "member_expression" | "subscript_expression" => {
                    known = member(node, src) != Some(self.name) || only_read(node, src);
                }
                _ => {}
            }
        });
        known.then_some(uses)
    }

    /// Whether `object`, an identifier of the object, has the key read off it
    /// in a way that needs the key.
    fn is_use(&self, object: Node, src: &str) -> bool {
        outermost(object, false).1.is_some_and(|access| {
            member(access, src) == Some(self.key)
                && !is_optional(access)
                && !tolerates_undefined(access, src)
        })
    }
}

/// The member a `member_expression` or `subscript_expression` names: `b` in
/// `o.b` and `o['b']`.
fn member<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    match node.kind() {
        "member_expression" => node_field(node, "property", src),
        "subscript_expression" => plain_string(node.child_by_field_name("index")?, src),
        _ => None,
    }
}

/// `node` with the parentheses and `!` around it (with `casts`, also `as T`,
/// `satisfies T` and `<T>`), and the parent of that.
fn outermost(mut node: Node, casts: bool) -> (Node, Option<Node>) {
    loop {
        let parent = node.parent();
        match parent {
            Some(p) if matches!(p.kind(), "parenthesized_expression" | "non_null_expression") => {
                node = p;
            }
            Some(p)
                if casts
                    && matches!(
                        p.kind(),
                        "as_expression" | "satisfies_expression" | "type_assertion"
                    ) =>
            {
                node = p;
            }
            _ => return (node, parent),
        }
    }
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// Whether identifier `node` is where a file binds or exports the object: its
/// top-level `const`, `import { K }`, `export { K }`.
fn is_binding(node: Node, src: &str) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        "import_specifier" => true,
        "export_specifier" => parent.child_by_field_name("alias").is_none(),
        "variable_declarator" if is_field(parent, "name", node) => {
            let Some(declaration) = parent.parent().filter(|d| {
                d.kind() == "lexical_declaration" && node_field(*d, "kind", src) == Some("const")
            }) else {
                return false;
            };
            let around = declaration.parent();
            let around = match around {
                Some(e) if e.kind() == "export_statement" => e.parent(),
                _ => around,
            };
            around.is_some_and(|p| p.kind() == "program")
        }
        _ => false,
    }
}

/// Whether the object `node` is only read there: a member of it that is not
/// written to, `typeof K` in a type, a copy `{ ...K }`, or a listing of its
/// keys or values.
fn only_read(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, false) else {
        return false;
    };
    match parent.kind() {
        "type_query" => true,
        "spread_element" => parent.parent().is_some_and(|p| p.kind() == "object"),
        "arguments" => {
            parent.named_child_count() == 1
                && parent
                    .parent()
                    .and_then(|call| node_field(call, "function", src))
                    .is_some_and(|f| {
                        matches!(f, "Object.keys" | "Object.values" | "Object.entries")
                    })
        }
        "member_expression" | "subscript_expression" => {
            is_field(parent, "object", node) && !is_written(parent, src)
        }
        _ => false,
    }
}

/// Whether the member access `node` is assigned to or deleted.
fn is_written(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, true) else {
        return false;
    };
    match parent.kind() {
        "assignment_expression"
        | "augmented_assignment_expression"
        | "for_in_statement"
        | "assignment_pattern"
        | "object_assignment_pattern" => is_field(parent, "left", node),
        "pair_pattern" => is_field(parent, "value", node),
        "array_pattern" | "object_pattern" | "rest_pattern" | "update_expression" => true,
        "unary_expression" => node_field(parent, "operator", src) == Some("delete"),
        _ => false,
    }
}

/// Whether a member access or call has `?.`. The TypeScript grammar gives a
/// call's no field.
fn is_optional(node: Node) -> bool {
    let mut c = node.walk();
    let found = node
        .children(&mut c)
        .any(|n| matches!(n.kind(), "optional_chain" | "?."));
    found
}

/// Whether the code around the member access `node` copes with `undefined`.
/// A JSX closing tag only repeats the opening one's use.
fn tolerates_undefined(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, true) else {
        return false;
    };
    match parent.kind() {
        "binary_expression" => {
            is_field(parent, "left", node)
                && matches!(node_field(parent, "operator", src), Some("??" | "||"))
        }
        "unary_expression" => node_field(parent, "operator", src) == Some("typeof"),
        "member_expression" | "subscript_expression" => {
            is_field(parent, "object", node) && is_optional(parent)
        }
        "call_expression" => is_field(parent, "function", node) && is_optional(parent),
        "jsx_closing_element" => true,
        _ => false,
    }
}

/// Whether the module exports its own `name` under that name.
fn exports(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter(|n| n.kind() == "export_statement" && n.child_by_field_name("source").is_none())
        .any(|statement| {
            let mut c = statement.walk();
            let found = statement.named_children(&mut c).any(|part| {
                let item = match part.kind() {
                    "lexical_declaration" => "variable_declarator",
                    "export_clause" => "export_specifier",
                    _ => return false,
                };
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == item
                        && n.child_by_field_name("alias").is_none()
                        && node_field(n, "name", src) == Some(name)
                });
                found
            });
            found
        });
    found
}

/// `name as local` in `import { name as local } from 'source'`; `local` is
/// `name` without the `as`.
struct Specifier<'a> {
    name: &'a str,
    local: &'a str,
    source: &'a str,
}

/// What a file imports by name.
fn specifiers<'a>(tree: &Tree, src: &'a str) -> Vec<Specifier<'a>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
            .unwrap_or_default();
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                for spec in named.named_children(&mut c) {
                    if spec.kind() != "import_specifier" {
                        continue;
                    }
                    if let Some(name) = node_field(spec, "name", src) {
                        out.push(Specifier {
                            name,
                            local: node_field(spec, "alias", src).unwrap_or(name),
                            source,
                        });
                    }
                }
            }
        }
    }
    out
}

/// Whether the relative import `source` in the file at `importer` names the
/// file at `home`: itself, with or without its extension, or the `index` of a
/// directory. `None` for an unknown path, a package or a path alias.
pub(super) fn resolves_to(
    importer: Option<&str>,
    source: &str,
    home: Option<&str>,
) -> Option<bool> {
    let (importer, home) = (importer?, stem(home?));
    Some(stems(importer, source)?.iter().any(|s| s == home))
}

/// The paths, without extension, of the files the relative import `source` in
/// the file at `importer` can name: the file itself or the `index` of a
/// directory. `None` for a package or a path alias.
fn stems(importer: &str, source: &str) -> Option<Vec<String>> {
    if !(matches!(source, "." | "..") || source.starts_with("./") || source.starts_with("../")) {
        return None;
    }
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?; // Above the repository root.
            }
            _ => parts.push(part),
        }
    }
    let target = parts.join("/");
    let directory = matches!(source.rsplit('/').next(), Some("" | "." | ".."));
    parts.push("index");
    let mut out = vec![parts.join("/")];
    if !directory {
        out.push(stem(&target).to_string());
    }
    Some(out)
}

/// The [`stems`] of files that an import of the file at `path` may name too.
fn twins(path: &str) -> Vec<String> {
    let own = stem(path);
    let other = match own.strip_suffix("/index") {
        Some(directory) => directory.to_string(),
        None => format!("{own}/index"),
    };
    vec![own.to_string(), other]
}

const EXTENSIONS: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// Every path with one of `stems` and a JavaScript or TypeScript extension.
fn with_extensions(stems: &[String]) -> impl Iterator<Item = String> + '_ {
    stems
        .iter()
        .flat_map(|s| EXTENSIONS.iter().map(move |e| format!("{s}.{e}")))
}

/// `path` without a JavaScript or TypeScript extension.
fn stem(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, extension)) if EXTENSIONS.contains(&extension) => stem,
        _ => path,
    }
}
