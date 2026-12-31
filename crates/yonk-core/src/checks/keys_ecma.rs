//! A key one side removes from a TypeScript or JavaScript constant object while
//! the other side adds a use of it (bead yonk-99f0u): `K.b`, `K['b']` or
//! `const { b } = K` (bead yonk-xgur0), in the file that declares `K`, in one
//! that imports it by name, or with `m.K` in one with `import * as m`. The
//! import may lead to `K` through barrel files that re-export it under its own
//! name (`export { K } from`, `export * from`, or an import and `export { K }`):
//! any barrels of the merge, or one that the merge did not change, which
//! [`spread_from_repo`] reads (bead yonk-g9pbc).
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
//!   `typeof K` in a type, `{ ...K }`, `Object.keys`, `values` or `entries`, and
//!   a declaration that destructures it by plain names (`const { b } = K`): an
//!   alias, an argument, a write, a second binding (a shadow), `{ K }`,
//!   `'b' in K`;
//! - in any file of the merge, `export { K as Z }`, a `K` destructured with a
//!   renamed, nested or computed key, or an `m.K` that is more than read.
//!
//! In a file that does more with the namespace `m` than read a named member (an
//! alias, an argument, a shadow, `m[x]`), only that file's `m.K.b` are not
//! reported: other uses of the key still are.
//!
//! Limits: uses through a package or path alias, destructuring with a
//! renamed, nested or computed key (`const { b: x } = K`, which drops the key), in
//! an assignment or a parameter, or the type `(typeof K)['b']` are not
//! reported, and neither is a use that copes with a missing key (`K?.b`,
//! `K.b ?? x`, `K.b || x`, `K.b?.x`, `typeof K.b === ..`,
//! `const { b = 1 } = K`). Neither is a key
//! lost through a spread of a spread. Nor are uses through a barrel that
//! renames the object, `export * as ns`, `m = require(..)`, or an unchanged
//! barrel behind another barrel; nor uses of an `Outer` that is reached through
//! a namespace or a barrel. Unchanged files are only read to find such a
//! barrel, `Outer` and what it spreads, so a write to one of these objects in
//! any other unchanged file is not seen.
//!
//! The same for a member of a TypeScript `interface T {..}` or `type T = {..}`
//! that the other side adds an indexed access type of, `T['b']` or
//! `T['a']['b']` (bead yonk-z9wn5.15). `T` is declared in the file, or imported
//! by name: from a relative path, or (with two keys or more) from a package or
//! path alias that leads to the declaring file: a package's folder is in a
//! workspace folder (`packages/`) above both files, and an alias starts at a
//! folder above both. If that only reaches a barrel file, the barrel must be
//! in the merge and re-export `T` from the declaring file; or, for a barrel
//! the merge did not change, the imported name must join the declaring file's
//! name to `T` (`components` of `platform.d.ts` is `platformComponents`): such
//! a barrel may give the name `T` to another type.
//! The member must be known to be there in base and on the using side, and
//! known to be gone on the removing side and in the merge: `extends`, an index
//! signature, a computed key, an intersection or a second declaration makes it
//! unknown. It is not reported if a file of the merge still declares it, or
//! can't be read and mentions it, or if the removing side has the same lookup.
//!
//! Limits: package names and aliases are read from paths, not from
//! `package.json` or `tsconfig.json`. Not reported are a union of keys
//! (`T['a' | 'b']`), a generic root (`T<X>['b']`), a qualified one
//! (`ns.T['b']`), default and namespace imports, a relative import of a barrel
//! file of the merge, a chain of barrels of the merge, and an unseen barrel
//! that keeps the name `T` or renames it in any other way. The barrels that the
//! merge did not change are followed from a relative import or a `tsconfig.json`
//! path if the merged tree can be read ([`Follower`]): then nothing is guessed.
//!
//! Generated types can be larger than [`MAX_FILE_BYTES`], and no other check
//! reads such a file. Up to [`MAX_TYPES_BYTES`], `T` may be in it
//! ([`Context::large`]), if the merge has an added lookup of a key that the
//! file named in base and no longer names.

use super::through_ecma::{export, Export, Follower};
use super::{
    mentions, node_field, parse_with_tree, plain_string, unwrapped, uses_ts, walk, Context,
    FileAnalysis, FileVersions, Finding, FindingKind, MergeSide, RepoFiles, TreeRef, BASE,
    MAX_FILE_BYTES, MERGED,
};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
pub(super) fn run<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    context: &Context<'a>,
    out: &mut Vec<Finding>,
) {
    const_keys(files, opaque, out);
    type_members(files, opaque, context, out);
}

