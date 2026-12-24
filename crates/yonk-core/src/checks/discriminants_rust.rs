//! Two variants of one Rust enum that got the same number, one from each side:
//! the lines differ, so the texts merge clean, but Rust rejects the result
//! (E0081) (bead yonk-lv7kv).
//!
//! # What counts
//!
//! The numbers of an enum that every version defines once, in the same inline
//! module: the plain integers written after `=`, and the ones Rust counts up
//! from them (`A = 1, B` makes `B` 2). Two variants of the merged enum with one
//! number are reported when no input has such a clash in that enum.
//!
//! # What is left out
//!
//! The finding can reject a clean merge, so anything unclear is left out: a
//! value that is no plain integer (a constant, `1 + 1`, `b'a'`) and the
//! variants counted from it, a variant under `#[cfg]` and the ones counted
//! after it, and an enum with an attribute, also on a module around it, that
//! is not known to leave it alone. An enum inside a function or a macro call
//! is not looked at.
//!
//! # Cost
//!
//! One text scan for `enum` in the Rust files that both sides changed. Only
//! when both sides changed the text of an enum and a merged one has a written
//! number: one walk of the merged file, and then, only if it has a clash, of
//! the other versions.

use super::paths_rust::{children, name, scope, text};
use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, HashSet};
use tree_sitter::{Node, Tree};

/// Attributes that neither remove an enum nor change its variants' numbers.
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

/// The variants of an enum in source order, each with its number if known.
type Enum<'a> = Vec<(&'a str, Option<i128>)>;

/// The enums of one version by inline module and name; `None` if unclear.
type Enums<'a> = BTreeMap<(Vec<&'a str>, &'a str), Option<Enum<'a>>>;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang.name() == "rust") {
        if may_clash(&f.src) && [BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v)) {
            // `None`: a version can't be parsed again.
            out.extend(findings(f).unwrap_or_default());
        }
    }
}

/// Whether the texts of a file allow a finding: both sides changed an enum,
/// and a merged enum has a written number.
fn may_clash(src: &[&str; 4]) -> bool {
    let [base, ours, theirs, merged] = *src;
    if ours == base || theirs == base || merged == ours || merged == theirs {
        return false;
    }
    if !enum_blocks(merged).into_iter().any(has_number) {
        return false;
    }
    let before = enum_blocks(base);
    enum_blocks(ours) != before && enum_blocks(theirs) != before
}

/// The text of each enum in `src`, from the word `enum` to its closing brace.
/// Only a guess that saves a walk: strings and block comments are not told
/// apart from code.
fn enum_blocks(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = src.get(from..).and_then(|s| s.find("enum")) {
        let start = from + at;
        from = start + "enum".len();
        let before = src.get(..start).unwrap_or_default();
        let after = src.get(from..).unwrap_or_default();
        let line = before.rsplit('\n').next().unwrap_or_default();
        if before.ends_with(|c: char| c.is_alphanumeric() || c == '_')
            || !after.starts_with(char::is_whitespace)
            || line.contains("//")
        {
            continue;
        }
        from += block_len(after);
        out.extend(src.get(start..from));
    }
    out
}

/// The length of `src` up to and with the brace that closes its first one, or
/// all of it. Braces in a `//` comment don't count.
fn block_len(src: &str) -> usize {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    let mut comment = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\n' => comment = false,
            _ if comment => {}
            b'/' => comment = bytes.get(i + 1) == Some(&b'/'),
            b'{' => depth += 1,
            b'}' if depth <= 1 => return i + 1,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    src.len()
}

/// Whether `block` has a `=` with an integer after it.
fn has_number(block: &str) -> bool {
    block.split('=').skip(1).any(|value| {
        let value = value.trim_start();
        let value = value.strip_prefix('-').unwrap_or(value).trim_start();
        value.starts_with(|c: char| c.is_ascii_digit())
    })
}

