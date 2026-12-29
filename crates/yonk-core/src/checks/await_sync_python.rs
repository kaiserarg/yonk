//! An `await` that one side adds to a call of a Python function the other side
//! turned from `async def` into a plain `def` (bead yonk-1lp83.221): the merge
//! then awaits the result itself, which raises a `TypeError`. The reverse of
//! [`async_python`](super::async_python). For a function that was an async
//! generator and is now a sync one, it is a new `async for` over the call.
//! `asyncio.run(load())`, `asyncio.create_task(load())` and
//! `asyncio.gather(load(), ..)` need an awaitable too, and count like an
//! `await` (bead yonk-1lp83.398).
//!
//! The function is called in the file that defines it, or in one that imports
//! it with `from M import load`, `from M import load as l`, `import M` or
//! `import M as m`. A method is called on an instance: `await k.load()` after
//! `k = K()` in the same function (bead yonk-1lp83.278), or `await self.load()`
//! in another method of the class (bead yonk-1lp83.338).
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is top-level, undecorated and defined once in every version,
//!   `async` in base and on the calling side, and sync on the other side and
//!   in the merge ([`is_async`]).
//! - The sync function certainly gives nothing awaitable ([`gives_plain`]):
//!   each `return` has a literal, a comparison, a container or no value. One
//!   that returns a call, a name or an attribute anywhere may be awaitable. A
//!   stub, a body that may never end normally ([`may_not_end`]) and a return
//!   type `NoReturn` or `Never` don't count either.
//! - A generator is one in all four versions, by a `yield` of its own
//!   ([`change`]). Only `async for` over it is reported, not `await`.
//! - The sync body has no `await`, `async for` or `async with` left: that is a
//!   syntax error, not this one.
//! - The call is awaited, or iterated over, right where it is, in the body of
//!   an `async def` ([`breaks`]). Elsewhere that is a syntax error, so its side
//!   was broken before the merge.
//! - Or the call is itself a positional argument of one of [`CONSUMERS`], where
//!   that worked before ([`consumer`]): `run` in a plain `def` or the module's
//!   own code, the other two in any `def`. The file imports `asyncio` once, as
//!   the module, and no file of the merge may replace it or one of the three
//!   ([`Target::asyncio_is_module`]).
//! - No `try` or `with` around it names the error ([`guarded`]), which for
//!   `asyncio.run` may also be a `ValueError`, and its file doesn't ask whether
//!   something is awaitable ([`ASKS`]).
//! - The name has no other meaning in the calling file or the defining one
//!   ([`Target::function_calls`]), and no file of the merge may replace the
//!   function at run time ([`REPLACES`], [`Target::may_be_replaced`]).
//! - The import is a statement of the module, or for `from M import load` of
//!   the body of the function the call is in, and can only mean the defining
//!   file ([`Target::reaches`]).
//! - The merge has more such uses than the side with the sync function alone,
//!   in the file and over all files, and more calls of the function: a use that
//!   only moved, or `asyncio.run(load())` rewritten as `await load()`, was
//!   broken before the merge ([`Uses::growth`]).
//!
//! All of this holds for a method `K.load` too, except that:
//!
//! - It is an undecorated `def` directly in the class `K`, a statement of the
//!   module without decorators and bases, whose name is bound once
//!   ([`plain_class`]). It is no generator.
//! - `K` is bound once in the calling file: by the class itself, or by a
//!   `from M import K` as above ([`Target::class_scope`]).
//! - `k` is bound once in the function the call is in, by a statement
//!   `k = K(..)` above the call ([`is_on_instance`]).
//! - Or the call is on the `self` of an undecorated method directly in `K`,
//!   whose first parameter is a plain `self` that it never binds again
//!   ([`is_on_self`]). That may be an instance of a subclass, where another
//!   base can come first: no file of the merge that names `K` has a class with
//!   two bases, or anything else that hides one ([`may_be_mixed_in`]).
//! - No other class in the merge defines a `load`, and nothing assigns to a
//!   `load`, a `K` or a `__class__` of anything ([`method_may_differ`]).
//! - No file of the merge names `K` or `load` along with a way to replace it
//!   or a mock ([`MOCKS`]), and the file of the class names none of
//!   [`SPECIAL`].
//!
//! Limits: not reported are a method called in another way (`K().load()`,
//! `k = a.K()`, `k: K = K()`, a `K` imported under another name, a `k` of the
//! module or of a function around this one, or one that is bound twice or used
//! in a way [`is_read`] doesn't know); `self.load()` in a decorated method, in
//! a function inside the method, in a method of a subclass, where the first
//! parameter has a type or another name, where `self` is used in a way
//! [`is_read`] doesn't know (`async with self`), or while a file that names
//! `K` has any class with two bases; a method that is a generator, or of a
//! class with bases or decorators, or whose name any other class in the merge
//! defines too; a result that is awaited later (`t = load()`, then `await t`)
//! or handed to anything else that awaits it (`ensure_future`, `wait_for`, a `TaskGroup`, `loop.run_until_complete`);
//! one handed to `asyncio.run`, `create_task` or `gather` as `*[load()]` or
//! `coro=load()`, in a lambda, a class body or the default of a parameter, by
//! `run` in an `async def` or by the other two in the module's own code (both
//! raise anyway), or after `from asyncio import run`, `import asyncio as aio`
//! or an `import asyncio` that is not a statement of the module;
//! `async with load()`; `anext(rows())`; a function that stopped being a generator or became one;
//! one with an `await` that the other side added to its body; one that returns
//! a variable or a call that is in fact plain; a module in a package
//! (`import pkg.a`, `from pkg import a`), and an alias or module imported
//! inside a function. Files the merge did not change are not seen, so neither
//! is a subclass there that has its own `load`; nor is a class with two bases
//! in a file that names only a subclass of `K`.
//!
//! Cost: no tree is read until the texts show a dropped `async` and a file the
//! other side changed that has the name, and `async` with `await` or `for` or
//! one of [`CONSUMERS`]; then one at a time. What `asyncio` means is looked up
//! only for a file that hands the call to one of those, once for each version.
//! For a method, that file must also have `K(`, or be the one of the class and
//! have more `self.load` than base ([`adds_self_call`]).
//!
//! The kind is [`FindingKind::ArityMismatch`], as in
//! [`async_python`](super::async_python).

