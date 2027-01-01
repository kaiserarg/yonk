//! Key-level 3-way merge for TOML config files (`pyproject.toml`,
//! `Cargo.toml`, ...), on top of the shared `keyed` core.
//!
//! The document is a list of entries: root `key = value` items, then
//! `[table]`s, each a map of its own items, merged key by key. A run of
//! `[[array]]` tables (with any `[array.sub]` tables inside it) is one atomic
//! entry, merged as lines. Multi-line arrays merge as lines too. Comments
//! and blank lines belong to the entry after them (comments before the
//! first entry and after the last stay where they are), so they are kept.
//!
//! Dependency arrays (PEP 621 `project.dependencies`, its
//! `optional-dependencies` groups, `dependency-groups`, `build-system.requires`
//! and the uv / PDM equivalents) that both sides appended to are unioned:
//! ours' new elements, then theirs', each once. The same project added
//! with different requirements stays a conflict. A few other arrays whose
//! order means nothing (Ruff's rule-code lists `select`, `ignore`,
//! `extend-select`, `extend-ignore`, `fixable` and `unfixable` under
//! `tool.ruff` or `tool.ruff.lint`, PEP 621 `classifiers`, Cargo
//! `workspace.members`) union the same way, an element being the same
//! only when its text is.
//!
//! The split is a slice of the input and must print back byte for byte.
//! Anything outside this subset (multi-line strings, a line that is not a
//! comment, header or `key = value`, an unterminated string or bracket,
//! duplicate or overlapping keys, no final newline) is
//! [`Structured::Unsupported`], and the line merge runs instead. The merged
//! text is parsed again; if it no longer parses, or a root item would land
//! after a table, the merge is a [`Structured::Conflict`]. So is a merge that
//! brings back a key one side deleted, because the other side changed the
//! header above it (`toml_moved`).

use super::keyed::{self, Body, Entry};
use super::{toml_moved, Structured};
use std::collections::{HashMap, HashSet};

/// Merge three versions of a TOML file. See the module docs.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return Structured::Unsupported;
    };
    let deps = dependency_arrays(&o);
    let resolve = |bt: &str, ot: &str, tt: &str| {
        // Only ours' own dependency-array entries (by address: the keyed
        // core hands back the very slices `parse` made).
        deps.get(&(ot.as_ptr() as usize, ot.len()))
            .and_then(|kind| union_appends(bt, ot, tt, *kind))
    };
    let mut merged = keyed::merge_body_with(Some(&b), &o, &t, &fragment_ok, &resolve);
    // Ours' new first table stands above theirs' new root item, which would
    // then be a key of that table. Theirs first puts the item above it.
    let item_after_table = |keys: &[&str]| {
        keys.windows(2)
            .any(|k| !k[0].starts_with('=') && k[1].starts_with('='))
    };
    if matches!(&merged, Ok((_, keys)) if item_after_table(keys)) {
        merged = keyed::merge_body_with(Some(&b), &t, &o, &fragment_ok, &resolve);
    }
    let Ok((text, keys)) = merged else {
        return Structured::unnamed_conflict();
    };
    // Re-parse: the merged keys must be exactly the top-level entries (a
    // root item after a table would silently become a member of it).
    match parse(&text) {
        Some(m)
            if m.members.iter().map(|e| e.key.as_str()).eq(keys)
                && !comments_multiplied(&text, ours, theirs)
                && !toml_moved::moved_and_gone(base, ours, theirs)
                && restored_deletion(base, ours, theirs, &text).is_none() =>
        {
            Structured::Clean(text)
        }
        _ => Structured::unnamed_conflict(),
    }
}

/// Whether a comment line shows up in `merged` more often than in either
/// side: a comment both sides' new keys carried (one that ended the file
/// in base) would otherwise be written twice.
fn comments_multiplied(merged: &str, ours: &str, theirs: &str) -> bool {
    fn count(text: &str) -> std::collections::HashMap<&str, usize> {
        let mut m = std::collections::HashMap::new();
        for l in text.lines() {
            if l.trim_start().starts_with('#') {
                *m.entry(l.trim_end_matches('\r')).or_default() += 1;
            }
        }
        m
    }
    let (o, t) = (count(ours), count(theirs));
    count(merged).into_iter().any(|(l, n)| {
        n > o
            .get(l)
            .copied()
            .unwrap_or(0)
            .max(t.get(l).copied().unwrap_or(0))
    })
}

