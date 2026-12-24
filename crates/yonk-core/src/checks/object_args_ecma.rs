//! Part of check 5, [`FindingKind::MissingField`]: one side makes a key of a
//! function's object parameter required, `f({ a, b }: { a: T; b: T })`, while
//! the other side adds a call whose object literal lacks it, `f({ a: 1 })`
//! (bead yonk-qlrmh). Each side builds; the merge does not. The call is in the
//! file that declares the function or in one that imports it by name.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The function is a top-level declaration, or a `const` without a type
//!   that is directly a function. It is declared once (no overloads), has no
//!   type parameters and takes the same number of parameters in all four
//!   versions.
//! - The parameter's type is an object type written in place, with plain keys
//!   only. A key that the parameter's pattern gives a default doesn't count.
//! - The argument is an object literal without a spread, or a computed,
//!   numeric or escaped key, and no argument before it is a spread. A call
//!   with type arguments is not judged.
//! - Every mention of the name in the file with the call is on a short list
//!   of uses that can't give it another meaning there ([`is_harmless`]).
//! - The import is a relative path that names one file of the merge.
//! - The file turns off no type errors (`@ts-ignore` and the like).
//! - The side that changed the parameter has no such call left itself.
//!
//! Limits: a named type is left to the fields check. Methods, default and
//! namespace imports, re-exports, path aliases, JavaScript callers and files
//! outside the merge are not seen.
//!
//! Which function changed is read from the entities' headers, so a merge
//! without such a change walks no tree and parses nothing again.

use super::fields::ts_object_members;
use super::keys_ecma::resolves_to;
use super::{
    def_texts, mentions, node_field, plain_string, strip_dup_suffix, unwrapped, uses_ts, walk,
    FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::entity_diff::header;
use crate::{EntityKind, Language};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::{Node, Tree};

/// The longest call, in characters, that a message quotes in full.
const MAX_QUOTED: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check_home(files, home, side, out);
        }
    }
}

/// Whether `lang` checks the types of arguments.
fn is_typed(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// Report calls that the keys `side` made required in `files[home]` break.
fn check_home(
    files: &[FileAnalysis],
    home: usize,
    side: MergeSide,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let f = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    // Texts and entities only: most merges stop here, before any tree is read.
    let names = candidates(files, f, x, y);
    if names.is_empty() {
        return None;
    }
    let shapes = |v: usize| Some(functions(&*f.tree(v)?, f.src[v], &names));
    let (base, after) = (shapes(BASE)?, shapes(x)?);
    let may_change = names.iter().any(
        |name| matches!((known(&base, name), known(&after, name)), (Some(b), Some(a)) if a != b),
    );
    if !may_change {
        return None;
    }
    let (using, merged) = (shapes(y)?, shapes(MERGED)?);
    for name in names {
        let (Some(b), Some(a), Some(u), Some(m)) = (
            known(&base, name),
            known(&after, name),
            known(&using, name),
            known(&merged, name),
        ) else {
            continue;
        };
        let missing = newly_required(b, a, u, m);
        if missing.is_empty() {
            continue;
        }
        let target = Target {
            files,
            home,
            name,
            exported: exports(&*f.tree(MERGED)?, f.src[MERGED], name),
            missing,
        };
        target.report(side, out);
    }
    Some(())
}

/// The functions of `f` whose header version `x` changed to one with an object
/// type, and that version `y` may have added a call of.
fn candidates<'f>(
    files: &[FileAnalysis],
    f: &'f FileAnalysis,
    x: usize,
    y: usize,
) -> BTreeSet<&'f str> {
    if !is_typed(f.lang)
        || f.src[x] == f.src[BASE]
        || f.src[MERGED] == f.src[y]
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return BTreeSet::new();
    }
    let changed = |name: &str| {
        let (before, after) = (def_texts(f, BASE, name), def_texts(f, x, name));
        let ([before], [after]) = (before.as_slice(), after.as_slice()) else {
            return false;
        };
        if before == after {
            return false;
        }
        let after = header(f.lang, after);
        has_object_type(&after) && header(f.lang, before) != after
    };
    let may_be_called = |name: &str| {
        files.iter().any(|g| {
            is_typed(g.lang)
                && g.src[y] != g.src[BASE]
                && mentions(g.src[y], name)
                && mentions(g.src[MERGED], name)
        })
    };
    f.entities[x]
        .iter()
        .filter(|e| matches!(e.kind, EntityKind::Function | EntityKind::Constant))
        .map(|e| strip_dup_suffix(&e.name))
        .filter(|name| changed(name) && may_be_called(name))
        .collect()
}

