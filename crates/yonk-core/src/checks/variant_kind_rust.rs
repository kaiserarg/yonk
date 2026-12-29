//! A Rust enum variant used in its old form after the other side gave it data
//! or took it away: one side turns `A` into `A(u32)`, the other adds a plain
//! `E::A`. The lines differ, so the texts merge clean, but the result does not
//! compile, or `E::A` is now a function (bead yonk-wr6ag). Also a cast like
//! `E::A as u32` after the other side gave any variant of `E` data (bead
//! yonk-1lp83.406).
//!
//! # What counts
//!
//! A variant is a unit (`A`), a tuple (`A(u32)`) or a struct (`A { x: u32 }`),
//! and a use is written for one of the three, in an expression or a pattern. A
//! variant is looked at when exactly one side changed its kind and the merge
//! took that. A use of the old kind is reported when the merged file and the
//! other side's have it, and the side that changed the variant has none left
//! in any file: else that side was broken before the merge, or this check
//! misreads its uses.
//!
//! A variant without its enum (`A`) counts when one import in reach binds it: a
//! `use E::A` or `use E::*` in a block around it, or in its module. As in Rust,
//! the innermost glob import wins, and one by name wins over the globs next to
//! it. Only the places where such a name is surely a value or a pattern are
//! read ([`bare_kind`]). A variant imported under another name (`use E::A as X`)
//! counts like one imported by name, under the rules below for the name `X`;
//! the finding then gives that name and the line of its first such use.
//!
//! A macro's arguments are only tokens in the tree. They are read for the
//! standard macros that take a pattern (`matches!`) or plain expressions
//! ([`VALUE_MACROS`]), also for one of the latter inside another.
//!
//! Rust casts a variant to a number only while no variant of its enum has a
//! field. So when one side gave the first one to a variant, a cast of any other
//! plain variant to an integer type is reported too, under the same rules. A
//! cast of the variant that got the data is only reported as its old form.
//! `B()` and `B {}` have no field and break no cast; an enum that had one of
//! them before is left out, as is a field with an attribute (`#[cfg]`).
//!
//! # What is left out
//!
//! The finding can reject a clean merge, so anything unclear is left out:
//!
//! - an enum that a version does not define exactly once, in the same file,
//!   or that has an attribute, also on a module around it, that is not known
//!   to leave it alone (`#[enum_dispatch]` rewrites unit variants); a variant
//!   under `#[cfg]`;
//! - a plain `E::A` as a call's argument when the variant is now a tuple: it
//!   may be meant as a function (`map(E::A)`). Only `Some`, `Ok` and `Err` are
//!   known to take a value;
//! - what fits several kinds: `E::A(..)`, `E::A { x, .. }`, `E::A {}` and
//!   `E::A { 0: x }`;
//! - a variant without its enum when anything else in the file may bind its name
//!   (a parameter, a constant, a type, a macro), when a second import at the
//!   same level may, when its `use` has an attribute like `#[cfg]`, or when it
//!   is a plain `A` in an expression that only a module's glob import binds. A
//!   macro called as a statement (`konst!(A);`, but also `assert_eq!(e, A);`)
//!   may bind the names in its arguments, in the block it stands in. One from
//!   another file that makes an item called `A` without the name in its
//!   arguments can't be seen;
//! - every `matches!`, or `vec!` and so on, when a file in the merge defines or
//!   imports its own macro of that name. One from outside the merge that comes
//!   in without its name (`#[macro_use]`, a glob import) can't be seen.
//!
//! These casts are missed: one after a side added a new variant with data, one
//! to a type alias or to `_`, and one of an imported variant (`A as u32`).
//!
//! These breaks are missed: an enum reached through a type alias, a re-export,
//! a glob import or generics (`E::<u8>::A`); an imported variant in a cast
//! (`X as u8`), behind a path (`self::X`) or imported from another file's
//! `pub use E::A as X`; and most of what is in a macro's arguments:
//!
//! - all of any other macro (`dbg!(E::A)`), and a variant without its enum
//!   (`vec![A]`, `matches!(e, A)`, `vec![X]`);
//! - of a `matches!`, its value and guard, and all of it inside another macro
//!   (`assert!(matches!(e, E::A))`);
//! - of the macros with plain expressions, anything in braces (a block, a
//!   closure's body, a `match`), a list with a `;` (`vec![E::A; n]`), all of a
//!   macro with an attribute in it, and a variant that is not surely a whole
//!   value there: a plain one next to most operators (`e == E::A && x`,
//!   `E::A..E::B`), or one right after a closure's `|x|`.
//!
//! # Cost
//!
//! One text scan of the Rust files with the word `enum` that a side changed.
//! Only when a variant's kind differs there: one walk of each version that
//! names its enum, and then of the files the other side changed that name the
//! variant; when casts broke, also of those that name another variant of the
//! enum.

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
};
use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use tree_sitter::Node;

/// Attributes that neither remove an enum nor change its variants.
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
    "num_enum",
    "repr",
    "serde",
    "sqlx",
    "strum",
    "warn",
];

/// The standard macros whose arguments are read as plain expressions.
const VALUE_MACROS: &[&str] = &["assert", "assert_eq", "format", "println", "vec"];

/// The types that a variant without data can be cast to.
const INTEGERS: &[&str] = &[
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
];

/// What a variant is, or what a use of one is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// `A`
    Unit,
    /// `A(u32)`
    Tuple,
    /// `A { x: u32 }`
    Struct,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let suspects: BTreeSet<&str> = rust().flat_map(|f| suspects(&f.src)).collect();
    if suspects.is_empty() {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    // `None`: a version can't be parsed again.
    out.extend(findings(&files, &suspects, opaque).unwrap_or_default());
}

