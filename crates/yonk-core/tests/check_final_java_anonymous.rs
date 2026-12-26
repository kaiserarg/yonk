//! A Java method one side makes `final` while the other adds an override of it
//! in an anonymous class or a subclass (bead yonk-1lp83.308): git merges it
//! clean and the result does not compile. Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that makes the method
/// `final` and on the side that adds the override.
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

/// A file the side that adds the override adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// `text` where one side makes `void m` final.
fn made(path: &'static str, text: &str) -> File {
    file(path, text, &replaced(text, "void m", "final void m"), text)
}

const K: &str = "class K { void m() { } }\n";
const U: &str = "class U {\n}\n";
const NEW_K: &str = "K k() { return new K() { @Override void m() { } }; }";

/// `U.java`, where one side adds `members` on line 2.
fn adds(members: &str) -> File {
    let wrote = U.replace("{\n}", &format!("{{\n    {members}\n}}"));
    file("U.java", U, U, &wrote)
}

/// `k` as `K.java`, and `members` added to `U`.
fn case(k: &str, members: &str) -> Vec<File> {
    vec![made("K.java", k), adds(members)]
}

fn and(mut files: Vec<File>, extra: File) -> Vec<File> {
    files.push(extra);
    files
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The findings when `side` makes the method `final`. Both sides may edit one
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

/// Exactly one finding in both side orders, in `path`, about the override in
/// `place`.
fn assert_found(name: &str, files: &[File], path: &str, place: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (by, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "m".to_string(),
            side: Some(side),
            message: format!("{by} made `K.m` final, but {other} added an override of it in {place}"),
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

const ANONYMOUS: &str = "`new K() { .. }` (line 2)";

#[test]
fn the_beads_case_is_reported_once() {
    let files = case(K, NEW_K);
    assert_eq!(files[0].made, "class K { final void m() { } }\n");
    assert_eq!(files[1].wrote, format!("class U {{\n    {NEW_K}\n}}\n"));
    assert_found("bead", &files, "U.java", ANONYMOUS);
}

#[test]
fn every_kind_of_override_is_reported() {
    let args = |params: &str| replaced(K, "m()", &format!("m({params})"));
    for (name, k, members, place) in [
        ("no @Override", K.to_string(), "K k = new K() { void m() { } };", ANONYMOUS),
        ("more visible", K.to_string(), "K k = new K() { public void m() { } };", ANONYMOUS),
        ("nested subclass", K.to_string(), "static class B extends K { void m() { } }", "`class B` (line 2)"),
        ("an interface", K.to_string(), "static class B extends K implements L { void m() { } }", "`class B` (line 2)"),
        (
            "on a later line",
            K.to_string(),
            "K k = new K() {\n        int a;\n\n        @Override\n        void m() { }\n    };",
            "`new K() { .. }` (line 6)",
        ),
        ("the first of two", K.to_string(), "K a = new K() { void m() { } };\n    K b = new K() { void m() { } };", ANONYMOUS),
        ("int", args("int a"), "K k = new K() { void m(final int b) { } };", ANONYMOUS),
        ("String", args("String a"), "K k = new K() { void m(String b) { } };", ANONYMOUS),
        ("arrays", args("int[] a, String[] b"), "K k = new K() { void m(int[] c, String[] d) { } };", ANONYMOUS),
        ("generic class", replaced(K, "class K", "class K<T>"), "K<String> k = new K<String>() { void m() { } };", ANONYMOUS),
        ("diamond", replaced(K, "class K", "class K<T>"), "K<String> k = new K<>() { void m() { } };", ANONYMOUS),
        ("K has a supertype", replaced(K, "class K", "class K extends L"), NEW_K, ANONYMOUS),
        ("abstract", replaced(K, "class K", "abstract class K"), NEW_K, ANONYMOUS),
        (
            "an overload beside it",
            replaced(K, "{ }", "{ } void m(int... a) { }"),
            "K k = new K() { void m(int a) { } void m() { } };",
            ANONYMOUS,
        ),
    ] {
        assert_found(name, &case(&k, members), "U.java", place);
    }
}

#[test]
fn a_subclass_in_any_file_that_surely_means_the_class_is_reported() {
    let class_b = "class B extends K {\n    void m() { }\n}\n";
    let b = "`class B` (line 2)";
    assert_found("a new file", &[made("K.java", K), new("B.java", class_b)], "B.java", b);

    // An old method becomes an override.
    let old = replaced(class_b, " extends K", "");
    let files = [made("K.java", K), file("B.java", &old, &old, class_b)];
    assert_found("a new extends", &files, "B.java", b);

    // Both classes in one file.
    let home = format!("{K}\nclass A {{\n}}\n\nclass V {{\n}}\n");
    let files = [file(
        "K.java",
        &home,
        &replaced(&home, "void m", "final void m"),
        &format!("{home}\n{class_b}"),
    )];
    assert_found("one file", &files, "K.java", "`class B` (line 10)");

    // A package, and an import from another one.
    let in_p = |text: &str| format!("package p;\n\n{text}");
    let files = [made("p/K.java", &in_p(K)), new("p/B.java", &in_p(class_b))];
    assert_found("package", &files, "p/B.java", "`class B` (line 4)");
    let public = replaced(&replaced(K, "class K", "public class K"), "void m", "public void m");
    let far = format!("package q;\nimport p.K;\n{}", replaced(class_b, "void m", "public void m"));
    let files = [made("p/K.java", &in_p(&public)), new("q/B.java", &far)];
    assert_found("import", &files, "q/B.java", "`class B` (line 4)");
}

/// `modifiers_java` sees this one too.
#[test]
fn an_override_another_check_reports_is_not_reported_twice() {
    let k = "package p;\n\npublic class K {\n    void m() {\n    }\n}\n";
    let b = "package p;\n\nclass B extends K {\n    void m() {\n    }\n}\n";
    let files = [made("p/K.java", k), new("p/B.java", b)];
    for side in SIDES {
        let found = findings("both checks", &files, side);
        let [f] = found.as_slice() else {
            panic!("not one finding: {found:?}");
        };
        assert_eq!(f.kind, FindingKind::BrokenReference);
        assert_eq!((f.symbol.as_str(), f.side), ("m", Some(side)));
        assert_eq!(f.path.as_deref(), Some("p/B.java"));
    }
}

#[test]
fn an_overload_is_silent() {
    let args = |params: &str| replaced(K, "m()", &format!("m({params})"));
    for (k, params) in [
        (K.to_string(), "int a"),
        (args("int a"), ""),
        (args("int a"), "long a"),
        (args("int a"), "int[] a"),
        (args("int a"), "int a, int b"),
    ] {
        let members = format!("K k = new K() {{ void m({params}) {{ }} }};");
        assert_silent(&members, &case(&k, &members));
    }
    assert_silent("another name", &case(K, "K k = new K() { void mm() { } };"));
}

#[test]
fn a_method_that_is_not_overridden_is_silent() {
    for modifier in ["private", "static"] {
        let k = replaced(K, "void m", &format!("{modifier} void m"));
        assert_silent(modifier, &case(&k, "K k = new K() { void m() { } };"));
        let nested = "static class B extends K { private void m() { } }";
        assert_silent(modifier, &case(&k, nested));
    }
    // Package-private, and the subclass is in another package.
    let k = format!("package p;\n\npublic {K}");
    let b = "package q;\nimport p.K;\n\nclass B extends K {\n    void m() { }\n}\n";
    assert_silent("package-private", &[made("p/K.java", &k), new("q/B.java", b)]);
    // Not in a subclass of `K`, or not right in its body.
    for members in [
        "void m() { }\n    K k = new K();",
        "K k; static class B { void m() { } }",
        "K k = new K() { class C { void m() { } } };",
        "L l = new L(new K()) { void m() { } };",
        "void f(K k) { k.m(); }",
    ] {
        assert_silent(members, &case(K, members));
    }
}

#[test]
fn a_class_name_with_another_possible_meaning_is_silent() {
    let k = format!("package p;\n\n{K}");
    let class_b = "class B extends K {\n    void m() { }\n}\n";
    for head in ["package p;\nimport q.K;", "package p;\nimport static q.X.K;"] {
        let files = [made("p/K.java", &k), new("p/B.java", &format!("{head}\n{class_b}"))];
        assert_silent(head, &files);
    }
    for (path, head) in [("q/B.java", "package q;"), ("q/B.java", "package q;\nimport p.*;"), ("x/p/B.java", "package p;")] {
        let files = [made("p/K.java", &k), new(path, &format!("{head}\n{class_b}"))];
        assert_silent(&format!("{path}: {head}"), &files);
    }

    for (name, members) in [
        ("nested", format!("{NEW_K}\n    static class K {{ void m() {{ }} }}")),
        ("a type parameter", format!("{NEW_K}\n    <K> void f() {{ }}")),
        ("a qualified new", "Object k(U u) { return u.new K() { void m() { } }; }".to_string()),
        ("a supertype around it", format!("static class V extends L {{ {NEW_K} }}")),
        ("an anonymous class around it", format!("L l = new L() {{ {NEW_K} }};")),
    ] {
        assert_silent(name, &case(K, &members));
    }
    let heir = format!("class V extends L {{\n    {NEW_K}\n}}\n");
    assert_silent("U extends L", &[made("K.java", K), new("V.java", &heir)]);

    for (name, extra) in [
        ("declared twice", same("q/K.java", "package q;\n\npublic class K {\n}\n")),
        ("nested elsewhere", same("V.java", "class V {\n    enum K { A }\n}\n")),
        ("Kotlin", same("q/K.kt", "package q\n\nclass K\n")),
    ] {
        assert_silent(name, &and(case(K, NEW_K), extra));
    }
}

#[test]
fn a_signature_that_may_not_match_is_silent() {
    // Not the same type of that name, or one that may not be.
    let k = "package p;\nimport a.Item;\n\nclass K { void m(Item i) { } }\n";
    let b = "package p;\nimport a.Item;\n\nclass B extends K {\n    void m(Item i) { }\n}\n";
    let files = |k: &str, b: &str| vec![made("p/K.java", k), new("p/B.java", b)];
    assert_found("the same import", &files(k, b), "p/B.java", "`class B` (line 5)");
    for (name, k, b) in [
        ("another import", k.to_string(), replaced(b, "a.Item", "b.Item")),
        ("one import", k.to_string(), replaced(b, "import a.Item;", "")),
        (
            "other wildcards",
            replaced(k, "a.Item", "a.*"),
            replaced(b, "a.Item", "b.*"),
        ),
        ("a nested type", k.to_string(), replaced(b, "{\n", "{\n    static class Item { }\n")),
        ("K inherits one", replaced(k, "class K", "class K extends L"), b.to_string()),
        ("B inherits one", k.to_string(), replaced(b, "extends K", "extends K implements L")),
    ] {
        assert_silent(name, &files(&k, &b));
    }

    let args = |params: &str| replaced(K, "m()", &format!("m({params})"));
    for (k, signature) in [
        (args("int... a"), "void m(int... a)"),
        (args("java.util.List a"), "void m(java.util.List a)"),
        (args("List<String> a"), "void m(List<String> a)"),
        (args("int a[]"), "void m(int a[])"),
        // They don't compile, whether or not the method is `final`.
        (K.to_string(), "int m()"),
        (K.to_string(), "static void m()"),
        (K.to_string(), "private void m()"),
        (K.to_string(), "void m() throws Exception"),
    ] {
        let members = format!("K k = new K() {{ {signature} {{ }} }};");
        assert_silent(signature, &case(&k, &members));
    }
}

#[test]
fn breaks_that_are_not_the_merges_are_silent() {
    let wrote = adds(NEW_K).wrote;
    let final_k = replaced(K, "void m", "final void m");
    let final_class = replaced(K, "class K", "final class K");
    let use_only = file("U.java", U, U, &wrote);
    let more = replaced(&wrote, "\n}", "\n    int a;\n}");
    for (name, files) in [
        ("in base", vec![made("K.java", K), same("U.java", &wrote)]),
        ("in base, and an edit", vec![made("K.java", K), file("U.java", &wrote, &wrote, &more)]),
        (
            "the changing side has its own",
            and(
                case(K, NEW_K),
                file("V.java", "", "class V extends K {\n    void m() { }\n}\n", ""),
            ),
        ),
        (
            "the changing side may have its own",
            and(
                case(K, NEW_K),
                same("V.java", "class V extends K {\n    void m(int... a) { }\n}\n"),
            ),
        ),
        ("final in base", vec![same("K.java", &final_k), use_only.clone()]),
        ("both made it final", vec![file("K.java", K, &final_k, &final_k), use_only.clone()]),
        ("one side did both", vec![made("K.java", K), file("U.java", U, &wrote, U)]),
        ("only the override", vec![same("K.java", K), use_only.clone()]),
        ("only the final", vec![made("K.java", K), same("U.java", U)]),
    ] {
        assert_silent(name, &files);
    }

    // `K` itself can't be extended on the side that adds the override.
    let k = |method: &str, class: &str| format!("{class} K {{\n    int a;\n\n    int b;\n\n    {method} m() {{ }}\n}}\n");
    let files = [
        file(
            "K.java",
            &k("void", "class"),
            &k("final void", "class"),
            &k("void", "final class"),
        ),
        use_only,
    ];
    assert_silent("K is final", &files);
    let files = [made("K.java", &final_class), adds(NEW_K)];
    assert_silent("K is final in base", &files);
}

#[test]
fn a_file_that_does_not_parse_is_silent() {
    let broken = "package p;\n\nclass V {\n    int a = ;\n}\n";
    let files = and(case(K, NEW_K), same("p/V.java", broken));
    for side in SIDES {
        let ours = |f: &Finding| f.kind == FindingKind::MissingField;
        assert!(!findings("a third file", &files, side).iter().any(ours));
    }
}

#[test]
fn a_class_lombok_may_make_final_is_silent() {
    for annotation in ["@Value", "@lombok.Value"] {
        assert_silent(annotation, &case(&format!("{annotation} {K}"), NEW_K));
    }
}
