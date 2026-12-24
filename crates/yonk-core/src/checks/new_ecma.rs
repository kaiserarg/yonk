//! Part of check 5, [`FindingKind::MissingField`]: one side makes a
//! TypeScript class abstract, or its constructor private, and the other side
//! adds a `new K()` of it (bead yonk-45ji2). Git merges this clean and the
//! result does not compile.
//!
//! The `new` is in the file that declares the class or in one that imports it
//! by name. A finding here can make the merge driver refuse a clean merge, so
//! every doubt means no finding:
//!
//! - The class is top-level, is the only one of its name in its file, and was
//!   open in base and on the side that adds the `new`.
//! - Every mention of the name in the file with the `new` is on a short list
//!   of uses that can't give it another meaning there ([`count_new`]).
//! - The import is a relative path that names one file of the merge.
//! - The file turns off no type errors (`@ts-ignore` and the like).
//!
//! `new K()` inside `K` is fine with a private constructor, but not when `K`
//! is abstract.
//!
//! Limits: default and namespace imports, re-exports, path aliases, `protected`
//! constructors and files outside the merge are not seen. JavaScript callers
//! are not reported: both modifiers are gone at run time.
//!
//! Which class changed is read from the entities, so a merge without such a
//! change walks no tree and parses nothing again.

use super::keys_ecma::resolves_to;
use super::{
    def_texts, mentions, node_field, plain_string, strip_dup_suffix, uses_ts, FileAnalysis,
    Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::{EntityKind, Language};
use std::collections::BTreeSet;
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in candidates(files, f, side) {
                let target = Target { files, home, name };
                target.check(side, out);
            }
        }
    }
}

/// Whether `lang` checks `abstract` and `private`.
fn is_typed(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// The classes of `f` that `side` may have closed while the other side added
/// a `new` of them, judged by the texts alone.
fn candidates<'a>(files: &[FileAnalysis], f: &FileAnalysis<'a>, side: MergeSide) -> Vec<&'a str> {
    let (x, y) = (side.version(), side.other().version());
    let closes = |v: usize| f.src[v].contains("abstract") || f.src[v].contains("private");
    if !is_typed(f.lang)
        || f.src[x] == f.src[BASE]
        || !closes(x)
        || !closes(MERGED)
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return Vec::new();
    }
    let may_add = |name: &str| {
        files.iter().any(|g| {
            is_typed(g.lang)
                && g.src[y] != g.src[BASE]
                && [y, MERGED]
                    .iter()
                    .all(|&v| mentions(g.src[v], "new") && mentions(g.src[v], name))
        })
    };
    // The name as a slice of the source, which outlives the entities.
    let names: BTreeSet<&'a str> = f.entities[x]
        .iter()
        .filter(|e| e.kind == EntityKind::Class)
        .filter_map(|e| {
            let name = strip_dup_suffix(&e.name);
            let text = f.src[x].get(e.span.clone())?;
            let at = text.find(name)?;
            text.get(at..at + name.len())
        })
        .collect();
    names
        .into_iter()
        .filter(|name| {
            let closed = |v: usize| {
                let constructor = format!("{name}.constructor");
                def_texts(f, v, name)
                    .iter()
                    .any(|t| has_words(t, &["abstract", "class", name]))
                    || def_texts(f, v, &constructor)
                        .iter()
                        .any(|t| has_words(t, &["private", "constructor"]))
            };
            closed(x) && !closed(BASE) && may_add(name)
        })
        .collect()
}

/// Whether `text` has `words` in a row with only white space between them.
fn has_words(text: &str, words: &[&str]) -> bool {
    let Some((first, rest)) = words.split_first() else {
        return true;
    };
    text.match_indices(first).any(|(i, _)| {
        let mut left = text.get(i + first.len()..).unwrap_or_default();
        rest.iter().all(|word| {
            let next = left.trim_start();
            let spaced = next.len() < left.len();
            left = next.strip_prefix(word).unwrap_or_default();
            spaced && next.starts_with(word)
        })
    })
}

/// Who may create an instance of a class.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Anyone, or it is not known to be otherwise.
    Open,
    Abstract,
    /// Only the class itself.
    Private,
}

