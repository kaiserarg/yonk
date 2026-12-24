//! Python: pytest test discovery, `import` / `from ... import` statements,
//! module resolution against the repo root, `src/` and the package roots the
//! repo's config files name (`packages/*/src/`), and `conftest.py` fixtures,
//! which pytest injects into tests by name.

use super::ecma::{join, normalize, parent};
use super::pytest_config::{package_roots, pythonpath, CONFIG_FILES};
use super::scan::{is_identifier, top_symbol, FileScan, Import, ImportScan, MODULE};
use super::{Framework, LangSupport, Repo};
use crate::parse::{named_children, parse_with_tree, text, Parsed};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, PoisonError};
use tree_sitter::Node;

pub(super) struct Python;

impl LangSupport for Python {
    /// pytest's default `python_files`: `test_*.py` and `*_test.py`.
    fn is_test(&self, path: &str) -> bool {
        let file = path.rsplit('/').next().unwrap_or(path);
        let Some(stem) = file.strip_suffix(".py") else {
            return false;
        };
        stem.starts_with("test_") || stem.ends_with("_test")
    }

    fn framework(&self, _path: &str, _repo: &Repo) -> Framework {
        Framework::Pytest
    }

    /// `getattr(obj, "run")` calls `run` by name.
    fn string_mentions(&self) -> bool {
        true
    }

    /// Every use but `ns.member`: `getattr(ns, name)`, `f(ns)`, `x = ns`,
    /// and a local that rebinds the name (`core = ...`). The `member` of
    /// `obj.member` names no local at all.
    fn bare_use(&self, node: Node) -> bool {
        !matches!(node.parent(), Some(p) if p.kind() == "attribute")
    }

    /// `getattr(ns, "Kind")`, `getattr(ns, "Kind", None)`, `hasattr`,
    /// `setattr` and `delattr` with a plain identifier-shaped string literal
    /// as the name: the same lookup as `ns.Kind`. A computed name
    /// (`"do_" + x`, a variable, an f-string with fields, escapes) is not
    /// literal and stays a bare use.
    fn literal_member<'s>(&self, node: Node, src: &'s str) -> Option<&'s str> {
        let args = node.parent().filter(|p| p.kind() == "argument_list")?;
        let call = args.parent().filter(|c| c.kind() == "call")?;
        let func = call.child_by_field_name("function")?;
        if func.kind() != "identifier"
            || !matches!(
                text(func, src),
                "getattr" | "hasattr" | "setattr" | "delattr"
            )
        {
            return None;
        }
        let mut cursor = args.walk();
        let mut named = args.named_children(&mut cursor);
        if named.next()? != node {
            return None;
        }
        let name = named.next().filter(|n| n.kind() == "string")?;
        // `string_start`, one `string_content`, `string_end`: no
        // interpolation, no implicit concatenation.
        let mut cursor = name.walk();
        let mut content = None;
        for part in name.children(&mut cursor) {
            match part.kind() {
                "string_start" | "string_end" => {}
                "string_content" if content.is_none() && part.named_child_count() == 0 => {
                    content = Some(text(part, src));
                }
                _ => return None,
            }
        }
        content.filter(|s| is_identifier(s))
    }

    fn scan_imports(&self, root: Node, src: &str, out: &mut ImportScan) {
        let env = Bindings::of(root, src);
        out.defs_only = true;
        for stmt in named_children(root) {
            if !statement_defs_only(stmt, src, &env, 0) {
                out.defs_only = false;
                out.load_at.push(stmt.start_byte());
            }
        }
        super::python_classes::scan(root, src, out);
        let mut fixtures_by_string = false;
        let mut lookups: BTreeSet<Lookup> = BTreeSet::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "import_statement" => {
                    out.ranges.push(node.byte_range());
                    import_statement(node, src, out);
                }
                "import_from_statement" => {
                    out.ranges.push(node.byte_range());
                    import_from(node, src, out);
                }
                "future_import_statement" => out.ranges.push(node.byte_range()),
                "identifier" if matches!(text(node, src), "usefixtures" | "getfixturevalue") => {
                    fixtures_by_string = true;
                }
                kind => {
                    if kind == "call" {
                        lookups.extend(dotted_lookup(node, src));
                    }
                    let mut cursor = node.walk();
                    stack.extend(node.children(&mut cursor));
                }
            }
        }
        super::python_classes::imported_calls(root, src, out);
        pytest_plugins(root, src, out);
        if fixtures_by_string {
            conftests_as_a_whole(out);
        }
        bind_lookups(&lookups, out);
    }

    /// `spec` is a dotted module name, optionally relative (`.m`, `..pkg.m`).
    /// An absolute one that exists under several import roots names all of
    /// them: which comes first on `sys.path` depends on how pytest is run,
    /// and an extra edge only selects more tests.
    fn resolve(&self, spec: &str, from: &str, repo: &Repo) -> Vec<String> {
        let dots = spec.len() - spec.trim_start_matches('.').len();
        let rel = spec[dots..].replace('.', "/");
        let bases: Vec<String> = if dots > 0 {
            let mut dir = parent(from);
            for _ in 1..dots {
                if dir.is_empty() {
                    return Vec::new();
                }
                dir = parent(dir);
            }
            vec![dir.to_string()]
        } else {
            // sys.path as pytest usually sees it: the repo root, a `src/`
            // layout, pytest's `rootdir` for the importing file (see
            // [`own_bases`]), and the roots of the repo's packages.
            let mut bases = vec![String::new(), "src".to_string()];
            for own in own_bases(self.is_test(from), from, repo) {
                if !bases.contains(&own) {
                    bases.push(own);
                }
            }
            let first = rel.split('/').next().unwrap_or_default();
            for root in package_bases(first, from, repo, &bases) {
                if !bases.contains(&root) {
                    bases.push(root);
                }
            }
            bases
        };
        let mut hits = Vec::new();
        for base in bases {
            let Some(path) = normalize(&join(&base, &rel)) else {
                continue;
            };
            let candidates = if path.is_empty() || path == base {
                vec![join(&path, "__init__.py")]
            } else {
                vec![
                    format!("{path}.py"),
                    format!("{path}.pyi"),
                    join(&path, "__init__.py"),
                    join(&path, "__init__.pyi"),
                ]
            };
            if let Some(found) = candidates.into_iter().find(|c| repo.has_file(c)) {
                if !hits.contains(&found) {
                    hits.push(found);
                }
            }
        }
        hits
    }

    /// `from pkg import name` binds a submodule when `pkg/name.py` exists.
    /// With `pkg` under several roots, `name` may also be what a `pkg`
    /// without that submodule defines: those `pkg` files are included, since
    /// the graph takes a name with a submodule for nothing else.
    fn submodule(&self, spec: &str, name: &str, from: &str, repo: &Repo) -> Vec<String> {
        let full = if spec.ends_with('.') {
            format!("{spec}{name}")
        } else {
            format!("{spec}.{name}")
        };
        let mut hits = self.resolve(&full, from, repo);
        if !hits.is_empty() {
            let others: Vec<String> = self
                .resolve(spec, from, repo)
                .into_iter()
                .filter(|module| !hits.iter().any(|hit| holds(module, hit)))
                .collect();
            hits.extend(others);
        }
        hits
    }

    /// `pkg/__init__.py` importing names from a module of its own package
    /// (`from .types import Kind`, `from pkg.types import Kind`) re-exports
    /// them: a file importing `pkg` depends on the defining module only
    /// through the names it uses. Not for a package that imports or
    /// assigns `__getattr__` or star-imports (any name may come from
    /// anywhere), or whose own top-level code does more than import and
    /// define (`sys.modules[__name__].__class__ = ...`); not for a target
    /// outside the package, or one whose top-level code does more than
    /// import and define (a `register(...)` call, a monkeypatch): importing
    /// `pkg` runs it, so every importer depends on it. A `def __getattr__`
    /// is fine: users of `pkg` depend on it too (see the graph's resolver).
    fn reexport_attr(
        &self,
        file: &str,
        scan: &FileScan,
        target: &str,
        target_scan: Option<&FileScan>,
    ) -> Option<String> {
        let name = file.rsplit('/').next().unwrap_or(file);
        if name != "__init__.py" && name != "__init__.pyi" {
            return None;
        }
        if runs_code_on_import(scan) || runs_code_on_import(target_scan?) {
            return None;
        }
        // A `def __getattr__` here only answers names the module doesn't
        // bind (PEP 562), and every user of a namespace depends on it. One
        // imported from elsewhere may come from anywhere (an assigned one
        // makes this file not `defs_only`).
        if scan.imports.iter().any(|i| match i {
            Import::Star { .. } => true,
            Import::Named { local, .. } | Import::Namespace { local, .. } => local == "__getattr__",
            _ => false,
        }) {
            return None;
        }
        let dir = parent(file);
        let rest = if dir.is_empty() {
            target
        } else {
            target.strip_prefix(dir)?.strip_prefix('/')?
        };
        let first = rest.split('/').next()?;
        let attr = first
            .strip_suffix(".py")
            .or_else(|| first.strip_suffix(".pyi"))
            .unwrap_or(first);
        (!attr.is_empty() && !attr.starts_with("__init__")).then(|| attr.to_string())
    }

    /// pytest loads every `conftest.py` from the test's directory up to the
    /// root, and their fixtures are used by parameter name.
    fn peers(&self, path: &str, repo: &Repo) -> Vec<String> {
        if !self.is_test(path) && !path.ends_with("conftest.py") {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut dir = parent(path);
        loop {
            let conftest = join(dir, "conftest.py");
            if conftest != path && repo.has_file(&conftest) {
                out.push(conftest);
            }
            if dir.is_empty() {
                break;
            }
            dir = parent(dir);
        }
        if self.is_test(path) {
            for p in repo.pytest_entry_points.iter() {
                if p != path && !out.contains(p) {
                    out.push(p.clone());
                }
            }
            // `-p` plugins of pytest configs from the test's directory up:
            // the union of all, which only selects more tests.
            let mut dir = parent(path);
            loop {
                for p in repo.pytest_config_plugins(dir).iter() {
                    if p != path && !out.contains(p) {
                        out.push(p.clone());
                    }
                }
                if dir.is_empty() {
                    break;
                }
                dir = parent(dir);
            }
        }
        out
    }
}

