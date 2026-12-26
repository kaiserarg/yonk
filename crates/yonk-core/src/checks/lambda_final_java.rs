//! One side adds a write to a Java local or parameter, the other adds a lambda,
//! an anonymous class or a local class that reads it, in the same method. The
//! texts merge clean, but Java wants such a variable effectively final, so the
//! merged code does not compile (bead yonk-1lp83.334).
//!
//! # What is reported
//!
//! A local, parameter or for-each variable `n` of a method or constructor that
//! is effectively final in base and on the side that uses it, and not on the
//! side that writes it nor in the merged file. Merged must have a write that the
//! one side added and a use inside a lambda or class that the other added; a
//! lambda that existed counts when the use in it is new. There is one finding
//! for each method and name. It is about these variables:
//!
//! - one with a value from the start, which no code may write;
//! - one declared without a value, when it is clearly written a second time: by
//!   `n += 1`, `n++` or the like, or by any write after one that stands directly
//!   in the block of the declaration.
//!
//! The check reads one method at a time and wants the name declared once in it.
//! A use counts only in the scope of that declaration; `this.n`, `k.n`, `n()` and
//! labels are no uses. Every place of the name that it does not know means no
//! finding.
//!
//! A class around a use may inherit a field `n`. So a local class counts only
//! without a supertype, and an anonymous class only for a few JDK interfaces
//! without fields ([`JAVA_LANG`], [`IMPORTED`]) or `Object`. A type of the same
//! package with the name of one in [`JAVA_LANG`] that the merge does not show is
//! taken for the JDK's.
//!
//! Nothing is reported if the writing side has a use in a lambda or class itself:
//! it was broken before the merge.
//!
//! # Known misses
//!
//! - overloads, and a method with the name of a field of its class;
//! - a name bound twice in the method, in two blocks or in a lambda or class;
//! - catch, lambda, pattern and resource variables, and the components of a
//!   record in its compact constructor;
//! - classes with other supertypes, and local records, enums and interfaces;
//! - a variable declared without a value whose first write is in a branch, a loop
//!   or a `case`;
//! - both sides each adding the first write;
//! - an added initializer that turns the only write into a second one;
//! - a name also used in a `case .. when` guard, `try (n)`, `new int[n]`,
//!   `assert n`, `case 1 -> n;`, an annotation or a string template;
//! - methods of types nested too deep to be entities, initializer blocks, and
//!   lambdas in the value of a field;
//! - a write whose operator is on another line than the name, and old code put
//!   inside a new class whose `{` is on a line of its own.
//!
//! The kind is [`FindingKind::MissingField`], as in the `final_java` module: the
//! merge acts on a `BrokenReference` as if the name were gone.
//!
//! # Cost
//!
//! Only the text of methods that both sides changed is compared, unless one side
//! has a new line that writes a name and the other has that name on a new line,
//! or inside a new lambda or class, of a method with a lambda or class. Then the
//! four versions of the file are read once each, and only those methods are
//! walked.

use super::{FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS};
use crate::EntityKind;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The longest code a message quotes, in characters.
const MAX_SNIPPET: usize = 60;

/// Types every file sees whose fields can't hide a local: they have none.
const JAVA_LANG: &[&str] = &["Object", "Runnable", "Iterable"];
/// The same for types that need an import.
const IMPORTED: &[&str] = &[
    "java.util.Comparator",
    "java.util.concurrent.Callable",
    "java.util.function.Consumer",
    "java.util.function.Function",
    "java.util.function.Predicate",
    "java.util.function.Supplier",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let java = || files.iter().filter(|f| f.lang.name() == "java");
    let is_declared = |name: &str| {
        let texts = java().map(|f| f.src[MERGED]);
        let mut texts = texts.chain(opaque.iter().copied());
        texts.any(|text| may_declare_type(text, name))
    };
    for f in java() {
        // A merge that took one side whole added nothing of its own.
        if f.src[MERGED] == f.src[OURS]
            || f.src[MERGED] == f.src[THEIRS]
            || !(0..4).all(|v| f.tree_ok(v))
        {
            continue;
        }
        let candidates = candidates(f);
        if !candidates.is_empty() {
            check_file(f, &candidates, &is_declared, out);
        }
    }
}

