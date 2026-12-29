//! A Java method whose parameters one side changes, and an `@Override` of it
//! with the old ones that the other side adds (bead yonk-1lp83.200).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// parameters and on the side that adds the `@Override`.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changes: String,
    adds: String,
}

/// The files of the bead's case.
const A: &str = "class A {\n    void run(int a) {}\n}\n";
const A_LONG: &str = "class A {\n    void run(long a) {}\n}\n";
const B: &str = "class B {}\n";
const B_SUB: &str =
    "class B {\n    static class S extends A {\n        @Override void run(int a) {}\n    }\n}\n";

/// The files of the other cases.
const K: &str = "package p;\n\npublic class K {\n    void run(int a) {\n    }\n}\n";
const U: &str = "package p;\n\npublic class U {\n}\n";
const SUB: &str =
    "package p;\n\npublic class U extends K {\n    @Override\n    void run(int a) {\n    }\n}\n";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that changes the parameters edits.
fn edits(path: &'static str, base: &str, changes: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: changes.into(),
        adds: base.into(),
    }
}

/// A file only the other side edits.
fn adds(path: &'static str, base: &str, adds: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: base.into(),
        adds: adds.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    edits(path, text, text)
}

/// `k` with `old` changed to `new` in `p/K.java`, `u` new in `p/U.java`.
fn case(k: &str, old: &str, new: &str, u: &str, more: Vec<File>) -> Vec<File> {
    let mut files = vec![
        edits("p/K.java", k, &replaced(k, old, new)),
        adds("p/U.java", "", u),
    ];
    files.extend(more);
    files
}

/// The bead's change with these texts.
fn long(k: &str, u: &str, more: Vec<File>) -> Vec<File> {
    case(k, "run(int a", "run(long a", u, more)
}

/// The parameters of `K.run` changed from `old` to `new`, overridden with
/// `sub`. `T` is a type parameter of `K`.
fn typed(old: &str, new: &str, sub: &str) -> Vec<File> {
    let with = |text: &str, params: &str| replaced(text, "int a", params);
    let k = replaced(K, "class K", "class K<T>");
    vec![
        edits("p/K.java", &with(&k, old), &with(&k, new)),
        adds("p/U.java", "", &with(SUB, sub)),
    ]
}

/// `K` with these methods.
fn class(methods: &[&str]) -> String {
    let methods: Vec<String> = methods
        .iter()
        .map(|m| format!("    {m} {{\n    }}\n"))
        .collect();
    format!("package p;\n\npublic class K {{\n{}}}\n", methods.join("\n"))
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
    let text = merge(&f.changes, &f.adds);
    assert_eq!(text, merge(&f.adds, &f.changes), "{name}");
    text
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

fn sides(f: &File, changer: MergeSide) -> (&str, &str) {
    match changer {
        MergeSide::Ours => (&f.changes, &f.adds),
        MergeSide::Theirs => (&f.adds, &f.changes),
    }
}

/// Every finding, of any kind, when `changer` changes the parameters.
fn findings(files: &[File], merged: &[String], changer: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, changer);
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

/// What a finding says: the supertype, its method's old and new parameters,
/// and where the override is.
type Want<'a> = (&'a str, &'a str, &'a str, &'a str);

const LONG: Want = ("K", "(int)", "(long)", "`U`");

fn finding(path: Option<&str>, changer: MergeSide, want: Want) -> Finding {
    let (_, c, a) = SIDES[usize::from(changer == MergeSide::Theirs)];
    let (up, old, new, place) = want;
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "run".into(),
        side: Some(changer),
        message: format!(
            "{c} changed the parameters of `{up}.run` from `{old}` to `{new}`, but {a} added an \
             `@Override` of it with `{old}` in {place}"
        ),
    }
}

