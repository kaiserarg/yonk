//! Part of check 1, [`FindingKind::BrokenReference`]: one side moves a method
//! out of its Python class to a function of the same module, the other adds a
//! call of the method (`K().run(1)`, `K.run(K(), 1)` or `k = K(); k.run(1)`).
//! Git merges this cleanly, but the call raises an `AttributeError`. The
//! name-only check says nothing, as `run` is still defined.
//!
//! # What counts
//!
//! The method and the new function have the same name and are in the same file,
//! the *home*. The call is in the home or in another Python file of the merge
//! that has one top-level `from M import K`, where only the home can be `M`.
//! It is reported when the side that moved the method has no such call and the
//! other side has more of them than base.
//!
//! A call on a variable counts when the variable is a local of the function the
//! call is in, assigned once, before the call, from `K(..)`, and is otherwise
//! used only as `k.name`. Such a call is also reported when it is an old one and
//! only the assignment is new: base and the side that moved the method have the
//! same call in the same function, which does not name the class there. The
//! message then says that the assignment was added.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a class that is decorated, generic, nested or defined twice, that has any
//!   base but `object` or a metaclass, that has `__getattr__`,
//!   `__getattribute__` or `__new__`, or a statement in its body that may bind
//!   names unseen;
//! - a file that may bind the class's name in another way, has a star import,
//!   or passes the class to a function that may change it;
//! - a call in a `try`, a lambda, or a `with` that expects an exception;
//! - a merge that mentions `setattr`, `__dict__` or the like, or that uses the
//!   method's name as a string or as an attribute without calling it, in a file
//!   that also names the class.
//!
//! # Limits
//!
//! Not seen: a method moved to another file, a class imported with an alias or
//! through its module (`a.K`), and files the merge did not change. Nor a call on
//! a variable of the module, on one that a nested function uses, or on one that
//! is passed on, returned or given another name. Nor an old call whose variable
//! became an instance in a function that was renamed or named the class before.
//!
//! # Cost
//!
//! No tree is read, and so none is parsed again, until the entities show such a
//! move and the text of a file the other side changed names both the class and
//! the method.

use super::arity::py_module_paths;
use super::{count, mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED};
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::collections::HashMap;
use tree_sitter::Node;

/// Names that may add an attribute to a class or bind a name unseen.
const DYNAMIC: &[&str] = &[
    "setattr",
    "__setattr__",
    "__dict__",
    "__class__",
    "vars",
    "exec",
    "eval",
    "locals",
    "globals",
];

/// The longest call a message quotes, in characters.
const MAX_QUOTE: usize = 60;

/// A method, by the names of its class and itself.
type Method<'e> = (&'e str, &'e str);

/// A call of the method.
#[derive(PartialEq)]
struct Call {
    /// The call, with single spaces.
    text: String,
    /// The variable it is on, if it is not on the class or on `K(..)`.
    variable: Option<Variable>,
}

/// A local variable that surely is an instance of the class.
#[derive(PartialEq)]
struct Variable {
    /// Its one assignment, with single spaces.
    assignment: String,
    /// The [`path`] of the function it is a local of.
    function: Vec<String>,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in files.iter().filter(|f| is_module(f)) {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (x, y) = (side.version(), side.other().version());
            for method in moved(&home.src, &home.entities, &home.defs, x, y) {
                check_method(files, opaque, home, side, method, out);
            }
        }
    }
}

/// Whether `f` is Python code, not a stub.
fn is_module(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && f.path.map_or(true, |p| p.ends_with(".py"))
}

/// The methods of one file that version `x` made functions of the module and
/// `y` kept, as in base, when the merge has `x`'s change. It gets no tree, so
/// that a merge without such a change costs nothing more.
fn moved<'e>(
    src: &[&str; 4],
    entities: &'e [Cow<[Entity]>; 4],
    defs: &'e [HashMap<String, usize>; 4],
    x: usize,
    y: usize,
) -> Vec<Method<'e>> {
    if src[x] == src[BASE] || src[MERGED] == src[y] {
        return Vec::new();
    }
    let has = |v: usize, name: &str| count(&defs[v], name) > 0;
    let once = |v: usize, name: &str| count(&defs[v], name) == 1;
    let new: Vec<&str> = entities[x]
        .iter()
        .filter(|e| e.kind == EntityKind::Function && !e.name.contains(['.', '/']))
        .map(|e| e.name.as_str())
        .filter(|m| once(x, m) && once(MERGED, m) && !has(BASE, m) && !has(y, m))
        .collect();
    if new.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Method> = defs[BASE]
        .keys()
        .filter(|name| has(y, name) && !has(x, name) && !has(MERGED, name))
        .filter_map(|name| name.split_once('.'))
        .filter(|(class, m)| new.contains(m) && (0..4).all(|v| once(v, class)))
        .collect();
    out.sort_unstable();
    out
}

