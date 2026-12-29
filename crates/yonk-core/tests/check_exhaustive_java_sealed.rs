//! A Java sealed interface to whose `permits` one side adds a type, and a
//! `switch` the other side adds that has a pattern for each old one (bead
//! yonk-1lp83.276).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// permitted type and on the side that adds the `switch`.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    grows: String,
    uses: String,
}

fn file(path: &'static str, base: &str, grows: &str, uses: &str) -> File {
    File {
        path,
        base: base.into(),
        grows: grows.into(),
        uses: uses.into(),
    }
}

/// A file only the side that adds the type changes.
fn grows(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, text, base)
}

/// A file only the side that adds the `switch` changes.
fn uses(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, base, text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// The bead's case.
const I: &str = "package p;\n\nsealed interface I permits A {\n}\n";
const I2: &str = "package p;\n\nsealed interface I permits A, B {\n}\n";
const A: &str = "package p;\n\nfinal class A implements I {\n}\n";
const B: &str = "package p;\n\nfinal class B {\n}\n";
const B2: &str = "package p;\n\nfinal class B implements I {\n}\n";
const MAIN: &str =
    "package p;\n\nclass Main {\n    static int z() {\n        return 0;\n    }\n}\n";
const USED: &str = "package p;\n\nclass Main {\n    static int z(I i) {\n        return switch (i) {\n            case A a -> 1;\n        };\n    }\n}\n";

fn i() -> File {
    grows("p/I.java", I, I2)
}

fn a() -> File {
    same("p/A.java", A)
}

fn b() -> File {
    grows("p/B.java", B, B2)
}

/// The side that adds the `switch` writes this method into `Main`.
fn main_with(method: &str) -> File {
    let text = format!("package p;\n\nclass Main {{\n    {method}\n}}\n");
    uses("p/Main.java", MAIN, &text)
}

/// The bead's case with this method, and with `A`.
fn adds(method: &str) -> Vec<File> {
    vec![i(), a(), b(), main_with(method)]
}

/// The bead's case with these files in place of, or beside, its own.
fn with(files: Vec<File>) -> Vec<File> {
    let mut out = vec![i(), a(), b(), uses("p/Main.java", MAIN, USED)];
    for new in files {
        match out.iter_mut().find(|f| f.path == new.path) {
            Some(old) => *old = new,
            None => out.push(new),
        }
    }
    out
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.grows, &f.uses);
    assert_eq!(text, merge(&f.uses, &f.grows), "{name}");
    text
}

/// Every finding, of any kind, when `side` adds the permitted type.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.grows, &f.uses),
                MergeSide::Theirs => (&f.uses, &f.grows),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// The path of a finding, and its message with `{x}` for the side that adds
/// the type and `{y}` for the other.
type Want<'a> = (&'a str, &'a str);

const ONE: &str =
    "`I` gained permitted subtype `B` in {x}, but 1 `switch` from {y} doesn't cover it";

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    let java = Language::from_path(Path::new("X.java")).unwrap();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.grows, &f.uses, m] {
            let parsed = parse_entities(java, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    assert_checked(name, files, &merged, want);
}

fn assert_checked(name: &str, files: &[File], merged: &[String], want: &[Want]) {
    for (side, x, y) in SIDES {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, message)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::MissingField,
                symbol: "I".into(),
                side: Some(side),
                message: message.replace("{x}", x).replace("{y}", y),
            })
            .collect();
        let got = findings(files, merged, side);
        assert_eq!(got, want, "{name} ({side:?} adds the type)");
    }
}

