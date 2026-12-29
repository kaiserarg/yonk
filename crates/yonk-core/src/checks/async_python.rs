//! A call without `await` that one side adds to a Python function or method
//! the other side makes `async def` (beads yonk-957t5, yonk-1lp83.58): the
//! merge then uses a coroutine as if it were the result. A function is called
//! in the file that defines it, or in one that imports it with
//! `from M import name` or `from M import name as n`, or its module with
//! `import M` or `import M as m`, for `m.name()` (bead yonk-1lp83.161). A
//! method is called as `self.name()` in the class that defines it, or as
//! `k.name()` after `k = K()` (bead yonk-1lp83.162) or `k = a.K()` (bead
//! yonk-1lp83.277), or on a new instance, as `K().name()` or `a.K().name()`
//! (bead yonk-1lp83.251).
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is top-level, undecorated, defined once, and sync in base
//!   and on the calling side.
//! - A method is such a `def` directly in a top-level class without
//!   decorators and bases ([`plain_class`]), called in another plain method of
//!   the class ([`is_on_self`]), or on an instance: in a variable
//!   ([`is_on_instance`]) or right where it is made ([`is_on_new_instance`]).
//!   No other class in the merge defines a method of that name, and nothing
//!   assigns to it ([`method_may_differ`]).
//! - An instance is a variable that its scope, a function or the module, binds
//!   exactly once, by the statement `k = K(..)` or `k = a.K(..)`, before the
//!   call if that is in the same scope.
//! - What makes an instance ([`Instances`]) is `K()`, where `K` is bound once
//!   in the file, by the class itself or by a `from M import K` as above
//!   ([`Target::class_scope`]), or `a.K()`, where `a` is bound once in the
//!   file, by an `import a` or `import M as a` that is a statement of the
//!   module and can only mean the defining file, and where nothing seems to
//!   assign to `a.K` ([`Target::class_modules`]). The file of the class has no
//!   `__new__` and no `__getattr__`.
//! - Its sync version doesn't seem to return an awaitable, which a call
//!   without `await` misused before the merge ([`may_return_awaitable`]). So
//!   it doesn't return the result of anything named like a function that a
//!   file of the merge already defines with `async def`.
//! - The result is used in a way no coroutine supports ([`is_misused`]):
//!   arithmetic, an attribute, an index, iteration by `for`, or unpacking, as
//!   in `x, y = load()` ([`is_unpacked`], bead yonk-1lp83.373). `await`,
//!   `return load()`, `g(load())` and anything unknown are not on the list.
//!   The use is right where the call is, or it is the first use of a local
//!   variable the result is assigned to ([`misused_variable`]). A call that is
//!   a bare statement never runs the function, which is reported too. What the
//!   sync function returned is not compared with the use: `for x in load()`
//!   counts whether or not that was a list, as `load()[0]` does.
//! - The name has no other meaning in the calling file or the defining one,
//!   and neither may replace it at run time ([`REPLACES`]).
//! - The import is a statement of the module, or of the body of the function
//!   the call is in, and can only mean the defining file ([`Target::reaches`]).
//!   `from a import load` in `pkg/b.py` may also mean `pkg/a.py`, if `b.py`
//!   is run as a script.
//! - An alias, and the name of a module, is bound once in the file, by an
//!   import that is a statement of the module, not in a function, a `try` or an
//!   `if` ([`alias_calls`], [`Target::modules`]). The function itself is not
//!   kept under another name either (`f = m.load`).
//! - The merge has more such calls than the async side alone, over all files:
//!   a call that only moved to another file was broken before the merge. So
//!   was one that only lost what made this check doubt it ([`Count`]).
//!
//! A generator that becomes `async def` gives an async generator, which only
//! `async for` iterates over (bead yonk-1lp83.98). All of the above holds for
//! it too, except that:
//!
//! - It is a generator in base, on the calling side and in the merge, by a
//!   `yield` of its own ([`made`]). A sync one never returns an awaitable.
//! - The broken uses are a plain `for`, in a statement or a comprehension, and
//!   a builtin that iterates over its first argument ([`by_builtin`]), unless
//!   the file may give its name another meaning ([`rebound_builtins`]):
//!   `list`, `tuple`, `set`, `frozenset`, `iter`, `any` and `all` with no other
//!   argument; `sum` and `enumerate` with at most one more; `sorted`, `min` and
//!   `max` with only keyword arguments after it, as `min(rows(), x)` compares
//!   the two; and `next` with anything. Arithmetic, an attribute, an index and
//!   a bare `rows()` were no use of a sync generator either.
//! - The message gives the lines of the new uses ([`new_lines`]).
//!
//! Still missed for a generator: `zip`, `map`, `filter`, `dict` and other
//! builtins; `*rows()`, unpacking and `in`; `.send()` and `.__next__()`;
//! `yield from rows()`; and a function that was no generator before the merge.
//! For a coroutine, every builtin is missed: `list(load())`, `sorted(load())`.
//! So are `x, y = load() or d`, `x, y = (r := load())`, `[*load()]`,
//! `g(*load())` and `for x, y in [load()]`.
//!
//! Limits: not reported are a result used through a variable of a module or
//! class, or one bound more than once; methods of a class with other bases or
//! decorators, or called on anything but `self`, such a `k` and a new instance:
//! `self.k.load()`, `(K()).load()`, `k: K = K()`, or a `K` that is imported
//! under another name (`Q().load()` after `from a import K as Q`), twice in the
//! file or from a file that only imports it itself; a call on `k` directly in a
//! class body or in a default argument, or where the file of the class names
//! `__new__` or `__getattr__`; calls through a module in a package
//! (`import pkg.a`, `import pkg.a as m`, `from pkg import a`), of the function
//! or to make an instance, as the package may bind that name to something else;
//! an alias or a module imported inside a function; a file with two aliases of
//! the function; `f = a.load`; and a file that uses the function's name for
//! something else, such as a variable (`load = a.load()`), or that before the
//! merge only had it as a member of something else (`json.load(f)`). Files the
//! merge did not change are not seen.
//!
//! The kind is [`FindingKind::ArityMismatch`], as in
//! [`async_ecma`](super::async_ecma).

use super::arity::py_module_paths;
use super::{
    mentions, node_field, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::{EntityKind, Language};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Words of a file that may bind a name to something else at run time.
const REPLACES: [&str; 7] = [
    "setattr",
    "patch",
    "globals",
    "sys.modules",
    "__dict__",
    "vars",
    "exec",
];

/// Words of a return type that may be awaited.
const AWAITABLE: [&str; 5] = ["Awaitable", "Coroutine", "Future", "Task", "Any"];

/// Functions of `asyncio` and its loops whose result is awaited, whatever they
/// are given.
const GIVES_AWAITABLE: [&str; 9] = [
    "Future",
    "create_future",
    "create_task",
    "ensure_future",
    "gather",
    "run_in_executor",
    "shield",
    "to_thread",
    "wait_for",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, out);
        }
    }
}

/// Report calls to the functions and methods of `files[home]` that `side`
/// made async.
/// Reads no tree before it knows there is such a function.
fn check_home(files: &[FileAnalysis], home: usize, side: MergeSide, out: &mut Vec<Finding>) {
    let Some(f) = files.get(home) else {
        return;
    };
    let (x, y) = (side.version(), side.other().version());
    if f.lang != Language::Python
        || f.src[x] == f.src[BASE]
        || !f.src[x].contains("async")
        || !f.src[MERGED].contains("async")
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return;
    }
    for entity in f.entities[x].iter() {
        let full = entity.name.as_str();
        let (class, name) = match (entity.kind, full.split_once('.')) {
            (EntityKind::Function, None) => (None, full),
            (EntityKind::Method, Some((class, name))) => (Some(class), name),
            _ => continue,
        };
        if full.contains(['/', '#'])
            || name.contains('.')
            || is_async(f, x, full) != Some(true)
            || is_async(f, BASE, full) != Some(false)
            || is_async(f, y, full) != Some(false)
            || is_async(f, MERGED, full) != Some(true)
            || class.is_some_and(|class| {
                let mut callers = files.iter().enumerate();
                !callers.any(|(i, f)| may_call(f, i == home, class, name, y))
            })
        {
            continue;
        }
        let Some(made) = made(f, y, full) else {
            continue;
        };
        let target = Target {
            files,
            home,
            full,
            class,
            name,
            made,
        };
        // Also tells that the class is plain. The calls may be in another file.
        if target.broken_calls(home, MERGED).is_none() {
            continue;
        }
        let mut added = Vec::new();
        for (i, caller) in files.iter().enumerate() {
            if class.is_some_and(|class| !may_call(caller, i == home, class, name, y)) {
                continue;
            }
            if let Some((count, lines)) = target.added(i, x, y) {
                added.push((caller.path, count, lines));
            }
        }
        if added.is_empty()
            || target.adds_overall(x) != Some(true)
            || (made == Made::Coroutine && may_return_awaitable(files, home, x, y, full))
            || (class.is_some() && method_may_differ(files, home, name))
        {
            continue;
        }
        for (path, count, lines) in added {
            out.push(finding(path, &target, side, count, &lines));
        }
    }
}

