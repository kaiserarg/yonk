//! Go locals and labels: one side removed or renamed the last binding of a
//! function's local (`x := g()`, a parameter, a loop variable, a label, ...)
//! while the other side added a use of it in the same function. The edits
//! don't touch, so the merge is clean, and the result doesn't compile. It is
//! reported as a [`FindingKind::BrokenReference`]. So is a local whose
//! declaration one side moved below a use the other side added.
//!
//! # What counts
//!
//! A name is unbound in a function when some read in its body is bound by no
//! scope from the read up to that function. Go's block scopes are followed,
//! and a variable is visible only after its declaration. A label is visible
//! in the whole body of its function or function literal, and only there.
//!
//! A finding needs the name to be unbound in the merged function only, not
//! in base or either side. It also needs a side to blame: either exactly one
//! side has fewer bindings of it than base, or a scope around the read binds
//! the name further down and only one side added the line of the read, so the
//! other side moved the declaration. The rest is unknown, and reports nothing:
//!
//! - a use above the declaration that was only moved there, or whose line both
//!   sides or neither added;
//! - a name any version of any Go file of the merge declares at package
//!   level, or that a file that could not be analyzed mentions;
//! - a name some version of the file reads unbound anywhere: it is declared
//!   in a file of the package the merge doesn't have;
//! - a name an import binds, `_`, and Go's predeclared names;
//! - a file with a dot import;
//! - a bare key of a composite literal (`T{x: 1}`), which may be a field, and
//!   names used as types.
//!
//! # Cost
//!
//! Nothing is walked unless both sides edited the same function. Then the
//! merged tree is walked once, and the other versions (and the package-level
//! declarations of the merge's files) only if it has a name that nothing
//! binds.

use super::{
    mentions, strip_dup_suffix, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS,
    THEIRS,
};
use crate::{Entity, EntityKind, Language};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Scopes nested deeper than this are not analyzed.
const MAX_DEPTH: usize = 200;

/// The scope of the file itself.
const FILE: usize = 0;

/// Go's predeclared identifiers. Sorted, for a binary search.
const PREDECLARED: &[&str] = &[
    "any",
    "append",
    "bool",
    "byte",
    "cap",
    "clear",
    "close",
    "comparable",
    "complex",
    "complex128",
    "complex64",
    "copy",
    "delete",
    "error",
    "false",
    "float32",
    "float64",
    "imag",
    "int",
    "int16",
    "int32",
    "int64",
    "int8",
    "iota",
    "len",
    "make",
    "max",
    "min",
    "new",
    "nil",
    "panic",
    "print",
    "println",
    "real",
    "recover",
    "rune",
    "string",
    "true",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintptr",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        // `None` means some version is unknown: report nothing.
        let _ = lost_locals(files, f, opaque, out);
    }
}

fn lost_locals(
    files: &[FileAnalysis],
    f: &FileAnalysis,
    opaque: &[&str],
    out: &mut Vec<Finding>,
) -> Option<()> {
    let edited: Vec<[&Entity; 4]> = f.entities[MERGED]
        .iter()
        .filter_map(|e| edited_by_both(f, e))
        .collect();
    if edited.is_empty() {
        return None;
    }
    let names = |v: usize| Names::collect(&*f.tree(v)?, f.src[v]);
    let merged = names(MERGED)?;
    let mut suspects: Vec<(usize, Name)> = merged
        .unbound
        .iter()
        .copied()
        .filter(|(_, n)| !matches!(n, Name::Var(n) if PREDECLARED.binary_search(n).is_ok()))
        .collect();
    if suspects.is_empty() {
        return None;
    }
    suspects.sort_unstable();
    let versions = [names(BASE)?, names(OURS)?, names(THEIRS)?, merged];
    let mut package: Option<HashSet<&str>> = None;
    for entities in edited {
        let ids: Option<Vec<usize>> = (0..4).map(|v| versions[v].function(entities[v])).collect();
        let Some(&[base, ours, theirs, merged]) = ids.as_deref() else {
            continue;
        };
        let ids = [base, ours, theirs, merged];
        for &(_, name) in suspects.iter().filter(|(top, _)| *top == merged) {
            let inputs = [BASE, OURS, THEIRS];
            if inputs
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
            let fewer = (binds(OURS) < binds(BASE), binds(THEIRS) < binds(BASE));
            let (side, moved) = match (fewer, name) {
                ((true, false), _) => (MergeSide::Ours, false),
                ((false, true), _) => (MergeSide::Theirs, false),
                (_, Name::Var(n)) => {
                    let late = versions[MERGED].late.iter();
                    let late = late.filter(|l| (l.0, l.1) == (merged, n)).map(|l| l.2);
                    match moved_below(f, &entities, late) {
                        Some(side) => (side, true),
                        None => continue,
                    }
                }
                _ => continue,
            };
            let (what, symbol) = match name {
                Name::Var(n) => ("local", n),
                Name::Label(n) => ("label", n),
            };
            if let Name::Var(n) = name {
                if inputs.iter().any(|&v| versions[v].free.contains(n))
                    || opaque.iter().any(|text| mentions(text, n))
                {
                    continue;
                }
                // An unknown version counts as importing it.
                if (0..4).any(|v| !f.imported(v).is_some_and(|names| !names.contains(n))) {
                    continue;
                }
                if package.is_none() {
                    package = Some(package_names(files)?);
                }
                if package.as_ref()?.contains(n) {
                    continue;
                }
            }
            let known = out.iter().any(|o| {
                o.kind == FindingKind::BrokenReference
                    && o.symbol == symbol
                    && o.path.as_deref() == f.path
            });
            if known {
                continue;
            }
            let function = &entities[MERGED].name;
            let (by, other) = (side.name(), side.other().name());
            let message = if moved {
                format!(
                    "{what} `{symbol}` of `{function}` was moved by {by} below a use of it that \
                     {other} added"
                )
            } else {
                format!(
                    "{what} `{symbol}` of `{function}` was removed or renamed by {by}, but the \
                     merge kept a use of it from {other}"
                )
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: symbol.to_string(),
                side: Some(side),
                message,
            });
        }
    }
    Some(())
}

