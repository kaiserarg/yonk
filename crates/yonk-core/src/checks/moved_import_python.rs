//! Part of check 1, [`FindingKind::BrokenReference`]: one side moves a Python
//! definition or a whole module elsewhere, or stops re-exporting a name, and
//! the other side adds an import from the old place, a read `a.name` of it
//! through the imported module, or a use of a name that only `from a import *`
//! brings. Git merges this cleanly, and the name still exists in the merge, so
//! it does not count as deleted, but the import, the read or the use fails.
//!
//! # What counts
//!
//! The *home* is the file that had the name or was the module. The import has
//! to be in the merged text and in the side that did not move anything, and in
//! neither the base nor the side that did.
//!
//! - **A name** (`from a.b import name`): the base and the importing side bind
//!   it at the top level of the home; the other side and the merged text don't
//!   have it there any more. Unless the home only imported it, another file of
//!   the merge has to bind it now.
//! - **A module** (`import a.b`, `from a import b`, `from a.b import name`): the
//!   file is gone, and a new file has its name or all its definitions.
//! - **A read** (`a.name`, after `from p import a`, `import a` or `import p.a as
//!   a` at the top of the file, new or not, and `p.a.name` after a plain `import
//!   p.a` there): `name` left the home `a` as above,
//!   and another file of the merge binds it now, also if the home only imported
//!   it. The importing side has more such reads than the base, and the side that
//!   moved the name has none.
//! - **A star import** (`from a import *`, then `name`): the side took `name` out
//!   of the `__all__` of the home, which still binds it at its top level. The
//!   other side has more uses of `name` than the base, in a file whose only star
//!   import is that one, and the side that changed `__all__` has none there.
//!
//! Anything unclear is left out:
//!
//! - a path that does not lead to exactly one file of the merge. Any file whose
//!   path ends like the module counts, as its directory may be an import root;
//! - an absolute import that may mean an installed or standard library: one of
//!   a plain file without a package (`import logging`), or one whose top package
//!   has no file left in the merge. Such a file is often renamed because it hid
//!   the library, and then the import works as intended;
//! - a home that may pass the name on: it mentions the name at all, or has a
//!   star import, `__getattr__`, `globals()` and the like;
//! - a name of an `__init__.py` that may be a submodule, and a module that
//!   became a package;
//! - an import or a read in a `try` with an `except`, in a `with` that expects
//!   an exception, or under an `if` or `match`;
//! - for a read, a file that does anything with `a` but import it once and read
//!   its attributes (a parameter or a local `a`, `hasattr(a, ..)`, `f(a)`), or
//!   that mentions `AttributeError`; and a name that a file of the merge may set
//!   as an attribute (`a.name = f`);
//! - for a read `p.a.name`, also: a file that does anything with `p` but import
//!   it and its modules and read its attributes, or anything with `p.a` but read
//!   its attributes; an `__init__.py` of a package on the path that mentions the
//!   next part or `name`, or may bind names unseen; a file that may set an
//!   attribute named like a part of the path (`p.a = Fake()`); a file that can't
//!   be analyzed and may be Python, as it may be such an `__init__.py`; and a
//!   side that moved the name but still reads or imports it from the home in
//!   another way (`m.name` after `import p.a as m`), as that was broken before;
//! - for a star import: an `__all__` that is not, in every version, one plain
//!   list or tuple of plain strings that nothing else touches, or that another
//!   file imports or reads as an attribute; a file that binds the name in any
//!   scope, imports it, may bind names unseen, or mentions `NameError`; a builtin
//!   name, which is any that ends in `Error` or `Warning` too; a use that is
//!   guarded as above; and an absolute import of a plain `a.py` that is not beside
//!   the importing file, or is named like a standard module.
//!
//! An import under a plain `if TYPE_CHECKING:` is checked like any other. A
//! home that has the name only under `if TYPE_CHECKING:` still has it for such
//! an import, but not for one that runs.
//!
//! # Limits
//!
//! Only the files of the merge are known. An unchanged `a/__init__.py` that
//! binds `b` itself, or an unchanged submodule with the name of a moved
//! definition, is not seen. Nor is an unchanged `p/__init__.py` that replaces
//! `a`, for a read `p.a.name`. A missing file and an empty one look the same, so a
//! module that was emptied but not deleted counts as gone. A module that became
//! an extension (`a/b.pyx`) is not seen either.
//!
//! Of the reads, these are missed:
//!
//! - any read of a module that is imported inside a function or a block;
//! - `(p.a).name`, `q = p.a` and then `q.name`, and `p.a.name` in a file that
//!   only has `import p.a.b`;
//! - one in an annotation or a conditional expression, and one with a guarded
//!   read of the same name in the file;
//! - one through `import a` of a plain `a.py`, which may be a library, or
//!   through a module that the `__init__.py` of its package mentions;
//! - one of a name that the home still imports under `if TYPE_CHECKING:`, or
//!   whose new home is not a file of the merge;
//! - one that the base had too, while `a` was another module.
//!
//! Of the star imports, these are missed: one that passes on the star import of
//! another module; a use in a `try` with any `except`, also one that doesn't
//! catch `NameError`; a use where a name is rarely read (`*name`, `with name:`);
//! and a home that lost the definition as well.
//!
//! # Cost
//!
//! No tree is walked unless a side changed a Python file that the merge did not
//! take from the other side. Then the importing side's version of each Python
//! file it changed is walked once, and the other versions only if it imports
//! from such a file. Reads are looked for only if the side also took a top-level
//! definition or an import out of the file, which the entities tell. Star imports
//! are looked for only if a changed home had an `__all__` that lost a name.

use super::arity::py_module_paths;
use super::{
    bare_use, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::Node;

/// Identifiers with which a module may bind names unseen.
const DYNAMIC: &[&str] = &[
    "__getattr__",
    "__dict__",
    "globals",
    "locals",
    "vars",
    "setattr",
    "exec",
];

/// Names every module has without binding them.
const MODULE_ATTRIBUTES: &[&str] = &[
    "__annotations__",
    "__builtins__",
    "__cached__",
    "__dict__",
    "__doc__",
    "__file__",
    "__loader__",
    "__name__",
    "__package__",
    "__path__",
    "__spec__",
];

/// The builtin names but those that end in `Error` or `Warning`.
const BUILTINS: &str = "\
    BaseException BaseExceptionGroup Ellipsis Exception ExceptionGroup GeneratorExit \
    KeyboardInterrupt NotImplemented StopAsyncIteration StopIteration SystemExit abs aiter all \
    anext any ascii basestring bin bool breakpoint buffer bytearray bytes callable chr \
    classmethod cmp coerce compile complex copyright credits delattr dict dir divmod enumerate \
    eval exec execfile exit file filter float format frozenset get_ipython getattr globals \
    hasattr hash help hex id input int intern isinstance issubclass iter len license list locals \
    long map max memoryview min next object oct open ord pow print property quit range raw_input \
    reduce reload repr reveal_locals reveal_type reversed round set setattr slice sorted \
    staticmethod str sum super tuple type unichr unicode vars xrange zip";

/// The modules of the standard library. One of them may be loaded before a file
/// with its name is looked for.
const STANDARD: &str = "\
    abc aifc antigravity argparse array ast asynchat asyncio asyncore atexit audioop base64 bdb \
    binascii binhex bisect builtins bz2 cProfile calendar cgi cgitb chunk cmath cmd code codecs \
    codeop collections colorsys compileall compression concurrent configparser contextlib \
    contextvars copy copyreg crypt csv ctypes curses dataclasses datetime dbm decimal difflib dis \
    distutils doctest email encodings ensurepip enum errno faulthandler fcntl filecmp fileinput \
    fnmatch formatter fractions ftplib functools gc genericpath getopt getpass gettext glob \
    graphlib grp gzip hashlib heapq hmac html http idlelib imaplib imghdr imp importlib inspect io \
    ipaddress itertools json keyword lib2to3 linecache locale logging lzma mailbox mailcap marshal \
    math mimetypes mmap modulefinder msilib msvcrt multiprocessing netrc nis nntplib nt ntpath \
    nturl2path numbers opcode operator optparse os ossaudiodev parser pathlib pdb pickle \
    pickletools pipes pkgutil platform plistlib poplib posix posixpath pprint profile pstats pty \
    pwd py_compile pyclbr pydoc pydoc_data pyexpat queue quopri random re readline reprlib resource \
    rlcompleter runpy sched secrets select selectors shelve shlex shutil signal site smtpd smtplib \
    sndhdr socket socketserver spwd sqlite3 sre_compile sre_constants sre_parse ssl stat statistics \
    string stringprep struct subprocess sunau symbol symtable sys sysconfig syslog tabnanny tarfile \
    telnetlib tempfile termios test textwrap this threading time timeit tkinter token tokenize \
    tomllib trace traceback tracemalloc tty turtle turtledemo types typing unicodedata unittest \
    urllib uu uuid venv warnings wave weakref webbrowser winreg winsound wsgiref xdrlib xml xmlrpc \
    zipapp zipfile zipimport zlib zoneinfo";

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let merge = Merge {
        files,
        opaque,
        modules: OnceCell::new(),
        replaces_modules: OnceCell::new(),
    };
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        merge.check(side, out);
    }
}