/// A method in which `writer` may have added a write to one of `names`, and the
/// other side a use in a lambda or class.
struct Candidate<'f> {
    /// The name of its entity, `K.f`.
    method: &'f str,
    /// Its entity in each version.
    spans: [Range<usize>; 4],
    writer: MergeSide,
    names: BTreeSet<&'f str>,
}

/// The candidates of `f`, from the text only.
fn candidates<'f>(f: &'f FileAnalysis) -> Vec<Candidate<'f>> {
    let mut found = Vec::new();
    let spans = |v: usize| -> HashMap<&str, Range<usize>> {
        let methods = f.entities[v]
            .iter()
            .filter(|e| e.kind == EntityKind::Method);
        // Overloads can't be told apart by name.
        let single = methods.filter(|e| f.defs[v].get(&e.name) == Some(&1));
        single.map(|e| (e.name.as_str(), e.span.clone())).collect()
    };
    let [ours, theirs, merged] = [OURS, THEIRS, MERGED].map(spans);
    for e in f.entities[BASE].iter() {
        let method = e.name.as_str();
        if e.kind != EntityKind::Method || f.defs[BASE].get(method) != Some(&1) {
            continue;
        }
        let (Some(o), Some(t), Some(m)) =
            (ours.get(method), theirs.get(method), merged.get(method))
        else {
            continue;
        };
        let spans = [e.span.clone(), o.clone(), t.clone(), m.clone()];
        let text = |v: usize| f.src[v].get(spans[v].clone()).unwrap_or_default();
        let base = text(BASE);
        if text(OURS) == base || text(THEIRS) == base {
            continue;
        }
        for writer in [MergeSide::Ours, MergeSide::Theirs] {
            let names = shared_names(base, text(writer.version()), text(writer.other().version()));
            if !names.is_empty() {
                found.push(Candidate {
                    method,
                    spans: spans.clone(),
                    writer,
                    names,
                });
            }
        }
    }
    found
}

/// The names in the method `base` that `writer` may have added a write to and
/// `user` a use in a lambda or class.
fn shared_names<'a>(base: &str, writer: &'a str, user: &str) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    if !opens_scope(user) {
        return names;
    }
    let added = added_lines(base, writer);
    for line in writer.lines().filter(|line| added.contains(line.trim())) {
        written(line, &mut names);
    }
    if names.is_empty() {
        return names;
    }
    let old: BTreeSet<&str> = words(base).collect();
    names.retain(|name| old.contains(name));
    let added = added_lines(base, user);
    let mut used = BTreeSet::new();
    // How many braces are open since a new lambda or class.
    let mut depth = 0usize;
    for line in user.lines() {
        let is_new = added.contains(line.trim());
        if is_new || depth > 0 {
            used.extend(words(line));
        }
        if depth > 0 || (is_new && opens_scope(line)) {
            for c in line.chars() {
                match c {
                    '{' => depth += 1,
                    '}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
        }
    }
    names.retain(|name| used.contains(name));
    names
}

/// Whether `text` may have a lambda, a class or a `new T() {`.
fn opens_scope(text: &str) -> bool {
    let after = |word: &'static str| {
        let ends = text.match_indices(word).map(|(i, w)| i + w.len());
        ends.filter_map(|end| text.get(end..))
    };
    text.contains("->")
        || after("class").any(|rest| rest.starts_with(char::is_whitespace))
        || after("new").any(|rest| {
            let end = rest.find(['{', ';']);
            end.is_some_and(|i| rest.get(i..).is_some_and(|r| r.starts_with('{')))
        })
}

