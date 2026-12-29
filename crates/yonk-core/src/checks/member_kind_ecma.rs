//! A use of a TypeScript class member that no longer fits because the other
//! side changed what kind of member it is (beads yonk-dxf04, yonk-1lp83.60,
//! yonk-1lp83.248, yonk-1lp83.296, yonk-1lp83.367): a property or a getter
//! became a method and the new code still computes with it (`u.size + 1`), or a
//! method became a getter and the new code still calls it (`u.size()`).
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The class is the only thing of its name in its file, and the member is
//!   declared once per version, without `static`, `private`, `protected`,
//!   `abstract`, `accessor` or a decorator.
//! - The written type of the getter, old or new, or the old property's type or
//!   value, can't be a function ([`is_plain`], [`plain_field`]).
//! - The receiver is a parameter or a `const` or `let` variable annotated with
//!   exactly the class, and nothing in its scope may rebind its name
//!   ([`is_read`]).
//! - For a call of a new getter, the receiver may also be:
//!   - `new K()` itself, or a `const k = new K()` without a type ([`is_new`]),
//!     under the same rules for the scope.
//!   - a `let k = new K()` without a type, if the class has no base class.
//!     Assigning to `k` anywhere in its scope rules it out ([`is_read`]).
//!   - a parameter or variable annotated with exactly `a.K`, after an
//!     `import * as a` of the class's file ([`is_space_class`]), if the class
//!     has no base class. The file may use the name `a` only for that import,
//!     as in `a.K` or `a.other` ([`is_space_use`]).
//!   - `this` in a method, the constructor or a field value of the class itself
//!     ([`own_member`]), directly or in arrow functions there. The class has no
//!     base class, and nothing in that member may narrow `this`
//!     ([`narrows_this`]).
//!   - `this` in the same places of a subclass ([`Target::is_subclass`]): a
//!     class at the top level of its file that extends exactly the class, is
//!     the only thing of its name there, and doesn't declare the member. The
//!     class has no base class, and its file has no `this is L` type.
//!   - a `k` imported by name through a relative path from the class's own
//!     file, which says `export const k = new K()`, without a type or with
//!     exactly `K` ([`exported_instances`]), in the merge and on the side that
//!     adds the call. The class need not be exported, but has no base class,
//!     and its file has no `this is L` type. For this receiver alone, the getter
//!     may also have no written type if all it does is return a literal
//!     ([`has_literal_getter`]).
//!
//!   A file that sets up mocks ([`has_mock`]) may have replaced the class, so
//!   there `new K()`, also as the value of a `k`, and subclasses don't count.
//!   An imported `k` doesn't count if any version of the file sets up mocks.
//! - The class's name means the class everywhere in the using file
//!   ([`is_class_use`]), which declares it or imports it by name through a
//!   relative path that fits no other file of the merge.
//! - A property use counts only where a function makes no sense
//!   ([`needs_value`]): `g(u.size)` or `return u.size` may want the method.
//!
//! Limits: `?.`, barrel files, default imports and path aliases are not
//! reported. Nor is a getter without a written type, but for an imported `k` as
//! above, and there not in a JavaScript file or beside a setter. Files the
//! merge did not change are not seen. Of namespace imports, these are missed:
//! `new a.K()`, `extends a.K`, a property read on a `k: a.K` after the member
//! became a method, and a file that uses the name `a` for anything else, such
//! as a parameter or `g(a)`. Of receivers without a written type, these are
//! missed: `var k = new K()`; an imported `k` that its file exports with
//! `export { k }`, as the default or with `let`, that another file than the
//! class's creates, or that is used through a namespace (`a.k.size()`); a
//! parameter, the result of a call, and a property read on `new K()` or such a
//! `k` after the member became a method. A `let k = new K()` and a `k: a.K` are
//! also missed when the class has a base class, or its file a `this is L` type.
//! Of `this`, these are missed: one read as a property after the member became
//! a method; one in a class with a base class other than a subclass as above,
//! so also in a subclass of a subclass; one in a class expression, a static
//! member, or a `function` or an object literal's method; and one in a member
//! that also compares `this` or passes it to a call, or in a file with a
//! `this is L` type. `super.size()` is missed too.
//!
//! The kind is [`FindingKind::ArityMismatch`], the one for a call that no
//! longer fits what it calls: the merge acts on a `BrokenReference` as if the
//! name were gone.
//!
//! Cost: candidates come from the entities alone. Only when a side did change a
//! member's kind, and the other side changed a file that names the class and
//! the member, is a syntax tree read, one at a time. After a method became a
//! getter, a file that names only the member also has the class's file read, if
//! that has a `const`; its own trees are read only if it names an exported `k`.

use super::keys_ecma::resolves_to;
use super::{
    count, mentions, node_field, plain_string, unwrapped, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, BASE, MERGED,
};
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for changed in changed_members(f, side) {
                let target = Target {
                    files,
                    opaque,
                    home,
                    changed,
                };
                target.check(side, out);
            }
        }
    }
}

/// What a class member is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Field,
    Method,
    Getter,
}

/// A member that one side made another kind of member.
#[derive(Clone, Copy)]
struct Changed<'f> {
    class: &'f str,
    member: &'f str,
    /// What it was: a field or a getter (it is a method now), or a method (it is
    /// a getter now).
    was: Kind,
    now: Kind,
}