/// Uses of a key that a constant object lost.
fn const_keys(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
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
/// it spreads is in a file the merge did not change; and uses through a barrel
/// file the merge did not change. `versions` are all files of the merge,
/// `files` the analyzed ones.
///
/// At most two calls to [`RepoFiles::read`]: the files that may declare the
/// spreading objects or be such a barrel, then those that may declare what
/// these objects spread. None unless a file of the merge reads a lost key off
/// an imported object, off one that spreads an imported object, or off the
/// object that lost it in an imported namespace.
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
    if !outer_files.is_empty() {
        // One of them may be a barrel. `report` skips what `run` reported.
        for l in &lost {
            let target = Target {
                files: &known,
                home: l.home,
                name: l.name,
                key: l.key,
            };
            target.report_uses(l.side, None, out);
        }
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
    /// The [`stems`] of each import that [`resolve`] can't place, of such an
    /// object or of a namespace (`m` in `m.K.b`, where `K` lost `b`).
    unplaced: BTreeSet<Vec<String>>,
}

/// Reads in the merge's files of lost keys off objects that may get them from
/// a spread, or that an unknown file may re-export.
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
        let mut spaces: HashSet<&str> = HashSet::new();
        // `key` is read off `object`.
        let mut add = |object: Node, key| {
            let object = unwrapped(object);
            if object.kind() == "identifier" {
                reads.extend(src.get(object.byte_range()).map(|name| (name, key)));
                return;
            }
            if let (Some(space), Some(name)) = (object_name(object, src), member(object, src)) {
                if lost.iter().any(|l| (l.name, l.key) == (name, key)) {
                    spaces.insert(space);
                }
            }
        };
        walk(&tree, |node| {
            if node.kind() == "variable_declarator" {
                let Some(value) = node.child_by_field_name("value") else {
                    return;
                };
                let needed = destructured(value).and_then(|p| pattern_keys(p, src));
                for key in needed.into_iter().flatten() {
                    if keys.contains(key) {
                        add(value, key);
                    }
                }
            } else if let Some(key) = member(node, src).filter(|k| keys.contains(k)) {
                if let Some(object) = node.child_by_field_name("object") {
                    add(object, key);
                }
            }
        });
        if !spaces.is_empty() {
            for (local, source) in namespaces(&tree, src) {
                if spaces.contains(local) && resolve(files, f.path(), source).is_none() {
                    out.unplaced.extend(f.path().and_then(|p| stems(p, source)));
                }
            }
        }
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

/// Report `extra` uses of the lost `key` of `name`, called `shown`, in `f`.
fn report(
    f: &File,
    side: MergeSide,
    shown: &str,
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
            "`{shown}` was renamed or deleted by {}{spread}, but {} added {extra} use{} of it \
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
                let shown = format!("{}.{}", self.name, self.key);
                report(f, side, &shown, (self.name, self.key), spread, extra, out);
            }
        }
    }

    /// How often version `v` of each file uses the key; `None` if some file
    /// may do more with the object than read it.
    fn uses(&self, v: usize) -> Option<Vec<usize>> {
        // Whether each file an import names leads to the object.
        let mut leading: HashMap<usize, bool> = HashMap::new();
        let mut out = Vec::with_capacity(self.files.len());
        for (i, f) in self.files.iter().enumerate() {
            if !uses_ts(f.lang()) || !f.src(v).contains(self.name) {
                out.push(0);
                continue;
            }
            let (tree, src) = (&*f.tree(v)?, f.src(v));
            let mut leads_home = |source: &str| {
                resolve(self.files, f.path(), source).is_some_and(|at| {
                    *leading
                        .entry(at)
                        .or_insert_with(|| self.leads(at, 0, &mut HashSet::new()) == Leads::Home)
                })
            };
            let locals = if i == self.home {
                HashMap::from([(self.name, true)])
            } else {
                specifiers(tree, src)
                    .into_iter()
                    .filter(|s| s.name == self.name)
                    .map(|s| (s.local, leads_home(s.source)))
                    .collect()
            };
            let spaces = namespaces(tree, src)
                .into_iter()
                .filter(|&(_, source)| leads_home(source))
                .map(|(local, _)| local)
                .collect();
            out.push(self.scan(tree, src, &locals, &spaces, i == self.home, v)?);
        }
        Some(out)
    }

    /// Whether what the merge's `files[at]` exports under the object's name is
    /// the object, `depth` barrels behind an import. `seen` are the barrels
    /// already looked at.
    fn leads(&self, at: usize, depth: usize, seen: &mut HashSet<usize>) -> Leads {
        if at == self.home {
            let exported = self.files.get(at).is_some_and(|f| {
                f.tree(MERGED)
                    .is_some_and(|tree| exports(&tree, f.src(MERGED), self.name))
            });
            return if exported {
                Leads::Home
            } else {
                Leads::Elsewhere
            };
        }
        if depth >= MAX_BARRELS || !seen.insert(at) {
            return Leads::Unknown;
        }
        let from = |tree: &Tree, src| origin(tree, src, self.name);
        let Some(origin) = read(self.files, at, MERGED, from) else {
            return Leads::Elsewhere; // It has a syntax error.
        };
        let importer = self.files.get(at).and_then(File::path);
        let mut follow = |source: &str| {
            resolve(self.files, importer, source).map(|next| self.leads(next, depth + 1, seen))
        };
        match origin {
            Origin::Elsewhere => Leads::Elsewhere,
            Origin::From(source) => match follow(source) {
                Some(Leads::Home) => Leads::Home,
                _ => Leads::Elsewhere,
            },
            Origin::Stars(sources) => {
                let mut found = Leads::Unknown;
                for source in sources {
                    // A `*` of an unknown file can't export another object of
                    // this name: two of them are a compile error already.
                    match follow(source) {
                        Some(Leads::Elsewhere) => return Leads::Elsewhere,
                        Some(Leads::Home) => found = Leads::Home,
                        Some(Leads::Unknown) | None => {}
                    }
                }
                found
            }
        }
    }

    /// Uses of the key in version `v` of one file, where `locals` names the
    /// object, each with whether its uses count, and `spaces` the namespaces
    /// that have it. In the merge, uses through a namespace that may be another
    /// one are left out; in a side they count, as they may have been broken
    /// before. `None` to give up on the key.
    fn scan(
        &self,
        tree: &Tree,
        src: &str,
        locals: &HashMap<&str, bool>,
        spaces: &HashSet<&str>,
        home: bool,
        v: usize,
    ) -> Option<usize> {
        // Uses of a local name, and `m.K.b`.
        let (mut uses, mut space_uses) = (0, 0);
        let mut known = true;
        // Whether some `m` may be another one or is more than read, which makes
        // `space_uses` uncertain and nothing else.
        let mut loose = false;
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
                    loose |= spaces.contains(name) && !only_names_member(node, src);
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
                    if let Some(name) = text().filter(|_| class) {
                        known = !locals.contains_key(name);
                        loose |= spaces.contains(name);
                    }
                }
                "export_specifier" => {
                    known = node.child_by_field_name("alias").is_none()
                        || node_field(node, "name", src) != Some(self.name);
                }
                "pair_pattern" => known = node_field(node, "key", src) != Some(self.name),
                "member_expression" | "subscript_expression" => {
                    if member(node, src) != Some(self.name) {
                        return;
                    }
                    known = only_read(node, src);
                    if known
                        && object_name(node, src).is_some_and(|m| spaces.contains(m))
                        && !is_optional(node)
                        && self.is_use(node, src)
                    {
                        space_uses += 1;
                    }
                }
                _ => {}
            }
        });
        if loose && v == MERGED {
            space_uses = 0;
        }
        known.then_some(uses + space_uses)
    }

    /// Whether `object`, an identifier of the object or an `m.K`, has the key
    /// read off it in a way that needs the key.
    fn is_use(&self, object: Node, src: &str) -> bool {
        if let Some(pattern) = destructured(object) {
            return pattern_keys(pattern, src).is_some_and(|keys| keys.contains(&self.key));
        }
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
        // Not by its field: in `typeof m.K.b` the grammar also gives the outer
        // node the `property` of the inner one, first.
        "member_expression" => {
            let last = u32::try_from(node.child_count().checked_sub(1)?).ok()?;
            let property = node.child(last).filter(|n| {
                matches!(
                    n.kind(),
                    "property_identifier" | "private_property_identifier"
                )
            })?;
            src.get(property.byte_range())
        }
        "subscript_expression" => plain_string(node.child_by_field_name("index")?, src),
        _ => None,
    }
}

