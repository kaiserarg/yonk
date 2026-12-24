//! A call without `await` that one side adds to a TypeScript or JavaScript
//! function the other side makes `async` (bead yonk-z9wn5.19): the merge then
//! uses a promise as if it were the result. The call is in the file that
//! declares the function or in one that imports it by name.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is top-level, declared once, and sync in base and on the
//!   calling side. It must not have returned a promise already; when its
//!   return type doesn't settle that, only a use that makes no sense on a
//!   promise counts (see [`Returns`]).
//! - The call is the whole value of a `const` or `let` variable, and every
//!   mention of that variable is on a short list of uses that need the plain
//!   value ([`needs_value`]). `await h`, `return h`, `g(h)`, `[h]`, `{ h }`,
//!   `h.then(..)`, `x = h` and anything unknown are not on it. The one call
//!   on it is `r.searchParams.set('key', h)`, or `append`, on a `const r = new
//!   URL(..)`: it turns `h` into a string, so nothing can await it later
//!   ([`is_url_param`]).
//! - The function's name has no other meaning in the calling file, and that
//!   file mocks no module.
//! - An import names the declaring file by a relative path, or as
//!   `<pkg>/dist/<rest>` when that file is `packages/<pkg>/src/<rest>`
//!   ([`is_built_from`]), and no other file of the merge fits it.
//!
//! Limits: a result used without a variable (`f().x`, `if (f())`), methods,
//! default and namespace imports, `require`, barrel files, other package
//! imports and path aliases are not reported. Files the merge did not change are not seen.
//!
//! The kind is [`FindingKind::ArityMismatch`], the one for a call that no
//! longer fits its function: the merge acts on a `BrokenReference` as if the
//! name were gone.

use super::keys_ecma::resolves_to;
use super::{
    mentions, node_field, plain_string, unwrapped, uses_ts, FileAnalysis, Finding, FindingKind,
    MergeSide, BASE, MERGED,
};
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, out);
        }
    }
}

/// Report calls to the functions of `files[home]` that `side` made async.
fn check_home(
    files: &[FileAnalysis],
    home: usize,
    side: MergeSide,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let d = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    if !uses_ts(d.lang)
        || d.src[x] == d.src[BASE]
        || !d.src[x].contains("async")
        || !d.src[MERGED].contains("async")
        || !(0..4).all(|v| d.tree_ok(v))
    {
        return None;
    }
    let functions = |v: usize| Some(functions(&*d.tree(v)?, d.src[v]));
    let (after, merged) = (functions(x)?, functions(MERGED)?);
    if !after.iter().any(|f| f.is_async) {
        return None;
    }
    let (base, calling) = (functions(BASE)?, functions(y)?);
    for made in after.iter().filter(|f| f.is_async) {
        let name = made.name;
        let is_async = |all: &[Function]| only(all, name).map(|f| f.is_async);
        if only(&after, name).is_none()
            || is_async(&merged) != Some(true)
            || is_async(&base) != Some(false)
        {
            continue;
        }
        let Some(was) = only(&calling, name).filter(|f| !f.is_async) else {
            continue;
        };
        let returns = returns(was, made);
        if returns == Returns::Promise {
            continue;
        }
        let target = Target {
            files,
            home,
            name,
            known: returns == Returns::Value,
        };
        let exported = exports(&*d.tree(MERGED)?, d.src[MERGED], name);
        for (i, f) in files.iter().enumerate() {
            if i != home && !exported {
                continue;
            }
            if let Some(count) = target.added(i, x, y) {
                out.push(finding(f.path, name, side, count));
            }
        }
    }
    Some(())
}

fn finding(path: Option<&str>, name: &str, side: MergeSide, count: usize) -> Finding {
    let (calls, use_) = if count == 1 {
        ("call", "uses its")
    } else {
        ("calls", "use their")
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "`{name}` was made async by {}, but {} added {count} {calls} that {use_} result \
             without `await`",
            side.name(),
            side.other().name(),
        ),
    }
}

