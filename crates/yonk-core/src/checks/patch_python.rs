//! `patch("a.load")` in a new Python test after the other side renamed or
//! removed `load` from the module `a` (bead yonk-1lp83.222), and the same for
//! `patch("a.K.run")`, `patch.dict("a.CFG", ..)` and
//! `monkeypatch.setattr(a, "load", ..)` (bead yonk-1lp83.375). Git merges the
//! two clean, and the mock raises when the test runs.
//!
//! # What is reported
//!
//! One side takes a top-level function, class or constant out of the file of
//! the module, the *home*, or a method or attribute out of the body of a
//! top-level class there. The other side adds one of these to another file:
//!
//! - `patch("a.load")`, `mock.patch(..)` or `unittest.mock.patch(..)` as a
//!   `with` item, as a decorator or `.start()`ed, also by way of a name:
//!   `self.p = patch(..)` and `self.p.start()`;
//! - `patch("a.K.run")`, the same for the member `run` of the class `K`;
//! - `patch.dict("a.CFG", ..)`, the same for a top-level constant that may be
//!   a dict;
//! - `monkeypatch.setattr("a.load", value)` in a function with a parameter
//!   `monkeypatch`;
//! - `monkeypatch.setattr(a, "load", value)` there, below one top-level
//!   `import a`.
//!
//! The path is a plain string that leads to one file of the merge. No Python
//! file of the side that took the name out has that string, or mocks something
//! with `, "load"`: that mock was broken before the merge.
//!
//! # Doubt
//!
//! `validate` rejects an entity merge on a finding, so any doubt means none:
//!
//! - The call may create the name (`create`, `raising`, a fourth argument, `*`),
//!   or its string is an f-string, has an escape or is put together.
//! - The home may still have the name: it uses it, has a star import, or
//!   something like `__getattr__` or `globals()` ([`DYNAMIC`]).
//! - Every module has the name, or `mock` creates it: `patch("a.open")` works
//!   without an `open` in `a` ([`ALWAYS_THERE`]).
//! - The path may lead elsewhere: another file fits it, changed or not, its top
//!   module is one of the standard library ([`STANDARD`]), or the `__init__.py`
//!   of a package on the way mentions the next part.
//! - A merged file that mentions the name may set it (`x.load = f`,
//!   `type(x).run = f`, `setattr`, `__setattr__`, `create=True`), or some file
//!   mentions `sys.modules`.
//! - The call may not run, or may fail on purpose: below an `if`, a `lambda`, a
//!   `try` with an `except` or a `with` that expects an error, or in a test that
//!   is or may be skipped ([`runs`]).
//! - `patch`, `mock`, `unittest` or `monkeypatch` may be another one ([`Roots`]).
//! - The `a` of `setattr(a, "load", ..)` may be something else than the module:
//!   another import, a parameter or an assignment binds it, a string ends in
//!   `.a`, or it is passed on ([`is_the_module`]).
//! - The class may get the member in another way: it has a base, a metaclass, a
//!   decorator, type parameters, `__slots__` or `__getattr__`, its body still
//!   uses the name, or its file does more with the class than call it, read its
//!   attributes or name it in a type ([`Class`]). A string `"K"` or `".K"`
//!   anywhere, in an `__all__` too, may replace the class.
//!
//! # Limits
//!
//! Still missed: a member of a class that was itself renamed, an inherited one
//! or one of a nested class, `monkeypatch.setattr("a.K.run", ..)`, `patch.dict`
//! of a class attribute or of an object (`patch.dict(a.CFG, ..)`),
//! `monkeypatch.setattr` of a module under `import p.a`, `from p import a` or
//! an alias, `patch.object(a, "load")`, a name of an `__init__.py`, one that
//! was only imported or came from a tuple assignment, a module that was deleted
//! or emptied, `patch` under an alias (`import unittest.mock as mock` too),
//! `mocker.patch`, `monkeypatch.delattr`, `enterContext(patch(..))`, a patcher
//! that a later `with p:` enters, and a mock in the home itself. Of the files
//! the merge did not change, only the paths and the `__init__.py` files on the
//! way are seen, so one that sets the name is not.
//!
//! # Cost
//!
//! The entities tell whether a name was lost, and the texts whether the other
//! side added a `.load"`, a `.K.run"`, or a `"load"` in a file that has
//! `monkeypatch.setattr` and the name of the module. Only then is a tree walked:
//! the merged one of the file with the mock first, and for a member those of the
//! home, one at a time. The repository is asked last, for a mock that nothing
//! else speaks against.

use super::{mentions, strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, MergeSide};
use super::{RepoFiles, BASE, MERGED, OURS, THEIRS};
use crate::entity::EntityKind;
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Words with which a module may bind names unseen.
const DYNAMIC: [&str; 7] = [
    "__getattr__",
    "__dict__",
    "globals",
    "locals",
    "vars",
    "setattr",
    "exec",
];

/// Words of a test file that may keep any of its tests from running.
const SKIPS_FILE: [&str; 4] = ["importorskip", "allow_module_level", "SkipTest", "__test__"];

/// The names every module has, and the builtins, which `mock.patch` creates in a
/// module by itself.
const ALWAYS_THERE: &str = "\
    ArithmeticError AssertionError AttributeError BaseException BaseExceptionGroup \
    BlockingIOError BrokenPipeError BufferError BytesWarning ChildProcessError \
    ConnectionAbortedError ConnectionError ConnectionRefusedError ConnectionResetError \
    DeprecationWarning EOFError Ellipsis EncodingWarning EnvironmentError Exception \
    ExceptionGroup False FileExistsError FileNotFoundError FloatingPointError FutureWarning \
    GeneratorExit IOError ImportError ImportWarning IndentationError IndexError \
    InterruptedError IsADirectoryError KeyError KeyboardInterrupt LookupError MemoryError \
    ModuleNotFoundError NameError None NotADirectoryError NotImplemented NotImplementedError \
    OSError OverflowError PendingDeprecationWarning PermissionError ProcessLookupError \
    PythonFinalizationError RecursionError ReferenceError ResourceWarning RuntimeError \
    RuntimeWarning StopAsyncIteration StopIteration SyntaxError SyntaxWarning SystemError \
    SystemExit TabError TimeoutError True TypeError UnboundLocalError UnicodeDecodeError \
    UnicodeEncodeError UnicodeError UnicodeTranslateError UnicodeWarning UserWarning \
    ValueError Warning ZeroDivisionError __annotations__ __builtins__ __cached__ __dict__ \
    __doc__ __file__ __loader__ __name__ __package__ __path__ __spec__ abs aiter all anext any \
    ascii bin bool breakpoint bytearray bytes callable chr classmethod compile complex \
    copyright credits delattr dict dir divmod enumerate eval exec exit filter float format \
    frozenset getattr globals hasattr hash help hex id input int isinstance issubclass iter \
    len license list locals map max memoryview min next object oct open ord pow print property \
    quit range repr reversed round set setattr slice sorted staticmethod str sum super tuple \
    type vars zip";

