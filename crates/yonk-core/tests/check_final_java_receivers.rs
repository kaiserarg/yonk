//! A Java field one side makes `final` while the other adds a write to it
//! through `o.n = 2` in the class's own file, `this.k.n = 2`, or a `var`
//! (bead yonk-1lp83.169): git merges it clean and the result does not compile.
//! Every case runs in both side orders.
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

const K: &str = "public class K {\n    int n = 1;\n}\n";
const U: &str = "public class U {\n}\n";

/// `text` with its field `n` made `final`.
fn fin(text: &str) -> String {
    assert_eq!(text.matches("int n = 1;").count(), 1, "{text}");
    text.replace("int n = 1;", "final int n = 1;")
}

/// `K.java`, where one side makes `n` final.
fn made() -> File {
    file("K.java", K, &fin(K), K)
}

/// The class `U`, declared by `head`, with `members`.
fn class(head: &str, members: &str) -> String {
    format!("{head} {{\n    {members}\n}}\n")
}

/// One side makes `K.n` final and the other adds `members` to `U`.
fn adds(members: &str) -> Vec<File> {
    let wrote = class("public class U", members);
    vec![made(), file("U.java", U, U, &wrote)]
}

/// The two edits in one file, `K.java`: `base` has one `int n = 1;`, and one
/// `here();` where the other side adds `code`.
fn own(base: &str, code: &str) -> Vec<File> {
    assert_eq!(base.matches("here();").count(), 1, "{base}");
    let wrote = base.replace("here();", code);
    vec![file("K.java", base, &fin(base), &wrote)]
}

/// A class `K`, declared by `head`, with a method that takes another `K`.
fn own_class(head: &str) -> String {
    format!("{head} {{\n    int n = 1;\n\n    void a() {{\n    }}\n\n    void b(K o) {{\n        here();\n    }}\n}}\n")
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
fn a_write_in_the_class_itself_is_reported() {
    let base = "public class K {
    int n = 1;

    void a() {
    }

    void b(K o) {
    }
}
";
    let made = "public class K {
    final int n = 1;

    void a() {
    }

    void b(K o) {
    }
}
";
    let wrote = "public class K {
    int n = 1;

    void a() {
    }

    void b(K o) {
        o.n = 2;
    }
}
";
    let files = [file("K.java", base, made, wrote)];
    assert_found("java-final-samefile", &files, "K.java", "o.n = 2");
}

#[test]
fn a_write_through_a_field_is_reported() {
    let wrote = "public class U {
    K k = new K();

    void u() {
        this.k.n = 2;
    }
}
";
    let files = [made(), file("U.java", U, U, wrote)];
    assert_found("java-final-chain", &files, "U.java", "this.k.n = 2");
}

#[test]
fn a_write_through_a_var_is_reported() {
    let wrote = "public class U {
    void u() {
        var k = new K();
        k.n = 2;
    }
}
";
    let files = [made(), file("U.java", U, U, wrote)];
    assert_found("java-final-var", &files, "U.java", "k.n = 2");
}

#[test]
fn every_receiver_of_a_certain_type_is_seen() {
    for (members, write) in [
        ("K k;\n    void u() { k.n = 2; }", "k.n = 2"),
        ("K k;\n    void u() { this.k.n++; }", "this.k.n++"),
        ("K k;\n    void u() { --this.k.n; }", "--this.k.n"),
        ("K k;\n    void u() { ++(this.k.n); }", "++(this.k.n)"),
        ("K j, k;\n    void u() { this.k.n = 2; }", "this.k.n = 2"),
        // The local hides the field from `k`, not from `this.k`.
        ("K k;\n    void u(L k) { this.k.n = 2; }\n    class L { int n; }", "this.k.n = 2"),
        // `this` is the one around the lambda.
        ("K k;\n    void u() { Runnable r = () -> this.k.n = 2; }", "this.k.n = 2"),
        // The field of the nested class, not the outer one.
        ("L k;\n    static class V { K k; void u() { this.k.n = 2; } }\n    static class L { int n; }", "this.k.n = 2"),
        ("interface I { K k = new K(); default void u() { k.n = 2; } }", "k.n = 2"),
        ("void u() { final var k = new K(1, 2); k.n = 2; }", "k.n = 2"),
        ("void u() { for (var k = new K(); ; ) { k.n = 2; } }", "k.n = 2"),
        // One finding for each file and field.
        ("K k;\n    void u(K o) { this.k.n = 2; o.n = 3; }", "this.k.n = 2"),
    ] {
        assert_found(members, &adds(members), "U.java", write);
    }
}

