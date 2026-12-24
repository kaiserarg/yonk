//! Part of check 5, [`FindingKind::MissingField`]: one side adds an abstract
//! method to a Python abstract base class, the other adds a subclass (or a
//! call that creates one) without it. Git merges this cleanly, but creating
//! the subclass raises a `TypeError`.
//!
//! # What counts
//!
//! In one version of a file, a class is *bad* when the file creates it by name
//! (`T()`) and it still has an abstract method. A class is reported when it is
//! bad in the merged text only, and every method it misses is one that the
//! same single side made abstract.
//!
//! Everything has to be in one file: the class, all its bases and the `T()`
//! call. A base imported from another file of the merge is not followed.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a file with a star import, or a merge that mentions
//!   `__abstractmethods__`;
//! - a class that is decorated, nested, generic, defined twice or under an
//!   `if`, whose name is bound in any other way anywhere in the file, or that
//!   has `__new__`, `__init_subclass__` or a statement in its body that may
//!   bind names unseen; and any class with such a base, or one from elsewhere;
//! - a class with abstract methods of its own, which is abstract on purpose;
//! - a method that any class of the hierarchy also binds to something else,
//!   whatever the method resolution order says;
//! - a `T()` in a `try`, a lambda, or a `with` that expects an exception.
//!
//! `ABC` and `abstractmethod` count as the ones from `abc` unless the file
//! binds them to something else.
//!
//! # Cost
//!
//! Nothing is walked unless both sides changed the file and the merged text
//! has the word `abstractmethod`. Then the merged tree is walked once, and the
//! other three only if it has a bad class.

use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// A class with more ancestors than this is not analyzed.
const MAX_ANCESTORS: usize = 64;

/// Names that change what is abstract after a class exists.
const DYNAMIC: &[&str] = &["__abstractmethods__", "update_abstractmethods"];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let mut found = Vec::new();
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        // `None`: the file can't be read in full, so nothing is known.
        let _ = check_file(f, &mut found);
    }
    if found.is_empty() {
        return;
    }
    let dynamic = files
        .iter()
        .map(|f| f.src[MERGED])
        .chain(opaque.iter().copied())
        .any(|text| DYNAMIC.iter().any(|name| text.contains(name)));
    if !dynamic {
        out.append(&mut found);
    }
}

fn check_file(f: &FileAnalysis, out: &mut Vec<Finding>) -> Option<()> {
    if !f.src[MERGED].contains("abstractmethod")
        || f.src[OURS] == f.src[BASE]
        || f.src[THEIRS] == f.src[BASE]
    {
        return None;
    }
    let module = |v: usize| Module::read(f.trees[v].as_deref()?, f.src[v]);
    let merged = module(MERGED)?;
    let bad: Vec<_> = merged
        .created
        .iter()
        .filter(|name| merged.class(name).is_some_and(|c| c.methods.is_empty()))
        .filter_map(|name| Some((*name, merged.missing(name)?)))
        .filter(|(_, missing)| !missing.is_empty())
        .collect();
    if bad.is_empty() {
        return None;
    }
    let before = [module(BASE)?, module(OURS)?, module(THEIRS)?];
    for (name, missing) in bad {
        if !before.iter().all(|m| m.is_fine(name)) {
            continue;
        }
        let Some(side) = added_by(&before, &missing) else {
            continue;
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message: message(name, side, &missing),
        });
    }
    Some(())
}

/// The one side that made every method in `missing` abstract.
fn added_by(before: &[Module; 3], missing: &BTreeSet<Method>) -> Option<MergeSide> {
    let mut side = None;
    for method in missing {
        let [base, ours, theirs] = before;
        let by = match (
            base.is_abstract(method)?,
            ours.is_abstract(method)?,
            theirs.is_abstract(method)?,
        ) {
            (false, true, false) => MergeSide::Ours,
            (false, false, true) => MergeSide::Theirs,
            _ => return None,
        };
        if side.is_some_and(|s| s != by) {
            return None;
        }
        side = Some(by);
    }
    side
}

