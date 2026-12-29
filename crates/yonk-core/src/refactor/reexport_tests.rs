//! Re-exports through `plan`, per language: a module that re-exports the
//! target under its name (a TS barrel, a Python `__init__.py`, a Rust
//! `pub use`) is an extra defining module, so its importers are renamed and
//! their calls re-signatured too.

use crate::refactor::{apply_to_file, plan, Op, RefactorError, SigChange, SourceFile};

fn rename(file: &str, to: &str) -> Op {
    Op::Rename {
        file: file.into(),
        symbol: "foo".into(),
        to: to.into(),
        via: Vec::new(),
    }
}

fn sig(file: &str, changes: Vec<SigChange>) -> Op {
    Op::Signature {
        file: file.into(),
        symbol: "foo".into(),
        changes,
        via: Vec::new(),
    }
}

fn add0(param: &str, arg: &str) -> SigChange {
    SigChange::Add {
        index: 0,
        param: param.into(),
        arg: arg.into(),
    }
}

/// (description, files as (path, text), operation, expected outcome).
type Case = (&'static str, Vec<(&'static str, &'static str)>, Op, Want);

enum Want {
    /// These files (path, new text) change; every other file is untouched.
    Ok(&'static [(&'static str, &'static str)]),
    Collision(&'static str, usize),
    CannotRewrite(&'static str, usize),
    Shadowed(&'static str, usize),
}

fn check(name: &str, files: &[(&str, &str)], op: &Op, want: &Want) {
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    match (want, plan(&sources, op)) {
        (Want::Ok(expected), Ok(p)) => {
            let changed: Vec<(&str, &str)> = p
                .changes
                .iter()
                .map(|c| (c.path.as_str(), c.new_text.as_str()))
                .collect();
            assert_eq!(&changed, expected, "{name}");
            for (path, text) in files {
                let planned = expected.iter().find(|(p, _)| p == path).map(|(_, t)| *t);
                // Replay of the recorded operation, which names the
                // re-exporters, rewrites every file exactly as the plan did
                // (bead yonk-skgm).
                let replayed = apply_to_file(&p.op, path, text).unwrap();
                assert_eq!(replayed.as_deref(), planned, "{name}: replay of {path}");
                // An operation recorded without them (an older trailer)
                // can't follow a barrel; it may leave an importer of one
                // alone, but never rewrites a file differently.
                if let Some(replayed) = apply_to_file(op, path, text).unwrap() {
                    assert_eq!(
                        Some(replayed.as_str()),
                        planned,
                        "{name}: bare replay of {path}"
                    );
                }
            }
        }
        (Want::Collision(f, l), Err(RefactorError::Collision { file, line, .. })) => {
            assert_eq!((file.as_str(), line), (*f, *l), "{name}")
        }
        (Want::CannotRewrite(f, l), Err(RefactorError::CannotRewrite { file, line, .. })) => {
            assert_eq!((file.as_str(), line), (*f, *l), "{name}")
        }
        (Want::Shadowed(f, l), Err(RefactorError::Shadowed { file, line })) => {
            assert_eq!((file.as_str(), line), (*f, *l), "{name}")
        }
        (_, got) => panic!("{name}: unexpected {got:?}"),
    }
}

fn run(cases: &[Case]) {
    for (name, files, op, want) in cases {
        check(name, files, op, want);
    }
}

const TS_LIB: &str = "export function foo(a: number): number {\n  return a;\n}\n";

#[test]
fn typescript_barrels() {
    run(&[
        (
            "named barrel, a barrel of the barrel, namespace import of it",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/index.ts", "export { foo } from './lib';\nexport { other } from './other';\n"),
                ("index.ts", "export { foo } from './src';\n"),
                ("src/app.ts", "import { foo } from '.';\nfoo(1);\n"),
                ("main.ts", "import { foo } from './index';\nimport * as api from './src/index';\nfoo(2);\napi.foo(3);\n"),
                ("other.ts", "import { foo } from './src/other';\nfoo(4);\n"),
            ],
            rename("src/lib.ts", "bar"),
            Want::Ok(&[
                ("src/lib.ts", "export function bar(a: number): number {\n  return a;\n}\n"),
                ("src/index.ts", "export { bar } from './lib';\nexport { other } from './other';\n"),
                ("index.ts", "export { bar } from './src';\n"),
                ("src/app.ts", "import { bar } from '.';\nbar(1);\n"),
                ("main.ts", "import { bar } from './index';\nimport * as api from './src/index';\nbar(2);\napi.bar(3);\n"),
            ]),
        ),
        (
            "export * barrel: the barrel is unchanged, its importers are renamed",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/index.ts", "export * from './lib';\n"),
                ("app.ts", "import { foo as f, foo } from './src';\nf(1);\nfoo(2);\n"),
            ],
            rename("src/lib.ts", "bar"),
            Want::Ok(&[
                ("src/lib.ts", "export function bar(a: number): number {\n  return a;\n}\n"),
                ("app.ts", "import { bar as f, bar } from './src';\nf(1);\nbar(2);\n"),
            ]),
        ),
        (
            "import then export: a local re-export",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/api.ts", "import { foo } from './lib';\nexport { foo };\n"),
                ("app.ts", "import { foo } from './src/api';\nfoo(1);\n"),
            ],
            rename("src/lib.ts", "bar"),
            Want::Ok(&[
                ("src/lib.ts", "export function bar(a: number): number {\n  return a;\n}\n"),
                ("src/api.ts", "import { bar } from './lib';\nexport { bar };\n"),
                ("app.ts", "import { bar } from './src/api';\nbar(1);\n"),
            ]),
        ),
        (
            "an aliased re-export keeps its alias; its importers are untouched",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/index.ts", "export { foo as legacy } from './lib';\n"),
                ("app.ts", "import { legacy } from './src';\nlegacy(1);\n"),
            ],
            rename("src/lib.ts", "bar"),
            Want::Ok(&[
                ("src/lib.ts", "export function bar(a: number): number {\n  return a;\n}\n"),
                ("src/index.ts", "export { bar as legacy } from './lib';\n"),
            ]),
        ),
        (
            "the barrel already exports the new name",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/index.ts", "export { foo } from './lib';\nexport { bar } from './x';\n"),
            ],
            rename("src/lib.ts", "bar"),
            Want::Collision("src/index.ts", 2),
        ),
        (
            "an importer of the barrel already binds the new name",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/index.ts", "export * from './lib';\n"),
                ("app.ts", "import { foo } from './src';\nconst bar = 1;\nfoo(bar);\n"),
            ],
            rename("src/lib.ts", "bar"),
            Want::Collision("app.ts", 2),
        ),
        (
            "export * barrel that also stars another module may export the new name",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/index.ts", "export * from './x';\nexport * from './lib';\n"),
            ],
            rename("src/lib.ts", "bar"),
            Want::CannotRewrite("src/index.ts", 1),
        ),
        (
            "signature change reaches callers through the barrel",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/index.ts", "export { foo } from './lib';\n"),
                ("app.ts", "import { foo } from './src';\nimport * as api from './src';\nfoo(1);\napi.foo(2);\n"),
            ],
            sig("src/lib.ts", vec![add0("ctx: Ctx", "ctx")]),
            Want::Ok(&[
                ("src/lib.ts", "export function foo(ctx: Ctx, a: number): number {\n  return a;\n}\n"),
                ("app.ts", "import { foo } from './src';\nimport * as api from './src';\nfoo(ctx, 1);\napi.foo(ctx, 2);\n"),
            ]),
        ),
        (
            "signature change through an aliased re-export is refused",
            vec![
                ("src/lib.ts", TS_LIB),
                ("src/index.ts", "import { foo } from './lib';\nexport { foo as legacy };\n"),
            ],
            sig("src/lib.ts", vec![add0("ctx: Ctx", "ctx")]),
            Want::CannotRewrite("src/index.ts", 2),
        ),
    ]);
}

