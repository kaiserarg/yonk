//! A Java type one side makes `sealed` with a `permits` list, and a subtype the
//! other side adds that the list does not name (bead yonk-1lp83.94).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that seals the type
/// and on the side that adds the subtype.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    sealed: String,
    subtype: String,
}

const K: &str = "src/main/java/p/K.java";
const U: &str = "src/main/java/p/U.java";

/// The case of the bead.
const K_BASE: &str = "package p;\n\ninterface K {}\n\nfinal class A implements K {}\n";
const K_SEALED: &str =
    "package p;\n\nsealed interface K permits A {}\n\nfinal class A implements K {}\n";
const U_BASE: &str = "package p;\n\nclass U {\n}\n";
const U_NEW: &str = "package p;\n\nfinal class U implements K {\n}\n";

fn file(path: &'static str, base: &str, sealed: &str, subtype: &str) -> File {
    File {
        path,
        base: base.into(),
        sealed: sealed.into(),
        subtype: subtype.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `K.java`, which one side changes from `base` to `sealed`.
fn k(base: &str, sealed: &str) -> File {
    file(K, base, sealed, base)
}

/// `U.java`, which the other side adds.
fn u(text: &str) -> File {
    file(U, "", "", text)
}

/// The bead's `K.java` and this new `U.java`.
fn bead_k_and(text: &str) -> Vec<File> {
    vec![k(K_BASE, K_SEALED), u(text)]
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
    let text = merge(&f.sealed, &f.subtype);
    assert_eq!(text, merge(&f.subtype, &f.sealed), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.sealed, &f.subtype),
        MergeSide::Theirs => (&f.subtype, &f.sealed),
    }
}

/// The findings when `side` seals the type.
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
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind == FindingKind::BrokenReference);
    found
}

/// The findings on git's merged text when ours seals the type. The other side
/// order must give the same with the sides swapped.
fn found(name: &str, files: &[File]) -> Vec<Finding> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.sealed, &f.subtype, m] {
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

/// Exactly one finding on `K`, in `path`, whose message ends in `tail`.
fn assert_found(name: &str, files: &[File], path: &str, tail: &str) {
    let found = found(name, files);
    let [f] = found.as_slice() else {
        panic!("{name}: not one finding: {found:#?}");
    };
    assert_eq!(f.path.as_deref(), Some(path), "{name}");
    assert_eq!(f.symbol, "K", "{name}");
    assert_eq!(f.side, Some(MergeSide::Ours), "{name}");
    assert!(f.message.ends_with(tail), "{name}: {}", f.message);
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_eq!(found(name, &files), [], "{name}");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = [k(K_BASE, K_SEALED), file(U, U_BASE, U_BASE, U_NEW)];
    let want = Finding {
        path: Some(U.into()),
        kind: FindingKind::BrokenReference,
        symbol: "K".into(),
        side: Some(MergeSide::Ours),
        message: "`K` became `sealed` in ours and permits only `A`, but class `U` from theirs implements it (line 3)".into(),
    };
    assert_eq!(found("bead", &files), [want]);
}

#[test]
fn every_kind_of_new_subtype_is_reported() {
    let class_k = [K_BASE, K_SEALED].map(|t| {
        t.replace("interface K", "class K")
            .replace("implements K", "extends K")
    });
    let [base, sealed] = &class_k;
    assert_found(
        "sealed class",
        &[
            k(base, sealed),
            u("package p;\n\nfinal class U extends K {}\n"),
        ],
        U,
        "class `U` from theirs extends it (line 3)",
    );
    for (name, text, tail) in [
        (
            "interface",
            "package p;\n\nnon-sealed interface U extends K {}\n",
            "interface `U` from theirs extends it (line 3)",
        ),
        (
            "record",
            "package p;\n\nrecord U(int x) implements K {}\n",
            "record `U` from theirs implements it (line 3)",
        ),
        (
            "enum",
            "package p;\n\nenum U implements K { X }\n",
            "enum `U` from theirs implements it (line 3)",
        ),
        (
            "unseen interface beside it",
            "package p;\n\nfinal class U implements K, Comparable<U> {\n    public int compareTo(U o) { return 0; }\n}\n",
            "class `U` from theirs implements it (line 3)",
        ),
        (
            "later line",
            "package p;\n\nfinal class U\n    implements\n        Runnable,\n        K {\n    public void run() {}\n}\n",
            "class `U` from theirs implements it (line 6)",
        ),
        (
            "annotated",
            "package p;\n\n@Deprecated\nfinal class U implements K {}\n",
            "class `U` from theirs implements it (line 4)",
        ),
        (
            "nested in a class whose supertypes are seen",
            "package p;\n\nclass O implements java.io.Serializable {\n    static final class U implements K {}\n}\n",
            "class `U` from theirs implements it (line 4)",
        ),
    ] {
        assert_found(name, &bead_k_and(text), U, tail);
    }
}

#[test]
fn a_subtype_in_another_package_is_reported() {
    let path = "src/main/java/q/U.java";
    let text = "package q;\n\nimport p.K;\n\nfinal class U implements K {}\n";
    let [base, sealed] = [K_BASE, K_SEALED].map(|t| t.replace("interface K", "interface K "));
    let files = [k(&base, &sealed), file(path, "", "", text)];
    assert_found("import", &files, path, "(line 5)");
}

#[test]
fn a_generic_type_is_reported() {
    let [base, sealed] = [K_BASE, K_SEALED].map(|t| {
        t.replace("interface K", "interface K<T>")
            .replace("implements K", "implements K<String>")
    });
    let new = U_NEW.replace("implements K", "implements K<String>");
    assert_found("generic", &[k(&base, &sealed), u(&new)], U, "(line 3)");
}

#[test]
fn every_permitted_type_is_named() {
    let [base, sealed] =
        [K_BASE, K_SEALED].map(|t| format!("{t}\nfinal class B implements K {{}}\n"));
    let sealed = sealed.replace("permits A", "permits p.A, B");
    let found = found("two permitted", &[k(&base, &sealed), u(U_NEW)]);
    let messages: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        messages,
        ["`K` became `sealed` in ours and permits only `A`, `B`, but class `U` from theirs implements it (line 3)"]
    );
}