/// The top-level modules of the standard library: a test may get that module, and
/// not a file with its name.
const STANDARD: &str = "\
    abc annotationlib antigravity argparse array ast asynchat asyncio asyncore atexit base64 \
    bdb binascii bisect builtins bz2 cProfile calendar cmath cmd code codecs codeop \
    collections colorsys compileall compression concurrent configparser contextlib contextvars \
    copy copyreg csv ctypes curses dataclasses datetime dbm decimal difflib dis distutils \
    doctest email encodings ensurepip enum errno faulthandler fcntl filecmp fileinput fnmatch \
    fractions ftplib functools gc genericpath getopt getpass gettext glob graphlib grp gzip \
    hashlib heapq hmac html http idlelib imaplib imp importlib inspect io ipaddress itertools \
    json keyword linecache locale logging lzma mailbox marshal math mimetypes mmap \
    modulefinder msvcrt multiprocessing netrc nt ntpath nturl2path numbers opcode operator \
    optparse os pathlib pdb pickle pickletools pkgutil platform plistlib poplib posix \
    posixpath pprint profile pstats pty pwd py_compile pyclbr pydoc pydoc_data pyexpat queue \
    quopri random re readline reprlib resource rlcompleter runpy sched secrets select \
    selectors shelve shlex shutil signal site smtpd smtplib socket socketserver sqlite3 \
    sre_compile sre_constants sre_parse ssl stat statistics string stringprep struct \
    subprocess symtable sys sysconfig syslog tabnanny tarfile tempfile termios textwrap this \
    threading time timeit tkinter token tokenize tomllib trace traceback tracemalloc tty \
    turtle turtledemo types typing unicodedata unittest urllib uuid venv warnings wave weakref \
    webbrowser winreg winsound wsgiref xml xmlrpc zipapp zipfile zipimport zlib zoneinfo";

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let homes: Vec<Home> = (0..files.len())
            .filter_map(|file| Home::new(files, file, side))
            .collect();
        if homes.is_empty() {
            continue;
        }
        let merge = Merge {
            files,
            opaque,
            repo,
            side,
            homes,
            listed: OnceCell::new(),
        };
        merge.check(out);
    }
}

/// A module that lost names.
struct Home<'f> {
    file: usize,
    path: &'f str,
    /// The top-level names that one side took out and the merge lacks.
    lost: Vec<&'f str>,
    /// The same for the members of a top-level class that is still there, each
    /// as `K.run`.
    members: Vec<&'f str>,
}

impl<'f> Home<'f> {
    /// `None` if `side` took no name out of the file. Reads no tree.
    fn new(files: &'f [FileAnalysis], file: usize, side: MergeSide) -> Option<Self> {
        let (x, y) = (side.version(), side.other().version());
        let f = files.get(file)?;
        let path = f.path.filter(|p| p.ends_with(".py") && !is_init(p))?;
        if f.src[x] == f.src[BASE]
            || f.src[MERGED] == f.src[y]
            || f.src[MERGED].is_empty()
            || !readable(f)
        {
            return None;
        }
        let mut lost: Vec<&str> = f.defs[BASE]
            .keys()
            .map(String::as_str)
            .filter(|name| {
                !name.contains(['.', '/'])
                    && !f.defs[x].contains_key(*name)
                    && !f.defs[MERGED].contains_key(*name)
                    && !in_list(ALWAYS_THERE, name)
                    && binds(f, BASE, name)
                    && binds(f, y, name)
            })
            .collect();
        lost.sort_unstable();
        let mut members: Vec<&str> = f.defs[BASE]
            .keys()
            .map(String::as_str)
            .filter(|member| {
                member.split_once('.').is_some_and(|(class, name)| {
                    !class.contains('/')
                        && !name.contains(['.', '/'])
                        // Every class has these.
                        && !name.starts_with("__")
                        && name != "mro"
                        && f.defs[y].contains_key(*member)
                        && !f.defs[x].contains_key(*member)
                        && !f.defs[MERGED].contains_key(*member)
                        && f.defs.iter().all(|defs| defs.get(class) == Some(&1))
                })
            })
            .collect();
        members.sort_unstable();
        (!lost.is_empty() || !members.is_empty()).then_some(Home {
            file,
            path,
            lost,
            members,
        })
    }

    /// The name of the module in its package.
    fn stem(&self) -> &'f str {
        let name = self.path.rsplit('/').next().unwrap_or(self.path);
        name.strip_suffix(".py").unwrap_or(name)
    }
}

/// Whether version `v` of `f` surely gives its top-level `name` a value:
/// `name: int` does not, nor does a definition that `del name` may follow.
fn binds(f: &FileAnalysis, v: usize, name: &str) -> bool {
    let src = f.src[v];
    !src.contains(&format!("del {name}"))
        && f.entities[v].iter().any(|e| {
            strip_dup_suffix(&e.name) == name
                && match e.kind {
                    EntityKind::Function | EntityKind::Class | EntityKind::Type => true,
                    EntityKind::Constant => src.get(e.span.clone()).is_some_and(has_value),
                    _ => false,
                }
        })
}

/// Whether the assignment `text` has an `=` outside of brackets.
fn has_value(text: &str) -> bool {
    value(text).is_some()
}

/// What follows the first `=` outside of brackets in the assignment `text`.
fn value(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    let (at, _) = text.char_indices().find(|(_, c)| {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        *c == '=' && depth == 0
    })?;
    text.get(at + 1..)
}

/// Whether the top-level `name` in version `v` of `f` is a constant that
/// `patch.dict` may take: any other raises there already.
fn may_be_dict(f: &FileAnalysis, v: usize, name: &str) -> bool {
    let mut found = f.entities[v]
        .iter()
        .filter(|e| strip_dup_suffix(&e.name) == name)
        .peekable();
    found.peek().is_some()
        && found.all(|e| {
            // The comments above are part of the entity.
            let mut text = f.src[v].get(e.span.clone()).unwrap_or("").trim_start();
            while text.starts_with('#') {
                text = text
                    .split_once('\n')
                    .map_or("", |(_, rest)| rest)
                    .trim_start();
            }
            e.kind == EntityKind::Constant
                && value(text).is_some_and(|value| starts_like_dict(value.trim_start()))
        })
}

/// Whether the expression `value` starts with a `{` or with a name that is no
/// constant, keyword or prefix of a string.
fn starts_like_dict(value: &str) -> bool {
    let after = value.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_');
    let word = value.strip_suffix(after).unwrap_or("");
    value.starts_with('{')
        || (word.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && !matches!(word, "None" | "True" | "False" | "lambda" | "not")
            && !after.starts_with(['"', '\'']))
}

/// The merge, for the names that `side` took out.
struct Merge<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    opaque: &'f [&'f str],
    repo: Option<&'f dyn RepoFiles>,
    side: MergeSide,
    homes: Vec<Home<'f>>,
    /// The files of the repository that are none of the merge and may be a home
    /// or a package; `None` inside if they are not known.
    listed: OnceCell<Option<Vec<String>>>,
}