/// The members of `f` whose kind `side` changed, judged by the entities only.
fn changed_members<'f>(f: &'f FileAnalysis, side: MergeSide) -> Vec<Changed<'f>> {
    let (x, y) = (side.version(), side.other().version());
    let mut out = Vec::new();
    if !uses_ts(f.lang)
        || f.src[x] == f.src[BASE]
        || f.src[y] == f.src[MERGED]
        || f.path.is_some_and(|p| p.contains(".d."))
    {
        return out;
    }
    // Of a repeated name any one does: `kind_in` wants exactly one.
    let members = |v: usize| -> HashMap<&'f str, &'f Entity> {
        f.entities[v]
            .iter()
            .filter(|e| e.kind == EntityKind::Method)
            .map(|e| (e.name.as_str(), e))
            .collect()
    };
    let base = members(BASE);
    // The other two versions are only listed once something changed.
    let mut others = None;
    for e in f.entities[x].iter() {
        if e.kind != EntityKind::Method {
            continue;
        }
        let Some((class, name)) = e.name.split_once('.') else {
            continue;
        };
        let member = name.strip_prefix("get ").unwrap_or(name);
        let now = if member == name {
            Kind::Method
        } else {
            Kind::Getter
        };
        if !is_identifier(class) || !is_identifier(member) {
            continue;
        }
        let was = match (kind_in(f, BASE, &base, class, member), now) {
            (Some(was @ (Kind::Field | Kind::Getter)), Kind::Method) => was,
            (Some(Kind::Method), Kind::Getter) => Kind::Method,
            _ => continue,
        };
        if f.src[x].get(e.span.clone()).and_then(kind_of) != Some(now) {
            continue;
        }
        let (after, calling, merged) =
            others.get_or_insert_with(|| (members(x), members(y), members(MERGED)));
        if kind_in(f, x, after, class, member) == Some(now)
            && kind_in(f, y, calling, class, member) == Some(was)
            && kind_in(f, MERGED, merged, class, member) == Some(now)
        {
            out.push(Changed {
                class,
                member,
                was,
                now,
            });
        }
    }
    out
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn is_identifier(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(is_ident_char)
}

/// The kind of `class.member` in version `v`, whose members are `members`;
/// `None` unless both are declared exactly once. Only a getter may have a
/// setter beside it.
fn kind_in(
    f: &FileAnalysis,
    v: usize,
    members: &HashMap<&str, &Entity>,
    class: &str,
    member: &str,
) -> Option<Kind> {
    let defs = &f.defs[v];
    let plain = format!("{class}.{member}");
    let getter = format!("{class}.get {member}");
    let setter = count(defs, &format!("{class}.set {member}"));
    let name = match (count(defs, &plain), count(defs, &getter), setter) {
        (1, 0, 0) => &plain,
        (0, 1, 0 | 1) => &getter,
        _ => return None,
    };
    if count(defs, class) != 1 {
        return None;
    }
    let kind = kind_of(f.src[v].get(members.get(name.as_str())?.span.clone())?)?;
    ((kind == Kind::Getter) == (*name == getter)).then_some(kind)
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

/// The kind of the class member whose source is `text`. `None` for a setter, a
/// member this check leaves alone (`static`, not public, decorated, ..), and
/// anything that can't be read.
fn kind_of(text: &str) -> Option<Kind> {
    let mut rest = skip_comments(text)?;
    let mut getter = false;
    loop {
        if let Some(generator) = rest.strip_prefix('*') {
            rest = skip_comments(generator)?;
        }
        let end = rest.find(|c| !is_ident_char(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        if word.is_empty() {
            return None;
        }
        let after = skip_comments(after)?;
        // A modifier only if a name follows: `get = 1` and `async()` are names.
        if after.starts_with(|c| is_ident_char(c) || matches!(c, '*' | '[' | '\'' | '"' | '#')) {
            match word {
                "public" | "override" | "readonly" | "async" | "declare" => {}
                "get" => getter = true,
                _ => return None,
            }
            rest = after;
            continue;
        }
        let after = skip_comments(after.strip_prefix(['?', '!']).unwrap_or(after))?;
        return match after.chars().next() {
            Some('(') if getter => Some(Kind::Getter),
            _ if getter => None,
            Some('(' | '<') => Some(Kind::Method),
            Some(':' | '=' | ';') | None => Some(Kind::Field),
            _ => None,
        };
    }
}

/// The changed member `changed` of a class that `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    /// The merged text of each file that can't be read.
    opaque: &'f [&'f str],
    home: usize,
    changed: Changed<'f>,
}

/// What one version of a file does with the member.
#[derive(Default)]
struct Uses<'a> {
    /// The receiver of each use that doesn't fit the member's new kind.
    broken: Vec<Cow<'a, str>>,
    /// Every access to a member of that name, on anything.
    all: usize,
}

/// A variable or parameter that holds an instance of the class.
struct Receiver<'a> {
    name: &'a str,
    /// The id of the node that declares it.
    declared: usize,
    scope: Range<usize>,
    /// Its type is written `a.K`, through a namespace import.
    by_space: bool,
    /// Nothing in its scope may rebind the name.
    known: bool,
    /// It is an instance that the class's file exports.
    imported: bool,
    broken: usize,
}

/// What the home file's trees say about the class.
struct Home<'a> {
    /// The merged file exports the class by name.
    exported: bool,
    /// `this` in a subclass is sure to have the class's members: the class has
    /// no base class and the file no `this is L` type. A `let k = new K()`, a
    /// `k: a.K` and an imported `k` count only then, too.
    plain_base: bool,
    /// The member's type is written, or plain from a field's value. If not, only
    /// calls on `instances` count.
    typed: bool,
    /// The names of the [`exported_instances`] that count.
    instances: Vec<&'a str>,
}

