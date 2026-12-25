//! A Java class one side moved to another package, and a use of it at its old
//! place the other side adds: one side turns `p.K` into `q.K`, the other adds
//! `import p.K`, the full name `p.K`, a bare `K` in a file of package `p`, or
//! `p.K.In`, a type nested in `K`, as an import or a type. The edits are in
//! different files, so the merge is clean, and the result doesn't compile. It
//! is reported as a [`FindingKind::BrokenReference`]
//! ([`super::broken_references`] can't see it: the merge still defines `K`),
//! once for each file and class.
//!
//! # What counts
//!
//! A top-level class, interface, enum, record or annotation type moved when
//! base and the other side declare it in `p`, neither the moving side nor the
//! merge does, and it has exactly one new package there.
//!
//! An import counts when the other side added it to the file and the merge
//! kept it: `import p.K`, `import static p.K.*`, or `import static p.K.m`
//! where `m` is a static member written in `K` itself, before and after the
//! move. So does `import p.K.In`, where `In` is a nested type as below.
//! `import p.*` is never reported.
//!
//! A name counts when the other side has more uses of it in the file than base
//! and the merge kept one: `p.K` as a type (`new p.K()`, `@p.K`) or before a
//! member (`p.K.run()`, `p.K::new`), and `K` in the same places when the file
//! is in package `p` on that side and in the merge.
//!
//! The full name of a nested type, `p.K.In`, counts in the same way where it is
//! a type (`new p.K.In()`, `List<p.K.In>`, `@p.K.In`). `In` must be a type
//! written in `K` itself, before and after the move, that is not `private`;
//! for a user in another package it was public, and so was `K`. An inherited
//! `In` is not looked for.
//!
//! Anything uncertain reports nothing:
//!
//! - a Java file that mentions `K` has a syntax error, declares `K` in a
//!   package that can't be read, or could not be analyzed at all, or a file in
//!   another language mentions `K` (Kotlin can declare it);
//! - a file the merge did not change is named like `K` and declares `p.K`, in
//!   whatever source tree, or can't be read well enough to tell;
//! - the repository's files can't be listed, or there is no repository
//!   ([`super::check_merge`]);
//! - the moving side itself still imports `p.K`, or for a name still uses it in
//!   that form (`p.K.In` is one of `p.K`): it was broken already, or a file the
//!   merge doesn't show declares the class;
//! - the use is in another source tree than the class was, unless it is a
//!   test of the same module (`src/test/java` and `src/main/java`): that tree
//!   may see another `p.K`.
//!
//! A bare `K` may also mean something else, so it reports nothing when
//!
//! - the file has a wildcard import, an import that ends in `K`, or a nested or
//!   local type or a type parameter `K`;
//! - the use is in the body of a type with a supertype, or of an anonymous
//!   class: it may inherit a type `K`;
//! - `K.run()` may use a variable: the file has one of that name;
//! - `java.lang` has a public type `K`, which the merge would use.
//!
//! In `p.K` and `p.K.In`, `p` may be a variable or a class. It reports nothing
//! when
//!
//! - the first name of `p` starts with an uppercase letter, or the file
//!   imports it, declares a type or type parameter of that name, or uses it
//!   where a variable may be;
//! - for `p.K.run()` or a cast to `p.K.In`, the file has a static wildcard
//!   import, or the use is in the body of a type that may inherit a field `p`;
//! - another file of the merge declares a type of that name, or an unchanged
//!   file is named like one.
//!
//! # Known limits
//!
//! Of the unchanged files, only those named like the class are looked at
//! (`K.java`, `K.kt`, `K.scala`, `K.groovy`): a Kotlin, Scala or Groovy file
//! with another name that declares `p.K` is not found, nor is a Java file with
//! another name that declares a package-private `p.K` in another source tree.
//!
//! Still missed: a nested type through the bare name (`K.In` as a type), one
//! nested deeper (`p.K.In.Deep`), one `K` inherits, `import p.K.*`, and a
//! static import of a nested type or through one (`import static p.K.In`); and
//! the bare names left out above: in a file with a wildcard import, in a type
//! with a supertype, or of a class named like one of `java.lang`.
//!
//! # Cost
//!
//! Only the entities of the Java files a side changed are read, unless a class
//! left one package for another. Then the text of the files the other side
//! changed is searched for the names of such classes. Trees are read only for
//! files where that side changed the imports and names such a class in them, or
//! names it more often than base in the rest of the text, and once there is
//! such a new name to report, for the moving side's files that mention the
//! class, and for a nested type, those that declare it. The repository is
//! listed once, and read at most once, only when there is something to report.

