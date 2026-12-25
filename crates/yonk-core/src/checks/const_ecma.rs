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
//! The same for a TypeScript constant one side makes `as const` while the
//! other adds a write to a property of it (bead yonk-1lp83.174): `s.n = 2`,
//! `s.n++`, `delete s.n`, `[s.n] = xs` or `for (s.n of xs)`, in the same file
//! or in one that imports `s` by name through a relative path ([`as_const`]),
//! or its whole module: `a.s.n = 2` with `import * as a` (bead yonk-1lp83.267).
//! So is a call of a method that a read-only array lacks ([`MUTATORS`]) on a
//! property that is an array literal: `s.xs.push(3)`. Again every doubt means
//! no finding:
//!
//! - The constant is declared once, alone in its statement at the top level of
//!   its file, without a type annotation, as an object literal in all four
//!   versions ([`literal`]). An object in it with a spread, a key that can't be
//!   read or a repeated key has no known properties.
//! - Nothing else may bind the name around the write, and nothing before it may
//!   have narrowed the object to a type that can be written ([`prop_writes`]).
//! - For a call, the property is an array literal with an element in all four
//!   versions, and nothing before the call may have narrowed the array either
//!   (`Array.isArray(s.xs)`). An empty one may be a `never[]`, which takes no
//!   element anyway, and `as const satisfies T` can keep an array writable.
//! - The side that added `as const` has no such write itself.
//!
//! `delete s.n` is reported although strict TypeScript rejects it without
//! `as const` too.
//!
//! Not reported: writes in JavaScript, constants that are not at the top level
//! or have an annotation, several constants in one statement, `<const>{ .. }`,
//! writes to elements of arrays (`s.xs[0] = 1`) or to their `length`, calls
//! written `s.xs["push"](1)` or with a `?.`, methods, accessors and number keys,
//! imports by default, by `import a = require("./a")`, through a barrel file or
//! a path alias, a file that imports itself as a namespace, a write after a
//! call with the object as an argument or a comparison of it (either may be a
//! type guard), any write in a file with a `@ts-ignore` or the like, and files
//! the merge did not change.
//!
//! The kind is [`FindingKind::MissingField`], the one for code out of step
//! with a changed declaration: the merge acts on a `BrokenReference` as if the
//! name were gone, and `--fix` on an `ArityMismatch`.

use super::keys_ecma::resolves_to;
use super::{
    count, enum_member_name, mentions, node_field, plain_string, unwrapped, uses_ts, walk,
    FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// A name with more bindings times writes than this (minified code) is not
/// looked at.
const MAX_LOOKUPS: usize = 1_000_000;
/// The longest write a message quotes, in characters.
const MAX_SNIPPET: usize = 60;
/// Properties nested deeper than this are not looked at.
const MAX_DEPTH: usize = 32;
/// The methods of an array that a `readonly` one lacks.
const MUTATORS: [&str; 9] = [
    "copyWithin",
    "fill",
    "pop",
    "push",
    "reverse",
    "shift",
    "sort",
    "splice",
    "unshift",
];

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
    as_const(files, out);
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

/// Report the writes to a property of a constant that the other side made
/// `as const`, and the calls that change an array in it.
fn as_const(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in frozen(files, home, side) {
                out.extend(check_frozen(files, home, name, side).unwrap_or_default());
            }
        }
    }
}

/// Whether `f` is TypeScript: elsewhere nothing is read-only.
fn is_typescript(f: &FileAnalysis) -> bool {
    matches!(f.lang, Language::TypeScript | Language::Tsx)
}

