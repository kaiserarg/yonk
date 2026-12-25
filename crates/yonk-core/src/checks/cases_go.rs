//! A `case` that one Go `switch` has twice in the merged file while base and
//! both sides have it once: each side added it, on different lines. The texts
//! merge clean and Go rejects a repeated constant or type (bead yonk-jxaab).
//!
//! Only the merged text says where the duplicate is; switches are never
//! matched between versions. A case that base or a side already repeats
//! anywhere in the file is left alone.
//!
//! Integer, rune and string literals are compared by value, so `9` and `0x9`
//! are one case. Everything else is compared by its text. Still missed:
//! - equal values of different kinds (`9` and `9.0`, `'a'` and `97`), which
//!   differ when the switch is over an interface;
//! - floats spelled differently, and literals that can't be read exactly;
//! - a constant's name against its value, and `any` against `interface{}`;
//! - expressions other than literals and (dotted) names, also a literal in
//!   parentheses;
//! - tagless switches and `select`.

use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use tree_sitter::{Node, Tree};

/// What is repeated.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum What {
    /// A literal, with an optional sign.
    Constant,
    /// A plain or dotted name. It may be a variable, which Go lets repeat.
    Name,
    /// A type (or `nil`) in a type switch.
    Type,
}

/// What makes two cases the same. Kinds are never equal to each other: the
/// switch may be over an interface, where `9`, `9.0` and `'\t'` all differ.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key<'a> {
    Int(i128),
    Rune(u32),
    /// The bytes of a string, which need not be UTF-8.
    Str(Cow<'a, [u8]>),
    /// Anything compared by its source text.
    Text(What, &'a str),
}

/// How often one switch has a case.
#[derive(Default)]
struct Repeat<'a> {
    n: usize,
    /// Its distinct source texts, in source order.
    spellings: Vec<&'a str>,
}

impl<'a> Repeat<'a> {
    fn add(&mut self, text: &'a str) {
        self.n += 1;
        if !self.spellings.contains(&text) {
            self.spellings.push(text);
        }
    }
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        if !f.src[MERGED].contains("switch") {
            continue;
        }
        let repeats = |v: usize| f.tree(v).map(|t| repeated(&t, f.src[v]));
        let Some(mut found) = repeats(MERGED) else {
            continue;
        };
        for v in [BASE, OURS, THEIRS] {
            if found.is_empty() {
                break;
            }
            match repeats(v) {
                Some(before) => found.retain(|k, _| !before.contains_key(k)),
                None => found.clear(),
            }
        }
        for (key, Repeat { n, spellings }) in found {
            let Some(first) = spellings.first() else {
                continue;
            };
            let effect = match key {
                Key::Text(What::Name, _) => {
                    ": only the first can match, and it doesn't compile if the name is a constant"
                }
                _ => ", which doesn't compile",
            };
            let message = if spellings.len() == 1 {
                format!("the merged file has the case `{first}` {n} times in one switch{effect}")
            } else {
                let cases = spellings.join("` and `");
                format!(
                    "the merged file has one value {n} times in one switch, as the cases `{cases}`{effect}"
                )
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: first.to_string(),
                side: None,
                message,
            });
        }
    }
}

/// The cases `tree` has more than once in one switch, with their highest
/// count.
fn repeated<'a>(tree: &Tree, src: &'a str) -> BTreeMap<Key<'a>, Repeat<'a>> {
    let mut out: BTreeMap<Key, Repeat> = BTreeMap::new();
    walk(tree, |node| {
        let counts = match node.kind() {
            "expression_switch_statement" if has_tag(node) => expression_cases(node, src),
            "type_switch_statement" => type_cases(node, src),
            _ => return,
        };
        for (key, repeat) in counts.into_iter().filter(|(_, r)| r.n > 1) {
            let most = out.entry(key).or_default();
            if repeat.n > most.n {
                *most = repeat;
            }
        }
    });
    out
}

/// `switch` compares its cases with a value. Without one, or with `true` or
/// `false`, its cases are conditions.
fn has_tag(switch: Node) -> bool {
    switch
        .child_by_field_name("value")
        .is_some_and(|v| !matches!(v.kind(), "true" | "false"))
}

/// The countable cases directly in an expression switch.
fn expression_cases<'a>(switch: Node, src: &'a str) -> HashMap<Key<'a>, Repeat<'a>> {
    let mut counts: HashMap<Key, Repeat> = HashMap::new();
    let mut c = switch.walk();
    for list in switch
        .named_children(&mut c)
        .filter(|n| n.kind() == "expression_case")
        .filter_map(|n| n.child_by_field_name("value"))
    {
        let mut c = list.walk();
        for (key, text) in list.named_children(&mut c).filter_map(|e| case_key(e, src)) {
            counts.entry(key).or_default().add(text);
        }
    }
    counts
}

/// The types directly in a type switch.
fn type_cases<'a>(switch: Node, src: &'a str) -> HashMap<Key<'a>, Repeat<'a>> {
    let mut counts: HashMap<Key, Repeat> = HashMap::new();
    let mut c = switch.walk();
    for case in switch
        .named_children(&mut c)
        .filter(|n| n.kind() == "type_case")
    {
        let mut c = case.walk();
        // The field also labels the commas.
        for ty in case
            .children_by_field_name("type", &mut c)
            .filter(|n| n.is_named() && n.kind() != "comment")
            .filter_map(|n| src.get(n.byte_range()))
        {
            counts.entry(Key::Text(What::Type, ty)).or_default().add(ty);
        }
    }
    counts
}