use super::{
    analyze, mentions, strip_dup_suffix, walk, FileAnalysis, FileVersions, Finding, FindingKind,
    MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// The extensions of the languages that can declare a class Java imports.
const JVM_EXTENSIONS: [&str; 4] = ["java", "kt", "scala", "groovy"];

/// The public types of `java.lang`, which a bare name means when its package
/// has no such class, those of older and newer Java releases included.
/// `EnumDesc` is one every enum inherits.
#[rustfmt::skip]
const JAVA_LANG: &[&str] = &[
    "AbstractMethodError", "Appendable", "ArithmeticException", "ArrayIndexOutOfBoundsException",
    "ArrayStoreException", "AssertionError", "AutoCloseable", "Boolean", "BootstrapMethodError",
    "Byte", "CharSequence", "Character", "Class", "ClassCastException", "ClassCircularityError",
    "ClassFormatError", "ClassLoader", "ClassNotFoundException", "ClassValue",
    "CloneNotSupportedException", "Cloneable", "Comparable", "Compiler", "Deprecated", "Double",
    "Enum", "EnumConstantNotPresentException", "EnumDesc", "Error", "Exception",
    "ExceptionInInitializerError", "Float", "FunctionalInterface", "IO", "IllegalAccessError",
    "IllegalAccessException", "IllegalArgumentException", "IllegalCallerException",
    "IllegalMonitorStateException", "IllegalStateException", "IllegalThreadStateException",
    "IncompatibleClassChangeError", "IndexOutOfBoundsException", "InheritableThreadLocal",
    "InstantiationError", "InstantiationException", "Integer", "InternalError",
    "InterruptedException", "Iterable", "LayerInstantiationException", "LazyConstant",
    "LinkageError", "Long", "MatchException", "Math", "Module", "ModuleLayer",
    "NegativeArraySizeException", "NoClassDefFoundError", "NoSuchFieldError",
    "NoSuchFieldException", "NoSuchMethodError", "NoSuchMethodException", "NullPointerException",
    "Number", "NumberFormatException", "Object", "OutOfMemoryError", "Override", "Package",
    "Process", "ProcessBuilder", "ProcessHandle", "Readable", "Record",
    "ReflectiveOperationException", "Runnable", "Runtime", "RuntimeException", "RuntimePermission",
    "SafeVarargs", "ScopedValue", "SecurityException", "SecurityManager", "Short", "StableValue",
    "StackOverflowError", "StackTraceElement", "StackWalker", "StrictMath", "String",
    "StringBuffer", "StringBuilder", "StringIndexOutOfBoundsException", "StringTemplate",
    "SuppressWarnings", "System", "Thread", "ThreadDeath", "ThreadGroup", "ThreadLocal",
    "Throwable", "TypeNotPresentException", "UnknownError", "UnsatisfiedLinkError",
    "UnsupportedClassVersionError", "UnsupportedOperationException", "VerifyError",
    "VirtualMachineError", "Void", "WrongThreadException",
];

/// Run this check over the analyzed files. `versions` are all files of the
/// merge; `repo` has the ones it did not change. Without it nothing is
/// reported, as one of those may still declare the class.
pub(super) fn moved_classes(
    versions: &[FileVersions],
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let Some(repo) = repo else {
        return;
    };
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang.name() == "java" && f.path.is_some())
        .collect();
    if files.len() < 2 {
        return;
    }
    let sides = [MergeSide::Ours, MergeSide::Theirs].map(|side| (side, moved(&files, side)));
    let mut broken: Vec<Broken> = Vec::new();
    for (side, moves) in &sides {
        if moves.is_empty() {
            continue;
        }
        let merge = Merge {
            files: &files,
            opaque,
            side: *side,
        };
        // Whether a move is certain, once a use asks for it.
        let mut certain: HashMap<(&str, &str), bool> = HashMap::new();
        // The forms that surely mean the moved class, once a new name asks.
        let mut clear: HashMap<(&str, &str), Forms> = HashMap::new();
        for f in &files {
            for (mv, import) in merge.added(f, moves).unwrap_or_default() {
                let sure = *certain
                    .entry((&mv.from, mv.name))
                    .or_insert_with(|| merge.is_certain(mv));
                if sure && merge.breaks(f, mv, &import) == Some(true) {
                    broken.push(Broken {
                        file: f,
                        side: *side,
                        mv,
                        what: Use::Import(import),
                    });
                }
            }
            for mv in moves.values().flatten() {
                let imported = |b: &Broken| b.file.path == f.path && b.mv == mv;
                if broken.iter().any(imported) {
                    continue;
                }
                let added = merge.added_names(f, mv).unwrap_or_default();
                if !(added.forms.any() || !added.nested.is_empty())
                    || merge.seen_from(f, mv).map_or(true, |old| old.is_empty())
                {
                    continue;
                }
                let key = (mv.from.as_str(), mv.name);
                if !*certain.entry(key).or_insert_with(|| merge.is_certain(mv)) {
                    continue;
                }
                let clear = clear.entry(key).or_insert_with(|| merge.clear_forms(mv));
                let moved_along = |inner: &&str| merge.has_nested(f, mv, inner) == Some(true);
                // One finding is enough, so `K` is read only without a full name.
                let full = added.forms.full && clear.full;
                let nested = if clear.full && !full {
                    added.nested.into_iter().find(moved_along)
                } else {
                    None
                };
                let uses = [
                    full.then_some(Use::Full),
                    nested.map(|inner| Use::Nested(inner.to_string())),
                    (added.forms.bare && clear.bare).then_some(Use::Bare),
                ];
                broken.extend(uses.into_iter().flatten().map(|what| Broken {
                    file: f,
                    side: *side,
                    mv,
                    what,
                }));
            }
        }
    }
    let Some(first) = broken.first() else {
        return;
    };
    let Some(unchanged) = Unchanged::read(first.file.lang, versions, repo, &broken) else {
        return;
    };
    // Whether an unchanged file may still declare a class, read once for each.
    let mut remains: HashMap<(&str, &str), bool> = HashMap::new();
    for b in &broken {
        let still_there = *remains
            .entry((&b.mv.from, b.mv.name))
            .or_insert_with(|| unchanged.may_declare(b.mv));
        let hidden = b.what.has_package() && unchanged.has_file_named(b.mv.root());
        if !still_there && !hidden {
            report(b, out);
        }
    }
}

/// A use the merge breaks, unless an unchanged file declares the class.
struct Broken<'b, 'a> {
    file: &'b FileAnalysis<'a>,
    /// The side that moved the class.
    side: MergeSide,
    mv: &'b Move<'b>,
    what: Use,
}

/// How the other side uses the class at its old place.
enum Use {
    Import(Import),
    /// `p.K`
    Full,
    /// `p.K.In` as a type, with the name of the nested type.
    Nested(String),
    /// `K`, in package `p`.
    Bare,
}

impl Use {
    /// Whether it is a name in the code that starts with the package, which a
    /// type of that name would hide.
    fn has_package(&self) -> bool {
        matches!(self, Use::Full | Use::Nested(_))
    }
}

/// An answer for each of the two forms of a name, `p.K` and `K`.
#[derive(Debug, Clone, Copy, Default)]
struct Forms {
    full: bool,
    bare: bool,
}

impl Forms {
    fn any(self) -> bool {
        self.full || self.bare
    }
}

/// The uses of a class the other side added to a file.
#[derive(Debug, Default)]
struct Added<'a> {
    forms: Forms,
    /// The names after `p.K.` in types, such as `In`.
    nested: Vec<&'a str>,
}

/// The files the merge did not change that are named like a moved class: a
/// public class `K`, the only kind another package can import, is in a
/// `K.java`.
struct Unchanged {
    lang: Language,
    /// Each path and its text, `None` if it can't be read.
    files: Vec<(String, Option<String>)>,
    /// The files named like the first part of a package used in a full name.
    roots: Vec<String>,
}

