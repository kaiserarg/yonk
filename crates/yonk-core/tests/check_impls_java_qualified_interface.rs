//! A method one side adds to a Java interface `K` of package `p`, and a class
//! the other side writes with `implements p.K` (bead yonk-1lp83.274).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the method
/// and on the side that adds the class.
struct File {
    path: &'static str,
    base: String,
    method: String,
    class: String,
}

/// The case of the bead.
const K: &str = "package p;

public interface K {
    int a();
}
";
const K_GROWN: &str = "package p;

public interface K {
    int a();

    int b();
}
";
const B: &str = "package q;

public class B {
    static int z() { return 0; }
}
";
const B_IMPLEMENTS: &str = "package q;

public class B implements p.K {
    static int z() { return 0; }

    public int a() { return 1; }
}
";

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// `p/K.java`, where one side adds `int b();`.
fn k() -> File {
    file("p/K.java", K, K_GROWN, K)
}

/// `p/K.java`, where one side adds `method`.
fn k_with(method: &str) -> File {
    let grown = K_GROWN.replace("int b();", method);
    file("p/K.java", K, &grown, K)
}

fn file(path: &'static str, base: &str, method: &str, class: &str) -> File {
    File {
        path,
        base: base.into(),
        method: method.into(),
        class: class.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `q/B.java`, new on the side that adds the class.
fn new_b(text: &str) -> File {
    file("q/B.java", "", "", text)
}

/// The interface that grew, and a new `q/B.java`.
fn with_b(text: &str) -> Vec<File> {
    vec![k(), new_b(text)]
}

/// `B_IMPLEMENTS` with `from` replaced.
fn b(from: &str, to: &str) -> String {
    assert!(B_IMPLEMENTS.contains(from), "{from}");
    B_IMPLEMENTS.replacen(from, to, 1)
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
    let text = merge(&f.method, &f.class);
    assert_eq!(text, merge(&f.class, &f.method), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.method, &f.class),
        MergeSide::Theirs => (&f.class, &f.method),
    }
}

/// All findings when `side` adds the method.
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

/// Git's merged texts, once every version of every file parses.
fn merge_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.method, &f.class, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// In both side orders: one finding on `K` at `path`, whose message ends in
/// `who` and what it doesn't do. `OTHER` in `who` is the side of the class.
fn assert_found(name: &str, files: &[File], path: &str, who: &str) {
    let merged = merge_all(name, files);
    for (side, grower, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::MissingField,
            symbol: "K".into(),
            side: Some(side),
            message: format!(
                "`K` gained method `b` in {grower}, but {} doesn't implement it",
                who.replace("OTHER", other)
            ),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name} ({side:?})");
    }
}

/// No finding of any kind, in either side order.
fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        let merged = merge_all(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, &merged, side), [], "{name} ({side:?})");
        }
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = [k(), file("q/B.java", B, B, B_IMPLEMENTS)];
    assert_found("bead", &files, "q/B.java", "class `B`");
}

#[test]
fn a_type_without_the_new_method_is_reported() {
    let new = "class `B` from OTHER";
    for (name, files, path, who) in [
        ("new file", with_b(B_IMPLEMENTS), "q/B.java", new),
        (
            "record",
            with_b("package q;\n\nrecord B(int x) implements p.K {\n    public int a() { return 1; }\n}\n"),
            "q/B.java",
            "record `B` from OTHER",
        ),
        (
            "enum",
            with_b("package q;\n\nenum B implements p.K {\n    X;\n    public int a() { return 1; }\n}\n"),
            "q/B.java",
            "enum `B` from OTHER",
        ),
        (
            "nested class",
            with_b("package q;\n\nclass Q {\n    static class B implements p.K {\n        public int a() { return 1; }\n    }\n}\n"),
            "q/B.java",
            new,
        ),
        (
            "longer package",
            vec![
                file(
                    "a/b/K.java",
                    &K.replace("package p;", "package a.b;"),
                    &K_GROWN.replace("package p;", "package a.b;"),
                    &K.replace("package p;", "package a.b;"),
                ),
                new_b(&b("p.K", "a.b.K")),
            ],
            "q/B.java",
            new,
        ),
        (
            "class in the unnamed package",
            vec![k(), file("B.java", "", "", &b("package q;\n\n", ""))],
            "B.java",
            new,
        ),
        (
            "import of another K",
            with_b(&b("package q;\n", "package q;\n\nimport other.K;\n")),
            "q/B.java",
            new,
        ),
        (
            "beside a JDK interface",
            with_b(&b("p.K", "p.K, java.io.Serializable")),
            "q/B.java",
            new,
        ),
        (
            "through another interface",
            vec![
                k(),
                same("q/J.java", "package q;\n\ninterface J extends p.K {}\n"),
                new_b(&b("p.K", "J")),
            ],
            "q/B.java",
            new,
        ),
        (
            "test of the same module",
            vec![
                File { path: "src/main/java/p/K.java", ..k() },
                File { path: "src/test/java/q/B.java", ..new_b(B_IMPLEMENTS) },
            ],
            "src/test/java/q/B.java",
            new,
        ),
    ] {
        assert_found(name, &files, path, who);
    }
}