/// Whether version `y` of `f` may add a call of the method `class.name`: on
/// `self` in the file of the class, or on an instance made in `f`. Goes by the
/// text, so that no tree is read for a method nothing new calls.
fn may_call(f: &FileAnalysis, is_home: bool, class: &str, name: &str, y: usize) -> bool {
    let merged = f.src[MERGED];
    f.lang == Language::Python
        && f.src[y] != f.src[BASE]
        && ((is_home && merged.contains(&format!("self.{name}")))
            || (merged.contains(&format!("{class}(")) && merged.contains(&format!(".{name}"))))
}

/// What calling a function gives once it is `async def`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Made {
    Coroutine,
    /// An async generator, of a function that was a generator before.
    Generator,
}

/// What the merged function `full` of `f`, which was sync in version `y`,
/// gives. `None` if it isn't certainly found, or if a `yield` makes that
/// unclear: one that is not its own, or that base or `y` doesn't have, or one
/// in a function that can't be `async def`. Reads one tree at a time.
fn made(f: &FileAnalysis, y: usize, full: &str) -> Option<Made> {
    {
        let src = f.src[MERGED];
        let tree = f.tree(MERGED)?;
        let def = definition(tree.root_node(), src, full)?;
        if !any_under(def, |n| n.kind() == "yield") {
            return Some(Made::Coroutine);
        }
        // Both are syntax errors in an async generator.
        let invalid = |n: Node| match n.kind() {
            "yield" => {
                let mut c = n.walk();
                let from = n.children(&mut c).any(|n| n.kind() == "from");
                from
            }
            "return_statement" => n.named_child(0).is_some_and(|n| n.kind() != "comment"),
            _ => false,
        };
        if !yields(def) || any_under(def, |n| invalid(n) && is_own(n, def)) {
            return None;
        }
    }
    for v in [BASE, y] {
        let tree = f.tree(v)?;
        if !yields(definition(tree.root_node(), f.src[v], full)?) {
            return None;
        }
    }
    Some(Made::Generator)
}

/// Whether the function `def` is a generator: its body has a `yield` that is
/// not in a function or lambda inside it.
fn yields(def: Node) -> bool {
    def.child_by_field_name("body").is_some_and(|body| {
        any_under(body, |n| {
            n.is_named() && n.kind() == "yield" && is_own(n, def)
        })
    })
}

/// Whether `node` is in `def` itself, not in a function or class inside it.
fn is_own(node: Node, def: Node) -> bool {
    scope_of(node).is_some_and(|scope| scope.id() == def.id())
}

/// Whether version `v` of `f` defines the function or method (`Class.name`)
/// `name` with `async def`, read from its entity's text. `None` if it isn't
/// defined exactly once, or is decorated.
fn is_async(f: &FileAnalysis, v: usize, name: &str) -> Option<bool> {
    if f.defs[v].get(name) != Some(&1) {
        return None;
    }
    let entity = f.entities[v]
        .iter()
        .find(|e| matches!(e.kind, EntityKind::Function | EntityKind::Method) && e.name == name)?;
    // The span starts with the comments above the function.
    let mut words = f.src[v]
        .get(entity.span.clone())?
        .lines()
        .map(str::trim_start)
        .find(|line| !line.is_empty() && !line.starts_with('#'))?
        .split_whitespace();
    match (words.next()?, words.next()) {
        ("def", _) => Some(false),
        ("async", Some("def")) => Some(true),
        _ => None,
    }
}

/// Whether the sync function `name` of version `y` of `files[home]` may
/// already return an awaitable, so that a call without `await` was broken
/// before version `x` made it async. Its return type tells. Without one, it
/// does if it returns
///
/// - the result of one of [`GIVES_AWAITABLE`], or of a function that is
///   already async in `y` ([`defined_async`]);
/// - the result of a sync function of the file that may return an awaitable;
/// - something that `x` awaits there, unless that is the result of a function
///   `x` made async too.
///
/// True if a definition can't be found.
fn may_return_awaitable(
    files: &[FileAnalysis],
    home: usize,
    x: usize,
    y: usize,
    name: &str,
) -> bool {
    let Some(f) = files.get(home) else {
        return true;
    };
    let class = name.split_once('.').map(|(class, _)| class);
    // The function, then the sync ones whose result it returns.
    let mut names = vec![name.to_string()];
    // Indices into `names`, with something that function returns.
    let mut returned: Vec<(usize, Value)> = Vec::new();
    let src = f.src[y];
    {
        let Some(tree) = f.tree(y) else {
            return true;
        };
        let mut at = 0;
        while let Some(name) = names.get(at) {
            let Some(def) = definition(tree.root_node(), src, name) else {
                return true;
            };
            if def.child_by_field_name("return_type").is_some() {
                let declared = node_field(def, "return_type", src);
                if declared.map_or(true, |t| AWAITABLE.iter().any(|word| mentions(t, word))) {
                    return true;
                }
            } else {
                for value in values_under(def, "return_statement", src) {
                    if gives_awaitable(value) || defined_async(files, y, value) {
                        return true;
                    }
                    let helper = match value {
                        Value::ResultOf(callee) => entity_name(callee, class)
                            .filter(|name| is_async(f, y, name) == Some(false)),
                        Value::Of(_) => None,
                    };
                    // `x` awaits what it made async itself.
                    let made_async = |name: &String| is_async(f, x, name) == Some(true);
                    if !helper.as_ref().is_some_and(made_async) {
                        returned.push((at, value));
                    }
                    names.extend(helper.filter(|name| !names.contains(name)));
                }
            }
            at += 1;
        }
    } // One tree at a time.
    if returned.is_empty() {
        return false;
    }
    let src = f.src[x];
    let Some(tree) = f.tree(x) else {
        return true;
    };
    names.iter().enumerate().any(|(at, name)| {
        // Only an async function awaits, and `x` may have deleted a sync one.
        is_async(f, x, name) == Some(true)
            && definition(tree.root_node(), src, name).map_or(true, |def| {
                values_under(def, "await", src)
                    .into_iter()
                    .any(|value| returned.contains(&(at, value)))
            })
    })
}

/// The entity that `callee` names in a method of `class`, or in a top-level
/// function without one.
fn entity_name(callee: &str, class: Option<&str>) -> Option<String> {
    match (callee.split_once('.'), class) {
        (None, _) => Some(callee.to_string()),
        (Some(("self", name)), Some(class)) if !name.contains('.') => {
            Some(format!("{class}.{name}"))
        }
        _ => None,
    }
}

/// What a function returns or awaits, by its text in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value<'s> {
    /// The result of calling this.
    ResultOf(&'s str),
    /// This name, attribute or element.
    Of(&'s str),
}

impl<'s> Value<'s> {
    /// The last name of what is called, if this is the result of a call.
    fn called(self) -> Option<&'s str> {
        match self {
            Value::ResultOf(callee) => callee.rsplit('.').next().map(str::trim),
            Value::Of(_) => None,
        }
    }
}

/// Whether `value` is the result of one of [`GIVES_AWAITABLE`].
fn gives_awaitable(value: Value) -> bool {
    value
        .called()
        .is_some_and(|name| GIVES_AWAITABLE.contains(&name))
}

/// Whether `value` is the result of something named like a function that
/// version `y` of any file defines with `async def`. Goes by the text, so that
/// decorated, nested and imported functions count, and methods of any class.
fn defined_async(files: &[FileAnalysis], y: usize, value: Value) -> bool {
    let Some(name) = value.called().filter(|name| !name.is_empty()) else {
        return false;
    };
    files.iter().any(|f| {
        f.lang == Language::Python
            && f.src[y].split("async def ").skip(1).any(|def| {
                def.trim_start()
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.trim_start().starts_with(['(', '[']))
            })
    })
}

