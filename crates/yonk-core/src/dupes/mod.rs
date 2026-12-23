//! Drift radar: structural fingerprints that find the same function written
//! twice under different names. Bead: see the drift radar epic.
//!
//! `yonk radar` flags two agents editing *the same* function. Drift radar
//! flags two agents writing *equivalent* functions: one branch adds
//! `formatDate`, another adds `fmtDate` with the same body and different
//! variable names, both merge cleanly, and the codebase now holds two
//! copies. Git cannot see this and neither can a per-entity merge.
//!
//! How a function is fingerprinted ([`fingerprint_source`]):
//!
//! 1. The file is parsed once with the language pack's tree-sitter grammar;
//!    every [`EntityKind::Function`] and [`EntityKind::Method`] entity is
//!    fingerprinted on its own.
//! 2. The leaves of the entity's syntax tree become a token stream:
//!    keywords and punctuation as themselves, comments and line
//!    continuations dropped, string and number literals replaced by `$S` /
//!    `$N`, and identifiers *alpha-renamed* by first use (`a`, `b`, `a` ->
//!    `v0`, `v1`, `v0`), so renaming a variable, a parameter or the function
//!    itself changes nothing. Code interpolated into a string (`${a}`,
//!    `f"{a}"`) follows its `$S`; the text around it does not count.
//!    Member, field and type names (`obj.total`, `User`) and Python keyword
//!    arguments (`f(size=n)`) are kept: they name the API the code works
//!    on, and two helpers that read different fields are not duplicates.
//! 3. [`Fingerprint::exact`] hashes the whole stream: equal hashes are
//!    structural clones. [`Fingerprint::shingles`] is the set of hashed
//!    [`SHINGLE`]-token windows; [`similarity`] is their Jaccard index, so a
//!    copy with one extra statement still scores high.
//!
//! [`Index`] finds near-duplicates without comparing every pair: a MinHash
//! signature split into bands (locality-sensitive hashing) proposes
//! candidates, and the exact Jaccard of the shingle sets confirms them.
//!
//! Functions shorter than [`DupesOptions::min_tokens`] are ignored: getters
//! and one-liners repeat everywhere and are not worth a warning.

pub mod cache;
pub mod exclude;
pub mod scan;
pub mod since;

use std::collections::HashMap;
use std::ops::Range;

use tree_sitter::Node;

use crate::parse::{parse_with_tree, ParseError};
use crate::{EntityKind, Language};

/// Tokens per shingle (k-gram window).
pub const SHINGLE: usize = 5;
/// MinHash signature length: [`BANDS`] bands of [`ROWS`] rows.
pub const SIGNATURE: usize = BANDS * ROWS;
/// LSH bands. With 8 bands of 4 rows, a pair with Jaccard 0.8 becomes a
/// candidate with probability 1 - (1 - 0.8^4)^8, about 0.985; one at 0.3
/// with probability about 0.06.
pub const BANDS: usize = 8;
/// Rows per LSH band.
pub const ROWS: usize = 4;

/// Default similarity above which two functions are reported as duplicates.
pub const DEFAULT_THRESHOLD: f64 = 0.8;
/// Default minimum function size, in normalised tokens.
pub const DEFAULT_MIN_TOKENS: usize = 40;

/// Version of the normalisation, mixed into every [`Fingerprint::exact`].
/// Bump it whenever a token stream changes for any language: the cache's
/// probe ([`cache::probe`]) only fingerprints TypeScript, and would keep
/// serving stale prints for the others.
const ALGORITHM: u64 = 2;

/// Tuning for fingerprinting and matching.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DupesOptions {
    /// Functions with fewer normalised tokens are not fingerprinted.
    pub min_tokens: usize,
    /// Similarity (0..=1) at or above which two functions are duplicates.
    pub threshold: f64,
}

impl Default for DupesOptions {
    fn default() -> Self {
        DupesOptions {
            min_tokens: DEFAULT_MIN_TOKENS,
            threshold: DEFAULT_THRESHOLD,
        }
    }
}

