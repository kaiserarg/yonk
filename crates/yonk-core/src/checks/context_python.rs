//! A `with` over a Python function that one side adds after the other side
//! made the function return no context manager of that kind, so the `with`
//! raises. The `with` is in the file that defines the function, in one that
//! imports it with `from M import lock`, or in one that calls it through its
//! module: `with M.lock():` after `import M`, or `with m.lock():` after
//! `import M as m` (bead yonk-1lp83.280). The other side either
//!
//! - dropped `@contextmanager` (bead yonk-1lp83.103), or
//! - changed `@contextmanager` to `@asynccontextmanager`, which `with lock():`
//!   can't enter, or the reverse, which `async with lock():` can't enter (bead
//!   yonk-1lp83.197).
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is top-level and defined once in every version. In base and
//!   on the side with the new `with`, its only decorator is the old one of
//!   `contextlib` ([`is_manager`]). On the other side and in the merge it has
//!   only the new one, or none and is not `async`. `asynccontextmanager` has
//!   to be on an `async def`, `contextmanager` on a plain one.
//! - A decorator used by its bare name is imported from `contextlib` by a
//!   statement of the module, and no import in the file gives that name
//!   another meaning ([`imports_from_contextlib`]).
//! - After a dropped decorator, the new body certainly returns something else
//!   ([`not_a_manager`]): it still has a `yield`, or each `return` is a
//!   literal, a container or missing. A stub, or a body that ends in a
//!   `raise`, doesn't count.
//! - The call is an item of a `with` of the old kind ([`is_with_item`]), and
//!   no `try` or `with` around it may expect the error ([`guarded`]). An
//!   `async with` has to be directly in an `async` function: elsewhere it is a
//!   syntax error, so its side was broken before the merge.
//! - The name has no other meaning in the file of the `with` or, once merged,
//!   in the defining one, wherever the `with` is: no second `def`, import,
//!   assignment, `global` or `del`, not even under an `if` or a `try`
//!   ([`Target::function_calls`]). No file of the merge may replace the
//!   function at run time ([`REPLACES`], [`Target::may_be_replaced`]).
//! - The import is a statement of the module, or of the body of the function
//!   the call is in, and can only mean the defining file ([`Target::reaches`]).
//! - The `a` of `a.lock()` is bound once in the whole file, by an `import` that
//!   is a statement of the module and can only mean the defining file. Any
//!   other use that may bind it, even as a parameter elsewhere, is a doubt
//!   ([`Target::modules`]). A package that only imports `lock` in its
//!   `__init__.py` is not the defining file.
//! - The merge has more such `with`s than the side without the decorator
//!   alone, in the file and over all files, and more calls of anything of that
//!   name: a `with` that only moved, lost its `try` or took the place of
//!   `cm = lock()` was broken before the merge ([`Uses::growth`]).
//!
//! Limits: not reported are `a.lock()` after `import pkg.a`, `from pkg import a`
//! or an `import a` inside a function, an `if` or a `try`, or in a file that
//! keeps `a.lock` in a variable. Neither are methods, aliases of the function,
//! names imported from a file that only imports them itself, a manager held in
//! a variable, functions with more decorators, `return`s of anything but a
//! literal or container, and `with (lock(), other):`, which is parsed as a
//! tuple. Neither are a dropped `@asynccontextmanager`, one on a plain `def`,
//! `enter_async_context(lock())` and `enter_context(lock())`, and a `with`
//! that takes the place of an `async with` or the reverse, as the number of
//! calls stays the same. Files the merge did not change are not seen.
//!
//! Cost: no tree is read until the texts show a dropped or changed decorator
//! and a changed file that has both the name and `with` (and `async`, if that
//! is the `with` to look for); then one at a time.
//!
//! The kind is [`FindingKind::ArityMismatch`], as in
//! [`async_python`](super::async_python).

