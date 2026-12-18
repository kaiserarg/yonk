//! Keys that hold a name built elsewhere (bead yonk-liyg).
//!
//! `obj[key]` with a variable key mentions no member: the name it holds was
//! written literally somewhere the test runs. That fails when the name was
//! built by string concatenation or a template (`"get" + unit`,
//! `` `${unit}s` ``) and only then put in the variable, or passed to the
//! function holding the lookup:
//!
//! ```js
//! function get(o, key) { return o[key](); }      // the lookup
//! get(duration, "to" + unit);                     // the name is built here
//! const k = `${unit}s`; o[k];                     // or here
//! ```
//!
//! Like Python's forwarders (`python_classes.rs`), a lookup whose key is a
//! parameter of a named function follows the calls of that function, and of
//! the functions passing their own parameter on to it, through this file;
//! other files' calls are the graph's job (see [`imported_calls`] and
//! `Members::forwarders` in `graph.rs`). Unlike Python, a variable key
//! starts out as a mention (see the module docs of `ecma_classes.rs`), so
//! everything here only widens what a lookup mentions.
//!
//! Matching is by name, not by scope (a variable `k` built anywhere in the
//! file makes every `o[k]` dynamic; a call of any `x.get(...)` counts as a
//! call of `get`). Cross-file matching skips known built-in collection receivers.
//!
//! Also followed: `f.call(..)` / `f.apply(..)` (the arguments shift or come
//! from an array literal; `f.bind(..)` counts as built), names held in
//! arrays and objects (`['to' + u].map((k) => o[k])`, `{ key: 'to' + u }`,
//! `ks.push(..)`), anonymous callbacks and functions passed by name
//! (through the receiver or other arguments of the call, or an IIFE's arguments), and
//! chains through a parameter of a function in another file (see
//! [`imported_calls`]). Parentheses and TS assertions are transparent.
//! Callback results can carry built names. Holes and uncertain spread
//! positions count as built. We also keep call/apply/bind as method names.
//!
//! Only logical binary operators can pass through a container. Treat addition
//! with a numeric operand as arithmetic unless a string literal or a built
//! name (possibly in a container) suggests concatenation.
//!
//! Residual risk, accepted: adding a number to a variable holding a written
//! string can produce names such as `NaNfoo` or `Infinityfoo`;
//! destructured or rest parameters; callbacks
//! called by code in other files or by event emitters; `Reflect.apply`;
//! names stored in `this` fields; containers passed across files inside
//! nested calls; prototypes patched in other files or globals replaced via `globalThis`.

use super::super::scan::{ForwardEntry, ImportScan, ImportedCalls, ImportedVia};
use crate::parse::{named_children, text};
use std::collections::{BTreeMap, HashMap};
use tree_sitter::Node;

/// Most functions a chain of forwarders may pass a key through; a longer
/// one counts as building it.
const MAX_CHAIN: usize = 8;

/// What a variable key of a lookup holds.
pub(super) enum Key {
    /// A name some code wrote literally: the existing mention rules hold.
    Written,
    /// Possibly a name built at run time: the lookup mentions every member.
    Built,
    /// A parameter of the functions in the chain (the first holds the
    /// lookup), whose calls in this file pass written names; calls in other
    /// files decide (see [`ImportScan::forwarded`]).
    Forwarded(Vec<ForwardEntry>),
}

/// The calls and assignments of a file by name, collected in one walk.
pub(super) struct Index<'t, 's> {
    src: &'s str,
    root: Node<'t>,
    occurrences: HashMap<&'s str, Vec<Node<'t>>>,
    builtin: HashMap<&'s str, bool>,
    /// Callee name (`f` in `f(...)`, `x.f(...)`) -> its calls.
    calls: HashMap<&'s str, Vec<(Node<'t>, How)>>,
    /// Possible callback name -> original argument nodes, including wrappers.
    passed: HashMap<&'s str, Vec<Node<'t>>>,
    /// Variable name -> the values stored into it or its members
    /// (`x.push(v)`, `x[i] = v`, `x.p = v`).
    stored: HashMap<&'s str, Vec<Node<'t>>>,
    /// Memo of [`holds_var`](Self::holds_var).
    held: BTreeMap<&'s str, bool>,
    /// Variable name -> the values assigned to it (`let k = v`, `k = v`);
    /// `None` for a `k += v` with a non-numeric `v`.
    assigned: HashMap<&'s str, Vec<Option<Node<'t>>>>,
    /// Memo of [`built_var`](Self::built_var).
    built: BTreeMap<&'s str, bool>,
}