/// The structural fingerprint of one function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    /// Hash of the whole normalised token stream: equal means a structural
    /// clone (same code up to names, literals, comments and layout).
    pub exact: u64,
    /// Number of normalised tokens.
    pub tokens: u32,
    /// Sorted, deduplicated hashes of every [`SHINGLE`]-token window.
    pub shingles: Vec<u64>,
    /// MinHash signature of `shingles`, for [`Index`] lookups.
    pub minhash: [u64; SIGNATURE],
}

impl Fingerprint {
    /// Rebuild a fingerprint from its stored parts (for example a cache),
    /// recomputing the MinHash signature. `shingles` is sorted and
    /// deduplicated here.
    pub fn from_parts(exact: u64, tokens: u32, mut shingles: Vec<u64>) -> Self {
        shingles.sort_unstable();
        shingles.dedup();
        let minhash = minhash(&shingles);
        Fingerprint {
            exact,
            tokens,
            shingles,
            minhash,
        }
    }

    /// Fingerprint of a normalised token stream.
    ///
    /// The exact hash alpha-renames names over the whole function. Shingles
    /// rename them within each window instead, so one added statement that
    /// introduces a new name early does not shift every later name and
    /// change every shingle after it.
    fn from_tokens(tokens: &[Tok]) -> Self {
        let mut exact = fnv_u64(FNV_OFFSET, ALGORITHM);
        for t in tokens {
            exact = fnv_u64(exact, t.hash_global());
        }
        let shingles: Vec<u64> = if tokens.len() < SHINGLE {
            vec![exact]
        } else {
            tokens.windows(SHINGLE).map(window_hash).collect()
        };
        Fingerprint::from_parts(exact, tokens.len() as u32, shingles)
    }
}

/// One fingerprinted function or method of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnPrint {
    /// Entity name as the parser reports it (`Class.method` for methods).
    pub name: String,
    pub kind: EntityKind,
    /// Byte range of the entity in the source.
    pub span: Range<usize>,
    /// 1-based first and last line of the entity, without leading blank
    /// lines.
    pub lines: (u32, u32),
    pub print: Fingerprint,
}

/// Fingerprint every function and method in `src` that has at least
/// `opts.min_tokens` normalised tokens. The file is parsed once. A parse
/// error is returned as is so callers can skip the file.
pub fn fingerprint_source(
    lang: Language,
    src: &str,
    opts: &DupesOptions,
) -> Result<Vec<FnPrint>, ParseError> {
    let parsed = parse_with_tree(lang, src)?;
    let root = parsed.tree.root_node();
    let mut out = Vec::new();
    for e in &parsed.entities {
        if !matches!(e.kind, EntityKind::Function | EntityKind::Method) {
            continue;
        }
        let tokens = normalised_tokens(root, src, e.span.clone());
        if tokens.len() < opts.min_tokens.max(1) {
            continue;
        }
        out.push(FnPrint {
            name: e.name.clone(),
            kind: e.kind,
            span: e.span.clone(),
            lines: line_range(src, e.span.clone()),
            print: Fingerprint::from_tokens(&tokens),
        });
    }
    Ok(out)
}

/// Similarity of two fingerprints in 0..=1: 1.0 for structural clones,
/// otherwise the Jaccard index of their shingle sets.
pub fn similarity(a: &Fingerprint, b: &Fingerprint) -> f64 {
    if a.exact == b.exact && a.tokens == b.tokens {
        return 1.0;
    }
    jaccard(&a.shingles, &b.shingles)
}

/// Jaccard index of two sorted, deduplicated sets.
fn jaccard(a: &[u64], b: &[u64]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let (mut i, mut j, mut both) = (0, 0, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                both += 1;
                i += 1;
                j += 1;
            }
        }
    }
    both as f64 / (a.len() + b.len() - both) as f64
}

/// One normalised token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    /// A keyword, punctuation, kept name or literal placeholder.
    Fixed(u64),
    /// The n-th distinct renamed name of the function.
    Name(u32),
}

