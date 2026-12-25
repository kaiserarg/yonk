//! `patch("a.load")` in a new Python test after the other side renamed or
//! removed `load` from the module `a` (bead yonk-1lp83.222). Git merges the two
//! clean, and the mock raises `AttributeError` when the test runs.
//!
//! # What is reported
//!
//! One side takes a top-level function, class or constant out of the file of
//! the module, the *home*. The other side adds one of these to another file:
//!
//! - `patch("a.load")`, `mock.patch(..)` or `unittest.mock.patch(..)` as a
//!   `with` item, as a decorator or `.start()`ed, also by way of a name:
//!   `self.p = patch(..)` and `self.p.start()`;
//! - `monkeypatch.setattr("a.load", value)` in a function with a parameter
//!   `monkeypatch`.
//!
//! The path is a plain string that leads to one file of the merge, and no
//! Python file of the side that took the name out has that string.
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
//! - A merged file that mentions the name may set it (`x.load = f`, `setattr`,
//!   `create=True`), or some file mentions `sys.modules`.
//! - The call may not run, or may fail on purpose: below an `if`, a `lambda`, a
//!   `try` with an `except` or a `with` that expects an error, or in a test that
//!   is or may be skipped ([`runs`]).
//! - `patch`, `mock`, `unittest` or `monkeypatch` may be another one ([`Roots`]).
//!
//! # Limits
//!
//! Still missed: an attribute of a class (`patch("a.K.run")`), a name of an
//! `__init__.py`, one that was only imported or came from a tuple assignment, a
//! module that was deleted or emptied, `patch` under an alias (`import
//! unittest.mock as mock` too), `mocker.patch`, `monkeypatch.delattr`,
//! `enterContext(patch(..))`, a patcher that a later `with p:` enters, and a
//! mock in the home itself. Of the files the merge did not change, only the
//! paths and the `__init__.py` files on the way are seen, so one that sets the
//! name is not.
//!
//! # Cost
//!
//! The entities tell whether a name was lost, and the texts whether the other
//! side added a `.load"`. Only then is a tree walked: the merged one of the file
//! with the mock first. The repository is asked last, for a mock that nothing
//! else speaks against.