/// The state of the top-level class `name`; `None` unless there is one.
fn state(tree: &Tree, src: &str, name: &str) -> Option<State> {
    let root = tree.root_node();
    let mut c = root.walk();
    let mut classes = root
        .named_children(&mut c)
        .filter_map(|child| match child.kind() {
            "export_statement" => child.child_by_field_name("declaration"),
            _ => Some(child),
        })
        .filter(|n| is_class(*n) && node_field(*n, "name", src) == Some(name));
    let class = classes.next()?;
    if classes.next().is_some() {
        return None;
    }
    if class.kind() == "abstract_class_declaration" {
        return Some(State::Abstract);
    }
    let body = class.child_by_field_name("body")?;
    let mut c = body.walk();
    let mut constructors = body
        .named_children(&mut c)
        .filter(|n| {
            matches!(n.kind(), "method_definition" | "method_signature")
                && node_field(*n, "name", src) == Some("constructor")
                && !has_child(*n, "static")
        })
        .peekable();
    let private = constructors.peek().is_some()
        && constructors.all(|constructor| is_private(constructor, src));
    Some(if private { State::Private } else { State::Open })
}

fn is_private(member: Node, src: &str) -> bool {
    let mut c = member.walk();
    let found = member.children(&mut c).any(|n| {
        n.kind() == "accessibility_modifier" && src.get(n.byte_range()) == Some("private")
    });
    found
}

/// Class `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'a str,
}

impl Target<'_, '_> {
    /// Report each file with a `new` that the other side added, if `side`
    /// closed the class.
    fn check(&self, side: MergeSide, out: &mut Vec<Finding>) -> Option<()> {
        let (x, y) = (side.version(), side.other().version());
        let f = self.files.get(self.home)?;
        let state = |v: usize| state(&*f.tree(v)?, f.src[v], self.name);
        let closed = state(x).filter(|s| *s != State::Open)?;
        if state(MERGED)? != closed || state(BASE)? != State::Open || state(y)? != State::Open {
            return None;
        }
        let exported = exports(&*f.tree(MERGED)?, f.src[MERGED], self.name);
        // Over all files, so that a use which only moved is not a new one.
        let (mut before, mut after) = (0, 0);
        let mut found = Vec::new();
        for (i, g) in self.files.iter().enumerate() {
            if (i != self.home && !exported) || g.src[x] == g.src[MERGED] {
                continue;
            }
            let uses = |v: usize| self.uses(i, v, closed);
            // Without this count, a `new` that moved out of the file looks new.
            let breaking = uses(x)?;
            let Some(merged) = uses(MERGED) else {
                continue;
            };
            before += breaking;
            after += merged;
            let added = merged.saturating_sub(breaking);
            if added == 0 {
                continue;
            }
            if let (Some(using), Some(base)) = (uses(y), uses(BASE)) {
                if using > base {
                    found.push((g.path, added));
                }
            }
        }
        if after <= before {
            return None;
        }
        for (path, count) in found {
            // A private constructor that also takes other arguments now.
            let reported = out.iter().any(|o| {
                o.kind == FindingKind::ArityMismatch
                    && o.path.as_deref() == path
                    && o.symbol == self.name
                    && o.side == Some(side)
            });
            if !reported {
                out.push(self.finding(path, side, closed, count));
            }
        }
        Some(())
    }

    fn finding(&self, path: Option<&str>, side: MergeSide, closed: State, count: usize) -> Finding {
        let name = self.name;
        let change = match closed {
            State::Private => format!("the constructor of `{name}` private"),
            _ => format!("`{name}` abstract"),
        };
        let uses = match count {
            1 => String::new(),
            n => format!("{n} uses of "),
        };
        Finding {
            path: path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} made {change}, but {} added {uses}`new {name}()`",
                side.name(),
                side.other().name(),
            ),
        }
    }

    /// How often version `v` of file `i` creates the class where a `closed`
    /// one can't be; `None` if the file can't be judged.
    fn uses(&self, i: usize, v: usize, closed: State) -> Option<usize> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        if !is_typed(f.lang) || !mentions(src, self.name) {
            return Some(0);
        }
        let silenced = ["@ts-nocheck", "@ts-ignore", "@ts-expect-error"];
        if !f.tree_ok(v) || silenced.iter().any(|s| src.contains(s)) {
            return None;
        }
        let tree = &*f.tree(v)?;
        if i == self.home {
            return count_new(tree, src, self.name, true, closed);
        }
        let mut count = 0;
        for (local, source) in imports(tree, src, self.name) {
            if self.is_home(f.path, source) {
                count += count_new(tree, src, local, false, closed)?;
            }
        }
        Some(count)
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

