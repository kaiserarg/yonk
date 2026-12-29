//! A call with the old number of arguments, or a variant that is gone, in the
//! arguments of a standard Rust macro: `println!("{}", crate::a::f(1))` and
//! `vec![crate::a::E::A]` (bead yonk-1lp83.214).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// definition, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changing: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, changing: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(changing, using);
    assert_eq!(merged, merge(using, changing), "{path}");
    File {
        path,
        base: base.into(),
        changing: changing.into(),
        using: using.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const A: &str = "src/a.rs";
const B: &str = "src/b.rs";
const MODS: &str = "pub mod a;\npub mod b;\n";
const MANIFEST: &str = "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const F: &str = "pub fn f(a: i32) -> i32 { a }\n";
const F2: &str = "pub fn f(a: i32, b: i32) -> i32 { a + b }\n";
const E: &str = "pub enum E { A, B }\n";
const E2: &str = "pub enum E { A2, B }\n";
const CALL: &str = "pub fn u() { println!(\"{}\", crate::a::f(1)); }\n";
const VARIANT: &str = "pub fn u() -> Vec<crate::a::E> { vec![crate::a::E::A] }\n";

/// A crate where one side turns `src/a.rs` from `old` to `new` and the other
/// adds `user`.
fn krate(old: &str, new: &str, user: &str) -> Vec<File> {
    vec![
        same("src/lib.rs", MODS),
        file(A, old, new, old),
        file(B, "", "", &format!("{}\n", user.trim_end())),
    ]
}

/// Every finding, of any kind, when `side` changes the definition.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.changing, &f.using),
                MergeSide::Theirs => (&f.using, &f.changing),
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
        for src in [&f.base, &f.changing, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding in both side orders. `{S}` and `{O}` in `message` stand
/// for the side that changes the definition and the other one.
fn found(name: &str, files: &[File], path: &str, kind: FindingKind, symbol: &str, message: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind,
            symbol: symbol.into(),
            side: Some(side),
            message: message.replace("{S}", s).replace("{O}", o),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

const F_MESSAGE: &str =
    "{S} changed `f` to take 2 arguments, but {O} added 1 call with 1 argument in a macro's arguments";
const E_MESSAGE: &str =
    "{S} renamed or removed the variant `E::A`, but {O} added 1 use of it in a macro's arguments";

fn call_found(name: &str, files: &[File], path: &str) {
    found(
        name,
        files,
        path,
        FindingKind::ArityMismatch,
        "f",
        F_MESSAGE,
    );
}

fn variant_found(name: &str, files: &[File], path: &str) {
    found(
        name,
        files,
        path,
        FindingKind::BrokenReference,
        "E::A",
        E_MESSAGE,
    );
}

fn nothing_found(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(files, side), [], "{name} ({side:?})");
    }
}

fn silent_calls(users: &[(&str, &str)]) {
    for (name, user) in users {
        nothing_found(name, &krate(F, F2, user));
    }
}

fn silent_variants(users: &[(&str, &str)]) {
    for (name, user) in users {
        nothing_found(name, &krate(E, E2, user));
    }
}

#[test]
fn the_beads_cases_are_reported() {
    let mut files = krate(F, F2, CALL);
    files.push(same("Cargo.toml", MANIFEST));
    call_found("rs-arity-macro", &files, B);
    let mut files = krate(E, E2, VARIANT);
    files.push(same("Cargo.toml", MANIFEST));
    variant_found("rs-variant-macro", &files, B);
}

#[test]
fn every_standard_macro_is_looked_into() {
    for call in [
        "assert!(X)",
        "assert_eq!(X, 1)",
        "assert_ne!(1, X, \"no\")",
        "dbg!(X)",
        "debug_assert!(X)",
        "debug_assert_eq!(1, X)",
        "debug_assert_ne!(X, 1)",
        "eprint!(\"{}\", X)",
        "eprintln!(\"{}\", X)",
        "format!(\"{}\", X)",
        "format_args!(\"{}\", X)",
        "panic!(\"{}\", X)",
        "print!(\"{}\", X)",
        "println!(\"{x}\", x = X)",
        "todo!(\"{}\", X)",
        "unimplemented!(\"{}\", X)",
        "unreachable!(\"{}\", X)",
        "vec![X; 3]",
        "write!(w, \"{}\", X)",
        "writeln!(w, \"{}\", X)",
        "std::println!(\"{}\", X)",
        "core::assert!(X)",
        "println! { \"{}\", X }",
        "println!(\"{}\", format!(\"{}\", X))",
        "println!(\"{}\", std::format!(\"{}\", X))",
    ] {
        let user = |x: &str| {
            let call = call.replace('X', x);
            format!("fn u(w: &mut String) {{\n    let _ = {call};\n}}\n")
        };
        call_found(call, &krate(F, F2, &user("crate::a::f(1)")), B);
        variant_found(call, &krate(E, E2, &user("crate::a::E::A")), B);
    }
}

#[test]
fn every_clear_use_in_the_arguments_is_reported() {
    for (name, user) in [
        (
            "imported",
            "use crate::a::f;\nfn u() { println!(\"{}\", f(1)); }",
        ),
        ("super", "fn u() { println!(\"{}\", super::a::f(1)); }"),
        ("raw name", "fn u() { println!(\"{}\", crate::a::r#f(1)); }"),
        (
            "trailing comma",
            "fn u() { println!(\"{}\", crate::a::f(1,)); }",
        ),
        (
            "nested call",
            "fn u() { println!(\"{}\", crate::a::f(g(1, 2))); }",
        ),
        (
            "nested list",
            "fn u() { println!(\"{}\", crate::a::f([1, 2][0])); }",
        ),
        (
            "comment",
            "fn u() { println!(\"{}\", crate::a::f(1 /* , 2 */)); }",
        ),
        ("not", "use crate::a::f;\nfn u() { assert!(!(f(1) == 2)); }"),
        (
            "comparison",
            "use crate::a::f;\nfn u() { assert!(f(1) < 2); }",
        ),
        (
            "closure around it",
            "use crate::a::f;\nfn u() { println!(\"{}\", (|| f(1))()); }",
        ),
        (
            "path beside a variable",
            "fn u() { println!(\"{}\", { let f = crate::a::f(1); f }); }",
        ),
        ("static", "static S: &[i32] = &[dbg!(crate::a::f(1))];"),
        (
            "std import",
            "use std::println;\nfn u() { println!(\"{}\", crate::a::f(1)); }",
        ),
    ] {
        call_found(name, &krate(F, F2, user), B);
    }
    for (name, user) in [
        (
            "imported",
            "use crate::a::E;\nfn u() -> Vec<E> { vec![E::A] }",
        ),
        ("super", "fn u() { println!(\"{:?}\", super::a::E::A); }"),
        (
            "cast",
            "use crate::a::E;\nfn u() { println!(\"{}\", E::A as u8); }",
        ),
        (
            "argument",
            "use crate::a::E;\nfn u() { println!(\"{}\", g(1, E::A)); }",
        ),
        (
            "beside another",
            "use crate::a::E;\nfn u() -> Vec<E> { vec![E::B, E::A] }",
        ),
    ] {
        variant_found(name, &krate(E, E2, user), B);
    }
}

#[test]
fn the_message_counts_and_a_removed_parameter_is_reported() {
    let user = "fn u() { println!(\"{} {}\", crate::a::f(1, 2), crate::a::f(3, 4)); }";
    found(
        "removed parameter",
        &krate(F2, "pub fn f() -> i32 { 1 }\n", user),
        B,
        FindingKind::ArityMismatch,
        "f",
        "{S} changed `f` to take 0 arguments, but {O} added 2 calls with 2 arguments in a \
         macro's arguments",
    );
    found(
        "removed variant",
        &krate(
            E,
            "pub enum E { B }\n",
            "fn u() { vec![crate::a::E::A, crate::a::E::A]; }",
        ),
        B,
        FindingKind::BrokenReference,
        "E::A",
        "{S} renamed or removed the variant `E::A`, but {O} added 2 uses of it in a macro's \
         arguments",
    );
}

#[test]
fn a_use_in_the_defining_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    let base = format!("{F}{pad}");
    let using = format!("{base}\nfn u() {{\n    println!(\"{{}}\", f(1));\n}}\n");
    let f = file(A, &base, &format!("{F2}{pad}"), &using);
    call_found("function", &[f], A);
    let base = format!("{E}{pad}");
    let using = format!("{base}\nfn u() {{\n    vec![E::A];\n}}\n");
    let f = file(A, &base, &format!("{E2}{pad}"), &using);
    variant_found("variant", &[f], A);
}

