//! Python locals: one side removed or renamed the last binding of a local
//! (`x = g()`, a loop variable, a parameter, a local import, ...) while the
//! other side added a use of it in the same function. The edits don't touch,
//! so the merge is clean, and the use raises a `NameError` at runtime. It is
//! reported as a [`FindingKind::BrokenReference`].
//!
//! # What counts
//!
//! A name is unbound in a function when some read in its body is bound by no
//! scope from the read up to that function: nested functions, lambdas,
//! comprehensions and class bodies follow Python's own scope rules. Control
//! flow is not followed: a binding anywhere in a scope binds all of it.
//!
//! A finding needs the name to be unbound in the merged function only, not
//! in base or either side, and exactly one side to have fewer bindings of it
//! than base. The rest is unknown, and reports nothing:
//!
//! - a name any version binds at module level, or declares `global` or
//!   `nonlocal` anywhere, a builtin, `_` and `__dunder__` names;
//! - a file with a star import, or that uses `exec`, `eval`, `locals`,
//!   `globals` or `vars`;
//! - a function that names `NameError` or `UnboundLocalError`;
//! - names in annotations (they may never be evaluated), and every name in a
//!   `case` pattern counts as bound.
//!
//! # Cost
//!
//! Nothing is walked unless both sides edited the same function. Then the
//! merged tree is walked once, and the other three only if it has a name
//! that nothing binds.

use super::{
    mentions, strip_dup_suffix, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS,
    THEIRS,
};
use crate::{Entity, EntityKind, Language};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Scopes nested deeper than this are not analyzed.
const MAX_DEPTH: usize = 100;

/// The scope of the module itself.
const MODULE: usize = 0;

/// Names that read or write scopes in ways the syntax doesn't show.
const DYNAMIC: &[&str] = &["eval", "exec", "globals", "locals", "vars"];

/// Python's builtins, and the Python 2 ones that make unlikely locals.
/// Sorted, for a binary search.
const BUILTINS: &[&str] = &[
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "BaseExceptionGroup",
    "BlockingIOError",
    "BrokenPipeError",
    "BufferError",
    "BytesWarning",
    "ChildProcessError",
    "ConnectionAbortedError",
    "ConnectionError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "DeprecationWarning",
    "EOFError",
    "Ellipsis",
    "EncodingWarning",
    "EnvironmentError",
    "Exception",
    "ExceptionGroup",
    "FileExistsError",
    "FileNotFoundError",
    "FloatingPointError",
    "FutureWarning",
    "GeneratorExit",
    "IOError",
    "ImportError",
    "ImportWarning",
    "IndentationError",
    "IndexError",
    "InterruptedError",
    "IsADirectoryError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "MemoryError",
    "ModuleNotFoundError",
    "NameError",
    "NotADirectoryError",
    "NotImplemented",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PendingDeprecationWarning",
    "PermissionError",
    "ProcessLookupError",
    "PythonFinalizationError",
    "RecursionError",
    "ReferenceError",
    "ResourceWarning",
    "RuntimeError",
    "RuntimeWarning",
    "StopAsyncIteration",
    "StopIteration",
    "SyntaxError",
    "SyntaxWarning",
    "SystemError",
    "SystemExit",
    "TabError",
    "TimeoutError",
    "TypeError",
    "UnboundLocalError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeError",
    "UnicodeTranslateError",
    "UnicodeWarning",
    "UserWarning",
    "ValueError",
    "Warning",
    "WindowsError",
    "ZeroDivisionError",
    "abs",
    "aiter",
    "all",
    "anext",
    "any",
    "ascii",
    "basestring",
    "bin",
    "bool",
    "breakpoint",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "complex",
    "copyright",
    "credits",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "execfile",
    "exit",
    "filter",
    "float",
    "format",
    "frozenset",
    "get_ipython",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "license",
    "list",
    "locals",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "quit",
    "range",
    "raw_input",
    "repr",
    "reveal_locals",
    "reveal_type",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "unichr",
    "unicode",
    "vars",
    "xrange",
    "zip",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        // `None` means some version is unknown: report nothing.
        let _ = lost_locals(f, out);
    }
}

