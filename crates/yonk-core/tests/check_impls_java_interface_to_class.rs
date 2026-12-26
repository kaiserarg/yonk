//! A Java interface one side turns into a class, and an `implements`, a lambda or
//! a method reference for it that the other side adds (bead yonk-1lp83.329).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that makes the class
/// and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    class: String,
    other: String,
}

const K: &str = "p/K.java";
const U: &str = "p/U.java";
const A: &str = "p/A.java";

/// The cases of the bead.
const EMPTY: &str = "package p;\n\ninterface K {\n}\n";
const EMPTY_CLASS: &str = "package p;\n\nabstract class K {\n}\n";
const ONE: &str = "package p;\n\ninterface K {\n    int n();\n}\n";
const ONE_CLASS: &str = "package p;\n\nabstract class K {\n    abstract int n();\n}\n";
const U_BASE: &str = "package p;\n\nclass U {\n}\n";
const U_IMPLEMENTS: &str = "package p;\n\nclass U implements K {\n}\n";
const U_LAMBDA: &str = "package p;\n\nclass U {\n    K k = () -> 1;\n}\n";

const CLASS: &str = "`K` became a class in ours, but";
const NOT: &str = "`K` became a class in ours and is no longer an interface, but";

fn file(path: &'static str, base: &str, class: &str, other: &str) -> File {
    File {
        path,
        base: base.into(),
        class: class.into(),
        other: other.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `K.java` without a method, which one side makes a class.
fn empty() -> File {
    file(K, EMPTY, EMPTY_CLASS, EMPTY)
}

/// `K.java` with one method, which one side makes a class.
fn one() -> File {
    file(K, ONE, ONE_CLASS, ONE)
}

/// `U.java`, which the other side changes to `text`.
fn u(text: &str) -> File {
    file(U, U_BASE, U_BASE, text)
}

/// A class `U` of package `p` around `body`.
fn class_u(body: &str) -> String {
    format!("package p;\n\nclass U {{\n{body}}}\n")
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
    let text = merge(&f.class, &f.other);
    assert_eq!(text, merge(&f.other, &f.class), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.class, &f.other),
        MergeSide::Theirs => (&f.other, &f.class),
    }
}

/// Every finding when `side` makes the class.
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

/// The findings on git's merged text when ours makes the class. The other side
/// order must give the same with the sides swapped.
fn found(name: &str, files: &[File]) -> Vec<Finding> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.class, &f.other, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    in_both_orders(name, files, &merged)
}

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

/// Exactly these findings on `K`, all in `path`.
fn assert_found(name: &str, files: &[File], path: &str, messages: &[String]) {
    let want: Vec<Finding> = messages
        .iter()
        .map(|message| Finding {
            path: Some(path.into()),
            kind: FindingKind::BrokenReference,
            symbol: "K".into(),
            side: Some(MergeSide::Ours),
            message: message.clone(),
        })
        .collect();
    assert_eq!(found(name, files), want, "{name}");
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_eq!(found(name, &files), [], "{name}");
    }
}

#[test]
fn the_beads_cases_are_reported_once() {
    let implements = format!("{CLASS} class `U` from theirs implements it (line 3)");
    let lambda = format!("{NOT} `k` from theirs is a lambda (line 4)");
    assert_found("java-iface-class", &[empty(), u(U_IMPLEMENTS)], U, &[implements]);
    assert_found("java-iface-anon-lambda", &[one(), u(U_LAMBDA)], U, &[lambda]);
}

#[test]
fn every_type_that_names_it_as_an_interface_is_reported() {
    for (text, tail) in [
        ("record U(int a) implements K {\n}\n", "record `U` from theirs implements it (line 3)"),
        ("enum U implements K {\n    A\n}\n", "enum `U` from theirs implements it (line 3)"),
        ("interface U extends K {\n}\n", "interface `U` from theirs extends it (line 3)"),
        ("abstract class U\n    implements Cloneable, K {\n}\n", "class `U` from theirs implements it (line 4)"),
        ("class U {\n    static class V implements K {\n    }\n}\n", "class `V` from theirs implements it (line 4)"),
    ] {
        let files = [empty(), file(U, "", "", &format!("package p;\n\n{text}"))];
        assert_found(text, &files, U, &[format!("{CLASS} {tail}")]);
    }
}

#[test]
fn every_variable_with_a_written_type_is_reported() {
    for (name, body, tail) in [
        (
            "method reference",
            "    static int one() { return 1; }\n    K k = U::one;\n",
            "`k` from theirs is a method reference (line 5)",
        ),
        (
            "local",
            "    void go() {\n        final K k = () -> 1;\n    }\n",
            "`k` from theirs is a lambda (line 5)",
        ),
        (
            "interface constant",
            "    interface C {\n        K k = () -> 1;\n    }\n",
            "`k` from theirs is a lambda (line 5)",
        ),
    ] {
        assert_found(name, &[one(), u(&class_u(body))], U, &[format!("{NOT} {tail}")]);
    }
}