impl Merge<'_, '_> {
    fn check(&self, out: &mut Vec<Finding>) {
        let y = self.side.other().version();
        let before = out.len();
        for (file, f) in self.files.iter().enumerate() {
            if f.path.is_none()
                || f.lang != Language::Python
                || f.src[y] == f.src[BASE]
                || !["patch", "setattr"]
                    .iter()
                    .any(|w| f.src[MERGED].contains(w))
                || !readable(f)
            {
                continue;
            }
            let wanted = self.wanted(file, f);
            if wanted.is_empty() {
                continue;
            }
            let mut tried = HashSet::new();
            let mut done = HashSet::new();
            for mock in mocks(f, &wanted) {
                if !tried.insert((mock.target, mock.dict)) {
                    continue;
                }
                let Some((home, root, place)) = self.place_of(&mock, f.path.unwrap_or("")) else {
                    continue;
                };
                // Not by this check: another module may have lost the name too.
                let reported = out.iter().take(before).any(|o| {
                    o.kind == FindingKind::BrokenReference
                        && o.path.as_deref() == f.path
                        && o.symbol == place.name
                });
                if !reported
                    && !done.contains(&place)
                    && self.is_added(f, &mock, &place)
                    && self.is_broken(home, root, &place, mock.dict)
                {
                    done.insert(place);
                    out.push(Finding {
                        path: f.path.map(str::to_string),
                        kind: FindingKind::BrokenReference,
                        symbol: place.name.to_string(),
                        side: Some(self.side),
                        message: self.message(&mock, &place),
                    });
                }
            }
        }
    }

    /// What the other side may have added a mock of to `f`, the file `file`, by
    /// the texts alone.
    fn wanted(&self, file: usize, f: &FileAnalysis) -> Wanted<'_> {
        let y = self.side.other().version();
        let more = |count: &dyn Fn(&str) -> usize| {
            count(f.src[MERGED]) > 0 && count(f.src[y]) > count(f.src[BASE])
        };
        let mut wanted = Wanted::default();
        let sets = f.src[MERGED].contains("monkeypatch.setattr");
        for home in self.homes.iter().filter(|home| home.file != file) {
            let all = home.lost.iter().chain(&home.members);
            wanted
                .paths
                .extend(all.filter(|end| more(&|src| quoted_ends(src, end))));
            if sets && !home.lost.is_empty() && mentions(f.src[MERGED], home.stem()) {
                let lost = home.lost.iter();
                wanted
                    .names
                    .extend(lost.filter(|name| more(&|src| quoted(src, name))));
            }
        }
        wanted
    }

    fn message(&self, mock: &Mock, place: &Place) -> String {
        let Place { module, name, .. } = place;
        let of = match place.class {
            Some(class) => format!("class `{class}` in module `{module}`"),
            None => format!("module `{module}`"),
        };
        let target = match mock.target {
            Target::Path(path) => format!("\"{path}\""),
            Target::Object { module, name } => format!("{module}, \"{name}\""),
        };
        format!(
            "{} renamed or removed `{name}` of {of}, but {} added `{}({target})` that the \
             merge kept",
            self.side.name(),
            self.side.other().name(),
            mock.function,
        )
    }

    /// What `mock`, in a test at `importer`, replaces, if a home lost it: also
    /// that home and the path before its module's.
    fn place_of<'m>(
        &self,
        mock: &Mock<'m>,
        importer: &str,
    ) -> Option<(&Home<'_>, &str, Place<'m>)> {
        let (module, name) = match mock.target {
            Target::Path(path) => path.rsplit_once('.')?,
            Target::Object { module, name } => (module, name),
        };
        let top = self.home_of(&module.replace('.', "/"), importer);
        if let Some((home, root)) = top.filter(|(home, _)| home.lost.contains(&name)) {
            let class = None;
            return Some((
                home,
                root,
                Place {
                    module,
                    class,
                    name,
                },
            ));
        }
        if mock.dict || mock.function == "monkeypatch.setattr" {
            return None;
        }
        // No file may be the module `a.K`.
        let whole = module.replace('.', "/");
        let (module, class) = module.rsplit_once('.')?;
        let is_module = |f: &FileAnalysis| f.path.is_some_and(|p| root_of(p, &whole).is_some());
        if self.files.iter().any(is_module) {
            return None;
        }
        let (home, root) = self.home_of(&module.replace('.', "/"), importer)?;
        let lost = |member: &&str| member.split_once('.') == Some((class, name));
        let class = Some(class);
        home.members.iter().any(lost).then_some((
            home,
            root,
            Place {
                module,
                class,
                name,
            },
        ))
    }

    /// Whether the other side added `mock` to `f`, and the side that took the
    /// name out had no such mock: that one was broken before the merge.
    fn is_added(&self, f: &FileAnalysis, mock: &Mock, place: &Place) -> bool {
        let (x, y) = (self.side.version(), self.side.other().version());
        let path = match place.class {
            Some(class) => format!("{}.{class}.{}", place.module, place.name),
            None => format!("{}.{}", place.module, place.name),
        };
        let more = |text: &str| quoted(f.src[y], text) > quoted(f.src[BASE], text);
        let added = match mock.target {
            Target::Path(path) => more(path),
            Target::Object { name, .. } => more(name),
        };
        added
            && !self.files.iter().any(|g| {
                let src = g.src[x];
                g.lang == Language::Python
                    && (quoted(src, &path) > 0
                        || (["patch", "setattr"].iter().any(|w| src.contains(w))
                            && is_later_argument(src, place.name)))
            })
    }

    /// Whether `home`, below `root`, surely lacks `place` in the merge, and the
    /// mock worked before.
    fn is_broken(&self, home: &Home, root: &str, place: &Place, dict: bool) -> bool {
        let (x, y) = (self.side.version(), self.side.other().version());
        let Some(h) = self.files.get(home.file) else {
            return false;
        };
        let lacks = match place.class {
            Some(class) => class_lacks(h, x, y, class, place.name),
            None => surely_lacks(h, x, place.name) && (!dict || may_be_dict(h, y, place.name)),
        };
        lacks && !self.may_be_set(place) && self.is_only_file(root, &place.module.replace('.', "/"))
    }

    /// The home that `module` (`a/b`) means for a test at `importer`, and the
    /// path before the module's. `None` if another file of the merge fits, even
    /// one that is empty or gone.
    fn home_of(&self, module: &str, importer: &str) -> Option<(&Home<'_>, &str)> {
        let top = module.split('/').next().unwrap_or(module);
        if in_list(STANDARD, top) {
            return None;
        }
        let mut fitting = self.files.iter().enumerate().filter_map(|(i, f)| {
            let root = root_of(f.path?, module)?;
            Some((i, root))
        });
        let (Some((file, root)), None) = (fitting.next(), fitting.next()) else {
            return None;
        };
        let home = self.homes.iter().find(|home| home.file == file)?;
        is_root(root, module, importer).then_some((home, root))
    }

    /// Whether something in the merge may set the name of `place` on a module or
    /// class, or replace a module or the class.
    fn may_be_set(&self, place: &Place) -> bool {
        let name = place.name;
        self.opaque.iter().any(|text| {
            text.contains("sys.modules")
                || has_attribute(text, name)
                || place.class.is_some_and(|class| has_attribute(text, class))
        }) || self.files.iter().any(|f| {
            let src = f.src[MERGED];
            if src.contains("sys.modules") {
                return true;
            }
            if f.lang != Language::Python {
                return false;
            }
            match place.class {
                Some(class) if mentions(src, class) => {
                    quoted(src, class) > 0 || quoted_ends(src, class) > 0 || sets(f, &[name, class])
                }
                _ => mentions(src, name) && sets(f, &[name]),
            }
        })
    }

    /// Whether the repository has no other file for `module` below any root, and
    /// no package on the way from `root` gives the next part another meaning.
    fn is_only_file(&self, root: &str, module: &str) -> bool {
        let listed: &[String] = match self.repo {
            None => &[],
            Some(repo) => {
                let Some(listed) = self.listed.get_or_init(|| self.list(repo)) else {
                    return false;
                };
                listed
            }
        };
        if listed.iter().any(|p| root_of(p, module).is_some()) {
            return false;
        }
        let mut wanted = Vec::new();
        let mut next_parts = Vec::new();
        for (at, _) in module.match_indices('/') {
            let (Some(package), Some(rest)) = (module.get(..at), module.get(at + 1..)) else {
                return false;
            };
            let next = rest.split('/').next().unwrap_or(rest);
            let init = format!("{root}{package}/__init__.py");
            if let Some(f) = self.files.iter().find(|f| f.path == Some(init.as_str())) {
                if may_rebind(f.src[MERGED], next) {
                    return false;
                }
            } else if listed.contains(&init) {
                wanted.push(init);
                next_parts.push(next);
            }
        }
        let Some(repo) = self.repo.filter(|_| !wanted.is_empty()) else {
            return true;
        };
        let texts = repo.read(&wanted);
        texts.len() == wanted.len()
            && texts
                .iter()
                .zip(next_parts)
                .all(|(text, next)| text.as_deref().is_some_and(|text| !may_rebind(text, next)))
    }

    fn list(&self, repo: &dyn RepoFiles) -> Option<Vec<String>> {
        let names: BTreeSet<&str> = self
            .homes
            .iter()
            .map(|home| home.path.rsplit('/').next().unwrap_or(home.path))
            .chain(["__init__.py"])
            .collect();
        let names: Vec<String> = names.into_iter().map(str::to_string).collect();
        // The listed tree may be older than the merge.
        let in_merge: HashSet<&str> = self.files.iter().filter_map(|f| f.path).collect();
        let mut listed = repo.files_named(&names)?;
        listed.retain(|p| !in_merge.contains(p.as_str()));
        Some(listed)
    }
}

