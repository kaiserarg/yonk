//! The uses of a deleted top-level name in a Python file that are proven to
//! be of something else (bead yonk-1lp83.37): an attribute (`a.slug`), a
//! keyword argument (`f(slug=1)`), or a name the file binds itself (a
//! parameter, a local, a loop variable, an import's alias).
//!
//! [`super::MemberFilter`] takes these off the counts of a deleted definition,
//! so a wrong one hides a real break. Every form not listed here is therefore
//! a use.
//!
//! An attribute of a module is a use: `m.slug` with `import m` or `from pkg
//! import m`, `importlib.import_module("m").slug`. Which names hold a module
//! is a guess on the safe side, by name in the whole file ([`Modules`]). So is
//! the parameter of a function when the deleted definition may be a pytest
//! fixture, which a test asks for by that name.
//!
//! Names are looked up in Python's own scopes ([`Scope`]): a name bound
//! anywhere in a function is local to all of it, and a class body is skipped
//! by the functions in it.
//!
//! Limits: a module that gets to a name as an argument (`f(m)`), as a
//! function's result or through a method (`mods.append(m)`) is not seen.

use super::{walk, FileAnalysis, BASE, OURS, THEIRS};
use crate::Language;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// How far to look through nested code for one name. What is further away is
/// unknown, so the name counts as a use; without a limit a long `a.b.c...`
/// would take quadratic time.
const MAX_STEPS: usize = 256;

/// Text that loads a module.
const LOADERS: [&str; 4] = ["import_module", "__import__", "sys.modules", "importlib"];

/// Text of a callee whose keywords may name a module's attributes:
/// `patch.multiple(m, slug=1)`.
const PATCHES: [&str; 2] = ["patch", "multiple"];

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
    let fixture = files.iter().any(|d| {
        d.lang == Language::Python
            && [BASE, OURS, THEIRS]
                .iter()
                .any(|&v| d.simple[v].contains(name) && d.src[v].contains("fixture"))
    });
    let defines = [BASE, OURS, THEIRS]
        .iter()
        .any(|&v| f.simple[v].contains(name));
    let names = Names {
        src,
        name,
        fixture,
        modules: Modules::new(src, f.imported(v)?, &tree),
        patches: offsets(src, &PATCHES),
    };
    Some(names.count(&tree, defines))
}

/// The offsets of `words` in `src`, sorted.
fn offsets(src: &str, words: &[&str]) -> Vec<usize> {
    let mut found: Vec<usize> = words
        .iter()
        .flat_map(|w| src.match_indices(w).map(|(at, _)| at))
        .collect();
    found.sort_unstable();
    found
}

/// Whether one of the sorted `offsets` is in `range`.
fn any_in(offsets: &[usize], range: Range<usize>) -> bool {
    let first = offsets.partition_point(|&at| at < range.start);
    offsets.get(first).is_some_and(|&at| at < range.end)
}

/// The names of one file that may hold a module, wherever they are bound.
struct Modules<'t> {
    src: &'t str,
    /// Variables and attributes that may hold one.
    names: HashSet<&'t str>,
    /// Variables the file binds other than by an import. Any other one may
    /// come from a star import, and be a module.
    bound: HashSet<&'t str>,
    /// The offsets of [`LOADERS`] in the text, sorted.
    loaders: Vec<usize>,
}

