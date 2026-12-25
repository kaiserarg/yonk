//! Part of check 5, [`FindingKind::MissingField`]: one side adds a field to a
//! Rust struct, or to an enum variant with named fields, and the other adds a
//! pattern that lists the old fields and has no `..` (`let P { x } = p`,
//! `E::A { x } =>`). Git merges this cleanly, but the result does not compile
//! (`E0027`, pattern does not mention field).
//!
//! # What counts
//!
//! A struct or enum is followed when every version of the merge defines its
//! name once, in the same place. A field counts as added when one side and the
//! merged text have it, and base and the other side don't. A file is reported
//! when its merged text has a pattern that leads to the type and lists exactly
//! the other side's fields, and that side has more such patterns there than
//! base. The side that added the field must have no pattern without it, in any
//! file: otherwise it was broken before the merge, or misread here. Each side
//! is looked at on its own, as each may add a field.
//!
//! The pattern may be anywhere (`let`, `match`, `if let`, a parameter, inside
//! another pattern) and start with `Self`, a full path, or a name that one
//! plain `use` binds, also with `as`.
//!
//! # What is left out
//!
//! The finding can reject a clean merge, so anything unclear is left out: a
//! union (its patterns name one field), a type (or a module around it) under
//! `#[cfg]` or an attribute not known to leave it alone, a struct or variant
//! with a field under `#[cfg]`, a variant under `#[cfg]` or defined twice, any
//! `#[path]` in the merge, and a type that an unreadable file mentions. So is
//! a type reached through a glob import, `use super::*` included: a macro call
//! may define its name, which shadows the glob. For the same reason a name is
//! not followed out of a function with a macro call as a statement, unless the
//! call is one of [`NO_ITEMS`]. A macro call next to a plain `use` or to the
//! type itself is no problem: defining the name again would not compile.
//!
//! Known misses: a type reached through an alias or a re-export; a name bound
//! by the same `use` as a `super::*` (`use super::{*, P}`); an import inside a
//! function; a variant imported by name (`use E::A`); `a::P { x }` after
//! `use crate::a`; a path with generic arguments (`E::<u8>::A { x }`); a
//! macro's arguments (`matches!(e, E::A { x })`); and a pattern that also names
//! a field the other side removed or renamed.
//!
//! # Cost
//!
//! One text scan for the fields of structs and enums in the files a side
//! changed. Only when a type of the base gained a field on one side, and the
//! other side changed a file with its name: one walk of each version of the
//! files with that name for the definitions, then of the merged ones for the
//! patterns, and then, only if one is stale, of the other versions.