use super::{mentions, strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, MergeSide};
use super::{RepoFiles, BASE, MERGED, OURS, THEIRS};
use crate::entity::EntityKind;
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashSet};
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
        (!lost.is_empty()).then_some(Home { file, path, lost })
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
    let mut depth = 0usize;
    text.chars().any(|c| {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        c == '=' && depth == 0
    })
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
            let wanted: Vec<&str> = self
                .homes
                .iter()
                .filter(|home| home.file != file)
                .flat_map(|home| home.lost.iter().copied())
                .filter(|name| {
                    let ends = |v: usize| quoted_ends(f.src[v], name);
                    ends(MERGED) > 0 && ends(y) > ends(BASE)
                })
                .collect();
            if wanted.is_empty() {
                continue;
            }
            let mut done = HashSet::new();
            for mock in mocks(f, &wanted) {
                let Some((module, name)) = mock.path.rsplit_once('.') else {
                    continue;
                };
                // Not by this check: another module may have lost the name too.
                let reported = out.iter().take(before).any(|o| {
                    o.kind == FindingKind::BrokenReference
                        && o.path.as_deref() == f.path
                        && o.symbol == name
                });
                if !reported
                    && done.insert(mock.path)
                    && self.is_broken(file, module, name, mock.path)
                {
                    out.push(Finding {
                        path: f.path.map(str::to_string),
                        kind: FindingKind::BrokenReference,
                        symbol: name.to_string(),
                        side: Some(self.side),
                        message: self.message(&mock, module, name),
                    });
                }
            }
        }
    }

    fn message(&self, mock: &Mock, module: &str, name: &str) -> String {
        format!(
            "{} renamed or removed `{name}` of module `{module}`, but {} added \
             `{}(\"{}\")` that the merge kept",
            self.side.name(),
            self.side.other().name(),
            mock.function,
            mock.path,
        )
    }

    /// Whether the other side added the mock of `path`, `name` in `module`, to
    /// `file`, and the module surely lacks the name.
    fn is_broken(&self, file: usize, module: &str, name: &str, path: &str) -> bool {
        let (x, y) = (self.side.version(), self.side.other().version());
        let Some(f) = self.files.get(file) else {
            return false;
        };
        let added = quoted(f.src[y], path) > quoted(f.src[BASE], path)
            && self
                .files
                .iter()
                .all(|g| g.lang != Language::Python || quoted(g.src[x], path) == 0);
        if !added {
            return false;
        }
        let module = module.replace('.', "/");
        let Some((home, root)) = self.home_of(&module, f.path.unwrap_or("")) else {
            return false;
        };
        home.lost.contains(&name)
            && self
                .files
                .get(home.file)
                .is_some_and(|h| surely_lacks(h, x, name))
            && !self.may_be_set(name)
            && self.is_only_file(root, &module)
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

    /// Whether something in the merge may set `name` on a module, or replace a
    /// module.
    fn may_be_set(&self, name: &str) -> bool {
        self.opaque
            .iter()
            .any(|text| text.contains("sys.modules") || has_attribute(text, name))
            || self.files.iter().any(|f| {
                let src = f.src[MERGED];
                src.contains("sys.modules")
                    || (f.lang == Language::Python && mentions(src, name) && sets(f, name))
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
            || (!has_star_import(src)
                && !src.contains("sys.modules")
                && !DYNAMIC.iter().any(|word| mentions(src, word))
                && f.bare_refs(v, name) == Some(0))
    })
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

/// Whether the merged Python file `f`, which mentions `name`, may set or delete
/// it as an attribute, or mock it whether or not it is there.
fn sets(f: &FileAnalysis, name: &str) -> bool {
    let src = f.src[MERGED];
    let creates = src
        .split("create")
        .skip(1)
        .any(|rest| rest.trim_start().starts_with('='));
    if creates || mentions(src, "__dict__") || mentions(src, "raising") {
        return true;
    }
    if !has_attribute(src, name) && !mentions(src, "setattr") {
        return false;
    }
    let Some(tree) = f.tree(MERGED).filter(|_| f.tree_ok(MERGED)) else {
        return true;
    };
    let mut found = false;
    walk(&tree, |node| {
        bindings(node, |leaf| {
            found |= leaf.kind() == "attribute" && field_text(leaf, "attribute", src) == name;
        });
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

/// A mock of `path` that raises where it stands if the name is missing.
struct Mock<'a> {
    /// The text of the called function.
    function: &'a str,
    /// The string it gets, `a.load`.
    path: &'a str,
}

/// The mocks in the merged `f` of a path that ends in one of `names`; none if
/// the file can't be read or may not run them.
fn mocks<'a>(f: &FileAnalysis<'a>, names: &[&str]) -> Vec<Mock<'a>> {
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
                let mock = mock_call(node, src).filter(|m| {
                    let name = m.path.rsplit('.').next();
                    name.is_some_and(|name| names.contains(&name))
                });
                found.extend(mock.map(|m| (node, m)));
            }
            _ => {}
        }
    });
    if skipped {
        return Vec::new();
    }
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
        })
        .map(|(_, mock)| mock)
        .collect()
}

/// `call` as a mock by path that raises if the name is missing. `None` for any
/// other call, and for one that may create the name.
fn mock_call<'a>(call: Node, src: &'a str) -> Option<Mock<'a>> {
    let function = field_text(call, "function", src);
    let monkeypatch = match function {
        "patch" | "mock.patch" | "unittest.mock.patch" => false,
        "monkeypatch.setattr" => true,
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
                let name = field_text(argument, "name", src);
                if monkeypatch || matches!(name, "create" | "target") {
                    return None;
                }
            }
            _ => positional.push(argument),
        }
    }
    // The next one would be `raising`, or `create`.
    if positional.len() > 3 || (monkeypatch && positional.len() != 2) {
        return None;
    }
    let path = dotted_string(*positional.first()?, src)?;
    Some(Mock { function, path })
}

/// The value of a string that is a dotted path as it stands: no prefix, no
/// escape and nothing filled in.
fn dotted_string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    if node.kind() != "string" {
        return None;
    }
    let parts = children(node);
    let [start, content, _] = parts.as_slice() else {
        return None;
    };
    let plain = text(*start, src).chars().all(|c| matches!(c, '"' | '\''));
    if !plain || content.kind() != "string_content" {
        return None;
    }
    let path = text(*content, src);
    let dotted = path.contains('.')
        && path.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with(|c: char| c.is_numeric())
                && part.chars().all(|c| c.is_alphanumeric() || c == '_')
        });
    dotted.then_some(path)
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
                "mock.patch" | "monkeypatch.setattr" | "unittest.mock" | "unittest.mock.patch" => {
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
        ] {
            assert_eq!(run_without_trees(files), (0, 0), "{files:?}");
        }
        // One tree at a time, and the count above does see a parse.
        let peak = MOCK.len().max(RENAMED.len());
        assert_eq!(run_without_trees([renamed, mocks]), (1, peak));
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
