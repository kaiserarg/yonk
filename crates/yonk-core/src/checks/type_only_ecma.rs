//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes the
//! import of a TypeScript name type-only (`import type { K }`, or
//! `import { type K }`), and the other side adds a use of `K` as a value, such
//! as `new K()`. The name is still imported, so it does not count as removed,
//! but the import is erased and the use no longer compiles (bead yonk-67xo8).
//!
//! The same happens without a change to the import when the declaration itself
//! stops being a value: one side turns `export enum E` or `export class K` into
//! a type alias or an interface, and the other adds `E.A` or `new K()` in a file
//! that imports the name through a relative path (bead yonk-1lp83.303). The
//! import may be by name (`import { E } from "./a"`), of the whole module
//! (`import * as a from "./a"`, then `a.E.A`), or of `E` from a file of the
//! merge that says `export { E } from "./a"` and has no other `E` (bead
//! yonk-r4tix). A namespace name that is used for anything but `a.x` gives no
//! finding through that namespace; the file's other imports, and other files,
//! are still judged.
//!
//! Names are compared without resolving scopes. So a use this module does not
//! know, such as a parameter or a local that may shadow the import, makes the
//! name unknown, and an unknown name gives no finding.
//!
//! Known limits: unary expressions other than `typeof K` (such as `!K`), a
//! computed key `[K.x]` of a class member or a destructuring pattern, and a use
//! in an enum's body are not reported. For a declaration that became a type,
//! these are missed too:
//!
//! - a use in the declaring file, and any name that file still mentions as a
//!   value;
//! - `enum E {}` with a separate `export { E }`, `declare enum` and
//!   `declare class`, and default exports;
//! - default imports and `import x = require()`;
//! - a re-exporting file that neither side changed, as it is not in the merge;
//! - `a["E"]` and `const { E } = a` of a namespace import;
//! - `export * from`, `export * as`, a re-export under another name, a separate
//!   `import` and `export`, a second re-export, and a namespace import of the
//!   re-exporting file;
//! - `./a` for `a/index.ts`, as an `a.ts` outside the merge would win, and path
//!   aliases;
//! - importers in JavaScript or outside the merge.
//!
//! `./a` is taken for an `a.tsx` of the merge, though an `a.ts` outside it would
//! win.

use super::{
    is_definition, keys_ecma, mentions, moved_import_ecma, plain_string, strip_dup_suffix, uses_ts,
    walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::Language;
use std::collections::{BTreeSet, HashMap};
use tree_sitter::{Node, Tree};

/// The longest use a message quotes.
const MAX_SNIPPET_BYTES: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for f in files {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            if may_apply(f, side) {
                // `None`: something could not be read, so there is nothing to say.
                let _ = check(f, side, out);
            }
        }
    }
    for home in files {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let _ = check_declaration(files, home, side, out);
        }
    }
}

/// Whether `f` is TypeScript with code in it, not a declaration file.
fn is_ts_code(f: &FileAnalysis) -> bool {
    let declarations = [".d.ts", ".d.mts", ".d.cts"];
    matches!(f.lang, Language::TypeScript | Language::Tsx)
        && !f
            .path
            .is_some_and(|p| declarations.iter().any(|d| p.ends_with(d)))
}

/// Whether a comment in `src` may turn the compiler's errors off.
fn silenced(src: &str) -> bool {
    ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"]
        .iter()
        .any(|off| src.contains(off))
}

/// Whether `side` may have made an import of `f` type-only, and the other side
/// changed the file too. Reads no syntax tree.
fn may_apply(f: &FileAnalysis, side: MergeSide) -> bool {
    let (x, y) = (side.version(), side.other().version());
    let src = &f.src;
    if !is_ts_code(f)
        || src[x] == src[BASE]
        || src[y] == src[BASE]
        || src[MERGED] == src[x]
        || src[MERGED] == src[y]
    {
        return false;
    }
    // An import that became type-only is gone from the base's, and new in `x`.
    let (base, now) = (import_statements(f, BASE), import_statements(f, x));
    base.iter().any(|text| !now.contains(text))
        && now
            .iter()
            .any(|text| !base.contains(text) && mentions(text, "type"))
        && (BASE..=MERGED).all(|v| f.tree_ok(v))
        && !silenced(src[MERGED])
}

