//! A call without `await` that one side adds to a TypeScript or JavaScript
//! function the other side makes `async` (bead yonk-z9wn5.19): the merge then
//! uses a promise as if it were the result. The call is in the file that
//! declares the function or in one that imports it by name. The same goes for
//! a call `s.load()` of a class method that became `async` (yonk-1lp83.57),
//! for `a.run() + 1` after `import * as a from './a'` (yonk-1lp83.112), for
//! `run() + 1` after `import { run } from './a'` (yonk-1lp83.159), and for
//! `this.run() + 1` and `k.run() + 1` after `const k = new K()`
//! (yonk-1lp83.160), and for `new K().run() + 1`, and `run() + 1` after
//! `import run from './a'` (yonk-1lp83.295). Such a call is also reported when
//! its result is used at once in a way no promise allows (yonk-1lp83.366):
//! `run().x`, `const { x } = run()`, `[...run()]` and `for (const x of run())`.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is top-level, declared once, and sync in base and on the
//!   calling side. It must not have returned a promise already; when its
//!   return type doesn't settle that, nor a body that returns only plain
//!   values ([`plain_body`]), only a use that makes no sense on a promise
//!   counts (see [`Returns`]).
//! - The call is a condition itself, as in `if (f())`, `f() ? a : b` or `!f()`
//!   ([`is_condition`]), and the function is known to have returned a plain
//!   value: a promise is always truthy. Or the call is the whole value of a
//!   `const` or `let` variable, and every mention of that variable is on a
//!   short list of uses that need the plain value ([`needs_value`]). `await h`,
//!   `return h`, `g(h)`, `[h]`, `{ h }`, `h.then(..)`, `x = h` and anything
//!   unknown are not on it. The one call on it is
//!   `r.searchParams.set('key', h)`, or `append`, on a `const r = new URL(..)`:
//!   it turns `h` into a string, so nothing can await it later
//!   ([`is_url_param`]). Or the call of an imported function or of a method is
//!   itself an operand that must be plain, as in `run() + 1`, `s.run() > 1` or
//!   `run() === 1` ([`Target::is_broken_operand`]). Or such a call is read,
//!   destructured, spread into an array or looped over itself
//!   ([`is_direct_use`]). The members read must not be `then`, `catch` or
//!   `finally`. `for await`, `{ ...run() }` and `run().x = 1` don't count.
//! - The function's name has no other meaning in the calling file, and that
//!   file mocks no module.
//! - An import names the declaring file by a relative path, or as
//!   `<pkg>/dist/<rest>` when that file is `packages/<pkg>/src/<rest>`
//!   ([`is_built_from`]), and no other file of the merge fits it.
//!
//! A default import, `import go from './a'` or `import { default as go }`,
//! counts like one by name if the default export is the function itself in all
//! four versions: the file's only `export default`, written as
//! `export default function run() {..}` ([`is_default`]).
//!
//! Through a namespace import the same uses count: a condition, an operand
//! (`a.run() + 1`), a direct use (`a.run().x`), or a variable that is only used
//! as a plain value (`const h = a.run()`, by the same [`needs_value`]). Every
//! mention of the namespace's name in the file is its import, the object of a
//! member access that is only read (`a.run`), or the module of a type (`a.T`).
//! So a shadowed, reassigned or handed on `a`, or an `a[k]`, silences the file
//! ([`Target::namespace_calls`]).
//!
//! For a method, also:
//!
//! - Its class is the only thing of its name in its file, and the method is
//!   declared once per version, without `static`, `private`, `protected`,
//!   `abstract` or a decorator. It is known to have returned a plain value,
//!   whatever the use.
//! - The receiver is a parameter or a `const` or `let` variable annotated with
//!   exactly the class, or a `const` without a type whose value is exactly
//!   `new K(..)`. Nothing in its scope may rebind its name ([`is_read`]) or
//!   replace the method.
//! - Or the receiver is `this` where it is certainly an instance of the class
//!   ([`is_instance`]): in a method, accessor or field that isn't static, also
//!   inside arrow functions. Nothing in the file may assign to a member of the
//!   method's name.
//! - Or the receiver is `new K(..)` itself. Nothing in the calling file may
//!   assign to a member of the method's name.
//! - `new K(..)` and `this` count only if the class has no base class in any
//!   version, and no derived class in the merge, whatever its base, has a
//!   member of the method's name ([`overridden`]).
//! - The class's name means the class everywhere in the calling file
//!   ([`is_class_use`]).
//!
//! The helpers for classes and receivers mirror those of `member_kind_ecma.rs`;
//! a fix to one belongs in the other too.
//!
//! Limits: a call inside `&&` or `||`, methods whose old return type isn't
//! known to be plain, methods on a receiver without a written type that is no
//! such `const`, `this` or `new K(..)` (`let k = new K()`, `const self = this`,
//! `this` in an object literal), those on `this` and `new K()` in a class with
//! a base or with an override as above, fields that hold a function, `require`,
//! barrel files, other package imports and path aliases are not reported. Nor
//! is a default export in any other form (`export default run;`, `export { run
//! as default }`, an arrow function, a wrapped value, a function without a name
//! or with overloads, a class and its methods), or a call `a.default()`. Nor is
//! a direct operand or use (`f() + 1`, `f().x`) of a function that is declared
//! in the same file. Of the direct uses, `f()[0]`, `const [a] = f()`,
//! `g(...f())`, `({ x } = f())`, a pattern with a type or a computed key, and a
//! cast (`(f() as T).x`) are missed. Through a namespace, `${a.run()}` and
//! `a['run']()` are missed. When a side only moves the import of an old call
//! from another module to the declaring file, `const h = run()` and `if
//! (run())` are reported, but `run() + 1`, `run().x` and every use through a
//! namespace are not: the old module may be a barrel file that gave the same
//! function. For a default import that goes for an old call of anything
//! imported by name. Files the merge did not change are not seen, so neither is
//! a subclass in one of them.
//!
//! The kind is [`FindingKind::ArityMismatch`], the one for a call that no
//! longer fits its function: the merge acts on a `BrokenReference` as if the
//! name were gone.
//!
//! Cost: changed methods are found from the entities alone. Only when a side
//! did make one async, and the other side changed a file that names the class
//! and the method, is a syntax tree read for them, one at a time. The same goes
//! for the search for overrides, which reads only files that have an `extends`
//! and name the method. Files are searched for a namespace import only once a
//! function was made async, and only if the calling side changed them and their
//! merged text has a `* as`. The default export is looked up only then too, and
//! only if it is such a function are files read that have an `import` but not the
//! function's name: a default import may call it anything.

use super::keys_ecma::resolves_to;
use super::{
    count, mentions, node_field, plain_string, unwrapped, uses_ts, FileAnalysis, Finding,
    FindingKind, MergeSide, BASE, MERGED,
};
use crate::{Entity, EntityKind};
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, out);
            check_methods(files, home, side, out);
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
        let mut returns = returns(was, made);
        if returns == Returns::Promise {
            continue;
        }
        if returns == Returns::Unknown && was.returns.is_none() {
            let tree = d.tree(y)?;
            let node = tree
                .root_node()
                .named_descendant_for_byte_range(was.range.start, was.range.end);
            if node.is_some_and(|n| plain_body(n, d.src[y])) {
                returns = Returns::Value;
            }
        }
        let target = Target {
            files,
            home,
            name,
            member: None,
            own: false,
            known: returns == Returns::Value,
            exported: exports(&*d.tree(MERGED)?, d.src[MERGED], name),
            default: (0..4).all(|v| {
                d.src[v].contains("default")
                    && d.tree(v).is_some_and(|t| is_default(&t, d.src[v], name))
            }),
        };
        for (i, f) in files.iter().enumerate() {
            if i != home && !target.exported && !target.default {
                continue;
            }
            // Either may be unknown without casting doubt on the other.
            let by_name = target.added(i, x, y);
            let by_namespace = target
                .exported
                .then(|| target.added_by_namespace(i, x, y))
                .flatten();
            if by_name.is_some() || by_namespace.is_some() {
                let count = by_name.unwrap_or(0) + by_namespace.unwrap_or(0);
                out.push(finding(f.path, name, side, count));
            }
        }
    }
    Some(())
}

