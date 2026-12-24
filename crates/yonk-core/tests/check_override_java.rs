//! A method one side removes from a Java class or interface, and an
//! `@Override` of it that the other side adds (bead yonk-8316d).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that removes the
/// method and on the side that adds the `@Override`.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removes: String,
    adds: String,
}

const RUN: &str = "    public void run() {\n    }\n";
/// The files of the bead's case.
const K: &str = "package p;\n\npublic class K {\n    public void run() {\n    }\n}\n";
const B: &str =
    "package p;\n\npublic class B extends K {\n    @Override\n    public void run() {\n    }\n}\n";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file one side takes `method` out of.
fn removes(path: &'static str, base: &str, method: &str) -> File {
    edits(path, base, &replaced(base, method, ""))
}

/// A file only the side that removes the method changes.
fn edits(path: &'static str, base: &str, removes: &str) -> File {
    File {
        path,
        base: base.into(),
        removes: removes.into(),
        adds: base.into(),
    }
}

/// A file the other side adds.
fn new(path: &'static str, text: &str) -> File {
    File {
        path,
        base: String::new(),
        removes: String::new(),
        adds: text.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    edits(path, text, text)
}

/// The bead's case with these texts of `p/K.java` and `p/B.java`, plus `more`.
fn case(k: &str, method: &str, b: &str, more: Vec<File>) -> Vec<File> {
    let mut files = vec![removes("p/K.java", k, method), new("p/B.java", b)];
    files.extend(more);
    files
}

/// `K` and `B` with `params` as the parameters of each `run`.
fn with_params(k: &str, b: &str) -> [String; 2] {
    [
        replaced(K, "run()", &format!("run({k})")),
        replaced(B, "run()", &format!("run({b})")),
    ]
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
    let text = merge(&f.removes, &f.adds);
    assert_eq!(text, merge(&f.adds, &f.removes), "{name}");
    text
}

fn sides(f: &File, remover: MergeSide) -> (&str, &str) {
    match remover {
        MergeSide::Ours => (&f.removes, &f.adds),
        MergeSide::Theirs => (&f.adds, &f.removes),
    }
}

/// Every finding, of any kind, when `remover` removes the method.
fn findings(files: &[File], merged: &[String], remover: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, remover);
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

fn finding(path: Option<&str>, remover: MergeSide, method: &str, place: &str) -> Finding {
    let (_, r, a) = SIDES[usize::from(remover == MergeSide::Theirs)];
    let name = method.rsplit('.').next().unwrap();
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: name.into(),
        side: Some(remover),
        message: format!("{r} removed `{method}`, but {a} added an `@Override` of it in {place}"),
    }
}

