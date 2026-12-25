//! `for (const x of gen())` in TypeScript or JavaScript that one side adds
//! after the other side made the generator `gen` an `async function*` (bead
//! yonk-1lp83.210). Git merges this clean, but an async generator is no
//! iterable: the result does not compile, and in JavaScript it throws or, with
//! `Array.from`, gives an empty array.
//!
//! Reported are a plain `for..of`, a spread in an array (`[...gen()]`),
//! `Array.from(gen())` and a declaration with an array pattern (`const [x] =
//! gen()`), in the file that declares `gen` or in one that imports it by name
//! (`import { gen }`, `import { gen as g }`) or calls it through a namespace
//! import (`import * as a`, `a.gen()`). There is one finding per file, of kind
//! [`FindingKind::ArityMismatch`] as in `async_ecma.rs`.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - `gen` is a top-level `function*` declaration, or a `const` without a type
//!   whose value is a `function*`. It is defined once in every version, sync in
//!   base and on the side that adds the use, and async on the other side and in
//!   the merge ([`generator`]).
//! - The call is itself what is iterated, with only parentheses or `!` around
//!   it ([`broken_use`]). `for await`, `for..in`, `{ ...gen() }`, `gen?.()`,
//!   `Array.fromAsync` and `gen() as T` are not reported, nor is `Array.from`
//!   in a file with an `Array` of its own.
//! - Every mention of the local name in the file with the use is on a short
//!   list of uses that can't give it another meaning ([`is_harmless`]). A
//!   parameter, a pattern, a loop variable, a nested declaration, an overload,
//!   an assignment or a second import silences the file.
//! - A namespace `a` is bound once in the file, by its import, and only used
//!   as `a.b` or in a type ([`is_space_read`]): code it is passed to could
//!   replace `gen`. In a file with such an import, a `gen` that the file binds
//!   itself also silences it.
//! - The import is a relative path that names one file of the merge, no
//!   unchanged file wins over that one, and it exports `gen` by its own name.
//! - The file mocks no module and turns off no type errors (`@ts-ignore` and
//!   the like).
//! - No file of the merge that can't be analyzed mentions the name.
//! - The use is new in its file and over all files, so one that only moved, or
//!   that went from `a.gen()` to `gen()`, is not reported ([`Uses`]).
//!
//! Still missed: generators reached through a default or `require` import,
//! `a?.gen()`, `a["gen"]()`, a namespace that is passed on or stored, barrel
//! files, path aliases, an export under another name, generator methods,
//! `f(...gen())`, `[x] = gen()` without a declaration, a pattern with a type
//! (`const [x]: any = gen()` compiles) or as a parameter with a default,
//! `yield* gen()`, `new Set(gen())`, a result stored in a variable first, and
//! files outside the merge.
//!
//! Cost: which generator changed is read from the text of the entities. A
//! syntax tree is only read once a side made one async and the other side
//! changed a file whose merged text names it.

use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, not_shadowed};
use super::{
    count, def_texts, mentions, node_field, plain_string, unwrapped, uses_ts, FileAnalysis,
    Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED,
};
use std::collections::BTreeSet;
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut found = Vec::new();
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in candidates(files, f, side) {
                if !opaque.iter().any(|text| mentions(text, name)) {
                    Target { files, home, name }.check(side, &mut found);
                }
            }
        }
    }
    if !found.is_empty() {
        out.extend(not_shadowed(files, repo, found));
    }
}

