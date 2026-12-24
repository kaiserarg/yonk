//! A new Python import of a package the other side removed from its
//! requirements (bead yonk-1okhe).
//!
//! One side stops importing `requests` and removes it from
//! `requirements.txt`; the other side adds a file with `import requests`.
//! Each file merges on its own, and the result fails with
//! `ModuleNotFoundError` in a fresh environment.
//!
//! The rule: a `*requirements*.txt`, a `requirements/*.txt` or the
//! `[project] dependencies` of a `pyproject.toml` lists the package in base
//! and on one side, but not on the other side nor in the merged result; a
//! Python file in the manifest's directory or below keeps an import of it
//! that the first side added at the top level of the module; and another file
//! there shows that the removing side stopped using the package: it imported
//! it in base and no longer does on that side. The finding is a
//! [`FindingKind::BrokenReference`] to the import name.
//!
//! A miss is better than a false alarm, so the check says nothing when
//!
//! - the import name is not the distribution name, short of a small table
//!   ([`IMPORT_NAMES`]), or is a standard library module;
//! - the import is lazy, relative, or inside a `try` or an `if`;
//! - no file of the merge shows that the removing side stopped importing the
//!   package, as when a cleanup drops a requirement another package installs;
//! - the removing side still imports the package in a file of the merge: it
//!   was broken before, or gets the package through another one;
//! - a dependency file, of the merge or unchanged under a usual name, still
//!   lists the package or one named after it (`psycopg2-binary`), or can't be
//!   read with certainty;
//! - the repository may have a module of that name.
//!
//! Known limit: [`RepoFiles`] can't list the Python files of a repository, so
//! an unchanged dependency file or module under a name or directory that is
//! not a usual one ([`wanted`]) is not seen, and the import is reported anyway.
//! So is one when the removing side drops the import in one file while an
//! unchanged file still has it.
//!
//! A listed package may install the removed one without naming it (`numpy`
//! through `pandas`). The common cases are in a small table ([`PROVIDERS`]);
//! any other is a known limit too, and is reported.
//!
//! Cost: the manifests both versions of which differ are read as text. Only
//! when one of them lost a package is a source file's tree walked, and only
//! when a new import of it is left, and a dropped one, are unchanged files
//! read, in one call.

use super::{mentions, walk, FileAnalysis, FileVersions, Finding, FindingKind, MergeSide};
use super::{RepoFiles, BASE, MAX_FILE_BYTES, MERGED};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use tree_sitter::Node;

/// Distributions whose import name differs, as `(distribution, import)`.
const IMPORT_NAMES: [(&str, &str); 3] = [
    ("pillow", "PIL"),
    ("pyyaml", "yaml"),
    ("scikit-learn", "sklearn"),
];

/// Listed distributions that keep the import of a removed one working, as
/// `(removed, listed)` in normalized names, where [`related`] can't tell by
/// the name: the listed one provides the same module, or always installs the
/// removed one. Leave out optional dependencies: a row silences the check.
const PROVIDERS: &[(&str, &str)] = &[
    // The same module under another distribution name.
    ("bs4", "beautifulsoup4"),
    ("discord", "py-cord"),
    ("dns", "dnspython"),
    ("fitz", "pymupdf"),
    ("git", "gitpython"),
    ("grpc", "grpcio"),
    ("tensorflow", "tf-nightly"),
    // A dependency of the listed one.
    ("numpy", "pandas"),
    ("numpy", "scipy"),
    ("numpy", "scikit-learn"),
    ("numpy", "matplotlib"),
    ("werkzeug", "flask"),
    ("jinja2", "flask"),
    ("click", "flask"),
    ("itsdangerous", "flask"),
    ("markupsafe", "flask"),
    ("markupsafe", "jinja2"),
    ("starlette", "fastapi"),
    ("pydantic", "fastapi"),
    ("botocore", "boto3"),
    ("urllib3", "requests"),
    ("certifi", "requests"),
    ("idna", "requests"),
    ("charset-normalizer", "requests"),
    ("httpcore", "httpx"),
    ("certifi", "httpx"),
    ("idna", "httpx"),
    ("anyio", "httpx"),
    ("asgiref", "django"),
    ("sqlparse", "django"),
    ("sqlalchemy", "alembic"),
    ("mako", "alembic"),
];

/// Dependency files looked for, unchanged, in each directory above an import
/// and in its [`PROJECT_DIRS`].
const USUAL_FILES: [&str; 18] = [
    "requirements.txt",
    "requirements-dev.txt",
    "requirements-test.txt",
    "requirements.in",
    "constraints.txt",
    "requirements/requirements.txt",
    "requirements/base.txt",
    "requirements/dev.txt",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "Pipfile",
    "Pipfile.lock",
    "environment.yml",
    "environment.yaml",
    "uv.lock",
    "poetry.lock",
    "pdm.lock",
];

/// What the requirements files of one directory are usually split by: each
/// is looked for as `requirements-ci.txt`, `ci-requirements.txt`,
/// `requirements/ci.txt` and so on in each directory above an import.
#[rustfmt::skip]
const REQUIREMENT_KINDS: [&str; 28] = [
    "all", "base", "build", "ci", "common", "core", "dev", "develop",
    "development", "doc", "docs", "extra", "extras", "lint", "local", "main",
    "min", "minimal", "optional", "prod", "production", "release", "runtime",
    "staging", "test", "testing", "tests", "tools",
];

