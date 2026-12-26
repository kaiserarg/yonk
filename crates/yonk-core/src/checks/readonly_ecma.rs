//! A new write to a TypeScript property the other side made `readonly` (bead
//! yonk-jls5j): `k.n = 2`, `k.n += 1`, `k.n++`, `[k.n] = a` or `delete k.n`,
//! which no longer compiles. The property is one of a class or an interface,
//! which may be written on one line (bead yonk-1lp83.392), and the receiver a
//! variable or, in a method of the class, `this`.
//!
//! Also a new write to the elements of such a property after the other side
//! changed its written type from `T[]` or `Array<T>` to `readonly T[]` or
//! `ReadonlyArray<T>` (bead yonk-1lp83.204): a call of one of [`MUTATORS`]
//! (`k.a.push(1)`), or `k.a[0] = x`, `k.a[0]++` or `[k.a[0]] = b`.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The class is the only thing of its name in its file, and the property is
//!   declared once per version, as a public field or a parameter property,
//!   without `static`, `abstract`, `accessor` or a decorator ([`declared`]).
//!   An interface is also neither generic nor extending, and neither its file
//!   nor the using file extends it.
//! - A `delete` counts as new only if the side that added it declares the
//!   property with `?`: without one, strict TypeScript rejects it already.
//! - The receiver is a parameter or a `const` or `let` variable annotated with
//!   exactly the class, and nothing in its scope may rebind its name
//!   ([`is_read`]) or, before the write, narrow it to a subclass, which may
//!   make the property writable again ([`narrows`]). Or it is `this` in an
//!   instance method of the class or an arrow function in a field, where no
//!   `function` or other class gives `this` another meaning ([`this_member`]).
//! - The class's name means the class everywhere in the using file
//!   ([`is_class_use`]), which declares it or imports it through a relative
//!   path that fits no other file of the merge: by name, as the default export
//!   (`import L from './a'`, then `k: L`) or in a namespace (`import * as a`,
//!   then `k: a.K`; bead yonk-1lp83.317).
//! - A default import counts only if every version of the declaring file surely
//!   has the class as its default export ([`is_default`]).
//! - With a receiver written `a.K`, every mention of `a` in the using file is
//!   its import, a type `a.x` or an access `a.x` ([`is_namespace_use`]), so
//!   nothing can shadow it.
//! - An array property has one of those four types in every version
//!   ([`array_type`]), and is not optional for the side that added the write.
//!   The names `Array` and `ReadonlyArray` mean the built-in types
//!   ([`rebinds_array`]). Nothing before the write may narrow `k.a` itself, as
//!   `Array.isArray(k.a)` does ([`Target::narrows_array`]).
//! - The side that made the property `readonly` has no such write itself, and
//!   the file has no `@ts-ignore` or the like.
//!
//! Limits: `this.n` anywhere in a constructor or directly in the initializer of
//! a field, receivers without a written type, `for (k.n of a)`, `delete` of a
//! property without `?` (also `n: T | undefined`, or where `strictNullChecks`
//! is off), `delete k?.n`, `delete k["n"]`, variables of a generic class,
//! interfaces that are generic, extending or extended, object type aliases, a
//! field that became a parameter property, barrel files and path aliases are not
//! reported. Nor is an interface that is on one line in one version and split
//! over lines in another, or one on one line that lost another `readonly` in the
//! same change, as only their number is compared before a tree is read, or a
//! property whose name is in quotes. Nor are
//! `k: a.default`, `export { K as default }`, `export =`, a default export that
//! is new or changed in the merge, a file that imports the class both by name
//! and as the default, and a namespace that is also passed on as a value or
//! whose name is declared again anywhere in the file. Files the merge did not
//! change are not seen.
//!
//! Of arrays, these are missed too: optional properties, unions, tuples,
//! `Readonly<T[]>` and type aliases as the property's type, properties of an
//! object type alias, `k.a.length = 0`, `delete k.a[0]`, `k.a["push"](1)`,
//! `k.a["0"] = x`, `k.a.push.apply(..)`, `for (k.a[0] of b)`, an array under
//! another name (`const a = k.a`), and any write after `k.a` was passed to a
//! call or compared.
//!
//! The kind is [`FindingKind::MissingField`], the one for code out of step
//! with a changed declaration: the merge acts on a `BrokenReference` as if the
//! name were gone, and `--fix` on an `ArityMismatch`.
//!
//! Cost: candidates come from the entities alone. Only when a side did add a
//! `readonly` or a `ReadonlyArray`, and the other side changed a file that
//! names the class, or that has an import while the class may be a default
//! export, is a syntax tree read, one at a time.

use super::keys_ecma::resolves_to;
use super::{
    count, mentions, node_field, plain_string, uses_ts, walk, FileAnalysis, Finding, FindingKind,
    MergeSide, BASE, MERGED,
};
use crate::{EntityKind, Language};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The longest write a message shows in full, in characters.
const MAX_SNIPPET: usize = 60;

/// The methods of `Array` that change it, which `ReadonlyArray` lacks.
const MUTATORS: [&str; 9] = [
    "push",
    "pop",
    "shift",
    "unshift",
    "splice",
    "sort",
    "reverse",
    "fill",
    "copyWithin",
];

/// What a side did to a property.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    /// It made the property `readonly`.
    Property,
    /// It made the property's type a readonly array.
    Array,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for (class, member, change) in changed_members(files, home, side) {
                let target = Target {
                    files,
                    home,
                    class,
                    member,
                    change,
                };
                if let Some(found) = target.check(opaque, side) {
                    out.extend(found);
                }
            }
        }
    }
}

/// Whether `f` is a file this check reads: only TypeScript has the types.
fn is_typescript(f: &FileAnalysis) -> bool {
    matches!(f.lang, Language::TypeScript | Language::Tsx)
}