/// A lookup by name on a dotted object, `getattr(ns.sub.m, "f")`: the first
/// name (`ns`), the rest of the path (`sub.m`), and the member, or
/// [`ANY_NAME`] for a computed one.
type Lookup<'s> = (&'s str, String, &'s str);

/// A member no module has: an import of it depends on the whole module.
const ANY_NAME: &str = "*";

/// The [`Lookup`] `call` makes, if it is one. A lookup on a plain name is
/// [`LangSupport::literal_member`]'s or a bare use.
fn dotted_lookup<'s>(call: Node, src: &'s str) -> Option<Lookup<'s>> {
    let func = call.child_by_field_name("function")?;
    if func.kind() != "identifier"
        || !matches!(
            text(func, src),
            "getattr" | "hasattr" | "setattr" | "delattr"
        )
    {
        return None;
    }
    let args = named_children(call.child_by_field_name("arguments")?);
    let mut args = args.into_iter().filter(|a| a.kind() != "comment");
    let mut object = args.next()?;
    let mut path: Vec<&str> = Vec::new();
    while object.kind() == "attribute" {
        path.push(text(object.child_by_field_name("attribute")?, src));
        object = object.child_by_field_name("object")?;
    }
    if path.is_empty() || object.kind() != "identifier" {
        return None;
    }
    path.reverse();
    let parts = args
        .next()
        .filter(|n| n.kind() == "string")
        .map(named_children)
        .unwrap_or_default();
    let member = match parts.as_slice() {
        [_, name, _] if name.kind() == "string_content" && name.named_child_count() == 0 => {
            Some(text(*name, src)).filter(|s| is_identifier(s))
        }
        _ => None,
    };
    Some((
        text(object, src),
        path.join("."),
        member.unwrap_or(ANY_NAME),
    ))
}

/// Make every use of `ns` in this file also depend on what
/// `getattr(ns.sub, "f")` looks up, as if `ns` were bound by `from ns.sub
/// import f` too. The name `ns` keeps its own bindings and the code its
/// references, so this only adds dependencies: naming `f` as a member of
/// `ns`, or `ns` as used bare, would replace the ones `ns.other` has. A path
/// that is no module (`getattr(ns.Class, "f")`) resolves to nothing.
fn bind_lookups(lookups: &BTreeSet<Lookup>, out: &mut ImportScan) {
    let mut added: BTreeSet<(&str, String, &str)> = BTreeSet::new();
    for (local, path, member) in lookups {
        for import in &out.imports {
            let base = match import {
                // `import a.b` is recorded for `a` too: that one is the base.
                Import::Namespace { local: l, spec } if l == local => spec.clone(),
                Import::Named {
                    local: l,
                    spec,
                    name,
                } if l == local => {
                    let dot = if spec.ends_with('.') { "" } else { "." };
                    format!("{spec}{dot}{name}")
                }
                _ => continue,
            };
            added.insert((local, format!("{base}.{path}"), member));
        }
    }
    let added: Vec<Import> = added
        .into_iter()
        .map(|(local, spec, name)| Import::Named {
            local: local.to_string(),
            spec,
            name: name.to_string(),
        })
        .collect();
    out.imports.extend(added);
}

/// `@pytest.mark.usefixtures("db")` and `request.getfixturevalue("db")` name
/// a fixture by a string, which may be computed: a file with either depends
/// on every fixture of the `conftest.py` files above it. A spec with more
/// dots than the file has parents resolves to nothing.
fn conftests_as_a_whole(out: &mut ImportScan) {
    out.imports
        .extend((1..=MAX_NESTING).map(|dots| Import::Opaque {
            spec: format!("{}conftest", ".".repeat(dots)),
        }));
}

/// The directories an absolute import in `from` may resolve against,
/// besides the repo root and `src/`. Python 3 has no implicit relative
/// imports: a module's own directory is on `sys.path` only as pytest's
/// basedir (with `--import-mode=prepend`), the first directory up from a
/// test or `conftest.py` that is not a package. So a module inside a
/// package (`src/click/core.py` with `src/click/__init__.py`) does not see
/// its siblings by bare name: `from types import TracebackType` there is
/// the standard library, not `src/click/types.py`. Its basedir
/// (`src/`) is a base instead. A test or `conftest.py` keeps its own
/// directory too, as does any module outside a package (scripts,
/// namespace packages): an extra edge only selects more tests.
fn own_bases(is_test: bool, from: &str, repo: &Repo) -> Vec<String> {
    let own = parent(from);
    let conftest = from.rsplit('/').next() == Some("conftest.py");
    let mut out = Vec::new();
    if !is_package(own, repo) {
        out.push(own.to_string());
        return out;
    }
    if is_test || conftest {
        out.push(own.to_string());
    }
    let mut dir = own;
    while !dir.is_empty() && is_package(dir, repo) {
        dir = parent(dir);
    }
    out.push(dir.to_string());
    out
}

/// Whether `dir` is a regular package (has an `__init__.py`).
fn is_package(dir: &str, repo: &Repo) -> bool {
    repo.has_file(&join(dir, "__init__.py")) || repo.has_file(&join(dir, "__init__.pyi"))
}

