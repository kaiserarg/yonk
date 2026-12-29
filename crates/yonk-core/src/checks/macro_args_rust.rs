//! `println!("{}", crate::a::f(1))`, `format!("{}", crate::a::K::f(1))` and
//! `vec![crate::a::E::A]` in Rust after the other side changed `f`'s parameters
//! or renamed the variant. Git merges this cleanly, but the result does not
//! compile. The parser gives a macro's arguments as plain tokens, so
//! [`super::arity`] and [`super::broken_references`] don't see what is in them.
//!
//! # What is reported
//!
//! - [`FindingKind::ArityMismatch`]: one side changed how many parameters a free
//!   function has, or an associated function without `self` that is called by
//!   its type's path (`K::f(1)`); the other added a call with the old number of
//!   arguments.
//! - [`FindingKind::BrokenReference`]: one side renamed or removed an enum's
//!   variant, the other added an `E::A`.
//!
//! Both only in the arguments of the standard macros that take expressions
//! ([`MACROS`]), also in each other's and as `std::println!`. The function,
//! type or enum must be defined once in every version, in the same place, and
//! the path must lead to it: `crate::`, `self::` or `super::`, a module the file
//! declares, or one import of the name. An associated function must be in an
//! `impl K` in the module of its type. The side that changed it must have no
//! old use left, else it was broken before the merge or is misread here. There
//! is one finding for each function or variant and file, and none where
//! another check has reported the same name.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a definition under `#[cfg]` or an attribute not known to leave it alone,
//!   also on a module around it, and any `#[path]` in the merge;
//! - a function whose name a macro's tokens may define, and one with an
//!   attribute on a parameter;
//! - an associated function whose name a trait or an `impl T for ..` in the
//!   files read has too;
//! - a variant whose name some text gives a constant, function or type
//!   (`const A: E = E::A2` keeps `E::A` valid), or that a macro called as an
//!   item mentions;
//! - all arguments of a macro with an attribute, a `$` or an item in them, and
//!   a macro that the merge defines, or the file imports, under its name;
//! - a call with a `|`, `<` or `>` between its arguments: a comma may belong to
//!   a closure or to generics;
//! - a bare `f(1)` when anything else in the file may bind `f`: a pattern, a
//!   constant, another macro that mentions it.
//!
//! Known misses: any other macro (`matches!`, `log::info!`), functions with
//! `self` (`k.f(1)`, `K::f(k, 1)`), `Self::f(1)`, `K::<T>::f(1)`, `<K>::f(1)`, an
//! `impl` in another module than its type, `f::<T>(1)`, tuple structs and
//! variants whose fields changed, `use a::f as g`, a module reached by an import
//! (`use crate::a; a::f(1)`), `Self::A`, a variant without its enum, glob
//! imports other than `super::*`, and names that are defined twice.
//!
//! Not seen, so that a finding may be wrong: a glob import or a `#[macro_use]`
//! that replaces a standard macro with one from outside the merge's files.
//!
//! # Cost
//!
//! A text scan of the changed files, and only if a file that the other side
//! changed calls one of the macros. Only when a function's number of parameters
//! differs there, or a variant is gone, and such a file names it: one walk of
//! each version of the files with that name.

use super::paths_rust::{
    children, may_define, name, scope, segments, text, At, Home, Names, Resolver, RustFile, Target,
    Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS,
    THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tree_sitter::Node;

/// Attributes that change neither whether an item exists nor what it is.
const HARMLESS: &[&str] = &[
    "allow",
    "cold",
    "deny",
    "deprecated",
    "doc",
    "expect",
    "forbid",
    "inline",
    "must_use",
    "no_mangle",
    "target_feature",
    "track_caller",
    "warn",
];

/// Attributes that leave a type and an enum's variants alone.
const HARMLESS_ON_ENUMS: &[&str] = &["derive", "non_exhaustive", "repr", "serde"];

/// The standard macros whose arguments are all expressions, apart from format
/// strings.
const MACROS: &[&str] = &[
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
    "format_args",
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

/// The crates that have the [`MACROS`].
const STD: &[&str] = &["std", "core", "alloc"];

const VERSIONS: [usize; 4] = [BASE, OURS, THEIRS, MERGED];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let texts: Vec<[&str; 4]> = rust().map(|f| f.src).collect();
    let wanted = candidates(&texts);
    if wanted.is_empty() || texts.iter().flatten().any(|s| moves_modules(s)) {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    // `None`: a version can't be parsed again, so its uses are unknown.
    let found = findings(&files, &wanted, opaque).unwrap_or_default();
    // Only other checks' findings: a free `f` here is not `K::f`.
    let others = out.len();
    for (finding, also) in found {
        let known = out.iter().take(others).any(|f| {
            f.kind != FindingKind::BothEdited
                && f.path == finding.path
                && f.side == finding.side
                && (f.symbol == finding.symbol || f.symbol == also)
        });
        if !known {
            out.push(finding);
        }
    }
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

fn version(side: MergeSide) -> usize {
    match side {
        MergeSide::Ours => OURS,
        MergeSide::Theirs => THEIRS,
    }
}

// ---------------------------------------------------------------- Text gate

/// What a side may have changed, by a look at the text alone.
#[derive(Debug, Default, PartialEq, Eq)]
struct Candidates<'a> {
    /// Functions with another number of parameters.
    fns: BTreeSet<&'a str>,
    /// The variants that are gone, by enum.
    variants: BTreeMap<&'a str, BTreeSet<&'a str>>,
}

impl Candidates<'_> {
    fn is_empty(&self) -> bool {
        self.fns.is_empty() && self.variants.is_empty()
    }

    /// Whether `src` names a function or an enum of these.
    fn named_in(&self, src: &str) -> bool {
        let mut names = self.fns.iter().chain(self.variants.keys());
        names.any(|n| mentions(src, n))
    }

    fn is_variant(&self, name: &str) -> bool {
        self.variants.values().any(|v| v.contains(name))
    }
}

/// The functions and variants that a side may have changed and that a file the
/// other side changed names, next to one of the [`MACROS`]. The trees decide.
fn candidates<'a>(files: &[[&'a str; 4]]) -> Candidates<'a> {
    let mut out = Candidates::default();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (v, other) = (version(side), version(side.other()));
        let users: Vec<&str> = files
            .iter()
            .filter(|src| src[other] != src[BASE] && calls_macro(src[MERGED]))
            .map(|src| src[MERGED])
            .collect();
        if users.is_empty() {
            continue;
        }
        for src in files {
            if src[v] == src[BASE] || src[MERGED] == src[BASE] {
                continue;
            }
            let [base, new, merged] = [BASE, v, MERGED].map(|v| written(src[v]));
            for (name, old) in &base.fns {
                let changed = |w: &Written| w.fns.get(name).is_some_and(|new| differ(old, new));
                if changed(&new) && changed(&merged) && users.iter().any(|u| mentions(u, name)) {
                    out.fns.insert(name);
                }
            }
            for (name, old) in &base.variants {
                let (Some(new), Some(merged)) = (new.variants.get(name), merged.variants.get(name))
                else {
                    continue;
                };
                for variant in old.difference(new).filter(|v| !merged.contains(*v)) {
                    if users
                        .iter()
                        .any(|u| mentions(u, name) && mentions(u, variant))
                    {
                        out.variants.entry(name).or_default().insert(variant);
                    }
                }
            }
        }
    }
    out
}