use super::paths_rust::{
    children, field_text, name, scope, segments, text, At, Home, Names, Resolver, RustFile,
    Target as Strict, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tree_sitter::Node;

/// Attributes that neither remove a type nor change its fields.
const HARMLESS: &[&str] = &[
    "allow",
    "clap",
    "deny",
    "deprecated",
    "derive",
    "diesel",
    "doc",
    "expect",
    "forbid",
    "must_use",
    "non_exhaustive",
    "repr",
    "serde",
    "sqlx",
    "strum",
    "warn",
];

/// Macros of the standard library that define no item where they are called.
const NO_ITEMS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "eprint",
    "eprintln",
    "format",
    "matches",
    "panic",
    "print",
    "println",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let mut names = BTreeSet::new();
    for f in rust() {
        for (name, side) in candidates(&f.src) {
            let other = side.other().version();
            if rust().any(|f| f.src[other] != f.src[BASE] && mentions(f.src[other], name)) {
                names.insert(name);
            }
        }
    }
    // What a file that can't be parsed says about a name is unknown.
    names.retain(|name| !opaque.iter().any(|t| mentions(t, name)));
    if names.is_empty() {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    let mut texts = files.iter().flat_map(|f| &f.src).chain(opaque);
    if texts.any(|s| moves_modules(s)) {
        return;
    }
    // `None`: a file can't be parsed again, so its patterns are unknown.
    if let Some(found) = findings(&files, &names) {
        out.extend(found);
    }
}

fn findings(files: &[RustFile], names: &BTreeSet<&str>) -> Option<Vec<Finding>> {
    let targets = targets(files, names)?;
    let changes: Vec<Change> = targets.iter().flat_map(|(n, t)| t.changes(n)).collect();
    let mut out = Vec::new();
    if changes.is_empty() {
        return Some(out);
    }
    let merged = patterns(files, &targets, MERGED)?;
    if !merged.iter().any(|p| changes.iter().any(|c| c.is_stale(p))) {
        return Some(out);
    }
    let base = patterns(files, &targets, BASE)?;
    let ours = patterns(files, &targets, OURS)?;
    let theirs = patterns(files, &targets, THEIRS)?;

    for c in &changes {
        let (side, other) = match c.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if side.iter().any(|p| c.is_broken(p)) {
            continue; // Broken before the merge.
        }
        for (file, f) in files.iter().enumerate() {
            let stale = |p: &&Pattern| p.file == file && c.is_stale(p);
            let Some(added) = merged.iter().find(stale) else {
                continue;
            };
            if other.iter().filter(stale).count() <= base.iter().filter(stale).count() {
                continue;
            }
            let symbol = match c.variant {
                "" => c.name.to_string(),
                variant => format!("{}::{variant}", c.name),
            };
            let fields: Vec<String> = c.added.iter().map(|f| format!("`{f}`")).collect();
            let (s, them) = match fields.len() {
                1 => ("", "it"),
                _ => ("s", "them"),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::MissingField,
                side: Some(c.side),
                message: format!(
                    "{} added field{s} {} to `{symbol}`, but {} added the pattern `{}` \
                     without {them} or `..`",
                    c.side.name(),
                    fields.join(", "),
                    c.side.other().name(),
                    added.text.split_whitespace().collect::<Vec<_>>().join(" "),
                ),
                symbol,
            });
        }
    }
    Some(out)
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Text

/// The fields of each struct (with an empty variant) and enum variant.
type Written<'a> = BTreeMap<(&'a str, &'a str), BTreeSet<&'a str>>;

/// The types of the base that gained a field on a side, and that side, by a
/// look at the text alone. A guess that saves the walks: the trees decide.
fn candidates<'a>(src: &[&'a str; 4]) -> Vec<(&'a str, MergeSide)> {
    let base = src[BASE];
    let mut out = Vec::new();
    if SIDES.iter().all(|s| src[s.version()] == base) {
        return out;
    }
    let before = written(base);
    if before.is_empty() {
        return out;
    }
    for side in SIDES {
        let new = src[side.version()];
        if new == base {
            continue;
        }
        for (key, fields) in written(new) {
            if before.get(&key).is_some_and(|old| !fields.is_subset(old)) {
                out.push((key.0, side));
            }
        }
    }
    out
}

