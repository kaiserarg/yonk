//! One side points an import's local name at something else while the other
//! side's new code uses that name (bead `yonk-fv7ls`): a clean merge would
//! make that code call a different function without a word. Whole files, both
//! ways round; the names merge alone is covered in `import_names.rs`.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

const JS_PATHS: &[&str] = &["x.ts", "x.tsx", "x.js"];
const PY_PATHS: &[&str] = &["x.py"];

/// The whole-file merge: the text when it is clean.
fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    match merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap()
    {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// A JS/TS file: the import, `one` returning `one`, and `two` returning `two`
/// when it is given.
fn js(import: &str, one: &str, two: Option<&str>) -> String {
    let mut file = format!("{import}\n\nfunction one() {{\n  return {one};\n}}\n");
    if let Some(two) = two {
        file += &format!("\nfunction two() {{\n  return {two};\n}}\n");
    }
    file
}

/// The same file in Python.
fn py(import: &str, one: &str, two: Option<&str>) -> String {
    let mut file = format!("{import}\n\n\ndef one():\n    return {one}\n");
    if let Some(two) = two {
        file += &format!("\n\ndef two():\n    return {two}\n");
    }
    file
}

type File = fn(&str, &str, Option<&str>) -> String;

/// The import line in base, ours, theirs and the clean merge.
struct Rebind {
    name: &'static str,
    paths: &'static [&'static str],
    file: File,
    base: &'static str,
    ours: &'static str,
    theirs: &'static str,
    merged: &'static str,
}

const REBINDS: &[Rebind] = &[
    Rebind {
        name: "alias rebound",
        paths: JS_PATHS,
        file: js,
        base: "import { A as X, b } from './m';",
        ours: "import { B as X, b } from './m';",
        theirs: "import { A as X, b, c } from './m';",
        merged: "import { B as X, b, c } from './m';",
    },
    Rebind {
        name: "plain name rebound",
        paths: JS_PATHS,
        file: js,
        base: "import { X, b } from './m';",
        ours: "import { B as X, b } from './m';",
        theirs: "import { X, b, c } from './m';",
        merged: "import { B as X, b, c } from './m';",
    },
    Rebind {
        name: "python alias rebound",
        paths: PY_PATHS,
        file: py,
        base: "from m import A as X, b",
        ours: "from m import B as X, b",
        theirs: "from m import A as X, b, c",
        merged: "from m import B as X, b, c",
    },
    Rebind {
        name: "python plain name rebound",
        paths: PY_PATHS,
        file: py,
        base: "from m import X, b",
        ours: "from m import B as X, b",
        theirs: "from m import X, b, c",
        merged: "from m import B as X, b, c",
    },
    Rebind {
        name: "python alias rebound in parentheses",
        paths: PY_PATHS,
        file: py,
        base: "from m import (A as X, b)",
        ours: "from m import (B as X, b)",
        theirs: "from m import (A as X, b, c)",
        merged: "from m import (B as X, b, c)",
    },
];

/// Merges both ways round in every path and expects `want` (`None`: conflict).
fn check(name: &str, paths: &[&str], [base, ours, theirs]: [&str; 3], want: Option<&str>) {
    for path in paths {
        for (order, o, t) in [
            ("ours, theirs", ours, theirs),
            ("theirs, ours", theirs, ours),
        ] {
            assert_eq!(
                merge(path, base, o, t).as_deref(),
                want,
                "{name}: {path} ({order})"
            );
        }
    }
}

#[test]
fn new_function_using_the_rebound_name_conflicts() {
    for r in REBINDS {
        let base = (r.file)(r.base, "b()", None);
        let ours = (r.file)(r.ours, "b()", None);
        let theirs = (r.file)(r.theirs, "b()", Some("X() + c()"));
        check(r.name, r.paths, [&base, &ours, &theirs], None);
    }
}

#[test]
fn new_use_in_an_existing_function_conflicts() {
    for r in REBINDS {
        let base = (r.file)(r.base, "b()", None);
        let ours = (r.file)(r.ours, "b()", None);
        let theirs = (r.file)(r.theirs, "X() + b()", None);
        check(r.name, r.paths, [&base, &ours, &theirs], None);
    }
}

/// The module changes under every name, not one name's target.
#[test]
fn changed_module_under_new_code_conflicts() {
    let base = js("import { A as X, b } from './m';", "b()", None);
    let ours = js("import { A as X, b } from './n';", "b()", None);
    let theirs = js(
        "import { A as X, b, c } from './m';",
        "b()",
        Some("X() + c()"),
    );
    check("module changed", JS_PATHS, [&base, &ours, &theirs], None);
}

/// Without a new use of the rebound name, both import edits are kept.
#[test]
fn without_a_new_use_the_imports_merge() {
    for r in REBINDS {
        let base = (r.file)(r.base, "b()", None);
        let ours = (r.file)(r.ours, "b()", None);
        let theirs = (r.file)(r.theirs, "b()", Some("c()"));
        let want = (r.file)(r.merged, "b()", Some("c()"));
        check(r.name, r.paths, [&base, &ours, &theirs], Some(&want));
    }
}
