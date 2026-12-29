//! Part of check 5, [`FindingKind::MissingField`]: one side adds a field to a
//! Rust struct, or to an enum variant with named fields, and the other adds a
//! pattern that lists the old fields and has no `..` (`let P { x } = p`,
//! `E::A { x } =>`). Git merges this cleanly, but the result does not compile
//! (`E0027`, pattern does not mention field).
//!
//! Also part of [`FindingKind::ArityMismatch`]: one side changes the length of
//! the tuple a function returns, or of an array, and the other adds a `let`
//! with the old length (`let (a, b) = t();`, `let [a, b] = V;`). See [Tuples
//! and arrays](#tuples-and-arrays); the sections before it are about fields.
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
//! plain `use` binds, also with `as`. That may be the variant's own name
//! (`use E::A`), if the `use` is in the pattern's module and nothing else in
//! the file is called that. The pattern of the standard `matches!` is read too
//! (`matches!(e, E::A { x })`), but not its value or guard.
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
//! A variant's own name is not followed when the file has any other item, type
//! parameter or `use` of that name, when its `use` is under `#[cfg]`, or when
//! any function of the file has a glob import or a `use` with the name. No
//! `matches!` is read when a file in the merge defines or imports its own; one
//! that comes from outside the merge can't be seen. One whose pattern has a
//! macro, an attribute, a `const` block or generics is left out as a whole.
//!
//! Known misses: a type reached through an alias or a re-export; a name bound
//! by the same `use` as a `super::*` (`use super::{*, P}`); an import inside a
//! function; a variant imported by a glob (`use E::*`), or by the parent module
//! and seen through `use super::*`; `a::P { x }` after `use crate::a`; a path
//! with generic arguments (`E::<u8>::A { x }`); the arguments of any other
//! macro, also a `matches!` in them (`assert!(matches!(e, E::A { x }))`); and a
//! pattern that also names a field the other side removed or renamed.
//!
//! # Tuples and arrays
//!
//! A free function is followed when its written return type is a tuple, and a
//! `const` or `static` when its written type is an array whose length is a
//! decimal number. Every version must define the name once, in the same place,
//! and only one side may change the length. A file is reported when its merged
//! text has a `let` whose whole pattern is a tuple (or slice) of the old
//! length and whose whole value is a call of the function (or the name of the
//! array), and the other side has more of them there than base. The side that
//! changed the length must have no such `let` of any length but the new one,
//! in any file.
//!
//! The path may be a full one, start with a module the file declares or
//! imports, or be the name itself: imported by a plain `use`, also with `as`,
//! or defined in the same module.
//!
//! Left out as unclear: a pattern with a `..` or a macro; an `async fn`; a
//! definition under an attribute not known to leave it alone, and a `let` under
//! one (`#[test]` and `#[cfg(test)]` are fine there); a bare name that any
//! pattern of the file binds; a first name that an item, `use`, glob import or
//! macro call inside a function may give another meaning; any `#[path]`; and a
//! name that an unreadable file mentions.
//!
//! Known misses: a `let` with a type or an `else`, `if let`, `match` and
//! parameters; a tuple or slice inside another pattern; a value in parentheses
//! or behind a `&`; methods and associated constants; a return type or length
//! that is an alias, a constant or an expression; a re-export, a glob import
//! (`use super::*` included) and an import inside a function; and any code in
//! a macro's arguments.
//!
//! # Cost
//!
//! One text scan for the fields of structs and enums in the files a side
//! changed. Only when a type of the base gained a field on one side, and the
//! other side changed a file with its name: one walk of each version of the
//! files with that name for the definitions, then of the merged ones for the
//! patterns, and then, only if one is stale, of the other versions.
//!
//! For tuples and arrays, one more text scan of those files. Only when a length
//! in the base changed on one side, and the other side changed a file with that
//! name: the same walks, for the definitions and then for the `let`s.

use super::paths_rust::{
    children, field_text, name, scope, segments, text, At, Home, Names, Resolver, RustFile,
    Target as Strict, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// Attributes that neither remove an item nor change its fields or type.
const HARMLESS: &[&str] = &[
    "allow",
    "clap",
    "cold",
    "deny",
    "deprecated",
    "derive",
    "diesel",
    "doc",
    "expect",
    "forbid",
    "inline",
    "must_use",
    "no_mangle",
    "non_exhaustive",
    "repr",
    "serde",
    "sqlx",
    "strum",
    "track_caller",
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
    let rust: Vec<_> = files.iter().filter(|f| f.lang.name() == "rust").collect();
    let names = used(&rust, opaque, candidates);
    let sized = used(&rust, opaque, length_candidates);
    if names.is_empty() && sized.is_empty() {
        return;
    }
    let Some(files) = rust
        .into_iter()
        .map(RustFile::new)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let mut texts = files.iter().flat_map(|f| &f.src).chain(opaque);
    if texts.any(|s| moves_modules(s)) {
        return;
    }
    // `None`: a file can't be parsed again, so its patterns are unknown.
    if !names.is_empty() {
        out.extend(findings(&files, &names, opaque).into_iter().flatten());
    }
    if !sized.is_empty() {
        out.extend(length_findings(&files, &sized).into_iter().flatten());
    }
}

/// A look at a file's texts for the names a side changed.
type Candidates = for<'a> fn(&[&'a str; 4]) -> Vec<(&'a str, MergeSide)>;

/// The `candidates` of all files that the other side may have a new use of.
fn used<'a>(
    files: &[&FileAnalysis<'a>],
    opaque: &[&str],
    candidates: Candidates,
) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    for f in files {
        for (name, side) in candidates(&f.src) {
            let other = side.other().version();
            let mut files = files.iter();
            if files.any(|f| f.src[other] != f.src[BASE] && mentions(f.src[other], name)) {
                names.insert(name);
            }
        }
    }
    // What a file that can't be parsed says about a name is unknown.
    names.retain(|name| !opaque.iter().any(|t| mentions(t, name)));
    names
}

