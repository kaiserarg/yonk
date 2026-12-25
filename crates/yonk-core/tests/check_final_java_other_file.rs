//! A Java field one side makes `final` while the other adds a write to it in
//! another file, `k.n = 2` (bead yonk-1lp83.111): git merges it clean and the
//! result does not compile. Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that makes the field
/// `final` and on the side that adds the write.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    made: String,
    wrote: String,
}

fn file(path: &'static str, base: &str, made: &str, wrote: &str) -> File {
    File {
        path,
        base: base.to_string(),
        made: made.to_string(),
        wrote: wrote.to_string(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const K: &str = "package p;\n\npublic class K {\n  public int n = 1;\n}\n";
const FINAL_K: &str = "package p;\n\npublic class K {\n  public final int n = 1;\n}\n";
const U: &str = "package p;\n\nclass U {\n}\n";

/// `p/K.java`, where one side makes `n` final.
fn made() -> File {
    file("p/K.java", K, FINAL_K, K)
}

/// The bead's case with `members` added to `U`.
fn adds(members: &str) -> Vec<File> {
    let wrote = U.replace("{\n}", &format!("{{\n  {members}\n}}"));
    vec![made(), file("p/U.java", U, U, &wrote)]
}

/// The bead's case with the whole of `U` as `path`, new on one side.
fn user(path: &'static str, text: &str) -> Vec<File> {
    vec![made(), file(path, "", "", text)]
}

fn and(mut files: Vec<File>, extra: File) -> Vec<File> {
    files.push(extra);
    files
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The findings when `side` makes the field `final`. Both sides may edit one
/// file, so that review note is left out: it alone leaves `yonk check` at 0.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides = |f: &File| match side {
        MergeSide::Ours => (f.made.clone(), f.wrote.clone()),
        MergeSide::Theirs => (f.wrote.clone(), f.made.clone()),
    };
    let texts: Vec<(String, String, String)> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = sides(f);
            let m = merge_lines(&f.base, &ours, &theirs, &Labels::default());
            assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
            (ours, theirs, m.text)
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&texts)
        .map(|(f, (ours, theirs, merged))| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// Every Java text of the case parses, so a silent check has another reason.
fn assert_parses(name: &str, files: &[File]) {
    for f in files.iter().filter(|f| f.path.ends_with(".java")) {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for src in [&f.base, &f.made, &f.wrote] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding in both side orders, in `path`, quoting `write`.
fn assert_found(name: &str, files: &[File], path: &str, write: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (by, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "n".to_string(),
            side: Some(side),
            message: format!("{by} made `K.n` final, but {other} added `{write}`"),
        };
        assert_eq!(findings(name, files, side), [want], "{name} ({side:?})");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(name, files, side), [], "{name} ({side:?})");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = adds("void f(K k) {\n    k.n = 2;\n  }");
    assert_found("bead", &files, "p/U.java", "k.n = 2");
}

#[test]
fn every_write_through_a_declared_variable_is_seen() {
    for (members, write) in [
        ("void f(K k) { k.n += 2; }", "k.n += 2"),
        ("void f(K k) { k.n++; }", "k.n++"),
        ("void f(K k) { --k.n; }", "--k.n"),
        ("void f(final K k) { ++(k.n); }", "++(k.n)"),
        ("U(K k) { k.n = 2; }", "k.n = 2"),
        ("void f() { K k = new K(); k.n = 2; }", "k.n = 2"),
        ("void f(K[] ks) { for (K k : ks) { k.n = 2; } }", "k.n = 2"),
        ("void f(K k) { Runnable r = () -> k.n = 2; }", "k.n = 2"),
        ("void f() { G g = (K k) -> k.n = 2; }\n  interface G { void g(K k); }", "k.n = 2"),
        ("void f() { var k = new K(); k.n = 2; }", "k.n = 2"),
        ("K k;\n  void f() { k.n = 2; }", "k.n = 2"),
        ("K k;\n  void f() { this.k.n = 2; }", "this.k.n = 2"),
        // The parameter wins over the field.
        ("String k;\n  void f(K k) { k.n = 2; }", "k.n = 2"),
        // The class around the variable is the one around the write.
        ("static class V { void f(K k) { k.n = 2; } }", "k.n = 2"),
        // One finding for each file and field.
        ("void f(K k) { k.n = 2; k.n = 3; }", "k.n = 2"),
    ] {
        assert_found(members, &adds(members), "p/U.java", write);
    }
}

#[test]
fn every_way_to_name_the_class_for_certain_is_seen() {
    let body = "class U {\n  void f(K k) { k.n = 2; }\n}\n";
    for (path, head) in [
        ("p/U.java", "package p;"),
        ("p/U.java", "package p;\nimport q.*;"),
        ("p/U.java", "package p;\nimport p.K;"),
        ("q/U.java", "package q;\nimport p.K;"),
        ("q/r/U.java", "package q.r;\nimport java.util.List;\nimport p.K;"),
    ] {
        let files = user(path, &format!("{head}\n\n{body}"));
        assert_found(head, &files, path, "k.n = 2");
    }

    // The default package, and a source tree.
    let bare = |text: &str| text.replace("package p;\n\n", "");
    let files = [
        file("K.java", &bare(K), &bare(FINAL_K), &bare(K)),
        file("U.java", "", "", body),
    ];
    assert_found("default package", &files, "U.java", "k.n = 2");
    let files = [
        file("a/src/main/java/p/K.java", K, FINAL_K, K),
        file("a/src/main/java/q/U.java", "", "", &format!("package q;\nimport p.K;\n\n{body}")),
    ];
    assert_found("source tree", &files, "a/src/main/java/q/U.java", "k.n = 2");
}

#[test]
fn each_writing_file_has_its_own_finding() {
    let text = |class: &str| format!("package p;\n\nclass {class} {{\n  void f(K k) {{ k.n = 2; }}\n}}\n");
    let files = and(user("p/U.java", &text("U")), file("p/V.java", "", "", &text("V")));
    for side in SIDES {
        let found = findings("two files", &files, side);
        let paths: Vec<_> = found.iter().map(|f| f.path.as_deref()).collect();
        assert_eq!(paths, [Some("p/U.java"), Some("p/V.java")]);
    }
}

#[test]
fn a_receiver_of_another_or_unknown_type_is_silent() {
    for members in [
        "void f(L k) { k.n = 2; }\n  static class L { int n; }",
        "void f() { k.n = 2; }",
        "void f() { K.n = 2; }",
        "void f() { g().n = 2; }\n  K g() { return null; }",
        "void f(K[] k) { k.n = 2; }",
        "void f(K k[]) { k.n = 2; }",
        "void f(K... k) { k.n = 2; }",
        "void f(K<String> k) { k.n = 2; }",
        "void f(p.K k) { k.n = 2; }",
        // An inner name hides the parameter.
        "void f(K k) { { L k = g(); k.n = 2; } }",
        "void f(K j) { G g = k -> k.n = 2; }",
        "void f(Object o) { if (o instanceof L k) { k.n = 2; } }",
        // The variable is out of scope.
        "void f() { { K k = g(); } k.n = 2; }",
        // Not a write, or not of `n`.
        "int f(K k) { int m = k.n; return m; }",
        "void f(K k) { k.m = 2; }",
        "void f(K k) { k.n.m = 2; }",
    ] {
        assert_silent(members, &adds(members));
    }
}

#[test]
fn a_class_name_with_another_possible_meaning_is_silent() {
    let write = "void f(K k) { k.n = 2; }";
    for (path, head) in [
        ("p/U.java", "package p;\nimport q.K;"),
        ("p/U.java", "package p;\nimport static q.X.K;"),
        ("p/U.java", "package p;\nimport p.K;\nimport static q.X.K;"),
        ("q/U.java", "package q;\nimport p.*;"),
        ("q/U.java", "package q;"),
        // Another source tree, or a directory that is not the package's.
        ("test/p/U.java", "package p;"),
        ("test/q/U.java", "package q;\nimport p.K;"),
        ("x/U.java", "package q;\nimport p.K;"),
    ] {
        let text = format!("{head}\n\nclass U {{\n  {write}\n}}\n");
        assert_silent(&format!("{path}: {head}"), &user(path, &text));
    }

    for members in [
        "void f(K k) { k.n = 2; }\n  static class K { int n; }",
        "void f(K k) { k.n = 2; }\n  interface K { }",
        "<K> void f(K k) { k.n = 2; }",
        "class V<K extends L> { void f(K k) { k.n = 2; } }",
    ] {
        assert_silent(members, &adds(members));
    }
}

#[test]
fn a_class_declared_twice_is_silent() {
    let files = adds("void f(K k) { k.n = 2; }");
    for (name, extra) in [
        ("another package", same("q/K.java", "package q;\n\npublic class K {\n}\n")),
        ("nested", same("p/V.java", "package p;\n\nclass V {\n  enum K { A }\n}\n")),
        ("added", file("q/K.java", "", "", "package q;\n\npublic record K(int n) {\n}\n")),
        ("Kotlin's object", same("q/K.kt", "package q\n\nobject K\n")),
        ("Kotlin", same("q/K.kt", "package q\n\nclass K(var n: Int)\n")),
    ] {
        assert_silent(name, &and(files.clone(), extra));
    }

    let twice = |text: &str| format!("{text}\nclass L {{\n  static class K {{ int n; }}\n}}\n");
    let mut files = files;
    files[0] = file("p/K.java", &twice(K), &twice(FINAL_K), &twice(K));
    assert_silent("in its own file", &files);
}

#[test]
fn a_name_a_class_may_inherit_is_silent() {
    for members in [
        // `k` may be a field of the class around the write.
        "void f(K k) { new L() { void g() { k.n = 2; } }; }",
        "void f(K k) { class M extends L { void g() { k.n = 2; } } }",
        "void f(K k) { class M { L k; void g() { k.n = 2; } } }",
        "void f(K k) { class M { void g() { k.n = 2; } } }",
        // `K` may be a type of the supertype.
        "void f() { new L() { void g(K k) { k.n = 2; } }; }",
        "static class M extends L { void g(K k) { k.n = 2; } }",
        "static class M implements L { void g(K k) { k.n = 2; } }",
        "interface M extends L { default void g(K k) { k.n = 2; } }",
        "static class M extends L { class N { void g(K k) { k.n = 2; } } }",
    ] {
        assert_silent(members, &adds(members));
    }
    let text = "package p;\n\nclass U extends L {\n  void f(K k) { k.n = 2; }\n}\n";
    assert_silent("U extends L", &user("p/U.java", text));
}

/// `p/K.java` edited from `base` to `made`, and a write in a file of `package`.
fn class_side(base: &str, made: &str, package: &str) -> Vec<File> {
    let (path, head) = match package {
        "p" => ("p/U.java", "package p;"),
        _ => ("q/U.java", "package q;\nimport p.K;"),
    };
    let text = format!("{head}\n\nclass U {{\n  void f(K k) {{ k.n = 2; }}\n}}\n");
    vec![file("p/K.java", base, made, base), file(path, "", "", &text)]
}

#[test]
fn an_unclear_field_is_silent() {
    let edit = |from: &str, to: &str| (K.replace(from, to), FINAL_K.replace(from, to));
    for (name, (base, made), package) in [
        ("Lombok's @Value", edit("public class", "@Value\npublic class"), "p"),
        (
            "Lombok's @FieldDefaults",
            edit("public class", "@lombok.experimental.FieldDefaults(makeFinal = true)\npublic class"),
            "p",
        ),
        ("an interface", edit("class", "interface"), "p"),
        ("a private field", edit("public ", "private "), "p"),
        ("a package's field", edit("  public ", "  "), "q"),
        ("a protected field", edit("  public ", "  protected "), "q"),
        ("a package's class", edit("public class", "class"), "q"),
    ] {
        assert_silent(name, &class_side(&base, &made, package));
    }
    // The same edit is reported where the code may use the field.
    let (base, made) = edit("  public ", "  ");
    let files = class_side(&base, &made, "p");
    assert_found("a package's field", &files, "p/U.java", "k.n = 2");

    // Only a nested class's field, or a new class, became `final`.
    let nested = |field: &str| {
        format!("package p;\n\npublic class K {{\n  public int m;\n  static class L {{\n    {field} n = 1;\n  }}\n}}\n")
    };
    let files = class_side(&nested("int"), &nested("final int"), "p");
    assert_silent("nested", &files);
}

#[test]
fn breaks_that_are_not_the_merges_are_silent() {
    let wrote = "package p;\n\nclass U {\n  void f(K k) {\n    k.n = 2;\n  }\n}\n";
    let old = "package p;\n\nclass U {\n  void f(K k) {\n    k.n = 1;\n  }\n}\n";
    let more = old.replace("k.n = 1;", "k.n = 1;\n    k.n = 2;");
    let made_too = file("p/K.java", K, FINAL_K, FINAL_K);
    for (name, files) in [
        (
            "both changes on one side",
            vec![made(), file("p/U.java", U, wrote, U)],
        ),
        ("only the write", vec![same("p/K.java", K), file("p/U.java", U, U, wrote)]),
        ("only the final", vec![made(), same("p/U.java", U)]),
        (
            "final in base",
            vec![same("p/K.java", FINAL_K), file("p/U.java", U, U, wrote)],
        ),
        ("both made it final", vec![made_too, file("p/U.java", U, U, wrote)]),
        ("an old write in the file", vec![made(), file("p/U.java", old, old, &more)]),
        (
            "an old write in a third file",
            vec![
                made(),
                file("p/U.java", U, U, wrote),
                same("p/V.java", &old.replace("class U", "class V")),
            ],
        ),
        ("a write moved to another line", vec![made(), file("p/U.java", old, old, &old.replace("    k.n", "\n      k.n"))]),
    ] {
        assert_silent(name, &files);
    }

    // The class itself writes the field on the side that made it `final`.
    let own = |text: &str| text.replace("= 1;", "= 1;\n  void set(K o) { o.n = 3; n = 4; }");
    let files = [
        file("p/K.java", &own(K), &own(FINAL_K), &own(K)),
        file("p/U.java", U, U, wrote),
    ];
    assert_silent("its own write", &files);
}

/// The side that made the field `final` removed the old writes: only the new
/// one breaks.
#[test]
fn a_new_write_beside_a_removed_one_is_reported() {
    let base = "package p;\n\nclass U {\n  void f(K k) {\n    k.n = 1;\n  }\n\n  void g(K k) {\n    a();\n    b();\n  }\n}\n";
    let files = [
        made(),
        file(
            "p/U.java",
            base,
            &base.replace("    k.n = 1;\n", ""),
            &base.replace("    b();", "    b();\n    k.n = 2;"),
        ),
    ];
    assert_found("removed", &files, "p/U.java", "k.n = 2");
}

#[test]
fn a_file_that_does_not_parse_is_silent() {
    let files = adds("void f(K k) { k.n = 2; } }}");
    let third = same("p/V.java", "package p;\n\nclass V {\n  K k = ;\n}\n");
    let good = and(adds("void f(K k) { k.n = 2; }"), third);
    for side in SIDES {
        let ours = |f: &Finding| f.kind == FindingKind::MissingField;
        assert!(!findings("the writer", &files, side).iter().any(ours));
        assert!(!findings("a third file", &good, side).iter().any(ours));
    }
}
