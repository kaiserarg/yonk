//! A Java method whose return type one side changes, and an `@Override` of it
//! with the old type that the other side adds (bead yonk-1lp83.140).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// return type and on the side that adds the `@Override`.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changes: String,
    adds: String,
}

/// The files of the bead's case.
const K: &str = "package p;\n\npublic class K {\n    int size() {\n        return 1;\n    }\n}\n";
const U: &str = "package p;\n\npublic class U {\n}\n";
const SUB: &str = "package p;\n\npublic class U extends K {\n    @Override\n    int size() {\n        return 2;\n    }\n}\n";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that changes the return type edits.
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
    case(k, "int size(", "long size(", u, more)
}

/// `K.size` changed from `old` to `new`, overridden with `sub`.
fn typed(old: &str, new: &str, sub: &str) -> Vec<File> {
    let with = |text: &str, ty: &str| {
        let text = replaced(text, "int size()", &format!("{ty} size()"));
        let from = text.find("        return").unwrap();
        let to = text.find("    }\n").unwrap();
        format!("{}        throw e;\n{}", &text[..from], &text[to..])
    };
    vec![
        edits("p/K.java", &with(K, old), &with(K, new)),
        adds("p/U.java", "", &with(SUB, sub)),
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

/// Every finding, of any kind, when `changer` changes the return type.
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

/// What a finding says: the supertype, its method's old and new return type,
/// that of the override, and where the override is.
type Want<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str);

const BEAD: Want = ("K", "int", "long", "int", "`U`");

fn finding(path: Option<&str>, changer: MergeSide, want: Want) -> Finding {
    let (_, c, a) = SIDES[usize::from(changer == MergeSide::Theirs)];
    let (up, old, new, returns, place) = want;
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "size".into(),
        side: Some(changer),
        message: format!(
            "{c} changed the return type of `{up}.size` from `{old}` to `{new}`, but {a} added \
             an `@Override` of it that returns `{returns}` in {place}"
        ),
    }
}

/// Check git's merged text in both side orders: exactly this finding in
/// `p/U.java`, or none.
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
            .map(|w| finding(Some("p/U.java"), side, *w))
            .collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} changed the return type)");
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
    let changed = replaced(K, "int", "long");
    let files = [edits("p/K.java", K, &changed), adds("p/U.java", U, SUB)];
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours changed the return type of `K.size` from `int` to `long`, but theirs added an \
             `@Override` of it that returns `int` in `U`",
        ),
        (
            MergeSide::Theirs,
            "theirs changed the return type of `K.size` from `int` to `long`, but ours added an \
             `@Override` of it that returns `int` in `U`",
        ),
    ] {
        let want = Finding {
            path: Some("p/U.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "size".into(),
            side: Some(side),
            message: message.into(),
        };
        let texts = [changed.clone(), SUB.into()];
        assert_eq!(findings(&files, &texts, side), [want]);
    }
    assert_found("git's merge", &files, Some(BEAD));
}

#[test]
fn a_type_that_must_be_equal_is_reported() {
    for (old, new, sub) in [
        ("void", "int", "void"),
        ("int", "void", "int"),
        ("int", "Integer", "int"),
        ("Number", "int", "Integer"),
        ("int", "int[]", "int"),
        ("int[]", "int", "int[]"),
        ("java.util.List<String>", "boolean", "java.util.List<String>"),
    ] {
        let name = format!("{old} -> {new}");
        let simple = |ty| if ty == "java.util.List<String>" { "List" } else { ty };
        let want = ("K", simple(old), new, simple(sub), "`U`");
        assert_found(&name, &typed(old, new, sub), Some(want));
    }
}

#[test]
fn every_kind_of_subtype_is_reported() {
    let interface = "package p;\n\npublic interface K {\n    int size();\n}\n";
    let public = replaced(SUB, "    int size", "    public int size");
    let implements = replaced(&public, "extends K", "implements K");
    let middle = same("p/M.java", "package p;\n\npublic class M extends K {\n}\n");
    let anonymous = "package p;\n\npublic class U {\n    K k = new K() {\n        @Override\n        int size() {\n            return 2;\n        }\n    };\n}\n";
    let params = |text: &str| replaced(text, "size()", "size(int x, String y)");
    for (name, files, place) in [
        ("interface", long(interface, &implements, vec![]), "`U`"),
        (
            "grandparent",
            long(K, &replaced(SUB, "extends K", "extends M"), vec![middle]),
            "`U`",
        ),
        ("equal parameters", long(&params(K), &params(SUB), vec![]), "`U`"),
    ] {
        assert_found(name, &files, Some(("K", "int", "long", "int", place)));
    }
    // With an overload left, the name-only check has nothing to say.
    let two = replaced(K, "K {\n", "K {\n    void size(int x) {\n    }\n\n");
    assert_found(
        "anonymous class",
        &long(&two, anonymous, vec![]),
        Some(("K", "int", "long", "int", "an anonymous class")),
    );
}