/// Check git's merged text in both side orders: exactly this finding in the
/// second file, or none.
fn assert_found(name: &str, files: &[File], want: Option<Want>) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.changes, &f.adds, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for (side, ..) in SIDES {
        let want: Vec<Finding> = want
            .iter()
            .map(|w| finding(Some(files[1].path), side, *w))
            .collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} changed the parameters)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, None);
    }
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported_once() {
    let files = [edits("A.java", A, A_LONG), adds("B.java", B, B_SUB)];
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours changed the parameters of `A.run` from `(int)` to `(long)`, but theirs added \
             an `@Override` of it with `(int)` in `S`",
        ),
        (
            MergeSide::Theirs,
            "theirs changed the parameters of `A.run` from `(int)` to `(long)`, but ours added \
             an `@Override` of it with `(int)` in `S`",
        ),
    ] {
        let want = Finding {
            path: Some("B.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "run".into(),
            side: Some(side),
            message: message.into(),
        };
        let texts = [A_LONG.into(), B_SUB.into()];
        assert_eq!(findings(&files, &texts, side), [want]);
    }
    let want = ("A", "(int)", "(long)", "`S`");
    assert_found("git's merge", &files, Some(want));
}

#[test]
fn changed_types_or_number_are_reported() {
    for (old, new, before, after) in [
        ("int a", "long a", "(int)", "(long)"),
        ("int a", "Integer a", "(int)", "(Integer)"),
        ("int a", "int[] a", "(int)", "(int[])"),
        ("String a", "java.net.URI a", "(String)", "(URI)"),
        ("int a", "int a, String b", "(int)", "(int, String)"),
        ("int a, String b", "int a", "(int, String)", "(int)"),
        ("int a", "", "(int)", "()"),
        ("", "int a", "()", "(int)"),
        ("int a, long b", "long b, int a", "(int, long)", "(long, int)"),
    ] {
        let name = format!("{old} -> {new}");
        let want = ("K", before, after, "`U`");
        assert_found(&name, &typed(old, new, old), Some(want));
    }
}

#[test]
fn every_kind_of_subtype_is_reported() {
    let interface = "package p;\n\npublic interface K {\n    void run(int a);\n}\n";
    let implements = replaced(
        &replaced(SUB, "    void run", "    public void run"),
        "extends K",
        "implements K",
    );
    // Abstract, so that only the `@Override` is wrong.
    let implements = replaced(&implements, "public class", "public abstract class");
    let middle = same("p/M.java", "package p;\n\npublic class M extends K {\n}\n");
    let anonymous = "package p;\n\npublic class U {\n    K k = new K() {\n        @Override\n        void run(int a) {\n        }\n    };\n}\n";
    let by_m = replaced(SUB, "extends K", "extends M");
    for (name, files, place) in [
        ("interface", long(interface, &implements, vec![]), "`U`"),
        ("grandparent", long(K, &by_m, vec![middle]), "`U`"),
        ("anonymous", long(K, anonymous, vec![]), "an anonymous class"),
    ] {
        let want = ("K", "(int)", "(long)", place);
        assert_found(name, &files, Some(want));
    }
    // The class exists in base.
    let old = [
        edits("p/K.java", K, &replaced(K, "int", "long")),
        adds("p/U.java", U, SUB),
    ];
    assert_found("old class", &old, Some(LONG));
}

#[test]
fn one_changed_overload_is_reported() {
    let (int, long, char) = ("void run(int a)", "void run(long a)", "void run(char a)");
    for (name, base, changed) in [
        ("first", vec![int, char], vec![long, char]),
        ("last", vec![char, int], vec![char, long]),
        ("in another order", vec![int, char], vec![char, long]),
        ("other parameter name", vec![int, char], vec![long, "void run(char b)"]),
    ] {
        let files = [
            edits("p/K.java", &class(&base), &class(&changed)),
            adds("p/U.java", "", SUB),
        ];
        assert_found(name, &files, Some(LONG));
    }
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class K {\n    void run(int a) {\n    }\n}\n\nclass P {\n}\n";
    let sub = "\nclass U extends K {\n    @Override\n    void run(int a) {\n    }\n}\n";
    let f = File {
        adds: format!("{one}{sub}"),
        ..edits("X.java", one, &replaced(one, "int", "long"))
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        assert_eq!(
            check(java(), &f.base, ours, theirs, &text),
            [finding(None, side, LONG)]
        );
    }
}

#[test]
fn without_override_is_not_reported() {
    let plain = replaced(SUB, "    @Override\n", "");
    // Another method has the annotation.
    let other = replaced(
        &plain,
        "    void run",
        "    @Override\n    public String toString() {\n        return null;\n    }\n\n    void run",
    );
    let bead = replaced(B_SUB, "@Override ", "");
    no_finding(vec![
        ("without @Override", long(K, &plain, vec![])),
        ("on another method", long(K, &other, vec![])),
        (
            "the bead's case",
            vec![edits("A.java", A, A_LONG), adds("B.java", B, &bead)],
        ),
    ]);
}

