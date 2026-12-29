//! Part of check 5, [`FindingKind::MissingField`]: one side makes a key of a
//! function's object parameter required, `f({ a, b }: { a: T; b: T })`, while
//! the other side adds a call whose object literal lacks it, `f({ a: 1 })`
//! (bead yonk-qlrmh). Each side builds; the merge does not. The call is in the
//! file that declares the function or in one that imports it, by name or as
//! the default export. The same goes for a method, `s.run({ a: 1 })`, of a
//! class that the file with the call declares or imports (bead yonk-1lp83.62).
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is a top-level declaration, or a `const` without a type
//!   that is directly a function. It is declared once (no overloads), has no
//!   type parameters and takes the same number of parameters in all four
//!   versions.
//! - The parameter's type is an object type written in place, with plain keys
//!   only. A key that the parameter's pattern gives a default doesn't count.
//! - The argument is an object literal without a spread, or a computed,
//!   numeric or escaped key, and no argument before it is a spread. A call
//!   with type arguments is not judged.
//! - Every mention of the name in the file with the call is on a short list
//!   of uses that can't give it another meaning there ([`is_harmless`]).
//! - The import is a relative path that names one file of the merge. For a
//!   default import or a class, no file outside the merge may win over it
//!   either ([`before_index`]).
//! - A default import counts only if the module has one default export, which
//!   is the function or class by its name.
//! - The file turns off no type errors (`@ts-ignore` and the like).
//! - The side that changed the parameter has no such call left itself.
//!
//! For a method also:
//!
//! - The class is the only thing of its name in its file, a module without a
//!   `this is T` type, and has no base class. It declares the member once: a
//!   public method that is not static, optional, decorated or an accessor.
//! - The class's name means the class everywhere in the file with the call
//!   ([`is_class_use`]).
//! - The receiver is a parameter, `const` or `let` annotated with exactly the
//!   class, and nothing in its scope may rebind its name or narrow its type to
//!   a subclass, whose method may take less ([`is_plain_read`]). Or it is
//!   `new S()` itself (bead yonk-1lp83.348), of a class that is not abstract,
//!   has no private or protected constructor ([`is_constructible`]) and is not
//!   imported as a type only.
//! - The side that changed the method has no call of any method of that name
//!   in the file that lacks the key, whatever its receiver: the other side may
//!   only have annotated or renamed that one.
//!
//! Limits: a named type is left to the fields check. Not seen are namespace
//! imports, `import { default as f }`, `export { f as default }`, default
//! exports without a name, re-exports, path aliases, JavaScript callers and
//! files outside the merge. Of methods, these are missed: calls on `this`, on
//! a receiver without an annotation, also after `const s = new S()`, on one
//! that is also compared or passed to a call, on `new ns.S()`, on a cast, on
//! `new S()` of a class with a hidden constructor, which its own methods may
//! write, and methods of a class with a base class.
//!
//! Which function or method changed is read from the entities' headers, so a
//! merge without such a change walks no tree and parses nothing again.
//!
//! The helpers for classes and receivers mirror those of `member_kind_ecma.rs`.

use super::fields::ts_object_members;
use super::keys_ecma::resolves_to;
use super::moved_import_ecma::before_index;
use super::{
    def_texts, mentions, node_field, plain_string, strip_dup_suffix, unwrapped, uses_ts, walk,
    FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::entity_diff::header;
use crate::{Entity, EntityKind, Language};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The longest call, in characters, that a message quotes in full.
const MAX_QUOTED: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, out);
            check_methods(files, opaque, home, side, out);
        }
    }
}