/// `text` (a line merge of entry `ours`) is still one entry with its key.
fn fragment_ok(text: &str, ours: &Entry<'_>) -> bool {
    // A table member is keyed by its path alone; parsed on its own it is a
    // root item, keyed `=path`.
    let key: std::borrow::Cow<'_, str> = if ours.key.starts_with(['=', '[']) {
        ours.key.as_str().into()
    } else {
        format!("={}", ours.key).into()
    };
    parse(text).is_some_and(|d| {
        d.members.len() == 1
            && d.members[0].key == key
            && d.members[0].body.is_some() == ours.body.is_some()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Def {
    Item,
    Table,
    Array,
}

/// One logical line: an item (possibly over several lines) or a header.
pub(super) struct Unit {
    /// First and one-past-last line.
    pub lo: usize,
    pub hi: usize,
    pub path: Vec<String>,
    pub kind: Def,
}

/// Split a TOML document into entries; `None` outside the supported subset.
fn parse(text: &str) -> Option<Body<'_>> {
    if !(text.is_empty() || text.ends_with('\n')) || text.contains("\"\"\"") || text.contains("'''")
    {
        return None;
    }
    let ls = keyed::lines(text);
    let at = |i: usize| ls.get(i).map_or(text.len(), |l| l.0);
    let units = units(&ls)?;
    check_paths(&units)?;

    let mut doc = Body {
        head: &text[..units.first().map_or(text.len(), |u| at(u.lo))],
        members: Vec::new(),
        tail: &text[units.last().map_or(text.len(), |u| at(u.hi))..],
    };
    // Each entry starts right after the previous one ends.
    let start = |k: usize| {
        if k == 0 {
            at(units[0].lo)
        } else {
            at(units[k - 1].hi)
        }
    };
    let mut k = 0;
    while k < units.len() {
        let u = &units[k];
        let from = start(k);
        match u.kind {
            Def::Item => {
                doc.members.push(Entry {
                    key: format!("={}", u.path.join("\u{1f}")),
                    text: &text[from..at(u.hi)],
                    body: None,
                });
                k += 1;
            }
            Def::Table => {
                let mut end = k + 1;
                let mut members = Vec::new();
                while end < units.len() && units[end].kind == Def::Item {
                    members.push(Entry {
                        key: units[end].path.join("\u{1f}"),
                        text: &text[start(end)..at(units[end].hi)],
                        body: None,
                    });
                    end += 1;
                }
                let body = Body {
                    head: &text[from..at(u.hi)],
                    members,
                    tail: "",
                };
                if body.has_duplicate_keys() {
                    return None;
                }
                doc.members.push(Entry {
                    key: format!("[{}", u.path.join("\u{1f}")),
                    text: &text[from..at(units[end - 1].hi)],
                    body: Some(body),
                });
                k = end;
            }
            Def::Array => {
                // The run: this array's tables, their items and sub-tables.
                let mut end = k + 1;
                while end < units.len()
                    && (units[end].kind == Def::Item || units[end].path.starts_with(&u.path))
                {
                    end += 1;
                }
                doc.members.push(Entry {
                    key: format!("[[{}", u.path.join("\u{1f}")),
                    text: &text[from..at(units[end - 1].hi)],
                    body: None,
                });
                k = end;
            }
        }
    }
    if doc.has_duplicate_keys() || doc.render() != text {
        return None;
    }
    Some(doc)
}

/// Multi-line string delimiters.
const ML_DELIMS: [&str; 2] = ["\"\"\"", "'''"];

/// The logical lines of a TOML document (`keyed::lines`); `None` on a line
/// that is not a comment, header or `key = value`, or an unterminated
/// value. Multi-line strings are skipped over (`parse` rejects them first).
pub(super) fn units(ls: &[(usize, &str)]) -> Option<Vec<Unit>> {
    let mut units: Vec<Unit> = Vec::new();
    let mut i = 0;
    while i < ls.len() {
        let s = ls[i].1.trim();
        if s.is_empty() || s.starts_with('#') {
            i += 1;
            continue;
        }
        if let Some(h) = s.strip_prefix('[') {
            let (array, h) = match h.strip_prefix('[') {
                Some(h) => (true, h),
                None => (false, h),
            };
            let (path, rest) = parse_key(h)?;
            let rest = rest
                .strip_prefix(if array { "]]" } else { "]" })?
                .trim_start();
            if !(rest.is_empty() || rest.starts_with('#')) {
                return None;
            }
            units.push(Unit {
                lo: i,
                hi: i + 1,
                path,
                kind: if array { Def::Array } else { Def::Table },
            });
            i += 1;
            continue;
        }
        let (path, rest) = parse_key(s)?;
        let value = rest.strip_prefix('=')?.trim();
        if value.is_empty() || value.starts_with('#') {
            return None;
        }
        if let Some(delim) = ML_DELIMS.into_iter().find(|d| value.starts_with(d)) {
            // A multi-line string (never in `parse`'s input): skip to the
            // line that closes it. An escaped quote before the delimiter
            // is beyond this scan.
            let lo = i;
            let mut rest = &value[3..];
            i += 1;
            loop {
                if let Some(n) = rest.find(delim) {
                    if rest[..n].ends_with('\\') {
                        return None;
                    }
                    break;
                }
                rest = ls.get(i)?.1;
                i += 1;
            }
            units.push(Unit {
                lo,
                hi: i,
                path,
                kind: Def::Item,
            });
            continue;
        }
        let mut depth = 0usize;
        scan(value, &mut depth)?;
        let lo = i;
        i += 1;
        while depth > 0 {
            let l = ls.get(i)?.1;
            if ML_DELIMS.iter().any(|d| l.contains(d)) {
                return None;
            }
            scan(l, &mut depth)?;
            i += 1;
        }
        units.push(Unit {
            lo,
            hi: i,
            path,
            kind: Def::Item,
        });
    }
    Some(units)
}

/// Reject keys that are defined twice or overlap: an item is never a
/// prefix of another key, a `[table]` never redefines a dotted key's
/// implicit table, and nothing outside an `[[array]]` run extends it.
fn check_paths(units: &[Unit]) -> Option<()> {
    first_clash(units, false).is_none().then_some(())
}

/// The first key [`check_paths`] rejects, as its path. With `toml_only`,
/// only what TOML itself forbids: an `[[array]]` may then come back after
/// another table, and tables under it may follow outside its run.
fn first_clash(units: &[Unit], toml_only: bool) -> Option<Vec<String>> {
    let mut defs: Vec<(Vec<String>, Def)> = Vec::with_capacity(units.len());
    let mut implicit: HashSet<Vec<String>> = HashSet::new();
    let mut table: Vec<String> = Vec::new();
    let mut in_array = false;
    for u in units {
        match u.kind {
            Def::Item => {
                if in_array {
                    continue; // inside an atomic [[array]] run
                }
                let mut full = table.clone();
                for (n, seg) in u.path.iter().enumerate() {
                    full.push(seg.clone());
                    if n + 1 < u.path.len() {
                        implicit.insert(full.clone());
                    }
                }
                defs.push((full, Def::Item));
            }
            Def::Table | Def::Array => {
                if in_array && u.path.starts_with(&table) && u.path != table {
                    continue; // a sub-table of the run
                }
                if in_array && u.kind == Def::Array && u.path == table {
                    continue; // the next element of the run
                }
                table = u.path.clone();
                in_array = u.kind == Def::Array;
                defs.push((u.path.clone(), u.kind));
            }
        }
    }
    if toml_only {
        // A table under an `[[array]]` outside its run belongs to the
        // array's last element so far, which this scan does not track:
        // leave everything under an array alone.
        let arrays: Vec<Vec<String>> = defs
            .iter()
            .filter(|(_, k)| *k == Def::Array)
            .map(|(p, _)| p.clone())
            .collect();
        let under = |p: &Vec<String>| arrays.iter().any(|a| p.len() > a.len() && p.starts_with(a));
        defs.retain(|(p, _)| !under(p));
        implicit.retain(|p| !under(p));
    }
    if let Some((p, _)) = defs
        .iter()
        .find(|(p, k)| *k != Def::Item && implicit.contains(p))
    {
        return Some(p.clone());
    }
    defs.sort_unstable();
    for w in defs.windows(2) {
        let ((a, ak), (b, _)) = (&w[0], &w[1]);
        if toml_only && *ak == Def::Array {
            continue;
        }
        if b.starts_with(a) && (a == b || *ak != Def::Table) {
            return Some(b.clone());
        }
    }
    None
}

/// The key or table, as a TOML dotted key (quoted where needed), that `merged`
/// (git's clean line merge of `ours` and `theirs`) defines twice or
/// overlaps although neither side does: the merged file is no longer valid
/// TOML (yonk-4gpt). `None` when the merge is valid as far as this scan can
/// tell, or a version is beyond it (a line it cannot read, an escaped key):
/// it never guesses a break.
pub fn introduced_clash(ours: &str, theirs: &str, merged: &str) -> Option<String> {
    let clash = |text: &str| first_clash(&units(&keyed::lines(text))?, true);
    let path = clash(merged)?;
    // A side that is beyond the scan proves nothing: no break.
    for side in [ours, theirs] {
        match units(&keyed::lines(side)) {
            Some(u) if first_clash(&u, true).is_none() => {}
            _ => return None,
        }
    }
    Some(dotted(&path))
}

/// Full item paths in file order. Array elements have no unique key path,
/// including subtables reopened after an unrelated header.
fn item_paths(text: &str) -> Option<Vec<Vec<String>>> {
    let units = units(&keyed::lines(text))?;
    let arrays: HashSet<_> = units
        .iter()
        .filter(|u| u.kind == Def::Array)
        .map(|u| u.path.as_slice())
        .collect();
    let mut table = &[][..];
    let mut paths = Vec::new();
    for u in &units {
        if u.kind != Def::Item {
            table = &u.path;
            continue;
        }
        let path = [table, u.path.as_slice()].concat();
        if !(1..=path.len()).any(|n| arrays.contains(&path[..n])) {
            paths.push(path);
        }
    }
    Some(paths)
}

/// First base key that the line merge retained despite a deletion.
pub fn restored_deletion(base: &str, ours: &str, theirs: &str, merged: &str) -> Option<String> {
    let keys = |text: &str| Some(item_paths(text)?.into_iter().collect::<HashSet<_>>());
    let base = keys(base)?;
    let ours = keys(ours)?;
    let theirs = keys(theirs)?;
    item_paths(merged)?
        .into_iter()
        .find(|p| base.contains(p) && (!ours.contains(p) || !theirs.contains(p)))
        .map(|p| dotted(&p))
}

/// A line under a deleted or renamed header can land at a path neither side wrote.
pub fn relocated_key(ours: &str, theirs: &str, merged: &str) -> Option<String> {
    let mut known: HashSet<_> = item_paths(ours)?.into_iter().collect();
    known.extend(item_paths(theirs)?);
    item_paths(merged)?
        .into_iter()
        .find(|p| !known.contains(p))
        .map(|p| dotted(&p))
}

/// `path` written back as a TOML dotted key, so the report names the key as
/// the file spells it: bare segments as they are, any other segment quoted
/// (`'...'` when it holds a `"`; a segment never holds both quotes, since
/// [`parse_key`] reads no escapes).
fn dotted(path: &[String]) -> String {
    let mut out = String::new();
    for (n, seg) in path.iter().enumerate() {
        if n > 0 {
            out.push('.');
        }
        let bare = !seg.is_empty()
            && seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if bare {
            out.push_str(seg);
        } else {
            let q = if seg.contains('"') { '\'' } else { '"' };
            out.push(q);
            out.push_str(seg);
            out.push(q);
        }
    }
    out
}

/// A dotted key, with whitespace around the dots; quoted segments without
/// escapes. Returns the segments and the text after the key.
fn parse_key(s: &str) -> Option<(Vec<String>, &str)> {
    let mut segs = Vec::new();
    let mut rest = s.trim_start();
    loop {
        let (seg, r) = match rest.as_bytes().first()? {
            q @ (b'"' | b'\'') => {
                let end = rest[1..].find(*q as char)?;
                let seg = &rest[1..1 + end];
                if seg.contains('\\') {
                    return None;
                }
                (seg, &rest[end + 2..])
            }
            _ => {
                let n = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                    .unwrap_or(rest.len());
                if n == 0 {
                    return None;
                }
                (&rest[..n], &rest[n..])
            }
        };
        segs.push(seg.to_owned());
        rest = r.trim_start();
        match rest.strip_prefix('.') {
            Some(r) => rest = r.trim_start(),
            None => return Some((segs, rest)),
        }
    }
}

/// Track bracket depth over one line of a value; `None` on an unterminated
/// string or an unbalanced closing bracket.
fn scan(line: &str, depth: &mut usize) -> Option<()> {
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '#' => break,
            '"' => loop {
                match it.next()? {
                    '\\' => {
                        it.next()?;
                    }
                    '"' => break,
                    _ => {}
                }
            },
            '\'' => while it.next()? != '\'' {},
            '[' | '{' => *depth += 1,
            ']' | '}' => *depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    Some(())
}

/// What the elements of an array that unions appends are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// PEP 508 requirements: two are the same element when they name the
    /// same project (PEP 503), and must then be written the same.
    Requirements,
    /// Plain strings in an order-insensitive set: the same element only
    /// when the string is (quoted the same way, no escapes).
    Set,
}

/// The entries of `doc` (ours) that are arrays that union appends, by the
/// address and length of their text.
fn dependency_arrays(doc: &Body<'_>) -> HashMap<(usize, usize), Kind> {
    let mut out = HashMap::new();
    let mut add = |path: Vec<&str>, text: &str| {
        if let Some(kind) = union_kind(&path) {
            out.insert((text.as_ptr() as usize, text.len()), kind);
        }
    };
    for e in &doc.members {
        if let Some(k) = e.key.strip_prefix('=') {
            add(k.split('\u{1f}').collect(), e.text);
        } else if let (Some(t), Some(body)) = (e.key.strip_prefix('['), &e.body) {
            for m in &body.members {
                let path = t.split('\u{1f}').chain(m.key.split('\u{1f}')).collect();
                add(path, m.text);
            }
        }
    }
    out
}

/// Whether a full key path names an array whose appends union, and how
/// its elements compare.
fn union_kind(path: &[&str]) -> Option<Kind> {
    if is_dependency_key(path) {
        return Some(Kind::Requirements);
    }
    let set = match path {
        ["project", "classifiers"] | ["workspace", "members"] => true,
        ["tool", "ruff", key] | ["tool", "ruff", "lint", key] => matches!(
            *key,
            "select" | "ignore" | "extend-select" | "extend-ignore" | "fixable" | "unfixable"
        ),
        _ => false,
    };
    set.then_some(Kind::Set)
}

/// Whether a full key path names a list of requirement strings.
fn is_dependency_key(path: &[&str]) -> bool {
    matches!(
        path,
        ["project", "dependencies"]
            | ["project", "optional-dependencies", _]
            | ["dependency-groups", _]
            | ["build-system", "requires"]
            | [
                "tool",
                "uv",
                "dev-dependencies" | "constraint-dependencies" | "override-dependencies"
            ]
            | ["tool", "pdm", "dev-dependencies", _]
    )
}

/// One array element alone on its line: `indent "literal"[,] [# comment]`.
struct Elem<'a> {
    indent: &'a str,
    /// The string literal, quotes included.
    lit: &'a str,
    comma: bool,
    /// Whitespace, comment and line ending after the literal and comma.
    rest: &'a str,
}