const PY_LIB: &str = "def foo(a):\n    return a\n";

#[test]
fn python_init_reexports() {
    run(&[
        (
            "package __init__ re-export: from-imports and attribute uses",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "from .lib import foo\n\n__all__ = ['foo']\n",
                ),
                ("app.py", "from pkg import foo\n\nfoo(1)\n"),
                ("main.py", "import pkg\n\npkg.foo(2)\n"),
                (
                    "sub/run.py",
                    "from .. import pkg\nfrom ..pkg import foo as f\n\npkg.foo(3)\nf(4)\n",
                ),
                ("other.py", "from pkg.other import foo\n\nfoo(5)\n"),
            ],
            rename("pkg/lib.py", "bar"),
            Want::Ok(&[
                ("pkg/lib.py", "def bar(a):\n    return a\n"),
                (
                    "pkg/__init__.py",
                    "from .lib import bar\n\n__all__ = ['bar']\n",
                ),
                ("app.py", "from pkg import bar\n\nbar(1)\n"),
                ("main.py", "import pkg\n\npkg.bar(2)\n"),
                (
                    "sub/run.py",
                    "from .. import pkg\nfrom ..pkg import bar as f\n\npkg.bar(3)\nf(4)\n",
                ),
            ]),
        ),
        (
            "wildcard re-export: __init__ unchanged, importers renamed",
            vec![
                ("pkg/lib.py", PY_LIB),
                ("pkg/__init__.py", "from .lib import *\n"),
                ("app.py", "from pkg import foo\n\nfoo(1)\n"),
            ],
            rename("pkg/lib.py", "bar"),
            Want::Ok(&[
                ("pkg/lib.py", "def bar(a):\n    return a\n"),
                ("app.py", "from pkg import bar\n\nbar(1)\n"),
            ]),
        ),
        (
            "an import inside a function is no re-export",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "def lazy():\n    from .lib import foo\n    return foo(0)\n",
                ),
                ("app.py", "from pkg import foo\n\nfoo(1)\n"),
            ],
            rename("pkg/lib.py", "bar"),
            Want::Ok(&[
                ("pkg/lib.py", "def bar(a):\n    return a\n"),
                (
                    "pkg/__init__.py",
                    "def lazy():\n    from .lib import bar\n    return bar(0)\n",
                ),
            ]),
        ),
        (
            "signature change reaches callers through __init__",
            vec![
                ("pkg/lib.py", PY_LIB),
                ("pkg/__init__.py", "from .lib import foo\n"),
                (
                    "app.py",
                    "import pkg\nfrom pkg import foo\n\nfoo(1)\npkg.foo(2)\n",
                ),
            ],
            sig("pkg/lib.py", vec![add0("ctx", "ctx")]),
            Want::Ok(&[
                ("pkg/lib.py", "def foo(ctx, a):\n    return a\n"),
                (
                    "app.py",
                    "import pkg\nfrom pkg import foo\n\nfoo(ctx, 1)\npkg.foo(ctx, 2)\n",
                ),
            ]),
        ),
        (
            "signature change through an aliased __init__ re-export is refused",
            vec![
                ("pkg/lib.py", PY_LIB),
                ("pkg/__init__.py", "from .lib import foo as legacy\n"),
            ],
            sig("pkg/lib.py", vec![add0("ctx", "ctx")]),
            Want::CannotRewrite("pkg/__init__.py", 1),
        ),
    ]);
}

