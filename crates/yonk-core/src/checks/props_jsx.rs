//! Part of check 5, [`FindingKind::MissingField`]: one side makes a prop of a
//! React component required, or removes one, while the other side adds a JSX
//! element of it without that prop, or with the removed one (bead
//! yonk-fm93b). Each side builds; the merge does not. The element is in the
//! file that declares the component or in one that imports it by name, as the
//! default, or as the member `N.B` of `import * as N`.
//!
//! Also reported: one side changes the written type of a prop between
//! `string`, `number` and `boolean`, and the other adds an element that passes
//! a literal only the old type takes (bead yonk-1lp83.372). The literals are
//! `x="s"`, `x={"s"}`, a template without `${..}`, `x={1}`, `x={-1}`,
//! `x={true}`, `x={false}` and `x` alone, which is `true`.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The component is a top-level function, or a `const` that is directly a
//!   function, declared once, or a default export without a name that is
//!   directly a function: `export default function (p: P) {}` or
//!   `export default (p: P) => ..`. Its one parameter has a type written in place
//!   or declared once in the same file, as an interface that extends nothing
//!   or an alias of an object type, without type parameters. This holds in
//!   all four versions, which leaves out `forwardRef`, `memo` and `React.FC`.
//! - The component's name has no other meaning in a file that uses it, and
//!   nothing reads a member of it, such as `Button.defaultProps`.
//! - In a file that imports the component's file as `N`, `N` has no other
//!   meaning, and nothing is done with it but to read a named member or what
//!   is allowed for a component, such as to pass it on: `N[k]`, `{ ...N }`,
//!   `<N />` and `N.Button.defaultProps` silence the file.
//! - A default import counts only if the component itself is the declaring
//!   file's one default export: `export default memo(Button)` is not.
//! - A tag that starts with a lowercase letter is a native element, whatever
//!   the file imports under that name.
//! - An element with a spread or type arguments is not judged, and neither is
//!   a file with a `@ts-ignore`, `@ts-expect-error` or `@ts-nocheck`.
//! - `key`, `ref`, `children`, `css`, names with a `-` or `:`, and props with
//!   a default in the parameter's pattern don't count.
//! - A type counts only if it is that one word in all four versions, and a
//!   value only if the element writes the attribute once.
//! - The side that changed the props has no such element left itself.
//!
//! Limits: only `.tsx` files are read. Barrel files, `export * as N`, packages
//! and path aliases are not followed, and neither is a component taken out of
//! a namespace first: `const { B } = N`, `const B = N.B` or `N['B']`. A default
//! export without a name is not read if it is wrapped in a call, a cast or
//! parentheses, or if one of the versions names it. A change inside a declared
//! props type with each member on its own line is not noticed. Files the merge
//! did not change are not seen. A changed type is missed if either side of the
//! change is a union, an alias, a literal type or a type parameter, and so is a
//! value that is no literal, is in parentheses or a cast, or is a bigint.

use super::fields::ts_object_members;
use super::keys_ecma::resolves_to;
use super::{
    mentions, node_field, plain_string, uses_ts, walk, FileAnalysis, Finding, FindingKind,
    MergeSide, BASE, MERGED,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// The name here of a default export without one. It is a reserved word, so no
/// component is called that.
const DEFAULT: &str = "default";

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, out);
        }
    }
}

/// Report elements that the props `side` changed in `files[home]` break.
fn check_home(
    files: &[FileAnalysis],
    home: usize,
    side: MergeSide,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let d = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    // Texts and entities only: most merges stop here, before any tree is read.
    if d.lang != Language::Tsx
        || d.src[x] == d.src[BASE]
        || d.src[MERGED] == d.src[y]
        || !(0..4).all(|v| d.tree_ok(v))
        || !files.iter().any(|f| may_add_element(f, y))
        || !props_may_change(d, x)
    {
        return None;
    }
    let shapes = |v: usize| Some(components(&*d.tree(v)?, d.src[v]));
    let (base, after) = (shapes(BASE)?, shapes(x)?);
    let mut changed: Vec<&str> = after
        .iter()
        .filter(
            |(name, shape)| matches!((shape, base.get(*name)), (Some(a), Some(Some(b))) if a.differs(b)),
        )
        .map(|(&name, _)| name)
        .filter(|name| {
            files.iter().any(|f| {
                may_add_element(f, y)
                    && ((**name != *DEFAULT && mentions(f.src[MERGED], name))
                        || (d.src[MERGED].contains("default") && may_import(f.src[MERGED], d.path)))
            })
        })
        .collect();
    if changed.is_empty() {
        return None;
    }
    changed.sort_unstable();
    let (using, merged) = (shapes(y)?, shapes(MERGED)?);
    for name in changed {
        let (Some(b), Some(a), Some(u), Some(m)) = (
            known(&base, name),
            known(&after, name),
            known(&using, name),
            known(&merged, name),
        ) else {
            continue;
        };
        let (missing, removed) = changes(b, a, u, m);
        let retyped = retyped(b, a, u, m);
        // Judged apart: a break of one kind on `side` itself says nothing
        // about the other kind.
        let groups = [
            (missing, removed, Retyped::new()),
            (Names::new(), Names::new(), retyped),
        ];
        let is_empty =
            |(m, r, t): &(Names, Names, Retyped)| m.is_empty() && r.is_empty() && t.is_empty();
        if groups.iter().all(is_empty) {
            continue;
        }
        let exported = exports(&*d.tree(MERGED)?, d.src[MERGED], name);
        let default = exports_default(&*d.tree(y)?, d.src[y], name)
            && exports_default(&*d.tree(MERGED)?, d.src[MERGED], name);
        for group in groups {
            if is_empty(&group) {
                continue;
            }
            let (missing, removed, retyped) = group;
            let target = Target {
                files,
                home,
                name,
                exported,
                default,
                missing,
                removed,
                retyped,
            };
            // An element that breaks on `side` itself: it was broken before.
            if !(0..files.len()).all(|i| target.broken(i, x).is_some_and(|b| b.count == 0)) {
                continue;
            }
            for (i, f) in files.iter().enumerate() {
                if may_add_element(f, y) {
                    if let Some(broken) = target.added(i, y) {
                        out.push(finding(f.path, d.path, name, side, &broken));
                    }
                }
            }
        }
    }
    Some(())
}