/// The trimmed lines that `side` has more often than `base`.
fn added_lines<'a>(base: &'a str, side: &'a str) -> BTreeSet<&'a str> {
    let mut lines: HashMap<&str, isize> = HashMap::new();
    for (text, step) in [(base, -1), (side, 1)] {
        for line in text.lines() {
            *lines.entry(line.trim()).or_insert(0) += step;
        }
    }
    let added = lines.into_iter().filter(|(_, n)| *n > 0);
    added.map(|(line, _)| line).collect()
}

/// Add the names that `line` may assign, or step with `++` or `--`.
fn written<'a>(line: &'a str, names: &mut BTreeSet<&'a str>) {
    for (i, _) in line.match_indices('=') {
        let (before, after) = (line.get(..i), line.get(i + 1..));
        let (Some(before), Some(after)) = (before, after) else {
            continue;
        };
        let target = before.trim_end_matches(|c| "+-*/%&|^<>".contains(c));
        let operator = before.get(target.len()..).unwrap_or_default();
        let compares =
            after.starts_with('=') || target.ends_with(['=', '!']) || matches!(operator, "<" | ">");
        if !compares {
            names.extend(last_name(target));
        }
    }
    for step in ["++", "--"] {
        for (i, _) in line.match_indices(step) {
            let before = line.get(..i).unwrap_or_default();
            let after = line.get(i + step.len()..).unwrap_or_default();
            let outside = |c: char| c.is_whitespace() || c == '(' || c == ')';
            names.extend(last_name(before.trim_end_matches(outside)));
            let after = after.trim_start_matches(outside);
            let end = after.find(|c| !is_name_char(c)).unwrap_or(after.len());
            names.extend(after.get(..end).filter(|name| !name.is_empty()));
        }
    }
}

/// The name `text` ends with, unless it is a member `k.name`.
fn last_name(text: &str) -> Option<&str> {
    let text = text.trim_end();
    let before = text.trim_end_matches(is_name_char);
    let name = text.get(before.len()..)?;
    (!name.is_empty() && !before.trim_end().ends_with('.')).then_some(name)
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The names, keywords and numbers in `text`.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !is_name_char(c)).filter(|w| !w.is_empty())
}

/// Whether `text` has a keyword that declares a type right before `name`.
fn may_declare_type(text: &str, name: &str) -> bool {
    let mut before = "";
    text.contains(name)
        && words(text).any(|word| {
            let keyword = std::mem::replace(&mut before, word);
            word == name
                && matches!(
                    keyword,
                    "class" | "interface" | "enum" | "record" | "object" | "typealias"
                )
        })
}

/// Report the `candidates` of `f` that are broken in the merged file only.
fn check_file(
    f: &FileAnalysis,
    candidates: &[Candidate],
    is_declared: &dyn Fn(&str) -> bool,
    out: &mut Vec<Finding>,
) -> Option<()> {
    // What each version says about each candidate's names. One tree is held at a
    // time: it may have been parsed again for this.
    let mut versions = Vec::with_capacity(4);
    for v in 0..4 {
        let (tree, src) = (f.tree(v)?, f.src[v]);
        let imports = imports(&tree, src);
        let is_jdk = |name: &str| is_plain_jdk_type(name, &imports) && !is_declared(name);
        let read = |c: &Candidate| -> BTreeMap<String, Facts> {
            let method = method_node(&tree, src, c.method, &c.spans[v]);
            let uses = method.map(|m| uses(m, src, &c.names, &is_jdk));
            let uses = uses.unwrap_or_default().into_iter();
            uses.filter_map(|(name, uses)| Some((name.to_string(), facts(&uses, src)?)))
                .collect()
        };
        versions.push(candidates.iter().map(read).collect::<Vec<_>>());
    }
    for (i, c) in candidates.iter().enumerate() {
        for name in &c.names {
            let get = |v: usize| versions.get(v)?.get(i)?.get(*name);
            let (w, u) = (c.writer.version(), c.writer.other().version());
            let (Some(base), Some(writer), Some(user), Some(merged)) =
                (get(BASE), get(w), get(u), get(MERGED))
            else {
                continue;
            };
            let Some((write, capture)) = broken(base, writer, user, merged) else {
                continue;
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::MissingField,
                symbol: name.to_string(),
                side: Some(c.writer),
                message: format!(
                    "{} added `{}` in `{}`, but {} uses `{name}` in {} (`{}`), and Java wants it effectively final there",
                    c.writer.name(),
                    snippet(&write.text),
                    c.method,
                    c.writer.other().name(),
                    capture.scope.label(),
                    snippet(&capture.text),
                ),
            });
        }
    }
    Some(())
}

