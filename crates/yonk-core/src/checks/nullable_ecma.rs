//! A new `load().length` or `k.s.length` in TypeScript after the other side let
//! the value be `undefined` or `null` (bead yonk-1lp83.208): it added
//! `| undefined` or `| null` to the written return type of the function `load`,
//! or made the property `s` of an interface optional. With `strictNullChecks`
//! the merge no longer compiles. Any member that is read or called counts.
//! Likewise a new `k.run()` after the other side turned the method `run(): T` of
//! an interface into `run?(): T` (bead yonk-1lp83.306, `TS2722`). And a new
//! `v.length` after `const v = load()` (bead yonk-1lp83.346, `TS18048`).
//!
//! Whether `strictNullChecks` is on is only known with a repository, so this is
//! a finding of `yonk check` alone: [`super::check_merge`] and the merge driver
//! never report it. Every doubt means no finding:
//!
//! - The function is at the top level, declared once, as a `function` or as a
//!   `const` without a type of its own, and is not async, generic, a generator
//!   or overloaded ([`top_level_function`]). Its written return type gained
//!   `undefined` or `null` and changed in no other way.
//! - The interface is the only thing of its name in its file, neither generic
//!   nor extending or extended, and never says `this`. The property has the
//!   same written type in every version. A method is declared once, is not
//!   generic, and has the same parameters and return type in every version.
//! - The old type of a property or function is certainly not `any`, which would
//!   swallow the `undefined`: only `string`, `number`, `boolean`, `symbol`,
//!   literals, arrays, tuples, an interface or class of the same file, and
//!   unions of these ([`is_known_type`]). What a method returns doesn't matter.
//! - The using file declares the name or imports it by name through a relative
//!   path that fits no other file, and the name has no other meaning in it. The
//!   receiver `k` is a parameter (not `k?: K`) or a `const` or `let` variable
//!   annotated with exactly the interface, and nothing may rebind it.
//! - The use has no `?.` or `!`, is not written to, and is not in a condition
//!   nor under `!`, `&&`, `||` or `??` ([`in_condition`]). Before `k.s.length`,
//!   `k` is mentioned only as `k.other` or in another such use: anything else
//!   may be a guard. The same goes for `k.run()`, where any other mention of
//!   `k.run` may be a guard too. Before `load().length`, no `load()` is a
//!   condition, compared or passed to a call.
//! - A variable that holds the result is a `const` without a written type, in a
//!   block or at the top level, whose whole value is the call ([`holder`]).
//!   Nothing else in its scope has its name. Before the read `v.length`, `v` is
//!   mentioned only in other such reads: anything else may be a guard, and so
//!   may a mention before the declaration.
//! - The side that changed the type has no such use itself, and the using file
//!   has no `@ts-ignore` or the like.
//! - The nearest `tsconfig.json` above the using file turns on `strict` or
//!   `strictNullChecks`, itself or through `extends`. It and all it extends can
//!   be read, and the merge changes no such config ([`Configs`]).
//!
//! Missed: `load()[0]`, `k.s[0]`, `k.s()` of a property with a function type,
//! `k.run.call(o)`, overloaded and generic methods, a method whose signature
//! changed too or that became a property, a result in a `let`, a `var` or a
//! variable with a type, `v[0]`, a destructuring, a read after any other mention
//! of `v`, an old read that only lost its guard, a variable that holds `k.s`,
//! classes and their methods, type aliases, `s: T | undefined`, a type that
//! changed in another way too, other old types (`Date`, `bigint`, imported ones),
//! namespace and default imports, barrel files, path aliases, JavaScript, a
//! config that extends a package that is not checked in, and files the merge did
//! not change.
//!
//! The kind is [`FindingKind::MissingField`], the one for code out of step
//! with a changed declaration, as in `readonly_ecma.rs`. The helpers for names
//! and receivers mirror those there and in `async_ecma.rs`; a fix to one
//! belongs in the others too.
//!
//! Cost: candidates come from the entities' text alone. Only when a side did
//! add the `undefined`, `null` or `?`, and the other side changed a file that
//! names both, is a syntax tree read, one at a time. The configs are only read
//! once there is something to report: those above the using files in one
//! request, and one more for each config they extend.

use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, not_shadowed};
use super::{
    count, mentions, node_field, plain_string, unwrapped, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
};
use crate::parse::parse_with_tree;
use crate::refactor::tsconfig_links;
use crate::{EntityKind, Language};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The longest use or type a message shows in full, in characters.
const MAX_SNIPPET: usize = 60;

/// How many configs an `extends` chain may have, and how many are read for one
/// `tsconfig.json`, as a config may extend several.
const MAX_DEPTH: usize = 8;
const MAX_CONFIGS: usize = 32;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let Some(repo) = repo else {
        return;
    };
    let mut found = Vec::new();
    for home in 0..files.len() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for (name, member) in candidates(files, home, side) {
                let target = Target {
                    files,
                    home,
                    name,
                    member,
                };
                found.extend(target.check(opaque, side).unwrap_or_default());
            }
        }
    }
    if found.is_empty() || opaque.iter().any(|text| may_be_config(text)) {
        return;
    }
    let users = found.iter().filter_map(|(f, _)| f.path.as_deref());
    let configs = Configs::of(repo, users);
    let mut strict: HashMap<String, bool> = HashMap::new();
    found.retain(|(finding, _)| {
        let Some(path) = finding.path.as_deref() else {
            return false;
        };
        *strict
            .entry(dir_of(path).to_string())
            .or_insert_with(|| configs.as_ref().is_some_and(|c| c.is_strict(path)))
    });
    if !found.is_empty() {
        out.extend(not_shadowed(files, Some(repo), found));
    }
}

/// Whether `f` is a file this check reads: only TypeScript has the types.
fn is_typescript(f: &FileAnalysis) -> bool {
    matches!(f.lang, Language::TypeScript | Language::Tsx)
}

