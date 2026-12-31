//! A two-way diff by entity: which functions, classes and types a change
//! added, deleted, modified, renamed or moved. Bead yonk-5ns.2 (`yonk diff`).
//!
//! [`diff_file`] parses each version once ([`parse_entities`]), pairs the
//! entities with the merge's own matcher ([`match_entities_with`], so a
//! rename here is a rename there), and counts the changed lines of each pair
//! with git's line diff. For a modified or renamed entity it also flags a
//! changed signature (the header before the body), a changed export (a
//! top-level entity entering or leaving the public surface) and a changed
//! visibility (a member's `private`/`public`/`_name`).
//!
//! A file that can't be split into entities (unsupported language, syntax
//! error, not UTF-8, too big) still gets its line counts and a reason, so a
//! caller can point at `git diff -- <path>` instead.

use std::ops::Range;
use std::path::Path;

use crate::matching::{match_entities_with, Change, MatchOptions, Sources};
use crate::parse::parse_entities;
use crate::{Entity, EntityKind, Language};

/// Files larger than this (either version) are not split into entities,
/// like the merge driver's default `max_file_bytes`.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;

/// How an entity changed between the old and the new version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaKind {
    Added,
    Deleted,
    Modified,
    /// Matched to an old entity of another name by body similarity; the
    /// body may also differ (see the line counts).
    Renamed,
    /// Same text, new position among the other entities.
    Moved,
}

impl DeltaKind {
    /// Lower-case name, as in `yonk diff --json`.
    pub fn name(self) -> &'static str {
        match self {
            DeltaKind::Added => "added",
            DeltaKind::Deleted => "deleted",
            DeltaKind::Modified => "modified",
            DeltaKind::Renamed => "renamed",
            DeltaKind::Moved => "moved",
        }
    }

    /// One-character sign for compact text output.
    pub fn sign(self) -> char {
        match self {
            DeltaKind::Added => '+',
            DeltaKind::Deleted => '-',
            DeltaKind::Modified => '~',
            DeltaKind::Renamed => '>',
            DeltaKind::Moved => '^',
        }
    }
}

/// One changed entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityDelta {
    pub kind: EntityKind,
    /// The new name (the old one for a deleted entity).
    pub name: String,
    /// The old name of a renamed entity.
    pub from: Option<String>,
    pub change: DeltaKind,
    /// Lines added and removed inside the entity.
    pub added: usize,
    pub removed: usize,
    /// Byte span in the old and the new text.
    pub old: Option<Range<usize>>,
    pub new: Option<Range<usize>>,
    /// The header before the body changed (parameters, return type,
    /// decorators, `extends`, ...).
    pub signature: bool,
    /// A top-level entity's export changed (`export`, Go's capital, Python's
    /// leading `_`, Rust's `pub`).
    pub export: bool,
    /// A member's visibility changed (`private`, `#x`, `_x`, ...).
    pub visibility: bool,
}

/// Why a file was not split into entities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fallback {
    /// No language pack for the path.
    Unsupported,
    /// A version is not UTF-8.
    Binary,
    /// A version is over [`MAX_FILE_BYTES`].
    TooBig,
    /// A version has a syntax error (or the grammar failed).
    Unparsed(String),
}

impl Fallback {
    /// Short reason, as in `yonk diff` output.
    pub fn reason(&self) -> String {
        match self {
            Fallback::Unsupported => "unsupported language".into(),
            Fallback::Binary => "binary".into(),
            Fallback::TooBig => "too big".into(),
            Fallback::Unparsed(e) => e.clone(),
        }
    }
}

/// The entity diff of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub language: Option<Language>,
    /// Lines added and removed in the whole file (0 for a binary file).
    pub added: usize,
    pub removed: usize,
    /// Changed entities in new-file order (deleted ones where they stood).
    pub entities: Vec<EntityDelta>,
    /// Lines added and removed outside every entity (comments, blank lines,
    /// unkeyed statements between entities): what the entities' counts leave
    /// of the file's, and at least what the text between entities changed by
    /// (the file diff can align lines of two unrelated entities, so the
    /// entities alone may add up to more than the file).
    pub other_added: usize,
    pub other_removed: usize,
    /// Set when the file was not split into entities.
    pub fallback: Option<Fallback>,
}