/// Whether the home `f` lacks `name` in the merge and in version `x`, whatever
/// it does.
fn surely_lacks(f: &FileAnalysis, x: usize, name: &str) -> bool {
    [MERGED, x].iter().all(|&v| {
        let src = f.src[v];
        (v != MERGED && src == f.src[MERGED])
            || (binds_openly(src) && f.bare_refs(v, name) == Some(0))
    })
}

/// Whether a module with this text binds no names unseen.
fn binds_openly(src: &str) -> bool {
    !has_star_import(src)
        && !src.contains("sys.modules")
        && !src.contains("__setattr__")
        && !DYNAMIC.iter().any(|word| mentions(src, word))
}

/// Whether the class `class` of the home `f` has the member `name` in base and
/// in version `y`, and lacks it in the merge and in version `x`, whatever the
/// file does. Reads one tree at a time.
fn class_lacks(f: &FileAnalysis, x: usize, y: usize, class: &str, name: &str) -> bool {
    let is = |v: usize, there: bool| {
        let src = f.src[v];
        f.tree(v).is_some_and(|tree| {
            Class::find(&tree, src, class).is_some_and(|found| match there {
                true => found.defines(name),
                false => found.lacks(name),
            })
        })
    };
    [MERGED, x].iter().all(|&v| binds_openly(f.src[v]))
        && is(MERGED, false)
        && (f.src[x] == f.src[MERGED] || is(x, false))
        && is(BASE, true)
        && (f.src[y] == f.src[BASE] || is(y, true))
}

/// A top-level class whose members are only those of its body.
struct Class<'t, 's> {
    tree: &'t Tree,
    src: &'s str,
    name: &'s str,
    body: Node<'t>,
}

impl<'t, 's> Class<'t, 's> {
    /// `None` if there is no such class, or something else may bind the name or
    /// change the class.
    fn find(tree: &'t Tree, src: &'s str, name: &'s str) -> Option<Self> {
        let mut classes = children(tree.root_node())
            .into_iter()
            .filter(|n| n.kind() == "class_definition" && field_text(*n, "name", src) == name);
        let (Some(class), None) = (classes.next(), classes.next()) else {
            return None;
        };
        let has_base = class
            .child_by_field_name("superclasses")
            .is_some_and(|bases| bases.named_child_count() > 0);
        let whole = text(class, src);
        if has_base
            || class.child_by_field_name("type_parameters").is_some()
            || whole.contains("__slots__")
            || whole.contains("__getattr__")
        {
            return None;
        }
        let own = class.child_by_field_name("name");
        let mut plain = true;
        walk(tree, |node| {
            if node.kind() == "identifier" && text(node, src) == name && Some(node) != own {
                plain &= only_reads_class(node);
            }
        });
        let body = class.child_by_field_name("body").filter(|_| plain)?;
        Some(Class {
            tree,
            src,
            name,
            body,
        })
    }

    /// Whether a statement of the body surely gives the class a member `name`.
    fn defines(&self, name: &str) -> bool {
        !text(self.body, self.src).contains(&format!("del {name}"))
            && children(self.body).into_iter().any(|member| {
                let definition = match member.kind() {
                    "decorated_definition" => member.child_by_field_name("definition"),
                    "expression_statement" => member.named_child(0),
                    _ => Some(member),
                };
                definition.is_some_and(|d| match d.kind() {
                    "function_definition" | "class_definition" => {
                        field_text(d, "name", self.src) == name
                    }
                    "assignment" => {
                        field_text(d, "left", self.src) == name
                            && d.child_by_field_name("right").is_some()
                    }
                    _ => false,
                })
            })
    }

    /// Whether nothing in the body may bind `name`, and the file has no
    /// `K.name`, which would set it or was broken before the merge.
    fn lacks(&self, name: &str) -> bool {
        let (src, body) = (self.src, self.body.byte_range());
        let mut lacks = true;
        walk(self.tree, |node| {
            if node.kind() == "identifier" && text(node, src) == name {
                lacks &= match node.parent() {
                    Some(p) if p.child_by_field_name("attribute") == Some(node) => {
                        field_text(p, "object", src) != self.name
                    }
                    Some(p) if is_keyword_name(p, node) => true,
                    _ => !body.contains(&node.start_byte()),
                };
            }
        });
        lacks
    }
}