/// The class and name of each property of `files[home]` that `side` may have
/// made `readonly` or a readonly array, judged by the entities (and `side`'s
/// tree for a constructor or an interface on one line); [`Target::confirm`]
/// makes sure.
fn changed_members<'f>(
    files: &'f [FileAnalysis],
    home: usize,
    side: MergeSide,
) -> Vec<(&'f str, &'f str, Change)> {
    let (x, y) = (side.version(), side.other().version());
    let mut out = Vec::new();
    let Some(f) = files.get(home) else {
        return out;
    };
    if !is_typescript(f)
        || f.src[x] == f.src[BASE]
        || f.src[y] == f.src[MERGED]
        || f.path.is_some_and(|p| p.contains(".d."))
        || !["readonly", "ReadonlyArray"]
            .iter()
            .any(|word| mentions(f.src[x], word))
    {
        return out;
    }
    // Of a repeated name any one does: `once` wants exactly one.
    let members = |v: usize| -> HashMap<&'f str, &'f str> {
        f.entities[v]
            .iter()
            .filter(|e| matches!(e.kind, EntityKind::Method | EntityKind::Type))
            .filter_map(|e| Some((e.name.as_str(), f.src[v].get(e.span.clone())?)))
            .collect()
    };
    // The other versions are only listed once a member may have changed.
    let mut others = None;
    for e in f.entities[x].iter() {
        let Some(text) = f.src[x].get(e.span.clone()) else {
            continue;
        };
        if !text.contains("readonly") && !text.contains("ReadonlyArray") {
            continue;
        }
        let once = |name: &str| {
            [BASE, x, y, MERGED]
                .iter()
                .all(|&v| count(&f.defs[v], name) == 1)
        };
        // An interface whose members are no entities, as on one line.
        let whole = e.kind == EntityKind::Type;
        let (class, member) = if whole {
            (e.name.as_str(), "")
        } else if let Some(names) = e.name.split_once('.') {
            names
        } else {
            continue;
        };
        if !is_identifier(class) || !once(class) {
            continue;
        }
        if whole {
            if !mentions(text, "interface") {
                continue;
            }
        } else if e.kind != EntityKind::Method
            || !is_identifier(member)
            || !once(&e.name)
            || ![BASE, x, y, MERGED].iter().all(|&v| {
                count(&f.defs[v], &format!("{class}.get {member}")) == 0
                    && count(&f.defs[v], &format!("{class}.set {member}")) == 0
            })
        {
            continue;
        }
        let [base, using, merged] =
            others.get_or_insert_with(|| [members(BASE), members(y), members(MERGED)]);
        let name = e.name.as_str();
        let (Some(base), Some(using), Some(merged)) =
            (base.get(name), using.get(name), merged.get(name))
        else {
            continue;
        };
        if whole || member == "constructor" {
            let grew = |words: fn(&str) -> usize| {
                words(text) > words(base) && words(merged) > words(using)
            };
            let property = grew(|text| text.matches("readonly").count());
            let array = grew(array_words);
            let used = || {
                let default = may_be_default(f);
                files.iter().any(|f| may_use(f, x, y, class, default))
            };
            if (property || array) && used() {
                let found = readonly_members(f, x, class).unwrap_or_default();
                out.extend(
                    found
                        .into_iter()
                        .filter(|(_, change)| match change {
                            Change::Property => property,
                            Change::Array => array,
                        })
                        .map(|(name, change)| (class, name, change)),
                );
            }
            continue;
        }
        let parts = [text, merged, base, using].map(field_parts);
        let [Some(text), Some(merged), Some(base), Some(using)] = parts else {
            continue;
        };
        if text.0 && merged.0 && !base.0 && !using.0 {
            out.push((class, member, Change::Property));
        }
        if [text.1, merged.1].map(array_text) == [Some(true); 2]
            && [base.1, using.1].map(array_text) == [Some(false); 2]
        {
            out.push((class, member, Change::Array));
        }
    }
    out
}

/// Whether version `y` may have added a use of `class` to `f` that the merge
/// has and `x` has not. `default`: the class may be a default export.
fn may_use(f: &FileAnalysis, x: usize, y: usize, class: &str, default: bool) -> bool {
    is_typescript(f)
        && f.src[y] != f.src[BASE]
        && f.src[MERGED] != f.src[x]
        && may_name(f.src[MERGED], class, default)
}

/// Whether a file with this text may name the class: a default import can give
/// it any name.
fn may_name(text: &str, class: &str, default: bool) -> bool {
    mentions(text, class) || (default && text.contains("import"))
}

/// Whether the merged file may have a default export, judged by its text.
fn may_be_default(f: &FileAnalysis) -> bool {
    f.src[MERGED].contains("default")
}

/// The parameter properties of the class `class` in version `v`, or the
/// properties of the interface, that are `readonly` or a readonly array, one
/// item for each. Some may have been so in base. Of an interface, a name that
/// is declared twice, also once in quotes, is left out.
fn readonly_members<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    class: &str,
) -> Option<Vec<(&'a str, Change)>> {
    if !f.tree_ok(v) {
        return None;
    }
    let tree = &*f.tree(v)?;
    let src: &'a str = f.src[v];
    let (class, _) = top_level_class(tree, src, class)?;
    let mut out = Vec::new();
    if is_interface(class) {
        let body = class.child_by_field_name("body")?;
        let mut c = body.walk();
        // `n`, `'n'` and `['n']` are one property, but [`declared`] compares
        // the names as written.
        let bare = |c: char| matches!(c, '[' | ']' | '\'' | '"') || c.is_whitespace();
        let names: Vec<&str> = body
            .named_children(&mut c)
            .filter_map(|m| node_field(m, "name", src))
            .map(|name| name.trim_matches(bare))
            .collect();
        for m in body.named_children(&mut c) {
            if m.kind() != "property_signature" {
                continue;
            }
            let Some(name) = node_field(m, "name", src).filter(|n| is_identifier(n)) else {
                continue;
            };
            if names.iter().filter(|other| **other == name).count() != 1 {
                continue;
            }
            if has_child(m, "readonly") {
                out.push((name, Change::Property));
            }
            if array_type(m, src) == Some(true) {
                out.push((name, Change::Array));
            }
        }
        return Some(out);
    }
    for p in constructor_parameters(class, src) {
        let Some(name) = p
            .child_by_field_name("pattern")
            .filter(|n| n.kind() == "identifier")
            .and_then(|n| src.get(n.byte_range()))
        else {
            continue;
        };
        if has_child(p, "readonly") {
            out.push((name, Change::Property));
        }
        if is_parameter_property(p) && array_type(p, src) == Some(true) {
            out.push((name, Change::Array));
        }
    }
    Some(out)
}

/// How many types in `text` may be a readonly array: each `ReadonlyArray`, and
/// each `readonly` right after a `:`, where it is no modifier.
fn array_words(text: &str) -> usize {
    let types = text.match_indices("readonly").filter(|(at, _)| {
        text.get(..*at)
            .is_some_and(|before| before.trim_end().ends_with(':'))
    });
    text.matches("ReadonlyArray").count() + types.count()
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn is_identifier(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(is_ident_char)
}

/// `text` without the whitespace and comments it starts with; `None` if one
/// doesn't end.
fn skip_comments(text: &str) -> Option<&str> {
    let mut rest = text.trim_start();
    loop {
        rest = if let Some(line) = rest.strip_prefix("//") {
            line.split_once('\n').map_or("", |(_, r)| r)
        } else if let Some(block) = rest.strip_prefix("/*") {
            block.split_once("*/")?.1
        } else {
            return Some(rest);
        }
        .trim_start();
    }
}

/// Whether the public field whose source is `text` is `readonly`, and what
/// follows its name and `?` or `!`. `None` for a method, a member this check
/// leaves alone (`static`, not public, decorated, ..), and anything that can't
/// be read.
fn field_parts(text: &str) -> Option<(bool, &str)> {
    let mut rest = skip_comments(text)?;
    let mut readonly = false;
    loop {
        let end = rest.find(|c| !is_ident_char(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        if word.is_empty() {
            return None;
        }
        let after = skip_comments(after)?;
        // A modifier only if a name follows: `readonly = 1` is a name.
        if after.starts_with(|c| is_ident_char(c) || matches!(c, '*' | '[' | '\'' | '"' | '#')) {
            match word {
                "public" | "override" | "declare" => {}
                "readonly" => readonly = true,
                _ => return None,
            }
            rest = after;
            continue;
        }
        let after = skip_comments(after.strip_prefix(['?', '!']).unwrap_or(after))?;
        return matches!(after.chars().next(), Some(':' | '=' | ';') | None)
            .then_some((readonly, after));
    }
}

/// Whether the type that `rest`, the source of a field after its name, starts
/// with looks like a readonly array (`Some(true)`) or another one. `None` if it
/// has no type or one that is certainly no array. Only a guess: [`array_type`]
/// makes sure.
fn array_text(rest: &str) -> Option<bool> {
    let text = skip_comments(rest.strip_prefix(':')?)?;
    let end = text.find(|c| !is_ident_char(c)).unwrap_or(text.len());
    match text.get(..end)? {
        "ReadonlyArray" => Some(true),
        "Array" => Some(false),
        word => text.contains("[]").then_some(word == "readonly"),
    }
}

/// The property `member` of `class`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    class: &'f str,
    member: &'f str,
    /// What one side did to it.
    change: Change,
}

/// What the home file's trees say of the class.
#[derive(Clone, Copy)]
struct Confirmed {
    /// The merged file exports the class by name.
    exported: bool,
    /// It is the default export in every version.
    default: bool,
    /// A method of the class may be a type guard (`this is L`).
    guards: bool,
    /// It is an interface.
    interface: bool,
    /// The writing side declares the property with `?`, so it may delete it.
    optional: bool,
}

/// What one version of a file does with the property. A `delete` is a write,
/// and for [`Change::Array`] only a write to the elements is one.
#[derive(Default)]
struct Uses<'a> {
    /// Each write to it on a receiver that is certainly of the class.
    bad: Vec<&'a str>,
    /// How many writes to a property of that name there are, on anything.
    all: usize,
}

/// A variable or parameter annotated with the class.
struct Receiver<'a> {
    name: &'a str,
    /// The id of the node that declares it.
    declared: usize,
    /// Its type is written `a.K`, with a namespace import `a`.
    qualified: bool,
    scope: Range<usize>,
    /// Nothing in its scope may rebind the name.
    known: bool,
    /// Something before this point may have narrowed its type.
    narrowed: bool,
    writes: Vec<&'a str>,
}