/// Version `v`'s import statements. An import entity holds a whole block of
/// adjacent ones, so it is split at each line that starts with `import`.
fn import_statements<'a>(f: &FileAnalysis<'a>, v: usize) -> Vec<&'a str> {
    let mut out = Vec::new();
    for block in f.import_texts(v) {
        let mut rest = block;
        while let Some((i, _)) = rest.match_indices("\nimport").next() {
            let (statement, next) = rest.split_at(i + 1);
            out.push(statement.trim());
            rest = next;
        }
        out.push(rest.trim());
    }
    out
}

/// Report the value uses the other side added of the names whose import
/// `side` made type-only.
fn check(f: &FileAnalysis, side: MergeSide, out: &mut Vec<Finding>) -> Option<()> {
    let (x, y) = (side.version(), side.other().version());
    // The names each version must import once, as a type or not. The changed
    // side first: most often it has none, and no other tree is needed.
    let tree_x = f.tree(x)?;
    let mut names: Vec<&str> = imports(&tree_x, f.src[x])?
        .into_iter()
        .filter_map(|(name, bound)| (bound == [true]).then_some(name))
        .collect();
    let mut keep = |v: usize, tree: &Tree, type_only: bool| {
        let bound = imports(tree, f.src[v])?;
        names.retain(|name| bound.get(name).is_some_and(|b| *b == [type_only]));
        (!names.is_empty()).then_some(())
    };
    let tree_base = f.tree(BASE)?;
    keep(BASE, &tree_base, false)?;
    let tree_y = f.tree(y)?;
    keep(y, &tree_y, false)?;
    let tree_merged = f.tree(MERGED)?;
    keep(MERGED, &tree_merged, true)?;
    names.sort_unstable();

    for name in names {
        let Some(merged) = uses(&tree_merged, f.src[MERGED], name).filter(|u| !u.is_empty()) else {
            continue;
        };
        // A use the side itself still has was broken before the merge.
        if uses(&tree_x, f.src[x], name).map_or(true, |u| !u.is_empty()) {
            continue;
        }
        let (Some(before), Some(after)) = (
            uses(&tree_base, f.src[BASE], name),
            uses(&tree_y, f.src[y], name),
        ) else {
            continue;
        };
        let Some(added) = merged
            .iter()
            .find(|u| count(&after, u.code) > count(&before, u.code))
        else {
            continue;
        };
        if reported(out, f, name) {
            continue;
        }
        let what = quoted(added.code, name);
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} made the import of `{name}` type-only, but {} added {what}",
                side.name(),
                side.other().name()
            ),
        });
    }
    Some(())
}

/// How many of `uses` have this code.
fn count(uses: &[Found], code: &str) -> usize {
    uses.iter().filter(|u| u.code == code).count()
}

/// Whether `out` has a broken reference to `symbol` in `f`.
fn reported(out: &[Finding], f: &FileAnalysis, symbol: &str) -> bool {
    out.iter().any(|o| {
        o.kind == FindingKind::BrokenReference && o.path.as_deref() == f.path && o.symbol == symbol
    })
}

/// What a message calls the use `code` of `name`.
fn quoted(code: &str, name: &str) -> String {
    if code.contains('\n') || code.len() > MAX_SNIPPET_BYTES {
        format!("a value use of `{name}`")
    } else {
        format!("`{code}`")
    }
}

/// Report the value uses the other side added, in files that import them, of
/// the enums and classes of `home` that `side` turned into types.
fn check_declaration<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let y = side.other().version();
    for (name, was, now) in became_types(files, home, side)? {
        if used_as_value(files, home, side.version(), name) != Some(false) {
            continue;
        }
        for g in files {
            if !may_use(g, home, y, name) || reported(out, g, name) {
                continue;
            }
            let Some((code, line)) = added_use(files, g, home, side, name, out) else {
                continue;
            };
            out.push(Finding {
                path: g.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} turned the {was} `{name}` into {now}, but {} added {} (line {line})",
                    side.name(),
                    side.other().name(),
                    quoted(code, name)
                ),
            });
        }
    }
    Some(())
}