/// Whether a `{` follows a `:` in `header`, as in `p: { a: number }`.
fn has_object_type(header: &str) -> bool {
    header
        .split(':')
        .skip(1)
        .any(|after| after.trim_start().starts_with('{'))
}

type Names<'a> = BTreeSet<&'a str>;

/// The keys of one object parameter.
#[derive(Default, PartialEq, Eq)]
struct Shape<'a> {
    required: Names<'a>,
    /// Those with a default in the parameter's pattern.
    defaulted: Names<'a>,
}

/// One entry per parameter; `None` if its keys are unknown.
type Parameters<'a> = Vec<Option<Shape<'a>>>;

/// The functions of one version by name; `None` if one can't be judged.
type Functions<'a> = HashMap<&'a str, Option<Parameters<'a>>>;

/// The parameters of function `name`, if known.
fn known<'s, 'a>(functions: &'s Functions<'a>, name: &str) -> Option<&'s Parameters<'a>> {
    functions.get(name)?.as_ref()
}

/// The keys that `x` made required, in the merge too, by parameter position.
fn newly_required<'a>(
    base: &Parameters<'a>,
    x: &Parameters<'a>,
    y: &Parameters<'a>,
    merged: &Parameters<'a>,
) -> BTreeMap<usize, Names<'a>> {
    if [base, y, merged].iter().any(|p| p.len() != x.len()) {
        return BTreeMap::new();
    }
    let positions = base.iter().zip(x).zip(y.iter().zip(merged)).enumerate();
    positions
        .filter_map(|(i, ((b, x), (y, m)))| {
            let (b, x, y, m) = (b.as_ref()?, x.as_ref()?, y.as_ref()?, m.as_ref()?);
            let names: Names = x
                .required
                .iter()
                .copied()
                .filter(|k| {
                    m.required.contains(k)
                        && !b.required.contains(k)
                        && !y.required.contains(k)
                        && ![b, x, y, m].iter().any(|s| s.defaulted.contains(k))
                })
                .collect();
            (!names.is_empty()).then_some((i, names))
        })
        .collect()
}

/// The top-level functions of the module that are in `names`.
fn functions<'a>(tree: &Tree, src: &'a str, names: &BTreeSet<&str>) -> Functions<'a> {
    let mut out = Functions::new();
    let mut add = |named: Node, function: Option<Node>| {
        if let Some(name) = node_field(named, "name", src).filter(|n| names.contains(n)) {
            let found = function.and_then(|f| parameters(f, src));
            // A name declared twice is not known.
            out.entry(name).and_modify(|p| *p = None).or_insert(found);
        }
    };
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let node = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(node) = node else {
            continue;
        };
        match node.kind() {
            "function_declaration" => add(node, Some(node)),
            // An overload.
            "function_signature" => add(node, None),
            "lexical_declaration" | "variable_declaration" => {
                let constant = node_field(node, "kind", src) == Some("const");
                let mut c = node.walk();
                for declarator in node.named_children(&mut c) {
                    // An annotation says more than the value.
                    let function = declarator.child_by_field_name("value").filter(|v| {
                        constant
                            && declarator.child_by_field_name("type").is_none()
                            && matches!(v.kind(), "arrow_function" | "function_expression")
                    });
                    add(declarator, function);
                }
            }
            _ => {}
        }
    }
    out
}

/// The parameters that callers of `function` pass; `None` if it is generic or
/// has a parameter list that can't be read.
fn parameters<'a>(function: Node, src: &'a str) -> Option<Parameters<'a>> {
    if function.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let list = function.child_by_field_name("parameters")?;
    let mut c = list.walk();
    let mut out = Parameters::new();
    for parameter in list.named_children(&mut c) {
        match parameter.kind() {
            "comment" => continue,
            "required_parameter" | "optional_parameter" => {}
            _ => return None,
        }
        let pattern = parameter.child_by_field_name("pattern")?;
        if pattern.kind() != "this" {
            out.push(shape(parameter, pattern, src));
        }
    }
    Some(out)
}