/// Directories that often hold a dependency file of their own.
#[rustfmt::skip]
const PROJECT_DIRS: [&str; 18] = [
    ".github", "api", "app", "backend", "ci", "deploy", "doc", "docker", "docs",
    "examples", "scripts", "server", "service", "src", "test", "tests", "tools",
    "web",
];

/// Directories that are often a source root.
const SOURCE_ROOTS: [&str; 10] = [
    "app",
    "backend",
    "lib",
    "libs",
    "packages",
    "py",
    "python",
    "src",
    "third_party",
    "vendor",
];

/// Usual files of a package, to see one without an `__init__.py` too.
const PACKAGE_FILES: [&str; 12] = [
    "__init__", "__main__", "api", "base", "client", "config", "core", "main", "models", "types",
    "utils", "version",
];

/// Lowercase modules no requirement is needed for, sorted: the standard
/// library (with the ones later versions removed, and the ones that have a
/// backport of the same name) and the packaging tools.
#[rustfmt::skip]
const STDLIB: &[&str] = &[
    "abc", "aifc", "annotationlib", "antigravity", "argparse", "array", "ast",
    "asynchat", "asyncio", "asyncore", "atexit", "audioop", "base64", "bdb",
    "binascii", "binhex", "bisect", "builtins", "bz2", "calendar", "cgi", "cgitb",
    "chunk", "cmath", "cmd", "code", "codecs", "codeop", "collections", "colorsys",
    "compileall", "compression", "concurrent", "configparser", "contextlib",
    "contextvars", "copy", "copyreg", "crypt", "csv", "ctypes", "curses",
    "dataclasses", "datetime", "dbm", "decimal", "difflib", "dis", "distutils",
    "doctest", "dummy_threading", "email", "encodings", "ensurepip", "enum",
    "errno", "faulthandler", "fcntl", "filecmp", "fileinput", "fnmatch",
    "formatter", "fractions", "ftplib", "functools", "gc", "genericpath", "getopt",
    "getpass", "gettext", "glob", "graphlib", "grp", "gzip", "hashlib", "heapq",
    "hmac", "html", "http", "idlelib", "imaplib", "imghdr", "imp", "importlib",
    "inspect", "io", "ipaddress", "itertools", "json", "keyword", "lib2to3",
    "linecache", "locale", "logging", "lzma", "macpath", "mailbox", "mailcap",
    "marshal", "math", "mimetypes", "mmap", "modulefinder", "msilib", "msvcrt",
    "multiprocessing", "netrc", "nis", "nntplib", "nt", "ntpath", "nturl2path",
    "numbers", "opcode", "operator", "optparse", "os", "ossaudiodev", "parser",
    "pathlib", "pdb", "pickle", "pickletools", "pip", "pipes", "pkg_resources",
    "pkgutil", "platform", "plistlib", "poplib", "posix", "posixpath", "pprint",
    "profile", "pstats", "pty", "pwd", "py_compile", "pyclbr", "pydoc",
    "pydoc_data", "pyexpat", "queue", "quopri", "random", "re", "readline",
    "reprlib", "resource", "rlcompleter", "runpy", "sched", "secrets", "select",
    "selectors", "setuptools", "shelve", "shlex", "shutil", "signal", "site",
    "smtpd", "smtplib", "sndhdr", "socket", "socketserver", "spwd", "sqlite3",
    "sre_compile", "sre_constants", "sre_parse", "ssl", "stat", "statistics",
    "string", "stringprep", "struct", "subprocess", "sunau", "symbol", "symtable",
    "sys", "sysconfig", "syslog", "tabnanny", "tarfile", "telnetlib", "tempfile",
    "termios", "textwrap", "this", "threading", "time", "timeit", "tkinter",
    "token", "tokenize", "tomllib", "trace", "traceback", "tracemalloc", "tty",
    "turtle", "turtledemo", "types", "typing", "unicodedata", "unittest", "urllib",
    "uu", "uuid", "venv", "warnings", "wave", "weakref", "webbrowser", "wheel",
    "winreg", "winsound", "wsgiref", "xdrlib", "xml", "xmlrpc", "zipapp", "zipfile",
    "zipimport", "zlib", "zoneinfo",
];

/// What a requirements file or `[project] dependencies` lists.
#[derive(Debug, Default, PartialEq, Eq)]
struct Reqs {
    /// Normalized name to whether an entry without a `;` marker lists it.
    names: BTreeMap<String, bool>,
    /// The `-r` targets, as written.
    includes: Vec<String>,
}

impl Reqs {
    fn add(&mut self, (name, always): (String, bool)) {
        *self.names.entry(name).or_insert(false) |= always;
    }
}

/// A package `remover` took out of `manifest`.
#[derive(Debug, PartialEq, Eq)]
struct Lost<'a> {
    dist: String,
    manifest: &'a str,
    /// The directory the manifest is for.
    dir: &'a str,
    remover: MergeSide,
}

