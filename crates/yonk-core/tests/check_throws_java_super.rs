//! A checked exception one side adds to a Java constructor, and a subclass the
//! other side adds whose constructor calls it with `super(..)`, written or
//! implicit, and does not declare it (bead yonk-1lp83.365).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// exception and on the side that adds the call.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    throws: String,
    calls: String,
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];
const IO: &str = "throws java.io.IOException";

/// The bead's `java-super-throws`.
const K: &str = "package p;\n\npublic class K {\n    K() {}\n}\n";
const U: &str = "package p;\n\nclass U {}\n";
const SUPER: &str = "package p;\n\nclass U extends K { U() { super(); } }\n";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that adds the exception changes.
fn edits(path: &'static str, base: &str, throws: &str) -> File {
    File {
        path,
        base: base.into(),
        throws: throws.into(),
        calls: base.into(),
    }
}

/// A file only the side that adds the call changes.
fn calls(path: &'static str, base: &str, calls: &str) -> File {
    File {
        path,
        base: base.into(),
        throws: base.into(),
        calls: calls.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    edits(path, text, text)
}

/// `p/K.java` with the text `k`, whose first constructor gets `clause`.
fn throwing(k: &str, clause: &str) -> File {
    edits("p/K.java", k, &replaced(k, ") {", &format!(") {clause} {{")))
}

/// The constructor of `k` gets the exception; `p/U.java` gets the class `u`.
fn with(k: &str, u: &str) -> Vec<File> {
    vec![
        throwing(k, IO),
        calls("p/U.java", U, &format!("package p;\n\n{u}\n")),
    ]
}

/// The same for [`K`].
fn sub(u: &str) -> Vec<File> {
    with(K, u)
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.throws, &f.calls);
    assert_eq!(text, merge(&f.calls, &f.throws), "{name}");
    text
}