/// Report calls to the class methods of `files[home]` that `side` made async.
fn check_methods(
    files: &[FileAnalysis],
    home: usize,
    side: MergeSide,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let d = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    for (class, member) in methods_made_async(d, x, y) {
        let users: Vec<usize> = (0..files.len())
            .filter(|&i| {
                let f = &files[i];
                uses_ts(f.lang)
                    && f.src[y] != f.src[BASE]
                    && f.src[MERGED] != f.src[x]
                    && mentions(f.src[MERGED], member)
                    && mentions(f.src[MERGED], class)
            })
            .collect();
        // Another file may add to the class.
        let augmented = || {
            files.iter().any(|f| {
                let text = f.src[MERGED];
                (text.contains("declare module") || text.contains("declare global"))
                    && mentions(text, class)
            })
        };
        if users.is_empty() || augmented() {
            continue;
        }
        let Some(no_base) = returned_value(d, class, member, x, y) else {
            continue;
        };
        let exported = users.iter().any(|&i| i != home)
            && d.tree(MERGED)
                .is_some_and(|t| exports(&t, d.src[MERGED], class));
        let target = Target {
            files,
            home,
            name: class,
            member: Some(member),
            own: no_base && !overridden(files, member),
            known: true,
            exported: false,
            default: false,
        };
        for i in users {
            if i != home && !exported {
                continue;
            }
            if let Some(count) = target.added(i, x, y) {
                let name = format!("{class}.{member}");
                out.push(finding(files[i].path, &name, side, count));
            }
        }
    }
    Some(())
}

/// The class and name of each method of `d` that is async in version `x` and
/// the merge and sync in base and version `y`, judged by the entities only.
fn methods_made_async<'f>(d: &'f FileAnalysis, x: usize, y: usize) -> Vec<(&'f str, &'f str)> {
    let mut out = Vec::new();
    if !uses_ts(d.lang)
        || d.src[x] == d.src[BASE]
        || !d.src[x].contains("async")
        || !d.src[MERGED].contains("async")
        || !(0..4).all(|v| d.tree_ok(v))
    {
        return out;
    }
    // Of a repeated name any one does: exactly one is wanted below.
    let members = |v: usize| -> HashMap<&'f str, &'f Entity> {
        d.entities[v]
            .iter()
            .filter(|e| e.kind == EntityKind::Method)
            .map(|e| (e.name.as_str(), e))
            .collect()
    };
    let is_async = |v: usize, e: &Entity| d.src[v].get(e.span.clone()).and_then(method_async);
    // Each version is only listed once it is needed.
    let (mut base, mut others) = (None, None);
    for e in d.entities[x].iter() {
        if e.kind != EntityKind::Method || is_async(x, e) != Some(true) {
            continue;
        }
        let name = e.name.as_str();
        let was_sync = |v: usize, all: &HashMap<&str, &Entity>| {
            all.get(name).and_then(|e| is_async(v, e)) == Some(false)
        };
        if !was_sync(BASE, base.get_or_insert_with(|| members(BASE))) {
            continue;
        }
        let Some((class, member)) = name
            .split_once('.')
            .filter(|(c, m)| is_identifier(c) && is_identifier(m))
        else {
            continue;
        };
        let (calling, merged) = others.get_or_insert_with(|| (members(y), members(MERGED)));
        if was_sync(y, calling)
            && merged.get(name).and_then(|e| is_async(MERGED, e)) == Some(true)
            && d.defs
                .iter()
                .all(|defs| count(defs, class) == 1 && count(defs, name) == 1)
        {
            out.push((class, member));
        }
    }
    out
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn is_identifier(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(is_ident_char)
}

/// `text` without the whitespace and comments it starts with; `None` if one
/// doesn't end.
fn skip_comments(text: &str) -> Option<&str> {
    let mut rest = text.trim_start();
    loop {
        rest = if let Some(line) = rest.strip_prefix("//") {
            line.split_once('\n').map_or("", |(_, r)| r)
        } else if let Some(block) = rest.strip_prefix("/*") {
            block.split_once("*/")?.1
        } else {
            return Some(rest);
        }
        .trim_start();
    }
}

/// Whether the method whose source is `text` is async. `None` for a member that
/// is no method, one this check leaves alone (`static`, not public, a getter or
/// generator, decorated, ..), and anything that can't be read.
fn method_async(text: &str) -> Option<bool> {
    let mut rest = skip_comments(text)?;
    let mut is_async = false;
    loop {
        let end = rest.find(|c| !is_ident_char(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        if word.is_empty() {
            return None;
        }
        let after = skip_comments(after)?;
        // A modifier only if a name follows: `async()` is a name.
        if after.starts_with(|c| is_ident_char(c) || matches!(c, '*' | '[' | '\'' | '"' | '#')) {
            match word {
                "public" | "override" => {}
                "async" => is_async = true,
                _ => return None,
            }
            rest = after;
            continue;
        }
        return after.starts_with(['(', '<']).then_some(is_async);
    }
}

/// Whether the trees of `d` confirm that `class.member` was made async, and
/// that it returned a plain value before; `None` if not. Otherwise whether the
/// class has no base class in any version.
fn returned_value(d: &FileAnalysis, class: &str, member: &str, x: usize, y: usize) -> Option<bool> {
    let version = |v: usize| {
        let tree = d.tree(v)?;
        let src = d.src[v];
        let node = top_level_class(&tree, src, class)?;
        let method = only_method(node, src, member)?;
        let mut f = function(method, method, src)?;
        f.generic |= node.child_by_field_name("type_parameters").is_some();
        let plain = v == y && f.returns.is_none() && plain_body(method, src);
        (f.is_async == (v == x || v == MERGED)).then_some((f, plain, !has_base(node)))
    };
    let (_, _, base_alone) = version(BASE)?;
    let (_, _, merged_alone) = version(MERGED)?;
    let (was, plain, was_alone) = version(y)?;
    let (made, _, made_alone) = version(x)?;
    let is_value = match returns(&was, &made) {
        Returns::Promise => false,
        Returns::Value => true,
        Returns::Unknown => plain,
    };
    is_value.then_some(base_alone && merged_alone && was_alone && made_alone)
}

/// Whether `class` extends something. JavaScript's grammar has the base class
/// itself in the heritage, TypeScript's an `extends_clause`.
fn has_base(class: Node) -> bool {
    let mut c = class.walk();
    let found = class
        .named_children(&mut c)
        .filter(|n| n.kind() == "class_heritage")
        .any(|heritage| {
            let mut c = heritage.walk();
            let found = heritage
                .named_children(&mut c)
                .any(|n| !matches!(n.kind(), "implements_clause" | "comment"));
            found
        });
    found
}

/// Whether a derived class in the merge may have its own `member`. What it
/// extends isn't followed: it may do so through another class or an alias.
fn overridden(files: &[FileAnalysis], member: &str) -> bool {
    files.iter().any(|f| {
        let src = f.src[MERGED];
        if !uses_ts(f.lang) || !src.contains("extends") || !mentions(src, member) {
            return false;
        }
        let tree = f.tree_ok(MERGED).then(|| f.tree(MERGED)).flatten();
        let Some(tree) = tree else {
            return true;
        };
        !all_nodes(tree.root_node(), |node| {
            !((is_class(node) || node.kind() == "class")
                && has_base(node)
                && declares_member(node, src, member))
        })
    })
}

/// Whether `class` has a member `name` of any kind, or sets one on `this`:
/// `constructor(public name)` and `this.name = ..` do.
fn declares_member(class: Node, src: &str, name: &str) -> bool {
    let Some(body) = class.child_by_field_name("body") else {
        return true;
    };
    !all_nodes(body, |node| match node.kind() {
        "required_parameter" | "optional_parameter" => {
            node_field(node, "pattern", src) != Some(name)
                || !["accessibility_modifier", "override_modifier", "readonly"]
                    .iter()
                    .any(|m| has_child(node, m))
        }
        "member_expression" => {
            node_field(node, "property", src) != Some(name) || !is_written(node, src)
        }
        _ => {
            !(node.parent().is_some_and(|p| p.id() == body.id())
                && is_member_named(node, src, name))
        }
    })
}

/// Whether the class member `member` is called `name`, also as `'name'` or
/// `['name']`.
fn is_member_named(member: Node, src: &str, name: &str) -> bool {
    let named = member
        .child_by_field_name("name")
        .or_else(|| member.child_by_field_name("property"))
        .and_then(|n| match n.kind() {
            "computed_property_name" => n.named_child(0),
            _ => Some(n),
        });
    named.is_some_and(|n| match n.kind() {
        "string" => plain_string(n, src) == Some(name),
        _ => src.get(n.byte_range()) == Some(name),
    })
}

/// The class declaration `name` at the top level of a file. `None` unless there
/// is one and every mention of the name in the file is of that class.
fn top_level_class<'t>(tree: &'t Tree, src: &str, name: &str) -> Option<Node<'t>> {
    let root = tree.root_node();
    let mut found = None;
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let declaration = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let class =
            declaration.filter(|d| is_class(*d) && node_field(*d, "name", src) == Some(name));
        if class.is_some() && std::mem::replace(&mut found, class).is_some() {
            return None;
        }
    }
    let found = found?;
    all_nodes(root, |n| !is_mention(n, src, name) || is_class_use(n, None)).then_some(found)
}