impl<'a> Target<'_, 'a> {
    fn check(&self, side: MergeSide, out: &mut Vec<Finding>) {
        let Changed { class, member, .. } = self.changed;
        let (x, y) = (side.version(), side.other().version());
        // A file that uses an exported `k` need not name the class.
        let may_export = self.changed.now == Kind::Getter
            && self
                .files
                .get(self.home)
                .is_some_and(|f| mentions(f.src[MERGED], "const"));
        let users: Vec<usize> = (0..self.files.len())
            .filter(|&i| {
                let f = &self.files[i];
                uses_ts(f.lang)
                    && f.src[y] != f.src[BASE]
                    && f.src[MERGED] != f.src[x]
                    && mentions(f.src[MERGED], member)
                    && ((may_export && i != self.home) || mentions(f.src[MERGED], class))
            })
            .collect();
        if users.is_empty() || self.may_be_elsewhere(class) {
            return;
        }
        let Some(home) = self.confirm(x, y) else {
            return;
        };
        for i in users {
            let text = self.files[i].src[MERGED];
            let has_instance = home.instances.iter().any(|k| mentions(text, k));
            if !has_instance && !mentions(text, class) {
                continue;
            }
            let only_instances = !(home.typed && (i == self.home || home.exported));
            if only_instances && (i == self.home || !has_instance) {
                continue;
            }
            if let Some((receiver, n)) = self.added(i, x, y, &home, only_instances) {
                out.push(self.finding(self.files[i].path, side, &receiver, n));
            }
        }
    }

    /// Whether a file that can't be read, or one that adds to other modules, may
    /// say more about the class `name`.
    fn may_be_elsewhere(&self, name: &str) -> bool {
        self.opaque.iter().any(|text| mentions(text, name))
            || self.files.iter().any(|f| {
                let text = f.src[MERGED];
                (text.contains("declare module") || text.contains("declare global"))
                    && mentions(text, name)
            })
    }

    fn finding(&self, path: Option<&str>, side: MergeSide, receiver: &str, n: usize) -> Finding {
        let Changed {
            class, member, now, ..
        } = self.changed;
        let (kind, added) = match (now, n) {
            (Kind::Getter, 1) => ("getter", format!("a call `{receiver}.{member}()`")),
            (Kind::Getter, _) => (
                "getter",
                format!("{n} calls of it, such as `{receiver}.{member}()`"),
            ),
            (_, 1) => (
                "method",
                format!("a use of it as a property, `{receiver}.{member}`"),
            ),
            _ => (
                "method",
                format!("{n} uses of it as a property, such as `{receiver}.{member}`"),
            ),
        };
        Finding {
            path: path.map(str::to_string),
            kind: FindingKind::ArityMismatch,
            symbol: format!("{class}.{member}"),
            side: Some(side),
            message: format!(
                "{} made `{class}.{member}` a {kind}, but {} added {added}",
                side.name(),
                side.other().name(),
            ),
        }
    }

    /// Check the class and the member's type in the home file's trees: `None`
    /// if in doubt.
    fn confirm(&self, x: usize, y: usize) -> Option<Home<'a>> {
        let Changed {
            class,
            member,
            was,
            now,
        } = self.changed;
        let getter = was == Kind::Getter || now == Kind::Getter;
        let f = self.files.get(self.home)?;
        if !(0..4).all(|v| f.tree_ok(v)) {
            return None;
        }
        let mut home = Home {
            exported: false,
            plain_base: false,
            typed: true,
            instances: Vec::new(),
        };
        for v in [BASE, x, y, MERGED] {
            let tree = &*f.tree(v)?;
            let src: &'a str = f.src[v];
            let (node, by_name) = top_level_class(tree, src, class)?;
            // The last one is the merged file.
            home.exported = by_name;
            // Its type counts where the member is no method.
            let typed = (now == Kind::Getter) == (v == x || v == MERGED);
            if typed && !has_plain_member(node, src, member, getter) {
                let literal = now == Kind::Getter
                    && f.lang != Language::JavaScript
                    && has_literal_getter(node, src, member);
                if !literal {
                    return None;
                }
                home.typed = false;
            }
            if now != Kind::Getter {
                continue;
            }
            if v == y {
                home.instances = exported_instances(tree, src, class);
            } else if v == MERGED {
                home.plain_base = !has_base(node);
                if home.plain_base {
                    walk(tree, |n| home.plain_base &= !is_this_guard(n));
                }
                if home.plain_base && !home.instances.is_empty() {
                    let merged = exported_instances(tree, src, class);
                    home.instances.retain(|k| merged.contains(k));
                } else {
                    home.instances.clear();
                }
            }
        }
        Some(home)
    }

    /// How many broken uses version `y` added to file `i` that the merge has
    /// and version `x` has not, and the receiver of one. `None` if none or
    /// unknown.
    fn added(
        &self,
        i: usize,
        x: usize,
        y: usize,
        home: &Home<'a>,
        only_instances: bool,
    ) -> Option<(Cow<'a, str>, usize)> {
        let uses = |v| self.uses(i, v, home, only_instances);
        let merged = uses(MERGED).filter(|u| !u.broken.is_empty())?;
        let after = uses(x)?;
        let more = merged.broken.len().checked_sub(after.broken.len())?;
        // An annotation added to an old use doesn't make the use new.
        if more == 0 || merged.all <= after.all {
            return None;
        }
        let (base, calling) = (uses(BASE)?, uses(y)?);
        let added = calling.broken.len().checked_sub(base.broken.len())?;
        if added == 0 || calling.all <= base.all {
            return None;
        }
        let mut old = after.broken;
        let receiver =
            merged
                .broken
                .into_iter()
                .find(|name| match old.iter().position(|o| o == name) {
                    Some(at) => {
                        old.swap_remove(at);
                        false
                    }
                    None => true,
                })?;
        Some((receiver, more.min(added)))
    }

    /// The uses in version `v` of file `i`; `None` if it can't be judged.
    /// With `only_instances`, only calls on an imported one of
    /// `home.instances` can be broken.
    fn uses(&self, i: usize, v: usize, home: &Home<'a>, only_instances: bool) -> Option<Uses<'a>> {
        let plain_base = home.plain_base;
        let Changed { class, member, .. } = self.changed;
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
        // The same of the one `import * as a` of its file, where that counts.
        let getter = self.changed.now == Kind::Getter;
        let mut space = None;
        let (local, import) = if i == self.home {
            (class, None)
        } else {
            let (named, spaces) = imports(tree, src, class);
            if getter && plain_base {
                let mut spaces = spaces
                    .into_iter()
                    .filter(|(_, _, source)| self.is_home(f.path, source));
                space = match (spaces.next(), spaces.next()) {
                    (Some((id, name, _)), None) => Some((id, name)),
                    _ => None,
                };
            }
            let mut named = named
                .into_iter()
                .filter(|(_, _, source)| self.is_home(f.path, source));
            match (named.next(), named.next()) {
                (Some((id, local, _)), None) => (local, Some(id)),
                (None, _) => (class, None),
                _ => return None,
            }
        };
        let space_name = space.map(|(_, name)| name);
        // Whether `new K()` and what extends the class are sure to be of it.
        let real = getter && !has_mock(src);
        let mut all = 0;
        let mut known = true;
        // Whether the namespace's name means that import everywhere.
        let mut space_known = true;
        let mut receivers: Vec<Receiver<'a>> = Vec::new();
        // The class member around each broken use on `this`, and those members
        // in which `this` may be narrowed to another type.
        let mut own: Vec<usize> = Vec::new();
        let mut narrowed: Vec<usize> = Vec::new();
        let mut guarded = false;
        // Mocks in any version: without them there, an old use could look new.
        if i != self.home && !home.instances.is_empty() && !f.src.iter().any(|text| has_mock(text))
        {
            let of_home = |source: &str| self.is_home(f.path, source);
            receivers = imported_instances(tree, src, &home.instances, of_home);
        }
        // The `new K()` of each broken use right on it.
        let mut created: Vec<Cow<'a, str>> = Vec::new();
        walk(tree, |node| match node.kind() {
            "this" if getter && !only_instances => {
                // `isL(): this is L` narrows at any call of it.
                guarded |= is_this_guard(node);
                let broken = self.is_broken(node, src);
                if broken || narrows_this(node, src) {
                    let of = if broken { &mut own } else { &mut narrowed };
                    let member = own_member(node, src).filter(|(_, c)| {
                        let itself = i == self.home
                            && node_field(*c, "name", src) == Some(class)
                            && !has_base(*c);
                        itself || (real && plain_base && self.is_subclass(*c, f, v, local))
                    });
                    of.extend(member.map(|(id, _)| id));
                }
            }
            "new_expression" if real && !only_instances => {
                if is_new_of(node, src, local) && self.is_broken(outermost(node).0, src) {
                    let empty = node
                        .child_by_field_name("arguments")
                        .map_or(0, |a| a.named_child_count())
                        == 0;
                    let arguments = if empty { "" } else { ".." };
                    created.push(Cow::Owned(format!("new {local}({arguments})")));
                }
            }
            "member_expression" => {
                all += usize::from(node_field(node, "property", src) == Some(member));
            }
            "required_parameter" | "optional_parameter" | "variable_declarator"
                if !only_instances =>
            {
                receivers.extend(receiver(
                    node,
                    src,
                    |t| is_space_class(t, src, space_name, class),
                    local,
                    real,
                    plain_base,
                ));
            }
            "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
                if known =>
            {
                let name = src.get(node.byte_range());
                if name == Some(local) {
                    let in_space = node
                        .parent()
                        .is_some_and(|p| is_space_class(p, src, space_name, class));
                    known = in_space
                        || match import {
                            // Without an import any mention is of something unknown.
                            None if i != self.home => false,
                            _ => is_class_use(node, import),
                        };
                }
                if let Some((id, space)) = space {
                    if name == Some(space) {
                        space_known &= is_space_use(node, id);
                    }
                }
            }
            _ => {}
        });
        // Without those receivers an old use could look new, so not even the
        // others are counted.
        if !known || (!space_known && receivers.iter().any(|r| r.by_space)) {
            return None;
        }
        let mut broken = if receivers.is_empty() {
            Vec::new()
        } else {
            self.broken(tree, src, receivers)?
        };
        if !guarded {
            own.retain(|member| !narrowed.contains(member));
            broken.extend(own.iter().map(|_| Cow::Borrowed("this")));
        }
        broken.append(&mut created);
        Some(Uses { broken, all })
    }

    /// Whether `class`, in version `v` of `f`, certainly is a direct subclass of
    /// the class, called `local` there, and has the member only from it.
    fn is_subclass(&self, class: Node, f: &FileAnalysis, v: usize, local: &str) -> bool {
        let src = f.src[v];
        let around = match class.parent() {
            Some(e) if e.kind() == "export_statement" => e.parent(),
            around => around,
        };
        // An interface of the same name could declare the member.
        around.is_some_and(|p| p.kind() == "program")
            && base_name(class, src) == Some(local)
            && !may_declare(class, src, self.changed.member)
            && node_field(class, "name", src)
                .is_some_and(|name| count(&f.defs[v], name) == 1 && !self.may_be_elsewhere(name))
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

    /// The receiver of each broken use of the member on one of `receivers`.
    /// `None` if the name of an imported one may be rebound: an old use of it
    /// could look new.
    fn broken(
        &self,
        tree: &Tree,
        src: &'a str,
        mut receivers: Vec<Receiver<'a>>,
    ) -> Option<Vec<Cow<'a, str>>> {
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
            let mut read = None;
            let mut innermost = true;
            for &r in active.iter().rev() {
                let Some(r) = receivers.get_mut(r).filter(|r| r.name == name) else {
                    continue;
                };
                if r.declared != node.id() {
                    r.known &= *read.get_or_insert_with(|| is_read(node, src));
                    if innermost && self.is_broken(node, src) {
                        r.broken += 1;
                    }
                }
                innermost = false;
            }
        });
        if receivers.iter().any(|r| r.imported && !r.known) {
            return None;
        }
        let broken = receivers
            .iter()
            .filter(|r| r.known)
            .flat_map(|r| std::iter::repeat(Cow::Borrowed(r.name)).take(r.broken))
            .collect();
        Some(broken)
    }

    /// Whether `node`, a receiver, is the `u` of a use of the member that
    /// doesn't fit its new kind.
    fn is_broken(&self, node: Node, src: &str) -> bool {
        let Some(access) = node.parent().filter(|p| {
            p.kind() == "member_expression"
                && is_field(*p, "object", node)
                && node_field(*p, "property", src) == Some(self.changed.member)
                && !is_optional(*p)
        }) else {
            return false;
        };
        let (value, Some(parent)) = outermost(access) else {
            return false;
        };
        if self.changed.now == Kind::Getter {
            parent.kind() == "call_expression"
                && is_field(parent, "function", value)
                && !is_optional(parent)
                && parent
                    .child_by_field_name("arguments")
                    .is_some_and(|a| a.kind() == "arguments")
        } else {
            needs_value(value, parent, src)
        }
    }
}