#[test]
fn python_guarded_reexports() {
    run(&[
        (
            "re-export under `if TYPE_CHECKING:`",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from .lib import foo\n",
                ),
                ("app.py", "from pkg import foo\n\nfoo(1)\n"),
            ],
            rename("pkg/lib.py", "bar"),
            Want::Ok(&[
                ("pkg/lib.py", "def bar(a):\n    return a\n"),
                (
                    "pkg/__init__.py",
                    "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from .lib import bar\n",
                ),
                ("app.py", "from pkg import bar\n\nbar(1)\n"),
            ]),
        ),
        (
            "re-export in `try:` with a harmless fallback",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "try:\n    from .lib import foo\nexcept ImportError:\n    pass\n",
                ),
                ("main.py", "import pkg\n\npkg.foo(2)\n"),
            ],
            rename("pkg/lib.py", "bar"),
            Want::Ok(&[
                ("pkg/lib.py", "def bar(a):\n    return a\n"),
                (
                    "pkg/__init__.py",
                    "try:\n    from .lib import bar\nexcept ImportError:\n    pass\n",
                ),
                ("main.py", "import pkg\n\npkg.bar(2)\n"),
            ]),
        ),
        (
            "wildcard re-export in `else:` / `finally:` branches",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "import sys\n\nif sys.version_info < (3, 8):\n    pass\nelse:\n    try:\n        pass\n    finally:\n        from .lib import *\n",
                ),
                ("app.py", "from pkg import foo\n\nfoo(1)\n"),
            ],
            rename("pkg/lib.py", "bar"),
            Want::Ok(&[
                ("pkg/lib.py", "def bar(a):\n    return a\n"),
                ("app.py", "from pkg import bar\n\nbar(1)\n"),
            ]),
        ),
        (
            "signature change reaches callers through a `try:` re-export",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "try:\n    from .lib import foo\nexcept ImportError:\n    pass\n",
                ),
                ("app.py", "from pkg import foo\n\nfoo(1)\n"),
            ],
            sig("pkg/lib.py", vec![add0("ctx", "ctx")]),
            Want::Ok(&[
                ("pkg/lib.py", "def foo(ctx, a):\n    return a\n"),
                ("app.py", "from pkg import foo\n\nfoo(ctx, 1)\n"),
            ]),
        ),
        (
            "signature change through an aliased `if TYPE_CHECKING:` re-export is refused",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from .lib import foo as legacy\n",
                ),
            ],
            sig("pkg/lib.py", vec![add0("ctx", "ctx")]),
            Want::CannotRewrite("pkg/__init__.py", 3),
        ),
        (
            "`try:` fallback binding the name to another function is refused",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "try:\n    from .lib import foo\nexcept ImportError:\n    from .slow import foo\n",
                ),
                ("app.py", "from pkg import foo\n\nfoo(1)\n"),
            ],
            rename("pkg/lib.py", "bar"),
            Want::Shadowed("pkg/__init__.py", 4),
        ),
        (
            "an import inside a class body or a loop is no re-export",
            vec![
                ("pkg/lib.py", PY_LIB),
                (
                    "pkg/__init__.py",
                    "class C:\n    from .lib import foo\n\nfor _ in ():\n    from .lib import foo\n",
                ),
                ("app.py", "from pkg import foo\n\nfoo(1)\n"),
            ],
            rename("pkg/lib.py", "bar"),
            Want::Ok(&[
                ("pkg/lib.py", "def bar(a):\n    return a\n"),
                (
                    "pkg/__init__.py",
                    "class C:\n    from .lib import bar\n\nfor _ in ():\n    from .lib import bar\n",
                ),
            ]),
        ),
    ]);
}