/// What the nodes of `kind` in `def` return or await. A variable also stands
/// for everything `def` assigns to it, and the result of one of
/// [`GIVES_AWAITABLE`] for its arguments: `wait_for(c.get(), 5)` awaits
/// `c.get()`.
fn values_under<'s>(def: Node, kind: &str, src: &'s str) -> Vec<Value<'s>> {
    let mut nodes = Vec::new();
    let mut assigned = Vec::new();
    any_under(def, |n| {
        if n.kind() == kind {
            nodes.extend(n.named_child(0));
        } else if matches!(n.kind(), "assignment" | "named_expression") {
            let fields = match n.kind() {
                "assignment" => ("left", "right"),
                _ => ("name", "value"),
            };
            if let (Some(name), Some(value)) = (
                node_field(n, fields.0, src),
                n.child_by_field_name(fields.1),
            ) {
                assigned.push((name, value));
            }
        }
        false
    });
    let mut values = Vec::new();
    while let Some(node) = nodes.pop() {
        let value = match node.kind() {
            "parenthesized_expression" | "conditional_expression" | "boolean_operator" => {
                let mut c = node.walk();
                nodes.extend(node.named_children(&mut c));
                continue;
            }
            "call" => node_field(node, "function", src).map(Value::ResultOf),
            "identifier" | "attribute" | "subscript" => src.get(node.byte_range()).map(Value::Of),
            _ => None,
        };
        let Some(value) = value.filter(|value| !values.contains(value)) else {
            continue;
        };
        values.push(value);
        if let Value::Of(text) = value {
            nodes.extend(assigned.iter().filter(|(n, _)| *n == text).map(|(_, v)| *v));
        } else if gives_awaitable(value) {
            if let Some(arguments) = node.child_by_field_name("arguments") {
                let mut c = arguments.walk();
                nodes.extend(arguments.named_children(&mut c));
            }
        }
    }
    values
}

/// The undecorated function `name` that is a statement of the module `root`,
/// or for `Class.name`, of the body of that [`plain_class`].
fn definition<'t>(root: Node<'t>, src: &str, name: &str) -> Option<Node<'t>> {
    let (body, name) = match name.split_once('.') {
        None => (root, name),
        Some((class, method)) => {
            let class = plain_class(root, src, class)?;
            (class.child_by_field_name("body")?, method)
        }
    };
    child_named(body, "function_definition", src, name)
}

/// The first child of `body` of `kind` with that name.
fn child_named<'t>(body: Node<'t>, kind: &str, src: &str, name: &str) -> Option<Node<'t>> {
    let mut c = body.walk();
    let child = body
        .named_children(&mut c)
        .find(|n| n.kind() == kind && node_field(*n, "name", src) == Some(name));
    child
}

/// The undecorated class `name` that is a statement of the module `root`. It
/// has no base but `object`, and nothing else in the file binds its name.
fn plain_class<'t>(root: Node<'t>, src: &str, name: &str) -> Option<Node<'t>> {
    let class = child_named(root, "class_definition", src, name)?;
    if let Some(bases) = class.child_by_field_name("superclasses") {
        let mut c = bases.walk();
        let other = bases.named_children(&mut c).any(|n| {
            n.kind() != "comment"
                && (n.kind() != "identifier" || src.get(n.byte_range()) != Some("object"))
        });
        if other {
            return None;
        }
    }
    let own = class.child_by_field_name("name")?;
    let rebound = any_under(root, |n| match n.kind() {
        "wildcard_import" => n.start_byte() > class.start_byte(),
        _ => is_named(n, src, name) && n.id() != own.id() && binds(n),
    });
    (!rebound).then_some(class)
}

/// Whether the identifier `node` gets a value that a function, class, import
/// or assignment gives it.
fn binds(node: Node) -> bool {
    is_target(node)
        || node.parent().is_some_and(|p| match p.kind() {
            "function_definition" | "class_definition" | "named_expression" => {
                is_field(p, "name", node)
            }
            "dotted_name" | "aliased_import" | "global_statement" => true,
            _ => false,
        })
}

/// Whether calling the method `name` of a class in `files[home]` may reach
/// something else after the merge: a method of that name in any other class,
/// which may be a base or a subclass, or one put in its place. Reads one tree
/// at a time.
fn method_may_differ(files: &[FileAnalysis], home: usize, name: &str) -> bool {
    files.iter().enumerate().any(|(i, f)| {
        let src = f.src[MERGED];
        if f.lang != Language::Python || !mentions(src, name) {
            return false;
        }
        if !f.tree_ok(MERGED)
            || mentions(src, "__setattr__")
            || REPLACES.iter().any(|word| mentions(src, word))
        {
            return true;
        }
        let Some(tree) = f.tree(MERGED) else {
            return true;
        };
        // The method itself is one name in a class body.
        let mut own = usize::from(i == home);
        any_under(tree.root_node(), |n| {
            if n.kind() == "attribute" {
                return node_field(n, "attribute", src) == Some(name) && is_target(n);
            }
            if !is_named(n, src, name)
                || scope_of(n).map_or(true, |scope| scope.kind() != "class_definition")
            {
                return false;
            }
            if own == 0 {
                return true;
            }
            own -= 1;
            false
        })
    })
}

/// `lines` are those of the new uses, for a generator.
fn finding(
    path: Option<&str>,
    target: &Target,
    side: MergeSide,
    count: usize,
    lines: &[usize],
) -> Finding {
    let calls = match (target.made, count) {
        (Made::Coroutine, 1) => "a call that uses its result without `await`".to_string(),
        (Made::Coroutine, _) => {
            format!("{count} calls that use their result without `await`")
        }
        (Made::Generator, 1) => format!("a plain iteration over it (line {})", listed(lines)),
        (Made::Generator, _) => {
            format!("{count} plain iterations over it (lines {})", listed(lines))
        }
    };
    let what = match target.made {
        Made::Coroutine => "",
        Made::Generator => "the generator ",
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: target.name.to_string(),
        side: Some(side),
        message: format!(
            "{} made {what}`{}` async, but {} added {calls}",
            side.name(),
            target.full,
            side.other().name(),
        ),
    }
}

/// `4, 9`
fn listed(lines: &[usize]) -> String {
    let lines: Vec<String> = lines.iter().map(usize::to_string).collect();
    lines.join(", ")
}

/// The broken calls in one version of a file.
#[derive(Default)]
struct Calls<'s> {
    count: Count,
    /// Where each `sure` one of an async generator is used.
    uses: Vec<Use<'s>>,
}

/// A place in a file that iterates over an async generator.
struct Use<'s> {
    /// From 1.
    line: usize,
    /// The name of the function it is in, and the text of the line, which
    /// tell it from other uses in another version of the file.
    key: (&'s str, &'s str),
}

impl<'s> Use<'s> {
    fn of(node: Node, src: &'s str) -> Use<'s> {
        let function = scope_of(node).and_then(|scope| node_field(scope, "name", src));
        let at = node.start_byte();
        let before = src.get(..at).and_then(|text| text.rfind('\n'));
        let text = src
            .get(before.map_or(0, |end| end + 1)..)
            .and_then(|rest| rest.lines().next());
        Use {
            line: node.start_position().row + 1,
            key: (
                function.unwrap_or_default(),
                text.unwrap_or_default().trim(),
            ),
        }
    }
}

/// The lines of the first `count` of the `merged` uses that are not among
/// `before`, those of the version with the async function.
fn new_lines(merged: Vec<Use>, before: &[Use], count: usize) -> Vec<usize> {
    let mut old: Vec<_> = before.iter().map(|u| u.key).collect();
    let mut new = merged;
    new.retain(|u| match old.iter().position(|key| *key == u.key) {
        Some(at) => {
            old.swap_remove(at);
            false
        }
        None => true,
    });
    new.iter().take(count).map(|u| u.line).collect()
}

/// What tells whether a call in a file is broken.
struct Context {
    made: Made,
    /// The file names an error that [`guarded`] looks for.
    guards: bool,
    /// Those of [`ITERATES`] that may mean something else in the file.
    rebound: Vec<&'static str>,
}

/// Broken calls in one version of a file. A call that only `maybe` counts is
/// not new when an edit makes it certain, so new calls raise both numbers.
#[derive(Debug, Clone, Copy, Default)]
struct Count {
    /// Calls that are certainly broken.
    sure: usize,
    /// Those, and calls that miss a condition of it: the error is caught, the
    /// variable has other uses, or the receiver isn't certain.
    maybe: usize,
}

impl Count {
    /// Count `call` if it is broken. `certain`: it certainly calls the
    /// function. Gives the node where its result is used if that is certainly
    /// broken: the call, or a variable.
    fn add<'t>(
        &mut self,
        call: Node<'t>,
        src: &str,
        certain: bool,
        context: &Context,
    ) -> Option<Node<'t>> {
        let made = context.made;
        let doubtful = |node| {
            (context.guards && guarded(node, src))
                || (made == Made::Generator
                    && by_builtin(node, src).is_some_and(|name| context.rebound.contains(&name)))
        };
        let direct = is_broken(call, src, made);
        let used = if !certain || doubtful(call) {
            None
        } else if direct {
            Some(call)
        } else {
            misused_variable(call, src, made).filter(|used| !doubtful(*used))
        };
        self.sure += usize::from(used.is_some());
        self.maybe += usize::from(used.is_some() || direct || may_misuse_variable(call, src, made));
        used
    }

    /// How many calls were added since `before`: 0 unless both numbers grew.
    fn growth(self, before: Count) -> usize {
        let sure = self.sure.saturating_sub(before.sure);
        sure.min(self.maybe.saturating_sub(before.maybe))
    }
}

