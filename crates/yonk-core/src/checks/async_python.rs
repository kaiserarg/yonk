//! A call without `await` that one side adds to a Python function the other
//! side makes `async def` (bead yonk-957t5): the merge then uses a coroutine
//! as if it were the result. The call is in the file that defines the function
//! or in one that imports it with `from M import name`.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is top-level, undecorated, defined once, and sync in base
//!   and on the calling side. It has no `yield`: an async generator is not
//!   awaited.
//! - Its sync version doesn't seem to return an awaitable, which a call
//!   without `await` misused before the merge ([`may_return_awaitable`]).
//! - The result is used in a way no coroutine supports, right where the call
//!   is ([`is_broken`]): arithmetic, an attribute, an index, iteration, or a
//!   bare statement, which never runs the function. `await`, `return load()`,
//!   `g(load())`, `x = load()` and anything unknown are not on the list.
//! - The name has no other meaning in the calling file or the defining one,
//!   and neither may replace it at run time ([`REPLACES`]).
//! - The import is a statement of the module, or of the body of the function
//!   the call is in, and can only mean the defining file ([`Target::reaches`]).
//!   `from a import load` in `pkg/b.py` may also mean `pkg/a.py`, if `b.py`
//!   is run as a script.
//! - The merge has more such calls than the async side alone, over all files:
//!   a call that only moved to another file was broken before the merge.
//!
//! Limits: a result used through a variable, methods, aliases and calls
//! through a module (`a.load()`) are not reported. Files the merge did not
//! change are not seen.
//!
//! The kind is [`FindingKind::ArityMismatch`], as in
//! [`async_ecma`](super::async_ecma).

use super::arity::py_module_paths;
use super::{
    mentions, node_field, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::{EntityKind, Language};
use tree_sitter::Node;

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

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, out);
        }
    }
}

/// Report calls to the functions of `files[home]` that `side` made async.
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
        let name = entity.name.as_str();
        if entity.kind != EntityKind::Function
            || name.contains(['.', '/', '#'])
            || is_async(f, x, name) != Some(true)
            || is_async(f, BASE, name) != Some(false)
            || is_async(f, y, name) != Some(false)
            || is_async(f, MERGED, name) != Some(true)
        {
            continue;
        }
        let target = Target { files, home, name };
        if !target.is_coroutine() || target.broken_calls(home, MERGED).is_none() {
            continue;
        }
        let mut added = Vec::new();
        for (i, caller) in files.iter().enumerate() {
            if let Some(count) = target.added(i, x, y) {
                added.push((caller.path, count));
            }
        }
        if added.is_empty()
            || target.adds_overall(x) != Some(true)
            || may_return_awaitable(f, x, y, name)
        {
            continue;
        }
        for (path, count) in added {
            out.push(finding(path, name, side, count));
        }
    }
}

