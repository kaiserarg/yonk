//! Instance fields of a known class (`this.f.m()`, bead yonk-gwjg).
//!
//! `this.f.m` in an instance method (or constructor) of a top-level class `C`
//! calls `D`'s `m` (or one of `D`'s lineage's), not every reached class's `m`,
//! when `C` has no bases or subclasses and field `f` is only ever assigned
//! instances of one class `D` (`new D(...)`, a static factory of `D`, or
//! `new this(...)` when `D` is `C`) in `C`'s constructor or non-static field
//! initializers, with no writes to `f` anywhere else in the file and no dynamic
//! `this[k] = ...` or `Object.assign(this, ...)` mutations on `C`:
//!
//! ```js
//! class Wrapper {
//!   constructor(ms) {
//!     this.s = new DateTime(ms);
//!   }
//!   toISO() {
//!     return this.s.toISO(); // DateTime.toISO, never Duration.toISO
//!   }
//! }
//! ```
//!
//! `D` may be a top-level class declared in this file or a value-imported
//! class (verified via [`Symbol::this_refs`](super::super::scan::Symbol::this_refs)
//! and [`Symbol::field_refs`](super::super::scan::Symbol::field_refs) in the
//! graph). Any class whose prototype the file touches, any conflicting member
//! (`f()`, `get f()`, `set f(v)`), any TypeScript parameter property, any
//! cross-file base or subclass of `C` (checked in `graph.rs`), or any other
//! write to `.f` in the file keeps the plain mention.
//!
//! Residual risk, accepted, as for `this.m` and `C.prototype`: another file
//! mutating `c.f = ...` on an instance or passing `this` out to a mutating
//! helper, or monkeypatching `C.prototype` / `D.prototype`.

use super::local_receivers;
use crate::parse::{named_children, text};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

struct ClassState<'t, 's> {
    class: Node<'t>,
    constructor: Option<Node<'t>>,
    conflicts: BTreeSet<&'s str>,
    field_inits: BTreeMap<&'s str, Vec<(Node<'t>, Node<'t>)>>,
    poisoned_class: bool,
}

struct WriteState<'t, 's, 'p> {
    eligible: BTreeMap<&'s str, ClassState<'t, 's>>,
    prototyped: &'p BTreeSet<&'s str>,
    src: &'s str,
    ctor_assigns: BTreeMap<(&'s str, &'s str), Vec<(Node<'t>, Node<'t>)>>,
    poisoned_fields: BTreeSet<(&'s str, String)>,
    global_poisoned: BTreeSet<String>,
    poisoned_classes: BTreeSet<&'s str>,
}

