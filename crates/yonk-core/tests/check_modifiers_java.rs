//! A Java class or method one side makes `final` or `abstract`, and an
//! `extends`, `new` or override that the other side adds (bead yonk-osr0e).
//! Also a method whose `static` one side drops, and a call `K.run()` that the
//! other side adds (bead yonk-1lp83.92).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// modifier and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    restricts: String,
    uses: String,
}

/// The files of the bead's cases.
const K: &str = "package p;\n\npublic class K {\n}\n";
const RUN: &str = "package p;\n\npublic class K {\n    public void run() {\n    }\n}\n";
const EXTENDS: &str = "package p;\n\npublic class B extends K {\n}\n";
const NEW: &str = "package p;\n\npublic class B {\n    K k = new K();\n}\n";
const OVERRIDE: &str =
    "package p;\n\npublic class B extends K {\n    @Override\n    public void run() {\n    }\n}\n";
const ANONYMOUS: &str = "package p;\n\npublic class B {\n    K k = new K() {\n    };\n}\n";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that adds the modifier changes.
fn edits(path: &'static str, base: &str, from: &str, to: &str) -> File {
    File {
        path,
        base: base.into(),
        restricts: replaced(base, from, to),
        uses: base.into(),
    }
}

/// A file the side that adds the use changes from `base` to `text`.
fn uses(path: &'static str, base: &str, text: &str) -> File {
    File {
        path,
        base: base.into(),
        restricts: base.into(),
        uses: text.into(),
    }
}

/// A file only the side that adds the use changes.
fn edits_use(path: &'static str, base: &str, from: &str, to: &str) -> File {
    uses(path, base, &replaced(base, from, to))
}

/// A file that side adds.
fn new(path: &'static str, text: &str) -> File {
    uses(path, "", text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    uses(path, text, text)
}

fn final_class(k: &str) -> File {
    edits("p/K.java", k, "class K", "final class K")
}

fn abstract_class(k: &str) -> File {
    edits("p/K.java", k, "class K", "abstract class K")
}

fn final_method(k: &str) -> File {
    edits("p/K.java", k, "void run", "final void run")
}

fn java() -> Language {
    Language::from_path(Path::new("X.java")).unwrap()
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.restricts, &f.uses);
    assert_eq!(text, merge(&f.uses, &f.restricts), "{name}");
    text
}

/// The texts of ours and theirs when `side` adds the modifier.
fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.restricts, &f.uses),
        MergeSide::Theirs => (&f.uses, &f.restricts),
    }
}

/// Every finding, of any kind, when `side` adds the modifier.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, side);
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

/// What one finding says: its path, symbol, what one side made (`` `K` final ``)
/// and what the other added.
type Want<'a> = (Option<&'a str>, &'a str, &'a str, &'a str);

fn finding((path, symbol, made, added): Want, side: MergeSide) -> Finding {
    let (_, r, a) = SIDES[usize::from(side == MergeSide::Theirs)];
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: symbol.into(),
        side: Some(side),
        message: format!("{r} made {made}, but {a} added {added}"),
    }
}

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.restricts, &f.uses, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for (side, ..) in SIDES {
        let want: Vec<Finding> = want.iter().map(|w| finding(*w, side)).collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} added the modifier)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

const B: Option<&str> = Some("p/B.java");
const EXTENDS_K: Want = (B, "K", "`K` final", "`class B extends K`");
const NEW_K: Want = (B, "K", "`K` abstract", "`new K()` in `B`");
const OVERRIDES: Want = (B, "run", "`K.run` final", "an override of it in `B`");

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_cases_are_reported_once() {
    for (files, symbol, messages) in [
        (
            [final_class(K), new("p/B.java", EXTENDS)],
            "K",
            [
                "ours made `K` final, but theirs added `class B extends K`",
                "theirs made `K` final, but ours added `class B extends K`",
            ],
        ),
        (
            [abstract_class(K), new("p/B.java", NEW)],
            "K",
            [
                "ours made `K` abstract, but theirs added `new K()` in `B`",
                "theirs made `K` abstract, but ours added `new K()` in `B`",
            ],
        ),
        (
            [final_method(RUN), new("p/B.java", OVERRIDE)],
            "run",
            [
                "ours made `K.run` final, but theirs added an override of it in `B`",
                "theirs made `K.run` final, but ours added an override of it in `B`",
            ],
        ),
    ] {
        let merged: Vec<String> = files.iter().map(|f| merged(symbol, f)).collect();
        for ((side, ..), message) in SIDES.into_iter().zip(messages) {
            let want = Finding {
                path: Some("p/B.java".into()),
                kind: FindingKind::BrokenReference,
                symbol: symbol.into(),
                side: Some(side),
                message: message.into(),
            };
            assert_eq!(findings(&files, &merged, side), [want]);
        }
    }
}

