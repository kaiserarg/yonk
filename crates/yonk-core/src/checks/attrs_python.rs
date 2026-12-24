//! A Python `self.x` one side removes while the other adds a read of it in
//! the same class (bead yonk-dkrel). Git merges the two clean, and the read
//! raises `AttributeError` when it runs.
//!
//! Only classes this file fully explains are checked: top level, no base
//! class outside the file, no decorator but `dataclass`, no metaclass,
//! `__slots__`, `__getattr__` or `__getattribute__`. The whole family (in-file
//! bases and subclasses) must be like that, in all four versions. An
//! attribute anything may still define is never reported: another method, a
//! relative, a store through another receiver (`obj.x = 1`), a name the file
//! tests with `hasattr`, or any use of `setattr`, `__dict__` and the like.
//! `validate` rejects an entity merge on a finding, so any doubt means none.

use super::{mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide};
use super::{BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// One file's [`Facts`] per version, filled on first use.
type Lazy<'a> = [OnceCell<Option<Facts<'a>>>; 4];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let cache: Vec<Lazy> = files.iter().map(|_| Lazy::default()).collect();
    let facts = |i: usize, v: usize| {
        let f = &files[i];
        cache[i][v]
            .get_or_init(|| Some(Facts::new(f.trees[v].as_deref()?, f.src[v])))
            .as_ref()
    };
    for (i, f) in files.iter().enumerate() {
        let merged_text = f.src[MERGED];
        if f.lang != Language::Python || merged_text == f.src[OURS] || merged_text == f.src[THEIRS]
        {
            continue;
        }
        let Some(merged) = facts(i, MERGED).filter(|m| !m.dynamic) else {
            continue;
        };
        let dangling = merged.dangling_reads();
        if dangling.is_empty() {
            continue;
        }
        let (Some(base), Some(ours), Some(theirs)) =
            (facts(i, BASE), facts(i, OURS), facts(i, THEIRS))
        else {
            continue;
        };
        for (class, attr) in dangling {
            let sides = [
                (MergeSide::Ours, ours, theirs),
                (MergeSide::Theirs, theirs, ours),
            ];
            let Some((side, ..)) = sides
                .into_iter()
                .find(|(_, removing, reading)| removed(class, attr, base, removing, reading))
            else {
                continue;
            };
            let elsewhere = || {
                (0..files.len())
                    .filter(|&j| j != i && files[j].lang == Language::Python)
                    .any(|j| match (facts(j, BASE), facts(j, MERGED)) {
                        (Some(b), Some(m)) => {
                            count(&m.stores, attr) > count(&b.stores, attr)
                                || m.classes.iter().any(|c| c.bases.contains(class))
                        }
                        _ => true,
                    })
            };
            let reported = out.iter().any(|o| {
                o.kind == FindingKind::BrokenReference
                    && o.path.as_deref() == f.path
                    && o.symbol == attr
            });
            if reported || opaque.iter().any(|t| mentions(t, attr)) || elsewhere() {
                continue;
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: attr.to_string(),
                side: Some(side),
                message: format!(
                    "`self.{attr}` of class `{class}` was removed by {}, but {} added a read \
                     of it that the merge kept",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
    }
}

/// Whether the merge broke `self.attr` of `class` because the side
/// `removing` took its last definition away: base and the other side
/// (`reading`) define it, and `removing` neither defines nor uses it.
fn removed(class: &str, attr: &str, base: &Facts, removing: &Facts, reading: &Facts) -> bool {
    let known = |f: &Facts| -> Option<usize> {
        let c = f.class(class)?;
        (!f.dynamic && f.family(c).plain).then_some(c)
    };
    let (Some(b), Some(s), Some(t)) = (known(base), known(removing), known(reading)) else {
        return false;
    };
    let (b, s_class, t) = (&base.classes[b], &removing.classes[s], &reading.classes[t]);
    b.defines(attr)
        && t.defines(attr)
        && removing.undefined(s, attr)
        && !s_class.self_attrs.contains(attr)
        // A new `helper(self)` may be where the assignment went.
        && s_class
            .bare_self
            .iter()
            .all(|(to, n)| *n <= count(&b.bare_self, to))
}

fn count(map: &HashMap<&str, usize>, name: &str) -> usize {
    map.get(name).copied().unwrap_or(0)
}

/// What one version of a file says about its classes and attributes.
struct Facts<'a> {
    classes: Vec<Class<'a>>,
    /// The first class of each name.
    by_name: HashMap<&'a str, usize>,
    /// Classes connected through in-file bases, both ways. Built once: a
    /// file may hold hundreds of related classes.
    families: Vec<Family<'a>>,
    /// Attribute stores by attribute name, whatever the receiver.
    stores: HashMap<&'a str, usize>,
    /// Those of them that are in some class's `own_stores`.
    own_stores: HashMap<&'a str, usize>,
    /// Names tested or read by string: `hasattr(x, 'name')`.
    guarded: HashSet<&'a str>,
    /// The file may set attributes by computed name.
    dynamic: bool,
}

struct Family<'a> {
    /// Every member is plain.
    plain: bool,
    /// Whatever a member may define: its `names` and `own_stores`.
    names: HashSet<&'a str>,
}