/// What `side` may have let be `undefined` or `null` in `files[home]`: the name
/// of a function, or of an interface and its property or method. Judged by the
/// entities (and two trees for an interface on one line); [`Target::confirm`]
/// makes sure.
fn candidates<'f>(
    files: &'f [FileAnalysis],
    home: usize,
    side: MergeSide,
) -> Vec<(&'f str, Option<&'f str>)> {
    let (x, y) = (side.version(), side.other().version());
    let mut out = Vec::new();
    let Some(f) = files.get(home) else {
        return out;
    };
    if !is_typescript(f)
        || f.src[x] == f.src[BASE]
        || f.src[y] == f.src[MERGED]
        || f.path.is_some_and(|p| p.contains(".d."))
    {
        return out;
    }
    // Of a repeated name any one does: `once` wants exactly one.
    let texts = |v: usize| -> HashMap<&'f str, &'f str> {
        f.entities[v]
            .iter()
            .filter_map(|e| Some((e.name.as_str(), f.src[v].get(e.span.clone())?)))
            .collect()
    };
    // The other versions are only listed once something may have changed.
    let mut others = None;
    for e in f.entities[x].iter() {
        let Some(text) = f.src[x].get(e.span.clone()) else {
            continue;
        };
        let name = e.name.as_str();
        let member = name.split_once('.');
        let nullish = member.is_none() && nullish_words(text) > 0;
        if !nullish && !text.contains('?') {
            continue;
        }
        let (owner, member) = match member {
            Some((owner, member)) => (owner, Some(member)),
            None => (name, None),
        };
        if !is_identifier(owner)
            || member.is_some_and(|m| !is_identifier(m))
            || ![BASE, x, y, MERGED].iter().all(|&v| {
                count(&f.defs[v], owner) == 1 && (member.is_none() || count(&f.defs[v], name) == 1)
            })
        {
            continue;
        }
        let [base, using, merged] =
            others.get_or_insert_with(|| [texts(BASE), texts(y), texts(MERGED)]);
        let (Some(base), Some(using), Some(merged)) =
            (base.get(name), using.get(name), merged.get(name))
        else {
            continue;
        };
        if *base == text {
            continue;
        }
        let used = |member: Option<&str>| {
            let uses = |f| may_use(f, x, y, owner) && member.map_or(true, |m| uses_name(f, m));
            files.iter().any(uses)
        };
        if let Some(member) = member {
            let optional = [text, merged, base, using].map(|t| {
                is_optional_text(t, member).or_else(|| is_optional_method_text(t, member))
            });
            if optional == [Some(true), Some(true), Some(false), Some(false)] && used(Some(member))
            {
                out.push((owner, Some(member)));
            }
        } else if e.kind == EntityKind::Type {
            // An interface whose members are no entities, as on one line.
            let marks = |text: &str| text.matches('?').count();
            if mentions(text, "interface")
                && marks(text) > marks(base)
                && marks(merged) > marks(using)
                && used(None)
            {
                let properties = |v, optional| properties(f, v, owner, optional);
                let was = properties(BASE, false).unwrap_or_default();
                let mut now = properties(x, true).unwrap_or_default();
                now.retain(|m| was.contains(m) && used(Some(m)));
                out.extend(now.into_iter().map(|m| (owner, Some(m))));
            }
        } else {
            let words = |text| return_text(text).map(nullish_words);
            if let [Some(text), Some(merged), Some(0), Some(0)] =
                [text, *merged, *base, *using].map(words)
            {
                if text > 0 && merged > 0 && used(None) {
                    out.push((owner, None));
                }
            }
        }
    }
    out
}

/// Whether version `y` may have added a use of `name` to `f` that the merge has
/// and `x` has not.
fn may_use(f: &FileAnalysis, x: usize, y: usize, name: &str) -> bool {
    is_typescript(f)
        && f.src[y] != f.src[BASE]
        && f.src[MERGED] != f.src[x]
        && uses_name(f, name)
        && !["@ts-ignore", "@ts-expect-error", "@ts-nocheck"]
            .iter()
            .any(|comment| f.src[MERGED].contains(comment))
}

fn uses_name(f: &FileAnalysis, name: &str) -> bool {
    mentions(f.src[MERGED], name)
}

/// The properties and methods of the interface `name` in version `v` that are
/// optional, or those that are not.
fn properties<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    name: &str,
    optional: bool,
) -> Option<Vec<&'a str>> {
    if !f.tree_ok(v) {
        return None;
    }
    let tree = &*f.tree(v)?;
    let src: &'a str = f.src[v];
    let (interface, _) = top_level_class(tree, src, name).filter(|(n, _)| is_interface(*n))?;
    let body = interface.child_by_field_name("body")?;
    let mut c = body.walk();
    let found = body
        .named_children(&mut c)
        .filter(|m| matches!(m.kind(), "property_signature" | "method_signature"))
        .filter(|m| has_child(*m, "?") == optional)
        .filter_map(|m| node_field(m, "name", src))
        .collect();
    Some(found)
}

/// How often `text` has the word `undefined` or `null`.
fn nullish_words(text: &str) -> usize {
    text.split(|c| !is_ident_char(c))
        .filter(|word| matches!(*word, "undefined" | "null"))
        .count()
}

/// Whether the interface property whose source is `text` has a `?`. `None` for
/// anything else than a property `member` with a type.
fn is_optional_text(text: &str, member: &str) -> Option<bool> {
    let (optional, rest) = optional_mark(text, member)?;
    rest.starts_with(':').then_some(optional)
}

/// Whether the interface method whose source is `text` has a `?`. `None` for
/// anything else than a method `member` that is not generic.
fn is_optional_method_text(text: &str, member: &str) -> Option<bool> {
    let (optional, rest) = optional_mark(text, member)?;
    rest.starts_with('(').then_some(optional)
}

/// Whether a `?` follows the name `member` that `text` starts with, and the
/// text after both.
fn optional_mark<'t>(text: &'t str, member: &str) -> Option<(bool, &'t str)> {
    let mut rest = skip_comments(text)?;
    if let Some(after) = rest.strip_prefix("readonly") {
        // A modifier only if a name follows: `readonly: 1` is a name.
        let name = skip_comments(after)?;
        if !after.starts_with(is_ident_char) && name.starts_with(is_ident_char) {
            rest = name;
        }
    }
    let rest = skip_comments(rest.strip_prefix(member)?)?;
    Some(match rest.strip_prefix('?') {
        Some(after) => (true, skip_comments(after)?),
        None => (false, rest),
    })
}

/// What stands between the parameters and the body of the function whose source
/// is `text`, if that is a type. Only a guess: [`Target::confirm`] makes sure.
fn return_text(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    // Where the type starts, once the parameters are over.
    let mut start = None;
    let mut last = ' ';
    let mut at = 0;
    while let Some(c) = text.get(at..)?.chars().next() {
        let rest = text.get(at..)?;
        if rest.starts_with("//") || rest.starts_with("/*") {
            let end = if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else {
                rest.find("*/")? + 2
            };
            at += end;
            continue;
        }
        if matches!(c, '"' | '\'' | '`') {
            let mut escaped = false;
            let end = rest.char_indices().skip(1).find(|(_, d)| {
                let closes = *d == c && !escaped;
                escaped = *d == '\\' && !escaped;
                closes
            });
            at += end?.0 + 1;
            last = c;
            continue;
        }
        if let (Some(from), 0) = (start, depth) {
            // A brace is a type only where one may start.
            let body = c == '{' && !matches!(last, ':' | '|' | '&');
            if body || rest.starts_with("=>") {
                return text.get(from..at);
            }
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if start.is_none() && depth == 0 && c == ')' {
                    let after = skip_comments(rest.get(1..)?)?;
                    if !after.starts_with(':') {
                        return None;
                    }
                    at = text.len() - after.len() + 1;
                    start = Some(at);
                    last = ':';
                    continue;
                }
            }
            _ => {}
        }
        if !c.is_whitespace() {
            last = c;
        }
        at += c.len_utf8();
    }
    None
}

/// The function `name`, or the property or method `member` of the interface
/// `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    member: Option<&'f str>,
}

/// What the home file's trees say of the target.
struct Confirmed<'a> {
    /// The merged file exports the function or interface by name.
    exported: bool,
    /// The function's return type in the merge.
    returns: Option<&'a str>,
    /// The member is a method, not a property.
    method: bool,
}

/// A use of the value.
#[derive(Clone, Copy)]
struct Use<'a> {
    /// Where it starts.
    at: usize,
    text: &'a str,
    /// The declarator `v = load()`, if this reads the variable `v`.
    held: Option<&'a str>,
}