/// The named fields that `src` gives its structs and variants.
fn written(src: &str) -> Written<'_> {
    let mut out = Written::new();
    if !src.contains("struct") && !src.contains("enum") {
        return out;
    }
    let mut tokens = Tokens { src, at: 0 };
    while let Some(token) = tokens.next() {
        let is_enum = match token {
            Token::Word("struct") => false,
            Token::Word("enum") => true,
            _ => continue,
        };
        let Some(Token::Word(name)) = tokens.next() else {
            continue;
        };
        // Past the generics.
        let mut depth = 0usize;
        let open = tokens.find(|t| {
            match t {
                Token::Mark(b'(' | b'[') => depth += 1,
                Token::Mark(b')' | b']') => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && matches!(t, Token::Mark(b'{' | b';'))
        });
        if open != Some(Token::Mark(b'{')) {
            continue;
        }
        // Whose fields come next: the struct's, or an open variant's.
        let mut key = (!is_enum).then_some((name, ""));
        if let Some(key) = key {
            out.entry(key).or_default();
        }
        let fields_at = if is_enum { 2 } else { 1 };
        let mut depth = 1usize;
        let mut last = None;
        for token in tokens.by_ref() {
            match (token, last) {
                (Token::Mark(b'{'), Some(Token::Word(variant))) if is_enum && depth == 1 => {
                    key = Some((name, variant));
                    out.entry((name, variant)).or_default();
                }
                (Token::Mark(b':'), Some(Token::Word(field))) if depth == fields_at => {
                    if let Some(key) = key {
                        out.entry(key).or_default().insert(field);
                    }
                }
                _ => {}
            }
            match token {
                Token::Mark(b'(' | b'[' | b'{') => depth += 1,
                Token::Mark(b')' | b']' | b'}') => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            if is_enum && depth == 1 {
                key = None;
            }
            last = Some(token);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    /// A name, keyword or number, without a raw identifier's `r#`.
    Word(&'a str),
    Mark(u8),
    /// `::`
    Path,
    /// A string or character.
    Literal,
}

/// The tokens of a Rust text without its comments.
struct Tokens<'a> {
    src: &'a str,
    at: usize,
}

impl<'a> Tokens<'a> {
    fn rest(&self) -> &'a str {
        self.src.get(self.at..).unwrap_or_default()
    }

    fn byte(&self, ahead: usize) -> Option<u8> {
        self.src.as_bytes().get(self.at + ahead).copied()
    }

    /// Go past the next `end`, or to the end of the text.
    fn skip_past(&mut self, end: &str) {
        self.at = match self.rest().find(end) {
            Some(i) => self.at + i + end.len(),
            None => self.src.len(),
        };
    }

    /// Go past a block comment; they nest.
    fn skip_block_comment(&mut self) {
        let mut depth = 0usize;
        while let Some(b) = self.byte(0) {
            match (b, self.byte(1)) {
                (b'/', Some(b'*')) => {
                    depth += 1;
                    self.at += 2;
                }
                (b'*', Some(b'/')) => {
                    depth -= 1;
                    self.at += 2;
                    if depth == 0 {
                        return;
                    }
                }
                _ => self.at += 1,
            }
        }
    }

    /// Go past the rest of a string with escapes.
    fn skip_string(&mut self) {
        while let Some(b) = self.byte(0) {
            self.at += if b == b'\\' { 2 } else { 1 };
            if b == b'"' {
                return;
            }
        }
    }

    /// Go past the rest of a character, or only the `'` of a lifetime.
    fn quote(&mut self) -> Token<'a> {
        if self.byte(0) == Some(b'\\') {
            self.at += 2;
            self.skip_past("'");
            return Token::Literal;
        }
        let len = self.rest().chars().next().map_or(0, char::len_utf8);
        if self.byte(len) == Some(b'\'') {
            self.at += len + 1;
            return Token::Literal;
        }
        Token::Mark(b'\'')
    }

    /// Go past the word bytes that come next.
    fn word_bytes(&mut self) -> &'a str {
        let rest = self.rest();
        let len = rest.bytes().position(|b| !in_word(b));
        let word = rest.get(..len.unwrap_or(rest.len())).unwrap_or_default();
        self.at += word.len();
        word
    }

    fn word(&mut self) -> Token<'a> {
        let word = self.word_bytes();
        if !matches!(word, "r" | "br" | "cr") {
            return Token::Word(word);
        }
        let hashes = self.rest().bytes().take_while(|b| *b == b'#').count();
        match self.byte(hashes) {
            Some(b'"') => {
                self.at += hashes + 1;
                self.skip_past(&format!("\"{}", "#".repeat(hashes)));
                Token::Literal
            }
            Some(b) if hashes == 1 && in_word(b) => {
                self.at += 1;
                Token::Word(self.word_bytes())
            }
            _ => Token::Word(word),
        }
    }
}

fn in_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii()
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let b = self.byte(0)?;
            match (b, self.byte(1)) {
                (b'/', Some(b'/')) => self.skip_past("\n"),
                (b'/', Some(b'*')) => self.skip_block_comment(),
                (b':', Some(b':')) => {
                    self.at += 2;
                    return Some(Token::Path);
                }
                _ if b.is_ascii_whitespace() => self.at += 1,
                _ if in_word(b) => return Some(self.word()),
                _ => {
                    self.at += 1;
                    return Some(match b {
                        b'"' => {
                            self.skip_string();
                            Token::Literal
                        }
                        b'\'' => self.quote(),
                        _ => Token::Mark(b),
                    });
                }
            }
        }
    }
}

// ---------------------------------------------------------------- Types

type Fields<'a> = BTreeSet<&'a str>;

/// The fields of each variant, or of the struct itself under an empty name;
/// `None` when they are unclear.
type Shapes<'a> = BTreeMap<&'a str, Option<Fields<'a>>>;

