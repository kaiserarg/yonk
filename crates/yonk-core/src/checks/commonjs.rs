//! A `require` of a name the other side dropped from `module.exports` (bead
//! yonk-k7p9r). Git merges this clean, and the name is `undefined` at run
//! time.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The module's only export is one top-level `module.exports = { .. }` with
//!   plain keys, and nothing else in it mentions `exports` ([`exports`]).
//! - The other side added `const { h } = require("./a")` or `require("./a").h`
//!   where a missing name matters: no default, no test of the name, no `try`
//!   and no mock ([`Target::uses`]).
//! - The path is relative and names one file of the merge.
//! - No merged file assigns to a member of that name.
//!
//! Limits: `const a = require("./a"); a.h` and a dropped `exports.h = ..` line
//! are not seen. Files outside the merge are not read: an unchanged `a.js`
//! beside a changed `a/index.js`, or an `a/package.json` that names another
//! main file, goes unnoticed.
//!
//! What was dropped is guessed from the texts first, so a merge without such a
//! change walks no tree and parses nothing again.

use super::keys_ecma::resolves_to;
use super::{
    mentions, node_field, plain_string, unwrapped, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, BASE, MERGED,
};
use crate::Language;
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Names every object has without exporting them.
const INHERITED: [&str; 8] = [
    "constructor",
    "toString",
    "toLocaleString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "__proto__",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let names = candidates(files, home, side, opaque);
            if names.is_empty() {
                continue;
            }
            for name in dropped(f, side, names).unwrap_or_default() {
                Target { files, home, name }.check(side, out);
            }
        }
    }
}

/// The names `side` may have dropped from the exports of `files[home]` while
/// the other side added a `require` of them, judged by the texts alone.
fn candidates<'a>(
    files: &[FileAnalysis<'a>],
    home: usize,
    side: MergeSide,
    opaque: &[&str],
) -> BTreeSet<&'a str> {
    let (x, y) = (side.version(), side.other().version());
    let none = BTreeSet::new();
    let Some(f) = files.get(home) else {
        return none;
    };
    if f.lang != Language::JavaScript || f.src[x] == f.src[BASE] || !(0..4).all(|v| f.tree_ok(v)) {
        return none;
    }
    let (Some(before), Some(after)) = (export_slice(f.src[BASE]), export_slice(f.src[x])) else {
        return none;
    };
    if before == after {
        return none;
    }
    // Counts, not sets: `{ h, g: h }` still says `h` as `{ g: h }`.
    let (before, after) = (words(before), words(after));
    let may_use = |name: &str| {
        files.iter().enumerate().any(|(i, g)| {
            i != home
                && uses_ts(g.lang)
                && g.src[y] != g.src[BASE]
                && [y, MERGED]
                    .iter()
                    .all(|&v| mentions(g.src[v], "require") && mentions(g.src[v], name))
        })
    };
    before
        .into_iter()
        .filter(|(name, count)| {
            after.get(name).copied().unwrap_or(0) < *count
                && !INHERITED.contains(name)
                && may_use(name)
                && !opaque.iter().any(|text| mentions(text, name))
        })
        .map(|(name, _)| name)
        .collect()
}

/// The text of the first object literal assigned to `module.exports`, up to
/// the matching brace. Braces in strings and comments count too: this only
/// decides whether to look at the tree.
fn export_slice(src: &str) -> Option<&str> {
    let object = src.match_indices("module.exports").find_map(|(i, found)| {
        let value = src.get(i + found.len()..)?.trim_start().strip_prefix('=')?;
        Some(value.trim_start()).filter(|v| v.starts_with('{'))
    })?;
    let mut depth = 0usize;
    for (i, c) in object.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 {
            return object.get(..i);
        }
    }
    None
}

/// How often `text` has each word that can be an identifier.
fn words(text: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
        if !word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit()) {
            *out.entry(word).or_insert(0) += 1;
        }
    }
    out
}

