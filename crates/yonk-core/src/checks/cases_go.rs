//! A `case` that one Go `switch` has twice in the merged file while base and
//! both sides have it once: each side added it, on different lines. The texts
//! merge clean and Go rejects a repeated constant or type (bead yonk-jxaab).
//!
//! Only the merged text says where the duplicate is; switches are never
//! matched between versions. A case that base or a side already repeats
//! anywhere in the file is left alone.
//!
//! Cases are compared by their text, so equal values spelled differently
//! (`9` and `0x9`, `any` and `interface{}`) are not reported. Neither are
//! expressions other than literals and (dotted) names, tagless switches and
//! `select`.

use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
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

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let repeats = |v: usize| f.trees[v].as_deref().map(|t| repeated(t, f.src[v]));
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
        for ((what, case), n) in found {
            let effect = match what {
                What::Constant | What::Type => ", which doesn't compile",
                What::Name => {
                    ": only the first can match, and it doesn't compile if the name is a constant"
                }
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: case.to_string(),
                side: None,
                message: format!(
                    "the merged file has the case `{case}` {n} times in one switch{effect}"
                ),
            });
        }
    }
}

/// The cases `tree` has more than once in one switch, with their highest
/// count.
fn repeated<'a>(tree: &Tree, src: &'a str) -> BTreeMap<(What, &'a str), usize> {
    let mut out = BTreeMap::new();
    walk(tree, |node| {
        let counts = match node.kind() {
            "expression_switch_statement" if has_tag(node) => expression_cases(node, src),
            "type_switch_statement" => type_cases(node, src),
            _ => return,
        };
        for (key, n) in counts.into_iter().filter(|&(_, n)| n > 1) {
            let most = out.entry(key).or_insert(n);
            *most = n.max(*most);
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
fn expression_cases<'a>(switch: Node, src: &'a str) -> HashMap<(What, &'a str), usize> {
    let mut counts = HashMap::new();
    let mut c = switch.walk();
    for list in switch
        .named_children(&mut c)
        .filter(|n| n.kind() == "expression_case")
        .filter_map(|n| n.child_by_field_name("value"))
    {
        let mut c = list.walk();
        for key in list.named_children(&mut c).filter_map(|e| case_key(e, src)) {
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    counts
}

/// The types directly in a type switch.
fn type_cases<'a>(switch: Node, src: &'a str) -> HashMap<(What, &'a str), usize> {
    let mut counts = HashMap::new();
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
            *counts.entry((What::Type, ty)).or_insert(0) += 1;
        }
    }
    counts
}

/// What to count `expr` as: a literal or a name. Anything else may differ
/// from one evaluation to the next, so it doesn't count.
fn case_key<'a>(expr: Node, src: &'a str) -> Option<(What, &'a str)> {
    let what = match expr.kind() {
        "int_literal"
        | "float_literal"
        | "rune_literal"
        | "interpreted_string_literal"
        | "raw_string_literal" => What::Constant,
        "unary_expression" => {
            let sign = expr.child_by_field_name("operator")?.kind();
            let number = expr.child_by_field_name("operand")?.kind();
            if !matches!(sign, "-" | "+") || !matches!(number, "int_literal" | "float_literal") {
                return None;
            }
            What::Constant
        }
        "identifier" => What::Name,
        "selector_expression" => {
            let mut operand = expr.child_by_field_name("operand")?;
            while operand.kind() == "selector_expression" {
                operand = operand.child_by_field_name("operand")?;
            }
            if operand.kind() != "identifier" {
                return None;
            }
            What::Name
        }
        _ => return None,
    };
    Some((what, src.get(expr.byte_range())?))
}
