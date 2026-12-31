//! A C# `using` that one side removed while the other side wrote code that
//! may need it.
//!
//! ```csharp
//! using System.IO;                       // ours removes it with `Old`
//! class C {
//!     string Old() => File.ReadAllText("a");
//!     bool New() => File.Exists("a");    // theirs adds it
//! }
//! ```
//!
//! Each side compiles and the merge doesn't. A `using` names a namespace, not
//! what it brings, so `unbound`, which looks for the names an import binds,
//! finds nothing. This looks for signs that the merge needs the `using`, and
//! then makes it a conflict: a line to keep or to drop.
//!
//! # The signs
//!
//! The merge uses a name that the side without the `using` doesn't (whatever
//! that side uses is bound without it), nothing in the file declares it, and
//!
//! - base has the name too, so it went away together with the `using`; or
//! - it is one of .NET's well-known types ([`known`]) or a method of LINQ, or
//!   the query syntax, and the `using` is for that namespace; or
//! - the `using` is an alias of that name; or
//! - the `using` is a `using static` and the name is a bare value or call, in a
//!   type that inherits nothing.
//!
//! A name counts as a type (`T x`, `[T]`), as what may be one (`T.F()`,
//! `nameof(T)`, a pattern) or as a call that may be of an extension method
//! (`x.F()`).
//!
//! # No signs
//!
//! - A type that another `using` is known for, if it is still there: had the
//!   lost namespace the same name, the side that uses it would not compile.
//! - The first part of `N.T`, when a `using` or a namespace of the file starts
//!   with `N`.
//! - The methods that every object has, and static calls (`int.Parse`).
//! - Anything, when the file's namespace is inside the one that went away, or
//!   the side without the `using` uses other well-known names of it.
//! - Any other name that is new to the file, next to a namespace this knows
//!   nothing about. It may come from there, but hardly ever does: in 3,990
//!   clean merges of five public C# projects a conflict for each such name
//!   gave 234 more conflicts, and people had kept the `using` in one.
//!
//! # What it doesn't see
//!
//! Extension methods that no name shows (`await`, `foreach`, deconstruction,
//! collection initializers) or that are passed without a call; a name that both
//! sides use but mean differently; code in the branches of an `#if` that the
//! grammar keeps as text; and other files, which need a removed `global using`.