/// Whether version `y` of the file may have added a JSX element to the merge.
fn may_add_element(f: &FileAnalysis, y: usize) -> bool {
    f.lang == Language::Tsx
        && f.src[y] != f.src[BASE]
        && (f.src[MERGED].contains("/>") || f.src[MERGED].contains("</"))
}

/// Whether `src` may import the file at `home` under any local name: it names
/// the file, or the file is the `index` of a directory.
fn may_import(src: &str, home: Option<&str>) -> bool {
    let name = home
        .and_then(|h| h.rsplit('/').next())
        .and_then(|file| file.split('.').next())
        .unwrap_or_default();
    !name.is_empty() && src.contains("import") && (name == "index" || mentions(src, name))
}

/// Whether version `x` has a type, or a function with its props type written
/// in place, that base does not have in the same words.
fn props_may_change(d: &FileAnalysis, x: usize) -> bool {
    let text = |v: usize, span: &std::ops::Range<usize>| d.src[v].get(span.clone());
    let mut candidates = d.entities[x]
        .iter()
        .filter_map(|e| Some((e.kind, text(x, &e.span)?.trim())))
        .filter(|(kind, text)| match kind {
            EntityKind::Type => true,
            EntityKind::Function | EntityKind::Constant => has_inline_type(text),
            _ => false,
        })
        .peekable();
    if candidates.peek().is_none() {
        return false;
    }
    let before: HashSet<&str> = d.entities[BASE]
        .iter()
        .filter_map(|e| text(BASE, &e.span))
        .map(str::trim)
        .collect();
    candidates.any(|(_, text)| !before.contains(text))
}

/// Whether the first parameter in `text` may be `{ .. }: { .. }` or
/// `props: { .. }`.
fn has_inline_type(text: &str) -> bool {
    let Some((_, parameter)) = text.split_once('(') else {
        return false;
    };
    let parameter = parameter.trim_start();
    if parameter.starts_with('{') {
        return parameter.contains("}: {") || parameter.contains("}:{");
    }
    parameter
        .split_once(':')
        .is_some_and(|(_, after)| after.trim_start().starts_with('{'))
}

type Names<'a> = BTreeSet<&'a str>;

/// A type that a prop's annotation names, or that a literal has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Primitive {
    String,
    Number,
    Boolean,
}

impl Primitive {
    fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
        }
    }
}

/// Props whose type changed, with the old and the new one.
type Retyped<'a> = BTreeMap<&'a str, (Primitive, Primitive)>;

/// The components of one version by name; `None` if the props are unknown.
type Shapes<'a> = HashMap<&'a str, Option<Shape<'a>>>;

/// The props of component `name`, if known.
fn known<'s, 'a>(shapes: &'s Shapes<'a>, name: &str) -> Option<&'s Shape<'a>> {
    shapes.get(name)?.as_ref()
}

/// The props of a component.
#[derive(Default)]
struct Shape<'a> {
    all: Names<'a>,
    required: Names<'a>,
    /// Those with a default in the parameter's pattern.
    defaulted: Names<'a>,
    /// The types of those declared once, as just `string`, `number` or
    /// `boolean`.
    types: BTreeMap<&'a str, Primitive>,
}

impl Shape<'_> {
    /// Whether a change from `base` to this can break an element. A type that
    /// is unknown on one side can't.
    fn differs(&self, base: &Shape) -> bool {
        self.all != base.all
            || self.required != base.required
            || self.defaulted != base.defaulted
            || self
                .types
                .iter()
                .any(|(prop, new)| base.types.get(prop).is_some_and(|old| old != new))
    }
}

