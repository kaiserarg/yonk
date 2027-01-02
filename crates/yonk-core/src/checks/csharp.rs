//! What the general checks may say about C#: only what the merge's own files
//! prove. They compare names, and C# has overloads, partial types, extension
//! methods and names that come from files nobody imports, so each asks this
//! module first. When in doubt it says no: a missed break is better here than
//! a false alarm.
//!
//! # What is reported
//!
//! - **A removed member that is still used** ([`lost_uses`]): a call
//!   `F(..)`, `this.F(..)`, `C.F(..)`, `new C(..).F(..)` or `x.F(..)`, and a
//!   read `this.P`, `C.P` or `x.P` of a property, field or event. The version
//!   that defines the member must bind the use to it, and no version without
//!   it may have the name at all: one that does gets it from somewhere else.
//! - **A changed number of arguments** ([`arity_mismatches`]): the same calls,
//!   and `new C(..)`, against all overloads of the type.
//! - **The same definition added twice** ([`added_twice`]): a type, or a
//!   member with the same parameter types, in one file.
//! - **Both sides edited one definition** ([`one_definition`]).
//!
//! # When a type is known
//!
//! Members may come from elsewhere, so a type counts only if it is declared
//! once in the merge, is not `partial`, has no base type or interface, and its
//! file has no `#if`. The name `C` in a file means such a type only if the
//! file can see no other `C` first: both are in one namespace, and in one file
//! or directory; and the types around the use are known too, as they could
//! inherit a nested `C`. Any other namespace may hold a `C` of its own outside
//! the merge. A variable counts if everything the file declares with its name
//! has that one type.
//!
//! An extension method outside the merge could take a call on a value that no
//! instance method fits, so there each argument must be seen to fit its
//! parameter's type (a literal, `new T(..)` or a variable of the same type).
//!
//! # Switched off for C#
//!
//! - A removed type that is still used: `using`, `global using` in any file
//!   and the SDK's implicit usings can all bring another type of the name. Only
//!   a renamed one is reported, by [`super::renamed_type_csharp`].
//! - A removed member used in any other way: a bare name that isn't called,
//!   `nameof(F)`, `a?.F()`, `a.b.F()`, `F<T>()`, object initializers and
//!   patterns, attributes, `base.F()`, an override of a removed method.
//! - A removed `using`: it names no type, so nothing shows what it brought.
//! - Calls with named arguments, and target-typed `new(..)`.
//! - Definitions added twice in a file with `#if`, of `partial` types and
//!   methods, of operators, and of the same generic method with a nullable
//!   parameter (`T?` differs by its constraint). Directive lines, namespaces,
//!   top-level statements and assembly attributes are no definitions.
//! - Edits by both sides of anything with an `#if` in it, and of an overload
//!   that can't be paired by its parameter types.
//!
//! One risk is left: a bare call of a deleted method, written by the side that
//! kept it, would still compile if a `global using static` outside the merge
//! brought a method of the same name.

use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use crate::parse::named_children;
use crate::{Entity, Language};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Whether `lang` is C#, which has no constant: its pack may be left out.
pub(super) fn is_csharp(lang: Language) -> bool {
    lang.name() == "csharp"
}

/// What one version of one file declares and uses.
#[derive(Default)]
pub(super) struct File<'a> {
    /// It has an `#if`, whose branches the tree does not tell apart, or a
    /// syntax error: nothing in it is known.
    dark: bool,
    types: Vec<Type<'a>>,
    /// The types by simple name.
    by_name: HashMap<&'a str, Vec<usize>>,
    /// Every name a member of any type or a local function has.
    declared: HashSet<&'a str>,
    /// The names of extension methods, and of the members of `extension`
    /// blocks.
    extensions: HashSet<&'a str>,
    /// Variables and what can be read like one, or called by a bare name.
    bindings: HashMap<&'a str, Vec<Binding<'a>>>,
    /// Type parameters and `using X = ..` aliases.
    other_types: HashSet<&'a str>,
    /// `using static T;`, and `global using static T;`.
    using_static: bool,
    global_static: bool,
    uses: Vec<Use<'a>>,
}

/// A type that a file declares, as other checks see it.
#[derive(Clone)]
pub(super) struct TypeInfo<'f> {
    pub(super) name: &'f str,
    /// The namespace around it, `""` for the global one.
    pub(super) namespace: &'f str,
    pub(super) nested: bool,
    pub(super) partial: bool,
    pub(super) generic: bool,
    /// The names of its members; an enum's are left out.
    pub(super) members: Vec<&'f str>,
    pub(super) range: Range<usize>,
}

impl<'a> File<'a> {
    pub(super) fn types(&self) -> impl Iterator<Item = TypeInfo<'_>> {
        self.types.iter().map(|t| TypeInfo {
            name: t.name,
            namespace: &t.namespace,
            nested: t.outer.is_some(),
            partial: t.partial,
            generic: t.generic,
            members: t.members.iter().map(|m| m.name).collect(),
            range: t.range.clone(),
        })
    }

    /// Whether the file gives `name` to a variable, a member, a type parameter
    /// or an alias.
    pub(super) fn has_other(&self, name: &str) -> bool {
        self.bindings.contains_key(name)
            || self.declared.contains(name)
            || self.other_types.contains(name)
    }
}

struct Type<'a> {
    name: &'a str,
    /// The namespace around it, `""` for the global one.
    namespace: String,
    /// The names of the types around it and its own, with the number of type
    /// parameters: `A.B<1>`.
    path: String,
    generic: bool,
    outer: Option<usize>,
    /// It may have members that are not in its declaration.
    open: bool,
    partial: bool,
    is_record: bool,
    /// Its members are public unless they say otherwise.
    is_interface: bool,
    range: Range<usize>,
    members: Vec<Member<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Method,
    Constructor,
    StaticConstructor,
    Indexer,
    /// A property, field or event.
    Value,
    /// What is not compared: operators, destructors, `extension` blocks.
    Other,
}