impl<'a> Target<'_, 'a> {
    /// The findings, one per file; `None` if in doubt.
    fn check(&self, opaque: &[&str], side: MergeSide) -> Option<Vec<Finding>> {
        let (class, member) = (self.class, self.member);
        let (x, y) = (side.version(), side.other().version());
        let default = self.files.get(self.home).is_some_and(may_be_default);
        let users: Vec<usize> = (0..self.files.len())
            .filter(|&i| {
                self.files.get(i).is_some_and(|f| {
                    may_use(f, x, y, class, default)
                        && mentions(f.src[MERGED], member)
                        && !["@ts-ignore", "@ts-expect-error", "@ts-nocheck"]
                            .iter()
                            .any(|comment| f.src[MERGED].contains(comment))
                })
            })
            .collect();
        if users.is_empty()
            || opaque.iter().any(|text| mentions(text, class))
            || self.files.iter().any(|f| {
                let text = f.src[MERGED];
                (text.contains("declare module") || text.contains("declare global"))
                    && mentions(text, class)
                    // One that gives every readonly array more methods.
                    || self.change == Change::Array && text.contains("interface ReadonlyArray")
            })
        {
            return None;
        }
        let confirmed = self.confirm(x, y)?;
        let mut found = Vec::new();
        for i in users {
            if i != self.home && !confirmed.exported && !confirmed.default {
                continue;
            }
            if let Some(write) = self.added(i, x, y, confirmed) {
                found.push(self.finding(i, side, write));
            }
        }
        // With such a write of its own, that side was broken before the merge.
        let clean = |(i, f): (usize, &FileAnalysis)| {
            !is_typescript(f)
                || !may_name(f.src[x], class, confirmed.default)
                || !mentions(f.src[x], member)
                || self.uses(i, x, confirmed).is_some_and(|u| u.bad.is_empty())
        };
        (!found.is_empty() && self.files.iter().enumerate().all(clean)).then_some(found)
    }

    fn finding(&self, i: usize, side: MergeSide, write: &str) -> Finding {
        let name = format!("{}.{}", self.class, self.member);
        let made = match self.change {
            Change::Property => "readonly",
            Change::Array => "a readonly array",
        };
        Finding {
            path: self.files.get(i).and_then(|f| f.path).map(str::to_string),
            kind: FindingKind::MissingField,
            side: Some(side),
            message: format!(
                "{} made `{name}` {made}, but {} added `{}`",
                side.name(),
                side.other().name(),
                snippet(write),
            ),
            symbol: name,
        }
    }

    /// Check the class and the property in the home file's trees; `None` if in
    /// doubt.
    fn confirm(&self, x: usize, y: usize) -> Option<Confirmed> {
        let f = self.files.get(self.home)?;
        if !(0..4).all(|v| f.tree_ok(v)) {
            return None;
        }
        let mut confirmed: Option<Confirmed> = None;
        let mut optional = false;
        let mut default = true;
        // The last one is the merged file.
        for v in [BASE, y, x, MERGED] {
            let tree = &*f.tree(v)?;
            let src = f.src[v];
            let (node, exported) = top_level_class(tree, src, self.class)?;
            let property = declared(node, src, self.member)?;
            let question = has_child(property, "?");
            let readonly = match self.change {
                Change::Property => has_child(property, "readonly"),
                // Without a `!`, a plain write to an optional one is an error.
                Change::Array if v == y && question => return None,
                Change::Array => {
                    let generic = annotated(property, "type")?.kind() == "generic_type";
                    if generic && rebinds_array(tree, src) {
                        return None;
                    }
                    array_type(property, src)?
                }
            };
            if readonly != (v == x || v == MERGED) {
                return None;
            }
            // Not the merged one: the other side may have dropped the `?`.
            if v == y {
                optional = question;
            }
            default = default && is_default(tree, src, self.class);
            let interface = !is_class(node);
            if confirmed.is_some_and(|c| c.interface != interface) {
                return None;
            }
            confirmed = Some(Confirmed {
                exported,
                default,
                guards: may_guard(node, src),
                interface,
                optional,
            });
        }
        confirmed
    }

    /// A write that version `y` added to file `i` and the merge has. `None` if
    /// there is none or it is unknown.
    fn added(&self, i: usize, x: usize, y: usize, target: Confirmed) -> Option<&'a str> {
        let merged = self.uses(i, MERGED, target).filter(|u| !u.bad.is_empty())?;
        // An annotation added to an old write doesn't make the write new.
        if merged.all <= self.uses(i, x, target)?.all {
            return None;
        }
        let (base, using) = (self.uses(i, BASE, target)?, self.uses(i, y, target)?);
        if using.all <= base.all {
            return None;
        }
        let times = |uses: &Uses, write: &str| uses.bad.iter().filter(|w| **w == write).count();
        merged.bad.into_iter().find(|write| {
            (target.optional || !is_delete(write)) && times(&using, write) > times(&base, write)
        })
    }

    /// The writes in version `v` of file `i`; `None` if it can't be judged.
    fn uses(&self, i: usize, v: usize, target: Confirmed) -> Option<Uses<'a>> {
        let (class, member) = (self.class, self.member);
        let f = self.files.get(i)?;
        let src: &'a str = f.src[v];
        if !mentions(src, member) {
            return Some(Uses::default());
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        // What the class is called here, and the id of the import that says so.
        let (local, import) = if i == self.home {
            (class, None)
        } else {
            let mut imports = imports(tree, src, class).into_iter().filter(|import| {
                (target.default || !import.default) && self.is_home(f.path, import.source)
            });
            match (imports.next(), imports.next()) {
                // `{ K }` of a class that is only the default export is an error.
                (Some(one), None) if !one.default && !target.exported => return None,
                (Some(one), None) => (one.local, Some(one.id)),
                (None, _) => (class, None),
                _ => return None,
            }
        };
        let namespaces: Vec<Namespace> = if i == self.home || !target.exported {
            Vec::new()
        } else {
            let mut found = namespaces(tree, src);
            found.retain(|n| self.is_home(f.path, n.source));
            found
        };
        // Every mention of a namespace's name is of that namespace.
        let mut clear = true;
        let mut all = 0;
        let mut known = true;
        let mut receivers: Vec<Receiver<'a>> = Vec::new();
        // The writes through `this`, and the member that last narrowed it.
        let mut own: Vec<&'a str> = Vec::new();
        let mut narrowed = None;
        walk(tree, |node| match node.kind() {
            "member_expression" => {
                all += usize::from(self.write_of(node, src).is_some());
            }
            "required_parameter" | "optional_parameter" | "variable_declarator" => {
                receivers.extend(receiver(node, src, local, &namespaces, class));
            }
            "this" if i == self.home && !target.interface => {
                // Most are neither, and need no look at what is around them.
                let narrowing = narrows(node, src, target.guards) || self.narrows_array(node, src);
                let write = self.write_on(node, src);
                if !narrowing && write.is_none() {
                    return;
                }
                let member = this_member(node, src, class).map(|m| m.id());
                if member.is_none() || member == narrowed {
                    return;
                }
                if narrowing {
                    narrowed = member;
                } else {
                    own.extend(write);
                }
            }
            "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
            | "property_identifier"
                if known =>
            {
                let name = src.get(node.byte_range());
                if let Some(namespace) = namespaces.iter().find(|n| name == Some(n.local)) {
                    clear = clear && is_namespace_use(node, namespace.id);
                    let extended = target.interface
                        && node.parent().is_some_and(|p| {
                            p.kind() == "nested_type_identifier"
                                && node_field(p, "name", src) == Some(class)
                                && is_extended(p)
                        });
                    known = !extended;
                }
                if known
                    && name == Some(local)
                    && node.kind() != "property_identifier"
                    && !is_qualified(node, src, &namespaces)
                {
                    known = match import {
                        // Without an import any mention is of something unknown.
                        None if i != self.home => false,
                        _ => is_class_use(node, import) && !(target.interface && is_extended(node)),
                    };
                }
            }
            _ => {}
        });
        // Not just without those receivers: an old write would then look new.
        if !known || (!clear && receivers.iter().any(|r| r.qualified)) {
            return None;
        }
        let mut bad = if receivers.is_empty() || all == 0 {
            Vec::new()
        } else {
            self.bad(tree, src, receivers, target.guards)
        };
        bad.append(&mut own);
        Some(Uses { bad, all })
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

    /// The writes to the property on one of `receivers`.
    fn bad(
        &self,
        tree: &Tree,
        src: &'a str,
        mut receivers: Vec<Receiver<'a>>,
        guards: bool,
    ) -> Vec<&'a str> {
        // Nodes come in the order they start in, so the receivers in scope are
        // a stack, the innermost last.
        receivers.sort_by_key(|r| (r.scope.start, Reverse(r.scope.end)));
        let mut next = 0;
        let mut active: Vec<usize> = Vec::new();
        walk(tree, |node| {
            if !matches!(
                node.kind(),
                "identifier"
                    | "type_identifier"
                    | "shorthand_property_identifier"
                    | "shorthand_property_identifier_pattern"
            ) {
                return;
            }
            let at = node.start_byte();
            while receivers.get(next).is_some_and(|r| r.scope.start <= at) {
                active.push(next);
                next += 1;
            }
            active.retain(|&r| receivers.get(r).is_some_and(|r| at < r.scope.end));
            let Some(name) = src.get(node.byte_range()) else {
                return;
            };
            let mut innermost = true;
            for &r in active.iter().rev() {
                let Some(r) = receivers.get_mut(r).filter(|r| r.name == name) else {
                    continue;
                };
                if r.declared != node.id() {
                    r.known = r.known && is_read(node, src);
                    r.narrowed =
                        r.narrowed || narrows(node, src, guards) || self.narrows_array(node, src);
                    if innermost && !r.narrowed {
                        r.writes.extend(self.write_on(node, src));
                    }
                }
                innermost = false;
            }
        });
        receivers
            .into_iter()
            .filter(|r| r.known)
            .flat_map(|r| r.writes)
            .collect()
    }

    /// The text of the write to the property on `receiver`, if it is in one.
    fn write_on(&self, receiver: Node, src: &'a str) -> Option<&'a str> {
        let access = receiver
            .parent()
            .filter(|p| is_field(*p, "object", receiver))?;
        src.get(self.write_of(access, src)?.byte_range())
    }

    /// Whether the array property of `receiver` is used in a way that may narrow
    /// its type from there on, as `Array.isArray(k.a)` makes it writable again.
    fn narrows_array(&self, receiver: Node, src: &str) -> bool {
        if self.change != Change::Array {
            return false;
        }
        let (receiver, Some(access)) = outermost(receiver) else {
            return false;
        };
        let member = match access.kind() {
            "member_expression" => node_field(access, "property", src) == Some(self.member),
            // `k["a"]` is the same property, and any other index may be.
            "subscript_expression" => true,
            _ => false,
        };
        member && is_field(access, "object", receiver) && narrows(access, src, false)
    }

    /// The expression that writes the property, if `access` is the `k.n` it
    /// writes to ([`written`]), or for [`Change::Array`] the one that writes the
    /// elements of `access`.
    fn write_of<'t>(&self, access: Node<'t>, src: &str) -> Option<Node<'t>> {
        if access.kind() != "member_expression"
            || node_field(access, "property", src) != Some(self.member)
            || is_optional(access)
        {
            return None;
        }
        if self.change == Change::Property {
            return written(access, src);
        }
        let (array, parent) = outermost(access);
        let parent = parent.filter(|p| is_field(*p, "object", array))?;
        match parent.kind() {
            "member_expression" => {
                let mutates = MUTATORS.contains(&node_field(parent, "property", src)?);
                outermost(parent).1.filter(|_| mutates && called(parent))
            }
            "subscript_expression" => {
                let index = parent.child_by_field_name("index")?;
                if is_optional(parent) || index.kind() == "string" {
                    return None;
                }
                written(parent, src).filter(|write| write.kind() != "unary_expression")
            }
            _ => None,
        }
    }
}