use super::arity::py_module_paths;
use super::{
    mentions, node_field, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::{EntityKind, Language};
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

/// Errors whose name in a `try` or `with` means that the one a `with` raises
/// may be expected: which it is depends on the version of Python.
const CATCHES: [&str; 4] = ["TypeError", "AttributeError", "Exception", "BaseException"];

/// Context managers that expect an error.
const EXPECTS: [&str; 4] = ["raises", "assertRaises", "assertRaisesRegex", "suppress"];

/// The kind of context manager a decorator of `contextlib` makes.
#[derive(Clone, Copy, PartialEq)]
enum Manager {
    Sync,
    Async,
}

impl Manager {
    fn decorator(self) -> &'static str {
        match self {
            Manager::Sync => "contextmanager",
            Manager::Async => "asynccontextmanager",
        }
    }

    /// The statement that enters it.
    fn statement(self) -> &'static str {
        match self {
            Manager::Sync => "with",
            Manager::Async => "async with",
        }
    }

    fn other(self) -> Manager {
        match self {
            Manager::Sync => Manager::Async,
            Manager::Async => Manager::Sync,
        }
    }
}

/// What one side did to a function's decorator.
#[derive(Clone, Copy)]
struct Change {
    /// The kind of manager the function was.
    old: Manager,
    /// Whether it is now the other kind, not a plain function.
    swapped: bool,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, opaque, home, side, out);
        }
    }
}

/// Report new `with`s over the functions of `files[home]` that `side` took
/// `@contextmanager` from, or changed to the other kind of manager. Reads no
/// tree before the texts show both.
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
        // Also true of `asynccontextmanager`.
        || !f.src[BASE].contains("contextmanager")
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return;
    }
    for entity in f.entities[x].iter() {
        let name = entity.name.as_str();
        if entity.kind != EntityKind::Function
            || name.contains(['.', '/', '#'])
            || !f.defs.iter().all(|defs| defs.get(name) == Some(&1))
        {
            continue;
        }
        let Some(change) = decorator_change(f, x, name) else {
            continue;
        };
        let old = change.old;
        if !files.iter().any(|c| {
            c.lang == Language::Python
                && c.src[y] != c.src[BASE]
                && mentions(c.src[MERGED], name)
                && mentions(c.src[MERGED], "with")
                && (old == Manager::Sync || mentions(c.src[MERGED], "async"))
        }) || opaque.iter().any(|t| may_replace(t, name))
            || ![BASE, y].into_iter().all(|v| is_manager(f, v, name, old))
            || ![x, MERGED].into_iter().all(|v| {
                if change.swapped {
                    is_manager(f, v, name, old.other())
                } else {
                    lost_manager(f, v, name)
                }
            })
        {
            continue;
        }
        let target = Target {
            files,
            home,
            name,
            old,
        };
        let mut added = Vec::new();
        for (i, user) in files.iter().enumerate() {
            if let Some(lines) = target.added(i, x, y) {
                added.push((user.path, lines));
            }
        }
        if added.is_empty()
            || target.adds_overall(x) != Some(true)
            // The defining file may bind the name again, as in
            // `if FAST: lock = contextmanager(lock)`. The two above skip it
            // when the `with` is in another file.
            || target.uses(home, MERGED).is_none()
            || target.may_be_replaced()
        {
            continue;
        }
        for (path, lines) in added {
            out.push(finding(path, name, side, change, &lines));
        }
    }
}

/// What version `x` did to the decorator of the function `name`, as far as the
/// lines above it show. `None` if nothing this check looks for.
fn decorator_change(f: &FileAnalysis, x: usize, name: &str) -> Option<Change> {
    let old = if has_decorator_line(f, BASE, name, Manager::Sync)? {
        Manager::Sync
    } else {
        Manager::Async
    };
    let had = |kind| has_decorator_line(f, BASE, name, kind);
    if !had(old)? || had(old.other())? || has_decorator_line(f, x, name, old)? {
        return None;
    }
    let swapped = has_decorator_line(f, x, name, old.other())?;
    // A dropped `@asynccontextmanager` is not looked at.
    (swapped || old == Manager::Sync).then_some(Change { old, swapped })
}

/// Whether a line above the `def` of the function `name` in version `v` is a
/// decorator that names the one of `kind`. Read without a parse, so only a
/// hint. `None` if the function isn't found.
fn has_decorator_line(f: &FileAnalysis, v: usize, name: &str, kind: Manager) -> Option<bool> {
    let entity = f.entities[v]
        .iter()
        .find(|e| e.kind == EntityKind::Function && e.name == name)?;
    // The span starts with the comments above the function.
    let text = f.src[v].get(entity.span.clone())?;
    Some(
        text.lines()
            .map(str::trim_start)
            .take_while(|line| !line.starts_with("def ") && !line.starts_with("async "))
            .any(|line| line.starts_with('@') && mentions(line, kind.decorator())),
    )
}

