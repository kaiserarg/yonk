//! Resolve adjacent signature and body edits by line-merging the head
//! (including leading comments) and body independently. Both must merge
//! cleanly. For Go functions and methods the signature runs from the
//! declaration through the line opening its body, even across multiple
//! lines. Other definitions use the single line defining the name.
//!
//! Exactly one signature may change. Refuse the split if the other side
//! adds a use of an identifier gained or lost by the signature change,
//! such as a dropped parameter or the old name in a recursive call.
//!
//! When the signature change is to a Go result list, every `return` and every
//! recursive call must fit the new list, and the changed side only fixed the
//! ones it saw. So also refuse the split if the other side adds a line inside
//! one of the function's own `return` statements, adds a mention of the
//! function, or has a `return` that changed owner: one kept from the base
//! that is the function's own in only one of the two versions, because a
//! closure around it came or went. Whether a new `return` would happen to fit
//! is not judged.
//!
//! An import block has no signature. Its unit is called `import`, a word that
//! is in each of its statements, so the line taken for one is whichever
//! statement comes first in that version. When a side deleted the first
//! statement, its heads and bodies no longer hold the same statements, and the
//! two merges can each keep a line that a side deleted. So for imports the
//! result must also hold every line as often as the two sides' edits add up to
//! (see [`edits_kept`]).

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use tree_sitter::{Node, Point};

use crate::parse::{named_children, parse_with_tree};
use crate::{EntityKind, Language};

use super::{defines, line, line_merge, mentions};

/// Merge `texts` (base, ours, theirs) of one unit whose definition is named
/// `names` (each side's short name). `Some` only for a clean result where
/// exactly one side changed the signature; `None` otherwise.
pub(super) fn merge(
    texts: [&str; 3],
    names: [&str; 3],
    lang: Language,
    kind: EntityKind,
    opts: &line::MergeOptions,
) -> Option<String> {
    let go_decl = match (lang, kind) {
        (Language::Go, EntityKind::Function) => Some("function_declaration"),
        (Language::Go, EntityKind::Method) => Some("method_declaration"),
        _ => None,
    };
    let [b, o, t] = [0, 1, 2].map(|i| split(texts[i], names[i], go_decl));
    let (b, o, t) = (b?, o?, t?);
    let (changed, other) = match (o.signature != b.signature, t.signature != b.signature) {
        (true, false) => (&o, &t),
        (false, true) => (&t, &o),
        _ => return None,
    };
    let new_results = changed.results != b.results;
    let (was, now) = (idents(b.signature), idents(changed.signature));
    let touched: HashSet<&str> = was.symmetric_difference(&now).copied().collect();
    let uses_changed = |l: &str| touched.iter().any(|w| mentions(l, w));
    // Judge added lines by the merge's own diff, not by their text: a second
    // or moved copy of a base line can introduce a new use too.
    let lines: Vec<_> = other.body.split_inclusive('\n').collect();
    // Added lines the new result list may not fit. The other side kept the
    // base's signature, so a call to itself uses the base's name.
    let old_results =
        |i: usize| other.returns.iter().any(|r| spans(r, i)) || mentions(lines[i], names[0]);
    let hunks = line::diff_hunks(b.body, other.body, opts.diff_algorithm);
    let clash = hunks
        .iter()
        .flat_map(|(_, added)| added.clone())
        .any(|i| uses_changed(lines[i]) || (new_results && old_results(i)));
    if clash || (new_results && !same_returns(&b.returns, &other.returns, &hunks)) {
        return None;
    }
    let head = line_merge(b.head, o.head, t.head, opts);
    if !head.is_clean() {
        return None;
    }
    let body = line_merge(b.body, o.body, t.body, opts);
    if !body.is_clean() {
        return None;
    }
    let mut out = head.text;
    out.push_str(&body.text);
    (kind != EntityKind::Import || edits_kept(texts, &out)).then_some(out)
}