/// Lines added and removed between `a` and `b`.
pub fn line_counts(a: &str, b: &str) -> (usize, usize) {
    if a == b {
        return (0, 0);
    }
    crate::line::diff_ranges(a, b, crate::line::DiffAlgorithm::Myers)
        .iter()
        .fold((0, 0), |(add, del), (ra, rb)| {
            (add + rb.len(), del + ra.len())
        })
}

/// A version as text: `""` when absent, `None` when binary.
fn text(b: Option<&[u8]>) -> Option<&str> {
    match b {
        None => Some(""),
        Some(b) => std::str::from_utf8(b).ok().filter(|s| !s.contains('\0')),
    }
}

/// Diff `old` and `new` (`None`: the file does not exist on that side) of
/// `path` entity by entity. Never fails: problems become a [`Fallback`].
pub fn diff_file(path: &str, old: Option<&[u8]>, new: Option<&[u8]>) -> FileDiff {
    let language = Language::from_path(Path::new(path));
    let mut out = FileDiff {
        language,
        added: 0,
        removed: 0,
        entities: Vec::new(),
        other_added: 0,
        other_removed: 0,
        fallback: None,
    };
    let (Some(a), Some(b)) = (text(old), text(new)) else {
        out.fallback = Some(Fallback::Binary);
        return out;
    };
    (out.added, out.removed) = line_counts(a, b);
    let Some(lang) = language else {
        out.fallback = Some(Fallback::Unsupported);
        return out;
    };
    if a.len() > MAX_FILE_BYTES || b.len() > MAX_FILE_BYTES {
        out.fallback = Some(Fallback::TooBig);
        return out;
    }
    let parse = |s: &str| parse_entities(lang, s).map_err(|e| Fallback::Unparsed(e.to_string()));
    let (old_ents, new_ents) = match (parse(a), parse(b)) {
        (Ok(o), Ok(n)) => (o, n),
        (Err(e), _) | (_, Err(e)) => {
            out.fallback = Some(e);
            return out;
        }
    };
    out.entities = entity_deltas(lang, a, b, &old_ents, &new_ents);
    let (ea, er) = out
        .entities
        .iter()
        .fold((0, 0), |(x, y), d| (x + d.added, y + d.removed));
    // A deleted and an added function can share a `}` in the file diff, so
    // the subtraction alone could cancel out a real edit between entities.
    let (ga, gr) = line_counts(&gaps(a, &old_ents), &gaps(b, &new_ents));
    out.other_added = out.added.saturating_sub(ea).max(ga.min(out.added));
    out.other_removed = out.removed.saturating_sub(er).max(gr.min(out.removed));
    out
}

/// The text of `text` outside every named entity.
fn gaps(text: &str, ents: &[Entity]) -> String {
    ents.iter()
        .filter(|e| e.kind == EntityKind::Interstitial)
        .filter_map(|e| text.get(e.span.clone()))
        .collect()
}