/// Whether `lang` checks the types of arguments.
fn is_typed(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// Report calls that the keys `side` made required in `files[home]` break.
fn check_home(
    files: &[FileAnalysis],
    home: usize,
    side: MergeSide,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let f = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    // Texts and entities only: most merges stop here, before any tree is read.
    let names = candidates(files, f, x, y, |e| {
        matches!(e.kind, EntityKind::Function | EntityKind::Constant)
    });
    if names.is_empty() {
        return None;
    }
    let shapes = |v: usize| Some(functions(&*f.tree(v)?, f.src[v], &names));
    let (base, after) = (shapes(BASE)?, shapes(x)?);
    let may_change = names.iter().any(
        |name| matches!((known(&base, name), known(&after, name)), (Some(b), Some(a)) if a != b),
    );
    if !may_change {
        return None;
    }
    let (using, merged) = (shapes(y)?, shapes(MERGED)?);
    for name in names {
        let (Some(b), Some(a), Some(u), Some(m)) = (
            known(&base, name),
            known(&after, name),
            known(&using, name),
            known(&merged, name),
        ) else {
            continue;
        };
        let missing = newly_required(b, a, u, m);
        if missing.is_empty() {
            continue;
        }
        Target::new(files, home, name, None, y, missing)?.report(side, out);
    }
    Some(())
}

/// Report calls that the keys `side` made required in the methods of
/// `files[home]` break.
fn check_methods(
    files: &[FileAnalysis],
    opaque: &[&str],
    home: usize,
    side: MergeSide,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let f = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    let names = candidates(files, f, x, y, |e| e.kind == EntityKind::Method);
    for name in names {
        let Some((class, member)) = name.split_once('.') else {
            continue;
        };
        if may_be_elsewhere(files, opaque, class) {
            continue;
        }
        let known = |v: usize| method_parameters(&*f.tree(v)?, f.src[v], class, member);
        let (Some(b), Some(a)) = (known(BASE), known(x)) else {
            continue;
        };
        if a == b {
            continue;
        }
        let (Some(u), Some(m)) = (known(y), known(MERGED)) else {
            continue;
        };
        let missing = newly_required(&b, &a, &u, &m);
        if !missing.is_empty() {
            Target::new(files, home, name, Some((class, member)), y, missing)?.report(side, out);
        }
    }
    Some(())
}

/// Whether a file that can't be read, or one that adds to other modules, may
/// say more about the class `name`.
fn may_be_elsewhere(files: &[FileAnalysis], opaque: &[&str], name: &str) -> bool {
    opaque.iter().any(|text| mentions(text, name))
        || files.iter().any(|f| {
            let text = f.src[MERGED];
            (text.contains("declare module") || text.contains("declare global"))
                && mentions(text, name)
        })
}

/// The functions of `f`, or its methods as `Class.member`, that are of `kind`,
/// whose header version `x` changed to one with an object type, and that
/// version `y` may have added a call of.
fn candidates<'f>(
    files: &[FileAnalysis],
    f: &'f FileAnalysis,
    x: usize,
    y: usize,
    kind: impl Fn(&Entity) -> bool,
) -> BTreeSet<&'f str> {
    if !is_typed(f.lang)
        || f.src[x] == f.src[BASE]
        || f.src[MERGED] == f.src[y]
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return BTreeSet::new();
    }
    let changed = |name: &str| {
        let (before, after) = (def_texts(f, BASE, name), def_texts(f, x, name));
        let ([before], [after]) = (before.as_slice(), after.as_slice()) else {
            return false;
        };
        if before == after {
            return false;
        }
        let after = header(f.lang, after);
        has_object_type(&after) && header(f.lang, before) != after
    };
    let may_be_called = |name: &str| {
        // A default import may call it, or its class, by another name.
        let (owner, member) = match name.split_once('.') {
            Some((class, member)) if is_identifier(class) && is_identifier(member) => {
                (class, Some(member))
            }
            Some(_) => return false,
            None => (name, None),
        };
        let mut is_default = None;
        files.iter().any(|g| {
            is_typed(g.lang)
                && g.src[y] != g.src[BASE]
                && [y, MERGED].iter().all(|&v| {
                    let src = g.src[v];
                    member.map_or(true, |m| mentions(src, m))
                        && (mentions(src, owner)
                            || (may_import(src, f.path)
                                && *is_default
                                    .get_or_insert_with(|| may_be_default(f.src[MERGED], owner))))
                })
        })
    };
    f.entities[x]
        .iter()
        .filter(|e| kind(e))
        .map(|e| strip_dup_suffix(&e.name))
        .filter(|name| changed(name) && may_be_called(name))
        .collect()
}

fn is_identifier(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Whether the text `src` may import the file at `path`: it contains that
/// file's name, unless the file is the index of a directory.
fn may_import(src: &str, path: Option<&str>) -> bool {
    let Some(path) = path else {
        return false;
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    src.contains("import") && (stem == "index" || src.contains(stem))
}

/// Whether the text `src` may export `name` as the default.
fn may_be_default(src: &str, name: &str) -> bool {
    src.split("export default").skip(1).any(|rest| {
        let end = rest.find(['(', '{', ';', '\n']).unwrap_or(rest.len());
        rest.get(..end).is_some_and(|head| mentions(head, name))
    })
}

/// Whether a `{` follows a `:` in `header`, as in `p: { a: number }`.
fn has_object_type(header: &str) -> bool {
    header
        .split(':')
        .skip(1)
        .any(|after| after.trim_start().starts_with('{'))
}

type Names<'a> = BTreeSet<&'a str>;

/// The keys of one object parameter.
#[derive(Default, PartialEq, Eq)]
struct Shape<'a> {
    required: Names<'a>,
    /// Those with a default in the parameter's pattern.
    defaulted: Names<'a>,
}

/// One entry per parameter; `None` if its keys are unknown.
type Parameters<'a> = Vec<Option<Shape<'a>>>;

/// The functions of one version by name; `None` if one can't be judged.
type Functions<'a> = HashMap<&'a str, Option<Parameters<'a>>>;

/// The parameters of function `name`, if known.
fn known<'s, 'a>(functions: &'s Functions<'a>, name: &str) -> Option<&'s Parameters<'a>> {
    functions.get(name)?.as_ref()
}

/// The keys that `x` made required, in the merge too, by parameter position.
fn newly_required<'a>(
    base: &Parameters<'a>,
    x: &Parameters<'a>,
    y: &Parameters<'a>,
    merged: &Parameters<'a>,
) -> BTreeMap<usize, Names<'a>> {
    if [base, y, merged].iter().any(|p| p.len() != x.len()) {
        return BTreeMap::new();
    }
    let positions = base.iter().zip(x).zip(y.iter().zip(merged)).enumerate();
    positions
        .filter_map(|(i, ((b, x), (y, m)))| {
            let (b, x, y, m) = (b.as_ref()?, x.as_ref()?, y.as_ref()?, m.as_ref()?);
            let names: Names = x
                .required
                .iter()
                .copied()
                .filter(|k| {
                    m.required.contains(k)
                        && !b.required.contains(k)
                        && !y.required.contains(k)
                        && ![b, x, y, m].iter().any(|s| s.defaulted.contains(k))
                })
                .collect();
            (!names.is_empty()).then_some((i, names))
        })
        .collect()
}