struct Member<'a> {
    /// With the interface of an explicit implementation: `IFoo.F`.
    name: &'a str,
    kind: Kind,
    type_params: usize,
    /// Each parameter's modifiers and type, without spaces.
    params: Vec<String>,
    counts: Counts,
    /// Code outside of its type may use it.
    outside: bool,
    partial: bool,
    range: Range<usize>,
}

impl Member<'_> {
    /// What no two members of a type may share.
    fn key(&self) -> (Kind, &str, usize, &[String]) {
        (self.kind, self.name, self.type_params, &self.params)
    }
}

/// How many arguments a call may have: at least, at most.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Counts {
    pub(crate) min: usize,
    pub(crate) max: Option<usize>,
}

impl Counts {
    fn accepts(self, n: usize) -> bool {
        n >= self.min && self.max.map_or(true, |max| n <= max)
    }
}

/// Where a variable is in scope: the type whose member it is, or the type and
/// the start of the member that holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Type(usize),
    Local(Option<usize>, usize),
}

struct Binding<'a> {
    /// Its type as written, without a final `?`; `None` if not written.
    ty: Option<&'a str>,
    place: Place,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Receiver<'a> {
    /// `F(..)`
    Bare,
    /// `this.F`
    This,
    /// `x.F`: a variable or a type.
    Name(&'a str),
    /// `new C(..).F`
    New(&'a str),
    /// `new C(..)` itself.
    Constructor,
}

/// A call, or a read of `x.P`.
struct Use<'a> {
    /// The member's name; for a constructor the type's.
    name: &'a str,
    receiver: Receiver<'a>,
    /// The arguments; `None` for a read.
    args: Option<Args<'a>>,
    at: usize,
    within: Option<usize>,
    member: usize,
    namespace: String,
}

struct Args<'a> {
    /// No argument is named.
    plain: bool,
    each: Vec<Arg<'a>>,
}

#[derive(Debug, Clone, Copy)]
enum Arg<'a> {
    /// Of this type.
    Is(&'a str),
    Variable(&'a str),
    Unknown,
}

/// What encloses the node the walk is at.
struct Frame {
    end: usize,
    namespace: String,
    within: Option<usize>,
    /// The start of the member around it; `usize::MAX` outside of any.
    member: usize,
    /// In an `extension` block.
    extension: bool,
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

fn field<'a>(node: Node, name: &str, src: &'a str) -> Option<&'a str> {
    text(node.child_by_field_name(name)?, src)
}

fn has_modifier(node: Node, src: &str, wanted: &str) -> bool {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .any(|c| c.kind() == "modifier" && text(c, src) == Some(wanted));
    found
}

fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    named_children(node).into_iter().find(|c| c.kind() == kind)
}

/// The type a declaration writes; `None` for `var` and what is not one name.
fn written_type<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    let ty = text(ty, src)?.trim_end_matches('?').trim_end();
    (ty != "var").then_some(ty)
}

/// Read one version of a file.
pub(super) fn read<'a>(tree: &Tree, src: &'a str) -> File<'a> {
    let mut out = File {
        dark: tree.root_node().has_error(),
        ..File::default()
    };
    let mut around = vec![Frame {
        end: usize::MAX,
        namespace: String::new(),
        within: None,
        member: usize::MAX,
        extension: false,
    }];
    // The functions of the calls seen: no reads of their own.
    let mut called: HashSet<usize> = HashSet::new();
    walk(tree, |node| {
        while around.len() > 1 && around.last().is_some_and(|f| node.start_byte() >= f.end) {
            around.pop();
        }
        if let Some(frame) = around.last() {
            if let Some(inner) = enter(node, src, frame, &mut out) {
                around.push(inner);
            }
        }
        if let Some(frame) = around.last() {
            bind(node, src, frame, &mut out);
            record_use(node, src, frame, &mut called, &mut out);
        }
    });
    if out.dark {
        out.types.iter_mut().for_each(|t| t.open = true);
    }
    out
}

/// Record the type or member that `node` declares; the frame of what holds
/// others.
fn enter<'a>(node: Node, src: &'a str, frame: &Frame, out: &mut File<'a>) -> Option<Frame> {
    let inner = |namespace: &str, within, member| Frame {
        end: node.end_byte(),
        namespace: namespace.to_string(),
        within,
        member,
        extension: frame.extension,
    };
    match node.kind() {
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            let name: String = field(node, "name", src)?.split_whitespace().collect();
            let full = match frame.namespace.as_str() {
                "" => name,
                outer => format!("{outer}.{name}"),
            };
            let mut frame = inner(&full, None, usize::MAX);
            if node.kind() == "file_scoped_namespace_declaration" {
                frame.end = usize::MAX; // The rest of the file is in it.
            }
            Some(frame)
        }
        "class_declaration"
        | "struct_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "record_declaration"
        | "union_declaration"
        | "delegate_declaration" => {
            let t = add_type(node, src, frame, out)?;
            Some(inner(&frame.namespace, Some(t), usize::MAX))
        }
        "extension_declaration" => Some(Frame {
            extension: true,
            ..inner(&frame.namespace, frame.within, node.start_byte())
        }),
        "method_declaration"
        | "constructor_declaration"
        | "destructor_declaration"
        | "operator_declaration"
        | "conversion_operator_declaration"
        | "indexer_declaration"
        | "property_declaration"
        | "event_declaration"
        | "field_declaration"
        | "event_field_declaration" => {
            add_member(node, src, frame, out);
            Some(inner(&frame.namespace, frame.within, node.start_byte()))
        }
        _ => None,
    }
}

