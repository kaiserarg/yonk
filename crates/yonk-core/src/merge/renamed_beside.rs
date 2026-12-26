//! A private attribute one side renamed, beside a statement the other side
//! added (bead yonk-cw5k9.43):
//!
//! ```python
//! def __init__(self, link, limit):
//!     """Keep the link."""
//!     self._link = link  # ours made this `self.link`
//!     self.limit = limit  # theirs added this line
//! ```
//!
//! The result is the adding side's file with the new name in it. A rename has
//! to reach every use, so the whole files are asked, and only Python's. Any
//! doubt is a conflict:
//!
//! - one side must be base with one name replaced and nothing else changed;
//! - the old name is private (`_link`), as this rule can't see whether another
//!   file uses it, and every use in base and in the other side is `self._link`
//!   in one class that no class in the file extends;
//! - neither name has `__` anywhere, as Python reads `self.__link` in
//!   `class Poller` as `self._Poller__link`;
//! - the file names that class only in its definition and in annotations, as
//!   anything else (`P = Poller`, `make(Poller)`) may let a class extend it
//!   under another name;
//! - every class in the file extends only plain names (`Device`,
//!   `Device[dict]`) that are imported or defined there and never assigned, as
//!   any other base may be that class, or one with the new name;
//! - every name in base and in the other side is ASCII, as Python reads some
//!   other letters as the ASCII ones;
//! - that class has no use for the new name as an attribute, method or
//!   class-level name, and the file doesn't look attributes up by name, list
//!   them, match on the new one (`case Any(link=x)`, or `case item.link` in any
//!   pattern), call a method by name (`methodcaller`) or define a protocol;
//! - that class doesn't pass the new name to its base as a keyword
//!   (`super().__init__(link=link)`), as the base then likely has an attribute
//!   of that name;
//! - every other use of the new name stands where only a variable can
//!   ([`VARIABLE`]) or in an import;
//! - every `self.link` and `self._link` stands in a plain method of a class
//!   ([`method_class`]), where `self` is an object of that class: not in a
//!   nested function, a lambda, a `@staticmethod` or a decorated method;
//! - a class that uses the new name (`Writer`), or a class of the file that
//!   extends it, can't lend a method to the renamed one (`Writer.run(self)`,
//!   `run = Writer.run`, `W = Writer`): the file names it only in its
//!   definition, as a base, in an annotation, in text or to call it
//!   ([`no_lender`]);
//! - what the other side added beside the renamed statement is plain
//!   assignments that share no name with it;
//! - no old name is left in the merged text: not in new code of the other
//!   side either.
//!
//! Not checked, as another file decides it: whether that file uses the private
//! name, and whether a base class imported from it has an attribute with the
//! new name, also when it gets the value without a keyword
//! (`super().__init__(link)`).

use std::collections::HashSet;
use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::beside_statement::{join_regions, only};
use super::{line, list_removals};
use crate::parse::named_children;
use crate::Language;

/// Ways to reach an attribute or a class by a name this rule can't follow, to
/// list or save the attributes by name, to ask whether an object has one
/// (a protocol), or to change what an attribute is.
const DYNAMIC: &[&str] = &[
    "getattr",
    "setattr",
    "hasattr",
    "delattr",
    "vars",
    "eval",
    "exec",
    "attrgetter",
    "methodcaller",
    "__dict__",
    "__slots__",
    "__getattr__",
    "__getattribute__",
    "__setattr__",
    "__delattr__",
    "globals",
    "locals",
    "__class__",
    "__subclasses__",
    "__annotations__",
    "get_type_hints",
    "get_annotations",
    "dir",
    "getmembers",
    "getmembers_static",
    "getattr_static",
    "__dir__",
    "__getstate__",
    "__setstate__",
    "__reduce__",
    "__reduce_ex__",
    "Protocol",
    "runtime_checkable",
    "cls",
    // These give a class, or a method without its object.
    "classmethod",
    "__new__",
    "__init_subclass__",
    "__set_name__",
    "__get__",
    "__func__",
    "__base__",
    "__bases__",
    "__mro__",
    "mro",
    "getmro",
];

