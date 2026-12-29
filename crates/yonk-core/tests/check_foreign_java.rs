//! One side deletes a Java definition, the other adds an identifier with its
//! name: a variable or the key of an annotation is no use of it, everything
//! that may be is (bead yonk-1lp83.40). Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// A method `slug`, and `Def.java` without it.
const METHOD: (&str, &str) = (
    "package p;\n\nclass Def {\n  static int slug() { return 1; }\n\n  static int other() { return 2; }\n}\n",
    "package p;\n\nclass Def {\n  static int other() { return 2; }\n}\n",
);
/// A type `slug`, and `Def.java` without it.
const TYPE: (&str, &str) = (
    "package p;\n\nclass slug {}\n\nclass Def {}\n",
    "package p;\n\nclass Def {}\n",
);
/// A field `slug`, and `Def.java` without it.
const FIELD: (&str, &str) = (
    "class Def {\n  int slug = 1;\n\n  int other = 2;\n}\n",
    "class Def {\n  int other = 2;\n}\n",
);
const USE: &str = "class Use {\n  int keep() { return 1; }\n}\n";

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

/// `USE` with `members` in its class.
fn with_members(members: &str) -> String {
    USE.replace("1; }\n", &format!("1; }}\n\n  {members}\n"))
}

/// One side deletes `symbol`, the other turns `Use.java` into `adding`.
#[track_caller]
fn assert_added(def: (&str, &str), symbol: &str, adding: &str, reported: bool) {
    let files = [
        ("Def.java", def.0, def.1, def.0),
        ("Use.java", USE, USE, adding),
    ];
    let paths: &[&str] = if reported { &["Use.java"] } else { &[] };
    assert_broken(&files, symbol, paths);
}

/// Members that use the name for something else.
const FOREIGN: &[&str] = &[
    // The bead's cases, separately and together.
    "int g(int slug) { return slug; }",
    "@Ann(slug = 1) void h() {}",
    "int g(int slug) { return slug; }\n  @Ann(slug = 1) void h() {}",
    "@Ann(slug = 1, b = 2) int h;",
    "int g(int... slug) { return slug[0] + slug.length; }",
    "Use(int slug) { keep(slug); }",
    "abstract void g(int slug);",
    "F f = slug -> slug;",
    "F f = slug -> { return -slug; };",
    "F f = (slug, b) -> slug + b;",
    "F f = (int slug) -> (slug);",
    "void g() { try { keep(); } catch (E slug) { throw slug; } }",
    "void g() { for (int slug = 0; slug < 9; slug++) { keep(slug); } }",
    "void g(int[] a) { for (int slug : a) { keep(slug); } }",
    "void g() { try (R slug = r(); R b = r(slug)) { slug.go(); } }",
    "int g() { int slug = 1; slug = 2; return slug; }",
    "int g() { int slug = 1, b = slug; return b; }",
    "Use() { int slug = 1; keep(slug); }",
    "int g(int a) { switch (a) { case 1: int slug = 1; return slug; default: return 2; } }",
    "int g(int slug) { return slug > 1 ? slug : (int) slug; }",
    "int g(int slug) { F f = () -> slug; return slug; }",
    "int[] g(int slug) { assert slug > 1; int[] a = { slug }; return new int[slug]; }",
    "boolean g(Object slug) { return slug instanceof String; }",
    "record R(int slug) { int twice() { return slug * 2; } }",
    "record R(int slug) { R { if (slug < 1) { throw e(); } } }",
];

/// Members that may use the deleted method, though a variable has its name.
const USES: &[&str] = &[
    "int g() { return Def.slug(); }",
    "F f = Def::slug;",
    "int g(int slug) { return slug(); }",
    "int g(int slug) { return this.slug; }",
    "int g(Def slug) { return slug.slug(); }",
    "int g(F f) { return f.slug; }",
    "int g() { { int slug = 1; } return slug; }",
    "int g() { keep(slug); int slug = 1; return 1; }",
    "void g() { try (R slug = r()) { } finally { keep(slug); } }",
    "void g() { for (int slug : slug) { } }",
    "int g(int slug) { return 1; }\n  int h() { return slug; }",
    // It may be a field that `Def` has.
    "Def g(int slug) { return new Def() { int f() { return slug; } }; }",
    // The scope of a pattern's variable is not known.
    "boolean g(Object a) { return a instanceof T slug && slug.ok(); }",
    "@Ann(b = slug) void h() {}",
    "slug g(int a) { return null; }",
    "Object g(Object slug) { return slug.this; }",
    "Object g(Object slug) { return slug.super.go(); }",
];

#[test]
fn variables_and_keys_are_no_use_of_a_deleted_type() {
    for code in FOREIGN {
        assert_added(TYPE, "slug", &with_members(code), false);
    }
}

#[test]
fn uses_of_a_deleted_type_are_reported() {
    for code in USES {
        assert_added(TYPE, "slug", &with_members(code), true);
    }
    assert_added(TYPE, "slug", &format!("import p.slug;\n\n{USE}"), true);
}

#[test]
fn variables_and_keys_are_no_use_of_a_deleted_method() {
    for code in FOREIGN {
        assert_added(METHOD, "slug", &with_members(code), false);
    }
}