fn add_type<'a>(node: Node, src: &'a str, frame: &Frame, out: &mut File<'a>) -> Option<usize> {
    let name = field(node, "name", src)?;
    let type_params = type_param_count(node);
    let own = match type_params {
        0 => name.to_string(),
        n => format!("{name}<{n}>"),
    };
    let outer = frame.within.and_then(|t| out.types.get(t));
    let kind = node.kind();
    let partial = has_modifier(node, src, "partial");
    let is_record = kind == "record_declaration";
    let is_interface = kind == "interface_declaration";
    let closed = matches!(
        kind,
        "class_declaration" | "struct_declaration" | "interface_declaration" | "record_declaration"
    );
    let mut ty = Type {
        name,
        namespace: frame.namespace.clone(),
        path: outer.map_or_else(|| own.clone(), |o| format!("{}.{own}", o.path)),
        generic: type_params > 0,
        outer: frame.within,
        open: partial || !closed || child(node, "base_list").is_some(),
        partial,
        is_record,
        is_interface,
        range: node.byte_range(),
        members: Vec::new(),
    };
    if let Some(list) = child(node, "parameter_list").filter(|_| closed) {
        let (params, counts) = read_params(list, src);
        ty.members.push(Member {
            name,
            kind: Kind::Constructor,
            type_params: 0,
            params,
            counts,
            outside: true,
            partial: false,
            range: list.byte_range(),
        });
    }
    out.types.push(ty);
    let t = out.types.len() - 1;
    out.by_name.entry(name).or_default().push(t);
    Some(t)
}

pub(crate) fn type_param_count(node: Node) -> usize {
    child(node, "type_parameter_list").map_or(0, |list| {
        let params = named_children(list);
        params
            .iter()
            .filter(|p| p.kind() == "type_parameter")
            .count()
    })
}

fn add_member<'a>(node: Node, src: &'a str, frame: &Frame, out: &mut File<'a>) {
    let kind = match node.kind() {
        _ if frame.extension => Kind::Other,
        "method_declaration" => Kind::Method,
        "constructor_declaration" if has_modifier(node, src, "static") => Kind::StaticConstructor,
        "constructor_declaration" => Kind::Constructor,
        "indexer_declaration" => Kind::Indexer,
        "property_declaration"
        | "event_declaration"
        | "field_declaration"
        | "event_field_declaration" => Kind::Value,
        _ => Kind::Other,
    };
    let mut names: Vec<&'a str> = Vec::new();
    if let Some(list) = child(node, "variable_declaration") {
        for d in named_children(list) {
            names.extend(field(d, "name", src));
        }
    } else if kind == Kind::Indexer {
        names.push("this[]");
    } else {
        names.extend(field(node, "name", src));
    }
    out.declared.extend(&names);
    if let Some(interface) = child(node, "explicit_interface_specifier") {
        // `IFoo.F`, as written.
        let end = node.child_by_field_name("name").map(|n| n.end_byte());
        let full = end.and_then(|end| src.get(interface.start_byte()..end));
        names = vec![full.or_else(|| text(interface, src)).unwrap_or_default()];
    }
    let (params, counts) = node
        .child_by_field_name("parameters")
        .map(|list| read_params(list, src))
        .unwrap_or_default();
    if frame.extension || params.first().is_some_and(|p| p.starts_with("this ")) {
        out.extensions.extend(&names);
    }
    let Some(ty) = frame.within.and_then(|t| out.types.get_mut(t)) else {
        return;
    };
    let has = |modifier: &str| has_modifier(node, src, modifier);
    let outside =
        has("public") || has("internal") || ty.is_interface && !has("private") && !has("protected");
    for name in names {
        ty.members.push(Member {
            name,
            kind,
            type_params: type_param_count(node),
            params: params.clone(),
            counts,
            outside,
            partial: has("partial"),
            range: node.byte_range(),
        });
    }
}

/// The parameters of a list, each with its modifiers and type, and how many
/// arguments they take.
pub(crate) fn read_params(list: Node, src: &str) -> (Vec<String>, Counts) {
    let compact = |n: Node| -> String {
        let text = text(n, src).unwrap_or_default();
        text.split_whitespace().collect()
    };
    let mut params = Vec::new();
    let mut min = 0;
    for p in named_children(list) {
        if p.kind() != "parameter" {
            continue;
        }
        let mut words = String::new();
        let mut optional = false;
        let mut cursor = p.walk();
        for c in p.children(&mut cursor) {
            match c.kind() {
                "modifier" => {
                    words.push_str(text(c, src).unwrap_or_default());
                    words.push(' ');
                }
                "=" => optional = true,
                _ => {}
            }
        }
        words.extend(p.child_by_field_name("type").map(compact));
        min += usize::from(!optional);
        params.push(words);
    }
    // `params T[] rest` has no node of its own.
    let mut max = Some(params.len());
    if let Some(rest) = list.child_by_field_name("type") {
        params.push(compact(rest));
        max = None;
    }
    (params, Counts { min, max })
}