/// What one version of a file does with the value.
#[derive(Default)]
struct Uses<'a> {
    /// Each member access, or call of the method, that certainly breaks when
    /// the value is `undefined`.
    bad: Vec<Use<'a>>,
    /// Whether there is one in a condition, which is broken too, but not
    /// reported.
    in_condition: bool,
    /// How many accesses or calls of that shape there are, on anything.
    all: usize,
    /// The source of each member read of a variable that may hold the result,
    /// however it is declared, typed or guarded.
    reads: Vec<&'a str>,
    /// The module the name is imported from.
    source: Option<&'a str>,
}

/// A variable or parameter annotated with the interface, or a `const` that
/// holds the result of the function.
struct Receiver<'a> {
    name: &'a str,
    /// The id of the node that declares it.
    declared: usize,
    scope: Range<usize>,
    /// Nothing in its scope may rebind the name.
    known: bool,
    /// Something before this point may have checked the property or result.
    guarded: bool,
    /// A read of the result is in a condition, with no check before it.
    in_condition: bool,
    /// Of a `const` that holds the result: its declarator's end and source.
    held: Option<(usize, &'a str)>,
    uses: Vec<Use<'a>>,
}

/// A finding, and the paths of which none may exist ([`not_shadowed`]).
type Found = (Finding, BTreeSet<String>);

