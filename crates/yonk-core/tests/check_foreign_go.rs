//! One side deletes a top-level Go definition, the other adds an identifier
//! with its name: a struct field, an interface method, a struct literal's key
//! or a value's selector is no use of it, everything that may be is (bead
//! yonk-1lp83.38). Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

const FUNC: &str = "func Slug() int { return 1 }";
const CONST: &str = "const Slug = 1";
const TYPE: &str = "type Slug struct{}";
const T: &str = "type T struct{ Slug int }\n\n";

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

/// `code` added to `path`, which is `base` before, while `def`, which defines
/// `Slug`, is deleted from `p/def.go`.
#[track_caller]
fn assert_added(def: &str, path: &str, base: &str, code: &str, reported: bool) {
    let without = "package p\n\nfunc other() {}\n";
    let with = format!("{without}\n{def}\n");
    let adding = format!("{base}{code}\n");
    let files = [
        ("p/def.go", with.as_str(), without, with.as_str()),
        (path, base, base, adding.as_str()),
    ];
    let paths: &[&str] = if reported { &[path] } else { &[] };
    assert_broken(&files, "Slug", paths);
}

const USE: &str = "package p\n\nfunc keep() {}\n\n";

#[track_caller]
fn assert_foreign(code: &str) {
    for def in [FUNC, CONST, TYPE] {
        assert_added(def, "p/use.go", USE, code, false);
    }
}

#[track_caller]
fn assert_use(def: &str, code: &str) {
    assert_added(def, "p/use.go", USE, code, true);
}

#[test]
fn the_false_alarms_of_the_bead_are_gone() {
    assert_foreign("type T struct{ Slug int }\n\nfunc g() T { return T{Slug: 1} }");
    assert_foreign("type T struct{ Slug int }");
    // The type was there before, in the same file or another of the package.
    let g = "func g() T { return T{Slug: 1} }";
    assert_added(FUNC, "p/use.go", &format!("{USE}{T}"), g, false);
    let types = format!("package p\n\n{T}");
    let changed = format!("{types}func h() {{}}\n");
    let with = format!("package p\n\n{FUNC}\n");
    let adding = format!("{USE}{g}\n");
    let files = [
        ("p/def.go", with.as_str(), "package p\n", with.as_str()),
        ("p/types.go", types.as_str(), types.as_str(), changed.as_str()),
        ("p/use.go", USE, USE, adding.as_str()),
    ];
    assert_broken(&files, "Slug", &[]);
}

#[test]
fn members_are_no_use() {
    for code in [
        "type T struct{ A, Slug int }",
        "type T struct{ a struct{ Slug int } }",
        "type I interface{ Slug() int }",
        "type T[A any] struct{ Slug A }\n\nvar t = T[int]{Slug: 1}",
        "var t = struct{ Slug int }{Slug: 1}",
        "func f() any { type T struct{ Slug int }; return T{Slug: 1} }",
        "func f(t T) int { return t.Slug }",
        "func (t *T) f() { t.Slug = 1 }",
        "func f() { for _, t := range ts { f(t.Slug) } }",
        "func f() { a.b.Slug = 1 }",
        "var k = g().Slug + a[0].Slug + (a).Slug + a.(T).Slug",
    ] {
        assert_foreign(code);
    }
}

#[test]
fn uses_of_the_definition_are_reported() {
    for code in [
        "func f() int { return Slug() }",
        "var f = Slug",
        "func f() any { return U{Slug: 1} }",
        "var k = v.Slug",
        // Another function's type says nothing about the package's.
        "func f() { type T struct{ Slug int } }\n\nvar t = T{Slug: 1}",
    ] {
        assert_use(FUNC, code);
    }
    for code in [
        "var k = map[int]int{Slug: 1}",
        "type M map[int]int\n\nvar k = M{Slug: 1}",
        "func f[M map[int]int]() any { return M{Slug: 1} }",
        "var k = []int{Slug: 1}",
        "var k = [...]int{Slug: 1}",
    ] {
        assert_use(CONST, code);
    }
    for code in [
        "type T struct{ Slug }",
        "type T struct{ *Slug }",
        "type T struct{ x Slug }",
        "type I interface{ f() Slug }",
        "var k = Slug{}",
    ] {
        assert_use(TYPE, code);
    }
}

