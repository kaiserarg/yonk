//! Part of check 5, [`FindingKind::MissingField`]: one side changes the written
//! type of a TypeScript function's parameter, `f(n: string)` to `f(n: number)`
//! or `f(o: { n: string })`, while the other side adds a call with a literal of
//! the old type, `f('x')` (bead yonk-1lp83.256). Each side builds; the merge
//! does not. The call is in the file that declares the function or in one that
//! imports it by name. There is one finding per file, for its first such call.
//!
//! Two more forms of the call are reported (bead yonk-1lp83.347): `new K('x')`
//! after the parameter of the constructor of class `K` changed, and a call
//! through a namespace import, `a.f('x')` or `new a.K('x')` after
//! `import * as a from './a'`.
//!
//! The old type is `string`, `number`, `boolean`, `null` or `undefined`, a
//! union of these, an array type (`T[]`) or an object type written in place.
//! The new type is one of the same, but no array type. The argument is a
//! string, template, number, boolean, `null`, array or object literal, with at
//! most parentheses around it. It fits the old type and not the new one.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is a top-level declaration, or a `const` without a type
//!   that is directly a function. It is declared once (no overloads), has no
//!   type parameters and takes the same number of parameters in all four
//!   versions. This is stricter than how `arity.rs` finds a function.
//! - A class is a top-level declaration, not abstract and without type
//!   parameters, with exactly one constructor of its own, which is public. So
//!   no overloads and nothing inherited; `extends B` is fine beside it.
//! - A type with any other part (`any`, `unknown`, a name, `'a'`) is unknown.
//! - A string, number, boolean or array is only reported against an object type
//!   that requires a key which no such value has: `'x'` fits
//!   `{ length: number }` and `{}` ([`BUILT_IN_MEMBERS`]).
//! - An object literal must have all keys of the old object type and no others.
//!   Against a new object type it is left to `object_args_ecma.rs`.
//! - `null` is only reported if the old type names it.
//! - A call with type arguments or with too many arguments is not judged, nor
//!   is anything from a spread on.
//! - Every mention of the name in the file with the call, and in the file that
//!   declares it, is on a short list of uses that can't give it another meaning
//!   there ([`is_harmless`]).
//! - A namespace `a` is only used as `a.b`, but for `const z = a`, which can't
//!   give `a` another meaning ([`is_namespace_use`]). The file has no
//!   `declare module '..'`, which can add overloads. A namespace that is not
//!   clear hides no finding for a call by name in the same file.
//! - The import is a relative path that names one file of the merge. If that is
//!   an index file, no file outside the merge may win over it
//!   ([`before_index`]).
//! - The file turns off no type errors (`@ts-ignore` and the like).
//! - The side that changed the parameter has no such call left itself.
//!
//! Missed: a new type that is a name, a literal type, an array or a union with
//! an object type; methods, default imports, re-exports, path aliases,
//! variables as arguments, JavaScript callers and files outside the merge.
//! `a['f']('x')`, class expressions, inherited constructors, `super('x')`,
//! and `new K('x')` in a file that also writes `extends K`.
//!
//! Not looked at: the types of the values inside an array or object literal,
//! members that the project adds to the global `interface String` and the like,
//! and whether `strictNullChecks` is on. Without that option `null` fits every
//! type, so `f(null)` after `string | null` became `string` is reported though
//! it compiles.
//!
//! Which function changed is read from the entities' headers, so a merge
//! without a changed parameter type, or without a changed file that names the
//! function, walks no tree and parses nothing again.

use super::fields::ts_object_members;
use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, not_shadowed};
use super::{
    def_texts, mentions, node_field, plain_string, strip_dup_suffix, uses_ts, walk, FileAnalysis,
    Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED,
};
use crate::entity_diff::header;
use crate::{EntityKind, Language};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::{Node, Tree};

/// The longest call or type, in characters, that a message quotes in full.
const MAX_QUOTED: usize = 60;