/// Whether side `y` may have added a use of `home`'s `name` to `g` that the
/// merge kept. Reads no syntax tree.
fn may_use<'a>(g: &FileAnalysis<'a>, home: &FileAnalysis<'a>, y: usize, name: &str) -> bool {
    !std::ptr::eq(g, home)
        && is_ts_code(g)
        && g.src[y] != g.src[BASE]
        && mentions(g.src[y], name)
        && mentions(g.src[MERGED], name)
        && (BASE..=MERGED).all(|v| g.tree_ok(v))
        && !silenced(g.src[MERGED])
}

/// The exported enums and classes of `home` that are only a type in `side` and
/// in the merge, each with what it was and what it became. Reads no syntax tree
/// unless another file may use one.
fn became_types<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    side: MergeSide,
) -> Option<Vec<(&'a str, &'static str, &'static str)>> {
    let (x, y) = (side.version(), side.other().version());
    let src = home.src;
    let changed = is_ts_code(home)
        && src[x] != src[BASE]
        && files
            .iter()
            .any(|g| !std::ptr::eq(g, home) && is_ts_code(g) && g.src[y] != g.src[BASE])
        && (BASE..=MERGED).all(|v| home.tree_ok(v));
    if !changed {
        return None;
    }
    // By text, as a multi-line enum or interface has the entity kind of a class.
    let mut values: HashMap<&str, Vec<&str>> = HashMap::new();
    for (name, text) in top_level(home, BASE) {
        if mentions(text, "enum") || mentions(text, "class") {
            values.entry(name).or_default().push(text);
        }
    }
    let names: BTreeSet<&str> = top_level(home, x)
        .filter(|(name, text)| {
            values.get(name).is_some_and(|old| !old.contains(text))
                && (mentions(text, "type") || mentions(text, "interface"))
        })
        .map(|(name, _)| name)
        .filter(|name| files.iter().any(|g| may_use(g, home, y, name)))
        .collect();
    if names.is_empty() {
        return None;
    }
    let mut found: Vec<_> = {
        let tree = home.tree(x)?;
        let typed = |name| Some((name, type_declaration(&tree, src[x], name)?));
        names.into_iter().filter_map(typed).collect()
    };
    if found.is_empty() {
        return None;
    }
    if src[MERGED] != src[x] {
        let tree = home.tree(MERGED)?;
        found.retain(|(name, _)| type_declaration(&tree, src[MERGED], name).is_some());
    }
    if src[y] != src[BASE] {
        let tree = home.tree(y)?;
        found.retain(|(name, _)| value_declaration(&tree, src[y], name).is_some());
    }
    let tree = home.tree(BASE)?;
    let was = |(name, now)| Some((name, value_declaration(&tree, src[BASE], name)?, now));
    Some(found.into_iter().filter_map(was).collect())
}

/// The name and text of each top-level definition of version `v`.
fn top_level<'f, 'a>(
    f: &'f FileAnalysis<'a>,
    v: usize,
) -> impl Iterator<Item = (&'a str, &'a str)> + 'f {
    let src = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| is_definition(e) && !e.name.contains(['.', '/']))
        .filter_map(move |e| {
            let text = src.get(e.span.clone())?;
            // The name from the source, which outlives the entity.
            let name = strip_dup_suffix(&e.name);
            let at = text.find(name)?;
            Some((text.get(at..at + name.len())?, text.trim()))
        })
}

/// The declarations that the root's `export` statements hold, without the
/// default one.
fn exported(tree: &Tree) -> Vec<Node<'_>> {
    let root = tree.root_node();
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|s| s.kind() == "export_statement" && !has(*s, "default"))
        .filter_map(|s| s.child_by_field_name("declaration"))
        .collect()
}

fn is_named(node: Node, src: &str, name: &str) -> bool {
    node.child_by_field_name("name")
        .is_some_and(|n| src.get(n.byte_range()) == Some(name))
}

/// What the module exports as `name`: an enum or a class.
fn value_declaration(tree: &Tree, src: &str, name: &str) -> Option<&'static str> {
    exported(tree)
        .into_iter()
        .filter(|d| is_named(*d, src, name))
        .find_map(|d| match d.kind() {
            "enum_declaration" => Some("enum"),
            "class_declaration" | "abstract_class_declaration" => Some("class"),
            _ => None,
        })
}