/// The side that moved a declaration below one of the reads at `late` (bytes
/// of the merged text): the one that did not add the line of that read.
fn moved_below(
    f: &FileAnalysis,
    entities: &[&Entity; 4],
    late: impl Iterator<Item = usize>,
) -> Option<MergeSide> {
    let mut late: Vec<usize> = late.collect();
    late.sort_unstable();
    for at in late {
        let (before, after) = f.src[MERGED].split_at_checked(at)?;
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        let end = at + after.find('\n').unwrap_or(after.len());
        let line = f.src[MERGED].get(start..end)?.trim();
        let count = |v: usize| {
            let text = f.src[v].get(entities[v].span.clone())?;
            Some(text.lines().filter(|l| l.trim() == line).count())
        };
        let base = count(BASE)?;
        match (count(OURS)? > base, count(THEIRS)? > base) {
            (false, true) => return Some(MergeSide::Ours),
            (true, false) => return Some(MergeSide::Theirs),
            _ => {}
        }
    }
    None
}

/// The four versions of the function `merged` is, if both sides changed it,
/// the merge took something of each, and its name is unique.
/// Shared with the Python check (`locals_python`).
pub(super) fn edited_by_both<'f>(
    f: &'f FileAnalysis,
    merged: &'f Entity,
) -> Option<[&'f Entity; 4]> {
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

/// Every name some version of a Go file of the merge declares at package
/// level.
fn package_names<'a>(files: &[FileAnalysis<'a>]) -> Option<HashSet<&'a str>> {
    let mut out = HashSet::new();
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        for v in 0..4 {
            top_level_names(&*f.tree(v)?, f.src[v], &mut out)?;
        }
    }
    Some(out)
}

/// The names `tree` declares at package level. (Not the entities' names: an
/// entity is named after the first name of `var a, b = 1, 2` only.)
fn top_level_names<'a>(tree: &Tree, src: &'a str, out: &mut HashSet<&'a str>) -> Option<()> {
    let mut cursor = tree.walk();
    let mut stack: Vec<Node> = tree.root_node().named_children(&mut cursor).collect();
    while let Some(node) = stack.pop() {
        match node.kind() {
            "const_declaration" | "var_declaration" | "var_spec_list" | "type_declaration" => {
                stack.extend(node.named_children(&mut cursor));
            }
            "function_declaration" | "const_spec" | "var_spec" | "type_spec" | "type_alias" => {
                for name in node.children_by_field_name("name", &mut cursor) {
                    out.insert(src.get(name.byte_range())?);
                }
            }
            _ => {}
        }
    }
    Some(())
}

