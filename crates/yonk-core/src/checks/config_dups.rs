//! A key both sides added to one JSON or YAML mapping or TOML table, and a
//! TOML key one side added that clashes with a `[table]`, an `[[array]]` or a
//! dotted key the other side added (beads yonk-1lp83.43, yonk-1lp83.157,
//! yonk-1lp83.246 and yonk-1lp83.299).
//!
//! Two pull requests that add the same key at different places of a mapping
//! merge without a conflict in git, and the file then holds the key twice.
//! Most JSON and YAML parsers silently drop one of the values, GitHub Actions
//! rejects the workflow, and TOML parsers reject the whole file. GitHub's
//! merge button uses git's merge, so the check looks for it whatever the merge
//! driver does.
//!
//! The rule: a key the merged file has more than once in one mapping, at a
//! path (`root.n`; list items and documents don't count in it) where none of
//! base, ours and theirs repeats a key, is one
//! [`FindingKind::DuplicateDefinition`] with the path as the symbol. Equal
//! values count too, since strict parsers reject those as well. Only `.json`,
//! `.jsonc`, `.yaml`, `.yml` and `.toml` files are looked at, by path before
//! any text is read, and only when the merged text is none of the input
//! versions.
//!
//! In TOML each `[table]` header and each `[[array]]` entry starts a table of
//! its own. A dotted key counts as a whole: `a.b` and `a.c` extend one table,
//! `a.b` twice is a repeat. A `[table]` header written twice is a repeat too
//! (one finding, not one for each key under it), unless the table is inside
//! an array of tables, whose entries may each have it.
//!
//! A TOML key also clashes with a `[table]` header that names the key itself
//! or a table its dotted parts define: under `[tool]`, both `lint = 1` and
//! `lint.c = 2` clash with `[tool.lint]`, in either order. That is one finding
//! for each such header, with the header's path as the symbol, when none of
//! the inputs has a clash or a repeat at that path. An `[[array]]` header
//! counts like a `[table]` one, by its first entry: `lint = 1` and `lint.c = 2`
//! clash with `[[tool.lint]]` too.
//!
//! Last, a TOML key clashes with a dotted key of the same table, or of the
//! same `[[x]]` entry, that goes through it: `a = 1` with `a.b = 2`, in either
//! order. That is one finding for each such short key, with its path as the
//! symbol, under the same condition. Two tables are never compared.
//!
//! The formats are read by small scanners that give up on a whole file rather
//! than guess: a version with conflict markers, invalid JSON, or YAML with tab
//! indentation, `? ` keys, directives, `...`, template lines or a quoted
//! scalar over several lines yields no findings, and neither does one that
//! has more than [`MAX_REPEATS`] repeated keys and clashes. The same goes for TOML with an
//! unclosed string or bracket, an escape in a quoted key, a template tag in a
//! comment, or a line that is no key, value or header. JSON may have comments
//! and trailing commas. Not reported: YAML merge keys (`<<`), npm's comment
//! key `//`, and keys repeated inside a YAML flow collection (`{a: 1, a: 2}`),
//! which is skipped.
//!
//! Still missed in TOML: keys repeated inside an inline table, a key that
//! clashes with only a deeper header (`a = 1` with `[a.b]` or `[[a.b]]`),
//! `[a]` with `[[a]]`, and, for headers below an `[[x]]`, any clash and
//! `[x.y]` twice.

use super::{has_extension, FileVersions, Finding, FindingKind, MAX_FILE_BYTES};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Deepest JSON nesting, and most parts of a dotted TOML key, read; a deeper
/// file is not checked.
const MAX_DEPTH: usize = 128;

/// Most repeated keys, and TOML keys that clash with a table, an array of
/// tables or a dotted key, read in one version; a file with more is not
/// checked.
/// Each one holds a copy of its whole path, so without a cap a file with a
/// huge parent key could use up the memory.
const MAX_REPEATS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Json,
    Yaml,
    Toml,
}

/// The format of the file at `path`; `None` when this check has no use for it.
fn format_of(path: &str) -> Option<Format> {
    if has_extension(path, &["json", "jsonc"]) {
        Some(Format::Json)
    } else if has_extension(path, &["yaml", "yml"]) {
        Some(Format::Yaml)
    } else if has_extension(path, &["toml"]) {
        Some(Format::Toml)
    } else {
        None
    }
}

/// Report each key that only the merged version of a file repeats.
pub(super) fn repeated_keys(files: &[FileVersions], out: &mut Vec<Finding>) {
    for f in files {
        if let Some(format) = format_of(f.path) {
            check_file(f, format, out);
        }
    }
}

