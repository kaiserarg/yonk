//! A Rust `match` arm both sides add on different lines with different
//! bodies: the texts merge clean, and the arm that ends up second never runs
//! (bead yonk-hio90). Rust only warns (`unreachable_patterns`).
//!
//! Whole patterns are compared, without comments. An arm with a guard may
//! fall through and one with an attribute may be compiled out (`cfg`), so
//! neither counts. A pattern that base or a side already repeats in one
//! `match` anywhere in the file is left alone.

use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// An arm that always runs when its pattern matches first.
struct Arm<'t> {
    pattern: Node<'t>,
    value: Node<'t>,
    /// [`code`] of `pattern`.
    key: String,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang.name() == "rust") {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS]
            || f.src[MERGED] == f.src[THEIRS]
            || !f.src[MERGED].contains("match")
        {
            continue;
        }
        let [Some(base), Some(ours), Some(theirs), Some(merged)] =
            [BASE, OURS, THEIRS, MERGED].map(|v| f.trees[v].as_deref())
        else {
            continue;
        };
        let mut found = repeated(merged, f.src[MERGED]);
        for (tree, v) in [(base, BASE), (ours, OURS), (theirs, THEIRS)] {
            if found.is_empty() {
                break;
            }
            let before: HashSet<String> = repeated(tree, f.src[v])
                .into_iter()
                .map(|[first, _]| first.key)
                .collect();
            found.retain(|[first, _]| !before.contains(&first.key));
        }
        if found.is_empty() {
            continue;
        }
        let sides = [
            count_arms(ours, f.src[OURS]),
            count_arms(theirs, f.src[THEIRS]),
        ];
        for [first, second] in found {
            if let Some((symbol, message)) = describe(&first, &second, f.src[MERGED], &sides) {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::DuplicateDefinition,
                    symbol,
                    side: None,
                    message,
                });
            }
        }
    }
}

/// The symbol and message for two arms of one `match` with the same pattern,
/// or `None` when they run the same code. `sides` is [`count_arms`] of ours
/// and theirs.
fn describe(
    first: &Arm,
    second: &Arm,
    src: &str,
    sides: &[HashMap<(String, String), usize>; 2],
) -> Option<(String, String)> {
    let values = [code(first.value, src)?, code(second.value, src)?];
    if values[0] == values[1] {
        return None;
    }
    // The side that has more of this very arm added it.
    let [one, two] = values.map(|value| {
        let arm = (first.key.clone(), value);
        let [ours, theirs] = [0, 1].map(|i| sides[i].get(&arm).copied().unwrap_or(0));
        match ours.cmp(&theirs) {
            std::cmp::Ordering::Greater => Some(MergeSide::Ours),
            std::cmp::Ordering::Less => Some(MergeSide::Theirs),
            std::cmp::Ordering::Equal => None,
        }
    });
    let dead = match (one, two) {
        (Some(MergeSide::Ours), Some(MergeSide::Theirs)) => {
            "theirs' arm comes second, so it never runs"
        }
        (Some(MergeSide::Theirs), Some(MergeSide::Ours)) => {
            "ours' arm comes second, so it never runs"
        }
        _ => "the second arm never runs",
    };
    let text = src.get(first.pattern.byte_range())?;
    let symbol = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let message = format!("the merged file has the arm `{symbol}` twice in one `match`; {dead}");
    Some((symbol, message))
}

/// The first two arms of each pattern that one `match` of `tree` repeats, in
/// source order of the second arm within a `match`.
fn repeated<'t>(tree: &'t Tree, src: &str) -> Vec<[Arm<'t>; 2]> {
    let mut out = Vec::new();
    walk(tree, |node| {
        if node.kind() != "match_block" {
            return;
        }
        let mut seen: HashMap<String, Option<Arm>> = HashMap::new();
        for arm in arms(node, src) {
            match seen.get_mut(&arm.key) {
                // Taken once: a third arm adds no finding.
                Some(first) => out.extend(first.take().map(|first| [first, arm])),
                None => {
                    seen.insert(arm.key.clone(), Some(arm));
                }
            }
        }
    });
    out
}

/// How often `tree` has each arm, as the [`code`] of its pattern and value.
fn count_arms(tree: &Tree, src: &str) -> HashMap<(String, String), usize> {
    let mut out = HashMap::new();
    walk(tree, |node| {
        if node.kind() == "match_block" {
            for arm in arms(node, src) {
                if let Some(value) = code(arm.value, src) {
                    *out.entry((arm.key, value)).or_insert(0) += 1;
                }
            }
        }
    });
    out
}

/// The arms of one `match` (not of those nested in it) that have neither a
/// guard nor an attribute.
fn arms<'t>(block: Node<'t>, src: &str) -> Vec<Arm<'t>> {
    let mut c = block.walk();
    block
        .named_children(&mut c)
        .filter(|n| n.kind() == "match_arm")
        .filter_map(|arm| {
            let pattern = arm.child_by_field_name("pattern")?;
            let mut c = arm.walk();
            let attribute = arm
                .named_children(&mut c)
                .any(|n| matches!(n.kind(), "attribute_item" | "inner_attribute_item"));
            if attribute || pattern.child_by_field_name("condition").is_some() {
                return None;
            }
            Some(Arm {
                pattern,
                value: arm.child_by_field_name("value")?,
                key: code(pattern, src)?,
            })
        })
        .collect()
}

/// The tokens of `node` joined with one space, without comments. A string or
/// character literal is one token, so the space in it counts.
fn code(node: Node, src: &str) -> Option<String> {
    let mut out = String::new();
    let mut push = |text: &str| {
        let text = text.trim();
        if !text.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(text);
        }
    };
    let mut end = node.start_byte();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        let comment = matches!(n.kind(), "line_comment" | "block_comment");
        let literal = matches!(
            n.kind(),
            "string_literal" | "raw_string_literal" | "char_literal"
        );
        if !comment && !literal && n.child_count() > 0 {
            let mut c = n.walk();
            let from = stack.len();
            stack.extend(n.children(&mut c));
            stack[from..].reverse();
            continue;
        }
        // Source no leaf covers: a token the grammar hides.
        push(src.get(end..n.start_byte())?);
        if !comment {
            push(src.get(n.byte_range())?);
        }
        end = n.end_byte();
    }
    push(src.get(end..node.end_byte())?);
    Some(out)
}