/// For each eligible top-level class `C` whose instance field `f` is proven to
/// only ever hold instances of one class `D`, push `(D, start byte of m)` to
/// `this_members` and `start byte of m` to `this_field_sites` for every
/// `this.f.m` in `C`'s instance methods and constructor.
#[allow(clippy::too_many_arguments)]
pub(super) fn scan<'s>(
    root: Node,
    all: &[Node],
    candidates: &[Node],
    counts: &BTreeMap<&'s str, usize>,
    passed: &BTreeSet<&'s str>,
    prototyped: &BTreeSet<&'s str>,
    imported: &[&'s str],
    src: &'s str,
    this_members: &mut Vec<(&'s str, usize)>,
    this_field_sites: &mut Vec<usize>,
) {
    let mut subclassed: BTreeSet<String> = BTreeSet::new();
    for &class in all {
        subclassed.extend(super::all_bases(class, src));
    }

    let mut eligible: BTreeMap<&'s str, ClassState> = BTreeMap::new();
    for &class in candidates {
        if !matches!(
            class.kind(),
            "class_declaration" | "abstract_class_declaration"
        ) {
            continue;
        }
        let Some(name) = class.child_by_field_name("name").map(|n| text(n, src)) else {
            continue;
        };
        if name.is_empty()
            || counts.get(name) != Some(&1)
            || passed.contains(name)
            || prototyped.contains(name)
            || super::has_child(class, "decorator")
            || subclassed.contains(name)
            || !super::extends(class).is_empty()
            || super::methods(class, src).is_none()
            || !local_receivers::preserves_instance(name, candidates, src)
        {
            continue;
        }
        if let Some(state) = inspect_class(class, src) {
            eligible.insert(name, state);
        }
    }
    if eligible.is_empty() {
        return;
    }

    let mut writes = WriteState {
        eligible,
        prototyped,
        src,
        ctor_assigns: BTreeMap::new(),
        poisoned_fields: BTreeSet::new(),
        global_poisoned: BTreeSet::new(),
        poisoned_classes: BTreeSet::new(),
    };
    collect_writes(root, &mut writes);

    let mut imported_reads: BTreeMap<&'s str, bool> = BTreeMap::new();
    let mut preserves: BTreeMap<&'s str, bool> = BTreeMap::new();
    let mut resolved_fields: BTreeMap<(&'s str, &'s str), &'s str> = BTreeMap::new();

    for (&c_name, state) in &writes.eligible {
        if state.poisoned_class || writes.poisoned_classes.contains(c_name) {
            continue;
        }
        let mut fields: BTreeSet<&'s str> = state.field_inits.keys().copied().collect();
        for &(owner, fname) in writes.ctor_assigns.keys() {
            if owner == c_name {
                fields.insert(fname);
            }
        }
        for fname in fields {
            if state.conflicts.contains(fname)
                || writes.global_poisoned.contains(fname)
                || writes
                    .poisoned_fields
                    .iter()
                    .any(|(c, f)| *c == c_name && f == fname)
            {
                continue;
            }
            let mut assigns: Vec<(Node, Node)> = Vec::new();
            if let Some(inits) = state.field_inits.get(fname) {
                assigns.extend(inits.iter().copied());
            }
            if let Some(in_ctor) = writes.ctor_assigns.get(&(c_name, fname)) {
                assigns.extend(in_ctor.iter().copied());
            }
            if assigns.is_empty() {
                continue;
            }
            let mut target: Option<(&'s str, bool)> = None;
            let mut ok = true;
            for (scope, rhs) in assigns {
                let Some(found) = field_instance_of(rhs, candidates, imported, c_name, src) else {
                    ok = false;
                    break;
                };
                if target.is_some_and(|prev| prev != found) {
                    ok = false;
                    break;
                }
                let (d_name, is_imported) = found;
                if prototyped.contains(d_name) {
                    ok = false;
                    break;
                }
                if is_imported {
                    let plain = *imported_reads.entry(d_name).or_insert_with(|| {
                        local_receivers::only_used_outside_imports(root, d_name, src)
                    });
                    if !plain {
                        ok = false;
                        break;
                    }
                } else {
                    let safe_ctor = *preserves.entry(d_name).or_insert_with(|| {
                        local_receivers::preserves_instance(d_name, candidates, src)
                    });
                    if !safe_ctor || !local_receivers::only_used(scope, d_name, None, src) {
                        ok = false;
                        break;
                    }
                }
                target = Some(found);
            }
            if ok {
                if let Some((d_name, _)) = target {
                    resolved_fields.insert((c_name, fname), d_name);
                }
            }
        }
    }

    if resolved_fields.is_empty() {
        return;
    }

    for (&c_name, state) in &writes.eligible {
        if !resolved_fields.keys().any(|(c, _)| *c == c_name) {
            continue;
        }
        let Some(body) = state.class.child_by_field_name("body") else {
            continue;
        };
        let mut stack = named_children(body);
        while let Some(n) = stack.pop() {
            if n.kind() == "member_expression" {
                let object = n.child_by_field_name("object").map(unwrap_expr);
                let property = n
                    .child_by_field_name("property")
                    .filter(|p| p.kind() == "property_identifier");
                if let (Some(o), Some(p)) = (object, property) {
                    if o.kind() == "member_expression" {
                        let inner_obj = o.child_by_field_name("object").map(unwrap_expr);
                        let inner_prop = o
                            .child_by_field_name("property")
                            .filter(|f| f.kind() == "property_identifier");
                        if let (Some(io), Some(ip)) = (inner_obj, inner_prop) {
                            if io.kind() == "this"
                                && own_instance_method(o, src)
                                    .is_some_and(|(owner, _)| owner == c_name)
                            {
                                if let Some(&d_name) = resolved_fields.get(&(c_name, text(ip, src)))
                                {
                                    this_members.push((d_name, p.start_byte()));
                                    this_field_sites.push(p.start_byte());
                                }
                            }
                        }
                    }
                }
            }
            stack.extend(named_children(n));
        }
    }
}

fn inspect_class<'t, 's>(class: Node<'t>, src: &'s str) -> Option<ClassState<'t, 's>> {
    let body = class.child_by_field_name("body")?;
    let mut state = ClassState {
        class,
        constructor: None,
        conflicts: BTreeSet::new(),
        field_inits: BTreeMap::new(),
        poisoned_class: false,
    };
    for member in named_children(body) {
        match member.kind() {
            "method_definition" | "method_signature" | "abstract_method_signature" => {
                if super::has_child(member, "static") {
                    continue;
                }
                let Some(name_node) = member.child_by_field_name("name") else {
                    state.poisoned_class = true;
                    continue;
                };
                if name_node.kind() != "property_identifier" {
                    continue;
                }
                let name = text(name_node, src);
                if name == "constructor" {
                    if member.kind() == "method_definition"
                        && member.child_by_field_name("body").is_some()
                    {
                        if state.constructor.is_some() {
                            state.poisoned_class = true;
                        } else {
                            state.constructor = Some(member);
                            collect_param_properties(member, &mut state.conflicts, src);
                        }
                    }
                } else {
                    state.conflicts.insert(name);
                }
            }
            "public_field_definition" | "field_definition" => {
                if super::has_child(member, "static") {
                    continue;
                }
                let Some(name_node) = member
                    .child_by_field_name("name")
                    .or_else(|| member.child_by_field_name("property"))
                else {
                    state.poisoned_class = true;
                    continue;
                };
                match name_node.kind() {
                    "property_identifier" => {
                        if let Some(value) = member.child_by_field_name("value") {
                            state
                                .field_inits
                                .entry(text(name_node, src))
                                .or_default()
                                .push((member, value));
                        }
                    }
                    "private_property_identifier" => {}
                    _ => state.poisoned_class = true,
                }
            }
            _ => {}
        }
    }
    Some(state)
}

/// TypeScript parameter properties (`constructor(public f: D)`) assign `this.f`
/// from an argument provided by the caller.
fn collect_param_properties<'s>(ctor: Node, conflicts: &mut BTreeSet<&'s str>, src: &'s str) {
    let Some(params) = ctor.child_by_field_name("parameters") else {
        return;
    };
    for p in named_children(params) {
        if !matches!(p.kind(), "required_parameter" | "optional_parameter") {
            continue;
        }
        if !super::has_child(p, "accessibility_modifier") && !super::has_child(p, "readonly") {
            continue;
        }
        let pat = p
            .child_by_field_name("pattern")
            .and_then(|q| match q.kind() {
                "assignment_pattern" => q.child_by_field_name("left"),
                _ => Some(q),
            });
        if let Some(id) = pat.filter(|q| q.kind() == "identifier") {
            conflicts.insert(text(id, src));
        }
    }
}

fn collect_writes<'t, 's, 'p>(root: Node<'t>, state: &mut WriteState<'t, 's, 'p>) {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "call_expression" => {
                if mutates_this_call(n, state.src) {
                    if let Some((c, _)) = own_instance_method(n, state.src) {
                        if state.eligible.contains_key(c) {
                            state.poisoned_classes.insert(c);
                        }
                    }
                }
            }
            "assignment_expression" => {
                if let Some(left) = n.child_by_field_name("left") {
                    let right = n.child_by_field_name("right");
                    let target = unwrap_expr(left);
                    if matches!(target.kind(), "member_expression" | "subscript_expression") {
                        record_write_target(target, right, true, state);
                    } else {
                        let mut targets = Vec::new();
                        pattern_targets(target, &mut targets);
                        for t in targets {
                            record_write_target(t, None, false, state);
                        }
                    }
                }
            }
            "augmented_assignment_expression" => {
                if let Some(left) = n.child_by_field_name("left") {
                    record_write_target(unwrap_expr(left), None, false, state);
                }
            }
            "update_expression" => {
                if let Some(arg) = n.child_by_field_name("argument") {
                    record_write_target(unwrap_expr(arg), None, false, state);
                }
            }
            "unary_expression" => {
                if n.child_by_field_name("operator")
                    .or_else(|| n.child(0))
                    .is_some_and(|op| text(op, state.src) == "delete")
                {
                    if let Some(arg) = n.child_by_field_name("argument") {
                        record_write_target(unwrap_expr(arg), None, false, state);
                    }
                }
            }
            "for_in_statement" => {
                if let Some(left) = n.child_by_field_name("left") {
                    let mut targets = Vec::new();
                    pattern_targets(left, &mut targets);
                    for t in targets {
                        record_write_target(t, None, false, state);
                    }
                }
            }
            _ => {}
        }
        stack.extend(named_children(n));
    }
}