fn check_file(f: &FileVersions, format: Format, out: &mut Vec<Finding>) {
    let inputs = [f.base, f.ours, f.theirs];
    if f.merged.is_empty()
        || inputs.contains(&f.merged)
        || f.merged.len() > MAX_FILE_BYTES
        || inputs.iter().any(|s| s.len() > MAX_FILE_BYTES)
    {
        return;
    }
    let Some(merged) = scan(format, f.merged).filter(|r| !r.is_empty()) else {
        return;
    };
    let mut before: HashSet<String> = HashSet::new();
    for text in inputs {
        let Some(repeats) = scan(format, text) else {
            return;
        };
        before.extend(repeats.into_iter().map(|r| r.path));
    }
    let (container, effect) = match format {
        Format::Json | Format::Yaml => ("mapping", "most parsers keep only one value"),
        Format::Toml => ("table", "TOML parsers reject the file"),
    };
    for r in merged.iter().filter(|r| !before.contains(&r.path)) {
        let symbol = printable(&r.path);
        let message = match (&r.clash, &r.lines[..]) {
            (Some(Clash::Table(key)), [key_line, table_line]) => format!(
                "the merged file has the key `{}` (line {key_line}) and the table `[{symbol}]` \
                 (line {table_line}); {effect}",
                printable(key),
            ),
            (Some(Clash::Array(key)), [key_line, array_line]) => format!(
                "the merged file has the key `{}` (line {key_line}) and the array of tables \
                 `[[{symbol}]]` (line {array_line}); {effect}",
                printable(key),
            ),
            (Some(Clash::Dotted(key)), [short_line, dotted_line]) => format!(
                "the merged file has the key `{symbol}` (line {short_line}) and the key `{}` \
                 (line {dotted_line}); {effect}",
                printable(key),
            ),
            _ => format!(
                "the merged file has the key `{symbol}` {} times in one {container} (lines {}); \
                 {effect}",
                r.lines.len(),
                list(&r.lines),
            ),
        };
        out.push(Finding {
            path: Some(f.path.to_owned()),
            kind: FindingKind::DuplicateDefinition,
            message,
            symbol,
            side: None,
        });
    }
}

/// `path` with its keys joined by `.`. A decoded key may hold a newline or an
/// escape sequence, which must not reach a terminal or a CI log.
fn printable(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            '\0' => out.push('.'),
            c if c.is_control() => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out
}

/// `2 and 7`, `2, 7 and 9`.
fn list(lines: &[usize]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str(if i + 1 == lines.len() { " and " } else { ", " });
        }
        out.push_str(&line.to_string());
    }
    out
}

/// A key that one mapping (or TOML table) has more than once, or a TOML
/// `[table]`, `[[array]]` or key that another key clashes with.
#[derive(Debug, PartialEq, Eq)]
struct Repeat {
    /// The keys down to it, joined by NULs.
    path: String,
    /// The line of every copy, from 1; for a clash, the key's line and the
    /// header's, or the short key's and the dotted key's.
    lines: Vec<usize>,
    /// `None` for a repeat.
    clash: Option<Clash>,
}

/// What clashes at the path of a [`Repeat`], with the whole path of the key
/// that isn't at that path itself, joined by NULs.
#[derive(Debug, PartialEq, Eq)]
enum Clash {
    /// This key, with the `[table]` at the path.
    Table(String),
    /// This key, with the `[[array]]` at the path.
    Array(String),
    /// This dotted key, with the shorter key at the path.
    Dotted(String),
}

/// The keys of one mapping: the line of the first copy and, once there is a
/// second, the index of its [`Repeat`].
#[derive(Default)]
struct Keys<'a>(HashMap<Cow<'a, str>, (usize, Option<usize>)>);

impl<'a> Keys<'a> {
    /// Add `key`, on `line`; `parents` are the keys the mapping is under.
    /// `None` when that makes more than [`MAX_REPEATS`] repeated keys.
    fn add<'p>(
        &mut self,
        key: Cow<'a, str>,
        line: usize,
        parents: impl Iterator<Item = &'p str>,
        repeats: &mut Vec<Repeat>,
    ) -> Option<()> {
        let Some((first, repeat)) = self.0.get_mut(&key) else {
            self.0.insert(key, (line, None));
            return Some(());
        };
        if let Some(r) = repeat.and_then(|i| repeats.get_mut(i)) {
            r.lines.push(line);
            return Some(());
        }
        if repeats.len() >= MAX_REPEATS {
            return None;
        }
        let mut path = String::new();
        for parent in parents {
            path.push_str(parent);
            path.push('\0');
        }
        path.push_str(&key);
        *repeat = Some(repeats.len());
        repeats.push(Repeat {
            path,
            lines: vec![*first, line],
            clash: None,
        });
        Some(())
    }
}

/// The keys `text` repeats; `None` when it can't be read.
fn scan(format: Format, text: &str) -> Option<Vec<Repeat>> {
    // First: the YAML scanner would take `<<<<<<< a: b` for a key.
    if text
        .lines()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
    {
        return None;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match format {
        Format::Json => scan_json(text),
        Format::Yaml => scan_yaml(text),
        Format::Toml => scan_toml(text),
    }
}

// ---------------------------------------------------------------------------
// JSON

fn scan_json(text: &str) -> Option<Vec<Repeat>> {
    let mut p = Json {
        s: text,
        b: text.as_bytes(),
        i: 0,
        line: 1,
        counted: 0,
        path: Vec::new(),
        repeats: Vec::new(),
    };
    p.trivia()?;
    if p.i < p.b.len() {
        p.value(0)?;
        p.trivia()?;
    }
    (p.i == p.b.len()).then_some(p.repeats)
}

struct Json<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
    /// The line of byte `counted`.
    line: usize,
    counted: usize,
    /// The keys the value at the cursor is under.
    path: Vec<Cow<'a, str>>,
    repeats: Vec<Repeat>,
}