/// What a value may be, or be read off.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Root<'t> {
    Variable(&'t str),
    Attribute(&'t str),
}

/// Names bound to something read off a root, by that root.
type From<'t> = HashMap<Root<'t>, Vec<&'t str>>;

impl<'t> Modules<'t> {
    fn new(src: &'t str, imported: &HashSet<&'t str>, tree: &Tree) -> Self {
        let mut out = Modules {
            src,
            names: HashSet::new(),
            bound: HashSet::new(),
            loaders: offsets(src, &LOADERS),
        };
        let mut held: Vec<&str> = imported.iter().copied().collect();
        let mut from = From::new();
        // The `E as e` of an `except`, which is no module even if `E` is
        // imported.
        let mut caught = None;
        walk(tree, |node| {
            let (target, value) = match node.kind() {
                "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                    ("left", "right")
                }
                "named_expression" | "default_parameter" | "typed_default_parameter" => {
                    ("name", "value")
                }
                "function_definition" | "class_definition" => ("name", ""),
                "except_clause" => {
                    caught = node.child_by_field_name("value").map(|n| n.id());
                    ("alias", "")
                }
                "as_pattern" => {
                    if let Some(target) = node.child_by_field_name("alias") {
                        let value = node.named_child(0).filter(|_| caught != Some(node.id()));
                        out.bind(target, value.as_slice(), &mut held, &mut from);
                    }
                    return;
                }
                "parameters" | "lambda_parameters" | "typed_parameter" => {
                    let mut c = node.walk();
                    for p in node.named_children(&mut c) {
                        out.bind(p, &[], &mut held, &mut from);
                    }
                    return;
                }
                _ => return,
            };
            if let Some(target) = node.child_by_field_name(target) {
                let mut c = node.walk();
                let values: Vec<Node> = node
                    .children_by_field_name(value, &mut c)
                    .filter(Node::is_named)
                    .collect();
                out.bind(target, &values, &mut held, &mut from);
            }
        });
        held.extend(from.keys().filter_map(|root| match root {
            Root::Variable(name) if !out.bound.contains(name) => Some(*name),
            _ => None,
        }));
        while let Some(module) = held.pop() {
            if out.names.insert(module) {
                for root in [Root::Variable(module), Root::Attribute(module)] {
                    held.extend(from.remove(&root).into_iter().flatten());
                }
            }
        }
        out
    }

    fn text(&self, node: Node) -> Option<&'t str> {
        self.src.get(node.byte_range())
    }

    /// Bind the names of the pattern `target` to one of `values`, or a part.
    fn bind(
        &mut self,
        target: Node,
        values: &[Node],
        held: &mut Vec<&'t str>,
        from: &mut From<'t>,
    ) {
        let mut roots = Vec::new();
        let mut module = false;
        for &value in values {
            module |= self.loads(value) || !self.roots(value, &mut roots);
        }
        // Each with whether it is bound, and not only changed (`a[0] = m`).
        let mut stack = vec![(target, true)];
        while let Some((node, binds)) = stack.pop() {
            let name = match node.kind() {
                "identifier" | "keyword_identifier" => {
                    let name = self.text(node);
                    if binds {
                        self.bound.extend(name);
                    }
                    name
                }
                "attribute" => node
                    .child_by_field_name("attribute")
                    .and_then(|a| self.text(a)),
                "subscript" => {
                    stack.extend(node.child_by_field_name("value").map(|n| (n, false)));
                    None
                }
                "pattern_list"
                | "tuple_pattern"
                | "list_pattern"
                | "list_splat_pattern"
                | "dictionary_splat_pattern"
                | "as_pattern_target"
                | "tuple"
                | "list"
                | "list_splat"
                | "parenthesized_expression" => {
                    let mut c = node.walk();
                    stack.extend(node.named_children(&mut c).map(|n| (n, binds)));
                    None
                }
                _ => None,
            };
            let Some(name) = name else {
                continue;
            };
            if module {
                held.push(name);
            } else {
                for root in &roots {
                    from.entry(*root).or_default().push(name);
                }
            }
        }
    }

    /// Whether the text of `node` loads a module.
    fn loads(&self, node: Node) -> bool {
        any_in(&self.loaders, node.byte_range())
    }

    /// Add what the value `node` may be or be read off: `a` for `(await a).b`.
    /// False if there may be more.
    fn roots(&self, node: Node, out: &mut Vec<Root<'t>>) -> bool {
        let mut stack = vec![node];
        for _ in 0..MAX_STEPS {
            let Some(node) = stack.pop() else {
                return true;
            };
            match node.kind() {
                "identifier" | "keyword_identifier" => {
                    out.extend(self.text(node).map(Root::Variable));
                }
                "attribute" => {
                    let name = node.child_by_field_name("attribute");
                    out.extend(name.and_then(|n| self.text(n)).map(Root::Attribute));
                    stack.extend(node.child_by_field_name("object"));
                }
                "subscript" | "pair" | "keyword_argument" | "named_expression" => {
                    stack.extend(node.child_by_field_name("value"));
                }
                "assignment" => stack.extend(node.child_by_field_name("right")),
                "parenthesized_expression"
                | "await"
                | "conditional_expression"
                | "boolean_operator"
                | "tuple"
                | "list"
                | "set"
                | "dictionary"
                | "list_splat"
                | "dictionary_splat"
                | "expression_list"
                | "pattern_list"
                | "argument_list" => {
                    let mut c = node.walk();
                    stack.extend(node.named_children(&mut c));
                }
                "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression" => stack.extend(node.child_by_field_name("body")),
                // `reload(m)`; not the callee, as in `Post.objects.get(1)`,
                // but for what lists the parts of a container.
                "call" => {
                    stack.extend(node.child_by_field_name("arguments"));
                    let callee = node.child_by_field_name("function");
                    if let Some(callee) = callee.filter(|c| c.kind() == "attribute") {
                        let method = callee
                            .child_by_field_name("attribute")
                            .and_then(|a| self.text(a));
                        if matches!(method, Some("values" | "items")) {
                            stack.extend(callee.child_by_field_name("object"));
                        }
                    }
                }
                "string"
                | "concatenated_string"
                | "integer"
                | "float"
                | "true"
                | "false"
                | "none"
                | "ellipsis"
                | "lambda"
                | "binary_operator"
                | "unary_operator"
                | "not_operator"
                | "comparison_operator"
                | "comment"
                | "line_continuation" => {}
                _ => return false,
            }
        }
        stack.is_empty()
    }

    /// Whether the value `node` may be a module, or part of one.
    fn may_be(&self, node: Node) -> bool {
        let mut roots = Vec::new();
        self.loads(node)
            || !self.roots(node, &mut roots)
            || roots.iter().any(|root| match root {
                Root::Variable(name) => self.names.contains(name) || !self.bound.contains(name),
                Root::Attribute(name) => self.names.contains(name),
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    Module,
    Class,
    Function,
    Comprehension,
}

/// A scope, and what the name is in it.
struct Scope {
    kind: ScopeKind,
    /// The scope around it, which comes earlier in the list; itself for the
    /// module.
    parent: usize,
    /// How often it binds the name.
    binds: usize,
    /// How often the name is read directly in it.
    reads: usize,
    /// The name may be the deleted definition here, whatever else binds it.
    claimed: bool,
}

impl Scope {
    fn new(kind: ScopeKind, parent: usize) -> Self {
        Scope {
            kind,
            parent,
            binds: 0,
            reads: 0,
            claimed: false,
        }
    }
}

/// A node on the way down from the root.
#[derive(Clone, Copy)]
struct Step<'t> {
    node: Node<'t>,
    /// Its field in its parent.
    field: Option<&'static str>,
    /// The scope it is evaluated in.
    scope: usize,
    /// The scope it opens for some of its children.
    opens: Option<usize>,
}

/// What an occurrence of the name is.
enum Role {
    /// It may be the deleted definition.
    Use,
    /// So it may, and so may every other one in its scope.
    Claim,
    /// It is something else.
    Foreign,
    /// It binds the name in this scope.
    Bind(usize),
    /// It is what its scope says.
    Read,
}

/// The search for one name in one file.
struct Names<'t> {
    src: &'t str,
    name: &'t str,
    /// Whether the deleted definition may be a pytest fixture.
    fixture: bool,
    modules: Modules<'t>,
    /// The offsets of [`PATCHES`] in the text, sorted.
    patches: Vec<usize>,
}