/// Whether a number of parameters in `old` became another one in `new`: more
/// than a function that was only added or removed.
fn differ(old: &[usize], new: &[usize]) -> bool {
    let less = |a: &[usize], b: &[usize]| {
        let count = |list: &[usize], n| list.iter().filter(|x| **x == n).count();
        b.iter().any(|&n| count(a, n) < count(b, n))
    };
    less(new, old) && less(old, new)
}

/// Whether `src` has one of the [`MACROS`] before a `!`.
fn calls_macro(src: &str) -> bool {
    src.match_indices('!').any(|(i, _)| {
        let before = src.get(..i).unwrap_or_default().trim_end();
        let word = before.rsplit(|c| !is_word(c)).next();
        word.is_some_and(|w| MACROS.contains(&w))
    })
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// What a text defines, by name.
#[derive(Default)]
struct Written<'a> {
    /// The number of parameters of each function without `self`.
    fns: BTreeMap<&'a str, Vec<usize>>,
    /// The variants of each enum.
    variants: BTreeMap<&'a str, BTreeSet<&'a str>>,
}

fn written(src: &str) -> Written<'_> {
    let mut out = Written::default();
    let mut tokens = Tokens { src, at: 0 };
    while let Some(token) = tokens.next() {
        let is_fn = token == Token::Word("fn");
        if !is_fn && token != Token::Word("enum") {
            continue;
        }
        let Some(Token::Word(name)) = tokens.next() else {
            continue;
        };
        if is_fn {
            if let Some(n) = written_params(&mut tokens) {
                out.fns.entry(name).or_default().push(n);
            }
        } else if let Some(variants) = written_variants(&mut tokens) {
            out.variants.entry(name).or_default().extend(variants);
        }
    }
    out
}

/// The number of parameters of the function whose name was just read; `None`
/// for a method with `self`.
fn written_params(tokens: &mut Tokens) -> Option<usize> {
    let mut angles = 0usize;
    let mut arrow = false;
    // Past the generics.
    loop {
        let token = tokens.next()?;
        match token {
            Token::Mark(b'<') => angles += 1,
            Token::Mark(b'>') if !arrow => angles = angles.saturating_sub(1),
            Token::Mark(b'(') if angles == 0 => break,
            Token::Mark(b';' | b'}') if angles == 0 => return None,
            _ => {}
        }
        arrow = token == Token::Mark(b'-');
    }
    let (mut depth, mut angles) = (0usize, 0usize);
    let mut count = 0;
    // What the parameter being read has so far.
    let (mut some, mut typed) = (false, false);
    loop {
        let token = tokens.next()?;
        let top = depth == 0 && angles == 0;
        match token {
            Token::Mark(b',') if top => {
                count += usize::from(some);
                (some, typed) = (false, false);
                continue;
            }
            Token::Mark(b')') if depth == 0 => return Some(count + usize::from(some)),
            Token::Mark(b'(' | b'[' | b'{') => depth += 1,
            Token::Mark(b')' | b']' | b'}') => depth = depth.saturating_sub(1),
            Token::Mark(b'<') => angles += 1,
            Token::Mark(b'>') if !arrow => angles = angles.saturating_sub(1),
            Token::Mark(b':') if top => typed = true,
            Token::Word("self") if top && !typed => return None,
            _ => {}
        }
        some = true;
        arrow = token == Token::Mark(b'-');
    }
}

/// The variants of the enum whose name was just read.
fn written_variants<'a>(tokens: &mut Tokens<'a>) -> Option<Vec<&'a str>> {
    let open = tokens.find(|t| matches!(t, Token::Mark(b'{' | b';')))?;
    if open != Token::Mark(b'{') {
        return None;
    }
    let mut out = Vec::new();
    let mut depth = 1usize;
    let mut start = true;
    for token in tokens.by_ref() {
        match token {
            Token::Word(word) if start => {
                out.push(word);
                start = false;
            }
            Token::Mark(b'(' | b'[' | b'{') => depth += 1,
            Token::Mark(b')' | b']' | b'}') => depth = depth.saturating_sub(1),
            Token::Mark(b',') if depth == 1 => start = true,
            _ => {}
        }
        if depth == 0 {
            break;
        }
    }
    Some(out)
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
                    depth = depth.saturating_sub(1);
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

/// What follows the whole word `word` at the start of `text`.
fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(word)?;
    (!rest.starts_with(is_word)).then(|| rest.trim_start())
}