impl<'a> Json<'a> {
    /// Skip whitespace and comments; `None` on an unterminated comment.
    fn trivia(&mut self) -> Option<()> {
        loop {
            match self.b.get(self.i) {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.i += 1,
                Some(b'/') => {
                    let rest = self.s.get(self.i + 2..)?;
                    match self.b.get(self.i + 1)? {
                        b'/' => self.i += 2 + rest.find('\n').unwrap_or(rest.len()),
                        b'*' => self.i += 2 + rest.find("*/")? + 2,
                        _ => return None,
                    }
                }
                _ => return Some(()),
            }
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.b.get(self.i) == Some(&c);
        self.i += usize::from(found);
        found
    }

    /// The line of the cursor, which only moves forward between calls.
    fn line(&mut self) -> usize {
        let passed = self.b.get(self.counted..self.i).unwrap_or_default();
        self.line += passed.iter().filter(|c| **c == b'\n').count();
        self.counted = self.i;
        self.line
    }

    /// Read the value at the cursor (no leading trivia).
    fn value(&mut self, depth: usize) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut keys = Keys::default();
                self.items(b'}', |p| {
                    let line = p.line();
                    let key = p.key()?;
                    p.trivia()?;
                    if !p.eat(b':') {
                        return None;
                    }
                    p.trivia()?;
                    if key != "//" {
                        let parents = p.path.iter().map(|k| &**k);
                        keys.add(key.clone(), line, parents, &mut p.repeats)?;
                    }
                    p.path.push(key);
                    p.value(depth + 1)?;
                    p.path.pop();
                    Some(())
                })
            }
            b'[' => {
                self.i += 1;
                self.items(b']', |p| p.value(depth + 1))
            }
            b'"' => self.string().map(|_| ()),
            _ => self.literal(),
        }
    }

    /// Comma-separated items up to `close`, each read by `item`.
    fn items(&mut self, close: u8, mut item: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        loop {
            self.trivia()?;
            if self.eat(close) {
                return Some(());
            }
            item(self)?;
            self.trivia()?;
            if !self.eat(b',') {
                return self.eat(close).then_some(());
            }
        }
    }

    fn key(&mut self) -> Option<Cow<'a, str>> {
        let token = self.string()?;
        if token.contains('\\') {
            return serde_json::from_str(token).ok().map(Cow::Owned);
        }
        token.get(1..token.len() - 1).map(Cow::Borrowed)
    }

    /// A string token, quotes included.
    fn string(&mut self) -> Option<&'a str> {
        let start = self.i;
        if !self.eat(b'"') {
            return None;
        }
        loop {
            match *self.b.get(self.i)? {
                b'"' => {
                    self.i += 1;
                    return self.s.get(start..self.i);
                }
                b'\\' => self.i += 2,
                c if c < 0x20 => return None,
                _ => self.i += 1,
            }
        }
    }

    /// A number, `true`, `false` or `null`.
    fn literal(&mut self) -> Option<()> {
        let rest = self.s.get(self.i..)?;
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.')))
            .unwrap_or(rest.len());
        let token = rest.get(..end)?;
        self.i += end;
        (matches!(token, "true" | "false" | "null") || is_number(token)).then_some(())
    }
}

/// Whether `token` looks like a decimal number.
fn is_number(token: &str) -> bool {
    let t = token.strip_prefix('-').unwrap_or(token);
    t.starts_with(|c: char| c.is_ascii_digit())
        && t.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-'))
}

// ---------------------------------------------------------------------------
// YAML

/// A block mapping open at some line.
struct Frame<'a> {
    indent: usize,
    /// The key read last: what a deeper mapping is the value of.
    last_key: Cow<'a, str>,
    keys: Keys<'a>,
}

fn scan_yaml(text: &str) -> Option<Vec<Repeat>> {
    let mut repeats = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    // Lines indented deeper than this are the text of a block scalar.
    let mut block: Option<usize> = None;
    // Open brackets of a flow collection that spans lines.
    let mut flow = 0;
    for (i, l) in text.lines().enumerate() {
        let l = l.trim_end();
        let mut s = l.trim_start_matches(' ');
        if let Some(limit) = block {
            if s.is_empty() || l.len() - s.len() > limit {
                continue;
            }
            block = None;
        }
        if flow > 0 {
            flow = flow_depth(l, flow)?;
            continue;
        }
        if is_trivia(l) {
            continue;
        }
        if let Some(rest) = l.strip_prefix("---") {
            if rest.is_empty() || rest.starts_with([' ', '\t']) {
                if !is_trivia(rest) {
                    return None;
                }
                stack.clear();
                continue;
            }
        }
        if l.starts_with("...") || l.starts_with('%') {
            return None;
        }
        // Each list item is a value of its own: close the mappings inside
        // the item before it.
        let mut dash = None;
        while let Some(rest) = s.strip_prefix('-') {
            if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
                break;
            }
            let col = l.len() - s.len();
            if dash.is_none() {
                close(&mut stack, col);
            }
            dash = Some(col);
            s = rest.trim_start_matches(' ');
        }
        if s.starts_with('\t')
            || s == "?"
            || s.starts_with("? ")
            || ["{{", "{%", "<%"].iter().any(|t| s.starts_with(t))
        {
            return None;
        }
        if is_trivia(s) {
            continue;
        }
        let col = l.len() - s.len();
        close(&mut stack, col);
        let (key, value) = split_key(without_properties(s))?;
        let is_key = key.is_some();
        if let Some(key) = key {
            if !stack.last().is_some_and(|f| f.indent == col) {
                stack.push(Frame {
                    indent: col,
                    last_key: Cow::Borrowed(""),
                    keys: Keys::default(),
                });
            }
            let (f, outer) = stack.split_last_mut()?;
            if key != "<<" {
                let parents = outer.iter().map(|f| &*f.last_key);
                f.keys.add(key.clone(), i + 1, parents, &mut repeats)?;
            }
            f.last_key = key;
        }
        let v = without_properties(value);
        if v.starts_with(['[', '{']) {
            flow = flow_depth(v, 0)?;
        } else if v.starts_with(['|', '>']) {
            // The text of `- |` may start in the column of the `|`.
            block = Some(if is_key { col } else { dash? });
        } else if v.starts_with(['"', '\'']) && !is_trivia(quoted(v)?.1) {
            return None;
        }
    }
    (flow == 0).then_some(repeats)
}

