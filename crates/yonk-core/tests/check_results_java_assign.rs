//! `int n = A.load();` one side adds in Java, and `load` the other side makes
//! return an `Optional` (bead yonk-1lp83.342).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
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

const B: &str = "class B {}\n";
const USE: &str = "int n = A.load(); return n;";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

fn file(path: &'static str, base: &str, changes: &str, calls: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: changes.into(),
        calls: calls.into(),
    }
}

/// A file only the side that changes the type changes.
fn edits(path: &'static str, base: &str, changes: &str) -> File {
    file(path, base, changes, base)
}

/// A file only the side that adds the call changes.
fn calls(path: &'static str, base: &str, calls: &str) -> File {
    file(path, base, base, calls)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn and(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// `A` whose static method `load` returns `ty`.
fn a(ty: &str) -> String {
    format!("import java.util.*;\nclass A {{\n    static {ty} load() {{ return null; }}\n}}\n")
}

/// `class` with these members.
fn class(name: &str, members: &str) -> String {
    format!("class {name} {{\n    {members}\n}}\n")
}

/// `B` with the method `u` with this body.
fn u(body: &str) -> String {
    class("B", &format!("int u() {{\n        {body}\n    }}"))
}

/// `load` turns from `old` to `Optional<Integer>`, and `B.java` becomes `b`.
fn turned(old: &str, b: &str) -> Vec<File> {
    vec![
        edits("A.java", &a(old), &a("Optional<Integer>")),
        calls("B.java", B, b),
    ]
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
            let (ours, theirs) = match changer {
                MergeSide::Ours => (&f.changes, &f.calls),
                MergeSide::Theirs => (&f.calls, &f.changes),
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

/// Check git's merged text in both side orders: exactly one finding in
/// `B.java` that ends in `want`, or none at all.
fn assert_found_in(name: &str, files: &[File], repo: Option<&dyn RepoFiles>, want: Option<&str>) {
    let java = Language::from_path(Path::new("X.java")).unwrap();
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.changes, &f.calls, m] {
            let parsed = parse_entities(java, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want: Vec<Finding> = want
            .iter()
            .map(|want| Finding {
                path: Some("B.java".into()),
                kind: FindingKind::BrokenReference,
                symbol: "load".into(),
                side: Some(side),
                message: want.replace("{s}", s).replace("{o}", o),
            })
            .collect();
        let got = findings(files, &merged, side, repo);
        assert_eq!(got, want, "{name} ({side:?} changed the type)");
    }
}

/// The message about a local of type `ty`.
fn local(ty: &str) -> String {
    format!(
        "{{s}} made `A.load` return an `Optional`, but {{o}} added a variable of type `{ty}` set \
         to its result"
    )
}

fn assert_local(name: &str, files: &[File], ty: &str) {
    assert_found_in(name, files, None, Some(&local(ty)));
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found_in(name, &files, None, None);
    }
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported_once() {
    let a = "class A {\n    static int load() {\n        return 1;\n    }\n}\n";
    let a_changed = "import java.util.Optional;\n\nclass A {\n    static Optional<Integer> load() {\n        return Optional.of(1);\n    }\n}\n";
    let b = "class B {\n    int z() {\n        return 0;\n    }\n}\n";
    let b_changed = "class B {\n    int z() {\n        return 0;\n    }\n\n    int g() {\n        int n = A.load();\n        return n;\n    }\n}\n";
    let files = [
        edits("A.java", a, a_changed),
        calls("B.java", b, b_changed),
    ];
    let merged = [a_changed.to_string(), b_changed.to_string()];
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours made `A.load` return an `Optional`, but theirs added a variable of type `int` set to its result",
        ),
        (
            MergeSide::Theirs,
            "theirs made `A.load` return an `Optional`, but ours added a variable of type `int` set to its result",
        ),
    ] {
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

#[test]
fn a_local_of_the_old_type_is_reported() {
    for (ty, body) in [
        ("int", "final int n = A.load(); return n;"),
        ("int", "int n = (A.load()); return n;"),
        ("int", "int a = 1, n = A.load(); return n;"),
        ("int", "for (int i = A.load(); i < 3; i++) { } return 1;"),
        ("int", "int n = A.load(); int m = A.load(); return n + m;"),
        ("double", "double n = A.load(); return 1;"),
        ("boolean", "boolean n = A.load(); return 1;"),
        ("int[]", "int[] n = A.load(); return 1;"),
        ("Object[]", "Object[] n = A.load(); return 1;"),
        ("String", "String s = A.load(); return 1;"),
        ("java.io.File", "java.io.File s = A.load(); return 1;"),
    ] {
        assert_local(body, &turned(ty, &u(body)), ty);
    }
    let list = format!(
        "import java.util.List;\n{}",
        u("List<String> l = A.load(); return 1;")
    );
    assert_local("list", &turned("List<String>", &list), "List<String>");
}

#[test]
fn an_instance_call_is_reported() {
    let [base, changes] = ["int", "Optional<Integer>"].map(|t| replaced(&a(t), "static ", ""));
    let b = class("B", "int u(A k) { int n = k.load(); return n; }");
    let files = [edits("A.java", &base, &changes), calls("B.java", B, &b)];
    assert_local("k.load()", &files, "int");
}

#[test]
fn a_statement_turned_into_a_local_is_reported() {
    let before = u("A.load();\n        return 1;");
    let after = replaced(&before, "A.load();", "int n = A.load();");
    let files = [
        edits("A.java", &a("int"), &a("Optional<Integer>")),
        calls("B.java", &before, &after),
    ];
    assert_local("statement", &files, "int");
}

/// Of two kinds of use in one caller, the method is named as before.
#[test]
fn a_method_the_optional_lacks_comes_first() {
    let b = u("String s = A.load(); return A.load().length();");
    let want = "{s} made `A.load` return an `Optional`, but {o} added a call of `length` on its \
                result, which `Optional` does not have";
    assert_found_in("both", &turned("String", &b), None, Some(want));
}

/// Such a use on the side that changed the type is not broken.
#[test]
fn a_use_already_adapted_does_not_hide_another() {
    for local in ["Optional<Integer>", "java.util.Optional<Integer>", "var", "Object"] {
        let c = |body: &str| format!("import java.util.*;\n{}", class("C", body));
        let adapted = c(&format!("void c() {{ {local} n = A.load(); }}"));
        let files = and(turned("int", &u(USE)), edits("C.java", &c(""), &adapted));
        assert_local(local, &files, "int");
    }
}

#[test]
fn a_type_the_new_result_fits_is_not_reported() {
    for (old, ty) in [
        ("int", "var"),
        ("int", "Object"),
        ("int", "java.lang.Object"),
        ("Object", "Object"),
        ("java.lang.Object", "java.lang.Object"),
    ] {
        let b = u(&format!("{ty} n = A.load(); return 1;"));
        assert_found_in(ty, &turned(old, &b), None, None);
    }
}

#[test]
fn an_unclear_type_or_use_is_not_reported() {
    let after = |ty: &str| replaced(&a(ty), "load()", "load()[]");
    let array = |changes: &str| {
        vec![
            edits("A.java", &after("int"), changes),
            calls("B.java", B, &u(USE)),
        ]
    };
    let guava = |ty: &str| {
        replaced(
            &a(ty),
            "java.util.*",
            "com.google.common.base.Optional",
        )
    };
    let lombok = format!(
        "import lombok.experimental.ExtensionMethod;\n@ExtensionMethod(C.class)\n{}",
        u(USE)
    );
    no_finding(vec![
        // Broken, but only the old type itself is looked for.
        ("another type", turned("int", &u("long n = A.load(); return 1;"))),
        ("n[]", turned("int", &u("int n[] = A.load(); return 1;"))),
        ("load()[]", array(&a("Optional<Integer>"))),
        ("ternary", turned("int", &u("int n = 1 > 0 ? A.load() : 2; return n;"))),
        ("cast", turned("int", &u("int n = (int) A.load(); return n;"))),
        ("field", turned("int", &class("B", "int n = A.load();"))),
        (
            "lambda",
            turned("int", &u("Runnable r = () -> { int n = A.load(); }; return 1;")),
        ),
        (
            "Guava",
            vec![
                edits("A.java", &guava("int"), &guava("Optional<Integer>")),
                calls("B.java", B, &u(USE)),
            ],
        ),
        ("Lombok", turned("int", &lombok)),
    ]);
}

/// A repository with this file beyond the merge.
struct Repo(&'static str);

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let named = names.iter().any(|n| n == self.0);
        Some(named.then(|| self.0.to_string()).into_iter().collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        paths.iter().map(|_| None).collect()
    }
}

/// With `import java.util.*`, an `Optional` of the package would win.
#[test]
fn an_optional_of_the_repository_is_not_reported() {
    let files = turned("int", &u(USE));
    assert_found_in("own", &files, Some(&Repo("Optional.java")), None);
    let other = Repo("Other.java");
    assert_found_in("none", &files, Some(&other), Some(&local("int")));
}

#[test]
fn an_overload_is_not_reported() {
    let over = |ty: &str| {
        let more = "class A {\n    static int load(int x) { return x; }\n    static int y;\n";
        replaced(&a(ty), "class A {\n", more)
    };
    let with = |base: &str| {
        vec![
            edits("A.java", base, &over("Optional<Integer>")),
            calls("B.java", B, &u(USE)),
        ]
    };
    no_finding(vec![
        ("in base", with(&over("int"))),
        ("added with the type", with(&a("int"))),
    ]);
}

#[test]
fn another_a_is_not_reported() {
    let c = same("C.java", &class("C", "int load() { return 1; }"));
    let b = |members: &str| turned("int", &class("B", members));
    let nested = "static class A { static int load() { return 1; } }";
    no_finding(vec![
        ("nested", b(&format!("{nested}\n    int u() {{ {USE} }}"))),
        ("imported", turned("int", &format!("import q.A;\n{}", u(USE)))),
        (
            "a local",
            and(b(&format!("int u() {{ C A = new C(); {USE} }}")), c.clone()),
        ),
        ("a parameter", and(b(&format!("int u(C A) {{ {USE} }}")), c)),
    ]);
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let [int, opt] = ["int", "Optional<Integer>"].map(a);
    let b = u(USE);
    let c = class("C", &format!("int c() {{ {USE} }}"));
    let ty = || edits("A.java", &int, &opt);
    no_finding(vec![
        (
            "the side that changed the type has such a use",
            and(turned("int", &b), edits("C.java", "", &c)),
        ),
        ("both added the use", vec![ty(), file("B.java", B, &b, &b)]),
        ("one side did both", vec![ty(), edits("B.java", B, &b)]),
        ("the type alone", vec![ty()]),
        ("the use alone", vec![same("A.java", &int), calls("B.java", B, &b)]),
        (
            "the use was there",
            vec![
                ty(),
                same("B.java", &b),
                calls("C.java", "", "class C {\n    // load\n}\n"),
            ],
        ),
    ]);
}

/// The merge kept the old type, or dropped the call.
#[test]
fn a_resolved_merge_is_not_reported() {
    let files = turned("int", &u(USE));
    for merged in [
        [a("int"), files[1].calls.clone()],
        [a("Optional<Integer>"), B.to_string()],
    ] {
        for side in SIDES {
            assert_eq!(findings(&files, &merged, side, None), []);
        }
    }
}

#[test]
fn a_local_set_to_void_is_reported_as_before() {
    let files = [
        edits("A.java", &a("int"), &replaced(&a("void"), "return null; ", "")),
        calls("B.java", B, &u(USE)),
    ];
    let want = "{s} made `A.load` return `void`, but {o} added a call that uses its result";
    assert_found_in("void", &files, None, Some(want));
}