const RS_LIB: &str = "mod util;\npub use util::foo;\n";
const RS_UTIL: &str = "pub fn foo(a: i32) -> i32 {\n    a\n}\n";

#[test]
fn rust_pub_use() {
    run(&[
        (
            "pub use in lib.rs: crate paths, use of the re-export, other crates of the package",
            vec![
                ("k/src/lib.rs", RS_LIB),
                ("k/src/util.rs", RS_UTIL),
                ("k/src/app.rs", "use crate::foo;\n\nfn run() -> i32 {\n    foo(1) + crate::foo(2)\n}\n"),
                ("k/tests/it.rs", "use k::foo;\n\n#[test]\nfn t() {\n    foo(3);\n    k::foo(4);\n}\n"),
                ("j/src/lib.rs", "use crate::foo;\nfn g() {\n    foo(5);\n}\n"),
            ],
            rename("k/src/util.rs", "bar"),
            Want::Ok(&[
                ("k/src/lib.rs", "mod util;\npub use util::bar;\n"),
                ("k/src/util.rs", "pub fn bar(a: i32) -> i32 {\n    a\n}\n"),
                ("k/src/app.rs", "use crate::bar;\n\nfn run() -> i32 {\n    bar(1) + crate::bar(2)\n}\n"),
                ("k/tests/it.rs", "use k::bar;\n\n#[test]\nfn t() {\n    bar(3);\n    k::bar(4);\n}\n"),
            ]),
        ),
        (
            "glob pub use",
            vec![
                ("k/src/lib.rs", "mod util;\npub use util::*;\n"),
                ("k/src/util.rs", RS_UTIL),
                ("k/src/app.rs", "fn run() -> i32 {\n    crate::foo(1)\n}\n"),
            ],
            rename("k/src/util.rs", "bar"),
            Want::Ok(&[
                ("k/src/util.rs", "pub fn bar(a: i32) -> i32 {\n    a\n}\n"),
                ("k/src/app.rs", "fn run() -> i32 {\n    crate::bar(1)\n}\n"),
            ]),
        ),
        (
            "a private use is no re-export",
            vec![
                ("k/src/lib.rs", "mod util;\nuse util::foo;\nfn g() {\n    foo(0);\n}\n"),
                ("k/src/util.rs", RS_UTIL),
                ("k/src/app.rs", "fn run() {\n    other::foo(1);\n}\n"),
            ],
            rename("k/src/util.rs", "bar"),
            Want::Ok(&[
                ("k/src/lib.rs", "mod util;\nuse util::bar;\nfn g() {\n    bar(0);\n}\n"),
                ("k/src/util.rs", "pub fn bar(a: i32) -> i32 {\n    a\n}\n"),
            ]),
        ),
        (
            "signature change reaches callers through pub use",
            vec![
                ("k/src/lib.rs", RS_LIB),
                ("k/src/util.rs", RS_UTIL),
                ("k/src/app.rs", "use crate::foo;\n\nfn run() -> i32 {\n    foo(1) + crate::foo(2)\n}\n"),
            ],
            sig("k/src/util.rs", vec![add0("ctx: &Ctx", "ctx")]),
            Want::Ok(&[
                ("k/src/util.rs", "pub fn foo(ctx: &Ctx, a: i32) -> i32 {\n    a\n}\n"),
                ("k/src/app.rs", "use crate::foo;\n\nfn run() -> i32 {\n    foo(ctx, 1) + crate::foo(ctx, 2)\n}\n"),
            ]),
        ),
        (
            "signature change through an aliased pub use is refused",
            vec![
                ("k/src/lib.rs", "mod util;\npub use util::foo as legacy;\n"),
                ("k/src/util.rs", RS_UTIL),
            ],
            sig("k/src/util.rs", vec![add0("ctx: &Ctx", "ctx")]),
            Want::CannotRewrite("k/src/lib.rs", 2),
        ),
    ]);
}