/// PEP 503: lowercase, each run of `-_.` becomes one `-`.
fn normalize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if !matches!(c, '-' | '_' | '.') {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// `path` as its directory (empty for the root) and file name.
fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// The directories above the file `path`, nearest first, down to the root.
fn ancestors(path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut at = path;
    while let Some((dir, _)) = at.rsplit_once('/') {
        out.push(dir);
        at = dir;
    }
    out.push("");
    out
}

fn is_under(path: &str, dir: &str) -> bool {
    dir.is_empty() || path.strip_prefix(dir).is_some_and(|p| p.starts_with('/'))
}

/// The `-r` target `target` of a file in `dir`; `None` for a URL, an absolute
/// path or one outside the repository.
fn resolve(dir: &str, target: &str) -> Option<String> {
    if target.starts_with('/') || target.contains([':', '\\', '$', '"', '\'']) {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn has_conflict_markers(text: &str) -> bool {
    text.lines().any(|l| {
        ["<<<<<<<", "=======", ">>>>>>>"]
            .iter()
            .any(|m| l.starts_with(m))
    })
}

/// One requirement, `name[extras] spec ; marker --hash=..`: its normalized
/// name and whether it has no marker. `None` for anything else, as a path or
/// URL.
fn requirement(text: &str) -> Option<(String, bool)> {
    let text = text.trim();
    if text.contains("${") {
        return None;
    }
    // Per-requirement options end the requirement.
    let text = match text.split_once(" --") {
        Some((before, options)) => {
            let known = ["hash", "config-settings", "global-option"];
            if !known.iter().any(|o| options.starts_with(o)) {
                return None;
            }
            before
        }
        None => text,
    };
    let (text, marker) = match text.split_once(';') {
        Some((before, marker)) => (before, Some(marker)),
        None => (text, None),
    };
    let rest = text.trim_start_matches(is_name_char);
    let name = text.strip_suffix(rest)?;
    let file = [".whl", ".zip", ".gz", ".bz2", ".xz", ".tar", ".tgz"];
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !name.ends_with(|c: char| c.is_ascii_alphanumeric())
        || file.iter().any(|e| name.to_ascii_lowercase().ends_with(e))
        || marker.is_some_and(|m| m.trim().is_empty())
    {
        return None;
    }
    let mut spec = rest.trim_start();
    if let Some(extras) = spec.strip_prefix('[') {
        let (extras, after) = extras.split_once(']')?;
        if !extras
            .chars()
            .all(|c| is_name_char(c) || matches!(c, ',' | ' '))
        {
            return None;
        }
        spec = after.trim_start();
    }
    let spec_char = |c: char| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                '=' | '<' | '>' | '!' | '~' | '.' | ',' | '*' | '+' | '-' | '_'
            )
            || matches!(c, ' ' | '\t' | '(' | ')')
    };
    let spec_ok = spec.is_empty()
        || spec.starts_with(['=', '<', '>', '!', '~', '(']) && spec.chars().all(spec_char);
    spec_ok.then(|| (normalize(name), marker.is_none()))
}

/// The line without its comment: a `#` at the start or after whitespace.
fn uncommented(line: &str) -> &str {
    let mut space = true;
    for (i, c) in line.char_indices() {
        if c == '#' && space {
            return line.get(..i).unwrap_or("");
        }
        space = c.is_whitespace();
    }
    line
}

/// The packages and `-r` targets of a requirements file; `None` when a line
/// may install something it does not name (`-e .`, a URL, a path) or can't
/// be read.
fn requirements(text: &str) -> Option<Reqs> {
    let mut reqs = Reqs::default();
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    while let Some(first) = lines.next() {
        // As pip does it: join continued lines, then drop the comment. A
        // comment line is never continued.
        let mut line = first.trim_end_matches('\r').to_string();
        while !line.trim_start().starts_with('#') && line.ends_with('\\') {
            line.pop();
            let Some(next) = lines.next() else { break };
            let next = next.trim_end_matches('\r');
            if next.trim_start().starts_with('#') {
                break;
            }
            line.push_str(next);
        }
        let line = uncommented(&line).trim();
        if line.is_empty() {
            continue;
        }
        if !line.starts_with('-') {
            reqs.add(requirement(line)?);
            continue;
        }
        let (option, value) = match line.split_once(['=', ' ', '\t']) {
            Some((option, value)) => (option, value.trim()),
            None => (line, ""),
        };
        match option {
            "-r" | "--requirement" if !value.is_empty() => reqs.includes.push(value.to_string()),
            "-c" | "--constraint" | "-i" | "--index-url" | "--pypi-url" | "--extra-index-url"
            | "--no-index" | "-f" | "--find-links" | "--no-binary" | "--only-binary"
            | "--prefer-binary" | "--pre" | "--trusted-host" | "--use-feature"
            | "--require-hashes" => {}
            _ => match option.strip_prefix("-r") {
                // `-rbase.txt`
                Some(target) if !target.is_empty() && value.is_empty() => {
                    reqs.includes.push(target.to_string());
                }
                _ => return None,
            },
        }
    }
    Some(reqs)
}

/// The top-level statements of a TOML text without their comments: table
/// headers and `key = value` pairs, a value over several lines included.
/// `None` for a text this simple scan can't be sure of.
fn toml_statements(text: &str) -> Option<Vec<String>> {
    if text.contains("\"\"\"") || text.contains("'''") {
        return None;
    }
    let mut out = Vec::new();
    let mut statement = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut chars = text.trim_start_matches('\u{feff}').chars();
    while let Some(mut c) = chars.next() {
        if let Some(q) = quote {
            if c == '\n' {
                return None;
            }
            statement.push(c);
            if c == '\\' && q == '"' {
                statement.push(chars.next()?);
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if c == '#' {
            match chars.find(|&c| c == '\n') {
                Some(end) => c = end,
                None => break,
            }
        }
        match c {
            '\n' if depth == 0 => {
                out.push(std::mem::take(&mut statement));
                continue;
            }
            '"' | '\'' => quote = Some(c),
            '[' | '{' => depth += 1,
            ']' | '}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        statement.push(c);
    }
    if depth != 0 || quote.is_some() {
        return None;
    }
    out.push(statement);
    Some(out)
}

/// The packages in the `[project] dependencies` of a `pyproject.toml`; `None`
/// without exactly one such array of plain requirement strings.
fn project_deps(text: &str) -> Option<Reqs> {
    let unquoted = |s: &str| s.replace([' ', '\t', '"', '\''], "");
    let mut in_project = false;
    let mut tables = 0;
    let mut array: Option<String> = None;
    for statement in toml_statements(text)? {
        let statement = statement.trim();
        if statement.starts_with('[') {
            in_project = unquoted(statement) == "[project]";
            tables += usize::from(in_project);
            continue;
        }
        let Some((key, value)) = statement.split_once('=').filter(|_| in_project) else {
            continue;
        };
        match unquoted(key).as_str() {
            "dependencies" if array.is_some() => return None,
            "dependencies" => array = Some(value.trim().to_string()),
            "dynamic" if value.contains("dependencies") => return None,
            _ => {}
        }
    }
    if tables != 1 {
        return None;
    }
    let array = array?;
    let mut rest = array.strip_prefix('[')?.strip_suffix(']')?.trim();
    let mut reqs = Reqs::default();
    while !rest.is_empty() {
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (item, after) = rest.strip_prefix(quote)?.split_once(quote)?;
        if item.contains('\\') {
            return None;
        }
        reqs.add(requirement(item)?);
        let after = after.trim_start();
        rest = match after.strip_prefix(',') {
            Some(next) => next.trim_start(),
            None if after.is_empty() => after,
            None => return None,
        };
    }
    Some(reqs)
}

/// How to read a dependency file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Requirements,
    /// Every word may name a package.
    Words,
}

fn format_of(path: &str) -> Option<Format> {
    let (dir, name) = split_path(path);
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "pyproject.toml" | "setup.py" | "setup.cfg" | "pipfile" | "pipfile.lock"
        | "environment.yml" | "environment.yaml" | "uv.lock" | "poetry.lock" | "pdm.lock" => {
            return Some(Format::Words)
        }
        _ => {}
    }
    if !name.ends_with(".txt") && !name.ends_with(".in") {
        None
    } else if name.contains("constraints") {
        Some(Format::Words)
    } else {
        let listed = name.contains("requirements") || split_path(dir).1 == "requirements";
        listed.then_some(Format::Requirements)
    }
}

type Reader = fn(&str) -> Option<Reqs>;

/// For a file whose lost packages count, the directory it is for and how to
/// read it.
fn manifest(path: &str) -> Option<(&str, Reader)> {
    let (dir, name) = split_path(path);
    if name == "pyproject.toml" {
        return Some((dir, project_deps));
    }
    let is_txt = name.to_ascii_lowercase().ends_with(".txt");
    if !is_txt || format_of(path) != Some(Format::Requirements) {
        return None;
    }
    let (parent, last) = split_path(dir);
    let dir = if last == "requirements" { parent } else { dir };
    Some((dir, requirements))
}

/// The packages one side removed from a manifest that the other side and base
/// list and the merge does not. Reads the manifests' text only.
fn lost<'a>(files: &[FileVersions<'a>]) -> Vec<Lost<'a>> {
    let mut out = Vec::new();
    for f in files {
        let sides = [
            (MergeSide::Ours, f.ours, f.theirs),
            (MergeSide::Theirs, f.theirs, f.ours),
        ];
        // Removed by one side: that side and the merge both differ from base.
        if f.merged == f.base || sides.iter().all(|(_, x, _)| *x == f.base) {
            continue;
        }
        let Some((dir, read)) = manifest(f.path) else {
            continue;
        };
        let texts = [f.base, f.ours, f.theirs, f.merged];
        if texts
            .iter()
            .any(|t| t.len() > MAX_FILE_BYTES || t.trim().is_empty())
            || has_conflict_markers(f.merged)
        {
            continue;
        }
        let (Some(base), Some(merged)) = (read(f.base), read(f.merged)) else {
            continue;
        };
        let gone: Vec<&String> = base
            .names
            .iter()
            .filter(|(name, always)| **always && !merged.names.contains_key(*name))
            .map(|(name, _)| name)
            .collect();
        if gone.is_empty() {
            continue;
        }
        for (remover, x, y) in sides {
            if x == f.base {
                continue;
            }
            let (Some(x), Some(y)) = (read(x), read(y)) else {
                continue;
            };
            for dist in &gone {
                if !x.names.contains_key(*dist) && y.names.contains_key(*dist) {
                    out.push(Lost {
                        dist: dist.to_string(),
                        manifest: f.path,
                        dir,
                        remover,
                    });
                }
            }
        }
    }
    out
}