/// Whether `merged` has each non-blank line of `texts` (base, ours, theirs) as
/// often as a 3-way merge would: as often as the side that changed its count,
/// or as both sides when they agree. False when the sides changed the count of
/// one line differently.
fn edits_kept(texts: [&str; 3], merged: &str) -> bool {
    let mut counts: HashMap<&str, [usize; 4]> = HashMap::new();
    for (i, text) in [texts[0], texts[1], texts[2], merged].iter().enumerate() {
        for l in text.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
            counts.entry(l).or_default()[i] += 1;
        }
    }
    counts.values().all(|&[b, o, t, n]| {
        if o == b {
            n == t
        } else {
            n == o && (t == b || t == o)
        }
    })
}

struct Split<'a> {
    head: &'a str,
    signature: &'a str,
    body: &'a str,
    /// A Go declaration's result list as written; empty if it has none, and
    /// for other languages.
    results: &'a str,
    /// Where in `body` each of a Go function's own `return`s starts and ends;
    /// empty for other languages.
    returns: Vec<Range<Point>>,
}

fn split<'a>(text: &'a str, name: &str, go_decl: Option<&str>) -> Option<Split<'a>> {
    if name.is_empty() {
        return None;
    }
    if let Some(kind) = go_decl {
        let parsed = parse_with_tree(Language::Go, text).ok()?;
        let mut matches = named_children(parsed.tree.root_node())
            .into_iter()
            .filter(|node| {
                node.kind() == kind
                    && node
                        .child_by_field_name("name")
                        .and_then(|n| text.get(n.byte_range()))
                        == Some(name)
            });
        let decl = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let block = decl.child_by_field_name("body")?;
        let after = text.get(block.start_byte()..)?.strip_prefix('{')?;
        let (rest, body) = after.split_once('\n')?;
        if !rest.trim().is_empty() {
            return None;
        }
        let head = text.get(..text.len() - body.len())?;
        let signature = head.get(decl.start_byte()..)?;
        let results = match decl.child_by_field_name("result") {
            Some(node) => text.get(node.byte_range())?,
            None => "",
        };
        return Some(Split {
            head,
            signature,
            body,
            results,
            returns: own_returns(block, head.matches('\n').count())?,
        });
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let h = lines
        .iter()
        .position(|l| !annotation(l) && defines(l, name))
        .or_else(|| {
            lines
                .iter()
                .position(|l| !annotation(l) && mentions(l, name))
        })?;
    if !lines[h].ends_with('\n') {
        return None;
    }
    let end: usize = lines[..=h].iter().map(|l| l.len()).sum();
    Some(Split {
        head: &text[..end],
        signature: lines[h].trim_end_matches(['\n', '\r']),
        body: &text[end..],
        results: "",
        returns: Vec::new(),
    })
}

/// Where each `return` in the Go function body `block` starts and ends, with
/// rows counted from `first`. A closure's `return`s are its own, so they are
/// left out.
fn own_returns(block: Node, first: usize) -> Option<Vec<Range<Point>>> {
    let shift = |p: Point| Some(Point::new(p.row.checked_sub(first)?, p.column));
    let mut returns = Vec::new();
    let mut stack = vec![block];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "func_literal" => {}
            "return_statement" => {
                returns.push(shift(node.start_position())?..shift(node.end_position())?);
            }
            _ => stack.extend(named_children(node)),
        }
    }
    Some(returns)
}

/// Whether line `row` holds any part of the statement at `at`.
fn spans(at: &Range<Point>, row: usize) -> bool {
    (at.start.row..=at.end.row).contains(&row)
}

/// Whether every `return` of `other` is also one of `base`, and every one of
/// `base` whose first line `other` kept is still one of `other`. `hunks` is
/// the diff from base to other; no line it adds may be inside `other`'s
/// `return`s.
fn same_returns(
    base: &[Range<Point>],
    other: &[Range<Point>],
    hunks: &[(Range<usize>, Range<usize>)],
) -> bool {
    // The base line that a line `other` kept came from.
    let origin = |row: usize| match hunks.iter().rfind(|(_, new)| new.end <= row) {
        Some((old, new)) => old.end + (row - new.end),
        None => row,
    };
    let from_base = |r: &Range<Point>| {
        let back = |p: Point| Point::new(origin(p.row), p.column);
        base.contains(&(back(r.start)..back(r.end)))
    };
    let kept = base
        .iter()
        .filter(|r| !hunks.iter().any(|(old, _)| old.contains(&r.start.row)))
        .count();
    // Different `return`s of `other` come from different ones of `base`, so
    // equal counts mean none of the kept ones is missing.
    other.len() == kept && other.iter().all(from_base)
}