/// A struct or enum that every version defines once, in the same place.
struct Target<'a> {
    home: Home<'a>,
    is_enum: bool,
    shapes: [Shapes<'a>; 4],
}

impl<'a> Versions<'a> for Target<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.home
    }
}

impl<'a> Target<'a> {
    /// The fields each side added to this type, which is called `name`.
    fn changes(&self, name: &'a str) -> Vec<Change<'a>> {
        let mut out = Vec::new();
        for &variant in self.shapes[BASE].keys() {
            let fields = |v: usize| self.shapes[v].get(variant)?.as_ref();
            let (Some(base), Some(merged)) = (fields(BASE), fields(MERGED)) else {
                continue;
            };
            for side in SIDES {
                let (Some(new), Some(old)) =
                    (fields(side.version()), fields(side.other().version()))
                else {
                    continue;
                };
                let added: Fields = new
                    .intersection(merged)
                    .filter(|f| !base.contains(*f) && !old.contains(*f))
                    .copied()
                    .collect();
                // A pattern that names a removed field is another break.
                if !added.is_empty() && old.is_subset(merged) {
                    out.push(Change {
                        name,
                        variant,
                        side,
                        added,
                        old: old.clone(),
                    });
                }
            }
        }
        out
    }
}

/// Fields that only `side` added to a struct or variant.
struct Change<'a> {
    name: &'a str,
    /// Empty for a struct.
    variant: &'a str,
    side: MergeSide,
    added: Fields<'a>,
    /// All fields on the other side.
    old: Fields<'a>,
}

impl Change<'_> {
    fn is_of(&self, p: &Pattern) -> bool {
        p.name == self.name && p.variant == self.variant
    }

    /// Whether `p` fits the other side's fields, and so lacks the added ones.
    fn is_stale(&self, p: &Pattern) -> bool {
        self.is_of(p) && p.fields.iter().eq(&self.old)
    }

    /// Whether `p` lacks a field that `side` added.
    fn is_broken(&self, p: &Pattern) -> bool {
        self.is_of(p) && self.added.iter().any(|f| !p.fields.contains(f))
    }
}

/// One definition: its file, the inline modules around it, whether it is an
/// enum, and its fields.
type Definition<'a> = (usize, Vec<&'a str>, bool, Shapes<'a>);

/// The types out of `names` that every version defines once, in the same
/// place; `None` when a file can't be parsed again.
fn targets<'a>(
    files: &[RustFile<'_, 'a>],
    names: &BTreeSet<&str>,
) -> Option<BTreeMap<&'a str, Target<'a>>> {
    // By version; `None` for a definition we can't use.
    type Definitions<'a> = [Vec<Option<Definition<'a>>>; 4];
    let mut found: BTreeMap<&'a str, Definitions<'a>> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !names.iter().any(|n| mentions(src, n)) {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if !matches!(
                    node.kind(),
                    "struct_item" | "enum_item" | "union_item" | "type_item" | "trait_item"
                ) {
                    return;
                }
                if let Some(name) = name(node, "name", src).filter(|n| names.contains(n)) {
                    found.entry(name).or_default()[v].push(definition(node, src, file));
                }
            });
        }
    }
    let mut out = BTreeMap::new();
    for (name, definitions) in found {
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = definitions.map(only) else {
            continue;
        };
        let same = |d: &Definition| d.0 == base.0 && d.1 == base.1 && d.2 == base.2;
        if ![&ours, &theirs, &merged].into_iter().all(same) {
            continue;
        }
        let (file, scope, is_enum, shapes) = base;
        let target = Target {
            home: Home { file, scope },
            is_enum,
            shapes: [shapes, ours.3, theirs.3, merged.3],
        };
        out.insert(name, target);
    }
    Some(out)
}

/// The one usable definition of a version.
fn only(mut definitions: Vec<Option<Definition>>) -> Option<Definition> {
    match definitions.len() {
        1 => definitions.pop()?,
        _ => None,
    }
}

