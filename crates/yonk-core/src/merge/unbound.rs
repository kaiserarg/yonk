//! Git's clean line merge that drops a binding the other side still uses
//! (bead yonk-o35y).
//!
//! One side removes an import (or deletes a definition) together with its
//! uses; the other side adds a new use of it, away from the import block.
//! The edits don't touch, so git's line merge is clean, and the result calls
//! a name nothing binds. The entity merge makes the same choice (each unit
//! changed on one side only), and validation rejects it
//! ([`Rejection::UnresolvedName`](crate::validate::Rejection)); git's clean
//! line merge must not then be returned either.
//!
//! [`unresolved`] runs the semantic checks on git's result, and [`units`]
//! picks the units that removed the names they flag: the import units, and
//! (bead yonk-pxp6) the definitions one side deleted or renamed while the
//! other side added a call to them, a read through a member
//! (`jsonCodec.encode`, bead yonk-1a81) or a plain value read (`[foo]`,
//! `f(foo)`, bead yonk-7l79), and (bead yonk-6xidi) the methods one side
//! deleted or renamed while the other side added a use through `self` or
//! `this` in the same class (see [`members`]), and (bead yonk-n2pow) the
//! units that hold a whole class one side deleted a private name from while
//! the other side used it there (see [`privates`]). The merge emits those
//! as conflicts, so the person merging sees the removal next to the kept
//! version and decides.

use super::mentions;
use crate::checks::privates_ecma::{has_privates, Privates};
use crate::checks::{check_parsed, check_parsed_strict, FindingKind, MergeSide};
use crate::matching::{Change, EntityChange, Side, Sources};
use crate::parse::{split_member, Parsed};
use crate::{Entity, EntityKind, Language};
use std::collections::HashSet;
use tree_sitter::Node;

mod new_reads;
mod reads;
mod unhidden;

pub(crate) use unhidden::uncovered;

fn scoped(lang: Language) -> bool {
    matches!(
        lang,
        Language::TypeScript
            | Language::Tsx
            | Language::JavaScript
            | Language::Python
            | Language::Go
    )
}

/// Whether a side's new code reads `name`, which its import block does not
/// bind. `versions` are base and the side, each with its parse; `imported` is
/// whether base's import block binds the name.
///
/// When both bind the name at the top level outside that block, its reads
/// are of that. When only one of them binds it, every read changed.
pub(crate) fn new_read(
    lang: Language,
    versions: [(&str, &Parsed); 2],
    name: &str,
    imported: bool,
) -> bool {
    let [_, (now, tree)] = versions;
    if !reads::reads(lang, now, Some(tree), name) {
        return false;
    }
    let [was, now] = versions.map(|(src, tree)| reads::binds_at_top(lang, src, tree, name));
    if was && now && !imported {
        return false;
    }
    (was || imported) != now || new_reads::gained(lang, versions, name)
}

/// [`unresolved`]'s result: the names, and which of them the merged text
/// reads in a scope that doesn't bind them itself (scoped languages only),
/// noted here so the merged text is parsed once.
#[derive(Default)]
pub(super) struct Unresolved {
    names: Vec<String>,
    read: Vec<String>,
    /// Methods of base the merged text uses through `self` or `this` in a
    /// class that no longer has them (see [`members`]), also where a side
    /// renamed that class (bead yonk-ww7jc).
    members: Vec<LostMember>,
}

/// The method `name` of base's class `owner`, which the merged text calls
/// `now`: `owner` itself, or a name a side gave it ([`new_owners`]).
#[derive(PartialEq, Eq)]
struct LostMember {
    owner: String,
    now: String,
    name: String,
}

impl std::ops::Deref for Unresolved {
    type Target = [String];

    fn deref(&self) -> &[String] {
        &self.names
    }
}

/// The names the merged text uses but one side stopped binding (renamed,
/// deleted, or no longer imported): the checks' broken references. Base,
/// ours and theirs come parsed: only `merged` is parsed here. `changes` index
/// into `units` (base's, ours' and theirs'), and tell the classes renamed.
pub(super) fn unresolved(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    parsed: [&Parsed; 3],
    merged: &str,
) -> Unresolved {
    let [b, o, t] = parsed;
    let Ok(tree) = crate::parse::parse_with_tree(lang, merged) else {
        return Unresolved::default();
    };
    let texts = [src.base, src.ours, src.theirs, merged];
    let trees = [Some(b), Some(o), Some(t), Some(&tree)];
    let strict: Vec<_> = check_parsed_strict(lang, texts, trees)
        .into_iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .collect();
    if strict.is_empty() {
        return Unresolved::default();
    }
    let mut names: Vec<_> = check_parsed(lang, texts, trees)
        .into_iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .map(|f| f.symbol)
        .collect();
    // A strict-only import finding identifies the removing side directly.
    // Local shadows there don't establish an ambient global.
    for f in strict {
        if names.contains(&f.symbol) {
            continue;
        }
        let (text, parsed) = match f.side {
            Some(MergeSide::Ours) => (src.ours, o),
            Some(MergeSide::Theirs) => (src.theirs, t),
            None => continue,
        };
        if !reads::definite(lang, text, parsed, &f.symbol)
            && reads::reads(lang, merged, Some(&tree), &f.symbol)
        {
            names.push(f.symbol);
        }
    }
    names.sort_unstable();
    names.dedup();
    let read = names
        .iter()
        .filter(|n| reads::reads(lang, merged, Some(&tree), n))
        .cloned()
        .collect();
    let mut members = Vec::new();
    if let Some(oo) = Oo::of(lang) {
        let root = tree.tree.root_node();
        for e in b.entities.iter().filter(|e| e.kind == EntityKind::Method) {
            let Some((owner, name)) = member(&e.name) else {
                continue;
            };
            if !names.iter().any(|n| n == name) {
                continue;
            }
            let renamed = new_owners(changes, units, owner);
            for now in std::iter::once(owner).chain(renamed) {
                let lost = LostMember {
                    owner: owner.to_string(),
                    now: now.to_string(),
                    name: name.to_string(),
                };
                if !members.contains(&lost)
                    && self_use(oo, root, merged, now, name)
                    && !may_have(oo, root, merged, now, name)
                {
                    members.push(lost);
                }
            }
        }
    }
    Unresolved {
        names,
        read,
        members,
    }
}

/// The `names` ([`unresolved`]) a side lost a binding for: each is a real
/// break in the merged text. A side that uses the name without binding it
/// gets it some other way (a test runner's global `expect`, an ambient
/// type): not a binding the merge lost, so left out. Only bare uses count
/// (bead yonk-mvsb): `obj.expect`, a key `expect: 1` or Python's
/// `mock.expect` name a member, not the name in scope.
///
/// That holds even when the other side added uses written for the dropped
/// import (chai's `expect(x).to.equal(y)` under the runner's global): only
/// validation of a clean entity merge rejects that, never git's clean
/// result (bead yonk-6fm5, see `checks::check_parsed_strict`).
///
/// With `definitions`, a top-level definition of the name binds it too (a
/// `const jsonCodec` one side deleted along with its uses, bead yonk-7f1z);
/// without, only an import does, which is what [`units`] wants for its
/// import units (definitions have their own rule there).
pub(super) fn lost<'a>(
    lang: Language,
    units: [&[Entity]; 3],
    src: Sources,
    parsed: [&Parsed; 3],
    names: &'a [String],
    definitions: bool,
) -> Vec<&'a str> {
    if names.is_empty() {
        return Vec::new();
    }
    let texts = [src.base, src.ours, src.theirs];
    let wanted: Vec<&str> = names.iter().map(String::as_str).collect();
    // Each side's bare uses of the names, by offset: one tree walk a side.
    let uses: [Option<Vec<(&str, usize)>>; 2] =
        [1, 2].map(|v| crate::checks::bare_uses(lang, &parsed[v].tree, texts[v], &wanted));
    let unbound_use = |n: &str| {
        (1..3).any(|v| {
            let (mut bound, mut used) = (false, false);
            for e in units[v] {
                let Some(t) = texts[v].get(e.span.clone()) else {
                    continue;
                };
                if definitions && e.kind != EntityKind::Interstitial && e.name == n {
                    bound = true;
                } else if e.kind == EntityKind::Import {
                    bound |= t.lines().any(|l| mentions(l, n));
                } else {
                    used |= match &uses[v - 1] {
                        Some(at) => at.iter().any(|&(m, i)| m == n && e.span.contains(&i)),
                        // No pack (can't happen for a parsed file): any
                        // whole-word mention counts, as before.
                        None => t.lines().any(|l| mentions(l, n)),
                    };
                }
            }
            // In Rust and Java, a qualified `n`, a local or a generic is no use
            // of the lost import.
            let lost_import = || {
                let [used, own] = [3 - v, v].map(|v| (&parsed[v].tree, texts[v]));
                crate::checks::lost_uses(lang, used, own, n).is_some_and(|n| n > 0)
            };
            used && !bound
                && (!scoped(lang) || reads::definite(lang, texts[v], parsed[v], n))
                && !lost_import()
        })
    };
    wanted.into_iter().filter(|n| !unbound_use(n)).collect()
}

/// Indexes in `changes` of the units that removed a name git's clean
/// result `merged` still uses: the import units that bound one of
/// `imports` (as [`lost`] returns them) in base and that the two sides left
/// different (one side removed an import the other side's code still
/// needs), and the top-level definitions of one of `names` ([`unresolved`])
/// that a side deleted or renamed while the other side added a bare call to
/// it, a read through a member or a plain value read (beads yonk-pxp6,
/// yonk-1a81 and yonk-7l79, see [`definitions`]), and the methods a side
/// deleted or renamed while their class gained a use of them through `self`
/// or `this` (bead yonk-6xidi, see [`members`]), and the units around a class
/// that lost a private name (bead yonk-n2pow, see [`privates`]). A lost definition whose
/// only new uses the rules there do not count (a Go deletion the file never
/// used, a read the other side's own local shadows) leaves git's clean
/// result standing, flagged (bead yonk-7f1z). `parsed` are base's, ours'
/// and theirs' parses, reused for the value reads.
#[allow(clippy::too_many_arguments)]
pub(super) fn units(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    parsed: [&Parsed; 3],
    src: Sources,
    names: &Unresolved,
    imports: &[&str],
    merged: &str,
) -> HashSet<usize> {
    if names.is_empty() {
        return HashSet::new();
    }
    let mut out: HashSet<usize> = changes
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.kind == EntityKind::Import
                && text(units[1], src.ours, c.ours.index)
                    != text(units[2], src.theirs, c.theirs.index)
                && text(units[0], src.base, c.base)
                    .is_some_and(|was| imports.iter().any(|n| was.lines().any(|l| mentions(l, n))))
        })
        .map(|(i, _)| i)
        .collect();
    out.extend(definitions(
        lang, changes, units, parsed, src, names, merged,
    ));
    out.extend(members(lang, changes, units, parsed, src, names));
    out.extend(privates(lang, changes, units, parsed, src, names));
    out
}

/// The units of [`units`] that hold a whole class (bead yonk-n2pow): a class
/// expression, or a class in a function, a method or a field, is part of the
/// unit around it, so deleting its private `#k` modifies that unit and
/// deletes none. One side's version of the unit no longer declares the name
/// in the same classes, and the other side changed the unit and uses the
/// name in it. The members of a top-level class are units of their own, for
/// [`members`]: its body is not inside one unit.
fn privates(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    parsed: [&Parsed; 3],
    src: Sources,
    names: &Unresolved,
) -> Vec<usize> {
    let names: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| n.starts_with('#'))
        .collect();
    if names.is_empty() || !has_privates(lang) {
        return Vec::new();
    }
    let texts = [src.base, src.ours, src.theirs];
    let scans = [0, 1, 2].map(|v| Privates::new(&parsed[v].tree, texts[v]));
    let unit = |v: usize, i: Option<usize>| units[v].get(i?);
    // For each class body inside `e`, in order: does it declare `name`?
    let declares = |v: usize, e: &Entity, name: &str| -> Vec<bool> {
        scans[v]
            .bodies
            .iter()
            .filter(|(at, _)| e.span.start <= at.start && at.end <= e.span.end)
            .map(|(_, names)| names.contains(name))
            .collect()
    };
    let lost = |c: &EntityChange, name: &str| {
        let Some(was) = unit(0, c.base) else {
            return false;
        };
        let before = declares(0, was, name);
        if !before.contains(&true) {
            return false;
        }
        let index = [c.base, c.ours.index, c.theirs.index];
        [(1, 2), (2, 1)].into_iter().any(|(x, y)| {
            let removed = !unit(x, index[x]).is_some_and(|e| declares(x, e, name) == before);
            removed
                && unit(y, index[y]).is_some_and(|e| {
                    texts[y].get(e.span.clone()) != texts[0].get(was.span.clone())
                        && scans[y]
                            .uses
                            .iter()
                            .any(|&(at, n)| n == name && e.span.contains(&at))
                })
        })
    };
    changes
        .iter()
        .enumerate()
        .filter(|(_, c)| names.iter().any(|n| lost(c, n)))
        .map(|(i, _)| i)
        .collect()
}