/// The class declaration `name` at the top level of a file, and whether it is
/// exported by that name. `None` unless every mention of the name in the file
/// is of that class.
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
        let class =
            declaration.filter(|d| is_class(*d) && node_field(*d, "name", src) == Some(name));
        if let Some(class) = class {
            if found.replace((class, exported)).is_some() {
                return None;
            }
        }
    }
    let found = found?;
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
            known = is_class_use(node, None);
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

/// Whether `node`, spelled like the class, is the class: its import (the
/// specifier with id `import`), its declaration at the top level when it is not
/// imported, or a place that can only use the name. Anything else, such as a
/// type parameter, may give the name another meaning.
fn is_class_use(node: Node, import: Option<usize>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match node.kind() {
        "shorthand_property_identifier" => true,
        "type_identifier" => match parent.kind() {
            "class_declaration" | "abstract_class_declaration" => {
                let around = match parent.parent() {
                    Some(e) if e.kind() == "export_statement" => e.parent(),
                    around => around,
                };
                import.is_none() && around.is_some_and(|p| p.kind() == "program")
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

/// Whether `class` has a member `name` (the getter, with `getter`) that can't
/// hold a function.
fn has_plain_member(class: Node, src: &str, name: &str, getter: bool) -> bool {
    let Some(body) = class.child_by_field_name("body") else {
        return false;
    };
    let mut c = body.walk();
    let found = body.named_children(&mut c).any(|m| match m.kind() {
        "method_definition" => {
            getter
                && node_field(m, "name", src) == Some(name)
                && has_child(m, "get")
                && annotated(m, "return_type").is_some_and(|t| is_plain(t, src))
        }
        "public_field_definition" => {
            !getter && node_field(m, "name", src) == Some(name) && plain_field(m, src)
        }
        "field_definition" => {
            !getter && node_field(m, "property", src) == Some(name) && plain_field(m, src)
        }
        _ => false,
    });
    found
}

/// Whether `class` has a getter `name` without a written type that only returns
/// a literal, so its type is a primitive. The type of a setter beside it could
/// be the getter's instead.
fn has_literal_getter(class: Node, src: &str, name: &str) -> bool {
    let Some(body) = class.child_by_field_name("body") else {
        return false;
    };
    let mut literal = false;
    let mut c = body.walk();
    for m in body.named_children(&mut c) {
        if m.kind() != "method_definition" {
            continue;
        }
        let Some(named) = m.child_by_field_name("name") else {
            return false;
        };
        if has_child(m, "set") {
            // `set 'size'(v)` and `set [size](v)` may be of that name too.
            let other = matches!(
                named.kind(),
                "property_identifier" | "private_property_identifier"
            ) && src.get(named.byte_range()) != Some(name);
            if !other {
                return false;
            }
        } else if has_child(m, "get") && src.get(named.byte_range()) == Some(name) {
            literal = m.child_by_field_name("return_type").is_none()
                && m.child_by_field_name("body")
                    .and_then(only_child)
                    .filter(|s| s.kind() == "return_statement")
                    .and_then(only_child)
                    .is_some_and(is_literal);
        }
    }
    literal
}

/// The one named child of `node` that is no comment, if there is just one.
fn only_child(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let mut children = node
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment");
    let only = children.next()?;
    children.next().is_none().then_some(only)
}

fn is_literal(node: Node) -> bool {
    matches!(
        node.kind(),
        "number" | "string" | "template_string" | "true" | "false"
    )
}

/// The name of each `export const k = new class(..)` at the top level, without
/// a type or with exactly `class`.
fn exported_instances<'a>(tree: &Tree, src: &'a str, class: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let Some(declaration) = Some(statement)
            .filter(|s| s.kind() == "export_statement")
            .and_then(|s| s.child_by_field_name("declaration"))
            .filter(|d| {
                d.kind() == "lexical_declaration" && node_field(*d, "kind", src) == Some("const")
            })
        else {
            continue;
        };
        let mut c = declaration.walk();
        for d in declaration.named_children(&mut c) {
            let of_class = d.child_by_field_name("type").is_none()
                || annotated(d, "type").is_some_and(|t| {
                    t.kind() == "type_identifier" && src.get(t.byte_range()) == Some(class)
                });
            let created = d
                .child_by_field_name("value")
                .is_some_and(|v| is_new_of(v, src, class));
            if of_class && created {
                let name = d
                    .child_by_field_name("name")
                    .filter(|n| n.kind() == "identifier");
                out.extend(name.and_then(|n| src.get(n.byte_range())));
            }
        }
    }
    out
}

/// Whether the type or else the value of field `node` is a plain one.
fn plain_field(node: Node, src: &str) -> bool {
    if node.child_by_field_name("type").is_some() {
        return annotated(node, "type").is_some_and(|t| is_plain(t, src));
    }
    node.child_by_field_name("value").is_some_and(is_literal)
}

/// The type in the annotation that is `node`'s field `field`.
fn annotated<'t>(node: Node<'t>, field: &str) -> Option<Node<'t>> {
    node.child_by_field_name(field)
        .filter(|a| a.kind() == "type_annotation" && a.named_child_count() == 1)
        .and_then(|a| a.named_child(0))
}