use super::whole_conflict;
use crate::line;
use crate::parse::{parse_with_tree, Parsed};
use crate::Language;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// What is wrong with a clean merge that lost a `using`.
pub(super) enum Lost {
    /// The merge with each lost `using` in a conflict, and how many blocks.
    Conflict(String, usize),
    /// There is no safe place for the block: the whole file must conflict.
    Unplaced,
}

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`) lacks
/// a `using` that one side removed and the other side's code may need.
pub(super) fn check(
    lang: Language,
    texts: [&str; 3],
    parses: [&Parsed; 3],
    merged: &str,
    opts: &line::MergeOptions,
) -> Option<Lost> {
    if lang.name() != "csharp" {
        return None;
    }
    let roots = parses.map(|p| p.tree.root_node());
    let had = directives(roots[0], texts[0]);
    if had.is_empty() {
        return None;
    }
    let [ours, theirs] = [1, 2].map(|v| directives(roots[v], texts[v]));
    let gone = |from: &[Using], to: &[Using]| -> Vec<Using> {
        let there = |all: &[Using], u: &Using| all.iter().any(|x| x.what == u.what);
        let lost = from.iter().filter(|u| there(&had, u) && !there(to, u));
        lost.cloned().collect()
    };
    // What each side removed, as the other side has it.
    let removed = [gone(&theirs, &ours), gone(&ours, &theirs)];
    if removed.iter().all(Vec::is_empty) {
        return None;
    }
    let parsed = parse_with_tree(lang, merged).ok()?;
    let root = parsed.tree.root_node();
    let left = directives(root, merged);
    let names = Names::read(root, merged);
    let before = Names::read(roots[0], texts[0]);
    // (offset in `merged`, whether ours removed it, the lines)
    let mut blocks: Vec<(usize, bool, String)> = Vec::new();
    for (side, removed) in removed.iter().enumerate() {
        if removed.is_empty() {
            continue;
        }
        let without = Names::read(roots[side + 1], texts[side + 1]);
        let (kept, kept_text) = match side {
            0 => (&theirs, texts[2]),
            _ => (&ours, texts[1]),
        };
        for u in removed {
            if left.iter().any(|x| x.what == u.what)
                || !names.may_need(u, &before, &without, [&left, kept.as_slice()])
            {
                continue;
            }
            let Some((at, line)) = place(u, (kept, kept_text), (&left, merged)) else {
                return Some(Lost::Unplaced);
            };
            match blocks.last_mut() {
                Some((last, by_ours, lines)) if *last == at && *by_ours == (side == 0) => {
                    lines.push_str(line);
                }
                _ => blocks.push((at, side == 0, line.to_owned())),
            }
        }
    }
    if blocks.is_empty() {
        return None;
    }
    blocks.sort_by_key(|(at, ..)| *at);
    let mut text = String::with_capacity(merged.len() + 256 * blocks.len());
    let mut from = 0;
    for (at, by_ours, lines) in &blocks {
        text.push_str(&merged[from..*at]);
        from = *at;
        let (ours, theirs) = match by_ours {
            true => ("", lines.as_str()),
            false => (lines.as_str(), ""),
        };
        whole_conflict(&mut text, opts, lines, ours, theirs);
    }
    text.push_str(&merged[from..]);
    Some(Lost::Conflict(text, blocks.len()))
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum What {
    Namespace(String),
    Static(String),
    /// The alias and what it stands for.
    Alias(String, String),
}

#[derive(Clone)]
struct Using {
    what: What,
    /// It stands inside a namespace, where it goes before those outside.
    inner: bool,
    span: Range<usize>,
}

/// The `using` directives of a file, in order. `global` makes no difference
/// to the file itself.
fn directives(root: Node, src: &str) -> Vec<Using> {
    let mut out = Vec::new();
    let mut stack = vec![(root, false)];
    while let Some((node, inner)) = stack.pop() {
        match node.kind() {
            "using_directive" => out.extend(directive(node, src, inner)),
            "compilation_unit" => push_children(node, &mut stack, |_| Some(false)),
            "namespace_declaration" | "file_scoped_namespace_declaration" | "declaration_list" => {
                push_children(node, &mut stack, |_| Some(true));
            }
            _ => {}
        }
    }
    out
}

fn directive(node: Node, src: &str, inner: bool) -> Option<Using> {
    let mut cursor = node.walk();
    let is_static = node.children(&mut cursor).any(|c| c.kind() == "static");
    let name = node.child_by_field_name("name");
    let target = node
        .named_children(&mut node.walk())
        .filter(|c| Some(*c) != name && c.kind() != "comment")
        .last()?;
    let target: String = text(target, src).split_whitespace().collect();
    let what = match name {
        Some(name) => What::Alias(text(name, src).to_owned(), target),
        None if is_static => What::Static(target),
        None => What::Namespace(target),
    };
    Some(Using {
        what,
        inner,
        span: node.byte_range(),
    })
}

/// Push the children of `node` that get a value, the first on top.
fn push_children<'t, T>(
    node: Node<'t>,
    stack: &mut Vec<(Node<'t>, T)>,
    mut with: impl FnMut(Node<'t>) -> Option<T>,
) {
    let from = stack.len();
    let mut cursor = node.walk();
    stack.extend(
        node.children(&mut cursor)
            .filter_map(|c| with(c).map(|t| (c, t))),
    );
    stack[from..].reverse();
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or("")
}

/// The whole lines of `span`, if nothing but a line comment shares them.
fn own_lines(src: &str, span: &Range<usize>) -> Option<Range<usize>> {
    let start = src[..span.start].rfind('\n').map_or(0, |i| i + 1);
    let end = src[span.end..]
        .find('\n')
        .map_or(src.len(), |i| span.end + i + 1);
    let before = src[start..span.start].trim_start_matches('\u{feff}').trim();
    let after = src[span.end..end].trim();
    (before.is_empty() && (after.is_empty() || after.starts_with("//"))).then_some(start..end)
}

/// Where in the merge the lines of `u` belong, and those lines: after the
/// `using` before it, or before the one after it, or behind the same text.
fn place<'a>(
    u: &Using,
    (kept, kept_text): (&[Using], &'a str),
    (left, merged): (&[Using], &str),
) -> Option<(usize, &'a str)> {
    let lines = own_lines(kept_text, &u.span)?;
    let line = &kept_text[lines.clone()];
    // In a branch of an `#if` a block could end up in another one.
    let branches = |text: &str| {
        text.lines().any(|l| {
            let l = l.trim_start().strip_prefix('#');
            l.is_some_and(|l| l.trim_start().starts_with("if"))
        })
    };
    if branches(&kept_text[..lines.start]) || !line.ends_with('\n') || line.starts_with('\u{feff}')
    {
        return None;
    }
    let i = kept.iter().position(|x| x.span == u.span)?;
    let same = |k: &Using| {
        let mut all = left.iter().filter(|x| x.what == k.what);
        // Twice in the merge: which one is meant isn't known.
        let one = all.next().filter(|_| all.next().is_none())?;
        (one.inner == u.inner && k.inner == u.inner).then_some(one)
    };
    let at = if let Some(k) = kept[..i].iter().rev().find_map(same) {
        let lines = own_lines(merged, &k.span)?;
        merged[..lines.end].ends_with('\n').then_some(lines.end)?
    } else if let Some(k) = kept[i + 1..].iter().find_map(same) {
        own_lines(merged, &k.span)?.start
    } else {
        // The last `using`: behind what stood before it.
        let first = kept.iter().find(|k| k.inner == u.inner)?;
        let head = &kept_text[..own_lines(kept_text, &first.span)?.start];
        merged.starts_with(head).then_some(head.len())?
    };
    let bom = at == 0 && merged.starts_with('\u{feff}');
    (!bom && !branches(&merged[..at])).then_some((at, line))
}