/// The assignment, update or `delete` that writes to `access`, also as a target
/// in a destructuring assignment.
fn written<'t>(access: Node<'t>, src: &str) -> Option<Node<'t>> {
    let (mut target, mut parent) = outermost(access);
    loop {
        let p = parent?;
        // The field of a pattern that holds what is written to.
        let field = match p.kind() {
            "assignment_expression" | "augmented_assignment_expression" => {
                return is_field(p, "left", target).then_some(p);
            }
            "update_expression" => return is_field(p, "argument", target).then_some(p),
            "unary_expression" => {
                return (is_field(p, "argument", target)
                    && node_field(p, "operator", src) == Some("delete")
                    && !is_asserted(access, p))
                .then_some(p);
            }
            "array_pattern" | "object_pattern" | "rest_pattern" => None,
            "pair_pattern" => Some("value"),
            "assignment_pattern" | "object_assignment_pattern" => Some("left"),
            _ => return None,
        };
        if field.is_some_and(|field| !is_field(p, field, target)) {
            return None;
        }
        (target, parent) = (p, p.parent());
    }
}

/// Whether a `!` stands between `access` and `delete`, the expression that
/// deletes it, or right after that: `delete k.n!` is an error of its own.
fn is_asserted(access: Node, delete: Node) -> bool {
    let mut at = access.parent();
    while let Some(node) = at {
        if node.kind() == "non_null_expression" {
            return true;
        }
        if node.id() == delete.id() {
            return delete
                .parent()
                .is_some_and(|p| p.kind() == "non_null_expression");
        }
        at = node.parent();
    }
    false
}

/// Whether `write`, the text of a write, is a `delete`.
fn is_delete(write: &str) -> bool {
    write
        .strip_prefix("delete")
        .is_some_and(|rest| !rest.starts_with(is_ident_char))
}

/// A write as a message shows it: on one line, and cut if it is long.
fn snippet(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_SNIPPET) {
        Some((end, _)) => format!("{}...", line.get(..end).unwrap_or_default()),
        None => line,
    }
}

