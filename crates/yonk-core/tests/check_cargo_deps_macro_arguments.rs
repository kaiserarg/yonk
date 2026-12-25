//! A new use of a crate in the arguments of a standard macro after the other
//! side removed the crate from `Cargo.toml` (bead yonk-1lp83.172).
use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const WITH_DEP: &str = "[package]
name = \"app\"
version = \"0.1.0\"
edition = \"2021\"

[dependencies]
dep = { path = \"../dep\" }
";
const WITHOUT_DEP: &str = "[package]
name = \"app\"
version = \"0.1.0\"
edition = \"2021\"

[dependencies]
";
const LIB: &str = "pub mod v;\npub fn a() -> i32 {\n    dep::f()\n}\n";
const LIB_REMOVED: &str = "pub mod v;\npub fn a() -> i32 {\n    1\n}\n";
const V: &str = "pub fn v() {}\n";
const V_USES: &str = "pub fn v() {\n    println!(\"{}\", dep::f());\n}\n";

/// One file in base, on the side that removes the crate, on the side that adds
/// the use, and in the merge if that is not Git's own.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    remover: String,
    adder: String,
    merged: Option<String>,
}

fn file(path: &'static str, base: &str, remover: &str, adder: &str) -> File {
    let [base, remover, adder] = [base, remover, adder].map(str::to_string);
    File {
        path,
        base,
        remover,
        adder,
        merged: None,
    }
}

fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// The bead's case, with this `v.rs` in base and on the adding side.
fn case(base: &str, adder: &str) -> Vec<File> {
    vec![
        file("app/Cargo.toml", WITH_DEP, WITHOUT_DEP, WITH_DEP),
        file("app/src/lib.rs", LIB, LIB_REMOVED, LIB),
        file("app/src/v.rs", base, base, adder),
    ]
}

/// The bead's case with this text as the adding side's `v.rs`.
fn adding(text: &str) -> Vec<File> {
    case(V, text)
}

