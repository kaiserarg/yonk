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

/// Import lines in base, ours and theirs. Ours adds, moves or changes an import
/// beside it, so git conflicts; theirs changes what `a` stands for.
struct Beside {
    name: &'static str,
    path: &'static str,
    imports: [&'static str; 3],
}

const BESIDE: &[Beside] = &[
    Beside {
        name: "the next import changed",
        path: "x.py",
        imports: [
            "from mc import a, b\nfrom me import c\n",
            "from mc import a, b\nfrom mx import c\n",
            "from my import a, b\nfrom me import c\n",
        ],
    },
    Beside {
        name: "the next import changed",
        path: "x.ts",
        imports: [
            "import { a, b } from \"./mc\";\nimport { c } from \"./me\";\n",
            "import { a, b } from \"./mc\";\nimport { c } from \"./mx\";\n",
            "import { z as a, b } from \"./mc\";\nimport { c } from \"./me\";\n",
        ],
    },
    Beside {
        name: "imports swapped",
        path: "x.py",
        imports: [
            "from mc import a, b\nfrom me import c\n",
            "from me import c\nfrom mc import a, b\n",
            "from mc import z as a\nfrom me import c\n",
        ],
    },
    Beside {
        name: "import added above",
        path: "x.py",
        imports: [
            "from mc import a, b\nfrom me import c\n",
            "from mb import g\nfrom mc import a, b\nfrom me import c\n",
            "from mc import z as a\nfrom me import c\n",
        ],
    },
    Beside {
        name: "from another module",
        path: "x.py",
        imports: [
            "from mc import a, b\nfrom me import c\n",
            "from mb import g\nfrom mc import a, b\nfrom me import c\n",
            "from mx import a\nfrom me import c\n",
        ],
    },
    Beside {
        name: "a module under another name",
        path: "x.py",
        imports: [
            "import a\nfrom me import c\n",
            "from me import c\nimport a\n",
            "import z as a\nfrom me import c\n",
        ],
    },
    Beside {
        name: "a package",
        path: "x.py",
        imports: [
            "import a.b\nfrom me import c\n",
            "from me import c\nimport a.b\n",
            "from mx import a\nfrom me import c\n",
        ],
    },
    Beside {
        name: "imports swapped",
        path: "x.ts",
        imports: [
            "import { a, b } from \"./mc\";\nimport { c } from \"./me\";\n",
            "import { c } from \"./me\";\nimport { a, b } from \"./mc\";\n",
            "import { z as a } from \"./mc\";\nimport { c } from \"./me\";\n",
        ],
    },
    Beside {
        name: "a default for a name",
        path: "x.js",
        imports: [
            "import { a } from \"./mc\";\nimport { c } from \"./me\";\n",
            "import { g } from \"./mb\";\nimport { a } from \"./mc\";\nimport { c } from \"./me\";\n",
            "import a from \"./mc\";\nimport { c } from \"./me\";\n",
        ],
    },
    Beside {
        name: "from another module",
        path: "x.tsx",
        imports: [
            "import { a, b } from \"./mc\";\nimport { c } from \"./me\";\n",
            "import { c } from \"./me\";\nimport { a, b } from \"./mc\";\n",
            "import { a } from \"./mx\";\nimport { c } from \"./me\";\n",
        ],
    },
    Beside {
        name: "a type only",
        path: "x.ts",
        imports: [
            "import { a } from \"./mc\";\nimport { c } from \"./me\";\n",
            "import { c } from \"./me\";\nimport { a } from \"./mc\";\n",
            "import type { a } from \"./mc\";\nimport { c } from \"./me\";\n",
        ],
    },
    Beside {
        name: "another package",
        path: "x.go",
        imports: [
            "import (\n\t\"m/a\"\n\t\"m/c\"\n)\n",
            "import (\n\t\"m/a\"\n\t\"m/b\"\n\t\"m/c\"\n)\n",
            "import (\n\ta \"m/z\"\n\t\"m/c\"\n)\n",
        ],
    },
];

/// A file with `imports`, a function for each of `bodies`, and its name.
fn file(path: &str, imports: &str, bodies: &[(&str, &str)]) -> String {
    let (head, gap) = match path.rsplit_once('.') {
        Some((_, "go")) => ("package p\n\n", "\n"),
        Some((_, "py")) => ("", "\n\n"),
        _ => ("", "\n"),
    };
    let mut out = format!("{head}{imports}");
    for (name, body) in bodies {
        out += gap;
        out += &match path.rsplit_once('.') {
            Some((_, "go")) => format!("func {name}() {{\n\tuse({body})\n}}\n"),
            Some((_, "py")) => format!("def {name}():\n    use({body})\n"),
            _ => format!("function {name}() {{\n  use({body});\n}}\n"),
        };
    }
    out
}

#[test]
fn a_rebound_import_beside_an_added_or_moved_one_conflicts() {
    let uses: [[&[(&str, &str)]; 2]; 3] = [
        // A new function, a new use in an old one, and a new function with a
        // line that base has elsewhere.
        [&[("old", "c.x")], &[("top", "a.x"), ("old", "c.x")]],
        [&[("old", "c.x")], &[("old", "a.x")]],
        [&[("old", "a.x")], &[("top", "a.x"), ("old", "c.x")]],
    ];
    for b in BESIDE {
        for [before, after] in uses {
            let [base, ours, theirs] = b.imports;
            let base = file(b.path, base, before);
            let ours = file(b.path, ours, after);
            let theirs = file(b.path, theirs, before);
            check(b.name, &[b.path], [&base, &ours, &theirs], None);
        }
    }
}

/// Old uses of the name are theirs' to change, and ours' other code does not
/// care.
#[test]
fn a_rebound_import_without_a_new_use_merges() {
    for b in BESIDE {
        let [base, ours, theirs] = b.imports;
        let old = ("old", "a.x");
        let base = file(b.path, base, &[old]);
        let ours = file(b.path, ours, &[("top", "c.x"), old]);
        let theirs = file(b.path, theirs, &[old]);
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let merged = merge(b.path, &base, o, t);
            assert!(merged.is_some(), "{}: {}", b.name, b.path);
        }
    }
}

