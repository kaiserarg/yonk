//! A Java interface one side gives a second abstract method, and a lambda or
//! method reference for it that the other side adds (bead yonk-1lp83.151).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the method
/// and on the side that adds the lambda.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    method: String,
    lambda: String,
}

const K: &str = "src/main/java/p/K.java";
const U: &str = "src/main/java/p/U.java";

/// The cases of the bead.
const K_BASE: &str = "package p;\n\npublic interface K {\n    int run();\n}\n";
const K_GROWN: &str = "package p;\n\npublic interface K {\n    int run();\n\n    int stop();\n}\n";
const U_BASE: &str = "package p;\n\npublic class U {\n}\n";
const U_LAMBDA: &str = "package p;\n\npublic class U {\n    K k = () -> 1;\n}\n";
const U_ONE: &str =
    "package p;\n\npublic class U {\n    static int one() {\n        return 1;\n    }\n}\n";
const U_REF: &str = "package p;\n\npublic class U {\n    static int one() {\n        return 1;\n    }\n\n    K k = U::one;\n}\n";

const GREW: &str = "`K` gained method `stop` in ours and is no longer a functional interface, but";

fn file(path: &'static str, base: &str, method: &str, lambda: &str) -> File {
    File {
        path,
        base: base.into(),
        method: method.into(),
        lambda: lambda.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `K.java`, which one side changes from `base` to `grown`.
fn k(base: &str, grown: &str) -> File {
    file(K, base, grown, base)
}

/// The bead's `K.java`, whose one side adds `method` instead of `int stop();`.
fn k_with(method: &str) -> File {
    k(K_BASE, &K_GROWN.replace("int stop();", method))
}

/// A Java file of package `p` with a class `U` around `body`.
fn class_u(body: &str) -> String {
    format!("package p;\n\npublic class U {{\n{body}}}\n")
}

/// `U.java`, to which the other side adds `body`.
fn u(body: &str) -> File {
    file(U, U_BASE, U_BASE, &class_u(body))
}

/// The bead's `K.java`, and this body of `U`.
fn bead_k_and(body: &str) -> Vec<File> {
    vec![k(K_BASE, K_GROWN), u(body)]
}

/// The bead's lambda, and this change of `K.java`.
fn bead_u_and(k: File) -> Vec<File> {
    vec![k, file(U, U_BASE, U_BASE, U_LAMBDA)]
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
    let text = merge(&f.method, &f.lambda);
    assert_eq!(text, merge(&f.lambda, &f.method), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.method, &f.lambda),
        MergeSide::Theirs => (&f.lambda, &f.method),
    }
}

/// Every finding when `side` adds the method.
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

/// The findings on git's merged text when ours adds the method. The other side
/// order must give the same with the sides swapped.
fn found(name: &str, files: &[File]) -> Vec<Finding> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.method, &f.lambda, m] {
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
    for (name, base, new, tail) in [
        (
            "java-lambda",
            U_BASE,
            U_LAMBDA,
            "`k` from theirs is a lambda (line 4)",
        ),
        (
            "java-methodref",
            U_ONE,
            U_REF,
            "`k` from theirs is a method reference (line 8)",
        ),
    ] {
        let files = [k(K_BASE, K_GROWN), file(U, base, base, new)];
        assert_found(name, &files, U, &[format!("{GREW} {tail}")]);
    }
}

#[test]
fn every_place_with_a_written_type_is_reported() {
    for (name, body, tail) in [
        (
            "local",
            "    int go() {\n        final K k = () -> 1;\n        return k.run();\n    }\n",
            "`k` from theirs is a lambda (line 5)",
        ),
        (
            "returned lambda",
            "    K make() {\n        return () -> 1;\n    }\n",
            "`make` from theirs returns a lambda (line 5)",
        ),
        (
            "returned method reference",
            "    static int one() { return 1; }\n    K make() {\n        return U::one;\n    }\n",
            "`make` from theirs returns a method reference (line 6)",
        ),
        (
            "return after a lambda with its own",
            "    K make() {\n        Runnable r = () -> { return; };\n        return () -> 1;\n    }\n",
            "`make` from theirs returns a lambda (line 6)",
        ),
        (
            "interface constant",
            "    interface C {\n        K k = () -> 1;\n    }\n",
            "`k` from theirs is a lambda (line 5)",
        ),
        (
            "value on a later line",
            "    private static final K k =\n        () -> 1;\n",
            "`k` from theirs is a lambda (line 5)",
        ),
        (
            "in an anonymous class of a type that is seen",
            "    Object o = new U() {\n        K k = () -> 1;\n    };\n",
            "`k` from theirs is a lambda (line 5)",
        ),
    ] {
        assert_found(name, &bead_k_and(body), U, &[format!("{GREW} {tail}")]);
    }
}

#[test]
fn every_variable_of_a_declaration_is_reported() {
    let files = bead_k_and("    K a = () -> 1, b = null, c = () -> 2;\n");
    let message = |name| format!("{GREW} `{name}` from theirs is a lambda (line 4)");
    assert_found("two variables", &files, U, &[message("a"), message("c")]);
}

