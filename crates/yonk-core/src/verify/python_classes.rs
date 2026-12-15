//! Python classes whose methods are dependency-graph symbols of their own
//! (bead yonk-8kfb).
//!
//! Without this, a class is one symbol: a file using `Context` depends on
//! everything any method of `Context` mentions, so a change to one helper
//! that one method calls reaches every test through the class. Here a
//! method `m` of a class `C` becomes the symbol `C.m`, and the graph makes
//! a symbol depend on `C.m` when its source mentions `m` (as `obj.m`, a bare
//! `m`, or a string `"m"`): Python finds methods by name, so code that runs
//! `C.m` has `m` written somewhere in what it runs. `C.m` itself depends on
//! `C` (its body, bases, class attributes and dunder methods), so running a
//! method still reaches all of those.
//!
//! A mention counts only for a test that also reaches `C` itself (the
//! graph checks each such test's own closure): code holding a `C` was
//! given one by something it runs, which names `C` or a subclass. Names
//! are matched in identifiers, in strings (`getattr(o, "run")`,
//! `attrgetter("item.label")`, `"{0.label}".format(o)`), and code that
//! looks a member up by a computed name (`getattr(o, "do_" + name)`, in any
//! file) mentions every member, as does a Python file that doesn't parse.
//!
//! That holds only when nothing but code naming a method can call it, so a
//! class is split only when, as far as this scanner can see:
//!
//! - it is a top-level, undecorated class with no metaclass or other
//!   keyword in its bases, that no top-level statement passes to a call
//!   (`A = total_ordering(A)`);
//! - it does no dynamic member lookup (`getattr` with a computed name,
//!   `methodcaller`, `attrgetter` with any computed name among its
//!   arguments, a splat into any of these, `vars`, `dir`, `getmembers`,
//!   `eval`, `exec`, `__dict__`, `__getattribute__`; a `__getattr__`
//!   forwarding the name it was asked for, typed or not, is fine, and so is
//!   `__dict__` read or written at one plain string key, `o.__dict__["k"]`
//!   or `o.__dict__.setdefault("k", v)`, whose string is a mention), and
//!   neither does top-level code of its file;
//! - its bases are `object`, `ABC`, `Generic`, `Protocol`, or classes the
//!   graph resolves to split classes in the repo ([`ClassInfo::bases`]): a
//!   base from outside the repo (`json.JSONEncoder`) calls overrides like
//!   `default` by name from code the map doesn't see;
//! - no class in its family (the in-repo classes it inherits from or that
//!   inherit from it, at any distance) keeps its methods: a mixin's
//!   `default` is called by `json` through `class Enc(Mixin, JSONEncoder)`.
//!   A class defined in a function (`class CustomContext(click.Context)`
//!   in a test) keeps its own methods in the function but doesn't count
//!   here when it adds no caller of its own and all its bases resolve to
//!   classes that may split (bead yonk-999a; see [`local`]).
//!
//! And only methods are split whose callers are all in the repo: no
//! decorators other than `property` / `staticmethod` / `classmethod` and
//! the like, not a dunder or sunder (`__eq__`, `_missing_`), not a name test
//! runners or plugin managers call (`test_*`, `setUp`, `setup_method`,
//! `pytest_*`), not a name the standard library calls on duck-typed objects
//! (`write`, `flush`, `close`, `keys`, `step`, `data_received`, ...), and not
//! a name the class body binds any other way (`alias = method`).
//!
//! A lookup by a parameter of a plain function (`def f(o, attr):
//! getattr(o, attr)`, click's `_is_compat_stream_attr`) mentions only the
//! literals its callers pass, which they mention themselves, when every
//! call in its file passes a literal, or a parameter of a plain function
//! whose own calls do (`def g(o, a): return f(o, a)`), and every other
//! Python file naming `f` or `g` only imports it by name and calls it with
//! a literal for that parameter (beads yonk-0l74, yonk-8u2q; see
//! [`forwarder`] and [`imported_calls`]). Another file may also call it as
//! an attribute of an import (`compat.f(o, "x")`), or pass on a parameter
//! of a plain function of its own (`def h(o, a): return g(o, a)`) whose
//! callers, in any file, do the same (bead yonk-awdz).
//!
//! Residual risk, accepted: a third-party library calling a method of a
//! base-less in-repo class by a name outside the list above (a duck-typed
//! plugin hook), and non-Python callers (a Jinja or Django template's
//! `{{ obj.method() }}`, an entry point in `pyproject.toml`, a doctest),
//! which the map doesn't scan.

use super::scan::{ClassInfo, ForwardEntry, Import, ImportScan, ImportedCalls, ImportedVia};
use crate::parse::{named_children, text};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::Node;

/// Decorators that leave a method callable only by its name.
const PLAIN_DECORATORS: &[&str] = &[
    "property",
    "setter",
    "getter",
    "deleter",
    "staticmethod",
    "classmethod",
    "cached_property",
    "abstractmethod",
    "abstractproperty",
    "overload",
    "override",
];

/// Modules [`PLAIN_DECORATORS`] may be qualified with.
const PLAIN_DECORATOR_MODULES: &[&str] = &[
    "functools",
    "abc",
    "typing",
    "t",
    "typing_extensions",
    "builtins",
];

/// Bases that add no callers of their own.
const PLAIN_BASES: &[&str] = &["object", "ABC", "Generic", "Protocol"];

/// Method names the standard library calls on duck-typed objects (file
/// objects, mappings, logging filters and handlers, locks, generators,
/// sqlite3 aggregates, asyncio protocols, import finders and loaders):
/// `print(file=obj)` runs `obj.write` without naming it in the repo.
const PROTOCOL_NAMES: &[&str] = &[
    "read",
    "read1",
    "readinto",
    "readline",
    "readlines",
    "write",
    "writelines",
    "flush",
    "close",
    "fileno",
    "seek",
    "tell",
    "truncate",
    "readable",
    "writable",
    "seekable",
    "isatty",
    "keys",
    "get",
    "filter",
    "format",
    "emit",
    "handle",
    "acquire",
    "release",
    "send",
    "throw",
    "items",
    "values",
    "peek",
    "readinto1",
    "detach",
    "closed",
    "name",
    "mode",
    "encoding",
    "errors",
    "newlines",
    "handleError",
    "setFormatter",
    "createLock",
    "step",
    "finalize",
    "value",
    "inverse",
    "connection_made",
    "connection_lost",
    "data_received",
    "eof_received",
    "datagram_received",
    "error_received",
    "pause_writing",
    "resume_writing",
    "buffer_updated",
    "get_buffer",
    "find_spec",
    "find_module",
    "load_module",
    "exec_module",
    "create_module",
    "get_data",
    "get_source",
    "get_code",
    "get_filename",
    "is_package",
    "get_resource_reader",
    "invalidate_caches",
];

/// Calls that look up members by a name given at run time: `(callee,
/// index of the name argument)`. `None`: always dynamic.
const DYNAMIC_CALLS: &[(&str, Option<usize>)] = &[
    ("getattr", Some(1)),
    ("methodcaller", Some(0)),
    ("attrgetter", Some(0)),
    ("vars", None),
    ("dir", None),
    ("getmembers", None),
    ("eval", None),
    ("exec", None),
];

/// Callees in [`DYNAMIC_CALLS`] whose every positional argument from the
/// name index on is a name: `attrgetter("x", "y.z")` looks up both.
const MANY_NAMES: &[&str] = &["attrgetter"];

/// Names whose use reads members without naming them.
const DYNAMIC_NAMES: &[&str] = &["__dict__", "__getattribute__"];

/// Record the module's classes in `out.classes` (see [`ClassInfo`]), the
/// split methods in `out.members`, and where its code looks members up
/// by a computed name in `out.dynamic_at`.
pub(super) fn scan(root: Node, src: &str, out: &mut ImportScan) {
    let top = named_children(root);
    // Classes a top-level statement passes to something
    // (`Ctx = total_ordering(Ctx)`, `register(Ctx)`): it may wrap them.
    let mut passed: BTreeSet<&str> = BTreeSet::new();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut candidates: Vec<Node> = Vec::new();
    let mut uses: Option<Uses> = None;
    for stmt in &top {
        let def = match stmt.kind() {
            "decorated_definition" => stmt.child_by_field_name("definition"),
            _ => Some(*stmt),
        };
        match def.map(|d| d.kind()) {
            // A decorator may register or wrap the class's methods.
            Some("class_definition") if stmt.kind() == "class_definition" => candidates.push(*stmt),
            Some("class_definition" | "function_definition") => {}
            _ => passed.extend(call_arguments(*stmt, src)),
        }
    }
    // Every class, at any depth: a class that keeps its methods passes
    // that on to the in-repo classes it inherits from (a mixin whose
    // `default` an outside base calls by name).
    let mut all: Vec<Node> = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "class_definition" => {
                all.push(n);
                if let Some(name) = n.child_by_field_name("name") {
                    *counts.entry(text(name, src)).or_default() += 1;
                }
            }
            "call" if dynamic_call(n, src) => match forwarder(n, src, &mut uses, root) {
                // Mentions what its callers pass: the graph checks the
                // calls in other files (beads yonk-0l74, yonk-8u2q).
                Some(f) => out.forwarded.push((f, n.start_byte())),
                None => out.dynamic_at.push(n.start_byte()),
            },
            "identifier" if dynamic_name(n, src) => out.dynamic_at.push(n.start_byte()),
            _ => {}
        }
        stack.extend(named_children(n));
    }
    // Names some class in this file inherits from, and names assigned to:
    // a class defined in a function stops pinning its bases only if
    // neither (see [`local`]).
    let mut subclassed: BTreeSet<&str> = BTreeSet::new();
    for class in &all {
        subclassed.extend(base_names(*class, src).into_iter().map(last));
    }
    let rebound = assigned(root, src);
    let module_dynamic = top.iter().any(|stmt| {
        !matches!(stmt.kind(), "class_definition" | "decorated_definition") && dynamic(*stmt, src)
    });
    for class in all {
        let name = class
            .child_by_field_name("name")
            .map_or("", |n| text(n, src));
        let split = candidates.contains(&class)
            && !module_dynamic
            && counts.get(name) == Some(&1)
            && !passed.contains(name)
            && !dynamic(class, src);
        match bases(class, src).filter(|_| split) {
            Some(bases) => {
                for method in methods(class, src) {
                    out.members.push(format!("{name}.{method}"));
                }
                out.classes.push(ClassInfo {
                    name: name.to_string(),
                    bases,
                    whole: false,
                    local: false,
                });
            }
            None => out.classes.push(ClassInfo {
                name: name.to_string(),
                bases: all_bases(class, src),
                whole: true,
                local: !candidates.contains(&class)
                    && !subclassed.contains(name)
                    && !rebound.contains(name)
                    && local(class, src),
            }),
        }
    }
    out.classes
        .sort_by(|a, b| (a.whole, &a.name).cmp(&(b.whole, &b.name)));
}

/// The identifiers passed as call arguments anywhere in `node`.
fn call_arguments<'s>(node: Node, src: &'s str) -> Vec<&'s str> {
    let mut out = Vec::new();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.kind() == "argument_list" {
            let mut inner = named_children(n);
            while let Some(a) = inner.pop() {
                if a.kind() == "identifier" {
                    out.push(text(a, src));
                }
                inner.extend(named_children(a));
            }
            continue;
        }
        stack.extend(named_children(n));
    }
    out
}