/// Whether type `node` is made of primitives, literals and arrays only.
fn is_plain(node: Node, src: &str) -> bool {
    let mut left = vec![node];
    while let Some(node) = left.pop() {
        match node.kind() {
            "predefined_type" => {
                if !matches!(
                    src.get(node.byte_range()),
                    Some("string" | "number" | "boolean" | "symbol" | "void")
                ) {
                    return false;
                }
            }
            "literal_type" | "array_type" | "tuple_type" => {}
            "union_type" | "parenthesized_type" => {
                let mut c = node.walk();
                left.extend(node.named_children(&mut c));
            }
            _ => return false,
        }
    }
    true
}

/// Whether `node`, a type, is `space.class`, where `space` is what the file
/// calls the namespace import of the class's file.
fn is_space_class(node: Node, src: &str, space: Option<&str>, class: &str) -> bool {
    space.is_some()
        && node.kind() == "nested_type_identifier"
        && node_field(node, "name", src) == Some(class)
        && node
            .child_by_field_name("module")
            .is_some_and(|m| m.kind() == "identifier" && src.get(m.byte_range()) == space)
}

/// Whether `node`, spelled like a namespace import, certainly is that import:
/// its own name, with the id `import`, or the `a` of a type or value `a.b`.
/// Anything else may give the name another meaning or pass the namespace on.
fn is_space_use(node: Node, import: usize) -> bool {
    node.kind() == "identifier"
        && (node.id() == import
            || node.parent().is_some_and(|p| match p.kind() {
                "nested_type_identifier" => is_field(p, "module", node),
                "member_expression" => is_field(p, "object", node),
                _ => false,
            }))
}