impl<'t, 's> Index<'t, 's> {
    fn builtin_receiver(&mut self, call: Node, how: How) -> bool {
        if how != How::Plain {
            return false;
        }
        let Some(object) = call
            .child_by_field_name("function")
            .filter(|f| f.kind() == "member_expression")
            .and_then(|f| f.child_by_field_name("object"))
            .filter(|o| o.kind() == "identifier")
        else {
            return false;
        };
        let name = text(object, self.src);
        if let Some(&known) = self.builtin.get(name) {
            return known;
        }
        let known = self.collection_constructor(name).is_some_and(|ctor| {
            // TS class declarations use type_identifier. Any possible local
            // binding or prototype access invalidates the global constructor.
            self.occurrences.get(ctor).is_some_and(|uses| {
                uses.iter().all(|&id| {
                    id.parent().is_some_and(|p| {
                        p.kind() == "new_expression"
                            && p.child_by_field_name("constructor") == Some(id)
                    })
                })
            })
        });
        self.builtin.insert(name, known);
        known
    }

    /// Require one top-level initialization and only non-writing member uses.
    fn collection_constructor(&self, name: &str) -> Option<&'s str> {
        const BUILTINS: &[&str] = &[
            "Map",
            "WeakMap",
            "Set",
            "WeakSet",
            "URLSearchParams",
            "Headers",
            "FormData",
        ];
        let mut constructor = None;
        for &id in self.occurrences.get(name)? {
            let parent = id.parent()?;
            match parent.kind() {
                "variable_declarator"
                    if constructor.is_none() && parent.child_by_field_name("name") == Some(id) =>
                {
                    let decl = parent.parent()?;
                    let scope = decl.parent()?;
                    if !matches!(decl.kind(), "lexical_declaration" | "variable_declaration")
                        || !(scope == self.root
                            || (scope.kind() == "export_statement"
                                && scope.parent() == Some(self.root)))
                    {
                        return None;
                    }
                    let value = parent.child_by_field_name("value")?;
                    let ctor = value.child_by_field_name("constructor")?;
                    if value.kind() != "new_expression"
                        || ctor.kind() != "identifier"
                        || !BUILTINS.contains(&text(ctor, self.src))
                    {
                        return None;
                    }
                    constructor = Some(text(ctor, self.src));
                }
                "member_expression" if parent.child_by_field_name("object") == Some(id) => {
                    let usage = parent.parent()?;
                    if matches!(
                        usage.kind(),
                        "assignment_expression" | "augmented_assignment_expression"
                    ) && usage.child_by_field_name("left") == Some(parent)
                    {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        constructor
    }

    pub(super) fn new(root: Node<'t>, src: &'s str) -> Self {
        let mut index = Index {
            src,
            root,
            occurrences: HashMap::new(),
            builtin: HashMap::new(),
            calls: HashMap::new(),
            passed: HashMap::new(),
            stored: HashMap::new(),
            held: BTreeMap::new(),
            assigned: HashMap::new(),
            built: BTreeMap::new(),
        };
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
                | "type_identifier" => {
                    index.occurrences.entry(text(n, src)).or_default().push(n);
                }
                "call_expression" => {
                    if let Some(args) = n.child_by_field_name("arguments") {
                        for arg in named_children(args) {
                            let id = unwrapped(arg);
                            if id.kind() == "identifier" {
                                index.passed.entry(text(id, src)).or_default().push(arg);
                            }
                        }
                    }
                    if let Some(f) = n.child_by_field_name("function") {
                        for (name, how) in callees(f, src) {
                            index.calls.entry(name).or_default().push((n, how));
                        }
                        // `x.push(v)` stores `v` into `x`.
                        if f.kind() == "member_expression" {
                            let method = f
                                .child_by_field_name("property")
                                .map(|p| text(p, src))
                                .unwrap_or_default();
                            let root = f.child_by_field_name("object").and_then(root_ident);
                            if let (true, Some(root), Some(args)) = (
                                matches!(
                                    method,
                                    "push" | "unshift" | "splice" | "add" | "set" | "concat"
                                ),
                                root,
                                n.child_by_field_name("arguments"),
                            ) {
                                index
                                    .stored
                                    .entry(text(root, src))
                                    .or_default()
                                    .extend(named_children(args));
                            }
                        }
                    }
                }
                "variable_declarator" => {
                    if let (Some(name), Some(value)) = (
                        n.child_by_field_name("name"),
                        n.child_by_field_name("value"),
                    ) {
                        if name.kind() == "identifier" {
                            index
                                .assigned
                                .entry(text(name, src))
                                .or_default()
                                .push(Some(value));
                        }
                    }
                }
                "assignment_expression" | "augmented_assignment_expression" => {
                    let left = n.child_by_field_name("left");
                    let right = n.child_by_field_name("right");
                    if let (Some(left), Some(right)) = (left, right) {
                        if matches!(left.kind(), "member_expression" | "subscript_expression") {
                            if let Some(root) = root_ident(left) {
                                index.stored.entry(text(root, src)).or_default().push(right);
                            }
                        }
                        if left.kind() == "identifier" {
                            let value = match n.kind() {
                                "assignment_expression" => Some(right),
                                // `k += "s"` builds; `i -= 1`, `i += 1` don't.
                                _ => {
                                    let op =
                                        n.child_by_field_name("operator").map(|o| text(o, src));
                                    op.is_some_and(|op| op != "+=" || surely_numeric(right, src))
                                        .then_some(right)
                                }
                            };
                            index
                                .assigned
                                .entry(text(left, src))
                                .or_default()
                                .push(value);
                        }
                    }
                }
                _ => {}
            }
            stack.extend(named_children(n));
        }
        index
    }

    /// Whether some assignment in the file may put a built name in a
    /// variable spelled `name`.
    fn built_var(&mut self, name: &'s str) -> bool {
        if let Some(&known) = self.built.get(name) {
            return known;
        }
        // A cycle (`k = k2; k2 = k`) counts as written while it is open.
        self.built.insert(name, false);
        let values = self.assigned.get(name).cloned().unwrap_or_default();
        let built = values
            .into_iter()
            .any(|v| v.map_or(true, |v| self.builds(v)));
        self.built.insert(name, built);
        built
    }

    /// Whether `value` may be a string built at run time: a concatenation,
    /// a template with substitutions, a variable assigned one, or a call
    /// given or called on one.
    fn builds(&mut self, value: Node<'t>) -> bool {
        let value = unwrapped(value);
        let src = self.src;
        match value.kind() {
            "arrow_function" | "function_expression" | "function" => {
                let Some(body) = value.child_by_field_name("body") else {
                    return false;
                };
                if body.kind() != "statement_block" {
                    return self.may_build(body);
                }
                let mut pending = vec![body];
                while let Some(node) = pending.pop() {
                    if node.kind() == "return_statement" {
                        if named_children(node)
                            .into_iter()
                            .any(|expr| self.may_build(expr))
                        {
                            return true;
                        }
                    } else if !FUNCTIONS.contains(&node.kind()) {
                        pending.extend(named_children(node));
                    }
                }
                false
            }
            "template_string" => named_children(value)
                .iter()
                .any(|c| c.kind() == "template_substitution"),
            "identifier" => self.built_var(text(value, src)),
            "binary_expression" => {
                let (Some(left), Some(right)) = (
                    value.child_by_field_name("left"),
                    value.child_by_field_name("right"),
                ) else {
                    return true;
                };
                let op = value.child_by_field_name("operator").map(|o| text(o, src));
                match op {
                    Some("+") => {
                        [left, right]
                            .iter()
                            .any(|n| matches!(unwrapped(*n).kind(), "string" | "template_string"))
                            || (!surely_numeric(left, src) && !surely_numeric(right, src))
                            || self.may_build(left)
                            || self.may_build(right)
                    }
                    Some("||" | "??" | "&&") => self.builds(left) || self.builds(right),
                    None => true,
                    _ => false,
                }
            }
            "ternary_expression" => ["consequence", "alternative"]
                .iter()
                .any(|f| value.child_by_field_name(f).is_some_and(|v| self.builds(v))),
            "await_expression" | "sequence_expression" | "assignment_expression" => {
                named_children(value)
                    .last()
                    .is_some_and(|v| self.builds(*v))
            }
            // `"a".concat(b)`, `[a, b].join("")`, `("get" + u).toLowerCase()`,
            // `String(` + "`${u}`" + `)`.
            "call_expression" => {
                let function = value.child_by_field_name("function");
                let method = function
                    .filter(|f| f.kind() == "member_expression")
                    .and_then(|f| f.child_by_field_name("property"))
                    .map(|p| text(p, src));
                if matches!(method, Some("concat" | "join")) {
                    return true;
                }
                let receiver = function
                    .filter(|f| f.kind() == "member_expression")
                    .and_then(|f| f.child_by_field_name("object"));
                receiver.is_some_and(|r| self.builds(r))
                    || value
                        .child_by_field_name("arguments")
                        .is_some_and(|a| named_children(a).into_iter().any(|a| self.builds(a)))
            }
            _ => false,
        }
    }

    /// Whether `value` may be, or may hold (in an array, an object, or a
    /// variable stored into), a name built at run time.
    fn may_build(&mut self, value: Node<'t>) -> bool {
        self.builds(value) || self.holds_built(value)
    }

    /// Whether the variable `name` is assigned, or stored into, something
    /// that may hold a built name.
    fn holds_var(&mut self, name: &'s str) -> bool {
        if let Some(&known) = self.held.get(name) {
            return known;
        }
        // A cycle counts as false while it is open.
        self.held.insert(name, false);
        let mut values: Vec<Node<'t>> = self.stored.get(name).cloned().unwrap_or_default();
        values.extend(
            self.assigned
                .get(name)
                .into_iter()
                .flatten()
                .filter_map(|v| *v),
        );
        let held = values.into_iter().any(|v| self.may_build(v));
        self.held.insert(name, held);
        held
    }

    /// Whether `value` is, or reads from, a container that may hold a
    /// built name.
    fn holds_built(&mut self, value: Node<'t>) -> bool {
        let value = unwrapped(value);
        let src = self.src;
        match value.kind() {
            "array" => named_children(value).into_iter().any(|c| self.may_build(c)),
            "spread_element" => named_children(value)
                .last()
                .is_some_and(|c| self.may_build(*c)),
            "object" => named_children(value).into_iter().any(|c| match c.kind() {
                "pair" => {
                    let key = c.child_by_field_name("key").filter(|k| {
                        k.kind() == "computed_property_name" && named_children(*k).last().is_some()
                    });
                    let key = key.and_then(|k| named_children(k).last().copied());
                    key.is_some_and(|k| self.may_build(k))
                        || c.child_by_field_name("value")
                            .is_some_and(|v| self.may_build(v))
                }
                "shorthand_property_identifier" => {
                    let name = text(c, src);
                    self.built_var(name) || self.holds_var(name)
                }
                "spread_element" => self.may_build(c),
                _ => false,
            }),
            "identifier" => self.holds_var(text(value, src)),
            "member_expression" | "subscript_expression" => value
                .child_by_field_name("object")
                .is_some_and(|o| self.holds_built(o)),
            "call_expression" => {
                let receiver = value
                    .child_by_field_name("function")
                    .filter(|f| f.kind() == "member_expression")
                    .and_then(|f| f.child_by_field_name("object"));
                receiver.is_some_and(|r| self.holds_built(r))
                    || value
                        .child_by_field_name("arguments")
                        .is_some_and(|a| named_children(a).into_iter().any(|a| self.may_build(a)))
            }
            "ternary_expression" => ["consequence", "alternative"].iter().any(|f| {
                value
                    .child_by_field_name(f)
                    .is_some_and(|v| self.holds_built(v))
            }),
            "binary_expression" => match value
                .child_by_field_name("operator")
                .map(|o| text(o, self.src))
            {
                Some("||" | "??" | "&&") => ["left", "right"].iter().any(|f| {
                    value
                        .child_by_field_name(f)
                        .map_or(true, |v| self.holds_built(v))
                }),
                None => true,
                _ => false,
            },
            "await_expression" | "sequence_expression" | "assignment_expression" => {
                named_children(value)
                    .last()
                    .is_some_and(|v| self.holds_built(*v))
            }
            _ => false,
        }
    }

    /// The arguments of `call` that fill the parameters of the function
    /// called, from position 0; `Err` when they can't be told (`bind`, an
    /// `apply` array that isn't a literal), which counts as a spread at 0.
    fn args(call: Node<'t>, how: How) -> Result<Vec<Node<'t>>, ()> {
        let all: Vec<Node<'t>> = call
            .child_by_field_name("arguments")
            .map(|a| {
                named_children(a)
                    .into_iter()
                    .filter(|a| a.kind() != "comment")
                    .collect()
            })
            .unwrap_or_default();
        match how {
            How::Plain => Ok(all),
            How::Call | How::Apply if all.first().is_some_and(|a| a.kind() == "spread_element") => {
                Err(())
            }
            How::Call => Ok(all.into_iter().skip(1).collect()),
            How::Apply => match all.get(1) {
                None => Ok(Vec::new()),
                Some(a) if a.kind() == "array" => {
                    // Named children omit holes, shifting later arguments.
                    let mut values = Vec::new();
                    let mut expecting_value = true;
                    for child in a.children(&mut a.walk()) {
                        match child.kind() {
                            "," if expecting_value => return Err(()),
                            "," => expecting_value = true,
                            "comment" | "[" | "]" => (),
                            _ => {
                                expecting_value = false;
                                values.push(child);
                            }
                        }
                    }
                    Ok(values)
                }
                Some(_) => Err(()),
            },
            How::Bind => Err(()),
        }
    }

    /// What the key `key` of a lookup holds: an identifier, or a member or
    /// subscript expression read from one (`opts.key`, `ks[i]`).
    pub(super) fn key(&mut self, key: Node<'t>) -> Key {
        let src = self.src;
        if self.may_build(key) {
            return Key::Built;
        }
        let Some(root) = root_ident(key) else {
            return Key::Written;
        };
        let name = text(root, src);
        if self.built_var(name) || self.holds_var(name) {
            return Key::Built;
        }
        let Some((function, index)) = binding(root, name, src) else {
            return Key::Written;
        };
        self.chain(function, index, name)
    }

    /// What parameter `param` (at `index`) of `function` holds, following
    /// the calls in this file.
    fn chain(&mut self, function: Node<'t>, index: usize, param: &'s str) -> Key {
        let src = self.src;
        let mut entries: Vec<ForwardEntry> = Vec::new();
        let mut todo = vec![(function, index, param)];
        while let Some((function, index, param)) = todo.pop() {
            let Some(fname) = function_name(function, src) else {
                if self.follow_callback(function, index, &mut todo) {
                    return Key::Built;
                }
                continue;
            };
            let entry = ForwardEntry {
                name: fname.to_string(),
                index: u32::try_from(index).ok(),
                param: param.to_string(),
            };
            if entries.contains(&entry) {
                continue;
            }
            if entries.len() == MAX_CHAIN {
                return Key::Built;
            }
            entries.push(entry);
            let calls = self.calls.get(fname).cloned().unwrap_or_default();
            for (call, how) in calls {
                let Ok(args) = Self::args(call, how) else {
                    return Key::Built;
                };
                if args
                    .iter()
                    .take(index + 1)
                    .any(|a| a.kind() == "spread_element")
                {
                    return Key::Built;
                }
                let Some(&arg) = args.get(index) else {
                    continue;
                };
                if self.follow(arg, &mut todo) {
                    return Key::Built;
                }
            }
            for arg in self.passed.get(fname).cloned().unwrap_or_default() {
                if self.follow_callback(arg, index, &mut todo) {
                    return Key::Built;
                }
            }
        }
        if entries.is_empty() {
            return Key::Written;
        }
        entries[1..].sort_unstable();
        entries.dedup();
        Key::Forwarded(entries)
    }

    fn follow_callback(
        &mut self,
        callback: Node<'t>,
        index: usize,
        todo: &mut Vec<(Node<'t>, usize, &'s str)>,
    ) -> bool {
        self.sources(callback, index)
            .into_iter()
            .any(|source| self.follow(source, todo))
    }

    /// Report a built name or queue the parameter forwarding this value.
    fn follow(&mut self, source: Node<'t>, todo: &mut Vec<(Node<'t>, usize, &'s str)>) -> bool {
        if self.may_build(source) {
            return true;
        }
        let source = unwrapped(source);
        if source.kind() == "identifier" {
            let passed = text(source, self.src);
            if let Some((caller, at)) = binding(source, passed, self.src) {
                todo.push((caller, at, passed));
            }
        }
        false
    }

    /// Expressions that may supply parameter `index` of callback `f`.
    fn sources(&mut self, f: Node<'t>, index: usize) -> Vec<Node<'t>> {
        let mut outer = f;
        while let Some(p) = outer.parent() {
            if p.kind() != "parenthesized_expression" {
                break;
            }
            outer = p;
        }
        let Some(parent) = outer.parent() else {
            return Vec::new();
        };
        // `((k) => o[k])(a)`
        if parent.kind() == "call_expression"
            && parent.child_by_field_name("function") == Some(outer)
        {
            return Self::args(parent, How::Plain)
                .ok()
                .and_then(|a| a.get(index).copied())
                .into_iter()
                .collect();
        }
        let Some(call) = parent
            .parent()
            .filter(|c| parent.kind() == "arguments" && c.kind() == "call_expression")
        else {
            return Vec::new();
        };
        let function = call.child_by_field_name("function");
        let method = function
            .filter(|f| f.kind() == "member_expression")
            .and_then(|f| f.child_by_field_name("property"))
            .map(|p| text(p, self.src));
        const ITERATORS: &[&str] = &[
            "forEach",
            "map",
            "flatMap",
            "filter",
            "some",
            "every",
            "find",
            "findIndex",
            "findLast",
            "findLastIndex",
            "sort",
            "toSorted",
            "reduce",
            "reduceRight",
        ];
        if let Some(m) = method.filter(|m| ITERATORS.contains(m)) {
            let mut out: Vec<Node<'t>> = function
                .and_then(|f| f.child_by_field_name("object"))
                .into_iter()
                .collect();
            if index == 0 && matches!(m, "reduce" | "reduceRight") {
                let args = Self::args(call, How::Plain).unwrap_or_default();
                out.extend(args.get(1).copied());
            }
            return out;
        }
        Self::args(call, How::Plain)
            .unwrap_or_default()
            .into_iter()
            .filter(|a| *a != outer)
            .collect()
    }
}

/// How a call reaches the function it names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// `f(a, b)`
    Plain,
    /// `f.call(this, a, b)`
    Call,
    /// `f.apply(this, [a, b])`
    Apply,
    /// `f.bind(this, a)`: the bound function's callers can't be found.
    Bind,
}

/// Expressions that can only yield a numeric value if evaluation succeeds.
fn surely_numeric(node: Node, src: &str) -> bool {
    let node = unwrapped(node);
    let operator = || node.child_by_field_name("operator").map(|o| text(o, src));
    match node.kind() {
        "number" | "update_expression" => true,
        "unary_expression" => matches!(operator(), Some("-" | "+" | "~")),
        "binary_expression" => match operator() {
            Some("-" | "*" | "/" | "%" | "**" | "<<" | ">>" | ">>>" | "&" | "|" | "^") => true,
            Some("+") => ["left", "right"].iter().all(|f| {
                node.child_by_field_name(f)
                    .is_some_and(|n| surely_numeric(n, src))
            }),
            _ => false,
        },
        _ => false,
    }
}

/// Skip syntax that preserves the expression's value.
fn unwrapped(mut n: Node) -> Node {
    loop {
        let mut parts = named_children(n)
            .into_iter()
            .filter(|c| c.kind() != "comment");
        let inner = match n.kind() {
            "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression" => parts.next(),
            "type_assertion" => parts.next_back(),
            _ => return n,
        };
        let Some(child) = inner else { return n };
        n = child;
    }
}

/// The identifier at the root of `a.b[c].d` (`a`), looking through calls
/// and wrappers; `None` for `this` and other roots.
fn root_ident(mut n: Node) -> Option<Node> {
    loop {
        n = unwrapped(n);
        n = match n.kind() {
            "identifier" => return Some(n),
            "member_expression" | "subscript_expression" => n.child_by_field_name("object")?,
            "call_expression" => n.child_by_field_name("function")?,
            _ => return None,
        };
    }
}

/// The names a call of `function` calls, and how: `f(..)`, `x.f(..)`, and
/// `f.call(..)` / `.apply` / `.bind` (which call `f`).
fn callees<'s>(function: Node, src: &'s str) -> Vec<(&'s str, How)> {
    let Some(name) = callee(function, src) else {
        return Vec::new();
    };
    let how = match name {
        "call" => Some(How::Call),
        "apply" => Some(How::Apply),
        "bind" => Some(How::Bind),
        _ => None,
    };
    if let Some(inner) = how
        .filter(|_| function.kind() == "member_expression")
        .and_then(|h| Some((h, callee(function.child_by_field_name("object")?, src)?)))
    {
        return vec![(inner.1, inner.0), (name, How::Plain)];
    }
    vec![(name, How::Plain)]
}

/// The callee name of a call: `f` in `f(...)`, `x.f(...)`, `x?.f(...)`.
fn callee<'s>(function: Node, src: &'s str) -> Option<&'s str> {
    match function.kind() {
        "identifier" => Some(text(function, src)),
        "member_expression" => function
            .child_by_field_name("property")
            .filter(|p| p.kind() == "property_identifier")
            .map(|p| text(p, src)),
        _ => None,
    }
}