/// The top-level functions of the module that are in `names`.
fn functions<'a>(tree: &Tree, src: &'a str, names: &BTreeSet<&str>) -> Functions<'a> {
    let mut out = Functions::new();
    let mut add = |named: Node, function: Option<Node>| {
        if let Some(name) = node_field(named, "name", src).filter(|n| names.contains(n)) {
            let found = function.and_then(|f| parameters(f, src));
            // A name declared twice is not known.
            out.entry(name).and_modify(|p| *p = None).or_insert(found);
        }
    };
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let node = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(node) = node else {
            continue;
        };
        match node.kind() {
            "function_declaration" => add(node, Some(node)),
            // An overload.
            "function_signature" => add(node, None),
            "lexical_declaration" | "variable_declaration" => {
                let constant = node_field(node, "kind", src) == Some("const");
                let mut c = node.walk();
                for declarator in node.named_children(&mut c) {
                    // An annotation says more than the value.
                    let function = declarator.child_by_field_name("value").filter(|v| {
                        constant
                            && declarator.child_by_field_name("type").is_none()
                            && matches!(v.kind(), "arrow_function" | "function_expression")
                    });
                    add(declarator, function);
                }
            }
            _ => {}
        }
    }
    out
}

/// The parameters that callers of `function` pass; `None` if it is generic or
/// has a parameter list that can't be read.
fn parameters<'a>(function: Node, src: &'a str) -> Option<Parameters<'a>> {
    if function.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let list = function.child_by_field_name("parameters")?;
    let mut c = list.walk();
    let mut out = Parameters::new();
    for parameter in list.named_children(&mut c) {
        match parameter.kind() {
            "comment" => continue,
            "required_parameter" | "optional_parameter" => {}
            _ => return None,
        }
        let pattern = parameter.child_by_field_name("pattern")?;
        if pattern.kind() != "this" {
            out.push(shape(parameter, pattern, src));
        }
    }
    Some(out)
}

/// The keys of the object type written at `parameter`; `None` if they can't
/// be read for certain.
fn shape<'a>(parameter: Node, pattern: Node, src: &'a str) -> Option<Shape<'a>> {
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
        .find(|n| n.kind() != "comment")
        .filter(|n| n.kind() == "object_type")?;
    for member in ts_object_members(written, src) {
        let name = member.name.filter(|n| is_plain(n))?;
        if member.required {
            shape.required.insert(name);
        }
    }
    Some(shape)
}

/// Whether a key's text is its name: `"\x61"` is `a`, and `0x1` is `1`.
fn is_plain(key: &str) -> bool {
    !key.contains('\\') && !key.starts_with(|c: char| c.is_ascii_digit())
}

/// The keys that an object pattern gives a default: `{ a = 1, b: c = 2 }`.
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
                    out.insert(key_name(entry.child_by_field_name("key")?, src)?);
                }
            }
            _ => {}
        }
    }
    Some(out)
}

/// The name a key in an object literal or pattern stands for; `None` if it is
/// computed, numeric or escaped.
fn key_name<'a>(key: Node, src: &'a str) -> Option<&'a str> {
    match key.kind() {
        "property_identifier" | "shorthand_property_identifier" => src.get(key.byte_range()),
        _ => plain_string(key, src),
    }
    .filter(|name| is_plain(name))
}

/// The parameters of the public method `member` of the class `class` that the
/// module declares; `None` if anything may give either another meaning.
fn method_parameters<'a>(
    tree: &Tree,
    src: &'a str,
    class: &str,
    member: &str,
) -> Option<Parameters<'a>> {
    let class = top_level_class(tree, src, class)?;
    if has_base(class) {
        return None;
    }
    let body = class.child_by_field_name("body")?;
    let mut c = body.walk();
    let mut declaring = body
        .named_children(&mut c)
        .filter(|m| may_declare(*m, src, member));
    let method = match (declaring.next(), declaring.next()) {
        (Some(method), None) => method,
        _ => return None, // Overloads, too.
    };
    let special = ["static", "static get", "get", "set", "?", "decorator"];
    if method.kind() != "method_definition"
        || node_field(method, "name", src) != Some(member)
        || special.iter().any(|kind| has_child(method, kind))
        || is_hidden(method, src)
        || follows_modifier(method, src)
    {
        return None;
    }
    parameters(method, src)
}

/// The class `name` that a module declares at its top level. `None` unless
/// every mention of the name there is of that class, and for a module with a
/// `this is T` type, which may narrow a receiver at any call.
fn top_level_class<'t>(tree: &'t Tree, src: &str, name: &str) -> Option<Node<'t>> {
    let root = tree.root_node();
    let mut class = None;
    // The names of a script are global: another file may add to them.
    let mut is_module = false;
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let declaration = match statement.kind() {
            "export_statement" => {
                is_module = true;
                statement.child_by_field_name("declaration")
            }
            "import_statement" => {
                is_module = true;
                None
            }
            _ => Some(statement),
        };
        let found =
            declaration.filter(|d| is_class(*d) && node_field(*d, "name", src) == Some(name));
        if found.is_some() && std::mem::replace(&mut class, found).is_some() {
            return None;
        }
    }
    let class = class.filter(|_| is_module)?;
    let mut known = true;
    walk(tree, |node| {
        if !known {
        } else if node.kind() == "this" {
            known = node.parent().map_or(true, |p| p.kind() != "type_predicate");
        } else if is_any_name(node) && src.get(node.byte_range()) == Some(name) {
            known = is_class_use(node, None);
        }
    });
    known.then_some(class)
}

fn is_class(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration" | "abstract_class_declaration"
    )
}

/// Whether `node` may name a variable, a type or a class.
fn is_any_name(node: Node) -> bool {
    matches!(
        node.kind(),
        "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
    )
}

/// Whether `class` extends anything.
fn has_base(class: Node) -> bool {
    let mut c = class.walk();
    let found = class
        .named_children(&mut c)
        .any(|n| n.kind() == "class_heritage" && has_child(n, "extends_clause"));
    found
}

