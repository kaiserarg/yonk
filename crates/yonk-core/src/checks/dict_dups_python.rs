//! A key that one dict of a Python function has twice in the merged file,
//! with different values, while base and both sides repeat it nowhere: each
//! side added it, or one moved it, on different lines. The texts merge clean
//! and Python silently keeps the last value (bead yonk-1lp83.41).
//!
//! Only the merged text says where the repeat is; dicts are never matched
//! between versions. A key that base or a side already repeats in any dict
//! of the file, even with equal values, is left alone.
//!
//! Compared as Python does: `"n"` is `'n'`, and `1` is `True`. A key that is
//! not surely a constant (a name, an f-string, an escaped string, a float, a
//! negative number) is not compared, and neither is what `**spread` adds.
//! Values are equal when their tokens are, whatever the quotes, whitespace,
//! comments, trailing commas and spelling of an integer (`16` is `0x10`). A
//! value that is `True` as a whole equals `1`. What else Python may find equal
//! counts as different: a float and an integer (`1.0` and `1`), other escapes
//! than those of quotes (`'\x41'` and `'A'`), and `1` and `True` inside a larger
//! value, where they can differ (`g(1)` and `g(True)`).
//!
//! Dicts outside functions are not looked at: the merge driver counts clashes
//! in top-level literals by itself (`literal_clashes` in `merge.rs`), and
//! reporting them here would count one break twice.

use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::HashMap;
use tree_sitter::{Node, Tree};

/// A constant key; equal ones are one key to Python.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key<'a> {
    Str(&'a str),
    Bytes(&'a str),
    /// Decimal digits; `True` is `1` and `False` is `0`.
    Int(&'a str),
    None,
}

/// A key one dict has more than once.
struct Repeat<'a> {
    key: Key<'a>,
    /// Source text of the last key.
    text: &'a str,
    /// Lines of the first and the last key, from 1.
    first: usize,
    last: usize,
    /// Whether a value is lost.
    differ: bool,
    in_function: bool,
}

/// A string literal without its quotes.
struct Literal<'a> {
    /// The prefix letters that change what `content` means, sorted.
    prefix: Vec<u8>,
    content: &'a str,
}

/// A piece of a value. Equal lists of them are equal values.
#[derive(PartialEq, Eq)]
enum Token<'a> {
    /// A string literal, or several joined: prefix and content.
    Str(Vec<u8>, String),
    Int(u128),
    Text(&'a str),
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        if ![BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v)) {
            continue;
        }
        let repeats = |v: usize| f.tree(v).map(|t| repeated(&t, f.src[v]));
        let mut found = repeats(MERGED).unwrap_or_default();
        found.retain(|r| r.differ && r.in_function);
        for v in [BASE, OURS, THEIRS] {
            if found.is_empty() {
                break;
            }
            match repeats(v) {
                Some(before) => found.retain(|r| before.iter().all(|b| b.key != r.key)),
                None => found.clear(),
            }
        }
        for r in found {
            let symbol = match r.key {
                Key::Str(s) if !s.is_empty() => s,
                _ => r.text,
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: symbol.to_string(),
                side: None,
                message: format!(
                    "line {} of the merged file repeats the key `{symbol}` of one dict (first on line {}); Python keeps only the last value",
                    r.last, r.first
                ),
            });
        }
    }
}

/// Every constant key that some dict of `tree` has more than once. Nested
/// dicts count on their own.
fn repeated<'a>(tree: &Tree, src: &'a str) -> Vec<Repeat<'a>> {
    let mut out = Vec::new();
    // Where the functions seen so far end. Parents are visited first, so a
    // node that starts before that is inside one of them.
    let mut function_end = 0;
    walk(tree, |node| {
        if node.kind() == "function_definition" {
            function_end = function_end.max(node.end_byte());
        }
        // A dict of one has no repeat; many stop here.
        if node.kind() != "dictionary" || node.named_child_count() < 2 {
            return;
        }
        let mut seen: HashMap<Key, Node> = HashMap::new();
        let mut again: Vec<(Key, Vec<Node>)> = Vec::new();
        let mut c = node.walk();
        for pair in node.named_children(&mut c).filter(|n| n.kind() == "pair") {
            let Some(key) = pair
                .child_by_field_name("key")
                .and_then(|k| constant_key(k, src))
            else {
                continue;
            };
            let Some(&first) = seen.get(&key) else {
                seen.insert(key, pair);
                continue;
            };
            match again.iter_mut().find(|(k, _)| *k == key) {
                Some((_, pairs)) => pairs.push(pair),
                None => again.push((key, vec![first, pair])),
            }
        }
        for (key, pairs) in again {
            let (Some(first), Some(last)) = (pairs.first(), pairs.last()) else {
                continue;
            };
            let text = last
                .child_by_field_name("key")
                .and_then(|k| src.get(k.byte_range()));
            let value = |pair: &Node| tokens(pair.child_by_field_name("value")?, src);
            let one = value(first);
            out.push(Repeat {
                key,
                text: text.unwrap_or_default(),
                first: first.start_position().row + 1,
                last: last.start_position().row + 1,
                differ: pairs.iter().skip(1).any(|p| value(p) != one),
                in_function: node.start_byte() < function_end,
            });
        }
    });
    out
}