/// A function that `files[home]` defines, or a method of its class.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    /// The name of the entity: `name`, or `class.name`.
    full: &'f str,
    class: Option<&'f str>,
    name: &'f str,
    made: Made,
}

impl<'a> Target<'_, 'a> {
    /// How many broken calls version `y` added to file `i` that version `x`,
    /// with the async function, does not have, and for a generator their
    /// lines. `None` if none or unknown.
    fn added(&self, i: usize, x: usize, y: usize) -> Option<(usize, Vec<usize>)> {
        let merged = self
            .broken_calls(i, MERGED)
            .filter(|calls| calls.count.sure > 0)?;
        let before = self.broken_calls(i, x)?;
        let count = merged.count.growth(before.count);
        let by_y = |y: Count| Some(y.growth(self.broken_calls(i, BASE)?.count));
        (count > 0 && by_y(self.broken_calls(i, y)?.count)? > 0)
            .then(|| (count, new_lines(merged.uses, &before.uses, count)))
    }

    /// Whether the merged files together have more broken calls than version
    /// `x`: a call that only moved to another file was already broken there.
    /// `None` if version `x` of a file can't be read with certainty.
    fn adds_overall(&self, x: usize) -> Option<bool> {
        let (mut before, mut after) = (Count::default(), Count::default());
        for (i, f) in self.files.iter().enumerate() {
            if f.src[MERGED] == f.src[x] {
                continue; // The same count in both.
            }
            let count = self.broken_calls(i, x)?.count;
            before.sure += count.sure;
            before.maybe += count.maybe;
            // Calls that may be broken don't count as new ones.
            let count = self.broken_calls(i, MERGED).unwrap_or_default().count;
            after.sure += count.sure;
            after.maybe += count.maybe;
        }
        Some(after.growth(before) > 0)
    }

    /// Calls in version `v` of file `i` whose result is used as a plain value;
    /// `None` if the name may mean something else there.
    fn broken_calls(&self, i: usize, v: usize) -> Option<Calls<'a>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if f.lang != Language::Python || !mentions(src, self.name) {
            return Some(Calls::default());
        }
        if !f.tree_ok(v) || REPLACES.iter().any(|word| mentions(src, word)) {
            return None;
        }
        let guards = ["TypeError", "AttributeError"]
            .iter()
            .any(|error| mentions(src, error));
        let tree = f.tree(v)?;
        let context = Context {
            made: self.made,
            guards,
            rebound: match self.made {
                Made::Coroutine => Vec::new(),
                Made::Generator => rebound_builtins(tree.root_node(), src),
            },
        };
        let mut calls = Calls::default();
        let mut add = |call: Node, certain: bool| {
            let used = calls.count.add(call, src, certain, &context);
            if let Some(used) = used.filter(|_| self.made == Made::Generator) {
                calls.uses.push(Use::of(used, src));
            }
        };
        if let Some(class) = self.class {
            if mentions(src, "__getattribute__") {
                return None;
            }
            let root = tree.root_node();
            // Elsewhere `self` is certainly another class, or unknown.
            let own = if i == self.home {
                Some(plain_class(root, src, class)?)
            } else {
                None
            };
            let instances = Instances {
                class,
                within: self.class_scope(f, i, v, root, class),
                modules: self.class_modules(f, i, v, root, class),
            };
            let mut rebinds = None;
            let mut variables = Vec::new();
            walk(&tree, |node| {
                if is_method_call(node, src, self.name) {
                    let certain = own.is_some_and(|own| is_on_self(node, own, src, &mut rebinds))
                        || is_on_instance(node, src, root, &instances, &mut variables)
                        || is_on_new_instance(node, src, &instances);
                    add(node, certain);
                }
            });
        } else {
            for (call, certain) in self.function_calls(f, i, v, &tree)? {
                add(call, certain);
            }
        }
        Some(calls)
    }

    /// The part of version `v` of `f`, which is file `i` and has the root
    /// `root`, where the name `class` certainly means the class: the file binds
    /// it once, by the class itself or an import of it. `None` if there is
    /// none, or if making an instance or looking up a method may do something
    /// else. Reads only the text of the defining file.
    fn class_scope(
        &self,
        f: &FileAnalysis,
        i: usize,
        v: usize,
        root: Node,
        class: &str,
    ) -> Option<Range<usize>> {
        let src = f.src[v];
        let home = self.files.get(self.home)?.src[MERGED];
        if !mentions(src, class) || mentions(home, "__new__") || mentions(home, "__getattr__") {
            return None;
        }
        let mut bound = None;
        let unsure = any_under(root, |n| match n.kind() {
            "wildcard_import" => true,
            // `a.K = Fake`
            "attribute" => node_field(n, "attribute", src) == Some(class) && is_target(n),
            _ => {
                is_variable(n, src, class)
                    && !is_read(n, src)
                    && !is_annotation(n)
                    && bound.replace(n).is_some()
            }
        });
        let name = bound.filter(|_| !unsure)?;
        let parent = name.parent()?;
        if i == self.home {
            // [`plain_class`] found the class, so this is its name.
            return (parent.kind() == "class_definition").then(|| root.byte_range());
        }
        if parent.kind() != "dotted_name" || parent.named_child_count() != 1 {
            return None;
        }
        let (module, statement) = imported_from(parent)?;
        if self.reaches(f, v, module) != Some(true) {
            return None;
        }
        Some(binding_scope(statement)?.byte_range())
    }

    /// The names that certainly mean the defining file as a module in calls
    /// `a.K()` of `class` in version `v` of `f`, which is file `i` and has the
    /// root `root`. None if `a.K` may be something else, or if making an
    /// instance or looking up a method may do something else. Walks the tree
    /// only if the text has such a call.
    fn class_modules(
        &self,
        f: &FileAnalysis<'a>,
        i: usize,
        v: usize,
        root: Node,
        class: &str,
    ) -> Vec<&'a str> {
        let src = f.src[v];
        if i == self.home || !src.contains(&format!(".{class}(")) {
            return Vec::new();
        }
        let special = self.files.get(self.home).map_or(true, |home| {
            let home = home.src[MERGED];
            mentions(home, "__new__") || mentions(home, "__getattr__")
        });
        // Any file may do `a.K = Fake`.
        let assigned = [format!(".{class} ="), format!(".{class}=")];
        let replaced = self.files.iter().any(|f| {
            f.lang == Language::Python && assigned.iter().any(|text| f.src[MERGED].contains(text))
        });
        if special || replaced {
            return Vec::new();
        }
        let mut names = Vec::new();
        let unsure = any_under(root, |n| match n.kind() {
            "wildcard_import" => true,
            "attribute" if node_field(n, "attribute", src) == Some(class) => {
                let called = n
                    .parent()
                    .is_some_and(|p| p.kind() == "call" && is_field(p, "function", n));
                if called {
                    names.extend(receiver(n, src));
                }
                is_target(n)
            }
            _ => false,
        });
        if unsure || names.is_empty() {
            return Vec::new();
        }
        self.modules(f, v, root, names)
    }

    /// The calls in version `v` of `f`, which is file `i`, that reach the
    /// top-level function, and whether they certainly do: by its name, by an
    /// alias or through its module. Calls of a member with its name of
    /// anything else are uncertain. `None` if its name or alias may mean
    /// something else there.
    fn function_calls<'t>(
        &self,
        f: &FileAnalysis,
        i: usize,
        v: usize,
        tree: &'t Tree,
    ) -> Option<Vec<(Node<'t>, bool)>> {
        let src = f.src[v];
        let mut unsure = false;
        let mut defs = 0;
        let mut imports = Vec::new();
        let mut aliases = Vec::new();
        let mut calls = Vec::new();
        // Every `x.load`; calls of one; and those in a place that may keep it.
        let mut attributes = Vec::new();
        let mut members = Vec::new();
        let mut loose = Vec::new();
        walk(tree, |node| {
            if node.kind() == "wildcard_import" {
                unsure = true;
            }
            if unsure || !is_named(node, src, self.name) {
                return;
            }
            let Some(parent) = node.parent() else {
                unsure = true;
                return;
            };
            match parent.kind() {
                "call" => calls.push((parent, true)),
                "argument_list" | "keyword_argument" | "decorator" | "return_statement" => {}
                "attribute" if is_field(parent, "attribute", node) => {
                    // `m.load = ..` may replace the function.
                    unsure = is_target(parent);
                    attributes.push(parent);
                    match parent.parent() {
                        Some(call) if call.kind() == "call" => members.push(call),
                        Some(p) if only_reads_function(p) => {}
                        _ => loose.push(parent),
                    }
                }
                "attribute" => {}
                "function_definition" if top_level(parent) => defs += 1,
                "dotted_name" if parent.named_child_count() == 1 => {
                    if let Some(alias) = aliased_from(parent) {
                        aliases.push(alias);
                    } else if let Some(import) = imported_from(parent) {
                        imports.push(import);
                    } else {
                        unsure = true;
                    }
                }
                _ => unsure = true,
            }
        });
        if unsure {
            return None;
        }
        let mut found = true;
        match (defs, imports.as_slice()) {
            (1, []) if i == self.home => {}
            (1, []) => calls.clear(), // Its own function of that name.
            (0, [(module, statement)]) if i != self.home => {
                if self.reaches(f, v, *module)? {
                    // Elsewhere the name is a builtin, or not defined.
                    let scope = binding_scope(*statement)?.byte_range();
                    calls.retain(|(call, _)| scope.contains(&call.start_byte()));
                } else {
                    calls.clear();
                }
            }
            (0, []) if i != self.home => {
                found = false;
                calls.iter_mut().for_each(|(_, certain)| *certain = false);
            }
            _ => return None,
        }
        let root = tree.root_node();
        match aliases.as_slice() {
            [] => {}
            [alias] if i != self.home => {
                if !is_top_level(alias.statement) || self.reaches(f, v, alias.module) != Some(true)
                {
                    return None;
                }
                let by_alias = alias_calls(root, src, alias.name)?;
                calls.extend(by_alias.into_iter().map(|call| (call, true)));
                found = true;
            }
            _ => return None,
        }
        // The defining file calls it by its name.
        if i != self.home && !attributes.is_empty() {
            let receivers = attributes.iter().filter_map(|a| receiver(*a, src));
            let receivers = receivers.collect();
            let modules = self.modules(f, v, root, receivers);
            let on_module =
                |attribute| receiver(attribute, src).is_some_and(|name| modules.contains(&name));
            if loose.iter().any(|attribute| on_module(*attribute)) {
                return None;
            }
            found |= !modules.is_empty();
            // The uncertain ones show that a call was perhaps broken before.
            calls.extend(members.into_iter().map(|call| {
                let attribute = call.child_by_field_name("function");
                (call, attribute.is_some_and(on_module))
            }));
            calls.sort_by_key(|(call, _)| call.start_byte());
        }
        found.then_some(calls)
    }

    /// Those of `names` that certainly mean the defining file as a module all
    /// over version `v` of `f`, whose tree has the root `root`: each is bound
    /// once, by an `import` that is a statement of the module.
    fn modules<'s>(
        &self,
        f: &FileAnalysis,
        v: usize,
        root: Node,
        mut names: Vec<&'s str>,
    ) -> Vec<&'s str> {
        let src = f.src[v];
        names.sort_unstable();
        names.dedup();
        // What each name is bound to, and whether it may be anything else.
        let mut found: Vec<_> = names.into_iter().map(|name| (name, None, false)).collect();
        any_under(root, |n| {
            if n.kind() != "identifier" {
                return false;
            }
            let text = src.get(n.byte_range());
            let state = found.iter_mut().find(|(name, ..)| Some(*name) == text);
            let Some((name, import, rebound)) = state else {
                return false;
            };
            if !is_variable(n, src, name) || only_names_module(n) {
                return false;
            }
            match module_import(n) {
                Some(bound) => *rebound |= import.replace(bound).is_some(),
                None => *rebound |= !is_read(n, src),
            }
            false
        });
        found.retain(|(_, import, rebound)| {
            !rebound
                && import.is_some_and(|(module, statement): (Node, Node)| {
                    // A package may bind the name of its module again.
                    module.named_child_count() == 1
                        && is_top_level(statement)
                        && self.reaches(f, v, module) == Some(true)
                })
        });
        found.into_iter().map(|(name, ..)| name).collect()
    }

    /// Whether `module`, the name of a module that `f` imports, is the
    /// defining file in version `v`. `None` if that depends on the directory
    /// Python runs in, or more than one file of the merge may be meant.
    fn reaches(&self, f: &FileAnalysis, v: usize, module: Node) -> Option<bool> {
        let paths = py_module_paths(module, f.path?, f.src[v])?;
        let absolute = module.kind() == "dotted_name";
        let mut found = None;
        for (i, m) in self.files.iter().enumerate() {
            let Some(path) = m.path else {
                continue;
            };
            if m.lang != Language::Python || m.src[v].is_empty() {
                continue;
            }
            let exact = paths.iter().any(|p| p == path);
            let below = |p: &String| {
                path.strip_suffix(p.as_str())
                    .is_some_and(|dir| dir.ends_with('/'))
            };
            if !exact && !(absolute && paths.iter().any(below)) {
                continue;
            }
            if found.replace((i, exact)).is_some() {
                return None;
            }
        }
        match found {
            Some((i, exact)) if i == self.home => exact.then_some(true),
            _ => Some(false),
        }
    }
}

