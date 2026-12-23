//! TypeScript / JavaScript classes whose methods are dependency-graph
//! symbols of their own (bead yonk-gcah), the way `python_classes.rs` splits
//! Python classes.
//!
//! Without this, a class is one symbol, and a library whose classes use one
//! another (luxon's `DateTime` and `Duration`) is one strongly connected
//! hub: a change to any method reaches every test that touches any class,
//! however the tests import it (a barrel like `src/luxon.js` only forwards
//! names). Here a method `m` of a class `C` becomes the symbol `C.m`, and a
//! symbol depends on `C.m` when its source mentions `m` (as `obj.m`, a bare
//! `m`, a destructured `{ m }`, or a string `"m"`), and only for a test that
//! also reaches `C` itself (see `graph.rs`). An accessor `get m` / `set m`
//! is mentioned by `m`. A private `#m` stays part of the class (`#` marks
//! a repeated name in entity names).
//!
//! JavaScript calls a method without naming it in a few ways, and each one
//! keeps the method (or the whole class) unsplit, or makes the code doing
//! it mention every member ([`ANY_MEMBER`](super::scan::ANY_MEMBER)):
//!
//! - protocol names the language and runtimes call on objects
//!   ([`PROTOCOL_NAMES`]: `toString`, `valueOf`, `toJSON`, `then`, `next`,
//!   `constructor`, ...) and computed names (`[Symbol.iterator]()`) stay
//!   part of the class;
//! - a class splits only when it is a top-level declaration (exported or
//!   not) with a unique name, no decorators (on it or its members), no
//!   `static {}` block, that no top-level statement passes to a call
//!   (`Object.assign(C.prototype, mixin)`, `register(C)`), and whose
//!   `extends` is nothing or a name; a base from outside the repo
//!   (`extends Error`, `extends HTMLElement`, a framework's `Component`)
//!   calls overrides by name from code the map doesn't see, so the graph
//!   splits a class only when every base resolves to a split class in the
//!   repo, and a family splits together or not at all (see `graph.rs`);
//! - a computed member access whose key is built at run time
//!   (`obj["get" + name]`, ``obj[`${unit}s`]``, `this[normalize(unit)]`),
//!   `Reflect.*`, `Object.getOwnPropertyNames` and friends, `eval`,
//!   `Function` and `with` mention every member. A key that is a variable,
//!   a property or index arithmetic (`obj[key]`, `values[unit]`,
//!   `match[cursor + i]` with a local counter `i`) is not: the name it holds
//!   was written as a literal or a property name somewhere the test runs,
//!   which mentions it, unless a name built by concatenation or a template
//!   may reach the variable: assigned to it, or passed by a caller (in any
//!   file) of the function whose parameter it is (bead yonk-liyg; see
//!   `forward.rs`). Nor is a call to a function of the same file that
//!   returns only string literals (`this[Duration.normalizeUnit(unit)]`,
//!   bead yonk-kh18), or a direct value import that resolves unambiguously to
//!   such a function in another file (bead yonk-6x6y): the code mentions the
//!   function, which mentions the names directly or via a read-only const table (see `LiteralCalls`).
//!
//! `this.m` in a method of a top-level class `C` (arrow functions in
//! between keep `this`), and the name of a method `m` of `C` itself,
//! mention `m` only in `C`'s lineage: its bases and subclasses at any
//! distance (bead yonk-j2rm; see `graph.rs`), not in every class that
//! has an `m`. Luxon's `DateTime.toJSON` calls `this.toISO()`, which is
//! never `Duration.toISO`. Where `this` may be another object the plain
//! mention stays: a `this` some other function binds (`function () {}`,
//! an object literal's method, a field initializer), a class expression
//! or nested class, a class whose `prototype` its file touches
//! (`C.prototype.m.call(o)`, borrowed methods), a class that keeps its
//! methods, and a name the symbol also mentions any other way.
//! `inst.m` on a `const inst = new C(...)` (or a static factory of `C`)
//! of the same function goes the same way (beads yonk-88k3 and yonk-l55j,
//! see `local_receivers.rs`): luxon's `DateTime.fromObject` calls
//! `inst.toISO()`. `C` may be a value import; the graph narrows the call only
//! when that name resolves to one split class. An imported static factory
//! keeps its plain mention, since this file cannot check its return values.
//! A call of a same-file helper whose every return is such an instance of one
//! class is a receiver too (bead yonk-dywjv); a helper returning an imported
//! static factory's result is not.
//! `this.f.m` in an instance method or constructor of a top-level class `C`
//! without bases or subclasses resolves the same way when field `f` is only
//! ever assigned instances of one class `D` during construction, with no
//! conflicting member `f`, parameter property, dynamic `this` mutation, or
//! other write to `.f` in the file (bead yonk-gwjg, see `this_fields.rs`).
//!
//! Residual risk, accepted: a member name that reaches a computed access
//! from outside the code the test runs (a JSON fixture, an environment
//! variable), or a built name passed along in a way `forward.rs` doesn't
//! follow (see its docs); a method called with
//! another `this` from another file (`C.prototype.m.call(o)`, `o.f =
//! c.m; o.f()`), which then reaches `o`'s members; another file
//! monkeypatching `C.prototype`; a third-party library
//! calling a method of a base-less in-repo class by a name outside
//! [`PROTOCOL_NAMES`] (a duck-typed plugin hook); and non-JS callers
//! (templates).

use super::scan::{unquote, ClassInfo, ImportScan};
use crate::parse::{named_children, text};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

/// Method names the language, Node, browsers or test runners call on
/// objects without the repo naming them: coercion and serialization,
/// thenables and iterators, the iterable and set-like protocols, DOM event
/// listeners, Jest's asymmetric matchers, Node's legacy `inspect`.
const PROTOCOL_NAMES: &[&str] = &[
    "constructor",
    "toString",
    "toLocaleString",
    "valueOf",
    "toJSON",
    "then",
    "catch",
    "finally",
    "next",
    "return",
    "throw",
    "length",
    "size",
    "has",
    "keys",
    "values",
    "entries",
    "forEach",
    "handleEvent",
    "inspect",
    "asymmetricMatch",
    "toAsymmetricMatcher",
    "getExpectedType",
    "jasmineToString",
];

/// Callees that look members up by a name given at run time, or list them.
const DYNAMIC_CALLS: &[&str] = &[
    "eval",
    "Function",
    "Object.getOwnPropertyNames",
    "Object.getOwnPropertyDescriptors",
    "Object.getOwnPropertyDescriptor",
    "Object.defineProperty",
    "Object.defineProperties",
];