struct Merge<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    opaque: &'f [&'f str],
    /// The Python files by the last part of their module path, with that path
    /// ([`module_path`]).
    modules: OnceCell<HashMap<&'a str, Vec<(usize, &'a str)>>>,
    /// Whether a merged file mentions `sys.modules`, so a module may exist
    /// without its file.
    replaces_modules: OnceCell<bool>,
}

/// One name of one import statement, of a file that may be a home.
struct Import<'a> {
    /// Index of the file it imports or imports from.
    home: usize,
    /// The name it takes from the home; `None` for the home itself.
    name: Option<&'a str>,
    /// The home as written, `a.b`: for `from a import b` too.
    module: String,
    /// `from a import b` with the home `b`, which `a` could bind itself.
    from_parent: bool,
    context: Context,
    /// The name it binds to the home or to the name it takes; `None` for
    /// `import a.b`, which binds `a`.
    local: Option<&'a str>,
    /// Whether it is a statement of the module itself, not of a block.
    top: bool,
}

impl<'a> Import<'a> {
    fn key(&self) -> (usize, Option<&'a str>) {
        (self.home, self.name)
    }
}

/// Where an import statement is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    /// It runs, and nothing handles its failure.
    Plain,
    /// In the body of a plain `if TYPE_CHECKING:`.
    Typing,
    /// It may fail on purpose or not run.
    Guarded,
}

/// How a home lost a name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gone {
    Fully,
    /// It is still imported under `if TYPE_CHECKING:`.
    AtRuntime,
}

/// What binds a name at the top level of a module.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Import,
    /// A definition or an assignment.
    Own,
}

/// What one version of a file does with a name that an import binds.
#[derive(Default)]
struct Uses<'a> {
    /// How many imports bind it, in any scope.
    imports: usize,
    /// For a dotted module `p.a`: whether an `import p` or `import p.c` binds
    /// the package `p`. All of them bind the same one.
    package: bool,
    /// Something else than an import and a read of an attribute: it may be
    /// bound again, tested or passed on.
    other: bool,
    /// The reads by attribute.
    reads: BTreeMap<&'a str, Reads>,
}

/// How often an attribute is read.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Reads {
    plain: usize,
    /// Those that may fail on purpose or not run.
    guarded: usize,
}

impl Uses<'_> {
    fn reads_of(&self, name: &str) -> usize {
        self.reads.get(name).map_or(0, |r| r.plain + r.guarded)
    }

    /// Whether the name surely means what its only import binds.
    fn only_imported(&self) -> bool {
        !self.other && self.imports + usize::from(self.package) == 1
    }
}

/// What one version of a file does with a name that a star import may bring.
#[derive(Default)]
struct StarUses {
    /// Reads that surely run into a missing name.
    plain: usize,
    /// Reads that may fail on purpose or not run.
    guarded: usize,
    /// Anything else, such as another binding.
    other: usize,
}

/// The only star import of a file.
struct Star {
    /// Index of the file it imports from.
    home: usize,
    /// That file as written, `a.b`.
    module: String,
    /// Where the statement starts.
    start: usize,
}

/// The files of the merge a module may be.
enum Found {
    Nothing,
    One(usize),
    Unsure,
}