fn findings(
    files: &[RustFile],
    suspects: &BTreeSet<&str>,
    opaque: &[&str],
) -> Option<Vec<Finding>> {
    let enums = changed_enums(files, suspects, opaque)?;
    let mut out = Vec::new();
    if enums.is_empty() {
        return Some(out);
    }
    // The macros we read that are surely the standard ones.
    let own: BTreeSet<&str> = files
        .iter()
        .flat_map(|f| f.src.iter().flat_map(|s| own_macros(s)))
        .collect();
    let standard: BTreeSet<&str> = read_macros()
        .filter(|m| !own.contains(m) && !may_define(opaque, "macro_rules!", m))
        .collect();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (s, o) = (side.version(), side.other().version());
        // By name, the variants whose kind `side` changed, or whose casts it
        // broke.
        let wanted: BTreeSet<&str> = enums
            .values()
            .flat_map(|e| &e.changed)
            .filter(|(_, c)| c.side == side)
            .map(|(variant, _)| *variant)
            .chain(
                enums
                    .values()
                    .filter_map(|e| e.casts_by(side))
                    .flat_map(|c| c.variants.iter().copied()),
            )
            .collect();
        if wanted.is_empty() {
            continue;
        }
        let resolver = Resolver::new(files, &enums);
        let read = |v: usize, file: usize| old_uses(&resolver, side, &wanted, &standard, v, file);

        // By variant and file: whether the other side has more old uses than
        // base there, and the merged file's first one under another name.
        let mut broken = BTreeMap::new();
        for (file, f) in files.iter().enumerate() {
            // Without a change by the other side, the text is `side`'s own.
            if f.src[o] == f.src[BASE] || !names_any(f.src[MERGED], &wanted) {
                continue;
            }
            let merged = read(MERGED, file)?;
            if merged.is_empty() {
                continue;
            }
            let (other, base) = (read(o, file)?, read(BASE, file)?);
            for (key, Count { renamed, .. }) in merged {
                if let Some(other) = other.get(&key) {
                    let added = other.n > base.get(&key).map_or(0, |c| c.n);
                    broken.insert((key, file), (added, renamed));
                }
            }
        }
        for file in 0..files.len() {
            if broken.is_empty() {
                break;
            }
            // Broken before the merge.
            let stale = read(s, file)?;
            // One broken cast in `side` puts all of the enum's in doubt.
            let casts = |name: &str| enums.get(name).and_then(|e| e.casts_by(side));
            let stale_casts: BTreeSet<&str> = stale
                .keys()
                .filter(|(name, variant)| casts(name).is_some_and(|c| c.variants.contains(variant)))
                .map(|(name, _)| *name)
                .collect();
            broken.retain(|(key, _), _| {
                let (name, variant) = key;
                let cast = casts(name).is_some_and(|c| c.variants.contains(variant));
                !stale.contains_key(key) && !(cast && stale_casts.contains(name))
            });
        }

        for (((name, variant), file), (added, renamed)) in broken {
            let Some(e) = enums.get(name) else {
                continue;
            };
            let symbol = format!("{name}::{variant}");
            let message = if let Some(c) = e.changed.get(variant) {
                message(&symbol, side, c, added, renamed)
            } else if let Some(c) = e.casts_by(side) {
                cast_message(&symbol, side, &format!("{name}::{}", c.by), c.new, added)
            } else {
                continue;
            };
            out.push(Finding {
                path: files[file].path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                message,
                symbol,
                side: Some(side),
            });
        }
    }
    Some(out)
}

/// `renamed` is the name and line of a use under another name.
fn message(
    symbol: &str,
    side: MergeSide,
    c: &Changed,
    added: bool,
    renamed: Option<(&str, usize)>,
) -> String {
    let change = change(symbol, c.new);
    let verb = verb(added);
    let old = match c.old {
        Kind::Unit => format!("a plain `{symbol}`"),
        Kind::Tuple => format!("an `{symbol}(..)`"),
        Kind::Struct => format!("an `{symbol} {{ .. }}`"),
    };
    let renamed = renamed.map_or(String::new(), |(name, line)| {
        format!(" (imported as `{name}`, line {line})")
    });
    format!(
        "{} {change}, but {} {verb} {old}{renamed}",
        side.name(),
        side.other().name()
    )
}

/// The message for a cast of `symbol` after `side` gave data to the variant
/// `by`, which is now a `new`.
fn cast_message(symbol: &str, side: MergeSide, by: &str, new: Kind, added: bool) -> String {
    format!(
        "{} {}, but {} {} a cast of `{symbol}`: an enum with data can't be cast to a number",
        side.name(),
        change(by, new),
        side.other().name(),
        verb(added)
    )
}

/// What a side did to the variant `symbol`, which is now a `new`.
fn change(symbol: &str, new: Kind) -> String {
    match new {
        Kind::Unit => format!("took the data away from `{symbol}`"),
        Kind::Tuple => format!("made `{symbol}` hold a value"),
        Kind::Struct => format!("gave `{symbol}` named fields"),
    }
}

fn verb(added: bool) -> &'static str {
    if added {
        "added"
    } else {
        "kept"
    }
}

/// Whether `src` has one of `names` in it.
fn names_any(src: &str, names: &BTreeSet<&str>) -> bool {
    names.iter().any(|n| src.contains(n))
}

// ---------------------------------------------------------------- Text scan

/// The enums of a file's texts with a variant whose kind a side may have
/// changed. A guess that saves the walks: the trees decide.
fn suspects<'a>(src: &[&'a str; 4]) -> Vec<&'a str> {
    let base = src[BASE];
    let changed = |v: &usize| src[*v] != base && src[*v].contains("enum");
    let sides: Vec<usize> = [OURS, THEIRS].into_iter().filter(changed).collect();
    if sides.is_empty() || !base.contains("enum") {
        return Vec::new();
    }
    let before = written_kinds(base);
    let mut out = Vec::new();
    for v in sides {
        for (key, kinds) in written_kinds(src[v]) {
            if before.get(&key).is_some_and(|b| *b != kinds) {
                out.push(key.0);
            }
        }
    }
    out
}