fn findings(files: &[RustFile], names: &BTreeSet<&str>, opaque: &[&str]) -> Option<Vec<Finding>> {
    let targets = targets(files, names)?;
    let changes: Vec<Change> = targets.iter().flat_map(|(n, t)| t.changes(n)).collect();
    let mut out = Vec::new();
    if changes.is_empty() {
        return Some(out);
    }
    // Whether `matches!` is the standard one.
    let mut texts = files.iter().flat_map(|f| &f.src).chain(opaque);
    let standard = !texts.any(|s| own_matches(s));
    let merged = patterns(files, &targets, standard, MERGED)?;
    if !merged.iter().any(|p| changes.iter().any(|c| c.is_stale(p))) {
        return Some(out);
    }
    let base = patterns(files, &targets, standard, BASE)?;
    let ours = patterns(files, &targets, standard, OURS)?;
    let theirs = patterns(files, &targets, standard, THEIRS)?;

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

fn length_findings(files: &[RustFile], names: &BTreeSet<&str>) -> Option<Vec<Finding>> {
    let mut targets = measured(files, names)?;
    targets.retain(|_, t| t.change().is_some());
    let mut out = Vec::new();
    if targets.is_empty() {
        return Some(out);
    }
    let merged = lets(files, &targets, MERGED)?;
    let is_stale = |l: &Let| {
        let change = targets.get(l.name).and_then(Measured::change);
        change.is_some_and(|(_, old, _)| l.len == old)
    };
    if !merged.iter().any(is_stale) {
        return Some(out);
    }
    let base = lets(files, &targets, BASE)?;
    let ours = lets(files, &targets, OURS)?;
    let theirs = lets(files, &targets, THEIRS)?;

    for (&name, t) in &targets {
        let Some((changed, old, new)) = t.change() else {
            continue;
        };
        let (side, other) = match changed {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if side.iter().any(|l| l.name == name && l.len != new) {
            continue; // Broken before the merge.
        }
        for (file, f) in files.iter().enumerate() {
            let stale = |l: &&Let| l.file == file && l.name == name && l.len == old;
            let Some(added) = merged.iter().find(stale) else {
                continue;
            };
            if other.iter().filter(stale).count() <= base.iter().filter(stale).count() {
                continue;
            }
            let what = match t.kind {
                Kind::Tuple => "return a tuple",
                Kind::Array => "an array",
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::ArityMismatch,
                symbol: name.to_string(),
                side: Some(changed),
                message: format!(
                    "{} made `{name}` {what} of {new} instead of {old}, but {} added the \
                     pattern `{}`",
                    changed.name(),
                    changed.other().name(),
                    added.text.split_whitespace().collect::<Vec<_>>().join(" "),
                ),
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

/// What has a length.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// What a function returns.
    Tuple,
    /// The value of a `const` or `static`.
    Array,
}

/// The names whose tuple or array may have another length on a side than in
/// base, and that side. A guess like [`candidates`].
fn length_candidates<'a>(src: &[&'a str; 4]) -> Vec<(&'a str, MergeSide)> {
    let base = src[BASE];
    let mut out = Vec::new();
    if SIDES.iter().all(|s| src[s.version()] == base) {
        return out;
    }
    let before = written_lengths(base);
    if before.is_empty() {
        return out;
    }
    for side in SIDES {
        let new = src[side.version()];
        if new == base {
            continue;
        }
        for (name, lengths) in written_lengths(new) {
            if before.get(name).is_some_and(|old| *old != lengths) {
                out.push((name, side));
            }
        }
    }
    out
}

/// The lengths of the tuples that functions in `src` return, and of the arrays
/// in its constants and statics, by name and sorted.
fn written_lengths(src: &str) -> HashMap<&str, Vec<(Kind, usize)>> {
    let mut out: HashMap<&str, Vec<(Kind, usize)>> = HashMap::new();
    let mut tokens = Tokens { src, at: 0 };
    while let Some(token) = tokens.next() {
        let found = match token {
            Token::Word("fn") => tokens
                .returned_tuple()
                .map(|(n, len)| (n, Kind::Tuple, len)),
            Token::Word("const" | "static") => tokens.array().map(|(n, len)| (n, Kind::Array, len)),
            _ => None,
        };
        if let Some((name, kind, len)) = found {
            out.entry(name).or_default().push((kind, len));
        }
    }
    for lengths in out.values_mut() {
        lengths.sort_unstable();
    }
    out
}

/// The value of a decimal number, also with `_` or the suffix `usize`.
fn number(text: &str) -> Option<usize> {
    let digits = text.strip_suffix("usize").unwrap_or(text);
    digits.replace('_', "").parse().ok()
}

/// Whether `src` defines or imports something called `matches`, which may hide
/// the standard macro.
fn own_matches(src: &str) -> bool {
    if !src.contains("matches") {
        return false;
    }
    let mut before = [None; 2];
    let mut in_use = false;
    for token in (Tokens { src, at: 0 }) {
        match (before, token) {
            ([_, Some(Token::Word("macro" | "crate" | "as"))], Token::Word("matches"))
            | (
                [Some(Token::Word("macro_rules")), Some(Token::Mark(b'!'))],
                Token::Word("matches"),
            ) => return true,
            // The last name of a path in a `use`.
            ([_, Some(Token::Word("matches"))], Token::Mark(b',' | b';' | b'}')) if in_use => {
                return true;
            }
            (_, Token::Word("use")) => in_use = true,
            (_, Token::Mark(b';')) => in_use = false,
            _ => {}
        }
        before = [before[1], Some(token)];
    }
    false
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

    /// Go past the signature after a `fn`: its name, and the length of the
    /// tuple it returns.
    fn returned_tuple(&mut self) -> Option<(&'a str, usize)> {
        let Some(Token::Word(name)) = self.next() else {
            return None; // The type `fn(..)`.
        };
        let mut open = self.next()?;
        if open == Token::Mark(b'<') {
            self.parts()?;
            open = self.next()?;
        }
        if open != Token::Mark(b'(') {
            return None;
        }
        self.parts()?;
        for mark in *b"->(" {
            if self.next()? != Token::Mark(mark) {
                return None;
            }
        }
        Some((name, self.parts()??))
    }

    /// Go past the rest of an open group: how many parts its commas make, or
    /// `Some(None)` without a comma. `None` when the text ends first.
    fn parts(&mut self) -> Option<Option<usize>> {
        let mut depth = 0usize;
        let mut commas = 0;
        let mut last = None;
        loop {
            let token = self.next()?;
            match token {
                // The `>` of `->` closes nothing.
                Token::Mark(b'>') if last == Some(Token::Mark(b'-')) => {}
                Token::Mark(b'(' | b'[' | b'{' | b'<') => depth += 1,
                Token::Mark(b')' | b']' | b'}' | b'>') if depth > 0 => depth -= 1,
                Token::Mark(b')' | b']' | b'}' | b'>') => {
                    let trailing = last == Some(Token::Mark(b','));
                    return Some((commas > 0).then(|| commas + usize::from(!trailing)));
                }
                Token::Mark(b',') if depth == 0 => commas += 1,
                _ => {}
            }
            last = Some(token);
        }
    }

    /// Go past the name and array type after a `const` or `static`; stay there
    /// if something else follows, as in `const fn`.
    fn array(&mut self) -> Option<(&'a str, usize)> {
        let mut ahead = Tokens { ..*self };
        let mut name = ahead.next()?;
        if name == Token::Word("mut") {
            name = ahead.next()?;
        }
        let Token::Word(name) = name else {
            return None;
        };
        if ahead.next()? != Token::Mark(b':') || ahead.next()? != Token::Mark(b'[') {
            return None;
        }
        self.at = ahead.at;
        let mut depth = 0usize;
        self.find(|t| {
            match t {
                Token::Mark(b'(' | b'[' | b'{') => depth += 1,
                Token::Mark(b')' | b']' | b'}') => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && *t == Token::Mark(b';')
        })?;
        let Token::Word(len) = self.next()? else {
            return None;
        };
        let closed = self.next()? == Token::Mark(b']');
        Some((name, number(len).filter(|_| closed)?))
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
    if !always_there(item, src, |_| false) {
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

/// Whether `item` and what is around it have only [`HARMLESS`] attributes, or
/// ones whose text (`cfg(test)`) `also` allows: no other `#[cfg]`, and no macro
/// that may rewrite it.
fn always_there(item: Node, src: &str, also: fn(&str) -> bool) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        if !own_attributes_harmless(n, src, also) {
            return false;
        }
        let own = |kind: &str, bad: &dyn Fn(Node) -> bool| {
            children(n).into_iter().any(|c| c.kind() == kind && bad(c))
        };
        let removed = match n.kind() {
            // `#![cfg(..)]` in a file, an inline module or a function.
            "source_file" | "declaration_list" | "block" => {
                own("inner_attribute_item", &|c| is_cfg(c, src))
            }
            // An arm holds its attributes, before its pattern.
            "match_arm" => own("attribute_item", &|c| !is_harmless(c, src, also)),
            _ => false,
        };
        if removed {
            return false;
        }
        next = n.parent();
    }
    true
}

/// Whether `n` itself has only attributes that are [harmless](is_harmless).
fn own_attributes_harmless(n: Node, src: &str, also: fn(&str) -> bool) -> bool {
    let mut above = n.prev_sibling();
    while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
        if a.kind() == "attribute_item" && !is_harmless(a, src, also) {
            return false;
        }
        above = a.prev_sibling();
    }
    true
}

/// Whether an attribute is in [`HARMLESS`], or `also` allows its text.
fn is_harmless(a: Node, src: &str, also: fn(&str) -> bool) -> bool {
    attribute(a, src).is_some_and(|path| HARMLESS.contains(&path))
        || a.named_child(0)
            .and_then(|a| text(a, src))
            .is_some_and(also)
}

// ---------------------------------------------------------------- Bare variants

/// What one version of a file says about names that may be a variant's.
#[derive(Default)]
struct Bound<'a> {
    /// The names of all items and type parameters, wherever they are.
    defined: HashSet<&'a str>,
    /// What the `use` declarations outside functions bind, without globs.
    imports: Vec<Import<'a>>,
}

/// One name a `use` binds.
struct Import<'a> {
    alias: &'a str,
    path: Vec<&'a str>,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// No attribute that may remove it.
    clear: bool,
}

impl<'a> Bound<'a> {
    fn add(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "trait_item"
            | "mod_item"
            | "function_item"
            | "function_signature_item"
            | "const_item"
            | "static_item"
            | "macro_definition"
            | "type_parameter"
            | "const_parameter"
            | "associated_type" => self.defined.extend(name(node, "name", src)),
            "extern_crate_declaration" => {
                self.defined.extend(name(node, "name", src));
                self.defined.extend(name(node, "alias", src));
            }
            "use_declaration" => self.add_use(node, src),
            _ => {}
        }
    }

    fn add_use(&mut self, node: Node, src: &'a str) {
        let (Some((scope, false)), Some(arg)) =
            (scope(node, src), node.child_by_field_name("argument"))
        else {
            return; // Inside a function.
        };
        let clear = own_attributes_harmless(node, src, |_| false);
        // Not recursive: deep nesting would overflow the stack.
        let mut todo = vec![(arg, Vec::new())];
        while let Some((node, prefix)) = todo.pop() {
            let joined = |n: Option<Node>| {
                let mut path: Vec<&'a str> = prefix.clone();
                path.extend(n.and_then(|n| text(n, src)).into_iter().flat_map(segments));
                path
            };
            match node.kind() {
                "use_list" => {
                    todo.extend(children(node).into_iter().map(|n| (n, prefix.clone())));
                }
                "scoped_use_list" => {
                    let path = match node.child_by_field_name("path") {
                        Some(path) => joined(Some(path)),
                        None => vec![""], // `use ::{a::b}`: other crates.
                    };
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                }
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds `a`.
                    }
                    if let Some(alias) = name(node, "alias", src).or(path.last().copied()) {
                        self.imports.push(Import {
                            alias,
                            path,
                            scope: scope.clone(),
                            clear,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    /// The path that `name` surely stands for in the inline module `scope`.
    fn import(&self, name: &str, scope: &[&str]) -> Option<&[&'a str]> {
        if self.defined.contains(name) {
            return None;
        }
        self.only_import(name, scope)
    }

    /// The path of the one `use` that binds `name`, if it is in the inline
    /// module `scope` and always there.
    fn only_import(&self, name: &str, scope: &[&str]) -> Option<&[&'a str]> {
        let mut imports = self.imports.iter().filter(|i| i.alias == name);
        let import = imports.next()?;
        (imports.next().is_none() && import.clear && import.scope == scope)
            .then_some(import.path.as_slice())
    }
}

// ---------------------------------------------------------------- Patterns

/// A pattern without `..` as written.
struct Raw<'t, 'a> {
    /// The pattern, or the `matches!` it is in.
    node: Node<'t>,
    path: Vec<&'a str>,
    /// Sorted, as in [`Fields`].
    fields: Vec<&'a str>,
    text: &'a str,
}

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

/// The patterns of `targets` in version `v`, in source order by file; those in
/// a `matches!` only if it is the `standard` one. `None` when a file can't be
/// parsed again.
fn patterns<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &BTreeMap<&'a str, Target<'a>>,
    standard: bool,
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
        let mut bound = Bound::default();
        let mut found = Vec::new();
        let tree = f.trees[v].get()?;
        walk(&tree, |node| {
            bound.add(node, src);
            match node.kind() {
                // Every type with a target's name is the target ([`targets`]).
                "struct_item" | "enum_item"
                    if name(node, "name", src).is_some_and(|n| targets.contains_key(n)) =>
                {
                    return;
                }
                "enum_item" => enums.extend(name(node, "name", src)),
                "struct_pattern" => found.extend(read(node, src)),
                "macro_invocation" if standard => {
                    found.extend(matches_patterns(node, src).into_iter().flatten());
                }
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
        for raw in found {
            let Raw {
                node,
                path,
                fields,
                text,
            } = raw;
            let Some((scope, nested)) = scope(node, src) else {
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
            // A variant's own name, after `use E::A`.
            let imported = || {
                let [one] = path.as_slice() else {
                    return None;
                };
                if own
                    || local_uses
                        .iter()
                        .any(|u| u.contains('*') || mentions(u, one))
                {
                    return None;
                }
                let (variant, path) = bound.import(one, &at.scope)?.split_last()?;
                if matches!(path, [e] if enums.contains(e)) {
                    return None;
                }
                // The `use` is outside the functions that the pattern is in.
                let at = At {
                    v,
                    file,
                    names: &names,
                    scope: at.scope.clone(),
                    nested: false,
                };
                let name = resolver.resolve(path, &at)?;
                targets.get(name)?.is_enum.then_some((name, *variant))
            };
            let target = resolve(&path, false)
                .map(|name| (name, ""))
                .or_else(|| {
                    let (variant, path) = path.split_last()?;
                    Some((resolve(path, true)?, *variant))
                })
                .or_else(imported);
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

/// Read a `struct_pattern`; `None` if it has a `..`.
fn read<'t, 'a>(node: Node<'t>, src: &'a str) -> Option<Raw<'t, 'a>> {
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
    Some(Raw {
        node,
        path,
        fields,
        text: text(node, src)?,
    })
}

/// Whether the macro call `node` is written as the standard `matches!`.
fn is_matches(node: Node, src: &str) -> bool {
    field_text(node, "macro", src).is_some_and(|m| {
        matches!(
            segments(m).as_slice(),
            ["matches"] | ["std" | "core", "matches"] | ["", "std" | "core", "matches"]
        )
    })
}

/// The patterns with named fields in the `matches!` at `node`; `None` if it is
/// something else or its pattern is unclear.
///
/// A macro's arguments are only tokens in the tree, so what is no plain
/// pattern is left out.
fn matches_patterns<'t, 'a>(node: Node<'t>, src: &'a str) -> Option<Vec<Raw<'t, 'a>>> {
    if !is_matches(node, src) {
        return None;
    }
    let args = children(node)
        .into_iter()
        .find(|n| n.kind() == "token_tree")?;
    // With where each starts.
    let mut out = Vec::new();
    // Not recursive: deep nesting would overflow the stack.
    let mut todo = vec![matches_pattern(inside(args))?];
    while let Some(tokens) = todo.pop() {
        for n in &tokens {
            match n.kind() {
                // Another macro, an attribute, generics or a block.
                "!" | "#" | "$" | "<" | ">" | "<<" | ">>" | "const" => return None,
                "token_tree" => todo.push(inside(*n)),
                _ => {}
            }
        }
        let mut at = 0;
        while let Some(rest) = tokens.get(at..).filter(|rest| !rest.is_empty()) {
            let len = path_len(rest);
            let before = at.checked_sub(1).and_then(|i| tokens.get(i));
            at += len.max(1);
            let starts = matches!(
                before.map(Node::kind),
                None | Some("|" | "," | "&" | "&&" | "@" | ":")
            );
            if len == 0 || !starts {
                continue;
            }
            let (path, after) = rest.split_at(len);
            if let (Some(first), Some(raw)) = (path.first(), read_tokens(node, src, path, after)) {
                out.push((first.start_byte(), raw));
            }
        }
    }
    out.sort_by_key(|(start, _)| *start);
    Some(out.into_iter().map(|(_, raw)| raw).collect())
}

/// The tokens between the delimiters of a `token_tree`.
fn inside(tree: Node) -> Vec<Node> {
    let mut tokens = children(tree);
    tokens.pop();
    tokens.drain(..tokens.len().min(1));
    tokens
}

/// The pattern in the arguments of a `matches!`, without its guard.
fn matches_pattern(args: Vec<Node>) -> Option<Vec<Node>> {
    let comma = |n: &Node| n.kind() == ",";
    let mut pattern: Vec<Node> = args.into_iter().skip_while(|n| !comma(n)).skip(1).collect();
    if let Some(guard) = pattern.iter().position(|n| n.kind() == "if") {
        pattern.truncate(guard);
    } else if pattern.last().is_some_and(comma) {
        pattern.pop();
    }
    // Else the first comma was one of the value's (`f::<A, B>(x)`).
    (!pattern.iter().any(comma)).then_some(pattern)
}

/// How many of the first `tokens` are a path: names joined by `::`.
fn path_len(tokens: &[Node]) -> usize {
    let is_name = |n: &Node| matches!(n.kind(), "identifier" | "self" | "super" | "crate");
    if !tokens.first().is_some_and(is_name) {
        return 0;
    }
    let more = tokens.get(1..).unwrap_or_default().chunks_exact(2);
    let joined = more.take_while(
        |pair| matches!(pair, [colons, name] if colons.kind() == "::" && is_name(name)),
    );
    1 + 2 * joined.count()
}

/// Read a pattern in the `matches!` at `node`, given the tokens of its `path`
/// and those `after` it.
fn read_tokens<'t, 'a>(
    node: Node<'t>,
    src: &'a str,
    path: &[Node],
    after: &[Node],
) -> Option<Raw<'t, 'a>> {
    let (group, after) = after.split_first()?;
    let open = group.child(0).filter(|_| group.kind() == "token_tree")?;
    if open.kind() != "{"
        || after
            .first()
            .is_some_and(|n| !matches!(n.kind(), "|" | ","))
    {
        return None;
    }
    let tokens = inside(*group);
    let mut pieces: Vec<&[Node]> = tokens.split(|n| n.kind() == ",").collect();
    // Nothing, or a trailing comma.
    if pieces.last().is_some_and(|p| p.is_empty()) {
        pieces.pop();
    }
    let mut fields = pieces
        .into_iter()
        .map(|piece| field_of(piece, src))
        .collect::<Option<Vec<_>>>()?;
    fields.sort_unstable();
    let names = path.iter().step_by(2);
    Some(Raw {
        node,
        path: names
            .map(|n| segments(text(*n, src)?).pop())
            .collect::<Option<_>>()?,
        fields,
        text: src.get(path.first()?.start_byte()..group.end_byte())?,
    })
}

/// The field that `tokens` match: `x: ..`, or `x` with `ref` or `mut`. `None`
/// for a `..` and for anything else.
fn field_of<'a>(tokens: &[Node], src: &'a str) -> Option<&'a str> {
    let is = |n: &Node, word: &str| text(*n, src) == Some(word);
    let field = match tokens {
        [field, colon, _, ..] if colon.kind() == ":" => field,
        [field] => field,
        [by, field] if is(by, "ref") || is(by, "mut") => field,
        [by, mutable, field] if is(by, "ref") && is(mutable, "mut") => field,
        _ => return None,
    };
    if field.kind() != "identifier" {
        return None;
    }
    segments(text(*field, src)?).pop()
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
            && !is_matches(c, src)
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

// ---------------------------------------------------------------- Lengths

/// A function that returns a tuple, or an array, that every version defines
/// once, in the same place.
struct Measured<'a> {
    home: Home<'a>,
    kind: Kind,
    lens: [usize; 4],
}

impl<'a> Versions<'a> for Measured<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.home
    }
}

impl Measured<'_> {
    /// The one side that changed the length, the old length and the new one,
    /// if the merge has that.
    fn change(&self) -> Option<(MergeSide, usize, usize)> {
        let [old, new] = [BASE, MERGED].map(|v| self.lens[v]);
        let mut changed = SIDES.into_iter().filter(|s| self.lens[s.version()] != old);
        let side = changed.next()?;
        let only = changed.next().is_none() && self.lens[side.version()] == new;
        only.then_some((side, old, new))
    }
}

/// The items out of `names` that every version defines once, in the same place;
/// `None` when a file can't be parsed again.
fn measured<'a>(
    files: &[RustFile<'_, 'a>],
    names: &BTreeSet<&str>,
) -> Option<BTreeMap<&'a str, Measured<'a>>> {
    // By version; `None` for a definition we can't use.
    type Definitions<'a> = [Vec<Option<(Home<'a>, Kind, usize)>>; 4];
    let mut found: BTreeMap<&'a str, Definitions<'a>> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !names.iter().any(|n| mentions(src, n)) {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if !is_value(node) {
                    return;
                }
                if let Some(name) = name(node, "name", src).filter(|n| names.contains(n)) {
                    let definition = || {
                        let (scope, false) = scope(node, src)? else {
                            return None; // Inside a function.
                        };
                        let (kind, len) = length(node, src)?;
                        always_there(node, src, |_| false).then_some((
                            Home { file, scope },
                            kind,
                            len,
                        ))
                    };
                    found.entry(name).or_default()[v].push(definition());
                }
            });
        }
    }
    let mut out = BTreeMap::new();
    for (name, mut definitions) in found {
        if definitions.iter().any(|d| d.len() != 1) {
            continue;
        }
        let [Some(base), Some(ours), Some(theirs), Some(merged)] =
            definitions.each_mut().map(|d| d.pop().flatten())
        else {
            continue;
        };
        let (home, kind, len) = base;
        let same = |(h, k, _): &(Home, Kind, usize)| {
            h.file == home.file && h.scope == home.scope && *k == kind
        };
        if [&ours, &theirs, &merged].into_iter().all(same) {
            let lens = [len, ours.2, theirs.2, merged.2];
            out.insert(name, Measured { home, kind, lens });
        }
    }
    Some(out)
}

