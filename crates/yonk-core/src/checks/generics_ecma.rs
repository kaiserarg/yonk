//! Part of check 1, [`FindingKind::BrokenReference`]: one side adds a type
//! parameter without a default to a TypeScript interface, class or type alias
//! (or drops a default), and the other adds a use with the old number of type
//! arguments, or none. Git merges both clean, but the result does not compile
//! (`TS2314`, bead yonk-1lp83.99).
//!
//! # What counts
//!
//! The type is declared at the top level of a module, and nothing else in that
//! file has its name, in any version of the merge. A use is any place that
//! names it as a type (`b: Box`, `Box<string>[]`, `f<Box>()`,
//! `implements a.Box`), and `extends Box` on a class. It must be in the type's
//! own file, or in one that imports the type through a relative path, by name
//! or in a namespace import, from the file that exports it where it declares
//! it.
//!
//! A file is reported, once, when the other side added such a use to it and
//! the merged text has one. The side that changed the type must have none:
//! otherwise it was broken before the merge.
//!
//! `new K()`, `K.make()`, `typeof K` and calls name the value, whose type
//! arguments TypeScript infers, and never count.
//!
//! # Constraints
//!
//! Also reported: one side makes a type parameter of such a type, or of a
//! top-level function, `extend` a primitive type (or narrows the constraint it
//! had), and the other adds a use that does not fit (`TS2344`, `TS2345`, bead
//! yonk-1lp83.396): `K<number>`, `f<number>()`, or `f(1)` where the parameter
//! is written as just `T`. Only `string`, `number`, `boolean`, `symbol` and
//! unions of them are compared, with a type argument made of these and of
//! literal types, or with an argument that is a plain literal.
//!
//! Any other constraint or type argument is unknown and fits, as do `any`,
//! `never`, and `null` and `undefined`, which fit everything without
//! `strictNullChecks`. A call counts only if its number of arguments is right
//! and it has no spread. Without type arguments, the function's parameters
//! must be the same in every version, with no rest parameter, and each
//! argument that `T` is inferred from must be a literal of one kind.
//!
//! # What is left out
//!
//! The finding can reject a clean merge, so anything unclear is left out: a
//! name bound twice in a file (interfaces merge, and a type parameter or a
//! local type hides the import), a type that a `declare module`,
//! `declare global` or `declare namespace` may add to, a file with a syntax
//! error, and a user with `@ts-nocheck`, `@ts-ignore` or `@ts-expect-error`.
//!
//! Still missed: a use with more arguments than the type now takes (a removed
//! type parameter); a type that is a default export or is exported by an
//! `export { K }` list; one imported through a barrel, a path alias, the
//! `index` file of a directory (`./b` may name a `b.ts` that is not in the
//! merge) or `import("./a").K`; `extends a.K` on a class; `new K<A>()` and
//! other type arguments of a value; global scripts, whose interfaces merge
//! across files; and a type or a user in a file outside the merge.
//!
//! Of the constraints, still missed: `new K<number>()`, `f<number>` without a
//! call, `await f<number>()` (the grammar reads `await f` as the function);
//! methods, arrow functions, generators and `declare function`; constraints
//! with `bigint`, a literal, an object or a name; one that changed together
//! with the number of type parameters; and calls without type arguments of a
//! function whose parameters changed too.
//!
//! # Cost
//!
//! A text scan for type parameter lists in each file a side changed; those of
//! functions matter only with a primitive constraint. Only when one differs
//! from base, and a file the other side changed has the name, are the syntax
//! trees of these files walked, each distinct text once.

use super::keys_ecma::resolves_to;
use super::moved_import_ecma::before_index;
use super::{
    mentions, node_field, plain_string, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE,
    MERGED, OURS, THEIRS,
};
use crate::Language;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use tree_sitter::{Node, Tree};

/// The most characters a type parameter list is read for, so that text with
/// many unclosed `<` is not scanned to its end for each.
const MAX_LIST: usize = 4096;

/// The longest argument, in bytes, that a message quotes.
const MAX_ARG: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| matches!(f.lang, Language::TypeScript | Language::Tsx))
        .collect();
    let candidates = candidates(&files, opaque);
    if candidates.is_empty() {
        return;
    }
    let mut world = World {
        files: &files,
        modules: HashMap::new(),
    };
    for c in &candidates {
        for &file in c.users.iter().chain([&c.home]) {
            world.read(file);
        }
    }
    for candidate in &candidates {
        world.report(candidate, out);
    }
}

// ------------------------------------------------------------------- Gate

/// A type or function whose type parameters `side` may have changed.
struct Candidate<'s> {
    /// The index of its file.
    home: usize,
    name: &'s str,
    side: MergeSide,
    /// The files the other side changed that name it.
    users: Vec<usize>,
}