impl Tok {
    fn hash_global(self) -> u64 {
        match self {
            Tok::Fixed(h) => h,
            Tok::Name(n) => fnv_u64(fnv_str("$v"), u64::from(n)),
        }
    }
}

/// Hash of one shingle, with names alpha-renamed within the window.
fn window_hash(w: &[Tok]) -> u64 {
    let mut local: [u32; SHINGLE] = [u32::MAX; SHINGLE];
    let mut seen = 0usize;
    let mut h = FNV_OFFSET;
    for t in w {
        let v = match *t {
            Tok::Fixed(x) => x,
            Tok::Name(n) => {
                let k = match local[..seen].iter().position(|&m| m == n) {
                    Some(k) => k,
                    None => {
                        local[seen] = n;
                        seen += 1;
                        seen - 1
                    }
                };
                fnv_u64(fnv_str("$v"), k as u64)
            }
        };
        h = fnv_u64(h, v);
    }
    h
}

/// What a token is, for normalisation.
enum Class {
    /// Skip the node and everything under it.
    Skip,
    /// Emit this placeholder and skip the subtree.
    Literal(&'static str),
    /// A string that may interpolate code: emit `$S`, then only the
    /// interpolations under it.
    Str,
    /// A name to alpha-rename.
    Rename,
    /// A name kept verbatim (member, field, type).
    Keep,
    /// Any other node: descend, or emit its kind if it is a leaf.
    Other,
}

fn classify(kind: &str) -> Class {
    if kind.contains("comment") {
        return Class::Skip;
    }
    match kind {
        // Python's backslash-newline is layout.
        "line_continuation" => Class::Skip,
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern"
        | "shorthand_field_identifier"
        | "package_identifier"
        | "label_name"
        | "statement_identifier" => Class::Rename,
        "property_identifier"
        | "private_property_identifier"
        | "field_identifier"
        | "type_identifier"
        | "predefined_type"
        | "primitive_type" => Class::Keep,
        "string" | "template_string" | "concatenated_string" => Class::Str,
        "string_literal"
        | "interpreted_string_literal"
        | "raw_string_literal"
        | "rune_literal"
        | "char_literal"
        | "character_literal"
        | "regex" => Class::Literal("$S"),
        "number"
        | "integer"
        | "float"
        | "int_literal"
        | "float_literal"
        | "imaginary_literal"
        | "integer_literal"
        | "decimal_integer_literal"
        | "hex_integer_literal"
        | "octal_integer_literal"
        | "binary_integer_literal"
        | "decimal_floating_point_literal"
        | "hex_floating_point_literal" => Class::Literal("$N"),
        _ => Class::Other,
    }
}

/// [`classify`], corrected by where the node sits: `parent` is the kind of
/// its parent, `field` its field name there.
fn classify_in(kind: &str, parent: &str, field: impl Fn() -> Option<&'static str>) -> Class {
    match parent {
        // Inside a string only interpolated code counts, not the quotes and
        // text. The parts of `"a" "b"` share the `$S` of the whole.
        "string" | "template_string" | "concatenated_string" => match kind {
            "interpolation" | "template_substitution" | "string" => Class::Other,
            _ => Class::Skip,
        },
        // Python spells `o.total` and `f(size=1)` with plain identifiers.
        "attribute" if kind == "identifier" && field() == Some("attribute") => Class::Keep,
        "keyword_argument" if kind == "identifier" && field() == Some("name") => Class::Keep,
        _ => classify(kind),
    }
}

/// Normalised, hashed tokens of the leaves of `root` inside `span`. The walk
/// is iterative, so deep trees cannot overflow the stack.
fn normalised_tokens(root: Node, src: &str, span: Range<usize>) -> Vec<Tok> {
    let mut names: HashMap<&str, u32> = HashMap::new();
    let mut out = Vec::new();
    let mut cursor = root.walk();
    // Kinds of the cursor's ancestors: `Node::parent` searches from the root.
    let mut parents: Vec<&'static str> = Vec::new();
    // Descend to the first node overlapping the span, then walk in order.
    'walk: loop {
        let node = cursor.node();
        let r = node.byte_range();
        let inside = r.start >= span.start && r.end <= span.end;
        let overlaps = r.start < span.end && r.end > span.start;
        let mut descend = false;
        if inside && is_docstring(node) {
            // A bare string statement is documentation (Python docstrings).
        } else if inside {
            let parent = parents.last().copied().unwrap_or_default();
            match classify_in(node.kind(), parent, || cursor.field_name()) {
                Class::Skip => {}
                Class::Str => {
                    out.push(Tok::Fixed(fnv_str("$S")));
                    descend = true;
                }
                Class::Literal(p) => out.push(Tok::Fixed(fnv_str(p))),
                Class::Rename => {
                    let text = src.get(r).unwrap_or_default();
                    let next = names.len() as u32;
                    out.push(Tok::Name(*names.entry(text).or_insert(next)));
                }
                Class::Keep => {
                    out.push(Tok::Fixed(fnv_str(src.get(r).unwrap_or_default())));
                }
                Class::Other => {
                    if node.child_count() == 0 {
                        // Anonymous leaves are keywords and punctuation; a
                        // named leaf (`true`, `this`, `nil`) is its kind.
                        if !node.kind().is_empty() && r.start < r.end {
                            out.push(Tok::Fixed(fnv_str(node.kind())));
                        }
                    } else {
                        descend = true;
                    }
                }
            }
        } else if overlaps {
            descend = true;
        }
        if descend && cursor.goto_first_child() {
            parents.push(node.kind());
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
            parents.pop();
        }
    }
    out
}