/// Whether `text` names the function and a way to replace it.
fn may_replace(text: &str, name: &str) -> bool {
    mentions(text, name) && REPLACES.iter().any(|word| mentions(text, word))
}

/// Whether version `v` of `f` defines the top-level function `name` with
/// the decorator of `contextlib` for `kind` as its only one, and is `async` if
/// that needs it.
fn is_manager(f: &FileAnalysis, v: usize, name: &str, kind: Manager) -> bool {
    let src = f.src[v];
    let Some(tree) = f.tree(v) else {
        return false;
    };
    let Some((def, decorators)) = top_level_def(tree.root_node(), src, name) else {
        return false;
    };
    let [decorator] = decorators.as_slice() else {
        return false;
    };
    let text = only_child(*decorator).and_then(|n| src.get(n.byte_range()));
    let Some(text) = text else {
        return false;
    };
    let word = kind.decorator();
    let from_contextlib = if text == word {
        !f.defs[v].contains_key(word) && imports_from_contextlib(&tree, src, word)
    } else {
        text.strip_prefix("contextlib.") == Some(word)
            && f.import_texts(v).iter().any(|i| mentions(i, "contextlib"))
    };
    from_contextlib && is_async(def) == (kind == Manager::Async)
}

/// Whether a statement of the module imports `word` from `contextlib`, and no
/// import anywhere in the file binds that name to something else.
fn imports_from_contextlib(tree: &Tree, src: &str, word: &str) -> bool {
    let (mut found, mut unsure) = (false, false);
    walk(tree, |n| {
        if !matches!(n.kind(), "import_from_statement" | "import_statement") {
            return;
        }
        let mut c = n.walk();
        for name in n.children_by_field_name("name", &mut c) {
            let alias = name.kind() == "aliased_import";
            let bound = if alias {
                node_field(name, "alias", src)
            } else {
                src.get(name.byte_range())
            };
            if bound != Some(word) {
                continue;
            }
            if alias || node_field(n, "module_name", src) != Some("contextlib") {
                unsure = true;
            } else {
                found |= n.parent().is_some_and(|p| p.kind() == "module");
            }
        }
    });
    found && !unsure
}

/// Whether version `v` of `f` defines the top-level function `name` without
/// decorators, and calling it certainly gives no context manager.
fn lost_manager(f: &FileAnalysis, v: usize, name: &str) -> bool {
    f.tree(v).is_some_and(|tree| {
        top_level_def(tree.root_node(), f.src[v], name).is_some_and(|(def, decorators)| {
            decorators.is_empty() && !is_async(def) && not_a_manager(def)
        })
    })
}

/// The function `name` that is a statement of the module `root`, and its
/// decorators.
fn top_level_def<'t>(root: Node<'t>, src: &str, name: &str) -> Option<(Node<'t>, Vec<Node<'t>>)> {
    let mut c = root.walk();
    let found = root.named_children(&mut c).find_map(|statement| {
        let def = match statement.kind() {
            "decorated_definition" => statement.child_by_field_name("definition")?,
            _ => statement,
        };
        let is_it =
            def.kind() == "function_definition" && node_field(def, "name", src) == Some(name);
        is_it.then_some((statement, def))
    });
    let (statement, def) = found?;
    let mut c = statement.walk();
    let decorators = statement
        .named_children(&mut c)
        .filter(|n| n.kind() == "decorator")
        .collect();
    Some((def, decorators))
}

/// Whether a `def` or `with` has `async` in front.
fn is_async(statement: Node) -> bool {
    let mut c = statement.walk();
    let found = statement.children(&mut c).any(|n| n.kind() == "async");
    found
}

