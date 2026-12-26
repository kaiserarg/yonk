//! `new K(1)` in the value of a Java field, or in an argument of another call,
//! after the other side changed the type of the constructor's parameter (bead
//! yonk-1lp83.360). See `check_param_types_java.rs` for the other calls.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

/// `class K` with only this constructor.
fn k(params: &str) -> String {
    format!("class K {{\n  K({params}) {{\n  }}\n}}\n")
}

/// `K(old)` becomes `K(now)`.
fn changed(old: &str, now: &str) -> File {
    file("K.java", &k(old), &k(now), &k(old))
}

/// `class U` with these members.
fn u(members: &str) -> String {
    format!("class U {{\n  {members}\n}}\n")
}

/// `K(old)` becomes `K(now)`, and `members` are in a new class.
fn case(old: &str, now: &str, members: &str) -> Vec<File> {
    vec![changed(old, now), new("U.java", &u(members))]
}

/// `K(int)` becomes `K(String)`, and `U.java` is new.
fn to_string(text: &str) -> Vec<File> {
    vec![changed("int n", "String n"), new("U.java", text)]
}

/// A class that takes a `K`, in its constructor and in `g`.
const V: &str = "class V {\n  V(K k) {\n  }\n\n  static Object g(K k) {\n    return k;\n  }\n}\n";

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

/// The finding in `path` for the constructor of `K`, from `int` to `String`.
fn finding(path: &str, side: MergeSide) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::ArityMismatch,
        symbol: "K".into(),
        side: Some(side),
        message: format!(
            "{s} changed parameter 1 of the constructor of `K` from `int` to `String`, but {o} \
             added a call that passes an `int` literal"
        ),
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

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(files, side), [finding(path, side)], "{name} ({side:?})");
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

/// The bead's case, as written there.
#[test]
fn the_new_field_is_reported_once() {
    let k = "package p;\n\npublic class K {\n    public K(int n) {}\n}\n";
    let files = [
        file("p/K.java", k, &k.replace("int", "String"), k),
        file(
            "p/U.java",
            "package p;\n\nclass U {}\n",
            "package p;\n\nclass U {}\n",
            "package p;\n\nclass U { K k = new K(1); }\n",
        ),
    ];
    assert_found("java-new-param-type", &files, "p/U.java");
}

#[test]
fn every_place_in_a_field_value() {
    for members in [
        "static final K k = new K(1);",
        "K a = null, b = new K(1);",
        "Object o = V.g(new K(1));",
        "V v = new V(new K(1));",
        "K[] ks = { new K(1) };",
        "java.util.function.Supplier<K> s = () -> new K(1);",
        "java.util.function.Supplier<K> s = () -> {\n    int a = 1;\n    K b = new K(1);\n    return b;\n  };",
        "static class W {\n    K k = new K(1);\n  }",
        // More than one is reported once.
        "K a = new K(1);\n  K b = new K(2);",
    ] {
        let files = [to_string(&u(members)), vec![same("V.java", V)]].concat();
        assert_found(members, &files, "U.java");
    }
    let constant = to_string("interface U {\n  K k = new K(1);\n}\n");
    assert_found("a constant of an interface", &constant, "U.java");
}

/// In `K` itself, where a private constructor is visible.
#[test]
fn a_field_of_the_class_itself() {
    let text = |ty: &str, more: &str| {
        format!("class K {{\n  private K({ty} n) {{\n  }}\n\n  int a;\n  int b;\n{more}}}\n")
    };
    let own = file(
        "K.java",
        &text("int", ""),
        &text("String", ""),
        &text("int", "\n  static final K ONE = new K(1);\n"),
    );
    assert_found("a private constructor", &[own], "K.java");
}

#[test]
fn a_field_beside_a_method_of_the_same_name() {
    let method = "K k() {\n    return null;\n  }";
    let files = [
        changed("int n", "String n"),
        file(
            "U.java",
            &u(method),
            &u(method),
            &u(&format!("{method}\n\n  K k = new K(1);")),
        ),
    ];
    assert_found("a method k", &files, "U.java");
}