/// The generators of `f` that `side` made async while the other side changed a
/// file that names them in the merge, judged by the texts alone.
fn candidates<'f>(files: &[FileAnalysis], f: &'f FileAnalysis, side: MergeSide) -> Vec<&'f str> {
    let (x, y) = (side.version(), side.other().version());
    if !uses_ts(f.lang)
        || f.src[x] == f.src[BASE]
        || !f.src[x].contains("async")
        || !f.src[MERGED].contains("async")
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return Vec::new();
    }
    let may_use = |name: &str| {
        files.iter().any(|g| {
            uses_ts(g.lang)
                && g.src[y] != g.src[BASE]
                && g.src[MERGED] != g.src[x]
                && mentions(g.src[MERGED], name)
        })
    };
    f.entities[x]
        .iter()
        .filter(|e| f.src[x].get(e.span.clone()).and_then(generator_head) == Some(true))
        .map(|e| e.name.as_str())
        .filter(|name| {
            let is_async = |v: usize| match def_texts(f, v, name)[..] {
                [text] => generator_head(text),
                _ => None,
            };
            name.chars().all(is_ident_char)
                && f.defs.iter().all(|defs| count(defs, name) == 1)
                && is_async(BASE) == Some(false)
                && is_async(y) == Some(false)
                && is_async(MERGED) == Some(true)
                && may_use(name)
        })
        .collect()
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// `text` without the whitespace and comments it starts with; `None` if one
/// doesn't end.
fn skip_comments(text: &str) -> Option<&str> {
    let mut rest = text.trim_start();
    loop {
        rest = if let Some(line) = rest.strip_prefix("//") {
            line.split_once('\n').map_or("", |(_, r)| r)
        } else if let Some(block) = rest.strip_prefix("/*") {
            block.split_once("*/")?.1
        } else {
            return Some(rest);
        }
        .trim_start();
    }
}

/// The word `text` starts with, which may be empty, and what follows it and
/// any comments.
fn word(text: &str) -> Option<(&str, &str)> {
    let end = text.find(|c| !is_ident_char(c)).unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    Some((word, skip_comments(rest)?))
}

/// Whether the generator whose source is `text` is async: `function* gen` or
/// `const gen = function*`, exported or not. `None` for anything else.
fn generator_head(text: &str) -> Option<bool> {
    let (mut first, mut rest) = word(skip_comments(text)?)?;
    if first == "export" {
        (first, rest) = word(rest)?;
    }
    let is_const = first == "const";
    if is_const {
        let (name, after) = word(rest)?;
        if name.is_empty() {
            return None;
        }
        (first, rest) = word(skip_comments(after.strip_prefix('=')?)?)?;
    }
    let is_async = first == "async";
    if is_async {
        (first, rest) = word(rest)?;
    }
    if first != "function" {
        return None;
    }
    let after = skip_comments(rest.strip_prefix('*')?)?;
    (is_const || after.starts_with(is_ident_char)).then_some(is_async)
}

/// Whether the top-level generator `name` is async; `None` unless there is
/// exactly one.
fn generator(tree: &Tree, src: &str, name: &str) -> Option<bool> {
    let mut found = None;
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let declaration = match statement.kind() {
            "export_statement" if has_child(statement, "default") => None,
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(declaration) = declaration else {
            continue;
        };
        let function = match declaration.kind() {
            "generator_function_declaration" => {
                (node_field(declaration, "name", src) == Some(name)).then_some(declaration)
            }
            "lexical_declaration" if node_field(declaration, "kind", src) == Some("const") => {
                let mut c = declaration.walk();
                let value = declaration
                    .named_children(&mut c)
                    .find(|d| {
                        d.kind() == "variable_declarator"
                            && node_field(*d, "name", src) == Some(name)
                            && d.child_by_field_name("type").is_none()
                    })
                    .and_then(|d| d.child_by_field_name("value"));
                value.filter(|f| f.kind() == "generator_function")
            }
            _ => None,
        };
        if let Some(function) = function {
            if found.replace(has_child(function, "async")).is_some() {
                return None;
            }
        }
    }
    found
}

/// The uses in one version of a file that an async generator breaks.
struct Uses<'a> {
    /// Those of the generator itself.
    broken: usize,
    /// Those of anything that may be the same function under its own name:
    /// also what is imported from another module, and any `x.gen()`.
    any: usize,
    /// How many of `broken` are array patterns.
    patterns: usize,
    /// The modules through which the file imports the generator.
    sources: Vec<&'a str>,
}

impl Uses<'_> {
    fn none() -> Self {
        Uses {
            broken: 0,
            any: 0,
            patterns: 0,
            sources: Vec::new(),
        }
    }

    /// How many uses there are here and not in `old`.
    fn more_than(&self, old: &Uses) -> usize {
        let broken = self.broken.saturating_sub(old.broken);
        broken.min(self.any.saturating_sub(old.any))
    }
}

/// Generator `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
}