#[test]
fn a_supertype_not_fully_known_is_not_reported() {
    let sub = |up: &str| long(K, &replaced(SUB, "extends K", up), vec![]);
    let k = |text: &str| long(&replaced(K, "public class K", text), SUB, vec![]);
    no_finding(vec![
        ("unseen interface", sub("extends K implements I")),
        ("JDK interface", sub("extends K implements java.io.Closeable")),
        ("unseen superclass", k("public class K extends G")),
        ("annotated superclass", k("@Data\npublic class K")),
    ]);
}

#[test]
fn generic_parameters_are_not_reported() {
    let (strings, ints) = ("java.util.List<String> a", "java.util.List<Integer> a");
    let mut own = typed("X a", "int a", "X a");
    for file in &mut own {
        for text in [&mut file.base, &mut file.changes, &mut file.adds] {
            *text = text.replace("void run", "<X> void run");
        }
    }
    no_finding(vec![
        ("from a type parameter", typed("T a", "int a", "String a")),
        ("to a type parameter", typed("int a", "T a", "int a")),
        ("beside a type parameter", typed("int a, T b", "long a, T b", "int a, String b")),
        ("type parameter of the method", own),
        ("other type arguments", typed(strings, ints, strings)),
        ("from type arguments", typed(strings, "int a", strings)),
        ("to type arguments", typed("int a", strings, "int a")),
        (
            "another generic type",
            typed(strings, "java.util.Set<String> a", strings),
        ),
        (
            "type arguments only in the override",
            typed("java.util.List a", "int a", strings),
        ),
    ]);
}

#[test]
fn types_written_in_another_way_are_not_reported() {
    for (old, new) in [
        ("String a", "java.lang.String a"),
        ("java.util.Map.Entry a", "Entry a"),
        ("int[] a", "int... a"),
        ("int a[]", "int[] a"),
        ("int a", "int b"),
        ("int a", "final int a"),
        ("int a", "@Foo int a"),
        ("int a", "int /* b */ a"),
        ("int a", "K<T> this, int a"),
    ] {
        let name = format!("{old} -> {new}");
        assert_found(&name, &typed(old, new, old), None);
        // With an overload that is really changed.
        let k = |params: &str, other: &str| {
            class(&[&format!("void run({params})"), &format!("void run({other} a, int b)")])
        };
        let files = [
            edits("p/K.java", &k(old, "int"), &k(new, "long")).generic(),
            adds("p/U.java", "", &replaced(SUB, "int a", old)),
        ];
        assert_found(&name, &files, None);
    }
}

impl File {
    /// With a type parameter `T` on `K`.
    fn generic(mut self) -> File {
        for text in [&mut self.base, &mut self.changes, &mut self.adds] {
            *text = replaced(text, "class K", "class K<T>");
        }
        self
    }
}

#[test]
fn a_method_left_to_override_is_not_reported() {
    let (int, long_a) = ("void run(int a)", "void run(long a)");
    let with = |base: &[&str], changed: &[&str]| {
        vec![
            edits("p/K.java", &class(base), &class(changed)),
            adds("p/U.java", "", SUB),
        ]
    };
    let g = replaced(K, "class K", "class G");
    let by_g = replaced(K, "class K", "class K extends G");
    let public = replaced(SUB, "    void run", "    public void run");
    no_finding(vec![
        ("overload added", with(&[int], &[long_a, int])),
        (
            "another overload changed",
            with(&[int, long_a], &[int, "void run(char a)"]),
        ),
        ("superclass has it", long(&by_g, SUB, vec![same("p/G.java", &g)])),
        (
            "moved to a superclass",
            vec![
                edits("p/K.java", K, &replaced(&by_g, "int", "long")),
                adds("p/U.java", "", SUB),
                edits("p/G.java", "", &g),
            ],
        ),
        (
            "another supertype has it",
            long(
                K,
                &replaced(&public, "extends K", "extends K implements I"),
                vec![same("p/I.java", "package p;\n\ninterface I {\n    void run(int a);\n}\n")],
            ),
        ),
    ]);
}