/// The kinds that `src` gives each variant, by enum and variant name.
fn written_kinds(src: &str) -> BTreeMap<(&str, &str), BTreeSet<Kind>> {
    let mut out: BTreeMap<_, BTreeSet<Kind>> = BTreeMap::new();
    let mut tokens = Tokens { src, at: 0 };
    while let Some(token) = tokens.next() {
        if token != Token::Word("enum") {
            continue;
        }
        let Some(Token::Word(name)) = tokens.next() else {
            continue;
        };
        // Past the generics.
        let open = tokens.find(|t| matches!(t, Token::Mark(b'{' | b';')));
        if open != Some(Token::Mark(b'{')) {
            continue;
        }
        let mut depth = 1usize;
        // The variant whose kind the next token shows.
        let mut variant = None;
        // At the start of a variant.
        let mut start = true;
        for token in tokens.by_ref() {
            if let Some(variant) = variant.take() {
                let kind = match token {
                    Token::Mark(b'(') => Kind::Tuple,
                    Token::Mark(b'{') => Kind::Struct,
                    _ => Kind::Unit,
                };
                out.entry((name, variant)).or_default().insert(kind);
            }
            match token {
                Token::Word(word) if start => {
                    variant = Some(word);
                    start = false;
                }
                Token::Mark(b'(' | b'[' | b'{') => depth += 1,
                Token::Mark(b')' | b']' | b'}') => depth -= 1,
                Token::Mark(b',') if depth == 1 => start = true,
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
    }
    out
}

/// The names of the macros whose arguments are read.
fn read_macros() -> impl Iterator<Item = &'static str> {
    VALUE_MACROS.iter().copied().chain(["matches"])
}

/// The names of [`read_macros`] that `src` defines or imports something under,
/// which may hide the standard macro.
fn own_macros(src: &str) -> BTreeSet<&str> {
    let mut own = BTreeSet::new();
    if !read_macros().any(|m| src.contains(m)) {
        return own;
    }
    let read = |name: &str| read_macros().any(|m| m == name);
    let mut before = [None; 2];
    let mut in_use = false;
    for token in (Tokens { src, at: 0 }) {
        match (before, token) {
            ([_, Some(Token::Word("macro" | "crate" | "as"))], Token::Word(name))
            | (
                [Some(Token::Word("macro_rules")), Some(Token::Mark(b'!'))],
                Token::Word(name),
            )
            // The last name of a path in a `use`.
            | ([_, Some(Token::Word(name))], Token::Mark(b',' | b';' | b'}'))
                if read(name) && (in_use || matches!(token, Token::Word(_))) =>
            {
                own.insert(name);
            }
            _ => {}
        }
        match token {
            Token::Word("use") => in_use = true,
            Token::Mark(b';') => in_use = false,
            _ => {}
        }
        before = [before[1], Some(token)];
    }
    own
}

/// The other names that the `use`s of `src` give to something called one of
/// `wanted` (`X` in `use E::A as X`).
fn aliases<'a>(src: &'a str, wanted: &BTreeSet<&str>) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut before = [None; 2];
    let mut in_use = false;
    for token in (Tokens { src, at: 0 }) {
        match (before, token) {
            ([Some(Token::Word(name)), Some(Token::Word("as"))], Token::Word(alias))
                if in_use && alias != "_" && wanted.contains(name) =>
            {
                out.push(alias);
            }
            _ => {}
        }
        match token {
            Token::Word("use") => in_use = true,
            Token::Mark(b';') => in_use = false,
            _ => {}
        }
        before = [before[1], Some(token)];
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    /// A name, keyword or number, without a raw identifier's `r#`.
    Word(&'a str),
    Mark(u8),
    /// A string or character.
    Literal,
}

/// The tokens of a Rust text without its comments and attributes.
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
                // Not `word()`: in `r#r#x` the name is `r`, and a long chain of
                // `r#` would overflow the stack.
                self.at += 1;
                Token::Word(self.word_bytes())
            }
            _ => Token::Word(word),
        }
    }

    /// The next token; an attribute's are not left out.
    fn raw(&mut self) -> Option<Token<'a>> {
        loop {
            let b = self.byte(0)?;
            match (b, self.byte(1)) {
                (b'/', Some(b'/')) => self.skip_past("\n"),
                (b'/', Some(b'*')) => self.skip_block_comment(),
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

fn in_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii()
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let token = self.raw()?;
            let attribute = token == Token::Mark(b'#')
                && (self.byte(0) == Some(b'[') || self.rest().starts_with("!["));
            if !attribute {
                return Some(token);
            }
            let mut depth = 0usize;
            loop {
                match self.raw()? {
                    Token::Mark(b'[') => depth += 1,
                    Token::Mark(b']') if depth <= 1 => break,
                    Token::Mark(b']') => depth -= 1,
                    _ => {}
                }
            }
        }
    }
}

// ---------------------------------------------------------------- Enums

/// An enum in one version.
struct Def<'a> {
    home: Home<'a>,
    /// Each variant's kind; `None` if it is unclear.
    variants: BTreeMap<&'a str, Option<Kind>>,
    /// No variant is written with fields, not even `B()`.
    castable: bool,
    /// The variants that surely have a field.
    payload: BTreeSet<&'a str>,
}

/// A variant whose kind only `side` changed.
struct Changed {
    side: MergeSide,
    old: Kind,
    new: Kind,
}

/// The casts to a number that `side` broke: it gave the enum its first data.
struct Casts<'a> {
    side: MergeSide,
    /// A variant that got data, and its kind now.
    by: &'a str,
    new: Kind,
    /// The plain variants that the other side could cast, without those in
    /// [`Enum::changed`].
    variants: BTreeSet<&'a str>,
}

/// An enum with a [`Changed`] variant.
struct Enum<'a> {
    homes: [Home<'a>; 4],
    changed: BTreeMap<&'a str, Changed>,
    casts: Option<Casts<'a>>,
}

impl<'a> Enum<'a> {
    fn casts_by(&self, side: MergeSide) -> Option<&Casts<'a>> {
        self.casts.as_ref().filter(|c| c.side == side)
    }
}

impl<'a> Versions<'a> for Enum<'a> {
    fn home(&self, v: usize) -> &Home<'a> {
        &self.homes[v]
    }
}

/// The enums of `suspects` that every version defines once, in the same file,
/// with a variant whose kind one side changed. `None` when a file can't be
/// parsed again: it may define anything.
fn changed_enums<'a>(
    files: &[RustFile<'_, 'a>],
    suspects: &BTreeSet<&str>,
    opaque: &[&str],
) -> Option<BTreeMap<&'a str, Enum<'a>>> {
    // Every definition by name and version; `None` for one we can't use.
    let mut found: BTreeMap<&str, [Vec<Option<Def>>; 4]> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !src.contains("enum") || !names_any(src, suspects) {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() != "enum_item" {
                    return;
                }
                if let Some(name) = name(node, "name", src).filter(|n| suspects.contains(n)) {
                    found.entry(name).or_default()[v].push(definition(node, src, file));
                }
            });
        }
    }
    let mut out = BTreeMap::new();
    for (name, defs) in found {
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = defs.map(only) else {
            continue;
        };
        let moved = |d: &&Def| d.home.file != base.home.file;
        if [&ours, &theirs, &merged].iter().any(moved) || may_define(opaque, "enum", name) {
            continue;
        }
        let mut changed = BTreeMap::new();
        for (variant, old) in &base.variants {
            let kind = |d: &Def| d.variants.get(variant).copied().flatten();
            let (Some(old), Some(o), Some(t), Some(new)) =
                (*old, kind(&ours), kind(&theirs), kind(&merged))
            else {
                continue;
            };
            let side = match (o != old, t != old) {
                (true, false) if new == o => MergeSide::Ours,
                (false, true) if new == t => MergeSide::Theirs,
                _ => continue,
            };
            changed.insert(*variant, Changed { side, old, new });
        }
        if !changed.is_empty() {
            let casts = broken_casts(&base, &ours, &theirs, &merged, &changed);
            let homes = [base.home, ours.home, theirs.home, merged.home];
            let item = Enum {
                homes,
                changed,
                casts,
            };
            out.insert(name, item);
        }
    }
    Some(out)
}

/// The casts that one side broke, given the variants it `changed`.
fn broken_casts<'a>(
    base: &Def<'a>,
    ours: &Def<'a>,
    theirs: &Def<'a>,
    merged: &Def<'a>,
    changed: &BTreeMap<&'a str, Changed>,
) -> Option<Casts<'a>> {
    let (side, s, o) = match (ours.castable, theirs.castable) {
        (false, true) => (MergeSide::Ours, ours, theirs),
        (true, false) => (MergeSide::Theirs, theirs, ours),
        _ => return None,
    };
    if !base.castable {
        return None;
    }
    let (by, c) = changed.iter().find(|(variant, c)| {
        c.side == side && s.payload.contains(*variant) && merged.payload.contains(*variant)
    })?;
    let unit = |d: &Def, variant: &str| d.variants.get(variant) == Some(&Some(Kind::Unit));
    let variants = o
        .variants
        .keys()
        .copied()
        .filter(|v| unit(o, v) && unit(merged, v) && !changed.contains_key(v))
        .collect();
    Some(Casts {
        side,
        by,
        new: c.new,
        variants,
    })
}