/// The side (1 ours, 2 theirs) that deleted or renamed the unit of `c` while
/// the other side kept it in place under its name, and whether it was a
/// rename.
fn removed_by(c: &EntityChange) -> Option<(usize, bool)> {
    let kept = |ch: &Change| matches!(ch, Change::Unchanged | Change::Modified);
    let removed = |ch: &Change| match ch {
        Change::Deleted => Some(false),
        Change::Renamed { .. } => Some(true),
        _ => None,
    };
    match (removed(&c.ours.change), removed(&c.theirs.change)) {
        (Some(r), None) if kept(&c.theirs.change) => Some((1, r)),
        (None, Some(r)) if kept(&c.ours.change) => Some((2, r)),
        _ => None,
    }
}

/// The definition units of [`units`]: a top-level definition named `n` (one
/// of `names`) that one side deleted or renamed and the other side kept
/// under its name, where git's clean result `merged` uses `n` and the
/// removing side uses it nowhere.
///
/// The checks match names only (a deleted `run` collides with any `x.run`,
/// a comment or a method `run() {}`), so only bare uses count here. In the
/// scoped languages that is a read off the syntax tree ([`reads::reads`]).
/// Elsewhere it is textual (see [`calls`]): a call `n(` not after `.`, `::`, `->` or a defining keyword,
/// and not a method header; or a member read `n.x` / `n?.x` (bead
/// yonk-1a81: a false clean merge is the worst bug, so a deleted constant
/// the other side still reads conflicts like a deleted function it still
/// calls) not after `.`, `::`, `->`, `@`, a quote or `/`; both outside
/// comment lines. The tree reads also cover plain value reads (bead
/// yonk-7l79: `[n]`, `f(n)`, `x = n`, `{ n }`, a type `x: N`), and never
/// count keys, keyword arguments, members, comments or strings named `n`,
/// nor a read inside a scope that
/// binds `n` itself (a parameter or local of that name). A removing side
/// that still uses `n`, or
/// imports it, gets it from elsewhere (it moved the definition to another
/// file): no conflict. In Go a deleted definition may have moved to another
/// file of the package with no import at all, so a deletion counts only
/// where the removing side also dropped calls base made in this file; a
/// rename in place always counts.
fn definitions(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    parsed: [&Parsed; 3],
    src: Sources,
    names: &Unresolved,
    merged: &str,
) -> Vec<usize> {
    let texts = [src.base, src.ours, src.theirs];
    let mut out = Vec::new();
    for (i, c) in changes.iter().enumerate() {
        if matches!(
            c.kind,
            EntityKind::Import | EntityKind::Interstitial | EntityKind::Statement
        ) {
            continue;
        }
        let Some(def) = c.base.and_then(|b| units[0].get(b)) else {
            continue;
        };
        let Some(name) = names.iter().find(|n| **n == def.name) else {
            continue;
        };
        let Some((v, renamed)) = removed_by(c) else {
            continue;
        };
        let own = units[v]
            .iter()
            .filter_map(|e| Some((e.kind, texts[v].get(e.span.clone())?)));
        let mut elsewhere = false;
        for (kind, t) in own {
            elsewhere |= match kind {
                // An import of the name, or one that binds names unseen
                // (Python's `from m import *`, Go's `import . "m"`), may
                // bring it back (bead yonk-r2ga).
                EntityKind::Import => t
                    .lines()
                    .any(|l| import_binds(lang, l, name) || star_import(lang, l)),
                _ => !scoped(lang) && calls(t, name) > 0,
            };
        }
        // Both sides of the rule judge by scope where they can: a shadowed
        // or quoted mention in the merged text is no use of the definition.
        let used = if scoped(lang) {
            names.read.contains(name)
        } else {
            calls(merged, name) > 0
        };
        if elsewhere || !used || reads::definite(lang, texts[v], parsed[v], name) {
            continue;
        }
        if lang == Language::Go
            && !renamed
            && calls(src.base, name) == 0
            && !reads::reads(lang, src.base, Some(parsed[0]), name)
        {
            continue;
        }
        out.push(i);
    }
    out
}

/// The method units of [`units`] (bead yonk-6xidi): a method one side
/// deleted or renamed and the other side kept, where git's clean result uses
/// it on the class's own receiver ([`self_use`]; in Java also by a bare call
/// from a nested type, bead yonk-tcw0s) and nothing in the file
/// suggests the class still has it ([`may_have`]); both are judged in
/// [`unresolved`], which has the merged tree. Either side may have renamed
/// the class as well (bead yonk-ww7jc): the use then stands in the class
/// under its new name, and a method kept there is kept. A removing side that
/// still uses the method that way gets it from elsewhere, and in Java a static
/// import may bind the bare call: no conflict. Other imports bind a plain
/// name, never a member. Any other receiver (`x.n()`) has an unknown type
/// and stays with `yonk check`, except for a JavaScript private name, which
/// only its class can declare ([`private_use`]).
fn members(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    parsed: [&Parsed; 3],
    src: Sources,
    names: &Unresolved,
) -> Vec<usize> {
    let Some(oo) = Oo::of(lang).filter(|_| !names.members.is_empty()) else {
        return Vec::new();
    };
    let side = |v: usize| match v {
        1 => (units[1], parsed[1], src.ours),
        _ => (units[2], parsed[2], src.theirs),
    };
    let lost = |c: &EntityChange| {
        let def = units[0].get(c.base?)?;
        let (owner, name) = member(&def.name)?;
        names
            .members
            .iter()
            .filter(|m| m.owner == owner && m.name == name)
            .any(|m| {
                let Some(v) = method_removed_by(units, c, m) else {
                    return false;
                };
                let (own, tree, text) = side(v);
                let imported = oo == Oo::Java
                    && own
                        .iter()
                        .filter(|e| e.kind == EntityKind::Import)
                        .filter_map(|e| text.get(e.span.clone()))
                        .flat_map(str::lines)
                        .any(|l| static_import_binds(l, name));
                let root = tree.tree.root_node();
                if imported || self_use(oo, root, text, owner, name) {
                    return false;
                }
                // The renamed class may have the method after all, unmatched.
                let has = |e: &Entity| {
                    e.kind == EntityKind::Method && member(&e.name) == Some((&m.now, name))
                };
                m.now == owner || !own.iter().any(has) && !self_use(oo, root, text, &m.now, name)
            })
            .then_some(())
    };
    changes
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind == EntityKind::Method && lost(c).is_some())
        .map(|(i, _)| i)
        .collect()
}

/// The side (1 ours, 2 theirs) that deleted or renamed the method `m`,
/// matched as `c`, while the other side kept it. A method whose class alone
/// was renamed (`K.n` to `J.n`) is kept, but only for a use in that class: a
/// method moved to another class (`Q.n`) is lost to `J`.
fn method_removed_by(units: [&[Entity]; 3], c: &EntityChange, m: &LostMember) -> Option<usize> {
    let removed = |v: usize, side: &Side| match side.change {
        Change::Deleted => Some(true),
        Change::Unchanged | Change::Modified => Some(false),
        Change::Renamed { .. } => {
            let now = side.index.and_then(|i| units[v].get(i));
            Some(now.and_then(|e| member(&e.name)) != Some((&m.now, &m.name)))
        }
        _ => None,
    };
    match (removed(1, &c.ours)?, removed(2, &c.theirs)?) {
        (true, false) => Some(1),
        (false, true) => Some(2),
        _ => None,
    }
}

/// The names other than `owner` a side gave base's class `owner`: from the
/// class's own match, or from a method's (`K.m` to `J.m`), since the class
/// may be matched with another or be declared in another file. A method may
/// also have moved to another class, so its match counts only when base has
/// no class of the new name and the side no longer has `owner`.
fn new_owners<'a>(changes: &[EntityChange], units: [&'a [Entity]; 3], owner: &str) -> Vec<&'a str> {
    fn class(e: &Entity) -> Option<&str> {
        match e.kind {
            EntityKind::Class | EntityKind::Type if !e.name.contains(" for ") => {
                Some(simple_type(super::family(&e.name)))
            }
            EntityKind::Method => member(&e.name).map(|(owner, _)| owner),
            _ => None,
        }
    }
    let has = |v: usize, name: &str| units[v].iter().any(|e| class(e) == Some(name));
    let mut out = Vec::new();
    for c in changes {
        let Some(was) = c.base.and_then(|b| units[0].get(b)) else {
            continue;
        };
        if class(was) != Some(owner) {
            continue;
        }
        for (v, side) in [(1, &c.ours), (2, &c.theirs)] {
            if !matches!(side.change, Change::Renamed { .. }) {
                continue;
            }
            let Some(now) = side.index.and_then(|i| units[v].get(i)).and_then(class) else {
                continue;
            };
            if now.is_empty() || now == owner || out.contains(&now) {
                continue;
            }
            if was.kind != EntityKind::Method || !has(0, now) && !has(v, owner) {
                out.push(now);
            }
        }
    }
    out
}

/// Whether the Java line `import static a.B.n;` (or `a.B.*`) may bind `name`.
fn static_import_binds(line: &str, name: &str) -> bool {
    line.trim_start()
        .strip_prefix("import static ")
        .and_then(|path| path.split(';').next())
        .and_then(|path| path.rsplit('.').next())
        .is_some_and(|last| last.trim() == "*" || last.trim() == name)
}

/// The languages whose methods [`members`] judges.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Oo {
    Python,
    Ecma,
    Java,
    Rust,
}

impl Oo {
    fn of(lang: Language) -> Option<Oo> {
        match lang.name() {
            "python" => Some(Oo::Python),
            "typescript" | "tsx" | "javascript" => Some(Oo::Ecma),
            "java" => Some(Oo::Java),
            "rust" => Some(Oo::Rust),
            _ => None,
        }
    }

    /// Whether `node` declares a class (in Rust, the type).
    fn declares(self, node: Node) -> bool {
        let kinds: &[&str] = match self {
            Oo::Python => &["class_definition"],
            Oo::Ecma => &["class_declaration", "abstract_class_declaration", "class"],
            Oo::Java => &[
                "class_declaration",
                "interface_declaration",
                "enum_declaration",
                "record_declaration",
                "annotation_type_declaration",
            ],
            Oo::Rust => &["struct_item", "enum_item", "union_item", "type_item"],
        };
        // The keyword `class` is an unnamed node of the kind `class`.
        node.is_named() && kinds.contains(&node.kind())
    }
}

/// The class and the plain name of the method an entity named `entity`
/// (`K.n`, `K.get n`, `a::K<T>.n`, `Outer.K.n#2`) defines. `None` for one of
/// a trait impl, whose methods the trait names.
fn member(entity: &str) -> Option<(&str, &str)> {
    let (owner, name) = split_member(super::family(entity))?;
    if owner.contains(" for ") {
        return None;
    }
    let name = name
        .strip_prefix("get ")
        .or_else(|| name.strip_prefix("set "))
        .unwrap_or(name);
    let owner = simple_type(super::family(owner));
    (!owner.is_empty() && !name.is_empty()).then_some((owner, name))
}

/// `a::K<T>` as `K`.
fn simple_type(ty: &str) -> &str {
    let ty = ty.split('<').next().unwrap_or(ty);
    ty.rsplit(['.', '/', ':', ' ']).next().unwrap_or(ty).trim()
}

/// Whether `found` holds for `root` or a node below it, depth first.
/// Iterative: deep trees must not overflow the stack.
fn any<'t>(root: Node<'t>, mut found: impl FnMut(Node<'t>) -> bool) -> bool {
    let mut cursor = root.walk();
    loop {
        if found(cursor.node()) {
            return true;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return false;
            }
        }
    }
}

fn node_text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or_default()
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent.child_by_field_name(field) == Some(node)
}