/// What the module exports as `name`: a type alias or an interface. `None` when
/// it has another declaration of the name, or any mention of it as a value.
fn type_declaration(tree: &Tree, src: &str, name: &str) -> Option<&'static str> {
    let kind = exported(tree)
        .into_iter()
        .filter(|d| is_named(*d, src, name))
        .find_map(|d| match d.kind() {
            "type_alias_declaration" => Some("a type"),
            "interface_declaration" => Some("an interface"),
            _ => None,
        })?;
    let (mut declared, mut value) = (0, false);
    walk(tree, |node| {
        let identifier = match node.kind() {
            "type_identifier" => false,
            "identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern" => true,
            _ => return,
        };
        if src.get(node.byte_range()) != Some(name) {
            return;
        }
        if identifier {
            value = true;
        } else if matches!(classify(node, name), Use::Unknown) {
            declared += 1;
        }
    });
    (declared == 1 && !value).then_some(kind)
}

/// Whether version `v` of a file uses `home`'s `name` as a value, which is then
/// broken without the merge. `None` when that can't be told.
fn used_as_value<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    v: usize,
    name: &str,
) -> Option<bool> {
    for g in files {
        let ts = matches!(g.lang, Language::TypeScript | Language::Tsx);
        if std::ptr::eq(g, home) || !ts {
            continue;
        }
        // It may add a value to the module.
        if mentions(g.src[MERGED], name) && g.src[MERGED].contains("declare module") {
            return None;
        }
        if !mentions(g.src[v], name) {
            continue;
        }
        if !g.tree_ok(v) {
            return None;
        }
        let tree = g.tree(v)?;
        for local in locals(files, g, home, &tree, v, name)? {
            // A use beside `f(a)` is still a use.
            let Some(found) = local.uses(&tree, g.src[v], name, true) else {
                local.skip()?;
                continue;
            };
            if !found.is_empty() {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// The first value use of `home`'s `name` that the other side added to `g` and
/// the merge kept: its code and line.
fn added_use<'a>(
    files: &[FileAnalysis<'a>],
    g: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    side: MergeSide,
    name: &str,
    out: &[Finding],
) -> Option<(&'a str, usize)> {
    let (x, y) = (side.version(), side.other().version());
    // Each local name with its uses, one tree at a time.
    let read = |v: usize| {
        let tree = g.tree(v)?;
        let bound = imports(&tree, g.src[v])?;
        let mut found = Vec::new();
        for local in locals(files, g, home, &tree, v, name)? {
            if bound.get(local.name).is_some_and(|b| *b == [false]) {
                match local.uses(&tree, g.src[v], name, false) {
                    Some(uses) => found.push((local, uses)),
                    None => local.skip()?,
                }
            }
        }
        Some(found)
    };
    let merged = read(MERGED)?;
    if merged.iter().all(|(_, uses)| uses.is_empty()) {
        return None;
    }
    let after = read(y)?;
    for (local, merged) in merged {
        let Some((_, after)) = after.iter().find(|(l, _)| *l == local) else {
            continue;
        };
        let Some(typed) = local.uses(&*g.tree(x)?, g.src[x], name, false) else {
            local.skip()?;
            continue;
        };
        if !typed.is_empty() {
            continue;
        }
        let Some(before) = local.uses(&*g.tree(BASE)?, g.src[BASE], name, false) else {
            local.skip()?;
            continue;
        };
        // The enum's or class' lost member may be reported already.
        let known = |member: &str| {
            out.iter().any(|o| {
                o.kind == FindingKind::BrokenReference
                    && o.path.as_deref() == g.path
                    && o.side == Some(side)
                    && o.symbol == member
            })
        };
        let added = merged.iter().find(|u| {
            count(after, u.code) > count(&before, u.code) && !u.member.is_some_and(known)
        });
        if let Some(added) = added {
            return Some((added.code, added.line));
        }
    }
    None
}

/// A name under which a file imports what may be used.
#[derive(Clone, Copy, PartialEq)]
struct Local<'s> {
    name: &'s str,
    /// The name of a whole module, as `a` in `import * as a`.
    namespace: bool,
}

impl<'s> Local<'s> {
    /// Each use as a value of what `self` gives access to as `imported`.
    /// `passed_on`: see [`member_uses`].
    fn uses(
        self,
        tree: &Tree,
        src: &'s str,
        imported: &str,
        passed_on: bool,
    ) -> Option<Vec<Found<'s>>> {
        if self.namespace {
            member_uses(tree, src, self.name, imported, passed_on)
        } else {
            uses(tree, src, self.name)
        }
    }

    /// What to do when [`uses`](Self::uses) can't tell: `Some` to leave out a
    /// namespace and go on, as it says nothing about the other locals, and
    /// `None` to give up on a name.
    fn skip(self) -> Option<()> {
        self.namespace.then_some(())
    }
}

/// The local names under which version `v` of `g`, with the syntax tree `tree`,
/// imports `home`'s `name`, or the whole of `home`.
fn locals<'a>(
    files: &[FileAnalysis<'a>],
    g: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    tree: &Tree,
    v: usize,
    name: &str,
) -> Option<Vec<Local<'a>>> {
    let mut found = named_imports(tree, g.src[v])?;
    found.retain(|(_, imported, source)| {
        *imported == name
            && (leads_to(files, g, source, home)
                || files.iter().any(|via| {
                    !std::ptr::eq(via, g)
                        && leads_to(files, g, source, via)
                        && reexports(files, via, home, v, name)
                }))
    });
    let named = found.into_iter().map(|(local, ..)| Local {
        name: local,
        namespace: false,
    });
    let mut namespaces = namespace_imports(tree, g.src[v])?;
    namespaces.retain(|(_, source)| leads_to(files, g, source, home));
    let namespaces = namespaces.into_iter().map(|(local, _)| Local {
        name: local,
        namespace: true,
    });
    Some(named.chain(namespaces).collect())
}

/// Whether version `v` of `via` says `export { name } from` of `home`, and has
/// no other identifier `name`, such as a declaration or an import of its own.
fn reexports<'a>(
    files: &[FileAnalysis<'a>],
    via: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    name: &str,
) -> bool {
    let src = via.src[v];
    if std::ptr::eq(via, home)
        || !is_ts_code(via)
        || !mentions(src, name)
        || !mentions(src, "from")
        || src.contains("declare module")
        || !via.tree_ok(v)
    {
        return false;
    }
    let Some(tree) = via.tree(v) else {
        return false;
    };
    let (mut spelled, mut from_home) = (0, false);
    walk(&tree, |node| {
        let identifier = matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        );
        if !identifier || src.get(node.byte_range()) != Some(name) {
            return;
        }
        spelled += 1;
        let spec = node.parent().filter(|s| {
            s.kind() == "export_specifier"
                && s.child_by_field_name("name") == Some(node)
                && s.child_by_field_name("alias").is_none()
                && !has(*s, "type")
        });
        let statement = spec
            .and_then(|s| s.parent())
            .and_then(|clause| clause.parent())
            .filter(|s| s.kind() == "export_statement" && !has(*s, "type"));
        from_home |= statement
            .and_then(|s| s.child_by_field_name("source"))
            .and_then(|source| plain_string(source, src))
            .is_some_and(|source| leads_to(files, via, source, home));
    });
    spelled == 1 && from_home
}