/// Whether `node` calls a method `name` of anything.
fn is_method_call(node: Node, src: &str, name: &str) -> bool {
    node.kind() == "call"
        && node.child_by_field_name("function").is_some_and(|callee| {
            callee.kind() == "attribute" && node_field(callee, "attribute", src) == Some(name)
        })
}

/// Whether the method call `call` is certainly on an instance of `class`: on
/// the `self` of an undecorated method, which never binds that name again.
/// `rebinds` keeps the last method searched for that, and the answer, so that
/// a method with many calls is searched once.
fn is_on_self(call: Node, class: Node, src: &str, rebinds: &mut Option<(usize, bool)>) -> bool {
    let receiver = call
        .child_by_field_name("function")
        .and_then(|callee| callee.child_by_field_name("object"));
    let method = scope_of(call).filter(|m| m.kind() == "function_definition");
    let (Some(receiver), Some(method)) = (receiver, method) else {
        return false;
    };
    let in_class = method
        .parent()
        .is_some_and(|body| is_field(class, "body", body));
    let in_body = method
        .child_by_field_name("body")
        .is_some_and(|body| body.start_byte() <= call.start_byte());
    let param = method.child_by_field_name("parameters").and_then(|all| {
        let mut c = all.walk();
        let first = all.named_children(&mut c).find(|n| n.kind() != "comment");
        first.filter(|n| is_named(*n, src, "self"))
    });
    let Some(param) = param else {
        return false;
    };
    if !is_named(receiver, src, "self") || !in_class || !in_body {
        return false;
    }
    match *rebinds {
        Some((id, rebound)) if id == method.id() => !rebound,
        _ => {
            let rebound = any_under(method, |n| {
                is_variable(n, src, "self") && n.id() != param.id() && !is_read(n, src)
            });
            *rebinds = Some((method.id(), rebound));
            !rebound
        }
    }
}

/// What makes an instance of the class in one version of a file.
struct Instances<'s> {
    class: &'s str,
    /// The part of the file where the name `class` means the class.
    within: Option<Range<usize>>,
    /// The names that mean its module, for `a.K()`.
    modules: Vec<&'s str>,
}

impl Instances<'_> {
    /// Whether calling `callee` certainly makes an instance: it is `K`, or
    /// `a.K`.
    fn makes(&self, callee: Node, src: &str) -> bool {
        match callee.kind() {
            "identifier" => {
                is_named(callee, src, self.class)
                    && self
                        .within
                        .as_ref()
                        .is_some_and(|within| within.contains(&callee.start_byte()))
            }
            "attribute" => {
                node_field(callee, "attribute", src) == Some(self.class)
                    && receiver(callee, src).is_some_and(|name| self.modules.contains(&name))
            }
            _ => false,
        }
    }
}

/// What a function or module binds a variable to.
#[derive(Debug, Clone, Copy)]
enum Bound {
    /// Nothing: the name comes from a scope around it.
    Nowhere,
    /// Only an instance of the class, by a statement that ends here.
    Instance(usize),
    /// Something else, or more than one thing.
    Unsure,
}