impl<'a> Target<'_, 'a> {
    /// Add a finding for each file with a use that the other side added, if
    /// `side` made the generator async. Each comes with the paths that would
    /// refute it (see [`not_shadowed`]).
    fn check(&self, side: MergeSide, out: &mut Vec<(Finding, BTreeSet<String>)>) -> Option<()> {
        let (x, y) = (side.version(), side.other().version());
        let f = self.files.get(self.home)?;
        for (v, is_async) in [(BASE, false), (y, false), (x, true), (MERGED, true)] {
            if generator(&*f.tree(v)?, f.src[v], self.name)? != is_async {
                return None;
            }
        }
        let exported = |v: usize| Some(exports(&*f.tree(v)?, f.src[v], self.name));
        let importable = exported(y)? && exported(MERGED)?;
        // Over all files, so that a use which only moved is not a new one.
        let (mut before, mut after) = (Uses::none(), Uses::none());
        let mut found = Vec::new();
        for (i, g) in self.files.iter().enumerate() {
            if (i != self.home && !importable) || g.src[x] == g.src[MERGED] {
                continue;
            }
            // Without this count, a use that moved out of the file looks new.
            let old = self.uses(i, x)?;
            before.broken += old.broken;
            before.any += old.any;
            let Some(merged) = self.uses(i, MERGED) else {
                continue;
            };
            after.broken += merged.broken;
            after.any += merged.any;
            let added = merged.more_than(&old);
            if added == 0 {
                continue;
            }
            if let (Some(using), Some(base)) = (self.uses(i, y), self.uses(i, BASE)) {
                if using.more_than(&base) > 0 {
                    let winners = merged
                        .sources
                        .iter()
                        .flat_map(|source| before_index(g.path, source, f.path))
                        .collect();
                    let pattern = merged.patterns > old.patterns;
                    found.push((self.finding(g.path, side, added, pattern), winners));
                }
            }
        }
        if after.more_than(&before) > 0 {
            out.append(&mut found);
        }
        Some(())
    }

    /// The finding for `count` new uses, `pattern` if array patterns are among
    /// them.
    fn finding(&self, path: Option<&str>, side: MergeSide, count: usize, pattern: bool) -> Finding {
        let name = self.name;
        let forms = if pattern {
            "`for..of`, spread, `Array.from` or array pattern"
        } else {
            "`for..of`, spread or `Array.from`"
        };
        Finding {
            path: path.map(str::to_string),
            kind: FindingKind::ArityMismatch,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} made `{name}` an `async function*`, but {} added {count} {forms} of \
                 `{name}()` without `for await`",
                side.name(),
                side.other().name(),
            ),
        }
    }

    /// The uses in version `v` of file `i`; `None` if it can't be judged.
    fn uses(&self, i: usize, v: usize) -> Option<Uses<'a>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if !uses_ts(f.lang) || !mentions(src, self.name) {
            return Some(Uses::none());
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        // What the generator is called here, and what others of its name are.
        let (mut own, mut others, mut sources) = (Vec::new(), Vec::new(), Vec::new());
        if i == self.home {
            own.push(self.name);
        }
        for (local, source) in imports(tree, src, self.name) {
            if self.is_home(f.path, source) {
                own.push(local);
                sources.push(source);
            } else {
                others.push(local);
            }
        }
        let mut locals = Vec::new();
        for (local, source) in spaces(tree, src) {
            // `x.gen()` counts in `any` whatever `x` is.
            if self.is_home(f.path, source) {
                locals.push(local);
                sources.push(source);
            }
        }
        if !(own.is_empty() && locals.is_empty()) && (has_mock(src) || is_silenced(src)) {
            return None;
        }
        let names = Names {
            name: self.name,
            own: &own,
            others: &others,
            spaces: &locals,
            home: i == self.home,
        };
        let counts = names.count(tree, src)?;
        Some(Uses { sources, ..counts })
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

/// What a file calls the generator.
struct Names<'n> {
    /// Its own name, by which `x.gen()` may be the same function.
    name: &'n str,
    /// The local names that are certainly the generator.
    own: &'n [&'n str],
    /// The local names of imports of `name` from other modules.
    others: &'n [&'n str],
    /// The local names of namespace imports of the file that declares it.
    spaces: &'n [&'n str],
    /// Whether the file declares it.
    home: bool,
}

