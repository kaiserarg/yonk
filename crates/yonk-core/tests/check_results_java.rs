//! A Java method one side makes return `void` or an `Optional`, and a use of
//! its old result the other side adds (bead yonk-1lp83.219).
use std::path::Path;
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// return type and on the side that adds the call.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changes: String,
    calls: String,
}

const INT: &str = "class A {\n    static int load() { return 1; }\n}\n";
const VOID: &str = "class A {\n    static void load() {}\n}\n";
const STR: &str =
    "import java.util.*;\nclass A {\n    static String load() { return \"\"; }\n}\n";
const OPT: &str = "import java.util.*;\nclass A {\n    static Optional<String> load() { return Optional.empty(); }\n}\n";
const B: &str = "class B {}\n";
const LENGTH: &str = "return A.load().length();";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that changes the type changes.
fn edits(path: &'static str, base: &str, changes: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: changes.into(),
        calls: base.into(),
    }
}

/// A file only the side that adds the call changes.
fn calls(path: &'static str, base: &str, calls: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: base.into(),
        calls: calls.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    edits(path, text, text)
}

/// `B` with the method `u` with this body.
fn u(body: &str) -> String {
    members(&format!("    int u() {{\n        {body}\n    }}"))
}

/// `B` with these members.
fn members(text: &str) -> String {
    format!("class B {{\n{text}\n}}\n")
}

/// `load` turns from `int` to `void`, and `B.java` becomes `b`.
fn void(b: &str) -> Vec<File> {
    vec![edits("A.java", INT, VOID), calls("B.java", B, b)]
}

/// `load` turns from `String` to `Optional<String>`, and `B.java` becomes `b`.
fn optional(b: &str) -> Vec<File> {
    vec![edits("A.java", STR, OPT), calls("B.java", B, b)]
}

fn and(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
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
    let text = merge(&f.changes, &f.calls);
    assert_eq!(text, merge(&f.calls, &f.changes), "{name}");
    text
}

fn sides(f: &File, changer: MergeSide) -> (&str, &str) {
    match changer {
        MergeSide::Ours => (&f.changes, &f.calls),
        MergeSide::Theirs => (&f.calls, &f.changes),
    }
}

/// Every finding, of any kind, when `changer` changes the type.
fn findings(
    files: &[File],
    merged: &[String],
    changer: MergeSide,
    repo: Option<&dyn RepoFiles>,
) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, changer);
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// What a finding says: `void`, or the method `Optional` lacks.
#[derive(Clone, Copy)]
enum Want {
    Void,
    Lacks(&'static str),
}
use Want::{Lacks, Void};

fn finding(path: Option<&str>, changer: MergeSide, want: Want) -> Finding {
    let (s, o) = match changer {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "load".into(),
        side: Some(changer),
        message: match want {
            Void => format!(
                "{s} made `A.load` return `void`, but {o} added a call that uses its result"
            ),
            Lacks(method) => format!(
                "{s} made `A.load` return an `Optional`, but {o} added a call of `{method}` on \
                 its result, which `Optional` does not have"
            ),
        },
    }
}

/// Check git's merged text in both side orders: exactly one finding for each
/// path.
fn assert_found_in(
    name: &str,
    files: &[File],
    repo: Option<&dyn RepoFiles>,
    want: &[(&str, Want)],
) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.changes, &f.calls, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in SIDES {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, want)| finding(Some(path), side, *want))
            .collect();
        let got = findings(files, &merged, side, repo);
        assert_eq!(got, want, "{name} ({side:?} changed the type)");
    }
}