/// Those of `names` that `side` surely dropped from the exports of `f`, and
/// that the merge lacks too; `None` if some version's exports are unknown.
fn dropped<'a>(
    f: &FileAnalysis<'a>,
    side: MergeSide,
    mut names: BTreeSet<&'a str>,
) -> Option<BTreeSet<&'a str>> {
    for (v, exported) in [
        (BASE, true),
        (side.version(), false),
        (MERGED, false),
        (side.other().version(), true),
    ] {
        let keys = exports(&*f.tree(v)?, f.src[v])?;
        names.retain(|name| keys.contains(name) == exported);
        if names.is_empty() {
            break;
        }
    }
    Some(names)
}

/// The names a CommonJS module exports; `None` unless its one mention of
/// `exports` is a top-level `module.exports = { .. }` whose keys are all plain.
fn exports<'a>(tree: &Tree, src: &'a str) -> Option<HashSet<&'a str>> {
    let root = tree.root_node();
    let mut c = root.walk();
    let (left, object) = root.named_children(&mut c).find_map(|statement| {
        let assignment = (statement.kind() == "expression_statement")
            .then(|| statement.named_child(0))
            .flatten()
            .filter(|n| n.kind() == "assignment_expression")?;
        let left = assignment.child_by_field_name("left")?;
        let right = assignment.child_by_field_name("right")?;
        let matches = left.kind() == "member_expression"
            && node_field(left, "object", src) == Some("module")
            && node_field(left, "property", src) == Some("exports")
            && right.kind() == "object";
        matches.then_some((left, right))
    })?;

    let mut known = true;
    walk(tree, |node| {
        let text = match node.kind() {
            "export_statement" => {
                known = false;
                return;
            }
            "identifier"
            | "property_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern" => src.get(node.byte_range()),
            _ => return,
        };
        known &= match text {
            Some("exports") => is_field(left, "property", node),
            Some("module") if node.kind() != "property_identifier" => {
                is_field(left, "object", node)
                    // `require.main === module`
                    || node.parent().is_some_and(|p| p.kind() == "binary_expression")
            }
            _ => true,
        };
    });
    if !known {
        return None;
    }

    let mut keys = HashSet::new();
    let mut c = object.walk();
    for entry in object.named_children(&mut c) {
        let key = match entry.kind() {
            "comment" => continue,
            "shorthand_property_identifier" => src.get(entry.byte_range()),
            "pair" => key_name(entry.child_by_field_name("key")?, src),
            "method_definition" => key_name(entry.child_by_field_name("name")?, src),
            _ => None,
        };
        keys.insert(key.filter(|k| !k.contains('\\') && *k != "__proto__")?);
    }
    Some(keys)
}

/// The name of a key written as an identifier or a string without escapes.
fn key_name<'a>(key: Node, src: &'a str) -> Option<&'a str> {
    match key.kind() {
        "property_identifier" => src.get(key.byte_range()),
        _ => plain_string(key, src),
    }
}

/// One place that needs the name from the module.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Use<'a> {
    /// `require("./a").h`, not `const { h } = require("./a")`.
    member: bool,
    /// The path as written.
    source: &'a str,
}

/// The name `name` that `files[home]` no longer exports.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'a str,
}

