//! A TS/JS variable one side makes `const` while the other adds a write to
//! it: the texts merge clean, and the merged code does not compile or throws
//! when it gets there (bead yonk-54ifs).
//!
//! Names are resolved by scope within one version, and a write is bad when
//! the innermost binding of its name is a `const`. A name is reported when the
//! merged file has a bad write and base and both sides have none. Every doubt
//! means no finding: two bindings of a name in one scope, a write in a `with`
//! or a namespace (either may bind any name), or a file with a syntax error.
//!
//! The kind is [`FindingKind::MissingField`], the one for code out of step
//! with a changed declaration: the merge acts on a `BrokenReference` as if the
//! name were gone, and `--fix` on an `ArityMismatch`.

use super::{
    node_field, unwrapped, uses_ts, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE,
    MERGED, OURS, THEIRS,
};
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// A name with more bindings times writes than this (minified code) is not
/// looked at.
const MAX_LOOKUPS: usize = 1_000_000;
/// The longest write a message quotes, in characters.
const MAX_SNIPPET: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files {
        // A merge that took one side whole added nothing of its own.
        if !uses_ts(f.lang)
            || f.src[MERGED] == f.src[OURS]
            || f.src[MERGED] == f.src[THEIRS]
            || !(0..4).all(|v| f.tree_ok(v))
        {
            continue;
        }
        let scans: [OnceCell<Option<Scan>>; 4] = Default::default();
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            if may_make_const(f.src[BASE], f.src[side.version()]) {
                check_side(f, side, &scans, out);
            }
        }
    }
}

/// Report the writes to variables of `f` that `side` made `const`. `scans`
/// holds the versions scanned so far.
fn check_side<'a>(
    f: &FileAnalysis<'a>,
    side: MergeSide,
    scans: &[OnceCell<Option<Scan<'a>>>; 4],
    out: &mut Vec<Finding>,
) -> Option<()> {
    let get = |v: usize| {
        scans[v]
            .get_or_init(|| Some(scan(&*f.tree(v)?, f.src[v])))
            .as_ref()
    };
    let (x, y) = (get(side.version())?, get(side.other().version())?);
    let base = get(BASE)?;
    let [in_base, in_x, in_y] = [base, x, y].map(Scan::counts);
    let names: BTreeSet<&str> = in_base
        .iter()
        .filter(|&(name, b)| {
            let [x, y] = [&in_x, &in_y].map(|side| side.get(name).copied().unwrap_or_default());
            x.constant > b.constant && x.mutable < b.mutable && y.mutable >= b.mutable
        })
        .map(|(&name, _)| name)
        .collect();
    if names.is_empty() {
        return None;
    }
    let merged = get(MERGED)?;
    for name in names {
        let Some(bad) = merged.bad_writes(name).filter(|bad| !bad.is_empty()) else {
            continue;
        };
        let sound = |s: &Scan| s.bad_writes(name).is_some_and(|bad| bad.is_empty());
        if ![base, x, y].into_iter().all(sound) {
            continue;
        }
        let count = |s: &Scan, text: &str| {
            let same = |w: &&Write| w.name == name && w.text == text;
            s.writes.iter().filter(same).count()
        };
        let Some(write) = bad
            .into_iter()
            .find(|w| count(y, w.text) > count(x, w.text))
        else {
            continue;
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} made `{name}` a `const`, but {} added `{}`",
                side.name(),
                side.other().name(),
                snippet(write.text)
            ),
        });
    }
    Some(())
}

/// Whether the lines changed from `base` to `side` can turn a `let` or `var`
/// into a `const`. Reads only the text, so that a merge without such a change
/// costs no parse and no walk.
fn may_make_const(base: &str, side: &str) -> bool {
    if base == side {
        return false;
    }
    // How much more often `side` has each line that declares something.
    let mut lines: HashMap<&str, (isize, Keywords)> = HashMap::new();
    for (text, step) in [(base, -1), (side, 1)] {
        for line in text.lines() {
            let keywords = Keywords::of(line);
            if keywords.constant || keywords.mutable {
                lines.entry(line.trim()).or_insert((0, keywords)).0 += step;
            }
        }
    }
    lines.values().any(|(n, k)| *n > 0 && k.constant)
        && lines.values().any(|(n, k)| *n < 0 && k.mutable)
}