/// Whether the file `hit` is inside the package that the file `module`
/// (`a/pkg/__init__.py`, or `a/pkg.py` next to `a/pkg/`) stands for.
fn holds(module: &str, hit: &str) -> bool {
    let stem = module.strip_suffix(".pyi").or(module.strip_suffix(".py"));
    let stem = stem.unwrap_or(module);
    let dir = match stem.strip_suffix("__init__") {
        Some(dir) if dir.is_empty() || dir.ends_with('/') => dir.trim_end_matches('/'),
        _ => stem,
    };
    dir.is_empty()
        || hit
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Keys of [`import_roots`] in the cache of `-p` plugins per directory
/// (`Repo::pytest_configs`), which no directory can have: a path holds no
/// NUL. [`ROOTS_DONE`] is set once the roots are computed.
const ROOTS_DONE: &str = "\0done";
/// The roots pytest's `pythonpath` names.
const ROOTS_EXPLICIT: &str = "\0explicit";
/// Plus a name: the roots that hold a module or package of that name.
const ROOTS_OF: &str = "\0root:";

/// The [`import_roots`] an absolute import of `first` in `from` may resolve
/// against, given its other `bases`. [`own_bases`] decides whether a module
/// inside a package sees its siblings by bare name: a `setup.py` in the
/// package's directory doesn't make it so, only an explicit `pythonpath`.
fn package_bases(first: &str, from: &str, repo: &Repo, bases: &[String]) -> Vec<String> {
    let own = parent(from);
    let mut roots = import_roots(repo, &format!("{ROOTS_OF}{first}")).to_vec();
    roots.retain(|root| {
        root != own
            || !is_package(own, repo)
            || bases.contains(root)
            || import_roots(repo, ROOTS_EXPLICIT).contains(root)
    });
    roots
}

/// The import roots stored under `key` (see [`ROOTS_OF`]). They are
/// computed on the first call and kept in the repo's cache of pytest
/// configs, whose other readers look its values up as indexed files: a
/// directory never is one.
fn import_roots(repo: &Repo, key: &str) -> Arc<[String]> {
    let cache = || {
        repo.pytest_configs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    {
        let cache = cache();
        if cache.contains_key(ROOTS_DONE) {
            return cache.get(key).cloned().unwrap_or_default();
        }
    }
    // Not under the lock, which isn't reentrant.
    let found = find_import_roots(repo);
    let mut cache = cache();
    cache.extend(found);
    cache.get(key).cloned().unwrap_or_default()
}

/// Every entry [`import_roots`] serves: the directories the config files
/// next to or above a Python file name as import roots, by the modules and
/// packages (with or without an `__init__.py`) directly inside them.
fn find_import_roots(repo: &Repo) -> HashMap<String, Arc<[String]>> {
    let python = || {
        repo.files
            .iter()
            .filter(|f| f.ends_with(".py") || f.ends_with(".pyi"))
    };
    let mut dirs: BTreeSet<&str> = BTreeSet::new();
    for file in python() {
        let mut dir = parent(file);
        while dirs.insert(dir) && !dir.is_empty() {
            dir = parent(dir);
        }
    }
    let mut roots: BTreeSet<String> = BTreeSet::new();
    let mut explicit: BTreeSet<String> = BTreeSet::new();
    for dir in dirs {
        // `None` for a path outside the repo.
        let root = |path: &String| match path.starts_with('/') {
            true => None,
            false => normalize(&join(dir, path)),
        };
        for name in CONFIG_FILES.into_iter().chain(["setup.py"]) {
            let path = join(dir, name);
            // A `setup.py` that can't be read still marks a project.
            let text = repo
                .read(&path)
                .or_else(|| repo.has_file(&path).then(String::new));
            let Some(text) = text else {
                continue;
            };
            roots.extend(package_roots(name, &text).iter().filter_map(root));
            explicit.extend(pythonpath(name, &text).iter().filter_map(root));
        }
    }
    roots.extend(explicit.iter().cloned());

    let mut by_name: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for file in python() {
        let mut child = file.as_str();
        while !child.is_empty() {
            let dir = parent(child);
            if roots.contains(dir) {
                let name = child[dir.len()..].trim_start_matches('/');
                let name = name.strip_suffix(".pyi").unwrap_or(name);
                let name = name.strip_suffix(".py").unwrap_or(name);
                by_name.entry(name).or_default().insert(dir);
            }
            child = dir;
        }
    }
    let mut out: HashMap<String, Arc<[String]>> = by_name
        .into_iter()
        .map(|(name, dirs)| {
            let dirs = dirs.into_iter().map(str::to_string).collect();
            (format!("{ROOTS_OF}{name}"), dirs)
        })
        .collect();
    out.insert(ROOTS_EXPLICIT.to_string(), explicit.into_iter().collect());
    out.insert(ROOTS_DONE.to_string(), Arc::default());
    out
}

/// Whether a module's top-level code does more than import and define
/// names (see [`defs_only`]). A patch of another module
/// (`core.Core.run = ...` after `from . import core`) is such code.
fn runs_code_on_import(scan: &FileScan) -> bool {
    !scan.defs_only
}

/// A check of whether an entity of the Python module `module` (the text
/// of one top-level entity, whose decorators and calls the module's
/// imports name) runs code on import beyond defining its name (see
/// [`defs_only`]). Yes if the module or the entity doesn't parse cleanly.
pub(super) fn load_runner(module: &str) -> impl Fn(&str) -> bool + '_ {
    let env = parse_with_tree(Language::Python, module)
        .ok()
        .filter(|p| !p.tree.root_node().has_error())
        .map(|p| Bindings::of(p.tree.root_node(), module));
    move |entity| {
        let Some(env) = &env else {
            return true;
        };
        match parse_with_tree(Language::Python, entity) {
            Ok(p) if !p.tree.root_node().has_error() => {
                !defs_only(p.tree.root_node(), entity, env, 0)
            }
            _ => true,
        }
    }
}

/// Whether the statements of a module (or of a block in its top-level
/// code, or of a class body) only import and define names. Allowed:
/// imports, `def`, `class`, docstrings, `pass`, `...`, `type` aliases,
/// assignments whose targets are plain names, and `if` / `try` blocks of
/// those whose conditions call nothing (`if TYPE_CHECKING:`,
/// `elif sys.version_info >= (3, 13):`). A class body is held to the same
/// rules, since it runs on import too.
///
/// Every call that runs while the module loads must be a known
/// value-building call of the standard library (see [`known_calls`]): in
/// an assignment (`T = t.TypeVar("T")`, `log = logging.getLogger(...)`), a
/// decorator (`@dataclass(frozen=True)`, `@property`), a class's bases and
/// keywords, a parameter's default or annotation. Anything else may
/// register or patch something a test depends on just by importing the
/// package, so it counts as code: a call statement (`register("json")`),
/// a call in a constant (`JSON = register("json")`), a decorator
/// (`@app.route("/")`, `@abc.Mapping.register` as in jinja2's `Context`),
/// a patch (`core.Core.run = ...`, `REGISTRY["x"] = ...`), a loop, a
/// `with`, an `assert`. Accepted residual risk: attribute reads, operators
/// and subscripts (`X = REGISTRY["a"]`), and a subclass registering itself
/// through its base's `__init_subclass__` or metaclass.
fn defs_only(block: Node, src: &str, env: &Bindings, depth: usize) -> bool {
    depth <= MAX_NESTING
        && named_children(block)
            .into_iter()
            .all(|stmt| statement_defs_only(stmt, src, env, depth))
}

/// [`defs_only`] for one statement of a block at nesting `depth`.
fn statement_defs_only(stmt: Node, src: &str, env: &Bindings, depth: usize) -> bool {
    let nested = |b: Node| defs_only(b, src, env, depth + 1);
    let known = |n: Node| known_calls(n, src, env);
    // A `def` or `class` without its decorators.
    let definition = |d: Node| match d.kind() {
        "function_definition" => ["parameters", "return_type", "type_parameters"]
            .iter()
            .all(|f| d.child_by_field_name(f).map_or(true, known)),
        "class_definition" => {
            ["superclasses", "type_parameters"]
                .iter()
                .all(|f| d.child_by_field_name(f).map_or(true, known))
                && d.child_by_field_name("body").is_some_and(nested)
        }
        _ => false,
    };
    match stmt.kind() {
        "import_statement"
        | "import_from_statement"
        | "future_import_statement"
        | "pass_statement"
        | "type_alias_statement"
        | "comment" => true,
        "function_definition" | "class_definition" => definition(stmt),
        "decorated_definition" => named_children(stmt).into_iter().all(|c| match c.kind() {
            "decorator" => known_decorator(c, src, env),
            "comment" => true,
            _ => definition(c),
        }),
        "expression_statement" => named_children(stmt).into_iter().all(|e| match e.kind() {
            // A docstring; an f-string may run code.
            "string" | "concatenated_string" => !has_kind(e, &["interpolation"]),
            "ellipsis" => true,
            "assignment" => assignment_binds_names(e, src) && known(e),
            _ => false,
        }),
        "if_statement" => {
            let mut cursor = stmt.walk();
            let alts: Vec<Node> = stmt
                .children_by_field_name("alternative", &mut cursor)
                .collect();
            let branch = |b: Node| {
                b.child_by_field_name("condition")
                    .is_some_and(|c| !has_call(c))
                    && b.child_by_field_name("consequence").is_some_and(nested)
            };
            branch(stmt)
                && alts.into_iter().all(|alt| match alt.kind() {
                    "elif_clause" => branch(alt),
                    "else_clause" => alt.child_by_field_name("body").is_some_and(nested),
                    _ => false,
                })
        }
        "try_statement" => named_children(stmt)
            .into_iter()
            .all(|part| match part.kind() {
                "block" => nested(part),
                "comment" => true,
                "except_clause" | "else_clause" | "finally_clause" => {
                    named_children(part).into_iter().all(|c| match c.kind() {
                        "block" => nested(c),
                        // The exception types caught: `except ImportError:`.
                        _ => !has_call(c),
                    })
                }
                _ => false,
            }),
        _ => false,
    }
}

/// How deeply `if` / `try` blocks and class bodies may nest before
/// [`defs_only`] gives up (and says no), so a pathological file can't
/// overflow the stack.
const MAX_NESTING: usize = 32;

/// The calls [`defs_only`] lets a module run on import: standard library
/// functions, classes and decorators that only build a value (or, for
/// `logging.getLogger`, a logger nobody configures by importing), by
/// qualified name. A name the module binds itself (`def field(...)`,
/// `from .utils import dataclass`) is never one of them, nor is a builtin
/// name when the module star-imports.
const KNOWN_CALLS: &[&str] = &[
    "abc.abstractmethod",
    "builtins.bool",
    "builtins.bytes",
    "builtins.chr",
    "builtins.classmethod",
    "builtins.dict",
    "builtins.float",
    "builtins.frozenset",
    "builtins.int",
    "builtins.len",
    "builtins.list",
    "builtins.object",
    "builtins.ord",
    "builtins.property",
    "builtins.range",
    "builtins.set",
    "builtins.staticmethod",
    "builtins.str",
    "builtins.tuple",
    "collections.namedtuple",
    "contextlib.asynccontextmanager",
    "contextlib.contextmanager",
    "dataclasses.dataclass",
    "dataclasses.field",
    "enum.auto",
    "enum.unique",
    "functools.cache",
    "functools.cached_property",
    "functools.lru_cache",
    "functools.partial",
    "functools.total_ordering",
    "logging.getLogger",
    "operator.attrgetter",
    "operator.itemgetter",
    "re.compile",
    "typing.NamedTuple",
    "typing.NewType",
    "typing.ParamSpec",
    "typing.TypeVar",
    "typing.TypeVarTuple",
    "typing.TypedDict",
    "typing.cast",
    "typing.final",
    "typing.overload",
    "typing.override",
    "typing.runtime_checkable",
    "typing_extensions.NamedTuple",
    "typing_extensions.NewType",
    "typing_extensions.ParamSpec",
    "typing_extensions.TypeVar",
    "typing_extensions.TypeVarTuple",
    "typing_extensions.TypedDict",
    "typing_extensions.cast",
    "typing_extensions.deprecated",
    "typing_extensions.final",
    "typing_extensions.overload",
    "typing_extensions.override",
    "typing_extensions.runtime_checkable",
    "warnings.deprecated",
];

/// Whether every call in `node` (outside lambda bodies, which don't run
/// yet) calls one of [`KNOWN_CALLS`]; no `await` or walrus either.
fn known_calls(node: Node, src: &str, env: &Bindings) -> bool {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "await" | "named_expression" => return false,
            "call" => {
                if !n
                    .child_by_field_name("function")
                    .is_some_and(|f| known_callee(f, src, env))
                {
                    return false;
                }
            }
            "lambda" => {
                // Only the defaults of its parameters run now.
                stack.extend(n.child_by_field_name("parameters"));
                continue;
            }
            _ => {}
        }
        stack.extend(named_children(n));
    }
    true
}

/// Whether a decorator only builds a value: a call or name of
/// [`KNOWN_CALLS`] (`@dataclass`, `@lru_cache(maxsize=None)`), or a
/// property's accessor (`@value.setter`, `value` defined in this module).
fn known_decorator(dec: Node, src: &str, env: &Bindings) -> bool {
    let Some(expr) = named_children(dec)
        .into_iter()
        .find(|n| n.kind() != "comment")
    else {
        return false;
    };
    if expr.kind() == "call" {
        return known_calls(expr, src, env) || plain_fixture(expr, src, env);
    }
    let accessor = expr.kind() == "attribute"
        && expr
            .child_by_field_name("attribute")
            .is_some_and(|a| matches!(text(a, src), "setter" | "getter" | "deleter"))
        && expr.child_by_field_name("object").is_some_and(|o| {
            o.kind() == "identifier"
                && env
                    .names
                    .get(text(o, src))
                    .is_some_and(|b| b.iter().all(Option::is_none))
        });
    accessor || known_callee(expr, src, env) || is_fixture(expr, src, env)
}