/// Record the names that `node` declares and the forms that hide or bring
/// others.
fn bind<'a>(node: Node, src: &'a str, frame: &Frame, out: &mut File<'a>) {
    let local = Place::Local(frame.within, frame.member);
    let own_type = || {
        node.child_by_field_name("type")
            .and_then(|ty| written_type(ty, src))
    };
    let mut add = |name: Option<&'a str>, ty: Option<&'a str>, place: Place| {
        if let Some(name) = name {
            let all = out.bindings.entry(name).or_default();
            all.push(Binding { ty, place });
        }
    };
    let name = || field(node, "name", src);
    match node.kind() {
        "preproc_if" => out.dark = true,
        "using_directive" => {
            let mut cursor = node.walk();
            let has = |kind| node.children(&mut node.walk()).any(|c| c.kind() == kind);
            let is_static = node
                .children(&mut cursor)
                .any(|c| c.kind() == "static" || text(c, src) == Some("static"));
            out.using_static |= is_static;
            out.global_static |= is_static && has("global");
            out.other_types.extend(name());
        }
        "type_parameter" => out.other_types.extend(name()),
        "variable_declaration" => {
            let ty = own_type();
            // The first frame inside a field's is its own.
            let is_field = node.parent().is_some_and(|p| {
                matches!(p.kind(), "field_declaration" | "event_field_declaration")
            });
            let place = match frame.within {
                Some(t) if is_field => Place::Type(t),
                _ => local,
            };
            for d in named_children(node) {
                if d.kind() == "variable_declarator" {
                    let made = || {
                        let value = child(d, "object_creation_expression")?;
                        written_type(value.child_by_field_name("type")?, src)
                    };
                    add(field(d, "name", src), ty.or_else(made), place);
                }
            }
        }
        "property_declaration" | "event_declaration" => {
            let place = frame.within.map_or(local, Place::Type);
            add(name(), own_type(), place);
        }
        "parameter" | "parameter_list" | "bracketed_parameter_list" => {
            // A primary constructor's parameters are in scope in the type.
            let place = match frame.within {
                Some(t) if frame.member == usize::MAX => Place::Type(t),
                _ => local,
            };
            add(name(), own_type(), place);
            let ty = frame.within.and_then(|t| out.types.get_mut(t));
            let (Some(name), Some(ty)) = (name(), ty) else {
                return;
            };
            if ty.is_record && matches!(place, Place::Type(_)) {
                out.declared.insert(name);
                ty.members.push(Member {
                    name,
                    kind: Kind::Value,
                    type_params: 0,
                    params: Vec::new(),
                    counts: Counts::default(),
                    outside: true,
                    partial: true, // The type may declare the property too.
                    range: node.byte_range(),
                });
            }
        }
        "local_function_statement" => {
            out.declared.extend(name());
            add(name(), None, local);
        }
        "declaration_expression"
        | "declaration_pattern"
        | "recursive_pattern"
        | "catch_declaration"
        | "from_clause"
        | "join_clause"
        | "receiver_parameter" => add(name(), own_type(), local),
        "foreach_statement" => {
            let left = node.child_by_field_name("left");
            let left = left.filter(|l| l.kind() == "identifier");
            add(left.and_then(|l| text(l, src)), own_type(), local);
        }
        "join_into_clause"
        | "let_clause"
        | "query_expression"
        | "list_pattern"
        | "var_pattern"
        | "parenthesized_variable_designation" => {
            let mut cursor = node.walk();
            for n in node.children_by_field_name("name", &mut cursor) {
                add(text(n, src), None, local);
            }
        }
        // With its modifier: `ref x`.
        "implicit_parameter" => {
            let name = text(node, src).and_then(|t| t.split_whitespace().last());
            add(name, None, local);
        }
        // `(a, b) = ..` declares nothing, `var (a, b) = ..` may read so.
        "tuple_pattern" => {
            let mut cursor = node.walk();
            for n in node.children_by_field_name("name", &mut cursor) {
                add(text(n, src), None, local);
            }
        }
        _ => {}
    }
}

/// Record the call or the read of a member that `node` is.
fn record_use<'a>(
    node: Node,
    src: &'a str,
    frame: &Frame,
    called: &mut HashSet<usize>,
    out: &mut File<'a>,
) {
    let mut add = |name, receiver, args| {
        out.uses.push(Use {
            name,
            receiver,
            args,
            at: node.start_byte(),
            within: frame.within,
            member: frame.member,
            namespace: frame.namespace.clone(),
        });
    };
    let args = || {
        node.child_by_field_name("arguments")
            .map(|a| read_args(a, src))
    };
    let access = |node: Node| {
        let name = node
            .child_by_field_name("name")
            .filter(|n| n.kind() == "identifier")?;
        let of = node.child_by_field_name("expression")?;
        let receiver = match of.kind() {
            "identifier" => Receiver::Name(text(of, src)?),
            "object_creation_expression" => Receiver::New(field(of, "type", src)?),
            _ if text(of, src) == Some("this") => Receiver::This,
            _ => return None,
        };
        Some((text(name, src)?, receiver))
    };
    match node.kind() {
        "invocation_expression" => {
            let Some(function) = node.child_by_field_name("function") else {
                return;
            };
            called.insert(function.id());
            let callee = match function.kind() {
                "identifier" => text(function, src).map(|name| (name, Receiver::Bare)),
                "member_access_expression" => access(function),
                _ => None,
            };
            if let (Some((name, receiver)), Some(args)) = (callee, args()) {
                add(name, receiver, Some(args));
            }
        }
        "object_creation_expression" => {
            // `new C { .. }` has no list and passes nothing.
            let args = args().unwrap_or(Args {
                plain: true,
                each: Vec::new(),
            });
            if let Some(name) = field(node, "type", src) {
                add(name, Receiver::Constructor, Some(args));
            }
        }
        "member_access_expression" if !called.contains(&node.id()) => {
            if let Some((name, receiver)) = access(node) {
                add(name, receiver, None);
            }
        }
        _ => {}
    }
}