impl<'a> Target<'_, 'a> {
    /// Report each file with a `require` of the name that the other side
    /// added; `None` if that can't be told.
    fn check(&self, side: MergeSide, out: &mut Vec<Finding>) -> Option<()> {
        let (x, y) = (side.version(), side.other().version());
        let home = self.files.get(self.home)?.path?;
        // Over all files, so that a use which only moved is not a new one.
        let (mut before, mut after) = (0, 0);
        let mut found = Vec::new();
        for f in self.files {
            if !uses_ts(f.lang) || f.src[x] == f.src[MERGED] {
                continue;
            }
            let dropping = self.uses(f, x)?;
            before += dropping.len();
            let Some(merged) = self.uses(f, MERGED) else {
                continue;
            };
            after += merged.len();
            if merged.len() <= dropping.len() {
                continue;
            }
            let (Some(using), Some(base)) = (self.uses(f, y), self.uses(f, BASE)) else {
                continue;
            };
            if using.len() <= base.len() {
                continue;
            }
            // The first use the dropping side has fewer of.
            let count = |uses: &[Use], one: &Use| uses.iter().filter(|u| *u == one).count();
            let new = merged
                .iter()
                .find(|u| count(&merged, u) > count(&dropping, u));
            found.extend(new.map(|u| (f.path, *u)));
        }
        if after <= before || found.is_empty() || self.assigned()? {
            return None;
        }
        let name = self.name;
        for (path, new) in found {
            // The definition is gone as well: `broken_references` said so.
            let reported = out.iter().any(|o| {
                o.kind == FindingKind::BrokenReference
                    && o.path.as_deref() == path
                    && o.symbol == name
                    && o.side == Some(side)
            });
            if reported {
                continue;
            }
            let source = new.source;
            let added = if new.member {
                format!("require(\"{source}\").{name}")
            } else {
                format!("const {{ {name} }} = require(\"{source}\")")
            };
            out.push(Finding {
                path: path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} dropped `{name}` from `module.exports` of `{home}`, but {} added `{added}`",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
        Some(())
    }

    /// Whether a merged file assigns to a member of this name, which may put
    /// it back; `None` if a file can't be read.
    fn assigned(&self) -> Option<bool> {
        for f in self.files {
            let src = f.src[MERGED];
            if !uses_ts(f.lang) || !mentions(src, self.name) {
                continue;
            }
            if !f.tree_ok(MERGED) {
                return None;
            }
            let mut found = false;
            walk(&*f.tree(MERGED)?, |node| {
                let member = match node.kind() {
                    "member_expression" => node_field(node, "property", src),
                    "subscript_expression" => node
                        .child_by_field_name("index")
                        .and_then(|i| plain_string(i, src)),
                    _ => return,
                };
                found |= member == Some(self.name) && is_assigned(node);
            });
            if found {
                return Some(true);
            }
        }
        Some(false)
    }

    /// The places where version `v` of `f` needs the name from the module;
    /// `None` if the file can't be judged.
    fn uses(&self, f: &FileAnalysis<'a>, v: usize) -> Option<Vec<Use<'a>>> {
        let src = f.src[v];
        if !mentions(src, "require") || !mentions(src, self.name) {
            return Some(Vec::new());
        }
        let mocks = [".mock(", ".doMock(", ".setMock("];
        if !f.tree_ok(v) || mocks.iter().any(|m| src.contains(m)) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let mut known = true;
        // Each use with the local name it binds, if any.
        let mut found: Vec<(Use<'a>, Option<&'a str>)> = Vec::new();
        walk(tree, |node| {
            if !is_name(node) || src.get(node.byte_range()) != Some("require") {
                return;
            }
            let Some(parent) = node.parent() else {
                return;
            };
            match parent.kind() {
                "call_expression" if is_field(parent, "function", node) => {
                    let source = required(parent, src).filter(|s| self.is_home(f.path, s));
                    if let Some(source) = source {
                        self.uses_of(parent, src, source, &mut found);
                    }
                }
                "member_expression" if is_field(parent, "object", node) => {}
                "unary_expression" if node_field(parent, "operator", src) == Some("typeof") => {}
                _ => known = false, // It may be another function here.
            }
        });
        if !known {
            return None;
        }
        let locals: HashSet<&str> = found.iter().filter_map(|(_, local)| *local).collect();
        let mut guarded = HashSet::new();
        if !locals.is_empty() {
            walk(tree, |node| {
                if !is_name(node) {
                    return;
                }
                let name = src.get(node.byte_range()).and_then(|n| locals.get(n));
                if let Some(name) = name {
                    if is_tested(node, src) || is_assigned(node) {
                        guarded.insert(*name);
                    }
                }
            });
        }
        found.retain(|(_, local)| !local.is_some_and(|l| guarded.contains(l)));
        Some(found.into_iter().map(|(u, _)| u).collect())
    }

    /// Add what `call`, a `require` of the module, takes the name for.
    fn uses_of(
        &self,
        call: Node,
        src: &'a str,
        source: &'a str,
        found: &mut Vec<(Use<'a>, Option<&'a str>)>,
    ) {
        let in_try = || {
            std::iter::successors(call.parent(), |n| n.parent())
                .any(|n| n.kind() == "try_statement")
        };
        let (value, Some(parent)) = outside(call) else {
            return;
        };
        if parent.kind() == "variable_declarator" && is_field(parent, "value", value) {
            let pattern = parent
                .child_by_field_name("name")
                .filter(|n| n.kind() == "object_pattern");
            let Some(pattern) = pattern else {
                return;
            };
            let mut c = pattern.walk();
            for entry in pattern.named_children(&mut c) {
                let local = match entry.kind() {
                    "shorthand_property_identifier_pattern"
                        if src.get(entry.byte_range()) == Some(self.name) =>
                    {
                        Some(self.name)
                    }
                    "pair_pattern" => {
                        let key = entry.child_by_field_name("key");
                        if key.and_then(|k| key_name(k, src)) != Some(self.name) {
                            continue;
                        }
                        match entry.child_by_field_name("value") {
                            Some(v) if v.kind() == "identifier" => src.get(v.byte_range()),
                            Some(v) if matches!(v.kind(), "object_pattern" | "array_pattern") => {
                                None
                            }
                            _ => continue, // It has a default.
                        }
                    }
                    _ => continue,
                };
                if !in_try() {
                    let member = false;
                    found.push((Use { member, source }, local));
                }
            }
            return;
        }
        if parent.kind() != "member_expression"
            || !is_field(parent, "object", value)
            || node_field(parent, "property", src) != Some(self.name)
            || is_optional(parent)
        {
            return;
        }
        let (value, Some(around)) = outside(parent) else {
            return;
        };
        let bound = |field: &str| {
            around
                .child_by_field_name(field)
                .filter(|n| n.kind() == "identifier")
                .and_then(|n| src.get(n.byte_range()))
        };
        let local = match around.kind() {
            "variable_declarator" if is_field(around, "value", value) => bound("name"),
            "assignment_expression" if is_field(around, "right", value) => bound("left"),
            "call_expression" if is_field(around, "function", value) && !is_optional(around) => {
                None
            }
            "member_expression" if is_field(around, "object", value) && !is_optional(around) => {
                None
            }
            "new_expression" if is_field(around, "constructor", value) => None,
            "pair" if is_field(around, "value", value) => None,
            "return_statement" => None,
            _ => return, // It may be a test of the name.
        };
        // `h = require("./a").h` assigns the local itself, so `uses` drops it.
        if !in_try() {
            let member = true;
            found.push((Use { member, source }, local));
        }
    }

    /// Whether `source`, required in the file at `importer`, is the module and
    /// no other file of the merge.
    fn is_home(&self, importer: Option<&str>, source: &str) -> bool {
        let names = |f: &FileAnalysis| {
            uses_ts(f.lang) && resolves_to(importer, source, f.path) == Some(true)
        };
        let Some(home) = self.files.get(self.home).filter(|f| names(f)) else {
            return false;
        };
        // `resolves_to` ignores extensions, but `require` only adds `.js`.
        let extension = match extension(source) {
            Some(e @ ("js" | "cjs" | "jsx")) => e,
            Some("mjs" | "ts" | "tsx" | "mts" | "cts") => return false,
            _ => "js",
        };
        home.path.and_then(self::extension) == Some(extension)
            && self.files.iter().filter(|f| names(f)).count() == 1
    }
}

/// What follows the last dot of the last part of `path`.
fn extension(path: &str) -> Option<&str> {
    let file = path.rsplit('/').next()?;
    file.rsplit_once('.').map(|(_, extension)| extension)
}

/// The path in `require("path")`; `None` for any other arguments.
fn required<'a>(call: Node, src: &'a str) -> Option<&'a str> {
    if is_optional(call) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let mut c = arguments.walk();
    let mut given = arguments
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment");
    let source = given.next()?;
    if given.next().is_some() {
        return None;
    }
    plain_string(source, src)
}