/// Report the files where the merge kept a call of `method` that the other side
/// than `side`, which moved it, added.
fn check_method<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    method: Method,
    out: &mut Vec<Finding>,
) {
    let (class, name) = method;
    let (x, y) = (side.version(), side.other().version());
    let names_both = |text: &str| mentions(text, class) && mentions(text, name);
    let readable = |f: &FileAnalysis| (0..4).all(|v| f.tree_ok(v));
    let callers: Vec<&FileAnalysis<'a>> = files
        .iter()
        .filter(|f| is_module(f) && f.src[y] != f.src[BASE])
        .filter(|f| names_both(f.src[MERGED]) && names_both(f.src[y]))
        .filter(|f| readable(f))
        .collect();
    if callers.is_empty() || !readable(home) {
        return;
    }
    let lost = || {
        [BASE, y].iter().all(|&v| has_method(home, v, method))
            && [x, MERGED].iter().all(|&v| {
                lacks_method(home, v, method) && calls(files, home, home, v, method).is_some()
            })
    };
    if !lost() {
        return;
    }
    let mut found = Vec::new();
    for f in callers {
        let known = out.iter().any(|o| {
            o.kind != FindingKind::BothEdited && o.path.as_deref() == f.path && o.symbol == name
        });
        if known {
            continue;
        }
        let Some((call, only_variable)) = added_call(files, f, home, (x, y), method) else {
            continue;
        };
        let quoted = shortened(&call.text);
        let added = match call.variable.filter(|_| only_variable) {
            Some(v) => format!("`{}` before `{quoted}`", shortened(&v.assignment)),
            None => format!("`{quoted}`"),
        };
        found.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} moved `{name}` out of class `{class}` to a module function, \
                 but {} added {added}.",
                side.name(),
                side.other().name(),
            ),
        });
    }
    if !found.is_empty() && !may_be_set(files, opaque, method) {
        out.append(&mut found);
    }
}

/// A call of `method` in `f` that version `y` added, `x` doesn't have and the
/// merge kept, and whether it is an old call where only the assignment of its
/// variable is new. `None` if there is none, or a version is unclear.
fn added_call<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    (x, y): (usize, usize),
    method: Method,
) -> Option<(Call, bool)> {
    let read = |v: usize| calls(files, f, home, v, method);
    let merged = read(MERGED).filter(|m| !m.is_empty())?;
    let (base, new) = (read(BASE)?, read(y)?);
    if new.len() <= base.len() || !read(x)?.is_empty() {
        return None;
    }
    let times = |calls: &[Call], call: &Call| calls.iter().filter(|c| c.text == call.text).count();
    // An old call on what was something else before `y` assigned `K(..)`.
    let only_variable = |call: &Call| {
        call.variable.as_ref().is_some_and(|variable| {
            new.contains(call)
                && [BASE, x]
                    .iter()
                    .all(|&v| had_other(f, v, method, &call.text, &variable.function))
        })
    };
    // The text of a call on a variable may be an old one. If the above does not
    // hold either, it is unclear what `y` added.
    let is_new = |call: &Call| {
        let count = |v: usize| written(f, v, method.1, &call.text);
        let more = || {
            let base = count(BASE)?;
            Some(count(y)? > base && count(x)? <= base)
        };
        call.variable.is_none() || more().unwrap_or(false)
    };
    merged
        .into_iter()
        .filter(|call| times(&new, call) > times(&base, call))
        .find_map(|call| {
            let only_variable = only_variable(&call);
            (only_variable || is_new(&call)).then_some((call, only_variable))
        })
}