#[test]
fn a_break_another_check_reports_gives_one_finding() {
    // Each variant is an entity, so the broken-reference check sees it.
    let old = "pub enum E {\n    A,\n    B,\n}\n";
    let files = krate(old, &old.replace("A,", "A2,"), VARIANT);
    for side in SIDES {
        let found = findings(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
    }
    // One call in a macro and one outside.
    let user = "fn u() { crate::a::f(1); println!(\"{}\", crate::a::f(1)); }";
    let files = krate(F, F2, user);
    for side in SIDES {
        let found = findings(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::ArityMismatch);
    }
}

#[test]
fn any_other_macro_is_left_out() {
    let cases = [
        ("unknown", "fn u() { foo!(X); }"),
        ("matches", "fn u() { matches!(1, X); }"),
        ("stringify", "fn u() { stringify!(X); }"),
        ("log", "fn u() { log::info!(\"{}\", X); }"),
        ("another crate's", "fn u() { other::println!(\"{}\", X); }"),
        ("other in standard", "fn u() { assert!(matches!(1, X)); }"),
        (
            "standard in other",
            "fn u() { foo! { println!(\"{}\", X) } }",
        ),
        (
            "a macro's body",
            "macro_rules! m { () => { println!(\"{}\", X) } }",
        ),
        (
            "imported",
            "use pretty_assertions::assert_eq;\nfn u() { assert_eq!(X, 1); }",
        ),
        (
            "imported as",
            "use x::y as println;\nfn u() { println!(\"{}\", X); }",
        ),
        (
            "outer one imported",
            "use x::println;\nfn u() { println!(\"{}\", format!(\"{}\", X)); }",
        ),
        (
            "defined",
            "macro_rules! println { ($($t:tt)*) => {} }\nfn u() { println!(\"{}\", X); }",
        ),
    ];
    for (name, user) in cases {
        nothing_found(name, &krate(F, F2, &user.replace('X', "crate::a::f(1)")));
        nothing_found(name, &krate(E, E2, &user.replace('X', "crate::a::E::A")));
    }
    let own = "macro_rules! println {\n    ($($t:tt)*) => {};\n}\n";
    let mut files = krate(F, F2, CALL);
    files.push(same("src/m.rs", own));
    nothing_found("defined in another file", &files);
    let mut files = krate(F, F2, CALL);
    files.push(same("src/m.rs", &own.replace("println", "println2")));
    call_found("another name", &files, B);
}

#[test]
fn a_path_that_leads_to_no_one_known_definition_is_left_out() {
    silent_calls(&[
        ("unknown module", "fn u() { println!(\"{}\", crate::c::f(1)); }"),
        ("another crate", "fn u() { println!(\"{}\", ::a::f(1)); }"),
        ("no import", "fn u() { println!(\"{}\", f(1)); }"),
        ("imported from elsewhere", "use crate::c::f;\nfn u() { println!(\"{}\", f(1)); }"),
        ("alias of another", "use crate::c::g as f;\nfn u() { println!(\"{}\", f(1)); }"),
        ("local import", "fn u() { use crate::c::f; println!(\"{}\", f(1)); }"),
        ("associated function", "fn u() { println!(\"{}\", K::f(1)); }"),
        ("qualified", "fn u() { println!(\"{}\", <K as T>::f(1)); }"),
        ("type arguments", "fn u() { println!(\"{}\", crate::a::f::<K>(1)); }"),
        ("defined again", "pub fn f(a: i32) {}\nfn u() { println!(\"{}\", crate::a::f(1)); }"),
        (
            "defined in a macro",
            "macro_rules! m { () => { fn f(a: i32) {} } }\nfn u() { println!(\"{}\", crate::a::f(1)); }",
        ),
    ]);
    // With the function in scope, so that only what is around tells.
    for (name, body) in [
        ("method", "println!(\"{}\", k.f(1));"),
        ("method of a field", "println!(\"{}\", k.0.f(1));"),
        ("method of an inner field", "println!(\"{}\", k.0.1.f(1));"),
        ("macro of that name", "println!(\"{}\", f!(1));"),
        ("let", "let f = |a: i32| a; println!(\"{}\", f(1));"),
        ("let inside", "println!(\"{}\", { let f = g; f(1) });"),
        (
            "closure parameter",
            "g(|f: fn(i32) -> i32| println!(\"{}\", f(1)));",
        ),
        (
            "closure parameter inside",
            "println!(\"{}\", (|f| f(1))(g));",
        ),
        (
            "match",
            "match g { Some(f) => println!(\"{}\", f(1)), None => {} }",
        ),
        (
            "constant",
            "const f: fn(i32) -> i32 = g; println!(\"{}\", f(1));",
        ),
        ("another macro", "bind!(f); println!(\"{}\", f(1));"),
        (
            "another macro inside",
            "println!(\"{}\", { bind!(f); f(1) });",
        ),
        (
            "function inside",
            "println!(\"{}\", { fn f(a: i32) {} f(1) });",
        ),
        ("attribute", "println!(\"{}\", { #[cfg(unix)] f(1); 1 });"),
    ] {
        let user = format!("use crate::a::f;\nfn u() {{\n    {body}\n}}\n");
        nothing_found(name, &krate(F, F2, &user));
    }
    let user = "use crate::a::f;\nfn u(f: fn(i32) -> i32) { println!(\"{}\", f(1)); }";
    nothing_found("parameter", &krate(F, F2, user));
    silent_variants(&[
        ("unknown module", "fn u() { vec![crate::c::E::A]; }"),
        ("no import", "fn u() { vec![E::A]; }"),
        ("another enum", "enum X { A }\nfn u() { vec![X::A]; }"),
        (
            "defined again",
            "pub enum E { A }\nfn u() { vec![crate::a::E::A]; }",
        ),
        ("module of that name", "fn u() { vec![crate::a::E::A::B]; }"),
        (
            "type parameter",
            "use crate::a::E;\nfn u<E: T>() { vec![E::A]; }",
        ),
        ("other variant", "fn u() { vec![crate::a::E::B]; }"),
    ]);
}

#[test]
fn an_unclear_definition_is_left_out() {
    for (name, old, new) in [
        (
            "cfg",
            format!("#[cfg(unix)]\n{F}"),
            format!("#[cfg(unix)]\n{F2}"),
        ),
        (
            "attribute macro",
            format!("#[wrap]\n{F}"),
            format!("#[wrap]\n{F2}"),
        ),
        (
            "two of them",
            format!("{F}#[cfg(unix)]\nmod x {{ pub fn f(a: i32) {{}} }}\n"),
            format!("{F2}#[cfg(unix)]\nmod x {{ pub fn f(a: i32) {{}} }}\n"),
        ),
        (
            "cfg on a parameter",
            F.to_string(),
            "pub fn f(a: i32, #[cfg(unix)] b: i32) -> i32 { a }\n".to_string(),
        ),
        (
            "other place",
            F.to_string(),
            format!("mod x {{\n{F2}}}\npub use x::*;\n"),
        ),
    ] {
        nothing_found(name, &krate(&old, &new, CALL));
    }
    let alias = |item: &str| format!("{E2}impl E {{\n    {item}\n}}\n");
    for (name, old, new) in [
        (
            "cfg",
            format!("#[cfg(unix)]\n{E}"),
            format!("#[cfg(unix)]\n{E2}"),
        ),
        (
            "cfg on a variant",
            "pub enum E { #[cfg(unix)] A, B }\n".to_string(),
            "pub enum E { #[cfg(unix)] A2, B }\n".to_string(),
        ),
        ("constant", E.to_string(), alias("pub const A: E = E::A2;")),
        (
            "function",
            E.to_string(),
            alias("pub fn A() -> E { E::A2 }"),
        ),
        (
            "macro in the impl",
            E.to_string(),
            alias("old_name!(A, A2);"),
        ),
        (
            "macro in the module",
            E.to_string(),
            format!("{E2}old_name!(E, A);\n"),
        ),
    ] {
        nothing_found(name, &krate(&old, &new, VARIANT));
    }
    let mut files = krate(F, F2, CALL);
    files[0] = same("src/lib.rs", "#[path = \"x.rs\"]\npub mod a;\npub mod b;\n");
    nothing_found("moved module", &files);
}

#[test]
fn text_and_unclear_commas_are_left_out() {
    silent_calls(&[
        ("string", "fn u() { println!(\"crate::a::f(1)\"); }"),
        (
            "argument",
            "fn u() { println!(\"{}\", \"crate::a::f(1)\"); }",
        ),
        (
            "raw string",
            "fn u() { println!(\"{}\", r#\"crate::a::f(1)\"#); }",
        ),
        (
            "block comment",
            "fn u() { println!(\"{}\", /* crate::a::f(1) */ 1); }",
        ),
        (
            "line comment",
            "fn u() {\n    println!(\n        \"x\" // crate::a::f(1)\n    );\n}",
        ),
        (
            "closure",
            "fn u() { println!(\"{}\", crate::a::f(|a, b| a)); }",
        ),
        (
            "closure without parameters",
            "fn u() { println!(\"{}\", crate::a::f(|| 1)); }",
        ),
        (
            "generics",
            "fn u() { println!(\"{}\", crate::a::f(g::<A, B>())); }",
        ),
        (
            "inner generics",
            "fn u() { println!(\"{}\", crate::a::f(g::<A<B, C>>())); }",
        ),
        (
            "comparisons",
            "fn u() { println!(\"{}\", crate::a::f(a < b, c > d)); }",
        ),
        ("shift", "fn u() { println!(\"{}\", crate::a::f(1 >> 2)); }"),
    ]);
    silent_variants(&[
        ("string", "fn u() { println!(\"crate::a::E::A\"); }"),
        (
            "raw string",
            "fn u() { println!(\"{}\", r#\"crate::a::E::A\"#); }",
        ),
        (
            "comment",
            "fn u() { println!(\"{}\", /* crate::a::E::A */ 1); }",
        ),
    ]);
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    for (old, new, user) in [(F, F2, CALL), (E, E2, VARIANT)] {
        for (name, files) in [
            (
                "one side does both",
                vec![file(A, old, new, old), file(B, "", user, "")],
            ),
            ("use in base", vec![file(A, old, new, old), same(B, user)]),
            (
                "the changing side has one",
                vec![
                    file(A, old, new, old),
                    file(B, "", "", user),
                    same("src/c.rs", user),
                ],
            ),
            (
                "both sides change it",
                vec![file(A, old, new, new), file(B, "", "", user)],
            ),
            ("changed in base", vec![same(A, new), file(B, "", "", user)]),
            (
                "nobody changes it",
                vec![same(A, old), file(B, "", "", user)],
            ),
        ] {
            nothing_found(name, &files);
        }
    }
    nothing_found(
        "body",
        &krate(F, "pub fn f(a: i32) -> i32 { a + 1 }\n", CALL),
    );
    // The other side already uses the new form, or a wrong one.
    silent_calls(&[
        (
            "new count",
            "fn u() { println!(\"{}\", crate::a::f(1, 2)); }",
        ),
        (
            "wrong count",
            "fn u() { println!(\"{}\", crate::a::f(1, 2, 3)); }",
        ),
    ]);
    let user = "fn u() { let _ = crate::a::E::A; }\n";
    let mut files = krate(E, E2, VARIANT);
    files.push(same("src/c.rs", user));
    nothing_found("the changing side has one in plain code", &files);
}