/// The id of the node that imports something, its local name and the module.
type Import<'a> = (usize, &'a str, &'a str);

/// Each `import { class }` or `import { class as local }`, with the specifier's
/// id, and each `import * as local`, with the id of the name.
fn imports<'a>(tree: &Tree, src: &'a str, class: &str) -> (Vec<Import<'a>>, Vec<Import<'a>>) {
    let mut out = Vec::new();
    let mut spaces = Vec::new();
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
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                if named.kind() == "namespace_import" {
                    let name = named
                        .named_children(&mut c)
                        .find(|n| n.kind() == "identifier");
                    spaces.extend(
                        name.and_then(|n| Some((n.id(), src.get(n.byte_range())?, source))),
                    );
                    continue;
                }
                for spec in named.named_children(&mut c) {
                    if spec.kind() != "import_specifier"
                        || node_field(spec, "name", src) != Some(class)
                    {
                        continue;
                    }
                    let local =
                        node_field(spec, "alias", src).or_else(|| node_field(spec, "name", src));
                    out.extend(local.map(|l| (spec.id(), l, source)));
                }
            }
        }
    }
    (out, spaces)
}

/// A receiver for each of `instances` that the file imports by name, as a value,
/// from a module that is `of_home`. Its scope is the whole file.
fn imported_instances<'a>(
    tree: &Tree,
    src: &'a str,
    instances: &[&str],
    of_home: impl Fn(&str) -> bool,
) -> Vec<Receiver<'a>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" || has_child(statement, "type") {
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src));
        if !source.is_some_and(&of_home) {
            continue;
        }
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                for spec in named.named_children(&mut c) {
                    if spec.kind() != "import_specifier"
                        || has_child(spec, "type")
                        || !node_field(spec, "name", src).is_some_and(|n| instances.contains(&n))
                    {
                        continue;
                    }
                    let local = spec
                        .child_by_field_name("alias")
                        .or_else(|| spec.child_by_field_name("name"));
                    out.extend(local.and_then(|local| {
                        Some(Receiver {
                            name: src.get(local.byte_range())?,
                            declared: local.id(),
                            scope: root.byte_range(),
                            by_space: false,
                            known: true,
                            imported: true,
                            broken: 0,
                        })
                    }));
                }
            }
        }
    }
    out
}

/// The receiver that the parameter or declarator `node` declares, if it is a
/// plain name annotated with exactly `class` or a type that is `in_space`, or,
/// with `own`, a `const` (or `let`, with `with_let`) that is a `new class(..)`.
fn receiver<'a>(
    node: Node,
    src: &'a str,
    in_space: impl Fn(Node) -> bool,
    class: &str,
    own: bool,
    with_let: bool,
) -> Option<Receiver<'a>> {
    let annotation = annotated(node, "type");
    let by_space = annotation.is_some_and(in_space);
    let is_typed = by_space
        || annotation.is_some_and(|t| {
            t.kind() == "type_identifier" && src.get(t.byte_range()) == Some(class)
        });
    if !is_typed && !(own && is_new(node, src, class, with_let)) {
        return None;
    }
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
        scope: scope.byte_range(),
        by_space,
        known: true,
        imported: false,
        broken: 0,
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

/// Whether `node` is the `k = new class(..)` of a `const`, or of a `let` with
/// `with_let`, without a type.
fn is_new(node: Node, src: &str, class: &str, with_let: bool) -> bool {
    node.kind() == "variable_declarator"
        && node.child_by_field_name("type").is_none()
        && node.parent().is_some_and(|d| {
            d.kind() == "lexical_declaration"
                && match node_field(d, "kind", src) {
                    Some("const") => true,
                    Some("let") => with_let,
                    _ => false,
                }
        })
        && node
            .child_by_field_name("value")
            .is_some_and(|v| is_new_of(v, src, class))
}

/// Whether `node` is a `new class(..)`.
fn is_new_of(node: Node, src: &str, class: &str) -> bool {
    node.kind() == "new_expression"
        && node
            .child_by_field_name("constructor")
            .is_some_and(|c| c.kind() == "identifier" && src.get(c.byte_range()) == Some(class))
}

/// Whether the file's text may replace the modules it imports, as test
/// runners' `mock` functions do.
fn has_mock(src: &str) -> bool {
    [".mock", ".doMock", "mockModule", "mock.module"]
        .iter()
        .any(|m| src.contains(m))
}

/// Whether `node` is the `this` of a type `this is L`.
fn is_this_guard(node: Node) -> bool {
    node.kind() == "this" && node.parent().is_some_and(|p| p.kind() == "type_predicate")
}

/// What `class` extends: the parts of its heritage but `implements` and
/// comments. JavaScript's grammar has no node for the clause.
fn bases(class: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut c = class.walk();
    for heritage in class.named_children(&mut c) {
        if heritage.kind() == "class_heritage" {
            let mut c = heritage.walk();
            out.extend(
                heritage
                    .named_children(&mut c)
                    .filter(|n| !matches!(n.kind(), "implements_clause" | "comment")),
            );
        }
    }
    out
}

fn has_base(class: Node) -> bool {
    !bases(class).is_empty()
}

/// The name of the one class that `class` extends, if it is a plain name.
fn base_name<'a>(class: Node, src: &'a str) -> Option<&'a str> {
    let bases = bases(class);
    let [base] = bases.as_slice() else {
        return None;
    };
    let value = if base.kind() == "extends_clause" {
        let mut c = base.walk();
        let mut values = base.children_by_field_name("value", &mut c);
        let value = values.next()?;
        if values.next().is_some() {
            return None;
        }
        value
    } else {
        *base
    };
    (value.kind() == "identifier").then_some(())?;
    src.get(value.byte_range())
}

