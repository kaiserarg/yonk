//! One side deletes a top-level Rust definition, the other adds an identifier
//! with its name: a field is no use of it, everything that may be is (bead
//! yonk-1lp83.39). Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

const DEF: &str = "pub fn slug() -> i32 { 1 }\npub fn other() {}\n";
const KEEP: &str = "pub const KEEP: i32 = 1;\n";

/// A file of the merge: its path, and its text in base, on the side that
/// deletes, and on the side that adds.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The findings of a merge in which every file was changed by one side only.
fn findings(files: &[File], remover: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, base, removing, adding)| {
            let (ours, theirs) = match remover {
                MergeSide::Ours => (removing, adding),
                MergeSide::Theirs => (adding, removing),
            };
            let merged = if removing == base { adding } else { removing };
            assert!(removing == base || adding == base, "{path}");
            let lang = Language::from_path(Path::new(path)).unwrap();
            for text in [base, removing, adding] {
                let parsed = parse_entities(lang, text);
                assert!(parsed.is_ok(), "{path}: {parsed:?}\n{text}");
            }
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// The merge has a broken reference to `symbol` in each of `paths`, blamed on
/// the deleting side, and nothing else.
#[track_caller]
fn assert_broken(files: &[File], symbol: &str, paths: &[&str]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(files, side);
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.kind, f.path.as_deref(), f.symbol.as_str(), f.side))
            .collect();
        let want: Vec<_> = paths
            .iter()
            .map(|p| (FindingKind::BrokenReference, Some(*p), symbol, Some(side)))
            .collect();
        assert_eq!(got, want, "deleted by {side:?}\n{files:#?}\n{found:#?}");
    }
}

/// `src/def.rs` without its first line, the definition.
fn without_first_line(def: &str) -> &str {
    def.split_once('\n').unwrap().1
}

/// `code` added to `src/app.rs`, while `slug` is deleted from `src/def.rs`.
#[track_caller]
fn assert_added(code: &str, reported: bool) {
    let adding = format!("{KEEP}{code}\n");
    let files = [
        ("src/def.rs", DEF, without_first_line(DEF), DEF),
        ("src/app.rs", KEEP, KEEP, adding.as_str()),
    ];
    let paths: &[&str] = if reported { &["src/app.rs"] } else { &[] };
    assert_broken(&files, "slug", paths);
}

#[track_caller]
fn assert_foreign(code: &str) {
    assert_added(code, false);
}

#[track_caller]
fn assert_use(code: &str) {
    assert_added(code, true);
}

#[test]
fn the_false_alarm_of_the_bead_is_gone() {
    assert_foreign("pub fn g(x: i32) -> ext::T { ext::T { slug: x } }");
}

#[test]
fn fields_are_no_use() {
    for code in [
        "pub fn g(a: ext::T) -> i32 { a.slug }",
        "pub fn g(a: ext::T) -> i32 { a.b().slug.c + a.slug.d() }",
        "pub fn g(a: &mut ext::T) { a.slug = 1; }",
        "pub fn g(a: ext::T) -> i32 { (a.slug)(1) }",
        "pub fn g(a: ext::T) -> i32 { let ext::T { slug: s } = a; s }",
        "pub fn g(a: ext::T) -> i32 { match a { ext::T { slug: 1, .. } => 1, _ => 2 } }",
        "pub struct P { pub slug: i32 }",
        "pub enum E { V { slug: i32 } }",
        "pub union U { slug: i32, b: u32 }",
    ] {
        assert_foreign(code);
    }
}

#[test]
fn uses_of_the_definition_are_reported() {
    for code in [
        "use m::slug;",
        "use m::{other, slug};",
        "use m::slug as s;",
        "pub fn g() -> i32 { slug() }",
        "pub fn g() -> i32 { m::slug() }",
        "pub fn g() -> i32 { crate::def::slug() }",
        "pub fn g() -> ext::T { ext::T { slug } }",
        "pub fn g(a: ext::T) { let ext::T { slug } = a; }",
        "pub fn g() { let f = slug; }",
        "pub fn g() -> ext::T { ext::T { slug: slug() } }",
        "pub fn g() -> ext::T { ext::T { b: slug } }",
        "pub fn g(a: ext::T) -> i32 { a.slug() }",
        "pub fn g(a: ext::T) -> i32 { a.slug::<i32>() }",
        "pub fn g() { println!(\"{}\", slug()); }",
        "pub fn g(a: ext::T) { println!(\"{}\", a.slug); }",
    ] {
        assert_use(code);
    }
}