/// The method `name` of `class`, if it is the only member of that name and has
/// no modifier but `public`, `override` and `async`.
fn only_method<'t>(class: Node<'t>, src: &str, name: &str) -> Option<Node<'t>> {
    let body = class.child_by_field_name("body")?;
    let mut found = None;
    let mut decorated = false;
    let mut c = body.walk();
    for member in body.named_children(&mut c) {
        match member.kind() {
            "comment" => continue,
            "decorator" => {
                decorated = true;
                continue;
            }
            _ => {}
        }
        let decorated = std::mem::take(&mut decorated);
        if is_member_named(member, src, name) && found.replace((member, decorated)).is_some() {
            return None;
        }
    }
    let (method, decorated) = found?;
    let mut c = method.walk();
    let plain = method.children(&mut c).all(|part| match part.kind() {
        "accessibility_modifier" => src.get(part.byte_range()) == Some("public"),
        "static" | "abstract" | "readonly" | "get" | "set" | "*" | "?" | "decorator" => false,
        _ => true,
    });
    (method.kind() == "method_definition" && !decorated && plain).then_some(method)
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

/// A top-level function, or a class method, of one version of a file.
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
    /// Where `text` is.
    range: Range<usize>,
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

/// The function or method `node`, named by `named`.
fn function<'a>(named: Node, node: Node, src: &'a str) -> Option<Function<'a>> {
    let name = named
        .child_by_field_name("name")
        .filter(|n| matches!(n.kind(), "identifier" | "property_identifier"))?;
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
        range: node.byte_range(),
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

/// Whether every `return` of function `node` itself gives a value that can't be
/// a promise, and at least one gives a value at all.
fn plain_body(node: Node, src: &str) -> bool {
    let Some(body) = node.child_by_field_name("body") else {
        return false;
    };
    if body.kind() != "statement_block" {
        return is_plain_value(body, src);
    }
    let mut any = false;
    let mut left = vec![body];
    while let Some(node) = left.pop() {
        let mut c = node.walk();
        match node.kind() {
            "return_statement" => {
                let value = node.named_children(&mut c).find(|n| n.kind() != "comment");
                if let Some(value) = value {
                    if !is_plain_value(value, src) {
                        return false;
                    }
                    any = true;
                }
            }
            // Their returns are their own.
            "function_declaration"
            | "function_expression"
            | "generator_function_declaration"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class" => {}
            _ => left.extend(node.named_children(&mut c)),
        }
    }
    any
}

/// Whether expression `node` gives a primitive, whatever its names mean.
fn is_plain_value(node: Node, src: &str) -> bool {
    let mut left = vec![node];
    while let Some(node) = left.pop() {
        let node = unwrapped(node);
        let results = match node.kind() {
            "number" | "string" | "template_string" | "true" | "false" | "null" | "undefined"
            | "unary_expression" => continue,
            "binary_expression" => match node_field(node, "operator", src) {
                Some("&&" | "||" | "??") => ["left", "right"],
                Some(_) => continue,
                None => return false,
            },
            "ternary_expression" => ["consequence", "alternative"],
            _ => return false,
        };
        for field in results {
            let Some(result) = node.child_by_field_name(field) else {
                return false;
            };
            left.push(result);
        }
    }
    true
}

/// Whether `text` names a promise type or class.
fn may_be_promise(text: &str) -> bool {
    ["Promise", "Thenable", "Awaitable"]
        .iter()
        .any(|t| text.contains(t))
}

/// Function `name`, or method `member` of class `name`, which `files[home]`
/// declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    member: Option<&'f str>,
    /// Calls of the method on `this` and on a `new K()` count: the class has no
    /// base class, and nothing in the merge may override the method.
    own: bool,
    /// The function is known to have returned a plain value.
    known: bool,
    /// The declaring file exports the function by its name. Not set for a
    /// method.
    exported: bool,
    /// The function itself is the declaring file's default export in every
    /// version ([`is_default`]). Not set for a method.
    default: bool,
}

impl Target<'_, '_> {
    /// Whether `src` may call the function. A default import may give it any
    /// name.
    fn may_call(&self, src: &str) -> bool {
        mentions(src, self.name) || (self.default && mentions(src, "import"))
    }