#[test]
fn a_class_that_is_not_abstract_or_is_generic_is_reported() {
    let plain = file(K, EMPTY, &EMPTY.replace("interface", "class"), EMPTY);
    let want = format!("{CLASS} class `U` from theirs implements it (line 3)");
    assert_found("plain", &[plain, u(U_IMPLEMENTS)], U, std::slice::from_ref(&want));

    let [base, class] = [EMPTY, EMPTY_CLASS].map(|t| t.replace(" K ", " K<T> "));
    let files = [
        file(K, &base, &class, &base),
        u(&U_IMPLEMENTS.replace("K", "K<String>")),
    ];
    assert_found("generic implements", &files, U, &[want]);

    let [base, class] = [ONE, ONE_CLASS].map(|t| t.replace(" K ", " K<T> "));
    let files = [
        file(K, &base, &class, &base),
        u(&U_LAMBDA.replace("K k", "K<String> k")),
    ];
    let want = format!("{NOT} `k` from theirs is a lambda (line 4)");
    assert_found("generic lambda", &files, U, &[want]);
}

#[test]
fn an_imported_interface_is_reported() {
    let path = "q/U.java";
    let [base, class] = [EMPTY, EMPTY_CLASS].map(|t| {
        t.replace("interface", "public interface")
            .replace("abstract", "public abstract")
    });
    let files = [
        file(K, &base, &class, &base),
        file(path, "", "", "package q;\n\nimport p.K;\n\nclass U implements K {\n}\n"),
    ];
    let want = format!("{CLASS} class `U` from theirs implements it (line 5)");
    assert_found("import", &files, path, &[want]);
}

/// One file, with and without a path, as the merge driver checks it.
#[test]
fn both_in_one_file_are_reported() {
    let base = "class O {\n    interface K {\n    }\n\n    void one() {}\n\n    void two() {}\n}\n";
    let f = file(
        K,
        base,
        &base.replace("interface K", "static class K"),
        &base.replace(
            "    void two() {}\n",
            "    void two() {}\n\n    static class U implements K {\n    }\n",
        ),
    );
    let files = std::slice::from_ref(&f);
    let want = format!("{CLASS} class `U` from theirs implements it (line 9)");
    assert_found("one file", files, K, &[want]);

    let merged = merged("one file", &f);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (ours, theirs) = sides(&f, side);
        let mut want = findings(files, std::slice::from_ref(&merged), side);
        want[0].path = None;
        assert_eq!(check(java(), &f.base, ours, theirs, &merged), want);
    }
}

#[test]
fn a_side_that_fixed_its_own_subtypes_is_reported() {
    let a = "package p;\n\nclass A implements K {\n}\n";
    let files = [
        empty(),
        file(A, a, &a.replace("implements", "extends"), a),
        u(U_IMPLEMENTS),
    ];
    let want = format!("{CLASS} class `U` from theirs implements it (line 3)");
    assert_found("fixed", &files, U, &[want]);
}

#[test]
fn a_use_a_class_allows_is_not_reported() {
    no_finding(vec![(
        "anonymous class",
        vec![
            one(),
            u(&class_u("    K k = new K() {\n        public int n() { return 1; }\n    };\n")),
        ],
    )]);
    let files = [empty(), u(U_IMPLEMENTS)];
    let merged = [EMPTY_CLASS, &U_IMPLEMENTS.replace("implements", "extends")].map(String::from);
    assert_eq!(in_both_orders("extends", &files, &merged), []);

    // Written so on the other side already.
    let files = [empty(), u(&U_IMPLEMENTS.replace("implements", "extends"))];
    assert_eq!(found("extends on its side", &files), []);
}

#[test]
fn a_name_that_may_be_another_type_is_not_reported() {
    let mut cases = Vec::new();
    for (k, text) in [(empty(), U_IMPLEMENTS), (one(), U_LAMBDA)] {
        cases.push((
            "declared twice",
            vec![
                k.clone(),
                u(text),
                same("q/K.java", "package q;\n\ninterface K {\n}\n"),
            ],
        ));
        cases.push((
            "import of another K",
            vec![k.clone(), u(&text.replace("package p;\n", "package p;\n\nimport q.K;\n"))],
        ));
        cases.push((
            "type parameter of the class",
            vec![k.clone(), u(&text.replace("class U", "class U<K>"))],
        ));
        cases.push((
            "other package",
            vec![k.clone(), file("q/U.java", "", "", &text.replace("package p", "package q"))],
        ));
        cases.push((
            "other source tree",
            vec![k, file("other/p/U.java", "", "", text)],
        ));
    }
    cases.push((
        "type parameter of a method",
        vec![one(), u(&class_u("    <K> void go() {\n        K k = () -> 1;\n    }\n"))],
    ));
    cases.push((
        "lambda in a class with an unseen supertype",
        vec![one(), u(&U_LAMBDA.replace("class U", "class U extends Unseen"))],
    ));
    cases.push((
        "subtype in a class with an unseen supertype",
        vec![
            empty(),
            u("package p;\n\nclass U extends Unseen {\n    class V implements K {\n    }\n}\n"),
        ],
    ));
    no_finding(cases);
}

