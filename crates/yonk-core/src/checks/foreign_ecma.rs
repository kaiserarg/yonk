//! The uses of a deleted top-level name in a TypeScript or JavaScript file
//! that are proven to be of something else (bead yonk-1lp83.36): a member
//! (`a.slug`, a key, a type's or class's member, a JSX attribute), a label, or
//! a name the file binds itself (a parameter, a local, an import's alias).
//!
//! [`super::MemberFilter`] takes these off the counts of a deleted definition,
//! so a wrong one hides a real break. Every form not listed here is therefore
//! a use, unlike in [`super::locals_ecma`], where an unknown form binds.
//!
//! A member of a module is a use: `ns.slug` with `import * as ns`,
//! `require('./def').slug`, `const { slug } = await import('./def')`, a key of
//! the object a `vi.mock` factory returns. Which names hold a module is a
//! guess on the safe side, by name in the whole file ([`Modules`]).
//!
//! Limits: a module that gets to a name in another way is not seen: through a
//! property (`this.def = await import('./def')`), a function's result, or a
//! barrel file the merge did not change (`export * as form from './form'`).

use super::{keys_ecma, node_field, plain_string, uses_ts, walk, FileAnalysis, BASE, OURS, THEIRS};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// How far to look through nested code for one name. What is further away is
/// unknown, so the name counts as a use; without a limit a long `a.b.c...`
/// would take quadratic time.
const MAX_STEPS: usize = 256;

/// Text that loads a module, or gives a test the real one.
const LOADERS: [&str; 7] = [
    "import(",
    "require(",
    "requireActual",
    "requireMock",
    "importActual",
    "importMock",
    "importOriginal",
];

/// The functions that give a test another module, by the last name.
const MOCKS: [&str; 5] = [
    "mock",
    "doMock",
    "setMock",
    "mockModule",
    "unstable_mockModule",
];

/// How many uses of `name` in version `v` of `f` are proven not to be of a
/// top-level definition; `None` without a tree.
pub(super) fn foreign_uses(
    files: &[FileAnalysis],
    f: &FileAnalysis,
    v: usize,
    name: &str,
) -> Option<usize> {
    let src = f.src[v];
    if !src.contains(name) {
        return Some(0);
    }
    let tree = f.tree(v)?;
    let modules = Modules::new(files, f, v, &tree, name);
    Some(count(&tree, src, name, &modules))
}

/// The names of one file that may hold a module, wherever they are bound.
struct Modules<'t> {
    src: &'t str,
    names: HashSet<&'t str>,
    /// The offsets of [`LOADERS`] in the text, sorted.
    loaders: Vec<usize>,
}

/// What [`Modules::new`] collects on its walk.
#[derive(Default)]
struct Found<'t> {
    /// Names that hold a module.
    modules: Vec<&'t str>,
    /// Names bound to something read off another name, by that name.
    from: HashMap<&'t str, Vec<&'t str>>,
    /// Imports by name: the local name and the imported one.
    named: Vec<(&'t str, &'t str)>,
}