/// The local name and source of each top-level `import * as`.
fn namespace_imports<'s>(tree: &Tree, src: &'s str) -> Option<Vec<(&'s str, &'s str)>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let namespace =
            child(statement, "import_clause").and_then(|c| child(c, "namespace_import"));
        let Some(namespace) = namespace.filter(|_| statement.kind() == "import_statement") else {
            continue;
        };
        let source = statement.child_by_field_name("source")?;
        let Some(source) = plain_string(source, src) else {
            continue;
        };
        let local = child(namespace, "identifier")?;
        out.push((src.get(local.byte_range())?, source));
    }
    Some(out)
}

/// The local name, imported name and source of each name that the top-level
/// imports take from a module by name.
fn named_imports<'s>(tree: &Tree, src: &'s str) -> Option<Vec<(&'s str, &'s str, &'s str)>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let named = child(statement, "import_clause").and_then(|c| child(c, "named_imports"));
        let Some(named) = named.filter(|_| statement.kind() == "import_statement") else {
            continue;
        };
        let source = statement.child_by_field_name("source")?;
        let Some(source) = plain_string(source, src) else {
            continue;
        };
        let mut specs = named.walk();
        for spec in named.named_children(&mut specs) {
            if spec.kind() != "import_specifier" {
                continue; // A comment.
            }
            let imported = spec.child_by_field_name("name")?;
            let local = spec.child_by_field_name("alias").unwrap_or(imported);
            out.push((
                src.get(local.byte_range())?,
                src.get(imported.byte_range())?,
                source,
            ));
        }
    }
    Some(out)
}