impl Unchanged {
    /// One listing of the repository, and one read if it has such files.
    /// `None` if they can't be listed, or the read doesn't answer for each.
    fn read(
        lang: Language,
        versions: &[FileVersions],
        repo: &dyn RepoFiles,
        broken: &[Broken],
    ) -> Option<Self> {
        let classes: BTreeSet<&str> = broken.iter().map(|b| b.mv.name).collect();
        let full = broken.iter().filter(|b| b.what.has_package());
        let roots: BTreeSet<&str> = full.map(|b| b.mv.root()).collect();
        let names: Vec<String> = classes
            .union(&roots)
            .flat_map(|class| JVM_EXTENSIONS.map(|ext| format!("{class}.{ext}")))
            .collect();
        // The listed tree may be older than the merge, and so still have the
        // file that declared the class.
        let in_merge: HashSet<&str> = versions.iter().map(|f| f.path).collect();
        let mut paths = repo.files_named(&names)?;
        paths.retain(|p| !in_merge.contains(p.as_str()));
        let of = |names: &BTreeSet<&str>, path: &str| names.contains(stem(path));
        let roots = paths.iter().filter(|p| of(&roots, p)).cloned().collect();
        paths.retain(|p| of(&classes, p));
        let texts = if paths.is_empty() {
            Vec::new()
        } else {
            repo.read(&paths)
        };
        (texts.len() == paths.len()).then(|| Unchanged {
            lang,
            files: paths.into_iter().zip(texts).collect(),
            roots,
        })
    }

    /// Whether one of the files may declare a public type `root`, which would
    /// hide the package of that name.
    fn has_file_named(&self, root: &str) -> bool {
        self.roots.iter().any(|path| stem(path) == root)
    }

    /// Whether one of the files declares the class at its old place, or can't
    /// be read well enough to tell.
    fn may_declare(&self, mv: &Move) -> bool {
        self.files.iter().any(|(path, text)| {
            let file = path.rsplit('/').next().unwrap_or(path);
            let Some((stem, ext)) = file.rsplit_once('.') else {
                return false;
            };
            if stem != mv.name {
                return false;
            }
            let Some(text) = text else {
                return true;
            };
            if !mentions(text, mv.name) {
                return false;
            }
            if ext != "java" {
                return true;
            }
            let Some(f) = analyze(self.lang, Some(path), [text, "", "", ""]) else {
                return true;
            };
            let declares = || classes(&f, BASE).any(|name| name == mv.name);
            !f.tree_ok(BASE) || (declares() && package_of(&f, BASE).map_or(true, |p| p == mv.from))
        })
    }
}

/// The name of the file at `path`, without its extension.
fn stem(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// Add the finding, unless the file has one about the class already.
fn report(broken: &Broken, out: &mut Vec<Finding>) {
    let Broken {
        file,
        side,
        mv,
        what,
    } = broken;
    let reported = out.iter().any(|o| {
        o.kind == FindingKind::BrokenReference
            && o.path.as_deref() == file.path
            && o.symbol == mv.name
    });
    if reported {
        return;
    }
    let added = match what {
        Use::Import(import) => format!("`{}`", import.written()),
        Use::Full => format!("a use of `{}.{}`", mv.from, mv.name),
        Use::Nested(inner) => format!("a use of `{}.{}.{inner}`", mv.from, mv.name),
        Use::Bare => format!("a use of `{}` in package `{}`", mv.name, mv.from),
    };
    out.push(Finding {
        path: file.path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: mv.name.to_string(),
        side: Some(*side),
        message: format!(
            "{} moved `{}.{}` to `{}.{}`, but {} added {added}",
            side.name(),
            mv.from,
            mv.name,
            mv.to,
            mv.name,
            side.other().name(),
        ),
    });
}

/// A top-level class that one side moved between packages.
#[derive(Debug, PartialEq, Eq)]
struct Move<'a> {
    name: &'a str,
    from: String,
    to: String,
    /// The files that declare `from.name` on the other side.
    old: Vec<usize>,
    /// The files that declare `to.name` in the merge.
    new: Vec<usize>,
}

impl Move<'_> {
    /// The first name of the old package.
    fn root(&self) -> &str {
        self.from.split('.').next().unwrap_or(&self.from)
    }
}

/// One declaration of a class: the version, the file and its package.
type Declared = (usize, usize, Option<String>);

/// The classes `side` moved, by name. Reads no tree.
fn moved<'f>(files: &[&'f FileAnalysis], side: MergeSide) -> BTreeMap<&'f str, Vec<Move<'f>>> {
    let (x, y) = (side.version(), side.other().version());
    let mut lost = BTreeSet::new();
    let mut gained = BTreeSet::new();
    for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
        let [before, after] = [BASE, x].map(|v| {
            let package = package_of(f, v).filter(|p| !p.is_empty());
            let names = package.iter().flat_map(|p| {
                let each = classes(f, v);
                each.map(move |name| (name, p.clone()))
            });
            names.collect::<BTreeSet<_>>()
        });
        lost.extend(before.difference(&after).cloned());
        gained.extend(after.difference(&before).cloned());
    }
    lost.retain(|(name, from)| gained.iter().any(|(n, to)| n == name && to != from));
    let mut out: BTreeMap<&str, Vec<Move>> = BTreeMap::new();
    if lost.is_empty() {
        return out;
    }

    // Every declaration of those names.
    let names: BTreeSet<&str> = lost.iter().map(|(name, _)| *name).collect();
    let mut declared: HashMap<&str, Vec<Declared>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            for name in classes(f, v).filter(|n| names.contains(n)) {
                let entry = declared.entry(name).or_default();
                entry.push((v, i, package_of(f, v)));
            }
        }
    }
    for (name, from) in lost {
        let Some(all) = declared.get(name) else {
            continue;
        };
        if all.iter().any(|(_, _, package)| package.is_none()) {
            continue;
        }
        let within = |v: usize, package: &str| -> Vec<usize> {
            let each = all.iter();
            each.filter(|(at, _, p)| *at == v && p.as_deref() == Some(package))
                .map(|(_, i, _)| *i)
                .collect()
        };
        let old = within(y, &from);
        if old.is_empty() || !within(x, &from).is_empty() || !within(MERGED, &from).is_empty() {
            continue;
        }
        let mut homes = gained.iter().filter_map(|(n, to)| {
            let new = within(MERGED, to);
            (*n == name && !new.is_empty() && within(BASE, to).is_empty()).then_some((to, new))
        });
        let (Some((to, new)), None) = (homes.next(), homes.next()) else {
            continue;
        };
        out.entry(name).or_default().push(Move {
            name,
            from,
            to: to.clone(),
            old,
            new,
        });
    }
    out
}

struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    opaque: &'m [&'m str],
    /// The side that moved the classes.
    side: MergeSide,
}