impl<'t> Modules<'t> {
    fn new(
        files: &[FileAnalysis],
        f: &FileAnalysis<'t>,
        v: usize,
        tree: &Tree,
        name: &str,
    ) -> Self {
        let src: &'t str = f.src[v];
        let mut loaders: Vec<usize> = LOADERS
            .iter()
            .flat_map(|l| src.match_indices(l).map(|(at, _)| at))
            .collect();
        loaders.sort_unstable();
        let mut out = Modules {
            src,
            names: HashSet::new(),
            loaders,
        };
        // Whether the import `source` names a file that defines the name.
        let defines = |source: &str| {
            files.iter().any(|d| {
                uses_ts(d.lang)
                    && [BASE, OURS, THEIRS]
                        .iter()
                        .any(|&v| d.simple[v].contains(name))
                    && keys_ecma::resolves_to(f.path, source, d.path) == Some(true)
            })
        };
        let mut found = Found::default();
        walk(tree, |node| match node.kind() {
            "import_statement" => out.import(node, &defines, &mut found),
            // `import x = a.b`
            "import_alias" => {
                if let (Some(local), Some(value)) = (node.named_child(0), node.named_child(1)) {
                    out.bind(local, &[value], &mut found);
                }
            }
            "variable_declarator" => out.bind_field(node, "name", &mut found),
            "required_parameter" | "optional_parameter" => {
                out.bind_field(node, "pattern", &mut found);
            }
            "assignment_expression"
            | "assignment_pattern"
            | "object_assignment_pattern"
            | "for_in_statement" => out.bind_field(node, "left", &mut found),
            // `import('./def').then((m) => ..)`
            "call_expression" => {
                let Some(source) = out.callback_source(node) else {
                    return;
                };
                let Some(arguments) = node.child_by_field_name("arguments") else {
                    return;
                };
                let mut c = arguments.walk();
                for callback in arguments.named_children(&mut c) {
                    for field in ["parameter", "parameters"] {
                        if let Some(p) = callback.child_by_field_name(field) {
                            out.bind(p, &[source], &mut found);
                        }
                    }
                }
            }
            _ => {}
        });
        if !found.named.is_empty() {
            // `export * as form from './form'` in a barrel file.
            let barrels: HashSet<&str> = files
                .iter()
                .filter(|d| uses_ts(d.lang))
                .flat_map(|d| d.src[v].split("* as ").skip(1))
                .filter_map(|rest| {
                    rest.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                        .next()
                })
                .collect();
            let named = found.named.iter().filter(|(_, n)| barrels.contains(n));
            found.modules.extend(named.map(|(local, _)| *local));
        }
        while let Some(module) = found.modules.pop() {
            if out.names.insert(module) {
                found
                    .modules
                    .extend(found.from.remove(module).into_iter().flatten());
            }
        }
        out
    }