/// Whether the use `name` of a class calls it, reads or sets an attribute of it
/// or names it in a type: nothing that binds the name or gets the class.
fn only_reads_class(name: Node) -> bool {
    let Some(parent) = name.parent() else {
        return false;
    };
    if parent.child_by_field_name("function") == Some(name)
        || parent.child_by_field_name("object") == Some(name)
    {
        return true;
    }
    let mut at = Some(parent);
    while let Some(node) = at {
        match node.kind() {
            "type" => return true,
            "generic_type" | "type_parameter" | "union_type" | "binary_operator" | "subscript" => {
                at = node.parent();
            }
            _ => return false,
        }
    }
    false
}

fn is_keyword_name(argument: Node, name: Node) -> bool {
    argument.kind() == "keyword_argument" && argument.child_by_field_name("name") == Some(name)
}

/// Whether the `__init__.py` with this text may bind `next` to something else
/// than the submodule.
fn may_rebind(text: &str, next: &str) -> bool {
    mentions(text, next) || has_star_import(text) || DYNAMIC.iter().any(|word| mentions(text, word))
}

fn has_star_import(src: &str) -> bool {
    src.split("import")
        .skip(1)
        .any(|rest| rest.trim_start().starts_with('*'))
}

/// Whether the merged Python file `f`, which mentions one of `names`, may set or
/// delete one as an attribute, or mock it whether or not it is there.
fn sets(f: &FileAnalysis, names: &[&str]) -> bool {
    let src = f.src[MERGED];
    let creates = src
        .split("create")
        .skip(1)
        .any(|rest| rest.trim_start().starts_with('='));
    if creates
        || src.contains("__setattr__")
        || mentions(src, "__dict__")
        || mentions(src, "raising")
    {
        return true;
    }
    if !names.iter().any(|name| has_attribute(src, name)) && !mentions(src, "setattr") {
        return false;
    }
    let Some(tree) = f.tree(MERGED).filter(|_| f.tree_ok(MERGED)) else {
        return true;
    };
    let mut found = false;
    walk(&tree, |node| {
        bindings(node, |leaf| {
            found |=
                leaf.kind() == "attribute" && names.contains(&field_text(leaf, "attribute", src));
        });
        // The grammar reads `type(x).name = 1` as an alias, like `type X = int`,
        // and `type(x).name: int = 1` as one with a bound.
        if node.kind() == "type_alias_statement" {
            let target = field_text(node, "left", src);
            found |= names.iter().any(|name| has_attribute(target, name));
        }
        if node.kind() == "identifier" && text(node, src) == "setattr" {
            found |= !node
                .parent()
                .is_some_and(|p| text(p, src) == "monkeypatch.setattr");
        }
    });
    found
}

/// Whether `text` has a `.name`.
fn has_attribute(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text.get(..at).unwrap_or("").trim_end();
        let after = text.get(at + name.len()..).unwrap_or("");
        before.ends_with('.') && !after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
    })
}

/// How often `text` has a string that ends in `.name`.
fn quoted_ends(text: &str, name: &str) -> usize {
    ['"', '\'']
        .iter()
        .map(|quote| text.matches(&format!(".{name}{quote}")).count())
        .sum()
}

/// How often `text` has the string `path`.
fn quoted(text: &str, path: &str) -> usize {
    ['"', '\'']
        .iter()
        .map(|quote| text.matches(&format!("{quote}{path}{quote}")).count())
        .sum()
}

/// Whether `text` has the string `name` after a comma, as in `setattr(a, "name"`.
fn is_later_argument(text: &str, name: &str) -> bool {
    ['"', '\''].iter().any(|quote| {
        text.match_indices(&format!("{quote}{name}{quote}"))
            .any(|(at, _)| text.get(..at).is_some_and(|t| t.trim_end().ends_with(',')))
    })
}

/// The part of `path` before that of `module` (`a/b`), if the file is one of
/// that module below some directory: `""` or with a `/` at its end.
fn root_of<'p>(path: &'p str, module: &str) -> Option<&'p str> {
    let path = path.strip_suffix(".py")?;
    let path = path.strip_suffix("/__init__").unwrap_or(path);
    let root = path.strip_suffix(module)?;
    (root.is_empty() || root.ends_with('/')).then_some(root)
}

/// Whether a test at `importer` surely imports from the directory `root`: the
/// top of the repository or its `src`, and for a module in a package also a
/// directory above the test or `src` in one of them.
fn is_root(root: &str, module: &str, importer: &str) -> bool {
    if matches!(root, "" | "src/") {
        return true;
    }
    let above = match root.strip_suffix("src/") {
        Some(above) if above.ends_with('/') => above,
        _ => root,
    };
    module.contains('/') && importer.starts_with(above)
}

/// Whether every version of the Python file `f` can be read in full.
fn readable(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && [BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v))
}

fn is_init(path: &str) -> bool {
    path == "__init__.py" || path.ends_with("/__init__.py")
}

fn in_list(list: &str, name: &str) -> bool {
    list.split_whitespace().any(|n| n == name)
}

/// A mock that raises where it stands if its target is missing.
struct Mock<'a> {
    /// The text of the called function.
    function: &'a str,
    target: Target<'a>,
    /// It is a `patch.dict`.
    dict: bool,
}

/// What a mock is told to replace.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Target<'a> {
    /// `"a.load"`
    Path(&'a str),
    /// `a, "load"`
    Object { module: &'a str, name: &'a str },
}

/// A top-level name of a module, or a member of a class there.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Place<'a> {
    /// With dots.
    module: &'a str,
    class: Option<&'a str>,
    name: &'a str,
}

/// The targets to look for in one file.
#[derive(Default)]
struct Wanted<'h> {
    /// `load` or `K.run`, at the end of a path.
    paths: Vec<&'h str>,
    /// `load`, in a string of its own.
    names: Vec<&'h str>,
}

impl Wanted<'_> {
    fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.names.is_empty()
    }

    fn has(&self, target: Target) -> bool {
        match target {
            Target::Path(path) => self.paths.iter().any(|end| {
                path.strip_suffix(end)
                    .is_some_and(|module| module.ends_with('.'))
            }),
            Target::Object { name, .. } => self.names.contains(&name),
        }
    }
}

/// The mocks in the merged `f` of a `wanted` target; none if the file can't be
/// read or may not run them.
fn mocks<'a>(f: &FileAnalysis<'a>, wanted: &Wanted) -> Vec<Mock<'a>> {
    let src = f.src[MERGED];
    if SKIPS_FILE.iter().any(|word| src.contains(word)) {
        return Vec::new();
    }
    let Some(tree) = f.tree(MERGED) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut roots = Roots::default();
    let mut skipped = false;
    walk(&tree, |node| {
        roots.scan(node, src);
        match node.kind() {
            // `pytestmark = pytest.mark.skip`
            "assignment" | "augmented_assignment"
                if field_text(node, "left", src) == "pytestmark" =>
            {
                skipped |= may_skip(text(node, src));
            }
            "call" => {
                let mock = mock_call(node, src).filter(|m| wanted.has(m.target));
                found.extend(mock.map(|m| (node, m)));
            }
            _ => {}
        }
    });
    if skipped {
        return Vec::new();
    }
    let mut modules = HashMap::new();
    found
        .into_iter()
        .filter(|(node, mock)| {
            roots.are_known(mock.function)
                && match mock.function {
                    "monkeypatch.setattr" => {
                        runs(*node, src) && has_parameter_around(*node, "monkeypatch", src)
                    }
                    _ => is_entered(*node, &tree, src),
                }
                && match mock.target {
                    Target::Path(_) => true,
                    Target::Object { module, .. } => *modules
                        .entry(module)
                        .or_insert_with(|| is_the_module(&tree, src, module)),
                }
        })
        .map(|(_, mock)| mock)
        .collect()
}