/// The props that `x` gave another type, in the merge too.
fn retyped<'a>(base: &Shape<'a>, x: &Shape, y: &Shape, merged: &Shape) -> Retyped<'a> {
    base.types
        .iter()
        .filter_map(|(&prop, &old)| {
            let new = *x.types.get(prop)?;
            let kept = y.types.get(prop) == Some(&old) && merged.types.get(prop) == Some(&new);
            (kept && old != new).then_some((prop, (old, new)))
        })
        .collect()
}

/// The props that `x` made required, and those it removed, in the merge too.
fn changes<'a>(
    base: &Shape<'a>,
    x: &Shape<'a>,
    y: &Shape<'a>,
    merged: &Shape<'a>,
) -> (Names<'a>, Names<'a>) {
    let missing = x.required.iter().copied().filter(|p| {
        merged.required.contains(p)
            && !base.required.contains(p)
            && !y.required.contains(p)
            && ![base, x, y, merged].iter().any(|s| s.defaulted.contains(p))
    });
    let removed = base
        .all
        .iter()
        .copied()
        .filter(|p| y.all.contains(p) && !x.all.contains(p) && !merged.all.contains(p));
    (missing.collect(), removed.collect())
}

/// The statements of the module, without `export` and `declare`.
fn declarations(tree: &Tree) -> Vec<Node<'_>> {
    let root = tree.root_node();
    let mut c = root.walk();
    root.named_children(&mut c)
        .filter_map(|mut node| {
            if node.kind() == "export_statement" {
                node = node.child_by_field_name("declaration")?;
            }
            if node.kind() == "ambient_declaration" {
                node = node.named_child(0)?;
            }
            Some(node)
        })
        .collect()
}

/// The function that `statement` exports as the default without a name, if it
/// is one as it is: not in a call, a cast or parentheses.
fn unnamed_default(statement: Node) -> Option<Node> {
    if statement.kind() != "export_statement" || !has_child(statement, "default") {
        return None;
    }
    statement.child_by_field_name("value").filter(|v| {
        matches!(v.kind(), "arrow_function" | "function_expression")
            && v.child_by_field_name("name").is_none()
    })
}

/// The top-level functions with a capitalised name, and their props. A default
/// export without a name is called [`DEFAULT`].
fn components<'a>(tree: &Tree, src: &'a str) -> Shapes<'a> {
    let mut out = Shapes::new();
    let mut add = |named: Node, function: Option<Node>, types: &[Node]| {
        let name = node_field(named, "name", src)
            .filter(|n| n.starts_with(|c: char| c.is_ascii_uppercase()));
        if let Some(name) = name {
            let shape = function.and_then(|f| props(f, types, src));
            out.entry(name).and_modify(|s| *s = None).or_insert(shape);
        }
    };
    let all = declarations(tree);
    for &node in &all {
        match node.kind() {
            "function_declaration" => add(node, Some(node), &all),
            // An overload.
            "function_signature" => add(node, None, &all),
            "lexical_declaration" | "variable_declaration" => {
                let constant = node_field(node, "kind", src) == Some("const");
                let mut c = node.walk();
                for declarator in node.named_children(&mut c) {
                    // An annotation such as `React.FC` says more than the value.
                    let function = declarator.child_by_field_name("value").filter(|v| {
                        constant
                            && declarator.child_by_field_name("type").is_none()
                            && matches!(v.kind(), "arrow_function" | "function_expression")
                    });
                    add(declarator, function, &all);
                }
            }
            _ => {}
        }
    }
    let root = tree.root_node();
    let mut c = root.walk();
    for function in root.named_children(&mut c).filter_map(unnamed_default) {
        let shape = props(function, &all, src);
        out.entry(DEFAULT)
            .and_modify(|s| *s = None)
            .or_insert(shape);
    }
    out
}

/// The props that `function` takes; `None` if they can't be read for certain.
fn props<'a>(function: Node, types: &[Node], src: &'a str) -> Option<Shape<'a>> {
    if function.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let parameters = function.child_by_field_name("parameters")?;
    let mut c = parameters.walk();
    let mut parameters = parameters
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment");
    let parameter = parameters.next()?;
    if parameters.next().is_some()
        || parameter.kind() != "required_parameter"
        || parameter.child_by_field_name("value").is_some()
    {
        return None;
    }
    let pattern = parameter.child_by_field_name("pattern")?;
    let mut shape = Shape::default();
    match pattern.kind() {
        "identifier" => {}
        "object_pattern" => shape.defaulted = defaulted(pattern, src)?,
        _ => return None,
    }
    let annotation = parameter.child_by_field_name("type")?;
    let mut c = annotation.walk();
    let written = annotation
        .named_children(&mut c)
        .find(|n| n.kind() != "comment")?;
    let body = match written.kind() {
        "object_type" => written,
        "type_identifier" => declared_body(src.get(written.byte_range())?, types, src)?,
        _ => return None,
    };
    for member in ts_object_members(body, src) {
        let name = member.name.filter(|n| !n.contains('\\'))?;
        if matches!(name, "key" | "ref" | "children" | "css") || name.contains(['-', ':']) {
            continue;
        }
        if !shape.all.insert(name) {
            shape.types.remove(name);
        } else if let Some(primitive) = written_type(member.node, src) {
            shape.types.insert(name, primitive);
        }
        if member.required {
            shape.required.insert(name);
        }
    }
    Some(shape)
}