/// `node`'s ancestors, nearest first, each with its child on the way up.
fn above<'t>(node: Node<'t>) -> impl Iterator<Item = (Node<'t>, Node<'t>)> {
    std::iter::successors(node.parent().map(|p| (node, p)), |&(_, p)| {
        p.parent().map(|up| (p, up))
    })
}

/// Whether the code under `root` uses the member `name` of the class `owner`
/// on that class's own receiver: `self.n`, `cls.n`, `this.n`, `Self::n`, or
/// in Java the bare call `n()`, also from a type nested in the class that has
/// no `n` of its own ([`java_use`]). In Rust and Java `self.n` may be a field, so
/// only calls and method references count.
fn self_use(oo: Oo, root: Node, src: &str, owner: &str, name: &str) -> bool {
    let named = |n: Node| n.is_named() && n.child_count() == 0 && node_text(n, src) == name;
    any(root, |node| {
        named(node)
            && match oo {
                Oo::Python => python_use(node, src, owner),
                Oo::Ecma => ecma_use(node, src, owner),
                Oo::Java => java_use(node, src, owner),
                Oo::Rust => rust_use(node, src, owner),
            }
    })
}

fn python_use(node: Node, src: &str, owner: &str) -> bool {
    let Some(attribute) = node.parent().filter(|p| p.kind() == "attribute") else {
        return false;
    };
    let receiver = attribute
        .child_by_field_name("object")
        .filter(|o| o.kind() == "identifier")
        .map_or("", |o| node_text(o, src));
    if !is_field(attribute, "attribute", node)
        || !matches!(receiver, "self" | "cls")
        || assigned(node)
    {
        return false;
    }
    // The function that binds the receiver must be a method of the class.
    for (_, f) in above(attribute) {
        if !matches!(f.kind(), "function_definition" | "lambda") {
            continue;
        }
        let Some(params) = f.child_by_field_name("parameters") else {
            continue;
        };
        let mut cursor = params.walk();
        let at = params
            .named_children(&mut cursor)
            .filter(|p| p.kind() != "comment")
            .position(|p| {
                let param = node_text(p, src).split([':', '=']).next();
                param.is_some_and(|p| p.trim_start_matches('*').trim() == receiver)
            });
        match at {
            None => continue,
            Some(0) => {
                let scope = above(f).map(|(_, p)| p).find(|p| {
                    matches!(
                        p.kind(),
                        "class_definition" | "function_definition" | "lambda"
                    )
                });
                return scope.is_some_and(|c| c.kind() == "class_definition" && is(c, src, owner));
            }
            Some(_) => return false,
        }
    }
    false
}

/// Whether the class body `body` itself declares the private name `name`
/// (`#k`), as a method, an accessor or a field.
fn declares_private(body: Node, src: &str, name: &str) -> bool {
    body.named_children(&mut body.walk()).any(|m| {
        ["name", "property"].iter().any(|f| {
            m.child_by_field_name(f)
                .is_some_and(|n| node_text(n, src) == name)
        })
    })
}

/// Whether the private name `node` (`#k`) is a use inside the class `owner`
/// that no class around it declares, `owner` included. Only those classes can
/// declare it, so the receiver (`other.#k()`, `#k in o`), functions between
/// and assignment don't matter: each such use is a syntax error.
fn private_use(node: Node, src: &str, owner: &str) -> bool {
    let declaration = node.parent().is_some_and(|p| {
        p.parent().is_some_and(|b| b.kind() == "class_body")
            && (is_field(p, "name", node) || is_field(p, "property", node))
    });
    if declaration {
        return false;
    }
    let name = node_text(node, src);
    let mut inside = false;
    for (_, body) in above(node).filter(|(_, p)| p.kind() == "class_body") {
        if declares_private(body, src, name) {
            return false;
        }
        inside |= body.parent().is_some_and(|c| is(c, src, owner));
    }
    inside
}

fn ecma_use(node: Node, src: &str, owner: &str) -> bool {
    if node.kind() == "private_property_identifier" {
        return private_use(node, src, owner);
    }
    let this = node.parent().is_some_and(|p| {
        p.kind() == "member_expression"
            && is_field(p, "property", node)
            && p.child_by_field_name("object")
                .is_some_and(|o| o.kind() == "this")
    });
    if !this || assigned(node) {
        return false;
    }
    for (_, p) in above(node) {
        match p.kind() {
            // Each has a `this` of its own.
            "function_declaration"
            | "function_expression"
            | "generator_function"
            | "generator_function_declaration" => return false,
            "method_definition" if p.parent().is_some_and(|o| o.kind() == "object") => {
                return false;
            }
            "class_body" => return p.parent().is_some_and(|c| is(c, src, owner)),
            _ => {}
        }
    }
    false
}

/// Whether `node` names a method called on the class `owner`: `this.k()` and
/// `this::k` on the innermost type around it, the bare call `k()` on the
/// innermost one that has a `k` (bead yonk-tcw0s). A nested type that declares
/// the name, with any parameters, or may inherit it hides the outer method.
fn java_use(node: Node, src: &str, owner: &str) -> bool {
    let Some(p) = node.parent() else {
        return false;
    };
    let used = match p.kind() {
        "method_invocation" => {
            is_field(p, "name", node)
                && p.child_by_field_name("object")
                    .map_or(true, |o| o.kind() == "this")
        }
        "method_reference" => p.child(0).is_some_and(|o| o.kind() == "this"),
        _ => false,
    };
    if !used {
        return false;
    }
    let bare = p.kind() == "method_invocation" && p.child_by_field_name("object").is_none();
    let name = node_text(node, src);
    for (_, c) in above(node) {
        // An anonymous class or an enum constant's body is another class,
        // which may inherit the method.
        let unnamed = c.kind() == "enum_constant"
            || c.kind() == "object_creation_expression"
                && c.named_children(&mut c.walk())
                    .any(|b| b.kind() == "class_body" && encloses(b, node));
        if unnamed {
            return false;
        }
        if !Oo::Java.declares(c) {
            continue;
        }
        if is(c, src, owner) {
            return true;
        }
        if !bare || java_declares(c, src, name) || java_inherits(c, src, name) {
            return false;
        }
    }
    false
}

/// Whether the body of the Java type `class` itself declares a method `name`,
/// not a type nested in it.
fn java_declares(class: Node, src: &str, name: &str) -> bool {
    let Some(body) = class.child_by_field_name("body") else {
        return false;
    };
    let method = |m: Node| {
        matches!(
            m.kind(),
            "method_declaration" | "annotation_type_element_declaration"
        ) && m
            .child_by_field_name("name")
            .is_some_and(|n| node_text(n, src) == name)
    };
    body.named_children(&mut body.walk()).any(|m| {
        method(m)
            // An enum's methods, after the constants and the `;`.
            || m.kind() == "enum_body_declarations"
                && m.named_children(&mut m.walk()).any(method)
    })
}

fn encloses(outer: Node, inner: Node) -> bool {
    outer.start_byte() <= inner.start_byte() && inner.end_byte() <= outer.end_byte()
}

fn rust_use(node: Node, src: &str, owner: &str) -> bool {
    let Some(p) = node.parent() else {
        return false;
    };
    let after = src.get(node.end_byte()..).unwrap_or_default().trim_start();
    let called = after.starts_with('(') || after.starts_with("::<");
    let used = match p.kind() {
        "field_expression" => {
            called
                && is_field(p, "field", node)
                && p.child_by_field_name("value")
                    .is_some_and(|v| v.kind() == "self")
        }
        "scoped_identifier" => {
            is_field(p, "name", node)
                && p.child_by_field_name("path")
                    .is_some_and(|q| node_text(q, src) == "Self")
        }
        // A macro's arguments are loose tokens.
        "token_tree" => {
            called
                && node.prev_named_sibling().is_some_and(|r| {
                    let link = src
                        .get(r.end_byte()..node.start_byte())
                        .unwrap_or_default()
                        .trim();
                    let before = src.get(..r.start_byte()).unwrap_or_default().trim_end();
                    let member = before.ends_with('.') && !before.ends_with("..");
                    !member && matches!((node_text(r, src), link), ("self", ".") | ("Self", "::"))
                })
        }
        _ => false,
    };
    used && above(node)
        .find(|(_, p)| matches!(p.kind(), "impl_item" | "trait_item"))
        .is_some_and(|(_, i)| inherent(i, src, owner))
}

/// Whether `node` is an `impl` block of the type `owner`, not of a trait.
fn inherent(node: Node, src: &str, owner: &str) -> bool {
    node.kind() == "impl_item"
        && node.child_by_field_name("trait").is_none()
        && node
            .child_by_field_name("type")
            .is_some_and(|t| simple_type(node_text(t, src)) == owner)
}

/// Whether the class declaration `class` is the one entities name `owner`.
fn is(class: Node, src: &str, owner: &str) -> bool {
    match class.child_by_field_name("name") {
        Some(name) => node_text(name, src) == owner,
        None => {
            owner == "default"
                && class
                    .parent()
                    .is_some_and(|p| p.kind() == "export_statement")
        }
    }
}

