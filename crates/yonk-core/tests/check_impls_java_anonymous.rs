//! A Java interface one side gives another abstract method, and an anonymous
//! class of it that the other side adds (bead yonk-1lp83.231).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the method
/// and on the side that adds the class.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    method: String,
    class: String,
}

/// The case of the bead.
const I_BASE: &str = "interface I {\n    int a();\n\n    int z();\n}\n";
const I_GROWN: &str = "interface I {\n    int a();\n\n    int b();\n\n    int z();\n}\n";
const U_BASE: &str = "class U {\n}\n";
const U_NEW: &str = "class U {\n    I i = new I() {\n        public int a() {\n            return 1;\n        }\n\n        public int z() {\n            return 2;\n        }\n    };\n}\n";

/// The body of a class that has the methods of `I` in base.
const BODY: &str = "{ public int a() { return 1; } public int z() { return 2; } }";
const ANONYMOUS: &str = "`I` gained method `b` in ours, but an anonymous class doesn't implement it";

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

/// The bead's `I.java`.
fn i() -> File {
    file("I.java", I_BASE, I_GROWN, I_BASE)
}

/// `I.java`, whose one side adds `method` instead of `int b();`.
fn i_with(method: &str) -> File {
    file("I.java", I_BASE, &I_GROWN.replace("int b();", method), I_BASE)
}

/// `U.java`, which the other side changes from the bead's text to `text`.
fn u(text: &str) -> File {
    file("U.java", U_BASE, U_BASE, text)
}

/// `U.java`, to which the other side adds `member`; the `{}` of `new I() {}` stands for
/// [`BODY`].
fn u_with(member: &str) -> File {
    let member = member.replace("() {}", &format!("() {BODY}"));
    u(&format!("class U {{\n    {member}\n}}\n"))
}

/// `f` at `path`, with every text after `head`.
fn moved(f: File, path: &'static str, head: &str) -> File {
    let [base, method, class] = [f.base, f.method, f.class].map(|t| format!("{head}{t}"));
    File {
        path,
        base,
        method,
        class,
    }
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

/// Every finding when `side` adds the method.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.method, &f.class),
                MergeSide::Theirs => (&f.class, &f.method),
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

/// The findings when ours adds the method. The other side order must give the
/// same with the sides swapped.
fn in_both_orders(name: &str, files: &[File], merged: &[String]) -> Vec<Finding> {
    let ours = findings(files, merged, MergeSide::Ours);
    let theirs = findings(files, merged, MergeSide::Theirs);
    let swapped: Vec<Finding> = ours.iter().cloned().map(swap).collect();
    assert_eq!(theirs, swapped, "{name}: the side orders differ");
    ours
}

fn swap(mut f: Finding) -> Finding {
    f.side = f.side.map(|s| match s {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    });
    f.message = f
        .message
        .replace("in ours", "in #")
        .replace("from theirs", "from ours")
        .replace("in #", "in theirs");
    f
}

/// [`in_both_orders`] on git's merged text. Every text must parse: a case that
/// does not would be silent for the wrong reason.
fn found(name: &str, files: &[File]) -> Vec<Finding> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.method, &f.class, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    in_both_orders(name, files, &merged)
}

/// Exactly one finding, on `I`, in `path`.
fn assert_found(name: &str, files: &[File], path: &str, message: &str) {
    let want = Finding {
        path: Some(path.into()),
        kind: FindingKind::MissingField,
        symbol: "I".into(),
        side: Some(MergeSide::Ours),
        message: message.into(),
    };
    assert_eq!(found(name, files), [want], "{name}");
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_eq!(found(name, &files), [], "{name}");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = [i(), u(U_NEW)];
    assert_found("java-anonymous-class", &files, "U.java", ANONYMOUS);

    let merged = [I_GROWN, U_NEW].map(String::from);
    let theirs = findings(&files, &merged, MergeSide::Theirs);
    assert_eq!(theirs.len(), 1, "{theirs:#?}");
    assert_eq!(theirs[0].side, Some(MergeSide::Theirs));
    assert_eq!(
        theirs[0].message,
        "`I` gained method `b` in theirs, but an anonymous class doesn't implement it"
    );
}

#[test]
fn an_anonymous_class_is_reported_wherever_it_is() {
    for (name, member) in [
        ("local", "void go() { I i = new I() {}; }"),
        ("argument", "void take(I i) {}\n    void go() { take(new I() {}); }"),
        ("returned", "I make() { return new I() {}; }"),
    ] {
        assert_found(name, &[i(), u_with(member)], "U.java", ANONYMOUS);
    }
}

#[test]
fn the_type_is_found_by_the_rules_for_named_classes() {
    let generic = |text: &str| text.replace("interface I", "interface I<T>");
    let s = "abstract class S implements I {\n}\n";
    let test_tree = "m/src/test/java/U.java";
    for (name, files, path) in [
        (
            "package",
            vec![
                moved(i(), "p/I.java", "package p;\n\n"),
                moved(u(U_NEW), "p/U.java", "package p;\n\n"),
            ],
            "p/U.java",
        ),
        (
            "generic",
            vec![
                file("I.java", &generic(I_BASE), &generic(I_GROWN), &generic(I_BASE)),
                u_with("Object o = new I<String>() {};"),
            ],
            "U.java",
        ),
        (
            "abstract class of the merge",
            vec![i(), same("S.java", s), u_with("Object o = new S() {};")],
            "U.java",
        ),
        (
            "same package beats a glob import",
            vec![i(), u(&format!("import q.*;\n\n{U_NEW}"))],
            "U.java",
        ),
        (
            "test tree without a package",
            vec![
                moved(i(), "m/src/main/java/I.java", ""),
                moved(u(U_NEW), test_tree, ""),
            ],
            test_tree,
        ),
    ] {
        assert_found(name, &files, path, ANONYMOUS);
    }
}