/// The type of the property `member`, if it is just `string`, `number` or
/// `boolean`.
fn written_type(member: Node, src: &str) -> Option<Primitive> {
    if member.kind() != "property_signature" {
        return None;
    }
    let written = only_child(member.child_by_field_name("type")?)?;
    if written.kind() != "predefined_type" {
        return None;
    }
    match src.get(written.byte_range())? {
        "string" => Some(Primitive::String),
        "number" => Some(Primitive::Number),
        "boolean" => Some(Primitive::Boolean),
        _ => None,
    }
}

/// The one named child of `node` that is not a comment.
fn only_child(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let mut children = node
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment");
    let child = children.next()?;
    children.next().is_none().then_some(child)
}

/// The type of the literal that a JSX attribute passes; `None` for any other
/// value.
fn literal(attribute: Node, src: &str) -> Option<Primitive> {
    let mut c = attribute.walk();
    let value = attribute
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment")
        .nth(1);
    let Some(value) = value else {
        // `<A x />` passes `true`.
        return (!has_child(attribute, "=")).then_some(Primitive::Boolean);
    };
    let value = match value.kind() {
        "string" => return Some(Primitive::String),
        "jsx_expression" => only_child(value)?,
        _ => return None,
    };
    let is_number = |n: Node| {
        // `1n` is a bigint.
        n.kind() == "number" && src.get(n.byte_range()).is_some_and(|t| !t.ends_with('n'))
    };
    match value.kind() {
        "string" => Some(Primitive::String),
        "template_string" if !has_child(value, "template_substitution") => Some(Primitive::String),
        "true" | "false" => Some(Primitive::Boolean),
        "number" if is_number(value) => Some(Primitive::Number),
        "unary_expression" if node_field(value, "operator", src) == Some("-") => value
            .child_by_field_name("argument")
            .filter(|n| is_number(*n))
            .map(|_| Primitive::Number),
        _ => None,
    }
}

/// The body of the one interface or object type alias called `name`.
fn declared_body<'t>(name: &str, types: &[Node<'t>], src: &str) -> Option<Node<'t>> {
    let mut named = types.iter().filter(|t| {
        matches!(
            t.kind(),
            "interface_declaration"
                | "type_alias_declaration"
                | "class_declaration"
                | "abstract_class_declaration"
                | "enum_declaration"
        ) && node_field(**t, "name", src) == Some(name)
    });
    let declared = named.next()?;
    if named.next().is_some() || declared.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    match declared.kind() {
        "interface_declaration" if !has_child(*declared, "extends_type_clause") => {
            declared.child_by_field_name("body")
        }
        "type_alias_declaration" => declared
            .child_by_field_name("value")
            .filter(|v| v.kind() == "object_type"),
        _ => None,
    }
}

/// The props that an object pattern gives a default: `{ a = 1, b: c = 2 }`.
fn defaulted<'a>(pattern: Node, src: &'a str) -> Option<Names<'a>> {
    let mut out = Names::new();
    let mut c = pattern.walk();
    for entry in pattern.named_children(&mut c) {
        match entry.kind() {
            "object_assignment_pattern" => {
                out.insert(node_field(entry, "left", src)?);
            }
            "pair_pattern" => {
                let value = entry.child_by_field_name("value")?;
                if value.kind() == "assignment_pattern" {
                    let key = entry.child_by_field_name("key")?;
                    out.insert(match key.kind() {
                        "property_identifier" => src.get(key.byte_range())?,
                        _ => plain_string(key, src)?,
                    });
                }
            }
            _ => {}
        }
    }
    Some(out)
}

/// Elements that don't fit the changed props.
#[derive(Default)]
struct Broken<'a> {
    count: usize,
    /// Props that some of them lack.
    without: Names<'a>,
    /// Removed props that some of them pass.
    with: Names<'a>,
    /// Props that some of them pass a literal of the old type.
    retyped: Retyped<'a>,
    /// The tag of the first of them, as written.
    tag: Option<&'a str>,
}

/// Component `name`, which `files[home]` declares; [`DEFAULT`] if it has none.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// The merged home file exports it under its name.
    exported: bool,
    /// It is the default export of the home file, in `y` and in the merge.
    default: bool,
    missing: Names<'f>,
    removed: Names<'f>,
    retyped: Retyped<'f>,
}

