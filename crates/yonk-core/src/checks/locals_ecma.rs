//! A TS/JS local, parameter, loop variable or `catch` variable one side
//! removes or renames while the other adds a use of it: the texts merge clean
//! and the merged code reads a name nothing binds (beads yonk-d4ds4,
//! yonk-fctiv). A local one side moves into a narrower block breaks a use the
//! other adds outside that block the same way (bead yonk-wjykr), and so does
//! one moved between blocks of equal depth (bead yonk-zbz2e).
//!
//! Names are resolved by scope within one version, and functions are never
//! matched between versions: a name is reported when the merged file has an
//! unbound read of it, base and both sides have none, it is no global, and
//! base and both sides declare it as a local or one side dropped a
//! declaration of it in one of the [`FORMS`]. The merge itself reads these
//! findings (`crate::validate`), so a wrong one can cost a needless conflict:
//! a form not known here counts as a binding of the whole file, which hides
//! reads.

use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use tree_sitter::{Node, Tree};

// The forms a name is declared in, counted apart (see [`candidates`]).
const LOCAL: usize = 0;
const PARAM: usize = 1;
const LOOP: usize = 2;
const CATCH: usize = 3;
const FORMS: usize = 4;

/// How often one version declares a name.
#[derive(Default)]
struct Decls {
    /// In each form.
    forms: [usize; FORMS],
    /// As a [`LOCAL`], by the depth of the scope that binds it.
    depths: BTreeMap<usize, usize>,
}

/// How a use of a name may have lost its declaration.
#[derive(Clone, Copy)]
enum Lost {
    /// The side declares it less often.
    Removed(MergeSide),
    /// The side declares it as often, but less often at one depth.
    Narrowed(MergeSide),
    /// No count shows a loss: only the scopes can (see [`mover`]).
    Rescoped,
}

/// Names the language or a common host defines, sorted: without a binding
/// they still resolve. `name`, `event`, `status`, `length`, `parent`, `top`,
/// `self` and the like are left out: they are common names of parameters, and
/// reading the property of `window` instead is a real break.
const GLOBALS: &[&str] = &[
    "AbortController",
    "AbortSignal",
    "AggregateError",
    "Array",
    "ArrayBuffer",
    "Atomics",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Blob",
    "Boolean",
    "Buffer",
    "CustomEvent",
    "DataView",
    "Date",
    "Error",
    "EvalError",
    "Event",
    "EventTarget",
    "File",
    "FileReader",
    "FinalizationRegistry",
    "Float32Array",
    "Float64Array",
    "FormData",
    "Function",
    "Headers",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Intl",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "RangeError",
    "ReferenceError",
    "Reflect",
    "RegExp",
    "Request",
    "Response",
    "Set",
    "SharedArrayBuffer",
    "String",
    "Symbol",
    "SyntaxError",
    "TextDecoder",
    "TextEncoder",
    "TypeError",
    "URIError",
    "URL",
    "URLSearchParams",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakRef",
    "WeakSet",
    "WebAssembly",
    "WebSocket",
    "Worker",
    "XMLHttpRequest",
    "__dirname",
    "__filename",
    "atob",
    "btoa",
    "cancelAnimationFrame",
    "clearImmediate",
    "clearInterval",
    "clearTimeout",
    "console",
    "crypto",
    "decodeURI",
    "decodeURIComponent",
    "document",
    "encodeURI",
    "encodeURIComponent",
    "escape",
    "eval",
    "exports",
    "fetch",
    "global",
    "globalThis",
    "isFinite",
    "isNaN",
    "localStorage",
    "module",
    "navigator",
    "parseFloat",
    "parseInt",
    "performance",
    "process",
    "queueMicrotask",
    "requestAnimationFrame",
    "require",
    "sessionStorage",
    "setImmediate",
    "setInterval",
    "setTimeout",
    "structuredClone",
    "undefined",
    "unescape",
    "window",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files {
        if ![Language::TypeScript, Language::Tsx, Language::JavaScript].contains(&f.lang) {
            continue;
        }
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let [Some(base), Some(ours), Some(theirs), Some(merged)] =
            [BASE, OURS, THEIRS, MERGED].map(|v| f.tree(v))
        else {
            continue;
        };
        let candidates = candidates(
            &declared(&base, f.src[BASE]),
            &declared(&ours, f.src[OURS]),
            &declared(&theirs, f.src[THEIRS]),
        );
        if candidates.is_empty() {
            continue;
        }
        let mut broken = candidates.clone();
        let found = resolve(&merged, f.src[MERGED], &candidates);
        broken.retain(|n, _| found.get(n).is_some_and(|u| u.unbound(false)));
        for (tree, v) in [(&base, BASE), (&ours, OURS), (&theirs, THEIRS)] {
            if broken.is_empty() {
                break;
            }
            let before = resolve(tree, f.src[v], &broken);
            broken.retain(|n, _| {
                before
                    .get(n)
                    .map_or(true, |u| !u.file_level && !u.unbound(true))
            });
        }
        for (name, lost) in broken {
            // A top-level definition is the broken-reference check's.
            let reported = out.iter().any(|o| {
                o.kind == FindingKind::BrokenReference
                    && o.path.as_deref() == f.path
                    && o.symbol == name
            });
            if reported {
                continue;
            }
            let side = match lost {
                Lost::Removed(side) | Lost::Narrowed(side) => side,
                Lost::Rescoped => {
                    let reads = found.get(name).map(|u| u.unbound_reads(false));
                    mover(f, name, &reads.unwrap_or_default())
                }
            };
            let (by, other) = (side.name(), side.other().name());
            let message = match lost {
                Lost::Removed(_) => format!(
                    "the local `{name}` was renamed or removed by {by}, but the merged code still \
                     uses it where {other} did"
                ),
                Lost::Narrowed(_) => format!(
                    "the local `{name}` was moved into a narrower scope by {by}, but the merged \
                     code still uses it outside that scope where {other} did"
                ),
                Lost::Rescoped => format!(
                    "the scope of the local `{name}` was changed by {by}, but the merged code \
                     still uses it outside that scope where {other} did"
                ),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message,
            });
        }
    }
}