/// Read the struct or enum `item`; `None` when it is something else, is inside
/// a function, or may be compiled out or rewritten.
fn definition<'a>(item: Node, src: &'a str, file: usize) -> Option<Definition<'a>> {
    let is_enum = match item.kind() {
        "struct_item" => false,
        "enum_item" => true,
        _ => return None,
    };
    let (scope, false) = scope(item, src)? else {
        return None; // Inside a function.
    };
    if !always_there(item, src) {
        return None;
    }
    let body = item.child_by_field_name("body");
    let mut shapes = Shapes::new();
    if !is_enum {
        shapes.insert("", body.and_then(|b| fields(b, src)));
        return Some((file, scope, is_enum, shapes));
    }
    let mut cfg = false;
    for child in children(body?) {
        match child.kind() {
            "attribute_item" => cfg |= is_cfg(child, src),
            "enum_variant" => {
                let shape = child
                    .child_by_field_name("body")
                    .filter(|_| !cfg)
                    .and_then(|b| fields(b, src));
                shapes
                    .entry(name(child, "name", src)?)
                    // Two of one name: which one is built is unclear.
                    .and_modify(|s| *s = None)
                    .or_insert(shape);
                cfg = false;
            }
            _ => {}
        }
    }
    Some((file, scope, is_enum, shapes))
}

/// The named fields in `body`; `None` for a tuple, or if one may be compiled
/// out.
fn fields<'a>(body: Node, src: &'a str) -> Option<Fields<'a>> {
    if body.kind() != "field_declaration_list" {
        return None;
    }
    let mut out = Fields::new();
    for child in children(body) {
        match child.kind() {
            "attribute_item" if is_cfg(child, src) => return None,
            "field_declaration" => {
                out.insert(name(child, "name", src)?);
            }
            _ => {}
        }
    }
    Some(out)
}

/// The path of an attribute (`serde`, `cxx::bridge`).
fn attribute<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    text(n.named_child(0)?.named_child(0)?, src)
}

/// Whether an attribute may remove what it is on; so may an unreadable one.
fn is_cfg(n: Node, src: &str) -> bool {
    !matches!(attribute(n, src), Some(a) if a != "cfg" && a != "cfg_attr")
}

/// Whether `item` and the modules around it have only [`HARMLESS`]
/// attributes: no `#[cfg]`, and no macro that may rewrite it.
fn always_there(item: Node, src: &str) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item"
                && !attribute(a, src).is_some_and(|path| HARMLESS.contains(&path))
            {
                return false;
            }
            above = a.prev_sibling();
        }
        // `#![cfg(..)]` in a file or an inline module.
        if matches!(n.kind(), "source_file" | "declaration_list")
            && children(n)
                .into_iter()
                .any(|c| c.kind() == "inner_attribute_item" && is_cfg(c, src))
        {
            return false;
        }
        next = n.parent();
    }
    true
}

// ---------------------------------------------------------------- Patterns

/// A pattern without `..` that leads to a target.
struct Pattern<'a> {
    file: usize,
    /// The target's name.
    name: &'a str,
    /// Empty for a struct.
    variant: &'a str,
    /// Sorted, as in [`Fields`].
    fields: Vec<&'a str>,
    text: &'a str,
}