/// Whether version `v` of `f` defines the function `name` with `async def`,
/// read from its entity's text. `None` if it isn't defined exactly once, or
/// is decorated.
fn is_async(f: &FileAnalysis, v: usize, name: &str) -> Option<bool> {
    if f.defs[v].get(name) != Some(&1) {
        return None;
    }
    let entity = f.entities[v]
        .iter()
        .find(|e| e.kind == EntityKind::Function && e.name == name)?;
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

/// Whether the sync function `name` of version `y` may already return an
/// awaitable, so that a call without `await` was broken before version `x`
/// made it async. Its return type tells; without one, it does if it returns
/// the result of a function that `x` awaits there, unless `x` made that one
/// async too. True if a definition can't be found.
fn may_return_awaitable(f: &FileAnalysis, x: usize, y: usize, name: &str) -> bool {
    // The function, then those made async with it whose result it returns.
    let mut names = vec![name];
    // Indices into `names`, with another function whose result that returns.
    let mut returned: Vec<(usize, &str)> = Vec::new();
    let src = f.src[y];
    {
        let Some(tree) = f.tree(y) else {
            return true;
        };
        let mut at = 0;
        while let Some(&name) = names.get(at) {
            let Some(def) = top_level_def(tree.root_node(), src, name) else {
                return true;
            };
            if def.child_by_field_name("return_type").is_some() {
                let declared = node_field(def, "return_type", src);
                if declared.map_or(true, |t| AWAITABLE.iter().any(|word| mentions(t, word))) {
                    return true;
                }
            } else {
                any_under(def, |n| {
                    if let Some(callee) = callee_under(n, "return_statement", src) {
                        let made_async = is_async(f, y, callee) == Some(false)
                            && is_async(f, x, callee) == Some(true);
                        if !made_async {
                            returned.push((at, callee));
                        } else if !names.contains(&callee) {
                            names.push(callee);
                        }
                    }
                    false
                });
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
        top_level_def(tree.root_node(), src, name).map_or(true, |def| {
            any_under(def, |n| {
                callee_under(n, "await", src).is_some_and(|c| returned.contains(&(at, c)))
            })
        })
    })
}

/// The function that `node`, if it is of `kind`, calls to return or await the
/// result.
fn callee_under<'s>(node: Node, kind: &str, src: &'s str) -> Option<&'s str> {
    if node.kind() != kind {
        return None;
    }
    let mut value = node.named_child(0)?;
    while value.kind() == "parenthesized_expression" {
        value = value.named_child(0)?;
    }
    (value.kind() == "call").then(|| node_field(value, "function", src))?
}

/// The undecorated function `name` that is a statement of the module `root`.
fn top_level_def<'t>(root: Node<'t>, src: &str, name: &str) -> Option<Node<'t>> {
    let mut c = root.walk();
    let def = root
        .named_children(&mut c)
        .find(|n| n.kind() == "function_definition" && node_field(*n, "name", src) == Some(name));
    def
}

fn finding(path: Option<&str>, name: &str, side: MergeSide, count: usize) -> Finding {
    let calls = if count == 1 {
        "a call that uses its result".to_string()
    } else {
        format!("{count} calls that use their result")
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} made `{name}` async, but {} added {calls} without `await`",
            side.name(),
            side.other().name(),
        ),
    }
}

/// Function `name`, which `files[home]` defines.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
}

impl Target<'_, '_> {
    /// Whether calling the merged function gives a coroutine: it is certainly
    /// found, and has no `yield`, which would make it an async generator.
    fn is_coroutine(&self) -> bool {
        let Some(f) = self.files.get(self.home) else {
            return false;
        };
        let Some(tree) = f.tree(MERGED) else {
            return false;
        };
        let def = top_level_def(tree.root_node(), f.src[MERGED], self.name);
        def.is_some_and(|def| !any_under(def, |n| n.kind() == "yield"))
    }

    /// How many broken calls version `y` added to file `i` that version `x`,
    /// with the async function, does not have. `None` if none or unknown.
    fn added(&self, i: usize, x: usize, y: usize) -> Option<usize> {
        let merged = self.broken_calls(i, MERGED).filter(|&n| n > 0)?;
        let count = merged.checked_sub(self.broken_calls(i, x)?)?;
        (count > 0 && self.broken_calls(i, y)? > self.broken_calls(i, BASE)?).then_some(count)
    }

    /// Whether the merged files together have more broken calls than version
    /// `x`: a call that only moved to another file was already broken there.
    /// `None` if version `x` of a file can't be read with certainty.
    fn adds_overall(&self, x: usize) -> Option<bool> {
        let (mut before, mut after) = (0, 0);
        for (i, f) in self.files.iter().enumerate() {
            if f.src[MERGED] == f.src[x] {
                continue; // The same count in both.
            }
            before += self.broken_calls(i, x)?;
            // Calls that may be broken don't count as new ones.
            after += self.broken_calls(i, MERGED).unwrap_or(0);
        }
        Some(after > before)
    }