    /// The imports that may be of the function, from any module: those of its
    /// name and, if it is the default export, all default imports.
    fn imports_of<'s>(&self, tree: &Tree, src: &'s str) -> Vec<(usize, &'s str, &'s str)> {
        let mut out = imports(tree, src, self.name);
        if self.default {
            out.extend(default_imports(tree, src));
        }
        out
    }

    /// Whether the member `property` of a module may be the function.
    fn is_export_name(&self, property: Option<&str>) -> bool {
        property == Some(self.name) || (self.default && property == Some("default"))
    }

    /// How many broken calls version `y` added to file `i` that version `x`,
    /// with the async function, does not have. `None` if none or unknown.
    fn added(&self, i: usize, x: usize, y: usize) -> Option<usize> {
        let f = self.files.get(i)?;
        if f.src[y] == f.src[BASE] || f.src[MERGED] == f.src[x] {
            return None; // Nothing was added, so no tree is needed.
        }
        let merged = self.calls_in(i, MERGED).filter(|c| c[0].broken > 0)?;
        let more = |new: [Calls; 2], old: [Calls; 2]| {
            [new[0].more_than(&old[0]), new[1].more_than(&old[1])]
        };
        let counts = more(merged, self.calls_in(i, x)?);
        if counts == [None, None] {
            return None;
        }
        // Each way of counting has to hold for both comparisons by itself.
        let added = more(self.calls_in(i, y)?, self.calls_in(i, BASE)?);
        let both = |k: usize| counts[k].filter(|_| added[k].is_some());
        both(0).max(both(1))
    }

    /// Like [`Self::added`], for the calls through a namespace import.
    fn added_by_namespace(&self, i: usize, x: usize, y: usize) -> Option<usize> {
        let f = self.files.get(i)?;
        if i == self.home
            || f.src[y] == f.src[BASE]
            || f.src[MERGED] == f.src[x]
            || !may_import_namespace(f.src[MERGED])
        {
            return None;
        }
        let calls = |v| self.namespace_calls(i, v);
        let merged = calls(MERGED).filter(|c| c.broken > 0)?;
        let count = merged.more_than(&calls(x)?)?;
        calls(y)?.more_than(&calls(BASE)?)?;
        Some(count)
    }

    /// The calls `a.name()` in version `v` of file `i`, with `a` a namespace
    /// import of the declaring file; `None` if the file can't be judged.
    fn namespace_calls(&self, i: usize, v: usize) -> Option<Calls> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if !uses_ts(f.lang) || !self.may_call(src) {
            return Some(Calls { broken: 0, any: 0 });
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let mut spaces = namespaces(tree, src);
        spaces.retain(|(_, _, source)| self.is_home(f.path, source));
        if !spaces.is_empty() && has_mock(src) {
            return None;
        }
        // Rewriting a broken `run()` as `a.run()` doesn't make the call new, so
        // `any` counts every call that may be of the function.
        let named = self.imports_of(tree, src);
        let is_named = |callee: Node| match callee.kind() {
            "identifier" => src.get(callee.byte_range()).is_some_and(|text| {
                text == self.name || named.iter().any(|(_, local, _)| *local == text)
            }),
            "member_expression" => self.is_export_name(node_field(callee, "property", src)),
            _ => false,
        };
        let is_space = |node: Node| spaces.iter().any(|(_, a, _)| is_mention(node, src, a));
        let (mut broken, mut any) = (0, 0);
        let known = all_nodes(tree.root_node(), |node| {
            if is_space(node) {
                return spaces.iter().any(|(id, _, _)| *id == node.id())
                    || is_namespace_use(node, src);
            }
            if node.kind() != "call_expression" {
                return true;
            }
            let Some(callee) = node.child_by_field_name("function") else {
                return true;
            };
            if !is_named(unwrapped(callee)) {
                return true;
            }
            let used = self.is_broken_operand(node, src) || self.is_broken(node, src);
            any += usize::from(used);
            // Not `a.default()`, which only counts as an old call.
            let through_space = callee.kind() == "member_expression"
                && node_field(callee, "property", src) == Some(self.name)
                && !is_optional(callee)
                && callee.child_by_field_name("object").is_some_and(is_space)
                && node
                    .child_by_field_name("arguments")
                    .is_some_and(|a| a.kind() == "arguments");
            broken += usize::from(used && through_space);
            true
        });
        known.then_some(Calls { broken, any })
    }

    /// Whether the result of `call` is itself a condition, an operand that has
    /// to be a plain value, or used as [`is_direct_use`] says. For methods, and
    /// for functions imported by name or through a namespace;
    /// [`Self::is_broken`] has the uses that count for every call.
    fn is_broken_operand(&self, call: Node, src: &str) -> bool {
        if is_optional(call) {
            return false;
        }
        if is_condition(call, src) {
            return self.known;
        }
        let (value, parent) = outermost(call, false);
        let needs = parent
            .filter(|p| p.kind() == "binary_expression")
            .and_then(|p| operand_needs(p, value, src));
        match needs {
            Some(Needs::Always) => true,
            Some(Needs::IfValue) => self.known,
            None => is_direct_use(call, src),
        }
    }

    /// The calls in version `v` of file `i`, counted in two ways; new ones by
    /// either way are a break. Only [`Self::broken_calls`] tells them apart.
    fn calls_in(&self, i: usize, v: usize) -> Option<[Calls; 2]> {
        match self.member {
            Some(member) => self.method_calls(i, v, member).map(|calls| [calls; 2]),
            None => self.broken_calls(i, v),
        }
    }

    /// Calls in version `v` of file `i` whose result is used as a plain value
    /// and never as a promise; `None` if the file can't be judged.
    ///
    /// The first count has every such use, and its `any` has the calls of
    /// imports from every module: an old import may be of a barrel file. The
    /// second has only the uses of [`Self::is_broken`], and its `any` only the
    /// imports of the declaring file. So `const h = run()` is new when its
    /// import moves here from another module.
    fn broken_calls(&self, i: usize, v: usize) -> Option<[Calls; 2]> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if !uses_ts(f.lang) || !self.may_call(src) {
            return Some([Calls { broken: 0, any: 0 }; 2]);
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        if i == self.home {
            let broken = self.calls(tree, src, self.name, true)?;
            return Some(broken.map(|n| Calls { broken: n, any: n }));
        }
        let mut of_home = Vec::new();
        if self.exported {
            of_home.extend(imports(tree, src, self.name));
        }
        if self.default {
            of_home.extend(default_imports(tree, src));
        }
        let mut broken = [0, 0];
        for (_, local, source) in &of_home {
            if self.is_home(f.path, source) {
                if has_mock(src) {
                    return None;
                }
                let [all, kept] = self.calls(tree, src, local, false)?;
                broken = [broken[0] + all, broken[1] + kept];
            }
        }
        let any = self.imported_calls(f.path, tree, src);
        Some([0, 1].map(|k| Calls {
            broken: broken[k],
            any: any[k],
        }))
    }

    /// Broken calls of anything that may be an import of the function, by name
    /// ([`Self::imports_of`]) or through a namespace: those from any module, and
    /// those from the declaring file. Other calls `x.name()` are not counted,
    /// since calling the function in their place is a new break.
    fn imported_calls(&self, path: Option<&str>, tree: &Tree, src: &str) -> [usize; 2] {
        let named = self.imports_of(tree, src);
        let spaces = namespaces(tree, src);
        // A barrel file can give a default export any name.
        let renamed = if self.default {
            imports_where(tree, src, |_| true)
        } else {
            Vec::new()
        };
        let mut counts = [0, 0];
        if named.is_empty() && spaces.is_empty() && renamed.is_empty() {
            return counts;
        }
        // Whether `node` is one of `locals`, and one from the declaring file.
        let is_one_of = |node: Node, locals: &[(usize, &str, &str)]| {
            let text = src
                .get(node.byte_range())
                .filter(|_| node.kind() == "identifier")?;
            let mut same = locals.iter().filter(|(_, l, _)| *l == text).peekable();
            same.peek()?;
            Some(same.any(|(_, _, source)| self.is_home(path, source)))
        };
        let imported = |callee: Node| match callee.kind() {
            "member_expression" => {
                if !self.is_export_name(node_field(callee, "property", src)) {
                    return None;
                }
                is_one_of(callee.child_by_field_name("object")?, &spaces)
            }
            _ => is_one_of(callee, &named).or_else(|| is_one_of(callee, &renamed).map(|_| false)),
        };
        all_nodes(tree.root_node(), |node| {
            if node.kind() != "call_expression" {
                return true;
            }
            let from_home = node
                .child_by_field_name("function")
                .and_then(|callee| imported(unwrapped(callee)));
            if let Some(from_home) = from_home {
                if self.is_broken_operand(node, src) || self.is_broken(node, src) {
                    counts[0] += 1;
                    counts[1] += usize::from(from_home);
                }
            }
            true
        });
        counts
    }

    /// The calls of method `member` in version `v` of file `i`; `None` if the
    /// file can't be judged.
    fn method_calls(&self, i: usize, v: usize, member: &str) -> Option<Calls> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if !uses_ts(f.lang) || !mentions(src, member) {
            return Some(Calls { broken: 0, any: 0 });
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        // What the class is called here, and the id of the import that says so.
        let class = if i == self.home {
            Some((self.name, None))
        } else {
            let mut imports = imports(tree, src, self.name)
                .into_iter()
                .filter(|(_, _, source)| self.is_home(f.path, source));
            match (imports.next(), imports.next()) {
                (Some(_), None) if has_mock(src) => return None,
                (Some((id, local, _)), None) => Some((local, Some(id))),
                (None, _) => None,
                _ => return None,
            }
        };
        let (mut any, mut on_this, mut on_new, mut replaced) = (0, 0, 0, false);
        let mut receivers = Vec::new();
        let known = all_nodes(tree.root_node(), |node| {
            if node.kind() == "member_expression" {
                let used = self.is_broken_access(node, src, member);
                any += usize::from(used);
                if self.own && node_field(node, "property", src) == Some(member) {
                    // On anything: `const self = this` may be the object.
                    replaced |= is_written(node, src);
                    let is_own = |object| {
                        let object = unwrapped(object);
                        object.kind() == "this" && is_instance(object, src, self.name)
                    };
                    let object = node.child_by_field_name("object");
                    on_this += usize::from(used && i == self.home && object.is_some_and(is_own));
                    let is_new = |object| {
                        class.is_some_and(|(local, _)| is_new_of(unwrapped(object), src, local))
                    };
                    on_new += usize::from(used && object.is_some_and(is_new));
                }
            }
            let Some((local, import)) = class else {
                return true;
            };
            receivers.extend(receiver(node, src, local, self.own));
            !is_mention(node, src, local) || is_class_use(node, import)
        });
        if !known {
            return None;
        }
        let on_variables: usize = receivers
            .into_iter()
            .map(|(name, scope)| self.calls_on(name, scope, src, member))
            .sum();
        Some(Calls {
            broken: on_variables + if replaced { 0 } else { on_this + on_new },
            any,
        })
    }

    /// Broken calls of `member` on the variable that `name` declares in
    /// `scope`; 0 if its name may mean something else somewhere in it.
    fn calls_on(&self, name: Node, scope: Node, src: &str, member: &str) -> usize {
        let Some(local) = src.get(name.byte_range()) else {
            return 0;
        };
        let mut count = 0;
        let known = all_nodes(scope, |node| {
            if node.id() == name.id() || !is_mention(node, src, local) {
                return true;
            }
            if !is_read(node, src) {
                return false;
            }
            let access = outermost(node, false)
                .1
                .filter(|p| node_field(*p, "property", src) == Some(member));
            let Some(access) = access else {
                return true;
            };
            count += usize::from(self.is_broken_access(access, src, member));
            // `s.load = ..` replaces the method.
            !is_written(access, src)
        });
        if known {
            count
        } else {
            0
        }
    }

    /// Whether the member access `node` is the `s.member` of a broken call.
    fn is_broken_access(&self, node: Node, src: &str, member: &str) -> bool {
        if node.kind() != "member_expression"
            || node_field(node, "property", src) != Some(member)
            || is_optional(node)
        {
            return false;
        }
        let (value, parent) = outermost(node, false);
        parent.is_some_and(|call| {
            call.kind() == "call_expression"
                && is_field(call, "function", value)
                && call
                    .child_by_field_name("arguments")
                    .is_some_and(|a| a.kind() == "arguments")
                && (self.is_broken_operand(call, src) || self.is_broken(call, src))
        })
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
    /// something else somewhere in it. The first count includes the direct
    /// operands (`local() + 1`) of an import, but not those in the declaring
    /// file (`home`); the second has only the uses of [`Self::is_broken`].
    fn calls(&self, tree: &Tree, src: &str, local: &str, home: bool) -> Option<[usize; 2]> {
        let mut counts = [0, 0];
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
                    let is_operand = || {
                        !home
                            && parent
                                .child_by_field_name("arguments")
                                .is_some_and(|a| a.kind() == "arguments")
                            && self.is_broken_operand(parent, src)
                    };
                    let kept = self.is_broken(parent, src);
                    counts[0] += usize::from(kept || is_operand());
                    counts[1] += usize::from(kept);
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
                // `import f from ..`
                "import_clause" => self.default && !home,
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
        known.then_some(counts)
    }

    /// Whether the result of `call` is a condition, or goes into a variable
    /// that is only used as a plain value.
    fn is_broken(&self, call: Node, src: &str) -> bool {
        if is_condition(call, src) {
            return self.known && !is_optional(call);
        }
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
        if is_optional(call) {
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

/// The calls in one version of a file.
#[derive(Clone, Copy)]
struct Calls {
    /// Those that use the promise as a plain value.
    broken: usize,
    /// For a method or an import, such calls of anything that may be the same
    /// function: annotating the receiver of an old call, or changing between
    /// `run()` and `a.run()`, doesn't make the call new. In the declaring file
    /// the same as `broken`.
    any: usize,
}

impl Calls {
    /// How many broken calls there are here and not in `old`; `None` if none.
    fn more_than(&self, old: &Calls) -> Option<usize> {
        let broken = self.broken.checked_sub(old.broken)?;
        let any = self.any.checked_sub(old.any)?;
        Some(broken.min(any)).filter(|&n| n > 0)
    }
}

/// Whether a file mocks modules, so that an import may be a stand-in.
fn has_mock(src: &str) -> bool {
    [".mock", ".doMock", "mockModule", "mock.module"]
        .iter()
        .any(|m| src.contains(m))
}

fn is_optional(node: Node) -> bool {
    has_child(node, "?.") || has_child(node, "optional_chain")
}

/// Whether the result of `call` itself is only tested for being truthy.
fn is_condition(call: Node, src: &str) -> bool {
    let (value, parent) = outermost(call, false);
    parent.is_some_and(|p| match p.kind() {
        "if_statement" | "while_statement" | "do_statement" | "ternary_expression" => {
            is_field(p, "condition", value)
        }
        "unary_expression" => node_field(p, "operator", src) == Some("!"),
        _ => false,
    })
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

/// Whether `node` is `name` as a value or a type.
fn is_mention(node: Node, src: &str, name: &str) -> bool {
    matches!(
        node.kind(),
        "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
    ) && src.get(node.byte_range()) == Some(name)
}

fn is_class(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration" | "abstract_class_declaration"
    )
}

/// Whether `node`, spelled like the class, is the class: its import (the
/// specifier with id `import`), its declaration at the top level when it is not
/// imported, or a place that can only use the name. Anything else, such as a
/// type parameter, may give the name another meaning.
fn is_class_use(node: Node, import: Option<usize>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match node.kind() {
        "shorthand_property_identifier" => true,
        "type_identifier" => match parent.kind() {
            "class_declaration" | "abstract_class_declaration" => {
                let around = match parent.parent() {
                    Some(e) if e.kind() == "export_statement" => e.parent(),
                    around => around,
                };
                import.is_none() && around.is_some_and(|p| p.kind() == "program")
            }
            "type_alias_declaration" => is_field(parent, "value", node),
            "type_annotation"
            | "type_arguments"
            | "array_type"
            | "union_type"
            | "intersection_type"
            | "parenthesized_type"
            | "readonly_type"
            | "optional_type"
            | "rest_type"
            | "tuple_type"
            | "generic_type"
            | "lookup_type"
            | "index_type_query"
            | "conditional_type"
            | "function_type"
            | "constraint"
            | "default_type"
            | "as_expression"
            | "satisfies_expression"
            | "implements_clause"
            | "extends_type_clause" => true,
            "type_predicate" => is_field(parent, "type", node),
            _ => false,
        },
        "identifier" => match parent.kind() {
            "import_specifier" => {
                import == Some(parent.id())
                    // `{ U as V }` of another module binds only `V`.
                    || (is_field(parent, "name", node)
                        && parent.child_by_field_name("alias").is_some())
            }
            // JavaScript's grammar names a class with an identifier.
            "class_declaration" => {
                let around = match parent.parent() {
                    Some(e) if e.kind() == "export_statement" => e.parent(),
                    around => around,
                };
                import.is_none()
                    && is_field(parent, "name", node)
                    && around.is_some_and(|p| p.kind() == "program")
            }
            "new_expression" => is_field(parent, "constructor", node),
            "member_expression" => is_field(parent, "object", node),
            "variable_declarator" | "pair" => is_field(parent, "value", node),
            "extends_clause"
            | "class_heritage"
            | "binary_expression"
            | "arguments"
            | "array"
            | "return_statement"
            | "ternary_expression"
            | "parenthesized_expression"
            | "export_specifier"
            | "export_statement"
            | "type_query" => true,
            _ => false,
        },
        _ => false,
    }
}

/// The type in the annotation that is `node`'s field `field`.
fn annotated<'t>(node: Node<'t>, field: &str) -> Option<Node<'t>> {
    node.child_by_field_name(field)
        .filter(|a| a.kind() == "type_annotation" && a.named_child_count() == 1)
        .and_then(|a| a.named_child(0))
}

/// The name that `node` declares and the node it is scoped to, if `node` is a
/// parameter or declarator of a plain name annotated with exactly `class`. With
/// `own`, also a `const` without a type that is set to exactly `new class(..)`.
fn receiver<'t>(node: Node<'t>, src: &str, class: &str, own: bool) -> Option<(Node<'t>, Node<'t>)> {
    if !matches!(
        node.kind(),
        "required_parameter" | "optional_parameter" | "variable_declarator"
    ) {
        return None;
    }
    let is_typed = annotated(node, "type")
        .is_some_and(|t| t.kind() == "type_identifier" && src.get(t.byte_range()) == Some(class));
    if !is_typed && !(own && is_new(node, src, class)) {
        return None;
    }
    let (name, scope) = if node.kind() == "variable_declarator" {
        // Not `var`, which outlives its block.
        let declaration = node
            .parent()
            .filter(|d| d.kind() == "lexical_declaration")?;
        let around = match declaration.parent()? {
            e if e.kind() == "export_statement" => e.parent()?,
            around => around,
        };
        (
            node.child_by_field_name("name")?,
            Some(around).filter(|a| matches!(a.kind(), "statement_block" | "program"))?,
        )
    } else {
        let function = node.parent()?.parent().filter(|f| {
            matches!(
                f.kind(),
                "function_declaration"
                    | "function_expression"
                    | "generator_function_declaration"
                    | "generator_function"
                    | "arrow_function"
                    | "method_definition"
            )
        })?;
        (node.child_by_field_name("pattern")?, function)
    };
    (name.kind() == "identifier").then_some((name, scope))
}