fn with(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

/// The repository's unchanged files, noting whether it was asked for a
/// `Cargo.toml` or a crate root.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    asked: Cell<bool>,
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let late = ["src/lib.rs", "src/main.rs", "Cargo.toml"];
        if paths.iter().any(|p| late.iter().any(|l| p.ends_with(l))) {
            self.asked.set(true);
        }
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The findings when `remover` is the side that removed the crate.
fn check(name: &str, files: &[File], remover: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let sides = |f: &File| match remover {
        MergeSide::Ours => (f.remover.clone(), f.adder.clone()),
        MergeSide::Theirs => (f.adder.clone(), f.remover.clone()),
    };
    let texts: Vec<[String; 3]> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = sides(f);
            let merged = f.merged.clone().unwrap_or_else(|| {
                let m = merge_lines(&f.base, &ours, &theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                m.text
            });
            [ours, theirs, merged]
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&texts)
        .map(|(f, [ours, theirs, merged])| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

const ORDERS: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// Asserts exactly the one finding in `v.rs`, in both side orders, with and
/// without a repository. `yonk check` exits 2 for a `BrokenReference`.
fn assert_found(name: &str, files: &[File], used: &str) {
    let repo = Repo {
        files: &[],
        asked: Cell::new(false),
    };
    for (remover, x, y) in ORDERS {
        let want = Finding {
            path: Some("app/src/v.rs".to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "dep".to_string(),
            side: Some(remover),
            message: format!("{x} removed `dep` from Cargo.toml, but {y} added `{used}`."),
        };
        for repo in [None, Some(&repo)] {
            let found = check(name, files, remover, repo);
            assert_eq!(found, [want.clone()], "{name}, {x} removes");
        }
    }
}

/// Asserts no finding in both side orders; whether the repository was asked.
fn assert_quiet_in(name: &str, files: &[File], unchanged: &[(&str, &str)]) -> bool {
    let repo = Repo {
        files: unchanged,
        asked: Cell::new(false),
    };
    for (remover, x, _) in ORDERS {
        let found = check(name, files, remover, Some(&repo));
        assert_eq!(found, [], "{name}, {x} removes");
    }
    repo.asked.get()
}

/// No finding, and nothing that an unchanged file had to rule out.
fn assert_quiet(name: &str, files: &[File]) {
    assert!(!assert_quiet_in(name, files, &[]), "{name}: asked the repository");
}

/// `v.rs` with this statement in its function.
fn body(statement: &str) -> String {
    format!("pub fn v() {{\n    {statement}\n}}\n")
}

#[test]
fn reports_the_beads_case() {
    assert_found("bead", &adding(V_USES), "dep::f");
    let found = check("bead", &adding(V_USES), MergeSide::Theirs, None);
    assert_eq!(
        found[0].message,
        "theirs removed `dep` from Cargo.toml, but ours added `dep::f`."
    );
}

#[test]
fn reports_every_form_of_use() {
    for (statement, used) in [
        ("let _ = format!(\"{}\", dep::f());", "dep::f"),
        ("assert!(dep::ok());", "dep::ok"),
        ("assert!(!(dep::ok()));", "dep::ok"),
        ("assert_eq!(1, dep::f());", "dep::f"),
        ("write!(w, \"{}\", dep::f());", "dep::f"),
        ("let _ = vec![dep::f(); 2];", "dep::f"),
        ("let _ = vec![::dep::f()];", "::dep::f"),
        ("std::println!(\"{}\", dep::f());", "dep::f"),
        ("println!(\"{}\", ::dep::f());", "::dep::f"),
        ("println!(\"{}\", r#dep::f());", "r#dep::f"),
        ("println!(\"{x}\", x = dep::f());", "dep::f"),
        ("println!(\"{}\", x.g(&dep::m::K));", "dep::m::K"),
        ("println!(\"{}\", dep::K::<u8>::new());", "dep::K"),
        ("println!(\"{}\", format!(\"{}\", dep::f()));", "dep::f"),
        ("println!(\"{}\", dep /* c */ ::f());", "dep"),
        ("println!(\"{}\", dep/* c */::f());", "dep"),
        ("println!(\"{}\", /* dep::x */ dep::f());", "dep::f"),
    ] {
        assert_found(statement, &adding(&body(statement)), used);
    }
}

#[test]
fn reports_once_per_file() {
    let two = body("println!(\"{} {}\", dep::f(), dep::g());");
    assert_found("two in one macro", &adding(&two), "dep::f");
    let both = body("println!(\"{}\", dep::f());\n    dep::g();");
    assert_found("a plain use too", &adding(&both), "dep::g");
    let standard = format!("use std::println;\nuse std::{{format as print}};\n{V_USES}");
    assert_found("standard imports", &adding(&standard), "dep::f");
    // An item keyword matters only in the same macro.
    let other = body("println!(\"{}\", { fn g() {} 1 });\n    println!(\"{}\", dep::f());");
    assert_found("an item in another macro", &adding(&other), "dep::f");
}

#[test]
fn reports_a_use_in_a_file_that_had_a_plain_one() {
    let old = "pub fn u() {\n    dep::g();\n}\n";
    let removed = "pub fn u() {\n}\n";
    let gap = "\npub fn w() {}\n\n";
    let mut files = adding(V);
    files[2] = file(
        "app/src/v.rs",
        &format!("{old}{gap}"),
        &format!("{removed}{gap}"),
        &format!("{old}{gap}{V_USES}"),
    );
    assert_found("plain use removed", &files, "dep::f");
}

#[test]
fn quiet_for_other_macros() {
    for text in [
        body("other!(\"{}\", dep::f());"),
        body("defmt::println!(\"{}\", dep::f());"),
        body("crate::println!(\"{}\", dep::f());"),
        body("assert!(matches!(x, dep::K));"),
        body("println!(\"{}\", defmt::format!(\"{}\", dep::f()));"),
        body("other!(println!(\"{}\", dep::f()));"),
        body("println!(\"{}\", stringify!(dep::f()));"),
        body("println!(\"{}\", { #[dep::x] 1 });"),
        "macro_rules! m {\n    () => { println!(\"{}\", dep::f()) };\n}\n".to_string(),
        "#[other(dep::f())]\npub fn v() {}\n".to_string(),
    ] {
        assert_quiet(&text, &adding(&text));
    }
}

#[test]
fn quiet_when_the_macro_is_not_the_standard_one() {
    for define in [
        "macro_rules! println { ($($t:tt)*) => {}; }",
        "macro_rules ! r#println { ($($t:tt)*) => {}; }",
        "use defmt::println;",
        "use defmt::{info, println};",
        "use crate::log as println;",
    ] {
        assert_quiet(define, &adding(&format!("{define}\n{V_USES}")));
    }
    let own = "macro_rules! println { ($($t:tt)*) => {}; }\n";
    let files = with(adding(V_USES), same("app/src/m.rs", own));
    assert_quiet("in another member", &files);

    // In an unchanged crate root; one with another macro changes nothing.
    let mut files = adding(V_USES);
    files.remove(1);
    assert_found("no lib.rs in the merge", &files, "dep::f");
    let root = |text| [("app/src/lib.rs", text)];
    assert!(assert_quiet_in("unchanged root", &files, &root(own)));
    let repo = Repo {
        files: &root("macro_rules! println_all { () => {}; }\n"),
        asked: Cell::new(false),
    };
    let found = check("another macro", &files, MergeSide::Ours, Some(&repo));
    assert_eq!(found.len(), 1, "{found:?}");

    // A plain use is still found.
    let text = format!("{own}{}", body("println!(\"{}\", dep::f());\n    dep::g();"));
    assert_found("plain use", &adding(&text), "dep::g");
}

#[test]
fn quiet_when_it_is_not_the_crate() {
    for statement in [
        "println!(\"dep::f()\");",
        "println!(r\"dep::f()\");",
        "println!(\"x\" /* dep::f() */);",
        "println!(\n        \"x\" // dep::f()\n    );",
        "println!(\"{}\", x.dep);",
        "println!(\"{}\", x.dep());",
        "println!(\"{}\", x. /* c */ dep::<u8>());",
        "println!(\"{}\", dep);",
        "println!(\"{}\", foo::dep::f());",
        "println!(\"{}\", foo:: /* c */ dep::f());",
        "println!(\"{}\", <T>::dep::f());",
        "println!(\"{}\", crate::dep::f());",
        "println!(\"{}\", self::dep::f());",
        "println!(\"{}\", my_dep::f());",
    ] {
        assert_quiet(statement, &adding(&body(statement)));
    }
}

#[test]
fn quiet_when_the_name_is_bound_otherwise() {
    for bind in [
        "mod dep;",
        "use other::dep;",
        "use other as dep;",
        "extern crate other as dep;",
        "enum dep {}",
        "use crate::prelude::*;",
    ] {
        assert_quiet(bind, &adding(&format!("{bind}\n{V_USES}")));
    }
    let files = with(adding(V_USES), same("app/src/dep.rs", "pub fn f() {}\n"));
    assert_quiet("dep.rs", &files);
    for block in [
        "{ use other::dep; dep::f() }",
        "{ mod /* c */ dep { pub fn f() {} } dep::f() }",
        "{ enum dep { K } dep::K as u8 }",
        "{ type dep = u8; dep::max_value() }",
    ] {
        let text = body(&format!("println!(\"{{}}\", {block});"));
        assert_quiet(block, &adding(&text));
    }
}

#[test]
fn quiet_when_not_certain() {
    for text in [
        format!("#[cfg(feature = \"x\")]\n{V_USES}"),
        format!("{V_USES}\nfn {{\n"),
        body("println!(\"{}\", 1 as dep::T);"),
    ] {
        assert_quiet(&text, &adding(&text));
    }
    for edition in ["edition = \"2015\"\n", ""] {
        let mut files = adding(V_USES);
        let f = &mut files[0];
        for text in [&mut f.base, &mut f.remover, &mut f.adder] {
            *text = text.replace("edition = \"2021\"\n", edition);
        }
        assert_quiet(edition, &files);
    }
}

#[test]
fn quiet_when_one_side_did_both_or_it_was_broken_before() {
    let mut files = adding(V);
    files[2] = file("app/src/v.rs", V, V_USES, V);
    assert_quiet("one side", &files);
    let files = case(V_USES, &format!("{V_USES}\npub fn w() {{}}\n"));
    assert_quiet("use in base", &files);
    // The removing side still uses it, also where a comment splits the path.
    for path in ["dep::f()", "dep /* c */ ::f()"] {
        let text = body(&format!("println!(\"{{}}\", {path});"));
        let files = with(adding(V_USES), same("app/src/c.rs", &text));
        assert_quiet(path, &files);
    }
}

#[test]
fn quiet_when_the_merge_dropped_the_use_or_kept_the_dependency() {
    let mut files = adding(V_USES);
    files[2].merged = Some(V.to_string());
    assert_quiet("use dropped", &files);
    let mut files = adding(V_USES);
    files[0].merged = Some(WITH_DEP.to_string());
    assert_quiet("dependency kept", &files);
}

#[test]
fn quiet_without_a_removed_dependency() {
    let mut files = adding(V_USES);
    files[0].remover = WITH_DEP.replace("../dep", "../dep2");
    assert_quiet("another version", &files);
    assert_quiet("no Cargo.toml", &adding(V_USES)[1..]);
}

#[test]
fn many_uses_in_one_macro_are_read_once() {
    let text = body(&format!("let _ = vec![{}];", "dep::K, ".repeat(2000)));
    assert_found("many", &adding(&text), "dep::K");
    let nested = format!("{}dep::f(){}", "(".repeat(500), ")".repeat(500));
    let text = body(&format!("println!(\"{{}}\", {nested});"));
    assert_found("nested", &adding(&text), "dep::f");
}