/// The constants of `files[home]` that `side` may have made `as const`, judged
/// by the entities, so that a merge without such a change costs no parse.
fn frozen<'f>(files: &'f [FileAnalysis], home: usize, side: MergeSide) -> Vec<&'f str> {
    let (x, y) = (side.version(), side.other().version());
    let has = |text: &str| text.contains("as const");
    let Some(f) = files.get(home).filter(|f| {
        is_typescript(f)
            && f.src[x] != f.src[BASE]
            && has(f.src[x])
            && has(f.src[MERGED])
            && !f.path.is_some_and(|p| p.contains(".d."))
    }) else {
        return Vec::new();
    };
    let constants = |v: usize| -> HashMap<&'f str, bool> {
        f.entities[v]
            .iter()
            .filter(|e| e.kind == EntityKind::Constant)
            .filter_map(|e| Some((e.name.as_str(), has(f.src[v].get(e.span.clone())?))))
            .collect()
    };
    let [base, using, merged] = [BASE, y, MERGED].map(constants);
    let mut names: Vec<&str> = constants(x)
        .into_iter()
        .filter(|&(name, frozen)| {
            frozen
                && base.get(name) == Some(&false)
                && using.get(name) == Some(&false)
                && merged.get(name) == Some(&true)
                && (0..4).all(|v| count(&f.defs[v], name) == 1)
        })
        .map(|(name, _)| name)
        .collect();
    names.sort_unstable();
    names
}

/// The findings for the constant `name` of `files[home]`, one per file; `None`
/// if there are none or in doubt.
fn check_frozen(
    files: &[FileAnalysis],
    home: usize,
    name: &str,
    side: MergeSide,
) -> Option<Vec<Finding>> {
    let (x, y) = (side.version(), side.other().version());
    let unchecked = ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"];
    let is_user = |f: &FileAnalysis| {
        is_typescript(f)
            && f.src[y] != f.src[BASE]
            && f.src[MERGED] != f.src[x]
            && mentions(f.src[MERGED], name)
            && !unchecked.iter().any(|c| f.src[MERGED].contains(c))
    };
    if !files.iter().any(is_user) {
        return None;
    }
    let f = files.get(home)?;
    if !(0..4).all(|v| f.tree_ok(v)) {
        return None;
    }
    let mut literals = Vec::with_capacity(4);
    for v in 0..4 {
        let found = literal(&*f.tree(v)?, f.src[v], name)?;
        if found.as_const != (v == x || v == MERGED) {
            return None;
        }
        literals.push(found);
    }
    let constant = Constant {
        files,
        home,
        name,
        literals,
    };
    // Whether version `v` has the property that `w` writes to, or the array
    // that it changes.
    let has = |v: usize, w: &PropWrite| {
        constant.literals.get(v).is_some_and(|l| {
            let known = if w.call { &l.arrays } else { &l.paths };
            known.contains(&w.path)
        })
    };
    let mut out = Vec::new();
    for (i, f) in files.iter().enumerate().filter(|(_, f)| is_user(f)) {
        let mut bad = constant.writes(i, MERGED)?;
        bad.retain(|w| {
            let sure = has(MERGED, w) && has(y, w);
            sure && (!w.call || (has(BASE, w) && has(x, w)))
        });
        if bad.is_empty() {
            continue;
        }
        let (base, using) = (constant.writes(i, BASE)?, constant.writes(i, y)?);
        let times = |writes: &[PropWrite], w: &PropWrite| {
            let same = |o: &&PropWrite| o.call == w.call && o.path == w.path && o.text == w.text;
            writes.iter().filter(same).count()
        };
        let Some(write) = bad.iter().find(|w| times(&using, w) > times(&base, w)) else {
            continue;
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: format!("{name}.{}", write.path.join(".")),
            side: Some(side),
            message: format!(
                "{} made `{name}` `as const`, but {} added `{}`",
                side.name(),
                side.other().name(),
                snippet(write.text)
            ),
        });
    }
    if out.is_empty() {
        return None;
    }
    // With such a write of its own, that side was broken before the merge.
    for (i, _) in files.iter().enumerate().filter(|(_, f)| is_typescript(f)) {
        let own = constant.writes(i, x)?;
        if own.iter().any(|w| has(x, w) || has(MERGED, w)) {
            return None;
        }
    }
    Some(out)
}

/// A constant that one side made `as const`.
struct Constant<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// What it is in each version.
    literals: Vec<Literal<'a>>,
}

