//! Both sides made the same edit and one of them went further (bead
//! yonk-cw5k9.9): the side that holds every change of the other is the result.

use std::path::Path;
use yonk_core::line::{merge_lines, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// The outcomes in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way(path: &str, base: &str, a: &str, b: &str) -> Vec<(String, MergeOutcome)> {
    let mut all = Vec::new();
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, ours, theirs) in [("as is", a, b), ("swapped", b, a)] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new(path), base, ours, theirs, &opts);
            all.push((
                format!("{order}, {diff:?}"),
                got.expect("merge never errors"),
            ));
        }
    }
    all
}

const TS: &str = "import { readFile } from 'fs';
import { join } from 'path';
import { oldLoad } from './old';

const RETRIES = 3;

export function load(name: string) {
  return oldLoad(join('data', name));
}

export function size(name: string) {
  return name.length;
}
";

const PY: &str = "import os

FIRST = \"first\"


def path(name):
    return os.path.join(FIRST, name)


class Names:
    A = \"a\"
    B = \"b\"
";

/// `text` with each `from` (which it must hold once) replaced by its `to`.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text.replace(from, to)
    })
}

#[test]
fn the_side_with_every_change_is_the_result() {
    let imports = "import { readFile } from 'fs';
import { join } from 'path';
import { oldLoad } from './old';
";
    let new_imports = "import { open } from 'fs/promises';
import { newLoad } from './new';
";
    let typed = format!("type Options = {{ deep: boolean }};\n{new_imports}");
    let call = ("oldLoad(join('data', name))", "newLoad(name)");
    let cases = [
        (
            "the same imports, with a type before them",
            "load.ts",
            TS,
            edit(TS, &[(imports, new_imports), call]),
            edit(
                TS,
                &[
                    (imports, &typed),
                    call,
                    ("name.length", "name.trim().length"),
                ],
            ),
        ),
        (
            "the same constant at the end, with a class before it",
            "names.py",
            PY,
            format!("{PY}\n\nLIMIT = 10\n"),
            edit(
                &format!(
                    "{PY}\n\nclass Kinds:\n    X = \"x\"\n    Y = \"y\"\n\n\nLIMIT = 10\n"
                ),
                &[("FIRST = \"first\"\n", "FIRST = \"first\"\nSECOND = \"second\"\n")],
            ),
        ),
    ];
    for (name, path, base, small, large) in &cases {
        let lines = merge_lines(base, small, large, &Labels::default());
        assert!(!lines.is_clean(), "{name}: a line merge is enough");
        for (how, got) in each_way(path, base, small, large) {
            assert_eq!(got, MergeOutcome::Clean(large.clone()), "{name} ({how})");
        }
    }
}

/// One imported name and one deleted constant on both sides, a second name on
/// one of them.
#[test]
fn a_second_imported_name_after_the_same_one() {
    let base = "import {
  alpha,
  beta,
} from './letters';

const LIMIT = 5;

export function run(x: number) {
  return alpha(beta(x));
}
";
    let gone = ("const LIMIT = 5;\n\n", "");
    let small = edit(base, &[("  beta,\n", "  beta,\n  gamma,\n"), gone]);
    let large = edit(
        base,
        &[
            ("  beta,\n", "  beta,\n  gamma,\n  delta,\n"),
            gone,
            ("alpha(beta(x))", "alpha(delta(x))"),
        ],
    );
    assert!(!merge_lines(base, &small, &large, &Labels::default()).is_clean());
    for (how, got) in each_way("run.ts", base, &small, &large) {
        assert_eq!(got, MergeOutcome::Clean(large.clone()), "{how}");
    }
}