#[derive(Default)]
struct Class<'a> {
    name: &'a str,
    /// Its index in [`Facts::families`].
    family: usize,
    /// Every identifier directly in the class body (of a nested definition,
    /// only its name): whatever may be a class attribute.
    names: HashSet<&'a str>,
    /// The names among them that surely are class attributes.
    attrs: HashSet<&'a str>,
    /// `self.x` targets in its methods, by name: whatever may define `x`.
    own_stores: HashMap<&'a str, usize>,
    /// The names among them that are given a value: `self.x: int` and
    /// `del self.x` alone define nothing.
    assigned: HashSet<&'a str>,
    /// Every other `self.x` in its methods.
    self_attrs: HashSet<&'a str>,
    /// Those of them that surely raise when `x` is undefined.
    reads: BTreeSet<&'a str>,
    /// Uses of `self` on its own, by what it is passed to.
    bare_self: HashMap<&'a str, usize>,
    /// Every identifier among the base classes.
    bases: HashSet<&'a str>,
    /// Nothing about the class itself is unknown.
    plain: bool,
}

impl Class<'_> {
    fn defines(&self, attr: &str) -> bool {
        self.attrs.contains(attr) || self.assigned.contains(attr)
    }
}

/// What a first walk over the whole file finds, for the class walks.
#[derive(Default)]
struct Bindings<'a> {
    /// Ids of the nodes that are bound: assigned, looped over, deleted,
    /// imported, captured.
    targets: HashSet<usize>,
    /// Those of them that get no value: `x: int` and `del x`.
    valueless: HashSet<usize>,
    /// The plain names among them.
    names: HashSet<&'a str>,
}

impl<'a> Facts<'a> {
    fn new(tree: &Tree, src: &'a str) -> Self {
        let mut facts = Facts {
            classes: Vec::new(),
            by_name: HashMap::new(),
            families: Vec::new(),
            stores: HashMap::new(),
            own_stores: HashMap::new(),
            guarded: HashSet::new(),
            dynamic: false,
        };
        let mut bound = Bindings::default();
        let mut classes = Vec::new();
        walk(tree, |node| {
            if node.kind() == "class_definition" {
                classes.push(node);
            }
            facts.scan_dynamic(node, src);
            let valueless = match node.kind() {
                "delete_statement" => true,
                "assignment" => node.child_by_field_name("right").is_none(),
                _ => false,
            };
            bindings(node, |leaf| {
                // A `del` list inside a target list is reached twice.
                if !bound.targets.insert(leaf.id()) {
                    return;
                }
                if valueless {
                    bound.valueless.insert(leaf.id());
                }
                if leaf.kind() == "attribute" {
                    let attr = field_text(leaf, "attribute", src);
                    facts.dynamic |= attr == "__class__";
                    *facts.stores.entry(attr).or_insert(0) += 1;
                } else {
                    bound.names.insert(text(leaf, src));
                }
            });
        });
        let mut named: HashMap<&str, usize> = HashMap::new();
        for class in &classes {
            *named.entry(field_text(*class, "name", src)).or_insert(0) += 1;
        }
        for class in classes {
            let mut c = Class::new(class, src, &bound);
            // `class A(A)` extends an `A` from somewhere else.
            c.plain &= count(&named, c.name) == 1
                && !bound.names.contains(c.name)
                && c.bases
                    .iter()
                    .all(|b| *b == "object" || (*b != c.name && named.contains_key(b)));
            facts.classes.push(c);
        }
        facts.link_families();
        facts
    }