/// Whether `callee` names `pytest.fixture` through every binding the
/// module has for its first name.
fn is_fixture(callee: Node, src: &str, env: &Bindings) -> bool {
    env.qualified(callee, src)
        .is_some_and(|names| !names.is_empty() && names.iter().all(|q| q == "pytest.fixture"))
}

/// `@pytest.fixture(scope="module", params=[...])`: registering a fixture
/// changes nothing for a test that doesn't request it by name, and the
/// graph links requesters to it. Not with `autouse` (every test in its
/// scope uses it unnamed) or `name` (requested under another name), and
/// the arguments must only build values (see [`known_calls`]).
fn plain_fixture(call: Node, src: &str, env: &Bindings) -> bool {
    if !call
        .child_by_field_name("function")
        .is_some_and(|f| is_fixture(f, src, env))
    {
        return false;
    }
    call.child_by_field_name("arguments").map_or(true, |args| {
        named_children(args).into_iter().all(|a| match a.kind() {
            "keyword_argument" => {
                !a.child_by_field_name("name")
                    .is_some_and(|n| matches!(text(n, src), "autouse" | "name"))
                    && known_calls(a, src, env)
            }
            "comment" => true,
            "list_splat" | "dictionary_splat" => false,
            _ => known_calls(a, src, env),
        })
    })
}

/// Whether `callee` names one of [`KNOWN_CALLS`] through every binding the
/// module has for its first name.
fn known_callee(callee: Node, src: &str, env: &Bindings) -> bool {
    env.qualified(callee, src).is_some_and(|names| {
        !names.is_empty() && names.iter().all(|q| KNOWN_CALLS.contains(&q.as_str()))
    })
}

/// The names a module binds in its top-level code and class bodies: each
/// to the qualified name it imports (`import typing as t` binds `t` to
/// `typing`, `from dataclasses import field` binds `field` to
/// `dataclasses.field`), or `None` for anything else (a `def`, a `class`,
/// an assignment, a relative import).
#[derive(Default)]
struct Bindings<'s> {
    names: HashMap<&'s str, Vec<Option<String>>>,
    /// A `from m import *`: an unbound name may come from it.
    star: bool,
}

impl<'s> Bindings<'s> {
    fn of(root: Node, src: &'s str) -> Self {
        let mut env = Bindings::default();
        env.block(root, src, 0);
        env
    }

    fn bind(&mut self, name: &'s str, to: Option<String>) {
        self.names.entry(name).or_default().push(to);
    }

    /// Binds every identifier in `node` to `None`.
    fn bind_all(&mut self, node: Node, src: &'s str) {
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            if n.kind() == "identifier" {
                self.bind(text(n, src), None);
            }
            stack.extend(named_children(n));
        }
    }

    fn block(&mut self, block: Node, src: &'s str, depth: usize) {
        // Deeper than this, `defs_only` says no without asking.
        if depth > MAX_NESTING {
            return;
        }
        for stmt in named_children(block) {
            match stmt.kind() {
                "import_statement" => self.import(stmt, src),
                "import_from_statement" => self.import_from(stmt, src),
                "function_definition" | "class_definition" => self.definition(stmt, src, depth),
                "decorated_definition" => {
                    if let Some(d) = stmt.child_by_field_name("definition") {
                        self.definition(d, src, depth);
                    }
                }
                "expression_statement" => {
                    for e in named_children(stmt) {
                        let mut next = Some(e);
                        while let Some(a) = next.filter(|a| a.kind() == "assignment") {
                            if let Some(left) = a.child_by_field_name("left") {
                                self.bind_all(left, src);
                            }
                            next = a.child_by_field_name("right");
                        }
                    }
                }
                "type_alias_statement" => {
                    if let Some(left) = stmt.child_by_field_name("left") {
                        self.bind_all(left, src);
                    }
                }
                "if_statement" | "try_statement" => self.clauses(stmt, src, depth),
                _ => {}
            }
        }
    }

    /// The blocks of an `if` or `try`; `except E as e` binds `e` (every
    /// name in the clause's head is bound, which only says no more often).
    fn clauses(&mut self, node: Node, src: &'s str, depth: usize) {
        for child in named_children(node) {
            match child.kind() {
                "block" => self.block(child, src, depth + 1),
                "elif_clause"
                | "else_clause"
                | "except_clause"
                | "except_group_clause"
                | "finally_clause" => self.clauses(child, src, depth),
                _ if matches!(node.kind(), "except_clause" | "except_group_clause") => {
                    self.bind_all(child, src);
                }
                _ => {}
            }
        }
    }

    fn definition(&mut self, def: Node, src: &'s str, depth: usize) {
        if let Some(name) = def.child_by_field_name("name") {
            self.bind(text(name, src), None);
        }
        if def.kind() == "class_definition" {
            if let Some(body) = def.child_by_field_name("body") {
                self.block(body, src, depth + 1);
            }
        }
    }

    /// `import a.b` binds `a` to `a`; `import a.b as m` binds `m` to `a.b`.
    fn import(&mut self, stmt: Node, src: &'s str) {
        for child in named_children(stmt) {
            match child.kind() {
                "dotted_name" => {
                    let spec = text(child, src);
                    let first = spec.split('.').next().unwrap_or(spec);
                    self.bind(first, Some(first.to_string()));
                }
                "aliased_import" => {
                    let name = child.child_by_field_name("name");
                    let alias = child.child_by_field_name("alias");
                    if let (Some(name), Some(alias)) = (name, alias) {
                        self.bind(text(alias, src), Some(text(name, src).to_string()));
                    }
                }
                _ => {}
            }
        }
    }

    /// `from m import a as b` binds `b` to `m.a`; a relative import binds
    /// to `None`.
    fn import_from(&mut self, stmt: Node, src: &'s str) {
        let module: Option<String> = stmt
            .child_by_field_name("module_name")
            .map(|m| text(m, src).split_whitespace().collect());
        let module = module.filter(|m| !m.is_empty() && !m.starts_with('.'));
        let mut cursor = stmt.walk();
        let names: Vec<Node> = stmt.children_by_field_name("name", &mut cursor).collect();
        if names.is_empty()
            && named_children(stmt)
                .into_iter()
                .any(|n| n.kind() == "wildcard_import")
        {
            self.star = true;
        }
        for name in names {
            let (name, local) = match name.kind() {
                "aliased_import" => {
                    match (
                        name.child_by_field_name("name"),
                        name.child_by_field_name("alias"),
                    ) {
                        (Some(n), Some(a)) => (text(n, src), text(a, src)),
                        _ => continue,
                    }
                }
                _ => (text(name, src), text(name, src)),
            };
            let to = module.as_ref().map(|m| format!("{m}.{name}"));
            self.bind(local, to);
        }
    }

    /// Every qualified name `expr` (a name or attribute chain) may stand
    /// for, one per binding of its first name; `None` if one of them is
    /// not an import, or `expr` is something else.
    fn qualified(&self, expr: Node, src: &str) -> Option<Vec<String>> {
        match expr.kind() {
            "identifier" => {
                let name = text(expr, src);
                match self.names.get(name) {
                    Some(bindings) => bindings.iter().cloned().collect(),
                    None if self.star => None,
                    None => Some(vec![format!("builtins.{name}")]),
                }
            }
            "attribute" => {
                let attr = text(expr.child_by_field_name("attribute")?, src);
                let object = self.qualified(expr.child_by_field_name("object")?, src)?;
                Some(object.into_iter().map(|q| format!("{q}.{attr}")).collect())
            }
            _ => None,
        }
    }
}

/// `X = ...`, `X: T = ...`, `a, b = ...`, `X = Y = ...`: every target is a
/// plain name, so nothing outside the module changes. Not `__getattr__ =
/// ...`, which serves the module's missing names from elsewhere.
fn assignment_binds_names(node: Node, src: &str) -> bool {
    let Some(left) = node.child_by_field_name("left") else {
        return false;
    };
    let plain = |n: Node| {
        let mut stack = vec![n];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "identifier" if text(n, src) != "__getattr__" => {}
                "pattern_list" | "tuple_pattern" | "list_pattern" => {
                    stack.extend(named_children(n));
                }
                _ => return false,
            }
        }
        true
    };
    plain(left)
        && match node.child_by_field_name("right") {
            Some(r) if r.kind() == "assignment" => assignment_binds_names(r, src),
            _ => true,
        }
}

/// Whether `node` contains a call (or anything else that runs user code
/// beyond reading names and comparing values: an `await`, a walrus).
fn has_call(node: Node) -> bool {
    has_kind(node, &["call", "await", "named_expression"])
}

/// Whether `node` or a descendant is of one of `kinds`.
fn has_kind(node: Node, kinds: &[&str]) -> bool {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if kinds.contains(&n.kind()) {
            return true;
        }
        stack.extend(named_children(n));
    }
    false
}