/// The keys of the object type written at `parameter`; `None` if they can't
/// be read for certain.
fn shape<'a>(parameter: Node, pattern: Node, src: &'a str) -> Option<Shape<'a>> {
    let mut shape = Shape::default();
    match pattern.kind() {
        "identifier" => {}
        "object_pattern" => shape.defaulted = defaulted(pattern, src)?,
        _ => return None,
    }
    let annotation = parameter.child_by_field_name("type")?;
    let mut c = annotation.walk();
    let written = annotation
        .named_children(&mut c)
        .find(|n| n.kind() != "comment")
        .filter(|n| n.kind() == "object_type")?;
    for member in ts_object_members(written, src) {
        let name = member.name.filter(|n| is_plain(n))?;
        if member.required {
            shape.required.insert(name);
        }
    }
    Some(shape)
}

/// Whether a key's text is its name: `"\x61"` is `a`, and `0x1` is `1`.
fn is_plain(key: &str) -> bool {
    !key.contains('\\') && !key.starts_with(|c: char| c.is_ascii_digit())
}

/// The keys that an object pattern gives a default: `{ a = 1, b: c = 2 }`.
fn defaulted<'a>(pattern: Node, src: &'a str) -> Option<Names<'a>> {
    let mut out = Names::new();
    let mut c = pattern.walk();
    for entry in pattern.named_children(&mut c) {
        match entry.kind() {
            "object_assignment_pattern" => {
                out.insert(node_field(entry, "left", src)?);
            }
            "pair_pattern" => {
                let value = entry.child_by_field_name("value")?;
                if value.kind() == "assignment_pattern" {
                    out.insert(key_name(entry.child_by_field_name("key")?, src)?);
                }
            }
            _ => {}
        }
    }
    Some(out)
}

/// The name a key in an object literal or pattern stands for; `None` if it is
/// computed, numeric or escaped.
fn key_name<'a>(key: Node, src: &'a str) -> Option<&'a str> {
    match key.kind() {
        "property_identifier" | "shorthand_property_identifier" => src.get(key.byte_range()),
        _ => plain_string(key, src),
    }
    .filter(|name| is_plain(name))
}

/// A call that lacks required keys.
struct Broken<'f> {
    /// Its text, white space collapsed.
    text: String,
    /// What the file calls the function.
    local: String,
    missing: Names<'f>,
}

/// Function `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// The merged home file exports it under its name.
    exported: bool,
    /// The newly required keys, by parameter position.
    missing: BTreeMap<usize, Names<'f>>,
}

