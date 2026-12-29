//! A call of a TypeScript or JavaScript method that no longer works because
//! the other side made the method static, or made a static one an instance
//! method (bead yonk-j5ac5): `k.run()` once `K.run` is static, `K.run()` once
//! it is not.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The class is the only thing of its name in its file and extends nothing.
//!   It declares the member once per version, as a public method without a
//!   decorator, and has nothing that may add another one: an index signature,
//!   a quoted or computed member, an assignment ([`has_only`]).
//! - Only a plain call counts: `k.run` and `k.run?.()` may expect the method
//!   to be missing.
//! - The receiver of an instance call is a parameter or a `const` or `let`
//!   variable annotated with exactly the class, as `K` or `a.K`, or in
//!   TypeScript a `const` that is exactly `new K(..)`. Nothing in its scope may
//!   rebind its name ([`is_read`]) or narrow it to a subclass, which may have
//!   the method ([`Target::may_narrow`]).
//! - For `new K(..)`, nothing in the file may narrow `K` itself either, and
//!   the class is neither abstract nor has a private or protected constructor
//!   ([`is_constructible`]).
//! - In TypeScript, a call directly on `new K(..)`, or on `new a.K(..)`
//!   through a namespace import, counts too, under the same rules for `K` or
//!   `a.K` ([`Target::made_on`]). Its message has the line of the `new`.
//! - In a TypeScript class, `this` in the body of one of its instance methods
//!   is a receiver too, also through arrow functions ([`instance_method`]),
//!   unless something in that method may narrow it.
//! - The class of a static call is not handed to anything that may add the
//!   method to it ([`Target::may_gain`]).
//! - The class's name means the class everywhere in the using file
//!   ([`is_class_use`]), which declares it or imports it by name through a
//!   relative path that fits no other file of the merge.
//! - A static call may also go through `import * as a` of such a path, as
//!   `a.K.run()`, and a receiver may be annotated `a.K`, if every use of `a` in
//!   the file is `a.x` ([`namespace_use`]): any other binding of that name
//!   silences the file.
//! - The changing side has no such call left in any file the other side
//!   changed, deleted ones too: that one would have been broken before the
//!   merge.
//! - The other side added more accesses to a member of that name than it took
//!   out of other files that name the class: a call it only moved, perhaps
//!   with a type added on the way, is not new ([`Target::lost`]).
//!
//! Limits: other receivers without a written type are not reported: `let k =
//! new K()`, `const k = new a.K()`, `const self = this`, and any instance
//! call in plain JavaScript, where `k.run = f` may add the method. Nor is
//! `new K()` in a file that passes `K` to a function, compares it (`x instanceof
//! K` too) or calls another method on it (the same goes for `new a.K()` and
//! `a.K`), or `this` in a method that does so with `this` (one other `this.x()`
//! is enough), in a subclass, a parameter's default or a field initializer. Of
//! the calls on a new instance, these are missed: the bare statement
//! `new K().run();`, `new K<T>().run()`, `(new K).run()`, `new (K)().run()`,
//! `new K()!.run()` and `(new K() as T).run()`. Receivers annotated `K<T>`,
//! calls through a subclass, barrel files, default imports and path aliases are
//! not reported, nor is anything in a file with a `@ts-ignore` or the like.
//! Through a namespace import, `a` or `a.K` used as a value, `import a =
//! require()` and two such imports of one file are still missed. Files the
//! merge did not change are not seen.
//!
//! The kind is [`FindingKind::ArityMismatch`], the one for a call that no
//! longer fits what it calls: the merge acts on a `BrokenReference` as if the
//! name were gone.
//!
//! Cost: candidates come from the entities alone, and only in a changed file
//! with the word `static`. Only when a side did make a method static or the
//! reverse, and the other side changed a file that names the class and the
//! method, is a syntax tree read, one at a time. Then the files that side
//! changed count too if they named both before.

use super::keys_ecma::resolves_to;
use super::{
    count, mentions, node_field, plain_string, unwrapped, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, BASE, MERGED,
};
use crate::{Entity, EntityKind, Language};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Members that every object or every function has: a call of one works
/// whatever the class declares.
const BUILT_IN: [&str; 16] = [
    "constructor",
    "toString",
    "toLocaleString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "call",
    "apply",
    "bind",
    "name",
    "length",
    "prototype",
    "arguments",
    "caller",
    "__proto__",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for changed in changed_members(f, side) {
                let target = Target {
                    files,
                    home,
                    changed,
                    constructible: false,
                };
                target.check(opaque, side, out);
            }
        }
    }
}

/// What a method belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Instance,
    Static,
}

/// A method that one side made static, or an instance method.
#[derive(Clone, Copy)]
struct Changed<'f> {
    class: &'f str,
    member: &'f str,
    /// What it is now; it was the other kind.
    now: Kind,
}