/// Whether `name` in a file can only be the module that its one top-level
/// `import name` binds, and nothing else gets hold of it.
fn is_the_module(tree: &Tree, src: &str, name: &str) -> bool {
    // `patch("t.name")` and `globals()["name"]`.
    if quoted_ends(src, name) > 0 || ["globals", "exec"].iter().any(|w| mentions(src, w)) {
        return false;
    }
    let (mut imports, mut sure) = (0, true);
    walk(tree, |node| {
        if node.kind() != "identifier" || text(node, src) != name {
            return;
        }
        let Some(parent) = node.parent() else {
            return;
        };
        sure &= match parent.kind() {
            "attribute" => true,
            "keyword_argument" => is_keyword_name(parent, node),
            "dotted_name" if parent.named_child_count() == 1 => {
                let statement = parent.parent();
                let imported =
                    statement.is_some_and(|s| s.kind() == "import_statement" && is_top_level(s));
                imports += usize::from(imported);
                imported
                    || statement.is_some_and(|s| {
                        s.kind() == "import_from_statement"
                            && s.child_by_field_name("module_name") == Some(parent)
                    })
            }
            "argument_list" => {
                let first = children(parent).into_iter().find(|c| c.kind() != "comment");
                first == Some(node)
                    && parent.parent().is_some_and(|call| {
                        matches!(
                            field_text(call, "function", src),
                            "monkeypatch.setattr" | "patch.object" | "mock.patch.object"
                        )
                    })
            }
            _ => false,
        };
    });
    sure && imports == 1
}

/// `call` as a mock that raises if the name is missing. `None` for any other
/// call, and for one that may create the name.
fn mock_call<'a>(call: Node, src: &'a str) -> Option<Mock<'a>> {
    let function = field_text(call, "function", src);
    let (monkeypatch, dict) = match function {
        "patch" | "mock.patch" | "unittest.mock.patch" => (false, false),
        "patch.dict" | "mock.patch.dict" | "unittest.mock.patch.dict" => (false, true),
        "monkeypatch.setattr" => (true, false),
        _ => return None,
    };
    let arguments = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut positional = Vec::new();
    for argument in children(arguments) {
        match argument.kind() {
            "comment" => {}
            "list_splat" | "dictionary_splat" => return None,
            "keyword_argument" => {
                let doubt = match field_text(argument, "name", src) {
                    // The others are entries of the dict.
                    name if dict => name == "in_dict",
                    name => monkeypatch || matches!(name, "create" | "target"),
                };
                if doubt {
                    return None;
                }
            }
            _ => positional.push(argument),
        }
    }
    let target = match positional.as_slice() {
        [module, name, _] if monkeypatch => {
            let name = plain_string(*name, src).filter(|name| is_identifier(name))?;
            if module.kind() != "identifier" {
                return None;
            }
            let module = text(*module, src);
            Target::Object { module, name }
        }
        [path, _] if monkeypatch => Target::Path(dotted_string(*path, src)?),
        // The next one would be `raising`, or `create`.
        [path, rest @ ..] if !monkeypatch && rest.len() < 3 => {
            Target::Path(dotted_string(*path, src)?)
        }
        _ => return None,
    };
    Some(Mock {
        function,
        target,
        dict,
    })
}

/// The value of a string that is a dotted path as it stands.
fn dotted_string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    plain_string(node, src).filter(|path| path.contains('.') && path.split('.').all(is_identifier))
}

/// The value of a string without a prefix, an escape or anything filled in.
fn plain_string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    if node.kind() != "string" {
        return None;
    }
    let parts = children(node);
    let [start, content, _] = parts.as_slice() else {
        return None;
    };
    let plain = text(*start, src).chars().all(|c| matches!(c, '"' | '\''));
    (plain && content.kind() == "string_content" && content.named_child_count() == 0)
        .then(|| text(*content, src))
}

fn is_identifier(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with(|c: char| c.is_numeric())
        && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Whether the patcher that `call` makes is surely entered: as a `with` item,
/// as a decorator or by `.start()`, on the spot or under the name it gets.
fn is_entered(call: Node, tree: &Tree, src: &str) -> bool {
    let mut at = call;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "with_item" | "decorator" => return runs(call, src),
            "as_pattern" | "tuple" | "parenthesized_expression" => at = parent,
            "attribute" => return is_start(parent, src) && runs(call, src),
            "assignment" => {
                return at == call && runs(call, src) && is_started_later(parent, tree, src);
            }
            _ => return false,
        }
    }
    false
}

/// Whether `attribute` is the `p.start` of a `p.start()`.
fn is_start(attribute: Node, src: &str) -> bool {
    field_text(attribute, "attribute", src) == "start"
        && attribute.parent().is_some_and(|p| {
            p.kind() == "call" && p.child_by_field_name("function") == Some(attribute)
        })
}

/// Whether the patcher of `assignment`, `p = patch(..)` or `self.p = patch(..)`,
/// is surely started: where the name may be seen, nothing else binds it, and
/// each `.start()` of it runs.
fn is_started_later(assignment: Node, tree: &Tree, src: &str) -> bool {
    let Some(left) = assignment.child_by_field_name("left") else {
        return false;
    };
    let name = text(left, src);
    let scope = match left.kind() {
        "identifier" => around(assignment, &["function_definition", "class_definition"]),
        "attribute" => around(assignment, &["class_definition"]),
        _ => return false,
    };
    let (mut bound, mut starts, mut sure) = (0, 0, true);
    visit(scope.unwrap_or_else(|| tree.root_node()), |node| {
        bindings(node, |leaf| bound += usize::from(text(leaf, src) == name));
        bound += usize::from(has_parameter(node, name, src));
        if node.kind() == "attribute"
            && is_start(node, src)
            && field_text(node, "object", src) == name
        {
            starts += 1;
            sure &= runs(node, src);
        }
    });
    bound == 1 && starts > 0 && sure
}

/// The innermost node of one of `kinds` around `node`.
fn around<'t>(node: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut at = node.parent();
    while let Some(parent) = at {
        if kinds.contains(&parent.kind()) {
            return Some(parent);
        }
        at = parent.parent();
    }
    None
}