/// Whether `node` is the `k = new class(..)` of a `const` without a type.
fn is_new(node: Node, src: &str, class: &str) -> bool {
    node.kind() == "variable_declarator"
        && node.child_by_field_name("type").is_none()
        && node.parent().is_some_and(|d| {
            d.kind() == "lexical_declaration" && node_field(d, "kind", src) == Some("const")
        })
        && node
            .child_by_field_name("value")
            .is_some_and(|v| is_new_of(v, src, class))
}

/// Whether `node` is exactly `new class(..)`.
fn is_new_of(node: Node, src: &str, class: &str) -> bool {
    node.kind() == "new_expression"
        && node
            .child_by_field_name("constructor")
            .is_some_and(|c| c.kind() == "identifier" && src.get(c.byte_range()) == Some(class))
}

/// Whether `this` at `node` is certainly an instance of `class`: it is in the
/// body of a method or accessor, or the value of a field, that isn't static,
/// with only arrow functions in between.
fn is_instance(node: Node, src: &str, class: &str) -> bool {
    let mut inner = node;
    while let Some(outer) = inner.parent() {
        let value = match outer.kind() {
            "function_declaration"
            | "function_expression"
            | "generator_function_declaration"
            | "generator_function"
            | "class_static_block"
            | "class_body"
            | "object" => return false,
            "method_definition" => "body",
            "public_field_definition" | "field_definition" => "value",
            _ => {
                inner = outer;
                continue;
            }
        };
        // `m(this: T)` says what `this` is.
        let typed = node_field(outer, "parameters", src).is_some_and(|p| mentions(p, "this"));
        let mut c = outer.walk();
        let is_static = outer
            .children(&mut c)
            .any(|n| matches!(n.kind(), "static" | "static get"));
        return is_field(outer, value, inner)
            && !typed
            && !is_static
            && outer
                .parent()
                .filter(|body| body.kind() == "class_body")
                .and_then(|body| body.parent())
                .is_some_and(|c| is_class(c) && node_field(c, "name", src) == Some(class));
    }
    false
}