#[test]
fn a_forbidden_subclass_is_reported() {
    let qualified = replaced(EXTENDS, "package p;", "package q;\n\nimport p.K;");
    let plain = replaced(EXTENDS, " extends K", "");
    let two = format!("{EXTENDS}\nclass C extends K {{\n    K k = new K() {{\n    }};\n}}\n");
    let nested = "package p;\n\npublic class Q {\n    static class B extends K {\n    }\n}\n";
    for (name, files, want) in [
        (
            "anonymous subclass",
            vec![final_class(K), new("p/B.java", ANONYMOUS)],
            (B, "K", "`K` final", "an anonymous subclass of it in `B`"),
        ),
        (
            "import",
            vec![final_class(K), new("q/B.java", &qualified)],
            (Some("q/B.java"), "K", "`K` final", "`class B extends K`"),
        ),
        (
            "old class",
            vec![final_class(K), uses("p/B.java", &plain, EXTENDS)],
            EXTENDS_K,
        ),
        (
            "unseen interface",
            vec![
                final_class(K),
                new("p/B.java", &replaced(EXTENDS, "K {", "K implements Runnable {")),
            ],
            EXTENDS_K,
        ),
        (
            "generic class",
            vec![
                final_class(&replaced(K, "class K", "class K<T>")),
                new("p/B.java", &replaced(EXTENDS, "extends K", "extends K<String>")),
            ],
            EXTENDS_K,
        ),
        (
            "test tree",
            vec![
                edits("src/main/java/p/K.java", K, "class K", "final class K"),
                new("src/test/java/p/B.java", EXTENDS),
            ],
            (
                Some("src/test/java/p/B.java"),
                "K",
                "`K` final",
                "`class B extends K`",
            ),
        ),
        (
            "several in one file",
            vec![final_class(K), new("p/B.java", &two)],
            (
                B,
                "K",
                "`K` final",
                "`class B extends K`, `class C extends K`, an anonymous subclass of it in `C`",
            ),
        ),
        (
            "nested subclass",
            vec![final_class(K), new("p/Q.java", nested)],
            (Some("p/Q.java"), "K", "`K` final", "`class B extends K`"),
        ),
    ] {
        assert_found(name, &files, &[want]);
    }
}

#[test]
fn a_new_of_an_abstract_class_is_reported() {
    let plain = replaced(NEW, "    K k = new K();\n", "");
    let generic = replaced(NEW, "new K()", "new K<>()");
    let seen = replaced(NEW, "class B", "class B extends M");
    for (name, files) in [
        ("old class", vec![abstract_class(K), uses("p/B.java", &plain, NEW)]),
        (
            "generic class",
            vec![
                abstract_class(&replaced(K, "class K", "class K<T>")),
                new("p/B.java", &generic),
            ],
        ),
        (
            "superclass the merge shows",
            vec![
                abstract_class(K),
                new("p/B.java", &seen),
                same("p/M.java", "package p;\n\nclass M {\n}\n"),
            ],
        ),
    ] {
        assert_found(name, &files, &[NEW_K]);
    }
}

/// `K` and `B` with `k` and `b` as the parameters of each `run`.
fn with_params(k: &str, b: &str) -> Vec<File> {
    vec![
        final_method(&replaced(RUN, "run()", &format!("run({k})"))),
        new("p/B.java", &replaced(OVERRIDE, "run()", &format!("run({b})"))),
    ]
}