impl<'a> Elem<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let body = line.trim_start();
        let indent = &line[..line.len() - body.len()];
        let q = body.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let mut end = None;
        let mut it = body.char_indices().skip(1);
        while let Some((i, c)) = it.next() {
            if c == '\\' && q == '"' {
                it.next()?;
            } else if c == q {
                end = Some(i + 1);
                break;
            }
        }
        let end = end?;
        let lit = &body[..end];
        // No multi-line delimiter: `""` followed by `"` opens one.
        if lit.len() == 2 && body[end..].starts_with(q) {
            return None;
        }
        let after = &body[end..];
        let t = after.trim_start_matches([' ', '\t']);
        let (comma, rest) = match t.strip_prefix(',') {
            Some(r) => (true, r),
            None => (false, after),
        };
        let r = rest.trim_start_matches([' ', '\t']);
        if !(r.is_empty() || r.starts_with('#') || r == "\n" || r == "\r\n") {
            return None;
        }
        Some(Elem {
            indent,
            lit,
            comma,
            rest,
        })
    }

    /// The line with a comma after the literal.
    fn with_comma(&self) -> String {
        format!("{}{},{}", self.indent, self.lit, self.rest)
    }

    /// What two elements are compared by: the requirement's project name,
    /// or for a set the string itself (`None`, to keep the conflict, when
    /// it has an escape, so two spellings of one string are never both
    /// kept).
    fn identity(&self, kind: Kind) -> Option<String> {
        match kind {
            Kind::Requirements => Some(self.name()),
            Kind::Set => {
                let content = &self.lit[1..self.lit.len() - 1];
                (!content.contains('\\')).then(|| content.to_owned())
            }
        }
    }

    /// The PEP 508 project name the requirement starts with, normalised
    /// (PEP 503); the whole content when it starts with no name.
    fn name(&self) -> String {
        let content = &self.lit[1..self.lit.len() - 1];
        let n = content
            .trim_start()
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .unwrap_or(content.trim_start().len());
        let name = &content.trim_start()[..n];
        if name.is_empty() {
            return content.to_owned();
        }
        let mut out = String::with_capacity(name.len());
        for c in name.chars() {
            if matches!(c, '-' | '_' | '.') {
                if !out.ends_with('-') {
                    out.push('-');
                }
            } else {
                out.push(c.to_ascii_lowercase());
            }
        }
        out
    }
}