/// Check git's merged text in both side orders: exactly one finding for each
/// path, removed method and place of the `@Override`.
fn assert_found(name: &str, files: &[File], want: &[(&str, &str, &str)]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.removes, &f.adds, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for (side, ..) in SIDES {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, method, place)| finding(Some(path), side, method, place))
            .collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} removed the method)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported_once() {
    let files = case(K, RUN, B, vec![]);
    let merged = ["package p;\n\npublic class K {\n}\n".to_string(), B.into()];
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours removed `K.run`, but theirs added an `@Override` of it in `B`",
        ),
        (
            MergeSide::Theirs,
            "theirs removed `K.run`, but ours added an `@Override` of it in `B`",
        ),
    ] {
        let want = Finding {
            path: Some("p/B.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "run".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn an_override_without_its_target_is_reported_once() {
    let bead = |k: &str, method: &str, b: &str| case(k, method, b, vec![]);
    let interface = "package p;\n\npublic interface K {\n    void run();\n}\n";
    let implements = replaced(B, "extends K", "implements K");
    let int = "    public void run(int x) {\n    }\n";
    let two = replaced(K, RUN, &format!("{RUN}\n{int}"));
    let generic = replaced(
        &replaced(K, "class K", "class K<T>"),
        "run()",
        "run(T x, java.util.List<T> y)",
    );
    let of_string = replaced(
        &replaced(B, "extends K", "extends K<String>"),
        "run()",
        "run(String x, java.util.List<String> y)",
    );
    let anonymous = "package p;\n\npublic class B {\n    K k = new K() {\n        @Override\n        public void run() {\n        }\n    };\n}\n";
    let both = replaced(B, "    @Override", &format!("    @Override\n{int}\n    @Override"));
    let b = [("p/B.java", "K.run", "`B`")];
    for (name, files) in [
        ("interface", bead(interface, "    void run();\n", &implements)),
        (
            "record",
            bead(
                interface,
                "    void run();\n",
                &replaced(&implements, "class B", "record B(int x)"),
            ),
        ),
        (
            "interface that extends it",
            bead(
                interface,
                "    void run();\n",
                "package p;\n\npublic interface B extends K {\n    @Override\n    void run();\n}\n",
            ),
        ),
        (
            "class between them",
            case(
                K,
                RUN,
                &replaced(B, "extends K", "extends M"),
                vec![same("p/M.java", "package p;\n\npublic class M extends K {\n}\n")],
            ),
        ),
        ("overload left", bead(&two, RUN, B)),
        (
            "both overloads",
            bead(&two, &format!("{RUN}\n{int}"), &both),
        ),
        (
            "generic class",
            bead(
                &generic,
                "    public void run(T x, java.util.List<T> y) {\n    }\n",
                &of_string,
            ),
        ),
        (
            "written java.lang.Override",
            bead(K, RUN, &replaced(B, "@Override", "@java.lang.Override")),
        ),
        (
            "package-private method",
            bead(
                &replaced(K, "public void", "void"),
                "    void run() {\n    }\n",
                B,
            ),
        ),
        (
            "renamed",
            vec![
                edits("p/K.java", K, &replaced(K, "run()", "start()")),
                new("p/B.java", B),
            ],
        ),
        (
            "old class",
            vec![
                removes("p/K.java", K, RUN),
                File {
                    path: "p/B.java",
                    base: replaced(B, &format!("    @Override\n{RUN}"), ""),
                    removes: replaced(B, &format!("    @Override\n{RUN}"), ""),
                    adds: B.into(),
                },
            ],
        ),
    ] {
        assert_found(name, &files, &b);
    }
    assert_found(
        "anonymous class",
        &bead(&two, RUN, anonymous),
        &[("p/B.java", "K.run", "an anonymous class")],
    );
    let imports = replaced(B, "package p;", "package q;\n\nimport p.K;");
    assert_found(
        "import",
        &[removes("p/K.java", K, RUN), new("q/B.java", &imports)],
        &[("q/B.java", "K.run", "`B`")],
    );
}

/// When no definition of the name is left, the name-only check already reports
/// the `run` in the body of an anonymous class. It is not reported twice.
#[test]
fn an_override_another_check_reports_is_not_repeated() {
    let anonymous = "package p;\n\npublic class B {\n    K k = new K() {\n        @Override\n        public void run() {\n        }\n    };\n}\n";
    let files = case(K, RUN, anonymous, vec![]);
    let merged: Vec<String> = files.iter().map(|f| merged("anonymous", f)).collect();
    for (side, ..) in SIDES {
        let found = findings(&files, &merged, side);
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.path.as_deref(), f.kind, f.symbol.as_str(), f.side))
            .collect();
        let kind = FindingKind::BrokenReference;
        assert_eq!(got, [(Some("p/B.java"), kind, "run", Some(side))]);
    }
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class K {\n    void run() {\n    }\n}\n\nclass P {\n}\n";
    let b = "\nclass B extends K {\n    @Override\n    void run() {\n    }\n}\n";
    let f = File {
        adds: format!("{one}{b}"),
        ..removes("X.java", one, "    void run() {\n    }\n")
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        assert_eq!(
            check(java(), &f.base, ours, theirs, &text),
            [finding(None, side, "K.run", "`B`")]
        );
    }
}

#[test]
fn a_method_another_supertype_declares_is_not_reported() {
    let other = "package p;\n\npublic interface I {\n    void run();\n}\n";
    let grandparent = "package p;\n\npublic class G {\n    public void run() {\n    }\n}\n";
    let extends = replaced(K, "class K", "class K extends G");
    no_finding(vec![
        (
            "interface",
            case(
                K,
                RUN,
                &replaced(B, "extends K", "extends K implements I"),
                vec![same("p/I.java", other)],
            ),
        ),
        (
            "grandparent",
            case(&extends, RUN, B, vec![same("p/G.java", grandparent)]),
        ),
        (
            "moved up to a new superclass",
            vec![
                edits("p/K.java", K, &replaced(&extends, RUN, "")),
                edits("p/G.java", "", grandparent),
                new("p/B.java", B),
            ],
        ),
    ]);
}

