//! Both sides add the same line to a statement, often one more copy of a line
//! that it has already, and one of them something else beside it. Nothing shows that the two lines are
//! one edit, so it is a conflict.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

#[test]
fn a_copy_on_each_side_conflicts() {
    for (path, base, small, large) in [
        (
            "f.py",
            "if f0:\n    x = x + 1\n    pass\n",
            "if f0:\n    x = x + 1\n    x = x + 1\n    pass\n",
            "if b0:\n    v2 = 2\n    pass\n\nif f0:\n    x = x + 1\n    v1 = 1\n    x = x + 1\n    pass\n",
        ),
        // The line is new, but the statement's body still says nothing else.
        (
            "f.py",
            "if f0:\n    v1 = 1\n    pass\n",
            "if f0:\n    v1 = 1\n    x = x + 1\n    pass\n",
            "if f0:\n    v1 = 1\n    x = x + 1\n    v3 = 3\n    pass\n",
        ),
        (
            "f.ts",
            "app.use(function f0(x: number): number {\n  x = x + 1\n  return x;\n});\n",
            "app.use(function f0(x: number): number {\n  x = x + 1\n  x = x + 1\n  return x;\n});\n",
            "app.use(function b0(x: number): number {\n  const v2 = 2;\n  return x;\n});\n\napp.use(function f0(x: number): number {\n  x = x + 1\n  const v1 = 1;\n  x = x + 1\n  return x;\n});\n",
        ),
    ] {
        for (ours, theirs) in [(small, large), (large, small)] {
            let merged = merge_files(Path::new(path), base, ours, theirs, &MergeOptions::default());
            let merged = merged.expect("merge");
            assert!(matches!(merged, MergeOutcome::Conflict { .. }), "{path}: {merged:?}");
        }
    }
}