#[test]
fn every_write_in_the_classs_own_file_is_seen() {
    let base = own_class("public class K");
    for (code, write) in [
        ("o.n++;", "o.n++"),
        ("var k = new K();\n        k.n = 2;", "k.n = 2"),
        // One finding for the file and field, whichever rule sees it.
        ("o.n = 2;\n        o.n = 3;", "o.n = 2"),
    ] {
        assert_found(code, &own(&base, code), "K.java", write);
    }

    let private = base.replace("int n", "private int n");
    assert_found("private", &own(&private, "o.n = 2;"), "K.java", "o.n = 2");

    let constructor = base.replace("void b(K o)", "K(K o)");
    let files = own(&constructor, "o.n = 2;");
    assert_found("a constructor", &files, "K.java", "o.n = 2");

    let next = base.replace("void a() {\n    }", "K next;");
    let files = own(&next, "this.next.n = 2;");
    assert_found("a field", &files, "K.java", "this.next.n = 2");

    let second = format!("{K}\nclass V {{\n    void b(K o) {{\n        here();\n    }}\n}}\n");
    let files = own(&second, "o.n = 2;");
    assert_found("a second class", &files, "K.java", "o.n = 2");
}

/// `n = 2` has the older finding, and `o.n = 2` adds no second one.
#[test]
fn both_forms_of_write_in_one_file_give_one_finding() {
    let files = own(&own_class("public class K"), "o.n = 2;\n        n = 2;");
    for side in SIDES {
        let found = findings("both forms", &files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.ends_with("added `n = 2`"), "{found:?}");
    }
}

/// Two classes of one file are two fields.
#[test]
fn each_class_of_a_file_has_its_own_finding() {
    let base = "class K {\n    int n = 1;\n}\n\nclass J {\n    int n = 1;\n}\n\nclass V {\n    void b(K k, J j) {\n        here();\n    }\n}\n";
    let made = base.replace("int n", "final int n");
    let wrote = base.replace("here();", "k.n = 2;\n        j.n = 2;");
    let files = [file("K.java", base, &made, &wrote)];
    for side in SIDES {
        let mut found: Vec<_> = findings("two", &files, side).into_iter().map(|f| f.message).collect();
        found.sort();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("`J.n`") && found[1].contains("`K.n`"), "{found:?}");
    }
}

#[test]
fn a_var_with_another_value_is_silent() {
    for value in [
        "new K() { }",
        "new K() { int n; }",
        "g()",
        "new L()",
        "o.new K()",
        "new K[1]",
        "new K<>()",
        "new p.K()",
        "(K) o",
        "o",
    ] {
        let members = format!("void u(U o) {{ var k = {value}; k.n = 2; }}");
        assert_silent(value, &adds(&members));
        let code = format!("var k = {value};\n        k.n = 2;");
        assert_silent(value, &own(&own_class("public class K"), &code));
    }
    for members in [
        "void u() { for (var k : new K()) { k.n = 2; } }",
        "void u() { val k = new K(); k.n = 2; }",
        "void u() { try (var k = new K()) { k.n = 2; } }",
    ] {
        assert_silent(members, &adds(members));
    }
}

/// The three forms of write, as members of `U`.
const FORMS: [&str; 3] = [
    "void u(K o) { o.n = 2; }",
    "K k;\n    void u() { this.k.n = 2; }",
    "void u() { var k = new K(); k.n = 2; }",
];