fn read_args<'a>(list: Node, src: &'a str) -> Args<'a> {
    let mut out = Args {
        plain: true,
        each: Vec::new(),
    };
    for arg in named_children(list) {
        if arg.kind() != "argument" {
            continue;
        }
        out.plain &= arg.child_by_field_name("name").is_none();
        // `ref x` and `out x` start with a word that has no name here.
        let value = arg.child(0).filter(|c| c.is_named());
        out.each.push(value.map_or(Arg::Unknown, |v| {
            match v.kind() {
                "string_literal" | "verbatim_string_literal" | "interpolated_string_expression" => {
                    Arg::Is("string")
                }
                "boolean_literal" => Arg::Is("bool"),
                "character_literal" => Arg::Is("char"),
                "integer_literal"
                    if text(v, src)
                        .is_some_and(|t| t.len() < 10 && t.bytes().all(|b| b.is_ascii_digit())) =>
                {
                    Arg::Is("int")
                }
                "object_creation_expression" => field(v, "type", src).map_or(Arg::Unknown, Arg::Is),
                "identifier" => text(v, src).map_or(Arg::Unknown, Arg::Variable),
                _ => Arg::Unknown,
            }
        }));
    }
    out
}

/// Whether a value of type `arg` certainly fits a parameter written `param`.
fn fits_type(arg: &str, param: &str) -> bool {
    let arg: String = arg.split_whitespace().collect();
    let param = param.trim_end_matches('?');
    arg == param
        || param == "object"
        || arg == "int" && matches!(param, "long" | "float" | "double" | "decimal")
}

/// A type: its file and its place there.
type Id = (usize, usize);

/// One version of the C# files of the merge.
struct Version<'f, 'a> {
    files: Vec<&'f File<'a>>,
    paths: Vec<Option<&'a str>>,
}

impl<'f, 'a> Version<'f, 'a> {
    /// `None` if a file can't be read.
    fn new(files: &[&'f FileAnalysis<'a>], v: usize) -> Option<Self> {
        Some(Self {
            files: files.iter().map(|f| f.csharp(v)).collect::<Option<_>>()?,
            paths: files.iter().map(|f| f.path).collect(),
        })
    }

    fn ty(&self, id: Id) -> Option<&'f Type<'a>> {
        self.files.get(id.0)?.types.get(id.1)
    }

    /// Every type of the simple name.
    fn all<'s>(&'s self, name: &'s str) -> impl Iterator<Item = Id> + 's {
        self.files.iter().enumerate().flat_map(move |(i, f)| {
            let own = f.by_name.get(name).into_iter().flatten();
            own.map(move |&t| (i, t))
        })
    }

    /// The type with this namespace and path, if all its members are known.
    fn known(&self, like: &Type) -> Option<Id> {
        let mut same = self.all(like.name).filter(|&id| {
            self.ty(id)
                .is_some_and(|t| t.path == like.path && t.namespace == like.namespace)
        });
        let id = same.next().filter(|_| same.next().is_none())?;
        self.ty(id).filter(|t| !t.open).map(|_| id)
    }

    /// The types around a use in `file`, innermost first, if all are known.
    fn around(&self, file: usize, within: Option<usize>) -> Option<Vec<Id>> {
        let mut out = Vec::new();
        let mut at = within;
        while let Some(t) = at {
            let ty = self.ty((file, t))?;
            out.push(self.known(ty).filter(|&id| id == (file, t))?);
            at = ty.outer;
        }
        Some(out)
    }

    /// The type that `name` means at `u` in `file`, if that is certain and all
    /// its members are known.
    fn named(&self, file: usize, name: &str, u: &Use) -> Option<Id> {
        let mut all = self.all(name);
        let id = all.next().filter(|_| all.next().is_none())?;
        let ty = self.ty(id)?;
        if ty.open
            || ty.generic
            || ty.outer.is_some()
            || ty.namespace != u.namespace
            || self.files.get(file)?.other_types.contains(name)
        {
            return None;
        }
        self.around(file, u.within)?;
        let dir = |i: usize| {
            let path = self.paths.get(i).copied().flatten()?;
            Some(path.rsplit_once('/').map_or("", |(dir, _)| dir))
        };
        // Each file of a directory may be a program of its own.
        let near = id.0 == file
            || !ty.namespace.is_empty() && dir(id.0).is_some() && dir(id.0) == dir(file);
        near.then_some(id)
    }

    /// The type of the variable `name` at `u`, as written.
    fn variable(&self, file: usize, name: &str, u: &Use) -> Option<&'a str> {
        let f = self.files.get(file)?;
        let all = f.bindings.get(name)?;
        let ty = all.first()?.ty?;
        let in_scope = |b: &Binding| match b.place {
            Place::Local(within, member) => within == u.within && member == u.member,
            Place::Type(t) => {
                let mut at = u.within;
                std::iter::from_fn(|| {
                    let here = at?;
                    at = f.types.get(here).and_then(|ty| ty.outer);
                    Some(here)
                })
                .any(|here| here == t)
            }
        };
        (all.iter().all(|b| b.ty == Some(ty)) && all.iter().any(in_scope)).then_some(ty)
    }

    /// The types that may declare the member `u` names, the first that does
    /// being the one, and whether `u` has a value whose type that is.
    fn owners(&self, file: usize, u: &Use) -> Option<(Vec<Id>, bool)> {
        let f = self.files.get(file).filter(|f| !f.dark)?;
        Some(match u.receiver {
            Receiver::Bare if f.bindings.contains_key(u.name) => return None,
            Receiver::Bare => (self.around(file, u.within)?, false),
            Receiver::This => (
                self.around(file, u.within)?.into_iter().take(1).collect(),
                true,
            ),
            Receiver::New(ty) => (vec![self.named(file, ty, u)?], true),
            Receiver::Constructor => (vec![self.named(file, u.name, u)?], false),
            Receiver::Name(x) if f.bindings.contains_key(x) => {
                let ty = self.variable(file, x, u)?;
                (vec![self.named(file, ty, u)?], true)
            }
            Receiver::Name(ty) => (vec![self.named(file, ty, u)?], false),
        })
    }

    /// The members of `id` that `u` may name.
    fn members(&self, id: Id, u: &Use) -> Vec<&'f Member<'a>> {
        let all = self.ty(id).map_or(&[][..], |t| &t.members);
        let constructor = u.receiver == Receiver::Constructor;
        all.iter()
            .filter(|m| match m.kind {
                Kind::Constructor => constructor,
                Kind::StaticConstructor => false,
                _ => !constructor && m.name == u.name,
            })
            .collect()
    }

    /// Whether `u`, in `file` of the version `at` and with the `owners` it has
    /// there, is bound to a member that this version declares.
    fn binds(&self, u: &Use, at: &Version, file: usize, owners: &[Id], value: bool) -> bool {
        for &owner in owners {
            let Some(id) = at.ty(owner).and_then(|ty| self.known(ty)) else {
                return false;
            };
            let members = self.members(id, u);
            if members.is_empty() {
                continue;
            }
            let mut outer = u.within;
            let mut inside = false;
            while let Some(t) = outer {
                inside |= (file, t) == owner;
                outer = at.ty((file, t)).and_then(|ty| ty.outer);
            }
            let Some(args) = &u.args else {
                return members
                    .iter()
                    .all(|m| m.kind == Kind::Value && (inside || m.outside));
            };
            // An extension method takes the call if none of these fits.
            let typed = |m: &Member| {
                args.each.iter().enumerate().all(|(i, arg)| {
                    let ty = match *arg {
                        Arg::Is(ty) => Some(ty),
                        Arg::Variable(x) => at.variable(file, x, u),
                        Arg::Unknown => None,
                    };
                    let last = m.counts.max.is_some_and(|max| i < max);
                    let param = m.params.get(i).filter(|_| last);
                    ty.zip(param).is_some_and(|(ty, p)| fits_type(ty, p))
                })
            };
            return args.plain
                && members.iter().all(|m| m.kind == Kind::Method)
                && members.iter().any(|m| {
                    (inside || m.outside)
                        && m.counts.accepts(args.each.len())
                        && (!value || typed(m))
                });
        }
        false
    }
}