use super::arity::py_module_paths;
use super::{
    mentions, node_field, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE,
    MERGED,
};
use crate::{EntityKind, Language};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Functions that raise when they are given something that can't be awaited.
const CONSUMERS: [&str; 3] = ["asyncio.run", "asyncio.create_task", "asyncio.gather"];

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

/// Functions that tell whether something can be awaited or iterated over: a
/// file that names one may be ready for both.
const ASKS: [&str; 5] = [
    "iscoroutinefunction",
    "iscoroutine",
    "isawaitable",
    "isasyncgenfunction",
    "isasyncgen",
];

/// Parts of a word that tell of a test double, which may stand in for a class.
const MOCKS: [&str; 4] = ["mock", "Mock", "monkeypatch", "create_autospec"];

/// Words of the file of a class that may change what making an instance or
/// looking up a method gives.
const SPECIAL: [&str; 5] = [
    "__new__",
    "__getattr__",
    "__getattribute__",
    "__setattr__",
    "locals",
];

/// Names of functions that usually never return.
const EXITS: [&str; 6] = ["exit", "_exit", "quit", "abort", "fail", "skip"];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, opaque, home, side, out);
        }
    }
}

/// Report new uses of the functions and methods of `files[home]` that `side`
/// made sync.
/// Reads no tree before the texts show both.
fn check_home(
    files: &[FileAnalysis],
    opaque: &[&str],
    home: usize,
    side: MergeSide,
    out: &mut Vec<Finding>,
) {
    let Some(f) = files.get(home) else {
        return;
    };
    let (x, y) = (side.version(), side.other().version());
    if f.lang != Language::Python
        || f.src[x] == f.src[BASE]
        || !f.src[BASE].contains("async")
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return;
    }
    for entity in f.entities[x].iter() {
        let full = entity.name.as_str();
        let (class, name) = match (entity.kind, full.split_once('.')) {
            (EntityKind::Function, None) => (None, full),
            // Python calls `__call__` and the like itself, and renames others.
            (EntityKind::Method, Some((class, name))) if !name.starts_with("__") => {
                (Some(class), name)
            }
            _ => continue,
        };
        if full.contains(['/', '#'])
            || name.contains('.')
            || is_async(f, x, full) != Some(false)
            || is_async(f, BASE, full) != Some(true)
            || is_async(f, y, full) != Some(true)
            || is_async(f, MERGED, full) != Some(false)
            || !files
                .iter()
                .enumerate()
                .any(|(i, c)| may_use(c, y, class, name, i == home))
            || match class {
                None => opaque.iter().any(|text| may_replace(text, name)),
                Some(class) => {
                    SPECIAL.iter().any(|word| mentions(f.src[MERGED], word))
                        || files
                            .iter()
                            .filter(|c| c.lang == Language::Python)
                            .map(|c| c.src[MERGED])
                            .chain(opaque.iter().copied())
                            .any(|text| may_stand_in(text, class, name))
                }
            }
        {
            continue;
        }
        let Some(kind) = change(f, x, y, full) else {
            continue;
        };
        if class.is_some() && kind != Kind::Plain {
            continue;
        }
        let on_self = class.is_some_and(|class| {
            adds_self_call(f, y, name) && !may_be_mixed_in(files, opaque, class)
        });
        let target = Target {
            files,
            opaque,
            home,
            full,
            class,
            name,
            kind,
            on_self,
        };
        let mut added = Vec::new();
        for (i, user) in files.iter().enumerate() {
            if !may_use(user, y, class, name, i == home) {
                continue;
            }
            if let Some(uses) = target.added(i, x, y) {
                added.push((user.path, uses));
            }
        }
        if added.is_empty()
            || target.adds_overall(x) != Some(true)
            // The defining file may bind the name again, which the two above
            // skip when the call is in another file.
            || target.uses(home, MERGED).is_none()
            || match class {
                None => target.may_be_replaced(),
                Some(class) => method_may_differ(files, home, class, name),
            }
        {
            continue;
        }
        for (path, uses) in added {
            out.push(finding(path, &target, side, uses));
        }
    }
}

/// Whether version `y` of `f` may add a use of the function `name`, or of the
/// method `name` of `class`, as far as the texts show. `home` tells whether `f`
/// defines it.
fn may_use(f: &FileAnalysis, y: usize, class: Option<&str>, name: &str, home: bool) -> bool {
    let merged = f.src[MERGED];
    if f.lang != Language::Python || f.src[y] == f.src[BASE] || !mentions(merged, name) {
        return false;
    }
    let syntax = |word| mentions(merged, "async") && mentions(merged, word);
    let consumed = || CONSUMERS.iter().any(|form| merged.contains(form));
    match class {
        None => syntax("await") || syntax("for") || consumed(),
        Some(class) => {
            (syntax("await") || consumed())
                && ((merged.contains(&format!("{class}(")) && merged.contains(&format!(".{name}")))
                    || (home && adds_self_call(f, y, name)))
        }
    }
}

/// Whether the text of version `y` of `f` has more `self.name` than base.
fn adds_self_call(f: &FileAnalysis, y: usize, name: &str) -> bool {
    let member = format!("self.{name}");
    let count = |src: &str| {
        src.match_indices(member.as_str())
            .filter(|(at, found)| {
                let next = src
                    .get(at + found.len()..)
                    .and_then(|rest| rest.chars().next());
                !next.is_some_and(|c| c.is_alphanumeric() || c == '_')
            })
            .count()
    };
    count(f.src[y]) > count(f.src[BASE])
}

/// What the function gives, before and after it lost its `async`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A coroutine, now certainly something that can't be awaited.
    Plain,
    /// An async generator, now a sync one.
    Generator,
}