/// The identifier a member access reads from: `o` in `o.b` and `(o)['b']`.
fn object_name<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let object = unwrapped(node.child_by_field_name("object")?);
    (object.kind() == "identifier")
        .then(|| src.get(object.byte_range()))
        .flatten()
}

/// Whether identifier `node`, spelled like a namespace import, is that import
/// or has a member read off it by name, also in a type (`m.T`).
fn only_names_member(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, false) else {
        return false;
    };
    match parent.kind() {
        "namespace_import" | "nested_type_identifier" => true,
        "member_expression" | "subscript_expression" => {
            is_field(parent, "object", node) && member(parent, src).is_some()
        }
        _ => false,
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
/// written to, `typeof K` in a type, a copy `{ ...K }`, a listing of its keys
/// or values, or a declaration that takes known keys from it.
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
        "variable_declarator" => {
            destructured(node).is_some_and(|pattern| pattern_keys(pattern, src).is_some())
        }
        _ => false,
    }
}

/// The pattern of the declaration that destructures `object`: `{ b }` in
/// `const { b } = K`. `None` with a type annotation, which may allow a missing
/// key.
fn destructured(object: Node<'_>) -> Option<Node<'_>> {
    let (node, parent) = outermost(object, false);
    let declarator = parent.filter(|p| {
        p.kind() == "variable_declarator"
            && is_field(*p, "value", node)
            && p.child_by_field_name("type").is_none()
    })?;
    declarator
        .child_by_field_name("name")
        .filter(|n| n.kind() == "object_pattern")
}

/// The keys the object pattern `pattern` needs, so none that has a default.
/// `None` if it has more than plain names, defaults and a `...rest`.
fn pattern_keys<'a>(pattern: Node, src: &'a str) -> Option<Vec<&'a str>> {
    const NAME: &str = "shorthand_property_identifier_pattern";
    let mut keys = Vec::new();
    let mut c = pattern.walk();
    for entry in pattern.named_children(&mut c) {
        match entry.kind() {
            "comment" => {}
            NAME => {
                let key = src.get(entry.byte_range())?;
                if key.contains('\\') {
                    return None;
                }
                keys.push(key);
            }
            "object_assignment_pattern"
                if entry
                    .child_by_field_name("left")
                    .is_some_and(|left| left.kind() == NAME) => {}
            // A copy, like `{ ...K }`.
            "rest_pattern"
                if entry.named_child_count() == 1
                    && entry
                        .named_child(0)
                        .is_some_and(|n| n.kind() == "identifier") => {}
            _ => return None,
        }
    }
    Some(keys)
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

/// The local name and the source of each `import * as local from 'source'`.
fn namespaces<'a>(tree: &Tree, src: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for space in clause.named_children(&mut c) {
                if space.kind() != "namespace_import" {
                    continue;
                }
                let mut c = space.walk();
                let local = space
                    .named_children(&mut c)
                    .find(|n| n.kind() == "identifier")
                    .and_then(|n| src.get(n.byte_range()));
                out.extend(local.map(|local| (local, source)));
            }
        }
    }
    out
}

/// The most barrel files between an import and the object.
const MAX_BARRELS: usize = 8;

/// Where a file gets what it exports under some name.
enum Origin<'a> {
    /// From itself, under another name, or it is not clear.
    Elsewhere,
    /// Another file's export of the same name.
    From(&'a str),
    /// Not said: from one of these `export * from`, if at all.
    Stars(Vec<&'a str>),
}

/// The [`Origin`] of the export `name` of a file.
fn origin<'a>(tree: &Tree, src: &'a str, name: &str) -> Origin<'a> {
    // `export { "a" as "b" }` is allowed.
    let unquoted = |text: &'a str| text.trim_matches(['"', '\'']);
    let mut from = None;
    let mut stars = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "export_statement" {
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .map(|s| plain_string(s, src).unwrap_or_default());
        let mut c = statement.walk();
        for part in statement.children(&mut c) {
            match part.kind() {
                "*" => stars.extend(source),
                "namespace_export" => {
                    let space = part.named_child(0).and_then(|n| src.get(n.byte_range()));
                    if space.map(unquoted) == Some(name) {
                        return Origin::Elsewhere;
                    }
                }
                "export_clause" => {
                    let mut c = part.walk();
                    for spec in part.named_children(&mut c) {
                        let original = node_field(spec, "name", src).map(unquoted);
                        let exported = node_field(spec, "alias", src).map(unquoted);
                        if exported.or(original) != Some(name) {
                            continue;
                        }
                        if original != Some(name) {
                            return Origin::Elsewhere;
                        }
                        from = source.or_else(|| {
                            let imported = specifiers(tree, src);
                            let mut specs = imported.iter().filter(|s| s.local == name);
                            match (specs.next(), specs.next()) {
                                (Some(s), None) if s.name == name => Some(s.source),
                                _ => None,
                            }
                        });
                        if from.is_none() {
                            return Origin::Elsewhere;
                        }
                    }
                }
                _ if declares(part, src, name) => return Origin::Elsewhere,
                _ => {}
            }
        }
    }
    from.map_or(Origin::Stars(stars), Origin::From)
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
pub(super) fn stems(importer: &str, source: &str) -> Option<Vec<String>> {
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

/// The most keys a lookup may have; a longer one is not read.
const MAX_KEYS: usize = 8;

/// An indexed access type: `T['a']['b']` has root `T` and keys `a`, `b`.
struct Lookup<'a> {
    root: &'a str,
    keys: Vec<&'a str>,
    /// It is no error without the member: a `@ts-` comment turns that off, or
    /// a condition asks for the member first.
    ignored: bool,
}