/// The declaration of the property `name` in `class`, which may be an interface.
/// `None` unless it is declared exactly once, as a public instance property.
fn declared<'t>(class: Node<'t>, src: &str, name: &str) -> Option<Node<'t>> {
    let body = class.child_by_field_name("body")?;
    let mut c = body.walk();
    let mut found: Vec<Node> = Vec::new();
    for m in body.named_children(&mut c) {
        if node_field(m, "name", src) == Some(name) {
            found.push(m);
        }
    }
    found.extend(
        constructor_parameters(class, src)
            .into_iter()
            .filter(|p| node_field(*p, "pattern", src) == Some(name) && is_parameter_property(*p)),
    );
    let [property] = found[..] else {
        return None;
    };
    let mut c = property.walk();
    let plain = property.children(&mut c).all(|n| match n.kind() {
        "accessibility_modifier" => src.get(n.byte_range()) == Some("public"),
        "static" | "abstract" | "accessor" | "decorator" => false,
        _ => true,
    });
    let property_kind = match property.kind() {
        "public_field_definition" | "required_parameter" | "optional_parameter" => is_class(class),
        "property_signature" => is_interface(class),
        _ => false,
    };
    (plain && property_kind).then_some(property)
}

/// Whether the constructor parameter `node` also declares a property.
fn is_parameter_property(node: Node) -> bool {
    ["accessibility_modifier", "override_modifier", "readonly"]
        .iter()
        .any(|kind| has_child(node, kind))
}

/// Whether the written type of `property` is a readonly array (`readonly T[]`,
/// `ReadonlyArray<T>`) or a plain one (`T[]`, `Array<T>`). `None` for any other
/// type, or none.
fn array_type(property: Node, src: &str) -> Option<bool> {
    let written = annotated(property, "type")?;
    match written.kind() {
        "array_type" => Some(false),
        "readonly_type" => {
            let array = written.named_child(0)?;
            (written.named_child_count() == 1 && array.kind() == "array_type").then_some(true)
        }
        "generic_type" => {
            let arguments = written.child_by_field_name("type_arguments")?;
            let readonly = match node_field(written, "name", src)? {
                "Array" => false,
                "ReadonlyArray" => true,
                _ => return None,
            };
            (arguments.named_child_count() == 1).then_some(readonly)
        }
        _ => None,
    }
}

/// Whether the file may give the name `Array` or `ReadonlyArray` a meaning of
/// its own.
fn rebinds_array(tree: &Tree, src: &str) -> bool {
    let mut rebinds = false;
    walk(tree, |node| {
        if rebinds
            || !matches!(node.kind(), "identifier" | "type_identifier")
            || !matches!(src.get(node.byte_range()), Some("Array" | "ReadonlyArray"))
        {
            return;
        }
        rebinds = !node.parent().is_some_and(|p| match p.kind() {
            "generic_type" => is_field(p, "name", node),
            "member_expression" => is_field(p, "object", node),
            "new_expression" => is_field(p, "constructor", node),
            "call_expression" => is_field(p, "function", node),
            "binary_expression" => true,
            _ => false,
        });
    });
    rebinds
}

/// The parameters of the constructor of `class`, also of its overloads.
fn constructor_parameters<'t>(class: Node<'t>, src: &str) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    let Some(body) = class
        .child_by_field_name("body")
        .filter(|_| is_class(class))
    else {
        return out;
    };
    let mut c = body.walk();
    for m in body.named_children(&mut c) {
        if node_field(m, "name", src) != Some("constructor") {
            continue;
        }
        if let Some(parameters) = m.child_by_field_name("parameters") {
            let mut c = parameters.walk();
            out.extend(parameters.named_children(&mut c));
        }
    }
    out
}

/// Whether a method of `class` may be a type guard for its receiver: one says
/// `this is`, or the class inherits methods from elsewhere.
fn may_guard(class: Node, src: &str) -> bool {
    let mut c = class.walk();
    let extends = class
        .children(&mut c)
        .any(|n| n.kind() == "class_heritage" && has_child(n, "extends_clause"));
    let mut this = false;
    extends
        || src
            .get(class.byte_range())
            .unwrap_or_default()
            .split_whitespace()
            .any(|word| {
                let guard = this && word == "is";
                this = word.ends_with("this");
                guard
            })
}

/// Whether `node`, a receiver, is used in a way that may narrow its type from
/// there on: `k instanceof L`, `k === l`, `k.constructor === L`, `isL(k)` or,
/// if its class may have such methods (`guards`), `k.isL()`.
fn narrows(node: Node, src: &str, guards: bool) -> bool {
    let (node, Some(parent)) = outermost(node) else {
        return false;
    };
    match parent.kind() {
        // Any call may be of a type guard or an assertion function.
        "arguments" => parent
            .parent()
            .is_some_and(|call| call.kind() == "call_expression"),
        "binary_expression" => match node_field(parent, "operator", src) {
            Some("instanceof") => is_field(parent, "left", node),
            Some("===" | "!==" | "==" | "!=") => {
                let other = if is_field(parent, "left", node) {
                    "right"
                } else {
                    "left"
                };
                !matches!(node_field(parent, other, src), Some("null" | "undefined"))
            }
            _ => false,
        },
        "member_expression" => {
            node_field(parent, "property", src) == Some("constructor") || (guards && called(parent))
        }
        "subscript_expression" => guards && called(parent),
        _ => false,
    }
}

/// Whether `node` is what a call calls.
fn called(node: Node) -> bool {
    let (node, parent) = outermost(node);
    parent.is_some_and(|p| p.kind() == "call_expression" && is_field(p, "function", node))
}

/// The class or interface declaration `name` at the top level of a file, and
/// whether it is exported by that name. `None` unless every mention of the name
/// in the file is of that declaration, and for an interface that is generic,
/// extends another or is extended.
fn top_level_class<'t>(tree: &'t Tree, src: &str, name: &str) -> Option<(Node<'t>, bool)> {
    let root = tree.root_node();
    let mut found = None;
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let (declaration, exported) = if statement.kind() == "export_statement" {
            let declaration = statement.child_by_field_name("declaration");
            (declaration, !has_child(statement, "default"))
        } else {
            (Some(statement), false)
        };
        let class = declaration.filter(|d| {
            (is_class(*d) || is_interface(*d)) && node_field(*d, "name", src) == Some(name)
        });
        if let Some(class) = class {
            if found.replace((class, exported)).is_some() {
                return None;
            }
        }
    }
    let found = found?;
    // Only now, so that such an interface still counts as a second declaration.
    let interface = is_interface(found.0);
    if interface
        && (found.0.child_by_field_name("type_parameters").is_some()
            || has_child(found.0, "extends_type_clause"))
    {
        return None;
    }
    let mut known = true;
    walk(tree, |node| {
        if known
            && matches!(
                node.kind(),
                "identifier"
                    | "type_identifier"
                    | "shorthand_property_identifier"
                    | "shorthand_property_identifier_pattern"
            )
            && src.get(node.byte_range()) == Some(name)
        {
            known = is_class_use(node, None) && !(interface && is_extended(node));
        }
    });
    known.then_some(found)
}

fn is_class(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration" | "abstract_class_declaration"
    )
}

fn is_interface(node: Node) -> bool {
    node.kind() == "interface_declaration"
}

/// Whether the class or interface `name` is surely the module's default export.
fn is_default(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let mut defaults = root
        .named_children(&mut c)
        .filter(|n| n.kind() == "export_statement" && has_child(*n, "default"));
    let (Some(one), None) = (defaults.next(), defaults.next()) else {
        return false;
    };
    if one.child_by_field_name("source").is_some() {
        return false;
    }
    if let Some(declaration) = one.child_by_field_name("declaration") {
        return (is_class(declaration) || is_interface(declaration))
            && node_field(declaration, "name", src) == Some(name);
    }
    one.child_by_field_name("value")
        .is_some_and(|v| v.kind() == "identifier" && src.get(v.byte_range()) == Some(name))
}