impl<'m, 'a> Merge<'m, 'a> {
    /// The imports of a moved class that the other side added to `f` and the
    /// merge has. `None` if they can't be read.
    fn added<'s>(
        &self,
        f: &FileAnalysis,
        moves: &'s BTreeMap<&str, Vec<Move<'s>>>,
    ) -> Option<Vec<(&'s Move<'s>, Import)>> {
        let y = self.side.other().version();
        if f.src[y] == f.src[BASE] || import_text(f, y).eq(import_text(f, BASE)) {
            return Some(Vec::new());
        }
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let named = import_text(f, y)
            .flat_map(|text| text.split(|c| !is_word(c)))
            .any(|word| moves.contains_key(word));
        if !named {
            return Some(Vec::new());
        }
        let (old, new) = (imports(f, BASE)?, imports(f, y)?);
        let mut out = Vec::new();
        for import in imports(f, MERGED)? {
            if old.contains(&import) || !new.contains(&import) {
                continue;
            }
            let mut all = moves.values().flatten();
            let mv = all.find(|mv| import.reaches(mv) || import.nested(mv).is_some());
            out.extend(mv.map(|mv| (mv, import)));
        }
        Some(out)
    }

    /// Whether nothing suggests that `from.name` is still there.
    fn is_certain(&self, mv: &Move) -> bool {
        let x = self.side.version();
        !self.opaque.iter().any(|text| mentions(text, mv.name))
            && self.files.iter().all(|f| {
                let unreadable =
                    |v: usize| !f.tree_ok(v) && f.src.get(v).is_some_and(|s| s.contains(mv.name));
                !(BASE..=MERGED).any(unreadable) && !still_imports(f, x, mv)
            })
    }

    /// The forms in which the other side added a use of the class to `f`,
    /// outside the imports, and the merge has one, and the nested types it added
    /// a use of by their full name. `None` if that can't be read.
    fn added_names(&self, f: &FileAnalysis<'a>, mv: &Move) -> Option<Added<'a>> {
        let y = self.side.other().version();
        if f.src[y] == f.src[BASE] || !f.src[y].contains(mv.name) {
            return Some(Added::default());
        }
        let more = |word: &str| {
            let count = |v| words(f, v, word);
            count(y) > count(BASE) && count(MERGED) > 0
        };
        // A bare name is a word in the full one too.
        if !more(mv.name) {
            return Some(Added::default());
        }
        let here = |v| package_of(f, v).as_deref() == Some(mv.from.as_str());
        let full = more(&format!("{}.{}", mv.from, mv.name));
        let bare = here(y) && here(MERGED) && !JAVA_LANG.contains(&mv.name);
        if !full && !bare {
            return Some(Added::default());
        }
        let (new, merged) = (names(f, y, mv)?, names(f, MERGED, mv)?);
        let kept = |new: Uses, merged: Uses| new.sure > 0 && merged.sure > 0;
        let mut nested: Vec<&str> = Vec::new();
        if full {
            let both = |inner: &&str| kept(new.nested_uses(inner), merged.nested_uses(inner));
            nested.extend(new.nested.keys().copied().filter(both));
        }
        let full = full && kept(new.full, merged.full);
        let bare = bare && kept(new.bare, merged.bare);
        if !full && !bare && nested.is_empty() {
            return Some(Added::default());
        }
        let old = names(f, BASE, mv)?;
        nested.retain(|inner| new.nested_uses(inner).sure > old.nested_uses(inner).written);
        let forms = Forms {
            full: full && new.full.sure > old.full.written,
            bare: bare && new.bare.sure > old.bare.written,
        };
        Some(Added { forms, nested })
    }

    /// The forms the moving side has no use of any more, and for the full name,
    /// whether no file of the merge may declare a type named like the package.
    fn clear_forms(&self, mv: &Move) -> Forms {
        let x = self.side.version();
        let mut clear = Forms {
            full: !self
                .files
                .iter()
                .map(|f| f.src[MERGED])
                .chain(self.opaque.iter().copied())
                .any(|text| may_declare_type(text, mv.root())),
            bare: true,
        };
        for f in self.files {
            let Some(left) = names(f, x, mv) else {
                return Forms::default();
            };
            clear.full &= left.full.any == 0;
            let same_package = || package_of(f, x).map_or(true, |p| p == mv.from);
            clear.bare &= left.bare.any == 0 || !same_package();
        }
        clear
    }

    /// The files that declared the class on the other side, of those the code
    /// in `f` surely sees. `None` if the package of `f` can't be read.
    fn seen_from(&self, f: &FileAnalysis, mv: &Move) -> Option<Vec<&'m FileAnalysis<'a>>> {
        let here = package_of(f, self.side.other().version())?;
        let here = source_root(f.path?, &here);
        let old = mv.old.iter().filter_map(|&i| self.files.get(i).copied());
        let seen = old.filter(|k| {
            let root = k.path.map(|path| source_root(path, &mv.from));
            root.is_some_and(|root| sees(here, root))
        });
        Some(seen.collect())
    }

    /// Whether `import`, in `f`, meant the class that moved, and a member that
    /// moved with it. `None` if that can't be read.
    fn breaks(&self, f: &FileAnalysis, mv: &Move, import: &Import) -> Option<bool> {
        if let Some(inner) = import.nested(mv) {
            return self.has_nested(f, mv, inner);
        }
        let y = self.side.other().version();
        let old = self.seen_from(f, mv)?;
        if old.is_empty() {
            return Some(false);
        }
        let Some(member) = import.member(mv) else {
            return Some(true);
        };
        let mut new = mv.new.iter().filter_map(|&i| self.files.get(i));
        Some(
            old.iter()
                .all(|k| has_static(k, y, mv.name, member) == Some(true))
                && new.all(|k| has_static(k, MERGED, mv.name, member) == Some(true)),
        )
    }

    /// Whether the class that moved has a nested type `inner` before and after
    /// the move, which the code in `f` could use before. `None` if that can't be
    /// read.
    fn has_nested(&self, f: &FileAnalysis, mv: &Move, inner: &str) -> Option<bool> {
        let y = self.side.other().version();
        let old = self.seen_from(f, mv)?;
        if old.is_empty() {
            return Some(false);
        }
        let same_package = package_of(f, y)? == mv.from;
        let has = |k: &FileAnalysis, v, same_package| {
            has_type(k, v, mv.name, inner, same_package) == Some(true)
        };
        let mut new = mv.new.iter().filter_map(|&i| self.files.get(i));
        Some(old.iter().all(|k| has(k, y, same_package)) && new.all(|k| has(k, MERGED, true)))
    }
}

/// Whether version `v` imports the class from its old package, or may.
fn still_imports(f: &FileAnalysis, v: usize, mv: &Move) -> bool {
    import_text(f, v).any(|text| mentions(text, mv.name))
        && imports(f, v).map_or(true, |all| {
            all.iter().any(|i| i.reaches(mv) || i.nested(mv).is_some())
        })
}