#[test]
fn everything_in_doubt_stays_a_conflict() {
    let retries = "const RETRIES = 3;\n";
    let two = "const RETRIES = 4;\nconst DELAY = 10;\n";
    let cases = [
        (
            "both sides added the file",
            "next.config.ts",
            String::new(),
            "export default {\n  strict: true,\n};\n".to_owned(),
            "export default {\n  strict: true,\n  trace: true,\n};\n".to_owned(),
        ),
        (
            "the larger side changed the same line again",
            "load.ts",
            TS.to_owned(),
            edit(TS, &[(retries, "const RETRIES = 4;\n")]),
            edit(TS, &[(retries, "const RETRIES = 5;\nconst DELAY = 10;\n")]),
        ),
        (
            "the larger side lacks a line the smaller one added",
            "load.ts",
            TS.to_owned(),
            edit(
                TS,
                &[(
                    "  return name.length;\n",
                    "  const n = name.trim();\n  check(n);\n  return n.length;\n",
                )],
            ),
            edit(
                TS,
                &[
                    (
                        "  return name.length;\n",
                        "  const n = name.trim();\n  return n.length;\n",
                    ),
                    (retries, "const RETRIES = 4;\n"),
                ],
            ),
        ),
        (
            "one side deleted what the other replaced",
            "load.ts",
            TS.to_owned(),
            edit(TS, &[("const RETRIES = 3;\n\n", "")]),
            edit(TS, &[(retries, "const RETRIES = 4;\n")]),
        ),
        (
            "the same line at another place in base",
            "load.ts",
            TS.to_owned(),
            edit(TS, &[(retries, "const RETRIES = 4;\n")]),
            edit(
                TS,
                &[
                    (retries, "const TRIES = 3;\n"),
                    ("  return name.length;\n", "const RETRIES = 4;\n"),
                ],
            ),
        ),
        (
            "each side has a change the other lacks",
            "load.ts",
            TS.to_owned(),
            edit(TS, &[(retries, two), ("name.length", "1")]),
            edit(
                TS,
                &[
                    (retries, &format!("{two}const MAX = 1;\n")),
                    ("name.length", "2"),
                ],
            ),
        ),
        (
            "the larger side brings back a line the smaller one removed",
            "load.ts",
            TS.to_owned(),
            edit(TS, &[("  return name.length;\n", "  return 1;\n")]),
            edit(
                TS,
                &[(
                    "  return name.length;\n",
                    "  if (name) {\n    return name.length;\n  }\n  return 1;\n",
                )],
            ),
        ),
        (
            "one side deleted what the other moved",
            "load.ts",
            edit(TS, &[("  return name.length;\n", "  a();\n  b();\n  c();\n  let n = 1;\n  return n;\n")]),
            edit(TS, &[("  return name.length;\n", "  b();\n  c();\n  let n = 2;\n  return n;\n")]),
            edit(TS, &[("  return name.length;\n", "  b();\n  a();\n  c();\n  let n = 2;\n  let m = n;\n  return n;\n")]),
        ),
        (
            "a longer insertion inside a function",
            "load.ts",
            TS.to_owned(),
            edit(TS, &[("  return name.length;\n", "  a();\n  return name.length;\n")]),
            edit(TS, &[("  return name.length;\n", "  a();\n  b();\n  return name.length;\n")]),
        ),
        (
            "the same lines in a comment",
            "load.ts",
            TS.to_owned(),
            edit(TS, &[(retries, two)]),
            edit(TS, &[(retries, &format!("/*\n{two}*/\n"))]),
        ),
    ];
    for (name, path, base, small, large) in &cases {
        for (how, got) in each_way(path, base, small, large) {
            assert!(got.conflicts() > 0, "{name} ({how}): {got:?}");
        }
    }
}