impl<'a> Target<'_, 'a> {
    /// The findings, one per file; `None` if in doubt.
    fn check(&self, opaque: &[&str], side: MergeSide) -> Option<Vec<Found>> {
        let (x, y) = (side.version(), side.other().version());
        let names_it = |src: &str| {
            mentions(src, self.name) && self.member.map_or(true, |member| mentions(src, member))
        };
        let users: Vec<usize> = (0..self.files.len())
            .filter(|&i| {
                self.files
                    .get(i)
                    .is_some_and(|f| may_use(f, x, y, self.name) && names_it(f.src[MERGED]))
            })
            .collect();
        // Another file may add to the interface, or an overload.
        let augmented = |f: &FileAnalysis| {
            let text = f.src[MERGED];
            (text.contains("declare module") || text.contains("declare global"))
                && mentions(text, self.name)
        };
        if users.is_empty()
            || (self.member.is_some() && opaque.iter().any(|text| mentions(text, self.name)))
            || self.files.iter().any(augmented)
        {
            return None;
        }
        let confirmed = self.confirm(x, y)?;
        let mut found = Vec::new();
        for i in users {
            if i != self.home && !confirmed.exported {
                continue;
            }
            if let Some((access, source)) = self.added(i, x, y, confirmed.method) {
                found.push(self.finding(i, side, &confirmed, access, source)?);
            }
        }
        // With such a use of its own, that side was broken before the merge.
        let clean = |(i, f): (usize, &FileAnalysis)| {
            !is_typescript(f)
                || !names_it(f.src[x])
                || self
                    .uses(i, x, confirmed.method)
                    .is_some_and(|u| u.bad.is_empty() && !u.in_condition)
        };
        (!found.is_empty() && self.files.iter().enumerate().all(clean)).then_some(found)
    }

    fn finding(
        &self,
        i: usize,
        side: MergeSide,
        confirmed: &Confirmed,
        access: Use,
        source: Option<&str>,
    ) -> Option<Found> {
        let (symbol, made) = match self.member {
            Some(member) => {
                let symbol = format!("{}.{member}", self.name);
                let made = format!("`{symbol}` optional");
                (symbol, made)
            }
            None => (
                self.name.to_string(),
                format!("`{}` return `{}`", self.name, snippet(confirmed.returns?)),
            ),
        };
        let file = self.files.get(i)?;
        let path = file.path;
        let of = access.held.map_or(String::new(), |held| {
            format!(" of `{}`", snippet(&format!("const {held}")))
        });
        let line = if confirmed.method || access.held.is_some() {
            let before = file.src[MERGED].get(..access.at)?;
            format!(" (line {})", before.matches('\n').count() + 1)
        } else {
            String::new()
        };
        let home = self.files.get(self.home)?.path;
        let finding = Finding {
            path: path.map(str::to_string),
            kind: FindingKind::MissingField,
            side: Some(side),
            message: format!(
                "{} made {made}, but {} added `{}`{of}{line}",
                side.name(),
                side.other().name(),
                snippet(access.text),
            ),
            symbol,
        };
        let before = source.map(|source| before_index(path, source, home));
        Some((finding, before.into_iter().flatten().collect()))
    }

    /// Check the declaration in the home file's trees; `None` if in doubt.
    fn confirm(&self, x: usize, y: usize) -> Option<Confirmed<'a>> {
        let f = self.files.get(self.home)?;
        if !(0..4).all(|v| f.tree_ok(v)) {
            return None;
        }
        let mut confirmed = None;
        let mut old: Option<BTreeSet<String>> = None;
        // The parameters and return type of a method.
        let mut signature: Option<String> = None;
        // The last one is the merged file.
        for v in [BASE, y, x, MERGED] {
            let tree = &*f.tree(v)?;
            let src: &'a str = f.src[v];
            let changed = v == x || v == MERGED;
            let (written, nullable, exported) = match self.member {
                Some(member) => {
                    let (node, exported) = top_level_class(tree, src, self.name)?;
                    if !is_interface(node) || mentions(src.get(node.byte_range())?, "this") {
                        return None;
                    }
                    let property = declared(node, src, member)?;
                    let method = property.kind() == "method_signature";
                    if confirmed
                        .as_ref()
                        .is_some_and(|c: &Confirmed| c.method != method)
                    {
                        return None;
                    }
                    if method {
                        // The call breaks whatever the method returns.
                        let from = property.child_by_field_name("parameters")?.start_byte();
                        let text = one_line(src.get(from..property.end_byte())?);
                        if has_child(property, "?") != changed
                            || signature.get_or_insert_with(|| text.clone()) != &text
                        {
                            return None;
                        }
                        confirmed = Some(Confirmed {
                            exported,
                            returns: None,
                            method,
                        });
                        continue;
                    }
                    let written = annotated(property, "type")?;
                    (written, has_child(property, "?"), exported)
                }
                None => {
                    let function = top_level_function(tree, src, self.name)?;
                    let written = annotated(function, "return_type")?;
                    let nullable = union_members(written).iter().any(|n| is_nullish(*n, src));
                    (written, nullable, exports(tree, src, self.name))
                }
            };
            if nullable != changed {
                return None;
            }
            let mut kept = BTreeSet::new();
            for part in union_members(written) {
                if is_nullish(part, src) {
                    if self.member.is_some() {
                        return None; // It was nullable before.
                    }
                    continue;
                }
                if !is_known_type(part, tree, src) {
                    return None;
                }
                kept.insert(one_line(src.get(part.byte_range())?));
            }
            if kept.is_empty() || old.get_or_insert_with(|| kept.clone()) != &kept {
                return None;
            }
            confirmed = Some(Confirmed {
                exported,
                returns: src.get(written.byte_range()),
                method: false,
            });
        }
        confirmed
    }

    /// A use that version `y` added to file `i` and the merge has, and the
    /// module that file imports the name from. `None` if there is none or it is
    /// unknown.
    fn added(
        &self,
        i: usize,
        x: usize,
        y: usize,
        method: bool,
    ) -> Option<(Use<'a>, Option<&'a str>)> {
        // Whether `new` has more uses like `one` than `old`. More that break is
        // not enough: an annotation, or a `const` for a `let`, added to an old
        // use doesn't make the use new.
        let grew = |new: &Uses, old: &Uses, one: &Use| {
            let bad = |uses: &Uses| uses.bad.iter().filter(|u| u.text == one.text).count();
            let any = |uses: &Uses| match one.held {
                Some(_) => uses.reads.iter().filter(|r| **r == one.text).count(),
                None => uses.all,
            };
            bad(new) > bad(old) && any(new) > any(old)
        };
        let merged = self.uses(i, MERGED, method).filter(|u| !u.bad.is_empty())?;
        let old = self.uses(i, x, method)?;
        let mut new = merged.bad.clone();
        new.retain(|one| grew(&merged, &old, one));
        if new.is_empty() {
            return None;
        }
        let (base, using) = (self.uses(i, BASE, method)?, self.uses(i, y, method)?);
        let new = new.into_iter().find(|one| grew(&using, &base, one))?;
        Some((new, merged.source))
    }

    /// The uses in version `v` of file `i`; `None` if it can't be judged. For
    /// a `method` these are its calls.
    fn uses(&self, i: usize, v: usize, method: bool) -> Option<Uses<'a>> {
        let f = self.files.get(i)?;
        let src: &'a str = f.src[v];
        if !mentions(src, self.member.unwrap_or(self.name)) {
            return Some(Uses::default());
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        // What the name is here, and the import that says so.
        let import = if i == self.home {
            None
        } else {
            let mut imports = imports(tree, src, self.name)
                .into_iter()
                .filter(|(_, _, source)| self.is_home(f.path, source));
            let import = imports.next();
            if imports.next().is_some() {
                return None;
            }
            import
        };
        let mut uses = match self.member {
            Some(member) => self.property_uses(tree, src, i, (member, method), import)?,
            None => self.function_uses(tree, src, i, import)?,
        };
        uses.source = import.map(|(_, _, source)| source);
        Some(uses)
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

    /// The uses `load().length`, then the reads `v.length` of a `const` that
    /// holds the result; `None` if the name may mean something else
    /// somewhere in the file.
    fn function_uses(
        &self,
        tree: &Tree,
        src: &'a str,
        i: usize,
        import: Option<(usize, &str, &str)>,
    ) -> Option<Uses<'a>> {
        let home = i == self.home;
        let local = match import {
            Some((_, local, _)) => Some(local),
            None => home.then_some(self.name),
        };
        let mut uses = Uses::default();
        let (mut known, mut guarded, mut declared) = (true, false, 0);
        let mut holders: Vec<Receiver<'a>> = Vec::new();
        // The variables that may hold the result, and the member reads of any.
        let mut held: HashSet<&'a str> = HashSet::new();
        let mut reads: Vec<(&'a str, &'a str)> = Vec::new();
        walk(tree, |node| {
            match node.kind() {
                "member_expression" => {
                    uses.all += usize::from(self.is_any_result(node, src, local));
                    let object = node
                        .child_by_field_name("object")
                        .map(inside)
                        .filter(|o| o.kind() == "identifier")
                        .and_then(|o| src.get(o.byte_range()));
                    reads.extend(object.zip(src.get(node.byte_range())));
                    return;
                }
                "variable_declarator" => {
                    held.extend(self.may_hold(node, ("name", "value"), src, local));
                    return;
                }
                "assignment_expression" => {
                    held.extend(self.may_hold(node, ("left", "right"), src, local));
                    return;
                }
                _ => {}
            }
            if !known
                || local.is_none()
                || !matches!(
                    node.kind(),
                    "identifier" | "shorthand_property_identifier_pattern"
                )
                || src.get(node.byte_range()) != local
            {
                return;
            }
            let Some(parent) = node.parent().filter(|_| node.kind() == "identifier") else {
                known = false;
                return;
            };
            known = match parent.kind() {
                "call_expression" => {
                    if is_call(parent) && is_field(parent, "function", node) {
                        if let Some(access) = accessed(parent) {
                            if in_condition(access, src) {
                                uses.in_condition = true;
                            } else if !guarded {
                                uses.bad.extend(use_at(access, src, None));
                            }
                        } else if !guarded {
                            holders.extend(holder(parent, src));
                        }
                    }
                    guarded = guarded || may_check(parent, src);
                    true
                }
                "function_declaration" | "variable_declarator"
                    if is_field(parent, "name", node) =>
                {
                    declared += 1;
                    home && declared == 1 && is_top_level(parent)
                }
                "assignment_expression" => is_field(parent, "right", node),
                "variable_declarator"
                | "import_specifier"
                | "export_specifier"
                | "arguments"
                | "array"
                | "pair"
                | "return_statement"
                | "member_expression"
                | "binary_expression"
                | "ternary_expression"
                | "parenthesized_expression"
                | "type_query" => true,
                _ => false,
            };
        });
        if !known {
            return None;
        }
        reads.retain(|(object, _)| held.contains(object));
        uses.reads = reads.into_iter().map(|(_, access)| access).collect();
        if !holders.is_empty() {
            let (bad, in_condition) = bad_reads(tree, src, None, holders);
            uses.bad.extend(bad);
            uses.in_condition |= in_condition;
        }
        Some(uses)
    }

    /// The variable that the declarator or assignment `node` gives a value
    /// which names the function.
    fn may_hold<'s>(
        &self,
        node: Node,
        (name, value): (&str, &str),
        src: &'s str,
        local: Option<&str>,
    ) -> Option<&'s str> {
        let name = node
            .child_by_field_name(name)
            .filter(|n| n.kind() == "identifier")?;
        let value = node_field(node, value, src)?;
        let named = mentions(value, self.name) || local.is_some_and(|l| mentions(value, l));
        src.get(name.byte_range()).filter(|_| named)
    }

    /// Whether `access` reads a member of the result of anything that may be
    /// the function, whatever module it comes from.
    fn is_any_result(&self, access: Node, src: &str, local: Option<&str>) -> bool {
        let callee = access
            .child_by_field_name("object")
            .filter(|_| !is_optional(access))
            .map(inside)
            .filter(|call| call.kind() == "call_expression")
            .and_then(|call| call.child_by_field_name("function"))
            .map(unwrapped);
        let name = callee.and_then(|callee| match callee.kind() {
            "member_expression" => node_field(callee, "property", src),
            _ => src.get(callee.byte_range()),
        });
        name.is_some() && (name == Some(self.name) || name == local)
    }

    /// The uses `k.s.length`, or `k.run()` of a method; `None` if the
    /// interface's name may mean something else somewhere in the file.
    fn property_uses(
        &self,
        tree: &Tree,
        src: &'a str,
        i: usize,
        (member, method): (&str, bool),
        import: Option<(usize, &str, &str)>,
    ) -> Option<Uses<'a>> {
        let (local, import) = match import {
            Some((id, local, _)) => (local, Some(id)),
            None => (self.name, None),
        };
        let mut uses = Uses::default();
        let mut known = true;
        let mut receivers: Vec<Receiver<'a>> = Vec::new();
        walk(tree, |node| match node.kind() {
            "call_expression" if method => {
                let on_member = is_call(node)
                    && node
                        .child_by_field_name("function")
                        .map(inside)
                        .is_some_and(|f| {
                            f.kind() == "member_expression"
                                && !is_optional(f)
                                && node_field(f, "property", src) == Some(member)
                        });
                uses.all += usize::from(on_member);
            }
            "member_expression" if !method => {
                let on_member = !is_optional(node)
                    && node
                        .child_by_field_name("object")
                        .map(inside)
                        .is_some_and(|o| {
                            o.kind() == "member_expression"
                                && node_field(o, "property", src) == Some(member)
                        });
                uses.all += usize::from(on_member);
            }
            "required_parameter" | "variable_declarator" => {
                receivers.extend(receiver(node, src, local));
            }
            "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
                if known && src.get(node.byte_range()) == Some(local) =>
            {
                // Without an import any mention is of something unknown.
                known = (import.is_some() || i == self.home)
                    && is_class_use(node, import)
                    && !is_extended(node);
            }
            _ => {}
        });
        if !known {
            return None;
        }
        if !receivers.is_empty() && uses.all > 0 {
            (uses.bad, _) = bad_reads(tree, src, Some((member, method)), receivers);
        }
        Some(uses)
    }
}