/// A comment or decorator line: may sit in front of a definition's header.
fn annotation(line: &str) -> bool {
    let l = line.trim_start();
    ["#", "//", "/*", "*", "@"].iter().any(|p| l.starts_with(p))
}

/// The identifiers in `line` (words not starting with a digit).
fn idents(line: &str) -> HashSet<&str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| w.chars().next().is_some_and(|c| !c.is_ascii_digit()))
        .collect()
}

#[cfg(test)]
mod tests {

    use super::*;

    fn opts() -> line::MergeOptions {
        line::MergeOptions::default()
    }

    #[test]
    fn rename_apart_from_first_body_line() {
        let base = "def scale(v, f):\n    r = v * f\n    return r\n";
        let ours = "def multiply_by(v, f):\n    r = v * f\n    return r\n";
        let theirs = "def scale(v, f):\n    r = round(v * f)\n    return r\n";
        let got = merge(
            [base, ours, theirs],
            ["scale", "multiply_by", "scale"],
            Language::Python,
            EntityKind::Function,
            &opts(),
        );
        assert_eq!(
            got.as_deref(),
            Some("def multiply_by(v, f):\n    r = round(v * f)\n    return r\n")
        );
        // Mirrored: theirs renames, ours edits.
        let got = merge(
            [base, theirs, ours],
            ["scale", "scale", "multiply_by"],
            Language::Python,
            EntityKind::Function,
            &opts(),
        );
        assert_eq!(
            got.as_deref(),
            Some("def multiply_by(v, f):\n    r = round(v * f)\n    return r\n")
        );
    }

    #[test]
    fn refuses_what_it_should_not_merge() {
        let base = "def scale(v, f):\n    r = v * f\n    return r\n";
        let renamed = "def multiply_by(v, f):\n    r = v * f\n    return r\n";
        let dropped = "def scale(v):\n    r = v * 2\n    return r\n";
        // (ours, theirs, names, why)
        let cases: &[(&str, &str, [&str; 3], &str)] = &[
            (
                renamed,
                "def scale(v, f):\n    r = scale(v, 1) * f\n    return r\n",
                ["scale", "multiply_by", "scale"],
                "theirs' new line calls the old name",
            ),
            (
                "def scale(v):\n    r = v * f\n    return r\n",
                "def scale(v, f):\n    r = v * f + f\n    return r\n",
                ["scale"; 3],
                "theirs' new line uses the dropped parameter",
            ),
            (
                dropped,
                "def scale(v, f):\n    r = v * f + 1\n    return r\n",
                ["scale"; 3],
                "both edited the first body line",
            ),
            (
                renamed,
                "def scale(v, g):\n    r = v * g\n    return r\n",
                ["scale", "multiply_by", "scale"],
                "both changed the signature",
            ),
            (
                "def scale(v, f): return v * f\n",
                "def scale(v, f): return v + f\n",
                ["scale"; 3],
                "one-line definition, no body",
            ),
            (
                renamed,
                "def scale(v, f):\n    r = v * f\n    return r\n",
                ["", "multiply_by", "scale"],
                "no name to find the header by",
            ),
        ];
        for (ours, theirs, names, why) in cases {
            assert_eq!(
                merge(
                    [base, ours, theirs],
                    *names,
                    Language::Python,
                    EntityKind::Function,
                    &opts()
                ),
                None,
                "{why}"
            );
        }
    }

    /// The other side adds a second copy of a base line using the dropped
    /// parameter, or moves that line: the text is not new, the use is.
    #[test]
    fn refuses_a_copied_or_moved_use_of_a_dropped_parameter() {
        let py = "def f(a, b):\n    x = a + 1\n    y = x * 2\n    log(b)\n    return y\n";
        let ts =
            "function f(a, b) {\n    x = a + 1;\n    y = x * 2;\n    log(b);\n    return y;\n}\n";
        for (lang, base, log) in [
            (Language::Python, py, "    log(b)\n"),
            (Language::TypeScript, ts, "    log(b);\n"),
        ] {
            let dropped = base.replace("(a, b)", "(a)").replace(log, "");
            let copied = base.replace("    x =", &format!("{log}    x ="));
            let moved = base
                .replace(log, "")
                .replace("    x =", &format!("{log}    x ="));
            for edit in [&copied, &moved] {
                for (o, t) in [(&dropped, edit), (edit, &dropped)] {
                    let got = merge([base, o, t], ["f"; 3], lang, EntityKind::Function, &opts());
                    assert_eq!(got, None, "{o} vs {t}");
                }
            }
        }
    }

