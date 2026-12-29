//! Refactor scanner for Python (see `scan`).
//!
//! The target is a module-level `def` (decorated or `async` too; never a
//! method). A file is in scope when it is the defining file, or imports the
//! function (`from lib import foo [as f]`, a wildcard `from lib import *`)
//! or its module (`import pkg.lib [as m]`, `from pkg import lib`, relative
//! forms included). A module-level `from X import foo` (or `*`), also inside
//! module-level `if TYPE_CHECKING:` / `try:` blocks, re-exports
//! the function (`pkg/__init__.py`): `plan` then treats that module as
//! another defining module (`Target::via`). Bindings are tracked per file, not per scope: a file
//! that binds the name (or an alias of it) to anything else anywhere is
//! refused, never guessed at.

use std::ops::Range;

use tree_sitter::Node;

use super::scan::{dir_of, join, List, ListItem, Scan, ScanError, Target};
use crate::Language;

const AS_VALUE: &str =
    "the function is used as a value here, not called, so its calls can't all be rewritten; change this use by hand";
const ALIASED_REEXPORT: &str = "the package re-exports the function under another name here; callers importing that name can't be found";
const GENERATOR: &str =
    "a call with a bare generator argument; add parentheses around the generator first";

pub(super) fn scan(path: &str, src: &str, target: &Target) -> Result<Option<Scan>, ScanError> {
    let is_def = path == target.def_path;
    // Every in-scope file with something to rewrite spells the name: in the
    // import, the qualified use or the call; a wildcard re-export (`from
    // .lib import *`) spells `*`. Skip the parse otherwise.
    if !is_def && !src.contains(target.name) && !src.contains('*') {
        return Ok(None);
    }
    let parsed =
        crate::parse::parse_with_tree(Language::Python, src).map_err(|_| ScanError::Parse)?;
    let root = parsed.tree.root_node();
    let mut out = Scan::default();

    let def = if is_def {
        let def = find_def(root, src, target.name)?;
        if let Some(name) = def.child_by_field_name("name") {
            out.names.push(name.byte_range());
        }
        out.params = def
            .child_by_field_name("parameters")
            .map(|p| params(p, src));
        Some(def)
    } else {
        None
    };

    let modules: Vec<ModuleRef> = std::iter::once(target.def_path)
        .chain(target.via.iter().map(String::as_str))
        .map(ModuleRef::new)
        .collect();
    let b = imports(root, path, src, target, &modules, is_def, &mut out)?;
    if let (true, Some(at)) = (target.signature, b.aliased_reexport) {
        return Err(ScanError::Unsupported(at, ALIASED_REEXPORT));
    }
    out.reexports = b.reexport;
    if !is_def && b.funcs.is_empty() && b.quals.is_empty() {
        return Ok(None);
    }
    // A plain (unaliased) binding of the name: its uses are renamed, so the
    // new name must be free here.
    let plain = is_def || b.funcs.iter().any(|f| f.plain);
    let new_name = target.new_name.filter(|_| plain);
    let def_name = def
        .and_then(|d| d.child_by_field_name("name"))
        .map(|n| n.id());

    let mut head_shadow: Option<usize> = None;
    let mut qualified = 0usize;
    let mut calls: Vec<(List, usize)> = Vec::new();
    let mut err: Option<ScanError> = None;

    walk(root, |node| {
        if err.is_some() {
            return;
        }
        match node.kind() {
            "identifier" => {
                let Some(t) = src.get(node.byte_range()) else {
                    return;
                };
                let func = b.funcs.iter().find(|f| f.local == t);
                let is_head = b.heads.iter().any(|h| h == t);
                let is_new = new_name == Some(t);
                if func.is_none() && !is_head && !is_new {
                    return;
                }
                if Some(node.id()) == def_name || not_a_reference(node) || is_method_name(node) {
                    return;
                }
                if is_new {
                    err = Some(ScanError::Collision(node.start_byte()));
                    return;
                }
                let binding = is_binding(node);
                let Some(func) = func else {
                    if binding && head_shadow.is_none() {
                        head_shadow = Some(node.start_byte());
                    }
                    return;
                };
                if binding || class_has_method(node, src, t) {
                    err = Some(ScanError::Shadowed(node.start_byte()));
                    return;
                }
                if new_name.is_some_and(|n| class_has_method(node, src, n)) {
                    err = Some(ScanError::Collision(node.start_byte()));
                    return;
                }
                if func.plain {
                    out.names.push(node.byte_range());
                }
                if let Err(e) = use_site(node, src, target, &mut calls) {
                    err = Some(e);
                }
            }
            "attribute" => {
                let (Some(obj), Some(attr)) = (
                    node.child_by_field_name("object"),
                    node.child_by_field_name("attribute"),
                ) else {
                    return;
                };
                if src.get(attr.byte_range()) != Some(target.name) || b.quals.is_empty() {
                    return;
                }
                let Some(q) = dotted(obj, src) else { return };
                if !b.quals.contains(&q) {
                    return;
                }
                qualified += 1;
                out.names.push(attr.byte_range());
                if let Err(e) = use_site(node, src, target, &mut calls) {
                    err = Some(e);
                }
            }
            "assignment" | "augmented_assignment" if plain => {
                if let Err(e) = dunder_all(node, src, target, new_name, &mut out.names) {
                    err = Some(e);
                }
            }
            _ => {}
        }
    });
    if let Some(e) = err {
        return Err(e);
    }
    if qualified > 0 {
        if let Some(at) = head_shadow.or(b.head_conflict) {
            return Err(ScanError::Shadowed(at));
        }
    }

    // Nested calls (`foo(a, foo(b))`) are fine: `super::rewrite` rewrites
    // the inner call first and composes it into the outer one.
    calls.sort_by_key(|(l, _)| l.inner.start);
    out.calls = calls.into_iter().map(|(l, _)| l).collect();
    out.names.sort_by_key(|r| (r.start, r.end));
    out.names.dedup();
    Ok(Some(out))
}