fn message(name: &str, side: MergeSide, missing: &BTreeSet<Method>) -> String {
    let names: Vec<String> = missing
        .iter()
        .map(|(class, method)| format!("`{class}.{method}`"))
        .collect();
    let (methods, them) = match names.len() {
        1 => ("method", "it"),
        _ => ("methods", "all of them"),
    };
    format!(
        "{} added abstract {methods} {}, but `{name}` in {} doesn't define {them}, \
         so `{name}()` raises a TypeError",
        side.name(),
        names.join(", "),
        side.other().name(),
    )
}

/// A class and a method it declares.
type Method<'a> = (&'a str, &'a str);

/// The classes of one version of a file.
struct Module<'a> {
    /// Every identifier in the file.
    seen: HashSet<&'a str>,
    /// The top-level classes; `None` for one that can't be read.
    classes: HashMap<&'a str, Option<Class<'a>>>,
    /// The classes that the file creates by name.
    created: BTreeSet<&'a str>,
}

struct Class<'a> {
    start: usize,
    /// Its bases among the file's classes.
    bases: Vec<&'a str>,
    /// `ABC` or `metaclass=ABCMeta` is among its bases.
    abc: bool,
    /// The abstract methods in its body.
    methods: BTreeSet<&'a str>,
    /// Every other name its body binds.
    concrete: HashSet<&'a str>,
}

impl<'a> Module<'a> {
    fn read(tree: &Tree, src: &'a str) -> Option<Self> {
        if tree.root_node().has_error() {
            return None;
        }
        let mut seen = HashSet::new();
        let mut names = Names {
            src,
            classes: HashMap::new(),
            unsure: HashSet::new(),
        };
        let mut calls = Vec::new();
        let mut star = false;
        walk(tree, |node| match node.kind() {
            "wildcard_import" => star = true,
            "call" => calls.extend(
                node.child_by_field_name("function")
                    .filter(|f| f.kind() == "identifier"),
            ),
            "identifier" => {
                let Some(name) = text(node, src) else { return };
                seen.insert(name);
                match role(node, name, src) {
                    Role::Read => {}
                    Role::Class(class) => {
                        if names.classes.insert(name, class).is_some() {
                            names.unsure.insert(name);
                        }
                    }
                    Role::Unsure => {
                        names.unsure.insert(name);
                    }
                }
            }
            _ => {}
        });
        if star {
            return None;
        }
        let created = calls
            .into_iter()
            .filter_map(|f| Some((text(f, src)?, f)))
            .filter(|(name, f)| names.classes.contains_key(name) && !may_fail(*f, src))
            .map(|(name, _)| name)
            .collect();
        let classes = names
            .classes
            .iter()
            .map(|(name, node)| {
                let sure = !names.unsure.contains(name);
                (*name, sure.then(|| names.class(*node)).flatten())
            })
            .collect();
        Some(Module {
            seen,
            classes,
            created,
        })
    }

    fn class(&self, name: &str) -> Option<&Class<'a>> {
        self.classes.get(name)?.as_ref()
    }

    /// The class `name` and all its ancestors in the file, and whether `ABC`
    /// is one. `None` when one of them can't be read.
    fn ancestors(&self, name: &'a str) -> Option<(Vec<(&'a str, &Class<'a>)>, bool)> {
        let mut all = vec![(name, self.class(name)?)];
        let mut next = 0;
        while let Some(&(_, class)) = all.get(next) {
            next += 1;
            for base in &class.bases {
                let found = self.class(base)?;
                // A base has to exist first, which also rules out cycles.
                if found.start >= class.start || all.len() >= MAX_ANCESTORS {
                    return None;
                }
                if all.iter().any(|(n, _)| n == base) {
                    continue;
                }
                all.push((base, found));
            }
        }
        let abc = all.iter().any(|(_, c)| c.abc);
        Some((all, abc))
    }

    /// The abstract methods the class `name` still has; `None` when it can't
    /// be read in full.
    fn missing(&self, name: &'a str) -> Option<BTreeSet<Method<'a>>> {
        let (all, _) = self.ancestors(name)?;
        let mut missing = BTreeSet::new();
        for (declaring, class) in &all {
            // Python ignores `@abstractmethod` in a class that is no ABC.
            if class.methods.is_empty() || !self.ancestors(declaring)?.1 {
                continue;
            }
            for method in &class.methods {
                if !all.iter().any(|(_, c)| c.concrete.contains(method)) {
                    missing.insert((*declaring, *method));
                }
            }
        }
        Some(missing)
    }

    /// Whether this version surely doesn't have the problem with `name`.
    fn is_fine(&self, name: &'a str) -> bool {
        !self.seen.contains(name)
            || self
                .missing(name)
                .is_some_and(|m| m.is_empty() || !self.created.contains(name))
    }

    /// Whether the class declares the method abstract; `None` if unknown.
    fn is_abstract(&self, (class, method): &Method) -> Option<bool> {
        if !self.seen.contains(class) {
            return Some(false);
        }
        Some(self.class(class)?.methods.contains(method))
    }
}