/// An overload the same side adds, removes or retypes has the old or the new
/// return type, so no type is lost or none is new.
#[test]
fn a_changed_overload_does_not_hide_the_change() {
    let class = |methods: &[&str]| {
        let methods: Vec<String> = methods
            .iter()
            .map(|m| format!("    {m} {{\n        return 1;\n    }}\n"))
            .collect();
        format!("package p;\n\npublic class K {{\n{}}}\n", methods.join("\n"))
    };
    let (int, long) = ("int size()", "long size()");
    let (int_x, long_x) = ("int size(int x)", "long size(int x)");
    for (name, base, changed) in [
        ("added after", vec![int], vec![long, int_x]),
        ("added before", vec![int], vec![int_x, long]),
        ("removed after", vec![int, long_x], vec![long]),
        ("removed before", vec![long_x, int], vec![long]),
        ("swapped types", vec![int, long_x], vec![long, int_x]),
        ("swapped types, other order", vec![long_x, int], vec![int_x, long]),
    ] {
        let files = [
            edits("p/K.java", &class(&base), &class(&changed)),
            adds("p/U.java", U, SUB),
        ];
        assert_found(name, &files, Some(BEAD));
    }
    // The method itself keeps its type.
    no_finding(
        [
            ("added", vec![int], vec![int, long_x]),
            ("removed", vec![int, long_x], vec![int]),
            ("moved", vec![int, long_x], vec![long_x, int]),
        ]
        .map(|(name, base, changed)| {
            let k = edits("p/K.java", &class(&base), &class(&changed));
            (name, vec![k, adds("p/U.java", U, SUB)])
        })
        .into(),
    );
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class K {\n    int size() {\n        return 1;\n    }\n}\n\nclass P {\n}\n";
    let sub =
        "\nclass U extends K {\n    @Override\n    int size() {\n        return 2;\n    }\n}\n";
    let f = File {
        adds: format!("{one}{sub}"),
        ..edits("X.java", one, &replaced(one, "int", "long"))
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        assert_eq!(
            check(java(), &f.base, ours, theirs, &text),
            [finding(None, side, BEAD)]
        );
    }
}

#[test]
fn types_that_need_not_be_equal_are_not_reported() {
    let overloads = replaced(K, "K {\n", "K {\n    int size(int x) {\n        return 1;\n    }\n\n");
    let generic = |text: &str| replaced(text, "class K", "class K<T>");
    let of_t = generic(&replaced(K, "size()", "size(T x)"));
    let of_string = replaced(
        &replaced(SUB, "extends K", "extends K<String>"),
        "size()",
        "size(String x)",
    );
    let var = |old: &str, new: &str, sub: &str| {
        let mut files = typed(old, new, sub);
        files[0].base = generic(&files[0].base);
        files[0].changes = generic(&files[0].changes);
        files[0].adds = generic(&files[0].adds);
        files
    };
    let mut var_in_sub = typed("Object", "int", "T");
    var_in_sub[1].adds = replaced(&var_in_sub[1].adds, "class U", "class U<T>");
    no_finding(vec![
        ("two class types", typed("Number", "Integer", "Number")),
        ("two array types", typed("int[]", "long[]", "int[]")),
        ("from a type parameter", var("T", "int", "Integer")),
        ("to a type parameter", var("int", "T", "int")),
        ("type parameter in the override", var_in_sub),
        (
            "overload with other parameters",
            case(&overloads, "int size(int x)", "long size(int x)", SUB, vec![]),
        ),
        ("parameter of a type parameter", long(&of_t, &of_string, vec![])),
    ]);
}

#[test]
fn an_unclear_case_is_not_reported() {
    let public = replaced(SUB, "    int size", "    public int size");
    let other_package = replaced(SUB, "package p;", "package q;\n\nimport p.K;");
    let with = |modifier: &str| replaced(K, "    int", &format!("    {modifier} int"));
    no_finding(vec![
        (
            "unseen interface",
            long(K, &replaced(SUB, "extends K", "extends K implements I"), vec![]),
        ),
        (
            "unseen superclass",
            long(&replaced(K, "class K", "class K extends G"), SUB, vec![]),
        ),
        (
            "K declared twice",
            long(K, SUB, vec![same("q/K.java", "package q;\n\nclass K {\n}\n")]),
        ),
        (
            "package-private in another package",
            vec![
                edits("p/K.java", K, &replaced(K, "int", "long")),
                adds("q/U.java", "", &other_package),
            ],
        ),
        ("static", long(&with("static"), SUB, vec![])),
        ("private", long(&with("private"), SUB, vec![])),
        ("final", long(&with("final"), SUB, vec![])),
        (
            "another Override",
            long(
                K,
                SUB,
                vec![same("p/Override.java", "package p;\n\n@interface Override {\n}\n")],
            ),
        ),
        (
            "another supertype agrees",
            long(
                K,
                &replaced(&public, "extends K", "extends K implements I"),
                vec![same("p/I.java", "package p;\n\ninterface I {\n    int size();\n}\n")],
            ),
        ),
        (
            "without @Override",
            long(K, &replaced(SUB, "    @Override\n", ""), vec![]),
        ),
    ]);
    // It may declare K too.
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
    let plain = replaced(&other, "    @Override\n", "");
    let new_in_both = |text: &str| File {
        changes: text.into(),
        ..adds("p/U.java", "", text)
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
            "both sides added the override",
            vec![edits("p/K.java", K, &changed), new_in_both(SUB)],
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
        (
            "the changer left an override without @Override",
            long(K, SUB, vec![same("p/C.java", &plain)]),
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
            [K.to_string(), SUB.into()],
            // Wrong, but no longer what either side wrote.
            [changed.clone(), replaced(SUB, "int", "short")],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}