/// The types to look at, by the text of the files alone.
fn candidates<'s>(files: &[&FileAnalysis<'s>], opaque: &[&str]) -> Vec<Candidate<'s>> {
    let mut out = Vec::new();
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (x, y) = (side.version(), side.other().version());
            if f.src[x] == f.src[BASE] {
                continue;
            }
            let now = headers(f.src[x]);
            if now.is_empty() {
                continue;
            }
            let base: HashSet<_> = headers(f.src[BASE]).into_iter().collect();
            // An unclosed list is unknown, so it counts as changed.
            let changed: BTreeSet<&str> = now
                .into_iter()
                .filter(|header| header.1.is_none() || !base.contains(header))
                .map(|(name, _)| name)
                .filter(|name| mentions(f.src[BASE], name))
                .collect();
            for name in changed {
                let users = users(files, name, y);
                if !users.is_empty() && !is_augmented(files, opaque, name) {
                    out.push(Candidate {
                        home,
                        name,
                        side,
                        users,
                    });
                }
            }
        }
    }
    out
}

/// The files that version `y` changed and that have `name` there and in the
/// merge.
fn users(files: &[&FileAnalysis], name: &str, y: usize) -> Vec<usize> {
    let uses = |f: &FileAnalysis| {
        f.src[y] != f.src[BASE] && mentions(f.src[y], name) && mentions(f.src[MERGED], name)
    };
    let found = files.iter().enumerate().filter(|(_, f)| uses(f));
    found.map(|(i, _)| i).collect()
}

/// The name and the `<..>` of each `interface K<..>`, `class K<..>` and
/// `type K<..>` in `src`, and of each `function f<..>` that may have a
/// primitive constraint; `None` for a list that is not closed. Comments and
/// strings are read too: this only says where to look.
fn headers(src: &str) -> Vec<(&str, Option<&str>)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut out = Vec::new();
    for word in ["interface", "class", "type", "function"] {
        for (at, _) in src.match_indices(word) {
            let before = src.get(..at).and_then(|s| s.chars().next_back());
            let rest = src.get(at + word.len()..).unwrap_or("");
            if before.is_some_and(is_word) || !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let rest = rest.trim_start();
            let after = rest.trim_start_matches(is_word);
            let name = rest.strip_suffix(after).unwrap_or("");
            let list = after.trim_start();
            if name.is_empty() || !list.starts_with('<') {
                continue;
            }
            let list = type_list(list);
            if word != "function" || list.map_or(true, may_constrain) {
                out.push((name, list));
            }
        }
    }
    out
}

/// Whether the type parameter list `list` may have a primitive constraint.
fn may_constrain(list: &str) -> bool {
    mentions(list, "extends") && PRIMITIVES.iter().any(|(name, _)| mentions(list, name))
}

/// The `<..>` that `text` starts with; `None` if it is not closed.
fn type_list(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut previous = ' ';
    for (i, c) in text.char_indices().take(MAX_LIST) {
        match c {
            '<' => depth += 1,
            // Not the end of the arrow in `<T extends () => void>`.
            '>' if previous != '=' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        if depth == 0 {
            return text.get(..=i);
        }
        previous = c;
    }
    None
}

/// Whether some file may add to the type `name` of another one: it has a
/// `declare module` or the like, and the name.
fn is_augmented(files: &[&FileAnalysis], opaque: &[&str], name: &str) -> bool {
    let augments = |text: &str| {
        mentions(text, name)
            && text.split("declare").skip(1).any(|rest| {
                let rest = rest.trim_start();
                ["module", "global", "namespace"]
                    .iter()
                    .any(|word| rest.starts_with(word))
            })
    };
    let all = files.iter().flat_map(|f| f.src);
    all.chain(opaque.iter().copied()).any(augments)
}

// --------------------------------------------------------------- One file

/// A top-level interface, class, type alias or function.
struct Decl<'s> {
    /// Exported under its name by its own statement.
    exported: bool,
    kind: DeclKind,
    arity: Arity,
    type_params: Vec<TypeParam<'s>>,
    /// The parameters of a function.
    params: Params<'s>,
}

#[derive(Clone, Copy, PartialEq)]
enum DeclKind {
    Class,
    /// An interface or a type alias.
    Type,
    Function,
}

/// A type parameter.
struct TypeParam<'s> {
    name: &'s str,
    bound: Bound,
    /// Its constraint as written; empty without one.
    text: &'s str,
}

/// What a type parameter may be.
#[derive(Clone, Copy, PartialEq)]
enum Bound {
    /// It has no constraint.
    Free,
    Known(Kinds),
    Unclear,
}

impl Bound {
    /// Whether it surely allows all of `kinds`.
    fn allows(self, kinds: Kinds) -> bool {
        match self {
            Bound::Free => true,
            Bound::Known(all) => kinds.within(all),
            Bound::Unclear => false,
        }
    }
}

/// A set of primitive types, never empty: one bit for each of [`PRIMITIVES`].
#[derive(Clone, Copy, PartialEq)]
struct Kinds(u8);

const STRING: Kinds = Kinds(1);
const NUMBER: Kinds = Kinds(2);
const BOOLEAN: Kinds = Kinds(4);
const SYMBOL: Kinds = Kinds(8);

const PRIMITIVES: [(&str, Kinds); 4] = [
    ("string", STRING),
    ("number", NUMBER),
    ("boolean", BOOLEAN),
    ("symbol", SYMBOL),
];

impl Kinds {
    fn within(self, all: Kinds) -> bool {
        self.0 & !all.0 == 0
    }
}