impl<'a> Merge<'_, 'a> {
    /// Report the imports that broke because `side` moved something.
    fn check(&self, side: MergeSide, out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        let homes: HashSet<usize> = (0..self.files.len())
            .filter(|&i| {
                self.files.get(i).is_some_and(|f| {
                    readable(f)
                        && !f.src[BASE].is_empty()
                        && !f.src[y].is_empty()
                        && f.src[x] != f.src[BASE]
                        && f.src[MERGED] != f.src[y]
                })
            })
            .collect();
        if homes.is_empty() {
            return;
        }
        self.check_stars(side, &homes, out);
        // Whether a file other than the home binds the name now.
        let mut bound: HashMap<(usize, &'a str), bool> = HashMap::new();
        // Whether a home was moved as a whole.
        let mut moved: HashMap<usize, bool> = HashMap::new();
        for (file, f) in self.files.iter().enumerate() {
            let text = f.src[MERGED];
            if text.is_empty()
                || f.src[y] == f.src[BASE]
                || f.src[y] == f.src[x]
                || !readable(f)
                || text.contains("importorskip")
                || text.contains("sys.modules")
            {
                continue;
            }
            let read = |v: usize| self.imports(file, v, &homes);
            let Some(new) = read(y).filter(|new| !new.is_empty()) else {
                continue;
            };
            let (Some(merged), Some(base), Some(old)) = (read(MERGED), read(BASE), read(x)) else {
                continue;
            };
            let has = |list: &[Import<'a>], key| list.iter().any(|i| i.key() == key);
            let added: Vec<&Import> = merged
                .iter()
                .filter(|i| {
                    let key = i.key();
                    has(&new, key) && !has(&base, key) && !has(&old, key)
                })
                .collect();
            let mut done = HashSet::new();
            for import in &added {
                let home = import.home;
                let same = || added.iter().filter(|i| i.key() == import.key());
                if same().any(|i| i.context == Context::Guarded) {
                    continue;
                }
                // The side that deleted the file still imports it: then it may
                // exist in a way that is not seen.
                let deleted = self
                    .files
                    .get(home)
                    .is_some_and(|h| h.src[MERGED].is_empty());
                if deleted && old.iter().any(|i| i.home == home) {
                    continue;
                }
                let module_gone = *moved
                    .entry(home)
                    .or_insert_with(|| self.module_moved(home, x))
                    && import.name.map_or(true, |n| self.mentions_bare(home, y, n))
                    && (!same().any(|i| i.from_parent) || self.parent_lacks(home, y));
                let (symbol, message, names) = if module_gone {
                    let Some((parent, name)) = split_module(&import.module) else {
                        continue;
                    };
                    let names = added
                        .iter()
                        .filter(|i| i.home == home)
                        .filter_map(|i| i.name)
                        .collect();
                    (name, moved_message(side, name, parent), names)
                } else if let Some(name) = import.name {
                    let gone = self.name_moved(home, name, (x, y), &mut bound);
                    let breaks = match gone {
                        Some(Gone::Fully) => true,
                        Some(Gone::AtRuntime) => same().any(|i| i.context == Context::Plain),
                        None => false,
                    };
                    if !breaks {
                        continue;
                    }
                    let message = moved_message(side, name, &import.module);
                    (name, message, vec![name])
                } else {
                    continue;
                };
                let reported = out.iter().any(|o| {
                    o.kind == FindingKind::BrokenReference
                        && o.path.as_deref() == f.path
                        && (o.symbol == symbol || names.contains(&o.symbol.as_str()))
                });
                if !done.insert((home, symbol)) || reported {
                    continue;
                }
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: symbol.to_string(),
                    side: Some(side),
                    message,
                });
            }
            self.check_reads(f, side, (&new, &merged, &old), &mut bound, out);
        }
    }

    /// Report the reads `a.name`, and `p.a.name` after `import p.a`, in `f`
    /// that broke because `side` moved `name` out of the module `a`. `new`,
    /// `merged` and `old` are the imports of the other side's version, of the
    /// merged one and of the version of `side`.
    fn check_reads(
        &self,
        f: &FileAnalysis<'a>,
        side: MergeSide,
        (new, merged, old): (&[Import<'a>], &[Import<'a>], &[Import<'a>]),
        bound: &mut HashMap<(usize, &'a str), bool>,
        out: &mut Vec<Finding>,
    ) {
        let (x, y) = (side.version(), side.other().version());
        // `None`: not looked at yet.
        let mut unclear = None;
        for import in merged {
            // The bare name the read starts with, and the attributes that lead
            // from it to the module.
            let (local, rest): (&str, Vec<&str>) = match import.local {
                Some(local) => (local, Vec::new()),
                None => match import.module.split_once('.') {
                    Some((package, rest)) => (package, rest.split('.').collect()),
                    None => continue,
                },
            };
            let candidate = |i: &Import| {
                i.name.is_none()
                    && i.top
                    && i.context == Context::Plain
                    && i.home == import.home
                    && i.local == import.local
                    && (i.local.is_some() || i.module == import.module)
            };
            let may_lose = self
                .files
                .get(import.home)
                .is_some_and(|home| !home.src[MERGED].is_empty() && may_lose_name(home, (x, y)));
            if !may_lose || !candidate(import) || !new.iter().any(candidate) {
                continue;
            }
            if *unclear.get_or_insert_with(|| {
                f.src[MERGED].contains("AttributeError") || is_dynamic(f, MERGED)
            }) {
                return;
            }
            // Even `import p.a as m` takes what `p` calls `a`.
            if !self.parent_lacks(import.home, y) {
                continue;
            }
            let packages = if rest.is_empty() {
                Vec::new()
            } else {
                // Any of them may be the `__init__.py` of a package on the path.
                if self.opaque.iter().any(|text| maybe_python(text)) {
                    continue;
                }
                match self.packages(import.home, rest.len()) {
                    Some(packages) if packages.iter().all(|(p, part)| lacks(p, y, part)) => {
                        packages
                    }
                    _ => continue,
                }
            };
            let Some(in_merge) = attribute_uses(f, MERGED, local, &rest) else {
                continue;
            };
            if !in_merge.only_imported() || in_merge.reads.is_empty() {
                continue;
            }
            let (Some(in_y), Some(in_base), Some(in_x)) = (
                attribute_uses(f, y, local, &rest),
                attribute_uses(f, BASE, local, &rest),
                attribute_uses(f, x, local, &rest),
            ) else {
                continue;
            };
            if !in_y.only_imported() {
                continue;
            }
            for (&name, reads) in &in_merge.reads {
                let added = reads.guarded == 0
                    && in_y.reads_of(name) > in_base.reads_of(name)
                    // Else the side that moved the name broke it alone.
                    && in_x.reads_of(name) == 0;
                if !added
                    || self.name_moved(import.home, name, (x, y), bound) != Some(Gone::Fully)
                    || !self.bound_elsewhere(import.home, name, x, bound)
                    || self.may_be_set(name)
                    || packages.iter().any(|(p, _)| !lacks(p, y, name))
                    || rest.iter().any(|part| self.sets(part))
                    || (!rest.is_empty() && reaches(f, x, old, import.home, name))
                {
                    continue;
                }
                let reported = out.iter().any(|o| {
                    o.kind == FindingKind::BrokenReference
                        && o.path.as_deref() == f.path
                        && o.symbol == name
                });
                if reported {
                    continue;
                }
                let module = import.local.unwrap_or(&import.module);
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} moved `{name}` out of `{}`, but {} added a read of `{module}.{name}`",
                        side.name(),
                        import.module,
                        side.other().name(),
                    ),
                });
            }
        }
    }

    /// Report the uses of a name that `from a import *` no longer brings, as
    /// `side` took it out of the `__all__` of `a`.
    fn check_stars(&self, side: MergeSide, homes: &HashSet<usize>, out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        let lost: HashMap<usize, Vec<&'a str>> = homes
            .iter()
            .filter_map(|&home| Some((home, self.unexported(home, (x, y))?)))
            .filter(|(_, names)| !names.is_empty())
            .collect();
        if lost.is_empty() || self.all_is_shared() {
            return;
        }
        for (file, f) in self.files.iter().enumerate() {
            let text = f.src[MERGED];
            if f.src[y] == f.src[BASE]
                || f.src[y] == f.src[x]
                || !text.contains('*')
                || !lost.values().flatten().any(|name| text.contains(name))
                || !readable(f)
                || ["NameError", "sys.modules", "importorskip"]
                    .iter()
                    .any(|word| text.contains(word))
                // Not `is_dynamic`, which the star import itself makes true.
                || DYNAMIC
                    .iter()
                    .chain(&["dir"])
                    .any(|name| f.refs(MERGED, name) != Some(0))
            {
                continue;
            }
            let Some(star) = self.star(file, MERGED).filter(|s| s.home != file) else {
                continue;
            };
            let Some(names) = lost.get(&star.home) else {
                continue;
            };
            let Some(new) = self.star(file, y).filter(|s| s.home == star.home) else {
                continue;
            };
            if !self.surely_gone(star.home) {
                continue; // A package may take the place of the module.
            }
            for &name in names {
                if !star_use_added(f, name, (x, y), (star.start, new.start)).unwrap_or(false)
                    || self.may_be_set(name)
                    || (f.path.is_some_and(is_init) && self.may_be_submodule(file, name, y))
                {
                    continue;
                }
                let reported = out.iter().any(|o| {
                    o.kind == FindingKind::BrokenReference
                        && o.path.as_deref() == f.path
                        && o.symbol == name
                });
                if reported {
                    continue;
                }
                let module = &star.module;
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} removed `{name}` from `__all__` of `{module}`, but {} added a use of \
                         it, which `from {module} import *` no longer brings",
                        side.name(),
                        side.other().name(),
                    ),
                });
            }
        }
    }

    /// The names that `x` took out of the `__all__` of `home`, which still binds
    /// them, in order; `None` if that can't be told.
    fn unexported(&self, home: usize, (x, y): (usize, usize)) -> Option<Vec<&'a str>> {
        let f = self.files.get(home)?;
        if !f.src[BASE].contains("__all__") {
            return None;
        }
        let all = |v: usize| exports(f, v);
        let (base, new, old, merged) = (all(BASE)?, all(y)?, all(x)?, all(MERGED)?);
        let mut names: Vec<&str> = base
            .into_iter()
            .filter(|n| new.contains(n) && !old.contains(n) && !merged.contains(n))
            .filter(|n| !is_ambient(n))
            .collect();
        let versions = [BASE, OURS, THEIRS, MERGED];
        if names.is_empty() || versions.iter().any(|&v| is_dynamic(f, v)) {
            return None;
        }
        names.retain(|n| versions.iter().all(|&v| binding(f, v, n).is_some()));
        names.sort_unstable();
        Some(names)
    }

    /// Whether a file of the merge may change the `__all__` of another module:
    /// it imports one or reads one as an attribute.
    fn all_is_shared(&self) -> bool {
        const ALL: &str = "__all__";
        let shares = |f: &FileAnalysis| -> Option<bool> {
            let src = f.src[MERGED];
            if f.lang != Language::Python || !src.contains(ALL) {
                return Some(false);
            }
            if !f.tree_ok(MERGED) || f.refs(MERGED, ALL)? > f.bare_refs(MERGED, ALL)? {
                return Some(true);
            }
            let tree = f.tree(MERGED)?;
            let mut imported = false;
            walk(&tree, |n| {
                imported |= n.kind() == "identifier"
                    && text(n, src) == Some(ALL)
                    && bound_by_import(n).is_some();
            });
            Some(imported)
        };
        let opaque = |text: &&str| text.contains(".__all__") || text.contains("import __all__");
        self.opaque.iter().any(opaque) || self.files.iter().any(|f| shares(f).unwrap_or(true))
    }

    /// The star import of version `v` of `file`, if it has only one, which is a
    /// statement of the module itself and leads to a file of the merge.
    fn star(&self, file: usize, v: usize) -> Option<Star> {
        let f = self.files.get(file)?;
        let (path, src) = (f.path?, f.src[v]);
        let tree = f.tree(v)?;
        let (mut count, mut only) = (0, None);
        walk(&tree, |n| {
            if n.kind() == "wildcard_import" {
                count += 1;
                only = n.parent();
            }
        });
        let statement = only.filter(|_| count == 1)?;
        if statement.parent()?.kind() != "module" {
            return None;
        }
        let place = Place::of(statement.child_by_field_name("module_name")?, path, src)?;
        match self.find_as(&place, path, true) {
            Found::One(home) => Some(Star {
                home,
                module: place.written,
                start: statement.start_byte(),
            }),
            _ => None,
        }
    }

    /// Whether a file of the merge may set an attribute `name` of some module
    /// from outside: a Python file that does, or one that can't be analyzed (a
    /// syntax error) and has `.name`.
    fn may_be_set(&self, name: &str) -> bool {
        let dotted = format!(".{name}");
        if self.opaque.iter().any(|text| text.contains(&dotted)) {
            return true;
        }
        self.sets(name)
    }

    /// Whether a Python file of the merge may set an attribute `name` of
    /// something from outside.
    fn sets(&self, name: &str) -> bool {
        self.files
            .iter()
            .filter(|f| f.lang == Language::Python && f.src[MERGED].contains(name))
            .any(|f| sets_attribute(f, name).unwrap_or(true))
    }

    /// The imports of version `v` of `file` that lead to one of `homes`, except
    /// itself. `None` if it can't be read.
    fn imports(&self, file: usize, v: usize, homes: &HashSet<usize>) -> Option<Vec<Import<'a>>> {
        let f = self.files.get(file)?;
        let (path, src) = (f.path?, f.src[v]);
        let tree = f.tree(v)?;
        let mut out = Vec::new();
        walk(&tree, |node| {
            let from = match node.kind() {
                "import_statement" => None,
                "import_from_statement" => match node.child_by_field_name("module_name") {
                    Some(module) => Some(module),
                    None => return,
                },
                _ => return,
            };
            let place = from.map(|module| Place::of(module, path, src));
            let mut context = None;
            let mut cursor = node.walk();
            for item in node.children_by_field_name("name", &mut cursor) {
                let target = match item.kind() {
                    "aliased_import" => item.child_by_field_name("name"),
                    _ => Some(item),
                };
                let Some(target) = target else { continue };
                let import = match &place {
                    None => Place::of(target, path, src).and_then(|p| self.whole(p, path)),
                    Some(Some(place)) => {
                        text(target, src).and_then(|name| self.part(place, name, path))
                    }
                    Some(None) => None,
                };
                let Some(mut import) = import else { continue };
                if import.home == file || !homes.contains(&import.home) {
                    continue;
                }
                import.context = *context.get_or_insert_with(|| context_of(node, src));
                import.top = node.parent().is_some_and(|p| p.kind() == "module");
                import.local = match item.child_by_field_name("alias") {
                    Some(alias) => text(alias, src),
                    // `import a.b` binds `a`.
                    None => text(item, src).filter(|name| !name.contains('.')),
                };
                out.push(import);
            }
        });
        Some(out)
    }

    /// `import place`.
    fn whole(&self, place: Place, importer: &str) -> Option<Import<'a>> {
        match self.find(&place, importer) {
            Found::One(home) => Some(Import {
                home,
                name: None,
                module: place.written,
                from_parent: false,
                context: Context::Plain,
                local: None,
                top: false,
            }),
            _ => None,
        }
    }

    /// `from place import name`: the module `place.name`, else a name there.
    fn part(&self, place: &Place, name: &'a str, importer: &str) -> Option<Import<'a>> {
        let module = place.child(name);
        match self.find(&module, importer) {
            Found::One(home) => Some(Import {
                home,
                name: None,
                module: module.written,
                from_parent: true,
                context: Context::Plain,
                local: None,
                top: false,
            }),
            Found::Unsure => None,
            Found::Nothing => match self.find(place, importer) {
                Found::One(home) => Some(Import {
                    home,
                    name: Some(name),
                    module: place.written.clone(),
                    from_parent: false,
                    context: Context::Plain,
                    local: None,
                    top: false,
                }),
                _ => None,
            },
        }
    }

    fn find(&self, place: &Place, importer: &str) -> Found {
        self.find_as(place, importer, false)
    }

    /// [`find`](Self::find). With `beside`, a plain module in the directory of
    /// the importer counts too: Python looks there before it looks for an
    /// installed library.
    fn find_as(&self, place: &Place, importer: &str, beside: bool) -> Found {
        let modules = self.modules.get_or_init(|| {
            let mut modules: HashMap<&str, Vec<(usize, &str)>> = HashMap::new();
            for (i, f) in self.files.iter().enumerate() {
                if f.lang != Language::Python {
                    continue;
                }
                if let Some(module) = f.path.and_then(module_path) {
                    modules
                        .entry(last_part(module))
                        .or_default()
                        .push((i, module));
                }
            }
            modules
        });
        let Some(named) = modules.get(last_part(&place.path)) else {
            return Found::Nothing;
        };
        let mut found = named.iter().filter_map(|&(i, module)| {
            let root = module.strip_suffix(place.path.as_str())?;
            let whole = root.is_empty() || (place.absolute && root.ends_with('/'));
            whole.then_some((i, root))
        });
        match (found.next(), found.next()) {
            (None, _) => Found::Nothing,
            (Some((i, root)), None)
                if is_root(root, place, importer)
                    && (!self.may_be_library(i, root, place)
                        || (beside && self.is_beside(i, root, place, importer))) =>
            {
                Found::One(i)
            }
            _ => Found::Unsure,
        }
    }

    /// Whether the absolute import of `place`, which leads to `file` under
    /// `root`, may mean an installed or standard library in the merge.
    fn may_be_library(&self, file: usize, root: &str, place: &Place) -> bool {
        if !place.absolute {
            return false;
        }
        let Some(f) = self.files.get(file) else {
            return true;
        };
        let exists = !f.src[MERGED].is_empty();
        let Some((top, _)) = place.path.split_once('/') else {
            // Only a package that is still there surely hides a library.
            return !exists || !f.path.is_some_and(is_init);
        };
        // The top package still has a file.
        !exists
            && !self.files.iter().any(|g| {
                is_source(g)
                    && !g.src[MERGED].is_empty()
                    && g.path
                        .and_then(|p| p.strip_prefix(root))
                        .and_then(|p| p.strip_prefix(top))
                        .is_some_and(|rest| rest.starts_with('/'))
            })
    }

    /// Whether the module `place` is the plain `file` in the directory `root` of
    /// the importer, still there and not named like a standard module.
    fn is_beside(&self, file: usize, root: &str, place: &Place, importer: &str) -> bool {
        let exists = self
            .files
            .get(file)
            .is_some_and(|f| !f.src[MERGED].is_empty());
        exists
            && !place.path.contains('/')
            && !in_list(STANDARD, &place.path)
            && importer
                .strip_prefix(root)
                .is_some_and(|name| !name.contains('/'))
    }

    /// Whether `x` moved the whole module `home` to a new file.
    fn module_moved(&self, home: usize, x: usize) -> bool {
        let Some(f) = self.files.get(home) else {
            return false;
        };
        let Some(module) = f.path.filter(|p| !is_init(p)).and_then(module_path) else {
            return false;
        };
        if !f.src[x].is_empty() || !f.src[MERGED].is_empty() || !self.surely_gone(home) {
            return false;
        }
        let defs: Vec<&String> = f.defs[BASE]
            .keys()
            .filter(|name| !name.contains(['.', '/']))
            .collect();
        self.files.iter().any(|g| {
            is_source(g)
                && g.src[BASE].is_empty()
                && !g.src[x].is_empty()
                && !g.src[MERGED].is_empty()
                && (g.path.and_then(module_path).map(last_part) == Some(last_part(module))
                    || (!defs.is_empty()
                        && defs
                            .iter()
                            .all(|d| [x, MERGED].iter().all(|&v| g.defs[v].contains_key(*d)))))
        })
    }

    /// Whether nothing takes the place of the deleted module `home`: a package
    /// with its name, or an entry in `sys.modules`.
    fn surely_gone(&self, home: usize) -> bool {
        let path = self.files.get(home).and_then(|f| f.path);
        let Some(module) = path.and_then(module_path) else {
            return false;
        };
        let package = path.is_some_and(|p| !is_init(p))
            && self.files.iter().any(|f| {
                f.path
                    .and_then(|p| p.strip_prefix(module))
                    .is_some_and(|rest| rest.starts_with('/'))
            });
        !package
            && !*self.replaces_modules.get_or_init(|| {
                let merged = self.files.iter().map(|f| f.src[MERGED]);
                merged
                    .chain(self.opaque.iter().copied())
                    .any(|text| text.contains("sys.modules"))
            })
    }

    /// Whether the package of the module `home` surely has no name of its own
    /// that hides that the module is gone, as far as the merge shows.
    fn parent_lacks(&self, home: usize, y: usize) -> bool {
        self.packages(home, 1)
            .is_some_and(|packages| packages.iter().all(|(f, part)| lacks(f, y, part)))
    }

    /// The `__init__.py` files in the merge of the `depth` innermost packages
    /// that the module `home` is in, each with the next part of its path.
    fn packages(&self, home: usize, depth: usize) -> Option<Vec<(&FileAnalysis<'a>, &'a str)>> {
        let mut module = self.files.get(home)?.path.and_then(module_path)?;
        let mut out = Vec::new();
        for _ in 0..depth {
            let package = module.rsplit_once('/').map_or("", |(dir, _)| dir);
            let inits = self.files.iter().filter(|f| {
                f.path
                    .is_some_and(|p| is_init(p) && module_path(p) == Some(package))
            });
            out.extend(inits.map(|f| (f, last_part(module))));
            module = package;
        }
        Some(out)
    }

    fn mentions_bare(&self, file: usize, v: usize, name: &str) -> bool {
        self.files
            .get(file)
            .and_then(|f| f.bare_refs(v, name))
            .is_some_and(|n| n > 0)
    }

    /// How `home` lost `name`, which `x` moved; `None` if it may still have it,
    /// or never had it.
    fn name_moved(
        &self,
        home: usize,
        name: &'a str,
        (x, y): (usize, usize),
        bound: &mut HashMap<(usize, &'a str), bool>,
    ) -> Option<Gone> {
        if MODULE_ATTRIBUTES.contains(&name) {
            return None;
        }
        let f = self.files.get(home)?;
        let gone = gone(f, MERGED, name)?;
        gone_in_side(f, x, name)?;
        let was = binding(f, BASE, name)?;
        binding(f, y, name)?;
        if f.src[MERGED].is_empty() && !self.surely_gone(home) {
            return None;
        }
        if f.path.is_some_and(is_init) && self.may_be_submodule(home, name, y) {
            return None;
        }
        let elsewhere = was == Binding::Import || self.bound_elsewhere(home, name, x, bound);
        elsewhere.then_some(gone)
    }

    /// Whether a file other than `home` binds `name` in the merge and in the
    /// side `x` that moved it.
    fn bound_elsewhere(
        &self,
        home: usize,
        name: &'a str,
        x: usize,
        bound: &mut HashMap<(usize, &'a str), bool>,
    ) -> bool {
        *bound.entry((home, name)).or_insert_with(|| {
            self.files.iter().enumerate().any(|(i, g)| {
                i != home
                    && is_source(g)
                    && [MERGED, x].iter().all(|&v| {
                        g.src[v].contains(name) && g.tree_ok(v) && binding(g, v, name).is_some()
                    })
            })
        })
    }

    /// Whether the package whose `__init__.py` is `home` may have a submodule
    /// `name`, which can be imported whatever the file says.
    fn may_be_submodule(&self, home: usize, name: &str, y: usize) -> bool {
        let Some(f) = self.files.get(home) else {
            return true;
        };
        let Some(package) = f.path.and_then(module_path) else {
            return true;
        };
        let in_merge = self.files.iter().filter_map(|f| f.path).any(|p| {
            let inner = match package {
                "" => Some(p),
                _ => p.strip_prefix(package).and_then(|p| p.strip_prefix('/')),
            };
            inner
                .and_then(|p| p.strip_prefix(name))
                .is_some_and(|rest| rest.starts_with(['/', '.']))
        });
        in_merge || [BASE, y].iter().any(|&v| imports_submodule(f, v, name))
    }
}

/// A module an import names.
struct Place {
    /// Its path without `.py`: from the root of the repository, or for an
    /// absolute import from the unknown directory it is looked up in.
    path: String,
    absolute: bool,
    /// As in the source, without spaces.
    written: String,
}

impl Place {
    /// The module `node` (a dotted name or a relative import) names in the file
    /// at `importer`.
    fn of(node: Node, importer: &str, src: &str) -> Option<Place> {
        let candidates = py_module_paths(node, importer, src)?;
        let package = candidates.iter().find(|p| is_init(p))?;
        Some(Place {
            path: module_path(package)?.to_string(),
            absolute: node.kind() == "dotted_name",
            written: text(node, src)?.split_whitespace().collect(),
        })
    }

    fn child(&self, name: &str) -> Place {
        let join = |parent: &str, separator: &str| match parent {
            "" => name.to_string(),
            _ if parent.ends_with(separator) => format!("{parent}{name}"),
            _ => format!("{parent}{separator}{name}"),
        };
        Place {
            path: join(&self.path, "/"),
            absolute: self.absolute,
            written: join(&self.written, "."),
        }
    }
}

/// Whether `root`, the path before that of the module `place` (`""` or with a
/// `/` at its end), is a directory that `importer` surely imports from: the top
/// of the repository, a directory above the importer, or `src` in one of them.
/// A module without a package is only looked for at the top.
fn is_root(root: &str, place: &Place, importer: &str) -> bool {
    if matches!(root, "" | "src/") {
        return true;
    }
    let above = match root.strip_suffix("src/") {
        Some(above) if above.ends_with('/') => above,
        _ => root,
    };
    place.path.contains('/') && (importer.starts_with(root) || importer.starts_with(above))
}

/// Whether `f` is a `.py` file, not a stub.
fn is_source(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && f.path.is_some_and(|p| p.ends_with(".py"))
}

/// Whether every version of the Python file `f` can be read in full.
fn readable(f: &FileAnalysis) -> bool {
    is_source(f) && [BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v))
}

fn is_init(path: &str) -> bool {
    path == "__init__.py" || path.ends_with("/__init__.py")
}

/// `a/b.py` and `a/b/__init__.py` -> `a/b`; the top `__init__.py` -> ``.
fn module_path(path: &str) -> Option<&str> {
    let module = path
        .strip_suffix(".py")
        .or_else(|| path.strip_suffix(".pyi"))?;
    if module == "__init__" {
        return Some("");
    }
    Some(module.strip_suffix("/__init__").unwrap_or(module))
}

fn last_part(module: &str) -> &str {
    module.rsplit('/').next().unwrap_or(module)
}

/// `a.b.c` -> `a.b` and `c`, `..c` -> `..` and `c`; `None` for `c`.
fn split_module(written: &str) -> Option<(&str, &str)> {
    let (parent, name) = written.rsplit_once('.')?;
    if parent.bytes().all(|b| b == b'.') {
        return Some((written.strip_suffix(name).unwrap_or(parent), name));
    }
    Some((parent, name))
}

fn moved_message(side: MergeSide, name: &str, module: &str) -> String {
    format!(
        "{} moved `{name}` out of `{module}`, but {} added an import of it from there",
        side.name(),
        side.other().name(),
    )
}

/// Whether side `x` may have taken a name out of the module `home` that `y`
/// still has: a top-level definition is gone, or an import changed. It reads
/// the entities only, no tree.
fn may_lose_name(home: &FileAnalysis, (x, y): (usize, usize)) -> bool {
    let lost = |name: &String| {
        !name.contains(['.', '/'])
            && home.defs[y].contains_key(name)
            && !home.defs[x].contains_key(name)
            && !home.defs[MERGED].contains_key(name)
    };
    if home.defs[BASE].keys().any(lost) {
        return true;
    }
    let kept = home.import_texts(x);
    home.import_texts(BASE).iter().any(|i| !kept.contains(i))
}

/// Whether the `__init__.py` `f` surely doesn't bind `name`, in the merge and in
/// version `y`.
fn lacks(f: &FileAnalysis, y: usize, name: &str) -> bool {
    readable(f)
        && !is_dynamic(f, MERGED)
        && [y, MERGED].iter().all(|&v| f.bare_refs(v, name) == Some(0))
}

/// Whether version `v` of `f`, whose imports are `imports`, imports `name` from
/// `home` or reads it through a name bound to `home`; also if that can't be told.
fn reaches(f: &FileAnalysis, v: usize, imports: &[Import], home: usize, name: &str) -> bool {
    imports
        .iter()
        .filter(|i| i.home == home)
        .any(|i| match (i.name, i.local) {
            (Some(taken), _) => taken == name,
            (None, Some(local)) => {
                attribute_uses(f, v, local, &[]).map_or(true, |uses| uses.reads_of(name) > 0)
            }
            (None, None) => false,
        })
}

/// Whether `text`, the merged text of a file that can't be analyzed and whose
/// path is not known, may be Python: not if it is empty, looks like JSON, TOML
/// or XML, or is a list of names, which is all that is kept of YAML.
fn maybe_python(text: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let Some(first) = lines.next() else {
        return false;
    };
    // A conflict marker says nothing about the language.
    if first.starts_with(['{', '[', '<']) && !first.starts_with("<<<<<<<") {
        return false;
    }
    std::iter::once(first)
        .chain(lines)
        .any(|line| !line.chars().all(is_word))
}

/// What version `v` of `f` does with the name `local`; `None` if it can't be
/// read. With `rest`, the reads are those of the module `local.rest`: `p` and
/// `["a"]` for `p.a.name`. Another attribute of `local` is then ignored.
fn attribute_uses<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    local: &str,
    rest: &[&str],
) -> Option<Uses<'a>> {
    let src = f.src[v];
    let mut uses = Uses::default();
    if !src.contains(local) {
        return Some(uses);
    }
    let tree = f.tree(v)?;
    walk(&tree, |node| {
        if node.kind() != "identifier" || text(node, src) != Some(local) || !bare_use(node) {
            return;
        }
        if let Some(binds) = bound_by_import(node) {
            if !rest.is_empty() && binds_package(node) {
                uses.package = true;
            } else {
                uses.imports += usize::from(binds);
            }
            return;
        }
        let mut module = node;
        for part in rest {
            match read_of(module, src) {
                Some((attribute, name)) if name == *part => module = attribute,
                Some(_) => return,
                None => {
                    uses.other = true;
                    return;
                }
            }
        }
        let Some((attribute, name)) = read_of(module, src) else {
            uses.other = true;
            return;
        };
        let reads = uses.reads.entry(name).or_default();
        if may_not_run(attribute, src) {
            reads.guarded += 1;
        } else {
            reads.plain += 1;
        }
    });
    Some(uses)
}