impl<'f> Target<'f, '_> {
    /// The broken elements of merged file `i`, if version `y` added some.
    fn added(&self, i: usize, y: usize) -> Option<Broken<'f>> {
        let merged = self.broken(i, MERGED).filter(|b| b.count > 0)?;
        (self.broken(i, y)?.count > self.broken(i, BASE)?.count).then_some(merged)
    }

    /// The broken elements in version `v` of file `i`; `None` if the file
    /// can't be judged.
    fn broken(&self, i: usize, v: usize) -> Option<Broken<'f>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        let mut out = Broken::default();
        if f.lang != Language::Tsx || (i != self.home && !self.exported && !self.default) {
            return Some(out);
        }
        // Its own file has no name for it that an element could use.
        let unnamed = self.name == DEFAULT;
        if unnamed && i == self.home {
            return Some(out);
        }
        // A default import may bind any name.
        let home = self.files.get(self.home)?.path;
        let renamed = i != self.home && self.default && may_import(src, home);
        if !renamed && (unnamed || !mentions(src, self.name)) {
            return Some(out);
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let (mut names, mut spaces) = (Vec::new(), Vec::new());
        if i == self.home {
            names.push(self.name);
        } else {
            for import in imports(tree, src, self.name, self.exported, self.default) {
                if self.is_home(f.path, import.source) {
                    names.push(import.local);
                    if import.is_space {
                        spaces.push(import.local);
                    }
                }
            }
        }
        // Without a name that an element can use, there is nothing to judge.
        if spaces.is_empty() && names.iter().all(|local| is_native(local)) {
            return Some(out);
        }
        if ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"]
            .iter()
            .any(|t| src.contains(t))
        {
            return None;
        }
        let mut known = true;
        let mut declared = 0;
        let mut imported = HashSet::new();
        walk(tree, |mut node| {
            if !known || !is_name(node, src, &names) {
                return;
            }
            let Some(mut parent) = node.parent() else {
                return;
            };
            if src
                .get(node.byte_range())
                .is_some_and(|t| spaces.contains(&t))
            {
                match parent.kind() {
                    "member_expression" if is_field(parent, "object", node) => {
                        if !self.is_member(node_field(parent, "property", src)) {
                            return;
                        }
                        // `N.B` is the component: judge it like a name of it.
                        let Some(around) = parent.parent() else {
                            return;
                        };
                        (node, parent) = (parent, around);
                    }
                    // A type: `N.Props`.
                    "nested_type_identifier" => return,
                    // `<N />` is no component of the module.
                    "jsx_opening_element" | "jsx_self_closing_element" => {
                        known = false;
                        return;
                    }
                    _ => {}
                }
            }
            match parent.kind() {
                "jsx_opening_element" | "jsx_self_closing_element" => {
                    self.judge(parent, src, &mut out);
                }
                _ if is_declaration(parent, node) => {
                    declared += 1;
                    known = i == self.home && declared == 1 && is_top_level(parent);
                }
                // A clean merge can bind one name twice, from two modules.
                _ if is_import(parent, node) => {
                    known = i != self.home && imported.insert(src.get(node.byte_range()));
                }
                _ => known = is_harmless(parent, node),
            }
        });
        known.then_some(out)
    }

    /// Whether `member` of a namespace of the home file is the component.
    fn is_member(&self, member: Option<&str>) -> bool {
        (self.exported && member == Some(self.name)) || (self.default && member == Some("default"))
    }

    /// Add `element` to `out` if it does not fit the changed props.
    fn judge(&self, element: Node, src: &'f str, out: &mut Broken<'f>) {
        if element.child_by_field_name("type_arguments").is_some() {
            return;
        }
        let tag = element.child_by_field_name("name");
        // `<ui.B>` is never native.
        if tag.is_some_and(|t| t.kind() == "identifier")
            && node_field(element, "name", src).is_some_and(is_native)
        {
            return;
        }
        let tag = tag.map(|n| n.id());
        let mut passed: HashMap<&str, Option<Primitive>> = HashMap::new();
        let mut c = element.walk();
        for child in element.named_children(&mut c) {
            match child.kind() {
                "jsx_attribute" => {
                    let name = child.named_child(0).and_then(|n| src.get(n.byte_range()));
                    if let Some(name) = name {
                        // Of two values for one prop, neither is certain.
                        passed
                            .entry(name)
                            .and_modify(|value| *value = None)
                            .or_insert_with(|| literal(child, src));
                    }
                }
                "comment" => {}
                _ if Some(child.id()) == tag => {}
                _ => return, // A spread may pass anything.
            }
        }
        let without = self.missing.iter().filter(|p| !passed.contains_key(*p));
        let with = self.removed.iter().filter(|p| passed.contains_key(*p));
        let mut wrong = self
            .retyped
            .iter()
            .filter(|(p, (old, _))| passed.get(*p) == Some(&Some(*old)))
            .map(|(&p, &types)| (p, types))
            .peekable();
        if without.clone().chain(with.clone()).next().is_some() || wrong.peek().is_some() {
            out.count += 1;
            out.tag = out.tag.or(node_field(element, "name", src));
            out.without.extend(without);
            out.with.extend(with);
            out.retyped.extend(wrong);
        }
    }

    /// Whether `source`, imported in the file at `importer`, is the declaring
    /// file and no other file of the merge.
    fn is_home(&self, importer: Option<&str>, source: &str) -> bool {
        let names = |f: &FileAnalysis| {
            uses_ts(f.lang) && resolves_to(importer, source, f.path) == Some(true)
        };
        self.files.get(self.home).is_some_and(names)
            && self.files.iter().filter(|f| names(f)).count() == 1
    }
}