fn assert_found(name: &str, files: &[File], want: &[(&str, Want)]) {
    assert_found_in(name, files, None, want);
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_cases_are_reported_once() {
    let use_void = "class B {\n    int u() { return A.load() + 1; }\n}\n";
    let use_optional = "class B {\n    int u() { return A.load().length(); }\n}\n";
    for (files, ours, theirs) in [
        (
            void(use_void),
            "ours made `A.load` return `void`, but theirs added a call that uses its result",
            "theirs made `A.load` return `void`, but ours added a call that uses its result",
        ),
        (
            optional(use_optional),
            "ours made `A.load` return an `Optional`, but theirs added a call of `length` on its result, which `Optional` does not have",
            "theirs made `A.load` return an `Optional`, but ours added a call of `length` on its result, which `Optional` does not have",
        ),
    ] {
        let merged = [files[0].changes.clone(), files[1].calls.clone()];
        for (side, message) in [(MergeSide::Ours, ours), (MergeSide::Theirs, theirs)] {
            let want = Finding {
                path: Some("B.java".into()),
                kind: FindingKind::BrokenReference,
                symbol: "load".into(),
                side: Some(side),
                message: message.into(),
            };
            assert_eq!(findings(&files, &merged, side, None), [want]);
        }
    }
}

#[test]
fn every_value_use_of_a_void_call_is_reported() {
    for body in [
        "return A.load();",
        "return (A.load());",
        "return 1 + A.load();",
        "return -A.load();",
        "return A.load() > 0 ? 1 : 2;",
        "return 1 > 0 ? A.load() : 2;",
        "return (int) A.load();",
        "int x = A.load(); return x;",
        "int x; x = A.load(); return x;",
        "int x = 0; x += A.load(); return x;",
        "return Math.abs(A.load());",
        "return new Integer(A.load());",
        "int[] x = { A.load() }; return x[0];",
        "return new int[] { 1 }[A.load()];",
        "switch (A.load()) { default: return 1; }",
        "if (A.load() == 1) { return 1; } return 2;",
        "for (int i = 0; i < A.load(); i++) { } return 2;",
        "A.load(); return A.load();",
    ] {
        assert_found(body, &void(&u(body)), &[("B.java", Void)]);
    }
    let turns = |from: &str, body: &str| {
        let base = replaced(
            INT,
            "int load() { return 1; }",
            &format!("{from} load() {{ return null; }}"),
        );
        vec![edits("A.java", &base, VOID), calls("B.java", B, &u(body))]
    };
    for (from, body) in [
        ("String", "return A.load().length();"),
        ("String", "return (A.load()).length();"),
        ("int[]", "return A.load().length;"),
        ("int[]", "return A.load()[0];"),
        ("Object", "return A.load() instanceof String ? 1 : 2;"),
        ("Boolean", "if (A.load()) { return 1; } return 2;"),
        ("Boolean", "while (A.load()) { } return 2;"),
        ("Boolean", "do { } while (A.load()); return 2;"),
        ("Boolean", "for (; A.load(); ) { } return 2;"),
        ("Boolean", "return !A.load() ? 1 : 2;"),
        ("java.util.Optional<String>", "return A.load().get().length();"),
    ] {
        assert_found(body, &turns(from, body), &[("B.java", Void)]);
    }
}

#[test]
fn every_way_to_call_it_is_reported() {
    let instance = |b: &str| {
        let [base, changes] = [INT, VOID].map(|a| replaced(a, "static ", ""));
        vec![edits("A.java", &base, &changes), calls("B.java", B, b)]
    };
    for (name, b) in [
        ("parameter", members("    int u(A k) { return k.load(); }")),
        ("local", u("A k = new A(); return k.load();")),
        ("for", members("    int u(A[] ks) { for (A k : ks) { return k.load(); } return 1; }")),
        ("field", members("    A k = new A();\n    int u() { return k.load(); }")),
        ("this.k", members("    A k = new A();\n    int u() { return this.k.load(); }")),
        ("new", u("return new A().load();")),
        ("constructor", members("    B(A k) { int x = k.load(); }")),
        ("nested", members("    static class C {\n        int u(A k) { return k.load(); }\n    }")),
    ] {
        assert_found(name, &instance(&b), &[("B.java", Void)]);
    }
    let last = |text: &str, member: &str| {
        let body = text.strip_suffix("}\n").unwrap();
        format!("{body}    static int y;\n    static int z;\n{member}}}\n")
    };
    let member = "    int u() { return load() + 1; }\n";
    let bare = File {
        path: "A.java",
        base: last(INT, ""),
        changes: last(VOID, ""),
        calls: last(INT, member),
    };
    assert_found("bare", &[bare], &[("A.java", Void)]);
    let interface = [
        edits(
            "A.java",
            "interface A {\n    int load(int x);\n}\n",
            "interface A {\n    void load(int x);\n}\n",
        ),
        calls("B.java", B, &members("    int u(A k) { return k.load(1); }")),
    ];
    assert_found("interface", &interface, &[("B.java", Void)]);
    let packaged = |text: &str| format!("package p;\n\npublic {text}");
    let [base, changes] = [INT, VOID].map(|a| packaged(&replaced(a, "static", "public static")));
    let imported = format!("package q;\n\nimport p.A;\n\n{}", u("return A.load();"));
    let files = [
        edits("src/main/java/p/A.java", &base, &changes),
        calls("src/test/java/q/B.java", "", &imported),
    ];
    assert_found("import", &files, &[("src/test/java/q/B.java", Void)]);
}

#[test]
fn a_method_an_optional_lacks_is_reported() {
    for (name, body, method) in [
        ("plain", LENGTH, "length"),
        ("parentheses", "return (A.load()).length();", "length"),
        ("chain", "return A.load().trim().length();", "trim"),
        ("statement", "A.load().trim(); return 1;", "trim"),
        ("two", "return A.load().trim().length() + A.load().length();", "length"),
    ] {
        assert_found(name, &optional(&u(body)), &[("B.java", Lacks(method))]);
    }
    let returns = |from: &str, to: &str| {
        let base = format!("class A {{\n    static {from} load() {{ return null; }}\n}}\n");
        let changes = replaced(&base, from, to);
        vec![edits("A.java", &base, &changes), calls("B.java", B, &u(LENGTH))]
    };
    let qualified = returns("String", "java.util.Optional<String>");
    assert_found("qualified", &qualified, &[("B.java", Lacks("length"))]);
    let raw = returns("String", "java.util.Optional");
    assert_found("raw", &raw, &[("B.java", Lacks("length"))]);
}

/// Two callers in one file give one finding, two files two.
#[test]
fn each_file_is_reported_once() {
    let two = members("    int u() { return A.load(); }\n    int v() { return A.load(); }");
    let files = and(
        void(&two),
        calls("C.java", "", &replaced(&u("return A.load();"), "B", "C")),
    );
    assert_found("two", &files, &[("B.java", Void), ("C.java", Void)]);
}

#[test]
fn a_statement_turned_into_a_value_is_reported() {
    let before = u("A.load();\n        int y = 1;\n        return y;");
    let after = replaced(&before, "        A.load();", "        int x = A.load();");
    let files = [edits("A.java", INT, VOID), calls("B.java", &before, &after)];
    assert_found("void", &files, &[("B.java", Void)]);
    let after = replaced(&before, "        A.load();", "        A.load().trim();");
    let files = [edits("A.java", STR, OPT), calls("B.java", &before, &after)];
    assert_found("Optional", &files, &[("B.java", Lacks("trim"))]);
}

#[test]
fn one_file_without_a_path_is_reported() {
    let c = "\nclass C {\n    int c;\n}\n";
    let b = replaced(c, "int c;", "int c;\n    int u() { return A.load(); }");
    let [base, changes, calls] = [(INT, c), (VOID, c), (INT, &b)].map(|(a, b)| format!("{a}{b}"));
    let merged = format!("{VOID}{b}");
    let got = check(java(), &base, &changes, &calls, &merged);
    assert_eq!(got, [finding(None, MergeSide::Ours, Void)]);
    let got = check(java(), &base, &calls, &changes, &merged);
    assert_eq!(got, [finding(None, MergeSide::Theirs, Void)]);
}

#[test]
fn an_overload_is_not_reported() {
    let b = u("return A.load(1);");
    let over = |text: &str| {
        let more = "    static int load(int x) { return x; }\n    static int y;\n    static int z;\n";
        replaced(text, "class A {\n", &format!("class A {{\n{more}"))
    };
    let gap = |text: &str| {
        let more = "    static int y;\n    static int z;\n";
        replaced(text, "class A {\n", &format!("class A {{\n{more}"))
    };
    let a = |base: &str, changes: &str, calls: &str| File {
        path: "A.java",
        base: base.into(),
        changes: changes.into(),
        calls: calls.into(),
    };
    // The changed method then counts as edited on both sides, which is no error.
    let files = [
        a(&gap(INT), &gap(VOID), &over(INT)),
        calls("B.java", B, &b),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("overload", f)).collect();
    for side in SIDES {
        let got = findings(&files, &merged, side, None);
        assert!(
            got.iter().all(|f| f.kind == FindingKind::BothEdited),
            "{got:?}"
        );
    }
    let with_arg = |text: &str| replaced(text, "load()", "load(int x)");
    let child = |text: &str| replaced(&with_arg(text), "class A", "class A extends P");
    let parent = "class P {\n    static int load(long x) { return 1; }\n}\n";
    let long = u("return A.load(1L);");
    no_finding(vec![
        (
            "in base",
            vec![a(&over(INT), &over(VOID), &over(INT)), calls("B.java", B, &b)],
        ),
        (
            "added by the side that changes the type",
            vec![a(INT, &over(VOID), INT), calls("B.java", B, &u("return A.load();"))],
        ),
        (
            "inherited",
            vec![
                edits("A.java", &child(INT), &child(VOID)),
                same("P.java", parent),
                calls("B.java", B, &long),
            ],
        ),
        (
            "inherited from a class not seen",
            vec![edits("A.java", &child(INT), &child(VOID)), calls("B.java", B, &long)],
        ),
    ]);
}

#[test]
fn a_call_whose_result_is_not_used_is_not_reported() {
    for body in [
        "A.load(); return 1;",
        "for (A.load(); ; A.load()) { return 1; }",
        "if (1 > 0) A.load(); else A.load(); return 1;",
        "while (1 > 0) A.load(); return 1;",
        "switch (1) { case 1 -> A.load(); default -> A.load(); } return 1;",
        "Runnable r = () -> A.load(); return 1;",
        "Runnable r = () -> { A.load(); }; return 1;",
        "Runnable r = A::load; return 1;",
        // Broken, but calls in a lambda are not followed.
        "java.util.function.IntSupplier r = () -> A.load() + 1; return 1;",
    ] {
        assert_found(body, &void(&u(body)), &[]);
        assert_found(body, &optional(&u(body)), &[]);
    }
}

#[test]
fn what_an_optional_has_is_not_reported() {
    for body in [
        "return A.load().hashCode();",
        "A.load().toString(); return 1;",
        "A.load().getClass(); return 1;",
        "return A.load().equals(\"\") ? 1 : 2;",
        "A.load().map(x -> x); return 1;",
        "return A.load().isEmpty() ? 1 : 2;",
        "Object x = A.load(); return 1;",
        "return String.valueOf(A.load()).length();",
        "return (\"\" + A.load()).length();",
    ] {
        assert_found(body, &optional(&u(body)), &[]);
    }
}

/// `Optional` may not be `java.util.Optional`.
#[test]
fn another_optional_is_not_reported() {
    let turned = |base: &str, changes: &str| {
        vec![edits("A.java", base, changes), calls("B.java", B, &u(LENGTH))]
    };
    let import = |name: &str| {
        let import = format!("import {name};");
        [STR, OPT].map(|a| {
            replaced(a, "import java.util.*;", &import).replace("Optional.empty()", "null")
        })
    };
    let [guava, guava_changes] = import("com.google.common.base.Optional");
    let [glob, glob_changes] = import("com.google.common.base.*");
    let [none, none_changes] = import("java.util.List");
    let own = "class Optional<T> {\n    int length() { return 1; }\n}\n";
    let nest = |a: &str| {
        let nested = "class A {\n    static class Optional<T> { int length() { return 1; } }\n";
        replaced(a, "class A {
", nested).replace("Optional.empty()", "null")
    };
    let param = |a: &str| {
        let a = replaced(a, "class A", "class A<Optional extends CharSequence>");
        replaced(&a, "static ", "")
    };
    let generic = members("    int u(A<String> k) { return k.load().length(); }");
    let param_changes = param(&OPT.replace("Optional<String>", "Optional").replace("Optional.empty()", "null"));
    let extends = |a: &str| replaced(a, "class A", "class A extends P");
    no_finding(vec![
        ("Guava", turned(&guava, &guava_changes)),
        ("Guava, import of all", turned(&glob, &glob_changes)),
        ("no import", turned(&none, &none_changes)),
        ("same package", and(optional(&u(LENGTH)), same("Optional.java", own))),
        ("same package, other file name", and(optional(&u(LENGTH)), same("O.java", own))),
        ("nested", turned(&nest(STR), &nest(OPT))),
        (
            "type parameter",
            vec![edits("A.java", &param(STR), &param_changes), calls("B.java", B, &generic)],
        ),
        ("maybe inherited", turned(&extends(STR), &extends(OPT))),
        ("OptionalInt", turned(STR, &OPT.replace("Optional<String>", "OptionalInt").replace("Optional.", "OptionalInt."))),
        ("array", turned(STR, &OPT.replace("Optional<String>", "Optional<String>[]").replace("Optional.empty()", "null"))),
        ("list", turned(STR, &OPT.replace("Optional<String>", "List<Optional<String>>").replace("Optional.empty()", "null"))),
    ]);
}

/// The files of the repository beyond the merge; `None` if not known.
struct Repo(Option<Vec<String>>);

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let named = |p: &&String| names.iter().any(|n| p.rsplit('/').next() == Some(n));
        Some(self.0.as_ref()?.iter().filter(named).cloned().collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        paths.iter().map(|_| None).collect()
    }
}

/// With `import java.util.*`, an `Optional` of the package would win.
#[test]
fn an_optional_elsewhere_in_the_repository_is_not_reported() {
    let some = Repo(Some(vec!["Optional.java".into()]));
    let none = Repo(Some(vec!["OtherOptional.java".into()]));
    let unknown = Repo(None);
    let glob = optional(&u(LENGTH));
    let lacks: &[(&str, Want)] = &[("B.java", Lacks("length"))];
    assert_found_in("listed", &glob, Some(&some), &[]);
    assert_found_in("not known", &glob, Some(&unknown), &[]);
    assert_found_in("none", &glob, Some(&none), lacks);
    let [base, changes] =
        [STR, OPT].map(|a| replaced(a, "java.util.*", "java.util.Optional"));
    let import = [edits("A.java", &base, &changes), calls("B.java", B, &u(LENGTH))];
    assert_found_in("import", &import, Some(&some), lacks);
    let qualified = OPT.replace("Optional<", "java.util.Optional<");
    let qualified = [edits("A.java", STR, &qualified), calls("B.java", B, &u(LENGTH))];
    assert_found_in("qualified", &qualified, Some(&some), lacks);
    let value = void(&u("return A.load();"));
    assert_found_in("void", &value, Some(&unknown), &[("B.java", Void)]);
}

#[test]
fn an_unclear_receiver_is_not_reported() {
    let b = |text: &str| void(&members(text));
    let instance = |b: &str| {
        let [base, changes] = [INT, VOID].map(|a| replaced(a, "static ", ""));
        vec![edits("A.java", &base, &changes), calls("B.java", B, b)]
    };
    let c = "class C {\n    int load() { return 1; }\n}\n";
    no_finding(vec![
        ("a local named A", and(b("    int u() { C A = new C(); return A.load(); }"), same("C.java", c))),
        ("a parameter named A", and(b("    int u(C A) { return A.load(); }"), same("C.java", c))),
        ("a field named A", and(b("    C A = new C();\n    int u() { return A.load(); }"), same("C.java", c))),
        ("a field initializer", b("    int x = A.load();")),
        ("var", instance(&u("var k = new A(); return k.load();"))),
        ("an anonymous subclass", instance(&u("return new A() { }.load();"))),
        ("another method", b("    int load() { return 1; }\n    int u() { return load(); }")),
        ("other arguments", b("    int u() { return A.load(1); }")),
        ("a nested A", b("    static class A { static int load() { return 1; } }\n    int u() { return A.load(); }")),
        ("a caller with a parent not seen", void(&replaced(&u("return A.load();"), "B", "B extends P"))),
    ]);
    let imported = format!("import q.A;\n{}", u("return A.load();"));
    no_finding(vec![("another A imported", void(&imported))]);
}

#[test]
fn an_extension_method_is_not_reported() {
    let b = u(LENGTH);
    let lombok = format!("import lombok.experimental.ExtensionMethod;\n@ExtensionMethod(C.class)\n{b}");
    no_finding(vec![("Lombok", optional(&lombok))]);
}

#[test]
fn a_syntax_error_is_not_reported() {
    let good = void(&u("return A.load();"));
    assert_found("no error", &good, &[("B.java", Void)]);
    let broken = |text: &str| format!("{text}class X {{\n    int x = ;\n}}\n");
    let caller = void(&broken(&good[1].calls));
    let mut callee = good.clone();
    callee[0] = edits("A.java", &broken(INT), &broken(VOID));
    // It may declare the `A` that is called.
    let other = and(good, same("C.java", &broken("class A {}\n")));
    for (name, files) in [("caller", caller), ("callee", callee), ("other", other)] {
        let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
        for side in SIDES {
            assert_eq!(findings(&files, &merged, side, None), [], "{name}");
        }
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let b = u("return A.load();");
    let on_changer = "class C {\n    int c() { return A.load(); }\n}\n";
    let both = |path: &'static str, base: &str, text: &str| File {
        path,
        base: base.into(),
        changes: text.into(),
        calls: text.into(),
    };
    no_finding(vec![
        ("the type alone", vec![edits("A.java", INT, VOID)]),
        ("the call alone", vec![same("A.java", INT), calls("B.java", B, &b)]),
        ("one side did both", vec![edits("A.java", INT, VOID), edits("B.java", B, &b)]),
        (
            "one side did both, the other something else",
            vec![
                edits("A.java", INT, VOID),
                edits("B.java", B, &b),
                calls("C.java", "", "class C {\n    void load() { }\n}\n"),
            ],
        ),
        ("both added the call", vec![edits("A.java", INT, VOID), both("B.java", B, &b)]),
        (
            "the call was there",
            vec![edits("A.java", INT, VOID), same("B.java", &b), calls("C.java", "", "class C {\n    // load\n}\n")],
        ),
        (
            "the side that changed the type has such a call",
            and(void(&b), edits("C.java", "", on_changer)),
        ),
        ("both changed the type", vec![both("A.java", INT, VOID), calls("B.java", B, &b)]),
        ("void in base", vec![edits("A.java", VOID, &replaced(VOID, "{}", "{ }")), calls("B.java", B, &b)]),
        (
            "Optional in base",
            vec![edits("A.java", OPT, &OPT.replace("<String>", "<Object>")), calls("B.java", B, &u(LENGTH))],
        ),
        (
            "void in base, now Optional",
            vec![
                edits("A.java", VOID, "class A {\n    static java.util.Optional<A> load() { return null; }\n}\n"),
                calls("B.java", B, &u(LENGTH)),
            ],
        ),
    ]);
}

/// The merge kept the old type, or dropped the call.
#[test]
fn a_resolved_merge_is_not_reported() {
    let files = void(&u("return A.load();"));
    for merged in [[INT.to_string(), files[1].calls.clone()], [VOID.to_string(), B.to_string()]] {
        for side in SIDES {
            assert_eq!(findings(&files, &merged, side, None), []);
        }
    }
}