/// The added write and the added use that break the merged method, if it is
/// sound in base and on both sides.
fn broken<'m>(
    base: &Facts,
    writer: &Facts,
    user: &Facts,
    merged: &'m Facts,
) -> Option<(&'m Write, &'m Capture)> {
    let sound = base.state() == State::Final
        && user.state() == State::Final
        && writer.state() == State::NotFinal
        && writer.captures.is_empty();
    if !sound || merged.state() != State::NotFinal {
        return None;
    }
    let writes = |facts: &Facts, text: &str| facts.writes.iter().filter(|w| w.text == text).count();
    let captures =
        |facts: &Facts, text: &str| facts.captures.iter().filter(|c| c.text == text).count();
    let write = merged
        .writes
        .iter()
        .find(|w| writes(writer, &w.text) > writes(base, &w.text))?;
    let capture = merged
        .captures
        .iter()
        .find(|c| captures(user, &c.text) > captures(base, &c.text))?;
    Some((write, capture))
}

/// What one version of a method does with one variable.
struct Facts {
    /// It has a value from its declaration on.
    init: bool,
    /// In source order, as are `captures`.
    writes: Vec<Write>,
    captures: Vec<Capture>,
}

struct Write {
    range: Range<usize>,
    text: String,
    /// `n = ..`, not `n += ..` or `n++`.
    plain: bool,
    /// A statement right in the block that declares the variable.
    direct: bool,
}

/// A lambda or class that uses the variable from outside of it.
struct Capture {
    range: Range<usize>,
    text: String,
    scope: Scope,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// Effectively final.
    Final,
    NotFinal,
    /// That takes flow analysis.
    Unclear,
}

impl Facts {
    fn state(&self) -> State {
        let Some(first) = self.writes.first() else {
            return State::Final;
        };
        // `n += 1` needs a value, so it is never the first write.
        if self.init || self.writes.iter().any(|w| !w.plain) {
            return State::NotFinal;
        }
        if !first.direct {
            return State::Unclear;
        }
        if self.writes.len() > 1 {
            return State::NotFinal;
        }
        let first_use = self.captures.first();
        match first_use.is_some_and(|c| c.range.start < first.range.end) {
            true => State::Unclear,
            false => State::Final,
        }
    }
}

/// What a lambda or class is that a name is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Lambda,
    Anonymous,
    Local,
    /// A class that may have a field of the name, or can't use locals.
    Unsure,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Scope::Lambda => "a lambda",
            Scope::Anonymous => "an anonymous class",
            Scope::Local | Scope::Unsure => "a local class",
        }
    }
}

/// One place of a name in a method.
struct Use {
    at: usize,
    role: Role,
    /// The lambdas and classes around it in the method, from the outside in.
    around: Vec<(Range<usize>, Scope)>,
}

enum Role {
    Binding {
        scope: Range<usize>,
        init: bool,
    },
    Write {
        range: Range<usize>,
        plain: bool,
        /// The block it is a statement of.
        block: Option<Range<usize>>,
    },
    Read,
    /// Any doubt about the name.
    Unknown,
}