impl Names<'_> {
    /// The uses, without `sources`; `None` if one of the names may mean
    /// something else somewhere in the file. Iterative: deep trees must not
    /// overflow the stack.
    fn count<'a>(&self, tree: &Tree, src: &str) -> Option<Uses<'a>> {
        // Those of `Array.from` apart, in case `Array` is not the global one.
        let (mut plain, mut from) = ([0, 0], [0, 0]);
        let mut patterns = 0;
        let mut own_array = false;
        let mut bound: Vec<&str> = Vec::new();
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            if let Some(name) = name_of(node, src) {
                own_array |= name == "Array" && !is_harmless(node);
                let is_own = self.own.contains(&name);
                let is_space = self.spaces.contains(&name);
                if is_own || is_space {
                    if self.is_binding(node) {
                        if bound.contains(&name) {
                            return None;
                        }
                        bound.push(name);
                    } else if (is_own && !is_harmless(node)) || (is_space && !is_space_read(node)) {
                        return None;
                    }
                } else if !self.spaces.is_empty()
                    && name == self.name
                    && !self.is_binding(node)
                    && !is_harmless(node)
                {
                    return None;
                }
            } else if node.kind() == "call_expression" {
                if let Some([own, any]) = self.called(node, src) {
                    let counts = match broken_use(node, src) {
                        Some(Iteration::Syntax) => Some(&mut plain),
                        Some(Iteration::Pattern) => {
                            patterns += usize::from(own);
                            Some(&mut plain)
                        }
                        Some(Iteration::ArrayFrom) => Some(&mut from),
                        None => None,
                    };
                    if let Some(counts) = counts {
                        counts[0] += usize::from(own);
                        counts[1] += usize::from(any);
                    }
                }
            }
            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    if own_array {
                        from = [0, 0];
                    }
                    return Some(Uses {
                        broken: plain[0] + from[0],
                        any: plain[1] + from[1],
                        patterns,
                        sources: Vec::new(),
                    });
                }
            }
        }
    }

    /// Whether `call` calls the generator, and whether it calls something that
    /// may be it.
    fn called(&self, call: Node, src: &str) -> Option<[bool; 2]> {
        let callee = unwrapped(call.child_by_field_name("function")?);
        match callee.kind() {
            "identifier" => {
                let local = src.get(callee.byte_range())?;
                let own = self.own.contains(&local);
                Some([own, own || self.others.contains(&local)])
            }
            "member_expression" => {
                let any = node_field(callee, "property", src) == Some(self.name);
                let object = unwrapped(callee.child_by_field_name("object")?);
                let own = any
                    && object.kind() == "identifier"
                    && self.spaces.contains(&src.get(object.byte_range())?)
                    && !is_optional(callee);
                Some([own, any])
            }
            _ => None,
        }
    }

    /// Whether `node`, one of the generator's names, is where the file gets it
    /// from: an import, or the declaration [`generator`] found.
    fn is_binding(&self, node: Node) -> bool {
        let Some(parent) = node.parent() else {
            return false;
        };
        match parent.kind() {
            "import_clause" | "namespace_import" => true,
            "import_specifier" => is_import_local(parent, node),
            "generator_function_declaration" | "variable_declarator" => {
                self.home && is_field(parent, "name", node) && is_top_level(parent)
            }
            _ => false,
        }
    }
}

/// What iterates the result of a call.
enum Iteration {
    /// `for..of` or a spread in an array.
    Syntax,
    /// The value of a declared array pattern without a type.
    Pattern,
    ArrayFrom,
}