/// A member that the interface or type alias `name` of `files[home]` lost.
struct LostMember<'a> {
    home: usize,
    name: &'a str,
    keys: Vec<&'a str>,
    exported: bool,
}

/// The lookups `root[keys]` of a lost member in the merge's `files[file]`.
struct Use<'a> {
    file: usize,
    root: &'a str,
    keys: &'a [&'a str],
    extra: usize,
    /// What the type is called: in this file, in its import, at its home.
    names: Vec<&'a str>,
}

/// What a type name refers to in a file.
#[derive(Clone, Copy)]
pub(super) enum Binding<'a> {
    /// A top-level interface or type alias of the file.
    Here,
    /// `import { imported as name } from 'source'`.
    Import { imported: &'a str, source: &'a str },
}

/// An interface or type alias declaration.
struct Decl<'t, 'a> {
    name: &'a str,
    node: Node<'t>,
    top: bool,
    exported: bool,
}

/// Whether `lang` has type declarations.
fn has_types(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// The most bytes of a file with types that only this check reads.
const MAX_TYPES_BYTES: usize = 4 * 1024 * 1024;

/// Lookups of a member that an interface or a type alias lost.
fn type_members<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    context: &Context<'a>,
    out: &mut Vec<Finding>,
) {
    // Each file's lookups in the merge, if some side doesn't have that text.
    let mut merged: Vec<(usize, Vec<Lookup>)> = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let text = f.src[MERGED];
        if [MergeSide::Ours, MergeSide::Theirs]
            .iter()
            .any(|s| f.src[s.version()] != text)
        {
            let mut found = file_lookups(f, MERGED).unwrap_or_default();
            found.retain(|l| !l.ignored && l.keys.last().is_some_and(|k| !INHERITED.contains(k)));
            if !found.is_empty() {
                merged.push((i, found));
            }
        }
    }
    if merged.is_empty() {
        return;
    }
    let large: Vec<FileAnalysis> = context
        .large
        .iter()
        .filter(|f| may_have_lost(f, &merged))
        .filter_map(types_only)
        .collect();
    // Without the merged texts of the files that are read here after all.
    let opaque: Vec<&str> = opaque
        .iter()
        .filter(|t| !large.iter().any(|f| std::ptr::eq(f.src[MERGED], **t)))
        .copied()
        .collect();
    let files: Vec<&FileAnalysis> = files.iter().chain(&large).collect();
    let (files, opaque) = (&files[..], &opaque[..]);
    let follower = context
        .repo
        .map(|repo| Follower::new(files, &context.changed, repo));
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let wanted: BTreeSet<&[&str]> = merged
            .iter()
            .filter(|(i, _)| files.get(*i).is_some_and(|f| f.src[MERGED] != f.src[x]))
            .flat_map(|(_, found)| found.iter().map(|l| l.keys.as_slice()))
            .collect();
        let mut lost: Vec<LostMember> = Vec::new();
        for home in 0..files.len() {
            lost.extend(lost_members(files, home, side, &wanted).unwrap_or_default());
        }
        lost.retain(|l| {
            l.keys.last().is_some_and(|key| {
                !opaque.iter().any(|t| mentions(t, key))
                    && !files.iter().any(|f| {
                        uses_ts(f.lang)
                            && [x, MERGED]
                                .iter()
                                .any(|&v| !f.tree_ok(v) && mentions(f.src[v], key))
                    })
            })
        });
        if lost.is_empty() {
            continue;
        }
        // Lookups the removing side has itself: the member is probably
        // still declared somewhere, or was broken before.
        let mut kept: HashSet<Vec<&str>> = HashSet::new();
        let mut known = true;
        for f in files {
            match file_lookups(f, x) {
                Some(found) => kept.extend(found.into_iter().map(|l| l.keys)),
                None => known = false,
            }
        }
        lost.retain(|l| known && !kept.contains(&l.keys));

        let mut uses: Vec<Use> = Vec::new();
        for (i, found) in &merged {
            uses.extend(
                lost_uses(files, *i, y, found, &lost, opaque, follower.as_ref())
                    .unwrap_or_default(),
            );
        }
        for f in files.iter().filter(|f| has_types(f.lang)) {
            drop_declared(f, &mut uses);
        }
        for u in uses {
            if let (Some(f), Some(key)) = (files.get(u.file), u.keys.last()) {
                let shown = u
                    .keys
                    .iter()
                    .fold(u.root.to_string(), |s, k| s + "['" + k + "']");
                report(
                    &File::Merge(f),
                    side,
                    &shown,
                    (u.root, key),
                    None,
                    u.extra,
                    out,
                );
            }
        }
    }
}

fn versions<'a>(f: &FileVersions<'a>) -> [&'a str; 4] {
    [f.base, f.ours, f.theirs, f.merged]
}

/// Whether a type in the large file `f` may have lost a member that one of the
/// lookups `found` names: a cheap test before it is parsed.
fn may_have_lost(f: &FileVersions, found: &[(usize, Vec<Lookup>)]) -> bool {
    let keys: HashSet<&str> = found
        .iter()
        .flat_map(|(_, found)| found)
        .filter_map(|l| l.keys.last().copied())
        .collect();
    versions(f).iter().all(|t| t.len() <= MAX_TYPES_BYTES)
        && keys
            .iter()
            .any(|key| mentions(f.base, key) && !mentions(f.merged, key))
}

/// The analysis of a TypeScript file that the other checks don't read: only its
/// texts and trees are known. `None` if a version has a syntax error.
fn types_only<'a>(f: &FileVersions<'a>) -> Option<FileAnalysis<'a>> {
    let lang = Language::from_path(Path::new(f.path)).filter(|l| has_types(*l))?;
    let src = versions(f);
    for (v, text) in src.iter().enumerate() {
        // One tree at a time: each takes many times its text.
        if !src[..v].contains(text) {
            parse_with_tree(lang, text).ok()?;
        }
    }
    Some(FileAnalysis {
        path: Some(f.path),
        lang,
        src,
        entities: Default::default(),
        defs: Default::default(),
        simple: Default::default(),
        refs: Default::default(),
        words: Default::default(),
        trees: Default::default(),
        reparse: true,
        errors: [false; 4],
        csharp: Default::default(),
    })
}