/// What the function or method (`Class.name`) `name` of `f`, which version `x`
/// made sync, gives. `None` if that is unclear, not the same kind in every
/// version, or a syntax error.
/// Reads one tree at a time.
fn change(f: &FileAnalysis, x: usize, y: usize, name: &str) -> Option<Kind> {
    let mut kind = None;
    for v in [x, MERGED, BASE, y] {
        let sync = v == x || v == MERGED;
        let src = f.src[v];
        let tree = f.tree(v)?;
        let def = definition(tree.root_node(), src, name)?;
        let body = def.child_by_field_name("body")?;
        let mut yields = false;
        let invalid = any_under(body, |n| match n.kind() {
            "await" | "async" => sync && is_own(n, def),
            "yield" if n.is_named() && is_own(n, def) => {
                yields = true;
                let mut c = n.walk();
                let from = n.children(&mut c).any(|n| n.kind() == "from");
                from && !sync
            }
            _ => false,
        });
        let found = if yields { Kind::Generator } else { Kind::Plain };
        if invalid
            || kind.is_some_and(|kind| kind != found)
            || (sync && !yields && !gives_plain(def, src))
        {
            return None;
        }
        kind = Some(found);
    }
    kind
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

/// Whether calling the sync function `def`, which is no generator, certainly
/// returns, and only values that can't be awaited.
fn gives_plain(def: Node, src: &str) -> bool {
    let Some(body) = def.child_by_field_name("body") else {
        return false;
    };
    if def.child_by_field_name("return_type").is_some()
        && node_field(def, "return_type", src)
            .map_or(true, |t| mentions(t, "NoReturn") || mentions(t, "Never"))
    {
        return false;
    }
    let mut c = body.walk();
    let stub = body
        .named_children(&mut c)
        .filter(|n| !n.is_extra())
        .all(|statement| {
            statement.kind() == "expression_statement"
                && only_child(statement).is_some_and(|n| matches!(n.kind(), "string" | "ellipsis"))
        });
    !stub
        && !may_not_end(body, src)
        && !any_under(body, |n| {
            n.kind() == "return_statement" && is_own(n, def) && !returns_plain_value(n)
        })
}

/// Whether the last statement of `block` may keep it from ending normally: a
/// `raise`, a `while`, a call of one of [`EXITS`], or a compound statement with
/// such a block. An `if` without an `else` may be skipped.
fn may_not_end(block: Node, src: &str) -> bool {
    let mut c = block.walk();
    let last = block
        .named_children(&mut c)
        .filter(|n| !n.is_extra())
        .last();
    let Some(last) = last else {
        return false;
    };
    match last.kind() {
        "raise_statement" | "while_statement" => true,
        "expression_statement" => only_child(last)
            .filter(|n| n.kind() == "call")
            .and_then(|call| node_field(call, "function", src))
            .and_then(|callee| callee.rsplit('.').next())
            .is_some_and(|name| EXITS.contains(&name.trim())),
        "if_statement" => {
            let mut c = last.walk();
            let has_else = last
                .named_children(&mut c)
                .any(|n| n.kind() == "else_clause");
            has_else && any_block(last, src)
        }
        "try_statement" | "with_statement" | "match_statement" => any_block(last, src),
        _ => false,
    }
}

/// Whether a block of the compound `statement` [`may_not_end`].
fn any_block(statement: Node, src: &str) -> bool {
    let mut c = statement.walk();
    let found = statement.named_children(&mut c).any(|n| match n.kind() {
        // The body of a `match` is a block of `case`s.
        "block" if statement.kind() == "match_statement" => any_block(n, src),
        "block" => may_not_end(n, src),
        "elif_clause"
        | "else_clause"
        | "except_clause"
        | "except_group_clause"
        | "finally_clause"
        | "case_clause" => any_block(n, src),
        _ => false,
    });
    found
}

/// `uses` are the lines and forms ([`breaks`]) of the new uses.
fn finding(
    path: Option<&str>,
    target: &Target,
    side: MergeSide,
    uses: Vec<(usize, &'static str)>,
) -> Finding {
    let name = target.name;
    let mut lines = Vec::new();
    let mut forms = Vec::new();
    for (line, form) in uses {
        lines.push(line);
        if !forms.contains(&form) {
            forms.push(form);
        }
    }
    lines.dedup();
    let shown: Vec<String> = lines.iter().map(usize::to_string).collect();
    let place = match shown.split_last() {
        Some((last, before)) if !before.is_empty() => {
            format!("lines {} and {last}", before.join(", "))
        }
        _ => format!("line {}", shown.concat()),
    };
    let made = match (target.kind, target.class) {
        (Kind::Plain, Some(_)) => format!("`{}` a plain method", target.full),
        (Kind::Plain, None) => format!("`{name}` a plain function"),
        (Kind::Generator, _) => format!("the generator `{name}` sync"),
    };
    let added: Vec<String> = forms
        .into_iter()
        .map(|form| match (target.kind, target.class) {
            (Kind::Generator, _) => format!("`{form}` over `{name}()`"),
            (Kind::Plain, Some(class)) => format!("`{form}` of `{name}()` on a `{class}`"),
            (Kind::Plain, None) if form == "await" => format!("`await {name}()`"),
            (Kind::Plain, None) => format!("`{form}({name}())`"),
        })
        .collect();
    let added = added.join(" and ");
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} made {made}, but {} added {added} on {place}, where it raises",
            side.name(),
            side.other().name(),
        ),
    }
}

/// How `call`, which gives what `kind` says, is used in a way that only works
/// on what the `async def` gave, where the syntax allows that: `await`,
/// `async for` or one of [`CONSUMERS`].
fn breaks(call: Node, kind: Kind, src: &str) -> Option<&'static str> {
    let value = outside_parentheses(call);
    let parent = value.parent()?;
    let form = match kind {
        Kind::Plain if parent.kind() == "await" => "await",
        Kind::Plain => return consumer(call, src),
        Kind::Generator => {
            let iterates = matches!(parent.kind(), "for_statement" | "for_in_clause")
                && is_field(parent, "right", value)
                && has_async(parent);
            if !iterates {
                return None;
            }
            "async for"
        }
    };
    let scope = scope_of(call)?;
    (has_async(scope) && in_body(call, scope)).then_some(form)
}

