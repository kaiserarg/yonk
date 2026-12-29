//! The uses of a deleted top-level name in a Go file that are proven to be of
//! something else (bead yonk-1lp83.38): the name of a struct field or
//! interface method where it is declared, the key of a struct literal
//! (`T{Slug: 1}`), and a selector of a value (`t.Slug` of a local or
//! parameter `t`, `a.b.Slug`, `f().Slug`).
//!
//! [`super::MemberFilter`] takes these off the counts of a deleted definition,
//! so a wrong one hides a real break. Every form not listed here is therefore
//! a use. If an unproven use of an input is gone from the merge, it doesn't
//! make up for a new one: only uses in the same context do ([`Use`]).
//!
//! If the merge lost something that a selector may need, nothing is filtered
//! ([`members_kept`]): a field or method with the name, at its full path
//! (`T.a.Slug` is not `T.b.Slug`), or any embedded type, whose members the
//! merge may not show.
//!
//! Limits, all false alarms that stay: the key of a map, slice or array
//! literal (`map[string]int{Slug: 1}` may read a constant), of an elided
//! literal (`[]T{{Slug: 1}}`), of another package's type (`pkg.T{Slug: 1}`)
//! and of a type the merge doesn't declare; a selector of a package-level
//! variable, which looks like `pkg.Slug`; locals and parameters with the name;
//! everything, if a changed Go file lost any embedded type or doesn't parse.
//!
//! Limits the other way: a selector that broke because a variable, field or
//! result got another type is not seen (`a S` made `a R`). And the files of a
//! directory count as one package, so a `T` of `package p` is taken for the
//! `T` of a `package p_test` beside it.

use super::{
    fields::go_struct_members, go_dir, node_field, walk, FileAnalysis, GoUses, BASE, MERGED, OURS,
    THEIRS,
};
use crate::Language;
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::Node;

const VERSIONS: [usize; 4] = [BASE, OURS, THEIRS, MERGED];

/// Small numbers for places in the syntax: each is its parent's number (0 for
/// the file), a node kind and a label. The same place gets the same one in
/// every version that shares the map.
type Ids<'a> = HashMap<(usize, &'a str, &'a str), usize>;

fn place<'a>(ids: &mut Ids<'a>, parent: usize, kind: &'a str, label: &'a str) -> usize {
    let next = ids.len() + 1;
    *ids.entry((parent, kind, label)).or_insert(next)
}

/// What gives a type a field or method.
#[derive(PartialEq, Eq, Hash)]
enum Source<'a> {
    /// A field or an interface's method with the name.
    Member,
    /// The type with this text: an embedded one, or the `S` of `type T S`.
    Type(&'a str),
}

/// How often each source is at each place of one version.
type Sources<'a> = HashMap<(usize, Source<'a>), usize>;

/// Whether the merged `f` still has every struct field and interface method
/// `name` that an input has, at the same place, and every type that may give
/// one to another type. If not, a use of `name` may be of the lost one. False
/// when unsure.
pub(super) fn members_kept(f: &FileAnalysis, name: &str) -> bool {
    let mut inputs = [BASE, OURS, THEIRS]
        .into_iter()
        .filter(|&v| f.src[v] != f.src[MERGED])
        .peekable();
    if inputs.peek().is_none() {
        return true;
    }
    let mut ids = Ids::new();
    let Some(merged) = member_sources(f, MERGED, name, &mut ids) else {
        return false;
    };
    inputs.all(|v| {
        member_sources(f, v, name, &mut ids).is_some_and(|input| {
            input
                .iter()
                .all(|(source, n)| merged.get(source).is_some_and(|m| m >= n))
        })
    })
}