    /// Note what `node` says about attributes set or tested by name.
    fn scan_dynamic(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "exec_statement" => self.dynamic = true,
            "identifier" => {
                self.dynamic |= matches!(
                    text(node, src),
                    "setattr"
                        | "__setattr__"
                        | "__dict__"
                        | "vars"
                        | "locals"
                        | "exec"
                        | "eval"
                        | "dir"
                )
            }
            "call" => {
                let function = node.child_by_field_name("function");
                let name = function.map_or("", |f| last_part(f, src));
                if !matches!(name, "hasattr" | "getattr" | "delattr") {
                    return;
                }
                let mut literal = false;
                if let Some(args) = node.child_by_field_name("arguments") {
                    for arg in children(args) {
                        if let Some(s) = plain_string(arg, src) {
                            literal = true;
                            self.guarded.insert(s);
                        }
                    }
                }
                self.dynamic |= name == "hasattr" && !literal;
            }
            _ => {}
        }
    }

    /// Fill `by_name`, `families` and `own_stores` from the classes.
    fn link_families(&mut self) {
        // Union-find: each class points towards its family's root.
        let mut parent: Vec<usize> = (0..self.classes.len()).collect();
        fn root(parent: &mut [usize], mut at: usize) -> usize {
            while parent[at] != at {
                parent[at] = parent[parent[at]];
                at = parent[at];
            }
            at
        }
        for (i, c) in self.classes.iter().enumerate() {
            // Classes that share a name are one family; none is plain.
            let first = *self.by_name.entry(c.name).or_insert(i);
            let (a, b) = (root(&mut parent, i), root(&mut parent, first));
            parent[a] = b;
        }
        for (i, c) in self.classes.iter().enumerate() {
            for base in c.bases.iter().filter_map(|b| self.by_name.get(b)) {
                let (a, b) = (root(&mut parent, i), root(&mut parent, *base));
                parent[a] = b;
            }
        }
        let mut index = HashMap::new();
        for (i, c) in self.classes.iter_mut().enumerate() {
            c.family = *index.entry(root(&mut parent, i)).or_insert_with(|| {
                self.families.push(Family {
                    plain: true,
                    names: HashSet::new(),
                });
                self.families.len() - 1
            });
            let family = &mut self.families[c.family];
            family.plain &= c.plain;
            family.names.extend(&c.names);
            family.names.extend(c.own_stores.keys());
            for (attr, n) in &c.own_stores {
                *self.own_stores.entry(attr).or_insert(0) += n;
            }
        }
    }

    /// The only class called `name`.
    fn class(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    fn family(&self, of: usize) -> &Family<'a> {
        &self.families[self.classes[of].family]
    }

    /// Whether nothing in the file may define `attr` on class `of`.
    fn undefined(&self, of: usize, attr: &str) -> bool {
        count(&self.stores, attr) <= count(&self.own_stores, attr)
            && !self.guarded.contains(attr)
            && !self.family(of).names.contains(attr)
    }

    /// Each `self.x` a plain class reads and nothing defines, as (class,
    /// attribute), sorted. `object` supplies many `__x__`, so none counts.
    fn dangling_reads(&self) -> Vec<(&'a str, &'a str)> {
        let mut found = Vec::new();
        for (i, c) in self.classes.iter().enumerate() {
            if c.reads.is_empty() || !self.family(i).plain {
                continue;
            }
            for attr in &c.reads {
                let dunder = attr.starts_with("__") && attr.ends_with("__");
                if !dunder && self.undefined(i, attr) {
                    found.push((c.name, *attr));
                }
            }
        }
        found.sort_unstable();
        found
    }
}