/// Whether calling the undecorated, sync function `def` certainly gives no
/// context manager: it is a generator, or returns only plain values.
fn not_a_manager(def: Node) -> bool {
    let Some(body) = def.child_by_field_name("body") else {
        return false;
    };
    let mut plain = true;
    let mut c = body.walk();
    'nodes: loop {
        let node = c.node();
        let inner = match node.kind() {
            "yield" => return true, // Whatever it returns.
            "function_definition" | "class_definition" | "lambda" => false,
            "return_statement" => {
                plain &= returns_plain_value(node);
                true // A `yield` may be in there.
            }
            _ => true,
        };
        if inner && c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'nodes;
            }
        }
    }
    let mut c = body.walk();
    let mut last = None;
    let mut stub = true;
    for statement in body.named_children(&mut c).filter(|n| !n.is_extra()) {
        stub &= statement.kind() == "expression_statement"
            && only_child(statement).is_some_and(|n| matches!(n.kind(), "string" | "ellipsis"));
        last = Some(statement.kind());
    }
    plain && !stub && last != Some("raise_statement")
}

/// Whether the `return` `statement` has no value, or a literal or container.
fn returns_plain_value(statement: Node) -> bool {
    let mut value = only_child(statement);
    while let Some(inner) = value.filter(|n| n.kind() == "parenthesized_expression") {
        value = only_child(inner);
        if value.is_none() {
            return false;
        }
    }
    value.map_or(true, |value| {
        matches!(
            value.kind(),
            "integer"
                | "float"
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

fn finding(
    path: Option<&str>,
    name: &str,
    side: MergeSide,
    change: Change,
    lines: &[usize],
) -> Finding {
    let shown: Vec<String> = lines.iter().map(usize::to_string).collect();
    let place = match shown.split_last() {
        Some((last, [])) => format!("line {last}"),
        Some((last, before)) => format!("lines {} and {last}", before.join(", ")),
        None => String::new(),
    };
    let (old, new) = (change.old.decorator(), change.old.other().decorator());
    let changed = if change.swapped {
        format!("changed `{name}` from `@{old}` to `@{new}`")
    } else {
        format!("dropped `@{old}` from `{name}`")
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} {changed}, but {} added `{} {name}()` on {place}, where it raises",
            side.name(),
            side.other().name(),
            change.old.statement(),
        ),
    }
}

/// A call of the function that is an item of a `with` of the old kind.
struct Use {
    /// Its line, from 1.
    line: usize,
    /// The functions and classes around it, and its text.
    key: String,
}

/// The calls in one version of a file.
#[derive(Default)]
struct Uses {
    /// Those that certainly run the function as an item of a `with` of the old
    /// kind, and whose error nothing may expect, in the order of the text.
    sure: Vec<Use>,
    /// All calls of anything with the name. A `with` is not new when an edit
    /// only makes it certain or changes its kind, so a new one raises both
    /// numbers.
    calls: usize,
}

impl Uses {
    /// How many `with`s were added since `before`: 0 unless both numbers grew.
    fn growth(&self, before: &Uses) -> usize {
        let sure = self.sure.len().saturating_sub(before.sure.len());
        sure.min(self.calls.saturating_sub(before.calls))
    }

    fn count(&self, key: &str) -> usize {
        self.sure.iter().filter(|u| u.key == key).count()
    }
}

/// Names of a file that mean the defining file as a module.
#[derive(Default)]
struct Modules<'s> {
    /// Those that do all over the file: bound once, by an `import` that is a
    /// statement of the module.
    certain: Vec<&'s str>,
    /// Those that an `import` anywhere may give that meaning.
    possible: Vec<&'s str>,
}

/// The function `name` that `files[home]` defines.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// The kind of manager it was: what the `with`s to look for enter.
    old: Manager,
}

impl Target<'_, '_> {
    /// The lines of the `with`s in the merged file `i` that version `y` added
    /// and version `x`, without the old decorator, does not have. `None` if
    /// there are none or that is unknown.
    fn added(&self, i: usize, x: usize, y: usize) -> Option<Vec<usize>> {
        let f = self.files.get(i)?;
        if f.src[y] == f.src[BASE] {
            return None;
        }
        let merged = self.uses(i, MERGED).filter(|u| !u.sure.is_empty())?;
        let old = self.uses(i, x)?;
        if merged.growth(&old) == 0 {
            return None;
        }
        let (base, new) = (self.uses(i, BASE)?, self.uses(i, y)?);
        if new.growth(&base) == 0 {
            return None;
        }
        let mut lines = Vec::new();
        for (at, found) in merged.sure.iter().enumerate() {
            let key = found.key.as_str();
            // Of equal ones, the later ones count as new.
            let earlier = merged.sure.iter().take(at).filter(|u| u.key == key).count();
            if earlier >= old.count(key) && new.count(key) > base.count(key) {
                lines.push(found.line);
            }
        }
        lines.dedup();
        (!lines.is_empty()).then_some(lines)
    }