impl Names<'_> {
    /// How many occurrences of the name in `tree` are proven foreign.
    /// `defines`: a version of the file has a top-level definition of it.
    fn count(&self, tree: &Tree, defines: bool) -> usize {
        let mut foreign = 0;
        let mut module = Scope::new(ScopeKind::Module, 0);
        module.claimed = defines;
        let mut scopes = vec![module];
        // The node the cursor is on, after its ancestors. Kept here because
        // `Node::parent` searches from the root.
        let mut path: Vec<Step> = Vec::new();
        let mut cursor = tree.walk();
        'walk: loop {
            let node = cursor.node();
            let field = cursor.field_name();
            let scope = path.last().map_or(0, |up| child_scope(up, field, &scopes));
            let opens = match node.kind() {
                "function_definition" | "lambda" => Some(ScopeKind::Function),
                "class_definition" => Some(ScopeKind::Class),
                "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression" => Some(ScopeKind::Comprehension),
                _ => None,
            }
            .map(|kind| {
                scopes.push(Scope::new(kind, scope));
                scopes.len() - 1
            });
            path.push(Step {
                node,
                field,
                scope,
                opens,
            });
            if node.kind() == "identifier" && self.src.get(node.byte_range()) == Some(self.name) {
                let (at, role) = match self.role(&path, &scopes) {
                    Role::Bind(scope) => (scope, Role::Bind(scope)),
                    role => (scope, role),
                };
                if let Some(scope) = scopes.get_mut(at) {
                    match role {
                        Role::Use => {}
                        Role::Claim => scope.claimed = true,
                        Role::Foreign => foreign += 1,
                        Role::Bind(_) => scope.binds += 1,
                        Role::Read => scope.reads += 1,
                    }
                }
            } else if node.kind() == "wildcard_import" {
                if let Some(module) = scopes.first_mut() {
                    module.claimed = true;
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
        foreign + foreign_in(&scopes)
    }

    /// The [`Role`] of the last node of `path`, an identifier.
    fn role(&self, path: &[Step], scopes: &[Scope]) -> Role {
        let Some((step, up)) = path.split_last() else {
            return Role::Use;
        };
        let Some((parent, rest)) = up.split_last() else {
            return Role::Use;
        };
        let outer = rest.last().map_or("", |s| s.node.kind());
        match (parent.node.kind(), step.field) {
            ("attribute", Some("attribute")) => match parent.node.child_by_field_name("object") {
                Some(object) if !self.modules.may_be(object) => Role::Foreign,
                _ => Role::Use,
            },
            ("keyword_argument", Some("name")) => {
                let callee = match rest {
                    [.., call, _] => call.node.child_by_field_name("function"),
                    _ => None,
                };
                if callee.is_some_and(|c| any_in(&self.patches, c.byte_range())) {
                    Role::Use
                } else {
                    Role::Foreign
                }
            }
            ("function_definition" | "class_definition", Some("name")) => Role::Bind(step.scope),
            ("aliased_import", Some("alias")) => {
                let imported = parent
                    .node
                    .child_by_field_name("name")
                    .and_then(|n| self.src.get(n.byte_range()))
                    .and_then(|n| n.rsplit('.').next());
                match imported {
                    Some(n) if n.trim() != self.name => Role::Bind(step.scope),
                    _ => Role::Claim,
                }
            }
            ("dotted_name", _)
                if matches!(
                    outer,
                    "import_statement"
                        | "import_from_statement"
                        | "future_import_statement"
                        | "aliased_import"
                        | "relative_import"
                ) =>
            {
                Role::Claim
            }
            ("global_statement" | "nonlocal_statement", _) => Role::Claim,
            ("dotted_name" | "keyword_pattern" | "member_type" | "keyword_identifier", _) => {
                Role::Use
            }
            _ => self.target(path, scopes),
        }
    }

    /// The [`Role`] of the last node of `path` if it is one of the names a
    /// parameter, an assignment or the like binds; else it is read.
    fn target(&self, path: &[Step], scopes: &[Scope]) -> Role {
        let Some((mut step, mut up)) = path.split_last() else {
            return Role::Use;
        };
        for _ in 0..MAX_STEPS {
            let Some((parent, rest)) = up.split_last() else {
                return Role::Read;
            };
            match (parent.node.kind(), step.field) {
                (
                    "pattern_list"
                    | "tuple_pattern"
                    | "list_pattern"
                    | "list_splat_pattern"
                    | "dictionary_splat_pattern"
                    | "tuple"
                    | "list"
                    | "parenthesized_expression",
                    _,
                )
                | ("typed_parameter", None)
                | ("default_parameter" | "typed_default_parameter", Some("name")) => {
                    (step, up) = (parent, rest);
                }
                ("parameters" | "lambda_parameters", _) => {
                    return match rest.last() {
                        Some(f) if self.fixture && f.node.kind() == "function_definition" => {
                            Role::Use
                        }
                        Some(f) => f.opens.map_or(Role::Use, Role::Bind),
                        None => Role::Use,
                    };
                }
                ("assignment", Some("left"))
                    if parent.node.child_by_field_name("right").is_none() =>
                {
                    return Role::Read;
                }
                ("for_in_clause", Some("left")) => return Role::Bind(step.scope),
                ("assignment" | "for_statement", Some("left"))
                | ("as_pattern_target", _)
                | ("except_clause", Some("alias"))
                | ("named_expression", Some("name")) => {
                    return Role::Bind(statement_scope(step.scope, scopes));
                }
                _ => return Role::Read,
            }
        }
        Role::Use
    }
}

/// The scope in which the child in `field` of `up` is evaluated.
fn child_scope(up: &Step, field: Option<&str>, scopes: &[Scope]) -> usize {
    match (up.opens, field) {
        (Some(inner), Some("body")) => inner,
        // Not the defaults, annotations and base classes of a function or
        // class, but all of a comprehension.
        (Some(inner), _) => match scopes.get(inner) {
            Some(s) if s.kind == ScopeKind::Comprehension => inner,
            _ => up.scope,
        },
        // What a comprehension goes through. Only the first is really looked
        // up outside, but a name read outside is less often foreign.
        (None, Some("right")) if up.node.kind() == "for_in_clause" => {
            scopes.get(up.scope).map_or(up.scope, |s| s.parent)
        }
        _ => up.scope,
    }
}

/// The scope that `:=` in `scope` binds in: not a comprehension's.
fn statement_scope(mut scope: usize, scopes: &[Scope]) -> usize {
    while let Some(s) = scopes.get(scope) {
        if s.kind != ScopeKind::Comprehension {
            break;
        }
        scope = s.parent;
    }
    scope
}

/// How many of the names bound and read in `scopes` are foreign.
fn foreign_in(scopes: &[Scope]) -> usize {
    let mut foreign = 0;
    // Whether the name is foreign in each scope, as seen from the scopes in it.
    let mut known: Vec<bool> = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let outside = known.get(scope.parent).copied().unwrap_or(false);
        let class = scope.kind == ScopeKind::Class;
        let bound = scope.binds > 0;
        let here = !scope.claimed && (outside || bound && !class);
        if !scope.claimed {
            foreign += scope.binds;
        }
        // `slug = slug` in a class reads the module's.
        if here && !(class && bound) {
            foreign += scope.reads;
        }
        known.push(here);
    }
    foreign
}