impl<'a> Class<'a> {
    /// The class `node` defines. `plain` leaves out what needs the other
    /// classes of the file.
    fn new(node: Node, src: &'a str, bound: &Bindings<'a>) -> Self {
        let mut c = Class {
            name: field_text(node, "name", src),
            plain: true,
            ..Class::default()
        };
        let mut outer = node.parent();
        let mut dataclass = false;
        if let Some(decorated) = outer.filter(|p| p.kind() == "decorated_definition") {
            outer = decorated.parent();
            for d in decorators(decorated) {
                dataclass |= matches!(text(d, src), "dataclass" | "dataclasses.dataclass");
                c.plain &= matches!(text(d, src), "dataclass" | "dataclasses.dataclass");
            }
        }
        c.plain &= outer.is_some_and(|p| p.kind() == "module");
        if let Some(bases) = node.child_by_field_name("superclasses") {
            c.plain &= children(bases)
                .iter()
                .all(|b| matches!(b.kind(), "identifier" | "comment"));
            visit(bases, |n| {
                if n.kind() == "identifier" {
                    c.bases.insert(text(n, src));
                }
                true
            });
        }
        let Some(body) = node.child_by_field_name("body") else {
            c.plain = false;
            return c;
        };
        let mut methods = Vec::new();
        visit(body, |n| match n.kind() {
            "function_definition" | "class_definition" => {
                let name = field_text(n, "name", src);
                c.names.insert(name);
                c.attrs.insert(name);
                if n.kind() == "function_definition" {
                    methods.push(n);
                }
                false
            }
            "assignment" => {
                // `x: int` alone sets nothing, except as a dataclass field.
                if dataclass || n.child_by_field_name("right").is_some() {
                    if let Some(left) = n.child_by_field_name("left") {
                        leaves(left, &mut |leaf| {
                            if leaf.kind() == "identifier" {
                                c.attrs.insert(text(leaf, src));
                            }
                        });
                    }
                }
                true
            }
            "identifier" => {
                c.names.insert(text(n, src));
                true
            }
            _ => true,
        });
        c.plain &= !["__slots__", "__getattr__", "__getattribute__"]
            .iter()
            .any(|n| c.names.contains(n));
        visit(body, |n| {
            c.plain &= n.kind() != "identifier" || text(n, src) != "AttributeError";
            c.plain
        });
        for m in methods {
            c.add_method(m, src, bound);
        }
        c
    }