#[test]
fn an_override_of_a_final_method_is_reported() {
    let middle = "package p;\n\npublic class M extends K {\n}\n";
    let anonymous = "package p;\n\npublic class B {\n    K k = new K() {\n        public void run() {\n        }\n    };\n}\n";
    let without = replaced(OVERRIDE, "    @Override\n    public void run() {\n    }\n", "");
    let abroad = replaced(OVERRIDE, "package p;", "package q;\n\nimport p.K;");
    let imports = |text: &str| {
        let text = replaced(text, "run()", "run(List<String> x)");
        replaced(&text, "package p;\n", "package p;\n\nimport java.util.List;\n")
    };
    for (name, files) in [
        (
            "class between them",
            vec![
                final_method(RUN),
                new("p/B.java", &replaced(OVERRIDE, "extends K", "extends M")),
                same("p/M.java", middle),
            ],
        ),
        ("anonymous class", vec![final_method(RUN), new("p/B.java", anonymous)]),
        ("old class", vec![final_method(RUN), uses("p/B.java", &without, OVERRIDE)]),
        (
            "unseen interface",
            vec![
                final_method(RUN),
                new("p/B.java", &replaced(OVERRIDE, "K {", "K implements Runnable {")),
            ],
        ),
        (
            "package-private method",
            vec![
                final_method(&replaced(RUN, "public void", "void")),
                new("p/B.java", OVERRIDE),
            ],
        ),
        (
            "imported type",
            vec![final_method(&imports(RUN)), new("p/B.java", &imports(OVERRIDE))],
        ),
        ("other parameter names", with_params("int x", "final int y")),
        ("java.lang", with_params("String x", "String x")),
        ("arrays", with_params("int x[]", "int... x")),
    ] {
        assert_found(name, &files, &[OVERRIDES]);
    }
    let string = |text: &str| replaced(text, "run()", "run(String x)");
    assert_found(
        "another package",
        &[
            final_method(&string(RUN)),
            new("q/B.java", &string(&abroad)),
        ],
        &[(Some("q/B.java"), "run", "`K.run` final", "an override of it in `B`")],
    );
}