/// Whether `item` is a function, constant or static that a path without a type
/// or trait may lead to.
fn is_value(item: Node) -> bool {
    matches!(
        item.kind(),
        "function_item" | "function_signature_item" | "const_item" | "static_item"
    ) && !item
        .parent()
        .filter(|p| p.kind() == "declaration_list")
        .and_then(|p| p.parent())
        .is_some_and(|p| matches!(p.kind(), "impl_item" | "trait_item"))
}

/// The written length of what `item` returns or holds.
fn length(item: Node, src: &str) -> Option<(Kind, usize)> {
    if item.kind() == "function_item" {
        let is_async = children(item)
            .into_iter()
            .filter(|n| n.kind() == "function_modifiers")
            .any(|n| children(n).iter().any(|m| m.kind() == "async"));
        let returned = item.child_by_field_name("return_type")?;
        return (!is_async && returned.kind() == "tuple_type")
            .then(|| parts(returned, Kind::Tuple))
            .flatten()
            .map(|len| (Kind::Tuple, len));
    }
    let array = item
        .child_by_field_name("type")
        .filter(|t| t.kind() == "array_type")?;
    let len = array
        .child_by_field_name("length")
        .filter(|l| l.kind() == "integer_literal")?;
    Some((Kind::Array, number(text(len, src)?)?))
}