#[test]
fn every_new_method_is_named() {
    let files = bead_u_and(k_with("int stop();\n    int pause();"));
    assert_found(
        "two methods",
        &files,
        U,
        &["`K` gained methods `pause`, `stop` in ours and is no longer a functional interface, but `k` from theirs is a lambda (line 4)".into()],
    );
}

#[test]
fn a_generic_interface_is_reported() {
    let [base, grown] = [K_BASE, K_GROWN].map(|t| t.replace("interface K", "interface K<T>"));
    let files = [k(&base, &grown), u("    K<String> k = () -> 1;\n")];
    let want = format!("{GREW} `k` from theirs is a lambda (line 4)");
    assert_found("generic", &files, U, &[want]);
}

#[test]
fn an_imported_interface_is_reported() {
    let path = "src/main/java/q/U.java";
    let text = "package q;\n\nimport p.K;\n\nclass U {\n    K k = () -> 1;\n}\n";
    let files = [k(K_BASE, K_GROWN), file(path, "", "", text)];
    let want = format!("{GREW} `k` from theirs is a lambda (line 6)");
    assert_found("import", &files, path, &[want]);
}

#[test]
fn a_method_an_interface_inherits_is_reported() {
    let j = "src/main/java/p/J.java";
    let [base, grown] = [K_BASE, K_GROWN].map(|t| t.replace("interface K", "interface J"));
    let sub = "package p;\n\npublic interface K extends J, java.io.Serializable {\n}\n";
    let files = [
        file(j, &base, &grown, &base),
        same(K, sub),
        file(U, U_BASE, U_BASE, U_LAMBDA),
    ];
    let want = format!("{GREW} `k` from theirs is a lambda (line 4)");
    assert_found("inherited", &files, U, std::slice::from_ref(&want));

    // The same `J`, reached twice.
    let mut twice = files.to_vec();
    twice[1] = same(
        K,
        "package p;\n\npublic interface K extends A, B {\n}\n\ninterface A extends J {}\n\ninterface B extends J {}\n",
    );
    assert_found("inherited twice", &twice, U, &[want]);
}