/// The one usable definition of a version.
fn only(mut defs: Vec<Option<Def>>) -> Option<Def> {
    match defs.len() {
        1 => defs.pop()?,
        _ => None,
    }
}

/// Read an `enum_item`; `None` when it is inside a function, can't be read or
/// may be compiled out or rewritten.
fn definition<'a>(node: Node, src: &'a str, file: usize) -> Option<Def<'a>> {
    let (scope, nested) = scope(node, src)?;
    if nested || node.has_error() || !harmless_attributes(node, src) {
        return None;
    }
    let mut variants = BTreeMap::new();
    let mut castable = true;
    let mut payload = BTreeSet::new();
    let mut cfg = false;
    for child in children(node.child_by_field_name("body")?) {
        match child.kind() {
            "attribute_item" => {
                cfg |= !matches!(attribute(child, src), Some(a) if a != "cfg" && a != "cfg_attr");
            }
            "enum_variant" => {
                let variant = name(child, "name", src)?;
                let body = child.child_by_field_name("body");
                castable &= body.is_none();
                if body.is_some_and(has_field) {
                    payload.insert(variant);
                }
                let kind = match body.map(|b| b.kind()) {
                    _ if cfg => None,
                    None => Some(Kind::Unit),
                    Some("ordered_field_declaration_list") => Some(Kind::Tuple),
                    Some("field_declaration_list") => Some(Kind::Struct),
                    Some(_) => None,
                };
                variants
                    .entry(variant)
                    // Two of one name: which one is built is unclear.
                    .and_modify(|k| *k = None)
                    .or_insert(kind);
                cfg = false;
            }
            _ => {}
        }
    }
    let home = Home { file, scope };
    Some(Def {
        home,
        variants,
        castable,
        payload,
    })
}

/// Whether a variant's `body` surely has a field: it is not empty, and no
/// attribute may remove what is in it.
fn has_field(body: Node) -> bool {
    let fields = children(body);
    fields.iter().any(Node::is_named) && !fields.iter().any(|n| n.kind() == "attribute_item")
}

/// The path of an `attribute_item` (`serde`, `cxx::bridge`).
fn attribute<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    text(n.named_child(0)?.named_child(0)?, src)
}

/// Whether the enum `item` and the modules around it only have [`HARMLESS`]
/// attributes: no `#[cfg]`, and no macro that may rewrite it.
fn harmless_attributes(item: Node, src: &str) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        if !own_attributes_harmless(n, src) {
            return false;
        }
        next = n.parent();
    }
    true
}

/// [`harmless_attributes`] for the attributes of `n` itself.
fn own_attributes_harmless(n: Node, src: &str) -> bool {
    let mut above = n.prev_sibling();
    while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
        if a.kind() == "attribute_item"
            && !attribute(a, src).is_some_and(|path| HARMLESS.contains(&path))
        {
            return false;
        }
        above = a.prev_sibling();
    }
    true
}

// ---------------------------------------------------------------- Uses

/// How often one version of a file uses each variant, by enum and variant.
type Uses<'a> = BTreeMap<(&'a str, &'a str), Count<'a>>;

#[derive(Default)]
struct Count<'a> {
    n: usize,
    /// The first use under another name (`use E::A as X`): the name, and the
    /// line it is on.
    renamed: Option<(&'a str, usize)>,
}

/// A use of a variant, without its syntax tree.
struct Use<'a> {
    /// The enum as written (`E`, `crate::m::E`), or what `Self` stands for.
    path: &'a str,
    variant: &'a str,
    kind: Kind,
    /// It may be meant as a function ([`may_be_function`]).
    argument: bool,
    /// A plain variant that is cast to an integer type.
    cast: bool,
    /// The inline modules around it, and whether it is in a function there.
    scope: Vec<&'a str>,
    nested: bool,
}

/// The uses in version `v` of `file` of the variants `side` changed, in the
/// form they had before, and the casts it broke; those in a macro only if its
/// name is in `standard`. `None` when the file can't be parsed again.
fn old_uses<'a>(
    resolver: &Resolver<'_, '_, 'a, Enum<'a>>,
    side: MergeSide,
    wanted: &BTreeSet<&str>,
    standard: &BTreeSet<&str>,
    v: usize,
    file: usize,
) -> Option<Uses<'a>> {
    let f = &resolver.files[file];
    let src = f.src[v];
    let mut out = Uses::new();
    if !names_any(src, wanted) {
        return Some(out);
    }
    // The names a variant may have here. Read before the walk: a `use` may come
    // after the use of its name.
    let mut bound = wanted.clone();
    bound.extend(aliases(src, wanted));
    let mut names = Names::new(Target::Enum);
    let mut uses = Vec::new();
    let mut bare = Bare::default();
    walk(&*f.trees[v].get()?, |node| {
        names.add(node, src);
        uses.extend(read_use(node, src, wanted));
        bare.add(node, src, &bound);
        if node.kind() == "macro_invocation" {
            if standard.contains("matches") {
                uses.extend(matches_uses(node, src, wanted).into_iter().flatten());
            }
            uses.extend(
                argument_uses(node, src, wanted, standard)
                    .into_iter()
                    .flatten(),
            );
        }
    });
    let mut count = |name: &'a str,
                     variant: &'a str,
                     kind: Kind,
                     argument: bool,
                     cast: bool,
                     renamed: Option<(&'a str, usize)>| {
        let Some(e) = resolver.items.get(name) else {
            return;
        };
        let old = match e.changed.get(variant) {
            Some(c) => c.side == side && c.old == kind && !(argument && c.new == Kind::Tuple),
            None => {
                cast && e
                    .casts_by(side)
                    .is_some_and(|c| c.variants.contains(variant))
            }
        };
        if old {
            let count = out.entry((name, variant)).or_default();
            count.n += 1;
            count.renamed = count.renamed.or(renamed);
        }
    };
    for u in uses {
        let at = At {
            v,
            file,
            names: &names,
            scope: u.scope,
            nested: u.nested,
        };
        if let Some(name) = resolver.resolve(&segments(u.path), &at) {
            count(name, u.variant, u.kind, u.argument, u.cast, None);
        }
    }
    for u in &bare.uses {
        let Some((path, variant, import)) = bare.binding(u) else {
            continue;
        };
        let at = At {
            v,
            file,
            names: &names,
            scope: import.scope.clone(),
            nested: import.block.is_some(),
        };
        if let Some(name) = resolver.resolve(path, &at) {
            let renamed = (u.name != variant).then_some((u.name, u.line));
            count(name, variant, u.kind, u.argument, false, renamed);
        }
    }
    Some(out)
}

/// Read `node` as a use of a variant in `wanted`; `None` if it is none, or one
/// that fits several kinds.
fn read_use<'a>(node: Node, src: &'a str, wanted: &BTreeSet<&str>) -> Option<Use<'a>> {
    if !matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier") {
        return None;
    }
    let variant = name(node, "name", src).filter(|n| wanted.contains(n))?;
    let kind = kind_of_use(node)?;
    let path = match field_text(node, "path", src)? {
        "Self" => self_type(node, src)?,
        path => path,
    };
    let (scope, nested) = scope(node, src)?;
    Some(Use {
        path,
        variant,
        kind,
        argument: kind == Kind::Unit && may_be_function(node, src),
        cast: kind == Kind::Unit && is_cast(node, src),
        scope,
        nested,
    })
}