/// The methods of `f` whose kind `side` changed, judged by the entities only.
fn changed_members<'f>(f: &'f FileAnalysis, side: MergeSide) -> Vec<Changed<'f>> {
    let (x, y) = (side.version(), side.other().version());
    let mut out = Vec::new();
    if !uses_ts(f.lang)
        || f.src[x] == f.src[BASE]
        || f.src[y] == f.src[MERGED]
        || f.path.is_some_and(|p| p.contains(".d."))
        || !(f.src[x].contains("static") || f.src[BASE].contains("static"))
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
        let Some((class, member)) = e.name.split_once('.') else {
            continue;
        };
        let Some(now) = f.src[x].get(e.span.clone()).and_then(kind_of) else {
            continue;
        };
        let was = match now {
            Kind::Instance => Kind::Static,
            Kind::Static => Kind::Instance,
        };
        if !is_identifier(class)
            || !is_identifier(member)
            || BUILT_IN.contains(&member)
            || kind_in(f, BASE, &base, class, member) != Some(was)
        {
            continue;
        }
        let (after, calling, merged) =
            others.get_or_insert_with(|| (members(x), members(y), members(MERGED)));
        if kind_in(f, x, after, class, member) == Some(now)
            && kind_in(f, y, calling, class, member) == Some(was)
            && kind_in(f, MERGED, merged, class, member) == Some(now)
        {
            out.push(Changed { class, member, now });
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

/// The kind of the method `class.member` in version `v`, whose members are
/// `members`; `None` unless both are declared exactly once. A static and an
/// instance member of one name have the same entity name, so a class with both
/// is out.
fn kind_in(
    f: &FileAnalysis,
    v: usize,
    members: &HashMap<&str, &Entity>,
    class: &str,
    member: &str,
) -> Option<Kind> {
    let defs = &f.defs[v];
    let name = format!("{class}.{member}");
    if count(defs, class) != 1
        || count(defs, &name) != 1
        || count(defs, &format!("{class}.get {member}")) != 0
        || count(defs, &format!("{class}.set {member}")) != 0
    {
        return None;
    }
    kind_of(f.src[v].get(members.get(name.as_str())?.span.clone())?)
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

/// The kind of the method whose source is `text`. `None` for a field or an
/// accessor, a method this check leaves alone (not public, abstract,
/// decorated, ..), and anything that can't be read.
fn kind_of(text: &str) -> Option<Kind> {
    let mut rest = skip_comments(text)?;
    let mut kind = Kind::Instance;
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
        // A modifier only if a name follows: `static() {}` is a method.
        if after.starts_with(|c| is_ident_char(c) || c == '*') {
            match word {
                "public" | "async" => {}
                "static" => kind = Kind::Static,
                _ => return None,
            }
            rest = after;
            continue;
        }
        return after.starts_with(['(', '<']).then_some(kind);
    }
}

/// The changed method `changed` of a class that `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    changed: Changed<'f>,
    /// Whether `new K()` is allowed outside the class in every version, as
    /// [`Target::confirm`] found.
    constructible: bool,
}

/// What a call that doesn't fit the method's new kind is made on.
#[derive(Clone, Copy)]
struct Call<'a> {
    /// The receiver, or the class as written after `new`.
    on: &'a str,
    /// The line of the `new` of a call on `new K(..)`; `None` for any other.
    line: Option<usize>,
}

impl<'a> Call<'a> {
    fn on(on: &'a str) -> Self {
        Call { on, line: None }
    }
}

/// A call of the method directly on a `new ..K`.
enum Made<'a> {
    /// On `new K(..)`.
    ByName(Call<'a>),
    /// On `new a.K(..)`, with `a` the namespace import.
    Qualified(Call<'a>),
    /// On a form that is not reported.
    Skipped,
}

/// What one version of a file does with the method.
#[derive(Default)]
struct Uses<'a> {
    /// The calls that don't fit the method's new kind.
    broken: Vec<Call<'a>>,
    /// Calls on a `new ..K` that may be broken too, but are not reported.
    skipped: usize,
    /// Every access to a member of that name, on anything.
    all: usize,
}

/// The broken calls one side added to a file.
struct Added<'a> {
    /// One of them.
    receiver: Call<'a>,
    calls: usize,
    /// How many more accesses to a member of that name, on anything, the
    /// merged file has than the changing side's.
    accesses: usize,
}

/// How we know that a receiver holds the class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// It is annotated `K`.
    Written,
    /// It is annotated `a.K`, with `a` the namespace import.
    Qualified,
    /// It is a `const` that is exactly `new K(..)`.
    Constructed,
}

/// What a file calls the class.
struct Names<'s> {
    /// Its name there.
    local: &'s str,
    /// Its name in the file that declares it.
    class: &'s str,
    /// The `a` of `import * as a` of that file.
    namespace: Option<&'s str>,
    /// Whether a `const` that is `new K(..)` counts.
    constructed: bool,
}

/// Which of a file's names certainly mean the class or its module.
#[derive(Clone, Copy)]
struct Certain {
    /// `K` in `new K()` is a value, and never narrowed to a subclass.
    class: bool,
    /// Every use of the namespace import's name is of the import.
    namespace: bool,
    /// `a.K` in `new a.K()` is a value, and never narrowed to a subclass.
    qualified: bool,
}

/// A variable or parameter that holds an instance of the class.
struct Receiver<'a> {
    name: &'a str,
    form: Form,
    /// The id of the node that declares it.
    declared: usize,
    scope: Range<usize>,
    /// Nothing in its scope may rebind the name or narrow its type.
    known: bool,
    broken: usize,
}