impl<'f> Target<'f, '_> {
    /// Report the first broken call that `side`'s other side added to each
    /// file, unless `side` itself has a broken call or can't be judged.
    fn report(&self, side: MergeSide, out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        let own = |i: usize| self.broken(i, x).is_some_and(|b| b.is_empty());
        if !(0..self.files.len()).all(own) {
            return;
        }
        for (i, f) in self.files.iter().enumerate() {
            if f.src[y] != f.src[BASE] {
                if let Some(call) = self.added(i, y) {
                    out.push(self.finding(f.path, side, &call));
                }
            }
        }
    }

    /// The first broken call of merged file `i` that version `y` added.
    fn added(&self, i: usize, y: usize) -> Option<Broken<'f>> {
        let merged = self.broken(i, MERGED).filter(|b| !b.is_empty())?;
        let (using, base) = (self.broken(i, y)?, self.broken(i, BASE)?);
        let count = |calls: &[Broken], text: &str| calls.iter().filter(|c| c.text == text).count();
        merged
            .into_iter()
            .find(|c| count(&using, &c.text) > count(&base, &c.text))
    }

    /// The broken calls in version `v` of file `i`; `None` if the file can't
    /// be judged.
    fn broken(&self, i: usize, v: usize) -> Option<Vec<Broken<'f>>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        let mut out = Vec::new();
        if !is_typed(f.lang) || (i != self.home && !self.exported) || !mentions(src, self.name) {
            return Some(out);
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let locals: Vec<&str> = if i == self.home {
            vec![self.name]
        } else {
            imports(tree, src, self.name)
                .into_iter()
                .filter(|(_, source)| self.is_home(f.path, source))
                .map(|(local, _)| local)
                .collect()
        };
        if locals.is_empty() {
            return Some(out);
        }
        let silenced = ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"];
        if silenced.iter().any(|s| src.contains(s)) {
            return None;
        }
        let mut known = true;
        let mut declared = false;
        walk(tree, |node| {
            if !known || !is_name(node, src, &locals) {
                return;
            }
            let Some(parent) = node.parent() else {
                return;
            };
            if is_declaration(parent, node) {
                known = i == self.home && !declared && is_top_level(parent);
                declared = true;
            } else if parent.kind() == "call_expression" {
                out.extend(self.judge(parent, node, src));
            } else {
                known = is_harmless(parent, node);
            }
        });
        known.then_some(out)
    }

    /// `call`, a call of `callee`, if an object literal in it lacks a key.
    fn judge(&self, call: Node, callee: Node, src: &str) -> Option<Broken<'f>> {
        let arguments = call
            .child_by_field_name("arguments")
            .filter(|a| a.kind() == "arguments")?;
        if !is_field(call, "function", callee)
            || call.child_by_field_name("type_arguments").is_some()
        {
            return None;
        }
        let mut missing = Names::new();
        let mut c = arguments.walk();
        let passed = arguments
            .named_children(&mut c)
            .filter(|n| n.kind() != "comment")
            // What follows a spread has no known position.
            .take_while(|n| n.kind() != "spread_element");
        for (position, argument) in passed.enumerate() {
            let Some(required) = self.missing.get(&position) else {
                continue;
            };
            if let Some(keys) = literal_keys(unwrapped(argument), src) {
                missing.extend(required.iter().copied().filter(|k| !keys.contains(k)));
            }
        }
        if missing.is_empty() {
            return None;
        }
        let words: Vec<&str> = src.get(call.byte_range())?.split_whitespace().collect();
        Some(Broken {
            text: words.join(" "),
            local: src.get(callee.byte_range())?.to_string(),
            missing,
        })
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

    fn finding(&self, path: Option<&str>, side: MergeSide, call: &Broken) -> Finding {
        let keys = match call.missing.len() {
            1 => "a required key",
            _ => "required keys",
        };
        // A backtick would end the quote.
        let text = if call.text.chars().count() > MAX_QUOTED || call.text.contains('`') {
            format!("{}({{ .. }})", call.local)
        } else {
            call.text.clone()
        };
        Finding {
            path: path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: self.name.to_string(),
            side: Some(side),
            message: format!(
                "{} made {} {keys} of the argument of `{}`, but {} added `{text}`",
                side.name(),
                listed(&call.missing),
                self.name,
                side.other().name(),
            ),
        }
    }
}

/// The keys of the object literal `node`; `None` if it is something else or
/// may have keys that can't be read.
fn literal_keys<'a>(node: Node, src: &'a str) -> Option<Names<'a>> {
    if node.kind() != "object" {
        return None;
    }
    let mut keys = Names::new();
    let mut c = node.walk();
    for entry in node.named_children(&mut c) {
        let key = match entry.kind() {
            "comment" => continue,
            "pair" => entry.child_by_field_name("key")?,
            "method_definition" => entry.child_by_field_name("name")?,
            "shorthand_property_identifier" => entry,
            _ => return None, // A spread may pass anything.
        };
        keys.insert(key_name(key, src)?);
    }
    Some(keys)
}

/// Whether `node` is one of `names` as a value, or the name of a class, which
/// TypeScript's grammar makes a type.
fn is_name(node: Node, src: &str, names: &[&str]) -> bool {
    let kind = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => node.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "class_declaration" | "abstract_class_declaration" | "class"
            )
        }),
        _ => false,
    };
    kind && src
        .get(node.byte_range())
        .is_some_and(|t| names.contains(&t))
}

/// Whether `node` is the name that the function or variable `parent` declares.
fn is_declaration(parent: Node, node: Node) -> bool {
    matches!(
        parent.kind(),
        "function_declaration" | "variable_declarator"
    ) && is_field(parent, "name", node)
}