/// The uses of a variant in `wanted` in the pattern of `node`, a `matches!`.
/// `None` if it is another macro or its pattern is unclear.
///
/// A macro's arguments are only tokens in the tree, so what is no plain
/// pattern is left out.
fn matches_uses<'a>(node: Node, src: &'a str, wanted: &BTreeSet<&str>) -> Option<Vec<Use<'a>>> {
    if !matches!(
        segments(field_text(node, "macro", src)?).as_slice(),
        ["matches"] | ["std" | "core", "matches"] | ["", "std" | "core", "matches"]
    ) {
        return None;
    }
    let args = children(node)
        .into_iter()
        .find(|n| n.kind() == "token_tree")?;
    if !names_any(text(args, src)?, wanted) {
        return None;
    }
    let mut uses = Vec::new();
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
        for (before, path, after) in enum_paths(&tokens) {
            if matches!(
                before.map(Node::kind),
                None | Some("|" | "," | "&" | "&&" | "@" | ":")
            ) {
                uses.extend(pattern_use(node, src, wanted, path, after));
            }
        }
    }
    Some(uses)
}

/// The uses of a variant in `wanted` in the arguments of `node`, a macro of
/// [`VALUE_MACROS`] that is in `standard`. `None` if it is another macro or its
/// arguments are unclear.
///
/// Only tokens that surely stand around a whole value are accepted; anything
/// else is left out.
fn argument_uses<'a>(
    node: Node,
    src: &'a str,
    wanted: &BTreeSet<&str>,
    standard: &BTreeSet<&str>,
) -> Option<Vec<Use<'a>>> {
    let readable = |name: &str| VALUE_MACROS.contains(&name) && standard.contains(name);
    match segments(field_text(node, "macro", src)?).as_slice() {
        [name] | ["std" | "core" | "alloc", name] | ["", "std" | "core" | "alloc", name]
            if readable(name) => {}
        _ => return None,
    }
    let args = children(node)
        .into_iter()
        .find(|n| n.kind() == "token_tree")?;
    if !names_any(text(args, src)?, wanted) {
        return None;
    }
    let mut uses = Vec::new();
    // Each group with whether a plain variant in it may be meant as a function.
    // Not recursive: deep nesting would overflow the stack.
    let mut todo = vec![(inside(args), false)];
    while let Some((tokens, argument)) = todo.pop() {
        // An attribute may remove what follows it.
        if tokens.iter().any(|n| matches!(n.kind(), "#" | "$")) {
            return None;
        }
        // `[E::A; n]`
        if tokens.iter().any(|n| n.kind() == ";") {
            continue;
        }
        for (i, n) in tokens.iter().enumerate() {
            if n.kind() == "token_tree" {
                let before = tokens.get(..i).unwrap_or_default();
                let flag = group_argument(*n, before, argument, src, readable);
                todo.extend(flag.map(|flag| (inside(*n), flag)));
            }
        }
        for (before, [first, last, variant], after) in enum_paths(&tokens) {
            let before = before.map(Node::kind);
            if !matches!(before, None | Some("," | "&" | "&&" | "==" | "!=" | "=")) {
                continue;
            }
            let Some(variant) = text(*variant, src).and_then(|v| segments(v).pop()) else {
                continue;
            };
            if !wanted.contains(variant) {
                continue;
            }
            let (kind, argument) = match after.first().map(|n| (n.kind(), n)) {
                Some(("token_tree", group)) => match kind_of_group(*group) {
                    Some(kind) => (kind, false),
                    None => continue,
                },
                // Used as a value here, not passed on as a function.
                Some(("==" | "!=" | "." | "as", _)) => (Kind::Unit, false),
                None | Some((",", _)) => {
                    let compared = matches!(before, Some("==" | "!="));
                    (Kind::Unit, argument && !compared)
                }
                Some(_) => continue,
            };
            // Behind a `&`, the variant is not surely what is cast.
            let cast = !matches!(before, Some("&" | "&&"))
                && after.first().is_some_and(|n| n.kind() == "as")
                && after.get(1).is_some_and(|ty| is_integer(*ty, src));
            let read = token_use(node, src, [first, last], variant, kind, argument);
            uses.extend(read.map(|u| Use { cast, ..u }));
        }
    }
    Some(uses)
}

/// Whether a plain variant in `group`, which stands after the tokens `before`
/// in a macro's arguments, may be meant as a function. `outer` says so for the
/// tokens around it. `None` when `group` must not be read.
fn group_argument(
    group: Node,
    before: &[Node],
    outer: bool,
    src: &str,
    readable: impl Fn(&str) -> bool,
) -> Option<bool> {
    let open = group.child(0)?.kind();
    if open == "{" {
        return None;
    }
    let kind = |n: &Node| n.kind();
    if let [path @ .., name, bang] = before {
        if (name.kind(), bang.kind()) == ("identifier", "!") {
            let name = segments(text(*name, src)?).pop()?;
            let alone = path.last().map(kind) != Some("::");
            return (alone && readable(name)).then_some(false);
        }
    }
    let Some((last, path)) = before.split_last() else {
        return Some(outer);
    };
    Some(match last.kind() {
        "," | "&" | "&&" | "==" | "!=" | "=" => outer,
        "identifier" if open == "(" && matches!(text(*last, src), Some("Some" | "Ok" | "Err")) => {
            matches!(path.last().map(kind), Some("." | "::"))
        }
        // A call, or an index.
        _ => true,
    })
}

/// A path in a macro's arguments: the token before it, the first and the last
/// token of its enum and its variant, and the tokens after it.
type EnumPath<'n, 't> = (Option<&'n Node<'t>>, [&'n Node<'t>; 3], &'n [Node<'t>]);

/// The paths of two or more names directly in `tokens`.
fn enum_paths<'n, 't>(tokens: &'n [Node<'t>]) -> impl Iterator<Item = EnumPath<'n, 't>> {
    let mut at = 0;
    std::iter::from_fn(move || loop {
        let rest = tokens.get(at..).filter(|rest| !rest.is_empty())?;
        let len = path_len(rest);
        let before = at.checked_sub(1).and_then(|i| tokens.get(i));
        at += len.max(1);
        let (path, after) = rest.split_at(len);
        if let ([.., last, _, variant], Some(first)) = (path, path.first()) {
            return Some((before, [first, last, variant], after));
        }
    })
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

/// Read a path in the pattern of the `matches!` at `node`, given the `first`
/// and `last` token of its enum, its `variant`, and the tokens `after` it.
fn pattern_use<'a>(
    node: Node,
    src: &'a str,
    wanted: &BTreeSet<&str>,
    [first, last, variant]: [&Node; 3],
    after: &[Node],
) -> Option<Use<'a>> {
    let variant = segments(text(*variant, src)?).pop()?;
    if !wanted.contains(variant) {
        return None;
    }
    let (kind, after) = match after.split_first() {
        Some((group, after)) if group.kind() == "token_tree" => (kind_of_group(*group)?, after),
        _ => (Kind::Unit, after),
    };
    // Else it is the start of a range, or no pattern.
    if after
        .first()
        .is_some_and(|n| !matches!(n.kind(), "|" | ","))
    {
        return None;
    }
    // A pattern is no function.
    token_use(node, src, [first, last], variant, kind, false)
}