/// A statement that is only a string literal: a docstring.
fn is_docstring(node: Node) -> bool {
    node.kind() == "expression_statement"
        && node.named_child_count() == 1
        && node
            .named_child(0)
            .is_some_and(|c| matches!(classify(c.kind()), Class::Str | Class::Literal("$S")))
}

/// 1-based first and last line of `span`, skipping leading blank lines and
/// a trailing newline.
fn line_range(src: &str, span: Range<usize>) -> (u32, u32) {
    let text = src.get(span.clone()).unwrap_or_default();
    let skip = text.len() - text.trim_start().len();
    let start = span.start + skip;
    let end = span.start + text.trim_end().len();
    let line = |at: usize| {
        1 + src.as_bytes()[..at.min(src.len())]
            .iter()
            .filter(|&&b| b == b'\n')
            .count() as u32
    };
    let first = line(start);
    (first, line(end.max(start)).max(first))
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

fn fnv_str(s: &str) -> u64 {
    fnv_bytes(FNV_OFFSET, s.as_bytes())
}

fn fnv_u64(h: u64, v: u64) -> u64 {
    fnv_bytes(h, &v.to_le_bytes())
}

/// A strong 64-bit mixer (splitmix64's finaliser).
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn minhash(shingles: &[u64]) -> [u64; SIGNATURE] {
    let mut sig = [u64::MAX; SIGNATURE];
    for &s in shingles {
        for (i, slot) in sig.iter_mut().enumerate() {
            let h = mix(s ^ mix(i as u64 + 1));
            if h < *slot {
                *slot = h;
            }
        }
    }
    sig
}

fn band_key(sig: &[u64; SIGNATURE], band: usize) -> u64 {
    sig[band * ROWS..(band + 1) * ROWS]
        .iter()
        .fold(fnv_u64(FNV_OFFSET, band as u64), |h, &v| fnv_u64(h, v))
}

/// One function in an [`Index`], with whatever location type the caller
/// uses (path, branch, entity name...).
#[derive(Debug, Clone)]
pub struct Entry<L> {
    pub loc: L,
    pub print: Fingerprint,
}

/// A near-duplicate pair found by [`Index::pairs`]: indices into the index
/// (`a < b`) and their [`similarity`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair {
    pub a: usize,
    pub b: usize,
    pub similarity: f64,
}