/// The `attribute` node that reads an attribute of `object`, and the name of it.
fn read_of<'t, 'a>(object: Node<'t>, src: &'a str) -> Option<(Node<'t>, &'a str)> {
    let attribute = object.parent().filter(|p| p.kind() == "attribute")?;
    let name = text(attribute.child_by_field_name("attribute")?, src)?;
    Some((attribute, name))
}

/// Whether the identifier `node` in an import is the package that `import node`
/// or `import node.b` binds.
fn binds_package(node: Node) -> bool {
    node.parent().is_some_and(|name| {
        name.kind() == "dotted_name"
            && name.named_child(0) == Some(node)
            && name
                .parent()
                .is_some_and(|p| p.kind() == "import_statement")
    })
}

/// Whether the import around the identifier `node` binds it (`Some(false)` for
/// the module and for a name with an alias); `None` outside an import.
fn bound_by_import(node: Node) -> Option<bool> {
    let mut child = node;
    while let Some(n) = child.parent() {
        match n.kind() {
            "dotted_name" | "relative_import" => {}
            "aliased_import" if n.child_by_field_name("name") == Some(child) => {
                return Some(false);
            }
            "aliased_import" => {}
            "import_statement" | "import_from_statement" | "future_import_statement" => {
                return Some(n.child_by_field_name("module_name") != Some(child));
            }
            _ => return None,
        }
        child = n;
    }
    None
}