/// Keys that a string, number, boolean or array has. One that only some of
/// them have counts for all.
const BUILT_IN_MEMBERS: &[&str] = &[
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "anchor",
    "at",
    "big",
    "blink",
    "bold",
    "charAt",
    "charCodeAt",
    "codePointAt",
    "concat",
    "constructor",
    "copyWithin",
    "endsWith",
    "entries",
    "every",
    "fill",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "fixed",
    "flat",
    "flatMap",
    "fontcolor",
    "fontsize",
    "forEach",
    "hasOwnProperty",
    "includes",
    "indexOf",
    "isPrototypeOf",
    "isWellFormed",
    "italics",
    "join",
    "keys",
    "lastIndexOf",
    "length",
    "link",
    "localeCompare",
    "map",
    "match",
    "matchAll",
    "normalize",
    "padEnd",
    "padStart",
    "pop",
    "propertyIsEnumerable",
    "push",
    "reduce",
    "reduceRight",
    "repeat",
    "replace",
    "replaceAll",
    "reverse",
    "search",
    "shift",
    "slice",
    "small",
    "some",
    "sort",
    "splice",
    "split",
    "startsWith",
    "strike",
    "sub",
    "substr",
    "substring",
    "sup",
    "toExponential",
    "toFixed",
    "toLocaleLowerCase",
    "toLocaleString",
    "toLocaleUpperCase",
    "toLowerCase",
    "toPrecision",
    "toReversed",
    "toSorted",
    "toSpliced",
    "toString",
    "toUpperCase",
    "toWellFormed",
    "trim",
    "trimEnd",
    "trimLeft",
    "trimRight",
    "trimStart",
    "unshift",
    "valueOf",
    "values",
    "with",
];

/// Findings, each with the paths of which none may exist ([`not_shadowed`]).
type Found = Vec<(Finding, BTreeSet<String>)>;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    _opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut found = Found::new();
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, &mut found);
        }
    }
    if !found.is_empty() {
        out.extend(not_shadowed(files, repo, found));
    }
}

/// Whether `lang` checks the types of arguments.
fn is_typed(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// Report the calls that `side`'s changes to the parameters of the functions
/// of `files[home]` break.
fn check_home(files: &[FileAnalysis], home: usize, side: MergeSide, out: &mut Found) -> Option<()> {
    let f = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    // Texts and entities only: most merges stop here, before any tree is read.
    let names = candidates(files, f, x, y);
    if names.is_empty() {
        return None;
    }
    let read = |v: usize| Some(functions(&*f.tree(v)?, f.src[v], &names));
    let (base, after) = (read(BASE)?, read(x)?);
    let may_break = names.iter().any(
        |name| matches!((known(&base, name), known(&after, name)), (Some(b), Some(a)) if b != a),
    );
    if !may_break {
        return None;
    }
    let (using, merged) = (read(y)?, read(MERGED)?);
    for name in names {
        let (Some(b), Some(a), Some(u), Some(m)) = (
            known(&base, name),
            known(&after, name),
            known(&using, name),
            known(&merged, name),
        ) else {
            continue;
        };
        if [b.class, u.class, m.class] != [a.class; 3] {
            continue;
        }
        let changes = changes(&b.parameters, &a.parameters, &u.parameters, &m.parameters);
        if changes.is_empty() {
            continue;
        }
        let target = Target {
            files,
            home,
            name,
            class: a.class,
            exported: exports(&*f.tree(MERGED)?, f.src[MERGED], name),
            count: a.parameters.len(),
            changes,
        };
        target.report(side, out);
    }
    Some(())
}

/// The functions of `f`, and the classes for their constructors, of which
/// version `x` may have changed the type of a parameter, and version `y` may
/// have added a call.
fn candidates<'f>(
    files: &[FileAnalysis],
    f: &'f FileAnalysis,
    x: usize,
    y: usize,
) -> BTreeSet<&'f str> {
    if !is_typed(f.lang)
        || f.src[x] == f.src[BASE]
        || f.src[MERGED] == f.src[y]
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return BTreeSet::new();
    }
    let users: Vec<&FileAnalysis> = files
        .iter()
        .filter(|g| is_typed(g.lang) && g.src[y] != g.src[BASE])
        .collect();
    if users.is_empty() {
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
        let (before, after) = (header(f.lang, before), header(f.lang, after));
        match (type_texts(&before), type_texts(&after)) {
            (Some(before), Some(after)) => before != after,
            _ => before != after,
        }
    };
    let may_be_called = |name: &str| {
        users
            .iter()
            .any(|g| mentions(g.src[y], name) && mentions(g.src[MERGED], name))
    };
    f.entities[x]
        .iter()
        .filter_map(|e| {
            let entity = strip_dup_suffix(&e.name);
            let name = match e.kind {
                EntityKind::Function | EntityKind::Constant => entity,
                EntityKind::Method => entity.strip_suffix(".constructor")?,
                _ => return None,
            };
            Some((entity, name))
        })
        // Neither a member nor something in a block.
        .filter(|(_, name)| !name.contains(['.', '/']))
        .filter(|(entity, name)| changed(entity) && may_be_called(name))
        .map(|(_, name)| name)
        .collect()
}