/// The use of `variant` in the arguments of the macro at `node`, given the
/// `first` and `last` token of its enum.
fn token_use<'a>(
    node: Node,
    src: &'a str,
    [first, last]: [&Node; 2],
    variant: &'a str,
    kind: Kind,
    argument: bool,
) -> Option<Use<'a>> {
    let path = match src.get(first.start_byte()..last.end_byte())? {
        "Self" => self_type(node, src)?,
        path => path,
    };
    let (scope, nested) = scope(node, src)?;
    Some(Use {
        path,
        variant,
        kind,
        argument,
        cast: false,
        scope,
        nested,
    })
}

/// The kind of variant that a path with `group` after it is written for.
fn kind_of_group(group: Node) -> Option<Kind> {
    let tokens = inside(group);
    let rest = |n: &Node| n.kind() == "..";
    match group.child(0)?.kind() {
        "(" => (!tokens.iter().any(rest)).then_some(Kind::Tuple),
        "{" => {
            let fields = || tokens.split(|n| n.kind() == ",").filter_map(<[_]>::first);
            let named = fields().any(|n| n.kind() != "integer_literal");
            (named && !fields().any(rest)).then_some(Kind::Struct)
        }
        _ => None,
    }
}

/// The kind of variant that the path `node` is written for.
fn kind_of_use(node: Node) -> Option<Kind> {
    let parent = node.parent()?;
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    if matches!(node.kind(), "scoped_type_identifier" | "type_identifier") {
        let fields = match parent.kind() {
            "struct_expression" if is("name") => children(parent.child_by_field_name("body")?),
            "struct_pattern" if is("type") => children(parent),
            _ => return None,
        };
        let mut named = false;
        for f in fields {
            match f.kind() {
                "remaining_field_pattern" | "base_field_initializer" => return None,
                "shorthand_field_initializer" => named = true,
                "field_initializer" | "field_pattern" => {
                    let field = f
                        .child_by_field_name("field")
                        .or_else(|| f.child_by_field_name("name"));
                    named |= field.is_some_and(|n| n.kind() != "integer_literal");
                }
                _ => {}
            }
        }
        return named.then_some(Kind::Struct);
    }
    match parent.kind() {
        "call_expression" if is("function") => Some(Kind::Tuple),
        "tuple_struct_pattern" if is("type") => {
            let rest = |n: &Node| n.kind() == "remaining_field_pattern";
            (!children(parent).iter().any(rest)).then_some(Kind::Tuple)
        }
        "scoped_identifier"
        | "scoped_type_identifier"
        | "scoped_use_list"
        | "visibility_modifier"
        | "attribute"
        | "macro_invocation"
        | "range_pattern" => None,
        k if k.starts_with("use_") || k.starts_with("generic_") => None,
        _ => Some(Kind::Unit),
    }
}

/// Whether the plain path `node` is an argument, also behind `&` or in
/// parentheses, of a call that may take a function.
fn may_be_function(node: Node, src: &str) -> bool {
    let mut parent = node.parent();
    while let Some(n) = parent {
        match n.kind() {
            "reference_expression" | "parenthesized_expression" => parent = n.parent(),
            "arguments" => {
                let callee = n
                    .parent()
                    .and_then(|call| field_text(call, "function", src));
                return !matches!(callee, Some("Some" | "Ok" | "Err"));
            }
            _ => return false,
        }
    }
    false
}

/// Whether the plain path `node`, also in parentheses, is cast to an integer
/// type.
fn is_cast(node: Node, src: &str) -> bool {
    let mut value = node;
    while let Some(parent) = value.parent() {
        match parent.kind() {
            "parenthesized_expression" => value = parent,
            "type_cast_expression" => {
                let ty = parent.child_by_field_name("type");
                return parent.child_by_field_name("value") == Some(value)
                    && ty.is_some_and(|ty| is_integer(ty, src));
            }
            _ => return false,
        }
    }
    false
}

fn is_integer(ty: Node, src: &str) -> bool {
    ty.kind() == "primitive_type" && text(ty, src).is_some_and(|t| INTEGERS.contains(&t))
}

/// The type of the `impl` around `node`, as written, without its generics.
fn self_type<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let mut parent = node.parent();
    while let Some(n) = parent {
        match n.kind() {
            "impl_item" => {
                let ty = n.child_by_field_name("type")?;
                let ty = match ty.kind() {
                    "generic_type" => ty.child_by_field_name("type")?,
                    _ => ty,
                };
                return text(ty, src);
            }
            // `Self` is something else there.
            "trait_item" | "enum_item" | "struct_item" | "union_item" => return None,
            _ => parent = n.parent(),
        }
    }
    None
}

// ---------------------------------------------------------------- Bare names

/// What one version of a file says about variants written without their enum.
#[derive(Default)]
struct Bare<'a> {
    imports: Vec<Import<'a>>,
    /// The names of wanted variants, also those a `use` gives them, that
    /// something other than an import may bind, wherever it is in the file.
    shadowed: BTreeSet<&'a str>,
    /// The same for a macro called as a statement, with the bytes of its block:
    /// an item it makes is seen in all of that block, and only there.
    shadowed_in: Vec<(&'a str, Range<usize>)>,
    uses: Vec<BareUse<'a>>,
}

/// One name, or one glob, of a `use`.
struct Import<'a> {
    /// The name it binds; `None` for a glob.
    name: Option<&'a str>,
    /// The full path, or a glob's without the `*`.
    path: Vec<&'a str>,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    /// The bytes of the block it is in; `None` for a module's own import.
    block: Option<Range<usize>>,
    /// No attribute that may remove it.
    clear: bool,
}

/// A variant's name, or another one a `use` gives it, where a value or a
/// pattern of the old form may stand.
struct BareUse<'a> {
    /// As written, which may not be the variant's own.
    name: &'a str,
    kind: Kind,
    /// It may be meant as a function ([`may_be_function`]).
    argument: bool,
    /// A plain `A` that is no pattern.
    expression: bool,
    at: usize,
    /// Counted from 1.
    line: usize,
    scope: Vec<&'a str>,
}

impl Import<'_> {
    /// How far it reaches: the smaller, the further in.
    fn reach(&self) -> usize {
        self.block.as_ref().map_or(usize::MAX, Range::len)
    }

    fn reaches(&self, u: &BareUse) -> bool {
        match &self.block {
            Some(block) => block.contains(&u.at),
            None => self.scope == u.scope,
        }
    }
}