/// One import declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Import {
    is_static: bool,
    /// It ends in `.*`, which `path` leaves out.
    star: bool,
    path: String,
}

impl Import {
    /// Whether it names the class at its old place, or what may be a static
    /// member of it. A nested type's own import (`p.K.In`) is
    /// [`nested`](Self::nested).
    fn reaches(&self, mv: &Move) -> bool {
        let rest = self.path.strip_prefix(mv.from.as_str());
        let rest = rest.and_then(|r| r.strip_prefix('.'));
        let Some(rest) = rest.and_then(|r| r.strip_prefix(mv.name)) else {
            return false;
        };
        match (self.is_static, self.star) {
            (false, false) | (true, true) => rest.is_empty(),
            (true, false) => rest
                .strip_prefix('.')
                .is_some_and(|m| !m.is_empty() && !m.contains('.')),
            (false, true) => false,
        }
    }

    /// `In` when it is `import p.K.In`, of the class at its old place.
    fn nested(&self, mv: &Move) -> Option<&str> {
        if self.is_static || self.star {
            return None;
        }
        let rest = self.path.strip_prefix(mv.from.as_str())?;
        let rest = rest.strip_prefix('.')?.strip_prefix(mv.name)?;
        let inner = rest.strip_prefix('.')?;
        (!inner.is_empty() && !inner.contains('.')).then_some(inner)
    }

    /// The member a single static import that [`reaches`](Self::reaches) the
    /// class names.
    fn member(&self, mv: &Move) -> Option<&str> {
        if !self.is_static || self.star {
            return None;
        }
        self.path.get(mv.from.len() + mv.name.len() + 2..)
    }

    fn written(&self) -> String {
        let keyword = if self.is_static { "static " } else { "" };
        let star = if self.star { ".*" } else { "" };
        format!("import {keyword}{}{star}", self.path)
    }
}

/// The text of version `v`'s import entities.
fn import_text<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = &'f str> + 'f {
    let src = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Import)
        .filter_map(move |e| src.get(e.span.clone()))
}

/// The imports of version `v`; `None` if one can't be read.
fn imports(f: &FileAnalysis, v: usize) -> Option<Vec<Import>> {
    let src = f.src[v];
    if src.is_empty() {
        return Some(Vec::new());
    }
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    imports_of(tree.root_node(), src)
}

/// The imports of the file `root`; `None` if one can't be read.
fn imports_of(root: Node, src: &str) -> Option<Vec<Import>> {
    let mut out = Vec::new();
    for node in children(root) {
        if node.kind() != "import_declaration" {
            continue;
        }
        let parts = children(node);
        let has = |kind: &str| parts.iter().any(|c| c.kind() == kind);
        let path = parts
            .iter()
            .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))?;
        out.push(Import {
            is_static: has("static"),
            star: has("asterisk"),
            path: dotted(src.get(path.byte_range())?)?,
        });
    }
    Some(out)
}

/// How often version `v` has `name` as a whole word outside its imports,
/// comments included.
fn words(f: &FileAnalysis, v: usize, name: &str) -> usize {
    let imported: usize = import_text(f, v).map(|text| count_word(text, name)).sum();
    count_word(f.src[v], name).saturating_sub(imported)
}

/// How often `text` has `name` as a whole word.
fn count_word(text: &str, name: &str) -> usize {
    whole_words(text, name).count()
}

/// The offsets of the whole words `name` in `text` (see [`mentions`]).
fn whole_words<'s>(text: &'s str, name: &'s str) -> impl Iterator<Item = usize> + 's {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.match_indices(name).map(|(i, _)| i).filter(move |&i| {
        let before = text.get(..i).and_then(|t| t.chars().next_back());
        let after = text.get(i + name.len()..).and_then(|t| t.chars().next());
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// Whether `text`, in Java or another language of the JVM, may declare a type
/// `name`. Reads no tree, so a comment counts too.
fn may_declare_type(text: &str, name: &str) -> bool {
    const KEYWORDS: [&str; 6] = ["class", "interface", "enum", "record", "object", "trait"];
    whole_words(text, name).any(|i| {
        let before = text.get(..i).unwrap_or_default();
        let word = before.trim_end();
        word.len() < before.len() && KEYWORDS.iter().any(|k| word.ends_with(k))
    })
}

/// The uses of one form of a name in a file.
#[derive(Debug, Clone, Copy, Default)]
struct Uses {
    /// Those that surely mean the class of the package.
    sure: usize,
    /// Those and the ones in doubt.
    written: usize,
    /// Those that may mean the class, before a nested type too.
    any: usize,
}

/// The uses of a class outside the imports, by its full and its bare name.
#[derive(Debug, Clone, Default)]
struct Names<'a> {
    full: Uses,
    bare: Uses,
    /// The types right after the full name, `In` in `p.K.In`.
    nested: BTreeMap<&'a str, Uses>,
}

impl Names<'_> {
    fn nested_uses(&self, inner: &str) -> Uses {
        self.nested.get(inner).copied().unwrap_or_default()
    }
}

/// What a name stands for at one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Surely a type.
    Type,
    /// A type, or a variable: before a member (`K.run()`), and in a cast, as
    /// `(K) - 1` may be a subtraction.
    Object,
    /// The type before a nested one: `K` in the type `K.Inner`.
    Outer,
    /// The name of a declared type, or of a type parameter.
    Declared,
    /// No use of the name on its own: a member, a method's name, an import.
    Other,
    /// Any other place: a variable may have the name.
    Variable,
}