/// What follows the `:` of each parameter in a function's header, without
/// white space; empty for a parameter without a type. `None` if that can't be
/// told.
fn type_texts(header: &str) -> Option<Vec<String>> {
    let open = header.find('(')?;
    if header.get(..open)?.contains(['<', '/']) {
        return None; // The bracket may be in a type parameter or a comment.
    }
    let list = header.get(open..)?;
    let list = list.get(..group_end(list)?)?;
    let mut out = Vec::new();
    let (mut depth, mut empty) = (0usize, true);
    let mut written: Option<String> = None;
    for c in list.chars() {
        let outside = depth == 0;
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        if outside {
            continue; // The bracket that opens the list.
        }
        if depth == 0 || (depth == 1 && c == ',') {
            if !empty {
                out.push(written.take().unwrap_or_default());
            }
            empty = true;
        } else if depth == 1 && c == ':' && written.is_none() {
            written = Some(String::new());
        } else if !c.is_whitespace() {
            empty = false;
            if let Some(written) = &mut written {
                written.push(c);
            }
        }
    }
    Some(out)
}

/// Where the bracket that `text` starts with is closed; `None` if that can't be
/// told, as a string, comment or regular expression may hold a bracket.
fn group_end(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            '"' | '\'' | '`' | '/' => return None,
            _ => {}
        }
    }
    None
}

type Names<'a> = BTreeSet<&'a str>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Primitive {
    String,
    Number,
    Boolean,
    Null,
    Undefined,
}

/// The written type of a parameter.
#[derive(PartialEq, Eq)]
enum Written<'a> {
    /// A primitive type or a union of them.
    Primitives(BTreeSet<Primitive>),
    Object {
        required: Names<'a>,
        /// The optional keys too.
        all: Names<'a>,
        /// Some member has no plain name, such as an index signature.
        open: bool,
    },
    Array,
}

#[derive(PartialEq, Eq)]
struct Param<'a> {
    written: Written<'a>,
    /// Its text, white space collapsed.
    text: String,
}

/// One entry per parameter; `None` if its type can't be judged.
type Parameters<'a> = Vec<Option<Param<'a>>>;

/// A function, or a class that `new` calls.
#[derive(PartialEq, Eq)]
struct Callable<'a> {
    class: bool,
    /// Those of a class are its constructor's.
    parameters: Parameters<'a>,
}

/// The functions and classes of one version by name; `None` if one can't be
/// judged.
type Functions<'a> = HashMap<&'a str, Option<Callable<'a>>>;

/// The function or class `name`, if known.
fn known<'s, 'a>(functions: &'s Functions<'a>, name: &str) -> Option<&'s Callable<'a>> {
    functions.get(name)?.as_ref()
}

/// The type of a parameter before and after the change.
type Change<'c> = (&'c Param<'c>, &'c Param<'c>);

/// The parameters whose type `x` changed, in the merge too, by position.
fn changes<'c>(
    base: &'c Parameters<'c>,
    x: &'c Parameters<'c>,
    y: &Parameters,
    merged: &Parameters,
) -> BTreeMap<usize, Change<'c>> {
    if [base.len(), y.len(), merged.len()] != [x.len(); 3] {
        return BTreeMap::new();
    }
    let positions = base.iter().zip(x).zip(y.iter().zip(merged)).enumerate();
    positions
        .filter_map(|(i, ((b, x), (y, m)))| {
            let (b, x, y, m) = (b.as_ref()?, x.as_ref()?, y.as_ref()?, m.as_ref()?);
            let changed = b.written == y.written
                && x.written == m.written
                && b.written != x.written
                && x.written != Written::Array;
            changed.then_some((i, (b, x)))
        })
        .collect()
}