/// Whether the read `attribute` may fail on purpose or not run.
fn may_not_run(attribute: Node, src: &str) -> bool {
    if context_of(attribute, src) != Context::Plain {
        return true;
    }
    let mut above = attribute.parent();
    while let Some(n) = above {
        if matches!(n.kind(), "type" | "conditional_expression") {
            return true;
        }
        above = n.parent();
    }
    false
}

/// Whether the merged text of `f` sets or deletes an attribute `name` of
/// anything but `self` and `cls`; `None` if that can't be told.
fn sets_attribute(f: &FileAnalysis, name: &str) -> Option<bool> {
    let src = f.src[MERGED];
    if !f.tree_ok(MERGED) {
        return None;
    }
    if src.contains("setattr") || src.contains("__dict__") {
        return Some(true);
    }
    if f.refs(MERGED, name)? <= f.bare_refs(MERGED, name)? {
        return Some(false);
    }
    let tree = f.tree(MERGED)?;
    let mut found = false;
    walk(&tree, |n| {
        let field = |field: &str| n.child_by_field_name(field).and_then(|c| text(c, src));
        found |= n.kind() == "attribute"
            && field("attribute") == Some(name)
            && !matches!(field("object"), Some("self" | "cls"))
            && is_target(n);
    });
    Some(found)
}

