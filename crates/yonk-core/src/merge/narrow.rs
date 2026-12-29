//! Narrow a conflict between two units to the lines that differ (bead
//! yonk-h5zr).
//!
//! Where the entity merge leaves a unit in conflict as a whole (added on
//! both sides with different bodies, or forced to conflict by a semantic
//! check), the block used to hold both whole units. Git's line merge shows
//! only the lines that differ, so a long function that both sides added
//! with one line apart cost far more tokens to resolve with Yonk than with
//! git (bench/e2e, prometheus `f6beddd492fd`: one 1-line hunk against one
//! 60-line hunk per side).
//!
//! Here the block is narrowed, and only ever losslessly: taking ours in
//! every block gives back ours' whole unit, taking theirs gives theirs',
//! and every line outside the blocks is in both sides (and, in a block
//! that shows the base, in the base too). So narrowing never resolves
//! anything; it only stops repeating shared lines.
//!
//! - `merge` style (no base shown): ours and theirs are line-merged as two
//!   insertions into nothing, the way git merges a file both sides added.
//!   Git's refinement then splits the block where they share lines and
//!   joins blocks a few lines apart, as `opts.level` asks.
//! - `diff3` and `zdiff3`: the base section must stay the base of what the
//!   block replaces, so only lines shared at the start and the end are
//!   moved out: by ours and theirs when the base is empty (a unit both
//!   sides added), else by all three.
//!
//! A side that is empty (a delete against a change) shares nothing with
//! the other, so its block stays whole: `None`, and the caller writes it.
//! That block can't be narrowed losslessly at all (bead yonk-pl0z): every
//! line outside a block must be in the empty side, so there is none, and
//! taking the changed side (or, in diff3, the base) in every block must
//! give its whole unit, so each section already holds only what it must.
//! Splitting it into blocks around the changed lines would only add
//! markers, and leaving the unchanged lines out would make taking the
//! delete keep them: a wrong resolution, never acceptable. It also costs
//! no more than git's: git's line merge deletes the whole unit as one hunk
//! on that side, which overlaps the change, so its block covers the whole
//! unit too (`a_delete_against_a_change_costs_no_more_than_git`).

use super::{line_merge, whole_conflict};
use crate::line::{self, ConflictStyle};