/// The name stands for the same, in other words.
#[test]
fn a_respelled_import_beside_an_added_one_merges() {
    for (path, [base, ours, theirs]) in [
        (
            "x.ts",
            [
                "import { a } from \"./mc\";\nimport { c } from \"./me\";\n",
                "import { c } from \"./me\";\nimport { a } from \"./mc\";\n",
                "import { a } from './mc';\nimport { c } from \"./me\";\n",
            ],
        ),
        (
            "x.ts",
            [
                "import type { a } from \"./mc\";\nimport { c } from \"./me\";\n",
                "import { c } from \"./me\";\nimport type { a } from \"./mc\";\n",
                "import { a } from \"./mc\";\nimport { c } from \"./me\";\n",
            ],
        ),
        (
            "x.py",
            [
                "import a.b\nfrom me import c\n",
                "from me import c\nimport a.b\n",
                "import a\nfrom me import c\n",
            ],
        ),
    ] {
        let base = file(path, base, &[("old", "c.x")]);
        let ours = file(path, ours, &[("top", "a.x"), ("old", "c.x")]);
        let theirs = file(path, theirs, &[("old", "c.x")]);
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            assert!(merge(path, &base, o, t).is_some(), "{path}: {theirs}");
        }
    }
}

/// Git merges these clean, and so does Yonk: no import is beside the change.
#[test]
fn a_rebound_import_that_git_merges_stays_clean() {
    let base = "from mc import a, b\nfrom me import c\n";
    let theirs = "from mc import z as a\nfrom me import c\n";
    let base_file = file("x.py", base, &[("old", "c")]);
    let ours = file("x.py", base, &[("top", "a"), ("old", "c")]);
    let theirs_file = file("x.py", theirs, &[("old", "c")]);
    let want = file("x.py", theirs, &[("top", "a"), ("old", "c")]);
    check(
        "git's own",
        &["x.py"],
        [&base_file, &ours, &theirs_file],
        Some(&want),
    );
}

/// Base's and ours' `g`, whose line that uses `c` is the same in both, and
/// what `c` is there in base. In ours it is the import.
struct Uncovered {
    name: &'static str,
    path: &'static str,
    base: &'static str,
    ours: &'static str,
}