/// The lookups in version `v` of `f`; `None` if it can't be read.
fn file_lookups<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<Vec<Lookup<'a>>> {
    let src = f.src[v];
    if !has_types(f.lang) || !may_look_up(src) {
        return Some(Vec::new());
    }
    Some(lookups(&*f.tree(v)?, src))
}

/// Whether `src` has a `[` before a string, maybe on the next line or after a
/// comment: a cheap test that spares most files the walk.
fn may_look_up(src: &str) -> bool {
    src.split('[')
        .skip(1)
        .any(|after| after.trim_start().starts_with(['\'', '"', '/']))
}

/// Every indexed access type in `tree` with a plain name as its root and only
/// strings as keys. `T['a']['b']` is two: the inner `T['a']` counts as well.
fn lookups<'a>(tree: &Tree, src: &'a str) -> Vec<Lookup<'a>> {
    let unchecked = src.contains("@ts-nocheck");
    let mut out = Vec::new();
    walk(tree, |node| {
        if node.kind() == "lookup_type" {
            out.extend(lookup(node, src).map(|mut l| {
                l.ignored |= unchecked;
                l
            }));
        }
    });
    out
}

fn lookup<'a>(node: Node, src: &'a str) -> Option<Lookup<'a>> {
    let mut keys = Vec::new();
    let mut key_at = None;
    let mut at = node;
    while at.kind() == "lookup_type" {
        if keys.len() == MAX_KEYS {
            return None;
        }
        let mut c = at.walk();
        let mut parts = at.named_children(&mut c).filter(|n| n.kind() != "comment");
        let (object, index) = (parts.next()?, parts.next()?);
        if index.kind() != "literal_type" {
            return None;
        }
        keys.push(plain_string(index.named_child(0)?, src)?);
        key_at.get_or_insert(index.start_byte());
        at = object;
    }
    if at.kind() != "type_identifier" {
        return None;
    }
    let ignored = is_guarded(node, src, keys.first()?) || is_ignored(src.get(..key_at?)?);
    keys.reverse();
    Some(Lookup {
        root: src.get(at.byte_range())?,
        keys,
        ignored,
    })
}

/// Whether `node` is in the true branch of a `'key' extends .. ? .. : ..`.
fn is_guarded(mut node: Node, src: &str, key: &str) -> bool {
    while let Some(parent) = node.parent() {
        if parent.kind() == "conditional_type"
            && is_field(parent, "consequence", node)
            && parent
                .child_by_field_name("left")
                .filter(|left| left.kind() == "literal_type")
                .and_then(|left| plain_string(left.named_child(0)?, src))
                == Some(key)
        {
            return true;
        }
        node = parent;
    }
    false
}

/// Whether a `@ts-ignore` or `@ts-expect-error` covers the line that `before`
/// ends in: in the comments above it, blank lines aside.
fn is_ignored(before: &str) -> bool {
    let mut in_block = false;
    for line in before.rsplit('\n').skip(1) {
        if line.contains("@ts-ignore") || line.contains("@ts-expect-error") {
            return true;
        }
        let line = line.trim();
        // Read upwards, a block comment starts at its end.
        in_block |= line.ends_with("*/");
        if !(in_block || line.is_empty() || line.starts_with("//")) {
            return false;
        }
        in_block &= !line.contains("/*");
    }
    false
}

/// The members at the paths `wanted` that `side` removed from the top-level
/// declarations of `files[home]`, and that the merge lacks as well.
fn lost_members<'a>(
    files: &[&FileAnalysis<'a>],
    home: usize,
    side: MergeSide,
    wanted: &BTreeSet<&[&'a str]>,
) -> Option<Vec<LostMember<'a>>> {
    let f = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    if !has_types(f.lang)
        || f.src[x] == f.src[BASE]
        || f.src[MERGED] == f.src[BASE]
        || ![BASE, x, y, MERGED].iter().all(|&v| f.tree_ok(v))
    {
        return None;
    }
    let mut lost: Vec<LostMember> = Vec::new();
    {
        let (tree, src) = (&*f.tree(BASE)?, f.src[BASE]);
        let decls = declarations(tree, src);
        // By first key, so that many lookups don't each visit every type.
        let mut by_key: HashMap<&str, Vec<&Decl>> = HashMap::new();
        for d in decls.iter().filter(|d| d.top) {
            let Some(body) = body(d.node) else {
                continue;
            };
            let mut c = body.walk();
            for entry in body.named_children(&mut c) {
                if let Some(name) = entry_name(entry, src) {
                    by_key.entry(name).or_default().push(d);
                }
            }
        }
        let mut members = Members::default();
        for keys in wanted {
            for d in keys
                .first()
                .and_then(|k| by_key.get(k))
                .into_iter()
                .flatten()
            {
                if members.has(d.node, src, keys) == Some(true) {
                    lost.push(LostMember {
                        home,
                        name: d.name,
                        keys: keys.to_vec(),
                        exported: false,
                    });
                }
            }
        }
    }
    // Whether the merge exports it with `export { T }`.
    let mut by_clause: HashMap<&str, bool> = HashMap::new();
    for (v, there) in [(BASE, true), (x, false), (y, true), (MERGED, false)] {
        if lost.is_empty() {
            break;
        }
        let (tree, src) = (&*f.tree(v)?, f.src[v]);
        // By name; `None` for one declared twice.
        let mut decls: HashMap<&str, Option<Decl>> = HashMap::new();
        for d in declarations(tree, src) {
            decls
                .entry(d.name)
                .and_modify(|e| *e = None)
                .or_insert(Some(d));
        }
        let mut members = Members::default();
        lost.retain_mut(|l| {
            let Some(Some(d)) = decls.get(l.name) else {
                return false;
            };
            l.exported = d.exported;
            d.top && members.has(d.node, src, &l.keys) == Some(there)
        });
        if v == MERGED {
            // A class or an import of the same name may add members.
            let names: HashSet<&str> = lost.iter().map(|l| l.name).collect();
            let sole: HashMap<&str, bool> = names
                .into_iter()
                .filter(|n| matches!(binding(tree, src, n), Some(Binding::Here)))
                .map(|n| (n, exports(tree, src, n)))
                .collect();
            lost.retain(|l| sole.contains_key(l.name));
            by_clause = sole;
        }
    }
    for l in &mut lost {
        l.exported |= by_clause.get(l.name) == Some(&true);
    }
    Some(lost)
}