/// Which of [`CONSUMERS`] `call` is itself a positional argument of, in a place
/// where that function accepts a coroutine. Whether `asyncio` is the module is
/// for [`Target::asyncio_is_module`] to tell.
fn consumer(call: Node, src: &str) -> Option<&'static str> {
    let value = outside_parentheses(call);
    let arguments = value.parent().filter(|p| p.kind() == "argument_list")?;
    let outer = arguments.parent().filter(|p| p.kind() == "call")?;
    let form = consumer_name(outer.child_by_field_name("function")?, src)?;
    if form != "asyncio.gather" {
        // They take one positional argument.
        let mut c = arguments.walk();
        let other = arguments
            .named_children(&mut c)
            .any(|n| n.id() != value.id() && !n.is_extra() && n.kind() != "keyword_argument");
        if other {
            return None;
        }
    }
    let works = match scope_of(call) {
        // Only `run` needs no running event loop, and allows none.
        None => form == "asyncio.run",
        Some(scope) => in_body(call, scope) && !(form == "asyncio.run" && has_async(scope)),
    };
    works.then_some(form)
}

/// Which of [`CONSUMERS`] the expression `node` spells.
fn consumer_name(node: Node, src: &str) -> Option<&'static str> {
    if node.kind() != "attribute" || receiver(node, src) != Some("asyncio") {
        return None;
    }
    let name = node_field(node, "attribute", src)?;
    CONSUMERS
        .into_iter()
        .find(|form| form.strip_prefix("asyncio.") == Some(name))
}

/// Whether `text` seems to assign to one of [`CONSUMERS`]: `asyncio.run = f`.
fn sets_consumer(text: &str) -> bool {
    CONSUMERS.iter().any(|form| {
        text.match_indices(form).any(|(at, found)| {
            text.get(at + found.len()..).is_some_and(|rest| {
                let rest = rest.trim_start();
                rest.starts_with('=') && !rest.starts_with("==")
            })
        })
    })
}

/// Whether `scope`, which `node` is in, is a function with `node` in its body,
/// not in the default of a parameter.
fn in_body(node: Node, scope: Node) -> bool {
    scope.kind() == "function_definition"
        && scope
            .child_by_field_name("body")
            .is_some_and(|body| body.start_byte() <= node.start_byte())
}

/// Whether a `def` or `for` has `async` in front.
fn has_async(node: Node) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == "async");
    found
}

/// A use of the function that raises after the merge.
struct Use<'s> {
    /// The line of the call, from 1.
    line: usize,
    /// How it is used ([`breaks`]).
    form: &'static str,
    /// The name of the function it is in, and the text of the line, which
    /// tell it from other uses in another version of the file.
    key: (&'s str, &'s str),
}

impl<'s> Use<'s> {
    fn of(node: Node, src: &'s str, form: &'static str) -> Use<'s> {
        let function = scope_of(node).and_then(|scope| node_field(scope, "name", src));
        let at = node.start_byte();
        let before = src.get(..at).and_then(|text| text.rfind('\n'));
        let text = src
            .get(before.map_or(0, |end| end + 1)..)
            .and_then(|rest| rest.lines().next());
        Use {
            line: node.start_position().row + 1,
            form,
            key: (
                function.unwrap_or_default(),
                text.unwrap_or_default().trim(),
            ),
        }
    }
}

/// The calls in one version of a file.
#[derive(Default)]
struct Uses<'s> {
    /// Those that certainly raise, in the order of the text.
    sure: Vec<Use<'s>>,
    /// All calls of the function, and of any member with its name. A use is
    /// not new when an edit only makes it certain, or awaits a call that was
    /// there, so a new one raises both numbers.
    calls: usize,
}

impl Uses<'_> {
    /// How many uses were added since `before`: 0 unless both numbers grew.
    fn growth(&self, before: &Uses) -> usize {
        let sure = self.sure.len().saturating_sub(before.sure.len());
        sure.min(self.calls.saturating_sub(before.calls))
    }
}

/// A function that `files[home]` defines, or a method of its class.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    /// The texts of files that can't be read.
    opaque: &'f [&'f str],
    home: usize,
    /// The name of the entity: `name`, or `class.name`.
    full: &'f str,
    class: Option<&'f str>,
    name: &'f str,
    kind: Kind,
    /// Whether `self.name()` in a method of the class certainly calls this one.
    on_self: bool,
}