/// How the result of `call` itself is iterated as a sync iterable; `None` if it
/// is not, or not surely.
fn broken_use(call: Node, src: &str) -> Option<Iteration> {
    if is_optional(call) || call.child_by_field_name("arguments")?.kind() != "arguments" {
        return None;
    }
    let (value, parent) = outermost(call);
    let parent = parent?;
    match parent.kind() {
        "for_in_statement" => (is_field(parent, "right", value)
            && node_field(parent, "operator", src) == Some("of")
            && !has_child(parent, "await"))
        .then_some(Iteration::Syntax),
        "spread_element" => (parent.parent()?.kind() == "array").then_some(Iteration::Syntax),
        "variable_declarator" => (is_field(parent, "value", value)
            && parent.child_by_field_name("name")?.kind() == "array_pattern"
            && parent.child_by_field_name("type").is_none())
        .then_some(Iteration::Pattern),
        "arguments" => {
            let mut c = parent.walk();
            let first = parent
                .named_children(&mut c)
                .find(|n| n.kind() != "comment")?;
            let outer = parent.parent().filter(|o| o.kind() == "call_expression")?;
            let callee = outer.child_by_field_name("function")?;
            (first.id() == value.id()
                && !is_optional(outer)
                && callee.kind() == "member_expression"
                && !is_optional(callee)
                && node_field(callee, "object", src) == Some("Array")
                && node_field(callee, "property", src) == Some("from"))
            .then_some(Iteration::ArrayFrom)
        }
        _ => None,
    }
}

/// The text of `node` if it is a name for a value, or the name of a class,
/// which TypeScript's grammar makes a type.
fn name_of<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let is_name = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => node.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "class_declaration" | "abstract_class_declaration" | "class"
            ) && is_field(p, "name", node)
        }),
        _ => false,
    };
    is_name.then(|| src.get(node.byte_range())).flatten()
}

/// Whether the mention `node` of a name surely only reads it.
fn is_harmless(node: Node) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true, // `{ gen }`
        "identifier" => {}
        _ => return false,
    }
    let (value, parent) = outermost(node);
    let Some(parent) = parent else {
        return false;
    };
    match parent.kind() {
        "variable_declarator" | "required_parameter" | "optional_parameter" => {
            is_field(parent, "value", value)
        }
        "assignment_expression" | "for_in_statement" => is_field(parent, "right", value),
        "arrow_function" => is_field(parent, "body", value),
        // `{ gen as g }` binds only `g`.
        "import_specifier" => !is_import_local(parent, node),
        "call_expression"
        | "new_expression"
        | "export_specifier"
        | "export_statement"
        | "arguments"
        | "array"
        | "pair"
        | "return_statement"
        | "expression_statement"
        | "member_expression"
        | "subscript_expression"
        | "binary_expression"
        | "unary_expression"
        | "ternary_expression"
        | "spread_element"
        | "template_substitution"
        | "as_expression"
        | "satisfies_expression"
        | "type_query" => true,
        _ => false,
    }
}

/// Whether the mention `node` of a namespace surely leaves its members alone:
/// it reads one, or is part of a type. Stricter than [`is_harmless`], as in
/// `stub(a, "gen")` the callee can replace the function.
fn is_space_read(node: Node) -> bool {
    let (value, parent) = outermost(node);
    let Some(parent) = parent else {
        return false;
    };
    match parent.kind() {
        "nested_type_identifier" | "type_query" => true,
        "member_expression" => {
            let (member, around) = outermost(parent);
            is_field(parent, "object", value)
                && !around.is_some_and(|p| {
                    matches!(
                        p.kind(),
                        "assignment_expression" | "augmented_assignment_expression"
                    ) && is_field(p, "left", member)
                })
        }
        _ => false,
    }
}

/// Whether `node` is the local name that the import `specifier` binds.
fn is_import_local(specifier: Node, node: Node) -> bool {
    is_field(specifier, "alias", node) || specifier.child_by_field_name("alias").is_none()
}

/// Whether the declaration or declarator `node` is a statement of the module,
/// exported or not.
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