/// Every base of `class` named by a (dotted) name, for a class that keeps
/// its methods.
fn all_bases(class: Node, src: &str) -> Vec<String> {
    base_names(class, src)
        .into_iter()
        .filter(|b| !PLAIN_BASES.contains(&last(b)))
        .map(str::to_string)
        .collect()
}

/// Every base of `class` named by a (dotted) name, as written.
fn base_names<'s>(class: Node, src: &'s str) -> Vec<&'s str> {
    let Some(args) = class.child_by_field_name("superclasses") else {
        return Vec::new();
    };
    named_children(args)
        .into_iter()
        .filter_map(|arg| match arg.kind() {
            "identifier" | "attribute" => Some(arg),
            "subscript" => arg.child_by_field_name("value"),
            _ => None,
        })
        .filter(|b| matches!(b.kind(), "identifier" | "attribute"))
        .map(|b| text(b, src))
        .collect()
}

/// Whether `class`, which keeps its methods, does so only because it is
/// defined inside a function, so that its in-repo bases may keep theirs
/// split (bead yonk-999a; see [`ClassInfo::local`]). A class written in a
/// function adds no caller of its bases' methods that the graph doesn't
/// see: its own body is part of the function's symbol, so what it calls by
/// name is mentioned there, and what it looks up by a computed name makes
/// that symbol mention every member. It does add one when it can bring in
/// a caller of its own: a decorator, a metaclass or other keyword, a base
/// that isn't a plain name (`make_base()`), a dynamic lookup in its body,
/// or a base whose name the function binds itself (a parameter, a local
/// import or class, an assignment), which the graph would resolve to the
/// module's class of that name instead. The caller also checks that no
/// class in the file inherits from this name and nothing assigns to it
/// (`Sub = add_metaclass(M)(Sub)`), and the graph checks that every base
/// resolves to a class that may split: an outside base (`json.JSONEncoder`)
/// still pins the rest.
fn local(class: Node, src: &str) -> bool {
    if class
        .parent()
        .is_some_and(|p| p.kind() == "decorated_definition")
        || bases(class, src).is_none()
        || dynamic(class, src)
    {
        return false;
    }
    // The scopes between the class and the module: the nearest must be a
    // function, and none may bind a base's leading name.
    let mut scopes: Vec<Node> = Vec::new();
    let mut n = class.parent();
    while let Some(p) = n {
        match p.kind() {
            "function_definition" | "class_definition" | "lambda" => scopes.push(p),
            _ => {}
        }
        n = p.parent();
    }
    if !scopes
        .first()
        .is_some_and(|s| s.kind() == "function_definition")
    {
        return false;
    }
    let heads: Vec<&str> = base_names(class, src)
        .into_iter()
        .map(|b| b.split('.').next().unwrap_or(b))
        .collect();
    heads
        .iter()
        .all(|h| scopes.iter().all(|s| !binds(*s, h, src)))
}

/// Whether scope `scope` (a function, class or lambda) binds `name` itself:
/// as a parameter, or anywhere in its body as an assignment or loop target,
/// a `with ... as`, `except ... as` or walrus name, an import, a nested
/// `def` or `class`, a `match` pattern, `del`, or a `global` / `nonlocal`
/// declaration. Conservative: a binding in a nested scope counts too.
fn binds(scope: Node, name: &str, src: &str) -> bool {
    let has = |n: Option<Node>| {
        let mut stack: Vec<Node> = n.into_iter().collect();
        while let Some(n) = stack.pop() {
            if n.kind() == "identifier" && text(n, src) == name {
                return true;
            }
            stack.extend(named_children(n));
        }
        false
    };
    if has(scope.child_by_field_name("parameters")) {
        return true;
    }
    let mut stack: Vec<Node> = scope.child_by_field_name("body").into_iter().collect();
    while let Some(n) = stack.pop() {
        let target = match n.kind() {
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                n.child_by_field_name("left")
            }
            "named_expression" => n.child_by_field_name("name"),
            "as_pattern" | "except_clause" => n.child_by_field_name("alias"),
            "function_definition" | "class_definition" => {
                if n.child_by_field_name("name")
                    .is_some_and(|c| text(c, src) == name)
                {
                    return true;
                }
                // Its parameters bind only inside it.
                stack.extend(n.child_by_field_name("body"));
                continue;
            }
            "import_statement"
            | "import_from_statement"
            | "future_import_statement"
            | "global_statement"
            | "nonlocal_statement"
            | "delete_statement"
            | "case_pattern"
            | "type_alias_statement" => Some(n),
            _ => None,
        };
        if has(target) {
            return true;
        }
        stack.extend(named_children(n));
    }
    false
}

/// The names assigned to anywhere in the file (`A = wrap(A)`, `A += ...`),
/// at any depth.
fn assigned<'s>(root: Node, src: &'s str) -> BTreeSet<&'s str> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if matches!(n.kind(), "assignment" | "augmented_assignment") {
            let mut inner: Vec<Node> = n.child_by_field_name("left").into_iter().collect();
            while let Some(t) = inner.pop() {
                match t.kind() {
                    "identifier" => {
                        out.insert(text(t, src));
                    }
                    // `a.b = ...`, `a[i] = ...` rebind no name.
                    "attribute" | "subscript" => {}
                    _ => inner.extend(named_children(t)),
                }
            }
        }
        stack.extend(named_children(n));
    }
    out
}

/// The bases of `class` that must resolve to split classes, or `None` if
/// the class can't be split (a metaclass, a call or splat among its bases).
fn bases(class: Node, src: &str) -> Option<Vec<String>> {
    let Some(args) = class.child_by_field_name("superclasses") else {
        return Some(Vec::new());
    };
    let mut out = Vec::new();
    for arg in named_children(args) {
        let base = match arg.kind() {
            "identifier" | "attribute" => arg,
            // `Generic[T]`, `Base[int]`.
            "subscript" => arg
                .child_by_field_name("value")
                .filter(|v| matches!(v.kind(), "identifier" | "attribute"))?,
            "comment" => continue,
            _ => return None,
        };
        let name = text(base, src);
        if !PLAIN_BASES.contains(&last(name)) {
            out.push(name.to_string());
        }
    }
    Some(out)
}

/// The methods of `class` that only code naming them can call.
fn methods<'s>(class: Node, src: &'s str) -> Vec<&'s str> {
    let Some(body) = class.child_by_field_name("body") else {
        return Vec::new();
    };
    // Name -> whether every binding of it is a plain method.
    let mut plain: BTreeMap<&str, bool> = BTreeMap::new();
    for stmt in named_children(body) {
        let (def, decorators) = match stmt.kind() {
            "decorated_definition" => (
                stmt.child_by_field_name("definition"),
                named_children(stmt)
                    .into_iter()
                    .filter(|c| c.kind() == "decorator")
                    .collect(),
            ),
            _ => (Some(stmt), Vec::new()),
        };
        match def.filter(|d| d.kind() == "function_definition") {
            Some(def) => {
                let Some(name) = def.child_by_field_name("name").map(|n| text(n, src)) else {
                    continue;
                };
                let ok = decorators.iter().all(|d| plain_decorator(*d, src)) && !implicit(name);
                *plain.entry(name).or_insert(true) &= ok;
            }
            // Anything else may bind a name (`alias = method`, a nested
            // class, a `def` inside an `if`): none of its names split.
            None => {
                let mut stack = vec![stmt];
                while let Some(n) = stack.pop() {
                    if n.kind() == "identifier" {
                        plain.insert(text(n, src), false);
                    }
                    stack.extend(named_children(n));
                }
            }
        }
    }
    plain
        .into_iter()
        .filter_map(|(name, ok)| ok.then_some(name))
        .collect()
}

/// `@property`, `@x.setter`, `@t.overload`: no call, a known name.
fn plain_decorator(decorator: Node, src: &str) -> bool {
    named_children(decorator)
        .into_iter()
        .filter(|c| c.kind() != "comment")
        .all(|e| {
            let name = text(e, src);
            let (module, end) = name.rsplit_once('.').unwrap_or(("", name));
            matches!(e.kind(), "identifier" | "attribute")
                && PLAIN_DECORATORS.contains(&end)
                // `@x.setter`, `@functools.cached_property`; not some
                // other module's `override`.
                && (module.is_empty()
                    || matches!(end, "setter" | "getter" | "deleter")
                    || PLAIN_DECORATOR_MODULES.contains(&module))
        })
}

/// Whether something other than code naming it may call method `name`.
fn implicit(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (name.len() > 2 && name.starts_with('_') && name.ends_with('_'))
        || name.starts_with("test")
        || name == "runTest"
        || lower.starts_with("setup")
        || lower.starts_with("teardown")
        || lower.starts_with("asyncsetup")
        || lower.starts_with("asyncteardown")
        || name.starts_with("pytest_")
        || PROTOCOL_NAMES.contains(&name)
}

/// Whether `node` looks up members by a name it computes (see the module
/// docs).
fn dynamic(node: Node, src: &str) -> bool {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "identifier" if dynamic_name(n, src) => return true,
            "call" if dynamic_call(n, src) => return true,
            _ => {}
        }
        stack.extend(named_children(n));
    }
    false
}

/// Whether `call` looks up a member by a computed name: `getattr(o, n)`,
/// `methodcaller(n)`, `attrgetter("x", n)`, `vars(o)`, `eval(...)`. Not
/// `getattr(o, "run")`, whose string is a mention, and not a
/// `__getattr__` forwarding the name it was asked for
/// (`getattr(self._inner, name)`): that name is written where the
/// attribute is used. A splat among the arguments may supply any name.
fn dynamic_call(call: Node, src: &str) -> bool {
    let callee = call
        .child_by_field_name("function")
        .filter(|f| matches!(f.kind(), "identifier" | "attribute"))
        .map(|f| last(text(f, src)));
    let Some(c) = callee else {
        return false;
    };
    let Some((_, arg)) = DYNAMIC_CALLS.iter().find(|(name, _)| *name == c) else {
        return false;
    };
    let Some(arg) = arg else {
        return true;
    };
    let positional = positional_args(call);
    if positional
        .iter()
        .any(|a| matches!(a.kind(), "list_splat" | "dictionary_splat"))
    {
        return true;
    }
    let names = name_args(c, &positional, *arg);
    names.is_empty()
        || names.iter().any(|name| {
            if name.kind() == "string" {
                return named_children(*name)
                    .iter()
                    .any(|c| c.kind() == "interpolation");
            }
            !(name.kind() == "identifier" && forwards(call, text(*name, src), src))
        })
}

/// The positional arguments of `call` (splats included).
fn positional_args(call: Node) -> Vec<Node> {
    call.child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| !matches!(a.kind(), "keyword_argument" | "comment"))
        .collect()
}

/// The arguments of a `callee` call that name what it looks up, the
/// first at `at`: every one from `at` on for a callee in [`MANY_NAMES`]
/// (`attrgetter("x", n)`), else just that one. Empty when it is missing.
fn name_args<'t>(callee: &str, positional: &[Node<'t>], at: usize) -> Vec<Node<'t>> {
    let rest = positional.get(at..).unwrap_or_default();
    if MANY_NAMES.contains(&callee) {
        rest.to_vec()
    } else {
        rest.iter().take(1).copied().collect()
    }
}