    fn add_method(&mut self, method: Node, src: &'a str, bound: &Bindings) {
        let (Some(this), Some(body)) = (
            first_parameter(method, src),
            method.child_by_field_name("body"),
        ) else {
            return;
        };
        // Whether the first parameter is an instance of the class, and
        // whether every read through it can be trusted to run as written.
        let mut instance = !matches!(
            field_text(method, "name", src),
            "__new__" | "__init_subclass__" | "__class_getitem__"
        );
        let mut trusted = instance;
        if let Some(p) = method
            .parent()
            .filter(|p| p.kind() == "decorated_definition")
        {
            for d in decorators(p) {
                let name = last_part(d, src);
                instance &= !matches!(name, "staticmethod" | "classmethod");
                trusted &= matches!(
                    name,
                    "property"
                        | "cached_property"
                        | "setter"
                        | "getter"
                        | "deleter"
                        | "abstractmethod"
                        | "override"
                        | "contextmanager"
                        | "asynccontextmanager"
                );
            }
        }
        let mut rebound = false;
        let mut stores = Vec::new();
        let mut reads: Vec<(&'a str, usize)> = Vec::new();
        let mut guards: Vec<Range<usize>> = Vec::new();
        visit(body, |n| {
            match n.kind() {
                "class_definition" => return false,
                "function_definition" | "lambda" => return !has_parameter(n, this, src),
                "try_statement" => {
                    if children(n).iter().any(|c| c.kind().starts_with("except")) {
                        guards.push(n.byte_range());
                    }
                }
                // `with suppress(Exception):` is a `try` too.
                "with_statement" => {
                    let caught = children(n)
                        .iter()
                        .any(|c| c.kind() == "with_clause" && mentions(text(*c, src), "suppress"));
                    if caught {
                        guards.push(n.byte_range());
                    }
                }
                "attribute" => {
                    let object = n.child_by_field_name("object");
                    if object.is_some_and(|o| o.kind() == "identifier" && text(o, src) == this) {
                        let attr = field_text(n, "attribute", src);
                        if bound.targets.contains(&n.id()) {
                            stores.push((attr, !bound.valueless.contains(&n.id())));
                        } else {
                            self.self_attrs.insert(attr);
                            reads.push((attr, n.start_byte()));
                        }
                    }
                }
                // `case self.x:` compares with the attribute.
                "dotted_name" if n.named_child_count() > 1 => {
                    let parts = children(n);
                    if text(parts[0], src) == this {
                        self.self_attrs.insert(text(parts[1], src));
                    }
                    return false;
                }
                "identifier" if text(n, src) == this => {
                    if bound.targets.contains(&n.id()) {
                        rebound = true;
                    } else if let Some(to) = passed_to(n, src) {
                        *self.bare_self.entry(to).or_insert(0) += 1;
                    }
                }
                _ => {}
            }
            true
        });
        if rebound || !instance {
            return;
        }
        for (attr, assigned) in stores {
            *self.own_stores.entry(attr).or_insert(0) += 1;
            if assigned {
                self.assigned.insert(attr);
            }
        }
        if trusted {
            self.reads.extend(
                reads
                    .into_iter()
                    .filter(|(_, at)| !guards.iter().any(|g| g.contains(at)))
                    .map(|(attr, _)| attr),
            );
        }
    }
}

/// What the lone identifier `node` is passed to: the called function's text,
/// or the kind of syntax around it. `None` when it is no value of its own:
/// the object or name of an attribute, or a keyword.
fn passed_to<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let parent = node.parent()?;
    match parent.kind() {
        "attribute" => None,
        "keyword_argument" if parent.child_by_field_name("name") == Some(node) => None,
        "argument_list" | "keyword_argument" => {
            let mut at = parent;
            while at.kind() != "call" {
                at = at.parent()?;
            }
            Some(field_text(at, "function", src))
        }
        kind => Some(kind),
    }
}

/// Call `leaf` on each name or attribute that `node` itself binds.
fn bindings<'t>(node: Node<'t>, mut leaf: impl FnMut(Node<'t>)) {
    match node.kind() {
        "assignment" | "for_statement" | "for_in_clause" => {
            if let Some(left) = node.child_by_field_name("left") {
                leaves(left, &mut leaf);
            }
        }
        "named_expression" => {
            if let Some(name) = node.child_by_field_name("name") {
                leaf(name);
            }
        }
        "aliased_import" | "except_clause" => {
            if let Some(alias) = node.child_by_field_name("alias") {
                leaves(alias, &mut leaf);
            }
        }
        "as_pattern" => match node.child_by_field_name("alias") {
            Some(alias) => leaves(alias, &mut leaf),
            // `case X as name:` has no field for it.
            None => {
                if let Some(name) = children(node).last() {
                    leaves(*name, &mut leaf);
                }
            }
        },
        "delete_statement" | "global_statement" | "nonlocal_statement" | "splat_pattern" => {
            for child in children(node) {
                leaves(child, &mut leaf);
            }
        }
        // An import or a capture (`case x:`), but not the class of a class
        // pattern, nor a dotted value.
        "dotted_name" => {
            let of_class = node.parent().is_some_and(|p| p.kind() == "class_pattern");
            if let ([name], false) = (children(node).as_slice(), of_class) {
                leaf(*name);
            }
        }
        _ => {}
    }
}