/// Ways to get a class from an annotation that names it. They matter when a
/// class that uses the new name could lend its methods.
const ANNOTATIONS: &[&str] = &[
    "annotation",
    "signature",
    "Signature",
    "getfullargspec",
    "fields",
    "__dataclass_fields__",
];

/// The named nodes the value of an added assignment may be made of. None can
/// write a name, leave the block or hide code.
const PLAIN: &[&str] = &[
    "identifier",
    "attribute",
    "integer",
    "float",
    "true",
    "false",
    "none",
    "string",
    "string_start",
    "string_content",
    "string_end",
    "escape_sequence",
    "list",
    "tuple",
    "dictionary",
    "pair",
    "call",
    "argument_list",
    "keyword_argument",
];

/// The nodes whose own identifiers are variables, parameters, keywords of a
/// call or names a statement defines; an `attribute` only for its object. Any
/// other parent may read an attribute: the `self.link` of `case self.link:` is a
/// `dotted_name`.
const VARIABLE: &[&str] = &[
    "argument_list",
    "as_pattern",
    "as_pattern_target",
    "assert_statement",
    "assignment",
    "attribute",
    "augmented_assignment",
    "await",
    "binary_operator",
    "boolean_operator",
    "call",
    "class_definition",
    "comparison_operator",
    "conditional_expression",
    "decorator",
    "default_parameter",
    "delete_statement",
    "dictionary_splat",
    "dictionary_splat_pattern",
    "elif_clause",
    "except_clause",
    "expression_list",
    "expression_statement",
    "for_in_clause",
    "for_statement",
    "format_expression",
    "function_definition",
    "generator_expression",
    "generic_type",
    "global_statement",
    "if_clause",
    "if_statement",
    "interpolation",
    "keyword_argument",
    "lambda",
    "lambda_parameters",
    "list",
    "list_comprehension",
    "list_pattern",
    "list_splat",
    "list_splat_pattern",
    "match_statement",
    "named_expression",
    "nonlocal_statement",
    "not_operator",
    "pair",
    "parameters",
    "parenthesized_expression",
    "pattern_list",
    "raise_statement",
    "return_statement",
    "set",
    "set_comprehension",
    "slice",
    "subscript",
    "tuple",
    "tuple_pattern",
    "type",
    "typed_default_parameter",
    "typed_parameter",
    "unary_operator",
    "while_statement",
    "with_item",
    "yield",
];

/// Merge `files` (base, ours, theirs), whose line merge conflicts.
pub(super) fn merge(files: [&str; 3], opts: &line::MergeOptions, lang: Language) -> Option<String> {
    if lang != Language::Python || files.iter().any(|f| f.contains('\r')) {
        return None;
    }
    let [base, ours, theirs] = files;
    let (rename, adder, ours_renames) = match Rename::find(base, ours) {
        Some(rename) => (rename, theirs, true),
        None => (Rename::find(base, theirs)?, ours, false),
    };
    if files
        .iter()
        .any(|f| words(f).any(|(_, w)| DYNAMIC.contains(&w)))
    {
        return None;
    }
    let base_tree = list_removals::parse(lang, base)?;
    let tree = list_removals::parse(lang, adder)?;
    // The renaming side is base with one ASCII name for another
    // (`Rename::find`), so it needs no check of its own.
    if !ascii_names(base, &base_tree) || !ascii_names(adder, &tree) {
        return None;
    }
    if rename.class(base, &base_tree)? != rename.class(adder, &tree)? {
        return None;
    }
    let merged = join_regions(files, opts, |[base, ours, theirs]| {
        let (renamed, side) = if ours_renames {
            (ours, theirs)
        } else {
            (theirs, ours)
        };
        (rename.apply(base) == renamed).then_some(())?;
        let at = only(adder, side)?;
        let (old, added) = extra(base, side)?;
        let place = |r: Range<usize>| at.start + r.start..at.start + r.end;
        rename.independent(adder, &tree, place(old), place(added))?;
        Some(rename.apply(side))
    })?;
    // The old name in new code of the adding side, or a line the merge put
    // elsewhere, shows here.
    (merged == rename.apply(adder) && words(&merged).all(|(_, w)| w != rename.old))
        .then_some(merged)
}

