//! Rust scanner tests, through `plan` and `apply_to_file`.

use crate::refactor::{apply_to_file, plan, Op, RefactorError, SigChange, SourceFile};

/// Files as (path, text).
type Files<'a> = &'a [(&'a str, &'a str)];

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

/// Run `op` over `files`; the rewritten files as (path, text), unchanged
/// files left out.
fn run(files: &[(&str, &str)], op: &Op) -> Result<Vec<(String, String)>, RefactorError> {
    let srcs: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    let p = plan(&srcs, op)?;
    Ok(p.changes
        .into_iter()
        .map(|c| (c.path, c.new_text))
        .collect())
}

fn changed<'a>(out: &'a [(String, String)], path: &str) -> Option<&'a str> {
    out.iter().find(|(p, _)| p == path).map(|(_, t)| t.as_str())
}

const M: &str = "pub fn foo(a: u32, b: u32) -> u32 {\n    a + b\n}\n\npub fn bar() -> u32 {\n    foo(1, 2)\n}\n\nimpl S {\n    fn foo(&self) {}\n}\npub struct S;\n\nfn method(s: &S) {\n    s.foo();\n}\n\nmod child {\n    fn g() -> u32 {\n        super::foo(3, 4)\n    }\n}\n";

#[test]
fn rename_across_the_crate() {
    let lib = "pub mod m;\nmod n;\nmod o;\n";
    let n = "use crate::m::foo;\n\nfn x() -> u32 {\n    foo(1, 2) + crate::m::foo(0, 0)\n}\n";
    let o = "use crate::m::{foo as f, bar};\nuse crate::m;\n\nfn y() -> u32 {\n    f(1, 2) + bar() + m::foo(5, 6)\n}\n";
    let other = "fn foo() {}\nfn z() {\n    foo();\n}\n";
    let t = "use mycrate::m::foo;\n\n#[test]\nfn t() {\n    assert_eq!(foo(1, 1), mycrate::m::foo(1, 1));\n}\n";
    let files = [
        ("mycrate/src/lib.rs", lib),
        ("mycrate/src/m.rs", M),
        ("mycrate/src/n.rs", n),
        ("mycrate/src/o.rs", o),
        ("mycrate/src/other.rs", other),
        ("mycrate/tests/t.rs", t),
        (
            "othercrate/src/lib.rs",
            "pub fn foo() {}\nfn k() { foo(); }\n",
        ),
    ];
    let out = run(&files, &rename("mycrate/src/m.rs", "sum")).unwrap();
    let paths: Vec<&str> = out.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            "mycrate/src/m.rs",
            "mycrate/src/n.rs",
            "mycrate/src/o.rs",
            "mycrate/tests/t.rs"
        ]
    );
    let m = changed(&out, "mycrate/src/m.rs").unwrap();
    assert_eq!(
        m,
        M.replace("pub fn foo(", "pub fn sum(")
            .replace("    foo(1, 2)", "    sum(1, 2)")
            .replace("super::foo(3", "super::sum(3")
    );
    // The method `foo` and the call `s.foo()` are untouched.
    assert!(m.contains("fn foo(&self)") && m.contains("s.foo();"));
    assert_eq!(
        changed(&out, "mycrate/src/n.rs").unwrap(),
        "use crate::m::sum;\n\nfn x() -> u32 {\n    sum(1, 2) + crate::m::sum(0, 0)\n}\n"
    );
    assert_eq!(
        changed(&out, "mycrate/src/o.rs").unwrap(),
        "use crate::m::{sum as f, bar};\nuse crate::m;\n\nfn y() -> u32 {\n    f(1, 2) + bar() + m::sum(5, 6)\n}\n"
    );
    assert_eq!(
        changed(&out, "mycrate/tests/t.rs").unwrap(),
        "use mycrate::m::sum;\n\n#[test]\nfn t() {\n    assert_eq!(sum(1, 1), mycrate::m::sum(1, 1));\n}\n"
    );
}