/// What the `uses` of one name in a method say; `None` for any doubt.
fn facts(uses: &[Use], src: &str) -> Option<Facts> {
    let mut binding = None;
    for u in uses {
        match &u.role {
            Role::Unknown => return None,
            Role::Binding { .. } if binding.is_some() => return None,
            Role::Binding { scope, init } => binding = Some((u.at, scope, *init)),
            Role::Write { .. } | Role::Read => {}
        }
    }
    let (declared, scope, init) = binding?;
    let text = |range: &Range<usize>| Some(one_line(src.get(range.clone())?));
    let mut facts = Facts {
        init,
        writes: Vec::new(),
        captures: Vec::new(),
    };
    for u in uses {
        // Outside its scope the name is a field.
        if u.at <= declared || !scope.contains(&u.at) {
            continue;
        }
        // What is around the use and starts below the declaration does not
        // contain it.
        let mut crossed = u.around.iter().filter(|(r, _)| r.start > declared);
        let outermost = crossed.clone().next();
        if crossed.any(|(_, scope)| *scope == Scope::Unsure) {
            return None;
        }
        match (&u.role, outermost) {
            (Role::Write { .. }, Some(_)) => return None,
            (
                Role::Write {
                    range,
                    plain,
                    block,
                },
                None,
            ) => facts.writes.push(Write {
                range: range.clone(),
                text: text(range)?,
                plain: *plain,
                direct: block.as_ref() == Some(scope),
            }),
            (Role::Read, Some((range, scope))) => {
                if facts.captures.last().is_some_and(|c| c.range == *range) {
                    continue;
                }
                facts.captures.push(Capture {
                    range: range.clone(),
                    text: text(range)?,
                    scope: *scope,
                });
            }
            _ => {}
        }
    }
    Some(facts)
}

/// The method or constructor of the entity `name` at `span`, if there is
/// exactly one.
fn method_node<'t>(tree: &'t Tree, src: &str, name: &str, span: &Range<usize>) -> Option<Node<'t>> {
    let name = name.rsplit('.').next()?;
    let mut found = None;
    let mut todo = vec![tree.root_node()];
    while let Some(node) = todo.pop() {
        if matches!(
            node.kind(),
            "method_declaration" | "constructor_declaration" | "compact_constructor_declaration"
        ) {
            let named = node.child_by_field_name("name").and_then(|n| code(n, src));
            if span.contains(&node.start_byte()) && named == Some(name) {
                if found.is_some() {
                    return None;
                }
                found = Some(node);
            }
            continue;
        }
        let mut cursor = node.walk();
        let children = node.named_children(&mut cursor);
        todo.extend(children.filter(|c| c.start_byte() < span.end && c.end_byte() > span.start));
    }
    found
}

/// Every place of each of `names` in `method`, in source order. `is_jdk` says
/// whether a type is one of the JDK's that has no fields.
fn uses<'n>(
    method: Node,
    src: &str,
    names: &BTreeSet<&'n str>,
    is_jdk: &dyn Fn(&str) -> bool,
) -> BTreeMap<&'n str, Vec<Use>> {
    let mut found: BTreeMap<&str, Vec<Use>> = BTreeMap::new();
    let mut cursor = method.walk();
    // The nodes around the cursor's, from `method` in.
    let mut around: Vec<Node> = Vec::new();
    loop {
        let node = cursor.node();
        if matches!(node.kind(), "identifier" | "type_identifier") {
            let name = code(node, src).and_then(|text| names.get(text));
            let role = name.and_then(|_| role(node, cursor.field_name(), &around, src));
            if let (Some(name), Some(role)) = (name, role) {
                found.entry(name).or_default().push(Use {
                    at: node.start_byte(),
                    role,
                    around: scopes(&around, src, is_jdk),
                });
            }
        }
        if cursor.goto_first_child() {
            around.push(node);
            continue;
        }
        while !cursor.goto_next_sibling() {
            // The cursor can't leave `method`.
            if !cursor.goto_parent() {
                return found;
            }
            around.pop();
        }
    }
}