/// What a name stands for where it is used.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// A type.
    Type,
    /// The name of an attribute, with or without `Attribute`.
    Attribute,
    /// `T` in `T.F`, `nameof(T)` or a pattern: a type or a value.
    Either,
    /// The first part of a longer name: a namespace, a type or, in code, a
    /// value.
    TypeRoot,
    /// A value.
    Value,
    /// The function of a call: `F()`.
    Called,
    /// Not a name from outside: a label, or a member of something named.
    No,
    /// A direct part of `{ F = 1 }`.
    Initializer,
}

#[derive(Clone)]
struct Frame {
    role: Role,
    /// Where members and nested types of the types around are seen.
    ty: Range<usize>,
    /// Where locals are seen.
    local: Range<usize>,
    /// A type around has members that the file may not show.
    open: bool,
    /// The declaration of a field, not of a local.
    field: bool,
}

/// A use of a name that nothing in the file declares where it stands.
struct Use<'a> {
    name: &'a str,
    /// The number of type arguments.
    arity: usize,
    role: Role,
    at: usize,
    open: bool,
}

struct Call<'a> {
    name: &'a str,
    /// The name before the dot, as an index into the uses, if it is one name.
    receiver: Option<usize>,
}

/// The names one version of a file uses, and doesn't declare.
#[derive(Default)]
struct Names<'a> {
    uses: Vec<Use<'a>>,
    calls: Vec<Call<'a>>,
    query: bool,
    /// Where each type and value of the file can be seen.
    types: HashMap<(&'a str, usize), Vec<Range<usize>>>,
    values: HashMap<&'a str, Vec<Range<usize>>>,
    /// The names of all methods.
    methods: HashSet<&'a str>,
    /// Every namespace around code, `None` for code outside of all.
    around: HashSet<Option<String>>,
}

impl<'a> Names<'a> {
    fn read(root: Node, src: &'a str) -> Self {
        let mut out = Self::default();
        let all = root.byte_range();
        let frame = Frame {
            role: Role::No,
            ty: all.clone(),
            local: all,
            open: false,
            field: false,
        };
        let mut stack = vec![(root, frame)];
        while let Some((node, frame)) = stack.pop() {
            out.enter(node, src, frame, &mut stack);
        }
        out.spaces(root, src);
        out
    }

