//! Refactor scanner for Go (see `scan`).
//!
//! The target is a package-level `func` (no receiver). A file sees it in one
//! of two ways:
//! - **bare**: the file is in the target's package (same directory, not an
//!   external `package x_test`), or dot-imports it. References are plain
//!   identifiers, so any other binding of the name in the file (a parameter,
//!   a local, a type, an import) refuses the refactor.
//! - **qualified**: the file imports the package (its exact import path,
//!   from the nearest `go.mod`'s `module` line when `plan` was given it,
//!   else an import path whose trailing elements are the target's
//!   directory) and refers to it as
//!   `pkg.Name`, through the import's name or alias. A local binding that
//!   shadows `pkg` refuses the refactor.
//!
//! Anything else is out of scope. A struct field or method that happens to
//! share the name is a `field_identifier` and is never touched.

use tree_sitter::Node;

use super::scan::{dir_of, List, ListItem, Scan, ScanError, Target};
use crate::Language;

pub(super) fn scan(path: &str, src: &str, target: &Target) -> Result<Option<Scan>, ScanError> {
    let parsed = crate::parse::parse_with_tree(Language::Go, src).map_err(|_| ScanError::Parse)?;
    let root = parsed.tree.root_node();
    if root.has_error() {
        return Err(ScanError::Parse);
    }
    let is_def = path == target.def_path;
    let def_dir = dir_of(target.def_path);
    let external_test =
        path.ends_with("_test.go") && package_name(root, src).is_some_and(|p| p.ends_with("_test"));
    let same_package = is_def || (dir_of(path) == def_dir && !external_test);

    let imports = imports(root, src);
    let mut quals: Vec<&str> = Vec::new();
    let mut dot = false;
    // The package's exact import path when its `go.mod` is known; else
    // any import path ending in its directory.
    let exact = target.project.go_import_path(def_dir);
    let names_target = |p: &str| match &exact {
        Some(e) => p == e,
        None => !def_dir.is_empty() && names_dir(p, def_dir),
    };
    if !same_package {
        for imp in imports.iter().filter(|i| names_target(i.path)) {
            match imp.binding {
                Binding::Dot => dot = true,
                Binding::Blank => {}
                Binding::Name(n) => quals.push(n),
            }
        }
    }
    let bare = same_package || dot;
    if !bare && quals.is_empty() {
        return Ok(None);
    }
    if bare {
        // An import binding the name (or the new name) clashes with the
        // package-level function.
        for imp in &imports {
            if let Binding::Name(n) = imp.binding {
                if n == target.name {
                    return Err(ScanError::Shadowed(imp.at));
                }
                if Some(n) == target.new_name {
                    return Err(ScanError::Collision(imp.at));
                }
            }
        }
    }

    let mut st = State {
        src,
        target,
        is_def,
        bare,
        quals: &quals,
        out: Scan::default(),
        defs: 0,
        def_at: None,
    };
    walk(root, |node, field, stack| st.visit(node, field, stack))?;

    if is_def {
        match st.defs {
            // The defining file no longer defines it (a replay after the
            // function moved): nothing to rewrite here.
            0 => return Ok(None),
            1 => {}
            _ => return Err(ScanError::NoDefinition),
        }
    }
    if let Some(new) = target.new_name {
        let exported = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_uppercase());
        if exported(new) != exported(target.name) {
            if let Some(at) = st.def_at.or(st.out.names.first().map(|r| r.start)) {
                return Err(ScanError::Unsupported(
                    at,
                    "the rename changes whether the function is exported",
                ));
            }
        }
    }
    Ok(Some(st.out))
}

/// What one import binds in the file.
#[derive(Debug, Clone, Copy)]
enum Binding<'a> {
    Name(&'a str),
    Dot,
    Blank,
}

struct Import<'a> {
    path: &'a str,
    binding: Binding<'a>,
    /// Offset of the import spec.
    at: usize,
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or("")
}

/// The name in the file's `package` clause.
fn package_name<'a>(root: Node, src: &'a str) -> Option<&'a str> {
    let mut c = root.walk();
    let clause = root
        .named_children(&mut c)
        .find(|n| n.kind() == "package_clause")?;
    let mut c = clause.walk();
    let name = clause
        .named_children(&mut c)
        .find(|n| n.kind() == "package_identifier")?;
    Some(text(name, src))
}