/// The [`MACROS`] that some text of the merge defines itself.
fn redefined_macros(files: &[RustFile], opaque: &[&str]) -> HashSet<&'static str> {
    let mut out = HashSet::new();
    let texts = files.iter().flat_map(|f| f.src);
    for src in texts.chain(opaque.iter().copied()) {
        for (i, _) in src.match_indices("macro") {
            let (_, rest) = src.split_at(i);
            let name = keyword(rest, "macro_rules")
                .and_then(|rest| rest.strip_prefix('!'))
                .or_else(|| keyword(rest, "macro"))
                .map(str::trim_start)
                .map(|rest| rest.strip_prefix("r#").unwrap_or(rest))
                .and_then(|rest| rest.split(|c| !is_word(c)).next());
            out.extend(MACROS.iter().filter(|m| Some(**m) == name));
        }
    }
    out
}

/// Whether `src` may give a type an associated item `name`, so that `E::name`
/// is valid without a variant.
fn may_associate(src: &str, name: &str) -> bool {
    src.match_indices(name).any(|(i, _)| {
        let (before, rest) = src.split_at(i);
        let before = before.strip_suffix("r#").unwrap_or(before);
        let kind = before.trim_end();
        keyword(rest, name).is_some()
            && kind.len() < before.len()
            && kind
                .rsplit(|c| !is_word(c))
                .next()
                .is_some_and(|k| matches!(k, "const" | "fn" | "type"))
    })
}

// ---------------------------------------------------------------- Facts

/// A definition in one version; `None` when it can't be used.
type Def<'a, T> = Option<(Home<'a>, T)>;

/// The definitions of each name, by version.
type Defs<'a, T> = BTreeMap<&'a str, [Vec<Def<'a, T>>; 4]>;

/// The associated functions without `self`, by type and name, and their number
/// of parameters. The home is the `impl`'s.
type Members<'a> = BTreeMap<(&'a str, &'a str), [Vec<Def<'a, usize>>; 4]>;

/// A call by path of a candidate function, or a use of a candidate variant.
struct Use<'a> {
    /// The path as written, with the variant.
    path: Vec<&'a str>,
    /// The number of arguments of a call; `None` for a variant.
    args: Option<usize>,
    /// The inline modules around it, and whether it is in an item there.
    scope: Vec<&'a str>,
    nested: bool,
    /// The [`MACROS`] whose arguments it is in; none for a variant in plain
    /// code.
    macros: Vec<&'a str>,
}

impl<'a> Use<'a> {
    fn at<'n>(&self, file: usize, v: usize, names: &'n Names<'a>) -> At<'n, 'a> {
        At {
            v,
            file,
            names,
            scope: self.scope.clone(),
            nested: self.nested,
        }
    }
}

/// What one version of a file has of the candidates.
struct Facts<'a> {
    /// For paths to a function.
    fn_names: Names<'a>,
    /// For paths to an enum.
    enum_names: Names<'a>,
    /// For paths to a type with associated functions.
    type_names: Names<'a>,
    uses: Vec<Use<'a>>,
    /// What else a candidate function's bare name may be: a pattern's variable,
    /// a constant, or something of a macro that mentions it.
    unclear: HashSet<&'a str>,
    /// The [`MACROS`] it imports from elsewhere.
    imported: HashSet<&'static str>,
    /// The candidate variants that a macro called as an item mentions.
    in_item_macros: HashSet<&'a str>,
}

/// What the versions of all files have of the candidates.
struct Reader<'w, 'a> {
    wanted: &'w Candidates<'a>,
    fns: Defs<'a, usize>,
    enums: Defs<'a, BTreeSet<&'a str>>,
    /// Every struct, enum and union; none without a candidate function.
    types: Defs<'a, ()>,
    members: Members<'a>,
    /// The candidate functions that a trait, its `impl` or a macro's tokens
    /// have in some version.
    trait_fns: HashSet<&'a str>,
}

impl<'a> Reader<'_, 'a> {
    /// Reads version `v` of a file; `None` when it can't be parsed again.
    fn read(&mut self, f: &RustFile<'_, 'a>, file: usize, v: usize) -> Option<Facts<'a>> {
        let src = f.src[v];
        let mut facts = Facts {
            fn_names: Names::new(Target::Trait),
            enum_names: Names::new(Target::Enum),
            type_names: Names::new(Target::Enum),
            uses: Vec::new(),
            unclear: HashSet::new(),
            imported: HashSet::new(),
            in_item_macros: HashSet::new(),
        };
        walk(&*f.trees[v].get()?, |node| {
            facts.fn_names.add(node, src);
            facts.enum_names.add(node, src);
            // Not the types looked for: nothing would resolve.
            if !matches!(node.kind(), "struct_item" | "union_item") {
                facts.type_names.add(node, src);
            }
            facts.add(node, src, self.wanted);
            self.add_definition(node, src, file, v);
        });
        Some(facts)
    }

    fn add_definition(&mut self, node: Node, src: &'a str, file: usize, v: usize) {
        match node.kind() {
            "function_item" | "function_signature_item" => {
                let name = name(node, "name", src).filter(|n| self.wanted.fns.contains(n));
                let Some(name) = name else {
                    return;
                };
                if let Some(owner) = owner(node) {
                    self.add_member(node, owner, name, src, file, v);
                } else {
                    let def = function(node, src, file);
                    self.fns.entry(name).or_default()[v].push(def);
                }
            }
            kind @ ("struct_item" | "enum_item" | "union_item") => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                if !self.wanted.fns.is_empty() {
                    let def = type_home(node, src, file).map(|home| (home, ()));
                    self.types.entry(name).or_default()[v].push(def);
                }
                if kind == "enum_item" && self.wanted.variants.contains_key(name) {
                    let def = enumeration(node, src, file);
                    self.enums.entry(name).or_default()[v].push(def);
                }
            }
            // A definition in a macro's tokens: what it makes is unknown.
            kind @ ("fn" | "enum" | "struct" | "type" | "trait")
                if node.parent().is_some_and(|p| p.kind() == "token_tree") =>
            {
                let mut next = node.next_sibling();
                while let Some(n) = next.filter(Node::is_extra) {
                    next = n.next_sibling();
                }
                let Some(name) = next.and_then(|n| plain_text(n, src)) else {
                    return;
                };
                if kind == "fn" {
                    if self.wanted.fns.contains(name) {
                        self.fns.entry(name).or_default()[v].push(None);
                        self.trait_fns.insert(name);
                    }
                    return;
                }
                if !self.wanted.fns.is_empty() {
                    self.types.entry(name).or_default()[v].push(None);
                }
                if kind == "enum" && self.wanted.variants.contains_key(name) {
                    self.enums.entry(name).or_default()[v].push(None);
                }
            }
            _ => {}
        }
    }

    /// Adds the candidate function `item` of the `impl` or trait `owner`.
    fn add_member(
        &mut self,
        item: Node,
        owner: Node,
        name: &'a str,
        src: &'a str,
        file: usize,
        v: usize,
    ) {
        if owner.kind() == "trait_item" || owner.child_by_field_name("trait").is_some() {
            self.trait_fns.insert(name);
            return;
        }
        let mut of = owner.child_by_field_name("type");
        if let Some(generic) = of.filter(|n| n.kind() == "generic_type") {
            of = generic.child_by_field_name("type");
        }
        let (of, def) = match of.map(|n| (n, n.kind())) {
            Some((n, "type_identifier")) => (plain_text(n, src), member(item, owner, src, file)),
            // A type of another module: which one is unknown.
            Some((n, "scoped_type_identifier")) => (self::name(n, "name", src), None),
            _ => return,
        };
        if let Some(of) = of {
            self.members.entry((of, name)).or_default()[v].push(def);
        }
    }
}

