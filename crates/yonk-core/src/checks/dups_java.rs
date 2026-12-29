//! A local variable or parameter of a Java method that the merged file
//! declares while one of the same name is still in scope, though base and both
//! sides do that nowhere: each side added one, on different lines. The texts
//! merge clean and the result doesn't compile (bead yonk-1lp83.175).
//!
//! The locals, `for` variables, resources, `catch` and lambda parameters of a
//! method clash with each other and with the method's parameters, in the same
//! block or an outer one. So does a pattern variable (`o instanceof T h`) with
//! a local or parameter in scope where it stands, also from inside a lambda's
//! body. Left alone: sibling blocks, `for` headers and
//! lambdas; the body of an anonymous or local class, which may reuse a name of
//! the method around it; fields; and a name that base or a side already
//! declares twice in one scope.
//!
//! The changed lines decide whether to look at all: both sides must have added
//! a line that may declare the same name. Then the merged tree is walked once,
//! and the other three only if it has a clash.
//!
//! Still missed: a local or parameter declared while a pattern variable is in
//! scope, and two pattern variables, as the scope of a pattern variable depends
//! on control flow; the variables of record patterns (`o instanceof R(T h)`)
//! and of `case T h`; a local of a compact constructor against a
//! record component; a declaration one side moved without changing its line;
//! any file with a syntax error in one of its versions; and further clashes of
//! a name already reported in that file.

use super::{walk, FileAnalysis, Finding, FindingKind, RepoFiles, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Words that can stand where [`declarable`] looks for a name, but are none.
const KEYWORDS: [&str; 20] = [
    "boolean", "break", "byte", "char", "class", "continue", "default", "do", "double", "else",
    "false", "float", "int", "long", "null", "return", "short", "super", "this", "true",
];

/// A declaration of a name that is still in scope. Lines are 1-based.
#[derive(Clone, Copy)]
struct Clash {
    line: usize,
    /// The line of the declaration still in scope.
    earlier: usize,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    _opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    for f in files.iter().filter(|f| f.lang.name() == "java") {
        let [base, ours, theirs, merged] = [BASE, OURS, THEIRS, MERGED].map(|v| f.src[v]);
        // The merge took one side whole: it added nothing of its own.
        if merged == ours || merged == theirs || ours == base || theirs == base {
            continue;
        }
        // A recovered syntax error can move the end of a block.
        if !(0..4).all(|v| f.tree_ok(v)) {
            continue;
        }
        let names = added_by_both(base, ours, theirs);
        if names.is_empty() {
            continue;
        }
        let clashing = |v: usize| f.tree(v).map(|t| clashes(&t, f.src[v], &names));
        let Some(mut found) = clashing(MERGED) else {
            continue;
        };
        for v in [BASE, OURS, THEIRS] {
            if found.is_empty() {
                break;
            }
            match clashing(v) {
                Some(before) => found.retain(|name, _| !before.contains_key(name)),
                None => found.clear(),
            }
        }
        for (name, Clash { line, earlier }) in found {
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: name.to_string(),
                side: None,
                message: format!(
                    "line {line} of the merged file declares `{name}`, but the `{name}` of line {earlier} is still in scope: together the two sides' changes declare it twice, which doesn't compile"
                ),
            });
        }
    }
}

/// The names that may be declared on a line `ours` added and on one `theirs`
/// added. A side added a line if it has it more often than `base`, which may
/// have the same declaration in another method.
fn added_by_both<'a>(base: &str, ours: &'a str, theirs: &'a str) -> HashSet<&'a str> {
    let mut before: HashMap<&str, usize> = HashMap::new();
    for line in base.lines() {
        *before.entry(line).or_insert(0) += 1;
    }
    let added = |side: &'a str| {
        let mut names = HashSet::new();
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for line in side.lines() {
            let n = seen.entry(line).or_insert(0);
            *n += 1;
            if *n > before.get(line).copied().unwrap_or(0) {
                names.extend(declarable(line));
            }
        }
        names
    };
    let mut names = added(ours);
    if !names.is_empty() {
        let other = added(theirs);
        names.retain(|name| other.contains(name));
    }
    names
}