/// The parameters of a function, without `this`.
#[derive(Default, PartialEq)]
struct Params<'s> {
    /// The type of each as written (empty without one), and what it takes if
    /// that is known.
    types: Vec<(&'s str, Option<Kinds>)>,
    /// How many arguments a call needs.
    required: usize,
    /// Whether the last one is a rest parameter, which is not in `types`.
    rest: bool,
}

impl<'s> Params<'s> {
    fn new(function: Node, src: &'s str) -> Self {
        let mut out = Params::default();
        let list = function.child_by_field_name("parameters");
        for param in list.map_or(Vec::new(), children) {
            let pattern = param.child_by_field_name("pattern").map(|p| p.kind());
            match pattern {
                Some("this") => continue,
                Some("rest_pattern") => {
                    out.rest = true;
                    continue;
                }
                _ => {}
            }
            let annotation = param.child_by_field_name("type");
            let ty = annotation.and_then(|a| children(a).first().copied());
            let text = ty.and_then(|t| src.get(t.byte_range())).unwrap_or("");
            out.types
                .push((text, ty.and_then(|t| constraint_kinds(t, src))));
            if param.kind() == "required_parameter" && param.child_by_field_name("value").is_none()
            {
                out.required = out.types.len();
            }
        }
        out
    }

    fn takes(&self, count: usize) -> bool {
        count >= self.required && (self.rest || count <= self.types.len())
    }
}

/// How many type arguments a type takes.
#[derive(Clone, Copy, PartialEq)]
struct Arity {
    /// Its type parameters without a default.
    min: usize,
    /// All of its type parameters.
    max: usize,
}

/// A place that names a type, or a call.
struct Use<'s> {
    /// The `a` of `a.K`.
    space: Option<&'s str>,
    name: &'s str,
    /// How many type arguments it has.
    args: usize,
    /// Those type arguments; `None` for one that is unknown.
    types: Vec<Option<Arg<'s>>>,
    /// Counted from 1.
    line: usize,
    place: Place<'s>,
}

enum Place<'s> {
    Type,
    /// The `extends K` of a class, which may name any value.
    Heritage,
    /// A call without a spread, and its arguments; `None` for one that is no
    /// plain literal.
    Call(Vec<Option<Arg<'s>>>),
}

/// A type argument or an argument.
#[derive(Clone, Copy)]
struct Arg<'s> {
    text: &'s str,
    kinds: Kinds,
}

impl<'s> Use<'s> {
    /// The type as written, without its arguments.
    fn spelled(&self) -> (Option<&'s str>, &'s str) {
        (self.space, self.name)
    }
}

/// What this check needs from one version of a file. It borrows only the
/// source text, so that one syntax tree at a time is held.
#[derive(Default)]
struct Module<'s> {
    /// Whether it has a top-level import or export: otherwise its types are
    /// global.
    is_module: bool,
    /// How often each name is bound anywhere in the file.
    bound: HashMap<&'s str, usize>,
    decls: HashMap<&'s str, Decl<'s>>,
    /// The module and the name there of each named import, by local name.
    imports: HashMap<&'s str, (&'s str, &'s str)>,
    /// The module of each namespace import, by local name.
    spaces: HashMap<&'s str, &'s str>,
    uses: Vec<Use<'s>>,
}

impl<'s> Module<'s> {
    fn new(tree: &Tree, src: &'s str) -> Self {
        let mut out = Module::default();
        walk(tree, |node| {
            for name in bound_names(node, src) {
                *out.bound.entry(name).or_default() += 1;
            }
            match node.kind() {
                "import_statement" | "export_statement" => {
                    out.is_module |= node.parent().is_some_and(|p| p.kind() == "program");
                }
                "interface_declaration"
                | "type_alias_declaration"
                | "class_declaration"
                | "abstract_class_declaration"
                | "function_declaration" => out.add_decl(node, src),
                "import_specifier" => out.add_import(node, src),
                "namespace_import" => out.add_space(node, src),
                "generic_type"
                | "type_identifier"
                | "nested_type_identifier"
                | "extends_clause" => out.uses.extend(type_use(node, src)),
                "call_expression" => out.uses.extend(call_use(node, src)),
                _ => {}
            }
        });
        out
    }

    fn add_decl(&mut self, node: Node, src: &'s str) {
        let mut exported = false;
        let mut around = node.parent();
        while let Some(parent) = around {
            match parent.kind() {
                "program" => break,
                "ambient_declaration" => {}
                "export_statement" => {
                    let mut cursor = parent.walk();
                    let mut parts = parent.children(&mut cursor);
                    exported = !parts.any(|c| c.kind() == "default");
                }
                _ => return, // Not at the top level.
            }
            around = parent.parent();
        }
        let Some(name) = node_field(node, "name", src) else {
            return;
        };
        let mut params = node
            .child_by_field_name("type_parameters")
            .map_or(Vec::new(), children);
        params.retain(|p| p.kind() == "type_parameter");
        let required = |p: &&Node| p.child_by_field_name("value").is_none();
        let kind = match node.kind() {
            "function_declaration" => DeclKind::Function,
            "class_declaration" | "abstract_class_declaration" => DeclKind::Class,
            _ => DeclKind::Type,
        };
        let decl = Decl {
            exported,
            kind,
            arity: Arity {
                min: params.iter().filter(required).count(),
                max: params.len(),
            },
            type_params: params.iter().map(|p| type_param(*p, src)).collect(),
            params: if kind == DeclKind::Function {
                Params::new(node, src)
            } else {
                Params::default()
            },
        };
        self.decls.insert(name, decl);
    }