impl<'a> Bare<'a> {
    fn add(&mut self, node: Node, src: &'a str, wanted: &BTreeSet<&str>) {
        match node.kind() {
            "use_declaration" => {
                self.add_import(node, src);
            }
            "function_item"
            | "function_signature_item"
            | "const_item"
            | "static_item"
            | "struct_item"
            | "union_item"
            | "enum_item"
            | "type_item"
            | "trait_item"
            | "mod_item"
            | "const_parameter"
            | "type_parameter" => {
                let name = name(node, "name", src).filter(|n| wanted.contains(n));
                self.shadowed.extend(name);
            }
            "macro_definition" => self.shadowed.extend(words(node, src, wanted)),
            "macro_invocation" => {
                let item = node
                    .parent()
                    .filter(|p| p.kind() == "expression_statement")
                    .unwrap_or(node);
                if let Some(block) = item.parent().filter(|p| p.kind() == "block") {
                    let names = words(node, src, wanted);
                    self.shadowed_in
                        .extend(names.into_iter().map(|n| (n, block.byte_range())));
                } else if !matches!(scope(item, src), Some((_, true))) {
                    self.shadowed.extend(words(node, src, wanted));
                }
                // Anywhere else in a function it makes no item that other code
                // sees: it is part of an expression, a pattern or an `impl`.
            }
            "identifier" | "type_identifier" => {
                let name = text(node, src).map(|t| t.strip_prefix("r#").unwrap_or(t));
                let Some(name) = name.filter(|n| wanted.contains(n)) else {
                    return;
                };
                if binds(node) {
                    self.shadowed.insert(name);
                } else if let Some((kind, expression)) = bare_kind(node) {
                    let Some((scope, _)) = scope(node, src) else {
                        return;
                    };
                    self.uses.push(BareUse {
                        name,
                        kind,
                        argument: expression && may_be_function(node, src),
                        expression,
                        at: node.start_byte(),
                        line: node.start_position().row + 1,
                        scope,
                    });
                }
            }
            _ => {}
        }
    }

    /// Read a `use_declaration`; `None` for one that no path leads to.
    fn add_import(&mut self, node: Node, src: &'a str) -> Option<()> {
        let (scope, nested) = scope(node, src)?;
        let block = match node.parent()? {
            _ if !nested => None,
            block if block.kind() == "block" => Some(block.byte_range()),
            _ => return None,
        };
        let clear = own_attributes_harmless(node, src);
        // Not recursive: deep nesting would overflow the stack.
        let mut todo = vec![(node.child_by_field_name("argument")?, Vec::new())];
        while let Some((node, prefix)) = todo.pop() {
            let joined = |n: Option<Node>| {
                let mut path: Vec<&'a str> = prefix.clone();
                path.extend(n.and_then(|n| text(n, src)).into_iter().flat_map(segments));
                path
            };
            let (name, path) = match node.kind() {
                "use_list" => {
                    todo.extend(children(node).into_iter().map(|n| (n, prefix.clone())));
                    continue;
                }
                "scoped_use_list" => {
                    let path = joined(node.child_by_field_name("path"));
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                    continue;
                }
                "use_wildcard" => (None, joined(node.named_child(0))),
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds `a`.
                    }
                    let alias = name(node, "alias", src).or(path.last().copied());
                    let Some(alias) = alias else { continue };
                    (Some(alias), path)
                }
                _ => continue,
            };
            self.imports.push(Import {
                name,
                path,
                scope: scope.clone(),
                block: block.clone(),
                clear,
            });
        }
        Some(())
    }

    /// The import that surely binds the name of `u`, with its path to the enum
    /// and the variant's own name.
    fn binding(&self, u: &BareUse<'a>) -> Option<(&[&'a str], &'a str, &Import<'a>)> {
        let by_macro =
            |(name, block): &(&str, Range<usize>)| *name == u.name && block.contains(&u.at);
        if self.shadowed.contains(u.name) || self.shadowed_in.iter().any(by_macro) {
            return None;
        }
        let visible = || self.imports.iter().filter(|i| i.reaches(u));
        let globs = || visible().filter(|i| i.name.is_none());
        let innermost = globs().map(Import::reach).min();
        let mut named = visible().filter(|i| i.name == Some(u.name));
        let (path, variant, import) = if let Some(import) = named.next() {
            let hidden = innermost.is_some_and(|reach| reach < import.reach());
            if hidden || named.next().is_some() {
                return None;
            }
            let (last, path) = import.path.split_last()?;
            (path, *last, import)
        } else {
            let mut nearest = globs().filter(|i| Some(i.reach()) == innermost);
            let import = nearest.next()?;
            if nearest.next().is_some() || (u.expression && import.block.is_none()) {
                return None;
            }
            (import.path.as_slice(), u.name, import)
        };
        import.clear.then_some((path, variant, import))
    }
}

/// The wanted names in the text of a macro or of a call of one: it may define
/// any of them.
fn words<'a>(node: Node, src: &'a str, wanted: &BTreeSet<&str>) -> Vec<&'a str> {
    let src = text(node, src).unwrap_or_default();
    (Tokens { src, at: 0 })
        .filter_map(|t| match t {
            Token::Word(word) if wanted.contains(word) => Some(word),
            _ => None,
        })
        .collect()
}

/// Whether the name `node` is a new binding, or would be one if no import had
/// it.
fn binds(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        "parameter" | "let_declaration" | "for_expression" => {
            parent.child_by_field_name("pattern") == Some(node)
        }
        "closure_parameters" | "mut_pattern" | "ref_pattern" => true,
        "captured_pattern" => parent.named_child(0) == Some(node),
        _ => false,
    }
}