/// Those of `found`, the lookups in the merge's `files[user]`, that are of one
/// of the `lost` members and that version `y` has too.
fn lost_uses<'u, 'a: 'u>(
    files: &[&FileAnalysis<'a>],
    user: usize,
    y: usize,
    found: &'u [Lookup<'a>],
    lost: &[LostMember<'a>],
    opaque: &[&str],
    follower: Option<&Follower>,
) -> Option<Vec<Use<'u>>> {
    let f = files.get(user)?;
    let mut homes: HashMap<&[&str], Vec<&LostMember>> = HashMap::new();
    for l in lost {
        homes.entry(&l.keys).or_default().push(l);
    }
    // By root, so that each is bound once.
    let mut counts: BTreeMap<&str, BTreeMap<&[&str], usize>> = BTreeMap::new();
    for l in found {
        if homes.contains_key(l.keys.as_slice())
            && l.keys.last().is_some_and(|k| mentions(f.src[y], k))
        {
            *counts
                .entry(l.root)
                .or_default()
                .entry(&l.keys)
                .or_insert(0) += 1;
        }
    }
    let mut out = Vec::new();
    if counts.is_empty() {
        return Some(out);
    }
    let bound: Vec<_> = {
        // Dropped before the barrels are parsed.
        let tree = f.tree(MERGED)?;
        counts
            .into_iter()
            .filter_map(|(root, counts)| Some((root, counts, binding(&tree, f.src[MERGED], root)?)))
            .collect()
    };
    for (root, counts, binding) in bound {
        let mut names = vec![root];
        // The file a relative import names.
        let mut target = None;
        if let Binding::Import { imported, source } = binding {
            names.push(imported);
            if source.starts_with('.') {
                target = only_target(files, f.path, source);
                if target.is_none() && follower.is_none() {
                    continue;
                }
            }
        }
        // Where the merged tree says that the import leads, by the home and the
        // name there; asked once, and only if nothing else knows.
        let mut led: Option<Option<(usize, String)>> = None;
        let mut led_to = |l: &LostMember| {
            let Binding::Import { imported, source } = binding else {
                return false;
            };
            let found = led.get_or_insert_with(|| {
                let is_home = |home: usize, name: &str| {
                    lost.iter()
                        .any(|l| l.exported && l.home == home && l.name == name)
                };
                follower?.follow(f.path?, (imported, source), &is_home)
            });
            matches!(found, Some((home, name)) if *home == l.home && name == l.name)
        };
        // Whether a package or alias import is the type of a file: the same for
        // all its members.
        let mut leads: HashMap<(usize, &str), bool> = HashMap::new();
        for (keys, extra) in counts {
            let home = homes
                .get(keys)
                .into_iter()
                .flatten()
                .find(|l| match binding {
                    Binding::Here => l.home == user && l.name == root,
                    Binding::Import { imported, .. } if target.is_some() => {
                        l.exported && target == Some(l.home) && l.name == imported
                    }
                    Binding::Import { source, .. } if source.starts_with('.') => led_to(l),
                    Binding::Import { imported, source } => {
                        keys.len() >= 2
                            && l.exported
                            && imported != "default"
                            && *leads.entry((l.home, l.name)).or_insert_with(|| {
                                leads_to(files, f.path, (imported, source), l, opaque)
                                    .unwrap_or(false)
                            })
                            || led_to(l)
                    }
                });
            if let Some(home) = home {
                let mut names = names.clone();
                names.push(home.name);
                out.push(Use {
                    file: user,
                    root,
                    keys,
                    extra,
                    names,
                });
            }
        }
    }
    Some(out)
}

/// The one file of the merge that the relative import `source` in the file at
/// `importer` names.
fn only_target(files: &[&FileAnalysis], importer: Option<&str>, source: &str) -> Option<usize> {
    let mut found = files.iter().enumerate().filter(|(_, g)| {
        let path = g.path.map(without_d);
        uses_ts(g.lang) && resolves_to(importer, source, path.as_deref()) == Some(true)
    });
    match (found.next(), found.next()) {
        (Some((home, _)), None) => Some(home),
        _ => None,
    }
}

/// Drop the `uses` whose member a type in the merge's `f` has or may have: one
/// of the same name, or with two keys or more any type.
fn drop_declared(f: &FileAnalysis, uses: &mut Vec<Use>) {
    let src = f.src[MERGED];
    let concerns = |u: &Use| {
        u.keys
            .last()
            .into_iter()
            .chain(&u.names)
            .any(|n| src.contains(n))
    };
    if !uses.iter().any(concerns) {
        return;
    }
    let Some(tree) = f.tree(MERGED) else {
        uses.clear();
        return;
    };
    let mut members = Members::default();
    for d in declarations(&tree, src) {
        uses.retain(|u| {
            let same = u.names.contains(&d.name);
            if !same && u.keys.len() < 2 {
                return true;
            }
            match members.has(d.node, src, u.keys) {
                Some(there) => !there,
                None => !same,
            }
        });
    }
}

/// Every interface and type alias in `tree`, at any depth.
fn declarations<'t, 'a>(tree: &'t Tree, src: &'a str) -> Vec<Decl<'t, 'a>> {
    let mut out = Vec::new();
    walk(tree, |node| {
        if !is_type_declaration(node) {
            return;
        }
        if let Some(name) = node_field(node, "name", src) {
            let (top, exported) = placement(node);
            out.push(Decl {
                name,
                node,
                top,
                exported,
            });
        }
    });
    out
}