    fn add_import(&mut self, spec: Node, src: &'s str) {
        if let (Some(name), Some(source)) =
            (node_field(spec, "name", src), import_source(spec, src))
        {
            let local = node_field(spec, "alias", src).unwrap_or(name);
            self.imports.insert(local, (source, name));
        }
    }

    fn add_space(&mut self, import: Node, src: &'s str) {
        let local = children(import)
            .first()
            .and_then(|name| src.get(name.byte_range()));
        if let (Some(local), Some(source)) = (local, import_source(import, src)) {
            self.spaces.insert(local, source);
        }
    }

    fn times_bound(&self, name: &str) -> usize {
        self.bound.get(name).copied().unwrap_or(0)
    }
}

/// The use at `node`, unless it only names a declaration or is part of a
/// larger use.
fn type_use<'s>(node: Node, src: &'s str) -> Option<Use<'s>> {
    let (named, types, place) = match node.kind() {
        "generic_type" => {
            let named = node.child_by_field_name("name")?;
            (named, type_args(node, src), Place::Type)
        }
        "extends_clause" => {
            let value = node.child_by_field_name("value")?;
            if value.kind() != "identifier" {
                return None;
            }
            (value, type_args(node, src), Place::Heritage)
        }
        _ => {
            let parent = node.parent()?;
            let is_name = parent.child_by_field_name("name") == Some(node)
                || parent.kind() == "infer_type" && children(parent).first() == Some(&node);
            if is_name {
                return None;
            }
            (node, Vec::new(), Place::Type)
        }
    };
    let (space, name) = match named.kind() {
        "nested_type_identifier" => {
            let space = named.child_by_field_name("module")?;
            if space.kind() != "identifier" {
                return None;
            }
            let space = src.get(space.byte_range())?;
            (Some(space), node_field(named, "name", src)?)
        }
        "type_identifier" | "identifier" => (None, src.get(named.byte_range())?),
        _ => return None,
    };
    Some(Use {
        space,
        name,
        args: types.len(),
        types,
        line: named.start_position().row + 1,
        place,
    })
}

/// The call at `node`, if it names a function (`f(1)`, `a.f<string>()`) and
/// has no spread.
fn call_use<'s>(node: Node, src: &'s str) -> Option<Use<'s>> {
    let callee = node.child_by_field_name("function")?;
    let (space, name) = match callee.kind() {
        "identifier" => (None, src.get(callee.byte_range())?),
        "member_expression" => {
            let object = callee.child_by_field_name("object")?;
            if object.kind() != "identifier" {
                return None;
            }
            let space = src.get(object.byte_range())?;
            (Some(space), node_field(callee, "property", src)?)
        }
        _ => return None,
    };
    let list = node.child_by_field_name("arguments")?;
    if list.kind() != "arguments" {
        return None; // A template string.
    }
    let values = children(list);
    if values.iter().any(|v| v.kind() == "spread_element") {
        return None;
    }
    let types = type_args(node, src);
    let values = values.into_iter().map(|v| {
        let (kinds, text) = (literal_kind(v, src)?, src.get(v.byte_range())?);
        Some(Arg { text, kinds })
    });
    Some(Use {
        space,
        name,
        args: types.len(),
        types,
        line: callee.start_position().row + 1,
        place: Place::Call(values.collect()),
    })
}

/// The type arguments of `node`; `None` for one that is unknown.
fn type_args<'s>(node: Node, src: &'s str) -> Vec<Option<Arg<'s>>> {
    let list = node.child_by_field_name("type_arguments");
    let args = list.map_or(Vec::new(), children).into_iter().map(|ty| {
        let kinds = type_kinds(ty, src, &|ty| {
            let value = children(ty).first().copied()?;
            Some(literal_kind(value, src)?.0)
        })?;
        let text = src.get(ty.byte_range())?;
        Some(Arg { text, kinds })
    });
    args.collect()
}

fn type_param<'s>(node: Node, src: &'s str) -> TypeParam<'s> {
    let constraint = node.child_by_field_name("constraint");
    let ty = constraint.and_then(|c| children(c).first().copied());
    let bound = match (constraint, ty) {
        (None, _) => Bound::Free,
        (_, Some(ty)) => constraint_kinds(ty, src).map_or(Bound::Unclear, Bound::Known),
        _ => Bound::Unclear,
    };
    TypeParam {
        name: node_field(node, "name", src).unwrap_or(""),
        bound,
        text: ty.and_then(|t| src.get(t.byte_range())).unwrap_or(""),
    }
}

