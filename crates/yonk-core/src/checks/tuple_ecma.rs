//! Part of check 5, [`FindingKind::MissingField`]: one side changes how many
//! elements the tuple type `P` has, the other adds an array literal of the old
//! length where a `P` is expected. Git merges both clean, but the result no
//! longer compiles (`TS2322`, `TS2345`; bead yonk-1lp83.336).
//!
//! Reported, for a literal written in place:
//!
//! - a variable whose written type is `P`: `const p: P = [1, 2]`;
//! - `[1, 2] satisfies P`;
//! - a `return` of a function with the return type `P`, and the body of such an
//!   arrow function;
//! - an argument of a top-level function whose parameter has the type `P`:
//!   `f([1, 2])`, also when `f` is a `const` with a function in it.
//!
//! `P` must be a top-level alias of a tuple type. It and `f` are declared in the
//! file that uses them, or in another file of the merge that exports them where
//! it declares them, imported through a relative path by name (`P`) or in a
//! namespace import (`ns.P`).
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - Every version of `P` is a tuple written in place, without type parameters
//!   or a rest element, and only one side changed its length. A length that the
//!   new `P` still takes, as after adding an optional element, is fine.
//! - `P` and `f` are the only things of their name in their files, which are
//!   modules, and no file of the merge that names them has a `declare module`,
//!   `global` or `namespace`. An `f` with overloads or type parameters is left
//!   out.
//! - The local names of `P` and `f` are bound once in the file of the use. An
//!   import fits one file only: no unchanged file wins over an index file
//!   ([`before_index`]).
//! - The literal has no spread and no hole, and is behind no `as`, `<P>` or `!`.
//!   No argument before it is a spread.
//! - The file had no use of `P` with a wrong length in any input version, and
//!   the side that added this one has it more often than base does.
//! - No `@ts-ignore` or the like may cover the use, and its file is no `.d.ts`.
//!
//! Still missed: `readonly [..]`, a tuple with a rest element, `P` inside
//! another type (`Readonly<P>`, `P | null`, `P[]`), class fields, parameter
//! defaults, assignments, object properties, methods and `new`, the `return` of
//! an `async` function or a generator, `return c ? [1, 2] : q`, a name imported
//! through a barrel, `export { P }`, a default import or a path alias, and a `P`
//! or `f` in a file the merge did not change.
//!
//! No syntax tree is read before the entities and texts show that one side
//! changed the length of a tuple type and the other side changed a file with a
//! `[` that names the type, or a function of a file that names it.

use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, not_shadowed};
use super::{
    mentions, node_field, plain_string, strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind,
    MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use tree_sitter::{Node, Tree};

/// The longest code quoted in a message, in characters.
const MAX_QUOTED: usize = 80;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    all: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = all
        .iter()
        .filter(|f| matches!(f.lang, Language::TypeScript | Language::Tsx))
        .collect();
    let mut world = World {
        files: &files,
        opaque,
        modules: HashMap::new(),
    };
    let mut found = Vec::new();
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in resized_tuples(f, side) {
                let (users, callees) = users(&files, name, side.other().version());
                if !users.is_empty() && !augmented(&files, opaque, name) {
                    let candidate = Candidate {
                        home,
                        name,
                        side,
                        users,
                        callees,
                    };
                    world.report(&candidate, &mut found);
                }
            }
        }
    }
    if !found.is_empty() {
        out.extend(not_shadowed(all, repo, found));
    }
}

/// A tuple type whose length `side` may have changed.
struct Candidate<'s> {
    /// The index of its file.
    home: usize,
    name: &'s str,
    side: MergeSide,
    /// The files the other side changed that may hold a [`Use`] of it.
    users: Vec<usize>,
    /// The files with the functions those may call.
    callees: BTreeSet<usize>,
}

/// How many elements a tuple type takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lengths {
    min: usize,
    max: usize,
}

impl Lengths {
    /// Count the elements, each given as whether it is optional. `None` when a
    /// required one follows an optional one, which is an error.
    fn count(elements: impl IntoIterator<Item = bool>) -> Option<Self> {
        let mut out = Lengths { min: 0, max: 0 };
        for optional in elements {
            if !optional {
                if out.min != out.max {
                    return None;
                }
                out.min += 1;
            }
            out.max += 1;
        }
        Some(out)
    }