/// Record the module's classes in `out.classes`, the split methods in
/// `out.members`, and where its code looks members up by a computed name
/// in `out.dynamic_at`.
pub(super) fn scan(root: Node, src: &str, out: &mut ImportScan) {
    // Top-level class declarations, and names top-level code passes to a
    // call (which may wrap or extend the class).
    let mut candidates: Vec<Node> = Vec::new();
    let mut passed: BTreeSet<&str> = BTreeSet::new();
    let mut imported: Vec<&str> = Vec::new();
    for stmt in named_children(root) {
        if stmt.kind() == "export_statement" {
            type_reexports(stmt, src, out);
        }
        let decl = match stmt.kind() {
            "export_statement" => stmt
                .child_by_field_name("declaration")
                .or_else(|| stmt.child_by_field_name("value")),
            _ => Some(stmt),
        };
        match decl.map(|d| d.kind()) {
            Some("class_declaration" | "abstract_class_declaration" | "class") => {
                let decl = decl.expect("matched Some");
                // `export @dec class` puts the decorator on the statement.
                if !has_child(stmt, "decorator") {
                    candidates.push(decl);
                }
            }
            Some("function_declaration" | "generator_function_declaration") => {}
            // `ecma.rs` records `out.imports` only after this scan, so local
            // receiver scanning reads the value imports from the tree itself.
            Some("import_statement") => imported.extend(imported_names(stmt, src)),
            _ => passed.extend(call_arguments(stmt, src)),
        }
    }

    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut all: Vec<Node> = Vec::new();
    let mut keys = LiteralCalls::new(root, src);
    out.literal_functions = keys.literal_functions();
    let mut plain_tables = BTreeMap::new();
    let mut forward_index = forward::Index::new(root, src);
    // Classes whose `prototype` the file touches: their methods may run
    // with another `this` (`C.prototype.m.call(o)`, borrowed methods).
    let mut prototyped: BTreeSet<&str> = BTreeSet::new();
    let mut this_members: Vec<(&str, usize)> = Vec::new();
    let mut lexical: Vec<Node> = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "member_expression" => {
                let object = n.child_by_field_name("object");
                let property = n
                    .child_by_field_name("property")
                    .filter(|p| p.kind() == "property_identifier");
                match (object, property) {
                    (Some(o), Some(p)) if o.kind() == "this" => {
                        if let Some(class) = own_class(n, src) {
                            this_members.push((class, p.start_byte()));
                        }
                    }
                    (Some(o), Some(p)) if text(p, src) == "prototype" => {
                        prototyped.insert(text(o, src));
                    }
                    _ => {}
                }
            }
            // A method's own name calls nothing: at most, through `super`
            // or an override, a member of its class's lineage.
            "method_definition" | "method_signature" | "abstract_method_signature" => {
                let name = n
                    .child_by_field_name("name")
                    .filter(|p| p.kind() == "property_identifier");
                if let Some((name, class)) = name.zip(method_class(n, src)) {
                    this_members.push((class, name.start_byte()));
                }
            }
            "lexical_declaration" => lexical.push(n),
            "class_declaration" | "abstract_class_declaration" | "class" => {
                all.push(n);
                if let Some(name) = n.child_by_field_name("name") {
                    *counts.entry(text(name, src)).or_default() += 1;
                }
            }
            "subscript_expression" => {
                // A custom __proto__ can expose inherited class members.
                let literal = n.child_by_field_name("object").is_some_and(|o| {
                    if o.kind() != "identifier" {
                        return plain_literal(o, src);
                    }
                    // A private read-only table cannot inherit class members.
                    // Its values need not themselves be literal keys.
                    let name = text(o, src);
                    *plain_tables.entry(name).or_insert_with(|| {
                        let tables = Tables {
                            root,
                            uses: &keys.uses,
                            complete: keys.identifiers_complete,
                        };
                        read_only_table(&tables, name, src, |object| {
                            // A getter can leak or mutate its receiver on a read.
                            plain_literal(object, src) && !has_child(object, "method_definition")
                        })
                    })
                });
                if !literal && !written(n) && !local_dictionary_update(n, src) {
                    lookup(
                        n,
                        n.child_by_field_name("index"),
                        src,
                        &mut keys,
                        &mut forward_index,
                        out,
                    );
                }
            }
            "call_expression" | "new_expression" => {
                let callee = n
                    .child_by_field_name("function")
                    .or_else(|| n.child_by_field_name("constructor"));
                if callee.is_some_and(|c| dynamic_callee(c, src)) && !only_counted(n, src) {
                    out.dynamic_at.push(n.start_byte());
                }
            }
            "with_statement" => out.dynamic_at.push(n.start_byte()),
            // `const { [key]: v } = obj` reads `obj[key]`.
            "computed_property_name" if n.parent().is_some_and(|p| p.kind() == "pair_pattern") => {
                lookup(
                    n,
                    named_children(n).first().copied(),
                    src,
                    &mut keys,
                    &mut forward_index,
                    out,
                );
            }
            _ => {}
        }
        stack.extend(named_children(n));
    }

    forward::imported_calls(&mut forward_index, out);
    local_receivers::scan(
        root,
        &lexical,
        &candidates,
        &imported,
        &keys,
        src,
        &mut this_members,
    );
    this_fields::scan(
        root,
        &all,
        &candidates,
        &counts,
        &passed,
        &prototyped,
        &imported,
        src,
        &mut this_members,
        &mut out.this_field_sites,
    );
    out.this_members.extend(
        this_members
            .into_iter()
            .filter(|(class, _)| !prototyped.contains(class))
            .map(|(class, at)| (class.to_string(), at)),
    );

    for class in all {
        let name = class
            .child_by_field_name("name")
            .map_or("", |n| text(n, src));
        let split = !name.is_empty()
            && candidates.contains(&class)
            && counts.get(name) == Some(&1)
            && !passed.contains(name)
            && !has_child(class, "decorator");
        let members = split.then(|| methods(class, src)).flatten();
        match (members, bases(class, src).filter(|_| split)) {
            (Some(members), Some(bases)) => {
                for m in members {
                    out.members.push(format!("{name}.{m}"));
                }
                out.classes.push(ClassInfo {
                    name: name.to_string(),
                    bases,
                    whole: false,
                    local: false,
                });
            }
            _ => out.classes.push(ClassInfo {
                name: name.to_string(),
                bases: all_bases(class, src),
                whole: true,
                // A class in a function keeps its bases' methods too.
                local: false,
            }),
        }
    }
    out.classes
        .sort_by(|a, b| (a.whole, &a.name).cmp(&(b.whole, &b.name)));
}

pub(super) fn has_child(node: Node, kind: &str) -> bool {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).any(|c| c.kind() == kind);
    found
}

