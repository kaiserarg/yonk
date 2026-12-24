//! Names that import statements bind, so a removed import counts as a
//! removed definition: one side drops `import typing as t`, the other adds a
//! use of `t`, and a clean merge that keeps the use raises `NameError`.
//!
//! By node kind, for the built-in grammars (another pack's imports bind
//! nothing here):
//!
//! - Python: `import a.b` binds `a`, `import a.b as c` binds `c`, `from m
//!   import x, y as z` binds `x` and `z`; `*` binds nothing.
//! - TypeScript and JavaScript: the default, namespace (`* as ns`) and named
//!   (`{ a, b as c }`) imports, and `import x = require(..)`.
//! - Go: the explicit package name, else the import path's last element
//!   (`example.com/yaml.v3` -> `yaml`); `.` and `_` bind nothing. A path
//!   ending in `/vN` can name either package (`math/rand/v2` is `rand`,
//!   `k8s.io/api/core/v1` is `v1`), so it binds both names unless the file
//!   shows that it binds the first.
//! - Rust: the last segment of each `use` path, or its `as` alias, or the
//!   parent for `self` in a list, `pub` or not. `as _` and `*` bind nothing,
//!   and neither does a lone crate name (`use serde_json;`), which resolves
//!   without the import too. Rust locals and generics often share an imported
//!   name, so a finding there also needs a use nothing nearer binds
//!   ([`used_free`]), and only such a use on the removing side shows that the
//!   name is bound without the import ([`lost_uses`]).
//! - Java: `import a.b.C;` binds `C` and `import static a.B.m;` binds `m`; a
//!   wildcard binds nothing by name. Neither does an import from `java.lang`
//!   or the file's own package, whose types resolve without it. The two rules
//!   for Rust uses hold here too, and a file that keeps a wildcard import has
//!   no finding: it may bind any name.

use crate::Language;
use tree_sitter::{Node, Tree};

/// Push the names `node` binds, if it is an import, onto `out`.
pub(super) fn bindings<'a>(lang: Language, node: Node, src: &'a str, out: &mut Vec<&'a str>) {
    if lang.name() == "rust" {
        if node.kind() == "use_declaration" {
            rust_use(node, src, false, out);
        }
        return;
    }
    if lang.name() == "java" {
        if node.kind() == "import_declaration" && !java_implicit(node, src) {
            let name = java_import(node).and_then(|n| src.get(n.byte_range()));
            out.extend(name.filter(|t| is_ident(t)));
        }
        return;
    }
    let text = |n: Node| src.get(n.byte_range());
    let mut push = |n: Option<Node>| {
        if let Some(t) = n.and_then(text) {
            if is_ident(t) && t != "_" {
                out.push(t);
            }
        }
    };
    let mut cursor = node.walk();
    match (lang == Language::Python, lang == Language::Go, node.kind()) {
        (true, _, "import_statement" | "import_from_statement") => {
            let from = node.kind() == "import_from_statement";
            for name in node.children_by_field_name("name", &mut cursor) {
                match name.kind() {
                    "aliased_import" => push(name.child_by_field_name("alias")),
                    // `import a.b` binds `a`; `from m import x` binds `x`.
                    "dotted_name" if from => push(Some(name)),
                    "dotted_name" => push(name.named_child(0)),
                    _ => {}
                }
            }
        }
        (false, false, "import_clause" | "import_require_clause") => {
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "identifier" => push(Some(child)),
                    "namespace_import" => {
                        let mut c = child.walk();
                        let id = child
                            .named_children(&mut c)
                            .find(|n| n.kind() == "identifier");
                        push(id);
                    }
                    "named_imports" => {
                        let mut c = child.walk();
                        for spec in child.named_children(&mut c) {
                            if spec.kind() == "import_specifier" {
                                push(
                                    spec.child_by_field_name("alias")
                                        .or_else(|| spec.child_by_field_name("name")),
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        (_, true, "import_spec") => match node.child_by_field_name("name") {
            Some(name) => push(Some(name)),
            None => {
                let path = node.child_by_field_name("path").and_then(text);
                let (name, version) = path.map_or((None, None), go_packages);
                out.extend(name);
                let proven = |v: &&str| name.is_some_and(|n| n == *v || binds_parent(node, src, n));
                out.extend(version.filter(|v| !proven(v)));
            }
        },
        _ => {}
    }
}

/// The package names a Go import path literal can stand for. First the one
/// Go tools assume (`"a/b/c"` -> `c`), skipping a major-version element
/// (`/v2`) and a `.vN` suffix (`yaml.v3`); `None` when that is no identifier
/// (`go-yaml`). Then the `vN` last element, if there is one: the path alone
/// can't tell a major version from a package of that name.
fn go_packages(lit: &str) -> (Option<&str>, Option<&str>) {
    let path = lit.trim_matches(|c| c == '"' || c == '`');
    let is_version = |s: &str| {
        s.strip_prefix('v')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut parts = path.rsplit('/');
    let mut last = parts.next();
    let version = last.filter(|l| is_version(l));
    if version.is_some() {
        last = parts.next();
    }
    let name = last.map(|l| match l.rsplit_once('.') {
        Some((head, tail)) if is_version(tail) => head,
        _ => l,
    });
    (name.filter(|n| is_ident(n)), version)
}

/// Whether the file shows that `spec`, an unaliased Go import ending in
/// `/vN`, binds `name`, the element before `vN`: some `name.Exported` is in
/// scope of no local `name`, and no other import or top-level declaration of
/// this file explains it. (Another file of the package still could.) When in
/// doubt this is false, and the import counts for both names.
fn binds_parent(spec: Node, src: &str, name: &str) -> bool {
    let qualifies = |(i, _): (usize, &str)| src[i + name.len()..].starts_with('.');
    if !src.match_indices(name).any(qualifies) {
        return false; // Never used as `name.X`: skip the walk.
    }
    let mut root = spec;
    while let Some(parent) = root.parent() {
        root = parent;
    }
    let mut proof = false;
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        let explained = match child.kind() {
            "package_clause" => continue,
            "import_declaration" => other_import_binds(child, spec, src, name),
            "function_declaration" => child
                .child_by_field_name("name")
                .is_some_and(|n| src.get(n.byte_range()) == Some(name)),
            _ => declares(child, src, name),
        };
        if explained {
            return false;
        }
        if child.kind() != "import_declaration" {
            let (package, value) = free_uses(child, src, name);
            if value {
                return false;
            }
            proof |= package;
        }
    }
    proof
}

/// Whether an import in `decl` other than `spec` binds, or may bind, `name`.
fn other_import_binds(decl: Node, spec: Node, src: &str, name: &str) -> bool {
    let mut stack = vec![decl];
    while let Some(n) = stack.pop() {
        if n.kind() != "import_spec" {
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
            continue;
        }
        let field = |f| {
            n.child_by_field_name(f)
                .and_then(|n| src.get(n.byte_range()))
        };
        let binds = match field("name") {
            Some(alias) => alias == name,
            None => field("path").is_some_and(|p| {
                let (a, b) = go_packages(p);
                a == Some(name) || b == Some(name)
            }),
        };
        if binds && n.id() != spec.id() {
            return true;
        }
    }
    false
}

/// How the code under `root` uses the `name` that no local declaration hides:
/// as a package (`name.Exported`, `name.Type`), and as a value
/// (`name.field`, which no package has).
fn free_uses(root: Node, src: &str, name: &str) -> (bool, bool) {
    let (mut package, mut value) = (false, false);
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        let is_name = |n: Node| src.get(n.byte_range()) == Some(name);
        match n.kind() {
            "package_identifier" => package |= is_name(n),
            "selector_expression" if n.child_by_field_name("operand").is_some_and(is_name) => {
                let exported = n
                    .child_by_field_name("field")
                    .and_then(|f| src.get(f.byte_range()))
                    .is_some_and(|f| f.starts_with(char::is_uppercase));
                package |= exported;
                value |= !exported;
            }
            _ => {
                // A Go local is in scope after its declaration, so only the
                // later siblings lose sight of the package: the right side of
                // `x := x.New()` still sees it. Parameters and the name in
                // `switch x := v.(type)` reach the body alone.
                let mut body_hidden = false;
                let mut c = n.walk();
                for child in n.named_children(&mut c) {
                    let body = matches!(child.kind(), "block" | "type_case" | "default_case");
                    if body_hidden && body {
                        continue;
                    }
                    stack.push(child);
                    match child.kind() {
                        "parameter_list" => body_hidden |= declares(child, src, name),
                        "expression_list" if n.kind() == "type_switch_statement" => {
                            body_hidden |= lists(child, src, name);
                        }
                        _ if declares(child, src, name) => break,
                        _ => {}
                    }
                }
            }
        }
    }
    (package, value)
}

/// Whether the Go statement, clause or parameter list `node` declares `name`
/// for the code after it (not for a scope nested inside it).
fn declares(node: Node, src: &str, name: &str) -> bool {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        let found = match n.kind() {
            "var_declaration"
            | "var_spec_list"
            | "const_declaration"
            | "type_declaration"
            | "parameter_list"
            | "type_parameter_list"
            | "for_clause"
            | "labeled_statement" => {
                stack.extend(n.named_children(&mut c));
                false
            }
            "var_spec"
            | "const_spec"
            | "type_spec"
            | "type_alias"
            | "parameter_declaration"
            | "variadic_parameter_declaration"
            | "type_parameter_declaration" => n
                .children_by_field_name("name", &mut c)
                .any(|n| src.get(n.byte_range()) == Some(name)),
            "short_var_declaration" | "range_clause" | "receive_statement" => {
                // `range` and a receive can also assign with a plain `=`.
                n.children(&mut c).any(|n| n.kind() == ":=")
                    && n.child_by_field_name("left")
                        .is_some_and(|l| lists(l, src, name))
            }
            _ => false,
        };
        if found {
            return true;
        }
    }
    false
}

/// Whether the expression list `list` has `name` itself as an element.
fn lists(list: Node, src: &str, name: &str) -> bool {
    let mut c = list.walk();
    let found = list
        .named_children(&mut c)
        .any(|n| src.get(n.byte_range()) == Some(name));
    found
}

/// Push the names the Rust `use_declaration` `decl` binds onto `out`. With
/// `crates`, those are instead the lone crate names it lists (`use tokio;`,
/// `use tokio::{self}`), which resolve without the import too.
fn rust_use<'a>(decl: Node, src: &'a str, crates: bool, out: &mut Vec<&'a str>) {
    let text = |n: Node| src.get(n.byte_range());
    // Each clause with the last segment of the path before its list, and
    // whether that path has more than one segment.
    let mut stack: Vec<(Node, Option<(Node, bool)>)> = Vec::new();
    stack.extend(decl.child_by_field_name("argument").map(|n| (n, None)));
    while let Some((n, parent)) = stack.pop() {
        let (name, lone) = match n.kind() {
            "scoped_identifier" => (n.child_by_field_name("name"), false),
            "use_as_clause" => (n.child_by_field_name("alias"), false),
            "identifier" => (Some(n), parent.is_none()),
            "self" => match parent {
                Some((segment, nested)) => (Some(segment), !nested),
                None => continue,
            },
            "scoped_use_list" => {
                let path = n.child_by_field_name("path");
                let inner = path.map(|p| match p.child_by_field_name("name") {
                    Some(segment) => (segment, true),
                    None => (p, parent.is_some()),
                });
                let list = n.child_by_field_name("list");
                stack.extend(list.map(|l| (l, inner.or(parent))));
                continue;
            }
            "use_list" => {
                let mut c = n.walk();
                stack.extend(n.named_children(&mut c).map(|child| (child, parent)));
                continue;
            }
            _ => continue, // `*`, `crate`, `super`, a comment.
        };
        let Some(name) = name.filter(|n| n.kind() == "identifier") else {
            continue;
        };
        if lone == crates {
            out.extend(text(name).filter(|t| *t != "_"));
        }
    }
}

/// What a Rust or Java name is looked up as: a local never hides a type or
/// module of its name, nor a generic parameter a value.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Space {
    /// A type, or the first segment of a path (`codec::run()`).
    Type,
    Value,
    /// Rust only.
    Macro,
    /// Java only: a method called without a receiver (`run()`).
    Method,
}