fn record_write_target<'t, 's, 'p>(
    target: Node<'t>,
    right: Option<Node<'t>>,
    direct_assign: bool,
    state: &mut WriteState<'t, 's, 'p>,
) {
    let src = state.src;
    match target.kind() {
        "member_expression" => {
            let Some(prop) = target
                .child_by_field_name("property")
                .filter(|p| p.kind() == "property_identifier")
            else {
                return;
            };
            let Some(obj) = target.child_by_field_name("object").map(unwrap_expr) else {
                return;
            };
            let fname = text(prop, src);
            if obj.kind() != "this" {
                state.global_poisoned.insert(fname.to_string());
                return;
            }
            match own_instance_method(target, src) {
                Some((c, method)) => {
                    if let Some(c_state) = state.eligible.get(c) {
                        if direct_assign && c_state.constructor == Some(method) {
                            if let Some(rhs) = right {
                                state
                                    .ctor_assigns
                                    .entry((c, fname))
                                    .or_default()
                                    .push((method, rhs));
                                return;
                            }
                        }
                        state.poisoned_fields.insert((c, fname.to_string()));
                    } else if state.prototyped.contains(c) {
                        state.global_poisoned.insert(fname.to_string());
                    }
                }
                None => {
                    state.global_poisoned.insert(fname.to_string());
                }
            }
        }
        "subscript_expression" => {
            let Some(obj) = target.child_by_field_name("object").map(unwrap_expr) else {
                return;
            };
            let index = target.child_by_field_name("index").map(unwrap_expr);
            let key = index.and_then(|i| plain_string(i, src));
            if obj.kind() != "this" {
                if let Some(name) = key {
                    state.global_poisoned.insert(name);
                }
                return;
            }
            match own_instance_method(target, src) {
                Some((c, _)) => {
                    if state.eligible.contains_key(c) {
                        match key {
                            Some(name) => {
                                state.poisoned_fields.insert((c, name));
                            }
                            None => {
                                state.poisoned_classes.insert(c);
                            }
                        }
                    } else if state.prototyped.contains(c) {
                        if let Some(name) = key {
                            state.global_poisoned.insert(name);
                        }
                    }
                }
                None => {
                    if let Some(name) = key {
                        state.global_poisoned.insert(name);
                    }
                }
            }
        }
        _ => {}
    }
}