    /// Every added line counts, not only those next to the signature.
    #[test]
    fn refuses_a_stale_use_far_from_the_signature() {
        let base = "def f(a, b):\n    x = 1\n    y = 2\n    z = 3\n    return z\n";
        let edit = base
            .replace("    x = 1\n", "    w = 0\n    x = 1\n")
            .replace("z = 3", "z = f(b, 3)");
        for (changed, name) in [
            (base.replace("(a, b)", "(a)"), "f"),
            (base.replace("(a, b)", "(a, c)"), "f"),
            (base.replace("def f", "def g"), "g"),
        ] {
            for (o, t, names) in [
                (&changed, &edit, ["f", name, "f"]),
                (&edit, &changed, ["f", "f", name]),
            ] {
                let got = merge(
                    [base, o, t],
                    names,
                    Language::Python,
                    EntityKind::Function,
                    &opts(),
                );
                assert_eq!(got, None, "{o} vs {t}");
            }
        }
    }

    #[test]
    fn heads_merge_too() {
        // A comment edited on one side above a header the other renamed.
        let base = "# Identity.\n\ndef f(x):\n    return x\n";
        let ours = "# Successor.\n\ndef f(x):\n    return x + 1\n";
        let theirs = "# Identity.\n\ndef g(x):\n    return x\n";
        let got = merge(
            [base, ours, theirs],
            ["f", "f", "g"],
            Language::Python,
            EntityKind::Function,
            &opts(),
        );
        assert_eq!(
            got.as_deref(),
            Some("# Successor.\n\ndef g(x):\n    return x + 1\n")
        );
    }

    #[test]
    fn split_skips_comments_naming_the_function() {
        let text = "// scale(v, f) scales v\nfunction scale(v, f) {\n  return v * f;\n}\n";
        let Split { head, body, .. } = split(text, "scale", None).unwrap();
        assert!(head.ends_with("function scale(v, f) {\n"));
        assert_eq!(body, "  return v * f;\n}\n");
    }

