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

/// As [`rebound_c`], but theirs no longer imports `c` at all.
fn dropped_c(path: &str) -> [&'static str; 3] {
    let [base, ours, _] = rebound_c(path);
    let theirs = match path.rsplit_once('.') {
        Some((_, "py")) => "import json\nimport zz\n\n\n",
        Some((_, "go")) => "package p\n\nimport (\n\t\"m/a\"\n\t\"m/z\"\n)\n\n",
        _ => "import j from \"./j\";\nimport zz from \"./zz\";\n\n",
    };
    [base, ours, theirs]
}

/// Ours takes away what hid the import on a line it keeps: the line now uses
/// the import, and theirs, where nothing did, drops it.
#[test]
fn a_kept_line_that_now_uses_the_dropped_import_conflicts() {
    for u in UNCOVERED {
        // Where base reads the import as well, theirs could not drop it.
        if u.base.contains("def f()") {
            continue;
        }
        let [base, ours, theirs] = dropped_c(u.path);
        let base = format!("{base}{}", u.base);
        let ours = format!("{ours}{}", u.ours);
        let theirs = format!("{theirs}{}", u.base);
        check(u.name, &[u.path], [&base, &ours, &theirs], None);
    }
}

/// The same where the sides edit import lines next to each other, which the
/// merge of imports as sets refuses and a later merge took.
#[test]
fn a_kept_line_conflicts_beside_an_import_the_side_removed() {
    let body = "def g(c):\n    x = 2\n    return c.y\n";
    let base = format!("from other import c\nimport json\nimport zz\n\n\n{body}");
    let ours = base
        .replace("import json\n", "")
        .replace("def g(c)", "def g()");
    let theirs = base.replace("from other import c", "from me import d");
    check("adjacent", &["x.py"], [&base, &ours, &theirs], None);
}

/// The same where ours also writes every path with `@/`, which is known to be
/// the same modules: `c` is gone all the same. Where `c` stays a parameter,
/// both edits merge.
#[test]
fn a_kept_line_conflicts_where_the_imports_are_also_respelled() {
    let imports = "import { a } from 'app/a';\nimport { c } from 'app/c';\n\n";
    let body = "function g(c) {\n  const x = 2;\n  return c.y;\n}\n";
    let base = format!("{imports}{body}");
    let respelled = base.replace("'app/", "'@/app/");
    let uncovered = respelled.replace("g(c)", "g()");
    let dropped = base.replace("import { c } from 'app/c';\n", "");
    check("respelled", JS_PATHS, [&base, &uncovered, &dropped], None);
    let text = merge("x.ts", &base, &respelled, &dropped).expect("nothing uses the import");
    assert_eq!(text, format!("import {{ a }} from '@/app/a';\n\n{body}"));
}

/// Ours edits `g`, where `c` stays a parameter or local: theirs may drop the
/// import that nothing uses.
#[test]
fn a_dropped_import_that_stays_hidden_merges() {
    for u in UNCOVERED {
        if u.base.contains("def f()") {
            continue;
        }
        let edited = u.base.replace("x = 1", "x = 2").replace("x := 1", "x := 2");
        assert_ne!(edited, u.base, "{}", u.name);
        let [base, ours, theirs] = dropped_c(u.path);
        let base = format!("{base}{}", u.base);
        let ours = format!("{ours}{edited}");
        let theirs = format!("{theirs}{}", u.base);
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let merged = merge(u.path, &base, o, t);
            assert!(
                merged.is_some_and(|m| m.contains(&edited)),
                "{}: {}",
                u.name,
                u.path
            );
        }
    }
}

/// A file of three parts: the import block, one side's new code, and a
/// definition that every version has.
fn parts(path: &str, imports: &str, new: &str) -> String {
    let old = match path {
        "x.py" => "def old():\n    return [c]\n",
        "x.go" => "func old() string {\n\treturn c.Name\n}\n",
        _ => "function old() {\n  return [c];\n}\n",
    };
    format!("{imports}\n{new}{old}")
}