    fn accepts(self, len: usize) -> bool {
        (self.min..=self.max).contains(&len)
    }

    /// Whether `after` refuses a length that `self` accepts.
    fn loses(self, after: Lengths) -> bool {
        self.min < after.min || self.max > after.max
    }
}

impl fmt::Display for Lengths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.min == self.max {
            true => write!(f, "{}", self.min),
            false => write!(f, "{} to {}", self.min, self.max),
        }
    }
}

/// The tuple types of `f` whose length `side` alone may have changed, by the
/// text of their entities.
fn resized_tuples<'s>(f: &'s FileAnalysis, side: MergeSide) -> Vec<&'s str> {
    let (x, y) = (side.version(), side.other().version());
    if f.src[BASE] == f.src[x] {
        return Vec::new();
    }
    let types = |v: usize| {
        f.entities[v]
            .iter()
            .filter(|e| e.kind == EntityKind::Type)
            .map(move |e| (e.name.as_str(), f.src[v].get(e.span.clone()).unwrap_or("")))
    };
    let after: HashMap<&str, &str> = types(x).collect();
    let mut out: Vec<(&str, Lengths)> = types(BASE)
        .filter_map(|(name, text)| {
            let changed = after.get(name).filter(|changed| **changed != text)?;
            let base = lengths_in_text(text)?;
            base.loses(lengths_in_text(changed)?)
                .then_some((name, base))
        })
        .collect();
    if !out.is_empty() && f.src[y] != f.src[BASE] {
        let other: HashMap<&str, &str> = types(y).collect();
        out.retain(|(name, base)| {
            other.get(name).and_then(|text| lengths_in_text(text)) == Some(*base)
        });
    }
    out.into_iter().map(|(name, _)| name).collect()
}

/// The lengths of the tuple type in `text`, the declaration of an alias.
/// `None` if it seems to be another type or to have a rest element. Only a
/// filter: the syntax tree decides.
fn lengths_in_text(text: &str) -> Option<Lengths> {
    let mut rest = text;
    while next_code(&mut rest)? != '=' {}
    if next_code(&mut rest)? != '[' {
        return None;
    }
    let mut elements = Vec::new();
    let mut depth = 1_usize;
    // The last character of this element, and whether it is `name?: type`.
    let (mut last, mut optional) = (None, false);
    while depth > 0 {
        let c = next_code(&mut rest)?;
        match c {
            '[' | '(' | '{' | '<' => depth += 1,
            '>' if last == Some('=') => {} // `=>`
            ']' | ')' | '}' | '>' => depth -= 1,
            '.' if last.is_none() => return None,
            ':' if depth == 1 && last == Some('?') => optional = true,
            _ => {}
        }
        if depth == 0 || (depth == 1 && c == ',') {
            // Nothing follows a trailing comma.
            if let Some(last) = last.take() {
                elements.push(optional || last == '?');
            }
            optional = false;
        } else {
            last = Some(c);
        }
    }
    // Not `[A, B][]` or `[A] | [B]`.
    if !matches!(next_code(&mut rest), None | Some(';')) {
        return None;
    }
    Lengths::count(elements)
}

/// Take the next character of code from `rest`: no space or comment, and a
/// quote for a whole string.
fn next_code(rest: &mut &str) -> Option<char> {
    loop {
        *rest = rest.trim_start();
        let after = if let Some(comment) = rest.strip_prefix("//") {
            comment.split_once('\n')?.1
        } else if let Some(comment) = rest.strip_prefix("/*") {
            comment.split_once("*/")?.1
        } else {
            break;
        };
        *rest = after;
    }
    let mut chars = rest.chars();
    let c = chars.next()?;
    if matches!(c, '"' | '\'' | '`') {
        while let Some(inner) = chars.next() {
            if inner == '\\' {
                chars.next();
            } else if inner == c {
                *rest = chars.as_str();
                return Some(c);
            }
        }
        return None; // Not closed.
    }
    *rest = chars.as_str();
    Some(c)
}

