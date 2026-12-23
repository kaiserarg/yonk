//! Fuzz the semantic checks, `yonk_core::checks::check` and `check_merge`:
//! they must never panic, whatever the four versions of a file hold. `yonk
//! check` runs them from git hooks on whatever was left as the merged text.
//!
//! Input layout: the first byte picks a case, the entry point and its
//! path or paths. The rest is split on NUL bytes into base, ours, theirs and
//! merged, then the same four for a second file (missing parts are empty).
//! Bytes are decoded lossily, as the CLI decodes them.
//!
//! Every input also runs with all four versions of each file set to its
//! merged text: a merge that changed nothing must give no findings.

#![no_main]

use libfuzzer_sys::fuzz_target;
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding};
use yonk_core::Language;

enum Case {
    /// `check`, with the language of this path.
    Check(&'static str),
    /// `check_merge`, over these files.
    Merge(&'static [&'static str]),
}
use Case::{Check, Merge};

// Saved seeds pick a case by index: keep the order and the length.
const CASES: [Case; 26] = [
    Check("f.ts"),
    Check("f.tsx"),
    Check("f.js"),
    Check("f.py"),
    Check("f.go"),
    Check("f.rs"),
    Check("f.java"),
    Merge(&["f.ts"]),
    Merge(&["f.tsx"]),
    Merge(&["f.js"]),
    Merge(&["f.py"]),
    Merge(&["f.go"]),
    Merge(&["f.rs"]),
    Merge(&["f.java"]),
    Merge(&["package.json"]),
    Merge(&["package-lock.json"]),
    Merge(&["requirements.txt"]),
    Merge(&["package.json", "package-lock.json"]),
    Merge(&["f.ts", "package.json"]),
    Merge(&["requirements.txt", "dev/requirements.txt"]),
    Merge(&["f.go", "g.go"]),
    Merge(&["f.go", "go.mod"]),
    Merge(&["f.ts", "g.ts"]),
    Merge(&["f.py", "g.py"]),
    Merge(&["f.rs", "g.rs"]),
    Merge(&["f.java", "g.java"]),
];

/// Base, ours, theirs and merged.
type Versions = [String; 4];

/// Run `case` on `texts`, one entry per file of the case.
fn run(case: &Case, texts: &[Versions]) -> Vec<Finding> {
    match case {
        Check(path) => {
            let lang = Language::from_path(Path::new(path)).expect("registered language");
            let [base, ours, theirs, merged] = &texts[0];
            check(lang, base, ours, theirs, merged)
        }
        Merge(paths) => {
            let files: Vec<FileVersions> = paths
                .iter()
                .zip(texts)
                .map(|(path, [base, ours, theirs, merged])| FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                })
                .collect();
            check_merge(&files)
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let case = &CASES[usize::from(sel) % CASES.len()];
    let paths = match case {
        Check(path) => std::slice::from_ref(path),
        Merge(paths) => paths,
    };
    let mut parts = rest.splitn(4 * paths.len(), |&b| b == 0);
    let mut next = || String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
    let texts: Vec<Versions> = paths
        .iter()
        .map(|_| std::array::from_fn(|_| next()))
        .collect();
    run(case, &texts);

    let same: Vec<Versions> = texts
        .iter()
        .map(|[_, _, _, merged]| std::array::from_fn(|_| merged.clone()))
        .collect();
    let findings = run(case, &same);
    assert!(
        findings.is_empty(),
        "findings on four identical versions of {paths:?}: {findings:#?}\ntexts: {:#?}",
        same.iter().map(|v| &v[0]).collect::<Vec<_>>()
    );
});