impl<'a> Constant<'_, 'a> {
    /// The writes to its properties in version `v` of file `i`; `None` if in
    /// doubt.
    fn writes(&self, i: usize, v: usize) -> Option<Vec<PropWrite<'a>>> {
        let f = self.files.get(i)?;
        let src: &'a str = f.src[v];
        let own = i == self.home;
        if !mentions(src, self.name) || !(own || self.literals.get(v)?.exported) {
            return Some(Vec::new());
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        if own {
            return prop_writes(tree, src, self.name, None);
        }
        let (named, spaces) = self.imports(f.path, tree, src);
        let mut writes = match named[..] {
            [] => Vec::new(),
            [local] => prop_writes(tree, src, local, None)?,
            _ => return None,
        };
        for space in spaces {
            writes.extend(prop_writes(tree, src, space, Some(self.name))?);
        }
        writes.sort_by_key(|w| w.at);
        Some(writes)
    }

    /// What each `import { name }` or `import { name as local }` of the
    /// constant in the file at `importer` calls it, and what each
    /// `import * as space` calls the module it is in.
    fn imports(
        &self,
        importer: Option<&str>,
        tree: &Tree,
        src: &'a str,
    ) -> (Vec<&'a str>, Vec<&'a str>) {
        let (mut named, mut spaces) = (Vec::new(), Vec::new());
        for import in children(tree.root_node(), "import_statement") {
            let source = import.child_by_field_name("source");
            if has_child(import, "type")
                || !source
                    .and_then(|s| plain_string(s, src))
                    .is_some_and(|s| self.is_home(importer, s))
            {
                continue;
            }
            let clauses = children(import, "import_clause");
            for space in clauses
                .iter()
                .flat_map(|clause| children(*clause, "namespace_import"))
                .flat_map(|space| children(space, "identifier"))
            {
                spaces.extend(src.get(space.byte_range()));
            }
            for spec in clauses
                .iter()
                .flat_map(|clause| children(*clause, "named_imports"))
                .flat_map(|list| children(list, "import_specifier"))
            {
                if node_field(spec, "name", src) == Some(self.name) && !has_child(spec, "type") {
                    named.extend(node_field(spec, "alias", src).or(node_field(spec, "name", src)));
                }
            }
        }
        (named, spaces)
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

/// The object literal that is the value of a constant.
struct Literal<'a> {
    /// Written `{ .. } as const`.
    as_const: bool,
    /// Exported by its own name.
    exported: bool,
    /// Each property that is known to be in it: `a` and `a.b` of
    /// `{ a: { b: 1 } }`.
    paths: HashSet<Vec<&'a str>>,
    /// Those that are an array literal with an element, which `as const` makes
    /// read-only; none if a `satisfies` may keep them writable.
    arrays: HashSet<Vec<&'a str>>,
}

/// The constant `name` at the top level of a file; `None` if it is anything but
/// one plain object literal.
fn literal<'a>(tree: &Tree, src: &'a str, name: &str) -> Option<Literal<'a>> {
    let root = tree.root_node();
    let mut found = None;
    let mut listed = false;
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let (declaration, exported) = if statement.kind() != "export_statement" {
            (statement, false)
        } else if let Some(d) = statement.child_by_field_name("declaration") {
            (d, !has_child(statement, "default"))
        } else {
            // `export { name }`, but not `export { name } from "./b"`.
            listed = listed
                || (statement.child_by_field_name("source").is_none()
                    && !has_child(statement, "type")
                    && children(statement, "export_clause")
                        .into_iter()
                        .flat_map(|clause| children(clause, "export_specifier"))
                        .any(|spec| {
                            node_field(spec, "name", src) == Some(name)
                                && spec.child_by_field_name("alias").is_none()
                                && !has_child(spec, "type")
                        }));
            continue;
        };
        if declaration.kind() != "lexical_declaration" {
            continue;
        }
        let declarators = children(declaration, "variable_declarator");
        if !declarators
            .iter()
            .any(|d| node_field(*d, "name", src) == Some(name))
        {
            continue;
        }
        let [declarator] = declarators[..] else {
            return None;
        };
        if found.replace((declarator, exported)).is_some() {
            return None;
        }
    }
    let (declarator, exported) = found?;
    if declarator.child_by_field_name("type").is_some() {
        return None;
    }
    let mut value = unwrapped(declarator.child_by_field_name("value")?);
    let satisfies = value.kind() == "satisfies_expression";
    if satisfies {
        value = unwrapped(value.named_child(0)?);
    }
    let as_const = value.kind() == "as_expression" && has_child(value, "const");
    if as_const {
        value = unwrapped(value.named_child(0)?);
    }
    if value.kind() != "object" {
        return None;
    }
    let (mut paths, mut arrays) = (HashSet::new(), HashSet::new());
    let mut objects = vec![(value, Vec::new())];
    while let Some((object, path)) = objects.pop() {
        let Some(properties) = properties(object, src) else {
            if path.is_empty() {
                return None;
            }
            continue;
        };
        for (key, value) in properties {
            let mut path = path.clone();
            path.push(key);
            if !satisfies && value.is_some_and(is_filled_array) {
                arrays.insert(path.clone());
            }
            if let Some(value) = value.filter(|v| v.kind() == "object" && path.len() < MAX_DEPTH) {
                objects.push((value, path.clone()));
            }
            paths.insert(path);
        }
    }
    Some(Literal {
        as_const,
        exported: exported || listed,
        paths,
        arrays,
    })
}