#[test]
fn uses_of_a_deleted_method_are_reported() {
    for code in USES {
        assert_added(METHOD, "slug", &with_members(code), true);
    }
    let call = with_members("int g() { return slug(); }");
    for import in ["import static p.Def.slug;", "import static p.Def.*;"] {
        assert_added(METHOD, "slug", &format!("{import}\n\n{call}"), true);
    }
}

#[test]
fn a_deleted_enum_constant_or_field_is_reported() {
    let constant = ("enum E { SLUG, OTHER }\n", "enum E { OTHER }\n");
    let label = "int g(E e, int SLUG) { switch (e) { case SLUG: return 1; default: return 2; } }";
    assert_added(constant, "SLUG", &with_members(label), true);
    let read = with_members("int g(Def d) { return d.slug; }");
    assert_added(FIELD, "slug", &read, true);
}

#[test]
fn a_variable_is_no_use_of_a_deleted_field() {
    for (code, reported) in [
        ("int g(int slug) { return slug; }", false),
        ("int g(int slug) { return this.slug; }", true),
    ] {
        assert_added(FIELD, "slug", &with_members(code), reported);
    }
}

/// The key is the element, not a name that happens to be the same.
#[test]
fn a_key_of_a_deleted_element_is_reported() {
    let ann = (
        "@interface Ann {\n  int slug();\n\n  int other();\n}\n",
        "@interface Ann {\n  int other();\n}\n",
    );
    let adding = with_members("@Ann(slug = 1) void h() {}");
    assert_added(ann, "slug", &adding, true);
}

#[track_caller]
fn assert_one_use(def: (&str, &str), code: &str) {
    let adding = with_members(code);
    let files = [
        ("Def.java", def.0, def.1, def.0),
        ("Use.java", USE, USE, adding.as_str()),
    ];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("added 1 use of it"), "{found:?}");
    }
}

#[test]
fn only_the_real_uses_of_a_type_are_counted() {
    assert_one_use(TYPE, "int g(int slug) { return new slug().a + slug; }");
}

#[test]
fn only_the_real_uses_of_a_method_are_counted() {
    assert_one_use(METHOD, "int g(int slug) { return Def.slug() + slug; }");
}

/// A foreign use only the deleting side has must not make up for a real one.
#[track_caller]
fn assert_not_hidden(def: (&str, &str), real: &str) {
    let base = "class Use {\n  int a() { return 1; }\n\n  int b() { return 2; }\n\n  int c() { return 3; }\n}\n";
    let foreign = |text: &str| text.replace("int a()", "int a(int slug)");
    let used = |text: &str| text.replace("return 3", real);
    let (removing, adding, merged) = (foreign(base), used(base), used(&foreign(base)));
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (def_sides, use_sides) = match side {
            MergeSide::Ours => ((def.1, def.0), (&removing, &adding)),
            MergeSide::Theirs => ((def.0, def.1), (&adding, &removing)),
        };
        let mut found = check_merge(&[
            FileVersions {
                path: "Def.java",
                base: def.0,
                ours: def_sides.0,
                theirs: def_sides.1,
                merged: def.1,
            },
            FileVersions {
                path: "Use.java",
                base,
                ours: use_sides.0,
                theirs: use_sides.1,
                merged: &merged,
            },
        ]);
        found.retain(|f| f.kind == FindingKind::BrokenReference);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("Use.java"));
        assert_eq!(
            (found[0].symbol.as_str(), found[0].side),
            ("slug", Some(side))
        );
    }
}

#[test]
fn a_foreign_use_of_the_side_that_deletes_a_type_hides_nothing() {
    assert_not_hidden(TYPE, "return new slug().a");
}

#[test]
fn a_foreign_use_of_the_side_that_deletes_a_method_hides_nothing() {
    assert_not_hidden(METHOD, "return Def.slug()");
}

/// Merges whose texts may not even parse: nothing here may panic, or take long.
#[test]
fn hostile_texts_do_not_panic() {
    let n = 3000;
    let member = |code: String| format!("class Use {{ {code} }}");
    for code in [
        member(format!(
            "int g(int slug) {{ return {}slug{}; }}",
            "(".repeat(n),
            ")".repeat(n)
        )),
        member(format!("F f = {}slug;", "slug -> ".repeat(n))),
        member(format!("int k = a{};", ".slug".repeat(n))),
        member(format!("void g() {{ {} }}", "int slug = slug; ".repeat(n))),
        format!("{}int slug;{}", "class A { ".repeat(n), " }".repeat(n)),
        "class Use { int g(int slug { return slug; } @Ann(slug = ) }".to_string(),
        "try (R slug = ; for (int slug : ) slug -> ".to_string(),
        "class É { int g(int slug) { return \"日本\" + slug + é.slug; } }".to_string(),
        "slug".to_string(),
    ] {
        for (base, removed) in [METHOD, TYPE] {
            check_merge(&[
                FileVersions {
                    path: "Def.java",
                    base,
                    ours: removed,
                    theirs: base,
                    merged: removed,
                },
                FileVersions {
                    path: "Use.java",
                    base: "",
                    ours: "",
                    theirs: &code,
                    merged: &code,
                },
            ]);
        }
    }
}