/// The files that version `y` changed and whose merged text may hold a [`Use`]
/// of the type `name`, and the files with the functions they may call with one.
fn users(files: &[&FileAnalysis], name: &str, y: usize) -> (Vec<usize>, BTreeSet<usize>) {
    let declarations = |path: &str| {
        [".d.ts", ".d.mts", ".d.cts"]
            .iter()
            .any(|e| path.ends_with(e))
    };
    let changed: Vec<(usize, &str)> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            f.src[y] != f.src[BASE]
                && !f.path.is_some_and(declarations)
                && f.src[MERGED].contains('[')
                && !f.src[MERGED].contains("@ts-nocheck")
        })
        .map(|(i, f)| (i, f.src[MERGED]))
        .collect();
    let (mut users, mut callees) = (Vec::new(), BTreeSet::new());
    if changed.is_empty() {
        return (users, callees);
    }
    let functions: Vec<(usize, Vec<&str>)> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| mentions(f.src[MERGED], name))
        .map(|(i, f)| {
            let names = f.entities[MERGED]
                .iter()
                .filter(|e| matches!(e.kind, EntityKind::Function | EntityKind::Constant))
                .map(|e| strip_dup_suffix(&e.name));
            (i, names.collect())
        })
        .collect();
    for (user, text) in changed {
        let words: HashSet<&str> = text.split(|c| !is_word(c)).collect();
        let called = functions
            .iter()
            .filter(|(_, names)| names.iter().any(|n| words.contains(n)))
            .map(|(i, _)| *i);
        let mut calls = false;
        for file in called {
            calls = true;
            callees.insert(file);
        }
        if calls || words.contains(name) {
            users.push(user);
        }
    }
    (users, callees)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Whether a file that names `name` has a `declare module` or the like, which
/// may add to it.
fn augmented(files: &[&FileAnalysis], opaque: &[&str], name: &str) -> bool {
    let texts = files.iter().flat_map(|f| f.src);
    texts.chain(opaque.iter().copied()).any(|text| {
        text.split("declare").skip(1).any(|rest| {
            let rest = rest.trim_start();
            ["module", "global", "namespace"]
                .iter()
                .any(|w| rest.starts_with(w))
        }) && mentions(text, name)
    })
}

/// The name of a type or function at a use.
enum Name<'s> {
    /// `P`.
    Local(&'s str),
    /// `ns.P`: the local name `ns` and the name in that module.
    Space(&'s str, &'s str),
}

/// What gives an array literal its expected type.
enum Target<'s> {
    /// This type, written at the literal.
    Type(Name<'s>),
    /// The parameter `position` of `callee`, called with `passed` arguments.
    Arg {
        callee: Name<'s>,
        position: usize,
        passed: usize,
    },
}

/// An array literal where a named type is expected.
struct Use<'s> {
    target: Target<'s>,
    /// The number of its elements.
    len: usize,
    /// The code around it, as written.
    text: &'s str,
    /// It may give no type error here.
    silenced: bool,
}