/// Whether JSX reads the tag `name` as a native element, such as `<link>`, even
/// where a binding has that name.
fn is_native(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
}

/// Whether `node` is one of `names` as a value, or the name of a class, which
/// TypeScript's grammar makes a type.
fn is_name(node: Node, src: &str, names: &[&str]) -> bool {
    let kind = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => node.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "class_declaration" | "abstract_class_declaration" | "class"
            )
        }),
        _ => false,
    };
    kind && src
        .get(node.byte_range())
        .is_some_and(|t| names.contains(&t))
}

/// Whether `node` is the name that the function or variable `parent` declares.
fn is_declaration(parent: Node, node: Node) -> bool {
    matches!(
        parent.kind(),
        "function_declaration" | "variable_declarator"
    ) && is_field(parent, "name", node)
}

/// Whether `node` is the local name that an import binds, as the default, as a
/// namespace or in the specifier `parent`.
fn is_import(parent: Node, node: Node) -> bool {
    match parent.kind() {
        "import_clause" | "namespace_import" => true,
        "import_specifier" => {
            let alias = parent.child_by_field_name("alias");
            alias.map_or(true, |a| a.id() == node.id())
        }
        _ => false,
    }
}

/// Whether the mention `node` of a component neither binds the name again nor
/// can change the component.
fn is_harmless(parent: Node, node: Node) -> bool {
    match parent.kind() {
        "variable_declarator" | "export_statement" => is_field(parent, "value", node),
        "jsx_closing_element"
        | "import_specifier"
        | "export_specifier"
        | "arguments"
        | "array"
        | "pair"
        | "return_statement"
        | "jsx_expression"
        | "type_query" => true,
        _ => false,
    }
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == kind);
    found
}

/// Whether the function declaration or declarator `node` is a statement of the
/// module, exported or not.
fn is_top_level(node: Node) -> bool {
    let statement = match node.kind() {
        "variable_declarator" => node.parent(),
        _ => Some(node),
    };
    let around = match statement.and_then(|s| s.parent()) {
        Some(e) if e.kind() == "export_statement" => e.parent(),
        around => around,
    };
    around.is_some_and(|p| p.kind() == "program")
}

/// Whether the module exports its own `name` under that name.
fn exports(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter(|n| {
            n.kind() == "export_statement"
                && n.child_by_field_name("source").is_none()
                && !has_child(*n, "default")
        })
        .any(|statement| {
            let mut c = statement.walk();
            let found = statement.named_children(&mut c).any(|part| {
                let item = match part.kind() {
                    "function_declaration" => return node_field(part, "name", src) == Some(name),
                    "lexical_declaration" => "variable_declarator",
                    "export_clause" => "export_specifier",
                    _ => return false,
                };
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == item
                        && n.child_by_field_name("alias").is_none()
                        && node_field(n, "name", src) == Some(name)
                });
                found
            });
            found
        });
    found
}

/// Whether the module's one default export is its own `name`, or a function
/// without a name for [`DEFAULT`], as it is: not wrapped in a call, and not
/// from another module.
fn exports_default(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    // The local name of each default export; `None` if it has none.
    let mut defaults: Vec<Option<&str>> = Vec::new();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "export_statement" {
            continue;
        }
        if has_child(statement, "default") {
            let declared = statement
                .child_by_field_name("declaration")
                .filter(|d| d.kind() == "function_declaration")
                .and_then(|d| node_field(d, "name", src));
            let value = statement
                .child_by_field_name("value")
                .filter(|v| v.kind() == "identifier")
                .and_then(|v| src.get(v.byte_range()));
            let unnamed = unnamed_default(statement).map(|_| DEFAULT);
            defaults.push(declared.or(value).or(unnamed));
            continue;
        }
        let own = statement.child_by_field_name("source").is_none() && !is_type_only(statement);
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            if clause.kind() != "export_clause" {
                continue;
            }
            let mut c = clause.walk();
            for spec in clause.named_children(&mut c) {
                let local = node_field(spec, "name", src);
                if node_field(spec, "alias", src).or(local) == Some("default") {
                    defaults.push(local.filter(|_| own && !is_type_only(spec)));
                }
            }
        }
    }
    defaults == [Some(name)]
}

/// Whether an import, an export or a specifier in one is marked `type`.
fn is_type_only(node: Node) -> bool {
    has_child(node, "type") || has_child(node, "typeof")
}

/// A local name that an import binds.
struct Import<'a> {
    local: &'a str,
    /// The module it comes from.
    source: &'a str,
    /// It is the whole module: `import * as local`.
    is_space: bool,
}