/// A map type hides a struct with the same name: a parameter `T` of `f`.
#[test]
fn a_type_parameter_is_no_struct() {
    let base = format!("{USE}{T}");
    let code = "func f[T map[int]int]() any { return T{Slug: 1} }";
    assert_added(CONST, "p/use.go", &base, code, true);
}

/// So does one that a method's receiver binds, whose generic type is declared
/// in another file.
#[test]
fn a_type_parameter_of_a_receiver_is_no_struct() {
    let with = format!("package p\n\n{CONST}\n");
    let types = format!("package p\n\n{T}type R[T map[int]int] struct{{ a T }}\n\ntype P[K any, T map[int]int] struct{{ a T }}\n");
    let changed = format!("{types}\nfunc h() {{}}\n");
    for (receiver, reported) in [
        ("r *R[T]", true),
        ("r R[T]", true),
        ("R[T]", true),
        ("r *P[_, T]", true),
        // Binds another name, so `T` is the struct.
        ("r *R[M]", false),
    ] {
        let adding = format!("{USE}func ({receiver}) g() any {{ return T{{Slug: 1}} }}\n");
        let files = [
            ("p/def.go", with.as_str(), "package p\n", with.as_str()),
            ("p/types.go", &types, &types, &changed),
            ("p/use.go", USE, USE, &adding),
        ];
        let paths: &[&str] = if reported { &["p/use.go"] } else { &[] };
        assert_broken(&files, "Slug", paths);
    }
}

#[test]
fn a_use_from_another_package_is_reported() {
    let base = "package q\n\nimport \"example.com/m/p\"\n\nvar o = p.Other\n\n";
    assert_added(FUNC, "q/use.go", base, "var k = p.Slug()", true);
    assert_added(TYPE, "q/use.go", base, "var k p.Slug", true);
    // A local hides the package from its declaration on.
    let shadowed = "func f() int { p := T{}; return p.Slug }";
    assert_added(FUNC, "q/use.go", base, shadowed, false);
    let before = "func f() { p.Slug(); p := T{}; g(p) }";
    assert_added(FUNC, "q/use.go", base, before, true);
    let own_value = "func f() { p := p.Slug(); g(p) }";
    assert_added(FUNC, "q/use.go", base, own_value, true);
}

#[test]
fn only_the_real_uses_are_counted() {
    let with = format!("package p\n\n{FUNC}\n");
    let adding = format!("{USE}{T}var t = T{{Slug: Slug()}}\n");
    let files = [
        ("p/def.go", with.as_str(), "package p\n", with.as_str()),
        ("p/use.go", USE, USE, adding.as_str()),
    ];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("added 1 use of it"), "{found:?}");
    }
}

/// The deleting side drops a field with the name too: the use may be of it.
#[test]
fn a_lost_member_is_reported() {
    for (def, field) in [(FUNC, "Slug int"), (TYPE, "Slug"), (TYPE, "*Slug")] {
        let base = format!("package p\n\n{def}\n\ntype T struct {{\n\ta int\n\t{field}\n}}\n");
        let removing = "package p\n\ntype T struct {\n\ta int\n}\n";
        let adding = format!("{USE}func f(t T) {{ g(t.Slug) }}\n");
        let files = [
            ("p/def.go", base.as_str(), removing, base.as_str()),
            ("p/use.go", USE, USE, adding.as_str()),
        ];
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = findings(&files, side);
            assert!(
                found.iter().any(|f| f.path.as_deref() == Some("p/use.go")),
                "{field}: {found:?}"
            );
        }
    }
}