/// The names a merge may have left unbound. First those one side declares
/// less often than base while the other side still declares them, with the
/// side that dropped more. Each form counts on its own, so that a new
/// parameter `x` doesn't make up for a lost `const x`. If no form lost any,
/// each depth of the locals does, which shows a move into another scope. A
/// move between scopes of equal depth changes no count, so every other local
/// of all three versions is a candidate too. That one is really unbound is
/// for [`run`].
fn candidates<'a>(
    base: &HashMap<&'a str, Decls>,
    ours: &HashMap<&'a str, Decls>,
    theirs: &HashMap<&'a str, Decls>,
) -> BTreeMap<&'a str, Lost> {
    let none = Decls::default();
    base.iter()
        // Every function binds `arguments`.
        .filter(|&(&name, _)| name != "arguments" && GLOBALS.binary_search(&name).is_err())
        .filter_map(|(&name, b)| {
            let [o, t] = [ours, theirs].map(|side| side.get(name).unwrap_or(&none));
            let dropped = b
                .forms
                .iter()
                .zip(o.forms.iter().zip(&t.forms))
                .find_map(|(&b, (&o, &t))| dropped_by(b, o, t));
            if let Some(side) = dropped {
                return Some((name, Lost::Removed(side)));
            }
            let at = |side: &Decls, depth| side.depths.get(depth).copied().unwrap_or(0);
            let narrowed = b
                .depths
                .iter()
                .find_map(|(depth, &b)| dropped_by(b, at(o, depth), at(t, depth)));
            if let Some(side) = narrowed {
                return Some((name, Lost::Narrowed(side)));
            }
            [b, o, t]
                .iter()
                .all(|d| d.forms[LOCAL] > 0)
                .then_some((name, Lost::Rescoped))
        })
        .collect()
}

/// The side that has fewer of something than base (`b`) while the other
/// still has some, given the count of each; the one with fewer if both do.
fn dropped_by(b: usize, o: usize, t: usize) -> Option<MergeSide> {
    let by_ours = o < b && t > 0;
    let by_theirs = t < b && o > 0;
    match (by_ours, by_theirs) {
        (true, true) if t < o => Some(MergeSide::Theirs),
        (true, _) => Some(MergeSide::Ours),
        (false, true) => Some(MergeSide::Theirs),
        (false, false) => None,
    }
}

/// The side that changed the scope of `name`, given its unbound `reads` in the
/// merged text: the other one added a read, so it has more lines like that
/// read's than base. If no line tells, the side that uses the name less.
fn mover(f: &FileAnalysis, name: &str, reads: &[usize]) -> MergeSide {
    let merged = f.src[MERGED];
    // Reads are in order: those of one line are looked at once.
    let mut seen = 0;
    for &at in reads {
        if at < seen {
            continue;
        }
        let (Some(before), Some(after)) = (merged.get(..at), merged.get(at..)) else {
            continue;
        };
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        seen = after.find('\n').map_or(merged.len(), |i| at + i);
        let Some(line) = merged.get(start..seen).map(str::trim) else {
            continue;
        };
        let [base, ours, theirs] =
            [BASE, OURS, THEIRS].map(|v| f.src[v].lines().filter(|l| l.trim() == line).count());
        match (ours > base, theirs > base) {
            (true, false) => return MergeSide::Theirs,
            (false, true) => return MergeSide::Ours,
            _ => {}
        }
    }
    match (f.refs(OURS, name), f.refs(THEIRS, name)) {
        (Some(ours), Some(theirs)) if theirs < ours => MergeSide::Theirs,
        _ => MergeSide::Ours,
    }
}