/// Whether the member name `node` (`n` in `x.n`) is an assignment's target,
/// alone or in a pattern.
fn assigned(node: Node) -> bool {
    for (child, p) in above(node).skip(1) {
        match p.kind() {
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "array_pattern"
            | "object_pattern"
            | "pair_pattern"
            | "rest_pattern"
            | "assignment_pattern"
            | "object_assignment_pattern" => {}
            "assignment"
            | "assignment_expression"
            | "augmented_assignment_expression"
            | "for_statement"
            | "for_in_statement"
            | "for_in_clause" => return is_field(p, "left", child),
            "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// Whether the class `owner`, which declares no method `name` any more, may
/// have it all the same: from a base class, a trait, a decorator, a macro,
/// or an attribute set at run time. When unsure, `true`: git's clean result
/// then stands, flagged by `yonk check`. A JavaScript private name comes from
/// none of these, only from the body of a class around the use, where
/// [`private_use`] has already looked: never, even if two classes are named
/// `owner`.
fn may_have(oo: Oo, root: Node, src: &str, owner: &str, name: &str) -> bool {
    if oo == Oo::Ecma && name.starts_with('#') {
        return false;
    }
    let mut classes = Vec::new();
    any(root, |n| {
        if oo.declares(n) && is(n, src, owner) {
            classes.push(n);
        }
        false
    });
    if oo == Oo::Rust {
        // The type is in another file, and so are its derives.
        return classes.len() > 1
            || classes.is_empty() && DERIVES.iter().any(|(_, gives)| gives.contains(&name))
            || rust_may_have(root, src, owner, name)
            || classes.iter().any(|c| attribute_gives(*c, src, name));
    }
    let [class] = classes[..] else {
        return true;
    };
    match oo {
        Oo::Python => python_may_have(class, src, name) || set_at_run_time(root, src, name),
        Oo::Ecma => {
            ecma_may_have(root, class, src, owner, name) || set_at_run_time(root, src, name)
        }
        _ => java_may_have(class, src, name),
    }
}

/// Whether the file sets a member `name` on some object: `x.n = ...`, the
/// string `"n"` (`setattr`, `defineProperty`), or members unseen.
fn set_at_run_time(root: Node, src: &str, name: &str) -> bool {
    let unseen = [
        "setattr(",
        "__dict__",
        "Object.assign(this",
        "Object.defineProperties(",
    ];
    unseen.iter().any(|s| src.contains(s))
        || ['"', '\'']
            .iter()
            .any(|q| src.contains(&format!("{q}{name}{q}")))
        || any(root, |n| {
            n.is_named()
                && node_text(n, src) == name
                && n.parent().is_some_and(|p| {
                    is_field(p, "attribute", n)
                        || p.kind() == "member_expression" && is_field(p, "property", n)
                })
                && assigned(n)
        })
}

fn python_may_have(class: Node, src: &str, name: &str) -> bool {
    let based = class.child_by_field_name("superclasses").is_some_and(|b| {
        b.named_children(&mut b.walk())
            .any(|c| c.kind() != "comment" && node_text(c, src) != "object")
    });
    let decorated = class
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
        .is_some_and(|p| {
            p.named_children(&mut p.walk())
                .filter(|d| d.kind() == "decorator")
                .any(|d| {
                    let text = node_text(d, src).trim_start_matches('@');
                    let callee = text.split(['(', '#', '\n']).next().unwrap_or(text);
                    let last = callee.rsplit('.').next().unwrap_or(callee).trim();
                    !matches!(last, "dataclass" | "final")
                })
        });
    // `__getattr__` and `__getattribute__`.
    based
        || decorated
        || name.starts_with("__") && name.ends_with("__")
        || node_text(class, src).contains("__getattr")
        || any(class, |n| {
            n.kind() == "identifier"
                && node_text(n, src) == name
                && !n.parent().is_some_and(|p| {
                    is_field(p, "attribute", n)
                        || p.kind() == "keyword_argument" && is_field(p, "name", n)
                })
                && in_class_scope(n, class)
        })
}

/// Whether the Python identifier `node` stands in the scope of `class`
/// itself, not in a function, lambda or class inside it. The name of a
/// nested definition is bound outside that definition.
fn in_class_scope(node: Node, class: Node) -> bool {
    for (child, p) in above(node) {
        if p == class {
            return is_field(p, "body", child);
        }
        let scope = matches!(
            p.kind(),
            "function_definition" | "class_definition" | "lambda"
        );
        if scope && !is_field(p, "name", child) {
            return false;
        }
    }
    false
}

fn ecma_may_have(root: Node, class: Node, src: &str, owner: &str, name: &str) -> bool {
    const OBJECT: &[&str] = &[
        "constructor",
        "hasOwnProperty",
        "isPrototypeOf",
        "propertyIsEnumerable",
        "toLocaleString",
        "toString",
        "valueOf",
    ];
    // `implements` alone gives a class nothing.
    let extends = class.named_children(&mut class.walk()).any(|h| {
        h.kind() == "class_heritage" && !node_text(h, src).trim_start().starts_with("implements")
    });
    // A nested object, type or class has members of its own.
    let direct = |n: Node| n.parent().and_then(|p| p.parent()) == Some(class);
    let member = |n: Node| match n.kind() {
        "index_signature" => direct(n),
        "method_definition"
        | "method_signature"
        | "abstract_method_signature"
        | "public_field_definition"
        | "field_definition" => {
            direct(n)
                && ["name", "property"].iter().any(|f| {
                    n.child_by_field_name(f)
                        .is_some_and(|m| node_text(m, src) == name)
                })
        }
        // `constructor(private n: T)` declares a field `n`.
        "required_parameter" | "optional_parameter" => {
            n.child_by_field_name("pattern")
                .is_some_and(|p| node_text(p, src) == name)
                && n.children(&mut n.walk()).any(|c| {
                    matches!(
                        c.kind(),
                        "accessibility_modifier" | "override_modifier" | "readonly"
                    )
                })
        }
        _ => false,
    };
    // `applyMixins(K, [B])` copies B's members onto K.
    let mixed_in = |n: Node| {
        n.kind() == "call_expression"
            && n.child_by_field_name("function")
                .is_some_and(|f| node_text(f, src).to_lowercase().contains("mixin"))
            && n.child_by_field_name("arguments").is_some_and(|args| {
                args.named_children(&mut args.walk())
                    .any(|a| a.kind() == "identifier" && node_text(a, src) == owner)
            })
    };
    extends
        || OBJECT.contains(&name)
        || src.contains(&format!("{owner}.prototype"))
        || any(class, member)
        || any(root, mixed_in)
        // Declaration merging: the interface's members are the class's too.
        || any(root, |n| n.kind() == "interface_declaration" && is(n, src, owner))
}

fn java_may_have(class: Node, src: &str, name: &str) -> bool {
    java_inherits(class, src, name)
        // A bare call reaches the enclosing classes' methods too.
        || above(class).any(|(_, p)| match p.kind() {
            "object_creation_expression" | "enum_constant" => true,
            _ => Oo::Java.declares(p) && java_based(p),
        })
}

/// Whether the Java type `class` has a base type, or is a record, which has an
/// accessor for each component.
fn java_based(class: Node) -> bool {
    class.kind() == "record_declaration"
        || class.named_children(&mut class.walk()).any(|h| {
            matches!(
                h.kind(),
                "superclass" | "super_interfaces" | "extends_interfaces"
            )
        })
}

/// Whether the Java type `class` may have a method `name` that its body
/// doesn't declare.
fn java_inherits(class: Node, src: &str, name: &str) -> bool {
    const OBJECT: &[&str] = &[
        "clone",
        "equals",
        "finalize",
        "getClass",
        "hashCode",
        "notify",
        "notifyAll",
        "toString",
        "wait",
    ];
    const ENUM: &[&str] = &[
        "compareTo",
        "describeConstable",
        "getDeclaringClass",
        "name",
        "ordinal",
        "valueOf",
        "values",
    ];
    OBJECT.contains(&name)
        || class.kind() == "enum_declaration" && ENUM.contains(&name)
        || src.contains("lombok")
        || java_based(class)
}

fn rust_may_have(root: Node, src: &str, owner: &str, name: &str) -> bool {
    // Methods of std's blanket impls.
    const BLANKET: &[&str] = &[
        "borrow",
        "borrow_mut",
        "from",
        "into",
        "to_owned",
        "to_string",
        "try_from",
        "try_into",
        "type_id",
    ];
    BLANKET.contains(&name)
        || any(root, |n| match n.kind() {
            "impl_item" if n.child_by_field_name("trait").is_some() => {
                let ty = n
                    .child_by_field_name("type")
                    .map_or("", |t| node_text(t, src));
                let generic = n.child_by_field_name("type_parameters").is_some_and(|g| {
                    g.named_children(&mut g.walk())
                        .filter_map(|p| p.child_by_field_name("name"))
                        .any(|p| ty.trim_start_matches(['&', ' ']) == node_text(p, src))
                });
                generic || mentions(ty, owner)
            }
            // A macro among the items may expand to an impl or a method.
            "macro_invocation" => above(n)
                .find(|(_, p)| p.kind() != "expression_statement")
                .is_some_and(|(_, p)| {
                    let item = matches!(p.kind(), "source_file" | "declaration_list");
                    item && (mentions(node_text(n, src), owner)
                        || p.parent().is_some_and(|i| inherent(i, src, owner)))
                }),
            _ => false,
        })
}

/// The std derives and the methods each gives.
const DERIVES: &[(&str, &[&str])] = &[
    ("Clone", &["clone", "clone_from"]),
    ("Copy", &[]),
    ("Debug", &["fmt"]),
    ("Default", &["default"]),
    ("Eq", &[]),
    ("Hash", &["hash", "hash_slice"]),
    ("Ord", &["cmp", "max", "min", "clamp"]),
    ("PartialEq", &["eq", "ne"]),
    ("PartialOrd", &["partial_cmp", "lt", "le", "gt", "ge"]),
];

/// Whether an attribute on the Rust type `item` may give it a method `name`:
/// a std derive that does, or any other derive or attribute macro.
fn attribute_gives(item: Node, src: &str, name: &str) -> bool {
    std::iter::successors(item.prev_named_sibling(), |n| n.prev_named_sibling())
        .take_while(|n| n.kind() == "attribute_item" || n.kind().ends_with("comment"))
        .filter(|n| n.kind() == "attribute_item")
        .any(|n| {
            let text = node_text(n, src).trim_start_matches(['#', '[', ' ']);
            let (attribute, args) = text.split_once('(').unwrap_or((text, ""));
            match attribute.trim_end_matches([']', ' ']) {
                "derive" => args
                    .split([',', ')', ']'])
                    .map(|d| d.rsplit("::").next().unwrap_or(d).trim())
                    .filter(|d| !d.is_empty())
                    .any(|d| {
                        DERIVES
                            .iter()
                            .find(|(derive, _)| *derive == d)
                            .map_or(true, |(_, gives)| gives.contains(&name))
                    }),
                "cfg_attr" => args.contains("derive"),
                "allow" | "cfg" | "deny" | "expect" | "must_use" | "non_exhaustive" | "repr"
                | "warn" => false,
                other => !other.starts_with("doc"),
            }
        })
}

/// A path or the original name of an aliased import doesn't rebind a
/// removed definition. Keep the conservative mention rule for other packs.
fn import_binds(lang: Language, line: &str, name: &str) -> bool {
    if !scoped(lang) {
        return mentions(line, name);
    }
    if lang == Language::Go {
        let spec = line
            .trim()
            .strip_prefix("import ")
            .unwrap_or(line)
            .trim()
            .trim_start_matches('(')
            .trim();
        let Some((alias, path)) = spec.split_once(['"', '`']) else {
            return false;
        };
        if !alias.trim().is_empty() {
            return alias.trim() == name;
        }
        return path
            .split(['"', '`'])
            .next()
            .and_then(|p| p.rsplit('/').next())
            == Some(name);
    }
    let spec = if lang == Language::Python {
        line.split_once("import ").map_or(line, |(_, names)| names)
    } else {
        line.split(['"', '\'']).next().unwrap_or_default()
    };
    for part in spec.split(',') {
        let mut words = part
            .split(|c: char| !(c.is_alphanumeric() || "_$.".contains(c)))
            .filter(|w| !w.is_empty())
            .peekable();
        while let Some(word) = words.next() {
            if word.split('.').next() == Some(name) && words.peek() != Some(&"as") {
                return true;
            }
        }
    }
    false
}

/// Whether import line `l` binds names it doesn't spell out: Python's
/// `from m import *` or Go's dot import (`import . "m"`, or `. "m"` inside
/// an import block).
fn star_import(lang: Language, l: &str) -> bool {
    match lang {
        Language::Python => l.contains("import *"),
        Language::Go => l.trim_start().starts_with(". \"") || l.contains("import . \""),
        _ => false,
    }
}

/// How many bare uses of `name` `text` has (see [`definitions`]): calls
/// `name(` and member reads `name.x` / `name?.x` (bead yonk-1a81: a
/// deleted `const jsonCodec` read as `jsonCodec.encode(...)` is as lost as
/// a deleted function called bare).
fn calls(text: &str, name: &str) -> usize {
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut n = 0;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if ["//", "#", "/*", "*"]
            .iter()
            .any(|p| trimmed.starts_with(p))
        {
            continue;
        }
        for (i, _) in line.match_indices(name) {
            let (before, after) = (&line[..i], &line[i + name.len()..]);
            if before.chars().next_back().is_some_and(ident)
                || after.chars().next().is_some_and(ident)
            {
                continue;
            }
            if let Some(member) = member_access(after) {
                // A receiver: not a member itself, a decorator
                // (`@run.setter`) or a file name in a string or path
                // (`"run.sh"`, `./run.ts`).
                if !before.ends_with(['.', ':', '>', '@', '\'', '"', '`', '/', '\\'])
                    && member.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
                {
                    n += 1;
                }
                continue;
            }
            let Some(args) = after.trim_start().strip_prefix('(') else {
                continue;
            };
            let before = before.trim_end();
            if not_bare(before)
                || before
                    .rsplit(|c: char| !ident(c))
                    .next()
                    .is_some_and(|w| DEFINES.contains(&w))
            {
                continue;
            }
            if method_header(args) {
                continue;
            }
            n += 1;
        }
    }
    n
}

/// The member name after `.` or `?.` that starts `after`, if any.
fn member_access(after: &str) -> Option<&str> {
    after
        .strip_prefix("?.")
        .or_else(|| after.strip_prefix('.').filter(|m| !m.starts_with('.')))
}

/// Whether `before`, the trimmed text ahead of `name(`, makes it something
/// other than a bare call: a member (`x.run(`, `Mod::run(`, `p->run(`), a
/// Go method header (`func (t *T) run(`), or other text after a lone `>`
/// (JSX such as `<p>run(x)</p>`). A lone `:` (an object value such as
/// `data: run(x)`, a ternary or a `case`) and an arrow's `=>` still leave a
/// bare call; object keys and type annotations never reach here, as their
/// name is followed by `:` rather than `(`.
fn not_bare(before: &str) -> bool {
    if before.ends_with("::") || before.ends_with("->") {
        return true;
    }
    if before.ends_with("=>") {
        return false;
    }
    before.ends_with(['.', '>', ')'])
}

/// Keywords that put a definition's name right after them.
const DEFINES: &[&str] = &[
    "def", "function", "func", "fn", "class", "async", "get", "set",
];

/// Whether `args`, the rest of a line after `name(`, closes the parentheses
/// on that line and goes on with `{` or `:` (a method header such as
/// `run() {` or `run(): void {`, not a call).
fn method_header(args: &str) -> bool {
    let mut depth = 1usize;
    for (i, c) in args.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let rest = args[i + 1..].trim_start();
                    return rest.starts_with('{') || rest.starts_with(':');
                }
            }
            _ => {}
        }
    }
    false
}