/// The module `dist` is imported as, when that is certain.
fn import_name(dist: &str) -> Option<String> {
    if let Some((_, import)) = IMPORT_NAMES.iter().find(|(d, _)| *d == dist) {
        return Some(import.to_string());
    }
    let import = dist.replace('-', "_");
    let other = IMPORT_NAMES
        .iter()
        .any(|(_, i)| i.eq_ignore_ascii_case(&import));
    let known = other || STDLIB.binary_search(&import.as_str()).is_ok();
    (!known).then_some(import)
}

/// Whether the listed package `name` is `dist`, or may provide it or pull it
/// in by its name: `psycopg2-binary`, `requests-oauthlib`, `pyserial`.
fn related(name: &str, dist: &str) -> bool {
    if PROVIDERS.contains(&(dist, name)) {
        return true;
    }
    if let Some(rest) = name.strip_prefix(dist) {
        return rest.is_empty() || rest.starts_with('-');
    }
    match name.strip_suffix(dist) {
        Some("types-") | None => false,
        Some(rest) => rest.ends_with('-') || rest == "py",
    }
}

/// The module an absolute import node names first (`a` of `a.b`), once for
/// each name of an `import a, b`.
fn imported_modules<'a>(node: Node, src: &'a str, mut visit: impl FnMut(&'a str)) {
    let mut module = |n: Node| {
        if n.kind() == "dotted_name" {
            if let Some(text) = src.get(n.byte_range()) {
                visit(text.split('.').next().unwrap_or(text).trim());
            }
        }
    };
    match node.kind() {
        "import_statement" => {
            let mut cursor = node.walk();
            for name in node.children_by_field_name("name", &mut cursor) {
                if name.kind() == "aliased_import" {
                    if let Some(name) = name.child_by_field_name("name") {
                        module(name);
                    }
                } else {
                    module(name);
                }
            }
        }
        "import_from_statement" => {
            if let Some(name) = node.child_by_field_name("module_name") {
                module(name);
            }
        }
        _ => {}
    }
}