/// The single module-level `def name` in the defining file.
fn find_def<'t>(root: Node<'t>, src: &str, name: &str) -> Result<Node<'t>, ScanError> {
    let mut found = None;
    let mut count = 0;
    let mut c = root.walk();
    for stmt in root.named_children(&mut c) {
        let def = match stmt.kind() {
            "function_definition" => stmt,
            "decorated_definition" => match stmt.child_by_field_name("definition") {
                Some(d) if d.kind() == "function_definition" => d,
                _ => continue,
            },
            _ => continue,
        };
        if def
            .child_by_field_name("name")
            .and_then(|n| src.get(n.byte_range()))
            == Some(name)
        {
            count += 1;
            found = Some(def);
        }
    }
    match (count, found) {
        (1, Some(d)) => Ok(d),
        _ => Err(ScanError::NoDefinition),
    }
}

/// The definition's parameter list.
fn params(p: Node, src: &str) -> List {
    let mut items = Vec::new();
    let mut c = p.walk();
    for it in p.named_children(&mut c) {
        let (name, spread) = match it.kind() {
            "comment" => continue,
            "identifier" => (text(it, src), false),
            "default_parameter" | "typed_default_parameter" => (
                it.child_by_field_name("name").and_then(|n| text(n, src)),
                false,
            ),
            "list_splat_pattern" | "dictionary_splat_pattern" => (splat_name(it, src), true),
            "typed_parameter" => match it.named_child(0) {
                Some(n) if n.kind() == "identifier" => (text(n, src), false),
                Some(n) => (splat_name(n, src), true),
                None => (None, false),
            },
            _ => (None, false),
        };
        items.push(ListItem {
            range: it.byte_range(),
            name,
            spread,
        });
    }
    List {
        inner: inner(p),
        items,
    }
}

fn splat_name(n: Node, src: &str) -> Option<String> {
    n.named_child(0)
        .filter(|i| i.kind() == "identifier")
        .and_then(|i| text(i, src))
}

/// A call's argument list.
fn args(a: Node, src: &str) -> List {
    let mut items = Vec::new();
    let mut c = a.walk();
    for it in a.named_children(&mut c) {
        let (name, spread) = match it.kind() {
            "comment" => continue,
            "keyword_argument" => (
                it.child_by_field_name("name").and_then(|n| text(n, src)),
                false,
            ),
            "list_splat" | "dictionary_splat" => (None, true),
            _ => (None, false),
        };
        items.push(ListItem {
            range: it.byte_range(),
            name,
            spread,
        });
    }
    List {
        inner: inner(a),
        items,
    }
}

/// The bytes between a list node's brackets.
fn inner(n: Node) -> Range<usize> {
    let r = n.byte_range();
    let start = (r.start + 1).min(r.end);
    start..r.end.saturating_sub(1).max(start)
}

fn text(n: Node, src: &str) -> Option<String> {
    src.get(n.byte_range()).map(str::to_string)
}