    fn enter<'t>(
        &mut self,
        node: Node<'t>,
        src: &'a str,
        frame: Frame,
        stack: &mut Vec<(Node<'t>, Frame)>,
    ) {
        let kind = node.kind();
        let mut inside = frame.clone();
        let name = node.child_by_field_name("name");
        match kind {
            "using_directive" | "extern_alias_directive" | "comment" => {
                if let Some(name) = name {
                    let alias = (text(name, src), 0);
                    let at = self.types.entry(alias).or_default();
                    at.push(0..src.len());
                }
                return;
            }
            "identifier" => return self.add(node, src, 0, &frame),
            "generic_name" => {
                let args = node
                    .named_children(&mut node.walk())
                    .find(|c| c.kind() == "type_argument_list");
                let arity = args.map_or(0, |a| {
                    let mut cursor = a.walk();
                    let commas = a.children(&mut cursor).filter(|c| c.kind() == ",");
                    commas.count() + 1
                });
                if let Some(id) = node.named_child(0) {
                    self.add(id, src, arity, &frame);
                }
                inside.role = Role::Type;
                stack.extend(args.map(|a| (a, inside)));
                return;
            }
            "namespace_declaration" => inside.ty = node.byte_range(),
            "class_declaration"
            | "struct_declaration"
            | "record_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "union_declaration" => {
                let children = |kind| node.children(&mut node.walk()).any(|c| c.kind() == kind);
                let partial = node
                    .children(&mut node.walk())
                    .any(|c| c.kind() == "modifier" && text(c, src) == "partial");
                inside.open |= partial || (kind != "enum_declaration" && children("base_list"));
                inside.ty = node.byte_range();
                inside.local = node.byte_range();
                self.declare_type(node, src, &frame);
            }
            "delegate_declaration" => {
                inside.local = node.byte_range();
                self.declare_type(node, src, &frame);
            }
            "method_declaration"
            | "local_function_statement"
            | "constructor_declaration"
            | "destructor_declaration"
            | "operator_declaration"
            | "conversion_operator_declaration"
            | "indexer_declaration"
            | "property_declaration"
            | "event_declaration"
            | "accessor_declaration"
            | "lambda_expression"
            | "anonymous_method_expression" => {
                inside.local = node.byte_range();
                inside.field = false;
                let seen = match kind {
                    "local_function_statement" => Some(&frame.local),
                    "method_declaration" | "property_declaration" | "event_declaration" => {
                        Some(&frame.ty)
                    }
                    _ => None,
                };
                if let (Some(name), Some(seen)) = (name, seen) {
                    let name = text(name, src);
                    self.values.entry(name).or_default().push(seen.clone());
                    if matches!(kind, "method_declaration" | "local_function_statement") {
                        self.methods.insert(name);
                    }
                }
            }
            "field_declaration" | "event_field_declaration" => inside.field = true,
            "type_parameter" => {
                if let Some(name) = name {
                    let at = self.types.entry((text(name, src), 0)).or_default();
                    at.push(frame.local.clone());
                }
            }
            "implicit_parameter" => {
                if let Some(name) = text(node, src).split_whitespace().last() {
                    let at = self.values.entry(name).or_default();
                    at.push(frame.local.clone());
                }
                return;
            }
            "member_access_expression" | "member_binding_expression" => {
                return self.member(node, None, src, &frame, stack);
            }
            "invocation_expression" => {
                let args = node.child_by_field_name("arguments");
                let function = node.child_by_field_name("function");
                let of_name = function.is_some_and(|f| text(f, src) == "nameof");
                if let Some(args) = args {
                    inside.role = if of_name { Role::Either } else { Role::Value };
                    stack.push((args, inside.clone()));
                }
                match function {
                    Some(f)
                        if matches!(
                            f.kind(),
                            "member_access_expression" | "member_binding_expression"
                        ) =>
                    {
                        self.member(f, Some(args), src, &frame, stack);
                    }
                    Some(f) if !of_name => {
                        inside.role = Role::Called;
                        stack.push((f, inside));
                    }
                    _ => {}
                }
                return;
            }
            "qualified_name" => {
                if let Some(q) = node.child_by_field_name("qualifier") {
                    inside.role = Role::TypeRoot;
                    stack.push((q, inside.clone()));
                }
                inside.role = Role::No;
                stack.extend(name.map(|n| (n, inside)));
                return;
            }
            "alias_qualified_name" => {
                let alias = node.child_by_field_name("alias");
                if let Some(alias) = alias.filter(|a| text(*a, src) != "global") {
                    inside.role = Role::Type;
                    self.add(alias, src, 0, &inside);
                }
                inside.role = Role::No;
                stack.extend(name.map(|n| (n, inside)));
                return;
            }
            "query_expression" => self.query = true,
            _ => {}
        }
        // A name declared by any other node is a local, a field, a parameter
        // or an enum member.
        let declares = !matches!(
            kind,
            "class_declaration"
                | "struct_declaration"
                | "record_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "union_declaration"
                | "delegate_declaration"
                | "method_declaration"
                | "local_function_statement"
                | "constructor_declaration"
                | "destructor_declaration"
                | "property_declaration"
                | "event_declaration"
                | "accessor_declaration"
                | "type_parameter"
                | "argument"
                | "attribute"
                | "attribute_argument"
                | "namespace_declaration"
                | "file_scoped_namespace_declaration"
                | "tuple_element"
                | "ignored_directive"
        );
        let seen = match kind {
            "enum_member_declaration" => &frame.ty,
            "variable_declarator" if frame.field => &frame.ty,
            // A primary constructor's are seen in the type, whose frame
            // has one range for both.
            _ => &frame.local,
        };
        if kind == "variable_declarator" {
            inside.field = false;
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        for (i, &child) in children.iter().enumerate() {
            let field = node.field_name_for_child(i as u32);
            let is_name = child.kind() == "identifier";
            if field == Some("name") && kind != "attribute" {
                if declares && is_name {
                    let at = self.values.entry(text(child, src)).or_default();
                    at.push(seen.clone());
                }
                continue;
            }
            if kind == "foreach_statement" && field == Some("left") && is_name {
                let at = self.values.entry(text(child, src)).or_default();
                at.push(seen.clone());
                continue;
            }
            let next = children.get(i + 1).map(|c| c.kind());
            inside.role = match (kind, field) {
                ("attribute", Some("name")) => Role::Attribute,
                ("initializer_expression", _) => Role::Initializer,
                ("assignment_expression", Some("left")) if frame.role == Role::Initializer => {
                    Role::No
                }
                ("with_initializer" | "anonymous_object_creation_expression", _)
                    if next == Some("=") =>
                {
                    Role::No
                }
                ("subpattern", _) if next == Some(":") => Role::No,
                (
                    "break_statement"
                    | "continue_statement"
                    | "goto_statement"
                    | "labeled_statement"
                    | "type_parameter_constraints_clause"
                    | "calling_convention",
                    _,
                ) if is_name => Role::No,
                ("preproc_if" | "preproc_elif", Some("condition")) => continue,
                (_, Some("type" | "returns" | "cases")) => Role::Type,
                ("as_expression" | "is_expression", Some("right")) => Role::Type,
                (
                    "base_list"
                    | "type_argument_list"
                    | "union_case_list"
                    | "explicit_interface_specifier"
                    | "catch_declaration"
                    | "type_parameter_constraint",
                    _,
                ) => Role::Type,
                (
                    "constant_pattern"
                    | "subpattern"
                    | "or_pattern"
                    | "and_pattern"
                    | "negated_pattern"
                    | "parenthesized_pattern",
                    _,
                ) => Role::Either,
                ("argument_list" | "argument", _) if frame.role == Role::Either => Role::Either,
                _ => Role::Value,
            };
            stack.push((child, inside.clone()));
        }
    }