/// The statements at the top level of version `v` that import `module`.
fn top_imports<'a>(f: &FileAnalysis<'a>, v: usize, module: &str) -> Option<Vec<&'a str>> {
    let src = f.src[v];
    if !src.contains(module) {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let root = tree.root_node();
    let mut cursor = root.walk();
    let mut out = Vec::new();
    for node in root.children(&mut cursor) {
        let mut found = false;
        imported_modules(node, src, |m| found |= m == module);
        if found {
            out.push(src.get(node.byte_range())?);
        }
    }
    Some(out)
}

/// A new import in `file` of a package that is no longer listed.
struct Candidate<'a, 'l> {
    file: &'a str,
    import: String,
    statement: &'a str,
    lost: &'l Lost<'l>,
}

fn new_import<'a, 'l>(f: &FileAnalysis<'a>, lost: &'l Lost<'l>) -> Option<Candidate<'a, 'l>> {
    let file = f.path.filter(|p| is_under(p, lost.dir))?;
    let y = lost.remover.other().version();
    if f.lang != Language::Python || f.src[y] == f.src[BASE] {
        return None;
    }
    let import = import_name(&lost.dist)?;
    if !f.src[y].contains(&import)
        || !f.src[MERGED].contains(&import)
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return None;
    }
    let of = |v: usize| top_imports(f, v, &import);
    let (base, merged) = (of(BASE)?, of(MERGED)?);
    if of(y)?.len() <= base.len() || merged.len() <= of(lost.remover.version())?.len() {
        return None;
    }
    let new = merged.iter().find(|s| !base.contains(s));
    let statement = new.or(merged.first()).copied()?;
    Some(Candidate {
        file,
        import,
        statement,
        lost,
    })
}

/// Whether version `v` of `f` imports `module` anywhere, lazily too; `None`
/// when it mentions the name but can't be read.
fn imports(f: &FileAnalysis, v: usize, module: &str) -> Option<bool> {
    let src = f.src[v];
    if !mentions(src, module) {
        return Some(false);
    }
    let tree = f.tree(v).filter(|_| f.tree_ok(v))?;
    let mut found = false;
    walk(&tree, |node| {
        imported_modules(node, src, |m| found |= m == module);
    });
    Some(found)
}

/// Whether a Python file the manifest is for imported `module` in base and
/// surely no longer does on the removing side.
fn stopped_importing(analyses: &[FileAnalysis], lost: &Lost, module: &str) -> bool {
    let v = lost.remover.version();
    analyses.iter().any(|f| {
        f.lang == Language::Python
            && f.path.is_some_and(|p| is_under(p, lost.dir))
            && f.src[v] != f.src[BASE]
            && imports(f, v, module) == Some(false)
            && imports(f, BASE, module) == Some(true)
    })
}

/// Whether `side` still imports `module` anywhere in a file of the merge, or
/// may: a file that can't be read counts when it mentions the name.
fn still_imports(
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    side: MergeSide,
    module: &str,
) -> bool {
    let analyzed: HashSet<&str> = analyses.iter().filter_map(|f| f.path).collect();
    let unread = files.iter().any(|f| {
        let text = match side {
            MergeSide::Ours => f.ours,
            MergeSide::Theirs => f.theirs,
        };
        !analyzed.contains(f.path)
            && Language::from_path(Path::new(f.path)) == Some(Language::Python)
            && mentions(text, module)
    });
    let v = side.version();
    unread
        || analyses
            .iter()
            .any(|f| f.lang == Language::Python && imports(f, v, module) != Some(false))
}

/// What one or more dependency files list.
#[derive(Default)]
struct Listed {
    names: BTreeSet<String>,
    /// Repository paths of `-r` targets.
    includes: BTreeSet<String>,
    /// Something could not be read.
    unknown: bool,
}

