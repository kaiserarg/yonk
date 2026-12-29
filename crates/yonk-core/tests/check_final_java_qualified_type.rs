//! A Java field one side makes `final` while the other adds a write to it
//! through a variable declared by the full name of the class, `p.K k` (bead
//! yonk-1lp83.269). Every case runs in both side orders.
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

const K: &str = "package p;\n\npublic class K {\n    public int n = 1;\n}\n";
const FINAL_K: &str = "package p;\n\npublic class K {\n    public final int n = 1;\n}\n";
const B: &str = "package q;\n\npublic class B {\n    static int z() { return 0; }\n}\n";
const WRITE: &str = "static void f(p.K k) { k.n = 2; }";

/// `p/K.java`, where one side makes `n` final.
fn made() -> File {
    file("p/K.java", K, FINAL_K, K)
}

/// `B` with `members` added.
fn with(members: &str) -> String {
    B.replace("0; }\n", &format!("0; }}\n\n    {members}\n"))
}

/// The bead's case with `members` added to `B`.
fn adds(members: &str) -> Vec<File> {
    vec![made(), file("q/B.java", B, B, &with(members))]
}

/// The bead's case with the whole of `path`, new on one side.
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
    let files = adds("static void f(p.K k) {\n        k.n++;\n    }");
    assert_found("java-final-extends", &files, "q/B.java", "k.n++");
}

#[test]
fn every_variable_of_the_full_type_is_seen() {
    for (members, write) in [
        ("void f(final p.K k) { k.n = 2; }", "k.n = 2"),
        ("void f() { p.K k = new p.K(); k.n = 2; }", "k.n = 2"),
        ("p.K k;\n    void f() { this.k.n = 2; }", "this.k.n = 2"),
        ("void f(p.K[] ks) { for (p.K k : ks) { k.n = 2; } }", "k.n = 2"),
        ("static class V { void f(p.K k) { k.n = 2; } }", "k.n = 2"),
        ("void f(p.K k) { k.n = 2; k.n = 3; }", "k.n = 2"),
    ] {
        assert_found(members, &adds(members), "q/B.java", write);
    }
}

#[test]
fn every_file_that_may_use_the_full_name_is_seen() {
    let body = format!("class U {{\n    {WRITE}\n}}\n");
    for (path, head) in [
        ("p/U.java", "package p;"),
        ("q/U.java", "package q;\nimport p.K;"),
        ("q/U.java", "package q;\nimport p.*;"),
        // A full name ignores an import of the simple one.
        ("q/U.java", "package q;\nimport q.r.K;"),
        ("U.java", ""),
    ] {
        let files = user(path, &format!("{head}\n\n{body}"));
        assert_found(head, &files, path, "k.n = 2");
    }

    // In the file of the class.
    let own = |text: &str, body: &str| {
        let method = format!("= 1;\n\n    void z() {{\n    }}\n\n    void f(p.K o) {{{body}}}\n");
        text.replace("= 1;\n", &method)
    };
    let files = [file("p/K.java", &own(K, ""), &own(FINAL_K, ""), &own(K, " o.n = 2; "))];
    assert_found("its own file", &files, "p/K.java", "o.n = 2");

    // A longer package, and a source tree.
    let deep = |text: &str| text.replace("package p;", "package a.b;");
    let wrote = with(WRITE).replace("p.K", "a.b.K");
    let files = [
        file("src/main/java/a/b/K.java", &deep(K), &deep(FINAL_K), &deep(K)),
        file("src/main/java/q/B.java", B, B, &wrote),
    ];
    assert_found("a.b.K", &files, "src/main/java/q/B.java", "k.n = 2");
}

#[test]
fn both_names_of_the_class_in_one_file_are_one_finding() {
    let text = "package q;\nimport p.K;\n\nclass U {\n    void f(K k) { k.n = 2; }\n    void g(p.K k) { k.n = 3; }\n}\n";
    assert_found("both", &user("q/U.java", text), "q/U.java", "k.n = 2");
}