/// Whether `node` runs with the code around it, and nothing there expects it to
/// fail or skips the test.
fn runs(node: Node, src: &str) -> bool {
    let has_any = |text: &str, words: &[&str]| words.iter().any(|w| text.contains(w));
    let mut at = node;
    while let Some(parent) = at.parent() {
        let fine = match parent.kind() {
            "lambda"
            | "if_statement"
            | "match_statement"
            | "conditional_expression"
            | "boolean_operator" => false,
            "try_statement" => !children(parent)
                .iter()
                .any(|c| c.kind().starts_with("except")),
            "with_statement" => !children(parent).iter().any(|c| {
                c.kind() == "with_clause"
                    && has_any(&text(*c, src).to_lowercase(), &["raises", "suppress"])
            }),
            "function_definition" => !has_any(
                text(parent, src),
                &["AttributeError", "skip(", "skipTest(", "xfail("],
            ),
            // `setUp` may skip every test.
            "class_definition" => !text(parent, src).contains("skipTest("),
            "decorated_definition" => {
                let definition = parent.child_by_field_name("definition");
                let whole = text(parent, src);
                let body = match definition {
                    // The patcher is a decorator: of a class, it wraps the tests.
                    Some(d) if d != at && d.kind() == "class_definition" => {
                        has_test_method(d, src) && !whole.contains("skipTest(")
                    }
                    Some(d) if d != at => !has_any(whole, &["skip(", "skipTest(", "xfail("]),
                    _ => true,
                };
                body && !whole.contains("AttributeError")
                    && !children(parent)
                        .iter()
                        .any(|d| d.kind() == "decorator" && may_skip(text(*d, src)))
            }
            _ => true,
        };
        if !fine {
            return false;
        }
        at = parent;
    }
    true
}

/// Whether a decorator or mark may keep a test from running or let it fail.
fn may_skip(mark: &str) -> bool {
    ["skip", "xfail", "expectedFailure", "raises"]
        .iter()
        .any(|w| mark.contains(w))
}

/// Whether `class` has a method that a patcher on the class wraps.
fn has_test_method(class: Node, src: &str) -> bool {
    class.child_by_field_name("body").is_some_and(|body| {
        children(body).into_iter().any(|member| {
            let method = match member.kind() {
                "decorated_definition" => member.child_by_field_name("definition"),
                _ => Some(member),
            };
            method.is_some_and(|m| {
                m.kind() == "function_definition" && field_text(m, "name", src).starts_with("test")
            })
        })
    })
}

/// What binds the names that the mocks start with.
#[derive(Default)]
struct Roots<'a> {
    /// `patch`, `mock` and `unittest`, once for each top-level import from where
    /// they should be.
    imported: Vec<&'a str>,
    /// Those of them, and `monkeypatch`, that something else may bind.
    other: HashSet<&'a str>,
    /// There is a `from M import *`.
    star: bool,
}