/// Whether `node`, spelled like a receiver, certainly only reads a variable:
/// it neither declares another one of that name nor assigns to it.
fn is_read(node: Node, src: &str) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true,
        // A type of that name is no variable, a class is.
        "type_identifier" => {
            return node
                .parent()
                .is_some_and(|p| !is_class(p) && p.kind() != "class");
        }
        "identifier" => {}
        _ => return false,
    }
    let (node, Some(parent)) = outermost(node, false) else {
        return false;
    };
    match parent.kind() {
        "member_expression" | "subscript_expression" => true,
        "variable_declarator" | "pair" => is_field(parent, "value", node),
        "assignment_expression" | "for_in_statement" => is_field(parent, "right", node),
        "arrow_function" => is_field(parent, "body", node),
        "unary_expression" => node_field(parent, "operator", src) != Some("delete"),
        "arguments"
        | "array"
        | "as_expression"
        | "await_expression"
        | "binary_expression"
        | "expression_statement"
        | "if_statement"
        | "jsx_expression"
        | "return_statement"
        | "satisfies_expression"
        | "spread_element"
        | "template_substitution"
        | "ternary_expression"
        | "type_query"
        | "while_statement" => true,
        _ => false,
    }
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
        "binary_expression" => operand_needs(parent, node, src),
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