impl<'a> Target<'_, 'a> {
    fn check(&self, opaque: &[&str], side: MergeSide, out: &mut Vec<Finding>) {
        let Changed { class, member, .. } = self.changed;
        let (x, y) = (side.version(), side.other().version());
        let users: Vec<usize> = (0..self.files.len())
            .filter(|&i| {
                let f = &self.files[i];
                uses_ts(f.lang)
                    && f.src[y] != f.src[BASE]
                    && f.src[MERGED] != f.src[x]
                    && mentions(f.src[MERGED], member)
                    && mentions(f.src[MERGED], class)
            })
            .collect();
        if users.is_empty()
            || opaque.iter().any(|text| mentions(text, class))
            || self.files.iter().any(|f| {
                let text = f.src[MERGED];
                (text.contains("declare module") || text.contains("declare global"))
                    && mentions(text, class)
            })
        {
            return;
        }
        let Some((exported, constructible)) = self.confirm(x, y) else {
            return;
        };
        let target = Target {
            constructible,
            ..*self
        };
        target.report(&users, exported, side, out);
    }

    /// Report the calls in the files `users`, once the class is confirmed.
    fn report(&self, users: &[usize], exported: bool, side: MergeSide, out: &mut Vec<Finding>) {
        let Changed { class, member, .. } = self.changed;
        let (x, y) = (side.version(), side.other().version());
        let mut found = Vec::new();
        let (mut gained, mut lost) = (0, 0);
        for (i, f) in self.files.iter().enumerate() {
            let is_user = users.contains(&i) && (i == self.home || exported);
            // Picked by the changing side's text: the merged file may have
            // lost the call to another file, or be gone.
            let was_user = uses_ts(f.lang)
                && f.src[y] != f.src[BASE]
                && mentions(f.src[x], member)
                && mentions(f.src[x], class);
            if !is_user && !was_user {
                continue;
            }
            let after = self.uses(i, x);
            if after
                .as_ref()
                .is_some_and(|u| !u.broken.is_empty() || u.skipped > 0)
            {
                return; // Broken before the merge, or misread.
            }
            if was_user {
                lost += self.lost(i, after.as_ref(), x);
            }
            if !is_user {
                continue;
            }
            if let Some(added) = after.and_then(|after| self.added(i, &after, y)) {
                gained += added.accesses;
                found.push(self.finding(f.path, side, added.receiver, added.calls));
            }
        }
        if gained > lost {
            out.append(&mut found);
        }
    }

    /// How many accesses to a member of that name the merge took out of file
    /// `i`. `after` is what the changing side, version `x`, does there. Where
    /// either can't be judged, every mention of the name counts as one.
    fn lost(&self, i: usize, after: Option<&Uses>, x: usize) -> usize {
        let Some(f) = self.files.get(i) else {
            return 0;
        };
        let member = self.changed.member;
        let words = |v: usize| {
            f.src[v]
                .split(|c| !is_ident_char(c))
                .filter(|word| *word == member)
                .count()
        };
        let mentions = words(x).saturating_sub(words(MERGED));
        if mentions == 0 {
            return 0; // Without reading the merged tree.
        }
        match (after, self.uses(i, MERGED)) {
            (Some(after), Some(merged)) => after.all.saturating_sub(merged.all),
            _ => mentions,
        }
    }

    fn finding(&self, path: Option<&str>, side: MergeSide, receiver: Call, n: usize) -> Finding {
        let Changed { class, member, now } = self.changed;
        let kind = match now {
            Kind::Static => "static",
            Kind::Instance => "an instance method",
        };
        let on = receiver.on;
        let call = match receiver.line {
            Some(line) => format!("`new {on}().{member}()` (line {line})"),
            None => format!("`{on}.{member}()`"),
        };
        let added = if n == 1 {
            call
        } else {
            format!("{n} calls of it, such as {call}")
        };
        Finding {
            path: path.map(str::to_string),
            kind: FindingKind::ArityMismatch,
            symbol: format!("{class}.{member}"),
            side: Some(side),
            message: format!(
                "{} made `{class}.{member}` {kind}, but {} added {added}",
                side.name(),
                side.other().name(),
            ),
        }
    }

    /// Check the class in the home file's trees: `None` if in doubt, else
    /// whether the merged file exports the class by name, and whether every
    /// version [`is_constructible`].
    fn confirm(&self, x: usize, y: usize) -> Option<(bool, bool)> {
        let Changed { class, member, now } = self.changed;
        let f = self.files.get(self.home)?;
        if !(0..4).all(|v| f.tree_ok(v) && !mentions(f.src[v], "prototype")) {
            return None;
        }
        let mut exported = false;
        let mut constructible = true;
        for v in [BASE, x, y, MERGED] {
            let tree = &*f.tree(v)?;
            let src = f.src[v];
            let (node, by_name) = top_level_class(tree, src, class)?;
            // The last one is the merged file.
            exported = by_name;
            constructible = constructible && is_constructible(node, src);
            let is_static = (now == Kind::Static) == (v == x || v == MERGED);
            if !has_only(node, src, member, is_static) {
                return None;
            }
            let mut safe = now == Kind::Static || !may_gain_static(node);
            walk(tree, |n| {
                safe = safe
                    && !assigns_to_this(n, src, member)
                    && !(n.kind() == "identifier"
                        && src.get(n.byte_range()) == Some(class)
                        && self.may_gain(n, src));
            });
            if !safe {
                return None;
            }
        }
        Some((exported, constructible))
    }

    /// The broken calls version `y` added to file `i` that the merge has.
    /// `after` is what the changing side does there, without a broken call.
    /// `None` if none or unknown.
    fn added(&self, i: usize, after: &Uses, y: usize) -> Option<Added<'a>> {
        let merged = self.uses(i, MERGED)?;
        let receiver = *merged.broken.first()?;
        // An annotation added to an old call doesn't make the call new.
        let accesses = merged.all.checked_sub(after.all).filter(|&n| n > 0)?;
        let (base, calling) = (self.uses(i, BASE)?, self.uses(i, y)?);
        // A call that only took a form that is reported is not new either.
        let calls = |u: &Uses| u.broken.len() + u.skipped;
        let added = calls(&calling).checked_sub(calls(&base))?;
        if added == 0 || calling.all <= base.all {
            return None;
        }
        Some(Added {
            receiver,
            calls: merged.broken.len().min(added),
            accesses,
        })
    }

    /// The uses in version `v` of file `i`; `None` if it can't be judged.
    fn uses(&self, i: usize, v: usize) -> Option<Uses<'a>> {
        let Changed { class, member, now } = self.changed;
        let f = self.files.get(i)?;
        let src: &'a str = f.src[v];
        if !mentions(src, member) {
            return Some(Uses::default());
        }
        let silenced = ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"];
        if !f.tree_ok(v) || mentions(src, "prototype") || silenced.iter().any(|s| src.contains(s)) {
            return None;
        }
        let tree = &*f.tree(v)?;
        // JavaScript may add the method to an instance: `k.run = f`.
        let typed = now == Kind::Static
            && is_typescript(f.lang)
            && self
                .files
                .get(self.home)
                .is_some_and(|home| is_typescript(home.lang));
        let mut certain = Certain {
            class: true,
            namespace: true,
            qualified: false,
        };
        // What the class is called here, and the id of the import that says so.
        let (local, import) = if i == self.home {
            (class, None)
        } else {
            let mut imports = imports(tree, src, class)
                .into_iter()
                .filter(|import| self.is_home(f.path, import.source));
            match (imports.next(), imports.next()) {
                // A type has no members to call: broken without the merge.
                (Some(import), None) if import.only_type && now == Kind::Instance => return None,
                (Some(import), None) => {
                    certain.class = !import.only_type;
                    (import.local, Some(import.id))
                }
                (None, _) => (class, None),
                _ => return None,
            }
        };
        // The one `import * as a` of the class's file. A type-only one has no
        // members to call, but types to write.
        let namespace = if i == self.home {
            None
        } else {
            let mut found = namespaces(tree, src).into_iter().filter(|n| {
                (now == Kind::Static || !n.only_type) && self.is_home(f.path, n.source)
            });
            match (found.next(), found.next()) {
                // Here a type `a.K` is one of something unknown.
                (_, Some(_)) if now == Kind::Static => None,
                (_, Some(_)) => return None,
                (first, None) => first,
            }
        };
        certain.qualified = namespace.as_ref().is_some_and(|n| !n.only_type);
        let names = Names {
            local,
            class,
            namespace: namespace.as_ref().map(|n| n.local),
            constructed: typed && self.constructible,
        };
        let mut all = 0;
        let mut known = true;
        let mut receivers: Vec<Receiver<'a>> = Vec::new();
        let mut broken = Vec::new();
        // The calls on `new K()` or `new a.K()`, and what they rely on.
        let mut made = Vec::new();
        let (mut by_name, mut qualified, mut skipped) = (false, false, 0);
        // The methods that use `this`: whether it is certainly the class
        // there, and the calls on it.
        let mut on_this: HashMap<usize, (bool, usize)> = HashMap::new();
        walk(tree, |node| match node.kind() {
            "member_expression" => {
                all += usize::from(node_field(node, "property", src) == Some(member));
            }
            "required_parameter" | "optional_parameter" | "variable_declarator"
                if now == Kind::Static =>
            {
                receivers.extend(receiver(node, src, &names));
            }
            "new_expression" if names.constructed => match self.made_on(node, src, &names) {
                Some(Made::ByName(call)) => {
                    by_name = true;
                    made.push(call);
                }
                Some(Made::Qualified(call)) => {
                    qualified = true;
                    made.push(call);
                }
                Some(Made::Skipped) => skipped += 1,
                None => {}
            },
            "this" if typed && i == self.home => {
                if let Some(method) = instance_method(node, src, class) {
                    let (known, calls) = on_this.entry(method).or_insert((true, 0));
                    *known = *known && !self.may_narrow(node, src) && !is_switched(node);
                    *calls += usize::from(self.is_call(node, src));
                }
            }
            "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
                if known
                    && src.get(node.byte_range()) == Some(local)
                    && !(namespace.is_some() && is_qualified(node)) =>
            {
                known = match import {
                    // Without an import any mention is of something unknown.
                    None if i != self.home => false,
                    _ => is_class_use(node, import) && !self.may_gain(node, src),
                };
                if node.kind() != "identifier" {
                    return;
                }
                if now == Kind::Static {
                    // After `if (isSub(K))`, `new K()` may be a subclass.
                    certain.class =
                        certain.class && !self.may_narrow(node, src) && !is_switched(node);
                } else {
                    broken.extend(
                        src.get(node.byte_range())
                            .filter(|_| self.is_call(node, src))
                            .map(Call::on),
                    );
                }
            }
            "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
            | "property_identifier"
                if known =>
            {
                let Some(namespace) = namespace
                    .as_ref()
                    .filter(|n| src.get(node.byte_range()) == Some(n.local))
                else {
                    return;
                };
                if names_a_namespace(node) {
                    certain.namespace = false;
                    return;
                }
                if node.kind() == "property_identifier" {
                    return;
                }
                match namespace_use(node, src, namespace.id, class) {
                    NamespaceUse::Unknown => certain.namespace = false,
                    NamespaceUse::Other => {}
                    // Nothing done to the class changes its instances' type,
                    // but after `if (isSub(a.K))`, `new a.K()` may be another.
                    NamespaceUse::Class(access) if now == Kind::Static => {
                        certain.qualified = certain.qualified
                            && !self.may_narrow(access, src)
                            && !is_switched(access);
                    }
                    NamespaceUse::Class(access) => {
                        known = is_plain_use(access, src) && !self.may_gain(access, src);
                        if self.is_call(access, src) {
                            broken.extend(shown(access, src).map(Call::on));
                        }
                    }
                }
            }
            _ => {}
        });
        if !known || (now == Kind::Instance && !certain.namespace) {
            return None;
        }
        // Leaving such a call out of base would make it look added.
        if (by_name && !certain.class) || (qualified && !(certain.namespace && certain.qualified)) {
            return None;
        }
        if !receivers.is_empty() {
            broken = self.broken(tree, src, receivers, certain)?;
        }
        // First, as the message names the first one and these have a line.
        made.append(&mut broken);
        let mut broken = made;
        let calls = on_this.values().filter(|(known, _)| *known);
        let calls = calls.map(|(_, calls)| calls).sum();
        broken.extend(std::iter::repeat(Call::on("this")).take(calls));
        Some(Uses {
            broken,
            skipped,
            all,
        })
    }

    /// The call of the method that is made directly on `node`, a `new ..`, if
    /// that may construct the class of `names`.
    fn made_on(&self, node: Node, src: &'a str, names: &Names) -> Option<Made<'a>> {
        // `(new K() as T).run()`
        let cast = outermost(node)
            .1
            .filter(|p| matches!(p.kind(), "as_expression" | "satisfies_expression"));
        if !self.is_call(cast.unwrap_or(node), src) {
            return None;
        }
        let written = node.child_by_field_name("constructor")?;
        let constructor = unwrapped(written);
        let line = Some(node.start_position().row + 1);
        let made = match constructor.kind() {
            "identifier" => {
                let on = src
                    .get(constructor.byte_range())
                    .filter(|name| *name == names.local)?;
                Made::ByName(Call { on, line })
            }
            "member_expression"
                if node_field(constructor, "property", src) == Some(names.class) =>
            {
                let through_import = names.namespace.is_some()
                    && node_field(constructor, "object", src) == names.namespace;
                if !through_import {
                    return Some(Made::Skipped);
                }
                let on = shown(constructor, src)?;
                Made::Qualified(Call { on, line })
            }
            _ => return None,
        };
        let is_plain = cast.is_none()
            && written.id() == constructor.id()
            && node.child_by_field_name("arguments").is_some()
            && node.child_by_field_name("type_arguments").is_none()
            && !is_bare_statement(node);
        Some(if is_plain { made } else { Made::Skipped })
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

    /// The receiver of each call of the method on one of `receivers`. `None`
    /// if one is only the class by a name that is not `certain`: leaving its
    /// calls out of base would make them look added.
    fn broken(
        &self,
        tree: &Tree,
        src: &'a str,
        mut receivers: Vec<Receiver<'a>>,
        certain: Certain,
    ) -> Option<Vec<Call<'a>>> {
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
            let mut safe = None;
            let mut innermost = true;
            for &r in active.iter().rev() {
                let Some(r) = receivers.get_mut(r).filter(|r| r.name == name) else {
                    continue;
                };
                if r.declared != node.id() {
                    r.known &= *safe
                        .get_or_insert_with(|| is_read(node, src) && !self.may_narrow(node, src));
                    if innermost && self.is_call(node, src) {
                        r.broken += 1;
                    }
                }
                innermost = false;
            }
        });
        receivers.retain(|r| r.known && r.broken > 0);
        let is_certain = |r: &Receiver| match r.form {
            Form::Written => true,
            Form::Qualified => certain.namespace,
            Form::Constructed => certain.class,
        };
        receivers.iter().all(is_certain).then(|| {
            receivers
                .iter()
                .flat_map(|r| std::iter::repeat(Call::on(r.name)).take(r.broken))
                .collect()
        })
    }

    /// Whether `node` is the `k` of a call `k.run()` of the method. `k?.run()`
    /// is one too, but `k.run?.()` is not: it allows for a missing method.
    fn is_call(&self, node: Node, src: &str) -> bool {
        let (object, Some(access)) = outermost(node) else {
            return false;
        };
        access.kind() == "member_expression"
            && is_field(access, "object", object)
            && node_field(access, "property", src) == Some(self.changed.member)
            && called_by(access).is_some_and(|call| {
                !is_optional(call)
                    && call
                        .child_by_field_name("arguments")
                        .is_some_and(|a| a.kind() == "arguments")
            })
    }

    /// Whether the read `node` of a variable, of `this` or of the class (as
    /// the `K` of `new K()`) may make TypeScript take it for a
    /// subclass: a function it is passed to may be a type guard, and so may
    /// another method called on it. Comparing the variable or its
    /// `constructor` narrows it too.
    fn may_narrow(&self, node: Node, src: &str) -> bool {
        let (_, Some(parent)) = outermost(node) else {
            return true;
        };
        match parent.kind() {
            "arguments" | "binary_expression" | "subscript_expression" => true,
            "member_expression" => match node_field(parent, "property", src) {
                Some("constructor") => true,
                property => property != Some(self.changed.member) && called_by(parent).is_some(),
            },
            // The grammar reads `!k!.isS()` as `(!k)!.isS()`.
            _ => parent
                .parent()
                .is_some_and(|p| p.kind() == "non_null_expression"),
        }
    }

    /// Whether the mention `node` of the class may give it a static member, or
    /// ask if it has one: `Object.assign(K, ..)`, `K.run = ..`, `if (K.run)`,
    /// `'run' in K`. It only matters once the method is no longer static:
    /// nothing done to the class adds a member to the type of its instances.
    fn may_gain(&self, node: Node, src: &str) -> bool {
        if self.changed.now == Kind::Static {
            return false;
        }
        let (_, Some(parent)) = outermost(node) else {
            return true;
        };
        match parent.kind() {
            "arguments" => true,
            "binary_expression" => node_field(parent, "operator", src) == Some("in"),
            "member_expression" => {
                node_field(parent, "property", src) == Some(self.changed.member)
                    && !self.is_call(node, src)
            }
            _ => false,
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

fn is_typescript(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// Whether code outside `class` may write `new K()`: it isn't abstract and
/// has no private or protected constructor.
fn is_constructible(class: Node, src: &str) -> bool {
    let Some(body) = class.child_by_field_name("body") else {
        return false;
    };
    let mut c = body.walk();
    let hidden = body.named_children(&mut c).any(|m| {
        let mut c = m.walk();
        let hidden = node_field(m, "name", src) == Some("constructor")
            && m.children(&mut c).any(|n| {
                n.kind() == "accessibility_modifier" && src.get(n.byte_range()) != Some("public")
            });
        hidden
    });
    class.kind() == "class_declaration" && !hidden
}

/// The id of the method in whose body `this`, a node of that kind, is an
/// instance of `class`: an instance method, constructor or accessor of the
/// class, with nothing but arrow functions in between.
fn instance_method(this: Node, src: &str, class: &str) -> Option<usize> {
    let mut from = this;
    loop {
        let node = from.parent()?;
        match node.kind() {
            "method_definition" => {
                let body = node.parent().filter(|b| b.kind() == "class_body")?;
                let around = body.parent()?;
                let parameters = node.child_by_field_name("parameters")?;
                let mut c = parameters.walk();
                // `b(this: V)` is something else.
                let typed = parameters.named_children(&mut c).any(|p| {
                    p.child_by_field_name("pattern")
                        .is_some_and(|p| p.kind() == "this")
                });
                return (is_field(node, "body", from)
                    && !typed
                    && !has_child(node, "static")
                    && is_class(around)
                    && node_field(around, "name", src) == Some(class))
                .then(|| node.id());
            }
            "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration"
            | "class"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class_body"
            | "class_static_block"
            | "public_field_definition"
            | "decorator" => return None,
            _ => from = node,
        }
    }
}

/// Whether `node` is what a `switch` compares, which narrows it.
fn is_switched(node: Node) -> bool {
    outermost(node)
        .1
        .is_some_and(|p| p.kind() == "switch_statement")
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

/// The type in the annotation that is `node`'s field `field`.
fn annotated<'t>(node: Node<'t>, field: &str) -> Option<Node<'t>> {
    node.child_by_field_name(field)
        .filter(|a| a.kind() == "type_annotation" && a.named_child_count() == 1)
        .and_then(|a| a.named_child(0))
}

/// Whether `class`, which extends nothing, has exactly one member that may be
/// called `name`: a method, static or not as `is_static` says.
fn has_only(class: Node, src: &str, name: &str, is_static: bool) -> bool {
    let mut c = class.walk();
    let extends = class.named_children(&mut c).any(|h| {
        let mut c = h.walk();
        // JavaScript's grammar has no clause in the heritage.
        let more = h.kind() == "class_heritage"
            && h.named_children(&mut c)
                .any(|clause| clause.kind() != "implements_clause");
        more
    });
    let Some(body) = class.child_by_field_name("body").filter(|_| !extends) else {
        return false;
    };
    let mut found = 0;
    let mut c = body.walk();
    for m in body.named_children(&mut c) {
        if m.kind() == "index_signature" {
            return false;
        }
        // JavaScript's grammar calls the name of a field its property.
        let Some(key) = m
            .child_by_field_name("name")
            .or_else(|| m.child_by_field_name("property"))
        else {
            continue;
        };
        if matches!(key.kind(), "string" | "computed_property_name") {
            return false;
        }
        match src.get(key.byte_range()) {
            Some(key) if key == name => {
                if m.kind() != "method_definition" || has_child(m, "static") != is_static {
                    return false;
                }
                found += 1;
            }
            // `constructor(public run: () => void)` declares a member.
            Some("constructor") => {
                let Some(parameters) = m.child_by_field_name("parameters") else {
                    return false;
                };
                let mut c = parameters.walk();
                if parameters
                    .named_children(&mut c)
                    .any(|p| node_field(p, "pattern", src) == Some(name))
                {
                    return false;
                }
            }
            Some(_) => {}
            None => return false,
        }
    }
    found == 1
}

/// Whether the declaration of `class` may add static members it doesn't show:
/// through a decorator or a static block.
fn may_gain_static(class: Node) -> bool {
    has_child(class, "decorator")
        || class
            .parent()
            .is_some_and(|p| p.kind() == "export_statement" && has_child(p, "decorator"))
        || class
            .child_by_field_name("body")
            .is_some_and(|b| has_child(b, "class_static_block"))
}

/// Whether `node` is an assignment to `this.member`.
fn assigns_to_this(node: Node, src: &str, member: &str) -> bool {
    matches!(
        node.kind(),
        "assignment_expression" | "augmented_assignment_expression"
    ) && node
        .child_by_field_name("left")
        .map(unwrapped)
        .is_some_and(|left| {
            left.kind() == "member_expression"
                && node_field(left, "property", src) == Some(member)
                && left
                    .child_by_field_name("object")
                    .is_some_and(|o| unwrapped(o).kind() == "this")
        })
}

/// The call that calls the member access `node`.
fn called_by(node: Node) -> Option<Node> {
    let (node, parent) = outermost(node);
    parent.filter(|p| p.kind() == "call_expression" && is_field(*p, "function", node))
}

/// Whether the call of a method on `object` is a statement of its own, as in
/// `new K().run();`.
fn is_bare_statement(object: Node) -> bool {
    outermost(object)
        .1
        .and_then(called_by)
        .and_then(|call| outermost(call).1)
        .is_some_and(|p| p.kind() == "expression_statement")
}

/// An `import { class }` or `import { class as local }`.
struct Import<'a> {
    /// The id of its specifier.
    id: usize,
    local: &'a str,
    source: &'a str,
    /// `import type { K }` or `import { type K }`.
    only_type: bool,
}

/// Every import of `class` by name.
fn imports<'a>(tree: &Tree, src: &'a str, class: &str) -> Vec<Import<'a>> {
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
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                for spec in named.named_children(&mut c) {
                    if spec.kind() != "import_specifier"
                        || node_field(spec, "name", src) != Some(class)
                    {
                        continue;
                    }
                    let local =
                        node_field(spec, "alias", src).or_else(|| node_field(spec, "name", src));
                    out.extend(local.map(|local| Import {
                        id: spec.id(),
                        local,
                        source,
                        only_type: has_child(statement, "type") || has_child(spec, "type"),
                    }));
                }
            }
        }
    }
    out
}