#[test]
fn a_supertype_the_merge_does_not_show_is_not_reported() {
    let unseen = |b: &str| case(K, RUN, &replaced(B, "extends K", b), vec![]);
    no_finding(vec![
        ("interface", unseen("extends K implements Runnable")),
        (
            "marker interface",
            unseen("extends K implements java.io.Serializable"),
        ),
        ("superclass", unseen("extends Unseen")),
        (
            "superclass of the superclass",
            case(
                &replaced(K, "class K", "class K extends Unseen"),
                RUN,
                B,
                vec![],
            ),
        ),
        (
            "superclass of the type around it",
            case(
                K,
                RUN,
                "package p;\n\nclass Q extends Unseen {\n    class B extends K {\n        @Override\n        public void run() {\n        }\n    }\n}\n",
                vec![],
            ),
        ),
    ]);
}

#[test]
fn a_method_every_object_has_is_not_reported() {
    let methods = [
        "String toString()",
        "boolean equals(Object o)",
        "int hashCode()",
    ];
    no_finding(
        methods
            .map(|m| {
                let sub = |text: &str| replaced(text, "void run()", m);
                let files = case(&sub(K), &sub(RUN), &sub(B), vec![]);
                (m, files)
            })
            .into(),
    );
    let i = "package p;\n\npublic interface K {\n    String name();\n}\n";
    let e = "package p;\n\npublic enum B implements K {\n    X;\n\n    @Override\n    public String name() {\n        return null;\n    }\n}\n";
    no_finding(vec![(
        "method of every enum",
        case(i, "    String name();\n", e, vec![]),
    )]);
}

#[test]
fn an_overload_that_may_match_is_not_reported() {
    let long = "    public void run(long x) {\n    }\n";
    for (left, b) in [
        ("String x", "java.lang.String x"),
        ("java.util.Map.Entry x", "Entry<String, String> x"),
        ("T x", "String x"),
        ("T x", "String[] x"),
        ("int[] x", "int... x"),
        ("int x[]", "int[] x"),
        ("final int x", "@Foo int x"),
    ] {
        let [k, b] = with_params(left, b);
        let k = replaced(&k, "class K", "class K<T>");
        let k = replaced(&k, "    public", &format!("{long}\n    public"));
        // The side removed another overload.
        assert_found(left, &case(&k, long, &b, vec![]), &[]);
    }
    // The control: these surely differ from the overload left.
    for (left, b) in [
        ("int x", "long x"),
        ("int x, int y", "long x"),
        ("long[] x", "long x"),
        ("T x", "long x"),
    ] {
        let [k, b] = with_params(left, b);
        let k = replaced(&k, "class K", "class K<T>");
        let k = replaced(&k, "    public", &format!("{long}\n    public"));
        let want = [("p/B.java", "K.run", "`B`")];
        assert_found(left, &case(&k, long, &b, vec![]), &want);
    }
}