/// The top-level functions and classes of the module that are in `names`.
fn functions<'a>(tree: &Tree, src: &'a str, names: &BTreeSet<&str>) -> Functions<'a> {
    let mut out = Functions::new();
    let mut add = |named: Node, function: Option<Node>| {
        if let Some(name) = node_field(named, "name", src).filter(|n| names.contains(n)) {
            let found = function.and_then(|f| {
                Some(Callable {
                    class: f.kind() == "method_definition",
                    parameters: parameters(f, src)?,
                })
            });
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
            // An overload, or a generator, which is not judged.
            "function_signature" | "generator_function_declaration" => add(node, None),
            "class_declaration" => add(node, constructor(node, src)),
            "abstract_class_declaration" => add(node, None),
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

/// The constructor of `class`; `None` if the class is generic or it is not
/// certain that every `new` calls this one.
fn constructor<'t>(class: Node<'t>, src: &str) -> Option<Node<'t>> {
    if class.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let body = class.child_by_field_name("body")?;
    let mut c = body.walk();
    let mut found = body.named_children(&mut c).filter(|member| {
        matches!(member.kind(), "method_definition" | "method_signature")
            && member.child_by_field_name("name").is_some_and(|name| {
                src.get(name.byte_range()) == Some("constructor")
                    || plain_string(name, src) == Some("constructor")
            })
    });
    // A second one makes them overloads.
    let (only, None) = (found.next()?, found.next()) else {
        return None;
    };
    let named = only.child_by_field_name("name")?;
    let mut c = only.walk();
    let public = only.children(&mut c).all(|n| match n.kind() {
        "static" => false,
        "accessibility_modifier" => src.get(n.byte_range()) == Some("public"),
        _ => true,
    });
    let plain = only.kind() == "method_definition" && named.kind() == "property_identifier";
    (plain && public).then_some(only)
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
        match pattern.kind() {
            "this" => {}
            "rest_pattern" => out.push(None),
            _ => out.push(param(parameter, src)),
        }
    }
    Some(out)
}

/// The type written at `parameter`; `None` if there is none or it can't be
/// judged.
fn param<'a>(parameter: Node, src: &'a str) -> Option<Param<'a>> {
    let node = first_child(parameter.child_by_field_name("type")?)?;
    let written = match node.kind() {
        "array_type" => Written::Array,
        "object_type" => object(node, src),
        _ => Written::Primitives(primitives(node, src)?),
    };
    Some(Param {
        written,
        text: collapsed(node, src)?,
    })
}

fn object<'a>(node: Node, src: &'a str) -> Written<'a> {
    let (mut required, mut all, mut open) = (Names::new(), Names::new(), false);
    for member in ts_object_members(node, src) {
        let Some(name) = member.name.filter(|n| is_plain(n)) else {
            open = true;
            continue;
        };
        all.insert(name);
        if member.required {
            required.insert(name);
        }
    }
    Written::Object {
        required,
        all,
        open,
    }
}