fn found_in_main(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[("p/Main.java", ONE)]);
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// `yonk check` exits 2 on every kind but `BothEdited`, and passes only the
/// files that changed: `A` is not one of them.
#[test]
fn the_beads_case_is_reported_once() {
    let files = [i(), b(), uses("p/Main.java", MAIN, USED)];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for ((side, ..), message) in SIDES.into_iter().zip([
        "`I` gained permitted subtype `B` in ours, but 1 `switch` from theirs doesn't cover it",
        "`I` gained permitted subtype `B` in theirs, but 1 `switch` from ours doesn't cover it",
    ]) {
        let want = Finding {
            path: Some("p/Main.java".into()),
            kind: FindingKind::MissingField,
            symbol: "I".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
    found_in_main(vec![("with A", with(vec![]))]);
}

#[test]
fn types_in_one_file_are_reported() {
    let base = "package p;\n\nsealed interface I permits A {\n}\n\nfinal class A implements I {\n}\n\nfinal class B {\n}\n\nclass Main {\n    int n;\n}\n";
    let grown = replaced(base, "permits A", "permits A, B");
    let grown = replaced(&grown, "class B", "class B implements I");
    let used = replaced(
        base,
        "    int n;\n",
        "    int n;\n    int z(I i) { return switch (i) { case A a -> 1; }; }\n",
    );
    found_in_main(vec![(
        "one file",
        vec![file("p/Main.java", base, &grown, &used)],
    )]);
}

#[test]
fn a_switch_in_another_package_is_reported() {
    let public = |text: &str| {
        let text = replaced(text, "sealed interface", "public sealed interface");
        text.replace("final class", "public final class")
    };
    let i = grows("p/I.java", &public(I), &public(I2));
    let b = grows(
        "p/B.java",
        &B.replace("final", "public final"),
        &B2.replace("final", "public final"),
    );
    let head = "package q;\n\nimport p.A;\nimport p.I;\n\n";
    let of = |text: &str| replaced(text, "package p;\n\n", head);
    let v = uses("q/Main.java", &of(MAIN), &of(USED));
    let a = same("p/A.java", &A.replace("final", "public final"));
    let want = [("q/Main.java", ONE)];
    assert_found("unseen A", &[i.clone(), b.clone(), v.clone()], &want);
    assert_found("seen A", &[i, a, b, v], &want);
}

#[test]
fn each_form_of_the_switch_is_reported() {
    found_in_main(vec![
        (
            "a statement",
            adds("static void z(I i) { switch (i) { case A a -> { } } }"),
        ),
        (
            "an old statement",
            adds("static void z(I i) { switch (i) { case A a: break; } }"),
        ),
        (
            "an old expression",
            adds("static int z(I i) { return switch (i) { case A a: yield 1; }; }"),
        ),
        (
            "a field",
            adds("I i; int z() { return switch (this.i) { case A a -> 1; }; }"),
        ),
        (
            "a local",
            adds("static int z(I[] all) { I i = all[0]; return switch (i) { case A a -> 1; }; }"),
        ),
    ]);
}

#[test]
fn each_kind_of_new_subtype_is_reported() {
    let to = |text: &str| {
        with(vec![grows(
            "p/B.java",
            B,
            &format!("package p;\n\n{text}\n"),
        )])
    };
    found_in_main(vec![
        ("a record", to("record B(int n) implements I { }")),
        ("an enum", to("enum B implements I { X }")),
        ("non-sealed", to("non-sealed class B implements I { }")),
        ("an interface", to("non-sealed interface B extends I { }")),
        (
            "a plain supertype",
            to("final class B implements Runnable, I { public void run() { } }"),
        ),
        (
            "a seen supertype",
            to("class Z { }\nfinal class B extends Z implements I { }"),
        ),
    ]);
    // A new file.
    found_in_main(vec![("a new B", with(vec![grows("p/B.java", "", B2)]))]);
}

#[test]
fn several_switches_and_several_subtypes_have_one_finding() {
    assert_found(
        "two switches",
        &adds("static int z(I i) { return switch (i) { case A a -> 1; }; }\n    static void y(I i) { switch (i) { case A a -> { } } }"),
        &[(
            "p/Main.java",
            "`I` gained permitted subtype `B` in {x}, but 2 `switch`es from {y} don't cover it",
        )],
    );
    let i = grows("p/I.java", I, &replaced(I, "permits A", "permits A, B, C"));
    let c = grows("p/C.java", "", &replaced(B2, "class B", "class C"));
    assert_found(
        "two subtypes",
        &with(vec![i.clone(), c]),
        &[(
            "p/Main.java",
            "`I` gained permitted subtypes `B`, `C` in {x}, but 1 `switch` from {y} doesn't cover every one of them",
        )],
    );
    no_finding(vec![("one of the two is not seen", with(vec![i]))]);
}

// ------------------------------------------------------------ Do not flag

#[test]
fn a_switch_with_a_default_or_a_pattern_for_the_interface_is_not_reported() {
    no_finding(vec![
        (
            "default",
            adds("static int z(I i) { return switch (i) { case A a -> 1; default -> 2; }; }"),
        ),
        (
            "an old default",
            adds("static void z(I i) { switch (i) { case A a: break; default: } }"),
        ),
        (
            "the interface",
            adds("static int z(I i) { return switch (i) { case A a -> 1; case I x -> 2; }; }"),
        ),
        (
            "only the interface",
            adds("static int z(I i) { return switch (i) { case I x -> 2; }; }"),
        ),
    ]);
}

#[test]
fn a_new_subtype_whose_supertype_is_a_case_is_not_reported() {
    let open = same("p/A.java", &replaced(A, "final class", "non-sealed class"));
    let to = |text: &str| grows("p/B.java", B, &format!("package p;\n\n{text}\n"));
    let direct = to("final class B extends A implements I { }");
    let middle = to("class M extends A { }\nfinal class B extends M implements I { }");
    no_finding(vec![
        ("direct", with(vec![open.clone(), direct.clone()])),
        ("a class between", with(vec![open, middle])),
        // `A` is not among the merge's files.
        ("unseen", vec![i(), direct, uses("p/Main.java", MAIN, USED)]),
    ]);
}

#[test]
fn an_interface_without_permits_is_not_reported() {
    let base = "package p;\n\nsealed interface I {\n}\n\nfinal class A implements I {\n}\n\nfinal class B {\n}\n";
    let grown = replaced(base, "class B", "class B implements I");
    let used = uses("p/Main.java", MAIN, USED);
    no_finding(vec![
        (
            "all in its file",
            vec![grows("p/I.java", base, &grown), used.clone()],
        ),
        (
            "one elsewhere",
            vec![
                same(
                    "p/I.java",
                    "package p;\n\nsealed interface I {\n}\n\nfinal class A implements I {\n}\n",
                ),
                b(),
                used,
            ],
        ),
    ]);
}

#[test]
fn a_type_the_merge_does_not_show_is_not_reported() {
    let unseen = grows(
        "p/B.java",
        B,
        &replaced(B2, "implements", "extends Z implements"),
    );
    let inherits = |text: &str| replaced(text, "class Main", "class Main extends Z");
    no_finding(vec![
        ("B", vec![i(), a(), uses("p/Main.java", MAIN, USED)]),
        ("a supertype of B", with(vec![unseen])),
        // `Z` may have a member type `A`.
        (
            "a supertype of Main",
            with(vec![uses("p/Main.java", &inherits(MAIN), &inherits(USED))]),
        ),
        ("I", vec![a(), b(), uses("p/Main.java", MAIN, USED)]),
    ]);
}

#[test]
fn a_type_an_unparsable_file_may_declare_is_not_reported() {
    for (name, text, want) in [
        ("A", "package p;\nclass A { void ( }\n", None),
        ("B", "package p;\nclass B { void ( }\n", None),
        ("I", "package p;\ninterface I { void ( }\n", None),
        (
            "another type",
            "package p;\nclass Z { void ( }\n",
            Some(("p/Main.java", ONE)),
        ),
    ] {
        let files = [
            i(),
            b(),
            uses("p/Main.java", MAIN, USED),
            same("p/Z.java", text),
        ];
        let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
        assert_checked(name, &files, &merged, want.as_slice());
    }
}

#[test]
fn an_unclear_switch_is_not_reported() {
    let record = |text: &str| replaced(text, "final class A", "record A(int n)");
    let records = |method: &str| {
        let mut files = adds(method);
        files[1] = same("p/A.java", &record(A));
        files
    };
    no_finding(vec![
        (
            "a guard",
            adds("static void z(I i, int n) { switch (i) { case A a when n > 0 -> { } case A a -> { } } }"),
        ),
        (
            "a record pattern",
            records("static int z(I i) { return switch (i) { case A(int n) -> n; }; }"),
        ),
        (
            "a qualified name",
            adds("static int z(I i) { return switch (i) { case p.A a -> 1; }; }"),
        ),
        (
            "var",
            adds("static int z(I[] all) { var i = all[0]; return switch (i) { case A a -> 1; }; }"),
        ),
        (
            "null",
            adds("static int z(I i) { return switch (i) { case null -> 0; case A a -> 1; }; }"),
        ),
    ]);
}

#[test]
fn an_unclear_type_is_not_reported() {
    let generic = |text: &str| replaced(text, "interface I", "interface I<T>");
    let used = replaced(USED, "I i", "I<String> i");
    let raw = |text: &str| replaced(text, "implements I", "implements I<String>");
    let sealed = "package p;\n\nsealed interface B extends I permits A {\n}\n";
    let q = |text: &str| replaced(text, "package p;\n", "package p;\n\nimport q.A;\n");
    let glob = |text: &str| replaced(text, "package p;\n", "package p;\n\nimport q.*;\n");
    let unseen = |i: File, main: File| vec![i, b(), main];
    no_finding(vec![
        (
            "a sealed B",
            with(vec![
                file("p/A.java", A, &replaced(A, "I", "I, B"), A),
                grows("p/B.java", "", sealed),
            ]),
        ),
        (
            "type parameters",
            with(vec![
                grows("p/I.java", &generic(I), &generic(I2)),
                same("p/A.java", &raw(A)),
                grows("p/B.java", B, &raw(B2)),
                uses("p/Main.java", MAIN, &used),
            ]),
        ),
        (
            "another A, not seen",
            unseen(i(), uses("p/Main.java", &q(MAIN), &q(USED))),
        ),
        (
            "another A, seen",
            with(vec![uses("p/Main.java", &q(MAIN), &q(USED))]),
        ),
        (
            "an A from one of two packages",
            unseen(
                grows("p/I.java", &glob(I), &glob(I2)),
                uses("p/Main.java", MAIN, USED),
            ),
        ),
        (
            "A is a type parameter",
            unseen(
                i(),
                main_with(
                    "static <A extends I> int z(I i) { return switch (i) { case A a -> 1; }; }",
                ),
            ),
        ),
        (
            "two types B",
            with(vec![same("q/B.java", "package q;\n\nclass B {\n}\n")]),
        ),
        (
            "two types I",
            with(vec![same("q/I.java", "package q;\n\nclass I {\n}\n")]),
        ),
        ("B does not implement I", with(vec![same("p/B.java", B)])),
    ]);
}

// ------------------------------------------------ Not caused by the merge

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let covers = replaced(USED, "case A a -> 1;", "case A a -> 1; case B b -> 2;");
    let both = |path, base: &str, text: &str| file(path, base, text, text);
    let i3 = replaced(I, "permits A", "permits A, C");
    let i4 = replaced(I, "permits A", "permits A, C, B");
    let c = same("p/C.java", &replaced(B2, "class B", "class C"));
    no_finding(vec![
        (
            "one side did both",
            with(vec![grows("p/Main.java", MAIN, USED)]),
        ),
        (
            "the other side did both",
            with(vec![
                uses("p/I.java", I, I2),
                uses("p/B.java", B, B2),
                uses("p/Main.java", MAIN, USED),
            ]),
        ),
        (
            "incomplete on its side",
            with(vec![grows("p/I.java", &i3, &i4), c]),
        ),
        (
            "both sides add B",
            with(vec![both("p/I.java", I, I2), both("p/B.java", B, B2)]),
        ),
        ("an old switch", with(vec![same("p/Main.java", USED)])),
        (
            "the switch covers B",
            with(vec![
                same("p/I.java", I2),
                same("p/B.java", B2),
                uses("p/Main.java", MAIN, &covers),
            ]),
        ),
        (
            "its side completes it",
            with(vec![file(
                "p/Main.java",
                USED,
                &covers,
                &replaced(USED, "class Main", "final class Main"),
            )]),
        ),
        (
            "nothing is added",
            with(vec![same("p/I.java", I), same("p/B.java", B)]),
        ),
    ]);
}