/// The local names that a file's imports of `name` bind: `import { name }` and
/// `import { name as local }` if `named`, `import local` and
/// `import { default as local }` if `default`, and every `import * as local`.
fn imports<'a>(
    tree: &Tree,
    src: &'a str,
    name: &str,
    named: bool,
    default: bool,
) -> Vec<Import<'a>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
            .unwrap_or_default();
        let import = |local, is_space| Import {
            local,
            source,
            is_space,
        };
        let type_only = is_type_only(statement);
        let default = default && !type_only;
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            if clause.kind() != "import_clause" {
                continue;
            }
            let mut c = clause.walk();
            for part in clause.named_children(&mut c) {
                if part.kind() == "identifier" && default {
                    out.extend(src.get(part.byte_range()).map(|l| import(l, false)));
                }
                let mut c = part.walk();
                if part.kind() == "namespace_import" && !type_only {
                    let local = part
                        .named_children(&mut c)
                        .find(|n| n.kind() == "identifier")
                        .and_then(|n| src.get(n.byte_range()));
                    out.extend(local.map(|l| import(l, true)));
                    continue;
                }
                for spec in part.named_children(&mut c) {
                    if spec.kind() != "import_specifier" {
                        continue;
                    }
                    let imported = node_field(spec, "name", src);
                    let alias = node_field(spec, "alias", src);
                    let local = if named && imported == Some(name) {
                        alias.or(imported)
                    } else if default && imported == Some("default") && !is_type_only(spec) {
                        alias
                    } else {
                        None
                    };
                    out.extend(local.map(|l| import(l, false)));
                }
            }
        }
    }
    out
}

/// The finding for the file at `path` about component `name` of the file at
/// `home`.
fn finding(
    path: Option<&str>,
    home: Option<&str>,
    name: &str,
    side: MergeSide,
    broken: &Broken,
) -> Finding {
    let (component, tag) = if name == DEFAULT {
        let home = home.unwrap_or_default();
        let tag = broken.tag.unwrap_or(name);
        (format!("the default export of `{home}`"), tag)
    } else {
        (format!("`{name}`"), name)
    };
    let report = |change: String, element: String| Finding {
        path: path.map(str::to_string),
        kind: FindingKind::MissingField,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} {change}, but {} added `<{tag}>` {element}",
            side.name(),
            side.other().name(),
        ),
    };
    if !broken.retyped.is_empty() {
        let props = if broken.retyped.len() == 1 {
            "prop"
        } else {
            "props"
        };
        let changes = broken.retyped.iter().map(|(prop, (old, new))| {
            format!("`{prop}` from `{}` to `{}`", old.name(), new.name())
        });
        let values = broken
            .retyped
            .iter()
            .map(|(prop, (old, _))| format!("a {} as `{prop}`", old.name()));
        return report(
            format!(
                "changed the type of {props} {} in {component}",
                joined(changes)
            ),
            format!("with {}", joined(values)),
        );
    }
    let (without, with) = (listed(&broken.without), listed(&broken.with));
    let required = if broken.without.len() == 1 {
        format!("made {without} a required prop of {component}")
    } else {
        format!("made {without} required props of {component}")
    };
    let props = if broken.with.len() == 1 {
        "prop"
    } else {
        "props"
    };
    let it = |n: &Names| if n.len() == 1 { "it" } else { "them" };
    let (change, element) = match (broken.without.is_empty(), broken.with.is_empty()) {
        (false, true) => (required, format!("without {}", it(&broken.without))),
        (true, _) => (
            format!("removed the {props} {with} of {component}"),
            format!("with {}", it(&broken.with)),
        ),
        (false, false) => (
            format!("{required} and removed {with}"),
            format!("without {without} and with {with}"),
        ),
    };
    report(change, element)
}

/// `` `a`, `b` and `c` ``.
fn listed(names: &Names) -> String {
    joined(names.iter().map(|name| format!("`{name}`")))
}