/// `None` without a tree free of errors.
fn member_sources<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    name: &str,
    ids: &mut Ids<'a>,
) -> Option<Sources<'a>> {
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let src: &'a str = f.src[v];
    let mut out = Sources::new();
    // The places around the node, the innermost last: where each ends.
    let mut around: Vec<(usize, usize)> = Vec::new();
    walk(&tree, |node| {
        while around
            .last()
            .is_some_and(|(end, _)| *end <= node.start_byte())
        {
            around.pop();
        }
        let parent = around.last().map_or(0, |(_, id)| *id);
        let mut add = |at: usize, source| *out.entry((at, source)).or_insert(0) += 1;
        let label = match node.kind() {
            "type_spec" | "type_alias" | "function_declaration" => {
                node_field(node, "name", src).unwrap_or("")
            }
            // With the receiver: `(t T) f`.
            "method_declaration" => node
                .child_by_field_name("receiver")
                .zip(node.child_by_field_name("name"))
                .and_then(|(r, n)| src.get(r.start_byte()..n.end_byte()))
                .unwrap_or(""),
            "short_var_declaration" => node_field(node, "left", src).unwrap_or(""),
            "field_declaration" | "var_spec" | "parameter_declaration" => names(node, src),
            "slice_type" | "array_type" | "map_type" | "channel_type" | "function_type" => "",
            "field_declaration_list" => {
                for field in go_struct_members(node, src) {
                    if field.embedded {
                        let ty = node_field(field.node, "type", src).unwrap_or("");
                        add(parent, Source::Type(ty));
                    } else if field.name == Some(name) {
                        add(parent, Source::Member);
                    }
                }
                return;
            }
            "interface_type" => {
                let mut c = node.walk();
                for e in node.named_children(&mut c) {
                    if e.kind() == "type_elem" {
                        add(parent, Source::Type(src.get(e.byte_range()).unwrap_or("")));
                    } else if e.kind() == "method_elem" && node_field(e, "name", src) == Some(name)
                    {
                        add(parent, Source::Member);
                    }
                }
                return;
            }
            _ => return,
        };
        let id = place(ids, parent, node.kind(), label);
        around.push((node.end_byte(), id));
        if matches!(node.kind(), "type_spec" | "type_alias") {
            let ty = node.child_by_field_name("type").filter(|t| {
                matches!(
                    t.kind(),
                    "type_identifier" | "qualified_type" | "generic_type" | "pointer_type"
                )
            });
            if let Some(ty) = ty.and_then(|t| src.get(t.byte_range())) {
                add(id, Source::Type(ty));
            }
        }
    });
    Some(out)
}

/// The text of all names that `node` declares: `a, b` of `a, b int`.
fn names<'a>(node: Node, src: &'a str) -> &'a str {
    let mut c = node.walk();
    let mut names = node.children_by_field_name("name", &mut c);
    let Some(first) = names.next() else {
        return "";
    };
    let end = names.last().map_or(first.end_byte(), |n| n.end_byte());
    src.get(first.start_byte()..end).unwrap_or("")
}

/// How many uses of `name` in version `v` of `f` can't be, or tell nothing
/// about, uses of a top-level definition; `None` without a tree. The latter
/// are the unproven uses of an input that the merge no longer has: whatever
/// they were of, they must not make up for a new use.
pub(super) fn foreign_uses(
    files: &[FileAnalysis],
    f: &FileAnalysis,
    v: usize,
    name: &str,
) -> Option<usize> {
    let mut ids = Ids::new();
    let (foreign, before) = classify(files, f, v, name, &mut ids)?;
    if v == MERGED {
        return Some(foreign);
    }
    let (_, merged) = classify(files, f, MERGED, name, &mut ids)?;
    let lost: usize = before
        .iter()
        .map(|(of, n)| n.saturating_sub(merged.get(of).copied().unwrap_or(0)))
        .sum();
    Some(foreign + lost)
}