/// Whether `s` is blank or a comment.
fn is_trivia(s: &str) -> bool {
    let s = s.trim_start();
    s.is_empty() || s.starts_with('#')
}

/// Drop the mappings indented deeper than `col`: a line there ends them.
fn close(stack: &mut Vec<Frame>, col: usize) {
    while stack.last().is_some_and(|f| f.indent > col) {
        stack.pop();
    }
}

/// `s` after its anchor and tag (`&a !t value`).
fn without_properties(s: &str) -> &str {
    let mut s = s.trim_start();
    while s.starts_with(['&', '!']) {
        s = s
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest.trim_start());
    }
    s
}

/// The key `s` starts with, if it does, and the value after it (else all of
/// `s`). `None` when a quote does not close.
fn split_key(s: &str) -> Option<(Option<Cow<'_, str>>, &str)> {
    let none = Some((None, s));
    if s.starts_with(['"', '\'']) {
        let (key, rest) = quoted(s)?;
        return match rest.trim_start().strip_prefix(':') {
            Some(v) if v.is_empty() || v.starts_with([' ', '\t']) => Some((Some(key), v)),
            _ => none,
        };
    }
    if s.starts_with(['[', '{', '|', '>']) {
        return none;
    }
    let mut prev = b' ';
    let mut bytes = s.bytes().enumerate().peekable();
    while let Some((i, c)) = bytes.next() {
        let spaced = |c: u8| matches!(c, b' ' | b'\t');
        if c == b'#' && spaced(prev) {
            return none;
        }
        if c == b':' && bytes.peek().map_or(true, |(_, next)| spaced(*next)) {
            let key = s.get(..i)?.trim_end();
            if key.is_empty() {
                return none;
            }
            return Some((Some(Cow::Borrowed(key)), s.get(i + 1..)?));
        }
        prev = c;
    }
    none
}

/// The text of the quoted scalar `s` starts with, and what follows it. `None`
/// when it does not close on the line. Text that would be no string without
/// the quotes keeps them: `"1"` and `1` are two keys.
fn quoted(s: &str) -> Option<(Cow<'_, str>, &str)> {
    let q = *s.as_bytes().first()?;
    let mut escaped = false;
    let mut bytes = s.bytes().enumerate().skip(1).peekable();
    let end = loop {
        let (i, c) = bytes.next()?;
        let doubled = q == b'\'' && c == q && bytes.peek().is_some_and(|(_, next)| *next == q);
        if doubled || (q == b'"' && c == b'\\') {
            escaped = true;
            bytes.next()?;
        } else if c == q {
            break i;
        }
    };
    let (token, inner) = (s.get(..=end)?, s.get(1..end)?);
    let text = if !escaped {
        let other = matches!(inner, "" | "~")
            || ["null", "true", "false"]
                .iter()
                .any(|w| inner.eq_ignore_ascii_case(w))
            || is_number(inner);
        Cow::Borrowed(if other { token } else { inner })
    } else if q == b'\'' {
        Cow::Owned(inner.replace("''", "'"))
    } else {
        // YAML has escapes JSON lacks; such a key stays as it is written.
        serde_json::from_str(token).map_or(Cow::Borrowed(token), Cow::Owned)
    };
    Some((text, s.get(end + 1..)?))
}

/// The brackets still open after `l`, a line of a flow collection that
/// starts with `depth` open. `None` when a quote does not close on the line.
fn flow_depth(l: &str, mut depth: usize) -> Option<usize> {
    let mut bytes = l.bytes();
    let mut prev = b' ';
    while let Some(c) = bytes.next() {
        match c {
            b'"' | b'\'' => loop {
                match bytes.next()? {
                    b'\\' if c == b'"' => {
                        bytes.next()?;
                    }
                    q if q == c => break,
                    _ => {}
                }
            },
            b'#' if prev.is_ascii_whitespace() => break,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        prev = c;
    }
    Some(depth)
}

// ---------------------------------------------------------------------------
// TOML

fn scan_toml(text: &str) -> Option<Vec<Repeat>> {
    let mut p = Toml { s: text, i: 0 };
    let mut repeats = Vec::new();
    // The table the cursor is in: its header, if it has one, and its keys.
    let mut header: Option<Cow<str>> = None;
    let mut keys = Keys::default();
    // The tables before it that have keys.
    let mut sections: Vec<(Option<Cow<str>>, Keys)> = Vec::new();
    // Every `[table]` header and the first of each `[[array]]`, and the paths
    // of the arrays.
    let mut tables: Vec<Header> = Vec::new();
    let mut arrays: HashSet<Cow<str>> = HashSet::new();
    let (mut line, mut counted) = (1, 0);
    loop {
        p.gap()?;
        let passed = text.get(counted..p.i)?;
        line += passed.bytes().filter(|c| *c == b'\n').count();
        counted = p.i;
        if p.i == text.len() {
            break;
        }
        if p.eat("[") {
            let array = p.eat("[");
            let path = p.key_path()?;
            if !p.eat(if array { "]]" } else { "]" }) {
                return None;
            }
            if !array || arrays.insert(path.clone()) {
                tables.push(Header {
                    path: path.clone(),
                    line,
                    array,
                });
            }
            let ended = (header.replace(path), std::mem::take(&mut keys));
            if !ended.1 .0.is_empty() {
                sections.push(ended);
            }
        } else {
            let key = p.key_path()?;
            if !p.eat("=") {
                return None;
            }
            p.value()?;
            keys.add(key, line, header.as_deref().into_iter(), &mut repeats)?;
        }
        p.end_of_line()?;
    }
    if !keys.0.is_empty() {
        sections.push((header, keys));
    }
    // A header inside an array of tables may stand once in each entry.
    tables.retain(|Header { path, array, .. }| {
        (*array || !arrays.contains(path))
            && !path
                .match_indices('\0')
                .any(|(end, _)| path.get(..end).is_some_and(|p| arrays.contains(p)))
    });
    let mut headers = Keys::default();
    for table in tables.iter().filter(|t| !t.array) {
        let path = Cow::Borrowed(&*table.path);
        headers.add(path, table.line, std::iter::empty(), &mut repeats)?;
    }
    table_clashes(&tables, &sections, &mut repeats)?;
    dotted_clashes(&sections, &mut repeats)?;
    Some(repeats)
}

/// A `[table]` or `[[array]]` header.
struct Header<'a> {
    /// Its parts, joined by NULs.
    path: Cow<'a, str>,
    line: usize,
    array: bool,
}