#[test]
fn an_unclear_type_is_not_reported() {
    let field = replaced(K, "class K {\n", "class K {\n    @Delegate\n    Object o;\n\n");
    let interface = "package p;\n\npublic interface K {\n    int run();\n}\n";
    let trees = |k: &'static str, b: &'static str| vec![removes(k, K, RUN), new(b, B)];
    no_finding(vec![
        (
            "K declared twice",
            case(K, RUN, B, vec![same("q/K.java", "package q;\n\nclass K {\n}\n")]),
        ),
        (
            "written path",
            case(K, RUN, &replaced(B, "extends K", "extends other.K"), vec![]),
        ),
        (
            "import of another K",
            case(K, RUN, &replaced(B, "p;", "p;\n\nimport other.K;"), vec![]),
        ),
        (
            "other package",
            case(K, RUN, &replaced(B, "package p;", "package q;"), vec![]),
        ),
        (
            "K is a type parameter",
            case(
                K,
                RUN,
                &format!("{B}\nclass G<K> {{\n}}\n"),
                vec![],
            ),
        ),
        ("other source tree", trees("a/src/p/K.java", "b/src/p/B.java")),
        (
            "@Data",
            case(&replaced(K, "public class", "@Data\npublic class"), RUN, B, vec![]),
        ),
        ("annotated field", case(&field, RUN, B, vec![])),
        (
            "record accessor",
            case(
                interface,
                "    int run();\n",
                "package p;\n\npublic record B(int run) implements K {\n    @Override\n    public int run() {\n        return 1;\n    }\n}\n",
                vec![],
            ),
        ),
        (
            "body of an enum constant",
            case(
                // With an overload left, no other check reports it.
 &replaced(interface, "int run();", "void run();\n    void run(int x);"),
                "    void run();\n",
                "package p;\n\npublic enum B implements K {\n    X {\n        @Override\n        public void run() {\n        }\n    }\n}\n",
                vec![],
            ),
        ),
        (
            "member of the type of an object",
            case(
                &replaced(K, RUN, &format!("{RUN}\n    public void run(int x) {{\n    }}\n")),
                RUN,
                "package p;\n\nclass B {\n    Object o = q.new K() {\n        @Override\n        public void run() {\n        }\n    };\n}\n",
                vec![],
            ),
        ),
        (
            "cyclic supertypes",
            case(
                &replaced(K, "class K", "class K extends L"),
                RUN,
                B,
                vec![same("p/L.java", "package p;\n\nclass L extends K {\n}\n")],
            ),
        ),
        (
            "another Override",
            case(K, RUN, B, vec![same("p/Override.java", "package p;\n\n@interface Override {\n}\n")]),
        ),
        (
            "import of another Override",
            case(K, RUN, &replaced(B, "p;", "p;\n\nimport other.Override;"), vec![]),
        ),
        (
            "static method",
            case(
                &replaced(K, "public void", "public static void"),
                "    public static void run() {\n    }\n",
                B,
                vec![],
            ),
        ),
        (
            "changed parameters",
            vec![
                edits("p/K.java", K, &replaced(K, "run()", "run(int x)")),
                new("p/B.java", B),
            ],
        ),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let files = case(K, RUN, B, vec![]);
    let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
    let broken = format!("{B}\nclass Broken {{ void (\n");
    assert!(parse_entities(java(), &broken).is_err());
    // It may declare K too.
    let opaque = "package p;\n\nclass K {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    let mut more = files.clone();
    more.push(same("p/O.java", opaque));
    for (side, ..) in SIDES {
        assert_eq!(findings(&files, &clean, side).len(), 1);
        let texts = [clean[0].clone(), broken.clone()];
        assert_eq!(findings(&files, &texts, side), []);
        let texts = [clean[0].clone(), clean[1].clone(), opaque.into()];
        assert_eq!(findings(&more, &texts, side), []);
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let gone = replaced(K, RUN, "");
    let plain = replaced(B, "    @Override\n", "");
    let other = replaced(B, "class B", "class C");
    let both = |path, text: &str| File {
        removes: text.into(),
        ..new(path, text)
    };
    no_finding(vec![
        ("removal only", vec![removes("p/K.java", K, RUN)]),
        ("@Override only", vec![same("p/K.java", K), new("p/B.java", B)]),
        ("without @Override", case(K, RUN, &plain, vec![])),
        (
            "the same @Override in base",
            vec![removes("p/K.java", K, RUN), same("p/B.java", B)],
        ),
        (
            "the same break in base",
            vec![same("p/K.java", &gone), same("p/C.java", &other), new("p/B.java", B)],
        ),
        (
            "the remover left its own @Override",
            case(K, RUN, B, vec![same("p/C.java", &other)]),
        ),
        (
            "both added the @Override",
            vec![removes("p/K.java", K, RUN), both("p/B.java", B)],
        ),
        (
            "one side did both",
            vec![
                removes("p/K.java", K, RUN),
                edits("p/B.java", "", B),
                new("p/P.java", "package p;\n\nclass P {\n}\n"),
            ],
        ),
        (
            "both removed it",
            vec![
                File {
                    adds: gone.clone(),
                    ..removes("p/K.java", K, RUN)
                },
                new("p/B.java", B),
            ],
        ),
    ]);
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = case(K, RUN, B, vec![]);
    let gone = replaced(K, RUN, "");
    let plain = replaced(B, "    @Override\n", "");
    for (side, ..) in SIDES {
        for texts in [[K.to_string(), B.into()], [gone.clone(), plain.clone()]] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}