/// Whether `value` is an array literal with an element.
fn is_filled_array(value: Node) -> bool {
    let mut c = value.walk();
    let filled = value.kind() == "array"
        && value
            .named_children(&mut c)
            .any(|element| element.kind() != "comment");
    filled
}

/// The properties of an object literal, with their values unless written as
/// `{ a }`, but without its methods, accessors and number keys. `None` if it
/// may have others or has one twice.
fn properties<'t, 'a>(object: Node<'t>, src: &'a str) -> Option<Vec<(&'a str, Option<Node<'t>>)>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut c = object.walk();
    for entry in object.named_children(&mut c) {
        let (key, plain) = match entry.kind() {
            "comment" => continue,
            "pair" => (entry.child_by_field_name("key")?, true),
            "method_definition" => (entry.child_by_field_name("name")?, false),
            "shorthand_property_identifier" => (entry, true),
            _ => return None,
        };
        let name = match key.kind() {
            "number" => continue,
            "shorthand_property_identifier" => src.get(key.byte_range())?,
            _ => enum_member_name(key, src)?,
        };
        if !seen.insert(name) {
            return None;
        }
        if plain {
            out.push((name, entry.child_by_field_name("value")));
        }
    }
    Some(out)
}

/// A write to a property of a variable, or a call that changes the array there.
struct PropWrite<'a> {
    /// `a` and `b` of `s.a.b = 1` and of `s.a.b.push(1)`.
    path: Vec<&'a str>,
    at: usize,
    /// The expression, or the head of a `for (s.a of xs)`.
    text: &'a str,
    /// Whether it is a call of one of the [`MUTATORS`].
    call: bool,
}

/// Code that may narrow the type of the object at `path`, from there to the end
/// of the function it is in.
struct Guard<'a> {
    path: Vec<&'a str>,
    at: usize,
    function: Range<usize>,
}