/// What to count `expr` as, and its text: a literal or a name. Anything else
/// may differ from one evaluation to the next, so it doesn't count.
fn case_key<'a>(expr: Node, src: &'a str) -> Option<(Key<'a>, &'a str)> {
    let text = src.get(expr.byte_range())?;
    let mut what = What::Constant;
    let value = match expr.kind() {
        "int_literal" => integer(text, false).map(Key::Int),
        "float_literal" => None,
        "rune_literal" => rune(text).map(Key::Rune),
        "interpreted_string_literal" => interpreted_string(text).map(Key::Str),
        "raw_string_literal" => raw_string(text).map(Key::Str),
        "unary_expression" => {
            let sign = expr.child_by_field_name("operator")?.kind();
            let number = expr.child_by_field_name("operand")?;
            if !matches!(sign, "-" | "+") {
                return None;
            }
            match number.kind() {
                "int_literal" => integer(src.get(number.byte_range())?, sign == "-").map(Key::Int),
                "float_literal" => None,
                _ => return None,
            }
        }
        "identifier" => {
            what = What::Name;
            None
        }
        "selector_expression" => {
            let mut operand = expr.child_by_field_name("operand")?;
            while operand.kind() == "selector_expression" {
                operand = operand.child_by_field_name("operand")?;
            }
            if operand.kind() != "identifier" {
                return None;
            }
            what = What::Name;
            None
        }
        _ => return None,
    };
    Some((value.unwrap_or(Key::Text(what, text)), text))
}

/// The value of an integer literal, if it fits in an `int64` or a `uint64`:
/// Go looks for repeated cases only among those.
fn integer(text: &str, negative: bool) -> Option<i128> {
    let text = if text.contains('_') {
        Cow::Owned(text.replace('_', ""))
    } else {
        Cow::Borrowed(text)
    };
    let (radix, digits) = match text.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, text.get(2..)?),
        [b'0', b'o' | b'O', ..] => (8, text.get(2..)?),
        [b'0', b'b' | b'B', ..] => (2, text.get(2..)?),
        [b'0', _, ..] => (8, text.get(1..)?),
        _ => (10, &*text),
    };
    // `from_str_radix` also takes a sign.
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let size = i128::from_str_radix(digits, radix).ok()?;
    let value = if negative { -size } else { size };
    (i128::from(i64::MIN)..=i128::from(u64::MAX))
        .contains(&value)
        .then_some(value)
}

/// The value of a rune literal.
fn rune(text: &str) -> Option<u32> {
    let body = text.strip_prefix('\'')?.strip_suffix('\'')?;
    if let Some(rest) = body.strip_prefix('\\') {
        let (value, rest) = escape(rest, '\'')?;
        return rest.is_empty().then_some(match value {
            Escaped::Byte(b) => b.into(),
            Escaped::Char(c) => c.into(),
        });
    }
    let mut chars = body.chars();
    match (chars.next()?, chars.next()) {
        ('\n' | '\'', _) | (_, Some(_)) => None,
        (c, None) => Some(c.into()),
    }
}

/// The bytes of a string literal in backquotes. Go drops its carriage returns.
fn raw_string(text: &str) -> Option<Cow<'_, [u8]>> {
    let body = text.strip_prefix('`')?.strip_suffix('`')?;
    Some(if body.contains('\r') {
        Cow::Owned(body.replace('\r', "").into_bytes())
    } else {
        Cow::Borrowed(body.as_bytes())
    })
}

/// The bytes of a string literal in double quotes.
fn interpreted_string(text: &str) -> Option<Cow<'_, [u8]>> {
    let mut rest = text.strip_prefix('"')?.strip_suffix('"')?;
    if !rest.contains('\\') {
        return Some(Cow::Borrowed(rest.as_bytes()));
    }
    let mut out = Vec::with_capacity(rest.len());
    while let Some((plain, after)) = rest.split_once('\\') {
        out.extend_from_slice(plain.as_bytes());
        let (value, after) = escape(after, '"')?;
        match value {
            Escaped::Byte(b) => out.push(b),
            Escaped::Char(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
        rest = after;
    }
    out.extend_from_slice(rest.as_bytes());
    Some(Cow::Owned(out))
}

/// What an escape stands for. In a string, `\xff` is one byte and `\u00ff` is
/// the two bytes of a character.
enum Escaped {
    Byte(u8),
    Char(char),
}

/// Read the escape at the start of `text`, which follows the backslash, in a
/// literal between `quote`s. Also returns the text after it.
fn escape(text: &str, quote: char) -> Option<(Escaped, &str)> {
    let first = text.chars().next()?;
    let rest = text.get(first.len_utf8()..)?;
    let byte = match first {
        'a' => 0x07,
        'b' => 0x08,
        'f' => 0x0c,
        'n' => b'\n',
        'r' => b'\r',
        't' => b'\t',
        'v' => 0x0b,
        '\\' => b'\\',
        '0'..='7' => {
            let (value, rest) = digits(text, 3, 8)?;
            return Some((Escaped::Byte(value.try_into().ok()?), rest));
        }
        'x' => {
            let (value, rest) = digits(rest, 2, 16)?;
            return Some((Escaped::Byte(value.try_into().ok()?), rest));
        }
        'u' | 'U' => {
            let (value, rest) = digits(rest, if first == 'u' { 4 } else { 8 }, 16)?;
            return Some((Escaped::Char(char::from_u32(value)?), rest));
        }
        c if c == quote => return Some((Escaped::Char(c), rest)),
        _ => return None,
    };
    Some((Escaped::Byte(byte), rest))
}

/// The number in the first `n` characters of `text`, which must all be
/// digits, and the text after it.
fn digits(text: &str, n: usize, radix: u32) -> Option<(u32, &str)> {
    let (number, rest) = (text.get(..n)?, text.get(n..)?);
    if !number.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    Some((u32::from_str_radix(number, radix).ok()?, rest))
}