/// What this check needs from one version of a file. It borrows only the
/// source text, so that one syntax tree at a time is held.
#[derive(Default)]
struct Module<'s> {
    /// It has an import or an export.
    is_module: bool,
    /// How often each name is bound anywhere in the file.
    bound: HashMap<&'s str, usize>,
    /// The top-level type aliases. `None`: no tuple of a known length.
    types: HashMap<&'s str, Option<Lengths>>,
    /// The parameters of the top-level functions without type parameters.
    /// `None`: a rest parameter, or its type is no plain name.
    functions: HashMap<&'s str, Vec<Option<Name<'s>>>>,
    /// Those of `types` and `functions` exported by their own statement, by
    /// name.
    exported: HashSet<&'s str>,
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
                "type_alias_declaration" => out.add_type(node, src),
                "function_declaration" => out.add_function(node, node, node, src),
                "import_specifier" => out.add_import(node, src),
                "namespace_import" => out.add_space(node, src),
                "variable_declarator" => {
                    out.add_constant(node, src);
                    out.uses.extend(variable(node, src));
                }
                "satisfies_expression" => out.uses.extend(satisfies(node, src)),
                "return_statement" => out.uses.extend(returned(node, src)),
                "arrow_function" => out.uses.extend(arrow_body(node, src)),
                "call_expression" => out.uses.extend(arguments(node, src)),
                _ => {}
            }
        });
        out
    }

    fn add_type(&mut self, node: Node, src: &'s str) {
        let Some(exported) = top_level(node) else {
            return;
        };
        if let Some(name) = node_field(node, "name", src) {
            self.types.insert(name, lengths(node, src));
            if exported {
                self.exported.insert(name);
            }
        }
    }

    /// Add `function`, which `named` gives its name in the statement
    /// `declaration`.
    fn add_function(&mut self, declaration: Node, named: Node, function: Node, src: &'s str) {
        let Some(exported) = top_level(declaration) else {
            return;
        };
        if function.child_by_field_name("type_parameters").is_some() {
            return;
        }
        if let Some(name) = node_field(named, "name", src) {
            self.functions.insert(name, parameters(function, src));
            if exported {
                self.exported.insert(name);
            }
        }
    }

    /// Add the function in `const f = (p: P) => p`.
    fn add_constant(&mut self, declarator: Node, src: &'s str) {
        let function = declarator
            .child_by_field_name("value")
            .filter(|v| matches!(v.kind(), "arrow_function" | "function_expression"));
        let declaration = declarator
            .parent()
            .filter(|d| d.kind() == "lexical_declaration" && has_child(*d, "const"));
        let (Some(function), Some(declaration)) = (function, declaration) else {
            return;
        };
        let plain = declarator
            .child_by_field_name("name")
            .is_some_and(|n| n.kind() == "identifier");
        if plain && declarator.child_by_field_name("type").is_none() {
            self.add_function(declaration, declarator, function, src);
        }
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

/// Whether the top-level statement `node` is exported by name; `None` if it is
/// not at the top level.
fn top_level(node: Node) -> Option<bool> {
    let parent = node.parent()?;
    if parent.kind() == "program" {
        return Some(false);
    }
    let top = parent.kind() == "export_statement" && parent.parent()?.kind() == "program";
    top.then(|| !has_child(parent, "default"))
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).any(|n| n.kind() == kind);
    found
}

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
        .filter(|n| !is_comment(*n))
        .collect()
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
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

/// The lengths of the tuple type that the alias at `node` stands for. `None`
/// for another type, a rest element and type parameters.
fn lengths(node: Node, src: &str) -> Option<Lengths> {
    let value = node.child_by_field_name("value")?;
    if node.child_by_field_name("type_parameters").is_some() || value.kind() != "tuple_type" {
        return None;
    }
    let mut elements = Vec::new();
    for element in children(value) {
        // `...T[]` or `...name: T[]`.
        if src.get(element.byte_range())?.starts_with("...") {
            return None;
        }
        elements.push(matches!(
            element.kind(),
            "optional_type" | "optional_parameter"
        ));
    }
    Lengths::count(elements)
}

/// The type of each parameter of `function`, if that is a plain name.
fn parameters<'s>(function: Node, src: &'s str) -> Vec<Option<Name<'s>>> {
    let Some(list) = function.child_by_field_name("parameters") else {
        return Vec::new(); // `p => p`: no written type.
    };
    let kind = |parameter: Node| parameter.child_by_field_name("pattern").map(|p| p.kind());
    children(list)
        .into_iter()
        .filter(|p| kind(*p) != Some("this"))
        .map(|p| match kind(p) {
            Some("rest_pattern") => None,
            _ => written_type(p, "type", src),
        })
        .collect()
}

/// The type in the annotation `field` of `node`, if it is a plain name.
fn written_type<'s>(node: Node, field: &str, src: &'s str) -> Option<Name<'s>> {
    let annotation = node.child_by_field_name(field)?;
    if annotation.kind() != "type_annotation" {
        return None; // `p is P`
    }
    type_name(only_child(annotation)?, src)
}

/// The type named at `node`: `P` or `ns.P`.
fn type_name<'s>(node: Node, src: &'s str) -> Option<Name<'s>> {
    match node.kind() {
        "type_identifier" => src.get(node.byte_range()).map(Name::Local),
        "nested_type_identifier" => {
            let space = node.child_by_field_name("module")?;
            if space.kind() != "identifier" {
                return None;
            }
            let name = node_field(node, "name", src)?;
            Some(Name::Space(src.get(space.byte_range())?, name))
        }
        _ => None,
    }
}