/// Whether code outside `class` may write `new S()`: it isn't abstract and has
/// no private or protected constructor.
fn is_constructible(class: Node, src: &str) -> bool {
    let Some(body) = class.child_by_field_name("body") else {
        return false;
    };
    let mut c = body.walk();
    let hidden = body
        .named_children(&mut c)
        .filter(|m| may_declare(*m, src, "constructor"))
        .any(|m| is_hidden(m, src) || follows_modifier(m, src));
    class.kind() == "class_declaration" && !hidden
}

/// Whether the class member `member` is private or protected.
fn is_hidden(member: Node, src: &str) -> bool {
    let mut c = member.walk();
    let found = member
        .children(&mut c)
        .any(|n| n.kind() == "accessibility_modifier" && src.get(n.byte_range()) != Some("public"));
    found
}

/// Whether the class member `node` may declare the name `name`: also as
/// `'name'`, `[name]` with any computed name, or `constructor(public name)`.
fn may_declare(node: Node, src: &str, name: &str) -> bool {
    let named = node.child_by_field_name("name");
    let same = named.is_some_and(|n| match n.kind() {
        "computed_property_name" => true,
        // One with an escape may spell any name.
        "string" => plain_string(n, src).map_or(true, |s| s == name),
        _ => src.get(n.byte_range()) == Some(name),
    });
    same || node.child_by_field_name("parameters").is_some_and(|list| {
        let mut c = list.walk();
        let found = list.named_children(&mut c).any(|p| {
            node_field(p, "pattern", src) == Some(name)
                && ["accessibility_modifier", "override_modifier", "readonly"]
                    .iter()
                    .any(|m| has_child(p, m))
        });
        found
    })
}

/// Whether the class member `member` comes right after a decorator, or after a
/// field that is really its modifiers: the grammar ends `static` at a line
/// break.
fn follows_modifier(member: Node, src: &str) -> bool {
    let mut before = member.prev_sibling();
    while let Some(comment) = before.filter(|b| b.kind() == "comment") {
        before = comment.prev_sibling();
    }
    // A `;` would come between a field and the member.
    before.is_some_and(|b| match b.kind() {
        "decorator" => true,
        "public_field_definition" => src
            .get(b.byte_range())
            .and_then(|t| t.split_whitespace().next_back())
            .is_some_and(|word| matches!(word, "static" | "get" | "set" | "private" | "protected")),
        _ => false,
    })
}

/// Whether `node`, spelled like the class, is the class: its import (the
/// specifier or clause with id `import`), its declaration at the top level when
/// it is not imported, or a place that can only use the name. Anything else,
/// such as a type parameter, may give the name another meaning.
fn is_class_use(node: Node, import: Option<usize>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match node.kind() {
        "shorthand_property_identifier" => true,
        "type_identifier" => match parent.kind() {
            "class_declaration" | "abstract_class_declaration" => {
                import.is_none() && is_top_level(parent)
            }
            "type_alias_declaration" => is_field(parent, "value", node),
            "type_predicate" => is_field(parent, "type", node),
            "type_annotation"
            | "type_arguments"
            | "array_type"
            | "union_type"
            | "intersection_type"
            | "parenthesized_type"
            | "readonly_type"
            | "optional_type"
            | "rest_type"
            | "tuple_type"
            | "generic_type"
            | "lookup_type"
            | "index_type_query"
            | "conditional_type"
            | "function_type"
            | "constraint"
            | "default_type"
            | "as_expression"
            | "satisfies_expression"
            | "implements_clause"
            | "extends_type_clause" => true,
            _ => false,
        },
        "identifier" => match parent.kind() {
            "import_clause" => import == Some(parent.id()),
            "import_specifier" => {
                import == Some(parent.id())
                    // `{ S as T }` of another module binds only `T`.
                    || (is_field(parent, "name", node)
                        && parent.child_by_field_name("alias").is_some())
            }
            "new_expression" => is_field(parent, "constructor", node),
            "member_expression" => is_field(parent, "object", node),
            "variable_declarator" | "pair" => is_field(parent, "value", node),
            "extends_clause"
            | "binary_expression"
            | "arguments"
            | "array"
            | "return_statement"
            | "ternary_expression"
            | "parenthesized_expression"
            | "export_specifier"
            | "export_statement"
            | "type_query" => true,
            _ => false,
        },
        _ => false,
    }
}

/// A variable or parameter annotated with the class.
struct Receiver<'a> {
    name: &'a str,
    /// The id of the node that declares it.
    declared: usize,
    scope: Range<usize>,
    /// Nothing in its scope may rebind the name or narrow the type.
    known: bool,
}

/// The receiver that the parameter or declarator `node` declares, if it is a
/// plain name annotated with exactly `class`.
fn receiver<'a>(node: Node, src: &'a str, class: &str) -> Option<Receiver<'a>> {
    let written = node
        .child_by_field_name("type")
        .filter(|a| a.kind() == "type_annotation" && a.named_child_count() == 1)?
        .named_child(0)?;
    if written.kind() != "type_identifier" || src.get(written.byte_range()) != Some(class) {
        return None;
    }
    let (name, scope) = if node.kind() == "variable_declarator" {
        // Not `var`, which outlives its block.
        let declaration = node
            .parent()
            .filter(|d| d.kind() == "lexical_declaration")?;
        let around = match declaration.parent()? {
            e if e.kind() == "export_statement" => e.parent()?,
            around => around,
        };
        let scope = matches!(around.kind(), "statement_block" | "program").then_some(around)?;
        (node.child_by_field_name("name")?, scope)
    } else {
        let function = node.parent()?.parent().filter(|f| {
            matches!(
                f.kind(),
                "function_declaration"
                    | "function_expression"
                    | "generator_function_declaration"
                    | "generator_function"
                    | "arrow_function"
                    | "method_definition"
            )
        })?;
        (node.child_by_field_name("pattern")?, function)
    };
    (name.kind() == "identifier").then_some(())?;
    Some(Receiver {
        name: src.get(name.byte_range())?,
        declared: name.id(),
        scope: scope.byte_range(),
        known: true,
    })
}