/// Which declaring words a line has.
struct Keywords {
    constant: bool,
    mutable: bool,
}

impl Keywords {
    fn of(line: &str) -> Self {
        let has = |word: &str| {
            line.match_indices(word).any(|(at, _)| {
                let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
                let before = line.get(..at).and_then(|s| s.chars().next_back());
                let after = line.get(at + word.len()..).and_then(|s| s.chars().next());
                !before.is_some_and(part) && !after.is_some_and(part)
            })
        };
        Keywords {
            constant: has("const"),
            mutable: has("let") || has("var"),
        }
    }
}

/// A write as a message shows it: on one line, and cut if it is long.
fn snippet(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_SNIPPET) {
        Some((end, _)) => format!("{}...", line.get(..end).unwrap_or_default()),
        None => line,
    }
}

/// How a name is bound.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Const,
    /// `let` or `var`.
    Mutable,
    /// A parameter, an import, a function, a class or the like.
    Other,
}

/// How many bindings of a name a version has.
#[derive(Clone, Copy, Default)]
struct Counts {
    constant: usize,
    mutable: usize,
}

/// An assignment to a variable, not to a property of it.
struct Write<'a> {
    name: &'a str,
    at: usize,
    /// The expression, or the head of a `for (x of xs)`.
    text: &'a str,
}

/// What one version binds and writes.
#[derive(Default)]
struct Scan<'a> {
    /// Each name bound, with the scope it is bound in.
    bindings: Vec<(&'a str, Range<usize>, Binding)>,
    writes: Vec<Write<'a>>,
    /// Code in which any name may have a binding that is not seen here.
    barriers: Vec<Range<usize>>,
}

impl<'a> Scan<'a> {
    fn counts(&self) -> HashMap<&'a str, Counts> {
        let mut out: HashMap<&'a str, Counts> = HashMap::new();
        for &(name, _, binding) in &self.bindings {
            let counts = out.entry(name).or_default();
            match binding {
                Binding::Const => counts.constant += 1,
                Binding::Mutable => counts.mutable += 1,
                Binding::Other => {}
            }
        }
        out
    }

    /// The writes of `name` that surely hit a `const`, in order; `None` if
    /// there is too much to look up.
    fn bad_writes(&self, name: &str) -> Option<Vec<&Write<'a>>> {
        let scopes: Vec<(&Range<usize>, Binding)> = self
            .bindings
            .iter()
            .filter(|b| b.0 == name)
            .map(|(_, scope, binding)| (scope, *binding))
            .chain(self.barriers.iter().map(|b| (b, Binding::Other)))
            .collect();
        let writes: Vec<&Write> = self.writes.iter().filter(|w| w.name == name).collect();
        if scopes.len().saturating_mul(writes.len()) > MAX_LOOKUPS {
            return None;
        }
        let bad = |w: &&Write| {
            // Scopes nest, so the smallest one around the write is innermost.
            let around = || scopes.iter().filter(|(scope, _)| scope.contains(&w.at));
            let Some(inner) = around().map(|(scope, _)| scope.len()).min() else {
                return false;
            };
            let mut bound = around().filter(|(scope, _)| scope.len() == inner);
            bound.next().is_some_and(|b| b.1 == Binding::Const) && bound.next().is_none()
        };
        Some(writes.into_iter().filter(bad).collect())
    }
}

/// The scopes around the node a walk is at.
#[derive(Default)]
struct Scopes(Vec<(Range<usize>, bool)>);

impl Scopes {
    /// Of a `let`, `const`, class or enum.
    fn block(&self) -> Range<usize> {
        self.0.last().map_or(0..usize::MAX, |s| s.0.clone())
    }

    /// Of a `var`.
    fn function(&self) -> Range<usize> {
        let function = self.0.iter().rev().find(|s| s.1);
        function.map_or(0..usize::MAX, |s| s.0.clone())
    }
}