/// One file, with and without a path, as the merge driver checks it.
#[test]
fn both_types_in_one_file_are_reported() {
    let base = format!("{K_BASE}\nclass P {{\n    void one() {{}}\n}}\n");
    let f = File {
        path: K,
        sealed: base.replace("interface K", "sealed interface K permits A"),
        subtype: format!("{base}\nfinal class U implements K {{}}\n"),
        base,
    };
    let files = std::slice::from_ref(&f);
    assert_found("one file", files, K, "(line 11)");

    let merged = merged("one file", &f);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (ours, theirs) = sides(&f, side);
        let mut want = findings(files, std::slice::from_ref(&merged), side);
        want[0].path = None;
        assert_eq!(check(java(), &f.base, ours, theirs, &merged), want);
    }
}

#[test]
fn a_type_sealed_without_permits_is_not_reported() {
    let base = format!("{K_BASE}\nclass P {{\n    void one() {{}}\n}}\n");
    let own_file = File {
        path: K,
        sealed: base.replace("interface K", "sealed interface K"),
        subtype: format!("{base}\nfinal class U implements K {{}}\n"),
        base,
    };
    let sealed = K_SEALED.replace(" permits A", "");
    no_finding(vec![
        ("own file", vec![own_file]),
        ("another file", vec![k(K_BASE, &sealed), u(U_NEW)]),
    ]);
}

#[test]
fn a_class_the_merged_permits_names_is_not_reported() {
    let files = bead_k_and(U_NEW);
    let check = |list: &str| {
        let text = K_SEALED.replace("permits A", &format!("permits {list}"));
        in_both_orders(list, &files, &[text, U_NEW.into()])
    };
    assert_eq!(check("A").len(), 1);
    for list in ["A, U", "A, p.U", "U, A"] {
        assert_eq!(check(list), [], "{list}");
    }
    // The side that sealed the type already names the class.
    let sealed = K_SEALED.replace("permits A", "permits A, U");
    let known = "package p;\n\nfinal class U implements K {}\n";
    let mut added = u(U_NEW);
    added.path = "src/main/java/p/V.java";
    added.subtype = "package p;\n\nclass V {}\n".into();
    no_finding(vec![(
        "named by the sealing side",
        vec![k(K_BASE, &sealed), same(U, known), added],
    )]);
}