    /// Whether the merged files together have more such `with`s than version
    /// `x`: one that only moved to another file was already broken there.
    /// `None` if version `x` of a file can't be read with certainty.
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
    fn uses(&self, i: usize, v: usize) -> Option<Uses> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if f.lang != Language::Python || !mentions(src, self.name) {
            return Some(Uses::default());
        }
        if !f.tree_ok(v) || may_replace(src, self.name) {
            return None;
        }
        let tree = f.tree(v)?;
        let mut uses = Uses::default();
        for call in self.function_calls(f, i, v, &tree)? {
            if is_with_item(call, self.old) && !guarded(call, src) {
                uses.sure.push(Use {
                    line: call.start_position().row + 1,
                    key: key(call, src)?,
                });
            }
        }
        walk(&tree, |node| {
            if node.kind() != "call" {
                return;
            }
            let called = node.child_by_field_name("function").and_then(|callee| {
                if callee.kind() == "attribute" {
                    node_field(callee, "attribute", src)
                } else {
                    src.get(callee.byte_range())
                }
            });
            uses.calls += usize::from(called == Some(self.name));
        });
        Some(uses)
    }

    /// The calls in version `v` of `f`, which is file `i`, that certainly
    /// reach the function; `None` if its name may mean something else there.
    fn function_calls<'t>(
        &self,
        f: &FileAnalysis,
        i: usize,
        v: usize,
        tree: &'t Tree,
    ) -> Option<Vec<Node<'t>>> {
        let src = f.src[v];
        let mut unsure = false;
        let mut defs = 0;
        let mut imports = Vec::new();
        let mut calls = Vec::new();
        // Calls of an `x.lock`, and each `x.lock` that something may keep.
        let mut members = Vec::new();
        let mut loose = Vec::new();
        walk(tree, |node| {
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
                "call" if is_field(parent, "function", node) => calls.push(parent),
                "argument_list" | "keyword_argument" | "decorator" | "return_statement" => {}
                "attribute" if is_field(parent, "attribute", node) => {
                    unsure = replaces_member(parent, src);
                    match parent.parent() {
                        Some(call) if call.kind() == "call" => members.push((parent, call)),
                        Some(p) if only_reads_function(p) => {}
                        _ => loose.push(parent),
                    }
                }
                "attribute" => {}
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
            (1, []) => calls.clear(), // Its own function of that name.
            (0, []) if calls.is_empty() => {}
            (0, [(module, statement)]) if i != self.home => {
                if self.reaches(f, v, *module)? {
                    // Elsewhere the name is a builtin, or not defined.
                    let scope = binding_scope(*statement)?.byte_range();
                    calls.retain(|call| scope.contains(&call.start_byte()));
                } else {
                    calls.clear();
                }
            }
            _ => return None,
        }
        if i != self.home && !(members.is_empty() && loose.is_empty()) {
            let attributes = members.iter().map(|(attribute, _)| attribute).chain(&loose);
            let names = attributes.filter_map(|a| receiver(*a, src)).collect();
            let modules = self.modules(f, v, tree, names);
            let is_in = |names: &[&str], attribute| {
                receiver(attribute, src).is_some_and(|name| names.contains(&name))
            };
            // `f = a.lock` and `with f():` may have been broken before.
            if loose.iter().any(|a| is_in(&modules.possible, *a)) {
                return None;
            }
            members.retain(|(attribute, _)| is_in(&modules.certain, *attribute));
            calls.extend(members.into_iter().map(|(_, call)| call));
            calls.sort_by_key(Node::start_byte);
        }
        Some(calls)
    }

    /// Which of `names` mean the defining file as a module in version `v` of
    /// `f`.
    fn modules<'s>(
        &self,
        f: &FileAnalysis,
        v: usize,
        tree: &Tree,
        mut names: Vec<&'s str>,
    ) -> Modules<'s> {
        let src = f.src[v];
        names.sort_unstable();
        names.dedup();
        // The modules each name is imported as, and whether anything else may
        // bind it.
        let mut found: Vec<_> = names
            .into_iter()
            .map(|name| (name, Vec::new(), false))
            .collect();
        walk(tree, |n| {
            if n.kind() != "identifier" {
                return;
            }
            let text = src.get(n.byte_range());
            let Some((_, imports, rebound)) = found.iter_mut().find(|(s, ..)| Some(*s) == text)
            else {
                return;
            };
            if !is_variable(n) || only_names_module(n) {
                return;
            }
            match module_import(n) {
                Some(import) => imports.push(import),
                None => *rebound |= !is_read(n),
            }
        });
        let mut modules = Modules::default();
        for (name, imports, rebound) in found {
            let reaches = |module| self.reaches(f, v, module);
            if let ([(module, statement)], false) = (imports.as_slice(), rebound) {
                // A package may bind the name of its module again.
                if module.named_child_count() == 1
                    && statement.parent().is_some_and(|p| p.kind() == "module")
                    && reaches(*module) == Some(true)
                {
                    modules.certain.push(name);
                }
            }
            if imports.iter().any(|(m, _)| reaches(*m) != Some(false)) {
                modules.possible.push(name);
            }
        }
        modules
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