/// The context of a use that may be of the definition. Uses that may be of
/// different things must differ here.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Use<'a> {
    /// `x.name`: `x`.
    Selector(&'a str),
    /// A selector of another expression: its node kind.
    ExpressionSelector(&'a str),
    /// A literal's key: the [`place`] of the literal, and whether a function
    /// declares its type.
    Key { literal: usize, local: bool },
    /// `pkg.name` in a type: `pkg`.
    Package(&'a str),
    Other {
        kind: &'a str,
        parent: &'a str,
        /// It is the name that its parent or a `:=` declares, where the
        /// parent's kind doesn't tell.
        declares: bool,
        /// A function or a type parameter binds the name there.
        local: bool,
    },
}

/// A composite literal, or an elided one inside it (`{..}` of `[]T{{..}}`).
struct Literal<'a> {
    end: usize,
    start: usize,
    id: usize,
    /// The kind and text of its type, without type arguments. `None` if elided.
    ty: Option<(&'static str, &'a str)>,
}

/// How many uses of `name` in version `v` of `f` are proven not to be of a
/// top-level definition, and all others by context; `None` without a tree.
fn classify<'a>(
    files: &[FileAnalysis],
    f: &FileAnalysis<'a>,
    v: usize,
    name: &str,
    ids: &mut Ids<'a>,
) -> Option<(usize, HashMap<Use<'a>, usize>)> {
    let src: &'a str = f.src[v];
    let mut unproven: HashMap<Use, usize> = HashMap::new();
    if !src.contains(name) {
        return Some((0, unproven));
    }
    let mut foreign = 0;
    // Uses to look up in the bindings, with their offsets.
    let mut open: Vec<(usize, Use)> = Vec::new();
    // Keys of literals of a named type: the literal's offset and place, and
    // the type.
    let mut keyed: Vec<(usize, usize, &str)> = Vec::new();
    // Where a type parameter `name` is bound.
    let mut parameters: Vec<Range<usize>> = Vec::new();
    // The tree is freed before `struct_types` opens those of other files.
    let scan = {
        let tree = f.tree(v)?;
        // The nodes and literals around the node, the innermost last.
        let mut around: Vec<Node> = Vec::new();
        let mut literals: Vec<Literal> = Vec::new();
        // The last method's receiver, and the method.
        let mut method = (0..0, 0..0);
        walk(&tree, |node| {
            let at = node.start_byte();
            while around.last().is_some_and(|n| n.end_byte() <= at) {
                around.pop();
            }
            while literals.last().is_some_and(|l| l.end <= at) {
                literals.pop();
            }
            let up = |n: usize| around.iter().rev().nth(n).copied();
            // Whether `child` is the key of the `keyed_element` around it.
            let is_key = |child: Option<Node>, element: Option<Node>| {
                element.is_some_and(|e| {
                    e.kind() == "keyed_element" && e.child_by_field_name("key") == child
                })
            };
            let kind = node.kind();
            if !matches!(kind, "identifier" | "field_identifier" | "type_identifier") {
                match kind {
                    "composite_literal" => {
                        let ty = node.child_by_field_name("type");
                        let text = ty.and_then(|t| src.get(t.byte_range())).unwrap_or("");
                        let plain = match ty {
                            Some(t) if t.kind() == "generic_type" => t.child_by_field_name("type"),
                            _ => ty,
                        };
                        literals.push(Literal {
                            end: node.end_byte(),
                            start: at,
                            id: place(ids, 0, kind, text),
                            ty: plain.and_then(|t| Some((t.kind(), src.get(t.byte_range())?))),
                        });
                    }
                    "literal_value" if up(0).is_some_and(|p| p.kind() == "literal_element") => {
                        let position = if is_key(up(0), up(1)) { "key" } else { "value" };
                        let outer = literals.last().map_or(0, |l| l.id);
                        literals.push(Literal {
                            end: node.end_byte(),
                            start: at,
                            id: place(ids, outer, kind, position),
                            ty: None,
                        });
                    }
                    "method_declaration" => {
                        let receiver = node.child_by_field_name("receiver");
                        method = (receiver.map_or(0..0, |r| r.byte_range()), node.byte_range());
                    }
                    _ => {}
                }
                if node.is_named() {
                    around.push(node);
                }
                return;
            }
            if src.get(node.byte_range()) != Some(name) {
                return;
            }
            let parent = up(0);
            let parent_kind = parent.map_or("", |p| p.kind());
            match (kind, parent_kind) {
                // Never the type: an embedded `Slug` or `x Slug` is a use.
                ("field_identifier", "field_declaration" | "method_elem") => foreign += 1,
                ("field_identifier", "selector_expression") => {
                    let operand = parent.and_then(|p| p.child_by_field_name("operand"));
                    match operand.map_or("", |o| o.kind()) {
                        "selector_expression"
                        | "call_expression"
                        | "index_expression"
                        | "type_assertion_expression"
                        | "parenthesized_expression" => foreign += 1,
                        "identifier" => {
                            let (at, text) = operand.map_or((at, ""), |o| {
                                (o.start_byte(), src.get(o.byte_range()).unwrap_or(""))
                            });
                            open.push((at, Use::Selector(text)));
                        }
                        other => open.push((at, Use::ExpressionSelector(other))),
                    }
                }
                ("identifier", "literal_element") if is_key(parent, up(1)) => {
                    match literals.last() {
                        Some(Literal {
                            ty: Some(("struct_type", _)),
                            ..
                        }) => foreign += 1,
                        Some(Literal {
                            ty: Some(("type_identifier", ty)),
                            start,
                            id,
                            ..
                        }) => keyed.push((*start, *id, ty)),
                        other => open.push((
                            at,
                            Use::Key {
                                literal: other.map_or(0, |l| l.id),
                                local: false,
                            },
                        )),
                    }
                }
                ("type_identifier", "qualified_type") => {
                    let package = parent.and_then(|p| node_field(p, "package", src));
                    open.push((at, Use::Package(package.unwrap_or(""))));
                }
                _ => {
                    if (kind, parent_kind) == ("identifier", "type_parameter_declaration") {
                        parameters.extend(up(2).map(|d| d.byte_range()));
                    }
                    // `func (r *R[Slug]) f()` binds one as well.
                    if method.0.contains(&at) && up(1).is_some_and(|a| a.kind() == "type_arguments")
                    {
                        parameters.push(method.1.clone());
                    }
                    let declares = match parent_kind {
                        "type_spec" | "type_alias" => {
                            parent.and_then(|p| p.child_by_field_name("name")) == Some(node)
                        }
                        "expression_list" => up(1).is_some_and(|s| declares_list(s, parent)),
                        _ => false,
                    };
                    let other = Use::Other {
                        kind,
                        parent: parent_kind,
                        declares,
                        local: false,
                    };
                    open.push((at, other));
                }
            }
        });
        GoUses::new(&tree, src, name)
    };
    // Whether `name` at the offset is one that a function binds. A
    // package-level name has the whole file as its range.
    let local = |name: &str, at: usize| {
        scan.bindings.get(name).is_some_and(|all| {
            all.iter()
                .any(|b| b.range.start > 0 && b.range.contains(&at))
        })
    };
    for (at, mut of) in open {
        match &mut of {
            Use::Selector(operand) if local(operand, at) => {
                foreign += 1;
                continue;
            }
            Use::Other { local: bound, .. } => {
                *bound = local(name, at) || parameters.iter().any(|r| r.contains(&at));
            }
            _ => {}
        }
        *unproven.entry(of).or_insert(0) += 1;
    }
    if !keyed.is_empty() {
        let types = struct_types(files, f, keyed.iter().map(|(.., ty)| *ty));
        for (at, literal, ty) in keyed {
            let local = local(ty, at);
            let proven = types
                .get(ty)
                .is_some_and(|t| t.only_structs && (t.package_level || local));
            if proven {
                foreign += 1;
            } else {
                *unproven.entry(Use::Key { literal, local }).or_insert(0) += 1;
            }
        }
    }
    Some((foreign, unproven))
}