/// Whether version `v` of `f` surely has the call `text` in the one function
/// with the path `function`, and that function does not name the class.
fn had_other(
    f: &FileAnalysis,
    v: usize,
    (class, method): Method,
    text: &str,
    function: &[String],
) -> bool {
    let src = f.src[v];
    let read = || {
        let tree = f.tree(v)?;
        let name = function.last()?;
        let mut same = Vec::new();
        walk(&tree, |node| {
            if node.kind() == "function_definition" && field(node, "name", src) == Some(name) {
                same.push((node, path(node, src)));
            }
        });
        let mut only = None;
        for (node, path) in same {
            if path? == function && only.replace(node).is_some() {
                return None;
            }
        }
        let only = only?;
        if mentions(src.get(only.byte_range())?, class) {
            return None;
        }
        let mut found = false;
        visit(only, |node| {
            found = found
                || (node.kind() == "call"
                    && called_on(node, method, src).is_some()
                    && spaced(node, src).as_deref() == Some(text)
                    && scope(node) == Some(only));
            !found
        });
        Some(found)
    };
    read().unwrap_or(false)
}

/// The names of the functions and classes around `function` and its own,
/// outermost first. `None` if one can't be read.
fn path(function: Node, src: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut next = Some(function);
    while let Some(node) = next {
        if matches!(node.kind(), "function_definition" | "class_definition") {
            names.push(field(node, "name", src)?.to_string());
        }
        next = node.parent();
    }
    names.reverse();
    Some(names)
}

/// How many calls of an attribute `method` in version `v` of `f` read `text`,
/// whatever they are on. `None` if there is no tree.
fn written(f: &FileAnalysis, v: usize, method: &str, text: &str) -> Option<usize> {
    let src = f.src[v];
    if !mentions(src, method) {
        return Some(0);
    }
    let tree = f.tree(v)?;
    let mut times = 0;
    walk(&tree, |node| {
        let same = node.kind() == "call"
            && called_on(node, method, src).is_some()
            && spaced(node, src).as_deref() == Some(text);
        times += usize::from(same);
    });
    Some(times)
}

/// The one top-level class `name` in the children of the module `root`, if it
/// has no decorator.
fn class_node<'t>(root: Node<'t>, name: &str, src: &str) -> Option<Node<'t>> {
    children(root)
        .into_iter()
        .find(|n| n.kind() == "class_definition" && field(*n, "name", src) == Some(name))
}

/// Whether the class surely has the method in version `v`, written as one.
fn has_method(home: &FileAnalysis, v: usize, (class, method): Method) -> bool {
    let src = home.src[v];
    let found = || {
        let tree = home.tree(v)?;
        let body = class_node(tree.root_node(), class, src)?.child_by_field_name("body")?;
        let has = children(body).into_iter().any(|n| {
            function(n).is_some_and(|function| field(function, "name", src) == Some(method))
        });
        Some(has)
    };
    found().unwrap_or(false)
}

/// Whether the class surely has no attribute `method` in version `v`, as far as
/// its own statement says.
fn lacks_method(home: &FileAnalysis, v: usize, (class, method): Method) -> bool {
    let src = home.src[v];
    let read = || {
        let tree = home.tree(v)?;
        let class = class_node(tree.root_node(), class, src)?;
        if class.child_by_field_name("type_parameters").is_some() {
            return None;
        }
        let bases = class.child_by_field_name("superclasses");
        let plain = bases.map_or(true, |b| {
            children(b).into_iter().all(|base| {
                base.kind() == "identifier" && src.get(base.byte_range()) == Some("object")
            })
        });
        let body = children(class.child_by_field_name("body")?);
        let lacks = body
            .into_iter()
            .all(|statement| match binding(statement, src) {
                Some(Some(name)) => {
                    name != method
                        && !matches!(name, "__getattr__" | "__getattribute__" | "__new__")
                }
                Some(None) => true,
                None => false,
            });
        Some(plain && lacks)
    };
    read().unwrap_or(false)
}

/// The name a statement of a class body binds, if any. `None` for a statement
/// that is not understood.
fn binding<'a>(statement: Node, src: &'a str) -> Option<Option<&'a str>> {
    if let Some(function) = function(statement) {
        return field(function, "name", src).map(Some);
    }
    if statement.kind() == "pass_statement" {
        return Some(None);
    }
    let parts = children(statement);
    let [only] = parts.as_slice() else {
        return None;
    };
    match (statement.kind(), only.kind()) {
        ("expression_statement", "string" | "concatenated_string" | "ellipsis") => Some(None),
        ("expression_statement", "assignment") => {
            let left = only.child_by_field_name("left")?;
            let chained = only
                .child_by_field_name("right")
                .is_some_and(|r| r.kind().ends_with("assignment"));
            if left.kind() != "identifier" || chained {
                return None;
            }
            src.get(left.byte_range()).map(Some)
        }
        _ => None,
    }
}