/// Match the named entities of two parsed versions and classify each pair.
fn entity_deltas(
    lang: Language,
    a: &str,
    b: &str,
    old_all: &[Entity],
    new_all: &[Entity],
) -> Vec<EntityDelta> {
    let named = |v: &[Entity]| -> Vec<Entity> {
        v.iter()
            .filter(|e| e.kind != EntityKind::Interstitial)
            .cloned()
            .collect()
    };
    let (old, new) = (named(old_all), named(new_all));
    // Two-way through the three-way matcher: "theirs" is the old version
    // unchanged, so the "ours" side carries every change.
    let src = Sources {
        base: a,
        ours: b,
        theirs: a,
    };
    let matched = match_entities_with(&old, &new, &old, src, &MatchOptions::for_language(lang));
    let mut out = Vec::new();
    for m in matched {
        let o = m.base.and_then(|i| old.get(i));
        let n = m.ours.index.and_then(|i| new.get(i));
        let change = match (&m.ours.change, o, n) {
            (Change::Added, None, Some(_)) => DeltaKind::Added,
            (Change::Deleted, Some(_), None) => DeltaKind::Deleted,
            (Change::Modified, Some(_), Some(_)) => DeltaKind::Modified,
            (Change::Renamed { .. }, Some(_), Some(_)) => DeltaKind::Renamed,
            (Change::Moved, Some(_), Some(_)) => DeltaKind::Moved,
            _ => continue,
        };
        let ot = o.and_then(|e| a.get(e.span.clone())).unwrap_or("");
        let nt = n.and_then(|e| b.get(e.span.clone())).unwrap_or("");
        let (added, removed) = line_counts(ot, nt);
        let (mut signature, mut export, mut visibility) = (false, false, false);
        if let (Some(oe), Some(ne)) = (o, n) {
            if has_signature(oe.kind) && has_signature(ne.kind) {
                // A rename is reported as such, not as a new signature.
                let old_head =
                    header(lang, ot).replacen(short_name(&oe.name), short_name(&ne.name), 1);
                signature = squash(&old_head) != squash(&header(lang, nt));
            }
            let member = oe.name.contains('.') || ne.name.contains('.');
            let seen = |name: &str, text: &str, all: &[Entity], src: &str| match lang.name() {
                "csharp" => csharp_exposure(name, text, member, all, src),
                _ => exposure(lang, name, text, member),
            };
            let changed = seen(&oe.name, ot, old_all, a) != seen(&ne.name, nt, new_all, b);
            if member {
                visibility = changed;
            } else {
                export = changed;
            }
        }
        let shown = n.or(o).map_or(m.name.as_str(), |e| e.name.as_str());
        out.push(EntityDelta {
            kind: n.or(o).map_or(m.kind, |e| e.kind),
            name: shown.to_string(),
            from: (change == DeltaKind::Renamed)
                .then(|| o.map(|e| e.name.clone()))
                .flatten(),
            change,
            added,
            removed,
            old: o.map(|e| e.span.clone()),
            new: n.map(|e| e.span.clone()),
            signature,
            export,
            visibility,
        });
    }
    out
}

fn has_signature(kind: EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Function | EntityKind::Method | EntityKind::Class | EntityKind::Type
    )
}

/// Collapse whitespace runs, so a reindent is not a signature change.
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_python(lang: Language) -> bool {
    lang == Language::Python
}

/// `text` without its leading comment lines (doc comments are not part of
/// the signature).
fn strip_leading_comments(lang: Language, text: &str) -> &str {
    let mut rest = text;
    loop {
        let t = rest.trim_start();
        let comment = if is_python(lang) {
            t.starts_with('#')
        } else {
            t.starts_with("//")
        };
        if comment {
            rest = t.split_once('\n').map_or("", |(_, r)| r);
        } else if !is_python(lang) && t.starts_with("/*") {
            rest = t.split_once("*/").map_or("", |(_, r)| r);
        } else {
            return t;
        }
    }
}

/// The entity's header: its text up to the body. Python: up to the `:` that
/// closes the `def`/`class` line; others: up to the first `{` or `=>`
/// outside parentheses and brackets. Without one, the first line.
pub fn header(lang: Language, text: &str) -> String {
    let t = strip_leading_comments(lang, text);
    let bytes = t.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(q) = quote {
            if c == b'\\' {
                i += 1;
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' | b'\'' | b'`' => quote = Some(c),
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b':' if depth <= 0 && is_python(lang) => return t[..i].to_string(),
            b'{' if depth <= 0 && !is_python(lang) => return t[..i].to_string(),
            b'=' if depth <= 0 && !is_python(lang) && bytes.get(i + 1) == Some(&b'>') => {
                return t[..i].to_string()
            }
            _ => {}
        }
        i += 1;
    }
    t.lines().next().unwrap_or("").to_string()
}