/// One file, with and without a path, as the merge driver checks it.
#[test]
fn both_in_one_file_are_reported() {
    let base = "interface K {\n    int run();\n}\n\nclass P {\n    void one() {}\n}\n";
    let f = File {
        path: K,
        base: base.into(),
        method: base.replace("int run();\n", "int run();\n    int stop();\n"),
        lambda: format!("{base}\nclass U {{\n    K k = () -> 1;\n}}\n"),
    };
    let files = std::slice::from_ref(&f);
    let want = format!("{GREW} `k` from theirs is a lambda (line 11)");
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
fn a_new_method_a_lambda_need_not_have_is_not_reported() {
    for method in [
        "default int stop() { return 1; }",
        "static int stop() { return 1; }",
        "private int stop() { return 1; }",
        "String toString();",
        "int hashCode();",
        "boolean equals(Object o);",
        "boolean equals(java.lang.Object o);",
    ] {
        no_finding(vec![(method, bead_u_and(k_with(method)))]);
    }
}

#[test]
fn an_interface_that_is_not_surely_broken_is_not_reported() {
    let from = |run: &str| {
        let [base, grown] = [K_BASE, K_GROWN].map(|t| t.replace("int run();", run));
        bead_u_and(k(&base, &grown))
    };
    let extends = |what: &str| {
        let [base, grown] =
            [K_BASE, K_GROWN].map(|t| t.replace("interface K", &format!("interface K {what}")));
        bead_u_and(k(&base, &grown))
    };
    // `J` gains `stop`, for which `K extends J` has a body.
    let j = "src/main/java/p/J.java";
    let [j_base, j_grown] = [K_BASE, K_GROWN].map(|t| t.replace("interface K", "interface J"));
    let sub =
        "package p;\n\npublic interface K extends J {\n    default int stop() { return 1; }\n}\n";
    no_finding(vec![
        ("no method in base", from("")),
        ("two methods in base", from("int run();\n    int go();")),
        ("overloads", from("int run(int a);\n    int run(String a);")),
        ("generic method", from("<T> T run();")),
        ("new generic method", bead_u_and(k_with("<T> T stop();"))),
        ("protected method of Object", bead_u_and(k_with("Object clone();"))),
        ("unseen supertype", extends("extends Unseen")),
        ("cyclic supertypes", extends("extends K")),
        (
            "a default for the new method",
            vec![
                file(j, &j_base, &j_grown, &j_base),
                same(K, sub),
                file(U, U_BASE, U_BASE, U_LAMBDA),
            ],
        ),
        (
            "one method replaced by another",
            bead_u_and(k(K_BASE, &K_BASE.replace("run", "stop"))),
        ),
        (
            "a class",
            bead_u_and(k(
                &K_BASE.replace("interface K", "abstract class K").replace("int run", "abstract int run"),
                &K_GROWN
                    .replace("interface K", "abstract class K")
                    .replace("int run", "abstract int run")
                    .replace("int stop", "abstract int stop"),
            )),
        ),
    ]);
}

#[test]
fn a_lambda_without_a_written_type_is_not_reported() {
    no_finding(vec![
        (
            "argument",
            bead_k_and("    void take(K k) {}\n    void go() { take(() -> 1); }\n"),
        ),
        ("var", bead_k_and("    void go() { var k = (K) () -> 1; }\n")),
        ("cast", bead_k_and("    Object k = (K) () -> 1;\n")),
        ("array", bead_k_and("    K[] k = { () -> 1 };\n")),
        ("array after the name", bead_k_and("    K k[] = { () -> 1 };\n")),
        (
            "assignment",
            bead_k_and("    K k;\n    void go() { k = () -> 1; }\n"),
        ),
        (
            "return of a lambda inside a lambda",
            bead_k_and("    K make() {\n        java.util.function.Supplier<K> s = () -> { return () -> 1; };\n        return null;\n    }\n"),
        ),
        (
            "return of an array",
            bead_k_and("    K make()[] {\n        return null;\n    }\n"),
        ),
        (
            "another interface",
            bead_k_and("    Runnable k = () -> {};\n"),
        ),
        ("not a lambda", bead_k_and("    K k = null;\n")),
    ]);
}

#[test]
fn a_name_that_may_be_another_type_is_not_reported() {
    let with = |extra: File| {
        let mut files = bead_u_and(k(K_BASE, K_GROWN));
        files.push(extra);
        files
    };
    let elsewhere = |path, text: &str| vec![k(K_BASE, K_GROWN), file(path, "", "", text)];
    no_finding(vec![
        (
            "class around it extends an unseen type",
            elsewhere(U, &U_LAMBDA.replace("class U", "class U extends Unseen")),
        ),
        (
            "anonymous class of an unseen type",
            bead_k_and("    Object o = new Unseen() {\n        K k = () -> 1;\n    };\n"),
        ),
        (
            "type parameter",
            elsewhere(U, &U_LAMBDA.replace("class U", "class U<K>")),
        ),
        (
            "import of another K",
            elsewhere(U, &U_LAMBDA.replace("package p;\n", "package p;\n\nimport q.K;\n")),
        ),
        ("written path", bead_k_and("    q.K k = () -> 1;\n")),
        (
            "declared twice",
            with(same("src/main/java/q/K.java", "package q;\n\ninterface K {}\n")),
        ),
        (
            "other package",
            elsewhere("src/main/java/q/U.java", &U_LAMBDA.replace("package p", "package q")),
        ),
        (
            "other source tree",
            elsewhere("other/src/main/java/p/U.java", U_LAMBDA),
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let marked = |text: &str| text.replace("public interface", "@FunctionalInterface\npublic interface");
    let own = "    K old = () -> 2;\n";
    let v = "src/main/java/p/V.java";
    no_finding(vec![
        (
            "both changes on one side",
            vec![k(K_BASE, K_GROWN), file(U, U_BASE, U_LAMBDA, U_BASE)],
        ),
        (
            "the lambda is in base",
            vec![k(K_BASE, K_GROWN), same(U, U_LAMBDA)],
        ),
        (
            "the side that added the method left a lambda behind",
            vec![
                k(K_BASE, K_GROWN),
                same(v, &class_u(own).replace("class U", "class V")),
                file(U, U_BASE, U_BASE, U_LAMBDA),
            ],
        ),
        (
            "both sides added the method",
            bead_u_and(file(K, K_BASE, K_GROWN, K_GROWN)),
        ),
        (
            "the method is in base",
            bead_u_and(k(K_GROWN, &K_GROWN.replace("int stop", "/** Stops. */\n    int stop"))),
        ),
        (
            "@FunctionalInterface",
            bead_u_and(k(&marked(K_BASE), &marked(K_GROWN))),
        ),
        (
            "@java.lang.FunctionalInterface",
            bead_u_and(k(
                &marked(K_BASE).replace("@F", "@java.lang.F"),
                &marked(K_GROWN).replace("@F", "@java.lang.F"),
            )),
        ),
    ]);
}

#[test]
fn a_merged_text_without_the_problem_is_not_reported() {
    let files = bead_u_and(k(K_BASE, K_GROWN));
    let fixed = class_u("    K k = new K() {\n        public int run() { return 1; }\n        public int stop() { return 2; }\n    };\n");
    for (name, k, u) in [
        ("an anonymous class instead", K_GROWN, fixed.as_str()),
        ("the method left out", K_BASE, U_LAMBDA),
        ("does not parse", K_GROWN, "package p;\n\nclass U {\n    K k = () -> 1;\n"),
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
        let mut files = bead_u_and(k(K_BASE, K_GROWN));
        files.push(same("src/main/java/p/Broken.java", text));
        let merged = [K_GROWN, U_LAMBDA, text].map(String::from);
        let found = in_both_orders(text, &files, &merged);
        assert_eq!(found.len(), want, "{text}: {found:#?}");
    }
}