fn use_at<'a>(node: Node, src: &'a str, held: Option<&'a str>) -> Option<Use<'a>> {
    Some(Use {
        at: node.start_byte(),
        text: src.get(node.byte_range())?,
        held,
    })
}

/// The uses of the property or method `member` of one of `receivers`, or of any
/// member of one that holds the result of the function when `member` is `None`.
/// Also whether there is one of the latter in a condition.
fn bad_reads<'a>(
    tree: &Tree,
    src: &'a str,
    member: Option<(&str, bool)>,
    mut receivers: Vec<Receiver<'a>>,
) -> (Vec<Use<'a>>, bool) {
    // Nodes come in the order they start in, so the receivers in scope are a
    // stack, the innermost last.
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
                let read = match (member, r.held) {
                    (Some(member), _) => read_of(node, src, member),
                    // Already broken before the declaration.
                    (None, Some((end, _))) if at < end => Read::Unknown,
                    (None, _) => read_of_result(node, src),
                };
                match read {
                    Read::Other => {}
                    Read::Bad(access) if innermost && !r.guarded => {
                        r.uses
                            .extend(use_at(access, src, r.held.map(|(_, text)| text)));
                    }
                    Read::InCondition if innermost && !r.guarded => {
                        r.in_condition = true;
                        r.guarded = true;
                    }
                    _ => r.guarded = true,
                }
            }
            innermost = false;
        }
    });
    receivers.retain(|r| r.known);
    let in_condition = receivers.iter().any(|r| r.in_condition);
    let uses = receivers.into_iter().flat_map(|r| r.uses).collect();
    (uses, in_condition)
}

/// What a mention of a receiver does.
enum Read<'t> {
    /// It reads another member.
    Other,
    /// It is the `k` of this `k.s.length`, or of this `k.run()` of a method.
    Bad(Node<'t>),
    /// It is the `v` of `if (v.length)`, where `v` holds the result: as broken,
    /// but not reported.
    InCondition,
    /// Anything else, which may check the property.
    Unknown,
}

fn read_of<'t>(node: Node<'t>, src: &str, (member, method): (&str, bool)) -> Read<'t> {
    let (object, Some(property)) = parenthesized(node) else {
        return Read::Unknown;
    };
    if property.kind() != "member_expression" || !is_field(property, "object", object) {
        return Read::Unknown;
    }
    if node_field(property, "property", src) != Some(member) {
        return Read::Other;
    }
    let access = if method {
        called(property)
    } else {
        accessed(property)
    };
    match access {
        Some(access) if !is_optional(property) && !in_condition(access, src) => Read::Bad(access),
        _ => Read::Unknown,
    }
}

/// What the mention `node` of a variable that holds the result does.
fn read_of_result<'t>(node: Node<'t>, src: &str) -> Read<'t> {
    match accessed(node) {
        // It runs after the body, which may check the variable.
        Some(access) if in_increment(access) => Read::Unknown,
        Some(access) if in_condition(access, src) => Read::InCondition,
        Some(access) => Read::Bad(access),
        None => Read::Unknown,
    }
}

/// Whether `node` is in the `i++` of a `for (;; i++)`, at any depth.
fn in_increment(node: Node) -> bool {
    let mut at = node;
    while let Some(p) = at.parent() {
        if p.kind() == "for_statement" && is_field(p, "increment", at) {
            return true;
        }
        at = p;
    }
    false
}

/// `node` with the parentheses around it, but no `!`, and the parent of that.
fn parenthesized(mut node: Node) -> (Node, Option<Node>) {
    loop {
        match node.parent() {
            Some(p) if p.kind() == "parenthesized_expression" => node = p,
            parent => return (node, parent),
        }
    }
}

/// `node` without the parentheses around it: `(a)` -> `a`.
fn inside(mut node: Node) -> Node {
    while node.kind() == "parenthesized_expression" {
        let Some(inner) = node.named_child(0) else {
            break;
        };
        node = inner;
    }
    node
}

/// The plain call `value()`, without `?.`, `!` or type arguments.
fn called(value: Node) -> Option<Node> {
    let (value, parent) = parenthesized(value);
    parent.filter(|p| {
        is_call(*p)
            && is_field(*p, "function", value)
            && p.child_by_field_name("type_arguments").is_none()
    })
}

/// The `value.length` that reads or calls a member of `value`, without `?.` or
/// `!`, and without writing to it.
fn accessed(value: Node) -> Option<Node> {
    let (value, parent) = parenthesized(value);
    let access = parent.filter(|p| {
        p.kind() == "member_expression" && is_field(*p, "object", value) && !is_optional(*p)
    })?;
    let (target, parent) = outermost(access);
    let written = parent.is_some_and(|p| match p.kind() {
        "assignment_expression" | "augmented_assignment_expression" | "for_in_statement" => {
            is_field(p, "left", target)
        }
        "unary_expression" => p.child(0).is_some_and(|o| o.kind() == "delete"),
        "update_expression"
        | "array_pattern"
        | "object_pattern"
        | "rest_pattern"
        | "pair_pattern"
        | "assignment_pattern"
        | "object_assignment_pattern" => true,
        _ => false,
    });
    (!written).then_some(access)
}

/// Whether `node` is a plain call: no `?.`, and no tagged template.
fn is_call(node: Node) -> bool {
    node.kind() == "call_expression"
        && !is_optional(node)
        && node
            .child_by_field_name("arguments")
            .is_some_and(|a| a.kind() == "arguments")
}

/// Whether `node` is part of a condition, or of an operand of `!`, `&&`, `||`
/// or `??`, at any depth. Also of the type `typeof node`.
fn in_condition(node: Node, src: &str) -> bool {
    let mut at = node;
    while let Some(p) = at.parent() {
        let found = match p.kind() {
            "if_statement" | "while_statement" | "do_statement" | "for_statement"
            | "ternary_expression" => is_field(p, "condition", at),
            "switch_statement" => is_field(p, "value", at),
            "unary_expression" => node_field(p, "operator", src) == Some("!"),
            "binary_expression" => {
                matches!(node_field(p, "operator", src), Some("&&" | "||" | "??"))
            }
            "type_query" => true,
            _ => false,
        };
        if found {
            return true;
        }
        at = p;
    }
    false
}