/// The primitive types that `ty` is made of, beside `null` and `undefined`;
/// `None` if it has any other part.
fn constraint_kinds(ty: Node, src: &str) -> Option<Kinds> {
    type_kinds(ty, src, &|ty| {
        let value = children(ty).first().map(|n| n.kind());
        matches!(value, Some("null" | "undefined")).then_some(0)
    })
}

/// The primitive types that `ty` is made of; `None` if one is unknown.
/// `literal` gives the bits of a literal type.
fn type_kinds(ty: Node, src: &str, literal: &dyn Fn(Node) -> Option<u8>) -> Option<Kinds> {
    let mut bits = 0;
    // A long union is nested deeply, so no recursion.
    let mut stack = vec![ty];
    while let Some(ty) = stack.pop() {
        match ty.kind() {
            "union_type" | "parenthesized_type" => stack.extend(children(ty)),
            "predefined_type" => {
                let name = src.get(ty.byte_range())?;
                bits |= PRIMITIVES.iter().find(|(n, _)| *n == name)?.1 .0;
            }
            "literal_type" => bits |= literal(ty)?,
            _ => return None,
        }
    }
    (bits != 0).then_some(Kinds(bits))
}

/// The type of a plain literal, also in parentheses.
fn literal_kind(value: Node, src: &str) -> Option<Kinds> {
    let mut value = value;
    while value.kind() == "parenthesized_expression" {
        let [inner] = children(value)[..] else {
            return None;
        };
        value = inner;
    }
    if value.kind() == "unary_expression" {
        if !matches!(node_field(value, "operator", src)?, "-" | "+") {
            return None;
        }
        value = value.child_by_field_name("argument")?;
        if value.kind() != "number" {
            return None;
        }
    }
    match value.kind() {
        "string" | "template_string" => Some(STRING),
        // Not the bigint `1n`.
        "number" => (!src.get(value.byte_range())?.ends_with('n')).then_some(NUMBER),
        "true" | "false" => Some(BOOLEAN),
        _ => None,
    }
}

// These have twins in `record_ecma.rs`, which are private there.

/// The module that the import statement around `node` names.
fn import_source<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    let mut statement = node;
    while statement.kind() != "import_statement" {
        statement = statement.parent()?;
    }
    plain_string(statement.child_by_field_name("source")?, src)
}

/// The named children of `node` that are no comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !matches!(n.kind(), "comment" | "html_comment"))
        .collect()
}

/// The names `node` itself binds, as a value or a type. Too many only make a
/// name unknown.
fn bound_names<'s>(node: Node, src: &'s str) -> Vec<&'s str> {
    let field = |name: &str| node.child_by_field_name(name).into_iter().collect();
    let mut stack: Vec<Node> = match node.kind() {
        "class"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "type_alias_declaration"
        | "function_declaration"
        | "function_expression"
        | "function_signature"
        | "generator_function"
        | "generator_function_declaration"
        | "internal_module"
        | "module"
        | "type_parameter"
        | "mapped_type_clause"
        | "variable_declarator" => field("name"),
        "required_parameter" | "optional_parameter" => field("pattern"),
        "arrow_function" | "catch_clause" => field("parameter"),
        "for_in_statement" => field("left"),
        "import_specifier" => match node.child_by_field_name("alias") {
            Some(alias) => vec![alias],
            None => field("name"),
        },
        "infer_type"
        | "import_clause"
        | "namespace_import"
        | "import_require_clause"
        | "import_alias" => children(node).into_iter().take(1).collect(),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    while let Some(node) = stack.pop() {
        match node.kind() {
            "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
                out.extend(src.get(node.byte_range()));
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                stack.extend(node.child_by_field_name("left"));
            }
            "pair_pattern" => stack.extend(node.child_by_field_name("value")),
            "array_pattern" | "object_pattern" | "rest_pattern" => stack.extend(children(node)),
            _ => {}
        }
    }
    out
}

// -------------------------------------------------------------- All files

/// The files of the merge, and what was read from those that matter.
struct World<'f, 's> {
    files: &'f [&'f FileAnalysis<'s>],
    /// Each file's versions. `None`: one of them is unknown.
    modules: HashMap<usize, Option<[Rc<Module<'s>>; 4]>>,
}

/// How the type or function of a [`Candidate`] changed.
enum Target<'m, 's> {
    /// It requires more type arguments.
    Arity {
        old: Arity,
        new: Arity,
        is_class: bool,
    },
    /// Some of its type parameters allow less.
    Constraints {
        changes: Vec<Change<'s>>,
        /// The declaration for the side that did not change them.
        was: &'m Decl<'s>,
        now: &'m Decl<'s>,
        /// Whether `T` can be inferred alike from a call in every version.
        inferable: bool,
    },
}

/// A type parameter that allows less than before.
struct Change<'s> {
    index: usize,
    name: &'s str,
    old: Bound,
    new: Kinds,
    text: &'s str,
}

impl Change<'_> {
    /// Whether `arg` was right before and is now wrong.
    fn breaks(&self, arg: &Arg) -> bool {
        self.old.allows(arg.kinds) && !arg.kinds.within(self.new)
    }
}