/// The free function `item` and its number of parameters.
fn function<'a>(item: Node, src: &'a str, file: usize) -> Def<'a, usize> {
    let (scope, false) = scope(item, src)? else {
        return None;
    };
    if item.kind() != "function_item" || !always_there(item, src, &[]) {
        return None;
    }
    Some((Home { file, scope }, parameters(item)?))
}

/// The associated function `item` of the inherent `impl` around it.
fn member<'a>(item: Node, owner: Node, src: &'a str, file: usize) -> Def<'a, usize> {
    let (scope, false) = scope(owner, src)? else {
        return None;
    };
    if !always_there(item, src, &[]) {
        return None;
    }
    Some((Home { file, scope }, parameters(item)?))
}

/// The place of the struct, enum or union `item`.
fn type_home<'a>(item: Node, src: &'a str, file: usize) -> Option<Home<'a>> {
    let (scope, false) = scope(item, src)? else {
        return None;
    };
    always_there(item, src, HARMLESS_ON_ENUMS).then_some(Home { file, scope })
}

/// The number of parameters of the function `item`; `None` with `self` or
/// anything unclear.
fn parameters(item: Node) -> Option<usize> {
    let mut count = 0;
    for param in children(item.child_by_field_name("parameters")?) {
        match param.kind() {
            "parameter" => count += 1,
            // `self`, `...`, or an attribute like `#[cfg]`.
            _ if param.is_named() => return None,
            _ => {}
        }
    }
    Some(count)
}

/// The enum `item` and its variants.
fn enumeration<'a>(item: Node, src: &'a str, file: usize) -> Def<'a, BTreeSet<&'a str>> {
    let (scope, false) = scope(item, src)? else {
        return None;
    };
    if !always_there(item, src, HARMLESS_ON_ENUMS) {
        return None;
    }
    let mut variants = BTreeSet::new();
    for child in children(item.child_by_field_name("body")?) {
        match child.kind() {
            "attribute_item" if matches!(attribute(child, src)?, "cfg" | "cfg_attr") => {
                return None;
            }
            "enum_variant" => {
                variants.insert(name(child, "name", src)?);
            }
            _ => {}
        }
    }
    Some((Home { file, scope }, variants))
}

/// The path of an `attribute_item` (`serde`, `cxx::bridge`).
fn attribute<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    text(n.named_child(0)?.named_child(0)?, src)
}

/// Whether `item` and what is around it have only [`HARMLESS`] attributes, or
/// ones in `more`: no `#[cfg]`, and no macro that may rewrite it.
fn always_there(item: Node, src: &str, more: &[&str]) -> bool {
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            let harmless =
                || attribute(a, src).is_some_and(|p| HARMLESS.contains(&p) || more.contains(&p));
            if a.kind() == "attribute_item" && !harmless() {
                return false;
            }
            above = a.prev_sibling();
        }
        next = n.parent();
    }
    true
}

impl<'a> Facts<'a> {
    fn add(&mut self, node: Node, src: &'a str, wanted: &Candidates<'a>) {
        match node.kind() {
            "macro_invocation" => self.add_macro(node, src, wanted),
            "macro_definition" => self.add_unclear(node, src, wanted),
            "const_item" | "static_item" | "const_parameter" => {
                self.unclear.extend(name(node, "name", src));
            }
            "identifier" | "shorthand_field_identifier" => {
                let name = plain_text(node, src).filter(|n| wanted.fns.contains(n));
                self.unclear.extend(name.filter(|_| is_binding(node)));
            }
            // In plain code it only tells that the variant's side still has it.
            "scoped_identifier" => {
                let path = text(node, src).map(segments).filter(|p| {
                    p.len() > 1 && p.last().is_some_and(|variant| wanted.is_variant(variant))
                });
                if let (Some(path), Some((scope, nested))) = (path, scope(node, src)) {
                    self.uses.push(Use {
                        path,
                        args: None,
                        scope,
                        nested,
                        macros: Vec::new(),
                    });
                }
            }
            "use_declaration" => {
                let path = node.child_by_field_name("argument");
                if let Some(path) = path.and_then(|p| text(p, src)) {
                    let from_std = segments(path).first().is_some_and(|s| STD.contains(s))
                        && !mentions(path, "as");
                    if !from_std {
                        let names = MACROS.iter().filter(|m| imports(path, m));
                        self.imported.extend(names);
                    }
                }
            }
            _ => {}
        }
    }