/// How often `tree` declares each name as a local (`const`, `let` or `var`),
/// a parameter, a `for..of` or `for..in` variable and a `catch` variable, and
/// how deep the scopes of the locals are: a `var` is as deep as the body of
/// its function, whatever block it stands in.
fn declared<'a>(tree: &Tree, src: &'a str) -> HashMap<&'a str, Decls> {
    let mut out: HashMap<&'a str, Decls> = HashMap::new();
    // The scopes around the node: where each ends, and if it is a function.
    let mut scopes: Vec<(usize, bool)> = Vec::new();
    let mut patterns = Vec::new();
    walk(tree, |node| {
        while scopes
            .last()
            .is_some_and(|&(end, _)| end <= node.start_byte())
        {
            scopes.pop();
        }
        let kind = node.kind();
        let function = is_function(kind);
        if function || matches!(kind, "statement_block" | "switch_body" | "for_statement") {
            scopes.push((node.end_byte(), function));
        }
        // Of the scope that binds a local.
        let mut depth = 0;
        let form = match kind {
            "lexical_declaration" | "using_declaration" | "variable_declaration" => {
                depth = if kind == "variable_declaration" {
                    // The function and its body.
                    scopes.iter().rposition(|s| s.1).map_or(0, |i| i + 2)
                } else {
                    scopes.len()
                };
                let mut c = node.walk();
                patterns.extend(
                    node.named_children(&mut c)
                        .filter(|d| d.kind() == "variable_declarator")
                        .filter_map(|d| d.child_by_field_name("name")),
                );
                LOCAL
            }
            // TypeScript; the label of a tuple's element is a `name`.
            "required_parameter" | "optional_parameter" => {
                patterns.extend(node.child_by_field_name("pattern"));
                PARAM
            }
            // JavaScript; TypeScript's children are the nodes above, which
            // are no patterns.
            "formal_parameters" => {
                let mut c = node.walk();
                patterns.extend(node.named_children(&mut c));
                PARAM
            }
            // `x => x`
            "arrow_function" => {
                patterns.extend(node.child_by_field_name("parameter"));
                PARAM
            }
            // `for (x of a)` assigns a variable declared elsewhere.
            "for_in_statement" if node.child_by_field_name("kind").is_some() => {
                patterns.extend(node.child_by_field_name("left"));
                LOOP
            }
            "catch_clause" => {
                patterns.extend(node.child_by_field_name("parameter"));
                CATCH
            }
            _ => return,
        };
        while let Some(p) = patterns.pop() {
            match p.kind() {
                "identifier" | "shorthand_property_identifier_pattern" => {
                    if let Some(name) = src.get(p.byte_range()) {
                        let decls = out.entry(name).or_default();
                        decls.forms[form] += 1;
                        if form == LOCAL {
                            *decls.depths.entry(depth).or_default() += 1;
                        }
                    }
                }
                "assignment_pattern" | "object_assignment_pattern" => {
                    patterns.extend(p.child_by_field_name("left"));
                }
                "pair_pattern" => patterns.extend(p.child_by_field_name("value")),
                "array_pattern" | "object_pattern" | "rest_pattern" => {
                    let mut c = p.walk();
                    patterns.extend(p.named_children(&mut c));
                }
                _ => {}
            }
        }
    });
    out
}

/// Where one version binds and reads a name.
#[derive(Default)]
struct Uses {
    /// The scopes that bind it.
    scopes: Vec<Range<usize>>,
    /// Bound for the whole file: an import, a namespace or one of its
    /// members, or a form this module doesn't know.
    file_level: bool,
    /// The offset of each read, and whether it is `typeof name`, which is
    /// fine without a binding.
    reads: Vec<(usize, bool)>,
}

impl Uses {
    /// Whether a read has no binding; `typeof name` only counts on request.
    fn unbound(&self, with_typeof: bool) -> bool {
        !self.unbound_reads(with_typeof).is_empty()
    }