#[test]
fn rename_cases() {
    // (name, files (first defines), expected text of each changed file)
    let cases: &[(&str, Files, Files)] = &[
        (
            "lib root and a child file through super and self",
            &[
                ("src/lib.rs", "mod a;\npub fn foo() {}\nfn main2() { self::foo(); }\n"),
                ("src/a.rs", "use super::foo;\nfn x() { foo() }\n"),
            ],
            &[
                ("src/lib.rs", "mod a;\npub fn sum() {}\nfn main2() { self::sum(); }\n"),
                ("src/a.rs", "use super::sum;\nfn x() { sum() }\n"),
            ],
        ),
        (
            "mod.rs file, nested use tree and glob",
            &[
                ("src/a/b/mod.rs", "pub fn foo() {}\n"),
                ("src/c.rs", "use crate::a::{b::{foo}, x};\nfn k() { foo(); }\n"),
                ("src/d.rs", "use crate::a::b::*;\nfn k() { let f = foo; f(); }\n"),
                ("src/e.rs", "fn k() { foo(); }\nfn foo() {}\n"),
            ],
            &[
                ("src/a/b/mod.rs", "pub fn sum() {}\n"),
                ("src/c.rs", "use crate::a::{b::{sum}, x};\nfn k() { sum(); }\n"),
                ("src/d.rs", "use crate::a::b::*;\nfn k() { let f = sum; f(); }\n"),
            ],
        ),
        (
            "test module in the defining file",
            &[(
                "src/m.rs",
                "pub fn foo() -> u8 { 1 }\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn t() { assert_eq!(foo(), 1); }\n}\n",
            )],
            &[(
                "src/m.rs",
                "pub fn sum() -> u8 { 1 }\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn t() { assert_eq!(sum(), 1); }\n}\n",
            )],
        ),
        (
            "macro arguments",
            &[(
                "src/m.rs",
                "fn foo(x: u8) -> u8 { x }\nfn k() {\n    println!(\"{}\", foo(1));\n    let v = vec![foo(2), self::foo(3)];\n    x.foo();\n}\n",
            )],
            &[(
                "src/m.rs",
                "fn sum(x: u8) -> u8 { x }\nfn k() {\n    println!(\"{}\", sum(1));\n    let v = vec![sum(2), self::sum(3)];\n    x.foo();\n}\n",
            )],
        ),
        (
            "a binary reaches the library by name",
            &[
                ("tool-kit/src/m.rs", "pub fn foo() {}\n"),
                ("tool-kit/src/bin/run.rs", "fn main() { tool_kit::m::foo(); }\n"),
                ("tool-kit/examples/e.rs", "use tool_kit::m;\nfn main() { m::foo(); }\n"),
            ],
            &[
                ("tool-kit/src/m.rs", "pub fn sum() {}\n"),
                ("tool-kit/src/bin/run.rs", "fn main() { tool_kit::m::sum(); }\n"),
                ("tool-kit/examples/e.rs", "use tool_kit::m;\nfn main() { m::sum(); }\n"),
            ],
        ),
        (
            "same name in another module and a field are not touched",
            &[
                ("src/m.rs", "pub fn foo() {}\n"),
                ("src/n.rs", "mod inner { pub fn foo() {} }\nfn k(s: S) { inner::foo(); s.foo; crate::m::foo(); }\n"),
            ],
            &[
                ("src/m.rs", "pub fn sum() {}\n"),
                ("src/n.rs", "mod inner { pub fn foo() {} }\nfn k(s: S) { inner::foo(); s.foo; crate::m::sum(); }\n"),
            ],
        ),
    ];
    for (name, files, want) in cases {
        let out = run(files, &rename(files[0].0, "sum")).unwrap_or_else(|e| panic!("{name}: {e}"));
        let got: Vec<(&str, &str)> = out.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        assert_eq!(&got, want, "{name}");
    }
}