/// Whether the method call `call` is certainly on an instance of the class: on
/// a variable that is bound exactly once, by a statement `k = K(..)` or
/// `k = a.K(..)` that `instances` knows. `known` keeps what the scopes searched
/// so far, by their ids, bind a name to, so that many calls don't search the
/// file again.
fn is_on_instance<'s>(
    call: Node,
    src: &'s str,
    root: Node,
    instances: &Instances,
    known: &mut Vec<(usize, &'s str, Bound)>,
) -> bool {
    if instances.within.is_none() && instances.modules.is_empty() {
        return false; // Nothing can make one, so search no scope.
    }
    let callee = call.child_by_field_name("function");
    let Some(name) = callee.and_then(|callee| receiver(callee, src)) else {
        return false;
    };
    let own = scope_of(call);
    if own.is_some_and(|scope| scope.kind() == "class_definition") {
        return false;
    }
    let mut at = own;
    loop {
        if let Some(scope) = at {
            if scope.kind() == "class_definition" {
                // A function doesn't see the names of a class around it.
                at = scope_of(scope);
                continue;
            }
            // A default argument is evaluated outside the function.
            let in_body = scope
                .child_by_field_name("body")
                .is_some_and(|body| body.start_byte() <= call.start_byte());
            if !in_body {
                return false;
            }
        }
        let scope = at.unwrap_or(root);
        let id = scope.id();
        let bound = match known.iter().find(|k| k.0 == id && k.1 == name) {
            Some((.., bound)) => *bound,
            None => {
                let bound = bound_in(scope, at.is_none(), src, name, instances);
                known.push((id, name, bound));
                bound
            }
        };
        match (bound, at) {
            (Bound::Nowhere, Some(scope)) => at = scope_of(scope),
            (Bound::Nowhere, None) | (Bound::Unsure, _) => return false,
            // A function inside may stand above the statement, and run later.
            (Bound::Instance(end), _) => {
                return own.map(|own| own.id()) != at.map(|at| at.id()) || call.start_byte() >= end
            }
        }
    }
}

/// Whether the method call `call` is certainly on a new instance of the class:
/// `K(..).load()` or `a.K(..).load()`.
fn is_on_new_instance(call: Node, src: &str, instances: &Instances) -> bool {
    call.child_by_field_name("function")
        .and_then(|callee| callee.child_by_field_name("object"))
        .filter(|object| object.kind() == "call")
        .and_then(|object| object.child_by_field_name("function"))
        .is_some_and(|made| instances.makes(made, src))
}

/// What `scope`, a function or the module, binds the variable `name` to. A
/// `global`, `nonlocal` or `:=` anywhere under it counts too.
fn bound_in(scope: Node, is_module: bool, src: &str, name: &str, instances: &Instances) -> Bound {
    let mut binding = None;
    let twice = any_under(scope, |n| {
        if !is_variable(n, src, name) || is_read(n, src) {
            return false;
        }
        let here = match scope_of(n) {
            None => is_module,
            Some(owner) => owner.id() == scope.id(),
        };
        let reaches_out = n.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "global_statement" | "nonlocal_statement" | "named_expression"
            )
        });
        (here || reaches_out) && binding.replace(n).is_some()
    });
    let Some(binding) = binding else {
        return Bound::Nowhere;
    };
    let end = instance_statement(binding, src, instances)
        .filter(|_| !twice)
        .map(|s| s.end_byte());
    end.map_or(Bound::Unsure, Bound::Instance)
}

/// The statement `k = K(..)` or `k = a.K(..)` that binds the identifier
/// `variable`.
fn instance_statement<'t>(
    variable: Node<'t>,
    src: &str,
    instances: &Instances,
) -> Option<Node<'t>> {
    let assignment = variable.parent().filter(|p| p.kind() == "assignment")?;
    let made = assignment
        .child_by_field_name("right")
        .filter(|right| right.kind() == "call")?
        .child_by_field_name("function")?;
    if !is_field(assignment, "left", variable)
        || assignment.child_by_field_name("type").is_some()
        || !instances.makes(made, src)
    {
        return None;
    }
    assignment
        .parent()
        .filter(|p| p.kind() == "expression_statement")
}

/// The use that breaks if `call` gives what `made` says and a statement of a
/// function assigns it to a variable: the first use after that, further down
/// in the same block. `None` if the function may bind the variable anywhere
/// else, or may use it in another way before.
fn misused_variable<'t>(call: Node<'t>, src: &str, made: Made) -> Option<Node<'t>> {
    let value = outside_parentheses(call);
    let assignment = value.parent().filter(|p| p.kind() == "assignment")?;
    let target = assignment.child_by_field_name("left")?;
    if !is_field(assignment, "right", value)
        || target.kind() != "identifier"
        || assignment.child_by_field_name("type").is_some()
    {
        return None;
    }
    let statement = assignment
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    let block = statement.parent().filter(|p| p.kind() == "block")?;
    let function = scope_of(statement).filter(|s| s.kind() == "function_definition")?;
    let name = src.get(target.byte_range())?;

    let mut first = None;
    let unsure = any_under(function, |n| {
        if !is_variable(n, src, name) || n.id() == target.id() {
            return false;
        }
        if first.is_none() && n.start_byte() >= statement.end_byte() {
            first = Some(n);
        }
        !is_read(n, src)
    });
    let used = first.filter(|n| !unsure && is_misused(*n, src, made))?;
    if scope_of(used)?.id() != function.id() {
        return None;
    }
    for n in std::iter::successors(used.parent(), |n| n.parent()) {
        if n.id() == block.id() {
            return Some(used);
        }
        // These may run a later part first: `r[0] if isinstance(r, list) ..`.
        let reorders = matches!(
            n.kind(),
            "conditional_expression"
                | "assignment"
                | "augmented_assignment"
                | "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        );
        if reorders
            && any_under(n, |n| {
                is_variable(n, src, name) && !is_misused(n, src, made)
            })
        {
            return None;
        }
    }
    None // The use is outside the block.
}

/// Whether the result of `call` is assigned to something that the same
/// function, or the module, uses anywhere in a way that `made` doesn't support,
/// or may be what a statement unpacks: `x, y = load() or d`.
fn may_misuse_variable(call: Node, src: &str, made: Made) -> bool {
    let mut node = call;
    let mut names = Vec::new();
    // Whether `node` may have the result as its value, not as an item of it.
    let mut whole = true;
    while let Some(parent) = node.parent() {
        let target = match parent.kind() {
            "assignment" if is_field(parent, "right", node) => parent.child_by_field_name("left"),
            "named_expression" => parent.child_by_field_name("name"),
            "parenthesized_expression" | "conditional_expression" | "boolean_operator" => None,
            "expression_list" | "tuple" => {
                whole = false;
                None
            }
            _ => break,
        };
        if let Some(target) = target {
            if made == Made::Coroutine && whole && unpacks(target) {
                return true;
            }
            any_under(target, |n| {
                if n.kind() == "identifier" {
                    names.extend(src.get(n.byte_range()));
                }
                false
            });
        }
        node = parent;
    }
    if names.is_empty() {
        return false;
    }
    let mut scope = node;
    while let Some(parent) = scope.parent() {
        scope = parent;
        if scope.kind() == "function_definition" {
            break;
        }
    }
    any_under(scope, |n| {
        if n.kind() != "identifier" || !src.get(n.byte_range()).is_some_and(|t| names.contains(&t))
        {
            return false;
        }
        // `self.r[0]` uses the attribute `r`.
        let member = n.parent().filter(|p| is_field(*p, "attribute", n));
        is_misused(member.unwrap_or(n), src, made)
    })
}

/// Whether `node` is an identifier spelled `name`.
fn is_named(node: Node, src: &str, name: &str) -> bool {
    node.kind() == "identifier" && src.get(node.byte_range()) == Some(name)
}

/// Whether `node` is `name` as a variable, not as an attribute of something
/// or the name of an argument.
fn is_variable(node: Node, src: &str, name: &str) -> bool {
    is_named(node, src, name)
        && !node.parent().is_some_and(|p| match p.kind() {
            "attribute" => is_field(p, "attribute", node),
            "keyword_argument" => is_field(p, "name", node),
            _ => false,
        })
}

/// Whether the variable `node` is certainly only read there. A parameter,
/// `global`, `:=`, `as`, an import, a `case` and anything unknown are not.
fn is_read(node: Node, src: &str) -> bool {
    !is_target(node)
        && (is_misused(node, src, Made::Coroutine)
            || node.parent().is_some_and(|p| {
                matches!(
                    p.kind(),
                    "argument_list"
                        | "assignment"
                        | "attribute"
                        | "augmented_assignment"
                        | "await"
                        | "binary_operator"
                        | "boolean_operator"
                        | "call"
                        | "comparison_operator"
                        | "conditional_expression"
                        | "expression_list"
                        | "expression_statement"
                        | "if_statement"
                        | "interpolation"
                        | "keyword_argument"
                        | "list"
                        | "not_operator"
                        | "pair"
                        | "parenthesized_expression"
                        | "return_statement"
                        | "subscript"
                        | "tuple"
                        | "unary_operator"
                )
            }))
}