impl Listed {
    /// Add the file `path`; one with an unusual name is a `-r` target.
    fn add(&mut self, path: &str, text: &str) {
        if text.len() > MAX_FILE_BYTES {
            self.unknown = true;
            return;
        }
        if format_of(path) == Some(Format::Words) {
            let words = text.split(|c: char| !is_name_char(c));
            let words = words.map(|w| w.trim_matches(['-', '_', '.']));
            self.names
                .extend(words.filter(|w| !w.is_empty()).map(normalize));
            return;
        }
        let Some(reqs) = requirements(text) else {
            self.unknown = true;
            return;
        };
        self.names.extend(reqs.names.into_keys());
        for target in reqs.includes {
            match resolve(split_path(path).0, &target) {
                Some(target) => {
                    self.includes.insert(target);
                }
                None => self.unknown = true,
            }
        }
    }

    /// Whether `dist` may still be installed.
    fn may_have(&self, dist: &str) -> bool {
        self.unknown || self.names.iter().any(|name| related(name, dist))
    }
}

/// What the merged dependency files of the merge list, their `-r` targets in
/// the merge included. Only targets outside the merge are left in `includes`.
fn listed_in_merge(files: &[FileVersions], in_merge: &HashMap<&str, &str>) -> Listed {
    let mut listed = Listed::default();
    for f in files.iter().filter(|f| format_of(f.path).is_some()) {
        listed.add(f.path, f.merged);
    }
    let mut outside = BTreeSet::new();
    let mut seen = BTreeSet::new();
    while let Some(target) = listed.includes.pop_first() {
        if !seen.insert(target.clone()) {
            continue;
        }
        match in_merge.get(target.as_str()) {
            Some(text) if text.trim().is_empty() => listed.unknown = true, // deleted
            Some(_) if format_of(&target).is_some() => {}
            Some(text) => listed.add(&target, text),
            None => {
                outside.insert(target);
            }
        }
    }
    listed.includes = outside;
    listed
}

/// Whether `path` is of a module or package named `module`.
fn is_module_path(path: &str, module: &str) -> bool {
    path.split('/').any(|part| {
        part.strip_prefix(module)
            .is_some_and(|rest| matches!(rest, "" | ".py" | ".pyi" | ".pyx"))
    })
}

/// The unchanged files that decide whether `c` is a break: usual dependency
/// files and modules of that name. [`RepoFiles`] can't list the Python paths of
/// a repository, so one under an unusual name or directory stays unseen.
fn wanted(c: &Candidate, merge: &Listed, in_merge: &HashMap<&str, &str>) -> BTreeSet<String> {
    let mut out = merge.includes.clone();
    let module = &c.import;
    // `from requests import api` may name a file of a namespace package.
    let named = c
        .statement
        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .filter(|w| !w.is_empty());
    let mut modules = vec![format!("{module}.py"), format!("{module}.pyi")];
    modules.extend(
        PACKAGE_FILES
            .into_iter()
            .chain(named)
            .map(|file| format!("{module}/{file}.py")),
    );
    for dir in ancestors(c.file) {
        out.extend(USUAL_FILES.iter().map(|name| join(dir, name)));
        for kind in REQUIREMENT_KINDS {
            for name in [
                format!("requirements-{kind}.txt"),
                format!("requirements_{kind}.txt"),
                format!("requirements.{kind}.txt"),
                format!("{kind}-requirements.txt"),
                format!("{kind}_requirements.txt"),
                format!("requirements/{kind}.txt"),
                format!("requirements/requirements-{kind}.txt"),
                format!("requirements-{kind}.in"),
                format!("requirements/{kind}.in"),
            ] {
                out.insert(join(dir, &name));
            }
        }
        for sub in PROJECT_DIRS {
            let sub = join(dir, sub);
            out.extend(USUAL_FILES.iter().map(|name| join(&sub, name)));
        }
        out.extend(modules.iter().map(|name| join(dir, name)));
        for root in SOURCE_ROOTS {
            let root = join(dir, root);
            out.extend(modules.iter().map(|name| join(&root, name)));
        }
    }
    out.retain(|p| !in_merge.contains_key(p.as_str()));
    out
}

/// Whether the unchanged files `paths` leave `c` without a provider.
/// `texts` has those that exist.
fn missing_in_repo(
    c: &Candidate,
    merge: &Listed,
    in_merge: &HashMap<&str, &str>,
    paths: &BTreeSet<String>,
    texts: &HashMap<&str, &str>,
) -> bool {
    let mut listed = Listed::default();
    for path in paths {
        let Some(text) = texts.get(path.as_str()) else {
            continue;
        };
        if format_of(path).is_some() || merge.includes.contains(path) {
            listed.add(path, text);
        } else {
            return false; // a module of the repository
        }
    }
    let read = |p: &String| {
        paths.contains(p) && texts.contains_key(p.as_str())
            // The merge's own were read before, if their name says what they are.
            || in_merge.contains_key(p.as_str()) && format_of(p).is_some()
    };
    merge.includes.iter().chain(&listed.includes).all(read) && !listed.may_have(&c.lost.dist)
}

