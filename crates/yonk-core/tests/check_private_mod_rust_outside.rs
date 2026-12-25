//! A Rust module one side makes private, and a use the other side adds of a
//! path through it in the arguments of a standard macro:
//! `println!("{}", crate::a::b::f())` (bead yonk-1lp83.176).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that narrows the
/// module, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    narrowed: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, narrowed: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(narrowed, using);
    assert_eq!(merged, merge(using, narrowed), "{path}");
    File {
        path,
        base: base.into(),
        narrowed: narrowed.into(),
        using: using.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const LIB: &str = "pub mod a;\npub mod c;\n";
const A: &str = "pub mod b;\npub use b::f;\n";
const C: &str = "pub fn c() {}\n";
const USER: &str = "src/c.rs";

/// `src/a.rs`, where `pub mod b` becomes private.
fn narrowed() -> File {
    file("src/a.rs", A, &A.replace("pub mod", "mod"), A)
}

/// The module made private, and `src/c.rs` changed from `base` to `using`.
fn changed(base: &str, using: &str) -> Vec<File> {
    vec![same("src/lib.rs", LIB), narrowed(), file(USER, base, base, using)]
}

/// The module made private, and `using` as the new text of `src/c.rs`.
fn used(using: &str) -> Vec<File> {
    changed(C, using)
}

/// A function with `statement` as its body.
fn body(statement: &str) -> String {
    format!("pub fn c() {{\n    {statement}\n}}\n")
}

/// The module made private, and `statement` added to the function `c`.
fn stated(statement: &str) -> Vec<File> {
    used(&body(statement))
}

/// Every finding, of any kind, when `side` narrows the module.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.narrowed, &f.using),
                MergeSide::Theirs => (&f.using, &f.narrowed),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged: &f.merged,
            }
        })
        .collect();
    check_merge(&versions)
}

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.narrowed, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `src/c.rs`, in both side orders.
fn assert_found(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(USER.into()),
            kind: FindingKind::BrokenReference,
            symbol: "b".into(),
            side: Some(side),
            message: format!(
                "{s} made `mod b` private, but {o} added a use of `a::b` \
                 from outside its parent module"
            ),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_parses(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

const PRINT: &str = "println!(\"{}\", crate::a::b::f());";

#[test]
fn a_path_in_println_is_reported() {
    assert_found("rust-private-mod-macro", &stated(PRINT));
}

#[test]
fn a_path_in_any_standard_value_macro_is_reported() {
    for statement in [
        "assert_eq!(crate::a::b::f(), 1);",
        "assert!(!(crate::a::b::f() == 1));",
        "let _ = vec![crate::a::b::f(); 2];",
        "std::println!(\"{}\", crate::a::b::f());",
        "::core::assert_eq!(1, crate::a::b::f());",
        "println!(\"{}\", format!(\"{}\", crate::a::b::f()));",
        "println!(\"{:?}\", [1].map(|_| crate::a::b::f()));",
        "println!(\"{x}\", x = super::a::b::f());",
        "println!(\"{}\", crate::a::r#b::f());",
        "println!(\"{}\", crate::a::/* here */b::f());",
        "println!(\"{}\", crate::a::b::default());",
        "println!(\"{}\", crate::a::b::T::<u8>::new());",
        "println!(\"é {}\", crate::a::b::f());",
    ] {
        assert_found(statement, &stated(statement));
    }
}

#[test]
fn a_path_through_an_import_is_reported() {
    let call = body("println!(\"{}\", a::b::f());");
    assert_found("import", &used(&format!("use crate::a;\n\n{call}")));
}

#[test]
fn another_macro_s_arguments_are_left_out() {
    no_finding(
        [
            "foo!(crate::a::b::f());",
            "foo::println!(\"{}\", crate::a::b::f());",
            "let _ = matches!(1, crate::a::b::X);",
            "println!(\"{}\", stringify!(crate::a::b::f()));",
            "println!(\"{}\", foo!(format!(\"{}\", crate::a::b::f())));",
            "println!(\"{}\", foo::format!(\"{}\", crate::a::b::f()));",
            "println!(\"{}\", crate::a::b::name!());",
            "println!(\"{}\", { #[foo(crate::a::b::f)] 1 });",
        ]
        .map(|s| (s, stated(s)))
        .into(),
    );
}

#[test]
fn a_macro_with_a_standard_name_is_left_out() {
    let print = body(PRINT);
    let own = "macro_rules! println {\n    ($($t:tt)*) => {};\n}\n";
    let mut elsewhere = stated(PRINT);
    elsewhere.push(same("src/m.rs", own));
    let unparsed = |text: &str| {
        let mut files = stated(PRINT);
        files.push(same("src/n.rs", &format!("{text}fn (\n")));
        files
    };
    let nested = body("println!(\"{}\", format!(\"{}\", crate::a::b::f()));");
    no_finding(vec![
        ("own macro", used(&format!("{own}\n{print}"))),
        ("import", used(&format!("use other::println;\n\n{print}"))),
        ("import in the function", stated(&format!("use other::println;\n    {PRINT}"))),
        ("nested", used(&format!("use other::format;\n\n{nested}"))),
        ("other file", elsewhere),
    ]);
    // A file that does not parse: only its text can tell.
    for side in SIDES {
        assert_eq!(findings(&unparsed(own), side), [], "unparsed ({side:?})");
        let other = own.replace("println", "other");
        assert_eq!(findings(&unparsed(&other), side).len(), 1, "{side:?}");
    }
}

#[test]
fn what_only_looks_like_a_path_is_left_out() {
    no_finding(vec![
        ("string", stated("println!(\"crate::a::b::f()\");")),
        ("raw string", stated("println!(\"{}\", r#\"crate::a::b::f()\"#);")),
        ("comment", stated("println!(\"\" /* crate::a::b::f() */);")),
        ("other crate", stated("println!(\"{}\", ::a::b::f());")),
        ("not imported", stated("println!(\"{}\", a::b::f());")),
        ("the module's name alone", stated("println!(\"{}\", b);")),
    ]);
}

#[test]
fn arguments_that_declare_items_are_left_out() {
    let import = |item: &str| {
        let print = body(&format!("println!(\"{{}}\", {{ {item} a::b::f() }});"));
        used(&format!("use crate::a;\n\n{print}"))
    };
    no_finding(vec![
        ("use", import("use other::a;")),
        ("mod", import("mod a {}")),
        ("struct", import("struct a;")),
        ("extern crate", import("extern crate other as a;")),
    ]);
}

#[test]
fn a_module_that_is_reachable_or_unclear_is_left_out() {
    let user = || file(USER, C, C, &body(PRINT));
    let with = |a: File| vec![same("src/lib.rs", LIB), a, user()];
    let cfg = format!("#[cfg(unix)]\n{A}");
    let to = |vis: &str| file("src/a.rs", A, &A.replace("pub mod", vis), A);
    let inside = format!("{A}\n{}", body(PRINT));
    no_finding(vec![
        (
            "under cfg",
            with(file("src/a.rs", &cfg, &cfg.replace("pub mod", "mod"), &cfg)),
        ),
        ("pub(crate)", with(to("pub(crate) mod"))),
        ("pub(super)", with(to("pub(super) mod"))),
        ("re-export", stated("println!(\"{}\", crate::a::f());")),
        (
            "inside the parent module",
            vec![
                same("src/lib.rs", LIB),
                file("src/a.rs", A, &A.replace("pub mod", "mod"), &inside),
            ],
        ),
    ]);
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let print = body(PRINT);
    let private = A.replace("pub mod", "mod");
    let mut narrowing_side_uses = stated(PRINT);
    narrowing_side_uses.push(file("src/d.rs", "", &print, ""));
    no_finding(vec![
        ("only narrowed", vec![same("src/lib.rs", LIB), narrowed(), same(USER, C)]),
        (
            "only used",
            vec![same("src/lib.rs", LIB), same("src/a.rs", A), file(USER, C, C, &print)],
        ),
        (
            "private in base",
            vec![
                same("src/lib.rs", LIB),
                same("src/a.rs", &private),
                file(USER, C, C, &print),
            ],
        ),
        ("use in base", changed(&print, &format!("{print}\nfn y() {{}}\n"))),
        ("narrowing side is broken", narrowing_side_uses),
        (
            "moved from another macro",
            changed(&print.replace("println!", "foo!"), &print),
        ),
        (
            "moved into a macro",
            changed(&body("crate::a::b::f();"), &print),
        ),
    ]);
}

#[test]
fn odd_arguments_do_not_panic() {
    for statement in [
        "println!();",
        "println!(crate::);",
        "println!(::);",
        "println!(!(b));",
        "println!(#[b]);",
        "println!(crate::a::b::);",
        "println!(\"é\", é::b::ü);",
    ] {
        for side in SIDES {
            assert_eq!(findings(&stated(statement), side), [], "{statement}");
        }
    }
}