#[test]
fn refusals() {
    let shadowed = |e: &RefactorError| matches!(e, RefactorError::Shadowed { .. });
    let collision = |e: &RefactorError| matches!(e, RefactorError::Collision { .. });
    let cannot = |e: &RefactorError| matches!(e, RefactorError::CannotRewrite { .. });
    let nodef = |e: &RefactorError| matches!(e, RefactorError::NoDefinition { .. });
    type Check = fn(&RefactorError) -> bool;
    let ren = rename("src/m.rs", "sum");
    let sg = sig(
        "src/m.rs",
        vec![SigChange::Remove {
            index: 0,
            name: None,
        }],
    );
    let cases: Vec<(&str, Files, &Op, Check)> = vec![
        ("let shadows", &[("src/m.rs", "fn foo(x: u8) {}\nfn k() { let foo = 1; }\n")], &ren, shadowed),
        ("param shadows", &[("src/m.rs", "fn foo(x: u8) {}\nfn k(foo: u8) {}\n")], &ren, shadowed),
        ("closure param shadows", &[("src/m.rs", "fn foo(x: u8) {}\nfn k() { let c = |foo| foo; }\n")], &ren, shadowed),
        ("match binding shadows", &[("src/m.rs", "fn foo(x: u8) {}\nfn k(o: Option<u8>) { match o { Some(foo) => {}, None => {} } }\n")], &ren, shadowed),
        ("nested fn shadows", &[("src/m.rs", "fn foo(x: u8) {}\nfn k() { fn foo() {} foo(); }\n")], &ren, shadowed),
        ("static shadows in importer", &[("src/m.rs", "pub fn foo(x: u8) {}\n"), ("src/n.rs", "use crate::m::foo;\nfn k() { foo(1); }\nmod z { static foo: u8 = 1; }\n")], &ren, shadowed),
        ("other use shadows", &[("src/m.rs", "pub fn foo(x: u8) {}\nfn k() { foo(1); }\nmod z { use crate::other::foo; }\n")], &ren, shadowed),
        ("collision: item in defining file", &[("src/m.rs", "fn foo(x: u8) {}\nfn sum() {}\n")], &ren, collision),
        ("collision: local in importer", &[("src/m.rs", "pub fn foo(x: u8) {}\n"), ("src/n.rs", "use crate::m::foo;\nfn k() { let sum = 2; foo(sum); }\n")], &ren, collision),
        ("collision: glob importer defines it", &[("src/m.rs", "pub fn foo(x: u8) {}\n"), ("src/n.rs", "use crate::m::*;\nfn sum() {}\nfn k() { foo(1); }\n")], &ren, collision),
        ("collision: prelude name", &[("src/m.rs", "fn foo(x: u8) {}\nfn k() { foo(1); sum(2); }\n")], &ren, collision),
        ("two definitions", &[("src/m.rs", "#[cfg(unix)]\nfn foo(x: u8) {}\n#[cfg(not(unix))]\nfn foo(x: u8) {}\n")], &ren, nodef),
        ("not a free fn", &[("src/m.rs", "struct S;\nimpl S { fn foo(&self) {} }\nmod i { pub fn foo() {} }\n")], &ren, nodef),
        ("used as a value", &[("src/m.rs", "fn foo(x: u8) -> u8 { x }\nfn k(v: Vec<u8>) { v.into_iter().map(foo); }\n")], &sg, cannot),
        ("signature in a macro", &[("src/m.rs", "fn foo(x: u8) -> u8 { x }\nfn k() { println!(\"{}\", foo(1)); }\n")], &sg, cannot),
        ("field shorthand", &[("src/m.rs", "fn foo(x: u8) {}\nfn k() { S { foo }; }\n")], &ren, cannot),
        ("unknown crate name at the repo root", &[("src/m.rs", "pub fn foo(x: u8) {}\n"), ("tests/t.rs", "use whatever::m::foo;\n")], &ren, cannot),
    ];
    for (name, files, op, check) in cases {
        match run(files, op) {
            Err(e) => assert!(check(&e), "{name}: {e:?}"),
            Ok(out) => panic!("{name}: expected a refusal, got {out:?}"),
        }
    }
}

#[test]
fn signature_changes() {
    let m = "pub fn foo(a: u32, b: u32) -> u32 {\n    a + b\n}\n\nfn k() -> u32 {\n    foo(1, 2) + self::foo::<u8>(3, 4)\n}\n";
    let n = "use crate::m::foo as f;\nfn x() -> u32 { f(5, 6) + crate::m::foo(7, 8) }\n";
    let cases: &[(Vec<SigChange>, &str, &str)] = &[
        (
            vec![SigChange::Add {
                index: 0,
                param: "ctx: &Ctx".into(),
                arg: "&ctx".into(),
            }],
            "pub fn foo(ctx: &Ctx, a: u32, b: u32) -> u32 {\n    a + b\n}\n\nfn k() -> u32 {\n    foo(&ctx, 1, 2) + self::foo::<u8>(&ctx, 3, 4)\n}\n",
            "use crate::m::foo as f;\nfn x() -> u32 { f(&ctx, 5, 6) + crate::m::foo(&ctx, 7, 8) }\n",
        ),
        (
            vec![SigChange::Remove { index: 1, name: None }],
            "pub fn foo(a: u32) -> u32 {\n    a + b\n}\n\nfn k() -> u32 {\n    foo(1) + self::foo::<u8>(3)\n}\n",
            "use crate::m::foo as f;\nfn x() -> u32 { f(5) + crate::m::foo(7) }\n",
        ),
        (
            vec![SigChange::Move { from: 0, to: 1 }],
            "pub fn foo(b: u32, a: u32) -> u32 {\n    a + b\n}\n\nfn k() -> u32 {\n    foo(2, 1) + self::foo::<u8>(4, 3)\n}\n",
            "use crate::m::foo as f;\nfn x() -> u32 { f(6, 5) + crate::m::foo(8, 7) }\n",
        ),
    ];
    for (changes, want_m, want_n) in cases {
        let op = sig("src/m.rs", changes.clone());
        let out = run(&[("src/m.rs", m), ("src/n.rs", n)], &op).unwrap();
        assert_eq!(changed(&out, "src/m.rs"), Some(*want_m), "{changes:?}");
        assert_eq!(changed(&out, "src/n.rs"), Some(*want_n), "{changes:?}");
    }
}

