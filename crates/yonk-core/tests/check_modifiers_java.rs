//! A Java class or method one side makes `final` or `abstract`, and an
//! `extends`, `new` or override that the other side adds (bead yonk-osr0e).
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