/// Two import blocks that Git cannot merge: one side adds an import of `name`,
/// which the other side's new code reads without importing it.
struct Capture {
    name: &'static str,
    path: &'static str,
    /// Base, the side with the new code, the side with the new import.
    imports: [&'static str; 3],
}

const PY: &str = "import json\nfrom me import c\n";
const PY_SWAPPED: &str = "from me import c\nimport json\n";
const PY_OPEN: &str = "import json\nfrom mo import open\nfrom me import c\n";
const TS: &str = "import { a } from './a';\nimport { c } from './c';\n";
const TS_SWAPPED: &str = "import { c } from './c';\nimport { a } from './a';\n";
const TS_FETCH: &str =
    "import { a } from './a';\nimport { fetch } from './f';\nimport { c } from './c';\n";

const CAPTURES: &[Capture] = &[
    Capture {
        name: "python, swapped",
        path: "x.py",
        imports: [PY, PY_SWAPPED, PY_OPEN],
    },
    Capture {
        name: "python, both append",
        path: "x.py",
        imports: [
            PY,
            "import json\nfrom me import c\nimport zz\n",
            "import json\nfrom me import c\nfrom mo import wrap as open\n",
        ],
    },
    // Not `merge_imports`: the import of each side takes the place of base's.
    Capture {
        name: "python, replaced and appended",
        path: "x.py",
        imports: [
            "from lib import c\n",
            "from lib import c\nimport zz\n",
            "import open\n",
        ],
    },
    Capture {
        name: "ts, swapped",
        path: "x.ts",
        imports: [TS, TS_SWAPPED, TS_FETCH],
    },
    Capture {
        name: "js, default import",
        path: "x.js",
        imports: [
            TS,
            TS_SWAPPED,
            "import { a } from './a';\nimport fetch from './f';\nimport { c } from './c';\n",
        ],
    },
    Capture {
        name: "go",
        path: "x.go",
        imports: [
            "package p\n\nimport (\n\t\"x/c\"\n)\n",
            "package p\n\nimport (\n\t\"x/c\"\n\t\"x/d\"\n)\n",
            "package p\n\nimport (\n\t\"x/c\"\n\t\"x/max\"\n)\n",
        ],
    },
];

fn new_reader(path: &str) -> &'static str {
    match path {
        "x.py" => "def top():\n    return open(1)\n\n",
        "x.go" => "func top() int {\n\treturn max(1, 2)\n}\n\n",
        _ => "function top() {\n  return fetch(1);\n}\n\n",
    }
}

/// The side's author called a builtin or a global.
#[test]
fn new_code_that_reads_a_name_only_the_other_side_imports_conflicts() {
    for c in CAPTURES {
        let [base, code, import] = c.imports;
        let base = parts(c.path, base, "");
        let code = parts(c.path, code, new_reader(c.path));
        let import = parts(c.path, import, "");
        check(c.name, &[c.path], [&base, &code, &import], None);
    }
}

/// The other reads that are new, in Python and TypeScript. Each pair is the
/// code of base and of the side that does not import the name.
#[test]
fn every_new_read_of_the_other_sides_import_conflicts() {
    for (name, path, was, now) in [
        ("top level", "x.py", "", "X = open(1)\n\n"),
        (
            "a line in an old function",
            "x.py",
            "def f():\n    return 1\n\n",
            "def f():\n    open(1)\n    return 1\n\n",
        ),
        (
            "a kept line whose parameter is gone",
            "x.py",
            "def f(a, open):\n    a = 1\n    return open(a)\n\n",
            "def f(a):\n    a = 1\n    return open(a)\n\n",
        ),
        (
            "a definition of its own",
            "x.py",
            "",
            "def open(a):\n    return a\n\n\ndef top():\n    return open(1)\n\n",
        ),
        (
            "a type",
            "x.ts",
            "",
            "function top(a: fetch) {\n  return a;\n}\n\n",
        ),
    ] {
        let imports = if path == "x.py" {
            [PY, PY_SWAPPED, PY_OPEN]
        } else {
            [TS, TS_SWAPPED, TS_FETCH]
        };
        let [base, code, import] = imports;
        let base = parts(path, base, was);
        let code = parts(path, code, now);
        let import = parts(path, import, was);
        check(name, &[path], [&base, &code, &import], None);
    }
}