/// The function called at `node`: `f` or `ns.f`.
fn callee_name<'s>(node: Node, src: &'s str) -> Option<Name<'s>> {
    match node.kind() {
        "identifier" => src.get(node.byte_range()).map(Name::Local),
        "member_expression" => {
            let space = node.child_by_field_name("object")?;
            if space.kind() != "identifier" {
                return None;
            }
            let name = node_field(node, "property", src)?;
            Some(Name::Space(src.get(space.byte_range())?, name))
        }
        _ => None,
    }
}

/// The number of elements of the array literal at `node`, maybe in parentheses.
/// `None` for anything else, a spread and a hole.
fn literal_length(node: Node) -> Option<usize> {
    let mut array = node;
    while array.kind() == "parenthesized_expression" {
        array = only_child(array)?;
    }
    if array.kind() != "array" {
        return None;
    }
    let (mut len, mut filled) = (0, false);
    let mut cursor = array.walk();
    for child in array.children(&mut cursor) {
        match child.kind() {
            "spread_element" => return None,
            "," if !filled => return None,
            "," => filled = false,
            _ if child.is_named() && !is_comment(child) => {
                len += 1;
                filled = true;
            }
            _ => {}
        }
    }
    Some(len)
}

/// The use at `site` of the literal `value`, where `target` is expected.
fn typed<'s>(site: Node, value: Node, target: Name<'s>, src: &'s str) -> Option<Use<'s>> {
    Some(Use {
        target: Target::Type(target),
        len: literal_length(value)?,
        text: src.get(site.byte_range())?.trim_end_matches(';'),
        silenced: silenced(site, src),
    })
}

/// `p: P = [1, 2]`.
fn variable<'s>(node: Node, src: &'s str) -> Option<Use<'s>> {
    let value = node.child_by_field_name("value")?;
    typed(node, value, written_type(node, "type", src)?, src)
}

/// `[1, 2] satisfies P`.
fn satisfies<'s>(node: Node, src: &'s str) -> Option<Use<'s>> {
    let parts = children(node);
    let [value, ty] = parts.as_slice() else {
        return None;
    };
    typed(node, *value, type_name(*ty, src)?, src)
}

/// `return [1, 2]` in a function with the return type `P`.
fn returned<'s>(node: Node, src: &'s str) -> Option<Use<'s>> {
    let value = only_child(node)?;
    literal_length(value)?; // Look for the function only then.
    let mut function = node.parent()?;
    while !matches!(
        function.kind(),
        "function_declaration"
            | "function_expression"
            | "arrow_function"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
    ) {
        function = function.parent()?;
    }
    typed(node, value, return_type(function, src)?, src)
}

/// `(): P => [1, 2]`.
fn arrow_body<'s>(node: Node, src: &'s str) -> Option<Use<'s>> {
    let value = node.child_by_field_name("body")?;
    typed(node, value, return_type(node, src)?, src)
}

/// The written type of what `function` returns, if that is a plain name.
fn return_type<'s>(function: Node, src: &'s str) -> Option<Name<'s>> {
    if has_child(function, "async") || has_child(function, "*") {
        return None;
    }
    written_type(function, "return_type", src)
}

/// The array literals that the call at `node` passes, up to a spread.
fn arguments<'s>(node: Node, src: &'s str) -> Vec<Use<'s>> {
    let mut out = Vec::new();
    let list = node
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "arguments");
    let (Some(function), Some(list)) = (node.child_by_field_name("function"), list) else {
        return out;
    };
    if node.child_by_field_name("type_arguments").is_some() {
        return out;
    }
    let passed = children(list);
    for (position, argument) in passed.iter().enumerate() {
        if argument.kind() == "spread_element" {
            break;
        }
        let Some(len) = literal_length(*argument) else {
            continue;
        };
        let (Some(callee), Some(text)) = (callee_name(function, src), src.get(node.byte_range()))
        else {
            break;
        };
        out.push(Use {
            target: Target::Arg {
                callee,
                position,
                passed: passed.len(),
            },
            len,
            text,
            silenced: silenced(node, src),
        });
    }
    out
}