/// The uses of `mv`'s class in version `v`. `None` if they can't be read.
fn names<'a>(f: &FileAnalysis<'a>, v: usize, mv: &Move) -> Option<Names<'a>> {
    let src = f.src[v];
    if !mentions(src, mv.name) {
        return Some(Names::default());
    }
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let imports = imports_of(tree.root_node(), src)?;
    let root = mv.root();
    let is_last = |name: &str| {
        let mut single = imports.iter().filter(|i| !i.star);
        single.any(|i| i.path.rsplit('.').next() == Some(name))
    };
    let mut class_hidden = imports.iter().any(|i| i.star) || is_last(mv.name);
    let mut root_hidden = root.starts_with(char::is_uppercase) || is_last(root);
    let static_star = imports.iter().any(|i| i.star && i.is_static);

    // Where a name may be an inherited member; a type comes before its body.
    let mut inheriting: Vec<Range<usize>> = Vec::new();
    let (mut class_variable, mut bare_objects) = (false, Uses::default());
    let (mut full, mut full_objects) = (Uses::default(), Uses::default());
    let mut bare = Uses::default();
    let mut nested: BTreeMap<&str, Uses> = BTreeMap::new();
    walk(&tree, |node| {
        let kind = node.kind();
        match kind {
            "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "object_creation_expression" => inheriting.extend(inheriting_parts(node)),
            "identifier" | "type_identifier" => {
                let text = src.get(node.byte_range());
                let (is_class, is_root) = (text == Some(mv.name), text == Some(root));
                if !is_class && !is_root {
                    return;
                }
                let role = role(node);
                if is_root {
                    root_hidden |= matches!(role, Role::Declared | Role::Variable);
                }
                if !is_class {
                    return;
                }
                let inherits = || inheriting.iter().any(|r| r.contains(&node.start_byte()));
                match role {
                    Role::Type => bare.add(!inherits()),
                    Role::Object => bare_objects.add(!inherits()),
                    Role::Outer => bare.any += 1,
                    // A top-level type of the name is the class itself.
                    Role::Declared => class_hidden |= !is_top_level(node),
                    Role::Variable => class_variable = true,
                    Role::Other => {}
                }
            }
            "scoped_type_identifier" | "scoped_identifier" | "field_access" => {
                if !is_class_path(node, src, mv) {
                    return;
                }
                let inherits = || inheriting.iter().any(|r| r.contains(&node.start_byte()));
                match role(node) {
                    Role::Type => full.add(true),
                    Role::Object => full_objects.add(!static_star && !inherits()),
                    Role::Other => {}
                    Role::Outer => {
                        full.any += 1;
                        let Some((outer, inner)) = nested_type(node, src) else {
                            return;
                        };
                        match role(outer) {
                            Role::Type => nested.entry(inner).or_default().add(true),
                            Role::Object => {
                                let sure = !static_star && !inherits();
                                nested.entry(inner).or_default().add(sure);
                            }
                            _ => {}
                        }
                    }
                    Role::Declared | Role::Variable => full.any += 1,
                }
            }
            _ => {}
        }
    });

    full = full.plus(full_objects);
    if root_hidden {
        full.sure = 0;
        nested.values_mut().for_each(|uses| uses.sure = 0);
    }
    if class_variable {
        bare_objects.sure = 0;
        bare_objects.any = 0;
    }
    bare = bare.plus(bare_objects);
    if class_hidden {
        bare.sure = 0;
        bare.any = 0;
    }
    Some(Names { full, bare, nested })
}

/// The dotted name one part longer than `class`, the type before a nested one,
/// and that part: `p.K.In` and `In` for `p.K`.
fn nested_type<'t, 's>(class: Node<'t>, src: &'s str) -> Option<(Node<'t>, &'s str)> {
    let mut outer = class.parent()?;
    if outer.kind() == "generic_type" {
        outer = outer.parent()?;
    }
    if !matches!(outer.kind(), "scoped_type_identifier" | "scoped_identifier") {
        return None;
    }
    let inner = *children(outer).last()?;
    Some((outer, src.get(inner.byte_range())?))
}

impl Uses {
    fn add(&mut self, sure: bool) {
        self.sure += usize::from(sure);
        self.written += 1;
        self.any += 1;
    }

    fn plus(self, other: Uses) -> Uses {
        Uses {
            sure: self.sure + other.sure,
            written: self.written + other.written,
            any: self.any + other.any,
        }
    }
}

/// The parts of a type declaration, or of a `new` with a class body, whose
/// names may be members of a supertype. The header sees none of them, except
/// for a record's components.
fn inheriting_parts(node: Node) -> impl Iterator<Item = Range<usize>> {
    let parts = children(node);
    let anonymous = node.kind() == "object_creation_expression";
    let has_supertype = parts.iter().any(|c| {
        matches!(
            c.kind(),
            "superclass" | "super_interfaces" | "extends_interfaces"
        )
    });
    let inside = move |c: &Node| match c.kind() {
        "class_body" => anonymous || has_supertype,
        "interface_body" | "enum_body" | "formal_parameters" => has_supertype,
        _ => false,
    };
    let ranges: Vec<_> = parts
        .iter()
        .filter(|c| inside(c))
        .map(Node::byte_range)
        .collect();
    ranges.into_iter()
}

/// Whether the declared name `node` is that of a top-level type.
fn is_top_level(node: Node) -> bool {
    let declaration = node.parent();
    declaration
        .filter(|d| d.kind() != "type_parameter")
        .and_then(|d| d.parent())
        .is_some_and(|p| p.kind() == "program")
}

/// What the name `node`, plain or dotted, stands for.
fn role(node: Node) -> Role {
    let Some(mut parent) = node.parent() else {
        return Role::Variable;
    };
    let is_type = matches!(node.kind(), "type_identifier" | "scoped_type_identifier");
    let mut name = node;
    if parent.kind() == "generic_type" {
        name = parent;
        parent = match parent.parent() {
            Some(p) => p,
            None => return Role::Variable,
        };
    }
    let is_first = || children(parent).first() == Some(&name);
    let is_field = |field: &str| parent.child_by_field_name(field) == Some(name);
    match parent.kind() {
        "scoped_type_identifier" if is_first() => Role::Outer,
        "scoped_type_identifier" => Role::Other,
        "type_parameter" => Role::Declared,
        // `outer.new K()` names a member of the type of `outer`.
        "object_creation_expression" if is_type => {
            let starts = |c: &Node| c.kind() == "new";
            if children(parent).first().is_some_and(starts) {
                Role::Type
            } else {
                Role::Other
            }
        }
        "method_reference" if !is_first() => Role::Other,
        "method_reference" if name == node => Role::Object,
        "cast_expression" if is_type && name == node => Role::Object,
        _ if is_type => Role::Type,
        "field_access" | "method_invocation" if is_field("object") => Role::Object,
        // `p.K` in `p.K.run` is no member, but its `K` is.
        "field_access" | "method_invocation" if is_field("field") || is_field("name") => {
            Role::Other
        }
        "annotation" | "marker_annotation" if is_field("name") => Role::Type,
        "record_pattern" => Role::Type,
        "class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "record_declaration"
        | "annotation_type_declaration"
            if is_field("name") =>
        {
            Role::Declared
        }
        "method_declaration"
        | "constructor_declaration"
        | "compact_constructor_declaration"
        | "annotation_type_element_declaration"
            if is_field("name") =>
        {
            Role::Other
        }
        "package_declaration" | "import_declaration" => Role::Other,
        "scoped_identifier" if node.kind() == "identifier" => Role::Other,
        "scoped_identifier" => {
            // The import or package it is in, or a type a module names.
            let mut top = parent;
            while let Some(next) = top.parent().filter(|p| p.kind() == "scoped_identifier") {
                top = next;
            }
            match top.parent().map(|p| p.kind()) {
                Some("package_declaration" | "import_declaration") => Role::Other,
                _ => Role::Outer,
            }
        }
        _ => Role::Variable,
    }
}