/// The names of the functions and classes around `call`, and its text.
fn key(call: Node, src: &str) -> Option<String> {
    let mut key = src.get(call.byte_range())?.to_string();
    for n in std::iter::successors(call.parent(), |n| n.parent()) {
        if matches!(n.kind(), "function_definition" | "class_definition") {
            key.push('\n');
            key.push_str(node_field(n, "name", src)?);
        }
    }
    Some(key)
}

/// Whether `call` is what an item of a `with` that enters a manager of `kind`
/// enters. An `async with` counts only where it is allowed.
fn is_with_item(call: Node, kind: Manager) -> bool {
    let mut at = call;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "parenthesized_expression" => at = parent,
            // Not the alias.
            "as_pattern" if only_child(parent).is_some_and(|n| n.id() == at.id()) => at = parent,
            "with_item" => {
                return std::iter::successors(parent.parent(), |n| n.parent())
                    .find(|n| n.kind() == "with_statement")
                    .is_some_and(|with| match kind {
                        Manager::Sync => !is_async(with),
                        Manager::Async => is_async(with) && in_async_function(with),
                    });
            }
            _ => return false,
        }
    }
    false
}

/// Whether the closest function or class around `node` is an `async` function.
fn in_async_function(node: Node) -> bool {
    std::iter::successors(node.parent(), |n| n.parent())
        .find(|n| matches!(n.kind(), "function_definition" | "class_definition"))
        .is_some_and(|n| n.kind() == "function_definition" && is_async(n))
}