#[test]
fn a_name_that_may_mean_another_class_is_silent() {
    for form in FORMS {
        for nested in ["static class K { int n; }", "interface K { }", "enum K { A }"] {
            assert_silent(nested, &adds(&format!("{form}\n    {nested}")));
        }
        for head in [
            "public class U<K>",
            "public class U<K extends L>",
            "public class U extends L",
            "public class U implements L",
        ] {
            let files = [made(), file("U.java", U, U, &class(head, form))];
            assert_silent(head, &files);
        }
        let wrapped = format!("static class V extends L {{ {form} }}");
        assert_silent("a nested class with a supertype", &adds(&wrapped));

        // Only `import q.*` names it.
        let k = format!("package q;\n\n{}", K.replace("int n", "public int n"));
        let made = k.replace("public int n", "public final int n");
        let u = format!("package p;\n\nimport q.*;\n\n{}", class("public class U", form));
        let files = [file("q/K.java", &k, &made, &k), file("p/U.java", "", "", &u)];
        assert_silent("import q.*", &files);
        // The same with a single import is certain.
        let files = [
            files[0].clone(),
            file("p/U.java", "", "", &u.replace("q.*", "q.K")),
        ];
        for side in SIDES {
            assert_eq!(findings("import q.K", &files, side).len(), 1, "{form}");
        }
    }
}

#[test]
fn another_meaning_of_the_name_in_its_own_file_is_silent() {
    for head in [
        "public class K extends L",
        "public class K implements L",
        "public class K<K>",
    ] {
        let base = own_class(head);
        for code in ["o.n = 2;", "var k = new K();\n        k.n = 2;"] {
            assert_silent(head, &own(&base, code));
        }
    }
    let generic = own_class("public class K").replace("void b", "<K> void b");
    assert_silent("a method's type parameter", &own(&generic, "o.n = 2;"));
    let nested = own_class("public class K").replace("void a() {\n    }", "class V { class K { } }");
    assert_silent("a nested class", &own(&nested, "o.n = 2;"));
}

#[test]
fn a_field_that_may_be_another_is_silent() {
    for members in [
        // `k` is a field of an outer class.
        "K k;\n    class V { void u() { k.n = 2; } }",
        "K k;\n    class V { void u() { this.k.n = 2; } }",
        "K k;\n    class V { void u() { U.this.k.n = 2; } }",
        "K k;\n    void u() { new L() { void g() { this.k.n = 2; } }; }",
        // Only a parameter has the name.
        "void u(K k) { this.k.n = 2; }",
        // Longer chains and other receivers.
        "K k;\n    void u() { U.this.k.n = 2; }",
        "K k;\n    U a;\n    void u() { this.a.k.n = 2; }",
        "K k;\n    void u(U a) { a.k.n = 2; }",
        "K k;\n    void u() { (k).n = 2; }",
        "K k;\n    void u() { this.k.m.n = 2; }",
        // A field of another type.
        "L k;\n    void u() { this.k.n = 2; }\n    static class L { int n; }",
        "L k;\n    void u() { k.n = 2; }\n    static class L { int n; }",
        "K[] k;\n    void u() { this.k.n = 2; }",
        "K k[];\n    void u() { this.k.n = 2; }",
        "K<String> k;\n    void u() { this.k.n = 2; }",
        "p.K k;\n    void u() { this.k.n = 2; }",
        // An inner name hides the field.
        "K k;\n    void u() { L k = g(); k.n = 2; }",
        "K k;\n    void u() { var k = g(); k.n = 2; }",
        "K k;\n    void u(L k) { k.n = 2; }",
        "K k;\n    void u(L... k) { k.n = 2; }",
        "K k;\n    void u() { g(k -> k.n = 2); }",
        "K k;\n    void u() { g((j, k) -> k.n = 2); }",
        "K k;\n    void u(Object o) { if (o instanceof L k) { k.n = 2; } }",
        "K k;\n    void u(Object o) { switch (o) { case L k -> k.n = 2; default -> { } } }",
        "K k;\n    void u(Object o) { if (o instanceof R(L k)) { k.n = 2; } }",
        "K k;\n    void u() { try { g(); } catch (E k) { k.n = 2; } }",
        "K k;\n    void u() { try (L k = g()) { k.n = 2; } }",
        "K k;\n    { if (o instanceof L k) { k.n = 2; } }",
        "record R(K k) { void u() { k.n = 2; } }",
        "record R(K k) { void u() { this.k.n = 2; } }",
        // Not a write.
        "K k;\n    int u() { int m = this.k.n; return m; }",
    ] {
        assert_silent(members, &adds(members));
    }
    // `k` may come from the supertype.
    let text = class("public class U extends L", "void u() { this.k.n = 2; }");
    assert_silent("inherited", &[made(), file("U.java", U, U, &text)]);
}