/// Whether `text`, the source of one top-level entity, is a plain `def`:
/// no decorator, and nothing in its parameters (default values) or return
/// annotation that calls code. Defining such a function runs no user code,
/// so deleting it changes nothing when its module loads.
pub(super) fn plain_def(text: &str) -> bool {
    let Ok(Parsed { tree, .. }) = parse_with_tree(Language::Python, text) else {
        return false;
    };
    let root = tree.root_node();
    if root.has_error() {
        return false;
    }
    let defs: Vec<Node> = named_children(root)
        .into_iter()
        .filter(|n| n.kind() != "comment")
        .collect();
    let [def] = defs.as_slice() else {
        return false;
    };
    def.kind() == "function_definition"
        && ["parameters", "return_type", "type_parameters"]
            .iter()
            .all(|field| {
                def.child_by_field_name(field)
                    .map_or(true, |n| !has_call(n))
            })
}

/// Whether `name` occurs in `src` as a whole word (not inside a longer
/// identifier).
pub(super) fn has_word(src: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = 0;
    while let Some(at) = src[from..].find(name) {
        let start = from + at;
        let end = start + name.len();
        let before = src[..start].chars().next_back().map_or(true, |c| !word(c));
        let after = src[end..].chars().next().map_or(true, |c| !word(c));
        if before && after {
            return true;
        }
        from = end;
    }
    false
}

/// The top-level symbols (`<module>` for top-level code) whose string
/// literals spell `name` as a whole word, as in
/// `monkeypatch.setattr("pkg.mod.name", ...)` or `getattr(mod, "name")`.
/// `None` if `src` doesn't parse cleanly.
pub(super) fn string_owners(src: &str, name: &str) -> Option<BTreeSet<String>> {
    let Parsed { entities, tree } = parse_with_tree(Language::Python, src).ok()?;
    if tree.root_node().has_error() {
        return None;
    }
    let owners: Vec<(usize, &str)> = entities
        .iter()
        .map(|e| (e.span.start, top_symbol(Some(e.kind), &e.name)))
        .collect();
    let mut out = BTreeSet::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "string" {
            if has_word(text(node, src), name) {
                let at = node.start_byte();
                let idx = owners.partition_point(|(start, _)| *start <= at);
                let owner = idx.checked_sub(1).map_or(MODULE, |i| owners[i].1);
                out.insert(owner.to_string());
            }
            continue;
        }
        stack.extend(named_children(node));
    }
    Some(out)
}

/// `import a.b.c`, `import a.b as m`.
fn import_statement(node: Node, src: &str, out: &mut ImportScan) {
    for child in named_children(node) {
        match child.kind() {
            "dotted_name" => {
                // `import a.b` binds `a`, through which both `a` and `a.b`
                // are reachable (`a.f()`, `a.b.g()`).
                let spec = text(child, src);
                let first = spec.split('.').next().unwrap_or(spec);
                for (i, _) in spec.match_indices('.').chain([(spec.len(), "")]) {
                    out.imports.push(Import::Namespace {
                        local: first.to_string(),
                        spec: spec[..i].to_string(),
                    });
                }
            }
            "aliased_import" => {
                let name = child.child_by_field_name("name");
                let alias = child.child_by_field_name("alias");
                if let (Some(name), Some(alias)) = (name, alias) {
                    let spec = text(name, src).to_string();
                    push_parents(&spec, out);
                    out.imports.push(Import::Namespace {
                        local: text(alias, src).to_string(),
                        spec,
                    });
                }
            }
            _ => {}
        }
    }
}

/// `from m import a, b as c`, `from . import x`, `from m import *`.
fn import_from(node: Node, src: &str, out: &mut ImportScan) {
    let Some(module) = node.child_by_field_name("module_name") else {
        return;
    };
    let spec: String = text(module, src).split_whitespace().collect();
    push_parents(&spec, out);
    let mut cursor = node.walk();
    let names: Vec<Node> = node.children_by_field_name("name", &mut cursor).collect();
    if names.is_empty() {
        let star = named_children(node)
            .into_iter()
            .any(|n| n.kind() == "wildcard_import");
        if star {
            out.imports.push(Import::Star { spec });
        }
        return;
    }
    for name in names {
        let (name, local) = match name.kind() {
            "aliased_import" => {
                let n = name.child_by_field_name("name");
                let a = name.child_by_field_name("alias");
                match (n, a) {
                    (Some(n), Some(a)) => (text(n, src), text(a, src)),
                    _ => continue,
                }
            }
            _ => (text(name, src), text(name, src)),
        };
        out.imports.push(Import::Named {
            local: local.to_string(),
            spec: spec.clone(),
            name: name.to_string(),
        });
    }
}

/// The modules a `pytest_plugins` variable of this file names, into
/// [`ImportScan::plugins`]: every dotted-name string literal on the right
/// of `pytest_plugins = ...` (a list, a tuple or one string; annotated
/// and `+=` too) or in the arguments of `pytest_plugins.append(...)` /
/// `.extend(...)`, in module code outside any `def`, `class` or `lambda`.
/// pytest imports each one, which runs its parent packages first. Strings
/// that aren't module names (an f-string, a computed name) are skipped:
/// such a plugin is a known blind spot (the word-level fallback in
/// `TestMap::seeds` still covers deleted plain defs).
fn pytest_plugins(root: Node, src: &str, out: &mut ImportScan) {
    const NAME: &str = "pytest_plugins";
    let is_name =
        |n: Option<Node>| n.is_some_and(|n| n.kind() == "identifier" && text(n, src) == NAME);
    let mut values: Vec<Node> = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "function_definition" | "class_definition" | "lambda" => continue,
            "assignment" | "augmented_assignment" if is_name(node.child_by_field_name("left")) => {
                values.extend(node.child_by_field_name("right"));
            }
            "call" => {
                let method = node
                    .child_by_field_name("function")
                    .filter(|f| f.kind() == "attribute");
                let on_plugins = method.is_some_and(|m| {
                    is_name(m.child_by_field_name("object"))
                        && m.child_by_field_name("attribute")
                            .is_some_and(|a| matches!(text(a, src), "append" | "extend" | "insert"))
                });
                if on_plugins {
                    values.extend(node.child_by_field_name("arguments"));
                }
            }
            _ => {}
        }
        stack.extend(named_children(node));
    }
    let mut found: BTreeSet<String> = BTreeSet::new();
    for value in values {
        let mut stack = vec![value];
        while let Some(n) = stack.pop() {
            if n.kind() != "string" {
                stack.extend(named_children(n));
                continue;
            }
            let parts: Vec<Node> = named_children(n)
                .into_iter()
                .filter(|p| !matches!(p.kind(), "string_start" | "string_end"))
                .collect();
            let spec = match parts.as_slice() {
                [p] if p.kind() == "string_content" && p.named_child_count() == 0 => text(*p, src),
                _ => continue,
            };
            if is_module_name(spec) {
                found.insert(spec.to_string());
            }
        }
    }
    for spec in &found {
        push_parents(spec, out);
    }
    out.plugins = found.into_iter().collect();
}

/// Whether `s` is an absolute dotted Python module name (`pkg.plugin`).
fn is_module_name(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|part| {
            let mut chars = part.chars();
            chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
                && chars.all(|c| c.is_alphanumeric() || c == '_')
        })
}