/// The function, lambda or class that `node` is in. The name of a function or
/// class is in the scope around it.
fn scope_of(node: Node) -> Option<Node> {
    let mut at = node.parent()?;
    if matches!(at.kind(), "function_definition" | "class_definition") && is_field(at, "name", node)
    {
        at = at.parent()?;
    }
    std::iter::successors(Some(at), |n| n.parent()).find(|n| {
        matches!(
            n.kind(),
            "function_definition" | "lambda" | "class_definition"
        )
    })
}

/// `node` with the parentheses around it.
fn outside_parentheses(node: Node) -> Node {
    let mut node = node;
    while let Some(p) = node
        .parent()
        .filter(|p| p.kind() == "parenthesized_expression")
    {
        node = p;
    }
    node
}

/// Whether the result of `call` is used in a way that `made` doesn't support,
/// or thrown away without having run, which a sync generator didn't either.
fn is_broken(call: Node, src: &str, made: Made) -> bool {
    is_misused(call, src, made)
        || (made == Made::Coroutine
            && outside_parentheses(call)
                .parent()
                .is_some_and(|p| p.kind() == "expression_statement" && p.named_child_count() == 1))
}

/// Whether the value of the expression `node` is used in a way a coroutine
/// doesn't support, or an async generator where a sync one worked.
fn is_misused(node: Node, src: &str, made: Made) -> bool {
    let node = outside_parentheses(node);
    let Some(parent) = node.parent() else {
        return false;
    };
    let operator = || node_field(parent, "operator", src).unwrap_or_default();
    match parent.kind() {
        "for_statement" | "for_in_clause" => {
            let mut c = parent.walk();
            let is_async = parent.children(&mut c).any(|n| n.kind() == "async");
            !is_async && is_field(parent, "right", node)
        }
        _ if made == Made::Generator => by_builtin(node, src).is_some(),
        // Not `|`, `>>`, `@` and the like, which libraries often overload.
        "binary_operator" => is_arithmetic(operator()),
        "augmented_assignment" => {
            is_field(parent, "right", node)
                && operator().strip_suffix('=').is_some_and(is_arithmetic)
        }
        "unary_operator" => matches!(operator(), "+" | "-"),
        "attribute" => {
            is_field(parent, "object", node)
                && node_field(parent, "attribute", src).is_some_and(|a| !is_coroutine_member(a))
        }
        "subscript" => is_field(parent, "value", node),
        "assignment" => is_unpacked(node),
        _ => false,
    }
}

/// Whether a statement unpacks the value of the expression `node`, maybe
/// among other targets: `x, y = node`, `r = x, y = node`.
fn is_unpacked(node: Node) -> bool {
    let mut node = outside_parentheses(node);
    while let Some(parent) = node
        .parent()
        .filter(|p| p.kind() == "assignment" && is_field(*p, "right", node))
    {
        if parent.child_by_field_name("left").is_some_and(unpacks) {
            return true;
        }
        node = parent;
    }
    false
}

/// Whether assigning to `target` iterates over the value. `(x) = v` doesn't,
/// though its target is a `tuple_pattern` too.
fn unpacks(target: Node) -> bool {
    let mut target = target;
    loop {
        match target.kind() {
            "pattern_list" | "list_pattern" => return true,
            "tuple_pattern" => {}
            _ => return false,
        }
        let mut c = target.walk();
        if target.children(&mut c).any(|n| n.kind() == ",") {
            return true;
        }
        let inner = target
            .named_children(&mut c)
            .find(|n| n.kind() != "comment");
        match inner {
            Some(inner) => target = inner,
            None => return true, // `() = v`
        }
    }
}

/// Builtins that iterate over their first argument, and raise at once if it is
/// an async generator.
const ITERATES: [&str; 13] = [
    "list",
    "next",
    "sorted",
    "tuple",
    "set",
    "frozenset",
    "sum",
    "iter",
    "min",
    "max",
    "any",
    "all",
    "enumerate",
];

/// The one of [`ITERATES`] that is called with the expression `node` to
/// iterate over, by its name: `list(node)`, `next(node, 0)` or
/// `sorted(node, key=f)`. `None` if the other arguments give the call another
/// meaning, or were an error for a sync generator too.
fn by_builtin(node: Node, src: &str) -> Option<&'static str> {
    let node = outside_parentheses(node);
    let arguments = node.parent().filter(|p| p.kind() == "argument_list")?;
    let function = arguments
        .parent()
        .filter(|p| p.kind() == "call")?
        .child_by_field_name("function")?;
    let name = ITERATES
        .into_iter()
        .find(|name| is_named(function, src, name))?;
    let mut c = arguments.walk();
    let mut given = arguments
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment");
    if given.next()?.id() != node.id() {
        return None;
    }
    let iterates = match name {
        "next" => true,
        // `min(node, x)` compares the two.
        "sorted" | "min" | "max" => {
            given.all(|n| matches!(n.kind(), "keyword_argument" | "dictionary_splat"))
        }
        "sum" | "enumerate" => {
            given.next().map_or(true, |n| n.kind() != "list_splat") && given.next().is_none()
        }
        _ => given.next().is_none(),
    };
    iterates.then_some(name)
}

/// Those of [`ITERATES`] that something in the file `root` may bind to
/// another value. Walks the tree at most once.
fn rebound_builtins(root: Node, src: &str) -> Vec<&'static str> {
    let mut names = ITERATES.to_vec();
    names.retain(|name| mentions(src, name));
    if names.is_empty() {
        return names;
    }
    let mut rebound = Vec::new();
    let wildcard = any_under(root, |n| {
        if n.kind() == "identifier" {
            let text = src.get(n.byte_range());
            let name = names.iter().find(|name| Some(**name) == text);
            rebound.extend(name.filter(|name| {
                !rebound.contains(*name)
                    && is_variable(n, src, name)
                    && !is_read(n, src)
                    && !is_annotation(n)
            }));
        }
        n.kind() == "wildcard_import"
    });
    if wildcard {
        names
    } else {
        rebound
    }
}

/// Whether `node` is the name of a type: `x: list`, `x: list[int]`.
fn is_annotation(node: Node) -> bool {
    !is_target(node)
        && node
            .parent()
            .is_some_and(|p| matches!(p.kind(), "type" | "generic_type"))
}

fn is_arithmetic(operator: &str) -> bool {
    matches!(operator, "+" | "-" | "*" | "/" | "//" | "%" | "**")
}

/// Whether a coroutine has the attribute `name`.
fn is_coroutine_member(name: &str) -> bool {
    matches!(name, "send" | "throw" | "close") || name.starts_with("cr_") || name.starts_with("__")
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// Whether `found` holds for `node` or a node under it.
fn any_under<'t>(node: Node<'t>, mut found: impl FnMut(Node<'t>) -> bool) -> bool {
    let mut c = node.walk();
    loop {
        if found(c.node()) {
            return true;
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return false;
            }
        }
    }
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
            | "parenthesized_expression"
            | "type" => at = parent,
            // `type(x).name = f` is read as a type alias, for the soft keyword
            // `type`, and `type(x).name: T = f` as one with a constraint.
            "constrained_type" if parent.named_child(0).is_some_and(|n| n.id() == at.id()) => {
                at = parent;
            }
            "assignment"
            | "augmented_assignment"
            | "for_statement"
            | "for_in_clause"
            | "type_alias_statement" => {
                return is_field(parent, "left", at);
            }
            "delete_statement" | "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// Whether a `function_definition` is a statement of the module itself.
fn top_level(def: Node) -> bool {
    let parent = match def.parent() {
        Some(p) if p.kind() == "decorated_definition" => p.parent(),
        p => p,
    };
    parent.is_some_and(|p| p.kind() == "module")
}

/// The module of the `from M import name` that `name`, a `dotted_name`, is
/// imported by without an alias, and that statement.
fn imported_from(name: Node) -> Option<(Node, Node)> {
    let statement = name
        .parent()
        .filter(|s| s.kind() == "import_from_statement")?;
    let module = statement.child_by_field_name("module_name")?;
    (module.id() != name.id()).then_some((module, statement))
}

/// A `from M import name as alias`.
struct Alias<'t> {
    /// The identifier after `as`.
    name: Node<'t>,
    module: Node<'t>,
    statement: Node<'t>,
}