/// The `new local()` in one file that a `closed` class does not allow; `None`
/// if the name may mean something else somewhere in it. `home` is whether the
/// file declares the class. Iterative: deep trees must not overflow the stack.
fn count_new(tree: &Tree, src: &str, local: &str, home: bool, closed: State) -> Option<usize> {
    let mut count = 0;
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if is_name(node, src, local) {
            let parent = node.parent()?;
            if parent.kind() == "new_expression" && is_field(parent, "constructor", node) {
                let allowed = home && closed == State::Private && is_inside(parent, src, local);
                count += usize::from(!allowed);
            } else if !is_harmless(node, parent, home) {
                return None;
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Some(count);
            }
        }
    }
}

/// Whether the mention `node` of the class surely leaves its name alone.
fn is_harmless(node: Node, parent: Node, home: bool) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true, // `{ K }` only reads it.
        // The class itself: `state` found one at the top level.
        "type_identifier" => return home && is_top_level(parent),
        "identifier" => {}
        _ => return false,
    }
    match parent.kind() {
        "variable_declarator" => is_field(parent, "value", node),
        "assignment_expression" => is_field(parent, "right", node),
        "call_expression"
        | "new_expression"
        | "import_specifier"
        | "export_specifier"
        | "export_statement"
        | "extends_clause"
        | "class_heritage"
        | "arguments"
        | "array"
        | "pair"
        | "return_statement"
        | "member_expression"
        | "binary_expression"
        | "ternary_expression"
        | "parenthesized_expression"
        | "as_expression"
        | "type_query" => true,
        _ => false,
    }
}

/// Whether `node` is in the class called `name`.
fn is_inside(node: Node, src: &str, name: &str) -> bool {
    std::iter::successors(node.parent(), |n| n.parent())
        .any(|n| is_class(n) && node_field(n, "name", src) == Some(name))
}

/// Whether `node` is `name` as a value, or the name of a class, which
/// TypeScript's grammar makes a type.
fn is_name(node: Node, src: &str, name: &str) -> bool {
    let kind = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => node
            .parent()
            .is_some_and(|p| is_class(p) && is_field(p, "name", node)),
        _ => false,
    };
    kind && src.get(node.byte_range()) == Some(name)
}

fn is_class(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration" | "abstract_class_declaration" | "class"
    ) && node.is_named()
}

/// Whether the declaration `node` is a statement of the module, exported or
/// not.
fn is_top_level(node: Node) -> bool {
    let around = match node.parent() {
        Some(e) if e.kind() == "export_statement" => e.parent(),
        around => around,
    };
    around.is_some_and(|p| p.kind() == "program")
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

/// Whether the module exports its own class `name` under that name.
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
                if is_class(part) {
                    return node_field(part, "name", src) == Some(name);
                }
                if part.kind() != "export_clause" {
                    return false;
                }
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == "export_specifier"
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

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    /// The findings of a merge in which theirs edits `k.ts` from `base` to
    /// `theirs` and ours adds a `new K()`, and how many parses they took.
    fn check(base: &str, theirs: &str) -> (usize, usize) {
        let user = "import { K } from \"./k\";\n\nexport const k = new K();\n";
        let versions = [
            FileVersions {
                path: "k.ts",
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
        run(&files, &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_a_class_was_closed() {
        let open = "export class K {\n  a() {\n    return 1;\n  }\n}\n";
        let closed = open.replace("class", "abstract class");
        let private = "export class K {\n  private constructor() {}\n  a = 1;\n}\n";
        let beside = format!("{open}\nabstract class L {{}}\n");
        for (name, base, theirs) in [
            ("a method body", open, open.replace('1', "2")),
            ("abstract before", &closed, closed.replace('1', "2")),
            ("private before", private, private.replace('1', "2")),
            ("private body", private, private.replace("{}", "{ go(); }")),
            ("another class", &beside, beside.replace('1', "2")),
            ("another class closed", open, beside.clone()),
            (
                "a private member",
                open,
                open.replace("  a()", "  private b = 1;\n  a()"),
            ),
            (
                "a comment",
                open,
                open.replace("return", "// abstract, private\n    return"),
            ),
        ] {
            assert_eq!(check(base, &theirs), (0, 0), "{name}");
        }
        let (found, parses) = check(open, &closed);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }
}