/// `before` replaced by `after` in `p/use.go`, which also has `T`, while
/// `def` is deleted from `p/def.go`.
#[track_caller]
fn assert_replaced(def: &str, before: &str, after: &str, reported: bool) {
    let with = format!("package p\n\n{def}\n");
    let base = format!("{USE}{T}{before}\n");
    let adding = format!("{USE}{T}{after}\n");
    let files = [
        ("p/def.go", with.as_str(), "package p\n", with.as_str()),
        ("p/use.go", &base, &base, &adding),
    ];
    let paths: &[&str] = if reported { &["p/use.go"] } else { &[] };
    assert_broken(&files, "Slug", paths);
    if reported {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = findings(&files, side);
            assert!(found[0].message.contains("added 1 use of it"), "{found:?}");
        }
    }
}

/// An unproven use that is gone doesn't make up for a new use, even if what
/// replaced it is proven to be of something else.
#[test]
fn a_lost_use_does_not_hide_a_new_one() {
    for (def, before, after) in [
        // A key, a selector, a local.
        (
            FUNC,
            "func g() any { return U{Slug: 1} }",
            "func g() any { return T{Slug: Slug()} }",
        ),
        (
            FUNC,
            "func g() int { return v.Slug }",
            "func g(t T) int { return t.Slug + Slug() }",
        ),
        (
            FUNC,
            "func g() int { Slug := h(); return Slug }",
            "func g(t T) int { x := Slug(); return x + t.Slug + t.Slug }",
        ),
        // A declared name and an assigned one, a local and the definition.
        (
            "var Slug int",
            "func g() { for Slug := range x { h() } }",
            "func g(t T) { for Slug = range x { h(t.Slug) } }",
        ),
        (
            CONST,
            "func g(Slug int) { h(Slug) }",
            "func g(t T) { h(Slug); h(t.Slug, t.Slug) }",
        ),
        // Type parameters, of a function and of a receiver.
        (
            TYPE,
            "func g[Slug any](a Slug) {}",
            "func g(t T, a Slug) { h(t.Slug, t.Slug) }",
        ),
        (
            TYPE,
            "func (r R[Slug]) g(a Slug) {}",
            "func (r R[X]) g(t T, a Slug) { h(t.Slug, t.Slug) }",
        ),
        // The literal of another type, and another place of the same one.
        (
            CONST,
            "var k = []U{{Slug: 1}}",
            "var k = []M{{Slug: T{Slug: 1}}}",
        ),
        (
            CONST,
            "var k = map[U]M{{Slug: 1}: {}}",
            "var k = map[U]M{{}: {Slug: T{Slug: 1}}}",
        ),
    ] {
        assert_replaced(def, before, after, true);
    }
}

#[test]
fn a_lost_use_of_another_package_does_not_hide_a_new_one() {
    let with = format!("package p\n\n{TYPE}\n");
    let head = "package r\n\nimport (\n\t\"example.com/m/p\"\n\t\"example.com/m/q\"\n)\n\nvar o, e = p.Other, q.Other\n\n";
    let base = format!("{head}{T}var a q.Slug\n");
    let adding = format!("{head}{T}var a p.Slug\n\nvar t = T{{Slug: 1}}\n");
    let files = [
        ("p/def.go", with.as_str(), "package p\n", with.as_str()),
        ("r/use.go", &base, &base, &adding),
    ];
    assert_broken(&files, "Slug", &["r/use.go"]);
}

/// Unproven uses that stay are no new ones.
#[test]
fn kept_unproven_uses_are_not_reported() {
    let kept = "var a = U{Slug: 1}\n\nvar b = v.Slug\n\nvar c = []T{{Slug: 1}}\n\nfunc g(Slug int) { Slug := Slug; h(Slug) }";
    let after = format!("{kept}\n\nvar t = T{{Slug: 1}}");
    for def in [FUNC, CONST, TYPE] {
        assert_replaced(def, kept, &after, false);
    }
}