/// Whether the mention `node` of the function neither binds the name again
/// nor can change the function.
fn is_harmless(parent: Node, node: Node) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true, // `{ f }` only reads it.
        "identifier" => {}
        _ => return false,
    }
    match parent.kind() {
        "variable_declarator" => is_field(parent, "value", node),
        "assignment_expression" => is_field(parent, "right", node),
        "arrow_function" => is_field(parent, "body", node),
        "arguments" | "array" | "pair" | "return_statement" | "member_expression"
        | "import_specifier" | "export_specifier" | "export_statement" | "type_query"
        | "jsx_expression" | "as_expression" | "binary_expression" | "ternary_expression" => true,
        _ => false,
    }
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == kind);
    found
}

/// Whether the function declaration or declarator `node` is a statement of the
/// module, exported or not.
fn is_top_level(node: Node) -> bool {
    let statement = match node.kind() {
        "variable_declarator" => node.parent(),
        _ => Some(node),
    };
    let around = match statement.and_then(|s| s.parent()) {
        Some(e) if e.kind() == "export_statement" => e.parent(),
        around => around,
    };
    around.is_some_and(|p| p.kind() == "program")
}

/// Whether the module exports its own value `name` under that name.
fn exports(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter(|n| {
            n.kind() == "export_statement"
                && n.child_by_field_name("source").is_none()
                && !has_child(*n, "default")
                && !has_child(*n, "type")
        })
        .any(|statement| {
            let mut c = statement.walk();
            let found = statement.named_children(&mut c).any(|part| {
                let item = match part.kind() {
                    "function_declaration" => return node_field(part, "name", src) == Some(name),
                    "lexical_declaration" => "variable_declarator",
                    "export_clause" => "export_specifier",
                    _ => return false,
                };
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == item
                        && n.child_by_field_name("alias").is_none()
                        && !has_child(n, "type")
                        && node_field(n, "name", src) == Some(name)
                });
                found
            });
            found
        });
    found
}

/// The local names a file's `import { name }` and `import { name as local }`
/// bind to a value, each with the module it comes from.
fn imports<'a>(tree: &Tree, src: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" || has_child(statement, "type") {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                for spec in named.named_children(&mut c) {
                    if spec.kind() == "import_specifier"
                        && !has_child(spec, "type")
                        && node_field(spec, "name", src) == Some(name)
                    {
                        let local = node_field(spec, "alias", src)
                            .or_else(|| node_field(spec, "name", src));
                        out.extend(local.map(|l| (l, source)));
                    }
                }
            }
        }
    }
    out
}

/// `` `a`, `b` and `c` ``.
fn listed(names: &Names) -> String {
    let mut out = String::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push_str(if i + 1 == names.len() { " and " } else { ", " });
        }
        out.push('`');
        out.push_str(name);
        out.push('`');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    /// The findings of a merge in which theirs edits `f.ts` from `base` to
    /// `theirs` and ours adds a call, and how many parses they took.
    fn check(base: &str, theirs: &str) -> (usize, usize) {
        let user = "import { f } from \"./f\";\n\nexport const x = f({ a: 1 });\n";
        let versions = [
            FileVersions {
                path: "f.ts",
                base,
                ours: base,
                theirs,
                merged: theirs,
            },
            FileVersions {
                path: "b.ts",
                base: "",
                ours: user,
                theirs: "",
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
    fn it_parses_nothing_unless_an_object_parameter_changed() {
        let f = "export function f({ a }: { a: number }) {\n  return a;\n}\n";
        let required = f.replace("{ a: number }", "{ a: number; b: number }");
        let plain = "export function f(a: number) {\n  return a;\n}\n";
        let named = "type P = { a: number };\nexport function f(p: P) {\n  return p.a;\n}\n";
        let beside = format!("{f}\nexport function g({{ a }}: {{ a: number }}) {{}}\n");
        for (name, base, theirs) in [
            ("a body", f, f.replace("return a", "return a + 1")),
            (
                "an object in the body",
                f,
                f.replace("return a", "const o: { b: number } = { b: a };\n  return o"),
            ),
            (
                "a plain parameter",
                plain,
                plain.replace("a: number", "a: string"),
            ),
            (
                "a named type",
                named,
                named.replace("a: number", "a: number; b: number"),
            ),
            (
                "another function",
                &beside,
                beside.replace(
                    "g({ a }: { a: number }",
                    "g({ a }: { a: number; b: number }",
                ),
            ),
            ("a new function", f, beside.clone()),
        ] {
            assert_eq!(check(base, &theirs), (0, 0), "{name}");
        }
        let (found, parses) = check(f, &required);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }
}