/// Whether the import `source` in `g` can only mean the file `home`.
fn leads_to<'a>(
    files: &[FileAnalysis<'a>],
    g: &FileAnalysis<'a>,
    source: &str,
    home: &FileAnalysis<'a>,
) -> bool {
    let to = |f: &FileAnalysis<'a>| keys_ecma::resolves_to(g.path, source, f.path) == Some(true);
    let extension = |path: &str| match path.rsplit_once('.') {
        Some((_, "mts" | "mjs")) => "mts",
        Some((_, "cts" | "cjs")) => "cts",
        _ => "ts",
    };
    to(home)
        // `./a` and `./a.js` never mean `a.mts`, nor `./a.mjs` an `a.ts`.
        && home.path.is_some_and(|p| extension(p) == extension(source))
        && files.iter().filter(|f| uses_ts(f.lang) && to(f)).count() == 1
        && moved_import_ecma::before_index(g.path, source, home.path).is_empty()
}

/// The names the top-level imports bind, each with whether it is type-only,
/// once per binding. `None` when an import can't be read, or is Flow's
/// `import typeof`.
fn imports<'s>(tree: &Tree, src: &'s str) -> Option<HashMap<&'s str, Vec<bool>>> {
    let mut out: HashMap<&str, Vec<bool>> = HashMap::new();
    let mut bind = |node: Node, type_only: bool| {
        let name = src.get(node.byte_range())?;
        out.entry(name).or_default().push(type_only);
        Some(())
    };
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        if statement.kind() != "import_statement" {
            continue;
        }
        if has(statement, "typeof") {
            return None;
        }
        // The keyword, not the text: `import type from` binds a value.
        let type_only = has(statement, "type");
        if let Some(clause) = child(statement, "import_require_clause") {
            bind(child(clause, "identifier")?, type_only)?;
        }
        let Some(clause) = child(statement, "import_clause") else {
            continue;
        };
        let mut parts = clause.walk();
        for part in clause.named_children(&mut parts) {
            match part.kind() {
                "identifier" => bind(part, type_only)?,
                "namespace_import" => bind(child(part, "identifier")?, type_only)?,
                "named_imports" => {
                    let mut specs = part.walk();
                    for spec in part.named_children(&mut specs) {
                        if spec.kind() != "import_specifier" {
                            continue; // A comment.
                        }
                        if has(spec, "typeof") {
                            return None;
                        }
                        let local = spec
                            .child_by_field_name("alias")
                            .or_else(|| spec.child_by_field_name("name"))?;
                        bind(local, type_only || has(spec, "type"))?;
                    }
                }
                _ => {}
            }
        }
    }
    Some(out)
}

fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

fn has(node: Node, kind: &str) -> bool {
    child(node, kind).is_some()
}

/// Whether a `computed_property_name` is a key of an object literal, and not
/// of a type, an interface, a class or a destructuring pattern.
fn is_object_key(key: Node) -> bool {
    key.parent().is_some_and(|member| {
        matches!(member.kind(), "pair" | "method_definition")
            && member.parent().is_some_and(|o| o.kind() == "object")
    })
}

/// What an identifier spelled like the import is.
enum Use<'t> {
    /// Fine with a type-only import.
    Harmless,
    /// Needs the value. Holds the code to quote.
    Value(Node<'t>),
    /// Anything else, such as a declaration that may shadow the import.
    Unknown,
}

/// A use of a name as a value.
struct Found<'s> {
    /// The code to quote.
    code: &'s str,
    /// The 1-based line of the name itself.
    line: usize,
    /// `A` in `E.A`.
    member: Option<&'s str>,
}

/// Each use of `name` as a value, in order. `None` when any
/// identifier of that name can't be judged.
fn uses<'s>(tree: &Tree, src: &'s str, name: &str) -> Option<Vec<Found<'s>>> {
    let mut out = Some(Vec::new());
    walk(tree, |node| {
        let identifier = matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        );
        if identifier && src.get(node.byte_range()) == Some(name) {
            judge(&mut out, src, node, name);
        }
    });
    out
}