impl<'a> Target<'_, 'a> {
    /// The lines and forms of the uses in the merged file `i` that version `y`
    /// added and version `x`, with the sync function, does not have. `None` if
    /// there are none or that is unknown.
    fn added(&self, i: usize, x: usize, y: usize) -> Option<Vec<(usize, &'static str)>> {
        let f = self.files.get(i)?;
        if f.src[y] == f.src[BASE] {
            return None;
        }
        let merged = self.uses(i, MERGED).filter(|u| !u.sure.is_empty())?;
        let before = self.uses(i, x)?;
        let count = merged.growth(&before);
        if count == 0 || self.uses(i, y)?.growth(&self.uses(i, BASE)?) == 0 {
            return None;
        }
        let new = new_lines(merged.sure, &before.sure, count);
        (!new.is_empty()).then_some(new)
    }

    /// Whether the merged files together have more such uses than version `x`:
    /// one that only moved to another file was already broken there. `None` if
    /// version `x` of a file can't be read with certainty.
    fn adds_overall(&self, x: usize) -> Option<bool> {
        let (mut before, mut after) = (Uses::default(), Uses::default());
        for (i, f) in self.files.iter().enumerate() {
            if f.src[MERGED] == f.src[x] {
                continue; // The same ones in both.
            }
            let uses = self.uses(i, x)?;
            before.sure.extend(uses.sure);
            before.calls += uses.calls;
            // Uses that may be broken don't count as new ones.
            let uses = self.uses(i, MERGED).unwrap_or_default();
            after.sure.extend(uses.sure);
            after.calls += uses.calls;
        }
        Some(after.growth(&before) > 0)
    }

    /// Whether a merged file may put something else in the function's place,
    /// as in `a.lock = fake`.
    fn may_be_replaced(&self) -> bool {
        self.files.iter().any(|f| {
            let src = f.src[MERGED];
            if f.lang != Language::Python || !mentions(src, self.name) {
                return false;
            }
            if !f.tree_ok(MERGED) || may_replace(src, self.name) {
                return true;
            }
            let Some(tree) = f.tree(MERGED) else {
                return true;
            };
            let mut replaced = false;
            walk(&tree, |n| {
                replaced |= n.kind() == "attribute"
                    && node_field(n, "attribute", src) == Some(self.name)
                    && replaces_member(n, src);
            });
            replaced
        })
    }

    /// The calls in version `v` of file `i`; `None` if the name may mean
    /// something else there.
    fn uses(&self, i: usize, v: usize) -> Option<Uses<'a>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if f.lang != Language::Python || !mentions(src, self.name) {
            return Some(Uses::default());
        }
        if !f.tree_ok(v) || may_replace(src, self.name) {
            return None;
        }
        let guards = ["TypeError", "AttributeError", "ValueError"]
            .iter()
            .any(|error| mentions(src, error));
        let asks = ASKS.iter().any(|word| mentions(src, word));
        let tree = f.tree(v)?;
        let calls = match self.class {
            Some(class) => self.method_calls(f, i, v, &tree, class),
            None => self.function_calls(f, i, v, &tree)?,
        };
        let mut uses = Uses {
            calls: calls.len(),
            ..Uses::default()
        };
        let mut is_module = None;
        for (call, certain) in calls {
            if !certain || asks {
                continue;
            }
            let Some(form) = breaks(call, self.kind, src) else {
                continue;
            };
            if guards && guarded(call, src, form) {
                continue;
            }
            // Otherwise the use is only uncertain: `calls` has it.
            if !CONSUMERS.contains(&form)
                || *is_module.get_or_insert_with(|| self.asyncio_is_module(tree.root_node(), src))
            {
                uses.sure.push(Use::of(call, src, form));
            }
        }
        Some(uses)
    }

    /// Whether `asyncio` certainly means the module of the standard library all
    /// over the file `src` with the root `root`, with its own [`CONSUMERS`]:
    /// the file binds the name once, by an `import asyncio` that is a statement
    /// of the module, and no merged file is a module of that name or may
    /// replace it or one of them.
    fn asyncio_is_module(&self, root: Node, src: &str) -> bool {
        let shadows = |path: &str| {
            ["asyncio.py", "asyncio/__init__.py"].iter().any(|name| {
                path.strip_suffix(name)
                    .is_some_and(|dir| dir.is_empty() || dir.ends_with('/'))
            })
        };
        let replaced = self
            .files
            .iter()
            .filter(|f| f.lang == Language::Python)
            .map(|f| f.src[MERGED])
            .chain(self.opaque.iter().copied())
            .chain([src])
            .any(|text| may_replace(text, "asyncio") || sets_consumer(text));
        if replaced || self.files.iter().filter_map(|f| f.path).any(shadows) {
            return false;
        }
        let mut import = None;
        let unsure = any_under(root, |n| match n.kind() {
            "wildcard_import" => true,
            "attribute" => is_target(n) && consumer_name(n, src).is_some(),
            "identifier" if is_variable(n, src, "asyncio") && !only_names_module(n) => {
                match module_import(n) {
                    Some(bound) => import.replace(bound).is_some(),
                    None => !is_read(n),
                }
            }
            _ => false,
        });
        !unsure
            && import.is_some_and(|(module, statement)| {
                src.get(module.byte_range()) == Some("asyncio") && is_top_level(statement)
            })
    }

    /// Every `x.load` in version `v` of `f`, which is file `i`, in the order of
    /// the text: the call if it is called, and whether it certainly reaches
    /// the method of `class`. The uncertain ones show that a use was perhaps
    /// broken before.
    fn method_calls<'t>(
        &self,
        f: &FileAnalysis,
        i: usize,
        v: usize,
        tree: &'t Tree,
        class: &str,
    ) -> Vec<(Node<'t>, bool)> {
        let src = f.src[v];
        let within = self.class_scope(f, i, v, tree.root_node(), class);
        let on_self = self.on_self && i == self.home;
        let mut known = Vec::new();
        let mut methods = Vec::new();
        let mut calls = Vec::new();
        walk(tree, |node| {
            if node.kind() != "attribute" || node_field(node, "attribute", src) != Some(self.name) {
                return;
            }
            let call = node
                .parent()
                .filter(|p| p.kind() == "call" && is_field(*p, "function", node));
            calls.push(match call {
                Some(call) => {
                    let certain = (on_self && is_on_self(call, node, src, class, &mut methods))
                        || within.as_ref().is_some_and(|within| {
                            is_on_instance(call, node, src, class, within, &mut known)
                        });
                    (call, certain)
                }
                None => (node, false),
            });
        });
        calls
    }

    /// The part of version `v` of `f`, which is file `i` and has the root
    /// `root`, where the name `class` certainly means the class: the file binds
    /// it once, by the class itself or an import of it. `None` if there is
    /// none.
    fn class_scope(
        &self,
        f: &FileAnalysis,
        i: usize,
        v: usize,
        root: Node,
        class: &str,
    ) -> Option<Range<usize>> {
        let src = f.src[v];
        if !mentions(src, class) {
            return None;
        }
        let mut bound = None;
        let unsure = any_under(root, |n| {
            n.kind() == "wildcard_import"
                || (is_variable(n, src, class)
                    && !is_read(n)
                    && !is_annotation(n)
                    && bound.replace(n).is_some())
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
                None => *rebound |= !is_read(n),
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

/// Whether `text` names the function and a way to replace it.
fn may_replace(text: &str, name: &str) -> bool {
    mentions(text, name) && REPLACES.iter().any(|word| mentions(text, word))
}

/// Whether `text` names the class or its method, and a way to replace it or a
/// mock.
fn may_stand_in(text: &str, class: &str, name: &str) -> bool {
    (mentions(text, class) || mentions(text, name))
        && (REPLACES.iter().any(|word| mentions(text, word))
            || MOCKS.iter().any(|part| text.contains(part)))
}

/// Whether calling the method `name` of an instance of `class`, which
/// `files[home]` defines, may reach something else after the merge: a method
/// of that name in any other class, or one put in its place or in that of the
/// class. [`may_stand_in`] has looked at the texts. Reads one tree at a time.
fn method_may_differ(files: &[FileAnalysis], home: usize, class: &str, name: &str) -> bool {
    files.iter().enumerate().any(|(i, f)| {
        let src = f.src[MERGED];
        let names = [name, class, "__class__"];
        if f.lang != Language::Python || !names.iter().any(|word| mentions(src, word)) {
            return false;
        }
        if !f.tree_ok(MERGED) || mentions(src, "__setattr__") {
            return true;
        }
        let Some(tree) = f.tree(MERGED) else {
            return true;
        };
        // The method itself is one name in a class body.
        let mut own = usize::from(i == home);
        any_under(tree.root_node(), |n| {
            if n.kind() == "attribute" {
                return node_field(n, "attribute", src).is_some_and(|a| names.contains(&a))
                    && is_target(n);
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

/// Whether the `self` of a method of `class` may be an instance of a subclass
/// that finds another method first, from a base the merge doesn't show: a file
/// that names the class can't be read, has a class with more than one base or
/// with bases that are computed, or changes how attributes are looked up.
/// [`method_may_differ`] finds the methods the merge shows. Reads one tree at
/// a time.
fn may_be_mixed_in(files: &[FileAnalysis], opaque: &[&str], class: &str) -> bool {
    opaque
        .iter()
        .any(|text| mentions(text, class) && mentions(text, "class"))
        || files.iter().any(|f| {
            let src = f.src[MERGED];
            if f.lang != Language::Python || !mentions(src, class) {
                return false;
            }
            if !f.tree_ok(MERGED) || mentions(src, "__getattribute__") {
                return true;
            }
            let Some(tree) = f.tree(MERGED) else {
                return true;
            };
            any_under(tree.root_node(), |n| {
                n.kind() == "class_definition"
                    && n.child_by_field_name("superclasses")
                        .is_some_and(|bases| may_mix(bases, src, class))
            })
        })
}

/// Whether the `bases` of a class are more than one, or may be: `*B`, or a
/// call that is given `class`.
fn may_mix(bases: Node, src: &str, class: &str) -> bool {
    let mut c = bases.walk();
    let mut count = 0;
    let unclear = bases.named_children(&mut c).any(|n| match n.kind() {
        "comment" | "keyword_argument" => false,
        "list_splat" => true,
        kind => {
            count += 1;
            count > 1
                || (kind == "call"
                    && src
                        .get(n.byte_range())
                        .map_or(true, |text| mentions(text, class)))
        }
    });
    unclear
}

/// Whether `call`, of the `attribute` `self.load`, is on the `self` of an
/// undecorated method directly in the top-level `class`, which never binds
/// that name again. `known` keeps that last answer for the methods searched so
/// far, by their ids, so that many calls don't search one again.
fn is_on_self(
    call: Node,
    attribute: Node,
    src: &str,
    class: &str,
    known: &mut Vec<(usize, bool)>,
) -> bool {
    if receiver(attribute, src) != Some("self") {
        return false;
    }
    let Some(method) = scope_of(call).filter(|scope| scope.kind() == "function_definition") else {
        return false;
    };
    // The parent of a decorated method is no `block`.
    let in_class = method
        .parent()
        .filter(|body| body.kind() == "block")
        .and_then(|body| body.parent())
        .is_some_and(|c| {
            c.kind() == "class_definition"
                && node_field(c, "name", src) == Some(class)
                && is_top_level(c)
        });
    if !in_class {
        return false;
    }
    let own = method
        .child_by_field_name("parameters")
        .and_then(only_child)
        .filter(|first| is_named(*first, src, "self"));
    let Some(own) = own else {
        return false;
    };
    let id = method.id();
    if let Some((_, keeps)) = known.iter().find(|(method, _)| *method == id) {
        return *keeps;
    }
    let keeps = !any_under(method, |n| {
        is_variable(n, src, "self") && n.id() != own.id() && !is_read(n)
    });
    known.push((id, keeps));
    keeps
}

/// What a function binds a variable to.
#[derive(Debug, Clone, Copy)]
enum Bound {
    /// Only an instance of the class, by a statement that ends here.
    Instance(usize),
    /// Nothing, something else, or more than one thing.
    Unsure,
}

/// Whether `call`, of the `attribute` `k.load`, is certainly on an instance of
/// `class`: the function it is in binds `k` exactly once, above the call, by a
/// statement `k = class(..)` that is `within` the part of the file where that
/// name means the class. `known` keeps what the functions searched so far, by
/// their ids, bind a name to, so that many calls don't search one again.
fn is_on_instance<'s>(
    call: Node,
    attribute: Node,
    src: &'s str,
    class: &str,
    within: &Range<usize>,
    known: &mut Vec<(usize, &'s str, Bound)>,
) -> bool {
    let Some(name) = receiver(attribute, src) else {
        return false;
    };
    let Some(scope) = scope_of(call).filter(|scope| scope.kind() == "function_definition") else {
        return false;
    };
    let id = scope.id();
    let bound = match known.iter().find(|k| k.0 == id && k.1 == name) {
        Some((.., bound)) => *bound,
        None => {
            let bound = bound_in(scope, src, name, class, within);
            known.push((id, name, bound));
            bound
        }
    };
    // The statement is in the body, so a call after it is too.
    matches!(bound, Bound::Instance(end) if call.start_byte() >= end)
}

/// What the function `scope` binds the variable `name` to. A `global`,
/// `nonlocal` or `:=` anywhere under it counts too.
fn bound_in(scope: Node, src: &str, name: &str, class: &str, within: &Range<usize>) -> Bound {
    let mut binding = None;
    let twice = any_under(scope, |n| {
        if !is_variable(n, src, name) || is_read(n) {
            return false;
        }
        let reaches_out = n.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "global_statement" | "nonlocal_statement" | "named_expression"
            )
        });
        (is_own(n, scope) || reaches_out) && binding.replace(n).is_some()
    });
    binding
        .filter(|_| !twice)
        .and_then(|binding| instance_statement(binding, src, class))
        .filter(|s| within.start <= s.start_byte() && s.end_byte() <= within.end)
        .map_or(Bound::Unsure, |s| Bound::Instance(s.end_byte()))
}

/// The statement `k = class(..)` that binds the identifier `variable`.
fn instance_statement<'t>(variable: Node<'t>, src: &str, class: &str) -> Option<Node<'t>> {
    let assignment = variable.parent().filter(|p| p.kind() == "assignment")?;
    let made = assignment
        .child_by_field_name("right")
        .filter(|right| right.kind() == "call")?
        .child_by_field_name("function")?;
    if !is_field(assignment, "left", variable)
        || assignment.child_by_field_name("type").is_some()
        || !is_named(made, src, class)
    {
        return None;
    }
    assignment
        .parent()
        .filter(|p| p.kind() == "expression_statement")
}

/// Whether the `return` `statement` has no value, or a literal (also a
/// negative number), a comparison or a container.
fn returns_plain_value(statement: Node) -> bool {
    let mut value = only_child(statement);
    while let Some(inner) = value.filter(|n| n.kind() == "parenthesized_expression") {
        value = only_child(inner);
        if value.is_none() {
            return false;
        }
    }
    value.map_or(true, |value| {
        let negative = value.kind() == "unary_operator"
            && value
                .child_by_field_name("argument")
                .is_some_and(|n| matches!(n.kind(), "integer" | "float"));
        negative
            || matches!(
                value.kind(),
                "integer"
                    | "float"
                    | "comparison_operator"
                    | "string"
                    | "concatenated_string"
                    | "true"
                    | "false"
                    | "none"
                    | "list"
                    | "tuple"
                    | "expression_list"
                    | "dictionary"
                    | "set"
                    | "list_comprehension"
                    | "set_comprehension"
                    | "dictionary_comprehension"
            )
    })
}

/// The first named child that is not a comment.
fn only_child(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let child = node.named_children(&mut c).find(|n| !n.is_extra());
    child
}

/// Whether a statement assigns to `attribute` or deletes it, and it may be the
/// function in its module: not `self.lock` or `cls.lock`.
fn replaces_member(attribute: Node, src: &str) -> bool {
    !matches!(node_field(attribute, "object", src), Some("self" | "cls")) && is_target(attribute)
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

/// The lines and forms of the first `count` of the `merged` uses that are not
/// among `before`, those of the version with the async function.
fn new_lines(merged: Vec<Use>, before: &[Use], count: usize) -> Vec<(usize, &'static str)> {
    let mut old: Vec<_> = before.iter().map(|u| u.key).collect();
    let mut new = merged;
    new.retain(|u| match old.iter().position(|key| *key == u.key) {
        Some(at) => {
            old.swap_remove(at);
            false
        }
        None => true,
    });
    new.iter().take(count).map(|u| (u.line, u.form)).collect()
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
fn is_read(node: Node) -> bool {
    !is_target(node)
        && node.parent().is_some_and(|p| {
            matches!(p.kind(), "for_statement" | "for_in_clause") && is_field(p, "right", node)
                || matches!(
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
        })
}

/// Whether `node` is the name of a type: `x: list`, `x: list[int]`.
fn is_annotation(node: Node) -> bool {
    !is_target(node)
        && node
            .parent()
            .is_some_and(|p| matches!(p.kind(), "type" | "generic_type"))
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

/// Whether `call`, used in `form`, is in a `try` or `with` statement that names
/// the error of that use of something else. `asyncio.run(1)` raises a
/// `ValueError` up to Python 3.13, and a `TypeError` in later versions.
fn guarded(call: Node, src: &str, form: &str) -> bool {
    std::iter::successors(call.parent(), |n| n.parent()).any(|n| {
        matches!(n.kind(), "try_statement" | "with_statement")
            && src.get(n.byte_range()).map_or(true, |t| {
                mentions(t, "TypeError")
                    || mentions(t, "AttributeError")
                    || (form == "asyncio.run" && mentions(t, "ValueError"))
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
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak)
    }

    #[test]
    fn no_tree_is_read_unless_a_function_lost_its_async() {
        const ASYNC: &str = "async def load():\n    return 1\n";
        const SYNC: &str = "def load():\n    return 1\n";
        const EDITED: &str = "async def load():\n    return 2  # not sync\n";
        const NEW: &str = "async def load():\n    return 1\n\n\ndef other():\n    return 1\n";
        const USE: &str = "import a\n\n\nasync def use():\n    return await a.load()\n";
        const CALL: &str = "import a\n\n\ndef use():\n    return a.load()\n";
        const OTHER: &str = "import a\n\n\nasync def use():\n    return await a.other()\n";
        let user = ("b.py", ["", "", USE, USE]);
        for a in [
            [ASYNC, ASYNC, ASYNC, ASYNC],
            [ASYNC, EDITED, ASYNC, EDITED],
            [ASYNC, NEW, ASYNC, NEW],
            [SYNC, ASYNC, SYNC, ASYNC],
            [ASYNC, SYNC, SYNC, SYNC],
        ] {
            assert_eq!(run_without_trees([("a.py", a), user]), (0, 0), "{a:?}");
        }
        let dropped = ("a.py", [ASYNC, SYNC, ASYNC, SYNC]);
        // No `await`, not of this name, or not in a file the other side changed.
        for b in [
            ["", "", CALL, CALL],
            ["", "", OTHER, OTHER],
            [USE; 4],
            ["", USE, "", USE],
        ] {
            assert_eq!(run_without_trees([dropped, ("b.py", b)]), (0, 0), "{b:?}");
        }
        // One tree at a time, and the count above does see a parse.
        assert_eq!(run_without_trees([dropped, user]), (1, USE.len()));
    }

    #[test]
    fn no_tree_is_read_unless_asyncio_is_given_a_call_that_lost_its_async() {
        const ASYNC: &str = "async def load():\n    return 1\n";
        const SYNC: &str = "def load():\n    return 1\n";
        const EDITED: &str = "async def load():\n    return 2  # not sync\n";
        const USE: &str =
            "import asyncio\nimport a\n\n\ndef use():\n    return asyncio.run(a.load())\n";
        const SLEEP: &str =
            "import asyncio\nimport a\n\n\ndef use():\n    return asyncio.sleep(a.load())\n";
        let user = ("b.py", ["", "", USE, USE]);
        for a in [[ASYNC; 4], [ASYNC, EDITED, ASYNC, EDITED]] {
            assert_eq!(run_without_trees([("a.py", a), user]), (0, 0), "{a:?}");
        }
        let dropped = ("a.py", [ASYNC, SYNC, ASYNC, SYNC]);
        for b in [["", "", SLEEP, SLEEP], [USE; 4], ["", USE, "", USE]] {
            assert_eq!(run_without_trees([dropped, ("b.py", b)]), (0, 0), "{b:?}");
        }
        assert_eq!(run_without_trees([dropped, user]), (1, USE.len()));
    }

    #[test]
    fn no_tree_is_read_unless_a_method_lost_its_async() {
        const ASYNC: &str = "class K:\n    async def load(self):\n        return 1\n";
        const SYNC: &str = "class K:\n    def load(self):\n        return 1\n";
        const EDITED: &str = "class K:\n    async def load(self):\n        return 2  # not sync\n";
        const USE: &str =
            "from a import K\n\n\nasync def use():\n    k = K()\n    return await k.load()\n";
        // No `await`, no `K(`, no `.load`, and a mock.
        const PLAIN: &str =
            "from a import K\n\n\nasync def use():\n    k = K()\n    return k.load()\n";
        const GIVEN: &str =
            "from a import K\n\n\nasync def use(k: K):\n    return await k.load()\n";
        const OTHER: &str =
            "from a import K\n\n\nasync def use(load):\n    k = K()\n    return await k.x()\n";
        const MOCK: &str =
            "from a import K\n\n\nasync def use(mocker):\n    k = K()\n    await k.load()\n";
        let user = ("b.py", ["", "", USE, USE]);
        for a in [[ASYNC; 4], [ASYNC, EDITED, ASYNC, EDITED]] {
            assert_eq!(run_without_trees([("a.py", a), user]), (0, 0), "{a:?}");
        }
        let dropped = ("a.py", [ASYNC, SYNC, ASYNC, SYNC]);
        for b in [
            ["", "", PLAIN, PLAIN],
            ["", "", GIVEN, GIVEN],
            ["", "", OTHER, OTHER],
            ["", "", MOCK, MOCK],
            [USE; 4],
            ["", USE, "", USE],
        ] {
            assert_eq!(run_without_trees([dropped, ("b.py", b)]), (0, 0), "{b:?}");
        }
        assert_eq!(run_without_trees([dropped, user]), (1, USE.len()));
    }

    #[test]
    fn no_tree_is_read_unless_a_method_lost_its_async_and_self_calls_it() {
        const ASYNC: &str = "class K:\n    async def load(self):\n        return 1\n";
        const SYNC: &str = "class K:\n    def load(self):\n        return 1\n";
        const USE: &str = "\n    async def total(self):\n        return await self.load()\n";
        const OTHER: &str = "\n    async def total(self):\n        return await self.loader()\n";
        let text = |parts: &[&str]| -> &'static str { parts.concat().leak() };
        let none = ("b.py", [""; 4]);
        let used = [ASYNC, SYNC, text(&[ASYNC, USE]), text(&[SYNC, USE])];
        for a in [
            // No new `self.load`, also when base has one.
            [ASYNC, SYNC, text(&[ASYNC, OTHER]), text(&[SYNC, OTHER])],
            [
                text(&[ASYNC, USE]),
                text(&[SYNC, USE]),
                text(&[ASYNC, USE, "\nx = 1\n"]),
                text(&[SYNC, USE, "\nx = 1\n"]),
            ],
            // Still async.
            [ASYNC, ASYNC, text(&[ASYNC, USE]), text(&[ASYNC, USE])],
            [
                ASYNC,
                text(&["x = 1\n", ASYNC]),
                text(&[ASYNC, USE]),
                text(&["x = 1\n", ASYNC, USE]),
            ],
        ] {
            assert_eq!(run_without_trees([("a.py", a), none]), (0, 0), "{a:?}");
        }
        let longest = used.iter().map(|src| src.len()).max().unwrap();
        let (found, peak) = run_without_trees([("a.py", used), none]);
        assert_eq!(found, 1);
        assert!(0 < peak && peak <= longest, "{peak}");
    }

    #[test]
    fn a_generator_is_read_one_tree_at_a_time() {
        const ASYNC: &str = "async def rows():\n    yield 1\n";
        const SYNC: &str = "def rows():\n    yield 1\n";
        const USE: &str =
            "from a import rows\n\n\nasync def use():\n    async for r in rows():\n        g(r)\n";
        let user = ("b.py", ["", "", USE, USE]);
        let (found, peak) = run_without_trees([("a.py", [ASYNC, SYNC, ASYNC, SYNC]), user]);
        assert_eq!((found, peak), (1, USE.len()));
    }
}