/// Code that does not read the other side's import keeps both import edits.
#[test]
fn a_name_that_is_not_read_from_the_imports_still_merges() {
    let local = "def top(open):\n    return open(1)\n\n";
    let words = "def top():\n    # open it\n    return c.open('open', open=1)\n\n";
    let inner = "def top():\n    from z import open\n    return open(1)\n\n";
    let hoisted = "try:\n    from mo import open\nexcept ImportError:\n    pass\n\n";
    let read = new_reader("x.py");
    let ts_local = "function top(fetch) {\n  return fetch(1);\n}\n\n";
    for (name, path, was, now) in [
        ("a parameter", "x.py", "", local.to_owned()),
        ("a comment, text and members", "x.py", "", words.to_owned()),
        ("an import in the function", "x.py", "", inner.to_owned()),
        ("only an old read", "x.py", read, read.to_owned()),
        (
            "base imports it under the block",
            "x.py",
            hoisted,
            format!("{hoisted}{read}"),
        ),
        ("a parameter in TS", "x.ts", "", ts_local.to_owned()),
    ] {
        let imports = if path == "x.py" {
            [PY, PY_SWAPPED, PY_OPEN]
        } else {
            [TS, TS_SWAPPED, TS_FETCH]
        };
        let [base, code, import] = imports;
        let base = parts(path, base, was);
        let code = parts(path, code, &now);
        let import = parts(path, import, was);
        for (o, t) in [(&code, &import), (&import, &code)] {
            let text = merge(path, &base, o, t).unwrap_or_else(|| panic!("{name}: a conflict"));
            assert!(text.contains(now.trim_end()), "{name}: {text}");
            let added = if path == "x.py" { "from mo" } else { "'./f'" };
            assert!(text.contains(added), "{name}: {text}");
        }
    }
}

/// Git's own clean merge stands: the two import edits are far apart.
#[test]
fn an_import_git_merges_clean_is_left_to_git() {
    let block = |first: &str, last: &str| format!("{first}import b1\nimport b2\nimport b3\n{last}");
    let base = parts("x.py", &block("import a\n", "from me import c\n"), "");
    let ours = parts(
        "x.py",
        &block("import a\n", "from me import c, d\n"),
        new_reader("x.py"),
    );
    let theirs = parts(
        "x.py",
        &block("import a\nfrom mo import open\n", "from me import c\n"),
        "",
    );
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let text = merge("x.py", &base, o, t).expect("git merges this clean");
        assert!(text.contains("from mo import open\n"), "{text}");
    }
}

/// Base's code and the code of the side that does not import the name, which
/// the other side's new import binds (`open` in Python, `fetch` in TS and
/// `max` in Go).
type Edit = (&'static str, &'static str, &'static str, &'static str);

/// The three versions of an [`Edit`].
fn edited(path: &str, was: &str, now: &str) -> [String; 3] {
    let imports = CAPTURES.iter().find(|c| c.path == path).unwrap().imports;
    let [base, code, import] = imports;
    [(base, was), (code, now), (import, was)].map(|(i, c)| parts(path, i, c))
}

/// The side only edited a line that read the name before: the import was
/// written for that read.
const SAME_READS: &[Edit] = &[
    (
        "an edited line",
        "x.py",
        "def f(a):\n    return a and open(a)\n\n",
        "def f(a):\n    return a and c and open(a)\n\n",
    ),
    (
        "a method",
        "x.py",
        "class K:\n    def f(self):\n        return open(1)\n\n",
        "class K:\n    def f(self):\n        return open(2)\n\n",
    ),
    (
        "one of two reads is gone",
        "x.py",
        "def f(a):\n    open(1)\n    return open(a)\n\n",
        "def f(a):\n    return open(a, 2)\n\n",
    ),
    (
        "a top-level statement",
        "x.py",
        "X = open(1)\n\n",
        "X = open(2)\n\n",
    ),
    (
        "a method in TS",
        "x.ts",
        "class K {\n  f(a) {\n    return a && fetch(a);\n  }\n}\n\n",
        "class K {\n  f(a) {\n    return a && c && fetch(a);\n  }\n}\n\n",
    ),
    (
        "an arrow function",
        "x.ts",
        "export const f = (a) => fetch(a);\n\n",
        "export const f = (a) => a && fetch(a);\n\n",
    ),
    (
        "a Go method",
        "x.go",
        "func (k K) f() int {\n\treturn max(1, 2)\n}\n\n",
        "func (k K) f() int {\n\treturn max(1, 3)\n}\n\n",
    ),
];

#[test]
fn an_edited_line_that_already_read_the_name_merges() {
    for (name, path, was, now) in SAME_READS {
        let [base, code, import] = edited(path, was, now);
        for (o, t) in [(&code, &import), (&import, &code)] {
            let text = merge(path, &base, o, t).unwrap_or_else(|| panic!("{name}: a conflict"));
            assert!(text.contains(now.trim_end()), "{name}: {text}");
        }
    }
}