    /// The offsets of the reads that have no binding, in order. A minified
    /// file has many reads and scopes of one name, so each read is looked up
    /// in the sorted union of the scopes.
    fn unbound_reads(&self, with_typeof: bool) -> Vec<usize> {
        if self.file_level {
            return Vec::new();
        }
        let mut scopes = self.scopes.clone();
        scopes.sort_unstable_by_key(|s| s.start);
        scopes.dedup_by(|next, last| {
            let overlap = next.start <= last.end;
            if overlap {
                last.end = last.end.max(next.end);
            }
            overlap
        });
        self.reads
            .iter()
            .filter(|(_, is_typeof)| with_typeof || !is_typeof)
            .map(|&(at, _)| at)
            .filter(|&at| {
                let after = scopes.partition_point(|s| s.start <= at);
                !scopes[..after].last().is_some_and(|s| at < s.end)
            })
            .collect()
    }
}

/// A node on the way down from the root, and its field in its parent.
struct Step<'t> {
    node: Node<'t>,
    field: Option<&'static str>,
}

/// The [`Uses`] of each of `names` that occurs in `tree`.
fn resolve<'a>(tree: &Tree, src: &str, names: &BTreeMap<&'a str, Lost>) -> HashMap<&'a str, Uses> {
    let mut out: HashMap<&'a str, Uses> = HashMap::new();
    // The node the cursor is on, after its ancestors. Kept here because
    // `Node::parent` searches from the root.
    let mut path: Vec<Step> = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        path.push(Step {
            node,
            field: cursor.field_name(),
        });
        let name = matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        )
        .then(|| src.get(node.byte_range()))
        .flatten()
        .and_then(|text| names.get_key_value(text));
        if let Some((&name, _)) = name {
            let uses = out.entry(name).or_default();
            match role(&path, src) {
                Role::Binds(scope) => uses.scopes.push(scope.byte_range()),
                Role::BindsFile => uses.file_level = true,
                Role::Reads if !unresolvable(&path) => {
                    uses.reads.push((node.start_byte(), is_typeof(&path)));
                }
                Role::Reads | Role::Neither => {}
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            path.pop();
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

/// What a name does where it stands.
enum Role<'t> {
    /// Binds the name in this node.
    Binds(Node<'t>),
    /// Binds the name in the whole file (see [`Uses::file_level`]).
    BindsFile,
    /// Reads or assigns the variable.
    Reads,
    /// Names something else: an export, a type, a tag, a label.
    Neither,
}

/// The [`Role`] of the last node of `path`.
fn role<'t>(path: &[Step<'t>], src: &str) -> Role<'t> {
    let Some((mut step, mut up)) = path.split_last() else {
        return Role::Neither;
    };
    // Out of the pattern the name is a target of; a default value or a
    // computed key in it is an ordinary read.
    while let Some((parent, rest)) = up.split_last() {
        let target = match parent.node.kind() {
            "array_pattern" | "object_pattern" | "rest_pattern" => true,
            "assignment_pattern" | "object_assignment_pattern" => step.field == Some("left"),
            "pair_pattern" => step.field == Some("value"),
            _ => false,
        };
        if !target {
            break;
        }
        (step, up) = (parent, rest);
    }
    let Some((parent, rest)) = up.split_last() else {
        return Role::Neither;
    };
    let parent = parent.node;
    if step.node.kind() == "type_identifier"
        && !matches!(
            parent.kind(),
            "class_declaration" | "abstract_class_declaration" | "class"
        )
    {
        return Role::Neither;
    }
    match (parent.kind(), step.field) {
        ("variable_declarator", Some("name")) => {
            if rest
                .last()
                .is_some_and(|d| d.node.kind() == "variable_declaration")
            {
                function_scope(rest)
            } else {
                block_scope(rest)
            }
        }
        ("required_parameter" | "optional_parameter", Some("pattern"))
        | ("formal_parameters", _) => up
            .iter()
            .rposition(|s| s.node.kind() == "formal_parameters")
            .and_then(|i| up.get(i.checked_sub(1)?))
            .map_or(Role::BindsFile, |f| Role::Binds(f.node)),
        // The label of a tuple type's element.
        ("required_parameter" | "optional_parameter", Some("name")) => Role::Neither,
        ("arrow_function" | "catch_clause", Some("parameter")) => Role::Binds(parent),
        ("for_in_statement", Some("left")) => match parent.child_by_field_name("kind") {
            None => Role::Reads,
            Some(k) if k.kind() == "var" => function_scope(rest),
            Some(_) => Role::Binds(parent),
        },
        (
            "function_declaration" | "generator_function_declaration" | "function_signature",
            Some("name"),
        ) => function_scope(rest),
        ("function_expression" | "function" | "generator_function" | "class", Some("name")) => {
            Role::Binds(parent)
        }
        ("class_declaration" | "abstract_class_declaration" | "enum_declaration", Some("name")) => {
            block_scope(rest)
        }
        ("import_clause" | "namespace_import" | "import_require_clause", _) => Role::BindsFile,
        ("import_specifier", Some("name")) if parent.child_by_field_name("alias").is_some() => {
            Role::Neither
        }
        // `import x = a.b` binds its first name and reads the other.
        ("import_alias", _) => {
            if parent.named_child(0) == Some(step.node) {
                Role::BindsFile
            } else {
                Role::Reads
            }
        }
        ("export_specifier", Some("name")) => {
            let from = rest
                .iter()
                .rev()
                .find(|s| s.node.kind() == "export_statement")
                .is_some_and(|s| s.node.child_by_field_name("source").is_some());
            if from {
                Role::Neither
            } else {
                Role::Reads
            }
        }
        ("export_specifier", _) | ("namespace_export", _) => Role::Neither,
        // `export as namespace x`
        ("export_statement", _)
            if step
                .node
                .prev_sibling()
                .is_some_and(|p| p.kind() == "namespace") =>
        {
            Role::Neither
        }
        ("nested_identifier", _) => {
            let outer = rest
                .iter()
                .rev()
                .map(|s| s.node.kind())
                .find(|k| *k != "nested_identifier");
            match outer {
                Some("internal_module" | "module") => Role::BindsFile,
                Some("nested_type_identifier" | "jsx_closing_element") => Role::Neither,
                _ => Role::Reads,
            }
        }
        ("nested_type_identifier" | "jsx_namespace_name" | "jsx_closing_element", _)
        | ("index_signature", Some("name")) => Role::Neither,
        // `<x>` is an HTML element, `<X>` the variable.
        ("jsx_opening_element" | "jsx_self_closing_element", Some("name")) => {
            let tag = src
                .get(step.node.byte_range())
                .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_lowercase()));
            if tag {
                Role::Neither
            } else {
                Role::Reads
            }
        }
        ("type_predicate", _) => Role::Reads,
        (_, Some("name" | "alias" | "pattern")) => Role::BindsFile,
        _ => Role::Reads,
    }
}