impl<'s> Target<'_, 's> {
    /// Whether `u`, if it means this type, was right before and is now wrong.
    fn breaks(&self, u: &Use<'s>) -> bool {
        match self {
            Target::Arity { old, new, is_class } => {
                let named = match u.place {
                    Place::Type => true,
                    Place::Heritage => *is_class,
                    Place::Call(_) => false,
                };
                named && (old.min..=old.max).contains(&u.args) && u.args < new.min
            }
            Target::Constraints { .. } => self.misfit(u).is_some(),
        }
    }

    /// The first type parameter that `u` no longer fits, and the argument.
    fn misfit<'a>(&'a self, u: &Use<'s>) -> Option<(&'a Change<'s>, Arg<'s>)> {
        let Target::Constraints {
            changes,
            was,
            now,
            inferable,
        } = self
        else {
            return None;
        };
        match (&u.place, was.kind) {
            (Place::Type, DeclKind::Class | DeclKind::Type)
            | (Place::Heritage, DeclKind::Class) => {}
            (Place::Call(values), DeclKind::Function) => {
                let count = values.len();
                let fits = was.params.takes(count) && now.params.takes(count);
                if !fits || was.rejects(u, values) {
                    return None;
                }
                if u.args == 0 {
                    let inferred = |c: &'a Change<'s>| Some((c, was.inferred(c, values)?));
                    let mut found = changes.iter().filter_map(inferred);
                    return found.find(|(c, arg)| *inferable && c.breaks(arg));
                }
            }
            _ => return None,
        }
        if !(was.arity.min..=was.arity.max).contains(&u.args) {
            return None;
        }
        let given = |c: &'a Change<'s>| Some((c, (*u.types.get(c.index)?)?));
        let mut found = changes.iter().filter_map(given);
        found.find(|(c, arg)| c.breaks(arg))
    }
}

impl<'s> Decl<'s> {
    /// Whether the literals among the arguments `values` of the call `u`
    /// surely don't fit this function.
    fn rejects(&self, u: &Use, values: &[Option<Arg>]) -> bool {
        self.params.types.iter().zip(values).any(|(param, value)| {
            let (text, known) = *param;
            let mut params = self.type_params.iter().zip(&u.types);
            let given = || {
                let (_, arg) = params.find(|(p, _)| p.name == text)?;
                arg.map(|arg| arg.kinds)
            };
            match (value, known.or_else(given)) {
                (Some(value), Some(kinds)) => !value.kinds.within(kinds),
                _ => false,
            }
        })
    }

    /// The first of the arguments `values` that the type parameter of `c` is
    /// inferred from, if all of those are literals of one kind.
    fn inferred(&self, c: &Change, values: &[Option<Arg<'s>>]) -> Option<Arg<'s>> {
        let mut first: Option<Arg> = None;
        for ((text, _), value) in self.params.types.iter().zip(values) {
            if !mentions(text, c.name) {
                continue;
            }
            let value = value.filter(|_| *text == c.name)?;
            if first.is_some_and(|f| f.kinds != value.kinds) {
                return None;
            }
            first = first.or(Some(value));
        }
        first
    }
}

impl<'s> World<'_, 's> {
    /// Read every version of `file`, each distinct text once.
    fn read(&mut self, file: usize) {
        if self.modules.contains_key(&file) {
            return;
        }
        let modules = self.files.get(file).and_then(|f| read_versions(f));
        self.modules.insert(file, modules);
    }

    fn module(&self, file: usize, v: usize) -> Option<&Module<'s>> {
        self.modules.get(&file)?.as_ref()?.get(v).map(Rc::as_ref)
    }