/// Whether a statement assigns to `node` or deletes it.
fn is_target(node: Node) -> bool {
    let mut at = node;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "expression_list"
            | "tuple"
            | "list"
            | "parenthesized_expression" => at = parent,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                return parent.child_by_field_name("left") == Some(at);
            }
            "delete_statement" | "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// Whether every module may have `name` without binding it.
fn is_ambient(name: &str) -> bool {
    name == "_"
        || (name.starts_with("__") && name.ends_with("__"))
        || name.ends_with("Error")
        || name.ends_with("Warning")
        || in_list(BUILTINS, name)
}

fn in_list(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|n| n == name)
}

/// The names in the `__all__` of version `v` of `f`; `None` unless it is one
/// list or tuple of plain strings that nothing else in the file touches.
fn exports<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<HashSet<&'a str>> {
    if f.refs(v, "__all__")? != 1 {
        return None;
    }
    let src = f.src[v];
    let tree = f.tree(v)?;
    let root = tree.root_node();
    let mut cursor = root.walk();
    let list = root.named_children(&mut cursor).find_map(|statement| {
        let assignment = statement
            .named_child(0)
            .filter(|a| statement.kind() == "expression_statement" && a.kind() == "assignment")?;
        let left = assignment.child_by_field_name("left")?;
        (text(left, src) == Some("__all__")).then(|| assignment.child_by_field_name("right"))?
    })?;
    if !matches!(list.kind(), "list" | "tuple") {
        return None;
    }
    let mut items = list.walk();
    list.named_children(&mut items)
        .filter(|item| item.kind() != "comment")
        .map(|item| plain_text(item, src))
        .collect()
}

