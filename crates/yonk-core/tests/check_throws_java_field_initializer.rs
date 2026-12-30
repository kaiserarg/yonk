//! A checked exception one side adds to a Java method or constructor, and a
//! field the other side adds whose initializer calls it (bead yonk-1lp83.414).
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

/// The bead's `field_throws`.
const K: &str = "package p;\n\npublic class K {\n    public static int m() {\n        return 1;\n    }\n}\n";
const B: &str = "package p;\n\npublic class B {\n    int z = 1;\n}\n";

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

/// `p/K.java` gets `throws Exception` on `m`; `p/B.java` gets `b`.
fn thrown() -> File {
    edits(
        "p/K.java",
        K,
        &replaced(K, "m() {", "m() throws Exception {"),
    )
}

/// The class `p/B.java` has on the side that adds the call.
fn with(b: &str) -> Vec<File> {
    vec![
        thrown(),
        calls("p/B.java", B, &format!("package p;\n\n{b}\n")),
    ]
}

/// [`B`] with `member` added after its field.
fn member(member: &str) -> Vec<File> {
    with(&format!(
        "public class B {{\n    int z = 1;\n\n    {member}\n}}"
    ))
}

fn found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            let (t, c) = match side {
                MergeSide::Ours => ("ours", "theirs"),
                MergeSide::Theirs => ("theirs", "ours"),
            };
            let want = Finding {
                path: Some("p/B.java".into()),
                kind: FindingKind::BrokenReference,
                symbol: "m".into(),
                side: Some(side),
                message: format!(
                    "{t} made `K.m` throw `Exception`, but {c} added a field initializer with \
                     a call that does not catch it"
                ),
            };
            assert_eq!(findings(name, &files, side), [want], "{name} ({side:?})");
        }
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(name, &files, side), [], "{name} ({side:?})");
        }
    }
}

#[test]
fn a_field_initializer_is_reported_once() {
    found(vec![
        ("bead", member("int y = K.m();")),
        ("static", member("static int y = K.m();")),
        (
            "static with a constructor",
            member("B() {}\n\n    static int y = K.m();"),
        ),
        ("two calls", member("int y = K.m() + K.m();")),
        ("argument", member("int y = Math.abs(K.m());")),
        (
            "anonymous class argument",
            member("Object o = new Thread(\"\" + K.m()) {};"),
        ),
        (
            "member class",
            with("public class B {\n    int z = 1;\n\n    static class C {\n        int y = K.m();\n    }\n}"),
        ),
        (
            "interface constant",
            with("interface B {\n    int y = K.m();\n}"),
        ),
        (
            "enum static field",
            with("enum B {\n    A;\n\n    B() {}\n\n    static int y = K.m();\n}"),
        ),
    ]);
}

#[test]
fn an_instance_field_of_a_class_with_a_constructor_is_not_reported() {
    no_finding(vec![
        (
            "constructor after",
            member("int y = K.m();\n\n    B() throws Exception {}"),
        ),
        (
            "constructor before",
            member("B(int a) throws Exception {}\n\n    int y = K.m();"),
        ),
        (
            "enum",
            with("enum B {\n    A;\n\n    B() {}\n\n    int y = K.m();\n}"),
        ),
        (
            "lombok constructor",
            with("@lombok.NoArgsConstructor\npublic class B {\n    int y = K.m();\n}"),
        ),
    ]);
}

#[test]
fn an_instance_field_of_an_anonymous_class_is_not_reported() {
    no_finding(vec![(
        "anonymous",
        member("void f() throws Exception {\n        new Object() {\n            int y = K.m();\n        };\n    }"),
    )]);
}

#[test]
fn a_call_in_a_lambda_or_nested_class_of_the_initializer_is_not_reported() {
    no_finding(vec![
        (
            "lambda of the project",
            member("java.util.concurrent.Callable<Integer> c = () -> K.m();"),
        ),
        (
            "lambda block",
            member("static Object c = make(() -> {\n        return K.m();\n    });"),
        ),
        (
            "anonymous class method",
            member("Object o = new Object() {\n        int f() throws Exception {\n            return K.m();\n        }\n    };"),
        ),
        (
            "anonymous class field",
            member("Object o = new Object() {\n        int y = K.m();\n    };"),
        ),
    ]);
}

#[test]
fn an_unchecked_exception_is_not_reported() {
    let files = vec![
        edits(
            "p/K.java",
            K,
            &replaced(K, "m() {", "m() throws IllegalStateException {"),
        ),
        member("static int y = K.m();").remove(1),
    ];
    no_finding(vec![("unchecked", files)]);
}

#[test]
fn a_use_already_broken_on_one_side_is_not_reported() {
    // A `void` method gives a field no value.
    let void = vec![
        edits(
            "p/K.java",
            "package p;\n\npublic class K {\n    public static void m() {}\n}\n",
            "package p;\n\npublic class K {\n    public static void m() throws Exception {}\n}\n",
        ),
        member("static Object o = K.m();").remove(1),
    ];
    no_finding(vec![("void", void)]);
    // The side that adds the exception has such a field itself.
    let mut files = member("static int y = K.m();");
    files.push(edits(
        "p/C.java",
        "package p;\n\nclass C {\n}\n",
        "package p;\n\nclass C {\n    static int x = K.m();\n}\n",
    ));
    no_finding(vec![("broken on one side", files)]);
}

#[test]
fn the_same_code_on_one_side_only_is_not_reported() {
    let base = "package p;\n\npublic class B {\n    static int y = K.m();\n}\n";
    let other = replaced(base, "}\n", "\n    int z;\n}\n");
    no_finding(vec![("already there", vec![thrown(), calls("p/B.java", base, &other)])]);
}