/// A top-level function of one version of a file.
struct Function<'a> {
    name: &'a str,
    is_async: bool,
    generic: bool,
    /// The type after the `:`, if annotated.
    returns: Option<&'a str>,
    /// The return type can't be a promise, whatever its names mean.
    plain: bool,
    /// The `T` of a `Promise<T>` return type.
    promised: Option<&'a str>,
    text: &'a str,
}

/// The function called `name`, if there is exactly one.
fn only<'f, 'a>(all: &'f [Function<'a>], name: &str) -> Option<&'f Function<'a>> {
    let mut named = all.iter().filter(|f| f.name == name);
    let first = named.next()?;
    named.next().is_none().then_some(first)
}

/// Top-level `function f` and `const f = ..` functions. Other bindings of the
/// same name are left to [`Target::calls`], which gives up on them.
fn functions<'a>(tree: &Tree, src: &'a str) -> Vec<Function<'a>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for child in root.named_children(&mut c) {
        let declaration = match child.kind() {
            "export_statement" => child.child_by_field_name("declaration"),
            _ => Some(child),
        };
        let Some(declaration) = declaration else {
            continue;
        };
        match declaration.kind() {
            "function_declaration" => out.extend(function(declaration, declaration, src)),
            "lexical_declaration" if node_field(declaration, "kind", src) == Some("const") => {
                let mut c = declaration.walk();
                for declarator in declaration.named_children(&mut c) {
                    // An annotation says more about the result than the value.
                    if declarator.child_by_field_name("type").is_some() {
                        continue;
                    }
                    let value = declarator
                        .child_by_field_name("value")
                        .map(unwrapped)
                        .filter(|v| matches!(v.kind(), "arrow_function" | "function_expression"));
                    out.extend(value.and_then(|v| function(declarator, v, src)));
                }
            }
            _ => {}
        }
    }
    out
}

/// The function `node`, named by `named`.
fn function<'a>(named: Node, node: Node, src: &'a str) -> Option<Function<'a>> {
    let name = named
        .child_by_field_name("name")
        .filter(|n| n.kind() == "identifier")?;
    let returns = node
        .child_by_field_name("return_type")
        .filter(|r| r.kind() == "type_annotation")
        .and_then(|r| r.named_child(0));
    let promised = returns
        .filter(|r| r.kind() == "generic_type" && node_field(*r, "name", src) == Some("Promise"))
        .and_then(|r| r.child_by_field_name("type_arguments"))
        .filter(|a| a.named_child_count() == 1)
        .and_then(|a| a.named_child(0));
    let text = |n: Node| src.get(n.byte_range());
    Some(Function {
        name: text(name)?,
        is_async: has_child(node, "async"),
        generic: node.child_by_field_name("type_parameters").is_some(),
        returns: returns.and_then(text),
        plain: returns.is_some_and(|r| is_plain(r, src)),
        promised: promised.and_then(text),
        text: text(node)?,
    })
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == kind);
    found
}

/// Whether type `node` is made of primitives, literals and arrays only.
fn is_plain(node: Node, src: &str) -> bool {
    let mut left = vec![node];
    while let Some(node) = left.pop() {
        match node.kind() {
            "predefined_type" => {
                let text = src.get(node.byte_range());
                if !matches!(
                    text,
                    Some("string" | "number" | "boolean" | "symbol" | "void")
                ) {
                    return false;
                }
            }
            "literal_type" | "array_type" | "tuple_type" => {}
            "union_type" | "parenthesized_type" => {
                let mut c = node.walk();
                left.extend(node.named_children(&mut c));
            }
            _ => return false,
        }
    }
    true
}

/// What the function returned before it was made async.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Returns {
    /// Perhaps a promise already, so `async` changed nothing for callers.
    Promise,
    /// Not a promise: any use of the plain value is broken.
    Value,
    /// Not known: only a use that a promise never supports is broken.
    Unknown,
}