/// Whether the result of `call` may be checked: in a condition, in a
/// comparison, or by the function it is passed to.
fn may_check(call: Node, src: &str) -> bool {
    in_condition(call, src)
        || outermost(call)
            .1
            .is_some_and(|p| matches!(p.kind(), "binary_expression" | "arguments"))
}

/// Whether the declaration or declarator `node` is at the top level.
fn is_top_level(node: Node) -> bool {
    let declaration = match node.kind() {
        "variable_declarator" => node.parent(),
        _ => Some(node),
    };
    let around = declaration
        .and_then(|d| d.parent())
        .and_then(|p| match p.kind() {
            "export_statement" => p.parent(),
            _ => Some(p),
        });
    around.is_some_and(|p| p.kind() == "program")
}

/// The declaration of the property or method `name` in `interface`. `None`
/// unless it is declared exactly once, and for an accessor or a generic method.
fn declared<'t>(interface: Node<'t>, src: &str, name: &str) -> Option<Node<'t>> {
    let body = interface.child_by_field_name("body")?;
    let mut c = body.walk();
    let mut named = body
        .named_children(&mut c)
        .filter(|m| node_field(*m, "name", src) == Some(name));
    let found = named.next()?;
    let known = match found.kind() {
        "property_signature" => true,
        // `get` and `set` stand before the name.
        "method_signature" => {
            found.child_by_field_name("type_parameters").is_none()
                && found.child(0).is_some_and(|c| is_field(found, "name", c))
        }
        _ => false,
    };
    (named.next().is_none() && known).then_some(found)
}

/// The function `name` at the top level of a file: a `function`, or the one a
/// `const` without a type is. `None` if there is anything else of that name
/// there, as an overload, or if it is async, generic or a generator.
fn top_level_function<'t>(tree: &'t Tree, src: &str, name: &str) -> Option<Node<'t>> {
    let root = tree.root_node();
    let mut found: Option<(Node, Option<Node>)> = None;
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let declaration = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(declaration) = declaration else {
            continue;
        };
        let mut c = declaration.walk();
        let declarators = declaration
            .named_children(&mut c)
            .filter(|d| d.kind() == "variable_declarator");
        for node in std::iter::once(declaration).chain(declarators) {
            if node_field(node, "name", src) == Some(name)
                && found.replace((node, Some(declaration))).is_some()
            {
                return None;
            }
        }
    }
    let (node, declaration) = found?;
    let function = match node.kind() {
        "function_declaration" => node,
        "variable_declarator"
            if node.child_by_field_name("type").is_none()
                && declaration.and_then(|d| node_field(d, "kind", src)) == Some("const") =>
        {
            node.child_by_field_name("value")
                .map(inside)
                .filter(|v| matches!(v.kind(), "arrow_function" | "function_expression"))?
        }
        _ => return None,
    };
    (!has_child(function, "async") && function.child_by_field_name("type_parameters").is_none())
        .then_some(function)
}

/// The types that make up `written`, a union or a single type.
fn union_members(written: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut left = vec![written];
    while let Some(node) = left.pop() {
        if matches!(node.kind(), "union_type" | "parenthesized_type") {
            let mut c = node.walk();
            left.extend(
                node.named_children(&mut c)
                    .filter(|n| n.kind() != "comment"),
            );
        } else {
            out.push(node);
        }
    }
    out
}

fn is_nullish(node: Node, src: &str) -> bool {
    node.kind() == "literal_type"
        && matches!(src.get(node.byte_range()), Some("undefined" | "null"))
}