/// The import that gives `name`, a `dotted_name`, an alias.
fn aliased_from(name: Node) -> Option<Alias> {
    let import = name
        .parent()
        .filter(|p| p.kind() == "aliased_import" && is_field(*p, "name", name))?;
    let statement = import
        .parent()
        .filter(|s| s.kind() == "import_from_statement")?;
    Some(Alias {
        name: import.child_by_field_name("alias")?,
        module: statement.child_by_field_name("module_name")?,
        statement,
    })
}

/// The calls of the function by its alias, which the identifier `alias` binds.
/// `None` if anything else in the file `root` may bind that name, or keep the
/// function under another one.
fn alias_calls<'t>(root: Node<'t>, src: &str, alias: Node) -> Option<Vec<Node<'t>>> {
    let name = src.get(alias.byte_range())?;
    let mut calls = Vec::new();
    let unsure = any_under(root, |n| {
        if !is_named(n, src, name) || n.id() == alias.id() {
            return false;
        }
        match n.parent() {
            Some(call) if call.kind() == "call" => {
                calls.push(call);
                false
            }
            Some(p) => !only_reads_function(p),
            None => true,
        }
    });
    (!unsure).then_some(calls)
}

/// Whether a function whose name is directly in `parent` is only handed on or
/// looked at there.
fn only_reads_function(parent: Node) -> bool {
    matches!(
        parent.kind(),
        "argument_list" | "keyword_argument" | "decorator" | "return_statement" | "attribute"
    )
}

/// The name `x` in the attribute `x.load`; `None` for anything longer.
fn receiver<'s>(attribute: Node, src: &'s str) -> Option<&'s str> {
    let object = attribute.child_by_field_name("object")?;
    (object.kind() == "identifier").then(|| src.get(object.byte_range()))?
}

/// The module that an `import M` or `import M as m` binds to the identifier
/// `node`, and that statement. `None` for the `a` of `import a.b`.
fn module_import(node: Node) -> Option<(Node, Node)> {
    let import = node.parent()?;
    let module = match import.kind() {
        "aliased_import" if is_field(import, "alias", node) => {
            import.child_by_field_name("name")?
        }
        "dotted_name" if import.named_child_count() == 1 => import,
        _ => return None,
    };
    let statement = import.parent().filter(|s| s.kind() == "import_statement")?;
    Some((module, statement))
}

/// Whether the identifier `node` is part of the name of a module or member in
/// an import that doesn't bind it: `from a import x`, `import a as m`.
fn only_names_module(node: Node) -> bool {
    let Some(name) = node.parent().filter(|p| p.kind() == "dotted_name") else {
        return false;
    };
    name.parent().is_some_and(|p| match p.kind() {
        "import_from_statement" => is_field(p, "module_name", name),
        "aliased_import" => is_field(p, "name", name),
        "relative_import" => true,
        _ => false,
    })
}

/// Whether `statement` is one of the module itself.
fn is_top_level(statement: Node) -> bool {
    statement.parent().is_some_and(|p| p.kind() == "module")
}

/// The module or function body where the import `statement` certainly binds
/// its names. `None` if it is in a class, or under an `if`, a `try` or the
/// like.
fn binding_scope(statement: Node) -> Option<Node> {
    let scope = statement.parent()?;
    let whole = scope.kind() == "module"
        || (scope.kind() == "block" && scope.parent()?.kind() == "function_definition");
    whole.then_some(scope)
}

/// Whether `call` is in a `try` or `with` statement that names the error a
/// coroutine raises when it is used as a value.
fn guarded(call: Node, src: &str) -> bool {
    std::iter::successors(call.parent(), |n| n.parent()).any(|n| {
        matches!(n.kind(), "try_statement" | "with_statement")
            && src.get(n.byte_range()).map_or(true, |t| {
                mentions(t, "TypeError") || mentions(t, "AttributeError")
            })
    })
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
        let peak = reparsed::peak_of(|| run(&files, &mut out));
        (out.len(), peak)
    }

    #[test]
    fn no_tree_is_read_unless_a_function_was_made_async() {
        const SYNC: &str = "def load():\n    return 1\n";
        const ASYNC: &str = "async def load():\n    return 1\n";
        const EDITED: &str = "def load():\n    return 2  # not async\n";
        const NEW: &str = "def load():\n    return 1\n\n\nasync def other():\n    return 1\n";
        const USE: &str = "from a import load\n\n\ndef use():\n    return load() + 1\n";
        const BY_MODULE: &str = "import a\n\n\ndef use():\n    return a.load() + 1\n";
        const BY_ALIAS: &str = "from a import load as l\n\n\ndef use():\n    return l() + 1\n";
        const UNPACKS: &str =
            "from a import load\n\n\ndef use():\n    x, y = load()\n    return x\n";
        let caller = ("b.py", ["", "", USE, USE]);
        let unpacks = ("b.py", ["", "", UNPACKS, UNPACKS]);
        let by_module = ("b.py", ["", "", BY_MODULE, BY_MODULE]);
        let by_alias = ("b.py", ["", "", BY_ALIAS, BY_ALIAS]);
        for a in [
            [SYNC, SYNC, SYNC, SYNC],
            [SYNC, EDITED, SYNC, EDITED],
            [SYNC, NEW, SYNC, NEW],
            [ASYNC, SYNC, ASYNC, SYNC],
            [SYNC, ASYNC, ASYNC, ASYNC],
        ] {
            for caller in [caller, by_module, by_alias, unpacks] {
                assert_eq!(run_without_trees([("a.py", a), caller]), (0, 0), "{a:?}");
            }
        }
        // A method not made async, and one the other side can't have called.
        const K: &str = "class S:\n    def load(self):\n        return 1\n";
        const K_ASYNC: &str = "class S:\n    async def load(self):\n        return 1\n";
        const K_NEW: &str = "class S:\n    def load(self):\n        return 1\n\n    \
            async def other(self):\n        return self.load()[0]\n";
        for a in [[K, K_NEW, K, K_NEW], [K, K_ASYNC, K, K_ASYNC]] {
            assert_eq!(run_without_trees([("a.py", a), caller]), (0, 0), "{a:?}");
        }
        // An instance: the method not made async, or no edit by the other side.
        const MAKES: &str =
            "from a import S\n\n\ndef use():\n    s = S()\n    return s.load()[0]\n";
        const NEW_S: &str = "from a import S\n\n\ndef use():\n    return S().load()[0]\n";
        const NEW_A_S: &str = "import a\n\n\ndef use():\n    return a.S().load()[0]\n";
        const MAKES_A_S: &str = "import a\n\n\ndef use():\n    s = a.S()\n    return s.load()[0]\n";
        for makes in [MAKES, NEW_S, NEW_A_S, MAKES_A_S] {
            for (a, b) in [
                ([K, K_NEW, K, K_NEW], ["", "", makes, makes]),
                ([K, K_ASYNC, K, K_ASYNC], [makes; 4]),
                ([K, K_ASYNC, K, K_ASYNC], ["", makes, "", makes]),
            ] {
                assert_eq!(run_without_trees([("a.py", a), ("b.py", b)]), (0, 0));
            }
            let by_instance = ("b.py", ["", "", makes, makes]);
            let made_async = ("a.py", [K, K_ASYNC, K, K_ASYNC]);
            let peak = makes.len().max(K_ASYNC.len());
            assert_eq!(run_without_trees([made_async, by_instance]), (1, peak));
        }
        for caller in [caller, by_module, by_alias, unpacks] {
            let (found, peak) = run_without_trees([("a.py", [SYNC, ASYNC, SYNC, ASYNC]), caller]);
            assert_eq!(found, 1);
            // One tree at a time, and the count above does see a parse.
            assert_eq!(peak, caller.1[MERGED].len());
        }
    }

    #[test]
    fn a_generator_is_read_one_tree_at_a_time() {
        const SYNC: &str = "def rows():\n    yield 1\n";
        const ASYNC: &str = "async def rows():\n    yield 1\n";
        const LIST: &str = "from a import rows\n\n\ndef use():\n    return list(rows())\n";
        const SORTED: &str = "from a import rows\n\n\ndef use():\n    return sorted(rows())\n";
        const EDITED: &str = "def rows():\n    yield 2  # not async\n";
        for text in [LIST, SORTED] {
            let caller = ("b.py", ["", "", text, text]);
            let (found, peak) = run_without_trees([("a.py", [SYNC, ASYNC, SYNC, ASYNC]), caller]);
            assert_eq!((found, peak), (1, text.len()));
            for a in [[SYNC, SYNC, SYNC, SYNC], [SYNC, EDITED, SYNC, EDITED]] {
                assert_eq!(run_without_trees([("a.py", a), caller]), (0, 0), "{a:?}");
            }
        }
    }
}