impl<'a> Roots<'a> {
    /// Note what `node` itself binds.
    fn scan(&mut self, node: Node, src: &'a str) {
        bindings(node, |leaf| {
            let name = text(leaf, src);
            match name {
                "patch" | "mock" if is_mock_import(leaf, src) => self.imported.push(name),
                "patch" | "mock" | "monkeypatch" | "unittest" => {
                    if !binds_nothing_else(leaf) {
                        self.other.insert(name);
                    }
                }
                "patch.dict"
                | "mock.patch"
                | "mock.patch.dict"
                | "monkeypatch.setattr"
                | "unittest.mock"
                | "unittest.mock.patch"
                | "unittest.mock.patch.dict" => {
                    self.other.insert(name.split('.').next().unwrap_or(name));
                }
                _ => {}
            }
        });
        match node.kind() {
            "wildcard_import" => self.star = true,
            "function_definition" | "class_definition" | "lambda" => {
                for root in ["patch", "mock", "unittest", "monkeypatch"] {
                    let given = root != "monkeypatch" && has_parameter(node, root, src);
                    if given || field_text(node, "name", src) == root {
                        self.other.insert(root);
                    }
                }
            }
            "dotted_name" => {
                let import = node.parent().filter(|p| p.kind() == "import_statement");
                match text(node, src) {
                    "unittest.mock" if import.is_some_and(is_top_level) => {
                        self.imported.push("unittest");
                    }
                    name if import.is_some() => {
                        // `import mock.x` binds `mock`.
                        for root in ["patch", "mock"] {
                            if name.split('.').next() == Some(root) && name != root {
                                self.other.insert(root);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Whether the first name of `function` can only mean the mock library, or
    /// the parameter `monkeypatch`.
    fn are_known(&self, function: &str) -> bool {
        let root = function.split('.').next().unwrap_or(function);
        let imports = self.imported.iter().filter(|name| **name == root).count();
        !self.star && !self.other.contains(root) && (root == "monkeypatch" || imports == 1)
    }
}

/// Whether `name` is the `patch` of a top-level `from unittest.mock import
/// patch`, or the `mock` of `from unittest import mock` or `import mock`; both
/// also from the `mock` package.
fn is_mock_import(name: Node, src: &str) -> bool {
    let Some(dotted) = name.parent().filter(|p| p.kind() == "dotted_name") else {
        return false;
    };
    let Some(statement) = dotted.parent().filter(|s| is_top_level(*s)) else {
        return false;
    };
    let module = statement.child_by_field_name("module_name");
    if module == Some(dotted) {
        return false;
    }
    let from = module.map_or("", |m| text(m, src));
    match (statement.kind(), text(name, src)) {
        ("import_from_statement", "patch") => matches!(from, "unittest.mock" | "mock"),
        ("import_from_statement", "mock") => from == "unittest",
        ("import_statement", "mock") => true,
        _ => false,
    }
}

/// Whether `name` is the `M` of a `from M import ..`, or that of an `import
/// unittest`, which gives the name no other meaning.
fn binds_nothing_else(name: Node) -> bool {
    let Some(dotted) = name.parent().filter(|p| p.kind() == "dotted_name") else {
        return false;
    };
    dotted.parent().is_some_and(|s| {
        s.kind() == "import_statement" || s.child_by_field_name("module_name") == Some(dotted)
    })
}

fn is_top_level(statement: Node) -> bool {
    statement.parent().is_some_and(|p| p.kind() == "module")
}

fn has_parameter_around(node: Node, name: &str, src: &str) -> bool {
    let mut at = node.parent();
    while let Some(parent) = at {
        if parent.kind() == "function_definition" && has_parameter(parent, name, src) {
            return true;
        }
        at = parent.parent();
    }
    false
}

/// Whether a parameter of `function`, of any kind, is called `name`.
fn has_parameter(function: Node, name: &str, src: &str) -> bool {
    if !matches!(function.kind(), "function_definition" | "lambda") {
        return false;
    }
    function.child_by_field_name("parameters").is_some_and(|p| {
        children(p).into_iter().any(|p| {
            let named = match p.kind() {
                "identifier" => Some(p),
                "default_parameter" | "typed_default_parameter" => p.child_by_field_name("name"),
                // `x: T`, `*x: T`, `*x` and `**x`.
                _ => p.named_child(0),
            };
            named.is_some_and(|n| text(n, src).trim_start_matches('*') == name)
        })
    })
}

/// Call `leaf` on each name or attribute that `node` itself binds or deletes:
/// assigned, looped over, imported or captured.
fn bindings<'t>(node: Node<'t>, mut leaf: impl FnMut(Node<'t>)) {
    match node.kind() {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
            if let Some(left) = node.child_by_field_name("left") {
                leaves(left, &mut leaf);
            }
        }
        "named_expression" => {
            if let Some(name) = node.child_by_field_name("name") {
                leaf(name);
            }
        }
        "aliased_import" | "except_clause" => {
            if let Some(alias) = node.child_by_field_name("alias") {
                leaves(alias, &mut leaf);
            }
        }
        "as_pattern" => match node.child_by_field_name("alias") {
            Some(alias) => leaves(alias, &mut leaf),
            // `case X as name:` has no field for it.
            None => {
                if let Some(name) = children(node).last() {
                    leaves(*name, &mut leaf);
                }
            }
        },
        "delete_statement" | "global_statement" | "nonlocal_statement" | "splat_pattern" => {
            for child in children(node) {
                leaves(child, &mut leaf);
            }
        }
        // An import or a capture (`case x:`), but not a dotted value.
        "dotted_name" => {
            if let [name] = children(node).as_slice() {
                leaf(*name);
            }
        }
        _ => {}
    }
}

/// Call `leaf` on each name and attribute of the target `node`. The object of
/// `self.b.c = 1` or `self.b[0] = 1` is read, not bound.
fn leaves<'t>(node: Node<'t>, leaf: &mut impl FnMut(Node<'t>)) {
    let mut open = vec![node];
    while let Some(n) = open.pop() {
        match n.kind() {
            "attribute" | "identifier" => leaf(n),
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "list_splat"
            | "tuple"
            | "list"
            | "expression_list"
            | "parenthesized_expression"
            | "as_pattern_target" => open.extend(children(n)),
            _ => {}
        }
    }
}

/// Visit `node` and everything below it, depth first. Iterative, like [`walk`].
fn visit<'t>(node: Node<'t>, mut enter: impl FnMut(Node<'t>)) {
    let mut cursor = node.walk();
    loop {
        enter(cursor.node());
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn children(node: Node) -> Vec<Node> {
    node.named_children(&mut node.walk()).collect()
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or("")
}

fn field_text<'a>(node: Node, field: &str, src: &'a str) -> &'a str {
    node.child_by_field_name(field).map_or("", |n| text(n, src))
}

#[cfg(test)]
mod tests {
    use super::super::{analyze, reparsed};
    use super::*;

    /// The findings, and the most source bytes parsed again at once: 0 if no
    /// tree was asked for, as none is kept.
    fn run_without_trees(files: [(&'static str, [&'static str; 4]); 2]) -> (usize, usize) {
        let files = files.map(|(path, src)| {
            let mut f = analyze(Language::Python, Some(path), src).unwrap();
            f.trees = Default::default();
            f.reparse = true;
            f
        });
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak)
    }

    #[test]
    fn no_tree_is_read_unless_a_lost_name_is_newly_patched() {
        const A: &str = "def load():\n    return 1\n\n\ndef save():\n    return 1\n";
        const RENAMED: &str = "def fetch():\n    return 1\n\n\ndef save():\n    return 1\n";
        const EDITED: &str = "def load():\n    return 2\n\n\ndef save():\n    return 1\n";
        const OLD: &str = "from unittest.mock import patch\n";
        const MOCK: &str = "from unittest.mock import patch\n\nwith patch(\"a.load\"):\n    pass\n";
        const OTHER: &str =
            "from unittest.mock import patch\n\nwith patch(\"a.save\"):\n    pass\n";
        const QUOTED: &str = "print(\"a.load\")\n";
        let renamed = ("a.py", [A, RENAMED, A, RENAMED]);
        let mocks = ("b.py", [OLD, OLD, MOCK, MOCK]);
        const K: &str = "class K:\n    def run(self):\n        return 1\n";
        const GO: &str = "class K:\n    def go(self):\n        return 1\n";
        const MEMBER: &str =
            "from unittest.mock import patch\n\nwith patch(\"a.K.run\"):\n    pass\n";
        const OBJECT: &str =
            "import a\n\n\ndef test_x(monkeypatch):\n    monkeypatch.setattr(a, \"load\", 1)\n";
        const OBJECT_TOO: &str =
            "import a\n\n\ndef test_x(monkeypatch):\n    z()\n    monkeypatch.setattr(a, \"load\", 1)\n";
        const OBJECT_C: &str =
            "import c\n\n\ndef test_x(monkeypatch):\n    monkeypatch.setattr(c, \"load\", 1)\n";
        let member = ("a.py", [K, GO, K, GO]);
        let constant = (
            "a.py",
            ["CFG = {}\n", "CONF = {}\n", "CFG = {}\n", "CONF = {}\n"],
        );
        for files in [
            // No name was lost.
            [("a.py", [A, EDITED, A, EDITED]), mocks],
            [("a.py", [A; 4]), mocks],
            // None is newly patched.
            [renamed, ("b.py", [MOCK; 4])],
            [renamed, ("b.py", [OLD, OLD, OTHER, OTHER])],
            [renamed, ("b.py", [OLD, OLD, QUOTED, QUOTED])],
            // One side did both.
            [renamed, ("b.py", [OLD, MOCK, OLD, MOCK])],
            // A lost member or constant without a new mock of it.
            [member, mocks],
            [member, ("b.py", [MEMBER; 4])],
            [constant, mocks],
            // The object was mocked before, or no module of that name is.
            [renamed, ("b.py", [OBJECT, OBJECT, OBJECT_TOO, OBJECT_TOO])],
            [renamed, ("b.py", [OLD, OLD, OBJECT_C, OBJECT_C])],
        ] {
            assert_eq!(run_without_trees(files), (0, 0), "{files:?}");
        }
        // One tree at a time, and the count above does see a parse.
        let peak = MOCK.len().max(RENAMED.len());
        assert_eq!(run_without_trees([renamed, mocks]), (1, peak));
        let mocks = ("b.py", [OLD, OLD, MEMBER, MEMBER]);
        let peak = MEMBER.len().max(K.len());
        assert_eq!(run_without_trees([member, mocks]), (1, peak));
    }

    #[test]
    fn a_value_is_an_equals_sign_outside_of_brackets() {
        for (text, value) in [
            ("load = 1", true),
            ("load: T[int] = f(a=1)", true),
            ("load: int", false),
            ("load: A[int, F(x=1)]", false),
        ] {
            assert_eq!(has_value(text), value, "{text}");
        }
    }

    #[test]
    fn a_path_fits_a_module_below_a_directory() {
        for (path, module, root) in [
            ("a.py", "a", Some("")),
            ("a/__init__.py", "a", Some("")),
            ("src/a.py", "a", Some("src/")),
            ("x/p/a.py", "p/a", Some("x/")),
            ("ba.py", "a", None),
            ("a.pyi", "a", None),
            ("__init__.py", "a", None),
        ] {
            assert_eq!(root_of(path, module), root, "{path}");
        }
    }
}