/// The one name a side replaced.
struct Rename<'a> {
    old: &'a str,
    new: &'a str,
}

impl<'a> Rename<'a> {
    /// The rename that is all `side` did to `base`.
    fn find(base: &'a str, side: &'a str) -> Option<Self> {
        let ((at, _), _) = base
            .char_indices()
            .zip(side.chars())
            .find(|((_, b), s)| b != s)?;
        let start = base.get(..at)?.trim_end_matches(is_word).len();
        let word = |text: &'a str| {
            let rest = text.get(start..)?;
            rest.get(..rest.find(|c| !is_word(c)).unwrap_or(rest.len()))
        };
        let (old, new) = (word(base)?, word(side)?);
        let found = Self { old, new };
        // Python reads some other letters as the ASCII ones, and `self.__link`
        // in `class Poller` as `self._Poller__link`: a name with `__` may be
        // spelled in a second way.
        (old.starts_with('_')
            && !old.contains("__")
            && !new.contains("__")
            && !new.is_empty()
            && old.is_ascii()
            && new.is_ascii()
            && found.apply(base) == side)
            .then_some(found)
    }

    /// `text` with the new name for every old one.
    fn apply(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for part in text.split_inclusive(|c| !is_word(c)) {
            // A word and the character that ended it.
            let word = part.trim_end_matches(|c| !is_word(c));
            match part.strip_prefix(self.old) {
                Some(end) if word == self.old => {
                    out.push_str(self.new);
                    out.push_str(end);
                }
                _ => out.push_str(part),
            }
        }
        out
    }

    /// The header of the one class of `src` whose methods use the old name as
    /// `self.old`, when that is its only use and the new name is free there.
    fn class<'s>(&self, src: &'s str, tree: &Tree) -> Option<&'s str> {
        let root = tree.root_node();
        let mut found: Option<Node> = None;
        for (at, word) in words(src).filter(|(_, w)| *w == self.old) {
            let node = root.descendant_for_byte_range(at, at + word.len())?;
            let class = method_class(node, src)?;
            if found.is_some_and(|f| f.id() != class.id()) {
                return None;
            }
            found = Some(class);
        }
        let class = found?;
        let mut users = Vec::new();
        for (at, word) in words(src).filter(|(_, w)| *w == self.new) {
            let node = root.descendant_for_byte_range(at, at + word.len())?;
            self.free(node, class, src)?;
            if of_self(node, src) {
                users.push(method_class(node, src)?);
            }
        }
        no_lender(users, root, src)?;
        let name = |c: Node| src.get(c.child_by_field_name("name")?.byte_range());
        let own = name(class)?;
        for (at, word) in words(src) {
            if word == own || word == "type" {
                let node = root.descendant_for_byte_range(at, at + word.len())?;
                let ok = if word == own {
                    no_alias(node, class)
                } else {
                    !is_callee(node)
                };
                ok.then_some(())?;
            }
        }
        let own_bases = bases(class, src);
        for other in classes(root).into_iter().filter(|c| c.id() != class.id()) {
            let other_name = name(other)?;
            if other_name == own
                || own_bases.contains(other_name)
                || bases(other, src).contains(own)
            {
                return None;
            }
        }
        known_bases(root, src)?;
        src.get(class.start_byte()..class.child_by_field_name("body")?.start_byte())
    }

    /// Whether `node`, where the new name is in `src`, leaves the attribute of
    /// `class` free.
    fn free(&self, node: Node, class: Node, src: &str) -> Option<()> {
        let inside = class.start_byte() <= node.start_byte() && node.end_byte() <= class.end_byte();
        let ok = match node.kind() {
            "comment" => true,
            // `"link"` or `"{0.link}"` may name the attribute.
            "string_content" => {
                src.get(node.byte_range())? != self.new
                    && src.as_bytes().get(node.start_byte().checked_sub(1)?) != Some(&b'.')
                    && !src
                        .get(node.byte_range())?
                        .contains(&[".", self.new].concat())
            }
            "identifier" => {
                let parent = node.parent()?;
                let is = |field| {
                    parent
                        .child_by_field_name(field)
                        .is_some_and(|n| n.id() == node.id())
                };
                if !VARIABLE.contains(&parent.kind()) && !in_import(node) {
                    // `case Any(link=x)` and `case item.link` read the attribute
                    // of any object.
                    false
                } else if parent.kind() == "attribute" && is("attribute") {
                    !inside && method_class(node, src).is_some()
                } else if inside {
                    let defines =
                        matches!(parent.kind(), "function_definition" | "class_definition");
                    let to_base =
                        parent.kind() == "keyword_argument" && is("name") && to_super(parent, src)?;
                    in_function(node) && !(defines && is("name")) && !to_base
                } else {
                    true
                }
            }
            _ => false,
        };
        ok.then_some(())
    }

    /// Checks the two parts of the adding side's file `src`: `old` is one
    /// statement and `added` plain assignments of the same block that share no
    /// name with it.
    fn independent(
        &self,
        src: &str,
        tree: &Tree,
        old: Range<usize>,
        added: Range<usize>,
    ) -> Option<()> {
        let (from, to) = (old.start.min(added.start), old.end.max(added.end));
        let part = src.get(from..to)?;
        let start = from + (part.len() - part.trim_start().len());
        let end = from + part.trim_end().len();
        let mut block = tree.root_node().descendant_for_byte_range(start, end)?;
        while block.kind() != "block" {
            block = block.parent()?;
        }
        let children: Vec<Node> = named_children(block)
            .into_iter()
            .filter(|n| n.start_byte() < end && start < n.end_byte())
            .collect();
        if children.first()?.start_byte() != start || children.last()?.end_byte() != end {
            return None;
        }
        let within =
            |n: &Node, r: &Range<usize>| r.start <= n.start_byte() && n.end_byte() <= r.end;
        let (new, rest): (Vec<Node>, Vec<Node>) =
            children.into_iter().partition(|n| within(n, &added));
        let [statement] = rest.as_slice() else {
            return None;
        };
        if new.is_empty()
            || statement.kind() != "expression_statement"
            || !within(statement, &old)
            || descendants(*statement)
                .iter()
                .any(|n| n.kind() == "comment")
        {
            return None;
        }
        let mut taken: HashSet<&str> = words(src.get(statement.byte_range())?)
            .map(|(_, w)| w)
            .collect();
        taken.insert(self.new);
        for word in ["self", "None", "True", "False"] {
            taken.remove(word);
        }
        new.into_iter()
            .all(|n| {
                plain_assignment(n, src).is_some()
                    && src
                        .get(n.byte_range())
                        .is_some_and(|t| words(t).all(|(_, w)| !taken.contains(w)))
            })
            .then_some(())
    }
}