/// The words of `line` that may be the name of a declaration, by what follows
/// them. An operator can only follow a pattern variable: `o instanceof T h && x`.
fn declarable(line: &str) -> impl Iterator<Item = &str> {
    let mut rest = line;
    let mut pattern = false;
    std::iter::from_fn(move || loop {
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let (_, from) = rest.split_at_checked(rest.find(is_word)?)?;
        let end = from.find(|c| !is_word(c)).unwrap_or(from.len());
        let (word, after) = from.split_at_checked(end)?;
        rest = after;
        pattern |= word == "instanceof";
        let after = after.trim_start();
        let ends_name = after.is_empty()
            || after.starts_with(['=', ';', ':', ',', ')', '[', '/'])
            || after.starts_with("->")
            || (pattern && after.starts_with(['&', '|', '^', '?', '!']));
        if ends_name
            && word != "_"
            && !word.starts_with(|c: char| c.is_ascii_digit())
            && !KEYWORDS.contains(&word)
        {
            return Some(word);
        }
    })
}

/// A part of the file that names are declared in.
struct Scope<'a> {
    /// The byte offset it ends at.
    end: usize,
    /// The body of a class, whose methods may reuse the names around it.
    class: bool,
    /// Each name with its line and the byte offset it is in scope from.
    names: Vec<(&'a str, usize, usize)>,
}

/// The scopes around the node being visited, outermost first.
struct Scopes<'a, 'n> {
    src: &'a str,
    /// The only names to look at.
    names: &'n HashSet<&'a str>,
    open: Vec<Scope<'a>>,
    found: BTreeMap<&'a str, Clash>,
}

impl<'a> Scopes<'a, '_> {
    /// Record a clash if the name `node` declares is already in scope. If not,
    /// return the name and its line, unless it is none to look at.
    fn check(&mut self, node: Node) -> Option<(&'a str, usize)> {
        // `_` declares nothing and is a node of another kind.
        if node.kind() != "identifier" {
            return None;
        }
        let name = self.src.get(node.byte_range())?;
        if !self.names.contains(name) {
            return None;
        }
        let line = node.start_position().row + 1;
        let earlier = self
            .open
            .iter()
            .rev()
            .take_while(|s| !s.class)
            .flat_map(|s| &s.names)
            .find(|&&(n, _, since)| n == name && since <= node.start_byte())
            .map(|&(_, earlier, _)| earlier);
        if let Some(earlier) = earlier {
            self.found.entry(name).or_insert(Clash { line, earlier });
            return None;
        }
        Some((name, line))
    }

    /// Declare the name `node` in the innermost scope, from byte `from` on.
    fn declare(&mut self, node: Node, from: usize) {
        let Some((name, line)) = self.check(node) else {
            return;
        };
        if let Some(scope) = self.open.last_mut().filter(|s| !s.class) {
            scope.names.push((name, line, from));
        }
    }

    /// Declare the `name` of `node`, if it has one.
    fn declare_name_of(&mut self, node: Node) {
        if let Some(name) = node.child_by_field_name("name") {
            self.declare(name, node.start_byte());
        }
    }

    /// Declare the parameters of a method, constructor or lambda.
    fn declare_parameters(&mut self, function: Node) {
        let Some(list) = function.child_by_field_name("parameters") else {
            return;
        };
        // `h -> ...`
        self.declare(list, list.start_byte());
        let mut c = list.walk();
        for parameter in list.named_children(&mut c) {
            match parameter.kind() {
                "formal_parameter" => self.declare_name_of(parameter),
                "spread_parameter" => {
                    let mut c = parameter.walk();
                    parameter
                        .named_children(&mut c)
                        .filter(|n| n.kind() == "variable_declarator")
                        .for_each(|n| self.declare_name_of(n));
                }
                // `(g, h) -> ...`
                _ => self.declare(parameter, parameter.start_byte()),
            }
        }
    }
}