/// Whether `node`, spelled like a receiver, certainly only reads a variable,
/// and not in a way that may narrow its type: `s instanceof T`, `isT(s)`.
fn is_plain_read(node: Node, src: &str) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true,
        // A type of that name is no variable, a class is.
        "type_identifier" => {
            return node
                .parent()
                .is_some_and(|p| !is_class(p) && p.kind() != "class");
        }
        "identifier" => {}
        _ => return false,
    }
    let mut node = node;
    let parent = loop {
        match node.parent() {
            Some(p) if matches!(p.kind(), "parenthesized_expression" | "non_null_expression") => {
                node = p;
            }
            Some(p) => break p,
            None => return false,
        }
    };
    match parent.kind() {
        // Comparing the constructor narrows.
        "member_expression" => {
            is_field(parent, "object", node)
                && node_field(parent, "property", src) != Some("constructor")
        }
        "variable_declarator" | "pair" => is_field(parent, "value", node),
        "assignment_expression" => is_field(parent, "right", node),
        "arrow_function" => is_field(parent, "body", node),
        "unary_expression" => node_field(parent, "operator", src) == Some("!"),
        "array"
        | "as_expression"
        | "if_statement"
        | "jsx_expression"
        | "return_statement"
        | "template_substitution" => true,
        _ => false,
    }
}

/// Whether `node` is `new class()`.
fn is_new(node: Node, src: &str, class: &str) -> bool {
    node.kind() == "new_expression"
        && node
            .child_by_field_name("constructor")
            .is_some_and(|c| c.kind() == "identifier" && src.get(c.byte_range()) == Some(class))
}

/// Mark in `calls`, each with the id of the variable it is on, those whose
/// receiver is certainly one of `receivers`.
fn settle<'a>(
    tree: &Tree,
    src: &'a str,
    mut receivers: Vec<Receiver<'a>>,
    calls: &mut [(Option<usize>, Broken)],
) {
    // Nodes come in the order they start in, so the receivers in scope are a
    // stack, the innermost last.
    receivers.sort_by_key(|r| (r.scope.start, Reverse(r.scope.end)));
    let mut next = 0;
    let mut active: Vec<usize> = Vec::new();
    // Each call's receiver, by their positions.
    let mut on: Vec<(usize, usize)> = Vec::new();
    walk(tree, |node| {
        if !is_any_name(node) {
            return;
        }
        let at = node.start_byte();
        while receivers.get(next).is_some_and(|r| r.scope.start <= at) {
            active.push(next);
            next += 1;
        }
        active.retain(|&r| receivers.get(r).is_some_and(|r| at < r.scope.end));
        let Some(name) = src.get(node.byte_range()) else {
            return;
        };
        let mut plain = None;
        let mut innermost = true;
        for &i in active.iter().rev() {
            let Some(r) = receivers.get_mut(i).filter(|r| r.name == name) else {
                continue;
            };
            if r.declared != node.id() {
                r.known &= *plain.get_or_insert_with(|| is_plain_read(node, src));
                if innermost {
                    let call = calls.iter().position(|(id, _)| *id == Some(node.id()));
                    on.extend(call.map(|call| (call, i)));
                }
            }
            innermost = false;
        }
    });
    for (call, r) in on {
        if let (Some((_, call)), Some(r)) = (calls.get_mut(call), receivers.get(r)) {
            call.sure = r.known;
        }
    }
}

/// A call that lacks required keys.
struct Broken<'f> {
    /// Its text, white space collapsed.
    text: String,
    /// What the file calls the function, without white space, or
    /// `new S().run`.
    local: String,
    missing: Names<'f>,
    /// It certainly calls the target: a function by its name, or a method on
    /// `new S()` or on a variable that [`settle`] found to be of the class. Not
    /// so for a method of that name on something else, or on what can't be told.
    sure: bool,
}

/// Function `name`, or method `name` (`Class.member`), which `files[home]`
/// declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// The class and the member, for a method.
    method: Option<(&'f str, &'f str)>,
    /// The merged home file exports it, or the class, under its name.
    exported: bool,
    /// It, or the class, is the home file's default export.
    default: bool,
    /// Other code may write `new S()` of the method's class.
    constructible: bool,
    /// The newly required keys, by parameter position.
    missing: BTreeMap<usize, Names<'f>>,
}