/// The whole path of `key` in the table of `header`, joined by NULs.
fn whole_path(header: Option<&str>, key: &str) -> String {
    header.map_or_else(|| key.to_owned(), |h| format!("{h}\0{key}"))
}

/// Add each of `tables` that a key of `sections` clashes with: its header is
/// the key's table plus the first parts of the key, or all of them. A longer
/// header is no match, since `a.b = 1` and `[a.c]` may stand together. `None`
/// when that makes more than [`MAX_REPEATS`] repeats.
fn table_clashes(
    tables: &[Header],
    sections: &[(Option<Cow<str>>, Keys)],
    repeats: &mut Vec<Repeat>,
) -> Option<()> {
    if tables.is_empty() || sections.is_empty() {
        return Some(());
    }
    // A table above each header (`None` is the root, as `[""]` is a header
    // too), then the rest of the header's path, then its index in `tables`.
    let mut below: HashMap<Option<&str>, HashMap<&str, usize>> = HashMap::new();
    for (index, Header { path, .. }) in tables.iter().enumerate() {
        below.entry(None).or_default().entry(path).or_insert(index);
        for (nul, _) in path.match_indices('\0') {
            let (parent, rest) = (path.get(..nul)?, path.get(nul + 1..)?);
            let rests = below.entry(Some(parent)).or_default();
            rests.entry(rest).or_insert(index);
        }
    }
    // The first key that clashes with each table. The whole path is built
    // only for these: one for every key could use up the memory.
    let mut clashes: BTreeMap<usize, (usize, Option<&str>, &str)> = BTreeMap::new();
    for (header, keys) in sections {
        let header = header.as_deref();
        let Some(rests) = below.get(&header) else {
            continue;
        };
        for (key, (line, _)) in &keys.0 {
            let ends = key.match_indices('\0').map(|(nul, _)| nul);
            let table = ends
                .chain([key.len()])
                .find_map(|end| rests.get(key.get(..end)?));
            if let Some(table) = table {
                let clash = (*line, header, &**key);
                let first = clashes.entry(*table).or_insert(clash);
                *first = clash.min(*first);
            }
        }
    }
    for (table, (key_line, header, key)) in clashes {
        if repeats.len() >= MAX_REPEATS {
            return None;
        }
        let table = tables.get(table)?;
        let key = whole_path(header, key);
        repeats.push(Repeat {
            path: table.path.to_string(),
            lines: vec![key_line, table.line],
            clash: Some(if table.array {
                Clash::Array(key)
            } else {
                Clash::Table(key)
            }),
        });
    }
    Some(())
}

/// Add each key that a dotted key of the same section goes through: `a = 1`
/// with `a.b = 2`. Sections are not compared with each other, since two
/// `[[x]]` entries may hold the same words. `None` when that makes more than
/// [`MAX_REPEATS`] repeats.
fn dotted_clashes(sections: &[(Option<Cow<str>>, Keys)], repeats: &mut Vec<Repeat>) -> Option<()> {
    for (header, keys) in sections {
        // By the line of the short key: the first dotted key's line, the short
        // key and the dotted key.
        let mut clashes: BTreeMap<usize, (usize, &str, &str)> = BTreeMap::new();
        for (key, (line, _)) in &keys.0 {
            let short = key
                .match_indices('\0')
                .find_map(|(nul, _)| keys.0.get_key_value(key.get(..nul)?));
            if let Some((short, (short_line, _))) = short {
                let clash = (*line, &**short, &**key);
                let first = clashes.entry(*short_line).or_insert(clash);
                *first = clash.min(*first);
            }
        }
        for (short_line, (dotted_line, short, dotted)) in clashes {
            if repeats.len() >= MAX_REPEATS {
                return None;
            }
            let header = header.as_deref();
            repeats.push(Repeat {
                path: whole_path(header, short),
                lines: vec![short_line, dotted_line],
                clash: Some(Clash::Dotted(whole_path(header, dotted))),
            });
        }
    }
    Some(())
}