const FUNCTIONS: &[&str] = &[
    "function_declaration",
    "generator_function_declaration",
    "function_expression",
    "function",
    "generator_function",
    "arrow_function",
    "method_definition",
];

/// The innermost function around `node` with a plain parameter `name`
/// (`k`, `k = d`, TypeScript `k: string`), and the parameter's position.
/// `None` when no function binds `name` as a plain parameter (a local, a
/// module variable, a destructured or rest parameter).
fn binding<'t>(node: Node<'t>, name: &str, src: &str) -> Option<(Node<'t>, usize)> {
    let mut n = node.parent();
    while let Some(f) = n {
        if FUNCTIONS.contains(&f.kind()) {
            if let Some(single) = f.child_by_field_name("parameter") {
                if text(single, src) == name {
                    return Some((f, 0));
                }
            }
            if let Some(params) = f.child_by_field_name("parameters") {
                let params: Vec<Node> = named_children(params)
                    .into_iter()
                    .filter(|p| p.kind() != "comment")
                    .collect();
                for (i, p) in params.iter().enumerate() {
                    let id = match p.kind() {
                        "identifier" => Some(*p),
                        "assignment_pattern" => p.child_by_field_name("left"),
                        "required_parameter" | "optional_parameter" => p
                            .child_by_field_name("pattern")
                            .and_then(|q| match q.kind() {
                                "assignment_pattern" => q.child_by_field_name("left"),
                                _ => Some(q),
                            }),
                        _ => None,
                    };
                    let Some(id) = id.filter(|id| id.kind() == "identifier") else {
                        // Bound by a destructured or rest parameter: not
                        // followed.
                        if text(*p, src).contains(name) {
                            return None;
                        }
                        continue;
                    };
                    if text(id, src) == name {
                        // `this: T` in TypeScript takes no argument.
                        let this = params
                            .first()
                            .is_some_and(|q| text(*q, src).starts_with("this"));
                        return Some((f, if this { i.saturating_sub(1) } else { i }));
                    }
                }
            }
        }
        n = f.parent();
    }
    None
}