/// The writes to properties of `local`, a variable of the top level, that
/// surely hit it with the type it was declared with. `None` if there is too
/// much to look up. If `local` is the namespace of a module, the writes are
/// those to properties of its export `member`.
fn prop_writes<'a>(
    tree: &Tree,
    src: &'a str,
    local: &str,
    member: Option<&str>,
) -> Option<Vec<PropWrite<'a>>> {
    let mut writes: Vec<PropWrite> = Vec::new();
    let mut guards: Vec<Guard> = Vec::new();
    let mut functions: Vec<Range<usize>> = Vec::new();
    walk(tree, |node| {
        if !node.is_named() {
            return;
        }
        let at = node.start_byte();
        while functions.last().is_some_and(|f| f.end <= at) {
            functions.pop();
        }
        let mut guard = |object: Node| {
            let Some(mut path) = property_path(object, src, local, true) else {
                return;
            };
            // `s.constructor === K` is about `s`.
            if path.last() == Some(&"constructor") {
                path.pop();
            }
            let function = functions.last().cloned().unwrap_or(0..usize::MAX);
            guards.push(Guard { path, at, function });
        };
        match node.kind() {
            "member_expression" | "subscript_expression" => {
                if let Some(path) = property_path(node, src, local, false) {
                    if let Some(text) = written(node, src) {
                        writes.push(PropWrite {
                            path,
                            at,
                            text,
                            call: false,
                        });
                    }
                }
            }
            // Any call may be of a type guard or an assertion function.
            "call_expression" => {
                writes.extend(array_change(node, src, local));
                if let Some(arguments) = node.child_by_field_name("arguments") {
                    let mut c = arguments.walk();
                    arguments.named_children(&mut c).for_each(guard);
                }
            }
            "binary_expression" => {
                let sides = ["left", "right"].map(|side| node.child_by_field_name(side));
                let nothing = |n: &Node| {
                    let text = src.get(n.byte_range());
                    matches!(text, Some("null" | "undefined"))
                };
                if matches!(
                    node_field(node, "operator", src),
                    Some("instanceof" | "===" | "!==" | "==" | "!=")
                ) && !sides.iter().flatten().any(nothing)
                {
                    sides.into_iter().flatten().for_each(&mut guard);
                }
            }
            kind if is_function(kind) => functions.push(node.byte_range()),
            _ => {}
        }
    });
    if let Some(member) = member {
        writes.retain(|w| w.path.len() > 1 && w.path.first() == Some(&member));
    }
    if writes.is_empty() {
        return Some(writes);
    }
    let scan = scan(tree, src);
    let scopes: Vec<&Range<usize>> = scan
        .bindings
        .iter()
        .filter(|b| b.0 == local)
        .map(|(_, scope, _)| scope)
        .collect();
    let lookups = scopes.len() + scan.barriers.len() + guards.len();
    if lookups.saturating_mul(writes.len()) > MAX_LOOKUPS {
        return None;
    }
    writes.retain(|w| {
        // The one binding is the constant or its import.
        scopes.iter().filter(|s| s.contains(&w.at)).count() == 1
            && !scan.barriers.iter().any(|b| b.contains(&w.at))
            && !guards.iter().any(|g| {
                g.at < w.at
                    && g.function.contains(&w.at)
                    // A guard on the array itself matters to a call.
                    && g.path.len() < w.path.len() + usize::from(w.call)
                    && w.path.starts_with(&g.path)
            })
    });
    // The guards above are on the namespace, so its key goes only now.
    if member.is_some() {
        for w in &mut writes {
            w.path.remove(0);
        }
    }
    Some(writes)
}

/// The change that `call` makes to an array in the variable `local`, if it is
/// `local.xs.push(1)` or the like.
fn array_change<'a>(call: Node, src: &'a str, local: &str) -> Option<PropWrite<'a>> {
    let method = unwrapped(call.child_by_field_name("function")?);
    if method.kind() != "member_expression"
        || call.child_by_field_name("arguments")?.kind() != "arguments"
        || has_child(call, "?.")
        || has_child(call, "optional_chain")
    {
        return None;
    }
    let name = src.get(method.child_by_field_name("property")?.byte_range())?;
    if !MUTATORS.contains(&name) {
        return None;
    }
    let mut path = property_path(method, src, local, false)?;
    path.pop();
    Some(PropWrite {
        path,
        at: call.start_byte(),
        text: src.get(call.byte_range())?,
        call: true,
    })
}

/// The properties that lead from the variable `local` to `node`: `a` and `b`
/// for `local.a["b"]`, none for `local`. `None` if `node` is anything else, or
/// has a `?.` that is not allowed (`optional`).
fn property_path<'a>(
    node: Node,
    src: &'a str,
    local: &str,
    optional: bool,
) -> Option<Vec<&'a str>> {
    let mut path = Vec::new();
    let mut node = unwrapped(node);
    loop {
        let key = match node.kind() {
            "identifier" => {
                path.reverse();
                return (src.get(node.byte_range()) == Some(local)).then_some(path);
            }
            "member_expression" => node
                .child_by_field_name("property")
                .filter(|p| p.kind() == "property_identifier")
                .and_then(|p| src.get(p.byte_range())),
            "subscript_expression" => plain_string(node.child_by_field_name("index")?, src),
            _ => return None,
        };
        path.push(key?);
        if path.len() > MAX_DEPTH
            || (!optional && (has_child(node, "?.") || has_child(node, "optional_chain")))
        {
            return None;
        }
        node = unwrapped(node.child_by_field_name("object")?);
    }
}