/// What the name `node`, the child `field` of the last of `around`, is there.
/// `None` for one that is no variable, such as `k.name` or `name()`.
fn role(node: Node, field: Option<&str>, around: &[Node], src: &str) -> Option<Role> {
    // The parent, and those around it.
    let (parent, outer) = around.split_last()?;
    let first = node.start_byte() == parent.start_byte();
    if node.kind() == "type_identifier" {
        // `n::m` may be read as a type; a variable goes first in Java.
        let read = parent.kind() == "method_reference" && first;
        return Some(if read { Role::Read } else { Role::Unknown });
    }
    let role = match (parent.kind(), field) {
        ("field_access", Some("field"))
        | ("method_invocation", Some("name"))
        | ("method_declaration" | "constructor_declaration", Some("name"))
        | ("labeled_statement" | "break_statement" | "continue_statement", _)
        | ("element_value_pair", Some("key")) => return None,
        ("method_reference", _) if !first => return None,
        ("variable_declarator" | "formal_parameter" | "enhanced_for_statement", Some("name")) => {
            binding(*parent, outer, src).unwrap_or(Role::Unknown)
        }
        ("assignment_expression", Some("left")) => {
            let operator = parent.child_by_field_name("operator");
            write(*parent, outer, operator.is_some_and(|o| o.kind() == "="))
        }
        ("update_expression", _) => write(*parent, outer, false),
        ("parenthesized_expression", _) => {
            // `(n)++` is a write.
            let nested = |n: &&Node| n.kind() == "parenthesized_expression";
            let skipped = outer.iter().rev().take_while(nested).count();
            let outer = outer.get(..outer.len().saturating_sub(skipped));
            match outer.and_then(|o| o.split_last()) {
                Some((step, outer)) if step.kind() == "update_expression" => {
                    write(*step, outer, false)
                }
                _ => Role::Read,
            }
        }
        (
            "argument_list" | "binary_expression" | "unary_expression" | "ternary_expression"
            | "return_statement" | "throw_statement" | "yield_statement" | "array_access"
            | "array_initializer" | "method_reference",
            _,
        )
        | ("field_access" | "method_invocation", Some("object"))
        | ("cast_expression" | "variable_declarator" | "enhanced_for_statement", Some("value"))
        | ("assignment_expression", Some("right"))
        | ("lambda_expression", Some("body"))
        | ("instanceof_expression", Some("left")) => Role::Read,
        _ => Role::Unknown,
    };
    Some(role)
}

/// The write `node`, with the nodes `around` it.
fn write(node: Node, around: &[Node], plain: bool) -> Role {
    let block = match around {
        [.., block, statement]
            if statement.kind() == "expression_statement"
                && matches!(block.kind(), "block" | "constructor_body") =>
        {
            Some(block.byte_range())
        }
        _ => None,
    };
    Role::Write {
        range: node.byte_range(),
        plain,
        block,
    }
}

/// The variable that `node` declares, with the nodes `around` it from the
/// method in. `None` for one that is `final` or of a kind not looked at.
fn binding(node: Node, around: &[Node], src: &str) -> Option<Role> {
    let (declaration, scope, init) = match (node.kind(), around) {
        ("enhanced_for_statement", _) => (node, node.child_by_field_name("body")?, true),
        ("formal_parameter", [method, _]) => (node, method.child_by_field_name("body")?, true),
        ("variable_declarator", [method, _, spread]) if spread.kind() == "spread_parameter" => {
            (*spread, method.child_by_field_name("body")?, true)
        }
        ("variable_declarator", [.., outer, parent, local])
            if local.kind() == "local_variable_declaration" =>
        {
            let is_case = parent.kind() == "switch_block_statement_group";
            let scope = if is_case { outer } else { parent };
            let init = node.child_by_field_name("value").is_some();
            (*local, *scope, init)
        }
        _ => return None,
    };
    let mut cursor = declaration.walk();
    for child in declaration.named_children(&mut cursor) {
        let is_final = child.kind() == "modifiers"
            && (child.children(&mut child.walk())).any(|word| word.kind() == "final");
        // Lombok's `val` is final.
        let is_val = matches!(child.kind(), "type_identifier" | "scoped_type_identifier")
            && code(child, src).is_some_and(|t| t.rsplit('.').next() == Some("val"));
        if is_final || is_val {
            return None;
        }
    }
    Some(Role::Binding {
        scope: scope.byte_range(),
        init,
    })
}