#[test]
fn a_class_in_the_file_of_the_interface_is_reported() {
    let base = format!("{K}\nclass P {{\n    int one;\n}}\n");
    let class = format!("{base}\nclass B implements p.K {{\n    public int a() {{ return 1; }}\n}}\n");
    let f = file("p/K.java", &base, &base.replace(K, K_GROWN), &class);
    let text = merged("same file", &f);
    let files = [f];
    assert_found("same file", &files, "p/K.java", "class `B` from OTHER");
    // Without a path, as the merge driver checks it.
    for side in SIDES {
        let (ours, theirs) = sides(&files[0], side);
        let mut want = findings(&files, std::slice::from_ref(&text), side);
        want[0].path = None;
        assert_eq!(check(java(), &files[0].base, ours, theirs, &text), want);
    }
}

#[test]
fn a_method_with_a_body_is_not_required() {
    no_finding(
        [
            "default int b() { return 2; }",
            "static int b() { return 2; }",
        ]
        .map(|m| (m, vec![k_with(m), new_b(B_IMPLEMENTS)]))
        .into(),
    );
}

#[test]
fn a_class_that_has_or_may_have_the_method_is_not_reported() {
    let body = "    public int a() { return 1; }\n";
    no_finding(vec![
        (
            "abstract class",
            with_b(&b("public class", "public abstract class")),
        ),
        (
            "it has the method",
            with_b(&b(body, &format!("{body}    public int b() {{ return 2; }}\n"))),
        ),
        (
            "superclass with the method",
            vec![
                k(),
                same("q/S.java", "package q;\n\nclass S {\n    public int b() { return 2; }\n}\n"),
                new_b(&b("class B", "class B extends S")),
            ],
        ),
        (
            "default method of another interface",
            vec![
                k(),
                same("q/J.java", "package q;\n\ninterface J extends p.K {\n    default int b() { return 2; }\n}\n"),
                new_b(&b("p.K", "p.K, J")),
            ],
        ),
        (
            "unseen superclass",
            with_b(&b("class B", "class B extends Unseen")),
        ),
        (
            "superclass written with its package",
            vec![
                k(),
                same("p/Base.java", "package p;\n\npublic class Base {}\n"),
                new_b(&b("class B", "class B extends p.Base")),
            ],
        ),
        ("unseen interface", with_b(&b("p.K", "p.K, other.J"))),
        ("@Data", with_b(&b("public class", "@Data\npublic class"))),
    ]);
}

/// `K` in a type `p` need not be the one of package `p`.
#[test]
fn a_package_that_may_be_a_type_is_not_reported() {
    let class_p = "class p {\n    interface K {\n        int a();\n    }\n}\n";
    // Its `K` comes from an unseen type, so `K` is declared once.
    let inherits = "class p extends other.O {}\n";
    let upper = |text: &str| text.replace("package p;", "package P;");
    no_finding(vec![
        (
            "class of the file with a K",
            with_b(&format!("{B_IMPLEMENTS}\n{class_p}")),
        ),
        (
            "class of the file that inherits a K",
            with_b(&format!("{B_IMPLEMENTS}\n{inherits}")),
        ),
        (
            "nested type",
            with_b(&format!("package q;\n\nclass Q {{\n    static {inherits}\n    static class B implements p.K {{\n        public int a() {{ return 1; }}\n    }}\n}}\n")),
        ),
        (
            "class of another file",
            vec![
                k(),
                same("q/p.java", &format!("package q;\n\n{inherits}")),
                new_b(B_IMPLEMENTS),
            ],
        ),
        (
            "import",
            with_b(&b("package q;\n", "package q;\n\nimport x.p;\n")),
        ),
        ("type parameter", with_b(&b("class B", "class B<p>"))),
        (
            "uppercase",
            vec![
                file("P/K.java", &upper(K), &upper(K_GROWN), &upper(K)),
                new_b(&b("p.K", "P.K")),
            ],
        ),
    ]);
}