/// The text of the assignment, update, `delete` or `for` head that writes to
/// `access`, also as a target in a destructuring assignment.
fn written<'a>(access: Node, src: &'a str) -> Option<&'a str> {
    let mut target = access;
    let mut asserted = false;
    loop {
        let p = target.parent()?;
        let is = |field: &str| {
            p.child_by_field_name(field)
                .is_some_and(|n| n.id() == target.id())
        };
        let inside = match p.kind() {
            "assignment_expression" | "augmented_assignment_expression" => {
                return src.get(p.byte_range()).filter(|_| is("left"));
            }
            "update_expression" => return src.get(p.byte_range()).filter(|_| is("argument")),
            "unary_expression" => {
                // `delete s.n!` is an error of its own.
                let asserted = asserted
                    || p.parent()
                        .is_some_and(|p| p.kind() == "non_null_expression");
                let delete = node_field(p, "operator", src) == Some("delete");
                return src.get(p.byte_range()).filter(|_| delete && !asserted);
            }
            "for_in_statement" => {
                let end = p.child_by_field_name("body")?.start_byte();
                let head = src.get(p.start_byte()..end)?.trim();
                return (is("left") && p.child_by_field_name("kind").is_none()).then_some(head);
            }
            "non_null_expression" => {
                asserted = true;
                true
            }
            "parenthesized_expression" | "array_pattern" | "object_pattern" | "rest_pattern" => {
                true
            }
            "pair_pattern" => is("value"),
            "assignment_pattern" | "object_assignment_pattern" => is("left"),
            _ => false,
        };
        if !inside {
            return None;
        }
        target = p;
    }
}

/// The named children of `node` that are of this kind.
fn children<'t>(node: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let mut c = node.walk();
    let found = node.named_children(&mut c);
    found.filter(|n| n.kind() == kind).collect()
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == kind);
    found
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::{may_make_const, run, snippet};

    /// The findings of a merge in which ours edits `a.ts` from `base` to `ours`
    /// and theirs adds `user` as `u.ts`, and how many parses they took.
    fn cost(base: &str, ours: &str, user: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "a.ts",
                base,
                ours,
                theirs: base,
                merged: ours,
            },
            FileVersions {
                path: "u.ts",
                base: "",
                ours: "",
                theirs: user,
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
        run(&files, &[], &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn nothing_is_parsed_unless_a_constant_with_a_user_became_as_const() {
        let base = "export const s = { n: 1, xs: [1] };\nexport const t = { n: 1 } as const;\nexport function f() {\n  return 1;\n}\n";
        let users = [
            "import { s } from './a';\nexport const g = () => (s.n = 2);\n",
            "import * as a from './a';\nexport const g = () => (a.s.n = 2);\n",
            "import { s } from './a';\nexport const g = () => s.xs.push(2);\n",
        ];
        let frozen = base.replace("xs: [1] }", "xs: [1] } as const");
        for (what, ours) in [
            ("a body", base.replace("return 1", "return 2")),
            ("a value", base.replace("s = { n: 1,", "s = { n: 2,")),
            (
                "a new constant",
                format!("{base}export const v = {{ n: 1 }} as const;\n"),
            ),
            ("one that was", base.replace("1 } as const", "2 } as const")),
        ] {
            assert_ne!(ours, base, "{what}");
            for user in users {
                assert_eq!(cost(base, &ours, user), (0, 0), "{what}: {user}");
            }
        }
        assert_eq!(cost(base, &frozen, "export const g = 1;\n"), (0, 0));
        for user in users {
            let (found, parses) = cost(base, &frozen, user);
            assert_eq!(found, 1, "{user}");
            assert!(parses > 0, "the count above would miss a parse");
        }
    }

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