/// Whether the type `node` is certainly not `any`, nor may be `undefined` or
/// `null` itself.
fn is_known_type(node: Node, tree: &Tree, src: &str) -> bool {
    let text = src.get(node.byte_range());
    match node.kind() {
        "predefined_type" => {
            matches!(text, Some("string" | "number" | "boolean" | "symbol"))
        }
        "literal_type" => !is_nullish(node, src),
        "array_type" | "tuple_type" => true,
        "type_identifier" => text
            .and_then(|name| top_level_class(tree, src, name))
            .is_some_and(|(class, _)| class.child_by_field_name("type_parameters").is_none()),
        _ => false,
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the merged text of some file of the merge may be a TypeScript
/// config. Such texts come without a path.
fn may_be_config(text: &str) -> bool {
    ["\"compilerOptions\"", "\"extends\"", "\"include\""]
        .iter()
        .any(|key| text.contains(key))
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The `tsconfig.json` files above the files with a finding.
struct Configs<'r> {
    repo: &'r dyn RepoFiles,
    /// Those the repository has.
    listed: HashSet<String>,
    /// The text of each that can be read.
    texts: HashMap<String, String>,
}

/// What a config says, by itself or through what it extends.
#[derive(Clone, Copy, Default)]
struct Strictness {
    strict: Option<bool>,
    null_checks: Option<bool>,
}

impl<'r> Configs<'r> {
    /// `None` if the repository can't list its files.
    fn of<'p>(repo: &'r dyn RepoFiles, users: impl Iterator<Item = &'p str>) -> Option<Self> {
        let listed = repo.files_named(&["tsconfig.json".to_string()])?;
        // Also those it doesn't list: `yonk check` then adds one that only
        // the other branch has to the merge's files.
        let mut paths = BTreeSet::new();
        for user in users {
            paths.extend(configs_above(user));
        }
        let paths: Vec<String> = paths.into_iter().collect();
        let read = repo.read(&paths);
        let texts = paths
            .into_iter()
            .zip(read)
            .filter_map(|(path, text)| Some((path, text?)))
            .collect();
        Some(Configs {
            repo,
            listed: listed.into_iter().collect(),
            texts,
        })
    }

    /// Whether the nearest config above `user` certainly turns on
    /// `strictNullChecks`.
    fn is_strict(&self, user: &str) -> bool {
        let nearest = configs_above(user)
            .into_iter()
            .find(|path| self.listed.contains(path) || self.texts.contains_key(path));
        let read = || {
            let path = nearest?;
            let text = self.texts.get(&path)?;
            let mut left = MAX_CONFIGS;
            self.strictness(&path, text, MAX_DEPTH, &mut left)
        };
        read().is_some_and(|s| s.null_checks.or(s.strict) == Some(true))
    }

    /// What the config at `path` says; `None` if in doubt. Recursive, but at
    /// most `depth` deep, and `left` is how many more configs may be read.
    fn strictness(
        &self,
        path: &str,
        text: &str,
        depth: usize,
        left: &mut usize,
    ) -> Option<Strictness> {
        let (own, extends) = read_config(text)?;
        if own.null_checks.is_some() {
            return Some(own); // Nothing it extends can change that.
        }
        let mut merged = Strictness::default();
        for base in extends {
            let depth = depth.checked_sub(1)?;
            *left = left.checked_sub(1)?;
            // Of `references` nothing is wanted, so only this value is passed.
            let links = tsconfig_links(path, &format!("{{\"extends\": \"{base}\"}}"));
            let [paths] = &links[..] else {
                return None;
            };
            // The first that exists wins.
            let (base, text) = paths
                .iter()
                .zip(self.repo.read(paths))
                .find_map(|(path, text)| Some((path, text?)))?;
            let base = self.strictness(base, &text, depth, left)?;
            merged.strict = base.strict.or(merged.strict);
            merged.null_checks = base.null_checks.or(merged.null_checks);
        }
        merged.strict = own.strict.or(merged.strict);
        Some(merged)
    }
}

/// The paths a `tsconfig.json` for the file `user` may have, the nearest first.
fn configs_above(user: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut dir = dir_of(user);
    while !dir.is_empty() {
        out.push(format!("{dir}/tsconfig.json"));
        dir = dir_of(dir);
    }
    out.push("tsconfig.json".to_string());
    out
}

/// What the config `text` itself says, and what it extends. `None` if it can't
/// be read. Configs may have comments and trailing commas, as TypeScript has.
fn read_config(text: &str) -> Option<(Strictness, Vec<String>)> {
    if text.len() > MAX_FILE_BYTES {
        return None;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let src = format!("(\n{text}\n)");
    let tree = parse_with_tree(Language::TypeScript, &src).ok()?.tree;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    // `({..})` alone: one statement, one expression, one object.
    let object = only_child(only_child(only_child(root)?)?)?;
    let mut own = Strictness::default();
    let mut extends = Vec::new();
    for (key, value) in pairs(object, &src)? {
        match key {
            "compilerOptions" => {
                own = Strictness::default();
                for (key, value) in pairs(value, &src)? {
                    let option = match key {
                        "strict" => &mut own.strict,
                        "strictNullChecks" => &mut own.null_checks,
                        _ => continue,
                    };
                    *option = match value.kind() {
                        "true" => Some(true),
                        "false" => Some(false),
                        _ => return None,
                    };
                }
            }
            "extends" => {
                let mut c = value.walk();
                let values = match value.kind() {
                    "array" => value
                        .named_children(&mut c)
                        .filter(|n| n.kind() != "comment")
                        .collect(),
                    _ => vec![value],
                };
                extends = values
                    .into_iter()
                    .map(|v| json_string(v, &src).map(str::to_string))
                    .collect::<Option<_>>()?;
            }
            _ => {}
        }
    }
    Some((own, extends))
}

/// The only named child of `node` but for comments.
fn only_child(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let mut children = node
        .named_children(&mut c)
        .filter(|n| n.kind() != "comment");
    let only = children.next()?;
    children.next().is_none().then_some(only)
}

/// The keys and values of the object literal `object`, if it may be JSON.
fn pairs<'t, 's>(object: Node<'t>, src: &'s str) -> Option<Vec<(&'s str, Node<'t>)>> {
    if object.kind() != "object" {
        return None;
    }
    let mut c = object.walk();
    let mut out = Vec::new();
    for pair in object.named_children(&mut c) {
        match pair.kind() {
            "comment" => {}
            "pair" => out.push((
                json_string(pair.child_by_field_name("key")?, src)?,
                pair.child_by_field_name("value")?,
            )),
            _ => return None,
        }
    }
    Some(out)
}

/// The value of the string `node` with double quotes, without escapes.
fn json_string<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    plain_string(node, src).filter(|_| {
        src.get(node.byte_range())
            .is_some_and(|text| text.starts_with('"'))
    })
}

/// The receiver that the parameter or declarator `node` declares, if it is a
/// plain name annotated with exactly `class`.
fn receiver<'a>(node: Node, src: &'a str, class: &str) -> Option<Receiver<'a>> {
    let class = annotated(node, "type")
        .filter(|t| t.kind() == "type_identifier" && src.get(t.byte_range()) == Some(class));
    class?;
    let (name, scope) = if node.kind() == "variable_declarator" {
        // Not `var`, which outlives its block.
        let declaration = node
            .parent()
            .filter(|d| d.kind() == "lexical_declaration")?;
        (node.child_by_field_name("name")?, block_of(declaration)?)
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
        known: true,
        guarded: false,
        in_condition: false,
        held: None,
        uses: Vec::new(),
    })
}

/// The variable `v` of `const v = load()`, where `call` is all of its value and
/// it has no type of its own.
fn holder<'a>(call: Node, src: &'a str) -> Option<Receiver<'a>> {
    // Not of `load()!`, which is never `undefined`.
    let (value, parent) = parenthesized(call);
    let declarator = parent.filter(|p| {
        p.kind() == "variable_declarator"
            && is_field(*p, "value", value)
            && p.child_by_field_name("type").is_none()
    })?;
    let name = declarator
        .child_by_field_name("name")
        .filter(|n| n.kind() == "identifier")?;
    let declaration = declarator.parent().filter(|d| {
        d.kind() == "lexical_declaration" && node_field(*d, "kind", src) == Some("const")
    })?;
    Some(Receiver {
        name: src.get(name.byte_range())?,
        declared: name.id(),
        scope: block_of(declaration)?.byte_range(),
        known: true,
        guarded: false,
        in_condition: false,
        held: Some((declarator.end_byte(), src.get(declarator.byte_range())?)),
        uses: Vec::new(),
    })
}

/// The block or file that is the scope of the `let` or `const` `declaration`;
/// `None` for one in the header of a `for` or in a `case`.
fn block_of(declaration: Node) -> Option<Node> {
    let around = match declaration.parent()? {
        e if e.kind() == "export_statement" => e.parent()?,
        around => around,
    };
    Some(around).filter(|a| matches!(a.kind(), "statement_block" | "program"))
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

/// Source text as a message shows it: on one line, and cut if it is long.
fn snippet(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_SNIPPET) {
        Some((end, _)) => format!("{}...", line.get(..end).unwrap_or_default()),
        None => line,
    }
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

/// Whether `node`, the name of an interface, is what another one extends.
fn is_extended(node: Node) -> bool {
    node.parent()
        .is_some_and(|p| p.kind() == "extends_type_clause")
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

/// Each `import { class }` or `import { class as local }`: the specifier's id,
/// the local name and the module.
fn imports<'a>(tree: &Tree, src: &'a str, class: &str) -> Vec<(usize, &'a str, &'a str)> {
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
                    out.extend(local.map(|l| (spec.id(), l, source)));
                }
            }
        }
    }
    out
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