/// Members every type has, or that the compiler adds to a record.
const IMPLICIT: [&str; 10] = [
    "Equals",
    "GetHashCode",
    "GetType",
    "ToString",
    "MemberwiseClone",
    "ReferenceEquals",
    "Finalize",
    "Deconstruct",
    "PrintMembers",
    "EqualityContract",
];

fn csharp_files<'f, 'a>(files: &'f [FileAnalysis<'a>]) -> Vec<&'f FileAnalysis<'a>> {
    files.iter().filter(|f| is_csharp(f.lang)).collect()
}

/// How many uses of `name` in the merged `f` are certainly of a member that
/// the versions `lacking` don't have and the merge lost.
pub(super) fn lost_uses<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    name: &str,
    lacking: &[usize],
) -> usize {
    let files = csharp_files(files);
    // Without the definition the name is still in use: it has another one.
    let unused = |v: usize| files.iter().all(|f| f.refs(v, name) == Some(0));
    if IMPLICIT.contains(&name) || !lacking.iter().all(|&v| unused(v)) {
        return 0;
    }
    let Some(at) = files.iter().position(|g| std::ptr::eq(*g, f)) else {
        return 0;
    };
    let Some(merged) = Version::new(&files, MERGED) else {
        return 0;
    };
    // The tree of a file with `#if` doesn't show all that it declares.
    let elsewhere = files
        .iter()
        .zip(&merged.files)
        .any(|(f, read)| read.declared.contains(name) || read.dark && f.mentions(MERGED, name));
    let having = [OURS, THEIRS].into_iter().filter(|v| !lacking.contains(v));
    let having: Option<Vec<Version>> = having.map(|v| Version::new(&files, v)).collect();
    let (false, Some(having), Some(file)) = (elsewhere, having, merged.files.get(at)) else {
        return 0;
    };
    if having.is_empty() {
        return 0;
    }
    let brought = file.using_static || merged.files.iter().any(|f| f.global_static);
    let uses = file.uses.iter().filter(|u| u.name == name);
    uses.filter(|u| match u.receiver {
        Receiver::Bare => !brought,
        Receiver::Constructor => false,
        _ => true,
    })
    .filter(|u| {
        merged.owners(at, u).is_some_and(|(owners, value)| {
            having
                .iter()
                .all(|v| v.binds(u, &merged, at, &owners, value))
        })
    })
    .count()
}

/// The overloads of a member that one side changed.
struct Change<'f, 'a> {
    ty: &'f Type<'a>,
    side: MergeSide,
    old: Vec<Counts>,
    new: Vec<Counts>,
}