/// `was` is the calling side's sync version, `made` the async one.
fn returns(was: &Function, made: &Function) -> Returns {
    if may_be_promise(was.text) || was.text.contains("import(") {
        return Returns::Promise;
    }
    // `T` became `Promise<T>`: the author says `T` is the plain value.
    let wrapped = match (was.returns, made.promised) {
        (Some(t), Some(promised)) => {
            !was.generic
                && !matches!(t, "any" | "unknown" | "object" | "{}")
                && !t.contains("ReturnType")
                && t.split_whitespace().eq(promised.split_whitespace())
        }
        _ => false,
    };
    if was.plain || wrapped {
        Returns::Value
    } else {
        Returns::Unknown
    }
}

/// Whether `text` names a promise type or class.
fn may_be_promise(text: &str) -> bool {
    ["Promise", "Thenable", "Awaitable"]
        .iter()
        .any(|t| text.contains(t))
}

/// Function `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// The function is known to have returned a plain value.
    known: bool,
}

impl Target<'_, '_> {
    /// How many broken calls version `y` added to file `i` that version `x`,
    /// with the async function, does not have. `None` if none or unknown.
    fn added(&self, i: usize, x: usize, y: usize) -> Option<usize> {
        let merged = self.broken_calls(i, MERGED).filter(|&n| n > 0)?;
        let count = merged.checked_sub(self.broken_calls(i, x)?)?;
        (count > 0 && self.broken_calls(i, y)? > self.broken_calls(i, BASE)?).then_some(count)
    }

    /// Calls in version `v` of file `i` whose result is used as a plain value
    /// and never as a promise; `None` if the file can't be judged.
    fn broken_calls(&self, i: usize, v: usize) -> Option<usize> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if !uses_ts(f.lang) || !mentions(src, self.name) {
            return Some(0);
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        if i == self.home {
            return self.calls(tree, src, self.name, true);
        }
        let mut count = 0;
        for (local, source) in imports(tree, src, self.name) {
            if self.is_home(f.path, source) {
                // The import may be a mock's stand-in.
                if [".mock", ".doMock", "mockModule"]
                    .iter()
                    .any(|m| src.contains(m))
                {
                    return None;
                }
                count += self.calls(tree, src, local, false)?;
            }
        }
        Some(count)
    }

    /// Whether `source`, imported in the file at `importer`, is the declaring
    /// file and no other file of the merge.
    fn is_home(&self, importer: Option<&str>, source: &str) -> bool {
        let names = |f: &FileAnalysis| {
            uses_ts(f.lang)
                && (resolves_to(importer, source, f.path) == Some(true)
                    || is_built_from(source, f.path))
        };
        self.files.get(self.home).is_some_and(names)
            && self.files.iter().filter(|f| names(f)).count() == 1
    }

    /// Broken calls of `local` in one file; `None` if the name may mean
    /// something else somewhere in it.
    fn calls(&self, tree: &Tree, src: &str, local: &str, home: bool) -> Option<usize> {
        let mut count = 0;
        let mut declared = 0;
        let known = all_nodes(tree.root_node(), |node| {
            if !is_name(node, src, local) {
                return true;
            }
            if node.kind() == "shorthand_property_identifier" {
                return true; // `{ f }` only reads it.
            }
            let Some(parent) = node.parent().filter(|_| node.kind() == "identifier") else {
                return false;
            };
            match parent.kind() {
                "call_expression" => {
                    if self.is_broken(parent, src) {
                        count += 1;
                    }
                    true
                }
                "function_declaration" | "variable_declarator"
                    if is_field(parent, "name", node) =>
                {
                    declared += 1;
                    home && declared == 1 && is_top_level(parent)
                }
                "variable_declarator" => true,
                "assignment_expression" => is_field(parent, "right", node),
                "import_specifier"
                | "export_specifier"
                | "arguments"
                | "array"
                | "pair"
                | "return_statement"
                | "member_expression"
                | "binary_expression"
                | "ternary_expression"
                | "parenthesized_expression"
                | "type_query" => true,
                _ => false,
            }
        });
        known.then_some(count)
    }