fn pattern_targets<'t>(node: Node<'t>, out: &mut Vec<Node<'t>>) {
    let node = unwrap_expr(node);
    match node.kind() {
        "member_expression" | "subscript_expression" => out.push(node),
        "assignment_pattern" => {
            if let Some(left) = node.child_by_field_name("left") {
                pattern_targets(left, out);
            }
        }
        "pair_pattern" => {
            if let Some(value) = node.child_by_field_name("value") {
                pattern_targets(value, out);
            }
        }
        "rest_pattern" | "object_pattern" | "array_pattern" => {
            for c in named_children(node) {
                if c.kind() != "comment" {
                    pattern_targets(c, out);
                }
            }
        }
        _ => {}
    }
}

fn plain_string(node: Node, src: &str) -> Option<String> {
    match node.kind() {
        "string" => {
            let raw = text(node, src);
            (!raw.contains('\\')).then(|| super::unquote(raw))
        }
        "template_string" => {
            let raw = text(node, src);
            (!raw.contains('\\')
                && !named_children(node)
                    .iter()
                    .any(|c| c.kind() == "template_substitution"))
            .then(|| super::unquote(raw))
        }
        _ => None,
    }
}

fn mutates_this_call(call: Node, src: &str) -> bool {
    let Some(callee) = call.child_by_field_name("function") else {
        return false;
    };
    if callee.kind() != "member_expression" {
        return false;
    }
    let name: String = text(callee, src).split_whitespace().collect();
    let name = name.replace("?.", ".");
    if !matches!(
        name.as_str(),
        "Object.assign"
            | "Object.defineProperty"
            | "Object.defineProperties"
            | "Reflect.set"
            | "Reflect.defineProperty"
            | "Reflect.deleteProperty"
    ) {
        return false;
    }
    let Some(args) = call.child_by_field_name("arguments") else {
        return false;
    };
    named_children(args)
        .into_iter()
        .find(|a| a.kind() != "comment")
        .is_some_and(|first| unwrap_expr(first).kind() == "this")
}