/// How many arguments each overload takes, sorted, by type and name; the
/// constructors' name is `None`. Only for types whose members are all known.
type Overloads<'f, 'a> = BTreeMap<(&'f str, &'f str, Option<&'a str>), (&'f Type<'a>, Vec<Counts>)>;

fn overloads<'f, 'a>(version: &Version<'f, 'a>, skip: &HashSet<&str>) -> Overloads<'f, 'a> {
    let mut out = Overloads::new();
    for (i, f) in version.files.iter().enumerate() {
        for (t, ty) in f.types.iter().enumerate() {
            if version.known(ty) != Some((i, t)) {
                continue;
            }
            let mut add = |name, counts: Counts| {
                let key = (ty.namespace.as_str(), ty.path.as_str(), name);
                let all = out.entry(key).or_insert_with(|| (ty, Vec::new()));
                all.1.push(counts);
            };
            let mut constructors = 0;
            for m in &ty.members {
                match m.kind {
                    Kind::Method if !skip.contains(m.name) => add(Some(m.name), m.counts),
                    Kind::Constructor => {
                        constructors += 1;
                        add(None, m.counts);
                    }
                    _ => {}
                }
            }
            // A struct always has one without parameters; whether a type is one
            // makes no difference to a class that declares none.
            if constructors == 0 && !ty.is_interface {
                let none = Counts {
                    min: 0,
                    max: Some(0),
                };
                add(None, none);
            }
        }
    }
    for (_, counts) in out.values_mut() {
        counts.sort_unstable();
    }
    out
}

/// Calls the merge kept with a number of arguments that no overload takes
/// since one side changed them.
pub(super) fn arity_mismatches(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    let files = csharp_files(files);
    if files.is_empty() {
        return;
    }
    let read = |v: usize| Version::new(&files, v);
    let (Some(base), Some(ours), Some(theirs)) = (read(BASE), read(OURS), read(THEIRS)) else {
        return; // A version can't be read: report nothing.
    };
    // `x.F(..)` may run an extension method instead.
    let extensions: HashSet<&str> = [&base, &ours, &theirs]
        .iter()
        .flat_map(|v| v.files.iter().flat_map(|f| f.extensions.iter().copied()))
        .collect();
    let [in_base, in_ours, in_theirs] = [&base, &ours, &theirs].map(|v| overloads(v, &extensions));
    let mut changes = BTreeMap::new();
    for (key, (ty, old)) in &in_base {
        let (Some((_, o)), Some((_, t))) = (in_ours.get(key), in_theirs.get(key)) else {
            continue;
        };
        let (side, new) = match (o != old, t != old) {
            (true, false) => (MergeSide::Ours, o.clone()),
            (false, true) => (MergeSide::Theirs, t.clone()),
            _ => continue,
        };
        let (ty, old) = (*ty, old.clone());
        changes.insert(*key, Change { ty, side, old, new });
    }
    if changes.is_empty() {
        return;
    }
    let Some(merged) = read(MERGED) else {
        return;
    };
    let in_merged = overloads(&merged, &extensions);
    changes.retain(|key, c| in_merged.get(key).is_some_and(|(_, m)| *m == c.new));
    if changes.is_empty() {
        return;
    }
    // The change that a call in `file` of `version` is about.
    let target = |version: &Version, file: usize, u: &Use| {
        let constructor = u.receiver == Receiver::Constructor;
        let name = (!constructor).then_some(u.name);
        if !changes.keys().any(|k| k.2 == name) || !u.args.as_ref()?.plain {
            return None;
        }
        let (owners, value) = version.owners(file, u)?;
        let owner = owners
            .iter()
            .find(|&&id| !version.members(id, u).is_empty() || constructor)?;
        let ty = version.ty(*owner)?;
        // `new R(other)` in the record R copies it.
        if constructor && ty.is_record && version.around(file, u.within)?.contains(owner) {
            return None;
        }
        let key = (ty.namespace.as_str(), ty.path.as_str(), name);
        // The key borrows from another version: look it up by value.
        let (key, change) = changes.iter().find(|(k, _)| **k == key)?;
        Some((*key, change, owners, value))
    };
    let accepts = |all: &[Counts], n: usize| all.iter().any(|c| c.accepts(n));

    // Every call must fit the overloads its author saw, or it is of another.
    let mut unsure = HashSet::new();
    for (version, side) in [
        (&base, None),
        (&ours, Some(MergeSide::Ours)),
        (&theirs, Some(MergeSide::Theirs)),
    ] {
        for (i, f) in version.files.iter().enumerate() {
            for u in &f.uses {
                let Some((key, change, ..)) = target(version, i, u) else {
                    continue;
                };
                let seen = if side == Some(change.side) {
                    &change.new
                } else {
                    &change.old
                };
                let n = u.args.as_ref().map_or(0, |a| a.each.len());
                if !accepts(seen, n) {
                    unsure.insert(key);
                }
            }
        }
    }
    for (i, f) in merged.files.iter().enumerate() {
        let mut stale: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        for u in &f.uses {
            let Some((key, change, owners, value)) = target(&merged, i, u) else {
                continue;
            };
            let n = u.args.as_ref().map_or(0, |a| a.each.len());
            let author = match change.side {
                MergeSide::Ours => &theirs,
                MergeSide::Theirs => &ours,
            };
            if !unsure.contains(&key)
                && accepts(&change.old, n)
                && !accepts(&change.new, n)
                && (key.2.is_none() || author.binds(u, &merged, i, &owners, value))
            {
                stale.entry(key).or_default().push(u.at);
            }
        }
        for (key, at) in stale {
            let Some(change) = changes.get(&key) else {
                continue;
            };
            let symbol = key.2.unwrap_or(change.ty.name);
            let extra = at.len();
            out.push(Finding {
                path: files[i].path.map(str::to_string),
                kind: FindingKind::ArityMismatch,
                symbol: symbol.to_string(),
                side: Some(change.side),
                message: format!(
                    "{} changed `{symbol}` to take {}, but {} added {extra} call{} with {} that \
                     the merge kept{}",
                    change.side.name(),
                    describe(&change.new),
                    change.side.other().name(),
                    if extra == 1 { "" } else { "s" },
                    describe(&change.old),
                    super::arity::line_list(files[i].src[MERGED], at.into_iter()),
                ),
            });
        }
    }
}

/// `1 argument`, `1 to 2 arguments`, `1 argument or at least 3 arguments`.
fn describe(overloads: &[Counts]) -> String {
    let one = |c: &Counts| {
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        match c.max {
            None => format!("at least {} argument{}", c.min, plural(c.min)),
            Some(max) if max == c.min => format!("{max} argument{}", plural(max)),
            Some(max) => format!("{} to {max} arguments", c.min),
        }
    };
    let mut each: Vec<String> = overloads.iter().map(one).collect();
    each.dedup();
    each.join(" or ")
}

/// A definition's namespace, type and, for a member, its key.
type Definition<'f> = (
    &'f str,
    &'f str,
    Option<(Kind, &'f str, usize, &'f [String])>,
);