/// An `import * as local`.
struct Namespace<'a> {
    /// The id of the name it declares.
    id: usize,
    local: &'a str,
    source: &'a str,
    /// `import type * as a`.
    only_type: bool,
}

/// Every namespace import.
fn namespaces<'a>(tree: &Tree, src: &'a str) -> Vec<Namespace<'a>> {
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
            let mut c = clause.walk();
            for import in clause.named_children(&mut c) {
                if import.kind() != "namespace_import" {
                    continue;
                }
                let mut c = import.walk();
                let name = import
                    .named_children(&mut c)
                    .find(|n| n.kind() == "identifier");
                out.extend(name.and_then(|name| {
                    Some(Namespace {
                        id: name.id(),
                        local: src.get(name.byte_range())?,
                        source,
                        only_type: has_child(statement, "type"),
                    })
                }));
            }
        }
    }
    out
}

/// What a mention of a namespace import's name is.
enum NamespaceUse<'t> {
    /// The member access `a.K` of the class.
    Class(Node<'t>),
    /// The import itself, a type `a.x`, or an access to something else.
    Other,
    /// Perhaps another binding of the name, or the namespace as a value.
    Unknown,
}

/// What `node`, spelled like the namespace import whose name has the id
/// `import`, is.
fn namespace_use<'t>(node: Node<'t>, src: &str, import: usize, class: &str) -> NamespaceUse<'t> {
    if node.id() == import {
        return NamespaceUse::Other;
    }
    if node.kind() != "identifier" {
        return NamespaceUse::Unknown;
    }
    let (object, Some(parent)) = outermost(node) else {
        return NamespaceUse::Unknown;
    };
    match parent.kind() {
        "nested_type_identifier" if is_field(parent, "module", node) => NamespaceUse::Other,
        "member_expression" if is_field(parent, "object", object) => {
            if node_field(parent, "property", src) == Some(class) {
                NamespaceUse::Class(parent)
            } else {
                NamespaceUse::Other
            }
        }
        _ => NamespaceUse::Unknown,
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

/// Whether the access `a.K` is where the class can only be used, not handed
/// on, replaced or narrowed.
fn is_plain_use(access: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(access) else {
        return false;
    };
    match parent.kind() {
        "member_expression" => is_field(parent, "object", node),
        "new_expression" => is_field(parent, "constructor", node),
        "binary_expression" => {
            node_field(parent, "operator", src) == Some("instanceof")
                && is_field(parent, "right", node)
        }
        "type_query" | "extends_clause" | "class_heritage" => true,
        _ => false,
    }
}

/// How a message names the class accessed by `access`: as written, or by its
/// name alone if that is spread over lines or has a comment.
fn shown<'a>(access: Node, src: &'a str) -> Option<&'a str> {
    src.get(access.byte_range())
        .filter(|text| !text.contains(char::is_whitespace) && !text.contains("/*"))
        .or_else(|| node_field(access, "property", src))
}