/// Whether the dotted name `node` is the full old name of the class, without
/// the annotations and comments in it.
fn is_class_path(node: Node, src: &str, mv: &Move) -> bool {
    let mut want = std::iter::once(mv.name).chain(mv.from.rsplit('.'));
    let mut rest = Some(node);
    while let Some(n) = rest {
        let (scope, name) = match n.kind() {
            "identifier" | "type_identifier" => (None, Some(n)),
            "scoped_identifier" => (
                n.child_by_field_name("scope"),
                n.child_by_field_name("name"),
            ),
            // `p.super.K` has more parts.
            "field_access" if children(n).len() == 3 => (
                n.child_by_field_name("object"),
                n.child_by_field_name("field"),
            ),
            "scoped_type_identifier" => {
                let parts = children(n);
                (parts.first().copied(), parts.last().copied())
            }
            _ => return false,
        };
        let name = name.and_then(|n| src.get(n.byte_range()));
        if name.is_none() || name != want.next() {
            return false;
        }
        rest = scope;
    }
    want.next().is_none()
}

/// The package version `v` declares, empty for the default one, read without
/// the tree. `None` if it can't be read.
fn package_of(f: &FileAnalysis, v: usize) -> Option<String> {
    let mut packages = f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Constant && e.name == "package");
    let Some(entity) = packages.next() else {
        return Some(String::new());
    };
    // The entity may start with comments, such as a license.
    let mut text = f.src[v].get(entity.span.clone())?.trim_start();
    loop {
        text = if let Some(rest) = text.strip_prefix("//") {
            rest.split_once('\n')?.1.trim_start()
        } else if let Some(rest) = text.strip_prefix("/*") {
            rest.split_once("*/")?.1.trim_start()
        } else {
            break;
        };
    }
    let rest = text.strip_prefix("package")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    dotted(rest.split_once(';')?.0)
}

/// A dotted name without the whitespace in it; `None` if it has anything else,
/// such as a comment.
fn dotted(text: &str) -> Option<String> {
    let name: String = text.split_whitespace().collect();
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
    (!name.is_empty() && name.chars().all(plain)).then_some(name)
}

/// The names of the top-level types of version `v`.
fn classes<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = &'f str> + 'f {
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Class)
        .map(|e| strip_dup_suffix(&e.name))
}

/// Whether the top-level type `class` of version `v` itself declares a static
/// method, field or enum constant `member` that other classes may see. A
/// nested type is no such member. `None` if the type can't be read.
fn has_static(f: &FileAnalysis, v: usize, class: &str, member: &str) -> Option<bool> {
    let tree = f.tree(v)?;
    let src = f.src[v];
    let named = |n: Node| {
        let name = n.child_by_field_name("name");
        name.and_then(|n| src.get(n.byte_range()))
    };
    let decl = children(tree.root_node())
        .into_iter()
        .find(|n| named(*n) == Some(class))?;
    let mut todo = children(decl.child_by_field_name("body")?);
    let mut found = false;
    while let Some(node) = todo.pop() {
        found |= match node.kind() {
            "enum_body_declarations" => {
                todo.extend(children(node));
                false
            }
            "enum_constant" => named(node) == Some(member),
            "method_declaration" => named(node) == Some(member) && is_static(node),
            // An interface's fields are always static.
            "constant_declaration" => declares(node, member, named),
            "field_declaration" => declares(node, member, named) && is_static(node),
            _ => false,
        };
    }
    Some(found)
}

/// Whether the top-level type `class` of version `v` itself declares a type
/// `inner` that its package may see, or every package unless `same_package`.
/// One it inherits is not found. `None` if the type can't be read.
fn has_type(
    f: &FileAnalysis,
    v: usize,
    class: &str,
    inner: &str,
    same_package: bool,
) -> Option<bool> {
    let tree = f.tree(v)?;
    let src = f.src[v];
    let is_named = |n: &Node, name: &str| {
        let own = n.child_by_field_name("name");
        own.and_then(|n| src.get(n.byte_range())) == Some(name)
    };
    let decl = children(tree.root_node())
        .into_iter()
        .find(|n| is_named(n, class))?;
    // The members of an interface are public without the word.
    let public_members = matches!(
        decl.kind(),
        "interface_declaration" | "annotation_type_declaration"
    );
    let sees = |n: Node| {
        let modifiers = modifiers(n);
        !modifiers.contains(&"private")
            && (same_package || public_members || modifiers.contains(&"public"))
    };
    if !same_package && !modifiers(decl).contains(&"public") {
        return Some(false);
    }
    let mut todo = children(decl.child_by_field_name("body")?);
    let mut found = false;
    while let Some(node) = todo.pop() {
        match node.kind() {
            "enum_body_declarations" => todo.extend(children(node)),
            "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration" => found |= is_named(&node, inner) && sees(node),
            _ => {}
        }
    }
    Some(found)
}

/// Whether one of the declarators of a field is called `name`.
fn declares<'s>(field: Node, name: &str, named: impl Fn(Node) -> Option<&'s str>) -> bool {
    let mut c = field.walk();
    let found = field
        .children_by_field_name("declarator", &mut c)
        .any(|d| named(d) == Some(name));
    found
}

/// Whether a member is `static` and not `private`.
fn is_static(member: Node) -> bool {
    let modifiers = modifiers(member);
    modifiers.contains(&"static") && !modifiers.contains(&"private")
}

/// The modifiers of a declaration, by node kind.
fn modifiers(declaration: Node) -> Vec<&'static str> {
    children(declaration)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .flat_map(children)
        .map(|m| m.kind())
        .collect()
}

/// The source tree of the file at `path`: its directory without those of its
/// package, or the whole directory when that doesn't end in them.
fn source_root<'p>(path: &'p str, package: &str) -> &'p str {
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    if package.is_empty() {
        return dir;
    }
    match dir.strip_suffix(package.replace('.', "/").as_str()) {
        Some("") => "",
        // `ap` does not end in the directory `p`.
        Some(root) => root.strip_suffix('/').unwrap_or(dir),
        None => dir,
    }
}