/// `name = value` or `self.name = value`, with a value made of [`PLAIN`]
/// nodes. One with a call must not use the object, which the call could change.
fn plain_assignment(statement: Node, src: &str) -> Option<()> {
    let children = named_children(statement);
    let [assignment] = children.as_slice() else {
        return None;
    };
    if statement.kind() != "expression_statement"
        || assignment.kind() != "assignment"
        || assignment.child_by_field_name("type").is_some()
    {
        return None;
    }
    let left = assignment.child_by_field_name("left")?;
    let target = match left.kind() {
        "identifier" => true,
        "attribute" => of_self(left.child_by_field_name("attribute")?, src),
        _ => false,
    };
    let right = assignment.child_by_field_name("right")?;
    let nodes = descendants(right);
    let calls = nodes.iter().any(|n| n.kind() == "call");
    let own = words(src.get(right.byte_range())?).any(|(_, w)| matches!(w, "self" | "super"));
    (target && nodes.iter().all(|n| PLAIN.contains(&n.kind())) && !(calls && own)).then_some(())
}

/// What `side` has besides `base`'s lines, all before or all after them: where
/// `base` and the rest are in it.
fn extra(base: &str, side: &str) -> Option<(Range<usize>, Range<usize>)> {
    if base.trim().is_empty() {
        return None;
    }
    let (old, added) = match (side.strip_suffix(base), side.strip_prefix(base)) {
        (Some(new), None) if new.ends_with('\n') => (new.len()..side.len(), 0..new.len()),
        (None, Some(_)) => (0..base.len(), base.len()..side.len()),
        _ => return None,
    };
    Some((old, added))
}