/// Whether `class` may declare a member `name` itself, of any kind: also as
/// `'name'`, `[name]` with any computed name, or `constructor(public name)`.
fn may_declare(class: Node, src: &str, name: &str) -> bool {
    let Some(body) = class.child_by_field_name("body") else {
        return true;
    };
    let mut c = body.walk();
    let found = body.named_children(&mut c).any(|m| {
        let named = m
            .child_by_field_name("name")
            .or_else(|| m.child_by_field_name("property"));
        let same = named.is_some_and(|n| match n.kind() {
            "computed_property_name" => true,
            // One with an escape may spell any name.
            "string" => plain_string(n, src).map_or(true, |s| s == name),
            _ => src.get(n.byte_range()) == Some(name),
        });
        same || m
            .child_by_field_name("parameters")
            .is_some_and(|p| has_parameter_property(p, src, name))
    });
    found
}

/// Whether one of `parameters` also declares the member `name`.
fn has_parameter_property(parameters: Node, src: &str, name: &str) -> bool {
    let mut c = parameters.walk();
    let found = parameters.named_children(&mut c).any(|p| {
        node_field(p, "pattern", src) == Some(name)
            && ["accessibility_modifier", "override_modifier", "readonly"]
                .iter()
                .any(|m| has_child(p, m))
    });
    found
}

/// The id of the class member in which `node`, a `this`, is certainly an
/// instance of the class declared around it, and that class.
fn own_member<'t>(node: Node<'t>, src: &str) -> Option<(usize, Node<'t>)> {
    let mut from = node;
    let member = loop {
        let at = from.parent()?;
        match at.kind() {
            "method_definition" => {
                // `a(this: L)` says itself what `this` is.
                let parameters = node_field(at, "parameters", src)?;
                if !is_field(at, "body", from) || mentions(parameters, "this") {
                    return None;
                }
                break at;
            }
            // JavaScript's grammar has the second one.
            "public_field_definition" | "field_definition" => {
                if !is_field(at, "value", from) {
                    return None;
                }
                break at;
            }
            "function_declaration"
            | "function_expression"
            | "generator_function_declaration"
            | "generator_function"
            | "class_static_block"
            | "class_body" => return None,
            _ => from = at,
        }
    };
    // The parent of a method in an object literal is no class body.
    let body = member.parent().filter(|b| b.kind() == "class_body")?;
    let of = body.parent().filter(|c| is_class(*c))?;
    // JavaScript's grammar has one token for a `static get` before a line break.
    let is_static = has_child(member, "static") || has_child(member, "static get");
    (!is_static && !follows_modifier(member, src)).then_some((member.id(), of))
}

/// Whether the class member `member` comes right after a field that is really
/// its modifiers: TypeScript's grammar ends `static get` at a line break.
fn follows_modifier(member: Node, src: &str) -> bool {
    let mut before = member.prev_sibling();
    while let Some(comment) = before.filter(|b| b.kind() == "comment") {
        before = comment.prev_sibling();
    }
    // A `;` would come between them.
    before
        .filter(|b| b.kind() == "public_field_definition")
        .and_then(|b| src.get(b.byte_range())?.split_whitespace().next_back())
        .is_some_and(|word| matches!(word, "static" | "get" | "set"))
}

/// Whether the place of `node`, a `this`, may give `this` a narrower type
/// elsewhere: a comparison, or a call that may be of a type guard.
fn narrows_this(node: Node, src: &str) -> bool {
    let (_, Some(parent)) = outermost(node) else {
        return false;
    };
    match parent.kind() {
        // `this['constructor']` narrows like `this.constructor`.
        "arguments" | "switch_statement" | "subscript_expression" => true,
        "binary_expression" => matches!(
            node_field(parent, "operator", src),
            Some("instanceof" | "==" | "===" | "!=" | "!==")
        ),
        "member_expression" => node_field(parent, "property", src) == Some("constructor"),
        _ => false,
    }
}