/// A use of the target (`foo`, `f` or `m.foo`): record its call, or refuse a
/// non-call use when the signature changes.
fn use_site(
    node: Node,
    src: &str,
    target: &Target,
    calls: &mut Vec<(List, usize)>,
) -> Result<(), ScanError> {
    let call = node
        .parent()
        .filter(|p| p.kind() == "call" && is_field(*p, "function", node));
    match call.and_then(|c| c.child_by_field_name("arguments")) {
        Some(a) if a.kind() == "argument_list" => {
            calls.push((args(a, src), node.start_byte()));
            Ok(())
        }
        Some(_) if target.signature => Err(ScanError::Unsupported(node.start_byte(), GENERATOR)),
        Some(_) => Ok(()),
        None if target.signature => Err(ScanError::Unsupported(node.start_byte(), AS_VALUE)),
        None => Ok(()),
    }
}

/// `__all__ = ['foo']` (or `+=`): the string entries naming the target.
fn dunder_all(
    node: Node,
    src: &str,
    target: &Target,
    new_name: Option<&str>,
    names: &mut Vec<Range<usize>>,
) -> Result<(), ScanError> {
    let (Some(left), Some(right)) = (
        node.child_by_field_name("left"),
        node.child_by_field_name("right"),
    ) else {
        return Ok(());
    };
    if left.kind() != "identifier" || src.get(left.byte_range()) != Some("__all__") {
        return Ok(());
    }
    if !matches!(right.kind(), "list" | "tuple") {
        return Ok(());
    }
    let mut c = right.walk();
    for s in right.named_children(&mut c) {
        if s.kind() != "string" {
            continue;
        }
        let mut sc = s.walk();
        let parts: Vec<Node> = s
            .named_children(&mut sc)
            .filter(|p| !matches!(p.kind(), "string_start" | "string_end"))
            .collect();
        let [content] = parts.as_slice() else {
            continue;
        };
        if content.kind() != "string_content" {
            continue;
        }
        let t = src.get(content.byte_range());
        if t == Some(target.name) {
            names.push(content.byte_range());
        } else if t.is_some() && t == new_name {
            return Err(ScanError::Collision(content.start_byte()));
        }
    }
    Ok(())
}

/// The identifier is not a name in the module's namespace: the `x` of
/// `a.x`, the keyword of `f(x=1)`, or a name inside an import statement
/// (imports are read by [`imports`]).
fn not_a_reference(node: Node) -> bool {
    let Some(p) = node.parent() else { return true };
    match p.kind() {
        "attribute" => is_field(p, "attribute", node),
        "keyword_argument" => is_field(p, "name", node),
        "dotted_name" | "aliased_import" => {
            let mut n = p;
            while let Some(up) = n.parent() {
                if matches!(
                    up.kind(),
                    "import_statement" | "import_from_statement" | "future_import_statement"
                ) {
                    return true;
                }
                if !matches!(
                    up.kind(),
                    "dotted_name" | "aliased_import" | "relative_import"
                ) {
                    return false;
                }
                n = up;
            }
            false
        }
        _ => false,
    }
}

/// The name of a method (a `def` directly in a class body): not a module
/// binding.
fn is_method_name(node: Node) -> bool {
    let Some(def) = node
        .parent()
        .filter(|p| p.kind() == "function_definition" && is_field(*p, "name", node))
    else {
        return false;
    };
    let outer = def
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
        .unwrap_or(def);
    outer
        .parent()
        .filter(|b| b.kind() == "block")
        .and_then(|b| b.parent())
        .is_some_and(|c| c.kind() == "class_definition")
}

/// The identifier is bound here: a definition's name, a parameter, an
/// assignment, loop, `with`/`except ... as` or walrus target, `global`,
/// `nonlocal`, `del`, or anything in a `case` pattern.
fn is_binding(node: Node) -> bool {
    let mut n = node;
    let p = loop {
        let Some(p) = n.parent() else { return false };
        match p.kind() {
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "dictionary_splat_pattern"
            | "expression_list"
            | "tuple"
            | "list"
            | "parenthesized_expression"
            | "list_splat" => n = p,
            _ => break p,
        }
    };
    let bound = match p.kind() {
        "function_definition"
        | "class_definition"
        | "default_parameter"
        | "typed_default_parameter"
        | "named_expression" => is_field(p, "name", n),
        "parameters" | "lambda_parameters" | "typed_parameter" | "as_pattern_target"
        | "global_statement" | "nonlocal_statement" | "delete_statement" => true,
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
            is_field(p, "left", n)
        }
        "type" => p.parent().is_some_and(|g| g.kind() == "type_parameter"),
        _ => false,
    };
    bound || {
        let mut up = node.parent();
        while let Some(a) = up {
            if a.kind() == "case_pattern" {
                return true;
            }
            if a.kind().ends_with("statement") || a.kind() == "block" {
                break;
            }
            up = a.parent();
        }
        false
    }
}