/// Fingerprints with LSH buckets for fast near-duplicate lookups.
#[derive(Debug, Clone)]
pub struct Index<L> {
    entries: Vec<Entry<L>>,
    /// (band, band hash) -> entries in that bucket. Band `BANDS` holds the
    /// exact hash, so structural clones always meet.
    buckets: HashMap<(usize, u64), Vec<usize>>,
}

impl<L> Default for Index<L> {
    fn default() -> Self {
        Index {
            entries: Vec::new(),
            buckets: HashMap::new(),
        }
    }
}

impl<L> Index<L> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[Entry<L>] {
        &self.entries
    }

    pub fn get(&self, i: usize) -> Option<&Entry<L>> {
        self.entries.get(i)
    }

    /// Add a function; returns its index.
    pub fn insert(&mut self, loc: L, print: Fingerprint) -> usize {
        let i = self.entries.len();
        for key in Self::keys(&print) {
            self.buckets.entry(key).or_default().push(i);
        }
        self.entries.push(Entry { loc, print });
        i
    }

    fn keys(print: &Fingerprint) -> impl Iterator<Item = (usize, u64)> + '_ {
        (0..BANDS)
            .map(|b| (b, band_key(&print.minhash, b)))
            .chain(std::iter::once((BANDS, print.exact)))
    }

    /// Entries similar to `print` (at least `threshold`), most similar
    /// first, as `(index, similarity)`.
    pub fn similar(&self, print: &Fingerprint, threshold: f64) -> Vec<(usize, f64)> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for key in Self::keys(print) {
            for &i in self.buckets.get(&key).into_iter().flatten() {
                if !seen.insert(i) {
                    continue;
                }
                let s = similarity(print, &self.entries[i].print);
                if s >= threshold {
                    out.push((i, s));
                }
            }
        }
        out.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
        out
    }

    /// Every pair of entries at least `threshold` similar, sorted by index.
    /// `keep` filters pairs before the similarity is computed (for example
    /// to skip two entries from the same source).
    pub fn pairs(&self, threshold: f64, keep: impl Fn(&L, &L) -> bool) -> Vec<Pair> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for bucket in self.buckets.values() {
            if bucket.len() < 2 {
                continue;
            }
            for (x, &a) in bucket.iter().enumerate() {
                for &b in &bucket[x + 1..] {
                    let (a, b) = if a < b { (a, b) } else { (b, a) };
                    if a == b || !seen.insert((a, b)) {
                        continue;
                    }
                    if !keep(&self.entries[a].loc, &self.entries[b].loc) {
                        continue;
                    }
                    let s = similarity(&self.entries[a].print, &self.entries[b].print);
                    if s >= threshold {
                        out.push(Pair {
                            a,
                            b,
                            similarity: s,
                        });
                    }
                }
            }
        }
        out.sort_by_key(|x| (x.a, x.b));
        out
    }

    /// Connected groups of [`pairs`](Self::pairs) (union-find), each sorted,
    /// largest group first, then by first index.
    pub fn groups(&self, pairs: &[Pair]) -> Vec<Vec<usize>> {
        let mut parent: Vec<usize> = (0..self.entries.len()).collect();
        fn find(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        for pair in pairs {
            let (ra, rb) = (find(&mut parent, pair.a), find(&mut parent, pair.b));
            if ra != rb {
                parent[ra.max(rb)] = ra.min(rb);
            }
        }
        let mut by_root: HashMap<usize, Vec<usize>> = HashMap::new();
        for pair in pairs {
            for i in [pair.a, pair.b] {
                let r = find(&mut parent, i);
                by_root.entry(r).or_default().push(i);
            }
        }
        let mut groups: Vec<Vec<usize>> = by_root
            .into_values()
            .map(|mut g| {
                g.sort_unstable();
                g.dedup();
                g
            })
            .collect();
        groups.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
        groups
    }
}

#[cfg(test)]
mod tests;