/// The members of the type `node`, a primitive or a union of them; `None` if
/// it has any other. Iterative: a long union is a deep tree.
fn primitives(node: Node, src: &str) -> Option<BTreeSet<Primitive>> {
    let mut out = BTreeSet::new();
    let mut open = vec![node];
    while let Some(node) = open.pop() {
        match node.kind() {
            "comment" => {}
            "union_type" | "parenthesized_type" => {
                let mut c = node.walk();
                open.extend(node.named_children(&mut c));
            }
            "predefined_type" => {
                out.insert(match src.get(node.byte_range())? {
                    "string" => Primitive::String,
                    "number" => Primitive::Number,
                    "boolean" => Primitive::Boolean,
                    _ => return None,
                });
            }
            "literal_type" => {
                out.insert(match first_child(node)?.kind() {
                    "null" => Primitive::Null,
                    "undefined" => Primitive::Undefined,
                    _ => return None,
                });
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The first child with a name that is not a comment.
fn first_child(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let found = node.named_children(&mut c).find(|n| n.kind() != "comment");
    found
}

/// The text of `node`, white space collapsed.
fn collapsed(node: Node, src: &str) -> Option<String> {
    let words: Vec<&str> = src.get(node.byte_range())?.split_whitespace().collect();
    Some(words.join(" "))
}

/// Whether a key's text is its name (`"\x61"` is `a`, and `0x1` is `1`), and an
/// ordinary one: `__proto__: p` adds the keys of `p`.
fn is_plain(key: &str) -> bool {
    !key.contains(['\\', '`'])
        && !key.starts_with(|c: char| c.is_ascii_digit())
        && key != "__proto__"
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

/// A literal passed as an argument.
enum Literal<'a> {
    Primitive(Primitive),
    Array,
    /// Its keys; `None` if some can't be read.
    Object(Option<Names<'a>>),
}

impl<'a> Literal<'a> {
    /// The literal `argument`, also in parentheses. Not in `x!`: `null!` fits
    /// every type.
    fn read(mut argument: Node, src: &'a str) -> Option<Self> {
        while argument.kind() == "parenthesized_expression" {
            argument = first_child(argument)?;
        }
        // `1n` is a `number` in the grammar, but not in the language.
        let is_number = |n: Node| {
            let text = src.get(n.byte_range());
            n.kind() == "number" && text.is_some_and(|t| !t.ends_with('n'))
        };
        Some(match argument.kind() {
            "string" | "template_string" => Literal::Primitive(Primitive::String),
            "number" if is_number(argument) => Literal::Primitive(Primitive::Number),
            "unary_expression" => {
                let signed = matches!(node_field(argument, "operator", src), Some("-" | "+"));
                let value = argument.child_by_field_name("argument")?;
                if !signed || !is_number(value) {
                    return None;
                }
                Literal::Primitive(Primitive::Number)
            }
            "true" | "false" => Literal::Primitive(Primitive::Boolean),
            "null" => Literal::Primitive(Primitive::Null),
            "array" => Literal::Array,
            "object" => Literal::Object(literal_keys(argument, src)),
            _ => return None,
        })
    }

    /// Whether this surely fits `old`, but for the values inside it.
    fn fits(&self, old: &Written) -> bool {
        match (self, old) {
            (Literal::Primitive(p), Written::Primitives(set)) => set.contains(p),
            (Literal::Array, Written::Array) => true,
            (
                Literal::Object(Some(keys)),
                Written::Object {
                    required,
                    all,
                    open: false,
                },
            ) => required.is_subset(keys) && keys.is_subset(all),
            _ => false,
        }
    }

    /// Whether `new` surely rejects this.
    fn is_rejected_by(&self, new: &Written) -> bool {
        match (self, new) {
            (Literal::Primitive(p), Written::Primitives(set)) => !set.contains(p),
            (_, Written::Primitives(_)) => true,
            (Literal::Primitive(Primitive::Null), Written::Object { .. }) => true,
            // `object_args_ecma.rs` compares keys.
            (Literal::Object(_), Written::Object { .. }) => false,
            (_, Written::Object { required, .. }) => {
                required.iter().any(|key| !BUILT_IN_MEMBERS.contains(key))
            }
            (_, Written::Array) => false,
        }
    }
}

/// A call that the change breaks.
struct Broken {
    /// Its text, white space collapsed.
    text: String,
    /// What it calls: `f`, `a.f`, `new K` or `new a.K`.
    local: String,
    /// The position of the first argument that no longer fits.
    position: usize,
}

/// Function or class `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// It is a class, and its constructor changed.
    class: bool,
    /// The merged home file exports it under its name.
    exported: bool,
    /// How many parameters it has.
    count: usize,
    /// The changed parameters, by position.
    changes: BTreeMap<usize, Change<'f>>,
}

impl Target<'_, '_> {
    /// Report the first broken call that `side`'s other side added to each
    /// file, unless `side` itself has a broken call or can't be judged.
    fn report(&self, side: MergeSide, out: &mut Found) {
        let (x, y) = (side.version(), side.other().version());
        let added: Vec<_> = (0..self.files.len())
            .filter_map(|i| Some((i, self.added(i, y)?)))
            .collect();
        // The merged home file may give the function another value.
        if added.is_empty() || self.broken(self.home, MERGED).is_none() {
            return;
        }
        let own = |i: usize| self.broken(i, x).is_some_and(|b| b.is_empty());
        if !(0..self.files.len()).all(own) {
            return;
        }
        for (i, call) in added {
            if let Some(finding) = self.finding(i, side, &call) {
                out.push((finding, self.winners(i)));
            }
        }
    }

    /// The first broken call of merged file `i` that version `y` added.
    fn added(&self, i: usize, y: usize) -> Option<Broken> {
        let f = self.files.get(i)?;
        if f.src[y] == f.src[BASE] {
            return None;
        }
        let merged = self.broken(i, MERGED).filter(|b| !b.is_empty())?;
        let (using, base) = (self.broken(i, y)?, self.broken(i, BASE)?);
        let count = |calls: &[Broken], text: &str| calls.iter().filter(|c| c.text == text).count();
        merged
            .into_iter()
            .find(|c| count(&using, &c.text) > count(&base, &c.text))
    }

    /// The broken calls in version `v` of file `i`; `None` if the file
    /// can't be judged.
    fn broken(&self, i: usize, v: usize) -> Option<Vec<Broken>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        let mut out = Vec::new();
        if !is_typed(f.lang) || (i != self.home && !self.exported) || !mentions(src, self.name) {
            return Some(out);
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let locals: Vec<&str> = if i == self.home {
            vec![self.name]
        } else {
            imports(tree, src, self.name)
                .into_iter()
                .filter(|(_, source)| self.is_home(f.path, source))
                .map(|(local, _)| local)
                .collect()
        };
        let spaces: Vec<&str> = if i == self.home {
            Vec::new()
        } else {
            namespaces(tree, src)
                .into_iter()
                .filter(|(_, source)| self.is_home(f.path, source))
                .map(|(local, _)| local)
                .collect()
        };
        if locals.is_empty() && spaces.is_empty() {
            return Some(out);
        }
        let silenced = ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"];
        let silenced = silenced.iter().any(|s| src.contains(s));
        if silenced && !locals.is_empty() {
            return None;
        }
        let call_kind = self.call_kind();
        let mut known = true;
        let mut declared = false;
        // Whether the namespaces surely keep their meaning, and whether a
        // broken call goes through one. Without such a call an unclear one
        // doesn't matter.
        let (mut clear, mut through) = (true, false);
        walk(tree, |node| {
            if !known {
                return;
            }
            if !spaces.is_empty() {
                if node.kind() == "module" && node.is_named() {
                    clear = false; // `declare module './a'` may add overloads.
                } else if is_name(node, src, &spaces) {
                    clear &= is_namespace_use(node);
                    if let Some(call) = self.call_through(node, src) {
                        out.push(call);
                        through = true;
                    }
                    return;
                }
            }
            if !is_name(node, src, &locals) {
                return;
            }
            let Some(parent) = node.parent() else {
                return;
            };
            if is_declaration(parent, node) {
                known = i == self.home && !declared && is_top_level(parent);
                declared = true;
            } else if parent.kind() == call_kind {
                out.extend(self.judge(parent, node, src));
            } else {
                known = is_harmless(parent, node);
            }
        });
        (known && !(through && (silenced || !clear))).then_some(out)
    }

    /// The kind of node that calls it.
    fn call_kind(&self) -> &'static str {
        if self.class {
            "new_expression"
        } else {
            "call_expression"
        }
    }

    /// The call `a.f(..)` or `new a.K(..)` of the namespace `space`, `a`, if
    /// the change breaks it.
    fn call_through(&self, space: Node, src: &str) -> Option<Broken> {
        let callee = space.parent()?;
        if callee.kind() != "member_expression"
            || !is_field(callee, "object", space)
            || node_field(callee, "property", src) != Some(self.name)
        {
            return None;
        }
        let call = callee.parent().filter(|c| c.kind() == self.call_kind())?;
        self.judge(call, callee, src)
    }

    /// `call`, a call of `callee`, if the change breaks it.
    fn judge(&self, call: Node, callee: Node, src: &str) -> Option<Broken> {
        let arguments = call
            .child_by_field_name("arguments")
            .filter(|a| a.kind() == "arguments")?;
        let field = if self.class {
            "constructor"
        } else {
            "function"
        };
        if !is_field(call, field, callee) || call.child_by_field_name("type_arguments").is_some() {
            return None;
        }
        let mut c = arguments.walk();
        let passed: Vec<Node> = arguments
            .named_children(&mut c)
            .filter(|n| n.kind() != "comment")
            .collect();
        if passed.len() > self.count {
            return None;
        }
        let position = passed
            .iter()
            // What follows a spread has no known position.
            .take_while(|n| n.kind() != "spread_element")
            .enumerate()
            .find(|(position, argument)| {
                let Some((old, new)) = self.changes.get(position) else {
                    return false;
                };
                Literal::read(**argument, src)
                    .is_some_and(|l| l.fits(&old.written) && l.is_rejected_by(&new.written))
            })?
            .0;
        Some(Broken {
            text: collapsed(call, src)?,
            local: format!(
                "{}{}",
                if self.class { "new " } else { "" },
                collapsed(callee, src)?
            ),
            position,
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

    /// The files that would win over the declaring one for an import of the
    /// function in merged file `i`.
    fn winners(&self, i: usize) -> BTreeSet<String> {
        let (Some(f), Some(home)) = (self.files.get(i), self.files.get(self.home)) else {
            return BTreeSet::new();
        };
        let Some(tree) = f.tree(MERGED).filter(|_| i != self.home) else {
            return BTreeSet::new();
        };
        let src = f.src[MERGED];
        let spaces = namespaces(&tree, src)
            .into_iter()
            .filter(|(_, source)| self.is_home(f.path, source));
        imports(&tree, src, self.name)
            .into_iter()
            .chain(spaces)
            .flat_map(|(_, source)| before_index(f.path, source, home.path))
            .collect()
    }

    /// The finding for `call`, which was added to file `i`.
    fn finding(&self, i: usize, side: MergeSide, call: &Broken) -> Option<Finding> {
        let (old, new) = self.changes.get(&call.position)?;
        let written = |p: &Param| quoted(&p.text).unwrap_or_else(|| "another type".into());
        let text = quoted(&call.text).unwrap_or_else(|| format!("`{}(..)`", call.local));
        Some(Finding {
            path: self.files.get(i)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: self.name.to_string(),
            side: Some(side),
            message: format!(
                "{} changed parameter {} of {}`{}` from {} to {}, but {} added {text}",
                side.name(),
                call.position + 1,
                if self.class {
                    "the constructor of "
                } else {
                    ""
                },
                self.name,
                written(old),
                written(new),
                side.other().name(),
            ),
        })
    }
}

/// `text` in backticks; `None` if it is too long or a backtick in it would end
/// the quote.
fn quoted(text: &str) -> Option<String> {
    (text.chars().count() <= MAX_QUOTED && !text.contains('`')).then(|| format!("`{text}`"))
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

/// Whether `node` is the name that the function, class or variable `parent`
/// declares.
fn is_declaration(parent: Node, node: Node) -> bool {
    matches!(
        parent.kind(),
        "function_declaration" | "class_declaration" | "variable_declarator"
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
        | "import_specifier" | "export_specifier" | "export_statement" | "type_query"
        | "jsx_expression" | "as_expression" | "binary_expression" | "ternary_expression" => true,
        _ => false,
    }
}

/// Whether `node`, spelled like a namespace import `a`, is that import, a read
/// of a member (`a.f`, the type `a.T`) or the value of `const z = a`.
fn is_namespace_use(node: Node) -> bool {
    let Some(parent) = node.parent().filter(|_| node.kind() == "identifier") else {
        return false;
    };
    match parent.kind() {
        "namespace_import" => true,
        "member_expression" => is_field(parent, "object", node),
        "nested_type_identifier" => is_field(parent, "module", node),
        "nested_identifier" => is_field(parent, "object", node) && !names_a_namespace(parent),
        "variable_declarator" => {
            is_field(parent, "value", node)
                && parent
                    .child_by_field_name("name")
                    .is_some_and(|n| n.kind() == "identifier")
        }
        _ => false,
    }
}

/// Whether `node`, `a.b`, is all or the start of the name that a
/// `namespace a.b.c {}` declares: it binds `a` again.
fn names_a_namespace(mut node: Node) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "nested_identifier" | "member_expression" => node = parent,
            "internal_module" | "module" => return true,
            _ => return false,
        }
    }
    false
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

/// Whether the declaration of a function or class, or the declarator, `node` is
/// a statement of the module, exported or not.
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
                    "function_declaration" | "class_declaration" => {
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

/// The local names a file's `import { name }` and `import { name as local }`
/// bind to a value, each with the module it comes from.
fn imports<'a>(tree: &Tree, src: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" || has_child(statement, "type") {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                for spec in named.named_children(&mut c) {
                    if spec.kind() == "import_specifier"
                        && !has_child(spec, "type")
                        && node_field(spec, "name", src) == Some(name)
                    {
                        let local = node_field(spec, "alias", src)
                            .or_else(|| node_field(spec, "name", src));
                        out.extend(local.map(|l| (l, source)));
                    }
                }
            }
        }
    }
    out
}

/// The local names a file's `import * as local` bind to a value, each with the
/// module it comes from.
fn namespaces<'a>(tree: &Tree, src: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" || has_child(statement, "type") {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for space in clause.named_children(&mut c) {
                if space.kind() == "namespace_import" {
                    let local = first_child(space).and_then(|n| src.get(n.byte_range()));
                    out.extend(local.map(|l| (l, source)));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::{run, type_texts};

    const F: &str = "export function f(n: string): string {\n  return n;\n}\n";
    const USE: &str = "import { f } from './a';\nexport const v = f('x');\n";

    const K: &str = "export class K {
  constructor(readonly n: string) {
    this.m('x');
  }
  m(s: string) {
    return s;
  }
}
";
    const NEW: &str = "import { K } from './a';\nexport const k = new K('x');\n";
    const SPACE: &str = "import * as a from './a';\nexport const v = a.f('x');\n";

    /// How many findings a merge has in which theirs edits `a.ts` from `base`
    /// to `theirs` and ours adds `user`, and how many parses they took.
    fn check(base: &str, theirs: &str, user: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "a.ts",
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
        run(&files, &[], None, &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_a_parameter_type_changed_and_the_name_is_used() {
        let number = F.replace("n: string", "n: number");
        let arrow = "export const f = (n: string): string => n;\n";
        for (name, base, theirs, user) in [
            ("the body", F, F.replace("return n", "return n + n"), USE),
            (
                "the return type",
                F,
                F.replace("): string", "): String"),
                USE,
            ),
            (
                "the parameter's name",
                F,
                F.replace("n: ", "m: ").replace("return n", "return m"),
                USE,
            ),
            (
                "the layout",
                F,
                F.replace("n: string", "\n  n: string,\n"),
                USE,
            ),
            (
                "an arrow's body",
                arrow,
                arrow.replace("=> n", "=> n + n"),
                USE,
            ),
            (
                "a new function",
                F,
                format!("{F}{}", number.replace("f(", "g(")),
                USE,
            ),
            ("no mention", F, number.clone(), "export const v = 1;\n"),
            (
                "a constructor's body",
                K,
                K.replace("this.m('x')", "this.m('y')"),
                NEW,
            ),
            (
                "another method's parameter",
                K,
                K.replace("s: string", "s: number"),
                NEW,
            ),
            (
                "the body, called through a namespace",
                F,
                F.replace("return n", "return n + n"),
                SPACE,
            ),
        ] {
            assert_ne!(base, theirs, "{name}");
            assert_eq!(check(base, &theirs, user), (0, 0), "{name}");
        }
        let (found, parses) = check(F, &number, USE);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
        assert_eq!(check(F, &number, SPACE).0, 1);
        let number = K.replace("n: string", "n: number");
        assert_eq!(check(K, &number, NEW).0, 1);
    }

    #[test]
    fn the_types_in_a_header() {
        for (header, want) in [
            ("function f()", Some(vec![])),
            (
                "function f(a: string, b?: number,): void",
                Some(vec!["string", "number"]),
            ),
            (
                "const f = async ({ a, b }: { a: 1, b: 2 }, c, d: (x: A) => B)",
                Some(vec!["{a:1,b:2}", "", "(x:A)=>B"]),
            ),
            ("function f<T>(a: T)", None),
            ("function f(a: 'x')", None),
            ("function /* ( */ f(a: string)", None),
            ("function f(a: string", None),
            ("function f", None),
            ("\u{e9}(", None),
            ("", None),
        ] {
            let want = want.map(|w| w.into_iter().map(String::from).collect::<Vec<_>>());
            assert_eq!(type_texts(header), want, "{header}");
        }
    }
}