/// What an identifier does to its name.
enum Role<'t> {
    /// It binds nothing in the file's scopes, or `abc`'s own names as usual.
    Read,
    /// It names this top-level, undecorated class.
    Class(Node<'t>),
    /// It binds the name, or may.
    Unsure,
}

fn role<'t>(node: Node<'t>, name: &str, src: &str) -> Role<'t> {
    let Some(parent) = node.parent() else {
        return Role::Unsure;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let read = match parent.kind() {
        "argument_list"
        | "decorator"
        | "subscript"
        | "return_statement"
        | "comparison_operator"
        | "binary_operator"
        | "attribute"
        | "keyword_argument" => true,
        // Also how `with f() as (a, b)`, `del (a, b)` and `type A = B` parse.
        "type" | "list" | "tuple" => {
            let mut above = Some(parent);
            while let Some(n) = above.filter(|n| matches!(n.kind(), "type" | "list" | "tuple")) {
                above = n.parent();
            }
            above.is_some_and(|n| {
                !matches!(
                    n.kind(),
                    "as_pattern_target" | "delete_statement" | "type_alias_statement"
                )
            })
        }
        "call" => is("function"),
        "assignment" => is("right"),
        "default_parameter" => is("value"),
        "dotted_name" => is_abc_import(parent, name, src),
        "class_definition" if parent.parent().is_some_and(|p| p.kind() == "module") => {
            return Role::Class(parent);
        }
        _ => false,
    };
    match read {
        true => Role::Read,
        false => Role::Unsure,
    }
}

/// Whether the dotted name in an import binds nothing, or is `import abc` or
/// one of `abc`'s names under its own name.
fn is_abc_import(dotted: Node, name: &str, src: &str) -> bool {
    let Some(import) = dotted.parent() else {
        return false;
    };
    match import.kind() {
        "relative_import" => true,
        "import_statement" => text(dotted, src) == Some("abc"),
        "import_from_statement" => {
            let module = import.child_by_field_name("module_name");
            module == Some(dotted)
                || (module.and_then(|m| text(m, src)) == Some("abc")
                    && matches!(name, "ABC" | "ABCMeta" | "abstractmethod"))
        }
        _ => false,
    }
}

/// Whether the call of `function` may be there to fail, or never run.
fn may_fail(function: Node, src: &str) -> bool {
    let mut above = function.parent();
    while let Some(n) = above {
        match n.kind() {
            "try_statement" | "lambda" => return true,
            // `pytest.raises`, `assertRaises`, `contextlib.suppress`
            "with_statement"
                if text(n, src).map_or(true, |t| t.contains("aises") || t.contains("suppress")) =>
            {
                return true;
            }
            _ => above = n.parent(),
        }
    }
    false
}

/// What a file's names stand for, to read its classes with.
struct Names<'t, 'a> {
    src: &'a str,
    /// The top-level classes.
    classes: HashMap<&'a str, Node<'t>>,
    /// The names that something else may bind too.
    unsure: HashSet<&'a str>,
}