    /// Calls in version `v` of file `i` whose result is used as a plain value;
    /// `None` if the name may mean something else there.
    fn broken_calls(&self, i: usize, v: usize) -> Option<usize> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if f.lang != Language::Python || !mentions(src, self.name) {
            return Some(0);
        }
        if !f.tree_ok(v) || REPLACES.iter().any(|word| mentions(src, word)) {
            return None;
        }
        let tree = f.tree(v)?;
        let mut unsure = false;
        let mut defs = 0;
        let mut imports = Vec::new();
        let mut calls = Vec::new();
        walk(&tree, |node| {
            if node.kind() == "wildcard_import" {
                unsure = true;
            }
            if unsure
                || node.kind() != "identifier"
                || src.get(node.byte_range()) != Some(self.name)
            {
                return;
            }
            let Some(parent) = node.parent() else {
                unsure = true;
                return;
            };
            match parent.kind() {
                "call" => calls.push(parent),
                "argument_list" | "keyword_argument" | "decorator" | "return_statement" => {}
                // `m.load = ..` may replace the function.
                "attribute" => unsure = is_field(parent, "attribute", node) && is_target(parent),
                "function_definition" if top_level(parent) => defs += 1,
                "dotted_name" if parent.named_child_count() == 1 => match imported_from(parent) {
                    Some(import) => imports.push(import),
                    None => unsure = true,
                },
                _ => unsure = true,
            }
        });
        if unsure {
            return None;
        }
        match (defs, imports.as_slice()) {
            (1, []) if i == self.home => {}
            (1, []) => return Some(0), // Its own function of that name.
            (0, [(module, statement)]) if i != self.home => {
                if !self.reaches(f, v, *module)? {
                    return Some(0);
                }
                // Elsewhere the name is a builtin, or not defined.
                let scope = binding_scope(*statement)?.byte_range();
                calls.retain(|call| scope.contains(&call.start_byte()));
            }
            _ => return None,
        }
        let guards = ["TypeError", "AttributeError"]
            .iter()
            .any(|error| mentions(src, error));
        let broken = calls
            .into_iter()
            .filter(|&call| is_broken(call, src) && !(guards && guarded(call, src)))
            .count();
        Some(broken)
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

/// Whether the result of `call` is used in a way a coroutine doesn't support,
/// or thrown away without having run.
fn is_broken(call: Node, src: &str) -> bool {
    let mut node = call;
    let parent = loop {
        match node.parent() {
            Some(p) if p.kind() == "parenthesized_expression" => node = p,
            Some(p) => break p,
            None => return false,
        }
    };
    let operator = || node_field(parent, "operator", src).unwrap_or_default();
    match parent.kind() {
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
        "for_statement" | "for_in_clause" => {
            let mut c = parent.walk();
            let is_async = parent.children(&mut c).any(|n| n.kind() == "async");
            !is_async && is_field(parent, "right", node)
        }
        "expression_statement" => parent.named_child_count() == 1,
        _ => false,
    }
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
            | "parenthesized_expression" => at = parent,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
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
        let caller = ("b.py", ["", "", USE, USE]);
        for a in [
            [SYNC, SYNC, SYNC, SYNC],
            [SYNC, EDITED, SYNC, EDITED],
            [SYNC, NEW, SYNC, NEW],
            [ASYNC, SYNC, ASYNC, SYNC],
            [SYNC, ASYNC, ASYNC, ASYNC],
        ] {
            assert_eq!(run_without_trees([("a.py", a), caller]), (0, 0), "{a:?}");
        }
        let (found, peak) = run_without_trees([("a.py", [SYNC, ASYNC, SYNC, ASYNC]), caller]);
        assert_eq!(found, 1);
        // One tree at a time, and the count above does see a parse.
        assert_eq!(peak, USE.len());
    }
}