/// The text of unit `i` of `v` in `src`, if any.
fn text<'a>(v: &[Entity], src: &'a str, i: Option<usize>) -> Option<&'a str> {
    src.get(v.get(i?)?.span.clone())
}

#[cfg(test)]
mod tests {
    use crate::merge::{merge_files_report, MergeStrategy};
    use crate::{MergeOptions, MergeOutcome};
    use std::path::Path;

    #[test]
    fn unrelated_mentions_do_not_hide_removed_bindings() {
        let function = "function run(x) { g(x) }\n";
        for (name, binding, noise) in [
            (
                "codec",
                "import { codec } from './codec';\n",
                "function shadow(codec) { codec(1) }\n",
            ),
            ("run", function, "function literal() { g(\"run(1)\") }\n"),
            ("run", function, "import { run as enc } from './run';\n"),
        ] {
            let render = |keep: bool, add: bool| {
                let declaration = if keep { binding } else { "" };
                let old = if keep {
                    format!("{name}(0)")
                } else {
                    String::new()
                };
                let new = if add {
                    format!("{name}(1)")
                } else {
                    String::new()
                };
                format!("{noise}{declaration}function f0() {{ {old} }}\nconst anchor = 1;\nfunction f2() {{ {new} }}\n")
            };
            let base = render(true, false);
            let removed = render(false, false);
            let added = render(true, true);
            for (o, t) in [(&removed, &added), (&added, &removed)] {
                assert!(crate::line::merge_lines(&base, o, t, &Default::default()).is_clean());
                assert!(
                    crate::merge_files(Path::new("x.ts"), &base, o, t, &Default::default())
                        .unwrap()
                        .conflicts()
                        > 0,
                    "{noise}"
                );
            }
        }
    }

    /// New uses that sit next to a local of the same name, which doesn't
    /// reach them.
    #[test]
    fn a_read_beside_a_local_of_the_same_name_conflicts() {
        let ts = ("x.ts", "function run(x) { g(x) }\n");
        let py = ("x.py", "def run(x):\n    g(x)\n");
        let go = ("x.go", "func run(x int) int {\n\treturn x\n}\n");
        for ((path, def), new) in [
            (ts, "const h = function run() { }; run(1)"),
            (py, "xs = [run for run in run(1)]"),
            (py, "class A:\n        run = run(1)"),
            (
                go,
                "switch run := any(run(1)).(type) {\n\tdefault:\n\t\tg(run)\n\t}",
            ),
            (go, "for run := range run(1) {\n\t\tg(run)\n\t}"),
            (go, "select {\n\tcase run := <-run(1):\n\t\tg(run)\n\t}"),
            (go, "xs := []int{run: 1}\n\tg(xs)"),
            (py, "from run import h\n    run(1)"),
            (
                py,
                "run = 1\n\n    def b():\n        global run\n        return run(1)",
            ),
            (
                py,
                "run = 1\n    def c():\n        global run\n        return [run(1) for z in y]",
            ),
            (
                py,
                "run = 1\n    def c():\n        global run\n        return lambda: run(1)",
            ),
            (ts, "class C {\n        [run(1)](run) {}\n    }"),
        ] {
            let file = |keep: bool, add: bool| {
                let (def, old) = if keep { (def, "run(0)") } else { ("", "g(0)") };
                let new = if add { new } else { "g(2)" };
                match path {
                    "x.ts" => format!(
                        "{def}function f0() {{ {old} }}\nconst anchor = 1;\nfunction f2() {{\n    {new}\n}}\n"
                    ),
                    "x.py" => format!(
                        "{def}def f0():\n    {old}\nanchor = 1\n\ndef f2():\n    {new}\n"
                    ),
                    _ => format!(
                        "package p\n\n{def}func f0() {{\n\t{old}\n}}\nconst anchor = 1\n\nfunc f2() {{\n\t{new}\n}}\n"
                    ),
                }
            };
            let (base, removed, added) = (file(true, false), file(false, false), file(true, true));
            for (o, t) in [(&removed, &added), (&added, &removed)] {
                assert!(
                    crate::line::merge_lines(&base, o, t, &Default::default()).is_clean(),
                    "{new}"
                );
                let out =
                    crate::merge_files(Path::new(path), &base, o, t, &Default::default()).unwrap();
                assert!(out.conflicts() > 0, "{new}: {}", out.text());
                assert!(out.text().contains(def), "{new}: {}", out.text());
            }
        }
    }

    #[test]
    fn unrelated_names_do_not_mask_a_deleted_binding() {
        let ts = (
            "x.ts",
            "function run() {}\n",
            "function added() { run() }\n",
        );
        let py = ("x.py", "def run(x): pass\n", "def added(): run(1)\n");
        let mut missed = Vec::new();
        for ((path, def, new), noise) in [
            (py, "class V:\n    if c:\n        def run(self): pass\n    else:\n        def run(self): pass\n    y = run\n"),
            (py, "class V:\n    try:\n        from m import run\n    except E:\n        run = None\n    y = run\n"),
            (py, "class V:\n    with c:\n        run = 1\n    y = run\n"),
            (ts, "export { run } from './run';\n"),
            (ts, "type M = { [run: string]: number };\n"),
            (ts, "function v(c) { if (c) { var run = 1 } return run }\n"),
            (
                ("x.py", "def run(): pass\n", "def added(): run()\n"),
                "def m(v):\n    match v:\n        case run: return run\n",
            ),
        ] {
            let base = format!("{def}{noise}");
            let removed = noise.to_string();
            let added = format!("{base}{new}");
            for (o, t) in [(&removed, &added), (&added, &removed)] {
                assert!(crate::line::merge_lines(&base, o, t, &Default::default()).is_clean());
                let out =
                    crate::merge_files(Path::new(path), &base, o, t, &Default::default()).unwrap();
                if out.conflicts() == 0 || !out.text().contains(def) {
                    missed.push(out.text().to_owned());
                }
            }
        }
        assert!(missed.is_empty(), "{missed:?}");
    }

    /// A value of the same name hides no type.
    #[test]
    fn a_type_read_beside_a_value_of_the_same_name_conflicts() {
        for (def, ty) in [
            ("enum run { A }\n", "run.A"),
            ("type run = number;\n", "run"),
            ("class run {}\n", "run"),
            ("interface run {}\n", "run"),
        ] {
            let base = format!(
                "{def}function f0(x: {ty}) {{ }}\nconst anchor = 1;\nfunction f2() {{\n}}\n"
            );
            let removed = base.replace(def, "").replace(&format!("x: {ty}"), "");
            let added = base.replace(
                "function f2() {\n}",
                &format!("function f2() {{\n    function h(run: {ty}) {{ g(run) }}\n}}"),
            );
            for (o, t) in [(&removed, &added), (&added, &removed)] {
                assert!(crate::line::merge_lines(&base, o, t, &Default::default()).is_clean());
                let r = crate::merge_files(Path::new("x.ts"), &base, o, t, &Default::default())
                    .unwrap();
                assert!(r.conflicts() > 0, "{def}: {}", r.text());
                assert!(r.text().contains(def), "{def}: {}", r.text());
            }
        }
    }

    /// A shadow of the deleted name elsewhere in the file, and a new member,
    /// key or keyword named like it, are no use of the definition.
    #[test]
    fn shadows_and_members_named_like_a_deleted_definition_stay_clean() {
        let ts = (
            "x.ts",
            "function run(x) { g(x) }\n",
            "function shadow(run) { return run(1); }\n",
            "function f0() { run(0) }\n",
            "function f0() { }\n",
            "function f2() { }\n",
            ["g(j.run)", "g({run: 1})"],
            "function f2() { @ }\n",
        );
        let py = (
            "x.py",
            "def run(x):\n    g(x)\n",
            "def shadow(run):\n    return run(1)\n",
            "def f0():\n    run(0)\n",
            "def f0():\n    g(0)\n",
            "def f2():\n    g(2)\n",
            ["g(j.run)", "g(run=1)"],
            "def f2():\n    g(2)\n    @\n",
        );
        let go = (
            "x.go",
            "func run(x int) {\n\tg(x)\n}\n",
            "func shadow(run func(int)) {\n\trun(1)\n}\n",
            "func f0() {\n\trun(0)\n}\n",
            "func f0() {\n}\n",
            "func f2() {\n}\n",
            ["g(j.run)", "g(T{run: 1})"],
            "func f2() {\n\t@\n}\n",
        );
        for (path, def, shadow, old, dropped, before, uses, after) in [ts, py, go] {
            let head = if path == "x.go" { "package p\n\n" } else { "" };
            let file = |def: &str, f0: &str, f2: &str| {
                format!("{head}{shadow}\n{def}\n{f0}\nanchor = 1\n\n{f2}")
            };
            for new in uses {
                let base = file(def, old, before);
                let removed = file("", dropped, before);
                let added = file(def, old, &after.replace('@', new));
                for (o, t) in [(&removed, &added), (&added, &removed)] {
                    assert!(crate::line::merge_lines(&base, o, t, &Default::default()).is_clean());
                    let r = crate::merge_files(Path::new(path), &base, o, t, &Default::default())
                        .unwrap();
                    assert_eq!(r.conflicts(), 0, "{path} {new}: {}", r.text());
                }
            }
        }
    }

    /// A read ahead of a local of the same name (Go's `run := run(1)`) is
    /// still of the deleted definition.
    #[test]
    fn a_read_before_a_go_local_of_the_same_name_conflicts() {
        let base = "package p\n\nfunc run(x int) int {\n\treturn x\n}\n\nfunc f0() {\n\trun(0)\n}\n\nvar anchor = 1\n\nfunc f2() {\n}\n";
        let removed = base
            .replace("func run(x int) int {\n\treturn x\n}\n\n", "")
            .replace("\trun(0)\n", "");
        let added = base.replace(
            "func f2() {\n}\n",
            "func f2() {\n\trun := run(1)\n\tg(run)\n}\n",
        );
        for (o, t) in [(&removed, &added), (&added, &removed)] {
            let r = crate::merge_files(Path::new("x.go"), base, o, t, &Default::default()).unwrap();
            assert!(r.conflicts() > 0, "{}", r.text());
        }
    }

    /// Python's `match` patterns read the name they qualify or construct.
    #[test]
    fn match_patterns_naming_a_deleted_definition_conflict() {
        for (def, old, pattern) in [
            ("limit = 42\n", "g(limit)", "limit.MAX"),
            ("def run(x):\n    g(x)\n", "run(0)", "run()"),
            ("class run:\n    pass\n", "run()", "run(x=1)"),
        ] {
            let base =
                format!("{def}\ndef f0():\n    {old}\n\nanchor = 1\n\ndef f2(v):\n    pass\n");
            let removed = base.replace(def, "").replace(old, "g(0)");
            let added = base.replace(
                "    pass\n",
                &format!("    match v:\n        case {pattern}:\n            pass\n"),
            );
            // The class case's own `pass` must stay as base has it.
            let added = if def.starts_with("class") {
                base.replace(
                    "def f2(v):\n    pass\n",
                    &format!(
                        "def f2(v):\n    match v:\n        case {pattern}:\n            pass\n"
                    ),
                )
            } else {
                added
            };
            for (o, t) in [(&removed, &added), (&added, &removed)] {
                assert!(crate::line::merge_lines(&base, o, t, &Default::default()).is_clean());
                let r = crate::merge_files(Path::new("x.py"), &base, o, t, &Default::default())
                    .unwrap();
                assert!(r.conflicts() > 0, "{pattern}: {}", r.text());
            }
        }
    }

    macro_rules! fixture {
        ($dir:literal, $ext:literal) => {
            (
                concat!("f.", $ext),
                include_str!(concat!("../../../../tests/fixtures/", $dir, "/base.", $ext)),
                include_str!(concat!("../../../../tests/fixtures/", $dir, "/ours.", $ext)),
                include_str!(concat!(
                    "../../../../tests/fixtures/",
                    $dir,
                    "/theirs.",
                    $ext
                )),
            )
        };
    }