/// The narrowed conflict text and its number of blocks, or `None` when the
/// whole-unit block can't be narrowed. Never clean: a result without a
/// block is `None` too.
pub(super) fn narrow(
    opts: &line::MergeOptions,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Option<line::LineMerge> {
    if ours.is_empty() || theirs.is_empty() || ours == theirs {
        return None;
    }
    let m = match opts.style {
        ConflictStyle::Merge => line_merge("", ours, theirs, opts),
        ConflictStyle::Diff3 | ConflictStyle::Zdiff3 => trimmed(opts, base, ours, theirs)?,
    };
    (m.conflicts > 0).then_some(m)
}

/// One block with the lines shared at the start and the end moved out of
/// it; `None` when there are none.
fn trimmed(
    opts: &line::MergeOptions,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Option<line::LineMerge> {
    let b: Vec<&str> = base.split_inclusive('\n').collect();
    let o: Vec<&str> = ours.split_inclusive('\n').collect();
    let t: Vec<&str> = theirs.split_inclusive('\n').collect();
    // Line `i` from the start (or the end) is shared when ours and theirs
    // hold it and so does the base, unless the base is empty.
    let shared = |x: Option<&&str>, y: Option<&&str>, z: Option<&&str>| match (x, y) {
        (Some(x), Some(y)) => x == y && (b.is_empty() || z == Some(x)),
        _ => false,
    };
    let mut head = 0;
    while shared(o.get(head), t.get(head), b.get(head)) {
        head += 1;
    }
    // The tail never reaches into the head, in any of the three.
    let room = |n: usize| n - head.min(n);
    let max_tail = if b.is_empty() {
        room(o.len()).min(room(t.len()))
    } else {
        room(o.len()).min(room(t.len())).min(room(b.len()))
    };
    let mut tail = 0;
    while tail < max_tail {
        let (x, y, z) = (back(&o, tail), back(&t, tail), back(&b, tail));
        if !shared(x, y, z) {
            break;
        }
        tail += 1;
    }
    if head == 0 && tail == 0 {
        return None;
    }
    let mid = |v: &[&str]| -> String {
        if v.is_empty() {
            return String::new();
        }
        v[head..v.len() - tail].concat()
    };
    let mut text = String::with_capacity(ours.len() + theirs.len() + base.len() + 64);
    text.extend(o[..head].iter().copied());
    whole_conflict(&mut text, opts, &mid(&b), &mid(&o), &mid(&t));
    text.extend(o[o.len() - tail..].iter().copied());
    Some(line::LineMerge { text, conflicts: 1 })
}

/// Line `k` from the end of `v`.
fn back<'a, 'b>(v: &'b [&'a str], k: usize) -> Option<&'b &'a str> {
    v.len().checked_sub(k + 1).and_then(|i| v.get(i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(style: ConflictStyle) -> line::MergeOptions {
        line::MergeOptions {
            style,
            ..line::MergeOptions::default()
        }
    }

    /// Resolve every block of `text` to one side: 0 ours, 1 base, 2 theirs.
    fn pick(text: &str, side: usize) -> String {
        let mut out = String::new();
        // None: outside a block; Some(s): inside section s.
        let mut at: Option<usize> = None;
        for l in text.split_inclusive('\n') {
            let m = l.trim_end_matches(['\n', '\r']);
            match m.get(..7) {
                Some("<<<<<<<") => at = Some(0),
                Some("|||||||") => at = Some(1),
                Some("=======") if m.len() == 7 => at = Some(2),
                Some(">>>>>>>") => at = None,
                _ => match at {
                    None => out.push_str(l),
                    Some(s) if s == side => out.push_str(l),
                    Some(_) => {}
                },
            }
        }
        out
    }

    fn func(line: &str) -> String {
        let mut s = String::from("\nfunc TestX(t *testing.T) {\n");
        for i in 0..20 {
            s.push_str(&format!("\tstep{i}()\n"));
        }
        s.push_str(line);
        for i in 20..40 {
            s.push_str(&format!("\tstep{i}()\n"));
        }
        s.push_str("}\n");
        s
    }

    #[test]
    fn narrowing_is_lossless_in_every_style() {
        let base_unit = func("\tp := parser.NewParser(parser.Options{})\n");
        let ours = func("\tp := parser.NewParser(parser.Options{EnableUTF8: true})\n");
        let theirs = func("\tp := parser.NewParser(parser.Options{Strict: true})\n");
        // (base, ours, theirs): added on both sides; changed on both sides;
        // one side's last line has no newline; sides that share nothing.
        let cases: Vec<(String, String, String)> = vec![
            (String::new(), ours.clone(), theirs.clone()),
            (base_unit.clone(), ours.clone(), theirs.clone()),
            (
                String::new(),
                ours.trim_end().to_owned(),
                theirs.trim_end().to_owned(),
            ),
            (String::new(), "a\nb\n".into(), "c\nd\n".into()),
            (String::new(), "x\n".into(), "x\ny\n".into()),
            (String::new(), "y\nx\n".into(), "x\n".into()),
            ("k\n".into(), "k\nx\n".into(), "k\n".into()),
            // Lines ours and theirs share but the base lacks, at the start
            // and at the end: moving them out would change the base.
            ("k\n".into(), "j\na\n".into(), "j\nb\n".into()),
            ("k\n".into(), "a\nj\n".into(), "b\nj\n".into()),
        ];
        for style in [
            ConflictStyle::Merge,
            ConflictStyle::Diff3,
            ConflictStyle::Zdiff3,
        ] {
            for (b, o, t) in &cases {
                let Some(m) = narrow(&opts(style), b, o, t) else {
                    continue;
                };
                assert!(m.conflicts > 0, "{style:?} {o:?} {t:?}");
                // Close the last line as the caller's next push would.
                let close = |s: &str| {
                    let mut s = s.to_owned();
                    if !s.ends_with('\n') {
                        s.push('\n');
                    }
                    s
                };
                assert_eq!(close(&pick(&m.text, 0)), close(o), "{style:?}\n{}", m.text);
                assert_eq!(close(&pick(&m.text, 2)), close(t), "{style:?}\n{}", m.text);
                if style != ConflictStyle::Merge && !b.is_empty() {
                    assert_eq!(pick(&m.text, 1), *b, "{style:?}\n{}", m.text);
                }
            }
        }
    }

    #[test]
    fn a_one_line_difference_is_a_one_line_block() {
        let ours = func("\tp := parser.NewParser(parser.Options{EnableUTF8: true})\n");
        let theirs = func("\tp := parser.NewParser(parser.Options{})\n");
        for style in [
            ConflictStyle::Merge,
            ConflictStyle::Diff3,
            ConflictStyle::Zdiff3,
        ] {
            let m = narrow(&opts(style), "", &ours, &theirs).expect("narrowed");
            assert_eq!(m.conflicts, 1, "{style:?}");
            let block_lines = m
                .text
                .lines()
                .skip_while(|l| !l.starts_with("<<<<<<<"))
                .take_while(|l| !l.starts_with(">>>>>>>"))
                .count();
            // `<<<`, ours, (`|||`,) `===`, theirs.
            let want = if style == ConflictStyle::Merge { 4 } else { 5 };
            assert_eq!(block_lines, want, "{style:?}\n{}", m.text);
            // Far smaller than both whole units.
            assert!(m.text.len() < ours.len() + 200, "{style:?}");
        }
    }

    #[test]
    fn what_cannot_narrow_is_left_whole() {
        let o = opts(ConflictStyle::Merge);
        let d = opts(ConflictStyle::Diff3);
        // A delete against a change: one side is empty.
        assert!(narrow(&o, "a\n", "a\nb\n", "").is_none());
        assert!(narrow(&d, "a\n", "", "a\nb\n").is_none());
        // Identical sides: nothing to conflict over.
        assert!(narrow(&o, "", "a\n", "a\n").is_none());
        // diff3: nothing shared at either end by all three.
        assert!(narrow(&d, "x\n", "a\nb\n", "a\nc\n").is_none());
        assert!(narrow(&d, "", "a\nb\n", "c\nd\n").is_none());
    }

    /// The bench/e2e case (prometheus `f6beddd492fd`,
    /// `promql/engine_test.go`): both sides added one long test function
    /// that differs in one line. Through the whole merge, Yonk's conflict
    /// costs no more than git's line merge of the file, in every style.
    #[test]
    fn a_function_added_on_both_sides_costs_no_more_than_git() {
        use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};
        use std::path::Path;
        let base = "package promql\n\nfunc TestA(t *testing.T) {\n\trun()\n}\n";
        let with = |l: &str| format!("{base}{}", func(l));
        let ours = with("\tp := parser.NewParser(parser.Options{EnableUnquotedUTF8Names: true})\n");
        let theirs = with("\tp := parser.NewParser(parser.Options{})\n");
        for style in [
            ConflictStyle::Merge,
            ConflictStyle::Diff3,
            ConflictStyle::Zdiff3,
        ] {
            let opts = MergeOptions {
                line: opts(style),
                ..MergeOptions::default()
            };
            let r = merge_files_report(Path::new("engine_test.go"), base, &ours, &theirs, &opts)
                .expect("never errors");
            let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                panic!("{style:?}: a real conflict must stay: {:?}", r.outcome);
            };
            assert_eq!(*conflicts, 1, "{style:?}\n{merged}");
            assert_eq!(r.strategy, MergeStrategy::Entity, "{style:?}");
            let git = line::merge_lines_with_options(
                base,
                &ours,
                &theirs,
                &line::Labels::default(),
                &opts.line,
            );
            assert!(!git.is_clean());
            assert!(merged.len() <= git.text.len(), "{style:?}\n{merged}");
            assert_eq!(pick(merged, 0), ours, "{style:?}");
            assert_eq!(pick(merged, 2), theirs, "{style:?}");
        }
    }

    /// A delete against a change (bead yonk-pl0z): the block is whole, no
    /// larger than git's, and lossless, in every style and both directions.
    #[test]
    fn a_delete_against_a_change_costs_no_more_than_git() {
        use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};
        use std::path::Path;
        // (path, base, deleted, changed): the middle unit is deleted on one
        // side and has one line changed on the other.
        let cases = [
            (
                "f.py",
                "def f():\n    return 1\n\n\ndef g():\n    a = 1\n    b = 2\n    c = 3\n    return a\n\n\ndef h():\n    return 3\n",
                "def f():\n    return 1\n\n\ndef h():\n    return 3\n",
                "def f():\n    return 1\n\n\ndef g():\n    a = 1\n    b = 5\n    c = 3\n    return a\n\n\ndef h():\n    return 3\n",
            ),
            (
                "a.ts",
                "function f() {\n  return 1;\n}\n\n// g doc\nfunction g() {\n  const a = 1;\n  return a;\n}\n\nfunction h() {\n  return 2;\n}\n",
                "function f() {\n  return 1;\n}\n\nfunction h() {\n  return 2;\n}\n",
                "function f() {\n  return 1;\n}\n\n// g doc\nfunction g() {\n  const a = 7;\n  return a;\n}\n\nfunction h() {\n  return 2;\n}\n",
            ),
            (
                "m.go",
                "package m\n\nfunc F() int {\n\treturn 1\n}\n\nfunc G() int {\n\tx := 1\n\ty := 2\n\treturn x + y\n}\n\nfunc H() int {\n\treturn 3\n}\n",
                "package m\n\nfunc F() int {\n\treturn 1\n}\n\nfunc H() int {\n\treturn 3\n}\n",
                "package m\n\nfunc F() int {\n\treturn 1\n}\n\nfunc G() int {\n\tx := 1\n\ty := 4\n\treturn x + y\n}\n\nfunc H() int {\n\treturn 3\n}\n",
            ),
        ];
        for (path, base, deleted, changed) in cases {
            for style in [
                ConflictStyle::Merge,
                ConflictStyle::Diff3,
                ConflictStyle::Zdiff3,
            ] {
                let opts = MergeOptions {
                    line: opts(style),
                    ..MergeOptions::default()
                };
                for (ours, theirs) in [(deleted, changed), (changed, deleted)] {
                    let r = merge_files_report(Path::new(path), base, ours, theirs, &opts)
                        .expect("never errors");
                    let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                        panic!("{path} {style:?}: must conflict: {:?}", r.outcome);
                    };
                    assert_eq!(*conflicts, 1, "{path} {style:?}\n{merged}");
                    assert_eq!(r.strategy, MergeStrategy::Entity, "{path} {style:?}");
                    let git = line::merge_lines_with_options(
                        base,
                        ours,
                        theirs,
                        &line::Labels::default(),
                        &opts.line,
                    );
                    assert!(!git.is_clean(), "{path} {style:?}");
                    assert!(
                        merged.len() <= git.text.len(),
                        "{path} {style:?}\n{merged}\n-- git\n{}",
                        git.text
                    );
                    assert_eq!(pick(merged, 0), ours, "{path} {style:?}\n{merged}");
                    assert_eq!(pick(merged, 2), theirs, "{path} {style:?}\n{merged}");
                    if style != ConflictStyle::Merge {
                        assert_eq!(pick(merged, 1), base, "{path} {style:?}\n{merged}");
                    }
                }
            }
        }
    }
}