/// The lambdas and classes among the nodes `around` a name, but for the method
/// itself.
fn scopes(around: &[Node], src: &str, is_jdk: &dyn Fn(&str) -> bool) -> Vec<(Range<usize>, Scope)> {
    let pairs = around.iter().zip(around.iter().skip(1));
    let scopes = pairs.filter_map(|(outer, node)| match node.kind() {
        "lambda_expression" => Some((node.byte_range(), Scope::Lambda)),
        "class_declaration" => {
            let extends = ["superclass", "interfaces"]
                .iter()
                .any(|field| node.child_by_field_name(field).is_some());
            let scope = if extends { Scope::Unsure } else { Scope::Local };
            Some((node.byte_range(), scope))
        }
        "record_declaration"
        | "enum_declaration"
        | "interface_declaration"
        | "annotation_type_declaration" => Some((node.byte_range(), Scope::Unsure)),
        "class_body" if outer.kind() == "object_creation_expression" => {
            let known = created_type(*outer, src).is_some_and(is_jdk);
            let scope = if known {
                Scope::Anonymous
            } else {
                Scope::Unsure
            };
            Some((outer.byte_range(), scope))
        }
        _ => None,
    });
    scopes.collect()
}

/// The `T` of `new T(..)` or `new T<..>(..)`.
fn created_type<'s>(creation: Node, src: &'s str) -> Option<&'s str> {
    // `k.new T()` is a type inside that of `k`.
    if creation.child(0)?.kind() != "new" {
        return None;
    }
    let mut created = creation.child_by_field_name("type")?;
    if created.kind() == "generic_type" {
        created = created.named_child(0)?;
    }
    (created.kind() == "type_identifier").then(|| code(created, src))?
}

/// Whether the plain `name` is one of [`JAVA_LANG`] or [`IMPORTED`] in a file
/// with these [`imports`].
fn is_plain_jdk_type(name: &str, imports: &[String]) -> bool {
    let last = |path: &str| path.rsplit('.').next() == Some(name);
    let mut named = imports.iter().filter(|path| last(path));
    match (named.next(), named.next()) {
        (None, _) => JAVA_LANG.contains(&name),
        (Some(path), None) => IMPORTED.contains(&path.as_str()),
        _ => false,
    }
}

/// What the file imports: `a.b.C`, `a.b.*`, or `static a.b.C.d`.
fn imports(tree: &Tree, src: &str) -> Vec<String> {
    let root = tree.root_node();
    let mut cursor = root.walk();
    let declarations = root.named_children(&mut cursor);
    let imports = declarations.filter(|n| n.kind() == "import_declaration");
    let texts = imports.filter_map(|n| code(n, src)?.strip_prefix("import"));
    texts
        .map(|text| one_line(text.trim_end_matches(';')))
        .collect()
}

