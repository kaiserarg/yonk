//! Merge of one unit both sides changed, where one side changed the
//! definition's header line (renamed it, changed its signature) and the other
//! edited the code right after it (the first body line). A plain line merge
//! sees two adjacent changes and conflicts, like git does.
//!
//! Here each version is split right after its header line (the line defining
//! the unit's name on that side) into a *head* (leading blank lines,
//! comments, decorators and the header line) and a *body* (everything after
//! it). The heads are line-merged and the bodies are line-merged; only when
//! both merge cleanly is the result their concatenation.
//!
//! Splitting at the header is only done when exactly one side changed the
//! header line and the other side's header line is base's byte for byte, so
//! the split points line up. A guard keeps it from hiding a semantic clash
//! the adjacency conflict would have shown: when an identifier appears in
//! the header on only one of base and the changed side (the old or new name,
//! a removed, renamed or added parameter, a new type), and a body line the
//! other side added uses it, the split is refused and the caller keeps the
//! conflict. That catches a recursive call to the old name, or a new use of
//! a parameter the signature change dropped. Callers elsewhere in the file
//! are left to the result validation (`crate::validate`), which rejects a
//! merge that leaves a use of the old name, and to the semantic checks.

use std::collections::HashSet;

use super::{defines, line, line_merge, mentions};

/// Merge `texts` (base, ours, theirs) of one unit whose definition is named
/// `names` (each side's short name). `Some` only for a clean result where
/// exactly one side changed the header line; `None` otherwise.
pub(super) fn merge(
    texts: [&str; 3],
    names: [&str; 3],
    opts: &line::MergeOptions,
) -> Option<String> {
    let [b, o, t] = [0, 1, 2].map(|i| split(texts[i], names[i]));
    let ((bh, bb), (oh, ob), (th, tb)) = (b?, o?, t?);
    let [bl, ol, tl] = [bh, oh, th].map(last_line);
    let (changed, other_body) = match (ol != bl, tl != bl) {
        (true, false) => (ol, tb),
        (false, true) => (tl, ob),
        _ => return None,
    };
    let (was, now) = (idents(bl), idents(changed));
    let touched: HashSet<&str> = was.symmetric_difference(&now).copied().collect();
    let base_lines: HashSet<&str> = bb.lines().map(str::trim).collect();
    let clash = other_body
        .lines()
        .filter(|l| !base_lines.contains(l.trim()))
        .any(|l| touched.iter().any(|w| mentions(l, w)));
    if clash {
        return None;
    }
    let head = line_merge(bh, oh, th, opts);
    if !head.is_clean() {
        return None;
    }
    let body = line_merge(bb, ob, tb, opts);
    if !body.is_clean() {
        return None;
    }
    let mut out = head.text;
    out.push_str(&body.text);
    Some(out)
}

/// `text` split right after its header line: the first line, not a comment
/// or decorator, that defines `name`, else the first that mentions it
/// (`class C {`). `None` when there is no such line or it is the last line
/// without a newline (no body to split off).
fn split<'a>(text: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    if name.is_empty() {
        return None;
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
    Some((&text[..end], &text[end..]))
}

/// A comment or decorator line: may sit in front of a definition's header.
fn annotation(line: &str) -> bool {
    let l = line.trim_start();
    ["#", "//", "/*", "*", "@"].iter().any(|p| l.starts_with(p))
}

/// The last line of `head` (its header line), without the newline.
fn last_line(head: &str) -> &str {
    head.trim_end_matches(['\n', '\r'])
        .rsplit('\n')
        .next()
        .unwrap_or("")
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
                "both changed the header line",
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
            assert_eq!(merge([base, ours, theirs], *names, &opts()), None, "{why}");
        }
    }

    #[test]
    fn heads_merge_too() {
        // A comment edited on one side above a header the other renamed.
        let base = "# Identity.\n\ndef f(x):\n    return x\n";
        let ours = "# Successor.\n\ndef f(x):\n    return x + 1\n";
        let theirs = "# Identity.\n\ndef g(x):\n    return x\n";
        let got = merge([base, ours, theirs], ["f", "f", "g"], &opts());
        assert_eq!(
            got.as_deref(),
            Some("# Successor.\n\ndef g(x):\n    return x + 1\n")
        );
    }

    #[test]
    fn split_skips_comments_naming_the_function() {
        let text = "// scale(v, f) scales v\nfunction scale(v, f) {\n  return v * f;\n}\n";
        let (head, body) = split(text, "scale").unwrap();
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
}