/// How many parts the commas in `list` make; `None` for an empty list, and for
/// a type or pattern in mere parentheses. Not a count of nodes: `_` is no named
/// one, and a part may be several.
fn parts(list: Node, kind: Kind) -> Option<usize> {
    let tokens = inside(list);
    let commas = tokens.iter().filter(|n| n.kind() == ",").count();
    let trailing = tokens.last()?.kind() == ",";
    if commas == 0 && kind == Kind::Tuple {
        return None;
    }
    Some(commas + usize::from(!trailing))
}

/// A `let` whose pattern has a fixed length, and whose value may be a target.
struct RawLet<'t, 'a> {
    node: Node<'t>,
    kind: Kind,
    len: usize,
    /// The path of the function or array.
    path: Vec<&'a str>,
    text: &'a str,
}

/// A `let` that takes a target apart.
struct Let<'a> {
    file: usize,
    /// The target's name.
    name: &'a str,
    len: usize,
    /// The pattern.
    text: &'a str,
}

/// Read a `let_declaration`; `None` if its length or value is unclear.
fn read_let<'t, 'a>(node: Node<'t>, src: &'a str) -> Option<RawLet<'t, 'a>> {
    let field = |name| node.child_by_field_name(name);
    if field("alternative").is_some() || field("type").is_some() {
        return None;
    }
    let (pattern, mut value) = (field("pattern")?, field("value")?);
    let kind = match (pattern.kind(), value.kind()) {
        ("tuple_pattern", "call_expression") => {
            value = value.child_by_field_name("function")?;
            if value.kind() == "generic_function" {
                value = value.child_by_field_name("function")?;
            }
            Kind::Tuple
        }
        ("slice_pattern", _) => Kind::Array,
        _ => return None,
    };
    if !matches!(value.kind(), "identifier" | "scoped_identifier") {
        return None;
    }
    let written = text(pattern, src)?;
    // A macro may stand for a `..`.
    if written.contains("..") || written.contains('!') {
        return None;
    }
    Some(RawLet {
        node,
        kind,
        len: parts(pattern, kind)?,
        path: segments(text(value, src)?),
        text: written,
    })
}