/// The patterns of `targets` in version `v`, in source order by file; `None`
/// when a file can't be parsed again.
fn patterns<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &BTreeMap<&'a str, Target<'a>>,
    v: usize,
) -> Option<Vec<Pattern<'a>>> {
    let resolver = Resolver::new(files, targets);
    let mut out = Vec::new();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !targets.keys().any(|n| mentions(src, n)) {
            continue;
        }
        let mut names = Names::new(Strict::Enum);
        // `Names` leaves enums out, but one may hide an import's `as` name.
        let mut enums = HashSet::new();
        // The `use` declarations inside functions.
        let mut local_uses = Vec::new();
        let mut found = Vec::new();
        let tree = f.trees[v].get()?;
        walk(&tree, |node| {
            match node.kind() {
                // Every type with a target's name is the target ([`targets`]).
                "struct_item" | "enum_item"
                    if name(node, "name", src).is_some_and(|n| targets.contains_key(n)) =>
                {
                    return;
                }
                "enum_item" => enums.extend(name(node, "name", src)),
                "struct_pattern" => found.push(node),
                "use_declaration" if !matches!(scope(node, src), Some((_, false))) => {
                    local_uses.extend(text(node, src));
                }
                // `Names` would follow `use super::*`.
                "use_declaration"
                    if text(node, src).is_some_and(|u| u.contains('*') && mentions(u, "super")) =>
                {
                    return;
                }
                _ => {}
            }
            names.add(node, src);
        });
        for node in found {
            let Some((path, fields)) = read(node, src) else {
                continue;
            };
            let (Some((scope, nested)), Some(text)) = (scope(node, src), text(node, src)) else {
                continue;
            };
            let at = At {
                v,
                file,
                names: &names,
                scope,
                nested,
            };
            let own = path.first() == Some(&"Self");
            // The path, and the node whose place decides what it leads to.
            let (path, from) = if own {
                let Some((item, ty)) = self_type(node, src) else {
                    continue;
                };
                let rest = path.get(1..).unwrap_or_default();
                ([segments(ty).as_slice(), rest].concat(), item)
            } else {
                (path, node)
            };
            let rooted = matches!(path.first(), Some(&("crate" | "self" | "super")));
            if nested && !rooted && macro_may_define(from, src) {
                continue;
            }
            // Whether something in a function may take the path's first name,
            // which `Names` does not tell for a module or a variant.
            let hidden = |path: &[&str], is_enum: bool| match path {
                [one] if enums.contains(one) => true,
                _ if own || !nested => false,
                [_] => !is_enum && local_uses.iter().any(|u| u.contains('*')),
                [first, ..] => {
                    !matches!(*first, "crate" | "self" | "super")
                        && local_uses
                            .iter()
                            .any(|u| u.contains('*') || mentions(u, first))
                }
                [] => true,
            };
            let resolve = |path: &[&'a str], is_enum: bool| {
                let name = resolver.resolve(path, &at)?;
                let kind = targets.get(name)?.is_enum;
                (kind == is_enum && !hidden(path, is_enum)).then_some(name)
            };
            let target = resolve(&path, false).map(|name| (name, "")).or_else(|| {
                let (variant, path) = path.split_last()?;
                Some((resolve(path, true)?, *variant))
            });
            if let Some((name, variant)) = target {
                out.push(Pattern {
                    file,
                    name,
                    variant,
                    fields,
                    text,
                });
            }
        }
    }
    Some(out)
}

/// The path and the sorted fields of a `struct_pattern`; `None` if it has a
/// `..`.
fn read<'a>(node: Node, src: &'a str) -> Option<(Vec<&'a str>, Vec<&'a str>)> {
    let path = segments(field_text(node, "type", src)?);
    let mut fields = Vec::new();
    for child in children(node) {
        match child.kind() {
            "remaining_field_pattern" => return None,
            "field_pattern" => fields.push(name(child, "name", src)?),
            _ => {}
        }
    }
    fields.sort_unstable();
    Some((path, fields))
}

/// Whether a macro call in a block around `node` may define an item there,
/// which would hide what the module binds.
fn macro_may_define(node: Node, src: &str) -> bool {
    let mut parent = node.parent();
    while let Some(n) = parent {
        if n.kind() == "block" && children(n).into_iter().any(|c| defines_items(c, src)) {
            return true;
        }
        parent = n.parent();
    }
    false
}

/// Whether `statement` is a macro call that may expand to items.
fn defines_items(statement: Node, src: &str) -> bool {
    let call = match statement.kind() {
        "expression_statement" => statement.named_child(0),
        _ => Some(statement),
    };
    call.is_some_and(|c| {
        c.kind() == "macro_invocation"
            && !field_text(c, "macro", src).is_some_and(|m| NO_ITEMS.contains(&m))
    })
}