impl<'f, 'a> Target<'f, 'a> {
    /// The target `name` of which version `y` may have added calls; `None` if
    /// the home file can't be read.
    fn new(
        files: &'f [FileAnalysis<'a>],
        home: usize,
        name: &'f str,
        method: Option<(&'f str, &'f str)>,
        y: usize,
        missing: BTreeMap<usize, Names<'f>>,
    ) -> Option<Self> {
        let f = files.get(home)?;
        let owner = method.map_or(name, |(class, _)| class);
        let is_default = |v: usize| Some(default_name(&*f.tree(v)?, f.src[v]) == Some(owner));
        let can_construct = |class: &str, v: usize| {
            let tree = f.tree(v)?;
            Some(is_constructible(
                top_level_class(&tree, f.src[v], class)?,
                f.src[v],
            ))
        };
        Some(Target {
            files,
            home,
            name,
            method,
            exported: exports(&*f.tree(MERGED)?, f.src[MERGED], owner),
            default: may_be_default(f.src[MERGED], owner) && is_default(y)? && is_default(MERGED)?,
            constructible: method.is_some_and(|(class, _)| {
                [y, MERGED]
                    .iter()
                    .all(|&v| can_construct(class, v) == Some(true))
            }),
            missing,
        })
    }

    /// Report the first broken call that `side`'s other side added to each
    /// file, unless `side` itself has a broken call or can't be judged.
    fn report(&self, side: MergeSide, out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        // The files where `side` has a call that lacks the key on a receiver
        // that can't be told: the other side may only have annotated it.
        let mut unsure = BTreeSet::new();
        for i in 0..self.files.len() {
            match self.broken(i, x) {
                Some(calls) if !calls.iter().any(|c| c.sure) => {
                    if !calls.is_empty() {
                        unsure.insert(i);
                    }
                }
                _ => return,
            }
        }
        for (i, f) in self.files.iter().enumerate() {
            if f.src[y] != f.src[BASE] && !unsure.contains(&i) {
                if let Some(call) = self.added(i, y) {
                    out.push(self.finding(f.path, side, &call));
                }
            }
        }
    }

    /// The first broken call of merged file `i` that version `y` added.
    fn added(&self, i: usize, y: usize) -> Option<Broken<'f>> {
        let merged = self
            .broken(i, MERGED)
            .filter(|b| b.iter().any(|c| c.sure))?;
        let (using, base) = (self.broken(i, y)?, self.broken(i, BASE)?);
        let count = |calls: &[Broken], text: &str| calls.iter().filter(|c| c.text == text).count();
        merged
            .into_iter()
            .find(|c| c.sure && count(&using, &c.text) > count(&base, &c.text))
    }

    /// The broken calls in version `v` of file `i`; `None` if the file can't
    /// be judged. For a method, also those that are not `sure`.
    fn broken(&self, i: usize, v: usize) -> Option<Vec<Broken<'f>>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        let named = match self.method {
            Some((_, member)) => mentions(src, member),
            None => {
                mentions(src, self.name)
                    || (i != self.home && self.default && may_import(src, self.home_path()))
            }
        };
        let seen = i == self.home || self.exported || self.default;
        if !is_typed(f.lang) || !seen || !named {
            return Some(Vec::new());
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let imports = if i == self.home {
            Vec::new()
        } else {
            self.imports(tree, src, f.path)
        };
        if i != self.home && imports.is_empty() {
            return Some(Vec::new());
        }
        let silenced = ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"];
        if silenced.iter().any(|s| src.contains(s)) {
            return None;
        }
        if let Some((class, member)) = self.method {
            return match imports.as_slice() {
                [] => self.method_calls(tree, src, member, class, None, self.constructible),
                [one] => {
                    let constructs = self.constructible && !one.type_only;
                    self.method_calls(tree, src, member, one.local, Some(one.id), constructs)
                }
                _ => None,
            };
        }
        let locals: Vec<&str> = if i == self.home {
            vec![self.name]
        } else {
            imports.iter().map(|import| import.local).collect()
        };
        self.function_calls(tree, src, &locals, i == self.home)
    }

    /// The imports of the function or class in the file at `path`.
    fn imports<'s>(&self, tree: &Tree, src: &'s str, path: Option<&str>) -> Vec<Import<'s>> {
        let owner = self.method.map_or(self.name, |(class, _)| class);
        let is_ours = |import: &Import| {
            let exported = match import.default {
                true => self.default,
                false => self.exported,
            };
            // A type can annotate a receiver, but not be called.
            exported
                && (self.method.is_some() || !import.type_only)
                && self.is_home(path, import.source)
                // A file outside the merge may win over an index file.
                && ((self.method.is_none() && !import.default)
                    || before_index(path, import.source, self.home_path()).is_empty())
        };
        let mut found = imports(tree, src, owner);
        found.retain(is_ours);
        found
    }

    fn home_path(&self) -> Option<&'a str> {
        self.files.get(self.home)?.path
    }

    /// The broken calls of method `member` of the class called `class` here,
    /// which import `import` binds, if any does. `constructs`: `new class()`
    /// is an instance of it here.
    fn method_calls(
        &self,
        tree: &Tree,
        src: &str,
        member: &str,
        class: &str,
        import: Option<usize>,
        constructs: bool,
    ) -> Option<Vec<Broken<'f>>> {
        let mut known = true;
        let mut receivers = Vec::new();
        let mut calls = Vec::new();
        walk(tree, |node| match node.kind() {
            "required_parameter" | "optional_parameter" | "variable_declarator" => {
                receivers.extend(receiver(node, src, class));
            }
            "call_expression" => {
                let callee = node.child_by_field_name("function").filter(|c| {
                    c.kind() == "member_expression"
                        && node_field(*c, "property", src) == Some(member)
                });
                if let Some(callee) = callee {
                    let object = callee.child_by_field_name("object").map(unwrapped);
                    let id = object.filter(|o| o.kind() == "identifier").map(|o| o.id());
                    let new = object.filter(|o| constructs && is_new(*o, src, class));
                    calls.extend(self.judge(node, callee, src).map(|mut call| {
                        if let Some(new) = new {
                            call.sure = true;
                            let passed = new
                                .child_by_field_name("arguments")
                                .is_some_and(|a| a.named_child_count() > 0);
                            let dots = if passed { ".." } else { "" };
                            call.local = format!("new {class}({dots}).{member}");
                        }
                        (id, call)
                    }));
                }
            }
            _ if known && is_any_name(node) && src.get(node.byte_range()) == Some(class) => {
                known = is_class_use(node, import);
            }
            _ => {}
        });
        if !known {
            return None;
        }
        if !calls.is_empty() && !receivers.is_empty() {
            settle(tree, src, receivers, &mut calls);
        }
        Some(calls.into_iter().map(|(_, call)| call).collect())
    }

    /// The broken calls of the function, which this file calls `locals`, and
    /// declares if it `is_home`.
    fn function_calls(
        &self,
        tree: &Tree,
        src: &str,
        locals: &[&str],
        is_home: bool,
    ) -> Option<Vec<Broken<'f>>> {
        let mut out = Vec::new();
        let mut known = true;
        let mut declared = false;
        walk(tree, |node| {
            if !known || !is_name(node, src, locals) {
                return;
            }
            let Some(parent) = node.parent() else {
                return;
            };
            if is_declaration(parent, node) {
                known = is_home && !declared && is_top_level(parent);
                declared = true;
            } else if parent.kind() == "call_expression" {
                out.extend(self.judge(parent, node, src));
            } else {
                known = is_harmless(parent, node);
            }
        });
        known.then_some(out)
    }

    /// `call`, a call of `callee`, if an object literal in it lacks a key.
    fn judge(&self, call: Node, callee: Node, src: &str) -> Option<Broken<'f>> {
        let arguments = call
            .child_by_field_name("arguments")
            .filter(|a| a.kind() == "arguments")?;
        if !is_field(call, "function", callee)
            || call.child_by_field_name("type_arguments").is_some()
        {
            return None;
        }
        let mut missing = Names::new();
        let mut c = arguments.walk();
        let passed = arguments
            .named_children(&mut c)
            .filter(|n| n.kind() != "comment")
            // What follows a spread has no known position.
            .take_while(|n| n.kind() != "spread_element");
        for (position, argument) in passed.enumerate() {
            let Some(required) = self.missing.get(&position) else {
                continue;
            };
            if let Some(keys) = literal_keys(unwrapped(argument), src) {
                missing.extend(required.iter().copied().filter(|k| !keys.contains(k)));
            }
        }
        if missing.is_empty() {
            return None;
        }
        let words: Vec<&str> = src.get(call.byte_range())?.split_whitespace().collect();
        Some(Broken {
            text: words.join(" "),
            local: src.get(callee.byte_range())?.split_whitespace().collect(),
            missing,
            sure: self.method.is_none(),
        })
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

    fn finding(&self, path: Option<&str>, side: MergeSide, call: &Broken) -> Finding {
        let keys = match call.missing.len() {
            1 => "a required key",
            _ => "required keys",
        };
        // A backtick would end the quote.
        let text = if call.text.chars().count() > MAX_QUOTED || call.text.contains('`') {
            format!("{}({{ .. }})", call.local)
        } else {
            call.text.clone()
        };
        Finding {
            path: path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: self.name.to_string(),
            side: Some(side),
            message: format!(
                "{} made {} {keys} of the argument of `{}`, but {} added `{text}`",
                side.name(),
                listed(&call.missing),
                self.name,
                side.other().name(),
            ),
        }
    }
}