/// The deleting side changes `p/types.go` from `before` to `after`, the other
/// adds `code`, whose selector `Slug` may have needed what is gone.
#[track_caller]
fn check_types(before: &str, after: &str, code: &str, reported: bool) {
    let with = format!("package p\n\n{FUNC}\n");
    let before = format!("package p\n\n{before}\n");
    let after = format!("package p\n\n{after}\n");
    let adding = format!("{USE}{code}\n");
    let files = [
        ("p/def.go", with.as_str(), "package p\n", with.as_str()),
        ("p/types.go", &before, &after, &before),
        ("p/use.go", USE, USE, &adding),
    ];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, side);
        let has = found
            .iter()
            .any(|f| f.symbol == "Slug" && f.path.as_deref() == Some("p/use.go"));
        assert_eq!(has, reported, "{before}\n{after}\n{found:#?}");
    }
}

#[test]
fn a_member_out_of_reach_is_reported() {
    let selector = "func f(t T) { g(t.Slug) }";
    let s = "type S struct{ Slug int }";
    let i = "type S interface{ Slug() int }";
    for (before, after) in [
        // An embed, with the type in this file or in one not changed.
        (format!("{s}\n\ntype T struct{{ S }}"), format!("{s}\n\ntype T struct{{}}")),
        ("type T struct{ S }".into(), "type T struct{}".into()),
        ("type T struct{ *S }".into(), "type T struct{}".into()),
        ("type T struct{ a.S }".into(), "type T struct{ b.S }".into()),
        (format!("{i}\n\ntype T interface{{ S }}"), format!("{i}\n\ntype T interface{{}}")),
        ("type T interface{ S }".into(), "type T interface{}".into()),
        // The type that `T` is.
        ("type T S".into(), "type T R".into()),
        ("type T = S".into(), "type T = R".into()),
    ] {
        check_types(&before, &after, selector, true);
    }
    check_types(
        "type T struct {\n\ta struct{ Slug int }\n\tb struct{ x int }\n}",
        "type T struct {\n\ta struct{ x int }\n\tb struct{ Slug int }\n}",
        "func f(t T) { g(t.a.Slug) }",
        true,
    );
}

/// An embed that stays, beside another change of its type.
#[test]
fn an_unrelated_change_of_a_type_is_fine() {
    let s = "type S struct{ Slug int }\n\ntype T struct";
    for (before, after) in [
        (format!("{s}{{ S }}"), format!("{s} {{\n\tS\n\tb int\n}}")),
        (format!("{s} {{\n\tS\n\tb int\n}}"), format!("{s}{{ S }}")),
    ] {
        check_types(&before, &after, "func f(t T) { g(t.Slug) }", false);
    }
}

/// Merges whose texts may not even parse: nothing here may panic, or take long.
#[test]
fn hostile_texts_do_not_panic() {
    let n = 3000;
    let with = format!("package p\n\n{FUNC}\n");
    for code in [
        format!("var k = {}Slug{}", "(".repeat(n), ")".repeat(n)),
        format!("var k = {}1{}", "T{Slug: ".repeat(n), "}".repeat(n)),
        format!("var k = a{}", ".Slug".repeat(n)),
        format!("type T {}int{}", "struct{ Slug ".repeat(n), " }".repeat(n)),
        format!("func f() {{ {}{} }}", "{ a := a.Slug; ".repeat(n), "}".repeat(n)),
        "type T struct{ Slug int }\nvar t = T{Slug: }".to_string(),
        "type T struct{ Slug".to_string(),
        "type É struct{ Slug, ü int }\nvar é = É{Slug: 1, ü: 日本.Slug}".to_string(),
        "<<<<<<< ours\ntype T struct{ Slug int }\n=======\nvar t = T{Slug: 1}\n>>>>>>> theirs"
            .to_string(),
    ] {
        let user = format!("{USE}{code}\n");
        check_merge(&[
            FileVersions {
                path: "p/def.go",
                base: &with,
                ours: "package p\n",
                theirs: &with,
                merged: "package p\n",
            },
            FileVersions {
                path: "p/use.go",
                base: USE,
                ours: USE,
                theirs: &user,
                merged: &user,
            },
        ]);
    }
}