/// The last part of a qualified name: `Cart.add` -> `add`.
fn short_name(name: &str) -> &str {
    let tail = name.rsplit('/').next().unwrap_or(name);
    let tail = tail.split('#').next().unwrap_or(tail);
    tail.rsplit('.').next().unwrap_or(tail)
}

/// How visible an entity is, as a comparable label: `public`, `private`,
/// `protected`, `exported`, `internal`, `pub(crate)`, ...
fn exposure(lang: Language, name: &str, text: &str, member: bool) -> &'static str {
    let short = short_name(name);
    let head = squash(&header(lang, text));
    // Modifiers come first: look at the words before the first `(`.
    let before_params = head.split('(').next().unwrap_or("");
    let has = |w: &str| before_params.split_whitespace().any(|x| x == w);
    match lang.name() {
        "python" => {
            let dunder = short.starts_with("__") && short.ends_with("__");
            if short.starts_with('_') && !dunder {
                "private"
            } else {
                "public"
            }
        }
        "go" => {
            if short.chars().next().is_some_and(char::is_uppercase) {
                "public"
            } else {
                "private"
            }
        }
        "rust" => {
            if head.starts_with("pub(crate)") {
                "pub(crate)"
            } else if head.starts_with("pub(") {
                "pub(restricted)"
            } else if head.starts_with("pub ") {
                "public"
            } else {
                "private"
            }
        }
        _ if member => {
            if has("private") || short.starts_with('#') {
                "private"
            } else if has("protected") {
                "protected"
            } else if has("public") || !lang.name().eq("java") {
                "public"
            } else {
                "package"
            }
        }
        "java" => {
            if has("public") {
                "public"
            } else {
                "package"
            }
        }
        _ => {
            if head.starts_with("export ") || head.starts_with("export\n") {
                "exported"
            } else {
                "internal"
            }
        }
    }
}

/// The words that may stand between a C# declaration's attributes and its
/// type or name.
const CSHARP_MODIFIERS: [&str; 19] = [
    "public",
    "private",
    "protected",
    "internal",
    "file",
    "static",
    "sealed",
    "abstract",
    "virtual",
    "override",
    "readonly",
    "const",
    "async",
    "extern",
    "unsafe",
    "new",
    "partial",
    "required",
    "volatile",
];

/// `text` without its leading comments, directive lines and `[...]`
/// attributes.
fn csharp_declaration(text: &str) -> &str {
    let mut rest = text.trim_start_matches('\u{feff}');
    loop {
        rest = rest.trim_start();
        if rest.starts_with("//") || rest.starts_with('#') {
            rest = rest.split_once('\n').map_or("", |(_, r)| r);
        } else if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, r)| r);
        } else if rest.starts_with('[') {
            rest = &rest[bracket_end(rest)..];
        } else {
            return rest;
        }
    }
}