/// [`uses`] for `namespace.name`. `None` too when the namespace's name is used
/// for anything but reading a member of it, or a type. With `passed_on`, it may
/// also be read as a whole, as in `f(a)`, which declares no other `a`.
fn member_uses<'s>(
    tree: &Tree,
    src: &'s str,
    namespace: &str,
    name: &str,
    passed_on: bool,
) -> Option<Vec<Found<'s>>> {
    let mut out = Some(Vec::new());
    walk(tree, |node| {
        let identifier = matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        );
        if !identifier || src.get(node.byte_range()) != Some(namespace) {
            return;
        }
        let Some(parent) = node.parent() else {
            out = None;
            return;
        };
        match parent.kind() {
            "namespace_import" | "nested_type_identifier" | "type_query" => {}
            "member_expression" if parent.child_by_field_name("object") == Some(node) => {
                let member = parent.child_by_field_name("property");
                if member.and_then(|m| src.get(m.byte_range())) == Some(name) {
                    judge(&mut out, src, parent, name);
                }
            }
            // `<a>` is an HTML element, whatever `a` is.
            "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
                if parent.child_by_field_name("name") == Some(node)
                    && namespace.starts_with(char::is_lowercase) => {}
            _ if passed_on && reads_whole(node, parent) => {}
            _ => out = None,
        }
    });
    out
}

/// Whether the identifier `node` reads the value of its name, and so declares
/// nothing.
fn reads_whole(node: Node, parent: Node) -> bool {
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    node.kind() == "shorthand_property_identifier"
        || match parent.kind() {
            "arguments" | "array" | "return_statement" | "spread_element" => true,
            "subscript_expression" => is("object"),
            "variable_declarator" | "pair" => is("value"),
            _ => false,
        }
}

/// Add to `out` what `node`, which stands for the imported `name`, is.
fn judge<'s>(out: &mut Option<Vec<Found<'s>>>, src: &'s str, node: Node, name: &str) {
    match classify(node, name) {
        Use::Harmless => {}
        Use::Value(code) => match (src.get(code.byte_range()), out.as_mut()) {
            (Some(code), Some(uses)) => uses.push(Found {
                code,
                line: node.start_position().row + 1,
                member: node
                    .parent()
                    .filter(|p| p.kind() == "member_expression")
                    .and_then(|p| p.child_by_field_name("property"))
                    .and_then(|p| src.get(p.byte_range())),
            }),
            _ => *out = None,
        },
        Use::Unknown => *out = None,
    }
}