/// A use of `name` evaluated in a class body (directly, in a decorator or
/// default of a method) whose class has a method spelled `name`: there it
/// denotes the method.
fn class_has_method(node: Node, src: &str, name: &str) -> bool {
    let mut prev = node;
    let mut cur = node.parent();
    while let Some(p) = cur {
        match p.kind() {
            "function_definition" | "lambda" if is_field(p, "body", prev) => return false,
            "class_definition" if is_field(p, "body", prev) => {
                let Some(body) = p.child_by_field_name("body") else {
                    return false;
                };
                let mut c = body.walk();
                let has = body.named_children(&mut c).any(|s| {
                    let d = match s.kind() {
                        "decorated_definition" => s.child_by_field_name("definition"),
                        "function_definition" => Some(s),
                        _ => None,
                    };
                    d.and_then(|d| d.child_by_field_name("name"))
                        .and_then(|n| src.get(n.byte_range()))
                        == Some(name)
                });
                if has {
                    return true;
                }
            }
            _ => {}
        }
        prev = p;
        cur = p.parent();
    }
    false
}

fn is_field(parent: Node, field: &str, child: Node) -> bool {
    let mut c = parent.walk();
    let found = parent
        .children_by_field_name(field, &mut c)
        .any(|n| n.id() == child.id());
    found
}

/// `a.b.c` for an identifier or a chain of attribute accesses on one,
/// whitespace dropped.
fn dotted(n: Node, src: &str) -> Option<String> {
    match n.kind() {
        "identifier" => text(n, src),
        "attribute" => {
            let o = dotted(n.child_by_field_name("object")?, src)?;
            let a = n.child_by_field_name("attribute")?;
            Some(format!("{o}.{}", src.get(a.byte_range())?))
        }
        _ => None,
    }
}