/// Whether `node` is a plain name, not a member or a key.
fn is_name(node: Node) -> bool {
    matches!(
        node.kind(),
        "identifier" | "shorthand_property_identifier" | "shorthand_property_identifier_pattern"
    )
}

/// `node` with the parentheses around it, and what that is in.
fn outside(mut node: Node) -> (Node, Option<Node>) {
    loop {
        let parent = node.parent();
        match parent {
            Some(p) if unwrapped(p).id() != p.id() => node = p,
            _ => return (node, parent),
        }
    }
}

/// Whether the code asks if the value `node` is there.
fn is_tested(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outside(node) else {
        return false;
    };
    match parent.kind() {
        "unary_expression" => {
            matches!(node_field(parent, "operator", src), Some("typeof" | "!"))
        }
        "binary_expression" => matches!(
            node_field(parent, "operator", src),
            Some("||" | "&&" | "??" | "==" | "===" | "!=" | "!==" | "in" | "instanceof")
        ),
        "member_expression" | "subscript_expression" => {
            is_field(parent, "object", node) && is_optional(parent)
        }
        "call_expression" => is_field(parent, "function", node) && is_optional(parent),
        // The parentheses of `if (h)` are part of its condition.
        "if_statement" | "while_statement" | "do_statement" | "ternary_expression" => {
            is_field(parent, "condition", node)
        }
        _ => false,
    }
}