    /// Whether the result of `call` goes into a variable that is only used as
    /// a plain value.
    fn is_broken(&self, call: Node, src: &str) -> bool {
        self.broken_scope(call, src).is_some_and(|(name, scope)| {
            let (mut any, mut strong) = (false, false);
            let Some(local) = src.get(name.byte_range()) else {
                return false;
            };
            all_nodes(scope, |node| {
                if node.id() == name.id() || !is_name(node, src, local) {
                    return true;
                }
                match needs_value(node, src) {
                    Some(needs) => {
                        any = true;
                        strong |= needs == Needs::Always;
                        true
                    }
                    None => false,
                }
            }) && (strong || (any && self.known))
        })
    }

    /// The variable `call` is the whole value of, and the node it is scoped
    /// to.
    fn broken_scope<'t>(&self, call: Node<'t>, src: &str) -> Option<(Node<'t>, Node<'t>)> {
        if has_child(call, "?.") || has_child(call, "optional_chain") {
            return None;
        }
        let (value, declarator) = outermost(call, false);
        let declarator = declarator
            .filter(|d| d.kind() == "variable_declarator" && is_field(*d, "value", value))?;
        let name = declarator
            .child_by_field_name("name")
            .filter(|n| n.kind() == "identifier")?;
        if node_field(declarator, "type", src).is_some_and(may_be_promise) {
            return None;
        }
        // Not `var`, which outlives its block.
        let declaration = declarator
            .parent()
            .filter(|d| d.kind() == "lexical_declaration")?;
        let around = declaration.parent()?;
        let scope = match around.kind() {
            "statement_block" | "program" | "for_statement" => around,
            "switch_case" | "switch_default" => around.parent()?,
            _ => return None, // Also `export const h = f()`.
        };
        Some((name, scope))
    }
}

/// Whether `test` holds for `root` and every node under it; stops at the first
/// for which it doesn't. Iterative: deep trees must not overflow the stack.
fn all_nodes<'t>(root: Node<'t>, mut test: impl FnMut(Node<'t>) -> bool) -> bool {
    let mut cursor = root.walk();
    loop {
        if !test(cursor.node()) {
            return false;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return true;
            }
        }
    }
}

/// Whether `node` is `name` as a value, or the name of a class, which
/// TypeScript's grammar makes a type.
fn is_name(node: Node, src: &str, name: &str) -> bool {
    let kind = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => is_class_name(node),
        _ => false,
    };
    kind && src.get(node.byte_range()) == Some(name)
}

fn is_class_name(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        matches!(
            p.kind(),
            "class_declaration" | "abstract_class_declaration" | "class"
        ) && is_field(p, "name", node)
    })
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// Whether the function declaration or declarator `node` is a statement of the
/// module, exported or not.
fn is_top_level(node: Node) -> bool {
    let statement = match node.kind() {
        "variable_declarator" => node.parent(),
        _ => Some(node),
    };
    let around = match statement.and_then(|s| s.parent()) {
        Some(e) if e.kind() == "export_statement" => e.parent(),
        around => around,
    };
    around.is_some_and(|p| p.kind() == "program")
}

/// `node` with the parentheses and `!` around it (with `casts`, also `as T`,
/// `satisfies T` and `<T>`), and the parent of that.
fn outermost(mut node: Node, casts: bool) -> (Node, Option<Node>) {
    loop {
        let parent = node.parent();
        match parent.map(|p| (p, p.kind())) {
            Some((p, "parenthesized_expression" | "non_null_expression")) => node = p,
            Some((p, "as_expression" | "satisfies_expression" | "type_assertion")) if casts => {
                node = p;
            }
            _ => return (node, parent),
        }
    }
}

/// How sure it is that a use needs the plain value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// It makes no sense on a promise.
    Always,
    /// It does on something that may be a promise, such as `if (h)`.
    IfValue,
}