fn imports<'a>(root: Node, src: &'a str) -> Vec<Import<'a>> {
    let mut out = Vec::new();
    let mut c = root.walk();
    for decl in root
        .named_children(&mut c)
        .filter(|n| n.kind() == "import_declaration")
    {
        let mut specs: Vec<Node> = Vec::new();
        let mut c = decl.walk();
        for n in decl.named_children(&mut c) {
            match n.kind() {
                "import_spec" => specs.push(n),
                "import_spec_list" => {
                    let mut c = n.walk();
                    specs.extend(
                        n.named_children(&mut c)
                            .filter(|s| s.kind() == "import_spec"),
                    );
                }
                _ => {}
            }
        }
        for spec in specs {
            let Some(path) = spec
                .child_by_field_name("path")
                .map(|p| text(p, src).trim_matches(|c| c == '"' || c == '`'))
            else {
                continue;
            };
            let binding = match spec.child_by_field_name("name") {
                Some(n) if n.kind() == "package_identifier" => Binding::Name(text(n, src)),
                Some(n) if n.kind() == "dot" => Binding::Dot,
                Some(_) => Binding::Blank,
                None => match import_name(path) {
                    Some(n) => Binding::Name(n),
                    None => continue,
                },
            };
            out.push(Import {
                path,
                binding,
                at: spec.start_byte(),
            });
        }
    }
    out
}

/// The name an import binds without an alias: its path's last element,
/// skipping a major-version suffix (`example.com/mod/v2` binds `mod`).
fn import_name(path: &str) -> Option<&str> {
    let mut parts = path.rsplit('/');
    let last = parts.next()?;
    let major =
        last.len() > 1 && last.starts_with('v') && last[1..].bytes().all(|b| b.is_ascii_digit());
    let name = if major { parts.next()? } else { last };
    (!name.is_empty()).then_some(name)
}

/// The import path names the package in `dir`: its trailing elements are
/// `dir` (`example.com/m/internal/util` names `internal/util`).
fn names_dir(path: &str, dir: &str) -> bool {
    path == dir
        || path
            .strip_suffix(dir)
            .is_some_and(|head| head.ends_with('/'))
}

/// An ancestor of the visited node, with the field it sits in.
#[derive(Clone, Copy)]
struct Frame<'t> {
    node: Node<'t>,
    field: Option<&'static str>,
}

/// Pre-order walk (source order) handing each node its field name and its
/// ancestors, without recursion.
fn walk<'t>(
    root: Node<'t>,
    mut visit: impl FnMut(Node<'t>, Option<&'static str>, &[Frame<'t>]) -> Result<(), ScanError>,
) -> Result<(), ScanError> {
    let mut cursor = root.walk();
    let mut stack: Vec<Frame<'t>> = Vec::new();
    loop {
        let node = cursor.node();
        let field = cursor.field_name();
        visit(node, field, &stack)?;
        if cursor.goto_first_child() {
            stack.push(Frame { node, field });
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return Ok(());
            }
            stack.pop();
        }
    }
}

/// The identifier (with its field and ancestors) declares a name rather
/// than using one.
fn declares(field: Option<&str>, stack: &[Frame]) -> bool {
    let Some(parent) = stack.last() else {
        return false;
    };
    match parent.node.kind() {
        "function_declaration"
        | "parameter_declaration"
        | "variadic_parameter_declaration"
        | "type_parameter_declaration"
        | "var_spec"
        | "const_spec" => field == Some("name"),
        // `a, b := ..`, `for k, v := range`, `case v := <-ch`,
        // `switch v := x.(type)`; the `=` forms too, conservatively.
        "expression_list" => {
            stack.len() >= 2 && {
                let gp = stack[stack.len() - 2].node.kind();
                matches!(
                    (gp, parent.field),
                    ("short_var_declaration", Some("left"))
                        | ("range_clause", Some("left"))
                        | ("receive_statement", Some("left"))
                        | ("type_switch_statement", Some("alias"))
                )
            }
        }
        _ => false,
    }
}

/// The identifier is the key of a keyed composite-literal element
/// (`T{Name: 1}`): a struct field, since a function can't be a map key or
/// an index.
fn literal_key(stack: &[Frame]) -> bool {
    stack
        .last()
        .is_some_and(|p| p.node.kind() == "literal_element" && p.field == Some("key"))
}

struct State<'a, 's> {
    src: &'a str,
    target: &'s Target<'s>,
    is_def: bool,
    bare: bool,
    quals: &'s [&'a str],
    out: Scan,
    defs: usize,
    def_at: Option<usize>,
}

