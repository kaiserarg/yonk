use crate::merge::{merge_files, MergeOutcome};
use std::cell::Cell;
use std::path::Path;

thread_local! {
    /// The results that the rule parsed on this thread.
    static PARSED: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn count() {
    PARSED.set(PARSED.get() + 1);
}

/// How often the rule parsed the result of a merge, and the result if clean.
fn merged([base, ours, theirs]: [&str; 3]) -> (usize, Option<String>) {
    PARSED.set(0);
    let opts = crate::MergeOptions::default();
    let merged = match merge_files(Path::new("a.js"), base, ours, theirs, &opts) {
        Ok(MergeOutcome::Clean(text)) => Some(text),
        _ => None,
    };
    (PARSED.get(), merged)
}

#[test]
fn a_repeated_statement_that_no_side_moved_needs_no_look_at_the_result() {
    // `log(a);` and `reset();` stand several times, in blocks and outside.
    let base: String = (0..12)
        .map(|i| format!("function f{i}(a) {{\n  log(a);\n  if (a > {i}) {{\n    step(a);\n    step(a);\n  }}\n  log(a);\n  return a + {i};\n}}\n\nreset();\n\n"))
        .collect();
    let edit = |i: usize, new: &str| base.replace(&format!("return a + {i};"), new);
    let ours = edit(2, "return 2 * a;");
    for theirs in [
        edit(8, "return 3 * a;"),
        // One side alone moves a copy.
        base.replacen("}\n\nreset();\n\n", "}\n\n", 1) + "reset();\n",
    ] {
        let (parsed, text) = merged([&base, &ours, &theirs]);
        let want = theirs.replace("return a + 2;", "return 2 * a;");
        assert_eq!((parsed, text), (0, Some(want)));
    }
}

#[test]
fn copies_that_both_sides_moved_are_counted_in_the_result() {
    let [base, ours, theirs] = ["babcb", "abcbb", "bacbb"].map(|calls| {
        calls
            .chars()
            .map(|c| format!("{c}();\n"))
            .collect::<String>()
    });
    let (parsed, text) = merged([&base, &ours, &theirs]);
    assert!(parsed > 0, "the rule wasn't asked");
    assert_eq!(text, None);
}