/// Whether `call` sits in a `def __getattr__(self, name)` (or
/// `__getattribute__`) and `name` is that parameter.
fn forwards(call: Node, name: &str, src: &str) -> bool {
    let mut n = call.parent();
    while let Some(p) = n {
        if p.kind() == "function_definition" {
            let fname = p.child_by_field_name("name").map(|f| text(f, src));
            if !matches!(fname, Some("__getattr__" | "__getattribute__")) {
                return false;
            }
            let params: Vec<Node> = p
                .child_by_field_name("parameters")
                .map(named_children)
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.kind() != "comment")
                .collect();
            // `name` or `name: str` (click's `__getattr__(self, name: str)`).
            let param = match params.get(1) {
                Some(p) if p.kind() == "identifier" => Some(*p),
                Some(p) if p.kind() == "typed_parameter" => named_children(*p)
                    .into_iter()
                    .next()
                    .filter(|c| c.kind() == "identifier"),
                _ => None,
            };
            // `name = "do_" + name` first would look up a computed name.
            return params.len() == 2
                && param.is_some_and(|p| text(p, src) == name)
                && only_read(p, name, src);
        }
        n = p.parent();
    }
    false
}

/// Most functions a chain of forwarders may pass through (see
/// [`forwarder`]); a longer one falls back to every member.
const MAX_CHAIN: usize = 8;

/// The functions whose parameter a dynamic lookup `call` uses as its name
/// (`def _is_attr(o, attr): getattr(o, attr)`), when every call to them in
/// this file passes a plain string literal (or `None`) for the parameter,
/// leaves it to such a default, or passes a parameter of its own caller
/// that is itself such a function (`def g(o, a): return _is_attr(o, a)`).
/// The lookup then reaches only members whose names those callers write,
/// and each caller mentions its string itself. Calls from other files are
/// the graph's job: it checks every other file naming one of these
/// functions (see [`imported_calls`]).
///
/// Conservative: each function is a plain `def` outside any class body,
/// with no decorator, not a lambda; the parameter is a plain one that the
/// body only reads; the function's name appears in this file only as its
/// own `def` and as the callee of checked calls (never passed around,
/// never in a string), and no call splats arguments into it.
fn forwarder<'t, 's>(
    call: Node<'t>,
    src: &'s str,
    uses: &mut Option<Uses<'t, 's>>,
    root: Node<'t>,
) -> Option<Vec<ForwardEntry>> {
    let callee = call
        .child_by_field_name("function")
        .map(|f| last(text(f, src)))?;
    let (_, Some(at)) = DYNAMIC_CALLS.iter().find(|(n, _)| *n == callee)? else {
        return None;
    };
    call.child_by_field_name("arguments")?;
    let positional = positional_args(call);
    // `getattr(*pair, attr)`: positions shift.
    if positional
        .iter()
        .any(|a| matches!(a.kind(), "list_splat" | "dictionary_splat"))
    {
        return None;
    }
    // `attrgetter("x", attr)`: the other names must be literals (each a
    // mention), and exactly one the parameter.
    let mut computed = name_args(callee, &positional, *at)
        .into_iter()
        .filter(|a| !literal(*a));
    let arg = computed.next().filter(|a| a.kind() == "identifier")?;
    if computed.next().is_some() {
        return None;
    }
    let def = enclosing_def(call)?;
    let uses = uses.get_or_insert_with(|| Uses::new(root, src));
    chain(def, text(arg, src), uses, src)
}

/// Every identifier of a file by its text, and the text of its strings,
/// so that following a chain (see [`chain`]) doesn't walk the tree again
/// for each link.
struct Uses<'t, 's> {
    ids: HashMap<&'s str, Vec<Node<'t>>>,
    strings: Vec<&'s str>,
}

impl<'t, 's> Uses<'t, 's> {
    fn new(root: Node<'t>, src: &'s str) -> Self {
        let mut uses = Uses {
            ids: HashMap::new(),
            strings: Vec::new(),
        };
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "identifier" => uses.ids.entry(text(n, src)).or_default().push(n),
                "string" => uses.strings.push(text(n, src)),
                _ => {}
            }
            stack.extend(named_children(n));
        }
        uses
    }

    /// The identifiers spelled `name`.
    fn of(&self, name: &str) -> &[Node<'t>] {
        self.ids.get(name).map_or(&[], Vec::as_slice)
    }

    /// Whether some string contains `name`.
    fn in_string(&self, name: &str) -> bool {
        self.strings.iter().any(|t| t.contains(name))
    }
}

/// Starting from parameter `param` of `def`, the functions in this file
/// that parameter comes through (see [`forwarder`]): `def` first, then,
/// sorted, those passing a parameter of their own to it, and so on. `None`
/// when one of them, or a call of one, fails the checks there.
fn chain<'t, 's>(
    def: Node<'t>,
    param: &'s str,
    uses: &Uses<'t, 's>,
    src: &'s str,
) -> Option<Vec<ForwardEntry>> {
    let mut entries: Vec<ForwardEntry> = Vec::new();
    let mut seen: Vec<(usize, &str)> = Vec::new();
    let mut todo = vec![(def, param)];
    while let Some((def, param)) = todo.pop() {
        if seen.contains(&(def.start_byte(), param)) {
            continue;
        }
        if seen.len() == MAX_CHAIN {
            return None;
        }
        seen.push((def.start_byte(), param));
        // Not a method, not decorated.
        if def
            .parent()
            .is_some_and(|p| p.kind() == "decorated_definition")
            || def
                .parent()
                .and_then(|b| b.parent())
                .is_some_and(|c| c.kind() == "class_definition")
        {
            return None;
        }
        let name_node = def.child_by_field_name("name")?;
        let name = text(name_node, src);
        let (index, default) = parameter(def, param, src)?;
        if default.is_some_and(|d| !literal(d)) || !only_read(def, param, src) {
            return None;
        }
        entries.push(ForwardEntry {
            name: name.to_string(),
            index: index.map(u32::try_from).transpose().ok()?,
            param: param.to_string(),
        });
        // Every use of the function's name in this file.
        if uses.in_string(name) {
            return None;
        }
        for &n in uses.of(name) {
            if n == name_node {
                continue;
            }
            let call = n
                .parent()
                .filter(|c| c.kind() == "call" && c.child_by_field_name("function") == Some(n))?;
            for passed in passed_params(call, index, param, src)? {
                // A parameter of the caller: its callers decide.
                todo.push((enclosing_def(call)?, passed));
            }
        }
    }
    entries[1..].sort_unstable();
    entries.dedup();
    Some(entries)
}

/// The innermost `def` around `node`, if `node` is in its body (not a
/// default or annotation, which see the enclosing scope's names) and no
/// lambda or class body is closer.
fn enclosing_def(node: Node) -> Option<Node> {
    let mut n = node.parent();
    loop {
        let p = n?;
        match p.kind() {
            "lambda" | "class_definition" => return None,
            "function_definition" => {
                let body = p.child_by_field_name("body")?;
                return (body.start_byte() <= node.start_byte()
                    && node.end_byte() <= body.end_byte())
                .then_some(p);
            }
            _ => n = p.parent(),
        }
    }
}

/// Parameter `param` of `def`: its positional index (`None` when keyword
/// only) and its default, or `None` if it isn't a plain parameter.
fn parameter<'t>(
    def: Node<'t>,
    param: &str,
    src: &str,
) -> Option<(Option<usize>, Option<Node<'t>>)> {
    let mut index = Some(0);
    for p in named_children(def.child_by_field_name("parameters")?) {
        let (name, default) = match p.kind() {
            "identifier" => (Some(p), None),
            "typed_parameter" => (
                named_children(p)
                    .into_iter()
                    .find(|c| c.kind() == "identifier"),
                None,
            ),
            "default_parameter" | "typed_default_parameter" => (
                p.child_by_field_name("name"),
                p.child_by_field_name("value"),
            ),
            "positional_separator" | "comment" => continue,
            _ => (None, None),
        };
        match name {
            Some(n) if text(n, src) == param => return Some((index, default)),
            Some(_) => index = index.map(|i| i + 1),
            // `*args`, `*`, `**kw`: the rest is keyword only.
            None => index = None,
        }
    }
    None
}

/// A plain string literal (no interpolation or escapes: its text is the
/// name it looks up) or `None`.
fn literal(node: Node) -> bool {
    match node.kind() {
        "none" => true,
        "string" => named_children(node).iter().all(|c| match c.kind() {
            "string_start" | "string_end" => true,
            "string_content" => named_children(*c).is_empty(),
            _ => false,
        }),
        _ => false,
    }
}

/// Whether `def`'s body only reads `param` (it is never rebound, so a
/// lookup by it uses what the caller passed).
fn only_read(def: Node, param: &str, src: &str) -> bool {
    let Some(body) = def.child_by_field_name("body") else {
        return false;
    };
    let mut stack = vec![body];
    while let Some(n) = stack.pop() {
        if n.kind() == "identifier" && text(n, src) == param {
            let read = n.parent().is_some_and(|p| match p.kind() {
                "argument_list"
                | "comparison_operator"
                | "boolean_operator"
                | "not_operator"
                | "binary_operator"
                | "parenthesized_expression"
                | "return_statement"
                | "interpolation"
                | "conditional_expression" => true,
                "keyword_argument" => p.child_by_field_name("value") == Some(n),
                _ => false,
            });
            if !read {
                return false;
            }
        }
        stack.extend(named_children(n));
    }
    true
}

/// What `call` passes for parameter `param` (at positional `index`):
/// `None` if anything but a plain literal or a bare name (or a splat that
/// may hide it); otherwise the bare names, which the caller's own
/// parameters must explain. Empty: a literal, or left to the default.
fn passed_params<'s>(
    call: Node,
    index: Option<usize>,
    param: &str,
    src: &'s str,
) -> Option<Vec<&'s str>> {
    let args = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut out = Vec::new();
    let mut check = |value: Node| -> Option<()> {
        if value.kind() == "identifier" {
            out.push(text(value, src));
            Some(())
        } else {
            literal(value).then_some(())
        }
    };
    let mut pos = 0;
    for a in named_children(args) {
        match a.kind() {
            "comment" => {}
            "list_splat" | "dictionary_splat" => return None,
            "keyword_argument" => {
                let name = a.child_by_field_name("name").map(|n| text(n, src));
                if name == Some(param) {
                    check(a.child_by_field_name("value")?)?;
                }
            }
            _ => {
                if Some(pos) == index {
                    check(a)?;
                }
                pos += 1;
            }
        }
    }
    Some(out)
}