/// Everything `tree` binds and writes.
fn scan<'a>(tree: &Tree, src: &'a str) -> Scan<'a> {
    let mut out = Scan::default();
    let mut scopes = Scopes::default();
    // Where the last `declare ..` ends.
    let mut ambient = 0;
    let mut names = Vec::new();
    walk(tree, |node| {
        // A keyword can have the kind of the node it starts: `function`.
        if !node.is_named() {
            return;
        }
        let start = node.start_byte();
        while scopes.0.last().is_some_and(|(s, _)| s.end <= start) {
            scopes.0.pop();
        }
        let kind = node.kind();
        let field = |name| node.child_by_field_name(name);
        // The names a function declares are bound around it.
        if matches!(
            kind,
            "function_declaration" | "generator_function_declaration" | "function_signature"
        ) {
            // Visible outside its block in sloppy mode.
            for scope in [scopes.block(), scopes.function()] {
                targets(field("name"), src, &mut names);
                bind(&mut out, &mut names, &scope, Binding::Other);
            }
        }
        let function = kind == "program" || is_function(kind);
        if function || is_block(kind) {
            scopes.0.push((node.byte_range(), function));
        }
        let mut c = node.walk();
        let (scope, binding) = match kind {
            "ambient_declaration" => {
                ambient = ambient.max(node.end_byte());
                return;
            }
            "with_statement" => {
                out.barriers.push(node.byte_range());
                return;
            }
            "internal_module" | "module" => {
                out.barriers.push(node.byte_range());
                let mut name = field("name");
                while let Some(n) = name.filter(|n| n.kind() == "nested_identifier") {
                    name = n.named_child(0);
                }
                targets(name, src, &mut names);
                (scopes.block(), Binding::Other)
            }
            "lexical_declaration" | "using_declaration" | "variable_declaration" => {
                for d in node.named_children(&mut c) {
                    if d.kind() == "variable_declarator" {
                        targets(d.child_by_field_name("name"), src, &mut names);
                    }
                }
                match (kind, node_field(node, "kind", src)) {
                    ("variable_declaration", _) => (scopes.function(), Binding::Mutable),
                    ("lexical_declaration", Some("const")) => (scopes.block(), Binding::Const),
                    ("lexical_declaration", Some("let")) => (scopes.block(), Binding::Mutable),
                    _ => (scopes.block(), Binding::Other),
                }
            }
            "for_in_statement" => {
                targets(field("left"), src, &mut names);
                match field("kind").map(|k| k.kind()) {
                    Some("const") => (scopes.block(), Binding::Const),
                    Some("let") => (scopes.block(), Binding::Mutable),
                    Some("var") => (scopes.function(), Binding::Mutable),
                    Some(_) => (scopes.block(), Binding::Other),
                    None => {
                        let end = field("body").map_or(node.end_byte(), |b| b.start_byte());
                        write(&mut out, &mut names, src, start..end);
                        return;
                    }
                }
            }
            "assignment_expression" | "augmented_assignment_expression" => {
                targets(field("left"), src, &mut names);
                write(&mut out, &mut names, src, node.byte_range());
                return;
            }
            "update_expression" => {
                targets(field("argument"), src, &mut names);
                write(&mut out, &mut names, src, node.byte_range());
                return;
            }
            // TypeScript; the label of a tuple's element is a `name`.
            "required_parameter" | "optional_parameter" => {
                targets(field("pattern"), src, &mut names);
                (scopes.block(), Binding::Other)
            }
            // JavaScript; TypeScript's children are the nodes above, which
            // are no patterns.
            "formal_parameters" => {
                for p in node.named_children(&mut c) {
                    targets(Some(p), src, &mut names);
                }
                (scopes.block(), Binding::Other)
            }
            "arrow_function" | "catch_clause" => {
                targets(field("parameter"), src, &mut names);
                (scopes.block(), Binding::Other)
            }
            // A named expression binds its name in itself.
            "function_expression" | "function" | "generator_function" => {
                targets(field("name"), src, &mut names);
                (scopes.block(), Binding::Other)
            }
            "class" => {
                targets(field("name"), src, &mut names);
                (node.byte_range(), Binding::Other)
            }
            "class_declaration" | "abstract_class_declaration" | "enum_declaration" => {
                targets(field("name"), src, &mut names);
                (scopes.block(), Binding::Other)
            }
            "import_specifier" => {
                targets(field("alias").or_else(|| field("name")), src, &mut names);
                (scopes.block(), Binding::Other)
            }
            "import_clause" | "namespace_import" | "import_require_clause" | "import_alias" => {
                let name = node
                    .named_children(&mut c)
                    .find(|n| n.kind() == "identifier");
                targets(name, src, &mut names);
                (scopes.block(), Binding::Other)
            }
            _ => return,
        };
        let binding = if start < ambient {
            Binding::Other
        } else {
            binding
        };
        bind(&mut out, &mut names, &scope, binding);
    });
    out
}