/// The `impl` around `node`, and its type as written, without its generics.
fn self_type<'t, 'a>(node: Node<'t>, src: &'a str) -> Option<(Node<'t>, &'a str)> {
    let mut parent = node.parent();
    while let Some(n) = parent {
        match n.kind() {
            "impl_item" => {
                let ty = n.child_by_field_name("type")?;
                let ty = match ty.kind() {
                    "generic_type" => ty.child_by_field_name("type")?,
                    _ => ty,
                };
                return Some((n, text(ty, src)?));
            }
            // `Self` is something else there.
            "trait_item" | "enum_item" | "struct_item" | "union_item" => return None,
            _ => parent = n.parent(),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// What [`written`] finds, as `P: x y` and `E::A: x`.
    fn shown(src: &str) -> Vec<String> {
        let show = |((name, variant), fields): ((&str, &str), Fields)| {
            let colons = if variant.is_empty() { "" } else { "::" };
            let fields: Vec<&str> = fields.into_iter().collect();
            format!("{name}{colons}{variant}: {}", fields.join(" "))
        };
        written(src).into_iter().map(show).collect()
    }

    #[test]
    fn fields_are_read_from_the_text() {
        for (src, want) in [
            ("pub struct P { pub x: i32, y: a::B }", &["P: x y"][..]),
            ("struct P {}", &["P: "]),
            ("struct r#P { r#type: u8 }", &["P: type"]),
            ("struct é { ü: u8 }", &["é: ü"]),
            ("struct P<'a, T: Fn([u8; 2]) -> u8> where T: X { x: &'a T }", &["P: x"]),
            ("struct P { x: fn(a: u8) -> [u8; { 1 }], y: ::a::B }", &["P: x y"]),
            ("struct P { #[x(a: 1, b = \"}\")] x: u8 }", &["P: x"]),
            ("struct P { /* } a: /* */ b: */ x: u8, // } c: u8\n y: u8 }", &["P: x y"]),
            ("fn f() { \"struct Q { a: u8 }\"; '{'; '\\''; b'\"'; r#\"\"{\"#; } struct P { x: u8 }", &["P: x"]),
            ("enum E { A { x: i32 }, B, C(u8), D {} }", &["E::A: x", "E::D: "]),
            ("enum E { #[x { a: 1 }] A { x: F<{ 1 }>, y: u8 }, B = { 1 } }", &["E::A: x y"]),
            ("struct P { x: u8", &["P: x"]),
            ("struct P { x: \"é", &["P: x"]),
            ("struct P { x: u8 /* é", &["P: x"]),
            ("struct S; struct T(u8, [u8; 2]); struct P { x: u8 }", &["P: x"]),
        ] {
            assert_eq!(shown(src), want, "{src}");
        }
        for src in [
            "",
            "struct",
            "struct P",
            "struct P;",
            "struct P(u8);",
            "struct P<",
            "enum E",
            "enum E {",
            "enum E { A }",
            "struct $name { x: u8 }",
            "structP { x: u8 }",
            "my_struct P { x: u8 }",
            "// struct P { x: u8 }",
            "/* struct P { x: u8 }",
            "\"struct P { x: u8 }\\",
            "struct '\\",
            "struct 'é",
            "struct r#",
        ] {
            assert_eq!(shown(src), [""; 0], "{src}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["src/a.rs", "src/b.rs"])
            .map(|(&[base, ours, theirs, merged], path)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).unwrap()
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_type_gained_a_field() {
        const ONE: &str = "pub struct P {\n    pub x: i32,\n}\n";
        const TWO: &str = "pub struct P {\n    pub x: i32,\n    pub y: i32,\n}\n";
        const TYPE: &str = "pub struct P {\n    pub x: u8,\n}\n";
        const ENUM: &str = "pub enum P {\n    A { x: i32 },\n}\n";
        const VARIANT: &str = "pub enum P {\n    A { x: i32 },\n    B { y: i32 },\n}\n";
        const USE: &str = "use crate::a::P;\n\npub fn b(P { x }: P) {}\n";
        const OTHER: &str = "pub fn b(s: i32) {}\n";
        let used = ["", "", USE, USE];
        let changed = [ONE, TWO, ONE, TWO];
        assert_eq!(cost(&[changed, used]), (1, true));
        for (name, files) in [
            ("a changed type", [[ONE, TYPE, ONE, TYPE], used]),
            ("a new variant", [[ENUM, VARIANT, ENUM, VARIANT], used]),
            ("a removed field", [[TWO, ONE, TWO, ONE], used]),
            ("a new struct", [["", ONE, "", ONE], used]),
            ("nothing changed", [[ONE; 4], used]),
            ("no use of the name", [changed, ["", "", OTHER, OTHER]]),
            ("a pattern on the same side", [changed, ["", USE, "", USE]]),
            ("an old pattern", [changed, [USE; 4]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