/// The keys of the object literal `node`; `None` if it is something else or
/// may have keys that can't be read.
fn literal_keys<'a>(node: Node, src: &'a str) -> Option<Names<'a>> {
    if node.kind() != "object" {
        return None;
    }
    let mut keys = Names::new();
    let mut c = node.walk();
    for entry in node.named_children(&mut c) {
        let key = match entry.kind() {
            "comment" => continue,
            "pair" => entry.child_by_field_name("key")?,
            "method_definition" => entry.child_by_field_name("name")?,
            "shorthand_property_identifier" => entry,
            _ => return None, // A spread may pass anything.
        };
        keys.insert(key_name(key, src)?);
    }
    Some(keys)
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

/// Whether the mention `node` of the function neither binds the name again
/// nor can change the function.
fn is_harmless(parent: Node, node: Node) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true, // `{ f }` only reads it.
        "identifier" => {}
        _ => return false,
    }
    match parent.kind() {
        "variable_declarator" => is_field(parent, "value", node),
        "assignment_expression" => is_field(parent, "right", node),
        "arrow_function" => is_field(parent, "body", node),
        "arguments" | "array" | "pair" | "return_statement" | "member_expression"
        | "import_clause" | "import_specifier" | "export_specifier" | "export_statement"
        | "type_query" | "jsx_expression" | "as_expression" | "binary_expression"
        | "ternary_expression" => true,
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

/// The name of the function, class or variable that is the module's default
/// export; `None` without a name, and unless there is exactly one.
fn default_name<'a>(tree: &Tree, src: &'a str) -> Option<&'a str> {
    let root = tree.root_node();
    let mut c = root.walk();
    let mut defaults = root
        .named_children(&mut c)
        .filter(|n| n.kind() == "export_statement" && has_child(*n, "default"));
    let (one, None) = (defaults.next()?, defaults.next()) else {
        return None;
    };
    if one.child_by_field_name("source").is_some() {
        return None;
    }
    if let Some(declaration) = one.child_by_field_name("declaration") {
        let named = declaration.kind() == "function_declaration" || is_class(declaration);
        return node_field(declaration, "name", src).filter(|_| named);
    }
    let value = one
        .child_by_field_name("value")
        .filter(|v| v.kind() == "identifier")?;
    src.get(value.byte_range())
}