/// Record in `out.imported_calls` the names `out.imports` binds with
/// `from m import name [as local]`, and the names this file calls as an
/// attribute of an import (`m.name(...)`, `pkg.m.name(...)`), that it
/// uses only as the callee of plain calls (see [`ImportedCalls`]), so a
/// forwarder in another file (see [`forwarder`]) can tell whether this
/// file passes literals. An argument that is a parameter of the calling
/// function is followed through this file's calls of that function (see
/// [`chain`]); the graph checks other files' calls. Run after the imports
/// are collected.
pub(super) fn imported_calls<'t>(root: Node<'t>, src: &str, out: &mut ImportScan) {
    // Local name -> imported name.
    let bound: Vec<(&str, &str)> = out
        .imports
        .iter()
        .filter_map(|imp| match imp {
            Import::Named { local, name, .. } if !local.is_empty() => {
                Some((local.as_str(), name.as_str()))
            }
            _ => None,
        })
        .collect();
    // Locals an import binds: `m` in `m.f(...)`.
    let roots: BTreeSet<&str> = out
        .imports
        .iter()
        .filter_map(|imp| match imp {
            Import::Named { local, .. } | Import::Namespace { local, .. } if !local.is_empty() => {
                Some(local.as_str())
            }
            _ => None,
        })
        .collect();
    if roots.is_empty() {
        return;
    }
    let uses = Uses::new(root, src);
    let is_local = |w: &str| bound.iter().any(|(l, _)| *l == w);
    // The call whose callee `n` is: `f(...)` for a name imported by name,
    // `m.f(...)` for any name.
    let callee = |n: Node<'t>| -> Option<Node<'t>> {
        let p = n.parent()?;
        let call = match p.kind() {
            "call" if p.child_by_field_name("function") == Some(n) && is_local(text(n, src)) => p,
            "attribute"
                if p.child_by_field_name("attribute") == Some(n)
                    && p.child_by_field_name("object")
                        .is_some_and(|o| rooted(o, src, &roots)) =>
            {
                p.parent().filter(|c| {
                    c.kind() == "call" && c.child_by_field_name("function") == Some(p)
                })?
            }
            _ => return None,
        };
        plain_args(call).then_some(call)
    };
    // Every name involved -> its calls, or `None` once it is used any
    // other way. A name imported only under an alias (`f` in `from m
    // import f as look`) binds something else here, if anything: any use
    // of it but `m.f(...)`, or a string naming it, may reach the import.
    let mut words: BTreeSet<&str> = BTreeSet::new();
    for (local, name) in &bound {
        words.insert(local);
        words.insert(name);
    }
    let mut attrs: BTreeSet<&str> = BTreeSet::new();
    for (word, nodes) in &uses.ids {
        let attr = nodes.iter().any(|n| {
            n.parent()
                .is_some_and(|p| p.kind() == "attribute" && callee(*n).is_some())
        });
        if attr {
            attrs.insert(word);
            words.insert(word);
        }
    }
    let mut calls: BTreeMap<&str, Option<Vec<Node>>> = BTreeMap::new();
    for word in words {
        let found: Option<Vec<Node>> = (!uses.in_string(word))
            .then(|| {
                uses.of(word)
                    .iter()
                    .filter(|n| !in_import(**n))
                    .map(|n| callee(*n))
                    .collect()
            })
            .flatten();
        calls.insert(word, found);
    }
    // A parameter of the calling function: the chain it comes through.
    let mut memo: HashMap<(usize, &str), Option<Vec<ForwardEntry>>> = HashMap::new();
    let mut via = |arg: Node| -> Option<Vec<ForwardEntry>> {
        let def = enclosing_def(arg)?;
        let param = text(arg, src);
        memo.entry((def.start_byte(), param))
            .or_insert_with(|| chain(def, param, &uses, src))
            .clone()
    };
    let names: BTreeSet<&str> = bound.iter().map(|(_, name)| *name).chain(attrs).collect();
    'names: for name in names {
        let mut summary = ImportedCalls {
            name: name.to_string(),
            ..ImportedCalls::default()
        };
        let words: BTreeSet<&str> = bound
            .iter()
            .filter(|(_, n)| *n == name)
            .map(|(l, _)| *l)
            .chain([name])
            .collect();
        for w in words {
            let Some(Some(nodes)) = calls.get(w) else {
                continue 'names;
            };
            for call in nodes {
                computed_args(*call, src, &mut summary, &mut via);
            }
        }
        summary.computed.sort_unstable();
        summary.computed.dedup();
        summary.computed_kw.sort_unstable();
        summary.computed_kw.dedup();
        summary.via.sort_unstable();
        summary.via.dedup();
        out.imported_calls.push(summary);
    }
}

/// Whether `object` is an import's local (`m`) or an attribute of one
/// (`pkg.m`).
fn rooted(mut object: Node, src: &str, roots: &BTreeSet<&str>) -> bool {
    loop {
        match object.kind() {
            "identifier" => return roots.contains(text(object, src)),
            "attribute" => match object.child_by_field_name("object") {
                Some(o) => object = o,
                None => return false,
            },
            _ => return false,
        }
    }
}

/// Whether `node` is part of an import statement.
fn in_import(node: Node) -> bool {
    let mut n = node.parent();
    while let Some(p) = n {
        if matches!(
            p.kind(),
            "import_statement" | "import_from_statement" | "future_import_statement"
        ) {
            return true;
        }
        n = p.parent();
    }
    false
}

/// Whether `call` passes a plain argument list: no splat that may hide
/// what it passes where, not a generator argument.
fn plain_args(call: Node) -> bool {
    call.child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")
        .is_some_and(|args| {
            named_children(args).iter().all(|a| match a.kind() {
                "keyword_argument" => a.child_by_field_name("name").is_some(),
                k => !k.contains("splat"),
            })
        })
}

/// Add to `calls` the argument positions and keywords `call` (see
/// [`plain_args`]) passes anything but a plain literal for, except a
/// parameter that `via` follows (see [`ImportedVia`]).
fn computed_args<'t>(
    call: Node<'t>,
    src: &str,
    calls: &mut ImportedCalls,
    via: &mut impl FnMut(Node<'t>) -> Option<Vec<ForwardEntry>>,
) {
    let Some(args) = call.child_by_field_name("arguments") else {
        return;
    };
    let mut follow = |value: Node<'t>| -> Option<Option<Vec<ForwardEntry>>> {
        if literal(value) {
            Some(None)
        } else if value.kind() == "identifier" {
            via(value).map(Some)
        } else {
            None
        }
    };
    let mut pos: u32 = 0;
    for a in named_children(args) {
        match a.kind() {
            "comment" => {}
            "keyword_argument" => {
                let name = a.child_by_field_name("name").map_or("", |n| text(n, src));
                match a.child_by_field_name("value").and_then(&mut follow) {
                    Some(None) => {}
                    Some(Some(entries)) => calls.via.push(ImportedVia {
                        index: None,
                        kw: Some(name.to_string()),
                        entries,
                    }),
                    None => calls.computed_kw.push(name.to_string()),
                }
            }
            _ => {
                match follow(a) {
                    Some(None) => {}
                    Some(Some(entries)) => calls.via.push(ImportedVia {
                        index: Some(pos),
                        kw: None,
                        entries,
                    }),
                    None => calls.computed.push(pos),
                }
                pos = pos.saturating_add(1);
            }
        }
    }
}

/// Whether identifier `n` reads members without naming them: a
/// [`DYNAMIC_NAMES`] use other than a membership test or a read of
/// `__dict__` at a literal key.
fn dynamic_name(n: Node, src: &str) -> bool {
    DYNAMIC_NAMES.contains(&text(n, src)) && !membership_test(n) && !literal_key(n, src)
}

/// Whether `name` (`__dict__`) is used only at one key written as a plain
/// string literal: `o.__dict__["k"]`, `o.__dict__.get("k")`,
/// `o.__dict__.setdefault("k", v)`, `o.__dict__.pop("k")` (click's
/// `push_context`). The string is a mention of `k`, and no other entry is
/// touched. Anything else (`o.__dict__[k]`, `.items()`, `.update(..)`,
/// passing the dict on) stays dynamic.
fn literal_key(name: Node, src: &str) -> bool {
    if text(name, src) != "__dict__" {
        return false;
    }
    let Some(attr) = name
        .parent()
        .filter(|p| p.kind() == "attribute" && p.child_by_field_name("attribute") == Some(name))
    else {
        return false;
    };
    let Some(parent) = attr.parent() else {
        return false;
    };
    // The named children of `node` other than `attr` and comments.
    fn rest<'t>(node: Node<'t>, attr: Node<'t>) -> Vec<Node<'t>> {
        named_children(node)
            .into_iter()
            .filter(|c| *c != attr && c.kind() != "comment")
            .collect()
    }
    let key = match parent.kind() {
        "subscript" if parent.child_by_field_name("value") == Some(attr) => rest(parent, attr),
        "attribute" if parent.child_by_field_name("object") == Some(attr) => {
            let method = parent
                .child_by_field_name("attribute")
                .map(|m| text(m, src));
            let call = parent.parent().filter(|c| {
                c.kind() == "call" && c.child_by_field_name("function") == Some(parent)
            });
            match (
                method,
                call.and_then(|c| c.child_by_field_name("arguments")),
            ) {
                (Some("get" | "setdefault" | "pop"), Some(args)) => {
                    let args = rest(args, attr);
                    if args.iter().any(|a| {
                        matches!(
                            a.kind(),
                            "list_splat" | "dictionary_splat" | "keyword_argument"
                        )
                    }) {
                        return false;
                    }
                    args.into_iter().take(1).collect()
                }
                _ => return false,
            }
        }
        _ => return false,
    };
    matches!(key.as_slice(), [k] if k.kind() == "string" && literal(*k))
}

/// Whether `name` (`__dict__`) is read only to test membership:
/// `"consume_value" in cls.__dict__` calls nothing.
fn membership_test(name: Node) -> bool {
    let Some(attr) = name.parent().filter(|p| p.kind() == "attribute") else {
        return false;
    };
    attr.parent().is_some_and(|c| {
        c.kind() == "comparison_operator" && named_children(c).last() == Some(&attr) && {
            let mut cursor = c.walk();
            let ops: Vec<&str> = c
                .children(&mut cursor)
                .filter(|k| !k.is_named())
                .map(|k| k.kind())
                .collect();
            ops == ["in"] || ops == ["not", "in"] || ops == ["not in"]
        }
    })
}