/// What one version of a file says about the paths to a [`Measured`].
struct Values<'a> {
    names: Names<'a>,
    bound: Bound<'a>,
    /// Targets' names that some pattern binds.
    variables: HashSet<&'a str>,
    /// The names of items inside functions, and of generic parameters.
    local: HashSet<&'a str>,
    /// The `use` declarations inside functions.
    local_uses: Vec<&'a str>,
}

impl<'a> Values<'a> {
    fn new() -> Self {
        Values {
            // The mode in which any glob import in a function is unclear.
            names: Names::new(Strict::Trait),
            bound: Bound::default(),
            variables: HashSet::new(),
            local: HashSet::new(),
            local_uses: Vec::new(),
        }
    }

    fn add(&mut self, node: Node, src: &'a str, targets: &BTreeMap<&'a str, Measured<'a>>) {
        let in_function = || !matches!(scope(node, src), Some((_, false)));
        match node.kind() {
            "identifier" | "shorthand_field_identifier" => {
                let name = text(node, src).map(|n| n.strip_prefix("r#").unwrap_or(n));
                if let Some(name) = name.filter(|n| targets.contains_key(n)) {
                    if is_binding(node) {
                        self.variables.insert(name);
                    }
                }
                return;
            }
            "use_declaration" => {
                self.bound.add(node, src);
                if in_function() {
                    self.local_uses.extend(text(node, src));
                }
                // `Names` would follow `use super::*`.
                if text(node, src).is_some_and(|u| u.contains('*') && mentions(u, "super")) {
                    return;
                }
            }
            "type_parameter" | "const_parameter" => self.local.extend(name(node, "name", src)),
            "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "trait_item"
            | "mod_item"
            | "extern_crate_declaration"
                if in_function() =>
            {
                self.local.extend(name(node, "name", src));
                self.local.extend(name(node, "alias", src));
            }
            _ => {}
        }
        self.names.add(node, src);
    }