/// Whether the result of `call` is itself used in a way that never makes sense
/// on a promise: `f().x`, `const { x } = f()`, `[...f()]` or
/// `for (const x of f())`.
fn is_direct_use(call: Node, src: &str) -> bool {
    let (value, Some(parent)) = outermost(call, false) else {
        return false;
    };
    match parent.kind() {
        "member_expression" => {
            is_field(parent, "object", value)
                && node_field(parent, "property", src).is_some_and(is_value_member)
                && !is_written(parent, src)
        }
        // Not `{ ...f() }`, which is legal on a promise.
        "spread_element" => parent.parent().is_some_and(|p| p.kind() == "array"),
        "for_in_statement" => {
            is_field(parent, "right", value)
                && node_field(parent, "operator", src) == Some("of")
                && !has_child(parent, "await")
        }
        "variable_declarator" => {
            is_field(parent, "value", value)
                && parent.child_by_field_name("type").is_none()
                && parent
                    .child_by_field_name("name")
                    .is_some_and(|n| n.kind() == "object_pattern" && reads_value_member(n, src))
        }
        _ => false,
    }
}

/// Whether the object pattern `pattern` reads at least one member, and none
/// that a promise has or whose name isn't written out.
fn reads_value_member(pattern: Node, src: &str) -> bool {
    let mut any = false;
    let mut c = pattern.walk();
    for part in pattern.named_children(&mut c) {
        let name = match part.kind() {
            "comment" | "rest_pattern" => continue,
            "shorthand_property_identifier_pattern" => src.get(part.byte_range()),
            "object_assignment_pattern" => part
                .child_by_field_name("left")
                .filter(|l| l.kind() == "shorthand_property_identifier_pattern")
                .and_then(|l| src.get(l.byte_range())),
            "pair_pattern" => part
                .child_by_field_name("key")
                .and_then(|key| match key.kind() {
                    "property_identifier" => src.get(key.byte_range()),
                    "string" => plain_string(key, src),
                    _ => None,
                }),
            _ => None,
        };
        if !name.is_some_and(is_value_member) {
            return false;
        }
        any = true;
    }
    any
}

/// How the binary expression `parent` needs its operand `node` to be plain;
/// `None` if the operand may be a promise.
fn operand_needs(parent: Node, node: Node, src: &str) -> Option<Needs> {
    match node_field(parent, "operator", src)? {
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
    let is_value = arguments.named_child_count() == 2
        && arguments.named_child(0)?.kind() == "string"
        && arguments.named_child(1)?.id() == node.id();
    let call = arguments
        .parent()
        .filter(|c| is_value && c.kind() == "call_expression" && !is_optional(*c))?;
    let member = |n: Node<'t>| {
        (n.kind() == "member_expression" && !is_optional(n))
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
                    "function_declaration" | "class_declaration" | "abstract_class_declaration" => {
                        return node_field(part, "name", src) == Some(name)
                    }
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

/// Whether the module's only `export default` is the declaration of function
/// `name` itself. Overloads have one each, so they are not.
fn is_default(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let mut defaults = root
        .named_children(&mut c)
        .filter(|n| n.kind() == "export_statement" && has_child(*n, "default"));
    let (Some(statement), None) = (defaults.next(), defaults.next()) else {
        return false;
    };
    statement
        .child_by_field_name("declaration")
        .is_some_and(|d| {
            d.kind() == "function_declaration" && node_field(d, "name", src) == Some(name)
        })
}

/// The local names a file's `import local` and `import { default as local }`
/// bind, like [`imports`]. Not `import type local`.
fn default_imports<'a>(tree: &Tree, src: &'a str) -> Vec<(usize, &'a str, &'a str)> {
    let mut out = imports(tree, src, "default");
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement"
            || has_child(statement, "type")
            || has_child(statement, "typeof")
        {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            if clause.kind() != "import_clause" {
                continue;
            }
            let mut c = clause.walk();
            let local = clause
                .named_children(&mut c)
                .find(|n| n.kind() == "identifier");
            out.extend(local.and_then(|n| Some((n.id(), src.get(n.byte_range())?, source))));
        }
    }
    out
}

/// The local names a file's `import { name }` and `import { name as local }`
/// bind, each with the id of its specifier before and its module after it.
fn imports<'a>(tree: &Tree, src: &'a str, name: &str) -> Vec<(usize, &'a str, &'a str)> {
    imports_where(tree, src, |n| n == name)
}

/// Like [`imports`], for every imported name that `wanted` holds for.
fn imports_where<'a>(
    tree: &Tree,
    src: &'a str,
    wanted: impl Fn(&str) -> bool,
) -> Vec<(usize, &'a str, &'a str)> {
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
                        && node_field(spec, "name", src).is_some_and(&wanted)
                    {
                        let local = node_field(spec, "alias", src)
                            .or_else(|| node_field(spec, "name", src));
                        out.extend(local.map(|l| (spec.id(), l, source)));
                    }
                }
            }
        }
    }
    out
}

/// Whether `src` may have an `import * as a`, judged by the text only.
fn may_import_namespace(src: &str) -> bool {
    src.match_indices('*').any(|(i, star)| {
        src.get(i + star.len()..)
            .and_then(skip_comments)
            .is_some_and(|rest| rest.starts_with("as"))
    })
}

/// The local names a file's `import * as local` bind, each with the id of its
/// identifier before and its module after it. Not those of types only.
fn namespaces<'a>(tree: &Tree, src: &'a str) -> Vec<(usize, &'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement"
            || has_child(statement, "type")
            || has_child(statement, "typeof")
        {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for space in clause.named_children(&mut c) {
                if space.kind() != "namespace_import" {
                    continue;
                }
                let mut c = space.walk();
                let local = space
                    .named_children(&mut c)
                    .find(|n| n.kind() == "identifier");
                out.extend(local.and_then(|n| Some((n.id(), src.get(n.byte_range())?, source))));
            }
        }
    }
    out
}