#[test]
fn signature_params_named_from_the_definition() {
    let m = "pub fn foo(mut a: u32, (x, y): (u8, u8)) {}\n";
    let out = plan(
        &[SourceFile {
            path: "src/m.rs",
            text: m,
        }],
        &sig(
            "src/m.rs",
            vec![SigChange::Remove {
                index: 0,
                name: None,
            }],
        ),
    )
    .unwrap();
    assert_eq!(
        out.op,
        sig(
            "src/m.rs",
            vec![SigChange::Remove {
                index: 0,
                name: Some("a".into())
            }]
        )
    );
    assert_eq!(out.changes[0].new_text, "pub fn foo((x, y): (u8, u8)) {}\n");
}

#[test]
fn apply_to_one_file() {
    let op = rename("mycrate/src/m.rs", "sum");
    // A caller another branch added.
    assert_eq!(
        apply_to_file(
            &op,
            "mycrate/src/new.rs",
            "use crate::m;\nfn k() { m::foo(); }\n"
        )
        .unwrap(),
        Some("use crate::m;\nfn k() { m::sum(); }\n".to_string())
    );
    // Out of scope: another crate, or no reference.
    assert_eq!(
        apply_to_file(
            &op,
            "other/src/new.rs",
            "use crate::m;\nfn k() { m::foo(); }\n"
        )
        .unwrap(),
        None
    );
    assert_eq!(
        apply_to_file(
            &op,
            "mycrate/src/new.rs",
            "fn foo() {}\nfn k() { foo(); }\n"
        )
        .unwrap(),
        None
    );
    // The defining file no longer defines it: nothing to rewrite.
    assert_eq!(
        apply_to_file(&op, "mycrate/src/m.rs", "fn other() { x.foo(); }\n").unwrap(),
        None
    );
}

#[test]
fn locate_module_paths() {
    use super::locate;
    let cases: &[(&str, &str, &str, bool, &[&str])] = &[
        ("src/lib.rs", "", "", true, &[]),
        ("src/main.rs", "", "", true, &[]),
        (
            "crates/yonk-core/src/a/b.rs",
            "crates/yonk-core",
            "",
            true,
            &["a", "b"],
        ),
        ("crates/x/src/a/b/mod.rs", "crates/x", "", true, &["a", "b"]),
        (
            "crates/x/src/bin/tool.rs",
            "crates/x",
            "bin/tool",
            false,
            &[],
        ),
        (
            "crates/x/src/bin/tool/util.rs",
            "crates/x",
            "bin/tool",
            false,
            &["util"],
        ),
        (
            "crates/yonk-core/tests/x.rs",
            "crates/yonk-core",
            "tests/x",
            false,
            &[],
        ),
        ("tests/common/mod.rs", "", "tests/common", false, &[]),
        ("benches/b/main.rs", "", "benches/b", false, &[]),
    ];
    for (path, root, unit, lib, module) in cases {
        let l = locate(path).unwrap();
        assert_eq!(
            (l.root.as_str(), l.unit.as_str(), l.lib, l.module.clone()),
            (
                *root,
                *unit,
                *lib,
                module.iter().map(|s| s.to_string()).collect::<Vec<_>>()
            ),
            "{path}"
        );
    }
    assert_eq!(
        locate("crates/yonk-core/src/x.rs")
            .unwrap()
            .crate_name(&Default::default())
            .as_deref(),
        Some("yonk_core")
    );
    assert_eq!(
        locate("src/x.rs").unwrap().crate_name(&Default::default()),
        None
    );
}