/// Whether the module exports its own `name` under that name.
fn exports(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter(|n| {
            n.kind() == "export_statement"
                && n.child_by_field_name("source").is_none()
                && !has_child(*n, "default")
        })
        .any(|statement| {
            let mut c = statement.walk();
            let found = statement.named_children(&mut c).any(|part| {
                let item = match part.kind() {
                    "function_declaration" | "class_declaration" | "abstract_class_declaration" => {
                        return node_field(part, "name", src) == Some(name)
                    }
                    "lexical_declaration" => "variable_declarator",
                    "export_clause" => "export_specifier",
                    _ => return false,
                };
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == item
                        && n.child_by_field_name("alias").is_none()
                        && node_field(n, "name", src) == Some(name)
                });
                found
            });
            found
        });
    found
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
    use std::cell::Cell;

    #[test]
    fn return_types_are_read_from_the_text() {
        for (text, want) in [
            ("function f(): string { return null }", Some("string")),
            (
                "export function f(): string | null {}",
                Some("string | null"),
            ),
            ("function f(a = \")\", b = g(1)): string {}", Some("string")),
            ("function f(/* ) */ a: string): string {}", Some("string")),
            ("const f = (a: () => void): null => null;", Some("null")),
            ("const f = function (): 'a{' | null {}", Some("'a{' | null")),
            (
                "function f(): { a: null } | null {}",
                Some("{ a: null } | null"),
            ),
            ("function f(): [null, {}] {}", Some("[null, {}]")),
            ("function f(): 'é' {}", Some("'é'")),
            ("function f() { return undefined }", None),
            ("const f: () => null = () => null;", None),
            ("const f = null;", None),
            ("function f(): string", None),
            ("function f(a: 'never closed", None),
            ("function f(a /* never closed", None),
            (")", None),
            ("", None),
        ] {
            assert_eq!(return_text(text).map(str::trim), want, "{text}");
        }
    }

    #[test]
    fn optional_properties_are_read_from_the_text() {
        for (text, want) in [
            ("s: string;", Some(false)),
            ("s?: string;", Some(true)),
            ("s /* ? */ : string", Some(false)),
            ("// s:\n  s ? : string", Some(true)),
            ("readonly s: string", Some(false)),
            ("readonly s?: string", Some(true)),
            ("s(): string", None),
            ("s?(): string", None),
            ("s2?: string", None),
            ("s", None),
            ("/* never closed", None),
            ("", None),
        ] {
            assert_eq!(is_optional_text(text, "s"), want, "{text}");
        }
        assert_eq!(is_optional_text("readonly?: 1", "readonly"), Some(true));
        assert_eq!(is_optional_text("readonly: 1", "readonly"), Some(false));
    }

    #[test]
    fn optional_methods_are_read_from_the_text() {
        for (text, want) in [
            ("run(): string;", Some(false)),
            ("run?(): string;", Some(true)),
            ("run(a?: string): void", Some(false)),
            ("run /* ? */ (): string", Some(false)),
            ("// run:\n  run ? (): string", Some(true)),
            ("run", None),
            ("run?", None),
            ("run: () => string", None),
            ("run?: () => string", None),
            ("run<T>(): T", None),
            ("run?<T>(): T", None),
            ("run2?(): string", None),
            ("get run(): string", None),
            ("run /* never closed", None),
            ("run? /* never closed", None),
            ("/* never closed", None),
            ("", None),
        ] {
            assert_eq!(is_optional_method_text(text, "run"), want, "{text}");
        }
    }

    /// A strict project that counts how often it is asked.
    #[derive(Default)]
    struct Strict(Cell<usize>);

    impl RepoFiles for Strict {
        fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
            self.0.set(self.0.get() + 1);
            Some(names.to_vec())
        }

        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            self.0.set(self.0.get() + 1);
            let config = r#"{"compilerOptions": {"strict": true}}"#;
            let text = |p: &String| (p == "tsconfig.json").then(|| config.to_string());
            paths.iter().map(text).collect()
        }
    }

    /// The most source bytes parsed again at once while the check runs, how
    /// often it asks the repository, and how much it finds. `a.ts` changes from
    /// `before` to `after`, and the other side adds `user` as `b.ts`.
    fn cost(before: &str, after: &str, user: &str) -> (usize, usize, usize) {
        let files: Vec<_> = [
            FileVersions {
                path: "a.ts",
                base: before,
                ours: after,
                theirs: before,
                merged: after,
            },
            FileVersions {
                path: "b.ts",
                base: "",
                ours: "",
                theirs: user,
                merged: user,
            },
        ]
        .iter()
        .map(|f| analyze_file(f, false).unwrap())
        .collect();
        let repo = Strict::default();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], Some(&repo), &mut out));
        (peak, repo.0.get(), out.len())
    }

    #[test]
    fn no_tree_or_config_is_read_unless_a_value_became_nullable() {
        const LOAD: &str = "import { load } from './a';\nexport const n = load().length;\n";
        const HELD: &str =
            "import { load } from './a';\nconst v = load();\nexport const n = v.length;\n";
        const K: &str =
            "import { K } from './a';\nexport function u(k: K) {\n  return k.s.length;\n}\n";
        let load = |returns: &str, value: &str| {
            format!("export function load(): {returns} {{\n  return {value};\n}}\n")
        };
        let arrow =
            |returns: &str, value: &str| format!("export const load = (): {returns} => {value};\n");
        let split = |s: &str, t: &str| format!("export interface K {{\n  {s};\n  {t};\n}}\n");
        let line = |s: &str, t: &str| format!("export interface K {{ {s}; {t} }}\n");
        let (string, nullable) = ("string", "string | undefined");
        let (s, optional) = ("s: string", "s?: string");
        for (before, after, user, want) in [
            // Only a body or another type changed.
            (
                load(string, "'x'"),
                load(string, "f(null, undefined)"),
                LOAD,
                0,
            ),
            (
                load(string, "'x'"),
                load(string, "f(null, undefined)"),
                HELD,
                0,
            ),
            (load(string, "'x'"), load("number", "null"), LOAD, 0),
            (arrow(string, "'x'"), arrow(string, "g(null)"), LOAD, 0),
            (load(nullable, "'x'"), load(nullable, "undefined"), LOAD, 0),
            (split(s, "t: 1"), split(s, "t: 2"), K, 0),
            (split(s, "t: 1"), split(s, "t?: 1"), K, 0),
            (line(s, "t: 1"), line(s, "t: 2 | null"), K, 0),
            // The counter does see the trees when there is something to find.
            (load(string, "'x'"), load(nullable, "'x'"), LOAD, 1),
            (load(string, "'x'"), load(nullable, "'x'"), HELD, 1),
            (arrow(string, "'x'"), arrow(nullable, "'x'"), LOAD, 1),
            (split(s, "t: 1"), split(optional, "t: 1"), K, 1),
            (line(s, "t: 1"), line(optional, "t: 1"), K, 1),
        ] {
            let (peak, asked, found) = cost(&before, &after, user);
            assert_eq!(found, want, "{after}");
            // One tree at a time, and one listing and one read.
            let largest = after.len().max(before.len()).max(user.len());
            assert_eq!((peak, asked), (want * largest, want * 2), "{after}");
            // Nor is any read when the other side names neither.
            let got = cost(&before, &after, "export const g = 1;\n");
            assert_eq!(got, (0, 0, 0), "{after}");
        }
    }

    #[test]
    fn configs_are_read_like_typescript_does() {
        let on = |strict, null_checks| {
            Some(Strictness {
                strict,
                null_checks,
            })
        };
        for (text, want) in [
            ("{}", on(None, None)),
            ("\u{feff}{\"compilerOptions\": {\"strict\": true}}", on(Some(true), None)),
            (
                "// a\n{\"compilerOptions\": {\"strict\": true, /* b */ \"strictNullChecks\": false,},}",
                on(Some(true), Some(false)),
            ),
            ("{\"strict\": true}", on(None, None)),
            ("{\"compilerOptions\": {\"strict\": \"true\"}}", None),
            ("{\"compilerOptions\": {strict: true}}", None),
            ("{\"compilerOptions\": {\"strict\": true}", None),
            ("{\"extends\": 1}", None),
            ("{}); ({}", None),
            ("[]", None),
            ("", None),
        ] {
            let read = read_config(text).map(|(own, _)| (own.strict, own.null_checks));
            assert_eq!(read, want.map(|s| (s.strict, s.null_checks)), "{text}");
        }
    }
}