/// The last component of a dotted name.
fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::super::scan::scan_file;
    use super::super::{ChangedEntity, TestMap};
    use crate::Language;

    fn selected(map: &TestMap, change: ChangedEntity) -> Vec<String> {
        let sel = map.affected(std::slice::from_ref(&change));
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        sel.tests.into_iter().map(|t| t.path).collect()
    }

    #[test]
    fn a_method_reaches_only_tests_that_name_it_and_reach_its_class() {
        let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/py-members");
        let map = TestMap::build(&dir, None).expect("fixture builds");
        let t = |names: &[&str]| -> Vec<String> {
            names.iter().map(|n| format!("tests/test_{n}.py")).collect()
        };
        let reach_ctx = t(&[
            "alias",
            "broken",
            "cached",
            "chain",
            "chain_dyn",
            "compat",
            "dispatch",
            "duck",
            "fmt",
            "main",
            "modattr",
            "relay",
            "relay_dyn",
            "root",
            "str",
            "sub",
        ]);
        // Tests reaching `Ctx` through code that looks members up by a
        // computed name (`getattr(obj, name)` in `helpers.call` and
        // `dispatch.dispatch`) or a file that doesn't parse: they may call
        // any method of `Ctx`. `compat2._lookup` only forwards its
        // parameter, but `test_alias` imports it under another name and
        // passes a computed one; `chain2._has2` passes its parameter on to
        // such a lookup, and `test_chain_dyn` passes it a computed name.
        // (`helpers.call` forwards its parameter too, and `test_str` calls
        // it from another file leaving it to its literal default: it
        // reaches only `lookup`, bead yonk-8u2q.) `relay5.has5` passes its
        // parameter on to another file's lookup, and `test_relay_dyn`
        // passes it a computed name.
        let dynamic = ["alias", "broken", "chain_dyn", "dispatch", "relay_dyn"];
        let with = |names: &[&str]| -> Vec<String> {
            let mut all: Vec<&str> = names.iter().chain(&dynamic).copied().collect();
            all.sort_unstable();
            t(&all)
        };
        let cases: &[(&str, Option<&str>, Vec<String>)] = &[
            // `Ctx.find_root` calls it: tests calling `find_root` on
            // something that reaches `Ctx` (`Sub` through its base). The
            // unrelated test imports it directly.
            (
                "pkg/util.py",
                Some("helper_a"),
                with(&["root", "sub", "unrelated"]),
            ),
            ("pkg/core.py", Some("Ctx.find_root"), with(&["root", "sub"])),
            // `Ctx.lookup`: through `Cmd.main`, and a duck-typed helper
            // with no import of `Ctx`. Not the unrelated test: it says
            // `lookup` but never reaches `Ctx`.
            (
                "pkg/util.py",
                Some("helper_b"),
                with(&["duck", "main", "str"]),
            ),
            (
                "pkg/core.py",
                Some("Ctx.lookup"),
                with(&["duck", "main", "str"]),
            ),
            // `Sub.lookup` overrides it, but no test calls `lookup` on a `Sub`.
            ("pkg/util.py", Some("helper_e"), Vec::new()),
            // Called only through `getattr(obj, "do_" + name)`.
            ("pkg/util.py", Some("helper_i"), with(&[])),
            // A property read through a format field, and through
            // `getattr(obj, attr)` in a helper whose callers all pass
            // `"label"` (`compat`), or through a chain of such helpers
            // that another file calls with `"label"` too (`chain`), or
            // through another file's lookup: called as an attribute of its
            // module (`modattr`), or through a function passing its
            // parameter on (`relay`, bead yonk-awdz); its setter
            // (`Ctx.label#2`) seeds the same member.
            (
                "pkg/util.py",
                Some("helper_j"),
                with(&["chain", "compat", "fmt", "modattr", "relay"]),
            ),
            (
                "pkg/core.py",
                Some("Ctx.label#2"),
                with(&["chain", "compat", "fmt", "modattr", "relay"]),
            ),
            // A decorated method and a duck-typing protocol name stay part
            // of `Ctx`: every test reaching `Ctx`.
            ("pkg/util.py", Some("helper_f"), reach_ctx.clone()),
            ("pkg/util.py", Some("helper_g"), reach_ctx.clone()),
            ("pkg/core.py", Some("Ctx.cached"), reach_ctx.clone()),
            ("pkg/core.py", Some("Ctx"), reach_ctx.clone()),
            ("pkg/core.py", Some("Ctx.__init__"), reach_ctx.clone()),
            // A base from outside the repo (`json` calls `default`), and a
            // computed `getattr`, keep every method in the class.
            ("pkg/util.py", Some("helper_c"), t(&["enc"])),
            ("pkg/core.py", Some("Enc.default"), t(&["enc"])),
            ("pkg/util.py", Some("helper_d"), t(&["visit"])),
            // So does a mixin whose subclass has such a base: `json` calls
            // `DefaultMixin.default` through `Enc2`.
            ("pkg/util.py", Some("helper_h"), t(&["mixin"])),
            ("pkg/mixin.py", Some("DefaultMixin.default"), t(&["mixin"])),
            // The whole file still reaches every importer.
            (
                "pkg/core.py",
                None,
                t(&[
                    "alias",
                    "broken",
                    "cached",
                    "chain",
                    "chain_dyn",
                    "compat",
                    "dispatch",
                    "duck",
                    "enc",
                    "fmt",
                    "main",
                    "modattr",
                    "relay",
                    "relay_dyn",
                    "root",
                    "str",
                    "sub",
                    "visit",
                ]),
            ),
        ];
        for (path, entity, want) in cases {
            let change = match entity {
                Some(e) => ChangedEntity::entity(*path, *e),
                None => ChangedEntity::file(*path),
            };
            assert_eq!(&selected(&map, change.clone()), want, "{change:?}");
            // `explain` walks the same graph: one path per selected test.
            let explained: Vec<String> = map
                .explain_all(&change)
                .into_iter()
                .map(|e| e.test.path)
                .collect();
            assert_eq!(&explained, want, "explain {change:?}");
        }
    }

    #[test]
    fn splits_only_methods_that_only_their_name_calls() {
        /// `(source, split classes with their bases, split members)`.
        type Case<'a> = (&'a str, &'a [(&'a str, &'a [&'a str])], &'a [&'a str]);
        let cases: &[Case] = &[
            (
                "class A:\n    def run(self):\n        pass\n    def __eq__(self, o):\n        pass\n",
                &[("A", &[])],
                &["A.run"],
            ),
            // Plain decorators, properties with setters, overloads.
            (
                "class A:\n    @property\n    def x(self):\n        pass\n    @x.setter\n    def x(self, v):\n        pass\n    @staticmethod\n    def s():\n        pass\n    @t.overload\n    def o(self): ...\n    @t.overload\n    def o(self, a): ...\n    def o(self, a=None):\n        pass\n",
                &[("A", &[])],
                &["A.o", "A.s", "A.x"],
            ),
            // Other decorators, dunders, sunders, test hooks, protocol
            // names, and names bound another way stay in the class.
            (
                "class A(object, Generic[T]):\n    @cache\n    def c(self):\n        pass\n    @app.route(\"/\")\n    def r(self):\n        pass\n    def _missing_(self):\n        pass\n    def test_x(self):\n        pass\n    def setUp(self):\n        pass\n    def setup_method(self):\n        pass\n    def pytest_configure(self):\n        pass\n    def write(self, s):\n        pass\n    def m(self):\n        pass\n    alias = m\n    if X:\n        def n(self):\n            pass\n    def n(self):\n        pass\n    def keep(self):\n        pass\n",
                &[("A", &[])],
                &["A.keep"],
            ),
            // Bases kept for the graph to resolve; `ABC` needs nothing.
            (
                "class B(core.Base, abc.ABC):\n    def run(self):\n        pass\nclass C(Base[int]):\n    pass\n",
                &[("B", &["core.Base"]), ("C", &["Base"])],
                &["B.run"],
            ),
            // Not split: a class decorator, a metaclass, a computed base,
            // a duplicate class name, dynamic lookups inside the class.
            ("@dataclass\nclass A:\n    def run(self):\n        pass\n", &[], &[]),
            ("class A(metaclass=M):\n    def run(self):\n        pass\n", &[], &[]),
            ("class A(make_base()):\n    def run(self):\n        pass\n", &[], &[]),
            (
                "class A:\n    def run(self):\n        pass\nclass A:\n    def go(self):\n        pass\n",
                &[],
                &[],
            ),
            (
                "class A:\n    def run(self, n):\n        return getattr(self, n)()\n",
                &[],
                &[],
            ),
            (
                "class A:\n    def run(self, n):\n        return methodcaller(n)(self)\n",
                &[],
                &[],
            ),
            ("class A:\n    def run(self):\n        return vars(self)\n", &[], &[]),
            // `attrgetter` looks up every positional argument: a computed
            // one after a literal one is still dynamic (bead yonk-e9xj),
            // and so is a splat that may supply any name.
            (
                "class A:\n    def run(self, n):\n        return attrgetter(\"go\", n)(self)\n",
                &[],
                &[],
            ),
            (
                "class A:\n    def run(self, n):\n        return operator.attrgetter(\"go\", \"x\", n.y)(self)\n",
                &[],
                &[],
            ),
            (
                "class A:\n    def run(self, ns):\n        return attrgetter(\"go\", *ns)(self)\n",
                &[],
                &[],
            ),
            (
                "class A:\n    def run(self, n):\n        return attrgetter(\"go\", f\"x{n}\")(self)\n",
                &[],
                &[],
            ),
            (
                "class A:\n    def run(self, a):\n        return getattr(*a, \"go\")\n",
                &[],
                &[],
            ),
            // (`self.__dict__["go"]` at a literal key is a mention: see
            // `typed_getattr_forwards_and_literal_dict_keys_are_not_computed_lookups`.)
            (
                "class A:\n    def run(self, n):\n        return self.__dict__[n]\n",
                &[],
                &[],
            ),
            // Every `attrgetter` name a literal: mentions. `methodcaller`'s
            // later arguments are the call's arguments, not names.
            (
                "class A:\n    def run(self, n):\n        return attrgetter(\"go\", \"run\")(self) and methodcaller(\"go\", n)(self)\n    def go(self):\n        pass\n",
                &[("A", &[])],
                &["A.go", "A.run"],
            ),
            // A literal name is a mention, not a dynamic lookup; so is a
            // membership test on `__dict__`.
            (
                "class A:\n    def run(self):\n        return getattr(self, \"go\", None)\n    def go(self):\n        pass\n    def __init_subclass__(cls):\n        if \"go\" in cls.__dict__:\n            pass\n",
                &[("A", &[])],
                &["A.go", "A.run"],
            ),
            // Passed to something at the top level, which may wrap it; a
            // decorator from some other module; `eval`.
            (
                "class A:\n    def run(self):\n        pass\nA = total_ordering(A)\n",
                &[],
                &[],
            ),
            (
                "class A:\n    @plugin.override\n    def run(self):\n        pass\n    @functools.cached_property\n    def c(self):\n        pass\n",
                &[("A", &[])],
                &["A.c"],
            ),
            ("class A:\n    def run(self, s):\n        return eval(s)\n", &[], &[]),
            // A `__getattr__` forwarding the name it is asked for.
            (
                "class A:\n    def __getattr__(self, name):\n        return getattr(self._inner, name)\n    def run(self):\n        pass\n",
                &[("A", &[])],
                &["A.run"],
            ),
            // Dynamic lookup in the module's own code: no class is split.
            (
                "def call(o, n):\n    return getattr(o, n)()\nclass A:\n    def run(self):\n        pass\n",
                &[],
                &[],
            ),
        ];
        for (src, classes, members) in cases {
            let scan = scan_file(Language::Python, src).expect("parses");
            let got: Vec<(&str, Vec<&str>)> = scan
                .classes
                .iter()
                .filter(|c| !c.whole)
                .map(|c| {
                    (
                        c.name.as_str(),
                        c.bases.iter().map(String::as_str).collect(),
                    )
                })
                .collect();
            let want: Vec<(&str, Vec<&str>)> =
                classes.iter().map(|(n, b)| (*n, b.to_vec())).collect();
            assert_eq!(got, want, "{src}");
            let split: Vec<&str> = scan
                .symbols
                .iter()
                .map(|s| s.name.as_str())
                .filter(|n| n.contains('.'))
                .collect();
            assert_eq!(split, members.to_vec(), "{src}");
        }
    }

    /// Click's shapes (bead yonk-o2sx): a wrapper's typed
    /// `__getattr__(self, name: str)` forwarding `name`, and
    /// `push_context`'s `_local.__dict__.setdefault("stack", [])`, are not
    /// lookups by a computed name. Anything else on `__dict__`, or a
    /// forward of another name, still is.
    #[test]
    fn typed_getattr_forwards_and_literal_dict_keys_are_not_computed_lookups() {
        /// `(source, symbols that mention every member, split classes)`.
        type Case<'a> = (&'a str, &'a [&'a str], &'a [&'a str]);
        let cases: &[Case] = &[
            // Forwarding `__getattr__`, untyped and typed.
            (
                "class W:\n    def __getattr__(self, name):\n        return getattr(self._f, name)\n",
                &[],
                &["W"],
            ),
            (
                "class W:\n    def __getattr__(self, name: str) -> t.Any:\n        return getattr(self._f, name)\n",
                &[],
                &["W"],
            ),
            // Typed, but it looks up something other than its parameter,
            // or it isn't `__getattr__`.
            (
                "class W:\n    def __getattr__(self, name: str):\n        return getattr(self._f, self.alias[name])\n",
                &["W"],
                &[],
            ),
            (
                "class W:\n    def __getattr__(self, name: str):\n        n = name\n        return getattr(self._f, n)\n",
                &["W"],
                &[],
            ),
            (
                "class W:\n    def __getattr__(self, name: str):\n        name = \"do_\" + name\n        return getattr(self._f, name)\n",
                &["W"],
                &[],
            ),
            (
                "class W:\n    def __getattr__(self, name):\n        name = \"do_\" + name\n        return getattr(self._f, name)\n",
                &["W"],
                &[],
            ),
            (
                "class W:\n    def lookup(self, name: str):\n        return getattr(self._f, name)\n",
                &["W"],
                &[],
            ),
            (
                "class W:\n    def __getattr__(self, name: str, extra: str):\n        return getattr(self._f, extra)\n",
                &["W"],
                &[],
            ),
            // `__dict__` at one plain literal key.
            (
                "def push(ctx):\n    _local.__dict__.setdefault(\"stack\", []).append(ctx)\n",
                &[],
                &[],
            ),
            (
                "def get():\n    return _local.__dict__.get(\"stack\")\n",
                &[],
                &[],
            ),
            (
                "def pop():\n    return _local.__dict__.pop(\"stack\", None)\n",
                &[],
                &[],
            ),
            (
                "def item():\n    return C.__dict__[\"run\"]\n",
                &[],
                &[],
            ),
            (
                "def item():\n    _local.__dict__[\"stack\"] = []\n",
                &[],
                &[],
            ),
            (
                "class A:\n    def run(self):\n        return self.__dict__[\"go\"]\n",
                &[],
                &["A"],
            ),
            // Computed, interpolated, escaped or concatenated keys, splats,
            // keywords, other methods, or the dict itself passed on.
            ("def f(k):\n    return _local.__dict__[k]\n", &["f"], &[]),
            ("def f(k):\n    return _local.__dict__.get(k)\n", &["f"], &[]),
            ("def f(k):\n    return _local.__dict__.get(f\"x{k}\")\n", &["f"], &[]),
            ("def f():\n    return _local.__dict__.get(\"r\\x75n\")\n", &["f"], &[]),
            ("def f():\n    return _local.__dict__[\"r\" \"un\"]\n", &["f"], &[]),
            ("def f():\n    return _local.__dict__[\"a\", \"b\"]\n", &["f"], &[]),
            ("def f(a):\n    return _local.__dict__.get(*a)\n", &["f"], &[]),
            ("def f():\n    return _local.__dict__.get(key=\"x\")\n", &["f"], &[]),
            ("def f():\n    return _local.__dict__.get()\n", &["f"], &[]),
            ("def f():\n    return _local.__dict__.items()\n", &["f"], &[]),
            ("def f(d):\n    _local.__dict__.update(d)\n", &["f"], &[]),
            ("def f():\n    return _local.__dict__.keys\n", &["f"], &[]),
            ("def f():\n    d = _local.__dict__\n    return d[\"x\"]\n", &["f"], &[]),
            ("def f():\n    return g(_local.__dict__)\n", &["f"], &[]),
            ("def f():\n    return __dict__[\"x\"]\n", &["f"], &[]),
            (
                "def f():\n    return o.__getattribute__(\"x\")\n",
                &["f"],
                &[],
            ),
            (
                "class A:\n    def run(self, n):\n        return self.__dict__[n]\n",
                &["A.run"],
                &[],
            ),
        ];
        for (src, any, split) in cases {
            let scan = scan_file(Language::Python, src).expect("parses");
            let got: Vec<&str> = scan
                .symbols
                .iter()
                .filter(|s| s.strs.iter().any(|m| m == super::super::scan::ANY_MEMBER))
                .map(|s| s.name.as_str())
                .collect();
            let want: Vec<&str> = any
                .iter()
                .map(|a| a.split('.').next().unwrap_or(a))
                .collect();
            assert_eq!(got, want, "{src}");
            let classes: Vec<&str> = scan
                .classes
                .iter()
                .filter(|c| !c.whole)
                .map(|c| c.name.as_str())
                .collect();
            assert_eq!(&classes, split, "{src}");
        }
    }

    /// End to end on click's shape: every test pushes a context (through
    /// `_local.__dict__`) and every test file loads a stream wrapper with a
    /// typed forwarding `__getattr__`. A change to one method still selects
    /// only the tests that name it.
    #[test]
    fn click_shaped_hub_classes_narrow() {
        let files: &[(&str, &str)] = &[
            ("pkg/__init__.py", ""),
            (
                "pkg/globals.py",
                "from threading import local\n\n_local = local()\n\n\ndef push_context(ctx):\n    _local.__dict__.setdefault(\"stack\", []).append(ctx)\n",
            ),
            (
                "pkg/utils.py",
                "class LazyFile:\n    def __init__(self, f):\n        self._f = f\n\n    def __getattr__(self, name: str):\n        return getattr(self._f, name)\n\n    def open(self):\n        return self._f\n",
            ),
            (
                "pkg/core.py",
                "from .globals import push_context\nfrom .utils import LazyFile\n\n\nclass Context:\n    def __init__(self):\n        push_context(self)\n        self.out = LazyFile(None)\n\n    def lookup_default(self, name):\n        return name\n\n    def ensure_object(self, kind):\n        return kind()\n",
            ),
            (
                "tests/test_defaults.py",
                "from pkg.core import Context\n\n\ndef test_default():\n    assert Context().lookup_default(\"x\") == \"x\"\n",
            ),
            (
                "tests/test_objects.py",
                "from pkg.core import Context\n\n\ndef test_obj():\n    Context().ensure_object(dict)\n",
            ),
        ];
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "yonk-verify-click-hub-{}-{nanos}",
            std::process::id()
        ));
        for (path, text) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().expect("has a parent")).expect("mkdir");
            std::fs::write(p, text).expect("write");
        }
        let map = TestMap::build(&dir, None);
        let _ = std::fs::remove_dir_all(&dir);
        let map = map.expect("builds");
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "pkg/core.py",
                "Context.lookup_default",
                &["tests/test_defaults.py"],
            ),
            (
                "pkg/core.py",
                "Context.ensure_object",
                &["tests/test_objects.py"],
            ),
            // The class itself and the helpers every test runs still reach
            // every test.
            (
                "pkg/core.py",
                "Context",
                &["tests/test_defaults.py", "tests/test_objects.py"],
            ),
            (
                "pkg/globals.py",
                "push_context",
                &["tests/test_defaults.py", "tests/test_objects.py"],
            ),
            (
                "pkg/utils.py",
                "LazyFile",
                &["tests/test_defaults.py", "tests/test_objects.py"],
            ),
        ];
        for (path, entity, want) in cases {
            let got = selected(&map, ChangedEntity::entity(*path, *entity));
            assert_eq!(&got, want, "{path} {entity}");
        }
    }

    #[test]
    fn a_lookup_by_a_parameter_mentions_only_what_callers_pass() {
        /// `(source, forwarders recorded, symbols that mention every member)`.
        type Case<'a> = (String, &'a [(&'a str, &'a str)], &'a [&'a str]);
        let f = "def f(o, attr, value=None):\n    return getattr(o, attr, None) is value\n";
        let with = |tail: &str| format!("{f}{tail}");
        let cases: Vec<Case> = vec![
            // Click's `_is_compat_stream_attr`: every caller passes a
            // literal, by position or keyword, or `None`.
            (
                with("def g(o):\n    return f(o, \"encoding\") and f(o, attr=\"errors\", value=1) and f(o, None)\n"),
                &[("f", "f")],
                &[],
            ),
            // Not called in this file: only other files can call it, which
            // the graph checks.
            (f.to_string(), &[("f", "f")], &[]),
            // A computed or variable argument, a splat, or a missing
            // argument taken by keyword elsewhere.
            (with("def g(o, xs):\n    for n in xs:\n        f(o, n)\n"), &[], &["f"]),
            (with("n = names()\ndef g(o):\n    return f(o, n)\n"), &[], &["f"]),
            (with("def g(o):\n    return f(o, \"do_\" + o)\n"), &[], &["f"]),
            (with("def g(o):\n    return f(o, f\"x{o}\")\n"), &[], &["f"]),
            (with("def g(o):\n    return f(o, \"r\\x75n\")\n"), &[], &["f"]),
            (with("def g(o, a):\n    return f(o, *a)\n"), &[], &["f"]),
            (with("def g(o, k):\n    return f(o, **k)\n"), &[], &["f"]),
            (with("def g(o):\n    return f(o, attr=o.name)\n"), &[], &["f"]),
            // A chain (bead yonk-8u2q): `g` passes its own parameter on,
            // and its callers pass literals, or other forwarders do.
            (
                with("def g(o, n):\n    return f(o, n)\n"),
                &[("f,g", "f")],
                &[],
            ),
            (
                with("def g(o, n=\"x\"):\n    return f(o, attr=n)\ndef h(o, m):\n    return g(o, n=m) or h(o, m)\ndef k(o):\n    return h(o, \"run\") and g(o)\n"),
                &[("f,g,h", "f")],
                &[],
            ),
            // ... but not when a link in the chain gets a computed name,
            // rebinds its parameter, is a method or a lambda, has a
            // computed default, or passes the name through a closure.
            (
                with("def g(o, n):\n    return f(o, n)\ndef h(o):\n    return g(o, o.name)\n"),
                &[],
                &["f"],
            ),
            (
                with("def g(o, n):\n    n = n.lower()\n    return f(o, n)\n"),
                &[],
                &["f"],
            ),
            (
                with("class A:\n    def g(self, n):\n        return f(self, n)\n"),
                &[],
                &["f"],
            ),
            (with("g = lambda o, n: f(o, n)\n"), &[], &["f"]),
            (
                with("def g(o, n=PREFIX):\n    return f(o, n)\n"),
                &[],
                &["f"],
            ),
            (
                with("def g(o, n):\n    def h():\n        return f(o, n)\n    return h\n"),
                &[],
                &["f"],
            ),
            (
                with("def g(o, n):\n    return f(o, n)\nh = g\n"),
                &[],
                &["f"],
            ),
            // A default sees the enclosing scope's `n`, not `g`'s.
            (
                with("def k(o, n):\n    def g(o, n, x=f(o, n)):\n        pass\n"),
                &[],
                &["f"],
            ),
            // Longer than `MAX_CHAIN`.
            (
                format!(
                    "{f}{}",
                    (0..9)
                        .map(|i| format!("def g{}(o, a):\n    return {}(o, a)\n", i, if i == 0 { "f".to_string() } else { format!("g{}", i - 1) }))
                        .collect::<String>()
                ),
                &[],
                &["f"],
            ),
            // Passed around, aliased, named in a string, or redefined.
            (with("h = f\n"), &[], &["f"]),
            (with("def g(xs):\n    return map(f, xs)\n"), &[], &["f"]),
            (with("__all__ = [\"f\"]\n"), &[], &["f"]),
            (with("def f(o):\n    pass\n"), &[], &["f"]),
            // The parameter is rebound, or has a computed default.
            (
                "def f(o, attr):\n    attr = attr + \"_x\"\n    return getattr(o, attr)\n".to_string(),
                &[],
                &["f"],
            ),
            (
                "def f(o, attr):\n    for attr in o.names:\n        getattr(o, attr)\n".to_string(),
                &[],
                &["f"],
            ),
            (
                "def f(o, attr=PREFIX + \"x\"):\n    return getattr(o, attr)\n".to_string(),
                &[],
                &["f"],
            ),
            // Keyword-only parameters are matched by keyword.
            (
                "def f(o, *, attr):\n    return getattr(o, attr)\ndef g(o):\n    return f(o, attr=\"run\")\n".to_string(),
                &[("f", "f")],
                &[],
            ),
            (
                "def f(o, *rest, attr=\"x\"):\n    return getattr(o, attr)\ndef g(o, n):\n    return f(o, n)\n".to_string(),
                &[("f", "f")],
                &[],
            ),
            // A nested function forwarding its own parameter.
            (
                "def outer(o):\n    def f(attr):\n        return getattr(o, attr)\n    return f(\"run\")\n".to_string(),
                &[("f", "outer")],
                &[],
            ),
            // A splat in the lookup itself shifts its arguments.
            (
                "def f(o, pair, attr):\n    return getattr(*pair, attr)\ndef g(o):\n    return f(o, (o, \"x\"), \"y\")\n".to_string(),
                &[],
                &["f"],
            ),
            // `attrgetter` with several names: the parameter may sit after
            // literal names, but any other computed name keeps the lookup
            // dynamic (bead yonk-e9xj).
            (
                "def f(o, attr):\n    return attrgetter(\"x\", attr)(o)\ndef g(o):\n    return f(o, \"run\")\n".to_string(),
                &[("f", "f")],
                &[],
            ),
            (
                "def f(o, attr, n):\n    return attrgetter(attr, n)(o)\ndef g(o):\n    return f(o, \"run\", o.n)\n".to_string(),
                &[],
                &["f"],
            ),
            (
                "def f(o, attr):\n    return attrgetter(attr, attr + \"_x\")(o)\ndef g(o):\n    return f(o, \"run\")\n".to_string(),
                &[],
                &["f"],
            ),
            (
                "def f(o, attr, ns):\n    return attrgetter(attr, *ns)(o)\ndef g(o):\n    return f(o, \"run\", [])\n".to_string(),
                &[],
                &["f"],
            ),
            (
                "def f(o, n):\n    return attrgetter(\"x\", n)(o)\n".to_string(),
                &[("f", "f")],
                &[],
            ),
            (
                "def g(o, n):\n    return attrgetter(\"x\", n.y)(o)\n".to_string(),
                &[],
                &["g"],
            ),
            // Methods, decorated functions and lambdas stay dynamic.
            (
                "def g(o):\n    pass\n@deco\ndef f(o, attr):\n    return getattr(o, attr)\n".to_string(),
                &[],
                &["f"],
            ),
            (
                "h = lambda o, attr: getattr(o, attr)\n".to_string(),
                &[],
                &["h"],
            ),
            (
                "class A:\n    def f(self, attr):\n        return getattr(self, attr)\n    def g(self):\n        return self.f(\"run\")\n".to_string(),
                &[],
                &["A"],
            ),
        ];
        for (src, forwarders, any) in &cases {
            let scan = scan_file(Language::Python, src).expect("parses");
            let got: Vec<(String, &str)> = scan
                .forwarders
                .iter()
                .map(|fw| {
                    let names: Vec<&str> = fw.entries.iter().map(|e| e.name.as_str()).collect();
                    (names.join(","), fw.symbol.as_str())
                })
                .collect();
            let want: Vec<(String, &str)> = forwarders
                .iter()
                .map(|(a, b)| (a.to_string(), *b))
                .collect();
            assert_eq!(got, want, "{src}");
            let dynamic: Vec<&str> = scan
                .symbols
                .iter()
                .filter(|s| s.strs.iter().any(|m| m == super::super::scan::ANY_MEMBER))
                .map(|s| s.name.as_str())
                .collect();
            assert_eq!(&dynamic, any, "{src}");
        }
    }

    #[test]
    fn imported_names_used_only_in_calls_summarize_what_they_pass() {
        use super::super::scan::{ForwardEntry, ImportedCalls, ImportedVia};
        /// `(source, summaries: (name, computed positions, computed
        /// keywords, chains: (position or keyword, entry names)))`.
        type Case<'a> = (
            &'a str,
            &'a [(&'a str, &'a [u32], &'a [&'a str], &'a [(&'a str, &'a str)])],
        );
        let cases: &[Case] = &[
            // Literals and `None` by position and keyword, and computed ones.
            (
                "from m import f\ndef t(n):\n    n = n + 1\n    f(o, \"x\", None, k=\"y\")\n    f(o, n, j=n)\n",
                &[("f", &[0, 1], &["j"], &[])],
            ),
            // Under an alias; two imports of one name merge.
            (
                "from m import f as g\nfrom n import f\ng(o, \"x\")\nf(1)\n",
                &[("f", &[0], &[], &[])],
            ),
            // Imported but not used: nothing to pass.
            ("from m import f\n", &[("f", &[], &[], &[])]),
            // Not only called: passed around, an attribute of something
            // other than an import, a keyword name, rebound, named in a
            // string, splatted, called on a generator. Under an alias,
            // the original name used at all.
            ("from m import f\nmap(f, xs)\n", &[]),
            ("from m import f\no.f(\"x\")\n", &[]),
            ("from m import f\nh(f=\"x\")\n", &[]),
            ("from m import f\nf = 1\n", &[]),
            ("from m import f\n__all__ = [\"f\"]\n", &[]),
            ("from m import f\nf(*a)\n", &[]),
            ("from m import f\nf(**k)\n", &[]),
            ("from m import f\nf(x for x in y)\n", &[]),
            ("from m import f as g\ng(\"x\")\nf(\"y\")\n", &[]),
            ("from m import f as g\ng(\"x\")\ns = \"f\"\n", &[]),
            // An attribute of an import (bead yonk-awdz): `import m`,
            // `import pkg.m`, `import pkg.m as c`, `from pkg import m`.
            ("import m\nm.f(\"x\")\n", &[("f", &[], &[], &[])]),
            (
                "import pkg.m\npkg.m.f(o, \"x\", k=o)\n",
                &[("f", &[0], &["k"], &[])],
            ),
            (
                "import pkg.m as c\nfrom pkg import m\nc.f(\"x\")\nm.f(y)\n",
                &[("f", &[0], &[], &[])],
            ),
            // ... but not when the name is used any other way.
            ("import m\nm.f(\"x\")\ng = m.f\n", &[]),
            ("import m\nm.f(\"x\")\no.f(\"y\")\n", &[]),
            ("import m\nm.f(\"x\")\nf(\"y\")\n", &[]),
            ("import m\nm.f(*a)\n", &[]),
            ("import m\nm.f(\"x\")\ns = \"f\"\n", &[]),
            ("import m\nm().f(\"x\")\n", &[]),
            // A parameter of the caller passed on: the chain in this file
            // whose callers pass literals (bead yonk-awdz).
            (
                "from m import f\ndef h(a):\n    return f(a)\ndef k():\n    return h(\"x\")\n",
                &[("f", &[], &[], &[("0", "h")])],
            ),
            (
                "import m\ndef h(a=\"x\"):\n    return m.f(attr=a)\ndef j(b):\n    return h(a=b)\n",
                &[("f", &[], &[], &[("attr", "h,j")])],
            ),
            // ... not when its callers compute it, it is rebound, the
            // function is a method or decorated, or passed around.
            (
                "from m import f\ndef h(a):\n    return f(a)\ndef k(o):\n    return h(o.name)\n",
                &[("f", &[0], &[], &[])],
            ),
            (
                "from m import f\ndef h(a):\n    a = a + \"x\"\n    return f(a)\n",
                &[("f", &[0], &[], &[])],
            ),
            (
                "from m import f\nclass C:\n    def h(self, a):\n        return f(a)\n",
                &[("f", &[0], &[], &[])],
            ),
            (
                "from m import f\n@d\ndef h(a):\n    return f(a)\n",
                &[("f", &[0], &[], &[])],
            ),
            (
                "from m import f\ndef h(a):\n    return f(a)\ng = h\n",
                &[("f", &[0], &[], &[])],
            ),
            (
                "from m import f\ndef h(xs):\n    return [f(a) for a in xs]\n",
                &[("f", &[0], &[], &[])],
            ),
            (
                "from m import f\ng = lambda a: f(a)\n",
                &[("f", &[0], &[], &[])],
            ),
        ];
        /// A summary, with each chain as `(position or keyword, names)`.
        type Summary = (String, Vec<u32>, Vec<String>, Vec<(String, String)>);
        for (src, want) in cases {
            let scan = scan_file(Language::Python, src).expect("parses");
            let got: Vec<Summary> = scan
                .imported_calls
                .iter()
                .map(|c| {
                    let via = c
                        .via
                        .iter()
                        .map(|v| {
                            let at = v.index.map_or_else(
                                || v.kw.clone().unwrap_or_default(),
                                |i| i.to_string(),
                            );
                            let names: Vec<&str> =
                                v.entries.iter().map(|e| e.name.as_str()).collect();
                            (at, names.join(","))
                        })
                        .collect();
                    (
                        c.name.clone(),
                        c.computed.clone(),
                        c.computed_kw.clone(),
                        via,
                    )
                })
                .collect();
            let want: Vec<Summary> = want
                .iter()
                .map(|(name, computed, kw, via)| {
                    (
                        name.to_string(),
                        computed.to_vec(),
                        kw.iter().map(|k| k.to_string()).collect(),
                        via.iter()
                            .map(|(a, b)| (a.to_string(), b.to_string()))
                            .collect(),
                    )
                })
                .collect();
            assert_eq!(got, want, "{src}");
        }
        // A forwarded parameter passes when no call computes it, by its
        // position or its keyword; the chains passing it on are returned.
        let entry = |name: &str, index: Option<u32>, param: &str| ForwardEntry {
            name: name.into(),
            index,
            param: param.into(),
        };
        let calls = ImportedCalls {
            name: "f".into(),
            computed: vec![0],
            computed_kw: vec!["k".into()],
            via: vec![
                ImportedVia {
                    index: Some(2),
                    kw: None,
                    entries: vec![entry("h", Some(1), "a")],
                },
                ImportedVia {
                    index: None,
                    kw: Some("attr".into()),
                    entries: vec![entry("j", Some(1), "b")],
                },
            ],
        };
        let passes = |index: Option<u32>, param: &str| -> Option<Vec<String>> {
            calls.passes(&entry("f", index, param)).map(|chains| {
                chains
                    .into_iter()
                    .flatten()
                    .map(|e| e.name.clone())
                    .collect()
            })
        };
        assert_eq!(passes(Some(1), "x"), Some(vec![]));
        assert_eq!(passes(None, "x"), Some(vec![]));
        assert_eq!(passes(Some(0), "x"), None);
        assert_eq!(passes(Some(1), "k"), None);
        assert_eq!(passes(None, "k"), None);
        assert_eq!(passes(Some(2), "x"), Some(vec!["h".to_string()]));
        // Keyword only: a positional chain can't reach it.
        assert_eq!(passes(None, "attr"), Some(vec!["j".to_string()]));
        assert_eq!(
            passes(Some(2), "attr"),
            Some(vec!["h".to_string(), "j".to_string()])
        );
    }

    #[test]
    fn string_literals_shaped_like_names_are_mentions() {
        let src = "def f(o):\n    return getattr(o, \"run\")() + \"not a name\" + \"x\\n\"\nX = \"top\"\n";
        let scan = scan_file(Language::Python, src).expect("parses");
        let f = scan.symbols.iter().find(|s| s.name == "f").expect("f");
        // `"x\n"` has no space: its words count too.
        assert_eq!(f.strs, ["n", "run", "x"]);
        assert!(!f.refs.contains(&"run".to_string()));
        let x = scan.symbols.iter().find(|s| s.name == "X").expect("X");
        assert_eq!(x.strs, ["top"]);
        // Dotted paths and format fields.
        let src = "f = attrgetter(\"item.label\")\ng = \"Hi {user.name!r} {0}\".format\n";
        let scan = scan_file(Language::Python, src).expect("parses");
        let names = |n: &str| {
            scan.symbols
                .iter()
                .find(|s| s.name == n)
                .expect(n)
                .strs
                .clone()
        };
        assert_eq!(names("f"), ["item", "label"]);
        assert_eq!(names("g"), ["name", "user"]);
        // A computed lookup mentions every member (here `f` forwards its
        // parameter, but a caller passes a computed name).
        let src = "def f(o, n):\n    return getattr(o, n)\ndef g(o):\n    return getattr(o, \"run\") + f(o, \"a\" + o)\n";
        let scan = scan_file(Language::Python, src).expect("parses");
        let names = |n: &str| {
            scan.symbols
                .iter()
                .find(|s| s.name == n)
                .expect(n)
                .strs
                .clone()
        };
        assert_eq!(names("f"), [super::super::scan::ANY_MEMBER]);
        assert_eq!(names("g"), ["a", "run"]);
        assert!(scan.forwarders.is_empty());
        // Classes that keep their methods record their bases, so the
        // in-repo ones keep theirs too; nested and in-block ones included.
        // (`A` may still split; the graph decides from its bases.)
        let src = "class A(Mixin, json.JSONEncoder):\n    pass\nif X:\n    class B(core.Base):\n        pass\n@deco\nclass C(Base, metaclass=M):\n    class D(Inner):\n        pass\n";
        let scan = scan_file(Language::Python, src).expect("parses");
        let classes: Vec<(&str, Vec<&str>, bool)> = scan
            .classes
            .iter()
            .map(|c| {
                let bases = c.bases.iter().map(String::as_str).collect();
                (c.name.as_str(), bases, c.whole)
            })
            .collect();
        assert_eq!(
            classes,
            [
                ("A", vec!["Mixin", "json.JSONEncoder"], false),
                ("B", vec!["core.Base"], true),
                ("C", vec!["Base"], true),
                ("D", vec!["Inner"], true),
            ]
        );
        // TypeScript looks members up by string too (`ecma_classes.rs`).
        let ts = scan_file(
            Language::TypeScript,
            "export function f(o) { return o[\"run\"]; }\n",
        )
        .expect("parses");
        let strs: Vec<&str> = ts
            .symbols
            .iter()
            .flat_map(|s| &s.strs)
            .map(String::as_str)
            .collect();
        assert_eq!(strs, ["run"]);
    }

    /// Build a test map from `files` in a fresh temporary directory.
    fn map_of(tag: &str, files: &[(&str, &str)]) -> TestMap {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("yonk-verify-{tag}-{}-{nanos}", std::process::id()));
        for (path, text) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().expect("has a parent")).expect("mkdir");
            std::fs::write(p, text).expect("write");
        }
        let map = TestMap::build(&dir, None);
        let _ = std::fs::remove_dir_all(&dir);
        map.expect("builds")
    }

    /// Bead yonk-999a: which classes that keep their methods are local, so
    /// that their bases may stay split.
    #[test]
    fn a_class_in_a_function_is_local_only_when_it_adds_no_caller() {
        let wrap = |body: &str| format!("from pkg import Base\n\n\ndef test_x():\n{body}");
        let cases: Vec<(String, &[(&str, bool)])> = vec![
            // Click's shape, also in a block or a method of a test class.
            (
                wrap("    class Custom(Base):\n        def run(self):\n            pass\n"),
                &[("Custom", true)],
            ),
            (
                wrap("    if X:\n        class Custom(pkg.Base, Generic[T]):\n            pass\n"),
                &[("Custom", true)],
            ),
            (
                "class TestX:\n    def test_x(self):\n        class Custom(Base):\n            pass\n"
                    .to_string(),
                &[("Custom", true)],
            ),
            // Several functions may each define one of the same name.
            (
                wrap("    class C(Base):\n        pass\n\n\ndef test_y():\n    class C(Base):\n        pass\n"),
                &[("C", true), ("C", true)],
            ),
            // A decorator, a metaclass or keyword, a computed base, a
            // dynamic lookup in its body.
            (
                wrap("    @dataclass\n    class Custom(Base):\n        pass\n"),
                &[("Custom", false)],
            ),
            (
                wrap("    class Custom(Base, metaclass=M):\n        pass\n"),
                &[("Custom", false)],
            ),
            (
                wrap("    class Custom(make_base()):\n        pass\n"),
                &[("Custom", false)],
            ),
            (
                wrap("    class Custom(Base):\n        def run(self, n):\n            return getattr(self, n)()\n"),
                &[("Custom", false)],
            ),
            // A base whose name the function binds itself: the graph would
            // read it as the module's `Base`.
            (
                "def test_x(Base):\n    class Custom(Base):\n        pass\n".to_string(),
                &[("Custom", false)],
            ),
            (
                wrap("    from json import JSONEncoder as Base\n    class Custom(Base):\n        pass\n"),
                &[("Custom", false)],
            ),
            (
                wrap("    Base = make()\n    class Custom(Base):\n        pass\n"),
                &[("Custom", false)],
            ),
            (
                wrap("    for Base in bases:\n        class Custom(Base):\n            pass\n"),
                &[("Custom", false)],
            ),
            (
                wrap("    with make() as pkg:\n        class Custom(pkg.Base):\n            pass\n"),
                &[("Custom", false)],
            ),
            (
                wrap("    class Base(json.JSONEncoder):\n        pass\n    class Custom(Base):\n        pass\n"),
                &[("Base", false), ("Custom", false)],
            ),
            (
                "def make(Base):\n    def test_x():\n        class Custom(Base):\n            pass\n"
                    .to_string(),
                &[("Custom", false)],
            ),
            // Rebound, or subclassed by another class in the file (which
            // may add an outside base the graph can't resolve through it).
            (
                wrap("    class Custom(Base):\n        pass\n    Custom = add_metaclass(M)(Custom)\n"),
                &[("Custom", false)],
            ),
            (
                wrap("    class Custom(Base):\n        pass\n    class Enc(Custom, json.JSONEncoder):\n        pass\n"),
                &[("Custom", false), ("Enc", false)],
            ),
            // Not in a function: top-level blocks and class bodies.
            (
                "if X:\n    class Custom(Base):\n        pass\nclass Outer:\n    class Inner(Base):\n        pass\n"
                    .to_string(),
                &[("Custom", false), ("Inner", false)],
            ),
        ];
        for (src, want) in &cases {
            let scan = scan_file(Language::Python, src).expect("parses");
            let mut got: Vec<(&str, bool)> = scan
                .classes
                .iter()
                .filter(|c| c.whole)
                .map(|c| (c.name.as_str(), c.local))
                .collect();
            let mut want = want.to_vec();
            got.sort_unstable();
            want.sort_unstable();
            assert_eq!(got, want, "{src}");
            assert!(scan.classes.iter().all(|c| c.whole || !c.local), "{src}");
        }
    }

    /// Bead yonk-999a: a test that defines `class CustomContext(Context)`
    /// no longer keeps `Context`'s methods together, so a change to one
    /// selects only the tests that name it (and those whose local subclass
    /// runs it).
    #[test]
    fn a_test_local_subclass_leaves_its_bases_split() {
        let core = "class Context:\n    def lookup_default(self, name):\n        return name\n\n    def ensure_object(self, kind):\n        return kind()\n\n    def invoke(self):\n        return self.hook()\n\n    def hook(self):\n        return 1\n\n\nclass Command:\n    context_class = Context\n\n    def make_context(self):\n        return self.context_class()\n";
        let base: Vec<(&str, &str)> = vec![
            ("pkg/__init__.py", "from .core import Command, Context\n"),
            ("pkg/core.py", core),
            (
                "tests/test_defaults.py",
                "from pkg.core import Context\n\n\ndef test_default():\n    assert Context().lookup_default(\"x\") == \"x\"\n",
            ),
            (
                "tests/test_objects.py",
                "from pkg.core import Context\n\n\ndef test_obj():\n    Context().ensure_object(dict)\n",
            ),
        ];
        let custom = "import pkg\n\n\ndef test_custom():\n    class CustomContext(pkg.Context):\n        def hook(self):\n            return 2\n\n    class CustomCommand(pkg.Command):\n        context_class = CustomContext\n\n    assert CustomCommand().make_context().invoke() == 2\n";
        let mut files = base.clone();
        files.push(("tests/test_custom.py", custom));
        let map = map_of("local-subclass", &files);
        let all = [
            "tests/test_custom.py",
            "tests/test_defaults.py",
            "tests/test_objects.py",
        ];
        let cases: &[(&str, &[&str])] = &[
            ("Context.lookup_default", &["tests/test_defaults.py"]),
            ("Context.ensure_object", &["tests/test_objects.py"]),
            // Run through the local subclass: still selected.
            ("Context.invoke", &["tests/test_custom.py"]),
            ("Command.make_context", &["tests/test_custom.py"]),
            // Overridden, but named in the test: selected (over-selection
            // is safe).
            ("Context.hook", &["tests/test_custom.py"]),
            ("Context", &all),
        ];
        for (entity, want) in cases {
            let got = selected(&map, ChangedEntity::entity("pkg/core.py", *entity));
            assert_eq!(&got, want, "{entity}");
        }

        // A local subclass that brings an outside caller (an outside base
        // that calls methods by name, a decorator, a base the function
        // binds itself) still keeps the whole family together.
        let pinning = [
            "import json\nimport pkg\n\n\ndef test_custom():\n    class CustomContext(pkg.Context, json.JSONEncoder):\n        pass\n\n    json.dumps(1, cls=CustomContext)\n",
            "import pkg\n\n\ndef test_custom():\n    @register\n    class CustomContext(pkg.Context):\n        pass\n",
            "from pkg import Context\n\n\ndef test_custom(Context):\n    class CustomContext(Context):\n        pass\n",
            "import pkg\n\n\ndef test_custom():\n    class CustomContext(pkg.Context):\n        pass\n\n    class Enc(CustomContext, json.JSONEncoder):\n        pass\n",
        ];
        for src in pinning {
            let mut files = base.clone();
            files.push(("tests/test_custom.py", src));
            let map = map_of("local-subclass-pins", &files);
            let got = selected(
                &map,
                ChangedEntity::entity("pkg/core.py", "Context.lookup_default"),
            );
            assert_eq!(got, all, "{src}");
        }
    }
}