/// The constant `node` is as a dict key; `None` when that is not certain, so
/// that the key is not compared.
fn constant_key<'a>(node: Node, src: &'a str) -> Option<Key<'a>> {
    match node.kind() {
        "string" => {
            let Literal { prefix, content } = literal(node, src)?;
            // One over several lines is no name to report.
            if content.contains(['\\', '\n', '\r']) {
                return None;
            }
            match prefix.as_slice() {
                b"" => Some(Key::Str(content)),
                b"b" => Some(Key::Bytes(content)),
                _ => None,
            }
        }
        "integer" => {
            let digits = src.get(node.byte_range())?;
            let plain = digits.bytes().all(|b| b.is_ascii_digit())
                && (digits == "0" || !digits.starts_with('0'));
            plain.then_some(Key::Int(digits))
        }
        "true" => Some(Key::Int("1")),
        "false" => Some(Key::Int("0")),
        "none" => Some(Key::None),
        _ => None,
    }
}

/// The prefix and content of a `string` node. Two with the same of both are
/// the same string, whatever their quotes.
fn literal<'a>(node: Node, src: &'a str) -> Option<Literal<'a>> {
    let count = node.child_count();
    let start = node.child(0).filter(|n| n.kind() == "string_start")?;
    let mut c = node.walk();
    let end = node
        .children(&mut c)
        .nth(count.checked_sub(1)?)
        .filter(|n| n.kind() == "string_end")?;
    let content = src.get(start.end_byte()..end.start_byte())?;
    let mut prefix: Vec<u8> = src
        .get(start.byte_range())?
        .bytes()
        .filter(u8::is_ascii_alphabetic)
        .map(|b| b.to_ascii_lowercase())
        // `u` says nothing, and `r` only something about a backslash.
        .filter(|&b| b != b'u' && (b != b'r' || content.contains('\\')))
        .collect();
    prefix.sort_unstable();
    Some(Literal { prefix, content })
}

/// The tokens of a value, without comments, parentheses around the whole and
/// trailing commas that mean nothing. `None` if a node can't be read.
fn tokens<'a>(mut value: Node, src: &'a str) -> Option<Vec<Token<'a>>> {
    while value.kind() == "parenthesized_expression" {
        let mut c = value.walk();
        let inner = value.named_children(&mut c).find(|n| !n.is_extra())?;
        value = inner;
    }
    match value.kind() {
        "true" => return Some(vec![Token::Int(1)]),
        "false" => return Some(vec![Token::Int(0)]),
        _ => {}
    }
    let mut out = Vec::new();
    // A stack, not recursion: values can be nested deeply.
    let mut stack = vec![value];
    while let Some(node) = stack.pop() {
        if node.kind() == "string" {
            if let Some(Literal { prefix, content }) = literal(node, src) {
                let content = unescape_quotes(&prefix, content);
                out.push(Token::Str(prefix, content));
                continue;
            }
        }
        if node.kind() == "integer" {
            if let Some(int) = integer(src.get(node.byte_range())?) {
                out.push(Token::Int(int));
                continue;
            }
        }
        if node.kind() == "concatenated_string" {
            if let Some(joined) = joined(node, src) {
                out.push(joined);
                continue;
            }
        }
        if node.child_count() == 0 || node.kind() == "string" {
            out.push(Token::Text(src.get(node.byte_range())?));
            continue;
        }
        let mut c = node.walk();
        let mut children: Vec<Node> = node.children(&mut c).filter(|n| !n.is_extra()).collect();
        // In a tuple or a subscript that comma makes the tuple.
        if matches!(node.kind(), "list" | "set" | "dictionary" | "argument_list") {
            let comma = children.len().checked_sub(2);
            if let Some(at) = comma.filter(|&at| children[at].kind() == ",") {
                children.remove(at);
            }
        }
        stack.extend(children.into_iter().rev());
    }
    Some(out)
}

/// The value of an integer literal; `None` if it is too large or no plain
/// integer (`1j`, `10L`, `012`).
fn integer(text: &str) -> Option<u128> {
    let digits = text.replace('_', "").to_ascii_lowercase();
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(rest) = digits.strip_prefix(prefix) {
            return u128::from_str_radix(rest, radix).ok();
        }
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    digits.parse().ok()
}

/// `content` with `\'` and `\"` as the quotes they are. Other escapes stay as
/// written, and so does all of a raw string or an f-string.
fn unescape_quotes(prefix: &[u8], content: &str) -> String {
    if !matches!(prefix, b"" | b"b") {
        return content.to_string();
    }
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        // Taken in pairs, so that the quote in `\\'` is not an escaped one.
        match chars.next() {
            Some(quote @ ('\'' | '"')) => out.push(quote),
            next => {
                out.push(c);
                out.extend(next);
            }
        }
    }
    out
}

/// The one string that `"a" "b"` is, if all its parts are plain and of one
/// type.
fn joined<'a>(node: Node, src: &str) -> Option<Token<'a>> {
    let mut whole: Option<(Vec<u8>, String)> = None;
    let mut c = node.walk();
    for part in node.named_children(&mut c).filter(|n| !n.is_extra()) {
        let Literal { prefix, content } = literal(part, src)?;
        if content.contains('\\') || !matches!(prefix.as_slice(), b"" | b"b") {
            return None;
        }
        match &mut whole {
            None => whole = Some((prefix, content.to_string())),
            Some((p, text)) if *p == prefix => text.push_str(content),
            Some(_) => return None,
        }
    }
    whole.map(|(prefix, text)| Token::Str(prefix, text))
}