/// Just past the `]` that closes the `[` `text` starts with, brackets in
/// strings and characters not counted; its length if none does.
fn bracket_end(text: &str) -> usize {
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut bytes = text.bytes().enumerate();
    while let Some((i, c)) = bytes.next() {
        match (quote, c) {
            (Some(_), b'\\') => {
                bytes.next();
            }
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(c),
            (None, b'[') => depth += 1,
            (None, b']') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// [`exposure`] for C#. Without an access modifier a type is `internal` and a
/// member `private`, but a member of an interface or enum is `public`.
fn csharp_exposure(
    name: &str,
    text: &str,
    member: bool,
    all: &[Entity],
    src: &str,
) -> &'static str {
    let words: Vec<&str> = csharp_declaration(text)
        .split_whitespace()
        .take_while(|w| CSHARP_MODIFIERS.contains(w))
        .collect();
    let has = |w: &str| words.contains(&w);
    match (
        has("public"),
        has("protected"),
        has("internal"),
        has("private"),
    ) {
        (true, ..) => "public",
        (_, true, true, _) => "protected internal",
        (_, true, _, true) => "private protected",
        (_, true, ..) => "protected",
        (_, _, true, _) => "internal",
        (.., true) => "private",
        _ if has("file") => "file",
        _ if !member => "internal",
        _ => {
            let parent = name.rsplit_once('.').map(|(parent, _)| parent);
            let open = all
                .iter()
                .find(|e| Some(e.name.as_str()) == parent)
                .and_then(|e| src.get(e.span.clone()))
                .is_some_and(|header| {
                    csharp_declaration(header)
                        .split_whitespace()
                        .find(|w| !CSHARP_MODIFIERS.contains(w))
                        .is_some_and(|w| w == "interface" || w == "enum")
                });
            // An explicit implementation is reached through its interface only.
            if open && !name.contains("%2E") {
                "public"
            } else {
                "private"
            }
        }
    }
}

/// A unified-style diff of two texts with `context` lines around each hunk:
/// `@@ -a,n +b,m @@` headers (lines counted from `old_line`/`new_line`),
/// then ` `, `-` and `+` lines.
pub fn unified(old: &str, new: &str, old_line: usize, new_line: usize, context: usize) -> String {
    let al: Vec<&str> = old.split_inclusive('\n').collect();
    let bl: Vec<&str> = new.split_inclusive('\n').collect();
    let hunks = crate::line::diff_ranges(old, new, crate::line::DiffAlgorithm::Myers);
    let mut out = String::new();
    let mut i = 0;
    while i < hunks.len() {
        // Merge hunks whose context overlaps.
        let mut j = i;
        while j + 1 < hunks.len() && hunks[j + 1].0.start <= hunks[j].0.end + 2 * context {
            j += 1;
        }
        let a0 = hunks[i].0.start.saturating_sub(context);
        let a1 = (hunks[j].0.end + context).min(al.len());
        let b0 = hunks[i].1.start.saturating_sub(hunks[i].0.start - a0);
        let b1 = (hunks[j].1.end + (a1 - hunks[j].0.end)).min(bl.len());
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            old_line + a0,
            a1 - a0,
            new_line + b0,
            b1 - b0
        ));
        let mut pa = a0;
        for (ra, rb) in &hunks[i..=j] {
            for l in &al[pa..ra.start] {
                push_line(&mut out, ' ', l);
            }
            for l in &al[ra.clone()] {
                push_line(&mut out, '-', l);
            }
            for l in &bl[rb.clone()] {
                push_line(&mut out, '+', l);
            }
            pa = ra.end;
        }
        for l in &al[pa..a1] {
            push_line(&mut out, ' ', l);
        }
        i = j + 1;
    }
    out
}

fn push_line(out: &mut String, sign: char, line: &str) {
    out.push(sign);
    out.push_str(line);
    if !line.ends_with('\n') {
        out.push_str("\n\\ No newline at end of file\n");
    }
}

/// 1-based line of byte `offset` in `text`.
pub fn line_of(text: &str, offset: usize) -> usize {
    1 + text
        .as_bytes()
        .iter()
        .take(offset)
        .filter(|&&b| b == b'\n')
        .count()
}

#[cfg(test)]
#[path = "entity_diff_tests.rs"]
mod tests;

#[cfg(test)]
mod regressions {
    use super::*;

    #[test]
    fn a_shared_brace_does_not_hide_an_edit_between_entities() {
        let old = "setup(1, 0);\n\nfunction f1() {\n  one();\n}\n";
        let new = "setup(1, 1);\n\nfunction f2() {\n  two();\n}\n";
        let d = diff_file("a.ts", Some(old.as_bytes()), Some(new.as_bytes()));
        let names: Vec<_> = d.entities.iter().map(|e| (e.change, &*e.name)).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.contains(&(DeltaKind::Deleted, "f1")), "{names:?}");
        assert!(names.contains(&(DeltaKind::Added, "f2")), "{names:?}");
        assert_eq!((d.added, d.removed), (3, 3));
        assert_eq!((d.other_added, d.other_removed), (1, 1));
    }
}