fn is_type_declaration(node: Node) -> bool {
    matches!(
        node.kind(),
        "interface_declaration" | "type_alias_declaration"
    )
}

/// Whether a declaration is at the top level of its file, and whether it is
/// exported there under its own name.
fn placement(node: Node) -> (bool, bool) {
    let mut exported = false;
    let mut at = node.parent();
    while let Some(p) = at {
        match p.kind() {
            "program" => return (true, exported),
            "export_statement" => {
                let mut c = p.walk();
                let default = p.children(&mut c).any(|n| n.kind() == "default");
                exported = !default;
            }
            "ambient_declaration" => {}
            _ => break,
        }
        at = p.parent();
    }
    (false, false)
}

/// The braces of an interface or of a type alias for an object type; `None`
/// if the type may have members from elsewhere.
fn body(decl: Node) -> Option<Node> {
    if decl.kind() == "type_alias_declaration" {
        return decl
            .child_by_field_name("value")
            .filter(|v| v.kind() == "object_type");
    }
    let mut c = decl.walk();
    let extends = decl
        .named_children(&mut c)
        .any(|n| n.kind() == "extends_type_clause");
    if extends {
        return None;
    }
    decl.child_by_field_name("body")
}

/// The name of a property or method in an object type; `None` for any other
/// entry, or a name that can't be read.
fn entry_name<'a>(entry: Node, src: &'a str) -> Option<&'a str> {
    if !matches!(entry.kind(), "property_signature" | "method_signature") {
        return None;
    }
    let name = entry.child_by_field_name("name")?;
    match name.kind() {
        "property_identifier" => src.get(name.byte_range()).filter(|n| !n.contains('\\')),
        "string" => plain_string(name, src),
        _ => None,
    }
}

/// The entries of an object type by name, `None` for a name it has twice.
type Entries<'t, 'a> = HashMap<&'a str, Option<Node<'t>>>;

/// The entries of the object types of one tree, each read once: generated types
/// have thousands. `None` for one with an entry that can't be read.
#[derive(Default)]
struct Members<'t, 'a>(HashMap<usize, Option<Entries<'t, 'a>>>);

impl<'t, 'a> Members<'t, 'a> {
    /// Whether the interface or type alias `decl` has a member at the path
    /// `keys`; `None` if that is not certain.
    fn has(&mut self, decl: Node<'t>, src: &'a str, keys: &[&str]) -> Option<bool> {
        let mut at = body(decl)?;
        let (last, path) = keys.split_last()?;
        for key in path {
            let annotation = self.entry(at, src, key)??.child_by_field_name("type")?;
            let mut c = annotation.walk();
            let value = annotation
                .named_children(&mut c)
                .find(|n| n.kind() != "comment");
            at = value.filter(|v| v.kind() == "object_type")?;
        }
        Some(self.entry(at, src, last)?.is_some())
    }

    /// The entry `key` of the object type `body`, if it has one; `None` if
    /// that is not certain.
    fn entry(&mut self, body: Node<'t>, src: &'a str, key: &str) -> Option<Option<Node<'t>>> {
        let entries = self
            .0
            .entry(body.id())
            .or_insert_with(|| entries(body, src))
            .as_ref()?;
        match entries.get(key) {
            Some(None) => None,
            Some(&found) => Some(found),
            None => Some(None),
        }
    }
}

fn entries<'t, 'a>(body: Node<'t>, src: &'a str) -> Option<Entries<'t, 'a>> {
    let mut out = Entries::new();
    let mut c = body.walk();
    for entry in body.named_children(&mut c) {
        if entry.kind() != "comment" {
            out.entry(entry_name(entry, src)?)
                .and_modify(|e| *e = None)
                .or_insert(Some(entry));
        }
    }
    Some(out)
}

/// What the type `name` is in a file; `None` if nothing there binds it, more
/// than one thing does (a type parameter may shadow it), or something else
/// than [`Binding`] has.
pub(super) fn binding<'a>(tree: &Tree, src: &'a str, name: &str) -> Option<Binding<'a>> {
    let mut count = 0;
    let mut sole = None;
    walk(tree, |node| {
        let first = |kind: &str| {
            node.named_child(0)
                .filter(|n| n.kind() == kind)
                .and_then(|n| src.get(n.byte_range()))
        };
        let bound = match node.kind() {
            "interface_declaration"
            | "type_alias_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "enum_declaration"
            | "internal_module"
            | "module"
            | "type_parameter"
            | "mapped_type_clause" => node_field(node, "name", src),
            "infer_type" => first("type_identifier"),
            "import_specifier" => {
                node_field(node, "alias", src).or_else(|| node_field(node, "name", src))
            }
            "import_clause" | "namespace_import" | "import_alias" | "import_require_clause" => {
                first("identifier")
            }
            _ => None,
        };
        if bound != Some(name) {
            return;
        }
        count += 1;
        sole = if is_type_declaration(node) {
            placement(node).0.then_some(Binding::Here)
        } else if node.kind() == "import_specifier" {
            import_of(node, src)
        } else {
            None
        };
    });
    sole.filter(|_| count == 1)
}

/// The name an `import_specifier` imports, and the module it comes from.
fn import_of<'a>(spec: Node, src: &'a str) -> Option<Binding<'a>> {
    let mut statement = spec.parent()?;
    while statement.kind() != "import_statement" {
        statement = statement.parent()?;
    }
    Some(Binding::Import {
        imported: node_field(spec, "name", src)?,
        source: plain_string(statement.child_by_field_name("source")?, src)?,
    })
}

/// `path` with `.d.ts` as `.ts`: imports name a declaration file without it.
fn without_d(path: &str) -> String {
    match path.rsplit_once('.') {
        Some((rest, ext @ ("ts" | "mts" | "cts"))) => {
            format!("{}.{ext}", rest.strip_suffix(".d").unwrap_or(rest))
        }
        _ => path.to_string(),
    }
}

/// Folders that hold the packages of a monorepo.
const WORKSPACES: [&str; 5] = ["apps", "packages", "libs", "examples", "projects"];