/// Whether `node` is the `name` of `self.name`.
fn of_self(node: Node, src: &str) -> bool {
    node.parent().is_some_and(|p| {
        p.kind() == "attribute"
            && p.child_by_field_name("attribute")
                .is_some_and(|n| n.id() == node.id())
            && p.child_by_field_name("object").is_some_and(|o| {
                o.kind() == "identifier" && src.get(o.byte_range()) == Some("self")
            })
    })
}

/// Whether `keyword`, a `name=value` of a call, is passed to a method of
/// `super()`.
fn to_super(keyword: Node, src: &str) -> Option<bool> {
    let call = keyword.parent()?.parent()?;
    let function = call.child_by_field_name("function")?;
    Some(words(src.get(function.byte_range())?).any(|(_, w)| w == "super"))
}

/// Whether a function stands between `node` and the nearest class around it.
fn in_function(node: Node) -> bool {
    let mut next = node.parent();
    while let Some(n) = next {
        match n.kind() {
            "class_definition" => return false,
            "function_definition" => return true,
            _ => {}
        }
        next = n.parent();
    }
    false
}

/// The class whose object `self` is, for `node`, the `name` of a `self.name`:
/// it stands in the body of a method that is a statement of a top-level class,
/// takes `self` first, never binds it again and can't be called with another
/// object, as nothing but the class has the bare function.
fn method_class<'t>(node: Node<'t>, src: &str) -> Option<Node<'t>> {
    of_self(node, src).then_some(())?;
    let mut method = node.parent()?;
    while method.kind() != "function_definition" {
        if matches!(method.kind(), "lambda" | "class_definition") {
            return None;
        }
        method = method.parent()?;
    }
    let body = method.child_by_field_name("body")?;
    (body.start_byte() <= node.start_byte()).then_some(())?;
    let mut statement = method;
    let outer = method.parent()?;
    if outer.kind() == "decorated_definition" {
        for decorator in named_children(outer) {
            (decorator.id() == method.id() || is_override(decorator, src)).then_some(())?;
        }
        statement = outer;
    }
    let class = statement
        .parent()
        .filter(|b| b.kind() == "block")?
        .parent()?;
    (class.kind() == "class_definition" && top_level(class)).then_some(())?;

    let first = named_children(method.child_by_field_name("parameters")?)
        .into_iter()
        .next()?;
    for n in descendants(method) {
        if n.kind() == "identifier" && src.get(n.byte_range())? == "self" {
            let parent = n.parent()?;
            let reads = match parent.kind() {
                "attribute" => parent.child_by_field_name("object")?.id() == n.id(),
                "argument_list" | "return_statement" => true,
                _ => n.id() == first.id(),
            };
            reads.then_some(())?;
        }
    }
    (src.get(first.byte_range())? == "self").then_some(())?;

    // `go = staticmethod(run)` in the class body, or `def go(self, f=run)`. A
    // private name (`__run`) has a second spelling there.
    let name = src.get(method.child_by_field_name("name")?.byte_range())?;
    (!name.starts_with("__") || name.ends_with("__")).then_some(())?;
    for (at, _) in words(src.get(class.byte_range())?).filter(|(_, w)| *w == name) {
        let at = class.start_byte() + at;
        let n = class.descendant_for_byte_range(at, at + name.len())?;
        let parent = n.parent()?;
        let field = match parent.kind() {
            "attribute" => parent.child_by_field_name("attribute"),
            "function_definition" => parent.child_by_field_name("name"),
            _ => None,
        };
        (is_text(n) || field.is_some_and(|f| f.id() == n.id())).then_some(())?;
    }
    Some(class)
}