/// Whether code in the source tree `from` surely sees the types of the tree
/// `to`: the same tree, or the main tree of the module `from` tests.
fn sees(from: &str, to: &str) -> bool {
    let tests = || {
        let module = to.strip_suffix("src/main/java")?;
        let set = from
            .strip_prefix(module)?
            .strip_prefix("src/")?
            .strip_suffix("/java")?;
        let is_test = set == "test" || (set.ends_with("Test") && !set.contains('/'));
        Some(is_test && (module.is_empty() || module.ends_with('/')))
    };
    from == to || tests() == Some(true)
}

/// The children of `n` without comments, anonymous nodes included.
fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::analyze_file;
    use std::path::Path;

    const OLD: &str =
        "package p;\n\npublic class K {\n    int a;\n    public static class In {}\n}\n";
    const NEW: &str =
        "package q;\n\npublic class K {\n    int a;\n    public static class In {}\n}\n";

    /// The moves found when one side changes `p/K.java` to `old` and adds
    /// `q/K.java` with the text `new`.
    fn moves(old: &str, new: &str) -> Vec<String> {
        let lang = crate::Language::from_path(Path::new("K.java")).unwrap();
        let found = [MergeSide::Ours, MergeSide::Theirs].map(|side| {
            let versions = |base, changed| match side {
                MergeSide::Ours => [base, changed, base, changed],
                MergeSide::Theirs => [base, base, changed, changed],
            };
            let files = [
                analyze(lang, Some("p/K.java"), versions(OLD, old)).unwrap(),
                analyze(lang, Some("q/K.java"), versions("", new)).unwrap(),
            ];
            let files: Vec<&FileAnalysis> = files.iter().collect();
            assert!(moved(&files, side.other()).is_empty());
            let all = moved(&files, side);
            let each = all.values().flatten();
            each.map(|m| format!("{}.{} -> {}", m.from, m.name, m.to))
                .collect::<Vec<_>>()
        });
        assert_eq!(found[0], found[1]);
        found[0].clone()
    }

    /// Without a move, the check reads no tree.
    #[test]
    fn other_changes_give_no_move() {
        assert_eq!(moves("", NEW), ["p.K -> q"]);
        let edited = OLD.replace("int a", "int b");
        let license = format!("// License.\n{OLD}");
        for (what, old, new) in [
            ("a body edit", edited.as_str(), ""),
            ("a deletion alone", "", ""),
            ("an added class alone", OLD, NEW),
            ("a changed license header", &license, ""),
            ("a move within the package", "", OLD),
            ("another class added", "", "package q;\n\nclass L {\n}\n"),
        ] {
            assert!(moves(old, new).is_empty(), "{what}");
        }
    }

    /// A repository that lists no file.
    struct Empty;

    impl RepoFiles for Empty {
        fn files_named(&self, _: &[String]) -> Option<Vec<String>> {
            Some(Vec::new())
        }

        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            vec![None; paths.len()]
        }
    }

    /// The findings when theirs changes `p/K.java` to `old` and `q/K.java` to
    /// `new`, and ours adds a file with `import`, and how many parses they took.
    fn check(old: &str, new: &str, import: &str) -> (usize, usize) {
        let user = format!("package r;\n\n{import}\n\npublic class B {{\n}}\n");
        check_user(old, new, "r/B.java", ["", &user])
    }

    /// [`check`], when ours changes the file `path` from `before` to `user`.
    fn check_user(old: &str, new: &str, path: &str, [before, user]: [&str; 2]) -> (usize, usize) {
        let file = |path, base, ours, theirs, merged| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        let versions = [
            file("p/K.java", OLD, OLD, old, old),
            file("q/K.java", "", "", new, new),
            file(path, before, user, before, user),
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        moved_classes(&versions, &files, &[], Some(&Empty), &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_a_moved_class_is_imported() {
        let edited = OLD.replace("int a", "int b");
        for (what, old, new, import) in [
            ("a body edit", edited.as_str(), "", "import p.K;"),
            ("no import", "", NEW, ""),
            ("another import", "", NEW, "import java.util.List;"),
            ("the whole package", "", NEW, "import p.*;"),
            ("a nested type", edited.as_str(), "", "import p.K.In;"),
        ] {
            assert_eq!(check(old, new, import), (0, 0), "{what}");
        }
        let (found, parses) = check("", NEW, "import p.K;");
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }

    #[test]
    fn it_parses_nothing_unless_a_moved_class_is_named_more_often() {
        let edited = OLD.replace("int a", "int b");
        let in_package = |package: &str, body: &str| {
            format!("package {package};\n\npublic class B {{\n    {body}\n}}\n")
        };
        for (package, name) in [("r", "p.K"), ("p", "K"), ("r", "p.K.In")] {
            let text = |body: &str| in_package(package, body);
            let path = format!("{package}/B.java");
            let field = format!("{name} k;");
            let renamed = format!("{name} other;");
            for (what, old, new, before, body) in [
                ("no move", OLD, "", "", &field),
                ("a body edit", edited.as_str(), "", "", &field),
                ("a deletion", "", "", "", &field),
                ("no name", "", NEW, "int a;", &"int b;".to_string()),
                ("as often as before", "", NEW, &field, &renamed),
            ] {
                let found = check_user(old, new, &path, [&text(before), &text(body)]);
                assert_eq!(found, (0, 0), "{name}: {what}");
            }
            let (found, parses) = check_user("", NEW, &path, [&text(""), &text(&field)]);
            assert_eq!(found, 1, "{name}");
            assert!(parses > 0, "{name}: the count above would miss a parse");
        }
        // Another package's bare `K` is not the class.
        let other = in_package("r", "K k;");
        assert_eq!(check_user("", NEW, "r/B.java", ["", &other]), (0, 0));
    }

    #[test]
    fn a_type_declaration_is_found_in_text() {
        for (text, want) in [
            ("class p {", true),
            ("public record\n p(int a)", true),
            ("object p", true),
            ("class pp {", false),
            ("package p;", false),
            ("p", false),
            ("é p class", false),
        ] {
            assert_eq!(may_declare_type(text, "p"), want, "{text}");
        }
    }

    #[test]
    fn a_package_is_read_past_comments() {
        let lang = crate::Language::from_path(Path::new("K.java")).unwrap();
        for (src, want) in [
            ("package a.b;\nclass K {}\n", Some("a.b")),
            ("/* package x; */\n// y;\npackage a . b ;\n", Some("a.b")),
            ("package a./* c */b;\n", None),
            ("class K {}\n", Some("")),
        ] {
            let f = analyze(lang, Some("K.java"), [src; 4]).unwrap();
            assert_eq!(package_of(&f, BASE).as_deref(), want, "{src}");
        }
    }
}
