//! A Java parameter whose type one side changes, and a call with a literal of
//! the old type the other side adds (bead yonk-1lp83.255).
use std::path::Path;
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// parameter, on the side that adds the call, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changing: String,
    calling: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, changing: &str, calling: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(changing, calling);
    assert_eq!(merged, merge(calling, changing), "{path}");
    File {
        path,
        base: base.into(),
        changing: changing.into(),
        calling: calling.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file the calling side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

/// The bead's files.
const K: &str = "class K {\n  static int f(int n) {\n    return n;\n  }\n}\n";
const K_NEW: &str = "class K {\n  static int f(String n) {\n    return n.length();\n  }\n}\n";
const U: &str = "class U {\n  int z() {\n    return 0;\n  }\n}\n";
const U_NEW: &str =
    "class U {\n  int z() {\n    return 0;\n  }\n\n  int f() {\n    return K.f(1);\n  }\n}\n";

/// `class K` with a member `head`, whose body is empty.
fn k(head: &str) -> String {
    format!("class K {{\n  {head} {{\n  }}\n}}\n")
}

/// `K.java`, where one side changes the header of the only member.
fn changed(old: &str, new: &str) -> File {
    file("K.java", &k(old), &k(new), &k(old))
}

/// `class U` with a method that has this body.
fn u(body: &str) -> String {
    format!("class U {{\n  void u() {{\n    {body}\n  }}\n}}\n")
}

/// `K.f(old)` becomes `K.f(new)`, and `body` is in a new class.
fn case(old: &str, now: &str, body: &str) -> Vec<File> {
    let head = |params: &str| format!("static void f({params})");
    vec![changed(&head(old), &head(now)), new("U.java", &u(body))]
}

fn versions(f: &File, side: MergeSide) -> FileVersions<'_> {
    let (ours, theirs) = match side {
        MergeSide::Ours => (&f.changing, &f.calling),
        MergeSide::Theirs => (&f.calling, &f.changing),
    };
    FileVersions {
        path: f.path,
        base: &f.base,
        ours,
        theirs,
        merged: &f.merged,
    }
}

/// Every finding, of any kind, when `side` changes the parameter.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files.iter().map(|f| versions(f, side)).collect();
    check_merge(&versions)
}

/// The finding for `symbol`; `change` is what the message says of parameter
/// and types, `passes` the literal.
fn finding(
    path: Option<&str>,
    side: MergeSide,
    symbol: &str,
    change: &str,
    passes: &str,
) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: symbol.into(),
        side: Some(side),
        message: format!("{s} changed {change}, but {o} added a call that passes {passes}"),
    }
}