/// Whether `node` is assigned to, also as part of a pattern.
fn is_assigned(node: Node) -> bool {
    let (mut node, mut parent) = outside(node);
    while let Some(p) = parent {
        match p.kind() {
            "object_pattern" | "array_pattern" | "rest_pattern" => {}
            "pair_pattern" if is_field(p, "value", node) => {}
            "assignment_pattern" | "object_assignment_pattern" if is_field(p, "left", node) => {}
            "assignment_expression" | "augmented_assignment_expression" | "for_in_statement" => {
                return is_field(p, "left", node);
            }
            "update_expression" => return true,
            _ => return false,
        }
        (node, parent) = (p, p.parent());
    }
    false
}

/// Whether a call or member access has a `?.` of its own.
fn is_optional(node: Node) -> bool {
    let mut c = node.walk();
    let found = node
        .children(&mut c)
        .any(|n| matches!(n.kind(), "optional_chain" | "?."));
    found
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    /// The findings of a merge in which theirs edits `a.js` from `base` to
    /// `theirs` and ours adds `b.js`, and how many parses they took.
    fn check(base: &str, theirs: &str, user: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "a.js",
                base,
                ours: base,
                theirs,
                merged: theirs,
            },
            FileVersions {
                path: "b.js",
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
    fn it_parses_nothing_unless_a_required_key_was_dropped() {
        let user = "const { h } = require(\"./a\");\n\nmodule.exports = h();\n";
        let base = "function h() {\n  return 1;\n}\nfunction g() {\n  return h();\n}\nmodule.exports = { h, g };\n";
        for (name, theirs) in [
            ("a function body", base.replace("return 1", "return 2")),
            ("an added key", base.replace("{ h, g }", "{ h, g, k: 1 }")),
            ("reordered keys", base.replace("{ h, g }", "{ g, h }")),
            ("nobody requires it", base.replace("{ h, g }", "{ h }")),
        ] {
            assert_ne!(base, theirs, "{name}");
            assert_eq!(check(base, &theirs, user), (0, 0), "{name}");
        }
        let (found, parses) = check(base, &base.replace("{ h, g }", "{ g }"), user);
        assert_eq!(found, 1);
        assert!(parses > 0, "the counts above would miss a parse");
    }
}