/// `node` with the parentheses and `!` around it, and the parent of that.
fn outermost(mut node: Node) -> (Node, Option<Node>) {
    loop {
        match node.parent() {
            Some(p) if matches!(p.kind(), "parenthesized_expression" | "non_null_expression") => {
                node = p;
            }
            parent => return (node, parent),
        }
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

fn is_optional(node: Node) -> bool {
    has_child(node, "?.") || has_child(node, "optional_chain")
}

/// Whether a file mocks modules, so that an import may be a stand-in.
fn has_mock(src: &str) -> bool {
    [".mock", ".doMock", "mockModule", "mock.module"]
        .iter()
        .any(|m| src.contains(m))
}

/// Whether a file turns off type errors.
fn is_silenced(src: &str) -> bool {
    ["@ts-nocheck", "@ts-ignore", "@ts-expect-error"]
        .iter()
        .any(|s| src.contains(s))
}

/// Whether the module exports its own generator `name` under that name.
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
                    "generator_function_declaration" => {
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

/// The local names that a file's `import { name }` and `import { name as
/// local }` bind to a value, each with its module.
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

/// The local names that a file's `import * as local` bind to a module's values,
/// each with its module.
fn spaces<'a>(tree: &Tree, src: &'a str) -> Vec<(&'a str, &'a str)> {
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
        let local = child(statement, "import_clause")
            .and_then(|clause| child(clause, "namespace_import"))
            .and_then(|space| child(space, "identifier"))
            .and_then(|local| src.get(local.byte_range()));
        out.extend(local.map(|l| (l, source)));
    }
    out
}

/// The first child of `node` of this kind.
fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut c = node.walk();
    let found = node.children(&mut c).find(|n| n.kind() == kind);
    found
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::{generator_head, run};

    #[test]
    fn reads_the_head_of_a_generator() {
        for (text, want) in [
            ("function* gen() {}", Some(false)),
            ("function *gen() {}", Some(false)),
            ("async function* gen() {}", Some(true)),
            ("export function* gen<T>() {}", Some(false)),
            ("export async function* gen() {}", Some(true)),
            ("export async function*gen() {}", Some(true)),
            (
                "// async\n/* async */ export function* gen() {}",
                Some(false),
            ),
            (
                "export /* a */ async /* b */ function /* c */ * gen() {}",
                Some(true),
            ),
            ("const gen = function* () {}", Some(false)),
            ("const gen = async function* () {}", Some(true)),
            ("export const gen = async function* inner() {}", Some(true)),
            ("function gen() {}", None),
            ("async function gen() {}", None),
            ("export default function* gen() {}", None),
            ("export default async function* () {}", None),
            ("function* () {}", None),
            ("declare function gen(): void", None),
            ("const gen: G = async function* () {}", None),
            ("let gen = async function* () {}", None),
            ("const gen = async () => {}", None),
            ("const gen = wrap(async function* () {})", None),
            ("const { gen } = async function* () {}", None),
            ("class A { async *gen() {} }", None),
            ("asyncfunction* gen() {}", None),
            ("/* no end", None),
            ("export", None),
            ("const", None),
            ("", None),
        ] {
            assert_eq!(generator_head(text), want, "{text}");
        }
    }

    const USE: &str = "import { gen } from \"./a\";\nexport const l = [...gen()];\n";

    const SPACE: &str = "import * as a from \"./a\";\nexport const l = [...a.gen()];\n";
    const PATTERN: &str = "import { gen } from \"./a\";\nexport const [l] = gen();\n";

    /// The findings of a merge in which theirs edits `a.ts` from `base` to
    /// `theirs` and ours adds `b.ts`, and how many parses they took.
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
    fn it_parses_nothing_unless_a_generator_was_made_async() {
        let sync = "export function* gen() { yield 1 }\n";
        let made = "export async function* gen() { yield 1 }\n";
        let plain = "export function gen() { return [1] }\n";
        let beside = format!("{sync}export async function* other() {{ yield 1 }}\n");
        for (name, base, theirs, user) in [
            ("a body", sync, sync.replace('1', "2"), USE),
            ("async before", made, made.replace('1', "2"), USE),
            ("a plain function", plain, made.to_string(), USE),
            ("a new generator", "", made.to_string(), USE),
            ("another one", sync, beside, USE),
            (
                "a comment",
                sync,
                sync.replace("yield", "/* async function* gen */ yield"),
                USE,
            ),
            (
                "a body, for a namespace",
                sync,
                sync.replace('1', "2"),
                SPACE,
            ),
            (
                "a body, for a pattern",
                sync,
                sync.replace('1', "2"),
                PATTERN,
            ),
            (
                "no file that could add a use",
                sync,
                made.to_string(),
                "export const l = [...generate()];\n",
            ),
        ] {
            assert_eq!(check(base, &theirs, user), (0, 0), "{name}");
        }
        for user in [USE, SPACE, PATTERN] {
            let (found, parses) = check(sync, made, user);
            assert_eq!(found, 1, "{user}");
            assert!(parses > 0, "the count above would miss a parse");
        }
    }
}