/// `super.k` is a field of the supertype, whatever this class declares.
#[test]
fn a_field_of_the_supertype_is_silent() {
    for write in ["super.k.n = 2;", "U.super.k.n = 2;"] {
        let members = format!("K k;\n    void u() {{ {write} }}");
        assert_silent(write, &adds(&members));
    }
}

/// It did not compile before the merge either.
#[test]
fn a_private_field_written_outside_its_class_is_silent() {
    let k = K.replace("int n", "private int n");
    for form in FORMS {
        let base = format!("{k}\nclass V {{\n    here();\n}}\n");
        let base = base.replace("here();", "void here() { }\n    int z;");
        let wrote = base.replace("int z;", form);
        let files = [file("K.java", &base, &fin(&base), &wrote)];
        assert_silent("the same file", &files);

        let u = class("public class U", form);
        let files = [file("K.java", &k, &fin(&k), &k), file("U.java", U, U, &u)];
        assert_silent("another file", &files);
    }
}

#[test]
fn breaks_that_are_not_the_merges_are_silent() {
    for form in FORMS {
        let wrote = class("public class U", form);
        let old = class("public class V", form);
        let final_k = fin(K);
        for (name, files) in [
            ("both on one side", vec![made(), file("U.java", U, &wrote, U)]),
            ("only the write", vec![same("K.java", K), file("U.java", U, U, &wrote)]),
            ("only the final", vec![made(), same("U.java", U)]),
            ("final in base", vec![same("K.java", &final_k), file("U.java", U, U, &wrote)]),
            (
                "the writer made it final too",
                vec![file("K.java", K, &final_k, &final_k), file("U.java", U, U, &wrote)],
            ),
            (
                "the maker still writes it",
                and(vec![made(), file("U.java", U, U, &wrote)], same("V.java", &old)),
            ),
        ] {
            assert_silent(&format!("{name}: {form}"), &files);
        }
    }
}

#[test]
fn breaks_of_one_side_in_the_classs_own_file_are_silent() {
    let base = own_class("public class K");
    for code in ["o.n = 2;", "this.k.n = 2;", "var j = new K();\n        j.n = 2;"] {
        let base = base.replace("void a() {\n    }", "K k;");
        let made = fin(&base);
        let wrote = base.replace("here();", code);
        let both = fin(&wrote);
        let old = base.replace("K k;", &format!("K k;\n\n    void c(K o) {{\n        {code}\n    }}"));
        for (name, file) in [
            ("both on one side", file("K.java", &base, &both, &base)),
            ("only the write", file("K.java", &base, &base, &wrote)),
            ("only the final", file("K.java", &base, &made, &base)),
            ("final in base", file("K.java", &made, &made, &both)),
            ("the writer made it final too", file("K.java", &base, &made, &both)),
            (
                "the maker still writes it",
                file("K.java", &old, &fin(&old), &old.replace("here();", code)),
            ),
        ] {
            assert_silent(&format!("{name}: {code}"), &[file]);
        }
        // The same edits, one on each side, are reported.
        let files = [file("K.java", &base, &made, &wrote)];
        for side in SIDES {
            assert_eq!(findings(code, &files, side).len(), 1, "{code}");
        }
    }
}