    fn declare_type(&mut self, node: Node, src: &'a str, frame: &Frame) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let params = node
            .named_children(&mut node.walk())
            .find(|c| c.kind() == "type_parameter_list");
        let arity = params.map_or(0, |p| {
            let mut cursor = p.walk();
            p.named_children(&mut cursor)
                .filter(|c| c.kind() == "type_parameter")
                .count()
        });
        let at = self.types.entry((text(name, src), arity)).or_default();
        at.push(frame.ty.clone());
    }

    /// `x.F`, or `.F` after a `?`. `call` holds the arguments of a call.
    fn member<'t>(
        &mut self,
        node: Node<'t>,
        call: Option<Option<Node<'t>>>,
        src: &'a str,
        frame: &Frame,
        stack: &mut Vec<(Node<'t>, Frame)>,
    ) {
        let mut inside = frame.clone();
        let of = node.child_by_field_name("expression");
        let mut receiver = None;
        if let Some(of) = of {
            inside.role = Role::Either;
            if matches!(of.kind(), "identifier" | "generic_name") {
                receiver = Some(self.uses.len());
                self.enter(of, src, inside.clone(), stack);
                // A word of the language is no use.
                receiver = receiver.filter(|r| *r < self.uses.len());
            } else {
                stack.push((of, inside.clone()));
            }
        }
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        inside.role = Role::No;
        stack.push((name, inside));
        let Some(args) = call else {
            return;
        };
        let id = match name.kind() {
            "generic_name" => name.named_child(0).unwrap_or(name),
            _ => name,
        };
        let called = text(id, src);
        let args = args.map_or(0, |a| {
            let mut cursor = a.walk();
            a.named_children(&mut cursor)
                .filter(|c| c.kind() == "argument")
                .count()
        });
        // An instance method that fits goes before every extension method.
        let on_object = matches!(
            (called, args),
            ("ToString" | "GetHashCode" | "GetType", 0) | ("Equals", 1)
        );
        let no_extension =
            of.is_some_and(|of| of.kind() == "predefined_type" || text(of, src) == "base");
        if !on_object && !no_extension {
            self.calls.push(Call {
                name: called,
                receiver,
            });
        }
    }

    fn add(&mut self, id: Node, src: &'a str, arity: usize, frame: &Frame) {
        let name = text(id, src);
        let word = matches!(
            name,
            "" | "_" | "var" | "dynamic" | "nint" | "nuint" | "notnull" | "unmanaged"
        ) || (frame.role != Role::Type
            && matches!(name, "value" | "field" | "args" | "this" | "base"));
        if word || matches!(frame.role, Role::No) {
            return;
        }
        self.uses.push(Use {
            name: name.strip_prefix('@').unwrap_or(name),
            arity,
            role: frame.role,
            at: id.start_byte(),
            open: frame.open,
        });
    }