/// A blank or comment-only line.
fn is_filler(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

/// Union the elements both sides appended to a multi-line dependency array
/// (`b`, `o`, `t`: one entry's text in base, ours, theirs), or `None` to keep
/// the conflict.
///
/// Each side must be base with lines inserted right before the closing `]`
/// line and nothing else changed, except a comma added after base's last
/// element (the same on both sides). The inserted lines are one string
/// element each, or blank or comment lines. The result is base's lines,
/// ours' new lines, theirs' new lines, the closing line. The same element
/// added on both sides is written once; the same project added with
/// different requirements (`"httpx>=0.27"` and `"httpx<1"`) is a conflict.
/// For a [`Kind::Set`] array elements compare by their text instead.
fn union_appends(b: &str, o: &str, t: &str, kind: Kind) -> Option<String> {
    fn lines(s: &str) -> Vec<&str> {
        s.split_inclusive('\n').collect()
    }
    let (bl, ol, tl) = (lines(b), lines(o), lines(t));
    let (b_close, b_pre) = bl.split_last()?;
    let (o_close, o_rest) = ol.split_last()?;
    let (t_close, t_rest) = tl.split_last()?;
    if !b_close.trim_start().starts_with(']') || o_close != b_close || t_close != b_close {
        return None;
    }
    let n = b_pre.len();
    if o_rest.len() <= n || t_rest.len() <= n {
        return None;
    }
    let (o_pre, o_add) = o_rest.split_at(n);
    let (t_pre, t_add) = t_rest.split_at(n);
    if o_pre != t_pre {
        return None;
    }
    // The prefix is base's, but for a comma after its last element.
    let (b_last, b_head) = b_pre.split_last()?;
    if o_pre[..n - 1] != *b_head {
        return None;
    }
    let pre_last = o_pre[n - 1];
    if pre_last != *b_last {
        let e = Elem::parse(b_last)?;
        if e.comma || e.with_comma() != pre_last {
            return None;
        }
    }
    // The array must be open on the prefix's last line: never insert into
    // a string or after the closing bracket.
    let mut depth = 0usize;
    for l in o_pre {
        scan(l, &mut depth)?;
    }
    if depth != 1 {
        return None;
    }

    let elems = |add: &[&str]| -> Option<Vec<Option<(String, usize)>>> {
        add.iter()
            .enumerate()
            .map(|(i, l)| {
                if is_filler(l) {
                    Some(None)
                } else {
                    Elem::parse(l)?.identity(kind).map(|id| Some((id, i)))
                }
            })
            .collect()
    };
    let (oe, te) = (elems(o_add)?, elems(t_add)?);
    if oe.iter().all(Option::is_none) || te.iter().all(Option::is_none) {
        return None;
    }
    // Theirs' elements ours added too, as written, are dropped; the same
    // project with another requirement is a conflict.
    fn lit(l: &str) -> Option<&str> {
        Elem::parse(l).map(|e| e.lit)
    }
    let mut drop = vec![false; t_add.len()];
    for (name, ti) in te.iter().flatten() {
        for (oname, oi) in oe.iter().flatten() {
            if name == oname {
                if lit(t_add[*ti]) != lit(o_add[*oi]) {
                    return None;
                }
                drop[*ti] = true;
            }
        }
    }
    let kept: Vec<&str> = t_add
        .iter()
        .zip(&drop)
        .filter(|(_, d)| !**d)
        .map(|(l, _)| *l)
        .collect();
    // A comment next to a dropped element could lose its subject.
    if drop.contains(&true) && kept.iter().any(|l| l.trim().starts_with('#')) {
        return None;
    }

    let mut out = String::with_capacity((o.len() + t.len()).saturating_sub(b.len()));
    for l in o_pre {
        out.push_str(l);
    }
    // Every element but the last needs its comma; ours' last one gets it
    // when theirs' follow.
    let added: Vec<&str> = o_add.iter().chain(&kept).copied().collect();
    let last = added.iter().rposition(|l| !is_filler(l))?;
    let last_ours = o_add.iter().rposition(|l| !is_filler(l))?;
    for (i, l) in added.iter().enumerate() {
        match Elem::parse(l) {
            Some(e) if i < last && !e.comma => {
                if i != last_ours {
                    return None; // a side's own list lacks a comma
                }
                out.push_str(&e.with_comma());
            }
            _ => out.push_str(l),
        }
    }
    out.push_str(b_close);
    Some(out)
}

pub(super) fn version_parts_split(base: &str, ours: &str, theirs: &str) -> bool {
    // parse encodes dotted paths with a unit separator and tags root keys.
    fn parts<'a>(doc: &Body<'a>) -> HashMap<String, &'a str> {
        let mut values = HashMap::new();
        let mut add = |path: String, text: &'a str| {
            let mut segments = path.rsplit('\u{1f}');
            let Some(name) = segments.next() else { return };
            if !crate::merge::version_parts::is_part_in(name, segments.next()) {
                return;
            }
            let Some(line) = text
                .lines()
                .map(str::trim_start)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
            else {
                return;
            };
            if let Some((_, rest)) = parse_key(line) {
                if let Some(value) = rest.strip_prefix('=') {
                    if !value.trim_start().starts_with(['[', '{']) {
                        values.insert(path, text);
                    }
                }
            }
        };
        for e in &doc.members {
            if let Some(key) = e.key.strip_prefix('=') {
                add(key.to_owned(), e.text)
            } else if let (Some(table), Some(body)) = (e.key.strip_prefix('['), &e.body) {
                for item in &body.members {
                    add(format!("{table}\u{1f}{}", item.key), item.text)
                }
            }
        }
        values
    }
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return false;
    };
    let (o, t) = (parts(&o), parts(&t));
    let mut groups = HashMap::new();
    for (path, b) in parts(&b) {
        let (Some(&o), Some(&t)) = (o.get(&path), t.get(&path)) else {
            continue;
        };
        let parent = path.rsplit_once('\u{1f}').map_or("", |(p, _)| p);
        let (left, right) = groups.entry(parent.to_owned()).or_insert((false, false));
        *left |= o != b && t == b;
        *right |= t != b && o == b;
        if *left && *right {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_tables_and_arrays_do_not_split() {
        let b = "version.minor = 1\nappVersion.patch = 2\nversion.build = [3]\n";
        let o = b.replace('1', "4");
        let t = b.replace('2', "5").replace('3', "6");
        assert!(!version_parts_split(b, &o, &t));
        assert!(!version_parts_split(b, &o, "["));
    }

    #[test]
    fn dotted_version_parts() {
        let b = "version.minor = 1\nversion.patch = 2\n";
        assert!(version_parts_split(
            b,
            &b.replace('1', "3"),
            &b.replace('2', "4")
        ));
    }

    fn clean(base: &str, ours: &str, theirs: &str) -> String {
        match merge(base, ours, theirs) {
            Structured::Clean(s) => s,
            other => panic!("expected clean, got {other:?}"),
        }
    }

    #[test]
    fn round_trips_and_splits() {
        let doc = "# top\n\ntitle = \"x\" # c\na.b = 1\n\n# about t\n[t]\nk = [\n  1, # one\n  \"]\",\n]\n'q' = { x = 1 }\n\n[[arr]]\nn = 1\n[arr.sub]\nm = 2\n[[arr]]\nn = 2\n\n[u]\n# end\n";
        let d = parse(doc).unwrap();
        assert_eq!(d.render(), doc);
        assert_eq!(d.head, "# top\n\n");
        assert_eq!(d.tail, "# end\n");
        let keys: Vec<_> = d.members.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["=title", "=a\u{1f}b", "[t", "[[arr", "[u"]);
        let t = d.members[2].body.as_ref().unwrap();
        assert_eq!(t.head, "\n# about t\n[t]\n");
        assert_eq!(t.members.len(), 2);
        assert_eq!(t.members[0].text, "k = [\n  1, # one\n  \"]\",\n]\n");
    }

    #[test]
    fn unsupported_inputs() {
        for bad in [
            "a = 1",                   // no final newline
            "a = \"\"\"\nx\n\"\"\"\n", // multi-line string
            "a = 1\na = 2\n",          // duplicate key
            "[t]\n[t]\n",              // duplicate table
            "a.b = 1\n[a]\nc = 1\n",   // table redefines a dotted key's table
            "a = 1\n[a.b]\n",          // item extended by a table
            "[[x]]\n[t]\n[x.y]\n",     // array extended outside its run
            "[x]\n[[x]]\n",            // table and array of tables
            "a = [1,\n",               // unterminated array
            "a = \"x\n",               // unterminated string
            "a = ]\n",                 // unbalanced
            "just words\n",            // not toml
            "a =\n",                   // no value
            "[t] x = 1\n",             // junk after a header
            "\"a\\\"b\" = 1\n",        // escaped key
        ] {
            assert!(parse(bad).is_none(), "{bad}");
            assert_eq!(merge("a = 1\n", bad, "a = 1\n"), Structured::Unsupported);
        }
        assert!(parse("").is_some());
        assert!(parse("[a]\n[a.b]\nc = 1\n[[x]]\n[x.y]\n").is_some());
    }

    #[test]
    fn same_key_different_values_conflicts() {
        let base = "[project]\nname = \"p\"\nversion = \"1.0\"\n";
        let cases = [
            // scalar changed both ways
            (
                "[project]\nname = \"p\"\nversion = \"1.1\"\n",
                "[project]\nname = \"p\"\nversion = \"2.0\"\n",
            ),
            // changed on one side, removed on the other
            (
                "[project]\nname = \"p\"\nversion = \"1.1\"\n",
                "[project]\nname = \"p\"\n",
            ),
            // same new key with different values
            (
                "[project]\nname = \"p\"\nversion = \"1.0\"\nlicense = \"MIT\"\n",
                "[project]\nname = \"p\"\nversion = \"1.0\"\nlicense = \"BSD\"\n",
            ),
            // same new table with different contents
            (
                "[project]\nname = \"p\"\nversion = \"1.0\"\n[x]\na = 1\n",
                "[project]\nname = \"p\"\nversion = \"1.0\"\n[x]\na = 2\n",
            ),
        ];
        for (ours, theirs) in cases {
            assert_eq!(
                merge(base, ours, theirs),
                Structured::unnamed_conflict(),
                "{ours}"
            );
            assert_eq!(
                merge(base, theirs, ours),
                Structured::unnamed_conflict(),
                "{theirs}"
            );
        }
    }

    #[test]
    fn parallel_keys_merge_and_keep_comments() {
        let base = "# deps\n[deps]\na = \"1\"\n\n[tool]\nx = 1\n";
        let ours = "# deps\n[deps]\na = \"1\"\n# why b\nb = \"2\"\n\n[tool]\nx = 1\n";
        let theirs = "# deps\n[deps]\na = \"1\"\nc = \"3\"\n\n[tool]\nx = 2\n\n[new]\ny = 1\n";
        assert_eq!(
            clean(base, ours, theirs),
            "# deps\n[deps]\na = \"1\"\n# why b\nb = \"2\"\nc = \"3\"\n\n[tool]\nx = 2\n\n[new]\ny = 1\n"
        );
    }

    #[test]
    fn arrays_merge_as_lines() {
        let base = "deps = [\n  \"a\",\n  \"b\",\n  \"c\",\n]\n";
        let ours = "deps = [\n  \"a0\",\n  \"b\",\n  \"c\",\n]\n";
        let theirs = "deps = [\n  \"a\",\n  \"b\",\n  \"c0\",\n]\n";
        assert_eq!(
            clean(base, ours, theirs),
            "deps = [\n  \"a0\",\n  \"b\",\n  \"c0\",\n]\n"
        );
        // Both appended: the line merge conflicts, so does the key.
        let ours = "deps = [\n  \"a\",\n  \"b\",\n  \"c\",\n  \"d\",\n]\n";
        let theirs = "deps = [\n  \"a\",\n  \"b\",\n  \"c\",\n  \"e\",\n]\n";
        assert!(merge(base, ours, theirs).is_conflict());
    }

    /// An array inside a table, changed on both sides, merges as lines
    /// while keys are added to the same table on both sides.
    #[test]
    fn table_arrays_merge_as_lines() {
        let base = "[project]\nname = \"p\"\ndeps = [\n  \"a\",\n  \"b\",\n  \"c\",\n]\n";
        let ours = "[project]\nname = \"p\"\ndeps = [\n  \"a0\",\n  \"b\",\n  \"c\",\n]\nx = 1\n";
        let theirs = "[project]\nname = \"p\"\ndeps = [\n  \"a\",\n  \"b\",\n  \"c0\",\n]\ny = 2\n";
        assert_eq!(
            clean(base, ours, theirs),
            "[project]\nname = \"p\"\ndeps = [\n  \"a0\",\n  \"b\",\n  \"c0\",\n]\nx = 1\ny = 2\n"
        );
    }

    /// A comment that ended base, carried by both sides' new keys, is not
    /// written twice: that is a conflict (git's line merge decides).
    #[test]
    fn trailing_comment_is_not_duplicated() {
        let base = "[t]\na = 1\n# end\n";
        let ours = "[t]\na = 1\n# end\nb = 2\n";
        let theirs = "[t]\na = 1\n# end\nc = 3\n";
        assert!(merge(base, ours, theirs).is_conflict());
    }

    #[test]
    fn root_items_stay_before_tables() {
        // Theirs adds a root key after one ours removed, ahead of a table
        // ours added first: it must not end up inside a table.
        let base = "a = 1\n[t]\nx = 1\n";
        let ours = "[s]\ny = 1\n[t]\nx = 1\n";
        let theirs = "a = 1\nb = 2\n[t]\nx = 1\n";
        let m = merge(base, ours, theirs);
        match m {
            Structured::Clean(s) => {
                let d = parse(&s).unwrap();
                assert!(d.members.iter().any(|e| e.key == "=b"), "{s}");
            }
            Structured::Conflict(_) => {}
            Structured::Unsupported => panic!("unsupported"),
        }
    }

    #[test]
    fn crlf_round_trips() {
        let base = "[t]\r\na = 1\r\n";
        let ours = "[t]\r\na = 1\r\nb = 2\r\n";
        let theirs = "[t]\r\na = 1\r\nc = 3\r\n";
        assert_eq!(
            clean(base, ours, theirs),
            "[t]\r\na = 1\r\nb = 2\r\nc = 3\r\n"
        );
    }

    fn fixture(case: &str) -> [String; 3] {
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/toml")
            .join(case);
        ["base", "ours", "theirs"].map(|f| std::fs::read_to_string(dir.join(f)).unwrap())
    }

    /// Acceptance: both sides adding dependencies (and other keys) to a
    /// `pyproject.toml` merges clean, where git's line merge conflicts, and
    /// every merged line is a line of ours or theirs, as written.
    #[test]
    fn pyproject_parallel_dependencies_merge_clean_and_keep_formatting() {
        let [base, ours, theirs] = fixture("pyproject_parallel_add");
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/toml/pyproject_parallel_add");
        let expected = std::fs::read_to_string(dir.join("expected")).unwrap();
        assert_eq!(clean(&base, &ours, &theirs), expected);
        let git = crate::line::merge_lines(&base, &ours, &theirs, &Default::default());
        assert!(!git.is_clean());
        let r = crate::merge::merge_files_report(
            std::path::Path::new("pyproject.toml"),
            &base,
            &ours,
            &theirs,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(
            r.outcome,
            crate::merge::MergeOutcome::Clean(expected.clone())
        );
        let known: HashSet<&str> = ours.lines().chain(theirs.lines()).collect();
        for l in expected.lines() {
            assert!(known.contains(l), "{l:?} is new");
        }
    }

    /// Acceptance: the pallets/flask merge 6a2f545bfd8e (`pyproject.toml`,
    /// the bench smoke trap) gets no more conflicts than git: it merges
    /// clean, exactly as git merged it.
    #[test]
    fn flask_6a2f545_pyproject_no_more_conflicts_than_git() {
        let [base, ours, theirs] = fixture("flask_6a2f545_pyproject");
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/toml/flask_6a2f545_pyproject");
        let git_text = std::fs::read_to_string(dir.join("git_expected")).unwrap();
        let git = crate::line::merge_lines(&base, &ours, &theirs, &Default::default());
        assert!(git.is_clean());
        assert_eq!(git.text, git_text);
        let r = crate::merge::merge_files_report(
            std::path::Path::new("pyproject.toml"),
            &base,
            &ours,
            &theirs,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(r.outcome, crate::merge::MergeOutcome::Clean(git_text));
    }

    /// Acceptance (yonk-mgsu): the pallets/flask merge bc143499cf11
    /// (`pyproject.toml`), where theirs moved `[project.optional-dependencies]`
    /// above `[project.urls]` and added tables there, keeps theirs' table
    /// order: Yonk's clean merge is git's, which is the human merge commit's
    /// file, either way round.
    #[test]
    fn flask_bc14349_pyproject_keeps_table_order() {
        let [base, ours, theirs] = fixture("flask_bc14349_pyproject");
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/toml/flask_bc14349_pyproject");
        let human = std::fs::read_to_string(dir.join("git_expected")).unwrap();
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let git = crate::line::merge_lines(&base, o, t, &Default::default());
            assert!(git.is_clean());
            assert_eq!(git.text, human);
            assert_eq!(clean(&base, o, t), human);
            let r = crate::merge::merge_files_report(
                std::path::Path::new("pyproject.toml"),
                &base,
                o,
                t,
                &Default::default(),
            )
            .unwrap();
            assert_eq!(r.outcome, crate::merge::MergeOutcome::Clean(human.clone()));
            assert_eq!(r.breaks, 0);
        }
    }

    /// Following theirs' table order never lets a root item land in a
    /// table, and never hides a conflict.
    #[test]
    fn theirs_table_order_stays_valid_and_keeps_conflicts() {
        let base = "a = 1\n[t]\nx = 1\n[u]\ny = 1\n";
        let ours = "a = 1\nb = 2\n[t]\nx = 1\n[u]\ny = 1\n";
        let theirs = "a = 1\n[u]\ny = 1\n[t]\nx = 1\n";
        assert_eq!(
            clean(base, ours, theirs),
            "a = 1\nb = 2\n[u]\ny = 1\n[t]\nx = 1\n"
        );
        // Theirs moves the tables and changes `t.x`; ours changes it too.
        let ours = "a = 1\n[t]\nx = 2\n[u]\ny = 1\n";
        let theirs = "a = 1\n[u]\ny = 1\n[t]\nx = 3\n";
        assert!(merge(base, ours, theirs).is_conflict());
        assert!(merge(base, theirs, ours).is_conflict());
    }

    /// A key both sides changed differently, where git's line merge is
    /// clean, is left to git: never more conflicts than git. Where git
    /// conflicts too, the conflict stays.
    #[test]
    fn never_more_conflicts_than_git() {
        let report = |b: &str, o: &str, t: &str| {
            crate::merge::merge_files_report(
                std::path::Path::new("Cargo.toml"),
                b,
                o,
                t,
                &Default::default(),
            )
            .unwrap()
        };
        // The flask merge (the bench smoke trap): git's line merge is
        // clean and valid, so it stands, with no break. A key-level
        // conflict git merges cleanly used to be tested here with a key
        // added twice in different places; that result is not valid TOML,
        // so it is now a break (`git_duplicate_key_is_a_break`). The branch
        // that leaves a valid clean line merge to git is shared with JSON
        // config files and tested there
        // (`json_config_conflicts_on_the_key_only_and_never_worse_than_git`).
        let [base, ours, theirs] = fixture("flask_6a2f545_pyproject");
        let (base, ours, theirs) = (base.as_str(), ours.as_str(), theirs.as_str());
        let git = crate::line::merge_lines(base, ours, theirs, &Default::default());
        assert!(git.is_clean());
        assert_eq!(introduced_clash(ours, theirs, &git.text), None);
        let r = report(base, ours, theirs);
        assert_eq!(r.outcome, crate::merge::MergeOutcome::Clean(git.text));
        assert_eq!(r.breaks, 0);
        let [base, ours, theirs] = fixture("pyproject_version_conflict");
        let git = crate::line::merge_lines(&base, &ours, &theirs, &Default::default());
        let r = report(&base, &ours, &theirs);
        assert!(r.outcome.conflicts() > 0);
        assert!(r.outcome.conflicts() <= git.conflicts.max(1));
    }

    /// Acceptance (yonk-4gpt): git's clean line merge of a TOML config
    /// file that defines a key or table twice (both sides added it, in
    /// different places) is invalid TOML: a semantic break, kept as one
    /// whole-file conflict and counted, also where the key-level merge
    /// cannot read the file (a multi-line string).
    #[test]
    fn relocated_key_cases() {
        for (a, b, m, want) in [
            (
                "[u]\n",
                "[t]\nk0 = 0\nk1 = 1\n[u]\n",
                "k1 = 1\n[u]\n",
                Some("k1"),
            ),
            (
                "[t]\r\n",
                "[t]\r\n[u]\r\nz = 1\r\n",
                "[t]\r\nz = 1\r\n",
                Some("t.z"),
            ),
            ("[t]\nx=1\n", "[u]\ny=2\n", "[t]\nx=1\n[u]\ny=2\n", None),
            ("x=1\n", "y=2\n", "x=1\ny=2\n", None),
            ("[[bin]]\nx=1\n", "[[bin]]\ny=2\n", "[[bin]]\nz=3\n", None),
            ("d.x = 1\n", "", "[d]\nx = 1\n", None),
            ("bad = [\n", "", "x=1\n", None),
        ] {
            for (ours, theirs) in [(a, b), (b, a)] {
                assert_eq!(relocated_key(ours, theirs, m).as_deref(), want, "{m}");
            }
        }
    }

    #[test]
    fn table_deleted_member_added_is_a_conflict() {
        for head in ["", "notes = \"\"\"\nz = 3\n[a]\n\"\"\"\n"] {
            // Separate the edits with a shared blank line so the line merge is clean.
            let base = format!("{head}[t]\nk0 = 0\n\n[u]\n");
            let deleted = format!("{head}\n[u]\n");
            let added = format!("{head}[t]\nk0 = 0\n\nk1 = 1\n[u]\n");
            for (ours, theirs) in [(&deleted, &added), (&added, &deleted)] {
                let r = crate::merge::merge_files_report(
                    std::path::Path::new("Cargo.toml"),
                    &base,
                    ours,
                    theirs,
                    &Default::default(),
                )
                .unwrap();
                assert_eq!(r.outcome.conflicts(), 1);
                assert_eq!(r.line_conflicts, Some(0));
                assert!(r.refused_clean && r.config_clash.is_none() && r.config_break.is_none());
                assert_eq!(r.breaks, 0);
                assert!(r.outcome.text().starts_with(
                    "<<<<<<< ours (yonk: git's line merge moves TOML key `k1` into another table)\n"
                ));
            }
        }
    }

    #[test]
    fn git_duplicate_key_is_a_break() {
        // Lines inside a multi-line string that look like a key and a table.
        let ml = "notes = \"\"\"\nz = 3\n[a]\n\"\"\"\n";
        let cases = [
            // The same key added with different values at different places.
            (
                "[a]\nx = 1\ny = 1\nw = 1\n",
                "[a]\nz = 1\nx = 1\ny = 1\nw = 1\n",
                "[a]\nx = 1\ny = 1\nw = 1\nz = 2\n",
                "a.z",
                "",
            ),
            // The same table added with different contents at both ends.
            (
                "[p]\nn = 1\nm = 1\nk = 1\n",
                "[x]\na = 1\n\n[p]\nn = 1\nm = 1\nk = 1\n",
                "[p]\nn = 1\nm = 1\nk = 1\n\n[x]\na = 2\n",
                "x",
                "",
            ),
            // Beyond the key-level merge (a multi-line string), still caught.
            (
                "[a]\nx = 1\ny = 1\nw = 1\n",
                "[a]\nz = 1\nx = 1\ny = 1\nw = 1\n",
                "[a]\nx = 1\ny = 1\nw = 1\nz = 2\n",
                "a.z",
                ml,
            ),
        ];
        for (n, (base, ours, theirs, key, head)) in cases.into_iter().enumerate() {
            let (base, ours, theirs) = (
                format!("{head}{base}"),
                format!("{head}{ours}"),
                format!("{head}{theirs}"),
            );
            let git = crate::line::merge_lines(&base, &ours, &theirs, &Default::default());
            assert!(git.is_clean(), "{n}");
            assert_eq!(
                introduced_clash(&ours, &theirs, &git.text).as_deref(),
                Some(key),
                "{n}: {}",
                git.text
            );
            if head.is_empty() {
                assert!(merge(&base, &ours, &theirs).is_conflict(), "{n}");
            } else {
                assert_eq!(merge(&base, &ours, &theirs), Structured::Unsupported);
            }
            let r = crate::merge::merge_files_report(
                std::path::Path::new("pyproject.toml"),
                &base,
                &ours,
                &theirs,
                &Default::default(),
            )
            .unwrap();
            assert_eq!(r.outcome.conflicts(), 1, "{n}: {r:?}");
            assert_eq!(r.breaks, 1, "{n}: {r:?}");
            assert_eq!(r.line_conflicts, Some(0), "{n}: {r:?}");
            let text = r.outcome.text();
            assert!(text.starts_with("<<<<<<< ") && text.contains(&*ours), "{n}");
            // The opening marker names the clashing key (yonk-aq7s); the
            // others stay as they were.
            let opening =
                format!("<<<<<<< ours (yonk: git's line merge defines TOML key `{key}` twice)\n");
            assert!(text.starts_with(&opening), "{n}: {text}");
            assert!(text.contains("\n>>>>>>> theirs\n"), "{n}: {text}");
        }
    }

    /// The key named in the marker of a TOML break is spelled as a TOML
    /// dotted key, in every conflict style, and a TOML conflict that is no
    /// break keeps git's plain markers (yonk-aq7s).
    #[test]
    fn toml_break_marker_names_the_key() {
        let report = |base: &str, ours: &str, theirs: &str, style| {
            let mut opts = crate::merge::MergeOptions::default();
            opts.line.style = style;
            crate::merge::merge_files_report(
                std::path::Path::new("Cargo.toml"),
                base,
                ours,
                theirs,
                &opts,
            )
            .unwrap()
        };
        let base = "[\"a b\"]\nx = 1\ny = 1\nw = 1\n";
        let ours = "[\"a b\"]\nz.\"q r\" = 1\nx = 1\ny = 1\nw = 1\n";
        let theirs = "[\"a b\"]\nx = 1\ny = 1\nw = 1\nz.\"q r\" = 2\n";
        for style in [
            crate::line::ConflictStyle::Merge,
            crate::line::ConflictStyle::Diff3,
            crate::line::ConflictStyle::Zdiff3,
        ] {
            let r = report(base, ours, theirs, style);
            assert_eq!((r.outcome.conflicts(), r.breaks), (1, 1), "{style:?}");
            assert_eq!(r.config_break.as_deref(), Some("\"a b\".z.\"q r\""));
            let f = r.config_break_finding().unwrap();
            assert_eq!(f.kind, crate::checks::FindingKind::DuplicateDefinition);
            assert_eq!(f.symbol, "\"a b\".z.\"q r\"");
            let text = r.outcome.text();
            let first = text.lines().next().unwrap_or_default();
            assert_eq!(
                first,
                "<<<<<<< ours (yonk: git's line merge defines TOML key `\"a b\".z.\"q r\"` twice)",
                "{style:?}"
            );
            if style != crate::line::ConflictStyle::Merge {
                assert!(text.contains("\n||||||| base\n"), "{style:?}: {text}");
            }
        }
        // The same key changed on both sides: a conflict, but no break.
        let r = report(
            "[a]\nv = 1\n",
            "[a]\nv = 2\n",
            "[a]\nv = 3\n",
            crate::line::ConflictStyle::Merge,
        );
        assert_eq!((r.outcome.conflicts(), r.breaks), (1, 0));
        assert!(r.config_break.is_none() && r.config_break_finding().is_none());
        assert!(!r.outcome.text().contains("(yonk:"), "{:?}", r.outcome);
    }

    /// What the break check calls invalid TOML, and what it leaves alone:
    /// only definitions TOML forbids, never a clash a side already had, and
    /// nothing in a file it cannot read.
    #[test]
    fn restored_deletion_flags_only_deleted_keys() {
        let base = "[t]\nk0 = 0\nk1 = 1\n";
        let moved = "[t]\nk1 = 1\nk0 = 2\n";
        let deleted = "[t]\nk1 = 1\n";
        let array = "[[bin]]\nx = 1\n[bin.sub]\ny = 2\n";
        for (b, o, t, m, expected) in [
            (base, moved, deleted, moved, Some("t.k0")),
            (base, deleted, moved, moved, Some("t.k0")),
            (base, "", "", moved, Some("t.k1")),
            ("d.x = 1\n", "[d]\nx = 1\n", "d.x = 1\n", "d.x = 1\n", None),
            (array, "", array, array, None),
            (base, "words\n", deleted, moved, None),
            (base, moved, base, moved, None),
            (base, "[u]\nk0 = 0\n", base, "[u]\nk0 = 0\n", None),
        ] {
            assert_eq!(restored_deletion(b, o, t, m).as_deref(), expected, "{m:?}");
        }
    }

    #[test]
    fn introduced_clash_flags_only_invalid_toml() {
        let ok = "a = 1\n";
        for (merged, want) in [
            ("a = 1\na = 2\n", Some("a")),
            ("[t]\nx = 1\n[t]\ny = 1\n", Some("t")),
            ("[t]\nx = 1\n[u]\n[t]\nx = 2\n", Some("t")),
            ("a.b = 1\n[a]\nc = 1\n", Some("a")),
            ("a = 1\n[a.b]\n", Some("a.b")),
            ("[t]\nx = { y = 1 }\n[t.x]\n", Some("t.x")),
            ("\"q\" = 1\nq = 2\n", Some("q")),
            // Named as a dotted key the file could spell: quoted where needed.
            ("[\"a b\"]\nx = 1\n[\"a b\"]\ny = 1\n", Some("\"a b\"")),
            (
                "t.'say \"hi\"' = 1\nt.'say \"hi\"' = 2\n",
                Some("t.'say \"hi\"'"),
            ),
            ("t.\"\".x = 1\nt.\"\".x = 2\n", Some("t.\"\".x")),
            ("[s.\"1.2\"]\n[s.\"1.2\"]\n", Some("s.\"1.2\"")),
            ("k = \"\"\"\nk = 2\n\"\"\"\n", None),
            ("k = '''\n[t]\n[t]\n'''\n", None),
            ("k = \"\"\"one line\"\"\"\nk = 2\n", Some("k")),
            ("[[x]]\nn = 1\n[t]\n[[x]]\nn = 1\n", None),
            ("[[x]]\nn = 1\n[t]\n[x.y]\n", None),
            // Each `[x.y]` belongs to a different element of `x`.
            (
                "[[x]]\nn = 1\n[t]\n[x.y]\na = 1\n[[x]]\nn = 2\n[u]\n[x.y]\na = 2\n",
                None,
            ),
            ("[a.b]\nc = 1\n[a]\nd = 1\n", None),
            ("[f]\napple.color = 1\n[f.apple.texture]\n", None),
            ("a = 1\nb = 2", None),
            // Beyond the scan: never a guess.
            ("a = 1\na = 2\njust words\n", None),
            ("\"a\\\"b\" = 1\n\"a\\\"b\" = 1\n", None),
            ("k = \"\"\"x\\\"\"\"\nk = 2\n\"\"\"\n", None),
        ] {
            assert_eq!(
                introduced_clash(ok, ok, merged).as_deref(),
                want,
                "{merged}"
            );
        }
        // A side that already defines the key twice: the merge added nothing.
        let dup = "a = 1\na = 2\n";
        assert_eq!(introduced_clash(dup, ok, dup), None);
        assert_eq!(introduced_clash(ok, dup, dup), None);
        // A side the scan cannot read proves nothing either.
        assert_eq!(introduced_clash("words\n", ok, dup), None);
    }

    /// Acceptance: `pyproject_version_conflict` conflicts on
    /// `project.version` only. Theirs' `line-length` change merges in, the
    /// file has exactly one conflict region, and it holds both versions.
    #[test]
    fn pyproject_version_conflict_is_on_that_key_only() {
        let [base, ours, theirs] = fixture("pyproject_version_conflict");
        let r = crate::merge::merge_files_report(
            std::path::Path::new("pyproject.toml"),
            &base,
            &ours,
            &theirs,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(r.outcome.conflicts(), 1, "{r:?}");
        let text = r.outcome.text();
        let start = text.find("<<<<<<< ").unwrap();
        let end = text[start..].find(">>>>>>> ").unwrap() + start;
        let region = &text[start..end];
        assert!(region.contains("version = \"0.4.0\""), "{text}");
        assert!(region.contains("version = \"1.0.0\""), "{text}");
        for other in ["name", "description", "dependencies", "line-length"] {
            assert!(!region.contains(other), "{other} in conflict: {text}");
        }
        assert!(text.contains("line-length = 88\n"), "{text}");
        assert!(!text.contains("line-length = 100"), "{text}");
    }

    /// Acceptance: a parse error on any side falls back to the line merge.
    #[test]
    fn parse_error_falls_back_to_the_line_merge() {
        let base = "[project]\nname = \"p\"\n";
        let ours = "[project]\nname = \"p\"\nversion = \"1\"\n";
        let broken = "[project\nname = \"p\"\n";
        for (b, o, t) in [
            (broken, ours, base),
            (base, broken, ours),
            (base, ours, broken),
        ] {
            assert_eq!(merge(b, o, t), Structured::Unsupported);
            let r = crate::merge::merge_files_report(
                std::path::Path::new("pyproject.toml"),
                b,
                o,
                t,
                &Default::default(),
            )
            .unwrap();
            let git = crate::line::merge_lines(b, o, t, &Default::default());
            assert_eq!(r.outcome.text(), git.text);
            assert_eq!(r.outcome.conflicts(), git.conflicts);
        }
    }

    /// Acceptance (yonk-tm7q): both sides appending to `pyproject.toml`
    /// dependency arrays (PEP 621 `dependencies`, an optional-dependencies
    /// group) merge clean as the union, ours first, where git's line merge
    /// conflicts; an element both added is written once, comments kept.
    #[test]
    fn pyproject_dependency_appends_union() {
        let [base, ours, theirs] = fixture("pyproject_dependency_union");
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/toml/pyproject_dependency_union");
        let expected = std::fs::read_to_string(dir.join("expected")).unwrap();
        assert!(!crate::line::merge_lines(&base, &ours, &theirs, &Default::default()).is_clean());
        assert_eq!(clean(&base, &ours, &theirs), expected);
        let r = crate::merge::merge_files_report(
            std::path::Path::new("pyproject.toml"),
            &base,
            &ours,
            &theirs,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(r.outcome, crate::merge::MergeOutcome::Clean(expected));
        assert_eq!(r.breaks, 0);
    }

    /// Every dependency-array key unions; base's last element without a
    /// trailing comma gets one on both sides, and ours' last new element
    /// gets one before theirs'.
    #[test]
    fn dependency_array_union_cases() {
        let arr = |head: &str, key: &str, items: &[&str]| {
            let mut s = format!("{head}{key} = [\n");
            for i in items {
                s.push_str(&format!("  {i}\n"));
            }
            s.push_str("]\n");
            s
        };
        for (head, key) in [
            ("[project]\n", "dependencies"),
            ("", "project.dependencies"),
            ("[project.optional-dependencies]\n", "docs"),
            ("[dependency-groups]\n", "test"),
            ("[build-system]\n", "requires"),
            ("[tool.uv]\n", "dev-dependencies"),
            ("[tool.pdm.dev-dependencies]\n", "lint"),
            ("[project]\n", "'dependencies'"),
        ] {
            let case = |b: &[&str], o: &[&str], t: &[&str]| {
                (arr(head, key, b), arr(head, key, o), arr(head, key, t))
            };
            // Trailing commas everywhere.
            let (b, o, t) = case(&["\"a\","], &["\"a\",", "\"b\","], &["\"a\",", "\"c\","]);
            assert_eq!(
                clean(&b, &o, &t),
                arr(head, key, &["\"a\",", "\"b\",", "\"c\","]),
                "{key}"
            );
            // No trailing comma: base's last and ours' last get one.
            let (b, o, t) = case(&["\"a\""], &["\"a\",", "\"b\" # why"], &["\"a\",", "\"c\""]);
            assert_eq!(
                clean(&b, &o, &t),
                arr(head, key, &["\"a\",", "\"b\", # why", "\"c\""]),
                "{key}"
            );
            // The same element on both sides, written once.
            let (b, o, t) = case(
                &["\"a\","],
                &["\"a\",", "\"b>=1\","],
                &["\"a\",", "\"b>=1\",", "\"c\","],
            );
            assert_eq!(
                clean(&b, &o, &t),
                arr(head, key, &["\"a\",", "\"b>=1\",", "\"c\","]),
                "{key}"
            );
            // Appended to an empty array.
            let (b, o, t) = case(&[], &["\"b\","], &["'c',"]);
            assert_eq!(
                clean(&b, &o, &t),
                arr(head, key, &["\"b\",", "'c',"]),
                "{key}"
            );
        }
    }

    /// What is not a union of appends stays a conflict: never a false clean
    /// merge.
    #[test]
    fn dependency_array_union_refusals() {
        let arr = |items: &[&str]| {
            let mut s = "[project]\nname = \"p\"\ndependencies = [\n".to_owned();
            for i in items {
                s.push_str(&format!("    {i}\n"));
            }
            s.push_str("]\n");
            s
        };
        let base = arr(&["\"a\","]);
        for (n, (ours, theirs)) in [
            // The same project, different requirements (PEP 503 names).
            (
                arr(&["\"a\",", "\"httpx>=0.27\","]),
                arr(&["\"a\",", "\"HTTPX<1\","]),
            ),
            (
                arr(&["\"a\",", "\"zope.interface\","]),
                arr(&["\"a\",", "\"zope-interface>=6\","]),
            ),
            // A base element changed on one side.
            (arr(&["\"a>=2\",", "\"b\","]), arr(&["\"a\",", "\"c\","])),
            // A base element removed on one side.
            (arr(&["\"b\","]), arr(&["\"a\",", "\"c\","])),
            // Not one string per line.
            (
                arr(&["\"a\",", "\"b\", \"d\","]),
                arr(&["\"a\",", "\"c\","]),
            ),
            (
                arr(&["\"a\",", "{ include-group = \"x\" },"]),
                arr(&["\"a\",", "\"c\","]),
            ),
            // Only a comment on one side.
            (arr(&["\"a\",", "# soon"]), arr(&["\"a\",", "\"c\","])),
            // A side's own list lacks a comma.
            (
                arr(&["\"a\",", "\"b\"", "\"d\","]),
                arr(&["\"a\",", "\"c\","]),
            ),
            (
                arr(&["\"a\",", "\"b\","]),
                arr(&["\"a\",", "\"c\"", "\"d\","]),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                assert!(merge(&base, o, t).is_conflict(), "{n}: {o}\n{t}");
            }
        }
        // Theirs' duplicate next to its own comment: the comment would lose
        // its subject. The other way round ours' comment and element stay.
        let (plain, noted) = (
            arr(&["\"a\",", "\"b\","]),
            arr(&["\"a\",", "# needs b", "\"b\","]),
        );
        assert!(merge(&base, &plain, &noted).is_conflict());
        assert_eq!(clean(&base, &noted, &plain), noted);
        // A closing line changed on one side.
        let ours = arr(&["\"a\",", "\"b\","]).replace("]\n", "]  # deps\n");
        assert!(merge(&base, &ours, &arr(&["\"a\",", "\"c\","])).is_conflict());
        // Base's last element without a comma that only one side adds:
        // the other side's list is broken.
        let b = arr(&["\"a\""]);
        assert!(merge(&b, &arr(&["\"a\",", "\"b\""]), &arr(&["\"a\"", "\"c\""])).is_conflict());
    }

    /// Only dependency arrays and the listed set arrays union: another
    /// array both sides appended to (a root `deps`, `keywords`, pytest's
    /// `addopts`, a root or other table's `select`) stays a conflict, as
    /// does a dependency array under another table.
    #[test]
    fn other_arrays_do_not_union() {
        for (head, key) in [
            ("", "deps"),
            ("", "select"),
            ("[lint]\n", "select"),
            ("[tool.other]\n", "select"),
            ("[tool.ruff]\n", "exclude"),
            ("[tool.ruff.lint.per-file-ignores]\n", "ignore"),
            ("[tool.pytest.ini_options]\n", "addopts"),
            ("[workspace]\n", "exclude"),
            ("[package]\n", "members"),
            ("[project]\n", "authors"),
            ("[tool.foo]\n", "dependencies"),
            ("[project]\n", "keywords"),
            ("[project.optional-dependencies.x]\n", "y"),
        ] {
            let arr = |items: &str| format!("{head}{key} = [\n  \"a\",\n{items}]\n");
            let (b, o, t) = (arr(""), arr("  \"b\",\n"), arr("  \"c\",\n"));
            assert!(merge(&b, &o, &t).is_conflict(), "{key}");
        }
    }

    #[test]
    fn dependency_array_union_crlf() {
        let base = "[project]\r\ndependencies = [\r\n  \"a\"\r\n]\r\n";
        let ours = "[project]\r\ndependencies = [\r\n  \"a\",\r\n  \"b\"\r\n]\r\n";
        let theirs = "[project]\r\ndependencies = [\r\n  \"a\",\r\n  \"c\"\r\n]\r\n";
        assert_eq!(
            clean(base, ours, theirs),
            "[project]\r\ndependencies = [\r\n  \"a\",\r\n  \"b\",\r\n  \"c\"\r\n]\r\n"
        );
    }

    /// Acceptance (yonk-6nv9): appends to order-insensitive string arrays
    /// (Ruff rule-code lists, PEP 621 `classifiers`, Cargo workspace
    /// `members`) union like dependency arrays, where git's line merge
    /// conflicts. Elements compare by their whole text: two classifiers
    /// sharing a first word are both kept, the same code added twice is
    /// written once.
    #[test]
    fn set_array_union_cases() {
        let arr = |head: &str, key: &str, items: &[&str]| {
            let mut s = format!("{head}{key} = [\n");
            for i in items {
                s.push_str(&format!("  {i}\n"));
            }
            s.push_str("]\n");
            s
        };
        for (head, key) in [
            ("[tool.ruff]\n", "select"),
            ("[tool.ruff]\n", "ignore"),
            ("[tool.ruff]\n", "extend-select"),
            ("[tool.ruff]\n", "extend-ignore"),
            ("[tool.ruff]\n", "fixable"),
            ("[tool.ruff]\n", "unfixable"),
            ("[tool.ruff.lint]\n", "select"),
            ("[tool.ruff.lint]\n", "ignore"),
            ("[tool.ruff.lint]\n", "extend-select"),
            ("[tool.ruff.lint]\n", "extend-ignore"),
            ("[tool.ruff.lint]\n", "fixable"),
            ("[tool.ruff.lint]\n", "unfixable"),
            ("[tool.ruff]\n", "lint.select"),
            ("", "tool.ruff.lint.ignore"),
            ("[project]\n", "classifiers"),
            ("[workspace]\n", "members"),
        ] {
            let case = |b: &[&str], o: &[&str], t: &[&str]| {
                (arr(head, key, b), arr(head, key, o), arr(head, key, t))
            };
            let (b, o, t) = case(&["\"E\","], &["\"E\",", "\"F\","], &["\"E\",", "\"W\","]);
            assert!(
                !crate::line::merge_lines(&b, &o, &t, &Default::default()).is_clean(),
                "{key}"
            );
            assert_eq!(
                clean(&b, &o, &t),
                arr(head, key, &["\"E\",", "\"F\",", "\"W\","]),
                "{key}"
            );
            // No trailing comma: base's last and ours' last get one.
            let (b, o, t) = case(&["\"E\""], &["\"E\",", "\"F\" # why"], &["\"E\",", "\"W\""]);
            assert_eq!(
                clean(&b, &o, &t),
                arr(head, key, &["\"E\",", "\"F\", # why", "\"W\""]),
                "{key}"
            );
            // The same element on both sides, written once; elements that
            // only share a prefix or differ in case are both kept.
            let (b, o, t) = case(
                &["\"E\","],
                &["\"E\",", "\"B006\",", "\"Lang :: Py :: 3.12\","],
                &[
                    "\"E\",",
                    "\"B006\",",
                    "\"b006\",",
                    "\"Lang :: Py :: 3.13\",",
                ],
            );
            assert_eq!(
                clean(&b, &o, &t),
                arr(
                    head,
                    key,
                    &[
                        "\"E\",",
                        "\"B006\",",
                        "\"Lang :: Py :: 3.12\",",
                        "\"b006\",",
                        "\"Lang :: Py :: 3.13\","
                    ]
                ),
                "{key}"
            );
            // Appended to an empty array.
            let (b, o, t) = case(&[], &["\"crates/a\","], &["'crates/b',"]);
            assert_eq!(
                clean(&b, &o, &t),
                arr(head, key, &["\"crates/a\",", "'crates/b',"]),
                "{key}"
            );
        }
    }

    /// Set arrays keep the dependency arrays' refusals, and the same string
    /// spelled two ways (other quotes, an escape) stays a conflict rather
    /// than being kept twice.
    #[test]
    fn set_array_union_refusals() {
        let arr = |items: &[&str]| {
            let mut s = "[tool.ruff.lint]\nselect = [\n".to_owned();
            for i in items {
                s.push_str(&format!("    {i}\n"));
            }
            s.push_str("]\n");
            s
        };
        let base = arr(&["\"E\","]);
        for (n, (ours, theirs)) in [
            // One string, two spellings.
            (arr(&["\"E\",", "\"F\","]), arr(&["\"E\",", "'F',"])),
            (arr(&["\"E\",", "\"\\u0046\","]), arr(&["\"E\",", "\"W\","])),
            // A base element changed or removed on one side.
            (arr(&["\"E4\",", "\"F\","]), arr(&["\"E\",", "\"W\","])),
            (arr(&["\"F\","]), arr(&["\"E\",", "\"W\","])),
            // Not one string per line.
            (
                arr(&["\"E\",", "\"F\", \"I\","]),
                arr(&["\"E\",", "\"W\","]),
            ),
            // Only a comment on one side.
            (arr(&["\"E\",", "# soon"]), arr(&["\"E\",", "\"W\","])),
            // A side's own list lacks a comma.
            (
                arr(&["\"E\",", "\"F\"", "\"I\","]),
                arr(&["\"E\",", "\"W\","]),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                assert!(merge(&base, o, t).is_conflict(), "{n}: {o}\n{t}");
            }
        }
    }

    /// End to end through the merge driver: a Cargo workspace both sides
    /// added a member to, and a `pyproject.toml` whose Ruff `select` and
    /// `classifiers` both sides extended.
    #[test]
    fn set_array_union_through_merge_files() {
        let cases = [
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\n    \"crates/core\",\n]\n",
                "[workspace]\nmembers = [\n    \"crates/core\",\n    \"crates/cli\",\n]\n",
                "[workspace]\nmembers = [\n    \"crates/core\",\n    \"crates/bench\",\n]\n",
                "[workspace]\nmembers = [\n    \"crates/core\",\n    \"crates/cli\",\n    \"crates/bench\",\n]\n",
            ),
            (
                "pyproject.toml",
                "[project]\nclassifiers = [\n  \"Typing :: Typed\",\n]\n\n[tool.ruff.lint]\nselect = [\n  \"E\",\n]\n",
                "[project]\nclassifiers = [\n  \"Typing :: Typed\",\n  \"Programming Language :: Python :: 3.12\",\n]\n\n[tool.ruff.lint]\nselect = [\n  \"E\",\n  \"I\",\n]\n",
                "[project]\nclassifiers = [\n  \"Typing :: Typed\",\n  \"Programming Language :: Python :: 3.13\",\n]\n\n[tool.ruff.lint]\nselect = [\n  \"E\",\n  \"UP\",\n]\n",
                "[project]\nclassifiers = [\n  \"Typing :: Typed\",\n  \"Programming Language :: Python :: 3.12\",\n  \"Programming Language :: Python :: 3.13\",\n]\n\n[tool.ruff.lint]\nselect = [\n  \"E\",\n  \"I\",\n  \"UP\",\n]\n",
            ),
        ];
        for (path, base, ours, theirs, expected) in cases {
            assert!(!crate::line::merge_lines(base, ours, theirs, &Default::default()).is_clean());
            let r = crate::merge::merge_files_report(
                std::path::Path::new(path),
                base,
                ours,
                theirs,
                &Default::default(),
            )
            .unwrap();
            assert_eq!(
                r.outcome,
                crate::merge::MergeOutcome::Clean(expected.to_owned()),
                "{path}"
            );
            assert_eq!(r.breaks, 0, "{path}");
        }
    }
}