    fn text(&self, node: Node) -> Option<&'t str> {
        self.src.get(node.byte_range())
    }

    fn import(&self, statement: Node, defines: &dyn Fn(&str) -> bool, found: &mut Found<'t>) {
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, self.src));
        let default = |local: Option<&'t str>, found: &mut Found<'t>| {
            if source.is_some_and(defines) {
                found.modules.extend(local);
            }
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let required = clause.kind() == "import_require_clause";
            if !required && clause.kind() != "import_clause" {
                continue;
            }
            let mut c = clause.walk();
            for part in clause.named_children(&mut c) {
                match part.kind() {
                    // `import ns = require('./def')`
                    "identifier" if required => found.modules.extend(self.text(part)),
                    "identifier" => default(self.text(part), found),
                    "namespace_import" => {
                        found
                            .modules
                            .extend(operand(part).and_then(|n| self.text(n)));
                    }
                    "named_imports" => {
                        let mut c = part.walk();
                        for spec in part.named_children(&mut c) {
                            let Some(name) = node_field(spec, "name", self.src) else {
                                continue;
                            };
                            let local = node_field(spec, "alias", self.src).unwrap_or(name);
                            if name == "default" {
                                default(Some(local), found);
                            } else {
                                found.named.push((local, name));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Bind the pattern in `field` of `node` to what `node` gives it.
    fn bind_field(&self, node: Node, field: &str, found: &mut Found<'t>) {
        if let Some(pattern) = node.child_by_field_name(field) {
            self.bind(pattern, &sources(node), found);
        }
    }

    /// Bind the names of `pattern` to a value or type of `sources`.
    fn bind(&self, pattern: Node, sources: &[Node], found: &mut Found<'t>) {
        let mut roots = Vec::new();
        let mut module = false;
        for &source in sources {
            module |= self.loads(source.byte_range()) || !self.roots(source, &mut roots);
        }
        if !module && roots.is_empty() {
            return;
        }
        let mut stack = vec![pattern];
        while let Some(p) = stack.pop() {
            match p.kind() {
                "identifier" | "shorthand_property_identifier_pattern" => {
                    let Some(name) = self.text(p) else {
                        continue;
                    };
                    if module {
                        found.modules.push(name);
                    } else {
                        for root in &roots {
                            found.from.entry(root).or_default().push(name);
                        }
                    }
                }
                "required_parameter" | "optional_parameter" => {
                    stack.extend(p.child_by_field_name("pattern"));
                }
                "assignment_pattern" | "object_assignment_pattern" => {
                    stack.extend(p.child_by_field_name("left"));
                }
                "pair_pattern" => stack.extend(p.child_by_field_name("value")),
                "array_pattern" | "object_pattern" | "rest_pattern" | "formal_parameters" => {
                    let mut c = p.walk();
                    stack.extend(p.named_children(&mut c));
                }
                _ => {}
            }
        }
    }

    /// Whether the text of `range` loads a module.
    fn loads(&self, range: Range<usize>) -> bool {
        let first = self.loaders.partition_point(|&at| at < range.start);
        self.loaders.get(first).is_some_and(|&at| at < range.end)
    }

    /// Add the names the value or type `node` may be or be read off: `a` for
    /// `(await a).b!`. False if there may be more.
    fn roots(&self, node: Node, out: &mut Vec<&'t str>) -> bool {
        let mut stack = vec![node];
        for _ in 0..MAX_STEPS {
            let Some(node) = stack.pop() else {
                return true;
            };
            match node.kind() {
                "identifier" => out.extend(self.text(node)),
                "member_expression" | "subscript_expression" | "nested_identifier" => {
                    stack.extend(node.child_by_field_name("object"));
                }
                "nested_type_identifier" => stack.extend(node.child_by_field_name("module")),
                "parenthesized_expression"
                | "await_expression"
                | "non_null_expression"
                | "as_expression"
                | "satisfies_expression"
                | "spread_element"
                | "type_annotation"
                | "type_query" => stack.extend(operand(node)),
                // `<T>a`
                "type_assertion" => stack.extend(node.named_child(1)),
                "ternary_expression" => {
                    stack.extend(node.child_by_field_name("consequence"));
                    stack.extend(node.child_by_field_name("alternative"));
                }
                "binary_expression" => {
                    stack.extend(node.child_by_field_name("left"));
                    stack.extend(node.child_by_field_name("right"));
                }
                "assignment_expression" => stack.extend(node.child_by_field_name("right")),
                // `{ ...ns }`
                "object" => {
                    let mut c = node.walk();
                    let parts = node.named_children(&mut c);
                    stack.extend(parts.filter(|p| p.kind() == "spread_element"));
                }
                // `vi.mocked(ns)`; not the callee, as in `React.useContext(C)`.
                "call_expression" => {
                    if let Some(arguments) = node.child_by_field_name("arguments") {
                        let mut c = arguments.walk();
                        let parts = arguments.named_children(&mut c);
                        stack.extend(parts.filter(|p| p.kind() == "identifier"));
                    }
                }
                _ => {}
            }
        }
        stack.is_empty()
    }

    /// Whether the value or type `node` may be a module, or part of one.
    fn may_be(&self, node: Node) -> bool {
        let mut roots = Vec::new();
        self.loads(node.byte_range())
            || !self.roots(node, &mut roots)
            || roots.iter().any(|r| self.names.contains(r))
    }

    /// Whether `name` read off `object` may be an export or a global.
    fn exports(&self, object: Node) -> bool {
        matches!(
            self.text(object),
            Some("exports" | "module.exports" | "globalThis" | "window" | "global")
        ) || self.may_be(object)
    }

    /// What the callbacks of the call `node` are given, if that can be a
    /// module: the callee when it loads one, `p` in `p.then(..)`.
    fn callback_source<'n>(&self, node: Node<'n>) -> Option<Node<'n>> {
        let callee = node.child_by_field_name("function")?;
        if self.loads(callee.byte_range()) {
            return Some(callee);
        }
        (callee.kind() == "member_expression"
            && node_field(callee, "property", self.src) == Some("then"))
        .then(|| callee.child_by_field_name("object"))?
    }
}

/// What the declaration, parameter, assignment or loop `node` gives its
/// pattern: a value, and a type that may be `typeof ns`.
fn sources(node: Node) -> Vec<Node> {
    ["value", "right", "type"]
        .into_iter()
        .filter_map(|f| node.child_by_field_name(f))
        .collect()
}

/// The first named child that is no comment.
fn operand(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let found = node.named_children(&mut c).find(|n| n.kind() != "comment");
    found
}

/// A node on the way down from the root, and its field in its parent.
#[derive(Clone, Copy)]
struct Step<'t> {
    node: Node<'t>,
    field: Option<&'static str>,
}

/// What a value or a type of the name is looked up in: TypeScript keeps the
/// two apart, so in `f(Slug: Slug)` the type is not the parameter.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Space {
    Value,
    Type,
    Both,
}

/// What an occurrence of the name is.
enum Role {
    /// It may be the deleted definition.
    Use,
    /// It is something else.
    Foreign,
    /// It binds the name in this range, so it and the reads there are foreign.
    Binds(Range<usize>, Space),
    /// A use unless the file binds the name around it.
    Reads(Space),
}

/// How many occurrences of `name` in `tree` are proven foreign.
fn count(tree: &Tree, src: &str, name: &str, modules: &Modules) -> usize {
    let mut foreign = 0;
    let mut bound: [Vec<Range<usize>>; 2] = Default::default();
    let mut reads: [Vec<usize>; 2] = Default::default();
    // The node the cursor is on, after its ancestors. Kept here because
    // `Node::parent` searches from the root.
    let mut path: Vec<Step> = Vec::new();
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        path.push(Step {
            node,
            field: cursor.field_name(),
        });
        let named = matches!(
            node.kind(),
            "identifier"
                | "property_identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        ) && src.get(node.byte_range()) == Some(name);
        if named {
            match role(&path, src, modules) {
                Role::Use => {}
                Role::Foreign => foreign += 1,
                Role::Binds(range, space) => {
                    foreign += 1;
                    if space != Space::Type {
                        bound[0].push(range.clone());
                    }
                    if space != Space::Value {
                        bound[1].push(range);
                    }
                }
                Role::Reads(space) => {
                    reads[usize::from(space == Space::Type)].push(node.start_byte());
                }
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            path.pop();
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    for (scopes, reads) in bound.iter_mut().zip(&reads) {
        foreign += covered(scopes, reads);
    }
    foreign
}

/// How many of `reads` are in one of `scopes`, which are sorted and joined
/// first: a minified file has many of both.
fn covered(scopes: &mut Vec<Range<usize>>, reads: &[usize]) -> usize {
    scopes.sort_unstable_by_key(|s| s.start);
    scopes.dedup_by(|next, last| {
        let overlap = next.start <= last.end;
        if overlap {
            last.end = last.end.max(next.end);
        }
        overlap
    });
    let inside = |at: usize| {
        let after = scopes.partition_point(|s| s.start <= at);
        scopes[..after].last().is_some_and(|s| at < s.end)
    };
    reads.iter().filter(|&&at| inside(at)).count()
}

/// The [`Role`] of the last node of `path`.
fn role(path: &[Step], src: &str, modules: &Modules) -> Role {
    let Some((step, up)) = path.split_last() else {
        return Role::Use;
    };
    let Some((parent, rest)) = up.split_last() else {
        return Role::Use;
    };
    let kind = step.node.kind();
    if let Some(role) = pattern_role(path, modules) {
        return role;
    }
    let parent = parent.node;
    match (parent.kind(), step.field) {
        ("member_expression" | "nested_identifier", Some("property")) => {
            member(parent.child_by_field_name("object"), modules)
        }
        ("nested_type_identifier", Some("name")) => {
            member(parent.child_by_field_name("module"), modules)
        }
        // The first name of `a.b` in a type or in `import x = a.b`, which
        // no variable or parameter can be.
        ("nested_identifier", Some("object")) | ("nested_type_identifier", Some("module")) => {
            Role::Reads(Space::Type)
        }
        ("pair", Some("key")) | ("method_definition", Some("name"))
            if kind == "property_identifier" =>
        {
            if in_mocked_module(rest, src) {
                Role::Use
            } else {
                Role::Foreign
            }
        }
        (
            "public_field_definition"
            | "property_signature"
            | "method_signature"
            | "abstract_method_signature"
            | "enum_body"
            | "enum_assignment",
            Some("name"),
        )
        | ("field_definition", Some("property"))
        | ("jsx_attribute", _)
            if kind == "property_identifier" =>
        {
            Role::Foreign
        }
        // The key a mock is given is the export's name, whatever is bound here.
        (_, _) if kind == "shorthand_property_identifier" => {
            if in_mocked_module(up, src) {
                Role::Use
            } else {
                Role::Reads(Space::Value)
            }
        }
        // The label of a tuple type's element, the name in `[slug: string]`.
        ("required_parameter" | "optional_parameter" | "index_signature", Some("name"))
        | ("jsx_namespace_name" | "namespace_export", _)
        | ("export_specifier", Some("alias")) => Role::Foreign,
        ("export_specifier", Some("name")) => {
            // From the statement, not from this file.
            let elsewhere = rest
                .iter()
                .rev()
                .find(|s| s.node.kind() == "export_statement")
                .map_or(true, |s| s.node.child_by_field_name("source").is_some());
            if elsewhere {
                Role::Use
            } else {
                Role::Reads(Space::Value)
            }
        }
        // `<slug>` is an HTML element, `<Slug>` a variable.
        (
            "jsx_opening_element" | "jsx_self_closing_element" | "jsx_closing_element",
            Some("name"),
        ) => {
            let tag = src
                .get(step.node.byte_range())
                .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_lowercase()));
            if tag {
                Role::Foreign
            } else {
                Role::Reads(Space::Value)
            }
        }
        ("import_specifier", Some("alias"))
            if node_field(parent, "name", src) != Some("default") =>
        {
            Role::Binds(0..src.len(), Space::Both)
        }
        ("namespace_import", _) => Role::Binds(0..src.len(), Space::Both),
        ("import_specifier" | "import_clause" | "import_require_clause", _) => Role::Use,
        (
            "function_declaration" | "generator_function_declaration" | "function_signature",
            Some("name"),
        ) => block_scope(rest, Space::Value),
        ("class_declaration" | "abstract_class_declaration" | "enum_declaration", Some("name")) => {
            block_scope(rest, Space::Both)
        }
        ("interface_declaration" | "type_alias_declaration", Some("name")) => {
            block_scope(rest, Space::Type)
        }
        ("function_expression" | "generator_function", Some("name")) => {
            Role::Binds(parent.byte_range(), Space::Value)
        }
        ("class", Some("name")) => Role::Binds(parent.byte_range(), Space::Both),
        // `<Slug>` of a function, class or type.
        ("type_parameter", Some("name")) => match rest {
            [.., owner, list] if list.node.kind() == "type_parameters" => {
                Role::Binds(owner.node.byte_range(), Space::Type)
            }
            _ => Role::Use,
        },
        // `{ [Slug in Keys]: T }`: not bound in `Keys`.
        ("mapped_type_clause", Some("name")) => {
            match (parent.child_by_field_name("type"), rest.last()) {
                (Some(keys), Some(whole)) => {
                    Role::Binds(keys.end_byte()..whole.node.end_byte(), Space::Type)
                }
                _ => Role::Use,
            }
        }
        // `T extends infer Slug ? Slug : never`: bound in the first branch.
        ("infer_type", _) => up
            .windows(2)
            .rev()
            .take(MAX_STEPS)
            .find(|w| {
                matches!(w, [conditional, right]
                    if conditional.node.kind() == "conditional_type"
                        && right.field == Some("right"))
            })
            .and_then(|w| w.first()?.node.child_by_field_name("consequence"))
            .map_or(Role::Use, |branch| {
                Role::Binds(branch.byte_range(), Space::Type)
            }),
        _ => match kind {
            "identifier" => Role::Reads(Space::Value),
            "type_identifier" => Role::Reads(Space::Type),
            _ => Role::Use,
        },
    }
}

/// A member of `object`.
fn member(object: Option<Node>, modules: &Modules) -> Role {
    match object {
        Some(object) if !modules.exports(object) => Role::Foreign,
        _ => Role::Use,
    }
}

/// The [`Role`] of the last node of `path` if it is a key or a name in a
/// pattern; a default value or a computed key in one is an ordinary read.
fn pattern_role(path: &[Step], modules: &Modules) -> Option<Role> {
    let (mut step, mut up) = path.split_last()?;
    let destructured = step.node.kind() == "shorthand_property_identifier_pattern";
    let key = step.node.kind() == "property_identifier";
    if key {
        let (parent, rest) = up.split_last()?;
        if parent.node.kind() != "pair_pattern" {
            return None;
        }
        (step, up) = (parent, rest);
    }
    // Out of the pattern, to what it takes apart.
    let mut from_module = false;
    let mut steps = 0;
    while let Some((parent, rest)) = up.split_last() {
        let target = match parent.node.kind() {
            "array_pattern" | "object_pattern" | "rest_pattern" => true,
            "assignment_pattern" | "object_assignment_pattern" => step.field == Some("left"),
            "pair_pattern" => step.field == Some("value"),
            _ => false,
        };
        if !target {
            break;
        }
        steps += 1;
        if steps > MAX_STEPS {
            return Some(Role::Use);
        }
        let default = parent.node.child_by_field_name("right");
        from_module |= default.is_some_and(|d| modules.may_be(d));
        (step, up) = (parent, rest);
    }
    let (owner, rest) = up.split_last()?;
    let node = owner.node;
    let given = || sources(node).into_iter().any(|s| modules.may_be(s));
    // The callback at the end of `path` of a call that gives it a module.
    let called_with_module = |path: &[Step]| match path {
        [.., call, arguments, _] if arguments.node.kind() == "arguments" => modules
            .callback_source(call.node)
            .is_some_and(|s| modules.may_be(s)),
        _ => false,
    };
    // The function whose parameter list ends `path`.
    let parameter = |list: &[Step]| match list.split_last() {
        Some((list, function @ [.., f])) if list.node.kind() == "formal_parameters" => (
            Role::Binds(list.node.start_byte()..f.node.end_byte(), Space::Value),
            called_with_module(function),
        ),
        _ => (Role::Use, true),
    };
    let (role, module) = match (node.kind(), step.field) {
        ("variable_declarator", Some("name")) => {
            // `const slug = require('./slug')` is like `import slug from`.
            let loads = |s: &Node| modules.loads(s.byte_range());
            if sources(node).iter().any(loads) {
                return Some(Role::Use);
            }
            let var = rest
                .last()
                .is_some_and(|d| d.node.kind() == "variable_declaration");
            let role = if var {
                function_scope(rest)
            } else {
                block_scope(rest, Space::Value)
            };
            (role, given())
        }
        ("required_parameter" | "optional_parameter", Some("pattern")) => {
            let (role, module) = parameter(rest);
            (role, module || given())
        }
        // JavaScript has no node for a parameter.
        ("formal_parameters", _) => parameter(up),
        ("arrow_function", Some("parameter")) => (
            Role::Binds(node.byte_range(), Space::Value),
            called_with_module(up),
        ),
        ("catch_clause", Some("parameter")) => {
            (Role::Binds(node.byte_range(), Space::Value), false)
        }
        ("for_in_statement", Some("left")) => {
            // Without `const`, `let` or `var` it assigns to an outer name.
            let role = if node.child_by_field_name("kind").is_some() {
                Role::Binds(node.byte_range(), Space::Value)
            } else {
                Role::Reads(Space::Value)
            };
            (role, given())
        }
        ("assignment_expression", Some("left")) => (Role::Reads(Space::Value), given()),
        _ if key || destructured => return Some(Role::Use),
        _ => return None,
    };
    if (key || destructured) && (module || from_module) {
        return Some(Role::Use);
    }
    Some(if key { Role::Foreign } else { role })
}

/// The scope of a `let`, `const`, class, enum, type or nested function under
/// `up`. What an ambient module declares may add to the real one: a use.
fn block_scope(up: &[Step], space: Space) -> Role {
    for (i, step) in up.iter().enumerate().rev().take(MAX_STEPS) {
        match step.node.kind() {
            "statement_block" if is_ambient(&up[..i]) => return Role::Use,
            "statement_block" | "switch_body" | "for_statement" | "program" => {
                return Role::Binds(step.node.byte_range(), space);
            }
            _ => {}
        }
    }
    Role::Use
}

/// The scope of a `var` under `up`: the body of its function, not the
/// parameters.
fn function_scope(up: &[Step]) -> Role {
    for (i, step) in up.iter().enumerate().rev().take(MAX_STEPS) {
        let outer = up[..i].last().map(|s| s.node.kind());
        match step.node.kind() {
            "program" => return Role::Binds(step.node.byte_range(), Space::Value),
            "statement_block" if is_ambient(&up[..i]) => return Role::Use,
            "statement_block"
                if matches!(
                    outer,
                    Some(
                        "function_declaration"
                            | "generator_function_declaration"
                            | "function_expression"
                            | "generator_function"
                            | "arrow_function"
                            | "method_definition"
                            | "class_static_block"
                            | "internal_module"
                    )
                ) =>
            {
                return Role::Binds(step.node.byte_range(), Space::Value);
            }
            _ => {}
        }
    }
    Role::Use
}

/// Whether the block under `up` is that of `declare module 'x'` or
/// `declare global`.
fn is_ambient(up: &[Step]) -> bool {
    up.last()
        .is_some_and(|s| matches!(s.node.kind(), "module" | "ambient_declaration"))
}

/// Whether the object literal that ends `path` may be what a mock stands in
/// for a module with: `vi.mock('./def', () => ({ slug: vi.fn() }))`. An object
/// inside another one is only a value of it.
fn in_mocked_module(path: &[Step], src: &str) -> bool {
    let Some((object, up)) = path.split_last() else {
        return true;
    };
    if object.node.kind() != "object" {
        return false; // A class.
    }
    for (steps, step) in up.iter().rev().enumerate() {
        if steps >= MAX_STEPS {
            return true;
        }
        match step.node.kind() {
            "object" => return false,
            "call_expression" if mocks_module(step.node, src) => return true,
            _ => {}
        }
    }
    false
}

/// Whether the call `node` replaces a module: `jest.mock('./def', ..)`,
/// `vi.mock(import('./def'), ..)`, Bun's `mock.module('./def', ..)`.
fn mocks_module(node: Node, src: &str) -> bool {
    let Some(callee) = node.child_by_field_name("function") else {
        return false;
    };
    let mocks = match callee.kind() {
        "member_expression" => match node_field(callee, "property", src) {
            Some("module") => node_field(callee, "object", src) == Some("mock"),
            Some(method) => MOCKS.contains(&method),
            None => false,
        },
        _ => src
            .get(callee.byte_range())
            .is_some_and(|f| MOCKS.contains(&f)),
    };
    let first = node.child_by_field_name("arguments").and_then(operand);
    mocks
        && first.is_some_and(|a| match a.kind() {
            "string" | "template_string" => true,
            "call_expression" => node_field(a, "function", src) == Some("import"),
            _ => false,
        })
}