fn lost_locals(f: &FileAnalysis, out: &mut Vec<Finding>) -> Option<()> {
    let edited: Vec<[&Entity; 4]> = f.entities[MERGED]
        .iter()
        .filter_map(|e| edited_by_both(f, e))
        .collect();
    if edited.is_empty() {
        return None;
    }
    let names = |v: usize| Names::collect(f.trees[v].as_deref()?, f.src[v]);
    let merged = names(MERGED)?;
    let suspects: Vec<(usize, &str)> = merged
        .unbound
        .iter()
        .copied()
        .filter(|&(_, n)| !merged.global(n) && !is_ambient(n))
        .collect();
    if suspects.is_empty() {
        return None;
    }
    let versions = [names(BASE)?, names(OURS)?, names(THEIRS)?, merged];
    for entities in edited {
        let ids: Option<Vec<usize>> = (0..4).map(|v| versions[v].function(entities[v])).collect();
        let Some(&[base, ours, theirs, merged]) = ids.as_deref() else {
            continue; // Not a function, such as a class attribute.
        };
        let ids = [base, ours, theirs, merged];
        let text = f.src[MERGED].get(entities[MERGED].span.clone())?;
        if mentions(text, "NameError") || mentions(text, "UnboundLocalError") {
            continue;
        }
        for &(_, name) in suspects.iter().filter(|(top, _)| *top == merged) {
            if versions.iter().any(|v| v.global(name))
                || [BASE, OURS, THEIRS]
                    .iter()
                    .any(|&v| versions[v].unbound.contains(&(ids[v], name)))
            {
                continue;
            }
            let binds = |v: usize| {
                versions[v]
                    .locals
                    .get(&(ids[v], name))
                    .copied()
                    .unwrap_or(0)
            };
            let side = match (binds(OURS) < binds(BASE), binds(THEIRS) < binds(BASE)) {
                (true, false) => MergeSide::Ours,
                (false, true) => MergeSide::Theirs,
                _ => continue,
            };
            let known = out.iter().any(|o| {
                o.kind == FindingKind::BrokenReference
                    && o.symbol == name
                    && o.path.as_deref() == f.path
            });
            if known {
                continue;
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "local `{name}` of `{}` was removed or renamed by {}, but the merge kept a \
                     use of it from {}",
                    entities[MERGED].name,
                    side.name(),
                    side.other().name(),
                ),
            });
        }
    }
    Some(())
}

/// The four versions of the function `merged` is, if both sides changed it,
/// the merge took something of each, and its name is unique.
fn edited_by_both<'f>(f: &'f FileAnalysis, merged: &'f Entity) -> Option<[&'f Entity; 4]> {
    if !matches!(merged.kind, EntityKind::Function | EntityKind::Method) {
        return None;
    }
    let name = strip_dup_suffix(&merged.name);
    if f.defs.iter().any(|d| d.get(name) != Some(&1)) {
        return None;
    }
    let find = |v: usize| f.entities[v].iter().find(|e| e.key() == merged.key());
    let all = [find(BASE)?, find(OURS)?, find(THEIRS)?, merged];
    let text = |v: usize| f.src[v].get(all[v].span.clone());
    let [base, ours, theirs, result] = [text(BASE)?, text(OURS)?, text(THEIRS)?, text(MERGED)?];
    (ours != base && theirs != base && result != ours && result != theirs).then_some(all)
}

/// Whether `name` may be bound without any binding in the file.
fn is_ambient(name: &str) -> bool {
    name == "_"
        || (name.starts_with("__") && name.ends_with("__"))
        || BUILTINS.binary_search(&name).is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    Module,
    Class,
    Function,
    Lambda,
    Comprehension,
}

#[derive(Debug)]
struct Scope {
    kind: ScopeKind,
    parent: usize,
    depth: usize,
    /// The outermost function around this scope, or the scope itself if it
    /// is that function.
    top: Option<usize>,
}

/// What an identifier found below a node does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Read,
    /// A target: binds, except in the parts of `x.a` and `x[i]`.
    Bind,
    /// Every identifier below binds.
    BindAll,
}

