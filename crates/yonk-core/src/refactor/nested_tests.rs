//! Signature changes on nested calls to the target (`foo(a, foo(b))`), in
//! every language (bead yonk-24fy.6): the inner call is rewritten first and
//! composed into the outer call's splice.

use crate::refactor::{apply_to_file, plan, Op, SigChange, SourceFile};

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

fn swap() -> SigChange {
    SigChange::Move { from: 0, to: 1 }
}

/// The new text of the one file `path`, after `op` over that file alone.
fn run(path: &str, src: &str, op: &Op) -> String {
    let files = [SourceFile { path, text: src }];
    let p = plan(&files, op).unwrap_or_else(|e| panic!("{path}: {e:?}"));
    p.changes
        .iter()
        .find(|c| c.path == path)
        .map_or_else(|| src.to_string(), |c| c.new_text.clone())
}

#[test]
fn nested_calls_are_rewritten_in_every_language() {
    // (path, source, change, expected)
    let cases: &[(&str, &str, SigChange, &str)] = &[
        (
            "src/lib.ts",
            "export function foo(a: number, b?: number): number {\n  return a;\n}\nexport const v = foo(1, foo(2, 3));\n",
            add(0, "ctx: Ctx", "ctx"),
            "export function foo(ctx: Ctx, a: number, b?: number): number {\n  return a;\n}\nexport const v = foo(ctx, 1, foo(ctx, 2, 3));\n",
        ),
        (
            // Two nested calls in one list, one of them nested again.
            "src/lib.ts",
            "export function foo(a: number, b: number): number {\n  return a;\n}\nexport const v = foo(foo(1, 2), foo(3, foo(4, 5)));\n",
            swap(),
            "export function foo(b: number, a: number): number {\n  return a;\n}\nexport const v = foo(foo(foo(5, 4), 3), foo(2, 1));\n",
        ),
        (
            "pkg/lib.py",
            "def foo(a, b=0):\n    return a\n\n\nx = foo(1, foo(2))\ny = foo(foo(foo(3)))\n",
            add(0, "ctx", "ctx"),
            "def foo(ctx, a, b=0):\n    return a\n\n\nx = foo(ctx, 1, foo(ctx, 2))\ny = foo(ctx, foo(ctx, foo(ctx, 3)))\n",
        ),
        (
            "m/a.go",
            "package m\n\nfunc foo(a int, b int) int { return a + b }\n\nfunc g() int { return foo(1, foo(2, 3)) }\n",
            add(2, "c int", "0"),
            "package m\n\nfunc foo(a int, b int, c int) int { return a + b }\n\nfunc g() int { return foo(1, foo(2, 3, 0), 0) }\n",
        ),
        (
            "src/m.rs",
            "pub fn foo(a: u32, b: u32) -> u32 {\n    a + b\n}\n\npub fn bar() -> u32 {\n    foo(1, foo(2, 3))\n}\n",
            swap(),
            "pub fn foo(b: u32, a: u32) -> u32 {\n    a + b\n}\n\npub fn bar() -> u32 {\n    foo(foo(3, 2), 1)\n}\n",
        ),
    ];
    for (path, src, change, want) in cases {
        let op = sig(path, vec![change.clone()]);
        assert_eq!(run(path, src, &op), *want, "{path}: {change:?}");
    }
}

#[test]
fn nested_calls_replay_in_one_file() {
    // The merge-time replay (`apply_to_file`) composes nested calls too.
    let src = "def foo(a):\n    return a\n\n\nx = foo(foo(1))\n";
    let op = sig("lib.py", vec![add(1, "b=None", "2")]);
    let out = apply_to_file(&op, "lib.py", src)
        .expect("replays")
        .expect("changes");
    assert!(out.contains("x = foo(foo(1, 2), 2)"), "{out}");
}

#[test]
fn a_removed_argument_takes_its_nested_call_with_it() {
    let src = "export function foo(a: number, b: number): number {\n  return a;\n}\nexport const v = foo(1, foo(2, 3));\n";
    let op = sig(
        "lib.ts",
        vec![SigChange::Remove {
            index: 1,
            name: None,
        }],
    );
    let out = run("lib.ts", src, &op);
    assert!(out.contains("foo(a: number)"), "{out}");
    assert!(out.contains("export const v = foo(1);"), "{out}");
}