fn code<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    src.get(node.byte_range())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Code as a message shows it: cut if it is long.
fn snippet(line: &str) -> String {
    match line.char_indices().nth(MAX_SNIPPET) {
        Some((end, _)) => format!("{}...", line.get(..end).unwrap_or_default()),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_plain_jdk_type, may_declare_type, run, shared_names, snippet};
    use crate::checks::{analyze_file, FileVersions};

    #[test]
    fn only_a_new_write_and_a_new_use_of_one_name_pass_the_text_gate() {
        let base = "int f(int a) {\n  int n = a;\n  g(n);\n}\n";
        let add = |line: &str| base.replace("  g(n);\n", &format!("  g(n);\n  {line}\n"));
        let lambda = add("go(() -> g(n));");
        for (write, user, want) in [
            ("n += 1;", &lambda, true),
            ("n = 2;", &lambda, true),
            ("n >>>= 2;", &lambda, true),
            ("n++;", &lambda, true),
            ("-- n;", &lambda, true),
            ("(n)++;", &lambda, true),
            ("if (a == 1) n=2;", &lambda, true),
            ("n += 1;", &add("go(new R() { int x = n; });"), true),
            ("n += 1;", &add("class C { int x = n; }"), true),
            // A new use in an old lambda is on a new line.
            ("n += 1;", &add("h(n); go(() ->\n1);"), true),
            // Old code in a new lambda is not.
            (
                "n += 1;",
                &base.replace("  g(n);\n", "  go(() -> {\n  g(n);\n  });\n"),
                true,
            ),
            ("n += 1;", &add("g(n + 1);"), false),
            (
                "n += 1;",
                &add("g(new R(n)); if (a > n) { g(K.class); }"),
                false,
            ),
            ("n += 1;", &add("go(() -> g(a));"), false),
            (
                "n += 1;",
                &add("go(() -> {\n  g(a);\n  });\n  g(2);"),
                false,
            ),
            ("g(n + 1);", &lambda, false),
            ("g(n == 1, n <= 1, n >= 1, n != 1);", &lambda, false),
            ("this.n = 1; k.n++;", &lambda, false),
            ("m = n;", &lambda, false),
        ] {
            let written = add(write);
            let names = shared_names(base, &written, user);
            assert_eq!(names.contains("n"), want, "{write}\n{user}");
        }
    }

    /// The findings and parses for one method changed to have `ours` and
    /// `theirs`.
    fn count(ours: &str, theirs: &str) -> (usize, usize) {
        let text = |a: &str, b: &str| {
            format!("class K {{\n  void f(int a) {{\n    int n = a;\n    {a}\n    g(n);\n    {b}\n  }}\n}}\n")
        };
        let (base, merged) = (text("", ""), text(ours, theirs));
        let (ours, theirs) = (text(ours, ""), text("", theirs));
        let versions = FileVersions {
            path: "K.java",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        };
        // Without kept trees, every tree the check asks for is a parse.
        let files = [analyze_file(&versions, false).expect("parses")];
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &[], None, &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_without_both_changes() {
        for (ours, theirs) in [
            ("n += 1;", ""),
            ("n += 1;", "g(n + 2);"),
            ("", "go(() -> g(n));"),
            ("g(n + 2);", "go(() -> g(n));"),
            ("n += 1;", "go(() -> g(a));"),
            ("a += 1;", "go(() -> g(n));"),
        ] {
            assert_eq!(count(ours, theirs), (0, 0), "{ours} {theirs}");
            assert_eq!(count(theirs, ours), (0, 0), "{theirs} {ours}");
        }
        // Each version once.
        assert_eq!(count("n += 1;", "go(() -> g(n));"), (1, 4));
        assert_eq!(count("go(() -> g(n));", "n += 1;"), (1, 4));
    }

    #[test]
    fn a_jdk_type_is_known_by_its_import() {
        for (name, imports, want) in [
            ("Runnable", &[][..], true),
            ("Runnable", &["java.util.*"], true),
            ("Runnable", &["p.Runnable"], false),
            ("Runnable", &["static p.K.Runnable"], false),
            ("Supplier", &["java.util.function.Supplier"], true),
            ("Supplier", &["java.util.function.*"], false),
            ("Supplier", &["p.Supplier"], false),
            ("Supplier", &[], false),
            ("Base", &[], false),
        ] {
            let imports: Vec<String> = imports.iter().map(|i| i.to_string()).collect();
            assert_eq!(
                is_plain_jdk_type(name, &imports),
                want,
                "{name} {imports:?}"
            );
        }
        assert!(may_declare_type("interface Runnable { }", "Runnable"));
        assert!(!may_declare_type(
            "class K implements Runnable { }",
            "Runnable"
        ));
    }

    #[test]
    fn a_long_snippet_is_cut_between_characters() {
        assert_eq!(snippet(&"é".repeat(60)), "é".repeat(60));
        assert_eq!(snippet(&"é".repeat(61)), format!("{}...", "é".repeat(60)));
    }
}