    /// Git merges each cleanly and leaves a name unbound. Yonk conflicts on
    /// the import block alone, in both directions; the rest merges.
    #[test]
    fn conflict_is_on_the_import_block() {
        let cases = [
            ("sinon", fixture!("git_clean_drops_used_import", "ts")),
            (
                "sinon",
                fixture!("git_clean_drops_used_import_in_place", "ts"),
            ),
            ("mock", fixture!("git_clean_drops_used_import_py", "py")),
            ("strings", fixture!("git_clean_drops_used_import_go", "go")),
        ];
        for (name, (path, base, ours, theirs)) in cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let r = merge_files_report(Path::new(path), base, o, t, &MergeOptions::default())
                    .unwrap();
                assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
                let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                    panic!("{path}: {r:?}");
                };
                assert_eq!(*conflicts, 1, "{path}: {merged}");
                // Git's clean result left a name dangling: a break caught.
                assert!(r.breaks > 0, "{path}: {r:?}");
                let start = merged.find("<<<<<<<").unwrap();
                let end = merged.find(">>>>>>>").unwrap();
                let block = &merged[start..end];
                assert!(block.contains(name), "{path}: {merged}");
                // The other side's new use stays, outside the conflict.
                assert!(
                    merged[end..].contains(&format!("{name}.")),
                    "{path}: {merged}"
                );
            }
        }
    }

    /// Bead yonk-mvsb: the import-removing side still spells the name, but
    /// only as a member or key (`env.sinon`, `{ sinon: true }`, Python's
    /// `mocker.mock`, `stub(mock=1)`), never as a bare use: it doesn't get
    /// the name some other way, so the binding is lost and the import block
    /// conflicts, as when it drops every mention. Before, any whole-word
    /// mention hid the loss and git's clean result came back.
    #[test]
    fn member_uses_on_the_removing_side_do_not_hide_a_lost_import() {
        let (path, base, ours, theirs) = fixture!("git_clean_drops_used_import", "ts");
        let ts = ours.replace(
            "const spy = vi.fn();",
            "const spy = env.sinon.spy();\n  const cfg = { sinon: true };",
        );
        let (py_path, py_base, py_ours, py_theirs) =
            fixture!("git_clean_drops_used_import_py", "py");
        let py = py_ours.replace("spy = mocker.stub()", "spy = mocker.mock.stub(mock=1)");
        let cases = [
            ("sinon", path, base, ts.as_str(), theirs),
            ("mock", py_path, py_base, py.as_str(), py_theirs),
        ];
        for (name, path, base, ours, theirs) in cases {
            assert_ne!(ours, base, "{path}: the replace must apply");
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let r = merge_files_report(Path::new(path), base, o, t, &MergeOptions::default())
                    .unwrap();
                let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                    panic!("{path}: {r:?}");
                };
                assert_eq!(*conflicts, 1, "{path}: {merged}");
                let start = merged.find("<<<<<<<").unwrap();
                let end = merged.find(">>>>>>>").unwrap();
                assert!(merged[start..end].contains(name), "{path}: {merged}");
                assert!(r.breaks > 0, "{path}: {r:?}");
            }
        }
    }

    /// Control for the above: a bare use on the removing side (a global
    /// `sinon`) still means the name is ambient there, not lost.
    #[test]
    fn bare_use_on_the_removing_side_keeps_gits_clean_result() {
        let (path, base, ours, theirs) = fixture!("git_clean_drops_used_import", "ts");
        let ours = ours.replace("const spy = vi.fn();", "const spy = sinon.spy();");
        let git = crate::line::merge_lines(base, &ours, theirs, &Default::default());
        assert!(git.is_clean());
        let r = merge_files_report(
            Path::new(path),
            base,
            &ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(r.outcome, MergeOutcome::Clean(git.text));
    }

    /// Bead yonk-6fm5: ours drops chai's `expect` import and keeps the
    /// runner's global `expect`; theirs adds a chai-style test
    /// (`.to.equal`) away from the imports. Git is clean. Validation may
    /// reject a clean entity merge for it (yonk-js91), but the name is still
    /// bound, so git's clean result is returned as is, in both directions:
    /// yonk adds
    /// no conflict git does not have for a rebound import.
    #[test]
    fn rebound_import_keeps_gits_clean_result() {
        let path = "a.spec.ts";
        let base = "import { expect } from 'chai';\n\ndescribe('s', () => {\n  it('a', () => {\n    expect(1).toBe(1);\n  });\n});\n\nexport const x = 1;\n";
        let ours = "describe('s', () => {\n  it('a', () => {\n    expect(1).toBe(1);\n  });\n});\n\nexport const x = 1;\n";
        let theirs = "import { expect } from 'chai';\n\ndescribe('s', () => {\n  it('a', () => {\n    expect(1).toBe(1);\n  });\n});\n\nexport const x = 1;\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let git = crate::line::merge_lines(base, o, t, &Default::default());
            assert!(git.is_clean(), "{}", git.text);
            assert!(!git.text.contains("from 'chai'"), "{}", git.text);
            let r =
                merge_files_report(Path::new(path), base, o, t, &MergeOptions::default()).unwrap();
            assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{r:?}");
            assert_eq!(r.breaks, 0, "{r:?}");
        }
    }

    /// Bead yonk-7f1z (nest f0c95c8): ours deletes `const jsonCodec` with its
    /// uses, theirs adds a test that reads it (`jsonCodec.encode(...)`).
    /// Git merges cleanly into code that reads a name nothing defines. Bead
    /// yonk-1a81 decided that this conflicts, as a deleted function called
    /// bare does (yonk-pxp6): the conflict is on the deleted `const` alone,
    /// in both directions and with both diff algorithms, the new read stays
    /// outside it, and the dangling name still counts as a break caught.
    /// Ours also swapped chai's imported `expect` for the test runner's
    /// global one: not a lost binding, so not counted.
    #[test]
    fn deleted_definition_read_through_a_member_conflicts() {
        let dir = "bench_regress_nest_f0c95c8_nats_record_serializer_spec";
        let (path, base, ours, theirs) = fixture!(
            "bench_regress_nest_f0c95c8_nats_record_serializer_spec",
            "ts"
        );
        // `git merge`'s line merge (histogram, as the merge driver runs it)
        // and `git merge-file`'s (Myers, the default).
        let git_merge = MergeOptions {
            line: crate::line::MergeOptions {
                diff_algorithm: crate::line::DiffAlgorithm::Histogram,
                level: crate::line::MergeLevel::Zealous,
                ..Default::default()
            },
            ..MergeOptions::default()
        };
        for opts in [&git_merge, &MergeOptions::default()] {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                assert!(crate::line::merge_lines(base, o, t, &Default::default()).is_clean());
                let r = merge_files_report(Path::new(path), base, o, t, opts).unwrap();
                assert_eq!(r.strategy, MergeStrategy::Entity, "{dir}");
                let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                    panic!("{dir}: {r:?}");
                };
                assert_eq!(*conflicts, 1, "{dir}: {merged}");
                let start = merged.find("<<<<<<<").unwrap();
                let end = merged.find(">>>>>>>").unwrap();
                assert!(
                    merged[start..end].contains("const jsonCodec = nats.JSONCodec();"),
                    "{dir}: {merged}"
                );
                assert!(
                    merged[end..].contains("jsonCodec.encode"),
                    "{dir}: {merged}"
                );
                assert!(!merged.contains("from 'chai'"), "{dir}: {merged}");
                assert_eq!(r.breaks, 1, "{dir}: {r:?}");
            }
        }
    }

    /// Bead yonk-max1: a follow-up of yonk-7f1z said the Myers line merge
    /// (`git merge-file`'s default, and Yonk's library default) repeats
    /// theirs' new test on nest f0c95c8 while histogram (`git merge`, the
    /// driver) does not. It does not reproduce, neither at 7f1z's commit nor
    /// now, nor with git 2.43's `git merge-file` (plain, `--diff3`,
    /// `--zdiff3`): every one equals git's ort merge (`expected.ts`), in both
    /// directions. Pin that, and that Yonk's result doesn't depend on the
    /// line diff either: the new test appears once.
    #[test]
    fn myers_and_histogram_agree_on_nest_f0c95c8() {
        use crate::line::{merge_lines_with_options, DiffAlgorithm, Labels};
        let dir = "bench_regress_nest_f0c95c8_nats_record_serializer_spec";
        let (path, base, ours, theirs) = fixture!(
            "bench_regress_nest_f0c95c8_nats_record_serializer_spec",
            "ts"
        );
        let expected = include_str!(
            "../../../../tests/fixtures/bench_regress_nest_f0c95c8_nats_record_serializer_spec/expected.ts"
        );
        let new_test = "it('nats message with data and nats headers'";
        assert_eq!(theirs.matches(new_test).count(), 1);
        let opts = |diff_algorithm| crate::line::MergeOptions {
            diff_algorithm,
            ..Default::default()
        };
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let mut results = Vec::new();
            for alg in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                let line = merge_lines_with_options(base, o, t, &Labels::default(), &opts(alg));
                assert!(line.is_clean(), "{dir} {alg:?}");
                assert_eq!(line.text, expected, "{dir} {alg:?}");
                let r = merge_files_report(
                    Path::new(path),
                    base,
                    o,
                    t,
                    &MergeOptions {
                        line: opts(alg),
                        ..MergeOptions::default()
                    },
                )
                .unwrap();
                let text = r.outcome.text().to_owned();
                assert_eq!(text.matches(new_test).count(), 1, "{dir} {alg:?}: {text}");
                results.push(text);
            }
            assert_eq!(results[0], results[1], "{dir}");
        }
    }
}

#[cfg(test)]
mod definitions {
    use super::{calls, reads};
    use crate::line::{merge_lines, Labels};
    use crate::merge::{merge_files_report, MergeStrategy};
    use crate::Language;
    use crate::{MergeOptions, MergeOutcome};
    use std::path::Path;

    macro_rules! fixture {
        ($dir:literal, $ext:literal) => {
            (
                concat!("f.", $ext),
                include_str!(concat!("../../../../tests/fixtures/", $dir, "/base.", $ext)),
                include_str!(concat!("../../../../tests/fixtures/", $dir, "/ours.", $ext)),
                include_str!(concat!(
                    "../../../../tests/fixtures/",
                    $dir,
                    "/theirs.",
                    $ext
                )),
            )
        };
    }

    fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> crate::merge::MergeReport {
        merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap()
    }