fn assert_parses(name: &str, files: &[File]) {
    let java = Language::from_path(Path::new("K.java")).unwrap();
    for f in files {
        for src in [&f.base, &f.changing, &f.calling, &f.merged] {
            let parsed = parse_entities(java, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `U.java`, in both side orders.
fn assert_found(name: &str, files: &[File], symbol: &str, change: &str, passes: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(Some("U.java"), side, symbol, change, passes);
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_parses(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

const INT_TO_STRING: &str = "parameter 1 of `K.f` from `int` to `String`";

/// The bead's case, as written there.
#[test]
fn the_new_call_is_reported_once() {
    let files = [file("K.java", K, K_NEW, K), file("U.java", U, U, U_NEW)];
    assert_found("bead", &files, "f", INT_TO_STRING, "an `int` literal");
}

#[test]
fn both_classes_in_one_file() {
    let join = |k: &str, u: &str| format!("{k}\n{u}");
    let f = file("K.java", &join(K, U), &join(K_NEW, U), &join(K, U_NEW));
    let java = Language::from_path(Path::new("K.java")).unwrap();
    for side in SIDES {
        let v = versions(&f, side);
        let got = check(java, v.base, v.ours, v.theirs, v.merged);
        let want = finding(None, side, "f", INT_TO_STRING, "an `int` literal");
        assert_eq!(got, [want], "{side:?}");
    }
}

#[test]
fn a_literal_the_new_type_refuses() {
    for (old, new, arg, passes) in [
        ("String", "int", "\"a\"", "a `String` literal"),
        ("String", "int", "\"\"\"\n  a\"\"\"", "a `String` literal"),
        ("String", "int", "null", "`null`"),
        ("long", "int", "1L", "a `long` literal"),
        ("long", "int", "0xFFl", "a `long` literal"),
        ("float", "long", "1f", "a `float` literal"),
        ("double", "float", "1.5", "a `double` literal"),
        ("double", "float", "1e3d", "a `double` literal"),
        ("int", "byte", "1", "an `int` literal"),
        ("int", "char", "1", "an `int` literal"),
        ("int", "boolean", "0xFF", "an `int` literal"),
        ("int", "Long", "1", "an `int` literal"),
        ("int", "Integer", "'a'", "a `char` literal"),
        ("Integer", "int", "null", "`null`"),
        ("boolean", "String", "true", "a `boolean` literal"),
        ("Object", "String", "1", "an `int` literal"),
        ("Number", "Integer", "1.0", "a `double` literal"),
        ("CharSequence", "char", "\"a\"", "a `String` literal"),
        ("int", "java.lang.String", "1", "an `int` literal"),
        ("int", "String", "-1", "an `int` literal"),
        ("int", "String", "(1)", "an `int` literal"),
        ("int", "String", "-(+1) /* one */", "an `int` literal"),
    ] {
        let name = format!("{old} to {new}: {arg}");
        let files = case(
            &format!("{old} n"),
            &format!("{new} n"),
            &format!("K.f({arg});"),
        );
        let change = format!("parameter 1 of `K.f` from `{old}` to `{new}`");
        assert_found(&name, &files, "f", &change, passes);
    }
    let second = case("int[] a, int n", "int[] a, String n", "K.f(null, 1);");
    let change = "parameter 2 of `K.f` from `int` to `String`";
    assert_found("the second", &second, "f", change, "an `int` literal");
    let both = case("int a, char b", "int a, int b", "K.f(1, 'a');");
    no_finding(vec![("a wider second", both)]);
}

#[test]
fn every_form_of_call() {
    let int = "an `int` literal";
    let method = |body: &str| {
        vec![
            changed("void f(int n)", "void f(String n)"),
            new("U.java", body),
        ]
    };
    for body in [
        "K k = new K();\n    k.f(1);",
        "for (K k : new K[0]) {\n      k.f(1);\n    }",
        "new K().f(1);",
        "Runnable r = () -> new K().f(1);",
        "try {\n      new K().f(1);\n    } finally {\n    }",
    ] {
        assert_found(body, &method(&u(body)), "f", INT_TO_STRING, int);
    }
    for (name, text) in [
        (
            "a parameter",
            "class U {\n  void u(K k) {\n    k.f(1);\n  }\n}\n",
        ),
        (
            "an own field",
            "class U {\n  void u() {\n    k.f(1);\n    this.k.f(1);\n  }\n\n  K k;\n}\n",
        ),
        (
            "a seen supertype",
            "class U extends V implements Runnable {\n  public void run() {\n    new K().f(1);\n  }\n}\n\nclass V {\n}\n",
        ),
        (
            "a nested class",
            "class U {\n  class V {\n    void u() {\n      new K().f(1);\n    }\n  }\n}\n",
        ),
    ] {
        assert_found(name, &method(text), "f", INT_TO_STRING, int);
    }

    let made = vec![
        changed("K(int n)", "K(String n)"),
        new("U.java", &u("new K(1);")),
    ];
    let change = "parameter 1 of the constructor of `K` from `int` to `String`";
    assert_found("a constructor", &made, "K", change, int);

    // In `K` itself, also when it is private.
    let own = |ty: &str, more: &str| {
        format!("class K {{\n  private void f({ty} n) {{\n  }}\n\n  int a;\n  int b;\n{more}}}\n")
    };
    let call = "\n  void g() {\n    f(1);\n  }\n";
    let bare = file(
        "U.java",
        &own("int", ""),
        &own("String", ""),
        &own("int", call),
    );
    assert_found("a bare call", &[bare], "f", INT_TO_STRING, int);

    let packaged = |k: &str| format!("package p;\n\npublic {k}");
    let public = |ty: &str| packaged(&k(&format!("public static void f({ty} n)")));
    let files = [
        file("p/K.java", &public("int"), &public("String"), &public("int")),
        new(
            "U.java",
            "import p.K;\n\nclass U {\n  void u() {\n    K.f(1);\n  }\n}\n",
        ),
    ];
    assert_found("an import", &files, "f", INT_TO_STRING, int);
}

/// One row or more for each "Do not flag" item of the bead.
#[test]
fn right_calls_are_silent() {
    let with = |old: &str, new: &str, more: &str, tail: &str| {
        let text = |ty: &str| {
            format!("class K{tail} {{\n  static void f({ty} n) {{\n  }}\n{more}}}\n")
        };
        file("K.java", &text(old), &text(new), &text(old))
    };
    let call = || new("U.java", &u("K.f(1);"));
    let overload = "\n  static void f(long n) {\n  }\n";
    let parent = "class P {\n  static void f(long n) {\n  }\n}\n";
    let interface = "interface I {\n  default void f(long n) {\n  }\n}\n";
    let adds = {
        let text = |ty: &str, more: &str| {
            format!("class K {{\n  static void f({ty} n) {{\n  }}\n\n  int a;\n  int b;\n{more}}}\n")
        };
        file(
            "K.java",
            &text("int", ""),
            &text("String", ""),
            &text("int", overload),
        )
    };
    let generic = |old: &str, new: &str| {
        let old = format!("static {old}");
        vec![changed(&old, &format!("static {new}")), call()]
    };
    no_finding(vec![
        (
            "an overload in the class",
            vec![with("int", "String", overload, ""), call()],
        ),
        (
            "an overload in a superclass",
            vec![
                with("int", "String", "", " extends P"),
                same("P.java", parent),
                call(),
            ],
        ),
        (
            "an overload in an interface",
            vec![
                with("int", "String", "", " implements I"),
                same("I.java", interface),
                new("U.java", &u("new K().f(1);")),
            ],
        ),
        ("an overload the calling side adds", vec![adds, call()]),
        ("int to long", case("int n", "long n", "K.f(1);")),
        ("char to int", case("char n", "int n", "K.f('a');")),
        ("int to double", case("int n", "double n", "K.f(1);")),
        ("int to Integer", case("int n", "Integer n", "K.f(1);")),
        ("Integer to int", case("Integer n", "int n", "K.f(1);")),
        ("int to Object", case("int n", "Object n", "K.f(1);")),
        ("int to Number", case("int n", "Number n", "K.f(1);")),
        ("to varargs", case("int n", "String... n", "K.f(1);")),
        ("from varargs", case("int... n", "String n", "K.f(1);")),
        (
            "to a type parameter",
            generic("void f(int n)", "<T> void f(T n)"),
        ),
        (
            "to a type parameter called String",
            generic("<A> void f(int n)", "<String> void f(String n)"),
        ),
        (
            "null for String",
            case("Object n", "String n", "K.f(null);"),
        ),
        (
            "null for Integer",
            case("String n", "Integer n", "K.f(null);"),
        ),
        ("null for a class", case("String n", "U n", "K.f(null);")),
    ]);
}

#[test]
fn unclear_calls_are_silent() {
    let to_string = |text: &str| {
        vec![
            changed("static void f(int n)", "static void f(String n)"),
            new("U.java", text),
        ]
    };
    let body = |body: &str| to_string(&u(body));
    let with = |files: Vec<File>, more: File| [files, vec![more]].concat();
    let imports = {
        let text = |ty: &str| format!("import q.String;\n\n{}", k(&format!("static void f({ty} n)")));
        file("K.java", &text("int"), &text("String"), &text("int"))
    };
    let private = {
        let head = |ty: &str| format!("private static void f({ty} n)");
        changed(&head("int"), &head("String"))
    };
    let packaged = {
        let text = |ty: &str| format!("package p;\n\npublic {}", k(&format!("static void f({ty} n)")));
        file("p/K.java", &text("int"), &text("String"), &text("int"))
    };
    let lombok = {
        let text = |ty: &str| format!("@lombok.Data\n{}", k(&format!("K({ty} n)")));
        file("K.java", &text("int"), &text("String"), &text("int"))
    };
    let nested = {
        let text = |ty: &str| {
            format!("class O {{\n  static class K {{\n    static void f({ty} n) {{\n    }}\n  }}\n}}\n")
        };
        file("O.java", &text("int"), &text("String"), &text("int"))
    };
    let import = "import p.K;\n\nclass U {\n  void u() {\n    K.f(1);\n  }\n}\n";
    no_finding(vec![
        (
            "an own class String",
            with(body("K.f(1);"), same("String.java", "class String {\n}\n")),
        ),
        (
            "an imported String",
            vec![imports, new("U.java", &u("K.f(1);"))],
        ),
        (
            "a variable K",
            to_string("class U {\n  void u(V K) {\n    K.f(1);\n  }\n}\n"),
        ),
        (
            "a field K",
            to_string("class U {\n  V K;\n\n  void u() {\n    K.f(1);\n  }\n}\n"),
        ),
        (
            "a static import that may be K",
            to_string(&format!("import static q.V.*;\n\n{}", u("K.f(1);"))),
        ),
        ("a variable argument", body("int n = 1;\n    K.f(n);")),
        ("a cast", body("K.f((int) 1);")),
        ("a sum", body("K.f(1 + 2);")),
        ("another number of arguments", body("K.f(1, 2);")),
        (
            "an unseen supertype",
            to_string("class U extends V {\n  void u() {\n    K.f(1);\n  }\n}\n"),
        ),
        (
            "a class body that may override",
            vec![
                changed("void f(int n)", "void f(String n)"),
                new("U.java", &u("new K() {\n    }.f(1);")),
            ],
        ),
        (
            "an instance method on the type",
            vec![
                changed("void f(int n)", "void f(String n)"),
                new("U.java", &u("K.f(1);")),
            ],
        ),
        (
            "a private method",
            vec![private, new("U.java", &u("K.f(1);"))],
        ),
        (
            "a method not public in another package",
            vec![packaged, new("U.java", import)],
        ),
        (
            "Lombok constructors",
            vec![lombok, new("U.java", &u("new K(1);"))],
        ),
        ("a nested class", vec![nested, new("U.java", &u("O.K.f(1);"))]),
        ("equals", {
            let head = |ty: &str| format!("public boolean equals({ty} n)");
            vec![
                changed(&head("int"), &head("String")),
                new("U.java", &u("new K().equals(1);")),
            ]
        }),
    ]);
}

/// A file that can't be parsed only matters when it may declare a type of the
/// call.
#[test]
fn a_type_that_an_unreadable_file_may_declare_is_silent() {
    for (class, want) in [("String", 0), ("K", 0), ("V", 1)] {
        let mut files = case("int n", "String n", "K.f(1);");
        let text = format!("class {class} {{\n  void f( {{\n}}\n");
        files.push(same("V.java", &text));
        for side in SIDES {
            let found = findings(&files, side);
            assert_eq!(found.len(), want, "{class} ({side:?}): {found:?}");
        }
    }
}

/// A class `String` beside `K` that the merge did not change.
#[test]
fn a_string_class_in_the_repository_is_silent() {
    struct Repo(&'static str);
    impl RepoFiles for Repo {
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            vec![None; paths.len()]
        }
        fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
            let has = names.iter().any(|n| n == self.0);
            Some(has.then(|| self.0.to_string()).into_iter().collect())
        }
    }
    let files = case("int n", "String n", "K.f(1);");
    for side in SIDES {
        let versions: Vec<FileVersions> = files.iter().map(|f| versions(f, side)).collect();
        for (name, want) in [("String.java", 0), ("Strings.java", 1)] {
            let found = check_merge_in(&versions, &Repo(name));
            assert_eq!(found.len(), want, "{name} ({side:?}): {found:?}");
        }
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let head = "static void f";
    let to_string = || changed(&format!("{head}(int n)"), &format!("{head}(String n)"));
    let calls = u("K.f(1);");
    let k_both = |old: &str, new: &str| {
        let (old, new) = (k(old), k(new));
        file("K.java", &old, &new, &new)
    };
    let other = u("");
    no_finding(vec![
        (
            "both edits on one side",
            vec![to_string(), file("U.java", "", &calls, "")],
        ),
        (
            "the changing side has a call too",
            vec![
                to_string(),
                new("U.java", &calls),
                file("V.java", "", &calls.replace("class U", "class V"), ""),
            ],
        ),
        (
            "the call is in base",
            vec![to_string(), same("U.java", &calls)],
        ),
        (
            "the call is in base, and the caller edited",
            vec![
                to_string(),
                file("U.java", &calls, &calls, &u("K.f(1);\n    u();")),
            ],
        ),
        (
            "the old type refused it",
            case("boolean n", "String n", "K.f(1);"),
        ),
        (
            "another argument was wrong",
            case("int a, String b", "String a, String b", "K.f(1, 2);"),
        ),
        (
            "both sides changed the type",
            vec![
                k_both("static void f(int n)", "static void f(String n)"),
                new("U.java", &calls),
            ],
        ),
        (
            "the call was removed",
            vec![to_string(), file("U.java", &calls, &calls, &other)],
        ),
    ]);
    // Reported for the count, not for the type.
    let files = case("int n", "String n, int m", "K.f(1);");
    for side in SIDES {
        for f in findings(&files, side) {
            assert!(!f.message.contains("changed parameter"), "{f:?}");
        }
    }
}
