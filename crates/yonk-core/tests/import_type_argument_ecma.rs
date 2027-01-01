//! TypeScript files with `typeof import('./x')` or `import('./x').T` as the
//! first type argument of a call merge function by function, as other files do.

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeReport};

const HEAD: &str = "import { vi } from 'vitest';

vi.mock('./api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./api')>();
  return { ...actual, load: vi.fn() };
});
";

/// The same without `typeof`, and code that only reads right with the types.
const PLAIN_HEAD: &str = "import { useState } from 'react';

export function useUser(id: string) {
  const [user, setUser] = useState<import('./api').User>();
  const [all] = useState<import('./api').User | null>(null);
  return { user, setUser, all, id };
}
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
    for head in [HEAD, PLAIN_HEAD] {
        let ours = [head, &function("first")].concat();
        let theirs = [head, &function("second")].concat();
        assert!(!merge_lines(head, &ours, &theirs, &Labels::default()).is_clean());
        for path in ["a.test.ts", "a.test.tsx"] {
            let report = merge(path, head, &ours, &theirs);
            let MergeOutcome::Clean(merged) = report.outcome else {
                panic!("{path}: {:?}", report.outcome);
            };
            let want = [head, &function("first"), &function("second")].concat();
            assert_eq!(merged, want, "{path}");
        }
    }
}

/// Both sides change the import type itself: never a clean merge.
#[test]
fn both_sides_change_the_import_type() {
    for head in [HEAD, PLAIN_HEAD] {
        let ours = head.replace("import('./api')", "import('./api-one')");
        let theirs = head.replace("import('./api')", "import('./api-two')");
        never_clean(head, &ours, &theirs);
    }
    let ours = PLAIN_HEAD.replace(".User>", ".Admin>");
    let theirs = PLAIN_HEAD.replace(".User>", ".User[]>");
    never_clean(PLAIN_HEAD, &ours, &theirs);
}

fn never_clean(base: &str, ours: &str, theirs: &str) {
    for path in ["a.test.ts", "a.test.tsx"] {
        for (x, y) in [(ours, theirs), (theirs, ours)] {
            let report = merge(path, base, x, y);
            assert!(
                !matches!(report.outcome, MergeOutcome::Clean(_)),
                "{path}: {:?}",
                report.outcome
            );
        }
    }
}

/// A formatter breaks the type argument over lines, with or without a leading
/// `|`, while the other side edits the function: whatever comes out has the
/// edit, the types, and no `|` in a wrong place.
#[test]
fn one_side_lays_the_type_out_anew() {
    let one = "useState<import('./api').User | null>(null)";
    for new in [
        "useState<\n    import('./api').User | null\n  >(null)",
        "useState<\n    | import('./api').User\n    | null\n  >(null)",
        "useState<| import('./api').User | null>(null)",
    ] {
        for (from, to) in [
            (PLAIN_HEAD.to_string(), PLAIN_HEAD.replace(one, new)),
            (PLAIN_HEAD.replace(one, new), PLAIN_HEAD.to_string()),
        ] {
            let edit = |s: &str| s.replace("(null)", "(first(id))");
            for path in ["a.ts", "a.tsx"] {
                for (x, y) in [(&to, &edit(&from)), (&edit(&from), &to)] {
                    let MergeOutcome::Clean(merged) = merge(path, &from, x, y).outcome else {
                        continue;
                    };
                    let bare = |s: &str| {
                        let s: String = s.split_whitespace().collect();
                        s.replace("<|", "<")
                    };
                    assert_eq!(bare(&merged), bare(&edit(&to)), "{path}:\n{merged}");
                }
            }
        }
    }
}