/// The text of a string without a prefix, an escape or a triple quote.
fn plain_text<'a>(string: Node, src: &'a str) -> Option<&'a str> {
    let quoted = text(string, src).filter(|_| string.kind() == "string")?;
    let inner = ['"', '\'']
        .iter()
        .find_map(|&quote| quoted.strip_prefix(quote)?.strip_suffix(quote))?;
    (!inner.contains(['"', '\'', '\\'])).then_some(inner)
}

/// Whether the merge has uses of `name` in `f` that `y` added and that only a
/// star import can bring. It starts at `merged` in the merge and at `new` in
/// `y`. `None` if a version can't be read.
fn star_use_added(
    f: &FileAnalysis,
    name: &str,
    (x, y): (usize, usize),
    (merged, new): (usize, usize),
) -> Option<bool> {
    let only_read = |uses: &StarUses| uses.plain > 0 && uses.guarded + uses.other == 0;
    let in_merge = star_uses(f, MERGED, name, merged)?;
    if !only_read(&in_merge) {
        return Some(false);
    }
    let in_y = star_uses(f, y, name, new)?;
    let (in_base, in_x) = (star_uses(f, BASE, name, 0)?, star_uses(f, x, name, 0)?);
    let all = |uses: &StarUses| uses.plain + uses.guarded + uses.other;
    // With a use in `x`, that side broke it alone.
    Some(only_read(&in_y) && in_y.plain > all(&in_base) && all(&in_x) == 0)
}

/// What version `v` of `f` does with `name`, which a star import at the byte
/// `from` may bring. A use before that is no plain one.
fn star_uses(f: &FileAnalysis, v: usize, name: &str, from: usize) -> Option<StarUses> {
    let src = f.src[v];
    let mut uses = StarUses::default();
    if !src.contains(name) {
        return Some(uses);
    }
    let tree = f.tree(v)?;
    walk(&tree, |node| {
        if node.kind() != "identifier" || text(node, src) != Some(name) || !bare_use(node) {
            return;
        }
        match bound_by_import(node) {
            // The name of a module, or one with an alias.
            Some(false) => {}
            Some(true) => uses.other += 1,
            None if node.start_byte() < from || !is_read(node) => uses.other += 1,
            None if may_not_run(node, src) => uses.guarded += 1,
            None => uses.plain += 1,
        }
    });
    Some(uses)
}

/// Whether the identifier `node` surely only reads its name. Not for a place
/// that isn't known to: it may bind the name.
fn is_read(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let reads = match parent.kind() {
        "call"
        | "argument_list"
        | "attribute"
        | "subscript"
        | "return_statement"
        | "expression_statement"
        | "binary_operator"
        | "comparison_operator"
        | "boolean_operator"
        | "not_operator"
        | "unary_operator"
        | "list"
        | "tuple"
        | "set"
        | "pair"
        | "expression_list"
        | "parenthesized_expression"
        | "decorator"
        | "await"
        | "interpolation" => true,
        "assignment" => is("right"),
        "keyword_argument" | "default_parameter" | "named_expression" => is("value"),
        _ => false,
    };
    reads && !is_target(node)
}

/// Whether version `v` of `f` may bind names that can't be seen.
fn is_dynamic(f: &FileAnalysis, v: usize) -> bool {
    let src = f.src[v];
    if src.contains("sys.modules") || DYNAMIC.iter().any(|name| f.refs(v, name) != Some(0)) {
        return true;
    }
    if !src.contains('*') {
        return false;
    }
    let Some(tree) = f.tree(v) else { return true };
    let mut star = false;
    walk(&tree, |n| star |= n.kind() == "wildcard_import");
    star
}

/// How version `v` of `f` lacks `name`; `None` if it may have it.
fn gone(f: &FileAnalysis, v: usize, name: &str) -> Option<Gone> {
    if is_dynamic(f, v) {
        return None;
    }
    if f.bare_refs(v, name)? == 0 {
        return Some(Gone::Fully);
    }
    let src = f.src[v];
    let tree = f.tree(v)?;
    let (mut imported, mut other) = (false, false);
    walk(&tree, |n| {
        if n.kind() != "identifier" || text(n, src) != Some(name) || !bare_use(n) {
            return;
        }
        match typing_use(n, src) {
            Some(import) => imported |= import,
            None => other = true,
        }
    });
    (imported && !other).then_some(Gone::AtRuntime)
}

/// [`gone`] for the side that moved the name, where only that matters.
fn gone_in_side(f: &FileAnalysis, x: usize, name: &str) -> Option<()> {
    // The usual case: the merge took the side's version.
    if f.src[x] == f.src[MERGED] {
        return Some(());
    }
    gone(f, x, name).map(|_| ())
}

/// Whether the identifier `node` is in an import under `if TYPE_CHECKING:`
/// (`Some(true)`) or in a type annotation (`Some(false)`).
fn typing_use(node: Node, src: &str) -> Option<bool> {
    let mut annotation = false;
    let mut above = node.parent();
    while let Some(n) = above {
        match n.kind() {
            "import_statement" | "import_from_statement" => {
                return (context_of(n, src) == Context::Typing).then_some(true);
            }
            "type" => annotation = true,
            // `type name = int` binds the name.
            "type_alias_statement" => return None,
            _ => {}
        }
        above = n.parent();
    }
    annotation.then_some(false)
}