/// A parameter type nested this deep overflows the stack of a check that
/// recurses into it, which aborts the process.
#[test]
fn a_deeply_nested_parameter_type_does_not_overflow() {
    const DEPTH: usize = 20_000;
    let deep = format!("{}A{} x", "A<".repeat(DEPTH), ">".repeat(DEPTH));
    let unrelated = "package p;\n\npublic class B {\n}\n";
    let k = final_method(&replaced(RUN, "run()", &format!("run({deep})")));
    assert_found("unrelated class", &[k, new("p/B.java", unrelated)], &[]);
    // The names in it are still read: `A` is a type of the package.
    let mut files = with_params(&deep, &deep);
    files.push(same("p/A.java", "package p;\n\npublic class A<T> {\n}\n"));
    assert_found("override", &files, &[OVERRIDES]);
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class K {\n}\n\nclass P {\n}\n";
    let f = File {
        uses: format!("{one}\nclass B extends K {{\n}}\n"),
        ..edits("X.java", one, "class K", "final class K")
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let want = finding((None, "K", "`K` final", "`class B extends K`"), side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

#[test]
fn an_anonymous_subclass_of_an_abstract_class_is_not_reported() {
    no_finding(vec![(
        "new K() { }",
        vec![abstract_class(K), new("p/B.java", ANONYMOUS)],
    )]);
}

#[test]
fn a_class_of_the_same_name_elsewhere_is_not_reported() {
    let other = "package q;\n\npublic class K {\n    public void run() {\n    }\n}\n";
    for (name, k, b) in [
        ("extends", final_class(K), EXTENDS),
        ("new", abstract_class(K), NEW),
        ("override", final_method(RUN), OVERRIDE),
    ] {
        let there = replaced(b, "package p;", "package q;");
        let imported = replaced(b, "package p;", "package p;\n\nimport q.K;");
        no_finding(vec![
            (
                name,
                vec![k.clone(), new("q/B.java", &there), same("q/K.java", other)],
            ),
            (name, vec![k.clone(), new("q/B.java", &there)]),
            (name, vec![k, new("p/B.java", &imported)]),
        ]);
    }
}

#[test]
fn a_method_that_overrides_nothing_is_not_reported() {
    let plain = replaced(OVERRIDE, "    @Override\n", "");
    let on_both = |modifier: &str| {
        let to = format!("{modifier} void");
        vec![
            final_method(&replaced(RUN, "public void", &to)),
            new("p/B.java", &replaced(&plain, "public void", &to)),
        ]
    };
    let imports = |text: &str, path: &str| {
        let text = replaced(text, "run()", "run(Item x)");
        replaced(&text, "package p;\n", &format!("package p;\n\nimport {path};\n"))
    };
    let package_private = replaced(RUN, "public void", "void");
    let abroad = replaced(&plain, "package p;", "package q;\n\nimport p.K;");
    no_finding(vec![
        ("static", on_both("public static")),
        ("private", on_both("private")),
        ("overload", with_params("", "int x")),
        ("overload of another type", with_params("int x", "long x")),
        ("overload of an array", with_params("int x", "int[] x")),
        (
            "same simple name, other import",
            vec![
                final_method(&imports(RUN, "a.Item")),
                new("p/B.java", &imports(&plain, "b.Item")),
            ],
        ),
        (
            "package-private in another package",
            vec![final_method(&package_private), new("q/B.java", &abroad)],
        ),
        (
            "no superclass",
            vec![
                final_method(RUN),
                new("p/B.java", &replaced(&plain, " extends K", "")),
            ],
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let empty = "package p;\n\nclass P {\n}\n";
    for (name, k, b) in [
        ("extends", final_class(K), EXTENDS),
        ("new", abstract_class(K), NEW),
        ("override", final_method(RUN), OVERRIDE),
    ] {
        let one_side = File {
            restricts: b.into(),
            ..same("p/B.java", "")
        };
        let both_added = File {
            uses: k.restricts.clone(),
            ..k.clone()
        };
        let removed = File {
            base: k.restricts.clone(),
            restricts: k.base.clone(),
            uses: k.restricts.clone(),
            ..k.clone()
        };
        let forbidden = same("p/K.java", &k.restricts);
        let other = replaced(b, "class B", "class C");
        no_finding(vec![
            (name, vec![k.clone(), new("p/P.java", empty)]),
            (name, vec![same("p/K.java", &k.base), new("p/B.java", b)]),
            // One side did both.
            (name, vec![k.clone(), one_side, new("p/P.java", empty)]),
            // The use is in base.
            (name, vec![k.clone(), same("p/B.java", b), new("p/P.java", empty)]),
            // The restricting side was broken by a use of its own.
            (
                name,
                vec![k.clone(), same("p/C.java", &other), new("p/B.java", b)],
            ),
            (name, vec![both_added, new("p/B.java", b)]),
            (name, vec![removed, new("p/B.java", b)]),
            // The modifier is in base.
            (name, vec![forbidden, new("p/B.java", b)]),
        ]);
    }
}

#[test]
fn an_unclear_type_is_not_reported() {
    let around = "package p;\n\nclass Q extends Unseen {\n    class B extends K {\n    }\n}\n";
    let cycle = replaced(K, "class K", "class K extends B");
    let member = "package p;\n\nclass B {\n    Object o = q.new K();\n}\n";
    no_finding(vec![
        (
            "type parameter",
            vec![
                final_class(K),
                new("p/B.java", &format!("{EXTENDS}\nclass G<K> {{\n}}\n")),
            ],
        ),
        (
            "unseen superclass around new K()",
            vec![
                abstract_class(K),
                new("p/B.java", &replaced(NEW, "class B", "class B extends Unseen")),
            ],
        ),
        (
            "unseen superclass around the subclass",
            vec![final_class(K), new("p/Q.java", around)],
        ),
        (
            "unseen superclass between them",
            vec![
                final_method(RUN),
                new("p/B.java", &replaced(OVERRIDE, "extends K", "extends Unseen")),
            ],
        ),
        ("cyclic", vec![final_class(&cycle), new("p/B.java", EXTENDS)]),
        (
            "qualified name",
            vec![
                final_class(K),
                new("p/B.java", &replaced(EXTENDS, "extends K", "extends other.K")),
            ],
        ),
        (
            "member of the type of an object",
            vec![abstract_class(K), new("p/B.java", member)],
        ),
        (
            "other source tree",
            vec![
                edits("a/src/p/K.java", K, "class K", "final class K"),
                new("b/src/p/B.java", EXTENDS),
            ],
        ),
        ("dotted parameter", with_params("java.util.List x", "java.util.List x")),
        ("array of K", vec![
            abstract_class(K),
            new("p/B.java", &replaced(NEW, "K k = new K()", "K[] k = new K[2]")),
        ]),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let opaque = "package p;\n\nclass X {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    for (k, b) in [
        (final_class(K), EXTENDS),
        (abstract_class(K), NEW),
        (final_method(RUN), OVERRIDE),
    ] {
        let files = [k, new("p/B.java", b), same("p/X.java", opaque)];
        let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
        for (side, ..) in SIDES {
            assert_eq!(findings(&files[..2], &clean[..2], side).len(), 1);
            assert_eq!(findings(&files, &clean, side), []);
        }
    }
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = [final_class(K), new("p/B.java", EXTENDS)];
    let plain = replaced(EXTENDS, " extends K", "");
    for (side, ..) in SIDES {
        for texts in [
            [K.to_string(), EXTENDS.into()],
            [files[0].restricts.clone(), plain.clone()],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}

const STATIC: &str = "package p;\n\nclass K {\n    static int run() { return 1; }\n}\n";
const CALL: &str = "package p;\n\nclass U {\n    int f() { return K.run(); }\n}\n";
const U: Option<&str> = Some("p/U.java");
const CALLS: Want = (
    U,
    "run",
    "`K.run` an instance method",
    "`K.run()` in `U` (line 4)",
);

/// The side that adds the modifier drops the first `static` of `k`.
fn drops_static(k: &str) -> File {
    edits("p/K.java", k, "static ", "")
}

/// `STATIC` with `member` as another line of `K`.
fn static_and(member: &str) -> String {
    replaced(STATIC, "return 1; }\n", &format!("return 1; }}\n    {member}\n"))
}

/// `CALL` with `f` as the only member of `U`.
fn user(f: &str) -> String {
    replaced(CALL, "int f() { return K.run(); }", f)
}

/// `K`, which loses a `static`, and a new `U` that has the member `f`.
fn call_case(k: &str, f: &str) -> Vec<File> {
    vec![drops_static(k), new("p/U.java", &user(f))]
}

#[test]
fn a_call_of_a_method_no_longer_static_is_reported() {
    let empty = "package p;\n\nclass U {\n}\n";
    let files = [
        edits("src/main/java/p/K.java", STATIC, "static ", ""),
        uses("src/main/java/p/U.java", empty, CALL),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours made `K.run` an instance method, but theirs added `K.run()` in `U` (line 4)",
        ),
        (
            MergeSide::Theirs,
            "theirs made `K.run` an instance method, but ours added `K.run()` in `U` (line 4)",
        ),
    ] {
        let want = Finding {
            path: Some("src/main/java/p/U.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "run".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn other_uses_of_a_method_no_longer_static_are_reported() {
    let public = replaced(STATIC, "class K {\n    static", "public class K {\n    public static");
    let abroad = replaced(CALL, "package p;", "package q;\n\nimport p.K;");
    let with_args = replaced(STATIC, "run()", "run(int a, String b)");
    let varargs = replaced(STATIC, "run()", "run(int... a)");
    let overload = static_and("static int run(int a) { return a; }");
    let now_final = replaced(&replaced(STATIC, "static ", ""), "class K", "final class K");
    let two = "int f() { return K.run(); }\n\n    int g() { return 1 + K.run(); }";
    let made = CALLS.2;
    let reference = (U, "run", made, "`K::run` in `U` (line 4)");
    for (name, files, want) in [
        ("reference", call_case(STATIC, "Supplier<Integer> s = K::run;"), reference),
        ("cast", call_case(STATIC, "Object s = (Supplier<Integer>) K::run;"), reference),
        (
            "assigned reference",
            call_case(STATIC, "void f(Supplier<Integer> s) { s = K::run; }"),
            reference,
        ),
        (
            "other package",
            vec![drops_static(&public), new("q/U.java", &abroad)],
            (Some("q/U.java"), "run", made, "`K.run()` in `U` (line 6)"),
        ),
        ("arguments", call_case(&with_args, "int f() { return K.run(1, \"\"); }"), CALLS),
        ("varargs", call_case(&varargs, "int f() { return K.run(1, 2); }"), CALLS),
        ("no varargs", call_case(&varargs, "int f() { return K.run(); }"), CALLS),
        ("static overload of other arity", vec![drops_static(&overload), new("p/U.java", CALL)], CALLS),
        (
            "two calls",
            call_case(STATIC, two),
            (U, "run", made, "`K.run()` in `U` (lines 4, 6)"),
        ),
        (
            "K also final",
            vec![
                File { restricts: now_final, ..drops_static(STATIC) },
                new("p/U.java", CALL),
            ],
            CALLS,
        ),
        (
            "K has an interface",
            vec![
                drops_static(&replaced(STATIC, "class K", "class K implements Runnable")),
                new("p/U.java", CALL),
            ],
            CALLS,
        ),
    ] {
        assert_found(name, &files, &[want]);
    }
}

/// Two overloads that fit the same call lose their `static`: one finding.
#[test]
fn two_overloads_no_longer_static_are_reported_once() {
    let k = "package p;\n\nclass K {\n    static int run(int a) { return 1; }\n    static int run(String a) { return 1; }\n}\n";
    let files = [
        File { restricts: k.replace("static ", ""), ..same("p/K.java", k) },
        new("p/U.java", &user("int f() { return K.run(1); }")),
    ];
    assert_found("two overloads", &files, &[CALLS]);
}

#[test]
fn a_call_in_one_file_without_a_path_is_reported() {
    let one = "class K {\n    static int run() { return 1; }\n}\n\nclass P {\n}\n";
    let f = File {
        uses: format!("{one}\nclass U {{\n    int f() {{ return K.run(); }}\n}}\n"),
        ..edits("X.java", one, "static ", "")
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let want = finding((None, "run", CALLS.2, "`K.run()` in `U` (line 9)"), side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

#[test]
fn a_call_that_is_still_allowed_is_not_reported() {
    // `K` with room for the member the other side adds far from `run`.
    let k = "package p;\n\nclass K {\n    static int run() { return 1; }\n\n    int a;\n\n    int b;\n}\n";
    let inside = |member: &str| {
        let member = format!("    int b;\n\n    {member}\n");
        vec![File {
            uses: replaced(k, "    int b;\n", &member),
            ..drops_static(k)
        }]
    };
    let on_k = |f: &str| call_case(STATIC, f);
    let inherits = replaced(CALL, "class U", "class U extends M");
    let one = replaced(STATIC, "run()", "run(int a)");
    let overload = |other: &str| {
        let k = replaced(&one, "return 1; }\n", &format!("return 1; }}\n    {other}\n"));
        call_case(&k, "int f() { return K.run(1); }")
    };
    no_finding(vec![
        ("instance", on_k("int f(K k) { return k.run(); }")),
        ("new", on_k("int f() { return new K().run(); }")),
        ("in K", inside("int f() { return K.run(); }")),
        ("in an inner class", inside("class I { int f() { return K.run(); } }")),
        (
            "in an anonymous class",
            inside("Object o = new Object() { int f() { return K.run(); } };"),
        ),
        ("local", on_k("int f() { K K = new K(); return K.run(); }")),
        ("field", on_k("K K = new K();\n    int f() { return K.run(); }")),
        ("parameter", on_k("int f(K K) { return K.run(); }")),
        ("lambda", on_k("Function<K, Integer> f = K -> K.run();")),
        ("lambda in parentheses", on_k("Function<K, Integer> f = (K) -> K.run();")),
        ("loop", on_k("void f(List<K> l) { for (K K : l) K.run(); }")),
        ("pattern", on_k("int f(Object o) { return o instanceof K K ? K.run() : 0; }")),
        (
            "inherited field",
            vec![
                drops_static(STATIC),
                new("p/U.java", &inherits),
                same("p/M.java", "package p;\n\nclass M {\n    K K = new K();\n}\n"),
            ],
        ),
        ("static overload", overload("static int run(long a) { return 1; }")),
        ("static varargs overload", overload("static int run(int... a) { return 1; }")),
        ("overload not read", overload("static int run(java.util.List a) { return 1; }")),
        ("instance overload", overload("int run(long a) { return 1; }")),
        ("other arity", on_k("int f() { return K.run(1); }")),
    ]);
}

#[test]
fn an_unclear_call_is_not_reported() {
    let class = |to: &str| replaced(STATIC, "class K", to);
    let with = |k: &str| vec![drops_static(k), new("p/U.java", CALL)];
    let calls = |u: &str| vec![drops_static(STATIC), new("p/U.java", u)];
    let import = |import: &str| replaced(CALL, "package p;", &format!("package p;\n\n{import}"));
    let varargs = replaced(STATIC, "run()", "run(int... a)");
    let supplier = "Supplier<Integer> s = K::run;";
    let other = replaced(STATIC, "package p;", "package q;");
    no_finding(vec![
        ("@UtilityClass", with(&class("@UtilityClass\nclass K"))),
        ("qualified @UtilityClass", with(&class("@lombok.experimental.UtilityClass\nclass K"))),
        ("static import of all", calls(&import("import static a.B.*;"))),
        ("static import of a field", calls(&import("import static a.B.K;"))),
        ("K extends an unseen class", with(&class("class K extends Unseen"))),
        ("K extends a qualified class", with(&class("class K extends a.Unseen"))),
        ("U extends an unseen class", calls(&replaced(CALL, "class U", "class U extends Unseen"))),
        ("type parameter", calls(&replaced(CALL, "class U", "class U<K>"))),
        ("reference as an argument", call_case(STATIC, "void f() { g(K::run); }")),
        ("reference with varargs", call_case(&varargs, supplier)),
        ("reference with an overload", call_case(&static_and("int run(int a) { return a; }"), supplier)),
        ("reference with a supertype", call_case(&class("class K implements Runnable"), supplier)),
        ("constructor reference", call_case(STATIC, "Supplier<K> s = K::new;")),
        (
            "K of another package",
            vec![
                drops_static(STATIC),
                new("p/U.java", &import("import q.K;")),
                same("q/K.java", &other),
            ],
        ),
        (
            "K of another source tree",
            vec![
                edits("a/src/p/K.java", STATIC, "static ", ""),
                new("b/src/p/U.java", CALL),
            ],
        ),
    ]);
}

#[test]
fn a_call_the_merge_did_not_break_is_not_reported() {
    let empty = "package p;\n\nclass P {\n}\n";
    let k = drops_static(STATIC);
    let other = replaced(CALL, "class U", "class V");
    let private = replaced(STATIC, "static", "private static");
    let abroad = replaced(CALL, "package p;", "package q;\n\nimport p.K;");
    let public_class = replaced(STATIC, "class K", "public class K");
    let public_method = replaced(STATIC, "static", "public static");
    // `K` was a variable in base, so this call was no use of the class there.
    let shadowed = replaced(CALL, "    int f", "    K K;\n\n    int e;\n\n    int f");
    no_finding(vec![
        ("no call", vec![k.clone(), new("p/P.java", empty)]),
        ("still static", vec![same("p/K.java", STATIC), new("p/U.java", CALL)]),
        (
            "restricting side has a call elsewhere",
            vec![k.clone(), same("p/V.java", &other), new("p/U.java", CALL)],
        ),
        (
            "call in base",
            vec![k.clone(), same("p/U.java", CALL), new("p/P.java", empty)],
        ),
        (
            "call in base, of a variable",
            vec![k.clone(), edits_use("p/U.java", &shadowed, "    K K;\n", "")],
        ),
        (
            "one side did both",
            vec![
                k.clone(),
                File { restricts: CALL.into(), ..same("p/U.java", "") },
                new("p/P.java", empty),
            ],
        ),
        (
            "both sides dropped static",
            vec![File { uses: k.restricts.clone(), ..k.clone() }, new("p/U.java", CALL)],
        ),
        (
            "static added",
            vec![
                File {
                    base: k.restricts.clone(),
                    restricts: STATIC.into(),
                    uses: k.restricts.clone(),
                    ..k.clone()
                },
                new("p/U.java", CALL),
            ],
        ),
        ("private", vec![drops_static(&private), new("p/U.java", CALL)]),
        (
            "package-private method in another package",
            vec![drops_static(&public_class), new("q/U.java", &abroad)],
        ),
        (
            "package-private class in another package",
            vec![drops_static(&public_method), new("q/U.java", &abroad)],
        ),
    ]);
}