const GAINED_READS: &[Edit] = &[
    (
        "an edited line gains the read",
        "x.py",
        "def f(a):\n    return a\n\n",
        "def f(a):\n    return open(a)\n\n",
    ),
    (
        "a second read on the same line",
        "x.py",
        "def f(a):\n    return open(a)\n\n",
        "def f(a):\n    return open(a) or open(1)\n\n",
    ),
    (
        "a second read on a line of its own",
        "x.py",
        "def f(a):\n    return open(a)\n\n",
        "def f(a):\n    open(1)\n    return open(a)\n\n",
    ),
    (
        "the read moves to another function",
        "x.py",
        "def f(a):\n    return open(a)\n\n\ndef g(a):\n    return a\n\n",
        "def f(a):\n    return a\n\n\ndef g(a):\n    return open(a)\n\n",
    ),
    (
        "a method of another class",
        "x.py",
        "class K:\n    def f(self):\n        return open(1)\n\n",
        "class L:\n    def f(self):\n        return open(2)\n\n",
    ),
    (
        "a local binding is taken away beside a read",
        "x.py",
        "def f(a):\n    open(1)\n\n    def g(open):\n        return open(a)\n\n",
        "def f(a):\n    open(1)\n\n    def g():\n        return open(a)\n\n",
    ),
    (
        "two definitions of one name",
        "x.py",
        "def f(a):\n    return open(a)\n\n\ndef f(a):\n    return a\n\n",
        "def f(a):\n    return a\n\n\ndef f(a):\n    return open(a, 1)\n\n",
    ),
    (
        "another top-level variable",
        "x.py",
        "X = open(1)\n\n",
        "Y = open(2)\n\n",
    ),
    (
        "a top-level statement beside an edited one",
        "x.py",
        "X = open(1)\n\n",
        "X = open(2)\nY = open(1)\n\n",
    ),
    (
        "base bound it at the top level",
        "x.py",
        "open = c\n\n\ndef f(a):\n    return open(a)\n\n",
        "def f(a):\n    return open(a, 1)\n\n",
    ),
    (
        "a second read in TS",
        "x.ts",
        "function f(a) {\n  return fetch(a);\n}\n\n",
        "function f(a) {\n  return fetch(a) || fetch(1);\n}\n\n",
    ),
    (
        "a second read in Go",
        "x.go",
        "func f() int {\n\treturn max(1, 2)\n}\n\n",
        "func f() int {\n\treturn max(1, max(2, 3))\n}\n\n",
    ),
];

#[test]
fn a_definition_that_gains_a_read_conflicts() {
    for (name, path, was, now) in GAINED_READS {
        let [base, code, import] = edited(path, was, now);
        check(name, &[path], [&base, &code, &import], None);
    }
}

/// Code of base and of ours, which has the import `c` of base on a changed line.
struct Reflow {
    name: &'static str,
    path: &'static str,
    base: &'static str,
    ours: &'static str,
}

/// Ours only wraps or joins lines.
const REFLOWED: &[Reflow] = &[
    Reflow {
        name: "JSX attributes joined, as in cal.com's insights-call-history-view",
        path: "x.tsx",
        base: "function g() {\n  return (\n    <P\n      id={1}\n      c={c}\n      size={25}\n    >\n      <T />\n    </P>\n  );\n}\n",
        ours: "function g() {\n  return (\n    <P id={1} c={c} size={25}>\n      <T />\n    </P>\n  );\n}\n",
    },
    Reflow {
        name: "arguments wrapped, with the formatter's comma",
        path: "x.ts",
        base: "function g() {\n  return f(c, [1, 2]);\n}\n",
        ours: "function g() {\n  return f(\n    c,\n    [1, 2],\n  );\n}\n",
    },
    Reflow {
        name: "another line of the function says something else",
        path: "x.ts",
        base: "function g() {\n  const x = 1;\n  log(x);\n  return f(c, x);\n}\n",
        ours: "function g() {\n  const x = 2;\n  log(x);\n  return f(\n    c,\n    x\n  );\n}\n",
    },
    Reflow {
        name: "a statement outside of every function",
        path: "x.js",
        base: "f(c, 1);\n",
        ours: "f(\n  c,\n  1\n);\n",
    },
    Reflow {
        name: "arguments wrapped",
        path: "x.py",
        base: "def g():\n    return f(c, 1)\n",
        ours: "def g():\n    return f(\n        c,\n        1,\n    )\n",
    },
    Reflow {
        name: "a backslash",
        path: "x.py",
        base: "def g():\n    return c.x and f(1)\n",
        ours: "def g():\n    return c.x \\\n        and f(1)\n",
    },
    Reflow {
        name: "arguments wrapped",
        path: "x.go",
        base: "func g() int {\n\treturn f(c.X, 1)\n}\n",
        ours: "func g() int {\n\treturn f(\n\t\tc.X,\n\t\t1,\n\t)\n}\n",
    },
];

