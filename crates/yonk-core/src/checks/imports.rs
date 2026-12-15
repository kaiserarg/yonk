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
//!   (`example.com/yaml.v3` -> `yaml`, `x/v2` -> `x`); `.` and `_` bind
//!   nothing.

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
                if let Some(name) = path.and_then(go_package) {
                    out.push(name);
                }
            }
        },
        _ => {}
    }
}

/// The package name Go assumes for an import path literal (`"a/b/c"` ->
/// `c`), skipping a major-version element (`/v2`) and a `.vN` suffix
/// (`yaml.v3`). `None` when that is no identifier (`go-yaml`).
fn go_package(lit: &str) -> Option<&str> {
    let path = lit.trim_matches(|c| c == '"' || c == '`');
    let mut parts = path.rsplit('/');
    let mut last = parts.next()?;
    let is_version =
        |s: &str| s.len() > 1 && s.starts_with('v') && s[1..].bytes().all(|b| b.is_ascii_digit());
    if is_version(last) {
        last = parts.next()?;
    }
    if let Some((head, tail)) = last.rsplit_once('.') {
        if is_version(tail) {
            last = head;
        }
    }
    is_ident(last).then_some(last)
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
                &["f", "fmt", "x", "yaml"],
            ),
        ];
        for (lang, src, want) in cases {
            assert_eq!(all(*lang, src), *want, "{lang}");
        }
    }
}