/// What surely binds `name` at the top level of version `v` of `f`.
fn binding(f: &FileAnalysis, v: usize, name: &str) -> Option<Binding> {
    let src = f.src[v];
    let tree = f.tree(v)?;
    let named = |n: Node, field: &str| {
        n.child_by_field_name(field)
            .is_some_and(|n| text(n, src) == Some(name))
    };
    let mut found = None;
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let binds = match statement.kind() {
            "function_definition" | "class_definition" => {
                named(statement, "name").then_some(Binding::Own)
            }
            "decorated_definition" => statement
                .child_by_field_name("definition")
                .is_some_and(|d| named(d, "name"))
                .then_some(Binding::Own),
            "expression_statement" => statement
                .named_child(0)
                .is_some_and(|a| {
                    a.kind() == "assignment"
                        && a.child_by_field_name("right").is_some()
                        && named(a, "left")
                })
                .then_some(Binding::Own),
            "import_statement" | "import_from_statement" => {
                let from = statement.kind() == "import_from_statement";
                let mut items = statement.walk();
                let binds = statement
                    .children_by_field_name("name", &mut items)
                    .any(|item| match item.kind() {
                        "aliased_import" => named(item, "alias"),
                        // `import a.b` binds `a`.
                        _ => {
                            let first = item.named_child(0);
                            (from || item.named_child_count() == 1)
                                && first.is_some_and(|n| text(n, src) == Some(name))
                        }
                    });
                binds.then_some(Binding::Import)
            }
            "delete_statement" if text(statement, src).map_or(true, |t| t.contains(name)) => {
                return None;
            }
            _ => None,
        };
        // An own definition beside an import needs the stronger proof.
        if binds.is_some() && found != Some(Binding::Own) {
            found = binds;
        }
    }
    found
}

/// Whether version `v` of the `__init__.py` `f` has an import that says `name`
/// is a submodule: `from .name import ..`, `from . import name`, `import
/// a.name`, `from a import name`.
fn imports_submodule(f: &FileAnalysis, v: usize, name: &str) -> bool {
    let src = f.src[v];
    let (Some(tree), Some(path)) = (f.tree(v), f.path) else {
        return true;
    };
    let package = module_path(path).map_or("", last_part);
    let ends_with = |n: Node, part: &str| {
        text(n, src).is_some_and(|t| t.rsplit('.').next().map(str::trim) == Some(part))
    };
    let mut found = false;
    walk(&tree, |n| match n.kind() {
        "import_statement" | "import_from_statement" => {
            let module = n.child_by_field_name("module_name");
            found |= module.is_some_and(|m| ends_with(m, name));
            // `.` and the package's own name hold submodules.
            let own = module.map_or(true, |m| ends_with(m, "") || ends_with(m, package));
            let mut cursor = n.walk();
            for item in n.children_by_field_name("name", &mut cursor) {
                let target = item.child_by_field_name("name").unwrap_or(item);
                found |= own && ends_with(target, name);
            }
        }
        _ => {}
    });
    found
}

fn context_of(import: Node, src: &str) -> Context {
    let mut context = Context::Plain;
    let mut child = import;
    while let Some(n) = child.parent() {
        let guarded = match n.kind() {
            "try_statement" => {
                let mut cursor = n.walk();
                let mut clauses = n.children(&mut cursor);
                clauses.any(|c| c.kind().starts_with("except"))
            }
            "with_statement" => {
                let mut cursor = n.walk();
                let clause = n
                    .children(&mut cursor)
                    .find(|c| c.kind() == "with_clause")
                    .and_then(|c| text(c, src));
                // `pytest.raises`, `assertRaises`, `contextlib.suppress`
                clause.map_or(true, |t| {
                    ["suppress", "aises", "ImportError", "ModuleNotFoundError"]
                        .iter()
                        .any(|word| t.contains(word))
                })
            }
            "if_statement" => {
                context = Context::Typing;
                !is_typing_body(n, child, src)
            }
            "match_statement" => true,
            _ => false,
        };
        if guarded {
            return Context::Guarded;
        }
        child = n;
    }
    context
}

/// Whether `body` is that of `statement`, a plain `if TYPE_CHECKING:` without
/// another branch.
fn is_typing_body(statement: Node, body: Node, src: &str) -> bool {
    let field = |name: &str| statement.child_by_field_name(name);
    field("consequence") == Some(body)
        && field("alternative").is_none()
        && matches!(
            field("condition").and_then(|c| text(c, src)),
            Some("TYPE_CHECKING" | "typing.TYPE_CHECKING")
        )
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    const READS: &str = "from p import a\n\na.load()\n";
    const DOTTED: &str = "import p.a\n\np.a.load()\n";
    const HOME: &str = "import os\n\n\ndef load():\n    return 1\n\n\ndef keep():\n    return 2\n";
    const KEEP: &str = "import os\n\n\ndef keep():\n    return 2\n";
    const LOAD: &str = "def load():\n    return 1\n";

    fn analyzed<'a>(versions: [(&'a str, [&'a str; 4]); 3]) -> Vec<FileAnalysis<'a>> {
        versions
            .into_iter()
            .map(|(path, [base, ours, theirs, merged])| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).expect("it parses")
            })
            .collect()
    }

    /// Our side turns `p/a.py` from [`HOME`] into `home` and `p/b.py` into
    /// `other`, theirs adds the file `reader`: a new one, so it is no home whose
    /// imports our files are walked for.
    fn files<'a>(home: &'a str, other: &'a str, reader: &'a str) -> Vec<FileAnalysis<'a>> {
        analyzed([
            ("p/a.py", [HOME, home, HOME, home]),
            ("p/b.py", ["", other, "", other]),
            ("main.py", ["", "", reader, reader]),
        ])
    }

    /// The most source bytes re-parsed at once by [`run`], and its findings.
    fn cost(home: &str, other: &str, reader: &str) -> (usize, usize) {
        let files = files(home, other, reader);
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (peak, out.len())
    }

    #[test]
    fn reads_no_home_that_lost_no_name() {
        const { assert!(HOME.len() > READS.len()) };
        // Only the imports of the reader, as before the check of reads.
        assert_eq!(cost(&HOME.replace('1', "3"), LOAD, READS), (READS.len(), 0));
        // One tree at a time when a name is gone.
        assert_eq!(cost(KEEP, LOAD, READS), (HOME.len(), 1));
    }

    #[test]
    fn reads_no_home_that_lost_no_name_for_a_dotted_read() {
        const { assert!(HOME.len() > DOTTED.len()) };
        let changed = HOME.replace('1', "3");
        assert_eq!(cost(&changed, LOAD, DOTTED), (DOTTED.len(), 0));
        assert_eq!(cost(KEEP, LOAD, DOTTED), (HOME.len(), 1));
    }

    #[test]
    fn tells_what_may_be_python() {
        for text in [
            "def f(:\n",
            "# a comment\n\nX = (\n",
            "load\nX = 1\n",
            "<<<<<<< ours\nX = 1\n",
        ] {
            assert!(maybe_python(text), "{text}");
        }
        for text in [
            "",
            "\n# only a comment\n",
            "{\n  \"a\": 1\n}\n",
            "# a comment\n[tool]\nx = 1\n",
            "<a>b c</a>\n",
            "Pet\ngetPet\n",
        ] {
            assert!(!maybe_python(text), "{text}");
        }
    }

    #[test]
    fn a_home_may_lose_a_definition_or_an_import() {
        let may_lose = |home: &str| {
            let files = files(home, "", READS);
            may_lose_name(&files[0], (OURS, THEIRS))
        };
        assert!(!may_lose(HOME));
        assert!(!may_lose(&HOME.replace('1', "3")));
        assert!(!may_lose(&format!("{HOME}\n\ndef more():\n    return 3\n")));
        assert!(may_lose(KEEP));
        assert!(may_lose(&HOME.replace("import os\n", "")));
        assert!(may_lose(&HOME.replace("import os", "import sys")));
    }
}