/// The function that `statement` defines, with or without decorators.
fn function(statement: Node) -> Option<Node> {
    let definition = match statement.kind() {
        "decorated_definition" => statement.child_by_field_name("definition")?,
        _ => statement,
    };
    (definition.kind() == "function_definition").then_some(definition)
}

/// The calls of `method`, of a class of `home`, in version `v` of `f`, on the
/// class itself, on a new instance, or on a variable that surely is one.
/// Without those that may be there to fail. `None` when the class's name may
/// mean something else in `f`, or the class may be changed there.
fn calls<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    (class, method): Method,
) -> Option<Vec<Call>> {
    let src = f.src[v];
    if !mentions(src, class) || !mentions(src, method) {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let text = |n: Node| src.get(n.byte_range());
    let mut unsure = false;
    let mut defs = 0;
    let mut imports = Vec::new();
    let mut found = Vec::new();
    walk(&tree, |node| match node.kind() {
        "wildcard_import" => unsure = true,
        "identifier" if text(node) == Some(class) => match role(node, src) {
            Role::Read => {}
            Role::Class => defs += 1,
            Role::Import(module) => imports.push(module),
            Role::Unsure => unsure = true,
        },
        "call" => {
            let on = called_on(node, method, src).and_then(|object| receiver(object, class, src));
            if let Some(on_variable) = on.filter(|_| !may_fail(node, src)) {
                found.push((node, on_variable));
            }
        }
        _ => {}
    });
    if unsure {
        return None;
    }
    let is_home = std::ptr::eq(f, home);
    match (defs, imports.as_slice()) {
        (1, []) if is_home => {}
        (0, [module]) if !is_home => {
            if !reaches(files, f, home, v, *module)? {
                return Some(Vec::new());
            }
        }
        _ => return None,
    }
    let mut out = Vec::with_capacity(found.len());
    for (call, on_variable) in found {
        let variable = if on_variable {
            let Some(assignment) = new_instance(call, class, src) else {
                continue;
            };
            Some(Variable {
                assignment: spaced(assignment, src)?,
                function: path(scope(call)?, src)?,
            })
        } else {
            None
        };
        let text = spaced(call, src)?;
        out.push(Call { text, variable });
    }
    Some(out)
}

/// The text of `node` with single spaces.
fn spaced(node: Node, src: &str) -> Option<String> {
    let text = src.get(node.byte_range())?;
    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// `object`, if `call` is `object.method(..)`.
fn called_on<'t>(call: Node<'t>, method: &str, src: &str) -> Option<Node<'t>> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "attribute" || field(function, "attribute", src)? != method {
        return None;
    }
    function.child_by_field_name("object")
}

/// Whether `object` is a variable (`true`), or `K` or `K(..)` (`false`). `None`
/// for anything else.
fn receiver(object: Node, class: &str, src: &str) -> Option<bool> {
    if object.kind() == "identifier" {
        return Some(src.get(object.byte_range())? != class);
    }
    is_instance(object, class, src).then_some(false)
}

/// Whether `node` is `K(..)`.
fn is_instance(node: Node, class: &str, src: &str) -> bool {
    node.kind() == "call"
        && node
            .child_by_field_name("function")
            .is_some_and(|f| f.kind() == "identifier" && src.get(f.byte_range()) == Some(class))
}

/// The assignment of the variable that `call` is on, if that is surely an
/// instance of the class: the variable is a local of the function around the
/// call, assigned once, before it, from `K(..)`, and is otherwise used only as
/// `k.name`. Any other use of the name in the function, also in a nested one,
/// makes it unsure.
fn new_instance<'t>(call: Node<'t>, class: &str, src: &str) -> Option<Node<'t>> {
    let object = call
        .child_by_field_name("function")?
        .child_by_field_name("object")?;
    let name = src.get(object.byte_range())?;
    let function = scope(call)?;
    let mut sure = true;
    let mut assigned = 0;
    let mut assignment = None;
    visit(function, |node| {
        if node.kind() != "identifier" || src.get(node.byte_range()) != Some(name) {
            return sure;
        }
        let Some(parent) = node.parent() else {
            sure = false;
            return false;
        };
        let is = |field: &str| parent.child_by_field_name(field) == Some(node);
        match parent.kind() {
            // `k.name`, or the other name in `x.k`
            "attribute" => {}
            "keyword_argument" if is("name") => {}
            "assignment" if is("left") => {
                assigned += 1;
                assignment = Some(parent);
                sure &= parent
                    .parent()
                    .is_some_and(|p| p.kind() == "expression_statement")
                    && parent
                        .child_by_field_name("right")
                        .is_some_and(|r| is_instance(r, class, src))
                    && scope(parent) == Some(function)
                    && parent.end_byte() <= call.start_byte();
            }
            _ => sure = false,
        }
        sure
    });
    assignment.filter(|_| sure && assigned == 1)
}