/// The bindings and unbound reads of one version of a file.
#[derive(Debug, Default)]
struct Names<'a> {
    scopes: Vec<Scope>,
    /// The outermost functions: start byte and scope.
    functions: Vec<(usize, usize)>,
    /// The names each scope binds.
    bound: HashSet<(usize, &'a str)>,
    /// Bindings per outermost function, those of nested functions and
    /// classes included, those of comprehensions and lambdas not.
    locals: HashMap<(usize, &'a str), usize>,
    /// Names declared `global` or `nonlocal`.
    declared: HashSet<&'a str>,
    reads: HashSet<(usize, &'a str)>,
    /// Reads in an outermost function that no scope up to it binds.
    unbound: HashSet<(usize, &'a str)>,
}

impl<'a> Names<'a> {
    /// `None` if the names of the file can't be known.
    fn collect(tree: &Tree, src: &'a str) -> Option<Self> {
        let mut names = Names {
            scopes: vec![Scope {
                kind: ScopeKind::Module,
                parent: MODULE,
                depth: 0,
                top: None,
            }],
            ..Names::default()
        };
        let mut cursor = tree.walk();
        let mut kids: Vec<(Option<&'static str>, Node)> = Vec::new();
        let mut stack = vec![(tree.root_node(), MODULE, Role::Read)];
        while let Some((node, scope, role)) = stack.pop() {
            if node.kind() == "identifier" {
                let name = src.get(node.byte_range())?;
                if role != Role::Read {
                    names.bind(scope, name);
                } else if DYNAMIC.contains(&name) {
                    return None;
                } else {
                    names.reads.insert((scope, name));
                }
                continue;
            }
            kids.clear();
            cursor.reset(node);
            if cursor.goto_first_child() {
                loop {
                    if cursor.node().is_named() {
                        kids.push((cursor.field_name(), cursor.node()));
                    }
                    if !cursor.goto_next_sibling() {
                        break;
                    }
                }
            }
            if role == Role::BindAll {
                stack.extend(kids.iter().map(|&(_, k)| (k, scope, role)));
                continue;
            }
            match node.kind() {
                "type" => {}
                "case_pattern" => {
                    stack.extend(kids.iter().map(|&(_, k)| (k, scope, Role::BindAll)));
                }
                "wildcard_import" | "exec_statement" => return None,
                "global_statement" | "nonlocal_statement" => {
                    for (_, k) in &kids {
                        names.declared.insert(src.get(k.byte_range())?);
                    }
                }
                "import_statement" | "import_from_statement" | "future_import_statement" => {
                    for &(field, k) in &kids {
                        if k.kind() == "wildcard_import" {
                            return None;
                        }
                        if field == Some("name") {
                            names.import(scope, k, src)?;
                        }
                    }
                }
                "attribute" => stack.extend(
                    kids.iter()
                        .filter(|(field, _)| *field != Some("attribute"))
                        .map(|&(_, k)| (k, scope, Role::Read)),
                ),
                "keyword_argument" => stack.extend(
                    kids.iter()
                        .filter(|(field, _)| *field != Some("name"))
                        .map(|&(_, k)| (k, scope, Role::Read)),
                ),
                "named_expression" => {
                    let mut target = scope;
                    while names.scopes[target].kind == ScopeKind::Comprehension {
                        target = names.scopes[target].parent;
                    }
                    stack.extend(kids.iter().map(|&(field, k)| match field {
                        Some("name") => (k, target, Role::Bind),
                        _ => (k, scope, Role::Read),
                    }));
                }
                "assignment" | "for_statement" | "as_pattern" | "except_clause" => {
                    stack.extend(kids.iter().map(|&(field, k)| match field {
                        Some("left" | "alias") => (k, scope, Role::Bind),
                        _ => (k, scope, Role::Read),
                    }));
                }
                "delete_statement" => {
                    stack.extend(kids.iter().map(|&(_, k)| (k, scope, Role::Bind)));
                }
                "type_alias_statement" => stack.extend(
                    kids.iter()
                        .filter(|(field, _)| *field == Some("left"))
                        .map(|&(_, k)| (k, scope, Role::BindAll)),
                ),
                "class_definition" => {
                    let body = names.open(ScopeKind::Class, scope, node)?;
                    stack.extend(kids.iter().map(|&(field, k)| match field {
                        Some("name") => (k, scope, Role::Bind),
                        // Methods see them too, so not in the class's scope.
                        Some("type_parameters") => (k, scope, Role::BindAll),
                        Some("body") => (k, body, Role::Read),
                        _ => (k, scope, Role::Read),
                    }));
                }
                kind @ ("function_definition" | "lambda") => {
                    let kind = match kind {
                        "lambda" => ScopeKind::Lambda,
                        _ => ScopeKind::Function,
                    };
                    let body = names.open(kind, scope, node)?;
                    for &(field, k) in &kids {
                        match field {
                            Some("name") => stack.push((k, scope, Role::Bind)),
                            Some("type_parameters") => stack.push((k, body, Role::BindAll)),
                            Some("body") => stack.push((k, body, Role::Read)),
                            Some("parameters") => {
                                let mut c = k.walk();
                                for p in k.named_children(&mut c) {
                                    match p.kind() {
                                        "default_parameter" | "typed_default_parameter" => {
                                            if let Some(n) = p.child_by_field_name("name") {
                                                stack.push((n, body, Role::Bind));
                                            }
                                            if let Some(d) = p.child_by_field_name("value") {
                                                stack.push((d, scope, Role::Read));
                                            }
                                        }
                                        _ => stack.push((p, body, Role::Bind)),
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression" => {
                    let inner = names.open(ScopeKind::Comprehension, scope, node)?;
                    // The first iterable is evaluated outside.
                    let mut iterable = scope;
                    for &(_, k) in &kids {
                        if k.kind() != "for_in_clause" {
                            stack.push((k, inner, Role::Read));
                            continue;
                        }
                        let mut c = k.walk();
                        for left in k.children_by_field_name("left", &mut c) {
                            stack.push((left, inner, Role::Bind));
                        }
                        for right in k.children_by_field_name("right", &mut c) {
                            stack.push((right, iterable, Role::Read));
                        }
                        iterable = inner;
                    }
                }
                "pattern_list"
                | "tuple_pattern"
                | "list_pattern"
                | "list_splat_pattern"
                | "dictionary_splat_pattern"
                | "as_pattern_target"
                | "keyword_identifier"
                | "typed_parameter"
                | "expression_list"
                | "parenthesized_expression"
                | "tuple"
                | "list"
                | "list_splat" => stack.extend(kids.iter().map(|&(_, k)| (k, scope, role))),
                _ => stack.extend(kids.iter().map(|&(_, k)| (k, scope, Role::Read))),
            }
        }
        names.resolve();
        Some(names)
    }

    /// Add a scope for `node` in `parent`; `None` if it is nested too deep.
    fn open(&mut self, kind: ScopeKind, parent: usize, node: Node) -> Option<usize> {
        let id = self.scopes.len();
        let depth = self.scopes[parent].depth + 1;
        if depth > MAX_DEPTH {
            return None;
        }
        let mut top = self.scopes[parent].top;
        if top.is_none() && kind == ScopeKind::Function {
            top = Some(id);
            self.functions.push((node.start_byte(), id));
        }
        self.scopes.push(Scope {
            kind,
            parent,
            depth,
            top,
        });
        Some(id)
    }

    fn bind(&mut self, scope: usize, name: &'a str) {
        self.bound.insert((scope, name));
        let s = &self.scopes[scope];
        if let (Some(top), false) = (
            s.top,
            matches!(s.kind, ScopeKind::Lambda | ScopeKind::Comprehension),
        ) {
            *self.locals.entry((top, name)).or_insert(0) += 1;
        }
    }

    /// Bind what the imported `item` (`a.b`, `a as b`) binds.
    fn import(&mut self, scope: usize, item: Node, src: &'a str) -> Option<()> {
        let bound = match item.child_by_field_name("alias") {
            Some(alias) => {
                // `from builtins import locals as l`
                let name = src.get(item.child_by_field_name("name")?.byte_range())?;
                if DYNAMIC.contains(&name) {
                    return None;
                }
                alias
            }
            None => item.named_child(0)?,
        };
        self.bind(scope, src.get(bound.byte_range())?);
        Some(())
    }

    fn resolve(&mut self) {
        for &(scope, name) in &self.reads {
            let Some(top) = self.scopes[scope].top else {
                continue;
            };
            let mut at = scope;
            let bound = loop {
                // A class body's names are not seen from scopes inside it.
                let visible = at == scope || self.scopes[at].kind != ScopeKind::Class;
                if visible && self.bound.contains(&(at, name)) {
                    break true;
                }
                if at == top {
                    break false;
                }
                at = self.scopes[at].parent;
            };
            if !bound {
                self.unbound.insert((top, name));
            }
        }
    }

    /// Whether `name` is, or may be, bound outside the functions that read it.
    fn global(&self, name: &str) -> bool {
        self.bound.contains(&(MODULE, name)) || self.declared.contains(name)
    }

    /// The scope of the function that entity `e` is.
    fn function(&self, e: &Entity) -> Option<usize> {
        self.functions
            .iter()
            .filter(|(start, _)| e.span.contains(start))
            .min()
            .map(|&(_, id)| id)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtins_are_sorted() {
        assert!(super::BUILTINS.windows(2).all(|w| w[0] < w[1]));
    }
}