fn findings(f: &FileAnalysis) -> Option<Vec<Finding>> {
    let read = |v: usize| f.tree(v).map(|t| enums(&t, f.src[v]));
    let mut merged = read(MERGED)?;
    merged.retain(|_, e| e.as_ref().is_some_and(|e| !clashes(e).is_empty()));
    if merged.is_empty() {
        return Some(Vec::new());
    }
    let inputs = [read(BASE)?, read(OURS)?, read(THEIRS)?];

    let mut out = Vec::new();
    for (key, merged) in &merged {
        let input = |v: usize| inputs[v].get(key)?.as_ref();
        let (Some(merged), Some(base), Some(ours), Some(theirs)) =
            (merged, input(BASE), input(OURS), input(THEIRS))
        else {
            continue;
        };
        let inputs = [base, ours, theirs];
        if inputs.iter().any(|e| !clashes(e).is_empty()) {
            continue; // Broken before the merge.
        }
        let symbol = key.1;
        for (n, mut variants) in clashes(merged) {
            // A number that an input leaves unclear may be no new one.
            variants.retain(|x| inputs.iter().all(|e| number(e, x) != Some(None)));
            let [first, second, ..] = variants[..] else {
                continue;
            };
            let gave = |side: &Enum| {
                let new = |x: &&str| has(side, x, n) && !has(base, x, n);
                variants.iter().position(|x| new(&x))
            };
            let message = match (gave(ours), gave(theirs)) {
                (Some(x), Some(y)) if x != y => {
                    let (x, y) = (variants[x.min(y)], variants[x.max(y)]);
                    format!(
                        "both sides gave a variant of `{symbol}` the number {n} (`{x}` and `{y}`); rustc rejects that (E0081)"
                    )
                }
                // The merge alone moved a counted number.
                _ => format!(
                    "the merged enum `{symbol}` gives `{first}` and `{second}` the same number, {n}; rustc rejects that (E0081)"
                ),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: symbol.to_string(),
                side: None,
                message,
            });
        }
    }
    Some(out)
}

/// What `e` says about the number of variant `x`; `None` without `x`.
fn number(e: &Enum, x: &str) -> Option<Option<i128>> {
    e.iter().find(|(name, _)| *name == x).map(|(_, n)| *n)
}

fn has(e: &Enum, x: &str, n: i128) -> bool {
    number(e, x) == Some(Some(n))
}

/// The numbers more than one variant of `e` has, with those variants in
/// source order.
fn clashes<'a>(e: &Enum<'a>) -> BTreeMap<i128, Vec<&'a str>> {
    let mut by_number: BTreeMap<i128, Vec<&str>> = BTreeMap::new();
    for (name, n) in e {
        if let Some(n) = n {
            by_number.entry(*n).or_default().push(name);
        }
    }
    by_number.retain(|_, variants| variants.len() > 1);
    by_number
}

// ---------------------------------------------------------------- Reading

fn enums<'a>(tree: &Tree, src: &'a str) -> Enums<'a> {
    let mut out = Enums::new();
    walk(tree, |node| {
        if node.kind() != "enum_item" {
            return;
        }
        let (Some((mods, false)), Some(name)) = (scope(node, src), name(node, "name", src)) else {
            return;
        };
        out.entry((mods, name))
            // Two enums of one name: which one is built is unclear.
            .and_modify(|e| *e = None)
            .or_insert_with(|| variants(node, src));
    });
    out
}

/// The variants of the enum `node`; `None` if they are unclear.
fn variants<'a>(node: Node, src: &'a str) -> Option<Enum<'a>> {
    if node.has_error() || !harmless_attributes(node, src) {
        return None;
    }
    let mut out = Enum::new();
    let mut names = HashSet::new();
    let mut next = Some(0);
    let mut cfg = false;
    for child in children(node.child_by_field_name("body")?) {
        match child.kind() {
            "attribute_item" => {
                cfg |= !matches!(attribute(child, src), Some(a) if a != "cfg" && a != "cfg_attr");
            }
            "enum_variant" => {
                let name = name(child, "name", src)?;
                if !names.insert(name) {
                    return None;
                }
                let n = match child.child_by_field_name("value") {
                    _ if cfg => None,
                    Some(value) => integer(value, src),
                    None => next,
                };
                out.push((name, n));
                next = n.and_then(|n| n.checked_add(1));
                cfg = false;
            }
            _ => {}
        }
    }
    Some(out)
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
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item"
                && !attribute(a, src).is_some_and(|path| HARMLESS.contains(&path))
            {
                return false;
            }
            above = a.prev_sibling();
        }
        next = n.parent();
    }
    true
}