/// Whether `node` is the `K` of a type `a.K`.
fn is_qualified(node: Node) -> bool {
    node.parent()
        .is_some_and(|p| p.kind() == "nested_type_identifier" && is_field(p, "name", node))
}

/// The receiver that the parameter or declarator `node` declares, if it is a
/// plain name that holds exactly the class of `names`.
fn receiver<'a>(node: Node, src: &'a str, names: &Names) -> Option<Receiver<'a>> {
    let form = if node.child_by_field_name("type").is_some() {
        let written = annotated(node, "type")?;
        match written.kind() {
            "type_identifier" if src.get(written.byte_range()) == Some(names.local) => {
                Form::Written
            }
            "nested_type_identifier"
                if names.namespace.is_some()
                    && node_field(written, "module", src) == names.namespace
                    && node_field(written, "name", src) == Some(names.class) =>
            {
                Form::Qualified
            }
            _ => return None,
        }
    } else if names.constructed && is_constructed(node, src, names.local) {
        Form::Constructed
    } else {
        return None;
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
        form,
        declared: name.id(),
        scope: scope.byte_range(),
        known: true,
        broken: 0,
    })
}

/// Whether `node` declares a `const` that is exactly `new K(..)`, with `K`
/// called `class`.
fn is_constructed(node: Node, src: &str, class: &str) -> bool {
    node.kind() == "variable_declarator"
        && node.parent().is_some_and(|d| has_child(d, "const"))
        && node.child_by_field_name("value").is_some_and(|value| {
            value.kind() == "new_expression"
                && value.child_by_field_name("arguments").is_some()
                && value.child_by_field_name("type_arguments").is_none()
                && value
                    .child_by_field_name("constructor")
                    .is_some_and(|c| c.kind() == "identifier")
                && node_field(value, "constructor", src) == Some(class)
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
    fn kinds_are_read_from_the_text() {
        use Kind::{Instance, Static};
        for (text, want) in [
            ("run() {}", Some(Instance)),
            ("run<T>(a: T) {}", Some(Instance)),
            ("public async run() {}", Some(Instance)),
            ("async *run() {}", Some(Instance)),
            ("*run() {}", Some(Instance)),
            ("static() {}", Some(Instance)),
            ("async() {}", Some(Instance)),
            ("// static run() {}\n  run /* a */ () {}", Some(Instance)),
            ("static run() {}", Some(Static)),
            ("static /* a */ run<T>() {}", Some(Static)),
            ("public static async run() {}", Some(Static)),
            ("static async *run() {}", Some(Static)),
            ("static *run() {}", Some(Static)),
            ("static static() {}", Some(Static)),
            ("static {}", None),
            ("static run = 1;", None),
            ("run = () => 1;", None),
            ("run: () => void;", None),
            ("run?(): void;", None),
            ("get run() {}", None),
            ("static get run() {}", None),
            ("set run(v) {}", None),
            ("private run() {}", None),
            ("private static run() {}", None),
            ("protected run() {}", None),
            ("abstract run(): void;", None),
            ("override run() {}", None),
            ("@dec run() {}", None),
            ("#run() {}", None),
            ("static #run() {}", None),
            ("'run'() {}", None),
            ("static 'run'() {}", None),
            ("[run]() {}", None),
            ("static [run]() {}", None),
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
    fn no_tree_is_read_unless_a_method_became_static() {
        let method = "export class K {\n  run() {\n    return 1;\n  }\n}\n";
        let body = method.replace("return 1", "return 2");
        let fixed = method.replace("run()", "static run()");
        let user = "import { K } from './k';\n\nexport const f = (k: K) => k.run();\n";
        let k = |after: &'static str| FileVersions {
            path: "k.ts",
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
        let (body, fixed): (&'static str, &'static str) = (body.leak(), fixed.leak());
        let (peak, found) = cost(&[k(body), b(user)]);
        assert_eq!((peak, found.len()), (0, 0), "a method body edit");
        // Nor when the other side adds nothing that names the method.
        let (peak, found) = cost(&[k(fixed), b("export const g = 1;\n")]);
        assert_eq!((peak, found.len()), (0, 0), "no possible use");
        // The counter does see this check's trees, one at a time.
        let (peak, found) = cost(&[k(fixed), b(user)]);
        assert_eq!(found.len(), 1);
        assert_eq!(peak, fixed.len().max(user.len()));
    }

    #[test]
    fn a_namespace_import_costs_no_extra_tree() {
        let fixed = "export class K {\n  static run() {\n    return 1;\n  }\n}\n";
        let body: &'static str = fixed.replace("return 1", "return 2").leak();
        let method: &'static str = fixed.replace("static run()", "run()").leak();
        let user = "import * as k from './k';\n\nexport const u = k.K.run();\n";
        let files = |after: &'static str| {
            [
                FileVersions {
                    path: "k.ts",
                    base: fixed,
                    ours: after,
                    theirs: fixed,
                    merged: after,
                },
                FileVersions {
                    path: "u.ts",
                    base: "",
                    ours: "",
                    theirs: user,
                    merged: user,
                },
            ]
        };
        let (peak, found) = cost(&files(body));
        assert_eq!((peak, found.len()), (0, 0), "a method body edit");
        let (peak, found) = cost(&files(method));
        assert_eq!(found.len(), 1);
        assert_eq!(peak, fixed.len().max(user.len()));
    }

    #[test]
    fn no_receiver_costs_an_extra_tree() {
        let text = |run: &str, one: u8, b: &str| -> &'static str {
            format!(
                "export class K {{\n  {run}() {{\n    return {one};\n  }}\n\n  a() {{\n    return 2;\n  }}\n\n  b() {{\n    return {b};\n  }}\n}}\n"
            )
            .leak()
        };
        let base = text("run", 1, "3");
        for (user, b) in [
            (
                "import { K } from './k';\nconst k = new K();\nexport const u = k.run();\n",
                "3",
            ),
            (
                "import * as a from './k';\nexport const u = (k: a.K) => k.run();\n",
                "3",
            ),
            ("", "this.run()"),
        ] {
            let files = |run: &str, one: u8| {
                [
                    FileVersions {
                        path: "k.ts",
                        base,
                        ours: text(run, one, "3"),
                        theirs: text("run", 1, b),
                        merged: text(run, one, b),
                    },
                    FileVersions {
                        path: "u.ts",
                        base: "",
                        ours: "",
                        theirs: user,
                        merged: user,
                    },
                ]
            };
            let (peak, found) = cost(&files("run", 2));
            assert_eq!((peak, found.len()), (0, 0), "a method body edit: {user}{b}");
            let changed = files("static run", 1);
            let (peak, found) = cost(&changed);
            assert_eq!(found.len(), 1, "{user}{b}");
            let largest = changed
                .iter()
                .flat_map(|f| [f.base, f.ours, f.theirs, f.merged])
                .map(str::len)
                .max();
            assert_eq!(Some(peak), largest, "{user}{b}");
        }
    }
}