impl<'a> Names<'_, 'a> {
    /// Whether `node` is `name`, or `abc.name`, of the standard library.
    fn is_std(&self, node: Node, name: &str) -> bool {
        let Some(written) = text(node, self.src) else {
            return false;
        };
        let first = match written.strip_prefix("abc.") {
            Some(rest) if rest == name => "abc",
            None if written == name => name,
            _ => return false,
        };
        !self.unsure.contains(first) && !self.classes.contains_key(first)
    }

    /// Read a class; `None` when something in it is unclear.
    fn class(&self, node: Node) -> Option<Class<'a>> {
        if node.child_by_field_name("type_parameters").is_some() {
            return None;
        }
        let mut class = Class {
            start: node.start_byte(),
            bases: Vec::new(),
            abc: false,
            methods: BTreeSet::new(),
            concrete: HashSet::new(),
        };
        if let Some(bases) = node.child_by_field_name("superclasses") {
            for base in children(bases) {
                if self.is_std(base, "ABC") {
                    class.abc = true;
                } else if base.kind() == "keyword_argument" {
                    let key = base.child_by_field_name("name")?;
                    let value = base.child_by_field_name("value")?;
                    if text(key, self.src)? != "metaclass" || !self.is_std(value, "ABCMeta") {
                        return None;
                    }
                    class.abc = true;
                } else if !self.is_std(base, "object") {
                    let name = text(base, self.src)?;
                    if !self.classes.contains_key(name) {
                        return None;
                    }
                    class.bases.push(name);
                }
            }
        }
        let mut bound: BTreeMap<&str, bool> = BTreeMap::new();
        for statement in children(node.child_by_field_name("body")?) {
            let Some((name, is_abstract)) = self.binding(statement)? else {
                continue;
            };
            if matches!(name, "__new__" | "__init_subclass__") {
                return None;
            }
            // A private name is mangled, and `__eq__` alone sets `__hash__`.
            let plain = name != "__hash__" && (!name.starts_with("__") || name.ends_with("__"));
            bound
                .entry(name)
                .and_modify(|a| *a = false)
                .or_insert(is_abstract && plain);
        }
        for (name, is_abstract) in bound {
            if is_abstract {
                class.methods.insert(name);
            } else {
                class.concrete.insert(name);
            }
        }
        Some(class)
    }

    /// The name a statement of a class body binds, if any, and whether to an
    /// abstract method. `None` for a statement that is not understood.
    fn binding(&self, statement: Node) -> Option<Option<(&'a str, bool)>> {
        let name = |n: Node| text(n.child_by_field_name("name")?, self.src);
        match statement.kind() {
            "pass_statement" => Some(None),
            "function_definition" | "class_definition" => Some(Some((name(statement)?, false))),
            "decorated_definition" => {
                let function = statement.child_by_field_name("definition")?;
                if function.kind() != "function_definition" {
                    return None;
                }
                Some(Some((name(function)?, self.is_abstract(statement))))
            }
            "expression_statement" => {
                let parts = children(statement);
                let [only] = parts.as_slice() else {
                    return None;
                };
                match only.kind() {
                    "string" | "concatenated_string" | "ellipsis" => Some(None),
                    "assignment" => {
                        let left = only.child_by_field_name("left")?;
                        let chained = only
                            .child_by_field_name("right")
                            .is_some_and(|r| r.kind().ends_with("assignment"));
                        if left.kind() != "identifier" || chained {
                            return None;
                        }
                        Some(Some((text(left, self.src)?, false)))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether the decorators make an abstract method, and do nothing else.
    fn is_abstract(&self, decorated: Node) -> bool {
        let mut marks = 0;
        for decorator in children(decorated) {
            if decorator.kind() != "decorator" {
                continue;
            }
            let parts = children(decorator);
            let [what] = parts.as_slice() else {
                return false;
            };
            if self.is_std(*what, "abstractmethod") {
                marks += 1;
            } else if !["property", "classmethod", "staticmethod"]
                .iter()
                .any(|name| self.is_std(*what, name))
            {
                return false;
            }
        }
        marks == 1
    }
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

/// The named children of `node` without comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !n.is_extra())
        .collect()
}