    /// The macro at `node` may bind any name it mentions.
    fn add_unclear(&mut self, node: Node, src: &'a str, wanted: &Candidates<'a>) {
        let inside = text(node, src).unwrap_or_default();
        let names = wanted.fns.iter().filter(|n| mentions(inside, n));
        self.unclear.extend(names);
    }

    /// Adds the uses in the arguments of the macro call `node`, if it is one
    /// of the [`MACROS`].
    fn add_macro(&mut self, node: Node, src: &'a str, wanted: &Candidates<'a>) {
        let path = node.child_by_field_name("macro");
        let path = path.and_then(|p| text(p, src)).map(segments);
        if is_item(node) {
            let inside = text(node, src).unwrap_or_default();
            let variants = wanted.variants.values().flatten();
            self.in_item_macros
                .extend(variants.filter(|v| mentions(inside, v)));
        }
        let Some(outer) = path.and_then(|p| std_macro(&p)) else {
            self.add_unclear(node, src, wanted);
            return;
        };
        let args = children(node)
            .into_iter()
            .find(|n| n.kind() == "token_tree")
            .filter(|n| text(*n, src).is_some_and(|args| wanted.named_in(args)));
        if let (Some(args), Some((scope, nested))) = (args, scope(node, src)) {
            let uses = self.arguments(args, outer, src, wanted);
            self.uses
                .extend(uses.unwrap_or_default().into_iter().map(|u| Use {
                    scope: scope.clone(),
                    nested,
                    ..u
                }));
        }
    }

    /// The uses in the arguments `args` of the macro `outer`, still without
    /// their scope. `None` when the names in there may mean anything.
    fn arguments(
        &mut self,
        args: Node,
        outer: &'a str,
        src: &'a str,
        wanted: &Candidates<'a>,
    ) -> Option<Vec<Use<'a>>> {
        let mut uses: Vec<Use<'a>> = Vec::new();
        // The functions' names with a use that is no call: maybe a variable.
        let mut other: HashSet<&str> = HashSet::new();
        let mut todo = vec![(args, vec![outer])];
        while let Some((group, macros)) = todo.pop() {
            let tokens = children(group);
            let kind = |i: Option<usize>| i.and_then(|i| tokens.get(i)).map_or("", |n| n.kind());
            for (i, &token) in tokens.iter().enumerate() {
                match token.kind() {
                    // An attribute, a macro's variable or an item.
                    "#" | "$" | "metavariable" | "fn" | "use" | "mod" | "struct" | "enum"
                    | "union" | "trait" | "impl" | "type" | "const" | "static" => return None,
                    "token_tree" => {
                        let mut macros = macros.clone();
                        let end = i
                            .checked_sub(2)
                            .filter(|&end| kind(Some(end + 1)) == "!")
                            .filter(|&end| kind(Some(end)) == "identifier");
                        if let Some(end) = end {
                            let path = path_before(&tokens, end, src);
                            let Some(inner) = path.and_then(|(_, p)| std_macro(&p)) else {
                                self.add_unclear(token, src, wanted);
                                continue;
                            };
                            macros.push(inner);
                        }
                        todo.push((token, macros));
                    }
                    "identifier" => {
                        let name = plain_text(token, src)?;
                        if matches!(name, "macro_rules" | "union") {
                            return None;
                        }
                        let is_fn = wanted.fns.contains(name);
                        if !is_fn && !wanted.is_variant(name) {
                            continue;
                        }
                        let after = kind(Some(i + 1));
                        let call = tokens
                            .get(i + 1)
                            .filter(|n| n.child(0).is_some_and(|n| n.kind() == "("));
                        let before = kind(i.checked_sub(1));
                        if is_fn && call.is_none() && after != "::" && !matches!(before, "." | "::")
                        {
                            other.insert(name);
                        }
                        let Some((start, path)) = path_before(&tokens, i, src) else {
                            continue;
                        };
                        // A method, a label, or a macro's variable. In
                        // `k.0.f()` the number may be read as `0.`.
                        if matches!(
                            kind(start.checked_sub(1)),
                            "." | "'" | "$" | "float_literal" | "integer_literal"
                        ) {
                            continue;
                        }
                        let mut add = |path, args| {
                            uses.push(Use {
                                path,
                                args,
                                scope: Vec::new(),
                                nested: false,
                                macros: macros.clone(),
                            });
                        };
                        if let Some(args) = call.filter(|_| is_fn).and_then(|n| count_args(*n)) {
                            add(path.clone(), Some(args));
                        }
                        if path.len() > 1 && wanted.is_variant(name) && !matches!(after, "::" | "!")
                        {
                            add(path, None);
                        }
                    }
                    _ => {}
                }
            }
        }
        uses.retain(|u| match u.path.as_slice() {
            [name] => !other.contains(name),
            _ => true,
        });
        Some(uses)
    }

    /// Whether `u` is in a macro that may not be the standard one.
    fn in_other_macro(&self, u: &Use, redefined: &HashSet<&str>) -> bool {
        let mut macros = u.macros.iter();
        macros.any(|m| redefined.contains(m) || self.imported.contains(m))
    }
}

/// The number of arguments in the `(..)` of a call; `None` when a comma in it
/// may belong to a closure or to generics.
fn count_args(group: Node) -> Option<usize> {
    let tokens = children(group);
    let (_, inside) = tokens.split_first()?;
    let (_, inside) = inside.split_last()?;
    let mut count = 0;
    let mut some = false;
    for token in inside {
        match token.kind() {
            "," => {
                count += usize::from(some);
                some = false;
            }
            "<=" | ">=" | "=>" | "->" => some = true,
            kind if kind.contains(['|', '<', '>']) => return None,
            _ => some = true,
        }
    }
    Some(count + usize::from(some))
}

/// Whether the `use` of `path` may bind `name`: as more than a module on the
/// way to something else.
fn imports(path: &str, name: &str) -> bool {
    path.match_indices(name).any(|(i, _)| {
        let (before, rest) = path.split_at(i);
        !before.ends_with(is_word)
            && keyword(rest, name).is_some_and(|after| !after.starts_with("::"))
    })
}