/// Whether the module exports its own value `name` under that name.
fn exports(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter(|n| {
            n.kind() == "export_statement"
                && n.child_by_field_name("source").is_none()
                && !has_child(*n, "default")
                && !has_child(*n, "type")
        })
        .any(|statement| {
            let mut c = statement.walk();
            let found = statement.named_children(&mut c).any(|part| {
                let item = match part.kind() {
                    "function_declaration" | "class_declaration" | "abstract_class_declaration" => {
                        return node_field(part, "name", src) == Some(name)
                    }
                    "lexical_declaration" => "variable_declarator",
                    "export_clause" => "export_specifier",
                    _ => return false,
                };
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == item
                        && n.child_by_field_name("alias").is_none()
                        && !has_child(n, "type")
                        && node_field(n, "name", src) == Some(name)
                });
                found
            });
            found
        });
    found
}

/// One name that a file imports.
struct Import<'a> {
    /// The id of the node that binds it: the specifier, or the clause of a
    /// default import.
    id: usize,
    local: &'a str,
    source: &'a str,
    default: bool,
    type_only: bool,
}

/// Each `import { name }`, `import { name as local }` and `import local` of a
/// file.
fn imports<'a>(tree: &Tree, src: &'a str, name: &str) -> Vec<Import<'a>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let only_types = has_child(statement, "type");
        let mut add = |node: Node, local: Option<&'a str>, default: bool| {
            out.extend(local.map(|local| Import {
                id: node.id(),
                local,
                source,
                default,
                type_only: only_types || has_child(node, "type"),
            }));
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            if clause.kind() != "import_clause" {
                continue;
            }
            let mut c = clause.walk();
            for part in clause.named_children(&mut c) {
                if part.kind() == "identifier" {
                    add(clause, src.get(part.byte_range()), true);
                }
                let mut c = part.walk();
                for spec in part.named_children(&mut c) {
                    if spec.kind() == "import_specifier"
                        && node_field(spec, "name", src) == Some(name)
                    {
                        let local = node_field(spec, "alias", src)
                            .or_else(|| node_field(spec, "name", src));
                        add(spec, local, false);
                    }
                }
            }
        }
    }
    out
}

/// `` `a`, `b` and `c` ``.
fn listed(names: &Names) -> String {
    let mut out = String::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push_str(if i + 1 == names.len() { " and " } else { ", " });
        }
        out.push('`');
        out.push_str(name);
        out.push('`');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    /// The findings of a merge in which theirs edits `f.ts` from `base` to
    /// `theirs` and ours adds a call, and how many parses they took.
    fn check(base: &str, theirs: &str) -> (usize, usize) {
        let user = "import { f } from \"./f\";\n\nexport const x = f({ a: 1 });\n";
        check_user(user, base, theirs)
    }

    /// The same with the call in `user`.
    fn check_user(user: &str, base: &str, theirs: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "f.ts",
                base,
                ours: base,
                theirs,
                merged: theirs,
            },
            FileVersions {
                path: "b.ts",
                base: "",
                ours: user,
                theirs: "",
                merged: user,
            },
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &[], &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_an_object_parameter_changed() {
        let f = "export function f({ a }: { a: number }) {\n  return a;\n}\n";
        let required = f.replace("{ a: number }", "{ a: number; b: number }");
        let plain = "export function f(a: number) {\n  return a;\n}\n";
        let named = "type P = { a: number };\nexport function f(p: P) {\n  return p.a;\n}\n";
        let beside = format!("{f}\nexport function g({{ a }}: {{ a: number }}) {{}}\n");
        for (name, base, theirs) in [
            ("a body", f, f.replace("return a", "return a + 1")),
            (
                "an object in the body",
                f,
                f.replace("return a", "const o: { b: number } = { b: a };\n  return o"),
            ),
            (
                "a plain parameter",
                plain,
                plain.replace("a: number", "a: string"),
            ),
            (
                "a named type",
                named,
                named.replace("a: number", "a: number; b: number"),
            ),
            (
                "another function",
                &beside,
                beside.replace(
                    "g({ a }: { a: number }",
                    "g({ a }: { a: number; b: number }",
                ),
            ),
            ("a new function", f, beside.clone()),
        ] {
            assert_eq!(check(base, &theirs), (0, 0), "{name}");
        }
        let (found, parses) = check(f, &required);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }

    #[test]
    fn it_parses_nothing_unless_such_a_method_or_default_changed() {
        let class = "export class S {
  run(o: { a: number }) {
    return o.a;
  }
  stop(o: { a: number }) {}
  plain(a: number) {}
}
";
        let default = "export default function run(o: { a: number }) {
  return o.a;
}
export function stop(o: { a: number }) {}
export function plain(a: number) {}
";
        let method = "import { S } from './f';\nexport const g = (s: S) => s.run({ a: 1 });\n";
        let import = "import go from './f';\nexport const x = go({ a: 1 });\n";
        let new = "import { S } from './f';\nexport const x = new S().run({ a: 1 });\n";
        for (user, base) in [(method, class), (new, class), (import, default)] {
            for (name, from, to) in [
                ("a body", "return o.a", "return o.a + 1"),
                ("a plain parameter", "plain(a: number", "plain(a: string"),
                (
                    "another one",
                    "stop(o: { a: number }",
                    "stop(o: { a: number; b: number }",
                ),
            ] {
                let theirs = base.replace(from, to);
                assert_ne!(theirs, base, "{name}");
                assert_eq!(check_user(user, base, &theirs), (0, 0), "{name}: {user}");
            }
            let required = base.replace("run(o: { a: number }", "run(o: { a: number; b: number }");
            let (found, parses) = check_user(user, base, &required);
            assert_eq!(found, 1, "{user}");
            assert!(parses > 0, "the count above would miss a parse");
        }
    }
}
