//! End-to-end tests of the Go scanner through `plan` and `apply_to_file`.

use crate::refactor::{apply_to_file, plan, Op, RefactorError, SigChange, SourceFile};

const LIB: &str = "package util

func Fetch(url string, retries int) error {
\treturn nil
}

func helper() error {
\treturn Fetch(\"a\", 1)
}
";

const SAME_PKG: &str = "package util

func run() {
\t_ = Fetch(\"b\", 2)
}
";

const OTHER_PKG: &str = "package main

import \"example.com/m/util\"

func main() {
\t_ = util.Fetch(\"c\", 3)
}
";

const ALIASED: &str = "package api

import (
\t\"fmt\"
\tu \"example.com/m/util\"
)

func Get() {
\tfmt.Println(u.Fetch(\"d\", 4))
}
";

/// Same function name in an unrelated package, and a method named `Fetch`.
const UNRELATED: &str = "package other

import \"example.com/m/util\"

type C struct{}

func (c C) Fetch(url string, retries int) error { return nil }

func Fetch(url string, retries int) error { return nil }

func use(c C) {
\t_ = c.Fetch(\"e\", 5)
\t_ = Fetch(\"f\", 6)
\t_ = util.Fetch(\"g\", 7)
}
";

fn files<'a>(extra: &[(&'a str, &'a str)]) -> Vec<SourceFile<'a>> {
    let mut v = vec![
        SourceFile {
            path: "util/fetch.go",
            text: LIB,
        },
        SourceFile {
            path: "util/run.go",
            text: SAME_PKG,
        },
        SourceFile {
            path: "cmd/main.go",
            text: OTHER_PKG,
        },
        SourceFile {
            path: "api/get.go",
            text: ALIASED,
        },
        SourceFile {
            path: "other/other.go",
            text: UNRELATED,
        },
    ];
    v.extend(extra.iter().map(|&(path, text)| SourceFile { path, text }));
    v
}

fn rename(to: &str) -> Op {
    Op::Rename {
        file: "util/fetch.go".into(),
        symbol: "Fetch".into(),
        to: to.into(),
        via: Vec::new(),
    }
}

fn sig(changes: Vec<SigChange>) -> Op {
    Op::Signature {
        file: "util/fetch.go".into(),
        symbol: "Fetch".into(),
        changes,
        via: Vec::new(),
    }
}

fn changed<'a>(p: &'a crate::refactor::Plan, path: &str) -> Option<&'a str> {
    p.changes
        .iter()
        .find(|c| c.path == path)
        .map(|c| c.new_text.as_str())
}

#[test]
fn renames_across_files_and_packages() {
    let p = plan(&files(&[]), &rename("Load")).unwrap();
    let def = changed(&p, "util/fetch.go").unwrap();
    assert!(def.contains("func Load(url string"), "{def}");
    assert!(def.contains("return Load(\"a\", 1)"), "{def}");
    assert!(changed(&p, "util/run.go")
        .unwrap()
        .contains("_ = Load(\"b\", 2)"));
    assert!(changed(&p, "cmd/main.go")
        .unwrap()
        .contains("util.Load(\"c\", 3)"));
    assert!(changed(&p, "api/get.go")
        .unwrap()
        .contains("u.Load(\"d\", 4)"));
    // The unrelated package: its own Fetch and the method stay; only the
    // qualified call to util.Fetch changes.
    let other = changed(&p, "other/other.go").unwrap();
    assert!(other.contains("func (c C) Fetch("), "{other}");
    assert!(other.contains("\nfunc Fetch(url"), "{other}");
    assert!(other.contains("c.Fetch(\"e\", 5)"), "{other}");
    assert!(other.contains("_ = Fetch(\"f\", 6)"), "{other}");
    assert!(other.contains("util.Load(\"g\", 7)"), "{other}");
    assert_eq!(p.changes.len(), 5);
}

#[test]
fn out_of_scope_files_are_untouched() {
    let cases: &[(&str, &str)] = &[
        // Not importing util at all; same name.
        (
            "x/x.go",
            "package x\n\nfunc Fetch() {}\n\nfunc a() { Fetch() }\n",
        ),
        // Importing a package whose path merely ends in another directory.
        (
            "y/y.go",
            "package y\n\nimport \"example.com/m/notutil\"\n\nfunc a() { notutil.Fetch() }\n",
        ),
        // A selector on a non-package operand.
        (
            "z/z.go",
            "package z\n\nimport \"example.com/m/util\"\n\nvar _ = util.X\n\nfunc a(s S) { s.Fetch() }\n",
        ),
        // Blank import.
        (
            "w/w.go",
            "package w\n\nimport _ \"example.com/m/util\"\n\nfunc Fetch() {}\n",
        ),
    ];
    for &(path, text) in cases {
        let p = plan(&files(&[(path, text)]), &rename("Load")).unwrap();
        assert!(changed(&p, path).is_none(), "{path}");
        assert_eq!(apply_to_file(&rename("Load"), path, text).unwrap(), None);
    }
}

#[test]
fn dot_import_and_external_test_package() {
    let dot = "package d\n\nimport . \"example.com/m/util\"\n\nfunc a() { _ = Fetch(\"x\", 1) }\n";
    let ext = "package util_test\n\nimport (\n\t\"testing\"\n\n\t\"example.com/m/util\"\n)\n\nfunc TestFetch(t *testing.T) { _ = util.Fetch(\"x\", 1) }\n";
    let p = plan(
        &files(&[("d/d.go", dot), ("util/fetch_test.go", ext)]),
        &rename("Load"),
    )
    .unwrap();
    assert!(changed(&p, "d/d.go")
        .unwrap()
        .contains("_ = Load(\"x\", 1)"));
    assert!(changed(&p, "util/fetch_test.go")
        .unwrap()
        .contains("util.Load(\"x\", 1)"));
}

#[test]
fn rewrites_signatures() {
    let add = SigChange::Add {
        index: 0,
        param: "ctx context.Context".into(),
        arg: "ctx".into(),
    };
    let cases: Vec<(SigChange, &str, &str)> = vec![
        (
            add,
            "func Fetch(ctx context.Context, url string, retries int) error",
            "util.Fetch(ctx, \"c\", 3)",
        ),
        (
            SigChange::Remove {
                index: 1,
                name: None,
            },
            "func Fetch(url string) error",
            "util.Fetch(\"c\")",
        ),
        (
            SigChange::Move { from: 0, to: 1 },
            "func Fetch(retries int, url string) error",
            "util.Fetch(3, \"c\")",
        ),
    ];
    for (change, def_want, call_want) in cases {
        let op = sig(vec![change.clone()]);
        let p = plan(&files(&[]), &op).unwrap();
        let def = changed(&p, "util/fetch.go").unwrap();
        assert!(def.contains(def_want), "{change:?}: {def}");
        let main = changed(&p, "cmd/main.go").unwrap();
        assert!(main.contains(call_want), "{change:?}: {main}");
        // The unrelated package's own Fetch and method are untouched.
        let other = changed(&p, "other/other.go").unwrap();
        assert!(other.contains("c.Fetch(\"e\", 5)") && other.contains("_ = Fetch(\"f\", 6)"));
        // The replay sees the same rewrite of one caller.
        let replayed = apply_to_file(&p.op, "cmd/main.go", OTHER_PKG).unwrap();
        assert_eq!(replayed.as_deref(), Some(main));
    }
    // Remove fills in the parameter's name.
    let p = plan(
        &files(&[]),
        &sig(vec![SigChange::Remove {
            index: 1,
            name: None,
        }]),
    )
    .unwrap();
    assert_eq!(
        p.op,
        sig(vec![SigChange::Remove {
            index: 1,
            name: Some("retries".into())
        }])
    );
}

fn refuses(extra: &[(&str, &str)], op: &Op) -> RefactorError {
    plan(&files(extra), op).expect_err("refused")
}

#[test]
fn refusals() {
    let add = || {
        sig(vec![SigChange::Add {
            index: 0,
            param: "ctx context.Context".into(),
            arg: "ctx".into(),
        }])
    };
    // Variadic call: `util.Fetch(xs...)` can't be rewritten.
    let variadic =
        "package v\n\nimport \"example.com/m/util\"\n\nfunc a(xs []string) { util.Fetch(xs...) }\n";
    assert!(matches!(
        refuses(&[("v/v.go", variadic)], &add()),
        RefactorError::CannotRewrite { .. }
    ));

    // Grouped parameters refuse a signature change, not a rename.
    let grouped = "package g\n\nfunc F(a, b int) {}\n";
    let gfiles = [SourceFile {
        path: "g/g.go",
        text: grouped,
    }];
    let gop = Op::Signature {
        file: "g/g.go".into(),
        symbol: "F".into(),
        changes: vec![SigChange::Remove {
            index: 0,
            name: None,
        }],
        via: Vec::new(),
    };
    match plan(&gfiles, &gop) {
        Err(RefactorError::CannotRewrite { why, .. }) => assert!(why.contains("grouped"), "{why}"),
        other => panic!("{other:?}"),
    }
    let gren = Op::Rename {
        file: "g/g.go".into(),
        symbol: "F".into(),
        to: "G".into(),
        via: Vec::new(),
    };
    assert!(plan(&gfiles, &gren).is_ok());

    // Used as a value while the signature changes.
    let value = "package util\n\nvar f = Fetch\n";
    assert!(matches!(
        refuses(&[("util/value.go", value)], &add()),
        RefactorError::CannotRewrite { .. }
    ));
    // ...but a rename renames it.
    let p = plan(&files(&[("util/value.go", value)]), &rename("Load")).unwrap();
    assert!(changed(&p, "util/value.go")
        .unwrap()
        .contains("var f = Load"));

    // Nested calls while the signature changes: rewritten, not refused
    // (bead yonk-24fy.6).
    let nested = "package util\n\nfunc n() { Fetch(\"x\", Fetch(\"y\", 1)) }\n";
    let p = plan(&files(&[("util/nested.go", nested)]), &add()).unwrap();
    assert!(changed(&p, "util/nested.go")
        .unwrap()
        .contains("Fetch(ctx, \"x\", Fetch(ctx, \"y\", 1))"));

    // Shadowing in the same package: local, parameter, range var, named
    // result, a second definition.
    for shadow in [
        "package util\n\nfunc s() { Fetch := 1; _ = Fetch }\n",
        "package util\n\nfunc s(Fetch int) {}\n",
        "package util\n\nfunc s() { for _, Fetch := range []int{} { _ = Fetch } }\n",
        "package util\n\nfunc s() (Fetch int) { return }\n",
        "package util\n\nfunc Fetch(url string, retries int) error { return nil }\n",
        "package util\n\ntype Fetch int\n",
    ] {
        assert!(
            matches!(
                refuses(&[("util/shadow.go", shadow)], &rename("Load")),
                RefactorError::Shadowed { .. }
            ),
            "{shadow}"
        );
    }
    // Shadowing the package name in another package.
    let pkg_shadow = "package q\n\nimport \"example.com/m/util\"\n\nfunc a() {\n\t_ = util.Fetch(\"x\", 1)\n\tutil := 3\n\t_ = util\n}\n";
    assert!(matches!(
        refuses(&[("q/q.go", pkg_shadow)], &rename("Load")),
        RefactorError::Shadowed { line: 7, .. }
    ));

    // Collisions with the new name in the package.
    for collide in [
        "package util\n\nfunc Load() {}\n",
        "package util\n\nvar Load = 1\n",
        "package util\n\ntype Load struct{}\n",
        "package util\n\nfunc c() { Load := 1; _ = Load }\n",
    ] {
        assert!(
            matches!(
                refuses(&[("util/c.go", collide)], &rename("Load")),
                RefactorError::Collision { .. }
            ),
            "{collide}"
        );
    }
    // A field or method named like the new name is no collision.
    let field =
        "package util\n\ntype T struct{ Load int }\n\nfunc (T) Load() {}\n\nvar _ = T{Load: 1}\n";
    assert!(plan(&files(&[("util/f.go", field)]), &rename("Load")).is_ok());

    // Changing exportedness.
    match refuses(&[], &rename("load")) {
        RefactorError::CannotRewrite { why, line, .. } => {
            assert!(why.contains("exported"));
            assert_eq!(line, 3);
        }
        other => panic!("{other:?}"),
    }

    // No definition, or two.
    assert!(matches!(
        plan(
            &files(&[]),
            &Op::Rename {
                file: "util/run.go".into(),
                symbol: "Fetch".into(),
                to: "Load".into(),
                via: Vec::new()
            }
        ),
        Err(RefactorError::NoDefinition { .. })
    ));
    // A method is not a package-level function.
    let method = [SourceFile {
        path: "m/m.go",
        text: "package m\n\ntype T struct{}\n\nfunc (T) F() {}\n",
    }];
    assert!(matches!(
        plan(
            &method,
            &Op::Rename {
                file: "m/m.go".into(),
                symbol: "F".into(),
                to: "G".into(),
                via: Vec::new()
            }
        ),
        Err(RefactorError::NoDefinition { .. })
    ));
}

#[test]
fn struct_key_with_the_name_is_not_a_reference() {
    let key = "package util\n\ntype Opts struct{ Fetch int }\n\nvar _ = Opts{Fetch: 1}\n";
    let p = plan(&files(&[("util/k.go", key)]), &rename("Load")).unwrap();
    assert!(changed(&p, "util/k.go").is_none());
}

#[test]
fn major_version_import_binds_the_module_name() {
    let def = "package util\n\nfunc F() {}\n";
    let user = "package main\n\nimport \"example.com/util/v2\"\n\nfunc main() { util.F() }\n";
    let fs = [
        SourceFile {
            path: "v2/util.go",
            text: def,
        },
        SourceFile {
            path: "cmd/main.go",
            text: user,
        },
    ];
    let p = plan(
        &fs,
        &Op::Rename {
            file: "v2/util.go".into(),
            symbol: "F".into(),
            to: "G".into(),
            via: Vec::new(),
        },
    )
    .unwrap();
    assert!(changed(&p, "cmd/main.go").unwrap().contains("util.G()"));
}