/// `base` is an expression over several lines at top level. The larger side has
/// another operand, so that the operator of the shared line (or of base below
/// it) applies to that one instead: an inactive owner would be allowed.
#[test]
fn an_operator_with_another_operand_stays_a_conflict() {
    let py = |body: &str| format!("allowed = (\n{body})\n");
    let ts = |body: &str| format!("export const allowed = (\n{body});\n");
    let rs = |body: &str| format!("const ALLOWED: bool = (\n{body});\n");
    type Case<'a> = (&'a str, &'a str, &'a dyn Fn(&str) -> String, [&'a str; 3]);
    let cases: [Case; 7] = [
        (
            "Python words",
            "a.py",
            &py,
            [
                "    is_admin\n    or is_owner\n",
                "    is_admin\n    or is_owner\n    and active\n",
                "    is_admin\n    or is_owner\n    or is_staff\n    and active\n",
            ],
        ),
        (
            "TypeScript",
            "a.ts",
            &ts,
            [
                "  isAdmin\n  || isOwner\n",
                "  isAdmin\n  || isOwner\n  && active\n",
                "  isAdmin\n  || isOwner\n  || isStaff\n  && active\n",
            ],
        ),
        (
            "Rust",
            "a.rs",
            &rs,
            [
                "    IS_ADMIN\n    || IS_OWNER\n",
                "    IS_ADMIN\n    || IS_OWNER\n    && ACTIVE\n",
                "    IS_ADMIN\n    || IS_OWNER\n    || IS_STAFF\n    && ACTIVE\n",
            ],
        ),
        (
            "Python signs",
            "a.py",
            &py,
            [
                "    price\n    + tax\n",
                "    price\n    + tax\n    * count\n",
                "    price\n    + tax\n    + tip\n    * count\n",
            ],
        ),
        (
            "the operator is in base, below",
            "a.py",
            &py,
            [
                "    is_admin\n    or is_owner\n    and active\n",
                "    is_admin\n    or is_manager\n    and active\n",
                "    is_admin\n    or is_manager\n    or is_staff\n    and active\n",
            ],
        ),
        (
            "Python words at the ends of the lines",
            "a.py",
            &py,
            [
                "    is_admin or\n    is_owner\n",
                "    is_admin or\n    is_manager\n",
                "    is_admin or\n    active and\n    is_manager\n",
            ],
        ),
        (
            "TypeScript, at the ends of the lines",
            "a.ts",
            &ts,
            [
                "  isAdmin ||\n  isOwner\n",
                "  isAdmin ||\n  isManager\n",
                "  isAdmin ||\n  active &&\n  isManager\n",
            ],
        ),
    ];
    for (name, path, file, bodies) in cases {
        let [base, small, large] = bodies.map(file);
        for (how, got) in each_way(path, &base, &small, &large) {
            assert!(got.conflicts() > 0, "{name} ({how}): {got:?}");
        }
    }
}

/// What base has below or above the change would go with the larger side's
/// extra code: `a()` returns `None`, `c()` runs when `r()` is false, and the
/// file is embedded in `y`.
#[test]
fn base_code_that_goes_with_other_code_stays_a_conflict() {
    for (name, path, base, small, large) in [
        (
            "a lost `return`",
            "a.py",
            "def q():\n    x = 1\n    return x\n",
            "def a():\n    x = 2\n    return x\n",
            "def a():\n    x = 2\n\n\ndef b():\n    x = 3\n    return x\n",
        ),
        (
            "a lost `return`, other parameters",
            "a.py",
            "def q(n):\n    x = 1\n    return x\n",
            "def q(n, m):\n    x = 2\n    return x\n",
            "def q(n, m):\n    x = 2\n\n\ndef b():\n    x = 3\n    return x\n",
        ),
        (
            "a moved `else`",
            "a.py",
            "if q():\n    z()\nelse:\n    c()\n",
            "if a():\n    b()\nelse:\n    c()\n",
            "if a():\n    b()\nif r():\n    d()\nelse:\n    c()\n",
        ),
        (
            "a moved `finally`",
            "a.py",
            "try:\n    q()\nfinally:\n    c()\n",
            "try:\n    a()\n    b()\nfinally:\n    c()\n",
            "try:\n    a()\n    b()\nexcept E:\n    e()\ntry:\n    d()\nfinally:\n    c()\n",
        ),
        (
            "a Go directive",
            "a.go",
            "package p\n\nimport _ \"embed\"\n\n//go:embed a.txt\nvar q string\n",
            "package p\n\nimport _ \"embed\"\n\n//go:embed a.txt\nvar x string\n",
            "package p\n\nimport _ \"embed\"\n\n//go:embed a.txt\nvar y string\nvar x string\n",
        ),
    ] {
        for (how, got) in each_way(path, base, small, large) {
            assert!(got.conflicts() > 0, "{name} ({how}): {got:?}");
        }
    }
}

/// The same lines, but now part of other code: in another class, or a
/// decorator above another function. The larger side is not the result.
/// Merging by function keeps both edits.
#[test]
fn the_same_lines_in_other_code_are_two_edits() {
    let py = "class A:\n    def one(self):\n        return 1\n";
    let two_py = "\n    def two(self):\n        return 2\n";
    let class_py = format!("\n\nclass B:\n    x = 1\n{two_py}");
    let java = "class A {\n  int one() {\n    return 1;\n  }\n";
    let two_java = "  int two() {\n    return 2;\n  }\n";
    let class_java = format!("}}\nclass B {{\n{two_java}}}\n");
    let head = "import functools\n\n\n";
    let f = "def f(x):\n    return x\n";
    let cached = "@functools.cache\n";
    let g = format!("{cached}def g(x):\n    return -x\n\n\n");
    for (name, path, base, small, large, both) in [
        (
            "a method in another Python class",
            "a.py",
            py.to_owned(),
            format!("{py}{two_py}"),
            format!("{py}{class_py}"),
            format!("{py}{two_py}{class_py}"),
        ),
        (
            "a method in another Java class",
            "A.java",
            format!("{java}}}\n"),
            format!("{java}{two_java}}}\n"),
            format!("{java}{class_java}"),
            format!("{java}{two_java}{class_java}"),
        ),
        (
            "a decorator on another function",
            "f.py",
            format!("{head}{f}"),
            format!("{head}{cached}{f}"),
            format!("{head}{g}{f}"),
            format!("{head}{g}{cached}{f}"),
        ),
    ] {
        for (how, got) in each_way(path, &base, &small, &large) {
            assert_eq!(got, MergeOutcome::Clean(both.clone()), "{name} ({how})");
        }
    }
}

/// The same decorator over several lines, on `f` on one side and on a new
/// function above `f` on the other. The imports conflict too, so the rule is
/// asked about the whole file.
#[test]
fn a_long_decorator_on_another_function_stays_a_conflict() {
    let py = "import os\nimport sys\n\n\nclass T:\n    def f(self):\n        return 1\n";
    let py_retry = "    @retry(\n        times=3,\n    )\n";
    let java = "import a.Os;\nimport a.Sys;\n\nclass T {\n  int f() {\n    return 1;\n  }\n}\n";
    let java_retry = "  @Retry(\n    times = 3\n  )\n";
    for (name, path, base, imports, more, f, retry, g) in [
        (
            "Python",
            "t.py",
            py,
            ("import os\nimport sys\n", "import os2\nimport sys2\n"),
            "import typing\n",
            "    def f(self):\n",
            py_retry,
            "    def g(self):\n        return 2\n\n",
        ),
        (
            "Java",
            "T.java",
            java,
            (
                "import a.Os;\nimport a.Sys;\n",
                "import b.Os;\nimport b.Sys;\n",
            ),
            "import b.Typing;\n",
            "  int f() {\n",
            java_retry,
            "  int g() {\n    return 2;\n  }\n\n",
        ),
    ] {
        let small = edit(base, &[imports, (f, &format!("{retry}{f}"))]);
        let large = edit(
            base,
            &[
                (imports.0, &format!("{}{more}", imports.1)),
                (f, &format!("{retry}{g}{f}")),
            ],
        );
        for (how, got) in each_way(path, base, &small, &large) {
            assert!(got.conflicts() > 0, "{name} ({how}): {got:?}");
        }
    }
}