#[test]
fn an_argument_of_another_call_in_a_method() {
    for body in ["V.g(new K(1));\n    return null;", "return new V(new K(1));"] {
        let members = format!("Object u() {{\n    {body}\n  }}");
        let files = [to_string(&u(&members)), vec![same("V.java", V)]].concat();
        assert_found(body, &files, "U.java");
    }
}

/// One row or more for each "Do not flag" item of the bead.
#[test]
fn right_fields_are_silent() {
    const FIELD: &str = "K k = new K(1);";
    let field = || new("U.java", &u(FIELD));
    let with = |annotation: &str, more: &str| {
        let text = |ty: &str| {
            format!("{annotation}class K {{\n  K({ty} n) {{\n  }}\n{more}}}\n")
        };
        file("K.java", &text("int"), &text("String"), &text("int"))
    };
    let second = "\n  K(long n) {\n  }\n";
    let adds = {
        let text = |ty: &str, more: &str| {
            format!("class K {{\n  K({ty} n) {{\n  }}\n\n  int a;\n  int b;\n{more}}}\n")
        };
        file(
            "K.java",
            &text("int", ""),
            &text("String", ""),
            &text("int", second),
        )
    };
    let to_string = || changed("int n", "String n");
    no_finding(vec![
        ("two constructors", vec![with("", second), field()]),
        (
            "a constructor the calling side adds",
            vec![adds, field()],
        ),
        ("from varargs", case("int... n", "String n", FIELD)),
        ("to varargs", case("int n", "String... n", FIELD)),
        ("@lombok.Data", vec![with("@lombok.Data\n", ""), field()]),
        (
            "@AllArgsConstructor",
            vec![with("@AllArgsConstructor\n", ""), field()],
        ),
        ("int to long", case("int n", "long n", FIELD)),
        ("int to Integer", case("int n", "Integer n", FIELD)),
        ("int to Object", case("int n", "Object n", FIELD)),
        (
            "null for String",
            case("Object n", "String n", "K k = new K(null);"),
        ),
        (
            "the field is in base",
            vec![to_string(), same("U.java", &u(FIELD))],
        ),
        (
            "the changing side has a wrong field too",
            vec![
                to_string(),
                field(),
                file("V.java", "", "class V {\n  K k = new K(1);\n}\n", ""),
            ],
        ),
        (
            "the old type refused it",
            case("boolean n", "String n", FIELD),
        ),
        (
            "both edits on one side",
            vec![to_string(), file("U.java", "", &u(FIELD), "")],
        ),
    ]);
}

#[test]
fn unclear_fields_are_silent() {
    let members = |members: &str| to_string(&u(members));
    let with = |files: Vec<File>, more: File| [files, vec![more]].concat();
    let is_abstract = {
        let text = |ty: &str| format!("abstract {}", k(&format!("{ty} n")));
        file("K.java", &text("int"), &text("String"), &text("int"))
    };
    let method = {
        let text = |ty: &str| format!("class K {{\n  static int f({ty} n) {{\n    return 0;\n  }}\n}}\n");
        file("K.java", &text("int"), &text("String"), &text("int"))
    };
    no_finding(vec![
        (
            "an unseen supertype",
            to_string("class U extends V {\n  K k = new K(1);\n}\n"),
        ),
        (
            "an own class String",
            with(
                members("K k = new K(1);"),
                same("String.java", "class String {\n}\n"),
            ),
        ),
        (
            "an abstract class",
            vec![is_abstract, new("U.java", &u("K k = new K(1);"))],
        ),
        ("a class body", members("K k = new K(1) {\n  };")),
        (
            "a variable argument",
            members("static int n = 1;\n  K k = new K(n);"),
        ),
        (
            "a field of an anonymous class",
            members("Object o = new Object() {\n    K k = new K(1);\n  };"),
        ),
        (
            "a method call",
            vec![method, new("U.java", &u("int a = K.f(1);"))],
        ),
        (
            "an initializer block",
            members("K k;\n\n  {\n    k = new K(1);\n  }"),
        ),
        (
            "a static initializer block",
            members("static K k;\n\n  static {\n    k = new K(1);\n  }"),
        ),
    ]);
}