    /// The declaration of the type of `c` in version `v`, if it is the only
    /// one.
    fn decl(&self, c: &Candidate, v: usize) -> Option<&Decl<'s>> {
        let module = self.module(c.home, v)?;
        let only = module.is_module && module.times_bound(c.name) == 1;
        module.decls.get(c.name).filter(|_| only)
    }

    /// `None` unless `c.side` alone changed the type parameters, and now
    /// requires more type arguments or allows less for one.
    fn target(&self, c: &Candidate) -> Option<Target<'_, 's>> {
        let (base, now) = (self.decl(c, BASE)?, self.decl(c, MERGED)?);
        let changer = self.decl(c, c.side.version())?;
        let was = self.decl(c, c.side.other().version())?;
        let all = [base, changer, was, now];
        let (old, new) = (base.arity, now.arity);
        if changer.arity != new || was.arity != old {
            return None;
        }
        if old != new {
            let is_class = now.kind == DeclKind::Class;
            let types = all.iter().all(|d| d.kind != DeclKind::Function);
            return (new.min > old.min && types).then_some(Target::Arity { old, new, is_class });
        }
        if all.iter().any(|d| d.kind != now.kind) {
            return None;
        }
        let changes: Vec<_> = (0..new.max)
            .filter_map(|index| {
                let [b, x, y, m] = all.map(|d| d.type_params.get(index));
                let (b, x, y, m) = (b?, x?, y?, m?);
                let Bound::Known(kinds) = m.bound else {
                    return None;
                };
                let changed = y.bound == b.bound && x.bound == m.bound;
                let narrowed = match b.bound {
                    Bound::Free => true,
                    Bound::Known(before) => !before.within(kinds),
                    Bound::Unclear => false,
                };
                (changed && narrowed).then_some(Change {
                    index,
                    name: m.name,
                    old: b.bound,
                    new: kinds,
                    text: m.text,
                })
            })
            .collect();
        let names = |d: &'_ Decl<'s>| d.type_params.iter().map(|p| p.name).collect::<Vec<_>>();
        let inferable = !now.params.rest
            && all
                .iter()
                .all(|d| d.params == now.params && names(d) == names(now));
        (!changes.is_empty()).then_some(Target::Constraints {
            changes,
            was,
            now,
            inferable,
        })
    }

    /// Whether `u` in version `v` of `file` surely means the type of `c`.
    fn means(&self, file: usize, v: usize, u: &Use, c: &Candidate) -> bool {
        self.resolve(file, v, u, c) == Some(true)
    }

    fn resolve(&self, file: usize, v: usize, u: &Use, c: &Candidate) -> Option<bool> {
        let module = self.module(file, v)?;
        if module.times_bound(u.space.unwrap_or(u.name)) != 1 {
            return None;
        }
        let decl = self.decl(c, v)?;
        let (source, exported) = match u.space {
            None if module.decls.contains_key(u.name) => {
                return Some(file == c.home && u.name == c.name);
            }
            None => *module.imports.get(u.name)?,
            Some(space) => (*module.spaces.get(space)?, u.name),
        };
        let importer = self.files.get(file)?.path;
        let home = self.imported(importer, v, source)?;
        let path = self.files.get(home)?.path;
        let found = home == c.home && exported == c.name && decl.exported;
        Some(found && before_index(importer, source, path).is_empty())
    }

    /// The one file of version `v` that the import of `source` names.
    fn imported(&self, importer: Option<&str>, v: usize, source: &str) -> Option<usize> {
        let mut homes = self.files.iter().enumerate().filter(|(_, f)| {
            !f.src[v].is_empty() && resolves_to(importer, source, f.path) == Some(true)
        });
        let (home, _) = homes.next()?;
        homes.next().is_none().then_some(home)
    }

    fn report(&self, c: &Candidate, out: &mut Vec<Finding>) {
        let Some(target) = self.target(c) else {
            return;
        };
        let (x, y) = (c.side.version(), c.side.other().version());
        // The uses in version `v` of `file` that surely are wrong now.
        let wrong = |file: usize, v: usize| -> Option<Vec<&Use<'s>>> {
            let uses = self.module(file, v)?.uses.iter();
            Some(
                uses.filter(|u| target.breaks(u) && self.means(file, v, u, c))
                    .collect(),
            )
        };
        // Broken before the merge, or a file that can't be read.
        if c.users
            .iter()
            .any(|&file| wrong(file, x).map_or(true, |uses| !uses.is_empty()))
        {
            return;
        }
        for &file in &c.users {
            let (Some(f), Some(merged), Some(added)) =
                (self.files.get(file), wrong(file, MERGED), wrong(file, y))
            else {
                continue;
            };
            let silenced = ["@ts-nocheck", "@ts-ignore", "@ts-expect-error"]
                .iter()
                .any(|comment| f.src[MERGED].contains(comment));
            if merged.is_empty() || silenced {
                continue;
            }
            // Those that are written the same, whatever they mean there.
            let spelled: HashSet<_> = merged.iter().map(|u| u.spelled()).collect();
            let alike = |v: usize| {
                let uses = self.module(file, v)?.uses.iter();
                let same = |u: &&Use<'s>| target.breaks(u) && spelled.contains(&u.spelled());
                Some(uses.filter(same).count())
            };
            let (Some(before), Some(0)) = (alike(BASE), alike(x)) else {
                continue;
            };
            if added.len() > before {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: c.name.to_string(),
                    side: Some(c.side),
                    message: message(c, &target, &merged),
                });
            }
        }
    }
}

/// Every version of `f`; `None` when one can't be read.
fn read_versions<'s>(f: &FileAnalysis<'s>) -> Option<[Rc<Module<'s>>; 4]> {
    let read = |v: usize| {
        let src = f.src[v];
        // Also a version without the file.
        if src.is_empty() {
            return Some(Rc::new(Module::default()));
        }
        if !f.tree_ok(v) {
            return None;
        }
        Some(Rc::new(Module::new(&*f.tree(v)?, src)))
    };
    let base = read(BASE)?;
    let mut known = vec![(f.src[BASE], Rc::clone(&base))];
    let mut next = |v: usize| {
        let same = known.iter().find(|(src, _)| *src == f.src[v]);
        if let Some((_, module)) = same {
            return Some(Rc::clone(module));
        }
        let module = read(v)?;
        known.push((f.src[v], Rc::clone(&module)));
        Some(module)
    };
    Some([base, next(OURS)?, next(THEIRS)?, next(MERGED)?])
}