/// `a, b and c`.
fn joined(parts: impl ExactSizeIterator<Item = String>) -> String {
    let last = parts.len().saturating_sub(1);
    let mut out = String::new();
    for (i, part) in parts.enumerate() {
        if i > 0 {
            out.push_str(if i == last { " and " } else { ", " });
        }
        out.push_str(&part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The most source bytes parsed again at once by this check, and its
    /// findings.
    fn cost(files: &[FileVersions]) -> (usize, Vec<Finding>) {
        let files: Vec<_> = files
            .iter()
            .map(|f| analyze_file(f, false).unwrap())
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &mut out));
        (peak, out)
    }

    #[test]
    fn no_tree_is_read_unless_the_props_changed() {
        const BASE_A: &str = "export function B(p: { a: number }) {\n  return null;\n}\n";
        const EDITED: &str = "export function B(p: { a: number }) {\n  return 1;\n}\n";
        const REQUIRED: &str =
            "export function B(p: { a: number; b: number }) {\n  return null;\n}\n";
        let user = format!(
            "import * as N from './a';\nexport const u = () => <N.B a={{1}} />;\n{}",
            "// A line that makes this file larger than the others.\n".repeat(20)
        );
        assert!(user.len() > 4 * REQUIRED.len());
        let a = |base: &'static str, ours: &'static str| FileVersions {
            path: "a.tsx",
            base,
            ours,
            theirs: base,
            merged: ours,
        };
        let u = FileVersions {
            path: "u.tsx",
            base: "",
            ours: "",
            theirs: &user,
            merged: &user,
        };
        // An edit outside the props' type, with the type in a declaration of
        // its own: no tree is read.
        const NAMED: &str =
            "type P = { a: number };\nexport function B(p: P) {\n  return null;\n}\n";
        const NAMED_EDITED: &str =
            "type P = { a: number };\nexport function B(p: P) {\n  return 1;\n}\n";
        let (peak, found) = cost(&[a(NAMED, NAMED_EDITED), u]);
        assert_eq!((peak, found.len()), (0, 0), "only the body changed");
        // With the type written in place, only the home file is read.
        let (peak, found) = cost(&[a(BASE_A, EDITED), u]);
        assert!(peak < user.len(), "the user's tree was read");
        assert_eq!(found.len(), 0);
        // The counter does see the user's tree when there is something to find.
        let (peak, found) = cost(&[a(BASE_A, REQUIRED), u]);
        assert_eq!(found.len(), 1);
        assert!(peak >= user.len());
    }

    #[test]
    fn a_type_that_gets_wider_costs_no_more() {
        const NUMBER: &str = "export function B(p: { a: number }) {\n  return null;\n}\n";
        const UNION: &str = "export function B(p: { a: number | string }) {\n  return null;\n}\n";
        const STRING: &str = "export function B(p: { a: string }) {\n  return null;\n}\n";
        let user = format!(
            "import {{ B }} from './a';\nexport const u = () => <B a={{1}} />;\n{}",
            "// A line that makes this file larger than the others.\n".repeat(20)
        );
        assert!(user.len() > 4 * UNION.len());
        let versions = |ours: &'static str| {
            let a = FileVersions {
                path: "a.tsx",
                base: NUMBER,
                ours,
                theirs: NUMBER,
                merged: ours,
            };
            let u = FileVersions {
                path: "u.tsx",
                base: "",
                ours: "",
                theirs: &user,
                merged: &user,
            };
            cost(&[a, u])
        };
        let (peak, found) = versions(UNION);
        assert!(peak < user.len(), "the user's tree was read");
        assert_eq!(found.len(), 0);
        let (peak, found) = versions(STRING);
        assert_eq!(found.len(), 1);
        assert!(peak >= user.len());
    }

    #[test]
    fn an_unnamed_default_export_costs_no_more() {
        let user = format!(
            "import A from './a';\nexport const u = () => <A a={{1}} />;\n{}",
            "// A line that makes this file larger than the others.\n".repeat(20)
        );
        let a = |base: &'static str, ours: &'static str| FileVersions {
            path: "a.tsx",
            base,
            ours,
            theirs: base,
            merged: ours,
        };
        let u = FileVersions {
            path: "u.tsx",
            base: "",
            ours: "",
            theirs: &user,
            merged: &user,
        };
        const DEFAULT_NAMED: &str =
            "type P = { a: number };\nexport default function (p: P) {\n  return null;\n}\n";
        const DEFAULT_NAMED_EDITED: &str =
            "type P = { a: number };\nexport default function (p: P) {\n  return 1;\n}\n";
        let (peak, found) = cost(&[a(DEFAULT_NAMED, DEFAULT_NAMED_EDITED), u]);
        assert_eq!((peak, found.len()), (0, 0), "only the body changed");
        const ARROW: &str = "export default (p: { a: number }) => null;\n";
        const ARROW_EDITED: &str = "export default (p: { a: number }) => 1;\n";
        const ARROW_REQUIRED: &str = "export default (p: { a: number; b: number }) => null;\n";
        let (peak, found) = cost(&[a(ARROW, ARROW_EDITED), u]);
        assert!(peak < user.len(), "the user's tree was read");
        assert_eq!(found.len(), 0);
        let (peak, found) = cost(&[a(ARROW, ARROW_REQUIRED), u]);
        assert_eq!(found.len(), 1);
        assert!(peak >= user.len());
        // A file that has the word `default` but does not import it is not read.
        let other =
            user.replace("'./a'", "'./other'").replace("a={1}", "z={1}") + "export default u;\n";
        assert!(other.len() > 4 * ARROW_REQUIRED.len());
        let other = FileVersions {
            theirs: &other,
            merged: &other,
            ..u
        };
        let (peak, found) = cost(&[a(ARROW, ARROW_REQUIRED), other]);
        assert!(peak < other.merged.len(), "the other file's tree was read");
        assert_eq!(found.len(), 0);
    }
}