#[test]
fn a_named_class_without_a_package_is_reported() {
    let class = format!("{U_BASE}\nclass T implements I {BODY}\n");
    let want = "`I` gained method `b` in ours, but class `T` from theirs doesn't implement it";
    assert_found("named", &[i(), u(&class)], "U.java", want);
}

#[test]
fn a_new_method_with_a_body_is_not_reported() {
    for method in [
        "default int b() { return 3; }",
        "static int b() { return 3; }",
    ] {
        no_finding(vec![(method, vec![i_with(method), u(U_NEW)])]);
    }
}

#[test]
fn a_class_with_supertypes_the_merge_does_not_show_is_not_reported() {
    let s = "abstract class S extends Unseen implements I {\n}\n";
    no_finding(vec![
        (
            "unseen class",
            vec![i(), u_with("Object o = new Unseen() {};")],
        ),
        (
            "class that extends an unseen one",
            vec![i(), same("S.java", s), u_with("Object o = new S() {};")],
        ),
        (
            "class around it extends an unseen one",
            vec![i(), u(&U_NEW.replace("class U", "class U extends Unseen"))],
        ),
    ]);
}

#[test]
fn another_type_of_the_name_is_not_reported() {
    let p = "package p;\n\n";
    no_finding(vec![
        ("import", vec![i(), u(&format!("import other.I;\n\n{U_NEW}"))]),
        (
            "static import",
            vec![i(), u(&format!("import static other.O.I;\n\n{U_NEW}"))],
        ),
        (
            "written path",
            vec![i(), u_with("Object o = new other.I() {};")],
        ),
        (
            "member of the type of an object",
            vec![i(), u_with("Object o = p.new I() {};")],
        ),
        (
            "type parameter",
            vec![i(), u(&U_NEW.replace("class U", "class U<I>"))],
        ),
        (
            "declared twice",
            vec![i(), u(U_NEW), same("V.java", "class V {\n    interface I {}\n}\n")],
        ),
        (
            "other directory",
            vec![moved(i(), "x/I.java", ""), u(U_NEW)],
        ),
        (
            "only the interface has a package",
            vec![moved(i(), "I.java", p), u(U_NEW)],
        ),
        (
            "only the class has a package",
            vec![i(), moved(u(U_NEW), "U.java", p)],
        ),
        (
            "member of another type",
            vec![
                file(
                    "I.java",
                    &format!("class O {{\n{I_BASE}}}\n"),
                    &format!("class O {{\n{I_GROWN}}}\n"),
                    &format!("class O {{\n{I_BASE}}}\n"),
                ),
                u(U_NEW),
            ],
        ),
        (
            "compact source file",
            vec![moved(i(), "I.java", "void main() {}\n\n"), u(U_NEW)],
        ),
    ]);
}

#[test]
fn an_interface_an_unreadable_file_may_declare_is_not_reported() {
    for (text, want) in [
        ("interface I { void (; }", 0),
        ("interface J { void (; }", 1),
    ] {
        let files = [i(), u(U_NEW), same("Broken.java", text)];
        let merged = [I_GROWN, U_NEW, text].map(String::from);
        let found = in_both_orders(text, &files, &merged);
        assert_eq!(found.len(), want, "{text}: {found:#?}");
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let v = U_NEW.replace("class U", "class V");
    no_finding(vec![
        (
            "both changes on one side",
            vec![i(), file("U.java", U_BASE, U_NEW, U_BASE)],
        ),
        (
            "only the class is new",
            vec![same("I.java", I_BASE), u(U_NEW)],
        ),
        ("only the method is new", vec![i(), same("U.java", U_BASE)]),
        (
            "broken in base",
            vec![
                file("I.java", I_GROWN, &I_GROWN.replace("int z", "/** Z. */\n    int z"), I_GROWN),
                same("U.java", U_NEW),
            ],
        ),
        (
            "the side that added the method left a class behind",
            vec![i(), u(U_NEW), same("V.java", &v)],
        ),
        (
            "both sides added the method",
            vec![file("I.java", I_BASE, I_GROWN, I_GROWN), u(U_NEW)],
        ),
    ]);
}

#[test]
fn a_class_that_has_the_method_is_not_reported() {
    let has_b = U_NEW.replace(
        "        public int z()",
        "        public int b() {\n            return 3;\n        }\n\n        public int z()",
    );
    assert_ne!(has_b, U_NEW);
    no_finding(vec![("written by the side", vec![i(), u(&has_b)])]);

    let merged = [I_GROWN.to_string(), has_b];
    let files = [i(), u(U_NEW)];
    assert_eq!(in_both_orders("fixed in the merge", &files, &merged), []);
}