/// Bind `names` in `scope`, which empties them.
fn bind<'a>(
    out: &mut Scan<'a>,
    names: &mut Vec<(&'a str, usize)>,
    scope: &Range<usize>,
    binding: Binding,
) {
    let bound = names.drain(..).map(|(n, _)| (n, scope.clone(), binding));
    out.bindings.extend(bound);
}

/// Note a write of `names` by the code at `range`, which empties them.
fn write<'a>(
    out: &mut Scan<'a>,
    names: &mut Vec<(&'a str, usize)>,
    src: &'a str,
    range: Range<usize>,
) {
    let text = src.get(range).unwrap_or_default().trim();
    let writes = names.drain(..).map(|(name, at)| Write { name, at, text });
    out.writes.extend(writes);
}

/// Add the variables that `pattern` binds or assigns to `out`, with their
/// offsets. Its default values and keys are neither, nor is `a.b` or `a[b]`.
fn targets<'a>(pattern: Option<Node>, src: &'a str, out: &mut Vec<(&'a str, usize)>) {
    let mut patterns: Vec<Node> = pattern.into_iter().collect();
    while let Some(p) = patterns.pop() {
        let p = unwrapped(p);
        match p.kind() {
            "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
                out.extend(src.get(p.byte_range()).map(|name| (name, p.start_byte())));
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                patterns.extend(p.child_by_field_name("left"));
            }
            "pair_pattern" => patterns.extend(p.child_by_field_name("value")),
            "array_pattern" | "object_pattern" | "rest_pattern" => {
                let mut c = p.walk();
                patterns.extend(p.named_children(&mut c));
            }
            _ => {}
        }
    }
}

/// Whether a node of this kind is the scope of the `var`s in it.
fn is_function(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
            | "class_static_block"
    )
}

/// Whether a node of this kind is a scope, but not of the `var`s in it. The
/// types and signatures are the scope of their parameters.
fn is_block(kind: &str) -> bool {
    matches!(
        kind,
        "statement_block"
            | "switch_body"
            | "for_statement"
            | "for_in_statement"
            | "catch_clause"
            | "function_type"
            | "constructor_type"
            | "function_signature"
            | "method_signature"
            | "abstract_method_signature"
            | "call_signature"
            | "construct_signature"
    )
}

#[cfg(test)]
mod tests {
    use super::{may_make_const, snippet};

    /// Without such a change nothing is parsed or walked.
    #[test]
    fn only_a_new_const_for_a_let_or_var_passes_the_text_gate() {
        for (base, side, want) in [
            ("let a = 1;\n", "const a = 1;\n", true),
            ("  var a = 1;\n", "const a = 1;\n", true),
            ("for (let a of b) {}\n", "for (const a of b) {}\n", true),
            // The same lines stand elsewhere in the file.
            (
                "let a;\nlet a;\nconst a;\n",
                "let a;\nconst a;\nconst a;\n",
                true,
            ),
            ("let a = 1;\n", "let a = 1;\n", false),
            ("let a = 1;\n", "  let a = 1;\n", false),
            ("let a = 1;\n", "let a = 1;\nconst b = 1;\n", false),
            ("let a = 1;\nf();\n", "f();\n", false),
            ("const a = 1;\n", "let a = 1;\n", false),
            ("outlet(a);\n", "constant(a);\n", false),
            ("é.let_(1);\n", "const é = 1;\n", false),
        ] {
            assert_eq!(may_make_const(base, side), want, "{base:?} -> {side:?}");
        }
    }

    #[test]
    fn a_snippet_is_one_short_line() {
        assert_eq!(snippet("a  =\n\tb"), "a = b");
        assert_eq!(snippet(&"é".repeat(60)), "é".repeat(60));
        assert_eq!(snippet(&"é".repeat(61)), format!("{}...", "é".repeat(60)));
    }
}