    /// The full path that `path`, written at `node` in the inline module
    /// `scope`, stands for; as written when nothing imports its first name, and
    /// `None` when that name is unclear.
    fn expand(
        &self,
        path: &[&'a str],
        node: Node,
        scope: &[&str],
        src: &str,
    ) -> Option<Vec<&'a str>> {
        let (first, rest) = path.split_first()?;
        if matches!(*first, "crate" | "self" | "super") {
            return Some(path.to_vec());
        }
        if self.local.contains(first)
            || (rest.is_empty() && self.variables.contains(first))
            || self
                .local_uses
                .iter()
                .any(|u| u.contains('*') || mentions(u, first))
            || macro_may_define(node, src)
        {
            return None;
        }
        if !self.bound.imports.iter().any(|i| i.alias == *first) {
            return Some(path.to_vec());
        }
        let import = self.bound.only_import(first, scope)?;
        // `use a;` is another crate.
        (import.len() > 1).then(|| [import, rest].concat())
    }
}

/// The `let`s of `targets` in version `v`, in source order by file; `None` when
/// a file can't be parsed again.
fn lets<'a>(
    files: &[RustFile<'_, 'a>],
    targets: &BTreeMap<&'a str, Measured<'a>>,
    v: usize,
) -> Option<Vec<Let<'a>>> {
    let resolver = Resolver::new(files, targets);
    let mut out = Vec::new();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !targets.keys().any(|n| mentions(src, n)) {
            continue;
        }
        let mut values = Values::new();
        let mut found = Vec::new();
        let tree = f.trees[v].get()?;
        walk(&tree, |node| {
            if node.kind() == "let_declaration" {
                found.extend(read_let(node, src));
            }
            values.add(node, src, targets);
        });
        for raw in found {
            let Some((scope, nested)) = scope(raw.node, src) else {
                continue;
            };
            let Some(path) = values.expand(&raw.path, raw.node, &scope, src) else {
                continue;
            };
            let at = At {
                v,
                file,
                names: &values.names,
                scope,
                nested,
            };
            let Some(name) = resolver.resolve(&path, &at) else {
                continue;
            };
            if targets.get(name).is_some_and(|t| t.kind == raw.kind)
                && always_there(raw.node, src, |a| matches!(a, "test" | "cfg(test)"))
            {
                out.push(Let {
                    file,
                    name,
                    len: raw.len,
                    text: raw.text,
                });
            }
        }
    }
    Some(out)
}