/// Every finding, of any kind, when `thrower` adds the exception.
fn findings(name: &str, files: &[File], thrower: MergeSide) -> Vec<Finding> {
    let java = Language::from_path(Path::new("X.java")).unwrap();
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.throws, &f.calls, m] {
            let parsed = parse_entities(java, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match thrower {
                MergeSide::Ours => (&f.throws, &f.calls),
                MergeSide::Theirs => (&f.calls, &f.throws),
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

/// The case gives exactly one finding in both side orders, about `thrown`.
fn found_with(name: &str, path: &str, files: &[File], thrown: &str, it: &str) {
    for side in SIDES {
        let (t, c) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::BrokenReference,
            symbol: "K".into(),
            side: Some(side),
            message: format!(
                "{t} made the constructor of `K` throw {thrown}, but {c} added a `super(..)` \
                 call, written or implicit, in a constructor that does not declare {it}"
            ),
        };
        assert_eq!(findings(name, files, side), [want], "{name} ({side:?})");
    }
}

fn found(path: &str, cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        found_with(name, path, &files, "`IOException`", "it");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(name, &files, side), [], "{name} ({side:?})");
        }
    }
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported_once() {
    let throws = "package p;\n\npublic class K {\n    K() throws java.io.IOException {}\n}\n";
    let files = [edits("p/K.java", K, throws), calls("p/U.java", U, SUPER)];
    for (side, message) in [
        (MergeSide::Ours, "ours made the constructor of `K` throw `IOException`, but theirs added a `super(..)` call, written or implicit, in a constructor that does not declare it"),
        (MergeSide::Theirs, "theirs made the constructor of `K` throw `IOException`, but ours added a `super(..)` call, written or implicit, in a constructor that does not declare it"),
    ] {
        let want = Finding {
            path: Some("p/U.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "K".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings("bead", &files, side), [want]);
    }
}

#[test]
fn a_super_call_is_reported_once() {
    let argument = replaced(K, "K()", "K(int a)");
    let abstract_k = replaced(K, "class K", "abstract class K");
    let generic = replaced(K, "class K", "class K<T>");
    found(
        "p/U.java",
        vec![
            ("implicit", sub("class U extends K { U() {} }")),
            ("no constructor", sub("class U extends K {}")),
            (
                "one argument",
                with(&argument, "class U extends K { U() { super(1); } }"),
            ),
            (
                "abstract",
                with(&abstract_k, "class U extends K { U() { super(); } }"),
            ),
            (
                "generic",
                with(&generic, "class U extends K<String> { U() { super(); } }"),
            ),
            (
                "nested",
                sub("class U { static class C extends K { C() { super(); } } }"),
            ),
            (
                "another exception declared",
                sub("class U extends K { U() throws java.sql.SQLException { super(); } }"),
            ),
            (
                "harmless annotation",
                sub("class U extends K { @Deprecated U() { super(); } }"),
            ),
            (
                "two constructors",
                sub("class U extends K { U() { super(); } U(int a) {} }"),
            ),
            (
                "another superclass before",
                vec![
                    throwing(K, IO),
                    same("p/J.java", "package p;\n\nclass J {}\n"),
                    calls(
                        "p/U.java",
                        &replaced(SUPER, "extends K", "extends J"),
                        SUPER,
                    ),
                ],
            ),
        ],
    );
    let protected = replaced(K, "K()", "protected K()");
    let other = "package q;\n\nimport p.K;\n\nclass U extends K { U() { super(); } }\n";
    found(
        "q/U.java",
        vec![(
            "protected, from another package",
            vec![throwing(&protected, IO), calls("q/U.java", "", other)],
        )],
    );
    let both = format!("{K}\nclass Z {{\n    int z;\n}}\n\nclass U {{}}\n");
    found(
        "p/K.java",
        vec![(
            "one file",
            vec![File {
                path: "p/K.java",
                base: both.clone(),
                throws: replaced(&both, "K() {", &format!("K() {IO} {{")),
                calls: replaced(&both, "class U {}", "class U extends K { U() { super(); } }"),
            }],
        )],
    );
}

#[test]
fn several_exceptions_are_one_finding() {
    let clause = "throws java.io.IOException, java.sql.SQLException";
    let files = [throwing(K, clause), calls("p/U.java", U, SUPER)];
    let thrown = "`IOException`, `SQLException`";
    found_with("two exceptions", "p/U.java", &files, thrown, "any of them");
}

#[test]
fn a_constructor_that_declares_the_exception_is_not_reported() {
    for declared in [
        "java.io.IOException",
        "Exception",
        "Throwable",
        "java.sql.SQLException, java.io.IOException",
        // Not shown, so it may be a parent.
        "UnseenException",
    ] {
        for body in ["super();", ""] {
            let u = format!("class U extends K {{ U() throws {declared} {{ {body} }} }}");
            no_finding(vec![(declared, sub(&u))]);
        }
    }
}

#[test]
fn a_base_class_with_other_constructors_is_not_reported() {
    let two = replaced(K, "    K() {}\n", "    K() {}\n\n    K(int a) {}\n");
    let u = "class U extends K { U() { super(); } }";
    no_finding(vec![("two constructors", with(&two, u))]);
    for annotation in [
        "@NoArgsConstructor",
        "@AllArgsConstructor",
        "@Data",
        "@lombok.Builder",
    ] {
        let k = replaced(K, "public class", &format!("{annotation}\npublic class"));
        no_finding(vec![(annotation, with(&k, u))]);
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let class = |body: &str| format!("package p;\n\nclass U extends K {{{body}}}\n");
    // The side with the exception already breaks the class.
    for old in ["", " U() {} ", " U() { super(); } "] {
        for new in [
            " U() { super(); int x = 1; } ",
            " U(int a) { super(); } ",
            " U() {} U(int a) {} ",
        ] {
            let files = vec![throwing(K, IO), calls("p/U.java", &class(old), &class(new))];
            no_finding(vec![(&format!("{old:?} to {new:?}"), files)]);
        }
    }
    let old = "package p;\n\nclass V extends K {}\n";
    let mut elsewhere = sub("class U extends K { U() { super(); } }");
    elsewhere.push(same("p/V.java", old));
    // It threw in base, where the call was an error on its own side.
    let thrown = replaced(K, "K() {", &format!("K() {IO} {{"));
    let wider = replaced(&thrown, "IOException", "IOException, java.sql.SQLException");
    no_finding(vec![
        ("another subclass", elsewhere),
        (
            "thrown in base",
            vec![same("p/K.java", &thrown), calls("p/U.java", U, SUPER)],
        ),
        (
            "another exception thrown in base",
            vec![
                edits("p/K.java", &thrown, &wider),
                calls("p/U.java", U, SUPER),
            ],
        ),
    ]);
}

#[test]
fn one_side_only_is_not_reported() {
    // Neither side is without a change.
    let others = [
        edits("p/Y.java", "", "package p;\n\nclass Y {}\n"),
        calls("p/Z.java", "", "package p;\n\nclass Z { K k; }\n"),
    ];
    let case = |files: [File; 2]| [files.to_vec(), others.to_vec()].concat();
    no_finding(vec![
        (
            "both on one side",
            case([throwing(K, IO), edits("p/U.java", U, SUPER)]),
        ),
        (
            "the exception alone",
            case([throwing(K, IO), same("p/U.java", U)]),
        ),
        (
            "the call alone",
            case([same("p/K.java", K), calls("p/U.java", U, SUPER)]),
        ),
    ]);
}

#[test]
fn an_exception_that_needs_no_handling_is_not_reported() {
    let thrown = replaced(K, "K() {", &format!("K() {IO} {{"));
    let more = replaced(
        &thrown,
        "IOException",
        "IOException, java.io.EOFException",
    );
    let declares = replaced(SUPER, "U() {", &format!("U() {IO} {{"));
    no_finding(vec![
        (
            "unchecked",
            vec![
                throwing(K, "throws IllegalStateException"),
                calls("p/U.java", U, SUPER),
            ],
        ),
        (
            "a subclass of one declared before",
            vec![
                edits("p/K.java", &thrown, &more),
                calls("p/U.java", U, &declares),
            ],
        ),
    ]);
}

#[test]
fn an_unclear_call_is_not_reported() {
    let private = replaced(K, "K()", "private K()");
    let other = "package q;\n\nimport p.K;\n\nclass U extends K { U() { super(); } }\n";
    let unseen = replaced(SUPER, "package p;", "package p;\n\nimport q.K;");
    let u = "class U extends K { U() { super(); } }";
    no_finding(vec![
        (
            "this(..)",
            sub(&format!(
                "class U extends K {{ U(int a) {IO} {{ super(); }} U() {IO} {{ this(1); }} }}"
            )),
        ),
        (
            "this(..) alone does not count",
            sub(&format!(
                "class U extends K {{ U() {{ this(1); }} U(int a) {IO} {{ super(); }} }}"
            )),
        ),
        (
            "annotated constructor",
            sub("class U extends K { @Inject U() { super(); } }"),
        ),
        (
            "Lombok subclass",
            sub("@NoArgsConstructor class U extends K {}"),
        ),
        (
            "other argument count",
            sub("class U extends K { U() { super(1); } }"),
        ),
        ("private", with(&private, u)),
        (
            "package-private, from another package",
            vec![throwing(K, IO), calls("q/U.java", "", other)],
        ),
        (
            "import of another K",
            vec![throwing(K, IO), calls("p/U.java", U, &unseen)],
        ),
        (
            "outer.super()",
            sub("class U extends K { U(Object o) { o.super(); } }"),
        ),
    ]);
}