/// The function whose body `node` runs in. `None` in a class body, a lambda or
/// the module, and in the defaults and annotations of a function, which run
/// outside it.
fn scope(node: Node) -> Option<Node> {
    let mut from = node;
    loop {
        let above = from.parent()?;
        match above.kind() {
            "function_definition" => {
                return (above.child_by_field_name("body") == Some(from)).then_some(above);
            }
            "class_definition" | "lambda" => return None,
            _ => from = above,
        }
    }
}

/// Visit `node` and what is below it, depth first, skipping the children of
/// each node `enter` returns false for. Iterative, like [`walk`].
fn visit<'t>(node: Node<'t>, mut enter: impl FnMut(Node<'t>) -> bool) {
    let mut cursor = node.walk();
    loop {
        if enter(cursor.node()) && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

/// What an identifier does to its name.
enum Role<'t> {
    /// It binds nothing and leaves the class as it is.
    Read,
    /// It names this top-level class.
    Class,
    /// A top-level `from module import` binds it, without an alias.
    Import(Node<'t>),
    /// It binds the name or lets something change the class, or may.
    Unsure,
}

fn role<'t>(node: Node<'t>, src: &str) -> Role<'t> {
    let Some(parent) = node.parent() else {
        return Role::Unsure;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let above = parent.parent();
    let read = match parent.kind() {
        "attribute" => is("object"),
        "call" => is("function"),
        "assignment" => is("right"),
        "keyword_argument" => is("name"),
        "subscript" | "return_statement" | "comparison_operator" => true,
        // `class T(K)`, `isinstance(x, K)`
        "argument_list" => above.is_some_and(|a| {
            a.kind() == "class_definition"
                || matches!(field(a, "function", src), Some("isinstance" | "issubclass"))
        }),
        // An annotation, but not a type parameter or `type K = ..`.
        "type" => above.is_some_and(|a| {
            matches!(
                a.kind(),
                "typed_parameter"
                    | "typed_default_parameter"
                    | "assignment"
                    | "function_definition"
            )
        }),
        "class_definition" if above.is_some_and(|a| a.kind() == "module") => return Role::Class,
        "dotted_name" => return imported(parent).map_or(Role::Unsure, Role::Import),
        _ => false,
    };
    match read {
        true => Role::Read,
        false => Role::Unsure,
    }
}

/// The module of the top-level `from M import name` that `name`, a
/// `dotted_name`, is imported by without an alias.
fn imported(name: Node) -> Option<Node> {
    let statement = name.parent()?;
    if statement.kind() != "import_from_statement"
        || name.named_child_count() != 1
        || statement.parent()?.kind() != "module"
    {
        return None;
    }
    let module = statement.child_by_field_name("module_name")?;
    (module != name).then_some(module)
}

/// Whether `module`, which `f` imports from, is `home` in version `v`. `None`
/// if it can't be read or may be one of two files.
fn reaches<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    module: Node,
) -> Option<bool> {
    let paths = py_module_paths(module, f.path?, f.src[v])?;
    let mut present = files.iter().filter(|m| {
        m.lang == Language::Python
            && !m.src[v].is_empty()
            && m.path.is_some_and(|p| paths.iter().any(|c| c == p))
    });
    match (present.next(), present.next()) {
        (Some(only), None) => Some(std::ptr::eq(only, home)),
        (None, _) => Some(false),
        _ => None,
    }
}

/// Whether the call may be there to fail, or never run.
fn may_fail(call: Node, src: &str) -> bool {
    let mut above = call.parent();
    while let Some(n) = above {
        match n.kind() {
            "try_statement" | "lambda" => return true,
            // `pytest.raises`, `assertRaises`, `contextlib.suppress`
            "with_statement"
                if src
                    .get(n.byte_range())
                    .map_or(true, |t| t.contains("aises") || t.contains("suppress")) =>
            {
                return true;
            }
            _ => above = n.parent(),
        }
    }
    false
}