/// How many [`Space`]s there are.
const SPACES: usize = 4;

/// Whether the code in `tree` uses `name` where nothing nearer than the
/// file's imports binds it: a local, a parameter, a generic, an item of the
/// same block or file, or a glob import. Always true outside Rust and Java,
/// which are not analyzed here. When unsure this is true: a break that goes
/// unreported is worse than a needless conflict.
pub(super) fn used_free(lang: Language, tree: &Tree, src: &str, name: &str) -> bool {
    match lang.name() {
        "rust" => rust_free(tree, src, name, true) != [0; SPACES],
        "java" => {
            !java_imports_may_bind(tree, src, name)
                && java_free(tree, src, name, false) != [0; SPACES]
        }
        _ => true,
    }
}

/// How many uses of the Rust or Java `name` in `used` lost their import: those that
/// nothing in the file binds, of a [`Space`] in which `removing`, the side
/// without the import, has no such use itself. (If it has one, the name comes
/// from elsewhere, as `Result` does from the prelude.) A qualified path, a
/// local, a generic or a method of that name on that side shows nothing.
/// `None` outside Rust and Java.
pub(crate) fn lost_uses(
    lang: Language,
    used: (&Tree, &str),
    removing: (&Tree, &str),
    name: &str,
) -> Option<usize> {
    let (own, uses) = match lang.name() {
        "rust" => (
            rust_free(removing.0, removing.1, name, false),
            rust_free(used.0, used.1, name, true),
        ),
        "java" => (
            java_free(removing.0, removing.1, name, true),
            java_free(used.0, used.1, name, false),
        ),
        _ => return None,
    };
    Some(
        uses.iter()
            .zip(own)
            .filter(|(_, own)| *own == 0)
            .map(|(n, _)| n)
            .sum(),
    )
}

/// Count the uses of `name` in `tree` that nothing nearer than the file's
/// imports binds, by [`Space`]. Without `macro_values`, a value in a macro's
/// arguments doesn't count: the macro may bind it itself
/// (`select! { now = f() => now }`).
fn rust_free(tree: &Tree, src: &str, name: &str, macro_values: bool) -> [usize; SPACES] {
    // An integer type or `char` needs no import (`u32::MAX` after dropping
    // `use std::u32`). `str` and the floats do: `f64::consts` is a module.
    const PRIMITIVES: &[&str] = &[
        "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
        "char",
    ];
    let mut free = [0; SPACES];
    if PRIMITIVES.contains(&name) {
        return free;
    }
    let root = tree.root_node();
    let mut lone = Vec::new();
    let mut c = root.walk();
    for item in root.named_children(&mut c) {
        if item.kind() == "use_declaration" {
            if has_glob(item, src, false) {
                return free;
            }
            rust_use(item, src, true, &mut lone);
        }
    }
    if lone.contains(&name) {
        return free;
    }
    let mut uses = Vec::new();
    super::walk(tree, |n| {
        if matches!(n.kind(), "identifier" | "type_identifier")
            && src.get(n.byte_range()) == Some(name)
        {
            uses.extend(rust_space(n, src).map(|space| (n, space)));
        }
    });
    for (n, space) in uses {
        let in_macro = || {
            n.parent()
                .is_some_and(|p| matches!(p.kind(), "token_tree" | "token_repetition"))
        };
        if !macro_values && space == Space::Value && in_macro() {
            continue;
        }
        if !rust_hidden(n, space, src, name) {
            free[space as usize] += 1;
        }
    }
    free
}

/// How the identifier `n` uses its name; `None` if it is no use of a name in
/// scope: a declaration, a later path segment, a field, a binding pattern.
fn rust_space(n: Node, src: &str) -> Option<Space> {
    let parent = n.parent()?;
    let is = |field| parent.child_by_field_name(field) == Some(n);
    match parent.kind() {
        "lifetime" | "label" | "token_tree_pattern" | "token_repetition_pattern" => None,
        "scoped_identifier" | "scoped_type_identifier" => is("path")
            .then_some(Space::Type)
            .filter(|_| !in_use(parent)),
        "use_declaration"
        | "use_list"
        | "use_as_clause"
        | "scoped_use_list"
        | "use_wildcard"
        | "extern_crate_declaration" => None,
        "function_item"
        | "function_signature_item"
        | "struct_item"
        | "union_item"
        | "enum_item"
        | "enum_variant"
        | "trait_item"
        | "type_item"
        | "mod_item"
        | "const_item"
        | "static_item"
        | "associated_type"
        | "type_parameter"
        | "const_parameter"
        | "type_binding"
        | "macro_definition"
            if is("name") =>
        {
            None
        }
        "macro_invocation" if is("macro") => Some(Space::Macro),
        "attribute" if !is("value") => Some(Space::Macro),
        "token_tree" | "token_repetition" => rust_token(n, parent, src),
        _ if n.kind() == "type_identifier" => Some(Space::Type),
        _ => (!is_binder(n, src)).then_some(Space::Value),
    }
}

/// Whether the path `n` is part of a `use`.
fn in_use(mut n: Node) -> bool {
    while let Some(parent) = n.parent() {
        match parent.kind() {
            "scoped_identifier" => n = parent,
            kind => return kind == "use_declaration" || kind.contains("use_"),
        }
    }
    false
}

