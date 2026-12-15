//! End-to-end tests of the Python scanner through `plan` and
//! `apply_to_file`.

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

fn add(index: usize, param: &str, arg: &str) -> SigChange {
    SigChange::Add {
        index,
        param: param.into(),
        arg: arg.into(),
    }
}

/// Run `op` over `files`; the resulting text of every file (unchanged ones
/// included), in input order.
fn run(files: &[(&str, &str)], op: &Op) -> Result<Vec<String>, RefactorError> {
    let sf: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    let p = plan(&sf, op)?;
    Ok(files
        .iter()
        .map(|(path, text)| {
            p.changes
                .iter()
                .find(|c| c.path == *path)
                .map_or_else(|| text.to_string(), |c| c.new_text.clone())
        })
        .collect())
}

#[test]
fn renames_across_imports() {
    let lib = "__all__ = ['foo', 'other']\n\n\n@cache\nasync def foo(a, b=1):\n    return a\n\n\ndef other():\n    return foo(1)\n\n\nclass C:\n    def foo(self):\n        return self.foo()\n";
    let files = [
        ("pkg/lib.py", lib),
        ("pkg/app.py", "from pkg.lib import foo\n\nfoo(1)\nx = foo\n"),
        ("pkg/alias.py", "from pkg.lib import foo as f\n\nf(2)\n"),
        (
            "main.py",
            "import pkg.lib\nimport pkg.lib as m\n\npkg.lib.foo(3)\nm.foo(4)\n",
        ),
        (
            "pkg/rel.py",
            "from .lib import foo\nfrom . import lib\n\nfoo()\nlib.foo()\n",
        ),
        ("pkg/sub/up.py", "from ..lib import foo as g\n\ng()\n"),
        ("other.py", "def foo():\n    pass\n\nfoo()\n"),
        ("star.py", "from pkg.lib import *\n\nfoo()\n"),
    ];
    let out = run(&files, &rename("pkg/lib.py", "bar")).unwrap();
    assert_eq!(
        out[0],
        lib.replace("'foo'", "'bar'")
            .replace("async def foo", "async def bar")
            .replace("return foo(1)", "return bar(1)")
    );
    assert_eq!(out[1], "from pkg.lib import bar\n\nbar(1)\nx = bar\n");
    assert_eq!(out[2], "from pkg.lib import bar as f\n\nf(2)\n");
    assert_eq!(
        out[3],
        "import pkg.lib\nimport pkg.lib as m\n\npkg.lib.bar(3)\nm.bar(4)\n"
    );
    assert_eq!(
        out[4],
        "from .lib import bar\nfrom . import lib\n\nbar()\nlib.bar()\n"
    );
    assert_eq!(out[5], "from ..lib import bar as g\n\ng()\n");
    assert_eq!(out[6], files[6].1, "an unrelated foo is untouched");
    assert_eq!(out[7], "from pkg.lib import *\n\nbar()\n");
}

#[test]
fn package_init_and_src_layout() {
    let files = [
        ("src/pkg/__init__.py", "def foo():\n    pass\n"),
        ("src/pkg/a.py", "from pkg import foo\nfoo()\n"),
        ("src/pkg/b.py", "from . import foo\nfoo()\n"),
        ("tests/t.py", "import pkg\npkg.foo()\n"),
        ("tests/u.py", "from src.pkg import foo\nfoo()\n"),
    ];
    let out = run(&files, &rename("src/pkg/__init__.py", "bar")).unwrap();
    assert_eq!(out[0], "def bar():\n    pass\n");
    assert_eq!(out[1], "from pkg import bar\nbar()\n");
    assert_eq!(out[2], "from . import bar\nbar()\n");
    assert_eq!(out[3], "import pkg\npkg.bar()\n");
    assert_eq!(out[4], "from src.pkg import bar\nbar()\n");
}

#[test]
fn signature_changes() {
    let lib = "def foo(a, b, verbose=False):\n    pass\n";
    let app =
        "from lib import foo as f\nimport lib\n\nf(1, 2)\nlib.foo(1, 2, verbose=True)\nf(1, b=2)\n";
    let files = [("lib.py", lib), ("app.py", app)];
    let cases: Vec<(Vec<SigChange>, &str, &str)> = vec![
        (
            vec![add(0, "ctx", "ctx")],
            "def foo(ctx, a, b, verbose=False):\n    pass\n",
            "from lib import foo as f\nimport lib\n\nf(ctx, 1, 2)\nlib.foo(ctx, 1, 2, verbose=True)\nf(ctx, 1, b=2)\n",
        ),
        (
            vec![SigChange::Remove {
                index: 2,
                name: None,
            }],
            "def foo(a, b):\n    pass\n",
            "from lib import foo as f\nimport lib\n\nf(1, 2)\nlib.foo(1, 2)\nf(1, b=2)\n",
        ),
        (
            vec![add(3, "timeout: int = 5", "10")],
            "def foo(a, b, verbose=False, timeout: int = 5):\n    pass\n",
            "from lib import foo as f\nimport lib\n\nf(1, 2, timeout=10)\nlib.foo(1, 2, verbose=True, timeout=10)\nf(1, b=2, timeout=10)\n",
        ),
    ];
    for (changes, want_lib, want_app) in cases {
        let out = run(&files, &sig("lib.py", changes.clone())).unwrap();
        assert_eq!(out[0], want_lib, "{changes:?}");
        assert_eq!(out[1], want_app, "{changes:?}");
    }
    // Moving two positional parameters works on positional calls only.
    let pos = [
        ("lib.py", lib),
        ("app.py", "from lib import foo\nfoo(1, 2)\n"),
    ];
    let out = run(
        &pos,
        &sig("lib.py", vec![SigChange::Move { from: 0, to: 1 }]),
    )
    .unwrap();
    assert_eq!(out[0], "def foo(b, a, verbose=False):\n    pass\n");
    assert_eq!(out[1], "from lib import foo\nfoo(2, 1)\n");
    assert!(run(
        &files,
        &sig("lib.py", vec![SigChange::Move { from: 0, to: 1 }])
    )
    .is_err());
}