/// The name of the macro at `path`, if it is one of the [`MACROS`].
fn std_macro<'a>(path: &[&'a str]) -> Option<&'a str> {
    let name = match path {
        [name] => name,
        [krate, name] if STD.contains(krate) => name,
        _ => return None,
    };
    MACROS.contains(name).then_some(*name)
}

/// The path that ends with the name at `end` in a macro's `tokens`, and where
/// it starts. `None` when a part of it is no plain name (`<T>::a`, `::a`).
fn path_before<'a>(tokens: &[Node], end: usize, src: &'a str) -> Option<(usize, Vec<&'a str>)> {
    let segment = |i: usize| {
        let token = *tokens.get(i)?;
        matches!(token.kind(), "identifier" | "crate" | "self" | "super")
            .then(|| plain_text(token, src))?
    };
    let mut start = end;
    let mut path = vec![segment(end)?];
    while start
        .checked_sub(1)
        .and_then(|i| tokens.get(i))
        .is_some_and(|n| n.kind() == "::")
    {
        start = start.checked_sub(2)?;
        path.push(segment(start)?);
    }
    path.reverse();
    Some((start, path))
}

/// The text of the identifier `node`, without a raw one's `r#`.
fn plain_text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    text(node, src).map(|t| t.strip_prefix("r#").unwrap_or(t))
}

/// Whether the macro call `node` stands where an item does.
fn is_item(node: Node) -> bool {
    let mut parent = node.parent();
    while let Some(n) = parent.filter(|n| n.kind() == "expression_statement") {
        parent = n.parent();
    }
    parent.is_some_and(|n| matches!(n.kind(), "source_file" | "declaration_list"))
}

/// The `impl` or trait that `item` belongs to: no bare name leads to it.
fn owner(item: Node) -> Option<Node> {
    item.parent()
        .filter(|p| p.kind() == "declaration_list")
        .and_then(|p| p.parent())
        .filter(|p| matches!(p.kind(), "impl_item" | "trait_item"))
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

// ---------------------------------------------------------------- Findings

/// A function or an enum's place, the same in every version.
struct Place<'a>(Home<'a>);

impl<'a> Versions<'a> for Place<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.0
    }
}

/// What every version has at the one place where all define it.
struct Known<'a, T> {
    place: Place<'a>,
    /// By version.
    is: [T; 4],
}

/// What each version defines, if that is exactly once and in the same place.
fn only_one<'a, T>(versions: [Vec<Def<'a, T>>; 4]) -> Option<Known<'a, T>> {
    let only = versions.map(|mut defs| match defs.len() {
        1 => defs.pop().flatten(),
        _ => None,
    });
    let [Some((home, base)), Some((o, ours)), Some((t, theirs)), Some((m, merged))] = only else {
        return None;
    };
    [o, t, m]
        .iter()
        .all(|h| same_place(h, &home))
        .then(|| Known {
            place: Place(home),
            is: [base, ours, theirs, merged],
        })
}

fn same_place(a: &Home, b: &Home) -> bool {
    a.file == b.file && a.scope == b.scope
}

/// The names that every version defines exactly once, in the same place.
fn known<'a, T>(
    defs: Defs<'a, T>,
    opaque: &[&str],
    keyword: &str,
) -> BTreeMap<&'a str, Known<'a, T>> {
    defs.into_iter()
        .filter_map(|(name, versions)| Some((name, only_one(versions)?)))
        .filter(|(name, _)| !may_define(opaque, keyword, name))
        .collect()
}

/// What was read of the merge.
struct Merge<'m, 't, 'a> {
    files: &'m [RustFile<'t, 'a>],
    opaque: &'m [&'m str],
    /// By file and version; `None` for one that names no candidate.
    facts: Vec<[Option<Facts<'a>>; 4]>,
    redefined: HashSet<&'static str>,
}

/// A finding, and another symbol that a check may have reported it by.
type Found = (Finding, String);

fn findings(files: &[RustFile], wanted: &Candidates, opaque: &[&str]) -> Option<Vec<Found>> {
    let mut reader = Reader {
        wanted,
        fns: BTreeMap::new(),
        enums: BTreeMap::new(),
        types: BTreeMap::new(),
        members: BTreeMap::new(),
        trait_fns: HashSet::new(),
    };
    let mut facts = Vec::new();
    for (file, f) in files.iter().enumerate() {
        let mut versions = [None, None, None, None];
        for v in VERSIONS {
            if wanted.named_in(f.src[v]) {
                versions[v] = Some(reader.read(f, file, v)?);
            }
        }
        facts.push(versions);
    }
    let merge = Merge {
        files,
        opaque,
        facts,
        redefined: redefined_macros(files, opaque),
    };
    let mut out = merge.wrong_calls(known(reader.fns, opaque, "fn"));
    out.extend(merge.wrong_members(reader.types, reader.members, &reader.trait_fns));
    out.extend(merge.lost_variants(known(reader.enums, opaque, "enum"), wanted));
    Some(out)
}

impl<'a> Merge<'_, '_, 'a> {
    /// The uses in a version of a file, but for those in a macro that may not
    /// be the standard one.
    fn uses(&self, file: usize, v: usize) -> impl Iterator<Item = (&Facts<'a>, &Use<'a>)> {
        let facts = self.facts.get(file).and_then(|f| f[v].as_ref());
        facts.into_iter().flat_map(|facts| {
            let uses = facts.uses.iter();
            uses.filter(|u| !facts.in_other_macro(u, &self.redefined))
                .map(move |u| (facts, u))
        })
    }

    /// Calls with the number of arguments a function took before.
    fn wrong_calls(&self, fns: BTreeMap<&'a str, Known<'a, usize>>) -> Vec<Found> {
        let mut out = Vec::new();
        let (places, counts) = split(fns);
        let resolver = Resolver::new(self.files, &places);
        for (name, counts) in counts {
            // The number of arguments of each call in a version of a file.
            let calls = |file: usize, v: usize| -> Vec<usize> {
                self.uses(file, v)
                    .filter(|(facts, u)| {
                        u.path.last() == Some(&name)
                            && (u.path.len() > 1 || !facts.unclear.contains(name))
                            && resolver
                                .resolve(&u.path, &u.at(file, v, &facts.fn_names))
                                .is_some()
                    })
                    .filter_map(|(_, u)| u.args)
                    .collect()
            };
            out.extend(self.misfits(name, name, counts, &calls));
        }
        out
    }