const UNCOVERED: &[Uncovered] = &[
    Uncovered {
        name: "a parameter",
        path: "x.py",
        base: "def g(c):\n    x = 1\n    return c(1)\n",
        ours: "def g():\n    x = 1\n    return c(1)\n",
    },
    Uncovered {
        name: "a local",
        path: "x.py",
        base: "def g():\n    c = str\n    x = 1\n    return c(1)\n",
        ours: "def g():\n    x = 1\n    return c(1)\n",
    },
    Uncovered {
        name: "a parameter, read through a member",
        path: "x.py",
        base: "def g(c):\n    x = 1\n    return c.x\n",
        ours: "def g():\n    x = 1\n    return c.x\n",
    },
    Uncovered {
        name: "a method's parameter",
        path: "x.py",
        base: "class K:\n    def g(self, c):\n        x = 1\n        return c(1)\n",
        ours: "class K:\n    def g(self):\n        x = 1\n        return c(1)\n",
    },
    Uncovered {
        name: "a parameter, beside a function that reads the import in both",
        path: "x.py",
        base: "def f():\n    return c(1)\n\n\ndef g(c):\n    x = 1\n    return c(1)\n",
        ours: "def f():\n    return c(1)\n\n\ndef g():\n    x = 1\n    return c(1)\n",
    },
    Uncovered {
        name: "a parameter, where a function with the same line goes",
        path: "x.py",
        base: "def f():\n    return c(1)\n\n\ndef g(c):\n    x = 1\n    return c(1)\n",
        ours: "def g():\n    x = 1\n    return c(1)\n",
    },
    Uncovered {
        name: "a parameter",
        path: "x.ts",
        base: "function g(c: F) {\n  const x = 1;\n  return c(x);\n}\n",
        ours: "function g() {\n  const x = 1;\n  return c(x);\n}\n",
    },
    Uncovered {
        name: "a parameter",
        path: "x.js",
        base: "const g = (c) => {\n  const x = 1;\n  return c(x);\n};\n",
        ours: "const g = () => {\n  const x = 1;\n  return c(x);\n};\n",
    },
    Uncovered {
        name: "a parameter",
        path: "x.go",
        base: "func g(c T) int {\n\tx := 1\n\treturn c.F(x)\n}\n",
        ours: "func g() int {\n\tx := 1\n\treturn c.F(x)\n}\n",
    },
];

/// Base's imports, ours' (an import moved or added) and theirs' (`c` is
/// something else), which git does not merge.
fn rebound_c(path: &str) -> [&'static str; 3] {
    match path.rsplit_once('.') {
        Some((_, "py")) => [
            "import json\nfrom me import c\n\n\n",
            "from me import c\nimport json\n\n\n",
            "import json\nimport zz\nfrom other import c\n\n\n",
        ],
        Some((_, "go")) => [
            "package p\n\nimport (\n\t\"m/a\"\n\t\"m/c\"\n)\n\n",
            "package p\n\nimport (\n\t\"m/a\"\n\t\"m/b\"\n\t\"m/c\"\n)\n\n",
            "package p\n\nimport (\n\t\"m/a\"\n\tc \"m/z\"\n)\n\n",
        ],
        _ => [
            "import j from \"./j\";\nimport { c } from \"./me\";\n\n",
            "import { c } from \"./me\";\nimport j from \"./j\";\n\n",
            "import j from \"./j\";\nimport zz from \"./zz\";\nimport { c } from \"./other\";\n\n",
        ],
    }
}

/// Ours takes away what hid the import on a line it keeps: the line now uses
/// ours' import, and must not get theirs.
#[test]
fn a_kept_line_that_now_uses_the_rebound_import_conflicts() {
    for u in UNCOVERED {
        let [base, ours, theirs] = rebound_c(u.path);
        let base = format!("{base}{}", u.base);
        let ours = format!("{ours}{}", u.ours);
        let theirs = format!("{theirs}{}", u.base);
        check(u.name, &[u.path], [&base, &ours, &theirs], None);
    }
}

/// Ours edits `g`, where `c` stays what it was: a local, or an import that
/// theirs may change under it.
#[test]
fn a_kept_line_that_uses_what_it_did_merges() {
    for u in UNCOVERED {
        // The local stays; then the import was used all along.
        for body in [u.base, u.ours] {
            let edited = body.replace("x = 1", "x = 2").replace("x := 1", "x := 2");
            assert_ne!(edited, body, "{}", u.name);
            let [base, ours, theirs] = rebound_c(u.path);
            let base = format!("{base}{body}");
            let ours = format!("{ours}{edited}");
            let want = format!("{theirs}{body}");
            for (o, t) in [(&ours, &want), (&want, &ours)] {
                let merged = merge(u.path, &base, o, t);
                assert!(merged.is_some(), "{}: {}: {body}", u.name, u.path);
            }
        }
    }
}

/// Git merges these clean, and so does Yonk: ours leaves the imports alone.
#[test]
fn a_kept_line_that_now_uses_the_rebound_import_stays_clean_as_in_git() {
    for u in UNCOVERED {
        let [base, _, theirs] = rebound_c(u.path);
        let want = format!("{theirs}{}", u.ours);
        let ours = format!("{base}{}", u.ours);
        let base = format!("{base}{}", u.base);
        let theirs = format!("{theirs}{}", u.base);
        check(u.name, &[u.path], [&base, &ours, &theirs], Some(&want));
    }
}