/// Pre-order walk of every node under `root`.
fn walk<'t>(root: Node<'t>, mut visit: impl FnMut(Node<'t>)) {
    let mut cursor = root.walk();
    loop {
        visit(cursor.node());
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// The defining module, as absolute dotted names (`a.b.c`, and without a
/// leading `src.`) and its file path.
struct ModuleRef<'a> {
    path: &'a str,
    dotted: Vec<String>,
}

impl<'a> ModuleRef<'a> {
    fn new(path: &'a str) -> Self {
        let stem = path
            .strip_suffix(".py")
            .or_else(|| path.strip_suffix(".pyi"))
            .unwrap_or(path);
        let stem = if stem == "__init__" {
            ""
        } else {
            stem.strip_suffix("/__init__").unwrap_or(stem)
        };
        let mut dotted = Vec::new();
        if !stem.is_empty() && !stem.contains('.') {
            let d = stem.replace('/', ".");
            if let Some(rest) = d.strip_prefix("src.") {
                dotted.push(rest.to_string());
            }
            dotted.push(d);
        }
        ModuleRef { path, dotted }
    }

    /// The file `p` (a module path without extension, `""` for the root)
    /// is the defining file.
    fn is_path(&self, p: &str) -> bool {
        let m = self
            .path
            .strip_suffix(".py")
            .or_else(|| self.path.strip_suffix(".pyi"));
        let Some(m) = m else { return false };
        if m == p {
            return true;
        }
        match m.strip_suffix("__init__") {
            Some(pkg) => pkg.strip_suffix('/').unwrap_or(pkg) == p,
            None => false,
        }
    }
}

/// Where a `from X import` points: an absolute dotted module, or a path
/// (relative imports resolved against the importer).
enum From {
    Abs(String),
    Path(String),
}

impl From {
    fn resolve(module_name: Node, importer: &str, src: &str) -> Option<From> {
        match module_name.kind() {
            "dotted_name" => Some(From::Abs(dotted_name(module_name, src)?)),
            "relative_import" => {
                let mut level = 0;
                let mut rest = String::new();
                let mut c = module_name.walk();
                for ch in module_name.named_children(&mut c) {
                    match ch.kind() {
                        "import_prefix" => level = src.get(ch.byte_range())?.trim().len(),
                        "dotted_name" => rest = dotted_name(ch, src)?.replace('.', "/"),
                        _ => {}
                    }
                }
                if level == 0 {
                    return None;
                }
                let mut rel = "../".repeat(level - 1);
                rel.push_str(&rest);
                Some(From::Path(join(dir_of(importer), &rel)?))
            }
            _ => None,
        }
    }

    /// `X` (or `X.sub`) is the defining module or a module re-exporting
    /// the target.
    fn is_def(&self, ms: &[ModuleRef], sub: Option<&str>) -> bool {
        ms.iter().any(|m| self.is_module(m, sub))
    }

    /// `X` (or `X.sub`) is the module `m`.
    fn is_module(&self, m: &ModuleRef, sub: Option<&str>) -> bool {
        match self {
            From::Abs(x) => {
                let full = match sub {
                    Some(s) => format!("{x}.{s}"),
                    None => x.clone(),
                };
                m.dotted.contains(&full)
            }
            From::Path(p) => match sub {
                Some(s) if p.is_empty() => m.is_path(s),
                Some(s) => m.is_path(&format!("{p}/{s}")),
                None => m.is_path(p),
            },
        }
    }
}

fn dotted_name(n: Node, src: &str) -> Option<String> {
    let t: String = src.get(n.byte_range())?.split_whitespace().collect();
    Some(t)
}

/// A local name bound to the target function by an import (or the
/// definition): `plain` when it is spelled like the target and not
/// aliased, so its uses are renamed.
struct Func {
    local: String,
    plain: bool,
}

#[derive(Default)]
struct Bindings {
    funcs: Vec<Func>,
    /// Dotted prefixes that denote the defining module (`lib`, `m`,
    /// `pkg.lib`): `<q>.foo` is the target.
    quals: Vec<String>,
    /// The first names of `quals`, which must not be rebound.
    heads: Vec<String>,
    /// An import that rebinds one of `heads` to something else.
    head_conflict: Option<usize>,
    /// A module-level `from X import foo` (or `*`) of the target under its
    /// name: this module re-exports it (`pkg/__init__.py`), so modules
    /// importing it from here are in scope too.
    reexport: bool,
    /// A module-level `from X import foo as f` of the target in an
    /// `__init__.py`: the package re-exports it under another name.
    aliased_reexport: Option<usize>,
}

#[derive(PartialEq)]
enum Kind {
    Func,
    /// Binds the defining module itself (`import lib as m`, `from pkg
    /// import lib`).
    Module,
    /// `import a.b.c`: binds the package `a`.
    Head,
    Other,
}

/// Read every import statement: the target function's and module's local
/// names, the import-list tokens to rename, and conflicting imports.
fn imports(
    root: Node,
    path: &str,
    src: &str,
    target: &Target,
    modules: &[ModuleRef],
    is_def: bool,
    out: &mut Scan,
) -> Result<Bindings, ScanError> {
    let init = path == "__init__.py" || path.ends_with("/__init__.py");
    // (local name, kind, offset)
    let mut bound: Vec<(String, Kind, usize)> = Vec::new();
    let mut b = Bindings::default();
    let mut wildcards: Vec<(bool, usize)> = Vec::new();
    walk(root, |stmt| match stmt.kind() {
        "import_statement" => {
            let mut c = stmt.walk();
            for item in stmt.children_by_field_name("name", &mut c) {
                match item.kind() {
                    "dotted_name" => {
                        let Some(x) = dotted_name(item, src) else {
                            continue;
                        };
                        let head = x.split('.').next().unwrap_or(&x).to_string();
                        let mut kind = Kind::Other;
                        for d in modules.iter().flat_map(|m| &m.dotted) {
                            if d.split('.').next() == Some(head.as_str()) {
                                kind = Kind::Head;
                                if !b.quals.contains(d) {
                                    b.quals.push(d.clone());
                                }
                            }
                        }
                        bound.push((head, kind, item.start_byte()));
                    }
                    "aliased_import" => {
                        let (Some(x), Some(a)) = (
                            item.child_by_field_name("name")
                                .and_then(|n| dotted_name(n, src)),
                            item.child_by_field_name("alias").and_then(|n| text(n, src)),
                        ) else {
                            continue;
                        };
                        let kind = if modules.iter().any(|m| m.dotted.contains(&x)) {
                            if !b.quals.contains(&a) {
                                b.quals.push(a.clone());
                            }
                            Kind::Module
                        } else {
                            Kind::Other
                        };
                        bound.push((a, kind, item.start_byte()));
                    }
                    _ => {}
                }
            }
        }
        "import_from_statement" => {
            let from = stmt
                .child_by_field_name("module_name")
                .and_then(|m| From::resolve(m, path, src));
            let top = !is_def && module_level(stmt);
            let mut c = stmt.walk();
            for ch in stmt.named_children(&mut c) {
                if ch.kind() == "wildcard_import" {
                    let ours = from.as_ref().is_some_and(|f| f.is_def(modules, None));
                    wildcards.push((ours, ch.start_byte()));
                    b.reexport |= ours && top;
                }
            }
            let mut c = stmt.walk();
            for item in stmt.children_by_field_name("name", &mut c) {
                let (name_node, alias) = match item.kind() {
                    "dotted_name" => (item, None),
                    "aliased_import" => {
                        let (Some(n), Some(a)) = (
                            item.child_by_field_name("name"),
                            item.child_by_field_name("alias"),
                        ) else {
                            continue;
                        };
                        (n, text(a, src))
                    }
                    _ => continue,
                };
                let Some(n) = dotted_name(name_node, src) else {
                    continue;
                };
                let local = alias.clone().unwrap_or_else(|| n.clone());
                let at = item.start_byte();
                let Some(f) = from.as_ref() else {
                    bound.push((local, Kind::Other, at));
                    continue;
                };
                if n == target.name && f.is_def(modules, None) {
                    out.names.push(name_node.byte_range());
                    if top && alias.is_none() {
                        b.reexport = true;
                    } else if top && init && b.aliased_reexport.is_none() {
                        b.aliased_reexport = Some(at);
                    }
                    if !b.funcs.iter().any(|x| x.local == local) {
                        b.funcs.push(Func {
                            local: local.clone(),
                            plain: alias.is_none(),
                        });
                    }
                    bound.push((local, Kind::Func, at));
                } else if f.is_def(modules, Some(&n)) {
                    if !b.quals.contains(&local) {
                        b.quals.push(local.clone());
                    }
                    bound.push((local, Kind::Module, at));
                } else {
                    bound.push((local, Kind::Other, at));
                }
            }
        }
        _ => {}
    });
    if is_def && !b.funcs.iter().any(|f| f.local == target.name) {
        b.funcs.push(Func {
            local: target.name.to_string(),
            plain: true,
        });
    }
    if wildcards.iter().any(|(ours, _)| *ours) && !b.funcs.iter().any(|f| f.local == target.name) {
        b.funcs.push(Func {
            local: target.name.to_string(),
            plain: true,
        });
    }
    let plain = b.funcs.iter().any(|f| f.plain);
    // Another wildcard may bind the name (or the new name) too.
    if plain {
        if let Some(&(_, at)) = wildcards.iter().find(|(ours, _)| !*ours) {
            return Err(ScanError::Shadowed(at));
        }
    }
    for (local, kind, at) in &bound {
        let is_func = b.funcs.iter().any(|f| &f.local == local);
        if is_func && *kind != Kind::Func {
            return Err(ScanError::Shadowed(*at));
        }
        if is_func && is_def {
            // The defining file imports the name over its own definition.
            return Err(ScanError::Shadowed(*at));
        }
        if plain && target.new_name == Some(local.as_str()) {
            return Err(ScanError::Collision(*at));
        }
    }
    for q in &b.quals {
        let head = q.split('.').next().unwrap_or(q).to_string();
        if !b.heads.contains(&head) {
            b.heads.push(head);
        }
    }
    for (local, kind, at) in &bound {
        if !b.heads.contains(local) {
            continue;
        }
        if !matches!(kind, Kind::Head | Kind::Module) && b.head_conflict.is_none() {
            b.head_conflict = Some(*at);
        }
    }
    Ok(b)
}

/// Whether `stmt` runs at import time of its module: directly in the
/// module, or nested only in module-level `if` / `try` blocks (`if
/// TYPE_CHECKING:`, `try: ... except ImportError: ...`). An import inside a
/// `def`, a `class` or a loop is no re-export.
fn module_level(stmt: Node) -> bool {
    let mut node = stmt;
    while let Some(p) = node.parent() {
        match p.kind() {
            "module" => return true,
            "block"
            | "if_statement"
            | "elif_clause"
            | "else_clause"
            | "try_statement"
            | "except_clause"
            | "except_group_clause"
            | "finally_clause" => node = p,
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
#[path = "python_tests.rs"]
mod tests;