/// Whether `node`, the name of an interface, is what another one extends.
fn is_extended(node: Node) -> bool {
    node.parent()
        .is_some_and(|p| p.kind() == "extends_type_clause")
}

/// The member of the class `class` in which `node`, a `this`, is certainly an
/// instance of it: a method but the constructor, or a field if an arrow
/// function in its value holds `node`.
fn this_member<'t>(node: Node<'t>, src: &str, class: &str) -> Option<Node<'t>> {
    let mut from = node;
    let mut arrow = false;
    loop {
        let at = from.parent()?;
        let found = match at.kind() {
            "arrow_function" => {
                arrow = true;
                false
            }
            "method_definition" => {
                let name = node_field(at, "name", src)?.trim_matches(['\'', '"']);
                // `a(this: L)` says itself what `this` is.
                let parameters = node_field(at, "parameters", src)?;
                if !is_field(at, "body", from)
                    || name == "constructor"
                    || mentions(parameters, "this")
                {
                    return None;
                }
                true
            }
            "public_field_definition" => {
                if !arrow || !is_field(at, "value", from) {
                    return None;
                }
                true
            }
            "function_declaration"
            | "function_expression"
            | "generator_function_declaration"
            | "generator_function"
            | "class_static_block"
            | "class_body"
            | "class"
            | "class_declaration"
            | "abstract_class_declaration"
            | "module"
            | "internal_module"
            | "program" => return None,
            _ => false,
        };
        if found {
            // The parent of a method in an object literal is no class body.
            let of = at.parent().filter(|b| b.kind() == "class_body")?.parent()?;
            return (is_class(of)
                && node_field(of, "name", src) == Some(class)
                && !has_child(at, "static"))
            .then_some(at);
        }
        from = at;
    }
}

/// Whether `node`, spelled like the class, is the class: its import (the
/// specifier or, of a default import, the clause with id `import`), its
/// declaration at the top level when it is not imported, or a place that can
/// only use the name. Anything else, such as a type parameter, may give the
/// name another meaning.
fn is_class_use(node: Node, import: Option<usize>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match node.kind() {
        "shorthand_property_identifier" => true,
        "type_identifier" => match parent.kind() {
            "class_declaration" | "abstract_class_declaration" | "interface_declaration" => {
                let around = match parent.parent() {
                    Some(e) if e.kind() == "export_statement" => e.parent(),
                    around => around,
                };
                import.is_none()
                    && is_field(parent, "name", node)
                    && around.is_some_and(|p| p.kind() == "program")
            }
            "type_alias_declaration" => is_field(parent, "value", node),
            "type_annotation"
            | "type_arguments"
            | "array_type"
            | "union_type"
            | "intersection_type"
            | "parenthesized_type"
            | "readonly_type"
            | "optional_type"
            | "rest_type"
            | "tuple_type"
            | "generic_type"
            | "lookup_type"
            | "index_type_query"
            | "conditional_type"
            | "function_type"
            | "constraint"
            | "default_type"
            | "as_expression"
            | "satisfies_expression"
            | "implements_clause"
            | "extends_type_clause" => true,
            "type_predicate" => is_field(parent, "type", node),
            _ => false,
        },
        "identifier" => match parent.kind() {
            "import_specifier" => {
                import == Some(parent.id())
                    // `{ U as V }` of another module binds only `V`.
                    || (is_field(parent, "name", node)
                        && parent.child_by_field_name("alias").is_some())
            }
            "import_clause" => import == Some(parent.id()),
            // JavaScript's grammar names a class with an identifier.
            "class_declaration" => {
                let around = match parent.parent() {
                    Some(e) if e.kind() == "export_statement" => e.parent(),
                    around => around,
                };
                import.is_none()
                    && is_field(parent, "name", node)
                    && around.is_some_and(|p| p.kind() == "program")
            }
            "new_expression" => is_field(parent, "constructor", node),
            "member_expression" => is_field(parent, "object", node),
            "variable_declarator" | "pair" => is_field(parent, "value", node),
            "extends_clause"
            | "class_heritage"
            | "binary_expression"
            | "arguments"
            | "array"
            | "return_statement"
            | "ternary_expression"
            | "parenthesized_expression"
            | "export_specifier"
            | "export_statement"
            | "type_query" => true,
            _ => false,
        },
        _ => false,
    }
}

/// The type in the annotation that is `node`'s field `field`.
fn annotated<'t>(node: Node<'t>, field: &str) -> Option<Node<'t>> {
    node.child_by_field_name(field)
        .filter(|a| a.kind() == "type_annotation" && a.named_child_count() == 1)
        .and_then(|a| a.named_child(0))
}

/// One import that may be of the class.
struct Import<'a> {
    /// The id of the node that binds the name: the specifier, or the clause of
    /// `import K from`.
    id: usize,
    local: &'a str,
    source: &'a str,
    /// It imports the default export.
    default: bool,
}

/// An `import * as local`.
struct Namespace<'a> {
    /// The id of the name it declares.
    id: usize,
    local: &'a str,
    source: &'a str,
}

/// The parts of each import clause at the top level, with the clause and the
/// module it imports from.
fn import_parts<'t, 'a>(tree: &'t Tree, src: &'a str) -> Vec<(Node<'t>, Node<'t>, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" {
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
            if clause.kind() == "import_clause" {
                let mut c = clause.walk();
                out.extend(clause.named_children(&mut c).map(|p| (p, clause, source)));
            }
        }
    }
    out
}

/// Each `import { class }`, `import { class as local }`, `import local from`
/// and `import { default as local }`.
fn imports<'a>(tree: &Tree, src: &'a str, class: &str) -> Vec<Import<'a>> {
    let mut out = Vec::new();
    for (part, clause, source) in import_parts(tree, src) {
        if part.kind() == "identifier" {
            out.extend(src.get(part.byte_range()).map(|local| Import {
                id: clause.id(),
                local,
                source,
                default: true,
            }));
            continue;
        }
        let mut c = part.walk();
        for spec in part.named_children(&mut c) {
            if spec.kind() != "import_specifier" {
                continue;
            }
            let name = node_field(spec, "name", src);
            let default = name == Some("default");
            if !default && name != Some(class) {
                continue;
            }
            let local = node_field(spec, "alias", src).or(name);
            out.extend(local.map(|local| Import {
                id: spec.id(),
                local,
                source,
                default,
            }));
        }
    }
    out
}

/// Every namespace import.
fn namespaces<'a>(tree: &Tree, src: &'a str) -> Vec<Namespace<'a>> {
    let mut out = Vec::new();
    for (part, _, source) in import_parts(tree, src) {
        if part.kind() != "namespace_import" {
            continue;
        }
        let mut c = part.walk();
        let name = part
            .named_children(&mut c)
            .find(|n| n.kind() == "identifier");
        out.extend(name.and_then(|name| {
            Some(Namespace {
                id: name.id(),
                local: src.get(name.byte_range())?,
                source,
            })
        }));
    }
    out
}

/// Whether `node`, spelled like the namespace import whose name has the id
/// `import`, leaves that name its meaning: it is the import, the `a` of a type
/// or an access `a.x`, or the name of a property.
fn is_namespace_use(node: Node, import: usize) -> bool {
    if node.id() == import {
        return true;
    }
    if names_a_namespace(node) {
        return false;
    }
    match node.kind() {
        "property_identifier" => true,
        "identifier" => node.parent().is_some_and(|p| match p.kind() {
            "nested_type_identifier" => is_field(p, "module", node),
            "member_expression" => is_field(p, "object", node),
            _ => false,
        }),
        _ => false,
    }
}