/// A name in one of Go's two local namespaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Name<'a> {
    Var(&'a str),
    Label(&'a str),
}

#[derive(Debug)]
struct Scope {
    parent: usize,
    depth: usize,
    /// The function or method declaration around this scope, or itself.
    top: Option<usize>,
    /// The nearest function, method or function literal, or itself.
    func: Option<usize>,
}

/// The bindings and unbound reads of one version of a file.
#[derive(Debug, Default)]
struct Names<'a> {
    scopes: Vec<Scope>,
    /// The function and method declarations: start byte and scope.
    functions: Vec<(usize, usize)>,
    /// The names each scope binds, with the first byte they are visible from.
    bound: HashMap<(usize, Name<'a>), usize>,
    /// Bindings per function declaration, those of nested function literals
    /// included.
    locals: HashMap<(usize, Name<'a>), usize>,
    /// Reads: scope, name, start byte.
    reads: Vec<(usize, Name<'a>, usize)>,
    /// Reads in a function declaration that no scope up to it binds.
    unbound: HashSet<(usize, Name<'a>)>,
    /// The unbound reads of variables that a scope around them binds only
    /// further down: function declaration, name, start byte.
    late: Vec<(usize, &'a str, usize)>,
    /// Variables read anywhere in the file that nothing around them binds.
    free: HashSet<&'a str>,
}

impl<'a> Names<'a> {
    /// `None` if the names of the file can't be known.
    fn collect(tree: &Tree, src: &'a str) -> Option<Self> {
        let mut names = Names {
            scopes: vec![Scope {
                parent: FILE,
                depth: 0,
                top: None,
                func: None,
            }],
            ..Names::default()
        };
        let mut cursor = tree.walk();
        let mut kids: Vec<(Option<&'static str>, Node)> = Vec::new();
        let mut stack = vec![(tree.root_node(), FILE)];
        while let Some((node, outer)) = stack.pop() {
            let kind = node.kind();
            match kind {
                "identifier" => {
                    let name = Name::Var(src.get(node.byte_range())?);
                    names.read(outer, name, node.start_byte());
                    continue;
                }
                "label_name" => {
                    if let Some(func) = names.scopes[outer].func {
                        let name = Name::Label(src.get(node.byte_range())?);
                        names.read(func, name, node.start_byte());
                    }
                    continue;
                }
                // Their parameter names bind nothing.
                "function_type" | "interface_type" => continue,
                _ => {}
            }
            let mut defines = false; // has a `:=`
            kids.clear();
            cursor.reset(node);
            if cursor.goto_first_child() {
                loop {
                    let kid = cursor.node();
                    if kid.is_named() {
                        kids.push((cursor.field_name(), kid));
                    } else if kid.kind() == ":=" {
                        defines = true;
                    }
                    if !cursor.goto_next_sibling() {
                        break;
                    }
                }
            }
            let scope = if opens_scope(kind) {
                names.open(kind, outer, node)?
            } else {
                outer
            };
            let end = node.end_byte();
            match kind {
                "import_spec" => {
                    if kids.iter().any(|(_, k)| k.kind() == "dot") {
                        return None;
                    }
                }
                "short_var_declaration" | "range_clause" | "receive_statement" if defines => {
                    for &(field, k) in &kids {
                        if field == Some("left") {
                            names.bind_list(scope, k, src, end, &mut stack)?;
                        } else {
                            stack.push((k, scope));
                        }
                    }
                }
                "type_switch_statement" => {
                    let value = node.child_by_field_name("value")?.end_byte();
                    for &(field, k) in &kids {
                        if field == Some("alias") {
                            names.bind_list(scope, k, src, value, &mut stack)?;
                        } else {
                            stack.push((k, scope));
                        }
                    }
                }
                "var_spec"
                | "const_spec"
                | "parameter_declaration"
                | "variadic_parameter_declaration"
                | "type_parameter_declaration" => {
                    let visible = match kind {
                        "var_spec" | "const_spec" => end,
                        _ => 0,
                    };
                    for &(field, k) in &kids {
                        if field == Some("name") {
                            names.bind(scope, Name::Var(src.get(k.byte_range())?), visible);
                        } else {
                            stack.push((k, scope));
                        }
                    }
                }
                "type_spec" | "type_alias" => {
                    for &(field, k) in &kids {
                        if field == Some("name") {
                            let name = Name::Var(src.get(k.byte_range())?);
                            names.bind(outer, name, node.start_byte());
                        } else {
                            stack.push((k, scope));
                        }
                    }
                }
                "labeled_statement" => {
                    for &(field, k) in &kids {
                        if field != Some("label") {
                            stack.push((k, scope));
                        } else if let Some(func) = names.scopes[scope].func {
                            names.bind(func, Name::Label(src.get(k.byte_range())?), 0);
                        }
                    }
                }
                "function_declaration" => stack.extend(
                    kids.iter()
                        .filter(|(field, _)| *field != Some("name"))
                        .map(|&(_, k)| (k, scope)),
                ),
                "method_declaration" => {
                    for &(field, k) in &kids {
                        stack.push((k, scope));
                        if field == Some("receiver") {
                            names.bind_type_parameters(scope, k, src)?;
                        }
                    }
                }
                "keyed_element" => stack.extend(
                    kids.iter()
                        .filter(|(field, k)| {
                            *field != Some("key")
                                || !k.named_child(0).is_some_and(|n| n.kind() == "identifier")
                        })
                        .map(|&(_, k)| (k, scope)),
                ),
                _ => stack.extend(kids.iter().map(|&(_, k)| (k, scope))),
            }
        }
        names.resolve();
        Some(names)
    }

    /// Add a scope for `node` in `parent`; `None` if it is nested too deep.
    fn open(&mut self, kind: &str, parent: usize, node: Node) -> Option<usize> {
        let id = self.scopes.len();
        let Scope {
            depth,
            mut top,
            mut func,
            ..
        } = self.scopes[parent];
        if depth >= MAX_DEPTH {
            return None;
        }
        match kind {
            "function_declaration" | "method_declaration" => {
                top = Some(id);
                func = Some(id);
                self.functions.push((node.start_byte(), id));
            }
            "func_literal" => func = Some(id),
            _ => {}
        }
        self.scopes.push(Scope {
            parent,
            depth: depth + 1,
            top,
            func,
        });
        Some(id)
    }

    fn read(&mut self, scope: usize, name: Name<'a>, at: usize) {
        if name != Name::Var("_") {
            self.reads.push((scope, name, at));
        }
    }

    fn bind(&mut self, scope: usize, name: Name<'a>, visible: usize) {
        if matches!(name, Name::Var("_") | Name::Label("_")) {
            return;
        }
        let from = self.bound.entry((scope, name)).or_insert(visible);
        *from = visible.min(*from);
        if let Some(top) = self.scopes[scope].top {
            *self.locals.entry((top, name)).or_insert(0) += 1;
        }
    }

    /// Bind the names of `list`, the left side of a `:=`. Anything else there
    /// is not valid Go, and only read.
    fn bind_list<'t>(
        &mut self,
        scope: usize,
        list: Node<'t>,
        src: &'a str,
        visible: usize,
        stack: &mut Vec<(Node<'t>, usize)>,
    ) -> Option<()> {
        let mut cursor = list.walk();
        for k in list.named_children(&mut cursor) {
            if k.kind() == "identifier" {
                self.bind(scope, Name::Var(src.get(k.byte_range())?), visible);
            } else {
                stack.push((k, scope));
            }
        }
        Some(())
    }

    /// Bind the type parameters a generic receiver (`l *List[T]`) names.
    fn bind_type_parameters(&mut self, scope: usize, receiver: Node, src: &'a str) -> Option<()> {
        let mut cursor = receiver.walk();
        let mut stack = vec![(receiver, false)];
        while let Some((node, inside)) = stack.pop() {
            if inside && node.kind() == "type_identifier" {
                self.bind(scope, Name::Var(src.get(node.byte_range())?), 0);
            }
            let inside = inside || node.kind() == "type_arguments";
            stack.extend(node.named_children(&mut cursor).map(|k| (k, inside)));
        }
        Some(())
    }

    fn resolve(&mut self) {
        for &(scope, name, pos) in &self.reads {
            let top = self.scopes[scope].top;
            let mut at = scope;
            let mut late = false;
            let bound = loop {
                match self.bound.get(&(at, name)) {
                    Some(from) if *from <= pos => break true,
                    // An outer scope may still bind it.
                    Some(_) => late = true,
                    None => {}
                }
                // A label is only looked up in its function.
                if matches!(name, Name::Label(_)) || at == FILE || Some(at) == top {
                    break false;
                }
                at = self.scopes[at].parent;
            };
            if bound {
                continue;
            }
            if let Some(top) = top {
                self.unbound.insert((top, name));
            }
            if let Name::Var(n) = name {
                if let (true, Some(top)) = (late, top) {
                    self.late.push((top, n, pos));
                }
                self.free.insert(n);
            }
        }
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

/// Whether a node of this kind is a scope of its own.
fn opens_scope(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "method_declaration"
            | "func_literal"
            | "block"
            | "if_statement"
            | "for_statement"
            | "expression_switch_statement"
            | "type_switch_statement"
            | "expression_case"
            | "type_case"
            | "default_case"
            | "communication_case"
            | "type_spec"
            | "type_alias"
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn predeclared_names_are_sorted() {
        assert!(super::PREDECLARED.windows(2).all(|w| w[0] < w[1]));
    }
}