/// Whether `statement` declares the names of `list`: `a, b := ..`, also of a
/// `range`, a receive or a type switch. With a plain `=` it uses them.
fn declares_list(statement: Node, list: Option<Node>) -> bool {
    match statement.kind() {
        "short_var_declaration" => statement.child_by_field_name("left") == list,
        "type_switch_statement" => statement.child_by_field_name("alias") == list,
        "range_clause" | "receive_statement" => {
            let mut c = statement.walk();
            statement.child_by_field_name("left") == list
                && statement.children(&mut c).any(|n| n.kind() == ":=")
        }
        _ => false,
    }
}

/// What the declarations of one type name are.
struct Declared {
    /// Each is a struct, and none is a type parameter.
    only_structs: bool,
    /// One is at the top level, so visible in the whole package.
    package_level: bool,
}

/// The declarations of the types `names` in all versions of `f` and of the
/// other files of its package: with all of them, the answer is the same for
/// each version of `f`.
fn struct_types<'n>(
    files: &[FileAnalysis],
    f: &FileAnalysis,
    names: impl Iterator<Item = &'n str>,
) -> HashMap<&'n str, Declared> {
    let mut out: HashMap<&str, Declared> = names
        .map(|n| {
            let none = Declared {
                only_structs: true,
                package_level: false,
            };
            (n, none)
        })
        .collect();
    let dir = f.path.map(go_dir);
    let package = files.iter().filter(|g| {
        g.lang == Language::Go
            && (std::ptr::addr_eq(*g, f) || dir.is_some() && g.path.map(go_dir) == dir)
    });
    for g in package {
        for v in VERSIONS {
            let src = g.src[v];
            if !out.keys().any(|n| src.contains(n)) {
                continue;
            }
            let tree = g.tree(v).filter(|_| g.tree_ok(v));
            let Some(tree) = tree else {
                // It may declare any of them as anything.
                return HashMap::new();
            };
            // The receiver of the method last entered, and the end of its type
            // arguments: `func (r *R[T]) f()` binds a type parameter `T`.
            let mut receiver = 0..0;
            let mut arguments_end = 0;
            walk(&tree, |node| {
                let at = node.start_byte();
                let parameter = match node.kind() {
                    "method_declaration" if std::ptr::addr_eq(g, f) => {
                        receiver = node
                            .child_by_field_name("receiver")
                            .map_or(0..0, |r| r.byte_range());
                        return;
                    }
                    "type_arguments" if receiver.contains(&at) => {
                        arguments_end = arguments_end.max(node.end_byte());
                        return;
                    }
                    "type_identifier" if at < arguments_end => {
                        if let Some(t) = src.get(node.byte_range()).and_then(|n| out.get_mut(n)) {
                            t.only_structs = false;
                        }
                        return;
                    }
                    "type_spec" | "type_alias" => false,
                    "type_parameter_declaration" if std::ptr::addr_eq(g, f) => true,
                    _ => return,
                };
                let mut c = node.walk();
                for name in node.children_by_field_name("name", &mut c) {
                    let Some(t) = src.get(name.byte_range()).and_then(|n| out.get_mut(n)) else {
                        continue;
                    };
                    t.only_structs &= !parameter
                        && node
                            .child_by_field_name("type")
                            .is_some_and(|ty| ty.kind() == "struct_type");
                    t.package_level |= !parameter
                        && node
                            .parent()
                            .and_then(|d| d.parent())
                            .is_some_and(|p| p.kind() == "source_file");
                }
            });
        }
    }
    out
}