/// [`rust_space`] for a token of a macro's or attribute's arguments, which
/// have no syntax tree: judged by the text around it.
fn rust_token(n: Node, tree: Node, src: &str) -> Option<Space> {
    let mut outer = tree;
    while let Some(up) = outer.parent().filter(|_| outer.kind() == "token_tree") {
        outer = up;
    }
    // Of the attributes' arguments only `derive(..)` names items for sure.
    let derives = |t: Node| {
        t.prev_sibling()
            .is_some_and(|p| src.get(p.byte_range()) == Some("derive"))
    };
    if outer.kind() == "attribute" && !derives(tree) {
        return None;
    }
    let before = src.get(..n.start_byte())?.trim_end();
    let after = src.get(n.end_byte()..)?.trim_start();
    let member = before.ends_with('.') && !before.ends_with("..");
    if member || before.ends_with("::") {
        return None;
    }
    if after.starts_with("::") {
        return Some(Space::Type);
    }
    if derives(tree) {
        // The standard derives need no import, and don't show that the trait
        // of the same name (`use std::fmt::Debug`) is bound.
        const STANDARD: &[&str] = &[
            "Clone",
            "Copy",
            "Debug",
            "Default",
            "Eq",
            "Hash",
            "Ord",
            "PartialEq",
            "PartialOrd",
        ];
        let standard = src
            .get(n.byte_range())
            .is_some_and(|t| STANDARD.contains(&t));
        return (!standard).then_some(Space::Macro);
    }
    let assigned = after.starts_with('=') && !after.starts_with("==") && !after.starts_with("=>");
    if after.starts_with(':') || assigned {
        return None; // A field or a named argument.
    }
    if after.starts_with('!') && !after.starts_with("!=") {
        return Some(Space::Macro);
    }
    Some(if starts_upper(n, src) {
        Space::Type
    } else {
        Space::Value
    })
}

/// Whether the text of `n` starts uppercase. In a pattern that is a constant
/// or a unit struct, not a new binding: without its import, `MAX =>` turns
/// into a silent catch-all, so it counts as a use.
fn starts_upper(n: Node, src: &str) -> bool {
    src.get(n.byte_range())
        .is_some_and(|t| t.starts_with(char::is_uppercase))
}

/// Whether the identifier `n` is a pattern that binds a new local.
fn is_binder(mut n: Node, src: &str) -> bool {
    if starts_upper(n, src) {
        return false;
    }
    while let Some(parent) = n.parent() {
        let is = |field| parent.child_by_field_name(field) == Some(n);
        match parent.kind() {
            "tuple_pattern" | "slice_pattern" | "ref_pattern" | "mut_pattern"
            | "captured_pattern" | "reference_pattern" | "or_pattern" => {}
            "tuple_struct_pattern" | "struct_pattern" if !is("type") => {}
            "field_pattern" => {}
            "match_pattern" => return !is("condition"),
            "closure_parameters" => return true,
            "parameter" | "variadic_parameter" | "let_declaration" | "let_condition"
            | "for_expression" => return is("pattern"),
            _ => return false,
        }
        n = parent;
    }
    false
}

/// Whether `visit` accepts an identifier that `pattern` (or a parameter list)
/// may bind, or a macro in it, which may bind anything it mentions.
pub(super) fn any_binder(pattern: Node, mut visit: impl FnMut(Node) -> bool) -> bool {
    let mut stack = vec![pattern];
    while let Some(n) = stack.pop() {
        let skip = match n.kind() {
            "identifier" | "shorthand_field_identifier" | "macro_invocation" => {
                if visit(n) {
                    return true;
                }
                continue;
            }
            "tuple_struct_pattern" | "struct_pattern" | "parameter" | "variadic_parameter" => {
                n.child_by_field_name("type")
            }
            "match_pattern" => n.child_by_field_name("condition"),
            "tuple_pattern" | "slice_pattern" | "ref_pattern" | "mut_pattern"
            | "captured_pattern" | "reference_pattern" | "or_pattern" | "field_pattern"
            | "parameters" | "closure_parameters" => None,
            _ => continue,
        };
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c).filter(|n| Some(*n) != skip));
    }
    false
}

/// A name to look up in the scopes around a use of it in the Rust source `src`.
#[derive(Clone, Copy)]
pub(super) struct RustName<'a> {
    pub(super) src: &'a str,
    pub(super) name: &'a str,
    /// Whether a macro in a pattern binds every name it mentions; if not, it
    /// binds none.
    pub(super) pattern_macros: bool,
}

impl RustName<'_> {
    fn is(self, n: Node) -> bool {
        self.src.get(n.byte_range()) == Some(self.name)
    }

    /// Whether `pattern` (or a parameter list) binds the name as a local.
    fn pattern_binds(self, pattern: Node) -> bool {
        any_binder(pattern, |n| match n.kind() {
            "macro_invocation" => {
                self.pattern_macros
                    && self
                        .src
                        .get(n.byte_range())
                        .is_some_and(|t| super::mentions(t, self.name))
            }
            _ => self.is(n) && !starts_upper(n, self.src),
        })
    }

    /// Whether a `let` in `condition` (of an `if`, `while` or match guard)
    /// that ends before byte `at` binds the name.
    fn condition_binds(self, condition: Option<Node>, at: usize) -> bool {
        let Some(condition) = condition else {
            return false;
        };
        let binds = |n: Node| {
            n.kind() == "let_condition"
                && n.end_byte() <= at
                && n.child_by_field_name("pattern")
                    .is_some_and(|p| self.pattern_binds(p))
        };
        let mut c = condition.walk();
        let chained =
            condition.kind() == "let_chain" && condition.named_children(&mut c).any(binds);
        chained || binds(condition)
    }

    /// Whether `scope` binds the name as a local that a use at byte `at`, in
    /// its child `child`, can see.
    fn local_binds(self, scope: Node, child: Node, at: usize) -> bool {
        let field = |f| scope.child_by_field_name(f);
        let from = |f| field(f) == Some(child);
        let binds = |p: Option<Node>| p.is_some_and(|p| self.pattern_binds(p));
        match scope.kind() {
            "function_item" | "closure_expression" => from("body") && binds(field("parameters")),
            "for_expression" => from("body") && binds(field("pattern")),
            "if_expression" => from("consequence") && self.condition_binds(field("condition"), at),
            "while_expression" => from("body") && self.condition_binds(field("condition"), at),
            "let_chain" => self.condition_binds(Some(scope), at),
            "match_pattern" => from("condition") && binds(Some(scope)),
            "match_arm" => {
                let pattern = field("pattern");
                let guard = pattern.and_then(|p| p.child_by_field_name("condition"));
                from("value") && (binds(pattern) || self.condition_binds(guard, at))
            }
            "block" => {
                let mut c = scope.walk();
                let found = scope
                    .named_children(&mut c)
                    .take_while(|n| n.end_byte() <= at)
                    .any(|n| {
                        n.kind() == "let_declaration" && binds(n.child_by_field_name("pattern"))
                    });
                found
            }
            _ => false,
        }
    }

    /// Whether a scope around the use at `node` binds the name: as a local,
    /// which only hides a [`Space::Value`], or in the way `other` looks for.
    /// `other` gets each scope, innermost first, and whether the use sees the
    /// locals and generics of that scope: an item inside a function sees
    /// neither.
    pub(super) fn bound(
        self,
        node: Node,
        space: Space,
        mut other: impl FnMut(Node, bool) -> bool,
    ) -> bool {
        let at = node.start_byte();
        let mut child = node;
        let mut inside = true;
        while let Some(scope) = child.parent() {
            if scope.kind() == "block" {
                inside &= !is_item(child);
            }
            let local = inside && space == Space::Value && self.local_binds(scope, child, at);
            if local || other(scope, inside) {
                return true;
            }
            child = scope;
        }
        false
    }
}

/// Whether something nearer than the file's imports binds `name` for the
/// use at `node`.
fn rust_hidden(node: Node, space: Space, src: &str, name: &str) -> bool {
    let local = RustName {
        src,
        name,
        pattern_macros: false,
    };
    local.bound(node, space, |scope, inside| {
        let items = match scope.kind() {
            "block" | "source_file" => true,
            "declaration_list" => scope.parent().is_some_and(|p| p.kind() == "mod_item"),
            _ => false,
        };
        let generics = || scope.child_by_field_name("type_parameters");
        (items && block_binds(scope, space, src, name))
            || (inside && generic_binds(generics(), space, src, name))
    })
}

