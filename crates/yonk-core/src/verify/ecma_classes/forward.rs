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
//! call of `get`), which can only widen too.
//!
//! Residual risk, accepted: a name passed through an anonymous callback
//! (`keys.map((k) => o[k])` fed built names), through `f.call` / `f.apply`
//! or a spread argument in another file, through an object or array, or
//! through a parameter of a function in another file that passes it on.

use super::super::scan::{ForwardEntry, ImportScan, ImportedCalls};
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
    /// Callee name (`f` in `f(...)`, `x.f(...)`) -> its calls.
    calls: HashMap<&'s str, Vec<Node<'t>>>,
    /// Variable name -> the values assigned to it (`let k = v`, `k = v`);
    /// `None` for a `k += v` with a non-numeric `v`.
    assigned: HashMap<&'s str, Vec<Option<Node<'t>>>>,
    /// Memo of [`built_var`](Self::built_var).
    built: BTreeMap<&'s str, bool>,
}

impl<'t, 's> Index<'t, 's> {
    pub(super) fn new(root: Node<'t>, src: &'s str) -> Self {
        let mut index = Index {
            src,
            calls: HashMap::new(),
            assigned: HashMap::new(),
            built: BTreeMap::new(),
        };
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "call_expression" => {
                    if let Some(name) = n
                        .child_by_field_name("function")
                        .and_then(|f| callee(f, src))
                    {
                        index.calls.entry(name).or_default().push(n);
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
                        if left.kind() == "identifier" {
                            let value = match n.kind() {
                                "assignment_expression" => Some(right),
                                // `k += "s"` builds; `i -= 1`, `i += 1` don't.
                                _ => {
                                    let op =
                                        n.child_by_field_name("operator").map(|o| text(o, src));
                                    (op != Some("+=") || right.kind() == "number").then_some(right)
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
        let src = self.src;
        match value.kind() {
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
                // `"get" + name`; `i + 1` is arithmetic.
                (op == Some("+") && left.kind() != "number" && right.kind() != "number")
                    || (matches!(op, Some("||" | "??" | "&&"))
                        && (self.builds(left) || self.builds(right)))
            }
            "ternary_expression" => ["consequence", "alternative"]
                .iter()
                .any(|f| value.child_by_field_name(f).is_some_and(|v| self.builds(v))),
            "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression"
            | "await_expression"
            | "sequence_expression"
            | "assignment_expression" => named_children(value)
                .last()
                .is_some_and(|v| self.builds(*v)),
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

    /// What the variable key `key` (an identifier) of a lookup holds.
    pub(super) fn key(&mut self, key: Node<'t>) -> Key {
        let src = self.src;
        let name = text(key, src);
        if self.built_var(name) {
            return Key::Built;
        }
        let Some((function, index)) = binding(key, name, src) else {
            return Key::Written;
        };
        let mut entries: Vec<ForwardEntry> = Vec::new();
        let mut todo = vec![(function, index, name)];
        while let Some((function, index, param)) = todo.pop() {
            // An anonymous function: its callers can't be found.
            let Some(fname) = function_name(function, src) else {
                if entries.is_empty() {
                    return Key::Written;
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
            for call in calls {
                let Some(args) = call.child_by_field_name("arguments") else {
                    continue;
                };
                let args: Vec<Node> = named_children(args)
                    .into_iter()
                    .filter(|a| a.kind() != "comment")
                    .collect();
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
                if self.builds(arg) {
                    return Key::Built;
                }
                if arg.kind() == "identifier" {
                    let passed = text(arg, src);
                    if let Some((caller, at)) = binding(arg, passed, src) {
                        todo.push((caller, at, passed));
                    }
                }
            }
        }
        entries[1..].sort_unstable();
        entries.dedup();
        Key::Forwarded(entries)
    }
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
    let calls: Vec<(&str, Vec<Node>)> = index
        .calls
        .iter()
        .map(|(name, calls)| (*name, calls.clone()))
        .collect();
    for (name, calls) in calls {
        let mut computed: Vec<u32> = Vec::new();
        for call in calls {
            let Some(args) = call.child_by_field_name("arguments") else {
                continue;
            };
            let args = named_children(args)
                .into_iter()
                .filter(|a| a.kind() != "comment");
            for (i, a) in (0u32..).zip(args) {
                if a.kind() == "spread_element" {
                    computed.extend(i..i.saturating_add(MAX_SPREAD));
                    break;
                }
                if index.builds(a) {
                    computed.push(i);
                }
            }
        }
        if computed.is_empty() {
            continue;
        }
        computed.sort_unstable();
        computed.dedup();
        out.imported_calls.push(ImportedCalls {
            name: name.to_string(),
            computed,
            ..ImportedCalls::default()
        });
    }
    out.imported_calls.sort_by(|a, b| a.name.cmp(&b.name));
}

/// How many positions a spread argument in another file may fill (see
/// [`imported_calls`]).
const MAX_SPREAD: u32 = 8;