/// Call `leaf` on each name and attribute of the target `node`. The object
/// of `self.b.c = 1` or `self.b[0] = 1` is read, not bound.
fn leaves<'t>(node: Node<'t>, leaf: &mut impl FnMut(Node<'t>)) {
    visit(node, |n| match n.kind() {
        "attribute" | "identifier" => {
            leaf(n);
            false
        }
        "pattern_list"
        | "tuple_pattern"
        | "list_pattern"
        | "list_splat_pattern"
        | "list_splat"
        | "tuple"
        | "list"
        | "expression_list"
        | "parenthesized_expression"
        | "as_pattern_target" => true,
        _ => false,
    });
}

/// Visit `node` and what is below it, depth first, skipping the children of
/// each node `enter` returns false for. Iterative, like [`walk`].
fn visit<'t>(node: Node<'t>, mut enter: impl FnMut(Node<'t>) -> bool) {
    let mut cursor = node.walk();
    loop {
        if enter(cursor.node()) && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn children(node: Node) -> Vec<Node> {
    node.named_children(&mut node.walk()).collect()
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or("")
}

fn field_text<'a>(node: Node, field: &str, src: &'a str) -> &'a str {
    node.child_by_field_name(field).map_or("", |n| text(n, src))
}

/// The decorators of a `decorated_definition`, without `@` and arguments.
fn decorators(decorated: Node) -> Vec<Node> {
    children(decorated)
        .into_iter()
        .filter(|d| d.kind() == "decorator")
        .filter_map(|d| d.named_child(0))
        .map(|d| match d.kind() {
            "call" => d.child_by_field_name("function").unwrap_or(d),
            _ => d,
        })
        .collect()
}

/// `name` of `a.b.name` or `name`; empty for any other expression.
fn last_part<'a>(node: Node, src: &'a str) -> &'a str {
    match node.kind() {
        "identifier" => text(node, src),
        "attribute" => field_text(node, "attribute", src),
        _ => "",
    }
}

/// The value of a string literal without escapes or interpolation.
fn plain_string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    if node.kind() != "string" {
        return None;
    }
    match children(node).as_slice() {
        [_, content, _] if content.kind() == "string_content" => {
            Some(text(*content, src)).filter(|s| !s.contains('\\'))
        }
        _ => None,
    }
}

/// The name a parameter binds; `None` for `*args`, `**kw`, `*` and `/`.
fn parameter_name<'a>(p: Node, src: &'a str) -> Option<&'a str> {
    let name = match p.kind() {
        "identifier" => p,
        "typed_parameter" => p.named_child(0)?,
        "default_parameter" | "typed_default_parameter" => p.child_by_field_name("name")?,
        _ => return None,
    };
    (name.kind() == "identifier").then(|| text(name, src))
}

fn first_parameter<'a>(function: Node, src: &'a str) -> Option<&'a str> {
    let parameters = children(function.child_by_field_name("parameters")?);
    let first = parameters.into_iter().find(|p| p.kind() != "comment")?;
    parameter_name(first, src)
}

/// Whether a parameter of `function`, of any kind, is called `name`.
fn has_parameter(function: Node, name: &str, src: &str) -> bool {
    function.child_by_field_name("parameters").is_some_and(|p| {
        children(p).into_iter().any(|p| match p.kind() {
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                p.named_child(0).is_some_and(|n| text(n, src) == name)
            }
            _ => parameter_name(p, src) == Some(name),
        })
    })
}