/// How the use `node` of a variable needs a plain value; `None` if the value
/// may be a promise there, or may be handed on to code that awaits it.
fn needs_value(node: Node, src: &str) -> Option<Needs> {
    if node.kind() != "identifier" {
        return None;
    }
    let (node, parent) = outermost(node, false);
    let parent = parent?;
    match parent.kind() {
        "member_expression" => {
            let property = node_field(parent, "property", src)?;
            (is_field(parent, "object", node)
                && is_value_member(property)
                && !is_written(parent, src))
            .then_some(Needs::Always)
        }
        "subscript_expression" => {
            let index = parent.child_by_field_name("index")?;
            let reads = match index.kind() {
                "number" => true,
                "string" => plain_string(index, src).is_some_and(is_value_member),
                _ => false,
            };
            (is_field(parent, "object", node) && reads && !is_written(parent, src))
                .then_some(Needs::Always)
        }
        "binary_expression" => match node_field(parent, "operator", src)? {
            "+" | "-" | "*" | "/" | "%" | "**" | "<" | ">" | "<=" | ">=" => Some(Needs::Always),
            "===" | "!==" | "==" | "!=" => {
                let left = parent.child_by_field_name("left")?;
                let other = if left.id() == node.id() {
                    parent.child_by_field_name("right")?
                } else {
                    left
                };
                Some(match unwrapped(other).kind() {
                    "string" | "number" | "template_string" => Needs::Always,
                    _ => Needs::IfValue,
                })
            }
            _ => None,
        },
        // A tag gets the value itself.
        "template_substitution" => {
            let tagged = parent
                .parent()
                .and_then(|t| t.parent())
                .is_some_and(|p| p.kind() == "call_expression");
            (!tagged).then_some(Needs::Always)
        }
        "unary_expression" => {
            (node_field(parent, "operator", src) == Some("!")).then_some(Needs::IfValue)
        }
        "if_statement" | "while_statement" | "ternary_expression" => {
            is_field(parent, "condition", node).then_some(Needs::IfValue)
        }
        "arguments" => is_url_param(parent, node, src).then_some(Needs::Always),
        _ => None,
    }
}

/// Whether `node` is the value in `r.searchParams.set('key', node)`, or
/// `append`, with `r` a `const` that holds a `new URL(..)`. Unlike other calls
/// this one can't hand a promise on: it turns its argument into a string.
fn is_url_param(arguments: Node, node: Node, src: &str) -> bool {
    url_receiver(arguments, node, src).is_some_and(|(call, r)| is_url(call, r, src))
}

/// The call `r.searchParams.set('key', node)` that `arguments` belongs to, and
/// the name of `r`.
fn url_receiver<'t, 'a>(
    arguments: Node<'t>,
    node: Node,
    src: &'a str,
) -> Option<(Node<'t>, &'a str)> {
    let optional = |n: Node| has_child(n, "?.") || has_child(n, "optional_chain");
    let is_value = arguments.named_child_count() == 2
        && arguments.named_child(0)?.kind() == "string"
        && arguments.named_child(1)?.id() == node.id();
    let call = arguments
        .parent()
        .filter(|c| is_value && c.kind() == "call_expression" && !optional(*c))?;
    let member = |n: Node<'t>| {
        (n.kind() == "member_expression" && !optional(n))
            .then(|| {
                Some((
                    n.child_by_field_name("object")?,
                    node_field(n, "property", src)?,
                ))
            })
            .flatten()
    };
    let (params, method) = member(call.child_by_field_name("function")?)?;
    let (receiver, property) = member(params)?;
    (matches!(method, "set" | "append")
        && property == "searchParams"
        && receiver.kind() == "identifier")
        .then(|| src.get(receiver.byte_range()))
        .flatten()
        .map(|r| (call, r))
}

/// Whether `r` at `node` is certainly a `const` set to a `new URL(..)`, with
/// the global `URL`.
fn is_url(node: Node, r: &str, src: &str) -> bool {
    let mut declared = None;
    let mut root = node;
    while let Some(parent) = root.parent() {
        root = parent;
        if declared.is_none() && matches!(root.kind(), "statement_block" | "program") {
            declared = constant(root, r, src).map(|d| (root, d));
        }
    }
    let Some((scope, declarator)) = declared else {
        return false;
    };
    let is_new_url = declarator.child_by_field_name("value").is_some_and(|v| {
        v.kind() == "new_expression" && node_field(v, "constructor", src) == Some("URL")
    });
    is_new_url
        // Any other mention may be a second `r` that hides this one.
        && all_nodes(scope, |n| {
            !is_name(n, src, r)
                || n.parent().is_some_and(|p| match p.kind() {
                    "variable_declarator" => {
                        p.id() == declarator.id() && is_field(p, "name", n)
                    }
                    "arguments" | "template_substitution" => true,
                    "member_expression" => is_field(p, "object", n),
                    _ => false,
                })
        })
        && all_nodes(root, |n| {
            !is_name(n, src, "URL")
                || n.parent().is_some_and(|p| match p.kind() {
                    "new_expression" => is_field(p, "constructor", n),
                    "member_expression" => is_field(p, "object", n),
                    _ => false,
                })
        })
}