/// Whether `imported`, imported from the package or path alias `source` by the
/// file at `importer`, is the type that lost the member, as far as the paths,
/// the names and the barrels of the merge can tell.
fn leads_to(
    files: &[&FileAnalysis],
    importer: Option<&str>,
    (imported, source): (&str, &str),
    lost: &LostMember,
    opaque: &[&str],
) -> Option<bool> {
    if opaque.iter().any(|t| mentions(t, imported)) {
        return None; // It may be a barrel.
    }
    let importer: Vec<&str> = importer?.split('/').collect();
    let home = without_d(files.get(lost.home)?.path?);
    let home: Vec<&str> = stem(&home).split('/').collect();
    // `@/types/db`, `~/types/db`, `#types/db`; but `@acme/db` is a package.
    let alias = source
        .strip_prefix("@/")
        .or_else(|| source.strip_prefix(['~', '#']))
        .map(|rest| rest.strip_prefix('/').unwrap_or(rest));
    let wanted: Vec<&str> = match alias {
        Some(rest) => stem(rest).split('/').collect(),
        None => source
            .split('/')
            .skip(usize::from(source.starts_with('@')))
            .collect(),
    };
    if wanted.is_empty() {
        return None;
    }
    let mut found = false;
    for (at, window) in home.windows(wanted.len()).enumerate() {
        if window != wanted {
            continue;
        }
        let (above, inside) = home.split_at(at);
        let is_near = if alias.is_some() {
            // From the root of a monorepo, each app has its own alias.
            importer
                .strip_prefix(above)
                .and_then(|rest| rest.first())
                .is_some_and(|first| !WORKSPACES.contains(first))
        } else {
            // A package is a folder, not a file.
            inside.len() > 1
                && above.split_last().is_some_and(|(folder, root)| {
                    WORKSPACES.contains(folder) && importer.starts_with(root)
                })
        };
        if !is_near {
            continue;
        }
        let rest = inside.get(wanted.len()..)?;
        let target = [above, window].concat().join("/");
        let leads = if matches!(rest, [] | ["index"]) {
            imported == lost.name && is_only_file(files, &target, lost.home)
        } else {
            barrels_lead(files, &target, imported, home.last()?, lost)
        };
        if !leads {
            return None;
        }
        found = true;
    }
    Some(found)
}

/// Whether no file of the merge but `files[home]` is what an import of the
/// path `target` can name.
fn is_only_file(files: &[&FileAnalysis], target: &str, home: usize) -> bool {
    !files.iter().enumerate().any(|(i, f)| {
        i != home
            && f.path
                .map(without_d)
                .is_some_and(|p| matches!(stem(&p).strip_prefix(target), Some("" | "/index")))
    })
}

/// Whether the barrel of the folder `folder` exports the `lost` type of the
/// file called `file` as `imported`. If the merge has the barrel, it must say
/// so; if not, only a name that joins both is proof.
fn barrels_lead(
    files: &[&FileAnalysis],
    folder: &str,
    imported: &str,
    file: &str,
    lost: &LostMember,
) -> bool {
    let mut entries = Vec::new();
    let mut others = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let Some(path) = f.path.map(without_d) else {
            continue;
        };
        if i == lost.home || !uses_ts(f.lang) {
            continue;
        }
        match stem(&path).strip_prefix(folder) {
            Some("" | "/index" | "/src/index") => entries.push(f),
            Some(rest) if rest.starts_with('/') && mentions(f.src[MERGED], imported) => {
                others.push(f);
            }
            _ => {}
        }
    }
    if entries.is_empty() && !joins(imported, file, lost.name) {
        return false;
    }
    entries
        .iter()
        .all(|f| barrel_leads(files, f, imported, lost) == Leads::Home)
        // The package's entry may be one of these.
        && others
            .iter()
            .all(|f| barrel_leads(files, f, imported, lost) != Leads::Elsewhere)
}

/// Where a name that a file exports, maybe a barrel, comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leads {
    /// The type or object that lost the member.
    Home,
    /// Something else, or it can't be read.
    Elsewhere,
    /// The file doesn't export the name itself; a `*` of it may. Also a file
    /// that is part of a cycle or behind too many others.
    Unknown,
}

/// What the merge's `barrel` exports as `imported`. Other barrels it
/// re-exports from are not followed.
fn barrel_leads(
    files: &[&FileAnalysis],
    barrel: &FileAnalysis,
    imported: &str,
    lost: &LostMember,
) -> Leads {
    let src = barrel.src[MERGED];
    let Some(tree) = barrel.tree(MERGED).filter(|_| barrel.tree_ok(MERGED)) else {
        return Leads::Elsewhere;
    };
    let is_home = |source: &str| only_target(files, barrel.path, source) == Some(lost.home);
    match export(&tree, src, imported) {
        Export::From { name, source } if name == lost.name && is_home(source) => Leads::Home,
        Export::Unclear | Export::From { .. } => Leads::Elsewhere,
        Export::Stars(stars) => match stars[..] {
            [source] if imported == lost.name && is_home(source) => Leads::Home,
            _ => Leads::Unknown,
        },
    }
}

/// Whether the statement or declaration `node` declares `name`, as a type or
/// as anything else.
pub(super) fn declares(mut node: Node, src: &str, name: &str) -> bool {
    // `declare ..`, and `namespace N {}`, which is an expression.
    while matches!(node.kind(), "ambient_declaration" | "expression_statement") {
        let mut c = node.walk();
        let inner = node.named_children(&mut c).find(|n| n.kind() != "comment");
        match inner {
            Some(inner) => node = inner,
            None => return false,
        }
    }
    match node.kind() {
        "lexical_declaration" | "variable_declaration" => {
            let mut c = node.walk();
            let found = node
                .named_children(&mut c)
                .any(|d| node_field(d, "name", src).is_some_and(|n| mentions(n, name)));
            found
        }
        "import_alias" => node.named_child(0).and_then(|n| src.get(n.byte_range())) == Some(name),
        _ => node_field(node, "name", src) == Some(name),
    }
}

/// Whether `imported` is `file` and `name` in one word: `apiV1Components` for
/// `components` of `api-v1`.
fn joins(imported: &str, file: &str, name: &str) -> bool {
    let plain = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    plain(imported) == plain(file) + &plain(name)
}