/// Whether `node` is in the name of a `namespace N.a {}`, which declares both
/// `N` and, in it, `a`.
fn names_a_namespace(mut node: Node) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "nested_identifier" | "member_expression" => node = parent,
            kind => return matches!(kind, "internal_module" | "module"),
        }
    }
    false
}

/// Whether `node` is the `K` of a type `a.K`, with one of `namespaces` as `a`.
fn is_qualified(node: Node, src: &str, namespaces: &[Namespace]) -> bool {
    node.parent().is_some_and(|p| {
        p.kind() == "nested_type_identifier"
            && is_field(p, "name", node)
            && in_namespace(p, src, namespaces)
    })
}

/// Whether the type `a.K` that is `node` is of one of `namespaces`.
fn in_namespace(node: Node, src: &str, namespaces: &[Namespace]) -> bool {
    let module = node_field(node, "module", src);
    namespaces.iter().any(|n| module == Some(n.local))
}

/// The receiver that the parameter or declarator `node` declares, if it is a
/// plain name annotated with exactly the class: `local`, or `class` in one of
/// `namespaces`.
fn receiver<'a>(
    node: Node,
    src: &'a str,
    local: &str,
    namespaces: &[Namespace],
    class: &str,
) -> Option<Receiver<'a>> {
    let written = annotated(node, "type")?;
    let qualified = match written.kind() {
        "type_identifier" if src.get(written.byte_range()) == Some(local) => false,
        "nested_type_identifier"
            if node_field(written, "name", src) == Some(class)
                && in_namespace(written, src, namespaces) =>
        {
            true
        }
        _ => return None,
    };
    let (name, scope) = if node.kind() == "variable_declarator" {
        // Not `var`, which outlives its block.
        let declaration = node
            .parent()
            .filter(|d| d.kind() == "lexical_declaration")?;
        let around = match declaration.parent()? {
            e if e.kind() == "export_statement" => e.parent()?,
            around => around,
        };
        (
            node.child_by_field_name("name")?,
            Some(around).filter(|a| matches!(a.kind(), "statement_block" | "program"))?,
        )
    } else {
        let function = node.parent()?.parent().filter(|f| {
            matches!(
                f.kind(),
                "function_declaration"
                    | "function_expression"
                    | "generator_function_declaration"
                    | "generator_function"
                    | "arrow_function"
                    | "method_definition"
            )
        })?;
        (node.child_by_field_name("pattern")?, function)
    };
    (name.kind() == "identifier").then_some(())?;
    Some(Receiver {
        name: src.get(name.byte_range())?,
        declared: name.id(),
        qualified,
        scope: scope.byte_range(),
        known: true,
        narrowed: false,
        writes: Vec::new(),
    })
}

/// Whether `node`, spelled like a receiver, certainly only reads a variable:
/// it neither declares another one of that name nor assigns to it.
fn is_read(node: Node, src: &str) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true,
        // A type of that name is no variable, a class is.
        "type_identifier" => {
            return node
                .parent()
                .is_some_and(|p| !is_class(p) && p.kind() != "class");
        }
        "identifier" => {}
        _ => return false,
    }
    let (node, Some(parent)) = outermost(node) else {
        return false;
    };
    match parent.kind() {
        "member_expression" | "subscript_expression" => true,
        "variable_declarator" | "pair" => is_field(parent, "value", node),
        "assignment_expression" | "for_in_statement" => is_field(parent, "right", node),
        "arrow_function" => is_field(parent, "body", node),
        "unary_expression" => node_field(parent, "operator", src) != Some("delete"),
        "arguments"
        | "array"
        | "as_expression"
        | "await_expression"
        | "binary_expression"
        | "expression_statement"
        | "if_statement"
        | "jsx_expression"
        | "return_statement"
        | "satisfies_expression"
        | "spread_element"
        | "template_substitution"
        | "ternary_expression"
        | "type_query"
        | "while_statement" => true,
        _ => false,
    }
}

/// `node` with the parentheses and `!` around it, and the parent of that.
fn outermost(mut node: Node) -> (Node, Option<Node>) {
    loop {
        match node.parent() {
            Some(p) if matches!(p.kind(), "parenthesized_expression" | "non_null_expression") => {
                node = p;
            }
            parent => return (node, parent),
        }
    }
}