/// Whether the name `node` is part of a pattern, and so may be a new variable.
fn is_binding(node: Node) -> bool {
    let mut child = node;
    while let Some(n) = child.parent() {
        match n.kind() {
            "closure_parameters" => return true,
            "call_expression" | "arguments" | "block" | "declaration_list" | "token_tree" => {
                return false;
            }
            _ if n.child_by_field_name("pattern") == Some(child) => return true,
            _ => child = n,
        }
    }
    false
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

    #[test]
    fn lengths_are_read_from_the_text() {
        for (src, want) in [
            ("pub fn t() -> (u32, u32) { (1, 2) }", &["t: Tuple 2"][..]),
            ("fn t(x: (u8, u8, u8)) -> (Map<A, B>, [u8; 2],) {}", &["t: Tuple 2"]),
            (
                "fn t<F: Fn(u8, u8) -> (u8, u8, u8), const N: usize>(f: F) -> (A, fn(B, C) -> D) {}",
                &["t: Tuple 2"],
            ),
            ("const fn r#t() -> /* (a, b) */ (u8,);", &["t: Tuple 1"]),
            ("pub const V: [u32; 2] = [1, 2];", &["V: Array 2"]),
            ("static mut V: [[(A, B); 9]; 1_0usize] = x;", &["V: Array 10"]),
            (
                "fn t() -> (u8, u8) {} impl K { fn t() -> (u8, u8, u8) {} }",
                &["t: Tuple 2", "t: Tuple 3"],
            ),
        ] {
            let mut found: Vec<String> = written_lengths(src)
                .into_iter()
                .flat_map(|(name, all)| {
                    all.into_iter()
                        .map(move |(kind, len)| format!("{name}: {kind:?} {len}"))
                })
                .collect();
            found.sort();
            assert_eq!(found, want, "{src}");
        }
        for src in [
            "",
            "fn",
            "fn t",
            "fn t<",
            "fn t(",
            "fn t() -",
            "fn t() -> (",
            "fn t() -> (u8, é",
            "fn t() -> (u8)",
            "fn t() -> ()",
            "fn t() -> T<(u8, u8)> {}",
            "type F = fn(u8) -> (u8, u8);",
            "const",
            "const V: [u8;",
            "const V: [u8; 2",
            "const V: [u8; N] = x;",
            "const V: [u8; 1 + 1] = x;",
            "const V: [u8; 0x2] = x;",
            "const V: [u8; 99999999999999999999999] = x;",
            "const V: &[u8] = x;",
            "static V: &[u8; 2] = x;",
            "// const V: [u8; 2] = x;",
        ] {
            assert!(written_lengths(src).is_empty(), "{src}");
        }
    }

    #[test]
    fn a_macro_of_its_own_called_matches_is_seen() {
        for (src, want) in [
            ("macro_rules! matches { () => {} }", true),
            (
                "#[macro_export]\nmacro_rules ! r#matches { () => {} }",
                true,
            ),
            ("pub macro matches($e:expr) {}", true),
            ("#[macro_use]\nextern crate matches;", true),
            ("extern crate other as matches;", true),
            ("use other::matches;", true),
            ("pub(crate) use matches;", true),
            ("use other::{matches, y};", true),
            ("use other::{y, matches};", true),
            ("use other::y as matches;", true),
            ("", false),
            ("fn f() { matches!(e, E::A { x }); }", false),
            (
                "use a::b; fn f() { let matches = 1; g(matches, 2); }",
                false,
            ),
            ("fn f() { s.matches(\"x\"); }", false),
            ("use a::matches::B;", false),
            ("macro_rules! my_matches { () => {} }", false),
            ("macro_rules! m { () => { matches!(e, E::A) } }", false),
            ("// macro_rules! matches { () => {} }", false),
            ("/* use other::matches; */", false),
        ] {
            assert_eq!(own_matches(src), want, "{src}");
        }
    }

    fn tree(src: &str) -> tree_sitter::Tree {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        parser.parse(src, None).unwrap()
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        let (open, close) = ("{".repeat(20_000), "}".repeat(20_000));
        let src = format!("use a::{open}E::A{close};");
        let mut bound = Bound::default();
        walk(&tree(&src), |node| bound.add(node, &src));
        assert_eq!(bound.import("A", &[]), Some(&["a", "E", "A"][..]));

        let (open, close) = ("(".repeat(5_000), ")".repeat(5_000));
        let src = format!("const C: bool = matches!(e, {open}E::A {{ x }}{close});");
        let mut found = Vec::new();
        walk(&tree(&src), |node| {
            let patterns = matches_patterns(node, &src).into_iter().flatten();
            found.extend(patterns.map(|p| (p.path, p.fields)));
        });
        assert_eq!(found, [(vec!["E", "A"], vec!["x"])]);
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
        const ENUM_TWO: &str = "pub enum P {\n    A { x: i32, y: i32 },\n}\n";
        const BARE: &str = "use crate::a::P::A;\n\npub fn b(A { x }: P) {}\n";
        const MATCHES: &str =
            "use crate::a::P;\n\npub fn b(p: P) -> bool {\n    matches!(p, P::A { x: 1 })\n}\n";
        let used = ["", "", USE, USE];
        let changed = [ONE, TWO, ONE, TWO];
        assert_eq!(cost(&[changed, used]), (1, true));
        let [bare, matches] = [BARE, MATCHES].map(|text| ["", "", text, text]);
        let grown = [ENUM, ENUM_TWO, ENUM, ENUM_TWO];
        assert_eq!(cost(&[grown, bare]), (1, true));
        assert_eq!(cost(&[grown, matches]), (1, true));
        for (name, files) in [
            ("a changed type", [[ONE, TYPE, ONE, TYPE], used]),
            ("a new variant", [[ENUM, VARIANT, ENUM, VARIANT], used]),
            ("a removed field", [[TWO, ONE, TWO, ONE], used]),
            ("a new struct", [["", ONE, "", ONE], used]),
            ("nothing changed", [[ONE; 4], used]),
            ("no use of the name", [changed, ["", "", OTHER, OTHER]]),
            ("a pattern on the same side", [changed, ["", USE, "", USE]]),
            ("an old pattern", [changed, [USE; 4]]),
            ("a new variant, use", [[ENUM, VARIANT, ENUM, VARIANT], bare]),
            (
                "a new variant, matches!",
                [[ENUM, VARIANT, ENUM, VARIANT], matches],
            ),
            ("no change, use", [[ENUM; 4], bare]),
            ("no change, matches!", [[ENUM; 4], matches]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn trees_are_read_only_after_a_length_changed() {
        const TWO: &str = "pub fn t() -> (u32, u32) {\n    (1, 2)\n}\n";
        const THREE: &str = "pub fn t() -> (u32, u32, u32) {\n    (1, 2, 3)\n}\n";
        const BODY: &str = "pub fn t() -> (u32, u32) {\n    (1, 3)\n}\n";
        const TYPE: &str = "pub fn t() -> (u32, u64) {\n    (1, 2)\n}\n";
        const USE: &str = "pub fn b() {\n    let (a, b) = crate::a::t();\n}\n";
        const V2: &str = "pub const V: [u32; 2] = [1, 2];\n";
        const V3: &str = "pub const V: [u32; 3] = [1, 2, 3];\n";
        const V2_TYPE: &str = "pub const V: [u8; 2] = [1, 2];\n";
        const USE_V: &str = "pub fn b() {\n    let [a, b] = crate::a::V;\n}\n";
        const OTHER: &str = "pub fn b(s: i32) {}\n";
        let [tuple, array, other] = [USE, USE_V, OTHER].map(|text| ["", "", text, text]);
        let changed = [TWO, THREE, TWO, THREE];
        assert_eq!(cost(&[changed, tuple]), (1, true));
        assert_eq!(cost(&[[V2, V3, V2, V3], array]), (1, true));
        for (name, files) in [
            ("a body edit", [[TWO, BODY, TWO, BODY], tuple]),
            ("an element type", [[TWO, TYPE, TWO, TYPE], tuple]),
            (
                "an array's element type",
                [[V2, V2_TYPE, V2, V2_TYPE], array],
            ),
            ("nothing changed", [[TWO; 4], tuple]),
            ("no array changed", [[V2; 4], array]),
            ("a new function", [["", THREE, "", THREE], tuple]),
            ("no use of the name", [changed, other]),
            ("a pattern on the same side", [changed, ["", USE, "", USE]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