    /// End to end: a rename merges apart from a body edit. When the body
    /// side also adds a caller of the old name elsewhere in the file, the
    /// result-validation pass rejects the otherwise clean merge (unresolved
    /// name) and git's conflicted line merge is returned instead; an edit
    /// calling the old name inside the renamed function itself stays a
    /// conflict too.
    #[test]
    fn rename_against_body_edit_end_to_end() {
        use crate::merge::{merge_files_report, FallbackReason, MergeStrategy, Rejection};
        use crate::{MergeOptions, MergeOutcome};
        use std::path::Path;

        let base = "export function scale(v: number, f: number): number {\n  const r = v * f;\n  return r;\n}\n\nexport function neg(a: number): number {\n  return -a;\n}\n";
        let renamed = base.replace("function scale(", "function multiplyBy(");
        let edited = base.replace("const r = v * f;", "const r = Math.round(v * f);");
        let run = |ours: &str, theirs: &str| {
            merge_files_report(
                Path::new("f.ts"),
                base,
                ours,
                theirs,
                &MergeOptions::default(),
            )
            .expect("merge never errors")
        };

        // Rename against a first-body-line edit, either direction: clean.
        for (o, t) in [(&renamed, &edited), (&edited, &renamed)] {
            let r = run(o, t);
            let MergeOutcome::Clean(merged) = &r.outcome else {
                panic!("rename vs body edit should merge cleanly: {:?}", r.strategy);
            };
            assert!(merged.contains(
                "function multiplyBy(v: number, f: number): number {\n  const r = Math.round(v * f);"
            ));
            assert_eq!(merged.matches("function ").count(), 2, "{merged}");
        }

        // The body side also starts calling `scale` from `neg`: the merge
        // would leave a call to a name that no longer exists, so validation
        // rejects it and the conflict is kept.
        let theirs = edited.replace("return -a;", "return -scale(a, 1);");
        for (o, t) in [(renamed.as_str(), theirs.as_str()), (&theirs, &renamed)] {
            let r = run(o, t);
            assert!(
                matches!(r.outcome, MergeOutcome::Conflict { .. }),
                "a new caller of the old name must not merge cleanly"
            );
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::InvalidResult(Rejection::UnresolvedName))
            );
        }

        // Theirs' edit to the first body line calls the old name.
        let theirs = base.replace("const r = v * f;", "const r = scale(v, 1) * f;");
        assert!(matches!(
            run(&renamed, &theirs).outcome,
            MergeOutcome::Conflict { .. }
        ));
    }

    fn assert_go_merge(base: &str, signature: &str, edit: &str, expected: &str) {
        for (ours, theirs) in [(signature, edit), (edit, signature)] {
            assert!(!line_merge(base, ours, theirs, &opts()).is_clean());
            let report = crate::merge::merge_files_report(
                std::path::Path::new("engine.go"),
                base,
                ours,
                theirs,
                &crate::MergeOptions::default(),
            )
            .unwrap();
            let crate::MergeOutcome::Clean(text) = report.outcome else {
                panic!("expected a clean Go merge: {:?}", report.strategy);
            };
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn extend_floats_signature_and_early_return() {
        macro_rules! fixture {
            ($side:literal) => {
                include_str!(concat!(
                    "../../../../tests/fixtures/go_multiline_signature_body_insert/",
                    $side,
                    ".go"
                ))
            };
        }
        assert_go_merge(
            fixture!("base"),
            fixture!("ours"),
            fixture!("theirs"),
            fixture!("expected"),
        );
    }

    #[test]
    fn multiline_method_preserves_crlf_and_ignores_embedded_braces() {
        let base = "package p\n\n// F handles { values.\nfunc (r R) F(\n\tx struct { V int `tag:\"{\"` }, // {\n) any {\n\twork(x)\n\treturn nil\n}\n".replace('\n', "\r\n");
        let changed = base.replace(") any {", "\tlimit int,\r\n) error {");
        let insert = |s: &str| s.replace("work(x)", "check(x)\r\n\twork(x)");
        assert_go_merge(&base, &changed, &insert(&base), &insert(&changed));
        let parts = split(&base, "F", Some("method_declaration")).unwrap();
        assert!(parts.signature.starts_with("func (r R)"));
        assert_eq!(parts.body, "\twork(x)\r\n\treturn nil\r\n}\r\n");
    }

    #[test]
    fn go_refuses_ambiguous_or_incomplete_boundaries() {
        for src in [
            "func f() {}\n",
            "func f() { work()\n}\n",
            "func f()",
            "func f() {",
            "func f( {\n}\n",
            "func g() {\n}\n",
            "func f() {\n}\nfunc f() {\n}\n",
        ] {
            assert!(
                split(src, "f", Some("function_declaration")).is_none(),
                "{src}"
            );
        }
    }

    #[test]
    fn go_refuses_signature_clashes_and_competing_inserts() {
        let base = "func f(\n\tx int,\n) {\n\twork()\n\tuse(x)\n}\n";
        let changed = base.replace("x int", "y int").replace("use(x)", "use(y)");
        let insert = |s: &str, code: &str| s.replace("work()", &format!("{code}\n\twork()"));
        let dropped = "func f() {\n\twork()\n}\n".to_owned();
        for (a, b) in [
            (changed.clone(), base.replace("x int", "z int")),
            (dropped, insert(base, "log(x)")),
            (changed.clone(), insert(base, "use(x)")),
            (changed.clone(), base.replace("work()", "work(x)")),
            (changed.clone(), insert(base, "use(y)")),
            (insert(&changed, "first()"), insert(base, "second()")),
        ] {
            for (o, t) in [(&a, &b), (&b, &a)] {
                assert_eq!(
                    merge(
                        [base, o, t],
                        ["f"; 3],
                        Language::Go,
                        EntityKind::Function,
                        &opts()
                    ),
                    None,
                    "{o} vs {t}"
                );
            }
        }
    }
}