/// The recorded operation names the re-exporting modules, in the order
/// found (a barrel of a barrel after the barrel), and only those.
#[test]
fn plan_records_the_reexporters() {
    type ViaCase<'a> = (&'a str, Vec<(&'a str, &'a str)>, Op, &'a [&'a str]);
    let cases: &[ViaCase] = &[
        (
            "TS barrels",
            vec![
                ("src/lib.ts", TS_LIB),
                ("index.ts", "export { foo } from './src';\n"),
                ("src/index.ts", "export * from './lib';\n"),
                ("src/app.ts", "import { foo } from './lib';\nfoo(1);\n"),
            ],
            rename("src/lib.ts", "bar"),
            &["src/index.ts", "index.ts"],
        ),
        (
            "Python __init__",
            vec![
                ("pkg/lib.py", PY_LIB),
                ("pkg/__init__.py", "from .lib import foo\n"),
            ],
            sig("pkg/lib.py", vec![add0("ctx", "ctx")]),
            &["pkg/__init__.py"],
        ),
        (
            "Rust pub use",
            vec![("k/src/lib.rs", RS_LIB), ("k/src/util.rs", RS_UTIL)],
            rename("k/src/util.rs", "bar"),
            &["k/src/lib.rs"],
        ),
        (
            "no re-exporter",
            vec![("src/lib.ts", TS_LIB)],
            rename("src/lib.ts", "bar"),
            &[],
        ),
    ];
    for (name, files, op, want) in cases {
        let sources: Vec<SourceFile> = files
            .iter()
            .map(|(path, text)| SourceFile { path, text })
            .collect();
        let p = plan(&sources, op).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(p.op.via(), *want, "{name}");
        // A `via` passed in is ignored: plan finds its own.
        let stale = op.clone().with_via(vec!["nowhere.ts".into()]);
        assert_eq!(plan(&sources, &stale).unwrap().op, p.op, "{name}");
    }
}