/// Whether `decorator` is `typing`'s `@override`, which gives the function
/// back and keeps no other copy.
fn is_override(decorator: Node, src: &str) -> bool {
    const NAME: &str = "override";
    let is_name = |n: &Node| n.kind() == "identifier" && src.get(n.byte_range()) == Some(NAME);
    if decorator.kind() != "decorator" || !named_children(decorator).iter().all(is_name) {
        return false;
    }
    let mut root = decorator;
    while let Some(parent) = root.parent() {
        root = parent;
    }
    words(src).filter(|(_, w)| *w == NAME).all(|(at, _)| {
        let Some(node) = root.descendant_for_byte_range(at, at + NAME.len()) else {
            return false;
        };
        let parent = node.parent();
        let import = parent.and_then(|p| p.parent());
        is_text(node)
            || parent.is_some_and(|p| p.kind() == "decorator")
            || import.is_some_and(|i| {
                i.kind() == "import_from_statement"
                    && i.child_by_field_name("module_name")
                        .and_then(|m| src.get(m.byte_range()))
                        .is_some_and(|m| matches!(m, "typing" | "typing_extensions"))
            })
    })
}

/// Checks that none of `users`, the classes that use the new name, nor a class
/// that extends one, can lend a method to another object: `src` never has the
/// class itself as a value.
fn no_lender(users: Vec<Node>, root: Node, src: &str) -> Option<()> {
    if users.is_empty() {
        return Some(());
    }
    let mut names = HashSet::new();
    for user in users {
        names.insert(src.get(user.child_by_field_name("name")?.byte_range())?);
    }
    let all = classes(root);
    loop {
        let before = names.len();
        for class in &all {
            if !bases(*class, src).is_disjoint(&names) {
                // A decorator or a function around it would have the class.
                top_level(*class).then_some(())?;
                names.insert(src.get(class.child_by_field_name("name")?.byte_range())?);
            }
        }
        if names.len() == before {
            break;
        }
    }
    for (at, word) in words(src) {
        (!ANNOTATIONS.contains(&word)).then_some(())?;
        if names.contains(word) {
            let node = root.descendant_for_byte_range(at, at + word.len())?;
            let ok = is_text(node)
                || is_top_level_name(node)
                || is_base(node)
                || in_annotation(node)
                || is_callee(node);
            ok.then_some(())?;
        }
    }
    Some(())
}

/// Whether `class` is a statement of the file, without decorators.
fn top_level(class: Node) -> bool {
    class.parent().is_some_and(|p| p.kind() == "module")
}

/// Whether `node`, where the name of `class` is, can't give the class another
/// name: it is the definition's own name, an annotation, or only text.
fn no_alias(node: Node, class: Node) -> bool {
    match node.kind() {
        "comment" | "string_content" => true,
        "identifier" => {
            class
                .child_by_field_name("name")
                .is_some_and(|n| n.id() == node.id())
                || in_annotation(node)
        }
        _ => false,
    }
}

/// Whether `node` is a type in an annotation, with nothing around it there
/// that could bind it or pass it on (`x: (P := Poller)`), and not the value of
/// a `type P = Poller`.
fn in_annotation(node: Node) -> bool {
    let mut last = node;
    while let Some(parent) = last.parent() {
        match parent.kind() {
            "type" | "generic_type" | "union_type" | "type_parameter" | "subscript"
            | "binary_operator" | "list" => last = parent,
            kind => return last.kind() == "type" && kind != "type_alias_statement",
        }
    }
    false
}