/// Unwrap parenthesized and TypeScript type-assertion wrappers around an
/// expression without changing its runtime value.
fn unwrap_expr(mut node: Node) -> Node {
    while matches!(
        node.kind(),
        "parenthesized_expression"
            | "as_expression"
            | "satisfies_expression"
            | "non_null_expression"
    ) {
        let Some(inner) = named_children(node)
            .into_iter()
            .find(|c| c.kind() != "comment")
        else {
            break;
        };
        node = inner;
    }
    node
}

fn field_instance_of<'s>(
    value: Node,
    classes: &[Node],
    imported: &[&'s str],
    enclosing_class: &'s str,
    src: &'s str,
) -> Option<(&'s str, bool)> {
    let value = unwrap_expr(value);
    if value.kind() == "ternary_expression" {
        let c = field_instance_of(
            value.child_by_field_name("consequence")?,
            classes,
            imported,
            enclosing_class,
            src,
        )?;
        let a = field_instance_of(
            value.child_by_field_name("alternative")?,
            classes,
            imported,
            enclosing_class,
            src,
        )?;
        return (c == a).then_some(c);
    }
    if value.kind() == "new_expression"
        && value
            .child_by_field_name("constructor")
            .is_some_and(|c| c.kind() == "this")
    {
        return Some((enclosing_class, false));
    }
    local_receivers::instance_of(value, classes, imported, src)
}

/// The enclosing top-level class name and non-static `method_definition` for a
/// `this` inside an instance method or constructor (arrow functions in between
/// keep `this`). `None` for static methods, field initializers, plain
/// functions, object methods, and nested classes.
fn own_instance_method<'t, 's>(node: Node<'t>, src: &'s str) -> Option<(&'s str, Node<'t>)> {
    let mut n = node.parent();
    while let Some(p) = n {
        match p.kind() {
            "arrow_function" => {}
            "method_definition" => {
                if super::has_child(p, "static") {
                    return None;
                }
                return super::method_class(p, src).map(|c| (c, p));
            }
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