    fn spaces(&mut self, root: Node, src: &str) {
        let mut stack = vec![(root, None::<String>)];
        while let Some((node, space)) = stack.pop() {
            // A namespace for the rest of the file.
            let mut now = space.clone();
            let mut cursor = node.walk();
            for c in node.named_children(&mut cursor) {
                let named = || {
                    let name: String = c
                        .child_by_field_name("name")
                        .map_or("", |n| text(n, src))
                        .split_whitespace()
                        .collect();
                    match &space {
                        Some(outer) => format!("{outer}.{name}"),
                        None => name,
                    }
                };
                match c.kind() {
                    "using_directive" | "extern_alias_directive" | "comment" => {}
                    k if k.starts_with("preproc") => {}
                    "file_scoped_namespace_declaration" => {
                        now = Some(named());
                        stack.push((c, now.clone()));
                    }
                    "namespace_declaration" => {
                        if let Some(body) = c.child_by_field_name("body") {
                            stack.push((body, Some(named())));
                        }
                    }
                    _ if c.kind() == "identifier" || c.kind() == "qualified_name" => {}
                    _ => {
                        self.around.insert(now.clone());
                    }
                }
            }
        }
    }

    /// Whether the file declares what `u` names, where it can be seen.
    fn declares(&self, u: &Use) -> bool {
        let seen = |all: Option<&Vec<Range<usize>>>| {
            all.is_some_and(|all| all.iter().any(|r| r.contains(&u.at)))
        };
        let long = || format!("{}Attribute", u.name);
        seen(self.types.get(&(u.name, u.arity)))
            || (u.role == Role::Attribute && seen(self.types.get(&(long().as_str(), u.arity))))
            || (matches!(
                u.role,
                Role::Either | Role::Value | Role::Called | Role::Initializer
            ) && seen(self.values.get(u.name)))
    }

    /// The uses that may name something from a `using`, by what they name.
    /// With `values`, also those that can't name a type.
    fn outside(&self, values: bool) -> impl Iterator<Item = (&Use<'a>, (&'a str, usize))> {
        self.uses.iter().filter_map(move |u| {
            let value = matches!(u.role, Role::Value | Role::Called | Role::Initializer);
            if (value && !values) || self.declares(u) {
                return None;
            }
            // `[T]` and `TAttribute` are one name.
            let name = match u.role {
                Role::Attribute => u.name.strip_suffix("Attribute").unwrap_or(u.name),
                _ => u.name,
            };
            // The type arguments of a call can be left out.
            let arity = if u.role == Role::Called { 0 } else { u.arity };
            Some((u, (name, arity)))
        })
    }

    /// Whether this, the merge, uses something that `lost` likely brought:
    /// see the module's docs. `base` and `without` (the side that removed it)
    /// are the versions with and without it, `usings` the merge's and those of
    /// the side that kept it.
    fn may_need(
        &self,
        lost: &Using,
        base: &Names<'a>,
        without: &Names<'a>,
        usings: [&[Using]; 2],
    ) -> bool {
        let space = match &lost.what {
            What::Alias(alias, _) => {
                let alias = alias.strip_prefix('@').unwrap_or(alias);
                let uses = |n: &Names<'a>| n.outside(true).any(|(u, _)| u.name == alias);
                return uses(self) && !uses(without);
            }
            What::Static(_) => None,
            What::Namespace(name) => Some(name.as_str()),
        };
        if let Some(space) = space {
            let inside = |around: &Option<String>| {
                let rest = around.as_deref().and_then(|s| s.strip_prefix(space));
                rest.is_some_and(|r| r.is_empty() || r.starts_with('.'))
            };
            // The names it is known for are there without it: the project
            // has a `global using`.
            let global = without
                .outside(false)
                .any(|(_, (name, arity))| known(space, name, arity))
                || space == LINQ
                    && (without.query || without.calls.iter().any(|c| linq(c.name) == Some(true)));
            if global || self.around.iter().all(inside) {
                return false;
            }
            // `select` calls an extension method.
            if space == LINQ && self.query {
                return true;
            }
        }
        // The namespaces that the merge and the side which uses the name both
        // have. One inside a namespace goes before one outside.
        let there = |all: &[Using], what: &What| {
            let mut same = all.iter().filter(|u| u.what == *what);
            same.any(|u| u.inner || !lost.inner)
        };
        let still: Vec<&str> = usings[0]
            .iter()
            .filter(|u| usings.iter().all(|all| there(all, &u.what)))
            .filter_map(|u| match &u.what {
                What::Namespace(n) => Some(n.as_str()),
                _ => None,
            })
            .collect();
        let bound = |name: &str, arity: usize| still.iter().any(|n| known(n, name, arity));
        let first = |n: &str| n.split(['.', '<']).next().unwrap_or("").to_owned();
        let mut roots: HashSet<String> = self.around.iter().flatten().map(|s| first(s)).collect();
        for u in usings.into_iter().flatten().chain([lost]) {
            let (What::Namespace(n) | What::Static(n) | What::Alias(_, n)) = &u.what;
            roots.insert(first(n));
        }
        let is_static = space.is_none();
        let keys = |n: &Names<'a>| n.outside(is_static).map(|(_, key)| key).collect();
        let (had, has): (HashSet<_>, HashSet<_>) = (keys(base), keys(without));
        let mut new = self.outside(is_static).filter(|(u, key)| {
            let root = matches!(u.role, Role::Either | Role::TypeRoot) && roots.contains(u.name);
            !has.contains(key) && !root && !bound(key.0, key.1)
        });
        if new.any(|(u, key)| {
            let value = matches!(u.role, Role::Value | Role::Called | Role::Initializer);
            had.contains(&key)
                || match space {
                    Some(space) => known(space, key.0, key.1),
                    // Nothing else gives a type without a base a bare name.
                    None => value && !u.open,
                }
        }) {
            return true;
        }
        let any_static = usings
            .iter()
            .any(|all| all.iter().any(|u| matches!(u.what, What::Static(_))));
        // `T.F()` calls no extension method. What the file doesn't declare is
        // a type, unless it can be inherited.
        let on_type = |r: usize| {
            let u = &self.uses[r];
            let is_type = !u.open && !any_static && !is_static;
            !self.declares(u) && (is_type || bound(u.name, u.arity))
        };
        let calls = |n: &Names<'a>| n.calls.iter().map(|c| c.name).collect();
        let (had, has): (HashSet<_>, HashSet<_>) = (calls(base), calls(without));
        self.calls.iter().any(|c| {
            let in_linq = linq(c.name).is_some();
            let likely = match space {
                Some(LINQ) if in_linq => true,
                _ => had.contains(c.name) && !(in_linq && still.contains(&LINQ)),
            };
            likely
                && !has.contains(c.name)
                && !self.methods.contains(c.name)
                && !c.receiver.is_some_and(on_type)
        })
    }
}

