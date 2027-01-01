//! Both sides move or add one import, each to another place: the merged file
//! never has it twice. A line merge can be clean there, since the two places
//! don't touch.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// The merge in both side orders, with the default diff and the merge driver's:
/// `None` for a conflict.
fn each_way(path: &str, [base, x, y]: [&str; 3]) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, o, t) in [("as is", x, y), ("swapped", y, x)] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new(path), base, o, t, &opts).expect("merge never errors");
            let text = match got {
                MergeOutcome::Clean(text) => Some(text),
                MergeOutcome::Conflict { .. } => None,
            };
            out.push((format!("{path} {base:?} ({order}, {diff:?})"), text));
        }
    }
    out
}

const BASE: &str = "import { b } from \"q2\";\n\nimport * as c from \"r\";\nimport { e, d } from \"q\";\n\nexport const k = [b, c, d, e];\n";
const OURS: &str = "import { d, e } from \"q\";\nimport { b } from \"q2\";\nimport * as c from \"r\";\n\nexport const k = [b, c, d, e];\n";
const THEIRS: &str = "import { b } from \"q2\";\nimport { d, e } from \"q\";\nimport n from \"m\";\nimport * as c from \"r\";\n\nexport const k = [b, c, d, e, n];\n";

/// How often `names` is imported in a clean merge: once, or it conflicts.
fn assert_once(path: &str, texts: [&str; 3], line: &str) {
    for (case, got) in each_way(path, texts) {
        if let Some(text) = got {
            assert_eq!(text.matches(line).count(), 1, "{case}\n{text}");
        }
    }
}

#[test]
fn an_import_both_sides_moved_is_there_once() {
    for path in ["x.ts", "x.tsx", "x.js"] {
        assert_once(path, [BASE, OURS, THEIRS], "from \"q\"");
        // Each side also adds a function of its own.
        let ours = format!("{OURS}\nexport function one() {{\n  return 1;\n}}\n");
        let theirs = format!("{THEIRS}\nexport function two() {{\n  return 2;\n}}\n");
        assert_once(path, [BASE, &ours, &theirs], "from \"q\"");
    }
}

/// Code between the imports keeps them in units of their own, and git's own
/// line merge is clean.
#[test]
fn an_import_both_sides_added_far_apart_is_there_once() {
    let cases = [
        ("x.ts", "", "import { n } from './n';\n", "const V = 1;\n"),
        ("x.rs", "", "use a::n;\n", "const V: u8 = 1;\n"),
        ("x.go", "package p\n\n", "import \"x/n\"\n", ""),
    ];
    for (path, head, new, code) in cases {
        let import = |name: &str| match path {
            "x.ts" => format!("import {{ {name} }} from './{name}';\n"),
            "x.rs" => format!("use a::{name};\n"),
            _ => format!("import \"x/{name}\"\n"),
        };
        let (a, z) = (["a", "b", "c", "d"], ["v", "w", "y", "z"]);
        let file = |top: &str, end: &str| {
            let [a, z] = [a, z].map(|names| names.map(import).concat());
            format!("{head}{top}{a}{code}{z}{end}")
        };
        let (base, ours, theirs) = (file("", ""), file(new, ""), file("", new));
        assert_once(path, [&base, &ours, &theirs], new);
    }
}

/// What a language takes twice stays clean where the line merge is.
#[test]
fn imports_that_may_be_there_twice_stay_clean() {
    let all = |names: [&str; 4]| names.map(|n| format!("use a::{n};\n")).concat();
    let (a, z) = (all(["a", "b", "c", "d"]), all(["v", "w", "y", "z"]));
    let base = format!("{a}const V: u8 = 1;\n{z}");
    for (one, two) in [
        ("use q::*;\n", "use q::*;\n"),
        ("use q::T as _;\n", "use q::T as _;\n"),
        (
            "#[cfg(unix)]\nuse q::n;\n",
            "#[cfg(windows)]\nuse q::n;\n",
        ),
    ] {
        let (ours, theirs) = (format!("{one}{base}"), format!("{base}{two}"));
        for (case, got) in each_way("x.rs", [&base, &ours, &theirs]) {
            assert_eq!(got, Some(format!("{one}{base}{two}")), "{case}");
        }
    }
}

/// One side alone moves the import: no conflict.
#[test]
fn an_import_one_side_moved_merges_clean() {
    let theirs = BASE.replace("[b, c, d, e]", "[b, c, d, e, 1]");
    for (case, got) in each_way("x.ts", [BASE, OURS, &theirs]) {
        let want = OURS.replace("[b, c, d, e]", "[b, c, d, e, 1]");
        assert_eq!(got, Some(want), "{case}");
    }
}