/// The value of an integer literal, with or without a `-`.
fn integer(value: Node, src: &str) -> Option<i128> {
    match value.kind() {
        "integer_literal" => parse(text(value, src)?),
        "unary_expression" | "negative_literal" => match children(value)[..] {
            [minus, n] if minus.kind() == "-" && n.kind() == "integer_literal" => {
                parse(text(n, src)?)?.checked_neg()
            }
            _ => None,
        },
        _ => None,
    }
}

/// The value of an integer literal's text, `None` for a float (`2f32`) or a
/// number too big to compare.
fn parse(literal: &str) -> Option<i128> {
    let digits = literal.replace('_', "");
    // No digit is a `u` or an `i`, so a type suffix starts there.
    let digits = digits.split(['u', 'i']).next()?;
    let (digits, radix) = match digits.get(..2) {
        Some("0x") => (digits.get(2..)?, 16),
        Some("0o") => (digits.get(2..)?, 8),
        Some("0b") => (digits.get(2..)?, 2),
        _ => (digits, 10),
    };
    i128::from_str_radix(digits, radix).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_blocks_end_at_their_brace() {
        for (src, want) in [
            ("", &[][..]),
            ("fn f() {}", &[]),
            ("enum E { A }\nfn f() {}", &["enum E { A }"]),
            (
                "pub enum E { A { x: u8 }, B }\nenum F {}",
                &["enum E { A { x: u8 }, B }", "enum F {}"],
            ),
            ("enum E {\n// }\nA }\n}", &["enum E {\n// }\nA }"]),
            ("// an enum of\nenum E {}", &["enum E {}"]),
            ("let enumerate = my_enum + renum ;", &[]),
            ("num_enum::x", &[]),
            ("éenum E {}", &[]),
            // Not closed, or cut off.
            ("enum E { é", &["enum E { é"]),
            ("enum", &[]),
            ("enum ", &["enum "]),
        ] {
            assert_eq!(enum_blocks(src), want, "{src}");
        }
    }

    #[test]
    fn a_number_is_written_after_an_equals_sign() {
        for (block, want) in [
            ("enum E { A = 1 }", true),
            ("enum E { A =1 }", true),
            ("enum E { A = -1 }", true),
            ("enum E { A = X, B = 0x1 }", true),
            ("enum E { A, B2 }", false),
            ("enum E { A = X1 }", false),
            ("enum E { A = ", false),
        ] {
            assert_eq!(has_number(block), want, "{block}");
        }
    }

    #[test]
    fn only_enums_both_sides_changed_are_read() {
        let e = |body: &str| format!("enum E {{ {body} }}\n");
        let f = |body: &str| format!("enum E {{ {body} }}\nfn f() {{}}\n");
        for (what, src, want) in [
            (
                "both, with a number",
                [e("A"), e("A, B = 1"), e("C, A"), e("C, A, B = 1")],
                true,
            ),
            (
                "one side changed no enum",
                [e("A"), e("A, B = 1"), f("A"), f("A, B = 1")],
                false,
            ),
            (
                "no written number",
                [e("A"), e("A, B"), e("C, A"), e("C, A, B")],
                false,
            ),
            (
                "one side only",
                [e("A"), e("A, B = 1"), e("A"), e("A, B = 1")],
                false,
            ),
            (
                "the merge took one side",
                [e("A"), e("A, B = 1"), e("C, A"), e("A, B = 1")],
                false,
            ),
        ] {
            let [base, ours, theirs, merged] = src.each_ref().map(String::as_str);
            assert_eq!(may_clash(&[base, ours, theirs, merged]), want, "{what}");
            assert_eq!(may_clash(&[base, theirs, ours, merged]), want, "{what}");
        }
    }

    #[test]
    fn integer_literals() {
        for (literal, want) in [
            ("2", Some(2)),
            ("0x2", Some(2)),
            ("0b10", Some(2)),
            ("0o17", Some(15)),
            ("2u8", Some(2)),
            ("0xFFu8", Some(255)),
            ("1_0_i32", Some(10)),
            ("0x1f32", Some(7986)),
            ("2f32", None),
            ("999999999999999999999999999999999999999999", None),
            ("", None),
        ] {
            assert_eq!(parse(literal), want, "{literal}");
        }
    }
}