#[test]
fn a_name_that_may_be_another_type_is_not_reported() {
    let with = |extra: File| {
        let mut files = bead_k_and(U_NEW);
        files.push(extra);
        files
    };
    let elsewhere = |path, text: &str| vec![k(K_BASE, K_SEALED), file(path, "", "", text)];
    no_finding(vec![
        (
            "import of another K",
            bead_k_and("package p;\n\nimport q.K;\n\nfinal class U implements K {}\n"),
        ),
        (
            "written path",
            bead_k_and("package p;\n\nfinal class U implements q.K {}\n"),
        ),
        (
            "declared twice",
            with(same(
                "src/main/java/q/K.java",
                "package q;\n\ninterface K {}\n",
            )),
        ),
        (
            "nested K",
            bead_k_and("package p;\n\nclass O {\n    interface K {}\n    static final class U implements K {}\n}\n"),
        ),
        (
            "type parameter",
            bead_k_and("package p;\n\nclass O<K> {\n    final class U implements K {}\n}\n"),
        ),
        (
            "unseen type around it",
            bead_k_and("package p;\n\nclass O extends Unseen {\n    static final class U implements K {}\n}\n"),
        ),
        (
            "unseen type further out",
            bead_k_and("package p;\n\nclass O extends Unseen {\n    static class M {\n        static final class U implements K {}\n    }\n}\n"),
        ),
        (
            "other package",
            elsewhere("src/main/java/q/U.java", "package q;\n\nfinal class U implements K {}\n"),
        ),
        (
            "glob import",
            elsewhere(
                "src/main/java/q/U.java",
                "package q;\n\nimport p.*;\n\nfinal class U implements K {}\n",
            ),
        ),
        ("other source tree", elsewhere("other/src/main/java/p/U.java", U_NEW)),
        ("no package", elsewhere(U, "final class U implements K {}\n")),
    ]);
}

#[test]
fn a_type_an_unreadable_file_may_declare_is_not_reported() {
    for (text, want) in [
        ("package p; interface K { void (; }", 0),
        ("package p; class K { void (; }", 0),
        ("package p; interface J { void (; }", 1),
    ] {
        let mut files = bead_k_and(U_NEW);
        files.push(same("src/main/java/p/Broken.java", text));
        let merged = [K_SEALED, U_NEW, text].map(String::from);
        let found = in_both_orders(text, &files, &merged);
        assert_eq!(found.len(), want, "{text}: {found:#?}");
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let old = same(
        "src/main/java/p/Old.java",
        "package p;\n\nfinal class Old implements K {}\n",
    );
    let mut left_out = bead_k_and(U_NEW);
    left_out.push(old);
    let both = file(K, K_BASE, K_SEALED, K_SEALED);
    let was = file(
        K,
        K_SEALED,
        &K_SEALED.replace("permits A", "permits A, B"),
        K_SEALED,
    );
    no_finding(vec![
        ("the sealing side left a subtype out", left_out),
        ("both sides sealed it", vec![both, u(U_NEW)]),
        ("sealed before", vec![was, u(U_NEW)]),
        (
            "an old subtype the sealing side broke",
            vec![
                k(K_BASE, K_SEALED),
                file(U, U_NEW, U_NEW, &format!("{U_NEW}// x\n")),
            ],
        ),
    ]);
}

#[test]
fn another_change_to_the_type_is_not_reported() {
    let public = K_BASE.replace("interface K", "public interface K");
    let base = "package p;\n\nclass K {}\n";
    let new = "package p;\n\nfinal class U extends K {}\n";
    no_finding(vec![
        ("public", vec![k(K_BASE, &public), u(U_NEW)]),
        (
            "a comment that says permits",
            vec![k(K_BASE, &format!("{K_BASE}// permits A\n")), u(U_NEW)],
        ),
        (
            "non-sealed",
            vec![
                k(base, &base.replace("class K", "non-sealed class K")),
                u(new),
            ],
        ),
        (
            "no subtype added",
            vec![
                k(K_BASE, K_SEALED),
                file(
                    U,
                    U_BASE,
                    U_BASE,
                    &U_BASE.replace("class U", "final class U"),
                ),
            ],
        ),
    ]);
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    let files = bead_k_and(U_NEW);
    let broken = format!("{U_NEW}class {{\n");
    assert_eq!(
        in_both_orders("broken", &files, &[K_SEALED.into(), broken]),
        []
    );
}