/// The names of `names` that `tree` declares while they are in scope, each
/// with its first such place, in one walk.
fn clashes<'a>(tree: &Tree, src: &'a str, names: &HashSet<&'a str>) -> BTreeMap<&'a str, Clash> {
    let mut scopes = Scopes {
        src,
        names,
        open: Vec::new(),
        found: BTreeMap::new(),
    };
    walk(tree, |node| {
        if !node.is_named() {
            return;
        }
        while scopes
            .open
            .last()
            .is_some_and(|s| s.end <= node.start_byte())
        {
            scopes.open.pop();
        }
        let kind = node.kind();
        let class = matches!(
            kind,
            "class_body"
                | "interface_body"
                | "enum_body"
                | "annotation_type_body"
                | "record_declaration"
        );
        let end = match kind {
            "method_declaration"
            | "constructor_declaration"
            | "compact_constructor_declaration"
            | "lambda_expression"
            | "block"
            | "constructor_body"
            // The groups of `case X:` share one scope.
            | "switch_block"
            | "switch_rule"
            | "for_statement"
            | "enhanced_for_statement"
            | "catch_clause" => Some(node.end_byte()),
            // `catch` and `finally` don't see the resources.
            "try_with_resources_statement" => {
                node.child_by_field_name("body").map(|b| b.end_byte())
            }
            _ => class.then(|| node.end_byte()),
        };
        if let Some(end) = end {
            scopes.open.push(Scope {
                end,
                class,
                names: Vec::new(),
            });
        }
        match kind {
            "method_declaration" | "constructor_declaration" | "lambda_expression" => {
                scopes.declare_parameters(node);
            }
            "catch_formal_parameter" | "resource" => scopes.declare_name_of(node),
            "enhanced_for_statement" => {
                // The expression after the colon doesn't see the variable.
                if let (Some(name), Some(body)) = (
                    node.child_by_field_name("name"),
                    node.child_by_field_name("body"),
                ) {
                    scopes.declare(name, body.start_byte());
                }
            }
            // One declarator at a time: `int g = f(h -> 1), h = 2;` is fine.
            "variable_declarator"
                if node
                    .parent()
                    .is_some_and(|p| p.kind() == "local_variable_declaration") =>
            {
                scopes.declare_name_of(node);
            }
            // Only looked up, never declared: where a pattern variable is in
            // scope depends on control flow.
            "instanceof_expression" => {
                if let Some(name) = node.child_by_field_name("name") {
                    scopes.check(name);
                }
            }
            _ => {}
        }
    });
    scopes.found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_name_both_sides_may_declare_passes_the_gate() {
        let base = "int a = 1;\nint b = 2;\nint c = 3;\nint d = 4;\n";
        // What ours puts after `a`, theirs after `c`, and the names left.
        let cases: [(&str, &str, &[&str]); 16] = [
            ("int h = 1;", "int h = 2;", &["h"]),
            ("int h;", "for (T h : hs) {", &["h"]),
            ("void f(int h) {", "g(h -> 1);", &["h"]),
            ("int h[];", "int h // why", &["h"]),
            ("int x = 1, h = 2;", "void f(int x, T h) {", &["h", "x"]),
            ("int größe = 1;", "int größe = 2;", &["größe"]),
            // The same line as one of base, once more on each side.
            ("int b = 2;", "int b = 2;", &["b"]),
            ("f();", "g();", &[]),
            ("int g = 1;", "int h = 1;", &[]),
            ("int[] g = x();", "int[] h = y();", &[]),
            ("int _ = 1;", "int _ = 2;", &[]),
            ("int h = 1;", "h.run();", &[]),
            ("int h = 1;", "if (o instanceof T h && h.ok()) {", &["h"]),
            ("int h = 1;", "if (h && g()) {", &[]),
            ("int h = 1;", "", &[]),
            ("", "int h = 1;", &[]),
        ];
        for (one, two, want) in cases {
            let ours = base.replace("int b = 2;\n", &format!("{one}\nint b = 2;\n"));
            let theirs = base.replace("int d = 4;\n", &format!("{two}\nint d = 4;\n"));
            let mut got: Vec<_> = added_by_both(base, &ours, &theirs).into_iter().collect();
            got.sort_unstable();
            assert_eq!(got, want, "{one} / {two}");
        }
    }
}