/// Whether `node`, spelled like a namespace import, certainly only reads a
/// member of it: `a.run` or the type `a.T`.
fn is_namespace_use(node: Node, src: &str) -> bool {
    let Some(parent) = node.parent().filter(|_| node.kind() == "identifier") else {
        return false;
    };
    match parent.kind() {
        "member_expression" => is_field(parent, "object", node) && !is_written(parent, src),
        "nested_type_identifier" => is_field(parent, "module", node),
        _ => false,
    }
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

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn methods_are_read_from_the_text() {
        for (text, want) in [
            ("load() {}", Some(false)),
            ("load<T>(a: T) {}", Some(false)),
            ("async load() {}", Some(true)),
            ("public override async load() {}", Some(true)),
            ("  // async\n  /* async */ load /* a */ () {}", Some(false)),
            ("async() {}", Some(false)),
            ("async async() {}", Some(true)),
            ("static load() {}", None),
            ("private async load() {}", None),
            ("protected load() {}", None),
            ("abstract load(): void;", None),
            ("get load() {}", None),
            ("set load(v) {}", None),
            ("*load() {}", None),
            ("async *load() {}", None),
            ("#load() {}", None),
            ("async #load() {}", None),
            ("@dec load() {}", None),
            ("'load'() {}", None),
            ("load = async () => 1;", None),
            ("load?(): void;", None),
            ("/* open", None),
            ("", None),
        ] {
            assert_eq!(method_async(text), want, "{text}");
        }
    }

    type Check = fn(&[FileAnalysis], usize, MergeSide, &mut Vec<Finding>) -> Option<()>;

    /// The most source bytes parsed again at once while methods are checked,
    /// and the findings.
    fn cost(files: &[FileVersions]) -> (usize, Vec<Finding>) {
        cost_of(check_methods, files)
    }

    /// The same for `check`.
    fn cost_of(check: Check, files: &[FileVersions]) -> (usize, Vec<Finding>) {
        let files: Vec<_> = files
            .iter()
            .map(|f| analyze_file(f, false).unwrap())
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| {
            for home in 0..files.len() {
                for side in [MergeSide::Ours, MergeSide::Theirs] {
                    check(&files, home, side, &mut out);
                }
            }
        });
        (peak, out)
    }

    #[test]
    fn no_tree_is_read_unless_a_method_was_made_async() {
        const SYNC: &str = "export class S {\n  load(): number {\n    return 1;\n  }\n}\n";
        const ASYNC: &str =
            "export class S {\n  async load(): Promise<number> {\n    return 1;\n  }\n}\n";
        const EDITED: &str =
            "export class S {\n  async load(): Promise<number> {\n    return 2;\n  }\n}\n";
        const USER: &str = "import { S } from './a';\n\n\
                            export function g(s: S) {\n  return s.load() ? 1 : 2;\n}\n";
        let a = |base: &'static str, ours: &'static str| FileVersions {
            path: "a.ts",
            base,
            ours,
            theirs: base,
            merged: ours,
        };
        let u = |added: &'static str| FileVersions {
            path: "u.ts",
            base: "",
            ours: "",
            theirs: added,
            merged: added,
        };
        let (peak, found) = cost(&[a(ASYNC, EDITED), u(USER)]);
        assert_eq!((peak, found.len()), (0, 0), "async before");
        // Nor when the other side adds nothing that names the method.
        let (peak, found) = cost(&[a(SYNC, ASYNC), u("export const g = 1;\n")]);
        assert_eq!((peak, found.len()), (0, 0), "no possible call");
        // Nor for a call on `this` or a subclass when no method became async.
        const ON_THIS: &str = "export class S {\n  load(): number {\n    return 1;\n  }\n  \
                               use() {\n    return this.load() + 1;\n  }\n}\n";
        const SUB: &str = "import { S } from './a';\n\
                           export class T extends S {\n  load(): number {\n    return 2;\n  }\n}\n";
        let (peak, found) = cost(&[a(SYNC, ON_THIS), u(SUB)]);
        assert_eq!((peak, found.len()), (0, 0), "sync everywhere");
        // The counter does see this check's trees, one at a time.
        let (peak, found) = cost(&[a(SYNC, ASYNC), u(USER)]);
        assert_eq!(found.len(), 1);
        assert_eq!(peak, ASYNC.len().max(USER.len()));
    }

    #[test]
    fn no_file_is_searched_for_namespaces_unless_a_function_was_made_async() {
        const SYNC: &str = "export function run() {\n  return 1;\n}\n";
        const EDITED: &str = "export function run() {\n  return 2;\n}\n";
        const ASYNC: &str = "export async function run() {\n  return 1;\n}\n";
        const ASYNC_EDITED: &str = "export async function run() {\n  return 2;\n}\n";
        let user = format!(
            "import * as a from './a';\nexport function g() {{\n  return a.run() + 1;\n}}\n{}",
            "// A line that makes this file larger than the others.\n".repeat(20)
        );
        assert!(user.len() > 4 * ASYNC.len());
        let a = |base: &'static str, ours: &'static str| FileVersions {
            path: "a.ts",
            base,
            ours,
            theirs: base,
            merged: ours,
        };
        let u = |added| FileVersions {
            path: "u.ts",
            base: "",
            ours: "",
            theirs: added,
            merged: added,
        };
        let (peak, found) = cost_of(check_home, &[a(SYNC, EDITED), u(&user)]);
        assert_eq!((peak, found.len()), (0, 0), "sync everywhere");
        let (alone, _) = cost_of(check_home, &[a(ASYNC, ASYNC_EDITED)]);
        let (peak, found) = cost_of(check_home, &[a(ASYNC, ASYNC_EDITED), u(&user)]);
        assert_eq!((peak, found.len()), (alone, 0), "async before");
        // The counter does see the user's tree when there is something to find.
        let (peak, found) = cost_of(check_home, &[a(SYNC, ASYNC), u(&user)]);
        assert_eq!(found.len(), 1);
        assert!(peak >= user.len());
    }

    #[test]
    fn no_file_is_searched_for_direct_uses_unless_a_function_was_made_async() {
        const SYNC: &str = "export function load() {\n  return { n: 1 };\n}\n";
        const EDITED: &str = "export function load() {\n  return { n: 2 };\n}\n";
        const ASYNC: &str = "export async function load() {\n  return { n: 1 };\n}\n";
        const ASYNC_EDITED: &str = "export async function load() {\n  return { n: 2 };\n}\n";
        let user = format!(
            "import {{ load }} from './a';\nexport const v = load().n;\n{}",
            "// A line that makes this file larger than the others.\n".repeat(20)
        );
        assert!(user.len() > 4 * ASYNC.len());
        let a = |base: &'static str, ours: &'static str| FileVersions {
            path: "a.ts",
            base,
            ours,
            theirs: base,
            merged: ours,
        };
        let u = |added| FileVersions {
            path: "u.ts",
            base: "",
            ours: "",
            theirs: added,
            merged: added,
        };
        let (peak, found) = cost_of(check_home, &[a(SYNC, EDITED), u(&user)]);
        assert_eq!((peak, found.len()), (0, 0), "sync everywhere");
        let (alone, _) = cost_of(check_home, &[a(ASYNC, ASYNC_EDITED)]);
        let (peak, found) = cost_of(check_home, &[a(ASYNC, ASYNC_EDITED), u(&user)]);
        assert_eq!((peak, found.len()), (alone, 0), "async before");
        let (peak, found) = cost_of(check_home, &[a(SYNC, ASYNC), u(&user)]);
        assert_eq!(found.len(), 1);
        assert!(peak >= user.len());
    }

    #[test]
    fn no_file_is_searched_for_default_imports_unless_a_function_was_made_async() {
        const SYNC: &str = "export default function run() {\n  return 1;\n}\n";
        const EDITED: &str = "export default function run() {\n  return 2;\n}\n";
        const ASYNC: &str = "export default async function run() {\n  return 1;\n}\n";
        const ASYNC_EDITED: &str = "export default async function run() {\n  return 2;\n}\n";
        let user = format!(
            "import go from './a';\nexport function g() {{\n  return go() + 1;\n}}\n{}",
            "// A line that makes this file larger than the others.\n".repeat(20)
        );
        assert!(user.len() > 4 * ASYNC.len());
        let a = |base: &'static str, ours: &'static str| FileVersions {
            path: "a.ts",
            base,
            ours,
            theirs: base,
            merged: ours,
        };
        let u = |added| FileVersions {
            path: "u.ts",
            base: "",
            ours: "",
            theirs: added,
            merged: added,
        };
        let (peak, found) = cost_of(check_home, &[a(SYNC, EDITED), u(&user)]);
        assert_eq!((peak, found.len()), (0, 0), "sync everywhere");
        let (alone, _) = cost_of(check_home, &[a(ASYNC, ASYNC_EDITED)]);
        let (peak, found) = cost_of(check_home, &[a(ASYNC, ASYNC_EDITED), u(&user)]);
        assert_eq!((peak, found.len()), (alone, 0), "async before");
        let (peak, found) = cost_of(check_home, &[a(SYNC, ASYNC), u(&user)]);
        assert_eq!(found.len(), 1);
        assert!(peak >= user.len());
    }

    #[test]
    fn a_namespace_import_is_seen_in_the_text() {
        for (text, want) in [
            ("import * as a from './a';", true),
            ("import d, *as a from './a';", true),
            ("import * /* x */ as a from './a';", true),
            ("import *\n// x\nas a from './a';", true),
            ("/** a * b */ export * from './a';", false),
            ("import { a } from './a';", false),
            ("a */*", false),
            ("", false),
        ] {
            assert_eq!(may_import_namespace(text), want, "{text}");
        }
    }
}