/// The texts of each definition of a file that may be there only once; `None`
/// for one that may repeat.
fn definitions<'f, 'a>(
    file: &'f File<'a>,
    src: &'a str,
) -> HashMap<Definition<'f>, Option<Vec<&'a str>>> {
    let mut out: HashMap<Definition<'f>, Option<Vec<&'a str>>> = HashMap::new();
    let mut add = |key, may_repeat: bool, range: &Range<usize>| {
        let texts = out.entry(key).or_insert_with(|| Some(Vec::new()));
        match (may_repeat, src.get(range.clone()), &mut *texts) {
            (false, Some(text), Some(all)) => all.push(text),
            _ => *texts = None,
        }
    };
    for ty in &file.types {
        let (namespace, path) = (ty.namespace.as_str(), ty.path.as_str());
        add((namespace, path, None), ty.partial, &ty.range);
        for m in &ty.members {
            let by_constraint = m.type_params > 0 && m.params.iter().any(|p| p.contains('?'));
            let may_repeat = m.partial || m.kind == Kind::Other || by_constraint;
            add((namespace, path, Some(m.key())), may_repeat, &m.range);
        }
    }
    out
}

/// A type or member that both sides added to the file: the merge has it twice,
/// or one of two that differ.
pub(super) fn added_twice(f: &FileAnalysis, out: &mut Vec<Finding>) {
    let added =
        |v: usize, name: &str| super::count(&f.defs[v], name) > super::count(&f.defs[BASE], name);
    if !f.defs[MERGED]
        .keys()
        .any(|n| added(OURS, n) && added(THEIRS, n))
    {
        return;
    }
    let read = [BASE, OURS, THEIRS, MERGED].map(|v| f.csharp(v).filter(|read| !read.dark));
    let [Some(b), Some(o), Some(t), Some(m)] = read else {
        return;
    };
    let [base, ours, theirs, merged] =
        [(b, BASE), (o, OURS), (t, THEIRS), (m, MERGED)].map(|(r, v)| definitions(r, f.src[v]));
    let mut found: Vec<(Definition, bool, usize)> = Vec::new();
    for (key, texts) in &merged {
        let texts_in = |all: &HashMap<Definition, Option<Vec<&str>>>| match all.get(key) {
            Some(texts) => texts.clone().map(|mut texts| {
                texts.sort_unstable();
                texts.iter().map(|t| t.to_string()).collect::<Vec<_>>()
            }),
            None => Some(Vec::new()),
        };
        let (Some(texts), Some(b), Some(o), Some(t)) =
            (texts, texts_in(&base), texts_in(&ours), texts_in(&theirs))
        else {
            continue;
        };
        if o.len() <= b.len() || t.len() <= b.len() {
            continue;
        }
        let twice = texts.len() > o.len().max(t.len());
        if twice || o != t {
            found.push((*key, twice, texts.len()));
        }
    }
    // A type says it for its members and nested types.
    let types: Vec<(&str, &str)> = found
        .iter()
        .filter(|(key, ..)| key.2.is_none())
        .map(|(key, ..)| (key.0, key.1))
        .collect();
    let in_type = |&(namespace, path, member): &Definition| {
        types.iter().any(|&(n, p)| {
            n == namespace
                && path.strip_prefix(p).is_some_and(|rest| {
                    rest.starts_with('.') || rest.is_empty() && member.is_some()
                })
        })
    };
    for (key, twice, merged) in found.iter().filter(|(key, ..)| !in_type(key)) {
        let name = match key.2 {
            Some((_, member, ..)) => format!("{}.{member}", key.1),
            None => key.1.to_string(),
        };
        let (kind, message) = if *twice {
            let message = super::duplicate_message(&name, *merged);
            (FindingKind::DuplicateDefinition, message)
        } else {
            let message = super::one_kept_message(&name, *merged);
            (FindingKind::BothEdited, message)
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind,
            symbol: name,
            side: None,
            message,
        });
    }
}

/// Whether the entities, of base, ours and theirs, are certainly one
/// definition: not directive lines, namespaces or top-level code, nothing with
/// an `#if` in it, and no two overloads.
pub(super) fn one_definition(f: &FileAnalysis, entities: [Option<&Entity>; 3]) -> bool {
    let mut keys = Vec::new();
    let mut overloaded = false;
    for (v, e) in [BASE, OURS, THEIRS].into_iter().zip(entities) {
        let (Some(e), Some(file)) = (e, f.csharp(v)) else {
            return false;
        };
        let whole = f.src[v].get(e.span.clone()).unwrap_or_default();
        let conditional = whole.lines().any(|l| {
            l.trim_start()
                .strip_prefix('#')
                .is_some_and(|l| l.trim_start().starts_with("if"))
        });
        let file_wide = e.name.starts_with('#');
        // The outermost declaration that starts in it: the first.
        let ty = file
            .types
            .iter()
            .filter(|t| e.span.contains(&t.range.start));
        let ty = ty.min_by_key(|t| t.range.start);
        let members = file
            .types
            .iter()
            .flat_map(|t| t.members.iter().map(move |m| (t, m)));
        let member = members
            .filter(|(_, m)| e.span.contains(&m.range.start))
            .min_by_key(|(_, m)| m.range.start);
        if conditional || file_wide {
            return false;
        }
        match (ty, member) {
            (Some(t), m) if !m.is_some_and(|(_, m)| m.range.start < t.range.start) => {
                keys.push(None);
            }
            (_, Some((t, m))) => {
                let same = |o: &&Member| (o.kind, o.name) == (m.kind, m.name);
                overloaded |= t.members.iter().filter(same).count() > 1;
                keys.push(Some(m.key()));
            }
            _ => return false,
        }
    }
    !overloaded || keys.windows(2).all(|pair| pair[0] == pair[1])
}