/// The declarator of `const name` that is a statement of `block` itself.
fn constant<'t>(block: Node<'t>, name: &str, src: &str) -> Option<Node<'t>> {
    let mut c = block.walk();
    for statement in block.named_children(&mut c) {
        let declaration = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(declaration) = declaration.filter(|d| {
            d.kind() == "lexical_declaration" && node_field(*d, "kind", src) == Some("const")
        }) else {
            continue;
        };
        let mut c = declaration.walk();
        let found = declaration.named_children(&mut c).find(|d| {
            d.kind() == "variable_declarator" && node_field(*d, "name", src) == Some(name)
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Whether member `name` is not one a promise has.
fn is_value_member(name: &str) -> bool {
    !matches!(name, "then" | "catch" | "finally")
}

/// Whether the member access `node` may be assigned to or deleted.
fn is_written(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, true) else {
        return true;
    };
    match parent.kind() {
        "assignment_expression"
        | "augmented_assignment_expression"
        | "for_in_statement"
        | "assignment_pattern"
        | "object_assignment_pattern" => is_field(parent, "left", node),
        "pair_pattern" => is_field(parent, "value", node),
        "array_pattern" | "object_pattern" | "rest_pattern" | "update_expression" => true,
        "unary_expression" => node_field(parent, "operator", src) == Some("delete"),
        _ => false,
    }
}

/// Whether the module exports its own `name` under that name.
fn exports(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter(|n| {
            n.kind() == "export_statement"
                && n.child_by_field_name("source").is_none()
                && !has_child(*n, "default")
        })
        .any(|statement| {
            let mut c = statement.walk();
            let found = statement.named_children(&mut c).any(|part| {
                let item = match part.kind() {
                    "function_declaration" => return node_field(part, "name", src) == Some(name),
                    "lexical_declaration" => "variable_declarator",
                    "export_clause" => "export_specifier",
                    _ => return false,
                };
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == item
                        && n.child_by_field_name("alias").is_none()
                        && node_field(n, "name", src) == Some(name)
                });
                found
            });
            found
        });
    found
}

/// The local names a file's `import { name }` and `import { name as local }`
/// bind, each with the module it comes from.
fn imports<'a>(tree: &Tree, src: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
            .unwrap_or_default();
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                for spec in named.named_children(&mut c) {
                    if spec.kind() == "import_specifier"
                        && node_field(spec, "name", src) == Some(name)
                    {
                        let local = node_field(spec, "alias", src)
                            .or_else(|| node_field(spec, "name", src));
                        out.extend(local.map(|l| (l, source)));
                    }
                }
            }
        }
    }
    out
}

/// Whether `source` is `<pkg>/dist/<rest>`, the built form of the file `home`
/// at `packages/<pkg>/src/<rest>`: the usual monorepo layout, from the
/// repository root.
fn is_built_from(source: &str, home: Option<&str>) -> bool {
    let parts = || {
        let (package, path) = source.split_once('/')?;
        let rest = path.strip_prefix("dist/")?;
        let source = home?.strip_prefix("packages/")?.strip_prefix(package)?;
        Some((package, rest, stem(source.strip_prefix("/src/")?)))
    };
    parts().is_some_and(|(package, rest, home)| {
        !package.is_empty()
            && !package.starts_with(['.', '@'])
            && !rest.split('/').any(|p| matches!(p, "" | "." | ".."))
            && (home == stem(rest) || home.strip_suffix("/index") == Some(rest))
    })
}

/// `path` without a JavaScript or TypeScript extension.
fn stem(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs")) => stem,
        _ => path,
    }
}
