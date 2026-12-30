//! A class one side takes `AutoCloseable`, `Closeable` or `Iterable` from, and
//! a try-with-resources or for-each over it that the other side adds (bead
//! yonk-1lp83-407).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the kind
/// of `K` and on the side that adds the use.
struct File {
    path: &'static str,
    base: String,
    drops: String,
    uses: String,
}

fn file(path: &'static str, base: &str, drops: &str, uses: &str) -> File {
    File {
        path,
        base: base.into(),
        drops: drops.into(),
        uses: uses.into(),
    }
}

/// A file only the side that adds the use changes; new if `base` is empty.
fn uses(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, base, text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    uses(path, text, text)
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// What a finding says: its path, what one side made and what the other added.
type Want<'a> = (&'a str, &'a str, &'a str);

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let java = Language::from_path(Path::new("X.java")).unwrap();
    for (side, r, a) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let sides = |f: &'_ File| match side {
            MergeSide::Ours => (f.drops.clone(), f.uses.clone()),
            MergeSide::Theirs => (f.uses.clone(), f.drops.clone()),
        };
        let texts: Vec<(String, String, String)> = files
            .iter()
            .map(|f| {
                let (ours, theirs) = sides(f);
                let m = merge_lines(&f.base, &ours, &theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                for src in [&f.base, &ours, &theirs, &m.text] {
                    let parsed = parse_entities(java, src);
                    assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
                }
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
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, made, added)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: "K".into(),
                side: Some(side),
                message: format!("{r} made {made}, but {a} added {added}"),
            })
            .collect();
        assert_eq!(check_merge(&versions), want, "{name} ({side:?} turned K)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}


const CLOSE: &str = "    public void close() {}\n";
const ITER: &str = "    public java.util.Iterator<String> iterator() {\n        return null;\n    }\n";
const B: &str = "package p;\n\npublic class B {\n    int z = 1;\n}\n";
const NOT_AUTO: &str = "`K` not `AutoCloseable`";
const NOT_ITER: &str = "`K` not `Iterable`";
const TRY: &str = "a `try` over `K` in `B` (line 7)";
const FOR: &str = "a for-each over `K` in `B` (line 7)";

/// `p/K.java` with the header `base`, which one side changes to `drops`.
fn class(base: &str, drops: &str, body: &str) -> File {
    let text = |head: &str| format!("package p;\n\n{head} {{\n{body}}}\n");
    file("p/K.java", &text(base), &text(drops), &text(base))
}

fn closeable() -> File {
    class("public class K implements AutoCloseable", "public class K", CLOSE)
}

fn iterable() -> File {
    class("public class K implements Iterable<String>", "public class K", ITER)
}

/// `B` with `method` after its field, which starts on line 6.
fn with(method: &str) -> String {
    replaced(B, "1;\n", &format!("1;\n\n{method}"))
}

/// `p/B.java`, to which the other side adds a method with `stmt` on line 7.
fn adds(stmt: &str) -> File {
    uses("p/B.java", B, &with(&format!("    void f() {{\n        {stmt}\n    }}\n")))
}

const TRY_NEW: &str = "try (K k = new K()) {\n            z = 2;\n        }";
const FOR_NEW: &str = "for (String s : new K()) {\n            z = 2;\n        }";

#[test]
fn the_beads_cases_are_reported() {
    let at = "p/B.java";
    assert_found("twr", &[closeable(), adds(TRY_NEW)], &[(at, NOT_AUTO, TRY)]);
    assert_found("foreach", &[iterable(), adds(FOR_NEW)], &[(at, NOT_ITER, FOR)]);
}

#[test]
fn closeable_and_other_values_are_reported() {
    let at = "p/B.java";
    let closed = || class("public class K implements java.io.Closeable", "public class K", CLOSE);
    let imported = || {
        let head = "import java.io.Closeable;\n\npublic class K";
        class(&format!("{head} implements Closeable"), head, CLOSE)
    };
    for k in [closed(), imported()] {
        assert_found("closeable", &[k, adds(TRY_NEW)], &[(at, "`K` not `Closeable`", TRY)]);
    }
    for stmt in [
        "try (var k = new K()) {}",
        "try (AutoCloseable k = new K()) {}",
        "K k = new K(); try (k) {}",
        "K k = null; try (var j = k) {}",
        "K k = null; try (K j = k) {}",
    ] {
        assert_found(stmt, &[closeable(), adds(stmt)], &[(at, NOT_AUTO, TRY)]);
    }
    for stmt in [
        "for (var s : new K()) {}",
        "for (String s : (new K())) {}",
        "K k = new K(); for (String s : k) {}",
        "K k = null; if (z > 0) { for (String s : k) {} }",
    ] {
        assert_found(stmt, &[iterable(), adds(stmt)], &[(at, NOT_ITER, FOR)]);
    }
    for (name, method) in [
        ("parameter", "    void f(K k) {\n        for (String s : k) {}\n    }\n"),
        ("lambda", "    java.util.function.Consumer<K> f = (K k) -> {\n        for (String s : k) {}\n    };\n"),
    ] {
        let b = uses("p/B.java", B, &with(method));
        assert_found(name, &[iterable(), b], &[(at, NOT_ITER, FOR)]);
    }
}

#[test]
fn an_interface_from_elsewhere_that_does_not_help_is_reported() {
    let at = "p/B.java";
    let k = class(
        "public class K extends Object implements Runnable, AutoCloseable, J",
        "public class K extends Object implements Runnable, J",
        "    public void run() {}\n    public void close() {}\n",
    );
    let j = same("p/J.java", "package p;\n\ninterface J extends Cloneable {}\n");
    assert_found("harmless", &[k, j, adds(TRY_NEW)], &[(at, NOT_AUTO, TRY)]);
}

#[test]
fn a_k_that_still_gets_the_interface_is_not_reported() {
    let base = |text: &str| same("p/A.java", text);
    let extends = || {
        class(
            "public class K extends A implements AutoCloseable",
            "public class K extends A",
            CLOSE,
        )
    };
    let implements = || {
        class(
            "public class K implements AutoCloseable, A",
            "public class K implements A",
            CLOSE,
        )
    };
    no_finding(vec![
        ("base class", vec![extends(), base("package p;\n\nclass A implements AutoCloseable {\n    public void close() {}\n}\n"), adds(TRY_NEW)]),
        ("interface", vec![implements(), base("package p;\n\ninterface A extends AutoCloseable {}\n"), adds(TRY_NEW)]),
        ("unread base", vec![extends(), adds(TRY_NEW)]),
        ("unread interface", vec![implements(), adds(TRY_NEW)]),
        ("closeable instead", vec![
            class("public class K implements AutoCloseable", "public class K implements java.io.Closeable", CLOSE),
            adds(TRY_NEW),
        ]),
        ("qualified instead", vec![
            class("public class K implements AutoCloseable", "public class K implements java.lang.AutoCloseable", CLOSE),
            adds(TRY_NEW),
        ]),
    ]);
}

#[test]
fn another_k_or_interface_name_is_not_reported() {
    let other_k = "package q;\n\npublic class K implements AutoCloseable {\n    public void close() {}\n}\n";
    let imported = uses(
        "p/B.java",
        B,
        &replaced(&with("    void f() {\n        try (K k = new K()) {}\n    }\n"), "p;\n", "p;\n\nimport q.K;\n"),
    );
    let nested = uses(
        "p/B.java",
        B,
        &with("    static class K implements AutoCloseable {\n        public void close() {}\n    }\n\n    void f() {\n        try (K k = new K()) {}\n    }\n"),
    );
    let own = same("p/AutoCloseable.java", "package p;\n\npublic interface AutoCloseable {}\n");
    let own_iterable = same("p/Iterable.java", "package p;\n\npublic interface Iterable<T> {}\n");
    let foreign = class(
        "import x.AutoCloseable;\n\npublic class K implements AutoCloseable",
        "import x.AutoCloseable;\n\npublic class K",
        CLOSE,
    );
    no_finding(vec![
        ("imported", vec![closeable(), same("q/K.java", other_k), imported]),
        ("nested", vec![closeable(), nested]),
        ("own AutoCloseable", vec![closeable(), own, adds(TRY_NEW)]),
        ("own Iterable", vec![iterable(), own_iterable, adds(FOR_NEW)]),
        ("foreign", vec![foreign, adds(TRY_NEW)]),
    ]);
}

#[test]
fn a_value_without_a_written_type_is_not_reported() {
    let field = uses(
        "p/B.java",
        B,
        &with("    K k;\n\n    void f() {\n        for (String s : k) {}\n    }\n"),
    );
    no_finding(vec![
        ("var", vec![iterable(), adds("var k = new K(); for (String s : k) {}")]),
        ("var resource", vec![closeable(), adds("var k = new K(); try (k) {}")]),
        ("field", vec![iterable(), field]),
        ("lambda", vec![iterable(), adds("java.util.function.Consumer<K> c = k -> { for (String s : k) {} };")]),
        ("call", vec![iterable(), adds("for (String s : make()) {}")]),
        ("member", vec![iterable(), adds("for (String s : new K().all()) {}")]),
        ("array", vec![iterable(), adds("K[] ks = null; for (K k : ks) {}")]),
        ("other loop", vec![closeable(), adds("for (K k : new java.util.ArrayList<K>()) {}")]),
        ("wrong statement", vec![closeable(), adds("K k = new K();")]),
    ]);
}

#[test]
fn a_use_broken_on_one_side_or_on_one_side_only_is_not_reported() {
    let drops = |text: &str| file("p/B.java", B, text, B);
    let used = with("    void f() {\n        try (K k = new K()) {}\n    }\n");
    let abstract_k = class(
        "public abstract class K implements AutoCloseable",
        "public abstract class K",
        CLOSE,
    );
    no_finding(vec![
        ("same side", vec![closeable(), drops(&used)]),
        ("abstract", vec![abstract_k, adds(TRY_NEW)]),
        ("there before", vec![closeable(), same("p/B.java", &used)]),
        ("no use", vec![closeable(), adds("z = 2;")]),
    ]);
}