/// Whether a direct child of `block` (a block, the body of an inline `mod`
/// or the file) binds `name`: an item or a glob import anywhere in it.
fn block_binds(block: Node, space: Space, src: &str, name: &str) -> bool {
    let in_mod = block.kind() == "declaration_list";
    let mut c = block.walk();
    let found = block.named_children(&mut c).any(|n| {
        let spaces: &[Space] = match n.kind() {
            "use_declaration" => return has_glob(n, src, in_mod),
            "struct_item" => &[Space::Type, Space::Value],
            "enum_item" | "union_item" | "trait_item" | "type_item" | "mod_item" => &[Space::Type],
            "function_item" | "const_item" | "static_item" => &[Space::Value],
            "macro_definition" => &[Space::Macro],
            _ => return false,
        };
        spaces.contains(&space)
            && n.child_by_field_name("name")
                .is_some_and(|id| src.get(id.byte_range()) == Some(name))
    });
    found
}

/// Whether `n`, a statement of a block, is an item with a scope of its own.
fn is_item(n: Node) -> bool {
    n.kind().ends_with("_item") && !n.kind().contains("attribute")
}

/// Whether the generics `list` declare `name`.
pub(super) fn generic_binds(list: Option<Node>, space: Space, src: &str, name: &str) -> bool {
    let Some(list) = list else {
        return false;
    };
    let mut c = list.walk();
    let found = list.named_children(&mut c).any(|p| {
        let fits = match p.kind() {
            "type_parameter" => space == Space::Type,
            // As an argument (`F<N>`), a const parameter parses as a type.
            "const_parameter" => space != Space::Macro,
            _ => false,
        };
        fits && p
            .child_by_field_name("name")
            .is_some_and(|id| src.get(id.byte_range()) == Some(name))
    });
    found
}