#[test]
fn an_unclear_case_is_not_reported() {
    let int = "void run(int a)";
    let two = class(&["void run(long a)", "void run(char a)"]);
    let with = |modifier: &str| replaced(K, "    void", &format!("    {modifier} void"));
    let other_package = replaced(SUB, "package p;", "package q;\n\nimport p.K;");
    let b_in = |path| vec![edits("a/A.java", A, A_LONG), adds(path, B, B_SUB)];
    let imports = format!("import p.A;\n\n{B_SUB}");
    no_finding(vec![
        (
            "two new overloads",
            vec![edits("p/K.java", &class(&[int]), &two), adds("p/U.java", "", SUB)],
        ),
        ("static", long(&with("static"), SUB, vec![])),
        ("private", long(&with("private"), SUB, vec![])),
        ("final", long(&with("final"), SUB, vec![])),
        (
            "package-private in another package",
            vec![
                edits("p/K.java", K, &replaced(K, "int", "long")),
                adds("q/U.java", "", &other_package),
            ],
        ),
        (
            "K declared twice",
            long(K, SUB, vec![same("q/K.java", "package q;\n\nclass K {\n}\n")]),
        ),
        (
            "another Override",
            long(
                K,
                SUB,
                vec![same("p/Override.java", "package p;\n\n@interface Override {\n}\n")],
            ),
        ),
        ("default packages of two directories", b_in("b/B.java")),
        (
            "only one file has a package",
            long(K, &replaced(SUB, "package p;\n\n", ""), vec![]),
        ),
        (
            "import into the default package",
            vec![edits("A.java", A, A_LONG), adds("B.java", B, &imports)],
        ),
    ]);
    // The control: the default package of one directory.
    let want = ("A", "(int)", "(long)", "`S`");
    assert_found("one directory", &b_in("a/B.java"), Some(want));
}

/// It may declare `K` too.
#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let opaque = "package p;\n\nclass K {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    let files = long(K, SUB, vec![same("p/O.java", opaque)]);
    let texts = [replaced(K, "int", "long"), SUB.into(), opaque.into()];
    for (side, ..) in SIDES {
        assert_eq!(findings(&files, &texts, side), []);
        assert_eq!(findings(&files[..2], &texts[..2], side).len(), 1);
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let changed = replaced(K, "int", "long");
    let other = replaced(SUB, "class U", "class C");
    let new_in_both = File {
        changes: SUB.into(),
        ..adds("p/U.java", "", SUB)
    };
    let changed_in_both = File {
        adds: changed.clone(),
        ..edits("p/K.java", K, &changed)
    };
    no_finding(vec![
        ("changed alone", vec![edits("p/K.java", K, &changed)]),
        (
            "added alone",
            vec![same("p/K.java", K), adds("p/U.java", "", SUB)],
        ),
        (
            "one side did both",
            vec![
                edits("p/K.java", K, &changed),
                edits("p/U.java", "", SUB),
                adds("p/P.java", "", &replaced(&other, "extends K ", "")),
            ],
        ),
        (
            "both changed the parameters",
            vec![changed_in_both, adds("p/U.java", "", SUB)],
        ),
        (
            "both added the override",
            vec![edits("p/K.java", K, &changed), new_in_both],
        ),
        (
            "the override was in base",
            vec![edits("p/K.java", K, &changed), same("p/U.java", SUB)],
        ),
        (
            "the same break in base",
            vec![
                same("p/K.java", &changed),
                same("p/C.java", &other),
                adds("p/U.java", "", SUB),
            ],
        ),
        (
            "the changer left its own @Override",
            long(K, SUB, vec![same("p/C.java", &other)]),
        ),
    ]);
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = long(K, SUB, vec![]);
    let changed = replaced(K, "int", "long");
    for (side, ..) in SIDES {
        for texts in [
            [changed.clone(), replaced(SUB, "int", "long")],
            [changed.clone(), replaced(SUB, "    @Override\n", "")],
            [K.to_string(), SUB.into()],
            // Wrong, but no longer what either side wrote.
            [changed.clone(), replaced(SUB, "int", "short")],
            [replaced(K, "int", "short"), SUB.into()],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}
