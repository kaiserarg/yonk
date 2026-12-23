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

use crate::Language;
use tree_sitter::Node;

/// Push the names `node` binds, if it is an import, onto `out`.
pub(super) fn bindings<'a>(lang: Language, node: Node, src: &'a str, out: &mut Vec<&'a str>) {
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

/// Whether the file proves that `spec`, an unaliased Go import ending in
/// `/vN`, binds `name`, the element before `vN`: `name` is used as a package
/// and nothing else in the file can be what it refers to. When in doubt this
/// is false, and the import counts for both names.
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
        match child.kind() {
            "package_clause" => {}
            "import_declaration" => {
                if other_import_binds(child, spec, src, name) {
                    return false;
                }
            }
            kind => {
                let (package, other) = name_uses(child, src, name);
                // A local or parameter hides the package in its own function
                // only; a top-level declaration hides it everywhere.
                let function = matches!(kind, "function_declaration" | "method_declaration");
                let declares = kind == "function_declaration"
                    && child
                        .child_by_field_name("name")
                        .is_some_and(|n| src.get(n.byte_range()) == Some(name));
                if declares || (other && !function) {
                    return false;
                }
                proof |= package && !other;
            }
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

/// How the code under `root` uses `name`: as a package (`name.Exported`), and
/// as anything else (a local, a parameter, a declaration, `name.field`).
fn name_uses(root: Node, src: &str, name: &str) -> (bool, bool) {
    let (mut package, mut other) = (false, false);
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        let is_name = || src.get(n.byte_range()) == Some(name);
        match n.kind() {
            "package_identifier" => package |= is_name(),
            "identifier" | "type_identifier" if is_name() => {
                let exported = n
                    .parent()
                    .filter(|p| p.kind() == "selector_expression")
                    .filter(|p| p.child_by_field_name("operand") == Some(n))
                    .and_then(|p| p.child_by_field_name("field"))
                    .and_then(|f| src.get(f.byte_range()))
                    .is_some_and(|f| f.starts_with(char::is_uppercase));
                package |= exported;
                other |= !exported;
            }
            _ => {
                let mut c = n.walk();
                stack.extend(n.named_children(&mut c));
            }
        }
    }
    (package, other)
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
            (Language::Go, "package p\n\nimport \"a/go-x/v1\"\n", &["v1"]),
        ];
        for (lang, src, want) in cases {
            assert_eq!(all(*lang, src), *want, "{lang}");
        }
    }
}