/// Whether a `try` or `with` around `call` may expect the error that a `with`
/// over something else than a context manager raises.
fn guarded(call: Node, src: &str) -> bool {
    let names = |node: Node, words: &[&str]| {
        src.get(node.byte_range())
            .map_or(true, |text| words.iter().any(|word| mentions(text, word)))
    };
    std::iter::successors(call.parent(), |n| n.parent()).any(|n| {
        let mut c = n.walk();
        match n.kind() {
            "try_statement" => {
                names(n, &CATCHES)
                    || n.named_children(&mut c).any(|clause| {
                        clause.kind() == "except_clause"
                            && only_child(clause).map_or(true, |first| first.kind() == "block")
                    })
            }
            "with_statement" => n
                .named_children(&mut c)
                .filter(|clause| clause.kind() == "with_clause")
                .any(|clause| names(clause, &CATCHES) || names(clause, &EXPECTS)),
            _ => false,
        }
    })
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// Whether a statement assigns to `attribute` or deletes it, and it may be the
/// function in its module: not `self.lock` or `cls.lock`.
fn replaces_member(attribute: Node, src: &str) -> bool {
    !matches!(node_field(attribute, "object", src), Some("self" | "cls")) && is_target(attribute)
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

/// Whether a function whose name is directly in `parent` is only handed on or
/// looked at there.
fn only_reads_function(parent: Node) -> bool {
    matches!(
        parent.kind(),
        "argument_list" | "keyword_argument" | "decorator" | "return_statement" | "attribute"
    )
}

/// The name `x` in the attribute `x.lock`; `None` for anything longer.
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

/// Whether the identifier `node` is a variable, not an attribute of something
/// or the name of an argument.
fn is_variable(node: Node) -> bool {
    !node.parent().is_some_and(|p| match p.kind() {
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
        })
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
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), peak)
    }

    #[test]
    fn no_tree_is_read_unless_a_decorator_was_dropped_or_changed() {
        const MANAGER: &str = "from contextlib import contextmanager\n\n\
            # A lock.\n@contextmanager\ndef lock():\n    yield 1\n";
        const EDITED: &str = "from contextlib import contextmanager\n\n\
            # A lock.\n@contextmanager\ndef lock():\n    yield 2\n";
        const PLAIN: &str = "from contextlib import contextmanager\n\n\
            # Not a @contextmanager.\ndef lock():\n    return 1\n";
        const USE: &str = "from a import lock\n\n\ndef use():\n    with lock():\n        pass\n";
        const CALL: &str = "from a import lock\n\n\ndef use():\n    return lock()\n";
        let user = ("b.py", ["", "", USE, USE]);
        for a in [
            [MANAGER, MANAGER, MANAGER, MANAGER],
            [MANAGER, EDITED, MANAGER, EDITED],
            [PLAIN, MANAGER, PLAIN, MANAGER],
            [PLAIN, EDITED, PLAIN, EDITED],
        ] {
            assert_eq!(run_without_trees([("a.py", a), user]), (0, 0), "{a:?}");
        }
        let dropped = ("a.py", [MANAGER, PLAIN, MANAGER, PLAIN]);
        // No `with`, or none in a file the other side changed.
        for user in [["", "", CALL, CALL], [USE, USE, USE, USE]] {
            assert_eq!(run_without_trees([dropped, ("b.py", user)]), (0, 0));
        }
        let (found, peak) = run_without_trees([dropped, user]);
        assert_eq!(found, 1);
        // One tree at a time, and the count above does see a parse.
        assert_eq!(peak, MANAGER.len().max(PLAIN.len()).max(USE.len()));

        const MODULE: &str = "import a\n\n\ndef use():\n    with a.lock():\n        pass\n";
        let user = ("b.py", ["", "", MODULE, MODULE]);
        for a in [
            [MANAGER, MANAGER, MANAGER, MANAGER],
            [MANAGER, EDITED, MANAGER, EDITED],
        ] {
            assert_eq!(run_without_trees([("a.py", a), user]), (0, 0), "{a:?}");
        }
        let (found, peak) = run_without_trees([dropped, user]);
        assert_eq!(found, 1);
        assert_eq!(peak, MANAGER.len().max(PLAIN.len()).max(MODULE.len()));
        let user = ("b.py", ["", "", USE, USE]);

        const ASYNC: &str = "from contextlib import asynccontextmanager\n\n\
            # A lock.\n@asynccontextmanager\nasync def lock():\n    yield 1\n";
        const ASYNC_EDITED: &str = "from contextlib import asynccontextmanager\n\n\
            # A lock.\n@asynccontextmanager\nasync def lock():\n    yield 2\n";
        for a in [
            [ASYNC, ASYNC, ASYNC, ASYNC],
            [ASYNC, ASYNC_EDITED, ASYNC, ASYNC_EDITED],
            // Dropped, which is not looked at.
            [ASYNC, PLAIN, ASYNC, PLAIN],
            // The changed file has no `async with`.
            [ASYNC, MANAGER, ASYNC, MANAGER],
        ] {
            assert_eq!(run_without_trees([("a.py", a), user]), (0, 0), "{a:?}");
        }
        let changed = ("a.py", [MANAGER, ASYNC, MANAGER, ASYNC]);
        for user in [["", "", CALL, CALL], [USE, USE, USE, USE]] {
            assert_eq!(run_without_trees([changed, ("b.py", user)]), (0, 0));
        }
        let (found, peak) = run_without_trees([changed, user]);
        assert_eq!(found, 1);
        assert_eq!(peak, MANAGER.len().max(ASYNC.len()).max(USE.len()));
    }
}