/// The one named child of `node` that is no comment.
fn only_child(node: Node) -> Option<Node> {
    match children(node).as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// Whether the use at `site` may give no error: it is in a conditional type, a
/// namespace or a `declare`, or a comment in its statement or right above a
/// node around it turns errors off.
fn silenced(site: Node, src: &str) -> bool {
    let off = |start: usize, end: usize| {
        src.get(start..end).map_or(true, |text| {
            text.contains("@ts-ignore") || text.contains("@ts-expect-error")
        })
    };
    let mut in_statement = false;
    let mut node = site;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "conditional_type" | "internal_module" | "module" | "ambient_declaration" => {
                return true;
            }
            "program" | "statement_block" | "class_body" if !in_statement => {
                in_statement = true;
                if off(node.start_byte(), node.end_byte()) {
                    return true;
                }
            }
            _ => {}
        }
        let mut first = node;
        while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
            first = comment;
        }
        if off(first.start_byte(), node.start_byte()) {
            return true;
        }
        node = parent;
    }
    !in_statement
}

/// An import that a name comes through: the index of the importing file, the
/// module it names and the index of the file that is.
type Hop<'s> = (usize, &'s str, usize);

/// Where a name is declared: the index of the file, the name there and the
/// import it comes through, if any.
type Declared<'s> = (usize, &'s str, Option<Hop<'s>>);

/// The files of the merge, and what was read from those that matter.
struct World<'f, 's> {
    files: &'f [&'f FileAnalysis<'s>],
    /// The merged texts of the files that were not analyzed.
    opaque: &'f [&'f str],
    /// Each file's versions. `None`: one of them is unknown.
    modules: HashMap<usize, Option<[Module<'s>; 4]>>,
}