/// `uses`: those in the merged text.
fn message(c: &Candidate, target: &Target, uses: &[&Use]) -> String {
    let lines: BTreeSet<usize> = uses.iter().map(|u| u.line).collect();
    let lines: Vec<String> = lines.iter().map(usize::to_string).collect();
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let (made, added) = match target {
        Target::Arity { new, .. } => {
            let required = new.min;
            let made = format!("require {required} type argument{}", s(required));
            let added = match uses {
                [only] => format!("a use with {}", only.args),
                _ => "uses with fewer".to_string(),
            };
            (format!("`{}` {made}", c.name), added)
        }
        Target::Constraints { .. } => {
            let first = uses.first().and_then(|u| target.misfit(u));
            let made = first.map_or(String::new(), |(change, _)| {
                let text: Vec<&str> = change.text.split_whitespace().collect();
                let text = text.join(" ");
                format!("`{}` of `{}` extend `{text}`", change.name, c.name)
            });
            let short = |text: &&str| text.len() <= MAX_ARG && !text.contains(['\n', '`']);
            let arg = first.map(|(_, arg)| arg.text).filter(short);
            let added = match (uses, arg) {
                ([_], Some(arg)) => format!("a use with `{arg}`"),
                ([_], None) => "a use that doesn't fit".to_string(),
                _ => "uses that don't fit".to_string(),
            };
            (made, added)
        }
    };
    format!(
        "{} made {made}, but {} added {added} at line{} {}",
        c.side.name(),
        c.side.other().name(),
        s(lines.len()),
        lines.join(", "),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn type_parameter_lists_are_seen_in_the_text() {
        for (text, want) in [
            ("class K<T> {}", &[("K", Some("<T>"))][..]),
            ("export interface K <T, V> {}", &[("K", Some("<T, V>"))]),
            ("type\n  $é<\n  T\n> = T", &[("$é", Some("<\n  T\n>"))]),
            (
                "type K<T extends () => A<B<C>>> = T",
                &[("K", Some("<T extends () => A<B<C>>>"))],
            ),
            ("class K<T", &[("K", None)]),
            ("class K<é", &[("K", None)]),
            ("class K {} interface L<T> {}", &[("L", Some("<T>"))]),
            ("class K extends A<T> {}", &[]),
            ("subtype K<T>", &[]),
            ("étype K<T>", &[]),
            ("typeK<T>", &[]),
            ("enum K<T>", &[]),
            (
                "function f<T extends string>() {}",
                &[("f", Some("<T extends string>"))],
            ),
            ("function f<T>() {}", &[]),
            ("function f<T, U>() {}", &[]),
            ("function f<T extends A>() {}", &[]),
            ("function f<T", &[("f", None)]),
            ("type <T>", &[]),
            ("type é", &[]),
            ("type ", &[]),
            ("type", &[]),
            ("", &[]),
        ] {
            assert_eq!(headers(text), want, "{text:?}");
        }
        let long = format!("type K<{}>", "T".repeat(MAX_LIST));
        assert_eq!(headers(&long), [("K", None)]);
    }

    /// The findings, and the most source bytes parsed again at once, with every
    /// syntax tree dropped: 0 means the check read no tree.
    fn run_dropped(files: &[(&str, [&str; 4])]) -> (usize, usize) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .map(|(path, [base, ours, theirs, merged])| {
                let versions = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&versions, false).expect("parses")
            })
            .collect();
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn reads_no_tree_without_both_changes() {
        let k = "export interface K<T> {\n  v: T;\n}\n";
        let k2 = "export interface K<T, U> {\n  v: T;\n}\n";
        let body = "export interface K<T> {\n  v: T;\n  w: T;\n}\n";
        let u = "import { K } from './k';\nexport let u: K<string>;\n";
        let edited = format!("{u}export let v: K<string>;\n");
        let other = "export const n = 1;\n";

        let (found, bytes) = run_dropped(&[("k.ts", [k, k2, k, k2]), ("u.ts", ["", "", u, u])]);
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");

        for (name, home, user) in [
            ("no change", [k; 4], ["", "", u, u]),
            ("the same list", [k, body, k, body], ["", "", u, u]),
            ("a new type", ["", k2, "", k2], ["", "", u, u]),
            ("no use", [k, k2, k, k2], ["", "", other, other]),
            ("an old use", [k, k2, k, k2], [u; 4]),
            (
                "one side changed both",
                [k, k2, k, k2],
                [u, &edited, u, &edited],
            ),
        ] {
            let files = [("k.ts", home), ("u.ts", user)];
            assert_eq!(run_dropped(&files), (0, 0), "{name}");
        }

        let f = "export function f<T>(x: T) {}\n";
        let narrow = "export function f<T extends string>(x: T) {}\n";
        let more = "export function f<T, U>(x: T) {}\n";
        let body = "export function f<T>(x: T) {\n  g(x);\n}\n";
        let u = "import { f } from './k';\nf(1);\n";
        let (found, bytes) =
            run_dropped(&[("k.ts", [f, narrow, f, narrow]), ("u.ts", ["", "", u, u])]);
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");
        for (name, home, user) in [
            ("one more type parameter", more, u),
            ("a function body", body, u),
            ("a constraint without a use", narrow, other),
        ] {
            let files = [("k.ts", [f, home, f, home]), ("u.ts", ["", "", user, user])];
            assert_eq!(run_dropped(&files), (0, 0), "{name}");
        }
    }
}