fn is_optional(node: Node) -> bool {
    has_child(node, "?.") || has_child(node, "optional_chain")
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == kind);
    found
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn fields_are_read_from_the_text() {
        for (text, want) in [
            ("n = 1;", Some(false)),
            ("n: number;", Some(false)),
            ("n?: number", Some(false)),
            ("n!: number;", Some(false)),
            ("n", Some(false)),
            ("public n = 1;", Some(false)),
            ("readonly = 1;", Some(false)),
            ("readonly;", Some(false)),
            ("n = 'readonly';", Some(false)),
            ("// readonly\n  n = 1;", Some(false)),
            ("readonly n = 1;", Some(true)),
            ("readonly /* a */ n?: number;", Some(true)),
            ("public override readonly n = 1;", Some(true)),
            ("declare readonly n: number;", Some(true)),
            ("readonly readonly = 1;", Some(true)),
            ("n() {}", None),
            ("n<T>() {}", None),
            ("get n() {}", None),
            ("set n(v) {}", None),
            ("async n() {}", None),
            ("*n() {}", None),
            ("static readonly n = 1;", None),
            ("private readonly n = 1;", None),
            ("protected n = 1;", None),
            ("abstract readonly n: number;", None),
            ("accessor n = 1;", None),
            ("@dec readonly n = 1;", None),
            ("readonly #n = 1;", None),
            ("readonly 'n' = 1;", None),
            ("readonly [n] = 1;", None),
            ("/* never closed", None),
            ("", None),
        ] {
            assert_eq!(field_parts(text).map(|(r, _)| r), want, "{text}");
        }
    }

    #[test]
    fn array_types_are_guessed_from_the_text() {
        for (text, want) in [
            ("a: number[];", Some(false)),
            ("a?: number[]", Some(false)),
            ("a: Array<number>;", Some(false)),
            ("a: /* readonly */ number[]", Some(false)),
            ("readonly a: number[];", Some(false)),
            ("a: (readonly number[])[];", Some(false)),
            ("a: readonly number[];", Some(true)),
            ("a!:readonly number[];", Some(true)),
            ("public readonly a: readonly number[] = [];", Some(true)),
            ("a: ReadonlyArray<number>;", Some(true)),
            ("a: ReadonlyArray<number[]>;", Some(true)),
            ("a: readonly [number];", None),
            ("a: ReadonlySet<number>;", None),
            ("a: number;", None),
            ("a = [];", None),
            ("a;", None),
            ("a: /* never closed", None),
        ] {
            let (_, rest) = field_parts(text).unwrap();
            assert_eq!(array_text(rest), want, "{text}");
        }
    }

    #[test]
    fn readonly_array_types_are_counted_in_the_text() {
        for (text, want) in [
            ("interface K { a: readonly number[] }", 1),
            ("interface K { a:\n readonly b[]; c: ReadonlyArray<d> }", 2),
            ("interface K { readonly n: number }", 0),
            ("constructor(public readonly a: number[]) {}", 0),
            ("readonly", 0),
            ("", 0),
        ] {
            assert_eq!(array_words(text), want, "{text}");
        }
    }

    /// The most source bytes parsed again at once while the check runs, and
    /// its findings.
    fn cost(files: &[FileVersions]) -> (usize, Vec<Finding>) {
        let files: Vec<_> = files
            .iter()
            .map(|f| analyze_file(f, false).unwrap())
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (peak, out)
    }

    #[test]
    fn no_tree_is_read_for_an_interface_or_this_without_a_new_readonly() {
        const INTERFACE: &str = "export interface K {\n  n: number;\n}\n";
        const WIDER: &str = "export interface K {\n  n: number | string;\n}\n";
        const READONLY: &str = "export interface K {\n  readonly n: number;\n}\n";
        const USER: &str =
            "import { K } from './k';\n\nexport function f(k: K) {\n  [k.n] = [2];\n}\n";
        for (after, want) in [(WIDER, 0), (READONLY, 1)] {
            let (peak, found) = cost(&[
                FileVersions {
                    path: "k.ts",
                    base: INTERFACE,
                    ours: after,
                    theirs: INTERFACE,
                    merged: after,
                },
                FileVersions {
                    path: "b.ts",
                    base: "",
                    ours: "",
                    theirs: USER,
                    merged: USER,
                },
            ]);
            assert_eq!(found.len(), want, "{after}");
            assert_eq!(peak, want * after.len().max(USER.len()), "{after}");
        }
        let class = |field: &str, write: &str| {
            format!(
                "export class K {{\n  {field};\n  a() {{\n    return 1;\n  }}\n\n  b() {{\n{write}  }}\n}}\n"
            )
        };
        let write = "    this.n = 5;\n";
        let (base, theirs) = (class("n = 0", ""), class("n = 0", write));
        for (field, want) in [("n = 1", 0), ("readonly n = 0", 1)] {
            let (ours, merged) = (class(field, ""), class(field, write));
            let (peak, found) = cost(&[FileVersions {
                path: "k.ts",
                base: &base,
                ours: &ours,
                theirs: &theirs,
                merged: &merged,
            }]);
            assert_eq!(found.len(), want, "{field}");
            assert_eq!(peak, want * merged.len(), "{field}");
        }
    }

    #[test]
    fn no_tree_is_read_unless_a_property_became_readonly() {
        const BEFORE: &str = "export class K {\n  n = 1;\n  constructor(public m: number) {}\n}\n";
        const VALUE: &str = "export class K {\n  n = 2;\n  constructor(public m: string) {}\n}\n";
        const FIELD: &str =
            "export class K {\n  readonly n = 1;\n  constructor(public m: number) {}\n}\n";
        const PARAMETER: &str =
            "export class K {\n  n = 1;\n  constructor(public readonly m: number) {}\n}\n";
        const USER: &str =
            "import { K } from './k';\n\nexport function f(k: K) {\n  k.n = 2;\n  k.m = 2;\n}\n";
        let k = |after: &'static str| FileVersions {
            path: "k.ts",
            base: BEFORE,
            ours: after,
            theirs: BEFORE,
            merged: after,
        };
        let b = |added: &'static str| FileVersions {
            path: "b.ts",
            base: "",
            ours: "",
            theirs: added,
            merged: added,
        };
        let (peak, found) = cost(&[k(VALUE), b(USER)]);
        assert_eq!((peak, found.len()), (0, 0), "no `readonly` added");
        for after in [FIELD, PARAMETER] {
            // Nor when the other side adds nothing that names the class.
            let (peak, found) = cost(&[k(after), b("export const g = 1;\n")]);
            assert_eq!((peak, found.len()), (0, 0), "no possible use");
            // The counter does see this check's trees, one at a time.
            let (peak, found) = cost(&[k(after), b(USER)]);
            assert_eq!(found.len(), 1);
            assert_eq!(peak, after.len().max(USER.len()));
        }
    }

    #[test]
    fn no_tree_is_read_for_a_delete_without_a_new_readonly() {
        const BEFORE: &str = "export interface K {\n  n?: number;\n}\n";
        const WIDER: &str = "export interface K {\n  n?: number | string;\n}\n";
        const READONLY: &str = "export interface K {\n  readonly n?: number;\n}\n";
        const USER: &str =
            "import { K } from './k';\n\nexport function f(k: K) {\n  delete k.n;\n}\n";
        for (after, want) in [(WIDER, 0), (READONLY, 1)] {
            let (peak, found) = cost(&[
                FileVersions {
                    path: "k.ts",
                    base: BEFORE,
                    ours: after,
                    theirs: BEFORE,
                    merged: after,
                },
                FileVersions {
                    path: "b.ts",
                    base: "",
                    ours: "",
                    theirs: USER,
                    merged: USER,
                },
            ]);
            assert_eq!(found.len(), want, "{after}");
            assert_eq!(peak, want * after.len().max(USER.len()), "{after}");
        }
    }

    #[test]
    fn no_tree_is_read_without_a_new_readonly_array() {
        const USER: &str =
            "import { K } from './k';\n\nexport function f(k: K) {\n  k.a.push(1);\n}\n";
        let split = |field: &str| format!("export interface K {{\n  {field};\n}}\n");
        let line = |field: &str| format!("export interface K {{ {field} }}\n");
        let class =
            |field: &str| format!("export class K {{\n  constructor(public {field}) {{}}\n}}\n");
        let shapes: [&dyn Fn(&str) -> String; 3] = [&split, &line, &class];
        for (shape, text) in shapes.into_iter().enumerate() {
            for (before, after, want) in [
                ("a: number[]", "a: string[]", 0),
                ("a: Array<number>", "a: Array<string>", 0),
                ("a: number[]", "a: readonly number[]", 1),
                ("a: number[]", "a: ReadonlyArray<number>", 1),
            ] {
                let (before, after) = (text(before), text(after));
                let k = FileVersions {
                    path: "k.ts",
                    base: &before,
                    ours: &after,
                    theirs: &before,
                    merged: &after,
                };
                let b = |added: &'static str| FileVersions {
                    path: "b.ts",
                    base: "",
                    ours: "",
                    theirs: added,
                    merged: added,
                };
                let (peak, found) = cost(&[k, b(USER)]);
                assert_eq!(found.len(), want, "{shape} {after}");
                assert_eq!(peak, want * after.len().max(USER.len()), "{after}");
                // Nor when the other side adds nothing that names the class.
                let (peak, found) = cost(&[k, b("export const g = 1;\n")]);
                assert_eq!((peak, found.len()), (0, 0), "{after}");
            }
        }
    }

    #[test]
    fn no_tree_is_read_for_an_interface_on_one_line_without_a_new_readonly() {
        const BEFORE: &str = "export interface K { n: number }\n";
        const WIDER: &str = "export interface K { n: number | string }\n";
        const READONLY: &str = "export interface K { readonly n: number }\n";
        const USER: &str = "import { K } from './k';\n\nexport function f(k: K) {\n  k.n = 2;\n}\n";
        // The other side may also add nothing that names the interface.
        const OTHER: &str = "export const g = 1;\n";
        for (after, added, want) in [(WIDER, USER, 0), (READONLY, USER, 1), (READONLY, OTHER, 0)] {
            let (peak, found) = cost(&[
                FileVersions {
                    path: "k.ts",
                    base: BEFORE,
                    ours: after,
                    theirs: BEFORE,
                    merged: after,
                },
                FileVersions {
                    path: "b.ts",
                    base: "",
                    ours: "",
                    theirs: added,
                    merged: added,
                },
            ]);
            assert_eq!(found.len(), want, "{after}{added}");
            assert_eq!(peak, want * after.len().max(added.len()), "{after}{added}");
        }
    }

    #[test]
    fn a_delete_is_told_from_a_name_that_starts_like_one() {
        for write in ["delete k.n", "delete(k.n)", "delete\n  k.n"] {
            assert!(is_delete(write), "{write}");
        }
        for write in ["deleted.n = 1", "delete$.n++", "k.n = 2", "[k.n] = [2]"] {
            assert!(!is_delete(write), "{write}");
        }
    }
}