#[test]
fn a_package_name_with_another_possible_meaning_is_silent() {
    for members in [
        "static class p { static class K { int n; } }",
        "interface p { class K { public int n; } }",
        "<p> void g() { }",
        "static class V<p> { }",
        "int p;",
        "void g(int p) { }",
        "void g() { int p = 1; }",
        "void g() { h(p -> 1); }",
    ] {
        assert_silent(members, &adds(&format!("{WRITE}\n    {members}")));
    }
    for import in ["import x.p;", "import static x.Y.p;"] {
        let text = with(WRITE).replace("package q;", &format!("package q;\n{import}"));
        assert_silent(import, &user("q/B.java", &text));
    }

    // Only the merged file shows the nested type.
    let nested = B.replace("B {\n", "B {\n    static class p { static class K { int n; } }\n\n");
    let files = [made(), file("q/B.java", B, &nested, &with(WRITE))];
    assert_silent("added by the other side", &files);

    // Another file of the package declares it.
    for (path, text) in [
        ("q/p.java", "package q;\n\nclass p {\n}\n"),
        ("q/p.kt", "package q\n\nobject p\n"),
    ] {
        assert_silent(path, &and(adds(WRITE), file(path, "", text, "")));
    }
}

#[test]
fn a_type_that_is_not_exactly_the_class_is_silent() {
    for parameter in [
        "p.K<String> k",
        "p.K[] k",
        "p.K k[]",
        "p.K... k",
        "p.K.In k",
        "p.K<String>.In k",
        "x.K k",
        "x.p.K k",
        "p.L k",
        "p./* c */K k",
        "p.@A K k",
    ] {
        let members = format!("static void f({parameter}) {{ k.n = 2; }}");
        assert_silent(parameter, &adds(&members));
    }
    let var = "void f() { var k = new p.K(); k.n = 2; }";
    assert_silent(var, &adds(var));
}

#[test]
fn a_class_with_a_supertype_is_silent() {
    for head in ["class B extends L", "class B implements L"] {
        let text = with(WRITE).replace("class B", head);
        assert_silent(head, &user("q/B.java", &text));
    }
    for members in [
        "void g() { new L() { void f(p.K k) { k.n = 2; } }; }",
        "static class M extends L { void f(p.K k) { k.n = 2; } }",
        "static class M extends L { class N { void f(p.K k) { k.n = 2; } } }",
    ] {
        assert_silent(members, &adds(members));
    }
}

#[test]
fn every_other_doubt_is_silent() {
    for (name, extra) in [
        ("declared twice", same("r/K.java", "package r;\n\npublic class K {\n}\n")),
        ("Kotlin", same("r/U.kt", "package r\n\nfun f(k: K) { }\n")),
    ] {
        assert_silent(name, &and(adds(WRITE), extra));
    }
    for path in ["test/q/B.java", "x/B.java"] {
        assert_silent(path, &user(path, &with(WRITE)));
    }
    for (from, to) in [
        ("public class", "class"),
        ("public int", "int"),
        ("public int", "protected int"),
        ("public int", "private int"),
    ] {
        let base = K.replace(from, to);
        let made = base.replace("int n", "final int n");
        let files = [file("p/K.java", &base, &made, &base), file("q/B.java", B, B, &with(WRITE))];
        assert_silent(to, &files);
    }
    for members in [
        "void f(p.K k) { { L k = g(); k.n = 2; } }",
        "p.K k;\n    void f(L k) { k.n = 2; }",
        "p.K k;\n    class V { void f() { k.n = 2; } }",
    ] {
        assert_silent(members, &adds(members));
    }
}

#[test]
fn breaks_that_are_not_the_merges_are_silent() {
    let wrote = with(WRITE);
    let third = wrote.replace("class B", "class C");
    let writer = file("q/B.java", B, B, &wrote);
    for (name, files) in [
        ("both changes on one side", vec![made(), file("q/B.java", B, &wrote, B)]),
        ("only the write", vec![same("p/K.java", K), writer.clone()]),
        ("only the final", vec![made(), same("q/B.java", B)]),
        ("final in base", vec![same("p/K.java", FINAL_K), writer.clone()]),
        (
            "both made it final",
            vec![file("p/K.java", K, FINAL_K, FINAL_K), writer.clone()],
        ),
        (
            "an old write in a third file",
            vec![made(), writer, same("q/C.java", &third)],
        ),
        (
            "an old write in the file",
            vec![made(), file("q/B.java", &wrote, &wrote, &wrote.replace("k.n = 2;", "k.n = 2; k.n = 3;"))],
        ),
    ] {
        assert_silent(name, &files);
    }
}