impl<'s> World<'_, 's> {
    /// Read every version of `file`, once.
    fn read(&mut self, file: usize) {
        if self.modules.contains_key(&file) {
            return;
        }
        let read = |f: &FileAnalysis<'s>, v: usize| {
            let src = f.src[v];
            if src.is_empty() {
                return Some(Module::default()); // No such file.
            }
            if !f.tree_ok(v) {
                return None;
            }
            Some(Module::new(&*f.tree(v)?, src))
        };
        let modules = self.files.get(file).and_then(|f| {
            Some([
                read(f, BASE)?,
                read(f, OURS)?,
                read(f, THEIRS)?,
                read(f, MERGED)?,
            ])
        });
        self.modules.insert(file, modules);
    }

    fn module(&self, file: usize, v: usize) -> Option<&Module<'s>> {
        self.modules.get(&file)?.as_ref()?.get(v)
    }

    /// The module `file` in version `v`, if `name` is the only thing of that
    /// name in it.
    fn sole(&self, file: usize, v: usize, name: &str) -> Option<&Module<'s>> {
        self.module(file, v)
            .filter(|m| m.is_module && m.times_bound(name) == 1)
    }

    /// The lengths of the type of `c` in version `v`.
    fn lengths(&self, c: &Candidate, v: usize) -> Option<Lengths> {
        *self.sole(c.home, v, c.name)?.types.get(c.name)?
    }

    /// The type or function that `name` in version `v` of `file` stands for.
    fn resolve(&self, file: usize, v: usize, name: &Name<'s>) -> Option<Declared<'s>> {
        let module = self.module(file, v)?;
        let (Name::Local(local) | Name::Space(local, _)) = *name;
        if module.times_bound(local) != 1 {
            return None;
        }
        let (source, exported) = match *name {
            Name::Local(name)
                if module.types.contains_key(name) || module.functions.contains_key(name) =>
            {
                return Some((file, name, None));
            }
            Name::Local(name) => *module.imports.get(name)?,
            Name::Space(space, name) => (*module.spaces.get(space)?, name),
        };
        let importer = self.files.get(file)?.path;
        let mut homes = self.files.iter().enumerate().filter(|(_, f)| {
            !f.src[v].is_empty() && resolves_to(importer, source, f.path) == Some(true)
        });
        let (home, _) = homes.next()?;
        if homes.next().is_some() || !self.module(home, v)?.exported.contains(exported) {
            return None;
        }
        Some((home, exported, Some((file, source, home))))
    }

    /// If the type that `u` in version `v` of `file` expects is the one of `c`:
    /// the imports it comes through.
    fn hops(&self, file: usize, v: usize, u: &Use<'s>, c: &Candidate) -> Option<Vec<Hop<'s>>> {
        let (of, first) = match &u.target {
            Target::Type(name) => (self.resolve(file, v, name)?, None),
            Target::Arg {
                callee,
                position,
                passed,
            } => {
                let (home, name, hop) = self.resolve(file, v, callee)?;
                let parameters = self.sole(home, v, name)?.functions.get(name)?;
                if *passed > parameters.len() || augmented(self.files, self.opaque, name) {
                    return None;
                }
                let ty = parameters.get(*position)?.as_ref()?;
                (self.resolve(home, v, ty)?, hop)
            }
        };
        let (home, name, second) = of;
        (home == c.home && name == c.name).then(|| first.into_iter().chain(second).collect())
    }

    /// The uses in version `v` of `file` of the type of `c`, each with its
    /// [`hops`](Self::hops). `None`: the file is unknown.
    fn uses(&self, file: usize, v: usize, c: &Candidate) -> Option<Vec<Resolved<'_, 's>>> {
        let uses = self.module(file, v)?.uses.iter();
        Some(
            uses.filter_map(|u| Some((u, self.hops(file, v, u, c)?)))
                .collect(),
        )
    }

    /// Whether `file` had a use of the type of `c` with a wrong length before
    /// the merge, or that can't be told.
    fn broken(&self, file: usize, c: &Candidate) -> bool {
        [BASE, OURS, THEIRS].into_iter().any(|v| {
            let (Some(uses), Some(lengths)) = (self.uses(file, v, c), self.lengths(c, v)) else {
                return true;
            };
            uses.iter().any(|(u, _)| !lengths.accepts(u.len))
        })
    }

    /// Add the findings for `c`, each with the paths of which none may exist.
    fn report(&mut self, c: &Candidate, found: &mut Vec<(Finding, BTreeSet<String>)>) {
        self.read(c.home);
        let (x, y) = (c.side.version(), c.side.other().version());
        let [Some(base), Some(changed), Some(kept), Some(merged)] =
            [BASE, x, y, MERGED].map(|v| self.lengths(c, v))
        else {
            return;
        };
        if base != kept || changed != merged || !base.loses(merged) {
            return;
        }
        for &file in c.users.iter().chain(&c.callees) {
            self.read(file);
        }
        if self.broken(c.home, c) {
            return;
        }
        for &file in &c.users {
            if self.broken(file, c) {
                continue;
            }
            let (Some(uses), Some(adding), Some(before), Some(after)) = (
                self.uses(file, MERGED, c),
                self.uses(file, y, c),
                self.module(file, BASE),
                self.module(file, y),
            ) else {
                continue;
            };
            let count = |m: &Module, text: &str| m.uses.iter().filter(|u| u.text == text).count();
            let path_of = |file: usize| self.files.get(file).and_then(|f| f.path);
            let mut reported = HashSet::new();
            for (u, hops) in uses {
                if u.silenced
                    || merged.accepts(u.len)
                    || !base.accepts(u.len)
                    || !adding.iter().any(|(a, _)| a.text == u.text)
                    || count(after, u.text) <= count(before, u.text)
                    || !reported.insert(u.text)
                {
                    continue;
                }
                let finding = Finding {
                    path: path_of(file).map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: c.name.to_string(),
                    side: Some(c.side),
                    message: format!(
                        "{} made `{}` a tuple of length {merged} instead of {base}, but {} added {}",
                        c.side.name(),
                        c.name,
                        c.side.other().name(),
                        quoted(u)
                    ),
                };
                let winners = hops.iter().flat_map(|(from, source, to)| {
                    before_index(path_of(*from), source, path_of(*to))
                });
                found.push((finding, winners.collect()));
            }
        }
    }
}

/// A use of the type of a [`Candidate`], with the imports it comes through.
type Resolved<'m, 's> = (&'m Use<'s>, Vec<Hop<'s>>);

/// The code of `u` on one line in backticks, or what it is if that is too long
/// or has a backtick itself.
fn quoted(u: &Use) -> String {
    let text = u.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= MAX_QUOTED && !text.contains('`') {
        return format!("`{text}`");
    }
    let s = if u.len == 1 { "" } else { "s" };
    format!("an array of {} element{s}", u.len)
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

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
        let bytes = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn counts_elements_in_text() {
        #[rustfmt::skip]
        let table = [
            ("type P = [number, number];", Some((2, 2))),
            ("export type P = []", Some((0, 0))),
            ("type P = [\n  number,\n  string,\n]\n", Some((2, 2))),
            ("type P = [[a, b], { c: d, e: f }, (g: h, i: j) => k]", Some((3, 3))),
            ("type P = [Map<a, b>, (x: a) => Map<a, b>, c]", Some((3, 3))),
            ("type P = ['a, ]', \"\\\", b\", `c,`]", Some((3, 3))),
            ("// It's = [a]\ntype /* = [ */ P = [a, // b, c]\n d /* , e */]; // f", Some((2, 2))),
            ("type P = [a: number, b?: number]", Some((1, 2))),
            ("type P = [number, number?, string ? ]", Some((1, 3))),
            ("type P = [{ a?: b }, c]", Some((2, 2))),
            ("type P = [A extends B ? C : D, é, 'ü']", Some((3, 3))),
            ("type P = [a?, b]", None),
            ("type P = [a, ...b[]]", None),
            ("type P = [a, ...rest: b[]]", None),
            ("type P = [a, b][]", None),
            ("type P = [a] | [b]", None),
            ("type P = readonly [a, b]", None),
            ("type P<T = [a]> = [T]", None),
            ("type P = { a: [b] }", None),
            ("type P = [a, b", None),
            ("type P = [a, 'b]", None),
            ("type P = [a, /* b]", None),
            ("type P =", None),
            ("type P", None),
            ("", None),
        ];
        for (text, want) in table {
            let want = want.map(|(min, max)| Lengths { min, max });
            assert_eq!(lengths_in_text(text), want, "{text}");
        }
    }

    #[test]
    fn reads_no_tree_without_both_changes() {
        let p = "export type P = [number, number];\n";
        let p3 = "export type P = [number, number, number];\n";
        let f = "\nexport function f(p: P) {\n  return p;\n}\n";
        let [a, a3] = [p, p3].map(|p| format!("{p}{f}"));
        let (a, a3) = (a.as_str(), a3.as_str());
        let changed = ("a.ts", [a, a3, a, a3]);
        let u0 = "import { P, f } from './a';\nexport const z = 0;\n";
        for line in ["export const p: P = [1, 2];", "export const q = f([1, 2]);"] {
            let u = &format!("{u0}{line}\n");
            let used = ("b.ts", [u0, u0, u, u]);
            let (found, bytes) = run_dropped(&[changed, used]);
            assert_eq!(found, 1, "{line}");
            assert!(bytes > 0, "the counter must see a tree that is read");
            let types = &a.replace("[number, number]", "[string, number]");
            let optional = &a.replace("[number, number]", "[number, number, number?]");
            let body = &a3.replace(p3, p).replace("return p", "return p!");
            let edited = &u.replace("z = 0", "z = 1");
            for (name, files) in [
                ("no type change", [("a.ts", [a; 4]), used]),
                ("only element types", [("a.ts", [a, types, a, types]), used]),
                (
                    "optional element",
                    [("a.ts", [a, optional, a, optional]), used],
                ),
                ("only a body", [("a.ts", [a, body, a, body]), used]),
                ("user unchanged", [changed, ("b.ts", [u; 4])]),
                ("no array", [changed, ("b.ts", ["", "", u0, u0])]),
                (
                    "no mention",
                    [
                        changed,
                        (
                            "b.ts",
                            [
                                "",
                                "",
                                "export const q = [1, 2];\n",
                                "export const q = [1, 2];\n",
                            ],
                        ),
                    ],
                ),
                ("one side did both", [changed, ("b.ts", [u0, u, u0, u])]),
                (
                    "one side edited both",
                    [changed, ("b.ts", [u, edited, u, edited])],
                ),
            ] {
                assert_eq!(run_dropped(&files), (0, 0), "{name}: {line}");
            }
        }
    }
}