impl<'a> State<'a, '_> {
    fn visit(
        &mut self,
        node: Node,
        field: Option<&'static str>,
        stack: &[Frame],
    ) -> Result<(), ScanError> {
        let t = self.target;
        match node.kind() {
            "identifier" => {
                let s = text(node, self.src);
                let key = literal_key(stack);
                if self.bare && !key && Some(s) == t.new_name {
                    return Err(ScanError::Collision(node.start_byte()));
                }
                let declaring = declares(field, stack);
                if declaring && self.quals.contains(&s) {
                    return Err(ScanError::Shadowed(node.start_byte()));
                }
                if s != t.name || key || !self.bare {
                    return Ok(());
                }
                if declaring {
                    let parent = stack.last().map(|p| p.node);
                    match parent {
                        Some(f) if self.is_def && f.kind() == "function_declaration" => {
                            self.define(node, f)
                        }
                        _ => Err(ScanError::Shadowed(node.start_byte())),
                    }
                } else {
                    let parent = stack.last().map(|p| p.node);
                    self.reference(node, node, field, parent)
                }
            }
            "field_identifier" if !self.quals.is_empty() => {
                if text(node, self.src) != t.name || field != Some("field") {
                    return Ok(());
                }
                let Some(sel) = stack.last() else {
                    return Ok(());
                };
                if sel.node.kind() != "selector_expression" {
                    return Ok(());
                }
                let qualified = sel
                    .node
                    .child_by_field_name("operand")
                    .filter(|o| o.kind() == "identifier")
                    .is_some_and(|o| self.quals.contains(&text(o, self.src)));
                if !qualified {
                    return Ok(());
                }
                let parent = stack.len().checked_sub(2).map(|i| stack[i].node);
                self.reference(node, sel.node, sel.field, parent)
            }
            "type_identifier" | "package_identifier" if self.bare => {
                let s = text(node, self.src);
                if Some(s) == t.new_name {
                    return Err(ScanError::Collision(node.start_byte()));
                }
                let names_type = field == Some("name")
                    && stack
                        .last()
                        .is_some_and(|p| matches!(p.node.kind(), "type_spec" | "type_alias"));
                if s == t.name && names_type {
                    return Err(ScanError::Shadowed(node.start_byte()));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The definition `func Name(..)` in the defining file.
    fn define(&mut self, name: Node, func: Node) -> Result<(), ScanError> {
        self.defs += 1;
        self.def_at.get_or_insert(name.start_byte());
        self.out.names.push(name.byte_range());
        let Some(params) = func.child_by_field_name("parameters") else {
            return Err(ScanError::NoDefinition);
        };
        let mut items = Vec::new();
        let mut c = params.walk();
        for p in params.named_children(&mut c) {
            match p.kind() {
                "comment" => continue,
                "parameter_declaration" | "variadic_parameter_declaration" => {}
                _ => {
                    return Err(ScanError::Unsupported(
                        p.start_byte(),
                        "unexpected parameter",
                    ))
                }
            }
            let mut c = p.walk();
            let names: Vec<Node> = p.children_by_field_name("name", &mut c).collect();
            if names.len() > 1 && self.target.signature {
                return Err(ScanError::Unsupported(
                    p.start_byte(),
                    "grouped parameters; split them first",
                ));
            }
            items.push(ListItem {
                range: p.byte_range(),
                name: match names.as_slice() {
                    [n] => Some(text(*n, self.src).to_string()),
                    _ => None,
                },
                spread: p.kind() == "variadic_parameter_declaration",
            });
        }
        self.out.params = Some(List {
            inner: inner(params),
            items,
        });
        Ok(())
    }

    /// A use of the target: `token` is the identifier to rename, `callee`
    /// the expression denoting the function (the identifier itself, or the
    /// `pkg.Name` selector), sitting in `field` of `parent`.
    fn reference(
        &mut self,
        token: Node,
        callee: Node,
        field: Option<&'static str>,
        parent: Option<Node>,
    ) -> Result<(), ScanError> {
        self.out.names.push(token.byte_range());
        let call = parent.filter(|p| p.kind() == "call_expression" && field == Some("function"));
        let Some(args) = call.and_then(|c| c.child_by_field_name("arguments")) else {
            if self.target.signature {
                return Err(ScanError::Unsupported(
                    callee.start_byte(),
                    "used as a value, not called; its uses can't be rewritten for the new signature",
                ));
            }
            return Ok(());
        };
        if args.kind() != "argument_list" {
            if self.target.signature {
                return Err(ScanError::Unsupported(
                    args.start_byte(),
                    "unexpected argument list",
                ));
            }
            return Ok(());
        }
        // A call nested in another's arguments is fine: `super::rewrite`
        // rewrites the inner call first and composes it into the outer one.
        let mut c = args.walk();
        let items = args
            .named_children(&mut c)
            .filter(|a| a.kind() != "comment")
            .map(|a| ListItem {
                range: a.byte_range(),
                name: None,
                spread: a.kind() == "variadic_argument",
            })
            .collect();
        self.out.calls.push(List {
            inner: inner(args),
            items,
        });
        Ok(())
    }
}

/// The bytes between a list node's parentheses.
fn inner(list: Node) -> std::ops::Range<usize> {
    let r = list.byte_range();
    (r.start + 1).min(r.end)..r.end.saturating_sub(1).max(r.start)
}

#[cfg(test)]
#[path = "go_tests.rs"]
mod tests;