/// Whether `value`, directly in `parent`, is used in a way that makes no sense
/// for a function.
fn needs_value(value: Node, parent: Node, src: &str) -> bool {
    match parent.kind() {
        "binary_expression" => match node_field(parent, "operator", src) {
            Some("+" | "-" | "*" | "/" | "%" | "**" | "<" | ">" | "<=" | ">=") => true,
            Some("===" | "!==" | "==" | "!=") => {
                let other = if is_field(parent, "left", value) {
                    "right"
                } else {
                    "left"
                };
                parent
                    .child_by_field_name(other)
                    .is_some_and(|o| matches!(unwrapped(o).kind(), "string" | "number"))
            }
            _ => false,
        },
        // A tag gets the value itself.
        "template_substitution" => parent
            .parent()
            .and_then(|template| template.parent())
            .is_some_and(|p| p.kind() != "call_expression"),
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
    fn kinds_are_read_from_the_text() {
        use Kind::{Field, Getter, Method};
        for (text, want) in [
            ("size = 1;", Some(Field)),
            ("size: number;", Some(Field)),
            ("size?: number", Some(Field)),
            ("size!: number;", Some(Field)),
            ("size;", Some(Field)),
            ("size", Some(Field)),
            ("public override readonly size = 1;", Some(Field)),
            ("declare size: number;", Some(Field)),
            ("get = 1;", Some(Field)),
            ("static = 1;", Some(Field)),
            (
                "  // get size() {}\n  /* a */ size /* b */ = 1;\n",
                Some(Field),
            ),
            ("size() {}", Some(Method)),
            ("size<T>(a: T) {}", Some(Method)),
            ("size?(): number;", Some(Method)),
            ("public async size() {}", Some(Method)),
            ("async *size() {}", Some(Method)),
            ("*size() {}", Some(Method)),
            ("async() {}", Some(Method)),
            ("get() {}", Some(Method)),
            ("get size() {}", Some(Getter)),
            ("public get size(): number {}", Some(Getter)),
            ("set size(v) {}", None),
            ("static size = 1;", None),
            ("static get size() {}", None),
            ("private size = 1;", None),
            ("protected size() {}", None),
            ("abstract size: number;", None),
            ("accessor size = 1;", None),
            ("@dec size = 1;", None),
            ("#size = 1;", None),
            ("get #size() {}", None),
            ("'size' = 1;", None),
            ("[size] = 1;", None),
            ("/* open", None),
            ("", None),
        ] {
            assert_eq!(kind_of(text), want, "{text}");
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
    fn no_tree_is_read_unless_a_member_changed_its_kind() {
        let method = "export class U {\n  size(): number {\n    return 1;\n  }\n}\n";
        let body = method.replace("return 1", "return 2");
        let getter = method.replace("size()", "get size()");
        let user = "import { U } from './u';\n\nexport const f = (u: U) => u.size() + 1;\n";
        let u = |after: &'static str| FileVersions {
            path: "u.ts",
            base: method,
            ours: after,
            theirs: method,
            merged: after,
        };
        let b = |added: &'static str| FileVersions {
            path: "b.ts",
            base: "",
            ours: "",
            theirs: added,
            merged: added,
        };
        let (body, getter): (&'static str, &'static str) = (body.leak(), getter.leak());
        let (peak, found) = cost(&[u(body), b(user)]);
        assert_eq!((peak, found.len()), (0, 0), "a method body edit");
        // Nor when the other side adds nothing that names the member.
        let (peak, found) = cost(&[u(getter), b("export const g = 1;\n")]);
        assert_eq!((peak, found.len()), (0, 0), "no possible use");
        // The counter does see this check's trees, one at a time.
        let (peak, found) = cost(&[u(getter), b(user)]);
        assert_eq!(found.len(), 1);
        assert_eq!(peak, getter.len().max(user.len()));
    }

    #[test]
    fn no_tree_is_read_for_this_unless_a_method_became_a_getter() {
        let method = "export class U {\n  size(): number {\n    return 1;\n  }\n\n  \
                      other(): number {\n    return 0;\n  }\n}\n";
        let with_call = |text: &str| text.replace("return 0", "return this.size()");
        let cost_of = |after: &str| {
            cost(&[FileVersions {
                path: "u.ts",
                base: method,
                ours: after,
                theirs: &with_call(method),
                merged: &with_call(after),
            }])
        };
        let (peak, found) = cost_of(&method.replace("return 1", "return 2"));
        assert_eq!((peak, found.len()), (0, 0), "a method body edit");
        let getter = method.replace("size()", "get size()");
        let (peak, found) = cost_of(&getter);
        assert_eq!(found.len(), 1);
        // One tree at a time.
        assert!(peak <= with_call(&getter).len(), "{peak}");
    }

    #[test]
    fn no_tree_is_read_for_new_receivers_unless_a_method_became_a_getter() {
        let method = "export class U {\n  size(): number {\n    return 1;\n  }\n}\n";
        for used in [
            "export const n = new U().size();\n",
            "const u = new U();\nexport const n = u.size();\n",
            "let u = new U();\nexport const n = u.size();\n",
            "import * as a from './u';\nexport const f = (u: a.U) => u.size();\n",
            "export class V extends U {\n  f() {\n    return this.size();\n  }\n}\n",
        ] {
            let user = format!("import {{ U }} from './u';\n\n{used}");
            let cost_of = |after: &str| {
                cost(&[
                    FileVersions {
                        path: "u.ts",
                        base: method,
                        ours: after,
                        theirs: method,
                        merged: after,
                    },
                    FileVersions {
                        path: "b.ts",
                        base: "",
                        ours: "",
                        theirs: &user,
                        merged: &user,
                    },
                ])
            };
            let (peak, found) = cost_of(&method.replace("return 1", "return 2"));
            assert_eq!((peak, found.len()), (0, 0), "a method body edit: {used}");
            let getter = method.replace("size()", "get size()");
            let (peak, found) = cost_of(&getter);
            assert_eq!(found.len(), 1, "{used}");
            // One tree at a time.
            assert!(peak <= getter.len().max(user.len()), "{peak}: {used}");
        }
    }

    #[test]
    fn no_tree_is_read_for_an_exported_instance_unless_a_method_became_a_getter() {
        let method = "export class U {\n  size() {\n    return 1;\n  }\n}\n\n\
                      export const k = new U();\n";
        let user = "import { k } from './u';\n\nexport const n = k.size();\n";
        let cost_of = |after: &str, user: &str| {
            cost(&[
                FileVersions {
                    path: "u.ts",
                    base: method,
                    ours: after,
                    theirs: method,
                    merged: after,
                },
                FileVersions {
                    path: "b.ts",
                    base: "",
                    ours: "",
                    theirs: user,
                    merged: user,
                },
            ])
        };
        let (peak, found) = cost_of(&method.replace("return 1", "return 2"), user);
        assert_eq!((peak, found.len()), (0, 0), "a method body edit");
        let getter = method.replace("size()", "get size()");
        let (peak, found) = cost_of(&getter, user);
        assert_eq!(found.len(), 1);
        // One tree at a time.
        assert!(peak <= getter.len().max(user.len()), "{peak}");
        // A file that names neither the class nor an instance is not read.
        let other = format!("export const n = x.size();\n// {}\n", "-".repeat(500));
        let (peak, found) = cost_of(&getter, &other);
        assert!(found.is_empty());
        assert!(peak <= getter.len(), "{peak}");
    }

    #[test]
    fn no_tree_is_read_unless_a_getter_became_a_method() {
        let getter = "export class U {\n  get size(): number {\n    return 1;\n  }\n}\n";
        let body = getter.replace("return 1", "return 2");
        let method = getter.replace("get size()", "size()");
        let user = "import { U } from './u';\n\nexport const f = (u: U) => u.size + 1;\n";
        let cost_of = |after: &str| {
            cost(&[
                FileVersions {
                    path: "u.ts",
                    base: getter,
                    ours: after,
                    theirs: getter,
                    merged: after,
                },
                FileVersions {
                    path: "b.ts",
                    base: "",
                    ours: "",
                    theirs: user,
                    merged: user,
                },
            ])
        };
        let (peak, found) = cost_of(&body);
        assert_eq!((peak, found.len()), (0, 0), "a getter body edit");
        let (peak, found) = cost_of(&method);
        assert_eq!(found.len(), 1);
        assert_eq!(peak, getter.len().max(user.len()));
    }
}