/// Ours changes what the line says, however little.
const REWORDED: &[Reflow] = &[
    Reflow {
        name: "a comment's second half becomes code",
        path: "x.ts",
        base: "function g() {\n  // see c.run();\n  return 1;\n}\n",
        ours: "function g() {\n  // see\n  c.run();\n  return 1;\n}\n",
    },
    Reflow {
        name: "a call behind a return is reached",
        path: "x.js",
        base: "function g() {\n  return\n  c(1);\n}\n",
        ours: "function g() {\n  return c(1);\n}\n",
    },
    Reflow {
        name: "a statement leaves its block",
        path: "x.py",
        base: "def g(a):\n    if a:\n        f(1)\n        c(1)\n",
        ours: "def g(a):\n    if a:\n        f(1)\n    c(1)\n",
    },
    Reflow {
        name: "an argument is gone",
        path: "x.ts",
        base: "function g() {\n  return c(\n    1,\n    2\n  );\n}\n",
        ours: "function g() {\n  return c(1);\n}\n",
    },
    Reflow {
        name: "a tuple of one",
        path: "x.py",
        base: "def g():\n    return (c)\n",
        ours: "def g():\n    return (\n        c,\n    )\n",
    },
    Reflow {
        name: "a hole in an array",
        path: "x.js",
        base: "function g() {\n  return [c,];\n}\n",
        ours: "function g() {\n  return [\n    c,\n    ,\n  ];\n}\n",
    },
    Reflow {
        name: "text in a template",
        path: "x.ts",
        base: "function g() {\n  return `${c} a`;\n}\n",
        ours: "function g() {\n  return `${c}\n a`;\n}\n",
    },
    Reflow {
        name: "reflowed, and there twice",
        path: "x.ts",
        base: "function g() {\n  f(c, 1);\n}\n",
        ours: "function g() {\n  f(\n    c,\n    1\n  );\n  f(c, 1);\n}\n",
    },
    Reflow {
        name: "reflowed, and the parameter that hid the import is gone",
        path: "x.ts",
        base: "function g(c: F) {\n  return f(c, 1);\n}\n",
        ours: "function g() {\n  return f(\n    c,\n    1\n  );\n}\n",
    },
    Reflow {
        name: "reflowed in a function of another name",
        path: "x.ts",
        base: "function g() {\n  return f(c, 1);\n}\n",
        ours: "function h() {\n  return f(\n    c,\n    1\n  );\n}\n",
    },
];

fn reflow(r: &Reflow) -> [String; 3] {
    let [base, ours, theirs] = rebound_c(r.path);
    [
        format!("{base}{}", r.base),
        format!("{ours}{}", r.ours),
        format!("{theirs}{}", r.base),
    ]
}

/// A line that says the same in another layout is not new code.
#[test]
fn a_reflowed_use_of_the_rebound_import_merges() {
    for r in REFLOWED {
        let [base, ours, theirs] = reflow(r);
        let import = if r.path == "x.go" { "m/z" } else { "other" };
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let text = merge(r.path, &base, o, t)
                .unwrap_or_else(|| panic!("{}: {}: a conflict", r.name, r.path));
            assert!(text.contains(r.ours), "{}: {text}", r.name);
            assert!(text.contains(import), "{}: {text}", r.name);
        }
    }
}

#[test]
fn a_reworded_use_of_the_rebound_import_conflicts() {
    for r in REWORDED {
        let [base, ours, theirs] = reflow(r);
        check(r.name, &[r.path], [&base, &ours, &theirs], None);
    }
}

/// The names merge inside one statement asks the same of edited functions.
#[test]
fn a_reflowed_use_beside_a_changed_name_list_merges() {
    let r = &REBINDS[0];
    let [base, ours, theirs] = [
        js(r.base, "f(X, 1)", None),
        js(r.ours, "f(X, 1)", None),
        js(r.theirs, "f(\n    X,\n    1\n  )", None),
    ];
    let want = js(r.merged, "f(\n    X,\n    1\n  )", None);
    check(r.name, r.paths, [&base, &ours, &theirs], Some(&want));
}