/// Report each new import, added by one side, of a package the other side
/// removed from its requirements. `repo` reads unchanged files.
pub(super) fn removed_requirements(
    files: &[FileVersions],
    repo: Option<&dyn RepoFiles>,
    analyses: &[FileAnalysis],
    out: &mut Vec<Finding>,
) {
    let lost = lost(files);
    if lost.is_empty() {
        return;
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    for f in analyses {
        candidates.extend(lost.iter().filter_map(|l| new_import(f, l)));
    }
    candidates.retain(|c| {
        !files.iter().any(|f| is_module_path(f.path, &c.import))
            && stopped_importing(analyses, c.lost, &c.import)
            && !still_imports(files, analyses, c.lost.remover, &c.import)
    });
    // One finding when several manifests lost the package. Only now: the
    // dropped import may be in the directory of just one of them.
    let mut seen = HashSet::new();
    candidates.retain(|c| seen.insert((c.file, c.lost.dist.as_str())));
    if candidates.is_empty() {
        return;
    }
    let in_merge: HashMap<&str, &str> = files.iter().map(|f| (f.path, f.merged)).collect();
    let merge = listed_in_merge(files, &in_merge);
    candidates.retain(|c| !merge.may_have(&c.lost.dist));
    if candidates.is_empty() {
        return;
    }
    if let Some(repo) = repo {
        let wanted: Vec<BTreeSet<String>> = candidates
            .iter()
            .map(|c| wanted(c, &merge, &in_merge))
            .collect();
        let all: BTreeSet<&String> = wanted.iter().flatten().collect();
        let all: Vec<String> = all.into_iter().cloned().collect();
        let read = repo.read(&all);
        let texts: HashMap<&str, &str> = all
            .iter()
            .zip(&read)
            .filter_map(|(path, text)| Some((path.as_str(), text.as_deref()?)))
            .collect();
        let mut paths = wanted.iter();
        candidates.retain(|c| {
            paths
                .next()
                .is_some_and(|paths| missing_in_repo(c, &merge, &in_merge, paths, &texts))
        });
    } else if !merge.includes.is_empty() {
        return; // a `-r` target nobody can read
    }
    for c in candidates {
        let Lost {
            manifest,
            remover,
            dist,
            ..
        } = c.lost;
        let statement = if c.statement.contains(['\n', '\r', '`']) {
            format!("import {}", c.import)
        } else {
            c.statement.to_string()
        };
        out.push(Finding {
            path: Some(c.file.to_string()),
            kind: FindingKind::BrokenReference,
            message: format!(
                "{} removed `{dist}` from {manifest}, but {} added `{statement}`",
                remover.name(),
                remover.other().name(),
            ),
            symbol: c.import,
            side: Some(*remover),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names, those with a marker as `name;`, and `-r` targets as
    /// `-r target`; `None` as `?`.
    fn show(reqs: Option<Reqs>) -> String {
        let Some(reqs) = reqs else {
            return "?".to_string();
        };
        let names = reqs.names.into_iter();
        names
            .map(|(name, always)| if always { name } else { name + ";" })
            .chain(reqs.includes.into_iter().map(|t| format!("-r {t}")))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn requirements_table() {
        let cases = [
            ("", ""),
            ("\n  \n# requests\n", ""),
            ("flask==3.0\nrequests==2.31\n", "flask requests"),
            (
                "\u{feff}flask\r\nrequests >= 2, < 3 # why\r\n",
                "flask requests",
            ),
            ("Typing_Extensions~=4.0", "typing-extensions"),
            ("zope.interface (>=5)", "zope-interface"),
            ("requests[socks, security]==2.*", "requests"),
            ("requests; python_version < '3'\n", "requests;"),
            ("a; python_version < '3'\na>1\n", "a"),
            (
                "a==1 \\\n    --hash=sha256:ab \\\n    --hash=sha256:cd\nb\n",
                "a b",
            ),
            ("a==1 \\\n# note \\\nb\n", "a b"),
            ("a==1 \\", "a"),
            (
                "-r base.txt\n-rdev.txt\n--requirement=x.txt\n",
                " -r base.txt -r dev.txt -r x.txt",
            ),
            (
                "-c constraints.txt\n--pre\n-i https://${T}@host/simple\na\n",
                "a",
            ),
            ("# é\na==1 # naïve\n", "a"),
            ("é==1\n", "?"),
            ("a==é\n", "?"),
            ("-e .\n", "?"),
            ("--editable=.\n", "?"),
            ("-r\n", "?"),
            ("./lib\n", "?"),
            ("lib/a\n", "?"),
            ("a-1.0-py3-none-any.whl\n", "?"),
            ("https://host/a.zip\n", "?"),
            ("a @ https://host/a.zip\n", "?"),
            ("a==${V}\n", "?"),
            ("a 1.0\n", "?"),
            ("a[b\n", "?"),
            ("a;\n", "?"),
            ("a --what\n", "?"),
            ("<<<<<<< ours\na\n", "?"),
        ];
        for (text, want) in cases {
            assert_eq!(show(requirements(text)), want.trim(), "{text:?}");
        }
    }

    #[test]
    fn project_deps_table() {
        let cases = [
            ("", "?"),
            ("[project]\nname = \"x\"\n", "?"),
            ("[project]\ndependencies = []\n", ""),
            ("[project]\ndependencies = [\"a>=1\", 'b[c]; os_name == \"nt\"',]\n", "a b;"),
            ("\u{feff}[project]\r\ndependencies = [\r\n  \"a\", # é \"no\"\r\n  \"b\"\r\n]\r\n", "a b"),
            ("[ \"project\" ] # c\n\"dependencies\" = [\"a\"]", "a"),
            ("[project]\ndescription = \"é [ # \\\" \"\ndependencies = [\"a\"]\n[tool.x]\ndependencies = [\"b\"]\n", "a"),
            ("[project]\nauthors = [\n  {name = \"x\"},\n]\ndependencies = [\"a\"]\n", "a"),
            ("[tool.poetry]\ndependencies = [\"a\"]\n", "?"),
            ("[project]\ndependencies = [\"a\"\n", "?"),
            ("[project]\ndependencies = [\"a\n", "?"),
            ("[project]\ndependencies = [\"a\" \"b\"]\n", "?"),
            ("[project]\ndependencies = [\"a\", [\"b\"]]\n", "?"),
            ("[project]\ndependencies = [\"\\u0061\"]\n", "?"),
            ("[project]\ndependencies = \"a\"\n", "?"),
            ("[project]\ndependencies = [\"a\"]\ndependencies = [\"b\"]\n", "?"),
            ("[project]\ndependencies = [\"a\"]\n[project]\n", "?"),
            ("[project]\ndynamic = [\"dependencies\"]\n", "?"),
            ("[project]\ndependencies = [\"a @ file:///a\"]\n", "?"),
            ("[project]\nx = \"\"\"\n\"\"\"\ndependencies = [\"a\"]\n", "?"),
            ("[project]\nx = \"\\", "?"),
            ("]\n", "?"),
        ];
        for (text, want) in cases {
            assert_eq!(show(project_deps(text)), want, "{text:?}");
        }
    }

    /// `lost` of one manifest, `x` being ours, as `dist dir`.
    fn lost_of(path: &str, [base, x, y, merged]: [&str; 4]) -> Vec<String> {
        let file = FileVersions {
            path,
            base,
            ours: x,
            theirs: y,
            merged,
        };
        let found = lost(&[file]);
        assert!(found.iter().all(|l| l.remover == MergeSide::Ours));
        found
            .iter()
            .map(|l| format!("{} {}", l.dist, l.dir))
            .collect()
    }

    #[test]
    fn lost_is_empty_without_a_removal() {
        let cases = [
            ("unchanged", ["a\nb\n"; 4]),
            ("bumped", ["a==1\n", "a==2\n", "a==1\n", "a==2\n"]),
            ("added", ["a\n", "a\nb\n", "a\n", "a\nb\n"]),
            ("removed by both", ["a\nb\n", "a\n", "a\n", "a\n"]),
            ("kept by the merge", ["a\nb\n", "a\n", "a\nb\n", "a\nb\n"]),
            ("not in base", ["a\n", "a\n", "a\nb\n", "a\n"]),
            ("deleted", ["a\nb\n", "", "a\nb\n", ""]),
            (
                "only with a marker",
                ["a\nb; x\n", "a\n", "a\nb; x\n", "a\n"],
            ),
        ];
        for (name, versions) in cases {
            let found = lost_of("requirements.txt", versions);
            assert!(found.is_empty(), "{name}: {found:?}");
        }
        let removed = ["a\nb\n", "a\n", "a\nb\n", "a\n"];
        for path in ["constraints.txt", "requirements.in", "notes.txt", "a.py"] {
            assert!(lost_of(path, removed).is_empty(), "{path}");
        }
    }

    #[test]
    fn lost_knows_the_manifests_directory() {
        for (path, dir) in [
            ("requirements.txt", ""),
            ("x/requirements-dev.txt", "x"),
            ("requirements/base.txt", ""),
            ("x/requirements/base.txt", "x"),
        ] {
            let found = lost_of(path, ["a\nb\n", "a\n", "a\nb\n", "a\n"]);
            assert_eq!(found, [format!("b {dir}")], "{path}");
        }
    }

    #[test]
    fn related_table() {
        for (name, dist, want) in [
            ("requests", "requests", true),
            ("requests-oauthlib", "requests", true),
            ("python-magic", "magic", true),
            ("pyserial", "serial", true),
            ("beautifulsoup4", "bs4", true),
            ("pandas", "numpy", true),
            ("numpy", "pandas", false),
            ("types-requests", "requests", false),
            ("requests2", "requests", false),
            ("grequests", "requests", false),
            ("flask", "requests", false),
        ] {
            assert_eq!(related(name, dist), want, "{name} for {dist}");
        }
    }

    #[test]
    fn import_name_table() {
        assert!(STDLIB.windows(2).all(|w| w[0] < w[1]), "sorted");
        for (dist, want) in [
            ("requests", Some("requests")),
            ("typing-extensions", Some("typing_extensions")),
            ("pyyaml", Some("yaml")),
            ("pillow", Some("PIL")),
            ("scikit-learn", Some("sklearn")),
            ("sklearn", None),
            ("dataclasses", None),
            ("typing", None),
            ("distutils", None),
            ("setuptools", None),
        ] {
            assert_eq!(import_name(dist).as_deref(), want, "{dist}");
        }
    }

    #[test]
    fn resolve_table() {
        for (dir, target, want) in [
            ("", "base.txt", Some("base.txt")),
            ("x/requirements", "./../base.txt", Some("x/base.txt")),
            ("", "../base.txt", None),
            ("", "/base.txt", None),
            ("", "https://host/base.txt", None),
            ("", "${DIR}/base.txt", None),
        ] {
            assert_eq!(resolve(dir, target).as_deref(), want, "{dir:?} {target:?}");
        }
    }
}