fn classify<'t>(node: Node<'t>, name: &str) -> Use<'t> {
    let Some(parent) = node.parent() else {
        return Use::Unknown;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    if node.kind() == "type_identifier" {
        let declares = matches!(
            parent.kind(),
            "class"
                | "class_declaration"
                | "abstract_class_declaration"
                | "interface_declaration"
                | "type_alias_declaration"
        ) && is("name");
        return if declares {
            Use::Unknown
        } else {
            Use::Harmless
        };
    }
    let value = match parent.kind() {
        "import_specifier"
        | "import_clause"
        | "namespace_import"
        | "import_require_clause"
        | "export_specifier"
        | "export_statement"
        | "nested_type_identifier"
        | "type_query"
        | "type_predicate"
        | "asserts"
        | "jsx_closing_element" => return Use::Harmless,
        // `typeof K` in a type is a `type_query`, so this one is a value use.
        "unary_expression" if !has(parent, "typeof") => return Use::Harmless,
        "new_expression" => is("constructor"),
        "call_expression" => is("function"),
        "member_expression" => is("object"),
        "subscript_expression" => is("object") || is("index"),
        "binary_expression" => is("left") || is("right"),
        "extends_clause"
        | "variable_declarator"
        | "public_field_definition"
        | "required_parameter"
        | "pair" => is("value"),
        "assignment_expression" => is("right"),
        "arrow_function" => is("body"),
        "ternary_expression"
        | "unary_expression"
        | "arguments"
        | "array"
        | "return_statement"
        | "spread_element"
        | "template_substitution"
        | "jsx_expression"
        | "parenthesized_expression"
        | "non_null_expression"
        | "as_expression"
        | "satisfies_expression"
        | "await_expression"
        | "decorator" => true,
        "computed_property_name" => is_object_key(parent),
        "object" => node.kind() == "shorthand_property_identifier",
        // A lowercase tag is an HTML element, not the import.
        "jsx_opening_element" | "jsx_self_closing_element" => {
            is("name") && name.starts_with(char::is_uppercase)
        }
        _ => false,
    };
    if !value {
        return Use::Unknown;
    }
    let mut above = Some(parent);
    while let Some(node) = above {
        // A bare name in an enum may be a member of that enum, or of another
        // declaration it merges with, and not the import.
        if node.kind() == "enum_body" {
            return Use::Unknown;
        }
        // An object literal's key is a value use, unless something further up
        // says otherwise.
        if node.kind() == "computed_property_name" && !is_object_key(node) {
            return Use::Harmless;
        }
        if matches!(
            node.kind(),
            // `typeof K.x` in a type has a `member_expression` in it.
            "type_query" | "ambient_declaration" | "object_type" | "interface_body"
        ) {
            return Use::Harmless;
        }
        above = node.parent();
    }
    // `f(K)` says more than `(K)`.
    match parent.parent() {
        Some(call) if parent.kind() == "arguments" => Use::Value(call),
        _ => Use::Value(parent),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and the most source bytes parsed again at once, with every
    /// syntax tree dropped: 0 means the check read no tree.
    fn run_dropped([base, ours, theirs, merged]: [&str; 4]) -> (usize, usize) {
        let versions = FileVersions {
            path: "b.ts",
            base,
            ours,
            theirs,
            merged,
        };
        let files = [analyze_file(&versions, false).expect("parses")];
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| run(&files, &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn reads_no_tree_unless_an_import_became_type_only() {
        let value = "import { K } from './k';\n";
        let typed = "import type { K } from './k';\n";
        let beside = "import { K } from './k';\nimport type { Z } from './z';\n";
        let (old, new) = ("export const a = 1;\n", "export const a = 2;\n");
        let used = "export const k = new K();\n";
        let text = |parts: &[&str]| parts.concat();
        let base = text(&[value, old]);
        let using = text(&[value, old, used]);

        let real = [
            &base,
            &text(&[typed, old]),
            &using,
            &text(&[typed, old, used]),
        ];
        let (found, bytes) = run_dropped(real.map(|s| s.as_str()));
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");

        let both = text(&[typed, old, used]);
        let key = "f({ [K.x]: 1 });\n";
        for (name, versions) in [
            (
                "a body edit only",
                [
                    &base,
                    &text(&[value, new]),
                    &using,
                    &text(&[value, new, used]),
                ],
            ),
            (
                "an unrelated type import",
                [
                    &base,
                    &text(&[beside, old]),
                    &using,
                    &text(&[beside, old, used]),
                ],
            ),
            (
                "a computed key beside a body edit",
                [
                    &base,
                    &text(&[value, new]),
                    &text(&[value, old, key]),
                    &text(&[value, new, key]),
                ],
            ),
            ("one side changed both", [&base, &both, &base, &both]),
        ] {
            let versions = versions.map(|s| s.as_str());
            assert_eq!(run_dropped(versions), (0, 0), "{name}");
        }
    }

    /// [`run_dropped`] for `a.ts` and `u.ts`.
    fn run_dropped_pair(a: [&str; 4], u: [&str; 4]) -> (usize, usize) {
        let files = [("a.ts", a), ("u.ts", u)].map(|(path, [base, ours, theirs, merged])| {
            let versions = FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            };
            analyze_file(&versions, false).expect("parses")
        });
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| run(&files, &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn reads_no_tree_unless_a_declaration_became_a_type() {
        let old = "export const u = 0;\n";
        let used = "import { E } from './a';\nexport const u = E.A;\n";
        let u = [old, old, used, used];
        let row = |base, ours| run_dropped_pair([base, ours, base, ours], u);

        let value = "export enum E { A = 'a', B = 'b' }\n";
        let (found, bytes) = row(value, "export type E = 'a' | 'b';\n");
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");

        for (name, base, ours) in [
            (
                "a type's body",
                "export type E = 'a';\n",
                "export type E = 'b';\n",
            ),
            (
                "an enum's body",
                value,
                "export enum E { A = 'a', B = 'c' }\n",
            ),
            (
                "another type",
                "export class E { type = 1; }\nexport type T = 1;\n",
                "export class E { type = 1; }\nexport type T = 2;\n",
            ),
            (
                "a name no other file mentions",
                "export enum G { A }\n",
                "export type G = 1;\n",
            ),
        ] {
            assert_eq!(row(base, ours), (0, 0), "{name}");
        }
    }
}