    /// Calls by path with the number of arguments an associated function took
    /// before.
    fn wrong_members(
        &self,
        types: Defs<'a, ()>,
        members: Members<'a>,
        trait_fns: &HashSet<&'a str>,
    ) -> Vec<Found> {
        let mut out = Vec::new();
        let (mut places, _) = split(known(types, self.opaque, "struct"));
        places.retain(|name, _| {
            !["enum", "union"]
                .iter()
                .any(|keyword| may_define(self.opaque, keyword, name))
        });
        let resolver = Resolver::new(self.files, &places);
        for ((of, name), versions) in members {
            if trait_fns.contains(name) || may_define(self.opaque, "fn", name) {
                continue;
            }
            let (Some(Place(home)), Some(function)) = (places.get(of), only_one(versions)) else {
                continue;
            };
            if !same_place(home, &function.place.0) {
                continue;
            }
            let calls = |file: usize, v: usize| -> Vec<usize> {
                self.uses(file, v)
                    .filter(|(facts, u)| {
                        u.path.split_last().is_some_and(|(last, path)| {
                            *last == name
                                && resolver.resolve(path, &u.at(file, v, &facts.type_names))
                                    == Some(of)
                        })
                    })
                    .filter_map(|(_, u)| u.args)
                    .collect()
            };
            // [`super::arity`] reports a plain call as `f`.
            out.extend(self.misfits(&format!("{of}::{name}"), name, function.is, &calls));
        }
        out
    }

    /// The findings, one for each file, for the function `symbol` that takes
    /// `counts` arguments by version. `calls` has the number of arguments of
    /// each call in a version of a file; another check may name it `also`.
    fn misfits(
        &self,
        symbol: &str,
        also: &str,
        [old, ours, theirs, new]: [usize; 4],
        calls: &dyn Fn(usize, usize) -> Vec<usize>,
    ) -> Vec<Found> {
        let mut out = Vec::new();
        let side = match () {
            _ if new == old => return out,
            _ if ours == new && theirs == old => MergeSide::Ours,
            _ if theirs == new && ours == old => MergeSide::Theirs,
            _ => return out,
        };
        let fit = |v, n| (0..self.files.len()).all(|file| calls(file, v).iter().all(|c| *c == n));
        let other = version(side.other());
        if !fit(version(side), new) || !fit(BASE, old) || !fit(other, old) {
            return out; // Broken before the merge, or misread here.
        }
        for (file, f) in self.files.iter().enumerate() {
            let left = calls(file, MERGED).iter().filter(|c| **c == old).count();
            let more = calls(file, other).len();
            let added = left.min(more.saturating_sub(calls(file, BASE).len()));
            if added == 0 {
                continue;
            }
            let finding = Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::ArityMismatch,
                symbol: symbol.to_string(),
                side: Some(side),
                message: format!(
                    "{} changed `{symbol}` to take {}, but {} added {} with {} in a macro's \
                     arguments",
                    side.name(),
                    plural(new, "argument"),
                    side.other().name(),
                    plural(added, "call"),
                    plural(old, "argument"),
                ),
            };
            out.push((finding, also.to_string()));
        }
        out
    }

    /// Uses of a variant that is gone.
    fn lost_variants(
        &self,
        enums: BTreeMap<&'a str, Known<'a, BTreeSet<&'a str>>>,
        wanted: &Candidates<'a>,
    ) -> Vec<Found> {
        let mut out = Vec::new();
        let (places, variants) = split(enums);
        let resolver = Resolver::new(self.files, &places);
        let candidates = wanted
            .variants
            .iter()
            .flat_map(|(name, gone)| gone.iter().map(move |variant| (*name, *variant)));
        for (name, variant) in candidates {
            let Some(versions) = variants.get(name) else {
                continue;
            };
            let side = match versions.each_ref().map(|v| v.contains(variant)) {
                [true, false, true, false] => MergeSide::Ours,
                [true, true, false, false] => MergeSide::Theirs,
                _ => continue,
            };
            let (changer, other) = (version(side), version(side.other()));
            // The uses in a version of a file; also in plain code if `all`.
            let uses = |file: usize, v: usize, all: bool| {
                self.uses(file, v)
                    .filter(|(facts, u)| {
                        let Some((last, path)) = u.path.split_last() else {
                            return false;
                        };
                        u.args.is_none()
                            && (all || !u.macros.is_empty())
                            && *last == variant
                            && resolver.resolve(path, &u.at(file, v, &facts.enum_names))
                                == Some(name)
                    })
                    .count()
            };
            if self.may_stay_valid(variant, changer)
                || (0..self.files.len()).any(|file| uses(file, changer, true) > 0)
            {
                continue; // Also when it was broken before the merge.
            }
            for (file, f) in self.files.iter().enumerate() {
                let more = uses(file, other, false).saturating_sub(uses(file, BASE, false));
                let added = more.min(uses(file, MERGED, false));
                if added == 0 {
                    continue;
                }
                let symbol = format!("{name}::{variant}");
                let finding = Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    side: Some(side),
                    message: format!(
                        "{} renamed or removed the variant `{symbol}`, but {} added {} of it in a \
                         macro's arguments",
                        side.name(),
                        side.other().name(),
                        plural(added, "use"),
                    ),
                    symbol,
                };
                out.push((finding, variant.to_string()));
            }
        }
        out
    }

    /// Whether `E::variant` may be something else now that the variant is gone
    /// from the version `changer`.
    fn may_stay_valid(&self, variant: &str, changer: usize) -> bool {
        self.opaque.iter().any(|t| may_associate(t, variant))
            || [changer, MERGED].iter().any(|&v| {
                self.files.iter().any(|f| may_associate(f.src[v], variant))
                    || self
                        .facts
                        .iter()
                        .filter_map(|f| f[v].as_ref())
                        .any(|facts| facts.in_item_macros.contains(variant))
            })
    }
}