/// Importing `a.b.c` runs `a/__init__.py` and `a/b/__init__.py` first.
fn push_parents(spec: &str, out: &mut ImportScan) {
    let dots = spec.len() - spec.trim_start_matches('.').len();
    let rest = &spec[dots..];
    let mut end = 0;
    while let Some(i) = rest[end..].find('.') {
        end += i;
        out.imports.push(Import::SideEffect {
            spec: spec[..dots + end].to_string(),
        });
        end += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ChangedEntity, TestMap};

    /// The tests selected in fixture `name` for each change: `(path, entity
    /// or None for the whole file, expected tests)`.
    fn check(name: &str, cases: &[(&str, Option<&str>, &[&str])]) {
        let root = crate::test_support::manifest_dir()
            .join("src/verify/fixtures")
            .join(name);
        let map = TestMap::build(&root, None).expect("fixture builds");
        for (path, entity, want) in cases {
            let change = match entity {
                Some(e) => ChangedEntity::entity(*path, *e),
                None => ChangedEntity::file(*path),
            };
            let sel = map.affected(&[change]);
            assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
            let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
            assert_eq!(got, want.to_vec(), "{name}: change {path} {entity:?}");
        }
    }

    /// A scratch repo under the system temp dir, removed on drop.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(files: &[(&str, &str)]) -> Scratch {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "yonk-python-{}-{nanos}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            for (path, text) in files {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The tests each change selects in a repo of `files`.
    fn check_files(name: &str, files: &[(&str, &str)], cases: &[(&str, Option<&str>, &[&str])]) {
        let repo = Scratch::new(files);
        let map = TestMap::build(&repo.0, None).expect("scratch repo builds");
        for (path, entity, want) in cases {
            let change = match entity {
                Some(e) => ChangedEntity::entity(*path, *e),
                None => ChangedEntity::file(*path),
            };
            let sel = map.affected(&[change]);
            assert!(sel.unmapped.is_empty(), "{name}: {:?}", sel.unmapped);
            let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
            assert_eq!(got, want.to_vec(), "{name}: change {path} {entity:?}");
        }
    }

    const ADD: &str = "def add(a, b):\n    return a + b\n";
    const USE_ADD: &str =
        "from shared.calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n";
    const UNRELATED: &str = "def test_ok():\n    assert True\n";

    #[test]
    fn absolute_imports_reach_the_packages_of_a_workspace() {
        // Bead yonk-z9wn5.8.
        const APP: &str = "app/tests/test_app.py";
        const OWN: &str = "packages/shared/src/shared/tests/test_calc.py";
        const CALC: &str = "packages/shared/src/shared/calc.py";
        let workspace = [
            (
                "pyproject.toml",
                "[tool.uv.workspace]\nmembers = ['app', 'packages/*']\n",
            ),
            ("app/pyproject.toml", "[project]\nname = 'app'\n"),
            (
                "packages/shared/pyproject.toml",
                "[project]\nname = 'shared'\n",
            ),
            ("packages/shared/src/shared/__init__.py", ""),
            (CALC, ADD),
            (
                "packages/other/pyproject.toml",
                "[project]\nname = 'other'\n",
            ),
            (
                "packages/other/src/other/__init__.py",
                "def other():\n    return 1\n",
            ),
            (APP, USE_ADD),
            (
                "app/tests/test_other.py",
                "from other import other\n\ndef test_o():\n    assert other() == 1\n",
            ),
            ("app/tests/test_plain.py", UNRELATED),
            ("packages/other/tests/test_a.py", UNRELATED),
            ("packages/shared/tests/test_b.py", UNRELATED),
        ];
        check_files(
            "no in-package test",
            &workspace,
            &[
                (CALC, Some("add"), &[APP]),
                (CALC, None, &[APP]),
                (
                    "packages/other/src/other/__init__.py",
                    Some("other"),
                    &["app/tests/test_other.py"],
                ),
            ],
        );
        let mut with_own = workspace.to_vec();
        with_own.push(("packages/shared/src/shared/tests/__init__.py", ""));
        with_own.push((
            OWN,
            "from ..calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n",
        ));
        check_files(
            "in-package test",
            &with_own,
            &[(CALC, Some("add"), &[APP, OWN])],
        );
    }

    #[test]
    fn import_roots_come_from_config_files() {
        const T: &str = "tests/test_t.py";
        const PLAIN: (&str, &str) = ("tests/test_plain.py", UNRELATED);
        const A: &str = "libs/a/shared/calc.py";
        const B: &str = "libs/b/shared/calc.py";
        check_files(
            "no config",
            &[(A, ADD), (T, USE_ADD), PLAIN],
            &[(A, Some("add"), &[])],
        );
        // Also namespace packages: no `__init__.py`.
        for (config, text) in [
            ("pytest.ini", "[pytest]\npythonpath = libs/a\n"),
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\npythonpath = ['libs/a']\n",
            ),
            ("tests/pytest.ini", "[pytest]\npythonpath = ../libs/a\n"),
            ("libs/a/pyproject.toml", ""),
            ("libs/a/setup.py", "from setuptools import setup\nsetup()\n"),
            ("setup.cfg", "[options]\npackage_dir =\n    = libs/a\n"),
            (
                "pyproject.toml",
                "[tool.hatch.build.targets.wheel]\npackages = ['libs/a/shared']\n",
            ),
        ] {
            check_files(
                config,
                &[(config, text), (A, ADD), (T, USE_ADD), PLAIN],
                &[(A, Some("add"), &[T])],
            );
        }
        let two = [
            ("libs/a/pyproject.toml", ""),
            ("libs/b/pyproject.toml", ""),
            (A, ADD),
            (B, ADD),
            PLAIN,
        ];
        for import in [
            USE_ADD,
            "from shared import calc\n\ndef test_add():\n    assert calc.add(1, 2) == 3\n",
            "import shared.calc\n\ndef test_add():\n    assert shared.calc.add(1, 2) == 3\n",
        ] {
            let mut files = two.to_vec();
            files.push((T, import));
            check_files(
                "the same module in two packages",
                &files,
                &[(A, Some("add"), &[T]), (B, Some("add"), &[T])],
            );
        }
        check_files(
            "a function in one package, a submodule in the other",
            &[
                ("libs/a/pyproject.toml", ""),
                ("libs/b/pyproject.toml", ""),
                (
                    "libs/a/shared/__init__.py",
                    "def calc():\n    return 1\n\ndef other():\n    return 2\n",
                ),
                (B, ADD),
                (
                    T,
                    "from shared import calc\n\ndef test_calc():\n    assert calc() == 1\n",
                ),
                PLAIN,
            ],
            &[
                ("libs/a/shared/__init__.py", Some("calc"), &[T]),
                (B, Some("add"), &[T]),
            ],
        );
        check_files(
            "an outside package",
            &[
                ("libs/a/pyproject.toml", ""),
                (A, ADD),
                ("libs/a/shared/requests.py", ADD),
                (T, "import requests\nfrom requests import add\n\ndef test_r():\n    assert add and requests.get\n"),
                PLAIN,
            ],
            &[(A, None, &[]), ("libs/a/shared/requests.py", None, &[])],
        );
    }

    #[test]
    fn a_setup_file_inside_a_package_does_not_expose_its_siblings() {
        const CORE: &str = "tests/test_core.py";
        let files = [
            ("pkg/setup.py", ""),
            ("pkg/__init__.py", ""),
            (
                "pkg/core.py",
                "from types import X\n\ndef f():\n    return X\n",
            ),
            ("pkg/types.py", "X = 1\n"),
            (
                CORE,
                "from pkg.core import f\n\ndef test_f():\n    assert f()\n",
            ),
        ];
        check_files(
            "setup.py",
            &files,
            &[("pkg/types.py", None, &[]), ("pkg/core.py", None, &[CORE])],
        );
        let mut explicit = files.to_vec();
        explicit.push(("pytest.ini", "[pytest]\npythonpath = pkg\n"));
        check_files("pythonpath", &explicit, &[("pkg/types.py", None, &[CORE])]);
    }

    #[test]
    fn holds_only_files_of_the_package() {
        for (module, hit, want) in [
            ("a/pkg/__init__.py", "a/pkg/m.py", true),
            ("a/pkg.py", "a/pkg/m.pyi", true),
            ("__init__.py", "m.py", true),
            ("a/pkg/__init__.pyi", "b/pkg/m.py", false),
            ("pkg.py", "src/pkg/m.py", false),
            ("a/pkg/__init__.py", "a/pkg2/m.py", false),
        ] {
            assert_eq!(super::holds(module, hit), want, "{module} {hit}");
        }
    }

    const OPAQUE: &str = "tests/test_opaque.py";
    const SUB: &str = "tests/test_submodule.py";
    const CORE: &str = "tests/test_core.py";
    const TYPES: &str = "tests/test_types.py";

    #[test]
    fn names_reexported_by_init_map_to_their_defining_module() {
        check(
            "py-reexport",
            &[
                // `pkg.Kind` (via `from pkg.types import Kind as Kind`);
                // `pkg.types.helper` reaches `types.py` as an attribute;
                // `getattr(pkg, ...)` can't be resolved and keeps the
                // whole package closure.
                ("pkg/types.py", None, &[OPAQUE, SUB, TYPES]),
                ("pkg/types.py", Some("Kind"), &[OPAQUE, SUB, TYPES]),
                ("pkg/types.py", Some("helper"), &[OPAQUE, SUB]),
                // `from pkg import Core` (via `from .core import Core`).
                ("pkg/core.py", None, &[CORE, OPAQUE]),
                ("pkg/core.py", Some("Core.run"), &[CORE, OPAQUE]),
                // A change to `__init__.py` itself reaches every importer.
                ("pkg/__init__.py", None, &[CORE, OPAQUE, SUB, TYPES]),
                // Not imported by `__init__.py`: no test loads it.
                ("pkg/extra.py", None, &[]),
            ],
        );
    }

    #[test]
    fn absolute_imports_skip_the_own_directory_of_a_package_module() {
        // Bead yonk-cjxq: `from types import TracebackType` in
        // `src/pkg/core.py` is the standard library, not the sibling
        // `src/pkg/types.py` (click's `core.py` and `types.py`).
        const CORE: &str = "tests/test_core.py";
        const TYPES: &str = "tests/test_types.py";
        const TOOL: &str = "tests/test_tool.py";
        const LIB: &str = "lib/mylib/tests/test_a.py";
        check(
            "py-own-dir",
            &[
                ("src/pkg/types.py", None, &[TYPES]),
                ("src/pkg/types.py", Some("kind"), &[TYPES]),
                ("src/pkg/core.py", None, &[CORE]),
                // Outside a package (a scripts dir, a namespace package)
                // the own directory stays a base: `import helper`.
                ("scripts/helper.py", None, &[TOOL]),
                // A package module resolves against its basedir (`lib/`,
                // the first non-package directory up): `from mylib.b`.
                ("lib/mylib/b.py", None, &[LIB]),
                ("lib/mylib/a.py", Some("g"), &[LIB]),
                // A test keeps its own directory even inside a package.
                ("lib/mylib/tests/helpers.py", None, &[LIB]),
            ],
        );
    }

    #[test]
    fn non_attribute_uses_of_a_namespace_keep_the_whole_closure() {
        // Bead yonk-o6ut: `getattr(pkg, ...)`, `f(pkg)` and `vars(pkg)`
        // may reach any name of the package, even when the same code
        // mentions a name the package binds (a local `core`, `pkg.Core`).
        // Bead yonk-6niz: a literal name (`getattr(pkg, "Kind")`,
        // `hasattr(pkg, 'Kind')`) is `pkg.Kind` and narrows; a computed
        // one (`"Ki" + "nd"`, an f-string with a field) or a literal the
        // package doesn't bind keeps the whole closure.
        const ATTR: &str = "tests/test_attribute.py";
        const FSTRING: &str = "tests/test_fstring.py";
        const LITERAL: &str = "tests/test_literal.py";
        const UNKNOWN: &str = "tests/test_literal_unknown.py";
        const MODULE_LEVEL: &str = "tests/test_module_level.py";
        const PASSED: &str = "tests/test_passed.py";
        const SHADOW: &str = "tests/test_shadow.py";
        const ALL: &[&str] = &[
            ATTR,
            FSTRING,
            LITERAL,
            UNKNOWN,
            MODULE_LEVEL,
            PASSED,
            SHADOW,
        ];
        // The tests that reach the whole package closure.
        const WHOLE: &[&str] = &[FSTRING, UNKNOWN, MODULE_LEVEL, PASSED, SHADOW];
        check(
            "py-reexport-bare",
            &[
                ("pkg/types.py", Some("Kind"), ALL),
                // Only `pkg.Kind`, as an attribute or a literal name:
                // still narrowed.
                ("pkg/types.py", Some("helper"), WHOLE),
                ("pkg/core.py", None, WHOLE),
                ("pkg/__init__.py", None, ALL),
            ],
        );
    }

    #[test]
    fn literal_getattr_names_the_member_instead_of_a_bare_use() {
        // Bead yonk-6niz, table-driven: (body of `f`, whether `pkg` is
        // still a bare use, the member named through a string, if any).
        let cases: &[(&str, bool, Option<&str>)] = &[
            ("getattr(pkg, \"Kind\")", false, Some("Kind")),
            ("getattr(pkg, 'Kind', None)", false, Some("Kind")),
            ("hasattr(pkg, \"Kind\")", false, Some("Kind")),
            ("setattr(pkg, \"Kind\", 1)", false, Some("Kind")),
            ("delattr(pkg, \"Kind\")", false, Some("Kind")),
            ("getattr(pkg, f\"Kind\")", false, Some("Kind")),
            // Computed, or not a lookup on `pkg`: bare.
            ("getattr(pkg, name)", true, None),
            ("getattr(pkg, \"Ki\" + \"nd\")", true, None),
            ("getattr(pkg, \"Ki\" \"nd\")", true, None),
            ("getattr(pkg, f\"K{name}\")", true, None),
            ("getattr(pkg, \"K\\x69nd\")", true, None),
            ("getattr(pkg, \"not a name\")", true, None),
            ("getattr(pkg, \"\")", true, None),
            ("getattr(pkg)", true, None),
            ("getattr(other, pkg, \"Kind\")", true, None),
            ("lookup(pkg, \"Kind\")", true, None),
            ("obj.getattr(pkg, \"Kind\")", true, None),
            ("getattr(*pkg, \"Kind\")", true, None),
        ];
        for (body, want_bare, member) in cases {
            let src = format!("import pkg\n\n\ndef f(name, other):\n    return {body}\n");
            let scan =
                super::super::scan::scan_file(crate::Language::Python, &src).expect("parses");
            let f = scan.symbols.iter().find(|s| s.name == "f").expect("symbol");
            assert_eq!(
                f.bare.iter().any(|b| b == "pkg"),
                *want_bare,
                "{body}: bare"
            );
            if let Some(m) = member {
                assert!(f.refs.iter().any(|r| r == m), "{body}: refs {:?}", f.refs);
            } else {
                assert!(
                    !f.refs.iter().any(|r| r == "Kind"),
                    "{body}: refs {:?}",
                    f.refs
                );
            }
        }
        // Top-level code (here the `if` symbol, and the module's own
        // references) names the member too.
        let scan = super::super::scan::scan_file(
            crate::Language::Python,
            "import pkg\n\nif getattr(pkg, \"Kind\"):\n    pass\n",
        )
        .expect("parses");
        let refs: Vec<&str> = scan
            .symbols
            .iter()
            .flat_map(|s| &s.refs)
            .chain(&scan.module_refs)
            .map(String::as_str)
            .collect();
        assert!(refs.contains(&"Kind"), "{refs:?}");
        assert!(scan.module_bare.is_empty() && scan.symbols.iter().all(|s| s.bare.is_empty()));
    }

    #[test]
    fn bare_uses_are_only_non_attribute_uses_of_imported_names() {
        let src = "import pkg\nimport os.path\nfrom pkg import core as c\n\n\
                   X = vars(pkg)\n\n\
                   def f(name):\n    core = getattr(pkg, name)\n    return os.path.join(c.x, core)\n\n\
                   def g():\n    return pkg.Kind, c, other.pkg\n";
        let scan = super::super::scan::scan_file(crate::Language::Python, src).expect("parses");
        let bare = |name: &str| -> Vec<&str> {
            let s = scan
                .symbols
                .iter()
                .find(|s| s.name == name)
                .expect("symbol");
            s.bare.iter().map(String::as_str).collect()
        };
        // `core` is a local, not an imported name; `os.path`, `c.x` are
        // attribute uses.
        assert_eq!(bare("f"), ["pkg"]);
        // `pkg.Kind` is an attribute use and `other.pkg` names no local.
        assert_eq!(bare("g"), ["c"]);
        let module: Vec<&str> = scan
            .symbols
            .iter()
            .filter(|s| s.name == "X")
            .flat_map(|s| &s.bare)
            .chain(&scan.module_bare)
            .map(String::as_str)
            .collect();
        assert_eq!(module, ["pkg"]);
    }

    #[test]
    fn typing_preambles_and_a_defined_getattr_keep_narrowing() {
        // click's shape: `__init__.py` defines `__getattr__` for deprecated
        // names, and its modules have `if TYPE_CHECKING:` blocks, TypeVars,
        // version checks and local imports named like their own symbols.
        const OLD: &str = "tests/test_old.py";
        const MIXED: &str = "tests/test_mixed.py";
        check(
            "py-reexport-typing",
            &[
                // `pkg.Kind`; `pkg.OldKind` goes through `__getattr__`, can't
                // be resolved and keeps the whole package closure.
                // A test using both depends on `__getattr__`, which returns
                // `Kind`.
                ("pkg/types.py", Some("Kind"), &[MIXED, OLD, TYPES]),
                // `Core.kind` calls `core.helper`, which calls this one, but
                // the tests through `Core` only call `Core.run` (methods are
                // symbols of their own, see `python_classes.rs`). `pkg.OldKind`
                // can't be resolved and keeps the whole package closure.
                ("pkg/types.py", Some("helper"), &[OLD]),
                ("pkg/core.py", Some("Core"), &[CORE, MIXED, OLD]),
                // The module's own code is loaded by `core.py` too.
                ("pkg/types.py", None, &[CORE, MIXED, OLD, TYPES]),
                // `__getattr__` lives here: every importer.
                ("pkg/__init__.py", None, &[CORE, MIXED, OLD, TYPES]),
                ("pkg/__init__.py", Some("__getattr__"), &[MIXED, OLD, TYPES]),
            ],
        );
        // A `__getattr__` that imports dynamically: only users of names it
        // serves would reach those, and none of these tests use one.
        check(
            "py-reexport-getattr",
            &[
                ("pkg/types.py", None, &[TYPES]),
                ("pkg/core.py", None, &[CORE]),
                ("pkg/__init__.py", None, &[CORE, TYPES]),
            ],
        );
    }

    #[test]
    fn defs_only_allows_imports_definitions_and_call_free_guards() {
        let cases: &[(&str, bool)] = &[
            ("\"\"\"Doc.\"\"\"\nimport os\nfrom . import a\n\ndef f():\n    g()\n", true),
            (
                "from dataclasses import dataclass\n\n@dataclass\nclass A:\n    x: int = 1\n",
                true,
            ),
            ("Y: int = 1\na, (b, c) = 1, (2, 3)\nd = e = 2\n", true),
            ("import typing as t\nT = t.TypeVar(\"T\")\n", true),
            // Known value-building calls of the standard library, resolved
            // through the module's own imports.
            ("import logging\nlog = logging.getLogger(__name__)\n", true),
            ("import re as _re\nWORD = _re.compile(r\"\\w+\")\n", true),
            (
                "import os.path\nfrom typing import NamedTuple\nP = NamedTuple(\"P\", [(\"x\", int)])\n",
                true,
            ),
            (
                "try:\n    from typing import TypeVar\nexcept ImportError:\n    from typing_extensions import TypeVar\nT = TypeVar(\"T\")\n",
                true,
            ),
            (
                "from dataclasses import dataclass, field\n\n@dataclass(frozen=True)\nclass P:\n    xs: list = field(default_factory=lambda: make())\n",
                true,
            ),
            (
                "from collections import namedtuple\nclass P(namedtuple(\"P\", \"x y\")):\n    \"\"\"Doc.\"\"\"\n    ...\n",
                true,
            ),
            // Method and function bodies don't run on import; a property's
            // accessors only build the property.
            (
                "class A:\n    @property\n    def v(self):\n        return 1\n\n    @v.setter\n    def v(self, x):\n        register(x)\n",
                true,
            ),
            (
                "def f(x=frozenset({1}), *, y: int = len(\"ab\")) -> int:\n    return register(x)\n",
                true,
            ),
            // Calls in constants, decorators, bases, defaults and class
            // bodies that may register or patch something.
            ("X = make()\n", false),
            ("d = e = f()\n", false),
            ("T = t.TypeVar(\"T\")\n", false),
            ("from .registry import register\nJSON = register(\"json\", f)\n", false),
            ("JSON: Plugin = Plugin(\"json\")\n", false),
            ("X = [register(n) for n in NAMES]\n", false),
            ("X = lambda y=make(): y\n", false),
            ("@app.route(\"/\")\ndef index():\n    pass\n", false),
            ("@register\ndef f():\n    pass\n", false),
            ("import abc\n\n@abc.Mapping.register\nclass C:\n    pass\n", false),
            ("@dataclass\nclass A:\n    pass\n", false),
            ("from .compat import dataclass\n\n@dataclass\nclass A:\n    pass\n", false),
            (
                "from dataclasses import dataclass\n\ndef dataclass(c):\n    return c\n\n@dataclass\nclass A:\n    pass\n",
                false,
            ),
            (
                "try:\n    from typing import TypeVar\nexcept ImportError:\n    from .compat import TypeVar\nT = TypeVar(\"T\")\n",
                false,
            ),
            ("from typing import *\nX = frozenset()\n", false),
            (
                "from functools import singledispatch\n\n@singledispatch\ndef f(x):\n    pass\n\n@f.register\ndef _(x: int):\n    pass\n",
                false,
            ),
            ("def f(x=make()):\n    pass\n", false),
            // A pytest fixture only reaches the tests that request it by
            // name, unless it is autouse or renamed.
            ("import pytest\n\n@pytest.fixture\ndef db():\n    return connect()\n", true),
            (
                "from pytest import fixture\n\n@fixture(scope=\"session\", params=[1, 2])\ndef db():\n    pass\n",
                true,
            ),
            ("import pytest\n\n@pytest.fixture(autouse=True)\ndef db():\n    pass\n", false),
            ("import pytest\n\n@pytest.fixture(name=\"conn\")\ndef db():\n    pass\n", false),
            ("import pytest\n\n@pytest.fixture(**opts)\ndef db():\n    pass\n", false),
            ("import pytest\n\n@pytest.fixture(params=load())\ndef db():\n    pass\n", false),
            ("@fixture\ndef db():\n    pass\n", false),
            ("def f() -> make():\n    pass\n", false),
            ("class A(make_base()):\n    pass\n", false),
            ("class A(Base, metaclass=make_meta()):\n    pass\n", false),
            ("class A:\n    X = register(\"a\")\n", false),
            ("class A:\n    register(\"a\")\n", false),
            ("class A:\n    @app.route(\"/\")\n    def f(self):\n        pass\n", false),
            ("class A:\n    @x.setter\n    def f(self):\n        pass\n", false),
            ("if t.TYPE_CHECKING:\n    from .core import C\n", true),
            (
                "if TYPE_CHECKING:\n    import te\nelif sys.version_info >= (3, 13):\n    X = 1\nelse:\n    X = 2\n",
                true,
            ),
            ("try:\n    import ujson as json\nexcept ImportError:\n    json = None\n", true),
            ("if X:\n    pass\n", true),
            ("register(\"json\", f)\n", false),
            ("core.Core.run = patched\n", false),
            ("REGISTRY[\"x\"] = 1\n", false),
            ("X += [1]\n", false),
            ("if sys.platform.startswith(\"win\"):\n    X = 1\n", false),
            ("if X:\n    setup()\n", false),
            ("if X:\n    pass\nelse:\n    setup()\n", false),
            ("if X:\n    pass\nelif load():\n    pass\n", false),
            ("try:\n    import a\nexcept ImportError:\n    warn()\n", false),
            ("try:\n    import a\nfinally:\n    cleanup()\n", false),
            ("for i in range(3):\n    pass\n", false),
            ("with lock:\n    X = 1\n", false),
            ("assert X\n", false),
            ("del X\n", false),
            ("print(1)\n", false),
            ("f\"{register('json')}\"\n", false),
            ("__getattr__ = _lazy.getattr\n", false),
            ("__getattr__, __dir__, __all__ = attach(__name__)\n", false),
            ("sys.modules[__name__].__class__ = Lazy\n", false),
            ("__all__ += [\"x\"]\n", false),
            ("if (x := load()):\n    pass\n", false),
            ("if __name__ == \"__main__\":\n    main()\n", false),
            ("try:\n    import a\n# no a\nexcept ImportError:\n    a = None\n", true),
        ];
        let scan = |src: &str| {
            super::super::scan::scan_file(crate::Language::Python, src).expect("parses")
        };
        for (src, want) in cases {
            assert_eq!(scan(src).defs_only, *want, "{src}");
        }
        // Too deeply nested to look at: not defs-only, and no overflow.
        let mut deep = String::new();
        for i in 0..40 {
            deep.push_str(&" ".repeat(i * 4));
            deep.push_str("if X:\n");
        }
        deep.push_str(&" ".repeat(160));
        deep.push_str("pass\n");
        assert!(!scan(&deep).defs_only);
        assert!(scan("if X:\n    if Y:\n        pass\n").defs_only);
        // The symbols whose own definition runs code: loading the module
        // depends on them.
        let src = "from dataclasses import dataclass\nfrom .r import register, route\n\n\n@dataclass\nclass A:\n    pass\n\n\n@route(\"/\")\ndef index():\n    pass\n\n\nJSON = register(\"json\")\nT = 1\n\n\ndef plain():\n    register(\"x\")\n";
        assert_eq!(scan(src).load_symbols, ["JSON", "index"]);
    }

    #[test]
    fn star_imports_keep_the_whole_package_closure() {
        check(
            "py-reexport-star",
            &[
                ("pkg/types.py", None, &[CORE, TYPES]),
                ("pkg/core.py", None, &[CORE, TYPES]),
                ("pkg/__init__.py", None, &[CORE, TYPES]),
            ],
        );
        // `__getattr__` imported into `__init__.py` rather than defined.
        check(
            "py-reexport-getattr-import",
            &[("pkg/types.py", None, &[CORE, TYPES])],
        );
        // `plugins.py` registers a plugin when `pkg` is imported: every
        // importer depends on its top-level code.
        check(
            "py-reexport-side-effect",
            &[("pkg/plugins.py", None, &["tests/test_lookup.py"])],
        );
        // `from pkg import *` in a test of a re-exporting package.
        check(
            "py-reexport-star-user",
            &[
                ("pkg/types.py", None, &["tests/test_star.py"]),
                ("pkg/core.py", None, &[CORE, "tests/test_star.py"]),
            ],
        );
    }

    #[test]
    fn registering_constants_and_decorators_keep_the_package_wide_load() {
        // `test_lookup` only names `lookup`, but its registry entries come
        // from `views.py` (`@route("/hello")`) and `plugins.py`
        // (`JSON = register(...)`), which run whenever `pkg` is imported.
        // `types.py` only runs standard-library value builders (`TypeVar`,
        // `getLogger`, `re.compile`, `@dataclass(frozen=True)`, `field`,
        // `@property` and its setter, `@lru_cache(...)`): it stays narrowed.
        const LOOKUP: &str = "tests/test_lookup.py";
        check(
            "py-reexport-registry",
            &[
                ("pkg/views.py", None, &[LOOKUP, TYPES]),
                ("pkg/views.py", Some("hello"), &[LOOKUP, TYPES]),
                ("pkg/plugins.py", None, &[LOOKUP, TYPES]),
                ("pkg/plugins.py", Some("JSON"), &[LOOKUP, TYPES]),
                // `JSON = register("json", _json)` runs on import and
                // names `_json`.
                ("pkg/plugins.py", Some("_json"), &[LOOKUP, TYPES]),
                ("pkg/registry.py", Some("register"), &[LOOKUP, TYPES]),
                ("pkg/types.py", None, &[TYPES]),
                ("pkg/types.py", Some("Point"), &[TYPES]),
                ("pkg/types.py", Some("words"), &[]),
            ],
        );
    }

    #[test]
    fn reexport_attr_only_for_package_init_files() {
        use super::super::scan::{FileScan, Import, Symbol};
        use super::super::LangSupport;
        let plain = FileScan {
            defs_only: true,
            ..FileScan::default()
        };
        let defs_only = FileScan {
            defs_only: true,
            ..FileScan::default()
        };
        let attr = |file: &str, scan: &FileScan, target: &str| {
            super::Python.reexport_attr(file, scan, target, Some(&defs_only))
        };
        assert_eq!(
            attr("src/pkg/__init__.py", &plain, "src/pkg/types.py").as_deref(),
            Some("types")
        );
        assert_eq!(
            attr("pkg/__init__.pyi", &plain, "pkg/sub/__init__.py").as_deref(),
            Some("sub")
        );
        assert_eq!(attr("pkg/mod.py", &plain, "pkg/types.py"), None);
        assert_eq!(attr("pkg/__init__.py", &plain, "other/types.py"), None);
        assert_eq!(attr("pkg/__init__.py", &plain, "pkg/__init__.py"), None);
        assert_eq!(attr("pkgx/__init__.py", &plain, "pkg/types.py"), None);
        let star = FileScan {
            imports: vec![Import::Star {
                spec: ".core".into(),
            }],
            ..plain.clone()
        };
        assert_eq!(attr("pkg/__init__.py", &star, "pkg/types.py"), None);
        let getattr = FileScan {
            symbols: vec![Symbol {
                name: "__getattr__".into(),
                ..Symbol::default()
            }],
            ..plain.clone()
        };
        // Defined here, it only serves names the module doesn't bind.
        assert_eq!(
            attr("pkg/__init__.py", &getattr, "pkg/types.py").as_deref(),
            Some("types")
        );
        let imported = FileScan {
            imports: vec![Import::Named {
                local: "__getattr__".into(),
                spec: "._lazy".into(),
                name: "__getattr__".into(),
            }],
            ..plain.clone()
        };
        assert_eq!(attr("pkg/__init__.py", &imported, "pkg/types.py"), None);
        // An `__init__` whose own top-level code runs something.
        let init_runs = FileScan::default();
        assert_eq!(attr("pkg/__init__.py", &init_runs, "pkg/types.py"), None);
        // A target with top-level code (see `defs_only` and its test), or
        // one that could not be scanned.
        let call = |t: Option<&FileScan>| {
            super::Python.reexport_attr("pkg/__init__.py", &plain, "pkg/types.py", t)
        };
        let runs_code = FileScan {
            symbols: vec![Symbol {
                name: "Kind".into(),
                ..Symbol::default()
            }],
            ..FileScan::default()
        };
        assert_eq!(call(Some(&runs_code)), None);
        let defs = FileScan {
            defs_only: true,
            ..runs_code.clone()
        };
        assert_eq!(call(Some(&defs)).as_deref(), Some("types"));
        assert_eq!(call(None), None);
    }
}