#[test]
fn a_lambda_without_a_type_written_there_is_not_reported() {
    let case = |body: &str| vec![one(), u(&class_u(body))];
    no_finding(vec![
        ("argument", case("    void take(K k) {}\n    void go() { take(() -> 1); }\n")),
        ("var", case("    void go() { var k = (K) () -> 1; }\n")),
        ("cast", case("    Object k = (K) () -> 1;\n")),
        ("ternary", case("    K k = true ? () -> 1 : () -> 2;\n")),
        ("returned", case("    K make() {\n        return () -> 1;\n    }\n")),
        ("assignment", case("    K k;\n    void go() { k = () -> 1; }\n")),
        ("another interface", case("    Runnable k = () -> {};\n")),
    ]);
}

#[test]
fn a_use_that_was_broken_on_one_side_is_not_reported() {
    let left = |k: File, text: &str, body: &str| vec![k, same(A, body), u(text)];
    let k = |change: fn(&str) -> String| {
        file(K, &change(ONE), &change(ONE_CLASS), &change(ONE))
    };
    let marked = file(
        K,
        &ONE.replace("interface", "@FunctionalInterface\ninterface"),
        &ONE_CLASS.replace("abstract class", "@FunctionalInterface\nabstract class"),
        &ONE.replace("interface", "@FunctionalInterface\ninterface"),
    );
    let sealed = "package p;\n\nsealed interface K permits A {\n}\n";
    no_finding(vec![
        (
            "subtype left behind",
            left(empty(), U_IMPLEMENTS, "package p;\n\nclass A implements K {\n}\n"),
        ),
        (
            "subtype with a path left behind",
            left(empty(), U_IMPLEMENTS, "package p;\n\nclass A implements p.K {\n}\n"),
        ),
        (
            "lambda left behind",
            left(one(), U_LAMBDA, "package p;\n\nclass A {\n    K a = () -> 2;\n}\n"),
        ),
        (
            "returned lambda left behind",
            left(
                one(),
                U_LAMBDA,
                "package p;\n\nclass A {\n    K a() {\n        return () -> 2;\n    }\n}\n",
            ),
        ),
        ("lambda for no method", vec![empty(), u(U_LAMBDA)]),
        (
            "lambda for two methods",
            vec![k(|t| t.replace("int n();", "int n();\n    int m();")), u(U_LAMBDA)],
        ),
        ("class without the method", vec![one(), u(U_IMPLEMENTS)]),
        ("@FunctionalInterface", vec![marked, u(U_LAMBDA)]),
        (
            "sealed interface",
            vec![
                file(K, sealed, &sealed.replace("interface", "abstract class"), sealed),
                u(U_IMPLEMENTS),
            ],
        ),
    ]);
}

#[test]
fn a_change_of_one_side_or_of_both_is_not_reported() {
    let mut cases = Vec::new();
    for (k, text) in [(empty(), U_IMPLEMENTS), (one(), U_LAMBDA)] {
        cases.push(("one side", vec![k.clone(), file(U, U_BASE, text, U_BASE)]));
        cases.push(("use in base", vec![k.clone(), same(U, text)]));
        let both = file(K, &k.base, &k.class, &k.class);
        cases.push(("both made the class", vec![both, u(text)]));
        cases.push(("no class", vec![same(K, &k.base), u(text)]));
    }
    no_finding(cases);
}

#[test]
fn an_interface_that_became_a_record_or_enum_is_not_reported() {
    let to = |text: &str| vec![file(K, EMPTY, text, EMPTY), u(U_IMPLEMENTS)];
    no_finding(vec![
        ("record", to("package p;\n\nrecord K() {\n}\n")),
        ("enum", to("package p;\n\nenum K {\n}\n")),
    ]);
}

#[test]
fn a_merged_text_without_the_problem_is_not_reported() {
    let files = [one(), u(U_LAMBDA)];
    for (name, k, u) in [
        ("no lambda", ONE_CLASS, U_BASE),
        ("still an interface", ONE, U_LAMBDA),
        ("does not parse", ONE_CLASS, "package p;\n\nclass U {\n    K k = () -> 1;\n"),
    ] {
        let merged = [k, u].map(String::from);
        assert_eq!(in_both_orders(name, &files, &merged), [], "{name}");
    }
}

#[test]
fn an_interface_an_unreadable_file_may_declare_is_not_reported() {
    for (text, want) in [
        ("package p; interface K { void (; }", 0),
        ("package p; class K { void (; }", 0),
        ("package p; interface J { void (; }", 1),
    ] {
        for (k, class, new) in [(empty(), EMPTY_CLASS, U_IMPLEMENTS), (one(), ONE_CLASS, U_LAMBDA)] {
            let files = [k, u(new), same("p/Broken.java", text)];
            let merged = [class, new, text].map(String::from);
            let found = in_both_orders(text, &files, &merged);
            assert_eq!(found.len(), want, "{text}: {found:#?}");
        }
    }
}
