//! TypeScript files with `typeof import('./x')` as a type argument of a call
//! merge function by function, as other files do.

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeReport};

const HEAD: &str = "import { vi } from 'vitest';

vi.mock('./api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./api')>();
  return { ...actual, load: vi.fn() };
});
";

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeReport {
    let opts = MergeOptions::default();
    merge_files_report(Path::new(path), base, ours, theirs, &opts).expect("merge")
}

fn function(name: &str) -> String {
    format!("\nexport function {name}() {{\n  return '{name}';\n}}\n")
}

#[test]
fn each_side_adds_a_function() {
    let ours = [HEAD, &function("first")].concat();
    let theirs = [HEAD, &function("second")].concat();
    assert!(!merge_lines(HEAD, &ours, &theirs, &Labels::default()).is_clean());
    for path in ["a.test.ts", "a.test.tsx"] {
        let report = merge(path, HEAD, &ours, &theirs);
        let MergeOutcome::Clean(merged) = report.outcome else {
            panic!("{path}: {:?}", report.outcome);
        };
        let want = [HEAD, &function("first"), &function("second")].concat();
        assert_eq!(merged, want, "{path}");
    }
}

/// Both sides change the import type itself: never a clean merge.
#[test]
fn both_sides_change_the_import_type() {
    let ours = HEAD.replace("import('./api')", "import('./api-one')");
    let theirs = HEAD.replace("import('./api')", "import('./api-two')");
    for path in ["a.test.ts", "a.test.tsx"] {
        for (x, y) in [(&ours, &theirs), (&theirs, &ours)] {
            let report = merge(path, HEAD, x, y);
            assert!(
                !matches!(report.outcome, MergeOutcome::Clean(_)),
                "{path}: {:?}",
                report.outcome
            );
        }
    }
}