#[test]
fn params_cover_every_kind() {
    let lib = "def foo(a, b: int, /, c=1, *args, d: int = 2, **kw):\n    pass\n";
    let out = run(
        &[("lib.py", lib)],
        &sig(
            "lib.py",
            vec![SigChange::Remove {
                index: 4,
                name: None,
            }],
        ),
    )
    .unwrap();
    assert_eq!(
        out[0],
        "def foo(a, b: int, /, c=1, d: int = 2, **kw):\n    pass\n"
    );
}

#[test]
fn refusals() {
    let lib = "def foo(a):\n    pass\n";
    type Check = fn(&RefactorError) -> bool;
    let shadowed: Check = |e| matches!(e, RefactorError::Shadowed { .. });
    let collision: Check = |e| matches!(e, RefactorError::Collision { .. });
    let cannot: Check = |e| matches!(e, RefactorError::CannotRewrite { .. });
    let nodef: Check = |e| matches!(e, RefactorError::NoDefinition { .. });
    let r = rename("lib.py", "bar");
    let s = sig("lib.py", vec![add(0, "x", "1")]);
    let cases: Vec<(&str, &str, &Op, Check)> = vec![
        (
            "from lib import foo\ndef g(foo):\n    foo()\n",
            "",
            &r,
            shadowed,
        ),
        ("from lib import foo\nfoo = 1\n", "", &r, shadowed),
        (
            "from lib import foo\nfor foo in x:\n    pass\n",
            "",
            &r,
            shadowed,
        ),
        ("from lib import foo\n[1 for foo in x]\n", "", &r, shadowed),
        (
            "from lib import foo\nwith a() as foo:\n    pass\n",
            "",
            &r,
            shadowed,
        ),
        (
            "from lib import foo\ntry:\n    pass\nexcept E as foo:\n    pass\n",
            "",
            &r,
            shadowed,
        ),
        (
            "from lib import foo\ndef g():\n    global foo\n",
            "",
            &r,
            shadowed,
        ),
        (
            "from lib import foo\nclass foo:\n    pass\n",
            "",
            &r,
            shadowed,
        ),
        (
            "from lib import foo\nfrom other import foo\n",
            "",
            &r,
            shadowed,
        ),
        ("from lib import foo as f\nf = 2\n", "", &r, shadowed),
        ("from lib import foo\nlambda foo: 1\n", "", &r, shadowed),
        (
            "from lib import foo\nfrom os import *\nfoo()\n",
            "",
            &r,
            shadowed,
        ),
        ("import lib\nlib = 3\nlib.foo()\n", "", &r, shadowed),
        ("from lib import foo\nbar = 1\nfoo()\n", "", &r, collision),
        (
            "from lib import foo\nfrom x import bar\n",
            "",
            &r,
            collision,
        ),
        (
            "from lib import foo\ndef bar():\n    pass\n",
            "",
            &r,
            collision,
        ),
        ("from lib import foo\nx = [foo]\n", "", &s, cannot),
        ("import lib\ncb = lib.foo\n", "", &s, cannot),
        // `foo(foo(1))` is rewritten now, not refused: see `nested_tests`.
        ("", "def bar():\n    pass\n", &r, collision),
        ("", "def foo(b):\n    pass\n", &r, nodef),
    ];
    for (app, extra_lib, op, check) in cases {
        let lib_text = format!("{lib}{extra_lib}");
        let got = run(&[("lib.py", &lib_text), ("app.py", app)], op);
        match got {
            Err(e) if check(&e) => {}
            other => panic!("{app:?} / {extra_lib:?}: unexpected {other:?}"),
        }
    }
}

#[test]
fn methods_are_not_targets() {
    let lib = "class C:\n    def foo(self):\n        pass\n";
    assert!(matches!(
        run(&[("lib.py", lib)], &rename("lib.py", "bar")),
        Err(RefactorError::NoDefinition { .. })
    ));
}

#[test]
fn allowed_neighbours() {
    // A qualified-only file may bind the new name; a method or attribute
    // spelled like the target is not the target; a keyword `foo=` is not a
    // reference.
    let lib = "def foo():\n    pass\n";
    let app = "import lib\nbar = 1\n\n\nclass C:\n    def foo(self):\n        return self.foo()\n\n\nlib.foo()\nx.foo()\ng(foo=1)\n";
    let out = run(
        &[("lib.py", lib), ("app.py", app)],
        &rename("lib.py", "bar"),
    )
    .unwrap();
    assert_eq!(out[1], app.replace("lib.foo()", "lib.bar()"));
}

#[test]
fn apply_to_file_replays() {
    let op = rename("pkg/lib.py", "bar");
    let got = apply_to_file(&op, "pkg/new.py", "from .lib import foo\nfoo()\n").unwrap();
    assert_eq!(got.as_deref(), Some("from .lib import bar\nbar()\n"));
    assert_eq!(
        apply_to_file(&op, "pkg/x.py", "from other import foo\nfoo()\n").unwrap(),
        None
    );
    assert_eq!(apply_to_file(&op, "pkg/y.py", "print(1)\n").unwrap(), None);
    let s = sig("pkg/lib.py", vec![add(0, "ctx", "ctx")]);
    let got = apply_to_file(&s, "app.py", "from pkg import lib\nlib.foo(1)\n").unwrap();
    assert_eq!(
        got.as_deref(),
        Some("from pkg import lib\nlib.foo(ctx, 1)\n")
    );
}