/// A cursor over TOML text. Its methods return `None` for text they can't
/// follow, which gives up on the file.
struct Toml<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Toml<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.as_bytes().get(self.i).copied()
    }

    fn rest(&self) -> Option<&'a str> {
        self.s.get(self.i..)
    }

    fn eat(&mut self, token: &str) -> bool {
        let found = self.rest().is_some_and(|r| r.starts_with(token));
        if found {
            self.i += token.len();
        }
        found
    }

    fn blanks(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.i += 1;
        }
    }

    /// Skip blanks, newlines and comments.
    fn gap(&mut self) -> Option<()> {
        loop {
            self.blanks();
            match self.peek() {
                Some(b'\n') => self.i += 1,
                Some(b'\r') => self.newline()?,
                Some(b'#') => self.comment()?,
                _ => return Some(()),
            }
        }
    }

    fn newline(&mut self) -> Option<()> {
        (self.eat("\n") || self.eat("\r\n")).then_some(())
    }

    /// Skip a comment up to its newline. `None` for a template tag in it: the
    /// keys around it may be the branches of a condition.
    fn comment(&mut self) -> Option<()> {
        let rest = self.rest()?;
        let text = rest.split('\n').next()?;
        let text = text.strip_suffix('\r').unwrap_or(text);
        if text.contains('\r') || ["{%", "{{", "<%"].iter().any(|t| text.contains(t)) {
            return None;
        }
        self.i += text.len();
        Some(())
    }

    /// Skip what may follow a header or a value on its line.
    fn end_of_line(&mut self) -> Option<()> {
        self.blanks();
        if self.peek() == Some(b'#') {
            self.comment()?;
        }
        if self.i == self.s.len() {
            return Some(());
        }
        self.newline()
    }

    /// Read a dotted key with the blanks around it; NULs join its parts.
    fn key_path(&mut self) -> Option<Cow<'a, str>> {
        self.blanks();
        let mut path = Cow::Borrowed(self.key_part()?);
        self.blanks();
        let mut parts = 1;
        while self.eat(".") {
            parts += 1;
            if parts > MAX_DEPTH {
                return None;
            }
            self.blanks();
            let part = self.key_part()?;
            self.blanks();
            let path = path.to_mut();
            path.push('\0');
            path.push_str(part);
        }
        Some(path)
    }

    fn key_part(&mut self) -> Option<&'a str> {
        let rest = self.rest()?;
        let quote = match self.peek()? {
            b'"' => '"',
            b'\'' => '\'',
            _ => {
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
                    .unwrap_or(rest.len());
                self.i += end;
                return rest.get(..end).filter(|key| !key.is_empty());
            }
        };
        let key = rest.get(1..)?.split_once(quote)?.0;
        // An escape may spell a key that is also written without one.
        if key.contains(char::is_control) || (quote == '"' && key.contains('\\')) {
            return None;
        }
        self.i += key.len() + 2;
        Some(key)
    }

    /// Skip a value, up to the blanks, comment or newline after it.
    fn value(&mut self) -> Option<()> {
        self.blanks();
        let start = self.i;
        // The closing brackets still to come.
        let mut open: Vec<u8> = Vec::new();
        loop {
            match self.peek() {
                None | Some(b'\n' | b'\r' | b'#') if open.is_empty() => {
                    return (self.i > start).then_some(());
                }
                None => return None,
                Some(b'\n' | b'\r' | b'#') => self.gap()?,
                Some(b'"' | b'\'') => self.string()?,
                Some(c) => {
                    match c {
                        b'[' => open.push(b']'),
                        b'{' => open.push(b'}'),
                        b']' | b'}' if open.pop() == Some(c) => {}
                        b'=' if open.last() == Some(&b'}') => {}
                        b' ' | b'\t' | b',' | b'+' | b'-' | b'.' | b':' | b'_' => {}
                        c if c.is_ascii_alphanumeric() => {}
                        _ => return None,
                    }
                    self.i += 1;
                }
            }
        }
    }

    /// Skip the string at the cursor, of any of the four kinds.
    fn string(&mut self) -> Option<()> {
        let (quote, triple) = match self.peek()? {
            b'"' => (b'"', "\"\"\""),
            _ => (b'\'', "'''"),
        };
        let multi_line = self.eat(triple);
        if !multi_line {
            self.i += 1;
        }
        loop {
            let c = self.peek()?;
            if c == quote {
                if !multi_line {
                    self.i += 1;
                    return Some(());
                }
                if self.eat(triple) {
                    // Up to two quotes may stand right before the closing ones.
                    for _ in 0..2 {
                        self.i += usize::from(self.peek() == Some(quote));
                    }
                    return Some(());
                }
            } else if c == b'\\' && quote == b'"' {
                // The character after it is no quote; a newline still ends
                // a single-line string.
                self.i += 1;
                if self.peek()? == b'\n' && !multi_line {
                    return None;
                }
            } else if c == b'\n' && !multi_line {
                return None;
            }
            self.i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_json_yaml_and_toml_files_are_read() {
        for path in ["a.json", "x/tsconfig.JSON", "a.jsonc"] {
            assert_eq!(format_of(path), Some(Format::Json), "{path}");
        }
        for path in ["a.yaml", ".github/workflows/x.yml"] {
            assert_eq!(format_of(path), Some(Format::Yaml), "{path}");
        }
        for path in ["a.toml", "x/Cargo.TOML"] {
            assert_eq!(format_of(path), Some(Format::Toml), "{path}");
        }
        for path in [
            "a.txt",
            "a.rs",
            "json",
            "yaml/a",
            "a.json.md",
            "toml",
            "Cargo.lock",
            "",
        ] {
            assert_eq!(format_of(path), None, "{path}");
        }
    }

    fn found(format: Format, text: &str) -> Option<Vec<(String, Vec<usize>)>> {
        let repeats = scan(format, text)?;
        Some(
            repeats
                .into_iter()
                .map(|r| (printable(&r.path), r.lines))
                .collect(),
        )
    }

    #[test]
    fn repeats_and_their_lines() {
        use Format::{Json, Toml, Yaml};
        type Case<'a> = (Format, &'a str, &'a [(&'a str, &'a [usize])]);
        let cases: &[Case] = &[
            (Json, "", &[]),
            (Json, " \n", &[]),
            (Json, "[1, {\"a\": 1}, {\"a\": 1}]", &[]),
            (
                Json,
                "{\"a\":1,\n\"a\":2,\n\n\"a\":3}",
                &[("a", &[1, 2, 4])],
            ),
            (Json, "\u{feff}{\"a\":1,\"\\u0061\":2}", &[("a", &[1, 1])]),
            (Json, "{\"a\\n\":1,\"a\\n\":2}", &[("a\\n", &[1, 1])]),
            (
                Json,
                "{\"r\":[/*\n*/{\"n\":{},//\n\"n\":[],},],}",
                &[("r.n", &[2, 3])],
            ),
            (Yaml, "", &[]),
            (Yaml, "\n# a\n", &[]),
            (Yaml, "\u{feff}a: 1\na: 2\na: 3\n", &[("a", &[1, 2, 3])]),
            (Yaml, "a : 1\n&x a: 2\n", &[("a", &[1, 2])]),
            (Yaml, "'it''s': 1\n\"it's\": 2\n", &[("it's", &[1, 2])]),
            (Yaml, "1: a\n\"1\": b\n", &[]),
            (Yaml, "True: a\n\"True\": b\n", &[]),
            (Yaml, "\"a: b\": |\n  x: 1\n  x: 1\n", &[]),
            (Yaml, "a: !t &b >-\n  x: 1\n  x: 1\n", &[]),
            (Yaml, "- - a: 1\n    a: 2\n  - a: 3\n", &[("a", &[1, 2])]),
            (Yaml, "s:\n- a: 1\n- a: 1\ns: 1\n", &[("s", &[1, 4])]),
            (Yaml, "a: {\n b: 1,\n b: 1 }\nc: 1\n", &[]),
            (Yaml, "a: http://x:y #b: c\nb:c\nb:c\n", &[]),
            (Toml, "", &[]),
            (Toml, "\n# a\n", &[]),
            (
                Toml,
                "\u{feff}a = 1\n\"a\" = 2\n\n'a' = 3",
                &[("a", &[1, 2, 4])],
            ),
            (Toml, "a = 1\r\n\r\na = 2\r\n", &[("a", &[1, 3])]),
            (
                Toml,
                "[ t . u ] # x\na . b = 1\na.\"b\"=2\n",
                &[("t.u.a.b", &[2, 3])],
            ),
            (Toml, "\"a.b\" = 1\na.b = 2\na.c = 3\n", &[]),
            (Toml, "'a\\b' = 1\n'a\\b' = 2\n", &[("a\\b", &[1, 2])]),
            (
                Toml,
                "a = [ # ]\n 1,\r\n [\"]\"], {x = 1, x = 2},\n]\na = 1\n",
                &[("a", &[1, 5])],
            ),
            (
                Toml,
                "a = \"\"\"\nb = 1\n\\\"\"\"\nb = 1\"\"\"\"\" # x\na = 1\n",
                &[("a", &[1, 5])],
            ),
            (
                Toml,
                "a = '''\nb = 1\nb = 1\\'''\na = ''''''\n",
                &[("a", &[1, 4])],
            ),
            (
                Toml,
                "a = \"# [ \\\" é\"\nb = '{ \\'\na = 1979-05-27 07:32:00Z\n",
                &[("a", &[1, 3])],
            ),
            (
                Toml,
                "[t]\na = 1\n[u]\na = 1\n[t]\na = 2\n",
                &[("t", &[1, 5])],
            ),
            (Toml, "[t]\na = 1\n[t.u]\na = 1\n", &[]),
            (Toml, "[[x]]\n[x.y]\na = 1\n[[x]]\n[x.y]\na = 1\n", &[]),
            (Toml, "[x]\n[[x]]\n[x]\n", &[]),
            (Toml, "[t]\na = 1\n[t.a]\n", &[("t.a", &[2, 3])]),
            (Toml, "[t.a]\n[t]\na.b = 1\n", &[("t.a", &[3, 1])]),
            (Toml, "a.b.c = 1\n[a.b]\n", &[("a.b", &[1, 2])]),
            // The shortest header, and the first key.
            (
                Toml,
                "a.b.c = 1\na.b.d = 1\n[a.b]\n[a]\n",
                &[("a", &[1, 4])],
            ),
            (
                Toml,
                "[t]\nb = 1\na = 1\n[t.a]\n[t.b]\n",
                &[("t.a", &[3, 4]), ("t.b", &[2, 5])],
            ),
            (Toml, "[\"\"]\na = 1\n[a]\n", &[]),
            (Toml, "[\"\"]\na = 1\n[\"\".a]\n", &[(".a", &[2, 3])]),
            (Toml, "[t]\na.b = 1\n[t.a.c]\n", &[]),
            (Toml, "[[x]]\ny = 1\n[[x]]\n[x.y]\n", &[]),
            // A dotted key: the first one, and the shortest key.
            (Toml, "a = 1\na.b = 2\na.c = 3\n", &[("a", &[1, 2])]),
            (Toml, "a.b = 1\na = 2\n", &[("a", &[2, 1])]),
            (Toml, "a.b.c = 1\na.b = 1\n", &[("a.b", &[2, 1])]),
            (Toml, "a.b.c = 1\na.b = 1\na = 1\n", &[("a", &[3, 1])]),
            (Toml, "[[x]]\na = 1\na.b = 2\n", &[("x.a", &[2, 3])]),
            (Toml, "[[x]]\na = 1\n[[x]]\na.b = 2\n", &[]),
            // An array of tables, by its first entry.
            (Toml, "a = 1\n[[a]]\n[[a]]\n", &[("a", &[1, 2])]),
            (Toml, "[[t.a]]\n[t]\na.b = 1\n", &[("t.a", &[3, 1])]),
            (Toml, "[[x]]\ny = 1\n[[x]]\n[[x.y]]\n", &[]),
            (Toml, "a.b = 1\n[[a.c]]\n", &[]),
            (Toml, "[[a]]\n[[a]]\n[a.b]\nc = 1\n", &[]),
        ];
        for (format, text, want) in cases {
            let want = want
                .iter()
                .map(|(path, lines)| ((*path).to_owned(), lines.to_vec()))
                .collect();
            assert_eq!(found(*format, text), Some(want), "{format:?} {text:?}");
        }
    }

    #[test]
    fn a_file_with_too_many_repeats_is_not_read() {
        let json = |n: usize| {
            let keys: Vec<String> = (0..n).map(|i| format!("\"k{i}\":1,\"k{i}\":2")).collect();
            format!("{{{}}}", keys.join(","))
        };
        let yaml = |n: usize| -> String { (0..n).map(|i| format!("k{i}: 1\nk{i}: 2\n")).collect() };
        let toml =
            |n: usize| -> String { (0..n).map(|i| format!("k{i} = 1\nk{i} = 2\n")).collect() };
        for (format, at_cap, over) in [
            (Format::Json, json(MAX_REPEATS), json(MAX_REPEATS + 1)),
            (Format::Yaml, yaml(MAX_REPEATS), yaml(MAX_REPEATS + 1)),
            (Format::Toml, toml(MAX_REPEATS), toml(MAX_REPEATS + 1)),
        ] {
            let repeats = scan(format, &at_cap).map(|r| r.len());
            assert_eq!(repeats, Some(MAX_REPEATS), "{format:?}");
            assert_eq!(scan(format, &over), None, "{format:?}");
        }
    }

    #[test]
    fn a_file_with_too_many_clashes_is_not_read() {
        let table = |i: usize| format!("[k{i}]\n");
        let array = |i: usize| format!("[[k{i}]]\n");
        let dotted = |i: usize| format!("k{i}.a = 1\n");
        let others: [(&str, &dyn Fn(usize) -> String); 3] =
            [("table", &table), ("array", &array), ("dotted", &dotted)];
        for (name, other) in others {
            let toml = |n: usize| -> String {
                let keys: String = (0..n).map(|i| format!("k{i} = 1\n")).collect();
                keys + &(0..n).map(other).collect::<String>()
            };
            let repeats = scan(Format::Toml, &toml(MAX_REPEATS)).map(|r| r.len());
            assert_eq!(repeats, Some(MAX_REPEATS), "{name}");
            assert_eq!(scan(Format::Toml, &toml(MAX_REPEATS + 1)), None, "{name}");
        }
    }

    #[test]
    fn unreadable_text() {
        let json = [
            "{",
            "{\"a",
            "{\"a\\",
            "[[",
            "{} {}",
            "{a: 1}",
            "{\"a\" 1}",
            "/",
            "/* a",
            "nul",
            "{\"\\x\": 1}",
        ];
        for text in json {
            assert_eq!(found(Format::Json, text), None, "{text:?}");
        }
        let yaml = [
            "a:\n\tb: 1\n",
            "-\ta: 1\n",
            "? a\n",
            "a: 1\n...\n",
            "%YAML 1.2\n",
            "--- a\n",
            "{{ if x }}\n",
            "- {% if x %}\n",
            "<% x %>\n",
            "a: \"b\n",
            "'a\n",
            "a: [\n",
            "a: 'b' c\n",
            "a: ['b\n",
            "<<<<<<< ours\na: 1\n",
            "a: 1\n>>>>>>> theirs\n",
        ];
        for text in yaml {
            assert_eq!(found(Format::Yaml, text), None, "{text:?}");
        }
        let toml = [
            "a",
            "a =",
            "a = # b\n",
            "a = 1 b = 2\n",
            "a = [b = 1]\n",
            "a: 1\n",
            "= 1\n",
            "a. = 1\n",
            "a = \"b\n",
            "a = \"b\\\n\"\n",
            "a = 'b\n'\n",
            "a = \"\"\"b\n\"\"",
            "a = '''b\n''",
            "a = \"\\",
            "a = [1,\n",
            "a = [1}\n",
            "a = 1]\n",
            "a = \"b\" \"c\n",
            "[a",
            "[a] x\n",
            "[a]]\n",
            "[[a]\n",
            "[]\n",
            "a = 1\rb = 2\n",
            "a = 1 # b\rc\n",
            "\"\\u0061\" = 1\n",
            "\"a\0b\" = 1\n",
            "\"a\nb\" = 1\n",
            "é = 1\n",
            "{{ x }}\n",
            "{% if x %}\n",
            "a = 1 {% if x %}\n",
            "# {% if x %}\n",
            "a = [ # {{ x }}\n]\n",
            "a = 1 # <% x %>\n",
            "<<<<<<< ours\na = 1\n",
            "a = 1\n=======\na = 2\n",
        ];
        for text in toml {
            assert_eq!(found(Format::Toml, text), None, "{text:?}");
        }
        let dotted = |n: usize| format!("{}a = 1\n", "a.".repeat(n - 1));
        assert_eq!(found(Format::Toml, &dotted(MAX_DEPTH)), Some(Vec::new()));
        assert_eq!(found(Format::Toml, &dotted(MAX_DEPTH + 1)), None);
        let deep = |n: usize| "[".repeat(n) + &"]".repeat(n);
        assert_eq!(found(Format::Json, &deep(100)), Some(Vec::new()));
        assert_eq!(found(Format::Json, &deep(10_000)), None);
    }
}