    /// Bead yonk-pxp6: one side deletes or renames a definition (and its
    /// own calls), the other adds a call to it far away. Git merges each
    /// cleanly into code that calls a name nothing defines. Yonk conflicts
    /// on that definition alone, in both directions; the new call stays,
    /// outside the conflict.
    #[test]
    fn conflict_is_on_the_removed_definition() {
        let cases = [
            (
                "formatDate",
                fixture!("git_clean_calls_deleted_function", "ts"),
            ),
            (
                "load",
                fixture!("git_clean_calls_renamed_function_py", "py"),
            ),
            (
                "parseKey",
                fixture!("git_clean_calls_renamed_function_go", "go"),
            ),
            (
                "parseKey",
                fixture!("git_clean_calls_deleted_function_go", "go"),
            ),
        ];
        for (name, (path, base, ours, theirs)) in cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                assert!(merge_lines(base, o, t, &Labels::default()).is_clean());
                let r = merge(path, base, o, t);
                assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
                let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                    panic!("{path}: {r:?}");
                };
                assert_eq!(*conflicts, 1, "{path}: {merged}");
                let start = merged.find("<<<<<<<").unwrap();
                let end = merged.find(">>>>>>>").unwrap();
                let block = &merged[start..end];
                assert!(block.contains(&format!("{name}(")), "{path}: {merged}");
                assert!(calls(&merged[end..], name) > 0, "{path}: {merged}");
            }
        }
    }

    /// Where the removed name is not really lost, git's clean result
    /// stands: no new false conflict.
    #[test]
    fn names_still_bound_stay_clean() {
        let base = "export function run(n: number): number {\n  return n + 1;\n}\n\n\
                    export function a(): number {\n  return run(1);\n}\n\n\
                    export function b(): number {\n  return 2;\n}\n\n\
                    export function c(): number {\n  return 3;\n}\n";
        let tail = "\nexport function d(): number {\n  return run(4);\n}\n";
        let theirs = format!("{base}{tail}");
        // Ours moved `run` to another module and imports it from there.
        let moved = format!(
            "import {{ run }} from './run';\n\n{}",
            &base[base.find("export function a").unwrap()..]
        );
        // Ours deleted `run`; theirs only calls a method of that name, or
        // defines one, or mentions it in a comment.
        let deleted = base
            .replace(
                "export function run(n: number): number {\n  return n + 1;\n}\n\n",
                "",
            )
            .replace("return run(1);", "return 2;");
        let method =
            format!("{base}\nexport function d(j: Job): number {{\n  return j.run(4);\n}}\n");
        let defines =
            format!("{base}\nexport class Job {{\n  run(): number {{\n    return 4;\n  }}\n}}\n");
        let comment = format!(
            "{base}\n// run(4) was here\nexport function d(): number {{\n  return 4;\n}}\n"
        );
        let cases = [
            (moved.as_str(), theirs.as_str()),
            (deleted.as_str(), method.as_str()),
            (deleted.as_str(), defines.as_str()),
            (deleted.as_str(), comment.as_str()),
        ];
        for (ours, theirs) in cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let git = merge_lines(base, o, t, &Labels::default());
                assert!(git.is_clean());
                let r = merge("f.ts", base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{o}\n---\n{t}");
            }
        }
    }

    /// Go: a function deleted from a file whose own code never called it may
    /// have moved to another file of the package, which needs no import.
    /// Git's clean result stands; a rename in place still conflicts.
    #[test]
    fn go_deletion_without_local_calls_stays_clean() {
        let base = "package p\n\nfunc helper() int {\n\treturn 1\n}\n\n\
                    func A() int {\n\treturn 2\n}\n\nfunc B() int {\n\treturn 3\n}\n";
        let ours = base.replace("func helper() int {\n\treturn 1\n}\n\n", "");
        let theirs = format!("{base}\nfunc C() int {{\n\treturn helper()\n}}\n");
        let git = merge_lines(base, &ours, &theirs, &Labels::default());
        assert!(git.is_clean());
        let r = merge("p.go", base, &ours, &theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(git.text));

        let renamed = base.replace("helper", "helperV2");
        let r = merge("p.go", base, &renamed, &theirs);
        assert_eq!(r.outcome.conflicts(), 1, "{}", r.outcome.text());
    }

    /// Bead yonk-1a81: one side deletes a top-level constant (and its own
    /// reads), the other adds a read through a member far away. Git merges
    /// each cleanly into code that reads a name nothing defines; Yonk
    /// conflicts on the deleted definition alone, in both directions, and
    /// the new read stays outside the conflict.
    #[test]
    fn member_read_of_a_deleted_definition_conflicts() {
        let ts_base = "const codec = makeCodec();\n\n\
                       export function a(): string {\n  return codec.encode(1);\n}\n\n\
                       export function b(): number {\n  return 2;\n}\n\n\
                       export function c(): number {\n  return 3;\n}\n";
        let ts_ours = ts_base
            .replace("const codec = makeCodec();\n\n", "")
            .replace("codec.encode(1)", "JSON.stringify(1)");
        let ts_theirs = format!(
            "{ts_base}\nexport function d(): string | undefined {{\n  return codec?.encode(4);\n}}\n"
        );
        let py_base = "SETTINGS = {\"a\": 1}\n\n\ndef a():\n    return SETTINGS.get(\"a\")\n\n\n\
                       def b():\n    return 2\n\n\ndef c():\n    return 3\n";
        let py_ours = py_base
            .replace("SETTINGS = {\"a\": 1}\n\n\n", "")
            .replace("SETTINGS.get(\"a\")", "1");
        let py_theirs = format!("{py_base}\n\ndef d():\n    return SETTINGS.get(\"d\")\n");
        let go_base = "package p\n\nvar registry = newRegistry()\n\n\
                       func A() int {\n\treturn registry.Len()\n}\n\n\
                       func B() int {\n\treturn 2\n}\n\nfunc C() int {\n\treturn 3\n}\n";
        let go_ours = go_base
            .replace("var registry = newRegistry()\n\n", "")
            .replace("registry.Len()", "1");
        let go_theirs = format!("{go_base}\nfunc D() int {{\n\treturn registry.Len()\n}}\n");
        let cases = [
            ("codec", "f.ts", ts_base, ts_ours, ts_theirs),
            ("SETTINGS", "f.py", py_base, py_ours, py_theirs),
            ("registry", "p.go", go_base, go_ours, go_theirs),
        ];
        for (name, path, base, ours, theirs) in &cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                assert!(
                    merge_lines(base, o, t, &Labels::default()).is_clean(),
                    "{path}"
                );
                let r = merge(path, base, o, t);
                let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                    panic!("{path}: {r:?}");
                };
                assert_eq!(*conflicts, 1, "{path}: {merged}");
                let start = merged.find("<<<<<<<").unwrap();
                let end = merged.find(">>>>>>>").unwrap();
                assert!(merged[start..end].contains(name), "{path}: {merged}");
                assert!(calls(&merged[end..], name) > 0, "{path}: {merged}");
            }
        }
    }

    /// Bead yonk-7l79: one side deletes a top-level definition (and its own
    /// uses), the other adds a plain value read of it far away (`[foo]`,
    /// `f(foo)`, `x = foo`, `{ foo }`). Git merges each cleanly into code
    /// that reads a name nothing defines; Yonk conflicts on the deleted
    /// definition alone, in both directions, and the new read stays outside
    /// the conflict.
    #[test]
    fn value_read_of_a_deleted_definition_conflicts() {
        let ts_base = "const LIMIT = 10;\n\n\
                       export function a(): number {\n  return LIMIT + 1;\n}\n\n\
                       export function b(): number {\n  return 2;\n}\n\n\
                       export function c(): number {\n  return 3;\n}\n";
        let ts_ours = ts_base
            .replace("const LIMIT = 10;\n\n", "")
            .replace("LIMIT + 1", "11");
        let ts_reads = [
            "export function d(): number[] {\n  return [LIMIT];\n}\n",
            "export function d(): number {\n  return Math.max(LIMIT, 4);\n}\n",
            "export function d(): object {\n  return { LIMIT };\n}\n",
            "export function d(): string {\n  return `${LIMIT}`;\n}\n",
        ];
        let py_base = "TIMEOUT = 5\n\n\ndef a():\n    return TIMEOUT * 2\n\n\n\
                       def b():\n    return 2\n\n\ndef c():\n    return 3\n";
        let py_ours = py_base
            .replace("TIMEOUT = 5\n\n\n", "")
            .replace("TIMEOUT * 2", "10");
        let py_reads = [
            "def d():\n    return [TIMEOUT]\n",
            "def d():\n    return max(TIMEOUT, 4)\n",
            "def d():\n    return connect(timeout=TIMEOUT)\n",
            // `global` makes the assignment rebind the top-level name, so
            // the read is of the deleted definition (yonk-mbs3).
            "def d():\n    global TIMEOUT\n    TIMEOUT = TIMEOUT + 1\n    return [TIMEOUT]\n",
        ];
        let go_base = "package p\n\nvar limit = 10\n\n\
                       func A() int {\n\treturn limit + 1\n}\n\n\
                       func B() int {\n\treturn 2\n}\n\nfunc C() int {\n\treturn 3\n}\n";
        let go_ours = go_base
            .replace("var limit = 10\n\n", "")
            .replace("limit + 1", "11");
        let go_reads = [
            "func D() []int {\n\treturn []int{limit}\n}\n",
            "func D() int {\n\treturn max(limit, 4)\n}\n",
        ];
        let mut cases = Vec::new();
        for r in ts_reads {
            cases.push((
                "LIMIT",
                "f.ts",
                ts_base,
                ts_ours.clone(),
                format!("{ts_base}\n{r}"),
            ));
        }
        for r in py_reads {
            cases.push((
                "TIMEOUT",
                "f.py",
                py_base,
                py_ours.clone(),
                format!("{py_base}\n\n{r}"),
            ));
        }
        for r in go_reads {
            cases.push((
                "limit",
                "p.go",
                go_base,
                go_ours.clone(),
                format!("{go_base}\n{r}"),
            ));
        }
        for (name, path, base, ours, theirs) in &cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let git = merge_lines(base, o, t, &Labels::default());
                assert!(git.is_clean(), "{path}: {theirs}");
                let r = merge(path, base, o, t);
                let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                    panic!("{path}: {theirs}\n{r:?}");
                };
                assert_eq!(*conflicts, 1, "{path}: {merged}");
                let start = merged.find("<<<<<<<").unwrap();
                let end = merged.find(">>>>>>>").unwrap();
                assert!(merged[start..end].contains(name), "{path}: {merged}");
                // The new read stays, after the conflict.
                let lang = Language::from_path(Path::new(path)).unwrap();
                let after = merged[end..].split_once('\n').map_or("", |(_, a)| a);
                let tail = match lang == Language::Go {
                    true => format!("package p\n\n{after}"),
                    false => after.to_string(),
                };
                assert!(reads::reads(lang, &tail, None, name), "{path}: {merged}");
                assert!(r.breaks > 0, "{path}: {r:?}");
            }
        }
    }

    /// A deleted definition whose name the other side only uses as
    /// something else (a key, a keyword argument's name, a member, a
    /// parameter or local of its own, a string) leaves git's clean result
    /// standing: no new false conflict.
    #[test]
    fn value_reads_of_other_things_stay_clean() {
        let ts_base = "const LIMIT = 10;\n\n\
                       export function a(): number {\n  return LIMIT + 1;\n}\n\n\
                       export function b(): number {\n  return 2;\n}\n\n\
                       export function c(): number {\n  return 3;\n}\n";
        let ts_ours = ts_base
            .replace("const LIMIT = 10;\n\n", "")
            .replace("LIMIT + 1", "11");
        let ts_other = [
            "export function d(): object {\n  return { LIMIT: 4 };\n}\n",
            "export function d(j: Job): number {\n  return j.LIMIT;\n}\n",
            "export function d(LIMIT: number): number[] {\n  return [LIMIT];\n}\n",
            "export function d(): number[] {\n  const LIMIT = 4;\n  return [LIMIT];\n}\n",
            "export function d(): string {\n  return 'LIMIT';\n}\n",
        ];
        let py_base = "TIMEOUT = 5\n\n\ndef a():\n    return TIMEOUT * 2\n\n\n\
                       def b():\n    return 2\n\n\ndef c():\n    return 3\n";
        let py_ours = py_base
            .replace("TIMEOUT = 5\n\n\n", "")
            .replace("TIMEOUT * 2", "10");
        let py_other = [
            "def d():\n    return connect(TIMEOUT=4)\n",
            "def d(TIMEOUT):\n    return [TIMEOUT]\n",
            "def d():\n    return [TIMEOUT for TIMEOUT in range(3)]\n",
        ];
        let mut cases = Vec::new();
        for r in ts_other {
            cases.push(("f.ts", ts_base, ts_ours.clone(), format!("{ts_base}\n{r}")));
        }
        for r in py_other {
            cases.push((
                "f.py",
                py_base,
                py_ours.clone(),
                format!("{py_base}\n\n{r}"),
            ));
        }
        for (path, base, ours, theirs) in &cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let git = merge_lines(base, o, t, &Labels::default());
                assert!(git.is_clean(), "{path}: {theirs}");
                let r = merge(path, base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{path}: {theirs}");
            }
        }
    }

    /// A member read that is not of the deleted name (`j.codec.x`, a
    /// file name in a string) leaves git's clean result standing.
    #[test]
    fn member_reads_of_other_things_stay_clean() {
        let base = "export function codec(n: number): number {\n  return n + 1;\n}\n\n\
                    export function a(): number {\n  return codec(1);\n}\n\n\
                    export function b(): number {\n  return 2;\n}\n\n\
                    export function c(): number {\n  return 3;\n}\n";
        let deleted = base
            .replace(
                "export function codec(n: number): number {\n  return n + 1;\n}\n\n",
                "",
            )
            .replace("return codec(1);", "return 2;");
        let member =
            format!("{base}\nexport function d(j: Job): number {{\n  return j.codec.size;\n}}\n");
        let file =
            format!("{base}\nexport function d(): string {{\n  return load('codec.json');\n}}\n");
        for theirs in [&member, &file] {
            for (o, t) in [
                (deleted.as_str(), theirs.as_str()),
                (theirs.as_str(), deleted.as_str()),
            ] {
                let git = merge_lines(base, o, t, &Labels::default());
                assert!(git.is_clean());
                let r = merge("f.ts", base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{o}\n---\n{t}");
            }
        }
    }

    /// Bead yonk-r2ga: the other side's new use of the deleted or renamed
    /// definition is a plain reference, not a call or a member read: a
    /// callback, an argument, a type. Git merges cleanly into code that
    /// names something nothing defines; Yonk conflicts on the definition,
    /// in both directions.
    #[test]
    fn plain_references_to_a_removed_definition_conflict() {
        let ts_base = "export function run(n: number): number {\n  return n + 1;\n}\n\n\
                       export function a(): number {\n  return run(1);\n}\n\n\
                       export function b(): number {\n  return 2;\n}\n\n\
                       export function c(): number {\n  return 3;\n}\n";
        let ts_ours = ts_base
            .replace(
                "export function run(n: number): number {\n  return n + 1;\n}\n\n",
                "",
            )
            .replace("return run(1);", "return 1;");
        let ty_base = "export interface Opts {\n  n: number;\n}\n\n\
                       export function a(o: Opts): number {\n  return o.n;\n}\n\n\
                       export function b(): number {\n  return 2;\n}\n\n\
                       export function c(): number {\n  return 3;\n}\n";
        let ty_ours = ty_base
            .replace("export interface Opts {\n  n: number;\n}\n\n", "")
            .replace("a(o: Opts)", "a(o: { n: number })");
        let py_base = "def load(p):\n    return p\n\n\ndef a():\n    return load(1)\n\n\n\
                       def b():\n    return 2\n\n\ndef c():\n    return 3\n";
        let py_ours = py_base.replace("load", "read");
        let go_base = "package p\n\nfunc parseKey(s string) string {\n\treturn s\n}\n\n\
                       func A() string {\n\treturn parseKey(\"a\")\n}\n\n\
                       func B() int {\n\treturn 2\n}\n\nfunc C() int {\n\treturn 3\n}\n";
        let go_ours = go_base.replace("parseKey", "parseName");
        let cases: Vec<(&str, &str, String, String)> = vec![
            (
                "f.ts",
                ts_base,
                ts_ours.clone(),
                "\nexport function d(xs: number[]) {\n  return xs.map(run);\n}\n".into(),
            ),
            (
                "f.ts",
                ts_base,
                ts_ours.clone(),
                "\nexport const handlers = [run];\n".into(),
            ),
            (
                "f.ts",
                ts_base,
                ts_ours,
                "\nexport function d() {\n  return { cb: run };\n}\n".into(),
            ),
            (
                "f.ts",
                ty_base,
                ty_ours,
                "\nexport function d(o: Opts): number {\n  return o.n * 2;\n}\n".into(),
            ),
            ("f.py", py_base, py_ours, "\n\nHANDLERS = [load]\n".into()),
            ("f.go", go_base, go_ours, "\nvar keyFn = parseKey\n".into()),
        ];
        for (path, base, ours, tail) in cases {
            let theirs = format!("{base}{tail}");
            for (o, t) in [(ours.as_str(), theirs.as_str()), (&theirs, &ours)] {
                assert!(
                    merge_lines(base, o, t, &Labels::default()).is_clean(),
                    "{tail}"
                );
                let r = merge(path, base, o, t);
                assert_eq!(r.strategy, MergeStrategy::Entity, "{tail}");
                assert_eq!(r.outcome.conflicts(), 1, "{tail}: {}", r.outcome.text());
                assert!(r.breaks > 0, "{tail}");
            }
        }
    }

    /// Bead yonk-r2ga: a name spelled like the removed definition that is a
    /// local, a parameter, a member, a key or text keeps git's clean result.
    #[test]
    fn locals_members_and_text_named_like_it_stay_clean() {
        let base = "export function run(n: number): number {\n  return n + 1;\n}\n\n\
                    export function a(): number {\n  return run(1);\n}\n\n\
                    export function b(): number {\n  return 2;\n}\n\n\
                    export function c(): number {\n  return 3;\n}\n";
        let ours = base
            .replace(
                "export function run(n: number): number {\n  return n + 1;\n}\n\n",
                "",
            )
            .replace("return run(1);", "return 1;");
        let tails = [
            "\nexport function d(run: () => number) {\n  return [run];\n}\n",
            "\nexport function d() {\n  const run = 4;\n  return [run];\n}\n",
            "\nexport function d(xs: number[]) {\n  return xs.map((run) => run + 1);\n}\n",
            "\nexport function d(j: { run: number }) {\n  return j.run;\n}\n",
            "\nexport const d = { run: 1 };\n",
            "\nexport const d = 'run';\n",
            "\n// run is gone\nexport const d = 1;\n",
        ];
        for tail in tails {
            let theirs = format!("{base}{tail}");
            for (o, t) in [(ours.as_str(), theirs.as_str()), (&theirs, &ours)] {
                let git = merge_lines(base, o, t, &Labels::default());
                assert!(git.is_clean(), "{tail}");
                let r = merge("f.ts", base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{tail}");
            }
        }
        // Python: a parameter or a local named like it, a keyword argument,
        // or a removing side whose star import may bring it back.
        let base = "def load(p):\n    return p\n\n\ndef a():\n    return load(1)\n\n\n\
                    def b():\n    return 2\n\n\ndef c():\n    return 3\n";
        let ours = base.replace("load", "read");
        for tail in [
            "\n\ndef d(load):\n    return [load]\n",
            "\n\ndef d():\n    load = 1\n    return [load]\n",
            "\n\ndef d(f):\n    return f(load=1)\n",
        ] {
            let theirs = format!("{base}{tail}");
            for (o, t) in [(ours.as_str(), theirs.as_str()), (&theirs, &ours)] {
                let git = merge_lines(base, o, t, &Labels::default());
                assert!(git.is_clean(), "{tail}");
                let r = merge("f.py", base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{tail}");
            }
        }
        // Ours deleted `load` and star-imports a module that may define it.
        let starred = format!(
            "from loaders import *\n\n\n{}",
            &base[base.find("def a").unwrap()..]
        )
        .replace("return load(1)", "return 1");
        // Without the star import, the same merge conflicts.
        let plain = starred.replace("from loaders import *\n\n\n", "");
        let theirs = format!("{base}\n\nHANDLERS = [load]\n");
        assert_eq!(merge("f.py", base, &plain, &theirs).outcome.conflicts(), 1);
        let git = merge_lines(base, &starred, &theirs, &Labels::default());
        assert!(git.is_clean());
        let r = merge("f.py", base, &starred, &theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(git.text));
        // Go: ours deleted `parseKey` and dot-imports a package that may
        // define it; without the dot import the same merge conflicts.
        let base = "package p\n\nfunc parseKey(s string) string {\n\treturn s\n}\n\n\
                    func A() string {\n\treturn parseKey(\"a\")\n}\n\n\
                    func B() int {\n\treturn 2\n}\n\nfunc C() int {\n\treturn 3\n}\n";
        let plain = base
            .replace("func parseKey(s string) string {\n\treturn s\n}\n\n", "")
            .replace("return parseKey(\"a\")", "return \"a\"");
        let dotted = plain.replace(
            "package p\n",
            "package p\n\nimport . \"example.com/keys\"\n",
        );
        let theirs = format!("{base}\nvar keyFn = parseKey\n");
        assert_eq!(merge("f.go", base, &plain, &theirs).outcome.conflicts(), 1);
        let git = merge_lines(base, &dotted, &theirs, &Labels::default());
        assert!(git.is_clean());
        let r = merge("f.go", base, &dotted, &theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(git.text));
    }
    /// Bead yonk-eiwc: the other side's new use of the deleted definition
    /// sits after a lone `:` (an object value) or an arrow's `=>`. Git
    /// merges cleanly; Yonk still conflicts on the deleted definition.
    #[test]
    fn calls_after_colon_or_arrow_still_conflict() {
        let base = "export function run(n: number): number {\n  return n + 1;\n}\n\n\
                    export function a(): number {\n  return run(1);\n}\n\n\
                    export function b(): number {\n  return 2;\n}\n\n\
                    export function c(): number {\n  return 3;\n}\n";
        let ours = base
            .replace(
                "export function run(n: number): number {\n  return n + 1;\n}\n\n",
                "",
            )
            .replace("return run(1);", "return 1;");
        let uses = [
            "\nexport function d(x: number) {\n  return { data: run(x) };\n}\n",
            "\nexport function d(xs: number[]) {\n  return xs.map(x => run(x));\n}\n",
        ];
        for tail in uses {
            let theirs = format!("{base}{tail}");
            for (o, t) in [(ours.as_str(), theirs.as_str()), (&theirs, &ours)] {
                assert!(merge_lines(base, o, t, &Labels::default()).is_clean());
                let r = merge("f.ts", base, o, t);
                assert_eq!(r.outcome.conflicts(), 1, "{tail}: {}", r.outcome.text());
            }
        }
    }

    #[test]
    fn bare_calls_only() {
        let cases = [
            ("run(1)", 1),
            ("x = await run (1);", 1),
            ("new run()", 1),
            ("j.run(1)", 0),
            ("Mod::run(1)", 0),
            ("p->run(1)", 0),
            ("def run(x):", 0),
            ("function run(x) {", 0),
            ("func (t *T) run() {", 0),
            ("  run(): void {", 0),
            ("  run(a, b) {", 0),
            ("// run(1)", 0),
            ("# run(1)", 0),
            ("rerun(1) + run_x(2) + run", 0),
            ("f(run(1), run(2))", 2),
            ("describe('x', () => { run(1) })", 1),
            // Member reads (bead yonk-1a81): the receiver counts, a member
            // or a file name does not.
            ("run.x(1)", 1),
            ("  data: run.encode({", 1),
            ("run?.x", 1),
            ("f(run.a, run.b)", 2),
            ("j.run.x", 0),
            ("j?.run.x", 0),
            ("@run.setter", 0),
            ("exec('run.sh')", 0),
            ("import './run.js'", 0),
            ("run..x", 0),
            ("run.5", 0),
            ("// run.x", 0),
            // Bead yonk-eiwc: a lone `:` or `=>` still leaves a bare call.
            ("  data: run(x),", 1),
            ("xs.map(x => run(x))", 1),
            ("xs.map((x) =>run(x))", 1),
            ("ok ? a : run(x)", 1),
            ("case 1: run(x)", 1),
            ("{ run: run(x) }", 1),
            ("Mod:: run(1)", 0),
            ("p -> run(1)", 0),
            ("<p>run(x)</p>", 0),
            // Object keys and type annotations named `run` are not calls.
            ("{ run: 1, x: run }", 0),
            ("let run: (x: number) => void;", 0),
            ("  run(x: number): void;", 0),
            ("  run?: () => void;", 0),
        ];
        for (line, n) in cases {
            assert_eq!(calls(line, "run"), n, "{line}");
        }
    }
}

#[cfg(test)]
mod parse_counts {
    use crate::merge::{merge_files_report, MergeStrategy};
    use crate::MergeOptions;
    use std::path::Path;

    /// Parses one merge runs (this thread's parser-cache count).
    fn parses_for(path: &str, base: &str, ours: &str, theirs: &str) -> (usize, MergeStrategy) {
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let r = merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        (parses() - before, r.strategy)
    }

    /// Bead yonk-3kdk: the checks reuse the merge's parses of base, ours and
    /// theirs. A merge whose entity result validation rejects for an
    /// unresolved name parses each input once, the entity result once and
    /// git's clean result once; it used to parse the three inputs again
    /// for each check run (twice).
    #[test]
    fn checks_reuse_the_merges_parses() {
        // Ours renames `foo` to `bar`, theirs adds a call to `foo`: the
        // entity merge is clean, validation rejects it, git's clean result
        // is checked, and the renamed definition conflicts.
        let base = "def foo():\n    return 1\n\n\ndef main():\n    return 0\n";
        let ours = "def bar():\n    return 1\n\n\ndef main():\n    return 0\n";
        let theirs = "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n";
        let (n, strategy) = parses_for("m.py", base, ours, theirs);
        assert_eq!(strategy, MergeStrategy::Entity);
        assert_eq!(n, 5);
        // Ours removes an import, theirs uses it far away: git's clean
        // result is checked too, and the import block conflicts.
        let base = include_str!("../../../../tests/fixtures/git_clean_drops_used_import/base.ts");
        let ours = include_str!("../../../../tests/fixtures/git_clean_drops_used_import/ours.ts");
        let theirs =
            include_str!("../../../../tests/fixtures/git_clean_drops_used_import/theirs.ts");
        let (n, strategy) = parses_for("f.ts", base, ours, theirs);
        assert_eq!(strategy, MergeStrategy::Entity);
        assert_eq!(n, 5);
    }
}