#[test]
fn only_the_real_uses_are_counted() {
    for code in [
        "pub fn g() -> ext::T { ext::T { slug: slug() } }",
        "pub fn g(a: ext::T) -> i32 { a.slug + a.slug() }",
        "pub fn g(a: ext::T) -> i32 { a.slug + a.slug::<i32>() }",
    ] {
        let adding = format!("{KEEP}{code}\n");
        let files = [
            ("src/def.rs", DEF, without_first_line(DEF), DEF),
            ("src/app.rs", KEEP, KEEP, adding.as_str()),
        ];
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = findings(&files, side);
            assert_eq!(found.len(), 1, "{code}\n{found:?}");
            assert!(found[0].message.contains("added 1 use of it"), "{found:?}");
        }
    }
}

/// A field that is no entity, deleted together with the function: `t.slug` is
/// broken, and nothing else reports it.
#[test]
fn a_use_of_a_field_deleted_too_is_reported() {
    let adding = format!("{KEEP}pub fn g(t: crate::def::T) -> i32 {{ t.slug }}\n");
    for (with, without) in [
        (
            "pub struct T { pub slug: i32, pub b: i32 }\n",
            "pub struct T { pub b: i32 }\n",
        ),
        (
            "pub enum T { V { slug: i32, b: i32 } }\n",
            "pub enum T { V { b: i32 } }\n",
        ),
        (
            "pub mod m {\n    pub struct T {\n        pub slug: i32,\n        pub b: i32,\n    }\n}\n",
            "pub mod m {\n    pub struct T {\n        pub b: i32,\n    }\n}\n",
        ),
    ] {
        let def = format!("{DEF}{with}");
        for (kept, paths) in [(without, &["src/app.rs"][..]), (with, &[])] {
            let removing = format!("{}{kept}", without_first_line(DEF));
            let files = [
                ("src/def.rs", def.as_str(), removing.as_str(), def.as_str()),
                ("src/app.rs", KEEP, KEEP, adding.as_str()),
            ];
            assert_broken(&files, "slug", paths);
        }
    }
}

/// A foreign use only the deleting side has must not make up for a real one.
#[test]
fn a_foreign_use_of_the_deleting_side_hides_nothing() {
    let base = "pub fn a(x: T) { 1; }\n\npub fn b() { 1; }\n\npub fn c() { 2; }\n";
    let removing = base.replace("(x: T) { 1; }", "(x: T) { x.slug; }");
    let adding = base.replace("2;", "slug();");
    let merged = removing.replace("2;", "slug();");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let pick = |removing: &'static str, adding: &'static str| match side {
            MergeSide::Ours => (removing, adding),
            MergeSide::Theirs => (adding, removing),
        };
        let (ours, theirs) = pick(without_first_line(DEF), DEF);
        let def = FileVersions {
            path: "src/def.rs",
            base: DEF,
            ours,
            theirs,
            merged: without_first_line(DEF),
        };
        let (ours, theirs) = match side {
            MergeSide::Ours => (&removing, &adding),
            MergeSide::Theirs => (&adding, &removing),
        };
        let user = FileVersions {
            path: "src/app.rs",
            base,
            ours,
            theirs,
            merged: &merged,
        };
        let found = check_merge(&[def, user]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("src/app.rs"));
        assert_eq!((found[0].symbol.as_str(), found[0].side), ("slug", Some(side)));
    }
}

/// Merges whose texts may not even parse: nothing here may panic, or take long.
#[test]
fn hostile_texts_do_not_panic() {
    let n = 3000;
    // Less deep: the `fields` check looks up the scope of every literal, which
    // takes far more than linear time in the nesting.
    let nested = 100;
    for code in [
        format!("fn g() {{ a{}; }}", ".slug".repeat(n)),
        format!("fn g() {{ a{}; }}", ".slug()".repeat(n)),
        format!("fn g() {{ {}1{}; }}", "T { slug: ".repeat(nested), " }".repeat(nested)),
        format!("fn g() {{ let {}s{} = a; }}", "T { slug: ".repeat(nested), " }".repeat(nested)),
        "fn g() { a.slug( T { slug: ".to_string(),
        "struct T { slug: ".to_string(),
        "fn g() { let T { slug: = a.; }".to_string(),
        "fn é() { ü.slug; T { slug: 'ü' }; } // 日本 slug".to_string(),
        "slug".to_string(),
    ] {
        check_merge(&[
            FileVersions {
                path: "src/def.rs",
                base: DEF,
                ours: without_first_line(DEF),
                theirs: DEF,
                merged: without_first_line(DEF),
            },
            FileVersions {
                path: "src/app.rs",
                base: "",
                ours: "",
                theirs: &code,
                merged: &code,
            },
        ]);
    }
}