/// Local names bound by value imports in `statement`: the default import and
/// named imports, under their aliases. Type-only and namespace imports bind
/// no local class that `new C(...)` can resolve through this module.
fn imported_names<'s>(statement: Node, src: &'s str) -> Vec<&'s str> {
    if has_child(statement, "type") || has_child(statement, "typeof") {
        return Vec::new();
    }
    let Some(clause) = named_children(statement)
        .into_iter()
        .find(|n| n.kind() == "import_clause")
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in named_children(clause) {
        match part.kind() {
            "identifier" => out.push(text(part, src)),
            "named_imports" => {
                for spec in named_children(part) {
                    if spec.kind() != "import_specifier"
                        || has_child(spec, "type")
                        || has_child(spec, "typeof")
                    {
                        continue;
                    }
                    let local = spec
                        .child_by_field_name("alias")
                        .or_else(|| spec.child_by_field_name("name"));
                    if let Some(local) = local.filter(|n| n.kind() == "identifier") {
                        out.push(text(local, src));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Record re-exports that TypeScript erases, so the graph cannot use them as
/// proof of a runtime value export. `ecma.rs` intentionally keeps its ordinary
/// import behavior; this evidence is consulted only for deferred literal keys.
fn type_reexports(statement: Node, src: &str, out: &mut ImportScan) {
    let Some(source) = statement.child_by_field_name("source") else {
        return;
    };
    let type_statement = has_child(statement, "type") || has_child(statement, "typeof");
    let clause = named_children(statement)
        .into_iter()
        .find(|n| n.kind() == "export_clause");
    if let Some(clause) = clause {
        for spec in named_children(clause) {
            if spec.kind() != "export_specifier"
                || !(type_statement || has_child(spec, "type") || has_child(spec, "typeof"))
            {
                continue;
            }
            let exported = spec
                .child_by_field_name("alias")
                .or_else(|| spec.child_by_field_name("name"));
            if let Some(exported) = exported {
                out.type_reexports.push(unquote(text(exported, src)));
            }
        }
    } else if type_statement {
        out.type_reexport_all.push(unquote(text(source, src)));
    }
}

/// The identifiers passed as call (or `new`) arguments anywhere in `node`.
fn call_arguments<'s>(node: Node, src: &'s str) -> Vec<&'s str> {
    let mut out = Vec::new();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.kind() == "arguments" {
            let mut inner = named_children(n);
            while let Some(a) = inner.pop() {
                if matches!(a.kind(), "identifier" | "type_identifier") {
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

/// The `extends` expressions of `class` (TypeScript's `implements` names
/// only types).
pub(super) fn extends(class: Node) -> Vec<Node> {
    let Some(heritage) = named_children(class)
        .into_iter()
        .find(|c| c.kind() == "class_heritage")
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in named_children(heritage) {
        match child.kind() {
            // TypeScript: `extends_clause` holds the value(s).
            "extends_clause" => {
                let mut cursor = child.walk();
                out.extend(
                    child
                        .children_by_field_name("value", &mut cursor)
                        .filter(|v| v.is_named()),
                );
            }
            "implements_clause" | "comment" => {}
            // JavaScript: the expression itself.
            _ => out.push(child),
        }
    }
    out
}

/// The bases of `class` that must resolve to split classes, or `None` if
/// the class can't be split (`extends mixin(Base)`, any other expression).
fn bases(class: Node, src: &str) -> Option<Vec<String>> {
    extends(class)
        .into_iter()
        .map(|b| {
            matches!(b.kind(), "identifier" | "member_expression").then(|| text(b, src).to_string())
        })
        .collect()
}

/// Every name in the `extends` of a class that keeps its methods, call
/// arguments included (`extends mixin(Base)`): those keep theirs too.
pub(super) fn all_bases(class: Node, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = extends(class);
    while let Some(n) = stack.pop() {
        match n.kind() {
            "identifier" | "member_expression" => out.push(text(n, src).to_string()),
            _ => stack.extend(named_children(n)),
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The members of `class` (entity names: `m`, `get m`, `#m`) that only
/// code naming them can call, or `None` if the class can't be split (a
/// `static {}` block or a decorator in its body).
pub(super) fn methods(class: Node, src: &str) -> Option<Vec<String>> {
    let body = class.child_by_field_name("body")?;
    // Member name -> its entity names, and whether every binding of the
    // name is a plain method.
    let mut plain: BTreeMap<&str, (Vec<String>, bool)> = BTreeMap::new();
    for member in named_children(body) {
        match member.kind() {
            "method_definition" | "method_signature" | "abstract_method_signature" => {
                let name_node = member.child_by_field_name("name")?;
                let name = text(name_node, src);
                if !matches!(
                    name_node.kind(),
                    "property_identifier" | "private_property_identifier"
                ) {
                    // `[Symbol.iterator]()` runs unnamed; `["run"]()` and
                    // `"run"()` define `run` under another spelling.
                    if !name.starts_with("[Symbol.") {
                        return None;
                    }
                    continue;
                }
                let entity = entity_name(member, name, src);
                // A setter runs on `o[k] = v` with any key (see `written`).
                let ok = !has_child(member, "decorator")
                    && !PROTOCOL_NAMES.contains(&name)
                    && !name.starts_with('#')
                    && !entity.starts_with("set ");
                let e = plain.entry(name).or_insert((Vec::new(), true));
                e.0.push(entity);
                e.1 &= ok;
            }
            "public_field_definition" | "field_definition" => {
                // A field is set up by the constructor: part of the class.
                let name = member
                    .child_by_field_name("name")
                    .or_else(|| member.child_by_field_name("property"))
                    .map(|n| text(n, src));
                if has_child(member, "decorator") {
                    return None;
                }
                if let Some(name) = name {
                    plain.entry(name).or_insert((Vec::new(), true)).1 = false;
                }
            }
            "comment" | "index_signature" => {}
            // `static {}`, a decorator before a member: the class's own
            // code may reach any method.
            _ => return None,
        }
    }
    let mut out: Vec<String> = plain
        .into_values()
        .filter(|(_, ok)| *ok)
        .flat_map(|(names, _)| names)
        .collect();
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// The entity name of method `member` called `name`: `get name` and `set
/// name` for accessors (see `parse/ecma.rs`).
fn entity_name(member: Node, name: &str, src: &str) -> String {
    let mut cursor = member.walk();
    let accessor = member
        .children(&mut cursor)
        .take_while(|c| c.kind() != "property_identifier" && text(*c, src) != name)
        .find(|c| matches!(c.kind(), "get" | "set"))
        .map(|c| c.kind());
    match accessor {
        Some(a) => format!("{a} {name}"),
        None => name.to_string(),
    }
}

/// How a computed key is known to name only what some code wrote literally.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyStatus {
    /// Literals, variables, properties, arithmetic on them, or locally proven
    /// literal-returning calls.
    Static,
    /// The same, but with these direct value-import callees to resolve in the
    /// graph. Every branch of a compound key qualified.
    Deferred(Vec<String>),
    /// A call, concatenation or template that may build any name.
    Dynamic,
}

impl KeyStatus {
    fn and(self, other: KeyStatus) -> KeyStatus {
        use KeyStatus::{Deferred, Dynamic, Static};
        match (self, other) {
            (Dynamic, _) | (_, Dynamic) => Dynamic,
            (Deferred(mut a), Deferred(b)) => {
                a.extend(b);
                a.sort_unstable();
                a.dedup();
                Deferred(a)
            }
            (Deferred(names), Static) | (Static, Deferred(names)) => Deferred(names),
            (Static, Static) => Static,
        }
    }
}

/// A branch can forward a built name even when another branch calls a
/// literal helper. Keep both dependencies at the same lookup site.
fn lookup<'t>(
    node: Node<'t>,
    key: Option<Node<'t>>,
    src: &str,
    calls: &mut LiteralCalls,
    index: &mut forward::Index<'t, '_>,
    out: &mut ImportScan,
) {
    let at = node.start_byte();
    let mut variables = Vec::new();
    let status = key.map_or(KeyStatus::Dynamic, |k| {
        static_key(k, src, calls, &mut variables)
    });
    if status == KeyStatus::Dynamic {
        match own_class(node, src) {
            Some(class) => out.class_dynamic_at.push((class.to_string(), at)),
            None => out.dynamic_at.push(at),
        }
        return;
    }
    for variable in variables {
        match index.key(variable) {
            forward::Key::Written => {}
            forward::Key::Built => {
                out.dynamic_at.push(at);
                return;
            }
            forward::Key::Forwarded(entries) => out.forwarded.push((entries, at)),
        }
    }
    if let KeyStatus::Deferred(callees) = status {
        out.deferred_keys
            .push((at, callees, own_class(node, src).map(str::to_string)));
    }
}

/// String mentions are raw identifier words. Escapes, dollar signs
/// and other unsupported spellings cannot prove an exact edge.
fn mentioned_string(node: Node, src: &str) -> bool {
    super::scan::is_identifier(&unquote(text(node, src)))
}

/// Classify a computed key (see [`KeyStatus`] and [`LiteralCalls`]).
fn static_key<'t>(
    key: Node<'t>,
    src: &str,
    calls: &mut LiteralCalls,
    variables: &mut Vec<Node<'t>>,
) -> KeyStatus {
    use KeyStatus::{Dynamic, Static};
    match key.kind() {
        "identifier" | "member_expression" | "subscript_expression" => {
            variables.push(key);
            Static
        }
        "number"
        | "true"
        | "false"
        | "null"
        | "undefined"
        | "this"
        | "update_expression"
        | "private_property_identifier" => Static,
        "string" | "template_string" => {
            if !mentioned_string(key, src) {
                Dynamic
            } else {
                Static
            }
        }
        "call_expression" => calls.literal(key, src),
        "parenthesized_expression"
        | "unary_expression"
        | "non_null_expression"
        | "as_expression"
        | "satisfies_expression" => named_children(key)
            .first()
            .map_or(Dynamic, |k| static_key(*k, src, calls, variables)),
        "ternary_expression" => {
            ["consequence", "alternative"]
                .iter()
                .fold(Static, |status, field| {
                    let branch = key
                        .child_by_field_name(field)
                        .map_or(Dynamic, |k| static_key(k, src, calls, variables));
                    status.and(branch)
                })
        }
        "assignment_expression" => key
            .child_by_field_name("right")
            .map_or(Dynamic, |k| static_key(k, src, calls, variables)),
        "binary_expression" => {
            let (Some(left), Some(right)) = (
                key.child_by_field_name("left"),
                key.child_by_field_name("right"),
            ) else {
                return Dynamic;
            };
            let op = key.child_by_field_name("operator").map(|o| text(o, src));
            let operands = static_key(left, src, calls, variables)
                .and(static_key(right, src, calls, variables));
            match op {
                // `i + 1` and `cursor + i` for a counter `i` are
                // arithmetic; `"get" + name` and `a + b` may build a name.
                // A helper can return a string even with a numeric operand.
                Some("+")
                    if [left, right]
                        .iter()
                        .all(|n| matches!(n.kind(), "number" | "identifier"))
                        && (numeric(left, src) || numeric(right, src)) =>
                {
                    operands
                }
                Some("+") => Dynamic,
                _ => operands,
            }
        }
        _ => Dynamic,
    }
}

/// Whether `node` is a number literal or a local counter (bead yonk-fr6y):
/// a variable of the function using it, declared in a block or `for` around
/// the use, that is only ever given number literals (`let i;`, `i = 0`,
/// `i += 2`, `i++`) and otherwise only read. luxon's `simpleParse` reads
/// `match[cursor + i]` in its loop; a `+` with one such operand is index
/// arithmetic like `n + 1`, with the same accepted risk (a string `cursor`
/// would give `"get0"`). A `var` needs a number initializer, since it may
/// redeclare a parameter and keep its value.
fn numeric(node: Node, src: &str) -> bool {
    if node.kind() == "number" {
        return true;
    }
    if node.kind() != "identifier" {
        return false;
    }
    let name = text(node, src);
    let number = |v: Option<Node>| v.is_some_and(|v| v.kind() == "number");
    // The nearest block or `for` of the same function declaring `name`.
    let mut scope = None;
    let mut n = node.parent();
    while let Some(p) = n {
        let decls = match p.kind() {
            "statement_block" => named_children(p),
            "for_statement" => p.child_by_field_name("initializer").into_iter().collect(),
            "function_declaration"
            | "function_expression"
            | "function"
            | "arrow_function"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
            | "class_body"
            | "program" => {
                // A `var` belongs to the whole function: check every use.
                return scope.is_some() && every_use_numeric(p, name, src);
            }
            _ => Vec::new(),
        };
        if scope.is_some() {
            n = p.parent();
            continue;
        }
        let declarator = decls
            .into_iter()
            .filter(|d| matches!(d.kind(), "lexical_declaration" | "variable_declaration"))
            .flat_map(|d| named_children(d).into_iter().map(move |v| (d, v)))
            .find(|(_, v)| {
                v.kind() == "variable_declarator"
                    && v.child_by_field_name("name")
                        .is_some_and(|x| x.kind() == "identifier" && text(x, src) == name)
            });
        if let Some((decl, v)) = declarator {
            let lexical =
                decl.kind() == "lexical_declaration" && text(decl, src).starts_with("let");
            if !lexical && !number(v.child_by_field_name("value")) {
                return false;
            }
            scope = Some(p);
            if lexical {
                break;
            }
        }
        n = p.parent();
    }
    scope.is_some_and(|scope| every_use_numeric(scope, name, src))
}

/// Whether every use of `name` in `scope` (nested functions included)
/// gives it a number literal or only reads it.
fn every_use_numeric(scope: Node, name: &str, src: &str) -> bool {
    let number = |v: Option<Node>| v.is_some_and(|v| v.kind() == "number");
    identifiers(scope, name, src).into_iter().all(|id| {
        if id.kind() != "identifier" {
            return false;
        }
        let id = unwrapped(id);
        let Some(p) = id.parent() else {
            return false;
        };
        let target = |field: &str| p.child_by_field_name(field) == Some(id);
        match p.kind() {
            "variable_declarator" if target("name") => {
                number(p.child_by_field_name("value")) || p.child_by_field_name("value").is_none()
            }
            "assignment_expression" | "augmented_assignment_expression" if target("left") => {
                number(p.child_by_field_name("right"))
            }
            "update_expression" => true,
            "variable_declarator" | "pair" => target("value"),
            "binary_expression"
            | "subscript_expression"
            | "member_expression"
            | "assignment_expression"
            | "augmented_assignment_expression"
            | "arguments"
            | "array"
            | "return_statement"
            | "ternary_expression"
            | "unary_expression"
            | "expression_statement"
            | "template_substitution"
            | "if_statement"
            | "while_statement"
            | "do_statement"
            | "switch_statement"
            | "sequence_expression" => true,
            _ => false,
        }
    })
}

/// Calls whose result is always one of the string literals written in the
/// called function (bead yonk-kh18): luxon's `this[Duration.normalizeUnit(unit)]`,
/// where `normalizeUnit` returns a value of `{ hour: "hours", ... }[unit]`.
/// Such a key names only what the function mentions, and the code calling
/// it mentions the function, so the graph reaches those members through it.
///
/// A local callee must be `f(...)` for a top-level `function f` of this file,
/// or `C.m(...)` for a `static m()` of a top-level class `C` of this file;
/// neither async nor a generator. A direct `f(...)` through a value import is
/// deferred for the graph to apply the same top-level-function evidence in the
/// defining file. Every use of `f` must call it (a use that passes, shadows or
/// reassigns it may stand for another function);
/// `C` must never be reassigned, aliased or passed to a call, and no
/// `X.m = ...` anywhere in the file may replace `m`. Every `return` of the
/// function must give a string literal, an `a ? b : c`, `a || b`, `a ?? b`
/// or `a && b` of such values, a lookup in an object or array literal of
/// such values, or a local variable only ever initialized to such a value
/// and only read. A private module-level const table also qualifies if
/// only read and its values are strings containing plain identifier words.
/// Anything else (a parameter, a call)
/// keeps the key dynamic.
///
/// Residual risk, accepted: another file replacing `C.m` or `f` at run
/// time (as with any method), and a lookup like `{...}["toString"]` that
/// yields an inherited function rather than one of the values (no member
/// is named by a function's source text).
struct LiteralCalls<'t> {
    root: Node<'t>,
    /// Every identifier use, indexed once rather than walking the whole tree
    /// again for each top-level declaration or import.
    uses: BTreeMap<String, Vec<Node<'t>>>,
    /// Unique, unshadowed top-level functions with literal returns.
    local: BTreeSet<String>,
    /// The subset directly exported by their declaration. Only these are
    /// cross-file evidence: a private declaration does not shadow a star export.
    exported: BTreeSet<String>,
    /// Local names bound by value imports (aliases included).
    imported: BTreeSet<String>,
    /// False if an identifier had an unsupported escape; all narrowing is then
    /// refused, since raw source spellings cannot prove absence of shadowing.
    identifiers_complete: bool,
    /// Static method callee source text -> the answer, so each is checked once.
    seen: BTreeMap<String, bool>,
}

/// How deep [`literal_value`] follows variables before giving up.
const MAX_LITERAL_DEPTH: usize = 8;

impl<'t> LiteralCalls<'t> {
    fn new(root: Node<'t>, src: &str) -> Self {
        let mut identifiers_complete = true;
        let mut uses: BTreeMap<String, Vec<Node>> = BTreeMap::new();
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if value_identifier(n) {
                let raw = text(n, src);
                let key = identifier_key(raw).unwrap_or_else(|| {
                    identifiers_complete = false;
                    raw.to_string()
                });
                uses.entry(key).or_default().push(n);
            }
            stack.extend(named_children(n));
        }

        let mut declarations: BTreeMap<String, Vec<Node>> = BTreeMap::new();
        let mut direct_exports = BTreeSet::new();
        let mut imported = BTreeSet::new();
        for stmt in named_children(root) {
            let decl = match stmt.kind() {
                "export_statement" => stmt.child_by_field_name("declaration"),
                _ => Some(stmt),
            };
            if let Some(decl) = decl.filter(|d| d.kind() == "function_declaration") {
                if let Some(name) = decl.child_by_field_name("name") {
                    let raw = text(name, src);
                    let key = identifier_key(raw).unwrap_or_else(|| {
                        identifiers_complete = false;
                        raw.to_string()
                    });
                    // `export default function norm` exports `default`, not a
                    // named `norm`; a star export may provide the latter.
                    if stmt.kind() == "export_statement" && !has_child(stmt, "default") {
                        direct_exports.insert(key.clone());
                    }
                    declarations.entry(key).or_default().push(decl);
                }
            }
            if stmt.kind() == "import_statement" {
                for name in imported_names(stmt, src) {
                    match identifier_key(name) {
                        Some(key) => {
                            imported.insert(key);
                        }
                        None => identifiers_complete = false,
                    }
                }
            }
        }
        let tables = Tables {
            root,
            uses: &uses,
            complete: identifiers_complete,
        };
        let mut local = BTreeSet::new();
        let mut exported = BTreeSet::new();
        for (name, decls) in declarations {
            let [decl] = decls[..] else { continue };
            let empty = Vec::new();
            let uses = uses.get(&name).unwrap_or(&empty);
            if identifiers_complete
                && decl
                    .child_by_field_name("name")
                    .is_some_and(|n| text(n, src) == name)
                && top_function(decl, uses).is_some_and(|f| returns_literals(f, src, &tables))
            {
                if direct_exports.contains(&name) {
                    exported.insert(name.clone());
                }
                local.insert(name);
            }
        }
        LiteralCalls {
            root,
            uses,
            local,
            exported,
            imported,
            identifiers_complete,
            seen: BTreeMap::new(),
        }
    }

    fn literal_functions(&self) -> Vec<String> {
        self.exported.iter().cloned().collect()
    }

    /// Whether `call` is locally proven or can be deferred through an import.
    fn literal(&mut self, call: Node, src: &str) -> KeyStatus {
        if has_child(call, "optional_chain") {
            return KeyStatus::Dynamic;
        }
        let Some(callee) = call.child_by_field_name("function") else {
            return KeyStatus::Dynamic;
        };
        // Graph references retain raw spellings. Decode for shadow checks
        // only, never to certify a call without a matching dependency.
        let key = text(callee, src).to_string();
        if key.contains('\\') {
            return KeyStatus::Dynamic;
        }
        if callee.kind() == "identifier" {
            if self.local.contains(&key) {
                return KeyStatus::Static;
            }
            if self.imported.contains(&key) && self.import_only_called(&key) {
                return KeyStatus::Deferred(vec![key]);
            }
            return KeyStatus::Dynamic;
        }

        if let Some(&known) = self.seen.get(&key) {
            return if known {
                KeyStatus::Static
            } else {
                KeyStatus::Dynamic
            };
        }
        let function = match callee.kind() {
            "member_expression" if !has_child(callee, "optional_chain") => {
                match (
                    callee.child_by_field_name("object"),
                    callee.child_by_field_name("property"),
                ) {
                    (Some(c), Some(m))
                        if c.kind() == "identifier" && m.kind() == "property_identifier" =>
                    {
                        static_method(self.root, text(c, src), text(m, src), src)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let tables = Tables {
            root: self.root,
            uses: &self.uses,
            complete: self.identifiers_complete,
        };
        let ok = function.is_some_and(|f| returns_literals(f, src, &tables));
        self.seen.insert(key, ok);
        if ok {
            KeyStatus::Static
        } else {
            KeyStatus::Dynamic
        }
    }

    /// An imported binding qualifies only while every use outside its import
    /// is the callee of a plain, non-optional direct call. In particular, a
    /// parameter or local declaration with the same name rejects it.
    fn import_only_called(&self, name: &str) -> bool {
        self.identifiers_complete
            && self.uses.get(name).into_iter().flatten().all(|id| {
                let mut ancestor = id.parent();
                let mut in_import = false;
                while let Some(p) = ancestor {
                    if p.kind() == "import_statement" {
                        in_import = true;
                        break;
                    }
                    ancestor = p.parent();
                }
                in_import
                    || id.kind() == "identifier"
                        && id.parent().is_some_and(|p| {
                            p.kind() == "call_expression"
                                && p.child_by_field_name("function") == Some(*id)
                                && !has_child(p, "optional_chain")
                        })
            })
    }
}

/// The identity of a JavaScript identifier, decoding Unicode escapes so an
/// escaped declaration cannot shadow an import under a different dictionary
/// key. `None` refuses narrowing for an escape this helper cannot decode.
fn identifier_key(raw: &str) -> Option<String> {
    if !raw.contains('\\') {
        return Some(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        if chars.next() != Some('u') {
            return None;
        }
        let first = chars.next()?;
        let hex = if first == '{' {
            let mut hex = String::new();
            loop {
                match chars.next() {
                    Some('}') => break,
                    Some(c) if c.is_ascii_hexdigit() && hex.len() < 6 => hex.push(c),
                    _ => return None,
                }
            }
            hex
        } else {
            let mut hex = String::from(first);
            for _ in 0..3 {
                hex.push(chars.next()?);
            }
            hex
        };
        if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let code = u32::from_str_radix(&hex, 16).ok()?;
        out.push(char::from_u32(code)?);
    }
    Some(out)
}

/// Include shorthand properties and bindings. TypeScript class names bind
/// values too, even though the grammar marks them as type identifiers.
fn value_identifier(n: Node) -> bool {
    matches!(
        n.kind(),
        "identifier" | "shorthand_property_identifier" | "shorthand_property_identifier_pattern"
    ) || (n.kind() == "type_identifier"
        && n.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "class" | "class_declaration" | "abstract_class_declaration"
            ) && p.child_by_field_name("name") == Some(n)
        }))
}

/// All occurrences of the value name in the subtree, including shadow bindings.
fn identifiers<'t>(node: Node<'t>, name: &str, src: &str) -> Vec<Node<'t>> {
    let wanted = identifier_key(name);
    let mut out = Vec::new();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if value_identifier(n) {
            let raw = text(n, src);
            let same = match (&wanted, identifier_key(raw)) {
                (Some(wanted), Some(found)) => *wanted == found,
                // An unsupported escape makes the file-wide literal analysis
                // incomplete. Raw equality still serves the other callers.
                _ => raw == name,
            };
            if same {
                out.push(n);
            }
        }
        stack.extend(named_children(n));
    }
    out
}

/// Whether a unique top-level function declaration is neither async nor
/// shadowed, reassigned or passed around: every use except its own name calls
/// it directly. [`LiteralCalls::new`] supplies the already-indexed `uses`.
fn top_function<'t>(decl: Node<'t>, uses: &[Node<'t>]) -> Option<Node<'t>> {
    if has_child(decl, "async") {
        return None;
    }
    let own_name = decl.child_by_field_name("name");
    let only_called = uses.iter().all(|id| {
        Some(*id) == own_name
            || id.kind() == "identifier"
                && id.parent().is_some_and(|p| {
                    p.kind() == "call_expression" && p.child_by_field_name("function") == Some(*id)
                })
    });
    only_called.then_some(decl)
}

/// The `static method()` of the top-level class `class` of `root`, if it is
/// the class's only member of that name, `class` is only used in ways that
/// can't hand it to other code (never reassigned, aliased, passed or
/// returned), and nothing assigns to a property `method`.
fn static_method<'t>(root: Node<'t>, class: &str, method: &str, src: &str) -> Option<Node<'t>> {
    let mut classes = Vec::new();
    let mut stack = vec![root];
    let mut patched = false;
    while let Some(n) = stack.pop() {
        match n.kind() {
            "class_declaration" | "abstract_class_declaration" | "class"
                if n.child_by_field_name("name")
                    .is_some_and(|c| text(c, src) == class) =>
            {
                classes.push(n)
            }
            "assignment_expression" | "augmented_assignment_expression" => {
                // `X.m = f`, `X["m"] = f`.
                patched |= n.child_by_field_name("left").is_some_and(|l| {
                    let key = match l.kind() {
                        "member_expression" => l.child_by_field_name("property"),
                        "subscript_expression" => l.child_by_field_name("index"),
                        _ => None,
                    };
                    key.is_some_and(|k| text(k, src).trim_matches(['"', '\'', '`']) == method)
                });
            }
            _ => {}
        }
        stack.extend(named_children(n));
    }
    let [decl] = classes[..] else {
        return None;
    };
    let top = decl.parent().and_then(|p| match p.kind() {
        "export_statement" => p.parent(),
        _ => Some(p),
    });
    if patched
        || !matches!(
            decl.kind(),
            "class_declaration" | "abstract_class_declaration"
        )
        || top.map(|t| t.kind()) != Some("program")
    {
        return None;
    }
    // Uses that can't hand `class` to code that might replace `method`:
    // `C.x`, `new C()`, `x instanceof C`, `extends C`, exports, types.
    let escapes = identifiers(root, class, src).into_iter().any(|id| {
        let outer = unwrapped(id);
        id.kind() != "identifier"
            || !outer.parent().is_some_and(|p| match p.kind() {
                "member_expression" => p.child_by_field_name("object") == Some(outer),
                "new_expression" => p.child_by_field_name("constructor") == Some(outer),
                "binary_expression" => p
                    .child_by_field_name("operator")
                    .is_some_and(|o| text(o, src) == "instanceof"),
                "class_declaration" | "abstract_class_declaration" => {
                    p.child_by_field_name("name") == Some(outer)
                }
                "class_heritage" | "extends_clause" | "export_specifier" | "export_statement"
                | "type_query" => true,
                _ => false,
            })
    });
    if escapes {
        return None;
    }
    let body = decl.child_by_field_name("body")?;
    let mut members = named_children(body).into_iter().filter(|m| {
        m.child_by_field_name("name")
            .or_else(|| m.child_by_field_name("property"))
            .is_some_and(|n| text(n, src) == method)
    });
    let member = members.next()?;
    let plain = member.kind() == "method_definition"
        && member
            .child_by_field_name("name")
            .is_some_and(|n| n.kind() == "property_identifier")
        && has_child(member, "static")
        && !["async", "get", "set", "*"]
            .iter()
            .any(|k| has_child(member, k));
    (members.next().is_none() && plain).then_some(member)
}

/// `node`, or the outermost `(node)`, `node!`, `node as T` or `node
/// satisfies T` around it: what holds that decides how `node` is used.
pub(super) fn unwrapped(node: Node) -> Node {
    let mut node = node;
    while let Some(w) = node.parent().filter(|w| {
        matches!(
            w.kind(),
            "parenthesized_expression"
                | "as_expression"
                | "satisfies_expression"
                | "non_null_expression"
        )
    }) {
        node = w;
    }
    node
}

struct Tables<'a, 't> {
    root: Node<'t>,
    uses: &'a BTreeMap<String, Vec<Node<'t>>>,
    complete: bool,
}

/// The expression inside parentheses and erased TypeScript wrappers.
fn inner_expression(mut node: Node) -> Node {
    while matches!(
        node.kind(),
        "parenthesized_expression"
            | "as_expression"
            | "satisfies_expression"
            | "non_null_expression"
    ) {
        let Some(inner) = named_children(node)
            .into_iter()
            .find(|child| child.kind() != "comment")
        else {
            break;
        };
        node = inner;
    }
    node
}

/// Whether `name` is an unexported module-level `const` object of string
/// literals which is only read. Every binding of the name in the file is
/// checked, so a shadow or second declaration rejects the table too.
fn const_table(tables: &Tables, raw_name: &str, src: &str) -> bool {
    read_only_table(tables, raw_name, src, |object| {
        named_children(object)
            .into_iter()
            .filter(|child| child.kind() != "comment")
            .all(|pair| {
                pair.kind() == "pair"
                    && pair.child_by_field_name("value").is_some_and(|value| {
                        let v = inner_expression(value);
                        v.kind() == "string" && mentioned_string(v, src)
                    })
            })
    })
}

fn read_only_table(
    tables: &Tables,
    raw_name: &str,
    src: &str,
    accepts: impl FnOnce(Node) -> bool,
) -> bool {
    if !tables.complete {
        return false;
    }
    let Some(name) = identifier_key(raw_name) else {
        return false;
    };
    let Some(uses) = tables.uses.get(&name) else {
        return false;
    };
    // The index already groups declarations and references by decoded name.
    let Some((own_name, declarator)) = uses.iter().find_map(|&id| {
        let d = id.parent()?;
        let stmt = d.parent()?;
        (id.kind() == "identifier"
            && d.kind() == "variable_declarator"
            && d.child_by_field_name("name") == Some(id)
            && stmt.kind() == "lexical_declaration"
            && stmt.parent() == Some(tables.root)
            && has_child(stmt, "const")
            && named_children(stmt)
                .iter()
                .filter(|n| n.kind() == "variable_declarator")
                .count()
                == 1)
            .then_some((id, d))
    }) else {
        return false;
    };
    // scan_parsed records raw references. Decoding catches disguised writes,
    // but a differently spelled lookup would lose the edge to the table.
    if text(own_name, src) != raw_name {
        return false;
    }
    let Some(value) = declarator.child_by_field_name("value") else {
        return false;
    };
    let object = inner_expression(value);
    if object.kind() != "object" || !accepts(object) {
        return false;
    }
    uses.iter().copied().all(|id| {
        if id == own_name {
            return true;
        }
        if id.kind() != "identifier" {
            return false;
        }
        let outer = unwrapped(id);
        let Some(parent) = outer.parent() else {
            return false;
        };
        match parent.kind() {
            "subscript_expression" | "member_expression" => {
                parent.child_by_field_name("object") == Some(outer) && read_only(parent)
            }
            "binary_expression" => {
                parent.child_by_field_name("right") == Some(outer)
                    && parent
                        .child_by_field_name("operator")
                        .is_some_and(|operator| text(operator, src) == "in")
            }
            // `keyof typeof UNITS` is erased with the rest of the type.
            "type_query" => true,
            _ => false,
        }
    })
}

/// Whether the property access chain starting at `access` only reads the
/// object. Calls through the chain are rejected too: inherited methods such
/// as `__defineGetter__` can mutate it.
fn read_only(access: Node) -> bool {
    let mut top = access;
    loop {
        top = unwrapped(top);
        let Some(parent) = top.parent() else {
            return false;
        };
        if matches!(parent.kind(), "member_expression" | "subscript_expression")
            && parent.child_by_field_name("object") == Some(top)
        {
            top = parent;
        } else {
            break;
        }
    }
    let Some(parent) = top.parent() else {
        return false;
    };
    match parent.kind() {
        "assignment_expression" | "augmented_assignment_expression" => {
            parent.child_by_field_name("left") != Some(top)
        }
        "update_expression" => parent.child_by_field_name("argument") != Some(top),
        "unary_expression" => {
            parent.child_by_field_name("argument") != Some(top)
                || !parent
                    .child_by_field_name("operator")
                    .is_some_and(|operator| operator.kind() == "delete")
        }
        "for_in_statement" => parent.child_by_field_name("left") != Some(top),
        "call_expression" => parent.child_by_field_name("function") != Some(top),
        _ if parent.kind().contains("pattern") => false,
        _ => true,
    }
}

/// Whether every `return` of `function` (not of functions inside it) gives
/// a string literal (see [`literal_value`]).
fn returns_literals(function: Node, src: &str, tables: &Tables) -> bool {
    let Some(body) = function.child_by_field_name("body") else {
        return false;
    };
    if body.kind() != "statement_block" {
        return false;
    }
    let mut stack = named_children(body);
    while let Some(n) = stack.pop() {
        match n.kind() {
            "return_statement" => {
                let value = named_children(n)
                    .into_iter()
                    .find(|c| c.kind() != "comment");
                if value.is_some_and(|v| !literal_value(v, function, src, tables, 0)) {
                    return false;
                }
            }
            // Their returns and `this` are their own.
            "function_declaration"
            | "function_expression"
            | "function"
            | "arrow_function"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
            | "class_declaration"
            | "class" => {}
            // `yield` would make it a generator; `await` is only in async.
            "yield_expression" | "await_expression" => return false,
            _ => stack.extend(named_children(n)),
        }
    }
    true
}

/// Whether `value`, in `function`, is always a string literal written
/// there (or `undefined` from a missed lookup, which names no method).
fn literal_value(value: Node, function: Node, src: &str, tables: &Tables, depth: usize) -> bool {
    if depth > MAX_LITERAL_DEPTH {
        return false;
    }
    let lit = |v: Node| literal_value(v, function, src, tables, depth + 1);
    match value.kind() {
        "string" => mentioned_string(value, src),
        "parenthesized_expression"
        | "as_expression"
        | "satisfies_expression"
        | "non_null_expression" => named_children(value).first().is_some_and(|v| lit(*v)),
        "ternary_expression" => ["consequence", "alternative"]
            .iter()
            .all(|f| value.child_by_field_name(f).is_some_and(lit)),
        "binary_expression" => {
            let op = value.child_by_field_name("operator").map(|o| text(o, src));
            matches!(op, Some("||" | "??" | "&&"))
                && ["left", "right"]
                    .iter()
                    .all(|f| value.child_by_field_name(f).is_some_and(lit))
        }
        // `{ hour: "hours", ... }[unit]`, `["a", "b"][i]`.
        "subscript_expression" => value.child_by_field_name("object").is_some_and(|o| {
            let items = named_children(o)
                .into_iter()
                .filter(|c| c.kind() != "comment");
            match o.kind() {
                "object" => items
                    .into_iter()
                    .all(|p| p.kind() == "pair" && p.child_by_field_name("value").is_some_and(lit)),
                "array" => items.into_iter().all(lit),
                "identifier" => const_table(tables, text(o, src), src),
                _ => false,
            }
        }),
        "identifier" => {
            let name = text(value, src);
            let mut declared = false;
            for id in identifiers(function, name, src) {
                match id.kind() {
                    "identifier" => {}
                    // `{ name }` reads it; `({ name } = o)` rebinds it.
                    "shorthand_property_identifier" => continue,
                    _ => return false,
                }
                // `(name) = v` and `name! = v` rebind it.
                let id = unwrapped(id);
                let Some(p) = id.parent() else {
                    return false;
                };
                match p.kind() {
                    "variable_declarator" if p.child_by_field_name("name") == Some(id) => {
                        // Declared in a nested block or function, `name`
                        // may be another variable where it is returned.
                        declared |= p.parent().and_then(|d| d.parent())
                            == function.child_by_field_name("body");
                        if p.child_by_field_name("value").is_some_and(|v| !lit(v)) {
                            return false;
                        }
                    }
                    // Reads: none of these rebinds `name`.
                    "variable_declarator" | "pair" => {
                        if p.child_by_field_name("value") != Some(id) {
                            return false;
                        }
                    }
                    "member_expression" | "subscript_expression" => {
                        // `name.x = v` and `name[k] = v` set a property of
                        // a string: no rebinding.
                    }
                    "return_statement"
                    | "unary_expression"
                    | "binary_expression"
                    | "ternary_expression"
                    | "arguments"
                    | "template_substitution"
                    | "expression_statement"
                    | "if_statement"
                    | "switch_statement"
                    | "throw_statement" => {}
                    _ => return false,
                }
            }
            declared
        }
        _ => false,
    }
}

/// Only exempt direct literal lookups when the prototype is predictable.
/// Treat escaped keys as possible __proto__ spellings without decoding them.
fn plain_literal(object: Node, src: &str) -> bool {
    match object.kind() {
        "array" => true,
        "object" => named_children(object).into_iter().all(|child| {
            let key = match child.kind() {
                "pair" => child.child_by_field_name("key"),
                "method_definition" => child.child_by_field_name("name"),
                "shorthand_property_identifier" => Some(child),
                "comment" | "spread_element" => return true,
                _ => return false,
            };
            key.is_some_and(|key| {
                let raw = text(key, src);
                !raw.contains("__proto__") && !raw.contains('\\')
            })
        }),
        _ => false,
    }
}

/// An update reads no class member if its receiver is a fresh function-local
/// {} that never escapes before return and keeps its original prototype.
/// Only exempt updates: ordinary reads still go through lookup.
fn local_dictionary_update(subscript: Node, src: &str) -> bool {
    let a = unwrapped(subscript);
    if !a.parent().is_some_and(|p| match p.kind() {
        "update_expression" => true,
        "augmented_assignment_expression" => p.child_by_field_name("left") == Some(a),
        _ => false,
    }) {
        return false;
    }
    let Some(id) = subscript
        .child_by_field_name("object")
        .filter(|n| n.kind() == "identifier")
    else {
        return false;
    };
    let name = text(id, src);
    let mut binding = None;
    let mut current = subscript;
    while let Some(scope) = current.parent() {
        current = scope;
        match scope.kind() {
            "function_declaration"
            | "function_expression"
            | "arrow_function"
            | "method_definition"
            | "generator_function"
            | "generator_function_declaration" => {
                return binding.is_some_and(|(block, decl)| dictionary_uses(block, decl, src));
            }
            "class_body" | "program" | "with_statement" => return false,
            "statement_block" if binding.is_none() => {
                for statement in named_children(scope)
                    .into_iter()
                    .filter(|n| n.kind() == "lexical_declaration")
                {
                    for decl in named_children(statement) {
                        let Some(key) = decl
                            .child_by_field_name("name")
                            .filter(|k| text(*k, src) == name)
                        else {
                            continue;
                        };
                        if decl.end_byte() > subscript.start_byte()
                            || !decl
                                .child_by_field_name("value")
                                .is_some_and(|v| v.kind() == "object" && v.named_child_count() == 0)
                        {
                            return false;
                        }
                        binding = Some((scope, key));
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// Reject aliases, shadow bindings, calls with the dictionary as receiver,
/// and writes that could install a class instance via __proto__.
fn dictionary_uses(block: Node, binding: Node, src: &str) -> bool {
    identifiers(block, text(binding, src), src)
        .into_iter()
        .all(|id| {
            if id == binding {
                return true;
            }
            let id = unwrapped(id);
            let Some(access) = id.parent() else {
                return false;
            };
            if access.kind() == "return_statement" {
                return access.parent() == Some(block);
            }
            if access.child_by_field_name("object") != Some(id) {
                return false;
            }
            let a = unwrapped(access);
            if a.parent().is_some_and(|p| {
                p.kind() == "call_expression" && p.child_by_field_name("function") == Some(a)
            }) {
                return false;
            }
            match access.kind() {
                "member_expression" => access.child_by_field_name("property").is_some_and(|key| {
                    let raw = text(key, src);
                    !raw.contains("__proto__") && !raw.contains('\\')
                }),
                "subscript_expression" => access.child_by_field_name("index").is_some_and(|key| {
                    key.kind() == "number"
                        || (matches!(key.kind(), "string" | "template_string")
                            && mentioned_string(key, src)
                            && unquote(text(key, src)) != "__proto__")
                        || !may_store_object(a, src)
                }),
                _ => false,
            }
        })
}

fn may_store_object(access: Node, src: &str) -> bool {
    let Some(p) = access.parent() else {
        return true;
    };
    let left = p.child_by_field_name("left") == Some(access);
    match p.kind() {
        "assignment_expression" | "for_in_statement" => left,
        // Object.prototype is truthy and non-null, so ||= and ??= skip
        // assignment. Arithmetic and ++/-- only produce primitives.
        "augmented_assignment_expression" => {
            left && p
                .child_by_field_name("operator")
                .map_or(true, |op| text(op, src) == "&&=")
        }
        "type_assertion" => true,
        kind => kind.contains("pattern"),
    }
}

/// Whether `subscript` is only written (`o[k] = v`): that calls no
/// method, only a setter, and setters never split (see [`methods`]).
fn written(subscript: Node) -> bool {
    subscript.parent().is_some_and(|p| {
        p.kind() == "assignment_expression" && p.child_by_field_name("left") == Some(subscript)
    })
}

/// For `this[key]` or `this.name` in a method of a top-level named class
/// (arrow functions in between keep `this`), that class's name. `None` for
/// any other receiver, or a `this` some other function binds.
fn own_class<'s>(access: Node, src: &'s str) -> Option<&'s str> {
    let object = access.child_by_field_name("object")?;
    if object.kind() != "this" {
        return None;
    }
    let mut n = access.parent();
    while let Some(p) = n {
        match p.kind() {
            "arrow_function" => {}
            "method_definition" => return method_class(p, src),
            "function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "generator_function_declaration"
            | "class_body"
            | "program" => return None,
            _ => {}
        }
        n = p.parent();
    }
    None
}

/// For a method of a top-level named class declaration, that class's name.
pub(super) fn method_class<'s>(method: Node, src: &'s str) -> Option<&'s str> {
    let class = method
        .parent()
        .filter(|b| b.kind() == "class_body")?
        .parent()?;
    let top = class.parent().and_then(|p| match p.kind() {
        "export_statement" => p.parent(),
        _ => Some(p),
    });
    if !matches!(
        class.kind(),
        "class_declaration" | "abstract_class_declaration"
    ) || top.map(|t| t.kind()) != Some("program")
    {
        return None;
    }
    class.child_by_field_name("name").map(|c| text(c, src))
}

/// Whether the names `call` lists are only counted:
/// `Object.getOwnPropertyNames(o).length`.
fn only_counted(call: Node, src: &str) -> bool {
    call.parent().is_some_and(|p| {
        p.kind() == "member_expression"
            && p.child_by_field_name("object") == Some(call)
            && p.child_by_field_name("property")
                .is_some_and(|q| text(q, src) == "length")
    })
}

/// Whether calling `callee` looks members up by a computed name or lists
/// them: `Reflect.get(o, k)`, `Object.getOwnPropertyNames(C.prototype)`.
fn dynamic_callee(callee: Node, src: &str) -> bool {
    if !matches!(callee.kind(), "identifier" | "member_expression") {
        return false;
    }
    let name: String = text(callee, src).split_whitespace().collect();
    let name = name.replace("?.", ".");
    name.starts_with("Reflect.") || DYNAMIC_CALLS.contains(&name.as_str())
}

mod forward;
mod local_receivers;
mod this_fields;

#[cfg(test)]
mod tests;