/// Whether anything in the merged files may give the class the method back.
fn may_be_set(files: &[FileAnalysis], opaque: &[&str], (class, method): Method) -> bool {
    let dynamic = |text: &str| DYNAMIC.iter().any(|name| mentions(text, name));
    let names_both = |text: &str| mentions(text, class) && mentions(text, method);
    if opaque.iter().any(|text| dynamic(text) || names_both(text)) {
        return true;
    }
    let python = || files.iter().filter(|f| f.lang == Language::Python);
    python().any(|f| dynamic(f.src[MERGED]))
        || python()
            .filter(|f| names_both(f.src[MERGED]))
            .any(|f| uses_uncalled(f, method))
}

/// Whether the merged text of `f` has `method` as a string, or as an attribute
/// that is not called (`K.run = run`), or can't be read.
fn uses_uncalled(f: &FileAnalysis, method: &str) -> bool {
    let src = f.src[MERGED];
    let Some(tree) = f.tree(MERGED).filter(|_| f.tree_ok(MERGED)) else {
        return true;
    };
    let mut found = false;
    walk(&tree, |node| match node.kind() {
        "string_content" => found |= src.get(node.byte_range()) == Some(method),
        "attribute" if field(node, "attribute", src) == Some(method) => {
            let called = node.parent().is_some_and(|p| {
                p.kind() == "call" && p.child_by_field_name("function") == Some(node)
            });
            found |= !called;
        }
        _ => {}
    });
    found
}

/// `call`, cut to [`MAX_QUOTE`] characters.
fn shortened(call: &str) -> Cow<'_, str> {
    match call.char_indices().nth(MAX_QUOTE) {
        Some((end, _)) => Cow::Owned(format!("{}...", call.get(..end).unwrap_or_default())),
        None => Cow::Borrowed(call),
    }
}

/// The text of a field of `node`.
fn field<'a>(node: Node, name: &str, src: &'a str) -> Option<&'a str> {
    src.get(node.child_by_field_name(name)?.byte_range())
}

/// The named children of `node` without comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !n.is_extra())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{analyze, OURS, THEIRS};
    use super::*;

    const BASE_TEXT: &str = "class K:\n    def run(self, n):\n        return n\n";
    const MOVED: &str = "def run(n):\n    return n\n\n\nclass K:\n    pass\n";

    /// What [`moved`] finds, which can't reach a tree.
    fn found(src: [&str; 4]) -> [Vec<(String, String)>; 2] {
        let f = analyze(Language::Python, None, src).unwrap();
        [(OURS, THEIRS), (THEIRS, OURS)].map(|(x, y)| {
            moved(&f.src, &f.entities, &f.defs, x, y)
                .into_iter()
                .map(|(class, method)| (class.to_string(), method.to_string()))
                .collect()
        })
    }

    #[test]
    fn a_move_is_found_on_its_side() {
        let run = vec![("K".to_string(), "run".to_string())];
        let ours = found([BASE_TEXT, MOVED, BASE_TEXT, MOVED]);
        assert_eq!(ours, [run.clone(), Vec::new()]);
        let theirs = found([BASE_TEXT, BASE_TEXT, MOVED, MOVED]);
        assert_eq!(theirs, [Vec::new(), run]);
    }

    #[test]
    fn nothing_is_found_without_a_move() {
        let call = format!("{BASE_TEXT}\n\nX = K().run(1)\n");
        let variable = format!("{BASE_TEXT}\n\ndef g():\n    k = K()\n    return k.run(1)\n");
        let copied = format!("{BASE_TEXT}\n\ndef run(n):\n    return n\n");
        let deleted = "class K:\n    pass\n";
        for src in [
            [BASE_TEXT; 4],
            [BASE_TEXT, &call, BASE_TEXT, &call],
            [BASE_TEXT, &variable, BASE_TEXT, &variable],
            [BASE_TEXT, &copied, BASE_TEXT, &copied],
            [BASE_TEXT, deleted, BASE_TEXT, deleted],
            [BASE_TEXT, MOVED, MOVED, MOVED],
            [BASE_TEXT, MOVED, BASE_TEXT, BASE_TEXT],
        ] {
            assert_eq!(found(src), [Vec::new(), Vec::new()], "{src:?}");
        }
    }
}