/// The places for a [`Resolver`], and what each version has there.
#[allow(clippy::type_complexity)]
fn split<'a, T>(
    known: BTreeMap<&'a str, Known<'a, T>>,
) -> (BTreeMap<&'a str, Place<'a>>, BTreeMap<&'a str, [T; 4]>) {
    known
        .into_iter()
        .map(|(name, k)| ((name, k.place), (name, k.is)))
        .unzip()
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "fn u() { println!(\"{}\", f(1)); vec![E::A]; }";

    /// The candidates when one side edits `old` to `new` and the other adds
    /// `user` in another file, in both side orders.
    fn gate<'a>(old: &'a str, new: &'a str, user: &'a str) -> Candidates<'a> {
        let ours = candidates(&[[old, new, old, new], ["", "", user, user]]);
        let theirs = candidates(&[[old, old, new, new], ["", user, "", user]]);
        assert_eq!(ours, theirs, "{old} -> {new}");
        ours
    }

    #[test]
    fn only_a_changed_number_of_parameters_or_a_lost_variant_opens_the_gate() {
        for (what, old, new, open) in [
            ("added", "fn f(a: i32) {}", "fn f(a: i32, b: i32) {}", true),
            ("removed", "fn f(a: i32) {}", "fn f() {}", true),
            (
                "generics",
                "fn f<F: Fn(u8) -> u8>(a: F) {}",
                "fn f<F: Fn(u8) -> u8>(a: F, b: u8) {}",
                true,
            ),
            ("raw name", "fn r#f(a: i32) {}", "fn f() {}", true),
            (
                "associated function",
                "impl K { fn f(a: i32) {} }",
                "impl K { fn f(a: i32, b: i32) {} }",
                true,
            ),
            (
                "body",
                "fn f(a: i32) { g(1) }",
                "fn f(a: i32) { g(1, 2) }",
                false,
            ),
            (
                "type",
                "fn f(a: i32) {}",
                "fn f(a: HashMap<A, B>) {}",
                false,
            ),
            ("tuple", "fn f(a: i32) {}", "fn f((a, b): (A, B)) {}", false),
            (
                "arrow",
                "fn f(a: B<fn(A) -> B, C>) {}",
                "fn f(a: B<fn(A) -> B, C, D>) {}",
                false,
            ),
            (
                "comment",
                "fn f(a: i32) {}",
                "fn f(a: i32 /* , b */) {} // fn f()",
                false,
            ),
            (
                "trailing comma",
                "fn f(a: i32) {}",
                "fn f(\n    a: i32,\n) {}",
                false,
            ),
            (
                "attribute",
                "fn f(a: i32) {}",
                "fn f(#[x(a, b)] a: i32) {}",
                false,
            ),
            (
                "string",
                "fn f(a: i32) {}",
                "fn f(a: i32) { \"fn f() {}\" }",
                false,
            ),
            ("method", "fn f(&self) {}", "fn f(&self, a: i32) {}", false),
            (
                "new function",
                "fn f(a: i32) {}",
                "fn f(a: i32) {}\nfn g() {}",
                false,
            ),
            (
                "another method",
                "fn f(a: i32) {}",
                "fn f(a: i32) {}\nimpl K { fn f() {} }",
                false,
            ),
            ("deleted", "fn f(a: i32) {}", "", false),
            ("unfinished", "fn f(a: i32) {}", "fn f(a: i32, ", false),
            (
                "renamed variant",
                "enum E { A, B }",
                "enum E { A2, B }",
                true,
            ),
            (
                "removed variant",
                "enum E<T> { A(T), B }",
                "enum E<T> { B(T) }",
                true,
            ),
            ("new variant", "enum E { A }", "enum E { A, B }", false),
            (
                "data",
                "enum E { A }",
                "enum E { A { x: u8, y: u8 } }",
                false,
            ),
            ("discriminant", "enum E { A }", "enum E { A = X }", false),
            (
                "variant comment",
                "enum E { A, B }",
                "enum E { /* A2 */ A, #[doc = \"C\"] B }",
                false,
            ),
            ("deleted enum", "enum E { A }", "", false),
        ] {
            assert_eq!(!gate(old, new, USER).is_empty(), open, "{what}");
        }
    }

    #[test]
    fn the_gate_needs_a_standard_macro_and_the_name_on_the_other_side() {
        let (old, new) = ("fn f(a: i32) {}", "fn f() {}");
        for (user, open) in [
            ("println!(f(1))", true),
            ("println ! (f(1))", true),
            ("f(1); if a != b {}", false),
            ("foo!(f(1))", false),
            ("println!(g(1))", false),
        ] {
            assert_eq!(!gate(old, new, user).is_empty(), open, "{user}");
        }
        // The same side does both.
        let one = candidates(&[[old, new, old, new], ["", USER, "", USER]]);
        assert!(one.is_empty());
        // The merge did not keep it.
        assert!(candidates(&[[old, new, old, old], ["", "", USER, USER]]).is_empty());
    }

    #[test]
    fn associated_items_are_found_in_the_text() {
        for (src, want) in [
            ("const A: E = E::A2;", true),
            ("const\n    r#A: E", true),
            ("fn A() {}", true),
            ("type A = u8;", true),
            ("A const", false),
            ("const AB: u8", false),
            ("not_const A", false),
            ("constA", false),
            ("E::A", false),
        ] {
            assert_eq!(may_associate(src, "A"), want, "{src}");
        }
    }

    #[test]
    fn an_import_that_may_hide_a_macro_is_found() {
        for (path, want) in [
            ("x::format", true),
            ("x::{format, y}", true),
            ("x::y as format", true),
            ("x::format::Item", false),
            ("x::format_args", false),
            ("x::reformat", false),
        ] {
            assert_eq!(imports(path, "format"), want, "{path}");
        }
    }
}