/// The scope of a `let`, `const`, class or enum under `up`.
fn block_scope<'t>(up: &[Step<'t>]) -> Role<'t> {
    let mut up = up;
    while let Some((step, rest)) = up.split_last() {
        match step.node.kind() {
            // Every block of a namespace sees what the others export.
            "statement_block"
                if rest.last().is_some_and(|p| {
                    matches!(
                        p.node.kind(),
                        "internal_module" | "module" | "ambient_declaration"
                    )
                }) =>
            {
                return Role::BindsFile
            }
            "statement_block" | "switch_body" | "for_statement" | "program" => {
                return Role::Binds(step.node)
            }
            _ => up = rest,
        }
    }
    Role::BindsFile
}

/// The scope of a `var` or a function's name under `up`. A function in a
/// block is visible outside it in sloppy mode, so the block never limits it.
fn function_scope<'t>(up: &[Step<'t>]) -> Role<'t> {
    for step in up.iter().rev() {
        match step.node.kind() {
            "program" => return Role::Binds(step.node),
            kind if is_function(kind) => return Role::Binds(step.node),
            "internal_module" | "module" | "ambient_declaration" => return Role::BindsFile,
            _ => {}
        }
    }
    Role::BindsFile
}

/// Whether a node of this kind is the scope of the `var`s in it.
fn is_function(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
            | "class_static_block"
    )
}

/// Whether a read at the end of `path` may be of something no declaration
/// shows: an enum's own member, or a property in a `with` body.
fn unresolvable(path: &[Step]) -> bool {
    path.iter().any(|s| s.node.kind() == "enum_body")
        || path.windows(2).any(|w| {
            matches!(w, [with, body]
                if with.node.kind() == "with_statement" && body.field == Some("body"))
        })
}

/// Whether the read at the end of `path` is the operand of `typeof`.
fn is_typeof(path: &[Step]) -> bool {
    path.iter()
        .rev()
        .skip(1)
        .find(|s| s.node.kind() != "parenthesized_expression")
        .filter(|s| s.node.kind() == "unary_expression")
        .and_then(|s| s.node.child_by_field_name("operator"))
        .is_some_and(|op| op.kind() == "typeof")
}

#[cfg(test)]
mod tests {
    #[test]
    fn globals_are_sorted_for_binary_search() {
        assert!(super::GLOBALS.windows(2).all(|w| w[0] < w[1]));
    }
}