/// The kind of variant that the single name `node` is written for, and whether
/// it is a plain expression. Only places known to hold a value or a pattern:
/// most names in a tree are something else.
fn bare_kind(node: Node) -> Option<(Kind, bool)> {
    let parent = node.parent()?;
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let expression = match parent.kind() {
        "call_expression" | "struct_expression" | "struct_pattern" => {
            return kind_of_use(node)
                .filter(|k| *k != Kind::Unit)
                .map(|k| (k, false));
        }
        "tuple_struct_pattern" if is("type") => return Some((kind_of_use(node)?, false)),
        "match_pattern" if is("condition") => return None,
        "field_pattern" | "let_condition" if !is("pattern") => return None,
        "match_pattern"
        | "or_pattern"
        | "tuple_pattern"
        | "slice_pattern"
        | "reference_pattern"
        | "tuple_struct_pattern"
        | "field_pattern"
        | "let_condition"
        | "captured_pattern" => false,
        "let_declaration" | "match_arm" | "field_initializer" | "const_item" | "static_item"
            if is("value") =>
        {
            true
        }
        "assignment_expression" if is("right") => true,
        "block"
        | "return_expression"
        | "binary_expression"
        | "array_expression"
        | "tuple_expression"
        | "reference_expression"
        | "parenthesized_expression"
        | "arguments" => true,
        _ => return None,
    };
    (node.kind() == "identifier").then_some((Kind::Unit, expression))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_changed_kind_opens_the_gate() {
        let base = "pub enum E<'a, T: Fn() -> u8> {\n    /// Doc, A(u8).\n    #[x(a, b = \"]\")]\n    A,\n    B(u32),\n    C { x: u32 },\n    D = b'}' as isize,\n}\nfn f() {}\n";
        assert!(base.contains("    A,"));
        for (what, old, new, want) in [
            ("nothing", "", "", false),
            ("a new variant", "    A,", "    A,\n    N(u8),", false),
            ("a removed variant", "    A,\n", "", false),
            ("another type", "B(u32)", "B(Vec<(u8, u8)>)", false),
            (
                "another field",
                "{ x: u32 }",
                "{ x: u32, y: [u8; 2] }",
                false,
            ),
            ("a number", "    A,", "    A = 1,", false),
            ("a doc comment", "A(u8)", "A { x: u8 }", false),
            (
                "a block comment",
                "    A,",
                "    A /* (u8) /* */ { */,",
                false,
            ),
            ("an attribute", "#[x(a, b", "#[x(A(u8), B, b", false),
            ("other code", "fn f() {}", "fn f() { let a = 'a'; }", false),
            ("other enum", "fn f() {}", "enum F { A(u8), B }", false),
            ("a raw name", "    A,", "    r#A,", false),
            ("unit to tuple", "    A,", "    A(u8),", true),
            ("unit to struct", "    A,", "    A { x: u8 },", true),
            ("tuple to unit", "B(u32)", "B", true),
            ("tuple to struct", "B(u32)", "B { x: u32 }", true),
            ("struct to unit", "C { x: u32 }", "C", true),
            ("struct to tuple", "C { x: u32 }", "C(u32)", true),
            ("after a literal", "D = b'}' as isize", "D(u8)", true),
        ] {
            let side = base.replacen(old, new, 1);
            assert!(old == new || side != base, "{what}");
            for src in [[base, &side, base, &side], [base, base, &side, &side]] {
                assert_eq!(!suspects(&src).is_empty(), want, "{what}");
            }
        }
    }

    #[test]
    fn text_that_is_no_enum_is_skipped() {
        for src in [
            "",
            "enum",
            "enum E",
            "enum E {",
            "enum E;",
            "// enum E { A, }",
            "/* enum E { A, } */",
            "/* /* */ enum E { A, }",
            "\"enum E { A, }\"",
            "\"\\\" enum E { A, }\"",
            "r#\"\" enum E { A, }\"#",
            "br\"\\\" ; b\"enum E { A, }\"",
            "\"\\",
            "'\\",
            "'",
            "#[",
            "#[enum E { A, }]",
            "r#",
            "é'é",
        ] {
            assert!(written_kinds(src).is_empty(), "{src}");
        }
    }

    #[test]
    fn a_macro_of_its_own_with_a_standard_name_is_seen() {
        let cases: &[(&str, &[&str])] = &[
            ("macro_rules! matches { () => {} }", &["matches"]),
            (
                "#[macro_export]\nmacro_rules ! r#matches { () => {} }",
                &["matches"],
            ),
            ("pub macro matches($e:expr) {}", &["matches"]),
            ("#[macro_use]\nextern crate matches;", &["matches"]),
            ("extern crate other as matches;", &["matches"]),
            ("use other::matches;", &["matches"]),
            ("pub(crate) use matches;", &["matches"]),
            ("use other::{matches, y};", &["matches"]),
            ("use other::{y, matches};", &["matches"]),
            ("use other::y as matches;", &["matches"]),
            ("", &[]),
            ("fn f() { matches!(e, E::A); }", &[]),
            ("use a::b; fn f() { let matches = 1; g(matches, 2); }", &[]),
            ("fn f() { s.matches(\"x\"); }", &[]),
            ("use a::matches::B;", &[]),
            ("macro_rules! my_matches { () => {} }", &[]),
            ("macro_rules! m { () => { matches!(e, E::A) } }", &[]),
            ("// macro_rules! matches { () => {} }", &[]),
            ("/* use other::matches; */", &[]),
            ("use pretty_assertions::assert_eq;", &["assert_eq"]),
            ("use std::vec::Vec;", &[]),
            ("fn f() { vec![println!(\"\"), format!(\"\")]; }", &[]),
            (
                "macro_rules! vec { () => {} }\nuse a::{format, b};",
                &["format", "vec"],
            ),
            // The `;` ends the first `use`.
            ("use a::vec; fn f() { g(format, 2); }", &["vec"]),
        ];
        for (src, want) in cases {
            assert_eq!(own_macros(src), want.iter().copied().collect(), "{src}");
        }
    }

    #[test]
    fn the_other_names_of_a_variant_are_read_from_its_imports() {
        let cases: &[(&str, &[&str])] = &[
            ("use E::A as X;", &["X"]),
            ("pub(crate) use a::{E::{B as Y, r#A as r#X}, c};", &["X"]),
            ("use E::A /* as Z */ as // Z\n X;", &["X"]),
            ("use E::A as X; use F::A as Y;", &["X", "Y"]),
            ("fn f() { X; use E::A as X; }", &["X"]),
            ("use E::A as _;", &[]),
            ("use E::B as A;", &[]),
            ("use E::A; fn f() { A as u8; }", &[]),
            ("// use E::A as X;", &[]),
            ("use E::A as", &[]),
            ("", &[]),
        ];
        for (src, want) in cases {
            assert_eq!(aliases(src, &BTreeSet::from(["A"])), *want, "{src}");
        }
    }

    #[test]
    fn a_long_chain_of_raw_prefixes_does_not_overflow_the_stack() {
        for prefix in ["r#", "br#", "cr#"] {
            let chain = prefix.repeat(200_000);
            let base = format!("m!({chain}x);\nenum E {{ A, }}");
            let side = format!("m!({chain}x);\nenum E {{ A(u8), }}");
            assert_eq!(written_kinds(&base)[&("E", "A")], [Kind::Unit].into());
            assert_eq!(suspects(&[&base, &side, &base, &side]), ["E"]);
        }
    }

    #[test]
    fn a_deeply_nested_import_does_not_overflow_the_stack() {
        let (open, close) = ("{".repeat(20_000), "}".repeat(20_000));
        let src = format!("use a::{open}E::*{close};");
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(&src, None).unwrap();
        let mut bare = Bare::default();
        walk(&tree, |node| bare.add(node, &src, &BTreeSet::from(["A"])));
        let paths: Vec<_> = bare.imports.iter().map(|i| i.path.as_slice()).collect();
        assert_eq!(paths, [["a", "E"]]);
    }

    #[test]
    fn literals_and_lifetimes_end_where_they_should() {
        for before in [
            "'\"'",
            "'\\''",
            "'\\u{41}'",
            "&'a",
            "'é'",
            "b'\"'",
            "r\"\\\"",
            "r##\"\"#\"##",
            "#![x]",
            "é",
        ] {
            let src = format!("{before} enum E {{ A, }}");
            let kinds = written_kinds(&src);
            assert_eq!(kinds.len(), 1, "{src}");
            assert_eq!(kinds[&("E", "A")], [Kind::Unit].into(), "{src}");
        }
    }
}