#[test]
fn a_name_that_is_not_surely_the_interface_is_not_reported() {
    let generic = |text: &str| text.replace("interface K", "interface K<T>");
    let nested = |k: &str| {
        k.replace(
            "public interface K",
            "public class O { public interface K",
        ) + "}\n"
    };
    no_finding(vec![
        (
            "type arguments",
            vec![
                file("p/K.java", &generic(K), &generic(K_GROWN), &generic(K)),
                new_b(&b("p.K", "p.K<String>")),
            ],
        ),
        ("another package", with_b(&b("p.K", "other.K"))),
        (
            "nested interface",
            vec![
                file("p/O.java", &nested(K), &nested(K_GROWN), &nested(K)),
                new_b(&b("p.K", "p.O.K")),
            ],
        ),
        (
            "nested interface without its outer type",
            vec![
                file("p/O.java", &nested(K), &nested(K_GROWN), &nested(K)),
                new_b(B_IMPLEMENTS),
            ],
        ),
        (
            "declared twice",
            vec![
                k(),
                same("q/K.java", "package q;\n\ninterface K {}\n"),
                new_b(B_IMPLEMENTS),
            ],
        ),
        (
            "another source tree",
            vec![
                File { path: "m1/src/main/java/p/K.java", ..k() },
                File { path: "m2/src/main/java/q/B.java", ..new_b(B_IMPLEMENTS) },
            ],
        ),
        (
            "anonymous class",
            with_b("package q;\n\nclass B {\n    Object o = new p.K() {\n        public int a() { return 1; }\n    };\n}\n"),
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let old = b("class B", "class Old");
    no_finding(vec![
        (
            "both changes on the method's side",
            vec![k(), file("q/B.java", B, B_IMPLEMENTS, B)],
        ),
        (
            "both changes on the class's side",
            vec![
                file("p/K.java", K, K, K_GROWN),
                file("q/B.java", B, B, B_IMPLEMENTS),
            ],
        ),
        (
            "the class lacks it in base",
            vec![
                same("p/K.java", K_GROWN),
                file(
                    "q/B.java",
                    B_IMPLEMENTS,
                    &b("package q;\n", "// More.\npackage q;\n"),
                    &format!("{B_IMPLEMENTS}\nclass Z {{}}\n"),
                ),
            ],
        ),
        (
            "the method's side left a class behind",
            vec![k(), same("q/Old.java", &old), new_b(B_IMPLEMENTS)],
        ),
    ]);
}

#[test]
fn a_resolved_merge_that_has_the_method_is_not_reported() {
    let files = with_b(B_IMPLEMENTS);
    let body = "    public int a() { return 1; }\n";
    let fixed = b(body, &format!("{body}    public int b() {{ return 2; }}\n"));
    for side in SIDES {
        let merged = [K_GROWN.to_string(), fixed.clone()];
        assert_eq!(findings(&files, &merged, side), []);
    }
}

/// The check for `sealed` types still doesn't read `p.K`.
#[test]
fn a_sealed_type_written_with_its_package_is_still_missed() {
    let base = format!("{K}\nabstract class A implements K {{}}\n");
    let sealed = base
        .replace("public interface K", "public sealed interface K permits A")
        .replace("abstract class A", "abstract non-sealed class A");
    let user = b("package q;", "package p;").replace("public class B", "final class U");
    no_finding(vec![(
        "sealed",
        vec![
            file("p/K.java", &base, &sealed, &base),
            file("p/U.java", "", "", &user),
        ],
    )]);
}