const LINQ: &str = "System.Linq";

/// Whether this is the name of an extension method of `System.Linq`; `false`
/// if common types have a method of that name too.
fn linq(name: &str) -> Option<bool> {
    match name {
        "Aggregate" | "All" | "Any" | "Cast" | "DefaultIfEmpty" | "Distinct" | "First"
        | "FirstOrDefault" | "GroupBy" | "LastOrDefault" | "OfType" | "OrderBy"
        | "OrderByDescending" | "Select" | "SelectMany" | "SequenceEqual" | "SingleOrDefault"
        | "Skip" | "SkipWhile" | "Take" | "TakeWhile" | "ThenBy" | "ThenByDescending"
        | "ToDictionary" | "ToList" | "ToLookup" | "Where" | "Zip" => Some(true),
        "Average" | "Concat" | "Count" | "Except" | "Intersect" | "Last" | "Max" | "Min"
        | "Single" | "Sum" | "ToArray" | "Union" => Some(false),
        _ => None,
    }
}

/// Whether .NET's namespace `space` has a type of this name, in every version.
/// Only the types that most code uses: a missing one proves nothing.
fn known(space: &str, name: &str, arity: usize) -> bool {
    let names: &[&str] = match (space, arity) {
        ("System", 0) => &[
            "Action",
            "Activator",
            "AppDomain",
            "ArgumentException",
            "ArgumentNullException",
            "ArgumentOutOfRangeException",
            "Array",
            "Attribute",
            "BitConverter",
            "Boolean",
            "Buffer",
            "Byte",
            "Char",
            "Console",
            "Convert",
            "DateTime",
            "DateTimeKind",
            "DateTimeOffset",
            "DayOfWeek",
            "Decimal",
            "Delegate",
            "Double",
            "Enum",
            "Environment",
            "EventArgs",
            "EventHandler",
            "Exception",
            "FormatException",
            "GC",
            "Guid",
            "IAsyncResult",
            "IComparable",
            "IDisposable",
            "IFormatProvider",
            "IFormattable",
            "IServiceProvider",
            "IndexOutOfRangeException",
            "Int16",
            "Int32",
            "Int64",
            "IntPtr",
            "InvalidCastException",
            "InvalidOperationException",
            "Math",
            "NotImplementedException",
            "NotSupportedException",
            "NullReferenceException",
            "Object",
            "ObjectDisposedException",
            "Obsolete",
            "ObsoleteAttribute",
            "OperationCanceledException",
            "OverflowException",
            "Random",
            "Single",
            "String",
            "StringComparer",
            "StringComparison",
            "TimeSpan",
            "TimeZoneInfo",
            "TimeoutException",
            "Tuple",
            "Type",
            "UInt16",
            "UInt32",
            "UInt64",
            "UnauthorizedAccessException",
            "Uri",
            "Version",
        ],
        ("System", 1) => &[
            "Action",
            "Comparison",
            "EventHandler",
            "Func",
            "IComparable",
            "IEquatable",
            "IObservable",
            "IObserver",
            "IProgress",
            "Lazy",
            "Nullable",
            "Predicate",
        ],
        ("System", 2..=16) => &["Action", "Func"],
        ("System.IO", 0) => &[
            "BinaryReader",
            "BinaryWriter",
            "Directory",
            "DirectoryInfo",
            "DirectoryNotFoundException",
            "File",
            "FileAccess",
            "FileInfo",
            "FileMode",
            "FileNotFoundException",
            "FileShare",
            "FileStream",
            "FileSystemWatcher",
            "IOException",
            "MemoryStream",
            "Path",
            "SearchOption",
            "Stream",
            "StreamReader",
            "StreamWriter",
            "StringReader",
            "StringWriter",
            "TextReader",
            "TextWriter",
        ],
        ("System.Collections", 0) => &[
            "ArrayList",
            "BitArray",
            "Hashtable",
            "ICollection",
            "IDictionary",
            "IEnumerable",
            "IEnumerator",
            "IList",
        ],
        ("System.Collections.Generic", 1) => &[
            "Comparer",
            "EqualityComparer",
            "HashSet",
            "ICollection",
            "IComparer",
            "IEnumerable",
            "IEnumerator",
            "IEqualityComparer",
            "IList",
            "IReadOnlyCollection",
            "IReadOnlyList",
            "ISet",
            "LinkedList",
            "LinkedListNode",
            "List",
            "Queue",
            "SortedSet",
            "Stack",
        ],
        ("System.Collections.Generic", 2) => &[
            "Dictionary",
            "IDictionary",
            "IReadOnlyDictionary",
            "KeyValuePair",
            "SortedDictionary",
            "SortedList",
        ],
        ("System.Collections.Concurrent", 1) => &[
            "BlockingCollection",
            "ConcurrentBag",
            "ConcurrentQueue",
            "ConcurrentStack",
        ],
        ("System.Collections.Concurrent", 2) => &["ConcurrentDictionary"],
        ("System.Diagnostics", 0) => &[
            "Debug",
            "Debugger",
            "DebuggerDisplay",
            "Process",
            "ProcessStartInfo",
            "Stopwatch",
            "Trace",
        ],
        ("System.Globalization", 0) => &[
            "CultureInfo",
            "DateTimeFormatInfo",
            "DateTimeStyles",
            "NumberFormatInfo",
            "NumberStyles",
        ],
        ("System.Net", 0) => &[
            "Dns",
            "HttpStatusCode",
            "IPAddress",
            "IPEndPoint",
            "WebClient",
            "WebUtility",
        ],
        ("System.Net.Http", 0) => &[
            "HttpClient",
            "HttpClientHandler",
            "HttpContent",
            "HttpMethod",
            "HttpRequestException",
            "HttpRequestMessage",
            "HttpResponseMessage",
            "StringContent",
        ],
        ("System.Reflection", 0) => &[
            "Assembly",
            "BindingFlags",
            "FieldInfo",
            "MemberInfo",
            "MethodInfo",
            "ParameterInfo",
            "PropertyInfo",
        ],
        ("System.Runtime.CompilerServices", 0) => &[
            "CallerFilePath",
            "CallerLineNumber",
            "CallerMemberName",
            "InternalsVisibleTo",
            "MethodImpl",
            "MethodImplOptions",
            "RuntimeHelpers",
        ],
        ("System.Runtime.InteropServices", 0) => &[
            "COMException",
            "DllImport",
            "GCHandle",
            "LayoutKind",
            "Marshal",
            "MarshalAs",
            "StructLayout",
            "UnmanagedType",
        ],
        ("System.Text", 0) => &["Encoding", "StringBuilder", "UTF8Encoding"],
        ("System.Text.RegularExpressions", 0) => &["Regex", "RegexOptions"],
        ("System.Threading", 0) => &[
            "CancellationToken",
            "CancellationTokenSource",
            "Interlocked",
            "ManualResetEvent",
            "ManualResetEventSlim",
            "Monitor",
            "Mutex",
            "SemaphoreSlim",
            "SynchronizationContext",
            "Thread",
            "ThreadPool",
        ],
        ("System.Threading.Tasks", 0) => &["Parallel", "Task", "TaskScheduler"],
        ("System.Threading.Tasks", 1) => &["Task", "TaskCompletionSource"],
        _ => return false,
    };
    names.contains(&name)
}