/// The name callers use for `function`: its own name, the method's name,
/// or the variable, property or field it is assigned to.
fn function_name<'s>(function: Node, src: &'s str) -> Option<&'s str> {
    if let Some(name) = function.child_by_field_name("name") {
        return matches!(name.kind(), "identifier" | "property_identifier")
            .then(|| text(name, src));
    }
    let parent = function.parent()?;
    let name = match parent.kind() {
        "variable_declarator" => parent.child_by_field_name("name"),
        "pair" => parent.child_by_field_name("key"),
        "public_field_definition" | "field_definition" => parent
            .child_by_field_name("name")
            .or_else(|| parent.child_by_field_name("property")),
        "assignment_expression" => parent
            .child_by_field_name("left")
            .map(|l| l.child_by_field_name("property").unwrap_or(l)),
        _ => None,
    }?;
    matches!(name.kind(), "identifier" | "property_identifier").then(|| text(name, src))
}

/// Record in `out.imported_calls` every callee name (see [`callee`]) this
/// file passes a built name to, and at which positions (`computed`), so
/// the graph can tell whether a forwarder in another file is given one.
/// Calls with a spread argument count as passing one at every position
/// from the spread on, up to [`MAX_SPREAD`].
pub(super) fn imported_calls(index: &mut Index, out: &mut ImportScan) {
    let calls: Vec<(&str, Vec<(Node, How)>)> = index
        .calls
        .iter()
        .map(|(name, calls)| (*name, calls.clone()))
        .collect();
    for (name, calls) in calls {
        let mut computed: Vec<u32> = Vec::new();
        let mut via: Vec<ImportedVia> = Vec::new();
        for (call, how) in calls {
            if index.builtin_receiver(call, how) {
                continue;
            }
            let Ok(args) = Index::args(call, how) else {
                computed.extend(0..MAX_SPREAD);
                continue;
            };
            for (i, a) in (0u32..).zip(args) {
                let a = unwrapped(a);
                if a.kind() == "spread_element" {
                    computed.extend(i..i.saturating_add(MAX_SPREAD));
                    break;
                }
                if index.may_build(a) {
                    computed.push(i);
                } else if a.kind() == "identifier" {
                    // A parameter of the caller's own function passed on.
                    let passed = text(a, index.src);
                    if let Some((caller, at)) = binding(a, passed, index.src) {
                        match index.chain(caller, at, passed) {
                            Key::Forwarded(entries) => via.push(ImportedVia {
                                index: Some(i),
                                kw: None,
                                entries,
                            }),
                            Key::Built => computed.push(i),
                            Key::Written => {}
                        }
                    }
                }
            }
        }
        if computed.is_empty() && via.is_empty() {
            continue;
        }
        computed.sort_unstable();
        computed.dedup();
        via.sort_unstable();
        via.dedup();
        out.imported_calls.push(ImportedCalls {
            name: name.to_string(),
            computed,
            via,
            ..ImportedCalls::default()
        });
    }
    out.imported_calls.sort_by(|a, b| a.name.cmp(&b.name));
}

/// How many positions a spread argument in another file may fill (see
/// [`imported_calls`]).
const MAX_SPREAD: u32 = 8;