/// Whether `node` is what a call calls: `type(poller)` gives its class.
fn is_callee(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        p.kind() == "call"
            && p.child_by_field_name("function")
                .is_some_and(|f| f.id() == node.id())
    })
}

/// Whether every character of `src` that is not ASCII is in a comment or in
/// the text of a string.
fn ascii_names(src: &str, tree: &Tree) -> bool {
    let root = tree.root_node();
    src.char_indices()
        .filter(|(_, c)| !c.is_ascii())
        .all(|(at, c)| {
            root.descendant_for_byte_range(at, at + c.len_utf8())
                .is_some_and(is_text)
        })
}

fn is_text(node: Node) -> bool {
    matches!(node.kind(), "comment" | "string_content")
}

/// Checks that each base of each class is a plain name, perhaps with a
/// subscript, that nothing in `src` binds but an import or a class statement of
/// the file. Any other base could be a class of the file under another name.
fn known_bases(root: Node, src: &str) -> Option<()> {
    let mut names = HashSet::new();
    for class in classes(root) {
        let Some(list) = class.child_by_field_name("superclasses") else {
            continue;
        };
        for base in named_children(list) {
            let name = match base.kind() {
                "subscript" => base.child_by_field_name("value")?,
                _ => base,
            };
            (name.kind() == "identifier").then_some(())?;
            names.insert(src.get(name.byte_range())?);
        }
    }
    for (at, word) in words(src).filter(|(_, w)| names.contains(w)) {
        let node = root.descendant_for_byte_range(at, at + word.len())?;
        let ok = is_text(node)
            || in_import(node)
            || is_top_level_name(node)
            || in_annotation(node)
            || is_base(node);
        ok.then_some(())?;
    }
    Some(())
}

fn in_import(node: Node) -> bool {
    let mut next = node.parent();
    while let Some(n) = next {
        if matches!(n.kind(), "import_statement" | "import_from_statement") {
            return true;
        }
        next = n.parent();
    }
    false
}

/// Whether `node` is the name of a class that is a statement of the file.
fn is_top_level_name(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        p.kind() == "class_definition"
            && top_level(p)
            && p.child_by_field_name("name")
                .is_some_and(|n| n.id() == node.id())
    })
}

/// Whether `node` is a base of a class: `Device` in `class A(Device)` and in
/// `class A(Device[dict])`.
fn is_base(node: Node) -> bool {
    let base = match node.parent() {
        Some(p)
            if p.kind() == "subscript"
                && p.child_by_field_name("value")
                    .is_some_and(|v| v.id() == node.id()) =>
        {
            p
        }
        _ => node,
    };
    base.parent().is_some_and(|list| {
        list.parent().is_some_and(|class| {
            class.kind() == "class_definition"
                && class
                    .child_by_field_name("superclasses")
                    .is_some_and(|s| s.id() == list.id())
        })
    })
}

/// The words of a class's list of bases.
fn bases<'s>(class: Node, src: &'s str) -> HashSet<&'s str> {
    class
        .child_by_field_name("superclasses")
        .and_then(|b| src.get(b.byte_range()))
        .map(|b| words(b).map(|(_, w)| w).collect())
        .unwrap_or_default()
}

fn classes(root: Node) -> Vec<Node> {
    let mut found = descendants(root);
    found.retain(|n| n.kind() == "class_definition");
    found
}

/// `node` and every named node in it.
fn descendants(node: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut open = vec![node];
    while let Some(n) = open.pop() {
        open.extend(named_children(n));
        found.push(n);
    }
    found
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Each word of `text` and where it starts.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    text.split_inclusive(|c| !is_word(c))
        .filter_map(move |part| {
            let start = at;
            at += part.len();
            // Without the character that ended it.
            let word = part.trim_end_matches(|c| !is_word(c));
            (!word.is_empty()).then_some((start, word))
        })
}