/// Whether the `use_declaration` `decl` has a glob, which may bind any name.
/// Directly in an inline `mod`, `use super::*` only passes on what the file
/// binds, so it doesn't count there.
pub(super) fn has_glob(decl: Node, src: &str, in_mod: bool) -> bool {
    let mut stack = vec![decl];
    while let Some(n) = stack.pop() {
        if n.kind() == "use_wildcard" {
            let own = n.parent() == Some(decl);
            let of_super = n
                .named_child(0)
                .is_some_and(|p| src.get(p.byte_range()) == Some("super"));
            if !(in_mod && own && of_super) {
                return true;
            }
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    false
}

/// The last segment of the path a Java `import_declaration` names; `None`
/// for a wildcard.
fn java_import(decl: Node) -> Option<Node> {
    if java_wildcard(decl) {
        return None;
    }
    let mut c = decl.walk();
    let path = decl
        .named_children(&mut c)
        .find(|n| matches!(n.kind(), "scoped_identifier" | "identifier"))?;
    path.child_by_field_name("name").or(Some(path))
}

/// Whether the Java `import_declaration` `decl` is a wildcard, static or not.
fn java_wildcard(decl: Node) -> bool {
    let mut c = decl.walk();
    let found = decl.children(&mut c).any(|n| n.kind() == "asterisk");
    found
}

/// Whether the Java `import_declaration` `decl` names a type that resolves
/// without it: one of `java.lang` or of the file's own package. A static
/// import never does.
fn java_implicit(decl: Node, src: &str) -> bool {
    let mut c = decl.walk();
    if decl.children(&mut c).any(|n| n.kind() == "static") {
        return false;
    }
    let text = |n: Node| src.get(n.byte_range());
    let scope = java_import(decl)
        .and_then(|n| n.parent())
        .and_then(|p| p.child_by_field_name("scope"))
        .and_then(text);
    let Some(scope) = scope else {
        return false;
    };
    if scope == "java.lang" {
        return true;
    }
    let mut root = decl;
    while let Some(parent) = root.parent() {
        root = parent;
    }
    let mut c = root.walk();
    // The package comes before every import.
    let package = root
        .named_children(&mut c)
        .take_while(|n| n.kind() != "import_declaration")
        .find(|n| n.kind() == "package_declaration");
    let Some(package) = package else {
        return false;
    };
    let mut c = package.walk();
    let same = package
        .named_children(&mut c)
        .any(|n| matches!(n.kind(), "scoped_identifier" | "identifier") && text(n) == Some(scope));
    same
}

/// Whether an import of the Java file `tree` binds `name`, or may: a wildcard.
fn java_imports_may_bind(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root.named_children(&mut c).any(|n| {
        n.kind() == "import_declaration"
            && (java_wildcard(n)
                || java_import(n).is_some_and(|n| src.get(n.byte_range()) == Some(name)))
    });
    found
}

/// Count the uses of `name` in the Java file `tree` that nothing in the file
/// but an import binds, by [`Space`]. With `removing`, `tree` is the side
/// without the import, and only uses that prove that the name is bound without
/// it count: none if a wildcard import may bind it (the merged text has none by
/// then), no `case NAME`, which may be an enum's constant, and no value if the
/// file has a local of that name.
fn java_free(tree: &Tree, src: &str, name: &str, removing: bool) -> [usize; SPACES] {
    let mut free = [0; SPACES];
    let root = tree.root_node();
    let mut c = root.walk();
    let wildcard = |n: Node| n.kind() == "import_declaration" && java_wildcard(n);
    if removing && root.named_children(&mut c).any(wildcard) {
        return free;
    }
    let mut uses = Vec::new();
    let mut local = false;
    super::walk(tree, |n| {
        if matches!(n.kind(), "identifier" | "type_identifier")
            && src.get(n.byte_range()) == Some(name)
        {
            match java_space(n, src) {
                Some(space) => uses.push((n, space)),
                None => local |= java_local(n),
            }
        }
    });
    for (n, space) in uses {
        let unproven = || {
            let label = n.parent().is_some_and(|p| p.kind() == "switch_label");
            label || (local && space == Space::Value)
        };
        if !(removing && unproven()) && !java_hidden(n, space, src, name) {
            free[space as usize] += 1;
        }
    }
    free
}

/// How the Java identifier `n` uses its name; `None` if it is no use of a
/// name in scope: a declaration, a member of something else, a label, a key.
fn java_space(n: Node, src: &str) -> Option<Space> {
    let parent = n.parent()?;
    let is = |field| parent.child_by_field_name(field) == Some(n);
    let first = || parent.named_child(0) == Some(n);
    if n.kind() == "type_identifier" {
        return match parent.kind() {
            "type_parameter" => None,
            "scoped_type_identifier" => first().then_some(Space::Type),
            _ => Some(Space::Type),
        };
    }
    if java_receiver(n) {
        // `Codec.run()` or `codec.run()`: by convention.
        return Some(if starts_upper(n, src) {
            Space::Type
        } else {
            Space::Value
        });
    }
    match parent.kind() {
        "scoped_identifier" => (is("scope") && java_annotates(parent)).then_some(Space::Type),
        "annotation" | "marker_annotation" | "record_pattern" => Some(Space::Type),
        "method_invocation" => parent
            .child_by_field_name("object")
            .is_none()
            .then_some(Space::Method),
        "field_access"
        | "method_reference"
        | "inferred_parameters"
        | "receiver_parameter"
        | "type_pattern"
        | "record_pattern_component"
        | "labeled_statement"
        | "break_statement"
        | "continue_statement"
        | "import_declaration"
        | "package_declaration" => None,
        "lambda_expression" if is("parameters") => None,
        "element_value_pair" if is("key") => None,
        kind if kind.contains("module_d") => None,
        // Every declaration with a name of its own.
        _ => (!is("name")).then_some(Space::Value),
    }
}

/// Whether the Java identifier `n` is what a member is taken from: `n.x`,
/// `n.x()`, `n::x`. That can be a variable or a type.
fn java_receiver(n: Node) -> bool {
    n.parent().is_some_and(|p| match p.kind() {
        "method_invocation" | "field_access" => p.child_by_field_name("object") == Some(n),
        "method_reference" => p.named_child(0) == Some(n),
        _ => false,
    })
}

/// Whether the qualified name `n` is (the start of) an annotation's name.
fn java_annotates(mut n: Node) -> bool {
    while let Some(parent) = n.parent() {
        match parent.kind() {
            "scoped_identifier" => n = parent,
            kind => return matches!(kind, "annotation" | "marker_annotation"),
        }
    }
    false
}

/// Whether the Java identifier `n`, no use of its name, declares a variable
/// that isn't a field: a local, a parameter, a pattern variable.
fn java_local(n: Node) -> bool {
    let Some(parent) = n.parent() else {
        return false;
    };
    match parent.kind() {
        "variable_declarator" => !parent
            .parent()
            .is_some_and(|p| matches!(p.kind(), "field_declaration" | "constant_declaration")),
        "formal_parameter"
        | "catch_formal_parameter"
        | "inferred_parameters"
        | "lambda_expression"
        | "resource"
        | "enhanced_for_statement"
        | "instanceof_expression"
        | "type_pattern"
        | "record_pattern_component" => true,
        _ => false,
    }
}

/// Whether something in the file binds `name`, not an import, for the Java
/// use at `node`. What a class inherits can't be seen.
fn java_hidden(node: Node, space: Space, src: &str, name: &str) -> bool {
    let at = node.start_byte();
    let receiver = java_receiver(node);
    let types = receiver || space == Space::Type;
    let values = receiver || space == Space::Value;
    let methods = space == Space::Method;
    // No type parameter is an annotation.
    let generics = types && (receiver || node.kind() == "type_identifier");
    let named = |n: Node| java_named(n, src, name);
    let any = |n: Node, test: &dyn Fn(Node) -> bool| {
        let mut c = n.walk();
        let found = n.named_children(&mut c).any(test);
        found
    };
    let mut child = node;
    while let Some(scope) = child.parent() {
        let field = |f| scope.child_by_field_name(f);
        let from = |f| field(f) == Some(child);
        let params = || field("parameters").is_some_and(|p| java_params(p, src, name));
        let when = |f, truth| field(f).is_some_and(|e| java_matched(e, truth, src, name));
        let hidden = match scope.kind() {
            "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "annotation_type_declaration" => types && named(scope),
            // A component is a field and an accessor method.
            "record_declaration" => {
                (types && named(scope)) || ((values || methods) && from("body") && params())
            }
            "class_body" | "interface_body" | "annotation_type_body" | "enum_body" | "program" => {
                java_declares(scope, None, (types, values, methods), src, name)
            }
            "block" | "constructor_body" | "switch_block" => {
                java_declares(scope, Some(at), (types, values, false), src, name)
            }
            _ if !values => false,
            "method_declaration" | "constructor_declaration" | "lambda_expression" => {
                from("body") && params()
            }
            "catch_clause" => {
                from("body") && any(scope, &|n| n.kind() == "catch_formal_parameter" && named(n))
            }
            "try_with_resources_statement" => {
                from("body") && field("resources").is_some_and(|r| any(r, &named))
            }
            "resource_specification" => any(scope, &|n| n.start_byte() < at && named(n)),
            "enhanced_for_statement" => from("body") && named(scope),
            "for_statement" => {
                let init = field("init").filter(|n| n.kind() == "local_variable_declaration");
                init.is_some_and(|n| any(n, &|d| d.start_byte() < at && named(d)))
                    || (!from("init") && !from("condition") && when("condition", true))
            }
            "while_statement" => from("body") && when("condition", true),
            "if_statement" | "ternary_expression" => {
                (from("consequence") && when("condition", true))
                    || (from("alternative") && when("condition", false))
            }
            "binary_expression" => {
                let operator = field("operator").map(|o| o.kind());
                from("right")
                    && ((operator == Some("&&") && when("left", true))
                        || (operator == Some("||") && when("left", false)))
            }
            "switch_label" => child.kind() == "guard" && java_label(scope, false, src, name),
            "switch_rule" | "switch_block_statement_group" => {
                child.kind() != "switch_label"
                    && any(scope, &|n| {
                        n.kind() == "switch_label" && java_label(n, true, src, name)
                    })
            }
            _ => false,
        };
        let generic = |p: Node| {
            p.kind() == "type_parameter"
                && any(p, &|id| {
                    id.kind() == "type_identifier" && src.get(id.byte_range()) == Some(name)
                })
        };
        if hidden || (generics && field("type_parameters").is_some_and(|l| any(l, &generic))) {
            return true;
        }
        child = scope;
    }
    false
}

/// Whether the Java declaration `n` is of `name`.
fn java_named(n: Node, src: &str, name: &str) -> bool {
    n.child_by_field_name("name")
        .is_some_and(|id| src.get(id.byte_range()) == Some(name))
}

/// Whether the parameters `list` of a Java method, lambda or record have one
/// called `name`.
fn java_params(list: Node, src: &str, name: &str) -> bool {
    let is_name = |n: Node| n.kind() == "identifier" && src.get(n.byte_range()) == Some(name);
    let mut c = list.walk();
    let found = is_name(list)
        || list.named_children(&mut c).any(|p| {
            let mut c = p.walk();
            let variadic = p.kind() == "spread_parameter"
                && p.named_children(&mut c).any(|d| java_named(d, src, name));
            variadic || is_name(p) || java_named(p, src, name)
        });
    found
}

/// Whether the Java `body` (of a type, a block, a `switch` or the file)
/// declares `name` directly, as one of the wanted `(types, values, methods)`.
/// With `at`, a block's, only what is in scope at that byte counts.
fn java_declares(
    body: Node,
    at: Option<usize>,
    (types, values, methods): (bool, bool, bool),
    src: &str,
    name: &str,
) -> bool {
    let before = |n: Node| !at.is_some_and(|at| n.start_byte() >= at);
    let mut stack = vec![body];
    while let Some(outer) = stack.pop() {
        let mut c = outer.walk();
        for n in outer.named_children(&mut c) {
            let found = match n.kind() {
                "enum_body_declarations" | "switch_block_statement_group" => {
                    stack.push(n);
                    false
                }
                "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "record_declaration"
                | "annotation_type_declaration" => types && before(n) && java_named(n, src, name),
                "method_declaration" | "annotation_type_element_declaration" => {
                    methods && java_named(n, src, name)
                }
                "enum_constant" => values && java_named(n, src, name),
                "field_declaration" | "constant_declaration" | "local_variable_declaration" => {
                    let mut c = n.walk();
                    let found = values
                        && n.children_by_field_name("declarator", &mut c)
                            .any(|d| before(d) && java_named(d, src, name));
                    found
                }
                "if_statement" => {
                    values && at.is_some_and(|at| n.end_byte() <= at) && java_guards(n, src, name)
                }
                _ => false,
            };
            if found {
                return true;
            }
        }
    }
    false
}

/// Whether the Java `if` statement `n` leaves the block unless a pattern that
/// binds `name` matched: `if (!(x instanceof T name)) return;`.
fn java_guards(n: Node, src: &str, name: &str) -> bool {
    let leaves = |s: Node| {
        matches!(
            s.kind(),
            "return_statement"
                | "throw_statement"
                | "break_statement"
                | "continue_statement"
                | "yield_statement"
        )
    };
    let field = |f| n.child_by_field_name(f);
    let exits = field("consequence").is_some_and(|s| {
        let mut c = s.walk();
        let last = s
            .named_children(&mut c)
            .filter(|n| !n.kind().ends_with("comment"))
            .last();
        leaves(s) || (s.kind() == "block" && last.is_some_and(leaves))
    });
    exits
        && field("alternative").is_none()
        && field("condition").is_some_and(|e| java_matched(e, false, src, name))
}

/// Whether the Java condition `e` binds the pattern variable `name` when it
/// evaluates to `truth`.
fn java_matched(e: Node, truth: bool, src: &str, name: &str) -> bool {
    let mut stack = vec![(e, truth)];
    while let Some((e, truth)) = stack.pop() {
        let field = |f| e.child_by_field_name(f);
        match e.kind() {
            "parenthesized_expression" => {
                let mut c = e.walk();
                stack.extend(e.named_children(&mut c).map(|n| (n, truth)));
            }
            "unary_expression" if field("operator").is_some_and(|o| o.kind() == "!") => {
                stack.extend(field("operand").map(|n| (n, !truth)));
            }
            "binary_expression" => {
                let both = if truth { "&&" } else { "||" };
                if field("operator").is_some_and(|o| o.kind() == both) {
                    let sides = [field("left"), field("right")];
                    stack.extend(sides.into_iter().flatten().map(|n| (n, truth)));
                }
            }
            "instanceof_expression" if truth => {
                let pattern = field("pattern").is_some_and(|p| java_pattern(p, src, name));
                if pattern || java_named(e, src, name) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether the Java `pattern` binds the variable `name`.
fn java_pattern(pattern: Node, src: &str, name: &str) -> bool {
    let mut stack = vec![pattern];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        match n.kind() {
            "type_pattern" | "record_pattern_component" => {
                let is_name =
                    |n: Node| n.kind() == "identifier" && src.get(n.byte_range()) == Some(name);
                if n.named_children(&mut c).any(is_name) {
                    return true;
                }
            }
            "pattern" | "record_pattern" | "record_pattern_body" => {
                stack.extend(n.named_children(&mut c));
            }
            _ => {}
        }
    }
    false
}

/// Whether the Java `switch_label` `label` binds `name` by a pattern, or, with
/// `guard`, by one in its `when`.
fn java_label(label: Node, guard: bool, src: &str, name: &str) -> bool {
    let mut c = label.walk();
    let found = label.named_children(&mut c).any(|n| match n.kind() {
        "guard" => {
            guard
                && n.named_child(0)
                    .is_some_and(|e| java_matched(e, true, src, name))
        }
        _ => java_pattern(n, src, name),
    });
    found
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_with_tree;

    fn rust() -> Language {
        Language::from_name("rust").expect("the rust pack is registered")
    }

    fn java() -> Language {
        Language::from_name("java").expect("the java pack is registered")
    }

    /// Every import binding in `src`, sorted.
    fn all(lang: Language, src: &str) -> Vec<String> {
        let tree = parse_with_tree(lang, src).unwrap().tree;
        let mut out = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(n) = stack.pop() {
            bindings(lang, n, src, &mut out);
            let mut c = n.walk();
            stack.extend(n.children(&mut c));
        }
        let mut out: Vec<String> = out.into_iter().map(str::to_owned).collect();
        out.sort();
        out
    }

    #[test]
    fn names_each_language_binds() {
        let cases: &[(Language, &str, &[&str])] = &[
            (
                Language::Python,
                "import typing as t\nimport os.path\nimport a, b as c\nfrom m import (x, y as z)\nfrom n import *\nfrom . import rel\nif X:\n    import inner\n",
                &["a", "c", "inner", "os", "rel", "t", "x", "z"],
            ),
            (
                Language::TypeScript,
                "import D, { a, b as c, type T } from \"m\";\nimport * as ns from \"n\";\nimport \"side\";\nimport r = require(\"r\");\nimport type { U } from \"u\";\n",
                &["D", "T", "U", "a", "c", "ns", "r"],
            ),
            (
                Language::JavaScript,
                "import D, { a as b } from \"m\";\nimport * as ns from \"n\";\n",
                &["D", "b", "ns"],
            ),
            (
                Language::Go,
                "package p\n\nimport (\n\t\"fmt\"\n\tf \"example.com/foo\"\n\t\"gopkg.in/yaml.v3\"\n\t\"example.com/x/v2\"\n\t_ \"embed\"\n\t. \"strings\"\n\t\"example.com/go-thing\"\n)\n",
                &["f", "fmt", "v2", "x", "yaml"],
            ),
            (
                Language::Go,
                "package p\n\nimport \"example.com/x/v2\"\n\nfunc f() { x.New() }\n",
                &["x"],
            ),
            (
                Language::Go,
                "package p\n\nimport \"example.com/x/v2\"\n\nfunc f() x.T { return nil }\n",
                &["x"],
            ),
            // A parameter, a function and another import explain `core.X`.
            (
                Language::Go,
                "package p\n\nimport \"k8s.io/api/core/v1\"\n\nfunc f(core T) int { return core.Name }\n",
                &["core", "v1"],
            ),
            (
                Language::Go,
                "package p\n\nimport \"k8s.io/api/core/v1\"\n\nvar core T\n\nfunc f() int { return core.Name }\n",
                &["core", "v1"],
            ),
            (
                Language::Go,
                "package p\n\nimport (\n\t\"k8s.io/api/core/v1\"\n\t\"x.io/core\"\n)\n\nfunc f() { core.Run() }\n",
                &["core", "core", "v1"],
            ),
            (Language::Go, "package p\n\nimport \"v1\"\n", &["v1"]),
            (
                rust(),
                "use a::Codec;\npub use a::P;\nuse a::b::{self, C, d::{E, self as S}, f::G as H, /* x */ i::*};\nuse a::T as _;\nuse a::*;\nuse serde;\nuse tokio::{self, J};\nuse {k::L, m};\nuse n as o;\nuse ::q::R;\nuse crate::{s::{self}, U};\nfn f() { use v::W; }\n",
                &["C", "Codec", "E", "H", "J", "L", "P", "R", "S", "U", "W", "b", "o", "s"],
            ),
            (Language::Go, "package p\n\nimport \"a/go-x/v1\"\n", &["v1"]),
            (
                java(),
                "package a.b;\nimport c.Codec;\nimport static c.B.run;\nimport c.*;\nimport static c.B.*;\nimport c.Outer.Inner;\nimport a.b.Same;\nimport a.b.Outer.Mine;\nimport static a.b.Same.go;\nimport java.lang.String;\nimport java.lang.reflect.Method;\nimport static java.lang.Math.max;\nimport Lone;\nclass K {}\n",
                &["Codec", "Inner", "Lone", "Method", "Mine", "go", "max", "run"],
            ),
        ];
        for (lang, src, want) in cases {
            assert_eq!(all(*lang, src), *want, "{lang}");
        }
    }

    /// `x.New()` proves that `x.io/x/v2` is package `x` exactly where Go
    /// resolves that `x` to the import and not to a local.
    #[test]
    fn go_locals_hide_a_package_only_in_their_scope() {
        let cases: &[(&str, bool)] = &[
            // The package.
            ("func f() { x := x.New(); x.Run() }", true),
            ("func f() { x, err := x.New(); x.Run(err) }", true),
            ("func f() { var x = x.New(); x.Run() }", true),
            ("func f() { if x := x.New(); x.Ok() { x.Run() } }", true),
            ("func f() { for x := x.New(); x.Ok(); x.Next() {} }", true),
            ("func f() { for _, x := range x.All() { x.Run() } }", true),
            ("func f() { switch x := x.New(); x.Kind() {} }", true),
            (
                "func f() { switch x := x.New().(type) { case int: x.Run() } }",
                true,
            ),
            ("func f() { select { case x := <-x.C(): x.Run() } }", true),
            ("func f() { x := func() { x.New() }; x() }", true),
            ("func f() { { x := 1; g(x) }; x.New() }", true),
            ("func f() { func(x T) { x.Run() }(x.New()) }", true),
            ("func f(x x.T) { x.Run() }", true),
            ("func f() { v := T{x: x.New()}; v.x.Run() }", true),
            ("var q = T{x: x.New()}", true),
            ("type T struct { x x.T }", true),
            ("func (t T) x() { x.New() }", true),
            // Something else.
            ("func f() { x := y(); x.Run() }", false),
            ("func f() { L: x := y(); x.Run() }", false),
            ("func f() { var (\n\ta int\n\tx T\n)\n\tx.Run() }", false),
            ("func f() { const a, x = 1, 2; x.Run() }", false),
            (
                "func f() { if x := y(); x.Ok() { x.Run() } else { x.Stop() } }",
                false,
            ),
            (
                "func f() { for x := y(); x.Ok(); x.Next() { x.Run() } }",
                false,
            ),
            ("func f() { for _, x := range y() { x.Run() } }", false),
            (
                "func f() { switch x := y.(type) { case int: x.Run(); default: x.Stop() } }",
                false,
            ),
            ("func f() { select { case x := <-y: x.Run() } }", false),
            ("func f() { x := y(); func() { x.Run() }() }", false),
            ("func f(a, x T) { x.Run() }", false),
            ("func f(x ...T) { x.Run() }", false),
            ("func f() (x T) { x.Run(); return }", false),
            ("func (x T) f() { x.Run() }", false),
            ("func f() { x.New() }\n\nvar x T", false),
            ("func f() { x.New() }\n\nfunc x() {}", false),
            // No package has a lowercase member, so `x` is a variable.
            ("func f() { x.New() }\n\nfunc h() { x.run() }", false),
        ];
        for (code, package) in cases {
            let src = format!("package p\n\nimport \"x.io/x/v2\"\n\n{code}\n");
            assert!(
                !parse_with_tree(Language::Go, &src)
                    .unwrap()
                    .tree
                    .root_node()
                    .has_error(),
                "{code}"
            );
            let want: &[&str] = if *package { &["x"] } else { &["v2", "x"] };
            assert_eq!(all(Language::Go, &src), want, "{code}");
        }
    }

    /// Whether `name` resolves to an import somewhere in the Rust `src`.
    #[test]
    fn rust_uses_that_only_an_import_binds() {
        let cases: &[(&str, &str, bool)] = &[
            // Free.
            ("codec", "fn f() { codec::run() }", true),
            ("codec", "fn f() { let codec = 1; codec::run() }", true),
            ("codec", "fn f(codec: u8) { codec::run() }", true),
            ("now", "fn f() { let now = now(); }", true),
            ("now", "fn f() { { let now = 1; } now() }", true),
            ("now", "fn f() { g(now()); let now = 1; }", true),
            ("now", "fn f() { let now = 1; fn g() { now(); } }", true),
            ("now", "fn f() { for now in now() {} }", true),
            ("now", "fn f() { if let Some(now) = now() {} }", true),
            (
                "now",
                "fn f() { if let Some(now) = x {} else { now() } }",
                true,
            ),
            ("now", "fn f() { match x { now => 1, _ => now() } }", true),
            (
                "now",
                "fn f() { match x { y if y.any(|now| now) => now(), _ => 1 } }",
                true,
            ),
            ("now", "fn f() { g(|now| now, now) }", true),
            ("now", "fn f() { T { now } }", true),
            ("now", "fn f() { T { x: now } }", true),
            ("MAX", "fn f() { match x { MAX => 1, _ => 2 } }", true),
            ("Codec", "fn f() { match x { Codec(y) => y } }", true),
            ("Codec", "fn f() { Codec { x: 1 } }", true),
            ("Codec", "fn f<Codec>() {}\nfn g(c: Codec) {}", true),
            ("Codec", "fn f<Codec>() { fn g(c: Codec) {} }", true),
            ("Codec", "impl Codec for T {}", true),
            ("Codec", "impl<T: Codec> S<T> {}", true),
            ("Codec", "fn f() { vec![Codec::new()] }", true),
            ("Codec", "fn f() { vec![(1, [Codec])] }", true),
            ("Codec", "#[derive(Clone, Codec)]\nstruct S;", true),
            ("Codec", "#[cfg_attr(x, derive(Codec))]\nstruct S;", true),
            ("codec", "#[codec]\nfn f() {}", true),
            ("codec", "#[codec::test]\nfn f() {}", true),
            ("now", "fn f() { p!(\"{}\", now) }", true),
            ("now", "fn f() { p!(0..now) }", true),
            ("now", "fn f() { p!(now == 1) }", true),
            ("json", "fn f() { let json = 1; json!({}) }", true),
            ("json", "fn f() { let json = 1; p!(json!({})) }", true),
            (
                "Codec",
                "mod tests { use super::*; fn f(c: Codec) {} }",
                true,
            ),
            ("Codec", "mod m { use b::*; }\nfn f(c: Codec) {}", true),
            ("now", "impl S { fn now() {} }\nfn f() { now() }", true),
            ("Codec", "enum E { Codec }\nfn f(c: Codec) {}", true),
            ("now", "mod now;\nfn f() { now() }", true),
            (
                "Debug",
                "#[derive(Debug)]\nstruct S;\nimpl Debug for T {}",
                true,
            ),
            ("f64", "fn f() { f64::consts::PI }", true),
            // Bound nearer, or no use.
            ("Debug", "#[derive(Debug)]\nstruct S;", false),
            ("u32", "fn f() { u32::MAX }", false),
            ("now", "fn now() {}\nfn f() { now() }", false),
            ("Codec", "struct Codec;\nfn f(c: Codec) {}", false),
            ("Codec", "fn f(c: b::Codec) { b::Codec::new() }", false),
            ("Codec", "fn f<Codec>(c: Codec) -> Codec { c }", false),
            ("Codec", "impl<Codec> S<Codec> { fn f(c: Codec) {} }", false),
            ("Codec", "struct S<Codec> { c: Codec }", false),
            (
                "N",
                "fn f<const N: usize>() -> [u8; N] { g::<N>(N) }",
                false,
            ),
            (
                "Codec",
                "fn f() { struct Codec; g(Codec); let c: Codec; }",
                false,
            ),
            ("Codec", "fn f() { use b::*; Codec::new() }", false),
            ("Codec", "use b::*;\nfn f(c: Codec) {}", false),
            ("Codec", "use b::{c::*, D};\nfn f(c: Codec) {}", false),
            ("Codec", "use super::*;\nfn f(c: Codec) {}", false),
            ("Codec", "mod tests { use b::*; fn f(c: Codec) {} }", false),
            (
                "Codec",
                "mod tests { struct Codec; fn f(c: Codec) {} }",
                false,
            ),
            ("Codec", "enum E { Codec }\nfn f() { E::Codec }", false),
            ("Codec", "fn f(x: impl T<Codec = u8>) {}", false),
            ("now", "fn f(now: u8) { now }", false),
            ("now", "fn f(&(ref now, _): &T) { g(now) }", false),
            ("now", "fn f() { let mut now = 1; now += 1; }", false),
            ("now", "fn f() { let T { now, .. } = x; now }", false),
            ("now", "fn f() { let T { x: now } = x; now }", false),
            (
                "now",
                "fn f() { let Some(now) = x else { return }; now }",
                false,
            ),
            ("now", "fn f() { for (i, now) in x { now } }", false),
            ("now", "fn f() { if let Some(now) = x { now } }", false),
            (
                "now",
                "fn f() { if let Some(now) = x && now > 1 { now } }",
                false,
            ),
            ("now", "fn f() { while let Some(now) = x { now } }", false),
            (
                "now",
                "fn f() { match x { Some(now) if now > 1 => now, _ => 1 } }",
                false,
            ),
            (
                "now",
                "fn f() { match x { now @ 1 => now, _ => 1 } }",
                false,
            ),
            (
                "now",
                "fn f() { match x { _ if let Some(now) = y => now, _ => 1 } }",
                false,
            ),
            (
                "now",
                "fn f() { g(|now| now + 1, |now: u8| { now }) }",
                false,
            ),
            (
                "now",
                "fn f() { let now = 1; p!(\"{}\", now); g(|| now) }",
                false,
            ),
            ("now", "fn f() { x.now + x.now() }", false),
            ("now", "fn f() { T { now: 1 } }", false),
            (
                "now",
                "fn f() { p!(x.now, now = 1, T { now: 1 }, a::now) }",
                false,
            ),
            ("now", "#[serde(now)]\nfn f() {}", false),
            ("now", "fn now() {}\nmod now;", false),
            ("a", "fn f<'a>(x: &'a u8) { 'a: loop { break 'a; } }", false),
            (
                "a",
                "use a::b;\nuse {a::c, a::{d}};\nuse a::e::f as g;",
                false,
            ),
            (
                "tokio",
                "use tokio::{self, x};\nfn f() { tokio::run() }",
                false,
            ),
        ];
        for (name, src, want) in cases {
            let parsed = parse_with_tree(rust(), src).unwrap();
            assert!(!parsed.tree.root_node().has_error(), "{src}");
            let got = used_free(rust(), &parsed.tree, src, name);
            assert_eq!(got, *want, "{name}: {src}");
        }
    }

    /// Which uses a removed import leaves unbound, given the removing side.
    #[test]
    fn rust_uses_the_removing_side_does_not_explain() {
        let cases: &[(&str, &str, &str, usize)] = &[
            // It gets the name from elsewhere.
            (
                "Result",
                "fn f() -> Result<A, B> {}",
                "fn g() -> Result<A> {}",
                0,
            ),
            ("json", "fn f() { json!(1) }", "fn g() { json!(2) }", 0),
            // Its own uses are of something else.
            (
                "Codec",
                "fn f(c: a::Codec) {}",
                "fn g(c: Codec, d: Codec) {}",
                2,
            ),
            ("Codec", "fn f<Codec>(c: Codec) {}", "fn g(c: Codec) {}", 1),
            ("Codec", "fn f() { E::Codec }", "fn g(c: Codec) {}", 1),
            (
                "now",
                "fn f() { let now = 1; g(now) }",
                "fn g() { now() }",
                1,
            ),
            ("now", "impl S { fn now() {} }", "fn g() { now() }", 1),
            ("test", "#[test]\nfn f() {}", "fn g() { test() }", 1),
            (
                "Debug",
                "#[derive(Debug)]\nstruct S;",
                "impl Debug for T {}",
                1,
            ),
            (
                "now",
                "fn f() { select! { now = g() => h(now) } }",
                "fn g() { now() }",
                1,
            ),
            // When unsure whether something binds the name, it is free here;
            // `locals_rust` takes the same sources as bound.
            (
                "now",
                "fn g() {}",
                "fn f() { let p!(now) = g(); four(now) }",
                2,
            ),
            (
                "now",
                "fn g() {}",
                "fn f<const now: usize>() { fn i() { four(now) } }",
                1,
            ),
            (
                "now",
                "fn g() {}",
                "extern \"C\" { static now: u8; } fn f() { four(now) }",
                1,
            ),
            ("now", "fn g() {}", "use a::now; fn f() { four(now) }", 1),
        ];
        for (name, removing, used, want) in cases {
            let [r, u] = [removing, used].map(|s| parse_with_tree(rust(), s).unwrap().tree);
            let got = lost_uses(rust(), (&u, used), (&r, removing), name);
            assert_eq!(got, Some(*want), "{name}: {removing} / {used}");
        }
    }

    /// Whether `name` resolves to an import somewhere in the Java `src`; a
    /// `src` without a type is put in a class.
    #[test]
    fn java_uses_that_only_an_import_binds() {
        let cases: &[(&str, &str, bool)] = &[
            // Free.
            ("Codec", "void f(Codec c) {}", true),
            ("Codec", "List<Codec> f() { return null; }", true),
            ("Codec", "Codec[] f;", true),
            ("Codec", "Codec.Inner f;", true),
            ("Codec", "@Codec void f() {}", true),
            ("Codec", "@Codec(x = 1) void f() {}", true),
            ("Codec", "@Codec.Inner void f() {}", true),
            ("Codec", "@A(Codec.class) void f() {}", true),
            ("Codec", "void f() { Codec.run(); }", true),
            ("Codec", "void f() { g(Codec.X); }", true),
            ("Codec", "void f() { g(Codec::new); }", true),
            ("Codec", "void f() { g(Codec::run); }", true),
            ("Codec", "void f() { g((Codec) x); }", true),
            ("Codec", "void f() { g(x instanceof Codec); }", true),
            (
                "Codec",
                "void f() { if (x instanceof Codec(int a)) { g(a); } }",
                true,
            ),
            ("Codec", "void f() throws Codec {}", true),
            (
                "Codec",
                "void f() { try { g(); } catch (Codec e) {} }",
                true,
            ),
            ("Codec", "<T extends Codec> void f() {}", true),
            ("Codec", "<Codec> void f() {}\nvoid g(Codec c) {}", true),
            ("Codec", "<Codec> void f() {}\n@Codec void g() {}", true),
            ("Codec", "class A extends Codec {}", true),
            ("Codec", "class A extends Codec { class Codec {} }", true),
            ("Codec", "void f() { Codec c; class Codec {} }", true),
            ("Codec", "void Codec() {}\nCodec f;", true),
            ("run", "void f() { run(); }", true),
            ("run", "void f() { int run = 1; run(); }", true),
            ("run", "int run;\nvoid f() { run(); }", true),
            (
                "run",
                "class A { void run() {} }\nvoid f() { run(); }",
                true,
            ),
            ("max", "int f() { return max; }", true),
            ("max", "int f() { return max.x; }", true),
            ("max", "void f() { g(max); int max = 1; }", true),
            ("max", "void f() { { int max = 1; } g(max); }", true),
            ("max", "void f() { for (int max : max) {} }", true),
            ("max", "void f() { g(max -> 1, max); }", true),
            ("max", "@A(x = max) void f() {}", true),
            ("max", "void max() {}\nint f = max;", true),
            (
                "max",
                "void f() { if (x instanceof T max) {} else { g(max); } }",
                true,
            ),
            (
                "max",
                "void f() { if (x instanceof T max) { return; } g(max); }",
                true,
            ),
            (
                "max",
                "void f() { try (R max = x) {} catch (E e) { g(max); } }",
                true,
            ),
            ("MAX", "void f() { switch (x) { case MAX: break; } }", true),
            // Bound nearer, or no use.
            ("Codec", "class Codec {}\nvoid f(Codec c) {}", false),
            (
                "Codec",
                "record Codec() {}\nvoid f() { Codec.run(); }",
                false,
            ),
            ("Codec", "class A { enum Codec {} Codec f; }", false),
            ("Codec", "void f() { class Codec {} Codec c; }", false),
            ("Codec", "<Codec> void f(Codec c) {}", false),
            ("Codec", "class A<Codec> { Codec f; }", false),
            ("Codec", "a.Codec f;", false),
            ("Codec", "void f() { a.Codec.run(); }", false),
            ("Codec", "@a.Codec void f() {}", false),
            ("Codec", "// Codec\nString f = \"Codec\";", false),
            ("Codec", "import x.*;\nclass K { Codec f; }", false),
            ("Codec", "import static x.Y.*;\nclass K { Codec f; }", false),
            ("Codec", "import x.Codec;\nclass K { Codec f; }", false),
            (
                "Codec",
                "package a;\nimport a.Codec;\nclass K { Codec f; }",
                false,
            ),
            ("Codec", "class K { Codec f; }\nclass Codec {}", false),
            ("run", "void run() {}\nvoid f() { run(); }", false),
            ("run", "void f() { x.run(); this.run(); g(x::run); }", false),
            (
                "run",
                "void f() { new T() { void run() {} void g() { run(); } }; }",
                false,
            ),
            (
                "run",
                "enum E { A { void g() { run(); } }; static void run() {} }",
                false,
            ),
            (
                "run",
                "record R(int run) { int f() { return run() + run; } }",
                false,
            ),
            ("max", "int a, max;\nint f() { return max; }", false),
            ("max", "enum E { max; E f() { return max; } }", false),
            ("max", "interface I { int max = 1; int B = max; }", false),
            ("max", "int f(int max) { return max; }", false),
            ("max", "int f(int... max) { return max.length; }", false),
            ("max", "K(int max) { g(max); }", false),
            ("max", "void f() { int a = 1, max = 2; g(max); }", false),
            ("max", "void f() { int max = 1; g(() -> max); }", false),
            (
                "max",
                "void f() { g(max -> max, (a, max) -> max, (int max) -> { g(max); }); }",
                false,
            ),
            ("max", "void f() { for (int max : x) { g(max); } }", false),
            (
                "max",
                "void f() { for (int max = 0; max < 1; max++) { g(max); } }",
                false,
            ),
            (
                "max",
                "void f() { try { g(); } catch (E max) { g(max); } }",
                false,
            ),
            (
                "max",
                "void f() { try (R max = x; R b = g(max)) { g(max); } }",
                false,
            ),
            (
                "max",
                "void f() { if (x instanceof T max && max.y) { g(max); } }",
                false,
            ),
            (
                "max",
                "void f() { if (!(x instanceof T max)) { return; } g(max); }",
                false,
            ),
            (
                "max",
                "void f() { if (!(x instanceof T max) || max.y) {} else { g(max); } }",
                false,
            ),
            (
                "max",
                "int f() { return x instanceof P(int max, var b) ? max : 1; }",
                false,
            ),
            (
                "max",
                "void f() { while (x instanceof T max) { g(max); } }",
                false,
            ),
            (
                "max",
                "int f() { return switch (x) { case T max when max.y -> max; default -> 1; }; }",
                false,
            ),
            (
                "max",
                "void f() { switch (x) { case 1: int max; case 2: max = 1; } }",
                false,
            ),
            (
                "max",
                "void f() { max: while (true) { if (a) break max; continue max; } }",
                false,
            ),
            ("max", "@A(max = 1) void f() { g(x.max); }", false),
        ];
        for (name, code, want) in cases {
            let file = ["import", "package", "class K "].iter();
            let src = if file.clone().any(|p| code.starts_with(p)) {
                (*code).to_string()
            } else {
                format!("class K {{\n{code}\n}}\n")
            };
            let parsed = parse_with_tree(java(), &src).unwrap();
            assert!(!parsed.tree.root_node().has_error(), "{code}");
            let got = used_free(java(), &parsed.tree, &src, name);
            assert_eq!(got, *want, "{name}: {code}");
        }
    }

    /// Which uses a removed Java import leaves unbound, given the removing
    /// side.
    #[test]
    fn java_uses_the_removing_side_does_not_explain() {
        let cases: &[(&str, &str, &str, usize)] = &[
            // It gets the name from elsewhere: its package, a superclass.
            (
                "Codec",
                "class K { Codec a; }",
                "class K { Codec a, b; Codec c; }",
                0,
            ),
            (
                "run",
                "class K { void f() { run(); } }",
                "class K { void f() { run(); run(); } }",
                0,
            ),
            (
                "max",
                "class K { int f = max; }",
                "class K { int f = max; int g = max; }",
                0,
            ),
            // Its own uses are of something else, or prove nothing.
            (
                "Codec",
                "class K { a.Codec a; }",
                "class K { Codec a; Codec b; }",
                2,
            ),
            (
                "Codec",
                "class K { <Codec> void f(Codec c) {} }",
                "class K { Codec a; }",
                1,
            ),
            (
                "Codec",
                "class K { void f() { x.Codec(); } }",
                "class K { Codec a; }",
                1,
            ),
            (
                "Codec",
                "import x.*;\nclass K { Codec a; }",
                "class K { Codec a; }",
                1,
            ),
            (
                "run",
                "class K { int f = run; }",
                "class K { void f() { run(); } }",
                1,
            ),
            (
                "max",
                "class K { void f() { if (x instanceof T max) {} g(max); } }",
                "class K { int f = max; }",
                1,
            ),
            (
                "MAX",
                "class K { void f() { switch (x) { case MAX: break; } } }",
                "class K { int f = MAX; }",
                1,
            ),
            // The other side's own wildcard, which the merge may have dropped.
            (
                "Codec",
                "class K {}",
                "import x.*;\nclass K { Codec a; }",
                1,
            ),
        ];
        for (name, removing, used, want) in cases {
            let [r, u] = [removing, used].map(|s| parse_with_tree(java(), s).unwrap().tree);
            let got = lost_uses(java(), (&u, used), (&r, removing), name);
            assert_eq!(got, Some(*want), "{name}: {removing} / {used}");
        }
    }
}
